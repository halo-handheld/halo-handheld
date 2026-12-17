//! Shared pad handling for preview and connected rooms.
use super::input::{Controller, Effect};
use super::{Lobby, Rules, Seat};
use crate::{MenuScreen, MenuSfx, MenuState};
use pack_format::campaign::{BATTLE_CREEK_MISSION_ID, BLOOD_GULCH_MISSION_ID};
use pack_format::InputTick;

impl MenuState {
    pub(crate) fn open_lobby(&mut self, entry: InputTick) {
        let mask = self.installed_missions_mask;
        let mut room = Lobby::new();
        if mask & (1 << BATTLE_CREEK_MISSION_ID) == 0 {
            if mask & (1 << BLOOD_GULCH_MISSION_ID) == 0 {
                self.set_status("INSTALL A MULTIPLAYER MAP FIRST");
                self.last_sfx = MenuSfx::Error;
                return;
            }
            let rules = Rules { map: super::Map::BloodGulch, ..Rules::DUEL };
            if room.apply_rules(Seat::Host, rules).is_err() {
                self.last_sfx = MenuSfx::Error;
                return;
            }
        }
        let controller = Controller::new(Seat::Host, entry).with_available_maps(mask);
        self.room = Some((room, controller));
        self.screen = MenuScreen::AdHocLobby;
        self.last_sfx = MenuSfx::Forward;
    }

    pub(super) fn leave_lobby(&mut self) {
        self.room = None;
        self.screen = MenuScreen::MultiplayerHome;
        self.cursor = 1;
        self.status_ticks = 0;
        self.last_sfx = MenuSfx::Back;
    }

    pub(crate) fn update_lobby(&mut self, input: InputTick) {
        let Some((room, controller)) = self.room.as_mut() else {
            self.leave_lobby();
            return;
        };
        let effect = controller.update(room, input);
        if effect == Effect::None { return; }
        self.status_ticks = 0;
        self.last_sfx = match effect {
            Effect::Moved | Effect::DraftChanged => MenuSfx::Cursor,
            Effect::Opened | Effect::Ready(_) | Effect::RulesChanged => MenuSfx::Forward,
            Effect::Back => MenuSfx::Back,
            Effect::Leave => {
                if let Some(display) = &mut self.network { display.cancel = true; }
                else { return self.leave_lobby(); }
                MenuSfx::Back
            }
            Effect::Unsupported => {
                self.set_status("UNSUPPORTED IN THIS ROOM");
                MenuSfx::Error
            }
            Effect::LaunchUnavailable => {
                self.set_status("MATCH PLAY LOCKED");
                MenuSfx::Error
            }
            Effect::StartMatch => {
                if let Some(display) = &mut self.network {
                    display.start_requested = true;
                }
                MenuSfx::Forward
            }
            Effect::Blocked(reason) => {
                if reason == super::Block::MapUnavailable {
                    if let Some(display) = &mut self.network {
                        display.missing = Some(room.rules().map.other());
                    }
                }
                self.set_status(super::view::block_message(reason));
                MenuSfx::Error
            }
            Effect::Load(launch) => {
                // Never fall through to the offline bot match launcher.
                room.cancel_load(launch.revision);
                self.set_status("NETWORK PLAY UNAVAILABLE");
                MenuSfx::Error
            }
            Effect::None => MenuSfx::None,
        };
    }
}
