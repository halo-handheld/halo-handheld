//! Bounded lobby driver. The same state transitions run on every device.
//! A transport owns one session. Dropping it must release the underlying link.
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
        let result = self.service(room, now, confirm);
        if result.is_err() {
            self.leave(room, now);
            self.transport = None;
        } else if let Peer::Guest(guest) = &self.peer {
            if matches!(guest.phase(), Phase::Rejected(_) | Phase::TimedOut) {
                self.transport = None;
            }
        }
        result
    }

    fn service(&mut self, room: &mut Lobby, now: u32, confirm: bool) -> Result<(), T::Error> {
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
