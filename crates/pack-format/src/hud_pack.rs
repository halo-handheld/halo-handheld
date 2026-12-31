//! Compact single-atlas Bungie HUD pack (`packs/ui/hud.hpak`) cooked from retail Xbox maps (Phase 10B).
//!
//! Packs every authentic Halo: Combat Evolved visor bitmap (curved shield/health bars, slanted
//! weapon/ammo visor, 60-round AR & 12-round Pistol bullet rows, italic HUD numerals, circular
//! Motion Tracker dish + sweeper + blips, weapon-accurate reticles, 2x scope mask, directional
//! damage arc, orange navpoint arrow) into ONE single `512x256` `Psm4444` texture atlas (`256 KB`)
//! so the entire Halo CE HUD renders in ~1-2 PSP GE texture binds with zero dynamic allocations.

use core::mem::size_of;

pub const HUD_PACK_MAGIC: [u8; 4] = *b"HHUD";
pub const HUD_PACK_VERSION: u32 = 1;

#[repr(u16)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HudSpriteId {
    // Top-right Shield & Health Visor
    ShieldOutline = 0,
    ShieldFill = 1,
    HealthFill = 2,
    HealthCross = 3,
    // Top-left Weapon, Ammo & Grenade Visor
    WeaponBg = 4,
    WeaponOutline = 5,
    GrenadeBg = 6,
    GrenadeOutline = 7,
    IconBullet = 8,
    IconPlasma = 9,
    IconFragGrenade = 10,
    IconPlasmaGrenade = 11,
    MeterArBullets = 12,
    MeterPistolBullets = 13,
    MeterPlasmaBar = 14,
    // Bottom-left Motion Tracker
    RadarDish = 15,
    RadarSweeper = 16,
    RadarBlip = 17,
    // Center Weapon-Accurate Reticles & Scope
    ReticleAr = 18,
    ReticlePistol = 19,
    ReticlePlasmaRifle = 20,
    ReticlePlasmaPistol = 21,
    ReticleWarthog = 22,
    ReticleBanshee = 23,
    ScopeMask = 24,
    // Directional Damage & Navpoint
    DamageArc = 25,
    WaypointArrow = 26,
    // Bungie Italic HUD Counter Numerals (0..9, ., :, -, m)
    Digit0 = 27,
    Digit1 = 28,
    Digit2 = 29,
    Digit3 = 30,
    Digit4 = 31,
    Digit5 = 32,
    Digit6 = 33,
    Digit7 = 34,
    Digit8 = 35,
    Digit9 = 36,
    DigitDot = 37,
    DigitColon = 38,
    DigitDash = 39,
    DigitM = 40,
    RadarDiscBg = 41,
    // Top-right Multiplayer Gametype & Team Indicator Box (Halo CE MP HUD parity)
    MpBadgeBg = 42,
    MpBadgeOutline = 43,
    MpIconSlayer = 44,
    MpIconCtf = 45,
    MpIconKoth = 46,
    MpIconOddball = 47,
    MpIconRace = 48,
    // Authentic Bungie Retail Scope Magnification Labels (`ui\hud\bitmaps\sniper\hud_reticles_scope`)
    ScopeZoom2x = 49,
    ScopeZoom10x = 50,
    // Authentic Bungie Retail King of the Hill Forerunner Holo-Pylon Markers (`scenery\hilltop\bitmaps\hilltop`)
    KothHilltop = 51,
    // Authentic Bungie Retail Covenant Ghost Reticle (`ui\hud\bitmaps\combined\hud_reticles` sub-bitmap 11)
    ReticleGhost = 52,
    // Authentic Bungie Retail Weapon Pickup / Swap Holographic Icons (`ui\hud\bitmaps\combined\hud_msg_icons`)
    WeaponIconAr = 53,
    WeaponIconPistol = 54,
    WeaponIconPlasmaRifle = 55,
    WeaponIconPlasmaPistol = 56,
    WeaponIconSniper = 57,
    WeaponIconNeedler = 58,
    WeaponIconRocket = 59,
    WeaponIconShotgun = 60,
}

impl HudSpriteId {
    pub const COUNT: usize = 61;

    /// Map `pack_format::prop_pack::WEAP_SUB_*` (`0..=7`) to its retail Halo CE `hud_msg_icons` sprite.
    pub const fn weapon_msg_icon(weapon_sub: u8) -> Self {
        match weapon_sub {
            1 => HudSpriteId::WeaponIconPistol,
            2 => HudSpriteId::WeaponIconPlasmaRifle,
            3 => HudSpriteId::WeaponIconPlasmaPistol,
            4 => HudSpriteId::WeaponIconSniper,
            5 => HudSpriteId::WeaponIconNeedler,
            6 => HudSpriteId::WeaponIconRocket,
            7 => HudSpriteId::WeaponIconShotgun,
            _ => HudSpriteId::WeaponIconAr,
        }
    }

    pub const fn digit(d: u8) -> Self {
        match d {
            0 => HudSpriteId::Digit0,
            1 => HudSpriteId::Digit1,
            2 => HudSpriteId::Digit2,
            3 => HudSpriteId::Digit3,
            4 => HudSpriteId::Digit4,
            5 => HudSpriteId::Digit5,
            6 => HudSpriteId::Digit6,
            7 => HudSpriteId::Digit7,
            8 => HudSpriteId::Digit8,
            _ => HudSpriteId::Digit9,
        }
    }
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct HudRect {
    pub id: u16,
    pub u: u16,
    pub v: u16,
    pub w: u16,
    pub h: u16,
    pub _pad: u16,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct HudPackHeader {
    pub magic: [u8; 4],
    pub version: u32,
    pub atlas_width: u16,
    pub atlas_height: u16,
    pub sprite_count: u32,
    pub sprites_off: u32,
    pub pixels_off: u32,
    pub pixels_len: u32,
}

pub fn parse_hud_header(bytes: &[u8]) -> Option<&HudPackHeader> {
    if bytes.len() < size_of::<HudPackHeader>() || bytes[0..4] != HUD_PACK_MAGIC {
        return None;
    }
    let ptr = bytes.as_ptr();
    if (ptr as usize) % core::mem::align_of::<HudPackHeader>() != 0 {
        return None;
    }
    let hdr = unsafe { &*(ptr as *const HudPackHeader) };
    if hdr.version != HUD_PACK_VERSION {
        return None;
    }
    Some(hdr)
}

pub fn hud_rects<'a>(bytes: &'a [u8], hdr: &HudPackHeader) -> &'a [HudRect] {
    let start = hdr.sprites_off as usize;
    let count = hdr.sprite_count as usize;
    let Some(byte_len) = count.checked_mul(size_of::<HudRect>()) else {
        return &[];
    };
    let Some(end) = start.checked_add(byte_len) else {
        return &[];
    };
    if end > bytes.len() {
        return &[];
    }
    let ptr = unsafe { bytes.as_ptr().add(start) };
    if (ptr as usize) % core::mem::align_of::<HudRect>() != 0 {
        return &[];
    }
    unsafe { core::slice::from_raw_parts(ptr as *const HudRect, count) }
}

pub fn hud_rect_by_id<'a>(bytes: &'a [u8], hdr: &HudPackHeader, id: HudSpriteId) -> Option<&'a HudRect> {
    let target = id as u16;
    hud_rects(bytes, hdr).iter().find(|r| r.id == target)
}

pub fn hud_atlas_pixels<'a>(bytes: &'a [u8], hdr: &HudPackHeader) -> Option<&'a [u8]> {
    let start = hdr.pixels_off as usize;
    let end = start.checked_add(hdr.pixels_len as usize)?;
    bytes.get(start..end)
}
