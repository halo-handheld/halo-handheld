//! Unified PSP multiplayer radio adapter.
//!
//! - When `ms0:/PSP/GAME/HALO/relay.txt` is present with a valid IPv4[:port],
//!   routes multiplayer over native Infrastructure Wi-Fi UDP (`inet::OnlineRadio`,
//!   talking directly to `halo-relay` — no `atpro.prx` needed, full 64 MB RAM!).
//! - Otherwise uses native PSP Ad Hoc (`adhoc::Radio`) for offline PSP <-> PSP play.

use crate::adhoc::{self, Endpoint, Error, Room as AdHocRoom};
use crate::inet::{self, OnlineRadio, OnlineRoom};
use halo_net::discovery::{Discovery, Label, Listing, ScanProgress, Stage};
use halo_net::transport::{Received, Transport, RECEIVE_CAP};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeviceAddress {
    AdHoc(Endpoint),
    Online(u32),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeviceRoom {
    AdHoc(AdHocRoom),
    Online(OnlineRoom),
}

pub enum DeviceRadio {
    AdHoc(adhoc::Radio),
    Online(OnlineRadio),
}

impl Transport for DeviceRadio {
    type Address = DeviceAddress;
    type Error = Error;

    fn validate(&self, target: Option<DeviceAddress>) -> Result<(), Error> {
        match (self, target) {
            (Self::AdHoc(r), None) => r.validate(None),
            (Self::AdHoc(r), Some(DeviceAddress::AdHoc(ep))) => r.validate(Some(ep)),
            (Self::Online(r), None) => r.validate(None),
            (Self::Online(r), Some(DeviceAddress::Online(id))) => r.validate(Some(id)),
            _ => Err(Error::InvalidPeer),
        }
    }

    fn maintain(&mut self, now_ms: u32) -> Result<(), Error> {
        match self {
            Self::AdHoc(r) => r.maintain(now_ms),
            Self::Online(r) => r.maintain(now_ms),
        }
    }

    fn receive<'a>(&mut self, buf: &'a mut [u8; RECEIVE_CAP]) -> Result<Received<'a, DeviceAddress>, Error> {
        match self {
            Self::AdHoc(r) => Ok(match r.receive(buf)? {
                Received::Idle => Received::Idle,
                Received::Discarded => Received::Discarded,
                Received::Datagram(ep, b) => Received::Datagram(DeviceAddress::AdHoc(ep), b),
            }),
            Self::Online(r) => Ok(match r.receive(buf)? {
                Received::Idle => Received::Idle,
                Received::Discarded => Received::Discarded,
                Received::Datagram(id, b) => Received::Datagram(DeviceAddress::Online(id), b),
            }),
        }
    }

    fn send(&mut self, dst: DeviceAddress, bytes: &[u8]) -> Result<(), Error> {
        match (self, dst) {
            (Self::AdHoc(r), DeviceAddress::AdHoc(ep)) => r.send(ep, bytes),
            (Self::Online(r), DeviceAddress::Online(id)) => r.send(id, bytes),
            _ => Err(Error::InvalidPeer),
        }
    }
}

impl Discovery for DeviceRadio {
    type Room = DeviceRoom;

    fn host(seed: u32, now: u32) -> Result<(Self, Label), Error> {
        if let Some(cfg) = inet::load_relay_config() {
            let (r, label) = OnlineRadio::host(cfg, seed, now)?;
            Ok((Self::Online(r), label))
        } else {
            let (r, label) = <adhoc::Radio as Discovery>::host(seed, now)?;
            Ok((Self::AdHoc(r), label))
        }
    }

    fn scan(now: u32) -> Result<Self, Error> {
        if let Some(cfg) = inet::load_relay_config() {
            Ok(Self::Online(OnlineRadio::scan(cfg, now)?))
        } else {
            Ok(Self::AdHoc(<adhoc::Radio as Discovery>::scan(now)?))
        }
    }

    fn poll(&mut self, now: u32) -> Result<Stage, Error> {
        match self {
            Self::AdHoc(r) => <adhoc::Radio as Discovery>::poll(r, now),
            Self::Online(r) => <OnlineRadio as Discovery>::poll(r, now),
        }
    }

    fn scan_progress(&self) -> ScanProgress {
        match self {
            Self::AdHoc(r) => r.scan_progress(),
            Self::Online(r) => r.scan_progress(),
        }
    }

    fn rooms(&self, mut emit: impl FnMut(Listing<DeviceRoom>)) {
        match self {
            Self::AdHoc(r) => <adhoc::Radio as Discovery>::rooms(r, |l| {
                emit(Listing {
                    key: DeviceRoom::AdHoc(l.key),
                    name: l.name,
                    detail: l.detail,
                })
            }),
            Self::Online(r) => <OnlineRadio as Discovery>::rooms(r, |l| {
                emit(Listing {
                    key: DeviceRoom::Online(l.key),
                    name: l.name,
                    detail: l.detail,
                })
            }),
        }
    }

    fn join(&mut self, key: DeviceRoom, now: u32) -> Result<(), Error> {
        match (self, key) {
            (Self::AdHoc(r), DeviceRoom::AdHoc(k)) => <adhoc::Radio as Discovery>::join(r, k, now),
            (Self::Online(r), DeviceRoom::Online(k)) => <OnlineRadio as Discovery>::join(r, k, now),
            _ => Err(Error::InvalidSelection),
        }
    }

    fn peers(&self, mut emit: impl FnMut(Listing<DeviceAddress>)) -> Result<(), Error> {
        match self {
            Self::AdHoc(r) => <adhoc::Radio as Discovery>::peers(r, |l| {
                emit(Listing {
                    key: DeviceAddress::AdHoc(l.key),
                    name: l.name,
                    detail: l.detail,
                })
            }),
            Self::Online(r) => <OnlineRadio as Discovery>::peers(r, |l| {
                emit(Listing {
                    key: DeviceAddress::Online(l.key),
                    name: l.name,
                    detail: l.detail,
                })
            }),
        }
    }
}
