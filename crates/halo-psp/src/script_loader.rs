//! Reusable 512 KB `mission_arena` slab for retail `packs/<map>/scripts.hpak` (Phase 10E).
//! Zero heap allocation, zero leaks across mission switches.

use core::ffi::c_void;
use core::ptr;
use halo_prof::Arena;
use halo_sim::World;
use psp::sys::{self, IoOpenFlags, IoWhence};

const SCRIPT_PACK_CAP: usize = 960 * 1024;

struct ScriptPackSlot {
    buf_ptr: *mut u8,
    len: usize,
}

static mut SCRIPT_PACK: ScriptPackSlot = ScriptPackSlot {
    buf_ptr: ptr::null_mut(),
    len: 0,
};

pub unsafe fn alloc_script_slab(arena: &mut Arena) -> bool {
    if !SCRIPT_PACK.buf_ptr.is_null() {
        return true;
    }
    if let Ok(p) = arena.alloc_aligned(SCRIPT_PACK_CAP, 16) {
        SCRIPT_PACK.buf_ptr = p;
        SCRIPT_PACK.len = 0;
        true
    } else {
        false
    }
}

pub unsafe fn loaded_script_bytes() -> &'static [u8] {
    if SCRIPT_PACK.buf_ptr.is_null() || SCRIPT_PACK.len == 0 {
        &[]
    } else {
        core::slice::from_raw_parts(SCRIPT_PACK.buf_ptr, SCRIPT_PACK.len)
    }
}

pub unsafe fn clear_scripts() {
    SCRIPT_PACK.len = 0;
}

pub unsafe fn load_map_scripts(world: &mut World, map_dir: &str) -> bool {
    SCRIPT_PACK.len = 0;
    if SCRIPT_PACK.buf_ptr.is_null() {
        return false;
    }
    let mut path_buf = [0u8; 256];
    let mut wi = 0usize;
    for &b in map_dir.as_bytes() {
        if wi + 16 < path_buf.len() {
            path_buf[wi] = b;
            wi += 1;
        }
    }
    for &b in b"/scripts.hpak\0" {
        if wi < path_buf.len() {
            path_buf[wi] = b;
            wi += 1;
        }
    }
    let fd = sys::sceIoOpen(path_buf.as_ptr(), IoOpenFlags::RD_ONLY, 0);
    if fd.0 < 0 {
        return false;
    }
    let sz = sys::sceIoLseek(fd, 0, IoWhence::End) as usize;
    let _ = sys::sceIoLseek(fd, 0, IoWhence::Set);
    if sz == 0 || sz > SCRIPT_PACK_CAP {
        sys::sceIoClose(fd);
        return false;
    }
    let mut read = 0usize;
    while read < sz {
        let chunk = (sz - read).min(256 * 1024);
        let n = sys::sceIoRead(fd, SCRIPT_PACK.buf_ptr.add(read) as *mut c_void, chunk as u32);
        if n <= 0 {
            break;
        }
        read += n as usize;
    }
    sys::sceIoClose(fd);
    if read != sz || read < 80 {
        return false;
    }
    sys::sceKernelDcacheWritebackRange(SCRIPT_PACK.buf_ptr as *const c_void, read as u32);
    SCRIPT_PACK.len = read;
    let bytes = core::slice::from_raw_parts(SCRIPT_PACK.buf_ptr, read);
    world.load_script_pack(bytes)
}
