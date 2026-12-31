//! Phase 10B (Polished 1:1 Halo CE Proportions): Authentic Bungie Bitmap Visor HUD.
//!
//! Carefully proportioned to 480x272 matching retail Xbox Halo: Combat Evolved screenshots:
//! - Top-left: Sleek slanted weapon/ammo visor (`14px` bar) + tight Bungie italic numerals +
//!   crisp 60-round AR / 12-round Pistol bullet matrix + sleek Frag grenade visor.
//! - Top-right: Proportionally scaled curved Master Chief shield bar (`102x24`) + tucked
//!   8-segment curved health bar (`72x11`).
//! - Bottom-left: Exact pixel-center-locked (`(31, 34)` -> `(38, 234)`) circular Motion Tracker
//!   glass disc, rim, expanding radar sweep pulse ring, FOV cone, `"15m"`, and velocity-gated blips.
//! - Center: Proportionally scaled Bungie weapon reticles, crystal-clear unblurred 2x tactical
//!   scope brackets, directional crimson hit arcs, and 3D-projected orange navpoint chevron.

use crate::font::{draw_rect, draw_text_hud_compact, measure_text};
use crate::hud_assets::{
    begin_hud_atlas, draw_hud_distance, draw_hud_number, draw_sprite, draw_sprite_rotated,
    draw_sprite_subuv, end_hud_atlas, sprite_rect,
};
use core::fmt::Write;
use halo_prof::StackBuf;
use halo_sim::script::{
    BANNER_CHAPTER, BANNER_CHECKPOINT, BANNER_MISSION_COMPLETE, BANNER_OBJECTIVE,
};
use halo_sim::controls::{button_name, Action, BindingTable};
use halo_sim::{sim_sin_cos, WeaponKind, World};
use pack_format::campaign::mission_by_id;
use pack_format::campaign::{MP_COLOR_COUNT, MP_COLOR_NAMES, PlayerProfile};
use pack_format::hud_pack::HudSpriteId;

static mut LOCAL_PROFILE: PlayerProfile = PlayerProfile::DEFAULT;
static mut LOCAL_EMBLEM: u8 = 0;
static mut ARENA_PROFILES: [PlayerProfile; halo_net::play::MAX_PLAYERS] =
    [PlayerProfile::DEFAULT; halo_net::play::MAX_PLAYERS];
static mut ARENA_PLAYER_COUNT: usize = 0;

/// Update the local player's Spartan emblem ID for lobby/scoreboard badges.
pub fn set_mp_local_emblem(emblem: u8) {
    unsafe {
        *core::ptr::addr_of_mut!(LOCAL_EMBLEM) = emblem % 8;
    }
}

/// Update active player profile names/colors displayed in HUD nametags, scoreboards, and countdowns (1v1 Ad Hoc).
pub fn set_mp_profiles(local: PlayerProfile, duel: Option<[PlayerProfile; 2]>) {
    unsafe {
        *core::ptr::addr_of_mut!(LOCAL_PROFILE) = local;
        if let Some(dp) = duel {
            let arr = &mut *core::ptr::addr_of_mut!(ARENA_PROFILES);
            arr[0] = dp[0];
            arr[1] = dp[1];
            *core::ptr::addr_of_mut!(ARENA_PLAYER_COUNT) = 2;
        } else {
            *core::ptr::addr_of_mut!(ARENA_PLAYER_COUNT) = 0;
        }
    }
}

/// Update active 2..=8 player profiles for a dedicated arena session.
pub fn set_mp_arena_profiles(
    local: PlayerProfile,
    count: usize,
    profiles: [PlayerProfile; halo_net::play::MAX_PLAYERS],
) {
    unsafe {
        *core::ptr::addr_of_mut!(LOCAL_PROFILE) = local;
        *core::ptr::addr_of_mut!(ARENA_PROFILES) = profiles;
        *core::ptr::addr_of_mut!(ARENA_PLAYER_COUNT) = count.clamp(2, halo_net::play::MAX_PLAYERS);
    }
}

// ---------------------------------------------------------------------------
// Warmup Arena HUD state (fed once per frame by `main.rs`; no allocation).
// ---------------------------------------------------------------------------

/// Max chat lines kept in the Warmup toast feed.
pub const WARMUP_TOAST_LINES: usize = 3;
/// Top of the Warmup chat toast feed (screen px).
pub const WARMUP_TOAST_TOP: i16 = 170;
/// Vertical step between toast lines.
pub const WARMUP_TOAST_STEP: i16 = 13;
/// Exclusive bottom of the feed: `170 + 3*13 = 209`, `<= 210`.
pub const WARMUP_TOAST_BOTTOM: i16 = WARMUP_TOAST_TOP + WARMUP_TOAST_STEP * WARMUP_TOAST_LINES as i16;
/// Death-spectate pill occupies `y = 224..238`; the feed must always stay above it.
pub const SPECTATE_PILL_TOP: i16 = 224;
const _: () = assert!(WARMUP_TOAST_BOTTOM <= 210 && WARMUP_TOAST_BOTTOM < SPECTATE_PILL_TOP);

/// One `SENDER: text` toast line in fixed storage (ASCII, already sanitized by the net layer).
#[derive(Clone, Copy)]
pub struct ToastLine {
    sender: [u8; 12],
    sender_len: u8,
    text: [u8; 36],
    text_len: u8,
}

impl ToastLine {
    pub const EMPTY: Self = Self { sender: [0; 12], sender_len: 0, text: [0; 36], text_len: 0 };

    #[allow(dead_code)] // used once `World::chat_toasts()` is wired (see main.rs seams)
    pub fn new(sender: &str, text: &str) -> Self {
        let mut l = Self::EMPTY;
        let sn = sender.len().min(l.sender.len());
        l.sender[..sn].copy_from_slice(&sender.as_bytes()[..sn]);
        l.sender_len = sn as u8;
        let tn = text.len().min(l.text.len());
        l.text[..tn].copy_from_slice(&text.as_bytes()[..tn]);
        l.text_len = tn as u8;
        l
    }

    pub fn sender(&self) -> &str {
        core::str::from_utf8(&self.sender[..self.sender_len as usize]).unwrap_or("")
    }

    pub fn text(&self) -> &str {
        core::str::from_utf8(&self.text[..self.text_len as usize]).unwrap_or("")
    }
}

/// Per-frame Warmup snapshot drawn by `draw_hud` / `draw_mp_scoreboard`.
#[derive(Clone, Copy)]
pub struct WarmupHud {
    /// `true` while the arena is in the unscored Warmup phase.
    pub active: bool,
    /// Humans currently in the arena.
    pub humans: u8,
    /// Humans required to start the match (`2`).
    pub needed: u8,
    /// Server countdown to the live match (`0` = idle).
    pub countdown_secs: u8,
    /// Oldest-first chat toasts; only the first `toast_count` are valid.
    pub toasts: [ToastLine; WARMUP_TOAST_LINES],
    pub toast_count: u8,
}

impl WarmupHud {
    pub const OFF: Self = Self {
        active: false,
        humans: 0,
        needed: 2,
        countdown_secs: 0,
        toasts: [ToastLine::EMPTY; WARMUP_TOAST_LINES],
        toast_count: 0,
    };

    /// Append a toast, keeping only the newest [`WARMUP_TOAST_LINES`].
    #[allow(dead_code)] // used once `World::chat_toasts()` is wired (see main.rs seams)
    pub fn push_toast(&mut self, sender: &str, text: &str) {
        let n = self.toast_count as usize;
        if n < WARMUP_TOAST_LINES {
            self.toasts[n] = ToastLine::new(sender, text);
            self.toast_count += 1;
        } else {
            self.toasts.copy_within(1.., 0);
            self.toasts[WARMUP_TOAST_LINES - 1] = ToastLine::new(sender, text);
        }
    }
}

static mut WARMUP_HUD: WarmupHud = WarmupHud::OFF;

/// Publish this frame's Warmup state (call once per frame before `draw_hud`).
pub fn set_warmup_hud(state: WarmupHud) {
    unsafe {
        *core::ptr::addr_of_mut!(WARMUP_HUD) = state;
    }
}

fn warmup_hud() -> WarmupHud {
    unsafe { *core::ptr::addr_of!(WARMUP_HUD) }
}

/// Bottom-center Warmup bar text: live countdown or `[ n/2 PLAYERS ]`.
fn format_warmup_bar(buf: &mut StackBuf<72>, wu: &WarmupHud) {
    buf.clear();
    if wu.countdown_secs > 0 {
        let _ = write!(buf, "WARMUP  -  MATCH STARTS IN {}", wu.countdown_secs);
    } else {
        let _ = write!(buf, "WARMUP  [ {}/{} PLAYERS ]", wu.humans.min(9), wu.needed.min(9));
    }
}

/// Amber top-center `WARMUP` pill (replaces the score-limit badge) + chat toast feed.
unsafe fn draw_warmup_overlay(wu: &WarmupHud, is_mp_dead: bool) {
    sys::sceGuDisable(GuState::DepthTest);
    sys::sceGuDisable(GuState::CullFace);
    sys::sceGuDisable(GuState::Texture2D);
    sys::sceGuEnable(GuState::Blend);
    sys::sceGuBlendFunc(BlendOp::Add, BlendFactor::SrcAlpha, BlendFactor::OneMinusSrcAlpha, 0, 0);
    if !is_mp_dead {
        // Pill: x 200..280 (clear of the gametype badge at x=308), y 4..18.
        draw_rect(200, 4, 280, 18, 0xC008_2A50);
        draw_rect(200, 4, 280, 5, HALO_AMBER);
        draw_rect(200, 17, 280, 18, HALO_AMBER);
    }
    let n = (wu.toast_count as usize).min(WARMUP_TOAST_LINES);
    let mut lines: [StackBuf<56>; WARMUP_TOAST_LINES] = [StackBuf::new(), StackBuf::new(), StackBuf::new()];
    let mut widths: [i16; WARMUP_TOAST_LINES] = [0; WARMUP_TOAST_LINES];
    for i in 0..n {
        let l = &wu.toasts[i];
        let _ = write!(lines[i], "{}: {}", l.sender(), l.text());
        widths[i] = ((measure_text(lines[i].as_str(), false) as f32) * 0.78) as i16;
    }
    for i in 0..n {
        let y = WARMUP_TOAST_TOP + WARMUP_TOAST_STEP * i as i16;
        let x1 = (82 + widths[i] + 6).min(316);
        draw_rect(78, y - 1, x1, y + WARMUP_TOAST_STEP - 2, 0x7020_1004);
    }
    sys::sceGuDisable(GuState::Blend);
    sys::sceGuEnable(GuState::DepthTest);
    sys::sceGuEnable(GuState::CullFace);
    if !is_mp_dead {
        let tw = ((measure_text("WARMUP", false) as f32) * 0.78) as i16;
        draw_text_hud_compact(240 - tw / 2, 6, HALO_AMBER, "WARMUP");
    }
    for i in 0..n {
        let y = WARMUP_TOAST_TOP + WARMUP_TOAST_STEP * i as i16;
        draw_text_hud_compact(82, y, HALO_CYAN_BRIGHT, lines[i].as_str());
    }
}

fn mp_seat_name(bi: usize, is_net_mp: bool, player_index: usize, name_id: u8) -> &'static str {
    use pack_format::campaign::MP_BOT_NAMES;
    unsafe {
        let count = *core::ptr::addr_of!(ARENA_PLAYER_COUNT);
        if is_net_mp && bi < count {
            (*core::ptr::addr_of!(ARENA_PROFILES))[bi].as_str()
        } else if bi == player_index {
            (*core::ptr::addr_of!(LOCAL_PROFILE)).as_str()
        } else {
            MP_BOT_NAMES[(name_id as usize) % MP_BOT_NAMES.len()]
        }
    }
}

/// Service tag (`A-Z0-9`, <= 4 chars) of a networked human seat; empty for bots / offline seats.
fn mp_seat_tag(bi: usize, is_net_mp: bool, player_index: usize) -> &'static str {
    unsafe {
        let count = *core::ptr::addr_of!(ARENA_PLAYER_COUNT);
        if is_net_mp && bi < count {
            (*core::ptr::addr_of!(ARENA_PROFILES))[bi].service_tag_str()
        } else if bi == player_index {
            (*core::ptr::addr_of!(LOCAL_PROFILE)).service_tag_str()
        } else {
            ""
        }
    }
}

/// Compact `NAME [TAG]` label; falls back to the bare name when the tag is empty.
fn tagged_label<'a>(buf: &'a mut StackBuf<28>, name: &'a str, tag: &str) -> &'a str {
    if tag.is_empty() {
        return name;
    }
    buf.clear();
    let _ = write!(buf, "{} [{}]", name, tag);
    buf.as_str()
}
use psp::sys::{self, BlendFactor, BlendOp, GuState};

// Classic Halo CE ABGR (`0xAABBGGRR`) visor palette
const HALO_CYAN_BRIGHT: u32 = 0xF0FF_D25C;
const HALO_CYAN_FILL: u32 = 0xDCFF_BE44;
const HALO_CYAN_DIM: u32 = 0x44A0_6018;
const HALO_CYAN_BG: u32 = 0x5888_420E;
const HALO_RED_ALERT: u32 = 0xF038_30FF;
const HALO_LOW_HEALTH: u32 = 0xF088_38FF;
const HALO_AMBER: u32 = 0xF038_D4FF;
const HALO_NAV_ORANGE: u32 = 0xF030_84FF;
const HALO_ALLY_YELLOW: u32 = 0xFF38_E8FF;
const HALO_ENEMY_RED: u32 = 0xFF28_28FF;

/// Snapshot of values drawn on the HUD for Step 2.10 & 9.2 verification against `halo-sim`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HudDrawnState {
    pub mag_ammo: u16,
    pub reserve_ammo: u16,
    pub grenades: u8,
    pub health_int: i32,
    pub shield_int: i32,
}

#[derive(Clone, Copy)]
pub struct HudViewContext {
    pub cam_pos: [f32; 3],
    pub fwd: [f32; 3],
    pub right: [f32; 3],
    pub up: [f32; 3],
    pub half_tan_y: f32,
    pub nav_target: Option<[f32; 3]>,
    pub hover_world_pos: Option<[f32; 3]>,
}

/// Draw the full authentic Halo CE Visor HUD over the 3D scene.
pub unsafe fn draw_hud(world: &World, ctx: &HudViewContext) -> HudDrawnState {
    let p = world.player();
    let w = p.weapons[p.active_weapon as usize];
    let health_int = p.health as i32;
    let shield_int = p.shield as i32;
    let state = HudDrawnState {
        mag_ammo: w.mag_ammo,
        reserve_ammo: w.reserve_ammo,
        grenades: p.grenades,
        health_int,
        shield_int,
    };
    if world.hs_vm.loaded && !world.hs_vm.show_hud {
        draw_cinematic_overlay(world);
        return state;
    }
    let is_mp = pack_format::campaign::MpMatchConfig::is_mp_mission(world.script_vm.mission_id);
    let is_ff_mp = world.mp_config.mode.is_firefight() && world.firefight.coop_online;
    if (is_mp || is_ff_mp) && world.mp_winner >= 0 {
        // The last death is final. No respawn prompt, reticle or live
        // score ticker belongs under the postgame board.
        draw_mp_scoreboard(world);
        return state;
    }
    let in_veh = world.biped_vehicle(world.player_index);
    let handheld_seat = world.seat_allows_handheld_weapons(world.player_index);
    let is_mp_dead = is_mp && p.health <= 0.0;

    // Authentic Halo CE M6D Pistol (and M41 SPNKr) 2x circular scope mask rendered BEFORE the
    // HUD visor so the darkened outer vignette dims the 3D scene while all HUD bars, MP badge,
    // motion tracker, "2x" label, and blue Pistol reticle stay bright & crisp on top!
    let circular_2x_scope = !is_mp_dead
        && (p.scoped || p.zoom_level > 0)
        && !world.fp_weapon.unarmed
        && handheld_seat
        && w.kind != WeaponKind::SniperRifle;
    if circular_2x_scope {
        draw_circular_scope_mask(240.0, 136.0, 94.0, 0x8406_0404, 0xF800_0000);
    }

    if !is_mp_dead && begin_hud_atlas() {
        // -----------------------------------------------------------------
        // 1. Top-Left: Sleek Halo CE Weapon / Ammo / Grenade Visor
        //    Hidden during unarmed `a10` Cryo Bay tutorial and while carrying the CTF Flag (1:1 retail Halo CE!).
        // -----------------------------------------------------------------
        let unarmed_hud = world.fp_weapon.unarmed
            || world.mp_objective.is_carrying_objective_weapon(world.player_index);
        // Retail Halo CE (`hud_render_weapon_interface`): hide handheld ammo/grenade visor in non-handheld vehicle seats!
        if !unarmed_hud && handheld_seat {
        let is_plasma = matches!(w.kind, WeaponKind::PlasmaRifle | WeaponKind::PlasmaPistol);
        let low_mag = w.mag_ammo == 0
            || (w.kind == WeaponKind::AssaultRifle && w.mag_ammo <= 12)
            || (w.kind == WeaponKind::Pistol && w.mag_ammo <= 3)
            || (w.kind == WeaponKind::Needler && w.mag_ammo <= 5)
            || (is_plasma && w.mag_ammo <= 15);
        let ammo_flash = low_mag && ((world.tick_count / 6) & 1) == 0;
        // Live Halo CE Plasma Rifle / Plasma Pistol heat & overcharge HUD color shift (ABGR):
        // Cool cyan -> warm amber (heat >= 0.35) -> hot red-orange (heat >= 0.70) -> flashing blazing red (overheated)!
        let visor_tint = if is_plasma && p.plasma_overheated {
            if ((world.tick_count >> 2) & 1) == 0 { 0xFF20_24FF } else { 0xFF18_70FF }
        } else if is_plasma && p.plasma_heat >= 0.70 {
            0xFF20_44FF // Blazing hot red-orange
        } else if is_plasma && p.plasma_heat >= 0.35 {
            0xFF18_B4FF // Warm amber-gold heat warning
        } else if w.kind == WeaponKind::PlasmaPistol && p.plasma_charge >= 0.25 {
            if p.plasma_charge >= 0.92 && ((world.tick_count >> 1) & 1) == 0 {
                0xFFCC_FFAA
            } else {
                0xFF48_FF60 // Charged neon emerald-green
            }
        } else if ammo_flash {
            HALO_RED_ALERT
        } else {
            HALO_CYAN_BRIGHT
        };

        // Slanted weapon/ammo box (`x: 10..96, y: 7..21`, sleek 14px height!)
        let weap_bg_tint = if is_plasma && (p.plasma_overheated || p.plasma_heat >= 0.70) {
            0xA010_1448 // Subtle hot-crimson backing when overheated
        } else {
            HALO_CYAN_BG
        };
        draw_sprite(HudSpriteId::WeaponBg, 10, 7, 96, 21, weap_bg_tint);
        draw_sprite(HudSpriteId::WeaponOutline, 10, 7, 96, 21, visor_tint);
        // Right-aligned tight italic ammo digits (`y: 10..18`):
        // Covenant battery weapons (Plasma Rifle / Plasma Pistol) display remaining battery % (`mag_ammo` 0..100)
        // instead of `reserve_ammo` (which is always 0 for battery weapons)!
        let display_ammo: u32 = if is_plasma { w.mag_ammo as u32 } else { w.reserve_ammo as u32 };
        let res_x = if display_ammo >= 100 { 22 } else if display_ammo >= 10 { 29 } else { 36 };
        draw_hud_number(res_x, 10, 10, 8, display_ammo, 1, visor_tint);
        // Weapon ammo icon (`x [bullet]` for UNSC, `x [plasma]` for Covenant!)
        if is_plasma {
            draw_sprite(HudSpriteId::IconPlasma, 46, 10, 82, 18, visor_tint);
        } else {
            draw_sprite(HudSpriteId::IconBullet, 52, 10, 78, 18, visor_tint);
        }

        // Slanted grenade box right beside it (`x: 97..136, y: 7..21`): supports Frag & Plasma Grenades!
        let show_plasma_g = p.selected_grenade == 1 && p.plasma_grenades > 0;
        let g_cnt = if show_plasma_g { p.plasma_grenades } else { p.grenades };
        let g_tint = if g_cnt == 0 {
            HALO_CYAN_DIM
        } else if show_plasma_g {
            0xFFFF_D840 // Glowing Covenant Plasma Blue-Cyan
        } else {
            HALO_CYAN_BRIGHT
        };
        draw_sprite(HudSpriteId::GrenadeBg, 97, 7, 136, 21, HALO_CYAN_BG);
        draw_sprite(HudSpriteId::GrenadeOutline, 97, 7, 136, 21, g_tint);
        let g_icon = if show_plasma_g {
            HudSpriteId::IconPlasmaGrenade
        } else {
            HudSpriteId::IconFragGrenade
        };
        draw_sprite(g_icon, 104, 9, 115, 19, g_tint);
        draw_hud_number(118, 10, 10, 8, g_cnt as u32, 1, g_tint);

        // Individual Bungie slanted magazine bullets directly beneath (`x: 11..96`)
        match w.kind {
            WeaponKind::AssaultRifle => {
                // 60-round MA5B: 3 crisp rows x 20 slanted bullets (`x: 11..95, y: 23..42`)
                let bx0 = 11i16;
                let bx1 = 95i16;
                let by0 = 23i16;
                let by1 = 42i16;
                draw_sprite(HudSpriteId::MeterArBullets, bx0, by0, bx1, by1, HALO_CYAN_DIM);
                let mag = (w.mag_ammo as i32).clamp(0, 60);
                let row_h = (by1 - by0) / 3;
                for row in 0..3i32 {
                    let row_ammo = (mag - row * 20).clamp(0, 20);
                    if row_ammo <= 0 {
                        continue;
                    }
                    let uf1 = (row_ammo as f32) / 20.0;
                    let vf0 = (row as f32) / 3.0;
                    let vf1 = ((row + 1) as f32) / 3.0;
                    let rx1 = bx0 + (((bx1 - bx0) as f32) * uf1 + 0.5) as i16;
                    let ry0 = by0 + (row as i16) * row_h;
                    let ry1 = if row == 2 { by1 } else { ry0 + row_h };
                    draw_sprite_subuv(
                        HudSpriteId::MeterArBullets,
                        0.0,
                        vf0,
                        uf1,
                        vf1,
                        bx0,
                        ry0,
                        rx1,
                        ry1,
                        visor_tint,
                    );
                }
            }
            WeaponKind::Pistol => {
                let bx0 = 11i16;
                let bx1 = 93i16;
                let by0 = 23i16;
                let by1 = 35i16;
                draw_sprite(HudSpriteId::MeterPistolBullets, bx0, by0, bx1, by1, HALO_CYAN_DIM);
                let frac = (w.mag_ammo as f32 / 12.0).clamp(0.0, 1.0);
                if frac > 0.0 {
                    let rx1 = bx0 + (((bx1 - bx0) as f32) * frac + 0.5) as i16;
                    draw_sprite_subuv(
                        HudSpriteId::MeterPistolBullets,
                        0.0,
                        0.0,
                        frac,
                        1.0,
                        bx0,
                        by0,
                        rx1,
                        by1,
                        visor_tint,
                    );
                }
            }
            WeaponKind::SniperRifle => {
                // Iconic Halo CE SRS99C-S2 AM 4-round tall sniper cartridge counter
                sys::sceGuDisable(GuState::Texture2D);
                let bx0 = 12i16;
                let by0 = 24i16;
                let by1 = 38i16;
                for slot in 0..4u16 {
                    let sx = bx0 + (slot as i16) * 15;
                    let col = if slot < w.mag_ammo { visor_tint } else { HALO_CYAN_DIM };
                    draw_rect(sx, by0 + 3, sx + 9, by1, col);
                    draw_rect(sx + 2, by0, sx + 7, by0 + 3, col);
                }
                sys::sceGuEnable(GuState::Texture2D);
            }
            WeaponKind::Needler => {
                // Iconic Halo CE Covenant Needler: 20 glowing pink-magenta crystal needle pips!
                sys::sceGuDisable(GuState::Texture2D);
                let bx0 = 11i16;
                let by0 = 24i16;
                let by1 = 36i16;
                for slot in 0..20u16 {
                    let sx = bx0 + (slot as i16) * 4;
                    let col = if slot < w.mag_ammo { 0xFFFF_58FF } else { 0x5588_2888 };
                    draw_rect(sx, by0 + 2, sx + 3, by1, col);
                    draw_rect(sx + 1, by0, sx + 2, by0 + 2, col);
                }
                sys::sceGuEnable(GuState::Texture2D);
            }
            WeaponKind::RocketLauncher => {
                // Iconic Halo CE M41 SPNKr 2-tube rocket silhouettes (warhead nosecone + body + tail fins!)
                sys::sceGuDisable(GuState::Texture2D);
                for slot in 0..2u16 {
                    let sx = 16i16 + (slot as i16) * 34;
                    let sy = 24i16;
                    let col = if slot < w.mag_ammo { visor_tint } else { HALO_CYAN_DIM };
                    draw_rect(sx + 4, sy, sx + 10, sy + 3, col);       // nosecone tip
                    draw_rect(sx + 2, sy + 3, sx + 12, sy + 11, col);  // warhead body
                    draw_rect(sx, sy + 11, sx + 14, sy + 14, col);     // tail fins
                }
                sys::sceGuEnable(GuState::Texture2D);
            }
            WeaponKind::Shotgun => {
                // Iconic Halo CE M90 Shotgun: 2 rows of 6 shotgun shell pips (12 shells total)
                sys::sceGuDisable(GuState::Texture2D);
                for slot in 0..12u16 {
                    let col_i = (slot % 6) as i16;
                    let row_i = (slot / 6) as i16;
                    let sx = 14i16 + col_i * 12;
                    let sy = 24i16 + row_i * 7;
                    let col = if slot < w.mag_ammo { visor_tint } else { HALO_CYAN_DIM };
                    draw_rect(sx, sy, sx + 8, sy + 5, col);
                    draw_rect(sx + 8, sy + 1, sx + 10, sy + 4, col);
                }
                sys::sceGuEnable(GuState::Texture2D);
            }
            WeaponKind::PlasmaRifle | WeaponKind::PlasmaPistol => {
                let bx0 = 11i16;
                let bx1 = 93i16;
                let by0 = 23i16;
                let by1 = 35i16;
                draw_sprite(HudSpriteId::MeterPlasmaBar, bx0, by0, bx1, by1, HALO_CYAN_DIM);
                let frac = (w.mag_ammo as f32 / 100.0).clamp(0.0, 1.0);
                if frac > 0.0 {
                    let rx1 = bx0 + (((bx1 - bx0) as f32) * frac + 0.5) as i16;
                    draw_sprite_subuv(
                        HudSpriteId::MeterPlasmaBar,
                        0.0,
                        0.0,
                        frac,
                        1.0,
                        bx0,
                        by0,
                        rx1,
                        by1,
                        visor_tint,
                    );
                }
                // Tier 2 (OpenCE D10): Live plasma heat / overheat gauge beneath battery bar
                if p.plasma_heat > 0.01 {
                    let hfrac = p.plasma_heat.clamp(0.0, 1.0);
                    let hx1 = bx0 + (((bx1 - bx0) as f32) * hfrac + 0.5) as i16;
                    let hcol = if p.plasma_overheated {
                        if ((world.tick_count >> 2) & 1) == 0 { 0xFF20_20FF } else { 0xFF40_A0FF }
                    } else if hfrac > 0.7 {
                        0xFF20_70FF
                    } else {
                        0xFF30_D0FF
                    };
                    draw_rect(bx0, by1 + 2, bx1, by1 + 5, 0x8010_1820);
                    draw_rect(bx0, by1 + 2, hx1, by1 + 5, hcol);
                }
                if p.plasma_charge > 0.05 {
                    let cfrac = p.plasma_charge.clamp(0.0, 1.0);
                    let cx1 = bx0 + (((bx1 - bx0) as f32) * cfrac + 0.5) as i16;
                    let ccol = if cfrac >= 0.95 && ((world.tick_count >> 1) & 1) == 0 {
                        0xFFCC_FFAA
                    } else {
                        0xFF38_FF60
                    };
                    draw_rect(bx0, by1 + 7, bx1, by1 + 11, 0x9008_2410);
                    draw_rect(bx0, by1 + 7, cx1, by1 + 11, ccol);
                }
            }
        }

        } // end !unarmed_hud

        // -----------------------------------------------------------------
        // 2. Top-Right: Sleek Curved Master Chief Shield & 8-Tick Health Bar
        //    Exact Xbox Halo CE 8.8% screen-height proportions (`102x24` & `72x11`)!
        // -----------------------------------------------------------------
        let sx0 = 368i16;
        let sx1 = 470i16;
        let sy0 = 7i16;
        let sy1 = 31i16;
        let raw_shield_ratio = (p.shield / p.max_shield.max(1.0)).clamp(0.0, 3.0);
        let vis_ratio = if p.overshield_charge_ticks > 0 && raw_shield_ratio > 1.0 {
            let sweep = 1.0 + 2.0 * (1.0 - (p.overshield_charge_ticks as f32 / 45.0));
            sweep.min(raw_shield_ratio)
        } else {
            raw_shield_ratio
        };
        let shield_frac = vis_ratio.clamp(0.0, 1.0);
        let os_layer2 = (vis_ratio - 1.0).clamp(0.0, 1.0); // 1x..2x emerald-green Overshield layer
        let os_layer3 = (vis_ratio - 2.0).clamp(0.0, 1.0); // 2x..3x bright gold-white Overshield layer
        let has_os = raw_shield_ratio > 1.01;
        let low_shield = p.max_shield > 0.0 && shield_frac < 0.25;
        let shield_broken = p.max_shield > 0.0 && shield_frac <= 0.01;
        // Smooth pulsing triangle wave (faster urgent pulse when shields are completely broken)
        let pulse_period = if shield_broken { 10u32 } else { 16u32 };
        let half_p = pulse_period / 2;
        let phase_t = world.tick_count % pulse_period;
        let pulse_f = if phase_t < half_p {
            (phase_t as f32) / (half_p as f32)
        } else {
            ((pulse_period - phase_t) as f32) / (half_p as f32)
        };
        let blend_abgr = |a: u32, b: u32, t: f32| -> u32 {
            let t = t.clamp(0.0, 1.0);
            let mix = |shift: u32| -> u32 {
                let ca = ((a >> shift) & 0xFF) as f32;
                let cb = ((b >> shift) & 0xFF) as f32;
                ((ca + (cb - ca) * t + 0.5) as u32).min(255) << shift
            };
            mix(24) | mix(16) | mix(8) | mix(0)
        };
        let shield_bg_col = if shield_broken {
            blend_abgr(0x5218_1458, 0xB828_28E8, pulse_f)
        } else if low_shield {
            blend_abgr(HALO_CYAN_BG, 0x8020_24A0, pulse_f * 0.7)
        } else {
            HALO_CYAN_BG
        };
        let shield_fill_col = if p.hit_flash_ticks > 0 {
            blend_abgr(HALO_CYAN_FILL, 0xFCFF_F8B8, (p.hit_flash_ticks as f32 / 8.0).min(1.0))
        } else if low_shield {
            blend_abgr(HALO_AMBER, HALO_RED_ALERT, pulse_f)
        } else {
            HALO_CYAN_FILL
        };
        let shield_out_col = if p.hit_flash_ticks > 0 {
            0xFFFF_FAF0
        } else if shield_broken {
            blend_abgr(0xC830_28C8, 0xFF44_44FF, pulse_f)
        } else if low_shield {
            blend_abgr(HALO_CYAN_BRIGHT, HALO_RED_ALERT, pulse_f)
        } else if has_os {
            0xFF78_FF88 // glowing Halo CE Overshield emerald rim
        } else {
            HALO_CYAN_BRIGHT
        };

        draw_sprite(HudSpriteId::ShieldFill, sx0, sy0, sx1, sy1, shield_bg_col);
        let uf_shield = if shield_frac > 0.005 {
            0.09 + 0.91 * shield_frac
        } else {
            0.09
        };
        let fill_x1 = sx0 + (((sx1 - sx0) as f32) * uf_shield + 0.5) as i16;
        let blink_on = (world.tick_count & 8) == 0;
        let show_sh = (!world.hs_vm.loaded || world.hs_vm.hud_show_shield) && (!world.hs_vm.hud_blink_shield || blink_on);
        if show_sh {
            draw_sprite_subuv(
                HudSpriteId::ShieldFill,
                0.0,
                0.0,
                uf_shield,
                1.0,
                sx0,
                sy0,
                fill_x1,
                sy1,
                shield_fill_col,
            );
            if os_layer2 > 0.005 {
                let uf2 = 0.09 + 0.91 * os_layer2;
                let fx2 = sx0 + (((sx1 - sx0) as f32) * uf2 + 0.5) as i16;
                draw_sprite_subuv(
                    HudSpriteId::ShieldFill,
                    0.0,
                    0.0,
                    uf2,
                    1.0,
                    sx0,
                    sy0,
                    fx2,
                    sy1,
                    0xF44C_EE58, // Authentic Halo CE Overshield green layer
                );
            }
            if os_layer3 > 0.005 {
                let uf3 = 0.09 + 0.91 * os_layer3;
                let fx3 = sx0 + (((sx1 - sx0) as f32) * uf3 + 0.5) as i16;
                let col3 = if p.overshield_charge_ticks > 0 && ((world.tick_count / 3) & 1) == 0 {
                    0xFAFF_FFFF
                } else {
                    0xF498_FFF6 // Authentic Halo CE 3x gold-white shimmer layer
                };
                draw_sprite_subuv(
                    HudSpriteId::ShieldFill,
                    0.0,
                    0.0,
                    uf3,
                    1.0,
                    sx0,
                    sy0,
                    fx3,
                    sy1,
                    col3,
                );
            }
            draw_sprite(HudSpriteId::ShieldOutline, sx0, sy0, sx1, sy1, shield_out_col);
        }

        // 8 slanted health segments tucked neatly under the curved shield bar (`x: 371..443, y: 23..34`)
        let hx0 = 371i16;
        let hx1 = 443i16;
        let hy0 = 23i16;
        let hy1 = 34i16;
        let health_frac = (p.health / p.max_health.max(1.0)).clamp(0.0, 1.0);
        let lit_segs = if p.health <= 0.0 {
            0
        } else {
            ((health_frac * 8.0) + 0.49) as i32
        }
        .clamp(0, 8);
        let hp_pulse_phase = world.tick_count % 14;
        let hp_pulse = if hp_pulse_phase < 7 {
            (hp_pulse_phase as f32) / 7.0
        } else {
            ((14 - hp_pulse_phase) as f32) / 7.0
        };
        let health_col = if health_frac > 0.50 {
            HALO_CYAN_BRIGHT
        } else if health_frac > 0.25 {
            blend_abgr(HALO_AMBER, 0xF440_C8FF, hp_pulse * 0.45)
        } else {
            blend_abgr(HALO_LOW_HEALTH, 0xFF58_58FF, hp_pulse)
        };
        let health_bg_col = if health_frac <= 0.25 {
            blend_abgr(HALO_CYAN_DIM, 0x8C20_24B8, hp_pulse)
        } else {
            HALO_CYAN_DIM
        };
        let show_hp = (!world.hs_vm.loaded || world.hs_vm.hud_show_health) && (!world.hs_vm.hud_blink_health || blink_on);
        if show_hp {
            draw_sprite(HudSpriteId::HealthFill, hx0, hy0, hx1, hy1, health_bg_col);
            let uf_hp = 0.16 + 0.84 * (lit_segs as f32 / 8.0);
            let h_fill_x1 = hx0 + (((hx1 - hx0) as f32) * uf_hp + 0.5) as i16;
            draw_sprite_subuv(
                HudSpriteId::HealthFill,
                0.0,
                0.0,
                uf_hp,
                1.0,
                hx0,
                hy0,
                h_fill_x1,
                hy1,
                health_col,
            );
        }

        // Authentic Halo CE Top-Right Slanted Parallelogram MP Gametype & Team Indicator Box
        // positioned immediately to the left of the Shield & Health visor (`x: 308..364, y: 6..34`).
        // In Capture the Flag, always tint strictly to the player's actual Red (0) or Blue (1) team!
        if pack_format::campaign::MpMatchConfig::is_mp_mission(world.script_vm.mission_id) && show_sh {
            let badge_color = if matches!(
                world.mp_config.mode,
                pack_format::campaign::MpMode::CaptureTheFlag
                    | pack_format::campaign::MpMode::TeamOddball
            ) {
                p.team.min(1)
            } else {
                p.armor_color
            };
            draw_mp_gametype_badge(308, 6, world.mp_config.mode, badge_color);
        }

        // -----------------------------------------------------------------
        // 3. Bottom-Left: Exact Pixel-Center-Locked Circular Motion Tracker
        //    `RadarDish` (64x64) has geometric center at exact pixel `(31, 34)`
        //    with FOV cone radius `24px` -> disc, rim, pulse, cone & blips all share `(38, 234)`!
        // -----------------------------------------------------------------
        let (sy_yaw, cy_yaw) = sim_sin_cos(p.yaw);
        let no_radar = pack_format::campaign::MpMatchConfig::is_mp_mission(world.script_vm.mission_id)
            && world.mp_config.variant.no_radar();
        let show_radar = !no_radar && (!world.hs_vm.loaded || world.hs_vm.hud_show_radar) && (!world.hs_vm.hud_blink_radar || blink_on);
        let rcx = 38i16;
        let rcy = 234i16;
        let r_rad = 24i16;
        if show_radar {
        // Exact 48x48 pure circular glass disc matching FOV cone top edge
        draw_sprite(
            HudSpriteId::RadarDiscBg,
            rcx - r_rad,
            rcy - r_rad,
            rcx + r_rad,
            rcy + r_rad,
            0x6488_4810,
        );
        // Crisp outer rim locked to r = 24
        draw_sprite(
            HudSpriteId::RadarSweeper,
            rcx - r_rad,
            rcy - r_rad,
            rcx + r_rad,
            rcy + r_rad,
            0x84FF_CE58,
        );
        // Bungie FOV cone + player center dot + "15m" locked to exact pixel center (31, 34)!
        draw_sprite(
            HudSpriteId::RadarDish,
            rcx - 31,
            rcy - 34,
            rcx + 33,
            rcy + 30,
            0xE0FF_D870,
        );

        // Expanding circular radar sweep pulse dead-centered on `(rcx, rcy)`
        let sweep_t = ((world.tick_count % 48) as f32) / 48.0;
        let sr = (5.0 + sweep_t * ((r_rad - 5) as f32)) as i16;
        let sa = ((1.0 - sweep_t) * 155.0) as u32;
        let sweep_col = (sa << 24) | 0x00FF_DC70;
        draw_sprite(HudSpriteId::RadarSweeper, rcx - sr, rcy - sr, rcx + sr, rcy + sr, sweep_col);

        // Velocity-gated Motion Tracker blips (OpenCE §6.6)
        let radar_range_wu = 15.0f32 / 3.048;
        let inv_range = (r_rad as f32 - 4.0) / radar_range_wu;

        for (bi, b) in world.bipeds.iter().enumerate() {
            if bi == world.player_index || !world.is_visible_on_radar(bi) {
                continue;
            }
            let dx = b.pos[0] - p.pos[0];
            let dy = b.pos[1] - p.pos[1];
            let fwd = dx * cy_yaw + dy * sy_yaw;
            let right = dx * sy_yaw - dy * cy_yaw;
            if fwd * fwd + right * right > radar_range_wu * radar_range_wu {
                continue;
            }
            let bx = rcx + (right * inv_range) as i16;
            let by = rcy - (fwd * inv_range) as i16;
            let col = if b.team != p.team { HALO_ENEMY_RED } else { HALO_ALLY_YELLOW };
            draw_sprite(HudSpriteId::RadarBlip, bx - 3, by - 3, bx + 4, by + 4, col);
        }
        for v in &world.vehicles {
            if !v.active || v.speed_wu() < 0.25 {
                continue;
            }
            let dx = v.pos[0] - p.pos[0];
            let dy = v.pos[1] - p.pos[1];
            let fwd = dx * cy_yaw + dy * sy_yaw;
            let right = dx * sy_yaw - dy * cy_yaw;
            if fwd * fwd + right * right > radar_range_wu * radar_range_wu {
                continue;
            }
            let bx = rcx + (right * inv_range) as i16;
            let by = rcy - (fwd * inv_range) as i16;
            draw_sprite(HudSpriteId::RadarBlip, bx - 5, by - 5, bx + 5, by + 5, HALO_ALLY_YELLOW);
        }

        }

        // -----------------------------------------------------------------
        // 4. Center: Proportionally Scaled Bungie Weapon-Accurate Reticle
        // -----------------------------------------------------------------
        let cx = 240i16;
        let cy = 136i16;
        let friendly_hover = world.reticle_hover_friendly && world.reticle_hover_alpha > 0.25;
        let ret_col = if let Some((vi, seat)) = in_veh {
            let v = &world.vehicles[vi];
            if v.kind == halo_sim::vehicle::VehicleKind::Scorpion
                && seat == halo_sim::vehicle::SeatRole::Driver
                && v.boost_cooldown > 0
            {
                HALO_AMBER // 90mm tank cannon reloading indicator
            } else if world.aim_assist_active || world.last_shot_hit {
                HALO_RED_ALERT
            } else if friendly_hover {
                0xF058_EE60 // classic Halo CE friendly-target green reticle
            } else {
                HALO_CYAN_BRIGHT
            }
        } else if world.aim_assist_active || world.last_shot_hit {
            HALO_RED_ALERT
        } else if friendly_hover {
            0xF058_EE60
        } else {
            HALO_CYAN_BRIGHT
        };
        let (ret_id, r_half) = if !handheld_seat {
            if let Some((vi, _seat)) = in_veh {
                match world.vehicles[vi].kind {
                    halo_sim::vehicle::VehicleKind::Banshee => (HudSpriteId::ReticleBanshee, 20i16),
                    halo_sim::vehicle::VehicleKind::Ghost => (HudSpriteId::ReticleGhost, 22i16),
                    _ => (HudSpriteId::ReticleWarthog, 20i16),
                }
            } else {
                (HudSpriteId::ReticleWarthog, 20i16)
            }
        } else {
            match w.kind {
                WeaponKind::AssaultRifle => (HudSpriteId::ReticleAr, 18i16),
                WeaponKind::Pistol => (HudSpriteId::ReticlePistol, if p.scoped { 10i16 } else { 12i16 }),
                WeaponKind::PlasmaRifle => (HudSpriteId::ReticlePlasmaRifle, 18i16),
                WeaponKind::PlasmaPistol => (HudSpriteId::ReticlePlasmaPistol, 18i16),
                WeaponKind::SniperRifle => (HudSpriteId::ReticlePistol, 10i16),
                WeaponKind::Needler => (HudSpriteId::ReticlePlasmaPistol, 17i16),
                WeaponKind::RocketLauncher => (HudSpriteId::ReticleWarthog, 20i16),
                WeaponKind::Shotgun => (HudSpriteId::ReticleWarthog, 24i16),
            }
        };
        let warthog_driver_seat = matches!(
            in_veh,
            Some((vi, halo_sim::vehicle::SeatRole::Driver))
                if world.vehicles[vi].kind == halo_sim::vehicle::VehicleKind::Warthog
        );
        if !unarmed_hud && !warthog_driver_seat && (!world.hs_vm.loaded || world.hs_vm.hud_show_crosshair) {
            draw_sprite(ret_id, cx - r_half, cy - r_half, cx + r_half, cy + r_half, ret_col);
            // Crisp 3-tier Halo hitmarker tick: Hit (white-cyan), Shield Break (electric gold-cyan), Kill (crimson double-spoke)!
            if world.hitmarker_ticks > 0 {
                let ht = world.hitmarker_ticks as u32;
                let (max_t, base_rgb, spread, steps) = match world.hitmarker_kind {
                    halo_sim::HITMARKER_KILL => (12u32, 0x0038_48FF, 6i16, 5i16),
                    halo_sim::HITMARKER_SHIELD_BREAK => (10u32, 0x00FF_D838, 6i16, 4i16),
                    _ => (7u32, 0x00FF_FAEE, 5i16, 4i16),
                };
                let alpha = ((ht * 245) / max_t).min(245) << 24;
                let hm_col = alpha | base_rgb;
                sys::sceGuDisable(GuState::Texture2D);
                for step in 0..steps {
                    let d = spread + step;
                    draw_rect(cx - d - 1, cy - d - 1, cx - d + 1, cy - d + 1, hm_col);
                    draw_rect(cx + d - 1, cy - d - 1, cx + d + 1, cy - d + 1, hm_col);
                    draw_rect(cx - d - 1, cy + d - 1, cx - d + 1, cy + d + 1, hm_col);
                    draw_rect(cx + d - 1, cy + d - 1, cx + d + 1, cy + d + 1, hm_col);
                }
                if world.hitmarker_kind == halo_sim::HITMARKER_KILL {
                    // Subtle inner bright confirm tip on lethal kills
                    let tip = alpha | 0x0090_F0FF;
                    draw_rect(cx - 4, cy - 4, cx - 2, cy - 2, tip);
                    draw_rect(cx + 2, cy - 4, cx + 4, cy - 2, tip);
                    draw_rect(cx - 4, cy + 2, cx - 2, cy + 4, tip);
                    draw_rect(cx + 2, cy + 2, cx + 4, cy + 4, tip);
                }
                sys::sceGuEnable(GuState::Texture2D);
            }
        }
        // Authentic Bungie retail "2x" magnification badge right outside bottom-right curve of the circle
        if circular_2x_scope {
            draw_sprite(HudSpriteId::ScopeZoom2x, 307, 204, 326, 219, 0xBCFF_A432);
        }

        // -----------------------------------------------------------------
        // 5. Continuous 360-Degree Directional Crimson Hit Indicator Arc
        //    (Single 2-tri rotated sprite around reticle ellipse with crisp
        //    initial impact flash & smooth ease-out fade — 0 extra draw calls!)
        // -----------------------------------------------------------------
        if world.last_damage_ticks > 0 {
            let norm = (world.last_damage_ticks as f32 / 24.0).clamp(0.0, 1.0);
            // Smooth ease-out opacity + brief bright red-orange impact flash on first 4 ticks
            let alpha = ((norm * (1.35 - 0.35 * norm)) * 242.0).clamp(0.0, 242.0) as u32;
            let rgb = if world.last_damage_ticks >= 20 {
                0x0048_62FF // crisp initial impact flash (ABGR)
            } else {
                0x0024_1CFF // classic Halo CE deep crimson
            };
            let dcol = (alpha << 24) | rgb;
            let d_fwd = world.last_damage_dir[0] * cy_yaw + world.last_damage_dir[1] * sy_yaw;
            let d_right = world.last_damage_dir[0] * sy_yaw - world.last_damage_dir[1] * cy_yaw;
            let dlen = psp_math::sqrtf_approx(d_fwd * d_fwd + d_right * d_right);
            let (ux, uy) = if dlen > 1e-4 {
                (d_right / dlen, -d_fwd / dlen)
            } else {
                (0.0, 1.0)
            };
            let arc_x = (cx as f32) + ux * 70.0;
            let arc_y = (cy as f32) + uy * 52.0;
            let grow = 1.0 + 0.14 * norm;
            draw_sprite_rotated(
                HudSpriteId::DamageArc,
                arc_x,
                arc_y,
                42.0 * grow,
                9.5 * grow,
                ux,
                uy,
                dcol,
            );
        }

        // (MA5B live 3D digital ammo counter now renders directly on the 3D Assault Rifle display!)

        // -----------------------------------------------------------------
        // 7. 3D Projected Orange Halo CE Navpoint Chevron + Distance
        //    (In Firefight, `ctx.nav_target` is populated ONLY for the last <=3 straggler Covenant!)
        // -----------------------------------------------------------------
        if let Some(nt) = ctx.nav_target {
            let to = [
                nt[0] - ctx.cam_pos[0],
                nt[1] - ctx.cam_pos[1],
                nt[2] - ctx.cam_pos[2],
            ];
            let z_cam = to[0] * ctx.fwd[0] + to[1] * ctx.fwd[1] + to[2] * ctx.fwd[2];
            if z_cam > 1.2 {
                let x_cam = to[0] * ctx.right[0] + to[1] * ctx.right[1] + to[2] * ctx.right[2];
                let y_cam = to[0] * ctx.up[0] + to[1] * ctx.up[1] + to[2] * ctx.up[2];
                let aspect = 480.0 / 272.0;
                let nx = x_cam / (z_cam * ctx.half_tan_y * aspect);
                let ny = y_cam / (z_cam * ctx.half_tan_y);
                let sx = (240.0 + nx * 240.0).clamp(24.0, 412.0) as i16;
                let sy = (136.0 - ny * 136.0).clamp(44.0, 224.0) as i16;
                let dist_wu = psp_math::sqrtf_approx(to[0] * to[0] + to[1] * to[1] + to[2] * to[2]);
                let dist_m_tenths = (dist_wu * 3.048 * 10.0) as u32;
                if dist_m_tenths >= 25 {
                    draw_sprite(HudSpriteId::WaypointArrow, sx - 8, sy - 8, sx + 8, sy + 8, HALO_NAV_ORANGE);
                    draw_hud_distance(sx + 9, sy - 3, dist_m_tenths, HALO_NAV_ORANGE);
                }
            }
        }

        // 7b. Wave 3: 3D Projected CTF Flag / Home Base & King of the Hill Objective Waypoints
        if pack_format::campaign::MpMatchConfig::is_mp_mission(world.script_vm.mission_id)
            && world.mp_config.mode.is_objective()
        {
            let draw_obj_wp = |pos: [f32; 3], col: u32, min_m_tenths: u32| {
                let to = [
                    pos[0] - ctx.cam_pos[0],
                    pos[1] - ctx.cam_pos[1],
                    pos[2] - ctx.cam_pos[2],
                ];
                let dist_wu = psp_math::sqrtf_approx(to[0] * to[0] + to[1] * to[1] + to[2] * to[2]);
                let dist_m_tenths = (dist_wu * 3.048 * 10.0) as u32;
                if dist_m_tenths < min_m_tenths {
                    return;
                }
                let z_cam = to[0] * ctx.fwd[0] + to[1] * ctx.fwd[1] + to[2] * ctx.fwd[2];
                let x_cam = to[0] * ctx.right[0] + to[1] * ctx.right[1] + to[2] * ctx.right[2];
                let y_cam = to[0] * ctx.up[0] + to[1] * ctx.up[1] + to[2] * ctx.up[2];
                let (sx, sy) = if z_cam > 0.45 {
                    let aspect = 480.0 / 272.0;
                    let nx = x_cam / (z_cam * ctx.half_tan_y * aspect);
                    let ny = y_cam / (z_cam * ctx.half_tan_y);
                    (
                        (240.0 + nx * 240.0).clamp(24.0, 412.0) as i16,
                        (136.0 - ny * 136.0).clamp(46.0, 218.0) as i16,
                    )
                } else {
                    // Target is behind camera: clamp cleanly to left/right edge so player knows where to turn.
                    (if x_cam >= 0.0 { 412i16 } else { 24i16 }, 196i16)
                };
                draw_sprite(HudSpriteId::WaypointArrow, sx - 8, sy - 8, sx + 8, sy + 8, col);
                draw_hud_distance(sx + 9, sy - 3, dist_m_tenths, col);
            };

            match world.mp_config.mode {
                pack_format::campaign::MpMode::CaptureTheFlag => {
                    let my_team = (p.team as usize).min(1);
                    let enemy_team = 1 - my_team;
                    let obj = &world.mp_objective;
                    if obj.is_carrying_flag(world.player_index).is_some() {
                        // Carrying enemy flag: emerald SCORE waypoint on own home base!
                        let b = obj.flags[my_team].base_pos;
                        draw_obj_wp([b[0], b[1], b[2] + 1.35], 0xFF60_FF78, 12);
                    } else {
                        // Guide toward enemy flag (or escort teammate carrying it)
                        let ef = obj.flags[enemy_team];
                        let ecol = if ef.state == halo_net::play::objective::FLAG_CARRIED {
                            0xFF70_FF90 // Teammate carrying: emerald escort marker
                        } else if enemy_team == 0 {
                            0xFF48_68FF // Red flag target (ABGR)
                        } else {
                            0xFFFF_B048 // Blue flag target (ABGR)
                        };
                        draw_obj_wp([ef.pos[0], ef.pos[1], ef.pos[2] + 1.35], ecol, 15);
                    }
                    // Alert waypoint on own flag whenever stolen or dropped away from base!
                    let mf = obj.flags[my_team];
                    if mf.state != halo_net::play::objective::FLAG_AT_BASE {
                        let alert_col = if ((world.tick_count / 6) & 1) == 0 {
                            0xFF38_38FF
                        } else {
                            0xFF50_E8FF
                        };
                        draw_obj_wp([mf.pos[0], mf.pos[1], mf.pos[2] + 1.45], alert_col, 10);
                    }
                }
                pack_format::campaign::MpMode::KingOfTheHill
                | pack_format::campaign::MpMode::CrazyKing => {
                    let obj = &world.mp_objective;
                    let hill = obj.active_hill(world.script_vm.mission_id);
                    let hpos = hill.nav_target;
                    let hcol = if obj.hill_owner == world.player_index as i8 {
                        0xFF58_FF78 // Emerald: You control the hill
                    } else if obj.hill_owner == halo_net::play::objective::HILL_CONTESTED {
                        if ((world.tick_count / 5) & 1) == 0 { 0xFF38_38FF } else { 0xFF48_D8FF }
                    } else if obj.hill_owner >= 0 {
                        0xFF44_58FF // Crimson-orange: Enemy controls the hill
                    } else {
                        0xFF40_E0FF // Halo Gold: Neutral hill
                    };
                    draw_obj_wp([hpos[0], hpos[1], hpos[2] + 1.20], hcol, 24);
                }
                pack_format::campaign::MpMode::Oddball
                | pack_format::campaign::MpMode::TeamOddball => {
                    let obj = &world.mp_objective;
                    let ball = obj.ball;
                    if !(ball.state == halo_net::play::objective::FLAG_CARRIED
                        && ball.carrier as usize == world.player_index)
                    {
                        let bcol = if ball.state == halo_net::play::objective::FLAG_CARRIED {
                            let ci = ball.carrier as usize;
                            let same_team = world.mp_config.mode.is_team()
                                && ci < halo_sim::MAX_BIPEDS
                                && world.bipeds[ci].team == p.team;
                            if same_team {
                                0xFF68_FF88 // Emerald: Escort teammate carrying Oddball
                            } else if ((world.tick_count / 6) & 1) == 0 {
                                0xFF40_48FF // Pulsing crimson: Kill enemy Oddball carrier!
                            } else {
                                0xFF58_E0FF
                            }
                        } else {
                            0xFF48_E8FF // Halo Gold: Loose Oddball skull
                        };
                        draw_obj_wp([ball.pos[0], ball.pos[1], ball.pos[2] + 1.15], bcol, 14);
                    }
                }
                _ => {}
            }
        }

        end_hud_atlas();
    }

    // ---------------------------------------------------------------------
    // 8. Razor-Sharp Crystal-Clear 2x M6D Pistol Tactical Scope (NO blur, NO box seams!)
    // ---------------------------------------------------------------------
    if p.scoped || p.zoom_level > 0 {
        sys::sceGuDisable(GuState::DepthTest);
        sys::sceGuDisable(GuState::CullFace);
        sys::sceGuDisable(GuState::Texture2D);
        sys::sceGuEnable(GuState::Blend);
        sys::sceGuBlendFunc(
            BlendOp::Add,
            BlendFactor::SrcAlpha,
            BlendFactor::OneMinusSrcAlpha,
            0,
            0,
        );
        let sc = 0xE8FF_D860;
        let st = 0x98FF_C44C;
        if w.kind == WeaponKind::SniperRifle {
            // Iconic Halo CE SRS99C-S2 AM Optical Sniper Scope (`2X` / `10X` double zoom!)
            let mask = 0xC80C_0804;
            draw_rect(0, 0, 480, 32, mask);
            draw_rect(0, 240, 480, 272, mask);
            draw_rect(0, 32, 64, 240, mask);
            draw_rect(416, 32, 480, 240, mask);
            // Outer optical frame & diagonal corner brackets
            draw_rect(64, 32, 416, 34, sc);
            draw_rect(64, 238, 416, 240, sc);
            draw_rect(64, 32, 66, 240, sc);
            draw_rect(414, 32, 416, 240, sc);
            // Precision mil-dot crosshairs & elevation stadia ticks
            draw_rect(72, 136, 226, 137, st);
            draw_rect(254, 136, 408, 137, st);
            draw_rect(240, 40, 241, 122, st);
            draw_rect(240, 150, 241, 232, st);
            for off in [-64i16, -44, -24, 24, 44, 64] {
                draw_rect(234, 136 + off, 247, 137 + off, st);
            }
            for off in [-96i16, -64, -32, 32, 64, 96] {
                draw_rect(240 + off, 131, 241 + off, 142, st);
            }
            // Precision center red/cyan optical target dot
            let dot_col = if world.aim_assist_active { HALO_RED_ALERT } else { 0xFF60_FFFF };
            draw_rect(239, 135, 242, 138, dot_col);
            sys::sceGuDisable(GuState::Blend);
            sys::sceGuEnable(GuState::DepthTest);
            sys::sceGuEnable(GuState::CullFace);
            let ztxt = if p.zoom_level >= 2 { "10X" } else { "2X" };
            draw_text_hud_compact(378, 40, HALO_CYAN_BRIGHT, ztxt);
            draw_text_hud_compact(74, 40, HALO_CYAN_BRIGHT, "SRS99C-S2 AM");
        } else {
            // M6D Pistol 2x Scope uses the authentic circular dark outer vignette + crisp black
            // rim (`draw_circular_scope_mask`) + Bungie retail "2x" sprite + blue Pistol circle reticle.
            sys::sceGuDisable(GuState::Blend);
            sys::sceGuEnable(GuState::DepthTest);
            sys::sceGuEnable(GuState::CullFace);
            if w.kind == WeaponKind::RocketLauncher {
                draw_text_hud_compact(154, 48, 0xB8FF_A432, "M41 SPNKr");
            }
        }
    }

    // ---------------------------------------------------------------------
    // 8b. 3D Head-Anchored Player Nametag (Floats Above Target's Head, Smooth Fade-Out)
    // ---------------------------------------------------------------------
    if world.reticle_hover_alpha > 0.02
        && p.health > 0.0
        && world.mp_winner < 0
        && !world.fp_weapon.unarmed
        && (!world.hs_vm.loaded || world.hs_vm.hud_show_crosshair)
    {
        if let Some(hpos) = ctx.hover_world_pos {
            let rel = [
                hpos[0] - ctx.cam_pos[0],
                hpos[1] - ctx.cam_pos[1],
                hpos[2] - ctx.cam_pos[2],
            ];
            let z = rel[0] * ctx.fwd[0] + rel[1] * ctx.fwd[1] + rel[2] * ctx.fwd[2];
            if z > 0.18 {
                let x = rel[0] * ctx.right[0] + rel[1] * ctx.right[1] + rel[2] * ctx.right[2];
                let y = rel[0] * ctx.up[0] + rel[1] * ctx.up[1] + rel[2] * ctx.up[2];
                let hty = ctx.half_tan_y.max(0.05);
                let htx = hty * (480.0 / 272.0);
                let sx = 240.0 + (x / (z * htx)) * 240.0;
                let sy = 136.0 - (y / (z * hty)) * 136.0;
                if sx >= -30.0 && sx <= 510.0 && sy >= 18.0 && sy <= 254.0 {
                    use pack_format::campaign::MP_BOT_NAMES;
                    let is_net_mp = world.mp_config.team1_bots == 0
                        && world.mp_config.team2_bots == 0
                        && (0..halo_net::play::MAX_PLAYERS).filter(|&i| world.bipeds[i].is_player).count() >= 2;
                    let hi = world.reticle_hover_biped_idx as usize;
                    let hover_name = if is_net_mp && hi < halo_net::play::MAX_PLAYERS {
                        mp_seat_name(hi, true, world.player_index, world.reticle_hover_name_id)
                    } else {
                        MP_BOT_NAMES[(world.reticle_hover_name_id as usize) % MP_BOT_NAMES.len()]
                    };
                    let hover_tag = if is_net_mp && hi < halo_net::play::MAX_PLAYERS && world.reticle_hover_friendly {
                        mp_seat_tag(hi, true, world.player_index)
                    } else {
                        ""
                    };
                    let mut hover_buf = StackBuf::<28>::new();
                    let hover_name = tagged_label(&mut hover_buf, hover_name, hover_tag);
                    let tw = ((measure_text(hover_name, false) as i32 * 78) / 100) as i16;
                    let nx = ((sx as i16) - tw / 2).clamp(8, 472 - tw.max(1));
                    let ny = ((sy as i16) - 10).clamp(24, 242);
                    let alpha = ((world.reticle_hover_alpha.clamp(0.0, 1.0) * 244.0) as u32) << 24;
                    // Authentic Halo luminous icy sky-blue for teammates (`#94D4FF`), crisp Halo coral-red for enemies (`#FF8478`)
                    let rgb = if world.reticle_hover_friendly { 0x00FF_D494 } else { 0x0078_84FF };
                    draw_text_hud_compact(nx, ny, alpha | rgb, hover_name);
                }
            }
        }
    }

    // ---------------------------------------------------------------------
    // 9. Compact Bungie HUD Prompts, Status & Understated Chapter Titles
    // ---------------------------------------------------------------------
    let ammo_status_vis = !is_mp_dead
        && !world.fp_weapon.unarmed
        && handheld_seat
        && (p.reload_timer > 0 || (w.mag_ammo == 0 && w.reserve_ammo == 0) || low_mag_prompt(w));
    if ammo_status_vis {
        if p.reload_timer > 0 {
            draw_text_hud_compact(12, 46, HALO_AMBER, "Reloading...");
        } else if w.mag_ammo == 0 && w.reserve_ammo == 0 {
            draw_text_hud_compact(12, 46, HALO_RED_ALERT, "No Ammo");
        } else if low_mag_prompt(w) {
            draw_text_hud_compact(12, 46, HALO_AMBER, "Low Ammo");
        }
    }

    if !is_mp_dead && p.max_shield > 0.0 && p.shield < 12.0 && ((world.tick_count / 8) & 1) == 0 {
        draw_text_hud_compact(386, 37, HALO_RED_ALERT, "Shield Low");
    }

    // Authentic understated Halo CE floating chapter/objective text (compact 0.78x Bungie font!)
    let bkind = world.script_vm.banner_kind;
    if !is_mp_dead && !world.firefight.active && bkind != 0 && world.script_vm.banner_ticks > 0 {
        let m = mission_by_id(world.script_vm.mission_id);

        match bkind {
            BANNER_CHAPTER => {
                if !is_mp && !world.hs_vm.loaded {
                    draw_text_hud_compact(14, 192, 0xE4FF_EC98, m.title);
                }
            }
            BANNER_OBJECTIVE => {
                if !world.hs_vm.loaded {
                    let obj = if is_mp && warmup_hud().active {
                        "WARMUP - NOT SCORED"
                    } else if is_mp {
                        match world.mp_config.mode {
                            pack_format::campaign::MpMode::CaptureTheFlag => "CAPTURE THE ENEMY FLAG",
                            pack_format::campaign::MpMode::KingOfTheHill
                            | pack_format::campaign::MpMode::CrazyKing => "CONTROL THE HILL",
                            pack_format::campaign::MpMode::Oddball => "HOLD THE ODDBALL TO SCORE",
                            pack_format::campaign::MpMode::TeamOddball => "TEAM ODDBALL - HOLD THE SKULL",
                            pack_format::campaign::MpMode::SlayerFfa => "SLAYER - SCORE KILLS TO WIN",
                            pack_format::campaign::MpMode::TeamSlayer => "TEAM SLAYER - ELIMINATE ENEMIES",
                            pack_format::campaign::MpMode::Firefight => {
                                if world.script_vm.mission_id == pack_format::campaign::FIREFIGHT_SPARK_MISSION_ID {
                                    "FLOOD FIREFIGHT - SURVIVE"
                                } else {
                                    "COVENANT FIREFIGHT - SURVIVE"
                                }
                            }
                        }
                    } else {
                        world.script_vm.current_objective_text()
                    };
                    if is_mp && warmup_hud().active {
                        // Keep clear of the chat toast feed (y=170..210).
                        draw_text_hud_compact(14, 150, HALO_AMBER, obj);
                    } else {
                        draw_text_hud_compact(14, 192, HALO_CYAN_BRIGHT, obj);
                    }
                }
            }
            BANNER_CHECKPOINT => {
                let is_mp = pack_format::campaign::MpMatchConfig::is_mp_mission(world.script_vm.mission_id);
                if !is_mp {
                    let help_vis = world.hs_vm.loaded && world.hs_vm.show_help_text && !world.hs_vm.cinematic_active && !world.hs_vm.help_str().is_empty();
                    let cy_chk = if help_vis { 76 } else if world.fp_weapon.unarmed { 18 } else { 56 };
                    draw_text_hud_compact(14, cy_chk, 0xE880_FFA0, "Checkpoint... Done");
                }
            }
            BANNER_MISSION_COMPLETE => {
                let is_mp = pack_format::campaign::MpMatchConfig::is_mp_mission(world.script_vm.mission_id);
                if !is_mp {
                    let txt = "MISSION COMPLETE";
                    let tw = ((measure_text(txt, false) as f32) * 0.78) as i16;
                    draw_text_hud_compact(240 - tw / 2, 120, HALO_AMBER, txt);
                }
            }
            _ => {}
        }
    }

    // Phase 10D: Authentic 1:1 Halo CE top-left HUD state message & pickup feed
    // Line 1 (State Message): `Hold [btn] to swap for <HOLO ICON>`, `Hold [btn] to pick up <HOLO ICON>`,
    //                         or `Press [btn] to switch to <HOLO ICON>` when current weapon is empty.
    // Line 2 (Item Feed):     `Picked up <N> rounds for ...` / `Picked up a ...` with smooth Halo CE fadeout.
    // Mirrors `ChupathingyCE` `hud.c` + `hud_messaging.c` so pickup toasts NEVER hide the swap prompt!
    let mut state_prompt_active = false;
    let prompt_y: i16 = if ammo_status_vis { 59 } else { 51 };
    let obj_carrying = world.mp_objective.is_carrying_objective_weapon(world.player_index);
    if !is_mp_dead && p.health > 0.0 && handheld_seat && !obj_carrying {
        if world.pickup_hud.prompt_active {
            let sub = world.pickup_hud.prompt_weapon_sub;
            let use_b = world.controls.bindings[Action::Use as usize].primary;
            let use_verb = world.controls.action_verb(Action::Use);
            let action_phrase = if world.fp_weapon.unarmed {
                "to pick up"
            } else {
                "to swap for"
            };
            let mut pbuf = StackBuf::<64>::new();
            let _ = write!(&mut pbuf, "{} [{}] {}", use_verb, button_name(use_b), action_phrase);
            draw_weapon_msg_prompt(14, prompt_y, pbuf.as_str(), sub);
            state_prompt_active = true;
        } else if !world.fp_weapon.unarmed && w.mag_ammo == 0 && w.reserve_ammo == 0 {
            let other_idx = 1usize - (p.active_weapon as usize).min(1);
            let other = p.weapons[other_idx];
            if other.mag_ammo > 0 || other.reserve_ammo > 0 {
                let sw_b = world.controls.bindings[Action::ChangeWeapon as usize].primary;
                let mut pbuf = StackBuf::<64>::new();
                let _ = write!(&mut pbuf, "Press [{}] to switch to", button_name(sw_b));
                draw_weapon_msg_prompt(14, prompt_y, pbuf.as_str(), other.kind as u8);
                state_prompt_active = true;
            }
        }
    }

    if !is_mp_dead && world.pickup_hud.flash_ticks > 0 {
        let mut fbuf = StackBuf::<64>::new();
        let amt = world.pickup_hud.flash_amount;
        match world.pickup_hud.flash_kind {
            1 => {
                let _ = fbuf.write_str("Picked up a health pack");
            }
            2 => {
                let _ = fbuf.write_str("Picked up an overshield");
            }
            3 => {
                let wlabel = match world.pickup_hud.flash_equip_sub {
                    pack_format::prop_pack::EQIP_SUB_AR_AMMO => Some("assault rifle"),
                    pack_format::prop_pack::EQIP_SUB_PISTOL_AMMO => Some("pistol"),
                    pack_format::prop_pack::EQIP_SUB_SNIPER_AMMO => Some("sniper rifle"),
                    pack_format::prop_pack::EQIP_SUB_NEEDLER_AMMO => Some("needler"),
                    pack_format::prop_pack::EQIP_SUB_ROCKET_AMMO => Some("rocket launcher"),
                    pack_format::prop_pack::EQIP_SUB_SHOTGUN_AMMO => Some("shotgun"),
                    _ => None,
                };
                match (wlabel, amt) {
                    (Some(name), n) if n > 0 => {
                        let _ = write!(&mut fbuf, "Picked up {} rounds for {}", n, name);
                    }
                    (Some(name), _) => {
                        let _ = write!(&mut fbuf, "Picked up {} ammo", name);
                    }
                    _ => {
                        let _ = fbuf.write_str("Picked up ammo");
                    }
                }
            }
            4 => {
                let _ = fbuf.write_str("Picked up a fragmentation grenade");
            }
            5 => {
                let msg = match world.pickup_hud.flash_weapon_sub {
                    1 => "Picked up a pistol",
                    2 => "Picked up a plasma rifle",
                    3 => "Picked up a plasma pistol",
                    4 => "Picked up a sniper rifle",
                    5 => "Picked up a needler",
                    6 => "Picked up a rocket launcher",
                    7 => "Picked up a shotgun",
                    _ => "Picked up an assault rifle",
                };
                let _ = fbuf.write_str(msg);
            }
            6 => {
                let _ = fbuf.write_str("Picked up a plasma grenade");
            }
            7 => {
                let _ = fbuf.write_str("Picked up active camouflage");
            }
            _ => {}
        }
        if !fbuf.as_str().is_empty() {
            let chk_vis = world.script_vm.banner_kind == BANNER_CHECKPOINT && world.script_vm.banner_ticks > 0;
            let py_flash = if state_prompt_active {
                prompt_y + 18
            } else if chk_vis {
                70
            } else if ammo_status_vis {
                59
            } else {
                53
            };
            // Retail Halo CE (`hud_messaging.c:1858`): smooth quadratic fade-out over the final 20 ticks.
            let fade = if world.pickup_hud.flash_ticks < 20 {
                let t = (world.pickup_hud.flash_ticks as f32) / 20.0;
                t * t
            } else {
                1.0
            };
            let base_rgb: u32 = match world.pickup_hud.flash_kind {
                2 => 0x0078_FF88, // Overshield green
                7 => 0x00F0_F4FF, // Active Camo ice-white
                _ => 0x00FF_BA75, // Retail Halo CE `hudg.text_color` (R=117, G=186, B=255)
            };
            let alpha = ((232.0 * fade) as u32).clamp(16, 232);
            draw_text_hud_compact(14, py_flash, (alpha << 24) | base_rgb, fbuf.as_str());
        }
    }

    if p.health <= 0.0 && !world.firefight.active {
        if is_mp {
            let mut sbuf = StackBuf::<64>::new();
            let mut scol = HALO_CYAN_BRIGHT;
            if let Some(spec_idx) = world.spectate_target.filter(|&i| world.can_spectate_biped(i)) {
                let is_net_mp = world.mp_config.team1_bots == 0
                    && world.mp_config.team2_bots == 0
                    && (0..6).filter(|&i| world.bipeds[i].is_player).count() >= 2;
                let sname = mp_seat_name(spec_idx, is_net_mp, world.player_index, world.bipeds[spec_idx].name_id);
                let stag = mp_seat_tag(spec_idx, is_net_mp, world.player_index);
                let mut nbuf = StackBuf::<28>::new();
                let _ = write!(&mut sbuf, "SPECTATING {}   [L] / [R]", tagged_label(&mut nbuf, sname, stag));
            } else if world.has_spectate_candidates() {
                scol = 0xD8FF_D25C;
                let _ = write!(&mut sbuf, "[L] / [R] SPECTATE");
            }
            if !sbuf.as_str().is_empty() {
                let stxt = sbuf.as_str();
                let sw = ((measure_text(stxt, false) as f32) * 0.78) as i16;
                let sx = (240 - sw / 2).clamp(24, (456 - sw).max(24));
                sys::sceGuDisable(GuState::DepthTest);
                sys::sceGuDisable(GuState::CullFace);
                sys::sceGuDisable(GuState::Texture2D);
                sys::sceGuEnable(GuState::Blend);
                sys::sceGuBlendFunc(BlendOp::Add, BlendFactor::SrcAlpha, BlendFactor::OneMinusSrcAlpha, 0, 0);
                draw_rect(sx - 6, 224, sx + sw + 6, 238, 0x982A_1406);
                sys::sceGuEnable(GuState::DepthTest);
                sys::sceGuEnable(GuState::CullFace);
                draw_text_hud_compact(sx, 227, scol, stxt);
            }
            let secs = ((world.respawn_timer as u32) + 29) / 30;
            let mut rbuf = StackBuf::<40>::new();
            let _ = write!(&mut rbuf, "Respawning in {}...", secs.max(1));
            let txt = rbuf.as_str();
            let tw = ((measure_text(txt, false) as f32) * 0.78) as i16;
            draw_text_hud_compact(240 - tw / 2, 244, 0xE8D8_DCD8, txt);
        } else {
            let txt = "Reverting to Checkpoint...";
            let tw = ((measure_text(txt, false) as f32) * 0.78) as i16;
            draw_text_hud_compact(240 - tw / 2, 102, HALO_RED_ALERT, txt);
        }
    } else if in_veh.is_none() {
        for v in &world.vehicles {
            if !v.active || v.kind == halo_sim::vehicle::VehicleKind::Pelican || v.kind == halo_sim::vehicle::VehicleKind::CovenantDropship {
                continue;
            }
            let vc = v.com_world();
            let dx = vc[0] - p.pos[0];
            let dy = vc[1] - p.pos[1];
            let dz = vc[2] - p.pos[2];
            let max_r = if v.is_flipped() {
                2.75f32
            } else if v.kind == halo_sim::vehicle::VehicleKind::Scorpion {
                2.85f32
            } else {
                2.4f32
            };
            if dx * dx + dy * dy + dz * dz <= max_r * max_r {
                let vact = if v.is_flipped() {
                    "flip Warthog"
                } else {
                    match v.kind {
                        halo_sim::vehicle::VehicleKind::Warthog => "drive Warthog",
                        halo_sim::vehicle::VehicleKind::Ghost => "pilot Ghost",
                        halo_sim::vehicle::VehicleKind::Scorpion => {
                            if v.seats[0] < 0 { "drive Scorpion" } else { "ride Scorpion tread" }
                        }
                        _ => "pilot Banshee",
                    }
                };
                let use_b = world.controls.bindings[Action::Use as usize].primary;
                let use_verb = world.controls.action_verb(Action::Use);
                let mut vbuf = StackBuf::<64>::new();
                let _ = write!(&mut vbuf, "{} [{}] to {}", use_verb, button_name(use_b), vact);
                let msg = vbuf.as_str();
                let tw = ((measure_text(msg, false) as f32) * 0.78) as i16;
                draw_text_hud_compact(240 - tw / 2, 232, HALO_CYAN_BRIGHT, msg);
                break;
            }
        }
    }

    // Phase 10E: Retail `hmt ` HUD help prompt dynamically adapted to player's active controls + 2-line wrap!
    if world.hs_vm.loaded && world.hs_vm.show_help_text && !world.hs_vm.cinematic_active {
        let raw_ht = world.hs_vm.help_str();
        if !raw_ht.is_empty() {
            let mut hbuf = StackBuf::<128>::new();
            format_help_with_controls(raw_ht, &world.controls, &mut hbuf);
            let ht = hbuf.as_str();
            let col = if world.hs_vm.help_flash && ((world.tick_count / 10) & 1) == 0 {
                0xF0FF_F4A0
            } else {
                HALO_CYAN_BRIGHT
            };
            let hy = if world.fp_weapon.unarmed { 40 } else { 52 };
            if ht.len() <= 54 {
                draw_text_hud_compact(14, hy, col, ht);
            } else {
                let split = ht.as_bytes()[..54]
                    .iter()
                    .rposition(|&b| b == b' ')
                    .unwrap_or(54);
                let l1 = ht[..split].trim_end();
                let l2 = ht[split..].trim_start();
                draw_text_hud_compact(14, hy, col, l1);
                if !l2.is_empty() {
                    draw_text_hud_compact(14, hy + 13, col, l2);
                }
            }
        }
    }

    // Always-visible sleek MP Team/FFA/CTF/KotH Score Ticker + Objective Callout Banner + Death-Cam Leaderboard!
    if is_mp {
        if !is_mp_dead {
            let cfg = world.mp_config;
            let mut sbuf = StackBuf::<72>::new();
            let mut ticker_col = 0xF0FF_EA96u32;
            match cfg.mode {
                pack_format::campaign::MpMode::TeamSlayer => {
                    let c1 = pack_format::campaign::MP_COLOR_NAMES[(cfg.team1_color as usize) % pack_format::campaign::MP_COLOR_COUNT];
                    let c2 = pack_format::campaign::MP_COLOR_NAMES[(cfg.team2_color as usize) % pack_format::campaign::MP_COLOR_COUNT];
                    let _ = write!(&mut sbuf, "{} {} - {} {}  (TO {})", c1, world.mp_scores[0], world.mp_scores[1], c2, cfg.score_limit);
                }
                pack_format::campaign::MpMode::CaptureTheFlag => {
                    let mut t0 = StackBuf::<16>::new();
                    let mut t1 = StackBuf::<16>::new();
                    for (idx, dst) in [(0usize, &mut t0), (1usize, &mut t1)] {
                        let fl = world.mp_objective.flags[idx];
                        match fl.state {
                            halo_net::play::objective::FLAG_CARRIED => { let _ = write!(dst, "TAKEN"); }
                            halo_net::play::objective::FLAG_DROPPED => {
                                let rem = ((fl.reset_ticks as u32) + 29) / 30;
                                let _ = write!(dst, "DROP {}s", rem.max(1));
                            }
                            _ => { let _ = write!(dst, "BASE"); }
                        }
                    }
                    let _ = write!(
                        &mut sbuf,
                        "CTF  RED {} [{}] - [{}] {} BLUE  (TO {})",
                        world.mp_objective.ctf_scores[0],
                        t0.as_str(),
                        t1.as_str(),
                        world.mp_objective.ctf_scores[1],
                        cfg.score_limit
                    );
                }
                pack_format::campaign::MpMode::KingOfTheHill
                | pack_format::campaign::MpMode::CrazyKing => {
                    let status = if world.mp_objective.hill_owner == world.player_index as i8 {
                        ticker_col = 0xFF68_FF88;
                        "CONTROLLED"
                    } else if world.mp_objective.hill_owner == halo_net::play::objective::HILL_CONTESTED {
                        ticker_col = if ((world.tick_count / 6) & 1) == 0 { 0xFF50_58FF } else { 0xFF60_E8FF };
                        "CONTESTED"
                    } else if world.mp_objective.hill_owner >= 0 {
                        ticker_col = 0xFF60_88FF;
                        "ENEMY HILL"
                    } else {
                        "NEUTRAL"
                    };
                    if cfg.mode.hill_moves() {
                        let move_s = (world.mp_objective.hill_move_ticks + 29) / 30;
                        let _ = write!(&mut sbuf, "{}  |  MOVE {}s", status, move_s);
                    } else {
                        let _ = write!(&mut sbuf, "{}", status);
                    }
                }
                pack_format::campaign::MpMode::Oddball => {
                    let ball = world.mp_objective.ball;
                    let my_secs = world.mp_objective.ball_seconds[world.player_index];
                    let status = if ball.state == halo_net::play::objective::FLAG_CARRIED {
                        if ball.carrier as usize == world.player_index {
                            ticker_col = 0xFF68_FF88;
                            "YOU HOLD"
                        } else {
                            ticker_col = 0xFF60_88FF;
                            "CARRIED"
                        }
                    } else if ball.state == halo_net::play::objective::FLAG_DROPPED {
                        "DROPPED"
                    } else {
                        "LOOSE"
                    };
                    let _ = write!(
                        &mut sbuf,
                        "ODDBALL  {}s  [{}]  (TO {}s)",
                        my_secs, status, cfg.score_limit
                    );
                }
                pack_format::campaign::MpMode::TeamOddball => {
                    let ball = world.mp_objective.ball;
                    let status = if ball.state == halo_net::play::objective::FLAG_CARRIED {
                        let ci = ball.carrier as usize;
                        if ci == world.player_index {
                            ticker_col = 0xFF68_FF88;
                            "YOU"
                        } else if ci < halo_sim::MAX_BIPEDS && world.bipeds[ci].team == 0 {
                            ticker_col = 0xFF68_78FF;
                            "RED"
                        } else {
                            ticker_col = 0xFFFF_C868;
                            "BLUE"
                        }
                    } else {
                        "LOOSE"
                    };
                    let _ = write!(
                        &mut sbuf,
                        "ODDBALL  RED {}s - {}s BLUE  [{}]  (TO {}s)",
                        world.mp_objective.ball_team_scores[0],
                        world.mp_objective.ball_team_scores[1],
                        status,
                        cfg.score_limit
                    );
                }
                pack_format::campaign::MpMode::SlayerFfa => {
                    let _ = write!(&mut sbuf, "SLAYER  K:{}  D:{}  (TO {})", world.bipeds[world.player_index].kills, world.bipeds[world.player_index].deaths, cfg.score_limit);
                }
                pack_format::campaign::MpMode::Firefight => {}
            }
            let wu = warmup_hud();
            let mut wbar = StackBuf::<72>::new();
            if wu.active {
                format_warmup_bar(&mut wbar, &wu);
                ticker_col = HALO_AMBER;
            }
            let stxt = if wu.active { wbar.as_str() } else { sbuf.as_str() };
            let sw = ((measure_text(stxt, false) as f32) * 0.78) as i16;
            let sx = (240 - sw / 2).clamp(80, (470 - sw).max(80));
            sys::sceGuDisable(GuState::DepthTest);
            sys::sceGuDisable(GuState::CullFace);
            sys::sceGuDisable(GuState::Texture2D);
            sys::sceGuEnable(GuState::Blend);
            sys::sceGuBlendFunc(BlendOp::Add, BlendFactor::SrcAlpha, BlendFactor::OneMinusSrcAlpha, 0, 0);
            draw_rect(sx - 6, 253, sx + sw + 6, 267, 0x982A_1406);

            // Centered CTF / KotH Objective Callout Banner (`RED TEAM SCORED!`, `HILL MOVED!`, etc.)
            let btxt = if world.mp_objective.banner_ticks > 0 {
                halo_sim::objective::objective_banner_text(world.mp_objective.banner)
            } else {
                ""
            };
            let mut bx = 240i16;
            let mut bcol = 0xFF60_EAFFu32;
            if !btxt.is_empty() {
                let bw = ((measure_text(btxt, false) as f32) * 0.78) as i16;
                bx = (240 - bw / 2).clamp(40, (440 - bw).max(40));
                bcol = match world.mp_objective.banner {
                    halo_sim::objective::OBJ_BANNER_RED_TAKEN
                    | halo_sim::objective::OBJ_BANNER_RED_DROPPED
                    | halo_sim::objective::OBJ_BANNER_RED_RETURNED
                    | halo_sim::objective::OBJ_BANNER_RED_SCORED
                    | halo_sim::objective::OBJ_BANNER_YOU_HAVE_RED_FLAG => 0xFF68_78FF,
                    halo_sim::objective::OBJ_BANNER_BLUE_TAKEN
                    | halo_sim::objective::OBJ_BANNER_BLUE_DROPPED
                    | halo_sim::objective::OBJ_BANNER_BLUE_RETURNED
                    | halo_sim::objective::OBJ_BANNER_BLUE_SCORED
                    | halo_sim::objective::OBJ_BANNER_YOU_HAVE_BLUE_FLAG => 0xFFFF_C868,
                    halo_sim::objective::OBJ_BANNER_HILL_CONTROLLED => 0xFF70_FF88,
                    halo_sim::objective::OBJ_BANNER_HILL_CONTESTED => 0xFF58_68FF,
                    _ => 0xFF60_EAFF,
                };
                draw_rect(bx - 10, 42, bx + bw + 10, 57, 0xB832_1808);
                draw_rect(bx - 10, 42, bx + bw + 10, 43, bcol);
                draw_rect(bx - 10, 56, bx + bw + 10, 57, bcol);
            }

            sys::sceGuDisable(GuState::Blend);
            sys::sceGuEnable(GuState::DepthTest);
            sys::sceGuEnable(GuState::CullFace);
            draw_text_hud_compact(sx, 256, ticker_col, stxt);
            if !btxt.is_empty() {
                draw_text_hud_compact(bx, 45, bcol, btxt);
            }
        }

        // Warmup Arena: amber top-center WARMUP pill + shared chat toast feed (y=170..210).
        {
            let wu = warmup_hud();
            if wu.active {
                draw_warmup_overlay(&wu, is_mp_dead);
            }
        }

        // Authentic Halo CE MP Kill Feed ("<Victim> was killed by <Killer>"),
        // personal kill banner ("You killed <Name>"), and Kill-Streak Medal Icons!
        draw_mp_combat_feed_and_medals(world);

        // Classic Halo CE transparent orbiting death-cam quick leaderboard (`Red leads Blue 19 to 11` + Place/Name/Score)
        if is_mp_dead {
            draw_mp_death_leaderboard(world);
        }
    }

    // Firefight Mode HUD (Halo a30 enclosed Covenant survival waves — ODST / Reach parity)
    if world.firefight.active {
        use halo_sim::firefight::{
            FF_BANNER_BONUS_COMPLETE, FF_BANNER_BONUS_ROUND, FF_BANNER_FLOOD_BONUS_ROUND,
            FF_BANNER_FLOOD_REINFORCEMENTS, FF_BANNER_FLOOD_WAVE_START, FF_BANNER_LAST_LIFE,
            FF_BANNER_ROUND_COMPLETE, FF_BANNER_SET_COMPLETE, FF_BANNER_SKULL_CATCH,
            FF_BANNER_SKULL_MYTHIC, FF_BANNER_SKULL_TOUGH_LUCK, FF_SKULL_CATCH,
            FF_SKULL_GRUNT_BIRTHDAY, FF_SKULL_MYTHIC, FF_SKULL_TOUGH_LUCK,
        };
        let ff = world.firefight;
        // Render earned skill / multi-kill / spree medals cleanly on mid-left HUD!
        draw_mp_combat_feed_and_medals(world);

        let mut line1 = StackBuf::<40>::new();
        let mut line2 = StackBuf::<40>::new();
        if ff.bonus_round {
            let secs = ((ff.bonus_ticks as u32) + 29) / 30;
            let _ = write!(&mut line1, "Bonus Round: {}s", secs);
            let _ = write!(&mut line2, "2X Score");
        } else {
            if ff.set > 1 {
                let _ = write!(
                    &mut line1,
                    "Set {}  Round: {} / {}",
                    ff.set,
                    ff.round,
                    halo_sim::firefight::FF_ROUNDS_PER_SET
                );
            } else {
                let _ = write!(
                    &mut line1,
                    "Round: {} / {}",
                    ff.round,
                    halo_sim::firefight::FF_ROUNDS_PER_SET
                );
            }
            if ff.intermission_ticks > 0 {
                let secs = ((ff.intermission_ticks as u32) + 29) / 30;
                let _ = write!(&mut line2, "Next Wave: {}s", secs.max(1));
            } else {
                let _ = write!(&mut line2, "Wave: {}", ff.wave);
            }
        }
        let l1_txt = line1.as_str();
        let l2_txt = line2.as_str();
        let l1_w = ((measure_text(l1_txt, false) as f32) * 0.78) as i16;
        let l2_w = ((measure_text(l2_txt, false) as f32) * 0.78) as i16;
        // Clean floating 2-line Round / Wave readout positioned bottom-center
        // (clean open gap between radar and held weapon — zero enemy count, zero opaque box!).
        let rw_cx = 220i16;
        let l1_x = (rw_cx - l1_w / 2).clamp(96, (380 - l1_w).max(96));
        let l2_x = (rw_cx - l2_w / 2).clamp(96, (380 - l2_w).max(96));
        let rw_col = if ff.bonus_round { HALO_AMBER } else { 0xF2F2_F6FAu32 };
        let bar_accent = if ff.bonus_round { HALO_AMBER } else { 0xFF60_EAFFu32 };

        // Subtle floating Score & Lives right-aligned beneath the shield bar (no opaque box)
        let mut score_buf = StackBuf::<24>::new();
        let mut lives_buf = StackBuf::<24>::new();
        let my_ff_score = if ff.coop_online {
            ff.player_scores[world.player_index.min(halo_net::play::firefight::FF_MAX_PLAYERS - 1)]
        } else {
            ff.score
        };
        let _ = write!(&mut score_buf, "Score: {}", my_ff_score);
        let _ = write!(&mut lives_buf, "Lives: {}", ff.lives);
        let score_txt = score_buf.as_str();
        let lives_txt = lives_buf.as_str();
        let score_w = ((measure_text(score_txt, false) as f32) * 0.78) as i16;
        let lives_w = ((measure_text(lives_txt, false) as f32) * 0.78) as i16;
        let score_x = (468 - score_w).max(320);
        let lives_x = (468 - lives_w).max(320);
        let lives_col = if ff.lives <= 1 && !ff.bonus_round {
            HALO_RED_ALERT
        } else {
            0xE8E8_F4FFu32
        };

        // Active ODST/Reach Skulls badge (top-center subtle amber pill)
        // Flood Firefight (`ff_spark`) shows Flood-specific Skull names (`FRENZIED`, `BLOATED`, `MYTHIC`, `POPCORN`).
        let is_spark_sk = world.script_vm.mission_id == pack_format::campaign::FIREFIGHT_SPARK_MISSION_ID;
        let mut skull_buf = StackBuf::<64>::new();
        if ff.skulls != 0 && !ff.game_over {
            let _ = write!(&mut skull_buf, "SKULLS:");
            if (ff.skulls & FF_SKULL_TOUGH_LUCK) != 0 {
                let _ = write!(&mut skull_buf, "{}", if is_spark_sk { " FRENZIED" } else { " TOUGH LUCK" });
            }
            if (ff.skulls & FF_SKULL_CATCH) != 0 {
                let _ = write!(&mut skull_buf, "{}", if is_spark_sk { " BLOATED" } else { " CATCH" });
            }
            if (ff.skulls & FF_SKULL_MYTHIC) != 0 { let _ = write!(&mut skull_buf, " MYTHIC"); }
            if (ff.skulls & FF_SKULL_GRUNT_BIRTHDAY) != 0 {
                let _ = write!(&mut skull_buf, "{}", if is_spark_sk { " POPCORN" } else { " BIRTHDAY" });
            }
        }
        let sk_txt = skull_buf.as_str();
        let sk_w = if !sk_txt.is_empty() {
            ((measure_text(sk_txt, false) as f32) * 0.72) as i16
        } else {
            0
        };
        let sk_x = (240 - sk_w / 2).clamp(32, (448 - sk_w).max(32));

        let btxt = if ff.banner_ticks > 0 && !ff.game_over {
            halo_sim::firefight::firefight_banner_text_for(ff.banner_kind, is_spark_sk)
        } else {
            ""
        };
        let mut bx = 240i16;
        let mut bw = 0i16;
        let bcol = match ff.banner_kind {
            FF_BANNER_LAST_LIFE => 0xFF48_58FFu32,
            FF_BANNER_ROUND_COMPLETE | FF_BANNER_SET_COMPLETE | FF_BANNER_BONUS_COMPLETE => 0xFF70_FF98u32,
            FF_BANNER_FLOOD_WAVE_START | FF_BANNER_FLOOD_REINFORCEMENTS => 0xFF68_F488u32,
            FF_BANNER_BONUS_ROUND
            | FF_BANNER_FLOOD_BONUS_ROUND
            | FF_BANNER_SKULL_TOUGH_LUCK
            | FF_BANNER_SKULL_CATCH
            | FF_BANNER_SKULL_MYTHIC => HALO_AMBER,
            _ => 0xFF60_EAFFu32,
        };
        if !btxt.is_empty() {
            bw = ((measure_text(btxt, false) as f32) * 0.78) as i16;
            bx = (240 - bw / 2).clamp(40, (440 - bw).max(40));
        }

        let is_spark_ff = world.script_vm.mission_id == pack_format::campaign::FIREFIGHT_SPARK_MISSION_ID;
        let warn_txt = if ff.boundary_warn_ticks > 0 && !ff.game_over {
            if is_spark_ff {
                "CONTAINMENT ZONE - RETURN TO HOLD"
            } else {
                "CONTAINMENT ZONE - RETURN TO FORT"
            }
        } else {
            ""
        };
        let mut wx = 240i16;
        let mut ww = 0i16;
        if !warn_txt.is_empty() {
            ww = ((measure_text(warn_txt, false) as f32) * 0.78) as i16;
            wx = (240 - ww / 2).clamp(32, (448 - ww).max(32));
        }

        let mut rbuf = StackBuf::<48>::new();
        let mut rx = 240i16;
        let mut rw = 0i16;
        if !ff.game_over && world.player().health <= 0.0 && world.respawn_timer > 0 {
            let secs = ((world.respawn_timer as u32) + 29) / 30;
            if ff.bonus_round {
                let _ = write!(&mut rbuf, "RESPAWNING IN {}s  (NO LIFE LOSS)", secs.max(1));
            } else if ff.coop_online && ff.lives == 0 {
                let _ = write!(&mut rbuf, "DOWNED - REVIVE ON WAVE CLEAR");
            } else {
                let _ = write!(&mut rbuf, "RESPAWNING IN {}s   LIVES: {}", secs.max(1), ff.lives);
            }
            rw = ((measure_text(rbuf.as_str(), false) as f32) * 0.78) as i16;
            rx = (240 - rw / 2).clamp(40, (440 - rw).max(40));
        }

        sys::sceGuDisable(GuState::DepthTest);
        sys::sceGuDisable(GuState::CullFace);
        sys::sceGuDisable(GuState::Texture2D);
        sys::sceGuEnable(GuState::Blend);
        sys::sceGuBlendFunc(BlendOp::Add, BlendFactor::SrcAlpha, BlendFactor::OneMinusSrcAlpha, 0, 0);

        if !sk_txt.is_empty() {
            draw_rect(sk_x - 6, 6, sk_x + sk_w + 6, 18, 0x9024_1206);
            draw_rect(sk_x - 6, 6, sk_x + sk_w + 6, 7, HALO_AMBER);
        }
        if !btxt.is_empty() {
            draw_rect(bx - 10, 41, bx + bw + 10, 59, 0xB832_1808);
            draw_rect(bx - 10, 41, bx + bw + 10, 42, bcol);
            draw_rect(bx - 10, 58, bx + bw + 10, 59, bcol);
        }
        if !warn_txt.is_empty() {
            draw_rect(wx - 8, 64, wx + ww + 8, 78, 0xB820_1040);
            draw_rect(wx - 8, 64, wx + ww + 8, 65, 0xFF60_EAFF);
        }
        if !rbuf.as_str().is_empty() {
            draw_rect(rx - 8, 124, rx + rw + 8, 139, 0xC020_1208);
            draw_rect(rx - 8, 124, rx + rw + 8, 125, bar_accent);
        }

        if ff.game_over {
            // Centered Firefight Game Over summary card
            draw_rect(96, 66, 384, 210, 0xD820_1006);
            draw_rect(96, 66, 384, 68, 0xFF58_D8FF);
            draw_rect(96, 208, 384, 210, 0xFF58_D8FF);
            draw_rect(96, 66, 98, 210, 0xFF58_D8FF);
            draw_rect(382, 66, 384, 210, 0xFF58_D8FF);
        }

        sys::sceGuDisable(GuState::Blend);
        sys::sceGuEnable(GuState::DepthTest);
        sys::sceGuEnable(GuState::CullFace);

        if !ff.game_over {
            // Clean boxless 2-line Round / Wave readout (bottom-center, subtle drop shadow)
            draw_text_hud_compact(l1_x + 1, 243, 0x9000_0000, l1_txt);
            draw_text_hud_compact(l1_x, 242, rw_col, l1_txt);
            draw_text_hud_compact(l2_x + 1, 255, 0x9000_0000, l2_txt);
            draw_text_hud_compact(l2_x, 254, rw_col, l2_txt);

            // Subtle floating Score & Lives under shield bar
            draw_text_hud_compact(score_x + 1, 51, 0x8000_0000, score_txt);
            draw_text_hud_compact(score_x, 50, 0xE8E8_F4FF, score_txt);
            draw_text_hud_compact(lives_x + 1, 63, 0x8000_0000, lives_txt);
            draw_text_hud_compact(lives_x, 62, lives_col, lives_txt);
        }
        if !sk_txt.is_empty() {
            draw_text_hud_compact(sk_x, 8, HALO_AMBER, sk_txt);
        }
        if !btxt.is_empty() {
            draw_text_hud_compact(bx, 45, bcol, btxt);
        }
        if !warn_txt.is_empty() {
            draw_text_hud_compact(wx, 67, 0xFF88_F2FF, warn_txt);
        }
        if !rbuf.as_str().is_empty() {
            draw_text_hud_compact(rx, 127, 0xFFE8_F8FF, rbuf.as_str());
        }
        // Floating ODST / Reach Score Popups (`+250 ELITE`, `+50 HEADSHOT`, `+200 BIRTHDAY!`)
        if !ff.game_over {
            let mut row = 0i16;
            for pop in &ff.popups {
                if pop.kind != 0 && pop.ttl_ticks > 0 {
                    let lbl = halo_sim::firefight::firefight_popup_label(pop.kind);
                    if !lbl.is_empty() {
                        let mut pbuf = StackBuf::<32>::new();
                        let _ = write!(&mut pbuf, "+{} {}", pop.points, lbl);
                        let pw = ((measure_text(pbuf.as_str(), false) as f32) * 0.78) as i16;
                        let px = (468 - pw).max(300);
                        let pcol = match pop.kind {
                            halo_sim::firefight::FF_POPUP_BIRTHDAY
                            | halo_sim::firefight::FF_POPUP_BONUS_CLEAR => HALO_AMBER,
                            halo_sim::firefight::FF_POPUP_HEADSHOT
                            | halo_sim::firefight::FF_POPUP_ROUND_CLEAR => 0xFF70_FF98u32,
                            halo_sim::firefight::FF_POPUP_FLOOD_COMBAT
                            | halo_sim::firefight::FF_POPUP_FLOOD_CARRIER
                            | halo_sim::firefight::FF_POPUP_FLOOD_INFECTION => 0xFF78_FFA0u32,
                            _ => 0xFFE8_F8FFu32,
                        };
                        draw_text_hud_compact(px, 78 + row * 12, pcol, pbuf.as_str());
                        row += 1;
                    }
                }
            }
        }
        if ff.game_over {
            draw_text_hud_compact(186, 76, 0xFF58_68FF, "FIREFIGHT OVER");
            let mut l1 = StackBuf::<48>::new();
            let mut l2 = StackBuf::<48>::new();
            let mut l3 = StackBuf::<48>::new();
            let _ = write!(&mut l1, "REACHED:  SET {}  ROUND {}  WAVE {}", ff.set, ff.round, ff.wave);
            let _ = write!(&mut l2, "SCORE:    {}   (WAVES CLEARED: {})", ff.score, ff.total_waves_cleared);
            let _ = write!(&mut l3, "KILLS:    {}   HEADSHOTS: {}", ff.kills, ff.headshots);
            draw_text_hud_compact(114, 102, 0xFFE8_F8FF, l1.as_str());
            draw_text_hud_compact(114, 122, 0xFF68_FFAA, l2.as_str());
            draw_text_hud_compact(114, 142, 0xFFE8_F8FF, l3.as_str());
            draw_text_hud_compact(118, 184, 0xFF60_EAFF, "[X] PLAY AGAIN     [O] MAIN MENU");
        }
    }

    // Iconic Halo CE emerald-green teleporter arrival screen flash (`OpenCE game_engine.c:4030-4036`)!
    if world.teleport_flash_ticks > 0 {
        let a = (((world.teleport_flash_ticks as u32) * 172) / 26).min(172);
        let fcol = (a << 24) | 0x0058_FF58; // r=0.35, g=1.0, b=0.35 (ABGR)
        sys::sceGuDisable(GuState::Texture2D);
        sys::sceGuDisable(GuState::DepthTest);
        sys::sceGuEnable(GuState::Blend);
        sys::sceGuBlendFunc(BlendOp::Add, BlendFactor::SrcAlpha, BlendFactor::OneMinusSrcAlpha, 0, 0);
        crate::font::draw_rect(0, 0, 480, 272, fcol);
    }

    if world.hs_vm.loaded && (world.hs_vm.letterbox || world.hs_vm.fade_alpha > 0.01 || world.hs_vm.title_ticks > 0) {
        draw_cinematic_overlay(world);
    }

    state
}

/// Phase 10E: Authentic Halo CE cutscene overlay (letterbox bars, fade_in/fade_out tint, chapter title, Start skip hint).
pub unsafe fn draw_cinematic_overlay(world: &World) {
    let hs = &world.hs_vm;
    sys::sceGuDisable(GuState::Fog);
    sys::sceGuDisable(GuState::Texture2D);
    sys::sceGuDisable(GuState::AlphaTest);
    sys::sceGuDisable(GuState::DepthTest);
    sys::sceGuDepthMask(1);
    sys::sceGuDisable(GuState::CullFace);
    sys::sceGuEnable(GuState::Blend);
    sys::sceGuBlendFunc(
        BlendOp::Add,
        BlendFactor::SrcAlpha,
        BlendFactor::OneMinusSrcAlpha,
        0,
        0,
    );

    // 1. Full-screen fade_in / fade_out tint (black or white flash-in like a10 Cryo / a30 Bumblebee crash!)
    if hs.fade_alpha > 0.01 {
        let a = ((hs.fade_alpha.clamp(0.0, 1.0) * 255.0) as u32) << 24;
        let abgr = a
            | ((hs.fade_rgb[2] as u32) << 16)
            | ((hs.fade_rgb[1] as u32) << 8)
            | (hs.fade_rgb[0] as u32);
        crate::font::draw_rect(0, 0, 480, 272, abgr);
    }

    let title = if hs.title_ticks > 0 { hs.title_str() } else { "" };

    // 2. Classic 2.35:1 cinema letterbox bars (34 px top & bottom)
    if hs.letterbox {
        crate::font::draw_rect(0, 0, 480, 34, 0xFF00_0000);
        crate::font::draw_rect(0, 238, 480, 272, 0xFF00_0000);
        if hs.skip_active {
            // Keep bottom-right free for Bungie's chapter title card (1:1 Halo CE layout!)
            let sx = if !title.is_empty() { 14 } else { 364 };
            draw_text_hud_compact(sx, 249, 0xA8AA_C2DC, "START: SKIP");
        }
    }

    // 3. Retail Bungie chapter title card (bottom-right inside letterbox bar, e.g. "Flawless Cowboy")
    if !title.is_empty() {
        let alpha_f = if hs.title_ticks < 20 {
            (hs.title_ticks as f32) / 20.0
        } else if hs.title_total > hs.title_ticks && (hs.title_total - hs.title_ticks) < 20 {
            ((hs.title_total - hs.title_ticks) as f32) / 20.0
        } else {
            1.0
        };
        let a = ((alpha_f.clamp(0.0, 1.0) * 245.0) as u32) << 24;
        // Exact rendered width of `draw_text_hud_compact` (proportional glyphs at 78% scale -> flush against right margin!)
        let est_w = ((crate::font::measure_text(title, false) as i32 * 78) / 100) as i16;
        let tx = (470 - est_w).max(16);
        let ty = if hs.letterbox { 244 } else { 224 };
        draw_text_hud_compact(tx, ty, a | 0x00F4_F2EA, title);
    }

    sys::sceGuEnable(GuState::DepthTest);
    sys::sceGuDepthMask(0);
    sys::sceGuDisable(GuState::Blend);
    sys::sceGuEnable(GuState::CullFace);
}

fn low_mag_prompt(w: halo_sim::WeaponSlot) -> bool {
    match w.kind {
        WeaponKind::AssaultRifle => w.mag_ammo <= 10,
        WeaponKind::Pistol => w.mag_ammo <= 2,
        WeaponKind::SniperRifle => w.mag_ammo <= 1,
        WeaponKind::Needler => w.mag_ammo <= 5,
        WeaponKind::RocketLauncher => w.mag_ammo == 0,
        WeaponKind::Shotgun => w.mag_ammo <= 3,
        WeaponKind::PlasmaRifle | WeaponKind::PlasmaPistol => w.mag_ammo <= 15,
    }
}

/// Render an authentic 1:1 Halo CE top-left weapon state prompt (`"Hold [■] to swap for <ICON>"`,
/// `"Hold [■] to pick up <ICON>"`, or `"Press [D-Right] to switch to <ICON>"`) with the glowing
/// holographic Bungie weapon bitmap from `ui\hud\bitmaps\combined\hud_msg_icons`.
unsafe fn draw_weapon_msg_prompt(x: i16, y: i16, prefix: &str, weapon_sub: u8) {
    // Authentic retail Halo CE `hudg.messaging.state_color` (`R=0.459, G=0.729, B=1.0`, crisp HUD alpha).
    const HALO_MSG_STATE_COLOR: u32 = 0xECFF_BA75;
    draw_text_hud_compact(x, y, HALO_MSG_STATE_COLOR, prefix);
    let prefix_w = ((measure_text(prefix, false) as f32) * 0.78 + 0.5) as i16;
    let icon_x = x + prefix_w + 5;
    let icon_id = HudSpriteId::weapon_msg_icon(weapon_sub);
    if let Some(rc) = sprite_rect(icon_id) {
        if begin_hud_atlas() {
            let iw = rc.w as i16;
            let ih = rc.h as i16;
            let cy = y + 5;
            let iy0 = (cy - ih / 2).max(2);
            let iy1 = iy0 + ih;
            // Pass 1: Crisp ice-blue translucent hologram body (stays legible on bright daylight terrain).
            draw_sprite(icon_id, icon_x, iy0, icon_x + iw, iy1, 0xB4FF_C87A);
            // Pass 2: Halo CE `_shader_framebuffer_blend_function_alpha_multiply_add` additive glow!
            sys::sceGuBlendFunc(
                BlendOp::Add,
                BlendFactor::SrcAlpha,
                BlendFactor::Fix,
                0,
                0x00FF_FFFF,
            );
            draw_sprite(icon_id, icon_x, iy0, icon_x + iw, iy1, 0xD8FF_EAB8);
            // Real PSP hardware invariant (§1c): always restore SrcAlpha/OneMinusSrcAlpha after Fix blend!
            sys::sceGuBlendFunc(
                BlendOp::Add,
                BlendFactor::SrcAlpha,
                BlendFactor::OneMinusSrcAlpha,
                0,
                0,
            );
            end_hud_atlas();
            return;
        }
    }
    // Graceful text fallback if running with an older un-recooked `packs/ui/hud.hpak`.
    let wname = match weapon_sub {
        1 => "Pistol",
        2 => "Plasma Rifle",
        3 => "Plasma Pistol",
        4 => "Sniper Rifle",
        5 => "Needler",
        6 => "Rocket Launcher",
        7 => "Shotgun",
        _ => "Assault Rifle",
    };
    draw_text_hud_compact(icon_x, y, HALO_MSG_STATE_COLOR, wname);
}

unsafe fn draw_mp_medal_icon(x: i16, y: i16, kind: u8) {
    use halo_sim::{
        MEDAL_BACKSMACK, MEDAL_DOUBLE_KILL, MEDAL_FIRST_STRIKE, MEDAL_HEADSHOT,
        MEDAL_KILLING_SPREE, MEDAL_KILLTACULAR, MEDAL_RUNNING_RIOT, MEDAL_SPLATTER, MEDAL_STICKY,
        MEDAL_TRIPLE_KILL,
    };
    let (rim, fill, accent) = match kind {
        MEDAL_DOUBLE_KILL => (0xFFE8_C060, 0xE896_4818, 0xFF60_EAFF),   // Cobalt & Gold (2 stars)
        MEDAL_TRIPLE_KILL => (0xFFF0_D070, 0xE8B4_3810, 0xFF50_F0FF),   // Royal Blue & Gold (3 stars)
        MEDAL_KILLTACULAR => (0xFF70_EAFF, 0xE8A8_2868, 0xFF80_FFFF),   // Purple & Gold (4-star diamond)
        MEDAL_KILLING_SPREE => (0xFF58_D8FF, 0xE820_28B0, 0xFF50_E8FF), // Crimson & Gold (Spree chevron)
        MEDAL_RUNNING_RIOT => (0xFF40_B8FF, 0xE818_48D8, 0xFF68_FFFF),  // Fiery Red-Orange (Double chevron)
        MEDAL_FIRST_STRIKE => (0xFF48_E8FF, 0xE818_68A8, 0xFFFF_FFFF),  // Gold & White lightning bolt
        MEDAL_HEADSHOT => (0xFF50_50F0, 0xE824_2468, 0xFFE8_F0FF),      // Crimson & Silver crosshair
        MEDAL_STICKY => (0xFFFF_DC48, 0xE898_3810, 0xFFFF_F490),        // Electric Plasma Blue orb
        MEDAL_BACKSMACK => (0xFFD0_D8E0, 0xE830_4050, 0xFF40_C8FF),     // Steel & Gold blade
        MEDAL_SPLATTER => (0xFF38_94FF, 0xE818_3478, 0xFF80_F0FF),      // Amber & Charcoal impact
        _ => (0xFFE0_C060, 0xE060_3818, 0xFFFF_FFFF),
    };
    // Crisp 18x18 octagonal Halo CE medallion shield
    draw_rect(x + 2, y, x + 16, y + 18, rim);
    draw_rect(x, y + 2, x + 18, y + 16, rim);
    draw_rect(x + 3, y + 2, x + 15, y + 16, fill);
    draw_rect(x + 2, y + 3, x + 16, y + 15, fill);
    // Inner emblem stars / chevrons / skill glyphs
    let draw_star = |cx: i16, cy: i16, c: u32| {
        draw_rect(cx - 1, cy - 2, cx + 2, cy + 3, c);
        draw_rect(cx - 2, cy - 1, cx + 3, cy + 2, c);
    };
    match kind {
        MEDAL_DOUBLE_KILL => {
            draw_star(x + 6, y + 9, accent);
            draw_star(x + 12, y + 9, accent);
        }
        MEDAL_TRIPLE_KILL => {
            draw_star(x + 9, y + 5, accent);
            draw_star(x + 5, y + 12, accent);
            draw_star(x + 13, y + 12, accent);
        }
        MEDAL_KILLTACULAR => {
            draw_star(x + 9, y + 4, accent);
            draw_star(x + 4, y + 9, accent);
            draw_star(x + 14, y + 9, accent);
            draw_star(x + 9, y + 14, accent);
        }
        MEDAL_KILLING_SPREE => {
            draw_rect(x + 4, y + 11, x + 14, y + 13, accent);
            draw_rect(x + 6, y + 9, x + 12, y + 11, accent);
            draw_star(x + 9, y + 6, 0xFF80_FFFF);
        }
        MEDAL_RUNNING_RIOT => {
            draw_rect(x + 4, y + 12, x + 14, y + 14, accent);
            draw_rect(x + 5, y + 8, x + 13, y + 10, accent);
            draw_star(x + 9, y + 5, 0xFFFF_FFFF);
        }
        MEDAL_FIRST_STRIKE => {
            // Crisp vertical lightning bolt
            draw_rect(x + 9, y + 3, x + 12, y + 8, accent);
            draw_rect(x + 6, y + 7, x + 12, y + 10, accent);
            draw_rect(x + 6, y + 10, x + 9, y + 15, accent);
        }
        MEDAL_HEADSHOT => {
            // Precision reticle crosshair + center bullseye dot
            draw_rect(x + 8, y + 3, x + 10, y + 7, accent);
            draw_rect(x + 8, y + 11, x + 10, y + 15, accent);
            draw_rect(x + 3, y + 8, x + 7, y + 10, accent);
            draw_rect(x + 11, y + 8, x + 15, y + 10, accent);
            draw_rect(x + 8, y + 8, x + 10, y + 10, 0xFF40_40FF);
        }
        MEDAL_STICKY => {
            // Glowing Covenant plasma grenade core + 4 sparks
            draw_rect(x + 6, y + 6, x + 12, y + 12, accent);
            draw_rect(x + 7, y + 7, x + 11, y + 11, 0xFFFF_FFFF);
            draw_rect(x + 8, y + 3, x + 10, y + 5, accent);
            draw_rect(x + 8, y + 13, x + 10, y + 15, accent);
            draw_rect(x + 3, y + 8, x + 5, y + 10, accent);
            draw_rect(x + 13, y + 8, x + 15, y + 10, accent);
        }
        MEDAL_BACKSMACK => {
            // Diagonal melee slash / assassin blade
            draw_rect(x + 4, y + 12, x + 8, y + 14, accent);
            draw_rect(x + 6, y + 10, x + 10, y + 12, accent);
            draw_rect(x + 8, y + 8, x + 12, y + 10, accent);
            draw_rect(x + 10, y + 5, x + 14, y + 8, 0xFFFF_FFFF);
        }
        MEDAL_SPLATTER => {
            // Vehicle tire / forward impact bars
            draw_rect(x + 4, y + 5, x + 14, y + 7, accent);
            draw_rect(x + 4, y + 8, x + 14, y + 10, 0xFFFF_FFFF);
            draw_rect(x + 4, y + 11, x + 14, y + 13, accent);
        }
        _ => {}
    }
}

unsafe fn draw_mp_combat_feed_and_medals(world: &World) {
    use halo_sim::{
        MEDAL_BACKSMACK, MEDAL_DOUBLE_KILL, MEDAL_FIRST_STRIKE, MEDAL_HEADSHOT,
        MEDAL_KILLING_SPREE, MEDAL_KILLTACULAR, MEDAL_RUNNING_RIOT, MEDAL_SPLATTER, MEDAL_STICKY,
        MEDAL_TRIPLE_KILL,
    };
    use pack_format::campaign::MP_BOT_NAMES;

    let is_net_mp = world.mp_config.team1_bots == 0
        && world.mp_config.team2_bots == 0
        && (0..6).filter(|&i| world.bipeds[i].is_player).count() >= 2;
    let name_for = |nid: u8, is_player: bool| -> &'static str {
        if is_net_mp {
            mp_seat_name(nid as usize, true, world.player_index, nid)
        } else if is_player {
            mp_seat_name(world.player_index, false, world.player_index, nid)
        } else {
            MP_BOT_NAMES[(nid as usize) % MP_BOT_NAMES.len()]
        }
    };

    // 1. Personal kill / death banner ("You killed <Victim>" / "You were killed by <Killer>")
    if world.mp_you_killed_ticks > 0 {
        let vname = if is_net_mp {
            mp_seat_name(world.mp_you_killed_name_id as usize, true, world.player_index, world.mp_you_killed_name_id)
        } else {
            MP_BOT_NAMES[(world.mp_you_killed_name_id as usize) % MP_BOT_NAMES.len()]
        };
        let mut kb = StackBuf::<48>::new();
        let _ = write!(&mut kb, "You killed {}", vname);
        draw_text_hud_compact(14, 72, 0xFF90_F4FF, kb.as_str());
    } else if world.mp_killed_by_ticks > 0 {
        let kname = if is_net_mp {
            mp_seat_name(world.mp_killed_by_name_id as usize, true, world.player_index, world.mp_killed_by_name_id)
        } else {
            MP_BOT_NAMES[(world.mp_killed_by_name_id as usize) % MP_BOT_NAMES.len()]
        };
        let mut kb = StackBuf::<48>::new();
        let _ = write!(&mut kb, "You were killed by {}", kname);
        draw_text_hud_compact(14, 72, 0xFF78_94FF, kb.as_str());
    }

    // 2. Kill-streak & multi-kill medal badges + callout banner (mid-left, crisp & non-overlapping)
    let mut active_medals = [0u8; halo_sim::MAX_MP_MEDALS];
    let mut mcnt = 0usize;
    for m in &world.mp_medals {
        if m.kind != 0 && m.ttl_ticks > 0 && mcnt < active_medals.len() {
            active_medals[mcnt] = m.kind;
            mcnt += 1;
        }
    }
    if mcnt > 0 {
        sys::sceGuDisable(GuState::DepthTest);
        sys::sceGuDisable(GuState::CullFace);
        sys::sceGuDisable(GuState::Texture2D);
        sys::sceGuEnable(GuState::Blend);
        sys::sceGuBlendFunc(BlendOp::Add, BlendFactor::SrcAlpha, BlendFactor::OneMinusSrcAlpha, 0, 0);
        for i in 0..mcnt {
            draw_mp_medal_icon(14 + (i as i16) * 22, 88, active_medals[i]);
        }
        sys::sceGuDisable(GuState::Blend);
        sys::sceGuEnable(GuState::DepthTest);
        sys::sceGuEnable(GuState::CullFace);

        let top_txt = match active_medals[0] {
            MEDAL_DOUBLE_KILL => "DOUBLE KILL!",
            MEDAL_TRIPLE_KILL => "TRIPLE KILL!",
            MEDAL_KILLTACULAR => "KILLTACULAR!",
            MEDAL_KILLING_SPREE => "KILLING SPREE!",
            MEDAL_RUNNING_RIOT => "RUNNING RIOT!",
            MEDAL_FIRST_STRIKE => "FIRST STRIKE!",
            MEDAL_HEADSHOT => "HEADSHOT!",
            MEDAL_STICKY => "STICK!",
            MEDAL_BACKSMACK => "BACKSMACK!",
            MEDAL_SPLATTER => "SPLATTER!",
            _ => "",
        };
        if !top_txt.is_empty() {
            let tx = 14 + (mcnt as i16) * 22 + 4;
            let tcol = match active_medals[0] {
                MEDAL_KILLING_SPREE | MEDAL_RUNNING_RIOT | MEDAL_HEADSHOT => 0xFF60_D0FF,
                MEDAL_STICKY => 0xFFFF_E450,
                MEDAL_KILLTACULAR | MEDAL_FIRST_STRIKE => 0xFF80_FFFF,
                _ => 0xFF70_EAFF,
            };
            draw_text_hud_compact(tx, 93, tcol, top_txt);
        }
    }

    // 2b. Live Multiplayer Join / Leave Event Notice ("<NAME> LEFT THE GAME", "<NAME> JOINED THE GAME")
    if world.mp_notice_ticks > 0 && world.mp_notice_kind != 0 {
        let seat = (world.mp_notice_seat as usize).min(halo_net::play::MAX_PLAYERS - 1);
        let who = mp_seat_name(seat, true, world.player_index, world.mp_notice_seat);
        let mut nbuf = StackBuf::<48>::new();
        let rgb: u32 = match world.mp_notice_kind {
            halo_net::play::ARENA_EVENT_JOINED => {
                let _ = write!(&mut nbuf, "{} JOINED THE GAME", who);
                0x0088_FF88 // crisp Halo green-cyan (ABGR)
            }
            halo_net::play::ARENA_EVENT_LEFT_BOT => {
                let _ = write!(&mut nbuf, "{} LEFT - BOT JOINED", who);
                0x0058_D8FF // warm Halo gold-amber (ABGR)
            }
            halo_net::play::ARENA_EVENT_LEFT => {
                let _ = write!(&mut nbuf, "{} LEFT THE GAME", who);
                0x0058_C8FF // crisp Halo amber (ABGR)
            }
            k @ 10..=15 => {
                let msg = halo_menu::QUICK_CHAT_MESSAGES[(k - 10) as usize];
                let _ = write!(&mut nbuf, "{}: {}", who, msg);
                0x00FF_EE40 // crisp Halo cyan-white (ABGR)
            }
            _ => 0,
        };
        if rgb != 0 {
            let alpha = if world.mp_notice_ticks < 20 {
                ((world.mp_notice_ticks as u32 * 240) / 20).min(240)
            } else {
                240
            };
            draw_text_hud_compact(14, 121, (alpha << 24) | rgb, nbuf.as_str());
        }
    }

    // 3. Compact 3-line Halo CE Kill Feed (`CHIEF [SHOTGUN] NOBLE SIX`) above motion tracker
    let mut fy = 136i16;
    let mut shown_kf = 0usize;
    for e in &world.mp_kill_feed {
        if !e.active || e.ttl_ticks == 0 || shown_kf >= 3 {
            continue;
        }
        shown_kf += 1;
        let vname = name_for(e.victim_name_id, e.victim_is_player);
        let kname = name_for(e.killer_name_id, e.killer_is_player);
        let cause_tag = match e.cause {
            halo_sim::KILL_CAUSE_AR => "AR",
            halo_sim::KILL_CAUSE_PISTOL => "PISTOL",
            halo_sim::KILL_CAUSE_PLASMA_RIFLE => "PLASMA RIFLE",
            halo_sim::KILL_CAUSE_PLASMA_PISTOL => "PLASMA PISTOL",
            halo_sim::KILL_CAUSE_SNIPER => "SNIPER",
            halo_sim::KILL_CAUSE_NEEDLER => "NEEDLER",
            halo_sim::KILL_CAUSE_ROCKET => "ROCKET",
            halo_sim::KILL_CAUSE_SHOTGUN => "SHOTGUN",
            halo_sim::KILL_CAUSE_MELEE => "MELEE",
            halo_sim::KILL_CAUSE_GRENADE => "GRENADE",
            halo_sim::KILL_CAUSE_SPLATTER => "SPLATTER",
            halo_sim::KILL_CAUSE_TURRET => "TURRET",
            _ => "KILL",
        };
        let mut line = StackBuf::<64>::new();
        if e.is_suicide && world.firefight.coop_online {
            // The arena feed has no killer seat for Covenant or environmental damage.
            let _ = write!(&mut line, "{} DOWN", vname);
        } else if e.is_suicide {
            let _ = write!(&mut line, "{} [SUICIDE]", vname);
        } else {
            let _ = write!(&mut line, "{} [{}] {}", kname, cause_tag, vname);
        }
        let txt = line.as_str();
        let col = if e.killer_is_player {
            0xF4A8_F4FF // crisp cyan-white highlight when player scored the kill
        } else if e.victim_is_player {
            0xF470_80FF // warm red-coral highlight when player died
        } else {
            0xE0E0_E8F0 // subtle crisp Halo CE feed grey-white for other kills
        };
        draw_text_hud_compact(14, fy, col, txt);
        fy += 11;
    }
}

/// Classic Halo CE Transparent Orbiting Death-Cam Quick Leaderboard:
/// Fades in smoothly right after death (`death_cam_ticks >= 10`) over the 3rd-person death camera,
/// showing the left team summary (`Red leads Blue 19 to 11`) and transparent `Place | Name | Score`
/// table with team-grouped coloring, bright local-player highlight, and standard tie rankings, then
/// fades out cleanly as you respawn!
unsafe fn draw_mp_death_leaderboard(world: &World) {
    use pack_format::campaign::{MP_BOT_NAMES, MP_COLOR_ABGR, MP_COLOR_COUNT, MpMode};
    const TITLE_COLOR_NAMES: [&str; MP_COLOR_COUNT] = [
        "Red", "Blue", "Green", "Gold", "Purple", "Cyan", "Orange", "White",
    ];
    // Authentic Halo CE muted death-scoreboard team row RGBs (ABGR 0x00BBGGRR) for crisp legibility over 3D scenes
    const DEATH_ROW_RGB: [u32; MP_COLOR_COUNT] = [
        0x0044_5CE8, // Red (classic Halo CE coral-crimson)
        0x00EC_8E60, // Blue (classic Halo CE steel-blue)
        0x0058_D458, // Green
        0x0040_D4F0, // Gold
        0x00E4_68B8, // Purple
        0x00E8_DC44, // Cyan
        0x0038_98F4, // Orange
        0x00DC_DCD8, // White
    ];

    let dt = world.death_cam_ticks;
    let alpha_f = if dt < 10 {
        return;
    } else if dt < 18 {
        (dt - 10) as f32 / 8.0
    } else if dt > 82 {
        (92u16.saturating_sub(dt)) as f32 / 10.0
    } else {
        1.0
    };
    if alpha_f <= 0.02 {
        return;
    }
    let alpha_hi = ((alpha_f.clamp(0.0, 1.0) * 244.0) as u32) << 24;
    let alpha_row = ((alpha_f.clamp(0.0, 1.0) * 230.0) as u32) << 24;

    // Collect all active MP combatants
    let mut all = [0usize; MP_BOT_NAMES.len()];
    let mut cnt = 0usize;
    for i in 0..halo_sim::MAX_BIPEDS {
        if (world.bipeds[i].active || world.mp_bot_respawn[i] > 0) && cnt < all.len() {
            all[cnt] = i;
            cnt += 1;
        }
    }
    if cnt == 0 {
        return;
    }

    let cfg = world.mp_config;
    let is_koth = cfg.mode.is_koth();
    let is_ball = cfg.mode.is_oddball();
    let score_of = |bi: usize| -> u16 {
        if is_koth {
            world.mp_objective.hill_seconds[bi]
        } else if is_ball {
            world.mp_objective.ball_seconds[bi]
        } else {
            world.bipeds[bi].kills
        }
    };

    // Sort strictly by mode score desc, kills desc, deaths asc to compute authentic Halo CE competition places
    let mut by_score = all;
    for a in 1..cnt {
        let key = by_score[a];
        let ks = score_of(key);
        let kk = world.bipeds[key].kills;
        let kd = world.bipeds[key].deaths;
        let mut j = a;
        while j > 0 {
            let prev = by_score[j - 1];
            let ps = score_of(prev);
            let pk = world.bipeds[prev].kills;
            let pd = world.bipeds[prev].deaths;
            if ps < ks || (ps == ks && (pk < kk || (pk == kk && pd > kd))) {
                by_score[j] = prev;
                j -= 1;
            } else {
                break;
            }
        }
        by_score[j] = key;
    }
    let mut rank_of = [1u8; halo_sim::MAX_BIPEDS];
    for i in 0..cnt {
        let bi = by_score[i];
        if i == 0 {
            rank_of[bi] = 1;
        } else {
            let prev = by_score[i - 1];
            if score_of(bi) == score_of(prev) {
                rank_of[bi] = rank_of[prev];
            } else {
                rank_of[bi] = (i + 1) as u8;
            }
        }
    }

    // Left summary line (classic Halo CE: `Red leads Blue 19 to 11`)
    let mut lead = StackBuf::<48>::new();
    let sb_team = cfg.mode.is_team() && !world.is_warmup;
    if sb_team {
        let c0 = TITLE_COLOR_NAMES[(cfg.team1_color as usize) % MP_COLOR_COUNT];
        let c1 = TITLE_COLOR_NAMES[(cfg.team2_color as usize) % MP_COLOR_COUNT];
        let (s0, s1) = if cfg.mode == MpMode::CaptureTheFlag {
            (world.mp_objective.ctf_scores[0], world.mp_objective.ctf_scores[1])
        } else if cfg.mode == MpMode::TeamOddball {
            (world.mp_objective.ball_team_scores[0], world.mp_objective.ball_team_scores[1])
        } else {
            (world.mp_scores[0], world.mp_scores[1])
        };
        if s0 > s1 {
            let _ = write!(&mut lead, "{} leads {} {} to {}", c0, c1, s0, s1);
        } else if s1 > s0 {
            let _ = write!(&mut lead, "{} leads {} {} to {}", c1, c0, s1, s0);
        } else {
            let _ = write!(&mut lead, "{} tied with {} {} to {}", c0, c1, s0, s1);
        }
    } else {
        let pr = rank_of[world.player_index];
        let suf = match pr % 10 {
            1 if pr != 11 => "st",
            2 if pr != 12 => "nd",
            3 if pr != 13 => "rd",
            _ => "th",
        };
        if is_koth {
            let _ = write!(&mut lead, "{}{} place ({}s hill)", pr, suf, world.mp_objective.hill_seconds[world.player_index]);
        } else if is_ball {
            let _ = write!(&mut lead, "{}{} place ({}s ball)", pr, suf, world.mp_objective.ball_seconds[world.player_index]);
        } else {
            let _ = write!(&mut lead, "{}{} place ({} kills)", pr, suf, world.bipeds[world.player_index].kills);
        }
    }
    draw_text_hud_compact(18, 92, alpha_hi | 0x00DC_DCD4, lead.as_str());

    // Build display order: Team modes group leading team first then trailing team (exact Halo CE layout!);
    // FFA / KotH lists strictly in overall score order.
    let mut rows = [0usize; MP_BOT_NAMES.len()];
    let mut rcnt = 0usize;
    if sb_team {
        let (s0, s1) = if cfg.mode == MpMode::CaptureTheFlag {
            (world.mp_objective.ctf_scores[0], world.mp_objective.ctf_scores[1])
        } else if cfg.mode == MpMode::TeamOddball {
            (world.mp_objective.ball_team_scores[0], world.mp_objective.ball_team_scores[1])
        } else {
            (world.mp_scores[0], world.mp_scores[1])
        };
        let lead_team: u8 = if s1 > s0 { 1 } else { 0 };
        for pass in 0..2 {
            let want_team = if pass == 0 { lead_team } else { 1 - lead_team };
            for i in 0..cnt {
                let bi = by_score[i];
                if world.bipeds[bi].team == want_team && rcnt < rows.len() {
                    rows[rcnt] = bi;
                    rcnt += 1;
                }
            }
        }
    } else {
        rows = by_score;
        rcnt = cnt;
    }

    // Cap to 10 visible rows (always guaranteeing local player is visible)
    let mut vis_cnt = rcnt.min(10);
    if vis_cnt < rcnt {
        let mut has_player = false;
        for r in 0..vis_cnt {
            if rows[r] == world.player_index {
                has_player = true;
                break;
            }
        }
        if !has_player && vis_cnt > 0 {
            rows[vis_cnt - 1] = world.player_index;
        }
    }
    if vis_cnt == 0 {
        vis_cnt = rcnt;
    }

    // Center-right transparent Halo CE columns: `Place` | `Name` | `Score`
    let hdr_col = alpha_hi | 0x00D8_DCD8;
    let x_place: i16 = 204;
    let x_name: i16 = 250;
    let x_score: i16 = 414;
    let y_hdr: i16 = 66;
    draw_text_hud_compact(x_place, y_hdr, hdr_col, "Place");
    draw_text_hud_compact(x_name, y_hdr, hdr_col, "Name");
    draw_text_hud_compact(x_score - 12, y_hdr, hdr_col, "Score");

    for r in 0..vis_cnt {
        let bi = rows[r];
        let b = &world.bipeds[bi];
        let y = y_hdr + 14 + (r as i16) * 12;
        let is_me = bi == world.player_index;
        let cidx = (b.armor_color as usize) % MP_COLOR_COUNT;
        let row_col = if is_me {
            alpha_hi | 0x00F4_F6FF // Bright highlighted row for local player (exact Halo CE death scoreboard look!)
        } else {
            let base = DEATH_ROW_RGB[cidx];
            let _ = MP_COLOR_ABGR[cidx];
            alpha_row | base
        };

        let rk = rank_of[bi];
        let suf = match rk % 10 {
            1 if rk != 11 => "st",
            2 if rk != 12 => "nd",
            3 if rk != 13 => "rd",
            _ => "th",
        };
        let mut pbuf = StackBuf::<8>::new();
        let _ = write!(&mut pbuf, "{}{}", rk, suf);
        let is_net_mp = world.mp_config.team1_bots == 0
            && world.mp_config.team2_bots == 0
            && (0..6).filter(|&i| world.bipeds[i].is_player).count() >= 2;
        let pname = mp_seat_name(bi, is_net_mp, world.player_index, b.name_id);
        let mut sbuf = StackBuf::<8>::new();
        if is_koth {
            let _ = write!(&mut sbuf, "{}s", world.mp_objective.hill_seconds[bi]);
        } else if is_ball {
            let _ = write!(&mut sbuf, "{}s", world.mp_objective.ball_seconds[bi]);
        } else {
            let _ = write!(&mut sbuf, "{}", b.kills);
        }

        draw_text_hud_compact(x_place, y, row_col, pbuf.as_str());
        let mut lbuf = StackBuf::<28>::new();
        let plabel = tagged_label(&mut lbuf, pname, mp_seat_tag(bi, is_net_mp, world.player_index));
        draw_text_hud_compact(x_name, y, row_col, plabel);
        draw_text_hud_compact(x_score, y, row_col, sbuf.as_str());
    }
}

/// Halo CE PC-style Multiplayer Leaderboard / Scoreboard Overlay
/// (displayed when holding `SELECT` in MP, via Pause Menu -> `SCOREBOARD`, or on match victory!).
pub unsafe fn draw_mp_scoreboard(world: &World) {
    use pack_format::campaign::{MP_BOT_NAMES, MP_COLOR_ABGR, MP_COLOR_COUNT, MP_COLOR_NAMES, MpMode};
    sys::sceGuDisable(GuState::DepthTest);
    sys::sceGuDisable(GuState::CullFace);
    sys::sceGuDisable(GuState::Texture2D);
    sys::sceGuEnable(GuState::Blend);
    sys::sceGuBlendFunc(BlendOp::Add, BlendFactor::SrcAlpha, BlendFactor::OneMinusSrcAlpha, 0, 0);

    // Translucent classic Halo CE deep-blue scoreboard frame (`x: 34..446, y: 24..250`)
    draw_rect(34, 24, 446, 250, 0xD838_1808);
    draw_rect(34, 24, 446, 26, HALO_CYAN_BRIGHT);
    draw_rect(34, 248, 446, 250, HALO_CYAN_BRIGHT);
    draw_rect(34, 24, 36, 250, HALO_CYAN_BRIGHT);
    draw_rect(444, 24, 446, 250, HALO_CYAN_BRIGHT);
    draw_rect(38, 48, 442, 49, 0xA0FF_C850);

    // Collect & sort active MP combatants by kills descending, then deaths ascending
    let mut rows = [0usize; MP_BOT_NAMES.len()];
    let mut rcnt = 0usize;
    let net_count = unsafe { *core::ptr::addr_of!(ARENA_PLAYER_COUNT) };
    let is_ff_sb = world.mp_config.mode.is_firefight() || world.firefight.active;
    let is_net_mp = net_count >= 2
        || world.firefight.coop_online
        || (world.mp_config.team1_bots == 0
            && world.mp_config.team2_bots == 0
            && (0..halo_net::play::MAX_PLAYERS).filter(|&i| world.bipeds[i].is_player).count() >= 2);
    if is_ff_sb {
        let cap = if world.firefight.coop_online {
            halo_net::play::firefight::FF_MAX_PLAYERS
        } else {
            1
        };
        for i in 0..cap {
            let b = &world.bipeds[i];
            let has_stats = b.kills > 0 || b.deaths > 0 || world.firefight.player_scores[i] > 0;
            if (b.active && b.is_player) || (b.is_player && has_stats) || i == world.player_index {
                rows[rcnt] = i;
                rcnt += 1;
            }
        }
    } else {
        for i in 0..halo_sim::MAX_BIPEDS {
            let include_left_human = is_net_mp
                && i < net_count
                && world.bipeds[i].is_player
                && (world.bipeds[i].kills > 0 || world.bipeds[i].deaths > 0);
            if (world.bipeds[i].active || world.mp_bot_respawn[i] > 0 || include_left_human)
                && rcnt < rows.len()
            {
                rows[rcnt] = i;
                rcnt += 1;
            }
        }
    }
    let is_koth_sb = world.mp_config.mode.is_koth();
    let is_ball_sb = world.mp_config.mode.is_oddball();
    for a in 1..rcnt {
        let key = rows[a];
        let ks: u32 = if is_ff_sb {
            if key < halo_net::play::firefight::FF_MAX_PLAYERS {
                world.firefight.player_scores[key]
            } else {
                0
            }
        } else if is_koth_sb {
            world.mp_objective.hill_seconds[key] as u32
        } else if is_ball_sb {
            world.mp_objective.ball_seconds[key] as u32
        } else {
            world.bipeds[key].kills as u32
        };
        let kk = world.bipeds[key].kills;
        let kd = world.bipeds[key].deaths;
        let mut j = a;
        while j > 0 {
            let prev = rows[j - 1];
            let ps: u32 = if is_ff_sb {
                if prev < halo_net::play::firefight::FF_MAX_PLAYERS {
                    world.firefight.player_scores[prev]
                } else {
                    0
                }
            } else if is_koth_sb {
                world.mp_objective.hill_seconds[prev] as u32
            } else if is_ball_sb {
                world.mp_objective.ball_seconds[prev] as u32
            } else {
                world.bipeds[prev].kills as u32
            };
            let pk = world.bipeds[prev].kills;
            let pd = world.bipeds[prev].deaths;
            if ps < ks || (ps == ks && (pk < kk || (pk == kk && pd > kd))) {
                rows[j] = prev;
                j -= 1;
            } else {
                break;
            }
        }
        rows[j] = key;
    }

    // Highlight player row & draw color swatches
    let row_height = (170 / rcnt.max(1)).min(15) as i16;
    for r in 0..rcnt {
        let bi = rows[r];
        let y0 = 66 + (r as i16) * row_height;
        let bg = if bi == world.player_index {
            0x9488_5014
        } else if (r & 1) == 0 {
            0x4424_1004
        } else {
            0x2818_0A02
        };
        draw_rect(40, y0, 440, y0 + row_height - 1, bg);
        let cidx = (world.bipeds[bi].armor_color as usize) % MP_COLOR_COUNT;
        let emb = if bi == world.player_index {
            unsafe { *core::ptr::addr_of!(LOCAL_EMBLEM) }
        } else if is_net_mp && bi < halo_net::play::MAX_PLAYERS {
            (bi as u8) % 8
        } else {
            0
        };
        let half = ((row_height / 2) - 2).clamp(3, 5);
        crate::menu_ui::draw_profile_emblem(49, y0 + row_height / 2, half, emb, MP_COLOR_ABGR[cidx]);
    }

    sys::sceGuDisable(GuState::Blend);
    sys::sceGuEnable(GuState::DepthTest);
    sys::sceGuEnable(GuState::CullFace);

    let cfg = world.mp_config;
    let is_ad_hoc_duel = is_net_mp;
    let mut hdr = StackBuf::<64>::new();
    match cfg.mode {
        MpMode::CaptureTheFlag => {
            let c1 = MP_COLOR_NAMES[(cfg.team1_color as usize) % MP_COLOR_COUNT];
            let c2 = MP_COLOR_NAMES[(cfg.team2_color as usize) % MP_COLOR_COUNT];
            if world.mp_winner >= 0 {
                let wname = if world.mp_winner == 0 { c1 } else { c2 };
                let _ = write!(
                    hdr,
                    "{} WINS CTF!   {} {} - {} {}",
                    wname, c1, world.mp_objective.ctf_scores[0], world.mp_objective.ctf_scores[1], c2
                );
            } else {
                let _ = write!(
                    hdr,
                    "CAPTURE THE FLAG   {} {} - {} {}   (TO {})",
                    c1, world.mp_objective.ctf_scores[0], world.mp_objective.ctf_scores[1], c2, cfg.score_limit
                );
            }
        }
        MpMode::KingOfTheHill | MpMode::CrazyKing => {
            let title = cfg.mode.name();
            if world.mp_winner >= 0 {
                let widx = world.mp_winner as usize;
                let wn = mp_seat_name(widx, is_ad_hoc_duel, world.player_index, world.bipeds[widx].name_id);
                let _ = write!(hdr, "{}: {} WINS ({}s)", title, wn, world.mp_objective.hill_seconds[widx]);
            } else {
                let _ = write!(hdr, "{}   SCORE LIMIT: {} SECS", title, cfg.score_limit);
            }
        }
        MpMode::Oddball => {
            if world.mp_winner >= 0 {
                let widx = world.mp_winner as usize;
                let wn = mp_seat_name(widx, is_ad_hoc_duel, world.player_index, world.bipeds[widx].name_id);
                let _ = write!(hdr, "ODDBALL: {} WINS ({}s)", wn, world.mp_objective.ball_seconds[widx]);
            } else {
                let _ = write!(hdr, "ODDBALL   SCORE LIMIT: {} SECS", cfg.score_limit);
            }
        }
        MpMode::TeamOddball => {
            let c1 = MP_COLOR_NAMES[(cfg.team1_color as usize) % MP_COLOR_COUNT];
            let c2 = MP_COLOR_NAMES[(cfg.team2_color as usize) % MP_COLOR_COUNT];
            if world.mp_winner >= 0 {
                let wname = if world.mp_winner == 0 { c1 } else { c2 };
                let _ = write!(
                    hdr,
                    "{} WINS ODDBALL!   {} {}s - {}s {}",
                    wname,
                    c1,
                    world.mp_objective.ball_team_scores[0],
                    world.mp_objective.ball_team_scores[1],
                    c2
                );
            } else {
                let _ = write!(
                    hdr,
                    "TEAM ODDBALL   {} {}s - {}s {}   (TO {}s)",
                    c1,
                    world.mp_objective.ball_team_scores[0],
                    world.mp_objective.ball_team_scores[1],
                    c2,
                    cfg.score_limit
                );
            }
        }
        MpMode::TeamSlayer => {
            let c1 = MP_COLOR_NAMES[(cfg.team1_color as usize) % MP_COLOR_COUNT];
            let c2 = MP_COLOR_NAMES[(cfg.team2_color as usize) % MP_COLOR_COUNT];
            if world.mp_winner >= 0 {
                let wname = if world.mp_winner == 0 { c1 } else { c2 };
                let _ = write!(hdr, "{} TEAM WINS!   {} {} - {} {}", wname, c1, world.mp_scores[0], world.mp_scores[1], c2);
            } else {
                let _ = write!(hdr, "TEAM SLAYER   {} {}  -  {} {}   (LIMIT {})", c1, world.mp_scores[0], world.mp_scores[1], c2, cfg.score_limit);
            }
        }
        MpMode::Firefight => {
            let ff = &world.firefight;
            let ff_title = if world.script_vm.mission_id == pack_format::campaign::FIREFIGHT_SPARK_MISSION_ID {
                "FLOOD FIREFIGHT"
            } else {
                "COVENANT FIREFIGHT"
            };
            if world.mp_winner >= 0 || ff.game_over {
                let _ = write!(
                    hdr,
                    "FIREFIGHT COMPLETE   SQUAD: {}   WAVES: {}",
                    ff.score, ff.total_waves_cleared
                );
            } else {
                let _ = write!(
                    hdr,
                    "{}  S{} R{} W{}  SQUAD: {}",
                    ff_title, ff.set, ff.round, ff.wave, ff.score
                );
            }
        }
        MpMode::SlayerFfa => {
            if is_ff_sb {
                let ff = &world.firefight;
                let ff_title = if world.script_vm.mission_id == pack_format::campaign::FIREFIGHT_SPARK_MISSION_ID {
                    "FLOOD FIREFIGHT"
                } else {
                    "COVENANT FIREFIGHT"
                };
                let _ = write!(
                    hdr,
                    "{}  S{} R{} W{}  SCORE: {}",
                    ff_title, ff.set, ff.round, ff.wave, ff.score
                );
            } else if world.mp_winner >= 0 {
                let widx = world.mp_winner as usize;
                let wn = mp_seat_name(widx, is_ad_hoc_duel, world.player_index, world.bipeds[widx].name_id);
                let _ = write!(hdr, "SLAYER VICTORY: {}  (LIMIT {})", wn, cfg.score_limit);
            } else if is_ad_hoc_duel && rcnt <= 2 {
                let _ = write!(hdr, "1V1 SLAYER   SCORE LIMIT: {}", cfg.score_limit);
            } else if is_ad_hoc_duel {
                let _ = write!(hdr, "ARENA SLAYER   SCORE LIMIT: {}", cfg.score_limit);
            } else {
                let _ = write!(hdr, "SLAYER (FREE FOR ALL)   SCORE LIMIT: {}", cfg.score_limit);
            }
        }
    }
    if warmup_hud().active && world.mp_winner < 0 {
        // Warmup is unscored: no score limit in the header.
        hdr.clear();
        let _ = write!(hdr, "WARMUP  -  NOT SCORED");
    }
    draw_text_hud_compact(46, 31, HALO_AMBER, hdr.as_str());
    let (x_color, x_kills, x_deaths, x_diff) = if is_ff_sb {
        (192i16, 266i16, 316i16, 356i16)
    } else if is_net_mp {
        (178i16, 246i16, 290i16, 344i16)
    } else {
        (218i16, 314i16, 364i16, 414i16)
    };
    draw_text_hud_compact(46, 53, HALO_CYAN_BRIGHT, "PLAYER");
    let sb_team = cfg.mode.is_team() && !world.is_warmup;
    draw_text_hud_compact(
        x_color,
        53,
        HALO_CYAN_BRIGHT,
        if is_ff_sb { "SCORE" } else if sb_team { "TEAM" } else { "COLOR" },
    );
    draw_text_hud_compact(x_kills, 53, HALO_CYAN_BRIGHT, "KILLS");
    draw_text_hud_compact(x_deaths, 53, HALO_CYAN_BRIGHT, "DEATHS");
    if !is_ff_sb {
        draw_text_hud_compact(
            x_diff,
            53,
            HALO_CYAN_BRIGHT,
            if is_koth_sb { "HILL" } else if is_ball_sb { "BALL" } else { "+/-" },
        );
    }
    if is_net_mp {
        draw_text_hud_compact(392, 53, HALO_CYAN_BRIGHT, "PING");
    }

    for r in 0..rcnt {
        let bi = rows[r];
        let b = &world.bipeds[bi];
        let y = 66 + (row_height - 10) / 2 + (r as i16) * row_height;
        let tcol = if bi == world.player_index { 0xFF40_EEFF } else { 0xF0FF_ECE0 };
        let pname = mp_seat_name(bi, is_ad_hoc_duel, world.player_index, b.name_id);
        let cidx = (b.armor_color as usize) % MP_COLOR_COUNT;
        let tname = MP_COLOR_NAMES[cidx];
        let mut lbuf = StackBuf::<28>::new();
        let plabel = tagged_label(&mut lbuf, pname, mp_seat_tag(bi, is_ad_hoc_duel, world.player_index));
        draw_text_hud_compact(59, y, tcol, plabel);
        if is_ff_sb {
            let pscore = if bi < halo_net::play::firefight::FF_MAX_PLAYERS {
                world.firefight.player_scores[bi]
            } else {
                0
            };
            let mut psb = StackBuf::<12>::new();
            let _ = write!(psb, "{}", pscore);
            draw_text_hud_compact(x_color, y, HALO_AMBER, psb.as_str());
        } else {
            draw_text_hud_compact(x_color, y, MP_COLOR_ABGR[cidx], tname);
        }
        let mut kb = StackBuf::<8>::new();
        let _ = write!(kb, "{}", b.kills);
        draw_text_hud_compact(x_kills + 8, y, tcol, kb.as_str());
        let mut db = StackBuf::<8>::new();
        let _ = write!(db, "{}", b.deaths);
        draw_text_hud_compact(x_deaths + 12, y, tcol, db.as_str());
        if !is_ff_sb {
            let mut sb = StackBuf::<8>::new();
            let scol = if is_koth_sb {
                let _ = write!(sb, "{}s", world.mp_objective.hill_seconds[bi]);
                0xFF58_EAFF
            } else if is_ball_sb {
                let _ = write!(sb, "{}s", world.mp_objective.ball_seconds[bi]);
                0xFF58_EAFF
            } else {
                let diff = (b.kills as i32) - (b.deaths as i32);
                let _ = write!(sb, "{:+}", diff);
                if diff > 0 { 0xFF60_FF80 } else if diff < 0 { HALO_RED_ALERT } else { tcol }
            };
            draw_text_hud_compact(x_diff, y, scol, sb.as_str());
        }
        if is_net_mp {
            let is_bot = bi < halo_net::play::MAX_PLAYERS && (world.mp_bot_mask & (1 << bi)) != 0;
            let ping = if bi < halo_net::play::MAX_PLAYERS { world.mp_pings[bi] } else { u16::MAX };
            if is_bot {
                draw_text_hud_compact(392, y, HALO_CYAN_BRIGHT, "BOT");
            } else if !b.active && world.mp_bot_respawn[bi] == 0 {
                draw_text_hud_compact(392, y, 0xC0B0_B4BC, "LEFT");
            } else if ping != u16::MAX {
                let mut pgb = StackBuf::<10>::new();
                let _ = write!(pgb, "{}ms", ping);
                // Color-coded latency (ABGR): Green <= 80ms, Yellow 81..=160ms, Red > 160ms
                let pcol = if ping <= 80 {
                    0xFF58_FF58
                } else if ping <= 160 {
                    0xFF38_E4FF
                } else {
                    0xFF44_44FF
                };
                draw_text_hud_compact(392, y, pcol, pgb.as_str());
            } else {
                draw_text_hud_compact(392, y, 0xC0CC_B890, "--");
            }
        }
    }
    if world.mp_winner >= 0 {
        if is_ad_hoc_duel {
            draw_text_hud_compact(142, 236, HALO_AMBER, "RETURNING TO LOBBY...");
        } else {
            let secs = (((world.mp_round_end_ticks as u32) + 29) / 30).max(1);
            let mut ftr = StackBuf::<48>::new();
            let _ = write!(ftr, "NEW ROUND IN {}s...     [START] MENU", secs);
            draw_text_hud_compact(146, 236, HALO_AMBER, ftr.as_str());
        }
    } else {
        draw_text_hud_compact(132, 236, HALO_CYAN_BRIGHT, "[HOLD SELECT] SCOREBOARD   [START] MENU");
    }
}

/// Network duel countdown and connection warning.
pub unsafe fn draw_duel_overlay(
    phase: halo_sim::multiplayer::PlayPhase,
    slow: bool,
    seat: halo_net::lobby::Seat,
    is_arena: bool,
    local_seat: usize,
) {
    use halo_sim::multiplayer::PlayPhase;
    match phase {
        PlayPhase::Waiting | PlayPhase::Countdown { .. } => {
            sys::sceGuDisable(GuState::DepthTest);
            sys::sceGuDisable(GuState::CullFace);
            sys::sceGuDisable(GuState::Texture2D);
            sys::sceGuEnable(GuState::Blend);
            sys::sceGuBlendFunc(BlendOp::Add, BlendFactor::SrcAlpha, BlendFactor::OneMinusSrcAlpha, 0, 0);
            draw_rect(112, 92, 368, 168, 0xCC3C_1A06);
            draw_rect(112, 92, 368, 94, HALO_CYAN_BRIGHT);
            draw_rect(112, 166, 368, 168, HALO_CYAN_BRIGHT);
            sys::sceGuDisable(GuState::Blend);
            sys::sceGuEnable(GuState::DepthTest);
            sys::sceGuEnable(GuState::CullFace);

            let mut msg = StackBuf::<40>::new();
            match phase {
                PlayPhase::Countdown { remaining } if remaining > 0 => {
                    let secs = (remaining + 29) / 30;
                    let _ = write!(msg, "MATCH STARTS IN {}", secs.clamp(1, 3));
                }
                PlayPhase::Countdown { .. } => {
                    let _ = write!(msg, "STARTING MATCH...");
                }
                _ => {
                    let _ = write!(msg, "{}", if is_arena { "SYNCING WITH SERVER..." } else { "SYNCING WITH PEER..." });
                }
            }
            let mw = measure_text(msg.as_str(), false);
            draw_text_hud_compact((480 - mw) / 2, 108, HALO_AMBER, msg.as_str());
            let seat_idx = if is_arena { local_seat.min(halo_net::play::MAX_PLAYERS - 1) } else { (seat as usize).min(1) };
            let p_prof = unsafe { (*core::ptr::addr_of!(ARENA_PROFILES))[seat_idx] };
            let col_name = MP_COLOR_NAMES[(p_prof.ffa_color as usize) % MP_COLOR_COUNT];
            let mut role = StackBuf::<48>::new();
            if !is_arena && seat == halo_net::lobby::Seat::Host {
                let _ = write!(role, "{} (HOST)  -  {}", p_prof.as_str(), col_name);
            } else {
                let _ = write!(role, "{}  -  {}", p_prof.as_str(), col_name);
            }
            let rw = measure_text(role.as_str(), false);
            draw_text_hud_compact((480 - rw) / 2, 134, HALO_CYAN_BRIGHT, role.as_str());
        }
        // draw_hud already draws the winning scoreboard once.
        PlayPhase::Results => return,
        _ => {}
    }
    if slow {
        sys::sceGuDisable(GuState::DepthTest);
        sys::sceGuDisable(GuState::CullFace);
        sys::sceGuDisable(GuState::Texture2D);
        sys::sceGuEnable(GuState::Blend);
        sys::sceGuBlendFunc(BlendOp::Add, BlendFactor::SrcAlpha, BlendFactor::OneMinusSrcAlpha, 0, 0);
        draw_rect(150, 26, 330, 44, 0xCC18_1038);
        sys::sceGuDisable(GuState::Blend);
        sys::sceGuEnable(GuState::DepthTest);
        sys::sceGuEnable(GuState::CullFace);
        draw_text_hud_compact(172, 30, HALO_AMBER, "CONNECTION SLOW...");
    }
}

/// Local Practice pre-match 3-2-1 countdown overlay matching Online Multiplayer's `draw_duel_overlay`.
pub unsafe fn draw_local_countdown_overlay(
    remaining: u16,
    profile: &pack_format::campaign::PlayerProfile,
    world: &World,
) {
    if remaining == 0 {
        return;
    }
    sys::sceGuDisable(GuState::DepthTest);
    sys::sceGuDisable(GuState::CullFace);
    sys::sceGuDisable(GuState::Texture2D);
    sys::sceGuEnable(GuState::Blend);
    sys::sceGuBlendFunc(BlendOp::Add, BlendFactor::SrcAlpha, BlendFactor::OneMinusSrcAlpha, 0, 0);
    draw_rect(112, 92, 368, 168, 0xCC3C_1A06);
    draw_rect(112, 92, 368, 94, HALO_CYAN_BRIGHT);
    draw_rect(112, 166, 368, 168, HALO_CYAN_BRIGHT);
    sys::sceGuDisable(GuState::Blend);
    sys::sceGuEnable(GuState::DepthTest);
    sys::sceGuEnable(GuState::CullFace);

    let secs = ((remaining as u32) + 29) / 30;
    let mut msg = StackBuf::<40>::new();
    let mut sub = StackBuf::<56>::new();
    if world.firefight.active {
        let _ = write!(msg, "FIREFIGHT STARTS IN {}", secs.clamp(1, 3));
        let arena = if world.firefight.is_flood_firefight() {
            "343 GUILTY SPARK  -  THE FLOOD"
        } else {
            "HALO  -  COVENANT"
        };
        let diff = match world.difficulty {
            pack_format::campaign::Difficulty::Easy => "EASY",
            pack_format::campaign::Difficulty::Normal => "NORMAL",
            pack_format::campaign::Difficulty::Heroic => "HEROIC",
            pack_format::campaign::Difficulty::Legendary => "LEGENDARY",
        };
        let _ = write!(sub, "{} ({})", arena, diff);
    } else {
        let cfg = world.mp_config;
        let _ = write!(msg, "MATCH STARTS IN {}", secs.clamp(1, 3));
        if cfg.variant == pack_format::campaign::MpVariant::Classic {
            let _ = write!(sub, "{}  -  {} ({})", profile.as_str(), cfg.mode.name(), cfg.score_limit);
        } else {
            let _ = write!(sub, "{}  -  {} ({})", profile.as_str(), cfg.variant.name(), cfg.score_limit);
        }
    }
    let mw = ((measure_text(msg.as_str(), false) as f32) * 0.78) as i16;
    draw_text_hud_compact((480 - mw) / 2, 108, HALO_AMBER, msg.as_str());
    let sw = ((measure_text(sub.as_str(), false) as f32) * 0.78) as i16;
    draw_text_hud_compact((480 - sw) / 2, 134, HALO_CYAN_BRIGHT, sub.as_str());
}

/// Dynamically rewrites cooked Halo CE tutorial button tokens (`[D-Right]`, `[D-Up]`, `[D-Left]`,
/// `[D-Down]`, `[R]`, `[L]`) to whatever PSP buttons the player bound in Controls!
fn format_help_with_controls(raw: &str, controls: &BindingTable, out: &mut StackBuf<128>) {
    let mentions_switch = raw.contains("switch") || raw.contains("Switch") || raw.contains("weapon") || raw.contains("Weapon");
    let mentions_reload = raw.contains("reload") || raw.contains("Reload");
    let bytes = raw.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'[' {
            let rest = &raw[i..];
            let repl: Option<(usize, Action)> = if rest.starts_with("[D-Right]") || rest.starts_with("[D-RIGHT]") {
                Some((9, if mentions_switch { Action::ChangeWeapon } else { Action::Use }))
            } else if rest.starts_with("[D-Up]") || rest.starts_with("[D-UP]") {
                Some((6, Action::Jump))
            } else if rest.starts_with("[D-Down]") || rest.starts_with("[D-DOWN]") {
                Some((8, Action::Crouch))
            } else if rest.starts_with("[D-Left]") || rest.starts_with("[D-LEFT]") {
                Some((8, if mentions_reload { Action::Reload } else { Action::Melee }))
            } else if rest.starts_with("[R]") {
                Some((3, Action::Fire))
            } else if rest.starts_with("[L]") {
                Some((3, if mentions_reload { Action::Reload } else { Action::ThrowGrenade }))
            } else {
                None
            };
            if let Some((tok_len, act)) = repl {
                let mask = controls.bindings[act as usize].primary;
                let _ = write!(out, "[{}]", button_name(mask));
                i += tok_len;
                continue;
            }
        }
        if let Some(ch) = raw[i..].chars().next() {
            let _ = out.write_char(ch);
            i += ch.len_utf8();
        } else {
            break;
        }
    }
}

/// Draw Halo CE's iconic slanted parallelogram Multiplayer Gametype & Team Indicator Box
/// (`56x28`, translucent slate-blue interior, team/armor-colored Bungie gametype icon, crisp 1px white outline).
/// Caller must have `begin_hud_atlas()` active!
pub unsafe fn draw_mp_gametype_badge(
    bx0: i16,
    by0: i16,
    mode: pack_format::campaign::MpMode,
    armor_color: u8,
) {
    let bw = 56i16;
    let bh = 28i16;
    let bx1 = bx0 + bw;
    let by1 = by0 + bh;
    // 1. Translucent Halo CE dark slate-blue slanted parallelogram backdrop
    draw_sprite(HudSpriteId::MpBadgeBg, bx0, by0, bx1, by1, 0x826C_442C);
    // 2. Centered authentic Bungie gametype icon (Slayer Spartan w/ bullseye, CTF, KOTH, Oddball, Race)
    //    tinted in the player's vivid live team/armor color
    let icon_id = mode.hud_icon();
    if let Some(rc) = sprite_rect(icon_id) {
        let iw = rc.w as i16;
        let ih = rc.h as i16;
        let ix0 = bx0 + (bw - iw) / 2;
        let iy0 = by0 + (bh - ih) / 2;
        let tint = pack_format::campaign::mp_badge_tint_abgr(armor_color as usize);
        draw_sprite(icon_id, ix0, iy0, ix0 + iw, iy0 + ih, tint);
    }
    // 3. Crisp 1px bright silver-white slanted parallelogram outline
    draw_sprite(HudSpriteId::MpBadgeOutline, bx0, by0, bx1, by1, 0xE6FF_F4EA);
}

#[repr(C)]
#[derive(Clone, Copy)]
struct ScopeVert2D {
    color: u32,
    x: f32,
    y: f32,
    z: f32,
}

/// Draw Halo CE's authentic circular 2x Pistol Scope mask:
/// 1. Translucent dark outer vignette spanning the full 480x272 screen outside radius `r_inner`
///    (every vertex clamped strictly inside `[0..480, 0..272]` for real PSP GE guardband safety).
/// 2. Razor-sharp ~1.6px solid black circular rim around the bright untinted central lens.
unsafe fn draw_circular_scope_mask(
    cx: f32,
    cy: f32,
    r_inner: f32,
    outer_abgr: u32,
    ring_abgr: u32,
) {
    use core::ffi::c_void;
    use core::ptr;
    use psp::sys::{GuPrimitive, VertexType};

    const SEGS_PER_SIDE: usize = 16;
    const TOTAL_SEGS: usize = SEGS_PER_SIDE * 4;
    const VERTS: usize = (TOTAL_SEGS + 1) * 2;
    const PI: f32 = core::f32::consts::PI;
    const A0: f32 = 0.515_549_0; // atan2(136.0, 240.0) -> exact 480x272 corner rays
    let corners: [f32; 5] = [A0, PI - A0, PI + A0, 2.0 * PI - A0, 2.0 * PI + A0];

    sys::sceGuDisable(GuState::Fog);
    sys::sceGuDisable(GuState::DepthTest);
    sys::sceGuDisable(GuState::CullFace);
    sys::sceGuDisable(GuState::Texture2D);
    sys::sceGuDisable(GuState::AlphaTest);
    sys::sceGuEnable(GuState::Blend);
    sys::sceGuBlendFunc(
        BlendOp::Add,
        BlendFactor::SrcAlpha,
        BlendFactor::OneMinusSrcAlpha,
        0,
        0,
    );

    // Pass 1: Full-screen translucent dark outer mask with exact circular hole at `r_inner`
    let outer_v = sys::sceGuGetMemory((VERTS * core::mem::size_of::<ScopeVert2D>()) as i32)
        as *mut ScopeVert2D;
    if !outer_v.is_null() {
        let mut vi = 0usize;
        for side in 0..4usize {
            let a_start = corners[side];
            let a_end = corners[side + 1];
            let steps = if side == 3 { SEGS_PER_SIDE + 1 } else { SEGS_PER_SIDE };
            for k in 0..steps {
                let t = (k as f32) / (SEGS_PER_SIDE as f32);
                let ang = a_start + (a_end - a_start) * t;
                let (s, c) = sim_sin_cos(ang);
                let ix = (cx + r_inner * c).clamp(0.0, 480.0);
                let iy = (cy + r_inner * s).clamp(0.0, 272.0);
                let (ox, oy) = match side {
                    0 => ((cx + 136.0 * (c / s.max(0.001))).clamp(0.0, 480.0), 272.0),
                    1 => (0.0, (cy + 240.0 * (s / (-c).max(0.001))).clamp(0.0, 272.0)),
                    2 => ((cx + 136.0 * (c / (-s).max(0.001))).clamp(0.0, 480.0), 0.0),
                    _ => (480.0, (cy + 240.0 * (s / c.max(0.001))).clamp(0.0, 272.0)),
                };
                outer_v.add(vi).write(ScopeVert2D { color: outer_abgr, x: ix, y: iy, z: 0.0 });
                outer_v.add(vi + 1).write(ScopeVert2D { color: outer_abgr, x: ox, y: oy, z: 0.0 });
                vi += 2;
            }
        }
        sys::sceGuDrawArray(
            GuPrimitive::TriangleStrip,
            VertexType::COLOR_8888 | VertexType::VERTEX_32BITF | VertexType::TRANSFORM_2D,
            vi as i32,
            ptr::null(),
            outer_v as *const c_void,
        );
    }

    // Pass 2: Crisp 1.6px solid black circular outline around the bright lens perimeter
    let ring_v = sys::sceGuGetMemory((VERTS * core::mem::size_of::<ScopeVert2D>()) as i32)
        as *mut ScopeVert2D;
    if !ring_v.is_null() {
        let r0 = r_inner - 0.75;
        let r1 = r_inner + 0.85;
        let mut vi = 0usize;
        for side in 0..4usize {
            let a_start = corners[side];
            let a_end = corners[side + 1];
            let steps = if side == 3 { SEGS_PER_SIDE + 1 } else { SEGS_PER_SIDE };
            for k in 0..steps {
                let t = (k as f32) / (SEGS_PER_SIDE as f32);
                let ang = a_start + (a_end - a_start) * t;
                let (s, c) = sim_sin_cos(ang);
                ring_v.add(vi).write(ScopeVert2D {
                    color: ring_abgr,
                    x: (cx + r0 * c).clamp(0.0, 480.0),
                    y: (cy + r0 * s).clamp(0.0, 272.0),
                    z: 0.0,
                });
                ring_v.add(vi + 1).write(ScopeVert2D {
                    color: ring_abgr,
                    x: (cx + r1 * c).clamp(0.0, 480.0),
                    y: (cy + r1 * s).clamp(0.0, 272.0),
                    z: 0.0,
                });
                vi += 2;
            }
        }
        sys::sceGuDrawArray(
            GuPrimitive::TriangleStrip,
            VertexType::COLOR_8888 | VertexType::VERTEX_32BITF | VertexType::TRANSFORM_2D,
            vi as i32,
            ptr::null(),
            ring_v as *const c_void,
        );
    }

    sys::sceGuDisable(GuState::Blend);
    sys::sceGuEnable(GuState::DepthTest);
    sys::sceGuEnable(GuState::CullFace);
}
