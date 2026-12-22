//! Non-blocking PSP DNS lookup (`sceNetResolverStartNtoA`) on a one-shot
//! lower-priority worker thread so the 30 Hz menu loop, `[O] CANCEL`, and
//! `HOME` button stay responsive even if DNS stalls or times out.
use super::*;
use core::net::Ipv4Addr;
use core::ptr;
use core::sync::atomic::{AtomicI32, AtomicU32, Ordering};
use psp::sys::ThreadAttributes;

const IDLE: u32 = 0;
const RUNNING: u32 = 1;
const DONE_OK: u32 = 2;
const DONE_ERR: u32 = 3;

const RESOLVER_BUF_LEN: usize = 1024;
const TIMEOUT_SECS: u32 = 3;
const RETRIES: i32 = 2;

static STATE: AtomicU32 = AtomicU32::new(IDLE);
static GENERATION: AtomicU32 = AtomicU32::new(0);
static LAUNCH_GEN: AtomicU32 = AtomicU32::new(0);
static ACTIVE_RID: AtomicI32 = AtomicI32::new(-1);
static CANCEL_IN_CALL: AtomicU32 = AtomicU32::new(0);
static RESULT_IP: AtomicU32 = AtomicU32::new(0);
static RESULT_GEN: AtomicU32 = AtomicU32::new(0);
static RESULT_RC: AtomicI32 = AtomicI32::new(0);

static mut HOST_BUF: [u8; 256] = [0; 256];
static mut RESOLVER_BUF: [u8; RESOLVER_BUF_LEN] = [0; RESOLVER_BUF_LEN];

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Status {
    Idle,
    Running,
    Resolved(Ipv4Addr),
    Failed,
}

pub fn is_running() -> bool {
    STATE.load(Ordering::Acquire) == RUNNING
}

pub fn last_rc() -> i32 {
    RESULT_RC.load(Ordering::Acquire)
}

extern "C" fn dns_worker(_args: usize, _argp: *mut c_void) -> i32 {
    crate::clear_fpu_traps();
    let my_gen = LAUNCH_GEN.load(Ordering::Acquire);
    let mut rid: i32 = -1;
    let mut addr = sys::in_addr(0);
    let mut last_rc = 0i32;
    let ok = if my_gen != GENERATION.load(Ordering::Acquire) {
        false
    } else {
        unsafe {
            let rc_create = sys::sceNetResolverCreate(
                &mut rid,
                (*(&raw mut RESOLVER_BUF)).as_mut_ptr().cast(),
                RESOLVER_BUF_LEN as u32,
            );
            last_rc = rc_create;
            if rc_create < 0 {
                false
            } else {
                // Publish `rid` before re-checking `GENERATION` so a concurrent `cancel()`
                // either stops the resolver or causes us to skip the blocking call entirely.
                ACTIVE_RID.store(rid, Ordering::Release);
                let ok = if my_gen != GENERATION.load(Ordering::Acquire) {
                    false
                } else {
                    let rc = abi::sceNetResolverStartNtoA(
                        rid,
                        (*(&raw const HOST_BUF)).as_ptr(),
                        &mut addr,
                        TIMEOUT_SECS,
                        RETRIES,
                    );
                    last_rc = rc;
                    rc >= 0 && addr.0 != 0
                };
                ACTIVE_RID.store(-1, Ordering::Release);
                // Wait for any in-progress `sceNetResolverStop(rid)` on the main thread to
                // finish before deleting `rid` so firmware never stops a deleted/reused handle.
                while CANCEL_IN_CALL.load(Ordering::Acquire) != 0 {
                    let _ = sys::sceKernelDelayThread(1000);
                }
                let _ = sys::sceNetResolverDelete(rid);
                ok
            }
        }
    };
    RESULT_RC.store(last_rc, Ordering::Release);
    if my_gen == GENERATION.load(Ordering::Acquire) {
        RESULT_GEN.store(my_gen, Ordering::Release);
        if ok {
            let octets = addr.0.to_ne_bytes();
            let ip = u32::from_be_bytes(octets);
            RESULT_IP.store(ip, Ordering::Release);
            STATE.store(DONE_OK, Ordering::Release);
        } else {
            STATE.store(DONE_ERR, Ordering::Release);
        }
    } else {
        STATE.store(IDLE, Ordering::Release);
    }
    unsafe {
        sys::sceKernelExitDeleteThread(0);
    }
    0
}

/// Starts a background DNS lookup for `host`. Returns `Ok(true)` if started,
/// `Ok(false)` if a previous lookup is still running (caller keeps polling).
pub fn start(host: &str) -> Result<bool, Error> {
    let bytes = host.as_bytes();
    if bytes.is_empty() || bytes.len() >= 255 {
        return Err(Error::InvalidSelection);
    }
    ensure_resolver()?;
    // Wait out any previous in-flight worker so HOST_BUF / RESOLVER_BUF are never aliased.
    let state = STATE.load(Ordering::Acquire);
    if state == RUNNING {
        return Ok(false);
    }
    if STATE
        .compare_exchange(state, RUNNING, Ordering::AcqRel, Ordering::Acquire)
        .is_err()
    {
        return Ok(false);
    }
    let gen = GENERATION.fetch_add(1, Ordering::AcqRel).wrapping_add(1);
    LAUNCH_GEN.store(gen, Ordering::Release);
    RESULT_GEN.store(gen.wrapping_sub(1), Ordering::Release);
    unsafe {
        let buf = &mut *(&raw mut HOST_BUF);
        buf[..bytes.len()].copy_from_slice(bytes);
        buf[bytes.len()] = 0;
        let tid = sys::sceKernelCreateThread(
            b"halo_dns\0".as_ptr(),
            dns_worker,
            34,
            24 * 1024,
            ThreadAttributes::USER,
            ptr::null_mut(),
        );
        if tid.0 < 0 {
            trace_inet_rc("dns thread", tid.0);
            STATE.store(IDLE, Ordering::Release);
            return Err(Error::Sdk("dns_thread", tid.0));
        }
        let rc = sys::sceKernelStartThread(tid, 0, ptr::null_mut());
        if rc < 0 {
            trace_inet_rc("dns start", rc);
            let _ = sys::sceKernelDeleteThread(tid);
            STATE.store(IDLE, Ordering::Release);
            return Err(Error::Sdk("dns_start", rc));
        }
    }
    Ok(true)
}

/// Polls the current DNS lookup result and clears terminal states on read.
pub fn poll() -> Status {
    let cur_gen = GENERATION.load(Ordering::Acquire);
    match STATE.load(Ordering::Acquire) {
        RUNNING => Status::Running,
        DONE_OK => {
            if RESULT_GEN.load(Ordering::Acquire) != cur_gen {
                STATE.store(IDLE, Ordering::Release);
                return Status::Idle;
            }
            let ip = Ipv4Addr::from(RESULT_IP.load(Ordering::Acquire));
            STATE.store(IDLE, Ordering::Release);
            if matches!(ip.octets()[0], 1..=223) {
                Status::Resolved(ip)
            } else {
                Status::Failed
            }
        }
        DONE_ERR => {
            STATE.store(IDLE, Ordering::Release);
            Status::Failed
        }
        _ => Status::Idle,
    }
}

/// Cancels any active lookup so firmware stops blocking and discards stale output.
pub fn cancel() {
    GENERATION.fetch_add(1, Ordering::AcqRel);
    CANCEL_IN_CALL.fetch_add(1, Ordering::AcqRel);
    let rid = ACTIVE_RID.load(Ordering::Acquire);
    if rid >= 0 {
        unsafe {
            let _ = sys::sceNetResolverStop(rid);
        }
    }
    CANCEL_IN_CALL.fetch_sub(1, Ordering::AcqRel);
}
