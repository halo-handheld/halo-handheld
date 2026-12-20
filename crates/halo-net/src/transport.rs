//! Bounded lobby driver. The same state transitions run on every device.
//! A transport owns one session. Dropping it must release the underlying link.
use crate::play::{self, Driver, Movement};
use crate::lobby::{
    protocol::{self, Admission, Guest, Packet, Phase, MAX_PACKET},
    Block, Lobby,
};

const RX_PER_FRAME: usize = 4;
pub const RECEIVE_CAP: usize = 1200;

pub enum Received<'a, A> {
    Idle,
    Discarded,
    Datagram(A, &'a [u8]),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fault {
    Closed,
    InvalidPeer,
    Protocol(protocol::Error),
}

/// Address is a local routing key, never serialized or used as a player ID.
/// Every operation must return promptly. Report backpressure as packet loss,
/// never retry in a tight loop. Only a terminal failure returns Err.
pub trait Transport {
    type Address: Copy + Eq;
    type Error: From<Fault>;

    fn validate(&self, target: Option<Self::Address>) -> Result<(), Self::Error>;
    fn maintain(&mut self, now_ms: u32) -> Result<(), Self::Error>;
    fn receive<'a>(&mut self, buf: &'a mut [u8; RECEIVE_CAP])
        -> Result<Received<'a, Self::Address>, Self::Error>;
    fn send(&mut self, dst: Self::Address, bytes: &[u8]) -> Result<(), Self::Error>;
}

pub enum Peer<A> {
    Host(Admission<A>),
    Guest(Guest<A>),
}

pub struct Link<T: Transport> {
    transport: Option<T>,
    peer: Peer<T::Address>,
}

impl<T: Transport> Link<T> {
    pub fn new(transport: T, peer: Peer<T::Address>) -> Result<Self, T::Error> {
        transport.validate(match &peer {
            Peer::Host(_) => None,
            Peer::Guest(guest) => Some(guest.host()),
        })?;
        Ok(Self { transport: Some(transport), peer })
    }

    pub fn peer(&self) -> &Peer<T::Address> { &self.peer }

    /// Only the admitted host can freeze the shared rules. Continue ticking
    /// while the application's loader services Lobby::take_load.
    pub fn begin_load(&mut self, room: &mut Lobby, now: u32) -> Result<(), Block> {
        if self.transport.is_none() { return Err(Block::MissingGuest); }
        match &mut self.peer {
            Peer::Host(host) => host.begin_load(room, now),
            Peer::Guest(_) => Err(Block::HostOnly),
        }
    }

    /// Run once after local input. Confirm refers only to a previously shown
    /// offer. It cannot accidentally accept one arriving during this tick.
    pub fn tick(&mut self, room: &mut Lobby, now: u32, confirm: bool) -> Result<(), T::Error> {
        self.drive(room, now, confirm, None)
    }

    /// One fixed 30 Hz update instead of tick while a prepared duel is active.
    /// The same transport continues serving lobby leave, reset and heartbeat.
    pub fn tick_game(&mut self, room: &mut Lobby, now: u32, game: &mut impl Driver,
                     input: Movement) -> Result<(), T::Error> {
        self.drive(room, now, false, Some((game, input)))
    }

    fn drive(&mut self, room: &mut Lobby, now: u32, confirm: bool,
             game: Option<(&mut dyn Driver, Movement)>) -> Result<(), T::Error> {
        let result = self.service(room, now, confirm, game);
        if result.is_err() {
            self.leave(room, now);
            self.transport = None;
        } else if let Peer::Guest(guest) = &self.peer {
            if matches!(
                guest.phase(),
                Phase::Rejected(_) | Phase::VersionMismatch { .. } | Phase::TimedOut
            ) {
                self.transport = None;
            }
        }
        result
    }

    fn service(&mut self, room: &mut Lobby, now: u32, confirm: bool,
               mut game: Option<(&mut dyn Driver, Movement)>) -> Result<(), T::Error> {
        let io = self.transport.as_mut().ok_or(Fault::Closed)?;
        io.maintain(now)?;
        if let Peer::Guest(guest) = &mut self.peer {
            if confirm && matches!(guest.phase(), Phase::Offered(_)) {
                if let Ok(accept) = guest.accept(now) {
                    send(io, guest.host(), accept)?;
                }
            }
        }
        let mut buf = [0; RECEIVE_CAP];
        for _ in 0..RX_PER_FRAME {
            let (src, bytes) = match io.receive(&mut buf)? {
                Received::Idle => break,
                Received::Discarded => continue,
                Received::Datagram(src, bytes) => (src, bytes),
            };
            if play::Packet::is_game(bytes) {
                if let Some((driver, _)) = &mut game {
                    let ticket = driver.ticket();
                    if route(&self.peer, room, ticket) == Some(src) {
                        if let Some(packet) = play::Packet::decode(ticket, bytes) {
                            driver.receive(now, packet);
                        }
                    }
                }
                continue;
            }
            let reply = match &mut self.peer {
                Peer::Host(host) => host.receive(room, src, now, bytes),
                Peer::Guest(guest) => guest.receive(room, src, now, bytes),
            };
            // Malformed, stale or unrelated input never closes the local session.
            if let Ok(Some(packet)) = reply { send(io, src, packet)?; }
        }
        let refresh = match &mut self.peer {
            Peer::Host(host) => host.poll(room, now).map_err(Fault::Protocol)?,
            Peer::Guest(guest) => guest.poll(room, now).map(|pkt| (guest.host(), pkt)),
        };
        if let Some((dst, packet)) = refresh { send(io, dst, packet)?; }
        // Poll may have expired the seat. Recheck before stepping or sending.
        if let Some((driver, input)) = game {
            let ticket = driver.ticket();
            if let Some(dst) = route(&self.peer, room, ticket) {
                match driver.step(now, input) {
                    Ok(Some(packet)) => {
                        let mut bytes = [0; play::MAX_BYTES];
                        let data = packet.encode(ticket, &mut bytes)
                            .ok_or(Fault::Protocol(protocol::Error::Fields))?;
                        io.send(dst, data)?;
                    }
                    Ok(None) => {}
                    Err(reason) => room.abort_load(reason),
                }
                if let Some(result) = driver.confirmed_result() {
                    room.finish_round(ticket, result);
                }
            }
        }
        Ok(())
    }

    fn leave(&mut self, room: &mut Lobby, now: u32) -> Option<(T::Address, Packet)> {
        match &mut self.peer {
            Peer::Host(host) => { host.disconnect(room); None }
            Peer::Guest(guest) => guest.cancel(room, now).map(|pkt| (guest.host(), pkt)),
        }
    }

    pub fn cancel(mut self, room: &mut Lobby, now: u32) {
        if let Some((host, packet)) = self.leave(room, now) {
            if let Some(io) = self.transport.as_mut() {
                let _ = send(io, host, packet);
            }
        }
    }
}

fn send<T: Transport>(io: &mut T, dst: T::Address, packet: Packet) -> Result<(), T::Error> {
    let mut data = [0; MAX_PACKET];
    let bytes = packet.encode(&mut data).map_err(Fault::Protocol)?;
    io.send(dst, bytes)
}

fn route<A: Copy + Eq>(peer: &Peer<A>, room: &Lobby, ticket: crate::lobby::LoadTicket) -> Option<A> {
    let state = room.load_status()?;
    if !state.confirmed || state.ticket != ticket { return None; }
    match peer {
        Peer::Host(host) => host.game_target(ticket),
        Peer::Guest(guest) => guest.game_target(ticket),
    }
}
