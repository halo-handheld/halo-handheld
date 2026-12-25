//! Host admission for one guest. No socket operations or UI side effects.
//! Endpoint and nonce checks isolate local sessions. They are not authentication.

use super::{newer, Error, Manifest, Message, Packet, Refusal, Rules,
            REFRESH_MS};
use super::{password_token, token_eq, valid_password, PASSWORD_MAX};
use crate::lobby::{Block, Capabilities, GameVersion, Lobby, LobbyChat, LoadTicket, Seat};

pub const RESERVATION_MS: u32 = 5_000;

#[derive(Clone, Copy)]
struct Reservation {
    since: u32,
    offered_revision: u32,
}

#[derive(Clone, Copy)]
struct Peer<A> {
    source: A,
    manifest: Manifest,
    attempt: u32,
    session: u32,
    last_sequence: u32,
    last_rx: u32,
    last_refresh: u32,
    // None after the guest accepts the advertised rules.
    reservation: Option<Reservation>,
}

/// Keep one instance paired with the same lobby until the host closes it.
/// The caller supplies a fresh seed on each host creation and monotonic ms.
pub struct Admission<A> {
    local: Manifest,
    required_version: Option<GameVersion>,
    peer: Option<Peer<A>>,
    // A Hello carries no session ID. Remember recent exits so an old retry
    // cannot reserve the empty seat before the next real attempt.
    retired: [Option<(A, u32)>; 4],
    next_session: u32,
    next_round: u32,
    next_chat_seq: u32,
    sequence: u32,
    // Opt-in private lobby. Absent on every default/official server.
    password: Option<([u8; PASSWORD_MAX], u8)>,
}

impl<A: Copy + Eq> Admission<A> {
    pub fn new(local: Manifest, seed: u32) -> Self {
        Self {
            local, required_version: None, peer: None, retired: [None; 4],
            next_session: seed.max(1), next_round: 1, next_chat_seq: 0, sequence: 0,
            password: None,
        }
    }

    /// Require this password in every `Hello` (`Refusal::Password` otherwise). Passwords that
    /// fail `valid_password` (including empty) leave the lobby public.
    pub fn with_password(mut self, password: &[u8]) -> Self {
        if valid_password(password) {
            let mut buf = [0u8; PASSWORD_MAX];
            buf[..password.len()].copy_from_slice(password);
            self.password = Some((buf, password.len() as u8));
        }
        self
    }

    pub fn locked(&self) -> bool {
        self.password.is_some()
    }

    fn authorized(&self, attempt: u32, token: Option<u64>) -> bool {
        let Some((buf, len)) = self.password else { return true };
        let expected = password_token(&buf[..len as usize], attempt);
        // Evaluate the compare even when no token was sent so timing is uniform.
        let (given, present) = (token.unwrap_or(0), token.is_some());
        token_eq(given, expected) & present
    }

    /// Enable versioned rejection (`Message::RejectVersion`) advertising the minimum
    /// compatible `GameVersion` whenever a peer fails protocol compatibility.
    pub fn with_required_version(mut self, version: GameVersion) -> Self {
        self.required_version = Some(version);
        self
    }

    /// Build a live mid-match `Message::Roster` update for a confirmed client (e.g. JIP name sync).
    pub fn live_roster_packet(&mut self, room: &Lobby) -> Result<Packet, Error> {
        let p = self.peer.as_ref().ok_or(Error::NotAdmitted)?;
        let roster = room.arena_roster().ok_or(Error::Fields)?;
        let (session, attempt) = (p.session, p.attempt);
        Ok(self.reply(
            session,
            attempt,
            room.revision(),
            Message::Roster {
                rules: room.rules(),
                host_ready: room.is_ready(Seat::Host),
                guest_ready: room.is_ready(Seat::Guest),
                roster,
            },
        ))
    }

    pub fn carnage_packet(&mut self, room: &Lobby, stats: crate::lobby::CarnageStats) -> Result<Packet, Error> {
        let p = self.peer.as_ref().ok_or(Error::NotAdmitted)?;
        if !stats.valid() { return Err(Error::Fields); }
        let (session, attempt) = (p.session, p.attempt);
        Ok(self.reply(session, attempt, room.revision(), Message::Carnage(stats)))
    }

    pub fn vote_state_packet(&mut self, room: &Lobby, vote: crate::lobby::MapVoteState) -> Result<Packet, Error> {
        let p = self.peer.as_ref().ok_or(Error::NotAdmitted)?;
        if !vote.valid() { return Err(Error::Fields); }
        let (session, attempt) = (p.session, p.attempt);
        Ok(self.reply(session, attempt, room.revision(), Message::VoteState(vote)))
    }

    pub fn chat_packet(&mut self, room: &Lobby, msg: LobbyChat) -> Result<Packet, Error> {
        let p = self.peer.as_ref().ok_or(Error::NotAdmitted)?;
        if !msg.valid() { return Err(Error::Fields); }
        let (session, attempt) = (p.session, p.attempt);
        Ok(self.reply(session, attempt, room.revision(), Message::Chat(msg)))
    }

    pub(crate) fn game_target(&self, ticket: LoadTicket) -> Option<A> {
        let p = self.peer?;
        (p.reservation.is_none() && ticket.seat == Seat::Host && ticket.attempt == p.attempt
            && ticket.session == p.session).then_some(p.source)
    }

    pub fn expire(&mut self, now_ms: u32) {
        if let Some(offer) = self.peer.and_then(|p| p.reservation) {
            if now_ms.wrapping_sub(offer.since) >= RESERVATION_MS {
                self.peer = None;
            }
        }
    }

    fn expire_contact(&mut self, room: &mut Lobby, now: u32) {
        self.expire(now);
        if let Some(peer) = self.peer {
            if peer.reservation.is_none() && now.wrapping_sub(peer.last_rx) >= room.contact_timeout() {
                self.disconnect(room);
            }
        }
        room.expire_load(now);
    }

    pub fn begin_load(&mut self, room: &mut Lobby, now: u32) -> Result<(), Block> {
        self.expire_contact(room, now);
        room.can_start(Seat::Host)?;
        let rules = room.rules();
        let caps = if room.arena_roster().is_some() { Capabilities::ARENA } else { Capabilities::DUEL };
        if !caps.supports(rules) { return Err(Block::InvalidRules); }
        self.check_rules(rules).map_err(|_| Block::MapUnavailable)?;
        let peer = self.peer.as_mut().filter(|p| p.reservation.is_none()).ok_or(Block::MissingGuest)?;
        room.install_load(LoadTicket {
            session: peer.session, attempt: peer.attempt, revision: room.revision(),
            round: self.next_round, rules, digest: self.local.maps[rules.map], seat: Seat::Host,
        }, now);
        self.next_round = self.next_round.wrapping_add(1).max(1);
        peer.last_refresh = now.wrapping_sub(REFRESH_MS);
        Ok(())
    }

    /// Run during pre-match idle frames even if no datagrams arrive. A full
    /// refresh repairs a missed rules change when the guest still sends the
    /// previous revision. Switch to a load-specific timeout after launch.
    pub fn poll(&mut self, room: &mut Lobby, now: u32)
        -> Result<Option<(A, Packet)>, Error>
    {
        self.expire_contact(room, now);
        // In 1v1 Ad Hoc mode (no dedicated ArenaRoster), host-originated lobby chat
        // is appended locally and pushed immediately to the guest.
        if room.arena_roster().is_none() {
            if let Some(chat) = room.take_chat_request() {
                self.next_chat_seq = self.next_chat_seq.wrapping_add(1).max(1);
                let msg = LobbyChat::from_profile(self.next_chat_seq, room.profile(Seat::Host), chat);
                room.push_chat(msg);
                if let Some(peer) = self.peer {
                    if peer.reservation.is_none() {
                        return Ok(Some((peer.source, self.chat_packet(room, msg)?)));
                    }
                }
            }
        }
        let Some(peer) = self.peer.as_mut() else { return Ok(None) };
        if peer.reservation.is_some() || now.wrapping_sub(peer.last_refresh) < REFRESH_MS {
            return Ok(None);
        }
        let target = peer.source;
        peer.last_refresh = now;
        Ok(Some((target, self.snapshot(room)?)))
    }

    pub fn compatible(&self) -> Manifest {
        self.peer.map_or(self.local, |p| self.local.shared(p.manifest))
    }

    /// Apply the same compatibility checks when the host proposes a rule edit.
    pub fn check_rules(&self, rules: Rules) -> Result<(), Refusal> {
        self.local.check(self.peer.map_or(self.local, |p| p.manifest), rules)
    }

    pub fn disconnect(&mut self, room: &mut Lobby) {
        if let Some(peer) = self.peer.take() {
            self.retired.rotate_right(1);
            self.retired[0] = Some((peer.source, peer.attempt));
        }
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
        } else if let Some(load) = room.load_message() {
            load
        } else if let Some(roster) = room.arena_roster() {
            Message::Roster {
                rules: room.rules(),
                host_ready: room.is_ready(Seat::Host),
                guest_ready: room.is_ready(Seat::Guest),
                roster,
            }
        } else {
            Message::State {
                rules: room.rules(),
                host_ready: room.is_ready(Seat::Host),
                guest_ready: room.is_ready(Seat::Guest),
                host_profile: room.profile(Seat::Host),
                guest_profile: p.manifest.profile,
            }
        };
        let (session, attempt) = (p.session, p.attempt);
        Ok(self.reply(session, attempt, room.revision(), message))
    }

    fn hello(&mut self, room: &Lobby, source: A, pkt: Packet, manifest: Manifest,
             token: Option<u64>, now_ms: u32) -> Result<Packet, Error> {
        if self.retired.contains(&Some((source, pkt.attempt))) {
            return Err(Error::WrongSession);
        }
        let refusal = if room.loading {
            Refusal::Closed
        } else if let Some(p) = self.peer {
            if p.source == source && p.attempt == pkt.attempt {
                if p.manifest != manifest { return Err(Error::Fields); }
                // Retries never extend a reservation or clear either ready flag.
                return self.snapshot(room);
            }
            Refusal::Full
        } else if !self.authorized(pkt.attempt, token) {
            Refusal::Password
        } else if let Err(reason) = self.local.check(manifest, room.rules()) {
            reason
        } else {
            let session = self.next_session;
            self.next_session = session.wrapping_add(1).max(1);
            self.peer = Some(Peer {
                source, manifest, session, attempt: pkt.attempt,
                last_sequence: pkt.sequence, last_rx: now_ms, last_refresh: now_ms,
                reservation: Some(Reservation { since: now_ms, offered_revision: room.revision() }),
            });
            return self.snapshot(room);
        };
        let message = if refusal == Refusal::Simulation {
            if let Some(required) = self.required_version {
                Message::RejectVersion {
                    required,
                    revision: self.local.simulation,
                }
            } else {
                Message::Reject(refusal)
            }
        } else {
            Message::Reject(refusal)
        };
        Ok(self.reply(0, pkt.attempt, 0, message))
    }

    /// Decode before touching the room. Reply only to the supplied source.
    /// A valid Leave returns None. Invalid traffic must be dropped silently.
    pub fn receive(&mut self, room: &mut Lobby, source: A, now_ms: u32,
                   bytes: &[u8]) -> Result<Option<Packet>, Error> {
        let pkt = Packet::decode(bytes)?;
        self.expire_contact(room, now_ms);
        match pkt.message {
            Message::Hello(m) => return self.hello(room, source, pkt, m, None, now_ms).map(Some),
            Message::HelloLocked { manifest, token } => {
                return self.hello(room, source, pkt, manifest, Some(token), now_ms).map(Some);
            }
            Message::Accept
            | Message::Ready(_)
            | Message::SwitchTeam(_)
            | Message::CastVote(_)
            | Message::SendChat(_)
            | Message::VoteKick(_)
            | Message::JoinWarmup
            | Message::Progress { .. }
            | Message::Leave => {}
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
        if room.loading && !matches!(pkt.message, Message::Progress { .. }) {
            return Err(Error::Closed);
        }
        match pkt.message {
            Message::Progress { round, digest, stage } if p.reservation.is_none() => {
                room.progress(round, digest, stage)?;
            }
            Message::Accept => {
                let offer = p.reservation.ok_or(Error::NotAdmitted)?;
                if offer.offered_revision != pkt.revision { return Err(Error::StaleRevision); }
                room.set_guest_present(true);
                room.set_profile(Seat::Host, self.local.profile);
                room.set_profile(Seat::Guest, p.manifest.profile);
            }
            Message::Ready(value) if p.reservation.is_none() => {
                room.set_ready(Seat::Guest, pkt.revision, value).map_err(|_| Error::NotAdmitted)?;
            }
            Message::SwitchTeam(team) if p.reservation.is_none() && team <= 1 => {
                room.request_team(team);
            }
            Message::CastVote(option) if p.reservation.is_none() && option <= 2 => {
                room.request_vote(option);
            }
            Message::VoteKick(seat) if p.reservation.is_none() && (seat as usize) < crate::lobby::MAX_ARENA_PLAYERS => {
                room.request_kick(seat);
            }
            Message::JoinWarmup if p.reservation.is_none() => {
                room.request_warmup();
            }
            Message::SendChat(chat) if p.reservation.is_none() && chat.valid() => {
                if room.arena_roster().is_none() {
                    self.next_chat_seq = self.next_chat_seq.wrapping_add(1).max(1);
                    let msg = LobbyChat::from_profile(self.next_chat_seq, p.manifest.profile, chat);
                    room.push_chat(msg);
                    self.peer = Some(Peer {
                        last_sequence: pkt.sequence, reservation: None,
                        last_rx: now_ms, last_refresh: now_ms, ..p
                    });
                    return self.chat_packet(room, msg).map(Some);
                } else {
                    room.request_chat(chat);
                }
            }
            _ => return Err(Error::NotAdmitted),
        }
        self.peer = Some(Peer {
            last_sequence: pkt.sequence, reservation: None,
            last_rx: now_ms, last_refresh: now_ms, ..p
        });
        self.snapshot(room).map(Some)
    }
}
