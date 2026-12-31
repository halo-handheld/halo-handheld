//! Fixed 480 x 272 layout. The PSP draws each item immediately with the
//! existing menu primitives. No command buffer, strings or textures allocated.
use super::input::{Controller, Page, Row};
use super::network::{Display, Page as NetPage};
use super::{ArenaRoster, Block, Bots, Lobby, Rules, Seat, LOBBY_CHAT_PRESETS};
use crate::{MenuScreen, MenuState};
use halo_net::discovery::ScanProgress;
use pack_format::campaign::MpMode;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ink { Label, Selected, Header, Muted, Gold, Good, Slow }

#[derive(Clone, Copy, Debug)]
pub enum Draw<'a> {
    Header(&'static str),
    Panel(i16, i16, i16, i16),
    Focus(i16, i16, i16, i16),
    Text(i16, i16, Ink, &'a str),
    Column(i16, i16, i16, Ink, &'a str),
    /// `(x, y, max_w, sender_ink, sender, body)` colored `SENDER: BODY` lobby chat line.
    ChatLine(i16, i16, i16, Ink, &'a str, &'a str),
    MapThumb(i16, i16, i16, i16, u8),
    /// `(cx, cy, emblem_id, armor_color)` Spartan emblem badge drawn in lobby rows.
    Emblem(i16, i16, u8, u8),
    /// `(x, y)` compact gold padlock icon for password-protected servers.
    LockIcon(i16, i16),
    /// Vertical browser-style scrollbar `(x, y0, y1, offset, visible, total)` shown when `total > visible`.
    ScrollBar { x: i16, y0: i16, y1: i16, offset: u16, visible: u16, total: u16 },
    /// Animated Halo orbital ring spinner indicating active background network/loading work.
    Spinner { cx: i16, cy: i16, radius: i16 },
    /// Multi-step horizontal progress indicator (`active` in `0..total`).
    StepBar { x: i16, y: i16, w: i16, active: u8, total: u8 },
}

/// Fit a remote label using the active font's actual advances.
pub fn fit_column(mut text: &str, width: i16, measure: impl Fn(&str) -> i16) -> &str {
    while !text.is_empty() && measure(text) > width {
        text = &text[..text.char_indices().next_back().unwrap().0];
    }
    text
}

use Draw::*;
use Ink::{Gold, Label, Muted, Selected};

/// Single integration seam for the Warmup Arena flag carried by the roster.
///
/// INTEGRATION (warmup-server `ArenaRoster.warmup: bool` merge): replace the
/// body with `ar.warmup`. Every Warmup lobby surface below keys off this one
/// function (or the explicit `warmup` override used by layout tests).
pub fn roster_warmup(ar: &ArenaRoster) -> bool {
    ar.warmup
}

/// Warmup headline for the lobby roster panel (`<= 30` chars so it never clips
/// the 290px roster panel with either the fallback or retail font).
pub fn format_warmup_header(buf: &mut [u8; 32], count: u8, needed: u8) -> &str {
    let mut n = 0usize;
    let mut push = |bytes: &[u8]| {
        for &b in bytes {
            if n < buf.len() { buf[n] = b; n += 1; }
        }
    };
    if count >= needed {
        push(b"WARMUP - NOT SCORED");
    } else {
        push(b"WARMUP  [ ");
        push(&[b'0' + count.min(9), b'/', b'0' + needed.min(9)]);
        push(b" PLAYERS ]");
    }
    core::str::from_utf8(&buf[..n]).unwrap_or("WARMUP")
}

/// Footer reason line shown under the roster while the arena is in Warmup.
pub fn warmup_reason(countdown_secs: u8) -> &'static str {
    if countdown_secs > 0 {
        "MATCH STARTING - WARMUP ENDS"
    } else {
        "WARMUP: NOT SCORED, 2+ START MATCH"
    }
}

pub(super) fn block_message(reason: Block) -> &'static str {
    block_message_for(reason, false, false)
}

pub(super) fn block_message_for(reason: Block, dedicated: bool, on_rules_page: bool) -> &'static str {
    match reason {
        Block::MissingGuest if dedicated => "2+ PLAYERS REQUIRED",
        Block::MissingGuest => "SECOND HUMAN PLAYER REQUIRED",
        Block::HostOnly if dedicated && on_rules_page => "SERVER CONTROLS MATCH RULES",
        Block::HostOnly if dedicated => "MATCH AUTO-STARTS WHEN READY",
        Block::HostOnly => "HOST ONLY",
        Block::InvalidRules => "CHECK MATCH RULES",
        Block::MapUnavailable => "OTHER MAP NOT INSTALLED",
        Block::StaleRevision => "ROOM CHANGED - REVIEW RULES",
        Block::NotReady if dedicated => "PLAYERS MUST BE READY",
        Block::NotReady => "BOTH PLAYERS MUST BE READY",
        Block::Loading => "LOADING MATCH",
    }
}

fn map_name(r: Rules) -> &'static str {
    match r.map {
        super::Map::BattleCreek => "BATTLE CREEK",
        super::Map::BloodGulch => "BLOOD GULCH",
        super::Map::HangEmHigh => "HANG 'EM HIGH",
        super::Map::ChillOut => "CHILL OUT",
        super::Map::Wizard => "WIZARD",
        super::Map::Damnation => "DAMNATION",
        super::Map::Sidewinder => "SIDEWINDER",
        super::Map::FirefightHalo => "HALO",
        super::Map::FirefightSpark => "343 GUILTY SPARK",
    }
}

fn mode(r: Rules) -> &'static str {
    r.mode.short_name()
}

fn mode_summary(r: Rules) -> &'static str {
    match r.variant {
        pack_format::campaign::MpVariant::Classic => mode(r),
        v => v.short_name(),
    }
}

fn target(r: Rules) -> &'static str {
    match (r.mode, r.score_limit) {
        (MpMode::CaptureTheFlag, 3) => "FIRST TO 3",
        (MpMode::CaptureTheFlag, 5) => "FIRST TO 5",
        (MpMode::CaptureTheFlag, _) => "FIRST TO 10",
        (MpMode::KingOfTheHill | MpMode::CrazyKing | MpMode::Oddball | MpMode::TeamOddball, 60) => "60 SECONDS",
        (MpMode::KingOfTheHill | MpMode::CrazyKing | MpMode::Oddball | MpMode::TeamOddball, 120) => "120 SECONDS",
        (MpMode::KingOfTheHill | MpMode::CrazyKing | MpMode::Oddball | MpMode::TeamOddball, _) => "180 SECONDS",
        (MpMode::Firefight, _) => "ENDLESS",
        (_, 15) => "FIRST TO 15",
        (_, 25) => "FIRST TO 25",
        _ => "FIRST TO 50",
    }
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
        Bots::Two(_) if r.mode.is_team() => "2V2  /  1 BOT PER SIDE",
        Bots::Two(_) => "2 HUMANS + 2 BOTS",
    }
}

fn home(menu: &MenuState, draw: &mut impl FnMut(Draw<'_>)) {
    draw(Header("MULTIPLAYER"));
    draw(Panel(42, 55, 438, 189));
    let live = menu.network.is_some();
    let relay = menu.server.legacy_relay;
    let choices = [
        ("LOCAL PRACTICE", "PLAY OFFLINE WITH OR WITHOUT BOTS"),
        ("SERVER BROWSER", if menu.server.browser.enabled { "BROWSE LIVE SERVERS OR JOIN BY IP" } else { "JOIN A SERVER BY IP ADDRESS" }),
        (if relay {"HOST RELAY"} else {"HOST AD HOC"}, if live { "OPEN A TWO PLAYER ROOM" } else { "SET UP A LOBBY - RADIO OFFLINE" }),
        (if relay {"JOIN RELAY"} else {"JOIN AD HOC"}, if live { "FIND A ROOM AND CHOOSE A HOST" } else { "JOIN UNAVAILABLE - NETWORKING PENDING" }),
        ("PLAYER OPTIONS", "EDIT CALLSIGN, VIEW STATS OR CUSTOMIZE ARMOR"),
        ("BACK", "RETURN TO MAIN MENU"),
    ];
    for (i, (label, _)) in choices.iter().enumerate() {
        let y = 60 + i as i16 * 21;
        let selected = menu.cursor == i;
        if selected { draw(Focus(51, y - 2, 429, y + 17)); }
        draw(Text(65, y, if selected { Selected } else { Label }, label));
        if i == 1 { draw(Text(298, y, Gold, if menu.server.browser.enabled { "BROWSE" } else { "DIRECT IP" })); }
        if i == 2 { draw(Text(298, y, Gold, if live { "1V1" } else { "SETUP ONLY" })); }
        if i == 3 { draw(Text(298, y, if live { Gold } else { Muted }, if live { "SCAN" } else { "UNAVAILABLE" })); }
        if i == 4 { draw(Text(298, y, Gold, menu.profile.as_str())); }
    }
    let hint = if menu.status_str().is_empty() {
        choices[menu.cursor.min(choices.len() - 1)].1
    } else {
        menu.status_str()
    };
    draw(Panel(42, 193, 438, 227));
    draw(Text(57, 202, Gold, hint));
    draw(Text(
        43,
        247,
        Muted,
        if menu.server.browser.enabled {
            "[X] SELECT    [SQUARE] QUICK JOIN    [O] BACK"
        } else {
            "[X] SELECT    [O] BACK"
        },
    ));
}

fn push_utf8_prefix(dst: &mut [u8], n: &mut usize, src: &str, max_bytes: usize) {
    let limit = max_bytes.min(dst.len());
    for ch in src.chars() {
        let clen = ch.len_utf8();
        if *n + clen > limit {
            break;
        }
        let mut enc = [0u8; 4];
        let s = ch.encode_utf8(&mut enc);
        dst[*n..*n + clen].copy_from_slice(s.as_bytes());
        *n += clen;
    }
}

fn format_host_label<'a>(buf: &'a mut [u8; 32], name: &str, tag: &str) -> &'a str {
    let mut n = 0usize;
    push_utf8_prefix(buf, &mut n, name, 13);
    push_service_tag(buf, &mut n, tag);
    push_utf8_prefix(buf, &mut n, " (HOST)", 32);
    core::str::from_utf8(&buf[..n]).unwrap_or("SPARTAN (HOST)")
}

/// Append ` [TAG]` (compact Reach / Halo 3 service tag) when `tag` is non-empty.
fn push_service_tag(dst: &mut [u8], n: &mut usize, tag: &str) {
    if !tag.is_empty() {
        push_utf8_prefix(dst, n, " [", 32);
        push_utf8_prefix(dst, n, tag, 32);
        push_utf8_prefix(dst, n, "]", 32);
    }
}

fn format_winner_label<'a>(buf: &'a mut [u8; 20], name: &str) -> &'a str {
    let mut n = 0usize;
    push_utf8_prefix(buf, &mut n, name, 13);
    push_utf8_prefix(buf, &mut n, " WON", 20);
    core::str::from_utf8(&buf[..n]).unwrap_or("WON")
}

/// Roster label: optional `[R] `/`[B] ` team prefix, callsign, then ` [TAG]` when a service tag is set.
fn format_tagged_name<'a>(buf: &'a mut [u8; 32], team: Option<u8>, name: &'a str, tag: &str) -> &'a str {
    let mut n = 0usize;
    if let Some(t) = team {
        push_utf8_prefix(buf, &mut n, if t == 0 { "[R] " } else { "[B] " }, 32);
    }
    push_utf8_prefix(buf, &mut n, name, 32);
    push_service_tag(buf, &mut n, tag);
    core::str::from_utf8(&buf[..n]).unwrap_or(name)
}

fn format_countdown<'a>(buf: &'a mut [u8; 24], secs: u8) -> &'a str {
    let mut n = 0usize;
    for &b in b"STARTING IN " {
        if n < buf.len() { buf[n] = b; n += 1; }
    }
    if secs >= 10 && n + 1 < buf.len() {
        buf[n] = b'0' + (secs / 10);
        buf[n + 1] = b'0' + (secs % 10);
        n += 2;
    } else if n < buf.len() {
        buf[n] = b'0' + secs;
        n += 1;
    }
    for &b in b"..." {
        if n < buf.len() { buf[n] = b; n += 1; }
    }
    core::str::from_utf8(&buf[..n]).unwrap_or("STARTING...")
}

fn format_map_vote_banner<'a>(buf: &'a mut [u8; 44], vs: super::MapVoteState) -> &'a str {
    let mut n = 0usize;
    let push = |dst: &mut [u8; 44], idx: &mut usize, src: &[u8]| {
        for &b in src {
            if *idx < dst.len() {
                dst[*idx] = b;
                *idx += 1;
            }
        }
    };
    push(buf, &mut n, b"VOTE ");
    let s = vs.seconds_left.min(99);
    if s >= 10 {
        push(buf, &mut n, &[b'0' + s / 10, b'0' + s % 10]);
    } else {
        push(buf, &mut n, &[b'0' + s]);
    }
    push(buf, &mut n, b"S:");
    for i in 0..vs.option_count() {
        let short = match super::Map::from_id(vs.options[i]) {
            Some(super::Map::BattleCreek) => b" CREEK:" as &[u8],
            Some(super::Map::BloodGulch) => b" GULCH:",
            Some(super::Map::HangEmHigh) => b" HANG:",
            Some(super::Map::ChillOut) => b" CHILL:",
            Some(super::Map::Wizard) => b" WIZ:",
            Some(super::Map::Damnation) => b" DAMN:",
            Some(super::Map::Sidewinder) => b" SIDE:",
            Some(super::Map::FirefightHalo) => b" HALO:",
            Some(super::Map::FirefightSpark) => b" SPARK:",
            None => continue,
        };
        push(buf, &mut n, short);
        let c = vs.counts[i].min(9);
        push(buf, &mut n, &[b'0' + c]);
    }
    core::str::from_utf8(&buf[..n]).unwrap_or("MAP VOTE OPEN")
}

fn format_arena_winner<'a>(buf: &'a mut [u8; 32], name: &str, kills: u16) -> &'a str {
    let mut n = 0usize;
    push_utf8_prefix(buf, &mut n, name, 13);
    push_utf8_prefix(buf, &mut n, " WON (", 32);
    let mut tmp = [0u8; 5];
    let mut k = 0usize;
    let mut v = kills;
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
        if n < buf.len() { buf[n] = tmp[k]; n += 1; }
    }
    for &b in b")" {
        if n < buf.len() { buf[n] = b; n += 1; }
    }
    core::str::from_utf8(&buf[..n]).unwrap_or("WINNER")
}

// The server validates roster masks and caps the arena at six seats.
fn ready_line(ar: &ArenaRoster, mode: MpMode) -> [u8; 25] {
    let mut line = *b"0/0 READY  RED 0   BLUE 0";
    line[0] += ar.ready_mask.count_ones() as u8;
    line[2] += ar.count;
    if mode.is_team() {
        let blue = ar.team_mask.count_ones() as u8;
        line[15] += ar.count - blue;
        line[24] += blue;
    } else {
        line[9..].fill(b' ');
    }
    line
}

fn format_short_count<'a>(buf: &'a mut [u8; 8], cur: u8, max: u8) -> &'a str {
    let mut n = 0usize;
    if cur < 10 { buf[n] = b'0' + cur; n += 1; }
    buf[n] = b'/'; n += 1;
    if max < 10 { buf[n] = b'0' + max; n += 1; }
    for &b in b" PLR" {
        if n < buf.len() { buf[n] = b; n += 1; }
    }
    core::str::from_utf8(&buf[..n]).unwrap_or("PLR")
}

fn draw_lobby_top_bar(room: &Lobby, net: Option<&Display>, draw: &mut impl FnMut(Draw<'_>)) {
    let r = room.rules();
    let dedicated = net.is_some_and(|d| d.dedicated);
    draw(Header(if dedicated { "SERVER LOBBY" } else { "AD HOC LOBBY" }));
    draw(Panel(20, 41, 460, 63));
    draw(Text(30, 44, Selected, map_name(r)));
    let mut mbuf = [0u8; 24];
    let mode_txt = if r.mode.is_team() && r.friendly_fire {
        let mut n = 0usize;
        push_utf8_prefix(&mut mbuf, &mut n, mode_summary(r), 18);
        push_utf8_prefix(&mut mbuf, &mut n, " (FF)", 24);
        core::str::from_utf8(&mbuf[..n]).unwrap_or(mode_summary(r))
    } else {
        mode_summary(r)
    };
    draw(Column(175, 44, 118, Ink::Header, mode_txt));
    draw(Text(296, 44, Ink::Header, target(r)));
    if let Some(ar) = room.arena_roster() {
        let mut cbuf = [0u8; 8];
        draw(Text(400, 44, Gold, format_short_count(&mut cbuf, ar.count, ar.max_players)));
    } else if let Some(net) = net {
        draw(Text(384, 44, Gold, net.code.text()));
    }
}

fn draw_chat_panel(
    menu: &MenuState,
    room: &Lobby,
    c: &Controller,
    hint: &str,
    draw: &mut impl FnMut(Draw<'_>),
) {
    draw(Panel(20, 179, 460, 243));
    draw(Text(30, 182, Ink::Header, "LOBBY CHAT"));
    let banner = if !menu.status_str().is_empty() {
        (Gold, menu.status_str())
    } else if !hint.is_empty() {
        (Gold, hint)
    } else {
        (Muted, "[SQUARE] QUICK CHAT  /  TYPE")
    };
    draw(Column(144, 182, 308, banner.0, banner.1));

    let my_prof = room.profile(c.seat());
    let my_name = my_prof.as_str();
    for (drawn, msg) in room.chat_log().iter().flatten().enumerate() {
        let y = 197 + (drawn as i16) * 15;
        let is_me = msg.sender_str() == my_name;
        let sender_ink = if is_me { Gold } else { Ink::Header };
        draw(ChatLine(30, y, 420, sender_ink, msg.sender_str(), msg.text_str()));
    }
}

fn chat_composer(room: &Lobby, c: &Controller, net: Option<&Display>, draw: &mut impl FnMut(Draw<'_>)) {
    draw_lobby_top_bar(room, net, draw);
    draw(Panel(20, 66, 460, 176));
    let cur = c.chat_cursor();
    if cur == 0 {
        draw(Focus(28, 70, 452, 90));
    }
    draw(Text(38, 73, if cur == 0 { Selected } else { Gold }, "TYPE MESSAGE..."));
    draw(Text(344, 73, if cur == 0 { Selected } else { Ink::Header }, "[X] KEYBOARD"));
    let total_rows = LOBBY_CHAT_PRESETS.len().div_ceil(2);
    let visible_rows = 4usize;
    let cur_row = if cur == 0 { 0 } else { (cur - 1) / 2 };
    let scroll_row = cur_row.saturating_sub(visible_rows - 1).min(total_rows.saturating_sub(visible_rows));
    let has_scroll = total_rows > visible_rows;
    let right_x1: i16 = if has_scroll { 444 } else { 452 };
    for vis_r in 0..visible_rows {
        let abs_r = scroll_row + vis_r;
        for col in 0..2usize {
            let idx = abs_r * 2 + col;
            if idx >= LOBBY_CHAT_PRESETS.len() {
                continue;
            }
            let x0 = if col == 0 { 28 } else { 244 };
            let x1 = if col == 0 { 236 } else { right_x1 };
            let y = 95 + (vis_r as i16) * 19;
            let active = cur == idx + 1;
            if active {
                draw(Focus(x0, y - 2, x1, y + 15));
            }
            draw(Text(x0 + 10, y, if active { Selected } else { Label }, LOBBY_CHAT_PRESETS[idx]));
        }
    }
    if has_scroll {
        draw(ScrollBar {
            x: 450,
            y0: 93,
            y1: 170,
            offset: scroll_row as u16,
            visible: visible_rows as u16,
            total: total_rows as u16,
        });
    }
}

fn kick_picker(room: &Lobby, c: &Controller, net: Option<&Display>, draw: &mut impl FnMut(Draw<'_>)) {
    draw_lobby_top_bar(room, net, draw);
    draw(Panel(20, 66, 460, 176));
    draw(Text(30, 70, Gold, "VOTE TO KICK PLAYER (REQUIRES MAJORITY)"));
    let Some(ar) = room.arena_roster() else { return };
    let mut row_i = 0usize;
    for seat in 0..(ar.count as usize).min(super::MAX_ARENA_PLAYERS) {
        if seat == ar.local_seat as usize {
            continue;
        }
        let y = 90 + (row_i as i16) * 17;
        let active = row_i == c.kick_cursor();
        if active {
            draw(Focus(28, y - 2, 452, y + 14));
        }
        draw(Text(
            38,
            y,
            if active { Selected } else { Label },
            ar.slots[seat].as_str(),
        ));
        if active {
            draw(Text(340, y, Gold, "[X] VOTE KICK"));
        }
        row_i += 1;
    }
}

fn room(room: &Lobby, c: &Controller, net: Option<&Display>, local_emblem: u8, warmup: bool, draw: &mut impl FnMut(Draw<'_>)) {
    let r = room.rules();
    let dedicated = net.is_some_and(|d| d.dedicated);
    draw_lobby_top_bar(room, net, draw);

    draw(Panel(20, 66, 290, 176));
    if let Some(ar) = room.arena_roster() {
        if ar.countdown_secs > 0 {
            let mut cdbuf = [0u8; 24];
            draw(Text(30, 70, Gold, format_countdown(&mut cdbuf, ar.countdown_secs)));
        } else if warmup {
            let mut wbuf = [0u8; 32];
            draw(Text(30, 70, Gold, format_warmup_header(&mut wbuf, ar.count, ar.max_players)));
        } else if ar.in_progress {
            draw(Text(30, 70, Selected, "MATCH IN PROGRESS - PRESS READY"));
        } else if ar.last_winner != u8::MAX {
            let mut sbuf = [0u8; 32];
            let line = if r.mode.is_team() {
                let w = if ar.last_winner == 0 { "RED WON" } else { "BLUE WON" };
                format_score(&mut sbuf, w, ar.last_kills[0], ar.last_kills[1])
            } else {
                let wi = (ar.last_winner as usize).min(super::MAX_ARENA_PLAYERS - 1);
                format_arena_winner(&mut sbuf, ar.slots[wi].as_str(), ar.last_kills[wi])
            };
            draw(Text(30, 70, Gold, line));
        } else if r.mode.is_firefight() && ar.count == 1 {
            draw(Text(30, 70, Selected, "READY TO START SOLO"));
        } else if ar.count >= 2 {
            let line = ready_line(&ar, r.mode);
            draw(Text(30, 70, Ink::Header, core::str::from_utf8(&line).unwrap_or("").trim_end()));
        } else {
            draw(Text(30, 70, Muted, "WAITING FOR 2+ PLAYERS"));
        }
        let slots_shown = (ar.max_players as usize).clamp(2, super::MAX_ARENA_PLAYERS);
        let (y0, step, emb_off): (i16, i16, i16) = if slots_shown > 6 { (82, 11, 4) } else { (86, 14, 5) };
        for row in 0..slots_shown {
            let y = y0 + (row as i16) * step;
            if row < ar.count as usize {
                let prof = ar.slots[row];
                let mut tbuf = [0u8; 32];
                let name = format_tagged_name(
                    &mut tbuf,
                    (!warmup && r.mode.is_team()).then(|| ar.team(row)),
                    prof.as_str(),
                    prof.service_tag_str(),
                );
                let is_me = row == ar.local_seat as usize;
                let emb = if is_me { local_emblem } else { 0 };
                draw(Emblem(34, y + emb_off, emb, prof.ffa_color));
                draw(Text(45, y, if is_me { Selected } else { Label }, name));
                let (st, ink) = if warmup && ar.in_progress && ar.is_ready(row) && !is_me {
                    ("IN WARMUP", Gold)
                } else if ar.is_ready(row) {
                    ("READY", Selected)
                } else if is_me {
                    ("YOU", Gold)
                } else {
                    ("WAITING", Muted)
                };
                draw(Text(if st == "IN WARMUP" { 216 } else { 224 }, y, ink, st));
            } else {
                draw(Text(30, y, Muted, "OPEN SLOT"));
                draw(Text(224, y, Muted, "--"));
            }
        }
    } else {
        draw(Text(30, 70, Ink::Header, "PLAYERS"));
        let host_prof = room.profile(Seat::Host);
        let mut hbuf = [0u8; 32];
        let host_label = format_host_label(&mut hbuf, host_prof.as_str(), host_prof.service_tag_str());
        let mut htbuf = [0u8; 32];
        let host_tagged = format_tagged_name(&mut htbuf, None, host_prof.as_str(), host_prof.service_tag_str());
        let host_emb = if c.seat() == Seat::Host { local_emblem } else { 0 };
        draw(Emblem(34, 94, host_emb, host_prof.ffa_color));
        draw(Text(45, 89, Label, if dedicated {host_tagged} else {host_label}));
        draw(Text(224, 89, Selected, if room.is_ready(Seat::Host) { "READY" } else if c.seat() == Seat::Host { "YOU" } else { "WAITING" }));

        if room.has_guest() {
            let guest_prof = room.profile(Seat::Guest);
            let guest_emb = if c.seat() == Seat::Guest { local_emblem } else { 0 };
            draw(Emblem(34, 112, guest_emb, guest_prof.ffa_color));
            let mut gtbuf = [0u8; 32];
            draw(Text(45, 107, Label, format_tagged_name(&mut gtbuf, None, guest_prof.as_str(), guest_prof.service_tag_str())));
            let guest_status = if room.is_ready(Seat::Guest) {
                "READY"
            } else if c.seat() == Seat::Guest {
                "YOU"
            } else {
                "WAITING"
            };
            draw(Text(224, 107, Gold, guest_status));
        } else {
            draw(Text(30, 107, Muted, "PLAYER 2"));
            draw(Text(224, 107, Gold, "OPEN"));
        }

        draw(Text(30, 134, Ink::Header, if room.last_result().is_some() { "LAST ROUND" } else { "MATCH FORMAT" }));
        if let Some(res) = room.last_result() {
            let mut wbuf = [0u8; 20];
            let winner = format_winner_label(&mut wbuf, room.profile(res.winner).as_str());
            let mut buf = [0u8; 32];
            // Dedicated clients see themselves in the guest slot. Always put
            // the named winner's score first on both devices.
            let i = res.winner as usize;
            let line = format_score(&mut buf, winner, res.kills[i], res.kills[1 - i]);
            draw(Text(30, 152, Gold, line));
        } else {
            draw(Text(30, 152, Selected, roster(r)));
        }
    }

    let playable = net.is_some_and(|n| n.playable);
    draw(Panel(295, 66, 460, 176));
    let rows = c.rows();
    let (row_top, row_step, focus_bot): (i16, i16, i16) = if rows.len() >= 7 {
        (69, 15, 13)
    } else if rows.len() >= 6 {
        (70, 17, 16)
    } else {
        (72, 20, 16)
    };
    for (i, row) in rows.iter().copied().enumerate() {
        let y = row_top + i as i16 * row_step;
        let label = match row {
            Row::Ready if room.is_ready(c.seat()) => "UNREADY",
            Row::Ready => "READY",
            Row::Warmup => "WARMUP",
            Row::Team => {
                let my_team = room
                    .arena_roster()
                    .map_or(0, |ar| ar.team(ar.local_seat as usize));
                if my_team == 1 { "TEAM   < BLUE >" } else { "TEAM   < RED >" }
            }
            Row::Vote => {
                if let Some(vs) = room.map_vote() {
                    let idx = c.vote_cursor().min(vs.option_count().saturating_sub(1));
                    let picked = vs.my_vote as usize == idx;
                    match (super::Map::from_id(vs.options[idx]), picked) {
                        (Some(super::Map::BattleCreek), false) => "VOTE < CREEK >",
                        (Some(super::Map::BattleCreek), true) => "VOTED < CREEK >",
                        (Some(super::Map::BloodGulch), false) => "VOTE < GULCH >",
                        (Some(super::Map::BloodGulch), true) => "VOTED < GULCH >",
                        (Some(super::Map::HangEmHigh), false) => "VOTE < HANGEM >",
                        (Some(super::Map::HangEmHigh), true) => "VOTED < HANGEM >",
                        (Some(super::Map::ChillOut), false) => "VOTE < CHILL >",
                        (Some(super::Map::ChillOut), true) => "VOTED < CHILL >",
                        (Some(super::Map::Wizard), false) => "VOTE < WIZARD >",
                        (Some(super::Map::Wizard), true) => "VOTED < WIZARD >",
                        (Some(super::Map::Damnation), false) => "VOTE < DAMN >",
                        (Some(super::Map::Damnation), true) => "VOTED < DAMN >",
                        (Some(super::Map::Sidewinder), false) => "VOTE < SIDE >",
                        (Some(super::Map::Sidewinder), true) => "VOTED < SIDE >",
                        (Some(super::Map::FirefightHalo), false) => "VOTE < HALO >",
                        (Some(super::Map::FirefightHalo), true) => "VOTED < HALO >",
                        (Some(super::Map::FirefightSpark), false) => "VOTE < SPARK >",
                        (Some(super::Map::FirefightSpark), true) => "VOTED < SPARK >",
                        (None, _) => "VOTE MAP",
                    }
                } else {
                    "VOTE MAP"
                }
            }
            Row::Chat => "CHAT",
            Row::Kick => "VOTE KICK",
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
            || (row == Row::Ready && !room.has_guest())
            || (row == Row::Warmup && (!room.is_ready(c.seat()) || !warmup));
        let color = if c.focused() == row {
            draw(Focus(301, y - 2, 454, y + focus_bot));
            if disabled { Muted } else { Selected }
        } else if disabled { Muted } else { Label };
        draw(Text(310, y, color, label));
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

fn loading_screen(room: &Lobby, net: Option<&Display>, warmup: bool, draw: &mut impl FnMut(Draw<'_>)) {
    let r = room.rules();
    draw(Header("LOADING MATCH"));
    draw(Panel(28, 44, 452, 73));
    draw(Text(43, 51, Selected, map_name(r)));
    draw(Text(210, 51, Ink::Header, mode(r)));
    draw(Text(339, 51, Gold, target(r)));
    draw(Panel(28, 79, 452, 203));
    let jip = room.arena_roster().is_some_and(|ar| ar.in_progress);
    let arena = room.arena_roster().is_some();
    let (headline, detail) = match room.load_status() {
        Some(_) if room.load_failure().is_some() => ("CANCELLING MATCH", "RETURNING TO LOBBY"),
        Some(st) if st.confirmed && warmup => ("ENTERING WARMUP", "NOT SCORED - MATCH AT 2+ PLAYERS"),
        Some(st) if st.local_loaded && warmup => ("MAP LOADED", "ENTERING WARMUP"),
        Some(st) if st.confirmed && jip => ("JOINING LIVE MATCH", "SPAWNING INTO ARENA"),
        Some(st) if st.confirmed && arena => ("ALL PLAYERS READY", "STARTING MATCH"),
        Some(st) if st.confirmed => ("BOTH PLAYERS READY", "STARTING MATCH"),
        Some(st) if st.local_loaded && jip => ("MAP LOADED", "ENTERING LIVE MATCH"),
        Some(st) if st.local_loaded && arena => ("MAP LOADED", "WAITING FOR PLAYERS"),
        Some(st) if st.local_loaded => ("MAP LOADED", "WAITING FOR OTHER PLAYER"),
        _ => ("LOADING MAP FILES", "VERIFYING SHARED MAP DATA"),
    };
    draw(Text(46, 102, Selected, headline));
    draw(Text(46, 128, Label, detail));
    if room.load_failure().is_none() {
        draw(Spinner { cx: 284, cy: 120, radius: 11 });
    }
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

fn carnage(menu: &MenuState, room: &Lobby, draw: &mut impl FnMut(Draw<'_>)) {
    let r = room.rules();
    let Some(st) = room.carnage() else { return };
    let team_mode = r.mode.is_team();
    draw(Header("POST-GAME CARNAGE REPORT"));
    draw(Panel(20, 44, 460, 72));
    let mut bbuf = [0u8; 32];
    let roster_opt = room.arena_roster();
    let banner = if team_mode {
        let (red, blue) = st.team_scores();
        let prefix = if st.winner == 0 { "RED WINS" } else { "BLUE WINS" };
        format_score(&mut bbuf, prefix, red, blue)
    } else {
        let wi = (st.winner as usize).min(super::MAX_ARENA_PLAYERS - 1);
        let name = roster_opt
            .as_ref()
            .map_or("PLAYER", |ar| ar.slots[wi].as_str());
        format_arena_winner(&mut bbuf, name, st.kills[wi])
    };
    draw(Text(32, 51, Gold, banner));
    draw(Text(320, 51, Ink::Header, map_name(r)));

    draw(Panel(20, 78, 460, 212));
    draw(Text(28, 84, Ink::Header, "#"));
    draw(Text(48, 84, Ink::Header, "PLAYER"));
    draw(Text(184, 84, Ink::Header, "AWARD"));
    draw(Text(314, 84, Ink::Header, "K"));
    draw(Text(360, 84, Ink::Header, "D"));
    draw(Text(408, 84, Ink::Header, "+/-"));

    let order = st.sorted_seats();
    let n = (st.count as usize).min(super::MAX_ARENA_PLAYERS);
    let my_seat = roster_opt.as_ref().map(|ar| ar.local_seat as usize);
    let (y0, step, focus_bot): (i16, i16, i16) = if n > 6 { (98, 14, 11) } else { (104, 17, 14) };
    let mut nbuf = [0u8; 15];
    for (rank, &seat) in order[..n].iter().enumerate() {
        let y = y0 + (rank as i16) * step;
        let is_me = my_seat == Some(seat);
        if is_me {
            draw(Focus(26, y - 2, 454, y + focus_bot));
        }
        let rk = [b'1' + rank as u8];
        draw(Text(28, y, if is_me { Gold } else { Muted }, core::str::from_utf8(&rk).unwrap_or("")));
        let pname = roster_opt
            .as_ref()
            .map_or("PLAYER", |ar| ar.slots[seat].as_str());
        let ptag = roster_opt.as_ref().map_or("", |ar| ar.slots[seat].service_tag_str());
        let mut tnbuf = [0u8; 32];
        let shown_name = format_tagged_name(&mut tnbuf, team_mode.then(|| st.team(seat)), pname, ptag);
        draw(Column(48, y, 130, if is_me { Selected } else { Label }, shown_name));
        let award = super::accolade_label(st.accolades[seat]);
        if !award.is_empty() {
            let a_ink = if st.accolades[seat] == super::ACCOLADE_MVP { Gold } else { Ink::Header };
            draw(Column(184, y, 124, a_ink, award));
        }
        draw(Text(314, y, Label, crate::text::decimal(st.kills[seat], &mut nbuf)));
        draw(Text(360, y, Label, crate::text::decimal(st.deaths[seat], &mut nbuf)));
        let diff = st.kills[seat] as i32 - st.deaths[seat] as i32;
        let mut dbuf = [0u8; 8];
        let dtxt = {
            let mut idx = 0usize;
            if diff > 0 { dbuf[idx] = b'+'; idx += 1; }
            else if diff < 0 { dbuf[idx] = b'-'; idx += 1; }
            let mut v = diff.unsigned_abs();
            let mut tmp = [0u8; 6];
            let mut k = 0usize;
            if v == 0 { tmp[0] = b'0'; k = 1; }
            else {
                while v > 0 && k < tmp.len() { tmp[k] = b'0' + (v % 10) as u8; v /= 10; k += 1; }
            }
            while k > 0 { k -= 1; dbuf[idx] = tmp[k]; idx += 1; }
            core::str::from_utf8(&dbuf[..idx]).unwrap_or("0")
        };
        let dcol = if diff > 0 { Ink::Good } else if diff < 0 { Ink::Slow } else { Muted };
        draw(Text(408, y, dcol, dtxt));
    }

    draw(Panel(20, 218, 460, 240));
    draw(Text(30, 223, Gold, "FINAL STANDINGS"));
    let mut ubuf = [0u8; 40];
    if let Some((_req, notice)) = menu.server.browser.format_update_notice(&mut ubuf) {
        draw(Column(178, 223, 272, Gold, notice));
    }
    draw(Text(23, 247, Muted, "[X] / [O] CONTINUE TO LOBBY"));
}

fn rules(c: &Controller, r: Rules, draw: &mut impl FnMut(Draw<'_>)) {
    draw(Header("MATCH RULES"));
    draw(Panel(20, 44, 308, 200));
    let step: i16 = if c.rows().len() > 8 { 15 } else { 16 };
    for (i, row) in c.rows().iter().copied().enumerate() {
        let y = 48 + i as i16 * step;
        let (label, value) = match row {
            Row::Map => ("MAP", map_name(r)),
            Row::Mode => ("MODE", mode(r)),
            Row::Variant => ("VARIANT", r.variant.name()),
            Row::Score => ("SCORE LIMIT", target(r)),
            Row::FriendlyFire => ("FRIENDLY FIRE", if r.friendly_fire { "ON" } else { "OFF" }),
            Row::Bots => ("BOTS", if r.bots == Bots::Off { "OFF" } else { "ON" }),
            Row::Count => ("BOT COUNT", if matches!(r.bots, Bots::One(_)) { "1" } else { "2" }),
            Row::Difficulty => ("BOT DIFFICULTY", bot_level(r.bots)),
            Row::Apply => ("APPLY RULES", ""),
            Row::Back => ("DISCARD / BACK", ""),
            _ => continue,
        };
        let selected = row == c.focused();
        if selected { draw(Focus(26, y - 1, 302, y + step - 2)); }
        draw(Text(34, y, if selected { Selected } else { Label }, label));
        if !value.is_empty() { draw(Column(176, y, 124, Gold, value)); }
    }
    draw(Panel(314, 44, 460, 200));
    draw(MapThumb(324, 54, 450, 148, r.map as u8));
    draw(Text(324, 158, Ink::Header, map_name(r)));
    let tag = match r.map {
        super::Map::BloodGulch => "VEHICLES",
        super::Map::BattleCreek => "CANYON",
        super::Map::HangEmHigh => "CATWALKS",
        super::Map::ChillOut => "TELEPORTERS",
        super::Map::Wizard => "4 TELEPORTERS",
        super::Map::Damnation => "MULTI-TIER",
        super::Map::Sidewinder => "SNOW CANYON",
        super::Map::FirefightHalo => "COVENANT SURVIVAL",
        super::Map::FirefightSpark => "FLOOD SURVIVAL",
    };
    draw(Text(324, 176, Muted, tag));
}

fn confirm_leave(c: &Controller, dedicated: bool, draw: &mut impl FnMut(Draw<'_>)) {
    draw(Header(if dedicated { "LEAVE SERVER?" } else { "LEAVE LOBBY?" }));
    draw(Panel(66, 73, 414, 184));
    draw(Text(
        82,
        86,
        Gold,
        if dedicated { "DISCONNECT FROM THIS SERVER?" } else { "LEAVING CLEARS THIS ROOM'S RULES" },
    ));
    for (i, row) in c.rows().iter().copied().enumerate() {
        let y = 118 + i as i16 * 28;
        let selected = row == c.focused();
        if selected { draw(Focus(76, y - 2, 404, y + 18)); }
        draw(Text(89, y, if selected { Selected } else { Label },
                  if row == Row::Stay { "STAY" } else { "LEAVE LOBBY" }));
    }
    draw(Text(66, 247, Muted, "[X] SELECT    [O] STAY"));
}

pub fn draw_frontend(menu: &MenuState, draw: impl FnMut(Draw<'_>)) {
    draw_frontend_warmup(menu, None, draw)
}

/// Same as [`draw_frontend`] with an optional explicit Warmup override. `None`
/// derives the flag from the live `ArenaRoster` via [`roster_warmup`].
pub fn draw_frontend_warmup(menu: &MenuState, warmup: Option<bool>, mut draw: impl FnMut(Draw<'_>)) {
    if menu.screen == MenuScreen::DedicatedServer { return super::server::draw(menu, &mut draw); }
    if menu.screen == MenuScreen::MultiplayerHome {
        return home(menu, &mut draw);
    }
    if let Some(display) = &menu.network {
        if display.page != NetPage::Room { return browser(menu, display, &mut draw); }
    }
    let Some((state, c)) = &menu.room else { return };
    let warmup = warmup.unwrap_or_else(|| state.arena_roster().is_some_and(|ar| roster_warmup(&ar)));
    if state.loading() {
        return loading_screen(state, menu.network.as_ref(), warmup, &mut draw);
    }
    let dedicated = menu.network.as_ref().is_some_and(|d| d.dedicated);
    let (hint, buttons) = match c.page() {
        Page::ConfirmLeave => return confirm_leave(c, dedicated, &mut draw),
        Page::Carnage => return carnage(menu, state, &mut draw),
        Page::Chat => {
            chat_composer(state, c, menu.network.as_ref(), &mut draw);
            draw_chat_panel(menu, state, c, "SELECT A MESSAGE OR TYPE CUSTOM", &mut draw);
            draw(Text(23, 247, Muted, "[X] SEND    [D-PAD] PICK    [O] BACK"));
            return;
        }
        Page::Kick => {
            kick_picker(state, c, menu.network.as_ref(), &mut draw);
            draw_chat_panel(menu, state, c, "SELECT A PLAYER TO VOTE KICK", &mut draw);
            draw(Text(23, 247, Muted, "[X] VOTE KICK    [UP/DOWN] PICK    [O] BACK"));
            return;
        }
        Page::Room => {
            room(state, c, menu.network.as_ref(), menu.emblem, warmup, &mut draw);
            let mut vbuf = [0u8; 44];
            let mut ubuf = [0u8; 40];
            let update_notice = menu.server.browser.format_update_notice(&mut ubuf).map(|(_, s)| s);
            let reason = if let Some(vs) = state.map_vote().filter(|v| v.seconds_left > 0) {
                format_map_vote_banner(&mut vbuf, vs)
            } else if let Some(ar) = state.arena_roster() {
                if warmup {
                    warmup_reason(ar.countdown_secs)
                } else if ar.countdown_secs > 0 {
                    if state.can_start(Seat::Host).is_ok() { "ALL READY - STARTING SOON" }
                    else { "AUTO-STARTING - PRESS READY" }
                } else if let Some(upd) = update_notice {
                    upd
                } else if ar.in_progress {
                    "PRESS READY TO JOIN MATCH"
                } else if state.rules().mode.is_team() && ar.count >= 2 && !ar.teams_balanced() {
                    "BALANCE TEAMS TO START"
                } else {
                    ""
                }
            } else if let Some(upd) = update_notice {
                upd
            } else if menu.network.is_none() {
                state.can_start(c.seat()).err().map(block_message).unwrap_or("SETUP ONLY")
            } else if !state.has_guest() {
                if dedicated { "WAITING FOR PLAYERS" } else { "WAITING FOR GUEST" }
            } else if state.can_start(Seat::Host).is_ok() {
                "BOTH PLAYERS READY"
            } else {
                ""
            };
            let footer = if c.can_switch_team() {
                "[X] SELECT   [SQUARE] CHAT   [TRIANGLE] TEAM   [O] LEAVE"
            } else {
                "[X] SELECT    [SQUARE] CHAT    [O] LEAVE"
            };
            draw_chat_panel(menu, state, c, reason, &mut draw);
            draw(Text(23, 247, Muted, footer));
            return;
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
        draw(Text(344, 214, Muted, state.profile(c.seat()).as_str()));
    } else { draw(Text(316, 214, Muted, "SETUP ONLY")); }
    draw(Text(23, 247, Muted, buttons));
}

fn browser(_menu: &MenuState, net: &Display, draw: &mut impl FnMut(Draw<'_>)) {
    use NetPage::*;
    let rooms = net.page == Rooms;
    let browsing = matches!(net.page, Rooms | Peers);
    let title = match net.page {
        Rooms | Scanning(_) => "FIND A ROOM",
        Peers => "CHOOSE HOST",
        Offer(_) | Accepting => "REVIEW MATCH",
        _ if net.side == Seat::Host => "HOST AD HOC",
        _ => "JOIN AD HOC",
    };
    draw(Header(if net.dedicated { "JOINING LOBBY" } else { title }));
    draw(Panel(28, 44, 452, 73));
    let sub = match net.page {
        Preparing => "CHECKING MAP FILES",
        Opening => "STARTING NETWORK",
        Scanning(ScanProgress::Reconnecting | ScanProgress::Retrying) => "CONNECTION RETRY   1 / 1",
        Scanning(_) => "SCANNING FOR ROOMS",
        Rooms if net.dedicated => "AVAILABLE MATCHES",
        Rooms => "AD HOC ROOMS",
        Peers => "PLAYERS IN ROOM",
        Connecting => "CONNECTING",
        Contact if net.dedicated => "CONTACTING SERVER",
        Contact => "CONTACTING HOST",
        Offer(_) if net.dedicated => "SERVER MATCH",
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
    } else if let (true, Some((label, detail)), None) = (rooms && net.dedicated, net.rows[0], net.rows[1]) {
        // Direct connections have one arena. Retain the list for multi-room adapters.
        draw(Text(46, 89, Ink::Header, "ROOM"));
        draw(Text(248, 89, Ink::Header, "PLAYERS / MAP"));
        draw(Focus(36, 111, 444, 135));
        draw(Text(46, 115, Selected, label.text()));
        draw(Text(248, 115, Gold, detail.text()));
    } else if browsing && net.rows[0].is_some() {
        for (i, row) in net.rows.iter().enumerate() {
            let Some((label, detail)) = row else { break };
            let y = 86 + i as i16 * 23;
            let selected = net.focus == Some(i);
            if selected { draw(Focus(36, y - 2, 444, y + 18)); }
            let name = if label.text().is_empty() { "PLAYER" } else { label.text() };
            draw(Text(46, y, if selected { Selected } else { Label }, name));
            draw(Text(if net.dedicated {248} else {313}, y, Gold, detail.text()));
        }
    } else {
        let busy = !matches!(net.page, Rooms | Peers);
        let message = match net.page {
            Preparing => "READING INSTALLED MAPS",
            Rooms if net.dedicated => "NO OPEN SLOTS",
            Rooms => "NO ROOMS FOUND",
            Peers if net.dedicated => "WAITING FOR SERVER",
            Peers => "WAITING FOR A HOST",
            Scanning(ScanProgress::JoiningNetwork) => "CONNECTING TO WI-FI",
            Scanning(ScanProgress::Reconnecting) => "RECONNECTING TO WI-FI",
            Scanning(ScanProgress::Retrying) => "CONTACTING SERVER AGAIN",
            Scanning(_) if net.dedicated => "CONTACTING SERVER",
            Scanning(_) => "LOOKING FOR NEARBY PLAYERS",
            Contact | Accepting if net.dedicated => "WAITING FOR SERVER REPLY",
            Contact | Accepting => "WAITING FOR HOST REPLY",
            _ => "PLEASE WAIT",
        };
        if busy {
            // Prominent animated Halo spinner + 3-step connection stage indicator so joining never looks frozen!
            draw(Spinner { cx: 68, cy: 114, radius: 14 });
            draw(Text(96, 100, Selected, message));
            let stage_note = match net.page {
                Preparing => "VERIFYING LOCAL PACKS",
                Opening | Scanning(ScanProgress::JoiningNetwork | ScanProgress::Reconnecting) => "ESTABLISHING WI-FI LINK",
                Accepting => "RESERVING YOUR LOBBY SEAT",
                Contact | Scanning(_) if net.dedicated => "HANDSHAKING WITH DEDICATED SERVER",
                Contact | Scanning(_) => "HANDSHAKING WITH HOST",
                _ => "KEEPING CONNECTION ALIVE",
            };
            draw(Text(96, 118, Muted, stage_note));
            let active_step: u8 = match net.page {
                Preparing | Opening | Scanning(ScanProgress::JoiningNetwork | ScanProgress::Reconnecting) => 0,
                Accepting => 2,
                _ => 1,
            };
            draw(StepBar { x: 46, y: 140, w: 388, active: active_step, total: 3 });
            draw(Text(46, 148, if active_step >= 1 { Ink::Header } else { Gold }, "1. NETWORK"));
            draw(Text(
                182,
                148,
                if active_step == 1 { Gold } else if active_step > 1 { Ink::Header } else { Muted },
                if net.dedicated { "2. SERVER" } else { "2. HOST" },
            ));
            draw(Text(320, 148, if active_step == 2 { Gold } else { Muted }, "3. LOBBY SEAT"));
        } else {
            draw(Text(46, 106, Label, message));
        }
        draw(Focus(36, 168, 444, 192));
        draw(Text(46, 171, Selected, if rooms { "SCAN AGAIN" } else { "CANCEL" }));
    }
    draw(Panel(28, 207, 452, 237));
    let hint = match net.page {
        Rooms if net.more => "UP / DOWN TO BROWSE MORE ROOMS",
        Rooms if net.dedicated && net.rows[0].is_none() => "WAIT FOR AN OPEN SLOT OR RESCAN",
        Rooms if net.dedicated => "SELECT A MATCH TO JOIN",
        Scanning(ScanProgress::Reconnecting | ScanProgress::Retrying) => "NO REPLY ON PREVIOUS CONNECTION",
        Rooms => "MATCH THE HOST'S ROOM CODE",
        Peers if net.focus.is_none() && net.rows[0].is_some() => "LIST CHANGED - SELECT A PLAYER",
        Peers if net.more => "UP / DOWN TO BROWSE MORE PLAYERS",
        Peers => "SELECT THE PLAYER HOSTING",
        Offer(_) if net.dedicated => "CONFIRM THE SERVER'S RULES",
        Offer(_) => "CONFIRM THE HOST'S RULES",
        Scanning(_) if net.dedicated => "CHECKING FOR OPEN SLOTS",
        _ if net.dedicated => "WAITING FOR MATCH DETAILS",
        _ => "LOCAL AD HOC   /   LOBBY ONLY",
    };
    if net.page == Peers && net.focus.is_none() && net.rows[0].is_some() {
        draw(Focus(35, 211, 445, 233));
    }
    draw(Text(43, 213, Gold, hint));
    let keys = if rooms && net.dedicated && net.rows[0].is_some() {
        "[X] JOIN    [SQUARE] REFRESH    [O] CANCEL"
    } else if net.page == Peers && net.focus.is_none() { "[UP/DOWN] CHOOSE    [O] CANCEL" }
        else if browsing { "[X] SELECT    [SQUARE] RESCAN    [O] CANCEL" }
        else if matches!(net.page, Offer(_)) { "[X] ACCEPT    [O] CANCEL" }
        else { "[O] CANCEL" };
    draw(Text(30, 247, Muted, keys));
}

#[cfg(test)]
mod arena_tests {
    use super::*;

    #[test]
    fn warmup_header_and_reason_fit_the_roster_panel() {
        let mut b = [0u8; 32];
        assert_eq!(format_warmup_header(&mut b, 1, 2), "WARMUP  [ 1/2 PLAYERS ]");
        assert_eq!(format_warmup_header(&mut b, 0, 2), "WARMUP  [ 0/2 PLAYERS ]");
        assert_eq!(format_warmup_header(&mut b, 3, 2), "WARMUP - NOT SCORED");
        // Roster panel is 290px wide from x=30; footer column is 308px wide.
        assert!(8 * 23 + 30 <= 290);
        assert!(8 * warmup_reason(0).len() <= 308 && 8 * warmup_reason(9).len() <= 308);
        assert!(!roster_warmup(&ArenaRoster::EMPTY));
        assert!(roster_warmup(&ArenaRoster { warmup: true, ..ArenaRoster::EMPTY }));
    }

    #[test]
    fn lobby_ready_line_tracks_actual_roster() {
        let mut ar = ArenaRoster { count: 2, team_mask: 2, ..ArenaRoster::EMPTY };
        for (mask, expected) in [(0, "0/2 READY"), (2, "1/2 READY"), (3, "2/2 READY")] {
            ar.ready_mask = mask;
            let line = ready_line(&ar, MpMode::SlayerFfa);
            assert_eq!(core::str::from_utf8(&line).unwrap().trim_end(), expected);
        }
        assert_eq!(&ready_line(&ar, MpMode::TeamSlayer), b"2/2 READY  RED 1   BLUE 1");
        ar.count = 5;
        ar.team_mask = 0b11100;
        assert_eq!(&ready_line(&ar, MpMode::TeamSlayer), b"2/5 READY  RED 2   BLUE 3");
        ar.count = 6;
        ar.ready_mask = 63;
        assert_eq!(&ready_line(&ar, MpMode::TeamSlayer), b"6/6 READY  RED 3   BLUE 3");
    }

    #[test]
    fn team_slayer_lobby_team_switch_row_and_balance_hint() {
        use pack_format::InputTick;
        let mut menu = MenuState::new(MenuScreen::AdHocLobby, 0xFFFF, false);
        let mut disp = Display::new(Seat::Guest, true);
        disp.page = NetPage::Room;
        disp.dedicated = true;
        menu.network = Some(disp);
        let mut room = Lobby::new();
        let rules = Rules { mode: MpMode::TeamSlayer, ..Rules::DUEL };
        room.apply_rules(Seat::Host, rules).unwrap();
        room.set_guest_present(true);
        let mut ar = ArenaRoster { count: 2, local_seat: 0, team_mask: 0, ..ArenaRoster::EMPTY };
        room.set_arena_roster(Some(ar));
        let mut c = Controller::new(Seat::Guest, InputTick::default());
        let _ = c.update(&mut room, InputTick::default());
        assert!(c.can_switch_team());
        assert_eq!(c.rows().len(), 4);
        menu.room = Some((room, c));

        let has = |m: &MenuState, needle: &str| {
            let mut found = false;
            draw_frontend(m, |cmd| {
                if let Draw::Text(_, _, _, s) | Draw::Column(_, _, _, _, s) = cmd {
                    if s.contains(needle) { found = true; }
                }
            });
            found
        };
        assert!(has(&menu, "TEAM   < RED >"));
        assert!(has(&menu, "BALANCE TEAMS TO START"));
        assert!(has(&menu, "[TRIANGLE] TEAM"));

        // Press TRIANGLE to request switching from Red (0) to Blue (1).
        menu.update_lobby(InputTick { buttons: halo_sim::controls::btn::TRIANGLE, ..InputTick::default() });
        let (room, _) = menu.room.as_mut().unwrap();
        assert_eq!(room.take_team_request(), Some(1));

        // Apply balanced 1v1 roster -> hint clears and TEAM row shows BLUE.
        ar.team_mask = 0b01;
        room.set_arena_roster(Some(ar));
        assert!(has(&menu, "TEAM   < BLUE >"));
        assert!(!has(&menu, "BALANCE TEAMS TO START"));
    }

    #[test]
    fn service_tag_labels_are_compact_and_fall_back_when_empty() {
        let mut b = [0u8; 32];
        assert_eq!(format_tagged_name(&mut b, None, "ALEX", ""), "ALEX");
        assert_eq!(format_tagged_name(&mut b, None, "ALEX", "117"), "ALEX [117]");
        assert_eq!(format_tagged_name(&mut b, Some(0), "ALEX", "S06"), "[R] ALEX [S06]");
        assert_eq!(format_tagged_name(&mut b, Some(1), "ALEX", ""), "[B] ALEX");
        // Worst case (12-byte name + 4-char tag + team prefix) fits the 32-byte buffer untruncated.
        assert_eq!(format_tagged_name(&mut b, Some(1), "MASTER CHIEF", "ABCD"), "[B] MASTER CHIEF [ABCD]");
        assert_eq!(format_host_label(&mut b, "ALEX", "DOC"), "ALEX [DOC] (HOST)");
        assert_eq!(format_host_label(&mut b, "ALEX", ""), "ALEX (HOST)");
    }

    #[test]
    fn arena_lobby_rows_show_service_tags() {
        use pack_format::InputTick;
        let mut menu = MenuState::new(MenuScreen::AdHocLobby, 0xFFFF, false);
        let mut disp = Display::new(Seat::Guest, true);
        disp.page = NetPage::Room;
        disp.dedicated = true;
        menu.network = Some(disp);
        let mut room = Lobby::new();
        room.set_guest_present(true);
        let mut ar = ArenaRoster { count: 2, local_seat: 0, ..ArenaRoster::EMPTY };
        ar.slots[0] = pack_format::campaign::PlayerProfile::from_bytes(b"ALEX", 0).with_service_tag(b"117");
        ar.slots[1] = pack_format::campaign::PlayerProfile::from_bytes(b"BOB", 1);
        room.set_arena_roster(Some(ar));
        let c = Controller::new(Seat::Guest, InputTick::default());
        menu.room = Some((room, c));
        let mut texts = [false; 3];
        draw_frontend(&menu, |cmd| {
            if let Draw::Text(x, _, _, s) = cmd {
                if x == 45 {
                    texts[0] |= s == "ALEX [117]";
                    texts[1] |= s == "BOB";
                    texts[2] |= s.contains("[]") || s.contains("BOB [");
                }
            }
        });
        assert_eq!(texts, [true, true, false]);
    }

    #[test]
    fn carnage_report_sorts_standings_and_dismisses_to_lobby() {
        use crate::lobby::CarnageStats;
        use pack_format::InputTick;
        let mut menu = MenuState::new(MenuScreen::AdHocLobby, 0xFFFF, false);
        let mut disp = Display::new(Seat::Guest, true);
        disp.page = NetPage::Room;
        disp.dedicated = true;
        menu.network = Some(disp);
        let mut room = Lobby::new();
        room.set_guest_present(true);
        room.set_arena_roster(Some(ArenaRoster { count: 2, local_seat: 1, ..ArenaRoster::EMPTY }));
        let stats = CarnageStats {
            round_seq: 1,
            count: 2,
            winner: 1,
            team_mask: 0,
            kills: [8, 15, 0, 0, 0, 0, 0, 0],
            deaths: [15, 8, 0, 0, 0, 0, 0, 0],
            accolades: [crate::lobby::ACCOLADE_ASSASSIN, crate::lobby::ACCOLADE_MVP, 0, 0, 0, 0, 0, 0],
        };
        room.set_carnage(stats);
        assert_eq!(&stats.sorted_seats()[..2], &[1, 0]);
        let c = Controller::new(Seat::Guest, InputTick::default());
        menu.room = Some((room, c));

        // First tick opens the PGCR automatically.
        menu.update_lobby(InputTick::default());
        assert_eq!(menu.room.as_ref().unwrap().1.page(), Page::Carnage);
        let mut saw_title = false;
        let mut saw_plus = false;
        let mut saw_mvp = false;
        draw_frontend(&menu, |cmd| {
            match cmd {
                Draw::Header(s) if s.contains("POST-GAME CARNAGE REPORT") => saw_title = true,
                Draw::Text(_, _, _, s) if s == "+7" => saw_plus = true,
                Draw::Column(_, _, _, _, s) if s == "MVP" => saw_mvp = true,
                _ => {}
            }
        });
        assert!(saw_title && saw_plus && saw_mvp);

        // Press CROSS to dismiss back to lobby room.
        menu.update_lobby(InputTick { buttons: halo_sim::controls::btn::CROSS, ..InputTick::default() });
        assert_eq!(menu.room.as_ref().unwrap().1.page(), Page::Room);
    }

    #[test]
    fn map_vote_carnage_focus_live_tally_and_ready_snap() {
        use crate::lobby::{CarnageStats, Map, MapVoteState};
        use halo_sim::controls::btn;
        use pack_format::InputTick;

        let mut menu = MenuState::new(MenuScreen::AdHocLobby, 0xFFFF, false);
        let mut disp = Display::new(Seat::Guest, true);
        disp.page = NetPage::Room;
        disp.dedicated = true;
        menu.network = Some(disp);
        let mut room = Lobby::new();
        room.set_guest_present(true);
        room.set_arena_roster(Some(ArenaRoster { count: 2, local_seat: 0, ..ArenaRoster::EMPTY }));
        room.set_carnage(CarnageStats {
            round_seq: 1,
            count: 2,
            winner: 0,
            team_mask: 0,
            kills: [15, 3, 0, 0, 0, 0, 0, 0],
            deaths: [3, 15, 0, 0, 0, 0, 0, 0],
            accolades: [crate::lobby::ACCOLADE_MVP, 0, 0, 0, 0, 0, 0, 0],
        });
        let vs = MapVoteState {
            options: [Map::BloodGulch as u8, Map::HangEmHigh as u8, Map::ChillOut as u8],
            counts: [0, 1, 0],
            my_vote: u8::MAX,
            seconds_left: 12,
        };
        room.set_map_vote(Some(vs));
        let c = Controller::new(Seat::Guest, InputTick::default());
        menu.room = Some((room, c));

        // Dismiss Carnage -> lands directly on Row::Vote while map vote is open!
        menu.update_lobby(InputTick::default());
        assert_eq!(menu.room.as_ref().unwrap().1.page(), Page::Carnage);
        menu.update_lobby(InputTick { buttons: btn::CROSS, ..InputTick::default() });
        assert_eq!(menu.room.as_ref().unwrap().1.page(), Page::Room);
        assert_eq!(menu.room.as_ref().unwrap().1.focused(), Row::Vote);

        // Browse right to Hang 'Em High and vote -> queues option 1!
        menu.update_lobby(InputTick::default());
        menu.update_lobby(InputTick { buttons: btn::RIGHT, ..InputTick::default() });
        menu.update_lobby(InputTick::default());
        menu.update_lobby(InputTick { buttons: btn::CROSS, ..InputTick::default() });
        assert_eq!(menu.room.as_mut().unwrap().0.take_vote_request(), Some(1));

        // Apply server tally with my_vote=1 -> UI displays live countdown/counts and VOTED < HANGEM >!
        menu.room.as_mut().unwrap().0.set_map_vote(Some(MapVoteState {
            counts: [0, 2, 0],
            my_vote: 1,
            ..vs
        }));
        let mut saw_tally = false;
        let mut saw_voted = false;
        draw_frontend(&menu, |cmd| match cmd {
            Draw::Column(_, _, _, _, s) if s == "VOTE 12S: GULCH:0 HANG:2 CHILL:0" => saw_tally = true,
            Draw::Text(_, _, _, s) if s == "VOTED < HANGEM >" => saw_voted = true,
            _ => {}
        });
        assert!(saw_tally && saw_voted);

        // Vote closes -> Row::Vote disappears and cursor smoothly snaps to Row::Ready!
        menu.room.as_mut().unwrap().0.set_map_vote(None);
        menu.update_lobby(InputTick::default());
        assert_eq!(menu.room.as_ref().unwrap().1.focused(), Row::Ready);
    }

    #[test]
    fn lobby_chat_presets_and_custom_osk_text_queue_and_render() {
        use crate::lobby::{ChatText, LobbyChat};
        use crate::TextField;
        use halo_sim::controls::btn;
        use pack_format::{campaign::PlayerProfile, InputTick};

        let mut menu = MenuState::new(MenuScreen::AdHocLobby, 0xFFFF, false);
        let mut disp = Display::new(Seat::Guest, true);
        disp.page = NetPage::Room;
        disp.dedicated = true;
        menu.network = Some(disp);
        let mut room = Lobby::new();
        room.set_guest_present(true);
        room.set_arena_roster(Some(ArenaRoster { count: 2, local_seat: 0, ..ArenaRoster::EMPTY }));
        let c = Controller::new(Seat::Guest, InputTick::default());
        menu.room = Some((room, c));
        menu.update_lobby(InputTick::default());

        // Dedicated guest menu replaces redundant VIEW RULES with CHAT.
        assert_eq!(menu.room.as_ref().unwrap().1.rows(), &[Row::Ready, Row::Chat, Row::Leave]);

        // Press SQUARE -> opens chat composer on row 0 ("TYPE MESSAGE...").
        menu.update_lobby(InputTick { buttons: btn::SQUARE, ..InputTick::default() });
        assert_eq!(menu.room.as_ref().unwrap().1.page(), Page::Chat);
        assert_eq!(menu.room.as_ref().unwrap().1.chat_cursor(), 0);

        // Press CROSS on row 0 -> requests OSK LobbyChat input; submitting queues chat & closes composer.
        menu.update_lobby(InputTick { buttons: btn::CROSS, ..InputTick::default() });
        assert_eq!(menu.text_request(), Some(TextField::LobbyChat));
        menu.finish_text(Some("good luck everyone!"));
        assert_eq!(menu.text_request(), None);
        assert_eq!(menu.room.as_ref().unwrap().1.page(), Page::Room);
        let queued = menu.room.as_mut().unwrap().0.take_chat_request().unwrap();
        assert_eq!(queued.as_str(), "GOOD LUCK EVERYONE!");

        // Open composer again, move DOWN to preset 0 ("READY UP!") and RIGHT to preset 1 ("GOOD GAME!").
        menu.update_lobby(InputTick::default());
        menu.update_lobby(InputTick { buttons: btn::SQUARE, ..InputTick::default() });
        menu.update_lobby(InputTick { buttons: btn::DOWN, ..InputTick::default() });
        menu.update_lobby(InputTick { buttons: btn::RIGHT, ..InputTick::default() });
        menu.update_lobby(InputTick { buttons: btn::CROSS, ..InputTick::default() });
        assert_eq!(menu.room.as_ref().unwrap().1.page(), Page::Room);
        let preset = menu.room.as_mut().unwrap().0.take_chat_request().unwrap();
        assert_eq!(preset.as_str(), "GG!");

        // Push a received chat message and verify Draw::ChatLine renders it cleanly.
        let msg = LobbyChat::from_profile(
            1,
            PlayerProfile::from_bytes(b"CHIEF", 2),
            ChatText::from_str("LET'S GO!").unwrap(),
        );
        menu.room.as_mut().unwrap().0.push_chat(msg);
        let mut saw_chat = false;
        draw_frontend(&menu, |cmd| {
            if let Draw::ChatLine(_, _, _, _, sender, body) = cmd {
                if sender == "CHIEF" && body == "LET'S GO!" {
                    saw_chat = true;
                }
            }
        });
        assert!(saw_chat);
    }

    #[test]
    fn dedicated_server_ui_never_implies_player_host() {
        use halo_sim::controls::btn;
        use pack_format::InputTick;

        let has_exact = |m: &MenuState, needle: &str| -> bool {
            let mut found = false;
            draw_frontend(m, |cmd| match cmd {
                Draw::Header(s) | Draw::Text(_, _, _, s) | Draw::Column(_, _, _, _, s) => {
                    if s == needle { found = true; }
                }
                _ => {}
            });
            found
        };
        let has_substr = |m: &MenuState, needle: &str| -> bool {
            let mut found = false;
            draw_frontend(m, |cmd| match cmd {
                Draw::Header(s) | Draw::Text(_, _, _, s) | Draw::Column(_, _, _, _, s) => {
                    if s.contains(needle) { found = true; }
                }
                _ => {}
            });
            found
        };

        // 1. Connecting / Accepting / Offer screens on a dedicated server say SERVER, never HOST.
        for (page, expected) in [
            (NetPage::Contact, "CONTACTING SERVER"),
            (NetPage::Contact, "WAITING FOR SERVER REPLY"),
            (NetPage::Accepting, "WAITING FOR SERVER REPLY"),
            (NetPage::Offer(Rules::DUEL), "SERVER MATCH"),
            (NetPage::Offer(Rules::DUEL), "CONFIRM THE SERVER'S RULES"),
        ] {
            let mut menu = MenuState::new(MenuScreen::AdHocLobby, 0xFFFF, false);
            let mut disp = Display::new(Seat::Guest, true);
            disp.dedicated = true;
            disp.page = page;
            menu.network = Some(disp);
            assert!(has_exact(&menu, expected), "dedicated page missing {expected:?}");
            assert!(!has_substr(&menu, "HOST"), "dedicated page must never mention HOST");
        }

        // 2. Inside a dedicated lobby: pressing START shows auto-start notice (never "HOST ONLY"),
        //    and ConfirmLeave says "LEAVE SERVER?" / "DISCONNECT FROM THIS SERVER?".
        let mut menu = MenuState::new(MenuScreen::AdHocLobby, 0xFFFF, false);
        let mut disp = Display::new(Seat::Guest, true);
        disp.dedicated = true;
        disp.page = NetPage::Room;
        menu.network = Some(disp);
        let mut room = Lobby::new();
        room.set_guest_present(true);
        room.set_arena_roster(Some(ArenaRoster { count: 2, local_seat: 0, ..ArenaRoster::EMPTY }));
        let c = Controller::new(Seat::Guest, InputTick::default());
        menu.room = Some((room, c));
        menu.update_lobby(InputTick::default());

        menu.update_lobby(InputTick { buttons: btn::START, ..InputTick::default() });
        assert!(has_exact(&menu, "MATCH AUTO-STARTS WHEN READY"));
        assert!(!has_substr(&menu, "HOST"));

        menu.update_lobby(InputTick { buttons: btn::CIRCLE, ..InputTick::default() });
        assert!(has_exact(&menu, "LEAVE SERVER?"));
        assert!(has_exact(&menu, "DISCONNECT FROM THIS SERVER?"));
        assert!(!has_substr(&menu, "HOST"));

        // 3. Custom Ad Hoc / Relay rooms (dedicated = false) still accurately refer to HOST.
        let mut adhoc = MenuState::new(MenuScreen::AdHocLobby, 0xFFFF, false);
        let mut ad_disp = Display::new(Seat::Guest, true);
        ad_disp.dedicated = false;
        ad_disp.page = NetPage::Contact;
        adhoc.network = Some(ad_disp);
        assert!(has_exact(&adhoc, "CONTACTING HOST"));
        assert!(has_exact(&adhoc, "WAITING FOR HOST REPLY"));
    }

    #[test]
    fn eight_player_lobby_and_carnage_fit_within_panel_bounds() {
        use crate::lobby::{CarnageStats, ACCOLADE_MVP};
        use pack_format::campaign::PlayerProfile;
        use pack_format::InputTick;

        let mut menu = MenuState::new(MenuScreen::AdHocLobby, 0xFFFF, false);
        let mut disp = Display::new(Seat::Guest, true);
        disp.dedicated = true;
        disp.page = NetPage::Room;
        menu.network = Some(disp);

        let mut ar = ArenaRoster::EMPTY;
        ar.count = 8;
        ar.max_players = 8;
        ar.local_seat = 7;
        ar.ready_mask = 0b1111_1111;
        ar.team_mask = 0b1111_0000;
        for i in 0..8 {
            let nm = [b'P', b'L', b'R', b'1' + i as u8];
            ar.slots[i] = PlayerProfile::from_bytes(&nm, i as u8);
        }
        let mut room = Lobby::new();
        room.set_guest_present(true);
        room.set_arena_roster(Some(ar));
        let c = Controller::new(Seat::Guest, InputTick::default());
        menu.room = Some((room, c));

        // 1. Lobby roster: all 8 player rows stay inside Panel(20, 66, 290, 176).
        let mut seen_lobby_players = 0usize;
        let mut max_lobby_y = 0i16;
        draw_frontend(&menu, |cmd| {
            if let Draw::Text(x, y, _, s) = cmd {
                if x == 45 && s.contains("PLR") {
                    seen_lobby_players += 1;
                    max_lobby_y = max_lobby_y.max(y);
                }
            }
        });
        assert_eq!(seen_lobby_players, 8, "all 8 players must render in lobby roster");
        assert!(max_lobby_y <= 166, "8th lobby row y={max_lobby_y} overflows panel bottom 176");

        // 2. Post-Game Carnage Report: all 8 ranked rows stay inside Panel(20, 78, 460, 212).
        let stats = CarnageStats {
            round_seq: 1,
            count: 8,
            winner: 0,
            team_mask: 0b1111_0000,
            kills: [12, 10, 9, 8, 7, 6, 5, 4],
            deaths: [2, 3, 4, 5, 6, 7, 8, 9],
            accolades: [ACCOLADE_MVP, 0, 0, 0, 0, 0, 0, 0],
        };
        if let Some((ref mut r, _)) = menu.room {
            r.set_carnage(stats);
        }
        menu.update_lobby(InputTick::default());
        assert_eq!(menu.room.as_ref().unwrap().1.page(), Page::Carnage);
        let mut seen_carnage_players = 0usize;
        let mut max_carnage_focus_bot = 0i16;
        draw_frontend(&menu, |cmd| match cmd {
            Draw::Column(48, y, _, _, s) if s.contains("PLR") => {
                seen_carnage_players += 1;
                assert!(y <= 200, "carnage row y={y} overflows panel bottom 212");
            }
            Draw::Focus(26, _, 454, bot) => {
                max_carnage_focus_bot = max_carnage_focus_bot.max(bot);
            }
            _ => {}
        });
        assert_eq!(seen_carnage_players, 8, "all 8 players must render in carnage report");
        assert!(max_carnage_focus_bot <= 210, "8th carnage focus bottom={max_carnage_focus_bot} overflows panel 212");
    }

    #[test]
    fn ready_then_warmup_keeps_both_rows_and_greys_out_warmup_until_ready() {
        use halo_sim::controls::btn;
        use pack_format::InputTick;
        let pad = |buttons| InputTick { buttons, lx: 128, ly: 128, _pad: [0; 2] };

        let mut menu = MenuState::new(MenuScreen::AdHocLobby, 0xFFFF, false);
        let mut disp = Display::new(Seat::Guest, true);
        disp.dedicated = true;
        disp.page = NetPage::Room;
        menu.network = Some(disp);

        let mut ar = ArenaRoster::EMPTY;
        ar.count = 2;
        ar.max_players = 6;
        ar.local_seat = 0;
        ar.warmup = true;
        let mut room = Lobby::new();
        room.set_guest_present(true);
        room.set_arena_roster(Some(ar));
        let c = Controller::new(Seat::Guest, pad(0));
        menu.room = Some((room, c));

        // Initial tick updates controller flags (`warmup_open = true`).
        menu.update_lobby(pad(0));
        let rows = menu.room.as_ref().unwrap().1.rows();
        assert_eq!(rows[0], Row::Ready);
        assert_eq!(rows[1], Row::Warmup);

        // Before READY: READY is shown (never replaced by JOIN WARMUP), WARMUP is Muted.
        let mut saw_ready = false;
        let mut warmup_ink = None;
        draw_frontend(&menu, |cmd| {
            if let Draw::Text(310, _, ink, s) = cmd {
                if s == "READY" { saw_ready = true; }
                if s == "WARMUP" { warmup_ink = Some(ink); }
            }
        });
        assert!(saw_ready, "READY row must remain visible");
        assert_eq!(warmup_ink, Some(Ink::Muted), "WARMUP must be greyed out before READY");

        // Pressing Down -> Cross on WARMUP while unready does NOT queue JoinWarmup.
        menu.update_lobby(pad(btn::DOWN));
        menu.update_lobby(pad(0));
        menu.update_lobby(pad(btn::CROSS));
        menu.update_lobby(pad(0));
        assert!(!menu.room.as_mut().unwrap().0.take_warmup_request());

        // Move back Up -> READY -> press Cross -> WARMUP unlocks and is no longer Muted.
        // Local player is still in the lobby (not in warmup), so their status must read READY.
        menu.update_lobby(pad(btn::UP));
        menu.update_lobby(pad(0));
        menu.update_lobby(pad(btn::CROSS));
        menu.update_lobby(pad(0));
        assert!(menu.room.as_ref().unwrap().0.is_ready(Seat::Guest));
        let mut ar_ready = ar;
        ar_ready.ready_mask = 0b01;
        menu.room.as_mut().unwrap().0.set_arena_roster(Some(ar_ready));
        let mut warmup_ink_after = None;
        let mut status_text: Option<&'static str> = None;
        draw_frontend(&menu, |cmd| {
            if let Draw::Text(x, _, ink, s) = cmd {
                if x == 310 && s == "WARMUP" { warmup_ink_after = Some(ink); }
                if x == 216 || x == 224 {
                    match s {
                        "READY" => status_text = Some("READY"),
                        "IN WARMUP" => status_text = Some("IN WARMUP"),
                        "WARMUP" => status_text = Some("WARMUP"),
                        _ => {}
                    }
                }
            }
        });
        assert_eq!(warmup_ink_after, Some(Ink::Label), "WARMUP must unlock once READY");
        assert_eq!(status_text, Some("READY"), "readied player still in lobby must say READY");

        // When another player is in an active warmup round (in_progress=true), show IN WARMUP.
        let mut ar_live = ar;
        ar_live.in_progress = true;
        ar_live.ready_mask = 0b11;
        menu.room.as_mut().unwrap().0.set_arena_roster(Some(ar_live));
        let mut other_status: Option<&'static str> = None;
        let mut my_status: Option<&'static str> = None;
        draw_frontend(&menu, |cmd| {
            if let Draw::Text(x, 86, _, s) = cmd {
                if x == 216 || x == 224 {
                    my_status = Some(if s == "IN WARMUP" { "IN WARMUP" } else { "READY" });
                }
            }
            if let Draw::Text(x, 100, _, s) = cmd {
                if x == 216 || x == 224 {
                    other_status = Some(if s == "IN WARMUP" { "IN WARMUP" } else { "READY" });
                }
            }
        });
        assert_eq!(my_status, Some("READY"), "local player in lobby must stay READY");
        assert_eq!(other_status, Some("IN WARMUP"), "remote player inside active warmup must say IN WARMUP");

        // Now Down -> Cross on WARMUP queues the server JoinWarmup request!
        menu.update_lobby(pad(btn::DOWN));
        menu.update_lobby(pad(0));
        menu.update_lobby(pad(btn::CROSS));
        assert!(menu.room.as_mut().unwrap().0.take_warmup_request());
    }
}
