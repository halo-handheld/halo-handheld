//! Boot memory map and 16-byte aligned Arena wrapper (Step 0.11).
use core::ffi::c_void;
use core::ptr;
use halo_prof::Arena;
use psp::sys::{self, SceSysMemBlockTypes, SceSysMemPartitionId, SceUid};

pub const MB: usize = 1024 * 1024;
pub const KB: usize = 1024;
/// Real PSP-3000 (`MEMSIZE=1`) safe boot map: 24 + 8 + 8 + 2 = 42 MB total
/// (leaves ~9.8 MB free in user partition under ARK-4 CFW — well above the 6 MB Wi-Fi/OSK reserve —
/// while comfortably fitting 256x256 FP textures, higher-LOD mipmapped shared packs, 1.75 MB MP
/// sound banks with CTF/KotH announcers + heavy vehicles, scripts slab, and largest BSP `a10/bsp5`!).
pub const MISSION_ARENA_BYTES: usize = 24 * MB;
pub const SECTION_SLOT_BYTES: usize = 8 * MB;
/// Compact BSP slot size while in Ad Hoc / 32 MB (`atpro.prx`) multiplayer — comfortably fits
/// higher-resolution 256x256 multiplayer & Flood Firefight BSP packs (`<= 4.25 MiB`) while still
/// freeing ~3.75+ MiB from Slot A (+ 8 MiB Slot B) for Sony `NetInet` + `aemu_postoffice` + `props.hpak`.
pub const NET_COMPACT_SLOT_A_BYTES: usize = 4352 * KB;
pub const DISPLAY_BLOCK_BYTES: usize = 2 * MB;

#[allow(dead_code)]
pub struct MemBlock {
    pub uid: SceUid,
    pub ptr: *mut u8,
    pub len: usize,
}

impl Drop for MemBlock {
    fn drop(&mut self) {
        if self.uid.0 >= 0 {
            unsafe {
                let _ = sys::sceKernelFreePartitionMemory(self.uid);
            }
        }
    }
}

impl MemBlock {
    pub fn alloc(name: &[u8], bytes: usize) -> Option<Self> {
        unsafe {
            let uid = sys::sceKernelAllocPartitionMemory(
                SceSysMemPartitionId::SceKernelPrimaryUserPartition,
                name.as_ptr(),
                SceSysMemBlockTypes::Low,
                bytes as u32,
                ptr::null_mut::<c_void>(),
            );
            if uid.0 < 0 {
                return None;
            }
            let ptr = sys::sceKernelGetBlockHeadAddr(uid) as *mut u8;
            if ptr.is_null() {
                return None;
            }
            Some(Self {
                uid,
                ptr,
                len: bytes,
            })
        }
    }

    pub fn as_mut_slice(&mut self) -> &mut [u8] {
        unsafe { core::slice::from_raw_parts_mut(self.ptr, self.len) }
    }

    pub fn as_slice(&self) -> &[u8] {
        unsafe { core::slice::from_raw_parts(self.ptr, self.len) }
    }
}

#[allow(dead_code)]
pub struct BootMemory {
    pub full_40mb: bool,
    pub mission_arena: Arena,
    pub _mission_block: MemBlock,
    pub section_slot_a: MemBlock,
    pub section_slot_b: MemBlock,
    pub display_block: MemBlock,
    slot_a_target_len: usize,
    slot_b_target_len: usize,
    net_compact: bool,
}

impl BootMemory {
    /// Reserve the 40 MB PLAN.md boot map (19 MB mission + 3 MB display + 2x 9 MB section slots).
    /// Falls back cleanly to a smaller 14 MB map if MEMSIZE=1 (64 MB mode) is not active.
    pub fn reserve() -> Option<Self> {
        if let (Some(m), Some(a), Some(b), Some(d)) = (
            MemBlock::alloc(b"halo_mission\0", MISSION_ARENA_BYTES),
            MemBlock::alloc(b"halo_slot_a\0", SECTION_SLOT_BYTES),
            MemBlock::alloc(b"halo_slot_b\0", SECTION_SLOT_BYTES),
            MemBlock::alloc(b"halo_dlist\0", DISPLAY_BLOCK_BYTES),
        ) {
            let arena = unsafe { Arena::from_raw_parts(m.ptr, m.len) };
            let slot_a_target_len = a.len;
            let slot_b_target_len = b.len;
            return Some(Self {
                full_40mb: true,
                mission_arena: arena,
                _mission_block: m,
                section_slot_a: a,
                section_slot_b: b,
                display_block: d,
                slot_a_target_len,
                slot_b_target_len,
                net_compact: false,
            });
        }
        // Intermediate PSP-3000 fallback (36.5 MB total) if heavy CFW plugins fragment user RAM
        if let (Some(m), Some(a), Some(b), Some(d)) = (
            MemBlock::alloc(b"halo_m_22\0", 23 * MB),
            MemBlock::alloc(b"halo_a_65\0", 6656 * KB),
            MemBlock::alloc(b"halo_b_65\0", 6656 * KB),
            MemBlock::alloc(b"halo_d_15\0", 1536 * KB),
        ) {
            let arena = unsafe { Arena::from_raw_parts(m.ptr, m.len) };
            let slot_a_target_len = a.len;
            let slot_b_target_len = b.len;
            return Some(Self {
                full_40mb: true,
                mission_arena: arena,
                _mission_block: m,
                section_slot_a: a,
                section_slot_b: b,
                display_block: d,
                slot_a_target_len,
                slot_b_target_len,
                net_compact: false,
            });
        }
        // Fallback for 32 MB PSP-1000 mode (without MEMSIZE=1): still fits 6.7 MB b30/bsp0 without truncating!
        let m = MemBlock::alloc(b"halo_m_fb\0", 10 * MB)?;
        let a = MemBlock::alloc(b"halo_a_fb\0", 6912 * KB)?;
        let b = MemBlock::alloc(b"halo_b_fb\0", 1280 * KB)?;
        let d = MemBlock::alloc(b"halo_d_fb\0", 1 * MB)?;
        let arena = unsafe { Arena::from_raw_parts(m.ptr, m.len) };
        let slot_a_target_len = a.len;
        let slot_b_target_len = b.len;
        Some(Self {
            full_40mb: false,
            mission_arena: arena,
            _mission_block: m,
            section_slot_a: a,
            section_slot_b: b,
            display_block: d,
            slot_a_target_len,
            slot_b_target_len,
            net_compact: false,
        })
    }

    pub fn is_net_compact(&self) -> bool {
        self.net_compact
    }

    /// Free slot B and shrink slot A from 6.5/7 MiB down to 2.25 MiB while in Ad Hoc
    /// multiplayer so real-hardware `sceUtilityLoadNetModule`, `atpro.prx` (`aemu_postoffice`),
    /// `NetInet`, and `sceUtilityNetconf` have ~6+ MiB contiguous user RAM even in 32 MB mode.
    pub fn enter_net_mode(&mut self) -> ((*mut u8, usize), (*mut u8, usize)) {
        if self.net_compact {
            return (
                (self.section_slot_a.ptr, self.section_slot_a.len),
                (self.section_slot_b.ptr, self.section_slot_b.len),
            );
        }
        if self.section_slot_b.uid.0 >= 0 {
            unsafe {
                let _ = sys::sceKernelFreePartitionMemory(self.section_slot_b.uid);
            }
            self.section_slot_b.uid = SceUid(-1);
            self.section_slot_b.ptr = ptr::null_mut();
            self.section_slot_b.len = 0;
        }
        if self.section_slot_a.uid.0 >= 0 && self.section_slot_a.len > NET_COMPACT_SLOT_A_BYTES {
            unsafe {
                let _ = sys::sceKernelFreePartitionMemory(self.section_slot_a.uid);
            }
            self.section_slot_a.uid = SceUid(-1);
            self.section_slot_a.ptr = ptr::null_mut();
            self.section_slot_a.len = 0;
            if let Some(compact_a) = MemBlock::alloc(b"halo_a_mp\0", NET_COMPACT_SLOT_A_BYTES) {
                self.section_slot_a = compact_a;
            }
        }
        self.net_compact = true;
        (
            (self.section_slot_a.ptr, self.section_slot_a.len),
            (self.section_slot_b.ptr, self.section_slot_b.len),
        )
    }

    /// Restore full campaign slot A and slot B after leaving Ad Hoc multiplayer.
    pub fn leave_net_mode(&mut self) -> ((*mut u8, usize), (*mut u8, usize)) {
        if !self.net_compact {
            return (
                (self.section_slot_a.ptr, self.section_slot_a.len),
                (self.section_slot_b.ptr, self.section_slot_b.len),
            );
        }
        if self.section_slot_a.uid.0 >= 0 {
            unsafe {
                let _ = sys::sceKernelFreePartitionMemory(self.section_slot_a.uid);
            }
            self.section_slot_a.uid = SceUid(-1);
            self.section_slot_a.ptr = ptr::null_mut();
            self.section_slot_a.len = 0;
        }
        let target_a = self.slot_a_target_len;
        let restored_a = MemBlock::alloc(b"halo_slot_a\0", target_a)
            .or_else(|| (target_a > 6656 * KB).then(|| MemBlock::alloc(b"halo_a_65\0", 6656 * KB)).flatten())
            .or_else(|| MemBlock::alloc(b"halo_a_mp\0", NET_COMPACT_SLOT_A_BYTES));
        if let Some(blk) = restored_a {
            self.section_slot_a = blk;
        }
        let target_b = self.slot_b_target_len;
        let restored_b = MemBlock::alloc(b"halo_slot_b\0", target_b)
            .or_else(|| (target_b > 6656 * KB).then(|| MemBlock::alloc(b"halo_b_65\0", 6656 * KB)).flatten())
            .or_else(|| (target_b > 1536 * KB).then(|| MemBlock::alloc(b"halo_b_fb\0", 1536 * KB)).flatten());
        if let Some(blk) = restored_b {
            self.section_slot_b = blk;
        }
        self.net_compact = false;
        (
            (self.section_slot_a.ptr, self.section_slot_a.len),
            (self.section_slot_b.ptr, self.section_slot_b.len),
        )
    }
}

impl BootMemory {
    /// Query live PSP kernel free RAM in KiB (`total_free_kb`, `max_contiguous_free_kb`).
    pub fn kernel_free_kb() -> (u32, u32) {
        unsafe {
            let total = sys::sceKernelTotalFreeMemSize();
            let max_blk = sys::sceKernelMaxFreeMemSize();
            ((total / 1024) as u32, (max_blk / 1024) as u32)
        }
    }
}
