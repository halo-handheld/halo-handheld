//! Deterministic two-console test transport. Only encoded datagrams cross
//! between independent controllers. Tests choose when (or if) to deliver each.
use halo_menu::lobby::{
    input::{Controller, Effect},
    protocol::{Admission, Maps, Capabilities, Error, Guest, Manifest, Message, Packet, Phase, Refusal,
               CONTACT_TIMEOUT_MS, MAX_PACKET, REFRESH_MS},
    Bots, Lobby, Rules, Seat,
};
use halo_sim::controls::btn::{CIRCLE, CROSS, DOWN};
use pack_format::InputTick;

const HOST: u16 = 1;
const GUEST: u16 = 2;
const CONTENT: Manifest = Manifest {
    simulation: 7,
    maps: Maps::new(11, 10, 12, 13, 14, 15, 16, 17, 18),
    capabilities: Capabilities::ALL,
    profile: pack_format::campaign::PlayerProfile::DEFAULT,
};

type Datagram = Vec<u8>;

fn wire(packet: Packet) -> Datagram {
    packet.encode(&mut [0; MAX_PACKET]).unwrap().to_vec()
}

fn pad(buttons: u32) -> InputTick {
    InputTick { buttons, lx: 128, ly: 128, _pad: [0; 2] }
}

struct Console {
    room: Lobby,
    pad: Controller,
}

impl Console {
    fn new(seat: Seat) -> Self {
        Self { room: Lobby::new(), pad: Controller::new(seat, pad(0)) }
    }

    fn tap(&mut self, button: u32) -> Effect {
        let action = self.pad.update(&mut self.room, pad(button));
        assert_eq!(self.pad.update(&mut self.room, pad(0)), Effect::None);
        action
    }
}

struct Link {
    now: u32,
    server: Admission<u16>,
    client: Guest<u16>,
    host: Console,
    guest: Console,
}

impl Link {
    fn new() -> Self {
        Self {
            now: 0,
            server: Admission::new(CONTENT, 41),
            client: Guest::new(HOST, CONTENT, 70, 0).unwrap(),
            host: Console::new(Seat::Host),
            guest: Console::new(Seat::Guest),
        }
    }

    fn reconnect(&mut self, attempt: u32) {
        self.guest = Console::new(Seat::Guest);
        self.client = Guest::new(HOST, CONTENT, attempt, self.now).unwrap();
    }

    fn outbound(&mut self) -> Datagram {
        wire(self.client.poll(&mut self.guest.room, self.now).unwrap())
    }

    fn to_host(&mut self, bytes: &[u8]) -> Result<Option<Datagram>, Error> {
        self.server.receive(&mut self.host.room, GUEST, self.now, bytes)
            .map(|p| p.map(wire))
    }

    fn to_guest(&mut self, bytes: &[u8]) -> Result<Option<Datagram>, Error> {
        self.client.receive(&mut self.guest.room, HOST, self.now, bytes)
            .map(|p| p.map(wire))
    }

    fn push(&mut self) -> Datagram {
        let (dst, packet) = self.server.poll(&mut self.host.room, self.now).unwrap().unwrap();
        assert_eq!(dst, GUEST);
        wire(packet)
    }

    fn offer(&mut self) {
        let hello = self.outbound();
        let reply = self.to_host(&hello).unwrap().unwrap();
        assert_eq!(self.to_guest(&reply), Ok(None));
        assert!(matches!(self.client.phase(), Phase::Offered(_)));
    }

    fn accept(&mut self) -> Datagram {
        let accept = wire(self.client.accept(self.now).unwrap());
        self.to_host(&accept).unwrap().unwrap()
    }

    fn join(&mut self) {
        self.offer();
        let state = self.accept();
        assert_eq!(self.to_guest(&state), Ok(None));
        self.agree();
    }

    fn agree(&self) {
        assert_eq!(self.client.phase(), Phase::Joined);
        assert!(self.host.room.has_guest() && self.guest.room.has_guest());
        assert_eq!(self.host.room.rules(), self.guest.room.rules());
        assert_eq!(self.host.room.revision(), self.guest.room.revision());
        for seat in [Seat::Host, Seat::Guest] {
            assert_eq!(self.host.room.is_ready(seat), self.guest.room.is_ready(seat));
        }
    }
}

#[test]
fn mp05_dropped_offer_and_state_recover_without_another_seat() {
    let mut link = Link::new();
    let hello = link.outbound();
    let lost_offer = link.to_host(&hello).unwrap().unwrap();
    assert!(!link.host.room.has_guest());
    link.now += REFRESH_MS;
    link.offer();
    assert_eq!(link.to_guest(&lost_offer), Err(Error::OldSequence));
    let lost_state = link.accept();
    assert!(!link.guest.room.has_guest());
    let revision = link.host.room.revision();
    link.now += REFRESH_MS;
    let retry = link.outbound();
    let state = link.to_host(&retry).unwrap().unwrap();
    link.to_guest(&state).unwrap();
    assert_eq!(link.to_guest(&lost_state), Err(Error::OldSequence));
    assert_eq!(link.host.room.revision(), revision);
    link.agree();
}

#[test]
fn mp05_retry_lost_accept_and_cancel_on_changed_terms() {
    let mut link = Link::new();
    link.offer();
    let lost = wire(link.client.accept(0).unwrap());
    link.now += REFRESH_MS;
    let retry = link.outbound();
    let offer = link.to_host(&retry).unwrap().unwrap();
    let repeated = link.to_guest(&offer).unwrap().unwrap();
    assert!(matches!(Packet::decode(&repeated).unwrap().message, Message::Accept));
    let state = link.to_host(&repeated).unwrap().unwrap();
    assert_eq!(link.to_host(&lost), Err(Error::OldSequence));
    link.to_guest(&state).unwrap();
    link.agree();

    let mut link = Link::new();
    link.offer();
    let old = wire(link.client.accept(0).unwrap());
    link.host.tap(DOWN);
    assert_eq!(link.host.tap(CROSS), Effect::RulesChanged);
    assert_eq!(link.to_host(&old), Err(Error::StaleRevision));
    link.now += REFRESH_MS;
    link.offer();
    assert_ne!(link.client.phase(), Phase::Offered(Rules::DUEL));
    let leave = wire(link.client.cancel(&mut link.guest.room, link.now).unwrap());
    assert_eq!(link.to_host(&leave), Ok(None));
    assert_eq!(link.client.phase(), Phase::Cancelled);
    assert!(!link.host.room.has_guest());
    link.reconnect(71);
    link.join();
    assert_ne!(link.guest.room.rules().bots, Bots::Off);
}

#[test]
fn mp05_reordered_ready_unready_and_delayed_host_echo() {
    let mut link = Link::new();
    link.join();
    assert_eq!(link.host.tap(CROSS), Effect::Ready(true));
    assert_eq!(link.guest.tap(CROSS), Effect::Ready(true));
    let ready = link.outbound();
    assert_eq!(link.guest.tap(CROSS), Effect::Ready(false));
    let undo = link.outbound();
    let state = link.to_host(&undo).unwrap().unwrap();
    assert_eq!(link.to_host(&ready), Err(Error::OldSequence));
    assert_eq!(link.to_host(&undo), Err(Error::OldSequence));
    link.to_guest(&state).unwrap();
    assert!(!link.host.room.is_ready(Seat::Guest));
    link.agree();

    link.guest.tap(CROSS);
    let ready = link.outbound();
    let early_echo = link.to_host(&ready).unwrap().unwrap();
    link.guest.tap(CROSS);
    let _dropped_undo = link.outbound();
    link.to_guest(&early_echo).unwrap();
    assert!(!link.guest.room.is_ready(Seat::Guest));
    link.now += REFRESH_MS;
    let retry = link.outbound();
    let latest = link.to_host(&retry).unwrap().unwrap();
    link.to_guest(&latest).unwrap();
    assert_eq!(link.to_guest(&early_echo), Err(Error::OldSequence));
    link.agree();
}

#[test]
fn mp05_missed_rule_change_clears_both_confirmations_and_recovers_on_idle_poll() {
    let mut link = Link::new();
    link.join();
    link.host.tap(CROSS);
    link.guest.tap(CROSS);
    let ready = link.outbound();
    let old_state = link.to_host(&ready).unwrap().unwrap();
    link.to_guest(&old_state).unwrap();
    link.agree();
    assert!(link.host.room.can_start(Seat::Host).is_ok());
    link.host.tap(DOWN);
    link.host.tap(CROSS);
    link.now += REFRESH_MS;
    let _lost = link.push();
    let stale = link.outbound();
    assert_eq!(link.to_host(&stale), Err(Error::StaleRevision));
    link.now += REFRESH_MS;
    let refresh = link.push();
    link.to_guest(&refresh).unwrap();
    assert_eq!(link.to_guest(&old_state), Err(Error::OldSequence));
    link.agree();
    assert!(!link.guest.room.is_ready(Seat::Guest));
    assert!(!link.guest.room.is_ready(Seat::Host));
    assert_eq!(link.guest.room.rules().bot_counts(), [1, 1]);
}

#[test]
fn mp05_lost_leave_expires_seat_and_old_traffic_cannot_affect_rejoin() {
    let mut link = Link::new();
    link.join();
    link.host.tap(CROSS);
    link.guest.tap(CROSS);
    let old_ready = link.outbound();
    let old_state = link.to_host(&old_ready).unwrap().unwrap();
    link.to_guest(&old_state).unwrap();
    link.guest.tap(CIRCLE);
    link.guest.tap(DOWN);
    assert_eq!(link.guest.tap(CROSS), Effect::Leave);
    let old_leave = wire(link.client.cancel(&mut link.guest.room, link.now).unwrap());
    assert_eq!(link.to_guest(&old_state), Err(Error::Closed));
    link.now += CONTACT_TIMEOUT_MS;
    assert!(link.server.poll(&mut link.host.room, link.now).unwrap().is_none());
    assert!(!link.host.room.has_guest());
    assert!(!link.host.room.is_ready(Seat::Host));
    link.reconnect(72);
    link.join();
    assert_eq!(link.to_host(&old_leave), Err(Error::WrongSession));
    assert_eq!(link.to_host(&old_ready), Err(Error::WrongSession));
    assert_eq!(link.to_guest(&old_state), Err(Error::WrongSession));
    link.agree();
}

#[test]
fn mp05_bad_sources_and_duplicate_snapshots_cannot_keep_a_dead_host_alive() {
    let mut link = Link::new();
    link.join();
    link.now += REFRESH_MS;
    let update = link.push();
    assert_eq!(link.client.receive(&mut link.guest.room, GUEST, link.now, &update),
               Err(Error::WrongPeer));
    link.to_guest(&update).unwrap();
    link.now += CONTACT_TIMEOUT_MS - 1;
    assert_eq!(link.to_guest(&update), Err(Error::OldSequence));
    link.now += 1;
    assert!(link.client.poll(&mut link.guest.room, link.now).is_none());
    assert_eq!(link.client.phase(), Phase::TimedOut);
    assert!(!link.guest.room.has_guest());
    assert_eq!(link.to_guest(&update), Err(Error::Closed));
}

#[test]
fn mp05_rejection_and_cancel_before_offer_are_terminal() {
    let mut link = Link::new();
    let bad = Manifest { maps: Maps::new(0, 10, 12, 13, 14, 15, 16, 17, 18), ..CONTENT };
    link.client = Guest::new(HOST, bad, 80, 0).unwrap();
    let hello = link.outbound();
    let reject = link.to_host(&hello).unwrap().unwrap();
    link.to_guest(&reject).unwrap();
    assert_eq!(link.client.phase(), Phase::Rejected(Refusal::Map));
    assert!(link.client.poll(&mut link.guest.room, REFRESH_MS).is_none());
    link.reconnect(81);
    let hello = link.outbound();
    let late = link.to_host(&hello).unwrap().unwrap();
    assert!(link.client.cancel(&mut link.guest.room, 0).is_none());
    assert_eq!(link.to_guest(&late), Err(Error::Closed));
    link.now = CONTACT_TIMEOUT_MS;
    link.reconnect(82);
    link.join();
}

#[test]
fn mp05_late_join_retry_cannot_reopen_a_departed_players_reservation() {
    let mut link = Link::new();
    let delayed = link.outbound();
    let offer = link.to_host(&delayed).unwrap().unwrap();
    link.to_guest(&offer).unwrap();
    let state = link.accept();
    link.to_guest(&state).unwrap();
    let leave = wire(link.client.cancel(&mut link.guest.room, link.now).unwrap());
    assert_eq!(link.to_host(&leave), Ok(None));
    assert_eq!(link.to_host(&delayed), Err(Error::WrongSession));
    link.reconnect(83);
    link.join();
}
