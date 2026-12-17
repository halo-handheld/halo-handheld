//! Boot memory map and 16-byte aligned Arena wrapper (Step 0.11).
use core::ffi::c_void;
use core::ptr;
use halo_prof::Arena;
use psp::sys::{self, SceSysMemBlockTypes, SceSysMemPartitionId, SceUid};

pub const MB: usize = 1024 * 1024;
pub const KB: usize = 1024;
/// Real PSP-3000 (`MEMSIZE=1`) safe boot map: 20 + 7 + 7 + 2 = 36 MB total
/// (leaves ~10 MB free in user partition even under ARK-4 CFW + plugins, while comfortably
/// fitting every mission arena allocation ~18.4 MB and largest BSP `a10/bsp5` 6.40 MB / `b30/bsp0` 6.25 MB!).
pub const MISSION_ARENA_BYTES: usize = 20 * MB;
pub const SECTION_SLOT_BYTES: usize = 7 * MB;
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
    slot_b_target_len: usize,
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
            let slot_b_target_len = b.len;
            return Some(Self {
                full_40mb: true,
                mission_arena: arena,
                _mission_block: m,
                section_slot_a: a,
                section_slot_b: b,
                display_block: d,
                slot_b_target_len,
            });
        }
        // Intermediate PSP-3000 fallback (33.5 MB total) if heavy CFW plugins fragment user RAM
        if let (Some(m), Some(a), Some(b), Some(d)) = (
            MemBlock::alloc(b"halo_m_20\0", 20 * MB),
            MemBlock::alloc(b"halo_a_65\0", 6656 * KB),
            MemBlock::alloc(b"halo_b_65\0", 6656 * KB),
            MemBlock::alloc(b"halo_d_15\0", 1536 * KB),
        ) {
            let arena = unsafe { Arena::from_raw_parts(m.ptr, m.len) };
            let slot_b_target_len = b.len;
            return Some(Self {
                full_40mb: true,
                mission_arena: arena,
                _mission_block: m,
                section_slot_a: a,
                section_slot_b: b,
                display_block: d,
                slot_b_target_len,
            });
        }
        // Fallback for 32 MB PSP-1000 mode (without MEMSIZE=1): still fits 6.25 MB b30/bsp0 without truncating!
        let m = MemBlock::alloc(b"halo_m_fb\0", 10 * MB)?;
        let a = MemBlock::alloc(b"halo_a_fb\0", 6656 * KB)?;
        let b = MemBlock::alloc(b"halo_b_fb\0", 1536 * KB)?;
        let d = MemBlock::alloc(b"halo_d_fb\0", 1 * MB)?;
        let arena = unsafe { Arena::from_raw_parts(m.ptr, m.len) };
        let slot_b_target_len = b.len;
        Some(Self {
            full_40mb: false,
            mission_arena: arena,
            _mission_block: m,
            section_slot_a: a,
            section_slot_b: b,
            display_block: d,
            slot_b_target_len,
        })
    }

    pub fn has_slot_b(&self) -> bool {
        self.section_slot_b.uid.0 >= 0 && !self.section_slot_b.ptr.is_null()
    }

    /// Release the secondary campaign streaming slot (7 MiB) back to the PSP user partition
    /// while in Ad Hoc multiplayer so real-hardware `sceUtilityLoadNetModule` and `atpro.prx`
    /// (`aemu_postoffice` + `NetInet` + `NetAdhoc`) have generous contiguous RAM.
    pub fn release_slot_b(&mut self) {
        if self.section_slot_b.uid.0 >= 0 {
            unsafe {
                let _ = sys::sceKernelFreePartitionMemory(self.section_slot_b.uid);
            }
            self.section_slot_b.uid = SceUid(-1);
            self.section_slot_b.ptr = ptr::null_mut();
            self.section_slot_b.len = 0;
        }
    }

    /// Re-allocate the secondary campaign streaming slot after leaving Ad Hoc multiplayer.
    pub fn restore_slot_b(&mut self) -> (*mut u8, usize) {
        if self.has_slot_b() {
            return (self.section_slot_b.ptr, self.section_slot_b.len);
        }
        let target = self.slot_b_target_len;
        let restored = MemBlock::alloc(b"halo_slot_b\0", target)
            .or_else(|| (target > 6656 * KB).then(|| MemBlock::alloc(b"halo_b_65\0", 6656 * KB)).flatten())
            .or_else(|| (target > 1536 * KB).then(|| MemBlock::alloc(b"halo_b_fb\0", 1536 * KB)).flatten());
        if let Some(blk) = restored {
            self.section_slot_b = blk;
            (self.section_slot_b.ptr, self.section_slot_b.len)
        } else {
            (ptr::null_mut(), 0)
        }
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
