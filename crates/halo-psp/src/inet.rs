//! Native PSP Infrastructure Wi-Fi UDP relay client (`sceNetApctl` + `sceNetInet`).
//!
//! Connects directly to `halo-relay` over standard UDP (no `atpro.prx` / PRO Online
//! plugin required, keeping full 64 MB user RAM on PSP-2000/3000/Go). Completely
//! non-blocking on the 30 Hz main loop so `[O] CANCEL` and `HOME` always respond.

mod policy;
mod dns;
pub mod browser;
use policy::Association;
use crate::adhoc::{abi, group_name, Error};
use core::ffi::c_void;
use halo_net::discovery::{Discovery, Label, Listing, ScanProgress, Stage};
use halo_net::relay::{
    decode_server, encode_client, parse_relay_config, ClientMsg, PeerEntry, RelayConfig,
    RoomEntry, ServerMsg, MAX_FRAME, MAX_PEERS, MAX_ROOMS,
};
use halo_net::transport::{Fault, Received, Transport, RECEIVE_CAP};
use psp::sys::{
    self, ApctlState, IoOpenFlags, NetModule, NetParam, SystemParamId, UtilityNetData,
};

const AF_INET: i32 = 2;
const SOCK_DGRAM: i32 = 2;
const SOL_SOCKET: i32 = 0xFFFF;
const SO_NONBLOCK: i32 = 0x1009;
const MSG_DONTWAIT: i32 = 0x80;

const AP_CONNECT_TIMEOUT_MS: u32 = 20_000;
const SERVER_CONNECT_TIMEOUT_MS: u32 = 10_000;
const SERVER_ALIVE_TIMEOUT_MS: u32 = 12_000;
const CONNECT_RETRY_MS: u32 = 180;
const HEARTBEAT_MS: u32 = 400;
const ROOMS_REFRESH_MS: u32 = 750;

const RELAY_CFG_PATH: &str = "relay.txt";
/// Sony `SCE_NET_APCTL_ERROR_ALREADY_CONNECTED` / busy-connecting status codes.
const SCE_APCTL_ALREADY_CONNECTED: i32 = 0x8041_0A04u32 as i32;
const SCE_APCTL_BUSY: i32 = 0x8041_0A05u32 as i32;

// Persistent warm PSP Infrastructure Wi-Fi modules/stack: initialized once on first
// online Host/Join and kept alive across room cancels, rescans, and rematches so real
// PSP hardware never suffers `sceNetApctlDisconnect` / module unload races!
static mut WARM_COMMON: bool = false;
static mut WARM_INET_MOD: bool = false;
static mut WARM_NET: bool = false;
static mut WARM_INET: bool = false;
static mut WARM_APCTL: bool = false;
static mut WARM_RESOLVER: bool = false;
// Track the profile we actually requested, including auto-selection fallbacks.
static mut WARM_PROFILE: i32 = 0;

pub(super) fn ensure_resolver() -> Result<(), Error> {
    unsafe {
        if !WARM_RESOLVER {
            let rc = sys::sceNetResolverInit();
            trace_inet_rc("sceNetResolverInit", rc);
            if rc < 0 {
                return Err(Error::Sdk("resolver", rc));
            }
            WARM_RESOLVER = true;
        }
    }
    Ok(())
}

/// Cleanly tear down warm Infrastructure Wi-Fi modules before switching to local Ad Hoc
/// so Sony's `sceNetInit`/`NetCommon` never collide across modes.
pub fn teardown() {
    dns::cancel();
    for _ in 0..50 {
        if !dns::is_running() {
            break;
        }
        unsafe {
            let _ = sys::sceKernelDelayThread(2_000);
        }
    }
    unsafe {
        if WARM_RESOLVER {
            let _ = sys::sceNetResolverTerm();
            WARM_RESOLVER = false;
        }
        if WARM_APCTL {
            let mut st = ApctlState::Disconnected;
            if sys::sceNetApctlGetState(&mut st) >= 0 && !matches!(st, ApctlState::Disconnected) {
                let _ = sys::sceNetApctlDisconnect();
                for _ in 0..25 {
                    let _ = sys::sceKernelDelayThread(4_000);
                    let mut cur = ApctlState::Disconnected;
                    if sys::sceNetApctlGetState(&mut cur) < 0 || matches!(cur, ApctlState::Disconnected) {
                        break;
                    }
                }
            }
            let _ = sys::sceNetApctlTerm();
            WARM_APCTL = false;
            WARM_PROFILE = 0;
        }
        if WARM_INET {
            let _ = sys::sceNetInetTerm();
            WARM_INET = false;
        }
        if WARM_NET {
            let _ = sys::sceNetTerm();
            WARM_NET = false;
        }
        if WARM_INET_MOD {
            let _ = sys::sceUtilityUnloadNetModule(NetModule::NetInet);
            WARM_INET_MOD = false;
        }
        if WARM_COMMON {
            let _ = sys::sceUtilityUnloadNetModule(NetModule::NetCommon);
            WARM_COMMON = false;
        }
    }
    flush_trace_inet();
}

unsafe fn connect_profile(index: i32) -> i32 {
    let rc = sys::sceNetApctlConnect(index);
    if rc >= 0 {
        WARM_PROFILE = index;
    }
    rc
}

fn trace_local_ip() {
    let mut info = sys::SceNetApctlInfo { ip: [0; 16] };
    let rc = unsafe { sys::sceNetApctlGetInfo(sys::ApctlInfo::Ip, &mut info) };
    if rc < 0 {
        trace_inet_rc("local_ip", rc);
        return;
    }
    let ip = unsafe { info.ip };
    let n = ip.iter().position(|&b| b == 0).unwrap_or(ip.len());
    if let Ok(addr) = core::str::from_utf8(&ip[..n]) {
        use core::fmt::Write;
        let mut line = halo_prof::StackBuf::<64>::new();
        let _ = write!(line, "inet local_ip={addr} profile={}", unsafe { WARM_PROFILE });
        trace_inet(false, line.as_str());
    }
}

// Static RX staging ring for data frames received during `poll()`/`maintain()` so
// `OnlineRadio` stays small on the PSP stack while never dropping a game packet.
const RX_RING_CAP: usize = 32;
struct RxSlot {
    used: bool,
    src_id: u32,
    len: usize,
    data: [u8; RECEIVE_CAP],
}
const EMPTY_RX_SLOT: RxSlot = RxSlot { used: false, src_id: 0, len: 0, data: [0; RECEIVE_CAP] };
static mut RX_RING: [RxSlot; RX_RING_CAP] = [EMPTY_RX_SLOT; RX_RING_CAP];
static mut RX_HEAD: usize = 0;
static mut RX_TAIL: usize = 0;

unsafe fn rx_ring_clear() {
    for s in &mut *(&raw mut RX_RING) {
        s.used = false;
        s.len = 0;
    }
    *(&raw mut RX_HEAD) = 0;
    *(&raw mut RX_TAIL) = 0;
}

unsafe fn rx_ring_push(src_id: u32, payload: &[u8]) {
    if payload.is_empty() || payload.len() > RECEIVE_CAP {
        return;
    }
    let tail = *(&raw const RX_TAIL);
    let ring = &mut *(&raw mut RX_RING);
    let slot = &mut ring[tail];
    if slot.used {
        return; // Ring full; report as packet loss.
    }
    slot.src_id = src_id;
    slot.len = payload.len();
    slot.data[..payload.len()].copy_from_slice(payload);
    slot.used = true;
    *(&raw mut RX_TAIL) = (tail + 1) % RX_RING_CAP;
}

unsafe fn rx_ring_pop(out: &mut [u8; RECEIVE_CAP]) -> Option<(u32, usize)> {
    let head = *(&raw const RX_HEAD);
    let ring = &mut *(&raw mut RX_RING);
    let slot = &mut ring[head];
    if !slot.used {
        return None;
    }
    let src = slot.src_id;
    let len = slot.len;
    out[..len].copy_from_slice(&slot.data[..len]);
    slot.used = false;
    *(&raw mut RX_HEAD) = (head + 1) % RX_RING_CAP;
    Some((src, len))
}

// Batch `mp_trace.txt` writes in RAM and flush only at milestone/error/close boundaries
// so opening the Server Browser never triggers 20-30 synchronous Memory Stick open/close stalls.
// Truncate only once per boot (or when crossing 64 KiB) so reopening the Server Browser after
// a lobby refusal or completed match preserves the rejection / `mp_net` diagnostics!
const TRACE_BUF_CAP: usize = 4096;
const TRACE_FILE_CAP: usize = 64 * 1024;
static mut TRACE_BUF: [u8; TRACE_BUF_CAP] = [0; TRACE_BUF_CAP];
static mut TRACE_LEN: usize = 0;
static mut TRACE_TRUNCATE: bool = false;
static mut TRACE_STARTED_THIS_BOOT: bool = false;
static mut TRACE_FILE_BYTES: usize = 0;

fn flush_trace_inet() {
    unsafe {
        let len = TRACE_LEN;
        let trunc = TRACE_TRUNCATE;
        if len == 0 && !trunc {
            return;
        }
        let flags = if trunc {
            IoOpenFlags::WR_ONLY | IoOpenFlags::CREAT | IoOpenFlags::TRUNC
        } else {
            IoOpenFlags::WR_ONLY | IoOpenFlags::CREAT | IoOpenFlags::APPEND
        };
        let fd = crate::paths::open_app_file("mp_trace.txt", flags, 0o777);
        if fd.0 >= 0 {
            if len > 0 {
                let _ = sys::sceIoWrite(fd, (&raw const TRACE_BUF) as *const c_void, len);
            }
            let _ = sys::sceIoClose(fd);
        }
        if trunc {
            TRACE_FILE_BYTES = len;
        } else {
            TRACE_FILE_BYTES = TRACE_FILE_BYTES.saturating_add(len);
        }
        TRACE_LEN = 0;
        TRACE_TRUNCATE = false;
    }
}

fn trace_inet(truncate: bool, msg: &str) {
    let bytes = msg.as_bytes();
    let need = bytes.len() + 1;
    unsafe {
        let should_trunc = truncate
            && (!TRACE_STARTED_THIS_BOOT || TRACE_FILE_BYTES >= TRACE_FILE_CAP);
        if should_trunc {
            TRACE_LEN = 0;
            TRACE_TRUNCATE = true;
            TRACE_STARTED_THIS_BOOT = true;
        } else {
            if truncate {
                TRACE_STARTED_THIS_BOOT = true;
            }
            if TRACE_LEN + need > TRACE_BUF_CAP {
                flush_trace_inet();
            }
        }
        let dst = &mut *(&raw mut TRACE_BUF);
        let avail = TRACE_BUF_CAP.saturating_sub(TRACE_LEN + 1);
        let take = bytes.len().min(avail);
        if take > 0 {
            dst[TRACE_LEN..TRACE_LEN + take].copy_from_slice(&bytes[..take]);
            TRACE_LEN += take;
            dst[TRACE_LEN] = b'\n';
            TRACE_LEN += 1;
        }
    }
}

/// Record a lobby refusal / disconnect banner in `mp_trace.txt` so returning to the Server Browser
/// never hides why a join bounced back.
pub fn trace_lobby_event(msg: &str) {
    use core::fmt::Write;
    let mut buf = halo_prof::StackBuf::<96>::new();
    let _ = write!(buf, "lobby_exit status={msg}");
    trace_inet(false, buf.as_str());
    flush_trace_inet();
}

fn trace_inet_rc(stage: &str, rc: i32) {
    use core::fmt::Write;
    let mut buf = halo_prof::StackBuf::<96>::new();
    let _ = write!(buf, "inet {stage} rc=0x{:08x} ({rc})", rc as u32);
    trace_inet(false, buf.as_str());
}

/// Append one zero-mid-match-IO summary line of multiplayer network & prediction stats on match exit.
pub fn trace_mp_net(stats: halo_sim::multiplayer::NetStats, reason: &str) {
    use core::fmt::Write;
    let mut buf = halo_prof::StackBuf::<224>::new();
    let _ = write!(
        buf,
        "mp_net reason={reason} frames={} snaps={} snap_gap_max={}ms dt_max={}ms lead={}..{}(last={}) bumps={} ack_lag_max={} gap_fills={} ping={}/{}ms pred=s{}/g{}/m{}/w{}",
        stats.frames,
        stats.snaps,
        stats.snap_gap_max_ms,
        stats.frame_dt_max_ms,
        stats.lead_min,
        stats.lead_max,
        stats.lead_last,
        stats.lead_bumps,
        stats.ack_lag_max,
        stats.gap_fills,
        stats.ping_last_ms,
        stats.ping_max_ms,
        stats.pred_shots,
        stats.pred_grenades,
        stats.pred_melees,
        stats.pred_swaps,
    );
    trace_inet(false, buf.as_str());
    flush_trace_inet();
}

/// Read `<APP_DIR>relay.txt` if present and valid.
pub fn load_relay_config() -> Option<RelayConfig> {
    read_config(RELAY_CFG_PATH)
}

const SERVER_PATH: &str = "server.txt";

pub fn saved_server() -> Option<RelayConfig> {
    read_config(SERVER_PATH)
}

pub fn save_server(cfg: RelayConfig) -> bool {
    use core::fmt::Write;
    if saved_server() == Some(cfg) { return true; }
    let mut data = halo_prof::StackBuf::<48>::new();
    let [a,b,c,d] = cfg.ip;
    let _ = write!(data, "{a}.{b}.{c}.{d}:{}\n{}\n", cfg.port, cfg.ap_index);
    write_file(SERVER_PATH, data.as_str().as_bytes())
}

fn write_file(rel: &str, bytes: &[u8]) -> bool {
    unsafe {
        let fd = crate::paths::open_app_file(
            rel,
            IoOpenFlags::WR_ONLY | IoOpenFlags::CREAT | IoOpenFlags::TRUNC,
            0o777,
        );
        if fd.0 < 0 { return false; }
        let n = sys::sceIoWrite(fd, bytes.as_ptr().cast(), bytes.len());
        sys::sceIoClose(fd) == 0 && n == bytes.len() as i32
    }
}

fn read_config(rel: &str) -> Option<RelayConfig> {
    parse_relay_config(read_file(rel, &mut [0; 256])?)
}

fn read_file<'a>(rel: &str, raw: &'a mut [u8; 256]) -> Option<&'a [u8]> {
    unsafe {
        let fd = crate::paths::open_app_file(rel, IoOpenFlags::RD_ONLY, 0);
        if fd.0 < 0 {
            return None;
        }
        let n = sys::sceIoRead(fd, raw.as_mut_ptr().cast(), raw.len() as u32);
        let _ = sys::sceIoClose(fd);
        if n <= 0 {
            return None;
        }
        Some(&raw[..(n as usize).min(raw.len())])
    }
}

fn check_wlan() -> Result<(), Error> {
    let sw = unsafe { sys::sceWlanGetSwitchState() };
    if sw < 0 {
        return Err(Error::Sdk("WLAN", sw));
    }
    if sw == 0 {
        return Err(Error::WlanOff);
    }
    Ok(())
}

fn pick_ap_index(cfg: &RelayConfig, after_idx: i32) -> i32 {
    if (1..=10).contains(&cfg.ap_index) {
        return cfg.ap_index;
    }
    let mut first_valid = 0i32;
    let start = (after_idx + 1).clamp(1, 11);
    for idx in start..=10 {
        let exists = unsafe { sys::sceUtilityCheckNetParam(idx) } == 0;
        if !exists {
            continue;
        }
        if first_valid == 0 {
            first_valid = idx;
        }
        if cfg.ap_ssid_len > 0 {
            let mut data = UtilityNetData { as_string: [0u8; 128] };
            let rc = unsafe { sys::sceUtilityGetNetParam(idx, NetParam::Ssid, &mut data) };
            if rc == 0 {
                let s = unsafe { &data.as_string };
                let end = s.iter().position(|&b| b == 0).unwrap_or(s.len());
                if &s[..end] == &cfg.ap_ssid[..cfg.ap_ssid_len] {
                    return idx;
                }
            }
        }
    }
    if first_valid != 0 {
        first_valid
    } else if after_idx == 0 {
        1
    } else {
        0
    }
}

fn read_local_nickname() -> [u8; 16] {
    let mut out = [0u8; 16];
    let mut raw = [0u8; 64];
    let rc = unsafe {
        sys::sceUtilityGetSystemParamString(
            SystemParamId::StringNickname,
            raw.as_mut_ptr(),
            raw.len() as i32,
        )
    };
    if rc == 0 && raw[0] != 0 {
        for (dst, &c) in out.iter_mut().zip(raw.iter()) {
            if c == 0 {
                break;
            }
            *dst = if (32..=126).contains(&c) { c } else { b'?' };
        }
        if out[0] != 0 {
            return out;
        }
    }
    out[..3].copy_from_slice(b"PSP");
    out
}

fn make_client_id(seed: u32) -> u32 {
    let mut mac8 = [0u8; 8];
    let _ = unsafe { sys::sceWlanGetEtherAddr(mac8.as_mut_ptr()) };
    let t = unsafe { sys::sceKernelGetSystemTimeLow() };
    let m0 = u32::from_le_bytes([mac8[0], mac8[1], mac8[2], mac8[3]]);
    let m1 = u32::from_le_bytes([mac8[4], mac8[5], 0x5A, 0xA5]);
    let mixed = m0 ^ m1.rotate_left(13) ^ t ^ seed.wrapping_mul(0x9E37_79B9);
    if mixed == 0 { 1 } else { mixed }
}

fn format_id_label(id: u32) -> Label {
    let mut out = *b"ID 00000000";
    let hex = b"0123456789ABCDEF";
    for i in 0..8 {
        out[3 + i] = hex[((id >> (28 - i * 4)) & 0xF) as usize];
    }
    Label::new(&out)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Role {
    Host([u8; 8]),
    Scanner,
    Guest([u8; 8]),
}

struct InetStack {
    ap_idx: i32,
    association: Association,
    ap_seen_active: bool,
    switching: bool,
    ap_retries_left: u8,
    sock: Option<i32>,
    client_id: u32,
}

impl InetStack {
    fn open(cfg: &RelayConfig, client_id: u32) -> Result<Self, Error> {
        {
            use core::fmt::Write;
            let (free_kb, max_kb) = crate::memory::BootMemory::kernel_free_kb();
            let mut vbuf = [0u8; 20];
            let ver = halo_net::lobby::GAME_VERSION.format_str(&mut vbuf);
            let mut buf = halo_prof::StackBuf::<128>::new();
            let _ = write!(
                buf,
                "inet open start ver={ver} sim={} free_kb={free_kb} max_kb={max_kb} srv={}.{}.{}.{}:{}",
                halo_net::lobby::SIMULATION_REVISION,
                cfg.ip[0], cfg.ip[1], cfg.ip[2], cfg.ip[3], cfg.port
            );
            trace_inet(true, buf.as_str());
        }
        check_wlan()?;
        let mut s = Self {
            ap_idx: 0,
            association: Association::Fresh,
            ap_seen_active: false,
            switching: false,
            ap_retries_left: 2,
            sock: None,
            client_id,
        };
        unsafe {
            if !WARM_COMMON {
                let rc = sys::sceUtilityLoadNetModule(NetModule::NetCommon);
                trace_inet_rc("load_common", rc);
                if rc < 0 { return Err(Error::Sdk("common", rc)); }
                WARM_COMMON = true;
            }
            if !WARM_INET_MOD {
                let rc = sys::sceUtilityLoadNetModule(NetModule::NetInet);
                trace_inet_rc("load_inet", rc);
                if rc < 0 { return Err(Error::Sdk("module", rc)); }
                WARM_INET_MOD = true;
            }
            if !WARM_NET {
                let rc = abi::sceNetInit(256 * 1024, 42, 4096, 42, 4096);
                trace_inet_rc("sceNetInit", rc);
                if rc < 0 { return Err(Error::Sdk("net", rc)); }
                WARM_NET = true;
            }
            if !WARM_INET {
                let rc = sys::sceNetInetInit();
                trace_inet_rc("sceNetInetInit", rc);
                if rc < 0 { return Err(Error::Sdk("adhoc", rc)); }
                WARM_INET = true;
            }
            if !WARM_APCTL {
                let rc = sys::sceNetApctlInit(0x4000, 0x30);
                trace_inet_rc("sceNetApctlInit", rc);
                if rc < 0 { return Err(Error::Sdk("control", rc)); }
                WARM_APCTL = true;
            }

            let ap_idx = pick_ap_index(cfg, 0);
            s.ap_idx = ap_idx;
            let mut st = ApctlState::Disconnected;
            if sys::sceNetApctlGetState(&mut st) < 0 {
                return Err(Error::ControlFailed);
            }
            let explicit = cfg.ap_index != 0 || cfg.ap_ssid_len != 0;
            if !matches!(st, ApctlState::Disconnected)
                && policy::switch_profile(WARM_PROFILE, ap_idx, explicit)
            {
                let rc = sys::sceNetApctlDisconnect();
                trace_inet_rc("switch_disconnect", rc);
                if rc < 0 { return Err(Error::ControlFailed); }
                WARM_PROFILE = 0;
                s.switching = true;
            } else if matches!(st, ApctlState::GotIp) {
                // Auto may have reached a later saved profile on the previous scan.
                // Re-associate with that slot if discovery stalls.
                let active = WARM_PROFILE;
                if (1..=10).contains(&active) { s.ap_idx = active; }
                s.association = Association::Reused;
                trace_inet(false, "inet apctl already GotIp (warm reuse)");
            } else if !matches!(st, ApctlState::Disconnected) {
                // Cancel any wedged mid-connect state from a prior cancel/timeout so Sony's
                // Apctl never returns 0x80410A80 (NOT_DISCONNECTED) on the next connect!
                let rc = sys::sceNetApctlDisconnect();
                trace_inet_rc("stale_disconnect", rc);
                WARM_PROFILE = 0;
                s.switching = true;
            } else {
                trace_inet_rc("ap_idx", ap_idx);
                let rc = connect_profile(ap_idx);
                trace_inet_rc("sceNetApctlConnect", rc);
                if rc < 0 && rc != SCE_APCTL_ALREADY_CONNECTED && rc != SCE_APCTL_BUSY {
                    return Err(Error::Sdk("wifi profile", rc));
                }
            }
        }
        Ok(s)
    }

    fn restart_discovery(&mut self) -> Result<(), Error> {
        // A scanner has no seat to leave. Discard its old local address and
        // wait for Disconnected in poll_inner before calling connect_profile.
        if let Some(socket) = self.sock.take() {
            unsafe { sys::sceNetInetClose(socket); }
        }
        unsafe {
            rx_ring_clear();
            let mut state = ApctlState::Disconnected;
            if sys::sceNetApctlGetState(&mut state) < 0 { return Err(Error::ControlFailed); }
            if !matches!(state, ApctlState::Disconnected) {
                let rc = sys::sceNetApctlDisconnect();
                trace_inet_rc("recovery_disconnect", rc);
                if rc < 0 { return Err(Error::ControlFailed); }
            }
            WARM_PROFILE = 0;
        }
        self.ap_seen_active = false;
        self.switching = true;
        trace_inet_rc("recovery_profile", self.ap_idx);
        Ok(())
    }

    fn try_next_ap(&mut self, cfg: &RelayConfig, st: ApctlState) -> bool {
        if self.association == Association::Retrying { return false; }
        let next_idx = if cfg.ap_index != 0 || cfg.ap_ssid_len != 0 {
            if self.ap_retries_left == 0 {
                return false;
            }
            self.ap_retries_left -= 1;
            self.ap_idx
        } else {
            let next = pick_ap_index(cfg, self.ap_idx);
            if next == 0 {
                return false;
            }
            self.ap_idx = next;
            next
        };
        self.ap_seen_active = false;
        if !matches!(st, ApctlState::Disconnected) {
            // Must disconnect a still-connecting Apctl before reconnecting, or Sony returns 0x80410A80.
            let drc = unsafe { sys::sceNetApctlDisconnect() };
            trace_inet_rc("ap_retry_disconnect", drc);
            unsafe { WARM_PROFILE = 0; }
            self.switching = true;
            return drc >= 0;
        }
        trace_inet_rc("ap_next_idx", next_idx);
        let rc = unsafe { connect_profile(next_idx) };
        trace_inet_rc("ap_next_rc", rc);
        rc >= 0 || rc == SCE_APCTL_ALREADY_CONNECTED || rc == SCE_APCTL_BUSY
    }

    // Shared by room discovery and the server browser. Never wait on the UI thread.
    fn poll_ap(&mut self, cfg: &RelayConfig, since: &mut u32, now: u32) -> Result<bool, Error> {
        let mut st = ApctlState::Disconnected;
        let rc = unsafe { sys::sceNetApctlGetState(&mut st) };
        if rc < 0 {
            trace_inet_rc("apctl_get_state", rc);
            return Err(Error::ControlFailed);
        }
        let expired = now.wrapping_sub(*since) >= AP_CONNECT_TIMEOUT_MS;
        if self.switching {
            if matches!(st, ApctlState::Disconnected) {
                self.switching = false;
                let rc = unsafe { connect_profile(self.ap_idx) };
                trace_inet_rc("switch_connect", rc);
                if rc < 0 { return Err(Error::Sdk("wifi profile", rc)); }
                *since = now;
            } else if expired {
                return Err(Error::Timeout);
            }
            return Ok(false);
        }
        if matches!(st, ApctlState::GotIp) {
            trace_local_ip();
            return Ok(true);
        }
        let disconnected = matches!(st, ApctlState::Disconnected);
        if !disconnected { self.ap_seen_active = true; }
        let stalled_idle = disconnected && !self.ap_seen_active && now.wrapping_sub(*since) >= 6_000;
        if (expired || stalled_idle || (disconnected && self.ap_seen_active)) && self.try_next_ap(cfg, st) {
            *since = now;
        } else if expired {
            trace_inet(false, "inet apctl timeout");
            flush_trace_inet();
            return Err(Error::Timeout);
        }
        Ok(false)
    }

    fn datagram() -> Result<i32, Error> {
        unsafe {
            let sock = sys::sceNetInetSocket(AF_INET, SOCK_DGRAM, 0);
            if sock < 0 {
                let errno = sys::sceNetInetGetErrno();
                trace_inet_rc("socket_errno", errno);
                return Err(Error::Sdk("UDP socket", errno));
            }
            trace_inet_rc("socket", sock);
            let nonblock: i32 = 1;
            let nb_rc = abi::sceNetInetSetsockopt(
                sock,
                SOL_SOCKET,
                SO_NONBLOCK,
                (&nonblock as *const i32).cast(),
                4,
            );
            trace_inet_rc("SO_NONBLOCK", nb_rc);
            Ok(sock)
        }
    }

    fn open_socket(&mut self, cfg: &RelayConfig) -> Result<i32, Error> {
        let sock = Self::datagram()?;
        unsafe {
            let mut sa = sys::sockaddr {
                sa_len: 16,
                sa_family: AF_INET as u8,
                sa_data: [0u8; 14],
            };
            let port_be = cfg.port.to_be_bytes();
            sa.sa_data[0] = port_be[0];
            sa.sa_data[1] = port_be[1];
            sa.sa_data[2..6].copy_from_slice(&cfg.ip);
            let rc = sys::sceNetInetConnect(sock, &sa, 16);
            if rc < 0 {
                let errno = sys::sceNetInetGetErrno();
                trace_inet_rc("connect_errno", errno);
                let _ = sys::sceNetInetClose(sock);
                return Err(Error::Sdk("UDP connect", errno));
            }
            trace_inet_rc("connect", rc);
            // Preserve recovery diagnostics even if the server stays silent.
            if self.association == Association::Retrying {
                flush_trace_inet();
            }
            self.sock = Some(sock);
            Ok(sock)
        }
    }

    fn send_raw(&self, frame: &[u8]) -> Result<(), Error> {
        let Some(sock) = self.sock else {
            return Err(Error::Closed);
        };
        let n = unsafe { sys::sceNetInetSend(sock, frame.as_ptr().cast(), frame.len(), MSG_DONTWAIT) };
        if n < 0 {
            let err = unsafe { sys::sceNetInetGetErrno() };
            if policy::would_block(err) {
                return Ok(()); // WouldBlock -> report as packet loss
            }
            trace_inet_rc("send_errno", err);
            return Err(Error::Sdk("UDP send", err));
        }
        Ok(())
    }

    fn recv_raw(&self, buf: &mut [u8; MAX_FRAME]) -> Result<Option<usize>, Error> {
        let Some(sock) = self.sock else {
            return Ok(None);
        };
        let n = unsafe { sys::sceNetInetRecv(sock, buf.as_mut_ptr().cast(), buf.len(), MSG_DONTWAIT) };
        if n < 0 {
            let err = unsafe { sys::sceNetInetGetErrno() };
            if policy::would_block(err) {
                return Ok(None);
            }
            trace_inet_rc("receive_errno", err);
            return Err(Error::Sdk("UDP receive", err));
        }
        if n == 0 {
            return Ok(None);
        }
        Ok(Some((n as usize).min(buf.len())))
    }
}

impl Drop for InetStack {
    fn drop(&mut self) {
        trace_inet(false, "inet drop (warm keepalive)");
        unsafe {
            if let Some(sock) = self.sock {
                let mut buf = [0u8; 16];
                if let Some(frame) = encode_client(&ClientMsg::Leave { client_id: self.client_id }, &mut buf) {
                    let _ = sys::sceNetInetSend(sock, frame.as_ptr().cast(), frame.len(), MSG_DONTWAIT);
                    let _ = sys::sceNetInetSend(sock, frame.as_ptr().cast(), frame.len(), MSG_DONTWAIT);
                }
                let _ = sys::sceNetInetClose(sock);
            }
            // Keep GotIp warm, but cancel any wedged mid-connect state so future attempts start clean!
            if WARM_APCTL {
                let mut st = ApctlState::Disconnected;
                if sys::sceNetApctlGetState(&mut st) >= 0
                    && !matches!(st, ApctlState::GotIp | ApctlState::Disconnected)
                {
                    let drc = sys::sceNetApctlDisconnect();
                    trace_inet_rc("drop_cancel_apctl", drc);
                    WARM_PROFILE = 0;
                }
            }
            rx_ring_clear();
        }
        trace_inet(false, "inet drop done");
        flush_trace_inet();
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OnlineRoom {
    pub code: [u8; 8],
    pub host_id: u32,
}

pub struct OnlineRadio {
    stack: Option<InetStack>,
    cfg: RelayConfig,
    role: Role,
    stage: Stage,
    client_id: u32,
    target_host_id: u32,
    local_name: [u8; 16],
    since_ms: u32,
    last_now_ms: u32,
    last_tx_ms: u32,
    last_rx_ms: u32,
    ap_ready: bool,
    probe_retries: u8,
    retry_pending: bool,
    tx_ok_count: u32,
    rooms: [RoomEntry; MAX_ROOMS],
    room_count: usize,
    peers: [PeerEntry; MAX_PEERS],
    peer_count: usize,
}

impl OnlineRadio {
    pub fn host(cfg: RelayConfig, seed: u32, now_ms: u32) -> Result<(Self, Label), Error> {
        let code = group_name(seed);
        let client_id = make_client_id(seed);
        let local_name = read_local_nickname();
        let stack = InetStack::open(&cfg, client_id)?;
        unsafe { rx_ring_clear(); }
        let radio = Self {
            stack: Some(stack),
            cfg,
            role: Role::Host(code),
            stage: Stage::Connecting,
            client_id,
            target_host_id: 0,
            local_name,
            since_ms: now_ms,
            last_now_ms: now_ms,
            last_tx_ms: now_ms.wrapping_sub(HEARTBEAT_MS),
            last_rx_ms: now_ms,
            ap_ready: false,
            probe_retries: 0,
            retry_pending: false,
            tx_ok_count: 0,
            rooms: [RoomEntry::default(); MAX_ROOMS],
            room_count: 0,
            peers: [PeerEntry::default(); MAX_PEERS],
            peer_count: 0,
        };
        Ok((radio, Label::new(&code)))
    }

    pub fn scan(cfg: RelayConfig, now_ms: u32) -> Result<Self, Error> {
        let client_id = make_client_id(now_ms);
        let local_name = read_local_nickname();
        let stack = InetStack::open(&cfg, client_id)?;
        unsafe { rx_ring_clear(); }
        Ok(Self {
            stack: Some(stack),
            cfg,
            role: Role::Scanner,
            stage: Stage::Scanning,
            client_id,
            target_host_id: 0,
            local_name,
            since_ms: now_ms,
            last_now_ms: now_ms,
            last_tx_ms: now_ms.wrapping_sub(CONNECT_RETRY_MS),
            last_rx_ms: now_ms,
            ap_ready: false,
            probe_retries: 0,
            retry_pending: false,
            tx_ok_count: 0,
            rooms: [RoomEntry::default(); MAX_ROOMS],
            room_count: 0,
            peers: [PeerEntry::default(); MAX_PEERS],
            peer_count: 0,
        })
    }

    fn send_control(&mut self, now_ms: u32) -> Result<(), Error> {
        let stack = self.stack.as_ref().ok_or(Error::Closed)?;
        let mut buf = [0u8; 64];
        let msg = match self.role {
            Role::Host(code) => ClientMsg::HostRoom {
                client_id: self.client_id,
                code,
                name: self.local_name,
            },
            Role::Scanner => ClientMsg::ListRooms { client_id: self.client_id },
            Role::Guest(code) => ClientMsg::JoinRoom {
                client_id: self.client_id,
                code,
                name: self.local_name,
            },
        };
        if let Some(frame) = encode_client(&msg, &mut buf) {
            if let Err(err) = stack.send_raw(frame) {
                use core::fmt::Write;
                let mut line = halo_prof::StackBuf::<80>::new();
                let _ = write!(
                    line,
                    "inet tx_fail sent={} ms={} retries={}",
                    self.tx_ok_count,
                    now_ms.wrapping_sub(self.since_ms),
                    self.probe_retries
                );
                trace_inet(false, line.as_str());
                return Err(err);
            }
            self.tx_ok_count = self.tx_ok_count.saturating_add(1);
            self.last_tx_ms = now_ms;
        }
        Ok(())
    }

    fn handle_server_frame(&mut self, frame: &[u8], now_ms: u32, buffer_data: bool) -> Result<Option<(u32, usize)>, Error> {
        let Some(msg) = decode_server(frame) else {
            return Ok(None);
        };
        self.last_rx_ms = now_ms;
        match msg {
            ServerMsg::RoomOk { client_id, code, peer_count, peers } => {
                if client_id != self.client_id {
                    return Ok(None);
                }
                let expected = match self.role {
                    Role::Host(c) | Role::Guest(c) => Some(c),
                    Role::Scanner => None,
                };
                if expected == Some(code) {
                    self.peers = peers;
                    self.peer_count = peer_count.min(MAX_PEERS);
                    if self.stage != Stage::Connected {
                        trace_inet(false, "inet room connected ok");
                        flush_trace_inet();
                        self.stage = Stage::Connected;
                    }
                }
                Ok(None)
            }
            ServerMsg::RoomList { count, rooms } => {
                if self.role == Role::Scanner {
                    // Only a valid room-list reply renews the browser, including
                    // a zero-room reply from a full server.
                    self.since_ms = now_ms;
                    self.rooms = rooms;
                    self.room_count = count.min(MAX_ROOMS);
                    if self.stage == Stage::Scanning {
                        trace_inet(false, "inet room list ok");
                        flush_trace_inet();
                        self.stage = Stage::Rooms;
                    }
                }
                Ok(None)
            }
            ServerMsg::Data { src_id, dst_id, payload } => {
                if dst_id == self.client_id && src_id != self.client_id && !payload.is_empty() {
                    if buffer_data {
                        unsafe { rx_ring_push(src_id, payload); }
                    } else {
                        return Ok(Some((src_id, payload.len())));
                    }
                }
                Ok(None)
            }
            ServerMsg::Error { code } => {
                if matches!(self.role, Role::Guest(_)) && self.stage == Stage::Connecting {
                    if code == halo_net::relay::ERR_ROOM_FULL {
                        return Err(Error::Sdk("room full", code as i32));
                    }
                    return Err(Error::InvalidSelection);
                }
                if self.stage == Stage::Connected && code == halo_net::relay::ERR_NOT_FOUND {
                    trace_inet(false, "inet room closed by host");
                    return Err(Error::LinkLost);
                }
                Ok(None)
            }
        }
    }

    fn pump_control(&mut self, now_ms: u32) -> Result<(), Error> {
        let mut rx = [0u8; MAX_FRAME];
        for _ in 0..16 {
            let n_opt = {
                let stack = self.stack.as_ref().ok_or(Error::Closed)?;
                stack.recv_raw(&mut rx)?
            };
            let Some(n) = n_opt else { break; };
            let _ = self.handle_server_frame(&rx[..n], now_ms, true)?;
        }
        Ok(())
    }

    fn poll_inner(&mut self, now_ms: u32) -> Result<Stage, Error> {
        self.last_now_ms = now_ms;
        check_wlan()?;
        if !self.ap_ready {
            let stack = self.stack.as_mut().ok_or(Error::Closed)?;
            if stack.poll_ap(&self.cfg, &mut self.since_ms, now_ms)? {
                stack.open_socket(&self.cfg)?;
                self.ap_ready = true;
                self.since_ms = now_ms;
                self.last_rx_ms = now_ms;
                self.send_control(now_ms)?;
            }
            return Ok(self.stage);
        }

        // Verify Wi-Fi stayed up.
        let mut st = ApctlState::Disconnected;
        if unsafe { sys::sceNetApctlGetState(&mut st) } < 0 || !matches!(st, ApctlState::GotIp) {
            trace_inet(false, "inet apctl link lost");
            return Err(Error::LinkLost);
        }

        self.pump_control(now_ms)?;

        match self.stage {
            Stage::Scanning => {
                if now_ms.wrapping_sub(self.last_tx_ms) >= CONNECT_RETRY_MS {
                    self.send_control(now_ms)?;
                }
                if now_ms.wrapping_sub(self.since_ms) >= SERVER_CONNECT_TIMEOUT_MS {
                    trace_inet(false, "inet discovery timeout");
                    return Err(Error::Timeout);
                }
            }
            Stage::Rooms => {
                if now_ms.wrapping_sub(self.since_ms) >= SERVER_CONNECT_TIMEOUT_MS {
                    trace_inet(false, "inet room list expired");
                    return Err(Error::Sdk("room list expired", 0));
                }
                if now_ms.wrapping_sub(self.last_tx_ms) >= ROOMS_REFRESH_MS {
                    self.send_control(now_ms)?;
                }
            }
            Stage::Connecting => {
                if now_ms.wrapping_sub(self.last_tx_ms) >= CONNECT_RETRY_MS {
                    self.send_control(now_ms)?;
                }
                if now_ms.wrapping_sub(self.since_ms) >= SERVER_CONNECT_TIMEOUT_MS {
                    trace_inet(false, "inet connect timeout (relay unreachable)");
                    return Err(Error::Timeout);
                }
            }
            Stage::Connected => {
                if now_ms.wrapping_sub(self.last_tx_ms) >= HEARTBEAT_MS {
                    self.send_control(now_ms)?;
                }
                if now_ms.wrapping_sub(self.last_rx_ms) >= SERVER_ALIVE_TIMEOUT_MS {
                    trace_inet(false, "inet server heartbeat lost");
                    return Err(Error::LinkLost);
                }
            }
        }
        Ok(self.stage)
    }

    fn has_peer(&self, peer_id: u32) -> bool {
        peer_id != 0
            && peer_id != self.client_id
            && self.peers[..self.peer_count].iter().any(|p| p.client_id == peer_id)
    }
}

impl Transport for OnlineRadio {
    type Address = u32;
    type Error = Error;

    fn validate(&self, target: Option<u32>) -> Result<(), Error> {
        if self.stack.is_none() || self.stage != Stage::Connected {
            return Err(Error::Closed);
        }
        if let Some(dst) = target {
            if !self.has_peer(dst) {
                return Err(Error::InvalidPeer);
            }
        }
        Ok(())
    }

    fn maintain(&mut self, now_ms: u32) -> Result<(), Error> {
        if self.poll(now_ms)? != Stage::Connected {
            return Err(Error::Closed);
        }
        Ok(())
    }

    fn receive<'a>(&mut self, buf: &'a mut [u8; RECEIVE_CAP]) -> Result<Received<'a, u32>, Error> {
        if let Some((src, len)) = unsafe { rx_ring_pop(buf) } {
            return Ok(Received::Datagram(src, &buf[..len]));
        }
        let mut rx = [0u8; MAX_FRAME];
        let n_opt = {
            let stack = self.stack.as_ref().ok_or(Error::Closed)?;
            stack.recv_raw(&mut rx)?
        };
        let Some(n) = n_opt else {
            return Ok(Received::Idle);
        };
        let now_ms = self.last_now_ms;
        if let Some((src, len)) = self.handle_server_frame(&rx[..n], now_ms, false)? {
            let payload_start = halo_net::relay::DATA_HEADER_LEN;
            if payload_start + len <= n && len <= buf.len() {
                buf[..len].copy_from_slice(&rx[payload_start..payload_start + len]);
                return Ok(Received::Datagram(src, &buf[..len]));
            }
        }
        Ok(Received::Discarded)
    }

    fn send(&mut self, dst: u32, bytes: &[u8]) -> Result<(), Error> {
        if !self.has_peer(dst) {
            return Err(Error::InvalidPeer);
        }
        let stack = self.stack.as_ref().ok_or(Error::Closed)?;
        let mut tx = [0u8; MAX_FRAME];
        let frame = encode_client(
            &ClientMsg::Data {
                src_id: self.client_id,
                dst_id: dst,
                payload: bytes,
            },
            &mut tx,
        )
        .ok_or(Error::from(Fault::Protocol(halo_net::lobby::protocol::Error::Fields)))?;
        stack.send_raw(frame)
    }
}

impl Discovery for OnlineRadio {
    type Room = OnlineRoom;

    fn host(_seed: u32, _now: u32) -> Result<(Self, Label), Error> {
        let cfg = load_relay_config().ok_or(Error::ControlFailed)?;
        OnlineRadio::host(cfg, _seed, _now)
    }

    fn scan(now: u32) -> Result<Self, Error> {
        let cfg = load_relay_config().ok_or(Error::ControlFailed)?;
        OnlineRadio::scan(cfg, now)
    }

    fn poll(&mut self, now: u32) -> Result<Stage, Error> {
        if self.retry_pending
            && now.wrapping_sub(self.last_tx_ms) < CONNECT_RETRY_MS
        {
            return Ok(self.stage);
        }
        self.retry_pending = false;
        let mut res = self.poll_inner(now);
        if let Err(Error::Sdk("UDP send" | "UDP receive", errno)) = res {
            if self.stage == Stage::Scanning && self.ap_ready
                && policy::retry_discovery(errno, now.wrapping_sub(self.since_ms), self.probe_retries)
            {
                self.probe_retries += 1;
                self.retry_pending = true;
                self.last_tx_ms = now;
                return Ok(self.stage);
            }
        }
        if let Err(error) = res {
            if let Some(stack) = &mut self.stack {
                if stack.association.recover(self.stage, self.ap_ready, error) {
                    trace_inet(false, "inet retry stale Wi-Fi");
                    match stack.restart_discovery() {
                        Ok(()) => {
                            self.ap_ready = false;
                            self.since_ms = now;
                            self.probe_retries = 0;
                            self.tx_ok_count = 0;
                            return Ok(Stage::Scanning);
                        }
                        Err(err) => res = Err(err),
                    }
                }
            }
            self.room_count = 0;
            self.peer_count = 0;
            self.stack = None;
            flush_trace_inet();
        }
        res
    }

    fn scan_progress(&self) -> ScanProgress {
        self.stack.as_ref().map_or(ScanProgress::Searching, |stack| {
            stack.association.progress(self.ap_ready)
        })
    }

    fn rooms(&self, mut emit: impl FnMut(Listing<OnlineRoom>)) {
        for r in &self.rooms[..self.room_count] {
            let detail = if r.host_name[0] != 0 {
                Label::new(&r.host_name)
            } else {
                format_id_label(r.host_id)
            };
            emit(Listing {
                key: OnlineRoom { code: r.code, host_id: r.host_id },
                name: Label::new(&r.code),
                detail,
            });
        }
    }

    fn join(&mut self, key: OnlineRoom, now: u32) -> Result<(), Error> {
        if !self.rooms[..self.room_count]
            .iter()
            .any(|r| r.code == key.code && r.host_id == key.host_id)
        {
            return Err(Error::InvalidSelection);
        }
        self.role = Role::Guest(key.code);
        self.target_host_id = key.host_id;
        self.stage = Stage::Connecting;
        self.since_ms = now;
        self.room_count = 0;
        self.peer_count = 0;
        self.send_control(now)
    }

    fn peers(&self, mut emit: impl FnMut(Listing<u32>)) -> Result<(), Error> {
        if self.stack.is_none() || self.stage != Stage::Connected {
            return Err(Error::Closed);
        }
        // Emit the chosen room's host peer first so streamlined one-click Join always contacts the host!
        if self.target_host_id != 0 && self.target_host_id != self.client_id {
            if let Some(p) = self.peers[..self.peer_count]
                .iter()
                .find(|p| p.client_id == self.target_host_id)
            {
                emit(Listing {
                    key: p.client_id,
                    name: Label::new(&p.name),
                    detail: format_id_label(p.client_id),
                });
            }
        }
        for p in &self.peers[..self.peer_count] {
            if p.client_id == 0 || p.client_id == self.client_id || p.client_id == self.target_host_id {
                continue;
            }
            emit(Listing {
                key: p.client_id,
                name: Label::new(&p.name),
                detail: format_id_label(p.client_id),
            });
        }
        Ok(())
    }
}
