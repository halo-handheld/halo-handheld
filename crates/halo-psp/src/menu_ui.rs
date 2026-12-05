//! Phase 9 Menu UI Renderer (Main Menu, Extensible Mission Select, Pause Menu, Controls Screen).
//! Drawn cleanly with PSP GE 2D solid sprites + MSX pixel font (zero extra textures, 2 vblanks/frame).

use crate::font::{draw_rect, draw_text};
use core::fmt::Write;
use halo_menu::{MenuScreen, MenuState, CONTROLS_ROW_COUNT, REMAPPABLE_ACTIONS};
use halo_prof::StackBuf;
use halo_sim::controls::{action_name, button_name, ControlsConfig};
use pack_format::campaign::{mission_by_id, CAMPAIGN_MISSIONS, CAMPAIGN_MISSION_COUNT};
use psp::sys::{self, BlendFactor, BlendOp, GuState};

unsafe fn begin_2d() {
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
}

unsafe fn end_2d() {
    sys::sceGuDisable(GuState::Blend);
    sys::sceGuEnable(GuState::DepthTest);
    sys::sceGuEnable(GuState::CullFace);
}

unsafe fn draw_panel(x0: i16, y0: i16, x1: i16, y1: i16) {
    draw_rect(x0, y0, x1, y1, 0xC830_1406); // Halo CE deep translucent blue-glass
    draw_rect(x0, y0, x1, y0 + 2, 0xE0FF_D050);
    draw_rect(x0, y1 - 2, x1, y1, 0xE0FF_D050);
    draw_rect(x0, y0, x0 + 2, y1, 0xA0FF_C040);
    draw_rect(x1 - 2, y0, x1, y1, 0xA0FF_C040);
}

/// Render the active `halo-menu` screen cleanly at 480x272.
pub unsafe fn draw_menu(
    menu: &MenuState,
    controls: &ControlsConfig,
    mission_ticks: u32,
    objective: &str,
) {
    if !menu.is_open() {
        return;
    }

    begin_2d();
    // Dim full screen (darker on Main Menu, translucent on Pause)
    let dim = if menu.screen == MenuScreen::MainMenu { 0xD824_0E04 } else { 0x9810_0804 };
    draw_rect(0, 0, 480, 272, dim);

    match menu.screen {
        MenuScreen::MainMenu => {
            draw_panel(48, 22, 432, 64);
            draw_panel(80, 78, 400, 228);
            // Selection bar
            let sy = 96 + (menu.cursor as i16) * 24;
            draw_rect(90, sy - 4, 390, sy + 14, 0x90FF_B030);
            end_2d();

            draw_text(104, 32, 0xFFFF_E890, "HALO: COMBAT EVOLVED  [PSP]");
            draw_text(132, 48, 0xFFA0_D8FF, "PSP-3000 NATIVE RUST PORT");

            let items = [
                "PLAY CAMPAIGN",
                "MISSION SELECT",
                "CONTROLS & SETTINGS",
                if menu.has_checkpoint { "LOAD CHECKPOINT" } else { "LOAD CHECKPOINT (NONE)" },
                "EXIT",
            ];
            for (i, label) in items.iter().enumerate() {
                let y = 96 + (i as i16) * 24;
                let col = if i == menu.cursor { 0xFFFF_FFFF } else { 0xFFD0_C090 };
                let prefix = if i == menu.cursor { "> " } else { "  " };
                let mut line = StackBuf::<40>::new();
                let _ = write!(line, "{}{}", prefix, label);
                draw_text(108, y, col, line.as_str());
            }
            draw_text(92, 244, 0xFFA0_C0D0, "[D-PAD] MOVE   [X] SELECT");
        }
        MenuScreen::MissionSelect => {
            draw_panel(36, 18, 444, 52);
            draw_panel(36, 60, 444, 236);
            let sy = 76 + (menu.cursor as i16) * 26;
            if sy + 16 < 234 {
                draw_rect(44, sy - 4, 436, sy + 18, 0x90FF_B030);
            }
            end_2d();

            draw_text(132, 30, 0xFFFF_E890, "CAMPAIGN MISSION SELECT");
            let mut row = 0usize;
            for i in 0..CAMPAIGN_MISSION_COUNT {
                if (menu.installed_missions_mask & (1u16 << i)) == 0 {
                    continue;
                }
                let m = &CAMPAIGN_MISSIONS[i];
                let y = 76 + (row as i16) * 26;
                if y + 14 < 234 {
                    let col = if row == menu.cursor { 0xFFFF_FFFF } else { 0xFFD0_C090 };
                    let mut line = StackBuf::<48>::new();
                    let _ = write!(
                        line,
                        "{}{}. {} [{}]",
                        if row == menu.cursor { "> " } else { "  " },
                        row + 1,
                        m.title,
                        m.code
                    );
                    draw_text(50, y, col, line.as_str());
                    draw_text(66, y + 10, 0xFF90_B8C8, m.subtitle);
                }
                row += 1;
            }
            // BACK row
            let by = 76 + (row as i16) * 26;
            if by + 10 < 234 {
                let col = if row == menu.cursor { 0xFFFF_FFFF } else { 0xFFD0_C090 };
                draw_text(50, by, col, if row == menu.cursor { "> BACK" } else { "  BACK" });
            }
            draw_text(54, 246, 0xFFA0_C0D0, "[X] LAUNCH MISSION   [O] BACK");
        }
        MenuScreen::PauseMenu => {
            draw_panel(64, 18, 416, 66);
            draw_panel(88, 76, 392, 238);
            let sy = 90 + (menu.cursor as i16) * 23;
            draw_rect(96, sy - 3, 384, sy + 13, 0x90FF_B030);
            end_2d();

            let m = mission_by_id(menu.active_mission_id);
            let secs = mission_ticks / 30;
            let mut hdr = StackBuf::<48>::new();
            let _ = write!(hdr, "PAUSED - {}  {:02}:{:02}", m.title, secs / 60, secs % 60);
            draw_text(74, 28, 0xFFFF_E890, hdr.as_str());
            let mut obj_l = StackBuf::<48>::new();
            let _ = write!(obj_l, "OBJ: {}", objective);
            draw_text(74, 46, 0xFF80_E8FF, obj_l.as_str());

            let items = [
                "RESUME GAME",
                "SAVE CHECKPOINT",
                if menu.has_checkpoint { "LOAD CHECKPOINT" } else { "LOAD CHECKPOINT (NONE)" },
                "CONTROLS & SETTINGS",
                "MISSION SELECT",
                "MAIN MENU",
            ];
            for (i, label) in items.iter().enumerate() {
                let y = 90 + (i as i16) * 23;
                let col = if i == menu.cursor { 0xFFFF_FFFF } else { 0xFFD0_C090 };
                let mut line = StackBuf::<40>::new();
                let _ = write!(line, "{}{}", if i == menu.cursor { "> " } else { "  " }, label);
                draw_text(108, y, col, line.as_str());
            }
            draw_text(86, 248, 0xFFA0_C0D0, "[START/O] RESUME   [X] SELECT");
        }
        MenuScreen::ControlsMenu => {
            draw_panel(24, 12, 456, 40);
            draw_panel(24, 46, 456, 236);
            // Scrolling 10-row viewport across CONTROLS_ROW_COUNT (17 rows)
            let visible_rows = 10usize;
            let scroll = if menu.cursor >= visible_rows {
                (menu.cursor + 1 - visible_rows).min(CONTROLS_ROW_COUNT.saturating_sub(visible_rows))
            } else {
                0
            };
            let rel = menu.cursor.saturating_sub(scroll);
            let sy = 56 + (rel as i16) * 17;
            draw_rect(32, sy - 2, 448, sy + 12, 0x90FF_B030);
            end_2d();

            draw_text(120, 22, 0xFFFF_E890, "CONTROLS & SETTINGS");

            for vi in 0..visible_rows {
                let row = scroll + vi;
                if row >= CONTROLS_ROW_COUNT {
                    break;
                }
                let y = 56 + (vi as i16) * 17;
                let col = if row == menu.cursor { 0xFFFF_FFFF } else { 0xFFD0_C090 };
                let mut line = StackBuf::<52>::new();
                let pre = if row == menu.cursor { "> " } else { "  " };
                match row {
                    0 => { let _ = write!(line, "{}PRESET:      {}", pre, controls.preset.label()); }
                    1 => { let _ = write!(line, "{}AIM ASSIST:  {}", pre, controls.aim_assist.label()); }
                    2 => { let _ = write!(line, "{}SENSITIVITY: {}/10", pre, controls.sensitivity); }
                    3 => { let _ = write!(line, "{}INVERT Y:    {}", pre, if controls.invert_y { "ON" } else { "OFF" }); }
                    4 => { let _ = write!(line, "{}CROUCH MODE: {}", pre, if controls.table.crouch_toggle { "TOGGLE" } else { "HOLD" }); }
                    5..=14 => {
                        let act = REMAPPABLE_ACTIONS[row - 5];
                        let b = controls.table.bindings[act as usize];
                        let bmask = b.primary | b.secondary;
                        let val = if menu.awaiting_remap == Some(act) {
                            "[PRESS BUTTON]"
                        } else {
                            button_name(bmask)
                        };
                        let _ = write!(line, "{}{:12} {}", pre, action_name(act), val);
                    }
                    15 => { let _ = write!(line, "{}RESET TO PRESET", pre); }
                    _ => { let _ = write!(line, "{}SAVE & BACK", pre); }
                }
                draw_text(38, y, col, line.as_str());
            }

            let st = menu.status_str();
            if !st.is_empty() {
                draw_text(36, 246, 0xFF60_FFE0, st);
            } else {
                draw_text(36, 246, 0xFFA0_C0D0, "[L/R] CHANGE   [X] REMAP   [O] SAVE & BACK");
            }
        }
        MenuScreen::None => {
            end_2d();
        }
    }
}
