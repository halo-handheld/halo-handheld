//! The pinned rust-psp net.rs lacks i5/i7 annotations for these three
//! imports. Its default MIPS o32 calls put the trailing args on the stack,
//! but PSP firmware expects registers t0..t2. Use the SDK's own ABI bridges
//! and raw import stubs until the bindings carry the annotations upstream.
#![allow(non_snake_case)]
use core::ffi::c_void;

unsafe extern "C" {
    // These import stubs are entry addresses, never read as data.
    static __sceNetInit_stub: u8;
    static __sceNetAdhocPdpRecv_stub: u8;
    static __sceNetAdhocPdpSend_stub: u8;
    fn i5(a: u32, b: u32, c: u32, d: u32, e: u32, stub: *const u8) -> i32;
    fn i7(a: u32, b: u32, c: u32, d: u32, e: u32, f: u32, g: u32, stub: *const u8) -> i32;
}

pub unsafe fn sceNetInit(pool: i32, priority: i32, stack: i32, intr_priority: i32, intr_stack: i32) -> i32 {
    unsafe { i5(pool as u32, priority as u32, stack as u32, intr_priority as u32,
                intr_stack as u32, &raw const __sceNetInit_stub) }
}

pub unsafe fn sceNetAdhocPdpRecv(id: i32, mac: *mut u8, port: *mut u16, data: *mut c_void,
                                 size: *mut c_void, timeout: u32, flags: i32) -> i32 {
    unsafe { i7(id as u32, mac as u32, port as u32, data as u32, size as u32,
                timeout, flags as u32, &raw const __sceNetAdhocPdpRecv_stub) }
}

pub unsafe fn sceNetAdhocPdpSend(id: i32, mac: *mut u8, port: u16, data: *mut c_void,
                                 size: u32, timeout: u32, flags: i32) -> i32 {
    unsafe { i7(id as u32, mac as u32, u32::from(port), data as u32, size,
                timeout, flags as u32, &raw const __sceNetAdhocPdpSend_stub) }
}
