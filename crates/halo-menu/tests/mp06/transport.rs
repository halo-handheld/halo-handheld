//! One console runs the native adapter against the recording SDK. The
//! opposite console only sees the byte strings that crossed that boundary.
use super::{adhoc::PORT, calls, device, handler, setup, Endpoint,
            Error, Phase, Radio, CLEAN, SECOND};
use halo_menu::lobby::{
    protocol::{Admission, Guest, Maps, Capabilities, Manifest, Message, Packet, Phase as GuestPhase, MAX_PACKET},
    Lobby, Seat,
};

use halo_net::transport::Peer;
type Link = halo_net::transport::Link<Radio>;

const LOCAL: Endpoint = Endpoint { mac: [4; 6], port: PORT };
const REMOTE: Endpoint = Endpoint { mac: [8; 6], port: PORT };
const OTHER: Endpoint = Endpoint { mac: [6; 6], port: PORT };
const CONTENT: Manifest = Manifest {
    simulation: 7,
    maps: Maps::new(11, 10, 12, 13, 14, 15, 16, 17, 18),
    capabilities: Capabilities::ALL,
    profile: pack_format::campaign::PlayerProfile::DEFAULT,
};

fn connected(host: bool) -> Radio {
    device(|d| {
        d.state = 1;
        d.found = vec![(SECOND, 0)];
    });
    let mut radio = if host { Radio::host(1, 0).unwrap() } else {
        let mut radio = Radio::scan(0).unwrap();
        handler().fire(3, 0);
        assert_eq!(radio.poll(0), Ok(Phase::Rooms));
        radio.join(0, 0).unwrap();
        radio
    };
    assert_eq!(radio.poll(0), Ok(Phase::Connected));
    calls();
    radio
}

fn guest() -> Link {
    let client = Guest::new(REMOTE, CONTENT, 70, 0).unwrap();
    let link = Link::new(connected(false), Peer::Guest(client)).unwrap();
    assert_eq!(calls(), ["peers"]);
    link
}

fn host() -> Link {
    Link::new(connected(true), Peer::Host(Admission::new(CONTENT, 41))).unwrap()
}

fn phase(link: &Link) -> GuestPhase {
    let Peer::Guest(client) = link.peer() else { panic!("expected guest") };
    client.phase()
}

fn wire(pkt: Packet) -> Vec<u8> {
    pkt.encode(&mut [0; MAX_PACKET]).unwrap().to_vec()
}

fn queue(src: Endpoint, bytes: Vec<u8>) {
    device(|d| d.rx.push_back((src, bytes)));
}

fn outgoing() -> Vec<u8> {
    device(|d| {
        assert_eq!(d.tx.len(), 1);
        let (dst, bytes) = d.tx.pop().unwrap();
        assert_eq!(dst, REMOTE);
        assert_eq!(wire(Packet::decode(&bytes).unwrap()), bytes);
        bytes
    })
}

fn quiet() { device(|d| assert!(d.tx.is_empty())); }

fn hello() -> Vec<u8> {
    wire(Guest::new(LOCAL, CONTENT, 70, 0).unwrap().poll(&mut Lobby::new(), 0).unwrap())
}

#[test]
fn mp06b_guest_handshake_requires_visible_offer_syncs_ready_and_leaves() {
    let _guard = setup();
    let mut link = guest();
    let mut room = Lobby::new();
    let mut server = Admission::new(CONTENT, 41);
    let mut remote = Lobby::new();
    link.tick(&mut room, 0, false).unwrap();
    let offer = server.receive(&mut remote, LOCAL, 0, &outgoing()).unwrap().unwrap();
    queue(OTHER, wire(offer));
    queue(Endpoint { port: PORT - 1, ..REMOTE }, wire(offer));
    link.tick(&mut room, 1, false).unwrap();
    assert_eq!(phase(&link), GuestPhase::Joining);
    queue(REMOTE, wire(offer));
    link.tick(&mut room, 2, true).unwrap();
    assert_eq!(phase(&link), GuestPhase::Offered(remote.rules()));
    quiet();
    link.tick(&mut room, 3, true).unwrap();
    let state = server.receive(&mut remote, LOCAL, 3, &outgoing()).unwrap().unwrap();
    queue(REMOTE, wire(state));
    link.tick(&mut room, 4, false).unwrap();
    assert_eq!(phase(&link), GuestPhase::Joined);
    assert!(room.has_guest() && remote.has_guest());
    room.set_ready(Seat::Guest, room.revision(), true).unwrap();
    link.tick(&mut room, 5, false).unwrap();
    server.receive(&mut remote, LOCAL, 5, &outgoing()).unwrap();
    assert!(remote.is_ready(Seat::Guest));
    link.cancel(&mut room, 6);
    assert!(!room.has_guest());
    assert!(server.receive(&mut remote, LOCAL, 6, &outgoing()).unwrap().is_none());
    assert!(!remote.has_guest());
    assert!(calls().ends_with(&CLEAN));
}

#[test]
fn mp06b_host_limits_each_frame_filters_noise_and_expires_silent_guest() {
    let _guard = setup();
    let mut link = host();
    let mut room = Lobby::new();
    let mut guest = Guest::new(LOCAL, CONTENT, 70, 0).unwrap();
    let mut remote = Lobby::new();
    let hello = wire(guest.poll(&mut remote, 0).unwrap());
    for bad in [LOCAL, Endpoint { mac: [0; 6], port: PORT },
                Endpoint { mac: [255; 6], port: PORT }, Endpoint { port: 0, ..REMOTE }] {
        queue(bad, hello.clone());
    }
    let mut padded = hello.clone();
    padded.push(0);
    for bad in [vec![], vec![0; MAX_PACKET], padded, vec![0; 1200]] {
        queue(REMOTE, bad);
    }
    queue(REMOTE, hello);
    for now in 0..2 {
        link.tick(&mut room, now, false).unwrap();
        assert_eq!(calls(), ["state", "recv", "recv", "recv", "recv"]);
        quiet();
    }
    link.tick(&mut room, 2, false).unwrap();
    guest.receive(&mut remote, LOCAL, 2, &outgoing()).unwrap();
    let accept = wire(guest.accept(3).unwrap());
    queue(OTHER, accept.clone());
    queue(REMOTE, accept);
    link.tick(&mut room, 3, false).unwrap();
    guest.receive(&mut remote, LOCAL, 3, &outgoing()).unwrap();
    assert!(remote.has_guest() && room.has_guest());
    room.set_ready(Seat::Host, room.revision(), true).unwrap();
    link.tick(&mut room, 503, false).unwrap();
    guest.receive(&mut remote, LOCAL, 503, &outgoing()).unwrap();
    assert!(remote.is_ready(Seat::Host));
    link.tick(&mut room, 5003, false).unwrap();
    assert!(!room.has_guest() && !room.is_ready(Seat::Host));
    quiet();
    link.cancel(&mut room, 5100);
    assert!(calls().ends_with(&CLEAN));
}

#[test]
fn mp06b_oversized_datagram_cannot_pin_receive_queue() {
    let _guard = setup();
    let mut link = host();
    let mut room = Lobby::new();
    queue(REMOTE, vec![0; halo_net::transport::RECEIVE_CAP + 1]);
    link.tick(&mut room, 0, false).unwrap();
    assert_eq!(calls(), ["state", "recv", "-PDP", "PDP"]);
    quiet();
    for len in [-1, i32::MAX] {
        device(|d| d.reported_len = Some(len));
        queue(REMOTE, hello());
        link.tick(&mut room, 1, false).unwrap();
        quiet();
    }
    queue(REMOTE, hello());
    link.tick(&mut room, 2, false).unwrap();
    assert!(matches!(Packet::decode(&outgoing()).unwrap().message, Message::Offer(_)));
}

#[test]
fn mp06b_full_send_queue_retries_on_protocol_clock_then_times_out() {
    let _guard = setup();
    let mut link = guest();
    let mut room = Lobby::new();
    device(|d| d.blocked = true);
    link.tick(&mut room, 0, false).unwrap();
    assert_eq!(calls(), ["state", "recv", "send"]);
    device(|d| d.blocked = false);
    link.tick(&mut room, 499, false).unwrap();
    assert_eq!(calls(), ["state", "recv"]);
    quiet();
    link.tick(&mut room, 500, false).unwrap();
    assert_eq!(Packet::decode(&outgoing()).unwrap().sequence, 2);
    link.tick(&mut room, 5000, false).unwrap();
    assert_eq!(phase(&link), GuestPhase::TimedOut);
    assert!(calls().ends_with(&CLEAN));
    drop(link);
    assert!(calls().is_empty());
}

#[test]
fn mp06b_invalid_host_or_unbound_socket_never_sends() {
    let _guard = setup();
    let unbound = Radio::host(1, 0).unwrap();
    let result = Link::new(unbound, Peer::Host(Admission::new(CONTENT, 41)));
    assert_eq!(result.err(), Some(Error::Closed));
    for bad in [LOCAL, Endpoint { mac: [255; 6], ..REMOTE },
                Endpoint { mac: [0; 6], ..REMOTE }, Endpoint { port: PORT + 1, ..REMOTE }] {
        let client = Guest::new(bad, CONTENT, 70, 0).unwrap();
        assert_eq!(Link::new(connected(false), Peer::Guest(client)).err(), Some(Error::InvalidPeer));
        assert_eq!(calls(), CLEAN);
    }
    quiet();
}

#[test]
fn mp06b_socket_failures_release_control_even_if_link_is_retained() {
    let _guard = setup();
    let mut room = Lobby::new();
    for (failure, stage) in [("send", "PDP send"), ("recv", "PDP receive"), ("PDP", "PDP")] {
        let mut link = guest();
        if failure == "PDP" { queue(REMOTE, vec![0; 1600]); }
        device(|d| d.fail = Some(failure));
        assert_eq!(link.tick(&mut room, 0, false), Err(Error::Sdk(stage, -91)));
        assert_eq!(phase(&link), GuestPhase::Cancelled);
        let log = calls();
        assert_eq!(log.iter().filter(|&&s| s == "-PDP").count(), 1);
        assert!(log.ends_with(&CLEAN[1..]));
        device(|d| d.fail = None);
        drop(host());
        drop(link);
    }
}

#[test]
fn mp06b_cancel_during_offer_does_not_wait_for_send_capacity() {
    let _guard = setup();
    let mut link = guest();
    let mut room = Lobby::new();
    link.tick(&mut room, 0, false).unwrap();
    let mut server = Admission::new(CONTENT, 41);
    let offer = server.receive(&mut Lobby::new(), LOCAL, 0, &outgoing()).unwrap().unwrap();
    queue(REMOTE, wire(offer));
    link.tick(&mut room, 1, false).unwrap();
    calls();
    device(|d| d.blocked = true);
    link.cancel(&mut room, 2);
    let log = calls();
    assert_eq!(log[0], "send");
    assert_eq!(log[1..], CLEAN);
    quiet();
    drop(host());
}

#[test]
fn mp06b_wlan_loss_clears_both_ready_flags_and_prevents_launch() {
    let _guard = setup();
    let mut link = host();
    let mut room = Lobby::new();
    let mut guest = Guest::new(LOCAL, CONTENT, 70, 0).unwrap();
    let mut remote = Lobby::new();
    queue(REMOTE, wire(guest.poll(&mut remote, 0).unwrap()));
    link.tick(&mut room, 0, false).unwrap();
    guest.receive(&mut remote, LOCAL, 0, &outgoing()).unwrap();
    queue(REMOTE, wire(guest.accept(1).unwrap()));
    link.tick(&mut room, 1, false).unwrap();
    guest.receive(&mut remote, LOCAL, 1, &outgoing()).unwrap();
    room.set_ready(Seat::Host, room.revision(), true).unwrap();
    remote.set_ready(Seat::Guest, remote.revision(), true).unwrap();
    queue(REMOTE, wire(guest.poll(&mut remote, 2).unwrap()));
    link.tick(&mut room, 2, false).unwrap();
    assert!(room.can_start(Seat::Host).is_ok());
    calls();
    device(|d| d.off = true);
    assert_eq!(link.tick(&mut room, 3, false), Err(Error::WlanOff));
    assert!(!room.has_guest() && !room.is_ready(Seat::Host) && !room.is_ready(Seat::Guest));
    assert!(room.can_start(Seat::Host).is_err());
    assert_eq!(calls(), CLEAN);
}

#[test]
fn mp06c_peer_list_uses_wide_time_and_excludes_stale_self_and_duplicate_addresses() {
    use super::NOW_US;
    let _guard = setup();
    let radio = connected(false);
    device(|d| d.peers = vec![
        ([4; 6], b"SELF", NOW_US), ([6; 6], b"DUP1", NOW_US), ([6; 6], b"DUP2", NOW_US),
        ([8; 6], b"  NAME\x01\0after", NOW_US - 2000), ([10; 6], b"OLD", NOW_US - 5_000_000),
        ([12; 6], b"GONE", 0), ([14; 6], b"FUTURE", NOW_US + 1),
        ([16; 6], b"OVERLY LONG NICKNAME", NOW_US - 4_999_999),
    ]);
    let peers = radio.peers().unwrap();
    let found = peers.entries();
    assert_eq!(found.len(), 2);
    assert_eq!(found[0].endpoint, REMOTE);
    assert_eq!(found[0].label.text(), "NAME?");
    assert_eq!(found[1].label.text(), "OVERLY LONG NICK");
    device(|d| d.peers.clear());
    assert!(radio.peers().unwrap().entries().is_empty());
}

#[test]
fn mp06c_recheck_selected_peer_after_reorder_and_disappearance() {
    use super::NOW_US;
    let _guard = setup();
    for gone in [false, true] {
        let radio = connected(false);
        device(|d| d.peers = vec![(OTHER.mac, b"SAME", NOW_US), (REMOTE.mac, b"SAME", NOW_US)]);
        let selected = radio.peers().unwrap().entries()[1];
        device(|d| {
            if gone { d.peers.pop(); } else { d.peers.reverse(); }
        });
        let client = Guest::new(selected.endpoint, CONTENT, 70, 0).unwrap();
        let result = Link::new(radio, Peer::Guest(client));
        if gone {
            assert_eq!(result.err(), Some(Error::InvalidPeer));
            quiet();
            assert!(calls().ends_with(&CLEAN));
        } else {
            let mut link = result.unwrap();
            link.tick(&mut Lobby::new(), 0, false).unwrap();
            assert_eq!(outgoing(), hello());
        }
    }
}

#[test]
fn mp06c_malformed_or_truncated_peer_lists_never_choose_a_host() {
    use super::NOW_US;
    let _guard = setup();
    let radio = connected(false);
    device(|d| d.peers.push((OTHER.mac, b"SECOND", NOW_US)));
    for fault in 1..=4 {
        device(|d| d.peer_fault = fault);
        assert_eq!(radio.peers().err(), Some(Error::BadPeers));
    }
    device(|d| {
        d.peer_fault = 0;
        d.peers = vec![([8; 6], b"EXCESS", NOW_US); 12];
    });
    assert_eq!(radio.peers().err(), Some(Error::BadPeers));
    device(|d| d.fail = Some("peers"));
    assert_eq!(radio.peers().err(), Some(Error::Sdk("peers", -91)));
    quiet();
}
