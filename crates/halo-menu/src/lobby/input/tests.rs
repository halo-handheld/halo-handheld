use super::*;
use crate::lobby::Map;
use crate::{MenuScreen, MenuState};
use pack_format::campaign::MpMode;

fn pad(buttons: u32) -> InputTick {
    InputTick { buttons, lx: 128, ly: 128, _pad: [0; 2] }
}

fn tap(c: &mut Controller, room: &mut Lobby, button: u32) -> Effect {
    let result = c.update(room, pad(button));
    assert_eq!(c.update(room, pad(0)), Effect::None);
    result
}

fn focus(c: &mut Controller, room: &mut Lobby, row: Row) {
    for _ in 0..c.rows().len() {
        if c.focused() == row { return; }
        assert_eq!(tap(c, room, btn::DOWN), Effect::Moved);
    }
    panic!("missing row {:?}", row);
}

fn paired() -> (Lobby, Controller, Controller) {
    let mut room = Lobby::new();
    room.set_guest_present(true);
    (room, Controller::new(Seat::Host, pad(0)), Controller::new(Seat::Guest, pad(0)))
}

#[test]
fn entry_hold_and_held_cross_cannot_ready_or_launch_twice() {
    let (mut room, mut host, _) = paired();
    let mut guest = Controller::new(Seat::Guest, pad(btn::CROSS));
    for _ in 0..40 {
        assert_eq!(guest.update(&mut room, pad(btn::CROSS)), Effect::None);
    }
    assert!(!room.is_ready(Seat::Guest));
    guest.update(&mut room, pad(0));
    assert_eq!(tap(&mut guest, &mut room, btn::CROSS), Effect::Ready(true));
    assert_eq!(host.update(&mut room, pad(btn::CROSS)), Effect::Ready(true));
    for _ in 0..40 {
        assert_eq!(host.update(&mut room, pad(btn::CROSS)), Effect::None);
    }
    host.update(&mut room, pad(0));
    focus(&mut host, &mut room, Row::Start);
    let revision = room.revision();
    assert_eq!(host.update(&mut room, pad(btn::CROSS)),
               Effect::Load(Launch { revision, rules: Rules::DUEL }));
    for _ in 0..40 {
        assert_eq!(host.update(&mut room, pad(btn::CROSS)), Effect::None);
    }
    assert_eq!(tap(&mut host, &mut room, btn::START), Effect::None);
}

#[test]
fn start_requires_a_guest_and_two_confirmations_and_ignores_r() {
    let mut room = Lobby::new();
    let mut host = Controller::new(Seat::Host, pad(0));
    assert_eq!(tap(&mut host, &mut room, btn::START), Effect::Blocked(Block::MissingGuest));
    room.set_guest_present(true);
    assert_eq!(tap(&mut host, &mut room, btn::R), Effect::None);
    assert!(!room.is_ready(Seat::Host));
    focus(&mut host, &mut room, Row::Start);
    assert_eq!(tap(&mut host, &mut room, btn::CROSS), Effect::Blocked(Block::NotReady));
    room.set_ready(Seat::Guest, room.revision(), true).unwrap();
    assert_eq!(tap(&mut host, &mut room, btn::START), Effect::Blocked(Block::NotReady));
    room.set_ready(Seat::Host, room.revision(), true).unwrap();
    assert!(matches!(tap(&mut host, &mut room, btn::START), Effect::Load(_)));
}

#[test]
fn guest_can_inspect_but_cannot_edit_or_start() {
    let (mut room, _, mut guest) = paired();
    let rev = room.revision();
    assert_eq!(tap(&mut guest, &mut room, btn::START), Effect::Blocked(Block::HostOnly));
    assert!(!guest.rows().contains(&Row::Start));
    focus(&mut guest, &mut room, Row::Rules);
    tap(&mut guest, &mut room, btn::CROSS);
    assert!(!guest.rows().contains(&Row::Apply));
    for row in [Row::Map, Row::Mode, Row::Score, Row::Bots] {
        focus(&mut guest, &mut room, row);
        assert_eq!(tap(&mut guest, &mut room, btn::RIGHT), Effect::Blocked(Block::HostOnly));
    }
    assert_eq!(guest.displayed_rules(&room), Rules::DUEL);
    assert_eq!(room.revision(), rev);
    assert_eq!(tap(&mut guest, &mut room, btn::CIRCLE), Effect::Back);
    assert_eq!(guest.page(), Page::Room);
}

#[test]
fn apply_commits_once_and_discard_preserves_offline_and_room_settings() {
    let offline = MenuState::new(MenuScreen::MultiplayerSetup, u16::MAX, false);
    let saved = (offline.mp_config, offline.selected_difficulty);
    let (mut room, mut host, mut guest) = paired();
    tap(&mut host, &mut room, btn::CROSS);
    tap(&mut guest, &mut room, btn::CROSS);
    let rev = room.revision();
    focus(&mut host, &mut room, Row::Rules);
    tap(&mut host, &mut room, btn::CROSS);
    tap(&mut host, &mut room, btn::RIGHT);
    assert_eq!(host.displayed_rules(&room).map, Map::BloodGulch);
    assert_eq!(guest.displayed_rules(&room), Rules::DUEL);
    assert_eq!(tap(&mut host, &mut room, btn::START), Effect::None);
    tap(&mut host, &mut room, btn::CIRCLE);
    assert_eq!(host.displayed_rules(&room), Rules::DUEL);
    assert_eq!(room.can_start(Seat::Host), Ok(()));
    tap(&mut host, &mut room, btn::CROSS);
    focus(&mut host, &mut room, Row::Score);
    tap(&mut host, &mut room, btn::LEFT);
    focus(&mut host, &mut room, Row::Bots);
    assert!(!host.rows().contains(&Row::Difficulty));
    tap(&mut host, &mut room, btn::CROSS);
    focus(&mut host, &mut room, Row::Count);
    tap(&mut host, &mut room, btn::LEFT);
    focus(&mut host, &mut room, Row::Difficulty);
    tap(&mut host, &mut room, btn::RIGHT);
    assert_eq!(host.displayed_rules(&room).bots, Bots::One(Difficulty::Heroic));
    focus(&mut host, &mut room, Row::Mode);
    tap(&mut host, &mut room, btn::RIGHT);
    assert!(!host.rows().contains(&Row::Count));
    focus(&mut host, &mut room, Row::Apply);
    assert_eq!(room.revision(), rev);
    assert_eq!(tap(&mut host, &mut room, btn::CROSS), Effect::RulesChanged);
    assert_eq!(room.revision(), rev + 1);
    assert_eq!(room.rules().score_limit, 50);
    assert_eq!(room.rules().mode, MpMode::TeamSlayer);
    assert_eq!(room.rules().bots, Bots::Two(Difficulty::Heroic));
    assert!(!room.is_ready(Seat::Host) && !room.is_ready(Seat::Guest));
    assert_eq!((offline.mp_config, offline.selected_difficulty), saved);
}

#[test]
fn held_direction_does_not_repeat_the_quick_bot_toggle() {
    let (mut room, mut host, _) = paired();
    focus(&mut host, &mut room, Row::Bots);
    let rev = room.revision();
    assert_eq!(host.update(&mut room, pad(btn::RIGHT)), Effect::RulesChanged);
    for _ in 0..30 {
        assert_eq!(host.update(&mut room, pad(btn::RIGHT)), Effect::None);
    }
    assert_eq!(room.rules().bot_counts(), [1, 1]);
    assert_eq!(room.revision(), rev + 1);
    host.update(&mut room, pad(0));
    assert_eq!(tap(&mut host, &mut room, btn::LEFT), Effect::RulesChanged);
    assert_eq!(room.rules(), Rules::DUEL);
}

#[test]
fn departing_guest_invalidates_draft_before_apply() {
    let (mut room, mut host, _) = paired();
    focus(&mut host, &mut room, Row::Rules);
    tap(&mut host, &mut room, btn::CROSS);
    tap(&mut host, &mut room, btn::RIGHT);
    focus(&mut host, &mut room, Row::Apply);
    room.set_guest_present(false);
    assert_eq!(tap(&mut host, &mut room, btn::CROSS), Effect::Blocked(Block::StaleRevision));
    assert_eq!(host.page(), Page::Room);
    assert_eq!(room.rules(), Rules::DUEL);
    assert_eq!(room.can_start(Seat::Host), Err(Block::MissingGuest));
}

#[test]
fn analog_navigation_repeats_and_leaving_requires_confirmation() {
    let (mut room, mut host, _) = paired();
    let down = InputTick { ly: 255, ..pad(0) };
    assert_eq!(host.update(&mut room, down), Effect::Moved);
    for _ in 0..11 { assert_eq!(host.update(&mut room, down), Effect::None); }
    assert_eq!(host.focused(), Row::Bots);
    assert_eq!(host.update(&mut room, down), Effect::Moved);
    assert_eq!(host.focused(), Row::Rules);
    tap(&mut host, &mut room, btn::CIRCLE);
    assert_eq!(host.focused(), Row::Stay);
    assert_eq!(tap(&mut host, &mut room, btn::CROSS), Effect::Back);
    assert_eq!(host.page(), Page::Room);
    tap(&mut host, &mut room, btn::CIRCLE);
    tap(&mut host, &mut room, btn::DOWN);
    assert_eq!(tap(&mut host, &mut room, btn::CROSS), Effect::Leave);
}
