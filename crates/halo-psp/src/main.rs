//! halo-psp: Phase 0 (GU 816 KB VRAM, frame pacing, GE timing, 40 MB boot map, profiler overlay/CSV)
//! + Phase 1.3-1.4 (in-place HPAK level section renderer with fly camera and hardware fog).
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
use psp_math::{Mat4, Vec3, Vec4};
use memory::BootMemory;
use pack_format::{cluster_vertices, cluster_visible, pack_clusters, parse_header, PackCluster, ViewConfig};
use psp::sys::{
    self, ClearBuffer, CtrlButtons, CtrlMode, DepthFunc, DisplayPixelFormat, FrontFaceDirection,
    GuCallbackId, GuContextType, GuPrimitive, GuState, GuSyncBehavior, GuSyncMode, IoOpenFlags,
    MatrixMode, SceCtrlData, ScePspFVector3, ShadingModel, TexturePixelFormat, VertexType,
};
use psp::vram_alloc::get_vram_allocator;

psp::module!("halo_psp", 1, 0);

const SCREEN_WIDTH: u32 = 480;
const SCREEN_HEIGHT: u32 = 272;
const BUF_WIDTH: u32 = 512;
const VBLANKS_PER_FRAME: u32 = 2; // 60 Hz / 2 = 30 fps

/// GE finish callback timestamp (microseconds, Step 0.6).
static GE_FINISH_US: AtomicU32 = AtomicU32::new(0);

extern "C" fn ge_finish_callback(_id: i32, _arg: *mut c_void) {
    let now = unsafe { sys::sceKernelGetSystemTimeLow() };
    GE_FINISH_US.store(now, Ordering::Relaxed);
}

#[repr(C, align(16))]
#[derive(Clone, Copy)]
struct TriVert {
    color: u32,
    x: f32,
    y: f32,
    z: f32,
}

static TEST_TRI: [TriVert; 3] = [
    TriVert { color: 0xFF00_00FF, x:  0.0, y:  0.7, z: -2.0 },
    TriVert { color: 0xFF00_FF00, x:  0.7, y: -0.7, z: -2.0 },
    TriVert { color: 0xFFFF_0000, x: -0.7, y: -0.7, z: -2.0 },
];

/// Fast `no_std` sin/cos approximations for camera yaw/pitch.
fn sin_cos(mut x: f32) -> (f32, f32) {
    const PI: f32 = core::f32::consts::PI;
    const TWO_PI: f32 = core::f32::consts::TAU;
    while x > PI {
        x -= TWO_PI;
    }
    while x < -PI {
        x += TWO_PI;
    }
    // Bhaskara/cubic accurate sin(x)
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

/// Try loading a `.hpak` file straight into `dst` (zero parsing, in-place).
fn try_load_pack(dst: &mut [u8]) -> Option<usize> {
    const CANDIDATES: &[&[u8]] = &[
        b"ms0:/PSP/GAME/HALO/packs/b30/bsp0.hpak\0",
        b"bsp0.hpak\0",
        b"packs/b30/bsp0.hpak\0",
    ];
    for path in CANDIDATES {
        unsafe {
            let fd = sys::sceIoOpen(path.as_ptr(), IoOpenFlags::RD_ONLY, 0);
            if fd.0 < 0 {
                continue;
            }
            let n = sys::sceIoRead(fd, dst.as_mut_ptr() as *mut c_void, dst.len() as u32);
            sys::sceIoClose(fd);
            if n > 40 && parse_header(&dst[..n as usize]).is_some() {
                sys::sceKernelDcacheWritebackRange(dst.as_ptr() as *const c_void, n as u32);
                return Some(n as usize);
            }
        }
    }
    None
}


/// 6-plane camera frustum built directly from eye/fwd/right/up/fov/aspect/near/far (Step 1.6).
struct Frustum {
    /// Each plane `(nx, ny, nz, d)` has inward-pointing normal; point is inside if `dot(n, p) + d >= 0`.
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

        // Side & vertical plane inward normals
        let left_n = [
            fwd[0] * half_tan_x + right[0],
            fwd[1] * half_tan_x + right[1],
            fwd[2] * half_tan_x + right[2],
        ];
        let right_n = [
            fwd[0] * half_tan_x - right[0],
            fwd[1] * half_tan_x - right[1],
            fwd[2] * half_tan_x - right[2],
        ];
        let bottom_n = [
            fwd[0] * half_tan_y + up[0],
            fwd[1] * half_tan_y + up[1],
            fwd[2] * half_tan_y + up[2],
        ];
        let top_n = [
            fwd[0] * half_tan_y - up[0],
            fwd[1] * half_tan_y - up[1],
            fwd[2] * half_tan_y - up[2],
        ];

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

    /// Returns true if the AABB intersects or is inside all 6 frustum planes.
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

fn psp_main() {
    unsafe { psp_main_inner() }
}

unsafe fn psp_main_inner() {
    psp::enable_home_button();

    // Reserve boot memory map (Step 0.11: 40 MB with MEMSIZE=1)
    let mut boot_mem = match BootMemory::reserve() {
        Some(m) => m,
        None => {
            psp::dprintln!("FATAL: failed to reserve boot memory");
            sys::sceKernelSleepThreadCB();
            return;
        }
    };

    // Step 0.10 startup sanity check: verify VFPU and scalar matrix paths agree within 1e-5
    let vfpu_ok = {
        let a = Mat4::from_translation(Vec3::new(1.5, -2.25, 3.75));
        let b = Mat4::from_scale(Vec3::new(2.0, 0.5, 4.0));
        let ms = a.mul_scalar(&b);
        let mv = a.mul_vfpu(&b);
        let vs = ms.transform_vec4_scalar(Vec4::new(3.0, -4.0, 5.0, 1.0));
        let vv = mv.transform_vec4_vfpu(Vec4::new(3.0, -4.0, 5.0, 1.0));
        (vs.x - vv.x).abs() < 1e-5 && (vs.y - vv.y).abs() < 1e-5 && (vs.z - vv.z).abs() < 1e-5
    };
    let _ = vfpu_ok;

    // Debug test allocation of 64 KiB in mission arena so arena_high_water_kb reports real use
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

    // Try loading Phase 1 b30 outdoor BSP pack straight into Section Slot A
    let pack_len = try_load_pack(boot_mem.section_slot_a.as_mut_slice());
    let mut show_pack = pack_len.is_some();

    // Controller setup (analog stick enabled)
    sys::sceCtrlSetSamplingCycle(0);
    sys::sceCtrlSetSamplingMode(CtrlMode::Analog);

    // VRAM allocation: 2x 16-bit color (Psm5650) + 1x 16-bit depth (Psm4444) = 816 KB (Step 0.3)
    let vram = get_vram_allocator().unwrap();
    let fbp0 = vram.alloc_texture_pixels(BUF_WIDTH, SCREEN_HEIGHT, TexturePixelFormat::Psm5650);
    let fbp1 = vram.alloc_texture_pixels(BUF_WIDTH, SCREEN_HEIGHT, TexturePixelFormat::Psm5650);
    let zbp = vram.alloc_texture_pixels(BUF_WIDTH, SCREEN_HEIGHT, TexturePixelFormat::Psm4444);
    let vram_kb = (fbp0.len() + fbp1.len() + zbp.len()) / 1024;

    // Split display block into two 1 MB display lists for double-buffered CPU/GE overlap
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
    sys::sceGuSetCallback(GuCallbackId::Finish, Some(ge_finish_callback));
    sys::sceGuFinish();
    sys::sceGuSync(GuSyncMode::Finish, GuSyncBehavior::Wait);
    sys::sceDisplayWaitVblankStart();
    sys::sceGuDisplay(true);

    // Fly camera overlooking The Silent Cartographer beach (Z-up Halo world units)
    let mut cam_pos = [14.0f32, -26.0f32, 12.0f32];
    let mut cam_yaw = 2.2f32;
    let mut cam_pitch = -0.25f32;
    let mut fog_enabled = true;
    let mut prev_buttons = CtrlButtons::empty();

    let mut frame_idx: u32 = 0;
    let mut missed_frames: u32 = 0;
    let mut last_vcount = sys::sceDisplayGetVcount();
    let mut next_vblank = last_vcount.wrapping_add(VBLANKS_PER_FRAME);
    let mut last_ge_ms: f32 = 0.0;

    loop {
        let t_sim_start = sys::sceKernelGetSystemTimeLow();

        // Read controller
        let mut pad = SceCtrlData::default();
        sys::sceCtrlReadBufferPositive(&mut pad, 1);
        let pressed = pad.buttons & !prev_buttons;
        prev_buttons = pad.buttons;

        // D-pad Down toggles between HPAK level view and Phase 0 test triangle
        if pressed.contains(CtrlButtons::DOWN) && pack_len.is_some() {
            show_pack = !show_pack;
        }
        if pressed.contains(CtrlButtons::RIGHT) {
            fog_enabled = !fog_enabled;
        }

        // Step 0.5 debug stall: hold Select to inject ~40 ms CPU delay -> vblanks = 3
        if pad.buttons.contains(CtrlButtons::SELECT) {
            let stall_start = sys::sceKernelGetSystemTimeLow();
            while elapsed_us(stall_start, sys::sceKernelGetSystemTimeLow()) < 40_000 {}
        }

        // Analog stick look + face buttons move (PLAN.md default controls)
        let sx = (pad.lx as f32 - 128.0) / 128.0;
        let sy = (pad.ly as f32 - 128.0) / 128.0;
        if sx.abs() > 0.18 {
            cam_yaw -= sx * 0.055;
        }
        if sy.abs() > 0.18 {
            cam_pitch = (cam_pitch - sy * 0.045).clamp(-1.35, 1.35);
        }
        let (syaw, cyaw) = sin_cos(cam_yaw);
        let (spitch, cpitch) = sin_cos(cam_pitch);
        let fwd = [cyaw * cpitch, syaw * cpitch, spitch];
        let right = [syaw, -cyaw, 0.0];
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

        let t_sim_end = sys::sceKernelGetSystemTimeLow();
        let cpu_sim_ms = us_to_ms(elapsed_us(t_sim_start, t_sim_end));

        // Display list build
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
        // Halo CE Blam! engine: 1 world unit = 10 feet = 3.048 meters.
        const METERS_PER_WU: f32 = 3.048;
        let far_plane = view_cfg.far_plane / METERS_PER_WU;
        let fog_start = view_cfg.fog_start / METERS_PER_WU;
        sys::sceGumPerspective(65.0, 480.0 / 272.0, 0.1, far_plane);

        // Build 6-plane camera frustum (tan(32.5 deg) = 0.63707)
        let cam_up = [
            right[1] * fwd[2] - right[2] * fwd[1],
            right[2] * fwd[0] - right[0] * fwd[2],
            right[0] * fwd[1] - right[1] * fwd[0],
        ];
        let frustum = Frustum::from_camera(
            cam_pos,
            fwd,
            right,
            cam_up,
            0.63707,
            480.0 / 272.0,
            0.1,
            far_plane,
        );

        let mut triangles_drawn: u32 = 0;

        if show_pack {
            if fog_enabled {
                sys::sceGuEnable(GuState::Fog);
                sys::sceGuFog(fog_start, far_plane, sky_abgr);
            } else {
                sys::sceGuDisable(GuState::Fog);
            }
            sys::sceGuDisable(GuState::Texture2D);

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

            let bytes = &boot_mem.section_slot_a.as_slice()[..pack_len.unwrap()];
            if let Some(hdr) = parse_header(bytes) {
                if let Some(clusters) = pack_clusters(bytes, hdr) {
                    let cam_cl = find_camera_cluster(clusters, cam_pos);
                    let vis_table = if hdr.visibility_offset != 0 {
                        bytes.get(hdr.visibility_offset as usize..).unwrap_or(&[])
                    } else {
                        &[]
                    };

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
                        // 6-plane view frustum + far-plane AABB cull (Step 1.6-1.7)
                        if !frustum.intersects_aabb(cl.aabb_min, cl.aabb_max) {
                            continue;
                        }

                        if let Some(verts) = cluster_vertices(bytes, cl) {
                            sys::sceGumMatrixMode(MatrixMode::Model);
                            sys::sceGumLoadIdentity();
                            let trans = ScePspFVector3 {
                                x: cl.center[0],
                                y: cl.center[1],
                                z: cl.center[2],
                            };
                            // GE interprets VERTEX_16BIT signed ints as normalized [-1, +1) (divided by 32768)
                            let scl = ScePspFVector3 {
                                x: cl.scale[0],
                                y: cl.scale[1],
                                z: cl.scale[2],
                            };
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
                            triangles_drawn += (verts.len() / 3) as u32;
                        }
                    }
                }
            }
        } else {
            // Phase 0 Step 0.3: clean double-buffered test triangle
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
            let mode = if show_pack { "B30A" } else { "TRI" };
            let mem = if boot_mem.full_40mb { "40M" } else { "FB" };
            let _ = write!(
                l1,
                "HALO-PSP [{}] MEM:{} VRAM:{}K F:{}",
                mode, mem, vram_kb, frame_idx
            );
            overlay::Profiler::draw_text(4, 4, 0xFF00_FFFF, l1.as_str());

            let mut l2 = halo_prof::StackBuf::<64>::new();
            let _ = write!(
                l2,
                "SIM:{:.2}ms LIST:{:.2}ms GE:{:.2}ms TRIS:{}",
                cpu_sim_ms, cpu_list_ms, last_ge_ms, triangles_drawn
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

        // Step 0.5 frame pacing: swap every 2 vblanks (30 fps)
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
                far_tile_triangles: 0,
                texture_changes: 0,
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
                    "full_40mb={} vfpu_ok={} vram_kb={} pack_len={} triangles={} arena_hw_kb={}",
                    boot_mem.full_40mb, vfpu_ok, vram_kb, pack_len.unwrap_or(0), triangles_drawn, arena_hw_kb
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
