//! Fixed 480 x 272 layout. The PSP draws each item immediately with the
//! existing menu primitives. No command buffer, strings or textures allocated.
use super::input::{Controller, Page, Row};
use super::network::{Display, Page as NetPage};
use super::{Block, Bots, Lobby, Rules, Seat};
use crate::{MenuScreen, MenuState};
use pack_format::campaign::MpMode;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ink { Label, Selected, Header, Muted, Gold }

#[derive(Clone, Copy, Debug)]
pub enum Draw<'a> {
    Header(&'static str),
    Panel(i16, i16, i16, i16),
    Focus(i16, i16, i16, i16),
    Text(i16, i16, Ink, &'a str),
    MapThumb(i16, i16, i16, i16, u8),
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
    if r.map == super::Map::BattleCreek { "BATTLE CREEK" } else { "BLOOD GULCH" }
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
    let live = menu.network.is_some();
    let choices = [
        ("LOCAL PRACTICE", "PLAY OFFLINE WITH OR WITHOUT BOTS"),
        ("HOST AD HOC", if live { "OPEN A TWO PLAYER ROOM" } else { "SET UP A LOBBY - RADIO OFFLINE" }),
        ("JOIN AD HOC", if live { "FIND A ROOM AND CHOOSE A HOST" } else { "JOIN UNAVAILABLE - NETWORKING PENDING" }),
        ("BACK", "RETURN TO MAIN MENU"),
    ];
    for (i, (label, _)) in choices.iter().enumerate() {
        let y = 71 + i as i16 * 29;
        let selected = menu.cursor == i;
        if selected { draw(Focus(51, y - 3, 429, y + 18)); }
        draw(Text(65, y, if selected { Selected } else { Label }, label));
        if i == 1 { draw(Text(298, y, Gold, if live { "1V1" } else { "SETUP ONLY" })); }
        if i == 2 { draw(Text(298, y, if live { Gold } else { Muted }, if live { "SCAN" } else { "UNAVAILABLE" })); }
    }
    let hint = if menu.status_str().is_empty() { choices[menu.cursor].1 } else { menu.status_str() };
    draw(Panel(42, 193, 438, 227));
    draw(Text(57, 202, Gold, hint));
    draw(Text(43, 247, Muted, "[X] SELECT    [O] BACK"));
}

fn room(room: &Lobby, c: &Controller, net: Option<&Display>, draw: &mut impl FnMut(Draw<'_>)) {
    let r = room.rules();
    draw(Header("AD HOC LOBBY"));
    draw(Panel(20, 44, 460, 73));
    draw(Text(32, 51, Selected, map_name(r)));
    draw(Text(185, 51, Ink::Header, mode(r)));
    draw(Text(339, 51, Ink::Header, target(r)));

    draw(Panel(20, 78, 257, 200));
    if let Some(net) = net {
        draw(Text(32, 85, Ink::Header, "ROOM"));
        draw(Text(114, 85, Gold, net.code.text()));
    } else { draw(Text(32, 85, Ink::Header, "HUMAN SEATS")); }
    draw(Text(32, 106, Label, "HOST"));
    draw(Text(114, 106, Selected, if room.is_ready(Seat::Host) { "READY" } else if c.seat() == Seat::Host { "YOU" } else { "WAITING" }));
    draw(Text(32, 126, Label, "GUEST"));
    let guest = if !room.has_guest() { "OPEN" } else if room.is_ready(Seat::Guest) {
        "READY"
    } else if c.seat() == Seat::Guest { "YOU" } else { "WAITING" };
    draw(Text(114, 126, Gold, guest));
    draw(Text(32, 152, Ink::Header, if room.last_result().is_some() { "LAST ROUND" } else { "MATCH FORMAT" }));
    if let Some(res) = room.last_result() {
        let mut buf = [0u8; 32];
        let winner = if res.winner == Seat::Host { "HOST WON" } else { "GUEST WON" };
        let line = format_score(&mut buf, winner, res.kills[0], res.kills[1]);
        draw(Text(32, 173, Gold, line));
    } else {
        draw(Text(32, 173, Selected, roster(r)));
    }

    let playable = net.is_some_and(|n| n.playable);
    draw(Panel(262, 78, 460, 200));
    for (i, row) in c.rows().iter().copied().enumerate() {
        let y = 86 + i as i16 * 22;
        let label = match row {
            Row::Ready if room.is_ready(c.seat()) => "UNREADY",
            Row::Ready => "READY",
            Row::Bots if c.limits().is_some_and(|m| !m.capabilities.bots) => "BOTS   OFF",
            Row::Bots if r.bots == Bots::Off => "BOTS   < OFF >",
            Row::Bots => "BOTS   < ON >",
            Row::Rules if c.seat() == Seat::Guest => "VIEW RULES",
            Row::Rules => "EDIT RULES",
            Row::Start if net.is_some() && !playable => "PLAY LOCKED",
            Row::Start => "START MATCH",
            Row::Leave => "LEAVE",
            _ => continue,
        };
        let disabled = (row == Row::Start && ((net.is_some() && !playable) || room.can_start(c.seat()).is_err()))
            || (row == Row::Bots && c.limits().is_some_and(|m| !m.capabilities.bots))
            || (row == Row::Ready && !room.has_guest());
        let color = if c.focused() == row {
            draw(Focus(268, y - 2, 454, y + 17));
            Selected
        } else if disabled { Muted } else { Label };
        draw(Text(278, y, color, label));
    }
}

fn format_score<'a>(buf: &'a mut [u8; 32], prefix: &'a str, a: u16, b: u16) -> &'a str {
    let mut n = 0usize;
    let push_bytes = |dst: &mut [u8; 32], idx: &mut usize, src: &[u8]| {
        for &c in src {
            if *idx < dst.len() { dst[*idx] = c; *idx += 1; }
        }
    };
    let push_num = |dst: &mut [u8; 32], idx: &mut usize, mut v: u16| {
        let mut tmp = [0u8; 5];
        let mut k = 0usize;
        if v == 0 {
            tmp[0] = b'0';
            k = 1;
        } else {
            while v > 0 && k < tmp.len() {
                tmp[k] = b'0' + (v % 10) as u8;
                v /= 10;
                k += 1;
            }
        }
        while k > 0 {
            k -= 1;
            if *idx < dst.len() { dst[*idx] = tmp[k]; *idx += 1; }
        }
    };
    push_bytes(buf, &mut n, prefix.as_bytes());
    push_bytes(buf, &mut n, b"  ");
    push_num(buf, &mut n, a);
    push_bytes(buf, &mut n, b"-");
    push_num(buf, &mut n, b);
    core::str::from_utf8(&buf[..n]).unwrap_or(prefix)
}

fn loading_screen(room: &Lobby, net: Option<&Display>, draw: &mut impl FnMut(Draw<'_>)) {
    let r = room.rules();
    draw(Header("LOADING MATCH"));
    draw(Panel(28, 44, 452, 73));
    draw(Text(43, 51, Selected, map_name(r)));
    draw(Text(210, 51, Ink::Header, mode(r)));
    draw(Text(339, 51, Gold, target(r)));
    draw(Panel(28, 79, 452, 203));
    let (headline, detail) = match room.load_status() {
        Some(_) if room.load_failure().is_some() => ("CANCELLING MATCH", "RETURNING TO LOBBY"),
        Some(st) if st.confirmed => ("BOTH PLAYERS READY", "STARTING MATCH"),
        Some(st) if st.local_loaded => ("MAP LOADED", "WAITING FOR OTHER PLAYER"),
        _ => ("LOADING MAP FILES", "VERIFYING SHARED MAP DATA"),
    };
    draw(Text(46, 102, Selected, headline));
    draw(Text(46, 128, Label, detail));
    if let Some(net) = net {
        draw(Text(46, 146, Ink::Header, "ROOM"));
        draw(Text(114, 146, Gold, net.code.text()));
    }
    draw(MapThumb(314, 88, 442, 184, r.map as u8));
    draw(Focus(36, 168, 302, 191));
    draw(Text(46, 170, Selected, "[O] CANCEL"));
    draw(Panel(28, 207, 452, 237));
    draw(Text(43, 213, Gold, "STAYING CONNECTED TO ROOM"));
    draw(Text(30, 247, Muted, "[O] CANCEL"));
}

fn rules(c: &Controller, r: Rules, draw: &mut impl FnMut(Draw<'_>)) {
    draw(Header("MATCH RULES"));
    draw(Panel(20, 44, 308, 200));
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
        if selected { draw(Focus(26, y - 2, 302, y + 17)); }
        draw(Text(34, y, if selected { Selected } else { Label }, label));
        if !value.is_empty() { draw(Text(184, y, Gold, value)); }
    }
    draw(Panel(314, 44, 460, 200));
    draw(MapThumb(324, 54, 450, 148, r.map as u8));
    draw(Text(324, 158, Ink::Header, map_name(r)));
    let tag = if r.map == super::Map::BloodGulch { "VEHICLES" } else { "CANYON" };
    draw(Text(324, 176, Muted, tag));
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
    if let Some(display) = &menu.network {
        if display.page != NetPage::Room { return browser(display, &mut draw); }
    }
    let Some((state, c)) = &menu.room else { return };
    if state.loading() {
        return loading_screen(state, menu.network.as_ref(), &mut draw);
    }
    let (hint, buttons) = match c.page() {
        Page::ConfirmLeave => return confirm_leave(c, &mut draw),
        Page::Room => {
            room(state, c, menu.network.as_ref(), &mut draw);
            let reason = if menu.network.is_none() {
                state.can_start(c.seat()).err().map(block_message).unwrap_or("READY")
            } else if !state.has_guest() { "WAITING FOR GUEST" }
            else if state.can_start(Seat::Host).is_ok() { "BOTH PLAYERS READY" }
            else if state.is_ready(c.seat()) { "WAITING FOR OTHER PLAYER" }
            else { "CONFIRM WHEN READY" };
            (reason, "[X] SELECT    [O] LEAVE")
        }
        Page::Rules => {
            let r = c.displayed_rules(state);
            rules(c, r, &mut draw);
            if c.seat() == Seat::Guest { (roster(r), "[O] BACK") }
            else { (roster(r), "[LEFT/RIGHT] EDIT    [X] SELECT    [O] DISCARD") }
        }
    };
    draw(Panel(20, 205, 460, 239));
    draw(Text(31, 214, Gold, if menu.status_str().is_empty() { hint } else { menu.status_str() }));
    if menu.network.is_some() {
        draw(Text(357, 214, Muted, if c.seat() == Seat::Guest { "GUEST" } else { "HOST" }));
    } else { draw(Text(316, 214, Muted, "SETUP ONLY")); }
    draw(Text(23, 247, Muted, buttons));
}

fn browser(net: &Display, draw: &mut impl FnMut(Draw<'_>)) {
    use NetPage::*;
    let rooms = net.page == Rooms;
    let browsing = matches!(net.page, Rooms | Peers);
    let title = match net.page {
        Rooms | Scanning => "FIND A ROOM",
        Peers => "CHOOSE HOST",
        Offer(_) | Accepting => "REVIEW MATCH",
        _ if net.side == Seat::Host => "HOST AD HOC",
        _ => "JOIN AD HOC",
    };
    draw(Header(title));
    draw(Panel(28, 44, 452, 73));
    let sub = match net.page {
        Preparing => "CHECKING MAP FILES",
        Opening => "STARTING NETWORK",
        Scanning => "SCANNING FOR ROOMS",
        Rooms => "AD HOC ROOMS",
        Peers => "PLAYERS IN ROOM",
        Connecting => "CONNECTING",
        Contact => "CONTACTING HOST",
        Offer(_) => "HOST OFFER",
        Accepting => "CONFIRMING SEAT",
        Room => return,
    };
    draw(Text(43, 51, Ink::Header, sub));
    draw(Text(319, 51, Gold, net.code.text()));
    draw(Panel(28, 79, 452, 203));
    if let Offer(rules) = net.page {
        draw(Text(44, 89, Ink::Header, map_name(rules)));
        draw(Text(44, 115, Label, mode(rules)));
        draw(Text(239, 115, Gold, target(rules)));
        draw(Text(44, 140, Label, roster(rules)));
        draw(Focus(36, 168, 444, 191));
        draw(Text(47, 170, Selected, "ACCEPT MATCH"));
    } else if browsing && net.rows[0].is_some() {
        for (i, row) in net.rows.iter().enumerate() {
            let Some((label, detail)) = row else { break };
            let y = 86 + i as i16 * 23;
            let selected = net.focus == Some(i);
            if selected { draw(Focus(36, y - 2, 444, y + 18)); }
            let name = if label.text().is_empty() { "PLAYER" } else { label.text() };
            draw(Text(46, y, if selected { Selected } else { Label }, name));
            draw(Text(313, y, Gold, detail.text()));
        }
    } else {
        let message = match net.page {
            Preparing => "READING INSTALLED MAPS",
            Rooms => "NO ROOMS FOUND",
            Peers => "WAITING FOR A HOST",
            Scanning => "LOOKING FOR NEARBY PLAYERS",
            Contact | Accepting => "WAITING FOR HOST REPLY",
            _ => "PLEASE WAIT",
        };
        draw(Text(46, 106, Label, message));
        draw(Focus(36, 164, 444, 188));
        draw(Text(46, 167, Selected, if rooms { "SCAN AGAIN" } else { "[O] CANCEL" }));
    }
    draw(Panel(28, 207, 452, 237));
    let hint = match net.page {
        Rooms if net.more => "UP / DOWN TO BROWSE MORE ROOMS",
        Rooms => "MATCH THE HOST'S ROOM CODE",
        Peers if net.focus.is_none() && net.rows[0].is_some() => "LIST CHANGED - SELECT A PLAYER",
        Peers if net.more => "UP / DOWN TO BROWSE MORE PLAYERS",
        Peers => "SELECT THE PLAYER HOSTING",
        Offer(_) => "CONFIRM THE HOST'S RULES",
        _ => "LOCAL AD HOC   /   LOBBY ONLY",
    };
    if net.page == Peers && net.focus.is_none() && net.rows[0].is_some() {
        draw(Focus(35, 211, 445, 233));
    }
    draw(Text(43, 213, Gold, hint));
    let keys = if net.page == Peers && net.focus.is_none() { "[UP/DOWN] CHOOSE    [O] CANCEL" }
        else if browsing { "[X] SELECT    [SQUARE] RESCAN    [O] CANCEL" }
        else if matches!(net.page, Offer(_)) { "[X] ACCEPT    [O] CANCEL" }
        else { "[O] CANCEL" };
    draw(Text(30, 247, Muted, keys));
}
