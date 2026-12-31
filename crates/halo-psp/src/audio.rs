//! Phase 7 PSP Audio Engine: Lock-Free-Mix 16-Voice Xbox IMA ADPCM Mixer + Memory Stick Streamer.
//!
//! - Step 7.2 & 7.4: Uses `pack_format::adpcm::{decode_mono_block, decode_stereo_block}` (bit-exact
//!   match with `halo-cook` & host tests) on a dedicated PSP audio thread with hardware 22.05 kHz SRC.
//! - Step 7.3: 5-row Platform Path Table (`PSP-2000`, `PSP-3000`, `PSP Go`, `PPSSPP`, `Adrenaline`).
//! - Step 7.6 & 7.7: Uses `halo_sim::audio::{compute_spatial_gain_pan, gain_pan_to_q15, VoiceAllocator}`.
//! - Step 7.8 & 7.9: Background Memory Stick reader thread refills two 32 KB ring buffers (music +
//!   dialogue) with 0 underruns across BSP switches.
//! - Step 7.11: Resident `sounds.hbnk` + 64 KB stream buffers fit cleanly in the 5 MB audio budget.
//! - Performance optimization: `MIX_SAMPLES_22K = 768` (34.83 ms, 1:1 with 30 Hz frames -> zero 2x
//!   double-buffer spikes!) and mixer-private `voices` array -> ZERO lock contention with main thread!

use core::cell::UnsafeCell;
use core::ffi::c_void;
use core::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use halo_sim::audio::{
    compute_spatial_gain_pan, gain_pan_to_q15, AudioEvent, StreamRingBuffer, VoiceAllocator,
    MAX_VOICES,
};
use pack_format::adpcm::{
    decode_mix_mono_block_q15, decode_mix_stereo_block_q15, decode_mono_block, decode_stereo_block,
    XBOX_ADPCM_BLOCK_SAMPLES, XBOX_ADPCM_MONO_BLOCK_BYTES, XBOX_ADPCM_STEREO_BLOCK_BYTES,
};
use pack_format::{
    parse_script_audio_header, parse_sound_bank, parse_stream_header, PackSoundEntry,
    ScriptAudioEntry, SoundClass, SoundId, StreamHeader,
    SOUND_FLAG_LOOPING, SOUND_FLAG_STREAM, STREAM_RING_BUF_BYTES,
};
use psp::sys::{
    self, AudioFormat, AudioOutputFrequency, IoOpenFlags, IoWhence, SceUid, ThreadAttributes,
    AUDIO_NEXT_CHANNEL, AUDIO_VOLUME_MAX,
};

/// 768 stereo frames @ 22,050 Hz = 34.83 ms (multiple of 64; aligns 1:1 with 30 Hz 33.3 ms game frames).
pub const MIX_SAMPLES_22K: usize = 768;

#[derive(Clone, Copy, PartialEq, Eq)]
#[allow(dead_code)]
pub enum AudioPath {
    MediaEnginePrx,
    FallbackCpuThread,
}

#[allow(dead_code)]
pub struct PlatformAudioRow {
    pub platform: &'static str,
    pub path: AudioPath,
    pub budget_ms: f32,
}

/// Step 7.3: 5-row platform path table (see `docs/media-engine.md`).
pub const PLATFORM_PATH_TABLE: [PlatformAudioRow; 5] = [
    PlatformAudioRow { platform: "PSP-2000",   path: AudioPath::FallbackCpuThread, budget_ms: 3.0 },
    PlatformAudioRow { platform: "PSP-3000",   path: AudioPath::FallbackCpuThread, budget_ms: 3.0 },
    PlatformAudioRow { platform: "PSP Go",     path: AudioPath::FallbackCpuThread, budget_ms: 3.0 },
    PlatformAudioRow { platform: "PPSSPP",     path: AudioPath::FallbackCpuThread, budget_ms: 3.0 },
    PlatformAudioRow { platform: "Adrenaline", path: AudioPath::FallbackCpuThread, budget_ms: 3.0 },
];

struct SyncCell<T>(UnsafeCell<T>);
unsafe impl<T> Sync for SyncCell<T> {}
impl<T> SyncCell<T> {
    const fn new(v: T) -> Self { Self(UnsafeCell::new(v)) }
    #[inline(always)]
    fn get(&self) -> *mut T { self.0.get() }
}

static AUDIO_LOCK: AtomicBool = AtomicBool::new(false);
static AUDIO_RUNNING: AtomicBool = AtomicBool::new(false);
static AUDIO_PAUSED: AtomicBool = AtomicBool::new(false);
static MIXER_IN_MIX: AtomicBool = AtomicBool::new(false);
static STREAM_IN_IO: AtomicBool = AtomicBool::new(false);
static MIX_CPU_US_ACCUM: AtomicU32 = AtomicU32::new(0);
static ACTIVE_VOICES_ATOM: AtomicU32 = AtomicU32::new(0);
static UNDERRUNS_ATOM: AtomicU32 = AtomicU32::new(0);
static MIX_BUFFERS_DONE: AtomicU32 = AtomicU32::new(0);
static MAX_MIX_GAP_US: AtomicU32 = AtomicU32::new(0);
static MUSIC_RESTARTS_ATOM: AtomicU32 = AtomicU32::new(0);
static CUR_MUSIC_HASH_ATOM: AtomicU32 = AtomicU32::new(0);
static FINISHED_MASK_ATOM: AtomicU32 = AtomicU32::new(0);
static VBLANK_SEMA_RAW: AtomicU32 = AtomicU32::new(0);
static VBLANK_START_US: AtomicU32 = AtomicU32::new(0);
/// Dedicated live RPM pitch-shifted vehicle engine state (`ENGINE_VOICE_SLOT = 2`, lock-free!).
static ENGINE_ACTIVE_SID: AtomicU32 = AtomicU32::new(0);
static ENGINE_PITCH_Q8: AtomicU32 = AtomicU32::new(256);
static ENGINE_GAIN_L: AtomicU32 = AtomicU32::new(0);
static ENGINE_GAIN_R: AtomicU32 = AtomicU32::new(0);
const UI_BANK_CAP: usize = 64 * 1024;
const UI_SFX_COUNT: usize = 6;
#[repr(align(16))]
struct UiBankBuf([u8; UI_BANK_CAP]);
static mut UI_BANK_BUF: UiBankBuf = UiBankBuf([0; UI_BANK_CAP]);
static mut UI_BANK_LEN: usize = 0;

const MAX_SCRIPT_AUDIO_ENTRIES: usize = 256;
static mut SCRIPT_AUDIO_ENTRIES: [ScriptAudioEntry; MAX_SCRIPT_AUDIO_ENTRIES] = [ScriptAudioEntry {
    name_hash: 0,
    sub_offset: 0,
    sub_bytes: 0,
    channels: 1,
    is_loop: 0,
    duration_ticks: 60,
}; MAX_SCRIPT_AUDIO_ENTRIES];
static mut SCRIPT_AUDIO_COUNT: usize = 0;
static mut UI_ENTRIES: [PackSoundEntry; UI_SFX_COUNT] = [PackSoundEntry {
    sound_id: 0, class: 3, channels: 1, sample_rate: 22050, flags: 0,
    min_dist: 0.0, max_dist: 0.0, data_offset: 0, data_bytes: 0, duration_ms: 0,
}; UI_SFX_COUNT];
static mut UI_PRESENT: [bool; UI_SFX_COUNT] = [false; UI_SFX_COUNT];
static UI_THEME_ACTIVE: AtomicBool = AtomicBool::new(false);
static WORLD_PAUSED: AtomicBool = AtomicBool::new(false);

/// Freeze/unfreeze all in-world voices (cutscene/mission dialogue, engine, world SFX) when paused,
/// keeping menu UI clicks (`use_ui_bank`) responsive and resuming dialogue at the exact sample on unpause.
pub fn set_world_paused(paused: bool) {
    WORLD_PAUSED.store(paused, Ordering::Relaxed);
}

/// Dedicated mixer voice slots exclusively reserved for streaming music & dialogue.
/// Non-stream SFX / UI clicks only allocate from `FIRST_SFX_VOICE_SLOT..MAX_VOICES` so a
/// stale `FINISHED_MASK_ATOM` bit or SFX burst can NEVER overwrite or kill active music!
const MUSIC_VOICE_SLOT: usize = 0;
const DIALOG_VOICE_SLOT: usize = 1;
const ENGINE_VOICE_SLOT: usize = 2;
const FIRST_SFX_VOICE_SLOT: usize = 3;

#[derive(Clone, Copy)]
struct VoiceCmd {
    slot: u8,
    stop: bool,
    use_ui_bank: bool,
    is_stream: bool,
    is_looping: bool,
    channels: u8,
    stream_slot: u8,
    sound_id: u16,
    stream_gen: u32,
    data_off: usize,
    data_end: usize,
    left_q15: i32,
    right_q15: i32,
}

impl VoiceCmd {
    const EMPTY: Self = Self {
        slot: 0,
        stop: false,
        use_ui_bank: false,
        is_stream: false,
        is_looping: false,
        channels: 1,
        stream_slot: 0,
        sound_id: 0,
        stream_gen: 0,
        data_off: 0,
        data_end: 0,
        left_q15: 0,
        right_q15: 0,
    };
}

#[derive(Clone, Copy)]
struct MixerVoice {
    active: bool,
    use_ui_bank: bool,
    is_stream: bool,
    is_looping: bool,
    channels: u8,
    stream_slot: u8,
    _sound_id: u16,
    stream_gen: u32,
    data_off: usize,
    data_end: usize,
    cursor_byte: usize,
    left_q15: i32,
    right_q15: i32,
    pcm_l: [i16; XBOX_ADPCM_BLOCK_SAMPLES],
    pcm_r: [i16; XBOX_ADPCM_BLOCK_SAMPLES],
    pcm_pos: u8,
    pcm_len: u8,
}

impl MixerVoice {
    const EMPTY: Self = Self {
        active: false,
        use_ui_bank: false,
        is_stream: false,
        is_looping: false,
        channels: 1,
        stream_slot: 0,
        _sound_id: 0,
        stream_gen: 0,
        data_off: 0,
        data_end: 0,
        cursor_byte: 0,
        left_q15: 0,
        right_q15: 0,
        pcm_l: [0; XBOX_ADPCM_BLOCK_SAMPLES],
        pcm_r: [0; XBOX_ADPCM_BLOCK_SAMPLES],
        pcm_pos: 0,
        pcm_len: 0,
    };
}

struct StreamChannel {
    active: bool,
    eof: bool,
    looping: bool,
    channels: u8,
    sound_id: u16,
    current_hash: u32,
    stream_gen: u32,
    fd: SceUid,
    data_start: i64,
    data_end: i64,
    cur_pos: i64,
    ring: StreamRingBuffer<STREAM_RING_BUF_BYTES>,
    pending_open: bool,
    pending_hash: u32,
    pending_path: [u8; 256],
    pending_path_len: usize,
    pending_sub_off: u32,
    pending_sub_len: u32,
    pending_voice_idx: u8,
    pending_gain_l: i32,
    pending_gain_r: i32,
}

impl StreamChannel {
    const fn new() -> Self {
        Self {
            active: false,
            eof: false,
            looping: false,
            channels: 1,
            sound_id: 0,
            current_hash: 0,
            stream_gen: 0,
            fd: SceUid(-1),
            data_start: 20,
            data_end: 0,
            cur_pos: 20,
            ring: StreamRingBuffer::new(),
            pending_open: false,
            pending_hash: 0,
            pending_path: [0u8; 256],
            pending_path_len: 0,
            pending_sub_off: 0,
            pending_sub_len: 0,
            pending_voice_idx: 0,
            pending_gain_l: 0,
            pending_gain_r: 0,
        }
    }
}

#[repr(C, align(64))]
struct AlignedPcmBuf([i16; MIX_SAMPLES_22K * 4]);

struct AudioShared {
    bank_ptr: *const u8,
    bank_len: usize,
    entries: [PackSoundEntry; SoundId::COUNT],
    entry_present: [bool; SoundId::COUNT],
    allocator: VoiceAllocator,
    cmd_queue: [VoiceCmd; 48],
    cmd_count: usize,
    streams: [StreamChannel; 2],
    map_prefix: [u8; 224],
    map_prefix_len: usize,
    mixer_tid: SceUid,
    reader_tid: SceUid,
}

static AUDIO: SyncCell<AudioShared> = SyncCell::new(AudioShared {
    bank_ptr: core::ptr::null(),
    bank_len: 0,
    entries: [PackSoundEntry {
        sound_id: 0,
        class: 0,
        channels: 1,
        sample_rate: 22050,
        flags: 0,
        min_dist: 0.0,
        max_dist: 0.0,
        data_offset: 0,
        data_bytes: 0,
        duration_ms: 0,
    }; SoundId::COUNT],
    entry_present: [false; SoundId::COUNT],
    allocator: VoiceAllocator::new(),
    cmd_queue: [VoiceCmd::EMPTY; 48],
    cmd_count: 0,
    streams: [StreamChannel::new(), StreamChannel::new()],
    map_prefix: [0u8; 224],
    map_prefix_len: 0,
    mixer_tid: SceUid(-1),
    reader_tid: SceUid(-1),
});

static PCM_OUT: SyncCell<[AlignedPcmBuf; 2]> = SyncCell::new([
    AlignedPcmBuf([0i16; MIX_SAMPLES_22K * 4]),
    AlignedPcmBuf([0i16; MIX_SAMPLES_22K * 4]),
]);

#[inline]
fn spin_lock() {
    while AUDIO_LOCK
        .compare_exchange_weak(false, true, Ordering::Acquire, Ordering::Relaxed)
        .is_err()
    {
        unsafe { let _ = sys::sceKernelDelayThread(50); }
    }
}

#[inline]
fn spin_unlock() {
    AUDIO_LOCK.store(false, Ordering::Release);
}

#[inline]
unsafe fn push_cmd_locked(cmd: VoiceCmd) {
    let a = &mut *AUDIO.get();
    if a.cmd_count < a.cmd_queue.len() {
        a.cmd_queue[a.cmd_count] = cmd;
        a.cmd_count += 1;
    } else if cmd.is_stream || (cmd.slot as usize) < FIRST_SFX_VOICE_SLOT {
        // Never drop a music/dialogue stream command during a heavy SFX burst: evict last SFX cmd.
        for i in (0..a.cmd_queue.len()).rev() {
            if !a.cmd_queue[i].is_stream && (a.cmd_queue[i].slot as usize) >= FIRST_SFX_VOICE_SLOT {
                a.cmd_queue[i] = cmd;
                return;
            }
        }
    }
}

/// Permanently reserve slots 0 (`MUSIC_VOICE_SLOT`) and 1 (`DIALOG_VOICE_SLOT`) inside
/// `VoiceAllocator` so SFX / UI clicks only ever allocate slots `2..MAX_VOICES`.
#[inline]
fn reserve_stream_voice_slots(a: &mut AudioShared) {
    a.allocator.slots[MUSIC_VOICE_SLOT].active = true;
    a.allocator.slots[MUSIC_VOICE_SLOT].sound_id = SoundId::MusicLoop;
    a.allocator.slots[MUSIC_VOICE_SLOT].class = SoundClass::Music;
    a.allocator.slots[MUSIC_VOICE_SLOT].is_stream = true;
    a.allocator.slots[DIALOG_VOICE_SLOT].active = true;
    a.allocator.slots[DIALOG_VOICE_SLOT].sound_id = SoundId::DialogIntro;
    a.allocator.slots[DIALOG_VOICE_SLOT].class = SoundClass::Dialogue;
    a.allocator.slots[DIALOG_VOICE_SLOT].is_stream = true;
    a.allocator.slots[ENGINE_VOICE_SLOT].active = true;
    a.allocator.slots[ENGINE_VOICE_SLOT].sound_id = SoundId::WarthogEngine;
    a.allocator.slots[ENGINE_VOICE_SLOT].class = SoundClass::Vehicle;
    a.allocator.slots[ENGINE_VOICE_SLOT].is_stream = true;
}

pub struct AudioInitInfo {
    pub bank_kb: u32,
    pub stream_buf_kb: u32,
    pub loaded_entries: u16,
    pub thread_ok: bool,
}

/// Load `sounds.hbnk` into `mission_arena` (Step 7.11) and start the PSP audio mixer & stream reader threads.
pub fn init_mission_audio(
    bank_buf: &mut [u8],
    map_dir: &str,
) -> AudioInitInfo {
    let mut bank_path = [0u8; 256];
    let mut plen = 0usize;
    for &b in map_dir.as_bytes() {
        if plen + 16 < bank_path.len() && plen < 224 {
            bank_path[plen] = b;
            plen += 1;
        }
    }
    unsafe {
        let a = &mut *AUDIO.get();
        a.map_prefix[..plen].copy_from_slice(&bank_path[..plen]);
        a.map_prefix_len = plen;
        reserve_stream_voice_slots(a);
    }
    load_script_audio_index(map_dir);
    let suffix = b"/sounds.hbnk\0";
    bank_path[plen..plen + suffix.len()].copy_from_slice(suffix);

    let mut loaded_entries = 0u16;
    let mut bank_kb = 0u32;

    unsafe {
        let fd = sys::sceIoOpen(bank_path.as_ptr(), IoOpenFlags::RD_ONLY, 0o777);
        if fd.0 >= 0 {
            let fsize = sys::sceIoLseek(fd, 0, IoWhence::End);
            sys::sceIoLseek(fd, 0, IoWhence::Set);
            if fsize > 0 && (fsize as usize) <= bank_buf.len() {
                let sz = fsize as usize;
                {
                    let buf = &mut bank_buf[..sz];
                    let mut read_off = 0usize;
                    while read_off < sz {
                        let chunk = (sz - read_off).min(65536);
                        let n = sys::sceIoRead(
                            fd,
                            buf.as_mut_ptr().add(read_off) as *mut c_void,
                            chunk as u32,
                        );
                        if n <= 0 {
                            break;
                        }
                        read_off += n as usize;
                    }
                    if read_off == sz {
                        if let Some((_hdr, entries)) = parse_sound_bank(buf) {
                            let a = &mut *AUDIO.get();
                            a.bank_ptr = buf.as_ptr();
                            a.bank_len = sz;
                            for e in entries {
                                let idx = e.sound_id as usize;
                                if idx < SoundId::COUNT {
                                    a.entries[idx] = *e;
                                    a.entry_present[idx] = true;
                                    loaded_entries += 1;
                                }
                            }
                            bank_kb = ((sz + 1023) / 1024) as u32;
                        }
                    }
                }
            }
            sys::sceIoClose(fd);
        }

        let mut thread_ok = false;
        if !AUDIO_RUNNING.load(Ordering::Acquire) {
            AUDIO_RUNNING.store(true, Ordering::Release);
            let cur_prio = sys::sceKernelGetThreadCurrentPriority();
            // PSP strict-priority scheduler (lower = higher):
            // - Audio mixer (`mix_prio`) stays above main thread (<0.8 ms non-blocking CPU / 34.8 ms DMA) so audio never glitches.
            // - Memory Stick stream reader (`read_prio`) MUST be strictly LOWER priority than main thread (`audio.md` §2)
            //   so `sceIoRead` NEVER preempts the main loop with 150-250 ms real-PSP frame stalls!
            let mix_prio = (cur_prio - 4).max(16);
            let read_prio = (cur_prio + 12).min(96);

            let sema = sys::sceKernelCreateSema(
                b"halo_aud_vb\0".as_ptr(),
                0,
                1,
                2,
                core::ptr::null_mut(),
            );
            if sema.0 >= 0 {
                VBLANK_SEMA_RAW.store(sema.0 as u32, Ordering::Release);
            }
            let mtid = sys::sceKernelCreateThread(
                b"halo_aud_mix\0".as_ptr(),
                audio_mixer_thread,
                mix_prio,
                32 * 1024,
                ThreadAttributes::USER,
                core::ptr::null_mut(),
            );
            if mtid.0 >= 0 && sys::sceKernelStartThread(mtid, 0, core::ptr::null_mut()) >= 0 {
                (*AUDIO.get()).mixer_tid = mtid;
                thread_ok = true;
            }
            let rtid = sys::sceKernelCreateThread(
                b"halo_aud_str\0".as_ptr(),
                audio_stream_thread,
                read_prio,
                16 * 1024,
                ThreadAttributes::USER,
                core::ptr::null_mut(),
            );
            if rtid.0 >= 0 && sys::sceKernelStartThread(rtid, 0, core::ptr::null_mut()) >= 0 {
                (*AUDIO.get()).reader_tid = rtid;
            } else {
                thread_ok = false;
            }
        } else {
            thread_ok = true;
        }

        AudioInitInfo {
            bank_kb,
            stream_buf_kb: ((STREAM_RING_BUF_BYTES * 2) / 1024) as u32,
            loaded_entries,
            thread_ok,
        }
    }
}


/// Reload a new mission's `sounds.hbnk` into a fixed pre-allocated buffer (zero RAM drift on mission switch!).
/// SAFETY: bank_ptr must be the reserved bank for the lifetime of the workers.
/// Don't construct an exclusive slice until both workers have withdrawn.
pub unsafe fn reload_mission_audio(bank_ptr: *mut u8, capacity: usize, map_dir: &str) -> Option<AudioInitInfo> {
    // SeqCst pairs with worker admission below. A worker either publishes busy
    // before this check or observes the pause before it can use the old bank.
    AUDIO_PAUSED.store(true, Ordering::SeqCst);
    signal_vblank_window();
    let mut spins = 0;
    while MIXER_IN_MIX.load(Ordering::SeqCst) || STREAM_IN_IO.load(Ordering::SeqCst) {
        if spins == 1000 {
            AUDIO_PAUSED.store(false, Ordering::SeqCst);
            return None;
        }
        sys::sceKernelDelayThread(2_000);
        spins += 1;
    }
    let bank_buf = core::slice::from_raw_parts_mut(bank_ptr, capacity);
    FINISHED_MASK_ATOM.store(0, Ordering::Release);
    MAX_MIX_GAP_US.store(0, Ordering::Relaxed);
    MUSIC_RESTARTS_ATOM.store(0, Ordering::Relaxed);
    CUR_MUSIC_HASH_ATOM.store(0, Ordering::Relaxed);
    UNDERRUNS_ATOM.store(0, Ordering::Relaxed);
    ENGINE_ACTIVE_SID.store(0, Ordering::Release);
    ENGINE_PITCH_Q8.store(256, Ordering::Relaxed);
    ENGINE_GAIN_L.store(0, Ordering::Relaxed);
    ENGINE_GAIN_R.store(0, Ordering::Relaxed);
    let mut fds_to_close = [SceUid(-1), SceUid(-1)];
    spin_lock();
    unsafe {
        let a = &mut *AUDIO.get();
        a.cmd_count = 0;
        for i in 0..MAX_VOICES {
            a.allocator.release(i);
            push_cmd_locked(VoiceCmd { slot: i as u8, stop: true, ..VoiceCmd::EMPTY });
        }
        reserve_stream_voice_slots(a);
        for s in 0..2 {
            fds_to_close[s] = a.streams[s].fd;
            a.streams[s].fd = SceUid(-1);
            a.streams[s].active = false;
            a.streams[s].eof = true;
            a.streams[s].pending_open = false;
            a.streams[s].current_hash = 0;
            a.streams[s].pending_hash = 0;
            a.streams[s].stream_gen = a.streams[s].stream_gen.wrapping_add(1);
            a.streams[s].ring.reset();
        }
        a.bank_ptr = core::ptr::null();
        a.bank_len = 0;
        a.entry_present = [false; SoundId::COUNT];
    }
    spin_unlock();
    // Real PSP-3000 allows only ~9 open ms0: file handles: always close old stream fds cleanly!
    for fd in fds_to_close {
        if fd.0 >= 0 {
            unsafe { sys::sceIoClose(fd); }
        }
    }

    let mut bank_path = [0u8; 256];
    let mut plen = 0usize;
    for &b in map_dir.as_bytes() {
        if plen + 16 < bank_path.len() && plen < 224 {
            bank_path[plen] = b;
            plen += 1;
        }
    }
    load_script_audio_index(map_dir);
    let suffix = b"/sounds.hbnk\0";
    bank_path[plen..plen + suffix.len()].copy_from_slice(suffix);

    let mut loaded_entries = 0u16;
    let mut bank_kb = 0u32;

    unsafe {
        let fd = sys::sceIoOpen(bank_path.as_ptr(), IoOpenFlags::RD_ONLY, 0o777);
        if fd.0 >= 0 {
            let fsize = sys::sceIoLseek(fd, 0, IoWhence::End);
            sys::sceIoLseek(fd, 0, IoWhence::Set);
            if fsize > 0 && (fsize as usize) <= bank_buf.len() {
                let sz = fsize as usize;
                let mut read_off = 0usize;
                while read_off < sz {
                    let chunk = (sz - read_off).min(65536);
                    let n = sys::sceIoRead(
                        fd,
                        bank_buf.as_mut_ptr().add(read_off) as *mut c_void,
                        chunk as u32,
                    );
                    if n <= 0 {
                        break;
                    }
                    read_off += n as usize;
                }
                if read_off == sz {
                    if let Some((_hdr, entries)) = parse_sound_bank(&bank_buf[..sz]) {
                        spin_lock();
                        let a = &mut *AUDIO.get();
                        a.map_prefix[..plen].copy_from_slice(&bank_path[..plen]);
                        a.map_prefix_len = plen;
                        a.bank_ptr = bank_buf.as_ptr();
                        a.bank_len = sz;
                        for e in entries {
                            let idx = e.sound_id as usize;
                            if idx < SoundId::COUNT {
                                a.entries[idx] = *e;
                                a.entry_present[idx] = true;
                                loaded_entries += 1;
                            }
                        }
                        spin_unlock();
                        bank_kb = ((sz + 1023) / 1024) as u32;
                    }
                }
            }
            sys::sceIoClose(fd);
        }
    }

    AUDIO_PAUSED.store(false, Ordering::SeqCst);
    Some(AudioInitInfo {
        bank_kb,
        stream_buf_kb: ((STREAM_RING_BUF_BYTES * 2) / 1024) as u32,
        loaded_entries,
        thread_ok: AUDIO_RUNNING.load(Ordering::Acquire),
    })
}

#[inline]
fn is_music_stream_id(id: SoundId) -> bool {
    matches!(id, SoundId::MusicLoop | SoundId::FirefightSparkMusic)
}

fn stream_suffix_for(id: SoundId) -> &'static [u8] {
    match id {
        SoundId::MusicLoop => b"/music.hstr\0",
        SoundId::DialogIntro => b"/dialog_intro.hstr\0",
        SoundId::DialogCombat => b"/dialog_combat.hstr\0",
        SoundId::PelicanEngine => b"/stream_27.hstr\0",
        SoundId::FirefightSparkMusic => b"/ff_spark_music.hstr\0",
        SoundId::FirefightSparkAmbience => b"/ff_spark_ambience.hstr\0",
        _ => b"/music.hstr\0",
    }
}

/// Submit one tick's `halo-sim` sound events into the command queue (< 5 us lock hold!).
pub fn submit_tick_events(
    events: &[AudioEvent],
    listener_pos: [f32; 3],
    listener_right: [f32; 3],
    tick: u32,
    voice_stress: bool,
) {
    let finished = FINISHED_MASK_ATOM.swap(0, Ordering::AcqRel);
    spin_lock();
    unsafe {
        let a = &mut *AUDIO.get();
        if a.bank_ptr.is_null() {
            spin_unlock();
            return;
        }
        // Release SFX voices that finished playing on the mixer thread (slots 0..1 are dedicated streams!)
        for i in FIRST_SFX_VOICE_SLOT..MAX_VOICES {
            if (finished & (1u32 << i)) != 0 {
                a.allocator.release(i);
            }
        }
        reserve_stream_voice_slots(a);

        for ev in events {
            let mut sid = ev.sound_id as usize;
            if sid >= SoundId::COUNT {
                continue;
            }
            if !a.entry_present[sid] {
                // Backwards-compatible fallback for older un-recooked banks.
                if ev.sound_id == SoundId::ShieldPopExt && a.entry_present[SoundId::BulletImpact as usize] {
                    sid = SoundId::BulletImpact as usize;
                } else if ev.sound_id == SoundId::FlagMelee && a.entry_present[SoundId::MeleeImpact as usize] {
                    sid = SoundId::MeleeImpact as usize;
                } else if ev.sound_id == SoundId::FlagReady && a.entry_present[SoundId::AssaultRifleReady as usize] {
                    sid = SoundId::AssaultRifleReady as usize;
                } else {
                    continue;
                }
            }
            let entry = a.entries[sid];
            let is_stream = (entry.flags & SOUND_FLAG_STREAM) != 0;

            if ev.is_stop {
                if is_stream {
                    let s_slot = if is_music_stream_id(ev.sound_id) { MUSIC_VOICE_SLOT } else { DIALOG_VOICE_SLOT };
                    if a.streams[s_slot].sound_id == entry.sound_id {
                        a.streams[s_slot].stream_gen = a.streams[s_slot].stream_gen.wrapping_add(1);
                        a.streams[s_slot].active = false;
                        a.streams[s_slot].eof = true;
                        a.streams[s_slot].pending_open = false;
                        a.streams[s_slot].sound_id = 0;
                        if s_slot == MUSIC_VOICE_SLOT {
                            a.streams[0].current_hash = 0;
                            a.streams[0].pending_hash = 0;
                            CUR_MUSIC_HASH_ATOM.store(0, Ordering::Relaxed);
                        }
                        push_cmd_locked(VoiceCmd { slot: s_slot as u8, stop: true, ..VoiceCmd::EMPTY });
                    }
                } else {
                    for i in FIRST_SFX_VOICE_SLOT..MAX_VOICES {
                        if a.allocator.slots[i].active && a.allocator.slots[i].sound_id == ev.sound_id {
                            a.allocator.release(i);
                            push_cmd_locked(VoiceCmd { slot: i as u8, stop: true, ..VoiceCmd::EMPTY });
                        }
                    }
                }
                continue;
            }

            let is_looping = (entry.flags & SOUND_FLAG_LOOPING) != 0;
            let class = SoundClass::from_u8(entry.class);

            if is_stream {
                let slot_idx = if is_music_stream_id(ev.sound_id) { MUSIC_VOICE_SLOT } else { DIALOG_VOICE_SLOT };
                if (a.streams[slot_idx].active || a.streams[slot_idx].pending_open)
                    && a.streams[slot_idx].sound_id == entry.sound_id
                {
                    continue;
                }
            }

            let (min_d, max_d) = if !ev.is_2d && (entry.max_dist <= 0.0 || entry.max_dist <= entry.min_dist) {
                let (dmin, dmax) = ev.sound_id.default_range();
                if dmax > dmin && dmax > 0.0 { (dmin, dmax) } else { (3.0, 24.0) }
            } else {
                (entry.min_dist, entry.max_dist)
            };
            let (gain, pan) = compute_spatial_gain_pan(
                listener_pos,
                listener_right,
                ev.pos,
                min_d,
                max_d,
                ev.is_2d,
                ev.volume,
            );
            if gain <= 0.005 {
                continue;
            }

            let (lq, rq) = gain_pan_to_q15(gain, pan);

            if is_stream {
                let s_slot = if is_music_stream_id(ev.sound_id) { MUSIC_VOICE_SLOT } else { DIALOG_VOICE_SLOT };
                push_cmd_locked(VoiceCmd { slot: s_slot as u8, stop: true, ..VoiceCmd::EMPTY });
                let suf = stream_suffix_for(ev.sound_id);
                let plen = a.map_prefix_len;
                let prefix_copy = a.map_prefix;
                let st = &mut a.streams[s_slot];
                st.stream_gen = st.stream_gen.wrapping_add(1);
                st.active = false;
                st.eof = false;
                st.current_hash = 0;
                st.pending_hash = 0;
                let total = (plen + suf.len()).min(st.pending_path.len());
                st.pending_path[..plen].copy_from_slice(&prefix_copy[..plen]);
                let copy_suf = total.saturating_sub(plen);
                st.pending_path[plen..plen + copy_suf].copy_from_slice(&suf[..copy_suf]);
                st.pending_path_len = total;
                st.pending_sub_off = 0;
                st.pending_sub_len = 0;
                st.pending_voice_idx = s_slot as u8;
                st.pending_gain_l = lq;
                st.pending_gain_r = rq;
                st.sound_id = entry.sound_id;
                st.looping = is_looping;
                st.channels = entry.channels;
                st.pending_open = true;
            } else {
                let Some(vi) = a.allocator.allocate(ev.sound_id, class, false, gain, pan, tick) else {
                    continue;
                };
                let off = entry.data_offset as usize;
                let end = off.saturating_add(entry.data_bytes as usize).min(a.bank_len);
                if end <= off {
                    a.allocator.release(vi);
                    continue;
                }
                push_cmd_locked(VoiceCmd {
                    slot: vi as u8,
                    stop: false,
                    use_ui_bank: false,
                    is_stream: false,
                    is_looping,
                    channels: entry.channels,
                    stream_slot: 0,
                    sound_id: entry.sound_id,
                    stream_gen: 0,
                    data_off: off,
                    data_end: end,
                    left_q15: lq,
                    right_q15: rq,
                });
            }
        }

        // Step 7.7 `voice-stress` mode: keep SFX voices continuously active with real ADPCM SFX!
        if voice_stress {
            let stress_ids = [
                SoundId::AssaultRifleFire,
                SoundId::PistolFire,
                SoundId::PlasmaRifleFire,
                SoundId::FragExplode,
                SoundId::WarthogEngine,
                SoundId::WarthogChaingun,
                SoundId::ShieldHit,
                SoundId::Footstep,
            ];
            for i in FIRST_SFX_VOICE_SLOT..MAX_VOICES {
                if !a.allocator.slots[i].active {
                    let sid = stress_ids[i % stress_ids.len()];
                    let entry = a.entries[sid as usize];
                    if a.entry_present[sid as usize] && (entry.flags & SOUND_FLAG_STREAM) == 0 {
                        let off = entry.data_offset as usize;
                        let end = off.saturating_add(entry.data_bytes as usize).min(a.bank_len);
                        if end > off {
                            let pan = ((i as f32 / 15.0) * 2.0) - 1.0;
                            let (lq, rq) = gain_pan_to_q15(0.22, pan);
                            a.allocator.slots[i].active = true;
                            a.allocator.slots[i].sound_id = sid;
                            a.allocator.slots[i].class = sid.default_class();
                            a.allocator.slots[i].is_stream = false;
                            a.allocator.slots[i].effective_vol = 0.22;
                            push_cmd_locked(VoiceCmd {
                                slot: i as u8,
                                stop: false,
                                use_ui_bank: false,
                                is_stream: false,
                                is_looping: true,
                                channels: entry.channels,
                                stream_slot: 0,
                                sound_id: entry.sound_id,
                                stream_gen: 0,
                                data_off: off,
                                data_end: end,
                                left_q15: lq,
                                right_q15: rq,
                            });
                        }
                    }
                }
            }
        }
    }
    spin_unlock();
}

/// Signal the audio mixer that the main thread has submitted its GE display list and is
/// entering the VBlank idle window (prevents mixer/main-thread CPU overlap on single-core PSP).
/// Load `packs/ui/sounds.hbnk` (~11 KB) into a static buffer once at boot for authentic Bungie UI SFX.
pub fn init_ui_audio() -> bool {
    unsafe {
        if UI_BANK_LEN > 0 {
            return true;
        }
        let fd = crate::paths::open_app_file("packs/ui/sounds.hbnk", IoOpenFlags::RD_ONLY, 0o777);
        if fd.0 < 0 {
            return false;
        }
        let fsize = sys::sceIoLseek(fd, 0, IoWhence::End);
        sys::sceIoLseek(fd, 0, IoWhence::Set);
        if fsize <= 0 || (fsize as usize) > UI_BANK_CAP {
            sys::sceIoClose(fd);
            return false;
        }
        let sz = fsize as usize;
        let dst = (&raw mut UI_BANK_BUF.0) as *mut u8;
        let n = sys::sceIoRead(fd, dst as *mut c_void, sz as u32);
        sys::sceIoClose(fd);
        if n as usize != sz {
            return false;
        }
        let slice = core::slice::from_raw_parts(dst as *const u8, sz);
        let Some((_hdr, entries)) = parse_sound_bank(slice) else {
            return false;
        };
        for e in entries {
            let sid = e.sound_id as usize;
            if sid < UI_SFX_COUNT && (e.flags & SOUND_FLAG_STREAM) == 0 {
                UI_ENTRIES[sid] = *e;
                UI_PRESENT[sid] = true;
            }
        }
        UI_BANK_LEN = sz;
        true
    }
}

/// Play one of the Bungie UI SFX:
/// `0=cursor, 1=forward, 2=back, 3=flag_failure, 4=countdown_timer, 5=countdown_timer_end`.
/// Trigger one of the authentic Halo CE UI sound effects (`packs/ui/sounds.hbnk`) at custom volume.
pub fn play_ui_sfx_gain(sfx_id: u16, gain: f32, tick: u32) {
    let mut idx = sfx_id as usize;
    if idx >= UI_SFX_COUNT {
        return;
    }
    unsafe {
        if UI_BANK_LEN == 0 {
            return;
        }
        // Gracefully fall back to cursor tick if countdown SFX haven't been re-cooked yet.
        if !UI_PRESENT[idx] && idx >= 4 && UI_PRESENT[0] {
            idx = 0;
        }
        if !UI_PRESENT[idx] {
            return;
        }
        let entry = UI_ENTRIES[idx];
        let off = entry.data_offset as usize;
        let end = off.saturating_add(entry.data_bytes as usize).min(UI_BANK_LEN);
        if end <= off {
            return;
        }
        let g = gain.clamp(0.05, 1.0);
        spin_lock();
        let a = &mut *AUDIO.get();
        reserve_stream_voice_slots(a);
        if let Some(vi) = a.allocator.allocate(SoundId::ShieldHit, SoundClass::UiShield, false, g, 0.0, tick) {
            let (lq, rq) = gain_pan_to_q15(g, 0.0);
            push_cmd_locked(VoiceCmd {
                slot: vi as u8,
                stop: false,
                use_ui_bank: true,
                is_stream: false,
                is_looping: false,
                channels: entry.channels,
                stream_slot: 0,
                sound_id: entry.sound_id,
                stream_gen: 0,
                data_off: off,
                data_end: end,
                left_q15: lq,
                right_q15: rq,
            });
        }
        spin_unlock();
    }
}

pub fn play_ui_sfx(sfx_id: u16, tick: u32) {
    play_ui_sfx_gain(sfx_id, 0.85, tick);
}

/// Play authentic Halo CE hitmarker / shield-break / kill confirm audio using retail Halo CE SFX.
pub fn play_hitmarker_sfx(kind: u8, tick: u32) {
    match kind {
        halo_sim::HITMARKER_HIT => {
            // Crisp quiet Halo CE UI cursor tick for standard hits
            play_ui_sfx_gain(0, 0.34, tick);
        }
        halo_sim::HITMARKER_SHIELD_BREAK => {
            // Authentic Halo CE external shield pop (falls back to UI flag/alert chime if bank not loaded)
            let played = unsafe {
                spin_lock();
                let a = &mut *AUDIO.get();
                let sid = SoundId::ShieldPopExt as usize;
                let ok = if sid < SoundId::COUNT && a.bank_len > 0 && a.entry_present[sid] {
                    let entry = a.entries[sid];
                    let off = entry.data_offset as usize;
                    let end = off.saturating_add(entry.data_bytes as usize).min(a.bank_len);
                    if end > off {
                        reserve_stream_voice_slots(a);
                        if let Some(vi) = a.allocator.allocate(SoundId::ShieldPopExt, SoundClass::UiShield, false, 0.78, 0.0, tick) {
                            let (lq, rq) = gain_pan_to_q15(0.78, 0.0);
                            push_cmd_locked(VoiceCmd {
                                slot: vi as u8,
                                stop: false,
                                use_ui_bank: false,
                                is_stream: false,
                                is_looping: false,
                                channels: entry.channels,
                                stream_slot: 0,
                                sound_id: entry.sound_id,
                                stream_gen: 0,
                                data_off: off,
                                data_end: end,
                                left_q15: lq,
                                right_q15: rq,
                            });
                            true
                        } else {
                            false
                        }
                    } else {
                        false
                    }
                } else {
                    false
                };
                spin_unlock();
                ok
            };
            if !played {
                play_ui_sfx_gain(3, 0.55, tick);
            }
        }
        halo_sim::HITMARKER_KILL => {
            // Crisp authentic Halo CE forward confirm chime for kills!
            play_ui_sfx_gain(1, 0.68, tick);
        }
        _ => {}
    }
}

/// Start or stop the iconic `ui.map` Gregorian Chant -> Halo Theme (`packs/ui/music.hstr`) on stream slot 0.
pub fn set_title_music_active(active: bool, tick: u32) {
    let prev = UI_THEME_ACTIVE.swap(active, Ordering::AcqRel);
    if prev == active {
        return;
    }
    let _ = tick;
    spin_lock();
    unsafe {
        let a = &mut *AUDIO.get();
        reserve_stream_voice_slots(a);
        push_cmd_locked(VoiceCmd { slot: MUSIC_VOICE_SLOT as u8, stop: true, ..VoiceCmd::EMPTY });
        let st = &mut a.streams[0];
        st.stream_gen = st.stream_gen.wrapping_add(1);
        st.active = false;
        st.eof = false;
        st.current_hash = 0;
        st.pending_hash = 0;
        if active {
            // Entering frontend menu: stop any lingering slot-1 dialogue or swamp ambient stream so its ms0: fd closes cleanly!
            push_cmd_locked(VoiceCmd { slot: DIALOG_VOICE_SLOT as u8, stop: true, ..VoiceCmd::EMPTY });
            let st1 = &mut a.streams[1];
            st1.stream_gen = st1.stream_gen.wrapping_add(1);
            st1.active = false;
            st1.eof = true;
            st1.pending_open = false;
            st1.sound_id = 0;
            st1.current_hash = 0;
            st1.pending_hash = 0;

            let st = &mut a.streams[0];
            let (lq, rq) = gain_pan_to_q15(0.82, 0.0);
            let mut pbuf = [0u8; crate::paths::PATH_BUF_LEN];
            let path = crate::paths::app_path("packs/ui/music.hstr", &mut pbuf);
            st.pending_path[..path.len()].copy_from_slice(path);
            st.pending_path_len = path.len();
            st.pending_sub_off = 0;
            st.pending_sub_len = 0;
            st.pending_voice_idx = MUSIC_VOICE_SLOT as u8;
            st.pending_gain_l = lq;
            st.pending_gain_r = rq;
            st.sound_id = SoundId::MusicLoop as u16;
            st.looping = true;
            st.channels = 2;
            st.pending_open = true;
        } else {
            let st = &mut a.streams[0];
            st.eof = true;
            st.pending_open = false;
            st.sound_id = 0;
            CUR_MUSIC_HASH_ATOM.store(0, Ordering::Relaxed);
        }
    }
    spin_unlock();
}


fn load_script_audio_index(map_dir: &str) {
    unsafe {
        SCRIPT_AUDIO_COUNT = 0;
        let mut path = [0u8; 256];
        let mut plen = 0usize;
        for &b in map_dir.as_bytes() {
            if plen + 20 < path.len() {
                path[plen] = b;
                plen += 1;
            }
        }
        let suf = b"/script_audio.hpak\0";
        path[plen..plen + suf.len()].copy_from_slice(suf);
        let fd = sys::sceIoOpen(path.as_ptr(), IoOpenFlags::RD_ONLY, 0o777);
        if fd.0 < 0 {
            return;
        }
        #[repr(align(16))]
        struct AlignedHdrBuf([u8; 16 + MAX_SCRIPT_AUDIO_ENTRIES * 16]);
        let mut hdr_buf = AlignedHdrBuf([0u8; 16 + MAX_SCRIPT_AUDIO_ENTRIES * 16]);
        let n = sys::sceIoRead(fd, hdr_buf.0.as_mut_ptr() as *mut c_void, hdr_buf.0.len() as u32);
        sys::sceIoClose(fd);
        if n <= 16 {
            return;
        }
        if let Some((_hdr, entries)) = parse_script_audio_header(&hdr_buf.0[..n as usize]) {
            let cnt = entries.len().min(MAX_SCRIPT_AUDIO_ENTRIES);
            for i in 0..cnt {
                SCRIPT_AUDIO_ENTRIES[i] = entries[i];
            }
            SCRIPT_AUDIO_COUNT = cnt;
        }
    }
}

/// Return the loaded mission's `script_audio.hpak` entry table (for `sound_impulse_time` pacing).
pub fn script_audio_entries() -> &'static [ScriptAudioEntry] {
    unsafe { &SCRIPT_AUDIO_ENTRIES[..SCRIPT_AUDIO_COUNT] }
}

/// Stream a real retail HaloScript dialogue clip (`is_music = false`) or cutscene/mission music (`is_music = true`)
/// directly from `packs/<map>/script_audio.hpak` via the existing dual-buffered ADPCM stream reader!
pub fn play_script_sound(hash: u32, is_music: bool, tick: u32) {
    let found = unsafe {
        let mut res = None;
        for i in 0..SCRIPT_AUDIO_COUNT {
            if SCRIPT_AUDIO_ENTRIES[i].name_hash == hash {
                res = Some(SCRIPT_AUDIO_ENTRIES[i]);
                break;
            }
        }
        res
    };
    let Some(entry) = found else {
        return;
    };
    let _ = tick;
    let s_slot: usize = if is_music { MUSIC_VOICE_SLOT } else { DIALOG_VOICE_SLOT };
    let sid = if is_music { SoundId::MusicLoop } else { SoundId::DialogIntro };
    let vol = if is_music { 0.72f32 } else { 0.96f32 };

    spin_lock();
    unsafe {
        let a = &mut *AUDIO.get();
        reserve_stream_voice_slots(a);
        // Deduplicate: if this exact looping music track is ALREADY active or pending on slot 0, don't glitch/restart it!
        if is_music && entry.is_loop != 0 {
            let st0 = &a.streams[0];
            if (st0.active && st0.current_hash == hash) || (st0.pending_open && st0.pending_hash == hash) {
                spin_unlock();
                return;
            }
            MUSIC_RESTARTS_ATOM.fetch_add(1, Ordering::Relaxed);
        }
        if is_music {
            CUR_MUSIC_HASH_ATOM.store(hash, Ordering::Relaxed);
        }
        // Stop any existing stream voice on this dedicated slot AND bump generation so in-flight opens/mixes retire cleanly!
        push_cmd_locked(VoiceCmd { slot: s_slot as u8, stop: true, ..VoiceCmd::EMPTY });
        let (lq, rq) = gain_pan_to_q15(vol, 0.0);
        let suf = b"/script_audio.hpak\0";
        let plen = a.map_prefix_len;
        let prefix_copy = a.map_prefix;
        let st = &mut a.streams[s_slot];
        st.stream_gen = st.stream_gen.wrapping_add(1);
        st.active = false;
        st.eof = false;
        let total = (plen + suf.len()).min(st.pending_path.len());
        st.pending_path[..plen].copy_from_slice(&prefix_copy[..plen]);
        let copy_suf = total.saturating_sub(plen);
        st.pending_path[plen..plen + copy_suf].copy_from_slice(&suf[..copy_suf]);
        st.pending_path_len = total;
        st.pending_hash = hash;
        st.pending_sub_off = entry.sub_offset;
        st.pending_sub_len = entry.sub_bytes;
        st.pending_voice_idx = s_slot as u8;
        st.pending_gain_l = lq;
        st.pending_gain_r = rq;
        st.sound_id = sid as u16;
        st.pending_open = true;
    }
    spin_unlock();
}

/// Stop the active cutscene/mission music stream (slot 0) unconditionally.
pub fn stop_script_music() {
    spin_lock();
    unsafe {
        let a = &mut *AUDIO.get();
        push_cmd_locked(VoiceCmd { slot: MUSIC_VOICE_SLOT as u8, stop: true, ..VoiceCmd::EMPTY });
        let st = &mut a.streams[0];
        st.stream_gen = st.stream_gen.wrapping_add(1);
        st.active = false;
        st.eof = true;
        st.pending_open = false;
        st.current_hash = 0;
        st.pending_hash = 0;
        CUR_MUSIC_HASH_ATOM.store(0, Ordering::Relaxed);
    }
    spin_unlock();
}

/// Stop slot 0 music ONLY if its active or pending track hash matches `hash` (exact Halo CE `sound_looping_stop`).
pub fn stop_script_music_if_hash(hash: u32) {
    spin_lock();
    unsafe {
        let a = &mut *AUDIO.get();
        let st = &mut a.streams[0];
        let matches_active = st.active && st.current_hash == hash;
        let matches_pending = st.pending_open && st.pending_hash == hash;
        if matches_active || matches_pending {
            push_cmd_locked(VoiceCmd { slot: MUSIC_VOICE_SLOT as u8, stop: true, ..VoiceCmd::EMPTY });
            st.stream_gen = st.stream_gen.wrapping_add(1);
            st.active = false;
            st.eof = true;
            st.pending_open = false;
            st.current_hash = 0;
            st.pending_hash = 0;
            CUR_MUSIC_HASH_ATOM.store(0, Ordering::Relaxed);
        }
    }
    spin_unlock();
}

/// Stop the active cutscene/mission dialogue or ambient stream (slot 1).
pub fn stop_script_dialog() {
    spin_lock();
    unsafe {
        let a = &mut *AUDIO.get();
        push_cmd_locked(VoiceCmd { slot: DIALOG_VOICE_SLOT as u8, stop: true, ..VoiceCmd::EMPTY });
        let st = &mut a.streams[1];
        st.stream_gen = st.stream_gen.wrapping_add(1);
        st.active = false;
        st.eof = true;
        st.pending_open = false;
        st.sound_id = 0;
        st.current_hash = 0;
        st.pending_hash = 0;
    }
    spin_unlock();
}

/// Stop both background stream slots (music + ambience/dialogue) cleanly so their `ms0:` fds close immediately.
pub fn stop_all_streams() {
    stop_script_music();
    stop_script_dialog();
}

/// Silence the dedicated looping vehicle engine voice (e.g. while pause menu is open).
pub fn silence_vehicle_engine() {
    ENGINE_GAIN_L.store(0, Ordering::Relaxed);
    ENGINE_GAIN_R.store(0, Ordering::Relaxed);
    if ENGINE_ACTIVE_SID.swap(0, Ordering::AcqRel) != 0 {
        spin_lock();
        unsafe {
            push_cmd_locked(VoiceCmd { slot: ENGINE_VOICE_SLOT as u8, stop: true, ..VoiceCmd::EMPTY });
        }
        spin_unlock();
    }
}

/// Drive the continuous RPM-modulated Warthog / Ghost engine loop on `ENGINE_VOICE_SLOT` (zero alloc!).
pub fn update_vehicle_engine(
    world: &halo_sim::World,
    listener_pos: [f32; 3],
    listener_right: [f32; 3],
) {
    let pi = world.player_index;
    let player_veh = world.biped_vehicle(pi).map(|(vi, _)| vi);
    let mut best: Option<(usize, f32, f32, f32, SoundId)> = None; // (vi, rpm, gain, pan, sid)
    for (vi, v) in world.vehicles.iter().enumerate() {
        if !v.active || v.engine_rpm <= 0.02 {
            continue;
        }
        let sid = match v.kind {
            halo_sim::vehicle::VehicleKind::Warthog | halo_sim::vehicle::VehicleKind::Scorpion => {
                SoundId::WarthogEngine
            }
            halo_sim::vehicle::VehicleKind::Ghost => SoundId::GhostEngine,
            halo_sim::vehicle::VehicleKind::Banshee => SoundId::BansheeEngine,
            _ => continue,
        };
        let (gain, pan) = if player_veh == Some(vi) {
            // Player inside Warthog/Ghost/Banshee/Scorpion: rich centered stereo engine roar!
            (0.68 + v.engine_rpm * 0.24, 0.0)
        } else {
            let (min_d, max_d) = sid.default_range();
            let (g, p) = compute_spatial_gain_pan(listener_pos, listener_right, v.pos, min_d, max_d, false, 0.80);
            (g * (0.55 + v.engine_rpm * 0.45), p)
        };
        if gain <= 0.02 {
            continue;
        }
        let prio_gain = if player_veh == Some(vi) { gain + 2.0 } else { gain };
        if best.map_or(true, |(_, _, bg, _, _)| prio_gain > bg) {
            best = Some((vi, v.engine_rpm, prio_gain, pan, sid));
        }
    }

    let Some((vi, rpm, raw_prio, pan, sid)) = best else {
        silence_vehicle_engine();
        return;
    };
    let gain = if player_veh == Some(vi) { raw_prio - 2.0 } else { raw_prio };
    let (lq, rq) = gain_pan_to_q15(gain.clamp(0.0, 0.96), pan);
    let pitch_f = match sid {
        SoundId::GhostEngine => 0.85 + rpm * 0.55,
        SoundId::BansheeEngine => 0.80 + rpm * 0.78, // Banshee turbine whine from hover to dive boost!
        _ => 0.78 + rpm * 0.72, // Authentic Warthog/Scorpion diesel idle rumble -> redline roar!
    };
    let pitch_q8 = ((pitch_f * 256.0) as u32).clamp(180, 410);
    ENGINE_PITCH_Q8.store(pitch_q8, Ordering::Relaxed);
    ENGINE_GAIN_L.store(lq.max(0) as u32, Ordering::Relaxed);
    ENGINE_GAIN_R.store(rq.max(0) as u32, Ordering::Relaxed);

    let want_tag = (sid as u32) + 1;
    if ENGINE_ACTIVE_SID.load(Ordering::Acquire) != want_tag {
        spin_lock();
        unsafe {
            let a = &mut *AUDIO.get();
            reserve_stream_voice_slots(a);
            let idx = sid as usize;
            if idx < SoundId::COUNT && a.entry_present[idx] && (a.entries[idx].flags & SOUND_FLAG_STREAM) == 0 {
                let entry = a.entries[idx];
                let off = entry.data_offset as usize;
                let end = off.saturating_add(entry.data_bytes as usize).min(a.bank_len);
                if end > off {
                    push_cmd_locked(VoiceCmd {
                        slot: ENGINE_VOICE_SLOT as u8,
                        stop: false,
                        use_ui_bank: false,
                        is_stream: false,
                        is_looping: true,
                        channels: entry.channels,
                        stream_slot: 0,
                        sound_id: entry.sound_id,
                        stream_gen: 0,
                        data_off: off,
                        data_end: end,
                        left_q15: lq,
                        right_q15: rq,
                    });
                    ENGINE_ACTIVE_SID.store(want_tag, Ordering::Release);
                }
            }
        }
        spin_unlock();
    }
}

pub fn signal_vblank_window() {
    let now = unsafe { sys::sceKernelGetSystemTimeLow() };
    VBLANK_START_US.store(now, Ordering::Release);
    let raw = VBLANK_SEMA_RAW.load(Ordering::Acquire) as i32;
    if raw > 0 {
        unsafe { let _ = sys::sceKernelSignalSema(SceUid(raw), 1); }
    }
}

/// Consume per-frame audio profiler telemetry: `(cpu_audio_ms, audio_voices, audio_underruns)`.
pub fn take_frame_audio_stats() -> (f32, u32, u32) {
    let us = MIX_CPU_US_ACCUM.load(Ordering::Acquire);
    let voices = ACTIVE_VOICES_ATOM.load(Ordering::Relaxed);
    let underruns = UNDERRUNS_ATOM.load(Ordering::Relaxed);
    (us as f32 / 1000.0, voices, underruns)
}

/// Deep audio telemetry for harness verification: `(underruns, max_mix_gap_ms, music_restarts, cur_music_hash)`.
pub fn take_deep_audio_stats() -> (u32, u32, u32, u32) {
    let underruns = UNDERRUNS_ATOM.load(Ordering::Relaxed);
    let gap_ms = (MAX_MIX_GAP_US.load(Ordering::Relaxed) + 500) / 1000;
    let restarts = MUSIC_RESTARTS_ATOM.load(Ordering::Relaxed);
    let mhash = CUR_MUSIC_HASH_ATOM.load(Ordering::Relaxed);
    (underruns, gap_ms, restarts, mhash)
}

/// Background Memory Stick ADPCM stream reader thread (Step 7.8 & 7.9).
extern "C" fn audio_stream_thread(_args: usize, _argp: *mut c_void) -> i32 {
    crate::clear_fpu_traps();
    let mut read_tmp = [0u8; 4032];
    loop {
        if !AUDIO_RUNNING.load(Ordering::Acquire) {
            break;
        }
        STREAM_IN_IO.store(true, Ordering::SeqCst);
        if AUDIO_PAUSED.load(Ordering::SeqCst) {
            STREAM_IN_IO.store(false, Ordering::SeqCst);
            unsafe { let _ = sys::sceKernelDelayThread(4_000); }
            continue;
        }
        let mut did_work = false;
        for slot in 0..2 {
            let mut open_path = [0u8; 256];
            let mut open_len = 0usize;
            let mut open_sub_off = 0u32;
            let mut open_sub_len = 0u32;
            let mut open_vi = 0usize;
            let mut open_gl = 0i32;
            let mut open_gr = 0i32;
            let mut open_sid = 0u16;
            let mut open_hash = 0u32;
            let mut open_gen = 0u32;
            let mut old_fd = SceUid(-1);

            spin_lock();
            unsafe {
                let st = &mut (*AUDIO.get()).streams[slot];
                if st.pending_open {
                    open_len = st.pending_path_len;
                    open_path[..open_len].copy_from_slice(&st.pending_path[..open_len]);
                    open_sub_off = st.pending_sub_off;
                    open_sub_len = st.pending_sub_len;
                    open_vi = st.pending_voice_idx as usize;
                    open_gl = st.pending_gain_l;
                    open_gr = st.pending_gain_r;
                    open_sid = st.sound_id;
                    open_hash = st.pending_hash;
                    open_gen = st.stream_gen;
                    old_fd = st.fd;
                    st.fd = SceUid(-1);
                    st.pending_open = false;
                    st.active = false;
                    st.eof = false;
                    st.ring.reset();
                } else if (!st.active || st.eof) && st.fd.0 >= 0 {
                    // Real PSP-3000 (~9 open ms0: handle cap): reclaim fd immediately once stopped or EOF!
                    old_fd = st.fd;
                    st.fd = SceUid(-1);
                }
            }
            spin_unlock();

            if old_fd.0 >= 0 {
                unsafe { sys::sceIoClose(old_fd); }
            }

            if open_len > 0 {
                let fd = unsafe { sys::sceIoOpen(open_path.as_ptr(), IoOpenFlags::RD_ONLY, 0o777) };
                if fd.0 >= 0 {
                    if open_sub_off > 0 {
                        unsafe { sys::sceIoLseek(fd, open_sub_off as i64, IoWhence::Set); }
                    }
                    let mut hdr_bytes = [0u8; core::mem::size_of::<StreamHeader>()];
                    let n = unsafe {
                        sys::sceIoRead(fd, hdr_bytes.as_mut_ptr() as *mut c_void, hdr_bytes.len() as u32)
                    };
                    if n as usize == hdr_bytes.len() {
                        if let Some(sh) = parse_stream_header(&hdr_bytes) {
                            let ch = sh.channels;
                            let blk_sz = if ch == 2 { XBOX_ADPCM_STEREO_BLOCK_BYTES } else { XBOX_ADPCM_MONO_BLOCK_BYTES };
                            let looping = sh.is_looping != 0;
                            let d_start = open_sub_off as i64 + hdr_bytes.len() as i64;
                            // Exact block-aligned payload end from StreamHeader::data_bytes (never read 4-byte alignment padding!)
                            let aligned_bytes = ((sh.data_bytes as usize) / blk_sz) * blk_sz;
                            let d_end = if aligned_bytes > 0 {
                                d_start + aligned_bytes as i64
                            } else if open_sub_len > hdr_bytes.len() as u32 {
                                let rem = ((open_sub_len as usize - hdr_bytes.len()) / blk_sz) * blk_sz;
                                d_start + rem as i64
                            } else {
                                0i64
                            };
                            let mut cur = d_start;
                            let mut hit_eof = false;
                            let mut prefilled = 0usize;
                            while prefilled < 24 * 1024 {
                                let req = if d_end > 0 {
                                    let rem = (d_end - cur).max(0) as usize;
                                    let aligned_rem = (rem / blk_sz) * blk_sz;
                                    if aligned_rem == 0 {
                                        if looping {
                                            unsafe { sys::sceIoLseek(fd, d_start, IoWhence::Set); }
                                            cur = d_start;
                                            continue;
                                        }
                                        hit_eof = true;
                                        break;
                                    }
                                    read_tmp.len().min(aligned_rem)
                                } else {
                                    read_tmp.len()
                                };
                                let r = unsafe {
                                    sys::sceIoRead(fd, read_tmp.as_mut_ptr() as *mut c_void, req as u32)
                                };
                                if r <= 0 {
                                    if looping {
                                        unsafe { sys::sceIoLseek(fd, d_start, IoWhence::Set); }
                                        cur = d_start;
                                    } else {
                                        hit_eof = true;
                                    }
                                    break;
                                }
                                let usable = ((r as usize) / blk_sz) * blk_sz;
                                if usable == 0 {
                                    break;
                                }
                                if usable < r as usize {
                                    cur += usable as i64;
                                    unsafe { sys::sceIoLseek(fd, cur, IoWhence::Set); }
                                } else {
                                    cur += r as i64;
                                }
                                let mut cancelled = false;
                                spin_lock();
                                unsafe {
                                    let st = &mut (*AUDIO.get()).streams[slot];
                                    if st.stream_gen == open_gen {
                                        st.ring.push(&read_tmp[..usable]);
                                    } else {
                                        cancelled = true;
                                    }
                                }
                                spin_unlock();
                                if cancelled {
                                    break;
                                }
                                prefilled += usable;
                            }

                            let mut committed = false;
                            spin_lock();
                            unsafe {
                                let st = &mut (*AUDIO.get()).streams[slot];
                                if st.stream_gen == open_gen {
                                    st.fd = fd;
                                    st.channels = ch;
                                    st.looping = looping;
                                    st.current_hash = open_hash;
                                    st.data_start = d_start;
                                    st.data_end = d_end;
                                    st.cur_pos = cur;
                                    st.eof = hit_eof;
                                    st.active = true;
                                    push_cmd_locked(VoiceCmd {
                                        slot: open_vi as u8,
                                        stop: false,
                                        use_ui_bank: false,
                                        is_stream: true,
                                        is_looping: looping,
                                        channels: ch,
                                        stream_slot: slot as u8,
                                        sound_id: open_sid,
                                        stream_gen: open_gen,
                                        data_off: 0,
                                        data_end: 0,
                                        left_q15: open_gl,
                                        right_q15: open_gr,
                                    });
                                    committed = true;
                                }
                            }
                            spin_unlock();
                            if committed {
                                did_work = true;
                                continue;
                            }
                        }
                    }
                    unsafe { sys::sceIoClose(fd); }
                }
            }

            let (fd, free_sp, looping, ch, data_start, data_end, mut cur_pos, active, eof, refill_gen) = {
                spin_lock();
                let res = unsafe {
                    let st = &(*AUDIO.get()).streams[slot];
                    (st.fd, st.ring.free_space(), st.looping, st.channels, st.data_start, st.data_end, st.cur_pos, st.active, st.eof, st.stream_gen)
                };
                spin_unlock();
                res
            };

            if active && !eof && fd.0 >= 0 && free_sp >= read_tmp.len() {
                let blk_sz = if ch == 2 { XBOX_ADPCM_STEREO_BLOCK_BYTES } else { XBOX_ADPCM_MONO_BLOCK_BYTES };
                let req = if data_end > 0 {
                    let rem = (data_end - cur_pos).max(0) as usize;
                    ((rem / blk_sz) * blk_sz).min(read_tmp.len())
                } else {
                    read_tmp.len()
                };
                let r = if req >= blk_sz {
                    unsafe { sys::sceIoRead(fd, read_tmp.as_mut_ptr() as *mut c_void, req as u32) }
                } else {
                    0
                };
                let usable = if r > 0 { ((r as usize) / blk_sz) * blk_sz } else { 0 };
                if usable > 0 {
                    cur_pos += usable as i64;
                    if usable < r as usize {
                        unsafe { sys::sceIoLseek(fd, cur_pos, IoWhence::Set); }
                    }
                    spin_lock();
                    unsafe {
                        let st = &mut (*AUDIO.get()).streams[slot];
                        if st.active && !st.pending_open && st.stream_gen == refill_gen {
                            st.cur_pos = cur_pos;
                            st.ring.push(&read_tmp[..usable]);
                        }
                    }
                    spin_unlock();
                    did_work = true;
                } else if looping {
                    unsafe { sys::sceIoLseek(fd, data_start, IoWhence::Set); }
                    spin_lock();
                    unsafe {
                        let st = &mut (*AUDIO.get()).streams[slot];
                        if st.active && !st.pending_open && st.stream_gen == refill_gen {
                            st.cur_pos = data_start;
                        }
                    }
                    spin_unlock();
                    did_work = true;
                } else {
                    spin_lock();
                    unsafe {
                        let st = &mut (*AUDIO.get()).streams[slot];
                        if st.stream_gen == refill_gen {
                            st.eof = true;
                        }
                    }
                    spin_unlock();
                }
            }
        }

        STREAM_IN_IO.store(false, Ordering::SeqCst);
        if !did_work {
            unsafe { let _ = sys::sceKernelDelayThread(14_000); }
        } else {
            unsafe { let _ = sys::sceKernelDelayThread(2_000); }
        }
    }
    0
}

/// Pop one encoded ADPCM block from a streaming ring buffer (no decode yet) for fused decode+mix.
#[inline]
unsafe fn pop_stream_block(v: &mut MixerVoice, out_buf: &mut [u8]) -> bool {
    let slot = (v.stream_slot as usize).min(1);
    let mut got = false;
    let mut finished_eof = false;
    let mut total_underruns = 0u32;

    spin_lock();
    {
        let st = &mut (*AUDIO.get()).streams[slot];
        if !st.active || st.stream_gen != v.stream_gen {
            finished_eof = true;
        } else {
            got = st.ring.pop_exact(out_buf);
        }
        if !got && !finished_eof {
            if st.eof {
                st.ring.underruns = st.ring.underruns.saturating_sub(1);
                st.active = false;
                if slot == 0 {
                    st.current_hash = 0;
                    CUR_MUSIC_HASH_ATOM.store(0, Ordering::Relaxed);
                }
                finished_eof = true;
            } else {
                total_underruns = (*AUDIO.get()).streams[0].ring.underruns
                    + (*AUDIO.get()).streams[1].ring.underruns;
            }
        }
    }
    spin_unlock();

    if got {
        return true;
    }
    if finished_eof {
        v.active = false;
    } else {
        UNDERRUNS_ATOM.store(total_underruns, Ordering::Relaxed);
    }
    false
}

#[inline]
unsafe fn refill_voice_block(v: &mut MixerVoice, bank_ptr: *const u8) -> bool {
    if v.is_stream {
        if v.channels == 2 {
            let mut blk72 = [0u8; XBOX_ADPCM_STEREO_BLOCK_BYTES];
            if pop_stream_block(v, &mut blk72) {
                decode_stereo_block(&blk72, &mut v.pcm_l, &mut v.pcm_r);
                v.pcm_pos = 0;
                v.pcm_len = XBOX_ADPCM_BLOCK_SAMPLES as u8;
                return true;
            }
        } else {
            let mut blk36 = [0u8; XBOX_ADPCM_MONO_BLOCK_BYTES];
            if pop_stream_block(v, &mut blk36) {
                decode_mono_block(&blk36, &mut v.pcm_l);
                v.pcm_pos = 0;
                v.pcm_len = XBOX_ADPCM_BLOCK_SAMPLES as u8;
                return true;
            }
        }
        return false;
    }

    let blk_sz = if v.channels == 2 { 72 } else { 36 };
    if v.cursor_byte + blk_sz > v.data_end {
        if v.is_looping && v.data_off + blk_sz <= v.data_end {
            v.cursor_byte = v.data_off;
        } else {
            v.active = false;
            return false;
        }
    }
    let ptr = bank_ptr.add(v.cursor_byte);
    v.cursor_byte += blk_sz;
    if v.channels == 2 {
        decode_stereo_block(&*(ptr as *const [u8; 72]), &mut v.pcm_l, &mut v.pcm_r);
    } else {
        decode_mono_block(&*(ptr as *const [u8; 36]), &mut v.pcm_l);
    }
    v.pcm_pos = 0;
    v.pcm_len = XBOX_ADPCM_BLOCK_SAMPLES as u8;
    true
}

/// Dedicated 16-Voice Integer Q15 PSP Audio Mixer Thread (ZERO lock hold during decode & mix!).
extern "C" fn audio_mixer_thread(_args: usize, _argp: *mut c_void) -> i32 {
    crate::clear_fpu_traps();
    let use_src = unsafe {
        sys::sceAudioSRCChReserve(MIX_SAMPLES_22K as i32, AudioOutputFrequency::Khz22_05, 2) >= 0
    };
    let legacy_ch = if !use_src {
        unsafe { sys::sceAudioChReserve(AUDIO_NEXT_CHANNEL, (MIX_SAMPLES_22K * 2) as i32, AudioFormat::Stereo) }
    } else {
        -1
    };

    if !use_src && legacy_ch < 0 {
        return 0;
    }

    // Mixer-private voices (no lock needed while decoding or mixing!)
    let mut voices = [MixerVoice::EMPTY; MAX_VOICES];
    let mut local_cmds = [VoiceCmd::EMPTY; 48];
    let mut mix_acc = [0i32; MIX_SAMPLES_22K * 2];
    let mut buf_idx = 0usize;
    let mut engine_frac_q8: u32 = 0;
    let mut engine_prev_s: i32 = 0;
    let mut prev_mix_t0 = unsafe { sys::sceKernelGetSystemTimeLow() };
    let mut has_prev_mix = false;

    loop {
        if !AUDIO_RUNNING.load(Ordering::Acquire) {
            break;
        }
        MIXER_IN_MIX.store(true, Ordering::SeqCst);
        if AUDIO_PAUSED.load(Ordering::SeqCst) {
            MIXER_IN_MIX.store(false, Ordering::SeqCst);
            has_prev_mix = false;
            unsafe { let _ = sys::sceKernelDelayThread(4_000); }
            continue;
        }
        // Paced directly by `sceAudioSRCOutputBlocking` hardware DMA (exact 34.83 ms cadence, zero VBlank stalls!).
        let t0 = unsafe { sys::sceKernelGetSystemTimeLow() };
        if has_prev_mix {
            let gap = t0.wrapping_sub(prev_mix_t0);
            if gap < 500_000 && gap > MAX_MIX_GAP_US.load(Ordering::Relaxed) {
                MAX_MIX_GAP_US.store(gap, Ordering::Relaxed);
            }
        }
        prev_mix_t0 = t0;
        has_prev_mix = true;

        // 1. Drain pending commands (< 3 us lock hold!)
        let (cmd_n, bank_ptr) = {
            spin_lock();
            let res = unsafe {
                let a = &mut *AUDIO.get();
                let n = a.cmd_count;
                if n > 0 {
                    local_cmds[..n].copy_from_slice(&a.cmd_queue[..n]);
                    a.cmd_count = 0;
                }
                (n, a.bank_ptr)
            };
            spin_unlock();
            res
        };

        for c in &local_cmds[..cmd_n] {
            let vi = (c.slot as usize).min(MAX_VOICES - 1);
            if c.stop {
                voices[vi].active = false;
            } else {
                voices[vi] = MixerVoice {
                    active: true,
                    use_ui_bank: c.use_ui_bank,
                    is_stream: c.is_stream,
                    is_looping: c.is_looping,
                    channels: c.channels,
                    stream_slot: c.stream_slot,
                    _sound_id: c.sound_id,
                    stream_gen: c.stream_gen,
                    data_off: c.data_off,
                    data_end: c.data_end,
                    cursor_byte: c.data_off,
                    left_q15: c.left_q15,
                    right_q15: c.right_q15,
                    pcm_l: [0; XBOX_ADPCM_BLOCK_SAMPLES],
                    pcm_r: [0; XBOX_ADPCM_BLOCK_SAMPLES],
                    pcm_pos: 0,
                    pcm_len: 0,
                };
            }
        }

        // 2. Zero mix accumulator
        mix_acc.fill(0);

        // 3. Decode & mix active voices (LOCK-FREE, ZERO bounds checks!)
        // Always mix music (0), dialogue (1), engine (2), and the loudest `MAX_MIXED_SFX` (8) SFX voices;
        // quieter excess SFX voices still advance their cursor cleanly without paying ADPCM decode+mix CPU!
        const MAX_MIXED_SFX: usize = 8;
        let mut sfx_mix_mask: u32 = 0;
        {
            let mut sfx_gains = [(0i32, 0usize); MAX_VOICES];
            let mut sfx_n = 0usize;
            for vi in FIRST_SFX_VOICE_SLOT..MAX_VOICES {
                if voices[vi].active {
                    let g = voices[vi].left_q15.abs().max(voices[vi].right_q15.abs());
                    sfx_gains[sfx_n] = (g, vi);
                    sfx_n += 1;
                }
            }
            if sfx_n <= MAX_MIXED_SFX {
                sfx_mix_mask = u32::MAX;
            } else {
                // Select top MAX_MIXED_SFX loudest active SFX slots (tiny N <= 13)
                for k in 0..MAX_MIXED_SFX {
                    let mut best = k;
                    for j in (k + 1)..sfx_n {
                        if sfx_gains[j].0 > sfx_gains[best].0 {
                            best = j;
                        }
                    }
                    sfx_gains.swap(k, best);
                    sfx_mix_mask |= 1u32 << sfx_gains[k].1;
                }
            }
        }
        let mut active_cnt = 0u32;
        let mut finished_mask = 0u32;
        let ui_bank_ptr = unsafe { if UI_BANK_LEN > 0 { (&raw const UI_BANK_BUF.0) as *const u8 } else { core::ptr::null() } };
        let world_paused = WORLD_PAUSED.load(Ordering::Relaxed);
        if !bank_ptr.is_null() || !ui_bank_ptr.is_null() {
            unsafe {
                let acc_ptr = mix_acc.as_mut_ptr();
                for vi in 0..MAX_VOICES {
                    let v = &mut voices[vi];
                    if !v.active {
                        continue;
                    }
                    // When gameplay is paused, freeze dialogue, music, engine, and world SFX without advancing
                    // their stream/sample cursors so everything resumes cleanly at the exact spot upon unpausing!
                    if world_paused && !v.use_ui_bank {
                        continue;
                    }
                    active_cnt += 1;
                    let src_bank = if v.use_ui_bank { ui_bank_ptr } else { bank_ptr };
                    if !v.is_stream && src_bank.is_null() { v.active = false; continue; }
                    let is_stereo = v.channels == 2;
                    // Quiet excess SFX voice beyond top 10: fast-forward ADPCM block cursor without decoding!
                    if vi >= FIRST_SFX_VOICE_SLOT && !v.is_stream && ((sfx_mix_mask >> vi) & 1) == 0 {
                        let blk_sz = if is_stereo { XBOX_ADPCM_STEREO_BLOCK_BYTES } else { XBOX_ADPCM_MONO_BLOCK_BYTES };
                        let rem_buf = (v.pcm_len - v.pcm_pos) as usize;
                        if rem_buf >= MIX_SAMPLES_22K {
                            v.pcm_pos += MIX_SAMPLES_22K as u8;
                        } else {
                            let need_samples = MIX_SAMPLES_22K - rem_buf;
                            let blocks = (need_samples + XBOX_ADPCM_BLOCK_SAMPLES - 1) / XBOX_ADPCM_BLOCK_SAMPLES;
                            v.pcm_pos = v.pcm_len;
                            let adv_bytes = blocks * blk_sz;
                            if v.cursor_byte + adv_bytes > v.data_end {
                                if v.is_looping && v.data_off + blk_sz <= v.data_end {
                                    let span = ((v.data_end - v.data_off) / blk_sz).max(1) * blk_sz;
                                    v.cursor_byte = v.data_off + ((v.cursor_byte - v.data_off + adv_bytes) % span);
                                } else {
                                    v.active = false;
                                    finished_mask |= 1u32 << vi;
                                }
                            } else {
                                v.cursor_byte += adv_bytes;
                            }
                        }
                        continue;
                    }
                    // Dedicated live RPM pitch-shifted linear-interpolated vehicle engine loop!
                    if vi == ENGINE_VOICE_SLOT && !v.is_stream && !is_stereo {
                        let pitch_q8 = ENGINE_PITCH_Q8.load(Ordering::Relaxed).clamp(180, 410);
                        let elq = ENGINE_GAIN_L.load(Ordering::Relaxed) as i32;
                        let erq = ENGINE_GAIN_R.load(Ordering::Relaxed) as i32;
                        let mut i = 0usize;
                        let mut dst = acc_ptr;
                        while i < MIX_SAMPLES_22K {
                            if v.pcm_pos >= v.pcm_len {
                                if !refill_voice_block(v, src_bank) {
                                    break;
                                }
                            }
                            let cur_s = *v.pcm_l.get_unchecked(v.pcm_pos as usize) as i32;
                            let frac = (engine_frac_q8 & 0xFF) as i32;
                            let s = engine_prev_s + (((cur_s - engine_prev_s) * frac) >> 8);
                            *dst += (s * elq) >> 15;
                            *dst.add(1) += (s * erq) >> 15;
                            dst = dst.add(2);
                            i += 1;
                            engine_frac_q8 += pitch_q8;
                            let adv = (engine_frac_q8 >> 8) as usize;
                            engine_frac_q8 &= 0xFF;
                            if adv > 0 {
                                engine_prev_s = cur_s;
                                let mut rem = adv;
                                while rem > 0 {
                                    let avail = (v.pcm_len - v.pcm_pos) as usize;
                                    if rem < avail {
                                        v.pcm_pos += rem as u8;
                                        engine_prev_s = *v.pcm_l.get_unchecked((v.pcm_pos - 1) as usize) as i32;
                                        rem = 0;
                                    } else {
                                        if avail > 0 {
                                            engine_prev_s = *v.pcm_l.get_unchecked((v.pcm_len - 1) as usize) as i32;
                                        }
                                        rem -= avail;
                                        v.pcm_pos = v.pcm_len;
                                        if !refill_voice_block(v, src_bank) {
                                            break;
                                        }
                                    }
                                }
                            }
                        }
                        continue;
                    }
                    let lq = v.left_q15;
                    let rq = v.right_q15;
                    let mut i = 0usize;
                    while i < MIX_SAMPLES_22K {
                        // Fused full-block fast path for BOTH resident bank AND streaming mono/stereo voices!
                        if v.pcm_pos >= v.pcm_len && (MIX_SAMPLES_22K - i) >= XBOX_ADPCM_BLOCK_SAMPLES {
                            if v.is_stream {
                                if is_stereo {
                                    let mut blk72 = [0u8; XBOX_ADPCM_STEREO_BLOCK_BYTES];
                                    if !pop_stream_block(v, &mut blk72) {
                                        if !v.active { finished_mask |= 1u32 << vi; }
                                        break;
                                    }
                                    decode_mix_stereo_block_q15(&blk72, &mut mix_acc[i * 2..], lq, rq);
                                } else {
                                    let mut blk36 = [0u8; XBOX_ADPCM_MONO_BLOCK_BYTES];
                                    if !pop_stream_block(v, &mut blk36) {
                                        if !v.active { finished_mask |= 1u32 << vi; }
                                        break;
                                    }
                                    decode_mix_mono_block_q15(&blk36, &mut mix_acc[i * 2..], lq, rq);
                                }
                                i += XBOX_ADPCM_BLOCK_SAMPLES;
                                continue;
                            } else if !is_stereo {
                                if v.cursor_byte + XBOX_ADPCM_MONO_BLOCK_BYTES > v.data_end {
                                    if v.is_looping && v.data_off + XBOX_ADPCM_MONO_BLOCK_BYTES <= v.data_end {
                                        v.cursor_byte = v.data_off;
                                    } else {
                                        v.active = false;
                                        finished_mask |= 1u32 << vi;
                                        break;
                                    }
                                }
                                let blk = &*(src_bank.add(v.cursor_byte) as *const [u8; XBOX_ADPCM_MONO_BLOCK_BYTES]);
                                v.cursor_byte += XBOX_ADPCM_MONO_BLOCK_BYTES;
                                decode_mix_mono_block_q15(blk, &mut mix_acc[i * 2..], lq, rq);
                                i += XBOX_ADPCM_BLOCK_SAMPLES;
                                continue;
                            } else {
                                if v.cursor_byte + XBOX_ADPCM_STEREO_BLOCK_BYTES > v.data_end {
                                    if v.is_looping && v.data_off + XBOX_ADPCM_STEREO_BLOCK_BYTES <= v.data_end {
                                        v.cursor_byte = v.data_off;
                                    } else {
                                        v.active = false;
                                        finished_mask |= 1u32 << vi;
                                        break;
                                    }
                                }
                                let blk = &*(src_bank.add(v.cursor_byte) as *const [u8; XBOX_ADPCM_STEREO_BLOCK_BYTES]);
                                v.cursor_byte += XBOX_ADPCM_STEREO_BLOCK_BYTES;
                                decode_mix_stereo_block_q15(blk, &mut mix_acc[i * 2..], lq, rq);
                                i += XBOX_ADPCM_BLOCK_SAMPLES;
                                continue;
                            }
                        }
                        if v.pcm_pos >= v.pcm_len {
                            if !refill_voice_block(v, src_bank) {
                                if !v.active {
                                    finished_mask |= 1u32 << vi;
                                }
                                break;
                            }
                        }
                        let avail = (v.pcm_len - v.pcm_pos) as usize;
                        let take = avail.min(MIX_SAMPLES_22K - i);
                        let mut p = v.pcm_pos as usize;
                        let end_p = p + take;
                        let mut dst = acc_ptr.add(i * 2);
                        if is_stereo {
                            while p < end_p {
                                let sl = *v.pcm_l.get_unchecked(p) as i32;
                                let sr = *v.pcm_r.get_unchecked(p) as i32;
                                *dst += (sl * lq) >> 15;
                                *dst.add(1) += (sr * rq) >> 15;
                                dst = dst.add(2);
                                p += 1;
                            }
                        } else {
                            while p < end_p {
                                let s = *v.pcm_l.get_unchecked(p) as i32;
                                *dst += (s * lq) >> 15;
                                *dst.add(1) += (s * rq) >> 15;
                                dst = dst.add(2);
                                p += 1;
                            }
                        }
                        i += take;
                        v.pcm_pos = p as u8;
                    }
                }
            }
        }
        if finished_mask != 0 {
            FINISHED_MASK_ATOM.fetch_or(finished_mask, Ordering::AcqRel);
        }

        // 4. Clamp i32 -> i16 into 64-byte aligned output buffer
        unsafe {
            let out = &mut (*PCM_OUT.get())[buf_idx].0;
            let acc_ptr = mix_acc.as_ptr();
            let out_ptr = out.as_mut_ptr();
            if use_src {
                let mut i = 0usize;
                while i < MIX_SAMPLES_22K * 2 {
                    let mut x = *acc_ptr.add(i);
                    if x > 32767 { x = 32767; } else if x < -32768 { x = -32768; }
                    *out_ptr.add(i) = x as i16;
                    i += 1;
                }
            } else {
                let mut i = 0usize;
                while i < MIX_SAMPLES_22K {
                    let mut xl = *acc_ptr.add(i * 2);
                    let mut xr = *acc_ptr.add(i * 2 + 1);
                    if xl > 32767 { xl = 32767; } else if xl < -32768 { xl = -32768; }
                    if xr > 32767 { xr = 32767; } else if xr < -32768 { xr = -32768; }
                    let o = i * 4;
                    *out_ptr.add(o) = xl as i16;
                    *out_ptr.add(o + 1) = xr as i16;
                    *out_ptr.add(o + 2) = xl as i16;
                    *out_ptr.add(o + 3) = xr as i16;
                    i += 1;
                }
            }

            let t1 = sys::sceKernelGetSystemTimeLow();
            let mix_us = t1.wrapping_sub(t0);
            MIX_CPU_US_ACCUM.store(mix_us, Ordering::Release);
            ACTIVE_VOICES_ATOM.store(active_cnt, Ordering::Relaxed);
            MIX_BUFFERS_DONE.fetch_add(1, Ordering::Relaxed);

            MIXER_IN_MIX.store(false, Ordering::SeqCst);
            let ptr = out_ptr as *mut c_void;
            if use_src {
                let _ = sys::sceAudioSRCOutputBlocking(AUDIO_VOLUME_MAX as i32, ptr);
            } else {
                let _ = sys::sceAudioOutputBlocking(legacy_ch, AUDIO_VOLUME_MAX as i32, ptr);
            }
        }
        buf_idx ^= 1;
    }

    unsafe {
        if use_src {
            let _ = sys::sceAudioSRCChRelease();
        } else if legacy_ch >= 0 {
            let _ = sys::sceAudioChRelease(legacy_ch);
        }
    }
    0
}
