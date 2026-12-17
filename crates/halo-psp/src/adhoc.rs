//! One explicitly opened ad hoc session. The menu owns it and cancels by
//! dropping it. Group membership alone never admits a lobby participant.
use core::{ffi::c_void, mem::size_of, ptr, sync::atomic::{AtomicU32, Ordering}};
use psp::sys::{self, NetModule, SceNetAdhocctlScanInfo as Scan};

#[cfg(target_os = "psp")]
#[path = "adhoc/abi.rs"]
mod abi;
#[cfg(not(target_os = "psp"))]
use psp::sys as abi;

#[path = "adhoc/link.rs"]
pub mod link;
#[path = "adhoc/peers.rs"]
pub mod peers;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Endpoint {
    pub mac: [u8; 6],
    pub port: u16,
}

pub const PORT: u16 = 27313;
const PRODUCT: [u8; 9] = *b"HBMP00001";
const MAX_ROOMS: usize = 16;
const TIMEOUT_MS: u32 = 10_000;
#[cfg(target_os = "psp")]
const _: [(); 28] = [(); size_of::<Scan>()];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    Busy,
    WlanOff,
    Sdk(&'static str, i32),
    ControlFailed,
    LinkLost,
    Timeout,
    BadScan,
    BadPeers,
    InvalidSelection,
    InvalidPeer,
    Protocol(halo_net::lobby::protocol::Error),
    Closed,
}
type Result<T> = core::result::Result<T, Error>;

fn checked(stage: &'static str, rc: i32) -> Result<i32> {
    if rc < 0 { Err(Error::Sdk(stage, rc)) } else { Ok(rc) }
}

fn wlan() -> Result<()> {
    match checked("WLAN", unsafe { sys::sceWlanGetSwitchState() })? {
        0 => Err(Error::WlanOff),
        _ => Ok(()),
    }
}

pub use halo_net::discovery::Stage as Phase;

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Room {
    pub name: [u8; 8],
    pub channel: i32,
    pub bssid: [u8; 6],
}

pub fn group_name(code: u32) -> [u8; 8] {
    let mut name = *b"HP000000";
    for (i, digit) in name[2..].iter_mut().rev().enumerate() {
        *digit = b"0123456789ABCDEF"[((code >> (4 * i)) & 15) as usize];
    }
    name
}

// Never give the firmware a pointer into a movable or dropped session. The
// high bits are an opaque callback cookie, the low bits a sticky event.
// A delayed scan must never overwrite a disconnect or affect a later owner.
const SCANNED: u32 = 1;
const LOST: u32 = 2;
const FAILED: u32 = 3;
const FLAGS: u32 = 3;
static GENERATION: AtomicU32 = AtomicU32::new(0);
static CONTROL: AtomicU32 = AtomicU32::new(0);

#[cfg(target_os = "psp")]
fn trace_mp(truncate: bool, msg: &str) {
    use psp::sys::IoOpenFlags;
    let flags = if truncate {
        IoOpenFlags::WR_ONLY | IoOpenFlags::CREAT | IoOpenFlags::TRUNC
    } else {
        IoOpenFlags::WR_ONLY | IoOpenFlags::CREAT | IoOpenFlags::APPEND
    };
    unsafe {
        let fd = sys::sceIoOpen(b"ms0:/PSP/GAME/HALO/mp_trace.txt\0".as_ptr(), flags, 0o777);
        if fd.0 >= 0 {
            let _ = sys::sceIoWrite(fd, msg.as_ptr() as *const c_void, msg.len());
            let _ = sys::sceIoWrite(fd, b"\n".as_ptr() as *const c_void, 1);
            let _ = sys::sceIoClose(fd);
        }
    }
}

#[cfg(target_os = "psp")]
fn trace_mp_rc(stage: &str, rc: i32) {
    use core::fmt::Write;
    let mut buf = halo_prof::StackBuf::<96>::new();
    let _ = write!(buf, "{stage} rc=0x{:08x} ({rc})", rc as u32);
    trace_mp(false, buf.as_str());
}

#[cfg(not(target_os = "psp"))]
fn trace_mp(_truncate: bool, _msg: &str) {}

#[cfg(not(target_os = "psp"))]
fn trace_mp_rc(_stage: &str, _rc: i32) {}

unsafe extern "C" fn on_control(event: i32, error: i32, arg: *mut c_void) {
    // Pure integer/atomic callback: never touch COP1/FPU registers on a firmware
    // or plugin-owned SceNetAdhocctl thread (can fault on real PSP hardware).
    let cookie = arg as usize as u32;
    let signal = match event {
        _ if error != 0 => FAILED,
        0 => FAILED,
        2 => LOST,
        3 => SCANNED,
        _ => return, // GetState confirms connection before we bind PDP.
    };
    let _ = CONTROL.try_update(Ordering::AcqRel, Ordering::Acquire, |old| {
        (old & !FLAGS == cookie && old & FLAGS < signal).then_some(cookie | signal)
    });
}

#[derive(Default)]
struct Stack {
    cookie: u32,
    common: bool,
    module: bool,
    net: bool,
    adhoc: bool,
    control: bool,
    handler: Option<i32>,
    active: bool,
    socket: Option<i32>,
    local_mac: [u8; 6],
}

impl Stack {
    fn open() -> Result<Self> {
        #[cfg(target_os = "psp")]
        {
            use core::fmt::Write;
            let (free_kb, max_kb) = crate::memory::BootMemory::kernel_free_kb();
            let mut buf = halo_prof::StackBuf::<96>::new();
            let _ = write!(buf, "open start free_kb={free_kb} max_kb={max_kb}");
            trace_mp(true, buf.as_str());
        }
        wlan()?;
        trace_mp(false, "wlan ok");
        let cookie = loop {
            let id = GENERATION.fetch_add(4, Ordering::Relaxed).wrapping_add(4);
            if id != 0 { break id; }
        };
        CONTROL.compare_exchange(0, cookie, Ordering::AcqRel, Ordering::Acquire)
            .map_err(|_| Error::Busy)?;
        let mut stack = Self { cookie, ..Self::default() };
        let mut product = sys::SceNetAdhocctlAdhocId {
            unknown: 0, adhoc_id: PRODUCT, unk: [0; 3],
        };
        unsafe {
            trace_mp(false, "load common...");
            let rc = sys::sceUtilityLoadNetModule(NetModule::NetCommon);
            trace_mp_rc("load common", rc);
            checked("common", rc)?;
            stack.common = true;

            trace_mp(false, "load adhoc...");
            let rc = sys::sceUtilityLoadNetModule(NetModule::NetAdhoc);
            trace_mp_rc("load adhoc", rc);
            checked("module", rc)?;
            stack.module = true;

            trace_mp(false, "sceNetInit...");
            let rc = abi::sceNetInit(128 * 1024, 42, 4096, 42, 4096);
            trace_mp_rc("sceNetInit", rc);
            checked("net", rc)?;
            stack.net = true;

            trace_mp(false, "sceNetAdhocInit...");
            let rc = sys::sceNetAdhocInit();
            trace_mp_rc("sceNetAdhocInit", rc);
            checked("adhoc", rc)?;
            stack.adhoc = true;

            trace_mp(false, "sceNetAdhocctlInit...");
            let rc = sys::sceNetAdhocctlInit(0x4000, 0x30, &mut product);
            trace_mp_rc("sceNetAdhocctlInit", rc);
            checked("control", rc)?;
            stack.control = true;

            trace_mp(false, "sceNetAdhocctlAddHandler...");
            let rc = sys::sceNetAdhocctlAddHandler(
                Some(on_control), cookie as usize as *mut c_void,
            );
            trace_mp_rc("sceNetAdhocctlAddHandler", rc);
            stack.handler = Some(checked("handler", rc)?);
        }
        trace_mp(false, "open ok");
        Ok(stack)
    }

    fn bind(&mut self) -> Result<()> {
        let mut mac = self.local_mac;
        trace_mp(false, "sceNetAdhocPdpCreate...");
        let rc = unsafe { sys::sceNetAdhocPdpCreate(mac.as_mut_ptr(), PORT, 8192, 0) };
        trace_mp_rc("sceNetAdhocPdpCreate", rc);
        self.socket = Some(checked("PDP", rc)?);
        Ok(())
    }

    fn event(&self) -> Result<u32> {
        wlan()?;
        match CONTROL.load(Ordering::Acquire) & FLAGS {
            FAILED => Err(Error::ControlFailed),
            LOST => Err(Error::LinkLost),
            event => Ok(event),
        }
    }
}

impl Drop for Stack {
    fn drop(&mut self) {
        if self.cookie == 0 { return; }
        trace_mp(false, "stack drop");
        // Attempt all releases even when the switch has already been turned off.
        unsafe {
            if let Some(id) = self.socket {
                trace_mp(false, "drop pdp");
                sys::sceNetAdhocPdpDelete(id, 0);
            }
            if self.active {
                trace_mp(false, "drop disconnect");
                sys::sceNetAdhocctlDisconnect();
            }
            if let Some(id) = self.handler {
                trace_mp(false, "drop del_handler");
                sys::sceNetAdhocctlDelHandler(id);
            }
            if self.control {
                trace_mp(false, "drop adhocctl_term");
                sys::sceNetAdhocctlTerm();
            }
            if self.adhoc {
                trace_mp(false, "drop adhoc_term");
                sys::sceNetAdhocTerm();
            }
            if self.net {
                trace_mp(false, "drop net_term");
                sys::sceNetTerm();
            }
            if self.module {
                trace_mp(false, "drop unload_adhoc");
                sys::sceUtilityUnloadNetModule(NetModule::NetAdhoc);
            }
            if self.common {
                trace_mp(false, "drop unload_common");
                sys::sceUtilityUnloadNetModule(NetModule::NetCommon);
            }
        }
        CONTROL.store(0, Ordering::Release);
        trace_mp(false, "drop done");
    }
}

pub struct Radio {
    stack: Option<Stack>,
    phase: Phase,
    since: u32,
    rooms: [Room; MAX_ROOMS],
    count: usize,
}

impl Radio {
    pub fn host(code: u32, now_ms: u32) -> Result<Self> {
        let mut stack = Stack::open()?;
        let mut name = [0; 9];
        name[..8].copy_from_slice(&group_name(code));
        trace_mp(false, "sceNetAdhocctlCreate...");
        let rc = unsafe { sys::sceNetAdhocctlCreate(name.as_ptr()) };
        trace_mp_rc("sceNetAdhocctlCreate", rc);
        checked("create", rc)?;
        stack.active = true;
        Ok(Self::new(stack, Phase::Connecting, now_ms))
    }

    pub fn scan(now_ms: u32) -> Result<Self> {
        let mut stack = Stack::open()?;
        trace_mp(false, "sceNetAdhocctlScan...");
        let rc = unsafe { sys::sceNetAdhocctlScan() };
        trace_mp_rc("sceNetAdhocctlScan", rc);
        checked("scan", rc)?;
        stack.active = true;
        Ok(Self::new(stack, Phase::Scanning, now_ms))
    }

    fn new(stack: Stack, phase: Phase, since: u32) -> Self {
        Self { stack: Some(stack), phase, since, rooms: [Room::default(); MAX_ROOMS], count: 0 }
    }

    pub fn rooms(&self) -> &[Room] {
        &self.rooms[..self.count]
    }

    // A stale index must never fall back to joining or creating another room.
    pub fn join(&mut self, index: usize, now_ms: u32) -> Result<()> {
        let room = *self.rooms().get(index).ok_or(Error::InvalidSelection)?;
        let mut scan = Scan {
            next: ptr::null_mut(), name: room.name, channel: room.channel,
            bssid: room.bssid, unknown: [0; 2], unknown2: 0,
        };
        let stack = self.stack.as_mut().ok_or(Error::Closed)?;
        let result = stack.event().and_then(|_| {
            trace_mp(false, "sceNetAdhocctlJoin...");
            let rc = unsafe { sys::sceNetAdhocctlJoin(&mut scan) };
            trace_mp_rc("sceNetAdhocctlJoin", rc);
            checked("join", rc)
        });
        self.count = 0;
        if let Err(error) = result {
            self.stack = None;
            return Err(error);
        }
        stack.active = true;
        self.phase = Phase::Connecting;
        self.since = now_ms;
        Ok(())
    }

    /// Call once per menu frame with a wrapping monotonic millisecond clock.
    /// A fatal error releases the stack even if the menu retains this object.
    pub fn poll(&mut self, now_ms: u32) -> Result<Phase> {
        let result = self.advance(now_ms);
        if result.is_err() {
            self.count = 0;
            self.stack = None;
        }
        result
    }

    fn advance(&mut self, now_ms: u32) -> Result<Phase> {
        let stack = self.stack.as_mut().ok_or(Error::Closed)?;
        let event = stack.event()?;
        let expired = now_ms.wrapping_sub(self.since) >= TIMEOUT_MS;
        match self.phase {
            Phase::Scanning if event == SCANNED => {
                stack.active = false;
                self.count = read_rooms(&mut self.rooms)?;
                self.phase = Phase::Rooms;
            }
            Phase::Scanning if expired => return Err(Error::Timeout),
            Phase::Scanning | Phase::Rooms => {}
            Phase::Connecting | Phase::Connected => {
                let mut state = 0;
                checked("state", unsafe { sys::sceNetAdhocctlGetState(&mut state) })?;
                if self.phase == Phase::Connected {
                    if state != 1 { return Err(Error::LinkLost); }
                } else if state == 1 {
                    // Sony PSP firmware requires an 8-byte output buffer for sceWlanGetEtherAddr.
                    let mut mac8 = [0u8; 8];
                    trace_mp(false, "sceWlanGetEtherAddr...");
                    let rc = unsafe { sys::sceWlanGetEtherAddr(mac8.as_mut_ptr()) };
                    trace_mp_rc("sceWlanGetEtherAddr", rc);
                    checked("MAC", rc)?;
                    stack.local_mac.copy_from_slice(&mac8[..6]);
                    stack.bind()?;
                    self.phase = Phase::Connected;
                    trace_mp(false, "connected ok");
                } else if expired {
                    return Err(Error::Timeout);
                }
            }
        }
        Ok(self.phase)
    }
}

fn read_rooms(out: &mut [Room; MAX_ROOMS]) -> Result<usize> {
    let empty = Scan {
        next: ptr::null_mut(), name: [0; 8], channel: 0, bssid: [0; 6],
        unknown: [0; 2], unknown2: 0,
    };
    let mut entries = [empty; MAX_ROOMS];
    let stride = size_of::<Scan>();
    let mut bytes = (stride * entries.len()) as i32;
    checked("results", unsafe {
        sys::sceNetAdhocctlGetScanInfo(&mut bytes, entries.as_mut_ptr().cast())
    })?;
    if bytes < 0 || bytes as usize % stride != 0 || bytes as usize / stride > entries.len() {
        return Err(Error::BadScan);
    }
    let entries = &entries[..bytes as usize / stride];
    let mut count = 0;
    let mut index = 0;
    for _ in 0..entries.len() {
        let entry = entries.get(index).ok_or(Error::BadScan)?;
        if entry.unknown2 == 0 && entry.name.starts_with(b"HP")
            && entry.name[2..].iter().all(|c| c.is_ascii_digit() || (b'A'..=b'F').contains(c))
        {
            let room = Room { name: entry.name, channel: entry.channel, bssid: entry.bssid };
            if !out[..count].contains(&room) {
                out[count] = room;
                count += 1;
            }
        }
        if entry.next.is_null() { return Ok(count); }
        // Validate the link as an offset. Never dereference a firmware pointer
        // or let one escape this stack frame. The iteration bound rejects cycles.
        let offset = (entry.next as usize).wrapping_sub(entries.as_ptr() as usize);
        if offset % stride != 0 { return Err(Error::BadScan); }
        index = offset / stride;
    }
    if entries.is_empty() { Ok(0) } else { Err(Error::BadScan) }
}
