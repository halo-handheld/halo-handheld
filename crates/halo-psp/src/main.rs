//! halo-psp: Phase 0 (816 KB VRAM, 40 MB MEMSIZE=1 boot map, 30 fps pacing, GE timing, profiler overlay/CSV)
//! + Phase 1 (HPAK loader, PVS + 6-plane frustum culling, ViewConfig + hardware fog,
//!            Xbox lightmap vertex colors, 1.2 MB VRAM swizzled CLUT8 texture cache,
//!            sky dome, 4 surface presets, and deterministic 1,000-frame camera path).
#![no_std]
#![no_main]
#![cfg_attr(not(feature = "profiler"), allow(unused))]

mod memory;
#[cfg(feature = "profiler")]
mod overlay;

use core::ffi::c_void;
use core::ptr;
use core::sync::atomic::{AtomicU32, Ordering};
use halo_prof::{elapsed_us, us_to_ms, FrameSample};
use memory::BootMemory;
use pack_format::{
    batch_vertices, cluster_batches, cluster_vertices, cluster_visible, far_tile_far_vertices,
    far_tile_near_batches, pack_clusters, pack_far_tiles, pack_textures, parse_header,
    CameraKeyframe, PackCluster, SurfacePreset, ViewConfig,
};
use psp::sys::{
    self, AlphaFunc, BlendFactor, BlendOp, ClearBuffer, ClutPixelFormat, CtrlButtons, CtrlMode,
    DepthFunc, DisplayPixelFormat, FrontFaceDirection, GuCallbackId, GuContextType, GuPrimitive,
    GuState, GuSyncBehavior, GuSyncMode, GuTexWrapMode, IoOpenFlags, MatrixMode, MipmapLevel,
    SceCtrlData, ScePspFVector3, ShadingModel, TextureColorComponent, TextureEffect,
    TextureFilter, TexturePixelFormat, VertexType,
};
use psp::vram_alloc::get_vram_allocator;
use psp_math::{Mat4, Vec3, Vec4};

psp::module!("halo_psp", 1, 0);

const SCREEN_WIDTH: u32 = 480;
const SCREEN_HEIGHT: u32 = 272;
const BUF_WIDTH: u32 = 512;
const VBLANKS_PER_FRAME: u32 = 2; // 60 Hz / 2 = 30 fps
const MAX_CACHED_TEXTURES: usize = 128;
const VRAM_CACHE_BUDGET_BYTES: usize = 1200 * 1024; // 1.2 MB VRAM texture cache (PLAN.md)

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

static TEST_TRI: [ColorVert; 3] = [
    ColorVert { color: 0xFF00_00FF, x:  0.0, y:  0.7, z: -2.0 },
    ColorVert { color: 0xFF00_FF00, x:  0.7, y: -0.7, z: -2.0 },
    ColorVert { color: 0xFFFF_0000, x: -0.7, y: -0.7, z: -2.0 },
];

/// Step 1.12: simple Z-up hemisphere sky dome (12 segments x 2 rings = 36 triangles, 108 verts).
const SKY_SEGS: usize = 12;
const SKY_VERTS_COUNT: usize = SKY_SEGS * 9; // lower ring (6 verts/seg) + upper cap (3 verts/seg)
static mut SKY_DOME: [ColorVert; SKY_VERTS_COUNT] = [ColorVert { color: 0, x: 0.0, y: 0.0, z: 0.0 }; SKY_VERTS_COUNT];

fn init_sky_dome(horizon_abgr: u32) {
    // Deep afternoon zenith blue, mid sky blue, warm horizon matching hardware fog
    let mid_abgr: u32 = 0xFFD0_9450;
    let zenith_abgr: u32 = 0xFFB8_6828;
    let r = 40.0f32;
    let z_bot = -6.0f32;
    let z_mid = 16.0f32;
    let z_top = 38.0f32;
    let r_mid = 34.0f32;

    let mut idx = 0usize;
    for s in 0..SKY_SEGS {
        let a0 = (s as f32) * (core::f32::consts::TAU / SKY_SEGS as f32);
        let a1 = ((s + 1) as f32) * (core::f32::consts::TAU / SKY_SEGS as f32);
        let (s0, c0) = sin_cos(a0);
        let (s1, c1) = sin_cos(a1);

        let b0 = ColorVert { color: horizon_abgr, x: c0 * r, y: s0 * r, z: z_bot };
        let b1 = ColorVert { color: horizon_abgr, x: c1 * r, y: s1 * r, z: z_bot };
        let m0 = ColorVert { color: mid_abgr, x: c0 * r_mid, y: s0 * r_mid, z: z_mid };
        let m1 = ColorVert { color: mid_abgr, x: c1 * r_mid, y: s1 * r_mid, z: z_mid };
        let top = ColorVert { color: zenith_abgr, x: 0.0, y: 0.0, z: z_top };

        unsafe {
            // Two triangles for lower band (inward-facing)
            SKY_DOME[idx] = b0;
            SKY_DOME[idx + 1] = m0;
            SKY_DOME[idx + 2] = b1;
            SKY_DOME[idx + 3] = b1;
            SKY_DOME[idx + 4] = m0;
            SKY_DOME[idx + 5] = m1;
            // Top cap triangle
            SKY_DOME[idx + 6] = m0;
            SKY_DOME[idx + 7] = top;
            SKY_DOME[idx + 8] = m1;
        }
        idx += 9;
    }
    unsafe {
        sys::sceKernelDcacheWritebackRange(
            &raw const SKY_DOME as *const c_void,
            core::mem::size_of_val(&*(&raw const SKY_DOME)) as u32,
        );
    }
}

fn sin_cos(mut x: f32) -> (f32, f32) {
    const PI: f32 = core::f32::consts::PI;
    const TWO_PI: f32 = core::f32::consts::TAU;
    while x > PI {
        x -= TWO_PI;
    }
    while x < -PI {
        x += TWO_PI;
    }
    let b = 4.0 / PI;
    let c = -4.0 / (PI * PI);
    let y = b * x + c * x * x.abs();
    let s = 0.225 * (y * y.abs() - y) + y;
    let mut cx = x + core::f32::consts::FRAC_PI_2;
    if cx > PI {
        cx -= TWO_PI;
    }
    let yc = b * cx + c * cx * cx.abs();
    let co = 0.225 * (yc * yc.abs() - yc) + yc;
    (s, co)
}

fn try_load_file(candidates: &[&[u8]], dst: &mut [u8]) -> Option<usize> {
    for path in candidates {
        unsafe {
            let fd = sys::sceIoOpen(path.as_ptr(), IoOpenFlags::RD_ONLY, 0);
            if fd.0 < 0 {
                continue;
            }
            let n = sys::sceIoRead(fd, dst.as_mut_ptr() as *mut c_void, dst.len() as u32);
            sys::sceIoClose(fd);
            if n > 0 {
                sys::sceKernelDcacheWritebackRange(dst.as_ptr() as *const c_void, n as u32);
                return Some(n as usize);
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

fn find_camera_cluster(clusters: &[PackCluster], cam: [f32; 3]) -> Option<u32> {
    let mut best: Option<(u32, f32)> = None;
    for (i, c) in clusters.iter().enumerate() {
        if cam[0] >= c.aabb_min[0]
            && cam[0] <= c.aabb_max[0]
            && cam[1] >= c.aabb_min[1]
            && cam[1] <= c.aabb_max[1]
            && cam[2] >= c.aabb_min[2]
            && cam[2] <= c.aabb_max[2]
        {
            return Some(i as u32);
        }
        let dx = cam[0] - c.center[0];
        let dy = cam[1] - c.center[1];
        let dz = cam[2] - c.center[2];
        let d2 = dx * dx + dy * dy + dz * dz;
        if best.map_or(true, |(_, bd)| d2 < bd) {
            best = Some((i as u32, d2));
        }
    }
    best.map(|(i, _)| i)
}

/// Apply one of the 4 GE surface presets (Step 1.13).
unsafe fn apply_surface_preset(preset: SurfacePreset) {
    match preset {
        SurfacePreset::Opaque => {
            sys::sceGuDisable(GuState::AlphaTest);
            sys::sceGuDisable(GuState::Blend);
            sys::sceGuDepthMask(0);
        }
        SurfacePreset::AlphaTest => {
            sys::sceGuEnable(GuState::AlphaTest);
            sys::sceGuAlphaFunc(AlphaFunc::Greater, 0x7F, 0xFF);
            sys::sceGuDisable(GuState::Blend);
            sys::sceGuDepthMask(0);
        }
        SurfacePreset::Additive => {
            sys::sceGuDisable(GuState::AlphaTest);
            sys::sceGuEnable(GuState::Blend);
            sys::sceGuBlendFunc(BlendOp::Add, BlendFactor::SrcAlpha, BlendFactor::Fix, 0, 0xFFFF_FFFF);
            sys::sceGuDepthMask(1);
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
        }
    }
}

fn psp_main() {
    unsafe { psp_main_inner() }
}

unsafe fn psp_main_inner() {
    psp::enable_home_button();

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
        (vs.x - vv.x).abs() < 1e-5 && (vs.y - vv.y).abs() < 1e-5 && (vs.z - vv.z).abs() < 1e-5
    };

    let _ = boot_mem.mission_arena.alloc(64 * 1024);

    #[cfg(feature = "profiler")]
    let mut profiler = {
        let bytes = overlay::MAX_CAPTURE_FRAMES * core::mem::size_of::<FrameSample>();
        let ptr = boot_mem
            .mission_arena
            .alloc(bytes)
            .map(|p| p as *mut FrameSample)
            .unwrap_or(ptr::null_mut());
        overlay::Profiler::init(ptr)
    };

    // Load b30a HPAK straight into Section Slot A
    let pack_len = try_load_file(
        &[
            b"ms0:/PSP/GAME/HALO/packs/b30/bsp0.hpak\0",
            b"bsp0.hpak\0",
            b"packs/b30/bsp0.hpak\0",
        ],
        boot_mem.section_slot_a.as_mut_slice(),
    )
    .filter(|&n| n > 40 && parse_header(&boot_mem.section_slot_a.as_slice()[..n]).is_some());
    let mut show_pack = pack_len.is_some();

    // Load optional deterministic camera path (Step 1.4) into mission arena (up to 1000 keyframes = 20 KB)
    let mut cam_path_ptr: *const CameraKeyframe = ptr::null();
    let mut cam_path_len: usize = 0;
    if let Ok(buf_ptr) = boot_mem.mission_arena.alloc(1000 * core::mem::size_of::<CameraKeyframe>()) {
        let slice = core::slice::from_raw_parts_mut(buf_ptr, 1000 * core::mem::size_of::<CameraKeyframe>());
        if let Some(n) = try_load_file(
            &[b"ms0:/PSP/GAME/HALO/cartographer.cam\0", b"cartographer.cam\0"],
            slice,
        ) {
            cam_path_len = n / core::mem::size_of::<CameraKeyframe>();
            cam_path_ptr = buf_ptr as *const CameraKeyframe;
        }
    }
    let mut play_cam_path = cam_path_len > 0;

    sys::sceCtrlSetSamplingCycle(0);
    sys::sceCtrlSetSamplingMode(CtrlMode::Analog);

    // VRAM allocation: 816 KB frame/depth buffers + up to 1.2 MB texture cache (Steps 0.3 & 1.10)
    let vram = get_vram_allocator().unwrap();
    let fbp0 = vram.alloc_texture_pixels(BUF_WIDTH, SCREEN_HEIGHT, TexturePixelFormat::Psm5650);
    let fbp1 = vram.alloc_texture_pixels(BUF_WIDTH, SCREEN_HEIGHT, TexturePixelFormat::Psm5650);
    let zbp = vram.alloc_texture_pixels(BUF_WIDTH, SCREEN_HEIGHT, TexturePixelFormat::Psm4444);
    let vram_kb = (fbp0.len() + fbp1.len() + zbp.len()) / 1024;

    // Upload cooked swizzled CLUT8 textures into the 1.2 MB VRAM texture cache (Step 1.10)
    let mut tex_pixel_ptrs: [*const c_void; MAX_CACHED_TEXTURES] = [ptr::null(); MAX_CACHED_TEXTURES];
    let mut tex_vram_used_bytes: usize = 0;
    let mut tex_cached_count: usize = 0;
    if let Some(plen) = pack_len {
        let bytes = &boot_mem.section_slot_a.as_slice()[..plen];
        if let Some(hdr) = parse_header(bytes) {
            if let Some(textures) = pack_textures(bytes, hdr) {
                for (ti, t) in textures.iter().enumerate().take(MAX_CACHED_TEXTURES) {
                    let p_start = t.pixels_offset as usize;
                    let p_len = t.pixel_bytes as usize;
                    if p_start + p_len > bytes.len() {
                        continue;
                    }
                    if tex_vram_used_bytes + p_len <= VRAM_CACHE_BUDGET_BYTES {
                        let chunk = vram.alloc_texture_pixels(
                            t.width as u32,
                            t.height as u32,
                            TexturePixelFormat::PsmT8,
                        );
                        let dst = chunk.as_mut_ptr_direct_to_vram();
                        ptr::copy_nonoverlapping(bytes.as_ptr().add(p_start), dst, p_len);
                        tex_pixel_ptrs[ti] = dst as *const c_void;
                        tex_vram_used_bytes += p_len;
                        tex_cached_count += 1;
                    } else {
                        // Overflow cleanly to main RAM (SM64-PSP / PLAN.md design)
                        tex_pixel_ptrs[ti] = bytes.as_ptr().add(p_start) as *const c_void;
                    }
                }
            }
        }
    }

    init_sky_dome(ViewConfig::SILENT_CARTOGRAPHER_OUTDOOR.sky_color_abgr);

    let dl_ptr0 = boot_mem.display_block.ptr as *mut c_void;
    let dl_ptr1 = boot_mem.display_block.ptr.add(1024 * 1024) as *mut c_void;
    let dlists = [dl_ptr0, dl_ptr1];

    sys::sceGuInit();
    sys::sceGuStart(GuContextType::Direct, dlists[0]);
    sys::sceGuDrawBuffer(
        DisplayPixelFormat::Psm5650,
        fbp0.as_mut_ptr_from_zero() as *mut c_void,
        BUF_WIDTH as i32,
    );
    sys::sceGuDispBuffer(
        SCREEN_WIDTH as i32,
        SCREEN_HEIGHT as i32,
        fbp1.as_mut_ptr_from_zero() as *mut c_void,
        BUF_WIDTH as i32,
    );
    sys::sceGuDepthBuffer(zbp.as_mut_ptr_from_zero() as *mut c_void, BUF_WIDTH as i32);
    sys::sceGuOffset(2048 - (SCREEN_WIDTH / 2), 2048 - (SCREEN_HEIGHT / 2));
    sys::sceGuViewport(2048, 2048, SCREEN_WIDTH as i32, SCREEN_HEIGHT as i32);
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

    let mut cam_pos = [14.0f32, -26.0f32, 12.0f32];
    let mut cam_yaw = 2.2f32;
    let mut cam_pitch = -0.25f32;
    let mut fog_enabled = true;
    let mut prev_buttons = CtrlButtons::empty();

    // Step 1.8 hysteresis state per outdoor terrain tile (true = currently using far mesh)
    let mut tile_is_far = [false; 256];
    let mut frame_idx: u32 = 0;
    let mut missed_frames: u32 = 0;
    let mut last_vcount = sys::sceDisplayGetVcount();
    let mut next_vblank = last_vcount.wrapping_add(VBLANKS_PER_FRAME);
    let mut last_ge_ms: f32 = 0.0;

    loop {
        let t_sim_start = sys::sceKernelGetSystemTimeLow();

        let mut pad = SceCtrlData::default();
        sys::sceCtrlReadBufferPositive(&mut pad, 1);
        let pressed = pad.buttons & !prev_buttons;
        prev_buttons = pad.buttons;

        if pressed.contains(CtrlButtons::DOWN) && pack_len.is_some() {
            show_pack = !show_pack;
        }
        if pressed.contains(CtrlButtons::RIGHT) {
            fog_enabled = !fog_enabled;
        }
        if pressed.contains(CtrlButtons::LEFT) && cam_path_len > 0 {
            play_cam_path = !play_cam_path;
        }
        if pad.buttons.contains(CtrlButtons::SELECT) {
            let stall_start = sys::sceKernelGetSystemTimeLow();
            while elapsed_us(stall_start, sys::sceKernelGetSystemTimeLow()) < 40_000 {}
        }

        if play_cam_path && !cam_path_ptr.is_null() && cam_path_len > 0 {
            let kf = *cam_path_ptr.add((frame_idx as usize) % cam_path_len);
            cam_pos = kf.pos;
            cam_yaw = kf.yaw;
            cam_pitch = kf.pitch;
        } else {
            let sx = (pad.lx as f32 - 128.0) / 128.0;
            let sy = (pad.ly as f32 - 128.0) / 128.0;
            if sx.abs() > 0.18 {
                cam_yaw -= sx * 0.055;
            }
            if sy.abs() > 0.18 {
                cam_pitch = (cam_pitch - sy * 0.045).clamp(-1.35, 1.35);
            }
        }

        let (syaw, cyaw) = sin_cos(cam_yaw);
        let (spitch, cpitch) = sin_cos(cam_pitch);
        let fwd = [cyaw * cpitch, syaw * cpitch, spitch];
        let right = [syaw, -cyaw, 0.0];

        if !play_cam_path {
            let speed = if pad.buttons.contains(CtrlButtons::UP) { 2.2 } else { 0.7 };
            if pad.buttons.contains(CtrlButtons::TRIANGLE) {
                for k in 0..3 { cam_pos[k] += fwd[k] * speed; }
            }
            if pad.buttons.contains(CtrlButtons::CROSS) {
                for k in 0..3 { cam_pos[k] -= fwd[k] * speed; }
            }
            if pad.buttons.contains(CtrlButtons::CIRCLE) {
                for k in 0..3 { cam_pos[k] += right[k] * speed; }
            }
            if pad.buttons.contains(CtrlButtons::SQUARE) {
                for k in 0..3 { cam_pos[k] -= right[k] * speed; }
            }
            if pad.buttons.contains(CtrlButtons::RTRIGGER) {
                cam_pos[2] += speed * 0.8;
            }
            if pad.buttons.contains(CtrlButtons::LTRIGGER) {
                cam_pos[2] -= speed * 0.8;
            }
        }

        let t_sim_end = sys::sceKernelGetSystemTimeLow();
        let cpu_sim_ms = us_to_ms(elapsed_us(t_sim_start, t_sim_end));

        let t_list_start = sys::sceKernelGetSystemTimeLow();
        let dl = dlists[(frame_idx & 1) as usize];
        sys::sceGuStart(GuContextType::Direct, dl);

        let view_cfg = ViewConfig::SILENT_CARTOGRAPHER_OUTDOOR;
        let sky_abgr: u32 = if show_pack { view_cfg.sky_color_abgr } else { 0xFF33_2211 };
        sys::sceGuClearColor(sky_abgr);
        sys::sceGuClearDepth(0);
        sys::sceGuClear(ClearBuffer::COLOR_BUFFER_BIT | ClearBuffer::DEPTH_BUFFER_BIT);

        sys::sceGumMatrixMode(MatrixMode::Projection);
        sys::sceGumLoadIdentity();
        const METERS_PER_WU: f32 = 3.048;
        let far_plane = view_cfg.far_plane / METERS_PER_WU;
        let fog_start = view_cfg.fog_start / METERS_PER_WU;
        sys::sceGumPerspective(65.0, 480.0 / 272.0, 0.1, far_plane);

        let cam_up = [
            right[1] * fwd[2] - right[2] * fwd[1],
            right[2] * fwd[0] - right[0] * fwd[2],
            right[0] * fwd[1] - right[1] * fwd[0],
        ];
        let frustum = Frustum::from_camera(cam_pos, fwd, right, cam_up, 0.63707, 480.0 / 272.0, 0.1, far_plane);

        let mut triangles_drawn: u32 = 0;
        let mut far_tile_triangles: u32 = 0;
        let mut texture_changes: u32 = 0;

        if show_pack {
            sys::sceGumMatrixMode(MatrixMode::View);
            sys::sceGumLoadIdentity();
            let eye = ScePspFVector3 { x: cam_pos[0], y: cam_pos[1], z: cam_pos[2] };
            let target = ScePspFVector3 {
                x: cam_pos[0] + fwd[0],
                y: cam_pos[1] + fwd[1],
                z: cam_pos[2] + fwd[2],
            };
            let up = ScePspFVector3 { x: 0.0, y: 0.0, z: 1.0 };
            sys::sceGumLookAt(&eye, &target, &up);

            // Step 1.12: Draw sky dome centered on camera before level section (depth write & fog off)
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

            if fog_enabled {
                sys::sceGuEnable(GuState::Fog);
                sys::sceGuFog(fog_start, far_plane, sky_abgr);
            }

            let bytes = &boot_mem.section_slot_a.as_slice()[..pack_len.unwrap()];
            if let Some(hdr) = parse_header(bytes) {
                let textures = pack_textures(bytes, hdr).unwrap_or(&[]);
                if let Some(clusters) = pack_clusters(bytes, hdr) {
                    let cam_cl = find_camera_cluster(clusters, cam_pos);
                    let vis_table = if hdr.visibility_offset != 0 {
                        bytes.get(hdr.visibility_offset as usize..).unwrap_or(&[])
                    } else {
                        &[]
                    };

                    // Collect visible cluster indices once
                    let mut vis_clusters = [0usize; 128];
                    let mut vis_count = 0usize;
                    for (ci, cl) in clusters.iter().enumerate() {
                        if cl.vertex_count == 0 {
                            continue;
                        }
                        if let Some(from) = cam_cl {
                            if !vis_table.is_empty()
                                && !cluster_visible(vis_table, hdr.cluster_count, from, ci as u32)
                            {
                                continue;
                            }
                        }
                        if !frustum.intersects_aabb(cl.aabb_min, cl.aabb_max) {
                            continue;
                        }
                        if vis_count < vis_clusters.len() {
                            vis_clusters[vis_count] = ci;
                            vis_count += 1;
                        }
                    }

                    // Set shared CLUT8 + UV scale (32.0 maps i16/1024 into full [-32, +32] UV repeat!)
                    sys::sceGuClutMode(ClutPixelFormat::Psm8888, 0, 0xFF, 0);
                    sys::sceGuTexFunc(TextureEffect::Modulate, TextureColorComponent::Rgba);
                    sys::sceGuTexScale(32.0, 32.0);
                    sys::sceGuTexOffset(0.0, 0.0);
                    sys::sceGuTexWrap(GuTexWrapMode::Repeat, GuTexWrapMode::Repeat);

                    let mut bound_tex: u16 = u16::MAX - 1;
                    let mut bound_preset: u8 = 255;

                    // Step 1.13: Two passes — Pass 0: Opaque + AlphaTest; Pass 1: Additive + AlphaBlend
                    for pass in 0..2u8 {
                        for &ci in &vis_clusters[..vis_count] {
                            let cl = &clusters[ci];
                            sys::sceGumMatrixMode(MatrixMode::Model);
                            sys::sceGumLoadIdentity();
                            let trans = ScePspFVector3 { x: cl.center[0], y: cl.center[1], z: cl.center[2] };
                            let scl = ScePspFVector3 { x: cl.scale[0], y: cl.scale[1], z: cl.scale[2] };
                            sys::sceGumTranslate(&trans);
                            sys::sceGumScale(&scl);

                            if cl.batch_count > 0 {
                                if let Some(batches) = cluster_batches(bytes, cl) {
                                    for b in batches {
                                        let is_trans = b.preset >= SurfacePreset::Additive as u8;
                                        if (pass == 0 && is_trans) || (pass == 1 && !is_trans) {
                                            continue;
                                        }
                                        if b.preset != bound_preset {
                                            apply_surface_preset(SurfacePreset::from_u8(b.preset));
                                            bound_preset = b.preset;
                                        }
                                        if b.texture_index != bound_tex {
                                            if (b.texture_index as usize) < textures.len()
                                                && (b.texture_index as usize) < MAX_CACHED_TEXTURES
                                                && !tex_pixel_ptrs[b.texture_index as usize].is_null()
                                            {
                                                let tx = &textures[b.texture_index as usize];
                                                let pal_ptr = bytes.as_ptr().add(tx.palette_offset as usize) as *const c_void;
                                                sys::sceGuEnable(GuState::Texture2D);
                                                sys::sceGuClutLoad(32, pal_ptr);
                                                sys::sceGuTexMode(TexturePixelFormat::PsmT8, 0, 0, 1);
                                                sys::sceGuTexImage(
                                                    MipmapLevel::None,
                                                    tx.width as i32,
                                                    tx.height as i32,
                                                    tx.width as i32,
                                                    tex_pixel_ptrs[b.texture_index as usize],
                                                );
                                                texture_changes += 1;
                                            } else {
                                                sys::sceGuDisable(GuState::Texture2D);
                                            }
                                            bound_tex = b.texture_index;
                                        }
                                        if let Some(verts) = batch_vertices(bytes, b) {
                                            sys::sceGumDrawArray(
                                                GuPrimitive::Triangles,
                                                VertexType::TEXTURE_16BIT
                                                    | VertexType::COLOR_5650
                                                    | VertexType::VERTEX_16BIT
                                                    | VertexType::TRANSFORM_3D,
                                                verts.len() as i32,
                                                ptr::null_mut(),
                                                verts.as_ptr() as *const c_void,
                                            );
                                            triangles_drawn += (verts.len() / 3) as u32;
                                        }
                                    }
                                }
                            } else if pass == 0 {
                                if let Some(verts) = cluster_vertices(bytes, cl) {
                                    sys::sceGuDisable(GuState::Texture2D);
                                    sys::sceGumDrawArray(
                                        GuPrimitive::Triangles,
                                        VertexType::TEXTURE_16BIT
                                            | VertexType::COLOR_5650
                                            | VertexType::VERTEX_16BIT
                                            | VertexType::TRANSFORM_3D,
                                        verts.len() as i32,
                                        ptr::null_mut(),
                                        verts.as_ptr() as *const c_void,
                                    );
                                    triangles_drawn += (verts.len() / 3) as u32;
                                }
                            }
                        }
                    }
                    // Steps 1.8 & 1.11: Draw 32 m x 32 m outdoor terrain tiles (near batches < 50 m, far meshes >= 50 m)
                    if let Some((fhdr, far_tiles)) = pack_far_tiles(bytes, hdr) {
                        let sw_out = view_cfg.far_switch_out / METERS_PER_WU;
                        let sw_in = view_cfg.far_switch_in / METERS_PER_WU;
                        apply_surface_preset(SurfacePreset::Opaque);

                        // Pass A: Near terrain tiles (depth < switch threshold)
                        let mut far_list = [0usize; 256];
                        let mut far_list_len = 0usize;
                        for (ti, tile) in far_tiles.iter().enumerate().take(256) {
                            if !frustum.intersects_aabb(tile.aabb_min, tile.aabb_max) {
                                continue;
                            }
                            let depth = (tile.center[0] - cam_pos[0]) * fwd[0]
                                + (tile.center[1] - cam_pos[1]) * fwd[1]
                                + (tile.center[2] - cam_pos[2]) * fwd[2];
                            if tile_is_far[ti] {
                                if depth < sw_in {
                                    tile_is_far[ti] = false;
                                }
                            } else if depth >= sw_out {
                                tile_is_far[ti] = true;
                            }

                            if tile_is_far[ti] && tile.far_vertex_count > 0 {
                                if far_list_len < far_list.len() {
                                    far_list[far_list_len] = ti;
                                    far_list_len += 1;
                                }
                            } else if let Some(batches) = far_tile_near_batches(bytes, tile) {
                                sys::sceGumMatrixMode(MatrixMode::Model);
                                sys::sceGumLoadIdentity();
                                let trans = ScePspFVector3 { x: tile.center[0], y: tile.center[1], z: tile.center[2] };
                                let scl = ScePspFVector3 { x: tile.scale[0], y: tile.scale[1], z: tile.scale[2] };
                                sys::sceGumTranslate(&trans);
                                sys::sceGumScale(&scl);
                                for b in batches {
                                    if b.texture_index != bound_tex {
                                        if (b.texture_index as usize) < textures.len()
                                            && (b.texture_index as usize) < MAX_CACHED_TEXTURES
                                            && !tex_pixel_ptrs[b.texture_index as usize].is_null()
                                        {
                                            let tx = &textures[b.texture_index as usize];
                                            let pal_ptr = bytes.as_ptr().add(tx.palette_offset as usize) as *const c_void;
                                            sys::sceGuEnable(GuState::Texture2D);
                                            sys::sceGuClutLoad(32, pal_ptr);
                                            sys::sceGuTexMode(TexturePixelFormat::PsmT8, 0, 0, 1);
                                            sys::sceGuTexImage(
                                                MipmapLevel::None,
                                                tx.width as i32,
                                                tx.height as i32,
                                                tx.width as i32,
                                                tex_pixel_ptrs[b.texture_index as usize],
                                            );
                                            texture_changes += 1;
                                        } else {
                                            sys::sceGuDisable(GuState::Texture2D);
                                        }
                                        bound_tex = b.texture_index;
                                    }
                                    if let Some(verts) = batch_vertices(bytes, b) {
                                        sys::sceGumDrawArray(
                                            GuPrimitive::Triangles,
                                            VertexType::TEXTURE_16BIT
                                                | VertexType::COLOR_5650
                                                | VertexType::VERTEX_16BIT
                                                | VertexType::TRANSFORM_3D,
                                            verts.len() as i32,
                                            ptr::null_mut(),
                                            verts.as_ptr() as *const c_void,
                                        );
                                        triangles_drawn += (verts.len() / 3) as u32;
                                    }
                                }
                            }
                        }

                        // Pass B: All far terrain tiles together with ONE single texture bind (512x512 shared sheet!)
                        if far_list_len > 0 {
                            let sheet_idx = fhdr.far_sheet_tex_index as usize;
                            if sheet_idx < textures.len()
                                && sheet_idx < MAX_CACHED_TEXTURES
                                && !tex_pixel_ptrs[sheet_idx].is_null()
                            {
                                let tx = &textures[sheet_idx];
                                let pal_ptr = bytes.as_ptr().add(tx.palette_offset as usize) as *const c_void;
                                sys::sceGuEnable(GuState::Texture2D);
                                sys::sceGuClutLoad(32, pal_ptr);
                                sys::sceGuTexMode(TexturePixelFormat::PsmT8, 0, 0, 1);
                                sys::sceGuTexImage(
                                    MipmapLevel::None,
                                    tx.width as i32,
                                    tx.height as i32,
                                    tx.width as i32,
                                    tex_pixel_ptrs[sheet_idx],
                                );
                                texture_changes += 1;
                            } else {
                                sys::sceGuDisable(GuState::Texture2D);
                            }
                            for &ti in &far_list[..far_list_len] {
                                let tile = &far_tiles[ti];
                                if let Some(verts) = far_tile_far_vertices(bytes, tile) {
                                    sys::sceGumMatrixMode(MatrixMode::Model);
                                    sys::sceGumLoadIdentity();
                                    let trans = ScePspFVector3 { x: tile.center[0], y: tile.center[1], z: tile.center[2] };
                                    let scl = ScePspFVector3 { x: tile.scale[0], y: tile.scale[1], z: tile.scale[2] };
                                    sys::sceGumTranslate(&trans);
                                    sys::sceGumScale(&scl);
                                    sys::sceGumDrawArray(
                                        GuPrimitive::Triangles,
                                        VertexType::TEXTURE_16BIT
                                            | VertexType::COLOR_5650
                                            | VertexType::VERTEX_16BIT
                                            | VertexType::TRANSFORM_3D,
                                        verts.len() as i32,
                                        ptr::null_mut(),
                                        verts.as_ptr() as *const c_void,
                                    );
                                    let ftris = (verts.len() / 3) as u32;
                                    far_tile_triangles += ftris;
                                    triangles_drawn += ftris;
                                }
                            }
                        }
                    }

                    // Restore opaque depth write state after transparent pass
                    apply_surface_preset(SurfacePreset::Opaque);
                    sys::sceGuTexScale(1.0, 1.0);
                }
            }
        } else {
            sys::sceGuDisable(GuState::Fog);
            sys::sceGuDisable(GuState::Texture2D);
            sys::sceGumMatrixMode(MatrixMode::View);
            sys::sceGumLoadIdentity();
            sys::sceGumMatrixMode(MatrixMode::Model);
            sys::sceGumLoadIdentity();
            sys::sceGumDrawArray(
                GuPrimitive::Triangles,
                VertexType::COLOR_8888 | VertexType::VERTEX_32BITF | VertexType::TRANSFORM_3D,
                3,
                ptr::null_mut(),
                TEST_TRI.as_ptr() as *const c_void,
            );
            triangles_drawn = 1;
        }

        let t_list_end = sys::sceKernelGetSystemTimeLow();
        let cpu_list_ms = us_to_ms(elapsed_us(t_list_start, t_list_end));
        let arena_hw_kb = boot_mem.mission_arena.high_water_kb();

        #[cfg(feature = "profiler")]
        {
            use core::fmt::Write;
            let mut l1 = halo_prof::StackBuf::<64>::new();
            let mode = if !show_pack {
                "TRI"
            } else if play_cam_path {
                "PATH"
            } else {
                "FLY"
            };
            let mem = if boot_mem.full_40mb { "40M" } else { "FB" };
            let _ = write!(
                l1,
                "HALO [{}] MEM:{} VRAM:{}K+{}K F:{}",
                mode, mem, vram_kb, tex_vram_used_bytes / 1024, frame_idx
            );
            overlay::Profiler::draw_text(4, 4, 0xFF00_FFFF, l1.as_str());

            let mut l2 = halo_prof::StackBuf::<64>::new();
            let _ = write!(
                l2,
                "LIST:{:.2}ms GE:{:.2}ms TRIS:{} TX:{}",
                cpu_list_ms, last_ge_ms, triangles_drawn, texture_changes
            );
            overlay::Profiler::draw_text(4, 14, 0xFFFF_FFFF, l2.as_str());

            let mut l3 = halo_prof::StackBuf::<64>::new();
            let csv_tag = if profiler.is_written() { "CSV:OK" } else { "CSV:REC" };
            let _ = write!(
                l3,
                "MISS:{} ARENA:{}K {} POS:({:.0},{:.0},{:.0})",
                missed_frames, arena_hw_kb, csv_tag, cam_pos[0], cam_pos[1], cam_pos[2]
            );
            overlay::Profiler::draw_text(4, 24, 0xFFAA_FFAA, l3.as_str());
        }

        let ge_start_us = sys::sceKernelGetSystemTimeLow();
        sys::sceGuFinish();
        sys::sceGuSync(GuSyncMode::Finish, GuSyncBehavior::Wait);
        let ge_end_us = GE_FINISH_US.load(Ordering::Relaxed);
        last_ge_ms = us_to_ms(elapsed_us(ge_start_us, ge_end_us));

        while (sys::sceDisplayGetVcount().wrapping_sub(next_vblank) as i32) < 0 {
            sys::sceDisplayWaitVblankStart();
        }
        let now_vcount = sys::sceDisplayGetVcount();
        let vblanks = now_vcount.wrapping_sub(last_vcount);
        if frame_idx > 0 && vblanks >= 3 {
            missed_frames += 1;
        }
        last_vcount = now_vcount;
        next_vblank = now_vcount.wrapping_add(VBLANKS_PER_FRAME);

        sys::sceGuSwapBuffers();

        #[cfg(feature = "profiler")]
        {
            profiler.record(FrameSample {
                frame: frame_idx,
                vblanks,
                cpu_sim_ms,
                cpu_ai_ms: 0.0,
                cpu_script_ms: 0.0,
                cpu_list_ms,
                ge_ms: last_ge_ms,
                triangles: triangles_drawn,
                far_tile_triangles,
                texture_changes,
                cpu_audio_ms: 0.0,
                audio_voices: 0,
                audio_underruns: 0,
                arena_high_water_kb: arena_hw_kb,
            });
            if frame_idx == 1 {
                use core::fmt::Write;
                let mut info = halo_prof::StackBuf::<256>::new();
                let _ = writeln!(
                    info,
                    "full_40mb={} vfpu_ok={} vram_fb_kb={} vram_tex_kb={} tex_cached={} pack_len={} triangles={} far_tris={} tex_changes={} cam_path={} arena_hw_kb={}",
                    boot_mem.full_40mb,
                    vfpu_ok,
                    vram_kb,
                    tex_vram_used_bytes / 1024,
                    tex_cached_count,
                    pack_len.unwrap_or(0),
                    triangles_drawn,
                    far_tile_triangles,
                    texture_changes,
                    cam_path_len,
                    arena_hw_kb
                );
                unsafe {
                    sys::sceIoMkdir(b"ms0:/PSP/GAME/HALO/perf\0".as_ptr(), 0o777);
                    let fd = sys::sceIoOpen(
                        b"ms0:/PSP/GAME/HALO/perf/boot_status.txt\0".as_ptr(),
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
            let save_now = pressed.contains(CtrlButtons::START)
                || profiler.recorded_count() == 60
                || (!profiler.is_written() && profiler.recorded_count() >= overlay::MAX_CAPTURE_FRAMES);
            if save_now {
                let path: &[u8] = if show_pack {
                    b"ms0:/PSP/GAME/HALO/perf/b30a.csv\0"
                } else {
                    b"ms0:/PSP/GAME/HALO/perf/triangle.csv\0"
                };
                profiler.write_csv(path);
            }
        }

        frame_idx = frame_idx.wrapping_add(1);
    }
}
