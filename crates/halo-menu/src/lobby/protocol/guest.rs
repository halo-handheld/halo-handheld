//! Guest half of a single join attempt. The caller keeps a separate local Lobby,
//! drives only its Guest controller when joined, and supplies a fresh attempt ID
//! on reconnect. No clock, allocation, queues or socket I/O inside the protocol.

use super::{newer, Endpoint, Error, Manifest, Message, Packet, Refusal, Rules,
            CONTACT_TIMEOUT_MS, REFRESH_MS};
use crate::lobby::{Lobby, Seat};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    Joining,
    Offered(Rules),
    Accepting(Rules),
    Joined,
    Rejected(Refusal),
    Cancelled,
    TimedOut,
}

pub struct Guest {
    host: Endpoint,
    local: Manifest,
    phase: Phase,
    attempt: u32,
    session: u32,
    revision: u32,
    sequence: u32,
    last_host_sequence: Option<u32>,
    last_rx: u32,
    last_tx: u32,
    sent_ready: bool,
}

impl Guest {
    pub fn new(host: Endpoint, local: Manifest, attempt: u32, now: u32) -> Result<Self, Error> {
        if attempt == 0 { return Err(Error::Fields); }
        Ok(Self {
            host, local, attempt, phase: Phase::Joining, session: 0, revision: 0,
            sequence: 0, last_host_sequence: None, last_rx: now,
            last_tx: now.wrapping_sub(REFRESH_MS), sent_ready: false,
        })
    }

    pub fn phase(&self) -> Phase { self.phase }
    pub fn host(&self) -> Endpoint { self.host }

    fn active(&self) -> bool {
        matches!(self.phase, Phase::Joining | Phase::Offered(_) | Phase::Accepting(_) | Phase::Joined)
    }

    fn send(&mut self, now: u32, message: Message) -> Packet {
        self.last_tx = now;
        self.sequence = self.sequence.wrapping_add(1);
        let hello = matches!(message, Message::Hello(_));
        Packet {
            session: if hello { 0 } else { self.session },
            revision: if hello { 0 } else { self.revision },
            attempt: self.attempt, sequence: self.sequence, message,
        }
    }

    pub fn accept(&mut self, now: u32) -> Result<Packet, Error> {
        let Phase::Offered(rules) = self.phase else { return Err(Error::NotAdmitted) };
        if now.wrapping_sub(self.last_rx) >= CONTACT_TIMEOUT_MS {
            self.phase = Phase::TimedOut;
            return Err(Error::Closed);
        }
        self.phase = Phase::Accepting(rules);
        Ok(self.send(now, Message::Accept))
    }

    /// Leaving is local and immediate even if the final packet is lost.
    pub fn cancel(&mut self, room: &mut Lobby, now: u32) -> Option<Packet> {
        if !self.active() { return None; }
        self.phase = Phase::Cancelled;
        room.set_guest_present(false);
        (self.session != 0).then(|| self.send(now, Message::Leave))
    }

    fn expire(&mut self, room: &mut Lobby, now: u32) {
        if self.active() && now.wrapping_sub(self.last_rx) >= CONTACT_TIMEOUT_MS {
            self.phase = Phase::TimedOut;
            room.set_guest_present(false);
        }
    }

    /// Run after local input, including on idle frames. While accepting, a retry
    /// Hello recovers either a lost Accept (Offer) or a lost admission (State).
    pub fn poll(&mut self, room: &mut Lobby, now: u32) -> Option<Packet> {
        self.expire(room, now);
        let due = now.wrapping_sub(self.last_tx) >= REFRESH_MS;
        match self.phase {
            Phase::Joining | Phase::Accepting(_) if due => {
                Some(self.send(now, Message::Hello(self.local)))
            }
            Phase::Joined => {
                let desired = room.is_ready(Seat::Guest);
                if !due && self.sent_ready == desired { return None; }
                self.sent_ready = desired;
                Some(self.send(now, Message::Ready(desired)))
            }
            _ => None,
        }
    }

    /// Return an immediate reply only when the host repeats an already
    /// accepted offer. Changed terms always require a fresh confirmation.
    pub fn receive(&mut self, room: &mut Lobby, source: Endpoint, now: u32, bytes: &[u8])
        -> Result<Option<Packet>, Error>
    {
        self.expire(room, now);
        if !self.active() { return Err(Error::Closed); }
        if source != self.host { return Err(Error::WrongPeer); }
        let pkt = Packet::decode(bytes)?;
        if pkt.attempt != self.attempt || (self.session != 0 && self.session != pkt.session) {
            return Err(Error::WrongSession);
        }
        if self.last_host_sequence.is_some_and(|last| !newer(pkt.sequence, last)) {
            return Err(Error::OldSequence);
        }
        let mut reply = None;
        match pkt.message {
            Message::Reject(reason) if self.phase == Phase::Joining => {
                self.phase = Phase::Rejected(reason);
            }
            Message::Offer(rules) if self.phase != Phase::Joined => {
                self.local.supports(rules).map_err(|_| Error::Rules)?;
                let repeated = self.session != 0 && self.revision == pkt.revision;
                if self.session != 0 && !repeated && !newer(pkt.revision, self.revision) {
                    return Err(Error::StaleRevision);
                }
                if repeated {
                    match self.phase {
                        Phase::Accepting(old) if rules == old => {
                            reply = Some(self.send(now, Message::Accept));
                        }
                        Phase::Offered(old) if rules == old => {}
                        _ => return Err(Error::Rules),
                    }
                } else {
                    self.phase = Phase::Offered(rules);
                    self.session = pkt.session;
                }
            }
            Message::State { rules, host_ready, guest_ready } => {
                if !matches!(self.phase, Phase::Accepting(_) | Phase::Joined) {
                    return Err(Error::NotAdmitted);
                }
                self.local.supports(rules).map_err(|_| Error::Rules)?;
                if newer(pkt.revision, self.revision) {
                    // Admission and every rule change invalidate old Ready input.
                    room.rules = rules;
                    room.revision = pkt.revision;
                    room.guest_present = true;
                    room.loading = false;
                    room.ready = [host_ready, guest_ready];
                    self.sent_ready = guest_ready;
                    self.phase = Phase::Joined;
                } else if self.phase == Phase::Joined && pkt.revision == self.revision {
                    if room.rules() != rules { return Err(Error::Rules); }
                    // A snapshot can predate the most recent pad press. Keep
                    // the guest's desired value and resend it until peers agree.
                    room.ready[Seat::Host as usize] = host_ready;
                } else {
                    return Err(Error::StaleRevision);
                }
            }
            _ => return Err(Error::WrongDirection),
        }
        self.revision = pkt.revision;
        self.last_host_sequence = Some(pkt.sequence);
        self.last_rx = now;
        Ok(reply)
    }
}
