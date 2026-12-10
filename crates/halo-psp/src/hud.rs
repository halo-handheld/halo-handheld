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
    begin_hud_atlas, draw_hud_distance, draw_hud_number, draw_sprite, draw_sprite_oriented,
    draw_sprite_subuv, end_hud_atlas,
};
use core::fmt::Write;
use halo_prof::StackBuf;
use halo_sim::script::{
    BANNER_CHAPTER, BANNER_CHECKPOINT, BANNER_MISSION_COMPLETE, BANNER_OBJECTIVE,
};
use halo_sim::{sim_sin_cos, WeaponKind, World};
use pack_format::campaign::mission_by_id;
use pack_format::hud_pack::HudSpriteId;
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
}

/// Draw the full authentic Halo CE Visor HUD over the 3D scene.
pub unsafe fn draw_hud(world: &World, ctx: &HudViewContext) -> HudDrawnState {
    let p = world.player();
    let w = p.weapons[p.active_weapon as usize];
    let health_int = p.health as i32;
    let shield_int = p.shield as i32;
    if world.hs_vm.loaded && !world.hs_vm.show_hud {
        draw_cinematic_overlay(world);
        return HudDrawnState {
            mag_ammo: w.mag_ammo,
            reserve_ammo: w.reserve_ammo,
            grenades: p.grenades,
            health_int,
            shield_int,
        };
    }
    let in_veh = world.biped_vehicle(world.player_index);

    if begin_hud_atlas() {
        // -----------------------------------------------------------------
        // 1. Top-Left: Sleek Halo CE Weapon / Ammo / Grenade Visor
        //    Hidden during unarmed `a10` Cryo Bay tutorial (1:1 retail Halo CE parity!).
        // -----------------------------------------------------------------
        let unarmed_hud = world.fp_weapon.unarmed;
        if !unarmed_hud {
        let low_mag = w.mag_ammo == 0
            || (w.kind == WeaponKind::AssaultRifle && w.mag_ammo <= 12)
            || (w.kind == WeaponKind::Pistol && w.mag_ammo <= 3);
        let ammo_flash = low_mag && ((world.tick_count / 6) & 1) == 0;
        let visor_tint = if ammo_flash { HALO_RED_ALERT } else { HALO_CYAN_BRIGHT };

        // Slanted weapon/ammo box (`x: 10..96, y: 7..21`, sleek 14px height!)
        draw_sprite(HudSpriteId::WeaponBg, 10, 7, 96, 21, HALO_CYAN_BG);
        draw_sprite(HudSpriteId::WeaponOutline, 10, 7, 96, 21, visor_tint);
        // Right-aligned tight italic reserve ammo digits centered vertically (`y: 10..18`)
        let res_x = if w.reserve_ammo >= 100 { 22 } else if w.reserve_ammo >= 10 { 29 } else { 36 };
        draw_hud_number(res_x, 10, 10, 8, w.reserve_ammo as u32, 1, visor_tint);
        // Weapon ammo icon (`x [bullet]` for UNSC, `x [plasma]` for Covenant!)
        let is_plasma = matches!(w.kind, WeaponKind::PlasmaRifle | WeaponKind::PlasmaPistol);
        if is_plasma {
            draw_sprite(HudSpriteId::IconPlasma, 46, 10, 82, 18, visor_tint);
        } else {
            draw_sprite(HudSpriteId::IconBullet, 52, 10, 78, 18, visor_tint);
        }

        // Slanted grenade box right beside it (`x: 97..136, y: 7..21`, matching 14px height!)
        let g_tint = if p.grenades == 0 { HALO_CYAN_DIM } else { HALO_CYAN_BRIGHT };
        draw_sprite(HudSpriteId::GrenadeBg, 97, 7, 136, 21, HALO_CYAN_BG);
        draw_sprite(HudSpriteId::GrenadeOutline, 97, 7, 136, 21, HALO_CYAN_BRIGHT);
        draw_sprite(HudSpriteId::IconFragGrenade, 104, 9, 115, 19, g_tint);
        draw_hud_number(118, 10, 10, 8, p.grenades as u32, 1, g_tint);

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
        let shield_frac = (p.shield / p.max_shield.max(1.0)).clamp(0.0, 1.0);
        let low_shield = shield_frac < 0.25;
        let shield_flash = low_shield && ((world.tick_count / 5) & 1) == 0;
        let shield_fill_col = if shield_flash {
            HALO_RED_ALERT
        } else if p.hit_flash_ticks > 0 {
            0xF0FF_F8B0
        } else {
            HALO_CYAN_FILL
        };
        let shield_out_col = if shield_flash { HALO_RED_ALERT } else { HALO_CYAN_BRIGHT };

        draw_sprite(HudSpriteId::ShieldFill, sx0, sy0, sx1, sy1, HALO_CYAN_BG);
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
        let health_col = if health_frac > 0.50 {
            HALO_CYAN_BRIGHT
        } else if health_frac > 0.25 {
            HALO_AMBER
        } else if ((world.tick_count / 6) & 1) == 0 {
            HALO_LOW_HEALTH
        } else {
            HALO_RED_ALERT
        };
        let show_hp = (!world.hs_vm.loaded || world.hs_vm.hud_show_health) && (!world.hs_vm.hud_blink_health || blink_on);
        if show_hp {
            draw_sprite(HudSpriteId::HealthFill, hx0, hy0, hx1, hy1, HALO_CYAN_DIM);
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

        // -----------------------------------------------------------------
        // 3. Bottom-Left: Exact Pixel-Center-Locked Circular Motion Tracker
        //    `RadarDish` (64x64) has geometric center at exact pixel `(31, 34)`
        //    with FOV cone radius `24px` -> disc, rim, pulse, cone & blips all share `(38, 234)`!
        // -----------------------------------------------------------------
        let (sy_yaw, cy_yaw) = sim_sin_cos(p.yaw);
        let show_radar = (!world.hs_vm.loaded || world.hs_vm.hud_show_radar) && (!world.hs_vm.hud_blink_radar || blink_on);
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
        let ret_col = if world.aim_assist_active || world.last_shot_hit {
            HALO_RED_ALERT
        } else {
            HALO_CYAN_BRIGHT
        };
        let (ret_id, r_half) = if let Some((vi, _seat)) = in_veh {
            if world.vehicles[vi].model_id() == 7 {
                (HudSpriteId::ReticleBanshee, 20i16)
            } else {
                (HudSpriteId::ReticleWarthog, 20i16)
            }
        } else {
            match w.kind {
                WeaponKind::AssaultRifle => (HudSpriteId::ReticleAr, 18i16),
                WeaponKind::Pistol => (HudSpriteId::ReticlePistol, if p.scoped { 14i16 } else { 12i16 }),
                WeaponKind::PlasmaRifle => (HudSpriteId::ReticlePlasmaRifle, 18i16),
                WeaponKind::PlasmaPistol => (HudSpriteId::ReticlePlasmaPistol, 18i16),
            }
        };
        if !unarmed_hud && (!world.hs_vm.loaded || world.hs_vm.hud_show_crosshair) {
            draw_sprite(ret_id, cx - r_half, cy - r_half, cx + r_half, cy + r_half, ret_col);
        }

        // -----------------------------------------------------------------
        // 5. Directional Crimson Hit Indicator Arc
        // -----------------------------------------------------------------
        if world.last_damage_ticks > 0 {
            let alpha = ((world.last_damage_ticks as u32 * 235) / 24).min(235);
            let dcol = (alpha << 24) | 0x0028_20FF;
            let d_fwd = world.last_damage_dir[0] * cy_yaw + world.last_damage_dir[1] * sy_yaw;
            let d_right = world.last_damage_dir[0] * sy_yaw - world.last_damage_dir[1] * cy_yaw;
            if d_fwd.abs() >= d_right.abs() {
                if d_fwd >= 0.0 {
                    draw_sprite_oriented(HudSpriteId::DamageArc, cx, cy - 56, 48, 9, 2, dcol);
                } else {
                    draw_sprite_oriented(HudSpriteId::DamageArc, cx, cy + 56, 48, 9, 0, dcol);
                }
            } else if d_right >= 0.0 {
                draw_sprite_oriented(HudSpriteId::DamageArc, cx + 76, cy, 42, 9, 1, dcol);
            } else {
                draw_sprite_oriented(HudSpriteId::DamageArc, cx - 76, cy, 42, 9, 3, dcol);
            }
        }

        // (MA5B live 3D digital ammo counter now renders directly on the 3D Assault Rifle display!)

        // -----------------------------------------------------------------
        // 7. 3D Projected Orange Halo CE Navpoint Chevron + Distance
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

        end_hud_atlas();
    }

    // ---------------------------------------------------------------------
    // 8. Razor-Sharp Crystal-Clear 2x M6D Pistol Tactical Scope (NO blur, NO box seams!)
    // ---------------------------------------------------------------------
    if p.scoped {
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
        let sc = 0xE0FF_D25C;
        let st = 0x88FF_C44C;
        // Symmetrical crisp cyan corner brackets centered strictly around (240, 136)
        draw_rect(144, 62, 174, 64, sc);
        draw_rect(144, 62, 146, 86, sc);
        draw_rect(306, 62, 336, 64, sc);
        draw_rect(334, 62, 336, 86, sc);
        draw_rect(144, 208, 174, 210, sc);
        draw_rect(144, 186, 146, 210, sc);
        draw_rect(306, 208, 336, 210, sc);
        draw_rect(334, 186, 336, 210, sc);
        // Fine centered horizontal & vertical stadia lines
        draw_rect(158, 136, 218, 137, st);
        draw_rect(262, 136, 322, 137, st);
        draw_rect(240, 74, 241, 114, st);
        draw_rect(240, 158, 241, 198, st);
        for off in [-32i16, -22, 22, 32] {
            draw_rect(236, 136 + off, 245, 137 + off, st);
        }
        sys::sceGuDisable(GuState::Blend);
        sys::sceGuEnable(GuState::DepthTest);
        sys::sceGuEnable(GuState::CullFace);
        draw_text_hud_compact(312, 67, HALO_CYAN_BRIGHT, "2X");
    }

    // ---------------------------------------------------------------------
    // 9. Compact Bungie HUD Prompts, Status & Understated Chapter Titles
    // ---------------------------------------------------------------------
    if !world.fp_weapon.unarmed {
        if p.reload_timer > 0 {
            draw_text_hud_compact(12, 46, HALO_AMBER, "Reloading...");
        } else if w.mag_ammo == 0 && w.reserve_ammo == 0 {
            draw_text_hud_compact(12, 46, HALO_RED_ALERT, "No Ammo");
        } else if low_mag_prompt(w) {
            draw_text_hud_compact(12, 46, HALO_AMBER, "Low Ammo");
        }
    }

    if p.shield < 12.0 && ((world.tick_count / 8) & 1) == 0 {
        draw_text_hud_compact(386, 37, HALO_RED_ALERT, "Shield Low");
    }

    if let Some((vi, seat)) = in_veh {
        let v = &world.vehicles[vi];
        let vname = match v.kind {
            halo_sim::vehicle::VehicleKind::Warthog => "WARTHOG",
            halo_sim::vehicle::VehicleKind::Banshee => "BANSHEE",
            _ => "VEHICLE",
        };
        let sname = match seat {
            halo_sim::vehicle::SeatRole::Driver => "DRIVER",
            halo_sim::vehicle::SeatRole::Gunner => "GUNNER",
            halo_sim::vehicle::SeatRole::Passenger => "PASSENGER",
        };
        let kmh = (v.speed_wu() * 3.048 * 3.6) as u32;
        let mut vline = StackBuf::<36>::new();
        let _ = write!(vline, "{} [{}] {} KM/H", vname, sname, kmh);
        let vw = ((measure_text(vline.as_str(), false) as f32) * 0.78) as i16;
        draw_text_hud_compact((470 - vw).max(260), 252, HALO_CYAN_BRIGHT, vline.as_str());
    }

    // Authentic understated Halo CE floating chapter/objective text (compact 0.78x Bungie font!)
    let bkind = world.script_vm.banner_kind;
    if bkind != 0 && world.script_vm.banner_ticks > 0 {
        let m = mission_by_id(world.script_vm.mission_id);
        if world.script_vm.mission_id == pack_format::campaign::BLOOD_GULCH_MISSION_ID || world.script_vm.mission_id == pack_format::campaign::BATTLE_CREEK_MISSION_ID {
            let mut sbuf = StackBuf::<48>::new();
            let _ = write!(&mut sbuf, "SLAYER  RED {}  -  {} BLUE", world.mp_kills, world.mp_deaths);
            let stxt = sbuf.as_str();
            let sw = measure_text(stxt, false);
            let sx = ((480 - sw) / 2).max(120);
            draw_rect(sx - 6, 6, sx + sw + 6, 18, 0x9030_1808);
            draw_text_hud_compact(sx, 8, 0xF0FF_E890, stxt);
        }
        match bkind {
            BANNER_CHAPTER => {
                draw_text_hud_compact(14, 192, 0xE4FF_EC98, m.title);
            }
            BANNER_OBJECTIVE => {
                let obj = world.script_vm.current_objective_text();
                draw_text_hud_compact(14, 192, HALO_CYAN_BRIGHT, obj);
            }
            BANNER_CHECKPOINT => {
                let is_mp = world.script_vm.mission_id == pack_format::campaign::BLOOD_GULCH_MISSION_ID
                    || world.script_vm.mission_id == pack_format::campaign::BATTLE_CREEK_MISSION_ID;
                if !is_mp {
                    let help_vis = world.hs_vm.loaded && world.hs_vm.show_help_text && !world.hs_vm.cinematic_active && !world.hs_vm.help_str().is_empty();
                    let cy_chk = if help_vis { 76 } else if world.fp_weapon.unarmed { 18 } else { 56 };
                    draw_text_hud_compact(14, cy_chk, 0xE880_FFA0, "Checkpoint... Done");
                }
            }
            BANNER_MISSION_COMPLETE => {
                let txt = "MISSION COMPLETE";
                let tw = ((measure_text(txt, false) as f32) * 0.78) as i16;
                draw_text_hud_compact(240 - tw / 2, 120, HALO_AMBER, txt);
            }
            _ => {}
        }
    }

    // Phase 10D: Authentic Halo CE top-left pickup notification & Hold-LEFT weapon swap prompt
    if world.pickup_hud.flash_ticks > 0 {
        let fmsg = match world.pickup_hud.flash_kind {
            1 => "Picked up Health Pack",
            2 => "Overshield Active",
            3 => "Picked up Ammo",
            4 => "Picked up Frag Grenade",
            5 => match world.pickup_hud.flash_weapon_sub {
                1 => "Picked up Pistol",
                2 => "Picked up Plasma Rifle",
                3 => "Picked up Plasma Pistol",
                _ => "Picked up Assault Rifle",
            },
            _ => "",
        };
        if !fmsg.is_empty() {
            draw_text_hud_compact(14, 56, HALO_CYAN_BRIGHT, fmsg);
        }
    } else if world.pickup_hud.prompt_active && p.health > 0.0 {
        let pmsg = match world.pickup_hud.prompt_weapon_sub {
            1 => "Hold [LEFT] to pick up Pistol",
            2 => "Hold [LEFT] to pick up Plasma Rifle",
            3 => "Hold [LEFT] to pick up Plasma Pistol",
            _ => "Hold [LEFT] to pick up Assault Rifle",
        };
        draw_text_hud_compact(14, 56, HALO_CYAN_BRIGHT, pmsg);
    }

    if p.health <= 0.0 {
        let is_mp_map = world.script_vm.mission_id == pack_format::campaign::BLOOD_GULCH_MISSION_ID
            || world.script_vm.mission_id == pack_format::campaign::BATTLE_CREEK_MISSION_ID;
        let txt = if is_mp_map { "Respawning at Red Base..." } else { "Reverting to Checkpoint..." };
        let tw = ((measure_text(txt, false) as f32) * 0.78) as i16;
        draw_text_hud_compact(240 - tw / 2, 122, HALO_RED_ALERT, txt);
    } else if in_veh.is_none() {
        for v in &world.vehicles {
            if !v.active || v.model_id() >= 8 {
                continue;
            }
            let dx = v.pos[0] - p.pos[0];
            let dy = v.pos[1] - p.pos[1];
            let dz = v.pos[2] - p.pos[2];
            if dx * dx + dy * dy + dz * dz <= 2.4 * 2.4 {
                let msg = if v.model_id() == 6 {
                    "Hold [LEFT] to drive Warthog"
                } else {
                    "Hold [LEFT] to pilot Banshee"
                };
                let tw = ((measure_text(msg, false) as f32) * 0.78) as i16;
                draw_text_hud_compact(240 - tw / 2, 232, HALO_CYAN_BRIGHT, msg);
                break;
            }
        }
    }

    // Phase 10E: Retail `hmt ` HUD help prompt with clean 2-line word wrap & zero overlap!
    if world.hs_vm.loaded && world.hs_vm.show_help_text && !world.hs_vm.cinematic_active {
        let ht = world.hs_vm.help_str();
        if !ht.is_empty() {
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

    if world.hs_vm.loaded && (world.hs_vm.letterbox || world.hs_vm.fade_alpha > 0.01 || world.hs_vm.title_ticks > 0) {
        draw_cinematic_overlay(world);
    }

    HudDrawnState {
        mag_ammo: w.mag_ammo,
        reserve_ammo: w.reserve_ammo,
        grenades: p.grenades,
        health_int,
        shield_int,
    }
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
        let ty = if hs.letterbox { 248 } else { 224 };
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
        WeaponKind::PlasmaRifle | WeaponKind::PlasmaPistol => w.mag_ammo <= 15,
    }
}
