//! Connected pre-match transport. All network work runs on the menu thread.
//! The lobby protocol owns retransmission, timeouts and admission.
use super::{checked, sys, Error, Phase, Radio, Result, Stack, PORT};
use halo_menu::lobby::{
    protocol::{Admission, Endpoint, Guest, Packet, Phase as GuestPhase, MAX_PACKET},
    Lobby,
};

const WOULD_BLOCK: i32 = 0x80410709u32 as i32;
const NOT_ENOUGH_SPACE: i32 = 0x80400706u32 as i32;
const RX_PER_FRAME: usize = 4;
const RX_BYTES: usize = 1200;

pub enum Peer {
    Host(Admission),
    Guest(Guest),
}

pub struct Link {
    radio: Radio,
    peer: Peer,
}

impl Link {
    /// Transfer ownership only after PDP is bound. Construct the guest at
    /// this point so group discovery time does not eat its contact deadline.
    pub fn new(radio: Radio, peer: Peer) -> Result<Self> {
        let stack = radio.stack.as_ref().ok_or(Error::Closed)?;
        if stack.socket.is_none() { return Err(Error::Closed); }
        if let Peer::Guest(guest) = &peer {
            if !stack.remote(guest.host())
                || !radio.peers()?.entries().iter().any(|p| p.endpoint == guest.host())
            {
                return Err(Error::InvalidPeer);
            }
        }
        Ok(Self { radio, peer })
    }

    pub fn peer(&self) -> &Peer { &self.peer }

    /// Run once after local lobby input, even on idle frames. Confirm is the
    /// button edge for the offer already displayed, never one received below.
    pub fn tick(&mut self, room: &mut Lobby, now: u32, confirm: bool) -> Result<()> {
        let result = self.service(room, now, confirm);
        if result.is_err() {
            self.leave(room, now);
            self.radio.stack = None;
        } else if let Peer::Guest(guest) = &self.peer {
            if matches!(guest.phase(), GuestPhase::Rejected(_) | GuestPhase::TimedOut) {
                self.radio.stack = None;
            }
        }
        result
    }

    fn service(&mut self, room: &mut Lobby, now: u32, confirm: bool) -> Result<()> {
        if self.radio.poll(now)? != Phase::Connected { return Err(Error::Closed); }
        let stack = self.radio.stack.as_mut().ok_or(Error::Closed)?;
        if let Peer::Guest(guest) = &mut self.peer {
            if confirm && matches!(guest.phase(), GuestPhase::Offered(_)) {
                // An expired offer transitions to TimedOut without sending.
                if let Ok(accept) = guest.accept(now) {
                    stack.send(guest.host(), accept)?;
                }
            }
        }

        let mut buf = [0u8; RX_BYTES];
        for _ in 0..RX_PER_FRAME {
            let mut src = Endpoint { mac: [0; 6], port: 0 };
            let mut len = buf.len() as i32;
            let id = stack.socket.ok_or(Error::Closed)?;
            let rc = unsafe {
                sys::sceNetAdhocPdpRecv(id, src.mac.as_mut_ptr(), &mut src.port,
                    buf.as_mut_ptr().cast(), (&mut len as *mut i32).cast(), 0, 1)
            };
            if rc == WOULD_BLOCK { break; }
            if rc == NOT_ENOUGH_SPACE {
                // Firmware leaves this datagram queued. Flush the socket once,
                // retaining group membership. MP-05 retries lost state.
                checked("PDP delete", unsafe { sys::sceNetAdhocPdpDelete(id, 0) })?;
                stack.socket = None;
                stack.bind()?;
                break;
            }
            checked("PDP receive", rc)?;
            if !stack.remote(src) || !(1..=MAX_PACKET as i32).contains(&len) { continue; }
            let bytes = &buf[..len as usize];
            let reply = match &mut self.peer {
                Peer::Host(host) => host.receive(room, src, now, bytes),
                Peer::Guest(guest) => guest.receive(room, src, now, bytes),
            };
            // Incoming protocol errors include stale packets and unrelated
            // peers. They never close the local radio or trigger a reply.
            if let Ok(Some(packet)) = reply { stack.send(src, packet)?; }
        }

        let refresh = match &mut self.peer {
            Peer::Host(host) => host.poll(room, now).map_err(Error::Protocol)?,
            Peer::Guest(guest) => guest.poll(room, now).map(|pkt| (guest.host(), pkt)),
        };
        if let Some((dst, packet)) = refresh { stack.send(dst, packet)?; }
        Ok(())
    }

    fn leave(&mut self, room: &mut Lobby, now: u32) -> Option<(Endpoint, Packet)> {
        match &mut self.peer {
            Peer::Host(host) => { host.disconnect(room); None }
            Peer::Guest(guest) => guest.cancel(room, now).map(|pkt| (guest.host(), pkt)),
        }
    }

    /// Cancellation is local and immediate. Never wait for Leave delivery.
    pub fn cancel(mut self, room: &mut Lobby, now: u32) {
        if let Some((host, packet)) = self.leave(room, now) {
            if let Some(stack) = &self.radio.stack {
                if stack.event().is_ok() { let _ = stack.send(host, packet); }
            }
        }
    }
}

impl Stack {
    pub(super) fn remote(&self, endpoint: Endpoint) -> bool {
        endpoint.port == PORT && endpoint.mac != self.local_mac
            && endpoint.mac != [0; 6] && endpoint.mac[0] & 1 == 0
    }

    fn send(&self, dst: Endpoint, packet: Packet) -> Result<()> {
        let id = self.socket.ok_or(Error::Closed)?;
        let mut data = [0; MAX_PACKET];
        let len = packet.encode(&mut data).map_err(Error::Protocol)?.len();
        let mut mac = dst.mac;
        let rc = unsafe {
            sys::sceNetAdhocPdpSend(id, mac.as_mut_ptr(), dst.port,
                data.as_mut_ptr().cast(), len as u32, 0, 1)
        };
        // Treat a full send queue as packet loss. Periodic retries stay
        // paced by the protocol rather than spinning on the menu thread.
        if rc != WOULD_BLOCK { checked("PDP send", rc)?; }
        Ok(())
    }
}
