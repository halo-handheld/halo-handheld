//! Host admission for one guest. No socket operations or UI side effects.
//! Endpoint and nonce checks isolate local sessions. They are not authentication.

use super::{newer, Bots, Error, Manifest, Message, MpMode, Packet, Refusal, Rules};
use crate::lobby::{Lobby, Seat};
use pack_format::campaign::{BATTLE_CREEK_MISSION_ID, BLOOD_GULCH_MISSION_ID};

pub const RESERVATION_MS: u32 = 5_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Endpoint {
    pub mac: [u8; 6],
    pub port: u16,
}

impl Manifest {
    fn map(self, id: u8) -> u32 {
        match id {
            BATTLE_CREEK_MISSION_ID => self.battle_creek,
            BLOOD_GULCH_MISSION_ID => self.blood_gulch,
            _ => 0,
        }
    }

    pub fn check(self, remote: Self, rules: Rules) -> Result<(), Refusal> {
        if self.simulation == 0 || self.simulation != remote.simulation {
            return Err(Refusal::Simulation);
        }
        let digest = self.map(rules.map_id);
        if digest == 0 || digest != remote.map(rules.map_id) {
            return Err(Refusal::Map);
        }
        if !rules.valid()
            || (rules.mode == MpMode::TeamSlayer && !(self.team_slayer && remote.team_slayer))
            || (rules.bots != Bots::Off && !(self.bots && remote.bots))
        {
            return Err(Refusal::UnsupportedRules);
        }
        Ok(())
    }
}

#[derive(Clone, Copy)]
struct Reservation {
    since: u32,
    offered_revision: u32,
}

#[derive(Clone, Copy)]
struct Peer {
    source: Endpoint,
    manifest: Manifest,
    attempt: u32,
    session: u32,
    last_sequence: u32,
    // None after the guest accepts the advertised rules.
    reservation: Option<Reservation>,
}

/// Keep one instance paired with the same lobby until the host closes it.
/// The caller supplies a fresh seed on each host creation and monotonic ms.
pub struct Admission {
    local: Manifest,
    peer: Option<Peer>,
    next_session: u32,
    sequence: u32,
}

impl Admission {
    pub fn new(local: Manifest, seed: u32) -> Self {
        Self { local, peer: None, next_session: seed.max(1), sequence: 0 }
    }

    pub fn expire(&mut self, now_ms: u32) {
        if let Some(offer) = self.peer.and_then(|p| p.reservation) {
            if now_ms.wrapping_sub(offer.since) >= RESERVATION_MS {
                self.peer = None;
            }
        }
    }

    /// Apply the same compatibility checks when the host proposes a rule edit.
    pub fn check_rules(&self, rules: Rules) -> Result<(), Refusal> {
        self.local.check(self.peer.map_or(self.local, |p| p.manifest), rules)
    }

    pub fn disconnect(&mut self, room: &mut Lobby) {
        self.peer = None;
        room.set_guest_present(false);
    }

    fn reply(&mut self, session: u32, attempt: u32, revision: u32, message: Message) -> Packet {
        self.sequence = self.sequence.wrapping_add(1);
        Packet { session, attempt, revision, sequence: self.sequence, message }
    }

    /// A fresh, complete reply can also recover a dropped admission reply.
    pub fn snapshot(&mut self, room: &Lobby) -> Result<Packet, Error> {
        self.check_rules(room.rules()).map_err(|_| Error::Rules)?;
        let p = self.peer.as_mut().ok_or(Error::NotAdmitted)?;
        let message = if let Some(offer) = &mut p.reservation {
            offer.offered_revision = room.revision();
            Message::Offer(room.rules())
        } else {
            Message::State {
                rules: room.rules(),
                host_ready: room.is_ready(Seat::Host),
                guest_ready: room.is_ready(Seat::Guest),
            }
        };
        let (session, attempt) = (p.session, p.attempt);
        Ok(self.reply(session, attempt, room.revision(), message))
    }

    fn hello(&mut self, room: &Lobby, source: Endpoint, pkt: Packet, manifest: Manifest,
             now_ms: u32) -> Result<Packet, Error> {
        let refusal = if room.loading {
            Refusal::Closed
        } else if let Some(p) = self.peer {
            if p.source == source && p.attempt == pkt.attempt {
                if p.manifest != manifest { return Err(Error::Fields); }
                // Retries never extend a reservation or clear either ready flag.
                return self.snapshot(room);
            }
            Refusal::Full
        } else if let Err(reason) = self.local.check(manifest, room.rules()) {
            reason
        } else {
            let session = self.next_session;
            self.next_session = session.wrapping_add(1).max(1);
            self.peer = Some(Peer {
                source, manifest, session, attempt: pkt.attempt,
                last_sequence: pkt.sequence,
                reservation: Some(Reservation { since: now_ms, offered_revision: room.revision() }),
            });
            return self.snapshot(room);
        };
        Ok(self.reply(0, pkt.attempt, 0, Message::Reject(refusal)))
    }

    /// Decode before touching the room. Reply only to the supplied source.
    /// A valid Leave returns None. Invalid traffic must be dropped silently.
    pub fn receive(&mut self, room: &mut Lobby, source: Endpoint, now_ms: u32,
                   bytes: &[u8]) -> Result<Option<Packet>, Error> {
        let pkt = Packet::decode(bytes)?;
        self.expire(now_ms);
        match pkt.message {
            Message::Hello(m) => return self.hello(room, source, pkt, m, now_ms).map(Some),
            Message::Accept | Message::Ready(_) | Message::Leave => {}
            _ => return Err(Error::WrongDirection),
        }
        let p = self.peer.ok_or(Error::NotAdmitted)?;
        if source != p.source { return Err(Error::WrongPeer); }
        if pkt.session != p.session || pkt.attempt != p.attempt { return Err(Error::WrongSession); }
        if !newer(pkt.sequence, p.last_sequence) { return Err(Error::OldSequence); }
        if pkt.message == Message::Leave {
            // A rules edit in flight must not prevent a peer from leaving.
            self.disconnect(room);
            return Ok(None);
        }
        if pkt.revision != room.revision() { return Err(Error::StaleRevision); }
        self.check_rules(room.rules()).map_err(|_| Error::Rules)?;
        if room.loading { return Err(Error::Closed); }
        match pkt.message {
            Message::Accept => {
                let offer = p.reservation.ok_or(Error::NotAdmitted)?;
                if offer.offered_revision != pkt.revision { return Err(Error::StaleRevision); }
                room.set_guest_present(true);
            }
            Message::Ready(value) if p.reservation.is_none() => {
                room.set_ready(Seat::Guest, pkt.revision, value).map_err(|_| Error::NotAdmitted)?;
            }
            _ => return Err(Error::NotAdmitted),
        }
        self.peer = Some(Peer { last_sequence: pkt.sequence, reservation: None, ..p });
        self.snapshot(room).map(Some)
    }
}
