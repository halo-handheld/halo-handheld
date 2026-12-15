//! Paired links use independent clocks and address types. Both services run
//! against the production packet codec and nonblocking transport driver.
use super::*;
use halo_net::lobby::{
    Block, LoadedMap, LoadFailure, LoadStage, LoadTicket, LOAD_TIMEOUT_MS, SIMULATION_REVISION,
    protocol::{Error, REFRESH_MS},
};

struct Pair {
    host: Link<Loopback<u16>>,
    guest: Link<Loopback<[u8; 6]>>,
    h: Lobby,
    g: Lobby,
    to_host: Queue,
    to_guest: Queue,
    time: u32,
}

const OFFSET: u32 = u32::MAX - 1500;

impl Pair {
    fn new(loader: bool) -> Self {
        let game = Manifest { simulation: SIMULATION_REVISION, capabilities: Capabilities::DUEL, ..GAME };
        let a = Queue::default();
        let b = Queue::default();
        let server = Loopback { remote: 42, rx: a.clone(), tx: b.clone() };
        let client = Loopback { remote: [3; 6], rx: b.clone(), tx: a.clone() };
        let guest = Guest::new([3; 6], game, 97, OFFSET).unwrap();
        let mut p = Self {
            host: Link::new(server, Peer::Host(Admission::new(game, 91))).unwrap(),
            guest: Link::new(client, Peer::Guest(if loader { guest.with_loader() } else { guest })).unwrap(),
            h: Lobby::new(), g: Lobby::new(), to_host: a, to_guest: b, time: 0,
        };
        p.guest.tick(&mut p.g, OFFSET, false).unwrap();
        p.pump(1);
        p.guest.tick(&mut p.g, OFFSET + 2, true).unwrap();
        p.pump(2);
        assert!(p.h.has_guest() && p.g.has_guest());
        assert_eq!(p.host.begin_load(&mut p.h, p.time), Err(Block::NotReady));
        assert_eq!(p.guest.begin_load(&mut p.g, OFFSET + 3), Err(Block::HostOnly));
        p
    }

    fn guest_time(&self) -> u32 { self.time.wrapping_add(OFFSET) }

    fn pump(&mut self, ms: u32) {
        self.time = self.time.wrapping_add(ms);
        self.host.tick(&mut self.h, self.time, false).unwrap();
        let now = self.guest_time();
        self.guest.tick(&mut self.g, now, false).unwrap();
    }

    fn start(&mut self) {
        self.h.set_ready(Seat::Host, self.h.revision(), true).unwrap();
        self.g.set_ready(Seat::Guest, self.g.revision(), true).unwrap();
        self.pump(1);
        self.pump(1);
        self.host.begin_load(&mut self.h, self.time).unwrap();
        assert_eq!(self.host.begin_load(&mut self.h, self.time), Err(Block::Loading));
        self.pump(1);
    }

    fn assert_recovered(&self) {
        assert_eq!(self.h.revision(), self.g.revision());
        for room in [&self.h, &self.g] {
            assert!(room.has_guest() && !room.loading());
            assert!(room.load_status().is_none());
            for seat in [Seat::Host, Seat::Guest] { assert!(!room.is_ready(seat)); }
        }
    }
}

fn loaded(t: LoadTicket) -> Result<LoadedMap, LoadFailure> {
    Ok(LoadedMap { map: t.rules.map, digest: t.digest })
}

#[test]
fn mp08b_one_request_per_device_lost_ack_and_slow_peer_across_clock_wrap() {
    let mut p = Pair::new(true);
    p.start();
    let host = p.h.take_load().unwrap();
    let guest = p.g.take_load().unwrap();
    assert_eq!(host, LoadTicket { seat: Seat::Host, ..guest });
    assert!(!p.g.finish_load(host, loaded(host), p.guest_time()));
    assert!(p.h.finish_load(host, loaded(host), p.time));
    assert!(!p.h.finish_load(host, Err(LoadFailure::Read), p.time));
    assert_eq!(p.g.set_ready(Seat::Guest, guest.revision, false), Err(Block::Loading));
    for _ in 0..15 {
        p.pump(REFRESH_MS);
        assert!(p.h.take_load().is_none() && p.g.take_load().is_none());
        assert!(!p.h.load_status().unwrap().confirmed);
        assert!(!p.g.load_status().unwrap().confirmed);
    }
    assert!(p.g.finish_load(guest, loaded(guest), p.guest_time()));
    p.pump(REFRESH_MS);
    p.to_host.borrow_mut().clear(); // first Loaded lost
    p.pump(REFRESH_MS);
    assert!(!p.h.load_status().unwrap().peer_loaded);
    p.pump(REFRESH_MS);
    assert!(p.g.load_status().unwrap().confirmed);
    assert!(!p.h.load_status().unwrap().confirmed);
    p.to_host.borrow_mut().clear(); // first Confirmed lost
    p.pump(REFRESH_MS);
    p.pump(REFRESH_MS);
    for room in [&p.h, &p.g] {
        let s = room.load_status().unwrap();
        assert!(s.local_loaded && s.peer_loaded && s.confirmed);
        assert!(room.loading()); // no gameplay launch or offline fallback
    }
}

#[test]
fn mp08b_lost_load_request_retry_and_unavailable_loader_cannot_start() {
    let mut p = Pair::new(false);
    p.start();
    assert!(!p.g.loading() && p.g.take_load().is_none());
    p.pump(REFRESH_MS);
    p.assert_recovered();

    // Lose every response to the first guest confirmation of readiness.
    let mut p = Pair::new(true);
    p.h.set_ready(Seat::Host, p.h.revision(), true).unwrap();
    p.g.set_ready(Seat::Guest, p.g.revision(), true).unwrap();
    p.pump(1);
    p.host.tick(&mut p.h, 5, false).unwrap();
    p.host.begin_load(&mut p.h, 5).unwrap();
    p.host.tick(&mut p.h, 5, false).unwrap();
    p.to_guest.borrow_mut().clear();
    assert!(p.g.take_load().is_none());
    p.time = 5;
    p.pump(REFRESH_MS);
    assert_eq!(p.g.take_load().unwrap().round, p.h.take_load().unwrap().round);
}

#[test]
fn mp08b_cancellation_failure_and_content_drift_recover_then_ignore_old_callbacks() {
    for fault in 0..5 {
        let mut p = Pair::new(true);
        p.start();
        let h = p.h.take_load().unwrap();
        let g = p.g.take_load().unwrap();
        let old = p.to_host.borrow().front().unwrap().clone();
        match fault {
            0 => p.h.cancel_load(h.revision),
            1 => p.g.cancel_load(g.revision),
            2 => assert!(p.g.finish_load(g, Err(LoadFailure::Read), p.guest_time())),
            3 => assert!(p.h.finish_load(h, Ok(LoadedMap { map: h.rules.map.other(), digest: h.digest }), p.time)),
            _ => assert!(p.g.finish_load(g, Ok(LoadedMap { map: g.rules.map, digest: 99 }), p.guest_time())),
        }
        p.pump(REFRESH_MS);
        p.to_host.borrow_mut().clear(); // lose first guest cancellation
        for _ in 0..3 { p.pump(REFRESH_MS); }
        p.assert_recovered();
        if fault >= 3 { assert_eq!(p.h.load_failure(), Some(LoadFailure::Content)); }
        p.start();
        let fresh = p.h.take_load().unwrap();
        assert_ne!(fresh.round, h.round);
        assert_ne!(fresh.revision, h.revision);
        assert!(!p.h.finish_load(h, loaded(h), p.time));
        assert!(!p.g.finish_load(g, loaded(g), p.guest_time()));
        p.to_host.borrow_mut().push_front(old);
        p.pump(1);
        assert_eq!(p.h.load_status().unwrap().ticket, fresh);
        assert!(!p.h.load_status().unwrap().peer_loaded);
    }
}

#[test]
fn mp08b_deadline_cannot_be_extended_by_healthy_heartbeats_and_leave_clears_ticket() {
    let mut p = Pair::new(true);
    p.start();
    for _ in 0..LOAD_TIMEOUT_MS / REFRESH_MS + 2 { p.pump(REFRESH_MS); }
    p.assert_recovered();
    assert_eq!(p.h.load_failure(), Some(LoadFailure::Timeout));
    p.start();
    let ticket = p.h.take_load().unwrap();
    let now = p.guest_time();
    p.guest.cancel(&mut p.g, now);
    p.host.tick(&mut p.h, p.time + 1, false).unwrap();
    assert!(!p.h.has_guest() && !p.h.loading());
    assert!(!p.h.finish_load(ticket, loaded(ticket), p.time + 1));
    assert_eq!(p.h.load_failure(), Some(LoadFailure::PeerLeft));
}

#[test]
fn mp08b_wrong_round_digest_direction_and_early_confirmation_do_not_poison_sequence() {
    let mut p = Pair::new(true);
    p.start();
    let t = p.h.take_load().unwrap();
    let original = p.to_host.borrow_mut().pop_front().unwrap();
    let mut packet = Packet::decode(&original).unwrap();
    let mut data = [0; MAX_PACKET];
    for (round, digest, stage) in [
        (t.round + 1, t.digest, LoadStage::Loaded),
        (t.round, t.digest + 1, LoadStage::Loaded),
        (t.round, t.digest, LoadStage::BothLoaded),
        (t.round, t.digest, LoadStage::Confirmed),
    ] {
        packet.message = Message::Progress { round, digest, stage };
        p.to_host.borrow_mut().push_back(packet.encode(&mut data).unwrap().to_vec());
    }
    p.pump(1);
    assert!(!p.h.load_status().unwrap().peer_loaded);
    packet.message = Message::Progress { round: t.round, digest: t.digest, stage: LoadStage::Loaded };
    p.to_host.borrow_mut().push_back(packet.encode(&mut data).unwrap().to_vec());
    p.pump(1);
    assert!(p.h.load_status().unwrap().peer_loaded);
    assert!(!p.h.load_status().unwrap().confirmed);
}

#[test]
fn mp08b_wire_sizes_truncation_reserved_values_and_zero_identifiers() {
    let mut data = [0; MAX_PACKET];
    let mut pkt = Packet {
        session: 1, attempt: 2, sequence: 3, revision: 4,
        message: Message::Load { round: 5, digest: 6, rules: Rules::DUEL },
    };
    let bytes = pkt.encode(&mut data).unwrap();
    assert_eq!(&bytes[24..], &[5,0,0,0,6,0,0,0,11,0,15,0,0]);
    for n in 0..bytes.len() { assert_eq!(Packet::decode(&bytes[..n]), Err(Error::Length)); }
    for stage in [LoadStage::Pending, LoadStage::Loaded, LoadStage::BothLoaded,
                  LoadStage::Confirmed, LoadStage::Abort(LoadFailure::Timeout)] {
        pkt.message = Message::Progress { round: 5, digest: 6, stage };
        let bytes = pkt.encode(&mut data).unwrap();
        assert_eq!(Packet::decode(bytes), Ok(pkt));
        for n in 0..bytes.len() { assert_eq!(Packet::decode(&bytes[..n]), Err(Error::Length)); }
    }
    data[32] = 255;
    assert_eq!(Packet::decode(&data[..33]), Err(Error::Fields));
    for (round, digest) in [(0, 1), (1, 0)] {
        pkt.message = Message::Load { round, digest, rules: Rules::DUEL };
        assert_eq!(pkt.encode(&mut data), Err(Error::Fields));
    }
}

#[test]
fn mp08d_results_reopen_the_same_room_and_require_two_fresh_votes() {
    use halo_net::play::{Body, Driver, Movement, Packet as PlayPacket, RoundResult, MAX_BYTES};
    // This fixture supplies the finished simulation state. Exercise the real
    // link, room revisions, admission, map loads and stale packet filters.
    struct End(LoadTicket, RoundResult);
    impl Driver for End {
        fn ticket(&self) -> LoadTicket { self.0 }
        fn confirmed_result(&self) -> Option<RoundResult> { Some(self.1) }
        fn receive(&mut self, _: u32, _: PlayPacket) { panic!("old result reached a new driver") }
        fn step(&mut self, _: u32, _: Movement) -> Result<Option<PlayPacket>, LoadFailure> { Ok(None) }
    }
    let mut p = Pair::new(true);
    p.start();
    let host = p.h.take_load().unwrap();
    let guest = p.g.take_load().unwrap();
    assert!(p.h.finish_load(host, loaded(host), p.time));
    assert!(p.g.finish_load(guest, loaded(guest), p.guest_time()));
    for _ in 0..4 { p.pump(REFRESH_MS); }
    let result = RoundResult::from_totals(host, 991, [13, 15], [15, 13]).unwrap();
    let now = p.guest_time();
    p.guest.tick_game(&mut p.g, now, &mut End(guest, result), Movement::default()).unwrap();
    p.host.tick_game(&mut p.h, p.time, &mut End(host, result), Movement::default()).unwrap();
    assert!(!p.h.loading() && p.g.loading());
    p.to_guest.borrow_mut().clear();
    for _ in 0..2 { p.pump(REFRESH_MS); }
    p.assert_recovered();
    for room in [&p.h, &p.g] {
        assert_eq!(room.last_result(), Some(result));
        assert_eq!(room.load_failure(), None);
        assert_eq!(room.rules(), host.rules);
    }
    p.h.set_ready(Seat::Host, p.h.revision(), true).unwrap();
    assert_eq!(p.host.begin_load(&mut p.h, p.time), Err(Block::NotReady));
    p.start();
    let a = p.h.take_load().unwrap();
    let b = p.g.take_load().unwrap();
    assert_ne!(a.round, host.round);
    assert_ne!(a.revision, host.revision);
    assert_eq!((a.session, a.attempt, a.rules), (host.session, host.attempt, host.rules));
    assert_eq!(b.round, a.round);
    assert!(p.h.last_result().is_none() && p.g.last_result().is_none());
    assert!(p.h.finish_load(a, loaded(a), p.time));
    assert!(p.g.finish_load(b, loaded(b), p.guest_time()));
    for _ in 0..4 { p.pump(REFRESH_MS); }
    let ack = PlayPacket { start: 99, tick: result.tick,
        body: Body::ResultAck { kills: result.kills, deaths: result.deaths } };
    let mut buf = [0; MAX_BYTES];
    p.to_host.borrow_mut().push_back(ack.encode(guest, &mut buf).unwrap().to_vec());
    p.host.tick_game(&mut p.h, p.time, &mut End(a, result), Movement::default()).unwrap();
    assert!(p.h.load_status().unwrap().confirmed);
    assert_eq!(p.h.last_result(), None);
}
