//! Real PSP backend and menu frame order with recording card and radio calls.
//! Only the remote console bypasses the platform layer.
use super::{adhoc::{Endpoint, PORT}, calls, card::{card, install}, device, handler, setup,
            mp_backend::{Platform, Scratch}, mp_content::Catalog, FIRST, SECOND, CLEAN, NOW_US};
use halo_menu::{
    lobby::{network::Network, view::{draw_frontend, Draw}, Lobby, Manifest, Seat,
            protocol::{Admission, Guest, Message, Packet, MAX_PACKET}},
    MenuAction, MenuScreen, MenuState,
};
use halo_sim::controls::{btn::*, ControlsConfig};
use pack_format::InputTick;

#[path = "layout.rs"] mod layout;
const LOCAL: Endpoint = Endpoint { mac: [4; 6], port: PORT };
const REMOTE: Endpoint = Endpoint { mac: [8; 6], port: PORT };

struct Console<'a> {
    menu: MenuState,
    network: Network<Platform<'a>>,
    now: u32,
    font: Option<Vec<u8>>,
}

impl<'a> Console<'a> {
    fn new(scratch: &'a mut Scratch) -> Self {
        install(None);
        let mut menu = MenuState::new(MenuScreen::MultiplayerHome, u32::MAX, false);
        let network = Network::attach(&mut menu, Platform::new(scratch));
        let font = std::env::var_os("HALO_TEST_PACKS")
            .map(|dir| std::fs::read(std::path::Path::new(&dir).join("ui/ui.hpak")).unwrap());
        Self { menu, network, now: 0, font }
    }

    fn frame(&mut self, buttons: u32) {
        self.now = self.now.wrapping_add(33);
        let input = InputTick { buttons, lx: 128, ly: 128, _pad: [0; 2] };
        let mut cfg = ControlsConfig::default_config();
        let action = self.menu.update_with_stick(buttons, input.lx, input.ly, &mut cfg, false);
        assert_eq!(action, MenuAction::Stay);
        self.network.frame(&mut self.menu, input, self.now);
        assert!(self.menu.is_frontend());
        layout::check_layout(&self.menu, None);
        if let Some(pack) = &self.font { layout::check_layout(&self.menu, Some(pack)); }
    }

    fn tap(&mut self, button: u32) { self.frame(button); self.frame(0); }

    fn has(&self, expected: &str) -> bool {
        let mut found = false;
        draw_frontend(&self.menu, |item| match item {
            Draw::Text(_, _, _, s) | Draw::Column(_, _, _, _, s) | Draw::Header(s) => {
                found |= s == expected
            }
            _ => {}
        });
        found
    }

    fn start(&mut self, host: bool) {
        self.tap(DOWN);
        self.tap(DOWN);
        if !host { self.tap(DOWN); }
        assert!(calls().is_empty());
        self.frame(CROSS);
        assert!(self.has("CHECKING MAP FILES"));
        for _ in 0..40 {
            self.frame(0);
            if !self.has("CHECKING MAP FILES") { break; }
        }
        assert!(self.has("STARTING NETWORK"));
        assert!(calls().is_empty());
        self.frame(0);
        device(|d| d.state = 1);
        self.frame(0);
    }

    fn browse(&mut self) {
        self.start(false);
        assert!(self.has("SCANNING FOR ROOMS"));
        device(|d| d.found = vec![(FIRST, 0), (SECOND, 0)]);
        handler().fire(3, 0);
        self.frame(0);
        assert!(self.has("AD HOC ROOMS"));
        self.tap(DOWN);
        self.tap(CROSS);
        assert_eq!(device(|d| d.selected), Some(SECOND));
        assert!(self.has("CHOOSE HOST"));
    }
}

fn content() -> Manifest {
    #[repr(align(16))]
    struct Bytes([u8; 4096]);
    Catalog::prepare(&mut Bytes([0; 4096]).0).manifest()
}

fn receive(packet: Packet) {
    let bytes = packet.encode(&mut [0; MAX_PACKET]).unwrap().to_vec();
    device(|d| d.rx.push_back((REMOTE, bytes)));
}

fn sent() -> Vec<u8> {
    device(|d| {
        let (dst, bytes) = d.tx.remove(0);
        assert_eq!(dst, REMOTE);
        bytes
    })
}

#[test]
fn mp06d_host_duel_ready_guard_and_exit_keep_offline_settings() {
    let _guard = setup();
    let mut scratch = Scratch::new();
    let mut ui = Console::new(&mut scratch);
    let profile = (ui.menu.mp_config, ui.menu.pending_mission_id, ui.menu.selected_difficulty);
    let mut guest = Guest::new(LOCAL, content(), 123, 0).unwrap();
    let mut remote = Lobby::new();
    ui.start(true);
    assert!(ui.has("OPEN") && ui.has("PLAY LOCKED") && ui.has("1V1  /  NO BOTS"));
    let reads = card(|c| c.reads);
    ui.tap(DOWN);
    ui.tap(CROSS);
    assert!(ui.has("UNSUPPORTED IN THIS ROOM"));
    ui.tap(UP);
    receive(guest.poll(&mut remote, ui.now).unwrap());
    ui.frame(0);
    guest.receive(&mut remote, LOCAL, ui.now, &sent()).unwrap();
    receive(guest.accept(ui.now).unwrap());
    ui.frame(0);
    guest.receive(&mut remote, LOCAL, ui.now, &sent()).unwrap();
    remote.set_ready(Seat::Guest, remote.revision(), true).unwrap();
    receive(guest.poll(&mut remote, ui.now).unwrap());
    ui.tap(CROSS);
    assert!(ui.has("BOTH PLAYERS READY"));
    ui.tap(START);
    assert!(ui.has("MATCH PLAY LOCKED") && ui.has("UNREADY"));
    ui.tap(CIRCLE);
    ui.tap(DOWN);
    ui.frame(CROSS);
    ui.frame(CROSS);
    assert_eq!(ui.menu.screen, MenuScreen::MultiplayerHome);
    assert_eq!(ui.menu.cursor, 2);
    assert_eq!((ui.menu.mp_config, ui.menu.pending_mission_id, ui.menu.selected_difficulty), profile);
    assert_eq!(card(|c| c.reads), reads);
    assert!(calls().ends_with(&CLEAN));
}

#[test]
fn mp06d_join_rechecks_player_confirms_offer_once_then_cancels() {
    let _guard = setup();
    let mut scratch = Scratch::new();
    let mut ui = Console::new(&mut scratch);
    let mut server = Admission::new(content(), 44);
    let mut room = Lobby::new();
    ui.browse();
    ui.tap(CROSS);
    assert!(ui.has("CONTACTING HOST"));
    receive(server.receive(&mut room, LOCAL, ui.now, &sent()).unwrap().unwrap());
    ui.frame(CROSS);
    assert!(ui.has("ACCEPT MATCH"));
    ui.frame(CROSS);
    assert!(device(|d| d.tx.is_empty()));
    ui.frame(0);
    ui.frame(CROSS);
    assert!(ui.has("CONFIRMING SEAT"));
    receive(server.receive(&mut room, LOCAL, ui.now, &sent()).unwrap().unwrap());
    for _ in 0..3 { ui.frame(CROSS); }
    assert!(ui.has("VIEW RULES") && ui.has("YOU") && !ui.has("UNREADY"));
    ui.frame(0);
    ui.tap(CROSS);
    assert!(ui.has("UNREADY"));
    assert!(matches!(Packet::decode(&sent()).unwrap().message, Message::Ready(true)));
    ui.tap(DOWN);
    ui.tap(CROSS);
    assert!(ui.has("MATCH RULES"));
    ui.tap(CIRCLE);
    ui.tap(CIRCLE);
    ui.tap(DOWN);
    ui.tap(CROSS);
    assert_eq!(ui.menu.screen, MenuScreen::MultiplayerHome);
    assert_eq!(ui.menu.cursor, 3);
    assert_eq!(Packet::decode(&sent()).unwrap().message, Message::Leave);
    assert!(calls().ends_with(&CLEAN));
}

#[test]
fn mp06d_cancel_before_card_read_and_during_scan_then_retry_without_rereading() {
    let _guard = setup();
    let mut scratch = Scratch::new();
    let mut ui = Console::new(&mut scratch);
    ui.tap(DOWN);
    ui.tap(DOWN);
    ui.tap(DOWN);
    ui.frame(CROSS);
    ui.tap(CIRCLE);
    assert_eq!(card(|c| c.reads), 0);
    assert!(calls().is_empty());
    ui.tap(CROSS);
    for _ in 0..40 {
        ui.frame(0);
        if !ui.has("CHECKING MAP FILES") { break; }
    }
    ui.frame(0);
    ui.tap(CIRCLE);
    assert!(calls().ends_with(&CLEAN[1..]));
    ui.tap(CROSS);
    for _ in 0..40 {
        ui.frame(0);
        if !ui.has("CHECKING MAP FILES") { break; }
    }
    handler().fire(3, 0);
    ui.frame(0);
    assert!(ui.has("NO ROOMS FOUND"));
    let reads = card(|c| c.reads);
    ui.tap(SQUARE);
    assert!(ui.has("SCANNING FOR ROOMS"));
    assert_eq!(card(|c| c.reads), reads);
    ui.tap(CIRCLE);
    assert_eq!(ui.menu.cursor, 3);
}

#[test]
fn mp06d_disappearing_peer_never_redirects_confirm_to_another_player() {
    let _guard = setup();
    let mut scratch = Scratch::new();
    let mut ui = Console::new(&mut scratch);
    ui.browse();
    device(|d| d.peers = vec![([6; 6], b"OTHER", NOW_US)]);
    ui.tap(CROSS);
    assert!(ui.has("E412: PLAYER OR ROOM HAS LEFT"));
    assert_eq!(ui.menu.screen, MenuScreen::MultiplayerHome);
    assert!(device(|d| d.tx.is_empty()));
    assert!(calls().ends_with(&CLEAN));
}

#[test]
fn mp06d_map_failures_and_wlan_off_return_an_actionable_message() {
    let _guard = setup();
    let mut scratch = Scratch::new();
    let mut ui = Console::new(&mut scratch);
    card(|c| c.files.clear());
    ui.tap(DOWN);
    ui.tap(DOWN);
    ui.tap(CROSS);
    for _ in 0..40 {
        if !ui.has("CHECKING MAP FILES") { break; }
        ui.frame(0);
    }
    assert!(ui.has("E101: CANNOT OPEN BSP0.HPAK"));
    assert!(calls().is_empty());
    install(None);
    device(|d| d.off = true);
    ui.tap(CROSS);
    for _ in 0..40 {
        ui.frame(0);
        if !ui.has("CHECKING MAP FILES") { break; }
    }
    ui.frame(0);
    assert!(ui.has("E401: SWITCH WLAN ON AND RETRY"));
    assert!(calls().is_empty());
    drop(ui);
    let mut ui = Console::new(&mut scratch);
    device(|d| { d.off = false; d.state = 1; });
    card(|c| {
        c.files.remove("beavercreek/props.hpak");
        c.files.remove("hangemhigh/props.hpak");
        c.files.remove("chillout/props.hpak");
        c.files.remove("wizard/props.hpak");
        c.files.remove("damnation/props.hpak");
        c.files.remove("sidewinder/props.hpak");
        c.files.remove("ff_halo/props.hpak");
    });
    ui.tap(DOWN);
    ui.tap(DOWN);
    ui.tap(CROSS);
    for _ in 0..40 {
        ui.frame(0);
        if !ui.has("CHECKING MAP FILES") { break; }
    }
    ui.frame(0);
    ui.frame(0);
    assert!(ui.has("BLOOD GULCH"));
    for b in [DOWN, DOWN, CROSS, RIGHT] { ui.tap(b); }
    assert!(ui.has("E103: CANNOT OPEN PROPS.HPAK"));
}

#[test]
fn mp06d_refresh_does_not_move_selection_to_a_replacement_player() {
    let _guard = setup();
    let mut scratch = Scratch::new();
    let mut ui = Console::new(&mut scratch);
    ui.browse();
    device(|d| d.peers = vec![([6; 6], b"OTHER", NOW_US)]);
    for _ in 0..2 {
        ui.now += 501;
        ui.tap(CROSS);
        assert!(ui.has("LIST CHANGED - SELECT A PLAYER"));
        assert!(device(|d| d.tx.is_empty()));
    }
    ui.tap(DOWN);
    ui.tap(CROSS);
    assert_eq!(device(|d| d.tx[0].0.mac), [6; 6]);
    ui.tap(CIRCLE);
    assert!(calls().ends_with(&CLEAN));
}

#[test]
fn mp06d_rejection_and_timeout_recover_without_leaking_radio() {
    let _guard = setup();
    for timeout in [false, true] {
        let mut scratch = Scratch::new();
        let mut ui = Console::new(&mut scratch);
        ui.browse();
        ui.tap(CROSS);
        let hello = sent();
        if timeout {
            ui.now += 5000;
        } else {
            let mut bad = content();
            bad.simulation += 1;
            let mut server = Admission::new(bad, 40);
            receive(server.receive(&mut Lobby::new(), LOCAL, ui.now, &hello).unwrap().unwrap());
        }
        ui.frame(0);
        assert!(ui.has(if timeout { "E207: HOST TIMED OUT" } else { "E203: GAME VERSIONS DIFFER" }));
        assert_eq!(ui.menu.screen, MenuScreen::MultiplayerHome);
        assert!(calls().ends_with(&CLEAN));
        device(|d| d.found.clear());
    }
}

#[test]
fn mp06d_host_restricts_drafts_to_shared_maps_and_paged_rooms_preserve_focus() {
    let _guard = setup();
    let mut scratch = Scratch::new();
    let mut ui = Console::new(&mut scratch);
    let mut remote = content();
    remote.maps = halo_net::lobby::Maps::new(remote.maps[halo_net::lobby::Map::BattleCreek], 0, 0, 0, 0, 0, 0, 0, 0);
    let mut guest = Guest::new(LOCAL, remote, 1, 0).unwrap();
    ui.start(true);
    receive(guest.poll(&mut Lobby::new(), ui.now).unwrap());
    ui.frame(0);
    assert!(matches!(Packet::decode(&sent()).unwrap().message, Message::Offer(_)));
    for key in [DOWN, DOWN, CROSS, RIGHT] { ui.tap(key); }
    assert!(ui.has("MAP NOT SHARED") && ui.has("BATTLE CREEK"));
    for key in [CIRCLE, CIRCLE, DOWN, CROSS] { ui.tap(key); }
    ui.tap(DOWN);
    ui.tap(CROSS);
    ui.frame(0);
    device(|d| d.found = (1..=16).map(|i| {
        (super::Room { name: super::group_name(i), ..FIRST }, 0)
    }).collect());
    handler().fire(3, 0);
    ui.frame(0);
    assert!(ui.has("HP000001") && !ui.has("HP000010"));
    ui.tap(UP);
    assert!(ui.has("HP000010") && !ui.has("HP000001"));
    ui.tap(CROSS);
    assert_eq!(device(|d| d.selected.unwrap().name), *b"HP000010");
    ui.tap(CIRCLE);
}

#[test]
fn mp08a_missing_start_tables_show_a_pack_error_before_wlan() {
    let _guard = setup();
    let mut scratch = Scratch::new();
    let mut ui = Console::new(&mut scratch);
    card(|c| {
        for (name, file) in &mut c.files {
            if name.ends_with("/bsp0.hpak") {
                file.truncate(file.len() - pack_format::slayer::TAIL_BYTES);
            }
        }
    });
    ui.tap(DOWN);
    ui.tap(DOWN);
    ui.tap(CROSS);
    for _ in 0..40 {
        if !ui.has("CHECKING MAP FILES") { break; }
        ui.frame(0);
    }
    assert!(ui.has("E104: UPDATE BSP0.HPAK STARTS"));
    assert!(calls().is_empty());
}

#[test]
fn mp08e_playable_lobby_starts_load_cancels_and_restarts_with_fresh_ticket() {
    let _guard = setup();
    let mut scratch = Scratch::new();
    install(None);
    let mut menu = MenuState::new(MenuScreen::MultiplayerHome, u32::MAX, false);
    let mut network = Network::attach(&mut menu, Platform::new(&mut scratch));
    network = network.with_play(&mut menu);
    let font = std::env::var_os("HALO_TEST_PACKS")
        .map(|dir| std::fs::read(std::path::Path::new(&dir).join("ui/ui.hpak")).unwrap());
    let mut ui = Console { menu, network, now: 0, font };

    let mut guest = Guest::new(LOCAL, content(), 123, 0).unwrap().with_loader();
    let mut remote = Lobby::new();
    ui.start(true);
    assert!(ui.has("START MATCH") && !ui.has("PLAY LOCKED"));

    // Guest joins & both ready up
    receive(guest.poll(&mut remote, ui.now).unwrap());
    ui.frame(0);
    guest.receive(&mut remote, LOCAL, ui.now, &sent()).unwrap();
    receive(guest.accept(ui.now).unwrap());
    ui.frame(0);
    guest.receive(&mut remote, LOCAL, ui.now, &sent()).unwrap();
    remote.set_ready(Seat::Guest, remote.revision(), true).unwrap();
    receive(guest.poll(&mut remote, ui.now).unwrap());
    ui.tap(CROSS);
    assert!(ui.has("BOTH PLAYERS READY"));

    // Host starts match -> enters loading with ticket #1
    ui.tap(START);
    assert!(ui.has("LOADING MATCH"));
    let t1 = ui.menu.lobby_mut().unwrap().take_load().expect("round 1 ticket");
    assert_eq!(t1.round, 1);

    // Host cancels with Circle -> returns cleanly to lobby with cleared readiness
    ui.tap(CIRCLE);
    assert!(ui.has("E301: MATCH LOAD CANCELLED") && !ui.menu.lobby().unwrap().loading());
    assert!(!ui.menu.lobby().unwrap().is_ready(Seat::Host));
    assert!(!ui.menu.lobby().unwrap().is_ready(Seat::Guest));

    // Sync the cancelled room revision to guest, both ready up again, start round #2
    let drain = |guest: &mut Guest<Endpoint>, remote: &mut Lobby, now: u32| {
        while !device(|d| d.tx.is_empty()) {
            let pkt = sent();
            if let Ok(Some(reply)) = guest.receive(remote, LOCAL, now, &pkt) {
                receive(reply);
            }
        }
    };
    drain(&mut guest, &mut remote, ui.now);
    ui.now += 500;
    ui.frame(0);
    drain(&mut guest, &mut remote, ui.now);
    remote.set_ready(Seat::Guest, remote.revision(), true).unwrap();
    if let Some(pkt) = guest.poll(&mut remote, ui.now) { receive(pkt); }
    ui.tap(CROSS);
    assert!(ui.has("BOTH PLAYERS READY"));
    ui.tap(START);
    let t2 = ui.menu.lobby_mut().unwrap().take_load().expect("round 2 ticket");
    assert_eq!(t2.round, 2);
    assert_ne!(t1, t2);
    assert!(ui.has("LOADING MATCH"));

    // Clean exit
    ui.tap(CIRCLE);
    ui.tap(CIRCLE);
    ui.tap(DOWN);
    ui.tap(CROSS);
    assert_eq!(ui.menu.screen, MenuScreen::MultiplayerHome);
    assert!(calls().ends_with(&CLEAN));
}

#[test]
fn mp08e_playable_guest_one_click_join_skips_peer_and_offer_screens() {
    let _guard = setup();
    let mut scratch = Scratch::new();
    install(None);
    let mut menu = MenuState::new(MenuScreen::MultiplayerHome, u32::MAX, false);
    let mut network = Network::attach(&mut menu, Platform::new(&mut scratch));
    network = network.with_play(&mut menu);
    let mut ui = Console { menu, network, now: 0, font: None };
    let mut server = Admission::new(content(), 55);
    let mut room = Lobby::new();

    // Navigate to Join Ad Hoc -> Scan -> Discover room -> press CROSS ONCE!
    ui.start(false);
    assert!(ui.has("SCANNING FOR ROOMS"));
    device(|d| {
        d.found = vec![(FIRST, 0)];
        d.peers = vec![(REMOTE.mac, b"HOST", NOW_US)];
    });
    handler().fire(3, 0);
    ui.frame(0);
    assert!(ui.has("AD HOC ROOMS"));

    // Single CROSS on the room enters connecting -> auto-contacts host -> auto-accepts offer -> lands in lobby!
    ui.tap(CROSS);
    assert!(!ui.has("CHOOSE HOST"), "must skip manual peer selection");
    ui.frame(0); // Step::Live sends Join packet
    // Host receives Join -> replies with Offer
    receive(server.receive(&mut room, LOCAL, ui.now, &sent()).unwrap().unwrap());
    ui.frame(0);
    assert!(!ui.has("ACCEPT MATCH"), "must never stop on manual Accept Match screen");
    // Next frame auto-accepts Offer -> Host confirms seat
    ui.frame(0);
    receive(server.receive(&mut room, LOCAL, ui.now, &sent()).unwrap().unwrap());
    ui.frame(0);
    assert!(ui.has("READY") && ui.has("VIEW RULES") && !ui.has("UNREADY"));

    // One CROSS readies up cleanly
    ui.tap(CROSS);
    assert!(ui.has("UNREADY"));
}
