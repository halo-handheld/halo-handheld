//! Phase 9 `halo-menu` crate (`#![no_std]`, zero `alloc`, compiled with `opt-level = "s"`).
//!
//! Covers Steps 9.1 & 9.4–9.9:
//! - Main Menu, Extensible 10-Mission Select (auto-detects installed `packs/<code>/bsp0.hpak`),
//!   Pause Menu (Start pauses in play, skips cutscenes during cutscenes), and Controls & Settings
//!   screen (presets, aim assist Off/Original/PSP, sensitivity 1..10, invert Y, crouch hold/toggle,
//!   interactive button remap with swap notification & Start/system-button protection).

#![no_std]

use halo_sim::controls::{
    action_name, btn, Action, AimAssistMode, Binding, ControlPreset, ControlsConfig, RemapError,
};
use pack_format::campaign::{CAMPAIGN_MISSIONS, CAMPAIGN_MISSION_COUNT};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MenuScreen {
    None,
    MainMenu,
    MissionSelect,
    PauseMenu,
    ControlsMenu,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MenuAction {
    Stay,
    ResumeGame,
    SkipCutscene,
    StartMission(u8),
    SaveCheckpoint,
    LoadCheckpoint,
    SaveControls,
    ExitGame,
}

/// The 10 player-remappable actions on the Controls screen (Step 9.4).
pub const REMAPPABLE_ACTIONS: [Action; 10] = [
    Action::Fire,
    Action::ThrowGrenade,
    Action::Melee,
    Action::Jump,
    Action::Crouch,
    Action::Reload,
    Action::Use,
    Action::ChangeWeapon,
    Action::ScopeZoom,
    Action::Flashlight,
];

/// Controls screen rows:
/// 0: Preset | 1: Aim Assist | 2: Sensitivity | 3: Invert Y | 4: Crouch Mode |
/// 5..14: 10 Remappable Actions | 15: Reset to Preset | 16: Save & Back
pub const CONTROLS_ROW_COUNT: usize = 5 + REMAPPABLE_ACTIONS.len() + 2;

pub struct MenuState {
    pub screen: MenuScreen,
    pub return_screen: MenuScreen,
    pub cursor: usize,
    /// Bitmask of missions (`1 << id`) whose cooked packs exist on `ms0:`.
    pub installed_missions_mask: u16,
    pub active_mission_id: u8,
    pub has_checkpoint: bool,
    pub awaiting_remap: Option<Action>,
    pub status_buf: [u8; 48],
    pub status_len: usize,
    pub status_ticks: u16,
    prev_buttons: u32,
}

impl MenuState {
    pub const fn new(start_screen: MenuScreen, installed_missions_mask: u16, has_checkpoint: bool) -> Self {
        Self {
            screen: start_screen,
            return_screen: MenuScreen::MainMenu,
            cursor: 0,
            installed_missions_mask,
            active_mission_id: 0,
            has_checkpoint,
            awaiting_remap: None,
            status_buf: [0; 48],
            status_len: 0,
            status_ticks: 0,
            prev_buttons: 0,
        }
    }

    pub fn is_open(&self) -> bool {
        self.screen != MenuScreen::None
    }

    pub fn status_str(&self) -> &str {
        if self.status_ticks == 0 || self.status_len == 0 {
            return "";
        }
        core::str::from_utf8(&self.status_buf[..self.status_len]).unwrap_or("")
    }

    pub fn set_status(&mut self, msg: &str) {
        let bytes = msg.as_bytes();
        let n = bytes.len().min(self.status_buf.len());
        self.status_buf[..n].copy_from_slice(&bytes[..n]);
        self.status_len = n;
        self.status_ticks = 120;
    }

    fn set_swap_status(&mut self, a: Action, b: Action) {
        let mut cur = 0usize;
        for part in ["SWAPPED ", action_name(a), " <-> ", action_name(b)] {
            for &ch in part.as_bytes() {
                if cur < self.status_buf.len() {
                    self.status_buf[cur] = ch;
                    cur += 1;
                }
            }
        }
        self.status_len = cur;
        self.status_ticks = 150;
    }

    pub fn installed_count(&self) -> usize {
        let mut c = 0;
        for i in 0..CAMPAIGN_MISSION_COUNT {
            if (self.installed_missions_mask & (1u16 << i)) != 0 {
                c += 1;
            }
        }
        c.max(1)
    }

    /// Map a MissionSelect cursor row (`0..installed_count`) to its canonical `MissionDef::id`.
    pub fn mission_id_at_row(&self, row: usize) -> Option<u8> {
        let mut r = 0usize;
        for i in 0..CAMPAIGN_MISSION_COUNT {
            if (self.installed_missions_mask & (1u16 << i)) != 0 {
                if r == row {
                    return Some(CAMPAIGN_MISSIONS[i].id);
                }
                r += 1;
            }
        }
        None
    }

    pub fn row_count(&self) -> usize {
        match self.screen {
            MenuScreen::None => 0,
            MenuScreen::MainMenu => 5,
            MenuScreen::MissionSelect => self.installed_count() + 1, // + BACK
            MenuScreen::PauseMenu => 6,
            MenuScreen::ControlsMenu => CONTROLS_ROW_COUNT,
        }
    }

    /// Step menu state machine for one 30 Hz tick using raw PSP pad buttons.
    pub fn update(
        &mut self,
        buttons: u32,
        controls: &mut ControlsConfig,
        in_cutscene: bool,
    ) -> MenuAction {
        let pressed = buttons & !self.prev_buttons;
        self.prev_buttons = buttons;

        if self.status_ticks > 0 {
            self.status_ticks -= 1;
        }

        // In gameplay: Start skips active cutscene OR opens Pause Menu (Step 9.1!)
        if self.screen == MenuScreen::None {
            if (pressed & btn::START) != 0 {
                if in_cutscene {
                    return MenuAction::SkipCutscene;
                }
                self.screen = MenuScreen::PauseMenu;
                self.cursor = 0;
                return MenuAction::Stay;
            }
            return MenuAction::Stay;
        }

        // Interactive remap capture mode (Step 9.4)
        if let Some(target_action) = self.awaiting_remap {
            if pressed != 0 {
                // Pick the newly pressed button mask
                let new_bind = Binding {
                    primary: pressed,
                    secondary: 0,
                    trigger: controls.table.bindings[target_action as usize].trigger,
                };
                self.awaiting_remap = None;
                match controls.table.remap(target_action, new_bind) {
                    Ok(Some(swapped)) => self.set_swap_status(target_action, swapped),
                    Ok(None) => self.set_status("BINDING UPDATED"),
                    Err(RemapError::StartProtected) => self.set_status("START IS PROTECTED"),
                    Err(RemapError::SystemButtonForbidden) => self.set_status("SYSTEM BUTTON FORBIDDEN"),
                    Err(RemapError::RequiredActionCannotUnbind) => self.set_status("ACTION REQUIRED"),
                }
            }
            return MenuAction::Stay;
        }

        let rows = self.row_count().max(1);
        if (pressed & btn::UP) != 0 {
            self.cursor = if self.cursor == 0 { rows - 1 } else { self.cursor - 1 };
        } else if (pressed & btn::DOWN) != 0 {
            self.cursor = (self.cursor + 1) % rows;
        }

        let confirm = (pressed & (btn::CROSS | btn::START)) != 0;
        let back = (pressed & btn::CIRCLE) != 0;
        let left = (pressed & btn::LEFT) != 0;
        let right = (pressed & btn::RIGHT) != 0;

        match self.screen {
            MenuScreen::MainMenu => {
                if confirm {
                    match self.cursor {
                        0 => {
                            self.screen = MenuScreen::None;
                            return MenuAction::StartMission(0);
                        }
                        1 => {
                            self.return_screen = MenuScreen::MainMenu;
                            self.screen = MenuScreen::MissionSelect;
                            self.cursor = 0;
                        }
                        2 => {
                            self.return_screen = MenuScreen::MainMenu;
                            self.screen = MenuScreen::ControlsMenu;
                            self.cursor = 0;
                        }
                        3 => {
                            if self.has_checkpoint {
                                self.screen = MenuScreen::None;
                                return MenuAction::LoadCheckpoint;
                            } else {
                                self.set_status("NO CHECKPOINT SAVED");
                            }
                        }
                        _ => return MenuAction::ExitGame,
                    }
                }
            }
            MenuScreen::MissionSelect => {
                if back {
                    self.screen = self.return_screen;
                    self.cursor = 0;
                } else if confirm {
                    let cnt = self.installed_count();
                    if self.cursor < cnt {
                        if let Some(mid) = self.mission_id_at_row(self.cursor) {
                            self.active_mission_id = mid;
                            self.screen = MenuScreen::None;
                            return MenuAction::StartMission(mid);
                        }
                    } else {
                        self.screen = self.return_screen;
                        self.cursor = 0;
                    }
                }
            }
            MenuScreen::PauseMenu => {
                if back || (pressed & btn::START) != 0 {
                    self.screen = MenuScreen::None;
                    return MenuAction::ResumeGame;
                }
                if confirm {
                    match self.cursor {
                        0 => {
                            self.screen = MenuScreen::None;
                            return MenuAction::ResumeGame;
                        }
                        1 => {
                            self.has_checkpoint = true;
                            self.set_status("CHECKPOINT SAVED");
                            self.screen = MenuScreen::None;
                            return MenuAction::SaveCheckpoint;
                        }
                        2 => {
                            if self.has_checkpoint {
                                self.screen = MenuScreen::None;
                                return MenuAction::LoadCheckpoint;
                            } else {
                                self.set_status("NO CHECKPOINT SAVED");
                            }
                        }
                        3 => {
                            self.return_screen = MenuScreen::PauseMenu;
                            self.screen = MenuScreen::ControlsMenu;
                            self.cursor = 0;
                        }
                        4 => {
                            self.return_screen = MenuScreen::PauseMenu;
                            self.screen = MenuScreen::MissionSelect;
                            self.cursor = 0;
                        }
                        _ => {
                            self.screen = MenuScreen::MainMenu;
                            self.cursor = 0;
                        }
                    }
                }
            }
            MenuScreen::ControlsMenu => {
                if back {
                    self.screen = self.return_screen;
                    self.cursor = 0;
                    return MenuAction::SaveControls;
                }
                match self.cursor {
                    0 => {
                        // Preset cycle (Step 9.6)
                        if left || right || confirm {
                            let next = match (controls.preset, left) {
                                (ControlPreset::StickAims, false) => ControlPreset::StickMoves,
                                (ControlPreset::StickMoves, false) => ControlPreset::Southpaw,
                                (ControlPreset::Southpaw, false) => ControlPreset::StickAims,
                                (ControlPreset::StickAims, true) => ControlPreset::Southpaw,
                                (ControlPreset::StickMoves, true) => ControlPreset::StickAims,
                                (ControlPreset::Southpaw, true) => ControlPreset::StickMoves,
                            };
                            controls.apply_preset(next);
                            self.set_status("PRESET UPDATED");
                        }
                    }
                    1 => {
                        // Aim Assist (Step 9.5: Off / Original / PSP)
                        if left || right || confirm {
                            let cur = controls.aim_assist as u8;
                            let next = if left { (cur + 2) % 3 } else { (cur + 1) % 3 };
                            controls.aim_assist = AimAssistMode::from_u8(next);
                        }
                    }
                    2 => {
                        // Look Sensitivity 1..=10 (Step 9.7)
                        if left && controls.sensitivity > 1 {
                            controls.sensitivity -= 1;
                        } else if (right || confirm) && controls.sensitivity < 10 {
                            controls.sensitivity += 1;
                        }
                    }
                    3 => {
                        // Invert Look Y (Step 9.8)
                        if left || right || confirm {
                            controls.invert_y = !controls.invert_y;
                        }
                    }
                    4 => {
                        // Crouch Hold / Toggle (Step 9.4)
                        if left || right || confirm {
                            controls.table.crouch_toggle = !controls.table.crouch_toggle;
                        }
                    }
                    5..=14 => {
                        // 10 Remappable Actions (Step 9.4)
                        if confirm {
                            self.awaiting_remap = Some(REMAPPABLE_ACTIONS[self.cursor - 5]);
                            self.set_status("PRESS NEW BUTTON...");
                        }
                    }
                    15 => {
                        // Reset to chosen preset
                        if confirm {
                            controls.apply_preset(controls.preset);
                            self.set_status("RESET TO PRESET");
                        }
                    }
                    _ => {
                        // Save & Back
                        if confirm {
                            self.screen = self.return_screen;
                            self.cursor = 0;
                            self.set_status("CONTROLS SAVED");
                            return MenuAction::SaveControls;
                        }
                    }
                }
            }
            MenuScreen::None => {}
        }
        MenuAction::Stay
    }
}

#[cfg(test)]
mod phase9_menu_tests {
    use super::*;

    fn tap(m: &mut MenuState, c: &mut ControlsConfig, b: u32, in_cutscene: bool) -> MenuAction {
        let a = m.update(b, c, in_cutscene);
        let _ = m.update(0, c, in_cutscene);
        a
    }

    #[test]
    fn step_9_1_all_screens_navigate_and_start_pauses_or_skips_cutscene() {
        let mut cfg = ControlsConfig::default_config();
        let mut m = MenuState::new(MenuScreen::MainMenu, 0b11, false); // a10 & a30 installed

        // Open Mission Select -> pick Halo (a30)
        tap(&mut m, &mut cfg, btn::DOWN, false);
        tap(&mut m, &mut cfg, btn::CROSS, false);
        assert_eq!(m.screen, MenuScreen::MissionSelect);
        tap(&mut m, &mut cfg, btn::DOWN, false);
        let act = tap(&mut m, &mut cfg, btn::CROSS, false);
        assert_eq!(act, MenuAction::StartMission(1));
        assert_eq!(m.screen, MenuScreen::None);

        // Start skips cutscene when in cutscene
        assert_eq!(tap(&mut m, &mut cfg, btn::START, true), MenuAction::SkipCutscene);
        assert_eq!(m.screen, MenuScreen::None);

        // Start opens PauseMenu in normal gameplay
        assert_eq!(tap(&mut m, &mut cfg, btn::START, false), MenuAction::Stay);
        assert_eq!(m.screen, MenuScreen::PauseMenu);

        // Open ControlsMenu from PauseMenu and go back -> saves controls!
        tap(&mut m, &mut cfg, btn::DOWN, false);
        tap(&mut m, &mut cfg, btn::DOWN, false);
        tap(&mut m, &mut cfg, btn::DOWN, false);
        tap(&mut m, &mut cfg, btn::CROSS, false);
        assert_eq!(m.screen, MenuScreen::ControlsMenu);
        assert_eq!(tap(&mut m, &mut cfg, btn::CIRCLE, false), MenuAction::SaveControls);
        assert_eq!(m.screen, MenuScreen::PauseMenu);
    }

    #[test]
    fn step_9_4_to_9_8_controls_screen_settings_remap_swap_and_start_protection() {
        let mut cfg = ControlsConfig::default_config();
        let mut m = MenuState::new(MenuScreen::ControlsMenu, 0b11, false);

        // Row 0: Preset -> StickMoves
        tap(&mut m, &mut cfg, btn::RIGHT, false);
        assert_eq!(cfg.preset, ControlPreset::StickMoves);
        tap(&mut m, &mut cfg, btn::LEFT, false);
        assert_eq!(cfg.preset, ControlPreset::StickAims);

        // Row 1: Aim Assist -> Off
        tap(&mut m, &mut cfg, btn::DOWN, false);
        tap(&mut m, &mut cfg, btn::RIGHT, false);
        assert_eq!(cfg.aim_assist, AimAssistMode::Off);

        // Row 2: Sensitivity -> 6
        tap(&mut m, &mut cfg, btn::DOWN, false);
        tap(&mut m, &mut cfg, btn::RIGHT, false);
        assert_eq!(cfg.sensitivity, 6);

        // Row 3: Invert Y -> true
        tap(&mut m, &mut cfg, btn::DOWN, false);
        tap(&mut m, &mut cfg, btn::CROSS, false);
        assert!(cfg.invert_y);

        // Row 4: Crouch Toggle -> true
        tap(&mut m, &mut cfg, btn::DOWN, false);
        tap(&mut m, &mut cfg, btn::CROSS, false);
        assert!(cfg.table.crouch_toggle);

        // Row 8: Jump (cursor 5+3=8) -> try binding START (must fail!)
        for _ in 0..4 { tap(&mut m, &mut cfg, btn::DOWN, false); }
        tap(&mut m, &mut cfg, btn::CROSS, false);
        assert_eq!(m.awaiting_remap, Some(Action::Jump));
        tap(&mut m, &mut cfg, btn::START, false);
        assert_eq!(m.status_str(), "START IS PROTECTED");

        // Now bind Jump to CIRCLE (valid swap or bind!)
        tap(&mut m, &mut cfg, btn::CROSS, false);
        tap(&mut m, &mut cfg, btn::CIRCLE, false);
        assert_eq!(cfg.table.bindings[Action::Jump as usize].primary, btn::CIRCLE);
    }
}
