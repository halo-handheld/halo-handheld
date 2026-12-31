//! Two adapters can exchange the same bytes while representing each other
//! by unrelated local keys. Neither key is carried by an HPLB message.
use halo_net::{
    lobby::{Capabilities, Lobby, Manifest, Map, Maps, Rules, Seat,
            protocol::{Admission, Guest, Message, Packet, Phase, Refusal, MAX_PACKET}},
    transport::{Fault, Link, Peer, Received, Transport, RECEIVE_CAP},
};
use std::{cell::RefCell, collections::VecDeque, rc::Rc};

type Queue = Rc<RefCell<VecDeque<Vec<u8>>>>;
struct Loopback<A> {
    remote: A,
    rx: Queue,
    tx: Queue,
}

impl<A: Copy + Eq> Transport for Loopback<A> {
    type Address = A;
    type Error = Fault;

    fn validate(&self, target: Option<A>) -> Result<(), Fault> {
        if target.is_some_and(|a| a != self.remote) { return Err(Fault::InvalidPeer); }
        Ok(())
    }
    fn maintain(&mut self, _: u32) -> Result<(), Fault> { Ok(()) }
    fn receive<'a>(&mut self, buf: &'a mut [u8; RECEIVE_CAP]) -> Result<Received<'a, A>, Fault> {
        let Some(bytes) = self.rx.borrow_mut().pop_front() else { return Ok(Received::Idle) };
        buf[..bytes.len()].copy_from_slice(&bytes);
        Ok(Received::Datagram(self.remote, &buf[..bytes.len()]))
    }
    fn send(&mut self, dst: A, bytes: &[u8]) -> Result<(), Fault> {
        self.validate(Some(dst))?;
        self.tx.borrow_mut().push_back(bytes.to_vec());
        Ok(())
    }
}

use pack_format::campaign::PlayerProfile;

const GAME: Manifest = Manifest {
    simulation: 7,
    maps: Maps::new(11, 10, 12, 13, 14, 15, 16, 17, 18),
    capabilities: Capabilities::ALL,
    profile: PlayerProfile::DEFAULT,
};

#[test]
fn portable_different_address_types_handshake_ready_and_cancel() {
    let a = Queue::default();
    let b = Queue::default();
    let server = Loopback { remote: [0x55u8; 16], rx: a.clone(), tx: b.clone() };
    let client = Loopback { remote: 147u16, rx: b, tx: a };
    let guest_prof = PlayerProfile::from_str_with_color("NOBLE SIX", 5);
    let limited = Manifest {
        maps: Maps::new(11, 98, 0, 0, 0, 0, 0, 0, 0),
        capabilities: Capabilities::DUEL,
        profile: guest_prof,
        ..GAME
    };
    let mut host = Link::new(server, Peer::Host(Admission::new(GAME, 82))).unwrap();
    let mut guest = Link::new(client, Peer::Guest(Guest::new(147, limited, 27, 0).unwrap())).unwrap();
    let mut h = Lobby::new();
    let mut g = Lobby::new();
    guest.tick(&mut g, 0, false).unwrap();
    host.tick(&mut h, 1, false).unwrap();
    guest.tick(&mut g, 2, false).unwrap();
    assert!(!g.has_guest() && !h.has_guest());
    guest.tick(&mut g, 3, true).unwrap();
    host.tick(&mut h, 4, false).unwrap();
    guest.tick(&mut g, 5, false).unwrap();
    assert!(matches!(guest.peer(), Peer::Guest(p) if p.phase() == Phase::Joined));
    assert_eq!(h.profile(Seat::Host), PlayerProfile::DEFAULT);
    assert_eq!(h.profile(Seat::Guest), guest_prof);
    assert_eq!(g.profile(Seat::Host), PlayerProfile::DEFAULT);
    assert_eq!(g.profile(Seat::Guest), guest_prof);
    let Peer::Host(admission) = host.peer() else { unreachable!() };
    assert_eq!(admission.compatible().available(), Map::BattleCreek.mask());
    assert_eq!(admission.compatible().capabilities, Capabilities::DUEL);
    h.set_ready(Seat::Host, h.revision(), true).unwrap();
    g.set_ready(Seat::Guest, g.revision(), true).unwrap();
    guest.tick(&mut g, 6, false).unwrap();
    host.tick(&mut h, 7, false).unwrap();
    guest.tick(&mut g, 8, false).unwrap();
    assert!(h.can_start(Seat::Host).is_ok() && g.can_start(Seat::Host).is_ok());
    guest.cancel(&mut g, 9);
    host.tick(&mut h, 10, false).unwrap();
    assert!(!g.has_guest() && !h.has_guest());
    assert!(matches!(host.peer(), Peer::Host(a) if a.compatible() == GAME));
}

#[test]
fn portable_v1_manifest_and_map_wire_ids_stay_stable() {
    let mut buf = [0; MAX_PACKET];
    let packet = Packet { attempt: 5, sequence: 1, session: 0, revision: 0, message: Message::Hello(GAME) };
    let encoded = packet.encode(&mut buf).unwrap();
    assert_eq!(&encoded[24..65], &[7,0,0,0, 11,0,0,0, 10,0,0,0, 12,0,0,0, 13,0,0,0, 14,0,0,0, 15,0,0,0, 16,0,0,0, 17,0,0,0, 18,0,0,0, 3]);
    assert_eq!(Packet::decode(encoded), Ok(packet));
    let offer = Packet { session: 1, revision: 1, message: Message::Offer(Rules::DUEL), ..packet };
    assert_eq!(&offer.encode(&mut buf).unwrap()[24..], &[11, 0, 15, 0, 0]);
    buf[24] = 0;
    assert!(Packet::decode(&buf[..29]).is_err());
    assert_eq!(Map::from_id(10), Some(Map::BloodGulch));
    assert_eq!(Map::from_id(12), Some(Map::HangEmHigh));
    assert_eq!(Map::from_id(13), Some(Map::ChillOut));
    assert_eq!(Map::from_id(14), Some(Map::Wizard));
    assert_eq!(Map::from_id(15), Some(Map::Damnation));
    assert_eq!(Map::from_id(16), Some(Map::Sidewinder));
    assert_eq!(Map::from_id(17), Some(Map::FirefightHalo));
    assert_eq!(Map::from_id(18), Some(Map::FirefightSpark));
}

#[test]
fn portable_negotiation_is_symmetric_and_rejects_unknown_simulations() {
    let other = Manifest { simulation: 8, ..GAME };
    assert_eq!(GAME.shared(other), other.shared(GAME));
    assert_eq!(GAME.check(other, Rules::DUEL), Err(Refusal::Simulation));
    assert_eq!(GAME.shared(other).simulation, 0);
    let absent = Manifest { maps: Maps::new(0, 10, 0, 0, 0, 0, 0, 0, 0), ..GAME };
    assert_eq!(GAME.check(absent, Rules::DUEL), Err(Refusal::Map));
    assert_eq!(GAME.shared(absent).available(), Map::BloodGulch.mask());
}

#[path = "portable/load.rs"]
mod load;
