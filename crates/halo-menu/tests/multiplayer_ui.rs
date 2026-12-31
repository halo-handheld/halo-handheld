//! Exercise the in-game menu path, including the layout used by the PSP adapter.
use halo_menu::lobby::view::{draw_frontend, Draw};
use halo_menu::{MenuAction, MenuScreen, MenuState, TextField};
use halo_sim::controls::{btn::*, ControlsConfig};
use pack_format::campaign::{BATTLE_CREEK_MISSION_ID as CREEK, BLOOD_GULCH_MISSION_ID as GULCH};
#[path = "mp06/layout.rs"]
mod layout;
use layout::check_layout;

const BOTH: u32 = (1 << CREEK) | (1 << GULCH);

fn tap(menu: &mut MenuState, button: u32) {
    let mut cfg = ControlsConfig::default_config();
    for b in [button, 0] {
        assert_eq!(menu.update(b, &mut cfg, false), MenuAction::Stay);
    }
}

fn home(mask: u32) -> MenuState {
    let mut m = MenuState::new(MenuScreen::MainMenu, mask, false);
    while m.cursor != 2 { tap(&mut m, DOWN); }
    tap(&mut m, CROSS);
    assert_eq!(m.screen, MenuScreen::MultiplayerHome);
    assert!(m.is_frontend());
    m
}

fn host(mask: u32) -> MenuState {
    let mut m = home(mask);
    tap(&mut m, DOWN);
    tap(&mut m, DOWN);
    tap(&mut m, CROSS);
    assert_eq!(m.screen, MenuScreen::AdHocLobby);
    assert!(m.is_frontend());
    m
}

fn has(m: &MenuState, expected: &str) -> bool {
    let mut found = false;
    draw_frontend(m, |item| match item {
        Draw::Header(s) | Draw::Text(_, _, _, s) | Draw::Column(_, _, _, _, s) => found |= s == expected,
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
    assert_eq!(m.cursor, 2);
    tap(&mut m, 0);
    tap(&mut m, CROSS);
    assert!(has(&m, "1V1  /  NO BOTS"));
    assert_eq!((m.selected_difficulty, m.mp_config, m.pending_mission_id), offline);
}

#[test]
fn multiplayer_ui_join_and_missing_map_do_not_fake_a_session() {
    let mut m = home(0);
    for b in [DOWN, DOWN, CROSS] { tap(&mut m, b); }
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

#[test]
fn multiplayer_ui_layout_480x272_with_fallback_and_optional_retail_fonts() {
    let pack = std::env::var_os("HALO_TEST_PACKS")
        .map(|dir| std::fs::read(std::path::Path::new(&dir).join("ui/ui.hpak")).unwrap());
    let check = |m: &MenuState| {
        check_layout(m, None);
        if pack.is_some() { check_layout(m, pack.as_deref()); }
    };
    let mut m = home(BOTH);
    for _ in 0..m.row_count() { check(&m); tap(&mut m, DOWN); }
    tap(&mut m, DOWN);
    tap(&mut m, DOWN);
    tap(&mut m, CROSS);
    for _ in 0..5 { check(&m); tap(&mut m, DOWN); }
    for b in [DOWN, DOWN, CROSS] { tap(&mut m, b); }
    assert!(has(&m, "MATCH RULES"));
    for _ in 0..7 { check(&m); tap(&mut m, DOWN); }
    // Cycle Row::Variant (index 2) through SHOTTY SNIPERS -> ROCKETS -> PISTOLS ONLY -> SWAT -> CLASSIC and check layout!
    for b in [DOWN, DOWN] { tap(&mut m, b); }
    for _ in 0..5 {
        tap(&mut m, RIGHT);
        check(&m);
    }
    // Move from Variant (2) to Bots (4) and toggle Bots ON -> 9 rows in FFA
    for b in [DOWN, DOWN, RIGHT] { tap(&mut m, b); }
    assert_eq!(m.row_count(), 9);
    for _ in 0..9 { check(&m); tap(&mut m, DOWN); }
    // Move from Bots (4) up 3 rows to Mode (1) and switch to Team Slayer -> 8 rows (Count hidden)
    for b in [UP, UP, UP, RIGHT] { tap(&mut m, b); }
    assert!(has(&m, "2V2  /  1 BOT PER SIDE"));
    for _ in 0..8 { check(&m); tap(&mut m, DOWN); }
    for b in [CIRCLE, CIRCLE] { tap(&mut m, b); }
    assert!(has(&m, "LEAVE LOBBY?"));
    check(&m);
    tap(&mut m, DOWN);
    check(&m);
}

#[test]
fn multiplayer_ui_player_profile_all_three_maps_and_lobby_names_layout() {
    use pack_format::campaign::{CHILL_OUT_MISSION_ID as CHILL, HANG_EM_HIGH_MISSION_ID as HANG, PlayerProfile};
    let pack = std::env::var_os("HALO_TEST_PACKS")
        .map(|dir| std::fs::read(std::path::Path::new(&dir).join("ui/ui.hpak")).unwrap());
    let check = |m: &MenuState| {
        check_layout(m, None);
        if pack.is_some() { check_layout(m, pack.as_deref()); }
    };

    let all_maps = BOTH | (1 << HANG) | (1 << CHILL);
    let mut m = home(all_maps);
    // Navigate to PLAYER OPTIONS (index 4) and enter it
    for _ in 0..4 { tap(&mut m, DOWN); }
    tap(&mut m, CROSS);
    assert_eq!(m.screen, MenuScreen::PlayerProfile);

    // Cycle preset name via Triangle -> MASTER CHIEF (12 chars max!)
    tap(&mut m, TRIANGLE);
    assert_eq!(m.profile.as_str(), "MASTER CHIEF");
    assert!(m.profile_dirty);

    // Enter Customize Armor and change the primary color.
    tap(&mut m, UP);
    tap(&mut m, CROSS);
    assert_eq!(m.profile_page, halo_menu::ProfilePage::Armor);
    tap(&mut m, RIGHT);
    tap(&mut m, RIGHT);
    assert_eq!(m.profile.ffa_color, 2);

    // Edit Helmet (row 1): Mark V -> Mark VI -> Recon
    tap(&mut m, DOWN);
    tap(&mut m, RIGHT);
    tap(&mut m, RIGHT);
    assert_eq!(m.profile.helmet, 2);
    assert_eq!(m.mp_config.player_helmet, 2);
    // Restore a saved attachment, then change it independently of both colors.
    let saved = pack_format::campaign::Armor { chest: 9, ..pack_format::campaign::Armor::STOCK };
    m.set_profile(m.profile.with_armor(saved));
    assert_eq!(m.profile.armor.visible_chest(), 9);
    assert_eq!(m.row_count(), 10);
    for button in [DOWN, DOWN, DOWN, LEFT, DOWN, RIGHT, DOWN, LEFT, DOWN, RIGHT, DOWN, LEFT] {
        tap(&mut m, button);
    }
    let armor = pack_format::campaign::Armor { left: 8, right: 1, chest: 8, secondary: 1, detail: 8 };
    assert_eq!(m.profile.armor, armor);
    assert_eq!(m.mp_config.player_armor, armor);
    tap(&mut m, CIRCLE);
    assert_eq!(m.cursor, 3);

    // The keyboard owns all buttons until it returns a value or cancels.
    m.profile_dirty = false;
    tap(&mut m, DOWN);
    tap(&mut m, CROSS);
    assert_eq!(m.text_request(), Some(TextField::PlayerName));
    assert_eq!(TextField::PlayerName.value(&m, &mut [0; 15]), "MASTER CHIEF");
    for b in [TRIANGLE, DOWN, CROSS, CIRCLE] { tap(&mut m, b); }
    assert_eq!((m.screen, m.cursor), (MenuScreen::PlayerProfile, 0));
    m.finish_text(None);
    assert_eq!(m.text_request(), None);
    tap(&mut m, CROSS);
    m.keyboard_failed();
    assert_eq!(m.text_request(), None);
    assert_eq!(m.status_str(), "KEYBOARD UNAVAILABLE");
    assert!(!m.profile_dirty);
    for bad in ["", "   ", "NOT@VALID", "😀", "ABCDEFGHIJKLMN", "스파르탄전"] {
        tap(&mut m, CROSS);
        m.finish_text(Some(bad));
        assert!(!m.status_str().is_empty());
        assert_eq!(m.profile.as_str(), "MASTER CHIEF");
        assert!(!m.profile_dirty);
    }
    tap(&mut m, CROSS);
    m.finish_text(Some("player_1-abcd"));
    assert_eq!(m.text_request(), None);
    assert_eq!(m.profile.as_str(), "PLAYER_1-ABCD");
    assert_eq!(m.profile.armor, armor);
    assert_eq!(m.profile.ffa_color, 2);
    assert_eq!(m.profile.helmet, 2);
    assert!(m.profile_dirty);

    // Set max-length 12-char host name and enter Ad Hoc Lobby
    m.set_profile(PlayerProfile::from_str_with_color("MASTER CHIEF", 5));
    tap(&mut m, CIRCLE);
    assert_eq!((m.screen, m.cursor), (MenuScreen::MultiplayerHome, 4));
    check(&m);

    // Open Host Ad Hoc Lobby (index 2)
    tap(&mut m, UP);
    tap(&mut m, UP);
    tap(&mut m, CROSS);
    assert_eq!(m.screen, MenuScreen::AdHocLobby);
    // Simulate a Guest joining with a 12-char name too!
    {
        let room = m.lobby_mut().unwrap();
        room.set_guest_present(true);
        room.set_profile(halo_menu::lobby::Seat::Guest, PlayerProfile::from_str_with_color("NOBLE SIX 12", 3));
    }
    check(&m);
    assert!(has(&m, "MASTER CHIEF (HOST)"), "host must show Name (HOST)");
    assert!(has(&m, "NOBLE SIX 12"), "guest must show Name without parentheses");
    assert!(!has(&m, "NOBLE SIX 12 (GUEST)"), "guest must not have parentheses");

    // Cycle across all 4 maps: Battle Creek -> Blood Gulch -> Hang 'Em High -> Chill Out -> Battle Creek
    for b in [DOWN, DOWN, CROSS] { tap(&mut m, b); }
    assert!(has(&m, "BATTLE CREEK"));
    tap(&mut m, RIGHT);
    assert!(has(&m, "BLOOD GULCH"));
    check(&m);
    tap(&mut m, RIGHT);
    assert!(has(&m, "HANG 'EM HIGH"));
    check(&m);
    tap(&mut m, RIGHT);
    assert!(has(&m, "CHILL OUT"));
    check(&m);
    tap(&mut m, RIGHT);
    assert!(has(&m, "BATTLE CREEK"));
}

#[test]
fn dedicated_server_edit_address_wifi_and_return() {
    let mut menu=home(BOTH);
    let ui=std::env::var_os("HALO_TEST_PACKS").and_then(|p|
        std::fs::read(std::path::PathBuf::from(p).join("ui/ui.hpak")).ok());
    for key in [DOWN, CROSS] { tap(&mut menu, key); }
    assert_eq!(menu.screen,MenuScreen::DedicatedServer);
    if menu.server.browser.enabled {
        assert!(menu.server.browser.open && has(&menu, "SERVER BROWSER"));
        tap(&mut menu, SELECT);
    }
    assert!(menu.is_frontend());
    assert!(has(&menu, "SLAYER   /   TEAM SLAYER   /   2-6 PLAYERS"));
    check_layout(&menu,ui.as_deref());
    menu.server.endpoint.ip=[0;4];
    tap(&mut menu,CROSS);
    assert!(has(&menu,"CHECK SERVER ADDRESS"));
    tap(&mut menu,DOWN);
    assert!(has(&menu, "0.0.0.0"));
    for bad in [None, Some("1.2.3"), Some("1.2.3.4."), Some("1.2.3.256"), Some("0.1.2.3"),
                Some("+1.2.3.4"), Some("224.2.3.4")] {
        tap(&mut menu,CROSS);
        assert_eq!(menu.text_request(),Some(TextField::ServerIp));
        menu.finish_text(bad);
        assert_eq!(menu.server.endpoint.ip,[0;4]);
    }
    tap(&mut menu,CROSS);
    menu.finish_text(Some("192.168.100.254"));
    assert_eq!(menu.server.endpoint.ip,[192,168,100,254]);
    assert!(has(&menu, "192.168.100.254"));
    check_layout(&menu,ui.as_deref());
    tap(&mut menu,DOWN);
    let original = menu.server.endpoint.port;
    for bad in [None, Some(""), Some("+2"), Some("0"), Some("65536"), Some("000001")] {
        tap(&mut menu,CROSS);
        assert_eq!(menu.text_request(),Some(TextField::ServerPort));
        menu.finish_text(bad);
        assert_eq!(menu.server.endpoint.port,original);
    }
    tap(&mut menu,CROSS);
    menu.finish_text(Some("65535"));
    assert_eq!(menu.server.endpoint.port,65535);
    assert!(has(&menu, "65535"));
    check_layout(&menu,ui.as_deref());
    tap(&mut menu,CIRCLE);
    assert_eq!((menu.screen,menu.cursor),(MenuScreen::MultiplayerHome,1));
    check_layout(&menu,ui.as_deref());
    // Wi-Fi profile is configured in Settings (row 1).
    menu.screen = MenuScreen::ControlsMenu;
    menu.cursor = 1;
    tap(&mut menu, LEFT);
    assert_eq!(menu.server.endpoint.ap_index, 10);
    tap(&mut menu, RIGHT);
    assert_eq!(menu.server.endpoint.ap_index, 0);
}

#[test]
fn directory_toggle_filters_and_maximum_label_layout() {
    use halo_net::directory::{self as wire, Info, Message::Pong, MAX_PACKET};
    use halo_net::lobby::{Map, GAME_VERSION, SIMULATION_REVISION};
    let mut menu = home(BOTH);
    assert_eq!(menu.server.browser.enabled, wire::ENABLED);
    menu.server.browser.enabled = false;
    for key in [DOWN, CROSS] { tap(&mut menu, key); }
    tap(&mut menu, TRIANGLE);
    assert!(!menu.server.browser.open && !menu.server.browser.refresh);
    assert!(!has(&menu, "[TRIANGLE] BROWSE"));
    assert!(has(&menu, "SAVE AND FIND MATCH"));
    menu.server.browser.enabled = true;
    tap(&mut menu, CIRCLE);
    assert_eq!((menu.screen, menu.cursor), (MenuScreen::MultiplayerHome, 1));
    tap(&mut menu, CROSS);
    assert!(menu.server.browser.open && has(&menu, "SERVER BROWSER"));
    let b = &mut menu.server.browser;
    let mut id = 0;
    b.scan.tick(30, |_, data| id = wire::decode(data).unwrap().0);
    let mut buf = [0; MAX_PACKET];
    for i in 0..7 {
        let info = Info {
            name: *b"WWWWWWWWWWWWWWWWWWWW", region: 3, map: Map::BattleCreek,
            players: 5, capacity: 6, mode: pack_format::campaign::MpMode::TeamSlayer, variant: pack_format::campaign::MpVariant::Classic, playing: true, open: true,
            minimum: GAME_VERSION, simulation: SIMULATION_REVISION, locked: false,
        };
        let addr = format!("192.168.100.200:{}",65535-i).parse().unwrap();
        assert!(b.scan.receive(1031, addr, wire::encode(&mut buf, id, Pong(info))));
    }
    b.sync();
    let ui = std::env::var_os("HALO_TEST_PACKS")
        .map(|p| std::fs::read(std::path::PathBuf::from(p).join("ui/ui.hpak")).unwrap());
    for key in [UP, R, TRIANGLE, TRIANGLE] {
        tap(&mut menu, key);
        check_layout(&menu, None);
        if let Some(bytes) = &ui { check_layout(&menu, Some(bytes)); }
        assert!(!has(&menu, "192.168.100.200"));
        assert!(!has(&menu, "65529"));
    }
    tap(&mut menu, SELECT);
    assert!(!menu.server.browser.open);
    assert!(has(&menu, "SAVE AND FIND MATCH"));
}

#[test]
fn lobby_chat_room_and_composer_layout_and_browser_required_version() {
    use halo_net::directory::{self as wire, Info, Message::Pong, MAX_PACKET};
    use halo_net::lobby::{ChatText, GameVersion, LobbyChat, Map, GAME_VERSION, SIMULATION_REVISION};
    use pack_format::campaign::PlayerProfile;

    let ui = std::env::var_os("HALO_TEST_PACKS")
        .map(|p| std::fs::read(std::path::PathBuf::from(p).join("ui/ui.hpak")).unwrap());

    // 1. Verify Server Browser displays "<VERSION> REQUIRED" when server requires a newer version.
    let mut browser_menu = home(BOTH);
    browser_menu.server.browser.enabled = true;
    tap(&mut browser_menu, DOWN);
    tap(&mut browser_menu, CROSS);
    let b = &mut browser_menu.server.browser;
    let master_addr = "192.168.100.1:27450".parse().unwrap();
    b.scan.master = Some(master_addr);
    let mut id = 0;
    let mut vid = 0;
    b.scan.tick(30, |_, data| {
        if let Some((k, msg)) = wire::decode(data) {
            match msg {
                wire::Message::VersionQuery => vid = k,
                _ => id = k,
            }
        }
    });
    let mut buf = [0; MAX_PACKET];
    let newer = GameVersion {
        patch: GAME_VERSION.patch.saturating_add(1),
        ..GAME_VERSION
    };
    let info = Info {
        name: *b"US-EAST SLAYER      ",
        region: 1,
        map: Map::BattleCreek,
        players: 2,
        capacity: 6,
        mode: pack_format::campaign::MpMode::SlayerFfa,
        variant: pack_format::campaign::MpVariant::Classic,
        playing: false,
        open: true,
        minimum: newer,
        simulation: SIMULATION_REVISION + 1,
        locked: false,
    };
    let addr = "192.168.100.201:27400".parse().unwrap();
    assert!(b.scan.receive(90, addr, wire::encode(&mut buf, id, Pong(info))));
    b.sync();
    let mut vbuf = [0u8; 20];
    let expected = format!("{} REQUIRED", newer.format_str(&mut vbuf));
    assert!(has(&browser_menu, &expected), "missing {expected}");
    check_layout(&browser_menu, None);
    if let Some(bytes) = &ui { check_layout(&browser_menu, Some(bytes)); }

    // 1b. Verify HDIR VersionReply optional update notice renders cleanly in Server Browser AND Lobby!
    let opt_newer = GameVersion {
        minor: GAME_VERSION.minor.saturating_add(1),
        patch: 0,
        ..GAME_VERSION
    };
    let notice = halo_net::directory::ReleaseNotice {
        latest: opt_newer,
        minimum: GAME_VERSION,
    };
    assert!(browser_menu.server.browser.scan.receive(
        95,
        master_addr,
        wire::encode(&mut buf, vid, wire::Message::VersionReply(notice)),
    ));
    let expected_opt = format!("NEW VERSION {} OUT!", opt_newer.format_str(&mut vbuf));
    assert!(has(&browser_menu, &expected_opt), "missing {expected_opt} in Server Browser");
    check_layout(&browser_menu, None);
    if let Some(bytes) = &ui { check_layout(&browser_menu, Some(bytes)); }

    // 2. Verify Lobby room + Chat composer with 3 full-length 36-char chat messages passes layout.
    let mut lobby = host(BOTH);
    lobby.server.browser.scan.release_notice = Some(notice);
    assert!(has(&lobby, &expected_opt), "missing {expected_opt} in Lobby");
    for seq in 1..=3u32 {
        let msg = LobbyChat::from_profile(
            seq,
            PlayerProfile::from_bytes(b"MASTER CHIEF", seq as u8),
            ChatText::from_str("WWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWW").unwrap(),
        );
        lobby.lobby_mut().unwrap().push_chat(msg);
    }
    check_layout(&lobby, None);
    if let Some(bytes) = &ui { check_layout(&lobby, Some(bytes)); }

    // Open Chat composer via SQUARE and verify 2x4 preset grid + live chat feed below.
    tap(&mut lobby, SQUARE);
    check_layout(&lobby, None);
    if let Some(bytes) = &ui { check_layout(&lobby, Some(bytes)); }
    tap(&mut lobby, DOWN);
    check_layout(&lobby, None);
    if let Some(bytes) = &ui { check_layout(&lobby, Some(bytes)); }
}

#[test]
fn multilingual_player_names_and_lobby_chat_layout() {
    use halo_net::lobby::{ChatText, LobbyChat};
    use pack_format::campaign::PlayerProfile;

    let ui = std::env::var_os("HALO_TEST_PACKS")
        .map(|p| std::fs::read(std::path::PathBuf::from(p).join("ui/ui.hpak")).unwrap());

    // 1. Player Profile OSK accepts Spanish accents, Korean, Japanese, and Chinese callsigns.
    let mut m = home(BOTH);
    for _ in 0..4 { tap(&mut m, DOWN); }
    tap(&mut m, CROSS);
    assert_eq!(m.screen, MenuScreen::PlayerProfile);

    for (typed, expected) in [
        ("José Peña", "JOSÉ PEÑA"),
        ("스파르탄", "스파르탄"),
        ("マスター", "マスター"),
        ("士官長", "士官長"),
    ] {
        m.profile_dirty = false;
        tap(&mut m, CROSS);
        assert_eq!(m.text_request(), Some(TextField::PlayerName));
        m.finish_text(Some(typed));
        assert_eq!(m.profile.as_str(), expected);
        assert!(m.profile_dirty);
        assert_eq!(TextField::PlayerName.value(&m, &mut [0; 15]), expected);
    }

    // 2. Lobby roster & chat feed render Spanish, Korean, Japanese, and Chinese without overflow/panic.
    let mut lobby = host(BOTH);
    {
        let room = lobby.lobby_mut().unwrap();
        room.set_profile(
            halo_menu::lobby::Seat::Host,
            PlayerProfile::from_str_with_color("JOSÉ PEÑA", 1),
        );
        room.set_guest_present(true);
        room.set_profile(
            halo_menu::lobby::Seat::Guest,
            PlayerProfile::from_str_with_color("스파르탄", 2),
        );
        room.push_chat(LobbyChat::from_profile(
            1,
            PlayerProfile::from_str_with_color("JOSÉ PEÑA", 1),
            ChatText::from_str("¡Buena partida! ¿Otra más?").unwrap(),
        ));
        room.push_chat(LobbyChat::from_profile(
            2,
            PlayerProfile::from_str_with_color("스파르탄", 2),
            ChatText::from_str("준비하세요!").unwrap(),
        ));
        room.push_chat(LobbyChat::from_profile(
            3,
            PlayerProfile::from_str_with_color("士官長", 3),
            ChatText::from_str("準備OK！ 再来一局！").unwrap(),
        ));
    }
    assert!(has(&lobby, "JOSÉ PEÑA (HOST)"));
    assert!(has(&lobby, "스파르탄"));
    check_layout(&lobby, None);
    if let Some(bytes) = &ui { check_layout(&lobby, Some(bytes)); }

    // 3. Typing a multilingual custom chat message via OSK queues valid UTF-8.
    tap(&mut lobby, SQUARE);
    tap(&mut lobby, CROSS);
    assert_eq!(lobby.text_request(), Some(TextField::LobbyChat));
    lobby.finish_text(Some("¡Vamos! 가자!"));
    let queued = lobby.lobby_mut().unwrap().take_chat_request().unwrap();
    assert_eq!(queued.as_str(), "¡VAMOS! 가자!");
    check_layout(&lobby, None);
    if let Some(bytes) = &ui { check_layout(&lobby, Some(bytes)); }
}

#[test]
fn service_tag_row_edits_through_osk_and_survives_callsign_changes() {
    use halo_menu::ProfilePage;
    let mut m = MenuState::new(MenuScreen::PlayerProfile, BOTH, false);
    assert_eq!(m.profile_page, ProfilePage::Options);
    assert_eq!(m.row_count(), 4);
    assert_eq!(m.profile.service_tag_len(), 0);

    // Row 1 = SERVICE TAG opens the OSK pre-filled with the current (empty) tag.
    tap(&mut m, DOWN);
    tap(&mut m, CROSS);
    assert_eq!(m.text_request(), Some(TextField::ServiceTag));
    assert_eq!(TextField::ServiceTag.limit(), 4);
    assert_eq!(TextField::ServiceTag.value(&m, &mut [0; 15]), "");

    // Invalid input is rejected without touching the profile.
    m.finish_text(Some("AB-C"));
    assert_eq!(m.profile.service_tag_len(), 0);
    assert!(!m.profile_dirty);
    tap(&mut m, CROSS);
    m.finish_text(Some("ABCDE"));
    assert_eq!(m.profile.service_tag_len(), 0);

    // Lowercase / padded input is sanitized to uppercase.
    tap(&mut m, CROSS);
    m.finish_text(Some(" s06 "));
    assert_eq!(m.profile.service_tag_str(), "S06");
    assert!(m.profile_dirty);
    assert_eq!(m.status_str(), "SERVICE TAG SAVED");

    // Callsign edits and presets keep the tag.
    tap(&mut m, UP);
    tap(&mut m, CROSS);
    assert_eq!(m.text_request(), Some(TextField::PlayerName));
    m.finish_text(Some("NOBLE SIX"));
    assert_eq!((m.profile.as_str(), m.profile.service_tag_str()), ("NOBLE SIX", "S06"));
    tap(&mut m, TRIANGLE);
    assert_eq!(m.profile.service_tag_str(), "S06");

    // OSK reopens with the saved tag; TRIANGLE clears it; cancel leaves it alone.
    tap(&mut m, DOWN);
    tap(&mut m, CROSS);
    assert_eq!(TextField::ServiceTag.value(&m, &mut [0; 15]), "S06");
    m.finish_text(None);
    assert_eq!(m.profile.service_tag_str(), "S06");
    tap(&mut m, TRIANGLE);
    assert_eq!(m.profile.service_tag_len(), 0);
    assert_eq!(m.status_str(), "SERVICE TAG CLEARED");
    // An empty submission also clears.
    m.set_profile(m.profile.with_service_tag(b"117"));
    tap(&mut m, CROSS);
    m.finish_text(Some(""));
    assert_eq!(m.profile.service_tag_len(), 0);
}

/// Fallback-font conservative extent (8 px/glyph) of every drawn string must stay inside
/// the 480x272 frame and inside the panel that contains its origin.
fn assert_text_fits(m: &MenuState, warmup: Option<bool>) -> Vec<String> {
    use halo_menu::lobby::view::draw_frontend_warmup;
    let mut panels = Vec::new();
    let mut texts = Vec::new();
    draw_frontend_warmup(m, warmup, |item| match item {
        Draw::Panel(l, t, r, b) => panels.push((l, t, r, b)),
        Draw::Text(x, y, _, s) => texts.push((x, y, s.to_owned())),
        Draw::Column(x, y, w, _, s) => {
            // Columns are truncated by the renderer; a Warmup string must not rely on that.
            assert!(8 * s.chars().count() as i16 <= w, "column {s:?} truncates at width {w}");
            texts.push((x, y, s.to_owned()));
        }
        _ => {}
    });
    for (x, y, s) in &texts {
        let right = x + 8 * s.chars().count() as i16;
        assert!(*x >= 0 && right <= 480 && *y >= 0 && y + 8 <= 272, "off-screen {s:?} at {x},{y}");
        if let Some(&(_, _, pr, _)) = panels.iter().find(|&&(l, t, r, b)| *x >= l && *y >= t && *y < b && *x < r) {
            assert!(right <= pr, "{s:?} clips panel edge {pr} (right {right})");
        }
    }
    texts.into_iter().map(|(_, _, s)| s).collect()
}

#[test]
fn warmup_lobby_layout_480x272_no_clipping_and_labels() {
    use halo_net::lobby::ArenaRoster;
    use pack_format::campaign::PlayerProfile;

    let mut m = host(BOTH);
    let mut ar = ArenaRoster { count: 1, local_seat: 0, ready_mask: 0b1, ..ArenaRoster::EMPTY };
    ar.slots[0] = PlayerProfile::from_bytes(b"MASTER CHIEF", 0);
    m.lobby_mut().unwrap().set_arena_roster(Some(ar));
    tap(&mut m, 0);

    // Solo warmup lobby: `[ n/max PLAYERS ]` headline, READY status (not yet in warmup), READY button visible.
    let t = assert_text_fits(&m, Some(true));
    for want in ["WARMUP  [ 1/8 PLAYERS ]", "READY", "WARMUP: NOT SCORED, 2+ START MATCH"] {
        assert!(t.iter().any(|s| s == want), "missing {want:?} in {t:?}");
    }
    assert!(!t.iter().any(|s| s == "IN WARMUP"), "lobby player must not show IN WARMUP before entering: {t:?}");

    // Two humans + live countdown keeps the warmup footer and fits.
    ar.count = 2;
    ar.ready_mask = 0b11;
    ar.slots[1] = PlayerProfile::from_bytes(b"WWWWWWWWWWWW", 1);
    ar.countdown_secs = 25;
    m.lobby_mut().unwrap().set_arena_roster(Some(ar));
    tap(&mut m, 0);
    let t = assert_text_fits(&m, Some(true));
    assert!(t.iter().any(|s| s == "MATCH STARTING - WARMUP ENDS"), "{t:?}");

    // Same roster outside Warmup still renders the classic READY surface and fits.
    let t = assert_text_fits(&m, Some(false));
    assert!(t.iter().any(|s| s == "READY") || t.iter().any(|s| s == "UNREADY"), "{t:?}");
    assert!(!t.iter().any(|s| s.starts_with("WARMUP")), "{t:?}");
}
