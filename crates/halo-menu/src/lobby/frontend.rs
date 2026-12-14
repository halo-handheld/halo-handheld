//! Offline setup only. No peer can be admitted until the transport is wired in.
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
            let rules = Rules { map_id: BLOOD_GULCH_MISSION_ID, ..Rules::DUEL };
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

    fn leave_lobby(&mut self) {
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
            Effect::Leave => return self.leave_lobby(),
            Effect::Blocked(reason) => {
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
