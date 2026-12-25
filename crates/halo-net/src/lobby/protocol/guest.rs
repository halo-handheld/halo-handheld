//! Guest half of a single join attempt. The caller keeps a separate local Lobby,
//! drives only its Guest controller when joined, and supplies a fresh attempt ID
//! on reconnect. No clock, allocation, queues or socket I/O inside the protocol.

use super::{newer, Error, Manifest, Message, Packet, Refusal, Rules,
            CONTACT_TIMEOUT_MS, REFRESH_MS};
use crate::lobby::{Capabilities, GameVersion, LoadFailure, LoadStage, LoadTicket, Lobby, Seat};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    Joining,
    Offered(Rules),
    Accepting(Rules),
    Joined,
    Rejected(Refusal),
    VersionMismatch { required: GameVersion, revision: u32 },
    Cancelled,
    TimedOut,
}

pub struct Guest<A> {
    host: A,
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
    loader: bool,
    // Salted digest only; the plaintext password is never kept by the protocol.
    token: Option<u64>,
}

impl<A: Copy + Eq> Guest<A> {
    pub fn new(host: A, local: Manifest, attempt: u32, now: u32) -> Result<Self, Error> {
        if attempt == 0 { return Err(Error::Fields); }
        Ok(Self {
            host, local, attempt, phase: Phase::Joining, session: 0, revision: 0,
            sequence: 0, last_host_sequence: None, last_rx: now,
            last_tx: now.wrapping_sub(REFRESH_MS), sent_ready: false, loader: false, token: None,
        })
    }

    /// Opt in only when the application can service load tickets. The setup
    /// menu deliberately keeps its guest in lobby-only mode.
    pub fn with_loader(mut self) -> Self {
        self.loader = true;
        self
    }

    /// Join a private lobby. The Hello carries `password_token(password, attempt)`.
    pub fn with_password(mut self, password: &[u8]) -> Self {
        if !password.is_empty() {
            self.token = Some(super::password_token(password, self.attempt));
        }
        self
    }

    pub(crate) fn game_target(&self, ticket: LoadTicket) -> Option<A> {
        (self.phase == Phase::Joined && ticket.seat == Seat::Guest && ticket.attempt == self.attempt
            && ticket.session == self.session && ticket.revision == self.revision).then_some(self.host)
    }

    pub fn phase(&self) -> Phase { self.phase }
    pub fn host(&self) -> A { self.host }

    fn active(&self) -> bool {
        matches!(self.phase, Phase::Joining | Phase::Offered(_) | Phase::Accepting(_) | Phase::Joined)
    }

    fn send(&mut self, now: u32, message: Message) -> Packet {
        self.last_tx = now;
        self.sequence = self.sequence.wrapping_add(1);
        let hello = matches!(message, Message::Hello(_) | Message::HelloLocked { .. });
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
        if self.active() && now.wrapping_sub(self.last_rx) >= room.contact_timeout() {
            self.phase = Phase::TimedOut;
            room.set_guest_present(false);
        }
        room.expire_load(now);
    }

    /// Run after local input, including on idle frames. While accepting, a retry
    /// Hello recovers either a lost Accept (Offer) or a lost admission (State).
    pub fn poll(&mut self, room: &mut Lobby, now: u32) -> Option<Packet> {
        self.expire(room, now);
        let due = now.wrapping_sub(self.last_tx) >= REFRESH_MS;
        match self.phase {
            Phase::Joining | Phase::Accepting(_) if due => {
                let hello = match self.token {
                    Some(token) => Message::HelloLocked { manifest: self.local, token },
                    None => Message::Hello(self.local),
                };
                Some(self.send(now, hello))
            }
            Phase::Joined => {
                if let Some(progress) = room.load_message() {
                    return due.then(|| self.send(now, progress));
                }
                if let Some(team) = room.take_team_request() {
                    return Some(self.send(now, Message::SwitchTeam(team)));
                }
                if let Some(option) = room.take_vote_request() {
                    return Some(self.send(now, Message::CastVote(option)));
                }
                if let Some(seat) = room.take_kick_request() {
                    return Some(self.send(now, Message::VoteKick(seat)));
                }
                if room.take_warmup_request() {
                    return Some(self.send(now, Message::JoinWarmup));
                }
                if let Some(chat) = room.take_chat_request() {
                    return Some(self.send(now, Message::SendChat(chat)));
                }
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
    pub fn receive(&mut self, room: &mut Lobby, source: A, now: u32, bytes: &[u8])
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
            Message::RejectVersion { required, revision } if self.phase == Phase::Joining => {
                self.phase = Phase::VersionMismatch { required, revision };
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
            Message::Load { round, digest, rules } if self.phase == Phase::Joined => {
                if pkt.revision != self.revision { return Err(Error::StaleRevision); }
                let caps = if room.arena_roster().is_some() { Capabilities::ARENA } else { Capabilities::DUEL };
                if rules != room.rules() || !caps.supports(rules) {
                    return Err(Error::Rules);
                }
                let ticket = LoadTicket {
                    session: self.session, attempt: self.attempt, revision: self.revision,
                    round, digest, rules, seat: Seat::Guest,
                };
                if let Some(active) = room.load_status() {
                    if active.ticket != ticket { return Err(Error::StaleRound); }
                } else if !self.loader {
                    // Keep setup-only clients responsive even to unsolicited loads.
                    reply = Some(self.send(now, Message::Progress {
                        round, digest, stage: LoadStage::Abort(LoadFailure::Cancelled),
                    }));
                } else {
                    room.install_load(ticket, now);
                    if digest != self.local.maps[rules.map] {
                        room.abort_load(LoadFailure::Content);
                    } else if room.arena_roster().is_none()
                        && (!self.sent_ready || !room.is_ready(Seat::Guest))
                    {
                        // A withdrawn Ready can cross a launch request in flight (ad hoc 1v1).
                        // Repeat the cancellation even if the guest presses Ready again.
                        room.abort_load(LoadFailure::Cancelled);
                    } else {
                        // Load also confirms readiness after a lost State or arena auto-start.
                        room.ready = [true; 2];
                        self.sent_ready = true;
                    }
                    self.last_tx = now.wrapping_sub(REFRESH_MS);
                }
            }
            Message::Progress { round, digest, stage } if self.phase == Phase::Joined => {
                if pkt.revision != self.revision { return Err(Error::StaleRevision); }
                room.progress(round, digest, stage)?;
            }
            Message::State { rules, host_ready, guest_ready, host_profile, guest_profile } => {
                if !matches!(self.phase, Phase::Accepting(_) | Phase::Joined) {
                    return Err(Error::NotAdmitted);
                }
                self.local.supports(rules).map_err(|_| Error::Rules)?;
                if newer(pkt.revision, self.revision) {
                    // Admission and every rule change invalidate old Ready input.
                    if room.rules != rules { room.result = None; }
                    room.rules = rules;
                    room.revision = pkt.revision;
                    room.guest_present = true;
                    room.set_profile(Seat::Host, host_profile);
                    room.set_profile(Seat::Guest, guest_profile);
                    room.set_arena_roster(None);
                    if room.barrier.take().is_some() && room.result.is_none() {
                        room.failure = Some(room.failure.unwrap_or(LoadFailure::Cancelled));
                    } else {
                        room.failure = None;
                    }
                    room.loading = false;
                    room.ready = [host_ready, guest_ready];
                    self.sent_ready = guest_ready;
                    self.phase = Phase::Joined;
                } else if self.phase == Phase::Joined && pkt.revision == self.revision {
                    if room.loading { return Err(Error::Closed); }
                    if room.rules() != rules { return Err(Error::Rules); }
                    room.set_profile(Seat::Host, host_profile);
                    room.set_profile(Seat::Guest, guest_profile);
                    room.set_arena_roster(None);
                    // A snapshot can predate the most recent pad press. Keep
                    // the guest's desired value and resend it until peers agree.
                    room.ready[Seat::Host as usize] = host_ready;
                } else {
                    return Err(Error::StaleRevision);
                }
            }
            Message::Roster { rules, host_ready, guest_ready, roster } => {
                if !matches!(self.phase, Phase::Accepting(_) | Phase::Joined) {
                    return Err(Error::NotAdmitted);
                }
                if !roster.valid() { return Err(Error::Fields); }
                self.local.supports(rules).map_err(|_| Error::Rules)?;
                let local_idx = roster.local_seat as usize;
                let guest_profile = roster.slots[local_idx];
                let host_profile = (0..roster.count as usize)
                    .find(|&i| i != local_idx)
                    .map_or(pack_format::campaign::PlayerProfile::from_bytes(b"OPEN SLOT", 0), |i| roster.slots[i]);
                if newer(pkt.revision, self.revision) {
                    if room.rules != rules { room.result = None; }
                    room.rules = rules;
                    room.revision = pkt.revision;
                    room.guest_present = true;
                    room.set_profile(Seat::Host, host_profile);
                    room.set_profile(Seat::Guest, guest_profile);
                    room.set_arena_roster(Some(roster));
                    if room.barrier.take().is_some() && room.result.is_none() && roster.last_winner == u8::MAX {
                        room.failure = Some(room.failure.unwrap_or(LoadFailure::Cancelled));
                    } else {
                        room.failure = None;
                    }
                    room.loading = false;
                    room.ready = [host_ready, guest_ready];
                    self.sent_ready = guest_ready;
                    self.phase = Phase::Joined;
                } else if self.phase == Phase::Joined && pkt.revision == self.revision {
                    let confirmed_in_game = room.load_status().is_some_and(|s| s.confirmed);
                    if room.loading && !confirmed_in_game { return Err(Error::Closed); }
                    if room.rules() != rules { return Err(Error::Rules); }
                    room.set_profile(Seat::Host, host_profile);
                    room.set_profile(Seat::Guest, guest_profile);
                    room.set_arena_roster(Some(roster));
                    if !confirmed_in_game {
                        room.ready[Seat::Host as usize] = host_ready;
                    }
                } else {
                    return Err(Error::StaleRevision);
                }
            }
            Message::Carnage(stats) if self.phase == Phase::Joined => {
                if !stats.valid() { return Err(Error::Fields); }
                room.set_carnage(stats);
                self.last_host_sequence = Some(pkt.sequence);
                self.last_rx = now;
                return Ok(None);
            }
            Message::VoteState(vs) if self.phase == Phase::Joined => {
                if !vs.valid() { return Err(Error::Fields); }
                room.set_map_vote((vs.seconds_left > 0).then_some(vs));
                self.last_host_sequence = Some(pkt.sequence);
                self.last_rx = now;
                return Ok(None);
            }
            Message::Chat(msg) if self.phase == Phase::Joined => {
                if !msg.valid() { return Err(Error::Fields); }
                room.push_chat(msg);
                self.last_host_sequence = Some(pkt.sequence);
                self.last_rx = now;
                return Ok(None);
            }
            _ => return Err(Error::WrongDirection),
        }
        self.revision = pkt.revision;
        self.last_host_sequence = Some(pkt.sequence);
        self.last_rx = now;
        Ok(reply)
    }
}
