//! Boot memory map and 16-byte aligned Arena wrapper (Step 0.11).
use core::ffi::c_void;
use core::ptr;
use halo_prof::Arena;
use psp::sys::{self, SceSysMemBlockTypes, SceSysMemPartitionId, SceUid};

pub const MB: usize = 1024 * 1024;
pub const MISSION_ARENA_BYTES: usize = 28 * MB;
pub const SECTION_SLOT_BYTES: usize = 8 * MB;
pub const DISPLAY_BLOCK_BYTES: usize = 3 * MB;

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
}

impl BootMemory {
    /// Reserve the 40 MB PLAN.md boot map (19 MB mission + 3 MB display + 2x 9 MB section slots).
    /// Falls back cleanly to a smaller 14 MB map if MEMSIZE=1 (64 MB mode) is not active.
    pub fn reserve() -> Option<Self> {
        let try_full = (
            MemBlock::alloc(b"halo_mission\0", MISSION_ARENA_BYTES),
            MemBlock::alloc(b"halo_slot_a\0", SECTION_SLOT_BYTES),
            MemBlock::alloc(b"halo_slot_b\0", SECTION_SLOT_BYTES),
            MemBlock::alloc(b"halo_dlist\0", DISPLAY_BLOCK_BYTES),
        );
        if let (Some(m), Some(a), Some(b), Some(d)) = try_full {
            let arena = unsafe { Arena::from_raw_parts(m.ptr, m.len) };
            return Some(Self {
                full_40mb: true,
                mission_arena: arena,
                _mission_block: m,
                section_slot_a: a,
                section_slot_b: b,
                display_block: d,
            });
        }
        // Intermediate PSP-3000 fallback (41 MB total) if kernel free block is slightly under 47 MB
        if let (Some(m), Some(a), Some(b), Some(d)) = (
            MemBlock::alloc(b"halo_m_22\0", 22 * MB),
            MemBlock::alloc(b"halo_a_8\0", 8 * MB),
            MemBlock::alloc(b"halo_b_8\0", 8 * MB),
            MemBlock::alloc(b"halo_d_3\0", 3 * MB),
        ) {
            let arena = unsafe { Arena::from_raw_parts(m.ptr, m.len) };
            return Some(Self {
                full_40mb: true,
                mission_arena: arena,
                _mission_block: m,
                section_slot_a: a,
                section_slot_b: b,
                display_block: d,
            });
        }
        // Fallback for 32 MB mode (without MEMSIZE=1)
        let m = MemBlock::alloc(b"halo_m_fb\0", 4 * MB)?;
        let a = MemBlock::alloc(b"halo_a_fb\0", 5 * MB)?;
        let b = MemBlock::alloc(b"halo_b_fb\0", 2 * MB)?;
        let d = MemBlock::alloc(b"halo_d_fb\0", 2 * MB)?;
        let arena = unsafe { Arena::from_raw_parts(m.ptr, m.len) };
        Some(Self {
            full_40mb: false,
            mission_arena: arena,
            _mission_block: m,
            section_slot_a: a,
            section_slot_b: b,
            display_block: d,
        })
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
