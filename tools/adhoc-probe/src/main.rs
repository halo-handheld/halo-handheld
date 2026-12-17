#![no_std]
#![no_main]
#![feature(asm_experimental_arch)]

#[path = "../../../crates/halo-psp/src/adhoc/abi.rs"]
mod abi;

use adhoc_probe::{Link, Mac, BROADCAST, PORT};
use psp::{dprintln, sys::{self, NetModule}};
psp::module!("linkcheck", 1, 0);

type Result<T> = core::result::Result<T, (&'static str, i32)>;
const WOULD_BLOCK: i32 = 0x80410709u32 as i32;
const CROSS: u32 = 0x4000;
const CIRCLE: u32 = 0x2000;

fn checked(stage: &'static str, value: i32) -> Result<i32> {
    if value < 0 { Err((stage, value)) } else { Ok(value) }
}

fn now() -> u32 {
    unsafe { sys::sceKernelGetSystemTimeLow() }
}

fn buttons() -> u32 {
    let mut pad = sys::SceCtrlData::default();
    unsafe {
        sys::scePowerTick(sys::PowerTick::All);
        sys::sceCtrlReadBufferPositive(&mut pad, 1);
        sys::sceDisplayWaitVblankStart();
    }
    pad.buttons.bits()
}

// Each bit of state is set only after its matching initialization succeeds.
// Closing a partial connection must leave the next X press usable.
#[derive(Default)]
struct Network {
    common: bool,
    module: bool,
    net: bool,
    adhoc: bool,
    control: bool,
    group: bool,
    socket: Option<i32>,
}

impl Drop for Network {
    fn drop(&mut self) {
        unsafe {
            if let Some(id) = self.socket { sys::sceNetAdhocPdpDelete(id, 0); }
            if self.group { sys::sceNetAdhocctlDisconnect(); }
            if self.control { sys::sceNetAdhocctlTerm(); }
            if self.adhoc { sys::sceNetAdhocTerm(); }
            if self.net { sys::sceNetTerm(); }
            if self.module { sys::sceUtilityUnloadNetModule(NetModule::NetAdhoc); }
            if self.common { sys::sceUtilityUnloadNetModule(NetModule::NetCommon); }
        }
    }
}

impl Network {
    fn start(&mut self) -> Result<()> {
        let mut id = sys::SceNetAdhocctlAdhocId {
            unknown: 0, adhoc_id: *b"HBLC00001", unk: [0; 3],
        };
        unsafe {
            checked("load COMMON", sys::sceUtilityLoadNetModule(NetModule::NetCommon))?;
            self.common = true;
            checked("load ADHOC", sys::sceUtilityLoadNetModule(NetModule::NetAdhoc))?;
            self.module = true;
            checked("net init", abi::sceNetInit(128 * 1024, 42, 4096, 42, 4096))?;
            self.net = true;
            checked("adhoc init", sys::sceNetAdhocInit())?;
            self.adhoc = true;
            checked("control init", sys::sceNetAdhocctlInit(0x2000, 0x30, &mut id))?;
            self.control = true;
            checked("join", sys::sceNetAdhocctlConnect(b"LINKCHK\0".as_ptr()))?;
            self.group = true;
        }
        Ok(())
    }

    fn open(&mut self, mut mac: Mac) -> Result<i32> {
        let id = checked("PDP open", unsafe {
            sys::sceNetAdhocPdpCreate(mac.as_mut_ptr(), PORT, 8192, 0)
        })?;
        self.socket = Some(id);
        Ok(id)
    }
}

fn poll(id: i32, link: &mut Link) -> Result<()> {
    // Limit work per frame even if a third station broadcasts continuously.
    for _ in 0..4 {
        let mut data = [0u8; 256];
        let mut len = data.len() as i32;
        let mut source = [0u8; 6];
        let mut port = 0;
        let result = unsafe {
            abi::sceNetAdhocPdpRecv(id, source.as_mut_ptr(), &mut port,
                data.as_mut_ptr().cast(), (&mut len as *mut i32).cast(), 0, 1)
        };
        if result == WOULD_BLOCK { break; }
        checked("PDP receive", result)?;
        if let Some(packet) = data.get(..len as usize) {
            link.receive(source, port, packet, now());
        }
    }
    Ok(())
}

fn test_link() -> Result<&'static str> {
    if unsafe { sys::sceWlanGetSwitchState() } == 0 {
        return Ok("WLAN OFF - enable WLAN first.");
    }
    let mut network = Network::default();
    dprintln!("Joining LINKCHK ...   O cancel");
    network.start()?;
    let start = now();
    loop {
        if buttons() & CIRCLE != 0 { return Ok("Cancelled."); }
        let mut state = 0;
        checked("control state", unsafe { sys::sceNetAdhocctlGetState(&mut state) })?;
        if state == 1 { break; }
        if now().wrapping_sub(start) >= 15_000_000 {
            return Ok("Join timed out. Check channel / server.");
        }
    }
    let mut mac = [0u8; 6];
    checked("MAC", unsafe { sys::sceWlanGetEtherAddr(mac.as_mut_ptr()) })?;
    let id = network.open(mac)?;
    dprintln!("LOCAL READY   PDP {}   O stop", PORT);
    dprintln!("Start Link Check on peer within 60s.");
    let nonce = now() ^ u32::from_le_bytes([mac[2], mac[3], mac[4], mac[5]]);
    let mut link = Link::new(mac, nonce, now());
    let mut sent = now().wrapping_sub(250_000);
    let mut reported = now();
    loop {
        if buttons() & CIRCLE != 0 { return Ok("Stopped."); }
        let time = now();
        if link.expired(time) {
            return Ok(if link.received == 0 { "No peer. Local test only." }
                else { "Lost link or missing replies. Retry both." });
        }
        poll(id, &mut link)?;
        let mut dst = link.destination();
        let interval = if dst == BROADCAST { 250_000 } else { 100_000 };
        if time.wrapping_sub(sent) >= interval {
            let mut packet = link.packet();
            let result = unsafe {
                abi::sceNetAdhocPdpSend(id, dst.as_mut_ptr(), PORT,
                    packet.as_mut_ptr().cast(), packet.len() as u32, 0, 1)
            };
            if result != WOULD_BLOCK {
                checked("PDP send", result)?;
                link.mark_sent();
                sent = time;
            }
        }
        if link.received > 0 && time.wrapping_sub(reported) >= 1_000_000 {
            let status = if link.confirmed == 0 { "RX ONLY" } else { "TWO WAY" };
            dprintln!("{}  rx {}  ack {}  gaps {}", status, link.received, link.confirmed, link.gaps);
            reported = time;
        }
    }
}

fn psp_main() {
    unsafe {
        let mut fcr: u32;
        core::arch::asm!(".set push", ".set noat", "cfc1 {0}, $31", ".set pop",
            out(reg) fcr, options(nomem, nostack));
        fcr = (fcr & !0x0003_FF80) | (1 << 24);
        core::arch::asm!(".set push", ".set noat", "ctc1 {0}, $31", ".set pop",
            in(reg) fcr, options(nomem, nostack));
        sys::sceCtrlSetSamplingCycle(0);
    }
    psp::enable_home_button();
    dprintln!("PSP LINK CHECK  /  01    Native ad hoc");
    loop {
        dprintln!("X start    O stop    HOME exit");
        while buttons() & CROSS != 0 {}
        while buttons() & CROSS == 0 {}
        match test_link() {
            Ok(msg) => dprintln!("{}", msg),
            Err((stage, code)) => dprintln!("{} failed  0x{:08X}", stage, code as u32),
        }
    }
}
