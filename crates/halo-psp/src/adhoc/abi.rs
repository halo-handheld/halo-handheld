//! The pinned rust-psp net.rs lacks i5/i7 annotations for these
//! imports, and rust-psp's own `i5`/`i7` trampolines store `$ra` at `8($sp)`
//! inside the MIPS o32 16-byte callee argument home area (safe under PPSSPP HLE,
//! but real PSP firmware or `atpro.prx` C hooks can spill `$a2` to `8($sp)` and
//! corrupt `$ra`). Provide dual-safe MIPS-EABI + o32 trampolines that keep `$ra`
//! above both the home area and stack argument slots.
#![allow(non_snake_case)]
use core::ffi::c_void;

core::arch::global_asm!(
    r#"
    .section .text
    .set push
    .set noreorder

    .global halo_net_i5
    halo_net_i5:
        addiu $sp, $sp, -32
        sw    $ra, 28($sp)
        lw    $t0, 48($sp)
        lw    $t9, 52($sp)
        sw    $t0, 16($sp)
        jalr  $t9
        nop
        lw    $ra, 28($sp)
        addiu $sp, $sp, 32
        jr    $ra
        nop

    .global halo_net_i7
    halo_net_i7:
        addiu $sp, $sp, -40
        sw    $ra, 36($sp)
        lw    $t0, 56($sp)
        lw    $t1, 60($sp)
        lw    $t2, 64($sp)
        lw    $t9, 68($sp)
        sw    $t0, 16($sp)
        sw    $t1, 20($sp)
        sw    $t2, 24($sp)
        jalr  $t9
        nop
        lw    $ra, 36($sp)
        addiu $sp, $sp, 40
        jr    $ra
        nop

    .set pop
    "#
);

unsafe extern "C" {
    // These import stubs are entry addresses, never read as data.
    static __sceNetInit_stub: u8;
    static __sceNetAdhocPdpRecv_stub: u8;
    static __sceNetAdhocPdpSend_stub: u8;
    static __sceNetInetSetsockopt_stub: u8;
    static __sceNetInetSendto_stub: u8;
    static __sceNetInetRecvfrom_stub: u8;
    static __sceNetResolverStartNtoA_stub: u8;
    fn halo_net_i5(a: u32, b: u32, c: u32, d: u32, e: u32, stub: *const u8) -> i32;
    fn halo_net_i7(a: u32, b: u32, c: u32, d: u32, e: u32, f: u32, g: u32, stub: *const u8) -> i32;
}

pub unsafe fn sceNetInit(pool: i32, priority: i32, stack: i32, intr_priority: i32, intr_stack: i32) -> i32 {
    unsafe {
        halo_net_i5(
            pool as u32,
            priority as u32,
            stack as u32,
            intr_priority as u32,
            intr_stack as u32,
            &raw const __sceNetInit_stub,
        )
    }
}

#[allow(dead_code)]
pub unsafe fn sceNetInetSetsockopt(
    sock: i32,
    level: i32,
    opt_name: i32,
    opt_val: *const c_void,
    opt_len: u32,
) -> i32 {
    unsafe {
        halo_net_i5(
            sock as u32,
            level as u32,
            opt_name as u32,
            opt_val as u32,
            opt_len,
            &raw const __sceNetInetSetsockopt_stub,
        )
    }
}

pub unsafe fn sceNetAdhocPdpRecv(id: i32, mac: *mut u8, port: *mut u16, data: *mut c_void,
                                 size: *mut c_void, timeout: u32, flags: i32) -> i32 {
    unsafe {
        halo_net_i7(
            id as u32,
            mac as u32,
            port as u32,
            data as u32,
            size as u32,
            timeout,
            flags as u32,
            &raw const __sceNetAdhocPdpRecv_stub,
        )
    }
}

pub unsafe fn sceNetAdhocPdpSend(id: i32, mac: *mut u8, port: u16, data: *mut c_void,
                                 size: u32, timeout: u32, flags: i32) -> i32 {
    unsafe {
        halo_net_i7(
            id as u32,
            mac as u32,
            u32::from(port),
            data as u32,
            size,
            timeout,
            flags as u32,
            &raw const __sceNetAdhocPdpSend_stub,
        )
    }
}

// The six-argument inet imports need the same dual ABI as PDP. The seventh
// argument is unused by both functions, so reuse the existing i7 trampoline.
pub unsafe fn sceNetInetSendto(sock: i32, data: *const c_void, len: usize, flags: i32,
                               to: *const psp::sys::sockaddr, size: u32) -> i32 {
    unsafe { halo_net_i7(sock as u32, data as u32, len as u32, flags as u32, to as u32,
                          size, 0, &raw const __sceNetInetSendto_stub) }
}

pub unsafe fn sceNetInetRecvfrom(sock: i32, data: *mut c_void, len: usize, flags: i32,
                                 from: *mut psp::sys::sockaddr, size: *mut u32) -> i32 {
    unsafe { halo_net_i7(sock as u32, data as u32, len as u32, flags as u32, from as u32,
                          size as u32, 0, &raw const __sceNetInetRecvfrom_stub) }
}

/// 5-argument DNS resolver import requires the dual MIPS-EABI + o32 trampoline.
pub unsafe fn sceNetResolverStartNtoA(
    rid: i32,
    hostname: *const u8,
    addr: *mut psp::sys::in_addr,
    timeout: u32,
    retry: i32,
) -> i32 {
    unsafe {
        halo_net_i5(
            rid as u32,
            hostname as u32,
            addr as u32,
            timeout,
            retry as u32,
            &raw const __sceNetResolverStartNtoA_stub,
        )
    }
}
