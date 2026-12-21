//! Console services for the shared lobby UI. Only the explicit Host and Join
//! actions enter preflight. WLAN opens in a subsequent menu frame.
use crate::{adhoc::Error, mp_content::{Catalog, Failure, Problem}};
#[cfg(not(target_os = "psp"))]
use crate::adhoc::Radio;
use halo_menu::lobby::network::Backend;
use halo_net::lobby::{Manifest, Map};
use psp::sys;

#[repr(align(16))]
pub struct Scratch([u8; 32 * 1024]);

impl Scratch {
    pub const fn new() -> Self { Self([0; 32 * 1024]) }
}

pub struct Platform<'a> {
    scratch: &'a mut Scratch,
    sequence: u32,
    catalog: Option<Catalog>,
}

impl<'a> Platform<'a> {
    pub fn new(scratch: &'a mut Scratch) -> Self {
        Self { scratch, sequence: 0, catalog: None }
    }
}

fn problem(issue: Problem) -> &'static str {
    match (issue.file, issue.reason) {
        ("bsp0.hpak", Failure::Open(_)) => "CANNOT OPEN BSP0.HPAK",
        ("shared.hpak", Failure::Open(_)) => "CANNOT OPEN SHARED.HPAK",
        ("props.hpak", Failure::Open(_)) => "CANNOT OPEN PROPS.HPAK",
        ("bsp0.hpak", Failure::Starts(_)) => "UPDATE BSP0.HPAK STARTS",
        ("bsp0.hpak", _) => "CHECK BSP0.HPAK DATA",
        ("shared.hpak", _) => "CHECK SHARED.HPAK DATA",
        ("props.hpak", _) => "CHECK PROPS.HPAK DATA",
        _ => "MAP READ ERROR",
    }
}

impl Backend for Platform<'_> {
    #[cfg(target_os = "psp")]
    type Adapter = crate::radio::DeviceRadio;
    #[cfg(not(target_os = "psp"))]
    type Adapter = Radio;

    #[cfg(target_os = "psp")]
    fn dedicated(&mut self, cfg: halo_net::relay::RelayConfig, now: u32)
        -> Result<Self::Adapter, &'static str> {
        // Best-effort save of the last joined address; never block joining on Memory Stick I/O.
        let _ = crate::inet::save_server(cfg);
        crate::inet::OnlineRadio::scan(cfg, now)
            .map(crate::radio::DeviceRadio::Online).map_err(Self::explain)
    }

    fn prepare(&mut self) -> Result<Manifest, &'static str> {
        let catalog = Catalog::prepare(&mut self.scratch.0);
        let manifest = catalog.manifest();
        self.catalog = Some(catalog);
        if manifest.available() == 0 {
            return Err(self.map_problem(Map::BattleCreek).unwrap_or("NO COMPATIBLE MAPS"));
        }
        Ok(manifest)
    }

    fn map_problem(&self, map: Map) -> Option<&'static str> {
        self.catalog.as_ref()?.maps[map].err().map(problem)
    }

    fn seed(&mut self) -> u32 {
        // Local session correlation only. Mix the clock with a per-launch
        // sequence so a retry within the same clock tick gets a fresh ID.
        self.sequence = self.sequence.wrapping_add(0x9e37_79b9);
        let us = unsafe { sys::sceKernelGetSystemTimeWide() } as u64;
        (self.sequence ^ us as u32 ^ (us >> 32) as u32).max(1)
    }

    fn explain(error: Error) -> &'static str {
        match error {
            Error::WlanOff => "SWITCH WLAN ON AND RETRY",
            Error::Busy => "NETWORK BUSY - RETRY",
            Error::Timeout => "CONNECTION TIMED OUT",
            Error::LinkLost | Error::Closed => "CONNECTION LOST",
            Error::BadPeers | Error::BadScan => "BAD NETWORK LIST - RETRY",
            Error::InvalidSelection | Error::InvalidPeer => "PLAYER OR ROOM HAS LEFT",
            Error::Protocol(_) => "LOBBY PROTOCOL ERROR",
            Error::ControlFailed => "NETWORK CONNECTION FAILED",
            Error::Sdk("scan" | "results" | "peers", _) => "NETWORK SEARCH FAILED",
            Error::Sdk("create", _) => "CANNOT CREATE ROOM",
            Error::Sdk("join", _) => "CANNOT JOIN ROOM",
            Error::Sdk("room full", _) => "SERVER FULL",
            Error::Sdk("room list expired", _) => "SERVER STOPPED RESPONDING",
            Error::Sdk("wifi profile", _) => "CHECK WI-FI PROFILE",
            Error::Sdk("UDP socket", _) => "CANNOT OPEN UDP SOCKET",
            Error::Sdk("UDP connect", _) => "UDP CONNECT FAILED",
            Error::Sdk("UDP send" | "UDP receive", 111) => "PORT REFUSED - CHECK SERVER",
            Error::Sdk("UDP send" | "UDP receive", 117) => "SERVER UNREACHABLE - CHECK WI-FI",
            Error::Sdk("UDP send" | "UDP receive", 114 | 115 | 118) => "NO ROUTE - CHECK WI-FI",
            Error::Sdk("UDP send", _) => "UDP SEND FAILED - SEE MP_TRACE.TXT",
            Error::Sdk("UDP receive", _) => "UDP RECEIVE FAILED - SEE MP_TRACE.TXT",
            Error::Sdk("PDP" | "PDP receive" | "PDP send" | "PDP delete", _) => "LOBBY CONNECTION FAILED",
            Error::Sdk(_, _) => "NETWORK SETUP FAILED",
        }
    }
}
