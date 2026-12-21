//! Steps 5.7 & 5.8: Dual 7 MiB Section Slot Streaming with High-Priority PSP Loader Thread.
//!
//! Sierra-III lessons enforced:
//! - Background loader thread runs ABOVE the game thread's priority (`prio - 4`).
//! - Waits on a PSP kernel semaphore (`sceKernelWaitSema`) with 0% CPU burn when idle.
//! - Reads into the inactive 7 MiB slot in 64 KB chunks so the game thread drops 0 frames.

use core::ffi::c_void;
use core::ptr;
use core::sync::atomic::{AtomicU32, AtomicU8, Ordering};
use halo_prof::{elapsed_us, us_to_ms};
use psp::sys::{self, IoOpenFlags, IoWhence, SceUid, ThreadAttributes};

const STATE_IDLE: u8 = 0;
const STATE_LOADING: u8 = 1;
const STATE_READY: u8 = 2;
const STATE_ERROR: u8 = 3;

const READ_CHUNK_BYTES: usize = 64 * 1024;

struct StreamShared {
    sema: SceUid,
    state: AtomicU8,
    req_slot: AtomicU8,
    req_bsp: AtomicU32,
    loaded_bsp: AtomicU32,
    loaded_bytes: AtomicU32,
    last_load_us: AtomicU32,
    map_dir: [u8; 16], // e.g. a10, a30, b30, bloodgulch, beavercreek
    slot_ptrs: [*mut u8; 2],
    slot_caps: [usize; 2],
}

static mut STREAM: StreamShared = StreamShared {
    sema: SceUid(0),
    state: AtomicU8::new(STATE_IDLE),
    req_slot: AtomicU8::new(1),
    req_bsp: AtomicU32::new(0),
    loaded_bsp: AtomicU32::new(u32::MAX),
    loaded_bytes: AtomicU32::new(0),
    last_load_us: AtomicU32::new(0),
    map_dir: *b"a10\0\0\0\0\0\0\0\0\0\0\0\0\0",
    slot_ptrs: [ptr::null_mut(), ptr::null_mut()],
    slot_caps: [0, 0],
};

unsafe extern "C" fn loader_thread_entry(_args: usize, _argp: *mut c_void) -> i32 {
    crate::clear_fpu_traps();
    loop {
        let sema = STREAM.sema;
        if sys::sceKernelWaitSema(sema, 1, ptr::null_mut()) < 0 {
            sys::sceKernelDelayThread(10_000);
            continue;
        }
        let sh = &*(&raw const STREAM);
        if sh.state.load(Ordering::Acquire) != STATE_LOADING {
            continue;
        }
        let slot = (sh.req_slot.load(Ordering::Relaxed) & 1) as usize;
        let bsp = sh.req_bsp.load(Ordering::Relaxed);
        let dst = sh.slot_ptrs[slot];
        let cap = sh.slot_caps[slot];

        // Build null-terminated path: "<APP_DIR>packs/<map>/bsp<N>.hpak\0"
        let mut path = [0u8; crate::paths::PATH_BUF_LEN];
        let map_end = sh.map_dir.iter().position(|&b| b == 0).unwrap_or(sh.map_dir.len());
        let map_str = core::str::from_utf8(&sh.map_dir[..map_end]).unwrap_or("a10");
        let mut num_buf = [0u8; 2];
        let num_str = if bsp >= 10 {
            num_buf[0] = b'0' + ((bsp / 10) % 10) as u8;
            num_buf[1] = b'0' + (bsp % 10) as u8;
            core::str::from_utf8(&num_buf[..2]).unwrap_or("0")
        } else {
            num_buf[0] = b'0' + (bsp % 10) as u8;
            core::str::from_utf8(&num_buf[..1]).unwrap_or("0")
        };
        let path_z = crate::paths::app_path_parts(&["packs/", map_str, "/bsp", num_str, ".hpak"], &mut path);

        let t0 = sys::sceKernelGetSystemTimeLow();
        let fd = sys::sceIoOpen(path_z.as_ptr(), IoOpenFlags::RD_ONLY, 0);
        if fd.0 < 0 || dst.is_null() {
            if fd.0 >= 0 { sys::sceIoClose(fd); }
            sh.loaded_bytes.store(0, Ordering::Relaxed);
            sh.state.store(STATE_ERROR, Ordering::Release);
            continue;
        }

        let fsize = sys::sceIoLseek(fd, 0, IoWhence::End);
        if fsize <= 40 || fsize > cap as i64 || sys::sceIoLseek(fd, 0, IoWhence::Set) != 0 {
            sys::sceIoClose(fd);
            sh.loaded_bytes.store(0, Ordering::Relaxed);
            sh.state.store(STATE_ERROR, Ordering::Release);
            continue;
        }
        let target_sz = fsize as usize;
        let mut total = 0usize;
        while total < target_sz {
            let chunk = (target_sz - total).min(READ_CHUNK_BYTES);
            let n = sys::sceIoRead(fd, dst.add(total) as *mut c_void, chunk as u32);
            if n <= 0 {
                break;
            }
            total += n as usize;
            // Brief 100us yield between 64 KB reads so 30 Hz render thread never misses a vblank
            sys::sceKernelDelayThread(100);
        }
        sys::sceIoClose(fd);

        if total == target_sz && pack_format::validate_bsp(core::slice::from_raw_parts(dst, total)).is_ok() {
            sys::sceKernelDcacheWritebackRange(dst as *const c_void, total as u32);
            let t1 = sys::sceKernelGetSystemTimeLow();
            sh.last_load_us.store(elapsed_us(t0, t1), Ordering::Relaxed);
            sh.loaded_bytes.store(total as u32, Ordering::Relaxed);
            sh.loaded_bsp.store(bsp, Ordering::Relaxed);
            sh.state.store(STATE_READY, Ordering::Release);
        } else {
            sh.loaded_bytes.store(0, Ordering::Relaxed);
            sh.state.store(STATE_ERROR, Ordering::Release);
        }
    }
}

pub struct BspStreamer {
    pub active_slot: u8,
    pub active_bsp: u16,
    pub slot_lens: [usize; 2],
    pub slot_bsps: [u16; 2],
    pub switches_completed: u32,
    pub last_stream_ms: f32,
    pub last_stream_mbps: f32,
    pub thread_started: bool,
}

impl BspStreamer {
    pub unsafe fn init(
        map_tag: &str,
        slot_a_ptr: *mut u8,
        slot_a_cap: usize,
        slot_b_ptr: *mut u8,
        slot_b_cap: usize,
        initial_len: usize,
    ) -> Self {
        let mut dir = [0u8; 16];
        let src_dir: &[u8] = if map_tag == "A30" {
            b"a30"
        } else if map_tag == "B30" {
            b"b30"
        } else {
            b"a10"
        };
        dir[..src_dir.len()].copy_from_slice(src_dir);
        let sema = sys::sceKernelCreateSema(b"halo_stream_s\0".as_ptr(), 0, 0, 1, ptr::null_mut());
        let sh = &mut *(&raw mut STREAM);
        sh.sema = sema;
        sh.state.store(STATE_IDLE, Ordering::Relaxed);
        sh.loaded_bsp.store(u32::MAX, Ordering::Relaxed);
        sh.loaded_bytes.store(0, Ordering::Relaxed);
        sh.map_dir = dir;
        sh.slot_ptrs = [slot_a_ptr, slot_b_ptr];
        sh.slot_caps = [slot_a_cap, slot_b_cap];

        // Start loader thread strictly ABOVE game thread priority (`cur_prio - 4`, lower = higher on PSP!)
        let cur_prio = sys::sceKernelGetThreadCurrentPriority();
        let loader_prio = (cur_prio - 4).max(16);
        let tid = sys::sceKernelCreateThread(
            b"halo_bsp_ldr\0".as_ptr(),
            loader_thread_entry,
            loader_prio,
            16 * 1024,
            ThreadAttributes::USER,
            ptr::null_mut(),
        );
        let started = if tid.0 >= 0 && sema.0 >= 0 {
            sys::sceKernelStartThread(tid, 0, ptr::null_mut()) >= 0
        } else {
            false
        };

        Self {
            active_slot: 0,
            active_bsp: 0,
            slot_lens: [initial_len, 0],
            slot_bsps: [0, u16::MAX],
            switches_completed: 0,
            last_stream_ms: 0.0,
            last_stream_mbps: 0.0,
            thread_started: started,
        }
    }

    /// Begin asynchronous prefetch of `target_bsp` into the inactive 7 MiB slot.
    pub unsafe fn request_prefetch(&mut self, target_bsp: u16) {
        if !self.thread_started || target_bsp == self.active_bsp {
            return;
        }
        let sh = &*(&raw const STREAM);
        let st = sh.state.load(Ordering::Acquire);
        if st == STATE_LOADING {
            return;
        }
        if st == STATE_READY && sh.loaded_bsp.load(Ordering::Relaxed) == target_bsp as u32 {
            return; // already streamed and ready!
        }
        let inactive = self.active_slot ^ 1;
        // The worker may overwrite this slot even if the read ultimately fails.
        self.slot_lens[inactive as usize] = 0;
        self.slot_bsps[inactive as usize] = u16::MAX;
        sh.req_slot.store(inactive, Ordering::Relaxed);
        sh.req_bsp.store(target_bsp as u32, Ordering::Relaxed);
        sh.state.store(STATE_LOADING, Ordering::Release);
        if sys::sceKernelSignalSema(sh.sema, 1) < 0 {
            sh.state.store(STATE_ERROR, Ordering::Release);
        }
    }

    /// Check if `target_bsp` is ready in the inactive slot; if not yet started, kick it off and wait if `blocking`.
    /// Returns `Some(new_pack_len)` when the slot swap succeeds!
    pub unsafe fn try_switch(&mut self, target_bsp: u16, blocking: bool) -> Option<usize> {
        if target_bsp == self.active_bsp {
            return None;
        }
        let sh = &*(&raw const STREAM);
        let inactive = (self.active_slot ^ 1) as usize;
        if self.slot_bsps[inactive] == target_bsp
            && self.slot_lens[inactive] > 0
            && sh.state.load(Ordering::Acquire) != STATE_LOADING
        {
            self.active_slot = inactive as u8;
            self.active_bsp = target_bsp;
            self.switches_completed += 1;
            self.last_stream_ms = 0.0;
            self.last_stream_mbps = 0.0;
            return Some(self.slot_lens[inactive]);
        }
        // A speculative read may occupy the only spare slot. Submit the actual
        // switch after it finishes, even when the prediction was wrong.
        if !self.thread_started || (blocking
            && sh.state.load(Ordering::Acquire) == STATE_LOADING
            && sh.req_bsp.load(Ordering::Relaxed) != target_bsp as u32
            && !self.drain_for_reload())
        {
            return None;
        }
        self.request_prefetch(target_bsp);
        if blocking {
            // Up to 5.0 s wait so 6.4 MB BSPs (e.g. a10/bsp5) never time out on slower real PSP microSD cards
            for _ in 0..2500 {
                let st = sh.state.load(Ordering::Acquire);
                if st == STATE_READY || st == STATE_ERROR {
                    break;
                }
                sys::sceKernelDelayThread(2_000);
            }
        }
        if sh.state.load(Ordering::Acquire) == STATE_READY
            && sh.loaded_bsp.load(Ordering::Relaxed) == target_bsp as u32
        {
            let new_len = sh.loaded_bytes.load(Ordering::Relaxed) as usize;
            let load_us = sh.last_load_us.load(Ordering::Relaxed);
            let load_ms = us_to_ms(load_us);
            let mb = (new_len as f32) / (1024.0 * 1024.0);
            let mbps = if load_ms > 0.01 { mb / (load_ms * 0.001) } else { 0.0 };

            let new_slot = self.active_slot ^ 1;
            self.active_slot = new_slot;
            self.active_bsp = target_bsp;
            self.slot_lens[new_slot as usize] = new_len;
            self.slot_bsps[new_slot as usize] = target_bsp;
            self.switches_completed += 1;
            self.last_stream_ms = load_ms;
            self.last_stream_mbps = mbps;
            sh.state.store(STATE_IDLE, Ordering::Release);
            return Some(new_len);
        }
        None
    }

    pub unsafe fn active_bytes(&self) -> &[u8] {
        let sh = &*(&raw const STREAM);
        let s = (self.active_slot & 1) as usize;
        let len = self.slot_lens[s];
        if len == 0 || sh.slot_ptrs[s].is_null() {
            &[]
        } else {
            core::slice::from_raw_parts(sh.slot_ptrs[s] as *const u8, len)
        }
    }

    /// Main thread is the sole producer. Drain before writing either slot or map_dir.
    /// A timeout leaves the worker in charge of its buffer.
    pub unsafe fn drain_for_reload(&self) -> bool {
        for _ in 0..2500 {
            if (&*(&raw const STREAM.state)).load(Ordering::Acquire) != STATE_LOADING {
                return true;
            }
            sys::sceKernelDelayThread(2_000);
        }
        false
    }

    /// Update both slot pointers/capacities after draining the loader (used when compacting
    /// BSP slots for Ad Hoc networking RAM and restoring them on return to campaign).
    pub unsafe fn set_slots(&mut self, a_ptr: *mut u8, a_cap: usize, b_ptr: *mut u8, b_cap: usize) {
        let sh = &mut *(&raw mut STREAM);
        sh.slot_ptrs = [a_ptr, b_ptr];
        sh.slot_caps = [a_cap, b_cap];
        sh.state.store(STATE_IDLE, Ordering::Release);
        sh.loaded_bsp.store(u32::MAX, Ordering::Release);
        sh.loaded_bytes.store(0, Ordering::Release);
        self.active_slot = 0;
        self.slot_lens = [0, 0];
        self.slot_bsps = [u16::MAX, u16::MAX];
    }

    /// Call only after drain_for_reload, without issuing another prefetch in between.
    pub fn reset_for_mission(&mut self, map_code: &str, bsp_len: usize, active_bsp: u16) {
        unsafe {
            let sh = &mut *(&raw mut STREAM);
            let mb = map_code.as_bytes();
            let mut dir = [0u8; 16];
            for i in 0..mb.len().min(15) {
                dir[i] = mb[i].to_ascii_lowercase();
            }
            sh.map_dir = dir;
            sh.state.store(STATE_IDLE, Ordering::Release);
            sh.loaded_bsp.store(u32::MAX, Ordering::Release);
            sh.loaded_bytes.store(0, Ordering::Release);
        }
        self.last_stream_ms = 0.0;
        self.last_stream_mbps = 0.0;
        self.switches_completed = 0;
        self.active_slot = 0;
        self.active_bsp = active_bsp;
        self.slot_lens = [bsp_len, 0];
        self.slot_bsps = [active_bsp, u16::MAX];
    }
}
