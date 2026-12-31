//! Phase 9 & 10A `halo-menu` crate (`#![no_std]`, zero `alloc`, compiled with `opt-level = "s"`).
//!
//! Covers Main Menu, Extensible 10-Mission Select (auto-detects installed `packs/<code>/bsp0.hpak`),
//! Authentic Difficulty Select (`Easy / Normal / Heroic / Legendary` with Bungie shields),
//! Pause Menu (Start pauses in play, skips cutscenes during cutscenes), Controls & Settings
//! screen, and authentic Bungie UI navigation SFX hints (`Cursor / Forward / Back / Error`).

#![no_std]

pub mod lobby;
mod text;
pub use text::TextField;

use halo_sim::controls::{
    action_name, btn, Action, AimAssistMode, Binding, ControlPreset, ControlsConfig, RemapError,
};
use pack_format::campaign::{
    Difficulty, MpMatchConfig, MpMode, PlayerProfile, CAMPAIGN_MISSIONS, CAMPAIGN_MISSION_COUNT,
    FIREFIGHT_HALO_MISSION_ID, FIREFIGHT_SPARK_MISSION_ID, MP_COLOR_COUNT, PROFILE_NAME_PRESETS,
};

/// Number of standalone Firefight arenas selectable from `MenuScreen::FirefightSelect`.
pub const FIREFIGHT_MAP_COUNT: usize = 2;

/// Row indices on `MenuScreen::FirefightSelect` (vertical map list + BACK, matching `MultiplayerSelect`).
/// Rows `0..FIREFIGHT_MAP_COUNT` correspond directly to `FIREFIGHT_MAPS[row]`.
pub const FIREFIGHT_ROW_BACK: usize = FIREFIGHT_MAP_COUNT;
pub const FIREFIGHT_ROW_COUNT: usize = FIREFIGHT_MAP_COUNT + 1;

/// Static metadata for one Firefight arena, consumed by `MenuScreen::FirefightSelect` and `halo-psp`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FirefightMapEntry {
    /// Canonical `pack_format::campaign` mission ID (`FIREFIGHT_HALO_MISSION_ID` / `FIREFIGHT_SPARK_MISSION_ID`).
    pub mission_id: u8,
    /// Campaign mission ID whose Bungie `sp_levels` thumbnail (`UiSpriteId::mission_thumb`) previews this arena.
    pub preview_thumb_id: u8,
    /// Pack folder code (`"ff_halo"` / `"ff_spark"`).
    pub code: &'static str,
    /// Short display title for list & card header (`"HALO"` / `"343 GUILTY SPARK"`).
    pub title: &'static str,
    /// Enemy faction badge (`"COVENANT"` / `"THE FLOOD"`).
    pub faction: &'static str,
    /// Subtitle shown on pause & map card headers.
    pub subtitle: &'static str,
    /// Pre-wrapped concise description lines (`<= 30` chars each) guaranteed to fit 480x272 cleanly.
    pub desc_lines: [&'static str; 3],
    /// Concise status message (`<= 48` chars) shown when attempting to start an uninstalled pack.
    pub missing_status: &'static str,
}

/// Ordered catalog of Firefight arenas presented on `MenuScreen::FirefightSelect`.
pub const FIREFIGHT_MAPS: [FirefightMapEntry; FIREFIGHT_MAP_COUNT] = [
    FirefightMapEntry {
        mission_id: FIREFIGHT_HALO_MISSION_ID,
        preview_thumb_id: 1, // a30 (Halo)
        code: "ff_halo",
        title: "HALO",
        faction: "COVENANT",
        subtitle: "COVENANT SURVIVAL HOLDOUT",
        desc_lines: [
            "Hold the Forerunner cliffside",
            "against escalating Covenant",
            "Spirit dropship waves.",
        ],
        missing_status: "FF_HALO NOT INSTALLED - RUN INSTALLER",
    },
    FirefightMapEntry {
        mission_id: FIREFIGHT_SPARK_MISSION_ID,
        preview_thumb_id: 5, // c10 (343 Guilty Spark)
        code: "ff_spark",
        title: "343 GUILTY SPARK",
        faction: "THE FLOOD",
        subtitle: "FLOOD SWAMP SURVIVAL",
        desc_lines: [
            "Survive relentless Flood",
            "swarms emerging from the",
            "mist-choked swamp zone.",
        ],
        missing_status: "FF_SPARK NOT INSTALLED - RUN INSTALLER",
    },
];

/// Lock single-player Campaign UI on `main` for the multiplayer beta test.
/// Campaign development continues unlocked on the `campaign-dev` branch.
pub const CAMPAIGN_LOCKED: bool = true;

/// Tilted pulsing title-screen splash banner shown beside the `HALO HANDHELD` logo.
pub const MAIN_MENU_SPLASH_TEXT: &str = "Open Multiplayer Beta!";

/// Compute the main-menu splash animation `(bounce_01, glint_pos)` for 30 Hz `frame_idx`.
/// - `bounce_01` in `[0.0, 1.0]`: Minecraft-style rhythmic bounce (`1 - |sin(w*t)|`, crisp pop at peak).
/// - `glint_pos` in `[-0.35, 1.35]`: periodic left-to-right metallic sheen sweep across the letters.
pub fn splash_pulse_state(frame_idx: u32) -> (f32, f32) {
    let t = (frame_idx as f32) * (1.0 / 30.0);
    let (s, _) = halo_sim::sim_sin_cos(t * 4.4);
    let bounce = (1.0 - s.abs()).clamp(0.0, 1.0);
    // 108-frame (~3.6s) glint cycle: active sweep during first 45 frames, quiet rest for the remainder
    let cycle = (frame_idx % 108) as f32;
    let glint = if cycle < 45.0 {
        -0.30 + (cycle / 45.0) * 1.60
    } else {
        -1.0
    };
    (bounce, glint)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProfilePage { Options, Stats, Armor }

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProfileField {
    Callsign, ServiceTag, Primary, Helmet, Visor, Emblem, LeftPad, RightPad, Chest,
    Secondary, Detail, Stats, Save, Customize,
}

impl ProfilePage {
    pub fn fields(self) -> &'static [ProfileField] {
        use ProfileField::*;
        match self {
            Self::Options => &[Callsign, ServiceTag, Stats, Customize],
            Self::Stats => &[],
            Self::Armor if pack_format::campaign::CUSTOM_CHESTS_ENABLED =>
                &[Primary, Helmet, Visor, Emblem, LeftPad, RightPad, Chest, Secondary, Detail, Save],
            Self::Armor =>
                &[Primary, Helmet, Visor, Emblem, LeftPad, RightPad, Secondary, Detail, Save],
        }
    }
}

/// Preset Quick Chat callouts under `Start → Quick Chat` (Phase 6).
pub const QUICK_CHAT_MESSAGES: [&str; 6] = [
    "NEED BACKUP",
    "FOLLOW ME",
    "DEFEND HERE",
    "ENEMY SPOTTED",
    "GOOD GAME",
    "THANKS",
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MenuScreen {
    None,
    MainMenu,
    MissionSelect,
    MultiplayerHome,
    DedicatedServer,
    PlayerProfile,
    AdHocLobby,
    MultiplayerSelect,
    MultiplayerSetup,
    FirefightSelect,
    DifficultySelect,
    PauseMenu,
    ControlsMenu,
    ControlsSubmenu,
    Scoreboard,
    QuickChat,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MenuSfx {
    None,
    Cursor,
    Forward,
    Back,
    Error,
    Countdown,
    CountdownGo,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MenuAction {
    Stay,
    ResumeGame,
    SkipCutscene,
    StartMission(u8, Difficulty),
    StartFirefight(u8, Difficulty),
    SaveCheckpoint,
    LoadCheckpoint,
    SaveControls,
    QuickChat(u8),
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

/// Settings hub rows:
/// 0: Controls | 1: Wi-Fi Profile | 2: Debug Metrics Overlay & Log | 3: Save & Back
pub const SETTINGS_ROW_COUNT: usize = 4;

/// Controls submenu rows:
/// 0: Preset | 1: Aim Assist | 2: Sensitivity | 3: Invert Y | 4: Crouch Mode |
/// 5..14: 10 Remappable Actions | 15: Reset to Preset | 16: Save & Back
pub const CONTROLS_ROW_COUNT: usize = 5 + REMAPPABLE_ACTIONS.len() + 2;

/// Shared directional repeat and button edges. Each screen owner chooses
/// which of these edges are confirmations.
struct MenuPad {
    prev_buttons: u32,
    nav_hold_dir: u32,
    nav_hold_ticks: u16,
}

impl MenuPad {
    const fn new() -> Self {
        Self { prev_buttons: 0, nav_hold_dir: 0, nav_hold_ticks: 0 }
    }

    fn pressed(&mut self, buttons: u32, lx: u8, ly: u8, navigation: bool) -> u32 {
        // Combine D-pad with PSP analog stick (deadzone < 72 / > 184) when a menu is open
        let mut eff_buttons = buttons;
        if navigation {
            if ly < 72 {
                eff_buttons |= btn::UP;
            } else if ly > 184 {
                eff_buttons |= btn::DOWN;
            }
            if lx < 72 {
                eff_buttons |= btn::LEFT;
            } else if lx > 184 {
                eff_buttons |= btn::RIGHT;
            }
        }
        let mut pressed = eff_buttons & !self.prev_buttons;
        self.prev_buttons = eff_buttons;

        // Smooth held-direction auto-repeat (initial 12 ticks = 0.4s, then every 4 ticks)
        let nav_mask = eff_buttons & (btn::UP | btn::DOWN | btn::LEFT | btn::RIGHT);
        if navigation && nav_mask != 0 {
            if nav_mask == self.nav_hold_dir {
                self.nav_hold_ticks = self.nav_hold_ticks.saturating_add(1);
                if self.nav_hold_ticks >= 12 && (self.nav_hold_ticks - 12) % 4 == 0 {
                    pressed |= nav_mask;
                }
            } else {
                self.nav_hold_dir = nav_mask;
                self.nav_hold_ticks = 0;
            }
        } else {
            self.nav_hold_dir = 0;
            self.nav_hold_ticks = 0;
        }
        pressed
    }
}

pub struct MenuState {
    pub screen: MenuScreen,
    pub return_screen: MenuScreen,
    pub difficulty_return_screen: MenuScreen,
    pub cursor: usize,
    /// Bitmask of missions (`1 << id`) whose cooked packs exist on `ms0:`.
    pub installed_missions_mask: u32,
    pub active_mission_id: u8,
    pub pending_mission_id: u8,
    pub pending_firefight: bool,
    pub firefight_map_idx: usize,
    pub selected_difficulty: Difficulty,
    pub mp_config: MpMatchConfig,
    pub profile: PlayerProfile,
    pub emblem: u8,
    text_request: Option<TextField>,
    pub profile_dirty: bool,
    pub career: pack_format::campaign::CareerStats,
    pub career_dirty: bool,
    pub profile_page: ProfilePage,
    pub has_checkpoint: bool,
    pub campaign_locked: bool,
    pub awaiting_remap: Option<Action>,
    pub last_sfx: MenuSfx,
    pub status_buf: [u8; 48],
    pub status_len: usize,
    pub status_ticks: u16,
    pub server: lobby::server::Server,
    pad: MenuPad,
    network: Option<lobby::network::Display>,
    room: Option<(lobby::Lobby, lobby::input::Controller)>,
}

impl MenuState {
    pub const fn new(
        start_screen: MenuScreen,
        installed_missions_mask: u32,
        has_checkpoint: bool,
    ) -> Self {
        Self {
            screen: start_screen,
            return_screen: MenuScreen::MainMenu,
            difficulty_return_screen: MenuScreen::MainMenu,
            cursor: if matches!(start_screen, MenuScreen::MainMenu) && CAMPAIGN_LOCKED {
                2
            } else {
                0
            },
            installed_missions_mask,
            active_mission_id: 0,
            pending_mission_id: 0,
            pending_firefight: false,
            firefight_map_idx: 0,
            selected_difficulty: Difficulty::Normal,
            mp_config: MpMatchConfig::DEFAULT,
            profile: PlayerProfile::DEFAULT,
            emblem: 0,
            text_request: None,
            profile_dirty: false,
            career: pack_format::campaign::CareerStats::ZERO,
            career_dirty: false,
            profile_page: ProfilePage::Options,
            has_checkpoint,
            campaign_locked: CAMPAIGN_LOCKED,
            awaiting_remap: None,
            last_sfx: MenuSfx::None,
            status_buf: [0; 48],
            status_len: 0,
            status_ticks: 0,
            pad: MenuPad::new(),
            server: lobby::server::Server::DEFAULT,
            network: None,
            room: None,
        }
    }

    pub fn set_profile(&mut self, profile: PlayerProfile) {
        self.profile = profile;
        self.mp_config.player_helmet = profile.helmet;
        self.mp_config.player_visor = profile.visor_color;
        self.mp_config.player_armor = profile.armor;
    }

    pub fn lobby(&self) -> Option<&lobby::Lobby> {
        self.room.as_ref().map(|(r, _)| r)
    }

    pub fn lobby_mut(&mut self) -> Option<&mut lobby::Lobby> {
        self.room.as_mut().map(|(r, _)| r)
    }

    pub fn is_open(&self) -> bool {
        self.screen != MenuScreen::None
    }

    /// True when showing the Frontend Title Shell (Main Menu, Mission Select, Difficulty Select,
    /// or Controls opened from Main Menu) where the 3D Halo Ringworld & title theme are active.
    pub fn is_frontend(&self) -> bool {
        match self.screen {
            MenuScreen::MainMenu
            | MenuScreen::DedicatedServer
            | MenuScreen::MultiplayerHome
            | MenuScreen::PlayerProfile
            | MenuScreen::AdHocLobby
            | MenuScreen::MultiplayerSelect
            | MenuScreen::MultiplayerSetup
            | MenuScreen::FirefightSelect
            | MenuScreen::DifficultySelect => true,
            MenuScreen::MissionSelect | MenuScreen::ControlsMenu | MenuScreen::ControlsSubmenu => {
                self.return_screen != MenuScreen::PauseMenu
            }
            MenuScreen::None | MenuScreen::PauseMenu | MenuScreen::Scoreboard | MenuScreen::QuickChat => false,
        }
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

    pub fn launch_error(&mut self, reason: &str) {
        self.screen = MenuScreen::MainMenu;
        self.return_screen = MenuScreen::MainMenu;
        self.cursor = 0;
        self.last_sfx = MenuSfx::Error;
        self.set_status(reason);
    }

    pub fn installed_count(&self) -> usize {
        let mut c = 0;
        for i in 0..CAMPAIGN_MISSION_COUNT {
            if MpMatchConfig::is_campaign_mission(CAMPAIGN_MISSIONS[i].id)
                && (self.installed_missions_mask & (1u32 << i)) != 0
            {
                c += 1;
            }
        }
        c
    }

    /// Map a MissionSelect cursor row (`0..installed_count`) to its canonical `MissionDef::id`.
    pub fn mission_id_at_row(&self, row: usize) -> Option<u8> {
        let mut r = 0usize;
        for i in 0..CAMPAIGN_MISSION_COUNT {
            if MpMatchConfig::is_campaign_mission(CAMPAIGN_MISSIONS[i].id)
                && (self.installed_missions_mask & (1u32 << i)) != 0
            {
                if r == row {
                    return Some(CAMPAIGN_MISSIONS[i].id);
                }
                r += 1;
            }
        }
        None
    }

    /// Ordered catalog of standalone Firefight arenas.
    pub const fn firefight_maps() -> &'static [FirefightMapEntry; FIREFIGHT_MAP_COUNT] {
        &FIREFIGHT_MAPS
    }

    /// Look up Firefight arena metadata by canonical `mission_id`.
    pub const fn firefight_map_by_id(mission_id: u8) -> Option<&'static FirefightMapEntry> {
        let mut i = 0;
        while i < FIREFIGHT_MAP_COUNT {
            if FIREFIGHT_MAPS[i].mission_id == mission_id {
                return Some(&FIREFIGHT_MAPS[i]);
            }
            i += 1;
        }
        None
    }

    /// Currently selected Firefight arena on `MenuScreen::FirefightSelect`.
    pub const fn selected_firefight_map(&self) -> &'static FirefightMapEntry {
        &FIREFIGHT_MAPS[self.firefight_map_idx % FIREFIGHT_MAP_COUNT]
    }

    /// Active Firefight arena metadata when paused or playing Firefight.
    pub const fn active_firefight_map(&self) -> Option<&'static FirefightMapEntry> {
        Self::firefight_map_by_id(self.active_mission_id)
    }

    /// Whether the Firefight arena at `idx` (`0..FIREFIGHT_MAP_COUNT`) is installed on `ms0:`.
    pub const fn is_firefight_map_installed(&self, idx: usize) -> bool {
        let mid = FIREFIGHT_MAPS[idx % FIREFIGHT_MAP_COUNT].mission_id;
        (self.installed_missions_mask & (1u32 << mid)) != 0
    }

    /// Whether the currently selected Firefight arena is installed.
    pub const fn is_selected_firefight_installed(&self) -> bool {
        self.is_firefight_map_installed(self.firefight_map_idx)
    }

    /// Whether at least one Firefight arena pack is installed.
    pub const fn has_any_firefight_installed(&self) -> bool {
        let mut i = 0;
        while i < FIREFIGHT_MAP_COUNT {
            if (self.installed_missions_mask & (1u32 << FIREFIGHT_MAPS[i].mission_id)) != 0 {
                return true;
            }
            i += 1;
        }
        false
    }

    /// Canonical Firefight mission ID to relaunch on Game Over `[X] PLAY AGAIN`.
    pub const fn firefight_replay_mission_id(&self) -> u8 {
        if MpMatchConfig::is_firefight_mission(self.active_mission_id) {
            self.active_mission_id
        } else {
            self.selected_firefight_map().mission_id
        }
    }

    pub fn row_count(&self) -> usize {
        match self.screen {
            MenuScreen::None => 0,
            MenuScreen::MainMenu => 7,
            MenuScreen::MissionSelect => self.installed_count() + 1, // + BACK
            MenuScreen::MultiplayerHome => 6,
            MenuScreen::DedicatedServer => 3,
            MenuScreen::PlayerProfile => self.profile_page.fields().len(),
            MenuScreen::AdHocLobby => self.room.as_ref().map_or(0, |(_, c)| c.rows().len()),
            MenuScreen::MultiplayerSelect => 8,                      // Blood Gulch, Battle Creek, Hang 'Em High, Chill Out, Wizard, Damnation, Sidewinder, BACK
            MenuScreen::MultiplayerSetup => 12,                      // Mode, Variant, Score, Diff, T1 Bots, T2 Bots, Your Team, T1 Col, T2 Col, Friendly Fire, Start, Back
            MenuScreen::FirefightSelect => FIREFIGHT_ROW_COUNT,      // HALO, 343 GUILTY SPARK, BACK
            MenuScreen::DifficultySelect => 5,                       // 4 difficulties + BACK
            MenuScreen::PauseMenu => {
                if MpMatchConfig::is_firefight_mission(self.active_mission_id) {
                    4
                } else if MpMatchConfig::is_mp_mission(self.active_mission_id) {
                    6
                } else {
                    7
                }
            }
            MenuScreen::ControlsMenu => SETTINGS_ROW_COUNT,
            MenuScreen::ControlsSubmenu => CONTROLS_ROW_COUNT,
            MenuScreen::Scoreboard => 1,
            MenuScreen::QuickChat => QUICK_CHAT_MESSAGES.len() + 1,
        }
    }

    /// Step menu state machine for one 30 Hz tick using raw PSP pad buttons (neutral analog stick).
    pub fn update(
        &mut self,
        buttons: u32,
        controls: &mut ControlsConfig,
        in_cutscene: bool,
    ) -> MenuAction {
        self.update_with_stick(buttons, 128, 128, controls, in_cutscene)
    }

    /// Step menu state machine for one 30 Hz tick using BOTH D-pad buttons AND PSP analog stick
    /// (`lx`, `ly` in `0..=255`, center `128`) so Arrow keys, Analog Stick, and D-pad all work cleanly.
    pub fn update_with_stick(
        &mut self,
        buttons: u32,
        lx: u8,
        ly: u8,
        controls: &mut ControlsConfig,
        in_cutscene: bool,
    ) -> MenuAction {
        let navigation = self.screen != MenuScreen::None && self.awaiting_remap.is_none();
        let pressed = self.pad.pressed(buttons, lx, ly, navigation);
        self.last_sfx = MenuSfx::None;

        if self.text_request.is_some() {
            return MenuAction::Stay;
        }
        if self.status_ticks > 0 {
            self.status_ticks -= 1;
        }

        if self.screen == MenuScreen::DedicatedServer {
            self.server_input(pressed);
            return MenuAction::Stay;
        }

        // Keep the outer edge detector current while the lobby owns focus,
        // otherwise a held confirmation can reopen the lobby on exit.
        if self.screen == MenuScreen::AdHocLobby {
            if let Some(display) = &mut self.network {
                if display.capture(pressed) { return MenuAction::Stay; }
            }
            self.update_lobby(pack_format::InputTick { buttons, lx, ly, _pad: [0; 2] });
            return MenuAction::Stay;
        }

        // In gameplay: Start (or R / PC Enter) skips active cutscene; Start opens Pause Menu (Step 9.1!)
        if self.screen == MenuScreen::None {
            if in_cutscene && (pressed & (btn::START | btn::R)) != 0 {
                return MenuAction::SkipCutscene;
            }
            if (pressed & btn::START) != 0 {
                self.screen = MenuScreen::PauseMenu;
                self.cursor = 0;
                self.last_sfx = MenuSfx::Forward;
                return MenuAction::Stay;
            }
            return MenuAction::Stay;
        }

        // Interactive remap capture mode (Step 9.4)
        if let Some(target_action) = self.awaiting_remap {
            if pressed != 0 {
                let new_bind = Binding {
                    primary: pressed,
                    secondary: 0,
                    trigger: controls.table.bindings[target_action as usize].trigger,
                };
                self.awaiting_remap = None;
                match controls.table.remap(target_action, new_bind) {
                    Ok(Some(swapped)) => {
                        self.set_swap_status(target_action, swapped);
                        self.last_sfx = MenuSfx::Forward;
                    }
                    Ok(None) => {
                        self.set_status("BINDING UPDATED");
                        self.last_sfx = MenuSfx::Forward;
                    }
                    Err(RemapError::StartProtected) => {
                        self.set_status("START IS PROTECTED");
                        self.last_sfx = MenuSfx::Error;
                    }
                    Err(RemapError::SystemButtonForbidden) => {
                        self.set_status("SYSTEM BUTTON FORBIDDEN");
                        self.last_sfx = MenuSfx::Error;
                    }
                    Err(RemapError::RequiredActionCannotUnbind) => {
                        self.set_status("ACTION REQUIRED");
                        self.last_sfx = MenuSfx::Error;
                    }
                }
            }
            return MenuAction::Stay;
        }

        let rows = self.row_count().max(1);
        let in_profile_stats = self.screen == MenuScreen::PlayerProfile && self.profile_page == ProfilePage::Stats;
        let skip_row = |row: usize| {
            self.screen == MenuScreen::MultiplayerSetup
                && ((!self.mp_config.mode.is_team() && matches!(row, 5..=9))
                    || (matches!(self.mp_config.mode, MpMode::CaptureTheFlag | MpMode::TeamOddball) && matches!(row, 7..=8)))
        };
        if !in_profile_stats {
            if (pressed & btn::UP) != 0 {
                for _ in 0..rows {
                    self.cursor = if self.cursor == 0 { rows - 1 } else { self.cursor - 1 };
                    if !skip_row(self.cursor) {
                        break;
                    }
                }
                self.last_sfx = MenuSfx::Cursor;
            } else if (pressed & btn::DOWN) != 0 {
                for _ in 0..rows {
                    self.cursor = (self.cursor + 1) % rows;
                    if !skip_row(self.cursor) {
                        break;
                    }
                }
                self.last_sfx = MenuSfx::Cursor;
            }
        }

        let confirm = (pressed & (btn::CROSS | btn::START | btn::R)) != 0;
        let back = (pressed & btn::CIRCLE) != 0;
        let left = (pressed & btn::LEFT) != 0;
        let right = (pressed & btn::RIGHT) != 0;

        match self.screen {
            MenuScreen::MainMenu => {
                if confirm {
                    match self.cursor {
                        0 => {
                            if self.campaign_locked {
                                self.set_status("CAMPAIGN LOCKED IN MP BETA");
                                self.last_sfx = MenuSfx::Error;
                                return MenuAction::Stay;
                            }
                            if self.installed_missions_mask & 1 == 0 {
                                self.launch_error("A10 PACK NOT INSTALLED");
                                return MenuAction::Stay;
                            }
                            self.pending_mission_id = 0;
                            self.pending_firefight = false;
                            self.difficulty_return_screen = MenuScreen::MainMenu;
                            self.screen = MenuScreen::DifficultySelect;
                            self.cursor = self.selected_difficulty as usize;
                            self.last_sfx = MenuSfx::Forward;
                        }
                        1 => {
                            if self.campaign_locked {
                                self.set_status("CAMPAIGN LOCKED IN MP BETA");
                                self.last_sfx = MenuSfx::Error;
                                return MenuAction::Stay;
                            }
                            self.return_screen = MenuScreen::MainMenu;
                            self.screen = MenuScreen::MissionSelect;
                            self.cursor = 0;
                            self.last_sfx = MenuSfx::Forward;
                        }
                        2 => {
                            self.return_screen = MenuScreen::MainMenu;
                            self.screen = MenuScreen::MultiplayerHome;
                            self.cursor = 0;
                            self.last_sfx = MenuSfx::Forward;
                        }
                        3 => {
                            if !self.is_firefight_map_installed(self.firefight_map_idx) {
                                for idx in 0..FIREFIGHT_MAP_COUNT {
                                    if self.is_firefight_map_installed(idx) {
                                        self.firefight_map_idx = idx;
                                        break;
                                    }
                                }
                            }
                            self.pending_mission_id = self.selected_firefight_map().mission_id;
                            self.pending_firefight = true;
                            self.return_screen = MenuScreen::MainMenu;
                            self.screen = MenuScreen::FirefightSelect;
                            self.cursor = self.firefight_map_idx;
                            self.status_ticks = 0;
                            self.last_sfx = MenuSfx::Forward;
                        }
                        4 => {
                            self.return_screen = MenuScreen::MainMenu;
                            self.screen = MenuScreen::ControlsMenu;
                            self.cursor = 0;
                            self.last_sfx = MenuSfx::Forward;
                        }
                        5 => {
                            if self.campaign_locked {
                                self.set_status("CAMPAIGN LOCKED IN MP BETA");
                                self.last_sfx = MenuSfx::Error;
                                return MenuAction::Stay;
                            }
                            if self.has_checkpoint {
                                self.screen = MenuScreen::None;
                                self.last_sfx = MenuSfx::Forward;
                                return MenuAction::LoadCheckpoint;
                            } else {
                                self.set_status("NO CHECKPOINT SAVED");
                                self.last_sfx = MenuSfx::Error;
                            }
                        }
                        _ => {
                            self.last_sfx = MenuSfx::Back;
                            return MenuAction::ExitGame;
                        }
                    }
                }
            }
            MenuScreen::MissionSelect => {
                if back {
                    self.screen = self.return_screen;
                    self.cursor = 0;
                    self.last_sfx = MenuSfx::Back;
                } else if confirm {
                    let cnt = self.installed_count();
                    if self.cursor < cnt {
                        if let Some(mid) = self.mission_id_at_row(self.cursor) {
                            self.pending_mission_id = mid;
                            self.pending_firefight = false;
                            self.difficulty_return_screen = MenuScreen::MissionSelect;
                            self.screen = MenuScreen::DifficultySelect;
                            self.cursor = self.selected_difficulty as usize;
                            self.last_sfx = MenuSfx::Forward;
                        }
                    } else {
                        self.screen = self.return_screen;
                        self.cursor = 0;
                        self.last_sfx = MenuSfx::Back;
                    }
                }
            }
            MenuScreen::DedicatedServer | MenuScreen::AdHocLobby => {} // handled before the generic menu cursor
            MenuScreen::MultiplayerHome => {
                if (pressed & btn::SQUARE) != 0 && self.server.browser.enabled && !back {
                    self.screen = MenuScreen::DedicatedServer;
                    self.cursor = 0;
                    self.open_quick_join();
                } else if confirm && self.cursor == 1 && !back {
                    self.screen = MenuScreen::DedicatedServer;
                    self.cursor = 0;
                    if self.server.browser.enabled {
                        self.open_browser();
                    } else {
                        self.last_sfx = MenuSfx::Forward;
                    }
                } else if back || (confirm && self.cursor == 5) {
                    self.screen = MenuScreen::MainMenu;
                    self.cursor = 2;
                    self.last_sfx = MenuSfx::Back;
                } else if confirm && self.cursor == 0 {
                    self.screen = MenuScreen::MultiplayerSelect;
                    self.cursor = 0;
                    self.last_sfx = MenuSfx::Forward;
                } else if confirm && self.cursor == 4 {
                    self.screen = MenuScreen::PlayerProfile;
                    self.cursor = 0;
                    self.profile_page = ProfilePage::Options;
                    self.last_sfx = MenuSfx::Forward;
                } else if pressed & btn::CROSS != 0 {
                    match self.cursor {
                        2 | 3 if self.network.is_some() => self.begin_network(self.cursor == 2),
                        2 => self.open_lobby(pack_format::InputTick { buttons, lx, ly, _pad: [0; 2] }),
                        3 => {
                            self.set_status("JOIN UNAVAILABLE - NETWORKING PENDING");
                            self.last_sfx = MenuSfx::Error;
                        }
                        _ => {}
                    }
                }
                if self.screen != MenuScreen::MultiplayerHome || self.last_sfx == MenuSfx::Cursor {
                    self.status_ticks = 0;
                }
            }
            MenuScreen::PlayerProfile => {
                use ProfileField::*;
                let field = self.profile_page.fields().get(self.cursor).copied();
                if self.profile_page == ProfilePage::Stats {
                    if back || confirm {
                        self.profile_page = ProfilePage::Options;
                        self.last_sfx = MenuSfx::Back;
                    }
                } else if back || (confirm && field == Some(Save)) {
                    if self.profile_page == ProfilePage::Armor {
                        self.profile_page = ProfilePage::Options;
                        self.cursor = ProfilePage::Options.fields().len() - 1; // Customize
                        self.set_status("");
                    } else {
                        self.screen = MenuScreen::MultiplayerHome;
                        self.cursor = 4;
                    }
                    self.last_sfx = MenuSfx::Back;
                } else if confirm && field == Some(Stats) {
                    self.profile_page = ProfilePage::Stats;
                    self.last_sfx = MenuSfx::Forward;
                } else if confirm && field == Some(Customize) {
                    self.profile_page = ProfilePage::Armor;
                    self.cursor = 0;
                    self.set_status("");
                    self.last_sfx = MenuSfx::Forward;
                } else if let Some(field) = field {
                    let delta: i32 = if right { 1 } else if left { -1 } else { 0 };
                    match field {
                        Callsign if confirm => {
                            self.request_text(TextField::PlayerName);
                        }
                        ServiceTag if confirm => {
                            self.request_text(TextField::ServiceTag);
                        }
                        ServiceTag if (pressed & btn::TRIANGLE) != 0 => {
                            if self.profile.service_tag_len() != 0 {
                                let next = self.profile.with_service_tag(b"");
                                self.set_profile(next);
                                self.profile_dirty = true;
                                self.set_status("SERVICE TAG CLEARED");
                            }
                            self.last_sfx = MenuSfx::Cursor;
                        }
                        Callsign if (pressed & btn::TRIANGLE) != 0 => {
                            let cur = self.profile.as_str();
                            let pi = PROFILE_NAME_PRESETS
                                .iter()
                                .position(|&p| p == cur)
                                .map_or(0, |i| (i + 1) % PROFILE_NAME_PRESETS.len());
                            let next = PlayerProfile::from_str_with_color(
                                PROFILE_NAME_PRESETS[pi],
                                self.profile.ffa_color,
                            )
                            .with_helmet(self.profile.helmet)
                            .with_visor(self.profile.visor_color)
                            .with_armor(self.profile.armor)
                            .with_service_tag(&self.profile.service_tag);
                            self.set_profile(next);
                            self.profile_dirty = true;
                            self.set_status("PRESET NAME APPLIED");
                            self.last_sfx = MenuSfx::Cursor;
                        }
                        Primary if delta != 0 || confirm => {
                            let step = if delta < 0 { -1 } else { 1 };
                            let c = ((self.profile.ffa_color as i32) + step).rem_euclid(MP_COLOR_COUNT as i32) as u8;
                            self.profile.ffa_color = c;
                            if !self.mp_config.mode.is_team() {
                                self.mp_config.team1_color = c;
                            }
                            self.profile_dirty = true;
                            self.set_status("FFA COLOR UPDATED");
                            self.last_sfx = MenuSfx::Cursor;
                        }
                        Helmet if delta != 0 || confirm => {
                            let step = if delta < 0 { -1 } else { 1 };
                            let hcnt = pack_format::campaign::HELMET_COUNT as i32;
                            let h = ((self.profile.helmet as i32) + step).rem_euclid(hcnt) as u8;
                            self.profile.helmet = h;
                            self.mp_config.player_helmet = h;
                            self.profile_dirty = true;
                            self.set_status("HELMET UPDATED");
                            self.last_sfx = MenuSfx::Cursor;
                        }
                        Visor if delta != 0 || confirm => {
                            let step = if delta < 0 { -1 } else { 1 };
                            let vcnt = pack_format::campaign::VISOR_COLOR_COUNT as i32;
                            let v = ((self.profile.visor_color as i32) + step).rem_euclid(vcnt) as u8;
                            self.profile.visor_color = v;
                            self.mp_config.player_visor = v;
                            self.profile_dirty = true;
                            self.set_status("VISOR COLOR UPDATED");
                            self.last_sfx = MenuSfx::Cursor;
                        }
                        Emblem if delta != 0 || confirm => {
                            let step = if delta < 0 { -1 } else { 1 };
                            let cnt = pack_format::campaign::PROFILE_EMBLEM_NAMES.len() as i32;
                            self.emblem = ((self.emblem as i32) + step).rem_euclid(cnt) as u8;
                            self.profile_dirty = true;
                            self.set_status("EMBLEM UPDATED");
                            self.last_sfx = MenuSfx::Cursor;
                        }
                        LeftPad | RightPad | Chest | Secondary | Detail if delta != 0 || confirm => {
                            use pack_format::campaign::{CHESTS, SHOULDERS};
                            let a = &mut self.profile.armor;
                            let (slot, count) = match field {
                                LeftPad => (&mut a.left, SHOULDERS.len()),
                                RightPad => (&mut a.right, SHOULDERS.len()),
                                Chest => (&mut a.chest, CHESTS.len()),
                                Secondary => (&mut a.secondary, MP_COLOR_COUNT + 1),
                                _ => (&mut a.detail, MP_COLOR_COUNT + 1),
                            };
                            *slot = (*slot as i32 + if delta < 0 { -1 } else { 1 }).rem_euclid(count as i32) as u8;
                            self.mp_config.player_armor = *a;
                            self.profile_dirty = true;
                            self.set_status("ARMOR UPDATED");
                            self.last_sfx = MenuSfx::Cursor;
                        }
                        _ => {}
                    }
                }
            }
            MenuScreen::MultiplayerSelect => {
                if back {
                    self.screen = MenuScreen::MultiplayerHome;
                    self.cursor = 0;
                    self.last_sfx = MenuSfx::Back;
                } else if confirm {
                    match self.cursor {
                        0..=6 => {
                            let mid = match self.cursor {
                                0 => pack_format::campaign::BLOOD_GULCH_MISSION_ID,
                                1 => pack_format::campaign::BATTLE_CREEK_MISSION_ID,
                                2 => pack_format::campaign::HANG_EM_HIGH_MISSION_ID,
                                3 => pack_format::campaign::CHILL_OUT_MISSION_ID,
                                4 => pack_format::campaign::WIZARD_MISSION_ID,
                                5 => pack_format::campaign::DAMNATION_MISSION_ID,
                                _ => pack_format::campaign::SIDEWINDER_MISSION_ID,
                            };
                            if (self.installed_missions_mask & (1u32 << mid)) != 0 {
                                self.pending_mission_id = mid;
                                if !self.mp_config.mode.is_team() {
                                    self.mp_config.team1_color = self.profile.ffa_color;
                                } else if matches!(self.mp_config.mode, MpMode::CaptureTheFlag | MpMode::TeamOddball) {
                                    self.mp_config.team1_color = 0; // Red
                                    self.mp_config.team2_color = 1; // Blue
                                }
                                self.screen = MenuScreen::MultiplayerSetup;
                                self.cursor = 10; // Highlight START MATCH while all options above are directly editable!
                                self.last_sfx = MenuSfx::Forward;
                            } else {
                                self.set_status("MAP PACK NOT INSTALLED");
                                self.last_sfx = MenuSfx::Error;
                            }
                        }
                        _ => {
                            self.screen = MenuScreen::MultiplayerHome;
                            self.cursor = 0;
                            self.last_sfx = MenuSfx::Back;
                        }
                    }
                }
            }
            MenuScreen::MultiplayerSetup => {
                if back {
                    self.screen = MenuScreen::MultiplayerSelect;
                    self.cursor = 0;
                    self.last_sfx = MenuSfx::Back;
                } else {
                    let delta: i32 = if right { 1 } else if left { -1 } else { 0 };
                    match self.cursor {
                        0 if delta != 0 || confirm => {
                            let was_team = self.mp_config.mode.is_team();
                            self.mp_config.mode = if delta < 0 {
                                self.mp_config.mode.prev()
                            } else {
                                self.mp_config.mode.next()
                            };
                            if !self.mp_config.mode.valid_score_limit(self.mp_config.score_limit) {
                                self.mp_config.score_limit = self.mp_config.mode.default_score_limit();
                            }
                            if !self.mp_config.mode.is_team() {
                                self.mp_config.team1_color = self.profile.ffa_color;
                            } else if matches!(self.mp_config.mode, MpMode::CaptureTheFlag | MpMode::TeamOddball) || !was_team {
                                // Restore Red (0) vs Blue (1) when entering CTF or leaving FFA/KotH so profile FFA color never leaks!
                                self.mp_config.team1_color = 0;
                                self.mp_config.team2_color = 1;
                            }
                            self.last_sfx = MenuSfx::Cursor;
                        }
                        1 if delta != 0 || confirm => {
                            self.mp_config.variant = if delta < 0 {
                                self.mp_config.variant.prev()
                            } else {
                                self.mp_config.variant.next()
                            };
                            self.last_sfx = MenuSfx::Cursor;
                        }
                        2 if delta != 0 || confirm => {
                            let step = if delta < 0 { -1 } else { 1 };
                            let opts = self.mp_config.mode.score_limits();
                            let cur = opts.iter().position(|&v| v == self.mp_config.score_limit).unwrap_or(0) as i32;
                            self.mp_config.score_limit = opts[(cur + step).rem_euclid(3) as usize];
                            self.last_sfx = MenuSfx::Cursor;
                        }
                        3 if delta != 0 || confirm => {
                            let step = if delta < 0 { -1 } else { 1 };
                            let d = ((self.selected_difficulty as i32) + step).rem_euclid(4) as u8;
                            self.selected_difficulty = Difficulty::from_u8(d);
                            self.last_sfx = MenuSfx::Cursor;
                        }
                        4 if delta != 0 => {
                            if !self.mp_config.mode.is_team() {
                                let total = (self.mp_config.team1_bots as i32
                                    + self.mp_config.team2_bots as i32
                                    + delta)
                                    .clamp(0, 16) as u8;
                                self.mp_config.team1_bots = total.div_ceil(2);
                                self.mp_config.team2_bots = total / 2;
                            } else {
                                self.mp_config.team1_bots = (self.mp_config.team1_bots as i32 + delta).clamp(0, 8) as u8;
                            }
                            self.last_sfx = MenuSfx::Cursor;
                        }
                        5 if self.mp_config.mode.is_team() && delta != 0 => {
                            self.mp_config.team2_bots = (self.mp_config.team2_bots as i32 + delta).clamp(0, 8) as u8;
                            self.last_sfx = MenuSfx::Cursor;
                        }
                        6 if self.mp_config.mode.is_team() && (delta != 0 || confirm) => {
                            self.mp_config.player_team ^= 1;
                            self.last_sfx = MenuSfx::Cursor;
                        }
                        7 if self.mp_config.mode == MpMode::TeamSlayer && (delta != 0 || confirm) => {
                            let step = if delta < 0 { -1 } else { 1 };
                            self.mp_config.team1_color = ((self.mp_config.team1_color as i32) + step).rem_euclid(MP_COLOR_COUNT as i32) as u8;
                            self.last_sfx = MenuSfx::Cursor;
                        }
                        8 if self.mp_config.mode == MpMode::TeamSlayer && (delta != 0 || confirm) => {
                            let step = if delta < 0 { -1 } else { 1 };
                            self.mp_config.team2_color = ((self.mp_config.team2_color as i32) + step).rem_euclid(MP_COLOR_COUNT as i32) as u8;
                            self.last_sfx = MenuSfx::Cursor;
                        }
                        9 if self.mp_config.mode.is_team() && (delta != 0 || confirm) => {
                            self.mp_config.friendly_fire = !self.mp_config.friendly_fire;
                            self.last_sfx = MenuSfx::Cursor;
                        }
                        10 if confirm => {
                            self.screen = MenuScreen::None;
                            self.last_sfx = MenuSfx::Forward;
                            return MenuAction::StartMission(self.pending_mission_id, self.selected_difficulty);
                        }
                        11 if confirm => {
                            self.screen = MenuScreen::MultiplayerSelect;
                            self.cursor = 0;
                            self.last_sfx = MenuSfx::Back;
                        }
                        _ => {}
                    }
                }
            }
            MenuScreen::FirefightSelect => {
                if self.cursor < FIREFIGHT_MAP_COUNT {
                    self.firefight_map_idx = self.cursor;
                    self.pending_mission_id = self.selected_firefight_map().mission_id;
                }
                if self.last_sfx == MenuSfx::Cursor {
                    self.status_ticks = 0;
                }
                if back {
                    self.pending_firefight = false;
                    self.screen = MenuScreen::MainMenu;
                    self.cursor = 3;
                    self.status_ticks = 0;
                    self.last_sfx = MenuSfx::Back;
                } else if confirm {
                    if self.cursor < FIREFIGHT_MAP_COUNT {
                        let entry = self.selected_firefight_map();
                        if self.is_firefight_map_installed(self.cursor) {
                            self.pending_mission_id = entry.mission_id;
                            self.pending_firefight = true;
                            self.difficulty_return_screen = MenuScreen::FirefightSelect;
                            self.screen = MenuScreen::DifficultySelect;
                            self.cursor = self.selected_difficulty as usize;
                            self.status_ticks = 0;
                            self.last_sfx = MenuSfx::Forward;
                        } else {
                            self.set_status(entry.missing_status);
                            self.last_sfx = MenuSfx::Error;
                        }
                    } else {
                        self.pending_firefight = false;
                        self.screen = MenuScreen::MainMenu;
                        self.cursor = 3;
                        self.status_ticks = 0;
                        self.last_sfx = MenuSfx::Back;
                    }
                }
            }
            MenuScreen::Scoreboard => {
                if back || confirm || (pressed & (btn::START | btn::SELECT)) != 0 {
                    self.screen = MenuScreen::PauseMenu;
                    self.cursor = 0;
                    self.last_sfx = MenuSfx::Back;
                }
            }
            MenuScreen::QuickChat => {
                if back || (pressed & btn::START) != 0 {
                    self.screen = MenuScreen::PauseMenu;
                    self.cursor = 2;
                    self.last_sfx = MenuSfx::Back;
                } else if confirm {
                    if self.cursor < QUICK_CHAT_MESSAGES.len() {
                        let idx = self.cursor as u8;
                        self.set_status(QUICK_CHAT_MESSAGES[self.cursor]);
                        self.screen = MenuScreen::None;
                        self.cursor = 0;
                        self.last_sfx = MenuSfx::Forward;
                        return MenuAction::QuickChat(idx);
                    } else {
                        self.screen = MenuScreen::PauseMenu;
                        self.cursor = 2;
                        self.last_sfx = MenuSfx::Back;
                    }
                }
            }
            MenuScreen::DifficultySelect => {
                if back {
                    let was_ff = self.pending_firefight;
                    self.pending_firefight = false;
                    self.screen = self.difficulty_return_screen;
                    self.cursor = if self.difficulty_return_screen == MenuScreen::FirefightSelect {
                        self.firefight_map_idx % FIREFIGHT_MAP_COUNT
                    } else if was_ff {
                        3
                    } else {
                        0
                    };
                    self.last_sfx = MenuSfx::Back;
                } else if confirm {
                    if self.cursor < 4 {
                        let diff = Difficulty::from_u8(self.cursor as u8);
                        self.selected_difficulty = diff;
                        self.screen = MenuScreen::None;
                        self.last_sfx = MenuSfx::Forward;
                        if self.pending_firefight {
                            self.pending_firefight = false;
                            return MenuAction::StartFirefight(self.pending_mission_id, diff);
                        }
                        return MenuAction::StartMission(self.pending_mission_id, diff);
                    } else {
                        let was_ff = self.pending_firefight;
                        self.pending_firefight = false;
                        self.screen = self.difficulty_return_screen;
                        self.cursor = if self.difficulty_return_screen == MenuScreen::FirefightSelect {
                            self.firefight_map_idx % FIREFIGHT_MAP_COUNT
                        } else if was_ff {
                            3
                        } else {
                            0
                        };
                        self.last_sfx = MenuSfx::Back;
                    }
                }
            }
            MenuScreen::PauseMenu => {
                if back || (pressed & btn::START) != 0 {
                    self.screen = MenuScreen::None;
                    self.last_sfx = MenuSfx::Back;
                    return MenuAction::ResumeGame;
                }
                let is_ff = MpMatchConfig::is_firefight_mission(self.active_mission_id);
                let is_mp = MpMatchConfig::is_mp_mission(self.active_mission_id);
                if is_ff {
                    if confirm {
                        match self.cursor {
                            0 => {
                                self.screen = MenuScreen::None;
                                self.last_sfx = MenuSfx::Forward;
                                return MenuAction::ResumeGame;
                            }
                            1 => {
                                self.return_screen = MenuScreen::PauseMenu;
                                self.screen = MenuScreen::ControlsMenu;
                                self.cursor = 0;
                                self.last_sfx = MenuSfx::Forward;
                            }
                            2 => {
                                controls.debug_overlay = !controls.debug_overlay;
                                self.set_status(if controls.debug_overlay {
                                    "DEBUG METRICS + LOG: YES"
                                } else {
                                    "DEBUG METRICS + LOG: NO"
                                });
                                self.last_sfx = MenuSfx::Cursor;
                                return MenuAction::SaveControls;
                            }
                            _ => {
                                self.screen = MenuScreen::MainMenu;
                                self.cursor = 3;
                                self.last_sfx = MenuSfx::Back;
                            }
                        }
                    } else if self.cursor == 2 && (left || right) {
                        controls.debug_overlay = !controls.debug_overlay;
                        self.set_status(if controls.debug_overlay {
                            "DEBUG METRICS + LOG: YES"
                        } else {
                            "DEBUG METRICS + LOG: NO"
                        });
                        self.last_sfx = MenuSfx::Cursor;
                        return MenuAction::SaveControls;
                    }
                } else if is_mp {
                    if confirm {
                        match self.cursor {
                            0 => {
                                self.screen = MenuScreen::None;
                                self.last_sfx = MenuSfx::Forward;
                                return MenuAction::ResumeGame;
                            }
                            1 => {
                                self.screen = MenuScreen::Scoreboard;
                                self.cursor = 0;
                                self.last_sfx = MenuSfx::Forward;
                            }
                            2 => {
                                self.screen = MenuScreen::QuickChat;
                                self.cursor = 0;
                                self.last_sfx = MenuSfx::Forward;
                            }
                            3 => {
                                self.return_screen = MenuScreen::PauseMenu;
                                self.screen = MenuScreen::ControlsMenu;
                                self.cursor = 0;
                                self.last_sfx = MenuSfx::Forward;
                            }
                            4 => {
                                controls.debug_overlay = !controls.debug_overlay;
                                self.set_status(if controls.debug_overlay {
                                    "DEBUG METRICS + LOG: YES"
                                } else {
                                    "DEBUG METRICS + LOG: NO"
                                });
                                self.last_sfx = MenuSfx::Cursor;
                                return MenuAction::SaveControls;
                            }
                            _ => {
                                self.screen = MenuScreen::MainMenu;
                                self.cursor = 0;
                                self.last_sfx = MenuSfx::Back;
                            }
                        }
                    } else if self.cursor == 4 && (left || right) {
                        controls.debug_overlay = !controls.debug_overlay;
                        self.set_status(if controls.debug_overlay {
                            "DEBUG METRICS + LOG: YES"
                        } else {
                            "DEBUG METRICS + LOG: NO"
                        });
                        self.last_sfx = MenuSfx::Cursor;
                        return MenuAction::SaveControls;
                    }
                } else if confirm {
                    match self.cursor {
                        0 => {
                            self.screen = MenuScreen::None;
                            self.last_sfx = MenuSfx::Forward;
                            return MenuAction::ResumeGame;
                        }
                        1 => {
                            self.has_checkpoint = true;
                            self.set_status("CHECKPOINT SAVED");
                            self.screen = MenuScreen::None;
                            self.last_sfx = MenuSfx::Forward;
                            return MenuAction::SaveCheckpoint;
                        }
                        2 => {
                            if self.has_checkpoint {
                                self.screen = MenuScreen::None;
                                self.last_sfx = MenuSfx::Forward;
                                return MenuAction::LoadCheckpoint;
                            } else {
                                self.set_status("NO CHECKPOINT SAVED");
                                self.last_sfx = MenuSfx::Error;
                            }
                        }
                        3 => {
                            self.return_screen = MenuScreen::PauseMenu;
                            self.screen = MenuScreen::ControlsMenu;
                            self.cursor = 0;
                            self.last_sfx = MenuSfx::Forward;
                        }
                        4 => {
                            self.return_screen = MenuScreen::PauseMenu;
                            self.screen = MenuScreen::MissionSelect;
                            self.cursor = 0;
                            self.last_sfx = MenuSfx::Forward;
                        }
                        5 => {
                            self.screen = MenuScreen::MainMenu;
                            self.cursor = 0;
                            self.last_sfx = MenuSfx::Back;
                        }
                        _ => {
                            controls.debug_overlay = !controls.debug_overlay;
                            self.set_status(if controls.debug_overlay {
                                "DEBUG METRICS + LOG: YES"
                            } else {
                                "DEBUG METRICS + LOG: NO"
                            });
                            self.last_sfx = MenuSfx::Cursor;
                            return MenuAction::SaveControls;
                        }
                    }
                } else if self.cursor == 6 && (left || right) {
                    controls.debug_overlay = !controls.debug_overlay;
                    self.set_status(if controls.debug_overlay {
                        "DEBUG METRICS + LOG: YES"
                    } else {
                        "DEBUG METRICS + LOG: NO"
                    });
                    self.last_sfx = MenuSfx::Cursor;
                    return MenuAction::SaveControls;
                }
            }
            MenuScreen::ControlsMenu => {
                if back {
                    self.screen = self.return_screen;
                    self.cursor = 0;
                    self.last_sfx = MenuSfx::Back;
                    return MenuAction::SaveControls;
                }
                match self.cursor {
                    0 => {
                        if confirm {
                            self.screen = MenuScreen::ControlsSubmenu;
                            self.cursor = 0;
                            self.last_sfx = MenuSfx::Forward;
                        }
                    }
                    1 => {
                        if left || right || confirm {
                            let delta = if left { -1 } else { 1 };
                            let cfg = &mut self.server.endpoint;
                            cfg.ap_index = (cfg.ap_index + delta).rem_euclid(11);
                            cfg.ap_ssid_len = 0;
                            self.set_status("WI-FI PROFILE UPDATED");
                            self.last_sfx = MenuSfx::Cursor;
                        }
                    }
                    2 => {
                        if left || right || confirm {
                            controls.debug_overlay = !controls.debug_overlay;
                            self.set_status(if controls.debug_overlay {
                                "DEBUG METRICS + LOG: YES"
                            } else {
                                "DEBUG METRICS + LOG: NO"
                            });
                            self.last_sfx = MenuSfx::Cursor;
                        }
                    }
                    _ => {
                        if confirm {
                            self.screen = self.return_screen;
                            self.cursor = 0;
                            self.set_status("SETTINGS SAVED");
                            self.last_sfx = MenuSfx::Forward;
                            return MenuAction::SaveControls;
                        }
                    }
                }
            }
            MenuScreen::ControlsSubmenu => {
                if back {
                    self.screen = MenuScreen::ControlsMenu;
                    self.cursor = 0;
                    self.last_sfx = MenuSfx::Back;
                    return MenuAction::SaveControls;
                }
                match self.cursor {
                    0 => {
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
                            self.last_sfx = MenuSfx::Cursor;
                        }
                    }
                    1 => {
                        if left || right || confirm {
                            let cur = controls.aim_assist as u8;
                            let next = if left { (cur + 2) % 3 } else { (cur + 1) % 3 };
                            controls.aim_assist = AimAssistMode::from_u8(next);
                            self.last_sfx = MenuSfx::Cursor;
                        }
                    }
                    2 => {
                        if left && controls.sensitivity > 1 {
                            controls.sensitivity -= 1;
                            self.last_sfx = MenuSfx::Cursor;
                        } else if (right || confirm) && controls.sensitivity < 10 {
                            controls.sensitivity += 1;
                            self.last_sfx = MenuSfx::Cursor;
                        }
                    }
                    3 => {
                        if left || right || confirm {
                            controls.invert_y = !controls.invert_y;
                            self.last_sfx = MenuSfx::Cursor;
                        }
                    }
                    4 => {
                        if left || right || confirm {
                            controls.table.crouch_toggle = !controls.table.crouch_toggle;
                            self.last_sfx = MenuSfx::Cursor;
                        }
                    }
                    5..=14 => {
                        if confirm {
                            self.awaiting_remap = Some(REMAPPABLE_ACTIONS[self.cursor - 5]);
                            self.set_status("PRESS NEW BUTTON...");
                            self.last_sfx = MenuSfx::Forward;
                        }
                    }
                    15 => {
                        if confirm {
                            controls.apply_preset(controls.preset);
                            self.set_status("RESET TO PRESET");
                            self.last_sfx = MenuSfx::Forward;
                        }
                    }
                    _ => {
                        if confirm {
                            self.screen = MenuScreen::ControlsMenu;
                            self.cursor = 0;
                            self.set_status("CONTROLS SAVED");
                            self.last_sfx = MenuSfx::Forward;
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
    fn main_menu_locks_campaign_rows_for_mp_beta() {
        let mut cfg = ControlsConfig::default_config();
        let mut m = MenuState::new(MenuScreen::MainMenu, 0b11, true);
        assert!(m.campaign_locked);
        assert_eq!(m.cursor, 2, "MainMenu should default to MULTIPLAYER when campaign is locked");

        for locked_row in [0usize, 1, 5] {
            m.cursor = locked_row;
            assert_eq!(tap(&mut m, &mut cfg, btn::CROSS, false), MenuAction::Stay);
            assert_eq!(m.screen, MenuScreen::MainMenu);
            assert_eq!(m.status_str(), "CAMPAIGN LOCKED IN MP BETA");
        }
        // Row 3 -> FIREFIGHT opens vertical Firefight Level Select -> Difficulty Select -> launches chosen arena!
        m.installed_missions_mask |= 1 << FIREFIGHT_HALO_MISSION_ID;
        m.cursor = 3;
        assert_eq!(tap(&mut m, &mut cfg, btn::CROSS, false), MenuAction::Stay);
        assert_eq!(m.screen, MenuScreen::FirefightSelect);
        assert!(m.is_frontend());
        assert_eq!(m.cursor, 0);
        assert_eq!(m.selected_firefight_map().mission_id, FIREFIGHT_HALO_MISSION_ID);
        // Select HALO -> opens DifficultySelect on Normal -> launch ff_halo!
        assert_eq!(tap(&mut m, &mut cfg, btn::CROSS, false), MenuAction::Stay);
        assert_eq!(m.screen, MenuScreen::DifficultySelect);
        assert!(m.pending_firefight);
        assert_eq!(
            tap(&mut m, &mut cfg, btn::CROSS, false),
            MenuAction::StartFirefight(FIREFIGHT_HALO_MISSION_ID, Difficulty::Normal)
        );
        // Row 2 -> MULTIPLAYER still works
        m.screen = MenuScreen::MainMenu;
        m.cursor = 2;
        assert_eq!(tap(&mut m, &mut cfg, btn::CROSS, false), MenuAction::Stay);
        assert_eq!(m.screen, MenuScreen::MultiplayerHome);
    }

    #[test]
    fn firefight_select_map_difficulty_install_gates_and_pause_menu() {
        let mut cfg = ControlsConfig::default_config();
        let both_mask = (1u32 << FIREFIGHT_HALO_MISSION_ID) | (1u32 << FIREFIGHT_SPARK_MISSION_ID);
        let mut m = MenuState::new(MenuScreen::MainMenu, both_mask, false);

        // Firefight missions must never leak into Campaign Mission Select!
        assert_eq!(m.installed_count(), 0);
        assert_eq!(m.mission_id_at_row(0), None);
        assert!(m.has_any_firefight_installed());

        // Validate concise PSP 480x272 card metadata invariants
        for entry in MenuState::firefight_maps() {
            assert!(!entry.title.is_empty());
            assert!(!entry.faction.is_empty());
            assert!(entry.missing_status.len() <= 48);
            for line in entry.desc_lines {
                assert!(
                    !line.is_empty() && line.len() <= 30,
                    "desc line too long for 480x272 card: {:?}",
                    line
                );
            }
        }

        // Open Firefight Select from Main Menu row 3 (vertical list: 0=HALO, 1=343 GUILTY SPARK, 2=BACK)
        m.cursor = 3;
        assert_eq!(tap(&mut m, &mut cfg, btn::CROSS, false), MenuAction::Stay);
        assert_eq!(m.screen, MenuScreen::FirefightSelect);
        assert_eq!(m.row_count(), FIREFIGHT_ROW_COUNT);
        assert_eq!(m.cursor, 0);
        assert_eq!(m.selected_firefight_map().title, "HALO");
        assert_eq!(m.selected_firefight_map().faction, "COVENANT");

        // Move DOWN vertically to 343 GUILTY SPARK (row 1)
        tap(&mut m, &mut cfg, btn::DOWN, false);
        assert_eq!(m.cursor, 1);
        assert_eq!(m.selected_firefight_map().mission_id, FIREFIGHT_SPARK_MISSION_ID);
        assert_eq!(m.selected_firefight_map().title, "343 GUILTY SPARK");
        assert_eq!(m.selected_firefight_map().faction, "THE FLOOD");
        assert_eq!(m.pending_mission_id, FIREFIGHT_SPARK_MISSION_ID);

        // Moving DOWN to BACK (row 2) keeps previewing 343 GUILTY SPARK
        tap(&mut m, &mut cfg, btn::DOWN, false);
        assert_eq!(m.cursor, FIREFIGHT_ROW_BACK);
        assert_eq!(m.selected_firefight_map().mission_id, FIREFIGHT_SPARK_MISSION_ID);

        // Move back UP to 343 GUILTY SPARK and confirm -> opens DifficultySelect
        tap(&mut m, &mut cfg, btn::UP, false);
        assert_eq!(m.cursor, 1);
        assert_eq!(tap(&mut m, &mut cfg, btn::CROSS, false), MenuAction::Stay);
        assert_eq!(m.screen, MenuScreen::DifficultySelect);
        assert!(m.pending_firefight);
        assert_eq!(m.cursor, Difficulty::Normal as usize);

        // Backing out of DifficultySelect returns right to row 1 (343 GUILTY SPARK) in FirefightSelect!
        tap(&mut m, &mut cfg, btn::CIRCLE, false);
        assert_eq!((m.screen, m.cursor), (MenuScreen::FirefightSelect, 1));

        // Re-enter DifficultySelect, choose Heroic, and launch 343 GUILTY SPARK!
        tap(&mut m, &mut cfg, btn::CROSS, false);
        assert_eq!(m.screen, MenuScreen::DifficultySelect);
        tap(&mut m, &mut cfg, btn::DOWN, false); // Heroic
        assert_eq!(
            tap(&mut m, &mut cfg, btn::CROSS, false),
            MenuAction::StartFirefight(FIREFIGHT_SPARK_MISSION_ID, Difficulty::Heroic)
        );
        assert_eq!(m.screen, MenuScreen::None);

        // Active Firefight metadata + Game Over replay ID + 4-row Pause Menu for BOTH arenas
        for (mid, expected_sub) in [
            (FIREFIGHT_HALO_MISSION_ID, "COVENANT SURVIVAL HOLDOUT"),
            (FIREFIGHT_SPARK_MISSION_ID, "FLOOD SWAMP SURVIVAL"),
        ] {
            m.active_mission_id = mid;
            m.screen = MenuScreen::None;
            assert_eq!(m.firefight_replay_mission_id(), mid);
            assert_eq!(m.active_firefight_map().map(|e| e.subtitle), Some(expected_sub));

            // Start opens 4-row FIREFIGHT PAUSED menu
            assert_eq!(tap(&mut m, &mut cfg, btn::START, false), MenuAction::Stay);
            assert_eq!(m.screen, MenuScreen::PauseMenu);
            assert_eq!(m.row_count(), 4);

            // Row 0: RESUME FIREFIGHT
            assert_eq!(tap(&mut m, &mut cfg, btn::CROSS, false), MenuAction::ResumeGame);
            assert_eq!(m.screen, MenuScreen::None);

            // Re-open -> Row 1: CONTROLS & SETTINGS -> Back returns to PauseMenu
            tap(&mut m, &mut cfg, btn::START, false);
            tap(&mut m, &mut cfg, btn::DOWN, false);
            tap(&mut m, &mut cfg, btn::CROSS, false);
            assert_eq!(m.screen, MenuScreen::ControlsMenu);
            assert_eq!(tap(&mut m, &mut cfg, btn::CIRCLE, false), MenuAction::SaveControls);
            assert_eq!(m.screen, MenuScreen::PauseMenu);

            // Row 2: DEBUG METRICS toggle
            tap(&mut m, &mut cfg, btn::DOWN, false);
            tap(&mut m, &mut cfg, btn::DOWN, false);
            let prev_dbg = cfg.debug_overlay;
            assert_eq!(tap(&mut m, &mut cfg, btn::RIGHT, false), MenuAction::SaveControls);
            assert_eq!(cfg.debug_overlay, !prev_dbg);

            // Row 3: END FIREFIGHT -> returns cleanly to MainMenu cursor 3
            tap(&mut m, &mut cfg, btn::DOWN, false);
            assert_eq!(tap(&mut m, &mut cfg, btn::CROSS, false), MenuAction::Stay);
            assert_eq!((m.screen, m.cursor), (MenuScreen::MainMenu, 3));
        }

        // Back via CIRCLE and BACK row returns to MainMenu cursor 3
        m.cursor = 3;
        tap(&mut m, &mut cfg, btn::CROSS, false);
        assert_eq!(m.screen, MenuScreen::FirefightSelect);
        tap(&mut m, &mut cfg, btn::CIRCLE, false);
        assert_eq!((m.screen, m.cursor), (MenuScreen::MainMenu, 3));

        tap(&mut m, &mut cfg, btn::CROSS, false);
        // Move to BACK row
        while m.cursor != FIREFIGHT_ROW_BACK {
            tap(&mut m, &mut cfg, btn::DOWN, false);
        }
        tap(&mut m, &mut cfg, btn::CROSS, false);
        assert_eq!((m.screen, m.cursor), (MenuScreen::MainMenu, 3));
    }

    #[test]
    fn firefight_select_handles_partial_and_missing_packs() {
        let mut cfg = ControlsConfig::default_config();

        // Only ff_spark installed -> opening Firefight auto-selects row 1 (343 GUILTY SPARK)!
        let mut m = MenuState::new(MenuScreen::MainMenu, 1u32 << FIREFIGHT_SPARK_MISSION_ID, false);
        assert!(m.has_any_firefight_installed());
        assert!(!m.is_firefight_map_installed(0));
        assert!(m.is_firefight_map_installed(1));
        m.cursor = 3;
        tap(&mut m, &mut cfg, btn::CROSS, false);
        assert_eq!((m.screen, m.cursor), (MenuScreen::FirefightSelect, 1));
        assert_eq!(m.selected_firefight_map().mission_id, FIREFIGHT_SPARK_MISSION_ID);

        // Moving UP to uninstalled HALO (row 0) and pressing CROSS shows clear install notice and stays open
        tap(&mut m, &mut cfg, btn::UP, false);
        assert_eq!(m.cursor, 0);
        assert_eq!(m.selected_firefight_map().mission_id, FIREFIGHT_HALO_MISSION_ID);
        assert!(!m.is_selected_firefight_installed());
        assert_eq!(m.update(btn::CROSS, &mut cfg, false), MenuAction::Stay);
        assert_eq!(m.last_sfx, MenuSfx::Error);
        let _ = m.update(0, &mut cfg, false);
        assert_eq!(m.screen, MenuScreen::FirefightSelect);
        assert_eq!(m.status_str(), "FF_HALO NOT INSTALLED - RUN INSTALLER");

        // Moving DOWN back to installed 343 GUILTY SPARK clears warning -> opens DifficultySelect -> launches!
        tap(&mut m, &mut cfg, btn::DOWN, false);
        assert_eq!(m.cursor, 1);
        assert_eq!(m.status_str(), "");
        tap(&mut m, &mut cfg, btn::CROSS, false);
        assert_eq!(m.screen, MenuScreen::DifficultySelect);
        assert_eq!(
            tap(&mut m, &mut cfg, btn::CROSS, false),
            MenuAction::StartFirefight(FIREFIGHT_SPARK_MISSION_ID, Difficulty::Normal)
        );

        // Neither Firefight pack installed: has_any_firefight_installed() is false and selecting ff_spark errors cleanly
        let mut none = MenuState::new(MenuScreen::MainMenu, 0, false);
        assert!(!none.has_any_firefight_installed());
        none.cursor = 3;
        tap(&mut none, &mut cfg, btn::CROSS, false);
        assert_eq!((none.screen, none.cursor), (MenuScreen::FirefightSelect, 0));
        tap(&mut none, &mut cfg, btn::DOWN, false); // row 1: 343 GUILTY SPARK
        assert_eq!(none.update(btn::CROSS, &mut cfg, false), MenuAction::Stay);
        assert_eq!(none.last_sfx, MenuSfx::Error);
        let _ = none.update(0, &mut cfg, false);
        assert_eq!(none.status_str(), "FF_SPARK NOT INSTALLED - RUN INSTALLER");
    }

    #[test]
    fn step_9_1_and_10a_all_screens_difficulty_select_and_start_pauses_or_skips() {
        let mut cfg = ControlsConfig::default_config();
        let mut m = MenuState::new(MenuScreen::MainMenu, 0b11, false); // a10 & a30 installed
        m.campaign_locked = false;
        m.cursor = 0;
        assert!(m.is_frontend());

        // Open Mission Select -> pick Halo (a30) -> Difficulty Select -> pick Heroic!
        tap(&mut m, &mut cfg, btn::DOWN, false);
        assert_eq!(m.screen, MenuScreen::MainMenu);
        tap(&mut m, &mut cfg, btn::CROSS, false);
        assert_eq!(m.screen, MenuScreen::MissionSelect);
        tap(&mut m, &mut cfg, btn::DOWN, false);
        tap(&mut m, &mut cfg, btn::CROSS, false);
        assert_eq!(m.screen, MenuScreen::DifficultySelect);
        assert_eq!(m.cursor, Difficulty::Normal as usize);
        tap(&mut m, &mut cfg, btn::DOWN, false); // Heroic
        let act = tap(&mut m, &mut cfg, btn::CROSS, false);
        assert_eq!(act, MenuAction::StartMission(1, Difficulty::Heroic));
        assert_eq!(m.screen, MenuScreen::None);
        assert!(!m.is_frontend());

        // Start AND R (PC Enter in PPSSPP) skip cutscene when in cutscene
        assert_eq!(tap(&mut m, &mut cfg, btn::START, true), MenuAction::SkipCutscene);
        assert_eq!(tap(&mut m, &mut cfg, btn::R, true), MenuAction::SkipCutscene);
        assert_eq!(m.screen, MenuScreen::None);

        // Start opens PauseMenu in normal gameplay
        assert_eq!(tap(&mut m, &mut cfg, btn::START, false), MenuAction::Stay);
        assert_eq!(m.screen, MenuScreen::PauseMenu);
        assert!(!m.is_frontend());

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
        // Row 0 in Settings is the dedicated CONTROLS button -> opens ControlsSubmenu!
        tap(&mut m, &mut cfg, btn::CROSS, false);
        assert_eq!(m.screen, MenuScreen::ControlsSubmenu);

        assert_eq!(cfg.preset, ControlPreset::StickMoves);
        tap(&mut m, &mut cfg, btn::RIGHT, false);
        assert_eq!(cfg.preset, ControlPreset::Southpaw);
        tap(&mut m, &mut cfg, btn::LEFT, false);
        assert_eq!(cfg.preset, ControlPreset::StickMoves);

        tap(&mut m, &mut cfg, btn::DOWN, false);
        tap(&mut m, &mut cfg, btn::RIGHT, false);
        assert_eq!(cfg.aim_assist, AimAssistMode::Off);

        tap(&mut m, &mut cfg, btn::DOWN, false);
        tap(&mut m, &mut cfg, btn::RIGHT, false);
        assert_eq!(cfg.sensitivity, 6);

        tap(&mut m, &mut cfg, btn::DOWN, false);
        tap(&mut m, &mut cfg, btn::CROSS, false);
        assert!(cfg.invert_y);

        tap(&mut m, &mut cfg, btn::DOWN, false);
        tap(&mut m, &mut cfg, btn::CROSS, false);
        assert!(cfg.table.crouch_toggle);

        for _ in 0..4 { tap(&mut m, &mut cfg, btn::DOWN, false); }
        tap(&mut m, &mut cfg, btn::CROSS, false);
        assert_eq!(m.awaiting_remap, Some(Action::Jump));
        tap(&mut m, &mut cfg, btn::START, false);
        assert_eq!(m.status_str(), "START IS PROTECTED");

        tap(&mut m, &mut cfg, btn::CROSS, false);
        tap(&mut m, &mut cfg, btn::CIRCLE, false);
        assert_eq!(cfg.table.bindings[Action::Jump as usize].primary, btn::CIRCLE);
    }

    #[test]
    fn mp_pause_menu_hides_campaign_checkpoints_and_mission_select() {
        let mut cfg = ControlsConfig::default_config();
        let mut m = MenuState::new(MenuScreen::None, 0xFFFF, true);
        m.active_mission_id = pack_format::campaign::BLOOD_GULCH_MISSION_ID;

        assert_eq!(tap(&mut m, &mut cfg, btn::START, false), MenuAction::Stay);
        assert_eq!(m.screen, MenuScreen::PauseMenu);
        assert_eq!(m.row_count(), 6, "MP PauseMenu must have 6 rows (with Quick Chat, no checkpoints / no change mission)");

        // Row 1 -> Scoreboard
        tap(&mut m, &mut cfg, btn::DOWN, false);
        assert_eq!(tap(&mut m, &mut cfg, btn::CROSS, false), MenuAction::Stay);
        assert_eq!(m.screen, MenuScreen::Scoreboard);
        tap(&mut m, &mut cfg, btn::CIRCLE, false);
        assert_eq!(m.screen, MenuScreen::PauseMenu);

        // Row 2 -> Quick Chat
        tap(&mut m, &mut cfg, btn::DOWN, false);
        tap(&mut m, &mut cfg, btn::DOWN, false);
        assert_eq!(tap(&mut m, &mut cfg, btn::CROSS, false), MenuAction::Stay);
        assert_eq!(m.screen, MenuScreen::QuickChat);
        assert_eq!(tap(&mut m, &mut cfg, btn::CROSS, false), MenuAction::QuickChat(0));
        assert_eq!(m.screen, MenuScreen::None);
        assert_eq!(m.status_str(), "NEED BACKUP");

        // Re-open PauseMenu -> Row 3 -> Controls & Settings (NEVER Revert Checkpoint)
        tap(&mut m, &mut cfg, btn::START, false);
        for _ in 0..3 { tap(&mut m, &mut cfg, btn::DOWN, false); }
        assert_eq!(tap(&mut m, &mut cfg, btn::CROSS, false), MenuAction::Stay);
        assert_eq!(m.screen, MenuScreen::ControlsMenu);
        assert_eq!(tap(&mut m, &mut cfg, btn::CIRCLE, false), MenuAction::SaveControls);
        assert_eq!(m.screen, MenuScreen::PauseMenu);

        // Row 4 -> Debug Metrics toggle (NEVER MissionSelect)
        for _ in 0..4 { tap(&mut m, &mut cfg, btn::DOWN, false); }
        let before = cfg.debug_overlay;
        assert_eq!(tap(&mut m, &mut cfg, btn::CROSS, false), MenuAction::SaveControls);
        assert_eq!(cfg.debug_overlay, !before);
        assert_eq!(m.screen, MenuScreen::PauseMenu);

        // Row 5 -> Quit to Main Menu
        tap(&mut m, &mut cfg, btn::DOWN, false);
        assert_eq!(tap(&mut m, &mut cfg, btn::CROSS, false), MenuAction::Stay);
        assert_eq!(m.screen, MenuScreen::MainMenu);
    }

    #[test]
    fn player_profile_stats_row_replaces_square_shortcut() {
        let mut cfg = ControlsConfig::default_config();
        let mut m = MenuState::new(MenuScreen::PlayerProfile, 0xFFFF, false);
        assert_eq!(m.row_count(), 4);
        tap(&mut m, &mut cfg, btn::SQUARE, false);
        assert_eq!(m.profile_page, ProfilePage::Options);
        tap(&mut m, &mut cfg, btn::DOWN, false);
        tap(&mut m, &mut cfg, btn::DOWN, false); // skip SERVICE TAG
        for exit in [btn::CROSS, btn::CIRCLE] {
            tap(&mut m, &mut cfg, btn::CROSS, false);
            assert_eq!(m.profile_page, ProfilePage::Stats);
            tap(&mut m, &mut cfg, btn::DOWN, false);
            assert_eq!(m.cursor, 2);
            tap(&mut m, &mut cfg, exit, false);
            assert_eq!(m.profile_page, ProfilePage::Options);
        }
        tap(&mut m, &mut cfg, btn::DOWN, false);
        tap(&mut m, &mut cfg, btn::CROSS, false);
        assert_eq!(m.profile_page, ProfilePage::Armor);
        assert_eq!(m.cursor, 0);
        tap(&mut m, &mut cfg, btn::UP, false);
        tap(&mut m, &mut cfg, btn::CROSS, false);
        assert_eq!((m.profile_page, m.cursor), (ProfilePage::Options, 3));
        tap(&mut m, &mut cfg, btn::CIRCLE, false);
        assert_eq!(m.screen, MenuScreen::MultiplayerHome);
        assert_eq!(m.cursor, 4);
    }

    #[test]
    fn multiplayer_setup_disables_team_rows_in_ffa() {
        let mut cfg = ControlsConfig::default_config();
        let mut m = MenuState::new(MenuScreen::MultiplayerSetup, 0xFFFF, false);
        m.mp_config.mode = pack_format::campaign::MpMode::SlayerFfa;
        m.mp_config.player_team = 0;
        m.mp_config.team1_color = 1;
        m.mp_config.team2_color = 2;

        // Single FFA BOTS counter (row 4) splits total evenly across both spawn halves (0..=16)
        m.mp_config.team1_bots = 3;
        m.mp_config.team2_bots = 4;
        m.cursor = 4;
        tap(&mut m, &mut cfg, btn::RIGHT, false);
        assert_eq!(m.mp_config.team1_bots + m.mp_config.team2_bots, 8);
        assert_eq!((m.mp_config.team1_bots, m.mp_config.team2_bots), (4, 4));
        tap(&mut m, &mut cfg, btn::LEFT, false);
        assert_eq!(m.mp_config.team1_bots + m.mp_config.team2_bots, 7);
        assert_eq!((m.mp_config.team1_bots, m.mp_config.team2_bots), (4, 3));

        // DOWN from row 4 (FFA BOTS) skips row 5 and disabled team rows 6..=9 straight to 10 (START MATCH)
        tap(&mut m, &mut cfg, btn::DOWN, false);
        assert_eq!(m.cursor, 10);
        // UP from row 10 skips 9..=5 straight back to 4
        tap(&mut m, &mut cfg, btn::UP, false);
        assert_eq!(m.cursor, 4);

        // Even if cursor is forced onto row 5 or a team row (including Friendly Fire) in FFA, edits are ignored
        m.mp_config.friendly_fire = false;
        for row in 5..=9 {
            m.cursor = row;
            tap(&mut m, &mut cfg, btn::RIGHT, false);
            tap(&mut m, &mut cfg, btn::CROSS, false);
        }
        assert_eq!(
            (m.mp_config.team1_bots, m.mp_config.team2_bots, m.mp_config.player_team, m.mp_config.team1_color, m.mp_config.team2_color, m.mp_config.friendly_fire),
            (4, 3, 0, 1, 2, false)
        );

        // Team Slayer re-enables rows 5..=9 (including Friendly Fire) for navigation and editing
        m.mp_config.mode = pack_format::campaign::MpMode::TeamSlayer;
        m.cursor = 4;
        tap(&mut m, &mut cfg, btn::DOWN, false);
        assert_eq!(m.cursor, 5);
        tap(&mut m, &mut cfg, btn::DOWN, false);
        assert_eq!(m.cursor, 6);
        tap(&mut m, &mut cfg, btn::RIGHT, false);
        assert_eq!(m.mp_config.player_team, 1);
        m.cursor = 9;
        tap(&mut m, &mut cfg, btn::RIGHT, false);
        assert!(m.mp_config.friendly_fire, "Friendly Fire must toggle ON in Team Slayer");
        tap(&mut m, &mut cfg, btn::LEFT, false);
        assert!(!m.mp_config.friendly_fire, "Friendly Fire must toggle back OFF");

        // Switching from a White FFA profile into Capture the Flag restores Red (0) vs Blue (1)
        // and locks rows 7..=8 while keeping row 9 (FRIENDLY FIRE) editable!
        m.profile.ffa_color = 7; // White
        m.mp_config.mode = pack_format::campaign::MpMode::SlayerFfa;
        m.mp_config.score_limit = 25;
        m.mp_config.team1_color = 7;
        m.cursor = 0;
        tap(&mut m, &mut cfg, btn::LEFT, false); // SlayerFfa -> TeamOddball (forces Red/Blue, defaults to 120s!)
        assert_eq!(m.mp_config.mode, pack_format::campaign::MpMode::TeamOddball);
        assert_eq!(m.mp_config.score_limit, 120);
        assert_eq!((m.mp_config.team1_color, m.mp_config.team2_color), (0, 1));
        tap(&mut m, &mut cfg, btn::LEFT, false); // TeamOddball -> Oddball (FFA -> restores White profile color, 120s!)
        assert_eq!(m.mp_config.mode, pack_format::campaign::MpMode::Oddball);
        assert_eq!(m.mp_config.score_limit, 120);
        assert_eq!(m.mp_config.team1_color, 7);
        tap(&mut m, &mut cfg, btn::LEFT, false); // Oddball -> CrazyKing (still FFA -> White, keeps 120s!)
        assert_eq!(m.mp_config.mode, pack_format::campaign::MpMode::CrazyKing);
        assert_eq!(m.mp_config.score_limit, 120);
        assert_eq!(m.mp_config.team1_color, 7);
        tap(&mut m, &mut cfg, btn::LEFT, false); // CrazyKing -> KingOfTheHill (still FFA -> White, keeps 120s!)
        assert_eq!(m.mp_config.mode, pack_format::campaign::MpMode::KingOfTheHill);
        assert_eq!(m.mp_config.score_limit, 120);
        assert_eq!(m.mp_config.team1_color, 7);
        tap(&mut m, &mut cfg, btn::LEFT, false); // KingOfTheHill -> CaptureTheFlag (forces Red/Blue, 3 captures!)
        assert_eq!(m.mp_config.mode, pack_format::campaign::MpMode::CaptureTheFlag);
        assert_eq!(m.mp_config.score_limit, 3);
        assert_eq!((m.mp_config.team1_color, m.mp_config.team2_color), (0, 1));
        m.cursor = 6;
        tap(&mut m, &mut cfg, btn::DOWN, false); // Skips locked CTF team-color rows 7..=8 -> 9 (FRIENDLY FIRE)
        assert_eq!(m.cursor, 9);
        tap(&mut m, &mut cfg, btn::CROSS, false);
        assert!(m.mp_config.friendly_fire, "Friendly Fire must toggle ON in CTF");
        tap(&mut m, &mut cfg, btn::DOWN, false); // 9 -> 10 (START MATCH)
        assert_eq!(m.cursor, 10);
    }

    #[test]
    fn splash_pulse_state_is_finite_and_bounded() {
        assert_eq!(MAIN_MENU_SPLASH_TEXT, "Open Multiplayer Beta!");
        let mut saw_low = false;
        let mut saw_high = false;
        let mut saw_glint = false;
        for f in 0..240u32 {
            let (bounce, glint) = splash_pulse_state(f);
            assert!(bounce.is_finite() && (0.0..=1.0).contains(&bounce));
            assert!(glint.is_finite());
            if bounce < 0.15 {
                saw_low = true;
            }
            if bounce > 0.85 {
                saw_high = true;
            }
            if (0.0..=1.0).contains(&glint) {
                saw_glint = true;
            }
        }
        assert!(saw_low && saw_high && saw_glint);
    }
}
