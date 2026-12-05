//! Phase 7 Audio Events, 3D Spatialization, 16-Voice Priority Allocator & Stream Ring Logic.
//!
//! Pure `#![no_std]`, zero `alloc`, zero `f64`. Shared directly with `halo-psp` and host CI tests:
//! - Step 7.5: Sound event queue (`AudioQueue`) + `sound_*` script helpers
//! - Step 7.6: 3D distance attenuation (`min_dist`..`max_dist`) & stereo pan from camera right vector
//! - Step 7.7: 16-voice priority allocator (never evicts Music / Dialogue streams)
//! - Step 7.8: Ring-buffer read/write/underrun state machine (tested with slow sources in CI)

use pack_format::{SoundClass, SoundId};

pub const MAX_AUDIO_EVENTS: usize = 32;
pub const MAX_VOICES: usize = 16;

#[derive(Clone, Copy, Debug)]
pub struct AudioEvent {
    pub sound_id: SoundId,
    pub pos: [f32; 3],
    pub is_2d: bool,
    pub volume: f32,
    pub is_stop: bool,
}

impl AudioEvent {
    pub const EMPTY: Self = Self {
        sound_id: SoundId::AssaultRifleFire,
        pos: [0.0; 3],
        is_2d: true,
        volume: 0.0,
        is_stop: false,
    };
}

pub struct AudioQueue {
    pub events: [AudioEvent; MAX_AUDIO_EVENTS],
    pub count: usize,
    pub class_gains: [f32; 10],
    pub music_playing: bool,
    pub dialog_intro_played: bool,
    pub dialog_combat_played: bool,
    pub footstep_timer: u8,
    pub shield_low_timer: u8,
    pub vehicle_engine_timer: u8,
    pub script_sound_calls: u32,
}

impl AudioQueue {
    pub const fn new() -> Self {
        Self {
            events: [AudioEvent::EMPTY; MAX_AUDIO_EVENTS],
            count: 0,
            class_gains: [1.0; 10],
            music_playing: false,
            dialog_intro_played: false,
            dialog_combat_played: false,
            footstep_timer: 0,
            shield_low_timer: 0,
            vehicle_engine_timer: 0,
            script_sound_calls: 0,
        }
    }

    #[inline]
    pub fn clear_tick(&mut self) {
        self.count = 0;
    }

    #[inline]
    pub fn push_2d(&mut self, sound_id: SoundId, volume: f32) {
        self.push(AudioEvent {
            sound_id,
            pos: [0.0; 3],
            is_2d: true,
            volume,
            is_stop: false,
        });
    }

    #[inline]
    pub fn push_3d(&mut self, sound_id: SoundId, pos: [f32; 3], volume: f32) {
        self.push(AudioEvent {
            sound_id,
            pos,
            is_2d: false,
            volume,
            is_stop: false,
        });
    }

    #[inline]
    pub fn push_stop(&mut self, sound_id: SoundId) {
        self.push(AudioEvent {
            sound_id,
            pos: [0.0; 3],
            is_2d: true,
            volume: 0.0,
            is_stop: true,
        });
    }

    #[inline]
    pub fn push(&mut self, mut ev: AudioEvent) {
        if self.count >= MAX_AUDIO_EVENTS {
            return;
        }
        let cls_idx = (ev.sound_id.default_class() as usize).min(9);
        if !ev.is_stop {
            ev.volume = (ev.volume * self.class_gains[cls_idx]).clamp(0.0, 1.0);
            if ev.volume <= 0.001 {
                return;
            }
        }
        self.events[self.count] = ev;
        self.count += 1;
    }

    #[inline]
    pub fn slice(&self) -> &[AudioEvent] {
        &self.events[..self.count]
    }

    // --- Step 7.5: Ported HaloScript `sound_*` family ---

    pub fn script_sound_impulse_start(&mut self, sound_id: SoundId, pos: Option<[f32; 3]>, gain: f32) {
        self.script_sound_calls = self.script_sound_calls.wrapping_add(1);
        match pos {
            Some(p) => self.push_3d(sound_id, p, gain),
            None => self.push_2d(sound_id, gain),
        }
    }

    pub fn script_sound_looping_start(&mut self, sound_id: SoundId, gain: f32) {
        self.script_sound_calls = self.script_sound_calls.wrapping_add(1);
        if matches!(sound_id, SoundId::MusicLoop) {
            self.music_playing = true;
        }
        self.push_2d(sound_id, gain);
    }

    pub fn script_sound_looping_stop(&mut self, sound_id: SoundId) {
        self.script_sound_calls = self.script_sound_calls.wrapping_add(1);
        if matches!(sound_id, SoundId::MusicLoop) {
            self.music_playing = false;
        }
        self.push_stop(sound_id);
    }

    pub fn script_sound_class_set_gain(&mut self, class: SoundClass, gain: f32) {
        self.script_sound_calls = self.script_sound_calls.wrapping_add(1);
        let idx = (class as usize).min(9);
        self.class_gains[idx] = gain.clamp(0.0, 1.0);
    }
}

/// Step 7.6: OpenCE/Halo 3D attenuation and stereo pan.
///
/// - Inside `min_dist`: full volume (`base_vol`).
/// - Past `max_dist`: `0.0` (completely silent).
/// - `pan`: `-1.0` (full left) to `+1.0` (full right), derived from dot(dir_to_sound, listener_right).
#[inline]
pub fn compute_spatial_gain_pan(
    listener_pos: [f32; 3],
    listener_right: [f32; 3],
    sound_pos: [f32; 3],
    min_dist: f32,
    max_dist: f32,
    is_2d: bool,
    base_vol: f32,
) -> (f32, f32) {
    let vol = base_vol.clamp(0.0, 1.0);
    if is_2d || max_dist <= 0.0 || max_dist <= min_dist {
        return (vol, 0.0);
    }
    let dx = sound_pos[0] - listener_pos[0];
    let dy = sound_pos[1] - listener_pos[1];
    let dz = sound_pos[2] - listener_pos[2];
    let dist_sq = dx * dx + dy * dy + dz * dz;
    if dist_sq >= max_dist * max_dist {
        return (0.0, 0.0);
    }
    let dist = crate::sqrtf_approx(dist_sq);
    let gain = if dist <= min_dist {
        vol
    } else {
        let t = ((dist - min_dist) / (max_dist - min_dist)).clamp(0.0, 1.0);
        // Smooth Halo perceptual falloff: 1.0 at min_dist -> 0.0 at max_dist
        let atten = (1.0 - t) * (1.0 - 0.5 * t);
        (vol * atten).clamp(0.0, 1.0)
    };
    let pan = if dist > 0.05 {
        let inv = 1.0 / dist;
        let dot = (dx * listener_right[0] + dy * listener_right[1] + dz * listener_right[2]) * inv;
        dot.clamp(-1.0, 1.0)
    } else {
        0.0
    };
    (gain, pan)
}

/// Convert `(gain, pan)` into Q15 `(left_gain, right_gain)` (`0..=32768`) using constant-power-like pan law.
#[inline]
pub fn gain_pan_to_q15(gain: f32, pan: f32) -> (i32, i32) {
    let g = gain.clamp(0.0, 1.0);
    let p = pan.clamp(-1.0, 1.0);
    // p = -1 -> L=1.0, R=0.0; p = 0 -> L=0.707, R=0.707 (or L=1, R=1 scaled cleanly); p = +1 -> L=0, R=1
    let l = g * (0.5 * (1.0 - p)).min(1.0);
    let r = g * (0.5 * (1.0 + p)).min(1.0);
    // Boost center slightly so center sounds stay punchy while hard-panned sounds never clip
    let boost = 1.414_213_5f32;
    let lq = ((l * boost).min(1.0) * 32767.0) as i32;
    let rq = ((r * boost).min(1.0) * 32767.0) as i32;
    (lq.clamp(0, 32767), rq.clamp(0, 32767))
}

/// Metadata slot for Step 7.7's 16-voice priority allocator.
#[derive(Clone, Copy, Debug)]
pub struct VoiceSlotMeta {
    pub active: bool,
    pub sound_id: SoundId,
    pub class: SoundClass,
    pub is_stream: bool,
    pub effective_vol: f32,
    pub pan: f32,
    pub started_tick: u32,
}

impl VoiceSlotMeta {
    pub const EMPTY: Self = Self {
        active: false,
        sound_id: SoundId::AssaultRifleFire,
        class: SoundClass::Footstep,
        is_stream: false,
        effective_vol: 0.0,
        pan: 0.0,
        started_tick: 0,
    };

    #[inline]
    pub fn sort_key(&self) -> (u8, i32, u32) {
        (
            self.class.priority_rank(),
            (self.effective_vol * 1000.0) as i32,
            self.started_tick,
        )
    }
}

/// Pure `#![no_std]` 16-voice priority allocator (Step 7.7).
///
/// Rules:
/// - Plays at most `MAX_VOICES` (16) simultaneous voices.
/// - Music and Dialogue streams (`is_stream || class.is_protected_stream()`) are NEVER evicted.
/// - When full, a new sound evicts the weakest non-stream voice only if it has higher `(class_rank, effective_vol)`.
pub struct VoiceAllocator {
    pub slots: [VoiceSlotMeta; MAX_VOICES],
}

impl VoiceAllocator {
    pub const fn new() -> Self {
        Self {
            slots: [VoiceSlotMeta::EMPTY; MAX_VOICES],
        }
    }

    pub fn active_count(&self) -> usize {
        self.slots.iter().filter(|s| s.active).count()
    }

    pub fn release(&mut self, slot_idx: usize) {
        if slot_idx < MAX_VOICES {
            self.slots[slot_idx].active = false;
        }
    }

    pub fn allocate(
        &mut self,
        sound_id: SoundId,
        class: SoundClass,
        is_stream: bool,
        effective_vol: f32,
        pan: f32,
        tick: u32,
    ) -> Option<usize> {
        let incoming = VoiceSlotMeta {
            active: true,
            sound_id,
            class,
            is_stream: is_stream || class.is_protected_stream(),
            effective_vol: effective_vol.clamp(0.0, 1.0),
            pan: pan.clamp(-1.0, 1.0),
            started_tick: tick,
        };

        // 1. Free slot first
        for (i, s) in self.slots.iter_mut().enumerate() {
            if !s.active {
                *s = incoming;
                return Some(i);
            }
        }

        // 2. Find weakest evictable (non-stream, non-protected) slot
        let mut victim: Option<usize> = None;
        let mut victim_key = (u8::MAX, i32::MAX, u32::MAX);
        for (i, s) in self.slots.iter().enumerate() {
            if s.is_stream || s.class.is_protected_stream() {
                continue;
            }
            let k = s.sort_key();
            if k < victim_key {
                victim_key = k;
                victim = Some(i);
            }
        }

        let vi = victim?;
        // Streams always win over evictable SFX; non-streams must outrank (or beat volume of) victim.
        let in_key = incoming.sort_key();
        if incoming.is_stream || (in_key.0, in_key.1) >= (victim_key.0, victim_key.1) {
            self.slots[vi] = incoming;
            Some(vi)
        } else {
            None
        }
    }
}

/// Step 7.8: Pure `#![no_std]` ring buffer state machine for Memory Stick ADPCM streaming.
///
/// Tracks available bytes, wrap-around writes/reads, and exact `underruns` when the mixer
/// requests a block before the reader thread has refilled the buffer.
pub struct StreamRingBuffer<const N: usize> {
    pub buf: [u8; N],
    pub read_pos: usize,
    pub write_pos: usize,
    pub used: usize,
    pub underruns: u32,
}

impl<const N: usize> StreamRingBuffer<N> {
    pub const fn new() -> Self {
        Self {
            buf: [0u8; N],
            read_pos: 0,
            write_pos: 0,
            used: 0,
            underruns: 0,
        }
    }

    pub fn reset(&mut self) {
        self.read_pos = 0;
        self.write_pos = 0;
        self.used = 0;
    }

    #[inline]
    pub fn available(&self) -> usize {
        self.used
    }

    #[inline]
    pub fn free_space(&self) -> usize {
        N - self.used
    }

    /// Push bytes into the ring buffer, returning how many bytes were written.
    pub fn push(&mut self, data: &[u8]) -> usize {
        let to_write = data.len().min(self.free_space());
        if to_write == 0 {
            return 0;
        }
        let first = (N - self.write_pos).min(to_write);
        self.buf[self.write_pos..self.write_pos + first].copy_from_slice(&data[..first]);
        let rem = to_write - first;
        if rem > 0 {
            self.buf[..rem].copy_from_slice(&data[first..to_write]);
        }
        self.write_pos = (self.write_pos + to_write) % N;
        self.used += to_write;
        to_write
    }

    /// Pop an exact block of `out.len()` bytes. If insufficient bytes are buffered,
    /// increments `underruns` and returns `false` (leaving `out` untouched).
    pub fn pop_exact(&mut self, out: &mut [u8]) -> bool {
        let need = out.len();
        if self.used < need {
            self.underruns = self.underruns.wrapping_add(1);
            return false;
        }
        let first = (N - self.read_pos).min(need);
        out[..first].copy_from_slice(&self.buf[self.read_pos..self.read_pos + first]);
        let rem = need - first;
        if rem > 0 {
            out[first..need].copy_from_slice(&self.buf[..rem]);
        }
        self.read_pos = (self.read_pos + need) % N;
        self.used -= need;
        true
    }
}

#[cfg(test)]
mod phase7_audio_sim_tests {
    use super::*;

    #[test]
    fn step_7_6_spatial_attenuation_and_pan() {
        let listener = [0.0, 0.0, 0.0];
        let right = [0.0, -1.0, 0.0]; // facing +X, right is -Y in Halo Z-up

        // Inside min_dist (3.0 m) -> full volume
        let (g_in, _) = compute_spatial_gain_pan(listener, right, [1.5, 0.0, 0.0], 3.0, 30.0, false, 1.0);
        assert!((g_in - 1.0).abs() < 1e-5, "inside min_dist should be full vol, got {g_in}");

        // Past max_dist (30.0 m) -> silent (0.0)
        let (g_out, _) = compute_spatial_gain_pan(listener, right, [35.0, 0.0, 0.0], 3.0, 30.0, false, 1.0);
        assert_eq!(g_out, 0.0, "past max_dist must be silent");

        // Sound strictly to the right (-Y) -> pan = +1.0, R > L
        let (g_r, p_r) = compute_spatial_gain_pan(listener, right, [0.0, -10.0, 0.0], 3.0, 30.0, false, 1.0);
        assert!(g_r > 0.1 && g_r < 1.0);
        assert!((p_r - 1.0).abs() < 1e-4, "right sound should pan +1.0, got {p_r}");
        let (lq, rq) = gain_pan_to_q15(g_r, p_r);
        assert!(rq > lq && lq == 0);

        // Sound strictly to the left (+Y) -> pan = -1.0, L > R
        let (g_l, p_l) = compute_spatial_gain_pan(listener, right, [0.0, 10.0, 0.0], 3.0, 30.0, false, 1.0);
        assert!((p_l + 1.0).abs() < 1e-4, "left sound should pan -1.0, got {p_l}");
        let (lq2, rq2) = gain_pan_to_q15(g_l, p_l);
        assert!(lq2 > rq2 && rq2 == 0);
    }

    #[test]
    fn step_7_7_20_sounds_pick_top_16_and_never_evict_streams() {
        let mut alloc = VoiceAllocator::new();
        // Start 2 protected streams (Music + Dialogue)
        assert!(alloc.allocate(SoundId::MusicLoop, SoundClass::Music, true, 0.8, 0.0, 1).is_some());
        assert!(alloc.allocate(SoundId::DialogIntro, SoundClass::Dialogue, true, 1.0, 0.0, 2).is_some());

        // Start 8 low-priority footsteps
        for i in 0..8 {
            assert!(alloc.allocate(SoundId::Footstep, SoundClass::Footstep, false, 0.3 + i as f32 * 0.05, 0.0, 10 + i).is_some());
        }
        // Start 6 mid-priority AI weapons
        for i in 0..6 {
            assert!(alloc.allocate(SoundId::PlasmaRifleFire, SoundClass::AiWeapon, false, 0.7, 0.0, 20 + i).is_some());
        }
        assert_eq!(alloc.active_count(), 16);

        // Now start 4 high-priority PlayerWeapon / Explosion sounds -> total 20 sounds started!
        for i in 0..4 {
            let sid = if i < 2 { SoundId::AssaultRifleFire } else { SoundId::FragExplode };
            let cls = sid.default_class();
            assert!(alloc.allocate(sid, cls, false, 1.0, 0.0, 30 + i).is_some());
        }

        // Verify: still exactly 16 voices; Music + Dialogue streams survived; all 4 high-priority sounds survived;
        // 4 lowest-volume footsteps were evicted!
        assert_eq!(alloc.active_count(), 16);
        let has_music = alloc.slots.iter().any(|s| s.active && s.sound_id == SoundId::MusicLoop);
        let has_dialog = alloc.slots.iter().any(|s| s.active && s.sound_id == SoundId::DialogIntro);
        let footsteps_left = alloc.slots.iter().filter(|s| s.active && s.class == SoundClass::Footstep).count();
        let high_prio = alloc.slots.iter().filter(|s| s.active && matches!(s.class, SoundClass::PlayerWeapon | SoundClass::Explosion)).count();
        assert!(has_music && has_dialog, "streams must never be evicted");
        assert_eq!(high_prio, 4, "all 4 high-priority sounds must play");
        assert_eq!(footsteps_left, 4, "exact 4 weakest footsteps should be evicted");
    }

    #[test]
    fn step_7_8_ring_buffer_counts_slow_source_underruns() {
        let mut ring = StreamRingBuffer::<256>::new();
        let src = [0xABu8; 72];
        // Feed only 1 stereo ADPCM block (72 bytes)
        assert_eq!(ring.push(&src), 72);
        let mut out = [0u8; 72];
        // First read succeeds, 0 underruns
        assert!(ring.pop_exact(&mut out));
        assert_eq!(ring.underruns, 0);
        // Slow source hasn't refilled -> next 3 reads record 3 exact underruns!
        assert!(!ring.pop_exact(&mut out));
        assert!(!ring.pop_exact(&mut out));
        assert!(!ring.pop_exact(&mut out));
        assert_eq!(ring.underruns, 3);
        // Wrap-around push & pop test
        let chunk = [0x5Au8; 180];
        assert_eq!(ring.push(&chunk), 180);
        assert!(ring.pop_exact(&mut out));
        assert_eq!(out[0], 0x5A);
        assert_eq!(ring.underruns, 3);
    }
}
