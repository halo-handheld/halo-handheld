use super::*;
use crate::lobby::{Lobby, Seat};

const BUILD: Manifest = Manifest {
    simulation: 7,
    maps: Maps::new(11, 10, 12, 13, 14, 15, 16, 17, 18),
    capabilities: Capabilities::ALL,
    profile: PlayerProfile::DEFAULT,
};
const A: u16 = 12;
const B: u16 = 14;

fn hello() -> Packet {
    Packet { session: 0, attempt: 5, sequence: 1, revision: 0, message: Message::Hello(BUILD) }
}

fn answer(offer: Packet, sequence: u32, message: Message) -> Packet {
    Packet { sequence, message, ..offer }
}

fn send(host: &mut Admission<u16>, room: &mut Lobby, src: u16, ms: u32, pkt: Packet)
    -> Result<Option<Packet>, Error>
{
    let mut buf = [0; MAX_PACKET];
    host.receive(room, src, ms, pkt.encode(&mut buf)?)
}

fn admitted() -> (Admission<u16>, Lobby, Packet) {
    let mut host = Admission::new(BUILD, 900);
    let mut room = Lobby::new();
    let offer = send(&mut host, &mut room, A, 1, hello()).unwrap().unwrap();
    assert_eq!(offer.message, Message::Offer(Rules::DUEL));
    assert!(!room.has_guest());
    let accept = answer(offer, 2, Message::Accept);
    let state = send(&mut host, &mut room, A, 2, accept).unwrap().unwrap();
    assert!(room.has_guest());
    assert_ne!(state.revision, offer.revision);
    (host, room, state)
}

#[test]
fn golden_bytes_round_trip_and_reject_every_truncation() {
    let mut buf = [0xff; MAX_PACKET];
    let mut p = Packet {
        session: 0x11223344, sequence: 0x05060708, revision: 2,
        attempt: 9, message: Message::Ready(true),
    };
    assert_eq!(p.encode(&mut buf).unwrap(), &[
        b'H', b'P', b'L', b'B', 1, 5, 1, 0, 0x44, 0x33, 0x22, 0x11,
        9, 0, 0, 0, 8, 7, 6, 5, 2, 0, 0, 0, 1,
    ]);
    let teams = Rules {
        mode: MpMode::TeamSlayer, score_limit: 50,
        bots: Bots::Two(Difficulty::Legendary), ..Rules::DUEL
    };
    let teams_ff = Rules {
        mode: MpMode::CaptureTheFlag, variant: MpVariant::Swat, score_limit: 5,
        bots: Bots::Off, friendly_fire: true, ..Rules::DUEL
    };
    let classic_koth = Rules {
        mode: MpMode::KingOfTheHill, score_limit: 120,
        bots: Bots::Off, ..Rules::DUEL
    };
    let crazy_king = Rules {
        mode: MpMode::CrazyKing, score_limit: 120,
        bots: Bots::One(Difficulty::Heroic), ..Rules::DUEL
    };
    let oddball = Rules {
        mode: MpMode::Oddball, score_limit: 120,
        bots: Bots::Off, map: Map::Sidewinder, ..Rules::DUEL
    };
    let team_oddball = Rules {
        mode: MpMode::TeamOddball, score_limit: 180,
        bots: Bots::Two(Difficulty::Normal), map: Map::Sidewinder, ..Rules::DUEL
    };
    for message in [
        Message::Hello(BUILD), Message::Offer(Rules::DUEL), Message::Offer(teams),
        Message::Offer(teams_ff), Message::Offer(classic_koth), Message::Offer(crazy_king),
        Message::Offer(oddball), Message::Offer(team_oddball),
        Message::Accept, Message::Ready(false), Message::Leave,
        Message::State {
            rules: teams,
            host_ready: false,
            guest_ready: true,
            host_profile: PlayerProfile::DEFAULT,
            guest_profile: PlayerProfile::GUEST_DEFAULT,
        },
        Message::Reject(Refusal::Full), Message::Reject(Refusal::Closed),
        Message::Reject(Refusal::Simulation), Message::Reject(Refusal::Map),
        Message::Reject(Refusal::UnsupportedRules), Message::Reject(Refusal::Password),
        Message::HelloLocked { manifest: BUILD, token: 0x0123_4567_89ab_cdef },
    ] {
        if matches!(message, Message::Hello(_) | Message::HelloLocked { .. } | Message::Reject(_)) { p = hello(); }
        else { p.session = 9; p.revision = 3; }
        p.message = message;
        let bytes = p.encode(&mut buf).unwrap();
        assert_eq!(Packet::decode(bytes), Ok(p));
        for n in 0..bytes.len() {
            assert_eq!(Packet::decode(&bytes[..n]), Err(Error::Length));
        }
    }
}

#[test]
fn malformed_packets_do_not_change_the_room_or_advance_the_sequence() {
    let (mut host, mut room, state) = admitted();
    let mut buf = [0; MAX_PACKET];
    let pkt = answer(state, 3, Message::Ready(true));
    let len = pkt.encode(&mut buf).unwrap().len();
    for (index, value, expected) in [
        (0, 0, Error::Magic), (4, 2, Error::Version), (5, 0, Error::Kind),
        (6, 0, Error::Length), (12, 0, Error::Fields), (24, 2, Error::Fields),
    ] {
        let mut bad = buf;
        bad[index] = value;
        assert_eq!(host.receive(&mut room, A, 4, &bad[..len]), Err(expected));
    }
    assert_eq!(Packet::decode(&buf[..len+1]), Err(Error::Length));
    assert_eq!(Packet::decode(&[0; MAX_PACKET+1]), Err(Error::Length));
    assert_eq!(send(&mut host, &mut room, A, 5, state), Err(Error::WrongDirection));
    assert!(!room.is_ready(Seat::Guest));
    send(&mut host, &mut room, A, 6, pkt).unwrap();
    assert!(room.is_ready(Seat::Guest));
}

#[test]
fn strict_rules_and_reserved_bits() {
    let mut buf = [0; MAX_PACKET];
    let p = Packet { session: 1, message: Message::Offer(Rules::DUEL), ..hello() };
    let len = p.encode(&mut buf).unwrap().len();
    for (i, v) in [(24, 0), (25, 2), (26, 16), (27, 3), (28, 1)] {
        let mut bad = buf;
        bad[i] = v;
        assert_eq!(Packet::decode(&bad[..len]), Err(Error::Rules));
    }
    buf[25] = 1;
    buf[27] = 1;
    assert_eq!(Packet::decode(&buf[..len]), Err(Error::Rules));
    let hlen = hello().encode(&mut buf).unwrap().len();
    buf[24 + 40] = 4;
    assert_eq!(Packet::decode(&buf[..hlen]), Err(Error::Fields));
}

#[test]
fn retry_does_not_extend_reservation_and_old_accept_cannot_claim_new_offer() {
    let mut host = Admission::new(BUILD, u32::MAX);
    let mut room = Lobby::new();
    let t = u32::MAX - 10;
    let first = send(&mut host, &mut room, A, t, hello()).unwrap().unwrap();
    let retry = send(&mut host, &mut room, A, 1, hello()).unwrap().unwrap();
    assert_eq!(retry.session, first.session);
    let other = send(&mut host, &mut room, B, 2, hello()).unwrap().unwrap();
    assert_eq!(other.message, Message::Reject(Refusal::Full));
    let now = t.wrapping_add(RESERVATION_MS);
    let fresh = send(&mut host, &mut room, A, now, hello()).unwrap().unwrap();
    assert_ne!(fresh.session, first.session);
    let stale = answer(first, 2, Message::Accept);
    assert_eq!(send(&mut host, &mut room, A, now, stale), Err(Error::WrongSession));
    let early = answer(fresh, 3, Message::Ready(true));
    assert_eq!(send(&mut host, &mut room, A, now, early), Err(Error::NotAdmitted));
    assert!(!room.has_guest());
}

#[test]
fn incompatible_peers_do_not_reserve_the_seat() {
    let mut host = Admission::new(BUILD, 123);
    let mut room = Lobby::new();
    for (manifest, reason) in [
        (Manifest { simulation: 8, ..BUILD }, Refusal::Simulation),
        (Manifest { maps: Maps::new(0, 10, 12, 13, 14, 15, 16, 17, 18), ..BUILD }, Refusal::Map),
        (Manifest { maps: Maps::new(88, 10, 12, 13, 14, 15, 16, 17, 18), ..BUILD }, Refusal::Map),
    ] {
        let p = Packet { message: Message::Hello(manifest), ..hello() };
        let refusal = send(&mut host, &mut room, B, 0, p).unwrap().unwrap();
        assert_eq!(refusal.message, Message::Reject(reason));
    }
    let limited = Manifest { capabilities: Capabilities::DUEL, maps: Maps::new(11, 0, 0, 0, 0, 0, 0, 0, 0), ..BUILD };
    let pkt = Packet { message: Message::Hello(limited), ..hello() };
    send(&mut host, &mut room, A, 1, pkt).unwrap();
    assert_eq!(host.check_rules(Rules::DUEL), Ok(()));
    assert_eq!(host.check_rules(Rules { map: Map::BloodGulch, ..Rules::DUEL }), Err(Refusal::Map));
    assert_eq!(host.check_rules(Rules { bots: Bots::One(Difficulty::Normal), ..Rules::DUEL }),
               Err(Refusal::UnsupportedRules));
    assert_eq!(host.check_rules(Rules { mode: MpMode::TeamSlayer, ..Rules::DUEL }),
               Err(Refusal::UnsupportedRules));
}

#[test]
fn bind_endpoint_and_attempt_and_ignore_old_ready_within_same_revision() {
    let (mut host, mut room, state) = admitted();
    let latest = answer(state, 5, Message::Ready(false));
    assert_eq!(send(&mut host, &mut room, B, 3, latest), Err(Error::WrongPeer));
    let other_peer = 15;
    assert_eq!(send(&mut host, &mut room, other_peer, 3, latest), Err(Error::WrongPeer));
    let other = Packet { attempt: 66, ..latest };
    assert_eq!(send(&mut host, &mut room, A, 3, other), Err(Error::WrongSession));
    send(&mut host, &mut room, A, 3, latest).unwrap();
    for seq in [5, 4, 3] {
        let old = answer(state, seq, Message::Ready(true));
        assert_eq!(send(&mut host, &mut room, A, 4, old), Err(Error::OldSequence));
    }
    assert!(!room.is_ready(Seat::Guest));
    assert!(!room.is_ready(Seat::Host));
    assert!(newer(0, u32::MAX));
    assert!(!newer(u32::MAX, 0));
    assert!(!newer(0x8000_0000, 0));
}

#[test]
fn changing_rules_invalidates_old_readiness_and_loading_blocks_new_arrivals() {
    let (mut host, mut room, state) = admitted();
    room.apply_rules(Seat::Host, Rules { score_limit: 25, ..Rules::DUEL }).unwrap();
    let stale = answer(state, 200, Message::Ready(true));
    assert_eq!(send(&mut host, &mut room, A, 3, stale), Err(Error::StaleRevision));
    let updated = host.snapshot(&room).unwrap();
    let ready = answer(updated, 3, Message::Ready(true));
    send(&mut host, &mut room, A, 4, ready).unwrap();
    room.set_ready(Seat::Host, room.revision(), true).unwrap();
    let retry = send(&mut host, &mut room, A, 5, hello()).unwrap().unwrap();
    assert!(matches!(retry.message, Message::State { host_ready: true, guest_ready: true, .. }));
    room.begin_load(Seat::Host).unwrap();
    let closed = send(&mut host, &mut room, B, 6, hello()).unwrap().unwrap();
    assert_eq!(closed.message, Message::Reject(Refusal::Closed));
    let leave = answer(updated, 4, Message::Leave);
    assert_eq!(send(&mut host, &mut room, A, 7, leave), Ok(None));
    assert!(!room.has_guest() && !room.is_ready(Seat::Host));
    assert_eq!(send(&mut host, &mut room, A, 8, ready), Err(Error::NotAdmitted));
}

#[test]
fn acceptance_must_match_both_the_offer_and_the_current_rules() {
    let mut host = Admission::new(BUILD, 44);
    let mut room = Lobby::new();
    let offer = send(&mut host, &mut room, A, 0, hello()).unwrap().unwrap();
    let rules = Rules { score_limit: 50, ..Rules::DUEL };
    room.apply_rules(Seat::Host, rules).unwrap();
    for revision in [offer.revision, room.revision()] {
        let accept = Packet { revision, ..answer(offer, 2, Message::Accept) };
        assert_eq!(send(&mut host, &mut room, A, 1, accept), Err(Error::StaleRevision));
        assert!(!room.has_guest());
    }
    let fresh = send(&mut host, &mut room, A, 2, hello()).unwrap().unwrap();
    assert_eq!(fresh.message, Message::Offer(rules));
    let accept = answer(fresh, 3, Message::Accept);
    send(&mut host, &mut room, A, 3, accept).unwrap();
    assert!(room.has_guest());
    let rev = room.revision();
    assert_eq!(send(&mut host, &mut room, A, 4, accept), Err(Error::OldSequence));
    assert_eq!(room.revision(), rev);
}

#[test]
fn guest_sequence_wrap_does_not_reapply_previous_readiness() {
    let mut host = Admission::new(BUILD, 77);
    let mut room = Lobby::new();
    let start = Packet { sequence: u32::MAX - 2, ..hello() };
    let offer = send(&mut host, &mut room, A, 1, start).unwrap().unwrap();
    let accept = answer(offer, u32::MAX - 1, Message::Accept);
    let state = send(&mut host, &mut room, A, 2, accept).unwrap().unwrap();
    let ready = answer(state, u32::MAX, Message::Ready(true));
    send(&mut host, &mut room, A, 3, ready).unwrap();
    assert!(room.is_ready(Seat::Guest));
    send(&mut host, &mut room, A, 4, answer(state, 0, Message::Ready(false))).unwrap();
    assert_eq!(send(&mut host, &mut room, A, 5, ready), Err(Error::OldSequence));
    assert!(!room.is_ready(Seat::Guest));
}

#[test]
fn arena_roster_message_roundtrips_and_rejects_invalid_masks() {
    let mut roster = ArenaRoster::EMPTY;
    roster.count = 8;
    roster.max_players = 8;
    roster.local_seat = 7;
    roster.ready_mask = 0b1110_1101;
    roster.team_mask = 0b1111_0000;
    roster.last_winner = 1;
    roster.last_kills = [12, 15, 9, 7, 4, 2, 6, 3];
    roster.countdown_secs = 5;
    roster.in_progress = true;
    for i in 0..8 {
        let label = [b'P', b'1' + i as u8];
        roster.slots[i] = PlayerProfile::from_bytes(&label, i as u8).with_helmet((i as u8 + 5) % 11)
            .with_armor(pack_format::campaign::Armor { left: i as u8, right: 8, chest: 9, secondary: 1, detail: 8 });
    }
    let pkt = Packet {
        session: 7,
        attempt: 5,
        sequence: 3,
        revision: 4,
        message: Message::Roster {
            rules: Rules { mode: MpMode::TeamSlayer, score_limit: 25, ..Rules::DUEL },
            host_ready: true,
            guest_ready: false,
            roster,
        },
    };
    let mut buf = [0u8; MAX_PACKET];
    let wire = pkt.encode(&mut buf).unwrap();
    let len = wire.len();
    assert_eq!(len, HEADER + ROSTER_LEN);
    assert_eq!(Packet::decode(wire), Ok(pkt));
    for n in 0..len {
        assert_eq!(Packet::decode(&wire[..n]), Err(Error::Length));
    }
    let mut bad = buf;
    bad[24 + 6] = 6; // count=6
    bad[24 + 9] = 0x40; // ready bit out of bounds for count=6
    assert_eq!(Packet::decode(&bad[..len]), Err(Error::Fields));
    let mut bad_seat = buf;
    bad_seat[24 + 8] = 8; // local_seat >= count (8)
    assert_eq!(Packet::decode(&bad_seat[..len]), Err(Error::Fields));
}

#[test]
fn versioned_rejection_and_game_version_ordering_and_formatting() {
    use crate::lobby::{GameVersion, ReleasePhase, GAME_VERSION};
    let mut fbuf = [0u8; 20];
    assert!(!GAME_VERSION.format_str(&mut fbuf).is_empty());
    let alpha = GameVersion { phase: ReleasePhase::Alpha, major: 1, minor: 0, patch: 0 };
    let next = GameVersion { phase: ReleasePhase::Alpha, major: 1, minor: 0, patch: 1 };
    let beta = GameVersion { phase: ReleasePhase::Beta, major: 1, minor: 0, patch: 0 };
    let rel = GameVersion { phase: ReleasePhase::Release, major: 1, minor: 2, patch: 3 };
    assert!(alpha < next && next < beta && beta < rel);
    assert_eq!(alpha.format_str(&mut fbuf), "ALPHA 1.0.0");
    assert_eq!(beta.format_str(&mut fbuf), "BETA 1.0.0");
    assert_eq!(rel.format_str(&mut fbuf), "1.2.3");

    let mut host = Admission::new(BUILD, 99).with_required_version(next);
    let mut room = Lobby::new();
    let older = Manifest { simulation: BUILD.simulation - 1, ..BUILD };
    let p = Packet { message: Message::Hello(older), ..hello() };
    let reply = send(&mut host, &mut room, B, 0, p).unwrap().unwrap();
    assert_eq!(
        reply.message,
        Message::RejectVersion { required: next, revision: BUILD.simulation }
    );
    let mut buf = [0u8; MAX_PACKET];
    let wire = reply.encode(&mut buf).unwrap();
    assert_eq!(Packet::decode(wire), Ok(reply));
}

#[test]
fn multilingual_chat_and_profile_wire_round_trip_and_reject_invalid_utf8() {
    use crate::lobby::{ChatText, LobbyChat};
    use pack_format::campaign::PlayerProfile;

    let mut buf = [0u8; MAX_PACKET];
    let cases = [
        ("José Peña", "JOSÉ PEÑA", "¡Buena partida! ¿Otra más?", "¡BUENA PARTIDA! ¿OTRA MÁS?"),
        ("스파르탄", "스파르탄", "준비하세요! 가자!", "준비하세요! 가자!"),
        ("マスター", "マスター", "準備OK！ よろしく！", "準備OK！ よろしく！"),
        ("士官長", "士官長", "再来一局！准备好了！", "再来一局！准备好了！"),
    ];
    for (idx, (raw_name, exp_name, raw_msg, exp_msg)) in cases.iter().enumerate() {
        let profile = PlayerProfile::from_str_with_color(raw_name, idx as u8);
        assert_eq!(profile.as_str(), *exp_name);

        let chat = ChatText::from_str(raw_msg).expect("valid multilingual chat");
        assert_eq!(chat.as_str(), *exp_msg);

        let send_pkt = Packet {
            session: 42,
            attempt: 1,
            sequence: idx as u32 + 1,
            revision: 3,
            message: Message::SendChat(chat),
        };
        let wire = send_pkt.encode(&mut buf).unwrap();
        assert_eq!(Packet::decode(wire), Ok(send_pkt));

        let bcast = LobbyChat::from_profile(idx as u32 + 1, profile, chat);
        assert_eq!(bcast.sender_str(), *exp_name);
        assert_eq!(bcast.text.as_str(), *exp_msg);
        let bcast_pkt = Packet {
            session: 42,
            attempt: 1,
            sequence: idx as u32 + 10,
            revision: 3,
            message: Message::Chat(bcast),
        };
        let wire = bcast_pkt.encode(&mut buf).unwrap();
        assert_eq!(Packet::decode(wire), Ok(bcast_pkt));
    }

    // Corrupt a multi-byte UTF-8 sequence in a wire SendChat packet and confirm decode rejects it.
    let mut bad = Packet {
        session: 42,
        attempt: 1,
        sequence: 99,
        revision: 3,
        message: Message::SendChat(ChatText::from_str("스파르탄").unwrap()),
    }
    .encode(&mut buf)
    .unwrap()
    .to_vec();
    // Payload starts at offset 28: byte 28 = len, bytes 29.. = UTF-8 text.
    bad[29] = 0xFF;
    assert_eq!(Packet::decode(&bad), Err(Error::Fields));
}

const SECRET: &[u8] = b"MOSS 117";

fn guest_hello(attempt: u32, password: Option<&[u8]>) -> Packet {
    let mut room = Lobby::new();
    let mut guest = Guest::new(A, BUILD, attempt, 0).unwrap();
    if let Some(pw) = password { guest = guest.with_password(pw); }
    guest.poll(&mut room, 0).unwrap()
}

#[test]
fn default_admission_is_unlocked_and_never_asks_for_a_password() {
    let host = Admission::<u16>::new(BUILD, 900);
    assert!(!host.locked());
    // An empty or invalid password leaves the lobby public.
    assert!(!Admission::<u16>::new(BUILD, 900).with_password(b"").locked());
    assert!(!Admission::<u16>::new(BUILD, 900).with_password(&[b'x'; PASSWORD_MAX + 1]).locked());
    assert!(!Admission::<u16>::new(BUILD, 900).with_password(b"bad\x07").locked());
    let (_, room, _) = admitted();
    assert!(room.has_guest());
    // Extra token on an unlocked server is harmless.
    let mut host = Admission::<u16>::new(BUILD, 900);
    let mut room = Lobby::new();
    let reply = send(&mut host, &mut room, A, 1, guest_hello(5, Some(SECRET))).unwrap().unwrap();
    assert!(matches!(reply.message, Message::Offer(_)));
}

#[test]
fn locked_lobby_admits_only_the_correct_password() {
    let new_host = || Admission::<u16>::new(BUILD, 900).with_password(SECRET);
    assert!(new_host().locked());
    // Correct password admits.
    let mut host = new_host();
    let mut room = Lobby::new();
    let offer = send(&mut host, &mut room, A, 1, guest_hello(5, Some(SECRET))).unwrap().unwrap();
    assert_eq!(offer.message, Message::Offer(Rules::DUEL));
    send(&mut host, &mut room, A, 2, answer(offer, 2, Message::Accept)).unwrap().unwrap();
    assert!(room.has_guest());
    // Wrong, missing and case-changed passwords all get `Refusal::Password`.
    for attempt in [None, Some(&b"MOSS 118"[..]), Some(&b"moss 117"[..]), Some(&b"MOSS 11"[..])] {
        let mut host = new_host();
        let mut room = Lobby::new();
        let reply = send(&mut host, &mut room, A, 1, guest_hello(5, attempt)).unwrap().unwrap();
        assert_eq!(reply.message, Message::Reject(Refusal::Password));
        assert!(!room.has_guest());
        // A refusal never reserves the seat: the right password still gets in afterwards.
        let ok = send(&mut host, &mut room, B, 2, guest_hello(6, Some(SECRET))).unwrap().unwrap();
        assert!(matches!(ok.message, Message::Offer(_)));
    }
}

#[test]
fn password_token_is_salted_by_attempt_and_plaintext_never_hits_the_wire() {
    let (a, b) = (guest_hello(5, Some(SECRET)), guest_hello(6, Some(SECRET)));
    let (Message::HelloLocked { token: ta, .. }, Message::HelloLocked { token: tb, .. }) =
        (a.message, b.message) else { panic!("expected locked hello") };
    assert_ne!(ta, tb);
    assert_eq!(ta, password_token(SECRET, 5));
    let mut buf = [0; MAX_PACKET];
    let bytes = a.encode(&mut buf).unwrap();
    assert_eq!(bytes.len(), HEADER + HELLO_LOCKED_LEN);
    assert!(!bytes.windows(SECRET.len()).any(|w| w == SECRET));
    assert!(!bytes.windows(4).any(|w| w == b"MOSS"));
    // A token captured for one attempt cannot be replayed under another attempt id.
    let replay = Packet { attempt: 9, ..a };
    let mut host = Admission::<u16>::new(BUILD, 900).with_password(SECRET);
    let mut room = Lobby::new();
    let reply = send(&mut host, &mut room, A, 1, replay).unwrap().unwrap();
    assert_eq!(reply.message, Message::Reject(Refusal::Password));
    assert!(token_eq(5, 5) && !token_eq(5, 6) && !token_eq(0, u64::MAX));
    assert!(valid_password(b"A") && valid_password(&[b'z'; PASSWORD_MAX]));
    assert!(!valid_password(b"") && !valid_password(&[b'z'; PASSWORD_MAX + 1]) && !valid_password("é".as_bytes()));
}

#[test]
fn guest_surfaces_wrong_password_as_rejection() {
    let mut host = Admission::<u16>::new(BUILD, 900).with_password(SECRET);
    let mut room = Lobby::new();
    let mut guest_room = Lobby::new();
    let mut guest = Guest::new(A, BUILD, 5, 0).unwrap().with_password(b"WRONG");
    let hello = guest.poll(&mut guest_room, 0).unwrap();
    let mut buf = [0; MAX_PACKET];
    let reply = host.receive(&mut room, A, 0, hello.encode(&mut buf).unwrap()).unwrap().unwrap();
    let mut rbuf = [0; MAX_PACKET];
    guest.receive(&mut guest_room, A, 1, reply.encode(&mut rbuf).unwrap()).unwrap();
    assert_eq!(guest.phase(), Phase::Rejected(Refusal::Password));
}

#[test]
fn service_tags_ride_hello_hello_locked_state_and_roster_at_exact_offsets() {
    let tagged = PlayerProfile::from_bytes(b"MOSS", 3).with_service_tag(b"s06");
    assert_eq!(tagged.service_tag_str(), "S06");
    let mut buf = [0u8; MAX_PACKET];

    // Hello: 41 manifest bytes + 22-byte tagged profile = 63; tag at payload 59..63.
    let build = Manifest { profile: tagged, ..BUILD };
    let pkt = Packet { message: Message::Hello(build), ..hello() };
    let wire = pkt.encode(&mut buf).unwrap();
    assert_eq!(wire.len(), HEADER + 63);
    assert_eq!(&wire[HEADER + 41..HEADER + 63], &tagged.to_wire_tagged());
    assert_eq!(&wire[HEADER + 59..HEADER + 63], b"S06\0");
    assert_eq!(Packet::decode(wire), Ok(pkt));

    // HelloLocked: Hello + u64 token at payload 63..71.
    let locked = Packet { message: Message::HelloLocked { manifest: build, token: 0x0102_0304_0506_0708 }, ..hello() };
    let wire = locked.encode(&mut buf).unwrap();
    assert_eq!(wire.len(), HEADER + 71);
    assert_eq!(&wire[HEADER + 63..HEADER + 71], &0x0102_0304_0506_0708u64.to_le_bytes());
    assert_eq!(Packet::decode(wire), Ok(locked));

    // State: rules(5) + ready(1) + host profile 6..28 + guest profile 28..50.
    let guest = PlayerProfile::from_bytes(b"CHIEF", 1).with_service_tag(b"117");
    let state = Packet {
        session: 1, revision: 1,
        message: Message::State {
            rules: Rules::DUEL, host_ready: true, guest_ready: false,
            host_profile: tagged, guest_profile: guest,
        },
        ..hello()
    };
    let wire = state.encode(&mut buf).unwrap();
    assert_eq!(wire.len(), HEADER + 50);
    assert_eq!(&wire[HEADER + 6..HEADER + 28], &tagged.to_wire_tagged());
    assert_eq!(&wire[HEADER + 28..HEADER + 50], &guest.to_wire_tagged());
    assert_eq!(Packet::decode(wire), Ok(state));

    // Roster: seats at 12 + 22*i, last_kills at 188..204, countdown byte at 204, payload 205.
    let mut roster = ArenaRoster::EMPTY;
    roster.count = 8;
    roster.max_players = 8;
    roster.local_seat = 1;
    roster.last_kills = [1, 2, 3, 4, 5, 6, 7, 8];
    roster.countdown_secs = 9;
    for i in 0..8 {
        let tag = [b'A' + i as u8, b'0' + i as u8];
        roster.slots[i] = PlayerProfile::from_bytes(&[b'P', b'1' + i as u8], i as u8).with_service_tag(&tag);
    }
    let pkt = Packet {
        session: 1, revision: 1,
        message: Message::Roster { rules: Rules::DUEL, host_ready: false, guest_ready: false, roster },
        ..hello()
    };
    let wire = pkt.encode(&mut buf).unwrap();
    assert_eq!(wire.len(), HEADER + ROSTER_LEN);
    assert!(wire.len() <= MAX_PACKET);
    for i in 0..8 {
        let off = HEADER + 12 + i * 22;
        assert_eq!(&wire[off..off + 22], &roster.slots[i].to_wire_tagged());
    }
    assert_eq!(u16::from_le_bytes([wire[HEADER + ROSTER_KILLS], wire[HEADER + ROSTER_KILLS + 1]]), 1);
    assert_eq!(wire[HEADER + ROSTER_COUNTDOWN], 9);
    let Ok(Packet { message: Message::Roster { roster: back, .. }, .. }) = Packet::decode(wire) else { panic!() };
    assert_eq!(back.slots[7].service_tag_str(), "H7");

    // Corrupt service-tag bytes (lowercase / control / non-ASCII) are rejected, never sanitized.
    let mut bad = pkt.encode(&mut buf).unwrap().to_vec();
    bad[HEADER + 12 + 18] = b'a';
    assert_eq!(Packet::decode(&bad), Err(Error::Fields));
    // Legacy-length payloads from rev 18 peers (46/54/40/127 B) are length errors, not misparses.
    let legacy = Packet { message: Message::Hello(BUILD), ..hello() }.encode(&mut buf).unwrap().to_vec();
    let mut old = legacy[..HEADER + 46].to_vec();
    old[6..8].copy_from_slice(&46u16.to_le_bytes());
    assert_eq!(Packet::decode(&old), Err(Error::Length));
}

#[test]
fn roster_warmup_bit6_keeps_151_bytes_and_rejects_countdown_over_60() {
    let mut roster = ArenaRoster::EMPTY;
    roster.count = 3;
    roster.max_players = 6;
    roster.countdown_secs = 25;
    roster.warmup = true;
    roster.in_progress = true;
    let mk = |roster| Packet {
        session: 1, revision: 1,
        message: Message::Roster { rules: Rules::DUEL, host_ready: false, guest_ready: false, roster },
        ..hello()
    };
    let mut buf = [0u8; MAX_PACKET];
    let wire = mk(roster).encode(&mut buf).unwrap().to_vec();
    assert_eq!(wire.len(), HEADER + ROSTER_LEN, "roster length fits 8x 22-byte profiles");
    assert_eq!(wire[HEADER + ROSTER_COUNTDOWN], 0x80 | 0x40 | 25);
    let Ok(Packet { message: Message::Roster { roster: back, .. }, .. }) = Packet::decode(&wire) else { panic!() };
    assert!(back.warmup && back.in_progress);
    assert_eq!(back.countdown_secs, 25);

    // Warmup alone (no in_progress) and the three-flag combinations round-trip.
    for (warmup, in_progress, secs) in [(true, false, 0u8), (false, true, 60), (true, true, 60), (false, false, 1)] {
        let r = ArenaRoster { warmup, in_progress, countdown_secs: secs, ..roster };
        let wire = mk(r).encode(&mut buf).unwrap().to_vec();
        let Ok(Packet { message: Message::Roster { roster: back, .. }, .. }) = Packet::decode(&wire) else { panic!() };
        assert_eq!((back.warmup, back.in_progress, back.countdown_secs), (warmup, in_progress, secs));
    }

    // Decoder rejects 61..=63 in the 6-bit countdown field, regardless of flag bits.
    for secs in 61..=63u8 {
        for flags in [0u8, 0x40, 0x80, 0xC0] {
            let mut bad = wire.clone();
            bad[HEADER + ROSTER_COUNTDOWN] = flags | secs;
            assert_eq!(Packet::decode(&bad), Err(Error::Fields), "secs={secs} flags={flags:#x}");
        }
    }
    // Encoder refuses an out-of-range countdown rather than leaking it into bit 6.
    assert!(mk(ArenaRoster { countdown_secs: 61, ..roster }).encode(&mut buf).is_err());
    assert!(mk(ArenaRoster { countdown_secs: 64, ..roster }).encode(&mut buf).is_err());
}
