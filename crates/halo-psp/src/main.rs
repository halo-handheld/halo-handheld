//! halo-psp: Phase 0 (816 KB VRAM, 40 MB MEMSIZE=1, 30 fps pacing, GE timing, profiler overlay/CSV)
//! + Phase 1 (HPAK loader, PVS + 6-plane frustum culling, ViewConfig + fog, Xbox lightmap vertex colors,
//!            1.2 MB VRAM swizzled CLUT8 cache, 32 m far terrain + 512 px sheet, sky dome, 4 surface presets)
//! + Phase 2 (30 Hz `halo-sim` world, BSP collision, data-driven 18-action controls, first-person camera,
//!            first-person weapon viewmodel, firing/grenades/aim-assist, and minimal GE sprite HUD).
#![no_std]
#![no_main]
#![cfg_attr(target_os = "psp", feature(asm_experimental_arch))]
#![cfg_attr(not(feature = "profiler"), allow(unused))]

mod adhoc;
#[cfg(target_os = "psp")]
mod inet;
#[cfg(target_os = "psp")]
mod radio;
mod mp_backend;
mod mp_content;
mod mp_session;
#[cfg(feature = "duel-trace")]
mod duel_trace;
mod hud;
mod near_clip;
mod fp_renderer;
mod persist;
mod prop_renderer;
mod script_loader;
mod hud_assets;
mod memory;
mod paths;
mod helmets;
mod models;
mod audio;
mod font;
#[cfg(target_os = "psp")]
mod pgf_font;
mod menu_ui;
mod osk;
mod ui_assets;
mod stream;
#[cfg(feature = "profiler")]
mod overlay;

use core::ffi::c_void;
use core::ptr;
use core::sync::atomic::{AtomicU32, Ordering};
use halo_menu::{MenuAction, MenuScreen, MenuSfx, MenuState};
use halo_prof::{elapsed_us, us_to_ms, FrameSample, Psp3000MemoryReport};
use halo_sim::checkpoint::{load_checkpoint, save_checkpoint, CHECKPOINT_MAX_BYTES};
use halo_sim::controls::{ControlsConfig, CONTROLS_BIN_SIZE};
use pack_format::campaign::{mission_by_id, CAMPAIGN_MISSIONS, CAMPAIGN_MISSION_COUNT};
use halo_sim::{collision::{raycast_world, CollisionWorld}, sim_sin_cos, WeaponKind, World};
use memory::BootMemory;
use halo_sim::ai::AiViewParams;
use pack_format::{pack_pathfinding, parse_shared_header, shared_encounters, shared_scripts};
use pack_format::{
    batch_vertices, cluster_batches, cluster_vertices, cluster_visible, far_tile_far_vertices,
    far_tile_near_batches, pack_clusters, pack_collision, pack_far_tiles, pack_textures,
    parse_header, InputTick, PackCluster, SurfacePreset, ViewConfig, TEX_FMT_DXT1,
};
use psp::sys::{
    self, AlphaFunc, BlendFactor, BlendOp, ClearBuffer, ClutPixelFormat, CtrlMode, DepthFunc,
    DisplayPixelFormat, FrontFaceDirection, GuCallbackId, GuContextType, GuPrimitive, GuState,
    GuSyncBehavior, GuSyncMode, GuTexWrapMode, IoOpenFlags, MatrixMode, MipmapLevel, SceCtrlData,
    ScePspFVector3, ShadingModel, TextureColorComponent, TextureEffect, TextureFilter, TextureLevelMode,
    TexturePixelFormat, VertexType,
};
use psp::vram_alloc::get_vram_allocator;
use psp_math::{Mat4, Vec3, Vec4};

// Custom PSP module header (equivalent to `psp::module!("halo_psp", 1, 0)`) that captures
// `argv[0]`'s parent folder into `paths::init_from_argv` so all file I/O (main + worker
// threads) works in CategoryLite subfolders, PSP Go `ef0:`, and renamed install folders.
#[doc(hidden)]
mod __psp_module {
    #[no_mangle]
    #[link_section = ".rodata.sceModuleInfo"]
    #[used]
    static MODULE_INFO: psp::Align16<psp::sys::SceModuleInfo> =
        psp::Align16(psp::sys::SceModuleInfo {
            mod_attribute: 0,
            mod_version: [1, 0],
            mod_name: psp::sys::SceModuleInfo::name("halo_psp"),
            terminal: 0,
            gp_value: unsafe { &_gp },
            stub_top: unsafe { &__lib_stub_top },
            stub_end: unsafe { &__lib_stub_bottom },
            ent_top: unsafe { &__lib_ent_top },
            ent_end: unsafe { &__lib_ent_bottom },
        });

    extern "C" {
        static _gp: u8;
        static __lib_ent_bottom: u8;
        static __lib_ent_top: u8;
        static __lib_stub_bottom: u8;
        static __lib_stub_top: u8;
    }

    #[no_mangle]
    #[link_section = ".lib.ent"]
    #[used]
    static LIB_ENT: psp::sys::SceLibraryEntry = psp::sys::SceLibraryEntry {
        name: core::ptr::null(),
        version: (1, 0),
        attribute: psp::sys::SceLibAttr::SCE_LIB_IS_SYSLIB,
        entry_len: 4,
        var_count: 1,
        func_count: 1,
        entry_table: &LIB_ENT_TABLE,
    };

    #[no_mangle]
    #[link_section = ".rodata.sceResident"]
    #[used]
    static LIB_ENT_TABLE: psp::sys::SceLibraryEntryTable = psp::sys::SceLibraryEntryTable {
        module_start_nid: 0xd632acdb,
        module_info_nid: 0xf01d73a7,
        module_start,
        module_info: &MODULE_INFO.0,
    };

    use core::ffi::c_void;

    #[no_mangle]
    extern "C" fn module_start(argc_bytes: usize, argv: *mut c_void) -> isize {
        extern "C" fn main_thread(argc: usize, argv: *mut c_void) -> i32 {
            #[cfg(target_os = "psp")]
            unsafe {
                super::paths::init_from_argv(argc, argv as *const u8);
            }
            let _ = psp::catch_unwind(super::psp_main);
            0
        }

        unsafe {
            let id = psp::sys::sceKernelCreateThread(
                b"main_thread\0".as_ptr(),
                main_thread,
                32,
                256 * 1024,
                psp::sys::ThreadAttributes::USER | psp::sys::ThreadAttributes::VFPU,
                core::ptr::null_mut(),
            );
            psp::sys::sceKernelStartThread(id, argc_bytes, argv);
        }

        0
    }
}

/// Real PSP-3000 hardware fix (`real-hw-gotchas.md` §6):
/// PSP firmware starts every user thread with `FCR31 = 0x00000E00` (traps enabled for Invalid Operation,
/// Divide-By-Zero, and Overflow), which can hard-power-off real consoles on float edge cases while PPSSPP
/// never traps! Clear all trap enables & cause bits and enable Flush-to-Zero (`FCR31 = 0x01000000`).
#[inline(never)]
pub fn clear_fpu_traps() {
    #[cfg(target_os = "psp")]
    unsafe {
        let mut fcr: u32;
        core::arch::asm!(".set push", ".set noat", "cfc1 {0}, $31", ".set pop", out(reg) fcr, options(nomem, nostack));
        fcr = (fcr & !0x0003_FF80) | (1 << 24);
        core::arch::asm!(".set push", ".set noat", "ctc1 {0}, $31", ".set pop", in(reg) fcr, options(nomem, nostack));
    }
}

/// Milestone-only hardware diagnostic trace written ONLY during boot, mission loads, and first 3 frames
/// (zero runtime Memory Stick I/O during gameplay — respects `file-io-memory-stick.md` §5!).
static mut TRACE_INIT: bool = false;
static mut TRACE_ENABLED: bool = false;
macro_rules! mark {
    ($($arg:tt)*) => {{
        use core::fmt::Write;
        let mut line = halo_prof::StackBuf::<192>::new();
        let _ = write!(line, $($arg)*);
        trace_step(line.as_str());
    }};
}

unsafe fn trace_step(msg: &str) {
    use core::fmt::Write;
    if !TRACE_ENABLED { return; }
    let mut entry = halo_prof::StackBuf::<256>::new();
    let _ = writeln!(entry, "{} {}", sys::sceKernelGetSystemTimeLow(), msg);
    let flags = if !TRACE_INIT {
        TRACE_INIT = true;
        IoOpenFlags::WR_ONLY | IoOpenFlags::CREAT | IoOpenFlags::TRUNC
    } else {
        IoOpenFlags::WR_ONLY | IoOpenFlags::CREAT | IoOpenFlags::APPEND
    };
    let fd = paths::open_app_file("perf/boot_trace.txt", flags, 0o777);
    if fd.0 >= 0 {
        let bytes = entry.as_bytes();
        let _ = sys::sceIoWrite(fd, bytes.as_ptr() as *const c_void, bytes.len());
        sys::sceIoClose(fd);
    }
}


const SCREEN_WIDTH: u32 = 480;
const SCREEN_HEIGHT: u32 = 272;
const BUF_WIDTH: u32 = 512;
const VBLANKS_PER_FRAME: u32 = 2;
const MAX_CACHED_TEXTURES: usize = 128;

static GE_FINISH_US: AtomicU32 = AtomicU32::new(0);

extern "C" fn ge_finish_callback(_id: i32, _arg: *mut c_void) {
    let now = unsafe { sys::sceKernelGetSystemTimeLow() };
    GE_FINISH_US.store(now, Ordering::Relaxed);
}

#[repr(C, align(16))]
#[derive(Clone, Copy)]
struct ColorVert {
    color: u32,
    x: f32,
    y: f32,
    z: f32,
}

/// Step 2.7: First-person weapon box mesh (12 tris = 36 verts, camera-space right-hand mount).
/// Replaced with cooked Xbox `weapons\assault rifle\fp\fp` mesh + 128px CLUT8 texture in Step 2.7b.
static FP_WEAPON_VERTS: [ColorVert; 36] = [
    // Front face (muzzle)
    ColorVert { color: 0xFF30_3438, x: -0.05, y: -0.06, z: -0.55 },
    ColorVert { color: 0xFF30_3438, x:  0.05, y: -0.06, z: -0.55 },
    ColorVert { color: 0xFF50_5860, x:  0.05, y:  0.05, z: -0.55 },
    ColorVert { color: 0xFF30_3438, x: -0.05, y: -0.06, z: -0.55 },
    ColorVert { color: 0xFF50_5860, x:  0.05, y:  0.05, z: -0.55 },
    ColorVert { color: 0xFF50_5860, x: -0.05, y:  0.05, z: -0.55 },
    // Top cowling (MA5B dark steel + cyan ammo display accent)
    ColorVert { color: 0xFF70_7880, x: -0.05, y:  0.05, z: -0.55 },
    ColorVert { color: 0xFF70_7880, x:  0.05, y:  0.05, z: -0.55 },
    ColorVert { color: 0xFFE0_C050, x:  0.06, y:  0.08, z: -0.05 },
    ColorVert { color: 0xFF70_7880, x: -0.05, y:  0.05, z: -0.55 },
    ColorVert { color: 0xFFE0_C050, x:  0.06, y:  0.08, z: -0.05 },
    ColorVert { color: 0xFFE0_C050, x: -0.06, y:  0.08, z: -0.05 },
    // Left side (facing camera center)
    ColorVert { color: 0xFF58_6068, x: -0.05, y: -0.06, z: -0.55 },
    ColorVert { color: 0xFF68_7078, x: -0.05, y:  0.05, z: -0.55 },
    ColorVert { color: 0xFF48_5058, x: -0.06, y:  0.08, z: -0.05 },
    ColorVert { color: 0xFF58_6068, x: -0.05, y: -0.06, z: -0.55 },
    ColorVert { color: 0xFF48_5058, x: -0.06, y:  0.08, z: -0.05 },
    ColorVert { color: 0xFF38_3E44, x: -0.06, y: -0.08, z: -0.05 },
    // Right side
    ColorVert { color: 0xFF40_464C, x:  0.05, y: -0.06, z: -0.55 },
    ColorVert { color: 0xFF30_353A, x:  0.06, y: -0.08, z: -0.05 },
    ColorVert { color: 0xFF48_5058, x:  0.06, y:  0.08, z: -0.05 },
    ColorVert { color: 0xFF40_464C, x:  0.05, y: -0.06, z: -0.55 },
    ColorVert { color: 0xFF48_5058, x:  0.06, y:  0.08, z: -0.05 },
    ColorVert { color: 0xFF58_6068, x:  0.05, y:  0.05, z: -0.55 },
    // Bottom
    ColorVert { color: 0xFF28_2C30, x: -0.05, y: -0.06, z: -0.55 },
    ColorVert { color: 0xFF28_2C30, x: -0.06, y: -0.08, z: -0.05 },
    ColorVert { color: 0xFF28_2C30, x:  0.06, y: -0.08, z: -0.05 },
    ColorVert { color: 0xFF28_2C30, x: -0.05, y: -0.06, z: -0.55 },
    ColorVert { color: 0xFF28_2C30, x:  0.06, y: -0.08, z: -0.05 },
    ColorVert { color: 0xFF28_2C30, x:  0.05, y: -0.06, z: -0.55 },
    // Back cap
    ColorVert { color: 0xFF38_4048, x: -0.06, y: -0.08, z: -0.05 },
    ColorVert { color: 0xFF50_5860, x: -0.06, y:  0.08, z: -0.05 },
    ColorVert { color: 0xFF50_5860, x:  0.06, y:  0.08, z: -0.05 },
    ColorVert { color: 0xFF38_4048, x: -0.06, y: -0.08, z: -0.05 },
    ColorVert { color: 0xFF50_5860, x:  0.06, y:  0.08, z: -0.05 },
    ColorVert { color: 0xFF38_4048, x:  0.06, y: -0.08, z: -0.05 },
];

const SKY_SEGS: usize = 16;
const SKY_VERTS_COUNT: usize = SKY_SEGS * 15;
#[derive(Clone, Copy)]
struct DrawCmd {
    sort_key: u32,
    cluster_idx: u16,
    batch_idx: u16,
}

static mut BSP_DRAW_CMDS: [DrawCmd; 2048] = [DrawCmd { sort_key: 0, cluster_idx: 0, batch_idx: 0 }; 2048];
static mut BSP_VIS_PAIRS: [(usize, f32); 256] = [(0, 0.0); 256];
static mut BSP_VIS_CLUSTERS: [usize; 256] = [0; 256];
static mut BSP_FT_ORDER: [(usize, f32); 256] = [(0, 0.0); 256];
static mut BSP_FAR_LIST: [usize; 256] = [0; 256];
static mut BSP_NEAR_TILE_CMDS: [(u16, u16, u16); 1024] = [(0, 0, 0); 1024];
static mut PROP_COL_GRID: halo_sim::collision::PropCollisionGrid = halo_sim::collision::PropCollisionGrid::EMPTY;
static mut NAV_EDGE_OVERLAY: halo_sim::ai::NavEdgeOverlay = halo_sim::ai::NavEdgeOverlay::EMPTY;

static mut SKY_DOME: [ColorVert; SKY_VERTS_COUNT] = [ColorVert { color: 0, x: 0.0, y: 0.0, z: 0.0 }; SKY_VERTS_COUNT];

#[repr(C, align(16))]
struct RootDlist([u32; 64]);
/// Two 16-byte-aligned 256-byte root Direct display lists (`sceGuStart(Direct)` -> `sceGuCallList(dl)` -> `sceGuFinish()`).
static mut ROOT_DLISTS: [RootDlist; 2] = [RootDlist([0; 64]), RootDlist([0; 64])];

#[inline(always)]
fn make_ts_mat(center: [f32; 3], scale: [f32; 3]) -> sys::ScePspFMatrix4 {
    sys::ScePspFMatrix4 {
        x: sys::ScePspFVector4 { x: scale[0], y: 0.0, z: 0.0, w: 0.0 },
        y: sys::ScePspFVector4 { x: 0.0, y: scale[1], z: 0.0, w: 0.0 },
        z: sys::ScePspFVector4 { x: 0.0, y: 0.0, z: scale[2], w: 0.0 },
        w: sys::ScePspFVector4 { x: center[0], y: center[1], z: center[2], w: 1.0 },
    }
}

/// Partition the 1,016 KB `mission_vram` slab between `SharedAssets` (prioritized live models) and
/// `BSP` textures so each mission maximizes eDRAM hit rate without ever spilling core foreground art!
#[inline]
fn shared_vram_cap_for_mission(mission_id: u8) -> usize {
    if pack_format::campaign::MpMatchConfig::is_mp_mission(mission_id) {
        352 * 1024 // MP live shared (with 256px Spartan/Warthog/Ghost!) -> leaves 624 KB for MP BSP (100% in VRAM!)
    } else if mission_id == 0 || mission_id == pack_format::campaign::FIREFIGHT_SPARK_MISSION_ID {
        576 * 1024 // a10 / ff_spark live shared (574 KB Flood tex!) -> leaves 440 KB for BSP (435 KB = 100% in VRAM!)
    } else {
        480 * 1024 // a30/b30/ff_halo: mipmapped 256px hero Covenant + vehicles -> leaves 496 KB for BSP + detail maps!
    }
}

const SPACE_STAR_COUNT: usize = 128;
static mut SPACE_STARS: [ColorVert; SPACE_STAR_COUNT] = [ColorVert { color: 0, x: 0.0, y: 0.0, z: 0.0 }; SPACE_STAR_COUNT];

fn init_space_stars() {
    let mut rng: u32 = 0x1170_C0DE;
    let mut next_f = || -> f32 {
        rng = rng.wrapping_mul(1664525).wrapping_add(1013904223);
        ((rng >> 8) as f32) * (1.0 / 16777216.0)
    };
    let palette: [u32; 4] = [0xFFFF_FFFF, 0xFFFF_E8D0, 0xFFD8_ECFF, 0xFFC0_D0E0];
    for i in 0..SPACE_STAR_COUNT {
        let theta = next_f() * core::f32::consts::TAU;
        let z = next_f() * 2.0 - 1.0;
        let r_xy = psp_math::sqrtf_approx((1.0 - z * z).max(0.0));
        let (st, ct) = sim_sin_cos(theta);
        let dist = 120.0f32;
        unsafe {
            SPACE_STARS[i] = ColorVert {
                color: palette[i & 3],
                x: r_xy * ct * dist,
                y: r_xy * st * dist,
                z: z * dist,
            };
        }
    }
}

fn init_sky_dome(horizon_abgr: u32, mid_abgr: u32, zenith_abgr: u32) {
    // 4-ring sky dome with a solid fog-matched horizon mist band (nadir -> +8 deg)
    // so 100%-fogged cliffs, hills, trees & buildings dissolve seamlessly into the sky!
    // Gentle Halo CE sky gradient: solid fog mist up to +20 deg (covering canyon cliff tops!)
    // then smoothly deepening toward Halo sky blue at zenith so tall fogged cliffs never silhouette!
    init_space_stars();
    let r = 22.0f32;
    let r_mid = 17.0f32;
    let z_nadir = -22.0f32;
    let z_band = 8.0f32;
    let z_mid = 15.0f32;
    let z_top = 22.0f32;

    let mut idx = 0usize;
    for s in 0..SKY_SEGS {
        let a0 = (s as f32) * (core::f32::consts::TAU / SKY_SEGS as f32);
        let a1 = ((s + 1) as f32) * (core::f32::consts::TAU / SKY_SEGS as f32);
        let (s0, c0) = sim_sin_cos(a0);
        let (s1, c1) = sim_sin_cos(a1);
        let n0 = ColorVert { color: horizon_abgr, x: c0 * r, y: s0 * r, z: z_nadir };
        let n1 = ColorVert { color: horizon_abgr, x: c1 * r, y: s1 * r, z: z_nadir };
        let b0 = ColorVert { color: horizon_abgr, x: c0 * r, y: s0 * r, z: z_band };
        let b1 = ColorVert { color: horizon_abgr, x: c1 * r, y: s1 * r, z: z_band };
        let m0 = ColorVert { color: mid_abgr, x: c0 * r_mid, y: s0 * r_mid, z: z_mid };
        let m1 = ColorVert { color: mid_abgr, x: c1 * r_mid, y: s1 * r_mid, z: z_mid };
        let top = ColorVert { color: zenith_abgr, x: 0.0, y: 0.0, z: z_top };
        unsafe {
            // Solid horizon-mist lower skirt (nadir -> +3.2 wu)
            SKY_DOME[idx] = n0;
            SKY_DOME[idx + 1] = b0;
            SKY_DOME[idx + 2] = n1;
            SKY_DOME[idx + 3] = n1;
            SKY_DOME[idx + 4] = b0;
            SKY_DOME[idx + 5] = b1;
            // Horizon mist -> mid sky gradient
            SKY_DOME[idx + 6] = b0;
            SKY_DOME[idx + 7] = m0;
            SKY_DOME[idx + 8] = b1;
            SKY_DOME[idx + 9] = b1;
            SKY_DOME[idx + 10] = m0;
            SKY_DOME[idx + 11] = m1;
            // Mid sky -> zenith cap
            SKY_DOME[idx + 12] = m0;
            SKY_DOME[idx + 13] = top;
            SKY_DOME[idx + 14] = m1;
        }
        idx += 15;
    }
    unsafe {
        sys::sceKernelDcacheWritebackRange(
            &raw const SKY_DOME as *const c_void,
            core::mem::size_of_val(&*(&raw const SKY_DOME)) as u32,
        );
        sys::sceKernelDcacheWritebackRange(
            &raw const SPACE_STARS as *const c_void,
            core::mem::size_of_val(&*(&raw const SPACE_STARS)) as u32,
        );
    }
}

fn try_load_file(candidates: &[&[u8]], dst: &mut [u8]) -> Option<(usize, usize)> {
    let mut pbuf = [0u8; paths::PATH_BUF_LEN];
    for (ci, path) in candidates.iter().enumerate() {
        let resolved = paths::resolve_z(path, &mut pbuf);
        unsafe {
            let fd = sys::sceIoOpen(resolved.as_ptr(), IoOpenFlags::RD_ONLY, 0);
            if fd.0 < 0 {
                continue;
            }
            let fsize = sys::sceIoLseek(fd, 0, sys::IoWhence::End);
            if fsize <= 0 || fsize > dst.len() as i64 || sys::sceIoLseek(fd, 0, sys::IoWhence::Set) != 0 {
                sys::sceIoClose(fd);
                continue;
            }
            let want = fsize as usize;
            let mut got = 0usize;
            while got < want {
                let chunk = (want - got).min(256 * 1024);
                let n = sys::sceIoRead(fd, dst.as_mut_ptr().add(got) as *mut c_void, chunk as u32);
                if n <= 0 {
                    break;
                }
                got += n as usize;
            }
            sys::sceIoClose(fd);
            if got == want {
                sys::sceKernelDcacheWritebackRange(dst.as_ptr() as *const c_void, got as u32);
                return Some((got, ci));
            }
        }
    }
    None
}

struct Frustum {
    planes: [[f32; 4]; 6],
}

impl Frustum {
    fn from_camera(
        eye: [f32; 3],
        fwd: [f32; 3],
        right: [f32; 3],
        up: [f32; 3],
        half_tan_y: f32,
        aspect: f32,
        near: f32,
        far: f32,
    ) -> Self {
        let dot = |a: [f32; 3], b: [f32; 3]| a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
        let make_plane = |n: [f32; 3], pt: [f32; 3]| [n[0], n[1], n[2], -dot(n, pt)];
        let half_tan_x = half_tan_y * aspect;

        let near_pt = [eye[0] + fwd[0] * near, eye[1] + fwd[1] * near, eye[2] + fwd[2] * near];
        let far_pt = [eye[0] + fwd[0] * far, eye[1] + fwd[1] * far, eye[2] + fwd[2] * far];
        let neg_fwd = [-fwd[0], -fwd[1], -fwd[2]];

        let left_n = [fwd[0] * half_tan_x + right[0], fwd[1] * half_tan_x + right[1], fwd[2] * half_tan_x + right[2]];
        let right_n = [fwd[0] * half_tan_x - right[0], fwd[1] * half_tan_x - right[1], fwd[2] * half_tan_x - right[2]];
        let bottom_n = [fwd[0] * half_tan_y + up[0], fwd[1] * half_tan_y + up[1], fwd[2] * half_tan_y + up[2]];
        let top_n = [fwd[0] * half_tan_y - up[0], fwd[1] * half_tan_y - up[1], fwd[2] * half_tan_y - up[2]];

        Self {
            planes: [
                make_plane(fwd, near_pt),
                make_plane(neg_fwd, far_pt),
                make_plane(left_n, eye),
                make_plane(right_n, eye),
                make_plane(bottom_n, eye),
                make_plane(top_n, eye),
            ],
        }
    }

    fn intersects_aabb(&self, min: [f32; 3], max: [f32; 3]) -> bool {
        for p in &self.planes {
            let px = if p[0] >= 0.0 { max[0] } else { min[0] };
            let py = if p[1] >= 0.0 { max[1] } else { min[1] };
            let pz = if p[2] >= 0.0 { max[2] } else { min[2] };
            if p[0] * px + p[1] * py + p[2] * pz + p[3] < 0.0 {
                return false;
            }
        }
        true
    }
}

/// Collect ALL BSP clusters whose padded AABB contains `cam` (unioning PVS across overlapping
/// doorway/corridor/hillside clusters so rooms & buildings NEVER pop out transparently!).
fn find_camera_clusters(clusters: &[PackCluster], cam: [f32; 3]) -> ([u32; 8], usize) {
    let mut out = [0u32; 8];
    let mut cnt = 0usize;
    let mut best_near: Option<(u32, f32)> = None;
    let pad = 0.45f32;
    for (i, c) in clusters.iter().enumerate() {
        if cam[0] >= c.aabb_min[0] - pad
            && cam[0] <= c.aabb_max[0] + pad
            && cam[1] >= c.aabb_min[1] - pad
            && cam[1] <= c.aabb_max[1] + pad
            && cam[2] >= c.aabb_min[2] - pad
            && cam[2] <= c.aabb_max[2] + pad
        {
            if cnt < out.len() {
                out[cnt] = i as u32;
                cnt += 1;
            }
        }
        let dx = cam[0] - c.center[0];
        let dy = cam[1] - c.center[1];
        let dz = cam[2] - c.center[2];
        let d2 = dx * dx + dy * dy + dz * dz;
        if best_near.map_or(true, |(_, bd)| d2 < bd) {
            best_near = Some((i as u32, d2));
        }
    }
    if cnt == 0 {
        if let Some((ni, _)) = best_near {
            out[0] = ni;
            cnt = 1;
        }
    }
    (out, cnt)
}

fn cluster_pvs_is_catchall(vis_table: &[u8], cl_cnt: u32, ci: u32) -> bool {
    if cl_cnt < 32 || vis_table.is_empty() {
        return false;
    }
    let mut vis_n = 0u32;
    for j in 0..cl_cnt {
        if cluster_visible(vis_table, cl_cnt, ci, j) {
            vis_n += 1;
        }
    }
    vis_n * 100 >= cl_cnt * 95
}

fn find_camera_clusters_pvs(
    clusters: &[PackCluster],
    vis_table: &[u8],
    cl_cnt: u32,
    cam: [f32; 3],
) -> ([u32; 8], usize) {
    let mut out = [0u32; 8];
    let mut cnt = 0usize;
    let mut best_near: Option<(u32, f32)> = None;
    let pad = 0.65f32;
    for (i, c) in clusters.iter().enumerate() {
        if cluster_pvs_is_catchall(vis_table, cl_cnt, i as u32) {
            continue;
        }
        if cam[0] >= c.aabb_min[0] - pad
            && cam[0] <= c.aabb_max[0] + pad
            && cam[1] >= c.aabb_min[1] - pad
            && cam[1] <= c.aabb_max[1] + pad
            && cam[2] >= c.aabb_min[2] - pad
            && cam[2] <= c.aabb_max[2] + pad
        {
            if cnt < out.len() {
                out[cnt] = i as u32;
                cnt += 1;
            }
        }
        // Clamped AABB distance (handles huge 600-wu ocean planes accurately when camera flies above water!)
        let nx = cam[0].clamp(c.aabb_min[0], c.aabb_max[0]) - cam[0];
        let ny = cam[1].clamp(c.aabb_min[1], c.aabb_max[1]) - cam[1];
        let nz = cam[2].clamp(c.aabb_min[2], c.aabb_max[2]) - cam[2];
        let d2 = nx * nx + ny * ny + nz * nz;
        if best_near.map_or(true, |(_, bd)| d2 < bd) {
            best_near = Some((i as u32, d2));
        }
    }
    if cnt == 0 {
        if let Some((ni, _)) = best_near {
            out[0] = ni;
            cnt = 1;
        }
    }
    (out, cnt)
}

unsafe fn apply_surface_preset(preset: SurfacePreset, fog_abgr: u32) {
    match preset {
        SurfacePreset::Opaque => {
            sys::sceGuDisable(GuState::AlphaTest);
            sys::sceGuDisable(GuState::Blend);
            sys::sceGuEnable(GuState::DepthTest);
            sys::sceGuDepthMask(0);
            sys::sceGuEnable(GuState::CullFace);
            sys::sceGuSendCommandi(sys::GeCommand::FogColor, (fog_abgr & 0x00FF_FFFF) as i32);
        }
        SurfacePreset::AlphaTest => {
            sys::sceGuEnable(GuState::AlphaTest);
            sys::sceGuAlphaFunc(AlphaFunc::Greater, 0x7F, 0xFF);
            sys::sceGuDisable(GuState::Blend);
            sys::sceGuDepthMask(0);
            sys::sceGuSendCommandi(sys::GeCommand::FogColor, (fog_abgr & 0x00FF_FFFF) as i32);
        }
        SurfacePreset::Additive => {
            sys::sceGuDisable(GuState::AlphaTest);
            sys::sceGuEnable(GuState::Blend);
            sys::sceGuBlendFunc(BlendOp::Add, BlendFactor::SrcAlpha, BlendFactor::Fix, 0, 0xFFFF_FFFF);
            sys::sceGuDepthMask(1);
            sys::sceGuDisable(GuState::CullFace);
            // Additive surfaces fog to black so glows/waterfalls dissolve cleanly instead of bright boxes
            sys::sceGuSendCommandi(sys::GeCommand::FogColor, 0);
        }
        SurfacePreset::AlphaBlend => {
            sys::sceGuDisable(GuState::AlphaTest);
            sys::sceGuEnable(GuState::Blend);
            sys::sceGuBlendFunc(
                BlendOp::Add,
                BlendFactor::SrcAlpha,
                BlendFactor::OneMinusSrcAlpha,
                0,
                0,
            );
            sys::sceGuDepthMask(1);
            sys::sceGuDisable(GuState::CullFace);
            sys::sceGuSendCommandi(sys::GeCommand::FogColor, (fog_abgr & 0x00FF_FFFF) as i32);
        }
    }
}


unsafe fn upload_bsp_textures(
    bytes: &[u8],
    vram_slab_ptr: *mut u8,
    vram_slab_cap: usize,
    tex_pixel_ptrs: &mut [*const c_void; MAX_CACHED_TEXTURES],
) -> usize {
    for p in tex_pixel_ptrs.iter_mut() {
        *p = ptr::null();
    }
    let mut used = 0usize;
    if let Some(hdr) = parse_header(bytes) {
        if let Some(textures) = pack_textures(bytes, hdr) {
            let n = textures.len().min(MAX_CACHED_TEXTURES);
            // Priority VRAM upload: put 256x256 outdoor macro terrain in 2 MB eDRAM VRAM FIRST,
            // then 128x128 walls/floors, then 64x64 small textures, and 512x512 far sheet LAST!
            for pass in 0..4u8 {
                for ti in 0..n {
                    let t = &textures[ti];
                    let tier: u8 = if t.width == 256 && t.height == 256 {
                        0
                    } else if t.width == 128 && t.height == 128 {
                        1
                    } else if t.width <= 64 && t.height <= 64 {
                        2
                    } else {
                        3
                    };
                    if tier != pass {
                        continue;
                    }
                    let p_start = t.pixels_offset as usize;
                    let p_len = t.pixel_bytes as usize;
                    if p_start + p_len > bytes.len() {
                        continue;
                    }
                    let aligned = (used + 15) & !15;
                    if !vram_slab_ptr.is_null() && aligned + p_len <= vram_slab_cap {
                        let dst = vram_slab_ptr.add(aligned);
                        ptr::copy_nonoverlapping(bytes.as_ptr().add(p_start), dst, p_len);
                        tex_pixel_ptrs[ti] = dst as *const c_void;
                        used = aligned + p_len;
                    } else {
                        tex_pixel_ptrs[ti] = bytes.as_ptr().add(p_start) as *const c_void;
                    }
                }
            }
        }
    }
    used
}

/// Bind a BSP texture with full hardware swizzled PsmT8 mipmap chain (349-510 Mpix/s on PSP-3008!)
/// and calibrated hardware AUTO LOD bias `-2.0` (`5.68 - log2(f_px)` per PSP-3008 measurements).
#[inline]
unsafe fn bind_bsp_texture(bytes: &[u8], tx: &pack_format::PackTexture, pix_ptr: *const c_void) {
    const MIP_LVLS: [MipmapLevel; 5] = [
        MipmapLevel::None,
        MipmapLevel::Level1,
        MipmapLevel::Level2,
        MipmapLevel::Level3,
        MipmapLevel::Level4,
    ];
    sys::sceGuEnable(GuState::Texture2D);
    if tx.mip_count == TEX_FMT_DXT1 {
        sys::sceGuTexMode(TexturePixelFormat::PsmDxt1, 0, 0, 0);
        sys::sceGuTexFilter(TextureFilter::Linear, TextureFilter::Linear);
        sys::sceGuTexImage(MipmapLevel::None, tx.width as i32, tx.height as i32, tx.width as i32, pix_ptr);
        return;
    }
    let pal_ptr = bytes.as_ptr().add(tx.palette_offset as usize) as *const c_void;
    sys::sceGuClutLoad(32, pal_ptr);

    let want_mips = (tx.mip_count as usize).clamp(1, 5);
    let mut valid_mips = 0usize;
    let mut off = 0usize;
    let mut mw = tx.width as usize;
    let mut mh = tx.height as usize;
    let total_bytes = tx.pixel_bytes as usize;
    while valid_mips < want_mips && mw >= 16 && mh >= 8 {
        let lvl_bytes = mw * mh;
        if off + lvl_bytes > total_bytes {
            break;
        }
        off += lvl_bytes;
        valid_mips += 1;
        mw >>= 1;
        mh >>= 1;
    }
    if valid_mips > 1 {
        sys::sceGuTexMode(TexturePixelFormat::PsmT8, (valid_mips - 1) as i32, 0, 1);
        sys::sceGuTexLevelMode(TextureLevelMode::Auto, -2.0);
        sys::sceGuTexFilter(TextureFilter::LinearMipmapLinear, TextureFilter::Linear);
        let base = pix_ptr as *const u8;
        let mut loff = 0usize;
        let mut w = tx.width as usize;
        let mut h = tx.height as usize;
        for lvl in 0..valid_mips {
            sys::sceGuTexImage(MIP_LVLS[lvl], w as i32, h as i32, w as i32, base.add(loff) as *const c_void);
            loff += w * h;
            w >>= 1;
            h >>= 1;
        }
    } else {
        sys::sceGuTexMode(TexturePixelFormat::PsmT8, 0, 0, 1);
        sys::sceGuTexFilter(TextureFilter::Linear, TextureFilter::Linear);
        sys::sceGuTexImage(MipmapLevel::None, tx.width as i32, tx.height as i32, tx.width as i32, pix_ptr);
    }
}


/// Build null-terminated `<APP_DIR>packs/<code>/<file>\0` into a stack buffer (zero alloc!).
fn build_mission_path<'a>(code: &str, file: &str, out: &'a mut [u8]) -> &'a [u8] {
    paths::app_path_parts(&["packs/", code, "/", file], out)
}

fn file_exists_z(path_z: &[u8]) -> bool {
    let mut pbuf = [0u8; paths::PATH_BUF_LEN];
    let resolved = paths::resolve_z(path_z, &mut pbuf);
    unsafe {
        let fd = sys::sceIoOpen(resolved.as_ptr(), IoOpenFlags::RD_ONLY, 0);
        if fd.0 >= 0 {
            sys::sceIoClose(fd);
            true
        } else {
            false
        }
    }
}

/// Auto-discover all installed Halo CE campaign & multiplayer missions in `<APP_DIR>packs/`.
fn discover_installed_missions() -> u32 {
    let mut mask = 0u32;
    let mut pbuf = [0u8; paths::PATH_BUF_LEN];
    for i in 0..CAMPAIGN_MISSION_COUNT {
        let pz = build_mission_path(CAMPAIGN_MISSIONS[i].code, "bsp0.hpak", &mut pbuf);
        if file_exists_z(pz) {
            mask |= 1u32 << i;
        }
    }
    mask
}

const DEBUG_LOG_PATH: &str = "debug_metrics.csv";
const DEBUG_LOG_HEADER: &[u8] = b"frame,tick,mission,bsp,fps,cpu_sim_ms,cpu_ai_ms,cpu_list_ms,ge_ms,tris,tex_changes,near_plane,px,py,pz,vx,vy,vz,yaw,pitch,on_ground,crouching,health,shield,weapon,mag_ammo,plasma_heat,plasma_charge,active_bipeds,active_proj,arena_kb,hud_mismatches,ai_combat_cnt,ai_avg_speed,obj_pops,obj_skipped,lod_flickers,prop_tri_overrun,ai_enabled,ai_riders,ai_paused,ai_orders,ai_grounded,lod_changes,lod_oscillations,near_lod_downgrades,near_billboards,audio_underruns,audio_max_gap_ms,music_restarts,hs_cinematic,hs_cryo,hs_input,wall_crossings\n";
static mut DEBUG_LOG_BUF: [u8; 65536] = [0; 65536];
static mut DEBUG_LOG_LEN: usize = 0;
static mut DEBUG_LOG_INIT: bool = false;

unsafe fn debug_log_flush() {
    let len = *core::ptr::addr_of!(DEBUG_LOG_LEN);
    if len == 0 {
        return;
    }
    let init = *core::ptr::addr_of!(DEBUG_LOG_INIT);
    let flags = if !init {
        IoOpenFlags::WR_ONLY | IoOpenFlags::CREAT | IoOpenFlags::TRUNC
    } else {
        IoOpenFlags::WR_ONLY | IoOpenFlags::CREAT | IoOpenFlags::APPEND
    };
    let fd = paths::open_app_file(DEBUG_LOG_PATH, flags, 0o777);
    if fd.0 >= 0 {
        if !init {
            sys::sceIoWrite(fd, DEBUG_LOG_HEADER.as_ptr() as *const c_void, DEBUG_LOG_HEADER.len());
            *core::ptr::addr_of_mut!(DEBUG_LOG_INIT) = true;
        }
        sys::sceIoWrite(fd, core::ptr::addr_of!(DEBUG_LOG_BUF) as *const c_void, len);
        sys::sceIoClose(fd);
    }
    *core::ptr::addr_of_mut!(DEBUG_LOG_LEN) = 0;
}

unsafe fn debug_log_push(line: &str) {
    let bytes = line.as_bytes();
    let cur = *core::ptr::addr_of!(DEBUG_LOG_LEN);
    if cur + bytes.len() >= 65536 {
        debug_log_flush();
    }
    let cur2 = *core::ptr::addr_of!(DEBUG_LOG_LEN);
    if cur2 + bytes.len() <= 65536 {
        let dst = &mut *core::ptr::addr_of_mut!(DEBUG_LOG_BUF);
        dst[cur2..cur2 + bytes.len()].copy_from_slice(bytes);
        *core::ptr::addr_of_mut!(DEBUG_LOG_LEN) = cur2 + bytes.len();
    }
}

const REC_INP_PATH: &str = "recorded_input.inp";
static mut REC_INP_BUF: [InputTick; 1024] = [InputTick { buttons: 0, lx: 128, ly: 128, _pad: [0, 0] }; 1024];
static mut REC_INP_LEN: usize = 0;
static mut REC_INP_INIT: bool = false;

unsafe fn rec_inp_reset() {
    *core::ptr::addr_of_mut!(REC_INP_LEN) = 0;
    *core::ptr::addr_of_mut!(REC_INP_INIT) = false;
}

unsafe fn rec_inp_flush() {
    let len = *core::ptr::addr_of!(REC_INP_LEN);
    if len == 0 {
        return;
    }
    let init = *core::ptr::addr_of!(REC_INP_INIT);
    let flags = if !init {
        IoOpenFlags::WR_ONLY | IoOpenFlags::CREAT | IoOpenFlags::TRUNC
    } else {
        IoOpenFlags::WR_ONLY | IoOpenFlags::CREAT | IoOpenFlags::APPEND
    };
    let fd = paths::open_app_file(REC_INP_PATH, flags, 0o777);
    if fd.0 >= 0 {
        let byte_len = len * core::mem::size_of::<InputTick>();
        sys::sceIoWrite(fd, core::ptr::addr_of!(REC_INP_BUF) as *const c_void, byte_len);
        sys::sceIoClose(fd);
        *core::ptr::addr_of_mut!(REC_INP_INIT) = true;
    }
    *core::ptr::addr_of_mut!(REC_INP_LEN) = 0;
}

unsafe fn rec_inp_push(tick: InputTick) {
    let cur = *core::ptr::addr_of!(REC_INP_LEN);
    if cur >= 1024 {
        rec_inp_flush();
    }
    let cur2 = *core::ptr::addr_of!(REC_INP_LEN);
    if cur2 < 1024 {
        let dst = &mut *core::ptr::addr_of_mut!(REC_INP_BUF);
        dst[cur2] = tick;
        *core::ptr::addr_of_mut!(REC_INP_LEN) = cur2 + 1;
    }
}

unsafe fn draw_debug_banner_bg(x0: i16, y0: i16, x1: i16, y1: i16, color: u32) {
    #[repr(C, align(4))]
    struct BgV { color: u32, x: i16, y: i16, z: i16, _pad: i16 }
    let v = sys::sceGuGetMemory((2 * core::mem::size_of::<BgV>()) as i32) as *mut BgV;
    if v.is_null() {
        return;
    }
    v.add(0).write(BgV { color, x: x0, y: y0, z: 0, _pad: 0 });
    v.add(1).write(BgV { color, x: x1, y: y1, z: 0, _pad: 0 });
    sys::sceGuDisable(GuState::Texture2D);
    sys::sceGuDisable(GuState::DepthTest);
    sys::sceGuEnable(GuState::Blend);
    sys::sceGuBlendFunc(BlendOp::Add, BlendFactor::SrcAlpha, BlendFactor::OneMinusSrcAlpha, 0, 0);
    sys::sceGuDrawArray(
        GuPrimitive::Sprites,
        VertexType::COLOR_8888 | VertexType::VERTEX_16BIT | VertexType::TRANSFORM_2D,
        2,
        ptr::null_mut(),
        v as *const c_void,
    );
    sys::sceGuDisable(GuState::Blend);
    sys::sceGuEnable(GuState::DepthTest);
}

fn load_controls_bin() -> ControlsConfig {
    let mut raw = [0u8; CONTROLS_BIN_SIZE];
    unsafe {
        let fd = paths::open_app_file("controls.bin", IoOpenFlags::RD_ONLY, 0o777);
        if fd.0 >= 0 {
            let n = sys::sceIoRead(fd, raw.as_mut_ptr() as *mut c_void, raw.len() as u32);
            sys::sceIoClose(fd);
            if n as usize == raw.len() {
                let (cfg, _ok) = ControlsConfig::from_bytes_or_default(&raw);
                return cfg;
            }
        }
    }
    ControlsConfig::default_config()
}

fn save_controls_bin(cfg: &ControlsConfig) {
    let mut raw = [0u8; CONTROLS_BIN_SIZE];
    cfg.to_bytes(&mut raw);
    unsafe {
        let fd = paths::open_app_file(
            "controls.bin",
            IoOpenFlags::WR_ONLY | IoOpenFlags::CREAT | IoOpenFlags::TRUNC,
            0o777,
        );
        if fd.0 >= 0 {
            sys::sceIoWrite(fd, raw.as_ptr() as *const c_void, raw.len());
            sys::sceIoClose(fd);
        }
    }
}

fn load_profile_bin() -> (pack_format::campaign::PlayerProfile, u8) {
    use pack_format::campaign::{PlayerProfile, PROFILE_FILE_SIZE};
    let mut raw = [0u8; PROFILE_FILE_SIZE];
    unsafe {
        let fd = paths::open_app_file("profile.bin", IoOpenFlags::RD_ONLY, 0o777);
        if fd.0 >= 0 {
            let n = sys::sceIoRead(fd, raw.as_mut_ptr() as *mut c_void, raw.len() as u32);
            sys::sceIoClose(fd);
            if n > 0 && n as usize <= raw.len() {
                if let Some((p, emb)) = PlayerProfile::decode_file_with_emblem(&raw[..n as usize]) {
                    return (p, emb);
                }
            }
        }
        // Fallback: seed initial profile name from PSP XMB system nickname
        let mut nick = [0u8; 32];
        if sys::sceUtilityGetSystemParamString(
            sys::SystemParamId::StringNickname,
            nick.as_mut_ptr(),
            nick.len() as i32,
        ) == 0
        {
            return (PlayerProfile::from_bytes(&nick, 0), 0);
        }
    }
    (PlayerProfile::DEFAULT, 0)
}

fn save_profile_bin(profile: pack_format::campaign::PlayerProfile, emblem: u8) {
    let raw = profile.encode_file_with_emblem(emblem);
    unsafe {
        let fd = paths::open_app_file(
            "profile.bin",
            IoOpenFlags::WR_ONLY | IoOpenFlags::CREAT | IoOpenFlags::TRUNC,
            0o777,
        );
        if fd.0 >= 0 {
            sys::sceIoWrite(fd, raw.as_ptr() as *const c_void, raw.len());
            sys::sceIoClose(fd);
        }
    }
}

fn load_stats_bin() -> pack_format::campaign::CareerStats {
    use pack_format::campaign::{CareerStats, STATS_FILE_SIZE};
    unsafe {
        let fd = paths::open_app_file("stats.bin", IoOpenFlags::RD_ONLY, 0o777);
        if fd.0 >= 0 {
            let mut raw = [0u8; STATS_FILE_SIZE];
            let n = sys::sceIoRead(fd, raw.as_mut_ptr() as *mut c_void, raw.len() as u32);
            sys::sceIoClose(fd);
            if n as usize == STATS_FILE_SIZE {
                if let Some(st) = CareerStats::decode_file(&raw) {
                    return st;
                }
            }
        }
    }
    CareerStats::ZERO
}

fn save_stats_bin(stats: pack_format::campaign::CareerStats) {
    let raw = stats.encode_file();
    unsafe {
        let fd = paths::open_app_file(
            "stats.bin",
            IoOpenFlags::WR_ONLY | IoOpenFlags::CREAT | IoOpenFlags::TRUNC,
            0o777,
        );
        if fd.0 >= 0 {
            sys::sceIoWrite(fd, raw.as_ptr() as *const c_void, raw.len());
            sys::sceIoClose(fd);
        }
    }
}

fn apply_controls_to_world(world: &mut World, cfg: &ControlsConfig) {
    world.controls = cfg.table;
    world.aim_assist_mode = cfg.aim_assist;
    world.look_sensitivity = cfg.look_scale();
    world.invert_look_y = cfg.invert_y;
}

const CHK_CUR_PATH: &[u8] = b"checkpoint-v2.bin\0";
const CHK_PREV_PATH: &[u8] = b"checkpoint-prev.bin\0";

fn write_raw_bin(path_z: &[u8], data: &[u8]) -> bool {
    let mut pbuf = [0u8; paths::PATH_BUF_LEN];
    let resolved = paths::resolve_z(path_z, &mut pbuf);
    unsafe {
        let fd = sys::sceIoOpen(
            resolved.as_ptr(),
            IoOpenFlags::WR_ONLY | IoOpenFlags::CREAT | IoOpenFlags::TRUNC,
            0o777,
        );
        if fd.0 < 0 {
            return false;
        }
        let mut off = 0usize;
        while off < data.len() {
            let w = sys::sceIoWrite(fd, data.as_ptr().add(off) as *const c_void, data.len() - off);
            if w <= 0 {
                break;
            }
            off += w as usize;
        }
        sys::sceIoClose(fd);
        off == data.len()
    }
}

fn read_checkpoint_path(path_z: &[u8], scratch: &mut [u8]) -> Option<usize> {
    let mut pbuf = [0u8; paths::PATH_BUF_LEN];
    let resolved = paths::resolve_z(path_z, &mut pbuf);
    unsafe {
        let fd = sys::sceIoOpen(resolved.as_ptr(), IoOpenFlags::RD_ONLY, 0o777);
        if fd.0 < 0 {
            return None;
        }
        if sys::sceIoLseek(fd, 0, sys::IoWhence::End) != scratch.len() as i64
            || sys::sceIoLseek(fd, 0, sys::IoWhence::Set) != 0
        {
            sys::sceIoClose(fd);
            return None;
        }
        let mut off = 0usize;
        while off < scratch.len() {
            let r = sys::sceIoRead(fd, scratch.as_mut_ptr().add(off) as *mut c_void, (scratch.len() - off) as u32);
            if r <= 0 {
                break;
            }
            off += r as usize;
        }
        sys::sceIoClose(fd);
        if off >= CHECKPOINT_MAX_BYTES { Some(off) } else { None }
    }
}

fn write_checkpoint_bin_with_backup(
    world: &World,
    map_id: u8,
    active_bsp: u16,
    scratch: &mut [u8],
    rotate_backup: bool,
) -> bool {
    if rotate_backup {
        if let Some(old_n) = read_checkpoint_path(CHK_CUR_PATH, scratch) {
            if let Some(meta) = halo_sim::checkpoint::checkpoint_meta(&scratch[..old_n]) {
                if meta.map_id == map_id {
                    let _ = write_raw_bin(CHK_PREV_PATH, &scratch[..old_n]);
                }
            }
        }
    }
    let Some(n) = save_checkpoint(world, map_id, active_bsp, scratch) else {
        return false;
    };
    write_raw_bin(CHK_CUR_PATH, &scratch[..n])
}

fn write_checkpoint_bin(world: &World, map_id: u8, active_bsp: u16, scratch: &mut [u8]) -> bool {
    write_checkpoint_bin_with_backup(world, map_id, active_bsp, scratch, true)
}

fn checkpoint_target(buf: &mut [u8]) -> Option<(u8, u16, bool)> {
    let n = read_checkpoint_path(CHK_CUR_PATH, buf)?;
    let meta = halo_sim::checkpoint::checkpoint_meta(&buf[..n])?;
    Some((meta.map_id, meta.active_bsp, true))
}

/// Halo CE anti-death-loop fallback: promote `checkpoint-prev.bin` to current slot if valid for `want_mid`.
fn rollback_prev_checkpoint(buf: &mut [u8], want_mid: u8) -> Option<(u8, u16, bool)> {
    let n = read_checkpoint_path(CHK_PREV_PATH, buf)?;
    let meta = halo_sim::checkpoint::checkpoint_meta(&buf[..n])?;
    if meta.map_id != want_mid {
        return None;
    }
    let _ = write_raw_bin(CHK_CUR_PATH, &buf[..n]);
    Some((meta.map_id, meta.active_bsp, true))
}

unsafe fn mp_match_entropy(extra: u32) -> u32 {
    let mut rtc: u64 = 0;
    let _ = sys::sceRtcGetCurrentTick(&mut rtc);
    let unix = sys::sceKernelLibcTime(core::ptr::null_mut()) as u32;
    let up = sys::sceKernelGetSystemTimeLow();
    (rtc as u32)
        ^ ((rtc >> 32) as u32).wrapping_mul(0x9E37_79B9)
        ^ unix.wrapping_mul(0x85EB_CA6B)
        ^ up.wrapping_mul(0xC2B2_AE35)
        ^ extra.wrapping_mul(0x27D4_EB2D)
}

fn spawn_mission_entities(world: &mut World, mission_id: u8, sh_bytes: &[u8], ai_stress_mode: bool) -> usize {
    if mission_id == pack_format::campaign::BLOOD_GULCH_MISSION_ID {
        return world.spawn_bloodgulch_bots();
    }
    if mission_id == pack_format::campaign::BATTLE_CREEK_MISSION_ID {
        return world.spawn_battlecreek_bots();
    }
    if mission_id == pack_format::campaign::HANG_EM_HIGH_MISSION_ID {
        return world.spawn_hangemhigh_bots();
    }
    if mission_id == pack_format::campaign::CHILL_OUT_MISSION_ID {
        return world.spawn_chillout_bots();
    }
    if mission_id == pack_format::campaign::WIZARD_MISSION_ID {
        return world.spawn_wizard_bots();
    }
    if mission_id == pack_format::campaign::DAMNATION_MISSION_ID {
        return world.spawn_damnation_bots();
    }
    if mission_id == pack_format::campaign::SIDEWINDER_MISSION_ID {
        return world.spawn_sidewinder_bots();
    }
    let mut loaded_encounters = 0usize;
    let _m = mission_by_id(mission_id);
    if let Some(sh_hdr) = parse_shared_header(sh_bytes) {
        if let Some((encs, squads, spawns, fps)) = shared_encounters(sh_bytes, sh_hdr) {
            loaded_encounters = encs.len();
            if ai_stress_mode {
                let _ = world.spawn_a10_large_fight();
            } else if !world.hs_vm.loaded {
                for enc in encs {
                    if enc.bsp_index == 0 && enc.total_actors > 0 && enc.total_actors <= 12 {
                        let _ = world.spawn_encounter(enc, squads, spawns, fps);
                        if world.bipeds.iter().filter(|b| b.active).count() >= 10 {
                            break;
                        }
                    }
                }
            }
        }
    }
    // Never inject legacy test combat into a10 Cryo Bay; retail HaloScript `(ai_place ...)` controls all encounters!
    loaded_encounters
}

fn psp_main() {
    unsafe { psp_main_inner() }
}

unsafe fn psp_main_inner() {
    clear_fpu_traps();
    psp::enable_home_button();
    unsafe { let _ = sys::scePowerSetClockFrequency(333, 333, 166); }
    let _ = paths::mkdir_app("perf", 0o777);
    TRACE_ENABLED = paths::app_file_exists("launch_trace.flag");
    trace_step("LAUNCH-1212-2 BOOT_START");
    font::init_font();

    let mut boot_mem = match BootMemory::reserve() {
        Some(m) => m,
        None => {
            psp::dprintln!("FATAL: failed to reserve boot memory");
            sys::sceKernelSleepThreadCB();
            return;
        }
    };

    let vfpu_ok = {
        let a = Mat4::from_translation(Vec3::new(1.5, -2.25, 3.75));
        let b = Mat4::from_scale(Vec3::new(2.0, 0.5, 4.0));
        let ms = a.mul_scalar(&b);
        let mv = a.mul_vfpu(&b);
        let vs = ms.transform_vec4_scalar(Vec4::new(3.0, -4.0, 5.0, 1.0));
        let vv = mv.transform_vec4_vfpu(Vec4::new(3.0, -4.0, 5.0, 1.0));
        let (s1, c1) = psp_math::sin_cos_approx(1.0);
        let rsq4 = psp_math::rsqrtf_approx(4.0);
        (vs.x - vv.x).abs() < 1e-5
            && (vs.y - vv.y).abs() < 1e-5
            && (vs.z - vv.z).abs() < 1e-5
            && (s1 - 0.841471).abs() < 1e-3
            && (c1 - 0.540302).abs() < 1e-3
            && (rsq4 - 0.5).abs() < 1e-3
    };

    // Step 5.10: Verify mission arena reload produces 0-byte high-water drift
    let reload_drift_bytes: i32 = {
        let _ = boot_mem.mission_arena.alloc(4096);
        let hw1 = boot_mem.mission_arena.high_water_bytes() as i32;
        boot_mem.mission_arena.reset_mission();
        let _ = boot_mem.mission_arena.alloc(4096);
        let hw2 = boot_mem.mission_arena.high_water_bytes() as i32;
        boot_mem.mission_arena.reset_mission();
        hw2 - hw1
    };

    // Allocate halo-sim World inside the 19 MB mission arena (Step 2.2: zero heap alloc, < 4 MB pool budget!)
    let world_size_bytes = core::mem::size_of::<World>();
    let world_ptr = boot_mem
        .mission_arena
        .alloc(world_size_bytes)
        .expect("mission arena fits World") as *mut World;

    #[cfg(feature = "profiler")]
    let mut profiler = {
        let bytes = overlay::MAX_CAPTURE_FRAMES * core::mem::size_of::<FrameSample>();
        let ptr = boot_mem
            .mission_arena
            .alloc(bytes)
            .map(|p| p as *mut FrameSample)
            .unwrap_or(ptr::null_mut());
        overlay::Profiler::new(ptr)
    };

    // Boot map selection flags: `map_sidewinder.flag`, `map_damnation.flag`, `map_wizard.flag`, `map_chillout.flag`, `map_hangemhigh.flag`, `map_bloodgulch.flag`, `map_a30.flag`, else `a10`.
    let prefer_sw = file_exists_z(b"map_sidewinder.flag\0");
    let prefer_dm = !prefer_sw && file_exists_z(b"map_damnation.flag\0");
    let prefer_wz = !prefer_sw && !prefer_dm && file_exists_z(b"map_wizard.flag\0");
    let prefer_co = !prefer_sw && !prefer_dm && !prefer_wz && file_exists_z(b"map_chillout.flag\0");
    let prefer_hh = !prefer_sw && !prefer_dm && !prefer_wz && !prefer_co && file_exists_z(b"map_hangemhigh.flag\0");
    let prefer_bc = !prefer_sw && !prefer_dm && !prefer_wz && !prefer_co && !prefer_hh && file_exists_z(b"map_beavercreek.flag\0");
    let prefer_bg = !prefer_sw && !prefer_dm && !prefer_wz && !prefer_co && !prefer_hh && !prefer_bc && file_exists_z(b"map_bloodgulch.flag\0");
    let prefer_b30 = !prefer_sw && !prefer_dm && !prefer_wz && !prefer_co && !prefer_hh && !prefer_bc && !prefer_bg && file_exists_z(b"map_b30.flag\0");
    let test_firefight_spark_flag = file_exists_z(b"test_firefight_spark.flag\0");
    let test_firefight_flag = file_exists_z(b"test_firefight.flag\0");
    let prefer_ff_spark = !prefer_sw && !prefer_dm && !prefer_wz && !prefer_co && !prefer_hh && !prefer_bc && !prefer_bg && !prefer_b30 && test_firefight_spark_flag;
    let prefer_ff = !prefer_sw && !prefer_dm && !prefer_wz && !prefer_co && !prefer_hh && !prefer_bc && !prefer_bg && !prefer_b30 && !prefer_ff_spark && test_firefight_flag;
    let prefer_a30 = !prefer_sw && !prefer_dm && !prefer_wz && !prefer_co && !prefer_hh && !prefer_bc && !prefer_bg && !prefer_b30 && !prefer_ff_spark && !prefer_ff && file_exists_z(b"map_a30.flag\0");
    let pack_loaded = if prefer_sw {
        try_load_file(
            &[
                b"packs/sidewinder/bsp0.hpak\0",
                b"packs/a10/bsp0.hpak\0",
            ],
            boot_mem.section_slot_a.as_mut_slice(),
        )
        .filter(|&(n, _)| pack_format::validate_bsp(&boot_mem.section_slot_a.as_slice()[..n]).is_ok())
        .map(|(n, idx)| (n, if idx == 0 { 16 } else { 0 }))
    } else if prefer_dm {
        try_load_file(
            &[
                b"packs/damnation/bsp0.hpak\0",
                b"packs/a10/bsp0.hpak\0",
            ],
            boot_mem.section_slot_a.as_mut_slice(),
        )
        .filter(|&(n, _)| pack_format::validate_bsp(&boot_mem.section_slot_a.as_slice()[..n]).is_ok())
        .map(|(n, idx)| (n, if idx == 0 { 15 } else { 0 }))
    } else if prefer_wz {
        try_load_file(
            &[
                b"packs/wizard/bsp0.hpak\0",
                b"packs/a10/bsp0.hpak\0",
            ],
            boot_mem.section_slot_a.as_mut_slice(),
        )
        .filter(|&(n, _)| pack_format::validate_bsp(&boot_mem.section_slot_a.as_slice()[..n]).is_ok())
        .map(|(n, idx)| (n, if idx == 0 { 14 } else { 0 }))
    } else if prefer_co {
        try_load_file(
            &[
                b"packs/chillout/bsp0.hpak\0",
                b"packs/a10/bsp0.hpak\0",
            ],
            boot_mem.section_slot_a.as_mut_slice(),
        )
        .filter(|&(n, _)| pack_format::validate_bsp(&boot_mem.section_slot_a.as_slice()[..n]).is_ok())
        .map(|(n, idx)| (n, if idx == 0 { 13 } else { 0 }))
    } else if prefer_hh {
        try_load_file(
            &[
                b"packs/hangemhigh/bsp0.hpak\0",
                b"packs/a10/bsp0.hpak\0",
            ],
            boot_mem.section_slot_a.as_mut_slice(),
        )
        .filter(|&(n, _)| pack_format::validate_bsp(&boot_mem.section_slot_a.as_slice()[..n]).is_ok())
        .map(|(n, idx)| (n, if idx == 0 { 12 } else { 0 }))
    } else if prefer_bc {
        try_load_file(
            &[
                b"packs/beavercreek/bsp0.hpak\0",
                b"packs/a10/bsp0.hpak\0",
            ],
            boot_mem.section_slot_a.as_mut_slice(),
        )
        .filter(|&(n, _)| pack_format::validate_bsp(&boot_mem.section_slot_a.as_slice()[..n]).is_ok())
        .map(|(n, ci)| (n, if ci == 0 { 11 } else { 0 }))
    } else if prefer_bg {
        try_load_file(
            &[
                b"packs/bloodgulch/bsp0.hpak\0",
                b"packs/a10/bsp0.hpak\0",
            ],
            boot_mem.section_slot_a.as_mut_slice(),
        )
        .filter(|&(n, _)| pack_format::validate_bsp(&boot_mem.section_slot_a.as_slice()[..n]).is_ok())
        .map(|(n, ci)| (n, if ci == 0 { 10 } else { 0 }))
    } else if prefer_b30 {
        try_load_file(
            &[
                b"packs/b30/bsp0.hpak\0",
                b"packs/a10/bsp0.hpak\0",
            ],
            boot_mem.section_slot_a.as_mut_slice(),
        )
        .filter(|&(n, _)| pack_format::validate_bsp(&boot_mem.section_slot_a.as_slice()[..n]).is_ok())
        .map(|(n, ci)| (n, if ci == 0 { 3 } else { 0 }))
    } else if prefer_ff_spark {
        try_load_file(
            &[
                b"packs/ff_spark/bsp0.hpak\0",
                b"packs/a10/bsp0.hpak\0",
            ],
            boot_mem.section_slot_a.as_mut_slice(),
        )
        .filter(|&(n, _)| pack_format::validate_bsp(&boot_mem.section_slot_a.as_slice()[..n]).is_ok())
        .map(|(n, ci)| (n, if ci == 0 { pack_format::campaign::FIREFIGHT_SPARK_MISSION_ID as usize } else { 0 }))
    } else if prefer_ff {
        try_load_file(
            &[
                b"packs/ff_halo/bsp0.hpak\0",
                b"packs/a10/bsp0.hpak\0",
            ],
            boot_mem.section_slot_a.as_mut_slice(),
        )
        .filter(|&(n, _)| pack_format::validate_bsp(&boot_mem.section_slot_a.as_slice()[..n]).is_ok())
        .map(|(n, ci)| (n, if ci == 0 { pack_format::campaign::FIREFIGHT_HALO_MISSION_ID as usize } else { 0 }))
    } else if prefer_a30 {
        try_load_file(
            &[
                b"packs/a30/bsp0.hpak\0",
                b"packs/a10/bsp0.hpak\0",
            ],
            boot_mem.section_slot_a.as_mut_slice(),
        )
        .filter(|&(n, _)| pack_format::validate_bsp(&boot_mem.section_slot_a.as_slice()[..n]).is_ok())
        .map(|(n, ci)| (n, if ci == 0 { 1 } else { 0 }))
    } else {
        try_load_file(
            &[
                b"packs/a10/bsp0.hpak\0",
                b"packs/a30/bsp0.hpak\0",
                b"packs/b30/bsp0.hpak\0",
                b"bsp0.hpak\0",
            ],
            boot_mem.section_slot_a.as_mut_slice(),
        )
        .filter(|&(n, _)| pack_format::validate_bsp(&boot_mem.section_slot_a.as_slice()[..n]).is_ok())
    };

    let (pack_len, mut map_tag) = match pack_loaded {
        Some((n, 0)) => (Some(n), "A10"),
        Some((n, 1)) => (Some(n), "A30"),
        Some((n, 10)) => (Some(n), "BG"),
        Some((n, 11)) => (Some(n), "BC"),
        Some((n, 12)) => (Some(n), "HH"),
        Some((n, 13)) => (Some(n), "CO"),
        Some((n, 14)) => (Some(n), "WZ"),
        Some((n, 15)) => (Some(n), "DM"),
        Some((n, 16)) => (Some(n), "SW"),
        Some((n, 17)) => (Some(n), "FF"),
        Some((n, 18)) => (Some(n), "FFS"),
        Some((n, _)) => (Some(n), "B30"),
        None => (None, "NONE"),
    };

    // Extract spawn point & ViewConfig directly from the loaded pack's collision header
    let mut spawn_pos = [0.0f32, 0.0f32, 1.0f32];
    let mut spawn_facing = 0.0f32;
    let mut base_view_cfg = ViewConfig::PILLAR_OF_AUTUMN;
    let mut col_tri_count = 0usize;
    if let Some(plen) = pack_len {
        let bytes = &boot_mem.section_slot_a.as_slice()[..plen];
        if let Some(hdr) = parse_header(bytes) {
            if let Some((chdr, _cells, ctris)) = pack_collision(bytes, hdr) {
                spawn_pos = chdr.spawn_pos;
                spawn_facing = chdr.spawn_facing;
                base_view_cfg = chdr.view_config;
                col_tri_count = ctris.len();
            }
        }
    }

    // Initialize World in mission arena (no stack blowup!)
    World::init_in_place(world_ptr, spawn_pos, spawn_facing);
    let world: &mut World = &mut *world_ptr;

    // Step 3.1 & 4.1: Load mission shared.hpak (models + cooked encounters/squads/firing positions)
    let mut shared_buf_ptr: *mut u8 = ptr::null_mut();
    let mut shared_ptr: *const u8 = ptr::null();
    let mut shared_len: usize = 0;
    let shared_pack_cap: usize = if boot_mem.full_40mb { 4608 * 1024 } else { 4096 * 1024 };
    if let Ok(buf_ptr) = boot_mem.mission_arena.alloc(shared_pack_cap) {
        shared_buf_ptr = buf_ptr;
        let slice = core::slice::from_raw_parts_mut(buf_ptr, shared_pack_cap);
        let sh_paths: &[&[u8]] = if map_tag == "FFS" {
            &[b"packs/ff_spark/shared.hpak\0"]
        } else if map_tag == "FF" {
            &[b"packs/ff_halo/shared.hpak\0"]
        } else if map_tag == "SW" {
            &[b"packs/sidewinder/shared.hpak\0", b"packs/a10/shared.hpak\0"]
        } else if map_tag == "DM" {
            &[b"packs/damnation/shared.hpak\0", b"packs/a10/shared.hpak\0"]
        } else if map_tag == "WZ" {
            &[b"packs/wizard/shared.hpak\0", b"packs/a10/shared.hpak\0"]
        } else if map_tag == "CO" {
            &[b"packs/chillout/shared.hpak\0", b"packs/a10/shared.hpak\0"]
        } else if map_tag == "HH" {
            &[b"packs/hangemhigh/shared.hpak\0", b"packs/a10/shared.hpak\0"]
        } else if map_tag == "BC" {
            &[b"packs/beavercreek/shared.hpak\0", b"packs/a10/shared.hpak\0"]
        } else if map_tag == "BG" {
            &[b"packs/bloodgulch/shared.hpak\0", b"packs/a10/shared.hpak\0"]
        } else if map_tag == "B30" {
            &[b"packs/b30/shared.hpak\0", b"packs/a10/shared.hpak\0"]
        } else if map_tag == "A30" {
            &[b"packs/a30/shared.hpak\0", b"packs/a10/shared.hpak\0"]
        } else {
            &[b"packs/a10/shared.hpak\0", b"packs/a30/shared.hpak\0", b"shared.hpak\0"]
        };
        if let Some((n, _)) = try_load_file(sh_paths, slice) {
            shared_ptr = buf_ptr as *const u8;
            shared_len = n;
        }
    }

    // Optional deterministic input files:
    // - `ai_stress.inp`: triggers Step 4.9 Large-Fight Scene (20 combat AI, >=17 within 15 m)
    // - `a10_route.inp` / `fight.inp`: triggers real cooked encounter fight in `a10a`
    let mut input_file_ptr: *const InputTick = ptr::null();
    let mut input_file_len: usize = 0;
    let mut ai_stress_mode = false;
    let mut harness_mode = false;
    if let Ok(buf_ptr) = boot_mem.mission_arena.alloc(7200 * core::mem::size_of::<InputTick>()) {
        let slice = core::slice::from_raw_parts_mut(buf_ptr, 7200 * core::mem::size_of::<InputTick>());
        if let Some((n, idx)) = try_load_file(
            &[
                b"harness.inp\0",
                b"ai_stress.inp\0",
                b"a10_route.inp\0",
            ],
            slice,
        ) {
            input_file_len = n / core::mem::size_of::<InputTick>();
            input_file_ptr = buf_ptr as *const InputTick;
            harness_mode = idx == 0;
            ai_stress_mode = idx == 1;
        }
    }
    let debug_log_flag = file_exists_z(b"debug_log.flag\0");
    let record_input_flag = file_exists_z(b"record_input.flag\0");

    // Step 4.1 & 4.9: Spawn cooked encounters (or large-fight stress scene)
    let mut loaded_encounters = 0usize;
    let mut loaded_nav_nodes = 0usize;
    if let Some(plen) = pack_len {
        let bytes = &boot_mem.section_slot_a.as_slice()[..plen];
        if let Some(hdr) = parse_header(bytes) {
            if let Some((ph, _nodes, _raw)) = pack_pathfinding(bytes, hdr) {
                loaded_nav_nodes = ph.node_count as usize;
            }
        }
    }
    if !shared_ptr.is_null() {
        let sh_bytes = core::slice::from_raw_parts(shared_ptr, shared_len);
        if let Some(sh_hdr) = parse_shared_header(sh_bytes) {
            if let Some((encs, squads, spawns, fps)) = shared_encounters(sh_bytes, sh_hdr) {
                loaded_encounters = encs.len();
                if ai_stress_mode {
                    let _ = world.spawn_a10_large_fight();
                } else if map_tag == "A10" {
                    let bench_combat = !harness_mode && !file_exists_z(b"test_cutscene.flag\0") && input_file_len > 0;
                    if bench_combat || !world.hs_vm.loaded {
                        for e in encs {
                            let nm = e.name_str();
                            if nm == "cryo_tech"
                                || (bench_combat
                                    && (nm == "containment_1"
                                        || nm == "containment_1_anti"
                                        || nm == "first_contact"
                                        || nm == "first_contact_anti"))
                            {
                                let _ = world.spawn_encounter(e, squads, spawns, fps);
                            }
                        }
                    }
                    if bench_combat {
                        let _ = world.spawn_ai_actor(0, 0, 0, [-53.0, 1.6, 0.05], 0.0, 0, 0);
                        let _ = world.spawn_ai_actor(2, 1, 2, [-48.8, -0.9, 0.05], core::f32::consts::PI, 0, 0);
                        let _ = world.spawn_ai_actor(3, 1, 3, [-48.6, 1.1, 0.05], core::f32::consts::PI, 0, 0);
                    }
                } else if map_tag == "A30" && !world.hs_vm.loaded {
                    for e in encs {
                        let nm = e.name_str();
                        if nm == "the_last_stand" || nm == "first_marine" {
                            let _ = world.spawn_encounter(e, squads, spawns, fps);
                        }
                    }
                }
            }
        }
    }
    if map_tag == "A10" && !world.hs_vm.loaded && world.bipeds.iter().filter(|b| b.active).count() <= 1 {
        let _ = world.spawn_a10_large_fight();
    }

    sys::sceCtrlSetSamplingCycle(0);
    sys::sceCtrlSetSamplingMode(CtrlMode::Analog);

    // VRAM allocation (2,048 KB eDRAM total):
    //   816 KB frame/depth (fbp0 + fbp1 + zbp)
    //    28 KB permanent FX (shields, glow, soft contact shadow, blast/blood decals, sun corona)
    //   224 KB active FP weapon staging (100% of active 256x256 hands + gun + AR digits + muzzle flash via GE DMA!)
    //   976 KB dynamic mission slab (prioritized live SharedAssets + BSP textures; 0 leak across reloads!)
    let Ok(vram) = get_vram_allocator() else {
        trace_step("VRAM_ALLOC_IN_USE");
        sys::sceKernelExitGame();
        return;
    };
    let fbp0 = vram.alloc_texture_pixels(BUF_WIDTH, SCREEN_HEIGHT, TexturePixelFormat::Psm5650);
    let fbp1 = vram.alloc_texture_pixels(BUF_WIDTH, SCREEN_HEIGHT, TexturePixelFormat::Psm5650);
    let zbp = vram.alloc_texture_pixels(BUF_WIDTH, SCREEN_HEIGHT, TexturePixelFormat::Psm4444);
    let fx_vram = vram.alloc_texture_pixels(512, 56, TexturePixelFormat::PsmT8); // 28 KB
    let fp_vram = vram.alloc_texture_pixels(512, 448, TexturePixelFormat::PsmT8); // 224 KB
    let mission_vram = vram.alloc_texture_pixels(512, 1952, TexturePixelFormat::PsmT8); // 976 KB
    let fx_vram_ptr = fx_vram.as_mut_ptr_direct_to_vram() as *mut u8;
    let fx_vram_cap = fx_vram.len() as usize;
    let fp_vram_ptr = fp_vram.as_mut_ptr_direct_to_vram() as *mut u8;
    let fp_vram_cap = fp_vram.len() as usize;
    let mission_vram_ptr = mission_vram.as_mut_ptr_direct_to_vram() as *mut u8;
    let mission_vram_cap = mission_vram.len() as usize;
    let vram_kb = (fbp0.len() + fbp1.len() + zbp.len()) / 1024;

    // Step 5.7 & 5.8: Initialize dual-slot high-priority background BSP streamer
    let mut streamer = stream::BspStreamer::init(
        map_tag,
        boot_mem.section_slot_a.ptr,
        boot_mem.section_slot_a.len,
        boot_mem.section_slot_b.ptr,
        boot_mem.section_slot_b.len,
        pack_len.unwrap_or(0),
    );
    // Optional video burst flag (`record_video.flag` triggers 36-frame 15 fps capture to perf/vid_NNN.ppm)
    let record_video = paths::app_file_exists("record_video.flag");
    let voice_stress = paths::app_file_exists("voice_stress.flag");
    let mut active_mission_id: u8 = if map_tag == "FFS" {
        pack_format::campaign::FIREFIGHT_SPARK_MISSION_ID
    } else if map_tag == "FF" {
        pack_format::campaign::FIREFIGHT_HALO_MISSION_ID
    } else if map_tag == "SW" {
        pack_format::campaign::SIDEWINDER_MISSION_ID
    } else if map_tag == "DM" {
        pack_format::campaign::DAMNATION_MISSION_ID
    } else if map_tag == "WZ" {
        pack_format::campaign::WIZARD_MISSION_ID
    } else if map_tag == "CO" {
        pack_format::campaign::CHILL_OUT_MISSION_ID
    } else if map_tag == "HH" {
        pack_format::campaign::HANG_EM_HIGH_MISSION_ID
    } else if map_tag == "BC" {
        pack_format::campaign::BATTLE_CREEK_MISSION_ID
    } else if map_tag == "BG" {
        pack_format::campaign::BLOOD_GULCH_MISSION_ID
    } else if map_tag == "B30" {
        3
    } else if map_tag == "A30" {
        1
    } else {
        0
    };
    world.script_vm.mission_id = active_mission_id;
    let mut controls_cfg = load_controls_bin();
    apply_controls_to_world(world, &controls_cfg);

    let audio_bank_cap = if boot_mem.full_40mb {
        pack_format::SOUND_BANK_MAX_BYTES
    } else {
        1408 * 1024
    };
    let audio_bank_ptr = boot_mem
        .mission_arena
        .alloc_aligned(audio_bank_cap, 16)
        .unwrap_or(ptr::null_mut());
    let chk_buf_ptr = boot_mem
        .mission_arena
        .alloc_aligned(CHECKPOINT_MAX_BYTES, 16)
        .unwrap_or(ptr::null_mut());

    let mut audio_dir_buf = [0u8; paths::PATH_BUF_LEN];
    let audio_map_dir = {
        let m = mission_by_id(active_mission_id);
        paths::app_dir_str(&["packs/", m.code], &mut audio_dir_buf)
    };
    let _ui_pack_ok = ui_assets::init_ui_assets(&mut boot_mem.mission_arena);
    let _hud_pack_ok = hud_assets::init_hud_assets(&mut boot_mem.mission_arena);
    let fp_pack_ok = fp_renderer::init_fp_weapons(&mut boot_mem.mission_arena);
    fp_renderer::set_fp_vram_slab(fp_vram_ptr, fp_vram_cap);
    models::init_procedural_textures(fx_vram_ptr, fx_vram_cap);
    let _prop_slab_ok = prop_renderer::alloc_prop_slab(&mut boot_mem.mission_arena);
    let _script_slab_ok = script_loader::alloc_script_slab(&mut boot_mem.mission_arena);
    let _bench_combat = !harness_mode && map_tag == "A10" && !file_exists_z(b"test_cutscene.flag\0") && input_file_len > 0;
    let _apply_unarmed = !ai_stress_mode && !_bench_combat;
    let (_loaded_mach, _loaded_pickups) = prop_renderer::load_map_props(world, audio_map_dir, _apply_unarmed);
    let _scripts_loaded = script_loader::load_map_scripts(world, audio_map_dir);
    if _scripts_loaded && !ai_stress_mode && !_bench_combat {
        for bi in 0..halo_sim::MAX_BIPEDS {
            if bi != world.player_index {
                world.bipeds[bi].active = false;
                world.ai[bi].enabled = false;
            }
        }
        for v in &mut world.vehicles {
            v.active = false;
        }
    }
    let _ui_audio_ok = audio::init_ui_audio();
    let mut audio_info = if !audio_bank_ptr.is_null() {
        let abuf = core::slice::from_raw_parts_mut(audio_bank_ptr, audio_bank_cap);
        audio::init_mission_audio(abuf, audio_map_dir)
    } else {
        audio::AudioInitInfo { bank_kb: 0, stream_buf_kb: 0, loaded_entries: 0, thread_ok: false }
    };
    let _ = (audio_info.loaded_entries, audio_info.thread_ok, audio::PLATFORM_PATH_TABLE[0].budget_ms);

    let test_menu_flag = file_exists_z(b"test_menu.flag\0");
    let show_debug_overlay = file_exists_z(b"debug_overlay.flag\0");
    let test_bsp_flag = file_exists_z(b"test_bsp_switch.flag\0");
    let test_cutscene_flag = file_exists_z(b"test_cutscene.flag\0");
    let test_a30_lz_flag = file_exists_z(b"test_a30_lz.flag\0");
    let mut a30_lz_walked = false;
    let installed_mask = discover_installed_missions();
    let has_chk = file_exists_z(b"checkpoint-v2.bin\0");
    let automated_run = input_file_len > 0 || voice_stress || record_video || test_bsp_flag || test_cutscene_flag || test_firefight_flag || test_firefight_spark_flag || prefer_a30 || prefer_bg || prefer_bc || prefer_hh || prefer_co || prefer_wz || prefer_dm || prefer_sw;
    if pack_format::campaign::MpMatchConfig::is_mp_mission(active_mission_id) && input_file_len == 0 {
        world.seed_mp_rng(mp_match_entropy(active_mission_id as u32));
    }
    if active_mission_id == pack_format::campaign::BLOOD_GULCH_MISSION_ID {
        world.script_vm.mission_id = pack_format::campaign::BLOOD_GULCH_MISSION_ID;
        let _ = world.spawn_bloodgulch_bots();
    } else if active_mission_id == pack_format::campaign::BATTLE_CREEK_MISSION_ID {
        world.script_vm.mission_id = pack_format::campaign::BATTLE_CREEK_MISSION_ID;
        let _ = world.spawn_battlecreek_bots();
    } else if active_mission_id == pack_format::campaign::HANG_EM_HIGH_MISSION_ID {
        world.script_vm.mission_id = pack_format::campaign::HANG_EM_HIGH_MISSION_ID;
        let _ = world.spawn_hangemhigh_bots();
    } else if active_mission_id == pack_format::campaign::CHILL_OUT_MISSION_ID {
        world.script_vm.mission_id = pack_format::campaign::CHILL_OUT_MISSION_ID;
        let _ = world.spawn_chillout_bots();
    } else if active_mission_id == pack_format::campaign::WIZARD_MISSION_ID {
        world.script_vm.mission_id = pack_format::campaign::WIZARD_MISSION_ID;
        let _ = world.spawn_wizard_bots();
    } else if active_mission_id == pack_format::campaign::DAMNATION_MISSION_ID {
        world.script_vm.mission_id = pack_format::campaign::DAMNATION_MISSION_ID;
        let _ = world.spawn_damnation_bots();
    } else if active_mission_id == pack_format::campaign::SIDEWINDER_MISSION_ID {
        world.script_vm.mission_id = pack_format::campaign::SIDEWINDER_MISSION_ID;
        let _ = world.spawn_sidewinder_bots();
    }
    if file_exists_z(b"test_ctf_flag.flag\0") {
        world.mp_config.mode = pack_format::campaign::MpMode::CaptureTheFlag;
        world.init_mp_objective();
        world.mp_objective.flags[1].state = halo_net::play::objective::FLAG_CARRIED;
        world.mp_objective.flags[1].carrier = world.player_index as u8;
        world.fp_weapon.on_flag_pickup();
    } else if file_exists_z(b"test_oddball_hold.flag\0") {
        world.mp_config.mode = pack_format::campaign::MpMode::Oddball;
        world.init_mp_objective();
        world.mp_objective.ball.state = halo_net::play::objective::FLAG_CARRIED;
        world.mp_objective.ball.carrier = world.player_index as u8;
        world.fp_weapon.on_ball_pickup();
    } else if file_exists_z(b"test_oddball.flag\0") {
        world.mp_config.mode = pack_format::campaign::MpMode::Oddball;
        world.init_mp_objective();
        // Place the loose skull 3.5 wu directly in front of the player for clear capture verification!
        let p0 = world.player().pos;
        let (sy, cy) = sim_sin_cos(world.player().yaw);
        world.mp_objective.ball.pos = [p0[0] + cy * 3.5, p0[1] + sy * 3.5, p0[2]];
        world.mp_objective.ball.base_pos = world.mp_objective.ball.pos;
    } else if test_firefight_spark_flag && active_mission_id == pack_format::campaign::FIREFIGHT_SPARK_MISSION_ID {
        let init_col = pack_len.and_then(|plen| {
            let bytes = &boot_mem.section_slot_a.as_slice()[..plen];
            let hdr = parse_header(bytes)?;
            let (ch, cells, tris) = pack_collision(bytes, hdr)?;
            Some(CollisionWorld::from_pack(ch, cells, tris))
        });
        script_loader::clear_scripts();
        world.hs_vm.loaded = false;
        world.init_c10_firefight(pack_format::campaign::Difficulty::Normal, init_col);
    } else if test_firefight_flag && active_mission_id == pack_format::campaign::FIREFIGHT_HALO_MISSION_ID {
        let init_col = pack_len.and_then(|plen| {
            let bytes = &boot_mem.section_slot_a.as_slice()[..plen];
            let hdr = parse_header(bytes)?;
            let (ch, cells, tris) = pack_collision(bytes, hdr)?;
            Some(CollisionWorld::from_pack(ch, cells, tris))
        });
        script_loader::clear_scripts();
        world.hs_vm.loaded = false;
        world.init_a30_firefight(pack_format::campaign::Difficulty::Normal, init_col);
    }
    #[cfg(feature = "trailer-cam")]
    let trailer_hero = file_exists_z(b"trailer_hero.flag\0");
    #[cfg(not(feature = "trailer-cam"))]
    let trailer_hero = false;
    #[cfg(feature = "trailer-cam")]
    let trailer_sky = !trailer_hero && file_exists_z(b"trailer_sky.flag\0");
    #[cfg(not(feature = "trailer-cam"))]
    let trailer_sky = false;
    let trailer_hide_hud = trailer_hero || trailer_sky;
    #[cfg(feature = "trailer-cam")]
    let trailer_sky_cfg: Option<([f32; 3], [f32; 3], [f32; 3])> = if trailer_sky {
        let mut buf = [0u8; 256];
        let mut pbuf = [0u8; paths::PATH_BUF_LEN];
        let resolved = paths::resolve_z(b"trailer_sky.cfg\0", &mut pbuf);
        let n = unsafe {
            let fd = sys::sceIoOpen(resolved.as_ptr(), IoOpenFlags::RD_ONLY, 0);
            if fd.0 >= 0 {
                let r = sys::sceIoRead(fd, buf.as_mut_ptr() as *mut core::ffi::c_void, buf.len() as u32);
                sys::sceIoClose(fd);
                if r > 0 { r as usize } else { 0 }
            } else {
                0
            }
        };
        if n > 0 {
            let s = core::str::from_utf8(&buf[..n]).unwrap_or("");
            let mut vals = [0.0f32; 9];
            let mut cnt = 0usize;
            for tok in s.split_whitespace() {
                if cnt < 9 {
                    if let Ok(v) = tok.parse::<f32>() {
                        vals[cnt] = v;
                        cnt += 1;
                    }
                }
            }
            if cnt == 9 {
                Some(([vals[0], vals[1], vals[2]], [vals[3], vals[4], vals[5]], [vals[6], vals[7], vals[8]]))
            } else {
                None
            }
        } else {
            None
        }
    } else {
        None
    };
    #[cfg(feature = "trailer-cam")]
    if trailer_sky && pack_format::campaign::MpMatchConfig::is_mp_mission(active_mission_id) {
        // Lively 4v4 / 5v5 Team Slayer bot battle right across center arena with zero countdown!
        world.mp_config.mode = pack_format::campaign::MpMode::TeamSlayer;
        world.mp_config.score_limit = 999;
        world.mp_config.team1_bots = 5;
        world.mp_config.team2_bots = 5;
        world.mp_config.team1_color = 0; // Red
        world.mp_config.team2_color = 1; // Blue
        let _ = match active_mission_id {
            10 => world.spawn_bloodgulch_bots(),
            11 => world.spawn_battlecreek_bots(),
            12 => world.spawn_hangemhigh_bots(),
            13 => world.spawn_chillout_bots(),
            14 => world.spawn_wizard_bots(),
            15 => world.spawn_damnation_bots(),
            _ => world.spawn_sidewinder_bots(),
        };
        // Pull bots gently closer to mid-field on huge outdoor Blood Gulch so clashes erupt immediately!
        if active_mission_id == pack_format::campaign::BLOOD_GULCH_MISSION_ID {
            let mut ri = 0usize;
            let mut bi_c = 0usize;
            let red_mid: [[f32; 3]; 5] = [
                [77.0, -126.0, 1.5], [72.0, -129.0, 1.5], [81.0, -123.0, 1.5],
                [75.0, -133.0, 1.5], [84.0, -128.0, 1.5],
            ];
            let blue_mid: [[f32; 3]; 5] = [
                [61.0, -112.0, 1.5], [66.0, -109.0, 1.5], [57.0, -115.0, 1.5],
                [63.0, -105.0, 1.5], [54.0, -110.0, 1.5],
            ];
            for idx in 0..halo_sim::MAX_BIPEDS {
                if idx == world.player_index || !world.bipeds[idx].active {
                    continue;
                }
                if world.bipeds[idx].team == 0 && ri < 5 {
                    world.bipeds[idx].pos = red_mid[ri];
                    world.bipeds[idx].yaw = 2.35;
                    ri += 1;
                } else if world.bipeds[idx].team == 1 && bi_c < 5 {
                    world.bipeds[idx].pos = blue_mid[bi_c];
                    world.bipeds[idx].yaw = -0.80;
                    bi_c += 1;
                }
            }
        }
        // Keep camera player biped completely invisible & non-blocking so bots only fight each other
        let pi = world.player_index;
        world.bipeds[pi].active = false;
        world.bipeds[pi].health = 9999.0;
        world.bipeds[pi].shield = 9999.0;
    }
    #[cfg(feature = "trailer-cam")]
    if trailer_hero {
        for bi in 0..halo_sim::MAX_BIPEDS {
            world.ai[bi].enabled = false;
            if bi != world.player_index && bi != 1 {
                world.bipeds[bi].active = false;
            }
        }
        for v in &mut world.vehicles {
            v.active = false;
        }
        let hero = &mut world.bipeds[1];
        *hero = halo_sim::Biped::EMPTY;
        hero.active = true;
        hero.model_id = 14; // Master Chief / Cyborg Spartan
        hero.team = halo_sim::ai::TEAM_HUMAN;
        hero.armor_color = 255; // Authentic retail Halo CE olive-green Master Chief armor!
        hero.helmet = 0; // Classic Mark V
        hero.visor_color = 0; // Gold visor
        hero.armor_parts = pack_format::campaign::Armor { left: 0, right: 0, chest: 0, secondary: 0, detail: 0 };
        hero.health = 75.0;
        hero.max_health = 75.0;
        hero.shield = 75.0;
        hero.max_shield = 75.0;
        hero.pos = [73.0, -132.0, 2.0];
        hero.yaw = 2.05; // Facing canyon & curving Halo ring sky!
        hero.pitch = 0.0;
        hero.active_weapon = 0;
        hero.weapons[0] = halo_sim::WeaponSlot {
            kind: halo_sim::WeaponKind::AssaultRifle,
            mag_ammo: 60,
            reserve_ammo: 540,
        };
        world.bipeds[world.player_index].pos = [73.0, -132.0, 2.0];
    }
    let start_screen = if !trailer_hide_hud && (test_menu_flag || !automated_run) {
        MenuScreen::MainMenu
    } else {
        MenuScreen::None
    };
    let mut keyboard = osk::Keyboard::Idle;
    let mut wait_for_release = false;
    let mut menu = MenuState::new(start_screen, installed_mask, has_chk);
    if let Some(endpoint) = inet::saved_server() {
        menu.server.endpoint = endpoint;
    }
    menu.server.legacy_relay = inet::load_relay_config().is_some();
    inet::browser::configure(&mut menu.server.browser);
    let mut browser = inet::browser::Driver::default();
    let (loaded_profile, loaded_emblem) = load_profile_bin();
    menu.set_profile(loaded_profile);
    menu.emblem = loaded_emblem;
    menu.career = load_stats_bin();
    hud::set_mp_profiles(loaded_profile, None);
    hud::set_mp_local_emblem(loaded_emblem);
    // Exclusive to the main thread for this game lifetime. Keep card scratch
    // out of the PSP stack and separate from live mission and rendering data.
    static mut MP_SCRATCH: mp_backend::Scratch = mp_backend::Scratch::new();
    let platform = mp_backend::Platform::new(&mut *core::ptr::addr_of_mut!(MP_SCRATCH));
    let mut multiplayer = halo_menu::lobby::network::Network::attach(&mut menu, platform).with_play(&mut menu);
    let mut duel_session = mp_session::DuelSession::Idle;
    let mut last_duel_phase: Option<halo_sim::multiplayer::PlayPhase> = None;
    let mut last_duel_cd_sec: u32 = 0;
    let mut prev_spectate_btn: u32 = 0;
    let mut local_mp_countdown_ticks: u16 = 0;
    let mut last_local_cd_sec: u16 = 0;
    let mut last_arena_roster: Option<halo_net::lobby::ArenaRoster> = None;
    menu.active_mission_id = active_mission_id;
    // QA streaming hook: `test_bsp_switch.flag` starts player near `bsp0,1` doorway so live a10a->a10b streaming can be verified!
    {
        if paths::app_file_exists("test_bsp_switch.flag") {
            world.bipeds[0].pos = [-37.0, -16.2, 0.05];
            world.bipeds[0].yaw = core::f32::consts::FRAC_PI_2;
        }
    }
    let vid_readback_ptr: *mut u16 = if record_video {
        boot_mem
            .mission_arena
            .alloc(480 * 272 * 2)
            .map(|p| p as *mut u16)
            .unwrap_or_else(|_| {
                let uid = sys::sceKernelAllocPartitionMemory(
                    sys::SceSysMemPartitionId::SceKernelPrimaryUserPartition,
                    b"vid_rb\0".as_ptr(),
                    sys::SceSysMemBlockTypes::Low,
                    (480 * 272 * 2) as u32,
                    ptr::null_mut(),
                );
                if uid.0 >= 0 {
                    sys::sceKernelGetBlockHeadAddr(uid) as *mut u16
                } else {
                    ptr::null_mut()
                }
            })
    } else {
        ptr::null_mut()
    };

    // Dynamic mission VRAM partitioning inside `mission_vram` (1,016 KB):
    // Upload prioritized live `SharedAssets` textures FIRST, then hand the entire remaining tail to `BSP`!
    let boot_shared_cap = shared_vram_cap_for_mission(active_mission_id).min(mission_vram_cap);
    let mut shared_assets = models::SharedAssets::init_with_slab(
        if shared_len > 0 { shared_buf_ptr } else { ptr::null_mut() },
        shared_len,
        mission_vram_ptr,
        boot_shared_cap,
        fp_pack_ok,
    );
    let mut shared_vram_tail = (shared_assets.vram_used_bytes + 15) & !15;
    let mut bsp_vram_ptr = mission_vram_ptr.add(shared_vram_tail);
    let mut bsp_vram_cap = mission_vram_cap.saturating_sub(shared_vram_tail);
    let mut tex_pixel_ptrs: [*const c_void; MAX_CACHED_TEXTURES] = [ptr::null(); MAX_CACHED_TEXTURES];
    let mut bsp_vram_used_bytes = upload_bsp_textures(
        streamer.active_bytes(),
        bsp_vram_ptr,
        bsp_vram_cap,
        &mut tex_pixel_ptrs,
    );
    // Tier 3: Statically pin hottest CLUT8 prop textures into spare `mission_vram` tail!
    persist::reset();
    let prop_vram_used = prop_renderer::set_vram_cache_region(
        bsp_vram_ptr.add(bsp_vram_used_bytes),
        bsp_vram_cap.saturating_sub(bsp_vram_used_bytes),
        1u16 << (streamer.active_bsp & 15),
    );
    let mut tex_vram_used_bytes: usize = shared_assets.vram_used_bytes + bsp_vram_used_bytes + prop_vram_used;
    sys::sceKernelDcacheWritebackAll();

    let mut last_sky_dome_abgr: u32 = 0xFFDC_B686;
    init_sky_dome(last_sky_dome_abgr, 0xFFD4_A46C, 0xFFC4_8648);

    let dl_ptr0 = boot_mem.display_block.ptr as *mut c_void;
    let dl_ptr1 = boot_mem.display_block.ptr.add(boot_mem.display_block.len / 2) as *mut c_void;
    let dlists = [dl_ptr0, dl_ptr1];

    sys::sceGuInit();
    sys::sceGuStart(GuContextType::Direct, dlists[0]);
    sys::sceGuDrawBuffer(DisplayPixelFormat::Psm5650, fbp0.as_mut_ptr_from_zero() as *mut c_void, BUF_WIDTH as i32);
    sys::sceGuDispBuffer(SCREEN_WIDTH as i32, SCREEN_HEIGHT as i32, fbp1.as_mut_ptr_from_zero() as *mut c_void, BUF_WIDTH as i32);
    sys::sceGuDepthBuffer(zbp.as_mut_ptr_from_zero() as *mut c_void, BUF_WIDTH as i32);
    sys::sceGuOffset(2048 - (SCREEN_WIDTH / 2), 2048 - (SCREEN_HEIGHT / 2));
    sys::sceGuViewport(2048, 2048, SCREEN_WIDTH as i32, SCREEN_HEIGHT as i32);
    sys::sceGuEnable(GuState::ClipPlanes);
    sys::sceGuDepthRange(65535, 0);
    sys::sceGuScissor(0, 0, SCREEN_WIDTH as i32, SCREEN_HEIGHT as i32);
    sys::sceGuEnable(GuState::ScissorTest);
    sys::sceGuDepthFunc(DepthFunc::GreaterOrEqual);
    sys::sceGuEnable(GuState::DepthTest);
    sys::sceGuFrontFace(FrontFaceDirection::Clockwise);
    sys::sceGuShadeModel(ShadingModel::Smooth);
    sys::sceGuEnable(GuState::CullFace);
    sys::sceGuEnable(GuState::ClipPlanes);
    sys::sceGuEnable(GuState::Dither);
    sys::sceGuTexWrap(GuTexWrapMode::Repeat, GuTexWrapMode::Repeat);
    sys::sceGuTexFilter(TextureFilter::Linear, TextureFilter::Linear);
    sys::sceGuSetCallback(GuCallbackId::Finish, Some(ge_finish_callback));
    sys::sceGuFinish();
    sys::sceGuSync(GuSyncMode::Finish, GuSyncBehavior::Wait);
    sys::sceDisplayWaitVblankStart();
    sys::sceGuDisplay(true);

    let mut tile_is_far = [false; 256];
    let mut frame_idx: u32 = 0;
    let mut _missed_frames: u32 = 0;
    let mut hud_mismatches: u32 = 0;
    let mut last_vcount = sys::sceDisplayGetVcount();
    let mut next_vblank = last_vcount.wrapping_add(VBLANKS_PER_FRAME);
    let mut last_vblanks: u32 = VBLANKS_PER_FRAME;
    let mut last_ge_ms: f32 = 0.0;
    let mut ge_in_flight: bool = false;
    let mut draw_fb_parity: bool = false;
    let mut ge_kick_us: u32 = 0;
    let mut mission_trace_frames: u8 = 0;
    let mut select_hold_ticks: u16 = 0;
    let mut ticks_since_chk_save: u32 = 9999;
    let mut ticks_since_revert: u32 = 9999;
    let mut rapid_death_streak: u8 = 0;
    let mut select_wait_release: bool = false;
    let mut tracked: Option<u32> = None;
    let (free, largest) = BootMemory::kernel_free_kb();
    mark!("READY free_kib={} largest_kib={} list_cap={} slot_a={} slot_b={} arena={} mask={}", free, largest, boot_mem.display_block.len/2, boot_mem.section_slot_a.len, boot_mem.section_slot_b.len, boot_mem.mission_arena.capacity(), installed_mask);

    // Show confirmation for one complete display frame before blocking on Memory Stick I/O.
    let mut last_lobby = "OFF";
    let mut queued_launch: Option<u8> = None;
    let mut queued_firefight: bool = false;
    let mut profile_preview_ticks: u32 = 0;
    let mut profile_spartan_tried: bool = false;
    loop {
        // --- 1. 30 Hz Simulation Tick (Steps 2.1 - 2.9), timed by cpu_sim_ms ---
        let _ = sys::scePowerTick(sys::PowerTick::All);
        let t_sim_start = sys::sceKernelGetSystemTimeLow();

        let pad_tick = if !input_file_ptr.is_null() && (frame_idx as usize) < input_file_len {
            *input_file_ptr.add(frame_idx as usize)
        } else if test_cutscene_flag && record_video {
            InputTick { buttons: 0, lx: 128, ly: 128, _pad: [0, 0] }
        } else {
            let mut pad = SceCtrlData::default();
            sys::sceCtrlReadBufferPositive(&mut pad, 1);
            InputTick {
                buttons: pad.buttons.bits(),
                lx: pad.lx,
                ly: pad.ly,
                _pad: [0, 0],
            }
        };
        // The utility samples the physical pad itself. Swallow the dismissal
        // press until release so it cannot reopen a field or join a server.
        // Only the low 16 bits are game controls. The WLAN switch can stay on.
        let released = pad_tick.buttons & 0xffff == 0;
        let pad_tick = if menu.text_request().is_some() || wait_for_release {
            wait_for_release = !released;
            InputTick { buttons: 0, lx: 128, ly: 128, _pad: [0, 0] }
        } else {
            pad_tick
        };

        let now_ms = (sys::sceKernelGetSystemTimeWide() as u64 / 1000) as u32;
        let spec_mask = halo_sim::controls::btn::L | halo_sim::controls::btn::R;
        let cur_spec_btn = if menu.is_open() { 0 } else { pad_tick.buttons & spec_mask };
        let spec_edges = cur_spec_btn & !prev_spectate_btn;
        prev_spectate_btn = cur_spec_btn;
        let spec_prev = (spec_edges & halo_sim::controls::btn::L) != 0;
        let spec_next = (spec_edges & halo_sim::controls::btn::R) != 0;
        let select_down = (pad_tick.buttons & halo_sim::controls::btn::SELECT) != 0;
        let use_is_select = controls_cfg.table.bindings[halo_sim::controls::Action::Use as usize].primary
            == halo_sim::controls::btn::SELECT;
        let (near_veh_now, in_veh_now, pickup_prompt_active, in_any_cutscene, online_ff) = {
            let w_ro: &World = duel_session.playing_world().unwrap_or(&*world_ptr);
            let pi_sel = w_ro.player_index;
            (
                w_ro.near_enterable_vehicle(pi_sel),
                w_ro.biped_vehicle(pi_sel).is_some(),
                w_ro.pickup_hud.prompt_active,
                !duel_session.is_playing()
                    && (w_ro.hs_vm.cinematic_active
                        || w_ro.hs_vm.camera_control
                        || w_ro.hs_vm.letterbox
                        || w_ro.script_vm.cutscene.active),
                w_ro.firefight.coop_online && w_ro.firefight.active,
            )
        };
        if !select_down {
            select_wait_release = false;
            select_hold_ticks = 0;
        } else if !online_ff && (near_veh_now || (use_is_select && (pickup_prompt_active || in_veh_now))) {
            // Holding Select next to a Warthog/Ghost (or pickup / exiting vehicle) must NEVER pop up the leaderboard!
            select_wait_release = true;
            select_hold_ticks = 0;
        } else if !menu.is_open()
            && (pack_format::campaign::MpMatchConfig::is_mp_mission(active_mission_id)
                || online_ff)
            && !select_wait_release
        {
            select_hold_ticks = select_hold_ticks.saturating_add(1);
            if online_ff
                && active_mission_id == pack_format::campaign::FIREFIGHT_SPARK_MISSION_ID
                && select_hold_ticks == 18
            {
                // Holding SELECT long enough to view the Co-op Leaderboard undoes the tick-9 flashlight toggle
                // so checking scores never leaves you in the dark!
                if let mp_session::DuelSession::Playing { duel, .. } = &mut duel_session {
                    duel.toggle_local_flashlight(false);
                }
            }
        } else {
            select_hold_ticks = 0;
        }
        // Phase 9: Update halo-menu (Main Menu, Mission Select, Pause, Controls & Settings)
        let previous_screen = menu.screen;
        let launch_firefight_now = queued_launch.is_some() && queued_firefight;
        if queued_launch.is_some() {
            queued_firefight = false;
        }
        let mut pending_mission_load = queued_launch.take().map(|mid| (mid, 0u16, false, launch_firefight_now));
        let menu_act = if pending_mission_load.is_some() {
            menu.screen = MenuScreen::None;
            menu.last_sfx = MenuSfx::None;
            MenuAction::Stay
        } else {
            menu.update_with_stick(pad_tick.buttons, pad_tick.lx, pad_tick.ly, &mut controls_cfg, in_any_cutscene)
        };
        if menu.profile_dirty {
            menu.profile_dirty = false;
            save_profile_bin(menu.profile, menu.emblem);
            hud::set_mp_profiles(menu.profile, menu.lobby().map(|r| r.profiles()));
            hud::set_mp_local_emblem(menu.emblem);
        }
        if menu.career_dirty {
            menu.career_dirty = false;
            save_stats_bin(menu.career);
        }
        // CP-6: Lazy-load MP Spartan shared.hpak cleanly between frames when opening PlayerProfile.
        if menu.screen == MenuScreen::PlayerProfile
            && !shared_assets.has_spartan()
            && !profile_spartan_tried
            && !shared_buf_ptr.is_null()
        {
            profile_spartan_tried = true;
            if ge_in_flight {
                sys::sceGuSync(GuSyncMode::Finish, GuSyncBehavior::Wait);
                ge_in_flight = false;
            }
            let slice = core::slice::from_raw_parts_mut(shared_buf_ptr, shared_pack_cap);
            let preview_paths: &[&[u8]] = &[
                b"packs/beavercreek/shared.hpak\0",
                b"packs/bloodgulch/shared.hpak\0",
                b"packs/hangemhigh/shared.hpak\0",
                b"packs/chillout/shared.hpak\0",
                b"packs/wizard/shared.hpak\0",
                b"packs/damnation/shared.hpak\0",
                b"packs/sidewinder/shared.hpak\0",
            ];
            if let Some((n, _)) = try_load_file(preview_paths, slice) {
                shared_ptr = shared_buf_ptr as *const u8;
                shared_len = n;
                shared_assets = models::SharedAssets::init_with_slab(
                    shared_buf_ptr,
                    n,
                    mission_vram_ptr,
                    boot_shared_cap,
                    fp_pack_ok,
                );
                sys::sceKernelDcacheWritebackAll();
            }
        }
        if menu.screen == MenuScreen::MainMenu || !duel_session.is_idle() {
            local_mp_countdown_ticks = 0;
            last_local_cd_sec = 0;
        }
        let entered_diff = previous_screen != MenuScreen::DifficultySelect && menu.screen == MenuScreen::DifficultySelect;
        if entered_diff { mark!("DIFFICULTY mid={}", menu.pending_mission_id); }
        if let MenuAction::StartMission(id, diff) = menu_act {
            mark!("CONFIRM mid={} difficulty={} frame={}", id, diff as u8, frame_idx);
        }
        match menu_act {
            MenuAction::ExitGame => {
                if !duel_session.is_idle() {
                    drop(duel_session);
                    multiplayer.leave_game(&mut menu, now_ms);
                }
                debug_log_flush();
                rec_inp_flush();
                sys::sceKernelExitGame();
                break;
            }
            MenuAction::SaveControls => {
                save_controls_bin(&controls_cfg);
                let _ = inet::save_server(menu.server.endpoint);
                if duel_session.is_playing() {
                    duel_session.sync_controls(&controls_cfg);
                } else if duel_session.is_idle() {
                    apply_controls_to_world(&mut *world_ptr, &controls_cfg);
                }
            }
            MenuAction::QuickChat(idx) => {
                warmup_send_quick_chat(&mut duel_session, idx);
                let w_mut = &mut *world_ptr;
                w_mut.mp_notice_kind = 10 + (idx.min(5));
                w_mut.mp_notice_seat = w_mut.player_index as u8;
                w_mut.mp_notice_ticks = 120;
            }
            MenuAction::SaveCheckpoint => {
                let is_campaign_active = pack_format::campaign::MpMatchConfig::is_campaign_mission(active_mission_id)
                    && !(*world_ptr).firefight.active;
                if is_campaign_active && duel_session.is_idle() && !chk_buf_ptr.is_null() {
                    let w_mut = &mut *world_ptr;
                    let cbuf = core::slice::from_raw_parts_mut(chk_buf_ptr, CHECKPOINT_MAX_BYTES);
                    if write_checkpoint_bin(w_mut, active_mission_id, streamer.active_bsp, cbuf) {
                        menu.has_checkpoint = true;
                        w_mut.script_vm.trigger_game_save();
                        w_mut.script_vm.pending_checkpoint = false;
                    }
                }
            }
            MenuAction::LoadCheckpoint => {
                if duel_session.is_idle() && !chk_buf_ptr.is_null() {
                    let cbuf = core::slice::from_raw_parts_mut(chk_buf_ptr, CHECKPOINT_MAX_BYTES);
                    pending_mission_load = checkpoint_target(cbuf).map(|(m, b, r)| (m, b, r, false));
                    if pending_mission_load.is_none() {
                        menu.launch_error("INVALID CHECKPOINT");
                    }
                }
            }
            MenuAction::StartMission(mid, _) => {
                if !duel_session.is_idle() {
                    duel_session = mp_session::DuelSession::Idle;
                    multiplayer.leave_game(&mut menu, now_ms);
                }
                queued_firefight = false;
                queued_launch = Some(mid);
                // Keep the frontend active until draw_loading has been presented.
                menu.screen = MenuScreen::MainMenu;
            }
            MenuAction::StartFirefight(mid, _) => {
                if !duel_session.is_idle() {
                    duel_session = mp_session::DuelSession::Idle;
                    multiplayer.leave_game(&mut menu, now_ms);
                }
                queued_firefight = true;
                queued_launch = Some(mid);
                menu.screen = MenuScreen::MainMenu;
            }
            _ => {}
        }

        // MP-08e: Service live Ad Hoc lobby, cancellable map loading, and 1v1 gameplay.
        let mut duel_sim_ms = 0.0f32;
        if duel_session.is_playing() {
            if menu.is_frontend() {
                if ge_in_flight {
                    let _ = sys::sceGuSync(GuSyncMode::Finish, GuSyncBehavior::Wait);
                    sys::sceGuSwapBuffers();
                    draw_fb_parity = !draw_fb_parity;
                    ge_in_flight = false;
                }
                if let mp_session::DuelSession::Playing { duel, .. } = &duel_session {
                    inet::trace_mp_net(duel.net_stats(), "leave");
                }
                duel_session = mp_session::DuelSession::Idle;
                last_duel_phase = None;
                prop_renderer::release_owned_prop_slab();
                multiplayer.leave_game(&mut menu, now_ms);
                audio::silence_vehicle_engine();
                mark!("MP PLAY_LEAVE");
            } else {
                let t_duel_start = sys::sceKernelGetSystemTimeLow();
                let mut end_reason: Option<Option<&'static str>> = None;
                let mut link_alive = true;
                if let mp_session::DuelSession::Playing { duel, ticket, controls } = &mut duel_session {
                    let mv = if menu.is_open() || duel.phase() != halo_sim::multiplayer::PlayPhase::Playing {
                        duel.update_local_zoom(false, false, false, false);
                        halo_sim::multiplayer::Movement::default()
                    } else {
                        mp_session::DuelSession::sample_movement(controls, &controls_cfg, pad_tick, duel)
                    };
                    link_alive = multiplayer.tick_game(&mut menu, now_ms, duel, mv);
                    if link_alive && duel.phase() == halo_sim::multiplayer::PlayPhase::Playing {
                        duel.update_death_spectate(spec_prev, spec_next);
                    }
                    if link_alive {
                        let ph = duel.phase();
                        match ph {
                            halo_sim::multiplayer::PlayPhase::Countdown { remaining } => {
                                let sec = (remaining + 29) / 30;
                                if sec > 0 && sec != last_duel_cd_sec {
                                    last_duel_cd_sec = sec;
                                    audio::play_ui_sfx(4, frame_idx);
                                }
                            }
                            halo_sim::multiplayer::PlayPhase::Playing => {
                                if last_duel_cd_sec > 0 {
                                    last_duel_cd_sec = 0;
                                    audio::play_ui_sfx(5, frame_idx);
                                }
                            }
                            _ => {
                                last_duel_cd_sec = 0;
                            }
                        }
                        if TRACE_ENABLED && last_duel_phase != Some(ph) {
                            last_duel_phase = Some(ph);
                            match ph {
                                halo_sim::multiplayer::PlayPhase::Waiting => mark!("MP DUEL_WAIT"),
                                halo_sim::multiplayer::PlayPhase::Countdown { .. } => mark!("MP DUEL_COUNTDOWN"),
                                halo_sim::multiplayer::PlayPhase::Playing => mark!("MP DUEL_PLAYING"),
                                halo_sim::multiplayer::PlayPhase::Results => mark!("MP DUEL_RESULTS"),
                                halo_sim::multiplayer::PlayPhase::Aborted => mark!("MP DUEL_ABORTED"),
                            }
                        }
                        let still_valid = menu.lobby().is_some_and(|r| {
                            r.load_failure().is_none()
                                && r.load_status().is_some_and(|s| s.ticket == *ticket && s.confirmed)
                        });
                        if !still_valid {
                            let msg = menu.lobby().and_then(|r| {
                                if r.last_result().is_some()
                                    || r.arena_roster().is_some_and(|a| a.last_winner != u8::MAX)
                                {
                                    Some("ROUND COMPLETE")
                                } else {
                                    r.load_failure().map(halo_menu::lobby::network::load_failure_message)
                                }
                            });
                            end_reason = Some(msg);
                        } else {
                            if let Some(ar) = menu.lobby().and_then(|r| r.arena_roster()) {
                                if last_arena_roster != Some(ar) {
                                    last_arena_roster = Some(ar);
                                    // Late roster flag (never after the Warmup -> Live reset: epoch > 0).
                                    if ar.warmup && duel.warmup_epoch() == 0 && !duel.is_warmup() {
                                        duel.set_warmup(true);
                                    }
                                    duel.set_arena_armor_colors(core::array::from_fn(|i| ar.slots[i].ffa_color));
                                    duel.set_arena_helmets(core::array::from_fn(|i| ar.slots[i].helmet));
                                    duel.set_armor_parts(core::array::from_fn(|i| ar.slots[i].armor));
                                    duel.set_arena_visors(core::array::from_fn(|i| ar.slots[i].visor_color));
                                    hud::set_mp_arena_profiles(menu.profile, ar.count as usize, ar.slots);
                                }
                            }
                            let hm_sfx = duel.take_hitmarker_audio();
                            if hm_sfx != halo_sim::HITMARKER_NONE {
                                audio::play_hitmarker_sfx(hm_sfx, frame_idx);
                            }
                            let dw = duel.world();
                            let pl = dw.player();
                            let (sy, cy) = halo_sim::sim_sin_cos(pl.yaw);
                            let listener_right = [sy, -cy, 0.0];
                            audio::submit_tick_events(
                                dw.audio_queue.slice(),
                                pl.eye_pos(),
                                listener_right,
                                dw.tick_count,
                                voice_stress,
                            );
                            if duel.phase() == halo_sim::multiplayer::PlayPhase::Playing {
                                audio::update_vehicle_engine(dw, pl.eye_pos(), listener_right);
                            } else {
                                audio::silence_vehicle_engine();
                            }
                        }
                    }
                }
                duel_sim_ms = us_to_ms(elapsed_us(t_duel_start, sys::sceKernelGetSystemTimeLow()));
                if !link_alive {
                    if ge_in_flight {
                        let _ = sys::sceGuSync(GuSyncMode::Finish, GuSyncBehavior::Wait);
                        sys::sceGuSwapBuffers();
                        draw_fb_parity = !draw_fb_parity;
                        ge_in_flight = false;
                    }
                    if let mp_session::DuelSession::Playing { duel, .. } = &duel_session {
                        inet::trace_mp_net(duel.net_stats(), "disconnect");
                    }
                    duel_session = mp_session::DuelSession::Idle;
                    last_duel_phase = None;
                    prop_renderer::release_owned_prop_slab();
                    audio::silence_vehicle_engine();
                    mark!("MP PLAY_DISCONNECT");
                } else if let Some(msg) = end_reason {
                    if ge_in_flight {
                        let _ = sys::sceGuSync(GuSyncMode::Finish, GuSyncBehavior::Wait);
                        sys::sceGuSwapBuffers();
                        draw_fb_parity = !draw_fb_parity;
                        ge_in_flight = false;
                    }
                    if let mp_session::DuelSession::Playing { duel, ticket, .. } = &duel_session {
                        inet::trace_mp_net(duel.net_stats(), "complete");
                        if msg == Some("ROUND COMPLETE") {
                            let dw = duel.world();
                            let local_seat = duel.local_seat();
                            let pb = &dw.bipeds[local_seat.min(halo_sim::MAX_BIPEDS - 1)];
                            let won = menu.lobby().is_some_and(|r| {
                                if let Some(cs) = r.carnage() {
                                    if r.rules().mode.is_team() {
                                        cs.winner == cs.team(local_seat)
                                    } else {
                                        cs.winner as usize == local_seat
                                    }
                                } else if let Some(ar) = r.arena_roster() {
                                    if r.rules().mode.is_team() {
                                        ar.last_winner == ar.team(local_seat)
                                    } else {
                                        ar.last_winner as usize == local_seat
                                    }
                                } else {
                                    r.last_result().is_some_and(|res| res.winner == ticket.seat)
                                }
                            });
                            menu.career.record_match(pb.kills, pb.deaths, won, pb.best_spree, &pb.weapon_kills);
                            menu.career_dirty = true;
                        }
                    }
                    duel_session = mp_session::DuelSession::Idle;
                    last_duel_phase = None;
                    prop_renderer::release_owned_prop_slab();
                    multiplayer.return_to_lobby(&mut menu, pad_tick, msg);
                    if menu.server.active {
                        browser.trigger_version_check(&mut menu, now_ms);
                    }
                    audio::silence_vehicle_engine();
                    mark!("MP LOBBY_RETURN");
                }
            }
        } else {
            // On 32 MB systems the OSK and network stack need reserved utility space.
            // Drain the GE once right before compacting the section slots (never every frame
            // in AdHocLobby, which would bypass VBlank pacing, GE timing, and audio signaling!).
            if (menu.screen == MenuScreen::AdHocLobby
                || menu.server.browser.open
                || menu.text_request().is_some())
                && !boot_mem.full_40mb
                && !boot_mem.is_net_compact()
            {
                if ge_in_flight {
                    let _ = sys::sceGuSync(GuSyncMode::Finish, GuSyncBehavior::Wait);
                    last_ge_ms = us_to_ms(elapsed_us(ge_kick_us, GE_FINISH_US.load(Ordering::Relaxed)));
                    audio::signal_vblank_window();
                    let now_vcount = sys::sceDisplayGetVcount();
                    last_vcount = now_vcount;
                    next_vblank = now_vcount.wrapping_add(VBLANKS_PER_FRAME);
                    sys::sceGuSwapBuffers();
                    draw_fb_parity = !draw_fb_parity;
                    ge_in_flight = false;
                }
                if streamer.drain_for_reload() {
                    tex_pixel_ptrs.fill(ptr::null());
                    loaded_nav_nodes = 0;
                    let ((a_ptr, a_len), (b_ptr, b_len)) = boot_mem.enter_net_mode();
                    streamer.set_slots(a_ptr, a_len, b_ptr, b_len);
                }
            }
            if !menu.server.browser.open || boot_mem.full_40mb || boot_mem.is_net_compact() {
                browser.frame(&mut menu, now_ms);
                menu.poll_quick_join();
            }
            if previous_screen != MenuScreen::AdHocLobby
                && menu.screen == MenuScreen::AdHocLobby
                && menu.server.active
            {
                browser.trigger_version_check(&mut menu, now_ms);
            }
            if duel_session.is_idle() && menu.screen == MenuScreen::AdHocLobby && menu.server.active {
                browser.poll_version_check(&mut menu, now_ms);
            }
            if previous_screen == MenuScreen::AdHocLobby
                || menu.screen == MenuScreen::AdHocLobby
                || !duel_session.is_idle()
            {
                let was_lobby = menu.screen == MenuScreen::AdHocLobby;
                multiplayer.frame(&mut menu, pad_tick, now_ms);
                if was_lobby && menu.screen != MenuScreen::AdHocLobby {
                    let st = menu.status_str();
                    if !st.is_empty() {
                        inet::trace_lobby_event(st);
                    }
                }
                if TRACE_ENABLED && menu.network_progress() != last_lobby {
                    last_lobby = menu.network_progress();
                    mark!("MP {}", last_lobby);
                }
            }
            if menu.screen != MenuScreen::AdHocLobby
                && !menu.server.browser.open
                && menu.text_request().is_none()
                && duel_session.is_idle()
                && !multiplayer.has_live_link()
                && !adhoc::is_open_in_flight()
                && boot_mem.is_net_compact()
            {
                prop_renderer::release_owned_prop_slab();
                let ((a_ptr, a_len), (b_ptr, b_len)) = boot_mem.leave_net_mode();
                streamer.set_slots(a_ptr, a_len, b_ptr, b_len);
            }
            // Start incremental cancellable device load when the lobby emits a ticket.
            if duel_session.is_idle() && menu.screen == MenuScreen::AdHocLobby {
                if let Some(ticket) = menu.lobby_mut().and_then(|r| r.take_load()) {
                    if ge_in_flight {
                        let _ = sys::sceGuSync(GuSyncMode::Finish, GuSyncBehavior::Wait);
                        sys::sceGuSwapBuffers();
                        draw_fb_parity = !draw_fb_parity;
                        ge_in_flight = false;
                    }
                    let m = mission_by_id(ticket.rules.map as u8);
                    let drained = streamer.drain_for_reload();
                    let prop_need = match ticket.rules.map {
                        halo_net::lobby::Map::BattleCreek => 2560 * 1024,
                        halo_net::lobby::Map::BloodGulch => 4096 * 1024,
                        halo_net::lobby::Map::HangEmHigh => 3200 * 1024,
                        halo_net::lobby::Map::ChillOut => 3200 * 1024,
                        halo_net::lobby::Map::Wizard => 2560 * 1024,
                        halo_net::lobby::Map::Damnation => 3200 * 1024,
                        halo_net::lobby::Map::Sidewinder => 4096 * 1024,
                        halo_net::lobby::Map::FirefightHalo => 2560 * 1024,
                        halo_net::lobby::Map::FirefightSpark => 2560 * 1024,
                    };
                    let prop_slab_opt = prop_renderer::ensure_duel_prop_slab(prop_need);
                    if let (true, Some(prop_slab)) = (drained && !shared_buf_ptr.is_null(), prop_slab_opt) {
                        streamer.reset_for_mission(m.code, 0, 0);
                        shared_ptr = ptr::null();
                        shared_len = 0;
                        shared_assets.reload_into_slab(ptr::null_mut(), 0, mission_vram_ptr, 0, fp_pack_ok);
                        let bsp_slab = boot_mem.section_slot_a.as_mut_slice();
                        let shared_slab = core::slice::from_raw_parts_mut(shared_buf_ptr, shared_pack_cap);
                        duel_session = mp_session::DuelSession::Loading(mp_session::StagedLoader::new(
                            ticket, bsp_slab, shared_slab, prop_slab,
                        ));
                        mark!("MP LOAD_BEGIN map={} round={}", ticket.rules.map as u8, ticket.round);
                    } else if let Some(room) = menu.lobby_mut() {
                        prop_renderer::release_owned_prop_slab();
                        room.finish_load(ticket, Err(halo_net::lobby::LoadFailure::Read), now_ms);
                    }
                }
            }
            // Advance incremental I/O and verification one bounded slice per 30 Hz frame.
            if matches!(duel_session, mp_session::DuelSession::Loading(_)) {
                if menu.screen != MenuScreen::AdHocLobby || menu.lobby().is_none() {
                    duel_session = mp_session::DuelSession::Idle;
                    prop_renderer::release_owned_prop_slab();
                    mark!("MP LOAD_DROP");
                } else {
                    let step_res = match &mut duel_session {
                        mp_session::DuelSession::Loading(loader) => {
                            match menu.lobby_mut() {
                                Some(room) => loader.step(room, &mut *world_ptr, now_ms),
                                None => mp_session::LoaderStep::Aborted,
                            }
                        }
                        _ => mp_session::LoaderStep::Pending,
                    };
                    match step_res {
                        mp_session::LoaderStep::Pending => {}
                        mp_session::LoaderStep::Aborted => {
                            duel_session = mp_session::DuelSession::Idle;
                            prop_renderer::release_owned_prop_slab();
                            mark!("MP LOAD_ABORT");
                        }
                        mp_session::LoaderStep::Ready { prepared, bsp_len, shared_len: sh_n, prop_len } => 'ready: {
                            let Some(ticket) = duel_session.active_ticket() else {
                                duel_session = mp_session::DuelSession::Idle;
                                prop_renderer::release_owned_prop_slab();
                                mark!("MP LOAD_NO_TICKET");
                                break 'ready;
                            };
                            let m = mission_by_id(ticket.rules.map as u8);
                            let mut dir_buf = [0u8; paths::PATH_BUF_LEN];
                            let dir = paths::app_dir_str(&["packs/", m.code], &mut dir_buf);
                            if let Some(info) = audio::reload_mission_audio(audio_bank_ptr, audio_bank_cap, dir) {
                                audio_info = info;
                            }
                            let props_ok = prop_renderer::publish_staged_props(prop_len);
                            let bsp_base_len = bsp_len.saturating_sub(pack_format::slayer::TAIL_BYTES);
                            let bsp_bytes = &boot_mem.section_slot_a.as_slice()[..bsp_base_len];
                            if props_ok && !bsp_bytes.is_empty() {
                                if let Some(h) = parse_header(bsp_bytes) {
                                    if let Some((ch, _, tris)) = pack_collision(bsp_bytes, h) {
                                        base_view_cfg = ch.view_config;
                                        col_tri_count = tris.len();
                                    }
                                    loaded_nav_nodes = pack_pathfinding(bsp_bytes, h)
                                        .map_or(0, |(ph, _, _)| ph.node_count as usize);
                                }
                                // Real PSP-3000 §1a: drain any in-flight lobby GE list before overwriting shared/BSP VRAM!
                                if ge_in_flight {
                                    sys::sceGuSync(GuSyncMode::Finish, GuSyncBehavior::Wait);
                                    ge_in_flight = false;
                                }
                                shared_ptr = shared_buf_ptr;
                                shared_len = sh_n;
                                let sh_cap = shared_vram_cap_for_mission(m.id).min(mission_vram_cap);
                                shared_assets.reload_into_slab(shared_buf_ptr, shared_len, mission_vram_ptr, sh_cap, fp_pack_ok);
                                shared_vram_tail = (shared_assets.vram_used_bytes + 15) & !15;
                                bsp_vram_ptr = mission_vram_ptr.add(shared_vram_tail);
                                bsp_vram_cap = mission_vram_cap.saturating_sub(shared_vram_tail);
                                bsp_vram_used_bytes = upload_bsp_textures(
                                    bsp_bytes, bsp_vram_ptr, bsp_vram_cap, &mut tex_pixel_ptrs,
                                );
                                persist::reset();
                                let prop_vram_used = prop_renderer::set_vram_cache_region(
                                    bsp_vram_ptr.add(bsp_vram_used_bytes),
                                    bsp_vram_cap.saturating_sub(bsp_vram_used_bytes),
                                    1u16,
                                );
                                tex_vram_used_bytes = shared_assets.vram_used_bytes + bsp_vram_used_bytes + prop_vram_used;
                                sys::sceKernelDcacheWritebackAll();
                                streamer.reset_for_mission(m.code, bsp_base_len, 0);
                                tile_is_far = [false; 256];
                                active_mission_id = m.id;
                                menu.active_mission_id = m.id;
                                map_tag = match m.id { 10 => "BG", 11 => "BC", 12 => "HH", _ => "MP" };
                                duel_session = mp_session::DuelSession::WaitingConfirm {
                                    duel: prepared.into_network(),
                                    ticket,
                                };
                                mark!("MP LOAD_READY map={} bsp={} sh={} pr={}", m.id, bsp_len, sh_n, prop_len);
                            } else {
                                duel_session = mp_session::DuelSession::Idle;
                                prop_renderer::release_owned_prop_slab();
                                if let Some(room) = menu.lobby_mut() {
                                    room.cancel_load(ticket.revision);
                                }
                                mark!("MP LOAD_GPU_FAIL");
                            }
                        }
                    }
                }
            }
            // Transition into active 1v1 gameplay once BOTH peers confirm load completion.
            if let Some(ticket) = duel_session
                .active_ticket()
                .filter(|_| matches!(duel_session, mp_session::DuelSession::WaitingConfirm { .. }))
            {
                let confirmed = menu.screen == MenuScreen::AdHocLobby
                    && menu.lobby().is_some_and(|r| {
                        r.load_failure().is_none()
                            && r.load_status().is_some_and(|s| s.ticket == ticket && s.confirmed)
                    });
                let cancelled = menu.screen != MenuScreen::AdHocLobby
                    || menu.lobby().is_none_or(|r| {
                        r.load_failure().is_some()
                            || r.load_status().is_none_or(|s| s.ticket != ticket)
                    });
                if confirmed {
                    let old = core::mem::replace(&mut duel_session, mp_session::DuelSession::Idle);
                    if let mp_session::DuelSession::WaitingConfirm { mut duel, ticket } = old {
                        if menu.server.active { duel.enable_dedicated_starts(); }
                        if let Some(ar) = menu.lobby().and_then(|r| r.arena_roster()) {
                            last_arena_roster = Some(ar);
                            if ar.warmup { duel.set_warmup(true); }
                            duel.set_arena_armor_colors(core::array::from_fn(|i| ar.slots[i].ffa_color));
                            duel.set_arena_helmets(core::array::from_fn(|i| ar.slots[i].helmet));
                            duel.set_armor_parts(core::array::from_fn(|i| ar.slots[i].armor));
                            duel.set_arena_visors(core::array::from_fn(|i| ar.slots[i].visor_color));
                            hud::set_mp_arena_profiles(menu.profile, ar.count as usize, ar.slots);
                        } else {
                            last_arena_roster = None;
                            let duel_profiles = menu.lobby().map(|r| r.profiles());
                            if let Some(dp) = duel_profiles {
                                duel.set_armor_colors([dp[0].ffa_color, dp[1].ffa_color]);
                                duel.set_helmets([dp[0].helmet, dp[1].helmet]);
                                let mut parts = [pack_format::campaign::Armor::STOCK; halo_net::play::MAX_PLAYERS];
                                parts[0] = dp[0].armor;
                                parts[1] = dp[1].armor;
                                duel.set_armor_parts(parts);
                                duel.set_visors([dp[0].visor_color, dp[1].visor_color]);
                            }
                            hud::set_mp_profiles(menu.profile, duel_profiles);
                        }
                        if ticket.rules.map == halo_net::lobby::Map::FirefightSpark {
                            duel.set_local_flashlight(true);
                        }
                        duel_session = mp_session::DuelSession::Playing {
                            duel,
                            ticket,
                            controls: controls_cfg.table,
                        };
                        last_duel_phase = None;
                        menu.screen = MenuScreen::None;
                        menu.last_sfx = MenuSfx::Forward;
                        persist::reset();
                        tile_is_far = [false; 256];
                        last_vcount = sys::sceDisplayGetVcount();
                        next_vblank = last_vcount.wrapping_add(VBLANKS_PER_FRAME);
                        mark!("MP PLAY_START seat={}", ticket.seat as u8);
                    }
                } else if cancelled {
                    duel_session = mp_session::DuelSession::Idle;
                    mark!("MP WAIT_CANCEL");
                }
            }
        }
        match menu.last_sfx {
            MenuSfx::Cursor => audio::play_ui_sfx(0, frame_idx),
            MenuSfx::Forward => audio::play_ui_sfx(1, frame_idx),
            MenuSfx::Back => audio::play_ui_sfx(2, frame_idx),
            MenuSfx::Error => audio::play_ui_sfx(3, frame_idx),
            MenuSfx::Countdown => audio::play_ui_sfx(4, frame_idx),
            MenuSfx::CountdownGo => audio::play_ui_sfx(5, frame_idx),
            MenuSfx::None => {}
        }
        audio::set_title_music_active(menu.is_frontend() && queued_launch.is_none() && !duel_session.is_playing(), frame_idx);
        audio::set_world_paused(
            duel_session.is_idle()
                && ((menu.is_open() && !menu.is_frontend()) || pending_mission_load.is_some()),
        );

        // Phase 5 & 9: Timed HaloScript VM, trigger volumes, cutscene skip, and BSP prefetch/switch
        let t_script_start = sys::sceKernelGetSystemTimeLow();
        let start_pressed = matches!(menu_act, MenuAction::SkipCutscene);
        let mut bsp_switched_this_frame = false;
        let (cpu_script_ms, cpu_ai_ms, cpu_sim_ms, ai_stats) = if !duel_session.is_idle() {
            (0.0f32, 0.0f32, duel_sim_ms, halo_sim::ai::AiStepStats::default())
        } else if menu.is_open() || pending_mission_load.is_some() {
            audio::silence_vehicle_engine();
            (0.0f32, 0.0f32, 0.0f32, halo_sim::ai::AiStepStats::default())
        } else {
        let world: &mut World = &mut *world_ptr;
        let mut script_res = halo_sim::script::ScriptStepResult::default();
        let is_ff_active = world.firefight.active
            || pack_format::campaign::MpMatchConfig::is_firefight_mission(active_mission_id);
        let is_mp_active_script = pack_format::campaign::MpMatchConfig::is_mp_mission(active_mission_id);
        if is_ff_active {
            // Standalone Firefight loop: ZERO HaloScript VM, ZERO campaign timings, ZERO Cortana dialog!
        } else if is_mp_active_script {
            let _ = world.script_vm.step_campaign_timings(0, false, &mut world.audio_queue);
        } else if !shared_ptr.is_null() {
            let sh_bytes = core::slice::from_raw_parts(shared_ptr, shared_len);
            if let Some(sh_hdr) = parse_shared_header(sh_bytes) {
                let (encs, squads, spawns, fps) = shared_encounters(sh_bytes, sh_hdr)
                    .unwrap_or((&[], &[], &[], &[]));
                let hs_in_cutscene_pre = world.hs_vm.loaded && (world.hs_vm.cinematic_active || world.hs_vm.camera_control);
                // Only run legacy Phase 5/9 BSP-doorway script helper when NOT inside a retail HaloScript cutscene!
                if !hs_in_cutscene_pre {
                    if let Some((triggers, cameras, switches, rules)) = shared_scripts(sh_bytes, sh_hdr) {
                        // When retail HaloScript (`hs_vm`) is loaded, let `(ai_place ...)` own encounter spawning
                        // so legacy fallback rules never spawn premature Covenant inside Cryo Bay!
                        let leg_rules = if world.hs_vm.loaded { &[][..] } else { rules };
                        script_res = world.step_scripts(
                            start_pressed,
                            triggers,
                            cameras,
                            switches,
                            leg_rules,
                            encs,
                            squads,
                            spawns,
                            fps,
                        );
                    }
                }
                // Phase 10E: Step real compiled retail HaloScript bytecode VM (`scripts.hpak`)!
                let sc_bytes = script_loader::loaded_script_bytes();
                if !sc_bytes.is_empty() {
                    let max_bsps = 16u16; // Allow both gameplay BSPs and retail cutscene BSPs (e.g. a10 bsp7 a10_space & bsp8 x10hangar)
                    let auto_skip_perf = automated_run && !test_cutscene_flag;
                    let was_in_cinematic = world.hs_vm.cinematic_active || world.hs_vm.letterbox || world.hs_vm.camera_control;
                    let do_skip = (start_pressed && world.hs_vm.ticks_executed >= 6)
                        || (auto_skip_perf && world.hs_vm.ticks_executed <= 30 && (was_in_cinematic || world.hs_vm.ticks_executed <= 2));
                    if do_skip && was_in_cinematic {
                        audio::stop_script_music();
                        audio::stop_script_dialog();
                    }
                    let obj_names = prop_renderer::loaded_object_names();
                    let prop_pls = prop_renderer::loaded_prop_placements();
                    let sa_entries = audio::script_audio_entries();
                    let hs_acts = world.step_hs_vm_with_motion(
                        sc_bytes,
                        encs,
                        squads,
                        spawns,
                        fps,
                        obj_names,
                        prop_pls,
                        prop_renderer::loaded_prop_bytes(),
                        sa_entries,
                        max_bsps,
                        do_skip,
                    );
                    if auto_skip_perf {
                        world.hs_vm.fade_alpha = 0.0;
                        world.hs_vm.letterbox = false;
                        world.hs_vm.show_hud = true;
                        world.hs_vm.input_enabled = true;
                    } else {
                        // Stream real retail Xbox cutscene & tutorial dialogue + music from `script_audio.hpak`!
                        if hs_acts.music_stop {
                            if let Some(sh) = hs_acts.stop_music_hash {
                                audio::stop_script_music_if_hash(sh);
                            } else {
                                audio::stop_script_music();
                            }
                        }
                        if let Some(mh) = hs_acts.play_music_hash {
                            audio::play_script_sound(mh, true, frame_idx);
                        }
                        for di in 0..hs_acts.play_dialog_count {
                            audio::play_script_sound(hs_acts.play_dialog_hashes[di], false, frame_idx);
                        }
                    }
                    if hs_acts.trigger_revert {
                        world.pending_death_revert = true;
                    }
                    if let Some(sw_bsp) = hs_acts.switch_bsp {
                        if !auto_skip_perf && sw_bsp != streamer.active_bsp && script_res.switch_to_bsp.is_none() {
                            script_res.switch_to_bsp = Some(sw_bsp);
                        }
                    } else if (do_skip && was_in_cinematic) && streamer.active_bsp != 0 && world.hs_vm.ticks_executed < 5_000 {
                        // Skipping an opening cutscene (e.g. a10 x10 in BSP 7/8/1) immediately returns to BSP 0!
                        script_res.switch_to_bsp = Some(0);
                    }
                }
            }
        }
        // Step 5.7/5.8: Trigger background prefetch or atomic slot switch!
        if let Some(pf_bsp) = script_res.prefetch_bsp {
            streamer.request_prefetch(pf_bsp);
        }
        if let Some(target_bsp) = script_res.switch_to_bsp {
            if ge_in_flight {
                let ge_state = sys::sceGuSync(GuSyncMode::Finish, GuSyncBehavior::Wait);
                if let Some(id) = tracked { mark!("SYNC_RETURN frame={} state={}", id, ge_state as i32); }
                last_ge_ms = us_to_ms(elapsed_us(ge_kick_us, GE_FINISH_US.load(Ordering::Relaxed)));
                sys::sceGuSwapBuffers();
                if let Some(id) = tracked.take() { mark!("SWAPPED frame={}", id); }
                draw_fb_parity = !draw_fb_parity;
                ge_in_flight = false;
            }
            if target_bsp != streamer.active_bsp {
                mark!("BSP_REQUEST mid={} bsp={} frame={}", active_mission_id, target_bsp, frame_idx);
                let Some(new_len) = streamer.try_switch(target_bsp, true) else {
                    mark!("BSP_FAILED mid={} bsp={} frame={}", active_mission_id, target_bsp, frame_idx);
                    menu.launch_error("BSP LOAD FAILED");
                    continue;
                };
                mark!("BSP_READY bsp={} bytes={}", target_bsp, new_len);
                world.script_vm.complete_bsp_switch(target_bsp);
                let groups = if shared_ptr.is_null() {
                    None
                } else {
                    let sh = core::slice::from_raw_parts(shared_ptr, shared_len);
                    parse_shared_header(sh).and_then(|h| shared_encounters(sh, h))
                        .map(|(encounters, squads, _, _)| halo_sim::groups::AiGroups { encounters, squads })
                };
                world.despawn_distant_ai(12.0, groups.unwrap_or_default());
                let new_bytes = streamer.active_bytes();
                bsp_vram_used_bytes = upload_bsp_textures(new_bytes, bsp_vram_ptr, bsp_vram_cap, &mut tex_pixel_ptrs);
                persist::reset();
                let prop_vram_used = prop_renderer::set_vram_cache_region(
                    bsp_vram_ptr.add(bsp_vram_used_bytes),
                    bsp_vram_cap.saturating_sub(bsp_vram_used_bytes),
                    1u16 << (target_bsp & 15),
                );
                tex_vram_used_bytes = shared_assets.vram_used_bytes + bsp_vram_used_bytes + prop_vram_used;
                if let Some(nh) = parse_header(new_bytes) {
                    if let Some((ch, _, ctris)) = pack_collision(new_bytes, nh) {
                        base_view_cfg = ch.view_config;
                        col_tri_count = ctris.len();
                    }
                    if let Some((ph, _, _)) = pack_pathfinding(new_bytes, nh) {
                        loaded_nav_nodes = ph.node_count as usize;
                    }
                }
                sys::sceKernelDcacheWritebackAll();
                bsp_switched_this_frame = true;
            }
        }
        let t_script_end = sys::sceKernelGetSystemTimeLow();
        let cpu_script_ms = us_to_ms(elapsed_us(t_script_start, t_script_end));

        // Refresh active_pack pointer in case a BSP slot switch just happened
        let active_pack = streamer.active_bytes();
        let prop_col_bytes = prop_renderer::loaded_prop_bytes();
        let cur_bsp_mask = 1u16 << (world.script_vm.current_bsp.min(15) as u16);
        let bg_snap = world.broken_glass;
        let bg_cnt = world.broken_glass_count as usize;
        let prop_grid_ref = {
            let g = &mut *(&raw mut PROP_COL_GRID);
            if !prop_col_bytes.is_empty() && !g.matches(prop_col_bytes, cur_bsp_mask) {
                g.rebuild(prop_col_bytes, cur_bsp_mask);
            }
            &*(&raw const PROP_COL_GRID)
        };
        let base_col_world = if !active_pack.is_empty() {
            parse_header(active_pack)
                .and_then(|h| pack_collision(active_pack, h))
                .map(|(chdr, cells, tris)| CollisionWorld::from_pack(chdr, cells, tris))
                .unwrap_or(CollisionWorld::EMPTY)
        } else {
            CollisionWorld::EMPTY
        };
        let nav_nodes = if !active_pack.is_empty() {
            parse_header(active_pack)
                .and_then(|h| pack_pathfinding(active_pack, h))
                .map(|(_ph, nodes, _raw)| nodes)
                .unwrap_or(&[])
        } else {
            &[]
        };
        let nav_overlay_ref = {
            let tps = &world.teleporters[..(world.teleporter_count as usize).min(halo_sim::MAX_TELEPORTERS)];
            let ov = &mut *(&raw mut NAV_EDGE_OVERLAY);
            if !nav_nodes.is_empty()
                && nav_nodes.len() <= halo_sim::ai::MAX_NAV_OVERLAY_NODES
                && !ov.matches(nav_nodes, base_col_world, tps)
            {
                ov.rebuild(nav_nodes, base_col_world, tps);
            }
            &*(&raw const NAV_EDGE_OVERLAY)
        };
        let col_world = base_col_world
            .with_props(prop_col_bytes, cur_bsp_mask)
            .with_prop_grid(prop_grid_ref)
            .with_nav_overlay(nav_overlay_ref)
            .with_broken_glass(&bg_snap[..bg_cnt]);

        // Step 4.3-4.7: Timed AI update pass (scheduler on -> <=16 @ 30 Hz, <=40 m @ 10 Hz, rest @ 2 Hz)
        let t_ai_start = sys::sceKernelGetSystemTimeLow();
        let firing_positions = if !shared_ptr.is_null() {
            let sh_bytes = core::slice::from_raw_parts(shared_ptr, shared_len);
            parse_shared_header(sh_bytes)
                .and_then(|h| shared_encounters(sh_bytes, h))
                .map(|(_e, _s, _p, fps)| fps)
                .unwrap_or(&[])
        } else {
            &[]
        };
        let cutscene_freezes_game = world.hs_vm.loaded && (world.hs_vm.cinematic_active || world.hs_vm.camera_control);
        let mp_intermission = world.mp_winner >= 0;
        let mp_countdown = local_mp_countdown_ticks > 0;
        let ai_stats = if trailer_hero || cutscene_freezes_game || mp_intermission || mp_countdown {
            halo_sim::ai::AiStepStats::default()
        } else {
            let sc_bytes = script_loader::loaded_script_bytes();
            if !sc_bytes.is_empty() {
                world.step_command_lists(sc_bytes, nav_nodes);
            }
            let ai_view = AiViewParams::from_player(world);
            world.step_ai(col_world, nav_nodes, firing_positions, ai_view, true)
        };
        let t_ai_end = sys::sceKernelGetSystemTimeLow();
        let cpu_ai_ms = us_to_ms(elapsed_us(t_ai_start, t_ai_end));

        let t_sim_only_start = sys::sceKernelGetSystemTimeLow();
        world.snap_hs_bipeds_and_riders(
            &col_world,
            script_loader::loaded_script_bytes(),
            prop_renderer::loaded_prop_placements(),
        );
        if mp_countdown {
            let sec = (local_mp_countdown_ticks + 29) / 30;
            if sec > 0 && sec != last_local_cd_sec {
                last_local_cd_sec = sec;
                audio::play_ui_sfx(4, frame_idx);
            }
            local_mp_countdown_ticks -= 1;
            if local_mp_countdown_ticks == 0 {
                last_local_cd_sec = 0;
                audio::play_ui_sfx(5, frame_idx);
            }
        } else if trailer_hero {
            // Keep hero Spartan planted solidly on Blood Gulch terrain & motionless during dramatic cinema orbit
            let hx = 73.0f32;
            let hy = -132.0f32;
            let mut hz = world.bipeds[1].pos[2];
            if !col_world.tris.is_empty() {
                if let Some(gh) = raycast_world([hx, hy, 8.0], [0.0, 0.0, -1.0], 20.0, col_world.without_props()) {
                    hz = gh.point[2];
                }
            }
            world.bipeds[1].pos = [hx, hy, hz];
            world.bipeds[1].on_ground = true;
            world.bipeds[1].yaw = 2.05;
            world.bipeds[1].vel = [0.0; 3];
            world.bipeds[world.player_index].pos = [hx, hy, hz];
            world.tick_count = world.tick_count.wrapping_add(1);
        } else if !cutscene_freezes_game {
            if !harness_mode && !menu.is_open() && record_input_flag {
                rec_inp_push(pad_tick);
            }
            let prev_mp_winner = world.mp_winner;
            world.tick_pad(pad_tick, col_world);
            world.step_multiplayer_slayer_with_col(Some(col_world));
            world.update_death_spectate(spec_prev, spec_next);
            if prev_mp_winner < 0 && world.mp_winner >= 0
                && pack_format::campaign::MpMatchConfig::is_mp_mission(world.script_vm.mission_id)
            {
                let pb = &world.bipeds[world.player_index];
                let won = if world.mp_config.mode.is_team() {
                    world.mp_winner as u8 == pb.team
                } else {
                    world.mp_winner as usize == world.player_index
                };
                menu.career.record_match(pb.kills, pb.deaths, won, pb.best_spree, &pb.weapon_kills);
                menu.career_dirty = true;
            }
            if world.hitmarker_audio_pending != halo_sim::HITMARKER_NONE {
                let hm_sfx = world.hitmarker_audio_pending;
                world.hitmarker_audio_pending = halo_sim::HITMARKER_NONE;
                audio::play_hitmarker_sfx(hm_sfx, frame_idx);
            }
            if world.mp_round_restarted {
                prop_renderer::reload_map_pickups(world);
            }
        }
        // 1:1 Halo CE Scripted Vehicle Seat (`unit_enter_vehicle (player0) cryotube_1 ct-driver` or
        // `insertion_pelican_1 p-riderlf`): runs EVEN during cinematics so Echo 419 carries Chief across the ocean!
        // Cryo-tube exit is driven 100% by retail `a10` `tutorial_action` (`ACT_ACTION` via `[D-Right]` ->
        // `unit_exit_vehicle` + `object_teleport tutorial_exit_cryotube_flag`), NEVER by face look buttons!
        if world.hs_vm.loaded && world.hs_vm.player_in_cryotube && world.hs_vm.cryotube_name_idx >= 0 {
            if let Some((tpos, tyaw, cam_mk)) =
                prop_renderer::find_named_prop_marker_world(world, world.hs_vm.cryotube_name_idx, "camera")
            {
                let pi = world.player_index; let pl = &mut world.bipeds[pi];
                pl.pos = [cam_mk[0], cam_mk[1], (cam_mk[2] - 0.62).max(tpos[2])];
                pl.vel = [0.0; 3];
                pl.on_ground = true;
                if world.hs_vm.cinematic_active {
                    pl.yaw = tyaw;
                    pl.pitch = if active_mission_id == 3 { -0.14 } else { -0.04 };
                    if active_mission_id == 3 {
                        let cur_w = pl.weapons[pl.active_weapon as usize].kind;
                        world.fp_weapon.step(cur_w, false);
                    }
                } else {
                    let mut dy = pl.yaw - tyaw;
                    while dy > core::f32::consts::PI { dy -= 2.0 * core::f32::consts::PI; }
                    while dy < -core::f32::consts::PI { dy += 2.0 * core::f32::consts::PI; }
                    pl.yaw = tyaw + dy.clamp(-0.90, 0.90);
                    pl.pitch = pl.pitch.clamp(-0.65, 0.65);
                }
            }
        }
        // Safe ground-snap on scripted vehicle disembark (`unit_exit_vehicle (player0)` from Echo 419 onto sloped beach sand!)
        {
            static mut PREV_SCRIPTED_SEAT: bool = false;
            let cur_seat = world.hs_vm.loaded && world.hs_vm.player_in_cryotube;
            if PREV_SCRIPTED_SEAT && !cur_seat && !col_world.tris.is_empty() {
                let pi = world.player_index;
                let p = world.bipeds[pi].pos;
                if let Some(hit) = raycast_world([p[0], p[1], p[2] + 4.5], [0.0, 0.0, -1.0], 14.0, col_world) {
                    world.bipeds[pi].pos[2] = (hit.point[2] + 0.08).max(p[2]);
                    world.bipeds[pi].vel = [0.0; 3];
                    world.bipeds[pi].on_ground = true;
                }
                if active_mission_id == 3 {
                    // Face straight down the sunny Silent Cartographer beach toward the Covenant arch & Marines!
                    world.bipeds[pi].yaw = -1.75f32;
                    world.bipeds[pi].pitch = 0.0f32;
                }
            }
            PREV_SCRIPTED_SEAT = cur_seat;
        }
        let t_sim_end = sys::sceKernelGetSystemTimeLow();
        let cpu_sim_ms = us_to_ms(elapsed_us(t_sim_only_start, t_sim_end));
        {
            let (pl_yaw, pl_eye) = {
                let pl = world.player();
                (pl.yaw, pl.eye_pos())
            };
            let (sy, cy) = halo_sim::sim_sin_cos(pl_yaw);
            // Halo Z-up: forward = (cy, sy, 0), right = (sy, -cy, 0)
            let listener_right = [sy, -cy, 0.0];
            if !cutscene_freezes_game {
                if world.hs_vm.loaded && !audio::script_audio_entries().is_empty() {
                    world.audio_queue.music_playing = true;
                    world.audio_queue.dialog_intro_played = true;
                    world.audio_queue.dialog_combat_played = true;
                }
                audio::submit_tick_events(
                    world.audio_queue.slice(),
                    pl_eye,
                    listener_right,
                    world.tick_count,
                    voice_stress,
                );
                audio::update_vehicle_engine(world, pl_eye, listener_right);
            } else {
                audio::silence_vehicle_engine();
            }
        }
        ticks_since_chk_save = ticks_since_chk_save.saturating_add(1);
        ticks_since_revert = ticks_since_revert.saturating_add(1);
        let is_campaign_active = pack_format::campaign::MpMatchConfig::is_campaign_mission(active_mission_id)
            && !world.firefight.active;
        if is_campaign_active && (script_res.trigger_checkpoint || world.script_vm.pending_checkpoint) && !chk_buf_ptr.is_null() && !automated_run {
            world.script_vm.pending_checkpoint = false;
            let pl_alive = world.player().active && world.player().health > 20.0 && world.death_cam_ticks == 0 && !world.pending_death_revert;
            if pl_alive {
                let cbuf = core::slice::from_raw_parts_mut(chk_buf_ptr, CHECKPOINT_MAX_BYTES);
                let rotate = ticks_since_chk_save >= 240;
                if write_checkpoint_bin_with_backup(world, active_mission_id, streamer.active_bsp, cbuf, rotate) {
                    menu.has_checkpoint = true;
                    ticks_since_chk_save = 0;
                    rapid_death_streak = 0;
                }
            } else {
                // Cancel stale checkpoint banner if save was aborted because player was dead/dying
                if world.script_vm.banner_kind == halo_sim::script::BANNER_CHECKPOINT {
                    world.script_vm.banner_ticks = 0;
                    world.script_vm.banner_kind = halo_sim::script::BANNER_NONE;
                }
            }
        }
        if world.pending_death_revert {
            world.pending_death_revert = false;
            if is_campaign_active && !chk_buf_ptr.is_null() && !automated_run {
                if ticks_since_revert < 300 {
                    rapid_death_streak = rapid_death_streak.saturating_add(1);
                } else {
                    rapid_death_streak = 0;
                }
                ticks_since_revert = 0;
                let cbuf = core::slice::from_raw_parts_mut(chk_buf_ptr, CHECKPOINT_MAX_BYTES);
                let target = if rapid_death_streak >= 4 {
                    // Repeated rapid deaths even after backup rollback -> clean mission restart!
                    rapid_death_streak = 0;
                    Some((active_mission_id, 0, false))
                } else if rapid_death_streak >= 2 {
                    // Halo CE anti-death-loop: automatically roll back to previous safe checkpoint!
                    rollback_prev_checkpoint(cbuf, active_mission_id)
                        .or_else(|| {
                            rapid_death_streak = 0;
                            Some((active_mission_id, 0, false))
                        })
                } else if menu.has_checkpoint {
                    checkpoint_target(cbuf)
                        .filter(|&(mid, _, _)| mid == active_mission_id)
                        .or_else(|| rollback_prev_checkpoint(cbuf, active_mission_id))
                        .or(Some((active_mission_id, 0, false)))
                } else {
                    Some((active_mission_id, 0, false))
                };
                pending_mission_load = target.map(|(m, b, r)| (m, b, r, false));
            }
        }
        if is_campaign_active && script_res.advance_next_mission && !automated_run {
            let m = mission_by_id(active_mission_id);
            if let Some(nid) = m.next_mission_id {
                if (installed_mask & (1u32 << nid)) != 0 {
                    pending_mission_load = Some((nid, 0, false, false));
                } else {
                    menu.screen = MenuScreen::MainMenu;
                    menu.cursor = 0;
                }
            } else {
                menu.screen = MenuScreen::MainMenu;
                menu.cursor = 0;
            }
        }
        (cpu_script_ms, cpu_ai_ms, cpu_sim_ms, ai_stats)
        };

        // Firefight Game Over controls: [X] Play Again, [O] Main Menu
        if duel_session.is_idle() && !menu.is_open() {
            let world_ff = &mut *world_ptr;
            if world_ff.firefight.active && world_ff.firefight.game_over {
                if (pad_tick.buttons & halo_sim::controls::btn::CROSS) != 0 {
                    queued_firefight = true;
                    queued_launch = Some(menu.firefight_replay_mission_id());
                } else if (pad_tick.buttons & halo_sim::controls::btn::CIRCLE) != 0 {
                    world_ff.firefight.active = false;
                    audio::stop_all_streams();
                    menu.screen = MenuScreen::MainMenu;
                    menu.cursor = 3;
                }
            }
        } else if menu.screen == MenuScreen::MainMenu && (*world_ptr).firefight.active {
            // Clear Firefight active state & close any Firefight music/ambience streams cleanly on return to Main Menu!
            (*world_ptr).firefight.active = false;
            audio::stop_script_dialog();
        }

        // Stop consumers before overwriting any of the fixed mission slabs.
        if let Some((target_mid, target_bsp, restore_chk, start_firefight)) = pending_mission_load {
            if !duel_session.is_idle() {
                duel_session = mp_session::DuelSession::Idle;
                last_duel_phase = None;
            }
            let world: &mut World = &mut *world_ptr;
            {
                use core::fmt::Write;
                let mut tb = halo_prof::StackBuf::<64>::new();
                let _ = write!(tb, "LOAD_START mid={} bsp={} chk={} arena_kb={}", target_mid, target_bsp, restore_chk as u8, boot_mem.mission_arena.high_water_kb());
                trace_step(tb.as_str());
            }
            if ge_in_flight {
                let ge_state = sys::sceGuSync(GuSyncMode::Finish, GuSyncBehavior::Wait);
                if let Some(id) = tracked { mark!("SYNC_RETURN frame={} state={}", id, ge_state as i32); }
                last_ge_ms = us_to_ms(elapsed_us(ge_kick_us, GE_FINISH_US.load(Ordering::Relaxed)));
                sys::sceGuSwapBuffers();
                if let Some(id) = tracked.take() { mark!("SWAPPED frame={}", id); }
                draw_fb_parity = !draw_fb_parity;
                ge_in_flight = false;
            }
            let m = mission_by_id(target_mid);
            let is_ff_launch = start_firefight || pack_format::campaign::MpMatchConfig::is_firefight_mission(m.id);
            let campaign = !pack_format::campaign::MpMatchConfig::is_mp_mission(m.id) && !is_ff_launch;
            let drained = streamer.drain_for_reload();
            if drained {
                if !campaign && !boot_mem.full_40mb {
                    // In 32 MB (`atpro.prx`) mode, compact BSP slots for Local Practice MP too
                    // so `load_map_props` can allocate an on-demand `props.hpak` slab cleanly.
                    prop_renderer::release_owned_prop_slab();
                    if !boot_mem.is_net_compact() {
                        tex_pixel_ptrs.fill(ptr::null());
                        loaded_nav_nodes = 0;
                        let ((a_ptr, a_len), (b_ptr, b_len)) = boot_mem.enter_net_mode();
                        streamer.set_slots(a_ptr, a_len, b_ptr, b_len);
                    }
                } else if boot_mem.is_net_compact() && !adhoc::is_open_in_flight() {
                    prop_renderer::release_owned_prop_slab();
                    let ((a_ptr, a_len), (b_ptr, b_len)) = boot_mem.leave_net_mode();
                    streamer.set_slots(a_ptr, a_len, b_ptr, b_len);
                }
            }
            let failure = 'launch: {
                if !drained { break 'launch Some("BSP READER BUSY"); }
                if campaign && boot_mem.is_net_compact() {
                    break 'launch Some("NETWORK BUSY - RETRY");
                }
                if shared_buf_ptr.is_null() || audio_bank_ptr.is_null() {
                    break 'launch Some("INSUFFICIENT RAM");
                }
                // Invalidate slot identities before the first write. On failure the
                // resident menu is the only allowed destination, never the old world.
                streamer.reset_for_mission(m.code, 0, target_bsp);
                trace_step("MENU_RETIRED BSP_READ");
                let mut name = halo_prof::StackBuf::<16>::new();
                use core::fmt::Write;
                let _ = write!(name, "bsp{}.hpak", target_bsp);
                let mut path = [0u8; paths::PATH_BUF_LEN];
                let bsp = build_mission_path(m.code, name.as_str(), &mut path);
                let Some((len, _)) = try_load_file(&[bsp], boot_mem.section_slot_a.as_mut_slice()) else {
                    break 'launch Some("BSP READ FAILED");
                };
                let bytes = &boot_mem.section_slot_a.as_slice()[..len];
                let h = match pack_format::validate_bsp(bytes) {
                    Ok(h) => h,
                    Err(reason) => break 'launch Some(reason),
                };
                let Some((ch, _, tris)) = pack_collision(bytes, h) else {
                    break 'launch Some("INVALID BSP COLLISION");
                };
                mark!("BSP bytes={} stack={}", len, sys::sceKernelCheckThreadStack());
                let shared = build_mission_path(m.code, "shared.hpak", &mut path);
                let buf = core::slice::from_raw_parts_mut(shared_buf_ptr, shared_pack_cap);
                let Some((n, _)) = try_load_file(&[shared], buf) else {
                    break 'launch Some("SHARED.HPAK READ FAILED");
                };
                let sh = &buf[..n];
                let Some(hdr) = parse_shared_header(sh) else { break 'launch Some("INVALID SHARED.HPAK"); };
                if hdr.texture_count as usize > models::MAX_SHARED_TEXTURES
                    || pack_format::shared_models(sh, hdr).is_none_or(|models| models.is_empty())
                    || pack_format::shared_textures(sh, hdr).is_none()
                    || (campaign && !pack_format::valid_scenario_groups(sh, hdr, halo_sim::groups::MAX_SQUADS)) {
                    break 'launch Some("INVALID SHARED TABLES");
                }
                if TRACE_ENABLED && campaign {
                    if let Some((_, squads, _, _)) = shared_encounters(sh, hdr) {
                        mark!("GROUPS tagged={} total={}", squads.iter().filter(|s| s.has_group_data == 1).count(), squads.len());
                    }
                }
                mark!("SHARED bytes={} AUDIO_BEGIN", n);
                let mut dir_buf = [0u8; paths::PATH_BUF_LEN];
                let adir = paths::app_dir_str(&["packs/", m.code], &mut dir_buf);
                let Some(info) = audio::reload_mission_audio(audio_bank_ptr, audio_bank_cap, adir) else {
                    break 'launch Some("AUDIO READER BUSY");
                };
                audio_info = info;
                mark!("AUDIO_RETURN entries={} bank_kib={}", audio_info.loaded_entries, audio_info.bank_kb);
                rec_inp_flush();
                rec_inp_reset();
                world.reset_in_place(ch.spawn_pos, ch.spawn_facing);
                world.difficulty = menu.selected_difficulty;
                world.mp_config = menu.mp_config;
                world.script_vm.mission_id = m.id;
                world.script_vm.current_bsp = target_bsp;
                let (mach, picks) = prop_renderer::load_map_props(world, adir, campaign);
                let prop_len = prop_renderer::loaded_prop_bytes().len();
                if prop_len == 0 { break 'launch Some("INVALID PROPS.HPAK"); }
                mark!("PROPS bytes={} machines={} pickups={}", prop_len, mach, picks);
                let script_ok = if campaign && !is_ff_launch {
                    script_loader::load_map_scripts(world, adir)
                } else {
                    script_loader::clear_scripts();
                    world.hs_vm.loaded = false;
                    false
                };
                mark!("SCRIPTS loaded={} bytes={}", script_ok, script_loader::loaded_script_bytes().len());
                if campaign && !is_ff_launch && (!script_ok || !world.hs_vm.loaded) {
                    break 'launch Some("INVALID SCRIPTS.HPAK");
                }
                if restore_chk {
                    let cbuf = core::slice::from_raw_parts(chk_buf_ptr, CHECKPOINT_MAX_BYTES);
                    if load_checkpoint(world, cbuf).is_none() {
                        break 'launch Some("INVALID CHECKPOINT");
                    }
                    menu.selected_difficulty = world.difficulty;
                    loaded_encounters = shared_encounters(sh, hdr).map_or(0, |e| e.0.len());
                } else if is_ff_launch {
                    let ff_col = pack_collision(bytes, h)
                        .map(|(ch_c, cells_c, tris_c)| CollisionWorld::from_pack(ch_c, cells_c, tris_c));
                    if m.id == pack_format::campaign::FIREFIGHT_SPARK_MISSION_ID {
                        world.init_c10_firefight(menu.selected_difficulty, ff_col);
                    } else {
                        world.init_a30_firefight(menu.selected_difficulty, ff_col);
                    }
                    loaded_encounters = 0;
                } else {
                    if !campaign {
                        world.seed_mp_rng(mp_match_entropy(frame_idx));
                    }
                    loaded_encounters = spawn_mission_entities(world, m.id, sh, false);
                }
                apply_controls_to_world(world, &controls_cfg);
                mark!("SPAWN encounters={} vm={} stack={}", loaded_encounters, world.hs_vm.loaded, sys::sceKernelCheckThreadStack());
                base_view_cfg = ch.view_config;
                col_tri_count = tris.len();
                loaded_nav_nodes = pack_pathfinding(bytes, h).map_or(0, |(ph, _, _)| ph.node_count as usize);
                shared_ptr = sh.as_ptr();
                shared_len = n;
                let sh_cap = shared_vram_cap_for_mission(m.id).min(mission_vram_cap);
                shared_assets.reload_into_slab(shared_buf_ptr, shared_len, mission_vram_ptr, sh_cap, fp_pack_ok);
                shared_vram_tail = (shared_assets.vram_used_bytes + 15) & !15;
                bsp_vram_ptr = mission_vram_ptr.add(shared_vram_tail);
                bsp_vram_cap = mission_vram_cap.saturating_sub(shared_vram_tail);
                bsp_vram_used_bytes = upload_bsp_textures(bytes, bsp_vram_ptr, bsp_vram_cap, &mut tex_pixel_ptrs);
                persist::reset();
                let prop_vram_used = prop_renderer::set_vram_cache_region(
                    bsp_vram_ptr.add(bsp_vram_used_bytes),
                    bsp_vram_cap.saturating_sub(bsp_vram_used_bytes),
                    1u16 << (target_bsp & 15),
                );
                tex_vram_used_bytes = shared_assets.vram_used_bytes + bsp_vram_used_bytes + prop_vram_used;
                sys::sceKernelDcacheWritebackAll();
                streamer.reset_for_mission(m.code, len, target_bsp);
                tile_is_far = [false; 256];
                active_mission_id = m.id;
                menu.active_mission_id = m.id;
                map_tag = match m.id { 0 => "A10", 1 => "A30", 3 => "B30", 10 => "BG", 11 => "BC", 12 => "HH", 13 => "CO", 14 => "WZ", 15 => "DM", 16 => "SW", 17 => "FF", 18 => "FFS", _ => "MAP" };
                local_mp_countdown_ticks = if !campaign && !harness_mode { 90 } else { 0 };
                last_local_cd_sec = 0;
                trace_step("LOAD_DONE");
                mission_trace_frames = if TRACE_ENABLED { 3 } else { 0 };
                None
            };
            if let Some(reason) = failure {
                local_mp_countdown_ticks = 0;
                last_local_cd_sec = 0;
                mark!("LOAD_FAILED mid={} bsp={} reason={}", target_mid, target_bsp, reason);
                if drained {
                    shared_ptr = ptr::null();
                    shared_len = 0;
                    shared_assets.reload_into_slab(ptr::null_mut(), 0, mission_vram_ptr, 0, fp_pack_ok);
                    world.reset_in_place([0.0, 0.0, 1.0], 0.0);
                    persist::reset();
                }
                mission_trace_frames = 0;
                menu.launch_error(reason);
                audio::set_title_music_active(true, frame_idx);
            }
            last_vcount = sys::sceDisplayGetVcount();
            next_vblank = last_vcount.wrapping_add(VBLANKS_PER_FRAME);
        }
        let active_pack = streamer.active_bytes();
        let prop_col_bytes = prop_renderer::loaded_prop_bytes();
        let cur_bsp_mask = {
            let w_ro: &World = duel_session.playing_world().unwrap_or(&*world_ptr);
            1u16 << (w_ro.script_vm.current_bsp.min(15) as u16)
        };
        let prop_grid_ref2 = {
            let g = &mut *(&raw mut PROP_COL_GRID);
            if !prop_col_bytes.is_empty() && !g.matches(prop_col_bytes, cur_bsp_mask) {
                g.rebuild(prop_col_bytes, cur_bsp_mask);
            }
            &*(&raw const PROP_COL_GRID)
        };
        let col_world = {
            let w_ro: &World = duel_session.playing_world().unwrap_or(&*world_ptr);
            if !active_pack.is_empty() {
                parse_header(active_pack)
                    .and_then(|h| pack_collision(active_pack, h))
                    .map(|(chdr, cells, tris)| CollisionWorld::from_pack(chdr, cells, tris))
                    .unwrap_or(CollisionWorld::EMPTY)
            } else {
                CollisionWorld::EMPTY
            }.with_props(prop_col_bytes, cur_bsp_mask)
             .with_prop_grid(prop_grid_ref2)
             .with_broken_glass(&w_ro.broken_glass[..w_ro.broken_glass_count as usize])
        };
        let _ = t_sim_start;

        if duel_session.is_idle() && test_a30_lz_flag && active_mission_id == 1 && !a30_lz_walked && frame_idx > 200 {
            let w_mut: &mut World = &mut *world_ptr;
            if !w_mut.hs_vm.cinematic_active && !w_mut.hs_vm.camera_control {
                a30_lz_walked = true;
                let pi = w_mut.player_index;
                w_mut.bipeds[pi].pos = [12.0, -98.0, 58.2];
                w_mut.bipeds[pi].yaw = 2.65;
                w_mut.bipeds[pi].pitch = 0.08;
            }
        }
        // QA fast-capture: when both `test_cutscene.flag` and `record_video.flag` are present, render/swap on capture ticks!
        let is_qa_keyframe = (frame_idx % 120) == 0 || frame_idx == 3180 || frame_idx == 3295 || frame_idx == 3325;
        let qa_end_frame: u32 = if test_a30_lz_flag { 4920 } else { 7680 };
        if !harness_mode && test_cutscene_flag && record_video && frame_idx < qa_end_frame && !is_qa_keyframe {
            frame_idx = frame_idx.wrapping_add(1);
            continue;
        }
        if !harness_mode && test_cutscene_flag && record_video && frame_idx >= qa_end_frame {
            sys::sceKernelExitGame();
            break;
        }

        // --- 2. Decoupled Display List Build (`GuContextType::Call`) ---
        // Builds the ENTIRE frame into `dlists[frame & 1]` via uncached write-through (`0x4000_0000`)
        // with ZERO `sceGeListUpdateStallAddr` kernel syscalls, running 100% IN PARALLEL with the
        // previous frame's GE rasterization + VBlank scanout!
        let t_list_start = sys::sceKernelGetSystemTimeLow();
        near_clip::begin_frame();
        if mission_trace_frames > 0 { mark!("GU frame={} bsp={}", frame_idx, streamer.active_bsp); }
        let dl = dlists[(frame_idx & 1) as usize];
        let world: &World = duel_session.playing_world().unwrap_or(&*world_ptr);
        let (player, duel_overrides) = match &duel_session {
            mp_session::DuelSession::Playing { duel, ticket, .. } => {
                mp_session::DuelSession::render_view(duel, ticket.seat, now_ms)
            }
            _ => (*world.player(), None),
        };
        #[cfg(feature = "duel-trace")]
        if let (mp_session::DuelSession::Playing { duel, .. }, Some(view)) = (&duel_session, &duel_overrides) {
            duel_trace::record(duel, player.pos, player.yaw, view.remote_pos, menu.is_open());
        }
        let view_cfg = if player.scoped {
            base_view_cfg.zoomed(1.5)
        } else {
            base_view_cfg
        };
        let frontend_3d = menu.is_frontend() && ui_assets::is_loaded();
        let is_outdoor = view_cfg.distant_terrain != 0;
        // Per-map atmospheric fog & sky color grading (0 extra tris / 0 extra draw calls):
        // - Sidewinder: crisp icy-blue glacier snow mist + winter alpine sky gradient
        // - Blood Gulch: warm golden canyon desert haze blending smoothly into Halo sky blue
        // - Damnation / Chill Out / Hang 'Em High: subtle deep violet-teal / purple-indigo depth fog
        let (sky_abgr, sky_mid_abgr, sky_zenith_abgr) = if frontend_3d {
            (0xFF12_0602, 0xFF12_0602, 0xFF12_0602)
        } else if active_mission_id == pack_format::campaign::FIREFIGHT_SPARK_MISSION_ID {
            // Retail Xbox 343 Guilty Spark (`c10`): cool haunting indigo-slate twilight swamp mist
            // (0 extra GPU passes — creates iconic Bungie dark tree & vine silhouettes against dusky purple-blue fog!)
            (0xFF60_413E, 0xFF52_3430, 0xFF3A_221E)
        } else if is_outdoor {
            if active_mission_id == pack_format::campaign::SIDEWINDER_MISSION_ID {
                (0xFFF0_DCC6, 0xFFD8_B494, 0xFFC0_885C)
            } else if active_mission_id == pack_format::campaign::BLOOD_GULCH_MISSION_ID {
                (0xFFD6_C4A2, 0xFFD2_AC7C, 0xFFC2_864A)
            } else if active_mission_id == pack_format::campaign::BATTLE_CREEK_MISSION_ID {
                (0xFFD8_C296, 0xFFD2_A46E, 0xFFC2_8648)
            } else {
                (0xFFDC_B686, 0xFFD4_A46C, 0xFFC4_8648)
            }
        } else if active_mission_id == pack_format::campaign::DAMNATION_MISSION_ID {
            (0xFF3E_2E1E, 0xFF3E_2E1E, 0xFF3E_2E1E)
        } else if active_mission_id == pack_format::campaign::CHILL_OUT_MISSION_ID {
            (0xFF44_2234, 0xFF44_2234, 0xFF44_2234)
        } else if active_mission_id == pack_format::campaign::HANG_EM_HIGH_MISSION_ID {
            (0xFF38_2624, 0xFF38_2624, 0xFF38_2624)
        } else {
            (0xFF28_201A, 0xFF28_201A, 0xFF28_201A)
        };
        if is_outdoor && sky_abgr != last_sky_dome_abgr {
            if ge_in_flight {
                let _ = sys::sceGuSync(GuSyncMode::Finish, GuSyncBehavior::Wait);
                sys::sceGuSwapBuffers();
                draw_fb_parity = !draw_fb_parity;
                ge_in_flight = false;
            }
            init_sky_dome(sky_abgr, sky_mid_abgr, sky_zenith_abgr);
            last_sky_dome_abgr = sky_abgr;
        }
        sys::sceGuStart(GuContextType::Call, dl);
        sys::sceGuDisable(GuState::Blend);
        sys::sceGuBlendFunc(BlendOp::Add, BlendFactor::SrcAlpha, BlendFactor::OneMinusSrcAlpha, 0, 0);
        sys::sceGuDisable(GuState::AlphaTest);
        sys::sceGuEnable(GuState::DepthTest);
        sys::sceGuDepthFunc(DepthFunc::GreaterOrEqual);
        sys::sceGuDepthMask(0);
        sys::sceGuEnable(GuState::CullFace);
        sys::sceGuTexScale(1.0, 1.0);
        sys::sceGuTexOffset(0.0, 0.0);
        let hs_cam_active = !menu.is_open() && world.hs_vm.loaded && world.hs_vm.camera_control;
        // 100% data-driven outer-space cutscene detection: interior mission switched to a huge >160 wu space BSP (e.g. a10_space)
        let bsp_max_span = if hs_cam_active && !is_outdoor && !active_pack.is_empty() {
            if let Some(hdr) = parse_header(active_pack) {
                if let Some(cls) = pack_clusters(active_pack, hdr) {
                    let mut mn = [f32::MAX; 2];
                    let mut mx = [f32::MIN; 2];
                    for c in cls {
                        if c.aabb_min[0] < mn[0] { mn[0] = c.aabb_min[0]; }
                        if c.aabb_min[1] < mn[1] { mn[1] = c.aabb_min[1]; }
                        if c.aabb_max[0] > mx[0] { mx[0] = c.aabb_max[0]; }
                        if c.aabb_max[1] > mx[1] { mx[1] = c.aabb_max[1]; }
                    }
                    (mx[0] - mn[0]).max(mx[1] - mn[1])
                } else { 0.0 }
            } else { 0.0 }
        } else {
            0.0
        };
        let in_space_cutscene = hs_cam_active && !is_outdoor && bsp_max_span > 160.0;
        let clear_abgr = if active_mission_id == pack_format::campaign::FIREFIGHT_SPARK_MISSION_ID {
            sky_abgr
        } else if !is_outdoor {
            0xFF08_0402
        } else {
            sky_abgr
        };
        sys::sceGuClearColor(clear_abgr);
        sys::sceGuClearDepth(0);
        sys::sceGuClear(ClearBuffer::COLOR_BUFFER_BIT | ClearBuffer::DEPTH_BUFFER_BIT | ClearBuffer::FAST_CLEAR_BIT);

        let zoom_mul = match player.zoom_level { 2 => 2.6f32, 1 => 1.5f32, _ => if player.scoped { 1.5f32 } else { 1.0f32 } };
        // Tier 3: Retail Halo CE Pillar of Autumn has ZERO indoor distance fog; Halo (a30) keeps alpine valley
        // horizon mist active (smoothing distant mountain-rise pine trees & cutting GE load) and Silent Cartographer
        // (b30) keeps authentic Halo CE ocean coastal mist active during both cutscene and island gameplay!
        let indoor_depth_fog = !is_outdoor
            && !in_space_cutscene
            && !hs_cam_active
            && matches!(
                active_mission_id,
                pack_format::campaign::DAMNATION_MISSION_ID
                    | pack_format::campaign::CHILL_OUT_MISSION_ID
                    | pack_format::campaign::HANG_EM_HIGH_MISSION_ID
                    | pack_format::campaign::FIREFIGHT_SPARK_MISSION_ID
            );
        let disable_cutscene_fog = (!is_outdoor && !indoor_depth_fog)
            || in_space_cutscene
            || (hs_cam_active && active_mission_id != 1 && active_mission_id != 3);
        let (mut near_plane, fog_start, fog_end, far_plane) = if in_space_cutscene {
            (2.0f32, 2400.0f32, 2900.0f32, 3000.0f32)
        } else if (hs_cam_active || world.hs_vm.cinematic_active) && is_outdoor && active_mission_id == 3 {
            if hs_cam_active {
                // Full-fidelity external aerial ocean flyover (t=0..10.5s): crisp Silent Cartographer island & ocean horizon!
                (0.04f32, 155.0f32, 335.0f32, 390.0f32)
            } else {
                // Full-fidelity Echo 419 beach approach (t=10.5..34s): crisp beach, arch, surf & cliffs without back-island clutter!
                (0.04f32, 62.0f32, 138.0f32, 152.0f32)
            }
        } else if hs_cam_active && is_outdoor && active_mission_id == 1 {
            // Halo (a30) canyon flyover cutscene: gentle alpine mist softens distant mountain-ridge trees
            (0.04f32, 58.0f32, 155.0f32, 172.0f32)
        } else if hs_cam_active && is_outdoor {
            (0.04f32, 140.0f32, 280.0f32, 360.0f32)
        } else if hs_cam_active {
            // Retail Halo CE interior close-up near plane (`0.015 wu`) so Cortana & over-the-shoulder shots never clip!
            (0.015f32, 95.0f32, 100.0f32, 100.0f32)
        } else if is_outdoor {
            if active_mission_id == 3 {
                // Silent Cartographer coastal sea-mist: keeps beach, arch & ocean sharp while dissolving far side of island
                (0.48f32, 40.0f32 * zoom_mul, 104.0f32 * zoom_mul, 112.0f32 * zoom_mul)
            } else if active_mission_id == 1 {
                // Halo (a30): alpine valley mist starts past close combat (28 wu) and reaches 100% opaque at 94 wu,
                // smoothly dissolving distant mountain-rise pine trees & ridges while halving far prop/BSP GE load!
                (0.48f32, 28.0f32 * zoom_mul, 94.0f32 * zoom_mul, 102.0f32 * zoom_mul)
            } else {
                if active_mission_id == pack_format::campaign::BLOOD_GULCH_MISSION_ID {
                    // Blood Gulch PSP optimization: desert canyon haze dissolves distant back-base clutter past 104 wu
                    // while keeping both bases & mid-canyon crisp (and Sniper 5x/10x zooms cleanly through via zoom_mul!).
                    (0.48f32, 46.0f32 * zoom_mul, 104.0f32 * zoom_mul, 112.0f32 * zoom_mul)
                } else if active_mission_id == pack_format::campaign::SIDEWINDER_MISSION_ID {
                    // Sidewinder icy snow canyon: crisp snowy blue haze keeps bases & vehicle loop sharp while
                    // blending distant horseshoe glacier cliffs cleanly into sky!
                    (0.48f32, 44.0f32 * zoom_mul, 108.0f32 * zoom_mul, 116.0f32 * zoom_mul)
                } else {
                    let map_far = if active_mission_id == pack_format::campaign::BATTLE_CREEK_MISSION_ID {
                        72.0f32
                    } else if active_mission_id == pack_format::campaign::HANG_EM_HIGH_MISSION_ID {
                        88.0f32
                    } else {
                        165.0f32
                    };
                    (0.48f32, (map_far * 0.48) * zoom_mul, (map_far * 0.92) * zoom_mul, map_far * zoom_mul)
                }
            }
        } else if active_mission_id == pack_format::campaign::FIREFIGHT_SPARK_MISSION_ID {
            // Retail 343 Guilty Spark (`ff_spark`): performant PSP hardware twilight indigo fog (1.8 -> 22.5 wu)
            // — dark mossy hills & giant tree trunks silhouette vividly against thick rolling swamp mist!
            (0.36f32, 1.8f32 * zoom_mul, 22.5f32 * zoom_mul, 46.0f32 * zoom_mul)
        } else if active_mission_id == pack_format::campaign::DAMNATION_MISSION_ID {
            (0.32f32, 24.0f32 * zoom_mul, 90.0f32 * zoom_mul, 120.0f32 * zoom_mul)
        } else if active_mission_id == pack_format::campaign::CHILL_OUT_MISSION_ID {
            (0.32f32, 20.0f32 * zoom_mul, 78.0f32 * zoom_mul, 120.0f32 * zoom_mul)
        } else if active_mission_id == pack_format::campaign::HANG_EM_HIGH_MISSION_ID {
            (0.32f32, 28.0f32 * zoom_mul, 96.0f32 * zoom_mul, 120.0f32 * zoom_mul)
        } else {
            (0.32f32, 115.0f32 * zoom_mul, 120.0f32 * zoom_mul, 120.0f32 * zoom_mul)
        };
        if hs_cam_active && world.hs_vm.near_clip_override > 0.001 {
            near_plane = world.hs_vm.near_clip_override.clamp(0.008, 2.0);
        }
        // Exact 1:1 ChupathingyCE `main.c:1192` & `render_cameras.c:301` cutscene vertical FOV:
        //   field_of_view_tangent = tan(field_of_view * 0.5) * 0.85
        //   vertical_field_of_view = 2 * atan(0.75 * field_of_view_tangent)
        // Maps Halo CE's default 70 deg camera point to exact 48.11 deg vertical FOV (matching 16:9 Hor+ framing 1:1!).
        let (fov_deg, half_tan_y) = if hs_cam_active {
            let hfov_rad = world.hs_vm.cam_fov.clamp(8.0, 120.0) * (core::f32::consts::PI / 180.0);
            let (sh, ch) = sim_sin_cos(hfov_rad * 0.5);
            let hty = ((sh / ch.max(1e-4)) * 0.6375f32).clamp(0.05, 1.15);
            // Accurate minimax atan(x) for x in [0, 1.15] (< 0.005 deg error)
            let atan_y = if hty <= 1.0 {
                let x2 = hty * hty;
                hty * (0.9998660 + x2 * (-0.3302995 + x2 * (0.1801410 + x2 * (-0.0851330 + x2 * 0.0208351))))
            } else {
                let inv = 1.0 / hty;
                let x2 = inv * inv;
                core::f32::consts::FRAC_PI_2
                    - inv * (0.9998660 + x2 * (-0.3302995 + x2 * (0.1801410 + x2 * (-0.0851330 + x2 * 0.0208351))))
            };
            ((atan_y * (360.0 / core::f32::consts::PI)).clamp(6.0, 88.0), hty)
        } else if player.zoom_level >= 2 {
            // Iconic Halo CE SRS99C-S2 AM 10X Sniper Optical Zoom!
            (7.5f32, 0.0655f32)
        } else if player.zoom_level == 1 || player.scoped {
            // Crisp 2X Optical Zoom (Sniper 2X / M6D Pistol 2X)
            (35.0f32, 0.3153f32)
        } else {
            (65.0f32, 0.63707f32)
        };

        let in_death_cam = !hs_cam_active && world.death_cam_ticks > 0;
        let spec_pose = if in_death_cam {
            world.spectate_target
                .filter(|&si| world.can_spectate_biped(si))
                .map(|si| {
                    let b = &world.bipeds[si];
                    let (pos, yaw) = if let Some(rp) = duel_overrides
                        .as_ref()
                        .and_then(|o| o.remotes.get(si))
                        .and_then(|r| *r)
                    {
                        (rp.pos, rp.yaw)
                    } else {
                        (b.pos, b.yaw)
                    };
                    (pos, yaw, world.biped_vehicle(si).is_some())
                })
        } else {
            None
        };
        let sh_off = world.hs_vm.shake_offset;
        let sh_rot = world.hs_vm.shake_rot;
        // OpenCE `matrix4x3_rotation_from_angles` (`matrix_math.c:674-685`) for exact 1:1 Halo CE cutscene cameras!
        #[cfg(feature = "trailer-cam")]
        let (trailer_cam_pos, trailer_cam_fwd, trailer_cam_right, trailer_cam_up) = if trailer_hero {
            let [hx, hy, hz] = world.bipeds[1].pos;
            // Tight dramatic cinema orbit: close heroic framing on chest/helmet/MA5B Assault Rifle!
            // Glides smoothly across a full 7.5+ seconds from front-left 3/4 to front-right 3/4
            // with the curving Halo ring & Threshold moon sliding majestically behind the canyon rim.
            let raw_t = ((frame_idx as f32) / 480.0).clamp(0.0, 1.0);
            let t = raw_t * raw_t * (3.0 - 2.0 * raw_t);
            let hyaw = 2.05f32;
            let ang = hyaw - 0.78 + t * 1.56;
            let rad = 0.98 - 0.16 * t;
            let cam_z = hz + 0.36 + 0.13 * t;
            let tgt = [hx, hy, hz + 0.50 + 0.03 * t];
            let (sa, ca) = sim_sin_cos(ang);
            let cp = [hx + ca * rad, hy + sa * rad, cam_z];
            let dx = tgt[0] - cp[0];
            let dy = tgt[1] - cp[1];
            let dz = tgt[2] - cp[2];
            let dl = psp_math::sqrtf_approx(dx * dx + dy * dy + dz * dz).max(1e-4);
            let f = [dx / dl, dy / dl, dz / dl];
            let br = [f[1], -f[0], 0.0f32];
            let rl = psp_math::sqrtf_approx(br[0] * br[0] + br[1] * br[1]).max(1e-4);
            let r = [br[0] / rl, br[1] / rl, 0.0f32];
            let u = [
                r[1] * f[2] - r[2] * f[1],
                r[2] * f[0] - r[0] * f[2],
                r[0] * f[1] - r[1] * f[0],
            ];
            (Some(cp), f, r, u)
        } else if trailer_sky {
            let (p0, p1, tgt) = if let Some(cfg) = trailer_sky_cfg {
                cfg
            } else {
                match active_mission_id {
                    // Blood Gulch: wide dramatic canyon sky sweep overlooking battling bots & vehicles
                    10 => ([50.0, -144.0, 15.0], [92.0, -104.0, 13.0], [69.0, -119.0, 1.0]),
                    // Battle Creek: high bird's-eye diagonal over the creek & both bases
                    11 => ([3.5, 4.5, 9.5], [24.5, 4.5, 8.5], [14.0, 14.0, 0.5]),
                    // Hang 'Em High: sweeping open-sky courtyard overview above pillars & catwalks
                    12 => ([5.0, -16.0, 6.5], [15.5, 11.0, 5.5], [21.5, -2.5, -5.0]),
                    // Chill Out: high gallery indoor sweep across main central atrium
                    13 => ([-2.5, 10.5, 4.3], [8.5, 10.0, 4.3], [3.5, 1.5, 1.0]),
                    // Wizard: upper-rim indoor dome sweep looking down onto center cross-fire
                    14 => ([-7.2, 6.2, 0.8], [7.2, 6.2, 0.8], [0.0, -0.5, -4.0]),
                    // Damnation: cascading high balcony sweep across multi-tier blue ramps
                    _ => ([9.5, -9.5, 9.0], [5.5, 2.5, 7.2], [-2.5, 6.0, 2.0]),
                }
            };
            let raw_t = ((frame_idx as f32) / 360.0).clamp(0.0, 1.0);
            let t = raw_t * raw_t * (3.0 - 2.0 * raw_t);
            let cp = [
                p0[0] + (p1[0] - p0[0]) * t,
                p0[1] + (p1[1] - p0[1]) * t,
                p0[2] + (p1[2] - p0[2]) * t,
            ];
            let dx = tgt[0] - cp[0];
            let dy = tgt[1] - cp[1];
            let dz = tgt[2] - cp[2];
            let dl = psp_math::sqrtf_approx(dx * dx + dy * dy + dz * dz).max(1e-4);
            let f = [dx / dl, dy / dl, dz / dl];
            let br = [f[1], -f[0], 0.0f32];
            let rl = psp_math::sqrtf_approx(br[0] * br[0] + br[1] * br[1]).max(1e-4);
            let r = [br[0] / rl, br[1] / rl, 0.0f32];
            let u = [
                r[1] * f[2] - r[2] * f[1],
                r[2] * f[0] - r[0] * f[2],
                r[0] * f[1] - r[1] * f[0],
            ];
            (Some(cp), f, r, u)
        } else {
            (None, [1.0, 0.0, 0.0], [0.0, -1.0, 0.0], [0.0, 0.0, 1.0])
        };
        #[cfg(not(feature = "trailer-cam"))]
        let (trailer_cam_pos, trailer_cam_fwd, trailer_cam_right, trailer_cam_up): (Option<[f32; 3]>, [f32; 3], [f32; 3], [f32; 3]) = (None, [1.0, 0.0, 0.0], [0.0, -1.0, 0.0], [0.0, 0.0, 1.0]);

        let (fwd, right_hs, up_hs) = if trailer_cam_pos.is_some() {
            (trailer_cam_fwd, trailer_cam_right, trailer_cam_up)
        } else if hs_cam_active && world.hs_vm.cam_fp_obj >= 0 {
            // Attached vehicle first-person camera (`camera_set_first_person`, e.g. a30 `intro_pod_2` cockpit):
            // uses standard right-handed `(yaw, pitch, roll)` matching `Mat4::from_trs_zyx` 1:1!
            let cy = world.hs_vm.cam_orient[0] + sh_rot[0];
            let cp_a = (world.hs_vm.cam_orient[1] + sh_rot[1]).clamp(-1.38, 1.38);
            let cr_a = world.hs_vm.cam_orient[2] + sh_rot[2];
            let (syaw, cyaw) = sim_sin_cos(cy);
            let (spitch, cpitch) = sim_sin_cos(cp_a);
            let f = [cyaw * cpitch, syaw * cpitch, spitch];
            let br = [syaw, -cyaw, 0.0];
            let bu = [
                br[1] * f[2] - br[2] * f[1],
                br[2] * f[0] - br[0] * f[2],
                br[0] * f[1] - br[1] * f[0],
            ];
            if cr_a.abs() > 1e-4 {
                let (sr, cr) = sim_sin_cos(cr_a);
                (
                    f,
                    [br[0] * cr + bu[0] * sr, br[1] * cr + bu[1] * sr, br[2] * cr + bu[2] * sr],
                    [bu[0] * cr - br[0] * sr, bu[1] * cr - br[1] * sr, bu[2] * cr - br[2] * sr],
                )
            } else {
                (f, br, bu)
            }
        } else if hs_cam_active {
            let cy = world.hs_vm.cam_orient[0] + sh_rot[0];
            let cp_a = world.hs_vm.cam_orient[1] + sh_rot[1];
            let cr_a = world.hs_vm.cam_orient[2] + sh_rot[2];
            let (sy, cya) = sim_sin_cos(cy);
            let (sp, cpa) = sim_sin_cos(cp_a);
            let (sr, cra) = sim_sin_cos(cr_a);
            let sp_cr = sp * cra;
            let sp_sr = sp * sr;
            let f = [cya * cpa, sy * cra - cya * sp_sr, cya * sp_cr + sy * sr];
            let left = [-(sy * cpa), sy * sp_sr + cya * cra, cya * sr - sy * sp_cr];
            let u = [-sp, -(cpa * sr), cpa * cra];
            (f, [-left[0], -left[1], -left[2]], u)
        } else {
            let pelican_cam = if !in_death_cam
                && active_mission_id == 3
                && world.hs_vm.loaded
                && world.hs_vm.cinematic_active
                && world.hs_vm.player_in_cryotube
                && world.hs_vm.cryotube_name_idx >= 0
            {
                world.hs_vm.get_obj_override(world.hs_vm.cryotube_name_idx as u16)
                    .filter(|o| o.plane_init)
                    .map(|o| (o.plane_fwd, o.plane_up))
            } else {
                None
            };
            if let Some((pfwd, pup)) = pelican_cam {
                // Exact OpenCE Echo 419 troop-bay banked camera (`p-riderlf` looking aft & slightly starboard out open ramp):
                // transforms local view `(lf, lu)` through Pelican's live banked 3D basis `(pfwd, pleft, pup)`!
                let pleft = [
                    pup[1]*pfwd[2] - pup[2]*pfwd[1],
                    pup[2]*pfwd[0] - pup[0]*pfwd[2],
                    pup[0]*pfwd[1] - pup[1]*pfwd[0],
                ];
                let lf = [-0.946f32, -0.313f32, -0.105f32];
                let wf = [
                    pfwd[0]*lf[0] + pleft[0]*lf[1] + pup[0]*lf[2],
                    pfwd[1]*lf[0] + pleft[1]*lf[1] + pup[1]*lf[2],
                    pfwd[2]*lf[0] + pleft[2]*lf[1] + pup[2]*lf[2],
                ];
                let wfl = psp_math::sqrtf_approx(wf[0]*wf[0] + wf[1]*wf[1] + wf[2]*wf[2]).max(1e-4);
                let f = [wf[0]/wfl, wf[1]/wfl, wf[2]/wfl];
                // Orthogonalize Pelican's banked `up` against `f`, then compute right = f x up
                let d_fu = f[0]*pup[0] + f[1]*pup[1] + f[2]*pup[2];
                let ru = [pup[0] - d_fu*f[0], pup[1] - d_fu*f[1], pup[2] - d_fu*f[2]];
                let rul = psp_math::sqrtf_approx(ru[0]*ru[0] + ru[1]*ru[1] + ru[2]*ru[2]).max(1e-4);
                let u = [ru[0]/rul, ru[1]/rul, ru[2]/rul];
                let r = [
                    f[1]*u[2] - f[2]*u[1],
                    f[2]*u[0] - f[0]*u[2],
                    f[0]*u[1] - f[1]*u[0],
                ];
                (f, r, u)
            } else {
            let (cy, cp_a, cr_a) = if let Some((_spos, syaw, _sv)) = spec_pose {
                (syaw, -0.24f32, 0.0f32)
            } else if in_death_cam {
                (world.death_cam_yaw + core::f32::consts::PI, -0.38f32, 0.0f32)
            } else {
                (player.yaw + sh_rot[0], (player.pitch + sh_rot[1]).clamp(-1.38, 1.38), sh_rot[2])
            };
            let (syaw, cyaw) = sim_sin_cos(cy);
            let (spitch, cpitch) = sim_sin_cos(cp_a);
            let f = [cyaw * cpitch, syaw * cpitch, spitch];
            let br = [syaw, -cyaw, 0.0];
            let bu = [
                br[1] * f[2] - br[2] * f[1],
                br[2] * f[0] - br[0] * f[2],
                br[0] * f[1] - br[1] * f[0],
            ];
            if cr_a.abs() > 1e-4 {
                let (sr, cr) = sim_sin_cos(cr_a);
                (
                    f,
                    [br[0] * cr + bu[0] * sr, br[1] * cr + bu[1] * sr, br[2] * cr + bu[2] * sr],
                    [bu[0] * cr - br[0] * sr, bu[1] * cr - br[1] * sr, bu[2] * cr - br[2] * sr],
                )
            } else {
                (f, br, bu)
            }
            }
        };
        let player_in_veh = world.biped_vehicle(world.player_index);
        let cam_pos = if let Some(tcp) = trailer_cam_pos {
            tcp
        } else if hs_cam_active {
            [
                world.hs_vm.cam_pos[0] + sh_off[0],
                world.hs_vm.cam_pos[1] + sh_off[1],
                world.hs_vm.cam_pos[2] + sh_off[2],
            ]
        } else if in_death_cam {
            let (orbit_yaw, pivot, orbit_z, want_d) = if let Some((spos, syaw, sv)) = spec_pose {
                (
                    syaw + core::f32::consts::PI,
                    [spos[0], spos[1], spos[2] + if sv { 1.05 } else { 0.85 }],
                    0.30f32,
                    if sv { 3.80f32 } else { 2.65f32 },
                )
            } else {
                (
                    world.death_cam_yaw,
                    [player.pos[0], player.pos[1], player.pos[2] + 0.45],
                    0.42f32,
                    if player.death_flying { 2.85f32 } else { 2.20f32 },
                )
            };
            let (dsy, dcy) = sim_sin_cos(orbit_yaw);
            let orbit_dir = [dcy, dsy, orbit_z];
            let olen = psp_math::sqrtf_approx(orbit_dir[0] * orbit_dir[0] + orbit_dir[1] * orbit_dir[1] + orbit_dir[2] * orbit_dir[2]).max(1e-4);
            let udir = [orbit_dir[0] / olen, orbit_dir[1] / olen, orbit_dir[2] / olen];
            let dist = if !col_world.tris.is_empty() {
                raycast_world(pivot, udir, want_d, col_world)
                    .map_or(want_d, |h| (h.t - 0.18).clamp(0.05, h.t * 0.85))
            } else {
                want_d
            };
            let mut dcam = [pivot[0] + udir[0] * dist, pivot[1] + udir[1] * dist, pivot[2] + udir[2] * dist];
            // Never let the death camera clip underneath a Blood Gulch hillside or sloped floor!
            if !col_world.tris.is_empty() {
                if let Some(fh) = raycast_world([dcam[0], dcam[1], dcam[2] + 0.90], [0.0, 0.0, -1.0], 1.15, col_world.without_props()) {
                    if fh.normal[2] >= 0.55 && dcam[2] < fh.point[2] + 0.20 {
                        dcam[2] = fh.point[2] + 0.20;
                    }
                }
            }
            dcam
        } else if let Some((vi, _seat)) = player_in_veh {
            let v = duel_overrides
                .as_ref()
                .and_then(|o| o.vehicle(vi))
                .unwrap_or(&world.vehicles[vi]);
            let vspd = psp_math::sqrtf_approx(v.vel[0] * v.vel[0] + v.vel[1] * v.vel[1]);
            let (chase_dist, chase_up) = match v.model_id() {
                7 => (4.2f32, 1.35f32),  // Banshee 3D aerial chase cam
                16 => (3.05f32 + (vspd / 6.4).clamp(0.0, 1.0) * 0.35, 1.10f32), // Ghost hover cam
                18 => (4.65f32, 1.85f32), // Scorpion M808B wide heavy tank chase cam
                _ => (3.75f32 + (vspd / 9.2).clamp(0.0, 1.0) * 0.68, 1.08f32), // Warthog
            };
            let vc = v.com_world();
            let pivot = if matches!(v.model_id(), 6 | 18) {
                [vc[0], vc[1], vc[2] + chase_up]
            } else {
                [v.pos[0], v.pos[1], v.pos[2] + chase_up]
            };
            let back_dir = [-fwd[0], -fwd[1], -fwd[2]];
            let actual_d = if !col_world.tris.is_empty() {
                raycast_world(pivot, back_dir, chase_dist, col_world)
                    .map_or(chase_dist, |h| (h.t - 0.3).max(0.8))
            } else {
                chase_dist
            };
            [
                pivot[0] + back_dir[0] * actual_d + sh_off[0],
                pivot[1] + back_dir[1] * actual_d + sh_off[1],
                pivot[2] + back_dir[2] * actual_d + sh_off[2],
            ]
        } else if world.hs_vm.loaded && world.hs_vm.player_in_cryotube && world.hs_vm.cryotube_name_idx >= 0 {
            if let Some((_tpos, _tyaw, cam_mk)) =
                prop_renderer::find_named_prop_marker_world(world, world.hs_vm.cryotube_name_idx, "camera")
            {
                [cam_mk[0] + sh_off[0], cam_mk[1] + sh_off[1], cam_mk[2] + sh_off[2]]
            } else {
                let ep = player.eye_pos();
                [ep[0] + sh_off[0], ep[1] + sh_off[1], ep[2] + sh_off[2]]
            }
        } else {
            let ep = player.eye_pos();
            [ep[0] + sh_off[0], ep[1] + sh_off[1], ep[2] + sh_off[2]]
        };
        let (right, cam_up) = (right_hs, up_hs);
        // Adaptive frustum-safe near_plane: uses high near_plane (~0.48-0.52 wu outdoors -> 3.2x sharper 16-bit Z)
        // in open flat areas, and probes both cardinal walls AND all 5 forward frustum rays (bottom-center,
        // bottom-left/right corners, top corners) projecting hit distance onto `fwd` so hillsides, downward pitch,
        // crouching, and overhangs NEVER get sliced by the near plane!
        let t_near_0 = sys::sceKernelGetSystemTimeLow();
        if trailer_hero {
            near_plane = 0.14f32;
        } else if trailer_sky {
            near_plane = 0.45f32;
        } else if !hs_cam_active && world.hs_vm.loaded && world.hs_vm.player_in_cryotube {
            near_plane = 0.06f32;
        } else if !hs_cam_active && !in_space_cutscene && !col_world.tris.is_empty() {
            // Cache adaptive near_plane when camera pose/crouch/BSP barely changed (~0.00 ms stationary
            // instead of re-probing 11 rays against nearby high-poly props like a30's pod_of_death!).
            static mut NEAR_CACHE_VALID: bool = false;
            static mut NEAR_CACHE_POS: [f32; 3] = [0.0; 3];
            static mut NEAR_CACHE_FWD: [f32; 3] = [0.0; 3];
            static mut NEAR_CACHE_CROUCH: bool = false;
            static mut NEAR_CACHE_BSP: u32 = u32::MAX;
            static mut NEAR_CACHE_MID: u8 = u8::MAX;
            static mut NEAR_CACHE_VAL: f32 = 0.48;
            let moved_sq = (cam_pos[0] - NEAR_CACHE_POS[0]) * (cam_pos[0] - NEAR_CACHE_POS[0])
                + (cam_pos[1] - NEAR_CACHE_POS[1]) * (cam_pos[1] - NEAR_CACHE_POS[1])
                + (cam_pos[2] - NEAR_CACHE_POS[2]) * (cam_pos[2] - NEAR_CACHE_POS[2]);
            let fwd_dot = fwd[0] * NEAR_CACHE_FWD[0] + fwd[1] * NEAR_CACHE_FWD[1] + fwd[2] * NEAR_CACHE_FWD[2];
            if NEAR_CACHE_VALID
                && moved_sq < 0.018 * 0.018
                && fwd_dot > 0.999
                && NEAR_CACHE_CROUCH == player.crouching
                && NEAR_CACHE_BSP == streamer.active_bsp as u32
                && NEAR_CACHE_MID == active_mission_id
            {
                near_plane = NEAR_CACHE_VAL;
            } else {
                let max_near = if player.crouching {
                    0.30f32
                } else if is_outdoor {
                    0.52f32
                } else {
                    0.36f32
                };
                let min_near = 0.14f32;
                let min_stop = min_near / 0.72f32;
                let mut min_z_clear = 0.90f32;
                let htx = half_tan_y * (480.0f32 / 272.0f32);
                let hty = half_tan_y;
                // Probe forward, down & frustum corners first; early-exit once already clamped to min_near!
                let primary_probes = [fwd, [0.0, 0.0, -1.0]];
                for dir in primary_probes {
                    if min_z_clear <= min_stop { break; }
                    if let Some(h) = raycast_world(cam_pos, dir, min_z_clear, col_world) {
                        if h.t < min_z_clear { min_z_clear = h.t; }
                    }
                }
                if min_z_clear > min_stop {
                    let frustum_raw = [
                        [fwd[0] - cam_up[0] * hty, fwd[1] - cam_up[1] * hty, fwd[2] - cam_up[2] * hty],
                        [fwd[0] - cam_up[0] * hty - right[0] * htx, fwd[1] - cam_up[1] * hty - right[1] * htx, fwd[2] - cam_up[2] * hty - right[2] * htx],
                        [fwd[0] - cam_up[0] * hty + right[0] * htx, fwd[1] - cam_up[1] * hty + right[1] * htx, fwd[2] - cam_up[2] * hty + right[2] * htx],
                        [fwd[0] + cam_up[0] * hty - right[0] * htx, fwd[1] + cam_up[1] * hty - right[1] * htx, fwd[2] + cam_up[2] * hty - right[2] * htx],
                        [fwd[0] + cam_up[0] * hty + right[0] * htx, fwd[1] + cam_up[1] * hty + right[1] * htx, fwd[2] + cam_up[2] * hty + right[2] * htx],
                    ];
                    for raw in frustum_raw {
                        if min_z_clear <= min_stop { break; }
                        let len = psp_math::sqrtf_approx(raw[0] * raw[0] + raw[1] * raw[1] + raw[2] * raw[2]).max(1e-4);
                        let inv = 1.0f32 / len;
                        let u = [raw[0] * inv, raw[1] * inv, raw[2] * inv];
                        let cos_a = (u[0] * fwd[0] + u[1] * fwd[1] + u[2] * fwd[2]).max(0.25);
                        let max_ray = (min_z_clear / cos_a).min(1.50);
                        if let Some(h) = raycast_world(cam_pos, u, max_ray, col_world) {
                            let z_hit = h.t * cos_a;
                            if z_hit < min_z_clear { min_z_clear = z_hit; }
                        }
                    }
                }
                if min_z_clear > min_stop {
                    let cardinal_probes = [[1.0f32, 0.0, 0.0], [-1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, -1.0, 0.0]];
                    for dir in cardinal_probes {
                        if min_z_clear <= min_stop { break; }
                        if let Some(h) = raycast_world(cam_pos, dir, min_z_clear, col_world) {
                            if h.t < min_z_clear { min_z_clear = h.t; }
                        }
                    }
                }
                near_plane = (min_z_clear * 0.72).clamp(min_near, max_near);
                NEAR_CACHE_VALID = true;
                NEAR_CACHE_POS = cam_pos;
                NEAR_CACHE_FWD = fwd;
                NEAR_CACHE_CROUCH = player.crouching;
                NEAR_CACHE_BSP = streamer.active_bsp as u32;
                NEAR_CACHE_MID = active_mission_id;
                NEAR_CACHE_VAL = near_plane;
            }
        }
        // Extend GE projection far plane well beyond `fog_end` outdoors so large ocean / cliff
        // triangles straddling `fog_end` (e.g. Silent Cartographer sea) fade 100% into horizon fog
        // instead of being hardware-clipped into polygonal holes exposing the skybox!
        let proj_far = if is_outdoor {
            (far_plane * 1.9).max(far_plane + 96.0)
        } else {
            far_plane + 12.0
        };
        sys::sceGumMatrixMode(MatrixMode::Projection);
        sys::sceGumLoadIdentity();
        sys::sceGumPerspective(fov_deg, 480.0 / 272.0, near_plane, proj_far);
        let frustum = Frustum::from_camera(cam_pos, fwd, right, cam_up, half_tan_y, 480.0 / 272.0, near_plane, far_plane);
        let us_near = elapsed_us(t_near_0, sys::sceKernelGetSystemTimeLow());
        let mut us_sky = 0u32;
        let mut us_bsp = 0u32;
        let mut us_bsp2 = 0u32;
        let mut us_ft = 0u32;
        let mut us_obj = 0u32;
        let mut us_hw = 0u32;
        let mut us_prop = 0u32;
        let mut us_fp = 0u32;
        let mut t_bsp2_tris = 0u32;
        let mut t_hw_tris = 0u32;
        let mut t_sky_tris = 0u32;
        let mut t_bsp_clip_tris = 0u32;
        let mut t_bsp_dma_tris = 0u32;
        let mut t_ft_near_tris = 0u32;
        let mut t_obj_tris = 0u32;
        let mut t_prop_tris = 0u32;
        let mut t_fp_tris = 0u32;

        let mut triangles_drawn: u32 = 0;
        let mut far_tile_triangles: u32 = 0;
        let mut texture_changes: u32 = 0;
        let mut drawn_enemies_frame: u32 = 0;

        if frontend_3d {
            let (rt, rtx) = ui_assets::render_ui_ringworld(frame_idx, menu.screen);
            triangles_drawn += rt;
            texture_changes += rtx;
        } else if !active_pack.is_empty() {
            // NOTE: rust-psp's `sceGumLookAt` has an upstream bug where `gum_look_at` shadows
            // its `&mut` output parameter and leaves the View matrix as Identity!
            // Build the exact right-handed look-at ScePspFMatrix4 directly and load via `sceGumLoadMatrix`.
            sys::sceGumMatrixMode(MatrixMode::View);
            let eye = ScePspFVector3 { x: cam_pos[0], y: cam_pos[1], z: cam_pos[2] };
            let dot3 = |a: [f32; 3], b: [f32; 3]| a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
            let view_mat = sys::ScePspFMatrix4 {
                x: sys::ScePspFVector4 { x: right[0], y: cam_up[0], z: -fwd[0], w: 0.0 },
                y: sys::ScePspFVector4 { x: right[1], y: cam_up[1], z: -fwd[1], w: 0.0 },
                z: sys::ScePspFVector4 { x: right[2], y: cam_up[2], z: -fwd[2], w: 0.0 },
                w: sys::ScePspFVector4 {
                    x: -dot3(right, cam_pos),
                    y: -dot3(cam_up, cam_pos),
                    z: dot3(fwd, cam_pos),
                    w: 1.0,
                },
            };
            sys::sceGumLoadMatrix(&view_mat);

            // Outdoor sky dome + retail skybox model on ALL outdoor missions (a30, Blood Gulch, Battle Creek, etc.)
            let t_sky_0 = sys::sceKernelGetSystemTimeLow();
            if is_outdoor {
                sys::sceGuDisable(GuState::Fog);
                sys::sceGuDisable(GuState::Texture2D);
                sys::sceGuDisable(GuState::DepthTest);
                sys::sceGuDepthMask(1);
                sys::sceGuDisable(GuState::CullFace);
                sys::sceGumMatrixMode(MatrixMode::Model);
                sys::sceGumLoadIdentity();
                sys::sceGumTranslate(&eye);
                sys::sceGumDrawArray(
                    GuPrimitive::Triangles,
                    VertexType::COLOR_8888 | VertexType::VERTEX_32BITF | VertexType::TRANSFORM_3D,
                    SKY_VERTS_COUNT as i32,
                    ptr::null_mut(),
                    &raw const SKY_DOME as *const c_void,
                );
                triangles_drawn += (SKY_VERTS_COUNT / 3) as u32;
                sys::sceGuEnable(GuState::DepthTest);
                sys::sceGuDepthMask(0);
                sys::sceGuEnable(GuState::CullFace);
                // Overlay retail outdoor skybox model (e.g. Halo Ring curving into sky on a30!)
                let sky_prop_bytes = prop_renderer::loaded_prop_bytes();
                if !sky_prop_bytes.is_empty() {
                    // A gameplay near plane of 0.48 clips the a30 horizon below
                    // the log bridge. Keep the CPU clip and GE projection in sync
                    // for this depth-free pass, then restore world Z precision.
                    let sky_near = pack_format::prop_pack::OUTDOOR_SKY_NEAR;
                    let mut sky_planes = frustum.planes;
                    sky_planes[0][3] = -dot3(fwd, cam_pos) - sky_near;
                    sys::sceGumMatrixMode(MatrixMode::Projection);
                    sys::sceGumLoadIdentity();
                    sys::sceGumPerspective(fov_deg, 480.0 / 272.0, sky_near, proj_far);
                    triangles_drawn += prop_renderer::draw_sky_prop(
                        sky_prop_bytes,
                        cam_pos,
                        &sky_planes,
                        0,
                        None,
                        &mut texture_changes,
                    );
                    sys::sceGumMatrixMode(MatrixMode::Projection);
                    sys::sceGumLoadIdentity();
                    sys::sceGumPerspective(fov_deg, 480.0 / 272.0, near_plane, proj_far);
                    sys::sceGumMatrixMode(MatrixMode::Model);
                }
            }

            if in_space_cutscene {
                sys::sceGuDisable(GuState::Fog);
                sys::sceGuDisable(GuState::Texture2D);
                sys::sceGuDisable(GuState::DepthTest);
                sys::sceGuDepthMask(1);
                sys::sceGumMatrixMode(MatrixMode::Model);
                sys::sceGumLoadIdentity();
                sys::sceGumTranslate(&eye);
                sys::sceGumDrawArray(
                    GuPrimitive::Points,
                    VertexType::COLOR_8888 | VertexType::VERTEX_32BITF | VertexType::TRANSFORM_3D,
                    SPACE_STAR_COUNT as i32,
                    ptr::null_mut(),
                    &raw const SPACE_STARS as *const c_void,
                );
                sys::sceGuEnable(GuState::DepthTest);
                sys::sceGuDepthMask(0);
                // Render real retail `sky\sky_x10\sky_x10` (Threshold gas giant + Basis moon + galaxy nebula!)
                let sky_prop_bytes = prop_renderer::loaded_prop_bytes();
                if !sky_prop_bytes.is_empty() {
                    triangles_drawn += prop_renderer::draw_sky_prop(
                        sky_prop_bytes,
                        cam_pos,
                        &frustum.planes,
                        1,
                        Some(1200.0),
                        &mut texture_changes,
                    );
                }
            } else {
                // Draw retail scenario skybox behind windowed interior BSPs (e.g. Bridge observation windows!)
                if view_cfg.distant_terrain == 0 {
                    let sky_prop_bytes = prop_renderer::loaded_prop_bytes();
                    if !sky_prop_bytes.is_empty() {
                        triangles_drawn += prop_renderer::draw_sky_prop(
                            sky_prop_bytes,
                            cam_pos,
                            &frustum.planes,
                            1,
                            Some((far_plane * 0.65).clamp(40.0, 180.0)),
                            &mut texture_changes,
                        );
                    }
                    if active_mission_id == pack_format::campaign::FIREFIGHT_SPARK_MISSION_ID {
                        // Dim the overcast `c10` skybox into brooding dark night-swamp mist matching `sky_abgr`!
                        sys::sceGuDisable(GuState::Texture2D);
                        sys::sceGuDisable(GuState::DepthTest);
                        sys::sceGuDisable(GuState::CullFace);
                        sys::sceGuDisable(GuState::Fog);
                        sys::sceGuDepthMask(1);
                        sys::sceGuEnable(GuState::Blend);
                        sys::sceGuBlendFunc(BlendOp::Add, BlendFactor::SrcAlpha, BlendFactor::OneMinusSrcAlpha, 0, 0);
                        // Blend the overcast `c10` skybox seamlessly into retail twilight indigo-slate swamp mist (`sky_abgr`)!
                        font::draw_rect(0, 0, 480, 272, 0xB860_413E);
                        sys::sceGuDisable(GuState::Blend);
                        sys::sceGuDepthMask(0);
                        sys::sceGuEnable(GuState::DepthTest);
                        sys::sceGuEnable(GuState::CullFace);
                    }
                }
                if disable_cutscene_fog {
                    sys::sceGuDisable(GuState::Fog);
                } else {
                    sys::sceGuEnable(GuState::Fog);
                    sys::sceGuFog(fog_start, fog_end, sky_abgr);
                }
            }
            us_sky = elapsed_us(t_sky_0, sys::sceKernelGetSystemTimeLow());
            t_sky_tris = triangles_drawn;

            let t_bsp_0 = sys::sceKernelGetSystemTimeLow();
            let bytes = active_pack;
            let mut b30_vis_mask = [0u64; 4];
            let mut b30_vis_mask_valid = false;
            let mut fp_lm_sample: Option<[f32; 3]> = None;
            if let Some(hdr) = parse_header(bytes) {
                let textures = pack_textures(bytes, hdr).unwrap_or(&[]);
                if let Some(clusters) = pack_clusters(bytes, hdr) {
                    let vis_table = if hdr.visibility_offset != 0 {
                        bytes.get(hdr.visibility_offset as usize..).unwrap_or(&[])
                    } else {
                        &[]
                    };
                    let b30_in_cin = active_mission_id == 3 && is_outdoor && (hs_cam_active || world.hs_vm.cinematic_active);
                    let b30_ext_cin = b30_in_cin && hs_cam_active;
                    let b30_bay_cin = b30_in_cin && !hs_cam_active;
                    let use_b30_pvs = active_mission_id == 3 && is_outdoor && !vis_table.is_empty() && !b30_ext_cin;
                    let use_indoor_pvs = !is_outdoor && !in_space_cutscene && !vis_table.is_empty();
                    let (cam_cls, cam_cl_cnt) = if use_b30_pvs {
                        find_camera_clusters_pvs(clusters, vis_table, hdr.cluster_count, cam_pos)
                    } else {
                        find_camera_clusters(clusters, cam_pos)
                    };
                    // Sample 16 local BSP lightmap vertices from camera's active cluster (<0.5 us) for
                    // authentic room-to-room FP weapon ambient & tint transitions!
                    if cam_cl_cnt > 0 {
                        if let Some(c0) = clusters.get(cam_cls[0] as usize) {
                            if let Some(cv) = cluster_vertices(bytes, c0) {
                                if !cv.is_empty() {
                                    let step = (cv.len() / 16).max(1);
                                    let mut sr = 0.0f32;
                                    let mut sg = 0.0f32;
                                    let mut sb = 0.0f32;
                                    let mut cnt = 0.0f32;
                                    let mut vi = 0usize;
                                    while vi < cv.len() && cnt < 16.0 {
                                        let c565 = cv[vi].color565;
                                        sr += ((c565 & 0x1F) as f32) * (1.0 / 31.0);
                                        sg += (((c565 >> 5) & 0x3F) as f32) * (1.0 / 63.0);
                                        sb += (((c565 >> 11) & 0x1F) as f32) * (1.0 / 31.0);
                                        cnt += 1.0;
                                        vi += step;
                                    }
                                    if cnt > 0.0 {
                                        let inv = 1.0 / cnt;
                                        fp_lm_sample = Some([sr * inv, sg * inv, sb * inv]);
                                    }
                                }
                            }
                        }
                    }
                    if (use_b30_pvs || use_indoor_pvs) && cam_cl_cnt > 0 {
                        let cl_n = (hdr.cluster_count as usize).min(256);
                        for j in 0..cl_n {
                            let mut vis = false;
                            for k in 0..cam_cl_cnt {
                                if cluster_visible(vis_table, hdr.cluster_count, cam_cls[k], j as u32) {
                                    vis = true;
                                    break;
                                }
                            }
                            if vis {
                                b30_vis_mask[j >> 6] |= 1u64 << (j & 63);
                            }
                        }
                        b30_vis_mask_valid = true;
                    }

                    let vis_pairs = &mut *(&raw mut BSP_VIS_PAIRS);
                    let mut vis_count = 0usize;
                    for (ci, cl) in clusters.iter().enumerate() {
                        if cl.vertex_count == 0 {
                            continue;
                        }
                        if !frustum.intersects_aabb(cl.aabb_min, cl.aabb_max) {
                            continue;
                        }
                        // Cull completely buried subterranean shaft rooms (e.g. b30 Z=-181..-22) when camera is outdoors above sea level
                        if is_outdoor && cam_pos[2] > -2.0 && cl.aabb_max[2] < -4.0 {
                            continue;
                        }
                        let nx = cam_pos[0].clamp(cl.aabb_min[0], cl.aabb_max[0]) - cam_pos[0];
                        let ny = cam_pos[1].clamp(cl.aabb_min[1], cl.aabb_max[1]) - cam_pos[1];
                        let nz = cam_pos[2].clamp(cl.aabb_min[2], cl.aabb_max[2]) - cam_pos[2];
                        let dist_sq = nx * nx + ny * ny + nz * nz;
                        let far_lim = far_plane + 4.0;
                        if dist_sq > far_lim * far_lim {
                            continue;
                        }
                        // Portal PVS for indoor levels (including indoor cutscenes like a10 Bridge!) AND Silent Cartographer
                        let indoor_guard_sq = if hs_cam_active { 4.5 * 4.5 } else { 2.5 * 2.5 };
                        if use_b30_pvs && b30_vis_mask_valid && dist_sq > 4.0 * 4.0 {
                            let in_mask = ci < 256 && ((b30_vis_mask[ci >> 6] >> (ci & 63)) & 1) != 0;
                            if !in_mask && !cluster_pvs_is_catchall(vis_table, hdr.cluster_count, ci as u32) {
                                continue;
                            }
                        } else if use_indoor_pvs && b30_vis_mask_valid && dist_sq > indoor_guard_sq {
                            let in_mask = ci < 256 && ((b30_vis_mask[ci >> 6] >> (ci & 63)) & 1) != 0;
                            if !in_mask {
                                continue;
                            }
                        }
                        if vis_count < vis_pairs.len() {
                            vis_pairs[vis_count] = (ci, dist_sq);
                            vis_count += 1;
                        }
                    }
                    // Sort visible clusters front-to-back so nearest rooms, walls & cliffs ALWAYS draw 100% solid!
                    for i in 1..vis_count {
                        let key = vis_pairs[i];
                        let mut j = i;
                        while j > 0 && vis_pairs[j - 1].1 > key.1 {
                            vis_pairs[j] = vis_pairs[j - 1];
                            j -= 1;
                        }
                        vis_pairs[j] = key;
                    }
                    let bsp_tri_budget: u32 = if in_space_cutscene { 16_000 } else if b30_ext_cin { 16_000 } else if b30_bay_cin { 12_500 } else if hs_cam_active { 14_500 } else if active_mission_id == pack_format::campaign::BLOOD_GULCH_MISSION_ID { 11_500 } else if active_mission_id == pack_format::campaign::SIDEWINDER_MISSION_ID { 12_000 } else if (active_mission_id == 1 || active_mission_id == 3) && is_outdoor { 11_800 } else if is_outdoor { 16_800 } else { 12_500 };
                    let vis_clusters = &mut *(&raw mut BSP_VIS_CLUSTERS);
                    let mut keep_vis = 0usize;
                    let mut acc_bsp_tris = 0u32;
                    // Change 5: Draw EVERY visible map chunk (never skip a chunk or leave a gap!).
                    for i in 0..vis_count {
                        let ci = vis_pairs[i].0;
                        let cl_tris = clusters[ci].vertex_count / 3;
                        acc_bsp_tris += cl_tris;
                        vis_clusters[keep_vis] = ci;
                        keep_vis += 1;
                    }
                    vis_count = keep_vis;

                    sys::sceGuClutMode(ClutPixelFormat::Psm8888, 0, 0xFF, 0);
                    sys::sceGuTexFunc(TextureEffect::Modulate, TextureColorComponent::Rgba);
                    sys::sceGuTexScale(32.0, 32.0);
                    sys::sceGuTexOffset(0.0, 0.0);
                    sys::sceGuTexWrap(GuTexWrapMode::Repeat, GuTexWrapMode::Repeat);

                    // Collect visible batches and sort by (preset, texture_index, cluster) so each
                    // texture binds AT MOST ONCE per frame per pass (~19 changes instead of ~195!).
                    let cmds = &mut *(&raw mut BSP_DRAW_CMDS);
                    let mut cmd_count = 0usize;

                    for &ci in &vis_clusters[..vis_count] {
                        let cl = &clusters[ci];
                        if cl.batch_count > 0 {
                            if let Some(batches) = cluster_batches(bytes, cl) {
                                for (bi, b) in batches.iter().enumerate() {
                                    if cmd_count < cmds.len() {
                                        let key = ((b.preset as u32) << 24)
                                            | (((b.texture_index as u32) & 0xFFFF) << 8)
                                            | ((ci as u32) & 0xFF);
                                        cmds[cmd_count] = DrawCmd {
                                            sort_key: key,
                                            cluster_idx: ci as u16,
                                            batch_idx: bi as u16,
                                        };
                                        cmd_count += 1;
                                    }
                                }
                            }
                        } else if let Some(verts) = cluster_vertices(bytes, cl) {
                            sys::sceGuDisable(GuState::Texture2D);
                            let clip_pad = if active_mission_id == pack_format::campaign::BLOOD_GULCH_MISSION_ID
                                || active_mission_id == pack_format::campaign::SIDEWINDER_MISSION_ID
                            {
                                0.65
                            } else {
                                1.2
                            };
                            if near_clip::aabb_crosses_near(cl.aabb_min, cl.aabb_max, cam_pos, fwd, near_plane + clip_pad) {
                                triangles_drawn += near_clip::draw_clipped_pack_tris(
                                    verts, cl.center, cl.scale, &frustum.planes, 1.15f32,
                                );
                            } else {
                                sys::sceGumMatrixMode(MatrixMode::Model);
                                sys::sceGumLoadIdentity();
                                let trans = ScePspFVector3 { x: cl.center[0], y: cl.center[1], z: cl.center[2] };
                                let scl = ScePspFVector3 { x: cl.scale[0], y: cl.scale[1], z: cl.scale[2] };
                                sys::sceGumTranslate(&trans);
                                sys::sceGumScale(&scl);
                                sys::sceGumDrawArray(
                                    GuPrimitive::Triangles,
                                    VertexType::TEXTURE_16BIT | VertexType::COLOR_5650 | VertexType::VERTEX_16BIT | VertexType::TRANSFORM_3D,
                                    verts.len() as i32,
                                    ptr::null_mut(),
                                    verts.as_ptr() as *const c_void,
                                );
                                triangles_drawn += (verts.len() / 3) as u32;
                            }
                        }
                    }

                    // Fast in-place shell sort (zero heap alloc, O(N log N))
                    let mut gap = cmd_count / 2;
                    while gap > 0 {
                        let mut i = gap;
                        while i < cmd_count {
                            let tmp = cmds[i];
                            let mut j = i;
                            while j >= gap && cmds[j - gap].sort_key > tmp.sort_key {
                                cmds[j] = cmds[j - gap];
                                j -= gap;
                            }
                            cmds[j] = tmp;
                            i += 1;
                        }
                        gap /= 2;
                    }

                    let mut bound_tex: u16 = u16::MAX - 1;
                    let mut bound_preset: u8 = 255;
                    let mut bound_cluster: u16 = u16::MAX;
                    let mut translucent_start: usize = cmd_count;

                    // Flush Projection + View once so all non-clipped BSP clusters, near tiles, far tiles,
                    // and translucent water batches submit via direct `sceGuSetMatrix` + `sceGuDrawArray`!
                    sys::sceGumMatrixMode(MatrixMode::Model);
                    sys::sceGumUpdateMatrix();

                    // Pass 1: Draw Opaque & AlphaTest BSP cluster batches BEFORE far_tiles terrain.
                    for (ci_cmd, cmd) in cmds[..cmd_count].iter().enumerate() {
                        let cl = &clusters[cmd.cluster_idx as usize];
                        let Some(batches) = cluster_batches(bytes, cl) else { continue };
                        let b = &batches[cmd.batch_idx as usize];
                        if b.preset >= SurfacePreset::Additive as u8 {
                            translucent_start = ci_cmd;
                            break;
                        }

                        if b.preset != bound_preset {
                            let sp = SurfacePreset::from_u8(b.preset);
                            apply_surface_preset(sp, sky_abgr);
                            sys::sceGuTexOffset(0.0, 0.0);
                            bound_preset = b.preset;
                        }
                        if b.texture_index != bound_tex {
                            if (b.texture_index as usize) < textures.len()
                                && (b.texture_index as usize) < MAX_CACHED_TEXTURES
                                && !tex_pixel_ptrs[b.texture_index as usize].is_null()
                            {
                                let tx = &textures[b.texture_index as usize];
                                bind_bsp_texture(bytes, tx, tex_pixel_ptrs[b.texture_index as usize]);
                                texture_changes += 1;
                            } else {
                                sys::sceGuDisable(GuState::Texture2D);
                            }
                            bound_tex = b.texture_index;
                        }
                        if let Some(verts) = batch_vertices(bytes, b) {
                            // Only b30's giant >180 wu ocean cluster (64-wu water quads) needs the 18 wu
                            // guard-band margin; a30 canyon clusters (edges <= 10 wu) only need 2.4 wu,
                            // keeping ~92%+ of a30 canyon batches on zero-copy hardware 16-bit DMA!
                            let is_large_cl = (cl.aabb_max[0] - cl.aabb_min[0]) > 180.0
                                || (cl.aabb_max[1] - cl.aabb_min[1]) > 180.0;
                            let is_giant_ocean = is_large_cl && active_mission_id == 3;
                            let cl_clip_margin = if is_giant_ocean {
                                near_plane + 18.0
                            } else if is_large_cl {
                                near_plane + 4.0
                            } else {
                                near_plane + 1.2
                            };
                            let cl_safe_d = if is_giant_ocean {
                                18.0f32
                            } else if is_large_cl {
                                3.8f32
                            } else {
                                1.15f32
                            };
                            if near_clip::aabb_crosses_near(cl.aabb_min, cl.aabb_max, cam_pos, fwd, cl_clip_margin) {
                                let ct = near_clip::draw_clipped_pack_batch(
                                    verts, b.is_strip(), b.real_tri_count(), cl.center, cl.scale, &frustum.planes, cl_safe_d,
                                );
                                t_bsp_clip_tris += ct;
                                triangles_drawn += ct;
                                bound_cluster = u16::MAX;
                            } else {
                                if cmd.cluster_idx != bound_cluster {
                                    let m = make_ts_mat(cl.center, cl.scale);
                                    sys::sceGuSetMatrix(MatrixMode::Model, &m);
                                    bound_cluster = cmd.cluster_idx;
                                }
                                let prim = if b.is_strip() { GuPrimitive::TriangleStrip } else { GuPrimitive::Triangles };
                                sys::sceGuDrawArray(
                                    prim,
                                    VertexType::TEXTURE_16BIT
                                        | VertexType::COLOR_5650
                                        | VertexType::VERTEX_16BIT
                                        | VertexType::TRANSFORM_3D,
                                    verts.len() as i32,
                                    ptr::null_mut(),
                                    verts.as_ptr() as *const c_void,
                                );
                                let dt = b.real_tri_count();
                                t_bsp_dma_tris += dt;
                                triangles_drawn += dt;
                            }
                        }
                    }

                    sys::sceGuTexOffset(0.0, 0.0);
                    let t_ft_0 = sys::sceKernelGetSystemTimeLow();
                    us_bsp = elapsed_us(t_bsp_0, t_ft_0);
                    // Outdoor distant terrain tiles (active on Halo `a30` & `b30`)
                    if let Some((fhdr, far_tiles)) = pack_far_tiles(bytes, hdr) {
                        let (sw_out, sw_in) = if b30_ext_cin {
                            // Wide Silent Cartographer island flyover: keep ENTIRE visible island face (up to 240 wu) at crisp full BSP!
                            (240.0f32, 215.0f32)
                        } else if b30_bay_cin {
                            // Echo 419 beach approach: full crisp beach/arch/cliffs out to 72 wu while distant back-island uses far_tiles!
                            (72.0f32, 60.0f32)
                        } else if active_mission_id == pack_format::campaign::BLOOD_GULCH_MISSION_ID {
                            (78.0f32, 66.0f32)
                        } else if active_mission_id == 3 {
                            (76.0f32, 64.0f32)
                        } else if active_mission_id == 1 && !hs_cam_active && !world.hs_vm.cinematic_active {
                            (82.0f32, 68.0f32)
                        } else {
                            (95.0f32, 82.0f32)
                        };
                        let mut near_tile_tris = 0u32;
                        apply_surface_preset(SurfacePreset::Opaque, sky_abgr);

                        let ft_order = &mut *(&raw mut BSP_FT_ORDER);
                        let mut ft_cnt = 0usize;
                        for (ti, tile) in far_tiles.iter().enumerate().take(256) {
                            if !frustum.intersects_aabb(tile.aabb_min, tile.aabb_max) {
                                continue;
                            }
                            let nx = cam_pos[0].clamp(tile.aabb_min[0], tile.aabb_max[0]);
                            let ny = cam_pos[1].clamp(tile.aabb_min[1], tile.aabb_max[1]);
                            let nz = cam_pos[2].clamp(tile.aabb_min[2], tile.aabb_max[2]);
                            let dx = nx - cam_pos[0];
                            let dy = ny - cam_pos[1];
                            let dz = nz - cam_pos[2];
                            let depth = psp_math::sqrtf_approx(dx * dx + dy * dy + dz * dz);
                            ft_order[ft_cnt] = (ti, depth);
                            ft_cnt += 1;
                        }
                        for i in 1..ft_cnt {
                            let key = ft_order[i];
                            let mut j = i;
                            while j > 0 && ft_order[j - 1].1 > key.1 {
                                ft_order[j] = ft_order[j - 1];
                                j -= 1;
                            }
                            ft_order[j] = key;
                        }
                        let far_list = &mut *(&raw mut BSP_FAR_LIST);
                        let mut far_list_len = 0usize;
                        let near_cmds = &mut *(&raw mut BSP_NEAR_TILE_CMDS);
                        let mut near_cmd_cnt = 0usize;
                        let is_tuned_outdoor = active_mission_id == pack_format::campaign::BLOOD_GULCH_MISSION_ID
                            || active_mission_id == 3
                            || (active_mission_id == 1 && !hs_cam_active && !world.hs_vm.cinematic_active);
                        for &(ti, depth) in &ft_order[..ft_cnt] {
                            let tile = &far_tiles[ti];
                            if tile_is_far[ti] {
                                if depth < sw_in { tile_is_far[ti] = false; }
                            } else if depth >= sw_out {
                                tile_is_far[ti] = true;
                            }

                            let over_map_cap = acc_bsp_tris + near_tile_tris > bsp_tri_budget;
                            let min_far_depth = if b30_ext_cin { 225.0 } else if b30_bay_cin { 68.0 } else if hs_cam_active { 92.0 } else if active_mission_id == pack_format::campaign::BLOOD_GULCH_MISSION_ID { 58.0 } else if active_mission_id == 3 { 58.0 } else if active_mission_id == 1 { 62.0 } else { 64.0 };
                            let force_far = depth >= min_far_depth
                                && (near_tile_tris > if b30_ext_cin { 12_000 } else if b30_bay_cin { 6_800 } else if hs_cam_active { 7_400 } else if active_mission_id == 3 { 5_800 } else { 6_600 }
                                    || over_map_cap);
                            let flat_enough_for_far = depth >= min_far_depth
                                && ((tile.aabb_max[2] - tile.aabb_min[2]) <= if is_tuned_outdoor { 16.0 } else { 10.0 }
                                    || (over_map_cap && depth >= if active_mission_id == pack_format::campaign::BLOOD_GULCH_MISSION_ID { 58.0 } else if active_mission_id == 3 { 58.0 } else if active_mission_id == 1 { 62.0 } else { 70.0 }));
                            if (tile_is_far[ti] || force_far) && tile.far_vertex_count > 0 && flat_enough_for_far {
                                if far_list_len < far_list.len() {
                                    far_list[far_list_len] = ti;
                                    far_list_len += 1;
                                }
                            } else if let Some(batches) = far_tile_near_batches(bytes, tile) {
                                for (bi, b) in batches.iter().enumerate() {
                                    near_tile_tris += b.vertex_count / 3;
                                    if near_cmd_cnt < near_cmds.len() {
                                        near_cmds[near_cmd_cnt] = (b.texture_index, ti as u16, bi as u16);
                                        near_cmd_cnt += 1;
                                    }
                                }
                            }
                        }
                        // Sort near-tile batches by `(texture_index, tile_idx)` so sand/grass/cliff textures
                        // bind ONCE per frame instead of thrashing across 30-50 terrain tiles on PSP-3000 GE!
                        {
                            let mut gap = near_cmd_cnt / 2;
                            while gap > 0 {
                                let mut i = gap;
                                while i < near_cmd_cnt {
                                    let tmp = near_cmds[i];
                                    let tmp_k = ((tmp.0 as u32) << 16) | (tmp.1 as u32);
                                    let mut j = i;
                                    while j >= gap {
                                        let prev = near_cmds[j - gap];
                                        let prev_k = ((prev.0 as u32) << 16) | (prev.1 as u32);
                                        if prev_k > tmp_k {
                                            near_cmds[j] = prev;
                                            j -= gap;
                                        } else {
                                            break;
                                        }
                                    }
                                    near_cmds[j] = tmp;
                                    i += 1;
                                }
                                gap /= 2;
                            }
                        }
                        let mut bound_ntile = u16::MAX;
                        for &(tidx, ti_u16, bi_u16) in &near_cmds[..near_cmd_cnt] {
                            let tile = &far_tiles[ti_u16 as usize];
                            let Some(batches) = far_tile_near_batches(bytes, tile) else { continue };
                            let b = &batches[bi_u16 as usize];
                            if tidx != bound_tex {
                                if (tidx as usize) < textures.len()
                                    && (tidx as usize) < MAX_CACHED_TEXTURES
                                    && !tex_pixel_ptrs[tidx as usize].is_null()
                                {
                                    let tx = &textures[tidx as usize];
                                    bind_bsp_texture(bytes, tx, tex_pixel_ptrs[tidx as usize]);
                                    texture_changes += 1;
                                } else {
                                    sys::sceGuDisable(GuState::Texture2D);
                                }
                                bound_tex = tidx;
                            }
                            if let Some(verts) = batch_vertices(bytes, b) {
                                let tile_needs_clip = near_clip::aabb_crosses_near(
                                    tile.aabb_min, tile.aabb_max, cam_pos, fwd, near_plane + 1.2,
                                );
                                if tile_needs_clip {
                                    let ct = near_clip::draw_clipped_pack_batch(
                                        verts, b.is_strip(), b.real_tri_count(), tile.center, tile.scale, &frustum.planes, 1.15f32,
                                    );
                                    t_ft_near_tris += ct;
                                    triangles_drawn += ct;
                                    bound_ntile = u16::MAX;
                                } else {
                                    if ti_u16 != bound_ntile {
                                        let m = make_ts_mat(tile.center, tile.scale);
                                        sys::sceGuSetMatrix(MatrixMode::Model, &m);
                                        bound_ntile = ti_u16;
                                    }
                                    let prim = if b.is_strip() { GuPrimitive::TriangleStrip } else { GuPrimitive::Triangles };
                                    sys::sceGuDrawArray(
                                        prim,
                                        VertexType::TEXTURE_16BIT | VertexType::COLOR_5650 | VertexType::VERTEX_16BIT | VertexType::TRANSFORM_3D,
                                        verts.len() as i32,
                                        ptr::null_mut(),
                                        verts.as_ptr() as *const c_void,
                                    );
                                    let dt = b.real_tri_count();
                                    t_ft_near_tris += dt;
                                    triangles_drawn += dt;
                                }
                            }
                        }

                        // V3 Halo CE Outdoor Terrain: PSP GE Hardware 2x Near-Field Detail-Map Pass
                        // using swizzled mipmapped PsmT8 (`349-510 Mpix/s`!) + `2 * Src * Dst` blend +
                        // `Fog(8.0, 24.0, 0x0080_8080)` for razor-sharp close/mid grass/sand/rock with zero pop!
                        let mut detail_tris_used = 0u32;
                        if is_outdoor && !hs_cam_active && !world.hs_vm.cinematic_active {
                            let mut det_state_on = false;
                            let mut bound_det_tex: u16 = u16::MAX;
                            for &(ti, depth) in &ft_order[..ft_cnt] {
                                if depth > 24.0 || detail_tris_used >= 1_800 {
                                    break;
                                }
                                let tile = &far_tiles[ti];
                                let Some(batches) = far_tile_near_batches(bytes, tile) else { continue };
                                let tile_needs_clip = near_clip::aabb_crosses_near(
                                    tile.aabb_min, tile.aabb_max, cam_pos, fwd, near_plane + 1.2,
                                );
                                let mut tile_mat_set = false;
                                for b in batches {
                                    let bti = b.texture_index as usize;
                                    if bti >= textures.len() { continue; }
                                    let base_tx = &textures[bti];
                                    let dti = base_tx.detail_tex_index as usize;
                                    if base_tx.detail_scale == 0 || dti >= textures.len() || dti >= MAX_CACHED_TEXTURES || tex_pixel_ptrs[dti].is_null() {
                                        continue;
                                    }
                                    let Some(verts) = batch_vertices(bytes, b) else { continue };
                                    let btris = b.real_tri_count();
                                    if detail_tris_used > 0 && detail_tris_used + btris > 1_950 { continue; }
                                    if !det_state_on {
                                        sys::sceGuEnable(GuState::Texture2D);
                                        sys::sceGuEnable(GuState::Blend);
                                        sys::sceGuBlendFunc(BlendOp::Add, BlendFactor::Color, BlendFactor::Color, 0, 0);
                                        sys::sceGuTexFunc(TextureEffect::Replace, TextureColorComponent::Rgb);
                                        sys::sceGuDepthFunc(DepthFunc::Equal);
                                        sys::sceGuDepthMask(1);
                                        sys::sceGuEnable(GuState::Fog);
                                        sys::sceGuFog(8.0, 24.0, 0x0080_8080);
                                        det_state_on = true;
                                    }
                                    if base_tx.detail_tex_index != bound_det_tex {
                                        let dtx = &textures[dti];
                                        bind_bsp_texture(bytes, dtx, tex_pixel_ptrs[dti]);
                                        if dtx.mip_count > 1 && dtx.mip_count != TEX_FMT_DXT1 {
                                            sys::sceGuTexLevelMode(TextureLevelMode::Auto, -1.2);
                                        }
                                        bound_det_tex = base_tx.detail_tex_index;
                                        texture_changes += 1;
                                    }
                                    let dsc = 32.0 * (base_tx.detail_scale as f32);
                                    sys::sceGuTexScale(dsc, dsc);
                                    let dt = if tile_needs_clip {
                                        tile_mat_set = false;
                                        near_clip::draw_clipped_pack_batch(
                                            verts, b.is_strip(), btris, tile.center, tile.scale, &frustum.planes, 1.15f32,
                                        )
                                    } else {
                                        if !tile_mat_set {
                                            let m = make_ts_mat(tile.center, tile.scale);
                                            sys::sceGuSetMatrix(MatrixMode::Model, &m);
                                            tile_mat_set = true;
                                        }
                                        let prim = if b.is_strip() { GuPrimitive::TriangleStrip } else { GuPrimitive::Triangles };
                                        sys::sceGuDrawArray(
                                            prim,
                                            VertexType::TEXTURE_16BIT | VertexType::COLOR_5650 | VertexType::VERTEX_16BIT | VertexType::TRANSFORM_3D,
                                            verts.len() as i32,
                                            ptr::null_mut(),
                                            verts.as_ptr() as *const c_void,
                                        );
                                        btris
                                    };
                                    detail_tris_used += dt;
                                    triangles_drawn += dt;
                                }
                            }
                            if det_state_on {
                                sys::sceGuTexFunc(TextureEffect::Modulate, TextureColorComponent::Rgba);
                                sys::sceGuTexScale(32.0, 32.0);
                                sys::sceGuDepthFunc(DepthFunc::GreaterOrEqual);
                                sys::sceGuDepthMask(0);
                                sys::sceGuDisable(GuState::Blend);
                                sys::sceGuFog(fog_start, fog_end, sky_abgr);
                            }
                        }

                        if far_list_len > 0 {
                            // Bias coarse far heightmap slightly deeper so it NEVER Z-fights with real BSP cliffs!
                            sys::sceGuDepthRange(65480, 0);
                            sys::sceGuDisable(GuState::CullFace);
                            let sheet_idx = fhdr.far_sheet_tex_index as usize;
                            if sheet_idx < textures.len() && sheet_idx < MAX_CACHED_TEXTURES && !tex_pixel_ptrs[sheet_idx].is_null() {
                                let tx = &textures[sheet_idx];
                                bind_bsp_texture(bytes, tx, tex_pixel_ptrs[sheet_idx]);
                                texture_changes += 1;
                            } else {
                                sys::sceGuDisable(GuState::Texture2D);
                                sys::sceGuColor(0xFF2E_442C);
                            }
                            for &ti in &far_list[..far_list_len] {
                                let tile = &far_tiles[ti];
                                if let Some(verts) = far_tile_far_vertices(bytes, tile) {
                                    let m = make_ts_mat(tile.center, tile.scale);
                                    sys::sceGuSetMatrix(MatrixMode::Model, &m);
                                    sys::sceGuDrawArray(
                                        GuPrimitive::Triangles,
                                        VertexType::TEXTURE_16BIT | VertexType::COLOR_5650 | VertexType::VERTEX_16BIT | VertexType::TRANSFORM_3D,
                                        verts.len() as i32,
                                        ptr::null_mut(),
                                        verts.as_ptr() as *const c_void,
                                    );
                                    let ftris = (verts.len() / 3) as u32;
                                    far_tile_triangles += ftris;
                                    triangles_drawn += ftris;
                                }
                            }
                            sys::sceGuDepthRange(65535, 0);
                            sys::sceGuColor(0xFFFF_FFFF);
                            sys::sceGuEnable(GuState::CullFace);
                        }
                    }
                    us_ft = elapsed_us(t_ft_0, sys::sceKernelGetSystemTimeLow());

                    // Pass 2: Draw Additive & AlphaBlend BSP batches (Battle Creek water, a30 river,
                    // b30 ocean & beach surf, waterfalls, windows) AFTER ALL opaque far_tiles terrain!
                    let t_bsp2_0 = sys::sceKernelGetSystemTimeLow();
                    let tris_before_bsp2 = triangles_drawn;
                    if translucent_start < cmd_count {
                        let mut t_bound_tex: u16 = u16::MAX - 1;
                        let mut t_bound_preset: u8 = 255;
                        let mut t_bound_cluster: u16 = u16::MAX;
                        sys::sceGuTexFunc(TextureEffect::Modulate, TextureColorComponent::Rgba);
                        sys::sceGuTexScale(32.0, 32.0);
                        sys::sceGuTexWrap(GuTexWrapMode::Repeat, GuTexWrapMode::Repeat);
                        for cmd in &cmds[translucent_start..cmd_count] {
                            let cl = &clusters[cmd.cluster_idx as usize];
                            let Some(batches) = cluster_batches(bytes, cl) else { continue };
                            let b = &batches[cmd.batch_idx as usize];

                            if b.preset != t_bound_preset {
                                let sp = SurfacePreset::from_u8(b.preset);
                                apply_surface_preset(sp, sky_abgr);
                                if is_outdoor && sp == SurfacePreset::AlphaBlend
                                    && active_mission_id != pack_format::campaign::HANG_EM_HIGH_MISSION_ID
                                {
                                    let t_sec = (world.tick_count as f32) * (1.0 / 30.0);
                                    if active_mission_id == pack_format::campaign::BATTLE_CREEK_MISSION_ID {
                                        let u_off = (t_sec * 0.03) % 1.0;
                                        let v_off = (t_sec * 0.18) % 1.0;
                                        sys::sceGuTexOffset(u_off, v_off);
                                    } else {
                                        let u_off = (t_sec * 0.06) % 1.0;
                                        let v_off = (t_sec * 0.04) % 1.0;
                                        sys::sceGuTexOffset(u_off, v_off);
                                    }
                                } else {
                                    sys::sceGuTexOffset(0.0, 0.0);
                                }
                                t_bound_preset = b.preset;
                            }
                            if b.texture_index != t_bound_tex {
                                if (b.texture_index as usize) < textures.len()
                                    && (b.texture_index as usize) < MAX_CACHED_TEXTURES
                                    && !tex_pixel_ptrs[b.texture_index as usize].is_null()
                                {
                                    let tx = &textures[b.texture_index as usize];
                                    bind_bsp_texture(bytes, tx, tex_pixel_ptrs[b.texture_index as usize]);
                                    texture_changes += 1;
                                } else {
                                    sys::sceGuDisable(GuState::Texture2D);
                                }
                                t_bound_tex = b.texture_index;
                            }
                            if let Some(verts) = batch_vertices(bytes, b) {
                                let is_large_cl = (cl.aabb_max[0] - cl.aabb_min[0]) > 180.0
                                    || (cl.aabb_max[1] - cl.aabb_min[1]) > 180.0;
                                let is_giant_ocean = is_large_cl && active_mission_id == 3;
                                let cl_clip_margin = if is_giant_ocean {
                                    near_plane + 18.0
                                } else if is_large_cl {
                                    near_plane + 2.4
                                } else {
                                    near_plane + 1.2
                                };
                                let cl_safe_d = if is_giant_ocean {
                                    18.0f32
                                } else if is_large_cl {
                                    2.35f32
                                } else {
                                    1.15f32
                                };
                                let is_water_shimmer = is_outdoor
                                    && b.preset == SurfacePreset::AlphaBlend as u8
                                    && active_mission_id != pack_format::campaign::HANG_EM_HIGH_MISSION_ID
                                    && active_mission_id != pack_format::campaign::BLOOD_GULCH_MISSION_ID
                                    && b.real_tri_count() <= 320;
                                if near_clip::aabb_crosses_near(cl.aabb_min, cl.aabb_max, cam_pos, fwd, cl_clip_margin) {
                                    triangles_drawn += near_clip::draw_clipped_pack_batch(
                                        verts, b.is_strip(), b.real_tri_count(), cl.center, cl.scale, &frustum.planes, cl_safe_d,
                                    );
                                    t_bound_cluster = u16::MAX;
                                } else {
                                    if cmd.cluster_idx != t_bound_cluster {
                                        let m = make_ts_mat(cl.center, cl.scale);
                                        sys::sceGuSetMatrix(MatrixMode::Model, &m);
                                        t_bound_cluster = cmd.cluster_idx;
                                    }
                                    let prim = if b.is_strip() { GuPrimitive::TriangleStrip } else { GuPrimitive::Triangles };
                                    sys::sceGuDrawArray(
                                        prim,
                                        VertexType::TEXTURE_16BIT
                                            | VertexType::COLOR_5650
                                            | VertexType::VERTEX_16BIT
                                            | VertexType::TRANSFORM_3D,
                                        verts.len() as i32,
                                        ptr::null_mut(),
                                        verts.as_ptr() as *const c_void,
                                    );
                                    triangles_drawn += b.real_tri_count();
                                    // V6B-1: Dual-layer counter-scrolling sunlit specular water shimmer!
                                    if is_water_shimmer {
                                        let t_sec = (world.tick_count as f32) * (1.0 / 30.0);
                                        let (base_u, base_v) = if active_mission_id == pack_format::campaign::BATTLE_CREEK_MISSION_ID {
                                            ((t_sec * 0.03) % 1.0, (t_sec * 0.18) % 1.0)
                                        } else {
                                            ((t_sec * 0.06) % 1.0, (t_sec * 0.04) % 1.0)
                                        };
                                        let sh_u = (1.37 - base_u * 0.78) % 1.0;
                                        let sh_v = (base_v * 1.32 + 0.23) % 1.0;
                                        sys::sceGuTexScale(46.0, 46.0);
                                        sys::sceGuTexOffset(sh_u, sh_v);
                                        sys::sceGuBlendFunc(BlendOp::Add, BlendFactor::Fix, BlendFactor::Fix, 0x002C_343A, 0x00FF_FFFF);
                                        sys::sceGuDrawArray(
                                            prim,
                                            VertexType::TEXTURE_16BIT
                                                | VertexType::COLOR_5650
                                                | VertexType::VERTEX_16BIT
                                                | VertexType::TRANSFORM_3D,
                                            verts.len() as i32,
                                            ptr::null_mut(),
                                            verts.as_ptr() as *const c_void,
                                        );
                                        triangles_drawn += b.real_tri_count();
                                        sys::sceGuTexScale(32.0, 32.0);
                                        sys::sceGuTexOffset(base_u, base_v);
                                        sys::sceGuBlendFunc(BlendOp::Add, BlendFactor::SrcAlpha, BlendFactor::OneMinusSrcAlpha, 0, 0);
                                    }
                                }
                            }
                        }
                        sys::sceGuTexOffset(0.0, 0.0);
                        apply_surface_preset(SurfacePreset::Opaque, sky_abgr);
                    }
                    us_bsp2 = elapsed_us(t_bsp2_0, sys::sceKernelGetSystemTimeLow());
                    t_bsp2_tris = triangles_drawn.saturating_sub(tris_before_bsp2);

                    // V3 Swizzled Mipmapped PsmT8 2x Hardware Detail Pass on nearby BSP clusters:
                    //   - Blood Gulch / Battle Creek (no far_tiles): 24 wu terrain + cliff + base detail
                    //   - b30 / a30 (far_tiles present): 18 wu Forerunner towers, arches & cliff tunnels
                    //   - a10 / Hang 'Em High / b30 underground (indoor): 14 wu brushed metal ship decks & walls
                    if !hs_cam_active && !world.hs_vm.cinematic_active && !in_space_cutscene {
                        let has_ft = pack_far_tiles(bytes, hdr).is_some();
                        let (det_max, det_start, det_cap) = if is_outdoor && !has_ft {
                            (24.0f32, 8.0f32, 1_800u32)
                        } else if is_outdoor {
                            (18.0f32, 6.0f32, 1_100u32)
                        } else {
                            (14.0f32, 4.5f32, 1_100u32)
                        };
                        let det_max_sq = det_max * det_max;
                        let mut det_state_on = false;
                        let mut bound_det_tex: u16 = u16::MAX;
                        let mut cl_det_tris = 0u32;
                        for &(ci, dist_sq) in &vis_pairs[..vis_count] {
                            if dist_sq > det_max_sq || cl_det_tris >= det_cap {
                                break;
                            }
                            let cl = &clusters[ci];
                            let Some(batches) = cluster_batches(bytes, cl) else { continue };
                            let cl_clip = near_clip::aabb_crosses_near(cl.aabb_min, cl.aabb_max, cam_pos, fwd, near_plane + 1.2);
                            let mut mat_set = false;
                            for b in batches {
                                if b.preset != SurfacePreset::Opaque as u8 { continue; }
                                let bti = b.texture_index as usize;
                                if bti >= textures.len() { continue; }
                                let base_tx = &textures[bti];
                                let dti = base_tx.detail_tex_index as usize;
                                if base_tx.detail_scale == 0 || dti >= textures.len() || dti >= MAX_CACHED_TEXTURES || tex_pixel_ptrs[dti].is_null() {
                                    continue;
                                }
                                let Some(verts) = batch_vertices(bytes, b) else { continue };
                                let btris = b.real_tri_count();
                                if cl_det_tris > 0 && cl_det_tris + btris > det_cap + 150 { continue; }
                                if !det_state_on {
                                    sys::sceGuEnable(GuState::Texture2D);
                                    sys::sceGuEnable(GuState::Blend);
                                    sys::sceGuBlendFunc(BlendOp::Add, BlendFactor::Color, BlendFactor::Color, 0, 0);
                                    sys::sceGuTexFunc(TextureEffect::Replace, TextureColorComponent::Rgb);
                                    sys::sceGuDepthFunc(DepthFunc::Equal);
                                    sys::sceGuDepthMask(1);
                                    sys::sceGuEnable(GuState::Fog);
                                    sys::sceGuFog(det_start, det_max, 0x0080_8080);
                                    det_state_on = true;
                                }
                                if base_tx.detail_tex_index != bound_det_tex {
                                    let dtx = &textures[dti];
                                    bind_bsp_texture(bytes, dtx, tex_pixel_ptrs[dti]);
                                    if dtx.mip_count > 1 && dtx.mip_count != TEX_FMT_DXT1 {
                                        sys::sceGuTexLevelMode(TextureLevelMode::Auto, -1.2);
                                    }
                                    bound_det_tex = base_tx.detail_tex_index;
                                    texture_changes += 1;
                                }
                                let dsc = 32.0 * (base_tx.detail_scale as f32);
                                sys::sceGuTexScale(dsc, dsc);
                                let dt = if cl_clip {
                                    mat_set = false;
                                    near_clip::draw_clipped_pack_batch(
                                        verts, b.is_strip(), btris, cl.center, cl.scale, &frustum.planes, 1.15f32,
                                    )
                                } else {
                                    if !mat_set {
                                        let m = make_ts_mat(cl.center, cl.scale);
                                        sys::sceGuSetMatrix(MatrixMode::Model, &m);
                                        mat_set = true;
                                    }
                                    let prim = if b.is_strip() { GuPrimitive::TriangleStrip } else { GuPrimitive::Triangles };
                                    sys::sceGuDrawArray(
                                        prim,
                                        VertexType::TEXTURE_16BIT | VertexType::COLOR_5650 | VertexType::VERTEX_16BIT | VertexType::TRANSFORM_3D,
                                        verts.len() as i32,
                                        ptr::null_mut(),
                                        verts.as_ptr() as *const c_void,
                                    );
                                    btris
                                };
                                cl_det_tris += dt;
                                triangles_drawn += dt;
                            }
                        }
                        if det_state_on {
                            sys::sceGuTexFunc(TextureEffect::Modulate, TextureColorComponent::Rgba);
                            sys::sceGuTexScale(32.0, 32.0);
                            sys::sceGuDepthFunc(DepthFunc::GreaterOrEqual);
                            sys::sceGuDepthMask(0);
                            sys::sceGuDisable(GuState::Blend);
                            if disable_cutscene_fog {
                                sys::sceGuDisable(GuState::Fog);
                            } else {
                                sys::sceGuFog(fog_start, fog_end, sky_abgr);
                            }
                        }
                    }

                    apply_surface_preset(SurfacePreset::Opaque, sky_abgr);
                    sys::sceGuTexScale(1.0, 1.0);
                }
            }

            // Tier 3: Collect up to 4 dynamic point lights (prioritizing combat impact: muzzle flash,
            // explosions, plasma/needle/grenade projectiles, enemy fire, then subtle flashlight bounce!)
            let mut dyn_lights = [prop_renderer::DynLight { pos: [0.0; 3], radius: 0.0, color: [0.0; 3] }; 4];
            let mut dyn_light_cnt = 0usize;
            if player.fire_anim_ticks > 0 {
                let wk = player.weapons[player.active_weapon as usize].kind;
                let (col, rad) = match wk {
                    WeaponKind::PlasmaRifle => ([0.22, 0.78, 1.00], 8.5),
                    WeaponKind::PlasmaPistol => ([0.24, 0.96, 0.38], 8.0),
                    WeaponKind::Needler => ([0.95, 0.30, 1.00], 7.5),
                    WeaponKind::RocketLauncher => ([1.00, 0.58, 0.16], 12.0),
                    WeaponKind::Shotgun => ([1.00, 0.72, 0.28], 10.5),
                    _ => ([1.00, 0.68, 0.24], 8.5),
                };
                dyn_lights[dyn_light_cnt] = prop_renderer::DynLight {
                    pos: [cam_pos[0] + fwd[0] * 0.65, cam_pos[1] + fwd[1] * 0.65, cam_pos[2] + fwd[2] * 0.65],
                    radius: rad,
                    color: col,
                };
                dyn_light_cnt += 1;
            }
            // Bright emissive explosions & fiery blast particles get top priority for dramatic flash!
            for pt in &world.particles {
                if dyn_light_cnt >= 4 { break; }
                if pt.active && pt.size >= 0.15 {
                    let a = (pt.color_abgr >> 24) & 0xFF;
                    if a >= 0xE0 {
                        let r = (pt.color_abgr & 0xFF) as u16;
                        let g = ((pt.color_abgr >> 8) & 0xFF) as u16;
                        let b = ((pt.color_abgr >> 16) & 0xFF) as u16;
                        let hi = r.max(g).max(b);
                        let lo = r.min(g).min(b);
                        if hi >= 0xC0 && hi.saturating_sub(lo) >= 0x58 {
                            dyn_lights[dyn_light_cnt] = prop_renderer::DynLight {
                                pos: pt.pos,
                                radius: 11.5,
                                color: [
                                    (r as f32 / 255.0).min(1.0),
                                    (g as f32 / 255.0).min(1.0),
                                    (b as f32 / 255.0).min(1.0),
                                ],
                            };
                            dyn_light_cnt += 1;
                        }
                    }
                }
            }
            // Flying glowing projectiles: Rockets, Fuel Rods, Plasma Bolts, Sticky Plasma Grenades & Needles!
            for pr in &world.projectiles {
                if dyn_light_cnt >= 4 { break; }
                if pr.active
                    && matches!(
                        pr.kind,
                        halo_sim::ProjectileKind::PlasmaBolt
                            | halo_sim::ProjectileKind::OverchargedPlasma
                            | halo_sim::ProjectileKind::PlasmaGrenade
                            | halo_sim::ProjectileKind::Needle
                            | halo_sim::ProjectileKind::FuelRod
                            | halo_sim::ProjectileKind::Rocket
                    )
                {
                    let (rad, col_rgb) = match pr.kind {
                        halo_sim::ProjectileKind::Rocket => (12.0, [1.00, 0.60, 0.18]),
                        halo_sim::ProjectileKind::FuelRod => (10.5, [0.24, 1.00, 0.32]),
                        halo_sim::ProjectileKind::OverchargedPlasma => (8.5, [0.26, 1.00, 0.42]),
                        halo_sim::ProjectileKind::PlasmaGrenade => (6.8, [0.20, 0.82, 1.00]),
                        halo_sim::ProjectileKind::Needle => (4.8, [0.95, 0.28, 1.00]),
                        _ => (7.5, [0.22, 0.74, 1.00]),
                    };
                    dyn_lights[dyn_light_cnt] = prop_renderer::DynLight {
                        pos: pr.pos,
                        radius: rad,
                        color: col_rgb,
                    };
                    dyn_light_cnt += 1;
                }
            }
            // Dynamic muzzle point light for firing remote Spartans & nearby NPCs!
            for (bi, b) in world.bipeds.iter().enumerate() {
                if dyn_light_cnt >= 4 { break; }
                if bi == world.player_index || !b.active || b.health <= 0.0 || b.fire_anim_ticks < 4 {
                    continue;
                }
                let bpos = duel_overrides
                    .as_ref()
                    .and_then(|o| o.remote(bi))
                    .map_or(b.pos, |r| r.pos);
                let byaw = duel_overrides
                    .as_ref()
                    .and_then(|o| o.remote(bi))
                    .map_or(b.yaw, |r| r.yaw);
                let (sy, cy) = halo_sim::sim_sin_cos(byaw);
                let wkind = if pack_format::campaign::MpMatchConfig::is_mp_mission(world.script_vm.mission_id) {
                    b.weapons[(b.active_weapon as usize).min(1)].kind as u8
                } else {
                    world.ai[bi].weapon_kind
                };
                let (col, rad) = match wkind {
                    2 => ([0.22, 0.76, 1.00], 8.0),
                    3 => ([0.24, 0.94, 0.38], 7.5),
                    5 => ([0.95, 0.30, 1.00], 7.0),
                    6 => ([1.00, 0.58, 0.16], 11.5),
                    _ => ([1.00, 0.66, 0.22], 8.0),
                };
                dyn_lights[dyn_light_cnt] = prop_renderer::DynLight {
                    pos: [bpos[0] + cy * 0.48, bpos[1] + sy * 0.48, bpos[2] + 0.50],
                    radius: rad,
                    color: col,
                };
                dyn_light_cnt += 1;
            }
            // Subtle, diffused helmet flashlight bounce (placed after combat lights so explosions/plasma always pop!)
            if player.flashlight && dyn_light_cnt < 4 {
                let spark_night = active_mission_id == pack_format::campaign::FIREFIGHT_SPARK_MISSION_ID;
                let fwd_off = if spark_night { 4.2 } else { 2.8 };
                dyn_lights[dyn_light_cnt] = prop_renderer::DynLight {
                    pos: [cam_pos[0] + fwd[0] * fwd_off, cam_pos[1] + fwd[1] * fwd_off, cam_pos[2] + fwd[2] * fwd_off],
                    radius: if spark_night { 13.5 } else { 8.0 },
                    color: if spark_night { [0.54, 0.58, 0.64] } else { [0.30, 0.34, 0.38] },
                };
                dyn_light_cnt += 1;
            }
            let active_dyn_lights = &dyn_lights[..dyn_light_cnt];

            // Per-mission Halo CE key-light direction, sun tint, specular & sky/bounce rim fill
            // (shared by V5 3P hardware-lit characters/vehicles, V4 outdoor sun flare & V1 FP weapons!)
            let (sun_dir_world, sun_base, spec_base, rim_base, amb_floor) = if active_mission_id == pack_format::campaign::FIREFIGHT_SPARK_MISSION_ID {
                // Retail 343 Guilty Spark (`ff_spark`): dim cool twilight moonlight — dark enough that your
                // helmet flashlight genuinely illuminates boulders, foliage & Flood in the gloom!
                ([0.26, -0.34, 0.903], [0.30, 0.34, 0.44], [0.36, 0.40, 0.52], [0.16, 0.18, 0.28], 0.14)
            } else if !is_outdoor {
                if active_mission_id == pack_format::campaign::HANG_EM_HIGH_MISSION_ID {
                    // Hang 'Em High: moody violet-slate Forerunner overhead lighting
                    ([0.22, -0.30, 0.928], [0.76, 0.74, 0.88], [0.85, 0.84, 0.96], [0.24, 0.24, 0.34], 0.34)
                } else if active_mission_id == pack_format::campaign::CHILL_OUT_MISSION_ID {
                    // Chill Out: iconic purple-lavender Covenant interior uplighting + crisp silver-pink highlights
                    ([0.20, -0.26, 0.945], [0.84, 0.74, 0.92], [0.94, 0.86, 1.00], [0.30, 0.22, 0.36], 0.36)
                } else if active_mission_id == pack_format::campaign::WIZARD_MISSION_ID {
                    // Wizard: warm Forerunner sandstone oculus daylight + cool shadow bounce
                    ([0.24, -0.22, 0.945], [0.92, 0.88, 0.80], [0.98, 0.95, 0.88], [0.24, 0.26, 0.34], 0.36)
                } else if active_mission_id == pack_format::campaign::DAMNATION_MISSION_ID {
                    // Damnation: moody Covenant hydro-processing teal-indigo interior lighting
                    ([0.22, -0.28, 0.934], [0.76, 0.82, 0.96], [0.88, 0.94, 1.00], [0.22, 0.28, 0.38], 0.35)
                } else {
                    // Pillar of Autumn (`a10`) / b30 underground Forerunner interiors: crisp overhead ceiling lamps
                    ([0.18, -0.25, 0.951], [0.80, 0.84, 0.90], [0.90, 0.94, 1.00], [0.24, 0.28, 0.34], 0.34)
                }
            } else if active_mission_id == 1 {
                // Halo (`a30`): dramatic golden-amber ring-world sun + cool highland sky fill
                ([0.52, -0.44, 0.732], [0.98, 0.91, 0.78], [1.00, 0.95, 0.84], [0.26, 0.32, 0.42], 0.36)
            } else if active_mission_id == 3 {
                // The Silent Cartographer (`b30`): bright tropical island sun + crisp turquoise sea sky fill
                ([0.48, -0.42, 0.770], [1.00, 0.96, 0.88], [1.00, 0.98, 0.92], [0.28, 0.34, 0.44], 0.38)
            } else if active_mission_id == pack_format::campaign::SIDEWINDER_MISSION_ID {
                // Sidewinder: crisp alpine glacier sun + cool ice-blue snow bounce rim fill
                ([0.42, -0.46, 0.782], [0.92, 0.96, 1.00], [0.96, 0.98, 1.00], [0.28, 0.36, 0.48], 0.40)
            } else {
                // Blood Gulch / Battle Creek: clear high canyon daylight
                ([0.44, -0.48, 0.759], [0.98, 0.94, 0.86], [1.00, 0.97, 0.90], [0.28, 0.32, 0.40], 0.38)
            };
            let world_light_env = models::WorldLightEnv {
                sun_dir_world,
                sun_rgb: sun_base,
                spec_rgb: spec_base,
                rim_rgb: rim_base,
                ambient_rgb: [
                    (amb_floor + 0.14f32).min(0.60),
                    (amb_floor + 0.14f32).min(0.60),
                    (amb_floor + 0.16f32).min(0.64),
                ],
            };

            sys::sceGuTexFilter(TextureFilter::Linear, TextureFilter::Linear);

            // --- 2b. Phase 3: 20 Animated Enemies, Blob Shadows, Projectiles & Particles ---
            // Retail Halo CE b30: while seated inside Echo 419 (`player_in_cryotube && !hs_cam_active`),
            // render armored Marines riding across from Chief in the troop bay + his FP Assault Rifle!
            persist::begin_frame(cam_pos, streamer.active_bsp as u8);
            let show_pelican_fp = active_mission_id == 3 && world.hs_vm.player_in_cryotube && !hs_cam_active;
            let t_obj_0 = sys::sceKernelGetSystemTimeLow();
            if show_pelican_fp || !(hs_cam_active || world.hs_vm.cinematic_active) {
                let focal_px = 272.0f32 / (2.0f32 * half_tan_y.max(0.05));
                let (obj_tris, drawn_enemies, _unmodeled_proj) = shared_assets.draw_world_objects(
                    world,
                    &frustum.planes,
                    cam_pos,
                    fwd,
                    near_plane,
                    fog_end,
                    focal_px,
                    right,
                    cam_up,
                    sky_abgr,
                    &world_light_env,
                    active_dyn_lights,
                    duel_overrides.as_ref(),
                    &mut texture_changes,
                );
                t_obj_tris = obj_tris;
                triangles_drawn += obj_tris;
                drawn_enemies_frame = drawn_enemies;
                let t_hw_0 = sys::sceKernelGetSystemTimeLow();
                let hw_t = prop_renderer::draw_held_weapons(
                    models::held_weapons(),
                    cam_pos,
                    right,
                    cam_up,
                    world.tick_count,
                    fog_end,
                    sky_abgr,
                    &mut texture_changes,
                );
                us_hw = elapsed_us(t_hw_0, sys::sceKernelGetSystemTimeLow());
                t_hw_tris = hw_t;
                t_obj_tris += hw_t;
                triangles_drawn += hw_t;
            }
            let t_prop_0 = sys::sceKernelGetSystemTimeLow();
            us_obj = elapsed_us(t_obj_0, t_prop_0).saturating_sub(us_hw);

            // --- 2c. Phase 10D: Placed Map Objects (Scenery, Cutscene Characters, Doors, Cryo Tubes, Trees, Pickups) ---
            {
                let in_cin = hs_cam_active || world.hs_vm.cinematic_active;
                let focal_px = 272.0f32 / (2.0f32 * half_tan_y.max(0.05));
                // Fixed world-object triangle cap (independent of map chunk count -> zero map-driven popping!).
                let prop_budget: u32 = if !is_outdoor {
                    24_000u32
                } else if active_mission_id == pack_format::campaign::BLOOD_GULCH_MISSION_ID {
                    6_800u32
                } else if active_mission_id == pack_format::campaign::SIDEWINDER_MISSION_ID {
                    7_000u32
                } else if active_mission_id == pack_format::campaign::BATTLE_CREEK_MISSION_ID {
                    7_000u32
                } else if active_mission_id == 3 && in_cin {
                    if hs_cam_active { 10_800u32 } else { 9_200u32 }
                } else if in_cin {
                    11_000u32
                } else if active_mission_id == 3 {
                    7_200u32
                } else if active_mission_id == 1 {
                    8_800u32
                } else {
                    9_200u32
                };
                let vis_mask_opt = if b30_vis_mask_valid { Some(&b30_vis_mask) } else { None };
                let p_tris = prop_renderer::draw_world_props(
                    world,
                    active_pack,
                    vis_mask_opt,
                    script_loader::loaded_script_bytes(),
                    &frustum.planes,
                    cam_pos,
                    fog_end,
                    focal_px,
                    active_mission_id != 0,
                    sky_abgr,
                    active_dyn_lights,
                    prop_budget,
                    &mut texture_changes,
                );
                t_prop_tris = p_tris;
                triangles_drawn += p_tris;
            }
            let t_fp_0 = sys::sceKernelGetSystemTimeLow();
            us_prop = elapsed_us(t_prop_0, t_fp_0);

            // 343 Guilty Spark (`ff_spark`): swamp gloom comes from dense hardware fog + moonlit lightmap
            // (no black fullscreen veil so near-field mud, bark, foliage & Flood details stay crisp!).

            // Dynamic lighting (muzzle flashes, plasma bolts, explosions, helmet flashlight) is applied
            // cleanly via true 3D hardware GE lights on enemies, vehicles, props, trees, rocks & FP weapons —
            // zero flat projected ground/wall quad stickers that clip uneven terrain or water!

            if active_mission_id == pack_format::campaign::FIREFIGHT_SPARK_MISSION_ID
                && !hs_cam_active
                && !world.hs_vm.cinematic_active
                && !in_death_cam
            {
                let right = [
                    fwd[1] * cam_up[2] - fwd[2] * cam_up[1],
                    fwd[2] * cam_up[0] - fwd[0] * cam_up[2],
                    fwd[0] * cam_up[1] - fwd[1] * cam_up[0],
                ];
                let rlen = psp_math::sqrtf_approx(right[0] * right[0] + right[1] * right[1] + right[2] * right[2]).max(1e-4);
                let r_unit = [right[0] / rlen, right[1] / rlen, right[2] / rlen];
                triangles_drawn += models::draw_swamp_atmosphere(
                    cam_pos,
                    fwd,
                    r_unit,
                    cam_up,
                    player.flashlight,
                    frame_idx,
                    sky_abgr,
                );
            }

            // Wave 3: 3D CTF Flags + Base Halos & 3D King of the Hill Perimeter Ring
            if pack_format::campaign::MpMatchConfig::is_mp_mission(world.script_vm.mission_id)
                && world.mp_config.mode.is_objective()
            {
                triangles_drawn += models::draw_mp_objectives_3d(world);
            }
            // Immersion-first Firefight: physical containment bounds remain enforced with the
            // HUD "CONTAINMENT ZONE - RETURN TO FORT" warning, with zero visual barrier walls!

            // V4 Outdoor Halo CE Sun Corona & 3-Ghost Lens Flare (1 occlusion raycast, 1 additive 2D GE call!)
            if is_outdoor && !hs_cam_active && !world.hs_vm.cinematic_active && !world.hs_vm.player_in_cryotube && cam_pos[2] > -2.0 {
                let sun_dot = sun_dir_world[0] * fwd[0] + sun_dir_world[1] * fwd[1] + sun_dir_world[2] * fwd[2];
                let sun_unoccluded = sun_dot > 0.32
                    && (col_world.tris.is_empty()
                        || raycast_world(cam_pos, sun_dir_world, 120.0, col_world).is_none());
                triangles_drawn += models::draw_outdoor_sun_flare(
                    sun_dir_world,
                    right,
                    cam_up,
                    fwd,
                    half_tan_y,
                    sun_base,
                    sun_unoccluded,
                );
            }

            // --- 3. Step 2.7: Real Cooked Xbox First-Person Weapon Model (with 4-light GE hardware lighting!) ---
            sys::sceGuClear(ClearBuffer::DEPTH_BUFFER_BIT);
            let tris_before_fp = triangles_drawn;
            if trailer_hide_hud || (!show_pelican_fp && (player.scoped || player.zoom_level > 0 || player_in_veh.is_some() || hs_cam_active || world.hs_vm.cinematic_active || in_death_cam || world.hs_vm.player_in_cryotube)) {
                // 3rd-person vehicle camera: FP weapon hidden
            } else {
                static mut FP_LM_SMOOTH: [f32; 3] = [0.75, 0.75, 0.78];
                if let Some(lm) = fp_lm_sample {
                    for c in 0..3 {
                        FP_LM_SMOOTH[c] += (lm[c] - FP_LM_SMOOTH[c]) * 0.14;
                    }
                }
                let lm = FP_LM_SMOOTH;
                // Scale key light & ambient smoothly by local BSP room brightness (never crushed dark!)
                let lm_lum = (lm[0] * 0.30 + lm[1] * 0.59 + lm[2] * 0.11).clamp(0.28, 1.0);
                let key_scale = (0.58 + 0.52 * lm_lum).min(1.05);
                let fp_light_env = fp_renderer::FpLightEnv {
                    sun_dir_world,
                    cam_pos,
                    cam_right: right,
                    cam_up,
                    cam_fwd: fwd,
                    ambient_rgb: [
                        (amb_floor + lm[0] * 0.30).clamp(0.26, 0.62),
                        (amb_floor + lm[1] * 0.30).clamp(0.26, 0.62),
                        (amb_floor + lm[2] * 0.32).clamp(0.28, 0.66),
                    ],
                    sun_rgb: [
                        (sun_base[0] * key_scale).min(1.0),
                        (sun_base[1] * key_scale).min(1.0),
                        (sun_base[2] * key_scale).min(1.0),
                    ],
                    spec_rgb: [
                        (spec_base[0] * key_scale).min(1.0),
                        (spec_base[1] * key_scale).min(1.0),
                        (spec_base[2] * key_scale).min(1.0),
                    ],
                    rim_rgb: rim_base,
                };
                if let Some(w_tris) = fp_renderer::draw_fp_weapon_rig(
                    world,
                    &fp_light_env,
                    active_dyn_lights,
                    &mut texture_changes,
                ) {
                    triangles_drawn += w_tris;
                } else if world.mp_objective.is_carrying_ball(world.player_index) {
                    triangles_drawn += models::draw_fp_ball_viewmodel(world.tick_count, player.melee_cooldown);
                } else if let Some(carried_ft) = world.mp_objective.is_carrying_flag(world.player_index) {
                    triangles_drawn += models::draw_fp_flag_viewmodel(carried_ft, world.tick_count, player.melee_cooldown);
                } else if let Some(w_tris) = shared_assets.draw_fp_weapon(&player, &mut texture_changes) {
                    triangles_drawn += w_tris;
                } else {
                    sys::sceGuDisable(GuState::Fog);
                    sys::sceGuDisable(GuState::Texture2D);
                    sys::sceGumMatrixMode(MatrixMode::View);
                    sys::sceGumLoadIdentity();
                    sys::sceGumMatrixMode(MatrixMode::Model);
                    sys::sceGumLoadIdentity();
                    let recoil = if player.fire_cooldown > 0 { 0.04 } else { 0.0 };
                    let reload_dip = if player.reload_timer > 0 { -0.14 } else { 0.0 };
                    let w_scale = match player.weapons[player.active_weapon as usize].kind {
                        WeaponKind::Pistol | WeaponKind::PlasmaPistol => ScePspFVector3 { x: 0.65, y: 0.75, z: 0.55 },
                        _ => ScePspFVector3 { x: 1.0, y: 1.0, z: 1.0 },
                    };
                    let w_pos = ScePspFVector3 { x: 0.22, y: -0.20 + reload_dip, z: -0.15 + recoil };
                    sys::sceGumTranslate(&w_pos);
                    sys::sceGumScale(&w_scale);
                    sys::sceGumDrawArray(
                        GuPrimitive::Triangles,
                        VertexType::COLOR_8888 | VertexType::VERTEX_32BITF | VertexType::TRANSFORM_3D,
                        FP_WEAPON_VERTS.len() as i32,
                        ptr::null_mut(),
                        FP_WEAPON_VERTS.as_ptr() as *const c_void,
                    );
                    triangles_drawn += (FP_WEAPON_VERTS.len() / 3) as u32;
                }
            }
            t_fp_tris = triangles_drawn - tris_before_fp;
            us_fp = elapsed_us(t_fp_0, sys::sceKernelGetSystemTimeLow());
        }

        // --- 4. Step 2.10: Minimal GE Sprite HUD + Debug Sync Check ---
        let hud_drawn = if menu.is_open() || trailer_hide_hud {
            hud::HudDrawnState {
                mag_ammo: world.player().weapons[world.player().active_weapon as usize].mag_ammo,
                reserve_ammo: world.player().weapons[world.player().active_weapon as usize].reserve_ammo,
                grenades: world.player().grenades,
                health_int: world.player().health as i32,
                shield_int: world.player().shield as i32,
            }
        } else {
            let nav_target = if world.firefight.active {
                world.firefight_straggler_target()
            } else if world.hs_vm.loaded {
                if world.hs_vm.nav_active { Some(world.hs_vm.nav_pos) } else { None }
            } else if !shared_ptr.is_null() {
                let sh_bytes = core::slice::from_raw_parts(shared_ptr, shared_len);
                parse_shared_header(sh_bytes)
                    .and_then(|sh_hdr| shared_scripts(sh_bytes, sh_hdr))
                    .and_then(|(triggers, _cams, switches, _rules)| {
                        switches
                            .iter()
                            .find(|sw| sw.from_bsp == streamer.active_bsp)
                            .and_then(|sw| triggers.get(sw.trigger_index as usize))
                            .map(|tv| [
                                tv.pos[0] + (tv.extents[0] * 0.5) * tv.forward[0],
                                tv.pos[1] + (tv.extents[0] * 0.5) * tv.forward[1],
                                tv.pos[2] + 0.6,
                            ])
                    })
            } else {
                None
            };
            let hover_world_pos = if world.reticle_hover_alpha > 0.02
                && (world.reticle_hover_biped_idx as usize) < halo_sim::MAX_BIPEDS
            {
                let hi = world.reticle_hover_biped_idx as usize;
                let hb = &world.bipeds[hi];
                if hb.active {
                    let hpos = duel_overrides
                        .as_ref()
                        .and_then(|o| o.remote(hi))
                        .map_or(hb.pos, |r| r.pos);
                    let (_, z_max, _, _, _, _) = hb.hit_capsule();
                    Some([hpos[0], hpos[1], hpos[2] + z_max + 0.16])
                } else {
                    None
                }
            } else {
                None
            };
            let hud_ctx = hud::HudViewContext {
                cam_pos,
                fwd,
                right,
                up: cam_up,
                half_tan_y,
                nav_target,
                hover_world_pos,
            };
            hud::set_warmup_hud(warmup_hud_snapshot(
                &duel_session,
                world,
                menu.lobby().and_then(|r| r.arena_roster()),
            ));
            hud::draw_hud(world, &hud_ctx)
        };
        if !menu.is_open() && !trailer_hide_hud {
            if let mp_session::DuelSession::Playing { duel, ticket, .. } = &duel_session {
                hud::draw_duel_overlay(
                    duel.phase(),
                    duel.connection_slow(now_ms),
                    ticket.seat,
                    duel.is_arena(),
                    duel.local_seat(),
                );
            } else if local_mp_countdown_ticks > 0 {
                hud::draw_local_countdown_overlay(
                    local_mp_countdown_ticks,
                    &menu.profile,
                    world,
                );
            }
        }
        let sb_hold_req = if online_ff && active_mission_id == pack_format::campaign::FIREFIGHT_SPARK_MISSION_ID {
            18u16
        } else {
            halo_sim::controls::HOLD_TICKS as u16
        };
        if !menu.is_open() && select_hold_ticks >= sb_hold_req && world.mp_winner < 0 {
            hud::draw_mp_scoreboard(world);
        }
        if menu.is_open() {
            if let Some(mid) = queued_launch {
                menu_ui::draw_loading(mid, menu.selected_difficulty);
            } else if menu.screen == MenuScreen::Scoreboard {
                hud::draw_mp_scoreboard(world);
            } else {
                menu_ui::draw_menu(
                    &menu,
                    &controls_cfg,
                    world.script_vm.mission_ticks,
                    frame_idx,
                    if !world.hs_vm.objective_str().is_empty() { world.hs_vm.objective_str() } else { world.script_vm.current_objective_text() },
                );
                if menu.screen == MenuScreen::PlayerProfile && menu.profile_page != halo_menu::ProfilePage::Stats {
                    use halo_menu::ProfileField::*;
                    let field = menu.profile_page.fields()[menu.cursor];
                    profile_preview_ticks = profile_preview_ticks.wrapping_add(1);
                    let prev_yaw = 0.35 + (profile_preview_ticks as f32) * 0.024;
                    let prev_phase = (profile_preview_ticks as f32) * (1.0 / 30.0);
                    triangles_drawn += shared_assets.draw_profile_spartan_preview(
                        menu.profile.ffa_color,
                        menu.profile.helmet,
                        menu.profile.visor_color,
                        menu.profile.armor,
                        matches!(field, Helmet | Visor | LeftPad | RightPad | Chest | Secondary | Detail),
                        match field {
                            LeftPad => -0.86,
                            RightPad => 0.86,
                            Chest if menu.profile.armor.chest == 8 => 2.65,
                            Helmet | Visor | Chest | Secondary | Detail => 0.32,
                            _ => prev_yaw,
                        },
                        prev_phase,
                        &mut texture_changes,
                    );
                }
            }
        }
        let sim_w = player.weapons[player.active_weapon as usize];
        if hud_drawn.mag_ammo != sim_w.mag_ammo
            || hud_drawn.reserve_ammo != sim_w.reserve_ammo
            || hud_drawn.grenades != player.grenades
            || hud_drawn.health_int != player.health as i32
            || hud_drawn.shield_int != player.shield as i32
        {
            hud_mismatches += 1;
        }

        let t_list_end = sys::sceKernelGetSystemTimeLow();
        let cpu_list_ms = us_to_ms(elapsed_us(t_list_start, t_list_end));
        let arena_hw_kb = boot_mem.mission_arena.high_water_kb();

        let debug_overlay_on = controls_cfg.debug_overlay || show_debug_overlay;
        let fps_est = if last_vblanks > 0 { 60.0f32 / (last_vblanks as f32) } else { 30.0f32 };
        let pstats = persist::end_frame();
        if debug_overlay_on || debug_log_flag {
            let active_bipeds_cnt = world.bipeds.iter().filter(|b| b.active && b.health > 0.0).count();
            use core::fmt::Write;
            let w_short = match sim_w.kind {
                WeaponKind::AssaultRifle => "AR",
                WeaponKind::Pistol => "PI",
                WeaponKind::PlasmaRifle => "PR",
                WeaponKind::PlasmaPistol => "PP",
                WeaponKind::SniperRifle => "SN",
                WeaponKind::Needler => "ND",
                WeaponKind::RocketLauncher => "RL",
                WeaponKind::Shotgun => "SG",
            };
            if debug_overlay_on && !menu.is_open() && !trailer_hide_hud {
                let is_mp_dbg = pack_format::campaign::MpMatchConfig::is_mp_mission(active_mission_id);
                let dbg_x1 = if is_mp_dbg { 302 } else { 366 };
                draw_debug_banner_bg(102, 0, dbg_x1, 19, 0xC008_1018);
                let mut l1 = halo_prof::StackBuf::<48>::new();
                if is_mp_dbg {
                    let _ = write!(
                        l1,
                        "FPS:{:.0} C:{:.1} T:{}",
                        fps_est,
                        cpu_sim_ms + cpu_ai_ms + cpu_list_ms,
                        triangles_drawn,
                    );
                } else {
                    let _ = write!(
                        l1,
                        "FPS:{:.0} C:{:.1} L:{:.1} T:{}",
                        fps_est,
                        cpu_sim_ms + cpu_ai_ms + cpu_list_ms,
                        cpu_list_ms,
                        triangles_drawn,
                    );
                }
                font::draw_text_msx(106, 1, 0xFF60_FFFF, l1.as_str());

                let mut l2 = halo_prof::StackBuf::<48>::new();
                if is_mp_dbg {
                    let _ = write!(
                        l2,
                        "({:.0},{:.0},{:.0}) {}:{} B:{}",
                        player.pos[0],
                        player.pos[1],
                        player.pos[2],
                        w_short,
                        sim_w.mag_ammo,
                        active_bipeds_cnt
                    );
                } else {
                    let _ = write!(
                        l2,
                        "({:.0},{:.0},{:.1}) G:{} {}:{} B:{}",
                        player.pos[0],
                        player.pos[1],
                        player.pos[2],
                        player.on_ground as u8,
                        w_short,
                        sim_w.mag_ammo,
                        active_bipeds_cnt
                    );
                }
                font::draw_text_msx(106, 10, 0xFFA8_FFAA, l2.as_str());
            }

            // Only stream `debug_metrics.csv` to Memory Stick when `debug_log.flag` is present;
            // toggling the Settings FPS overlay stays 100% zero-I/O with no 64 KB flush hitches!
            if debug_log_flag {
                let active_proj_cnt = world.projectiles.iter().filter(|pr| pr.active).count();
                let mut ai_combat_cnt = 0u32;
                let mut ai_speed_sum = 0.0f32;
                let mut ai_alive_cnt = 0u32;
                let mut ai_enabled = 0u32;
                let mut ai_riders = 0u32;
                let mut ai_paused = 0u32;
                let mut ai_orders = 0u32;
                let mut ai_grounded = 0u32;
                for (bi, b) in world.bipeds.iter().enumerate() {
                    if bi != world.player_index && b.active && b.health > 0.0 {
                        ai_alive_cnt += 1;
                        ai_enabled += world.ai[bi].enabled as u32;
                        ai_riders += (b.riding_obj_name_idx >= 0) as u32;
                        ai_paused += b.braindead as u32;
                        ai_orders += (b.cmd_status >= 2) as u32;
                        ai_grounded += b.on_ground as u32;
                        ai_speed_sum += psp_math::sqrtf_approx(b.vel[0] * b.vel[0] + b.vel[1] * b.vel[1]);
                        if world.ai[bi].enabled && world.ai[bi].target_idx >= 0 {
                            ai_combat_cnt += 1;
                        }
                    }
                }
                let ai_avg_speed = if ai_alive_cnt > 0 { ai_speed_sum / (ai_alive_cnt as f32) } else { 0.0 };
                let (aud_underruns, aud_max_gap_ms, aud_restarts, _aud_mhash) = audio::take_deep_audio_stats();
                let mut csv_line = halo_prof::StackBuf::<512>::new();
                let _ = writeln!(
                    csv_line,
                    "{},{},{},{},{:.2},{:.2},{:.2},{:.2},{:.2},{},{},{:.3},{:.3},{:.3},{:.3},{:.3},{:.3},{:.3},{:.3},{:.3},{},{},{:.1},{:.1},{},{},{:.3},{:.3},{},{},{},{},{},{:.3},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{}",
                    frame_idx,
                    world.tick_count,
                    active_mission_id,
                    streamer.active_bsp,
                    fps_est,
                    cpu_sim_ms,
                    cpu_ai_ms,
                    cpu_list_ms,
                    last_ge_ms,
                    triangles_drawn,
                    texture_changes,
                    near_plane,
                    player.pos[0], player.pos[1], player.pos[2],
                    player.vel[0], player.vel[1], player.vel[2],
                    player.yaw, player.pitch,
                    player.on_ground as u8,
                    player.crouching as u8,
                    player.health, player.shield,
                    w_short,
                    sim_w.mag_ammo,
                    player.plasma_heat,
                    player.plasma_charge,
                    active_bipeds_cnt,
                    active_proj_cnt,
                    arena_hw_kb,
                    hud_mismatches,
                    ai_combat_cnt,
                    ai_avg_speed,
                    pstats.obj_pops,
                    pstats.obj_skipped,
                    pstats.lod_flickers,
                    pstats.prop_tri_overrun,
                    ai_enabled,
                    ai_riders,
                    ai_paused,
                    ai_orders,
                    ai_grounded,
                    pstats.lod_changes,
                    pstats.lod_oscillations,
                    pstats.near_lod_downgrades,
                    pstats.near_billboards,
                    aud_underruns,
                    aud_max_gap_ms,
                    aud_restarts,
                    world.hs_vm.cinematic_active as u8,
                    world.hs_vm.player_in_cryotube as u8,
                    world.hs_vm.input_enabled as u8,
                    world.wall_crossings
                );
                debug_log_push(csv_line.as_str());
                if frame_idx == 10 || frame_idx == 60 || frame_idx == 120 || frame_idx == 200 || frame_idx == 250 {
                    let pp = prop_renderer::LAST_PROP_PROF;
                    let mut pb = halo_prof::StackBuf::<448>::new();
                    let _ = writeln!(
                        pb,
                        "f={} total_list={:.2}ms | near={:.2} sky={:.2}({}t) bsp={:.2}(clip:{}t dma:{}t) bsp2={:.2}({}t) ft={:.2}(near:{}t far:{}t) obj={:.2}({}t) hw={:.2}({}t) prop={:.2}({}t) fp={:.2}({}t) | prop_detail: cull={:.2} pose={:.2} skin={:.2}({}v) clip={:.2}({}t) draw={:.2} spec={}t tex={}",
                        frame_idx, cpu_list_ms,
                        us_to_ms(us_near), us_to_ms(us_sky), t_sky_tris,
                        us_to_ms(us_bsp), t_bsp_clip_tris, t_bsp_dma_tris,
                        us_to_ms(us_bsp2), t_bsp2_tris,
                        us_to_ms(us_ft), t_ft_near_tris, far_tile_triangles,
                        us_to_ms(us_obj), t_obj_tris.saturating_sub(t_hw_tris),
                        us_to_ms(us_hw), t_hw_tris,
                        us_to_ms(us_prop), t_prop_tris,
                        us_to_ms(us_fp), t_fp_tris,
                        us_to_ms(pp[0]), us_to_ms(pp[1]), us_to_ms(pp[2]), pp[5],
                        us_to_ms(pp[3]), pp[6], us_to_ms(pp[4]), pp[7], texture_changes,
                    );
                    paths::mkdir_app("perf", 0o777);
                    let flags = if frame_idx == 10 {
                        IoOpenFlags::WR_ONLY | IoOpenFlags::CREAT | IoOpenFlags::TRUNC
                    } else {
                        IoOpenFlags::WR_ONLY | IoOpenFlags::CREAT | IoOpenFlags::APPEND
                    };
                    let fd = paths::open_app_file("perf/pass_breakdown.txt", flags, 0o777);
                    if fd.0 >= 0 {
                        sys::sceIoWrite(fd, pb.as_bytes().as_ptr() as *const c_void, pb.as_bytes().len());
                        sys::sceIoClose(fd);
                    }
                }
                if record_video && (frame_idx % 90) == 89 {
                    debug_log_flush();
                }
            }
        }

        // Finish decoupled `GuContextType::Call` list (already uncached write-through via `0x4000_0000`,
        // zero `sceKernelDcacheWritebackAll()` full-cache wipe, zero per-draw stall syscalls!).
        let list_bytes = sys::sceGuFinish();

        // Wait for PREVIOUS frame's GE rasterization + VBlank scanout (which ran 100% IN PARALLEL
        // with this frame's sim + AI + HaloScript + full display-list construction!) and swap!
        let mut vblanks: u32 = VBLANKS_PER_FRAME;
        if ge_in_flight {
            let ge_state = sys::sceGuSync(GuSyncMode::Finish, GuSyncBehavior::Wait);
            if let Some(id) = tracked { mark!("SYNC_RETURN frame={} state={}", id, ge_state as i32); }
            let ge_end_us = GE_FINISH_US.load(Ordering::Relaxed);
            last_ge_ms = us_to_ms(elapsed_us(ge_kick_us, ge_end_us));
            audio::signal_vblank_window();
            if !(test_cutscene_flag && record_video) {
                while (sys::sceDisplayGetVcount().wrapping_sub(next_vblank) as i32) < 0 {
                    sys::sceDisplayWaitVblankStart();
                }
            }
            let now_vcount = sys::sceDisplayGetVcount();
            vblanks = now_vcount.wrapping_sub(last_vcount);
            if frame_idx > 1 && vblanks >= 3 {
                _missed_frames += 1;
            }
            last_vcount = now_vcount;
            next_vblank = now_vcount.wrapping_add(VBLANKS_PER_FRAME);
            sys::sceGuSwapBuffers();
            if let Some(id) = tracked.take() { mark!("SWAPPED frame={}", id); }
            draw_fb_parity = !draw_fb_parity;
            let _ = ge_in_flight;
            ge_in_flight = false;
            let _ = ge_in_flight;
        }
        last_vblanks = vblanks;

        // Kick Frame N asynchronously via tiny Direct root list (2 GE syscalls/frame instead of ~500!)
        let root_dl = (&raw mut ROOT_DLISTS[(frame_idx & 1) as usize].0) as *mut c_void;
        ge_kick_us = sys::sceKernelGetSystemTimeLow();
        sys::sceGuStart(GuContextType::Direct, root_dl);
        sys::sceGuCallList(dl);
        let _ = sys::sceGuFinish();
        if TRACE_ENABLED && (mission_trace_frames > 0 || entered_diff) {
            mission_trace_frames = mission_trace_frames.saturating_sub(1);
            tracked = Some(frame_idx);
            mark!("SUBMITTED frame={} list_bytes={} tris={}", frame_idx, list_bytes, triangles_drawn);
        }
        let sync_now = record_video || frame_idx == 0 || queued_launch.is_some() || menu.text_request().is_some();
        if sync_now {
            let ge_state = sys::sceGuSync(GuSyncMode::Finish, GuSyncBehavior::Wait);
            if let Some(id) = tracked { mark!("SYNC_RETURN frame={} state={}", id, ge_state as i32); }
            let ge_end_us = GE_FINISH_US.load(Ordering::Relaxed);
            last_ge_ms = us_to_ms(elapsed_us(ge_kick_us, ge_end_us));
            if menu.text_request().is_some() {
                keyboard.frame(&mut menu, released);
            }
            audio::signal_vblank_window();
            while (sys::sceDisplayGetVcount().wrapping_sub(next_vblank) as i32) < 0 {
                sys::sceDisplayWaitVblankStart();
            }
            let now_vcount = sys::sceDisplayGetVcount();
            vblanks = now_vcount.wrapping_sub(last_vcount);
            last_vblanks = vblanks;
            if frame_idx > 0 && vblanks >= 3 {
                _missed_frames += 1;
            }
            last_vcount = now_vcount;
            next_vblank = now_vcount.wrapping_add(VBLANKS_PER_FRAME);

            let harness_stride: u32 = if input_file_len > 4500 { 10 } else if input_file_len > 900 { 6 } else { 3 };
            if record_video && !vid_readback_ptr.is_null() && (
                (harness_mode && (frame_idx as usize) < input_file_len.min(7200) && (frame_idx % harness_stride) == 0)
                || (!harness_mode && test_cutscene_flag && frame_idx < qa_end_frame && is_qa_keyframe)
                || (!harness_mode && !test_cutscene_flag && frame_idx < 72 && (frame_idx & 1) == 0)
            ) {
                let src_fb = if !draw_fb_parity {
                    fbp0.as_mut_ptr_direct_to_vram() as *mut c_void
                } else {
                    fbp1.as_mut_ptr_direct_to_vram() as *mut c_void
                };
                sys::sceGuStart(GuContextType::Direct, root_dl);
                sys::sceGuCopyImage(
                    DisplayPixelFormat::Psm5650,
                    0,
                    0,
                    480,
                    272,
                    BUF_WIDTH as i32,
                    src_fb,
                    0,
                    0,
                    480,
                    vid_readback_ptr as *mut c_void,
                );
                sys::sceGuFinish();
                sys::sceGuSync(GuSyncMode::Finish, GuSyncBehavior::Wait);
                sys::sceKernelDcacheInvalidateRange(vid_readback_ptr as *const c_void, (480 * 272 * 2) as u32);

                let vid_idx = if !harness_mode && test_cutscene_flag {
                    match frame_idx {
                        3180 => 101,
                        3295 => 102,
                        3325 => 103,
                        _ => (frame_idx / 120) as usize,
                    }
                } else if harness_mode {
                    (frame_idx / harness_stride) as usize
                } else {
                    (frame_idx / 2) as usize
                };
                let mut rel_ppm = *b"perf/vid_000.ppm";
                rel_ppm[9] = b'0' + ((vid_idx / 100) % 10) as u8;
                rel_ppm[10] = b'0' + ((vid_idx / 10) % 10) as u8;
                rel_ppm[11] = b'0' + (vid_idx % 10) as u8;
                let rel_str = core::str::from_utf8(&rel_ppm).unwrap_or("perf/vid_000.ppm");
                let fd = paths::open_app_file(
                    rel_str,
                    IoOpenFlags::WR_ONLY | IoOpenFlags::CREAT | IoOpenFlags::TRUNC,
                    0o777,
                );
                if fd.0 >= 0 {
                    let hdr = b"P6\n480 272\n255\n";
                    sys::sceIoWrite(fd, hdr.as_ptr() as *const c_void, hdr.len());
                    let mut row_rgb = [0u8; 480 * 3];
                    for y in 0..272usize {
                        for x in 0..480usize {
                            let px = *vid_readback_ptr.add(y * 480 + x);
                            let r = ((px & 0x1F) as u8) << 3;
                            let g = (((px >> 5) & 0x3F) as u8) << 2;
                            let b = (((px >> 11) & 0x1F) as u8) << 3;
                            row_rgb[x * 3] = r | (r >> 5);
                            row_rgb[x * 3 + 1] = g | (g >> 6);
                            row_rgb[x * 3 + 2] = b | (b >> 5);
                        }
                        sys::sceIoWrite(fd, row_rgb.as_ptr() as *const c_void, row_rgb.len());
                    }
                    sys::sceIoClose(fd);
                }
                // Reset VBlank baseline after harness PPM disk readback/write so host screenshot I/O
                // is never falsely counted as a dropped game frame on the next tick!
                last_vcount = sys::sceDisplayGetVcount();
                next_vblank = last_vcount.wrapping_add(VBLANKS_PER_FRAME);
            }

            sys::sceGuSwapBuffers();
            if let Some(mid) = queued_launch { mark!("LOADING_VISIBLE mid={} frame={}", mid, frame_idx); }
            if let Some(id) = tracked.take() { mark!("SWAPPED frame={}", id); }
            draw_fb_parity = !draw_fb_parity;
            ge_in_flight = false;
        } else {
            ge_in_flight = true;
        }

        #[cfg(feature = "profiler")]
        {
            let (cpu_audio_ms, audio_voices, audio_underruns) = audio::take_frame_audio_stats();
            profiler.record(FrameSample {
                frame: frame_idx,
                vblanks,
                cpu_sim_ms,
                cpu_ai_ms,
                cpu_script_ms,
                cpu_list_ms,
                ge_ms: last_ge_ms,
                triangles: triangles_drawn,
                far_tile_triangles,
                texture_changes,
                cpu_audio_ms,
                audio_voices,
                audio_underruns,
                arena_high_water_kb: arena_hw_kb,
            });
            if frame_idx == 1 || frame_idx == 60 || bsp_switched_this_frame {
                let (k_free_kb, k_max_kb) = BootMemory::kernel_free_kb();
                let mem_rep = Psp3000MemoryReport {
                    full_40mb: boot_mem.full_40mb,
                    mission_arena_used_kb: ((boot_mem.mission_arena.used() + 1023) / 1024) as u32,
                    mission_arena_hw_kb: arena_hw_kb,
                    mission_arena_cap_kb: (boot_mem.mission_arena.capacity() / 1024) as u32,
                    world_bytes: world_size_bytes as u32,
                    shared_pack_kb: ((shared_len + 1023) / 1024) as u32,
                    profiler_kb: ((overlay::MAX_CAPTURE_FRAMES * core::mem::size_of::<FrameSample>() + 1023) / 1024) as u32,
                    input_kb: ((1000 * core::mem::size_of::<InputTick>() + 1023) / 1024) as u32,
                    display_block_cap_kb: (boot_mem.display_block.len / 1024) as u32,
                    slot_a_used_kb: ((streamer.slot_lens[0] + 1023) / 1024) as u32,
                    slot_b_used_kb: ((streamer.slot_lens[1] + 1023) / 1024) as u32,
                    slot_cap_kb: (boot_mem.section_slot_a.len / 1024) as u32,
                    active_slot: streamer.active_slot,
                    active_bsp: streamer.active_bsp,
                    kernel_total_free_kb: k_free_kb,
                    kernel_max_free_kb: k_max_kb,
                    vram_fb_depth_kb: vram_kb as u32,
                    vram_bsp_tex_kb: (bsp_vram_used_bytes / 1024) as u32,
                    vram_shared_tex_kb: ((shared_assets.vram_used_bytes + fx_vram_cap + fp_vram_cap) / 1024) as u32,
                    vram_total_kb: 2048,
                    reload_drift_bytes,
                    bsp_switches: streamer.switches_completed,
                    last_stream_ms: streamer.last_stream_ms,
                    last_stream_mbps: streamer.last_stream_mbps,
                    audio_bank_kb: audio_info.bank_kb,
                    audio_stream_buf_kb: audio_info.stream_buf_kb,
                };
                let mut mtxt = halo_prof::StackBuf::<1024>::new();
                let _ = mem_rep.write_report(&mut mtxt);
                let mfd = paths::open_app_file(
                    "perf/memory_report.txt",
                    IoOpenFlags::WR_ONLY | IoOpenFlags::CREAT | IoOpenFlags::TRUNC,
                    0o777,
                );
                if mfd.0 >= 0 {
                    sys::sceIoWrite(mfd, mtxt.as_str().as_ptr() as *const c_void, mtxt.as_str().len());
                    sys::sceIoClose(mfd);
                }
                use core::fmt::Write;
                let mut info = halo_prof::StackBuf::<256>::new();
                let _ = writeln!(
                    info,
                    "map={} tick={} full_40mb={} vfpu_ok={} world_bytes={} col_tris={} nav_nodes={} encs={} ai_30hz={}/{} vram_tex_kb={} triangles={} enemies={} tex_changes={} pos=({:.2},{:.2},{:.2}) hp={:.0}/{:.0} gnd={} ammo={}/{} hud_mismatches={} hash=0x{:016x} arena_hw_kb={}",
                    map_tag,
                    world.tick_count,
                    boot_mem.full_40mb,
                    vfpu_ok,
                    world_size_bytes,
                    col_tri_count,
                    loaded_nav_nodes,
                    loaded_encounters,
                    ai_stats.group_30hz_size,
                    ai_stats.active_ai,
                    tex_vram_used_bytes / 1024,
                    triangles_drawn,
                    drawn_enemies_frame,
                    texture_changes,
                    player.pos[0], player.pos[1], player.pos[2],
                    player.health, player.shield,
                    player.on_ground,
                    sim_w.mag_ammo, sim_w.reserve_ammo,
                    hud_mismatches,
                    world.world_state_hash(),
                    arena_hw_kb
                );
                unsafe {
                    paths::mkdir_app("perf", 0o777);
                    let fd = paths::open_app_file(
                        "perf/boot_status.txt",
                        IoOpenFlags::WR_ONLY | IoOpenFlags::CREAT | IoOpenFlags::TRUNC,
                        0o777,
                    );
                    if fd.0 >= 0 {
                        let b = info.as_bytes();
                        sys::sceIoWrite(fd, b.as_ptr() as *const c_void, b.len());
                        sys::sceIoClose(fd);
                    }
                }
            }
            if (!voice_stress && profiler.recorded_count() == 60)
                || (voice_stress && profiler.recorded_count() == 900)
                || (!profiler.is_written() && profiler.recorded_count() >= overlay::MAX_CAPTURE_FRAMES)
            {
                let out_path: &[u8] = if voice_stress {
                    b"perf/voice_stress.csv\0"
                } else if test_menu_flag {
                    b"perf/menu.csv\0"
                } else {
                    b"perf/a10_route.csv\0"
                };
                profiler.write_csv(out_path);
            }
        }

        frame_idx = frame_idx.wrapping_add(1);
        if harness_mode && (frame_idx as usize) >= input_file_len {
            debug_log_flush();
            sys::sceKernelExitGame();
            break;
        }
    }
}

// ---------------------------------------------------------------------------
// Warmup Arena client seams (ALPHA 2.1.0).
//
// `warmup-sim` (NetworkDuel) and `warmup-server` (play::Body chat/PhaseReset)
// land on parallel branches. Every call into those new cross-crate APIs is
// isolated in the two tiny helpers below so the integration commit only has to
// flip the marked lines. Until then Warmup is simply "off" and the HUD is
// byte-for-byte unchanged.
// ---------------------------------------------------------------------------

/// Per-frame Warmup HUD snapshot (active flag, human count, chat toast feed).
fn warmup_hud_snapshot(
    duel_session: &mp_session::DuelSession,
    world: &World,
    roster: Option<halo_net::lobby::ArenaRoster>,
) -> hud::WarmupHud {
    let mut out = hud::WarmupHud::OFF;
    let mp_session::DuelSession::Playing { duel, .. } = duel_session else {
        return out;
    };
    out.active = duel.is_warmup();
    if !out.active {
        return out;
    }
    out.humans = (0..halo_sim::MAX_BIPEDS.min(halo_net::play::MAX_PLAYERS))
        .filter(|&i| world.bipeds[i].active && world.bipeds[i].is_player)
        .count() as u8;
    // Newest-last shared chat feed (3 lines max), aged by the sim.
    for t in world.chat_toasts() {
        out.push_toast(t.sender(), t.text());
    }
    // Server countdown to the Live match rides the live roster (`0` = idle / waiting for 2+).
    if let Some(ar) = roster.filter(|ar| ar.warmup) {
        out.countdown_secs = ar.countdown_secs;
    }
    out
}

/// Route a pause-menu Quick Chat line into the shared Warmup chat path
/// (`Body::ChatSend`) when the arena is in Warmup. No-op outside Warmup/net play.
fn warmup_send_quick_chat(duel_session: &mut mp_session::DuelSession, idx: u8) {
    let Some(text) = halo_menu::QUICK_CHAT_MESSAGES.get(idx as usize) else {
        return;
    };
    let mp_session::DuelSession::Playing { duel, .. } = duel_session else {
        return;
    };
    // The server echoes the line back as `Body::Chat`, which feeds `chat_toasts()`.
    if duel.is_warmup() {
        if let Some(chat) = halo_net::lobby::ChatText::from_str(text) {
            let _ = duel.queue_chat(chat);
        }
    }
}
