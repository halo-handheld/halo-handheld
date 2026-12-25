//! Shared pad handling for preview and connected rooms.
use super::input::{Controller, Effect};
use super::{Lobby, Map, Rules, Seat};
use crate::{MenuScreen, MenuSfx, MenuState};
use pack_format::InputTick;

impl MenuState {
    pub(crate) fn open_lobby(&mut self, entry: InputTick) {
        let mask = self.installed_missions_mask;
        let Some(map) = Map::ALL.into_iter().find(|&m| mask & m.mask() != 0) else {
            self.set_status("INSTALL A MULTIPLAYER MAP FIRST");
            self.last_sfx = MenuSfx::Error;
            return;
        };
        let mut room = Lobby::new();
        room.set_profile(Seat::Host, self.profile);
        if map != Rules::DUEL.map {
            let rules = Rules { map, ..Rules::DUEL };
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
        self.cursor = 2;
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
            Effect::Moved | Effect::DraftChanged | Effect::TeamSwitched => MenuSfx::Cursor,
            Effect::VoteCast | Effect::ChatSent => MenuSfx::Forward,
            Effect::KickVoted => {
                self.set_status("KICK VOTE SENT");
                MenuSfx::Forward
            }
            Effect::WarmupJoined => {
                self.set_status("ENTERING WARMUP...");
                MenuSfx::Forward
            }
            Effect::OpenTypeChat => {
                self.request_text(crate::TextField::LobbyChat);
                return;
            }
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
                        display.missing = controller
                            .last_missing_map()
                            .or_else(|| Some(room.rules().map.other()));
                    }
                }
                let dedicated = self.network.as_ref().is_some_and(|d| d.dedicated);
                let on_rules = controller.page() == super::input::Page::Rules;
                self.set_status(super::view::block_message_for(reason, dedicated, on_rules));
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
