//! `no_std` core profiler data structures, timing math, CSV formatting, and bump Arena allocator.
//! Tested on the PC in CI and used directly by `halo-psp`.
#![no_std]

use core::fmt::Write;

/// CSV header for the 14 perf capture fields defined in `phases/README.md`.
pub const CSV_HEADER: &str = "frame,vblanks,cpu_sim_ms,cpu_ai_ms,cpu_script_ms,cpu_list_ms,ge_ms,triangles,far_tile_triangles,texture_changes,cpu_audio_ms,audio_voices,audio_underruns,arena_high_water_kb\n";

/// Convert microseconds (from `sceKernelGetSystemTimeLow`) to milliseconds.
#[inline]
pub fn us_to_ms(us: u32) -> f32 {
    us as f32 * 0.001
}

/// Compute elapsed microseconds across a 32-bit wrapping microsecond counter.
#[inline]
pub const fn elapsed_us(start_us: u32, end_us: u32) -> u32 {
    end_us.wrapping_sub(start_us)
}

/// One frame's perf capture record (all 14 fields from `phases/README.md`).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct FrameSample {
    pub frame: u32,
    pub vblanks: u32,
    pub cpu_sim_ms: f32,
    pub cpu_ai_ms: f32,
    pub cpu_script_ms: f32,
    pub cpu_list_ms: f32,
    pub ge_ms: f32,
    pub triangles: u32,
    pub far_tile_triangles: u32,
    pub texture_changes: u32,
    pub cpu_audio_ms: f32,
    pub audio_voices: u32,
    pub audio_underruns: u32,
    pub arena_high_water_kb: u32,
}

impl FrameSample {
    /// Format one CSV row (with trailing newline) into any `core::fmt::Write`.
    pub fn write_csv_row<W: Write>(&self, out: &mut W) -> core::fmt::Result {
        writeln!(
            out,
            "{},{},{:.3},{:.3},{:.3},{:.3},{:.3},{},{},{},{:.3},{},{},{}",
            self.frame,
            self.vblanks,
            self.cpu_sim_ms,
            self.cpu_ai_ms,
            self.cpu_script_ms,
            self.cpu_list_ms,
            self.ge_ms,
            self.triangles,
            self.far_tile_triangles,
            self.texture_changes,
            self.cpu_audio_ms,
            self.audio_voices,
            self.audio_underruns,
            self.arena_high_water_kb,
        )
    }
}

/// Simple fixed-capacity byte buffer implementing `core::fmt::Write` for `no_std` formatting.
pub struct StackBuf<const N: usize> {
    buf: [u8; N],
    len: usize,
}

impl<const N: usize> StackBuf<N> {
    pub const fn new() -> Self {
        Self { buf: [0; N], len: 0 }
    }

    pub fn clear(&mut self) {
        self.len = 0;
    }

    pub fn as_bytes(&self) -> &[u8] {
        &self.buf[..self.len]
    }

    pub fn as_str(&self) -> &str {
        core::str::from_utf8(self.as_bytes()).unwrap_or("")
    }
}

impl<const N: usize> Write for StackBuf<N> {
    fn write_str(&mut self, s: &str) -> core::fmt::Result {
        let bytes = s.as_bytes();
        let avail = N.saturating_sub(self.len);
        let mut n = bytes.len().min(avail);
        while n > 0 && !s.is_char_boundary(n) {
            n -= 1;
        }
        self.buf[self.len..self.len + n].copy_from_slice(&bytes[..n]);
        self.len += n;
        if n < bytes.len() {
            Err(core::fmt::Error)
        } else {
            Ok(())
        }
    }
}

/// 16-byte aligned bump arena over a caller-owned memory block (Step 0.11).
#[derive(Debug)]
pub struct Arena {
    base: *mut u8,
    capacity: usize,
    offset: usize,
    high_water: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ArenaOutOfMemory {
    pub requested: usize,
    pub available: usize,
}

impl Arena {
    /// Wrap a pre-allocated buffer (must be valid for the arena's lifetime).
    ///
    /// # Safety
    /// `base` must point to `capacity` bytes of writable memory that outlives `Arena`.
    pub unsafe fn from_raw_parts(base: *mut u8, capacity: usize) -> Self {
        Self {
            base,
            capacity,
            offset: 0,
            high_water: 0,
        }
    }

    /// Wrap a mutable slice (safe constructor for host tests and static buffers).
    pub fn from_slice(buf: &mut [u8]) -> Self {
        Self {
            base: buf.as_mut_ptr(),
            capacity: buf.len(),
            offset: 0,
            high_water: 0,
        }
    }

    /// Allocate `size` bytes aligned to `align` (minimum 16 bytes, must be a power of two).
    pub fn alloc_aligned(&mut self, size: usize, align: usize) -> Result<*mut u8, ArenaOutOfMemory> {
        let align = align.max(16);
        debug_assert!(align.is_power_of_two());

        let base_addr = self.base as usize;
        let cur_addr = base_addr.checked_add(self.offset).ok_or(ArenaOutOfMemory {
            requested: size,
            available: self.remaining(),
        })?;
        let aligned_addr = (cur_addr + (align - 1)) & !(align - 1);
        let aligned_off = aligned_addr - base_addr;
        let new_off = aligned_off.checked_add(size).ok_or(ArenaOutOfMemory {
            requested: size,
            available: self.remaining(),
        })?;
        if new_off > self.capacity {
            return Err(ArenaOutOfMemory {
                requested: size,
                available: self.capacity.saturating_sub(aligned_off),
            });
        }
        self.offset = new_off;
        if self.offset > self.high_water {
            self.high_water = self.offset;
        }
        Ok(unsafe { self.base.add(aligned_off) })
    }

    /// Allocate `size` bytes with 16-byte alignment (PSP GE / VFPU requirement).
    pub fn alloc(&mut self, size: usize) -> Result<*mut u8, ArenaOutOfMemory> {
        self.alloc_aligned(size, 16)
    }

    /// Reset current offset to 0 (frees all allocations in O(1)).
    pub fn reset(&mut self) {
        self.offset = 0;
    }

    /// Reset both offset and high-water mark (e.g. on mission load).
    pub fn reset_mission(&mut self) {
        self.offset = 0;
        self.high_water = 0;
    }

    pub fn used(&self) -> usize {
        self.offset
    }

    pub fn remaining(&self) -> usize {
        self.capacity.saturating_sub(self.offset)
    }

    pub fn capacity(&self) -> usize {
        self.capacity
    }

    pub fn high_water_bytes(&self) -> usize {
        self.high_water
    }

    /// High-water mark rounded up to whole KiB (for `arena_high_water_kb`).
    pub fn high_water_kb(&self) -> u32 {
        ((self.high_water + 1023) / 1024) as u32
    }
}


/// Robust PSP-3000 64 MB RAM & 2 MB eDRAM VRAM memory budget snapshot (PLAN.md memory map).
#[derive(Clone, Copy, Debug, Default)]
pub struct Psp3000MemoryReport {
    pub full_40mb: bool,
    pub mission_arena_used_kb: u32,
    pub mission_arena_hw_kb: u32,
    pub mission_arena_cap_kb: u32,
    pub world_bytes: u32,
    pub shared_pack_kb: u32,
    pub profiler_kb: u32,
    pub input_kb: u32,
    pub display_block_cap_kb: u32,
    pub slot_a_used_kb: u32,
    pub slot_b_used_kb: u32,
    pub slot_cap_kb: u32,
    pub active_slot: u8,
    pub active_bsp: u16,
    pub kernel_total_free_kb: u32,
    pub kernel_max_free_kb: u32,
    pub vram_fb_depth_kb: u32,
    pub vram_bsp_tex_kb: u32,
    pub vram_shared_tex_kb: u32,
    pub vram_total_kb: u32,
    pub reload_drift_bytes: i32,
    pub bsp_switches: u32,
    pub last_stream_ms: f32,
    pub last_stream_mbps: f32,
    pub audio_bank_kb: u32,
    pub audio_stream_buf_kb: u32,
}

impl Psp3000MemoryReport {
    /// Verifies EVERY PSP-3000 64 MB RAM & 2 MB VRAM nominality invariant.
    pub fn is_nominal(&self) -> bool {
        let vram_used = self.vram_fb_depth_kb + self.vram_bsp_tex_kb + self.vram_shared_tex_kb;
        self.full_40mb
            && self.mission_arena_hw_kb <= 19_456
            && self.slot_a_used_kb <= 9_216
            && self.slot_b_used_kb <= 9_216
            && self.kernel_total_free_kb >= 6_144
            && vram_used <= self.vram_total_kb
            && self.reload_drift_bytes == 0
            && (self.audio_bank_kb + self.audio_stream_buf_kb) <= 5_120
    }

    pub fn write_report<W: Write>(&self, w: &mut W) -> core::fmt::Result {
        let vram_used = self.vram_fb_depth_kb + self.vram_bsp_tex_kb + self.vram_shared_tex_kb;
        let vram_free = self.vram_total_kb.saturating_sub(vram_used);
        writeln!(w, "=== PSP-3000 MEMORY & STREAMING REPORT ===")?;
        writeln!(w, "status={} full_40mb_mode={} reload_drift_bytes={}",
            if self.is_nominal() { "NOMINAL" } else { "WARNING" },
            self.full_40mb,
            self.reload_drift_bytes
        )?;
        writeln!(w, "RAM_MISSION_ARENA: used={}KB hw={}KB / {}KB (world={}B shared={}KB prof={}KB inp={}KB)",
            self.mission_arena_used_kb, self.mission_arena_hw_kb, self.mission_arena_cap_kb,
            self.world_bytes, self.shared_pack_kb, self.profiler_kb, self.input_kb
        )?;
        writeln!(w, "RAM_SECTION_SLOTS: slot_a={}KB slot_b={}KB / {}KB each (active_slot={} bsp={})",
            self.slot_a_used_kb, self.slot_b_used_kb, self.slot_cap_kb,
            if self.active_slot == 0 { 'A' } else { 'B' }, self.active_bsp
        )?;
        writeln!(w, "RAM_DISPLAY_LISTS: cap={}KB", self.display_block_cap_kb)?;
        writeln!(w, "RAM_KERNEL_RESERVE: total_free={}KB max_contig_free={}KB (budget >= 6144KB)",
            self.kernel_total_free_kb, self.kernel_max_free_kb
        )?;
        writeln!(w, "VRAM_2MB_EDRAM: fb_depth={}KB bsp_tex={}KB shared_tex={}KB used={}KB free={}KB / {}KB",
            self.vram_fb_depth_kb, self.vram_bsp_tex_kb, self.vram_shared_tex_kb,
            vram_used, vram_free, self.vram_total_kb
        )?;
        writeln!(w, "STREAMING: switches={} last_load_ms={:.2} last_read_mbps={:.2}",
            self.bsp_switches, self.last_stream_ms, self.last_stream_mbps
        )?;
        writeln!(w, "AUDIO_RAM_5MB: bank={}KB stream_bufs={}KB total={}KB / 5120KB",
            self.audio_bank_kb, self.audio_stream_buf_kb, self.audio_bank_kb + self.audio_stream_buf_kb
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn us_to_ms_conversion() {
        assert!((us_to_ms(0) - 0.0).abs() < 1e-6);
        assert!((us_to_ms(16_667) - 16.667).abs() < 1e-4);
        assert!((us_to_ms(33_333) - 33.333).abs() < 1e-4);
    }

    #[test]
    fn elapsed_us_handles_32bit_wrap() {
        let start = u32::MAX - 500;
        let end = 1000;
        assert_eq!(elapsed_us(start, end), 1501);
        assert_eq!(elapsed_us(100, 100), 0);
        assert_eq!(elapsed_us(100, 350), 250);
    }

    #[test]
    fn csv_row_has_14_fields() {
        let sample = FrameSample {
            frame: 42,
            vblanks: 2,
            cpu_sim_ms: 1.25,
            cpu_ai_ms: 0.0,
            cpu_script_ms: 0.0,
            cpu_list_ms: 0.75,
            ge_ms: 2.5,
            triangles: 1,
            far_tile_triangles: 0,
            texture_changes: 0,
            cpu_audio_ms: 0.0,
            audio_voices: 0,
            audio_underruns: 0,
            arena_high_water_kb: 256,
        };
        let mut buf = StackBuf::<256>::new();
        sample.write_csv_row(&mut buf).unwrap();
        let line = buf.as_str().trim_end();
        assert_eq!(line.split(',').count(), 14);
        assert!(line.starts_with("42,2,1.250,"));
        assert!(line.ends_with(",256"));
    }

    #[test]
    fn arena_enforces_16_byte_alignment_reset_and_oom() {
        let mut backing = [0u8; 256];
        let mut arena = Arena::from_slice(&mut backing);

        let p1 = arena.alloc(1).expect("first alloc");
        assert_eq!((p1 as usize) % 16, 0);
        let p2 = arena.alloc(13).expect("second alloc");
        assert_eq!((p2 as usize) % 16, 0);
        assert!((p2 as usize) >= (p1 as usize) + 16);

        let hw_before_oom = arena.high_water_bytes();
        let used_before_oom = arena.used();
        let err = arena.alloc(1024).unwrap_err();
        assert_eq!(err.requested, 1024);
        // OOM must not corrupt offset or high-water mark.
        assert_eq!(arena.used(), used_before_oom);
        assert_eq!(arena.high_water_bytes(), hw_before_oom);

        arena.reset();
        assert_eq!(arena.used(), 0);
        assert_eq!(arena.high_water_bytes(), hw_before_oom);

        arena.reset_mission();
        assert_eq!(arena.high_water_bytes(), 0);
        assert_eq!(arena.high_water_kb(), 0);
    }

    #[test]
    fn psp3000_memory_report_checks_nominality() {
        let mut r = Psp3000MemoryReport {
            full_40mb: true,
            mission_arena_used_kb: 2140,
            mission_arena_hw_kb: 2140,
            mission_arena_cap_kb: 19_456,
            world_bytes: 28_000,
            shared_pack_kb: 450,
            profiler_kb: 72,
            input_kb: 8,
            display_block_cap_kb: 3_072,
            slot_a_used_kb: 5050,
            slot_b_used_kb: 4800,
            slot_cap_kb: 9_216,
            active_slot: 0,
            active_bsp: 0,
            kernel_total_free_kb: 12_000,
            kernel_max_free_kb: 10_000,
            vram_fb_depth_kb: 816,
            vram_bsp_tex_kb: 76,
            vram_shared_tex_kb: 260,
            vram_total_kb: 2_048,
            reload_drift_bytes: 0,
            bsp_switches: 1,
            last_stream_ms: 42.5,
            last_stream_mbps: 115.0,
            audio_bank_kb: 440,
            audio_stream_buf_kb: 64,
        };
        assert!(r.is_nominal());
        let mut buf = StackBuf::<1024>::new();
        r.write_report(&mut buf).unwrap();
        assert!(buf.as_str().contains("status=NOMINAL"));
        r.kernel_total_free_kb = 4000;
        assert!(!r.is_nominal());
    }
}
