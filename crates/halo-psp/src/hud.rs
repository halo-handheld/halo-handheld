//! Phase 9 Step 9.2: Full Halo CE HUD — Motion Tracker Radar, Shield/Health Bars,
//! Magazine Pips, Grenade Counter, Vehicle Speedometer, & Scripted Campaign Banners.
//! Always compiled in (both profiled and `--no-default-features` release builds).

use crate::font::{draw_rect, draw_text};
use core::fmt::Write;
use halo_prof::StackBuf;
use halo_sim::script::{BANNER_CHAPTER, BANNER_CHECKPOINT, BANNER_MISSION_COMPLETE, BANNER_OBJECTIVE};
use halo_sim::{sim_sin_cos, WeaponKind, World};
use pack_format::campaign::mission_by_id;
use psp::sys::{self, BlendFactor, BlendOp, GuState};

/// Snapshot of values drawn on the HUD for Step 2.10 & 9.2 verification against `halo-sim`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HudDrawnState {
    pub mag_ammo: u16,
    pub reserve_ammo: u16,
    pub grenades: u8,
    pub health_int: i32,
    pub shield_int: i32,
}

/// Draw the full Halo CE HUD over the 3D scene. Returns drawn state for Step 9.2 check.
pub unsafe fn draw_hud(world: &World) -> HudDrawnState {
    let p = world.player();
    let w = p.weapons[p.active_weapon as usize];
    let health_int = p.health as i32;
    let shield_int = p.shield as i32;

    sys::sceGuDisable(GuState::DepthTest);
    sys::sceGuDisable(GuState::CullFace);
    sys::sceGuDisable(GuState::Fog);
    sys::sceGuDisable(GuState::Texture2D);
    sys::sceGuEnable(GuState::Blend);
    sys::sceGuBlendFunc(
        BlendOp::Add,
        BlendFactor::SrcAlpha,
        BlendFactor::OneMinusSrcAlpha,
        0,
        0,
    );

    // 0. Hit flash border when player takes damage
    if p.hit_flash_ticks > 0 {
        let fc = if p.shield > 0.0 { 0x48FF_A030 } else { 0x6020_20FF };
        draw_rect(0, 0, 480, 8, fc);
        draw_rect(0, 264, 480, 272, fc);
        draw_rect(0, 8, 8, 264, fc);
        draw_rect(472, 8, 480, 264, fc);
    }

    // 1. Crosshair at screen center (240, 136): cyan default, red on aim-assist lock / hit
    let cx = 240i16;
    let cy = 136i16;
    let xhair_col = if world.aim_assist_active || world.last_shot_hit {
        0xE020_20FF
    } else {
        0xE0FF_E060
    };
    let gap = match w.kind {
        WeaponKind::AssaultRifle => 5i16,
        WeaponKind::Pistol => 3i16,
    };
    let arm = if p.scoped { 12i16 } else { 6i16 };
    draw_rect(cx - gap - arm, cy - 1, cx - gap, cy + 1, xhair_col);
    draw_rect(cx + gap, cy - 1, cx + gap + arm, cy + 1, xhair_col);
    draw_rect(cx - 1, cy - gap - arm, cx + 1, cy - gap, xhair_col);
    draw_rect(cx - 1, cy + gap, cx + 1, cy + gap + arm, xhair_col);
    draw_rect(cx - 1, cy - 1, cx + 1, cy + 1, xhair_col);

    // Authentic Halo CE M6D 2x Scope binocular brackets
    if p.scoped {
        let sc = 0xC0FF_D040;
        draw_rect(cx - 72, cy - 48, cx - 54, cy - 46, sc);
        draw_rect(cx - 72, cy - 48, cx - 70, cy - 30, sc);
        draw_rect(cx + 54, cy - 48, cx + 72, cy - 46, sc);
        draw_rect(cx + 70, cy - 48, cx + 72, cy - 30, sc);
        draw_rect(cx - 72, cy + 46, cx - 54, cy + 48, sc);
        draw_rect(cx - 72, cy + 30, cx - 70, cy + 48, sc);
        draw_rect(cx + 54, cy + 46, cx + 72, cy + 48, sc);
        draw_rect(cx + 70, cy + 30, cx + 72, cy + 48, sc);
        draw_rect(cx - 64, cy, cx - 22, cy + 1, 0x90FF_D040);
        draw_rect(cx + 22, cy, cx + 64, cy + 1, 0x90FF_D040);
    }

    // 2. Top-right Halo CE Shield Bar + 8-segment Health Pips
    let bar_x = 368i16;
    let bar_w = 104i16;
    let low_shield_flash = p.shield < 18.0 && ((world.tick_count / 6) & 1) == 0;
    let border_col = if low_shield_flash { 0xC020_20FF } else { 0x90FF_C040 };
    draw_rect(bar_x - 3, 6, bar_x + bar_w + 3, 18, 0x9018_0C04);
    draw_rect(bar_x - 3, 6, bar_x + bar_w + 3, 7, border_col);
    draw_rect(bar_x - 3, 17, bar_x + bar_w + 3, 18, border_col);
    let sw = ((p.shield / 75.0).clamp(0.0, 1.0) * bar_w as f32) as i16;
    if sw > 0 {
        let scol = if low_shield_flash { 0xE030_40FF } else { 0xE0FF_C840 };
        draw_rect(bar_x, 8, bar_x + sw, 16, scol);
    }
    // 8 distinct Halo CE health segments
    let segs_lit = ((p.health / 75.0).clamp(0.0, 1.0) * 8.0 + 0.49) as i16;
    let hcol = if p.health > 40.0 {
        0xE050_E870
    } else if p.health > 20.0 {
        0xE030_D0FF
    } else {
        0xE020_20FF
    };
    draw_rect(bar_x - 3, 20, bar_x + bar_w + 3, 29, 0x9010_0804);
    for si in 0..8i16 {
        let sx = bar_x + si * 13;
        let col = if si < segs_lit { hcol } else { 0x5030_4050 };
        draw_rect(sx, 22, sx + 11, 27, col);
    }

    // 3. Bottom-left Halo CE Motion Tracker Radar (Step 9.2!)
    let rcx = 40i16;
    let rcy = 232i16;
    let r_rad = 26i16;
    // Octagonal translucent navy radar disc + cyan rings (zero extra textures!)
    draw_rect(rcx - r_rad, rcy - 18, rcx + r_rad, rcy + 18, 0x7840_1C08);
    draw_rect(rcx - 18, rcy - r_rad, rcx + 18, rcy + r_rad, 0x7840_1C08);
    draw_rect(rcx - r_rad, rcy - 1, rcx + r_rad, rcy + 1, 0x50FF_C040);
    draw_rect(rcx - 1, rcy - r_rad, rcx + 1, rcy + r_rad, 0x50FF_C040);
    // Outer cyan frame ticks
    draw_rect(rcx - 18, rcy - r_rad, rcx + 18, rcy - r_rad + 1, 0xC0FF_D050);
    draw_rect(rcx - 18, rcy + r_rad - 1, rcx + 18, rcy + r_rad, 0xC0FF_D050);
    draw_rect(rcx - r_rad, rcy - 18, rcx - r_rad + 1, rcy + 18, 0xC0FF_D050);
    draw_rect(rcx + r_rad - 1, rcy - 18, rcx + r_rad, rcy + 18, 0xC0FF_D050);
    // Player center pip
    draw_rect(rcx - 2, rcy - 2, rcx + 2, rcy + 2, 0xFFFF_F080);

    // Plot nearby active bipeds & vehicles relative to player heading (18m radar range = ~6.0 wu)
    let (sy, cy_yaw) = sim_sin_cos(p.yaw);
    let radar_range_wu = 6.5f32;
    let inv_range = (r_rad as f32 - 3.0) / radar_range_wu;
    for (bi, b) in world.bipeds.iter().enumerate() {
        if bi == world.player_index || !b.active || b.health <= 0.0 {
            continue;
        }
        let dx = b.pos[0] - p.pos[0];
        let dy = b.pos[1] - p.pos[1];
        // Forward = (cy_yaw, sy), Right = (sy, -cy_yaw)
        let fwd = dx * cy_yaw + dy * sy;
        let right = dx * sy - dy * cy_yaw;
        let dist_sq = fwd * fwd + right * right;
        if dist_sq > radar_range_wu * radar_range_wu {
            continue;
        }
        let bx = rcx + (right * inv_range) as i16;
        let by = rcy - (fwd * inv_range) as i16;
        // Hostile Covenant = bright red; Allied Marines = Halo radar yellow
        let blip_col = if b.team != p.team { 0xFF20_20FF } else { 0xFF40_E8FF };
        draw_rect(bx - 2, by - 2, bx + 2, by + 2, blip_col);
    }

    // 4. Bottom-right Ammo Panel + Visual Magazine Pips
    draw_rect(344, 236, 474, 266, 0x9014_0A04);
    draw_rect(344, 236, 474, 237, 0xB0FF_C840);
    let spec = p.current_weapon_spec();
    let max_pips: i16 = if spec.mag_size <= 16 { spec.mag_size as i16 } else { 20 };
    let lit_pips = (((w.mag_ammo as f32) / (spec.mag_size as f32).max(1.0)) * (max_pips as f32) + 0.49) as i16;
    for pi in 0..max_pips {
        let px = 348 + pi * 6;
        let pc = if pi < lit_pips { 0xE0FF_D850 } else { 0x4040_4040 };
        draw_rect(px, 240, px + 4, 246, pc);
    }

    // 5. Campaign Banner backing (Chapter / Objective / Checkpoint / Mission Complete)
    let bkind = world.script_vm.banner_kind;
    if bkind != 0 && world.script_vm.banner_ticks > 0 {
        draw_rect(76, 42, 404, 62, 0xA824_1004);
        draw_rect(76, 42, 404, 43, 0xD0FF_D050);
        draw_rect(76, 61, 404, 62, 0xD0FF_D050);
    }

    sys::sceGuDisable(GuState::Blend);
    sys::sceGuEnable(GuState::DepthTest);
    sys::sceGuEnable(GuState::CullFace);

    // Draw crisp text labels (always enabled, even without profiler!)
    let mut ammo_line = StackBuf::<32>::new();
    let wname = match w.kind {
        WeaponKind::AssaultRifle => "AR",
        WeaponKind::Pistol => "M6D",
    };
    if let Some((vi, seat)) = world.biped_vehicle(world.player_index) {
        let v = &world.vehicles[vi];
        let vname = match v.kind {
            halo_sim::vehicle::VehicleKind::Warthog => "HOG",
            halo_sim::vehicle::VehicleKind::Banshee => "BSH",
            _ => "VEH",
        };
        let sname = match seat {
            halo_sim::vehicle::SeatRole::Driver => "DRV",
            halo_sim::vehicle::SeatRole::Gunner => "GUN",
            halo_sim::vehicle::SeatRole::Passenger => "PAS",
        };
        let kmh = (v.speed_wu() * 3.048 * 3.6) as u32;
        let _ = write!(ammo_line, "{} [{}] {:02}K", vname, sname, kmh);
    } else if p.reload_timer > 0 {
        let _ = write!(ammo_line, "{} RELOAD G:{}", wname, p.grenades);
    } else {
        let _ = write!(ammo_line, "{} {:02}/{:03} G:{}", wname, w.mag_ammo, w.reserve_ammo, p.grenades);
    }
    draw_text(350, 252, 0xFFFF_E080, ammo_line.as_str());

    if p.scoped {
        draw_text(cx + 52, cy - 56, 0xFFFF_D040, "2X");
    }

    // Scripted campaign toast banner text
    if bkind != 0 && world.script_vm.banner_ticks > 0 {
        let m = mission_by_id(world.script_vm.mission_id);
        match bkind {
            BANNER_CHAPTER => {
                let x = (240 - (m.title.len() as i16 * 4)).max(82);
                draw_text(x, 48, 0xFFFF_E890, m.title);
            }
            BANNER_OBJECTIVE => {
                let obj = world.script_vm.current_objective_text();
                let x = (240 - (obj.len() as i16 * 4)).max(82);
                draw_text(x, 48, 0xFF80_F0FF, obj);
            }
            BANNER_CHECKPOINT => {
                draw_text(172, 48, 0xFF70_FF90, "CHECKPOINT... DONE");
            }
            BANNER_MISSION_COMPLETE => {
                draw_text(176, 48, 0xFF60_FFE0, "MISSION COMPLETE!");
            }
            _ => {}
        }
    }

    if p.health <= 0.0 {
        draw_text(176, 124, 0xFF20_40FF, "RESPAWNING...");
    } else if world.biped_vehicle(world.player_index).is_none() {
        for v in &world.vehicles {
            if !v.active || v.model_id() >= 8 {
                continue;
            }
            let dx = v.pos[0] - p.pos[0];
            let dy = v.pos[1] - p.pos[1];
            let dz = v.pos[2] - p.pos[2];
            if dx * dx + dy * dy + dz * dz <= 2.4 * 2.4 {
                let msg = if v.model_id() == 6 { "[R] DRIVE WARTHOG" } else { "[R] FLY BANSHEE" };
                draw_text(168, 224, 0xFFFF_E080, msg);
                break;
            }
        }
    }

    HudDrawnState {
        mag_ammo: w.mag_ammo,
        reserve_ammo: w.reserve_ammo,
        grenades: p.grenades,
        health_int,
        shield_int,
    }
}
