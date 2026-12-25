//! Exercise the game's actual lifecycle against a recording SDK double.
//! No PSP libraries, radio, sockets or emulator profiles are touched.
extern crate self as psp;
#[path = "../../halo-psp/src/adhoc.rs"]
mod adhoc;
#[path = "../../halo-psp/src/mp_content.rs"]
mod mp_content;
#[path = "../../halo-psp/src/mp_backend.rs"]
mod mp_backend;
#[path = "../../halo-psp/src/inet/policy.rs"]
mod inet_policy;
#[path = "../../halo-psp/src/paths.rs"]
mod paths;

#[test]
fn category_lite_and_ef0_path_resolution() {
    // Standard install
    assert_eq!(
        paths::parse_app_dir(b"ms0:/PSP/GAME/HALO/EBOOT.PBP\0"),
        Some(&b"ms0:/PSP/GAME/HALO/"[..])
    );
    // CategoryLite subfolder
    assert_eq!(
        paths::parse_app_dir(b"ms0:/PSP/GAME/CAT_FPS/HALO/EBOOT.PBP\0"),
        Some(&b"ms0:/PSP/GAME/CAT_FPS/HALO/"[..])
    );
    // Deep / long CategoryLite subfolder
    assert_eq!(
        paths::parse_app_dir(b"ms0:/PSP/GAME/CAT_Homebrew_Shooters/HaloCE_Beta/EBOOT.PBP\0"),
        Some(&b"ms0:/PSP/GAME/CAT_Homebrew_Shooters/HaloCE_Beta/"[..])
    );
    // PSP Go internal storage (ef0:) + CategoryLite
    assert_eq!(
        paths::parse_app_dir(b"ef0:/PSP/GAME/CAT_Games/HALO/EBOOT.PBP\0"),
        Some(&b"ef0:/PSP/GAME/CAT_Games/HALO/"[..])
    );
    // Invalid / empty argv[0] returns None (caller keeps default ms0:/PSP/GAME/HALO/)
    assert_eq!(paths::parse_app_dir(b""), None);
    assert_eq!(paths::parse_app_dir(b"EBOOT.PBP\0"), None);
    assert_eq!(paths::parse_app_dir(b"/no/device/EBOOT.PBP\0"), None);

    // Relative vs already-prefixed paths
    let mut buf = [0u8; paths::PATH_BUF_LEN];
    assert_eq!(
        paths::app_path("packs/ui/ui.hpak", &mut buf),
        b"ms0:/PSP/GAME/HALO/packs/ui/ui.hpak\0"
    );
    assert_eq!(
        paths::resolve_z(b"packs/bloodgulch/bsp0.hpak\0", &mut buf),
        b"ms0:/PSP/GAME/HALO/packs/bloodgulch/bsp0.hpak\0"
    );
    assert_eq!(
        paths::resolve_z(b"ef0:/PSP/GAME/CAT_FPS/HALO/packs/a10/bsp0.hpak\0", &mut buf),
        b"ef0:/PSP/GAME/CAT_FPS/HALO/packs/a10/bsp0.hpak\0"
    );
    assert_eq!(
        paths::app_dir_str(&["packs/", "beavercreek"], &mut buf),
        "ms0:/PSP/GAME/HALO/packs/beavercreek"
    );
}

#[test]
fn inet_errors_point_to_the_failing_operation() {
    use halo_menu::lobby::network::Backend;
    use mp_backend::Platform;
    assert_eq!(Platform::explain(Error::Sdk("UDP receive", 111)), "E408: PORT REFUSED - CHECK SERVER");
    assert_eq!(Platform::explain(Error::Sdk("UDP send", 117)), "E409: SERVER UNREACHABLE - CHECK WI-FI");
    assert_eq!(Platform::explain(Error::Sdk("UDP send", 118)), "E410: NO ROUTE - CHECK WI-FI");
    assert!(Platform::explain(Error::Sdk("UDP send", 22)).starts_with("E411: UDP SEND"));
    assert!(Platform::explain(Error::Sdk("UDP receive", 22)).starts_with("E411: UDP RECEIVE"));
    assert_eq!(Platform::explain(Error::Sdk("PDP send", 22)), "E412: LOBBY CONNECTION FAILED");
}

#[path = "mp06/card.rs"]
mod card;
use card::build_mission_path;
#[path = "mp06/menu.rs"]
mod menu;

use adhoc::{group_name, Error, Phase, Radio, Room};
use adhoc::Endpoint;
use std::{cell::RefCell, ffi::c_void, mem::size_of, ptr, sync::{Mutex, MutexGuard}};
use std::collections::VecDeque;

type Callback = unsafe extern "C" fn(i32, i32, *mut c_void);
#[derive(Clone, Copy)]
struct Handler(Callback, *mut c_void);
impl Handler {
    fn fire(self, event: i32, error: i32) { unsafe { (self.0)(event, error, self.1) } }
}

#[derive(Default)]
struct Device {
    calls: Vec<&'static str>,
    fail: Option<&'static str>,
    off: bool,
    state: i32,
    handler: Option<Handler>,
    name: [u8; 9],
    found: Vec<(Room, i32)>,
    selected: Option<Room>,
    malformed: u8,
    rx: VecDeque<(Endpoint, Vec<u8>)>,
    tx: Vec<(Endpoint, Vec<u8>)>,
    blocked: bool,
    reported_len: Option<i32>,
    peers: Vec<([u8; 6], &'static [u8], u64)>,
    peer_fault: u8,
}

const NOW_US: u64 = (1 << 33) + 1234;
thread_local! { static DEVICE: RefCell<Device> = RefCell::default(); }
fn device<T>(f: impl FnOnce(&mut Device) -> T) -> T {
    DEVICE.with(|d| f(&mut d.borrow_mut()))
}

// Like the PSP, this process has one adhocctl instance.
fn setup() -> MutexGuard<'static, ()> {
    static LOCK: Mutex<()> = Mutex::new(());
    let guard = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    device(|d| *d = Device { peers: vec![([8; 6], b"REMOTE", NOW_US)], ..Device::default() });
    guard
}

fn handler() -> Handler { device(|d| d.handler.unwrap()) }
fn calls() -> Vec<&'static str> { device(|d| std::mem::take(&mut d.calls)) }

#[allow(non_snake_case)]
mod sys {
    use super::*;
    pub use super::card::sys::*;
    pub unsafe fn sceKernelGetSystemTimeWide() -> i64 { NOW_US as i64 }
    pub unsafe fn sceNetAdhocctlGetPeerList(len: *mut i32, buf: *mut c_void) -> i32 {
        device(|d| {
            let n = d.peers.len().min(*len as usize / 152);
            let records = std::slice::from_raw_parts_mut(buf.cast::<u8>(), n * 152);
            for (i, (mac, name, last)) in d.peers.iter().take(n).enumerate() {
                let row = &mut records[i * 152..][..152];
                if i + 1 < n {
                    let next = (buf as u32).wrapping_add(((i + 1) * 152) as u32);
                    row[..4].copy_from_slice(&next.to_le_bytes());
                }
                row[4..4 + name.len()].copy_from_slice(name);
                row[132..138].copy_from_slice(mac);
                row[144..].copy_from_slice(&last.to_le_bytes());
            }
            *len = (n * 152) as i32;
            match d.peer_fault {
                1 => *len = 148,
                2 => records[..4].copy_from_slice(&(buf as u32).to_le_bytes()),
                3 => records[..4].copy_from_slice(&(buf as u32).wrapping_add(1).to_le_bytes()),
                4 => records[..4].fill(0),
                _ => {}
            }
        });
        record("peers")
    }

    pub enum NetModule { NetCommon, NetAdhoc }
    pub struct SceNetAdhocctlAdhocId {
        pub unknown: i32, pub adhoc_id: [u8; 9], pub unk: [u8; 3],
    }
    #[repr(C)]
    #[derive(Clone, Copy)]
    pub struct SceNetAdhocctlScanInfo {
        pub next: *mut Self, pub channel: i32, pub name: [u8; 8],
        pub bssid: [u8; 6], pub unknown: [u8; 2], pub unknown2: i32,
    }

    fn record(stage: &'static str) -> i32 {
        device(|d| {
            d.calls.push(stage);
            if d.fail == Some(stage) { -91 } else { 0 }
        })
    }

    pub unsafe fn sceWlanGetSwitchState() -> i32 { device(|d| i32::from(!d.off)) }
    pub unsafe fn sceUtilityLoadNetModule(module: NetModule) -> i32 {
        record(match module { NetModule::NetCommon => "common", NetModule::NetAdhoc => "module" })
    }
    pub unsafe fn sceNetInit(pool: i32, a: i32, b: i32, c: i32, d: i32) -> i32 {
        assert_eq!((pool, a, b, c, d), (131072, 42, 4096, 42, 4096));
        record("net")
    }
    pub unsafe fn sceNetAdhocInit() -> i32 { record("adhoc") }
    pub unsafe fn sceNetAdhocctlInit(_: i32, _: i32, id: *mut SceNetAdhocctlAdhocId) -> i32 {
        assert_eq!(((*id).unknown, (*id).adhoc_id, (*id).unk), (0, *b"HBMP00001", [0; 3]));
        record("control")
    }
    pub unsafe fn sceNetAdhocctlAddHandler(cb: Option<Callback>, arg: *mut c_void) -> i32 {
        device(|d| d.handler = Some(Handler(cb.unwrap(), arg)));
        record("handler") // zero is a valid handler ID
    }
    pub unsafe fn sceNetAdhocctlCreate(name: *const u8) -> i32 {
        device(|d| d.name.copy_from_slice(std::slice::from_raw_parts(name, 9)));
        record("create")
    }
    pub unsafe fn sceNetAdhocctlScan() -> i32 { record("scan") }
    pub unsafe fn sceNetAdhocctlGetScanInfo(bytes: *mut i32, buf: *mut c_void) -> i32 {
        let stride = size_of::<SceNetAdhocctlScanInfo>();
        let first = buf.cast::<SceNetAdhocctlScanInfo>();
        device(|d| {
            let count = d.found.len().min(*bytes as usize / stride);
            for (i, &(room, mode)) in d.found.iter().take(count).enumerate() {
                let next = if i + 1 == count { ptr::null_mut() } else { first.add(i + 1) };
                first.add(i).write(SceNetAdhocctlScanInfo {
                    next, name: room.name, channel: room.channel,
                    bssid: room.bssid, unknown: [0; 2], unknown2: mode,
                });
            }
            *bytes = (stride * count) as i32;
            match d.malformed {
                1 => *bytes = -1,
                2 => *bytes += 1,
                3 => *bytes = (stride * 17) as i32,
                4 => (*first).next = first,
                5 => (*first).next = first.wrapping_add(23),
                _ => {}
            }
        });
        record("results")
    }
    pub unsafe fn sceNetAdhocctlJoin(entry: *mut SceNetAdhocctlScanInfo) -> i32 {
        let scan = *entry;
        assert!(scan.next.is_null());
        assert_eq!(scan.unknown2, 0);
        device(|d| d.selected = Some(Room {
            name: scan.name, channel: scan.channel, bssid: scan.bssid,
        }));
        record("join")
    }
    pub unsafe fn sceNetAdhocctlGetState(state: *mut i32) -> i32 {
        *state = device(|d| d.state);
        record("state")
    }
    pub unsafe fn sceWlanGetEtherAddr(mac: *mut u8) -> i32 {
        ptr::write_bytes(mac, 4, 6);
        record("MAC")
    }
    pub unsafe fn sceNetAdhocPdpCreate(mac: *mut u8, port: u16, size: u32, flag: i32) -> i32 {
        assert_eq!(std::slice::from_raw_parts(mac, 6), &[4; 6]);
        assert_eq!((port, size, flag), (27313, 8192, 0));
        match record("PDP") { 0 => 7, err => err }
    }
    const WOULD_BLOCK: i32 = 0x80410709u32 as i32;

    pub unsafe fn sceNetAdhocPdpSend(id: i32, mac: *mut u8, port: u16, data: *mut c_void,
                                    len: u32, timeout: u32, nonblock: i32) -> i32 {
        assert_eq!((id, timeout, nonblock), (7, 0, 1));
        let rc = record("send");
        if rc < 0 { return rc; }
        device(|d| {
            if d.blocked { return WOULD_BLOCK; }
            let dst = Endpoint { mac: mac.cast::<[u8; 6]>().read(), port };
            d.tx.push((dst, std::slice::from_raw_parts(data.cast(), len as usize).to_vec()));
            0
        })
    }
    pub unsafe fn sceNetAdhocPdpRecv(id: i32, mac: *mut u8, port: *mut u16, data: *mut c_void,
                                    len: *mut c_void, timeout: u32, nonblock: i32) -> i32 {
        assert_eq!((id, timeout, nonblock), (7, 0, 1));
        let rc = record("recv");
        if rc < 0 { return rc; }
        device(|d| {
            let Some((source, bytes)) = d.rx.front() else { return WOULD_BLOCK };
            mac.cast::<[u8; 6]>().write(source.mac);
            *port = source.port;
            let capacity = len.cast::<i32>().read();
            assert_eq!(capacity, halo_net::transport::RECEIVE_CAP as i32);
            len.cast::<i32>().write(d.reported_len.take().unwrap_or(bytes.len() as i32));
            if bytes.len() > capacity as usize { return 0x80400706u32 as i32; }
            ptr::copy_nonoverlapping(bytes.as_ptr(), data.cast(), bytes.len());
            d.rx.pop_front();
            0
        })
    }
    pub unsafe fn sceNetAdhocPdpDelete(id: i32, flag: i32) -> i32 {
        assert_eq!((id, flag), (7, 0));
        let rc = record("-PDP");
        if rc == 0 { device(|d| d.rx.clear()); }
        rc
    }
    pub unsafe fn sceNetAdhocctlDisconnect() -> i32 { record("-group") }
    pub unsafe fn sceNetAdhocctlDelHandler(id: i32) -> i32 {
        assert_eq!(id, 0);
        record("-handler")
    }
    pub unsafe fn sceNetAdhocctlTerm() -> i32 { record("-control") }
    pub unsafe fn sceNetAdhocTerm() -> i32 { record("-adhoc") }
    pub unsafe fn sceNetTerm() -> i32 { record("-net") }
    pub unsafe fn sceUtilityUnloadNetModule(module: NetModule) -> i32 {
        record(match module { NetModule::NetCommon => "-common", NetModule::NetAdhoc => "-module" })
    }
}

#[path = "mp06/transport.rs"]
mod transport;

const CLEAN: [&str; 8] = [
    "-PDP", "-group", "-handler", "-control", "-adhoc", "-net", "-module", "-common",
];
const FIRST: Room = Room { name: *b"HP123ABC", channel: 6, bssid: [4; 6] };
const SECOND: Room = Room { name: *b"HP123ABC", channel: 11, bssid: [8; 6] };

#[test]
fn mp06_host_waits_for_connected_opens_once_and_cleans_up_even_if_delete_fails() {
    let _guard = setup();
    assert_eq!(group_name(0), *b"HP000000");
    let mut radio = Radio::host(0xff123abc, 100).unwrap();
    assert_eq!(device(|d| d.name), *b"HP123ABC\0");
    assert_eq!(Radio::scan(100).err(), Some(Error::Busy));
    assert_eq!(radio.poll(101), Ok(Phase::Connecting));
    assert!(!calls().contains(&"PDP"));
    device(|d| d.state = 1);
    assert_eq!(radio.poll(103), Ok(Phase::Connected));
    assert_eq!(radio.poll(20_000), Ok(Phase::Connected));
    assert_eq!(calls(), ["state", "MAC", "PDP", "state"]);
    device(|d| d.fail = Some("-PDP"));
    drop(radio);
    assert_eq!(calls(), CLEAN);
}

#[test]
fn mp06_scan_waits_for_event_filters_rooms_and_joins_exact_selected_entry() {
    let _guard = setup();
    device(|d| d.found = vec![
        (Room { name: *b"LINKCHK\0", ..FIRST }, 0), (FIRST, 0), (FIRST, 0),
        (Room { name: *b"HPaB!*01", ..FIRST }, 0), (Room { name: *b"HP000001", ..FIRST }, 1),
        (SECOND, 0),
    ]);
    let mut radio = Radio::scan(0).unwrap();
    assert_eq!(radio.poll(1), Ok(Phase::Scanning));
    assert!(!calls().contains(&"results"));
    handler().fire(3, 0);
    assert_eq!(radio.poll(2), Ok(Phase::Rooms));
    assert_eq!(radio.rooms(), &[FIRST, SECOND]);
    assert_eq!(radio.join(2, 3), Err(Error::InvalidSelection));
    assert_eq!(radio.poll(30_000), Ok(Phase::Rooms));
    radio.join(1, 30_001).unwrap();
    assert!(radio.rooms().is_empty());
    assert_eq!(radio.join(0, 30_002), Err(Error::InvalidSelection));
    assert_eq!(device(|d| d.selected), Some(SECOND));
    assert_eq!(radio.poll(30_003), Ok(Phase::Connecting));
    device(|d| d.state = 1);
    assert_eq!(radio.poll(30_010), Ok(Phase::Connected));
    assert_eq!(calls(), ["results", "join", "state", "state", "MAC", "PDP"]);
    device(|d| d.state = 0);
    assert_eq!(radio.poll(30_011), Err(Error::LinkLost));
    assert!(calls().ends_with(&CLEAN));
}

#[test]
fn mp06_cancel_scan_then_retry_ignores_prior_callbacks_and_accepts_empty_list() {
    let _guard = setup();
    let radio = Radio::scan(0).unwrap();
    let stale = handler();
    drop(radio);
    assert!(calls().ends_with(&CLEAN[1..]));
    let mut radio = Radio::scan(50).unwrap();
    stale.fire(3, 0);
    stale.fire(0, -1);
    assert_eq!(radio.poll(51), Ok(Phase::Scanning));
    handler().fire(3, 0);
    assert_eq!(radio.poll(52), Ok(Phase::Rooms));
    assert!(radio.rooms().is_empty());
    drop(radio);
    assert!(calls().ends_with(&CLEAN[2..]));
}

#[test]
fn mp06_partial_initialization_unwinds_exactly_acquired_layers() {
    let _guard = setup();
    let init = ["common", "module", "net", "adhoc", "control", "handler", "create"];
    for (i, &failure) in init.iter().enumerate() {
        device(|d| d.fail = Some(failure));
        assert_eq!(Radio::host(0, 0).err(), Some(Error::Sdk(failure, -91)));
        let mut expected = init[..=i].to_vec();
        expected.extend_from_slice(&CLEAN[8 - i..]);
        assert_eq!(calls(), expected);
    }
    device(|d| d.fail = Some("scan"));
    assert_eq!(Radio::scan(0).err(), Some(Error::Sdk("scan", -91)));
    assert!(calls().ends_with(&CLEAN[2..]));
    device(|d| d.fail = None);
    drop(Radio::host(10, 0).unwrap());
}

#[test]
fn mp06_scan_and_join_failures_are_terminal_and_release_control() {
    let _guard = setup();
    for failure in ["results", "join", "state", "MAC", "PDP"] {
        device(|d| {
            d.found = vec![(FIRST, 0)];
            d.state = 1;
            d.fail = Some(failure);
        });
        let mut radio = Radio::scan(0).unwrap();
        handler().fire(3, 0);
        let result = radio.poll(1).and_then(|_| radio.join(0, 2)).and_then(|_| radio.poll(3));
        assert_eq!(result, Err(Error::Sdk(failure, -91)));
        assert!(radio.rooms().is_empty());
        assert_eq!(radio.poll(4), Err(Error::Closed));
        let log = calls();
        let skip = if matches!(failure, "results" | "join") { 2 } else { 1 };
        assert_eq!(&log[log.iter().position(|&s| s == failure).unwrap() + 1..], &CLEAN[skip..]);
        drop(radio);
        assert!(calls().is_empty());
    }
}

#[test]
fn mp06_wlan_off_timeouts_across_clock_wrap_and_async_errors_allow_retry() {
    let _guard = setup();
    device(|d| d.off = true);
    assert_eq!(Radio::scan(0).err(), Some(Error::WlanOff));
    assert!(calls().is_empty());
    device(|d| d.off = false);
    for scan in [true, false] {
        let start = u32::MAX - 400;
        let mut radio = if scan { Radio::scan(start) } else { Radio::host(1, start) }.unwrap();
        assert!(radio.poll(start.wrapping_add(9999)).is_ok());
        assert_eq!(radio.poll(start.wrapping_add(10_000)), Err(Error::Timeout));
        assert!(calls().ends_with(&CLEAN[1..]));
    }
    let mut radio = Radio::scan(0).unwrap();
    handler().fire(0, -1);
    handler().fire(3, 0);
    assert_eq!(radio.poll(1), Err(Error::ControlFailed));
    let mut next = Radio::host(1, 2).unwrap();
    handler().fire(2, 0);
    assert_eq!(next.poll(3), Err(Error::LinkLost));
    let mut next = Radio::host(2, 4).unwrap();
    device(|d| d.off = true);
    assert_eq!(next.poll(5), Err(Error::WlanOff));
    assert!(calls().ends_with(&CLEAN[1..]));
}

#[test]
fn mp06_scan_rejects_invalid_byte_counts_cycles_and_out_of_bounds_links() {
    let _guard = setup();
    for malformed in 1..=5 {
        device(|d| {
            d.found = vec![(FIRST, 0)];
            d.malformed = malformed;
        });
        let mut radio = Radio::scan(0).unwrap();
        handler().fire(3, 0);
        assert_eq!(radio.poll(1), Err(Error::BadScan));
        assert!(radio.rooms().is_empty());
    }
}

#[test]
fn mp06_cancel_during_join_of_last_visible_room_then_host_again() {
    let _guard = setup();
    device(|d| d.found = (0..20).map(|code| {
        (Room { name: group_name(code), ..FIRST }, 0)
    }).collect());
    let mut radio = Radio::scan(0).unwrap();
    handler().fire(3, 0);
    assert_eq!(radio.poll(50), Ok(Phase::Rooms));
    assert_eq!(radio.rooms().len(), 16);
    assert_eq!(radio.join(16, 51), Err(Error::InvalidSelection));
    radio.join(15, 52).unwrap();
    assert_eq!(device(|d| d.selected.unwrap().name), *b"HP00000F");
    assert_eq!(radio.poll(53), Ok(Phase::Connecting));
    calls();
    drop(radio);
    assert_eq!(calls(), CLEAN[1..]);
    let mut host = Radio::host(0xaa, 60).unwrap();
    device(|d| d.state = 1);
    assert_eq!(host.poll(61), Ok(Phase::Connected));
}
