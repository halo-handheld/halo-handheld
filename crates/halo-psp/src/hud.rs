//! Step 2.10: Minimal GE sprite HUD (crosshair, shield/health bars, weapon & ammo).
//! Drawn with 2-vertex GE sprites (`GuPrimitive::Sprites`). Always compiled in.
use core::ffi::c_void;
use core::fmt::Write;
use core::ptr;
use halo_prof::StackBuf;
use halo_sim::{WeaponKind, World};
use psp::sys::{self, BlendFactor, BlendOp, GuPrimitive, GuState, VertexType};

#[repr(C)]
#[derive(Clone, Copy)]
struct SolidSpriteVert {
    color: u32,
    x: i16,
    y: i16,
    z: i16,
    _pad: i16,
}

unsafe fn draw_rect(x0: i16, y0: i16, x1: i16, y1: i16, color_abgr: u32) {
    let verts = sys::sceGuGetMemory((2 * core::mem::size_of::<SolidSpriteVert>()) as i32)
        as *mut SolidSpriteVert;
    if verts.is_null() {
        return;
    }
    verts.add(0).write(SolidSpriteVert { color: color_abgr, x: x0, y: y0, z: 0, _pad: 0 });
    verts.add(1).write(SolidSpriteVert { color: color_abgr, x: x1, y: y1, z: 0, _pad: 0 });
    sys::sceGuDrawArray(
        GuPrimitive::Sprites,
        VertexType::COLOR_8888 | VertexType::VERTEX_16BIT | VertexType::TRANSFORM_2D,
        2,
        ptr::null(),
        verts as *const c_void,
    );
}

/// Snapshot of values drawn on the HUD for Step 2.10 debug verification against `halo-sim`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HudDrawnState {
    pub mag_ammo: u16,
    pub reserve_ammo: u16,
    pub grenades: u8,
    pub health_int: i32,
    pub shield_int: i32,
}

/// Draw crosshair, shield/health bars, and ammo readout. Returns drawn state for Step 2.10 check.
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

    // Hit flash border when player takes damage (Phase 4 combat feedback)
    if p.hit_flash_ticks > 0 {
        let fc = if p.shield > 0.0 { 0x48FF_A030 } else { 0x6020_20FF };
        draw_rect(0, 0, 480, 10, fc);
        draw_rect(0, 262, 480, 272, fc);
        draw_rect(0, 10, 10, 262, fc);
        draw_rect(470, 10, 480, 262, fc);
    }

    // 1. Crosshair at screen center (240, 136): cyan default, red on aim-assist lock / hit
    let cx = 240i16;
    let cy = 136i16;
    let xhair_col = if world.aim_assist_active || world.last_shot_hit {
        0xE020_20FF // red
    } else {
        0xE0FF_E060 // Halo HUD cyan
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
    // Center dot
    draw_rect(cx - 1, cy - 1, cx + 1, cy + 1, xhair_col);

    // Authentic Halo CE M6D 2x Scope binocular brackets & outer reticle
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

    // 2. Top-right Shield & Health bars
    let bar_x = 372i16;
    let bar_w = 100i16;
    // Shield bar (Halo cyan/blue)
    draw_rect(bar_x - 2, 6, bar_x + bar_w + 2, 16, 0x9000_0000);
    let sw = ((p.shield / 75.0).clamp(0.0, 1.0) * bar_w as f32) as i16;
    if sw > 0 {
        draw_rect(bar_x, 8, bar_x + sw, 14, 0xE0FF_C040);
    }
    // Health bar (8 segments, green/yellow/red)
    draw_rect(bar_x - 2, 18, bar_x + bar_w + 2, 26, 0x9000_0000);
    let hw = ((p.health / 75.0).clamp(0.0, 1.0) * bar_w as f32) as i16;
    let hcol = if p.health > 40.0 {
        0xE040_E060
    } else if p.health > 20.0 {
        0xE030_D0FF
    } else {
        0xE020_20FF
    };
    if hw > 0 {
        draw_rect(bar_x, 20, bar_x + hw, 24, hcol);
    }

    // 3. Bottom-right ammo & grenade panel backing
    draw_rect(348, 244, 474, 266, 0x9000_0000);

    sys::sceGuDisable(GuState::Blend);
    sys::sceGuEnable(GuState::DepthTest);
    sys::sceGuEnable(GuState::CullFace);

    // Draw ammo text via sprite font when available
    #[cfg(feature = "profiler")]
    {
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
        crate::overlay::Profiler::draw_text(352, 251, 0xFFFF_E080, ammo_line.as_str());
        if p.scoped {
            crate::overlay::Profiler::draw_text(cx + 52, cy - 56, 0xFFFF_D040, "2X");
        }
        if p.health <= 0.0 {
            crate::overlay::Profiler::draw_text(184, 124, 0xFF20_40FF, "RESPAWNING...");
        } else if world.biped_vehicle(world.player_index).is_none() {
            for v in &world.vehicles {
                if !v.active || v.model_id() >= 8 { continue; }
                let dx = v.pos[0] - p.pos[0];
                let dy = v.pos[1] - p.pos[1];
                let dz = v.pos[2] - p.pos[2];
                if dx * dx + dy * dy + dz * dz <= 2.4 * 2.4 {
                    let msg = if v.model_id() == 6 { "[R] DRIVE WARTHOG" } else { "[R] FLY BANSHEE" };
                    crate::overlay::Profiler::draw_text(168, 224, 0xFFFF_E080, msg);
                    break;
                }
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
