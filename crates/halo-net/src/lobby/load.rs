//! The two loaders never share clocks or handles. A ticket scopes one local
//! completion to one admission, room revision and round. Nothing here starts play.
use super::{Lobby, Map, Rules, Seat};
use super::protocol::{Error, Message, CONTACT_TIMEOUT_MS};

pub const LOAD_TIMEOUT_MS: u32 = 30_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LoadTicket {
    pub session: u32,
    pub attempt: u32,
    pub revision: u32,
    pub round: u32,
    pub rules: Rules,
    pub digest: u32,
    pub seat: Seat,
}

/// Identity recomputed from the bytes used by the loader, after validation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LoadedMap {
    pub map: Map,
    pub digest: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LoadFailure { Cancelled, Read, Content, Timeout, PeerLeft }

/// Pending and Loaded are guest reports. The host replies with BothLoaded
/// only once both loaders succeeded. The guest echoes Confirmed on every retry.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LoadStage {
    Pending, Loaded, BothLoaded, Confirmed, Abort(LoadFailure),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LoadStatus {
    pub ticket: LoadTicket,
    pub local_loaded: bool,
    pub peer_loaded: bool,
    pub confirmed: bool,
}

pub(super) struct Barrier {
    status: LoadStatus,
    since: u32,
    taken: bool,
}

impl Lobby {
    pub fn load_status(&self) -> Option<LoadStatus> {
        self.barrier.as_ref().map(|b| b.status)
    }

    pub fn load_failure(&self) -> Option<LoadFailure> { self.failure }

    /// Call after servicing the link. A retransmitted request cannot start
    /// another disk read. Discard any pending work when this ticket disappears.
    pub fn take_load(&mut self) -> Option<LoadTicket> {
        let b = self.barrier.as_mut()?;
        if b.taken || self.failure.is_some() { return None; }
        b.taken = true;
        Some(b.status.ticket)
    }

    /// Check before touching a pending world, including on a frame with no
    /// incoming packets. Callers pass the current local clock, not a send time.
    pub fn load_pending(&mut self, ticket: LoadTicket, now: u32) -> bool {
        self.expire_load(now);
        self.failure.is_none() && self.barrier.as_ref().is_some_and(|b|
            b.status.ticket == ticket && b.taken && !b.status.local_loaded)
    }

    /// Returns false for late, unclaimed or repeated callbacks. A claimed
    /// callback with wrong content is consumed and cancels the round.
    pub fn finish_load(&mut self, ticket: LoadTicket, result: Result<LoadedMap, LoadFailure>,
                       now: u32) -> bool {
        if !self.load_pending(ticket, now) { return false; }
        let Some(b) = &mut self.barrier else { return false };
        match result {
            Ok(actual) if actual.map == ticket.rules.map && actual.digest == ticket.digest => {
                b.status.local_loaded = true;
            }
            Ok(_) => self.abort_load(LoadFailure::Content),
            Err(reason) => self.abort_load(reason),
        }
        true
    }

    pub(super) fn install_load(&mut self, ticket: LoadTicket, now: u32) {
        self.loading = true;
        self.result = None;
        self.failure = None;
        self.barrier = Some(Barrier {
            status: LoadStatus { ticket, local_loaded: false, peer_loaded: false, confirmed: false },
            since: now, taken: false,
        });
    }

    pub(crate) fn abort_load(&mut self, reason: LoadFailure) {
        let Some(b) = &mut self.barrier else { return };
        // Only the host can advance the revision. The guest repeats Abort
        // until the host's next full lobby state arrives.
        if b.status.ticket.seat == Seat::Host {
            self.invalidate();
        } else {
            self.ready = [false; 2];
            b.status.confirmed = false;
        }
        self.failure = Some(reason);
    }

    pub(super) fn contact_timeout(&self) -> u32 {
        if self.barrier.as_ref().is_some_and(|b| !b.status.confirmed) { LOAD_TIMEOUT_MS }
        else { CONTACT_TIMEOUT_MS }
    }

    pub(super) fn expire_load(&mut self, now: u32) {
        if self.failure.is_none() && self.barrier.as_ref().is_some_and(|b|
            !b.status.confirmed && now.wrapping_sub(b.since) >= LOAD_TIMEOUT_MS) {
            self.abort_load(LoadFailure::Timeout);
        }
    }

    pub(super) fn load_message(&self) -> Option<Message> {
        let b = self.load_status()?;
        let LoadTicket { round, digest, rules, seat, .. } = b.ticket;
        let stage = if let Some(reason) = self.failure {
            LoadStage::Abort(reason)
        } else if seat == Seat::Host {
            if !b.local_loaded || !b.peer_loaded {
                return Some(Message::Load { round, digest, rules });
            }
            LoadStage::BothLoaded
        } else if b.confirmed {
            LoadStage::Confirmed
        } else if b.local_loaded {
            LoadStage::Loaded
        } else {
            LoadStage::Pending
        };
        Some(Message::Progress { round, digest, stage })
    }

    pub(super) fn progress(&mut self, round: u32, digest: u32, stage: LoadStage) -> Result<(), Error> {
        let b = &mut self.barrier.as_mut().ok_or(Error::Closed)?.status;
        if b.ticket.round != round { return Err(Error::StaleRound); }
        if b.ticket.digest != digest { return Err(Error::Fields); }
        match (b.ticket.seat, stage) {
            (Seat::Host, LoadStage::Abort(reason)) => self.abort_load(reason),
            (Seat::Host, LoadStage::Pending) if !b.peer_loaded => {}
            (Seat::Host, LoadStage::Loaded) => b.peer_loaded = true,
            (Seat::Host, LoadStage::Confirmed) if b.local_loaded && b.peer_loaded => {
                b.confirmed = true;
            }
            (Seat::Guest, LoadStage::BothLoaded) if b.local_loaded && self.failure.is_none() => {
                b.peer_loaded = true;
                b.confirmed = true;
            }
            _ => return Err(Error::WrongDirection),
        }
        Ok(())
    }
}
