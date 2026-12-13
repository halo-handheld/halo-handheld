#![no_std]

//! Symmetric local link check. No heap, synchronized clocks or game state.
//! The per-run nonce filters stale replies. It provides no authentication.
pub type Mac = [u8; 6];
pub const BROADCAST: Mac = [0xff; 6];
pub const PORT: u16 = 27312;
pub const SIZE: usize = 20;
const MAGIC: &[u8; 4] = b"LC01";
const LIMIT_US: u32 = 3_000_000;

pub struct Link {
    nonce: u32,
    local: Mac,
    remote: Option<Mac>,
    remote_nonce: u32,
    remote_seq: u32,
    sent: u32,
    ack: u32,
    last_rx: u32,
    last_ack: u32,
    pub received: u32,
    pub confirmed: u32,
    pub gaps: u32,
}

impl Link {
    pub fn new(local: Mac, nonce: u32, now: u32) -> Self {
        Self {
            nonce: nonce.max(1), local, remote: None, remote_nonce: 0,
            remote_seq: 0, sent: 0, ack: 0, last_rx: now, last_ack: now,
            received: 0, confirmed: 0, gaps: 0,
        }
    }

    pub fn destination(&self) -> Mac {
        self.remote.unwrap_or(BROADCAST)
    }

    pub fn expired(&self, now: u32) -> bool {
        if self.remote.is_none() {
            return now.wrapping_sub(self.last_rx) >= 60_000_000;
        }
        now.wrapping_sub(self.last_rx) >= LIMIT_US || now.wrapping_sub(self.last_ack) >= LIMIT_US
    }

    // Form the next packet without advancing the sequence until PDP accepted it.
    pub fn packet(&self) -> [u8; SIZE] {
        let mut bytes = [0; SIZE];
        bytes[..4].copy_from_slice(MAGIC);
        bytes[4..8].copy_from_slice(&self.nonce.to_le_bytes());
        bytes[8..12].copy_from_slice(&(self.sent + 1).to_le_bytes());
        bytes[12..16].copy_from_slice(&self.remote_nonce.to_le_bytes());
        bytes[16..20].copy_from_slice(&self.remote_seq.to_le_bytes());
        bytes
    }

    pub fn mark_sent(&mut self) {
        self.sent += 1;
    }

    pub fn receive(&mut self, from: Mac, port: u16, bytes: &[u8], now: u32) {
        if port != PORT || bytes.len() != SIZE || &bytes[..4] != MAGIC ||
            from == self.local || from == BROADCAST || from == [0; 6] {
            return;
        }
        let field = |i: usize| u32::from_le_bytes(bytes[i..i+4].try_into().unwrap());
        let (nonce, seq, echo, ack) = (field(4), field(8), field(12), field(16));
        if nonce == 0 || seq <= self.remote_seq ||
            ((echo != 0 || ack != 0) && (echo != self.nonce || ack == 0 || ack > self.sent)) {
            return;
        }
        if let Some(peer) = self.remote {
            if peer != from || self.remote_nonce != nonce {
                return;
            }
            self.gaps += seq - self.remote_seq - 1;
        } else {
            self.remote = Some(from);
            self.remote_nonce = nonce;
            self.last_ack = now;
        }
        self.remote_seq = seq;
        self.received += 1;
        self.last_rx = now;
        if ack > self.ack {
            self.ack = ack;
            self.confirmed += 1;
            self.last_ack = now;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const A: Mac = [2; 6];
    const B: Mac = [4; 6];

    fn send(src: &mut Link, dst: &mut Link, now: u32) {
        let packet = src.packet();
        src.mark_sent();
        dst.receive(src.local, PORT, &packet, now);
    }

    #[test]
    fn discovery_then_both_sides_must_see_an_echo() {
        let (mut a, mut b) = (Link::new(A, 1, 0), Link::new(B, 2, 0));
        assert_eq!(a.destination(), BROADCAST);
        send(&mut a, &mut b, 0);
        assert_eq!((b.destination(), b.confirmed), (A, 0));
        send(&mut b, &mut a, 1);
        assert_eq!((a.destination(), a.confirmed), (B, 1));
        send(&mut a, &mut b, 2);
        assert_eq!(b.confirmed, 1);
    }

    #[test]
    fn ignore_bad_datagrams_before_pairing() {
        let mut a = Link::new(A, 1, 0);
        let mut bytes = Link::new(B, 2, 0).packet();
        a.receive(A, PORT, &bytes, 1);
        a.receive(B, PORT + 1, &bytes, 1);
        a.receive(B, PORT, &bytes[..19], 1);
        bytes[3] += 1;
        a.receive(B, PORT, &bytes, 1);
        assert_eq!(a.destination(), BROADCAST);
    }

    #[test]
    fn dropped_packet_reordering_and_third_peer() {
        let (mut a, mut b) = (Link::new(A, 1, 0), Link::new(B, 2, 0));
        send(&mut a, &mut b, 0);
        let dropped = a.packet();
        a.mark_sent();
        send(&mut a, &mut b, 1);
        b.receive(A, PORT, &dropped, 2);
        b.receive([6; 6], PORT, &a.packet(), 3);
        assert_eq!((b.received, b.gaps), (2, 1));
    }

    #[test]
    fn old_session_and_impossible_ack_do_not_pair() {
        let mut old = Link::new(A, 1, 0);
        let mut b = Link::new(B, 2, 0);
        send(&mut old, &mut b, 0);
        let mut new = Link::new(A, 3, 0);
        new.mark_sent();
        send(&mut b, &mut new, 1);
        let mut empty = Link::new(A, 1, 0);
        send(&mut b, &mut empty, 2);
        assert_eq!((new.received, empty.received), (0, 0));
    }

    #[test]
    fn one_way_data_and_repeated_ack_cannot_keep_link_alive() {
        let (mut a, mut b) = (Link::new(A, 1, 0), Link::new(B, 2, 0));
        send(&mut a, &mut b, 0);
        send(&mut b, &mut a, 1);
        send(&mut b, &mut a, LIMIT_US);
        assert_eq!((a.received, a.confirmed), (2, 1));
        assert!(a.expired(LIMIT_US + 1));
        assert!(b.expired(LIMIT_US));
    }

    #[test]
    fn discovery_deadline_survives_clock_wrap() {
        let a = Link::new(A, 1, u32::MAX);
        assert!(!a.expired(59_999_998));
        assert!(a.expired(59_999_999));
    }
}
