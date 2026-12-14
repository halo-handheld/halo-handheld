//! Exercise the in-game menu path, including the layout used by the PSP adapter.
use halo_menu::lobby::view::{draw_frontend, Draw};
use halo_menu::{MenuAction, MenuScreen, MenuState};
use halo_sim::controls::{btn::*, ControlsConfig};
use pack_format::campaign::{BATTLE_CREEK_MISSION_ID as CREEK, BLOOD_GULCH_MISSION_ID as GULCH};
use pack_format::ui_pack::{parse_ui_header, ui_font_glyphs, UI_FONT_FIRST_CHAR};

const BOTH: u16 = (1 << CREEK) | (1 << GULCH);

fn tap(menu: &mut MenuState, button: u32) {
    let mut cfg = ControlsConfig::default_config();
    for b in [button, 0] {
        assert_eq!(menu.update(b, &mut cfg, false), MenuAction::Stay);
    }
}

fn home(mask: u16) -> MenuState {
    let mut m = MenuState::new(MenuScreen::MainMenu, mask, false);
    for b in [DOWN, DOWN, CROSS] { tap(&mut m, b); }
    assert_eq!(m.screen, MenuScreen::MultiplayerHome);
    assert!(m.is_frontend());
    m
}

fn host(mask: u16) -> MenuState {
    let mut m = home(mask);
    tap(&mut m, DOWN);
    tap(&mut m, CROSS);
    assert_eq!(m.screen, MenuScreen::AdHocLobby);
    assert!(m.is_frontend());
    m
}

fn has(m: &MenuState, expected: &str) -> bool {
    let mut found = false;
    draw_frontend(m, |item| match item {
        Draw::Header(s) | Draw::Text(_, _, _, s) => found |= s == expected,
        _ => {}
    });
    found
}

#[test]
fn multiplayer_ui_empty_seat_never_starts_or_opens_offline_setup() {
    let mut m = host(BOTH);
    for label in ["OPEN", "BATTLE CREEK", "1V1  /  NO BOTS", "SECOND HUMAN PLAYER REQUIRED"] {
        assert!(has(&m, label), "missing {label}");
    }
    for b in [CROSS, START, R, DOWN, CROSS, DOWN, DOWN, CROSS, START] { tap(&mut m, b); }
    assert!(has(&m, "OPEN") && has(&m, "2 HUMANS + 2 BOTS"));
    assert!(has(&m, "SECOND HUMAN PLAYER REQUIRED"));
    assert_eq!(m.screen, MenuScreen::AdHocLobby);
}

#[test]
fn multiplayer_ui_leave_confirmation_preserves_offline_profile() {
    let mut m = host(BOTH);
    let offline = (m.selected_difficulty, m.mp_config, m.pending_mission_id);
    for b in [DOWN, CROSS, CIRCLE, CROSS] { tap(&mut m, b); }
    assert!(has(&m, "2 HUMANS + 2 BOTS"));
    for b in [CIRCLE, DOWN] { tap(&mut m, b); }
    let mut cfg = ControlsConfig::default_config();
    for _ in 0..15 { assert_eq!(m.update(CROSS, &mut cfg, false), MenuAction::Stay); }
    assert_eq!(m.screen, MenuScreen::MultiplayerHome);
    assert_eq!(m.cursor, 1);
    tap(&mut m, 0);
    tap(&mut m, CROSS);
    assert!(has(&m, "1V1  /  NO BOTS"));
    assert_eq!((m.selected_difficulty, m.mp_config, m.pending_mission_id), offline);
}

#[test]
fn multiplayer_ui_join_and_missing_map_do_not_fake_a_session() {
    let mut m = home(0);
    for b in [DOWN, CROSS] { tap(&mut m, b); }
    assert!(has(&m, "INSTALL A MULTIPLAYER MAP FIRST"));
    for b in [DOWN, CROSS] { tap(&mut m, b); }
    assert!(has(&m, "JOIN UNAVAILABLE - NETWORKING PENDING"));
    assert_eq!(m.screen, MenuScreen::MultiplayerHome);
    tap(&mut m, CIRCLE);
    assert_eq!((m.screen, m.cursor), (MenuScreen::MainMenu, 2));

    let mut only = host(1 << GULCH);
    assert!(has(&only, "BLOOD GULCH"));
    for b in [DOWN, DOWN, CROSS, RIGHT] { tap(&mut only, b); }
    assert!(has(&only, "OTHER MAP NOT INSTALLED"));
    assert!(has(&only, "BLOOD GULCH"));
}

#[test]
fn multiplayer_ui_local_practice_still_launches_the_chosen_map() {
    let mut m = home(BOTH);
    tap(&mut m, CROSS);
    assert_eq!(m.screen, MenuScreen::MultiplayerSelect);
    tap(&mut m, CIRCLE);
    assert_eq!((m.screen, m.cursor), (MenuScreen::MultiplayerHome, 0));
    for b in [CROSS, DOWN, CROSS] { tap(&mut m, b); }
    assert_eq!(m.screen, MenuScreen::MultiplayerSetup);
    let difficulty = m.selected_difficulty;
    assert_eq!(m.update(CROSS, &mut ControlsConfig::default_config(), false),
               MenuAction::StartMission(CREEK, difficulty));
}

fn check_layout(m: &MenuState, pack: Option<&[u8]>) {
    let mut lines = Vec::new();
    let mut panels = Vec::new();
    let mut highlights = 0;
    draw_frontend(m, |item| {
        let (x, y, large, label) = match item {
            Draw::Header(label) => (0, 16, true, label),
            Draw::Text(x, y, _, label) => (x, y, false, label),
            Draw::Panel(x, y, r, b) | Draw::Focus(x, y, r, b) => {
                assert!(0 <= x && x < r && r <= 480 && 0 <= y && y < b && b <= 272);
                if matches!(item, Draw::Focus(..)) {
                    highlights += 1;
                    assert!(panels.iter().any(|&(l,t,w,h)| x >= l && y >= t && r <= w && b <= h));
                } else {
                    panels.push((x,y,r,b));
                }
                return;
            }
        };
        assert!(label.is_ascii() && label.len() <= 60);
        let (width, top, bottom) = if let Some(bytes) = pack {
            let desc = &parse_ui_header(bytes).unwrap().fonts[if large { 0 } else { 1 }];
            let glyphs = ui_font_glyphs(bytes, desc).unwrap();
            let (mut w, mut lo, mut hi) = (0i16, 272i16, 0i16);
            for b in label.bytes() {
                let g = glyphs[(b - UI_FONT_FIRST_CHAR) as usize];
                if g.h > 0 && g.w > 0 {
                    let gy = y + desc.ascent - g.oy as i16;
                    lo = lo.min(gy);
                    hi = hi.max(gy + g.h as i16 + 1);
                }
                w += g.advance as i16;
            }
            (w, lo, hi)
        } else {
            (8 * label.len() as i16, y, y + 8)
        };
        let x = if large { ((480 - width) / 2).max(28) } else { x };
        let right = x + width;
        assert!(x >= 0 && right <= 480 && top >= 0 && bottom <= 272, "off-screen {label}");
        if !large && y < 240 {
            assert!(panels.iter().any(|&(l,t,r,b)| x >= l && y >= t && right <= r && y < b),
                    "outside panel: {label} at {x}..{right}");
        }
        for &(a, t, b, h, ref other) in &lines {
            assert!(right <= a || x >= b || bottom <= t || top >= h, "{label} overlaps {other}");
        }
        lines.push((x, top, right, bottom, label.to_owned()));
    });
    assert_eq!(highlights, 1);
}

#[test]
fn multiplayer_ui_layout_480x272_with_fallback_and_optional_retail_fonts() {
    let pack = std::env::var_os("HALO_TEST_PACKS")
        .map(|dir| std::fs::read(std::path::Path::new(&dir).join("ui/ui.hpak")).unwrap());
    let check = |m: &MenuState| {
        check_layout(m, None);
        if pack.is_some() { check_layout(m, pack.as_deref()); }
    };
    let mut m = home(BOTH);
    for _ in 0..4 { check(&m); tap(&mut m, DOWN); }
    tap(&mut m, DOWN);
    tap(&mut m, CROSS);
    for _ in 0..5 { check(&m); tap(&mut m, DOWN); }
    for b in [DOWN, DOWN, CROSS] { tap(&mut m, b); }
    assert!(has(&m, "MATCH RULES"));
    for _ in 0..6 { check(&m); tap(&mut m, DOWN); }
    for b in [DOWN, DOWN, DOWN, RIGHT] { tap(&mut m, b); }
    assert_eq!(m.row_count(), 8);
    for _ in 0..8 { check(&m); tap(&mut m, DOWN); }
    for b in [UP, UP, RIGHT] { tap(&mut m, b); }
    assert!(has(&m, "2V2  /  1 BOT PER SIDE"));
    for _ in 0..7 { check(&m); tap(&mut m, DOWN); }
    for b in [CIRCLE, CIRCLE] { tap(&mut m, b); }
    assert!(has(&m, "LEAVE LOBBY?"));
    check(&m);
    tap(&mut m, DOWN);
    check(&m);
}
