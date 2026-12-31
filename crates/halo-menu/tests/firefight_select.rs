//! Integration tests for the public `halo-menu` vertical-list Firefight Level Select & Pause API.
use halo_menu::{
    FirefightMapEntry, MenuAction, MenuScreen, MenuSfx, MenuState, FIREFIGHT_MAPS,
    FIREFIGHT_MAP_COUNT, FIREFIGHT_ROW_BACK, FIREFIGHT_ROW_COUNT,
};
use halo_sim::controls::{btn, ControlsConfig};
use pack_format::campaign::{
    Difficulty, FIREFIGHT_HALO_MISSION_ID, FIREFIGHT_SPARK_MISSION_ID,
};

fn tap(menu: &mut MenuState, cfg: &mut ControlsConfig, button: u32) -> MenuAction {
    let act = menu.update(button, cfg, false);
    let _ = menu.update(0, cfg, false);
    act
}

#[test]
fn firefight_public_catalog_and_vertical_list_launch_flow() {
    assert_eq!(FIREFIGHT_MAP_COUNT, 2);
    assert_eq!(FIREFIGHT_ROW_COUNT, 3);
    assert_eq!(FIREFIGHT_ROW_BACK, 2);
    assert_eq!(FIREFIGHT_MAPS.len(), 2);
    let halo: FirefightMapEntry = FIREFIGHT_MAPS[0];
    let spark: FirefightMapEntry = FIREFIGHT_MAPS[1];
    assert_eq!(halo.mission_id, FIREFIGHT_HALO_MISSION_ID);
    assert_eq!(halo.code, "ff_halo");
    assert_eq!(halo.faction, "COVENANT");
    assert_eq!(spark.mission_id, FIREFIGHT_SPARK_MISSION_ID);
    assert_eq!(spark.code, "ff_spark");
    assert_eq!(spark.faction, "THE FLOOD");

    let mask = (1u32 << FIREFIGHT_HALO_MISSION_ID) | (1u32 << FIREFIGHT_SPARK_MISSION_ID);
    let mut menu = MenuState::new(MenuScreen::MainMenu, mask, false);
    let mut cfg = ControlsConfig::default_config();

    // MainMenu row 3 -> FirefightSelect vertical map list
    menu.cursor = 3;
    assert_eq!(tap(&mut menu, &mut cfg, btn::CROSS), MenuAction::Stay);
    assert_eq!(menu.screen, MenuScreen::FirefightSelect);
    assert!(menu.is_frontend());
    assert_eq!(menu.row_count(), FIREFIGHT_ROW_COUNT);
    assert_eq!(menu.cursor, 0);
    assert_eq!(menu.selected_firefight_map().mission_id, FIREFIGHT_HALO_MISSION_ID);

    // Move DOWN vertically to 343 Guilty Spark (row 1), confirm -> DifficultySelect -> Legendary
    tap(&mut menu, &mut cfg, btn::DOWN);
    assert_eq!(menu.cursor, 1);
    assert_eq!(menu.selected_firefight_map().mission_id, FIREFIGHT_SPARK_MISSION_ID);
    assert_eq!(tap(&mut menu, &mut cfg, btn::CROSS), MenuAction::Stay);
    assert_eq!(menu.screen, MenuScreen::DifficultySelect);
    assert_eq!(menu.cursor, Difficulty::Normal as usize);
    tap(&mut menu, &mut cfg, btn::DOWN); // Heroic
    tap(&mut menu, &mut cfg, btn::DOWN); // Legendary
    assert_eq!(
        tap(&mut menu, &mut cfg, btn::CROSS),
        MenuAction::StartFirefight(FIREFIGHT_SPARK_MISSION_ID, Difficulty::Legendary)
    );
    assert_eq!(menu.screen, MenuScreen::None);

    // Active mission + replay ID + PauseMenu End Firefight
    menu.active_mission_id = FIREFIGHT_SPARK_MISSION_ID;
    assert_eq!(menu.firefight_replay_mission_id(), FIREFIGHT_SPARK_MISSION_ID);
    assert_eq!(menu.active_firefight_map().map(|e| e.title), Some("343 GUILTY SPARK"));
    tap(&mut menu, &mut cfg, btn::START);
    assert_eq!(menu.screen, MenuScreen::PauseMenu);
    assert_eq!(menu.row_count(), 4);
    tap(&mut menu, &mut cfg, btn::UP); // wraps to row 3 (END FIREFIGHT)
    tap(&mut menu, &mut cfg, btn::CROSS);
    assert_eq!((menu.screen, menu.cursor), (MenuScreen::MainMenu, 3));
}

#[test]
fn firefight_missing_pack_blocks_launch_without_blocking_installed_sibling() {
    let mut cfg = ControlsConfig::default_config();
    let mut menu = MenuState::new(
        MenuScreen::MainMenu,
        1u32 << FIREFIGHT_HALO_MISSION_ID,
        false,
    );
    menu.cursor = 3;
    tap(&mut menu, &mut cfg, btn::CROSS);
    assert_eq!((menu.screen, menu.cursor), (MenuScreen::FirefightSelect, 0));
    assert!(menu.is_selected_firefight_installed());

    // Move DOWN to uninstalled ff_spark (row 1) -> CROSS errors cleanly & stays on FirefightSelect
    tap(&mut menu, &mut cfg, btn::DOWN);
    assert_eq!(menu.cursor, 1);
    assert!(!menu.is_selected_firefight_installed());
    assert_eq!(menu.update(btn::CROSS, &mut cfg, false), MenuAction::Stay);
    assert_eq!(menu.last_sfx, MenuSfx::Error);
    let _ = menu.update(0, &mut cfg, false);
    assert_eq!(menu.screen, MenuScreen::FirefightSelect);
    assert!(!menu.status_str().is_empty());

    // BACK row (row 2) returns cleanly to MainMenu cursor 3
    tap(&mut menu, &mut cfg, btn::DOWN);
    assert_eq!(menu.cursor, FIREFIGHT_ROW_BACK);
    tap(&mut menu, &mut cfg, btn::CROSS);
    assert_eq!((menu.screen, menu.cursor), (MenuScreen::MainMenu, 3));
}
