//! Optional local-network browsing. Direct connections can use Transport alone.
use crate::transport::Transport;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stage { Scanning, Rooms, Connecting, Connected }

/// Optional progress within Stage::Scanning. A reconnect never implies
/// that the adapter has joined a room or reserved a seat.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScanProgress { JoiningNetwork, Searching, Reconnecting, Retrying }

/// Small portable text for list rows. A label is never an identity.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Label([u8; 16]);

impl Label {
    pub const EMPTY: Self = Self([0; 16]);

    pub fn new(bytes: &[u8]) -> Self {
        let mut out = Self::EMPTY;
        for (dst, &c) in out.0.iter_mut().zip(bytes) {
            if c == 0 { break; }
            *dst = if (32..=126).contains(&c) { c } else { b'?' };
        }
        out
    }

    pub fn text(&self) -> &str {
        let end = self.0.iter().position(|&b| b == 0).unwrap_or(self.0.len());
        core::str::from_utf8(&self.0[..end]).unwrap_or("").trim()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Listing<K> {
    pub key: K,
    pub name: Label,
    pub detail: Label,
}

/// Enumeration emits a snapshot. Keep the selected key across refreshes,
/// and validate it again at join time. No SDK pointers may escape.
pub trait Discovery: Transport + Sized {
    type Room: Copy + Eq;
    fn host(seed: u32, now: u32) -> Result<(Self, Label), Self::Error>;
    fn scan(now: u32) -> Result<Self, Self::Error>;
    fn poll(&mut self, now: u32) -> Result<Stage, Self::Error>;
    fn scan_progress(&self) -> ScanProgress { ScanProgress::Searching }
    fn rooms(&self, emit: impl FnMut(Listing<Self::Room>));
    fn join(&mut self, key: Self::Room, now: u32) -> Result<(), Self::Error>;
    fn peers(&self, emit: impl FnMut(Listing<Self::Address>)) -> Result<(), Self::Error>;
}
