//! Authentic `ui.map` asset loader, 2D Bungie UI sprite renderer, and live 3D Halo Ringworld
//! menu background renderer (Phase 10A).
//!
//! Loads `ms0:/PSP/GAME/HALO/packs/ui/ui.hpak` (~984 KB) once at boot into `mission_arena`
//! so Bungie fonts (`ui\large_ui`, `ui\small_ui`), UI art (`halo_logo`, `difficulty_options`,
//! `sp_levels`, `list_field`, `list_item_bkd`), and the 3D Halo Ringworld (`scenery\halo\halo`
//! + `sky\sky_ui\sky_ui`) are permanently available with zero Memory Stick stalls.

use core::ffi::c_void;
use core::ptr;
use halo_menu::MenuScreen;
use halo_prof::Arena;
use halo_sim::sim_sin_cos;
use pack_format::ui_pack::{
    parse_ui_header, ui_font_glyphs, ui_font_pixels, ui_mesh_verts, ui_meshes,
    ui_scene_texture_pixels, ui_scene_textures, ui_sprite_by_id, UiFontDesc, UiGlyph, UiPackHeader,
    UiSpriteDesc, UiSpriteId, UI_BLEND_ADDITIVE, UI_BLEND_ALPHA, UI_FMT_RGB565, UI_MESH_RING,
    UI_MESH_SKY,
};
use psp::sys::{
    self, BlendFactor, BlendOp, ClutPixelFormat, GuPrimitive, GuState, IoOpenFlags, IoWhence,
    MatrixMode, MipmapLevel, ScePspFMatrix4, ScePspFVector3, ScePspFVector4, TextureColorComponent,
    TextureEffect, TextureFilter, TexturePixelFormat, GuTexWrapMode, VertexType,
};

#[repr(C, align(16))]
struct AlignedHaloHandheldLogo([u8; 66560]);

/// 512x128 PsmT8 + 256-entry ABGR8888 CLUT transparent metallic "HALO HANDHELD" main menu logo.
static HALO_HANDHELD_LOGO: AlignedHaloHandheldLogo =
    AlignedHaloHandheldLogo(*include_bytes!("../assets/halo_handheld_logo.bin"));

static mut UI_PACK_PTR: *const u8 = ptr::null();
static mut UI_PACK_LEN: usize = 0;

#[repr(C)]
#[derive(Clone, Copy)]
struct TexSpriteVert {
    u: i16,
    v: i16,
    color: u32,
    x: i16,
    y: i16,
    z: i16,
    _pad: i16,
}

pub fn init_ui_assets(arena: &mut Arena) -> bool {
    unsafe {
        if !UI_PACK_PTR.is_null() {
            return true;
        }
        let fd = sys::sceIoOpen(
            b"ms0:/PSP/GAME/HALO/packs/ui/ui.hpak\0".as_ptr(),
            IoOpenFlags::RD_ONLY,
            0o777,
        );
        if fd.0 < 0 {
            return false;
        }
        let fsize = sys::sceIoLseek(fd, 0, IoWhence::End);
        sys::sceIoLseek(fd, 0, IoWhence::Set);
        if fsize <= 0 || (fsize as usize) > 2 * 1024 * 1024 {
            sys::sceIoClose(fd);
            return false;
        }
        let sz = fsize as usize;
        let Ok(raw_ptr) = arena.alloc_aligned(sz, 16) else {
            sys::sceIoClose(fd);
            return false;
        };
        let mut off = 0usize;
        while off < sz {
            let chunk = (sz - off).min(65536);
            let n = sys::sceIoRead(fd, raw_ptr.add(off) as *mut c_void, chunk as u32);
            if n <= 0 {
                break;
            }
            off += n as usize;
        }
        sys::sceIoClose(fd);
        if off != sz {
            return false;
        }
        let slice = core::slice::from_raw_parts(raw_ptr as *const u8, sz);
        if parse_ui_header(slice).is_none() {
            return false;
        }
        sys::sceKernelDcacheWritebackAll();
        UI_PACK_PTR = raw_ptr as *const u8;
        UI_PACK_LEN = sz;
        true
    }
}

pub fn is_loaded() -> bool {
    unsafe { !UI_PACK_PTR.is_null() && UI_PACK_LEN > 0 }
}

fn ui_slice() -> Option<(&'static [u8], &'static UiPackHeader)> {
    unsafe {
        if UI_PACK_PTR.is_null() || UI_PACK_LEN == 0 {
            return None;
        }
        let s = core::slice::from_raw_parts(UI_PACK_PTR, UI_PACK_LEN);
        let h = parse_ui_header(s)?;
        Some((s, h))
    }
}

/// Access cooked Bungie UI font (`large = true` -> `ui\large_ui`, `false` -> `ui\small_ui`).
pub fn font_desc(large: bool) -> Option<(&'static UiFontDesc, &'static [UiGlyph], &'static [u8])> {
    let (bytes, hdr) = ui_slice()?;
    let idx = if large { 0 } else { 1 };
    let desc = &hdr.fonts[idx];
    let glyphs = ui_font_glyphs(bytes, desc)?;
    let pixels = ui_font_pixels(bytes, desc)?;
    Some((desc, glyphs, pixels))
}

unsafe fn bind_ui_tex(sp: &UiSpriteDesc, pixels: &[u8], wrap_repeat: bool) {
    let fmt = if sp.fmt == UI_FMT_RGB565 {
        TexturePixelFormat::Psm5650
    } else {
        TexturePixelFormat::Psm4444
    };
    sys::sceGuTexMode(fmt, 0, 0, 0);
    sys::sceGuTexImage(
        MipmapLevel::None,
        sp.width as i32,
        sp.height as i32,
        sp.width as i32,
        pixels.as_ptr() as *const c_void,
    );
    sys::sceGuTexFunc(TextureEffect::Modulate, TextureColorComponent::Rgba);
    sys::sceGuTexFilter(TextureFilter::Linear, TextureFilter::Linear);
    if wrap_repeat {
        sys::sceGuTexWrap(GuTexWrapMode::Repeat, GuTexWrapMode::Repeat);
    } else {
        sys::sceGuTexWrap(GuTexWrapMode::Clamp, GuTexWrapMode::Clamp);
    }
}

/// Draw a 2D Bungie UI sprite in screen coordinates `(x0, y0) -> (x1, y1)` using 64px vertical
/// cache-friendly slices (PSP GE 2D texture-cache best practice).
pub unsafe fn draw_ui_sprite(
    id: UiSpriteId,
    x0: i16,
    y0: i16,
    x1: i16,
    y1: i16,
    tint_abgr: u32,
) -> bool {
    let Some((bytes, hdr)) = ui_slice() else {
        return false;
    };
    let Some((sp, pixels)) = ui_sprite_by_id(bytes, hdr, id) else {
        return false;
    };
    let dst_w = (x1 - x0) as i32;
    if dst_w <= 0 || y1 <= y0 {
        return false;
    }

    sys::sceGuDisable(GuState::DepthTest);
    sys::sceGuDisable(GuState::CullFace);
    sys::sceGuDisable(GuState::Fog);
    sys::sceGuEnable(GuState::Texture2D);
    if sp.fmt == UI_FMT_RGB565 && (tint_abgr >> 24) == 0xFF {
        sys::sceGuDisable(GuState::Blend);
    } else {
        sys::sceGuEnable(GuState::Blend);
        sys::sceGuBlendFunc(
            BlendOp::Add,
            BlendFactor::SrcAlpha,
            BlendFactor::OneMinusSrcAlpha,
            0,
            0,
        );
    }
    bind_ui_tex(sp, pixels, false);

    // Slice horizontally in 64-pixel destination strips for peak GE texture-cache locality
    let strips = ((dst_w + 63) / 64).max(1) as usize;
    let verts = sys::sceGuGetMemory((strips * 2 * core::mem::size_of::<TexSpriteVert>()) as i32)
        as *mut TexSpriteVert;
    if verts.is_null() {
        return false;
    }
    let tw = sp.width as i32;
    let th = sp.height as i16;
    for s in 0..strips {
        let sx0 = x0 as i32 + (s as i32) * 64;
        let sx1 = (sx0 + 64).min(x1 as i32);
        let u0 = (((sx0 - x0 as i32) * tw) / dst_w) as i16;
        let u1 = (((sx1 - x0 as i32) * tw) / dst_w) as i16;
        verts.add(s * 2).write(TexSpriteVert {
            u: u0,
            v: 0,
            color: tint_abgr,
            x: sx0 as i16,
            y: y0,
            z: 0,
            _pad: 0,
        });
        verts.add(s * 2 + 1).write(TexSpriteVert {
            u: u1,
            v: th,
            color: tint_abgr,
            x: sx1 as i16,
            y: y1,
            z: 0,
            _pad: 0,
        });
    }
    sys::sceGuDrawArray(
        GuPrimitive::Sprites,
        VertexType::TEXTURE_16BIT
            | VertexType::COLOR_8888
            | VertexType::VERTEX_16BIT
            | VertexType::TRANSFORM_2D,
        (strips * 2) as i32,
        ptr::null(),
        verts as *const c_void,
    );
    sys::sceGuDisable(GuState::Blend);
    sys::sceGuDisable(GuState::Texture2D);
    sys::sceGuEnable(GuState::DepthTest);
    sys::sceGuEnable(GuState::CullFace);
    true
}

/// Draw the embedded metallic transparent "HALO HANDHELD" title logo cleanly over the 3D Halo Ringworld.
pub unsafe fn draw_halo_handheld_logo(
    x0: i16,
    y0: i16,
    x1: i16,
    y1: i16,
    tint_abgr: u32,
) -> bool {
    let dst_w = (x1 - x0) as i32;
    if dst_w <= 0 || y1 <= y0 {
        return false;
    }
    sys::sceGuDisable(GuState::DepthTest);
    sys::sceGuDisable(GuState::CullFace);
    sys::sceGuDisable(GuState::Fog);
    sys::sceGuEnable(GuState::Texture2D);
    sys::sceGuEnable(GuState::Blend);
    sys::sceGuBlendFunc(
        BlendOp::Add,
        BlendFactor::SrcAlpha,
        BlendFactor::OneMinusSrcAlpha,
        0,
        0,
    );

    let base = HALO_HANDHELD_LOGO.0.as_ptr();
    let clut_ptr = base as *const c_void;
    let pix_ptr = base.add(1024) as *const c_void;
    sys::sceGuClutMode(ClutPixelFormat::Psm8888, 0, 0xFF, 0);
    sys::sceGuClutLoad(32, clut_ptr);
    sys::sceGuTexMode(TexturePixelFormat::PsmT8, 0, 0, 0);
    sys::sceGuTexImage(MipmapLevel::None, 512, 128, 512, pix_ptr);
    sys::sceGuTexFunc(TextureEffect::Modulate, TextureColorComponent::Rgba);
    sys::sceGuTexFilter(TextureFilter::Linear, TextureFilter::Linear);
    sys::sceGuTexWrap(GuTexWrapMode::Clamp, GuTexWrapMode::Clamp);

    let strips = ((dst_w + 63) / 64).max(1) as usize;
    let verts = sys::sceGuGetMemory((strips * 2 * core::mem::size_of::<TexSpriteVert>()) as i32)
        as *mut TexSpriteVert;
    if verts.is_null() {
        return false;
    }
    for s in 0..strips {
        let sx0 = x0 as i32 + (s as i32) * 64;
        let sx1 = (sx0 + 64).min(x1 as i32);
        let u0 = (((sx0 - x0 as i32) * 512) / dst_w) as i16;
        let u1 = (((sx1 - x0 as i32) * 512) / dst_w) as i16;
        verts.add(s * 2).write(TexSpriteVert {
            u: u0,
            v: 0,
            color: tint_abgr,
            x: sx0 as i16,
            y: y0,
            z: 0,
            _pad: 0,
        });
        verts.add(s * 2 + 1).write(TexSpriteVert {
            u: u1,
            v: 128,
            color: tint_abgr,
            x: sx1 as i16,
            y: y1,
            z: 0,
            _pad: 0,
        });
    }
    sys::sceGuDrawArray(
        GuPrimitive::Sprites,
        VertexType::TEXTURE_16BIT
            | VertexType::COLOR_8888
            | VertexType::VERTEX_16BIT
            | VertexType::TRANSFORM_2D,
        (strips * 2) as i32,
        ptr::null(),
        verts as *const c_void,
    );
    sys::sceGuDisable(GuState::Blend);
    sys::sceGuDisable(GuState::Texture2D);
    sys::sceGuEnable(GuState::DepthTest);
    sys::sceGuEnable(GuState::CullFace);
    true
}

fn norm3(v: [f32; 3]) -> [f32; 3] {
    let l2 = v[0] * v[0] + v[1] * v[1] + v[2] * v[2];
    if l2 <= 1e-10 {
        return [1.0, 0.0, 0.0];
    }
    let inv = 1.0 / psp_math::sqrtf_approx(l2);
    [v[0] * inv, v[1] * inv, v[2] * inv]
}

fn cross3(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

fn dot3(a: [f32; 3], b: [f32; 3]) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

/// Build an exact right-handed look-at View matrix (`rust-psp`'s `sceGumLookAt` has an upstream bug).
fn build_look_at(eye: [f32; 3], target: [f32; 3], up_hint: [f32; 3]) -> ScePspFMatrix4 {
    let fwd = norm3([target[0] - eye[0], target[1] - eye[1], target[2] - eye[2]]);
    let right = norm3(cross3(fwd, up_hint));
    let up = cross3(right, fwd);
    ScePspFMatrix4 {
        x: ScePspFVector4 { x: right[0], y: up[0], z: -fwd[0], w: 0.0 },
        y: ScePspFVector4 { x: right[1], y: up[1], z: -fwd[1], w: 0.0 },
        z: ScePspFVector4 { x: right[2], y: up[2], z: -fwd[2], w: 0.0 },
        w: ScePspFVector4 {
            x: -dot3(right, eye),
            y: -dot3(up, eye),
            z: dot3(fwd, eye),
            w: 1.0,
        },
    }
}

/// Render the iconic rotating 3D Halo Ringworld (`scenery\halo\halo`) + Space/Threshold/Basis sky
/// (`sky\sky_ui\sky_ui`) behind the Frontend menus. Returns `(triangles_drawn, texture_changes)`.
pub unsafe fn render_ui_ringworld(frame_tick: u32, screen: MenuScreen) -> (u32, u32) {
    let Some((bytes, hdr)) = ui_slice() else {
        return (0, 0);
    };
    let textures = ui_scene_textures(bytes, hdr);
    let meshes = ui_meshes(bytes, hdr);
    if meshes.is_empty() || textures.is_empty() {
        return (0, 0);
    }

    // Subtle cinematic orbital drift & screen-dependent camera angle (like Xbox Halo CE's UI camera!)
    let t = (frame_tick as f32) * (1.0 / 30.0);
    let (s_drift, c_drift) = sim_sin_cos(t * 0.14);
    let (s_pan, _) = sim_sin_cos(t * 0.09);

    // Target subtle shifts per menu screen so switching screens pans smoothly across the Ringworld!
    let (screen_ox, screen_oy, screen_oz, target_bias_z) = match screen {
        MenuScreen::MissionSelect => (2.2f32, -0.4f32, 1.8f32, -1.5f32),
        MenuScreen::DifficultySelect => (-1.6f32, 0.8f32, 2.4f32, 1.0f32),
        MenuScreen::ControlsMenu | MenuScreen::ControlsSubmenu => (1.2f32, 1.2f32, -1.2f32, 0.5f32),
        _ => (0.0f32, 0.0f32, 0.0f32, 0.0f32),
    };

    // Camera positioned near Halo's sweeping arc looking toward Threshold & the Ring horizon
    let cam_eye = [
        -1.5 + s_drift * 2.2 + screen_ox,
        -3.2 + s_pan * 1.4 + screen_oy,
        -2.0 + c_drift * 1.8 + screen_oz,
    ];
    let cam_target = [
        hdr.ring_pos[0] * 0.72,
        hdr.ring_pos[1] + 2.4,
        hdr.ring_pos[2] * 0.45 + target_bias_z,
    ];
    let view_mat = build_look_at(cam_eye, cam_target, [0.0, 0.18, 1.0]);

    sys::sceGumMatrixMode(MatrixMode::Projection);
    sys::sceGumLoadIdentity();
    sys::sceGumPerspective(62.0, 480.0 / 272.0, 0.25, 160.0);

    sys::sceGumMatrixMode(MatrixMode::View);
    sys::sceGumLoadMatrix(&view_mat);

    sys::sceGuDisable(GuState::Fog);
    sys::sceGuDisable(GuState::CullFace);
    sys::sceGuEnable(GuState::Texture2D);

    let mut tris_drawn = 0u32;
    let mut tex_changes = 0u32;

    // Pass 1: Space starfield, Galaxy band, Threshold gas giant & Basis moon (`sky\sky_ui\sky_ui`)
    // Scaled by 0.002 so the 20,400-unit sky dome sits cleanly at ~40.8 units with depth disabled.
    sys::sceGuDisable(GuState::DepthTest);
    sys::sceGuDepthMask(1);
    sys::sceGumMatrixMode(MatrixMode::Model);
    sys::sceGumLoadIdentity();
    let sky_t = ScePspFVector3 { x: cam_eye[0], y: cam_eye[1], z: cam_eye[2] };
    let sky_s = ScePspFVector3 { x: 0.002, y: 0.002, z: 0.002 };
    sys::sceGumTranslate(&sky_t);
    sys::sceGumRotateZ(t * 0.008);
    sys::sceGumScale(&sky_s);

    for part in meshes {
        if part.kind != UI_MESH_SKY {
            continue;
        }
        let Some(td) = textures.get(part.tex_index as usize) else {
            continue;
        };
        let Some(px) = ui_scene_texture_pixels(bytes, td) else {
            continue;
        };
        let verts = ui_mesh_verts(bytes, part);
        if verts.len() < 3 {
            continue;
        }
        match part.blend {
            UI_BLEND_ADDITIVE => {
                sys::sceGuEnable(GuState::Blend);
                sys::sceGuBlendFunc(BlendOp::Add, BlendFactor::SrcAlpha, BlendFactor::Fix, 0, 0xFFFF_FFFF);
            }
            UI_BLEND_ALPHA => {
                sys::sceGuEnable(GuState::Blend);
                sys::sceGuBlendFunc(BlendOp::Add, BlendFactor::SrcAlpha, BlendFactor::OneMinusSrcAlpha, 0, 0);
            }
            _ => {
                sys::sceGuDisable(GuState::Blend);
            }
        }
        bind_ui_tex(td, px, true);
        tex_changes += 1;
        sys::sceGumDrawArray(
            GuPrimitive::Triangles,
            VertexType::TEXTURE_32BITF
                | VertexType::COLOR_8888
                | VertexType::VERTEX_32BITF
                | VertexType::TRANSFORM_3D,
            verts.len() as i32,
            ptr::null(),
            verts.as_ptr() as *const c_void,
        );
        tris_drawn += (verts.len() / 3) as u32;
    }

    // Pass 2: Giant rotating 3D Halo Ringworld (`scenery\halo\halo` at `scnr` placement!)
    sys::sceGuEnable(GuState::DepthTest);
    sys::sceGuDepthMask(0);
    sys::sceGumMatrixMode(MatrixMode::Model);
    sys::sceGumLoadIdentity();
    let rpos = ScePspFVector3 { x: hdr.ring_pos[0], y: hdr.ring_pos[1], z: hdr.ring_pos[2] };
    sys::sceGumTranslate(&rpos);
    // Authentic `scnr` tilt + gentle continuous orbital rotation around Halo's ring axis (local Y)
    sys::sceGumRotateZ(hdr.ring_ypr[0]);
    sys::sceGumRotateX(hdr.ring_ypr[2] + 0.12);
    sys::sceGumRotateY(t * 0.055);

    for part in meshes {
        if part.kind != UI_MESH_RING {
            continue;
        }
        let Some(td) = textures.get(part.tex_index as usize) else {
            continue;
        };
        let Some(px) = ui_scene_texture_pixels(bytes, td) else {
            continue;
        };
        let verts = ui_mesh_verts(bytes, part);
        if verts.len() < 3 {
            continue;
        }
        if part.blend == UI_BLEND_ALPHA {
            sys::sceGuEnable(GuState::Blend);
            sys::sceGuBlendFunc(BlendOp::Add, BlendFactor::SrcAlpha, BlendFactor::OneMinusSrcAlpha, 0, 0);
            sys::sceGuDepthMask(1);
        } else {
            sys::sceGuDisable(GuState::Blend);
            sys::sceGuDepthMask(0);
        }
        bind_ui_tex(td, px, true);
        tex_changes += 1;
        sys::sceGumDrawArray(
            GuPrimitive::Triangles,
            VertexType::TEXTURE_32BITF
                | VertexType::COLOR_8888
                | VertexType::VERTEX_32BITF
                | VertexType::TRANSFORM_3D,
            verts.len() as i32,
            ptr::null(),
            verts.as_ptr() as *const c_void,
        );
        tris_drawn += (verts.len() / 3) as u32;
    }

    sys::sceGuDepthMask(0);
    sys::sceGuDisable(GuState::Blend);
    sys::sceGuEnable(GuState::CullFace);
    (tris_drawn, tex_changes)
}
