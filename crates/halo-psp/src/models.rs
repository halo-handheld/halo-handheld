//! Phase 2.7 + Phase 3 renderer: shared.hpak loader, VRAM cache for CLUT8 (weapons) & CLUT4 (characters),
//! real Xbox FP weapon models, projectile models, 20 animated Covenant enemies, blob shadows, and particles.
use core::ffi::c_void;
use core::ptr;
use halo_sim::{sim_sin_cos, Biped, ProjectileKind, WeaponKind, World};
use pack_format::{
    model_part_vertices, model_parts, parse_shared_header, shared_models, shared_textures, ModelId,
    PackModel, PackModelTexture, SurfacePreset,
};
use psp::sys::{
    self, BlendFactor, BlendOp, ClutPixelFormat, GuPrimitive, GuState, MatrixMode, MipmapLevel,
    ScePspFVector3, TextureColorComponent, TextureEffect, TexturePixelFormat, VertexType,
};
use psp::vram_alloc::SimpleVramAllocator;

pub const MAX_SHARED_TEXTURES: usize = 64;

#[repr(C, align(16))]
#[derive(Clone, Copy)]
struct SimpleVert {
    color: u32,
    x: f32,
    y: f32,
    z: f32,
}

/// Round octagon blob shadow (6 triangles around origin on Z = +0.02, Step 3.9).
static SHADOW_BLOB: [SimpleVert; 18] = {
    let c = SimpleVert { color: 0x9000_0000, x: 0.0, y: 0.0, z: 0.02 };
    let r = 0.28f32;
    let p0 = SimpleVert { color: 0x0000_0000, x: r, y: 0.0, z: 0.02 };
    let p1 = SimpleVert { color: 0x0000_0000, x: r * 0.5, y: r * 0.866, z: 0.02 };
    let p2 = SimpleVert { color: 0x0000_0000, x: -r * 0.5, y: r * 0.866, z: 0.02 };
    let p3 = SimpleVert { color: 0x0000_0000, x: -r, y: 0.0, z: 0.02 };
    let p4 = SimpleVert { color: 0x0000_0000, x: -r * 0.5, y: -r * 0.866, z: 0.02 };
    let p5 = SimpleVert { color: 0x0000_0000, x: r * 0.5, y: -r * 0.866, z: 0.02 };
    [
        c, p0, p1,
        c, p1, p2,
        c, p2, p3,
        c, p3, p4,
        c, p4, p5,
        c, p5, p0,
    ]
};

pub struct SharedAssets {
    pub data_ptr: *const u8,
    pub data_len: usize,
    pub tex_ptrs: [*const c_void; MAX_SHARED_TEXTURES],
    pub vram_used_bytes: usize,
}

impl SharedAssets {
    pub unsafe fn init(
        data_ptr: *const u8,
        data_len: usize,
        vram: &SimpleVramAllocator,
        vram_remaining: usize,
    ) -> Self {
        let mut s = Self {
            data_ptr,
            data_len,
            tex_ptrs: [ptr::null(); MAX_SHARED_TEXTURES],
            vram_used_bytes: 0,
        };
        if data_ptr.is_null() || data_len < 32 {
            return s;
        }
        let bytes = core::slice::from_raw_parts(data_ptr, data_len);
        let Some(hdr) = parse_shared_header(bytes) else { return s };
        let Some(textures) = shared_textures(bytes, hdr) else { return s };

        for (ti, tx) in textures.iter().enumerate().take(MAX_SHARED_TEXTURES) {
            let start = tx.pixels_offset as usize;
            let len = tx.pixel_bytes as usize;
            if start + len > bytes.len() {
                continue;
            }
            if s.vram_used_bytes + len <= vram_remaining {
                let pfmt = if tx.bpp == 4 {
                    TexturePixelFormat::PsmT4
                } else {
                    TexturePixelFormat::PsmT8
                };
                let chunk = vram.alloc_texture_pixels(tx.width as u32, tx.height as u32, pfmt);
                let dst = chunk.as_mut_ptr_direct_to_vram();
                ptr::copy_nonoverlapping(bytes.as_ptr().add(start), dst, len);
                s.tex_ptrs[ti] = dst as *const c_void;
                s.vram_used_bytes += len;
            } else {
                s.tex_ptrs[ti] = bytes.as_ptr().add(start) as *const c_void;
            }
        }
        s
    }

    fn bytes(&self) -> Option<&[u8]> {
        if self.data_ptr.is_null() || self.data_len < 32 {
            None
        } else {
            Some(unsafe { core::slice::from_raw_parts(self.data_ptr, self.data_len) })
        }
    }

    pub fn find_model(&self, id: ModelId) -> Option<&PackModel> {
        let bytes = self.bytes()?;
        let hdr = parse_shared_header(bytes)?;
        let models = shared_models(bytes, hdr)?;
        models.iter().find(|m| m.model_id == id as u32)
    }

    unsafe fn bind_texture(
        &self,
        bytes: &[u8],
        textures: &[PackModelTexture],
        tex_idx: u16,
        bound_tex: &mut u16,
        tex_changes: &mut u32,
    ) {
        if tex_idx == *bound_tex {
            return;
        }
        if (tex_idx as usize) < textures.len()
            && (tex_idx as usize) < MAX_SHARED_TEXTURES
            && !self.tex_ptrs[tex_idx as usize].is_null()
        {
            let tx = &textures[tex_idx as usize];
            let pal_ptr = bytes.as_ptr().add(tx.palette_offset as usize) as *const c_void;
            sys::sceGuEnable(GuState::Texture2D);
            if tx.bpp == 4 {
                sys::sceGuClutMode(ClutPixelFormat::Psm8888, 0, 0x0F, 0);
                sys::sceGuClutLoad(2, pal_ptr);
                sys::sceGuTexMode(TexturePixelFormat::PsmT4, 0, 0, 1);
            } else {
                sys::sceGuClutMode(ClutPixelFormat::Psm8888, 0, 0xFF, 0);
                sys::sceGuClutLoad(32, pal_ptr);
                sys::sceGuTexMode(TexturePixelFormat::PsmT8, 0, 0, 1);
            }
            sys::sceGuTexImage(
                MipmapLevel::None,
                tx.width as i32,
                tx.height as i32,
                tx.width as i32,
                self.tex_ptrs[tex_idx as usize],
            );
            *tex_changes += 1;
        } else {
            sys::sceGuDisable(GuState::Texture2D);
        }
        *bound_tex = tex_idx;
    }

    /// Draw one `PackModel` at the current GUM Model matrix (returns triangles drawn).
    pub unsafe fn draw_model(
        &self,
        model: &PackModel,
        bound_tex: &mut u16,
        tex_changes: &mut u32,
    ) -> u32 {
        let Some(bytes) = self.bytes() else { return 0 };
        let Some(hdr) = parse_shared_header(bytes) else { return 0 };
        let textures = shared_textures(bytes, hdr).unwrap_or(&[]);
        let Some(parts) = model_parts(bytes, model) else { return 0 };

        let trans = ScePspFVector3 { x: model.center[0], y: model.center[1], z: model.center[2] };
        let scl = ScePspFVector3 { x: model.scale[0], y: model.scale[1], z: model.scale[2] };
        sys::sceGumTranslate(&trans);
        sys::sceGumScale(&scl);

        let mut tris = 0u32;
        for part in parts {
            if part.preset >= SurfacePreset::Additive as u8 {
                sys::sceGuEnable(GuState::Blend);
                sys::sceGuBlendFunc(BlendOp::Add, BlendFactor::SrcAlpha, BlendFactor::OneMinusSrcAlpha, 0, 0);
            } else {
                sys::sceGuDisable(GuState::Blend);
            }
            self.bind_texture(bytes, textures, part.texture_index, bound_tex, tex_changes);
            if let Some(verts) = model_part_vertices(bytes, part) {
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
                tris += (verts.len() / 3) as u32;
            }
        }
        sys::sceGuDisable(GuState::Blend);
        tris
    }

    /// Draw all visible enemies (Steps 3.4, 3.8, 3.9) and active projectiles (Step 3.2) and particles (Step 3.10).
    pub unsafe fn draw_world_objects(
        &self,
        world: &World,
        frustum_planes: &[[f32; 4]; 6],
        cam_right: [f32; 3],
        cam_up: [f32; 3],
        tex_changes: &mut u32,
    ) -> (u32, u32, u32) {
        let mut tris = 0u32;
        let mut drawn_enemies = 0u32;
        let mut unmodeled_projectiles = 0u32;
        let mut bound_tex: u16 = u16::MAX - 1;

        sys::sceGuTexFunc(TextureEffect::Modulate, TextureColorComponent::Rgba);
        sys::sceGuTexScale(32.0, 32.0);
        sys::sceGuTexOffset(0.0, 0.0);

        let elite_m = self.find_model(ModelId::Elite);
        let grunt_m = self.find_model(ModelId::Grunt);
        let marine_m = self.find_model(ModelId::Marine);
        let gren_m = self.find_model(ModelId::FragGrenade);
        let hog_m = self.find_model(ModelId::Warthog);
        let banshee_m = self.find_model(ModelId::Banshee);
        let pelican_m = self.find_model(ModelId::Pelican);
        let spirit_m = self.find_model(ModelId::CovenantDropship);

        // 0. Phase 6: Draw active vehicles (Warthog, Banshee, Pelican, Covenant Dropship) + blob shadows!
        for v in &world.vehicles {
            if !v.active {
                continue;
            }
            let r_cull = if v.model_id() >= 8 { 4.0 } else { 2.0 };
            let vmin = [v.pos[0] - r_cull, v.pos[1] - r_cull, v.pos[2] - 0.5];
            let vmax = [v.pos[0] + r_cull, v.pos[1] + r_cull, v.pos[2] + r_cull];
            let mut vis = true;
            for pl in frustum_planes {
                let px = if pl[0] >= 0.0 { vmax[0] } else { vmin[0] };
                let py = if pl[1] >= 0.0 { vmax[1] } else { vmin[1] };
                let pz = if pl[2] >= 0.0 { vmax[2] } else { vmin[2] };
                if pl[0] * px + pl[1] * py + pl[2] * pz + pl[3] < 0.0 {
                    vis = false;
                    break;
                }
            }
            if !vis {
                continue;
            }
            let vmodel = match v.model_id() {
                6 => hog_m,
                7 => banshee_m,
                8 => pelican_m,
                _ => spirit_m,
            };
            if let Some(m) = vmodel {
                sys::sceGumMatrixMode(MatrixMode::Model);
                sys::sceGumLoadIdentity();
                let pos = ScePspFVector3 { x: v.pos[0], y: v.pos[1], z: v.pos[2] };
                sys::sceGumTranslate(&pos);
                sys::sceGumRotateZ(v.yaw);
                sys::sceGumRotateY(-v.pitch);
                tris += self.draw_model(m, &mut bound_tex, tex_changes);

                // Scaled round blob shadow underneath vehicle (Phase 6 model rule)
                sys::sceGuDisable(GuState::Texture2D);
                sys::sceGuEnable(GuState::Blend);
                sys::sceGuBlendFunc(BlendOp::Add, BlendFactor::SrcAlpha, BlendFactor::OneMinusSrcAlpha, 0, 0);
                sys::sceGuDepthMask(1);
                sys::sceGumMatrixMode(MatrixMode::Model);
                sys::sceGumLoadIdentity();
                let spos = ScePspFVector3 { x: v.pos[0], y: v.pos[1], z: v.pos[2] + 0.02 };
                let sscl = ScePspFVector3 { x: 2.8, y: 2.8, z: 1.0 };
                sys::sceGumTranslate(&spos);
                sys::sceGumScale(&sscl);
                sys::sceGumDrawArray(
                    GuPrimitive::Triangles,
                    VertexType::COLOR_8888 | VertexType::VERTEX_32BITF | VertexType::TRANSFORM_3D,
                    SHADOW_BLOB.len() as i32,
                    ptr::null_mut(),
                    SHADOW_BLOB.as_ptr() as *const c_void,
                );
                sys::sceGuDepthMask(0);
                sys::sceGuDisable(GuState::Blend);
                bound_tex = u16::MAX - 1;
                tris += (SHADOW_BLOB.len() / 3) as u32;
            }
        }

        // 1. Enemies (culled by far plane + behind-camera check, Step 3.8)
        for (i, b) in world.bipeds.iter().enumerate() {
            if i == world.player_index || !b.active || b.health <= 0.0 {
                continue;
            }
            // Step 3.8: 6-plane frustum + far-plane AABB cull on each character
            let emin = [b.pos[0] - 0.35, b.pos[1] - 0.35, b.pos[2]];
            let emax = [b.pos[0] + 0.35, b.pos[1] + 0.35, b.pos[2] + 0.85];
            let mut visible = true;
            for pl in frustum_planes {
                let px = if pl[0] >= 0.0 { emax[0] } else { emin[0] };
                let py = if pl[1] >= 0.0 { emax[1] } else { emin[1] };
                let pz = if pl[2] >= 0.0 { emax[2] } else { emin[2] };
                if pl[0] * px + pl[1] * py + pl[2] * pz + pl[3] < 0.0 {
                    visible = false;
                    break;
                }
            }
            if !visible {
                continue;
            }
            let model = match b.model_id {
                4 => grunt_m.or(elite_m),
                5 => marine_m.or(elite_m),
                _ => elite_m.or(grunt_m),
            };
            if let Some(m) = model {
                let (bob_s, _) = sim_sin_cos(b.anim_phase);
                let bob_z = if b.has_patrol { bob_s.abs() * 0.045 } else { bob_s * 0.015 };
                let sway = if b.has_patrol { bob_s * 0.08 } else { 0.0 };

                sys::sceGumMatrixMode(MatrixMode::Model);
                sys::sceGumLoadIdentity();
                let pos = ScePspFVector3 { x: b.pos[0], y: b.pos[1], z: b.pos[2] + bob_z };
                sys::sceGumTranslate(&pos);
                sys::sceGumRotateZ(b.yaw + sway);
                tris += self.draw_model(m, &mut bound_tex, tex_changes);

                // Step 3.9: Round blob shadow underneath each character
                sys::sceGuDisable(GuState::Texture2D);
                sys::sceGuEnable(GuState::Blend);
                sys::sceGuBlendFunc(BlendOp::Add, BlendFactor::SrcAlpha, BlendFactor::OneMinusSrcAlpha, 0, 0);
                sys::sceGuDepthMask(1);
                sys::sceGumMatrixMode(MatrixMode::Model);
                sys::sceGumLoadIdentity();
                let spos = ScePspFVector3 { x: b.pos[0], y: b.pos[1], z: b.pos[2] };
                sys::sceGumTranslate(&spos);
                sys::sceGumDrawArray(
                    GuPrimitive::Triangles,
                    VertexType::COLOR_8888 | VertexType::VERTEX_32BITF | VertexType::TRANSFORM_3D,
                    SHADOW_BLOB.len() as i32,
                    ptr::null_mut(),
                    SHADOW_BLOB.as_ptr() as *const c_void,
                );
                sys::sceGuDepthMask(0);
                sys::sceGuDisable(GuState::Blend);
                bound_tex = u16::MAX - 1;
                tris += (SHADOW_BLOB.len() / 3) as u32;
                drawn_enemies += 1;
            }
        }

        // 2. Step 3.2 & 4.5: Projectiles in flight (Frag Grenade mesh + glowing Plasma Bolts / Bullets)
        let mut bolt_cnt = 0usize;
        for p in &world.projectiles {
            if !p.active {
                continue;
            }
            if p.kind == ProjectileKind::FragGrenade {
                if let Some(gm) = gren_m {
                    sys::sceGumMatrixMode(MatrixMode::Model);
                    sys::sceGumLoadIdentity();
                    let pos = ScePspFVector3 { x: p.pos[0], y: p.pos[1], z: p.pos[2] };
                    sys::sceGumTranslate(&pos);
                    let spin = (p.fuse_ticks as f32) * 0.25;
                    sys::sceGumRotateZ(spin);
                    sys::sceGumRotateX(spin * 0.7);
                    tris += self.draw_model(gm, &mut bound_tex, tex_changes);
                } else {
                    unmodeled_projectiles += 1;
                }
            } else {
                bolt_cnt += 1;
            }
        }
        if bolt_cnt > 0 {
            let verts = sys::sceGuGetMemory((bolt_cnt * 6 * core::mem::size_of::<SimpleVert>()) as i32)
                as *mut SimpleVert;
            if !verts.is_null() {
                sys::sceGuDisable(GuState::Texture2D);
                sys::sceGuDisable(GuState::CullFace);
                sys::sceGuEnable(GuState::Blend);
                sys::sceGuBlendFunc(BlendOp::Add, BlendFactor::SrcAlpha, BlendFactor::Fix, 0, 0xFFFF_FFFF);
                sys::sceGuDepthMask(1);
                sys::sceGumMatrixMode(MatrixMode::Model);
                sys::sceGumLoadIdentity();
                let mut wi = 0usize;
                for p in &world.projectiles {
                    if !p.active || p.kind == ProjectileKind::FragGrenade {
                        continue;
                    }
                    let c = if p.kind == ProjectileKind::PlasmaBolt { 0xFFFF_E040 } else { 0xFF60_D0FF };
                    let tail = [
                        p.pos[0] - p.vel[0] * 0.035,
                        p.pos[1] - p.vel[1] * 0.035,
                        p.pos[2] - p.vel[2] * 0.035,
                    ];
                    let w = if p.kind == ProjectileKind::PlasmaBolt { 0.024 } else { 0.012 };
                    let ux = cam_up[0] * w;
                    let uy = cam_up[1] * w;
                    let uz = cam_up[2] * w;
                    let v0 = SimpleVert { color: c, x: p.pos[0] - ux, y: p.pos[1] - uy, z: p.pos[2] - uz };
                    let v1 = SimpleVert { color: c, x: p.pos[0] + ux, y: p.pos[1] + uy, z: p.pos[2] + uz };
                    let v2 = SimpleVert { color: c, x: tail[0] + ux * 0.4, y: tail[1] + uy * 0.4, z: tail[2] + uz * 0.4 };
                    let v3 = SimpleVert { color: c, x: tail[0] - ux * 0.4, y: tail[1] - uy * 0.4, z: tail[2] - uz * 0.4 };
                    verts.add(wi).write(v0);
                    verts.add(wi + 1).write(v1);
                    verts.add(wi + 2).write(v2);
                    verts.add(wi + 3).write(v0);
                    verts.add(wi + 4).write(v2);
                    verts.add(wi + 5).write(v3);
                    wi += 6;
                }
                sys::sceGumDrawArray(
                    GuPrimitive::Triangles,
                    VertexType::COLOR_8888 | VertexType::VERTEX_32BITF | VertexType::TRANSFORM_3D,
                    wi as i32,
                    ptr::null_mut(),
                    verts as *const c_void,
                );
                sys::sceGuDepthMask(0);
                sys::sceGuDisable(GuState::Blend);
                sys::sceGuEnable(GuState::CullFace);
                tris += (wi / 3) as u32;
            }
        }

        // 3. Step 3.10: Particles (up to 256 active, drawn as glowing additive quads)
        let mut p_cnt = 0usize;
        for pt in &world.particles {
            if pt.active { p_cnt += 1; }
        }
        if p_cnt > 0 {
            let verts = sys::sceGuGetMemory((p_cnt * 6 * core::mem::size_of::<SimpleVert>()) as i32)
                as *mut SimpleVert;
            if !verts.is_null() {
                sys::sceGuDisable(GuState::Texture2D);
                sys::sceGuDisable(GuState::CullFace);
                sys::sceGuEnable(GuState::Blend);
                sys::sceGuBlendFunc(BlendOp::Add, BlendFactor::SrcAlpha, BlendFactor::Fix, 0, 0xFFFF_FFFF);
                sys::sceGuDepthMask(1);
                sys::sceGumMatrixMode(MatrixMode::Model);
                sys::sceGumLoadIdentity();
                let mut wi = 0usize;
                for pt in &world.particles {
                    if !pt.active { continue; }
                    let s = pt.size;
                    let c = pt.color_abgr;
                    let [x, y, z] = pt.pos;
                    let rx = cam_right[0] * s;
                    let ry = cam_right[1] * s;
                    let rz = cam_right[2] * s;
                    let ux = cam_up[0] * s;
                    let uy = cam_up[1] * s;
                    let uz = cam_up[2] * s;
                    // Diamond/star flare (tapered tips -> half the area of a blocky square!)
                    let v0 = SimpleVert { color: c, x: x - rx, y: y - ry, z: z - rz };
                    let v1 = SimpleVert { color: c, x: x - ux, y: y - uy, z: z - uz };
                    let v2 = SimpleVert { color: c, x: x + rx, y: y + ry, z: z + rz };
                    let v3 = SimpleVert { color: c, x: x + ux, y: y + uy, z: z + uz };
                    verts.add(wi).write(v0);
                    verts.add(wi + 1).write(v1);
                    verts.add(wi + 2).write(v2);
                    verts.add(wi + 3).write(v0);
                    verts.add(wi + 4).write(v2);
                    verts.add(wi + 5).write(v3);
                    wi += 6;
                }
                sys::sceGumDrawArray(
                    GuPrimitive::Triangles,
                    VertexType::COLOR_8888 | VertexType::VERTEX_32BITF | VertexType::TRANSFORM_3D,
                    wi as i32,
                    ptr::null_mut(),
                    verts as *const c_void,
                );
                sys::sceGuDepthMask(0);
                sys::sceGuDisable(GuState::Blend);
                sys::sceGuEnable(GuState::CullFace);
                tris += (wi / 3) as u32;
            }
        }

        sys::sceGuTexScale(1.0, 1.0);
        (tris, drawn_enemies, unmodeled_projectiles)
    }

    /// Step 2.7: Draw real cooked Xbox first-person weapon model (MA5B Assault Rifle or M6D Pistol)
    /// with 128 px CLUT8 texture, recoil kick, and reload dip!
    pub unsafe fn draw_fp_weapon(
        &self,
        player: &Biped,
        tex_changes: &mut u32,
    ) -> Option<u32> {
        // Authentic Halo CE: hide FP weapon model while looking through 2x Pistol scope or dead!
        if player.scoped || player.health <= 0.0 {
            return Some(0);
        }
        let id = match player.weapons[player.active_weapon as usize].kind {
            WeaponKind::AssaultRifle => ModelId::AssaultRifleFp,
            WeaponKind::Pistol => ModelId::PistolFp,
        };
        let model = self.find_model(id)?;
        let recoil = if player.fire_cooldown > 0 { 0.015 } else { 0.0 };
        let reload_dip = if player.reload_timer > 0 { -0.09 } else { 0.0 };
        let mut bound_tex: u16 = u16::MAX - 1;

        sys::sceGuDisable(GuState::Fog);
        sys::sceGuDisable(GuState::CullFace);
        sys::sceGuTexFunc(TextureEffect::Modulate, TextureColorComponent::Rgba);
        sys::sceGuTexScale(32.0, 32.0);
        sys::sceGuTexOffset(0.0, 0.0);

        // Dedicated Halo CE FP weapon projection (`near = 0.015` so receiver/display never near-clips,
        // `fovy = 52 deg` matching Halo CE's FP viewmodel FOV).
        sys::sceGumMatrixMode(MatrixMode::Projection);
        sys::sceGumPushMatrix();
        sys::sceGumLoadIdentity();
        sys::sceGumPerspective(52.0, 480.0 / 272.0, 0.015, 2.5);

        sys::sceGumMatrixMode(MatrixMode::View);
        sys::sceGumLoadIdentity();
        sys::sceGumMatrixMode(MatrixMode::Model);
        sys::sceGumLoadIdentity();

        // Exact Bungie Halo CE `first-person idle` frame 0 `frame gun` camera-space transforms
        // extracted directly from `a10.map` `antr` tags (`x_psp = -y_halo`, `y_psp = z_halo`, `z_psp = -x_halo`):
        // - MA5B Assault Rifle: Halo (+0.0674, -0.0396, -0.0889) -> PSP (+0.0396, -0.0889, -0.0674), yaw=+0.006, pitch=+0.008
        // - M6D Pistol:         Halo (+0.1518, -0.0180, -0.0696) -> PSP (+0.0180, -0.0696, -0.1518), yaw=+0.006, pitch=+0.015
        let (mx, my, mz, aim_yaw, aim_pitch) = match id {
            ModelId::AssaultRifleFp => (0.062f32, -0.095f32, -0.042f32, 0.006f32, 0.008f32),
            _ => (0.0180f32, -0.0696f32, -0.1518f32, 0.006f32, 0.015f32),
        };
        let mount = ScePspFVector3 {
            x: mx,
            y: my + reload_dip,
            z: mz + recoil,
        };
        sys::sceGumTranslate(&mount);
        sys::sceGumRotateY(aim_yaw);
        sys::sceGumRotateX(aim_pitch - core::f32::consts::FRAC_PI_2);
        sys::sceGumRotateZ(core::f32::consts::FRAC_PI_2);

        let tris = self.draw_model(model, &mut bound_tex, tex_changes);
        sys::sceGumMatrixMode(MatrixMode::Projection);
        sys::sceGumPopMatrix();
        sys::sceGumMatrixMode(MatrixMode::Model);
        sys::sceGuEnable(GuState::CullFace);
        sys::sceGuTexScale(1.0, 1.0);
        Some(tris)
    }
}
