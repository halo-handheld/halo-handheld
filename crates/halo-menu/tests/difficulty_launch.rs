//! Frontend regression cases for the PSP campaign launch path.
//! These stop at MenuAction. Device I/O, rendering and playback need separate tests.
use halo_menu::{MenuAction, MenuScreen, MenuState};
use halo_sim::controls::{btn, ControlsConfig};
use pack_format::campaign::Difficulty;

fn navigate(menu: &mut MenuState, config: &mut ControlsConfig, button: u32) {
    assert_eq!(menu.update(button, config, false), MenuAction::Stay);
    assert_eq!(menu.update(0, config, false), MenuAction::Stay);
}

fn select(row: usize) -> (MenuState, ControlsConfig) {
    // a10, a30, b30 installed. The missing a50 must not renumber b30.
    let mut menu = MenuState::new(MenuScreen::MainMenu, (3 << 10) | 0b1011, false);
    menu.campaign_locked = false;
    menu.cursor = 0;
    let mut config = ControlsConfig::default_config();
    navigate(&mut menu, &mut config, btn::DOWN);
    navigate(&mut menu, &mut config, btn::CROSS);
    assert_eq!(menu.screen, MenuScreen::MissionSelect);
    for _ in 0..row {
        navigate(&mut menu, &mut config, btn::DOWN);
    }
    for _ in 0..20 {
        assert_eq!(menu.update(btn::CROSS, &mut config, false), MenuAction::Stay);
        assert_eq!(menu.screen, MenuScreen::DifficultySelect);
    }
    navigate(&mut menu, &mut config, 0);
    assert_eq!(menu.cursor, 1);
    (menu, config)
}

#[test]
fn difficulty_launch_once_per_press() {
    for (row, id) in [0, 1, 3].into_iter().enumerate() {
        for (index, difficulty) in Difficulty::ALL.into_iter().enumerate() {
            let (mut menu, mut config) = select(row);
            assert_eq!(menu.pending_mission_id, id);
            if index == 0 {
                navigate(&mut menu, &mut config, btn::UP);
            }
            for _ in 1..index {
                navigate(&mut menu, &mut config, btn::DOWN);
            }
            assert_eq!(menu.cursor, index);
            assert_eq!(
                menu.update(btn::CROSS, &mut config, false),
                MenuAction::StartMission(id, difficulty)
            );
            assert_eq!(menu.screen, MenuScreen::None);
            for _ in 0..20 {
                assert_eq!(menu.update(btn::CROSS, &mut config, true), MenuAction::Stay);
            }
        }
    }
}

#[test]
fn difficulty_launch_cancel_and_back_preserve_active_mission() {
    for back_row in [false, true] {
        let (mut menu, mut config) = select(2);
        if back_row {
            for _ in 0..3 {
                navigate(&mut menu, &mut config, btn::DOWN);
            }
            assert_eq!(menu.cursor, 4);
            navigate(&mut menu, &mut config, btn::CROSS);
        } else {
            navigate(&mut menu, &mut config, btn::CIRCLE);
        }
        assert_eq!(menu.screen, MenuScreen::MissionSelect);
        assert_eq!(menu.active_mission_id, 0);
        assert_eq!(menu.selected_difficulty, Difficulty::Normal);
    }
}

#[test]
fn difficulty_launch_mp_only_install_has_back_but_no_campaign() {
    for mask in [0, 3 << 10] {
        let mut menu = MenuState::new(MenuScreen::MainMenu, mask, false);
        menu.campaign_locked = false;
        menu.cursor = 0;
        let mut config = ControlsConfig::default_config();
        assert_eq!(menu.installed_count(), 0);
        assert_eq!(menu.mission_id_at_row(0), None);
        navigate(&mut menu, &mut config, btn::CROSS);
        assert_eq!(menu.screen, MenuScreen::MainMenu);
        navigate(&mut menu, &mut config, btn::DOWN);
        navigate(&mut menu, &mut config, btn::CROSS);
        navigate(&mut menu, &mut config, btn::CROSS);
        assert_eq!(menu.screen, MenuScreen::MainMenu);
    }
}

#[test]
fn difficulty_launch_failed_load_never_publishes_pending_id() {
    let (mut menu, mut config) = select(2);
    assert_eq!(menu.update(btn::CROSS, &mut config, false),
        MenuAction::StartMission(3, Difficulty::Normal));
    assert_eq!(menu.active_mission_id, 0);
    menu.launch_error("INVALID SCRIPTS.HPAK");
    navigate(&mut menu, &mut config, btn::CROSS);
    assert_eq!(menu.screen, MenuScreen::MainMenu);
    assert_eq!(menu.active_mission_id, 0);
}
