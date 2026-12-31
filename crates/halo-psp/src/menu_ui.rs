//! Authentic Halo: Combat Evolved Menu UI Renderer (Phase 10A).
//!
//! Renders over the live rotating 3D Halo Ringworld (`ui_assets::render_ui_ringworld`) using
//! authentic Bungie `ui.map` bitmaps (`halo_logo`, `difficulty_options[0..4]`, `sp_levels[0..10]`,
//! `list_item_bkd`) and Bungie `ui\large_ui` / `ui\small_ui` anti-aliased fonts.

use crate::font::{draw_rect, draw_text_large, draw_text_small, draw_text_splash, measure_text};
use crate::ui_assets::{self, draw_ui_sprite};
use core::fmt::Write;
use halo_menu::{MenuScreen, MenuState, CONTROLS_ROW_COUNT, REMAPPABLE_ACTIONS};
use halo_prof::StackBuf;
use halo_sim::controls::{action_name, button_name, ControlsConfig};
use pack_format::campaign::{
    mission_by_id, Difficulty, CAMPAIGN_MISSIONS, CAMPAIGN_MISSION_COUNT,
};
use pack_format::ui_pack::UiSpriteId;
use psp::sys::{self, BlendFactor, BlendOp, GuState};

// Classic Halo CE ice-blue / cyan UI palette (PSP ABGR = 0xAABBGGRR)
const COL_HALO_PANEL_BG: u32 = 0xA83C_1A06; // deep translucent cobalt glass
const COL_HALO_BORDER: u32 = 0xD8FF_C860;   // bright Halo sky-blue trim
const COL_HALO_INNER: u32 = 0x50FF_B040;    // subtle inner highlight line
const COL_HALO_HEADER: u32 = 0xFFFF_E490;   // pale ice-cyan header text
const COL_HALO_SEL_TEXT: u32 = 0xFFFF_FFFF; // pure white active item
const COL_HALO_TEXT: u32 = 0xFFE8_C088;     // Halo light-blue normal item
const COL_HALO_MUTED: u32 = 0xFFD0_9860;    // muted blue-grey subtitle/footer
const COL_HALO_DISABLED: u32 = 0x8078_7470; // dimmed gray for unavailable options
const COL_HALO_GOLD: u32 = 0xFF60_E8FF;     // status / highlight amber-gold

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

/// Draw an authentic Halo CE translucent cobalt-blue glass panel with crisp cyan framing.
unsafe fn draw_halo_panel(x0: i16, y0: i16, x1: i16, y1: i16) {
    begin_2d();
    draw_rect(x0, y0, x1, y1, COL_HALO_PANEL_BG);
    // Top & bottom glowing ice-blue bars
    draw_rect(x0, y0, x1, y0 + 2, COL_HALO_BORDER);
    draw_rect(x0, y1 - 2, x1, y1, COL_HALO_BORDER);
    // Left & right thin rails
    draw_rect(x0, y0 + 2, x0 + 1, y1 - 2, COL_HALO_INNER);
    draw_rect(x1 - 1, y0 + 2, x1, y1 - 2, COL_HALO_INNER);
    // Subtle top interior sheen
    draw_rect(x0 + 2, y0 + 2, x1 - 2, y0 + 5, 0x38FF_D880);
    end_2d();
}

/// Draw the Bungie `list_item_bkd` glowing highlight bar for the active cursor row.
unsafe fn draw_selection_bar(x0: i16, y0: i16, x1: i16, y1: i16) {
    if !draw_ui_sprite(UiSpriteId::ListItemBkd, x0, y0, x1, y1, 0xE8FF_E090) {
        begin_2d();
        draw_rect(x0, y0, x1, y1, 0x98FF_B840);
        end_2d();
    } else {
        // Subtle crisp left accent tick like Xbox Halo CE
        begin_2d();
        draw_rect(x0, y0 + 1, x0 + 3, y1 - 1, 0xFFFF_F0A0);
        end_2d();
    }
}

/// Draw a sky-blue framed Bungie map/mission preview thumbnail.
unsafe fn draw_map_thumb(x0: i16, y0: i16, x1: i16, y1: i16, mission_id: u8) {
    begin_2d();
    draw_rect(x0, y0, x1, y1, 0xC0FF_D060);
    draw_rect(x0 + 2, y0 + 2, x1 - 2, y1 - 2, 0xE020_1004);
    end_2d();
    let _ = draw_ui_sprite(
        UiSpriteId::mission_thumb(mission_id),
        x0 + 2,
        y0 + 2,
        x1 - 2,
        y1 - 2,
        0xFFFF_FFFF,
    );
}

/// Draw centered Bungie title bar header at top of sub-menus.
unsafe fn draw_screen_header(title: &str) {
    draw_halo_panel(20, 12, 460, 38);
    let tw = measure_text(title, true);
    let tx = (480 - tw) / 2;
    draw_text_large(tx.max(28), 16, COL_HALO_HEADER, title);
}

/// Authentic Halo orbital ring spinner (12 integer-placed segments, zero alloc, zero float math).
/// Steps smoothly at ~15 Hz (`(frame_idx / 2) % 12`) inside one `begin_2d()`/`end_2d()` batch.
unsafe fn draw_halo_spinner(cx: i16, cy: i16, radius: i16, frame_idx: u32) {
    // 12-point unit circle scaled by 100 (`cos`, `sin` clockwise from 12 o'clock)
    const RING: [(i16, i16); 12] = [
        (0, -100),
        (50, -87),
        (87, -50),
        (100, 0),
        (87, 50),
        (50, 87),
        (0, 100),
        (-50, 87),
        (-87, 50),
        (-100, 0),
        (-87, -50),
        (-50, -87),
    ];
    let head = ((frame_idx / 2) % 12) as i32;
    let half_sz: i16 = if radius >= 12 { 2 } else { 1 };
    let r = radius as i32;
    begin_2d();
    for (i, &(ox, oy)) in RING.iter().enumerate() {
        let px = cx + ((ox as i32 * r) / 100) as i16;
        let py = cy + ((oy as i32 * r) / 100) as i16;
        // Distance behind leading head around the ring (0 = brightest head, 11 = tail)
        let age = (head - i as i32).rem_euclid(12);
        let col = match age {
            0 => 0xFFFF_FFFF, // pure white leading spark
            1 => COL_HALO_GOLD, // bright amber-gold wake
            2 => 0xF0FF_E28A, // electric Halo cyan
            3 => 0xD0FF_C860,
            4 => 0xA8FF_B848,
            5 => 0x78FF_A838,
            6 => 0x52D8_8A2C,
            _ => 0x36B0_6820, // subtle resting ring track
        };
        let extra = if age == 0 && radius >= 10 { 1 } else { 0 };
        draw_rect(
            px - half_sz - extra,
            py - half_sz - extra,
            px + half_sz + extra + 1,
            py + half_sz + extra + 1,
            col,
        );
    }
    // Subtle pulsing center pip on larger spinners
    if radius >= 10 {
        let pulse = ((frame_idx / 6) & 1) == 0;
        let core_col = if pulse { 0xB8FF_E490 } else { 0x58FF_C860 };
        draw_rect(cx - 1, cy - 1, cx + 2, cy + 2, core_col);
    }
    end_2d();
}

/// Minimalist Halo multi-step connection progress bar (`active` in `0..total`).
unsafe fn draw_step_bar(x: i16, y: i16, w: i16, active: u8, total: u8, frame_idx: u32) {
    let n = total.max(1) as i16;
    let gap: i16 = 6;
    let seg_w = ((w - gap * (n - 1)) / n).max(16);
    let pulse = ((frame_idx / 5) & 1) == 0;
    begin_2d();
    for i in 0..n {
        let sx = x + i * (seg_w + gap);
        let fill = if (i as u8) < active {
            COL_HALO_BORDER // completed: crisp Halo cyan
        } else if (i as u8) == active {
            if pulse { 0xFFFF_F0A8 } else { COL_HALO_GOLD } // active: gently pulsing amber-gold
        } else {
            0x4480_5830 // upcoming: muted cobalt track
        };
        draw_rect(sx, y, sx + seg_w, y + 4, 0x9020_1004);
        draw_rect(sx + 1, y + 1, sx + seg_w - 1, y + 3, fill);
    }
    end_2d();
}

/// Held on screen while the single-threaded mission initialization runs.
pub unsafe fn draw_loading(mid: u8, difficulty: Difficulty) {
    draw_halo_panel(22, 177, 458, 247);
    draw_text_small(37, 185, COL_HALO_HEADER, "LOADING");
    let title = mission_by_id(mid).title;
    draw_text_large(36, 207, COL_HALO_SEL_TEXT, title);
    let name = difficulty.name();
    draw_text_small(443 - measure_text(name, false), 185, COL_HALO_TEXT, name);
    draw_halo_spinner(432, 222, 11, 0);
}

/// Render the active `halo-menu` screen cleanly at 480x272.
pub unsafe fn draw_menu(
    menu: &MenuState,
    controls: &ControlsConfig,
    mission_ticks: u32,
    frame_idx: u32,
    objective: &str,
) {
    if !menu.is_open() {
        return;
    }

    if menu.text_request().is_some() {
        // The system keyboard is translucent. Keep the moving ring behind it,
        // without a second layer of labels or focus bars showing through.
        begin_2d();
        draw_rect(0, 0, 480, 272, 0xAF28_1004);
        end_2d();
        return;
    }

    // Only dim on PauseMenu (or if 3D Ringworld failed to load). Frontend lets Ringworld shine!
    if !menu.is_frontend() {
        begin_2d();
        draw_rect(0, 0, 480, 272, 0x9018_0A02);
        end_2d();
    } else if !ui_assets::is_loaded() {
        begin_2d();
        draw_rect(0, 0, 480, 272, 0xE020_0C02);
        end_2d();
    }

    match menu.screen {
        MenuScreen::MainMenu => {
            // Iconic metallic HALO HANDHELD title logo centered cleanly above the main menu
            if !ui_assets::draw_halo_handheld_logo(76, 8, 404, 90, 0xFFFF_FFFF) {
                draw_halo_panel(48, 16, 432, 62);
                draw_text_large(146, 28, COL_HALO_HEADER, "HALO HANDHELD");
            }
            // Minecraft-inspired tilted pulsing Halo splash banner tucked beside the logo corner
            draw_text_splash(388.0, 72.0, halo_menu::MAIN_MENU_SPLASH_TEXT, frame_idx);

            // Centered translucent Halo cobalt-blue glass menu list directly beneath the logo
            draw_halo_panel(82, 96, 398, 234);
            let sy = 102 + (menu.cursor as i16) * 18;
            draw_selection_bar(88, sy - 2, 392, sy + 15);

            let ff_installed = menu.has_any_firefight_installed();
            let items = [
                if menu.campaign_locked { "CAMPAIGN (LOCKED)" } else { "CAMPAIGN" },
                if menu.campaign_locked { "MISSION SELECT (LOCKED)" } else { "MISSION SELECT" },
                "MULTIPLAYER",
                if ff_installed {
                    "FIREFIGHT"
                } else {
                    "FIREFIGHT (RUN INSTALLER)"
                },
                "SETTINGS",
                if menu.campaign_locked {
                    "LOAD CHECKPOINT (LOCKED)"
                } else if menu.has_checkpoint {
                    "LOAD CHECKPOINT"
                } else {
                    "LOAD CHECKPOINT (NONE)"
                },
                "EXIT",
            ];
            for (i, label) in items.iter().enumerate() {
                let y = 103 + (i as i16) * 18;
                let locked_row = (menu.campaign_locked && matches!(i, 0 | 1 | 5))
                    || (i == 3 && !ff_installed);
                let col = if locked_row {
                    COL_HALO_MUTED
                } else if i == menu.cursor {
                    COL_HALO_SEL_TEXT
                } else {
                    COL_HALO_TEXT
                };
                draw_text_large(96, y, col, label);
            }

            // Subtle bottom-right version stamp + status / footer bar over space
            let mut vbuf = [0u8; 20];
            let ver = halo_net::lobby::GAME_VERSION.format_str(&mut vbuf);
            draw_text_small(466 - measure_text(ver, false), 236, COL_HALO_GOLD, ver);
            let st = menu.status_str();
            if !st.is_empty() {
                draw_text_small(26, 250, COL_HALO_GOLD, st);
            } else {
                draw_text_small(26, 250, COL_HALO_MUTED, "[D-PAD] NAVIGATE   [X] SELECT");
            }
            draw_text_small(378, 250, COL_HALO_MUTED, "PSP EDITION");
        }

        MenuScreen::MissionSelect => {
            draw_screen_header("SELECT CAMPAIGN MISSION");

            // Left panel: installed campaign mission list
            draw_halo_panel(16, 46, 254, 238);
            let first_row = menu.cursor.saturating_sub(7);
            let sy = 56 + ((menu.cursor - first_row) as i16) * 22;
            if sy + 18 < 236 {
                draw_selection_bar(22, sy - 2, 248, sy + 18);
            }

            let mut row = 0usize;
            let mut highlighted_mid: Option<u8> = None;
            for i in 0..CAMPAIGN_MISSION_COUNT {
                if pack_format::campaign::MpMatchConfig::is_mp_mission(CAMPAIGN_MISSIONS[i].id) || (menu.installed_missions_mask & (1u32 << i)) == 0 {
                    continue;
                }
                let m = &CAMPAIGN_MISSIONS[i];
                let y = 57 + (row as i16 - first_row as i16) * 22;
                if row == menu.cursor {
                    highlighted_mid = Some(m.id);
                }
                if row >= first_row && y + 16 < 236 {
                    let col = if row == menu.cursor {
                        COL_HALO_SEL_TEXT
                    } else {
                        COL_HALO_TEXT
                    };
                    let mut line = StackBuf::<36>::new();
                    let _ = write!(line, "{}. {}", m.id + 1, m.title);
                    draw_text_small(28, y + 2, col, line.as_str());
                }
                row += 1;
            }
            let by = 57 + (row as i16 - first_row as i16) * 22;
            if by + 14 < 236 {
                let col = if row == menu.cursor {
                    COL_HALO_SEL_TEXT
                } else {
                    COL_HALO_TEXT
                };
                draw_text_small(28, by + 2, col, "BACK");
            }

            // Right panel: Authentic Bungie `sp_levels` campaign preview art + mission briefing!
            draw_halo_panel(262, 46, 464, 238);
            let preview_id = highlighted_mid.unwrap_or(menu.active_mission_id);
            let pm = mission_by_id(preview_id);
            begin_2d();
            draw_rect(273, 55, 453, 149, 0xC0FF_D060);
            end_2d();
            let _ = draw_ui_sprite(
                UiSpriteId::mission_thumb(preview_id),
                275,
                57,
                451,
                147,
                0xFFFF_FFFF,
            );

            draw_text_small(272, 156, COL_HALO_HEADER, pm.title);
            let mut info = StackBuf::<40>::new();
            let _ = write!(info, "MAP: {}  |  {} SECTIONS", pm.code, pm.bsp_count);
            draw_text_small(272, 176, COL_HALO_TEXT, info.as_str());
            if pm.has_vehicles {
                draw_text_small(272, 196, COL_HALO_GOLD, "VEHICLES & OUTDOOR");
            } else {
                draw_text_small(272, 196, COL_HALO_GOLD, "SHIPBOARD COMBAT");
            }
            draw_text_small(272, 214, COL_HALO_MUTED, pm.objectives[0]);

            draw_text_small(
                24,
                250,
                COL_HALO_MUTED,
                "[X] CHOOSE DIFFICULTY   [O] BACK",
            );
        }

        MenuScreen::MultiplayerHome | MenuScreen::DedicatedServer | MenuScreen::AdHocLobby => {
            use halo_menu::lobby::view::{draw_frontend, Draw, Ink};
            draw_frontend(menu, |item| match item {
                Draw::Header(text) => draw_screen_header(text),
                Draw::Panel(x, y, right, bottom) => draw_halo_panel(x, y, right, bottom),
                Draw::Focus(x, y, right, bottom) => draw_selection_bar(x, y, right, bottom),
                Draw::MapThumb(x, y, right, bottom, mid) => draw_map_thumb(x, y, right, bottom, mid),
                Draw::Emblem(cx, cy, emblem_id, color_idx) => {
                    use pack_format::campaign::{MP_COLOR_ABGR, MP_COLOR_COUNT};
                    let armor = MP_COLOR_ABGR[(color_idx as usize) % MP_COLOR_COUNT];
                    begin_2d();
                    draw_profile_emblem(cx, cy, 5, emblem_id, armor);
                    end_2d();
                }
                Draw::LockIcon(x, y) => {
                    begin_2d();
                    // Compact 9x10 pixel gold padlock (shackle arch + body + keyhole).
                    draw_rect(x + 2, y, x + 7, y + 1, COL_HALO_GOLD);
                    draw_rect(x + 1, y + 1, x + 2, y + 4, COL_HALO_GOLD);
                    draw_rect(x + 7, y + 1, x + 8, y + 4, COL_HALO_GOLD);
                    draw_rect(x, y + 4, x + 9, y + 10, COL_HALO_GOLD);
                    draw_rect(x + 1, y + 4, x + 8, y + 5, 0xFFFF_F0A8);
                    draw_rect(x + 4, y + 6, x + 5, y + 8, 0xFF18_120A);
                    draw_rect(x + 4, y + 8, x + 5, y + 9, 0xFF38_2810);
                    end_2d();
                }
                Draw::ScrollBar { x, y0, y1, offset, visible, total } => {
                    if total > visible && y1 > y0 + 8 {
                        let track_h = (y1 - y0) as i32;
                        let vis = visible.max(1) as i32;
                        let tot = total.max(1) as i32;
                        let max_off = (tot - vis).max(1);
                        let off = (offset as i32).min(max_off);
                        let thumb_h = ((track_h * vis) / tot).clamp(12, track_h - 2);
                        let travel = (track_h - thumb_h).max(0);
                        let thumb_y = y0 as i32 + (travel * off) / max_off;
                        begin_2d();
                        // Recessed Halo track rail + subtle border
                        draw_rect(x, y0, x + 5, y1, 0xBB8A_5C2C);
                        draw_rect(x + 1, y0 + 1, x + 4, y1 - 1, 0xCC24_1206);
                        // Bright sliding thumb proportional to visible/total rows
                        draw_rect(x + 1, thumb_y as i16, x + 4, (thumb_y + thumb_h) as i16, COL_HALO_HEADER);
                        draw_rect(x + 1, thumb_y as i16, x + 4, (thumb_y + 2) as i16, 0xFFFF_F2DC);
                        // Subtle up/down overflow pips when more items exist above or below
                        if off > 0 {
                            draw_rect(x + 1, y0 - 3, x + 4, y0 - 1, COL_HALO_GOLD);
                        }
                        if off < max_off {
                            draw_rect(x + 1, y1 + 1, x + 4, y1 + 3, COL_HALO_GOLD);
                        }
                        end_2d();
                    }
                }
                Draw::Spinner { cx, cy, radius } => draw_halo_spinner(cx, cy, radius, frame_idx),
                Draw::StepBar { x, y, w, active, total } => draw_step_bar(x, y, w, active, total, frame_idx),
                Draw::ChatLine(x, y, max_w, ink, sender, body) => {
                    let sender_color = match ink {
                        Ink::Label => COL_HALO_TEXT,
                        Ink::Selected => COL_HALO_SEL_TEXT,
                        Ink::Header => COL_HALO_HEADER,
                        Ink::Muted => COL_HALO_MUTED,
                        Ink::Gold => COL_HALO_GOLD,
                        Ink::Good => 0xFF91_FF8E,
                        Ink::Slow => 0xFF86_89FF,
                    };
                    let mut prefix = StackBuf::<16>::new();
                    let _ = write!(prefix, "{sender}: ");
                    let pstr = halo_menu::lobby::view::fit_column(
                        prefix.as_str(),
                        max_w,
                        |s| measure_text(s, false),
                    );
                    draw_text_small(x, y, sender_color, pstr);
                    let pw = measure_text(pstr, false);
                    let rem = max_w - pw;
                    if rem > 8 {
                        let bstr = halo_menu::lobby::view::fit_column(
                            body,
                            rem,
                            |s| measure_text(s, false),
                        );
                        draw_text_small(x + pw, y, COL_HALO_SEL_TEXT, bstr);
                    }
                }
                Draw::Text(x, y, ink, text) | Draw::Column(x, y, _, ink, text) => {
                    let text = if let Draw::Column(_, _, w, _, _) = item {
                        halo_menu::lobby::view::fit_column(text, w, |s| measure_text(s, false))
                    } else { text };
                    let color = match ink {
                        Ink::Label => COL_HALO_TEXT,
                        Ink::Selected => COL_HALO_SEL_TEXT,
                        Ink::Header => COL_HALO_HEADER,
                        Ink::Muted => COL_HALO_MUTED,
                        Ink::Gold => COL_HALO_GOLD,
                        Ink::Good => 0xFF91_FF8E,
                        Ink::Slow => 0xFF86_89FF,
                    };
                    draw_text_small(x, y, color, text);
                }
            });
        }
        MenuScreen::PlayerProfile => {
            use pack_format::campaign::{
                CAREER_WEAPON_COUNT, CAREER_WEAPON_NAMES, HELMET_COUNT, MP_COLOR_ABGR,
                MP_COLOR_COUNT, MP_COLOR_NAMES, PROFILE_EMBLEM_NAMES, PROFILE_HELMET_NAMES,
                VISOR_COLOR_ABGR, VISOR_COLOR_COUNT, VISOR_COLOR_NAMES,
            };
            let cidx = (menu.profile.ffa_color as usize) % MP_COLOR_COUNT;
            let hidx = (menu.profile.helmet as usize) % HELMET_COUNT;
            let vidx = (menu.profile.visor_color as usize) % VISOR_COLOR_COUNT;
            let eidx = (menu.emblem as usize) % PROFILE_EMBLEM_NAMES.len();
            let armor_abgr = MP_COLOR_ABGR[cidx];
            let visor_abgr = VISOR_COLOR_ABGR[vidx];
            let (kd_w, kd_f) = menu.career.kd_hundredths();

            if menu.profile_page == halo_menu::ProfilePage::Stats {
                draw_screen_header("PLAYER STATS");
                draw_halo_panel(16, 46, 232, 236);
                draw_text_small(28, 52, COL_HALO_GOLD, menu.profile.as_str());
                let mut sbuf = StackBuf::<32>::new();
                let draw_stat = |y: i16, label: &str, val: &str, vcol: u32| {
                    draw_text_small(28, y, COL_HALO_HEADER, label);
                    draw_text_small(142, y, vcol, val);
                };
                sbuf.clear();
                let _ = write!(sbuf, "{}", menu.career.kills);
                draw_stat(74, "KILLS", sbuf.as_str(), COL_HALO_SEL_TEXT);
                sbuf.clear();
                let _ = write!(sbuf, "{}", menu.career.deaths);
                draw_stat(94, "DEATHS", sbuf.as_str(), COL_HALO_TEXT);
                sbuf.clear();
                let _ = write!(sbuf, "{}.{:02}", kd_w, kd_f);
                draw_stat(114, "K/D RATIO", sbuf.as_str(), COL_HALO_GOLD);
                sbuf.clear();
                let _ = write!(sbuf, "{}", menu.career.wins);
                draw_stat(134, "WINS", sbuf.as_str(), COL_HALO_SEL_TEXT);
                sbuf.clear();
                let _ = write!(sbuf, "{}", menu.career.matches);
                draw_stat(154, "MATCHES", sbuf.as_str(), COL_HALO_TEXT);
                sbuf.clear();
                let _ = write!(sbuf, "{}", menu.career.best_spree);
                draw_stat(174, "BEST SPREE", sbuf.as_str(), COL_HALO_GOLD);
                draw_text_small(28, 196, COL_HALO_HEADER, "FAVORITE WEAPON");
                draw_text_small(28, 212, COL_HALO_SEL_TEXT, menu.career.favorite_weapon_name());

                // Right panel: lifetime kills by weapon
                draw_halo_panel(242, 46, 466, 236);
                draw_text_small(254, 52, COL_HALO_HEADER, "WEAPON KILLS");
                for wi in 0..CAREER_WEAPON_COUNT {
                    let y = 74 + (wi as i16) * 19;
                    draw_text_small(254, y, COL_HALO_TEXT, CAREER_WEAPON_NAMES[wi]);
                    sbuf.clear();
                    let _ = write!(sbuf, "{}", menu.career.weapon_kills[wi]);
                    let kcol = if menu.career.weapon_kills[wi] > 0 { COL_HALO_GOLD } else { COL_HALO_MUTED };
                    draw_text_small(414, y, kcol, sbuf.as_str());
                }

                draw_text_small(18, 250, COL_HALO_MUTED, "[X] / [O] BACK TO PLAYER OPTIONS");
            } else {
                use halo_menu::ProfileField::*;
                let options = menu.profile_page == halo_menu::ProfilePage::Options;
                draw_screen_header(if options { "PLAYER OPTIONS" } else { "CUSTOMIZE ARMOR" });

                use pack_format::campaign::{CHESTS, SHOULDERS};
                draw_halo_panel(16, 46, 290, 236);
                let name = menu.profile.as_str();
                let tag = menu.profile.service_tag_str();
                let a = menu.profile.armor;
                let accent = |id: u8| if id == 0 { "MATCH" } else { MP_COLOR_NAMES[(id - 1) as usize % MP_COLOR_COUNT] };
                let (top, step) = if options {
                    (72, 32)
                } else if menu.row_count() > 9 {
                    (54, 16) // Leave room for status text when chest accessories are enabled.
                } else {
                    (54, 18)
                };
                let y = top + step * menu.cursor as i16;
                draw_selection_bar(22, y - 1, 284, y + if options { 22 } else { 16 });
                for (row, &field) in menu.profile_page.fields().iter().enumerate() {
                    let (label, value) = match field {
                        Callsign => ("CALLSIGN", name),
                        ServiceTag => ("SERVICE TAG", if tag.is_empty() { "NONE" } else { tag }),
                        Stats => ("PLAYER STATS", ""),
                        Customize => ("CUSTOMIZE ARMOR", ""),
                        Primary => ("PRIMARY", MP_COLOR_NAMES[cidx]),
                        Helmet => ("HELMET", PROFILE_HELMET_NAMES[hidx]),
                        Visor => ("VISOR", VISOR_COLOR_NAMES[vidx]),
                        Emblem => ("EMBLEM", PROFILE_EMBLEM_NAMES[eidx]),
                        LeftPad => ("LEFT SHOULDER", SHOULDERS[a.left as usize % SHOULDERS.len()]),
                        RightPad => ("RIGHT SHOULDER", SHOULDERS[a.right as usize % SHOULDERS.len()]),
                        Chest => ("CHEST", CHESTS[a.chest as usize % CHESTS.len()]),
                        Secondary => ("SECONDARY", accent(a.secondary)),
                        Detail => ("DETAIL", accent(a.detail)),
                        Save => ("SAVE & BACK", ""),
                    };
                    let y = top + step * row as i16;
                    let selected = menu.cursor == row;
                    let color = if selected { COL_HALO_SEL_TEXT } else { COL_HALO_HEADER };
                    if options {
                        draw_text_large(29, y + 2, color, label);
                    } else {
                        draw_text_small(29, y, color, label);
                    }
                    let x = (275 - measure_text(value, false)).max(150);
                    draw_text_small(x, if options { y + 4 } else { y }, if selected { COL_HALO_GOLD } else { COL_HALO_TEXT }, value);
                    let chip = match field {
                        Primary => Some(armor_abgr),
                        Visor => Some(visor_abgr),
                        Secondary | Detail => {
                            let paint = if field == Secondary { a.secondary } else { a.detail };
                            Some(if paint == 0 { armor_abgr } else { MP_COLOR_ABGR[(paint - 1) as usize % MP_COLOR_COUNT] })
                        }
                        _ => None,
                    };
                    if let Some(rgb) = chip {
                        begin_2d();
                        draw_rect(x - 16, y + 5, x - 6, y + 13, rgb);
                        end_2d();
                    }
                }

                if !menu.status_str().is_empty() {
                    draw_text_small(30, 219, COL_HALO_GOLD, menu.status_str());
                }

                // Right panel: Live 3D Rotating Spartan Preview + Emblem Badge & Compact Career Bar
                draw_halo_panel(298, 46, 466, 236);
                draw_text_small(308, 50, COL_HALO_HEADER, "SPARTAN PREVIEW");
                begin_2d();
                // Subtle dark studio stage for the live 3D Spartan viewport (304..460, 66..184)
                draw_rect(304, 66, 460, 184, 0xD812_0C06);
                draw_rect(304, 66, 460, 68, armor_abgr);
                draw_rect(304, 182, 460, 184, (armor_abgr & 0x00FF_FFFF) | 0x9000_0000);
                // Emblem badge tucked cleanly in top-right corner of preview stage
                draw_profile_emblem(446, 80, 10, eidx as u8, armor_abgr);
                end_2d();
                let mut nbuf = StackBuf::<24>::new();
                if tag.is_empty() {
                    let _ = write!(nbuf, "{}", name);
                } else {
                    let _ = write!(nbuf, "{} [{}]", name, tag);
                }
                let pw = measure_text(nbuf.as_str(), false);
                draw_text_small((382 - pw / 2).max(304), 188, COL_HALO_SEL_TEXT, nbuf.as_str());
                let mut abuf = StackBuf::<36>::new();
                let _ = write!(abuf, "{} / {}", PROFILE_HELMET_NAMES[hidx], VISOR_COLOR_NAMES[vidx]);
                let aw = measure_text(abuf.as_str(), false);
                draw_text_small((382 - aw / 2).max(304), 202, visor_abgr, abuf.as_str());
                let mut kbuf = StackBuf::<36>::new();
                let _ = write!(kbuf, "K:{} W:{} KD:{}.{:02}", menu.career.kills, menu.career.wins, kd_w, kd_f);
                let kw = measure_text(kbuf.as_str(), false);
                draw_text_small((382 - kw / 2).max(304), 216, COL_HALO_MUTED, kbuf.as_str());

                let footer = match menu.profile_page.fields()[menu.cursor] {
                    Callsign => "[X] EDIT CALLSIGN   [TRI] PRESET   [O] BACK",
                    ServiceTag => "[X] EDIT TAG   [TRI] CLEAR   [O] BACK",
                    Stats | Customize | Save => "[X] SELECT   [O] BACK",
                    _ => "[LEFT/RIGHT] CHANGE   [O] BACK",
                };
                draw_text_small(18, 250, COL_HALO_MUTED, footer);
            }
        }
        MenuScreen::MultiplayerSelect => {
            use pack_format::campaign::{
                MpMatchConfig, BATTLE_CREEK_MISSION_ID, BLOOD_GULCH_MISSION_ID,
                CHILL_OUT_MISSION_ID, DAMNATION_MISSION_ID, HANG_EM_HIGH_MISSION_ID,
                SIDEWINDER_MISSION_ID, WIZARD_MISSION_ID,
            };
            draw_screen_header("LOCAL PRACTICE");

            // Left panel: clean 7-map list + BACK (22px pitch fits all 8 cleanly inside 46..238)
            draw_halo_panel(16, 46, 222, 238);
            let sy = 53 + (menu.cursor as i16) * 22;
            draw_selection_bar(22, sy - 2, 216, sy + 17);

            let items = [
                "BLOOD GULCH",
                "BATTLE CREEK",
                "HANG 'EM HIGH",
                "CHILL OUT",
                "WIZARD",
                "DAMNATION",
                "SIDEWINDER",
                "BACK",
            ];
            for (i, label) in items.iter().enumerate() {
                let y = 55 + (i as i16) * 22;
                let col = if i == menu.cursor { COL_HALO_SEL_TEXT } else { COL_HALO_TEXT };
                draw_text_large(30, y, col, label);
            }

            // Right panel: Authentic Bungie `mp_map_grafix` preview + clean map briefing
            draw_halo_panel(230, 46, 466, 238);
            let preview_id = match menu.cursor {
                0 => BLOOD_GULCH_MISSION_ID,
                1 => BATTLE_CREEK_MISSION_ID,
                2 => HANG_EM_HIGH_MISSION_ID,
                3 => CHILL_OUT_MISSION_ID,
                4 => WIZARD_MISSION_ID,
                5 => DAMNATION_MISSION_ID,
                6 => SIDEWINDER_MISSION_ID,
                _ if MpMatchConfig::is_mp_mission(menu.pending_mission_id) => {
                    menu.pending_mission_id
                }
                _ => BLOOD_GULCH_MISSION_ID,
            };
            let pm = mission_by_id(preview_id);
            draw_map_thumb(274, 54, 422, 166, preview_id);
            draw_text_small(242, 174, COL_HALO_HEADER, pm.title);
            draw_text_small(242, 194, COL_HALO_GOLD, pm.subtitle);
            let detail = match preview_id {
                BLOOD_GULCH_MISSION_ID => "4-16 PLAYERS  |  VEHICLES",
                BATTLE_CREEK_MISSION_ID => "2-8 PLAYERS  |  TELEPORTERS",
                CHILL_OUT_MISSION_ID => "2-8 PLAYERS  |  TELEPORTERS",
                WIZARD_MISSION_ID => "2-8 PLAYERS  |  4 TELEPORTERS",
                DAMNATION_MISSION_ID => "4-8 PLAYERS  |  MULTI-TIER",
                SIDEWINDER_MISSION_ID => "4-16 PLAYERS  |  SNOW VEHICLES",
                _ => "4-16 PLAYERS  |  MULTI-TIER",
            };
            draw_text_small(242, 214, COL_HALO_MUTED, detail);

            let st = menu.status_str();
            if !st.is_empty() {
                draw_text_small(24, 250, COL_HALO_GOLD, st);
            } else {
                draw_text_small(24, 250, COL_HALO_MUTED, "[X] SELECT MAP   [O] BACK");
            }
        }
        MenuScreen::MultiplayerSetup => {
            use pack_format::campaign::{MP_COLOR_ABGR, MP_COLOR_COUNT, MP_COLOR_NAMES};
            let pm = mission_by_id(menu.pending_mission_id);
            let cfg = menu.mp_config;
            draw_screen_header("MULTIPLAYER MATCH SETUP");
            draw_halo_panel(26, 44, 454, 240);

            let mut hdr = StackBuf::<48>::new();
            let _ = write!(hdr, "MAP: {}", pm.title);
            draw_text_small(38, 47, COL_HALO_GOLD, hdr.as_str());

            let is_ctf = matches!(
                cfg.mode,
                pack_format::campaign::MpMode::CaptureTheFlag
                    | pack_format::campaign::MpMode::TeamOddball
            );
            let c1_idx = if is_ctf { 0 } else { (cfg.team1_color as usize) % MP_COLOR_COUNT };
            let c2_idx = if is_ctf { 1 } else { (cfg.team2_color as usize) % MP_COLOR_COUNT };
            let is_ffa = !cfg.mode.is_team();
            let row_y = |i: usize| -> i16 {
                let vis = if is_ffa && i > 5 { i - 1 } else { i };
                63 + (vis as i16) * 14
            };

            let sy = row_y(menu.cursor);
            draw_selection_bar(34, sy - 2, 446, sy + 11);

            // Color preview swatches on rows 7 & 8 (only shown for team modes)
            if !is_ffa {
                begin_2d();
                draw_rect(352, row_y(7) + 1, 368, row_y(7) + 10, MP_COLOR_ABGR[c1_idx]);
                draw_rect(352, row_y(8) + 1, 368, row_y(8) + 10, MP_COLOR_ABGR[c2_idx]);
                end_2d();
            }

            let mut r0 = StackBuf::<44>::new();
            let _ = write!(r0, "GAME MODE:      < {} >", cfg.mode.name());
            let mut r1 = StackBuf::<44>::new();
            let _ = write!(r1, "VARIANT:        < {} >", cfg.variant.name());
            let mut r2 = StackBuf::<44>::new();
            let _ = write!(r2, "SCORE LIMIT:    < {} {} >", cfg.score_limit, cfg.mode.score_unit());
            let mut r3 = StackBuf::<40>::new();
            let _ = write!(r3, "BOT SKILL:      < {} >", menu.selected_difficulty.name());
            let mut r4 = StackBuf::<44>::new();
            let mut r5 = StackBuf::<44>::new();
            if is_ffa {
                let total_bots = cfg.team1_bots.saturating_add(cfg.team2_bots).min(16);
                let _ = write!(r4, "FFA BOTS:       < {} >", total_bots);
            } else {
                let _ = write!(r4, "TEAM 1 BOTS:    < {} >", cfg.team1_bots);
                let _ = write!(r5, "TEAM 2 BOTS:    < {} >", cfg.team2_bots);
            }
            let mut r6 = StackBuf::<44>::new();
            let mut r7 = StackBuf::<40>::new();
            let mut r8 = StackBuf::<40>::new();
            let mut r9 = StackBuf::<40>::new();
            if is_ffa {
                let _ = write!(r6, "YOUR TEAM:      N/A (FFA)");
                let _ = write!(r7, "TEAM 1 COLOR:   N/A (FFA)");
                let _ = write!(r8, "TEAM 2 COLOR:   N/A (FFA)");
                let _ = write!(r9, "FRIENDLY FIRE:  N/A (FFA)");
            } else if is_ctf {
                let yt = if cfg.player_team == 0 { "RED TEAM" } else { "BLUE TEAM" };
                let _ = write!(r6, "YOUR TEAM:      < {} >", yt);
                let _ = write!(r7, "TEAM 1 COLOR:   RED (CTF)");
                let _ = write!(r8, "TEAM 2 COLOR:   BLUE (CTF)");
                let _ = write!(r9, "FRIENDLY FIRE:  < {} >", if cfg.friendly_fire { "ON" } else { "OFF" });
            } else {
                let yt = if cfg.player_team == 0 { MP_COLOR_NAMES[c1_idx] } else { MP_COLOR_NAMES[c2_idx] };
                let _ = write!(r6, "YOUR TEAM:      < TEAM {} ({}) >", cfg.player_team + 1, yt);
                let _ = write!(r7, "TEAM 1 COLOR:   < {} >", MP_COLOR_NAMES[c1_idx]);
                let _ = write!(r8, "TEAM 2 COLOR:   < {} >", MP_COLOR_NAMES[c2_idx]);
                let _ = write!(r9, "FRIENDLY FIRE:  < {} >", if cfg.friendly_fire { "ON" } else { "OFF" });
            }

            let labels = [
                r0.as_str(),
                r1.as_str(),
                r2.as_str(),
                r3.as_str(),
                r4.as_str(),
                r5.as_str(),
                r6.as_str(),
                r7.as_str(),
                r8.as_str(),
                r9.as_str(),
                "START MATCH",
                "BACK",
            ];
            for (i, txt) in labels.iter().enumerate() {
                if is_ffa && i == 5 {
                    continue;
                }
                let y = row_y(i);
                let disabled = (is_ffa && matches!(i, 6..=9)) || (is_ctf && matches!(i, 7..=8));
                let col = if disabled {
                    COL_HALO_DISABLED
                } else if i == menu.cursor {
                    COL_HALO_SEL_TEXT
                } else if i == 10 {
                    COL_HALO_GOLD
                } else {
                    COL_HALO_TEXT
                };
                draw_text_small(44, y, col, txt);
            }
            // Live-tinted Halo CE slanted MP gametype badge preview in bottom-right panel corner
            let preview_color = if is_ctf {
                if cfg.player_team == 0 { 0 } else { 1 }
            } else if is_ffa || cfg.player_team == 0 {
                cfg.team1_color
            } else {
                cfg.team2_color
            };
            if crate::hud_assets::begin_hud_atlas() {
                crate::hud::draw_mp_gametype_badge(386, 204, cfg.mode, preview_color);
                crate::hud_assets::end_hud_atlas();
            }
            draw_text_small(30, 250, COL_HALO_MUTED, "[LEFT/RIGHT] ADJUST   [X] SELECT   [O] BACK");
        }
        MenuScreen::Scoreboard => {}
        MenuScreen::QuickChat => {
            draw_screen_header("QUICK CHAT");
            draw_halo_panel(106, 48, 374, 232);
            let sy = 62 + (menu.cursor as i16) * 23;
            draw_selection_bar(114, sy - 2, 366, sy + 17);
            for (i, msg) in halo_menu::QUICK_CHAT_MESSAGES.iter().enumerate() {
                let y = 62 + (i as i16) * 23;
                let col = if i == menu.cursor { COL_HALO_SEL_TEXT } else { COL_HALO_TEXT };
                draw_text_large(126, y, col, msg);
            }
            let back_y = 62 + (halo_menu::QUICK_CHAT_MESSAGES.len() as i16) * 23;
            let back_col = if menu.cursor == halo_menu::QUICK_CHAT_MESSAGES.len() { COL_HALO_SEL_TEXT } else { COL_HALO_TEXT };
            draw_text_large(126, back_y, back_col, "BACK");
            draw_text_small(108, 250, COL_HALO_MUTED, "[X] SEND MESSAGE   [O] BACK");
        }
        MenuScreen::FirefightSelect => {
            use halo_menu::FIREFIGHT_ROW_BACK;
            draw_screen_header("FIREFIGHT");

            let maps = MenuState::firefight_maps();
            let sel = menu.selected_firefight_map();
            let sel_installed = menu.is_selected_firefight_installed();
            let is_flood = sel.mission_id == pack_format::campaign::FIREFIGHT_SPARK_MISSION_ID;

            // Left panel: clean vertical map list + BACK (matches Local Practice `MultiplayerSelect`!)
            draw_halo_panel(16, 46, 238, 238);
            let sy = 58 + (menu.cursor.min(FIREFIGHT_ROW_BACK) as i16) * 28;
            draw_selection_bar(22, sy - 4, 232, sy + 20);

            for (mi, entry) in maps.iter().enumerate() {
                let y = 58 + (mi as i16) * 28;
                let inst = menu.is_firefight_map_installed(mi);
                let col = if !inst {
                    COL_HALO_DISABLED
                } else if mi == menu.cursor {
                    COL_HALO_SEL_TEXT
                } else {
                    COL_HALO_TEXT
                };
                draw_text_large(30, y, col, entry.title);
            }
            let back_y = 58 + (FIREFIGHT_ROW_BACK as i16) * 28;
            let back_col = if menu.cursor == FIREFIGHT_ROW_BACK {
                COL_HALO_SEL_TEXT
            } else {
                COL_HALO_TEXT
            };
            draw_text_large(30, back_y, back_col, "BACK");

            if !sel_installed {
                draw_text_small(28, 222, COL_HALO_GOLD, "RUN INSTALLER TO COOK");
            }

            // Right panel: Bungie map preview art, title, faction badge, wrapped short description & status
            draw_halo_panel(246, 46, 466, 238);
            draw_map_thumb(256, 54, 456, 130, sel.preview_thumb_id);

            draw_text_small(256, 136, COL_HALO_HEADER, sel.title);
            let badge_bg = if is_flood { 0xB818_3414u32 } else { 0xB848_2408u32 };
            let badge_border = if is_flood { 0xFF54_E078u32 } else { COL_HALO_BORDER };
            let badge_txt = if is_flood { 0xFF78_FFA0u32 } else { COL_HALO_HEADER };
            let bw = measure_text(sel.faction, false) + 12;
            begin_2d();
            draw_rect(256, 152, 256 + bw, 170, badge_bg);
            draw_rect(256, 152, 256 + bw, 153, badge_border);
            draw_rect(256, 169, 256 + bw, 170, badge_border);
            end_2d();
            draw_text_small(262, 155, badge_txt, sel.faction);

            if !sel_installed {
                let inst_label = "MISSING PACK";
                let iw = measure_text(inst_label, false);
                draw_text_small((456 - iw).max(256 + bw + 8), 155, 0xFF60_88FF, inst_label);
            }

            for (li, line) in sel.desc_lines.iter().enumerate() {
                if !line.is_empty() {
                    draw_text_small(256, 176 + (li as i16) * 14, COL_HALO_TEXT, line);
                }
            }

            draw_text_small(
                256,
                222,
                COL_HALO_MUTED,
                if is_flood { "FLOOD SWAMP SURVIVAL" } else { "COVENANT SURVIVAL" },
            );

            let st = menu.status_str();
            if !st.is_empty() {
                draw_text_small(24, 250, COL_HALO_GOLD, st);
            } else {
                draw_text_small(24, 250, COL_HALO_MUTED, "[X] SELECT MAP   [O] BACK");
            }
        }

        MenuScreen::DifficultySelect => {
            let pm = mission_by_id(menu.pending_mission_id);
            let mut hdr_buf = StackBuf::<48>::new();
            let hdr_str = if menu.pending_firefight {
                if let Some(fe) = MenuState::firefight_map_by_id(menu.pending_mission_id) {
                    if fe.mission_id == pack_format::campaign::FIREFIGHT_SPARK_MISSION_ID {
                        let _ = write!(hdr_buf, "{} ({})", fe.title, fe.faction);
                    } else {
                        let _ = write!(hdr_buf, "FIREFIGHT - {} ({})", fe.title, fe.faction);
                    }
                    hdr_buf.as_str()
                } else {
                    "FIREFIGHT - CHOOSE DIFFICULTY"
                }
            } else {
                "CHOOSE DIFFICULTY"
            };
            draw_screen_header(hdr_str);

            // Left panel: 4 classic Halo difficulties + BACK
            draw_halo_panel(24, 48, 208, 236);
            let sy = 64 + (menu.cursor as i16) * 32;
            draw_selection_bar(30, sy - 4, 202, sy + 20);

            for (i, diff) in Difficulty::ALL.iter().enumerate() {
                let y = 64 + (i as i16) * 32;
                let col = if i == menu.cursor {
                    COL_HALO_SEL_TEXT
                } else {
                    COL_HALO_TEXT
                };
                draw_text_large(44, y, col, diff.name());
            }
            let back_col = if menu.cursor == 4 {
                COL_HALO_SEL_TEXT
            } else {
                COL_HALO_TEXT
            };
            draw_text_large(44, 64 + 4 * 32, back_col, "BACK");

            // Right panel: Iconic Bungie Difficulty Shield Emblem + authentic 3-line description!
            draw_halo_panel(220, 48, 456, 236);
            let shown_diff = if menu.cursor < 4 {
                Difficulty::from_u8(menu.cursor as u8)
            } else {
                menu.selected_difficulty
            };
            draw_text_small(230, 54, COL_HALO_GOLD, pm.title);
            let _ = draw_ui_sprite(
                UiSpriteId::difficulty(shown_diff as u8),
                284,
                68,
                392,
                174,
                0xFFFF_FFFF,
            );
            draw_text_small(230, 178, COL_HALO_HEADER, shown_diff.description_line1());
            draw_text_small(230, 194, COL_HALO_TEXT, shown_diff.description_line2());
            draw_text_small(230, 210, COL_HALO_TEXT, shown_diff.description_line3());

            draw_text_small(
                26,
                250,
                COL_HALO_MUTED,
                if menu.pending_firefight {
                    "[X] START FIREFIGHT   [O] BACK"
                } else {
                    "[X] LAUNCH MISSION   [O] BACK"
                },
            );
        }

        MenuScreen::PauseMenu => {
            let is_ff = pack_format::campaign::MpMatchConfig::is_firefight_mission(menu.active_mission_id);
            let is_mp = pack_format::campaign::MpMatchConfig::is_mp_mission(menu.active_mission_id);
            draw_screen_header(if is_ff {
                "FIREFIGHT PAUSED"
            } else if is_mp {
                "MATCH PAUSED"
            } else {
                "PAUSED"
            });

            let panel_bottom = if is_ff { 188 } else if is_mp { 228 } else { 238 };
            draw_halo_panel(86, 46, 394, panel_bottom);
            let m = mission_by_id(menu.active_mission_id);
            let mut mline = StackBuf::<48>::new();
            if is_ff {
                let _ = write!(
                    mline,
                    "{} ({}) - {}s",
                    m.title,
                    menu.selected_difficulty.name(),
                    mission_ticks / 30
                );
                draw_text_small(98, 54, COL_HALO_GOLD, mline.as_str());
                let ff_sub = menu
                    .active_firefight_map()
                    .map_or("FIREFIGHT SURVIVAL HOLDOUT", |e| e.subtitle);
                draw_text_small(98, 70, COL_HALO_MUTED, ff_sub);
            } else if is_mp {
                let _ = write!(
                    mline,
                    "{} - {} ({}s)",
                    m.title,
                    menu.mp_config.mode.name(),
                    mission_ticks / 30
                );
                draw_text_small(98, 54, COL_HALO_GOLD, mline.as_str());
                let mut sline = StackBuf::<48>::new();
                let _ = write!(
                    sline,
                    "SCORE LIMIT: {}   BOT SKILL: {}",
                    menu.mp_config.score_limit,
                    menu.selected_difficulty.name()
                );
                draw_text_small(98, 70, COL_HALO_MUTED, sline.as_str());
            } else {
                let _ = write!(
                    mline,
                    "{} ({}) - {}s",
                    m.title,
                    menu.selected_difficulty.name(),
                    mission_ticks / 30
                );
                draw_text_small(98, 54, COL_HALO_GOLD, mline.as_str());
                draw_text_small(98, 70, COL_HALO_MUTED, objective);
            }

            let sy = 90 + (menu.cursor as i16) * 21;
            draw_selection_bar(94, sy - 2, 386, sy + 17);

            let dbg_label = if controls.debug_overlay {
                "DEBUG METRICS: < YES >"
            } else {
                "DEBUG METRICS: < NO >"
            };
            if is_ff {
                let ff_items = [
                    "RESUME FIREFIGHT",
                    "CONTROLS & SETTINGS",
                    dbg_label,
                    "END FIREFIGHT",
                ];
                for (i, label) in ff_items.iter().enumerate() {
                    let y = 91 + (i as i16) * 21;
                    let col = if i == menu.cursor { COL_HALO_SEL_TEXT } else { COL_HALO_TEXT };
                    draw_text_large(106, y, col, label);
                }
            } else if is_mp {
                let mp_items = [
                    "RESUME MATCH",
                    "SCOREBOARD",
                    "QUICK CHAT",
                    "CONTROLS & SETTINGS",
                    dbg_label,
                    "QUIT TO MAIN MENU",
                ];
                for (i, label) in mp_items.iter().enumerate() {
                    let y = 91 + (i as i16) * 21;
                    let col = if i == menu.cursor { COL_HALO_SEL_TEXT } else { COL_HALO_TEXT };
                    draw_text_large(106, y, col, label);
                }
            } else {
                let sp_items = [
                    "RESUME GAME",
                    "SAVE CHECKPOINT",
                    if menu.has_checkpoint {
                        "REVERT TO LAST CHECKPOINT"
                    } else {
                        "REVERT TO CHECKPOINT (NONE)"
                    },
                    "CONTROLS & SETTINGS",
                    "CHANGE MISSION",
                    "QUIT TO MAIN MENU",
                    dbg_label,
                ];
                for (i, label) in sp_items.iter().enumerate() {
                    let y = 91 + (i as i16) * 21;
                    let col = if i == menu.cursor { COL_HALO_SEL_TEXT } else { COL_HALO_TEXT };
                    draw_text_large(106, y, col, label);
                }
            }

            let st = menu.status_str();
            if !st.is_empty() {
                draw_text_small(90, 250, COL_HALO_GOLD, st);
            } else {
                draw_text_small(90, 250, COL_HALO_MUTED, "[START / O] RESUME   [X] SELECT");
            }
        }

        MenuScreen::ControlsMenu => {
            draw_screen_header("SETTINGS");
            let mut vbuf = [0u8; 20];
            let ver = halo_net::lobby::GAME_VERSION.format_str(&mut vbuf);
            draw_text_small(452 - measure_text(ver, false), 19, COL_HALO_GOLD, ver);
            draw_halo_panel(42, 60, 438, 178);
            let sy = 76 + (menu.cursor as i16) * 24;
            draw_selection_bar(50, sy - 2, 430, sy + 18);

            let mut wifi_buf = StackBuf::<40>::new();
            if menu.server.endpoint.ap_index == 0 {
                let _ = write!(wifi_buf, "WI-FI PROFILE: < AUTO >");
            } else {
                let _ = write!(wifi_buf, "WI-FI PROFILE: < PROFILE {} >", menu.server.endpoint.ap_index);
            }
            let dbg_label = if controls.debug_overlay {
                "DEBUG METRICS & LOG: < YES >"
            } else {
                "DEBUG METRICS & LOG: < NO >"
            };
            let rows = ["CONTROLS", wifi_buf.as_str(), dbg_label, "SAVE & BACK"];
            for (r, label) in rows.iter().enumerate() {
                let y = 78 + (r as i16) * 24;
                let col = if r == menu.cursor {
                    COL_HALO_SEL_TEXT
                } else {
                    COL_HALO_TEXT
                };
                draw_text_large(66, y, col, label);
            }
            let st = menu.status_str();
            if !st.is_empty() {
                draw_text_small(24, 250, COL_HALO_GOLD, st);
            } else {
                draw_text_small(24, 250, COL_HALO_MUTED, "[X] SELECT / TOGGLE   [L/R] CHANGE   [O] SAVE & BACK");
            }
        }

        MenuScreen::ControlsSubmenu => {
            draw_screen_header("CONTROLS");
            draw_halo_panel(18, 44, 462, 240);

            // Scrollable window of 10 rows using crisp Bungie `small_ui`
            let vis = 10usize;
            let start = if menu.cursor >= vis {
                (menu.cursor + 1).saturating_sub(vis)
            } else {
                0
            };
            let end = (start + vis).min(CONTROLS_ROW_COUNT);
            let sy = 52 + ((menu.cursor - start) as i16) * 18;
            draw_selection_bar(24, sy - 1, 456, sy + 15);

            for r in start..end {
                let y = 52 + ((r - start) as i16) * 18;
                let col = if r == menu.cursor {
                    COL_HALO_SEL_TEXT
                } else {
                    COL_HALO_TEXT
                };
                let mut line = StackBuf::<56>::new();
                match r {
                    0 => {
                        let _ = write!(line, "PRESET: < {} >", match controls.preset { halo_sim::controls::ControlPreset::StickAims => "STICK AIMS", halo_sim::controls::ControlPreset::StickMoves => "STICK MOVES (FACE LOOK)", halo_sim::controls::ControlPreset::Southpaw => "SOUTHPAW" });
                    }
                    1 => {
                        let _ = write!(line, "AIM ASSIST: < {} >", match controls.aim_assist { halo_sim::controls::AimAssistMode::Off => "OFF", halo_sim::controls::AimAssistMode::Original => "ORIGINAL", halo_sim::controls::AimAssistMode::Psp => "PSP" });
                    }
                    2 => {
                        let _ = write!(line, "LOOK SENSITIVITY: < {} / 10 >", controls.sensitivity);
                    }
                    3 => {
                        let _ = write!(
                            line,
                            "INVERT LOOK Y: < {} >",
                            if controls.invert_y { "ON" } else { "OFF" }
                        );
                    }
                    4 => {
                        let _ = write!(
                            line,
                            "CROUCH MODE: < {} >",
                            if controls.table.crouch_toggle {
                                "TOGGLE"
                            } else {
                                "HOLD"
                            }
                        );
                    }
                    5..=14 => {
                        let act = REMAPPABLE_ACTIONS[r - 5];
                        let bmask = controls.table.bindings[act as usize].primary;
                        let trig_pfx = controls.table.action_trigger_prefix(act);
                        let label = if controls.table.stick_moves {
                            match act {
                                halo_sim::controls::Action::MoveForward => "LOOK UP",
                                halo_sim::controls::Action::MoveBack => "LOOK DOWN",
                                halo_sim::controls::Action::MoveLeft => "TURN LEFT",
                                halo_sim::controls::Action::MoveRight => "TURN RIGHT",
                                _ => action_name(act),
                            }
                        } else {
                            action_name(act)
                        };
                        if menu.awaiting_remap == Some(act) {
                            let _ = write!(line, "{}: [ PRESS ANY BUTTON ]", label);
                        } else {
                            let _ = write!(line, "{}: [ {}{} ]", label, trig_pfx, button_name(bmask));
                        }
                    }
                    15 => {
                        let _ = write!(line, "RESET TO PRESET");
                    }
                    _ => {
                        let _ = write!(line, "SAVE & BACK");
                    }
                }
                draw_text_small(34, y, col, line.as_str());
            }

            let st = menu.status_str();
            if !st.is_empty() {
                draw_text_small(24, 250, COL_HALO_GOLD, st);
            } else {
                draw_text_small(
                    24,
                    250,
                    COL_HALO_MUTED,
                    "[L/R] CHANGE   [X] REMAP   [O] SAVE & BACK",
                );
            }
        }

        MenuScreen::None => {}
    }
}

/// Draw a scalable geometric Spartan emblem centered at `(cx, cy)` with half-size `h`.
/// Shared between the `SPARTAN ID` profile card (`h=16`), lobby rows (`h=5`), and scoreboard rows (`h=3..5`).
pub(crate) unsafe fn draw_profile_emblem(cx: i16, cy: i16, h: i16, emblem_id: u8, armor_abgr: u32) {
    let s = (h / 3).max(1);
    let inner = (h * 5 / 8).max(1);
    // Subtle dark backing badge for crisp legibility on lobby rows
    if h <= 6 {
        draw_rect(cx - h - 1, cy - h - 1, cx + h + 1, cy + h + 1, armor_abgr);
        draw_rect(cx - h, cy - h, cx + h, cy + h, 0xD820_1006);
    }
    match emblem_id % 8 {
        0 => { // RING
            draw_rect(cx - h, cy - h, cx + h, cy + h, 0xFFFF_FFFF);
            draw_rect(cx - inner, cy - inner, cx + inner, cy + inner, 0xD820_1006);
        }
        1 => { // VISOR
            draw_rect(cx - h, cy - inner, cx + h, cy + inner, 0xFF40_C8FF);
            draw_rect(cx - inner, cy - s, cx + inner, cy + 1, 0xFFFF_FFFF);
        }
        2 => { // SHIELD
            draw_rect(cx - inner, cy - h, cx + inner, cy + s, 0xFFFF_FFFF);
            draw_rect(cx - s, cy + s, cx + s, cy + h, 0xFFFF_FFFF);
            draw_rect(cx - s, cy - inner, cx + s, cy + 1, armor_abgr);
        }
        3 => { // STAR
            draw_rect(cx - s, cy - h, cx + s, cy + h, 0xFF40_EEFF);
            draw_rect(cx - h, cy - s, cx + h, cy + s, 0xFF40_EEFF);
            draw_rect(cx - inner / 2, cy - inner / 2, cx + inner / 2, cy + inner / 2, 0xFFFF_FFFF);
        }
        4 => { // CROSS
            draw_rect(cx - s, cy - h, cx + s, cy + h, 0xFFFF_FFFF);
            draw_rect(cx - h, cy - s, cx + h, cy + s, 0xFFFF_FFFF);
        }
        5 => { // CHEVRON
            draw_rect(cx - h, cy - inner, cx + h, cy - inner + s, 0xFFFF_FFFF);
            draw_rect(cx - inner, cy - inner + s, cx + inner, cy + s, 0xFFFF_FFFF);
            draw_rect(cx - s, cy + s, cx + s, cy + h, 0xFFFF_FFFF);
        }
        6 => { // SKULL
            draw_rect(cx - inner, cy - h, cx + inner, cy + s, 0xFFFF_FFFF);
            draw_rect(cx - s, cy + s, cx + s, cy + inner, 0xFFFF_FFFF);
            draw_rect(cx - s - 1, cy - s, cx - 1, cy, 0xD820_1006);
            draw_rect(cx + 1, cy - s, cx + s + 1, cy, 0xD820_1006);
        }
        _ => { // TARGET
            draw_rect(cx - h, cy - h, cx + h, cy + h, 0xFFFF_FFFF);
            draw_rect(cx - inner, cy - inner, cx + inner, cy + inner, 0xD820_1006);
            draw_rect(cx - s, cy - s, cx + s, cy + s, 0xFF40_EEFF);
        }
    }
}
