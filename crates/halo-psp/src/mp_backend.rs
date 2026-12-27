//! Console services for the shared lobby UI. Only the explicit Host and Join
//! actions enter preflight. WLAN opens in a subsequent menu frame.
use crate::{adhoc::Error, mp_content::{Catalog, CatalogBuilder, Failure, Problem}};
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
    builder: Option<CatalogBuilder>,
}

impl<'a> Platform<'a> {
    pub fn new(scratch: &'a mut Scratch) -> Self {
        Self { scratch, sequence: 0, catalog: None, builder: None }
    }
}

fn problem(issue: Problem) -> &'static str {
    match (issue.file, issue.reason) {
        ("bsp0.hpak", Failure::Open(_)) => "E101: CANNOT OPEN BSP0.HPAK",
        ("shared.hpak", Failure::Open(_)) => "E102: CANNOT OPEN SHARED.HPAK",
        ("props.hpak", Failure::Open(_)) => "E103: CANNOT OPEN PROPS.HPAK",
        ("bsp0.hpak", Failure::Starts(_)) => "E104: UPDATE BSP0.HPAK STARTS",
        ("bsp0.hpak", _) => "E105: CHECK BSP0.HPAK DATA",
        ("shared.hpak", _) => "E106: CHECK SHARED.HPAK DATA",
        ("props.hpak", _) => "E107: CHECK PROPS.HPAK DATA",
        _ => "E108: MAP READ ERROR",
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
        // Reuse the verified map catalog across lobby joins/retries in the same boot (0 ms!).
        if let Some(catalog) = self.catalog {
            let manifest = catalog.manifest();
            if manifest.available() > 0 {
                return Ok(manifest);
            }
        }
        let catalog = Catalog::prepare(&mut self.scratch.0);
        let manifest = catalog.manifest();
        self.catalog = Some(catalog);
        if manifest.available() == 0 {
            return Err(self.map_problem(Map::BattleCreek).unwrap_or("E109: NO COMPATIBLE MAPS"));
        }
        Ok(manifest)
    }

    fn prepare_step(&mut self) -> Result<Option<Manifest>, &'static str> {
        // Instant 0 ms join after the first map verification in this session!
        if let Some(catalog) = self.catalog {
            let manifest = catalog.manifest();
            if manifest.available() > 0 {
                self.builder = None;
                return Ok(Some(manifest));
            }
        }
        let builder = self.builder.get_or_insert_with(CatalogBuilder::new);
        let Some(catalog) = builder.step(&mut self.scratch.0) else {
            return Ok(None);
        };
        self.builder = None;
        let manifest = catalog.manifest();
        self.catalog = Some(catalog);
        if manifest.available() == 0 {
            return Err(self.map_problem(Map::BattleCreek).unwrap_or("E109: NO COMPATIBLE MAPS"));
        }
        Ok(Some(manifest))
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
            Error::WlanOff => "E401: SWITCH WLAN ON AND RETRY",
            Error::Busy => "E402: NETWORK BUSY - RETRY",
            Error::Timeout => "E403: CONNECTION TIMED OUT",
            Error::LinkLost | Error::Closed => "E404: CONNECTION LOST",
            Error::BadPeers | Error::BadScan => "E412: BAD NETWORK LIST - RETRY",
            Error::InvalidSelection | Error::InvalidPeer => "E412: PLAYER OR ROOM HAS LEFT",
            Error::Protocol(_) => "E412: LOBBY PROTOCOL ERROR",
            Error::ControlFailed => "E412: NETWORK CONNECTION FAILED",
            Error::Sdk("scan" | "results" | "peers", _) => "E412: NETWORK SEARCH FAILED",
            Error::Sdk("create", _) => "E412: CANNOT CREATE ROOM",
            Error::Sdk("join", _) => "E412: CANNOT JOIN ROOM",
            Error::Sdk("room full", _) => "E405: SERVER FULL",
            Error::Sdk("room list expired", _) => "E406: SERVER STOPPED RESPONDING",
            Error::Sdk("wifi profile", _) => "E407: CHECK WI-FI PROFILE",
            Error::Sdk("UDP socket", _) => "E411: CANNOT OPEN UDP SOCKET",
            Error::Sdk("UDP connect", _) => "E411: UDP CONNECT FAILED",
            Error::Sdk("UDP send" | "UDP receive", 111) => "E408: PORT REFUSED - CHECK SERVER",
            Error::Sdk("UDP send" | "UDP receive", 117) => "E409: SERVER UNREACHABLE - CHECK WI-FI",
            Error::Sdk("UDP send" | "UDP receive", 114 | 115 | 118) => "E410: NO ROUTE - CHECK WI-FI",
            Error::Sdk("UDP send", _) => "E411: UDP SEND FAILED",
            Error::Sdk("UDP receive", _) => "E411: UDP RECEIVE FAILED",
            Error::Sdk("PDP" | "PDP receive" | "PDP send" | "PDP delete", _) => "E412: LOBBY CONNECTION FAILED",
            Error::Sdk(_, _) => "E412: NETWORK SETUP FAILED",
        }
    }
}
