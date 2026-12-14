//! Fixed 480 x 272 layout. The PSP draws each item immediately with the
//! existing menu primitives. No command buffer, strings or textures allocated.
use super::input::{Controller, Page, Row};
use super::{Block, Bots, Lobby, Rules, Seat};
use crate::{MenuScreen, MenuState};
use pack_format::campaign::{MpMode, BATTLE_CREEK_MISSION_ID};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ink { Label, Selected, Header, Muted, Gold }

#[derive(Clone, Copy, Debug)]
pub enum Draw<'a> {
    Header(&'static str),
    Panel(i16, i16, i16, i16),
    Focus(i16, i16, i16, i16),
    Text(i16, i16, Ink, &'a str),
}

use Draw::*;
use Ink::{Gold, Label, Muted, Selected};

pub(super) fn block_message(reason: Block) -> &'static str {
    match reason {
        Block::MissingGuest => "SECOND HUMAN PLAYER REQUIRED",
        Block::HostOnly => "HOST ONLY",
        Block::InvalidRules => "CHECK MATCH RULES",
        Block::MapUnavailable => "OTHER MAP NOT INSTALLED",
        Block::StaleRevision => "ROOM CHANGED - REVIEW RULES",
        Block::NotReady => "BOTH PLAYERS MUST BE READY",
        Block::Loading => "LOADING MATCH",
    }
}

fn map_name(r: Rules) -> &'static str {
    if r.map_id == BATTLE_CREEK_MISSION_ID { "BATTLE CREEK" } else { "BLOOD GULCH" }
}

fn mode(r: Rules) -> &'static str {
    if r.mode == MpMode::TeamSlayer { "TEAM SLAYER" } else { "SLAYER" }
}

fn target(r: Rules) -> &'static str {
    match r.score_limit { 15 => "FIRST TO 15", 25 => "FIRST TO 25", _ => "FIRST TO 50" }
}

fn bot_level(bots: Bots) -> &'static str {
    match bots {
        Bots::Off => "OFF",
        Bots::One(d) | Bots::Two(d) => d.name(),
    }
}

fn roster(r: Rules) -> &'static str {
    match r.bots {
        Bots::Off => "1V1  /  NO BOTS",
        Bots::One(_) => "2 HUMANS + 1 BOT",
        Bots::Two(_) if r.mode == MpMode::TeamSlayer => "2V2  /  1 BOT PER SIDE",
        Bots::Two(_) => "2 HUMANS + 2 BOTS",
    }
}

fn home(menu: &MenuState, draw: &mut impl FnMut(Draw<'_>)) {
    draw(Header("MULTIPLAYER"));
    draw(Panel(42, 59, 438, 186));
    let choices = [
        ("LOCAL PRACTICE", "PLAY OFFLINE WITH OR WITHOUT BOTS"),
        ("HOST AD HOC", "SET UP A LOBBY - RADIO OFFLINE"),
        ("JOIN AD HOC", "JOIN UNAVAILABLE - NETWORKING PENDING"),
        ("BACK", "RETURN TO MAIN MENU"),
    ];
    for (i, (label, _)) in choices.iter().enumerate() {
        let y = 71 + i as i16 * 29;
        let selected = menu.cursor == i;
        if selected { draw(Focus(51, y - 3, 429, y + 18)); }
        draw(Text(65, y, if selected { Selected } else { Label }, label));
        if i == 1 { draw(Text(298, y, Gold, "SETUP ONLY")); }
        if i == 2 { draw(Text(298, y, Muted, "UNAVAILABLE")); }
    }
    let hint = if menu.status_str().is_empty() { choices[menu.cursor].1 } else { menu.status_str() };
    draw(Panel(42, 193, 438, 227));
    draw(Text(57, 202, Gold, hint));
    draw(Text(43, 247, Muted, "[X] SELECT    [O] BACK"));
}

fn room(room: &Lobby, c: &Controller, draw: &mut impl FnMut(Draw<'_>)) {
    let r = room.rules();
    draw(Header("AD HOC LOBBY"));
    draw(Panel(20, 44, 460, 73));
    draw(Text(32, 51, Selected, map_name(r)));
    draw(Text(185, 51, Ink::Header, mode(r)));
    draw(Text(339, 51, Ink::Header, target(r)));

    draw(Panel(20, 78, 257, 200));
    draw(Text(32, 85, Ink::Header, "HUMAN SEATS"));
    draw(Text(32, 106, Label, "HOST"));
    draw(Text(114, 106, Selected, if room.is_ready(Seat::Host) { "READY" } else { "YOU" }));
    draw(Text(32, 126, Label, "GUEST"));
    let guest = if !room.has_guest() { "OPEN" } else if room.is_ready(Seat::Guest) {
        "READY"
    } else { "WAITING" };
    draw(Text(114, 126, Gold, guest));
    draw(Text(32, 152, Ink::Header, "MATCH FORMAT"));
    draw(Text(32, 173, Selected, roster(r)));

    draw(Panel(262, 78, 460, 200));
    for (i, row) in c.rows().iter().copied().enumerate() {
        let y = 86 + i as i16 * 22;
        let label = match row {
            Row::Ready if room.is_ready(c.seat()) => "UNREADY",
            Row::Ready => "READY",
            Row::Bots if r.bots == Bots::Off => "BOTS   < OFF >",
            Row::Bots => "BOTS   < ON >",
            Row::Rules => "EDIT RULES",
            Row::Start => "START MATCH",
            Row::Leave => "LEAVE",
            _ => continue,
        };
        let disabled = (row == Row::Start && room.can_start(c.seat()).is_err())
            || (row == Row::Ready && !room.has_guest());
        let color = if c.focused() == row {
            draw(Focus(268, y - 2, 454, y + 17));
            Selected
        } else if disabled { Muted } else { Label };
        draw(Text(278, y, color, label));
    }
}

fn rules(c: &Controller, r: Rules, draw: &mut impl FnMut(Draw<'_>)) {
    draw(Header("MATCH RULES"));
    draw(Panel(30, 44, 450, 200));
    for (i, row) in c.rows().iter().copied().enumerate() {
        let y = 50 + i as i16 * 18;
        let (label, value) = match row {
            Row::Map => ("MAP", map_name(r)),
            Row::Mode => ("MODE", mode(r)),
            Row::Score => ("SCORE LIMIT", target(r)),
            Row::Bots => ("BOTS", if r.bots == Bots::Off { "OFF" } else { "ON" }),
            Row::Count => ("BOT COUNT", if matches!(r.bots, Bots::One(_)) { "1" } else { "2" }),
            Row::Difficulty => ("BOT DIFFICULTY", bot_level(r.bots)),
            Row::Apply => ("APPLY RULES", ""),
            Row::Back => ("DISCARD / BACK", ""),
            _ => continue,
        };
        let selected = row == c.focused();
        if selected { draw(Focus(38, y - 2, 442, y + 17)); }
        draw(Text(51, y, if selected { Selected } else { Label }, label));
        if !value.is_empty() { draw(Text(252, y, Gold, value)); }
    }
}

fn confirm_leave(c: &Controller, draw: &mut impl FnMut(Draw<'_>)) {
    draw(Header("LEAVE LOBBY?"));
    draw(Panel(66, 73, 414, 184));
    draw(Text(82, 86, Gold, "LEAVING CLEARS THIS ROOM'S RULES"));
    for (i, row) in c.rows().iter().copied().enumerate() {
        let y = 118 + i as i16 * 28;
        let selected = row == c.focused();
        if selected { draw(Focus(76, y - 2, 404, y + 18)); }
        draw(Text(89, y, if selected { Selected } else { Label },
                  if row == Row::Stay { "STAY" } else { "LEAVE LOBBY" }));
    }
    draw(Text(66, 247, Muted, "[X] SELECT    [O] STAY"));
}

pub fn draw_frontend(menu: &MenuState, mut draw: impl FnMut(Draw<'_>)) {
    if menu.screen == MenuScreen::MultiplayerHome {
        return home(menu, &mut draw);
    }
    let Some((state, c)) = &menu.room else { return };
    let (hint, buttons) = match c.page() {
        Page::ConfirmLeave => return confirm_leave(c, &mut draw),
        Page::Room => {
            room(state, c, &mut draw);
            let reason = state.can_start(c.seat()).err().map(block_message).unwrap_or("READY");
            (reason, "[X] SELECT    [O] LEAVE")
        }
        Page::Rules => {
            let r = c.displayed_rules(state);
            rules(c, r, &mut draw);
            (roster(r), "[LEFT/RIGHT] EDIT    [X] SELECT    [O] DISCARD")
        }
    };
    draw(Panel(20, 205, 460, 239));
    draw(Text(31, 214, Gold, if menu.status_str().is_empty() { hint } else { menu.status_str() }));
    draw(Text(316, 214, Muted, "SETUP ONLY"));
    draw(Text(23, 247, Muted, buttons));
}
