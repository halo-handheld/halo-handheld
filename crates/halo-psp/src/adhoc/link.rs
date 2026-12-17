//! PSP routing and nonblocking PDP. The shared driver owns packet semantics.
use super::{abi, checked, group_name, sys, Endpoint, Error, Phase, Radio, Result, Room, Stack, PORT};
use halo_net::{
    discovery::{Discovery, Label, Listing},
    transport::{Fault, Received, Transport, RECEIVE_CAP},
};

const WOULD_BLOCK: i32 = 0x80410709u32 as i32;
const NOT_ENOUGH_SPACE: i32 = 0x80400706u32 as i32;

impl From<Fault> for Error {
    fn from(fault: Fault) -> Self {
        match fault {
            Fault::Closed => Self::Closed,
            Fault::InvalidPeer => Self::InvalidPeer,
            Fault::Protocol(err) => Self::Protocol(err),
        }
    }
}

impl Stack {
    pub(super) fn remote(&self, endpoint: Endpoint) -> bool {
        endpoint.port == PORT && endpoint.mac != self.local_mac
            && endpoint.mac != [0; 6] && endpoint.mac[0] & 1 == 0
    }
}

impl Transport for Radio {
    type Address = Endpoint;
    type Error = Error;

    fn validate(&self, target: Option<Endpoint>) -> Result<()> {
        let stack = self.stack.as_ref().ok_or(Error::Closed)?;
        if stack.socket.is_none() { return Err(Error::Closed); }
        if let Some(dst) = target {
            if !stack.remote(dst) || !self.peers()?.entries().iter().any(|p| p.endpoint == dst) {
                return Err(Error::InvalidPeer);
            }
        }
        Ok(())
    }

    fn maintain(&mut self, now: u32) -> Result<()> {
        if self.poll(now)? != Phase::Connected { return Err(Error::Closed); }
        Ok(())
    }

    fn receive<'a>(&mut self, buf: &'a mut [u8; RECEIVE_CAP]) -> Result<Received<'a, Endpoint>> {
        let stack = self.stack.as_mut().ok_or(Error::Closed)?;
        let mut src = Endpoint { mac: [0; 6], port: 0 };
        let mut len = buf.len() as i32;
        let id = stack.socket.ok_or(Error::Closed)?;
        let rc = unsafe {
            abi::sceNetAdhocPdpRecv(id, src.mac.as_mut_ptr(), &mut src.port,
                buf.as_mut_ptr().cast(), (&mut len as *mut i32).cast(), 0, 1)
        };
        if rc == WOULD_BLOCK { return Ok(Received::Idle); }
        if rc == NOT_ENOUGH_SPACE {
            // Firmware leaves an oversized datagram queued. Flush once.
            checked("PDP delete", unsafe { sys::sceNetAdhocPdpDelete(id, 0) })?;
            stack.socket = None;
            stack.bind()?;
            return Ok(Received::Idle);
        }
        checked("PDP receive", rc)?;
        if !stack.remote(src) || !(1..=buf.len() as i32).contains(&len) {
            return Ok(Received::Discarded);
        }
        Ok(Received::Datagram(src, &buf[..len as usize]))
    }

    fn send(&mut self, dst: Endpoint, bytes: &[u8]) -> Result<()> {
        let stack = self.stack.as_ref().ok_or(Error::Closed)?;
        stack.event()?;
        let id = stack.socket.ok_or(Error::Closed)?;
        if !stack.remote(dst) { return Err(Error::InvalidPeer); }
        let mut mac = dst.mac;
        // The SDK binding uses a mutable pointer for its input-only data.
        let rc = unsafe {
            abi::sceNetAdhocPdpSend(id, mac.as_mut_ptr(), dst.port,
                bytes.as_ptr().cast_mut().cast(), bytes.len() as u32, 0, 1)
        };
        if rc != WOULD_BLOCK { checked("PDP send", rc)?; }
        Ok(())
    }
}

fn suffix(mac: [u8; 6]) -> Label {
    let mut label = *b"ID 000000";
    for (pair, byte) in label[3..].chunks_exact_mut(2).zip(&mac[3..]) {
        pair[0] = b"0123456789ABCDEF"[(byte >> 4) as usize];
        pair[1] = b"0123456789ABCDEF"[(byte & 15) as usize];
    }
    Label::new(&label)
}

impl Discovery for Radio {
    type Room = Room;
    fn host(seed: u32, now: u32) -> Result<(Self, Label)> {
        Ok((Radio::host(seed, now)?, Label::new(&group_name(seed))))
    }
    fn scan(now: u32) -> Result<Self> { Radio::scan(now) }
    fn poll(&mut self, now: u32) -> Result<Phase> { Radio::poll(self, now) }
    fn rooms(&self, mut emit: impl FnMut(Listing<Room>)) {
        for &room in self.rooms() {
            emit(Listing { key: room, name: Label::new(&room.name), detail: suffix(room.bssid) });
        }
    }
    fn join(&mut self, key: Room, now: u32) -> Result<()> {
        let index = self.rooms().iter().position(|&room| room == key).ok_or(Error::InvalidSelection)?;
        Radio::join(self, index, now)
    }
    fn peers(&self, mut emit: impl FnMut(Listing<Endpoint>)) -> Result<()> {
        for peer in self.peers()?.entries() {
            emit(Listing { key: peer.endpoint, name: peer.label, detail: suffix(peer.endpoint.mac) });
        }
        Ok(())
    }
}
