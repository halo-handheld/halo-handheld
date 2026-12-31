//! Phase 2.7 + Phase 3 renderer: shared.hpak loader, VRAM cache for CLUT8 (weapons) & CLUT4 (characters),
//! real Xbox FP weapon models, projectile models, 20 animated Covenant enemies, blob shadows, and particles.
use core::ffi::c_void;
use core::ptr;
use halo_sim::{Biped, ProjectileKind, WeaponKind, World};
use psp_math::sin_cos_approx as sim_sin_cos;
use pack_format::{
    anim_clip_poses, model_anims, model_lod1_parts, model_nodes, model_part_lit_vertices,
    model_part_vertices, model_parts, parse_shared_header, shared_models, shared_textures,
    ModelId, PackModel, PackModelPart, PackModelTexture, SurfacePreset, PART_FLAG_NORMALS,
    PART_FLAG_SKINNED,
};
use crate::prop_renderer::{eval_dyn_light_abgr, DynLight};
use psp::sys::{
    self, BlendFactor, BlendOp, ClutPixelFormat, DepthFunc, GuPrimitive, GuState, GuTexWrapMode,
    LightComponent, LightMode, LightType, MatrixMode, MipmapLevel, ScePspFMatrix4,
    ScePspFVector3, ScePspFVector4, TextureColorComponent, TextureEffect, TextureFilter,
    TextureLevelMode, TextureMapMode, TexturePixelFormat, VertexType,
};

/// V5 World-Space 4-Light Hardware Lighting environment for all 3rd-person characters & vehicles.
#[derive(Clone, Copy)]
pub struct WorldLightEnv {
    pub sun_dir_world: [f32; 3],
    pub sun_rgb: [f32; 3],
    pub spec_rgb: [f32; 3],
    pub rim_rgb: [f32; 3],
    pub ambient_rgb: [f32; 3],
}

#[inline]
fn pack_world_rgb(rgb: [f32; 3]) -> u32 {
    let r = (rgb[0].clamp(0.0, 1.0) * 255.0) as u32;
    let g = (rgb[1].clamp(0.0, 1.0) * 255.0) as u32;
    let b = (rgb[2].clamp(0.0, 1.0) * 255.0) as u32;
    0xFF00_0000 | (b << 16) | (g << 8) | r
}

/// Configure PSP GE World-Space 4-light rig ONCE per frame for 3rd-person characters & vehicles:
///   Light 0: Directional sun / ceiling key (Diffuse + Separate Specular)
///   Light 1: Opposite-hemisphere sky/bounce rim fill (Diffuse)
///   Light 2 & Light 3: Top 2 active World-Space `DynLight` point lights (muzzle flash, plasma, explosions!)
unsafe fn setup_world_ge_lights(env: &WorldLightEnv, dyn_lights: &[DynLight]) {
    let sun_v = ScePspFVector3 {
        x: env.sun_dir_world[0],
        y: env.sun_dir_world[1],
        z: env.sun_dir_world[2],
    };
    let rx = -env.sun_dir_world[0] * 0.65;
    let ry = -env.sun_dir_world[1] * 0.65;
    let rz = 0.58;
    let r_inv = psp_math::rsqrtf_approx((rx * rx + ry * ry + rz * rz).max(1e-4));
    let rim_v = ScePspFVector3 { x: rx * r_inv, y: ry * r_inv, z: rz * r_inv };

    sys::sceGuAmbient(pack_world_rgb(env.ambient_rgb));

    sys::sceGuLight(0, LightType::Directional, LightComponent::DIFFUSE | LightComponent::SPECULAR, &sun_v);
    sys::sceGuLightColor(0, LightComponent::AMBIENT, 0x0000_0000);
    sys::sceGuLightColor(0, LightComponent::DIFFUSE, pack_world_rgb(env.sun_rgb));
    sys::sceGuLightColor(0, LightComponent::SPECULAR, pack_world_rgb(env.spec_rgb));
    sys::sceGuEnable(GuState::Light0);

    sys::sceGuLight(1, LightType::Directional, LightComponent::DIFFUSE, &rim_v);
    sys::sceGuLightColor(1, LightComponent::AMBIENT, 0x0000_0000);
    sys::sceGuLightColor(1, LightComponent::DIFFUSE, pack_world_rgb(env.rim_rgb));
    sys::sceGuLightColor(1, LightComponent::SPECULAR, 0x0000_0000);
    sys::sceGuEnable(GuState::Light1);

    let mut l_idx = 2i32;
    for dl in dyn_lights {
        if l_idx > 3 {
            break;
        }
        if dl.radius <= 0.1 {
            continue;
        }
        let pos = ScePspFVector3 { x: dl.pos[0], y: dl.pos[1], z: dl.pos[2] };
        let inv_r = 1.0 / dl.radius.max(1.0);
        sys::sceGuLight(l_idx, LightType::Pointlight, LightComponent::DIFFUSE | LightComponent::SPECULAR, &pos);
        sys::sceGuLightAtt(l_idx, 0.35, 0.25 * inv_r, 1.25 * inv_r * inv_r);
        sys::sceGuLightColor(l_idx, LightComponent::AMBIENT, 0x0000_0000);
        sys::sceGuLightColor(l_idx, LightComponent::DIFFUSE, pack_world_rgb(dl.color));
        sys::sceGuLightColor(l_idx, LightComponent::SPECULAR, pack_world_rgb(dl.color));
        sys::sceGuEnable(if l_idx == 2 { GuState::Light2 } else { GuState::Light3 });
        l_idx += 1;
    }
    if l_idx <= 2 {
        sys::sceGuDisable(GuState::Light2);
    }
    if l_idx <= 3 {
        sys::sceGuDisable(GuState::Light3);
    }
    sys::sceGuColorMaterial(LightComponent::AMBIENT | LightComponent::DIFFUSE);
}

/// Restore only Light 2 & Light 3 world dynamic point lights (used after temporary `GU_ENVIRONMENT_MAP` passes).
unsafe fn restore_world_dyn_lights(dyn_lights: &[DynLight]) {
    let mut l_idx = 2i32;
    for dl in dyn_lights {
        if l_idx > 3 {
            break;
        }
        if dl.radius <= 0.1 {
            continue;
        }
        let pos = ScePspFVector3 { x: dl.pos[0], y: dl.pos[1], z: dl.pos[2] };
        let inv_r = 1.0 / dl.radius.max(1.0);
        sys::sceGuLight(l_idx, LightType::Pointlight, LightComponent::DIFFUSE | LightComponent::SPECULAR, &pos);
        sys::sceGuLightAtt(l_idx, 0.35, 0.25 * inv_r, 1.25 * inv_r * inv_r);
        sys::sceGuLightColor(l_idx, LightComponent::AMBIENT, 0x0000_0000);
        sys::sceGuLightColor(l_idx, LightComponent::DIFFUSE, pack_world_rgb(dl.color));
        sys::sceGuLightColor(l_idx, LightComponent::SPECULAR, pack_world_rgb(dl.color));
        sys::sceGuEnable(if l_idx == 2 { GuState::Light2 } else { GuState::Light3 });
        l_idx += 1;
    }
    if l_idx <= 2 {
        sys::sceGuDisable(GuState::Light2);
    }
    if l_idx <= 3 {
        sys::sceGuDisable(GuState::Light3);
    }
}

#[inline]
unsafe fn set_world_model_material(model_id: u32) {
    let (spec_col, spec_pow) = match model_id {
        // Master Chief / MP Spartans: crisp 1-pass metallic MJOLNIR armor + bright gold visor glint (0 extra tris!)
        14 => (0x00A8_A8A8u32, 13.0f32),
        // Covenant glossy alloy (Elites, Hunters, Ghosts, Banshees, Dropships)
        3 | 7 | 9 | 15 | 16 => (0x00C0_B4CCu32, 15.0f32),
        // Flood Combat Elite: corrupted Covenant armor + damp organic sheen
        21 => (0x0084_A690u32, 11.0f32),
        // Flood Combat Human, Carrier, Infection: slick damp fungal/organic biomass sheen
        20 | 22 | 23 => (0x004E_7254u32, 8.0f32),
        // UNSC military steel vehicles (Warthog, Pelican, Scorpion)
        6 | 8 | 18 => (0x008A_9288u32, 11.0f32),
        // Marines, Grunts, Jackals, Crewmen, Captain, Sgt. Johnson: soft satin sheen (never plastic!)
        _ => (0x0046_4646u32, 6.0f32),
    };
    sys::sceGuEnable(GuState::Lighting);
    sys::sceGuLightMode(LightMode::SeparateSpecularColor);
    sys::sceGuSpecular(spec_pow);
    sys::sceGuModelColor(0x0000_0000, 0xFFFF_FFFF, 0xFFFF_FFFF, spec_col);
}

#[inline]
unsafe fn disable_world_ge_lights() {
    sys::sceGuDisable(GuState::Lighting);
    sys::sceGuLightMode(LightMode::SingleColor);
    sys::sceGuDisable(GuState::Light0);
    sys::sceGuDisable(GuState::Light1);
    sys::sceGuDisable(GuState::Light2);
    sys::sceGuDisable(GuState::Light3);
}
use psp_math::{Mat4, Vec3};

pub const MAX_SHARED_TEXTURES: usize = 256;

#[repr(C, align(16))]
#[derive(Clone, Copy)]
struct SimpleVert {
    color: u32,
    x: f32,
    y: f32,
    z: f32,
}

#[repr(C, align(4))]
#[derive(Clone, Copy)]
struct TexShadowVert {
    u: f32,
    v: f32,
    color: u32,
    x: f32,
    y: f32,
    z: f32,
}

const _: () = assert!(core::mem::size_of::<TexShadowVert>() == 24);

/// Soft alpha-textured contact shadow quad (2 tris on Z = +0.02, sampled from `CONTACT_SHADOW_TEX` in eDRAM!).
static SHADOW_QUAD: [TexShadowVert; 6] = {
    let r = 0.34f32;
    let col = 0xA800_0000u32;
    let v0 = TexShadowVert { u: 0.0, v: 0.0, color: col, x: -r, y: -r, z: 0.02 };
    let v1 = TexShadowVert { u: 1.0, v: 0.0, color: col, x: r, y: -r, z: 0.02 };
    let v2 = TexShadowVert { u: 1.0, v: 1.0, color: col, x: r, y: r, z: 0.02 };
    let v3 = TexShadowVert { u: 0.0, v: 1.0, color: col, x: -r, y: r, z: 0.02 };
    [v0, v1, v2, v0, v2, v3]
};

/// Stronger ground-projected hover shadow quad (`82%` dark core) so the levitating Ghost's gap above terrain pops clearly!
static GHOST_SHADOW_QUAD: [TexShadowVert; 6] = {
    let r = 0.36f32;
    let col = 0xD200_0000u32;
    let v0 = TexShadowVert { u: 0.0, v: 0.0, color: col, x: -r, y: -r, z: 0.02 };
    let v1 = TexShadowVert { u: 1.0, v: 0.0, color: col, x: r, y: -r, z: 0.02 };
    let v2 = TexShadowVert { u: 1.0, v: 1.0, color: col, x: r, y: r, z: 0.02 };
    let v3 = TexShadowVert { u: 0.0, v: 1.0, color: col, x: -r, y: r, z: 0.02 };
    [v0, v1, v2, v0, v2, v3]
};


// Flood Combat Elite (`c10.map`) uses 40 skeletal nodes (`0..40`); Flood Combat Human uses 38.
// Individual GE draws still select at most eight bones.
const MAX_SKEL_NODES: usize = 40;
const MAX_BIPED_RUN: usize = 16;

const ZERO_PSP_MAT: ScePspFMatrix4 = ScePspFMatrix4 {
    x: ScePspFVector4 { x: 0.0, y: 0.0, z: 0.0, w: 0.0 },
    y: ScePspFVector4 { x: 0.0, y: 0.0, z: 0.0, w: 0.0 },
    z: ScePspFVector4 { x: 0.0, y: 0.0, z: 0.0, w: 0.0 },
    w: ScePspFVector4 { x: 0.0, y: 0.0, z: 0.0, w: 0.0 },
};

const IDENT_PSP_MAT: ScePspFMatrix4 = ScePspFMatrix4 {
    x: ScePspFVector4 { x: 1.0, y: 0.0, z: 0.0, w: 0.0 },
    y: ScePspFVector4 { x: 0.0, y: 1.0, z: 0.0, w: 0.0 },
    z: ScePspFVector4 { x: 0.0, y: 0.0, z: 1.0, w: 0.0 },
    w: ScePspFVector4 { x: 0.0, y: 0.0, z: 0.0, w: 1.0 },
};

static mut BIPED_RUN_BONES: [[ScePspFMatrix4; MAX_SKEL_NODES]; MAX_BIPED_RUN] =
    [[IDENT_PSP_MAT; MAX_SKEL_NODES]; MAX_BIPED_RUN];
static mut BIPED_RUN_MATS: [ScePspFMatrix4; MAX_BIPED_RUN] = [IDENT_PSP_MAT; MAX_BIPED_RUN];

/// Direct-mapped 32-slot persistent skeletal bone cache in `.bss` (~70 KB):
/// Idle Marines, dead bodies, and 15 Hz distant LOD1 bipeds (`> 18 wu`) reuse their exact
/// evaluated `ScePspFMatrix4` bones without repeating 24 scalar `pose_mul` + `delta_to_ge_bone_matrix_inv` calls!
#[derive(Clone, Copy)]
struct CachedBipedPose {
    key: u64,
    used_bones: u64,
    has_hand: bool,
    hand_local: RigidPose,
    head_local: RigidPose,
    bones: [ScePspFMatrix4; MAX_SKEL_NODES],
}

impl CachedBipedPose {
    const EMPTY: Self = Self {
        key: 0,
        used_bones: 0,
        has_hand: false,
        hand_local: RigidPose { rot: [0.0; 4], pos: [0.0; 3] },
        head_local: RigidPose { rot: [0.0; 4], pos: [0.0; 3] },
        bones: [ZERO_PSP_MAT; MAX_SKEL_NODES],
    };
}

static mut BIPED_POSE_CACHE: [CachedBipedPose; 32] = [CachedBipedPose::EMPTY; 32];
/// Visual-only 30 FPS smoother for 3rd-person melee swings over 15 Hz online snapshots: `(last_cd, smooth_cd)`.
static mut BIPED_MELEE_VIS: [(u8, f32); 64] = [(0, 0.0); 64];

/// Per-biped visual 3P animation state for Spartans (`ncnt == 19`):
/// drives directional strafing/backpedaling, jump/land recovery, real crouch, weapon stances,
/// grenade throw & reload overlays, firing recoil, varied deaths, and 5-tick skeletal crossfading
/// for BOTH offline bots and online multiplayer players (0 extra wire bytes, 0 extra draw calls).
#[derive(Clone, Copy)]
struct BipedAnimVis {
    last_tick: u32,
    prev_pos: [f32; 3],
    prev_yaw: f32,
    smooth_vx: f32,
    smooth_vy: f32,
    smooth_vyaw: f32,
    move_phase: f32,
    air_phase: f32,
    max_air_phase: f32,
    was_airborne: bool,
    land_ticks: u8,
    land_hard: bool,
    throw_vis: u8,
    last_sim_throw: u8,
    reload_max: u8,
    melee_max: u8,
    last_fire_cd: u8,
    fire_vis: f32,
    last_wkind: u8,
    swap_vis: u8,
    death_clip: u8,
    was_dead: bool,
    evade_vis: u8,
    evade_clip: u8,
    berserk_vis: u8,
    was_berserk: bool,
    flinch_vis: u8,
    flinch_clip: u8,
    last_hit_flash: u8,
    last_clip: u8,
    blend_rem: u8,
    blend_len: u8,
    has_prev_local: bool,
    prev_local: [RigidPose; MAX_SKEL_NODES],
}

impl BipedAnimVis {
    const EMPTY: Self = Self {
        last_tick: 0,
        prev_pos: [0.0; 3],
        prev_yaw: 0.0,
        smooth_vx: 0.0,
        smooth_vy: 0.0,
        smooth_vyaw: 0.0,
        move_phase: 0.0,
        air_phase: 0.0,
        max_air_phase: 0.0,
        was_airborne: false,
        land_ticks: 0,
        land_hard: false,
        throw_vis: 0,
        last_sim_throw: 0,
        reload_max: 0,
        melee_max: 0,
        last_fire_cd: 0,
        fire_vis: 0.0,
        last_wkind: 255,
        swap_vis: 0,
        death_clip: pack_format::ANIM_CLIP_DIE,
        was_dead: false,
        evade_vis: 0,
        evade_clip: pack_format::ANIM_CLIP_EVADE_LEFT,
        berserk_vis: 0,
        was_berserk: false,
        flinch_vis: 0,
        flinch_clip: pack_format::ANIM_CLIP_FLINCH_FRONT,
        last_hit_flash: 0,
        last_clip: pack_format::ANIM_CLIP_IDLE,
        blend_rem: 0,
        blend_len: 5,
        has_prev_local: false,
        prev_local: [RigidPose::IDENTITY; MAX_SKEL_NODES],
    };
}

static mut BIPED_ANIM_VIS: [BipedAnimVis; 32] = [BipedAnimVis::EMPTY; 32];
/// Animated world-space Jackal `frame shield` (`node 26`) pose `(pose, valid)` synced from live bones.
static mut JACKAL_SHIELD_POSE: [(RigidPose, bool); 32] = [(RigidPose::IDENTITY, false); 32];

/// Sample local bone poses (`0..ncnt`) from one `PackAnimClip` at `phase_s` seconds.
/// When `upper_mask != 0`, only nodes whose bit is set in `upper_mask` are written.
#[inline]
unsafe fn sample_clip_local_poses(
    bytes: &[u8],
    clip: &pack_format::PackAnimClip,
    phase_s: f32,
    ncnt: usize,
    do_interp: bool,
    quantize_15hz: bool,
    bind_l: &[RigidPose; MAX_SKEL_NODES],
    out_local: &mut [RigidPose; MAX_SKEL_NODES],
    upper_mask: u64,
) {
    let Some(poses) = anim_clip_poses(bytes, clip) else {
        return;
    };
    let fcnt = clip.frame_count as usize;
    let c_ncnt = clip.node_count as usize;
    if fcnt == 0 || c_ncnt == 0 {
        return;
    }
    let fps = (clip.fps as f32).max(1.0);
    let raw_f = (phase_s * fps).max(0.0);
    let (f0, f1, frac) = if fcnt <= 1 {
        (0, 0, 0.0)
    } else if clip.looping != 0 {
        let f_mod = raw_f % (fcnt as f32);
        let i0 = (f_mod as usize) % fcnt;
        let i1 = (i0 + 1) % fcnt;
        (i0, i1, f_mod - (i0 as f32))
    } else {
        let max_f = (fcnt - 1) as f32;
        let clamped = raw_f.min(max_f);
        let i0 = (clamped as usize).min(fcnt - 1);
        let i1 = (i0 + 1).min(fcnt - 1);
        (i0, i1, clamped - (i0 as f32))
    };
    let interp = do_interp && f0 != f1 && frac > 1e-4;
    let eff_f0 = if !interp && quantize_15hz && fcnt > 4 {
        f0 & !1usize
    } else {
        f0
    };
    let p0_base = eff_f0 * c_ncnt;
    let p1_base = f1 * c_ncnt;
    const INV_32767: f32 = 1.0 / 32767.0;
    for n in 0..ncnt {
        if upper_mask != 0 && (n >= 64 || ((upper_mask >> n) & 1) == 0) {
            continue;
        }
        out_local[n] = if n < c_ncnt {
            let p0 = &poses[p0_base + n];
            let q0 = q_conj([
                p0.rot[0] as f32 * INV_32767,
                p0.rot[1] as f32 * INV_32767,
                p0.rot[2] as f32 * INV_32767,
                p0.rot[3] as f32 * INV_32767,
            ]);
            if !interp {
                RigidPose { rot: q0, pos: p0.pos }
            } else {
                let p1 = &poses[p1_base + n];
                let q1 = q_conj([
                    p1.rot[0] as f32 * INV_32767,
                    p1.rot[1] as f32 * INV_32767,
                    p1.rot[2] as f32 * INV_32767,
                    p1.rot[3] as f32 * INV_32767,
                ]);
                RigidPose {
                    rot: q_nlerp(q0, q1, frac),
                    pos: [
                        p0.pos[0] + (p1.pos[0] - p0.pos[0]) * frac,
                        p0.pos[1] + (p1.pos[1] - p0.pos[1]) * frac,
                        p0.pos[2] + (p1.pos[2] - p0.pos[2]) * frac,
                    ],
                }
            }
        } else {
            bind_l[n]
        };
    }
}

#[derive(Clone, Copy)]
struct BipedRunMeta {
    dyn_tint: u32,
    shield_fx: u8,
    allow_extra_pass: bool,
    shield_near: bool,
    jackal_shield_up: bool,
    shield_phase: f32,
    camo_alpha: u8,
    helmet: u8,
    visor_color: u8,
    armor: pack_format::campaign::Armor,
    head_mat: ScePspFMatrix4,
}

impl BipedRunMeta {
    const EMPTY: Self = Self {
        dyn_tint: 0,
        shield_fx: 0,
        allow_extra_pass: false,
        shield_near: false,
        jackal_shield_up: false,
        shield_phase: 0.0,
        camo_alpha: 0,
        helmet: 0,
        visor_color: 0,
        armor: pack_format::campaign::Armor::STOCK,
        head_mat: IDENT_PSP_MAT,
    };
}

static mut BIPED_RUN_META: [BipedRunMeta; MAX_BIPED_RUN] = [BipedRunMeta::EMPTY; MAX_BIPED_RUN];

// Rigid bind-space overlays use the same normalized bone deltas as the skinned body.
unsafe fn draw_body_armor(
    armor: pack_format::campaign::Armor, clut: u8, model: &ScePspFMatrix4,
    bones: &[ScePspFMatrix4], center: [f32; 3], inv: [f32; 3],
    camo: u8, tex_changes: &mut u32,
) -> u32 {
    if armor.left | armor.right | armor.visible_chest() == 0 { return 0; }
    let matrix = |m: &ScePspFMatrix4| Mat4 {
        cols: [m.x, m.y, m.z, m.w].map(|c| [c.x, c.y, c.z, c.w]),
    };
    let fit = Mat4::from_translation(Vec3::new(
        -center[0]*inv[0], -center[1]*inv[1], (0.54-center[2])*inv[2],
    )).mul(&Mat4::from_scale(Vec3::new(0.285*inv[0], 0.285*inv[1], 0.285*inv[2])));
    let mut tris = 0;
    for (node, part, base) in [(6, armor.visible_chest(), 26), (13, armor.left, 10), (14, armor.right, 18)] {
        if part == 0 { continue; }
        let mat = mat4_to_psp_m(matrix(model).mul(&matrix(&bones[node])).mul(&fit));
        tris += crate::helmets::draw_piece(base + part, clut, 0, armor, &mat, camo, tex_changes);
    }
    tris
}

#[inline]
fn mat4_to_psp_m(m: Mat4) -> ScePspFMatrix4 {
    ScePspFMatrix4 {
        x: ScePspFVector4 { x: m.cols[0][0], y: m.cols[0][1], z: m.cols[0][2], w: m.cols[0][3] },
        y: ScePspFVector4 { x: m.cols[1][0], y: m.cols[1][1], z: m.cols[1][2], w: m.cols[1][3] },
        z: ScePspFVector4 { x: m.cols[2][0], y: m.cols[2][1], z: m.cols[2][2], w: m.cols[2][3] },
        w: ScePspFVector4 { x: m.cols[3][0], y: m.cols[3][1], z: m.cols[3][2], w: m.cols[3][3] },
    }
}

#[repr(align(16))]
struct AlignedPlasmaTex([u16; 64 * 64]);

#[repr(align(16))]
struct AlignedGlowTex([u16; 32 * 32]);

static mut SHIELD_PLASMA_CYAN: AlignedPlasmaTex = AlignedPlasmaTex([0u16; 64 * 64]);
static mut SHIELD_PLASMA_GOLD: AlignedPlasmaTex = AlignedPlasmaTex([0u16; 64 * 64]);
static mut PARTICLE_GLOW_TEX: AlignedGlowTex = AlignedGlowTex([0u16; 32 * 32]);
static mut CONTACT_SHADOW_TEX: AlignedGlowTex = AlignedGlowTex([0u16; 32 * 32]);
static mut BLOOD_SPLAT_TEX: AlignedGlowTex = AlignedGlowTex([0u16; 32 * 32]);
static mut SUN_CORONA_TEX: AlignedGlowTex = AlignedGlowTex([0u16; 32 * 32]);
static mut ENV_CHROME_TEX: AlignedGlowTex = AlignedGlowTex([0u16; 32 * 32]);
static mut BULLET_IMPACT_TEX: AlignedGlowTex = AlignedGlowTex([0u16; 32 * 32]);
static mut SHIELD_PLASMA_INIT: bool = false;
/// Permanent eDRAM VRAM pointers for all 8 procedural FX textures (28 KB / 28 KB -> zero main-RAM stalls!).
static mut FX_VRAM_CYAN_PTR: *const c_void = ptr::null();
static mut FX_VRAM_GOLD_PTR: *const c_void = ptr::null();
static mut FX_VRAM_GLOW_PTR: *const c_void = ptr::null();
static mut FX_VRAM_SHADOW_PTR: *const c_void = ptr::null();
static mut FX_VRAM_BLOOD_PTR: *const c_void = ptr::null();
static mut FX_VRAM_SUN_PTR: *const c_void = ptr::null();
static mut FX_VRAM_ENV_PTR: *const c_void = ptr::null();
static mut FX_VRAM_BULLET_PTR: *const c_void = ptr::null();

#[inline]
unsafe fn shield_plasma_cyan_ptr() -> *const c_void {
    if !FX_VRAM_CYAN_PTR.is_null() {
        FX_VRAM_CYAN_PTR
    } else {
        (&raw const SHIELD_PLASMA_CYAN.0) as *const c_void
    }
}

#[inline]
unsafe fn shield_plasma_gold_ptr() -> *const c_void {
    if !FX_VRAM_GOLD_PTR.is_null() {
        FX_VRAM_GOLD_PTR
    } else {
        (&raw const SHIELD_PLASMA_GOLD.0) as *const c_void
    }
}

#[inline]
unsafe fn particle_glow_ptr() -> *const c_void {
    if !FX_VRAM_GLOW_PTR.is_null() {
        FX_VRAM_GLOW_PTR
    } else {
        (&raw const PARTICLE_GLOW_TEX.0) as *const c_void
    }
}

#[inline]
unsafe fn contact_shadow_ptr() -> *const c_void {
    if !FX_VRAM_SHADOW_PTR.is_null() {
        FX_VRAM_SHADOW_PTR
    } else {
        (&raw const CONTACT_SHADOW_TEX.0) as *const c_void
    }
}

#[inline]
unsafe fn blood_splat_ptr() -> *const c_void {
    if !FX_VRAM_BLOOD_PTR.is_null() {
        FX_VRAM_BLOOD_PTR
    } else {
        (&raw const BLOOD_SPLAT_TEX.0) as *const c_void
    }
}

#[inline]
unsafe fn sun_corona_ptr() -> *const c_void {
    if !FX_VRAM_SUN_PTR.is_null() {
        FX_VRAM_SUN_PTR
    } else {
        (&raw const SUN_CORONA_TEX.0) as *const c_void
    }
}

#[inline]
pub(crate) unsafe fn env_chrome_ptr() -> *const c_void {
    ensure_shield_plasma_textures();
    if !FX_VRAM_ENV_PTR.is_null() {
        FX_VRAM_ENV_PTR
    } else {
        (&raw const ENV_CHROME_TEX.0) as *const c_void
    }
}

#[inline]
unsafe fn bullet_impact_ptr() -> *const c_void {
    if !FX_VRAM_BULLET_PTR.is_null() {
        FX_VRAM_BULLET_PTR
    } else {
        (&raw const BULLET_IMPACT_TEX.0) as *const c_void
    }
}

/// Pre-warm all 8 procedural FX textures once at startup AND upload all 28 KB permanently
/// into dedicated 2 MB eDRAM VRAM (`fx_vram`, 28 KB) before GE rendering starts!
pub unsafe fn init_procedural_textures(vram_ptr: *mut u8, vram_cap: usize) {
    ensure_shield_plasma_textures();
    const CYAN_BYTES: usize = 64 * 64 * 2;
    const GOLD_BYTES: usize = 64 * 64 * 2;
    const SMALL_BYTES: usize = 32 * 32 * 2;
    const BASE_BYTES: usize = CYAN_BYTES + GOLD_BYTES + SMALL_BYTES * 4;
    const FULL_BYTES: usize = BASE_BYTES + SMALL_BYTES * 2;
    if !vram_ptr.is_null() && vram_cap >= BASE_BYTES {
        let p_cyan = vram_ptr;
        let p_gold = p_cyan.add(CYAN_BYTES);
        let p_glow = p_gold.add(GOLD_BYTES);
        let p_shad = p_glow.add(SMALL_BYTES);
        let p_blood = p_shad.add(SMALL_BYTES);
        let p_sun = p_blood.add(SMALL_BYTES);
        ptr::copy_nonoverlapping((&raw const SHIELD_PLASMA_CYAN.0) as *const u8, p_cyan, CYAN_BYTES);
        ptr::copy_nonoverlapping((&raw const SHIELD_PLASMA_GOLD.0) as *const u8, p_gold, GOLD_BYTES);
        ptr::copy_nonoverlapping((&raw const PARTICLE_GLOW_TEX.0) as *const u8, p_glow, SMALL_BYTES);
        ptr::copy_nonoverlapping((&raw const CONTACT_SHADOW_TEX.0) as *const u8, p_shad, SMALL_BYTES);
        ptr::copy_nonoverlapping((&raw const BLOOD_SPLAT_TEX.0) as *const u8, p_blood, SMALL_BYTES);
        ptr::copy_nonoverlapping((&raw const SUN_CORONA_TEX.0) as *const u8, p_sun, SMALL_BYTES);
        FX_VRAM_CYAN_PTR = p_cyan as *const c_void;
        FX_VRAM_GOLD_PTR = p_gold as *const c_void;
        FX_VRAM_GLOW_PTR = p_glow as *const c_void;
        FX_VRAM_SHADOW_PTR = p_shad as *const c_void;
        FX_VRAM_BLOOD_PTR = p_blood as *const c_void;
        FX_VRAM_SUN_PTR = p_sun as *const c_void;
        if vram_cap >= FULL_BYTES {
            let p_env = p_sun.add(SMALL_BYTES);
            let p_bul = p_env.add(SMALL_BYTES);
            ptr::copy_nonoverlapping((&raw const ENV_CHROME_TEX.0) as *const u8, p_env, SMALL_BYTES);
            ptr::copy_nonoverlapping((&raw const BULLET_IMPACT_TEX.0) as *const u8, p_bul, SMALL_BYTES);
            FX_VRAM_ENV_PTR = p_env as *const c_void;
            FX_VRAM_BULLET_PTR = p_bul as *const c_void;
            sys::sceKernelDcacheWritebackRange(vram_ptr as *const c_void, FULL_BYTES as u32);
        } else {
            sys::sceKernelDcacheWritebackRange(vram_ptr as *const c_void, BASE_BYTES as u32);
        }
    }
}

const COMPACTED_PART_MAGIC: u32 = 0xC049_AC7D;

#[inline]
fn shared_weights_vtype(part: &PackModelPart) -> VertexType {
    if part._pad[0] != COMPACTED_PART_MAGIC {
        return VertexType::WEIGHT_8BIT | VertexType::WEIGHTS8;
    }
    match (part.bone_count as usize).clamp(1, 8) {
        1 => VertexType::WEIGHT_8BIT | VertexType::WEIGHTS1,
        2 => VertexType::WEIGHT_8BIT | VertexType::WEIGHTS2,
        3 => VertexType::WEIGHT_8BIT | VertexType::WEIGHTS3,
        4 => VertexType::WEIGHT_8BIT | VertexType::WEIGHTS4,
        5 => VertexType::WEIGHT_8BIT | VertexType::WEIGHTS5,
        6 => VertexType::WEIGHT_8BIT | VertexType::WEIGHTS6,
        7 => VertexType::WEIGHT_8BIT | VertexType::WEIGHTS7,
        _ => VertexType::WEIGHT_8BIT | VertexType::WEIGHTS8,
    }
}

#[inline]
unsafe fn shared_skinned_part_ptr(bytes: &[u8], part: &PackModelPart) -> Option<(*const c_void, usize)> {
    let vcnt = part.vertex_count as usize;
    let voff = part.vertices_offset as usize;
    if vcnt < 3 || voff >= bytes.len() {
        return None;
    }
    let has_normals = (part.flags & PART_FLAG_NORMALS) != 0;
    let tail = if has_normals { 16usize } else { 12usize };
    let stride = if part._pad[0] == COMPACTED_PART_MAGIC {
        let bc = (part.bone_count as usize).clamp(1, 8);
        ((bc + 1) & !1) + tail
    } else {
        8 + tail
    };
    if voff.checked_add(vcnt.checked_mul(stride)?)? > bytes.len() {
        return None;
    }
    Some((bytes.as_ptr().add(voff) as *const c_void, vcnt))
}

/// Compact all `PART_FLAG_SKINNED` parts in `shared.hpak` in-place from `WEIGHTS8` (20 or 24 B/vert)
/// to exact `WEIGHTS{bc}` (14..24 B/vert; idempotent via `part._pad[0] == COMPACTED_PART_MAGIC`).
unsafe fn compact_shared_parts_in_place(buf: *mut u8, sz: usize) {
    if buf.is_null() || sz < 32 {
        return;
    }
    let slice = core::slice::from_raw_parts(buf as *const u8, sz);
    let Some(hdr) = parse_shared_header(slice) else { return };
    let mcnt = hdr.model_count as usize;
    let moff = hdr.models_offset as usize;
    let m_stride = core::mem::size_of::<PackModel>();
    let p_stride = core::mem::size_of::<PackModelPart>();
    if moff + mcnt * m_stride > sz {
        return;
    }
    for mi in 0..mcnt {
        let m = *(buf.add(moff + mi * m_stride) as *const PackModel);
        for (pcnt, poff) in [
            (m.part_count as usize, m.parts_offset as usize),
            (m.lod1_part_count as usize, m.lod1_parts_offset as usize),
        ] {
            if pcnt == 0 || poff == 0 || poff + pcnt * p_stride > sz {
                continue;
            }
            for pi in 0..pcnt {
                let p_ptr = buf.add(poff + pi * p_stride) as *mut PackModelPart;
                let p = *p_ptr;
                if (p.flags & PART_FLAG_SKINNED) == 0 || p._pad[0] == COMPACTED_PART_MAGIC {
                    continue;
                }
                let has_normals = (p.flags & PART_FLAG_NORMALS) != 0;
                let src_stride = if has_normals { 24usize } else { 20usize };
                let tail = if has_normals { 16usize } else { 12usize };
                let bc = (p.bone_count as usize).clamp(1, 8);
                let vcnt = p.vertex_count as usize;
                let voff = p.vertices_offset as usize;
                if vcnt == 0 || voff + vcnt * src_stride > sz {
                    continue;
                }
                if bc <= 7 {
                    let w_pad = (bc + 1) & !1;
                    let new_stride = w_pad + tail;
                    for vi in 0..vcnt {
                        let src = buf.add(voff + vi * src_stride);
                        let dst = buf.add(voff + vi * new_stride);
                        let mut tmp = [0u8; 24];
                        ptr::copy_nonoverlapping(src, tmp.as_mut_ptr(), src_stride);
                        ptr::copy_nonoverlapping(tmp.as_ptr(), dst, bc);
                        if w_pad > bc {
                            *dst.add(bc) = 0;
                        }
                        ptr::copy_nonoverlapping(tmp.as_ptr().add(8), dst.add(w_pad), tail);
                    }
                }
                (*p_ptr)._pad[0] = COMPACTED_PART_MAGIC;
            }
        }
    }
}

/// Generate crisp tileable 64x64 Psm4444 crackling electric lightning/plasma web textures
/// matching Halo CE `characters\elite\shaders\shield plasma` (white-core electric cyan tendrils
/// for Elites & golden-amber crackling arcs for Spartans!), stored directly in PSP 16B×8R GE swizzle!
unsafe fn ensure_shield_plasma_textures() {
    if SHIELD_PLASMA_INIT {
        return;
    }
    const TAU: f32 = core::f32::consts::TAU;
    for y in 0..64usize {
        let fy = (y as f32) / 64.0;
        let by_row = (y >> 3) * 8;
        let ry = (y & 7) << 3;
        for x in 0..64usize {
            let fx = (x as f32) / 64.0;
            let swz_idx = ((by_row + (x >> 3)) << 6) | ry | (x & 7);
            let (s1, _) = psp_math::sin_cos_approx(TAU * (fx * 2.0 + fy * 1.0) + 1.3 * psp_math::sin_cos_approx(TAU * (fy * 3.0 - fx * 1.0)).0);
            let (s2, _) = psp_math::sin_cos_approx(TAU * (fx * 1.0 - fy * 3.0) + 1.2 * psp_math::sin_cos_approx(TAU * (fx * 2.0 + fy * 2.0)).0);
            let (s3, _) = psp_math::sin_cos_approx(TAU * (fx * 3.0 + fy * 2.0) + 0.9 * psp_math::sin_cos_approx(TAU * (fx * 4.0 - fy * 2.0)).0);
            let r1 = (1.0 - s1.abs()).max(0.0);
            let r2 = (1.0 - s2.abs()).max(0.0);
            let r3 = (1.0 - s3.abs()).max(0.0);
            let p1 = r1 * r1 * r1;
            let p2 = r2 * r2 * r2;
            let p3 = r3 * r3 * r3;
            let arc = (p1 * p1).max(p2 * p2).max(p3 * p3 * 0.85);
            let halo = (p1 * 0.55 + p2 * 0.55 + p3 * 0.35).min(1.0);
            let core = (arc * 1.65).clamp(0.0, 1.0);
            let glow = (halo * 0.65 + core * 0.85).clamp(0.0, 1.0);

            let cr = ((110.0 * halo + 255.0 * core).clamp(0.0, 255.0) as u16) >> 4;
            let cg = ((235.0 * halo + 255.0 * core).clamp(0.0, 255.0) as u16) >> 4;
            let cb = ((255.0 * halo + 255.0 * core).clamp(0.0, 255.0) as u16) >> 4;
            let ca = ((glow * 255.0).clamp(0.0, 255.0) as u16) >> 4;
            SHIELD_PLASMA_CYAN.0[swz_idx] = cr | (cg << 4) | (cb << 8) | (ca << 12);

            // Exact Bungie `characters\cyborg\shaders\shield hit` golden-yellow / amber plasma web:
            // keep blue very low so additive blending renders unmistakable MJOLNIR gold lightning (never pure white!).
            let gr = ((255.0 * halo + 255.0 * core).clamp(0.0, 255.0) as u16) >> 4;
            let gg = ((175.0 * halo + 226.0 * core).clamp(0.0, 255.0) as u16) >> 4;
            let gb = ((8.0 * halo + 44.0 * core).clamp(0.0, 255.0) as u16) >> 4;
            let ga = ((glow * 245.0).clamp(0.0, 255.0) as u16) >> 4;
            SHIELD_PLASMA_GOLD.0[swz_idx] = gr | (gg << 4) | (gb << 8) | (ga << 12);
        }
    }
    // Crisp 32x32 procedural swizzled Psm4444 FX textures (2 KB each, 100% resident in eDRAM!):
    //   1. PARTICLE_GLOW_TEX  — soft radial Gaussian orb for Needler, plasma bolts & sparks
    //   2. CONTACT_SHADOW_TEX — velvety umbra contact shadow / charred blast scorch radial falloff
    //   3. BLOOD_SPLAT_TEX    — organic Halo CE jagged liquid splatter + outer satellite droplets
    //   4. SUN_CORONA_TEX     — outdoor solar core + soft atmospheric halo + 6-point diffraction flare
    const DROPLETS: [(f32, f32, f32); 4] = [
        (0.66, 0.34, 0.14),
        (-0.60, 0.44, 0.13),
        (0.24, -0.72, 0.15),
        (-0.54, -0.52, 0.12),
    ];
    for y in 0..32usize {
        let dy = ((y as f32) + 0.5) * (1.0 / 16.0) - 1.0;
        let by_row = (y >> 3) * 4;
        let ry = (y & 7) << 3;
        for x in 0..32usize {
            let dx = ((x as f32) + 0.5) * (1.0 / 16.0) - 1.0;
            let swz_idx = ((by_row + (x >> 3)) << 6) | ry | (x & 7);
            let r2 = dx * dx + dy * dy;
            let r = psp_math::sqrtf_approx(r2.max(1e-6));

            // 1. Particle glow orb
            let a_glow = if r2 >= 1.0 {
                0u16
            } else {
                let t = 1.0 - r2;
                ((t * t * t * 255.0).clamp(0.0, 255.0) as u16) >> 4
            };
            PARTICLE_GLOW_TEX.0[swz_idx] = 0x0FFF | (a_glow << 12);

            // 2. Soft Gaussian contact shadow & scorch radial falloff (pure white RGB, tinted by vertex color)
            let a_shad = if r2 >= 0.96 {
                0u16
            } else {
                let t = (1.0 - r2 / 0.96).max(0.0);
                let fall = t * t * (0.50 + 0.50 * t);
                ((fall * 255.0).clamp(0.0, 255.0) as u16) >> 4
            };
            CONTACT_SHADOW_TEX.0[swz_idx] = 0x0FFF | (a_shad << 12);

            // 3. Organic Halo CE blood splatter with 3/5-harmonic irregular lobe rim + outer droplets
            let inv_r = 1.0 / r.max(1e-3);
            let nx = dx * inv_r;
            let ny = dy * inv_r;
            let c2 = nx * nx - ny * ny;
            let s2 = 2.0 * nx * ny;
            let c3 = nx * (4.0 * nx * nx - 3.0);
            let s3 = ny * (3.0 - 4.0 * ny * ny);
            let s5 = s2 * c3 + c2 * s3;
            let lobe_r = 0.58 + 0.14 * c3 + 0.09 * s5 + 0.06 * c2;
            let mut b_cov = ((lobe_r - r) * 6.5).clamp(0.0, 1.0);
            for &(ox, oy, dr) in &DROPLETS {
                let ddx = dx - ox;
                let ddy = dy - oy;
                let dd = psp_math::sqrtf_approx(ddx * ddx + ddy * ddy);
                let dc = ((dr - dd) * 10.0).clamp(0.0, 0.92);
                if dc > b_cov {
                    b_cov = dc;
                }
            }
            // Subtle darker wet rim & glossy bright core in RGB
            let b_rgb = if b_cov > 0.05 {
                let shade = (11.0 + (1.0 - (r / lobe_r).clamp(0.0, 1.0)) * 4.0).clamp(9.0, 15.0) as u16;
                shade | (shade << 4) | (shade << 8)
            } else {
                0x0FFF
            };
            let a_blood = ((b_cov * 255.0).clamp(0.0, 255.0) as u16) >> 4;
            BLOOD_SPLAT_TEX.0[swz_idx] = b_rgb | (a_blood << 12);

            // 4. Outdoor Halo CE sun corona + subtle 6-point lens diffraction starburst
            let a_sun = if r >= 1.0 {
                0u16
            } else {
                let core_t = (1.0 - r * 3.1).max(0.0);
                let halo_t = (1.0 - r).max(0.0);
                let c3_abs = c3.abs();
                let ray_p = c3_abs * c3_abs;
                let ray = ray_p * ray_p * ray_p * halo_t * halo_t * 0.46;
                let val = (core_t * core_t + halo_t * halo_t * halo_t * 0.62 + ray).clamp(0.0, 1.0);
                ((val * 255.0).clamp(0.0, 255.0) as u16) >> 4
            };
            SUN_CORONA_TEX.0[swz_idx] = 0x0FFF | (a_sun << 12);

            // 5. V8 Spherical Chrome / Sky-Horizon Environment Map (Psm5650 swizzled, 2 KB in eDRAM!)
            //    High-contrast studio chrome: crisp silver-white horizon band at `dy ~ 0`, subtle cool-sky
            //    gradient + bright solar specular glint above, and deep metallic charcoal ground bounce below.
            let sky_t = ((-dy) * 0.5 + 0.5).clamp(0.0, 1.0);
            let horiz = (1.0 - (dy * 4.8).abs()).clamp(0.0, 1.0);
            let horiz_band = horiz * horiz;
            let sdx = dx - 0.34;
            let sdy = dy + 0.42;
            let sun_d2 = sdx * sdx + sdy * sdy;
            let sun_spec = (1.0 - sun_d2 * 4.0).max(0.0);
            let sun_peak = sun_spec * sun_spec * sun_spec;
            let rim_glow = (r2 * 0.36).min(0.36);
            let er = (0.06 + sky_t * 0.32 + horiz_band * 0.44 + sun_peak * 0.92 + rim_glow * 0.22).clamp(0.0, 1.0);
            let eg = (0.07 + sky_t * 0.36 + horiz_band * 0.46 + sun_peak * 0.90 + rim_glow * 0.24).clamp(0.0, 1.0);
            let eb = (0.09 + sky_t * 0.43 + horiz_band * 0.48 + sun_peak * 0.85 + rim_glow * 0.28).clamp(0.0, 1.0);
            let r5 = ((er * 31.0 + 0.5) as u16).min(31);
            let g6 = ((eg * 63.0 + 0.5) as u16).min(63);
            let b5 = ((eb * 31.0 + 0.5) as u16).min(31);
            ENV_CHROME_TEX.0[swz_idx] = r5 | (g6 << 5) | (b5 << 11);

            // 6. V8 Crisp Halo CE Wall Bullet Hole & Plasma Burn Impact Mark (Psm4444 swizzled, 2 KB in eDRAM!)
            //    Tight deep charred crater core + crisp subtle chipped mineral/metal edge (zero foggy grey halo!).
            let crack_r = 0.58 + 0.12 * c3 + 0.07 * s5;
            let hole_t = ((0.40 - r) * 7.5).clamp(0.0, 1.0);
            let ring_t = ((crack_r - r) * 5.8).clamp(0.0, 1.0);
            let a_bul = (hole_t * 0.96 + ring_t * 0.52).clamp(0.0, 1.0);
            let edge_rim = ((r - 0.34) * 5.0).clamp(0.0, 1.0) * (1.0 - (r - 0.52).max(0.0) * 4.5).clamp(0.0, 1.0);
            let lum = (3.0 + edge_rim * 8.0).clamp(3.0, 11.0) as u16;
            let a_b4 = ((a_bul * 255.0).clamp(0.0, 255.0) as u16) >> 4;
            BULLET_IMPACT_TEX.0[swz_idx] = lum | (lum << 4) | (lum << 8) | (a_b4 << 12);
        }
    }
    sys::sceKernelDcacheWritebackRange((&raw const SHIELD_PLASMA_CYAN.0) as *const c_void, (64 * 64 * 2) as u32);
    sys::sceKernelDcacheWritebackRange((&raw const SHIELD_PLASMA_GOLD.0) as *const c_void, (64 * 64 * 2) as u32);
    sys::sceKernelDcacheWritebackRange((&raw const PARTICLE_GLOW_TEX.0) as *const c_void, (32 * 32 * 2) as u32);
    sys::sceKernelDcacheWritebackRange((&raw const CONTACT_SHADOW_TEX.0) as *const c_void, (32 * 32 * 2) as u32);
    sys::sceKernelDcacheWritebackRange((&raw const BLOOD_SPLAT_TEX.0) as *const c_void, (32 * 32 * 2) as u32);
    sys::sceKernelDcacheWritebackRange((&raw const SUN_CORONA_TEX.0) as *const c_void, (32 * 32 * 2) as u32);
    sys::sceKernelDcacheWritebackRange((&raw const ENV_CHROME_TEX.0) as *const c_void, (32 * 32 * 2) as u32);
    sys::sceKernelDcacheWritebackRange((&raw const BULLET_IMPACT_TEX.0) as *const c_void, (32 * 32 * 2) as u32);
    SHIELD_PLASMA_INIT = true;
}

/// V4 Halo CE Outdoor Sun Corona & 3-Ghost Lens Flare (1 single 30-vert `TRANSFORM_2D` additive GE call!).
/// Smoothly blooms in/out when the sun clears cliffs/forerunner walls (occluded via 1 world raycast).
pub unsafe fn draw_outdoor_sun_flare(
    sun_dir_world: [f32; 3],
    right: [f32; 3],
    cam_up: [f32; 3],
    fwd: [f32; 3],
    half_tan_y: f32,
    sun_rgb: [f32; 3],
    visible: bool,
) -> u32 {
    static mut SUN_FLARE_VIS: f32 = 0.0;
    let z = sun_dir_world[0] * fwd[0] + sun_dir_world[1] * fwd[1] + sun_dir_world[2] * fwd[2];
    let target = if visible && z > 0.32 {
        let x = sun_dir_world[0] * right[0] + sun_dir_world[1] * right[1] + sun_dir_world[2] * right[2];
        let y = sun_dir_world[0] * cam_up[0] + sun_dir_world[1] * cam_up[1] + sun_dir_world[2] * cam_up[2];
        let half_tan_x = half_tan_y * (480.0 / 272.0);
        let ndc_x = x / (z * half_tan_x.max(0.05));
        let ndc_y = y / (z * half_tan_y.max(0.05));
        let edge_x = (1.18 - ndc_x.abs()).clamp(0.0, 0.35) * (1.0 / 0.35);
        let edge_y = (1.18 - ndc_y.abs()).clamp(0.0, 0.35) * (1.0 / 0.35);
        (edge_x * edge_y * ((z - 0.32) * 2.4).clamp(0.0, 1.0)).clamp(0.0, 1.0)
    } else {
        0.0
    };
    SUN_FLARE_VIS += (target - SUN_FLARE_VIS) * 0.24;
    if SUN_FLARE_VIS < 0.02 || z <= 0.28 {
        return 0;
    }
    let x = sun_dir_world[0] * right[0] + sun_dir_world[1] * right[1] + sun_dir_world[2] * right[2];
    let y = sun_dir_world[0] * cam_up[0] + sun_dir_world[1] * cam_up[1] + sun_dir_world[2] * cam_up[2];
    let half_tan_x = half_tan_y * (480.0 / 272.0);
    let sx = 240.0 + (x / (z * half_tan_x.max(0.05))) * 240.0;
    let sy = 136.0 - (y / (z * half_tan_y.max(0.05))) * 136.0;

    #[repr(C, align(4))]
    #[derive(Clone, Copy)]
    struct Flare2DVert {
        u: f32,
        v: f32,
        color: u32,
        x: f32,
        y: f32,
        z: f32,
    }
    let verts = sys::sceGuGetMemory((54 * core::mem::size_of::<Flare2DVert>()) as i32) as *mut Flare2DVert;
    if verts.is_null() {
        return 0;
    }
    let v = SUN_FLARE_VIS;
    let pack = |r: f32, g: f32, b: f32, a: f32| -> u32 {
        let cr = (r.clamp(0.0, 1.0) * 255.0) as u32;
        let cg = (g.clamp(0.0, 1.0) * 255.0) as u32;
        let cb = (b.clamp(0.0, 1.0) * 255.0) as u32;
        let ca = (a.clamp(0.0, 1.0) * 255.0) as u32;
        (ca << 24) | (cb << 16) | (cg << 8) | cr
    };
    let dx_c = 240.0 - sx;
    let dy_c = 136.0 - sy;
    // Subtle full-screen warm golden glare wash when staring directly toward the unoccluded sun!
    let direct_glare = ((z - 0.72) * 3.2).clamp(0.0, 1.0) * v;
    let sprites: [(f32, f32, f32, f32, u32); 9] = [
        // 0. Subtle warm atmospheric screen glare wash around sun direction
        (sx, sy, 230.0, 165.0, pack(sun_rgb[0], sun_rgb[1] * 0.90, sun_rgb[2] * 0.68, direct_glare * 0.16)),
        // 1. Wide golden Halo atmospheric sun corona
        (sx, sy, 58.0, 58.0, pack(sun_rgb[0], sun_rgb[1] * 0.94, sun_rgb[2] * 0.78, v * 0.72)),
        // 2. Horizontal anamorphic optical streak across the solar core
        (sx, sy, 86.0, 11.0, pack(1.0, 0.95, 0.82, v * 0.42)),
        // 3. Crisp blazing solar core
        (sx, sy, 20.0, 20.0, pack(1.0, 0.99, 0.94, v * 0.88)),
        // 4. Near warm amber-gold optical ghost
        (sx + dx_c * 0.42, sy + dy_c * 0.42, 14.0, 14.0, pack(1.0, 0.86, 0.52, v * 0.25)),
        // 5. Mid emerald-teal chromatic iris ghost
        (sx + dx_c * 0.78, sy + dy_c * 0.78, 9.0, 9.0, pack(0.46, 0.96, 0.78, v * 0.20)),
        // 6. Opposite-side Halo turquoise-cyan lens disc
        (sx + dx_c * 1.38, sy + dy_c * 1.38, 26.0, 26.0, pack(0.42, 0.86, 1.0, v * 0.21)),
        // 7. Chromatic violet-rose outer ring ghost
        (sx + dx_c * 1.68, sy + dy_c * 1.68, 16.0, 16.0, pack(0.86, 0.52, 1.0, v * 0.16)),
        // 8. Far subtle golden-peach glint
        (sx + dx_c * 1.94, sy + dy_c * 1.94, 11.0, 11.0, pack(1.0, 0.74, 0.46, v * 0.17)),
    ];
    let mut wi = 0usize;
    for &(cx, cy, rx, ry, col) in &sprites {
        if (col >> 24) < 3 {
            continue;
        }
        let x0 = cx - rx;
        let y0 = cy - ry;
        let x1 = cx + rx;
        let y1 = cy + ry;
        let v0 = Flare2DVert { u: 0.0, v: 0.0, color: col, x: x0, y: y0, z: 0.0 };
        let v1 = Flare2DVert { u: 32.0, v: 0.0, color: col, x: x1, y: y0, z: 0.0 };
        let v2 = Flare2DVert { u: 32.0, v: 32.0, color: col, x: x1, y: y1, z: 0.0 };
        let v3 = Flare2DVert { u: 0.0, v: 32.0, color: col, x: x0, y: y1, z: 0.0 };
        verts.add(wi).write(v0);
        verts.add(wi + 1).write(v1);
        verts.add(wi + 2).write(v2);
        verts.add(wi + 3).write(v0);
        verts.add(wi + 4).write(v2);
        verts.add(wi + 5).write(v3);
        wi += 6;
    }
    if wi == 0 {
        return 0;
    }

    ensure_shield_plasma_textures();
    sys::sceGuDisable(GuState::DepthTest);
    sys::sceGuDisable(GuState::Fog);
    sys::sceGuDisable(GuState::CullFace);
    sys::sceGuDisable(GuState::Dither);
    sys::sceGuEnable(GuState::Texture2D);
    sys::sceGuEnable(GuState::Blend);
    sys::sceGuBlendFunc(BlendOp::Add, BlendFactor::SrcAlpha, BlendFactor::Fix, 0, 0xFFFF_FFFF);
    sys::sceGuTexMode(TexturePixelFormat::Psm4444, 0, 0, 1);
    sys::sceGuTexImage(MipmapLevel::None, 32, 32, 32, sun_corona_ptr());
    sys::sceGuTexFlush();
    sys::sceGuTexFunc(TextureEffect::Modulate, TextureColorComponent::Rgba);
    sys::sceGuTexFilter(TextureFilter::Linear, TextureFilter::Linear);
    sys::sceGuTexWrap(GuTexWrapMode::Clamp, GuTexWrapMode::Clamp);
    sys::sceGuTexScale(1.0, 1.0);
    sys::sceGuTexOffset(0.0, 0.0);
    sys::sceGuDrawArray(
        GuPrimitive::Triangles,
        VertexType::TEXTURE_32BITF
            | VertexType::COLOR_8888
            | VertexType::VERTEX_32BITF
            | VertexType::TRANSFORM_2D,
        wi as i32,
        ptr::null_mut(),
        verts as *const c_void,
    );
    sys::sceGuTexWrap(GuTexWrapMode::Repeat, GuTexWrapMode::Repeat);
    sys::sceGuEnable(GuState::Dither);
    sys::sceGuDisable(GuState::Blend);
    sys::sceGuEnable(GuState::CullFace);
    sys::sceGuEnable(GuState::DepthTest);
    10
}

/// 343 Guilty Spark (`ff_spark`) swamp horror atmosphere: 18 world-anchored drifting pale-olive
/// Flood spore motes (brightened inside the helmet flashlight beam!) + 14 faint diagonal rain streaks,
/// batched in a single lightweight `GU_TRIANGLES` call with full PSP-3000 GE state restore.
pub unsafe fn draw_swamp_atmosphere(
    cam_pos: [f32; 3],
    fwd: [f32; 3],
    right: [f32; 3],
    up: [f32; 3],
    flashlight_on: bool,
    frame_idx: u32,
    fog_abgr: u32,
) -> u32 {
    const SPORE_COUNT: usize = 18;
    const RAIN_COUNT: usize = 14;
    const MAX_VERTS: usize = (SPORE_COUNT + RAIN_COUNT) * 6;
    let verts = sys::sceGuGetMemory((MAX_VERTS * core::mem::size_of::<TexShadowVert>()) as i32)
        as *mut TexShadowVert;
    if verts.is_null() {
        return 0;
    }

    let t = (frame_idx as f32) * (1.0 / 30.0);
    let wrap = |v: f32, span: f32| -> f32 {
        let mut r = v % span;
        if r < 0.0 { r += span; }
        r - span * 0.5
    };
    let mut wi = 0usize;

    // 1. Drifting translucent olive-gold Flood spore motes (12 wu wrapped volume around camera)
    const SPORE_SPAN: f32 = 12.0;
    for i in 0..SPORE_COUNT {
        let seed = ((i as u32).wrapping_mul(2654435761)) ^ 0x9E37_79B9;
        let sx = ((seed & 0xFF) as f32) * (SPORE_SPAN / 255.0);
        let sy = (((seed >> 8) & 0xFF) as f32) * (SPORE_SPAN / 255.0);
        let sz = (((seed >> 16) & 0xFF) as f32) * (6.0 / 255.0);
        let phase = (((seed >> 24) & 0xFF) as f32) * 0.025;
        let (sb, cb) = psp_math::sin_cos_approx(t * 0.75 + phase);
        let wx = sx + t * 0.22 + cb * 0.35;
        let wy = sy - t * 0.16 + sb * 0.35;
        let wz = sz + t * 0.12 + sb * 0.18;
        let rx = wrap(wx - cam_pos[0], SPORE_SPAN);
        let ry = wrap(wy - cam_pos[1], SPORE_SPAN);
        let rz = wrap(wz - cam_pos[2], 6.0);
        let depth = rx * fwd[0] + ry * fwd[1] + rz * fwd[2];
        if depth < 0.65 || depth > 9.5 {
            continue;
        }
        let px = cam_pos[0] + rx;
        let py = cam_pos[1] + ry;
        let pz = cam_pos[2] + rz;
        let d_inv = 1.0 / psp_math::sqrtf_approx(rx * rx + ry * ry + rz * rz).max(0.2);
        let cone = (depth * d_inv).clamp(0.0, 1.0);
        let lit = if flashlight_on && cone > 0.80 {
            ((cone - 0.80) * 5.0).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let alpha = ((58.0 + lit * 115.0) * (1.0 - depth / 10.5)).clamp(16.0, 175.0) as u32;
        let col = (alpha << 24) | if lit > 0.25 { 0x0078_D8B8 } else { 0x0052_947C };
        let rad = 0.032 + ((i & 3) as f32) * 0.008;
        let ux = right[0] * rad;
        let uy = right[1] * rad;
        let uz = right[2] * rad;
        let vx = up[0] * rad;
        let vy = up[1] * rad;
        let vz = up[2] * rad;
        let q0 = TexShadowVert { u: 0.0, v: 0.0, color: col, x: px - ux - vx, y: py - uy - vy, z: pz - uz - vz };
        let q1 = TexShadowVert { u: 1.0, v: 0.0, color: col, x: px + ux - vx, y: py + uy - vy, z: pz + uz - vz };
        let q2 = TexShadowVert { u: 1.0, v: 1.0, color: col, x: px + ux + vx, y: py + uy + vy, z: pz + uz + vz };
        let q3 = TexShadowVert { u: 0.0, v: 1.0, color: col, x: px - ux + vx, y: py - uy + vy, z: pz - uz + vz };
        verts.add(wi).write(q0);
        verts.add(wi + 1).write(q1);
        verts.add(wi + 2).write(q2);
        verts.add(wi + 3).write(q0);
        verts.add(wi + 4).write(q2);
        verts.add(wi + 5).write(q3);
        wi += 6;
    }

    // 2. Faint slanted swamp rain streaks (8 wu wrapped volume around camera)
    const RAIN_SPAN: f32 = 8.0;
    for i in 0..RAIN_COUNT {
        let seed = ((i as u32).wrapping_mul(2246822519)) ^ 0x517C_C1B7;
        let sx = ((seed & 0xFF) as f32) * (RAIN_SPAN / 255.0);
        let sy = (((seed >> 8) & 0xFF) as f32) * (RAIN_SPAN / 255.0);
        let sz = (((seed >> 16) & 0xFF) as f32) * (6.0 / 255.0);
        let rx = wrap(sx + t * 0.85 - cam_pos[0], RAIN_SPAN);
        let ry = wrap(sy + t * 0.35 - cam_pos[1], RAIN_SPAN);
        let rz = wrap(sz - t * 9.5 - cam_pos[2], 6.0);
        let depth = rx * fwd[0] + ry * fwd[1] + rz * fwd[2];
        if depth < 0.75 || depth > 7.5 {
            continue;
        }
        let px = cam_pos[0] + rx;
        let py = cam_pos[1] + ry;
        let pz = cam_pos[2] + rz;
        let alpha = ((36.0 + if flashlight_on { 28.0 } else { 0.0 }) * (1.0 - depth / 8.0)).clamp(12.0, 72.0) as u32;
        let col = (alpha << 24) | 0x00D8_C8B8;
        let rw = 0.0085f32;
        let rh = 0.24f32;
        let ux = right[0] * rw;
        let uy = right[1] * rw;
        let uz = right[2] * rw;
        let vx = 0.032f32;
        let vy = 0.012f32;
        let vz = rh;
        let q0 = TexShadowVert { u: 0.2, v: 0.0, color: col, x: px - ux - vx, y: py - uy - vy, z: pz - uz - vz };
        let q1 = TexShadowVert { u: 0.8, v: 0.0, color: col, x: px + ux - vx, y: py + uy - vy, z: pz + uz - vz };
        let q2 = TexShadowVert { u: 0.8, v: 1.0, color: col, x: px + ux + vx, y: py + uy + vy, z: pz + uz + vz };
        let q3 = TexShadowVert { u: 0.2, v: 1.0, color: col, x: px - ux + vx, y: py - uy + vy, z: pz - uz + vz };
        verts.add(wi).write(q0);
        verts.add(wi + 1).write(q1);
        verts.add(wi + 2).write(q2);
        verts.add(wi + 3).write(q0);
        verts.add(wi + 4).write(q2);
        verts.add(wi + 5).write(q3);
        wi += 6;
    }

    if wi == 0 {
        return 0;
    }
    ensure_shield_plasma_textures();
    sys::sceGuEnable(GuState::Texture2D);
    sys::sceGuDisable(GuState::CullFace);
    sys::sceGuDisable(GuState::Dither);
    sys::sceGuEnable(GuState::Blend);
    sys::sceGuBlendFunc(BlendOp::Add, BlendFactor::SrcAlpha, BlendFactor::OneMinusSrcAlpha, 0, 0);
    sys::sceGuSendCommandi(sys::GeCommand::FogColor, 0);
    sys::sceGuDepthMask(1);
    sys::sceGuTexMode(TexturePixelFormat::Psm4444, 0, 0, 1);
    sys::sceGuTexImage(MipmapLevel::None, 32, 32, 32, particle_glow_ptr());
    sys::sceGuTexFlush();
    sys::sceGuTexFunc(TextureEffect::Modulate, TextureColorComponent::Rgba);
    sys::sceGuTexFilter(TextureFilter::Linear, TextureFilter::Linear);
    sys::sceGuTexWrap(GuTexWrapMode::Clamp, GuTexWrapMode::Clamp);
    sys::sceGuTexScale(1.0, 1.0);
    sys::sceGuTexOffset(0.0, 0.0);
    sys::sceGumMatrixMode(MatrixMode::Model);
    sys::sceGumLoadIdentity();
    sys::sceGumDrawArray(
        GuPrimitive::Triangles,
        VertexType::TEXTURE_32BITF | VertexType::COLOR_8888 | VertexType::VERTEX_32BITF | VertexType::TRANSFORM_3D,
        wi as i32,
        ptr::null_mut(),
        verts as *const c_void,
    );
    sys::sceGuTexWrap(GuTexWrapMode::Repeat, GuTexWrapMode::Repeat);
    sys::sceGuDepthMask(0);
    sys::sceGuDisable(GuState::Blend);
    sys::sceGuEnable(GuState::Dither);
    sys::sceGuEnable(GuState::CullFace);
    sys::sceGuSendCommandi(sys::GeCommand::FogColor, (fog_abgr & 0x00FF_FFFF) as i32);
    (wi / 3) as u32
}

/// V7-1: Render-only ejecting spinning brass shell casings & rising muzzle gunsmoke wisps
/// (zero `World` struct overhead, zero checkpoint/sim determinism impact!).
#[derive(Clone, Copy)]
struct ShellCasing {
    pos: [f32; 3],
    vel: [f32; 3],
    spin: f32,
    spin_vel: f32,
    ttl: u8,
}

impl ShellCasing {
    const EMPTY: Self = Self { pos: [0.0; 3], vel: [0.0; 3], spin: 0.0, spin_vel: 0.0, ttl: 0 };
}

#[derive(Clone, Copy)]
struct SmokeWisp {
    pos: [f32; 3],
    vel: [f32; 3],
    size: f32,
    grow: f32,
    rgb: u32,
    alpha_max: u8,
    gravity: f32,
    ttl: u8,
    max_ttl: u8,
}

impl SmokeWisp {
    const EMPTY: Self = Self {
        pos: [0.0; 3],
        vel: [0.0; 3],
        size: 0.0,
        grow: 0.008,
        rgb: 0x00D8_D4CC,
        alpha_max: 68,
        gravity: -0.04,
        ttl: 0,
        max_ttl: 1,
    };
}

const MAX_SHELL_CASINGS: usize = 24;
const MAX_SMOKE_WISPS: usize = 48;
static mut SHELL_CASINGS: [ShellCasing; MAX_SHELL_CASINGS] = [ShellCasing::EMPTY; MAX_SHELL_CASINGS];
static mut SHELL_CURSOR: usize = 0;
static mut MUZZLE_SMOKE: [SmokeWisp; MAX_SMOKE_WISPS] = [SmokeWisp::EMPTY; MAX_SMOKE_WISPS];
static mut SMOKE_CURSOR: usize = 0;
static mut VFX_LAST_TICK: u32 = u32::MAX;
static mut VFX_LAST_WEAP: u8 = u8::MAX;
static mut VFX_LAST_MAG: u16 = 0;
static mut VFX_LAST_DECAL_ID: u32 = 0;
static mut VFX_RNG: u32 = 0x51A7_C0DE;

#[inline]
unsafe fn push_soft_plume(
    pos: [f32; 3],
    vel: [f32; 3],
    size: f32,
    grow: f32,
    rgb: u32,
    alpha_max: u8,
    gravity: f32,
    ttl: u8,
) {
    MUZZLE_SMOKE[SMOKE_CURSOR % MAX_SMOKE_WISPS] = SmokeWisp {
        pos,
        vel,
        size,
        grow,
        rgb,
        alpha_max,
        gravity,
        ttl,
        max_ttl: ttl.max(1),
    };
    SMOKE_CURSOR = SMOKE_CURSOR.wrapping_add(1);
}

#[inline]
unsafe fn vfx_next_f() -> f32 {
    VFX_RNG = VFX_RNG.wrapping_mul(1664525).wrapping_add(1013904223);
    ((VFX_RNG >> 8) as f32) * (1.0 / 16777216.0)
}

unsafe fn step_and_draw_weapon_vfx(
    world: &World,
    cam_pos: [f32; 3],
    cam_fwd: [f32; 3],
    cam_right: [f32; 3],
    cam_up: [f32; 3],
    fog_abgr: u32,
) -> u32 {
    let p = world.player();
    let wslot = p.weapons[p.active_weapon as usize];
    let wk = wslot.kind;
    let wk_id = wk as u8;
    let is_ballistic = matches!(wk, WeaponKind::AssaultRifle | WeaponKind::Pistol | WeaponKind::SniperRifle);

    // Step simulation once per game tick (never double-steps when paused!)
    if VFX_LAST_TICK != world.tick_count {
        let reset = VFX_LAST_TICK == u32::MAX || world.tick_count < VFX_LAST_TICK || world.tick_count - VFX_LAST_TICK > 30;
        if reset {
            SHELL_CASINGS = [ShellCasing::EMPTY; MAX_SHELL_CASINGS];
            MUZZLE_SMOKE = [SmokeWisp::EMPTY; MAX_SMOKE_WISPS];
        } else {
            // Spawn 1 spinning brass casing + 1 rising barrel gunsmoke wisp per fired ballistic round!
            if is_ballistic
                && !p.scoped
                && p.zoom_level == 0
                && world.biped_vehicle(world.player_index).is_none()
                && p.reload_timer == 0
                && VFX_LAST_WEAP == wk_id
                && wslot.mag_ammo < VFX_LAST_MAG
            {
                let jitter_r = (vfx_next_f() - 0.5) * 0.45;
                let jitter_u = (vfx_next_f() - 0.5) * 0.35;
                let ej_pos = [
                    cam_pos[0] + cam_fwd[0] * 0.42 + cam_right[0] * 0.19 - cam_up[0] * 0.11,
                    cam_pos[1] + cam_fwd[1] * 0.42 + cam_right[1] * 0.19 - cam_up[1] * 0.11,
                    cam_pos[2] + cam_fwd[2] * 0.42 + cam_right[2] * 0.19 - cam_up[2] * 0.11,
                ];
                let r_spd = 1.95 + jitter_r;
                let u_spd = 1.15 + jitter_u;
                let f_spd = 0.35;
                SHELL_CASINGS[SHELL_CURSOR % MAX_SHELL_CASINGS] = ShellCasing {
                    pos: ej_pos,
                    vel: [
                        p.vel[0] + cam_right[0] * r_spd + cam_up[0] * u_spd + cam_fwd[0] * f_spd,
                        p.vel[1] + cam_right[1] * r_spd + cam_up[1] * u_spd + cam_fwd[1] * f_spd,
                        p.vel[2] + cam_right[2] * r_spd + cam_up[2] * u_spd + cam_fwd[2] * f_spd,
                    ],
                    spin: vfx_next_f() * 6.28,
                    spin_vel: 0.42 + vfx_next_f() * 0.38,
                    ttl: 24,
                };
                SHELL_CURSOR = SHELL_CURSOR.wrapping_add(1);

                let m_pos = [
                    cam_pos[0] + cam_fwd[0] * 0.68 + cam_right[0] * 0.13 - cam_up[0] * 0.09,
                    cam_pos[1] + cam_fwd[1] * 0.68 + cam_right[1] * 0.13 - cam_up[1] * 0.09,
                    cam_pos[2] + cam_fwd[2] * 0.68 + cam_right[2] * 0.13 - cam_up[2] * 0.09,
                ];
                push_soft_plume(
                    m_pos,
                    [
                        p.vel[0] * 0.25 + cam_fwd[0] * 0.35 + cam_right[0] * (jitter_r * 0.4),
                        p.vel[1] * 0.25 + cam_fwd[1] * 0.35 + cam_right[1] * (jitter_r * 0.4),
                        p.vel[2] * 0.25 + cam_fwd[2] * 0.35 + 0.42,
                    ],
                    0.045,
                    0.008,
                    0x00D8_D4CC,
                    68,
                    -0.04,
                    16,
                );
            }

            // V8-5a: Plasma Rifle / Plasma Pistol overheat & high-heat vent steam puffs!
            let is_plasma_w = matches!(wk, WeaponKind::PlasmaRifle | WeaponKind::PlasmaPistol);
            if is_plasma_w
                && (p.plasma_overheated || p.plasma_heat > 0.78)
                && !p.scoped
                && world.biped_vehicle(world.player_index).is_none()
                && (world.tick_count & 1) == 0
            {
                let jr = (vfx_next_f() - 0.5) * 0.28;
                let s_pos = [
                    cam_pos[0] + cam_fwd[0] * 0.52 + cam_right[0] * (0.14 + jr * 0.15) - cam_up[0] * 0.08,
                    cam_pos[1] + cam_fwd[1] * 0.52 + cam_right[1] * (0.14 + jr * 0.15) - cam_up[1] * 0.08,
                    cam_pos[2] + cam_fwd[2] * 0.52 + cam_right[2] * (0.14 + jr * 0.15) - cam_up[2] * 0.08,
                ];
                let tint = if p.plasma_overheated { 0x00F8_E8D8 } else { 0x00F4_E4C4 };
                push_soft_plume(
                    s_pos,
                    [
                        p.vel[0] * 0.25 + cam_right[0] * jr + cam_fwd[0] * 0.18,
                        p.vel[1] * 0.25 + cam_right[1] * jr + cam_fwd[1] * 0.18,
                        p.vel[2] * 0.25 + 0.62,
                    ],
                    0.036,
                    0.011,
                    tint,
                    if p.plasma_overheated { 98 } else { 64 },
                    -0.06,
                    15,
                );
            }

            // V8-5b: Warthog tire dust / sand plumes & Ghost hover ground wake + shallow water splashes!
            let mid_now = world.script_vm.mission_id;
            let water_z: Option<f32> = match mid_now {
                3 => Some(0.18),  // Silent Cartographer (`b30`) beach surf
                11 => Some(-0.62), // Battle Creek (`beavercreek`) stream
                _ => None,
            };
            let dust_rgb: u32 = match mid_now {
                3 => 0x008A_B4CC,  // Warm beach sand
                10 => 0x0074_98B2, // Blood Gulch canyon dust
                _ => 0x0082_949E,  // Dirt / gravel dust
            };
            if (world.tick_count & 1) == 0 {
                for v in &world.vehicles {
                    if !v.active { continue; }
                    let is_hog = v.kind == halo_sim::vehicle::VehicleKind::Warthog;
                    let is_ghost = v.kind == halo_sim::vehicle::VehicleKind::Ghost;
                    let is_scorp = v.kind == halo_sim::vehicle::VehicleKind::Scorpion;
                    if !is_hog && !is_ghost && !is_scorp { continue; }
                    let dx = v.pos[0] - cam_pos[0];
                    let dy = v.pos[1] - cam_pos[1];
                    let dz = v.pos[2] - cam_pos[2];
                    if dx * dx + dy * dy + dz * dz > 44.0 * 44.0 { continue; }
                    let hspd2 = v.vel[0] * v.vel[0] + v.vel[1] * v.vel[1];
                    let min_spd = if is_scorp { 1.1 } else { 1.8 };
                    if hspd2 < min_spd * min_spd { continue; }
                    if (is_hog || is_scorp) && !v.on_ground { continue; }
                    let in_water = water_z.is_some_and(|wz| v.pos[2] <= wz + 0.12);
                    let side = if (world.tick_count & 2) == 0 {
                        if is_scorp { 0.78f32 } else { 0.56f32 }
                    } else if is_scorp {
                        -0.78f32
                    } else {
                        -0.56f32
                    };
                    let vl = v.left();
                    let back = if is_scorp { 1.25f32 } else if is_hog { 0.92f32 } else { 0.55f32 };
                    let p0 = [
                        v.pos[0] - v.forward[0] * back + vl[0] * side,
                        v.pos[1] - v.forward[1] * back + vl[1] * side,
                        v.pos[2] + 0.12,
                    ];
                    let jx = (vfx_next_f() - 0.5) * 0.55;
                    let jy = (vfx_next_f() - 0.5) * 0.55;
                    if in_water {
                        push_soft_plume(
                            p0,
                            [v.vel[0] * 0.18 + jx, v.vel[1] * 0.18 + jy, 1.35 + vfx_next_f() * 0.6],
                            0.14,
                            0.028,
                            0x00FA_ECE0,
                            112,
                            0.12,
                            18,
                        );
                    } else {
                        push_soft_plume(
                            p0,
                            [v.vel[0] * 0.12 + jx, v.vel[1] * 0.12 + jy, 0.55 + vfx_next_f() * 0.35],
                            0.16,
                            0.032,
                            dust_rgb,
                            78,
                            -0.02,
                            22,
                        );
                    }
                }
            }

            // V8-5c: Wading footstep & bullet/plasma impact water splashes on `b30` surf & `beavercreek` creek!
            if let Some(wz) = water_z {
                if (world.tick_count % 5) == 0 {
                    for b in &world.bipeds {
                        if !b.active || b.health <= 0.0 || b.pos[2] > wz + 0.06 { continue; }
                        let hspd2 = b.vel[0] * b.vel[0] + b.vel[1] * b.vel[1];
                        if hspd2 < 0.7 * 0.7 { continue; }
                        let dx = b.pos[0] - cam_pos[0];
                        let dy = b.pos[1] - cam_pos[1];
                        let dz = b.pos[2] - cam_pos[2];
                        if dx * dx + dy * dy + dz * dz > 28.0 * 28.0 { continue; }
                        let jx = (vfx_next_f() - 0.5) * 0.5;
                        let jy = (vfx_next_f() - 0.5) * 0.5;
                        push_soft_plume(
                            [b.pos[0], b.pos[1], wz + 0.04],
                            [jx, jy, 1.15 + vfx_next_f() * 0.45],
                            0.09,
                            0.022,
                            0x00FA_ECE2,
                            104,
                            0.14,
                            15,
                        );
                    }
                }
                let mut newest_id = VFX_LAST_DECAL_ID;
                for d in &world.decals {
                    if !d.active || d.id <= VFX_LAST_DECAL_ID { continue; }
                    if d.id > newest_id { newest_id = d.id; }
                    if d.pos[2] <= wz + 0.14 {
                        for _ in 0..2 {
                            let jx = (vfx_next_f() - 0.5) * 0.7;
                            let jy = (vfx_next_f() - 0.5) * 0.7;
                            push_soft_plume(
                                [d.pos[0], d.pos[1], wz + 0.05],
                                [jx, jy, 1.45 + vfx_next_f() * 0.7],
                                0.08,
                                0.024,
                                0x00FF_F4E8,
                                122,
                                0.16,
                                16,
                            );
                        }
                    }
                }
                VFX_LAST_DECAL_ID = newest_id;
            }

            const DT: f32 = 1.0 / 30.0;
            for sc in (&mut *(&raw mut SHELL_CASINGS)).iter_mut() {
                if sc.ttl == 0 { continue; }
                sc.pos[0] += sc.vel[0] * DT;
                sc.pos[1] += sc.vel[1] * DT;
                sc.pos[2] += sc.vel[2] * DT;
                sc.vel[2] -= 9.5 * DT;
                sc.spin += sc.spin_vel;
                sc.ttl -= 1;
            }
            for sw in (&mut *(&raw mut MUZZLE_SMOKE)).iter_mut() {
                if sw.ttl == 0 { continue; }
                sw.pos[0] += sw.vel[0] * DT;
                sw.pos[1] += sw.vel[1] * DT;
                sw.pos[2] += sw.vel[2] * DT;
                sw.vel[0] *= 0.90;
                sw.vel[1] *= 0.90;
                sw.vel[2] = sw.vel[2] * 0.92 - sw.gravity;
                sw.size += sw.grow;
                sw.ttl -= 1;
            }
        }
        VFX_LAST_TICK = world.tick_count;
        VFX_LAST_WEAP = wk_id;
        VFX_LAST_MAG = wslot.mag_ammo;
    }

    let mut tris = 0u32;

    // 1. Draw spinning brass shell casings (1 batched untextured draw, gleaming gold-brass highlights!)
    let mut sh_cnt = 0usize;
    for sc in (&*(&raw const SHELL_CASINGS)).iter() {
        if sc.ttl > 0 { sh_cnt += 1; }
    }
    if sh_cnt > 0 {
        let verts = sys::sceGuGetMemory((sh_cnt * 6 * core::mem::size_of::<SimpleVert>()) as i32) as *mut SimpleVert;
        if !verts.is_null() {
            sys::sceGuDisable(GuState::Texture2D);
            sys::sceGuDisable(GuState::CullFace);
            sys::sceGuDisable(GuState::Blend);
            sys::sceGumMatrixMode(MatrixMode::Model);
            sys::sceGumLoadIdentity();
            let mut wi = 0usize;
            for sc in (&*(&raw const SHELL_CASINGS)).iter() {
                if sc.ttl == 0 { continue; }
                let (sa, ca) = psp_math::sin_cos_approx(sc.spin);
                // Elongated spinning 7.62mm brass casing silhouette (`0.022 x 0.0075 wu`)
                let lx = (cam_right[0] * ca + cam_up[0] * sa) * 0.014;
                let ly = (cam_right[1] * ca + cam_up[1] * sa) * 0.014;
                let lz = (cam_right[2] * ca + cam_up[2] * sa) * 0.014;
                let wx = (-cam_right[0] * sa + cam_up[0] * ca) * 0.0045;
                let wy = (-cam_right[1] * sa + cam_up[1] * ca) * 0.0045;
                let wz = (-cam_right[2] * sa + cam_up[2] * ca) * 0.0045;
                let glint = 0.65 + 0.35 * ca.abs();
                let cr = (248.0 * glint) as u32;
                let cg = (202.0 * glint) as u32;
                let cb = (86.0 * glint) as u32;
                let c_hi = 0xFF00_0000 | (cb << 16) | (cg << 8) | cr;
                let c_lo = 0xFF28_6C94u32;
                let [x, y, z] = sc.pos;
                let v0 = SimpleVert { color: c_hi, x: x - lx - wx, y: y - ly - wy, z: z - lz - wz };
                let v1 = SimpleVert { color: c_hi, x: x + lx - wx, y: y + ly - wy, z: z + lz - wz };
                let v2 = SimpleVert { color: c_lo, x: x + lx + wx, y: y + ly + wy, z: z + lz + wz };
                let v3 = SimpleVert { color: c_lo, x: x - lx + wx, y: y - ly + wy, z: z - lz + wz };
                verts.add(wi).write(v0);
                verts.add(wi + 1).write(v1);
                verts.add(wi + 2).write(v2);
                verts.add(wi + 3).write(v0);
                verts.add(wi + 4).write(v2);
                verts.add(wi + 5).write(v3);
                wi += 6;
            }
            if wi > 0 {
                sys::sceGumDrawArray(
                    GuPrimitive::Triangles,
                    VertexType::COLOR_8888 | VertexType::VERTEX_32BITF | VertexType::TRANSFORM_3D,
                    wi as i32,
                    ptr::null_mut(),
                    verts as *const c_void,
                );
                tris += (wi / 3) as u32;
            }
            sys::sceGuEnable(GuState::CullFace);
        }
    }

    // 2. Draw soft rising gunsmoke wisps (alpha-blended `PARTICLE_GLOW_TEX` in eDRAM!)
    let mut sm_cnt = 0usize;
    for sw in (&*(&raw const MUZZLE_SMOKE)).iter() {
        if sw.ttl > 0 { sm_cnt += 1; }
    }
    if sm_cnt > 0 {
        let verts = sys::sceGuGetMemory((sm_cnt * 6 * core::mem::size_of::<TexShadowVert>()) as i32) as *mut TexShadowVert;
        if !verts.is_null() {
            ensure_shield_plasma_textures();
            sys::sceGuEnable(GuState::Texture2D);
            sys::sceGuDisable(GuState::CullFace);
            sys::sceGuEnable(GuState::Blend);
            sys::sceGuBlendFunc(BlendOp::Add, BlendFactor::SrcAlpha, BlendFactor::OneMinusSrcAlpha, 0, 0);
            sys::sceGuTexMode(TexturePixelFormat::Psm4444, 0, 0, 1);
            sys::sceGuTexImage(MipmapLevel::None, 32, 32, 32, particle_glow_ptr());
            sys::sceGuTexFlush();
            sys::sceGuTexFunc(TextureEffect::Modulate, TextureColorComponent::Rgba);
            sys::sceGuTexFilter(TextureFilter::Linear, TextureFilter::Linear);
            sys::sceGuTexWrap(GuTexWrapMode::Clamp, GuTexWrapMode::Clamp);
            sys::sceGuTexScale(1.0, 1.0);
            sys::sceGuTexOffset(0.0, 0.0);
            sys::sceGuDepthMask(1);
            sys::sceGumMatrixMode(MatrixMode::Model);
            sys::sceGumLoadIdentity();
            let mut wi = 0usize;
            for sw in (&*(&raw const MUZZLE_SMOKE)).iter() {
                if sw.ttl == 0 { continue; }
                let life = (sw.ttl as f32) / (sw.max_ttl.max(1) as f32);
                let a = ((life * (sw.alpha_max as f32)).clamp(0.0, 220.0) as u32) << 24;
                let col = a | sw.rgb;
                let s = sw.size;
                let rx = cam_right[0] * s;
                let ry = cam_right[1] * s;
                let rz = cam_right[2] * s;
                let ux = cam_up[0] * s;
                let uy = cam_up[1] * s;
                let uz = cam_up[2] * s;
                let [x, y, z] = sw.pos;
                let v0 = TexShadowVert { u: 0.0, v: 0.0, color: col, x: x - rx - ux, y: y - ry - uy, z: z - rz - uz };
                let v1 = TexShadowVert { u: 1.0, v: 0.0, color: col, x: x + rx - ux, y: y + ry - uy, z: z + rz - uz };
                let v2 = TexShadowVert { u: 1.0, v: 1.0, color: col, x: x + rx + ux, y: y + ry + uy, z: z + rz + uz };
                let v3 = TexShadowVert { u: 0.0, v: 1.0, color: col, x: x - rx + ux, y: y - ry + uy, z: z - rz + uz };
                verts.add(wi).write(v0);
                verts.add(wi + 1).write(v1);
                verts.add(wi + 2).write(v2);
                verts.add(wi + 3).write(v0);
                verts.add(wi + 4).write(v2);
                verts.add(wi + 5).write(v3);
                wi += 6;
            }
            if wi > 0 {
                sys::sceGumDrawArray(
                    GuPrimitive::Triangles,
                    VertexType::TEXTURE_32BITF | VertexType::COLOR_8888 | VertexType::VERTEX_32BITF | VertexType::TRANSFORM_3D,
                    wi as i32,
                    ptr::null_mut(),
                    verts as *const c_void,
                );
                tris += (wi / 3) as u32;
            }
            sys::sceGuTexWrap(GuTexWrapMode::Repeat, GuTexWrapMode::Repeat);
            sys::sceGuDepthMask(0);
            sys::sceGuDisable(GuState::Blend);
            sys::sceGuEnable(GuState::CullFace);
            sys::sceGuSendCommandi(sys::GeCommand::FogColor, (fog_abgr & 0x00FF_FFFF) as i32);
        }
    }
    tris
}

#[derive(Clone, Copy)]
pub(crate) struct RigidPose {
    rot: [f32; 4],
    pos: [f32; 3],
}

impl RigidPose {
    const IDENTITY: Self = Self {
        rot: [0.0, 0.0, 0.0, 1.0],
        pos: [0.0, 0.0, 0.0],
    };
}

/// World-space 3P weapon attachment emitted for each drawn armed NPC / MP bot during `draw_world_objects`
/// and rendered immediately afterward from `props.hpak` (`pickup_model_idx[0..4]` + Sniper) at zero extra RAM!
#[derive(Clone, Copy)]
pub struct HeldWeaponDraw {
    pub weapon_kind: u8,
    pub fire_anim_ticks: u8,
    pub pos: [f32; 3],
    pub rot: [f32; 4],
    pub aim_dir: [f32; 3],
    pub scale: f32,
}

impl HeldWeaponDraw {
    const EMPTY: Self = Self {
        weapon_kind: 0,
        fire_anim_ticks: 0,
        pos: [0.0; 3],
        rot: [0.0, 0.0, 0.0, 1.0],
        aim_dir: [1.0, 0.0, 0.0],
        scale: 1.0,
    };
}

static mut HELD_WEAPONS: [HeldWeaponDraw; 64] = [HeldWeaponDraw::EMPTY; 64];
static mut HELD_WEAPON_COUNT: usize = 0;

pub unsafe fn held_weapons() -> &'static [HeldWeaponDraw] {
    let n = HELD_WEAPON_COUNT.min(64);
    &(&*(&raw const HELD_WEAPONS))[..n]
}

#[inline]
fn q_from_axis_z(angle: f32) -> [f32; 4] {
    let (s, c) = psp_math::sin_cos_approx(angle * 0.5);
    [0.0, 0.0, s, c]
}

#[inline]
fn q_from_axis_y(angle: f32) -> [f32; 4] {
    let (s, c) = psp_math::sin_cos_approx(angle * 0.5);
    [0.0, s, 0.0, c]
}

#[inline]
fn q_from_axis_x(angle: f32) -> [f32; 4] {
    let (s, c) = psp_math::sin_cos_approx(angle * 0.5);
    [s, 0.0, 0.0, c]
}

/// Rigidly rotate a skeletal subtree around a model-space joint pivot node (preserves exact bone lengths).
#[inline]
fn rotate_nodes_around_pivot(
    anim_g: &mut [RigidPose; MAX_SKEL_NODES],
    indices: &[usize],
    pivot_idx: usize,
    q: [f32; 4],
) {
    let pivot = anim_g[pivot_idx].pos;
    for &un in indices {
        let rel = [
            anim_g[un].pos[0] - pivot[0],
            anim_g[un].pos[1] - pivot[1],
            anim_g[un].pos[2] - pivot[2],
        ];
        let rpos = q_rot(q, rel);
        anim_g[un].pos = [pivot[0] + rpos[0], pivot[1] + rpos[1], pivot[2] + rpos[2]];
        anim_g[un].rot = q_mul(q, anim_g[un].rot);
    }
}

/// Retail Halo CE `mode` weapon hand node index + local marker pose (`pos`, `q_conj(rot)`),
/// extracted directly from retail Xbox `a30.map` & `c10.map` (`marine`, `crewman`, `cyborg`,
/// `grunt`, `elite`, `jackal`, `floodcombat_human`, `floodcombat elite`).
#[inline]
fn biped_hand_marker(model_id: u8, ncnt: usize) -> Option<(usize, RigidPose)> {
    match (model_id, ncnt) {
        // Flood Combat Human (38 nodes, c10.map): node 27 = `bip01 r hand`
        (20, 38) => Some((27, RigidPose { pos: [0.0351, 0.0102, -0.0047], rot: q_conj([-0.016, -0.073, 0.085, 0.994]) })),
        // Flood Combat Elite (40 nodes, c10.map): node 29 = `bip01 r hand`
        (21, 40) => Some((29, RigidPose { pos: [0.0887, 0.0201, -0.0011], rot: q_conj([-0.011, -0.075, 0.020, 0.997]) })),
        // Marine / Marine Armored / Crewman / Captain (20 nodes): node 19 = `bip01 r hand`
        (_, 20) => Some((19, RigidPose { pos: [0.030, 0.006, -0.003], rot: q_conj([-0.02, -0.07, 0.09, 0.99]) })),
        // Cyborg / Master Chief / MP Spartans (19 nodes): node 18 = `bip01 r hand`
        (_, 19) => Some((18, RigidPose { pos: [0.045, 0.009, -0.001], rot: q_conj([-0.02, -0.07, 0.09, 0.99]) })),
        // Grunt (17 nodes): node 16 = `bip01 r forearm`
        (_, 17) => Some((16, RigidPose { pos: [0.177, -0.023, 0.020], rot: q_conj([-0.88, -0.07, -0.07, 0.47]) })),
        // Elite (26 nodes): node 21 = `bip01 r hand`
        (_, 26) => Some((21, RigidPose { pos: [0.054, 0.012, -0.005], rot: [0.0, 0.0, 0.0, 1.0] })),
        // Jackal (27 nodes): shield is on node 26 (`r forearm`), Plasma Pistol in node 24 (`bip01 l hand`)
        (_, 27) => Some((24, RigidPose { pos: [0.045, 0.009, 0.001], rot: q_conj([-0.99, 0.09, -0.07, 0.02]) })),
        _ => None,
    }
}

#[inline]
fn q_mul(a: [f32; 4], b: [f32; 4]) -> [f32; 4] {
    [
        a[3] * b[0] + a[0] * b[3] + a[1] * b[2] - a[2] * b[1],
        a[3] * b[1] - a[0] * b[2] + a[1] * b[3] + a[2] * b[0],
        a[3] * b[2] + a[0] * b[1] - a[1] * b[0] + a[2] * b[3],
        a[3] * b[3] - a[0] * b[0] - a[1] * b[1] - a[2] * b[2],
    ]
}

#[inline]
fn q_conj(q: [f32; 4]) -> [f32; 4] {
    [-q[0], -q[1], -q[2], q[3]]
}

#[inline]
fn q_rot(q: [f32; 4], v: [f32; 3]) -> [f32; 3] {
    let tx = 2.0 * (q[1] * v[2] - q[2] * v[1]);
    let ty = 2.0 * (q[2] * v[0] - q[0] * v[2]);
    let tz = 2.0 * (q[0] * v[1] - q[1] * v[0]);
    [
        v[0] + q[3] * tx + q[1] * tz - q[2] * ty,
        v[1] + q[3] * ty + q[2] * tx - q[0] * tz,
        v[2] + q[3] * tz + q[0] * ty - q[1] * tx,
    ]
}

#[inline]
fn q_nlerp(a: [f32; 4], b: [f32; 4], t: f32) -> [f32; 4] {
    let dot = a[0] * b[0] + a[1] * b[1] + a[2] * b[2] + a[3] * b[3];
    let sb = if dot < 0.0 { -1.0 } else { 1.0 };
    let r = [
        a[0] + (b[0] * sb - a[0]) * t,
        a[1] + (b[1] * sb - a[1]) * t,
        a[2] + (b[2] * sb - a[2]) * t,
        a[3] + (b[3] * sb - a[3]) * t,
    ];
    let len_sq = r[0] * r[0] + r[1] * r[1] + r[2] * r[2] + r[3] * r[3];
    if len_sq > 1e-8 {
        let inv = 1.0 / psp_math::sqrtf_approx(len_sq);
        [r[0] * inv, r[1] * inv, r[2] * inv, r[3] * inv]
    } else {
        [0.0, 0.0, 0.0, 1.0]
    }
}

#[inline]
fn pose_mul(parent: RigidPose, child: RigidPose) -> RigidPose {
    let rp = q_rot(parent.rot, child.pos);
    RigidPose {
        rot: q_mul(parent.rot, child.rot),
        pos: [parent.pos[0] + rp[0], parent.pos[1] + rp[1], parent.pos[2] + rp[2]],
    }
}

#[inline]
fn pose_inv(p: RigidPose) -> RigidPose {
    let ir = q_conj(p.rot);
    let ip = q_rot(ir, [-p.pos[0], -p.pos[1], -p.pos[2]]);
    RigidPose { rot: ir, pos: ip }
}

const CYBORG_HEAD_NODE: usize = 12;

#[inline]
fn pose_to_mat4(p: RigidPose) -> Mat4 {
    let [qx, qy, qz, qw] = p.rot;
    let xx = qx * qx; let yy = qy * qy; let zz = qz * qz;
    let xy = qx * qy; let xz = qx * qz; let yz = qy * qz;
    let wx = qw * qx; let wy = qw * qy; let wz = qw * qz;
    Mat4 {
        cols: [
            [1.0 - 2.0 * (yy + zz), 2.0 * (xy + wz), 2.0 * (xz - wy), 0.0],
            [2.0 * (xy - wz), 1.0 - 2.0 * (xx + zz), 2.0 * (yz + wx), 0.0],
            [2.0 * (xz + wy), 2.0 * (yz - wx), 1.0 - 2.0 * (xx + yy), 0.0],
            [p.pos[0], p.pos[1], p.pos[2], 1.0],
        ],
    }
}

/// Collapse stock Cyborg `node[12]` head vertices to a zero-area point centered at the
/// animated neck base `head_pos`, hiding the stock Mark V dome while tucking blended
/// neck-collar vertices cleanly inside a custom helmet's dark collar.
#[inline]
fn collapsed_head_bone_matrix(head_pos: [f32; 3], center: [f32; 3], inv_s: [f32; 3]) -> ScePspFMatrix4 {
    ScePspFMatrix4 {
        x: ScePspFVector4 { x: 0.0, y: 0.0, z: 0.0, w: 0.0 },
        y: ScePspFVector4 { x: 0.0, y: 0.0, z: 0.0, w: 0.0 },
        z: ScePspFVector4 { x: 0.0, y: 0.0, z: 0.0, w: 0.0 },
        w: ScePspFVector4 {
            x: (head_pos[0] - center[0]) * inv_s[0],
            y: (head_pos[1] - center[1]) * inv_s[1],
            z: (head_pos[2] - center[2]) * inv_s[2],
            w: 1.0,
        },
    }
}

#[inline]
fn delta_to_ge_bone_matrix_inv(delta: RigidPose, center: [f32; 3], scale: [f32; 3], inv_s: [f32; 3]) -> ScePspFMatrix4 {
    let [qx, qy, qz, qw] = delta.rot;
    let xx = qx * qx; let yy = qy * qy; let zz = qz * qz;
    let xy = qx * qy; let xz = qx * qz; let yz = qy * qz;
    let wx = qw * qx; let wy = qw * qy; let wz = qw * qz;

    let r00 = 1.0 - 2.0 * (yy + zz);
    let r01 = 2.0 * (xy - wz);
    let r02 = 2.0 * (xz + wy);
    let r10 = 2.0 * (xy + wz);
    let r11 = 1.0 - 2.0 * (xx + zz);
    let r12 = 2.0 * (yz - wx);
    let r20 = 2.0 * (xz - wy);
    let r21 = 2.0 * (yz + wx);
    let r22 = 1.0 - 2.0 * (xx + yy);

    let [inv_sx, inv_sy, inv_sz] = inv_s;

    let rc0 = r00 * center[0] + r01 * center[1] + r02 * center[2];
    let rc1 = r10 * center[0] + r11 * center[1] + r12 * center[2];
    let rc2 = r20 * center[0] + r21 * center[1] + r22 * center[2];

    ScePspFMatrix4 {
        x: ScePspFVector4 {
            x: r00,
            y: r10 * scale[0] * inv_sy,
            z: r20 * scale[0] * inv_sz,
            w: 0.0,
        },
        y: ScePspFVector4 {
            x: r01 * scale[1] * inv_sx,
            y: r11,
            z: r21 * scale[1] * inv_sz,
            w: 0.0,
        },
        z: ScePspFVector4 {
            x: r02 * scale[2] * inv_sx,
            y: r12 * scale[2] * inv_sy,
            z: r22,
            w: 0.0,
        },
        w: ScePspFVector4 {
            x: (delta.pos[0] + rc0 - center[0]) * inv_sx,
            y: (delta.pos[1] + rc1 - center[1]) * inv_sy,
            z: (delta.pos[2] + rc2 - center[2]) * inv_sz,
            w: 1.0,
        },
    }
}

#[inline]
fn delta_to_ge_bone_matrix(delta: RigidPose, center: [f32; 3], scale: [f32; 3]) -> ScePspFMatrix4 {
    let inv_s = [
        1.0 / scale[0].max(1e-4),
        1.0 / scale[1].max(1e-4),
        1.0 / scale[2].max(1e-4),
    ];
    delta_to_ge_bone_matrix_inv(delta, center, scale, inv_s)
}

const MAX_TEAM_CLUT_SLOTS: usize = 8;

#[repr(C, align(16))]
#[derive(Clone, Copy)]
struct AlignedClut([u32; 256]);

/// 8 hardware-baked Halo CE armor CLUT palettes (`0..8`: Red, Blue, Green, Gold, Purple, Cyan, Orange, White)
/// shared across MP Spartans (olive plates), Covenant Elites (Minor/Major/Stealth/Zealot), and Grunts!
static mut TEAM_COLOR_CLUTS: [[AlignedClut; MAX_TEAM_CLUT_SLOTS]; pack_format::campaign::MP_COLOR_COUNT] =
    [[AlignedClut([0; 256]); MAX_TEAM_CLUT_SLOTS]; pack_format::campaign::MP_COLOR_COUNT];

/// Render-only interpolated pose for one remote Spartan (never written back into `World`).
#[derive(Clone, Copy)]
pub struct RemoteRenderPose {
    pub pos: [f32; 3],
    pub yaw: f32,
    pub pitch: f32,
    pub crouching: bool,
}

/// Render-only interpolated/predicted poses for a live Ad Hoc duel or 2..=8 player dedicated arena replica.
pub struct DuelRenderOverrides {
    pub remotes: [Option<RemoteRenderPose>; halo_net::play::MAX_PLAYERS],
    pub proj_pos: [Option<[f32; 3]>; 28],
    pub vehicles: [Option<halo_sim::vehicle::Vehicle>; halo_net::play::vehicles::ARENA_VEHICLES],
}

impl DuelRenderOverrides {
    #[inline]
    pub fn remote(&self, biped_idx: usize) -> Option<RemoteRenderPose> {
        self.remotes.get(biped_idx).copied().flatten()
    }

    #[inline]
    pub fn vehicle(&self, veh_idx: usize) -> Option<&halo_sim::vehicle::Vehicle> {
        self.vehicles.get(veh_idx).and_then(Option::as_ref)
    }
}

pub struct SharedAssets {
    pub data_ptr: *const u8,
    pub data_len: usize,
    pub tex_ptrs: [*const c_void; MAX_SHARED_TEXTURES],
    pub vram_used_bytes: usize,
    team_clut_slot: [u8; MAX_SHARED_TEXTURES],
    slab_ptr: *mut u8,
    slab_cap: usize,
}

const BANSHEE_TRAIL_LEN: usize = 24;

#[derive(Clone, Copy)]
struct BansheeFxSlot {
    canopy: f32,
    initialized: bool,
    count: u8,
    head: u8,
    last_tick: u32,
    left: [[f32; 3]; BANSHEE_TRAIL_LEN],
    right: [[f32; 3]; BANSHEE_TRAIL_LEN],
    width: [f32; BANSHEE_TRAIL_LEN],
}

impl BansheeFxSlot {
    const ZERO: Self = Self {
        canopy: 0.0,
        initialized: false,
        count: 0,
        head: 0,
        last_tick: 0,
        left: [[0.0; 3]; BANSHEE_TRAIL_LEN],
        right: [[0.0; 3]; BANSHEE_TRAIL_LEN],
        width: [0.0; BANSHEE_TRAIL_LEN],
    };
}

/// Zero-init `.bss` per-slot Banshee canopy animation & twin wingtip contrail ring buffers (zero binary bloat).
static mut BANSHEE_FX: [BansheeFxSlot; halo_sim::vehicle::MAX_VEHICLES] =
    [BansheeFxSlot::ZERO; halo_sim::vehicle::MAX_VEHICLES];

/// Render-only per-slot Warthog articulated wheel roll & LAAG tri-barrel spin state (zero wire/sim bloat).
#[derive(Clone, Copy)]
struct WarthogFxSlot {
    wheel_roll: f32,
    barrel_spin: f32,
    barrel_vel: f32,
    last_tick: u32,
}

impl WarthogFxSlot {
    const ZERO: Self = Self {
        wheel_roll: 0.0,
        barrel_spin: 0.0,
        barrel_vel: 0.0,
        last_tick: 0,
    };
}

static mut WARTHOG_FX: [WarthogFxSlot; halo_sim::vehicle::MAX_VEHICLES] =
    [WarthogFxSlot::ZERO; halo_sim::vehicle::MAX_VEHICLES];

/// Render-only per-slot Spirit Dropship twin bay-door hinge state (`0.0 = closed`, `1.0 = ±67.5° open`, 14f retail).
#[derive(Clone, Copy)]
struct SpiritFxSlot {
    door_open: f32,
    last_tick: u32,
}

impl SpiritFxSlot {
    const ZERO: Self = Self {
        door_open: 0.0,
        last_tick: 0,
    };
}

static mut SPIRIT_FX: [SpiritFxSlot; halo_sim::vehicle::MAX_VEHICLES] =
    [SpiritFxSlot::ZERO; halo_sim::vehicle::MAX_VEHICLES];

unsafe fn update_banshee_fx_state(world: &World, overrides: Option<&DuelRenderOverrides>) {
    let tick = world.tick_count;
    for vi in 0..halo_sim::vehicle::MAX_VEHICLES {
        let v = overrides.and_then(|o| o.vehicle(vi)).unwrap_or(&world.vehicles[vi]);
        let st = &mut BANSHEE_FX[vi];
        if !v.active || v.kind != halo_sim::vehicle::VehicleKind::Banshee {
            st.initialized = false;
            st.count = 0;
            st.canopy = 0.0;
            continue;
        }
        if !st.initialized {
            st.initialized = true;
            st.canopy = if v.seats[0] >= 0 { 1.0 } else { 0.0 };
            st.count = 0;
            st.head = 0;
            st.last_tick = tick;
            // Seed initial wingtip anchor so first flight tick emits a trail immediately
            let lt = v.local_to_world([0.034, 1.120, 0.099]);
            let rt = v.local_to_world([0.034, -1.120, 0.099]);
            st.left[0] = lt;
            st.right[0] = rt;
            st.width[0] = 0.068;
            st.count = 1;
            continue;
        }
        if overrides.is_none() && tick == st.last_tick {
            continue;
        }
        let dt_ticks = if overrides.is_some() { 1.0 } else { tick.wrapping_sub(st.last_tick).min(4) as f32 };
        st.last_tick = tick;
        // Exact retail `banshee.antr` `stand closing` / `stand opening` (22 frames = 0.73s)
        if v.seats[0] >= 0 {
            st.canopy = (st.canopy + 0.0455 * dt_ticks).min(1.0);
        } else {
            st.canopy = (st.canopy - 0.0455 * dt_ticks).max(0.0);
        }
        let lt = v.local_to_world([0.034, 1.120, 0.099]);
        let rt = v.local_to_world([0.034, -1.120, 0.099]);
        if st.count > 0 {
            let prev = st.left[st.head as usize];
            let dx = lt[0] - prev[0];
            let dy = lt[1] - prev[1];
            let dz = lt[2] - prev[2];
            if dx * dx + dy * dy + dz * dz > 25.0 {
                st.count = 0;
            }
        }
        let spd = v.speed_wu();
        if spd > 0.85 || v.seats[0] >= 0 {
            let nh = ((st.head as usize + 1) % BANSHEE_TRAIL_LEN) as u8;
            st.head = nh;
            st.left[nh as usize] = lt;
            st.right[nh as usize] = rt;
            st.width[nh as usize] = 0.040 + (spd / 9.5).clamp(0.0, 1.0) * 0.026;
            if (st.count as usize) < BANSHEE_TRAIL_LEN {
                st.count += 1;
            }
        } else if st.count > 0 {
            st.count -= 1;
        }
    }
}

/// Draw retail Halo CE Banshee additive wingtip glows, under-hull antigravity exhaust bloom,
/// moving canopy cockpit beacon, and continuous twin luminous wingtip contrail ribbons!
unsafe fn draw_banshee_glows_and_trails(
    world: &World,
    overrides: Option<&DuelRenderOverrides>,
    cam_pos: [f32; 3],
    cam_right: [f32; 3],
    cam_up: [f32; 3],
    fog_abgr: u32,
) -> u32 {
    let mut any_banshee = false;
    for vi in 0..halo_sim::vehicle::MAX_VEHICLES {
        let v = overrides.and_then(|o| o.vehicle(vi)).unwrap_or(&world.vehicles[vi]);
        if v.active && v.kind == halo_sim::vehicle::VehicleKind::Banshee {
            any_banshee = true;
            break;
        }
    }
    if !any_banshee {
        return 0;
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct BanFxVert {
        u: f32,
        v: f32,
        color: u32,
        x: f32,
        y: f32,
        z: f32,
    }

    ensure_shield_plasma_textures();
    sys::sceGuDisable(GuState::Lighting);
    sys::sceGuLightMode(LightMode::SingleColor);
    sys::sceGuEnable(GuState::Texture2D);
    sys::sceGuTexMode(TexturePixelFormat::Psm4444, 0, 0, 1);
    sys::sceGuTexFilter(TextureFilter::Linear, TextureFilter::Linear);
    sys::sceGuTexWrap(GuTexWrapMode::Clamp, GuTexWrapMode::Clamp);
    sys::sceGuTexFunc(TextureEffect::Modulate, TextureColorComponent::Rgba);
    sys::sceGuTexScale(1.0, 1.0);
    sys::sceGuTexOffset(0.0, 0.0);
    sys::sceGuTexImage(MipmapLevel::None, 32, 32, 32, particle_glow_ptr());
    sys::sceGuTexFlush();
    sys::sceGuDisable(GuState::CullFace);
    sys::sceGuDisable(GuState::Dither);
    sys::sceGuEnable(GuState::Blend);
    sys::sceGuBlendFunc(BlendOp::Add, BlendFactor::SrcAlpha, BlendFactor::Fix, 0, 0xFFFF_FFFF);
    sys::sceGuSendCommandi(sys::GeCommand::FogColor, 0);
    sys::sceGuDepthMask(1);
    sys::sceGumMatrixMode(MatrixMode::Model);
    sys::sceGumLoadIdentity();

    let mut tris = 0u32;
    let pulse = 0.88 + 0.12 * psp_math::sin_cos_approx(world.tick_count as f32 * 0.42).0;

    for vi in 0..halo_sim::vehicle::MAX_VEHICLES {
        let v = overrides.and_then(|o| o.vehicle(vi)).unwrap_or(&world.vehicles[vi]);
        if !v.active || v.kind != halo_sim::vehicle::VehicleKind::Banshee {
            continue;
        }
        let dx = v.pos[0] - cam_pos[0];
        let dy = v.pos[1] - cam_pos[1];
        let dz = v.pos[2] - cam_pos[2];
        if dx * dx + dy * dy + dz * dz > 120.0 * 120.0 {
            continue;
        }

        let st = &BANSHEE_FX[vi];
        let piloted = v.seats[0] >= 0;
        let rpm = if piloted {
            v.engine_rpm.max(0.38)
        } else {
            v.engine_rpm.clamp(0.0, 0.25)
        };
        let boost_f = ((v.speed_wu() - 5.2) / 4.2).clamp(0.0, 1.0);

        // 1. Authentic Halo CE Banshee wingtip thruster lights (`banshee wing.ligh`: warm golden-white `(1.0, 1.0, 0.52)`
        //    in flight, subtle cyan-blue idle glint when parked) + cockpit interior beacon (zero fake rear fireball!).
        let wing_r_out = if piloted {
            (0.16 + 0.14 * rpm + 0.10 * boost_f) * pulse
        } else {
            0.095 * pulse
        };
        let wing_r_in = if piloted {
            (0.08 + 0.07 * rpm + 0.05 * boost_f) * pulse
        } else {
            0.052 * pulse
        };
        let front_r_out = if piloted {
            (0.14 + 0.10 * rpm + 0.06 * boost_f) * pulse
        } else {
            0.085 * pulse
        };
        let front_r_in = if piloted {
            (0.07 + 0.05 * rpm + 0.03 * boost_f) * pulse
        } else {
            0.045 * pulse
        };
        // Rotate retail `cockpit light` `(0.217, 0, 0.895)` with `frame cab` around `(0.417, 0, 0.641)`
        let (sc, cc) = psp_math::sin_cos_approx(-0.4625 * st.canopy);
        let cl_dx = 0.217 - 0.417;
        let cl_dz = 0.895 - 0.641;
        let cab_local = [0.417 + cl_dx * cc + cl_dz * sc, 0.0, 0.641 - cl_dx * sc + cl_dz * cc];

        // ABGR colors: warm golden-amber halo (`0xB838_B8FF`) + white-gold core (`0xF69C_F6FF`) when piloted;
        // cool pale cyan-blue (`0x74FF_DC70` / `0xA8FF_F2B0`) when parked & idle (exact Halo CE `banshee-gameplay.mp4`!).
        let (w_halo, w_core) = if piloted {
            (0xBA38_B8FFu32, 0xF69C_F6FFu32)
        } else {
            (0x74FF_DC70u32, 0xA8FF_F2B0u32)
        };
        let vent_col = if piloted { 0x52FF_98C8u32 } else { 0x0000_0000u32 };
        let cab_col = if st.canopy < 0.70 { 0xC8FF_EC58u32 } else { 0x48FF_E458u32 };

        let orbs: [([f32; 3], f32, u32); 10] = [
            // Rear left & right wingtip thruster bulbs (warm amber-gold halo + bright white-gold core)
            (v.local_to_world([-0.135, 1.035, 0.099]), wing_r_out, w_halo),
            (v.local_to_world([-0.135, 1.035, 0.099]), wing_r_in, w_core),
            (v.local_to_world([-0.135, -1.035, 0.099]), wing_r_out, w_halo),
            (v.local_to_world([-0.135, -1.035, 0.099]), wing_r_in, w_core),
            // Front left & right wingtip bulbs (matching golden-white glow when flying)
            (v.local_to_world([0.213, 1.041, 0.099]), front_r_out, w_halo),
            (v.local_to_world([0.213, 1.041, 0.099]), front_r_in, w_core),
            (v.local_to_world([0.213, -1.041, 0.099]), front_r_out, w_halo),
            (v.local_to_world([0.213, -1.041, 0.099]), front_r_in, w_core),
            // Subtle recessed rear exhaust vent shimmer (no giant fireball!)
            (v.local_to_world([-0.34, 0.0, 0.42]), 0.11 * pulse, vent_col),
            // Open canopy cyan cockpit interior light
            (v.local_to_world(cab_local), 0.11 * pulse, cab_col),
        ];

        let gv = sys::sceGuGetMemory((orbs.len() * 6 * core::mem::size_of::<BanFxVert>()) as i32)
            as *mut BanFxVert;
        if !gv.is_null() {
            for (oi, &(p, rad, col)) in orbs.iter().enumerate() {
                let rx = cam_right[0] * rad;
                let ry = cam_right[1] * rad;
                let rz = cam_right[2] * rad;
                let ux = cam_up[0] * rad;
                let uy = cam_up[1] * rad;
                let uz = cam_up[2] * rad;
                let v0 = BanFxVert { u: 0.0, v: 0.0, color: col, x: p[0] - rx - ux, y: p[1] - ry - uy, z: p[2] - rz - uz };
                let v1 = BanFxVert { u: 1.0, v: 0.0, color: col, x: p[0] + rx - ux, y: p[1] + ry - uy, z: p[2] + rz - uz };
                let v2 = BanFxVert { u: 1.0, v: 1.0, color: col, x: p[0] + rx + ux, y: p[1] + ry + uy, z: p[2] + rz + uz };
                let v3 = BanFxVert { u: 0.0, v: 1.0, color: col, x: p[0] - rx + ux, y: p[1] - ry + uy, z: p[2] - rz + uz };
                let b = oi * 6;
                *gv.add(b) = v0;
                *gv.add(b + 1) = v1;
                *gv.add(b + 2) = v2;
                *gv.add(b + 3) = v0;
                *gv.add(b + 4) = v2;
                *gv.add(b + 5) = v3;
            }
            sys::sceGumDrawArray(
                GuPrimitive::Triangles,
                VertexType::TEXTURE_32BITF | VertexType::COLOR_8888 | VertexType::VERTEX_32BITF | VertexType::TRANSFORM_3D,
                (orbs.len() * 6) as i32,
                ptr::null_mut(),
                gv as *const c_void,
            );
            tris += (orbs.len() * 2) as u32;
        }

        // 2. Twin continuous camera-aligned wingtip contrail ribbons (retail `banshee wingtip contrail`)!
        let n = st.count as usize;
        if n >= 2 {
            let max_verts = (n - 1) * 12;
            let rv = sys::sceGuGetMemory((max_verts * core::mem::size_of::<BanFxVert>()) as i32)
                as *mut BanFxVert;
            if !rv.is_null() {
                let mut wi = 0usize;
                let head = st.head as usize;
                let trail_alpha = (0.45 + 0.55 * (v.speed_wu() / 4.5).clamp(0.0, 1.0)).clamp(0.45, 1.0);
                for side_arr in [&st.left, &st.right] {
                    let mut prev_top = [0.0f32; 3];
                    let mut prev_bot = [0.0f32; 3];
                    let mut prev_col = 0u32;
                    let mut has_prev = false;
                    for k in 0..n {
                        let idx = (head + BANSHEE_TRAIL_LEN - k) % BANSHEE_TRAIL_LEN;
                        let p = side_arr[idx];
                        let age = (k as f32) / ((n - 1) as f32);
                        let tang = if k == 0 {
                            let idx_n = (head + BANSHEE_TRAIL_LEN - 1) % BANSHEE_TRAIL_LEN;
                            let pn = side_arr[idx_n];
                            [p[0] - pn[0], p[1] - pn[1], p[2] - pn[2]]
                        } else {
                            let idx_p = (head + BANSHEE_TRAIL_LEN - (k - 1)) % BANSHEE_TRAIL_LEN;
                            let pp = side_arr[idx_p];
                            [pp[0] - p[0], pp[1] - p[1], pp[2] - p[2]]
                        };
                        let tlen2 = tang[0] * tang[0] + tang[1] * tang[1] + tang[2] * tang[2];
                        if tlen2 < 1e-6 {
                            continue;
                        }
                        let to_c = [cam_pos[0] - p[0], cam_pos[1] - p[1], cam_pos[2] - p[2]];
                        let sx = tang[1] * to_c[2] - tang[2] * to_c[1];
                        let sy = tang[2] * to_c[0] - tang[0] * to_c[2];
                        let sz = tang[0] * to_c[1] - tang[1] * to_c[0];
                        let sl = psp_math::sqrtf_approx(sx * sx + sy * sy + sz * sz);
                        let (nx, ny, nz) = if sl > 1e-4 {
                            let inv = 1.0 / sl;
                            (sx * inv, sy * inv, sz * inv)
                        } else {
                            (cam_up[0], cam_up[1], cam_up[2])
                        };
                        let hw = st.width[idx] * (1.0 - 0.55 * age);
                        let top = [p[0] + nx * hw, p[1] + ny * hw, p[2] + nz * hw];
                        let bot = [p[0] - nx * hw, p[1] - ny * hw, p[2] - nz * hw];
                        let inv_a = 1.0 - age;
                        // Authentic Halo CE sleek pale golden-white aerodynamic vapor contrails (`banshee-gameplay.mp4`)!
                        let a = (inv_a * (0.40 + 0.60 * inv_a) * 165.0 * trail_alpha).clamp(0.0, 255.0) as u32;
                        let cr = (255.0 - 20.0 * age).clamp(0.0, 255.0) as u32;
                        let cg = (248.0 - 22.0 * age).clamp(0.0, 255.0) as u32;
                        let cb = (195.0 - 15.0 * age).clamp(0.0, 255.0) as u32;
                        let col = (a << 24) | (cb << 16) | (cg << 8) | cr;
                        if has_prev && wi + 6 <= max_verts {
                            let v0 = BanFxVert { u: 0.5, v: 0.0, color: prev_col, x: prev_bot[0], y: prev_bot[1], z: prev_bot[2] };
                            let v1 = BanFxVert { u: 0.5, v: 1.0, color: prev_col, x: prev_top[0], y: prev_top[1], z: prev_top[2] };
                            let v2 = BanFxVert { u: 0.5, v: 1.0, color: col, x: top[0], y: top[1], z: top[2] };
                            let v3 = BanFxVert { u: 0.5, v: 0.0, color: col, x: bot[0], y: bot[1], z: bot[2] };
                            *rv.add(wi) = v0;
                            *rv.add(wi + 1) = v1;
                            *rv.add(wi + 2) = v2;
                            *rv.add(wi + 3) = v0;
                            *rv.add(wi + 4) = v2;
                            *rv.add(wi + 5) = v3;
                            wi += 6;
                        }
                        prev_top = top;
                        prev_bot = bot;
                        prev_col = col;
                        has_prev = true;
                    }
                }
                if wi >= 3 {
                    sys::sceGumDrawArray(
                        GuPrimitive::Triangles,
                        VertexType::TEXTURE_32BITF | VertexType::COLOR_8888 | VertexType::VERTEX_32BITF | VertexType::TRANSFORM_3D,
                        wi as i32,
                        ptr::null_mut(),
                        rv as *const c_void,
                    );
                    tris += (wi / 3) as u32;
                }
            }
        }
    }

    // Strictly restore neutral GE state on exit (Real PSP-3000 Rule §1c!)
    sys::sceGuBlendFunc(BlendOp::Add, BlendFactor::SrcAlpha, BlendFactor::OneMinusSrcAlpha, 0, 0);
    sys::sceGuDepthMask(0);
    sys::sceGuDisable(GuState::Blend);
    sys::sceGuEnable(GuState::Dither);
    sys::sceGuEnable(GuState::CullFace);
    sys::sceGuTexWrap(GuTexWrapMode::Repeat, GuTexWrapMode::Repeat);
    sys::sceGuTexScale(32.0, 32.0);
    sys::sceGuTexOffset(0.0, 0.0);
    sys::sceGuSendCommandi(sys::GeCommand::FogColor, (fog_abgr & 0x00FF_FFFF) as i32);
    tris
}

const GHOST_TRAIL_LEN: usize = 12;

#[derive(Clone, Copy)]
struct GhostFxSlot {
    count: u8,
    head: u8,
    last_tick: u32,
    left: [[f32; 3]; GHOST_TRAIL_LEN],
    right: [[f32; 3]; GHOST_TRAIL_LEN],
    width: [f32; GHOST_TRAIL_LEN],
}

impl GhostFxSlot {
    const ZERO: Self = Self {
        count: 0,
        head: 0,
        last_tick: u32::MAX,
        left: [[0.0; 3]; GHOST_TRAIL_LEN],
        right: [[0.0; 3]; GHOST_TRAIL_LEN],
        width: [0.0; GHOST_TRAIL_LEN],
    };
}

static mut GHOST_FX: [GhostFxSlot; halo_sim::vehicle::MAX_VEHICLES] =
    [GhostFxSlot::ZERO; halo_sim::vehicle::MAX_VEHICLES];

unsafe fn update_ghost_fx_state(world: &World, overrides: Option<&DuelRenderOverrides>) {
    let tick = world.tick_count;
    for vi in 0..halo_sim::vehicle::MAX_VEHICLES {
        let v = overrides.and_then(|o| o.vehicle(vi)).unwrap_or(&world.vehicles[vi]);
        let st = &mut GHOST_FX[vi];
        if !v.active || v.kind != halo_sim::vehicle::VehicleKind::Ghost {
            st.count = 0;
            continue;
        }
        if overrides.is_none() && st.last_tick == tick {
            continue;
        }
        st.last_tick = tick;
        let spd = v.speed_wu();
        let piloted = v.seats[0] >= 0;
        let boosting = v.boost_cooldown > 0;
        if piloted && (spd >= 2.6 || boosting) {
            let lt = v.local_to_world([-0.34, 0.24, 0.04]);
            let rt = v.local_to_world([-0.34, -0.24, 0.04]);
            if st.count > 0 {
                let prev = st.left[st.head as usize];
                let dx = lt[0] - prev[0];
                let dy = lt[1] - prev[1];
                let dz = lt[2] - prev[2];
                if dx * dx + dy * dy + dz * dz > 16.0 {
                    st.count = 0;
                }
            }
            let nh = if st.count == 0 { 0u8 } else { ((st.head as usize + 1) % GHOST_TRAIL_LEN) as u8 };
            st.head = nh;
            st.left[nh as usize] = lt;
            st.right[nh as usize] = rt;
            let boost_w = if boosting { 0.055 } else { 0.0 };
            st.width[nh as usize] = 0.042 + ((spd - 2.6) / 6.5).clamp(0.0, 1.0) * 0.045 + boost_w;
            if (st.count as usize) < GHOST_TRAIL_LEN {
                st.count += 1;
            }
        } else if st.count > 0 {
            st.count -= 1;
        }
    }
}

/// Draw retail Halo CE Ghost antigravity under-hull plasma glow, ground hover light pool,
/// dynamic rear/side acceleration thruster flares, and translucent cyan-blue boost plasma streaks!
unsafe fn draw_ghost_glows_and_trails(
    world: &World,
    overrides: Option<&DuelRenderOverrides>,
    cam_pos: [f32; 3],
    cam_right: [f32; 3],
    cam_up: [f32; 3],
    fog_abgr: u32,
) -> u32 {
    let mut any_ghost = false;
    for vi in 0..halo_sim::vehicle::MAX_VEHICLES {
        let v = overrides.and_then(|o| o.vehicle(vi)).unwrap_or(&world.vehicles[vi]);
        if v.active && v.kind == halo_sim::vehicle::VehicleKind::Ghost {
            any_ghost = true;
            break;
        }
    }
    if !any_ghost {
        return 0;
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct GhostFxVert {
        u: f32,
        v: f32,
        color: u32,
        x: f32,
        y: f32,
        z: f32,
    }

    ensure_shield_plasma_textures();
    sys::sceGuDisable(GuState::Lighting);
    sys::sceGuLightMode(LightMode::SingleColor);
    sys::sceGuEnable(GuState::Texture2D);
    sys::sceGuTexMode(TexturePixelFormat::Psm4444, 0, 0, 1);
    sys::sceGuTexFilter(TextureFilter::Linear, TextureFilter::Linear);
    sys::sceGuTexWrap(GuTexWrapMode::Clamp, GuTexWrapMode::Clamp);
    sys::sceGuTexFunc(TextureEffect::Modulate, TextureColorComponent::Rgba);
    sys::sceGuTexScale(1.0, 1.0);
    sys::sceGuTexOffset(0.0, 0.0);
    sys::sceGuTexImage(MipmapLevel::None, 32, 32, 32, particle_glow_ptr());
    sys::sceGuTexFlush();
    sys::sceGuDisable(GuState::CullFace);
    sys::sceGuDisable(GuState::Dither);
    sys::sceGuEnable(GuState::Blend);
    sys::sceGuBlendFunc(BlendOp::Add, BlendFactor::SrcAlpha, BlendFactor::Fix, 0, 0xFFFF_FFFF);
    sys::sceGuSendCommandi(sys::GeCommand::FogColor, 0);
    sys::sceGuDepthMask(1);
    sys::sceGumMatrixMode(MatrixMode::Model);
    sys::sceGumLoadIdentity();

    let mut tris = 0u32;
    let pulse = 0.88 + 0.12 * psp_math::sin_cos_approx(world.tick_count as f32 * 0.48).0;

    for vi in 0..halo_sim::vehicle::MAX_VEHICLES {
        let v = overrides.and_then(|o| o.vehicle(vi)).unwrap_or(&world.vehicles[vi]);
        if !v.active || v.kind != halo_sim::vehicle::VehicleKind::Ghost {
            continue;
        }
        let dx = v.pos[0] - cam_pos[0];
        let dy = v.pos[1] - cam_pos[1];
        let dz = v.pos[2] - cam_pos[2];
        if dx * dx + dy * dy + dz * dz > 65.0 * 65.0 {
            continue;
        }
        let piloted = v.seats[0] >= 0;
        let boosting = v.boost_cooldown > 0;
        let spd_f = (v.speed_wu() / 7.4).clamp(0.0, 1.35);
        let effort = if piloted {
            v.drive_speed.max(spd_f).max(v.engine_rpm * 0.85).clamp(0.22, 1.35)
        } else {
            0.16
        };

        // 1. Billboards: under-hull antigravity core + twin rear/side wing thrusters + central boost core!
        //    8 billboards (4 outer electric cyan-blue halos + 4 bright cyan-white cores) + 1 ground hover glow quad = 54 verts.
        let gv = sys::sceGuGetMemory((54 * core::mem::size_of::<GhostFxVert>()) as i32) as *mut GhostFxVert;
        if !gv.is_null() {
            let mut gi = 0usize;
            let mut push_bb = |pos: [f32; 3], rad: f32, col: u32| {
                let rx = cam_right[0] * rad;
                let ry = cam_right[1] * rad;
                let rz = cam_right[2] * rad;
                let ux = cam_up[0] * rad;
                let uy = cam_up[1] * rad;
                let uz = cam_up[2] * rad;
                let v0 = GhostFxVert { u: 0.0, v: 0.0, color: col, x: pos[0] - rx - ux, y: pos[1] - ry - uy, z: pos[2] - rz - uz };
                let v1 = GhostFxVert { u: 1.0, v: 0.0, color: col, x: pos[0] + rx - ux, y: pos[1] + ry - uy, z: pos[2] + rz - uz };
                let v2 = GhostFxVert { u: 1.0, v: 1.0, color: col, x: pos[0] + rx + ux, y: pos[1] + ry + uy, z: pos[2] + rz + uz };
                let v3 = GhostFxVert { u: 0.0, v: 1.0, color: col, x: pos[0] - rx + ux, y: pos[1] - ry + uy, z: pos[2] - rz + uz };
                *gv.add(gi) = v0;
                *gv.add(gi + 1) = v1;
                *gv.add(gi + 2) = v2;
                *gv.add(gi + 3) = v0;
                *gv.add(gi + 4) = v2;
                *gv.add(gi + 5) = v3;
                gi += 6;
            };
            let a_col = |rgb: u32, alpha: f32| -> u32 {
                (((alpha.clamp(0.0, 1.0) * 255.0) as u32) << 24) | (rgb & 0x00FF_FFFF)
            };

            // Retail `marker 'engine'` + twin rear wing intake vents + rear thruster core (ABGR: cyan-blue `0x00FF_C838`)
            let under_pos = v.local_to_world([0.16, 0.0, -0.06]);
            let lt_pos = v.local_to_world([-0.30, 0.24, 0.04]);
            let rt_pos = v.local_to_world([-0.30, -0.24, 0.04]);
            let rear_pos = v.local_to_world([-0.43, 0.0, 0.08]);

            let hover_a = if piloted { (0.44 + 0.38 * effort).min(0.92) } else { 0.22 };
            let thrust_a = if boosting {
                0.98
            } else if piloted {
                (0.24 + 0.68 * effort).min(0.95)
            } else {
                0.15
            };
            let under_r = (0.22 + 0.16 * effort) * pulse;
            let side_r = (0.11 + 0.22 * effort + if boosting { 0.14 } else { 0.0 }) * pulse;
            let rear_r = (0.10 + 0.24 * effort + if boosting { 0.18 } else { 0.0 }) * pulse;

            // Under-hull antigravity cushion plasma glow (vivid Covenant electric blue-cyan!)
            push_bb(under_pos, under_r, a_col(0x00FF_9410, hover_a * 0.80));
            push_bb(under_pos, under_r * 0.38, a_col(0x00FF_E880, hover_a * 0.85));
            // Left & right side-wing plasma thruster flares (soft blue idle -> blazing electric cyan-blue on acceleration!)
            push_bb(lt_pos, side_r, a_col(0x00FF_9C14, thrust_a * 0.92));
            push_bb(lt_pos, side_r * 0.38, a_col(0x00FF_EC88, thrust_a * 0.96));
            push_bb(rt_pos, side_r, a_col(0x00FF_9C14, thrust_a * 0.92));
            push_bb(rt_pos, side_r * 0.38, a_col(0x00FF_EC88, thrust_a * 0.96));
            // Central rear thruster nozzle flare (blazes bright electric blue-white on acceleration/boost!)
            push_bb(rear_pos, rear_r, a_col(0x00FF_7808, thrust_a * 0.95));
            push_bb(rear_pos, rear_r * 0.38, a_col(0x00FF_F4B0, thrust_a));

            // Ground-projected subtle cyan-blue antigravity light pool on terrain inside the hover shadow!
            let height_above = (v.pos[2] - v.ground_z).max(0.0);
            if height_above < 1.8 {
                let gz = v.ground_z + 0.048;
                let h_fade = (1.0 - height_above / 1.8).clamp(0.15, 1.0);
                let gr = 0.52 + 0.20 * effort;
                let gcol = a_col(0x00FF_B028, hover_a * 0.42 * h_fade);
                let gcx = v.pos[0] + v.forward[0] * 0.18;
                let gcy = v.pos[1] + v.forward[1] * 0.18;
                let v0 = GhostFxVert { u: 0.0, v: 0.0, color: gcol, x: gcx - gr, y: gcy - gr, z: gz };
                let v1 = GhostFxVert { u: 1.0, v: 0.0, color: gcol, x: gcx + gr, y: gcy - gr, z: gz };
                let v2 = GhostFxVert { u: 1.0, v: 1.0, color: gcol, x: gcx + gr, y: gcy + gr, z: gz };
                let v3 = GhostFxVert { u: 0.0, v: 1.0, color: gcol, x: gcx - gr, y: gcy + gr, z: gz };
                *gv.add(gi) = v0;
                *gv.add(gi + 1) = v1;
                *gv.add(gi + 2) = v2;
                *gv.add(gi + 3) = v0;
                *gv.add(gi + 4) = v2;
                *gv.add(gi + 5) = v3;
                gi += 6;
            }

            if gi >= 3 {
                sys::sceGumDrawArray(
                    GuPrimitive::Triangles,
                    VertexType::TEXTURE_32BITF | VertexType::COLOR_8888 | VertexType::VERTEX_32BITF | VertexType::TRANSFORM_3D,
                    gi as i32,
                    ptr::null_mut(),
                    gv as *const c_void,
                );
                tris += (gi / 3) as u32;
            }
        }

        // 2. Twin translucent cyan-blue thruster plasma streaks streaming behind on acceleration/boost!
        let st = &GHOST_FX[vi];
        let cnt = (st.count as usize).min(GHOST_TRAIL_LEN);
        if cnt >= 2 {
            let segs = cnt - 1;
            let max_verts = segs * 12;
            let rv = sys::sceGuGetMemory((max_verts * core::mem::size_of::<GhostFxVert>()) as i32) as *mut GhostFxVert;
            if !rv.is_null() {
                let mut wi = 0usize;
                let base_a = if boosting { 165.0f32 } else { (65.0 + 75.0 * (effort - 0.3).clamp(0.0, 1.0)).min(145.0) };
                for wing in 0..2usize {
                    for s in 0..segs {
                        let i0 = (st.head as usize + GHOST_TRAIL_LEN - s) % GHOST_TRAIL_LEN;
                        let i1 = (st.head as usize + GHOST_TRAIL_LEN - (s + 1)) % GHOST_TRAIL_LEN;
                        let p0 = if wing == 0 { st.left[i0] } else { st.right[i0] };
                        let p1 = if wing == 0 { st.left[i1] } else { st.right[i1] };
                        let ddx = p0[0] - p1[0];
                        let ddy = p0[1] - p1[1];
                        let ddz = p0[2] - p1[2];
                        let d2 = ddx * ddx + ddy * ddy + ddz * ddz;
                        if d2 < 1e-5 || d2 > 16.0 {
                            continue;
                        }
                        let t0 = 1.0 - (s as f32) / (segs as f32);
                        let t1 = 1.0 - ((s + 1) as f32) / (segs as f32);
                        let w0 = st.width[i0] * (0.28 + 0.72 * t0);
                        let w1 = st.width[i1] * (0.28 + 0.72 * t1);
                        let c0 = (((base_a * t0 * t0) as u32) << 24) | 0x00FF_D450;
                        let c1 = (((base_a * t1 * t1) as u32) << 24) | 0x00FF_9420;
                        let vx = cam_pos[0] - p0[0];
                        let vy = cam_pos[1] - p0[1];
                        let vz = cam_pos[2] - p0[2];
                        let sx = ddy * vz - ddz * vy;
                        let sy = ddz * vx - ddx * vz;
                        let sz = ddx * vy - ddy * vx;
                        let sl = psp_math::sqrtf_approx(sx * sx + sy * sy + sz * sz).max(1e-4);
                        let nx = sx / sl;
                        let ny = sy / sl;
                        let nz = sz / sl;
                        let q0 = GhostFxVert { u: 0.5, v: 0.16, color: c0, x: p0[0] - nx * w0, y: p0[1] - ny * w0, z: p0[2] - nz * w0 };
                        let q1 = GhostFxVert { u: 0.5, v: 0.84, color: c0, x: p0[0] + nx * w0, y: p0[1] + ny * w0, z: p0[2] + nz * w0 };
                        let q2 = GhostFxVert { u: 0.5, v: 0.84, color: c1, x: p1[0] + nx * w1, y: p1[1] + ny * w1, z: p1[2] + nz * w1 };
                        let q3 = GhostFxVert { u: 0.5, v: 0.16, color: c1, x: p1[0] - nx * w1, y: p1[1] - ny * w1, z: p1[2] - nz * w1 };
                        *rv.add(wi) = q0;
                        *rv.add(wi + 1) = q1;
                        *rv.add(wi + 2) = q2;
                        *rv.add(wi + 3) = q0;
                        *rv.add(wi + 4) = q2;
                        *rv.add(wi + 5) = q3;
                        wi += 6;
                    }
                }
                if wi >= 3 {
                    sys::sceGumDrawArray(
                        GuPrimitive::Triangles,
                        VertexType::TEXTURE_32BITF | VertexType::COLOR_8888 | VertexType::VERTEX_32BITF | VertexType::TRANSFORM_3D,
                        wi as i32,
                        ptr::null_mut(),
                        rv as *const c_void,
                    );
                    tris += (wi / 3) as u32;
                }
            }
        }
    }

    // Strictly restore neutral GE state on exit (Real PSP-3000 Rule §1c!)
    sys::sceGuBlendFunc(BlendOp::Add, BlendFactor::SrcAlpha, BlendFactor::OneMinusSrcAlpha, 0, 0);
    sys::sceGuDepthMask(0);
    sys::sceGuDisable(GuState::Blend);
    sys::sceGuEnable(GuState::Dither);
    sys::sceGuEnable(GuState::CullFace);
    sys::sceGuTexWrap(GuTexWrapMode::Repeat, GuTexWrapMode::Repeat);
    sys::sceGuTexScale(32.0, 32.0);
    sys::sceGuTexOffset(0.0, 0.0);
    sys::sceGuSendCommandi(sys::GeCommand::FogColor, (fog_abgr & 0x00FF_FFFF) as i32);
    tris
}

impl SharedAssets {
    /// Initialize `SharedAssets` backed by a caller-owned VRAM slab (`mission_vram` partition)
    /// so `SharedAssets` and BSP textures share the full 1,016 KB eDRAM pool dynamically!
    pub unsafe fn init_with_slab(
        data_ptr: *mut u8,
        data_len: usize,
        slab_ptr: *mut u8,
        slab_cap: usize,
        skip_legacy_fp: bool,
    ) -> Self {
        let mut s = Self {
            data_ptr: data_ptr as *const u8,
            data_len,
            tex_ptrs: [ptr::null(); MAX_SHARED_TEXTURES],
            vram_used_bytes: 0,
            team_clut_slot: [u8::MAX; MAX_SHARED_TEXTURES],
            slab_ptr,
            slab_cap,
        };
        s.reload_into_slab(data_ptr, data_len, slab_ptr, slab_cap, skip_legacy_fp);
        s
    }

    /// Re-upload prioritized live model textures into `slab_ptr[..slab_cap]` (0 VRAM leak on mission switch!),
    /// skipping dead legacy FP weapon models (`AssaultRifleFp`, `PistolFp`) & unreferenced textures from VRAM,
    /// and compacting skinned vertex streams in-place to exact `WEIGHTS1..=WEIGHTS8`!
    pub unsafe fn reload_into_slab(
        &mut self,
        data_ptr: *mut u8,
        data_len: usize,
        slab_ptr: *mut u8,
        slab_cap: usize,
        skip_legacy_fp: bool,
    ) {
        self.slab_ptr = slab_ptr;
        self.slab_cap = slab_cap;
        self.data_ptr = data_ptr as *const u8;
        self.data_len = data_len;
        self.tex_ptrs = [ptr::null(); MAX_SHARED_TEXTURES];
        self.vram_used_bytes = 0;
        self.team_clut_slot = [u8::MAX; MAX_SHARED_TEXTURES];
        let pc = &mut *(&raw mut BIPED_POSE_CACHE);
        for slot in pc.iter_mut() {
            slot.key = 0;
        }
        if data_ptr.is_null() || data_len < 32 {
            return;
        }
        compact_shared_parts_in_place(data_ptr, data_len);
        let bytes = core::slice::from_raw_parts(data_ptr as *const u8, data_len);
        let Some(hdr) = parse_shared_header(bytes) else { return };
        let Some(textures) = shared_textures(bytes, hdr) else { return };

        // Classify each texture by highest-priority live model that references it (lower tier = higher VRAM priority!):
        //   0 = core combat bipeds (Elite, Grunt, Marine, Jackal, Cyborg)
        //   1 = combat vehicles & heavy enemies (Warthog, Ghost, Hunter)
        //   2 = supporting NPCs / aircraft / grenades
        //   3 = legacy FP weapons (only if fp_weapons.hpak is absent)
        //   255 = dead/unreferenced or legacy FP weapon when fp_weapons.hpak is loaded (never waste VRAM!)
        let mut tex_prio = [255u8; MAX_SHARED_TEXTURES];
        if let Some(models) = shared_models(bytes, hdr) {
            for m in models {
                let tier: u8 = match m.model_id {
                    3 | 4 | 5 | 11 | 14 | 20 | 21 | 22 | 23 => 0,
                    6 | 7 | 15 | 16 | 18 => 1,
                    2 | 8 | 9 | 10 | 12 | 13 | 17 => 2,
                    0 | 1 => if skip_legacy_fp { 255 } else { 3 },
                    _ => 2,
                };
                if tier == 255 {
                    continue;
                }
                for parts_opt in [model_parts(bytes, m), model_lod1_parts(bytes, m)] {
                    if let Some(parts) = parts_opt {
                        for p in parts {
                            let ti = p.texture_index as usize;
                            if ti < MAX_SHARED_TEXTURES && tier < tex_prio[ti] {
                                tex_prio[ti] = tier;
                            }
                        }
                    }
                }
            }
        }

        let mut cursor = 0usize;
        let t_cnt = textures.len().min(MAX_SHARED_TEXTURES);
        for pass in 0..4u8 {
            for ti in 0..t_cnt {
                if tex_prio[ti] != pass {
                    continue;
                }
                let tx = &textures[ti];
                let start = tx.pixels_offset as usize;
                let len = tx.pixel_bytes as usize;
                if start + len > bytes.len() {
                    continue;
                }
                let aligned = (cursor + 15) & !15;
                if !self.slab_ptr.is_null() && aligned + len <= self.slab_cap {
                    let dst = self.slab_ptr.add(aligned);
                    ptr::copy_nonoverlapping(bytes.as_ptr().add(start), dst, len);
                    self.tex_ptrs[ti] = dst as *const c_void;
                    cursor = aligned + len;
                    self.vram_used_bytes = cursor;
                } else {
                    self.tex_ptrs[ti] = bytes.as_ptr().add(start) as *const c_void;
                }
            }
        }
        // Any remaining textures (e.g. unreferenced or skipped legacy FP) still get valid RAM pointers as fallback.
        for ti in 0..t_cnt {
            if self.tex_ptrs[ti].is_null() {
                let tx = &textures[ti];
                let start = tx.pixels_offset as usize;
                let len = tx.pixel_bytes as usize;
                if start + len <= bytes.len() {
                    self.tex_ptrs[ti] = bytes.as_ptr().add(start) as *const c_void;
                }
            }
        }
        // Pre-bake hardware color CLUT palettes for:
        //   1. Multiplayer Spartan (Cyborg) olive-green armor plates
        //   2. Covenant Elite rank armor plates (Minor Blue -> Crimson Major / Stealth / SpecOps / Gold Zealot!)
        //   3. Covenant Grunt rank carapace plates (Minor Orange -> Crimson Major / Heavy Green / SpecOps!)
        // Immutable during rendering -> zero GE DMA hazard, 1-pass draw, zero flicker on real PSP-3000.
        if let Some(models) = shared_models(bytes, hdr) {
            let mut next_slot = 0usize;
            for &(mid, mode) in &[
                (ModelId::Cyborg as u32, 0u8),
                (ModelId::Elite as u32, 1u8),
                (ModelId::Grunt as u32, 2u8),
            ] {
                let Some(mdl) = models.iter().find(|m| m.model_id == mid) else { continue };
                for parts_opt in [model_parts(bytes, mdl), model_lod1_parts(bytes, mdl)] {
                    let Some(parts) = parts_opt else { continue };
                    for part in parts {
                        if part.preset >= SurfacePreset::Additive as u8 {
                            continue;
                        }
                        let ti = part.texture_index as usize;
                        if ti >= textures.len()
                            || ti >= MAX_SHARED_TEXTURES
                            || self.team_clut_slot[ti] != u8::MAX
                            || next_slot >= MAX_TEAM_CLUT_SLOTS
                        {
                            continue;
                        }
                        let tx = &textures[ti];
                        let n = if tx.bpp == 4 { 16usize } else { 256usize };
                        let pal_off = tx.palette_offset as usize;
                        if pal_off + n * 4 > bytes.len() {
                            continue;
                        }
                        let mut matching = 0usize;
                        for ci in 0..n {
                            let c = u32::from_le_bytes([
                                bytes[pal_off + ci * 4],
                                bytes[pal_off + ci * 4 + 1],
                                bytes[pal_off + ci * 4 + 2],
                                bytes[pal_off + ci * 4 + 3],
                            ]);
                            let r = c & 0xFF;
                            let g = (c >> 8) & 0xFF;
                            let b = (c >> 16) & 0xFF;
                            let hit = match mode {
                                0 => g > b + 4 && g >= r,               // Cyborg olive-green armor
                                1 => b > r + 5 && b >= g.saturating_sub(6), // Elite cobalt-blue armor
                                _ => r > b + 14 && g > b + 4,           // Grunt orange carapace
                            };
                            if hit {
                                matching += 1;
                            }
                        }
                        let thresh = if mode == 0 { n / 4 } else { n / 8 };
                        if matching < thresh {
                            continue;
                        }
                        let all_cluts = &mut *core::ptr::addr_of_mut!(TEAM_COLOR_CLUTS);
                        for ci in 0..n {
                            let c = u32::from_le_bytes([
                                bytes[pal_off + ci * 4],
                                bytes[pal_off + ci * 4 + 1],
                                bytes[pal_off + ci * 4 + 2],
                                bytes[pal_off + ci * 4 + 3],
                            ]);
                            let r = c & 0xFF;
                            let g = (c >> 8) & 0xFF;
                            let b = (c >> 16) & 0xFF;
                            let a = (c >> 24) & 0xFF;
                            let v = match mode {
                                0 => (r * 64 + g * 168 + b * 24) >> 8,
                                1 => (r * 42 + g * 96 + b * 148) >> 8,
                                _ => (r * 132 + g * 102 + b * 24) >> 8,
                            };
                            let armor_w = match mode {
                                0 => (((g as f32) - (b as f32) - 3.0) / 20.0).clamp(0.0, 1.0),
                                1 => (((b as f32) - (r as f32) - 4.0) / 22.0).clamp(0.0, 1.0),
                                _ => (((r as f32) - (b as f32) - 10.0) / 28.0).clamp(0.0, 1.0),
                            };
                            let inv_w = 1.0 - armor_w;
                            for col_i in 0..pack_format::campaign::MP_COLOR_COUNT {
                                let rgb = pack_format::campaign::MP_COLOR_RGB[col_i];
                                let scale_v = if mode == 0 { 1.38 } else { 1.48 };
                                let tr = ((v as f32) * (rgb[0] * scale_v + 0.08)).min(255.0);
                                let tg = ((v as f32) * (rgb[1] * scale_v + 0.08)).min(255.0);
                                let tb = ((v as f32) * (rgb[2] * scale_v + 0.08)).min(255.0);
                                let cr = ((r as f32) * inv_w + tr * armor_w).clamp(0.0, 255.0) as u32;
                                let cg = ((g as f32) * inv_w + tg * armor_w).clamp(0.0, 255.0) as u32;
                                let cb = ((b as f32) * inv_w + tb * armor_w).clamp(0.0, 255.0) as u32;
                                all_cluts[col_i][next_slot].0[ci] = cr | (cg << 8) | (cb << 16) | (a << 24);
                            }
                        }
                        self.team_clut_slot[ti] = next_slot as u8;
                        next_slot += 1;
                    }
                }
            }
        }
        sys::sceKernelDcacheWritebackAll();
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

    pub fn has_spartan(&self) -> bool {
        let Some(bytes) = self.bytes() else { return false };
        let Some(hdr) = parse_shared_header(bytes) else { return false };
        let Some(models) = shared_models(bytes, hdr) else { return false };
        models.iter().any(|m| m.model_id == 14)
    }

    unsafe fn bind_texture(
        &self,
        bytes: &[u8],
        textures: &[PackModelTexture],
        tex_idx: u16,
        team_clut: u8,
        bound_tex: &mut u16,
        tex_changes: &mut u32,
    ) {
        let cache_key = tex_idx | ((team_clut as u16) << 12);
        if cache_key == *bound_tex {
            return;
        }
        if (tex_idx as usize) < textures.len()
            && (tex_idx as usize) < MAX_SHARED_TEXTURES
            && !self.tex_ptrs[tex_idx as usize].is_null()
        {
            let tx = &textures[tex_idx as usize];
            let slot = self.team_clut_slot[tex_idx as usize] as usize;
            let pal_ptr = if team_clut >= 1
                && (team_clut as usize) <= pack_format::campaign::MP_COLOR_COUNT
                && slot < MAX_TEAM_CLUT_SLOTS
            {
                let ci = (team_clut - 1) as usize;
                core::ptr::addr_of!((*core::ptr::addr_of!(TEAM_COLOR_CLUTS))[ci][slot].0) as *const c_void
            } else {
                bytes.as_ptr().add(tx.palette_offset as usize) as *const c_void
            };
            sys::sceGuEnable(GuState::Texture2D);
            let mips = if tx.bpp == 8 { (tx._pad[0] as usize).clamp(1, 4) } else { 1 };
            let base_ptr = self.tex_ptrs[tex_idx as usize] as *const u8;
            if tx.bpp == 4 {
                sys::sceGuClutMode(ClutPixelFormat::Psm8888, 0, 0x0F, 0);
                sys::sceGuClutLoad(2, pal_ptr);
                sys::sceGuTexMode(TexturePixelFormat::PsmT4, 0, 0, 1);
                sys::sceGuTexImage(
                    MipmapLevel::None,
                    tx.width as i32,
                    tx.height as i32,
                    tx.width as i32,
                    base_ptr as *const c_void,
                );
                sys::sceGuTexFilter(TextureFilter::Linear, TextureFilter::Linear);
            } else if mips > 1 {
                sys::sceGuClutMode(ClutPixelFormat::Psm8888, 0, 0xFF, 0);
                sys::sceGuClutLoad(32, pal_ptr);
                let max_bytes = tx.pixel_bytes as usize;
                let mut valid_levels = 0usize;
                let mut check_w = tx.width as usize;
                let mut check_h = tx.height as usize;
                let mut check_off = 0usize;
                for _ in 0..mips {
                    let sz = check_w * check_h;
                    if check_w < 16 || check_h < 8 || check_off + sz > max_bytes {
                        break;
                    }
                    check_off += sz;
                    check_w >>= 1;
                    check_h >>= 1;
                    valid_levels += 1;
                }
                let max_lv = valid_levels.saturating_sub(1) as i32;
                // Strictly set TexMode/TexLevelMode/TexFilter BEFORE TexImage (matches `bind_bsp_texture`
                // and real PSP-3000 GE hardware rules when transitioning from Psm4444/Psm5650 passes!).
                sys::sceGuTexMode(TexturePixelFormat::PsmT8, max_lv, 0, 1);
                if max_lv > 0 {
                    sys::sceGuTexLevelMode(TextureLevelMode::Auto, -1.6);
                    sys::sceGuTexFilter(TextureFilter::LinearMipmapLinear, TextureFilter::Linear);
                } else {
                    sys::sceGuTexFilter(TextureFilter::Linear, TextureFilter::Linear);
                }
                const LEVELS: [MipmapLevel; 4] = [
                    MipmapLevel::None,
                    MipmapLevel::Level1,
                    MipmapLevel::Level2,
                    MipmapLevel::Level3,
                ];
                let mut mw = tx.width as usize;
                let mut mh = tx.height as usize;
                let mut off = 0usize;
                for lv in 0..valid_levels {
                    sys::sceGuTexImage(
                        LEVELS[lv],
                        mw as i32,
                        mh as i32,
                        mw as i32,
                        base_ptr.add(off) as *const c_void,
                    );
                    off += mw * mh;
                    mw >>= 1;
                    mh >>= 1;
                }
            } else {
                sys::sceGuClutMode(ClutPixelFormat::Psm8888, 0, 0xFF, 0);
                sys::sceGuClutLoad(32, pal_ptr);
                sys::sceGuTexMode(TexturePixelFormat::PsmT8, 0, 0, 1);
                sys::sceGuTexImage(
                    MipmapLevel::None,
                    tx.width as i32,
                    tx.height as i32,
                    tx.width as i32,
                    base_ptr as *const c_void,
                );
                sys::sceGuTexFilter(TextureFilter::Linear, TextureFilter::Linear);
            }
            *tex_changes += 1;
        } else {
            sys::sceGuDisable(GuState::Texture2D);
        }
        *bound_tex = cache_key;
    }

    /// Draw one `PackModel` at the current GUM Model matrix (returns triangles drawn).
    pub unsafe fn draw_model(
        &self,
        model: &PackModel,
        bound_tex: &mut u16,
        tex_changes: &mut u32,
    ) -> u32 {
        self.draw_model_filtered(model, false, None, bound_tex, tex_changes)
    }

    /// Draw a rigid `PackModel` (LOD0 or LOD1), optionally filtering parts by Scorpion
    /// `PART_FLAG_TURRET | PART_FLAG_CANNON` bits so hull, turret, and 90mm cannon articulate independently.
    pub unsafe fn draw_model_filtered(
        &self,
        model: &PackModel,
        use_lod1: bool,
        want_turret_bits: Option<u32>,
        bound_tex: &mut u16,
        tex_changes: &mut u32,
    ) -> u32 {
        let Some(bytes) = self.bytes() else { return 0 };
        let Some(hdr) = parse_shared_header(bytes) else { return 0 };
        let textures = shared_textures(bytes, hdr).unwrap_or(&[]);
        let parts = if use_lod1 {
            model_lod1_parts(bytes, model)
        } else {
            model_parts(bytes, model)
        };
        let Some(parts) = parts else { return 0 };

        let trans = ScePspFVector3 { x: model.center[0], y: model.center[1], z: model.center[2] };
        let scl = ScePspFVector3 { x: model.scale[0], y: model.scale[1], z: model.scale[2] };
        sys::sceGumTranslate(&trans);
        sys::sceGumScale(&scl);
        // Shared models quantize UVs at 1024 units/tile (`TEXTURE_16BIT` -> `32.0` scale); guarantee it
        // is always active even if a preceding contact shadow or glow pass temporarily used `1.0`.
        sys::sceGuTexScale(32.0, 32.0);
        sys::sceGuTexOffset(0.0, 0.0);

        let mut tris = 0u32;
        let mut depth_masked = false;
        let mut cull_disabled = false;
        let mut lit_on = false;
        let tmask = pack_format::PART_GROUP_FLAG_MASK;
        for part in parts {
            if let Some(want) = want_turret_bits {
                if (part.flags & tmask) != want {
                    continue;
                }
            }
            let has_normals = (part.flags & PART_FLAG_NORMALS) != 0;
            let want_lit = has_normals && part.preset < SurfacePreset::Additive as u8;
            if want_lit && !lit_on {
                set_world_model_material(model.model_id);
                lit_on = true;
            } else if !want_lit && lit_on {
                sys::sceGuDisable(GuState::Lighting);
                sys::sceGuLightMode(LightMode::SingleColor);
                lit_on = false;
            }
            if part.preset == SurfacePreset::Additive as u8 {
                sys::sceGuEnable(GuState::Blend);
                sys::sceGuBlendFunc(BlendOp::Add, BlendFactor::SrcAlpha, BlendFactor::Fix, 0, 0xFFFF_FFFF);
                if !depth_masked { sys::sceGuDepthMask(1); depth_masked = true; }
                if !cull_disabled { sys::sceGuDisable(GuState::CullFace); cull_disabled = true; }
            } else if part.preset == SurfacePreset::AlphaBlend as u8 {
                sys::sceGuEnable(GuState::Blend);
                sys::sceGuBlendFunc(BlendOp::Add, BlendFactor::SrcAlpha, BlendFactor::OneMinusSrcAlpha, 0, 0);
                if depth_masked { sys::sceGuDepthMask(0); depth_masked = false; }
                if cull_disabled { sys::sceGuEnable(GuState::CullFace); cull_disabled = false; }
            } else {
                sys::sceGuDisable(GuState::Blend);
                if depth_masked { sys::sceGuDepthMask(0); depth_masked = false; }
                if cull_disabled { sys::sceGuEnable(GuState::CullFace); cull_disabled = false; }
            }
            self.bind_texture(bytes, textures, part.texture_index, 0, bound_tex, tex_changes);
            if let Some(verts) = model_part_lit_vertices(bytes, part) {
                sys::sceGumDrawArray(
                    GuPrimitive::Triangles,
                    VertexType::TEXTURE_16BIT
                        | VertexType::COLOR_5650
                        | VertexType::NORMAL_8BIT
                        | VertexType::VERTEX_16BIT
                        | VertexType::TRANSFORM_3D,
                    verts.len() as i32,
                    ptr::null_mut(),
                    verts.as_ptr() as *const c_void,
                );
                tris += (verts.len() / 3) as u32;
            } else if let Some(verts) = model_part_vertices(bytes, part) {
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
        if lit_on {
            sys::sceGuDisable(GuState::Lighting);
            sys::sceGuLightMode(LightMode::SingleColor);
        }
        if depth_masked { sys::sceGuDepthMask(0); }
        if cull_disabled { sys::sceGuEnable(GuState::CullFace); }
        sys::sceGuBlendFunc(BlendOp::Add, BlendFactor::SrcAlpha, BlendFactor::OneMinusSrcAlpha, 0, 0);
        sys::sceGuDisable(GuState::Blend);
        tris
    }

    /// V8 PSP Hardware Spherical Environment Reflection (`GU_ENVIRONMENT_MAP`) pass over an already-drawn
    /// `PackModel` whose Model matrix (including `center` & `scale`) is active on GUM!
    unsafe fn draw_model_env_map(
        &self,
        model: &PackModel,
        want_turret_bits: Option<u32>,
        cam_right: [f32; 3],
        cam_up: [f32; 3],
        env_tint: u32,
        fog_abgr: u32,
        dyn_lights: &[DynLight],
        bound_tex: &mut u16,
        tex_changes: &mut u32,
    ) -> u32 {
        let Some(bytes) = self.bytes() else { return 0 };
        let Some(parts) = model_parts(bytes, model) else { return 0 };
        ensure_shield_plasma_textures();
        let lu = ScePspFVector3 { x: cam_right[0], y: cam_right[1], z: cam_right[2] };
        let lv = ScePspFVector3 { x: -cam_up[0], y: -cam_up[1], z: -cam_up[2] };
        sys::sceGuDisable(GuState::Lighting);
        sys::sceGuLightMode(LightMode::SingleColor);
        sys::sceGuLight(2, LightType::Directional, LightComponent::DIFFUSE, &lu);
        sys::sceGuLight(3, LightType::Directional, LightComponent::DIFFUSE, &lv);
        sys::sceGuTexMapMode(TextureMapMode::EnvironmentMap, 2, 3);
        sys::sceGuEnable(GuState::Texture2D);
        sys::sceGuTexMode(TexturePixelFormat::Psm5650, 0, 0, 1);
        sys::sceGuTexFilter(TextureFilter::Linear, TextureFilter::Linear);
        sys::sceGuTexWrap(GuTexWrapMode::Clamp, GuTexWrapMode::Clamp);
        sys::sceGuTexScale(1.0, 1.0);
        sys::sceGuTexOffset(0.0, 0.0);
        sys::sceGuTexImage(MipmapLevel::None, 32, 32, 32, env_chrome_ptr());
        sys::sceGuTexFlush();
        sys::sceGuTexFunc(TextureEffect::Replace, TextureColorComponent::Rgb);
        sys::sceGuEnable(GuState::Blend);
        sys::sceGuBlendFunc(BlendOp::Add, BlendFactor::Fix, BlendFactor::Fix, env_tint, 0x00FF_FFFF);
        sys::sceGuDepthFunc(DepthFunc::Equal);
        sys::sceGuDepthMask(1);
        sys::sceGuSendCommandi(sys::GeCommand::FogColor, 0);
        *bound_tex = u16::MAX - 1;
        *tex_changes += 1;

        let mut tris = 0u32;
        let tmask = pack_format::PART_GROUP_FLAG_MASK;
        for part in parts {
            if let Some(want) = want_turret_bits {
                if (part.flags & tmask) != want {
                    continue;
                }
            }
            if part.preset != SurfacePreset::Opaque as u8 || (part.flags & PART_FLAG_NORMALS) == 0 {
                continue;
            }
            if let Some(verts) = model_part_lit_vertices(bytes, part) {
                sys::sceGumDrawArray(
                    GuPrimitive::Triangles,
                    VertexType::TEXTURE_16BIT
                        | VertexType::COLOR_5650
                        | VertexType::NORMAL_8BIT
                        | VertexType::VERTEX_16BIT
                        | VertexType::TRANSFORM_3D,
                    verts.len() as i32,
                    ptr::null_mut(),
                    verts.as_ptr() as *const c_void,
                );
                tris += (verts.len() / 3) as u32;
            }
        }

        sys::sceGuTexMapMode(TextureMapMode::TextureCoords, 0, 0);
        sys::sceGuTexFunc(TextureEffect::Modulate, TextureColorComponent::Rgba);
        sys::sceGuTexWrap(GuTexWrapMode::Repeat, GuTexWrapMode::Repeat);
        sys::sceGuTexScale(32.0, 32.0);
        sys::sceGuTexOffset(0.0, 0.0);
        sys::sceGuDepthFunc(DepthFunc::GreaterOrEqual);
        sys::sceGuDepthMask(0);
        sys::sceGuBlendFunc(BlendOp::Add, BlendFactor::SrcAlpha, BlendFactor::OneMinusSrcAlpha, 0, 0);
        sys::sceGuDisable(GuState::Blend);
        sys::sceGuSendCommandi(sys::GeCommand::FogColor, (fog_abgr & 0x00FF_FFFF) as i32);
        restore_world_dyn_lights(dyn_lights);
        tris
    }

    /// Draw one `PackModel` with CPU near-plane clipping (for close vehicles touching near_plane).
    pub unsafe fn draw_model_clipped(
        &self,
        model: &PackModel,
        world_pos: [f32; 3],
        yaw: f32,
        pitch: f32,
        sun_dir: [f32; 3],
        frustum_planes: &[[f32; 4]; 6],
        bound_tex: &mut u16,
        tex_changes: &mut u32,
    ) -> u32 {
        let Some(bytes) = self.bytes() else { return 0 };
        let Some(hdr) = parse_shared_header(bytes) else { return 0 };
        let textures = shared_textures(bytes, hdr).unwrap_or(&[]);
        let Some(parts) = model_parts(bytes, model) else { return 0 };
        sys::sceGuTexScale(32.0, 32.0);
        sys::sceGuTexOffset(0.0, 0.0);
        sys::sceGuDisable(GuState::Lighting);
        sys::sceGuLightMode(LightMode::SingleColor);
        let mut tris = 0u32;
        for part in parts {
            if part.preset >= SurfacePreset::Additive as u8 {
                sys::sceGuEnable(GuState::Blend);
                sys::sceGuBlendFunc(BlendOp::Add, BlendFactor::SrcAlpha, BlendFactor::OneMinusSrcAlpha, 0, 0);
            } else {
                sys::sceGuDisable(GuState::Blend);
            }
            self.bind_texture(bytes, textures, part.texture_index, 0, bound_tex, tex_changes);
            if let Some(verts) = model_part_lit_vertices(bytes, part) {
                tris += crate::near_clip::draw_clipped_lit_model_tris(
                    verts,
                    world_pos,
                    yaw,
                    pitch,
                    model.center,
                    model.scale,
                    sun_dir,
                    frustum_planes,
                );
            } else if let Some(verts) = model_part_vertices(bytes, part) {
                tris += crate::near_clip::draw_clipped_model_tris(
                    verts,
                    world_pos,
                    yaw,
                    pitch,
                    model.center,
                    model.scale,
                    frustum_planes,
                );
            }
        }
        sys::sceGuDisable(GuState::Blend);
        tris
    }

    /// Draw one `PackModel` with CPU near-plane clipping using full 3D `(fwd, left, up)` basis (Warthog).
    pub unsafe fn draw_model_clipped_basis(
        &self,
        model: &PackModel,
        world_pos: [f32; 3],
        fwd: [f32; 3],
        left: [f32; 3],
        up: [f32; 3],
        sun_dir: [f32; 3],
        frustum_planes: &[[f32; 4]; 6],
        bound_tex: &mut u16,
        tex_changes: &mut u32,
    ) -> u32 {
        let Some(bytes) = self.bytes() else { return 0 };
        let Some(hdr) = parse_shared_header(bytes) else { return 0 };
        let textures = shared_textures(bytes, hdr).unwrap_or(&[]);
        let Some(parts) = model_parts(bytes, model) else { return 0 };
        sys::sceGuTexScale(32.0, 32.0);
        sys::sceGuTexOffset(0.0, 0.0);
        sys::sceGuDisable(GuState::Lighting);
        sys::sceGuLightMode(LightMode::SingleColor);
        let mut tris = 0u32;
        for part in parts {
            if part.preset >= SurfacePreset::Additive as u8 {
                sys::sceGuEnable(GuState::Blend);
                sys::sceGuBlendFunc(BlendOp::Add, BlendFactor::SrcAlpha, BlendFactor::OneMinusSrcAlpha, 0, 0);
            } else {
                sys::sceGuDisable(GuState::Blend);
            }
            self.bind_texture(bytes, textures, part.texture_index, 0, bound_tex, tex_changes);
            if let Some(verts) = model_part_lit_vertices(bytes, part) {
                tris += crate::near_clip::draw_clipped_lit_model_tris_basis(
                    verts,
                    world_pos,
                    fwd,
                    left,
                    up,
                    model.center,
                    model.scale,
                    sun_dir,
                    frustum_planes,
                );
            } else if let Some(verts) = model_part_vertices(bytes, part) {
                tris += crate::near_clip::draw_clipped_model_tris_basis(
                    verts,
                    world_pos,
                    fwd,
                    left,
                    up,
                    model.center,
                    model.scale,
                    frustum_planes,
                );
            }
        }
        sys::sceGuDisable(GuState::Blend);
        tris
    }

    /// Draw simplified distant rigid LOD (`lod1`) with exact Red/Blue MP team CLUT preservation.
    pub unsafe fn draw_model_lod1(
        &self,
        model: &PackModel,
        team_clut: u8,
        bound_tex: &mut u16,
        tex_changes: &mut u32,
    ) -> u32 {
        let Some(bytes) = self.bytes() else { return 0 };
        let Some(hdr) = parse_shared_header(bytes) else { return 0 };
        let textures = shared_textures(bytes, hdr).unwrap_or(&[]);
        let Some(parts) = model_lod1_parts(bytes, model) else { return 0 };

        let trans = ScePspFVector3 { x: model.center[0], y: model.center[1], z: model.center[2] };
        let scl = ScePspFVector3 { x: model.scale[0], y: model.scale[1], z: model.scale[2] };
        sys::sceGumTranslate(&trans);
        sys::sceGumScale(&scl);
        // Shared models quantize UVs at 1024 units/tile (`TEXTURE_16BIT` -> `32.0` scale); guarantee it
        // is always active even if a preceding contact shadow or glow pass temporarily used `1.0`.
        sys::sceGuTexScale(32.0, 32.0);
        sys::sceGuTexOffset(0.0, 0.0);

        let mut tris = 0u32;
        let mut lit_on = false;
        for part in parts {
            let has_normals = (part.flags & PART_FLAG_NORMALS) != 0;
            let want_lit = has_normals && part.preset < SurfacePreset::Additive as u8;
            if want_lit && !lit_on {
                set_world_model_material(model.model_id);
                lit_on = true;
            } else if !want_lit && lit_on {
                sys::sceGuDisable(GuState::Lighting);
                sys::sceGuLightMode(LightMode::SingleColor);
                lit_on = false;
            }
            if part.preset >= SurfacePreset::Additive as u8 {
                sys::sceGuEnable(GuState::Blend);
                sys::sceGuBlendFunc(BlendOp::Add, BlendFactor::SrcAlpha, BlendFactor::OneMinusSrcAlpha, 0, 0);
            } else {
                sys::sceGuDisable(GuState::Blend);
            }
            self.bind_texture(bytes, textures, part.texture_index, team_clut, bound_tex, tex_changes);
            if let Some(verts) = model_part_lit_vertices(bytes, part) {
                sys::sceGumDrawArray(
                    GuPrimitive::Triangles,
                    VertexType::TEXTURE_16BIT
                        | VertexType::COLOR_5650
                        | VertexType::NORMAL_8BIT
                        | VertexType::VERTEX_16BIT
                        | VertexType::TRANSFORM_3D,
                    verts.len() as i32,
                    ptr::null_mut(),
                    verts.as_ptr() as *const c_void,
                );
                tris += (verts.len() / 3) as u32;
            } else if let Some(verts) = model_part_vertices(bytes, part) {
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
        if lit_on {
            sys::sceGuDisable(GuState::Lighting);
            sys::sceGuLightMode(LightMode::SingleColor);
        }
        sys::sceGuDisable(GuState::Blend);
        tris
    }

    /// Draw a hardware 8-bone skinned character model evaluated from its real cooked Halo CE `antr` clip!
    #[allow(dead_code)]
    pub unsafe fn draw_skinned_model(
        &self,
        model: &PackModel,
        use_lod1: bool,
        clip_kind: u8,
        anim_time: f32,
        team_clut: u8,
        dyn_tint: u32,
        allow_extra_pass: bool,
        shield_fx: u8,
        shield_is_gold: bool,
        shield_phase: f32,
        hand_out: Option<&mut RigidPose>,
        bound_tex: &mut u16,
        tex_changes: &mut u32,
    ) -> u32 {
        let Some(bytes) = self.bytes() else { return 0 };
        let Some(hdr) = parse_shared_header(bytes) else { return 0 };
        let textures = shared_textures(bytes, hdr).unwrap_or(&[]);
        let Some(parts) = (if use_lod1 {
            model_lod1_parts(bytes, model).or_else(|| model_parts(bytes, model))
        } else {
            model_parts(bytes, model)
        }) else { return 0 };
        let nodes = model_nodes(bytes, model).unwrap_or(&[]);
        let anims = model_anims(bytes, model).unwrap_or(&[]);
        let ncnt = nodes.len().min(MAX_SKEL_NODES);

        let mut ge_bones = [ScePspFMatrix4 {
            x: ScePspFVector4 { x: 1.0, y: 0.0, z: 0.0, w: 0.0 },
            y: ScePspFVector4 { x: 0.0, y: 1.0, z: 0.0, w: 0.0 },
            z: ScePspFVector4 { x: 0.0, y: 0.0, z: 1.0, w: 0.0 },
            w: ScePspFVector4 { x: 0.0, y: 0.0, z: 0.0, w: 1.0 },
        }; MAX_SKEL_NODES];

        if ncnt > 0 && !anims.is_empty() {
            let clip = anims
                .iter()
                .find(|c| c.clip_kind == clip_kind)
                .unwrap_or(&anims[0]);
            if let Some(poses) = anim_clip_poses(bytes, clip) {
                let fcnt = clip.frame_count as usize;
                let fps = (clip.fps as f32).max(1.0);
                let raw_f = (anim_time * fps).max(0.0);
                let (f0, f1, frac) = if fcnt <= 1 {
                    (0, 0, 0.0)
                } else if clip.looping != 0 {
                    let f_mod = raw_f % (fcnt as f32);
                    let i0 = (f_mod as usize) % fcnt;
                    let i1 = (i0 + 1) % fcnt;
                    (i0, i1, f_mod - (i0 as f32))
                } else {
                    let max_f = (fcnt - 1) as f32;
                    let clamped = raw_f.min(max_f);
                    let i0 = (clamped as usize).min(fcnt - 1);
                    let i1 = (i0 + 1).min(fcnt - 1);
                    (i0, i1, clamped - (i0 as f32))
                };

                let mut bind_g = [RigidPose::IDENTITY; MAX_SKEL_NODES];
                let mut anim_g = [RigidPose::IDENTITY; MAX_SKEL_NODES];
                let c_ncnt = clip.node_count as usize;

                for n in 0..ncnt {
                    let bn = &nodes[n];
                    let bl = RigidPose {
                        rot: q_conj(bn.rot),
                        pos: bn.pos,
                    };
                    bind_g[n] = if bn.parent >= 0 && (bn.parent as usize) < n {
                        pose_mul(bind_g[bn.parent as usize], bl)
                    } else {
                        bl
                    };

                    let al = if n < c_ncnt {
                        let p0 = &poses[f0 * c_ncnt + n];
                        let p1 = &poses[f1 * c_ncnt + n];
                        let q0 = q_conj([
                            p0.rot[0] as f32 / 32767.0,
                            p0.rot[1] as f32 / 32767.0,
                            p0.rot[2] as f32 / 32767.0,
                            p0.rot[3] as f32 / 32767.0,
                        ]);
                        let q1 = q_conj([
                            p1.rot[0] as f32 / 32767.0,
                            p1.rot[1] as f32 / 32767.0,
                            p1.rot[2] as f32 / 32767.0,
                            p1.rot[3] as f32 / 32767.0,
                        ]);
                        RigidPose {
                            rot: q_nlerp(q0, q1, frac),
                            pos: [
                                p0.pos[0] + (p1.pos[0] - p0.pos[0]) * frac,
                                p0.pos[1] + (p1.pos[1] - p0.pos[1]) * frac,
                                p0.pos[2] + (p1.pos[2] - p0.pos[2]) * frac,
                            ],
                        }
                    } else {
                        bl
                    };
                    anim_g[n] = if bn.parent >= 0 && (bn.parent as usize) < n {
                        pose_mul(anim_g[bn.parent as usize], al)
                    } else {
                        al
                    };

                    let delta = pose_mul(anim_g[n], pose_inv(bind_g[n]));
                    ge_bones[n] = delta_to_ge_bone_matrix(delta, model.center, model.scale);
                }
                if let Some(hout) = hand_out {
                    if let Some((hn, m_pose)) = biped_hand_marker(model.model_id as u8, ncnt) {
                        if hn < ncnt {
                            *hout = pose_mul(anim_g[hn], m_pose);
                        }
                    }
                }
            }
        }

        let trans = ScePspFVector3 { x: model.center[0], y: model.center[1], z: model.center[2] };
        let scl = ScePspFVector3 { x: model.scale[0], y: model.scale[1], z: model.scale[2] };
        sys::sceGumTranslate(&trans);
        sys::sceGumScale(&scl);
        // Shared models quantize UVs at 1024 units/tile (`TEXTURE_16BIT` -> `32.0` scale); guarantee it
        // is always active even if a preceding contact shadow or glow pass temporarily used `1.0`.
        sys::sceGuTexScale(32.0, 32.0);
        sys::sceGuTexOffset(0.0, 0.0);

        let mut tris = 0u32;
        for part in parts {
            if part.preset >= SurfacePreset::Additive as u8 {
                sys::sceGuEnable(GuState::Blend);
                sys::sceGuBlendFunc(BlendOp::Add, BlendFactor::SrcAlpha, BlendFactor::OneMinusSrcAlpha, 0, 0);
            } else {
                sys::sceGuDisable(GuState::Blend);
            }
            self.bind_texture(bytes, textures, part.texture_index, team_clut, bound_tex, tex_changes);

            if (part.flags & PART_FLAG_SKINNED) != 0 {
                if let Some((vptr, vcnt)) = shared_skinned_part_ptr(bytes, part) {
                    let bc = (part.bone_count as usize).min(8);
                    for k in 0..bc {
                        let global_b = (part.bones[k] as usize).min(MAX_SKEL_NODES - 1);
                        sys::sceGuBoneMatrix(k as u32, &ge_bones[global_b]);
                    }
                    let vtype_bits = (shared_weights_vtype(part)
                        | VertexType::TEXTURE_16BIT
                        | VertexType::COLOR_5650
                        | VertexType::VERTEX_16BIT
                        | VertexType::TRANSFORM_3D)
                        .bits();
                    sys::sceGumDrawArray(
                        GuPrimitive::Triangles,
                        VertexType::from_bits_truncate(vtype_bits),
                        vcnt as i32,
                        ptr::null_mut(),
                        vptr,
                    );
                    tris += (vcnt / 3) as u32;
                    if allow_extra_pass && dyn_tint != 0 && shield_fx == 0 && part.preset < SurfacePreset::Additive as u8 {
                        sys::sceGuEnable(GuState::Blend);
                        sys::sceGuBlendFunc(BlendOp::Add, BlendFactor::Fix, BlendFactor::Fix, dyn_tint, 0x00FF_FFFF);
                        sys::sceGuDepthFunc(DepthFunc::Equal);
                        sys::sceGuDepthMask(1);
                        sys::sceGumDrawArray(
                            GuPrimitive::Triangles,
                            VertexType::from_bits_truncate(vtype_bits),
                            vcnt as i32,
                            ptr::null_mut(),
                            vptr,
                        );
                        sys::sceGuDepthFunc(DepthFunc::GreaterOrEqual);
                        sys::sceGuDepthMask(0);
                        sys::sceGuBlendFunc(BlendOp::Add, BlendFactor::SrcAlpha, BlendFactor::OneMinusSrcAlpha, 0, 0);
                        sys::sceGuDisable(GuState::Blend);
                        tris += (vcnt / 3) as u32;
                    }
                }
            } else if let Some(verts) = model_part_vertices(bytes, part) {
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
        // Iconic Halo CE crackling Personal Energy Shield Plasma Shell (Elites: white-cyan, Spartans: golden-amber!)
        if shield_fx > 0 {
            ensure_shield_plasma_textures();
            let ptex = if shield_is_gold {
                shield_plasma_gold_ptr()
            } else {
                shield_plasma_cyan_ptr()
            };
            sys::sceGuEnable(GuState::Texture2D);
            sys::sceGuDisable(GuState::Dither);
            sys::sceGuEnable(GuState::Blend);
            sys::sceGuBlendFunc(BlendOp::Add, BlendFactor::SrcAlpha, BlendFactor::Fix, 0, 0x00FF_FFFF);
            sys::sceGuTexFunc(TextureEffect::Replace, TextureColorComponent::Rgba);
            sys::sceGuTexMode(TexturePixelFormat::Psm4444, 0, 0, 1);
            sys::sceGuTexFilter(TextureFilter::Linear, TextureFilter::Linear);
            sys::sceGuTexWrap(GuTexWrapMode::Repeat, GuTexWrapMode::Repeat);
            sys::sceGuTexImage(MipmapLevel::None, 64, 64, 64, ptex);
            sys::sceGuDepthFunc(DepthFunc::GreaterOrEqual);
            sys::sceGuDepthMask(1);
            sys::sceGuDisable(GuState::CullFace);
            *bound_tex = u16::MAX - 1;
            *tex_changes += 1;

            sys::sceGumPushMatrix();
            let sh_scl = ScePspFVector3 { x: 1.048, y: 1.048, z: 1.032 };
            sys::sceGumScale(&sh_scl);
            let sh_parts = model_lod1_parts(bytes, model).unwrap_or(parts);
            let passes: usize = if shield_fx >= 2 { 2 } else { 1 };
            for pass in 0..passes {
                let u_off = if pass == 0 { (shield_phase * 1.45) % 1.0 } else { 1.0 - (shield_phase * 2.15) % 1.0 };
                let v_off = if pass == 0 { (shield_phase * 2.35) % 1.0 } else { (shield_phase * 1.80 + 0.37) % 1.0 };
                let t_sc = if pass == 0 { 88.0 } else { 128.0 };
                sys::sceGuTexScale(t_sc, t_sc);
                sys::sceGuTexOffset(u_off, v_off);
                for part in sh_parts {
                    if part.preset >= SurfacePreset::Additive as u8 || (part.flags & PART_FLAG_SKINNED) == 0 {
                        continue;
                    }
                    if let Some((vptr, vcnt)) = shared_skinned_part_ptr(bytes, part) {
                        let bc = (part.bone_count as usize).min(8);
                        for k in 0..bc {
                            let global_b = (part.bones[k] as usize).min(MAX_SKEL_NODES - 1);
                            sys::sceGuBoneMatrix(k as u32, &ge_bones[global_b]);
                        }
                        sys::sceGumDrawArray(
                            GuPrimitive::Triangles,
                            shared_weights_vtype(part)
                                | VertexType::TEXTURE_16BIT
                                | VertexType::COLOR_5650
                                | VertexType::VERTEX_16BIT
                                | VertexType::TRANSFORM_3D,
                            vcnt as i32,
                            ptr::null_mut(),
                            vptr,
                        );
                        tris += (vcnt / 3) as u32;
                    }
                }
            }
            sys::sceGumPopMatrix();
            sys::sceGuEnable(GuState::Dither);
            sys::sceGuEnable(GuState::CullFace);
            sys::sceGuDepthMask(0);
            sys::sceGuTexFunc(TextureEffect::Modulate, TextureColorComponent::Rgba);
            sys::sceGuTexScale(32.0, 32.0);
            sys::sceGuTexOffset(0.0, 0.0);
            sys::sceGuBlendFunc(BlendOp::Add, BlendFactor::SrcAlpha, BlendFactor::OneMinusSrcAlpha, 0, 0);
        }
        sys::sceGuDisable(GuState::Blend);
        tris
    }

    /// Draw all visible enemies (Steps 3.4, 3.8, 3.9) and active projectiles (Step 3.2) and particles (Step 3.10).
    pub unsafe fn draw_world_objects(
        &self,
        world: &World,
        frustum_planes: &[[f32; 4]; 6],
        cam_pos: [f32; 3],
        cam_fwd: [f32; 3],
        near_plane: f32,
        fog_end: f32,
        focal_px: f32,
        cam_right: [f32; 3],
        cam_up: [f32; 3],
        fog_abgr: u32,
        light_env: &WorldLightEnv,
        dyn_lights: &[DynLight],
        overrides: Option<&DuelRenderOverrides>,
        tex_changes: &mut u32,
    ) -> (u32, u32, u32) {
        HELD_WEAPON_COUNT = 0;
        let mut tris = 0u32;
        let mut drawn_enemies = 0u32;
        let mut unmodeled_projectiles = 0u32;
        let mut bound_tex: u16 = u16::MAX - 1;

        sys::sceGuTexFunc(TextureEffect::Modulate, TextureColorComponent::Rgba);
        sys::sceGuTexScale(32.0, 32.0);
        sys::sceGuTexOffset(0.0, 0.0);
        setup_world_ge_lights(light_env, dyn_lights);

        let elite_m = self.find_model(ModelId::Elite);
        let grunt_m = self.find_model(ModelId::Grunt);
        let marine_m = self.find_model(ModelId::Marine);
        let crewman_m = self.find_model(ModelId::Crewman);
        let jackal_m = self.find_model(ModelId::Jackal);
        let captain_m = self.find_model(ModelId::Captain);
        let marine_unarm_m = self.find_model(ModelId::MarineUnarmored);
        let cyborg_m = self.find_model(ModelId::Cyborg);
        let hunter_m = self.find_model(ModelId::Hunter);
        let ghost_m = self.find_model(ModelId::Ghost);
        let johnson_m = self.find_model(ModelId::SergeantJohnson);
        let gren_m = self.find_model(ModelId::FragGrenade);
        let hog_m = self.find_model(ModelId::Warthog);
        let banshee_m = self.find_model(ModelId::Banshee);
        let pelican_m = self.find_model(ModelId::Pelican);
        let spirit_m = self.find_model(ModelId::CovenantDropship);
        let scorpion_m = self.find_model(ModelId::Scorpion);
        let ball_m = self.find_model(ModelId::Oddball);
        let flood_human_m = self.find_model(ModelId::FloodCombatHuman);
        let flood_elite_m = self.find_model(ModelId::FloodCombatElite);
        let flood_carrier_m = self.find_model(ModelId::FloodCarrier);
        let flood_inf_m = self.find_model(ModelId::FloodInfection);

        // 0. Phase 6 + Wave 4: Draw active vehicles (Warthog, Ghost, Banshee, Scorpion, Dropships) + blob shadows!
        update_banshee_fx_state(world, overrides);
        update_ghost_fx_state(world, overrides);
        let mut veh_env_used = false;
        for vi in 0..world.vehicles.len() {
            let v = overrides.and_then(|o| o.vehicle(vi)).unwrap_or(&world.vehicles[vi]);
            if !v.active {
                continue;
            }
            let r_cull = if v.model_id() == 8 || v.model_id() == 9 {
                5.5
            } else if v.model_id() == 18 {
                2.8
            } else {
                2.0
            };
            let vc = v.com_world();
            let vmin = [vc[0] - r_cull, vc[1] - r_cull, vc[2] - 1.35];
            let vmax = [vc[0] + r_cull, vc[1] + r_cull, vc[2] + r_cull];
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
            let vdx = vc[0] - cam_pos[0];
            let vdy = vc[1] - cam_pos[1];
            let vdz = vc[2] - cam_pos[2];
            let vd2 = vdx * vdx + vdy * vdy + vdz * vdz;
            let vfog = fog_end + r_cull;
            if vd2 > vfog * vfog {
                continue;
            }
            if vi < 32 {
                crate::persist::mark_visible(crate::persist::OBJ_BASE_VEHICLE + vi);
            }
            let vmodel = match v.model_id() {
                6 => hog_m,
                7 => banshee_m,
                8 => pelican_m,
                16 => ghost_m,
                18 => scorpion_m,
                _ => spirit_m,
            };
            if let Some(m) = vmodel {
                let vdist = psp_math::sqrtf_approx(vd2).max(0.25);
                let v_px = if vd2 <= 26.0 * 26.0 {
                    1.0e6f32
                } else {
                    (2.0 * r_cull * focal_px) / vdist
                };
                let vlod = if vi < 32 {
                    crate::persist::select_shared_lod(
                        crate::persist::OBJ_BASE_VEHICLE + vi,
                        v_px,
                        m.lod1_min_px,
                        m.lod1_part_count > 0,
                    )
                } else {
                    0
                };
                if vi < 32 {
                    crate::persist::mark_drawn(crate::persist::OBJ_BASE_VEHICLE + vi, vlod);
                }
                if v.kind == halo_sim::vehicle::VehicleKind::Scorpion {
                    // Wave 4 M808B Scorpion Tank: 3-pass articulated rigid draw (hull + 360° turret + elevating 90mm cannon)!
                    let vl = v.left();
                    let m_tank = Mat4 {
                        cols: [
                            [v.forward[0], v.forward[1], v.forward[2], 0.0],
                            [vl[0], vl[1], vl[2], 0.0],
                            [v.up[0], v.up[1], v.up[2], 0.0],
                            [v.pos[0], v.pos[1], v.pos[2], 1.0],
                        ],
                    };
                    let psp_m = mat4_to_psp_m(m_tank);
                    let use_l1 = vlod > 0 && m.lod1_part_count > 0;
                    // Pass 1: Heavy armored hull, hatches, and 4 treads
                    sys::sceGumMatrixMode(MatrixMode::Model);
                    sys::sceGumLoadMatrix(&psp_m);
                    tris += self.draw_model_filtered(m, use_l1, Some(0), &mut bound_tex, tex_changes);
                    // Pass 2: Independent 360-deg turret rotating around exact retail `frame turret rotator` pivot
                    let mut rel_ty = v.turret_yaw - v.yaw;
                    while rel_ty > core::f32::consts::PI { rel_ty -= core::f32::consts::TAU; }
                    while rel_ty < -core::f32::consts::PI { rel_ty += core::f32::consts::TAU; }
                    let piv_t = ScePspFVector3 { x: -0.721, y: 0.0, z: 0.752 };
                    let piv_t_inv = ScePspFVector3 { x: 0.721, y: 0.0, z: -0.752 };
                    sys::sceGumMatrixMode(MatrixMode::Model);
                    sys::sceGumLoadMatrix(&psp_m);
                    sys::sceGumTranslate(&piv_t);
                    sys::sceGumRotateZ(rel_ty);
                    sys::sceGumTranslate(&piv_t_inv);
                    tris += self.draw_model_filtered(
                        m,
                        use_l1,
                        Some(pack_format::PART_FLAG_TURRET),
                        &mut bound_tex,
                        tex_changes,
                    );
                    // Pass 3: Independent 90mm cannon + coaxial MG pitching around retail `frame turret` pivot
                    let piv_g = ScePspFVector3 { x: -0.701, y: 0.0, z: 1.251 };
                    let piv_g_inv = ScePspFVector3 { x: 0.701, y: 0.0, z: -1.251 };
                    sys::sceGumMatrixMode(MatrixMode::Model);
                    sys::sceGumLoadMatrix(&psp_m);
                    sys::sceGumTranslate(&piv_t);
                    sys::sceGumRotateZ(rel_ty);
                    sys::sceGumTranslate(&piv_t_inv);
                    sys::sceGumTranslate(&piv_g);
                    sys::sceGumRotateY(-v.turret_pitch);
                    sys::sceGumTranslate(&piv_g_inv);
                    tris += self.draw_model_filtered(
                        m,
                        use_l1,
                        Some(pack_format::PART_FLAG_CANNON),
                        &mut bound_tex,
                        tex_changes,
                    );
                } else if v.kind == halo_sim::vehicle::VehicleKind::Banshee {
                    // Authentic 4-pass articulated Covenant Banshee (hull + hinged canopy `frame cab` + ±30° dual tail rudders!)
                    let vl = v.left();
                    let m_ban = Mat4 {
                        cols: [
                            [v.forward[0], v.forward[1], v.forward[2], 0.0],
                            [vl[0], vl[1], vl[2], 0.0],
                            [v.up[0], v.up[1], v.up[2], 0.0],
                            [v.pos[0], v.pos[1], v.pos[2], 1.0],
                        ],
                    };
                    let psp_m = mat4_to_psp_m(m_ban);
                    let use_l1 = vlod > 0 && m.lod1_part_count > 0;
                    let do_env = !use_l1 && vd2 <= 28.0 * 28.0;
                    let ban_env_tint = 0x0062_365C; // Iridescent Covenant royal-violet metallic sheen!

                    // Pass 1: Main hull + sweeping gull wings (`frame hull`)
                    sys::sceGumMatrixMode(MatrixMode::Model);
                    sys::sceGumLoadMatrix(&psp_m);
                    tris += self.draw_model_filtered(m, use_l1, Some(0), &mut bound_tex, tex_changes);
                    if do_env {
                        tris += self.draw_model_env_map(
                            m, Some(0), cam_right, cam_up, ban_env_tint, fog_abgr, dyn_lights, &mut bound_tex, tex_changes,
                        );
                    }

                    // Pass 2: Hinged canopy hatch (`frame cab`) smoothly closing `-26.5°` over pilot (`banshee.antr`)
                    let canopy_ang = -0.4625 * BANSHEE_FX[vi].canopy;
                    let piv_cab = ScePspFVector3 { x: 0.417, y: 0.0, z: 0.641 };
                    let piv_cab_inv = ScePspFVector3 { x: -0.417, y: 0.0, z: -0.641 };
                    sys::sceGumMatrixMode(MatrixMode::Model);
                    sys::sceGumLoadMatrix(&psp_m);
                    sys::sceGumTranslate(&piv_cab);
                    sys::sceGumRotateY(canopy_ang);
                    sys::sceGumTranslate(&piv_cab_inv);
                    let cab_tris = self.draw_model_filtered(
                        m,
                        use_l1,
                        Some(pack_format::PART_FLAG_TURRET),
                        &mut bound_tex,
                        tex_changes,
                    );
                    tris += cab_tris;
                    if do_env && cab_tris > 0 {
                        tris += self.draw_model_env_map(
                            m,
                            Some(pack_format::PART_FLAG_TURRET),
                            cam_right,
                            cam_up,
                            ban_env_tint,
                            fog_abgr,
                            dyn_lights,
                            &mut bound_tex,
                            tex_changes,
                        );
                    }

                    // Pass 3 & 4: Dynamic ±30° vertical steering tail rudders (`frame left/right rudder`)
                    let rudder_ang = v.steer_angle.clamp(-0.5236, 0.5236);
                    let piv_lr = ScePspFVector3 { x: -0.621, y: 0.239, z: 0.682 };
                    let piv_lr_inv = ScePspFVector3 { x: 0.621, y: -0.239, z: -0.682 };
                    sys::sceGumMatrixMode(MatrixMode::Model);
                    sys::sceGumLoadMatrix(&psp_m);
                    sys::sceGumTranslate(&piv_lr);
                    sys::sceGumRotateZ(rudder_ang);
                    sys::sceGumTranslate(&piv_lr_inv);
                    tris += self.draw_model_filtered(
                        m,
                        use_l1,
                        Some(pack_format::PART_FLAG_CANNON),
                        &mut bound_tex,
                        tex_changes,
                    );
                    let piv_rr = ScePspFVector3 { x: -0.621, y: -0.241, z: 0.682 };
                    let piv_rr_inv = ScePspFVector3 { x: 0.621, y: 0.241, z: -0.682 };
                    sys::sceGumMatrixMode(MatrixMode::Model);
                    sys::sceGumLoadMatrix(&psp_m);
                    sys::sceGumTranslate(&piv_rr);
                    sys::sceGumRotateZ(rudder_ang);
                    sys::sceGumTranslate(&piv_rr_inv);
                    tris += self.draw_model_filtered(
                        m,
                        use_l1,
                        Some(pack_format::PART_FLAG_TURRET | pack_format::PART_FLAG_CANNON),
                        &mut bound_tex,
                        tex_changes,
                    );
                } else if v.kind == halo_sim::vehicle::VehicleKind::Ghost {
                    // Authentic Halo CE Covenant Ghost: full 3D `(forward, left, up)` banking/pitch + glossy purple-chrome sheen!
                    let vl = v.left();
                    let m_ghost = Mat4 {
                        cols: [
                            [v.forward[0], v.forward[1], v.forward[2], 0.0],
                            [vl[0], vl[1], vl[2], 0.0],
                            [v.up[0], v.up[1], v.up[2], 0.0],
                            [v.pos[0], v.pos[1], v.pos[2], 1.0],
                        ],
                    };
                    let psp_m = mat4_to_psp_m(m_ghost);
                    sys::sceGumMatrixMode(MatrixMode::Model);
                    sys::sceGumLoadMatrix(&psp_m);
                    if vlod > 0 && m.lod1_part_count > 0 {
                        tris += self.draw_model_lod1(m, 0, &mut bound_tex, tex_changes);
                    } else {
                        tris += self.draw_model(m, &mut bound_tex, tex_changes);
                        if vd2 <= 26.0 * 26.0 {
                            tris += self.draw_model_env_map(
                                m, None, cam_right, cam_up, 0x0060_2C52, fog_abgr, dyn_lights, &mut bound_tex, tex_changes,
                            );
                        }
                    }
                } else if v.kind == halo_sim::vehicle::VehicleKind::Warthog {
                    let vl = v.left();
                    // Update render-only Warthog wheel roll & LAAG tri-barrel spin (`WARTHOG_FX`, zero sim mutation)
                    let wfx = &mut (&mut *(&raw mut WARTHOG_FX))[vi];
                    let dt_t = world.tick_count.wrapping_sub(wfx.last_tick);
                    if wfx.last_tick == 0 || dt_t > 12 {
                        wfx.last_tick = world.tick_count;
                    } else if dt_t > 0 {
                        let dt_s = (dt_t.min(4) as f32) * (1.0 / 30.0);
                        let v_fwd = v.vel[0] * v.forward[0] + v.vel[1] * v.forward[1] + v.vel[2] * v.forward[2];
                        wfx.wheel_roll += (v_fwd * dt_s) / 0.19;
                        if wfx.wheel_roll > core::f32::consts::TAU * 64.0
                            || wfx.wheel_roll < -core::f32::consts::TAU * 64.0
                        {
                            wfx.wheel_roll %= core::f32::consts::TAU;
                        }
                        if v.fire_cooldown > 0 {
                            wfx.barrel_vel = (wfx.barrel_vel + 28.0 * dt_s).min(24.0);
                        } else {
                            wfx.barrel_vel = (wfx.barrel_vel - 18.0 * dt_s).max(0.0);
                        }
                        wfx.barrel_spin += wfx.barrel_vel * dt_s;
                        if wfx.barrel_spin > core::f32::consts::TAU * 64.0 {
                            wfx.barrel_spin %= core::f32::consts::TAU;
                        }
                        wfx.last_tick = world.tick_count;
                    }
                    // Tight near-plane margin (`+0.12`, not `+1.2`) so the 3P Warthog chase camera never
                    // flips frame-to-frame between software-clipped and hardware-lit rendering!
                    if crate::near_clip::aabb_crosses_near(vmin, vmax, cam_pos, cam_fwd, near_plane + 0.12) {
                        tris += self.draw_model_clipped_basis(
                            m, v.pos, v.forward, vl, v.up, light_env.sun_dir_world, frustum_planes, &mut bound_tex, tex_changes,
                        );
                    } else {
                        let m_hog = Mat4 {
                            cols: [
                                [v.forward[0], v.forward[1], v.forward[2], 0.0],
                                [vl[0], vl[1], vl[2], 0.0],
                                [v.up[0], v.up[1], v.up[2], 0.0],
                                [v.pos[0], v.pos[1], v.pos[2], 1.0],
                            ],
                        };
                        let psp_m = mat4_to_psp_m(m_hog);
                        let use_l1 = vlod > 0 && m.lod1_part_count > 0;
                        let hog_articulated = self
                            .bytes()
                            .and_then(|sb| if use_l1 { model_lod1_parts(sb, m) } else { model_parts(sb, m) })
                            .is_some_and(|ps| ps.iter().any(|p| (p.flags & pack_format::PART_GROUP_FLAG_MASK) != 0));
                        if hog_articulated {
                            // Articulated M12 Warthog: hull + 360° LAAG turret + pitching gun + spinning tri-barrels + 4 rolling/steering tires!
                            let mut rel_ty = v.turret_yaw - v.yaw;
                            while rel_ty > core::f32::consts::PI { rel_ty -= core::f32::consts::TAU; }
                            while rel_ty < -core::f32::consts::PI { rel_ty += core::f32::consts::TAU; }
                            let g_pitch = -v.turret_pitch.clamp(-0.45, 0.55);
                            let steer = v.steer_angle.clamp(-0.55, 0.55);
                            let roll = wfx.wheel_roll;
                            let bspin = wfx.barrel_spin;

                            // Group 0: Main armored chassis, rollbar, suspension struts, steering wheel
                            sys::sceGumMatrixMode(MatrixMode::Model);
                            sys::sceGumLoadMatrix(&psp_m);
                            tris += self.draw_model_filtered(m, use_l1, Some(pack_format::part_group_to_flags(0)), &mut bound_tex, tex_changes);

                            // Group 1: Turret mount base + ammo chain (`frame gun mount base` pivot `(-0.500, 0.0, 0.439)`)
                            let piv_t = ScePspFVector3 { x: -0.500, y: 0.0, z: 0.439 };
                            let piv_t_inv = ScePspFVector3 { x: 0.500, y: 0.0, z: -0.439 };
                            sys::sceGumMatrixMode(MatrixMode::Model);
                            sys::sceGumLoadMatrix(&psp_m);
                            sys::sceGumTranslate(&piv_t);
                            sys::sceGumRotateZ(rel_ty);
                            sys::sceGumTranslate(&piv_t_inv);
                            tris += self.draw_model_filtered(m, use_l1, Some(pack_format::part_group_to_flags(1)), &mut bound_tex, tex_changes);

                            // Group 2: Pitching LAAG gun receiver (`frame gun` pivot `(-0.220, 0.0, 0.819)`)
                            let piv_g = ScePspFVector3 { x: -0.220, y: 0.0, z: 0.819 };
                            let piv_g_inv = ScePspFVector3 { x: 0.220, y: 0.0, z: -0.819 };
                            sys::sceGumMatrixMode(MatrixMode::Model);
                            sys::sceGumLoadMatrix(&psp_m);
                            sys::sceGumTranslate(&piv_t);
                            sys::sceGumRotateZ(rel_ty);
                            sys::sceGumTranslate(&piv_t_inv);
                            sys::sceGumTranslate(&piv_g);
                            sys::sceGumRotateY(g_pitch);
                            sys::sceGumTranslate(&piv_g_inv);
                            tris += self.draw_model_filtered(m, use_l1, Some(pack_format::part_group_to_flags(2)), &mut bound_tex, tex_changes);

                            // Group 3: Spinning tri-barrels (`frame barrels` pivot `(-0.141, 0.0, 0.915)`)
                            let piv_b = ScePspFVector3 { x: -0.141, y: 0.0, z: 0.915 };
                            let piv_b_inv = ScePspFVector3 { x: 0.141, y: 0.0, z: -0.915 };
                            sys::sceGumMatrixMode(MatrixMode::Model);
                            sys::sceGumLoadMatrix(&psp_m);
                            sys::sceGumTranslate(&piv_t);
                            sys::sceGumRotateZ(rel_ty);
                            sys::sceGumTranslate(&piv_t_inv);
                            sys::sceGumTranslate(&piv_g);
                            sys::sceGumRotateY(g_pitch);
                            sys::sceGumTranslate(&piv_g_inv);
                            sys::sceGumTranslate(&piv_b);
                            sys::sceGumRotateX(bspin);
                            sys::sceGumTranslate(&piv_b_inv);
                            tris += self.draw_model_filtered(m, use_l1, Some(pack_format::part_group_to_flags(3)), &mut bound_tex, tex_changes);

                            // Groups 4..=7: 4 independent rolling tires (front pair steers by `v.steer_angle`)
                            const TIRE_SPECS: [(u8, [f32; 3], bool); 4] = [
                                (4, [0.670, 0.380, 0.190], true),   // Front Left
                                (5, [0.670, -0.380, 0.190], true),  // Front Right
                                (6, [-0.630, 0.380, 0.190], false), // Rear Left
                                (7, [-0.630, -0.380, 0.190], false), // Rear Right
                            ];
                            for &(grp, tp, is_front) in &TIRE_SPECS {
                                let pv = ScePspFVector3 { x: tp[0], y: tp[1], z: tp[2] };
                                let pvi = ScePspFVector3 { x: -tp[0], y: -tp[1], z: -tp[2] };
                                sys::sceGumMatrixMode(MatrixMode::Model);
                                sys::sceGumLoadMatrix(&psp_m);
                                sys::sceGumTranslate(&pv);
                                if is_front && steer.abs() > 0.002 {
                                    sys::sceGumRotateZ(steer);
                                }
                                sys::sceGumRotateY(roll);
                                sys::sceGumTranslate(&pvi);
                                tris += self.draw_model_filtered(
                                    m,
                                    use_l1,
                                    Some(pack_format::part_group_to_flags(grp)),
                                    &mut bound_tex,
                                    tex_changes,
                                );
                            }
                        } else {
                            sys::sceGumMatrixMode(MatrixMode::Model);
                            sys::sceGumLoadMatrix(&psp_m);
                            if use_l1 {
                                tris += self.draw_model_lod1(m, 0, &mut bound_tex, tex_changes);
                            } else {
                                // Warthog uses single-pass hardware GU specular + dyn_lights (no `DepthFunc::Equal`
                                // env-map overlay, preventing 16-bit Z-fighting flicker on fenders/tires/rollbar).
                                tris += self.draw_model(m, &mut bound_tex, tex_changes);
                            }
                        }
                    }
                } else if v.kind == halo_sim::vehicle::VehicleKind::CovenantDropship {
                    // Authentic Covenant Spirit Dropship: twin hinged bay doors (`±67.5°`, retail 14f `stand opening`)!
                    let sfx = &mut (&mut *(&raw mut SPIRIT_FX))[vi];
                    let dt_t = world.tick_count.wrapping_sub(sfx.last_tick);
                    let want_open = if world.firefight.active {
                        let ph = if world.firefight.coop_online && world.firefight.dropship_phase == 0 {
                            world.firefight.guest_dropship_phase
                        } else {
                            world.firefight.dropship_phase
                        };
                        ph == 2 || ph == 3
                    } else {
                        let spd2 = v.vel[0] * v.vel[0] + v.vel[1] * v.vel[1] + v.vel[2] * v.vel[2];
                        !v.unloaded_troops && spd2 < 2.2
                    };
                    if sfx.last_tick == 0 || dt_t > 20 {
                        sfx.door_open = if want_open { 1.0 } else { 0.0 };
                        sfx.last_tick = world.tick_count;
                    } else if dt_t > 0 {
                        let step = (dt_t.min(4) as f32) * (1.0 / 14.0);
                        if want_open {
                            sfx.door_open = (sfx.door_open + step).min(1.0);
                        } else {
                            sfx.door_open = (sfx.door_open - step).max(0.0);
                        }
                        sfx.last_tick = world.tick_count;
                    }
                    let use_l1 = vlod > 0 && m.lod1_part_count > 0;
                    let spirit_articulated = self
                        .bytes()
                        .and_then(|sb| if use_l1 { model_lod1_parts(sb, m) } else { model_parts(sb, m) })
                        .is_some_and(|ps| ps.iter().any(|p| (p.flags & pack_format::PART_GROUP_FLAG_MASK) != 0));
                    let mut m_sp = Mat4::from_translation(Vec3::new(v.pos[0], v.pos[1], v.pos[2]))
                        .mul(&Mat4::from_rotation_z(v.yaw))
                        .mul(&Mat4::from_rotation_y(-v.pitch));
                    if v.roll.abs() > 0.002 {
                        m_sp = m_sp.mul(&Mat4::from_rotation_x(v.roll));
                    }
                    let psp_m = mat4_to_psp_m(m_sp);
                    if spirit_articulated {
                        let door_rad = 1.1781f32 * sfx.door_open; // Exact retail `67.5°` bay-door swing!
                        sys::sceGumMatrixMode(MatrixMode::Model);
                        sys::sceGumLoadMatrix(&psp_m);
                        tris += self.draw_model_filtered(m, use_l1, Some(pack_format::part_group_to_flags(0)), &mut bound_tex, tex_changes);
                        // Left bay door (`frame bay_door_left`, pivot `(1.493, +1.960, 1.698)`, axis `-X`)
                        let pl = ScePspFVector3 { x: 1.493, y: 1.960, z: 1.698 };
                        let pli = ScePspFVector3 { x: -1.493, y: -1.960, z: -1.698 };
                        sys::sceGumMatrixMode(MatrixMode::Model);
                        sys::sceGumLoadMatrix(&psp_m);
                        sys::sceGumTranslate(&pl);
                        sys::sceGumRotateX(-door_rad);
                        sys::sceGumTranslate(&pli);
                        tris += self.draw_model_filtered(m, use_l1, Some(pack_format::part_group_to_flags(1)), &mut bound_tex, tex_changes);
                        // Right bay door (`frame bay_door_right`, pivot `(1.493, -1.947, 1.698)`, axis `+X`)
                        let pr = ScePspFVector3 { x: 1.493, y: -1.947, z: 1.698 };
                        let pri = ScePspFVector3 { x: -1.493, y: 1.947, z: -1.698 };
                        sys::sceGumMatrixMode(MatrixMode::Model);
                        sys::sceGumLoadMatrix(&psp_m);
                        sys::sceGumTranslate(&pr);
                        sys::sceGumRotateX(door_rad);
                        sys::sceGumTranslate(&pri);
                        tris += self.draw_model_filtered(m, use_l1, Some(pack_format::part_group_to_flags(2)), &mut bound_tex, tex_changes);
                    } else {
                        sys::sceGumMatrixMode(MatrixMode::Model);
                        sys::sceGumLoadMatrix(&psp_m);
                        if use_l1 {
                            tris += self.draw_model_lod1(m, 0, &mut bound_tex, tex_changes);
                        } else {
                            tris += self.draw_model(m, &mut bound_tex, tex_changes);
                        }
                    }
                } else if crate::near_clip::aabb_crosses_near(vmin, vmax, cam_pos, cam_fwd, near_plane + 0.15) {
                    tris += self.draw_model_clipped(
                        m, v.pos, v.yaw, v.pitch, light_env.sun_dir_world, frustum_planes, &mut bound_tex, tex_changes,
                    );
                } else {
                    sys::sceGumMatrixMode(MatrixMode::Model);
                    sys::sceGumLoadIdentity();
                    let pos = ScePspFVector3 { x: v.pos[0], y: v.pos[1], z: v.pos[2] };
                    sys::sceGumTranslate(&pos);
                    sys::sceGumRotateZ(v.yaw);
                    sys::sceGumRotateY(-v.pitch);
                    if v.roll.abs() > 0.002 { sys::sceGumRotateX(v.roll); }
                    if vlod > 0 && m.lod1_part_count > 0 {
                        tris += self.draw_model_lod1(m, 0, &mut bound_tex, tex_changes);
                    } else {
                        tris += self.draw_model(m, &mut bound_tex, tex_changes);
                        if !veh_env_used && vd2 <= 12.0 * 12.0 && matches!(v.model_id(), 7 | 16) {
                            veh_env_used = true;
                            let v_env_tint = if v.model_id() == 16 { 0x0046_2438 } else { 0x0040_2838 };
                            tris += self.draw_model_env_map(
                                m, None, cam_right, cam_up, v_env_tint, fog_abgr, dyn_lights, &mut bound_tex, tex_changes,
                            );
                        }
                    }
                }

                // V4 Soft Gaussian alpha-textured contact shadow underneath vehicle (skip past 55 wu or while Warthog/Banshee is airborne!)
                if vd2 <= 55.0 * 55.0
                    && (!matches!(v.kind, halo_sim::vehicle::VehicleKind::Warthog | halo_sim::vehicle::VehicleKind::Banshee) || v.on_ground)
                {
                ensure_shield_plasma_textures();
                sys::sceGuEnable(GuState::Texture2D);
                sys::sceGuDisable(GuState::CullFace);
                sys::sceGuEnable(GuState::Blend);
                sys::sceGuBlendFunc(BlendOp::Add, BlendFactor::SrcAlpha, BlendFactor::OneMinusSrcAlpha, 0, 0);
                sys::sceGuTexMode(TexturePixelFormat::Psm4444, 0, 0, 1);
                sys::sceGuTexImage(MipmapLevel::None, 32, 32, 32, contact_shadow_ptr());
                sys::sceGuTexFlush();
                sys::sceGuTexFunc(TextureEffect::Modulate, TextureColorComponent::Rgba);
                sys::sceGuTexFilter(TextureFilter::Linear, TextureFilter::Linear);
                sys::sceGuTexWrap(GuTexWrapMode::Clamp, GuTexWrapMode::Clamp);
                sys::sceGuTexScale(1.0, 1.0);
                sys::sceGuTexOffset(0.0, 0.0);
                sys::sceGuDepthMask(1);
                sys::sceGumMatrixMode(MatrixMode::Model);
                sys::sceGumLoadIdentity();
                let (sx, sy, sz, s_yaw, sscl) = if v.kind == halo_sim::vehicle::VehicleKind::Ghost {
                    // Project Ghost hover shadow directly onto terrain `v.ground_z` underneath (visible levitation gap!)
                    let h_above = (v.pos[2] - v.ground_z).clamp(0.0, 3.0);
                    let h_scl = (1.0 - h_above * 0.14).clamp(0.55, 1.05);
                    (
                        v.pos[0] + v.forward[0] * 0.22,
                        v.pos[1] + v.forward[1] * 0.22,
                        v.ground_z + 0.025,
                        v.yaw,
                        ScePspFVector3 { x: 3.15 * h_scl, y: 2.75 * h_scl, z: 1.0 },
                    )
                } else if v.kind == halo_sim::vehicle::VehicleKind::Warthog {
                    (
                        vc[0],
                        vc[1],
                        (vc[2] - 0.30).min(v.pos[2] + 0.02),
                        v.yaw,
                        ScePspFVector3 { x: 2.9, y: 2.9, z: 1.0 },
                    )
                } else if v.kind == halo_sim::vehicle::VehicleKind::Scorpion {
                    (
                        vc[0],
                        vc[1],
                        v.pos[2] + 0.02,
                        v.yaw,
                        ScePspFVector3 { x: 4.1, y: 3.4, z: 1.0 },
                    )
                } else {
                    (
                        vc[0],
                        vc[1],
                        v.pos[2] + 0.02,
                        v.yaw,
                        ScePspFVector3 { x: 2.9, y: 2.9, z: 1.0 },
                    )
                };
                let spos = ScePspFVector3 { x: sx, y: sy, z: sz };
                sys::sceGumTranslate(&spos);
                sys::sceGumRotateZ(s_yaw);
                sys::sceGumScale(&sscl);
                let sq_ptr = if v.kind == halo_sim::vehicle::VehicleKind::Ghost {
                    GHOST_SHADOW_QUAD.as_ptr() as *const c_void
                } else {
                    SHADOW_QUAD.as_ptr() as *const c_void
                };
                sys::sceGumDrawArray(
                    GuPrimitive::Triangles,
                    VertexType::TEXTURE_32BITF | VertexType::COLOR_8888 | VertexType::VERTEX_32BITF | VertexType::TRANSFORM_3D,
                    SHADOW_QUAD.len() as i32,
                    ptr::null_mut(),
                    sq_ptr,
                );
                sys::sceGuTexWrap(GuTexWrapMode::Repeat, GuTexWrapMode::Repeat);
                sys::sceGuTexScale(32.0, 32.0);
                sys::sceGuTexOffset(0.0, 0.0);
                sys::sceGuDepthMask(0);
                sys::sceGuDisable(GuState::Blend);
                sys::sceGuEnable(GuState::CullFace);
                bound_tex = u16::MAX - 1;
                tris += (SHADOW_QUAD.len() / 3) as u32;
                }
            }
        }

        // 1. Bipeds — including dead 3rd-person Master Chief (rendered ONCE here with exact MP team
        //    armor_color, ANIM_CLIP_AIRBORNE_DEAD explosion flight -> ANIM_CLIP_DIE landing, & ground shadow,
        //    eliminating the legacy duplicate 0b corpse draw!).
        let is_mp = pack_format::campaign::MpMatchConfig::is_mp_mission(world.script_vm.mission_id)
            || world.firefight.coop_online;
        let bfog = fog_end + 1.0;
        let max_bip_d2: f32 = bfog * bfog;
        let resolve_bip_model = |model_id: u8| -> Option<&PackModel> {
            match model_id {
                4 => grunt_m.or(elite_m),
                5 => marine_m.or(marine_unarm_m).or(elite_m),
                10 => crewman_m.or(marine_unarm_m).or(marine_m),
                11 => jackal_m.or(grunt_m).or(elite_m),
                12 => captain_m.or(crewman_m).or(marine_m),
                13 => marine_unarm_m.or(marine_m),
                14 => cyborg_m.or(marine_m).or(elite_m),
                15 => hunter_m.or(elite_m),
                17 => johnson_m.or(marine_m).or(marine_unarm_m),
                20 => flood_human_m.or(flood_elite_m),
                21 => flood_elite_m.or(flood_human_m),
                22 => flood_carrier_m.or(flood_human_m),
                23 => flood_inf_m,
                _ => elite_m.or(grunt_m),
            }
        };
        let mut vis_bips = [(0usize, 0.0f32, 0u8); halo_sim::MAX_BIPEDS];
        let mut vis_bip_cnt = 0usize;
        let mut char_planned_tris = 0u32;
        for (i, b) in world.bipeds.iter().enumerate() {
            let seat_veh = world.biped_vehicle(i);
            let p_veh = if i == world.player_index { seat_veh } else { None };
            if let Some((vi, _)) = seat_veh {
                if world.vehicles[vi].kind == halo_sim::vehicle::VehicleKind::Banshee
                    && BANSHEE_FX[vi].canopy >= 0.70
                {
                    // Exact Halo CE parity: once the Banshee canopy seals shut, the pilot is 100% enclosed inside!
                    continue;
                }
            }
            let is_dead_player = i == world.player_index && b.health <= 0.0;
            let keep_flood_transition = world.ai[i].carrier_swell_ticks > 0 || world.ai[i].flood_feign_ticks > 0;
            let dead_expire_ticks: u16 = if b.model_id == 23 {
                12 // Flood Infection pops cleanly into green spores after 0.23s (7f) pop clip!
            } else if b.model_id == 22 && world.ai[i].carrier_detonated {
                28 // Flood Carrier bursts into spores/gibs after 0.33s (10f) belly-flop detonation!
            } else if world.script_vm.mission_id == 3 {
                150
            } else {
                240
            };
            if (i == world.player_index && p_veh.is_none() && b.health > 0.0)
                || !b.active
                || (b.health <= 0.0 && !is_dead_player && !keep_flood_transition && b.death_ticks > dead_expire_ticks)
            {
                continue;
            }
            let bpos = overrides
                .and_then(|o| o.remote(i))
                .map_or(b.pos, |r| r.pos);
            let edx = bpos[0] - cam_pos[0];
            let edy = bpos[1] - cam_pos[1];
            let edz = bpos[2] - cam_pos[2];
            let d2 = edx * edx + edy * edy + edz * edz;
            if !is_dead_player && d2 > max_bip_d2 {
                continue;
            }
            if !is_dead_player {
                let emin = [bpos[0] - 0.35, bpos[1] - 0.35, bpos[2]];
                let emax = [bpos[0] + 0.35, bpos[1] + 0.35, bpos[2] + 0.85];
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
            }
            if i < 32 {
                crate::persist::mark_visible(crate::persist::OBJ_BASE_BIPED + i);
            }
            let eff_mid = if i == world.player_index { 14u8 } else { b.model_id };
            let Some(m) = resolve_bip_model(eff_mid) else { continue };
            let bdist = psp_math::sqrtf_approx(d2).max(0.25);
            let is_human_npc = matches!(eff_mid, 5 | 10 | 12 | 13 | 14 | 17);
            let in_cin_chars = world.hs_vm.camera_control || world.hs_vm.cinematic_active;
            // Keep close characters crisp LOD0 inside 17-20 wu while allowing smooth 3D LOD1 past 17 wu on crowded maps!
            let lod0_r = if is_human_npc { 20.0f32 } else { 17.0f32 };
            let b_px = if in_cin_chars || d2 <= lod0_r * lod0_r {
                1.0e6f32
            } else {
                (2.0 * 1.00 * focal_px) / bdist
            };
            let lod = if i < 32 {
                if b.health > 0.0 {
                    crate::persist::select_shared_lod(
                        crate::persist::OBJ_BASE_BIPED + i,
                        b_px,
                        m.lod1_min_px,
                        m.lod1_part_count > 0,
                    )
                } else {
                    crate::persist::current_lod_or_zero(crate::persist::OBJ_BASE_BIPED + i)
                }
            } else {
                0
            };
            let t_est = if lod > 0 && m.lod1_part_count > 0 { m.lod1_triangles } else { m.total_triangles };
            char_planned_tris += t_est;
            if vis_bip_cnt < vis_bips.len() {
                vis_bips[vis_bip_cnt] = (i, d2, lod);
                vis_bip_cnt += 1;
            }
        }
        for a in 1..vis_bip_cnt {
            let key = vis_bips[a];
            let mut j = a;
            while j > 0 && vis_bips[j - 1].1 > key.1 {
                vis_bips[j] = vis_bips[j - 1];
                j -= 1;
            }
            vis_bips[j] = key;
        }
        let in_cin_chars = world.hs_vm.camera_control || world.hs_vm.cinematic_active;
        let max_char_tris: u32 = if in_cin_chars {
            8_000
        } else if world.script_vm.mission_id == pack_format::campaign::BLOOD_GULCH_MISSION_ID
            || world.script_vm.mission_id == pack_format::campaign::BATTLE_CREEK_MISSION_ID
            || world.script_vm.mission_id == pack_format::campaign::SIDEWINDER_MISSION_ID
        {
            5_800
        } else if world.script_vm.mission_id == 1 || world.script_vm.mission_id == 3 {
            6_800
        } else {
            7_800
        };
        while char_planned_tris > max_char_tris {
            let mut far_idx: Option<usize> = None;
            for k in (0..vis_bip_cnt).rev() {
                let (bi, bd2, lod) = vis_bips[k];
                let is_near_char = bd2 <= 17.0 * 17.0;
                if lod == 0 && !is_near_char && world.bipeds[bi].health > 0.0 && (bi >= 32 || crate::persist::can_change_lod(crate::persist::OBJ_BASE_BIPED + bi)) {
                    if let Some(m) = resolve_bip_model(world.bipeds[bi].model_id) {
                        if m.lod1_part_count > 0 && m.lod1_triangles < m.total_triangles {
                            far_idx = Some(k);
                            break;
                        }
                    }
                }
            }
            let Some(fk) = far_idx else { break };
            let bi = vis_bips[fk].0;
            let Some(m) = resolve_bip_model(world.bipeds[bi].model_id) else { break };
            vis_bips[fk].2 = 1;
            char_planned_tris = char_planned_tris.saturating_sub(m.total_triangles.saturating_sub(m.lod1_triangles));
            if bi < 32 {
                crate::persist::note_budget_downgrade(crate::persist::OBJ_BASE_BIPED + bi);
            }
        }
        if char_planned_tris > max_char_tris {
            crate::persist::add_prop_tri_overrun(char_planned_tris - max_char_tris);
        }
        // Re-sort visible bipeds by `(model_id, armor_color, lod)` so consecutive Marines, Grunts,
        // Elites, and Jackals share GE texture & CLUT cache lines instead of thrashing per biped!
        for a in 1..vis_bip_cnt {
            let key = vis_bips[a];
            let k_mid = if key.0 == world.player_index { 14u8 } else { world.bipeds[key.0].model_id };
            let k_sort: u32 = ((k_mid as u32) << 16)
                | ((world.bipeds[key.0].armor_color as u32) << 8)
                | (key.2 as u32);
            let mut j = a;
            while j > 0 {
                let p = vis_bips[j - 1];
                let p_mid = if p.0 == world.player_index { 14u8 } else { world.bipeds[p.0].model_id };
                let p_sort: u32 = ((p_mid as u32) << 16)
                    | ((world.bipeds[p.0].armor_color as u32) << 8)
                    | (p.2 as u32);
                if p_sort > k_sort {
                    vis_bips[j] = p;
                    j -= 1;
                } else {
                    break;
                }
            }
            vis_bips[j] = key;
        }
        // Initialize GE hardware bone matrix slots 0..8 to identity once per frame so parts with
        // `part.bone_count < 8` only need to upload `0..bc` matrices (unused vertex weights are strictly 0).
        for k in 0..8u32 {
            sys::sceGuBoneMatrix(k, &IDENT_PSP_MAT);
        }

        // Part-first batched biped rendering: contiguous runs sharing `(eff_mid, team_clut, use_lod1)`
        // precompute rest-pose `bind_inv` ONCE per model, bind each part texture ONCE across the entire
        // squad (cutting ~142 texture+CLUT TFLUSH stalls down to ~23 on real PSP-3000!), and batch
        // shield overlays & ground shadows cleanly afterward!
        let shared_bytes_opt = self.bytes();
        let shared_hdr_opt = shared_bytes_opt.and_then(parse_shared_header);
        let shared_texs = match (shared_bytes_opt, shared_hdr_opt) {
            (Some(sb), Some(sh)) => shared_textures(sb, sh).unwrap_or(&[]),
            _ => &[],
        };

        let mut bi_cursor = 0usize;
        while bi_cursor < vis_bip_cnt {
            let (first_i, _, first_lod) = vis_bips[bi_cursor];
            let first_b = &world.bipeds[first_i];
            let key_mid = if first_i == world.player_index { 14u8 } else { first_b.model_id };
            let Some(m) = resolve_bip_model(key_mid) else {
                bi_cursor += 1;
                continue;
            };
            let cov_rank_clut = |mid: u8, armor_col: u8| -> u8 {
                if is_mp && mid == 14 {
                    (armor_col % (pack_format::campaign::MP_COLOR_COUNT as u8)) + 1
                } else if matches!(mid, 3 | 4) && armor_col > 0 {
                    // Map Firefight/Campaign Covenant rank tints to hardware-baked CLUT indices (1..=8):
                    //   1 = Crimson Major (Red=0), 2 = Stealth Silver (White=7), 3 = SpecOps (Purple=4),
                    //   4 = Gold Zealot Commander (Gold=3), 5+ = direct MP palette wrap.
                    match armor_col {
                        1 => 1, // Red (Crimson Major)
                        2 => 8, // Silver/White (Stealth)
                        3 => 5, // Purple (SpecOps)
                        4 => 4, // Gold (Zealot Commander)
                        v => ((v - 1) % (pack_format::campaign::MP_COLOR_COUNT as u8)) + 1,
                    }
                } else {
                    0
                }
            };
            let key_clut: u8 = cov_rank_clut(key_mid, first_b.armor_color);
            let key_lod1 = first_lod > 0 && m.lod1_part_count > 0 && first_i != world.player_index;

            let mut run_end = bi_cursor + 1;
            while run_end < vis_bip_cnt && (run_end - bi_cursor) < MAX_BIPED_RUN {
                let (ni, _, nlod) = vis_bips[run_end];
                let nb = &world.bipeds[ni];
                let nmid = if ni == world.player_index { 14u8 } else { nb.model_id };
                let nclut: u8 = cov_rank_clut(nmid, nb.armor_color);
                let nlod1 = nlod > 0 && m.lod1_part_count > 0 && ni != world.player_index;
                if nmid != key_mid || nclut != key_clut || nlod1 != key_lod1 {
                    break;
                }
                run_end += 1;
            }
            let run_len = run_end - bi_cursor;

            // Precompute constant rest-pose `bind_inv` ONCE for this entire squad run!
            let bytes = match shared_bytes_opt {
                Some(b) => b,
                None => {
                    bi_cursor = run_end;
                    continue;
                }
            };
            let parts = match if key_lod1 {
                model_lod1_parts(bytes, m).or_else(|| model_parts(bytes, m))
            } else {
                model_parts(bytes, m)
            } {
                Some(p) => p,
                None => {
                    bi_cursor = run_end;
                    continue;
                }
            };
            let nodes = model_nodes(bytes, m).unwrap_or(&[]);
            let anims = model_anims(bytes, m).unwrap_or(&[]);
            let ncnt = nodes.len().min(MAX_SKEL_NODES);
            let mut bind_l = [RigidPose::IDENTITY; MAX_SKEL_NODES];
            let mut bind_inv = [RigidPose::IDENTITY; MAX_SKEL_NODES];
            if ncnt > 0 && !anims.is_empty() {
                let mut bind_g = [RigidPose::IDENTITY; MAX_SKEL_NODES];
                for n in 0..ncnt {
                    let bn = &nodes[n];
                    let bl = RigidPose { rot: q_conj(bn.rot), pos: bn.pos };
                    bind_l[n] = bl;
                    bind_g[n] = if bn.parent >= 0 && (bn.parent as usize) < n {
                        pose_mul(bind_g[bn.parent as usize], bl)
                    } else {
                        bl
                    };
                    bind_inv[n] = pose_inv(bind_g[n]);
                }
            }
            let m_norm = Mat4::from_translation(Vec3::new(m.center[0], m.center[1], m.center[2]))
                .mul(&Mat4::from_scale(Vec3::new(m.scale[0], m.scale[1], m.scale[2])));
            let inv_m_scale = [
                1.0 / m.scale[0].max(1e-4),
                1.0 / m.scale[1].max(1e-4),
                1.0 / m.scale[2].max(1e-4),
            ];
            let mut used_bones: u64 = 0;
            for part in parts {
                if (part.flags & PART_FLAG_SKINNED) != 0 {
                    let bc = (part.bone_count as usize).min(8);
                    for k in 0..bc {
                        let gb_idx = (part.bones[k] as usize).min(MAX_SKEL_NODES - 1);
                        used_bones |= 1u64 << gb_idx;
                    }
                }
            }
            if let Some(sh_parts) = model_lod1_parts(bytes, m) {
                for part in sh_parts {
                    if (part.flags & PART_FLAG_SKINNED) != 0 {
                        let bc = (part.bone_count as usize).min(8);
                        for k in 0..bc {
                            let gb_idx = (part.bones[k] as usize).min(MAX_SKEL_NODES - 1);
                            used_bones |= 1u64 << gb_idx;
                        }
                    }
                }
            }

            let run_bones = &mut *(&raw mut BIPED_RUN_BONES);
            let run_mats = &mut *(&raw mut BIPED_RUN_MATS);
            let run_meta = &mut *(&raw mut BIPED_RUN_META);
            let mut any_shield = false;
            let mut any_custom_armor = false;
            let mut any_jackal_shield = false;

            for slot in 0..run_len {
                let (i, d2, lod) = vis_bips[bi_cursor + slot];
                let b = &world.bipeds[i];
                let (bpos, byaw, bpitch, bcrouch) = overrides
                    .and_then(|o| o.remote(i))
                    .map_or((b.pos, b.yaw, b.pitch, b.crouching), |r| {
                        (r.pos, r.yaw, r.pitch, r.crouching)
                    });
                let flinch = if b.flinch_ticks > 0 && key_mid == 11 {
                    -0.32 * ((b.flinch_ticks.min(18) as f32) / 18.0)
                } else if b.hit_flash_ticks > 0 {
                    -0.14 * ((b.hit_flash_ticks.min(6) as f32) / 6.0)
                } else {
                    0.0
                };
                let seated_info = world.biped_vehicle(i);
                let bpos = if let Some((vi, seat)) = seated_info {
                    if let Some(ov) = overrides.and_then(|o| o.vehicle(vi)) {
                        halo_sim::World::vehicle_seat_positions(ov)[seat as usize]
                    } else {
                        bpos
                    }
                } else {
                    bpos
                };
                let (draw_z, draw_yaw) = if let Some((vi, seat)) = seated_info {
                    let v = overrides.and_then(|o| o.vehicle(vi)).unwrap_or(&world.vehicles[vi]);
                    match seat {
                        halo_sim::vehicle::SeatRole::Gunner => (bpos[2] - 0.12, v.turret_yaw),
                        halo_sim::vehicle::SeatRole::Driver => {
                            if v.kind == halo_sim::vehicle::VehicleKind::Ghost {
                                (bpos[2] - 0.16, v.yaw)
                            } else {
                                (bpos[2] - 0.18, v.yaw)
                            }
                        }
                        halo_sim::vehicle::SeatRole::Passenger => (bpos[2] - 0.18, v.yaw),
                    }
                } else {
                    (bpos[2], byaw)
                };

                // Exact VFPU `Mat4`: Warthog, Scorpion, Banshee & Ghost riders inherit full 3D `(forward, left, up)` hull roll/pitch!
                let mut mw = if let Some((vi, seat)) = seated_info {
                    let v = overrides.and_then(|o| o.vehicle(vi)).unwrap_or(&world.vehicles[vi]);
                    if matches!(
                        v.kind,
                        halo_sim::vehicle::VehicleKind::Warthog
                            | halo_sim::vehicle::VehicleKind::Scorpion
                            | halo_sim::vehicle::VehicleKind::Banshee
                            | halo_sim::vehicle::VehicleKind::Ghost
                    ) {
                        let vl = v.left();
                        // Retail `G-driver` / `W-driver` / `W-gunner` / `W-passenger` / `B-driver` seat animations already place pelvis at `(0,0,0)`!
                        let has_seat_anim = anims.iter().any(|c| match (v.kind, seat) {
                            (halo_sim::vehicle::VehicleKind::Ghost, _) => c.clip_kind == pack_format::ANIM_CLIP_SEAT_GHOST,
                            (halo_sim::vehicle::VehicleKind::Warthog, halo_sim::vehicle::SeatRole::Driver) => {
                                c.clip_kind == pack_format::ANIM_CLIP_SEAT_WARTHOG
                            }
                            (halo_sim::vehicle::VehicleKind::Scorpion, halo_sim::vehicle::SeatRole::Driver) => {
                                c.clip_kind == pack_format::ANIM_CLIP_SEAT_SCORPION
                                    || c.clip_kind == pack_format::ANIM_CLIP_SEAT_WARTHOG
                            }
                            (halo_sim::vehicle::VehicleKind::Warthog, halo_sim::vehicle::SeatRole::Gunner) => {
                                c.clip_kind == pack_format::ANIM_CLIP_SEAT_GUNNER
                            }
                            (halo_sim::vehicle::VehicleKind::Warthog, halo_sim::vehicle::SeatRole::Passenger) => {
                                c.clip_kind == pack_format::ANIM_CLIP_SEAT_PASSENGER
                            }
                            (halo_sim::vehicle::VehicleKind::Banshee, _) => {
                                c.clip_kind == pack_format::ANIM_CLIP_SEAT_BANSHEE
                            }
                            _ => false,
                        });
                        let (drop, fwd_shift, lean_y) = match (v.kind, seat) {
                            (halo_sim::vehicle::VehicleKind::Ghost, _) if has_seat_anim => (0.0f32, 0.0f32, 0.0f32),
                            (halo_sim::vehicle::VehicleKind::Ghost, _) => (0.28f32, 0.0f32, 0.25f32),
                            (halo_sim::vehicle::VehicleKind::Scorpion, halo_sim::vehicle::SeatRole::Driver) if has_seat_anim => (0.08f32, 0.0f32, 0.0f32),
                            (halo_sim::vehicle::VehicleKind::Scorpion, halo_sim::vehicle::SeatRole::Driver) => (0.42f32, 0.0f32, 0.14f32),
                            (halo_sim::vehicle::VehicleKind::Warthog, halo_sim::vehicle::SeatRole::Driver) if has_seat_anim => (-0.14f32, 0.0f32, 0.0f32),
                            (halo_sim::vehicle::VehicleKind::Warthog, halo_sim::vehicle::SeatRole::Gunner) if has_seat_anim => (-0.18f32, 0.0f32, 0.0f32),
                            (halo_sim::vehicle::VehicleKind::Warthog, halo_sim::vehicle::SeatRole::Passenger) if has_seat_anim => (-0.12f32, 0.0f32, 0.0f32),
                            (halo_sim::vehicle::VehicleKind::Warthog, halo_sim::vehicle::SeatRole::Gunner) => (0.12f32, 0.0f32, 0.14f32),
                            (halo_sim::vehicle::VehicleKind::Banshee, _) if has_seat_anim => (0.10f32, 0.04f32, 0.0f32),
                            (halo_sim::vehicle::VehicleKind::Banshee, _) => (0.24f32, 0.08f32, 0.92f32),
                            _ => (0.18f32, 0.0f32, 0.14f32),
                        };
                        let sx = bpos[0] + v.forward[0] * fwd_shift - v.up[0] * drop;
                        let sy = bpos[1] + v.forward[1] * fwd_shift - v.up[1] * drop;
                        let sz = bpos[2] + v.forward[2] * fwd_shift - v.up[2] * drop;
                        let mut m_seat = Mat4 {
                            cols: [
                                [v.forward[0], v.forward[1], v.forward[2], 0.0],
                                [vl[0], vl[1], vl[2], 0.0],
                                [v.up[0], v.up[1], v.up[2], 0.0],
                                [sx, sy, sz, 1.0],
                            ],
                        };
                        if v.kind == halo_sim::vehicle::VehicleKind::Warthog
                            && seat == halo_sim::vehicle::SeatRole::Gunner
                        {
                            m_seat = m_seat.mul(&Mat4::from_rotation_z(v.turret_yaw - v.yaw));
                        }
                        let mut m_out = m_seat.mul(&Mat4::from_rotation_y(lean_y));
                        if v.kind == halo_sim::vehicle::VehicleKind::Banshee {
                            // Tuck crouching pilot cleanly inside the open canopy during the 22f enter transition!
                            m_out = m_out.mul(&Mat4::from_scale(Vec3::new(0.76, 0.76, 0.62)));
                        }
                        m_out
                    } else {
                        Mat4::from_translation(Vec3::new(bpos[0], bpos[1], draw_z))
                            .mul(&Mat4::from_rotation_z(draw_yaw))
                            .mul(&Mat4::from_rotation_y(0.14))
                    }
                } else {
                    Mat4::from_translation(Vec3::new(bpos[0], bpos[1], draw_z))
                        .mul(&Mat4::from_rotation_z(draw_yaw))
                };
                let has_real_crouch = anims
                    .iter()
                    .any(|c| c.clip_kind == pack_format::ANIM_CLIP_CROUCH_IDLE);
                let has_real_flinch = anims
                    .iter()
                    .any(|c| c.clip_kind == pack_format::ANIM_CLIP_FLINCH_FRONT || c.clip_kind == pack_format::ANIM_CLIP_FLINCH_HAND);
                let crouch_z = if bcrouch && b.health > 0.0 && seated_info.is_none() && !has_real_crouch {
                    mw = mw.mul(&Mat4::from_scale(Vec3::new(1.0, 1.0, 0.78)));
                    0.78f32
                } else {
                    1.0f32
                };
                let carrier_swelling = key_mid == 22 && world.ai[i].carrier_swell_ticks > 0;
                let swell_u = if carrier_swelling {
                    ((18u8.saturating_sub(world.ai[i].carrier_swell_ticks.min(18))) as f32 / 18.0).clamp(0.0, 1.0)
                } else {
                    0.0
                };
                if carrier_swelling {
                    // Authentic Halo CE Flood Carrier bloating & throbbing spore-sack expansion during swell windup!
                    let (sw, cw) = psp_math::sin_cos_approx((world.tick_count as f32) * 1.15 + (i as f32));
                    let bloat_xy = 1.0 + 0.24 * swell_u + 0.045 * sw;
                    let bloat_z = 1.0 + 0.14 * swell_u - 0.03 * sw;
                    mw = mw
                        .mul(&Mat4::from_rotation_x(0.07 * swell_u * cw))
                        .mul(&Mat4::from_scale(Vec3::new(bloat_xy, bloat_xy, bloat_z)));
                } else if b.health <= 0.0 && b.death_flying && !b.on_ground {
                    let (fs, fc) = psp_math::sin_cos_approx(b.anim_phase * 7.5);
                    mw = mw.mul(&Mat4::from_rotation_y(-0.58 - 0.16 * fs))
                        .mul(&Mat4::from_rotation_x(0.18 * fc));
                } else if flinch != 0.0 && ncnt != 19 && !has_real_flinch {
                    // Only fallback bipeds without real `h-ping` clips tip whole-body; Spartans/Covenant/Marines keep feet planted!
                    mw = mw.mul(&Mat4::from_rotation_y(flinch));
                }
                run_mats[slot] = mat4_to_psp_m(mw.mul(&m_norm));

                let mut btint = if d2 <= 14.0 * 14.0 {
                    eval_dyn_light_abgr([b.pos[0], b.pos[1], b.pos[2] + 0.45], dyn_lights)
                } else {
                    0
                };
                let mut force_shield_pass = false;
                let mut shield_fx: u8 = 0;
                let shield_is_gold = key_mid == 14;
                let has_cov_shield_vis = key_mid == 3 || key_mid == 21;
                if b.max_shield > 0.0 && b.health > 0.0 && (has_cov_shield_vis || key_mid == 14) {
                    if b.overshield_charge_ticks > 0 || b.shield > b.max_shield * 1.05 {
                        // V8 Overshield pulsing golden-white energy aura!
                        let (sw, _) = psp_math::sin_cos_approx((world.tick_count as f32) * 0.55 + (i as f32) * 0.7);
                        let p01 = 0.5 + 0.5 * sw;
                        let r = (235.0 + 20.0 * p01) as u32;
                        let g = (195.0 + 50.0 * p01) as u32;
                        let bl = (70.0 + 115.0 * p01) as u32;
                        btint = (bl << 16) | (g << 8) | r;
                        force_shield_pass = true;
                        shield_fx = 4;
                    } else if b.shield_depleted_ticks > 0 {
                        btint = if shield_is_gold { 0x0014_B8FF } else { 0x00FF_E880 };
                        force_shield_pass = true;
                        shield_fx = 2;
                    } else if b.is_shield_recharging() {
                        let (sw, _) = psp_math::sin_cos_approx((world.tick_count as f32) * 0.45 + (i as f32) * 0.9);
                        let p01 = 0.5 + 0.5 * sw;
                        let (r, g, bl) = if has_cov_shield_vis {
                            ((120.0 + 100.0 * p01) as u32, (215.0 + 40.0 * p01) as u32, (235.0 + 20.0 * p01) as u32)
                        } else {
                            ((220.0 + 35.0 * p01) as u32, (165.0 + 60.0 * p01) as u32, (8.0 + 18.0 * p01) as u32)
                        };
                        btint = (bl << 16) | (g << 8) | r;
                        force_shield_pass = true;
                        shield_fx = 3;
                    } else if b.hit_flash_ticks > 0 && b.shield > 0.0 {
                        btint = if has_cov_shield_vis { 0x00FF_D870 } else { 0x0018_C2FF };
                        force_shield_pass = true;
                        shield_fx = if b.hit_flash_ticks >= 8 { 2 } else { 1 };
                    } else if b.shield > 0.0 && d2 <= 24.0 * 24.0 {
                        if b.shield < b.max_shield * 0.95 {
                            shield_fx = 1;
                            force_shield_pass = true;
                        }
                        if btint == 0 {
                            btint = if has_cov_shield_vis { 0x0054_361C } else if shield_fx > 0 { 0x000A_344A } else { 0 };
                        }
                    }
                } else if carrier_swelling || (key_mid == 22 && b.health > 0.0 && (b.berserk || b.health < b.max_health * 0.45)) {
                    // Flood Carrier Form swelling/detonation warning pulse (vivid toxic yellow-green bioluminescence!)
                    let freq = if carrier_swelling { 1.10 } else { 0.65 };
                    let (sw, _) = psp_math::sin_cos_approx((world.tick_count as f32) * freq + (i as f32));
                    let p01 = 0.5 + 0.5 * sw;
                    let boost = if carrier_swelling { 0.65 + 0.35 * swell_u } else { 0.55 };
                    let r = ((44.0 + 96.0 * p01) * boost) as u32;
                    let g = ((130.0 + 120.0 * p01) * boost) as u32;
                    let bl = ((18.0 + 38.0 * p01) * boost) as u32;
                    btint = (bl.min(255) << 16) | (g.min(255) << 8) | r.min(255);
                }
                let camo_alpha = if b.active_camo_ticks > 0 && b.health > 0.0 {
                    if b.fire_anim_ticks > 0 || b.hit_flash_ticks > 0 {
                        68u8
                    } else if b.active_camo_ticks < 90 {
                        // Last 3s fade-out shimmer warning
                        22u8.saturating_add(((90 - b.active_camo_ticks) * 2) as u8)
                    } else {
                        18u8
                    }
                } else {
                    0u8
                };
                // Hide glowing shield plasma shell while cloaked unless actively taking hits
                let eff_shield_fx = if d2 <= 32.0 * 32.0 && (camo_alpha == 0 || b.hit_flash_ticks > 0) {
                    shield_fx
                } else {
                    0
                };
                if eff_shield_fx > 0 {
                    any_shield = true;
                }
                let custom_helmet = if key_mid == 14 && b.helmet > 0 && ncnt > CYBORG_HEAD_NODE {
                    b.helmet
                } else {
                    0
                };
                let armor = if is_mp && key_mid == 14 && ncnt > 14 {
                    b.armor_parts
                } else {
                    pack_format::campaign::Armor::STOCK
                };
                if custom_helmet > 0 || armor.left | armor.right | armor.visible_chest() != 0 {
                    any_custom_armor = true;
                }
                let jackal_shield_up = key_mid == 11 && b.health > 0.0 && b.shield > 0.0;
                if jackal_shield_up {
                    any_jackal_shield = true;
                }
                run_meta[slot] = BipedRunMeta {
                    dyn_tint: btint,
                    shield_fx: eff_shield_fx,
                    allow_extra_pass: force_shield_pass || (!key_lod1 && d2 <= 9.0 * 9.0 && tris < 1_600),
                    shield_near: d2 <= 10.0 * 10.0,
                    jackal_shield_up,
                    shield_phase: (world.tick_count as f32) * 0.033 + (i as f32) * 0.27,
                    camo_alpha,
                    helmet: custom_helmet,
                    visor_color: b.visor_color,
                    armor,
                    head_mat: IDENT_PSP_MAT,
                };

                let has_clip = |k: u8| -> bool { anims.iter().any(|c| c.clip_kind == k) };
                let pick_clip = |want: u8, fallback: u8| -> u8 {
                    if has_clip(want) { want } else { fallback }
                };
                let clip_dur = |k: u8| -> f32 {
                    anims
                        .iter()
                        .find(|c| c.clip_kind == k)
                        .map(|c| ((c.frame_count.saturating_sub(1)) as f32) / (c.fps as f32).max(1.0))
                        .unwrap_or(1.0)
                };
                let is_cyborg = ncnt == 19;
                let is_covenant = matches!(key_mid, 3 | 4 | 11 | 15) && ncnt <= MAX_SKEL_NODES && anims.len() >= 6;
                let is_marine = matches!(key_mid, 5 | 13 | 17) && ncnt == 20 && anims.len() > 8;
                let is_flood = matches!(key_mid, 20 | 21 | 22 | 23) && ncnt <= MAX_SKEL_NODES && anims.len() >= 6;
                let is_ai_rich = is_covenant || is_marine || is_flood;
                let rich_anim = is_cyborg || is_ai_rich;
                let actor_upper_mask: u64 = match ncnt {
                    19 => (1u64 << 3) | (1 << 6) | (1 << 7) | (1 << 9) | (1 << 10) | (1 << 12)
                        | (1 << 13) | (1 << 14) | (1 << 15) | (1 << 16) | (1 << 17) | (1 << 18),
                    17 => (1u64 << 3) | (1 << 6) | (1 << 7) | (1 << 9) | (1 << 10) | (1 << 12)
                        | (1 << 13) | (1 << 14) | (1 << 15) | (1 << 16),
                    20 => (1u64 << 3) | (1 << 6) | (1 << 7) | (1 << 9) | (1 << 10) | (1 << 12)
                        | (1 << 13) | (1 << 14) | (1 << 15) | (1 << 16) | (1 << 17) | (1 << 18) | (1 << 19),
                    22 => ((1u64 << 22) - 1) & !((1u64 << 0) | (1 << 2) | (1 << 3) | (1 << 4) | (1 << 5) | (1 << 7) | (1 << 8)),
                    26 => (1u64 << 3) | (1 << 6) | (1 << 7) | (1 << 9) | (1 << 10) | (1 << 13)
                        | (1 << 14) | (1 << 16) | (1 << 17) | (1 << 18) | (1 << 19) | (1 << 20)
                        | (1 << 21) | (1 << 22) | (1 << 23) | (1 << 24) | (1 << 25),
                    27 => (1u64 << 3) | (1 << 9) | (1 << 10) | (1 << 12) | (1 << 13) | (1 << 15)
                        | (1 << 17) | (1 << 19) | (1 << 20) | (1 << 21) | (1 << 22) | (1 << 23)
                        | (1 << 24) | (1 << 25) | (1 << 26),
                    30 => (1u64 << 3) | (1 << 6) | (1 << 7) | (1 << 9) | (1 << 10) | (1 << 12)
                        | (1 << 13) | (1 << 14) | (1 << 15) | (1 << 16) | (1 << 17) | (1 << 18)
                        | (1 << 19) | (1 << 21) | (1 << 23) | (1 << 24) | (1 << 26) | (1 << 28)
                        | (1 << 29),
                    38 => ((1u64 << 38) - 1) & !((1u64 << 0) | (1 << 1) | (1 << 2) | (1 << 4) | (1 << 5) | (1 << 8) | (1 << 11)),
                    40 => ((1u64 << 40) - 1) & !((1u64 << 0) | (1 << 1) | (1 << 2) | (1 << 4) | (1 << 5) | (1 << 8) | (1 << 11) | (1 << 15) | (1 << 18)),
                    _ => 0,
                };
                let wkind_anim = if is_mp {
                    b.weapons[(b.active_weapon as usize).min(1)].kind as u8
                } else {
                    world.ai[i].weapon_kind
                };
                let avis = &mut (&mut *(&raw mut BIPED_ANIM_VIS))[i & 31];
                let mut upper_clip_opt: Option<(u8, f32)> = None;
                let mut cyborg_fire_kick = 0.0f32;
                let mut cyborg_reload_u: Option<f32> = None;
                let mut cyborg_using_retail_melee = false;
                let mut cyborg_using_retail_reload = false;
                let mut cyborg_blending = false;

                let (draw_clip, draw_phase) = if rich_anim {
                    // Advance per-biped 3P visual animation state once per sim tick (Spartans + Covenant AI!)
                    let dt_ticks = world.tick_count.wrapping_sub(avis.last_tick);
                    let jump_dist2 = {
                        let dx = bpos[0] - avis.prev_pos[0];
                        let dy = bpos[1] - avis.prev_pos[1];
                        let dz = bpos[2] - avis.prev_pos[2];
                        dx * dx + dy * dy + dz * dz
                    };
                    if avis.last_tick == 0 || dt_ticks > 10 || jump_dist2 > 9.0 {
                        avis.prev_pos = bpos;
                        avis.prev_yaw = draw_yaw;
                        avis.smooth_vx = b.vel[0];
                        avis.smooth_vy = b.vel[1];
                        avis.smooth_vyaw = 0.0;
                        avis.has_prev_local = false;
                        avis.blend_rem = 0;
                        avis.land_ticks = 0;
                        avis.land_hard = false;
                        avis.was_airborne = false;
                        avis.max_air_phase = 0.0;
                        avis.throw_vis = 0;
                        avis.last_sim_throw = b.throw_anim_ticks;
                        avis.reload_max = b.reload_timer;
                        avis.melee_max = b.melee_cooldown;
                        avis.last_fire_cd = b.fire_anim_ticks;
                        avis.fire_vis = 0.0;
                        avis.last_wkind = wkind_anim;
                        avis.swap_vis = 0;
                        avis.evade_vis = 0;
                        avis.berserk_vis = 0;
                        avis.was_berserk = b.berserk;
                        avis.flinch_vis = 0;
                        avis.last_hit_flash = b.hit_flash_ticks;
                        avis.last_tick = world.tick_count;
                    } else if dt_ticks > 0 {
                        let dt_f = (dt_ticks as f32).min(4.0);
                        let dt_s = dt_f * (1.0 / 30.0);
                        let is_remote = overrides.and_then(|o| o.remote(i)).is_some();
                        let (raw_vx, raw_vy) = if is_remote {
                            let inv_dt = 30.0 / dt_f;
                            let dvx = (bpos[0] - avis.prev_pos[0]) * inv_dt;
                            let dvy = (bpos[1] - avis.prev_pos[1]) * inv_dt;
                            (dvx * 0.65 + b.vel[0] * 0.35, dvy * 0.65 + b.vel[1] * 0.35)
                        } else {
                            (b.vel[0], b.vel[1])
                        };
                        avis.smooth_vx += (raw_vx - avis.smooth_vx) * 0.55;
                        avis.smooth_vy += (raw_vy - avis.smooth_vy) * 0.55;
                        let mut dyaw = draw_yaw - avis.prev_yaw;
                        while dyaw > core::f32::consts::PI { dyaw -= core::f32::consts::TAU; }
                        while dyaw < -core::f32::consts::PI { dyaw += core::f32::consts::TAU; }
                        let raw_vyaw = dyaw / dt_s.max(1e-3);
                        avis.smooth_vyaw += (raw_vyaw - avis.smooth_vyaw) * 0.45;
                        let spd = psp_math::sqrtf_approx(
                            avis.smooth_vx * avis.smooth_vx + avis.smooth_vy * avis.smooth_vy,
                        );
                        if spd > 0.30 {
                            let cadence = if key_mid == 23 {
                                // Flood Infection Form: frantic rapid skittering scurry!
                                (spd * 1.18).clamp(1.25, 3.10)
                            } else if key_mid == 22 {
                                // Flood Carrier Form: heavy lumbering waddle
                                (spd * 0.52).clamp(0.55, 1.30)
                            } else if matches!(key_mid, 20 | 21) {
                                // Flood Combat Form: relentless aggressive sprint
                                (spd * 0.66).clamp(0.75, 2.05)
                            } else {
                                (spd * 0.58).clamp(0.65, 1.85)
                            };
                            avis.move_phase += dt_s * cadence;
                            if avis.move_phase > 1000.0 {
                                avis.move_phase -= 1000.0;
                            }
                        }
                        let airborne_now = b.health > 0.0
                            && seated_info.is_none()
                            && (!b.on_ground || (is_remote && (bpos[2] - avis.prev_pos[2]).abs() > 0.14));
                        if airborne_now {
                            avis.air_phase += dt_s;
                            if avis.air_phase > avis.max_air_phase {
                                avis.max_air_phase = avis.air_phase;
                            }
                            avis.was_airborne = true;
                            avis.land_ticks = 0;
                        } else {
                            if avis.was_airborne && b.health > 0.0 && seated_info.is_none() {
                                avis.land_hard = avis.max_air_phase >= 0.62;
                                avis.land_ticks = if avis.land_hard { 14 } else { 8 };
                            } else {
                                avis.land_ticks = avis.land_ticks.saturating_sub(dt_ticks as u8);
                            }
                            avis.was_airborne = false;
                            avis.air_phase = 0.0;
                            avis.max_air_phase = 0.0;
                        }
                        if b.throw_anim_ticks > avis.last_sim_throw
                            || (b.throw_anim_ticks > 0 && avis.throw_vis == 0)
                        {
                            avis.throw_vis = 22;
                        } else {
                            avis.throw_vis = avis.throw_vis.saturating_sub(dt_ticks as u8);
                        }
                        avis.last_sim_throw = b.throw_anim_ticks;
                        if b.reload_timer == 0 {
                            avis.reload_max = 0;
                        } else if b.reload_timer > avis.reload_max {
                            avis.reload_max = b.reload_timer;
                        }
                        if b.melee_cooldown == 0 {
                            avis.melee_max = 0;
                        } else if b.melee_cooldown > avis.melee_max {
                            avis.melee_max = b.melee_cooldown;
                        }
                        if b.fire_anim_ticks > avis.last_fire_cd
                            || (b.fire_anim_ticks > 0 && avis.fire_vis < 0.05)
                        {
                            avis.fire_vis = 1.0;
                        } else {
                            avis.fire_vis = (avis.fire_vis - 0.18 * dt_f).max(0.0);
                        }
                        avis.last_fire_cd = b.fire_anim_ticks;
                        if (b.swap_anim_ticks > 0 && avis.swap_vis == 0)
                            || (avis.last_wkind != 255 && wkind_anim != avis.last_wkind)
                        {
                            avis.swap_vis = 15;
                        } else {
                            avis.swap_vis = avis.swap_vis.saturating_sub(dt_ticks as u8);
                        }
                        avis.last_wkind = wkind_anim;
                        if is_ai_rich {
                            // Elite berserk roar on shield-break / rage trigger
                            if b.berserk && !avis.was_berserk && has_clip(pack_format::ANIM_CLIP_BERSERK) {
                                avis.berserk_vis = 36;
                            } else {
                                avis.berserk_vis = avis.berserk_vis.saturating_sub(dt_ticks as u8);
                            }
                            avis.was_berserk = b.berserk;
                            // Covenant & Marine sideways combat evade roll / grenade dive
                            let ai_ev = world.ai[i].evade_ticks;
                            if ai_ev > 0 && avis.evade_vis == 0 {
                                let (sy_e, cy_e) = psp_math::sin_cos_approx(draw_yaw);
                                let vl_e = -b.vel[0] * sy_e + b.vel[1] * cy_e;
                                let vf_e = b.vel[0] * cy_e + b.vel[1] * sy_e;
                                avis.evade_clip = if vf_e.abs() > vl_e.abs() * 1.4 && vf_e > 0.5 && has_clip(pack_format::ANIM_CLIP_DIVE_FRONT) {
                                    pack_format::ANIM_CLIP_DIVE_FRONT
                                } else if vl_e >= 0.0 {
                                    pick_clip(pack_format::ANIM_CLIP_EVADE_LEFT, pack_format::ANIM_CLIP_EVADE_RIGHT)
                                } else {
                                    pick_clip(pack_format::ANIM_CLIP_EVADE_RIGHT, pack_format::ANIM_CLIP_EVADE_LEFT)
                                };
                                avis.evade_vis = 24;
                            } else {
                                avis.evade_vis = avis.evade_vis.saturating_sub(dt_ticks as u8);
                            }
                            // Jackal shield-knockback (`h-ping front r-hand`) & Grunt/Elite/Marine/Flood Combat hit stagger:
                            // Flood Carriers, Infection Forms, leaping/meleeing/resurrecting Flood NEVER cancel attacks to flinch!
                            let flood_uninterruptible = is_flood
                                && (key_mid == 22
                                    || key_mid == 23
                                    || !b.on_ground
                                    || world.ai[i].flood_leap_ticks > 0
                                    || world.ai[i].flood_resurrect_ticks > 0
                                    || b.melee_cooldown > 0);
                            let flinch_trig = !flood_uninterruptible
                                && ((b.flinch_ticks > 0 && avis.flinch_vis == 0)
                                    || (b.hit_flash_ticks > avis.last_hit_flash && b.shield <= 0.0 && avis.flinch_vis == 0 && (world.tick_count & 3) == 0));
                            if flinch_trig {
                                avis.flinch_clip = if (key_mid == 11 && b.flinch_ticks > 0) || ((i as u32 + world.tick_count) & 1) == 0 {
                                    pick_clip(pack_format::ANIM_CLIP_FLINCH_HAND, pack_format::ANIM_CLIP_FLINCH_FRONT)
                                } else {
                                    pick_clip(pack_format::ANIM_CLIP_FLINCH_FRONT, pack_format::ANIM_CLIP_FLINCH_HAND)
                                };
                                avis.flinch_vis = if b.flinch_ticks > 0 { 22 } else { 15 };
                            } else {
                                avis.flinch_vis = avis.flinch_vis.saturating_sub(dt_ticks as u8);
                            }
                            // Rising toxic warning spore wisps while a Flood Carrier swells before detonation!
                            if carrier_swelling && (world.tick_count & 1) == 0 && d2 <= 36.0 * 36.0 {
                                let jx = (vfx_next_f() - 0.5) * 1.4;
                                let jy = (vfx_next_f() - 0.5) * 1.4;
                                push_soft_plume(
                                    [bpos[0] + jx * 0.14, bpos[1] + jy * 0.14, bpos[2] + 0.55],
                                    [jx * 0.5, jy * 0.5, 0.9 + vfx_next_f() * 0.7],
                                    0.12 + 0.08 * swell_u,
                                    0.024,
                                    0x0034_EC6Cu32,
                                    132,
                                    0.03,
                                    14,
                                );
                            }
                            // Green Flood spore/ichor impact spray when hitting Flood flesh (`hit_flash_ticks` rising)!
                            if is_flood && b.hit_flash_ticks > avis.last_hit_flash && b.shield <= 0.0 && d2 <= 32.0 * 32.0 {
                                let hit_z = if key_mid == 23 { 0.16 } else if key_mid == 22 { 0.52 } else { 0.56 };
                                let spray_n = if key_mid == 23 { 2 } else { 3 };
                                for _ in 0..spray_n {
                                    let jx = (vfx_next_f() - 0.5) * 1.9;
                                    let jy = (vfx_next_f() - 0.5) * 1.9;
                                    let jz = 0.45 + vfx_next_f() * 1.15;
                                    let col = if vfx_next_f() > 0.45 { 0x002A_D45Cu32 } else { 0x001E_9A40u32 };
                                    push_soft_plume(
                                        [bpos[0] + jx * 0.08, bpos[1] + jy * 0.08, bpos[2] + hit_z],
                                        [jx, jy, jz],
                                        if key_mid == 23 { 0.06 } else { 0.10 },
                                        0.018,
                                        col,
                                        124,
                                        0.10,
                                        16,
                                    );
                                }
                            }
                            avis.last_hit_flash = b.hit_flash_ticks;
                        }
                        if avis.blend_rem > 0 {
                            avis.blend_rem = avis.blend_rem.saturating_sub(dt_ticks as u8);
                        }
                        avis.prev_pos = bpos;
                        avis.prev_yaw = draw_yaw;
                        avis.last_tick = world.tick_count;
                    }

                    if carrier_swelling && has_clip(pack_format::ANIM_CLIP_MELEE_RIFLE) {
                        // Swelling Flood Carrier (proximity OR lethal-hit windup before detonation):
                        // hold `was_dead = false` so the huge 12-plume detonation cloud fires on the exact pop tick!
                        avis.was_dead = false;
                        (pack_format::ANIM_CLIP_MELEE_RIFLE, swell_u * clip_dur(pack_format::ANIM_CLIP_MELEE_RIFLE))
                    } else if b.health <= 0.0 {
                        if !avis.was_dead {
                            avis.was_dead = true;
                            // Green Flood spore death burst (12-plume toxic cloud on Carrier pop, crisp pop on Infection!)
                            if is_flood && d2 <= 44.0 * 44.0 {
                                let (burst_n, base_sz, grow_sz, burst_z, vel_sc, ttl) = if key_mid == 22 {
                                    (12usize, 0.26f32, 0.052f32, 0.50f32, 3.8f32, 28u8)
                                } else if key_mid == 23 {
                                    (3usize, 0.09f32, 0.024f32, 0.18f32, 1.9f32, 15u8)
                                } else {
                                    (5usize, 0.13f32, 0.026f32, 0.50f32, 2.2f32, 19u8)
                                };
                                for pi_f in 0..burst_n {
                                    let jx = (vfx_next_f() - 0.5) * vel_sc;
                                    let jy = (vfx_next_f() - 0.5) * vel_sc;
                                    let jz = 0.55 + vfx_next_f() * (vel_sc * 0.55);
                                    let col = if (pi_f & 1) == 0 { 0x0034_EC70u32 } else { 0x001C_963Eu32 };
                                    push_soft_plume(
                                        [bpos[0] + jx * 0.07, bpos[1] + jy * 0.07, bpos[2] + burst_z],
                                        [jx, jy, jz],
                                        base_sz,
                                        grow_sz,
                                        col,
                                        if key_mid == 22 { 172 } else { 132 },
                                        0.06,
                                        ttl,
                                    );
                                }
                            }
                            let variants = [
                                pack_format::ANIM_CLIP_DIE,
                                pack_format::ANIM_CLIP_DIE_GUT,
                                pack_format::ANIM_CLIP_DIE_HEAD,
                                pack_format::ANIM_CLIP_DIE_BACK,
                                pack_format::ANIM_CLIP_DIE_LEFT,
                            ];
                            let pick = variants[(world.tick_count.wrapping_add((i as u32) * 7) as usize) % variants.len()];
                            avis.death_clip = pick_clip(pick, pack_format::ANIM_CLIP_DIE);
                        }
                        if b.death_flying {
                            (
                                pick_clip(pack_format::ANIM_CLIP_AIRBORNE_DEAD, avis.death_clip),
                                b.anim_phase * 1.35,
                            )
                        } else {
                            (avis.death_clip, b.anim_phase)
                        }
                    } else if is_ai_rich {
                        // Full retail Halo CE Covenant, Marine & Flood state machine
                        let rising_from_feign = is_flood
                            && (world.ai[i].flood_resurrect_ticks > 0 || b.anim_clip == pack_format::ANIM_CLIP_RESURRECT)
                            && has_clip(pack_format::ANIM_CLIP_RESURRECT);
                        avis.was_dead = false;
                        if let Some((vi, seat)) = seated_info {
                            let v = &world.vehicles[vi];
                            let seat_clip = match (v.kind, seat) {
                                (halo_sim::vehicle::VehicleKind::Ghost, _) => {
                                    pick_clip(pack_format::ANIM_CLIP_SEAT_GHOST, pack_format::ANIM_CLIP_IDLE)
                                }
                                (halo_sim::vehicle::VehicleKind::Banshee, _) => {
                                    pick_clip(pack_format::ANIM_CLIP_SEAT_BANSHEE, pack_format::ANIM_CLIP_IDLE)
                                }
                                (halo_sim::vehicle::VehicleKind::Warthog | halo_sim::vehicle::VehicleKind::Scorpion, halo_sim::vehicle::SeatRole::Driver) => {
                                    pick_clip(pack_format::ANIM_CLIP_SEAT_WARTHOG, pack_format::ANIM_CLIP_IDLE)
                                }
                                (halo_sim::vehicle::VehicleKind::Warthog, halo_sim::vehicle::SeatRole::Gunner) => {
                                    pick_clip(pack_format::ANIM_CLIP_SEAT_GUNNER, pack_format::ANIM_CLIP_IDLE)
                                }
                                (halo_sim::vehicle::VehicleKind::Warthog, halo_sim::vehicle::SeatRole::Passenger) => {
                                    pick_clip(pack_format::ANIM_CLIP_SEAT_PASSENGER, pack_format::ANIM_CLIP_SEAT_WARTHOG)
                                }
                                _ => pack_format::ANIM_CLIP_IDLE,
                            };
                            (seat_clip, b.anim_phase)
                        } else if rising_from_feign {
                            // Authentic Halo CE Flood Combat resurrection (`stand unarmed resurrect-front`, clip 63)!
                            let u = if world.ai[i].flood_resurrect_ticks > 0 {
                                ((30u8.saturating_sub(world.ai[i].flood_resurrect_ticks.min(30))) as f32 / 30.0).clamp(0.0, 1.0)
                            } else {
                                (b.anim_phase / clip_dur(pack_format::ANIM_CLIP_RESURRECT).max(0.25)).clamp(0.0, 1.0)
                            };
                            (pack_format::ANIM_CLIP_RESURRECT, u * clip_dur(pack_format::ANIM_CLIP_RESURRECT))
                        } else if is_flood && (!b.on_ground || world.ai[i].flood_leap_ticks > 0) {
                            // Flood Combat ballistic leap (`LEAP_START -> LEAP_AIRBORNE -> LEAP_MELEE`) & Infection pounce!
                            if (b.melee_cooldown > 0
                                || b.anim_clip == pack_format::ANIM_CLIP_LEAP_MELEE
                                || b.anim_clip == pack_format::ANIM_CLIP_MELEE_AIRBORNE)
                                && (has_clip(pack_format::ANIM_CLIP_LEAP_MELEE) || has_clip(pack_format::ANIM_CLIP_MELEE_AIRBORNE))
                            {
                                let m_clip = pick_clip(pack_format::ANIM_CLIP_LEAP_MELEE, pack_format::ANIM_CLIP_MELEE_AIRBORNE);
                                let m_tot = (avis.melee_max.max(b.melee_cooldown).max(18)) as f32;
                                let u = ((m_tot - b.melee_cooldown as f32) / m_tot).clamp(0.0, 1.0);
                                (m_clip, u * clip_dur(m_clip))
                            } else if (b.anim_clip == pack_format::ANIM_CLIP_LEAP_START || avis.air_phase < 0.25)
                                && has_clip(pack_format::ANIM_CLIP_LEAP_START)
                            {
                                (pack_format::ANIM_CLIP_LEAP_START, avis.air_phase * 1.35)
                            } else {
                                (
                                    pick_clip(
                                        pack_format::ANIM_CLIP_LEAP_AIRBORNE,
                                        pick_clip(pack_format::ANIM_CLIP_AIRBORNE, pack_format::ANIM_CLIP_IDLE),
                                    ),
                                    avis.air_phase,
                                )
                            }
                        } else if avis.berserk_vis > 0 && has_clip(pack_format::ANIM_CLIP_BERSERK) {
                            // Elite iconic arms-out jaws-flared berserk roar / Flood Combat Elite surprise!
                            let u = ((36 - avis.berserk_vis) as f32 / 36.0).clamp(0.0, 1.0);
                            (pack_format::ANIM_CLIP_BERSERK, u * clip_dur(pack_format::ANIM_CLIP_BERSERK))
                        } else if avis.evade_vis > 0 && has_clip(avis.evade_clip) {
                            // Elite / Grunt / Jackal / Marine sideways combat roll or grenade dive (exact duration)!
                            let u = ((24 - avis.evade_vis) as f32 / 24.0).clamp(0.0, 1.0);
                            (avis.evade_clip, u * clip_dur(avis.evade_clip))
                        } else if b.melee_cooldown > 0 && has_clip(pack_format::ANIM_CLIP_MELEE_RIFLE) {
                            // Elite melee, Hunter shield bash, Flood Combat whip, Carrier swell/pop, Infection bite!
                            let m_tot = (avis.melee_max.max(b.melee_cooldown).max(20)) as f32;
                            let u = ((m_tot - b.melee_cooldown as f32) / m_tot).clamp(0.0, 1.0);
                            (pack_format::ANIM_CLIP_MELEE_RIFLE, u * clip_dur(pack_format::ANIM_CLIP_MELEE_RIFLE))
                        } else if avis.flinch_vis > 0 && has_clip(avis.flinch_clip) {
                            // Jackal hand-shot shield knockback (`h-ping front r-hand`) or Grunt/Elite/Marine/Flood hit stagger!
                            let total = if b.flinch_ticks > 0 { 22.0 } else { 15.0 };
                            let u = ((total - avis.flinch_vis as f32) / total).clamp(0.0, 1.0);
                            (avis.flinch_clip, u * clip_dur(avis.flinch_clip))
                        } else if avis.throw_vis > 0 && has_clip(pack_format::ANIM_CLIP_THROW_GRENADE) {
                            // Grunt / Elite / Marine grenade throw (`throw-grenade`, exact duration)!
                            let u = ((22 - avis.throw_vis) as f32 / 22.0).clamp(0.0, 1.0);
                            (pack_format::ANIM_CLIP_THROW_GRENADE, u * clip_dur(pack_format::ANIM_CLIP_THROW_GRENADE))
                        } else {
                            let (sy, cy) = psp_math::sin_cos_approx(draw_yaw);
                            let v_fwd = avis.smooth_vx * cy + avis.smooth_vy * sy;
                            let v_left = -avis.smooth_vx * sy + avis.smooth_vy * cy;
                            let spd = psp_math::sqrtf_approx(v_fwd * v_fwd + v_left * v_left);
                            let fleeing = world.ai[i].flee_ticks > 0;
                            let (base_clip, base_phase) = if !b.on_ground {
                                if is_flood {
                                    if avis.air_phase < 0.22 && has_clip(pack_format::ANIM_CLIP_LEAP_START) {
                                        (pack_format::ANIM_CLIP_LEAP_START, avis.air_phase * 1.4)
                                    } else {
                                        (
                                            pick_clip(
                                                pack_format::ANIM_CLIP_LEAP_AIRBORNE,
                                                pick_clip(pack_format::ANIM_CLIP_AIRBORNE, pack_format::ANIM_CLIP_IDLE),
                                            ),
                                            avis.air_phase,
                                        )
                                    }
                                } else {
                                    (pick_clip(pack_format::ANIM_CLIP_AIRBORNE, pack_format::ANIM_CLIP_IDLE), avis.air_phase)
                                }
                            } else if fleeing && spd > 0.25 && has_clip(pack_format::ANIM_CLIP_FLEE) {
                                // Grunt waving-arms panic sprint, Jackal shield-shattered flee & Marine retreat!
                                (pack_format::ANIM_CLIP_FLEE, avis.move_phase * 1.28)
                            } else if bcrouch {
                                if spd > 0.28 {
                                    let cc = if v_fwd.abs() >= v_left.abs() * 0.85 {
                                        if v_fwd >= 0.0 {
                                            pick_clip(pack_format::ANIM_CLIP_CROUCH_FRONT, pack_format::ANIM_CLIP_WALK)
                                        } else {
                                            pick_clip(pack_format::ANIM_CLIP_CROUCH_BACK, pack_format::ANIM_CLIP_CROUCH_FRONT)
                                        }
                                    } else if v_left >= 0.0 {
                                        pick_clip(pack_format::ANIM_CLIP_CROUCH_LEFT, pack_format::ANIM_CLIP_CROUCH_FRONT)
                                    } else {
                                        pick_clip(pack_format::ANIM_CLIP_CROUCH_RIGHT, pack_format::ANIM_CLIP_CROUCH_FRONT)
                                    };
                                    (cc, avis.move_phase * 1.05)
                                } else {
                                    (pick_clip(pack_format::ANIM_CLIP_CROUCH_IDLE, pack_format::ANIM_CLIP_IDLE), b.anim_phase)
                                }
                            } else if avis.land_ticks > 0 && spd < 1.25 {
                                if avis.land_hard && has_clip(pack_format::ANIM_CLIP_LAND_HARD) {
                                    let u = ((14 - avis.land_ticks) as f32 / 14.0).clamp(0.0, 1.0);
                                    (pack_format::ANIM_CLIP_LAND_HARD, u * clip_dur(pack_format::ANIM_CLIP_LAND_HARD))
                                } else if has_clip(pack_format::ANIM_CLIP_LAND_SOFT) {
                                    let u = ((8 - avis.land_ticks.min(8)) as f32 / 8.0).clamp(0.0, 1.0);
                                    (pack_format::ANIM_CLIP_LAND_SOFT, u * clip_dur(pack_format::ANIM_CLIP_LAND_SOFT))
                                } else {
                                    (pack_format::ANIM_CLIP_IDLE, b.anim_phase)
                                }
                            } else if spd > 0.28 {
                                let mc = if v_fwd.abs() >= v_left.abs() * 0.85 {
                                    if v_fwd >= 0.0 {
                                        pack_format::ANIM_CLIP_WALK
                                    } else {
                                        pick_clip(pack_format::ANIM_CLIP_MOVE_BACK, pack_format::ANIM_CLIP_WALK)
                                    }
                                } else if v_left >= 0.0 {
                                    pick_clip(pack_format::ANIM_CLIP_MOVE_LEFT, pack_format::ANIM_CLIP_WALK)
                                } else {
                                    pick_clip(pack_format::ANIM_CLIP_MOVE_RIGHT, pack_format::ANIM_CLIP_WALK)
                                };
                                (mc, avis.move_phase)
                            } else if avis.smooth_vyaw > 1.15 && has_clip(pack_format::ANIM_CLIP_TURN_LEFT) {
                                (pack_format::ANIM_CLIP_TURN_LEFT, b.anim_phase * 1.35)
                            } else if avis.smooth_vyaw < -1.15 && has_clip(pack_format::ANIM_CLIP_TURN_RIGHT) {
                                (pack_format::ANIM_CLIP_TURN_RIGHT, b.anim_phase * 1.35)
                            } else if b.fire_anim_ticks > 0 && has_clip(pack_format::ANIM_CLIP_FIRE) {
                                // Retail composed `fire-1` weapon recoil clip!
                                (pack_format::ANIM_CLIP_FIRE, ((1.0 - avis.fire_vis).clamp(0.0, 1.0)) * clip_dur(pack_format::ANIM_CLIP_FIRE))
                            } else {
                                (pack_format::ANIM_CLIP_IDLE, b.anim_phase)
                            };
                            // Upper-body reload or on-the-move firing recoil split (`actor_upper_mask`)
                            if b.reload_timer > 0 && avis.reload_max > 0 {
                                let want_rel = if is_marine {
                                    pick_clip(pack_format::ANIM_CLIP_RELOAD_RIFLE, pack_format::ANIM_CLIP_RELOAD_PISTOL)
                                } else {
                                    pack_format::ANIM_CLIP_RELOAD_PISTOL
                                };
                                if has_clip(want_rel) {
                                    let u = (1.0 - (b.reload_timer as f32 / avis.reload_max.max(1) as f32)).clamp(0.0, 1.0);
                                    upper_clip_opt = Some((want_rel, u * clip_dur(want_rel)));
                                }
                            } else if b.fire_anim_ticks > 0
                                && !fleeing
                                && base_clip != pack_format::ANIM_CLIP_FIRE
                                && has_clip(pack_format::ANIM_CLIP_FIRE)
                            {
                                // Layer retail `fire-1` upper-body recoil while Covenant/Marines walk or strafe!
                                upper_clip_opt = Some((
                                    pack_format::ANIM_CLIP_FIRE,
                                    ((1.0 - avis.fire_vis).clamp(0.0, 1.0)) * clip_dur(pack_format::ANIM_CLIP_FIRE),
                                ));
                            }
                            (base_clip, base_phase)
                        }
                    } else {
                        avis.was_dead = false;
                        if let Some((vi, seat)) = seated_info {
                            let v = &world.vehicles[vi];
                            let is_pistol_st = matches!(wkind_anim, 1 | 3 | 5);
                            let is_missile_st = wkind_anim == 6;
                            let seat_clip = match (v.kind, seat) {
                                (halo_sim::vehicle::VehicleKind::Ghost, _) => pack_format::ANIM_CLIP_SEAT_GHOST,
                                (halo_sim::vehicle::VehicleKind::Warthog, halo_sim::vehicle::SeatRole::Driver) => {
                                    pack_format::ANIM_CLIP_SEAT_WARTHOG
                                }
                                (halo_sim::vehicle::VehicleKind::Scorpion, halo_sim::vehicle::SeatRole::Driver) => {
                                    pick_clip(pack_format::ANIM_CLIP_SEAT_SCORPION, pack_format::ANIM_CLIP_SEAT_WARTHOG)
                                }
                                (halo_sim::vehicle::VehicleKind::Warthog, halo_sim::vehicle::SeatRole::Gunner) => {
                                    pack_format::ANIM_CLIP_SEAT_GUNNER
                                }
                                (halo_sim::vehicle::VehicleKind::Warthog, halo_sim::vehicle::SeatRole::Passenger) => {
                                    if is_pistol_st {
                                        pick_clip(pack_format::ANIM_CLIP_SEAT_PASSENGER_PISTOL, pack_format::ANIM_CLIP_SEAT_PASSENGER)
                                    } else if is_missile_st {
                                        pick_clip(pack_format::ANIM_CLIP_SEAT_PASSENGER_MISSILE, pack_format::ANIM_CLIP_SEAT_PASSENGER)
                                    } else {
                                        pick_clip(pack_format::ANIM_CLIP_SEAT_PASSENGER, pack_format::ANIM_CLIP_SEAT_WARTHOG)
                                    }
                                }
                                (halo_sim::vehicle::VehicleKind::Banshee, _) => {
                                    pick_clip(pack_format::ANIM_CLIP_SEAT_BANSHEE, pack_format::ANIM_CLIP_SEAT_GHOST)
                                }
                                _ => pack_format::ANIM_CLIP_IDLE,
                            };
                            (seat_clip, b.anim_phase)
                        } else {
                            let is_carrying_ball = world.mp_objective.is_carrying_ball(i);
                            let is_carrying_flag = world.mp_objective.is_carrying_flag(i).is_some();
                            let is_obj_carry = is_carrying_ball || is_carrying_flag;
                            let is_pistol_st = !is_obj_carry && matches!(wkind_anim, 1 | 3 | 5);
                            let is_missile_st = !is_obj_carry && wkind_anim == 6;
                            let (sy, cy) = psp_math::sin_cos_approx(draw_yaw);
                            let v_fwd = avis.smooth_vx * cy + avis.smooth_vy * sy;
                            let v_left = -avis.smooth_vx * sy + avis.smooth_vy * cy;
                            let spd = psp_math::sqrtf_approx(v_fwd * v_fwd + v_left * v_left);
                            let (base_clip, base_phase) = if !b.on_ground {
                                let air_c = if bcrouch {
                                    pick_clip(
                                        pack_format::ANIM_CLIP_CROUCH_AIRBORNE,
                                        pick_clip(pack_format::ANIM_CLIP_AIRBORNE, pack_format::ANIM_CLIP_IDLE),
                                    )
                                } else {
                                    pick_clip(pack_format::ANIM_CLIP_AIRBORNE, pack_format::ANIM_CLIP_IDLE)
                                };
                                (air_c, avis.air_phase)
                            } else if bcrouch {
                                if spd > 0.30 {
                                    let cc = if v_fwd.abs() >= v_left.abs() * 0.85 {
                                        if v_fwd >= 0.0 {
                                            pick_clip(pack_format::ANIM_CLIP_CROUCH_FRONT, pack_format::ANIM_CLIP_WALK)
                                        } else {
                                            pick_clip(pack_format::ANIM_CLIP_CROUCH_BACK, pack_format::ANIM_CLIP_WALK)
                                        }
                                    } else if v_left >= 0.0 {
                                        pick_clip(pack_format::ANIM_CLIP_CROUCH_LEFT, pack_format::ANIM_CLIP_WALK)
                                    } else {
                                        pick_clip(pack_format::ANIM_CLIP_CROUCH_RIGHT, pack_format::ANIM_CLIP_WALK)
                                    };
                                    (cc, avis.move_phase * 1.12)
                                } else {
                                    let ci = if is_pistol_st {
                                        pick_clip(pack_format::ANIM_CLIP_CROUCH_PISTOL_IDLE, pack_format::ANIM_CLIP_CROUCH_IDLE)
                                    } else if is_missile_st {
                                        pick_clip(pack_format::ANIM_CLIP_CROUCH_MISSILE_IDLE, pack_format::ANIM_CLIP_CROUCH_IDLE)
                                    } else {
                                        pick_clip(pack_format::ANIM_CLIP_CROUCH_IDLE, pack_format::ANIM_CLIP_IDLE)
                                    };
                                    (ci, b.anim_phase)
                                }
                            } else if avis.land_ticks > 0 && spd < 1.25 {
                                if avis.land_hard && has_clip(pack_format::ANIM_CLIP_LAND_HARD) {
                                    let u = ((14 - avis.land_ticks.min(14)) as f32 / 14.0).clamp(0.0, 1.0);
                                    (pack_format::ANIM_CLIP_LAND_HARD, u * clip_dur(pack_format::ANIM_CLIP_LAND_HARD))
                                } else if has_clip(pack_format::ANIM_CLIP_LAND_SOFT) {
                                    let u = ((8 - avis.land_ticks.min(8)) as f32 / 8.0).clamp(0.0, 1.0);
                                    (pack_format::ANIM_CLIP_LAND_SOFT, u * clip_dur(pack_format::ANIM_CLIP_LAND_SOFT))
                                } else {
                                    (pack_format::ANIM_CLIP_IDLE, b.anim_phase)
                                }
                            } else if spd > 0.30 {
                                let mc = if v_fwd.abs() >= v_left.abs() * 0.85 {
                                    if v_fwd >= 0.0 {
                                        if is_pistol_st {
                                            pick_clip(pack_format::ANIM_CLIP_PISTOL_MOVE, pack_format::ANIM_CLIP_WALK)
                                        } else if is_missile_st {
                                            pick_clip(pack_format::ANIM_CLIP_MISSILE_MOVE, pack_format::ANIM_CLIP_WALK)
                                        } else {
                                            pack_format::ANIM_CLIP_WALK
                                        }
                                    } else {
                                        pick_clip(pack_format::ANIM_CLIP_MOVE_BACK, pack_format::ANIM_CLIP_WALK)
                                    }
                                } else if v_left >= 0.0 {
                                    pick_clip(pack_format::ANIM_CLIP_MOVE_LEFT, pack_format::ANIM_CLIP_WALK)
                                } else {
                                    pick_clip(pack_format::ANIM_CLIP_MOVE_RIGHT, pack_format::ANIM_CLIP_WALK)
                                };
                                (mc, avis.move_phase)
                            } else if avis.smooth_vyaw > 1.15 && has_clip(pack_format::ANIM_CLIP_TURN_LEFT) {
                                (pack_format::ANIM_CLIP_TURN_LEFT, b.anim_phase * 1.35)
                            } else if avis.smooth_vyaw < -1.15 && has_clip(pack_format::ANIM_CLIP_TURN_RIGHT) {
                                (pack_format::ANIM_CLIP_TURN_RIGHT, b.anim_phase * 1.35)
                            } else {
                                let ic = if is_pistol_st {
                                    pick_clip(pack_format::ANIM_CLIP_PISTOL_IDLE, pack_format::ANIM_CLIP_IDLE)
                                } else if is_missile_st {
                                    pick_clip(pack_format::ANIM_CLIP_MISSILE_IDLE, pack_format::ANIM_CLIP_IDLE)
                                } else {
                                    pack_format::ANIM_CLIP_IDLE
                                };
                                (ic, b.anim_phase)
                            };

                            // Priority upper-body split (`UPPER_MASK`, nodes 3,6,7,9,10,12..18):
                            // 1. Real Bungie retail 3P melee (`stand rifle ar/f melee`, `stand pistol hp/b melee`)
                            // 2. Real Bungie retail 3P grenade throw (`stand rifle throw-grenade`)
                            // 3. Real Bungie retail 3P reload (`stand rifle/pistol/missile reload-1`)
                            // 4. Real Bungie retail 3P weapon ready/swap (`stand rifle ready`)
                            // 5. Pistol / Rocket stance preserved while strafing, backpedaling, jumping, turning, or crouch-moving!
                            if b.melee_cooldown > 0 {
                                let wkind_enum = if is_mp {
                                    b.weapons[(b.active_weapon as usize).min(1)].kind
                                } else {
                                    halo_sim::weapon_kind_from_sub(world.ai[i].weapon_kind)
                                };
                                let pref_melee = if is_carrying_ball {
                                    pack_format::ANIM_CLIP_MELEE_BALL
                                } else if is_carrying_flag {
                                    pack_format::ANIM_CLIP_MELEE_FLAG
                                } else {
                                    match wkind_enum {
                                        halo_sim::WeaponKind::RocketLauncher => pick_clip(
                                            pack_format::ANIM_CLIP_MELEE_MISSILE,
                                            pack_format::ANIM_CLIP_MELEE_RIFLE,
                                        ),
                                        halo_sim::WeaponKind::Shotgun => pick_clip(
                                            pack_format::ANIM_CLIP_MELEE_SHOTGUN,
                                            pack_format::ANIM_CLIP_MELEE_RIFLE,
                                        ),
                                        halo_sim::WeaponKind::SniperRifle => pick_clip(
                                            pack_format::ANIM_CLIP_MELEE_SNIPER,
                                            pack_format::ANIM_CLIP_MELEE_RIFLE,
                                        ),
                                        halo_sim::WeaponKind::PlasmaRifle => pick_clip(
                                            pack_format::ANIM_CLIP_MELEE_PLASMA_RIFLE,
                                            pack_format::ANIM_CLIP_MELEE_RIFLE,
                                        ),
                                        halo_sim::WeaponKind::PlasmaPistol => pick_clip(
                                            pack_format::ANIM_CLIP_MELEE_PLASMA_PISTOL,
                                            pack_format::ANIM_CLIP_MELEE_PISTOL,
                                        ),
                                        halo_sim::WeaponKind::Needler => pick_clip(
                                            pack_format::ANIM_CLIP_MELEE_NEEDLER,
                                            pack_format::ANIM_CLIP_MELEE_PISTOL,
                                        ),
                                        halo_sim::WeaponKind::Pistol => pack_format::ANIM_CLIP_MELEE_PISTOL,
                                        halo_sim::WeaponKind::AssaultRifle => pack_format::ANIM_CLIP_MELEE_RIFLE,
                                    }
                                };
                                if let Some(mclip) = anims.iter().find(|c| c.clip_kind == pref_melee) {
                                    let total_t = if is_obj_carry {
                                        halo_sim::FLAG_MELEE_COOLDOWN_TICKS as f32
                                    } else {
                                        halo_sim::weapon_melee_cooldown_ticks(wkind_enum) as f32
                                    };
                                    let u = ((total_t - b.melee_cooldown as f32) / total_t.max(1.0)).clamp(0.0, 1.0);
                                    let dur_s = ((mclip.frame_count.saturating_sub(1)) as f32)
                                        / (mclip.fps as f32).max(1.0);
                                    upper_clip_opt = Some((pref_melee, u * dur_s));
                                    cyborg_using_retail_melee = true;
                                }
                            } else if avis.throw_vis > 0 && has_clip(pack_format::ANIM_CLIP_THROW_GRENADE) {
                                let u = ((22 - avis.throw_vis.min(22)) as f32 / 22.0).clamp(0.0, 1.0);
                                upper_clip_opt = Some((
                                    pack_format::ANIM_CLIP_THROW_GRENADE,
                                    u * clip_dur(pack_format::ANIM_CLIP_THROW_GRENADE),
                                ));
                            } else if b.reload_timer > 0 && avis.reload_max > 0 {
                                let u = (1.0 - (b.reload_timer as f32 / avis.reload_max.max(1) as f32))
                                    .clamp(0.0, 1.0);
                                let want_rel = if is_missile_st {
                                    pack_format::ANIM_CLIP_RELOAD_MISSILE
                                } else if is_pistol_st {
                                    pack_format::ANIM_CLIP_RELOAD_PISTOL
                                } else {
                                    pack_format::ANIM_CLIP_RELOAD_RIFLE
                                };
                                if let Some(rclip) = anims.iter().find(|c| c.clip_kind == want_rel) {
                                    let dur_s = ((rclip.frame_count.saturating_sub(1)) as f32)
                                        / (rclip.fps as f32).max(1.0);
                                    upper_clip_opt = Some((want_rel, u * dur_s));
                                    cyborg_using_retail_reload = true;
                                } else {
                                    cyborg_reload_u = Some(u);
                                }
                            } else if avis.swap_vis > 0 && has_clip(pack_format::ANIM_CLIP_WEAPON_READY) {
                                if let Some(sclip) = anims.iter().find(|c| c.clip_kind == pack_format::ANIM_CLIP_WEAPON_READY) {
                                    let u = ((15 - avis.swap_vis) as f32 / 15.0).clamp(0.0, 1.0);
                                    let dur_s = ((sclip.frame_count.saturating_sub(1)) as f32)
                                        / (sclip.fps as f32).max(1.0);
                                    upper_clip_opt = Some((pack_format::ANIM_CLIP_WEAPON_READY, u * dur_s));
                                }
                            } else if bcrouch && spd > 0.30 {
                                if is_pistol_st && has_clip(pack_format::ANIM_CLIP_CROUCH_PISTOL_IDLE) {
                                    upper_clip_opt = Some((pack_format::ANIM_CLIP_CROUCH_PISTOL_IDLE, b.anim_phase));
                                } else if is_missile_st && has_clip(pack_format::ANIM_CLIP_CROUCH_MISSILE_IDLE) {
                                    upper_clip_opt = Some((pack_format::ANIM_CLIP_CROUCH_MISSILE_IDLE, b.anim_phase));
                                }
                            } else if !bcrouch
                                && matches!(
                                    base_clip,
                                    pack_format::ANIM_CLIP_MOVE_BACK
                                        | pack_format::ANIM_CLIP_MOVE_LEFT
                                        | pack_format::ANIM_CLIP_MOVE_RIGHT
                                        | pack_format::ANIM_CLIP_AIRBORNE
                                        | pack_format::ANIM_CLIP_TURN_LEFT
                                        | pack_format::ANIM_CLIP_TURN_RIGHT
                                )
                            {
                                if is_pistol_st && has_clip(pack_format::ANIM_CLIP_PISTOL_IDLE) {
                                    upper_clip_opt = Some((pack_format::ANIM_CLIP_PISTOL_IDLE, b.anim_phase));
                                } else if is_missile_st && has_clip(pack_format::ANIM_CLIP_MISSILE_IDLE) {
                                    upper_clip_opt = Some((pack_format::ANIM_CLIP_MISSILE_IDLE, b.anim_phase));
                                }
                            }
                            if avis.throw_vis == 0 && b.melee_cooldown == 0 && b.reload_timer == 0 && avis.fire_vis > 0.02 {
                                cyborg_fire_kick = avis.fire_vis;
                            }
                            (base_clip, base_phase)
                        }
                    }
                } else if b.health <= 0.0 {
                    if b.death_flying {
                        (pack_format::ANIM_CLIP_AIRBORNE_DEAD, b.anim_phase * 1.35)
                    } else {
                        (pack_format::ANIM_CLIP_DIE, b.anim_phase)
                    }
                } else if let Some((vi, seat)) = seated_info {
                    let v = &world.vehicles[vi];
                    let seat_clip = match (v.kind, seat) {
                        (halo_sim::vehicle::VehicleKind::Ghost, _) => pack_format::ANIM_CLIP_SEAT_GHOST,
                        (halo_sim::vehicle::VehicleKind::Warthog | halo_sim::vehicle::VehicleKind::Scorpion, halo_sim::vehicle::SeatRole::Driver) => {
                            pack_format::ANIM_CLIP_SEAT_WARTHOG
                        }
                        (halo_sim::vehicle::VehicleKind::Warthog, halo_sim::vehicle::SeatRole::Gunner) => {
                            pack_format::ANIM_CLIP_SEAT_GUNNER
                        }
                        _ => pack_format::ANIM_CLIP_IDLE,
                    };
                    (seat_clip, b.anim_phase)
                } else {
                    (b.anim_clip, b.anim_phase)
                };

                if rich_anim {
                    if draw_clip != avis.last_clip && avis.has_prev_local {
                        avis.blend_len = if b.health <= 0.0 { 3 } else if is_covenant || is_flood { 4 } else { 5 };
                        avis.blend_rem = avis.blend_len;
                    }
                    avis.last_clip = draw_clip;
                    cyborg_blending = avis.blend_rem > 0 && avis.has_prev_local && d2 <= 22.0 * 22.0;
                }

                let is_hog_passenger = matches!(
                    seated_info,
                    Some((vi, halo_sim::vehicle::SeatRole::Passenger))
                        if world.vehicles[vi].kind == halo_sim::vehicle::VehicleKind::Warthog
                );
                let is_unarmed_flood = key_mid == 22 || key_mid == 23;
                let wants_weapon = b.health > 0.0
                    && (seated_info.is_none() || is_hog_passenger)
                    && (b.active_camo_ticks == 0 || b.fire_anim_ticks > 0)
                    && d2 <= 58.0 * 58.0
                    && i != world.player_index
                    && key_mid != 12
                    && !is_unarmed_flood
                    && (is_mp || world.ai[i].enabled || key_mid == 5 || key_mid == 13 || key_mid == 17 || key_mid == 3 || key_mid == 4 || key_mid == 11 || key_mid == 20 || key_mid == 21);

                if key_mid == 11 {
                    (&mut *(&raw mut JACKAL_SHIELD_POSE))[i & 31].1 = false;
                }
                // Evaluate per-biped animated bone matrices using shared precomputed `bind_inv`!
                let mut hand_local = RigidPose::IDENTITY;
                let mut has_hand = false;
                let mut head_local = RigidPose::IDENTITY;
                if ncnt > 0 && !anims.is_empty() {
                    let clip = anims.iter().find(|c| c.clip_kind == draw_clip).unwrap_or(&anims[0]);
                    if anim_clip_poses(bytes, clip).is_some() {
                        let fcnt = clip.frame_count as usize;
                        let fps = (clip.fps as f32).max(1.0);
                        let raw_f = (draw_phase * fps).max(0.0);
                        let f0 = if fcnt <= 1 {
                            0
                        } else if clip.looping != 0 {
                            (raw_f as usize) % fcnt
                        } else {
                            (raw_f.min((fcnt - 1) as f32) as usize).min(fcnt - 1)
                        };
                        let mut anim_g = [RigidPose::IDENTITY; MAX_SKEL_NODES];
                        let gb = &mut run_bones[slot];
                        // Halo CE `antr` clips are already 30 Hz: nearby bipeds (`<=18 wu`) smoothly interpolate
                        // sub-frames, while distant LOD1 bipeds (`>18 wu`) quantize to 15 Hz + hit `BIPED_POSE_CACHE`!
                        let do_interp = !key_lod1 && d2 <= 18.0 * 18.0;
                        let quantize_15hz = !do_interp && key_lod1 && d2 > 18.0 * 18.0;
                        let eff_f0 = if quantize_15hz && fcnt > 4 { f0 & !1usize } else { f0 };
                        let has_cyborg_pitch = is_cyborg && b.health > 0.0 && (seated_info.is_none() || is_hog_passenger) && bpitch.abs() > 0.01;
                        let has_ai_pitch = is_ai_rich
                            && b.health > 0.0
                            && seated_info.is_none()
                            && avis.evade_vis == 0
                            && avis.berserk_vis == 0
                            && avis.flinch_vis == 0
                            && !carrier_swelling
                            && world.ai[i].flood_resurrect_ticks == 0
                            && !(is_flood && (!b.on_ground || world.ai[i].flood_leap_ticks > 0))
                            && bpitch.abs() > 0.03;
                        let has_cyborg_melee = is_cyborg && b.health > 0.0 && seated_info.is_none() && b.melee_cooldown > 0 && !cyborg_using_retail_melee;
                        let has_cyborg_reload = is_cyborg && !has_cyborg_melee && !cyborg_using_retail_reload && cyborg_reload_u.is_some();
                        let has_cyborg_recoil = is_cyborg && !has_cyborg_melee && !cyborg_using_retail_melee && !has_cyborg_reload && !cyborg_using_retail_reload && cyborg_fire_kick > 0.02;
                        let has_cyborg_flinch = is_cyborg && b.health > 0.0 && seated_info.is_none() && flinch.abs() > 0.01;
                        let has_cyborg_seat_pose = is_cyborg && b.health > 0.0 && seated_info.is_some();
                        let melee_vis = &mut (&mut *(&raw mut BIPED_MELEE_VIS))[i & 63];
                        let smooth_melee_cd = if has_cyborg_melee {
                            if b.melee_cooldown != melee_vis.0 {
                                melee_vis.0 = b.melee_cooldown;
                                melee_vis.1 = b.melee_cooldown as f32;
                            } else {
                                // Smooth 30 FPS glide between 15 Hz online snapshots without mutating sim state!
                                melee_vis.1 = (melee_vis.1 - 0.5).max((b.melee_cooldown as f32) - 1.0).max(0.0);
                            }
                            melee_vis.1
                        } else {
                            *melee_vis = (0, 0.0);
                            0.0
                        };
                        let cache_eligible = !do_interp
                            && !has_cyborg_pitch
                            && !has_ai_pitch
                            && !has_cyborg_melee
                            && !has_cyborg_reload
                            && !has_cyborg_recoil
                            && !has_cyborg_flinch
                            && !has_cyborg_seat_pose
                            && upper_clip_opt.is_none()
                            && !cyborg_blending
                            && key_mid != 11;
                        let cache_key: u64 = if cache_eligible {
                            1u64
                                | ((key_mid as u64) << 1)
                                | ((draw_clip as u64) << 9)
                                | ((eff_f0 as u64) << 17)
                                | ((key_lod1 as u64) << 33)
                                | ((wants_weapon as u64) << 34)
                                | ((ncnt as u64) << 35)
                        } else {
                            0
                        };
                        let pcache = &mut (&mut *(&raw mut BIPED_POSE_CACHE))[i & 31];
                        if cache_eligible && pcache.key == cache_key && pcache.used_bones == used_bones {
                            *gb = pcache.bones;
                            hand_local = pcache.hand_local;
                            has_hand = pcache.has_hand;
                            head_local = pcache.head_local;
                        } else {
                            let mut cur_local = [RigidPose::IDENTITY; MAX_SKEL_NODES];
                            sample_clip_local_poses(
                                bytes,
                                clip,
                                draw_phase,
                                ncnt,
                                do_interp,
                                quantize_15hz,
                                &bind_l,
                                &mut cur_local,
                                0,
                            );
                            if let Some((uclip_id, u_phase)) = upper_clip_opt {
                                if let Some(uclip) = anims.iter().find(|c| c.clip_kind == uclip_id) {
                                    sample_clip_local_poses(
                                        bytes,
                                        uclip,
                                        u_phase,
                                        ncnt,
                                        do_interp,
                                        quantize_15hz,
                                        &bind_l,
                                        &mut cur_local,
                                        actor_upper_mask,
                                    );
                                }
                            }
                            if rich_anim {
                                let blend_n = ncnt.min(MAX_SKEL_NODES);
                                if cyborg_blending {
                                    let alpha = (1.0 - (avis.blend_rem as f32) / ((avis.blend_len as f32) + 1.0))
                                        .clamp(0.15, 0.90);
                                    for n in 0..blend_n {
                                        let pl = avis.prev_local[n];
                                        let cl = cur_local[n];
                                        cur_local[n] = RigidPose {
                                            rot: q_nlerp(pl.rot, cl.rot, alpha),
                                            pos: [
                                                pl.pos[0] + (cl.pos[0] - pl.pos[0]) * alpha,
                                                pl.pos[1] + (cl.pos[1] - pl.pos[1]) * alpha,
                                                pl.pos[2] + (cl.pos[2] - pl.pos[2]) * alpha,
                                            ],
                                        };
                                    }
                                }
                                for n in 0..blend_n {
                                    avis.prev_local[n] = cur_local[n];
                                }
                                avis.has_prev_local = true;
                            }
                            for n in 0..ncnt {
                                let bn = &nodes[n];
                                let al = cur_local[n];
                                anim_g[n] = if bn.parent >= 0 && (bn.parent as usize) < n {
                                    pose_mul(anim_g[bn.parent as usize], al)
                                } else {
                                    al
                                };
                                if ((used_bones >> n) & 1) != 0 {
                                    let delta = pose_mul(anim_g[n], bind_inv[n]);
                                    gb[n] = delta_to_ge_bone_matrix_inv(delta, m.center, m.scale, inv_m_scale);
                                }
                            }
                            // Authentic 3P melee swing, reload motion, weapon firing recoil, upper-body hit flinch,
                            // vehicle steering/turret pitch & vertical aim pitch for Spartans (`characters\cyborg\cyborg`, 19 nodes):
                            if has_cyborg_melee
                                || has_cyborg_reload
                                || has_cyborg_recoil
                                || has_cyborg_flinch
                                || has_cyborg_seat_pose
                                || has_cyborg_pitch
                            {
                                const UPPER_NODES: [usize; 11] = [6, 7, 9, 10, 12, 13, 14, 15, 16, 17, 18];
                                if has_cyborg_seat_pose {
                                    if let Some((vi, seat)) = seated_info {
                                        let v = overrides.and_then(|o| o.vehicle(vi)).unwrap_or(&world.vehicles[vi]);
                                        match (v.kind, seat) {
                                            (halo_sim::vehicle::VehicleKind::Warthog, halo_sim::vehicle::SeatRole::Driver) => {
                                                // Turn steering arms + slight torso lean into Warthog turns!
                                                let st = (v.steer_angle * 1.9).clamp(-1.0, 1.0);
                                                rotate_nodes_around_pivot(&mut anim_g, &UPPER_NODES, 6, q_from_axis_x(st * 0.14));
                                                rotate_nodes_around_pivot(&mut anim_g, &[10, 14, 16, 18], 10, q_from_axis_z(st * 0.24));
                                                rotate_nodes_around_pivot(&mut anim_g, &[7, 13, 15, 17], 7, q_from_axis_z(st * 0.24));
                                            }
                                            (halo_sim::vehicle::VehicleKind::Warthog, halo_sim::vehicle::SeatRole::Gunner) => {
                                                // Lean Warthog LAAG turret gunner upper body smoothly with turret pitch!
                                                let tp = v.turret_pitch.clamp(-0.45, 0.55);
                                                rotate_nodes_around_pivot(&mut anim_g, &UPPER_NODES, 6, q_from_axis_y(-tp * 0.65));
                                                rotate_nodes_around_pivot(&mut anim_g, &[12], 9, q_from_axis_y(-tp * 0.30));
                                            }
                                            (halo_sim::vehicle::VehicleKind::Ghost, _) => {
                                                // Bank Ghost pilot torso into strafes/turns!
                                                let st = (v.steer_angle * 1.9).clamp(-1.0, 1.0);
                                                rotate_nodes_around_pivot(&mut anim_g, &UPPER_NODES, 6, q_from_axis_x(st * 0.22));
                                            }
                                            _ => {}
                                        }
                                    }
                                }
                                if has_cyborg_flinch {
                                    // Boots stay firmly planted on floor while torso & head jolt back on bullet impact!
                                    rotate_nodes_around_pivot(&mut anim_g, &UPPER_NODES, 6, q_from_axis_y(flinch * 1.15));
                                    rotate_nodes_around_pivot(&mut anim_g, &[12], 9, q_from_axis_y(flinch * 0.65));
                                }
                                if has_cyborg_reload {
                                    let u = cyborg_reload_u.unwrap_or(0.0);
                                    let env = if u < 0.14 {
                                        u / 0.14
                                    } else if u > 0.86 {
                                        (1.0 - u) / 0.14
                                    } else {
                                        1.0
                                    };
                                    // Subtle torso dip + weapon cant across chest
                                    let q_rtorso = q_from_axis_y(0.10 * env);
                                    rotate_nodes_around_pivot(&mut anim_g, &UPPER_NODES, 6, q_rtorso);
                                    rotate_nodes_around_pivot(&mut anim_g, &[12], 9, q_from_axis_y(0.14 * env));
                                    let q_rarm = q_mul(
                                        q_from_axis_z(0.28 * env),
                                        q_mul(q_from_axis_y(0.18 * env), q_from_axis_x(-0.34 * env)),
                                    );
                                    rotate_nodes_around_pivot(&mut anim_g, &[10, 14, 16, 18], 10, q_rarm);
                                    // Left hand reaches down to hip pouch (0.18..0.52), seats magazine (0.52..0.78), bolt rack (0.78..0.92)
                                    let reach = if u < 0.18 {
                                        0.0
                                    } else if u < 0.44 {
                                        (u - 0.18) / 0.26
                                    } else if u < 0.74 {
                                        1.0 - (u - 0.44) / 0.30
                                    } else {
                                        0.0
                                    };
                                    let rack = if u >= 0.74 && u < 0.90 {
                                        let r = (u - 0.74) / 0.16;
                                        if r < 0.5 { r * 2.0 } else { (1.0 - r) * 2.0 }
                                    } else {
                                        0.0
                                    };
                                    let q_larm = q_mul(
                                        q_from_axis_z(-0.22 * reach + 0.18 * rack),
                                        q_from_axis_y(0.62 * reach - 0.12 * rack),
                                    );
                                    rotate_nodes_around_pivot(&mut anim_g, &[7, 13, 15, 17], 7, q_larm);
                                }
                                if has_cyborg_recoil {
                                    let kick_scale = match wkind_anim {
                                        6 | 7 => 0.28f32, // Rocket Launcher / Shotgun heavy kick
                                        4 => 0.22f32,     // Sniper Rifle crisp kick
                                        1 => 0.18f32,     // M6D Pistol snappy kick
                                        _ => 0.09f32,     // AR / PR / PP / Needler rhythmic burst kick
                                    };
                                    let k = cyborg_fire_kick * kick_scale;
                                    rotate_nodes_around_pivot(&mut anim_g, &UPPER_NODES, 6, q_from_axis_y(-k * 0.35));
                                    rotate_nodes_around_pivot(&mut anim_g, &[10, 14, 16, 18], 10, q_from_axis_y(-k));
                                    rotate_nodes_around_pivot(&mut anim_g, &[7, 13, 15, 17], 7, q_from_axis_y(-k * 0.65));
                                }
                                if has_cyborg_melee {
                                    let is_flag_melee = world.mp_objective.is_carrying_objective_weapon(i);
                                    let wkind_enum = if is_mp {
                                        b.weapons[(b.active_weapon as usize).min(1)].kind
                                    } else {
                                        halo_sim::weapon_kind_from_sub(world.ai[i].weapon_kind)
                                    };
                                    let wkind = wkind_enum as u8;
                                    let total_ticks = if is_flag_melee {
                                        halo_sim::FLAG_MELEE_COOLDOWN_TICKS as f32
                                    } else {
                                        halo_sim::weapon_melee_cooldown_ticks(wkind_enum) as f32
                                    };
                                    let hit_delay = if is_flag_melee {
                                        halo_sim::FLAG_MELEE_HIT_DELAY_TICKS as f32
                                    } else {
                                        halo_sim::weapon_melee_hit_delay_ticks(wkind_enum) as f32
                                    };
                                    let u = ((total_ticks - smooth_melee_cd) / total_ticks).clamp(0.0, 1.0);
                                    let peak = (hit_delay / total_ticks).clamp(0.08, 0.45);
                                    let wind_end = peak * 0.45;
                                    let (wind, strike) = if u < wind_end {
                                        let s = u / wind_end;
                                        (s * (2.0 - s), 0.0f32)
                                    } else if u < peak {
                                        let s = (u - wind_end) / (peak - wind_end);
                                        (1.0 - s, s * s * (3.0 - 2.0 * s))
                                    } else {
                                        let rem = (1.0 - (u - peak) / (1.0 - peak)).clamp(0.0, 1.0);
                                        (0.0f32, rem * rem)
                                    };
                                    let one_handed = !is_flag_melee && matches!(wkind, 1 | 3 | 7);

                                    // 1. Upper torso twist & forward lunge around `spine1` (node 6), head counter-tracks target!
                                    let torso_yaw = if is_flag_melee {
                                        -0.52 * wind + 0.78 * strike
                                    } else {
                                        -0.40 * wind + 0.62 * strike
                                    };
                                    let torso_lean = if is_flag_melee {
                                        -0.14 * wind + 0.36 * strike
                                    } else {
                                        -0.10 * wind + 0.26 * strike
                                    };
                                    let q_mtorso = q_mul(q_from_axis_z(torso_yaw), q_from_axis_y(torso_lean));
                                    rotate_nodes_around_pivot(&mut anim_g, &UPPER_NODES, 6, q_mtorso);
                                    let q_mhead = q_mul(
                                        q_from_axis_z(-torso_yaw * 0.68),
                                        q_from_axis_y(-torso_lean * 0.55),
                                    );
                                    rotate_nodes_around_pivot(&mut anim_g, &[12], 9, q_mhead);

                                    // 2. Right shoulder/arm/hand swing (carries the held 3P weapon via `hand_local` on node 18!)
                                    let r_yaw = if is_flag_melee {
                                        -0.45 * wind + 0.65 * strike
                                    } else if one_handed {
                                        -0.52 * wind + 0.78 * strike
                                    } else {
                                        -0.35 * wind + 0.55 * strike
                                    };
                                    let r_pitch = if is_flag_melee {
                                        -0.55 * wind + 0.58 * strike
                                    } else {
                                        -0.22 * wind + 0.18 * strike
                                    };
                                    let r_roll = if is_flag_melee {
                                        0.15 * wind - 0.35 * strike
                                    } else {
                                        0.28 * wind - 0.65 * strike
                                    };
                                    let q_rarm = q_mul(
                                        q_from_axis_z(r_yaw),
                                        q_mul(q_from_axis_y(r_pitch), q_from_axis_x(r_roll)),
                                    );
                                    rotate_nodes_around_pivot(&mut anim_g, &[10, 14, 16, 18], 10, q_rarm);

                                    // 3. Forearm & weapon whip snap around right elbow (node 16)
                                    let re_yaw = -0.25 * wind + 0.42 * strike;
                                    let re_pitch = if is_flag_melee {
                                        -0.30 * wind + 0.35 * strike
                                    } else {
                                        -0.12 * wind + 0.14 * strike
                                    };
                                    let q_relbow = q_mul(q_from_axis_z(re_yaw), q_from_axis_y(re_pitch));
                                    rotate_nodes_around_pivot(&mut anim_g, &[16, 18], 16, q_relbow);

                                    // 4. Left arm brace (2-handed rifle/flag) or counter-balance (1-handed pistol whip)
                                    let (l_yaw, l_pitch) = if one_handed {
                                        (0.20 * wind - 0.32 * strike, 0.08 * strike)
                                    } else if is_flag_melee {
                                        (-0.28 * wind + 0.46 * strike, -0.45 * wind + 0.48 * strike)
                                    } else {
                                        (-0.26 * wind + 0.40 * strike, -0.14 * wind + 0.16 * strike)
                                    };
                                    let q_larm = q_mul(q_from_axis_z(l_yaw), q_from_axis_y(l_pitch));
                                    rotate_nodes_around_pivot(&mut anim_g, &[7, 13, 15, 17], 7, q_larm);
                                }
                                if has_cyborg_pitch {
                                    let aim_p = bpitch.clamp(-1.15, 1.15);
                                    let q_torso = q_from_axis_y(-aim_p * 0.72);
                                    rotate_nodes_around_pivot(&mut anim_g, &UPPER_NODES, 6, q_torso);
                                    let q_head = q_from_axis_y(-aim_p * 0.28);
                                    rotate_nodes_around_pivot(&mut anim_g, &[12], 9, q_head);
                                }
                                for &un in &UPPER_NODES {
                                    let delta = pose_mul(anim_g[un], bind_inv[un]);
                                    gb[un] = delta_to_ge_bone_matrix_inv(delta, m.center, m.scale, inv_m_scale);
                                }
                            } else if has_ai_pitch {
                                // Authentic Halo CE vertical aim pitch for Covenant & Marines (e.g. shooting UP at Chief on the fort!)
                                let aim_p = bpitch.clamp(-0.95, 0.95);
                                let q_torso = q_from_axis_y(-aim_p * 0.68);
                                let q_head = q_from_axis_y(-aim_p * 0.28);
                                match ncnt {
                                    17 => {
                                        const U_GRUNT: [usize; 9] = [6, 7, 9, 10, 12, 13, 14, 15, 16];
                                        rotate_nodes_around_pivot(&mut anim_g, &U_GRUNT, 6, q_torso);
                                        rotate_nodes_around_pivot(&mut anim_g, &[12], 9, q_head);
                                        for &un in &U_GRUNT {
                                            if ((used_bones >> un) & 1) != 0 {
                                                let delta = pose_mul(anim_g[un], bind_inv[un]);
                                                gb[un] = delta_to_ge_bone_matrix_inv(delta, m.center, m.scale, inv_m_scale);
                                            }
                                        }
                                    }
                                    20 => {
                                        const U_MARINE: [usize; 12] = [6, 7, 9, 10, 12, 13, 14, 15, 16, 17, 18, 19];
                                        rotate_nodes_around_pivot(&mut anim_g, &U_MARINE, 6, q_torso);
                                        rotate_nodes_around_pivot(&mut anim_g, &[12, 16], 9, q_head);
                                        for &un in &U_MARINE {
                                            if ((used_bones >> un) & 1) != 0 {
                                                let delta = pose_mul(anim_g[un], bind_inv[un]);
                                                gb[un] = delta_to_ge_bone_matrix_inv(delta, m.center, m.scale, inv_m_scale);
                                            }
                                        }
                                    }
                                    26 => {
                                        const U_ELITE: [usize; 16] = [6, 7, 9, 10, 13, 14, 16, 17, 18, 19, 20, 21, 22, 23, 24, 25];
                                        rotate_nodes_around_pivot(&mut anim_g, &U_ELITE, 6, q_torso);
                                        rotate_nodes_around_pivot(&mut anim_g, &[17, 22, 23, 24, 25], 14, q_head);
                                        for &un in &U_ELITE {
                                            if ((used_bones >> un) & 1) != 0 {
                                                let delta = pose_mul(anim_g[un], bind_inv[un]);
                                                gb[un] = delta_to_ge_bone_matrix_inv(delta, m.center, m.scale, inv_m_scale);
                                            }
                                        }
                                    }
                                    27 => {
                                        const U_JACKAL: [usize; 14] = [9, 10, 12, 13, 15, 17, 19, 20, 21, 22, 23, 24, 25, 26];
                                        rotate_nodes_around_pivot(&mut anim_g, &U_JACKAL, 9, q_torso);
                                        rotate_nodes_around_pivot(&mut anim_g, &[15, 21, 22], 12, q_head);
                                        for &un in &U_JACKAL {
                                            if ((used_bones >> un) & 1) != 0 {
                                                let delta = pose_mul(anim_g[un], bind_inv[un]);
                                                gb[un] = delta_to_ge_bone_matrix_inv(delta, m.center, m.scale, inv_m_scale);
                                            }
                                        }
                                    }
                                    30 => {
                                        const U_HUNTER: [usize; 19] = [
                                            3, 6, 7, 9, 10, 12, 13, 14, 15, 16, 17, 18, 19, 21, 23, 24, 26, 28, 29,
                                        ];
                                        rotate_nodes_around_pivot(&mut anim_g, &U_HUNTER, 6, q_torso);
                                        rotate_nodes_around_pivot(&mut anim_g, &[12, 19], 9, q_head);
                                        for &un in &U_HUNTER {
                                            if ((used_bones >> un) & 1) != 0 {
                                                let delta = pose_mul(anim_g[un], bind_inv[un]);
                                                gb[un] = delta_to_ge_bone_matrix_inv(delta, m.center, m.scale, inv_m_scale);
                                            }
                                        }
                                    }
                                    38 => {
                                        const U_FLOOD_HUMAN: [usize; 30] = [
                                            6, 7, 9, 10, 12, 13, 14, 15, 16, 17, 18, 19, 20, 21, 22, 23, 24, 25,
                                            26, 27, 28, 29, 30, 31, 32, 33, 34, 35, 36, 37,
                                        ];
                                        rotate_nodes_around_pivot(&mut anim_g, &U_FLOOD_HUMAN, 6, q_torso);
                                        rotate_nodes_around_pivot(&mut anim_g, &[15, 22], 9, q_head);
                                        for &un in &U_FLOOD_HUMAN {
                                            if ((used_bones >> un) & 1) != 0 {
                                                let delta = pose_mul(anim_g[un], bind_inv[un]);
                                                gb[un] = delta_to_ge_bone_matrix_inv(delta, m.center, m.scale, inv_m_scale);
                                            }
                                        }
                                    }
                                    40 => {
                                        const U_FLOOD_ELITE: [usize; 30] = [
                                            6, 7, 9, 10, 12, 13, 14, 16, 17, 19, 20, 21, 22, 23, 24, 25, 26, 27,
                                            28, 29, 30, 31, 32, 33, 34, 35, 36, 37, 38, 39,
                                        ];
                                        rotate_nodes_around_pivot(&mut anim_g, &U_FLOOD_ELITE, 6, q_torso);
                                        rotate_nodes_around_pivot(&mut anim_g, &[23], 17, q_head);
                                        for &un in &U_FLOOD_ELITE {
                                            if ((used_bones >> un) & 1) != 0 {
                                                let delta = pose_mul(anim_g[un], bind_inv[un]);
                                                gb[un] = delta_to_ge_bone_matrix_inv(delta, m.center, m.scale, inv_m_scale);
                                            }
                                        }
                                    }
                                    _ => {}
                                }
                            }
                            if key_mid == 11 && ncnt > 26 {
                                // Sync Jackal holographic gauntlet shield dome pos + rot directly to animated `frame shield` (node 26)!
                                let q_yaw = q_from_axis_z(draw_yaw);
                                let sp = q_rot(q_yaw, anim_g[26].pos);
                                (&mut *(&raw mut JACKAL_SHIELD_POSE))[i & 31] = (
                                    RigidPose {
                                        rot: q_mul(q_yaw, anim_g[26].rot),
                                        pos: [
                                            bpos[0] + sp[0],
                                            bpos[1] + sp[1],
                                            draw_z + sp[2] * crouch_z,
                                        ],
                                    },
                                    true,
                                );
                            }
                            if wants_weapon {
                                if let Some((hn, m_pose)) = biped_hand_marker(key_mid, ncnt) {
                                    if hn < ncnt {
                                        hand_local = pose_mul(anim_g[hn], m_pose);
                                        has_hand = (hand_local.pos[0].abs() + hand_local.pos[1].abs() + hand_local.pos[2].abs()) > 0.01;
                                    }
                                }
                            }
                            if ncnt > CYBORG_HEAD_NODE {
                                head_local = anim_g[CYBORG_HEAD_NODE];
                            }
                            if cache_eligible {
                                pcache.key = cache_key;
                                pcache.used_bones = used_bones;
                                pcache.bones = *gb;
                                pcache.hand_local = hand_local;
                                pcache.has_hand = has_hand;
                                pcache.head_local = head_local;
                            }
                        }
                    }
                } else {
                    for n in 0..ncnt {
                        run_bones[slot][n] = IDENT_PSP_MAT;
                    }
                }

                if custom_helmet > 0 {
                    let h_ext = crate::helmets::helmet_extent();
                    let hm = mw
                        .mul(&pose_to_mat4(head_local))
                        .mul(&Mat4::from_scale(Vec3::new(h_ext, h_ext, h_ext)));
                    run_meta[slot].head_mat = mat4_to_psp_m(hm);
                    run_bones[slot][CYBORG_HEAD_NODE] =
                        collapsed_head_bone_matrix(head_local.pos, m.center, inv_m_scale);
                }

                if wants_weapon && HELD_WEAPON_COUNT < 64 {
                    let wkind = if is_mp {
                        b.weapons[(b.active_weapon as usize).min(1)].kind as u8
                    } else {
                        world.ai[i].weapon_kind
                    };
                    let bip_rot = if flinch != 0.0 {
                        q_mul(q_from_axis_z(draw_yaw), q_from_axis_y(flinch))
                    } else {
                        q_from_axis_z(draw_yaw)
                    };
                    let (w_pos, w_rot) = if has_hand {
                        let rp = q_rot(bip_rot, hand_local.pos);
                        // Apply the exact same `crouch_z` (0.78) vertical scale as the biped mesh so
                        // crouching lowers the held weapon cleanly with the Spartan's hands!
                        ([bpos[0] + rp[0], bpos[1] + rp[1], draw_z + rp[2] * crouch_z], q_mul(bip_rot, hand_local.rot))
                    } else {
                        let foff = if key_mid == 4 { [0.16, -0.14, 0.28] } else { [0.22, -0.14, 0.44] };
                        let rp = q_rot(bip_rot, foff);
                        let p_rot = if ncnt == 19 { q_mul(bip_rot, q_from_axis_y(-bpitch * 0.72)) } else { bip_rot };
                        ([bpos[0] + rp[0], bpos[1] + rp[1], draw_z + rp[2] * crouch_z], p_rot)
                    };
                    let (sy_a, cy_a) = psp_math::sin_cos_approx(draw_yaw);
                    let (sp_a, cp_a) = psp_math::sin_cos_approx(bpitch);
                    let aim_dir = [cy_a * cp_a, sy_a * cp_a, sp_a];
                    let w_scale = if key_mid == 3 || key_mid == 21 { 1.25 } else if key_mid == 14 { 1.18 } else { 1.12 };
                    HELD_WEAPONS[HELD_WEAPON_COUNT] = HeldWeaponDraw {
                        weapon_kind: wkind,
                        fire_anim_ticks: b.fire_anim_ticks,
                        pos: w_pos,
                        rot: w_rot,
                        aim_dir,
                        scale: w_scale,
                    };
                    HELD_WEAPON_COUNT += 1;
                }

                if i < 32 {
                    crate::persist::mark_drawn(crate::persist::OBJ_BASE_BIPED + i, lod);
                }
                drawn_enemies += 1;
            }

            // Part-first draw loop: bind each texture ONCE for the entire squad run!
            // Defensive GE texture-state barrier (real PSP-3000 §1c): guarantee exact `32.0` UV scale,
            // Repeat wrap, TextureCoords, Modulate, and neutral white vertex color before every biped run
            // so no preceding vehicle shadow, env-map, or shield pass can ever wash Spartans flat/grey!
            sys::sceGuTexMapMode(TextureMapMode::TextureCoords, 0, 0);
            sys::sceGuTexFunc(TextureEffect::Modulate, TextureColorComponent::Rgba);
            sys::sceGuTexWrap(GuTexWrapMode::Repeat, GuTexWrapMode::Repeat);
            sys::sceGuTexScale(32.0, 32.0);
            sys::sceGuTexOffset(0.0, 0.0);
            sys::sceGuColor(0xFFFF_FFFF);
            // Flush Projection/View once, then submit each biped directly via `sceGuSetMatrix` + `sceGuDrawArray`
            // (eliminates VFPU GUM stack overhead on every single biped part!).
            sys::sceGumMatrixMode(MatrixMode::Model);
            sys::sceGumUpdateMatrix();
            let mut bip_lit_on = false;
            for part in parts {
                let is_add = part.preset >= SurfacePreset::Additive as u8;
                // Jackal baked `.mode` gauntlet shield (`characters\jackal\shaders\jackal shield`,
                // `preset = AlphaBlend`, bone `26` = `frame shield` on both LOD0 and LOD1):
                // hide completely when the Jackal's shield is broken (`shield <= 0`) or dead, and
                // render double-sided translucent energy while active!
                let is_jackal_shield_part = key_mid == 11
                    && part.preset == SurfacePreset::AlphaBlend as u8
                    && part.bone_count == 1
                    && part.bones[0] == 26;
                if is_jackal_shield_part && !any_jackal_shield {
                    continue;
                }
                let is_energy = is_add || is_jackal_shield_part;
                let has_normals = (part.flags & PART_FLAG_NORMALS) != 0;
                let want_lit = has_normals && !is_energy;
                if want_lit && !bip_lit_on {
                    set_world_model_material(m.model_id);
                    bip_lit_on = true;
                } else if !want_lit && bip_lit_on {
                    sys::sceGuDisable(GuState::Lighting);
                    sys::sceGuLightMode(LightMode::SingleColor);
                    bip_lit_on = false;
                }
                if is_jackal_shield_part {
                    sys::sceGuEnable(GuState::Blend);
                    sys::sceGuBlendFunc(BlendOp::Add, BlendFactor::SrcAlpha, BlendFactor::Fix, 0, 0x00FF_FFFF);
                    sys::sceGuDepthMask(1);
                    sys::sceGuDisable(GuState::CullFace);
                } else if is_add {
                    // Authentic Halo CE `schi` additive glowing armor LEDs (`light shield` / `light shield generator`):
                    // true One+One additive blend with Z-write off so dark background pixels are 100% invisible!
                    sys::sceGuEnable(GuState::Blend);
                    sys::sceGuBlendFunc(BlendOp::Add, BlendFactor::Fix, BlendFactor::Fix, 0x00FF_FFFF, 0x00FF_FFFF);
                    sys::sceGuDepthMask(1);
                    sys::sceGuEnable(GuState::CullFace);
                } else {
                    sys::sceGuDepthMask(0);
                    sys::sceGuBlendFunc(BlendOp::Add, BlendFactor::SrcAlpha, BlendFactor::OneMinusSrcAlpha, 0, 0);
                    sys::sceGuDisable(GuState::Blend);
                    sys::sceGuEnable(GuState::CullFace);
                }
                self.bind_texture(bytes, shared_texs, part.texture_index, key_clut, &mut bound_tex, tex_changes);

                let norm_flag = if has_normals { VertexType::NORMAL_8BIT } else { VertexType::empty() };
                if (part.flags & PART_FLAG_SKINNED) != 0 && !anims.is_empty() {
                    if let Some((vptr, vcnt)) = shared_skinned_part_ptr(bytes, part) {
                        let bc = (part.bone_count as usize).min(8);
                        let vlen = vcnt as i32;
                        let pt_tris = (vcnt / 3) as u32;
                        let vtype_bits = (shared_weights_vtype(part)
                            | VertexType::TEXTURE_16BIT
                            | VertexType::COLOR_5650
                            | norm_flag
                            | VertexType::VERTEX_16BIT
                            | VertexType::TRANSFORM_3D)
                            .bits();
                        let is_cyborg_visor_part = key_mid == 14
                            && part.bone_count == 1
                            && part.bones[0] == CYBORG_HEAD_NODE as u8;
                        for slot in 0..run_len {
                            let rm = run_meta[slot];
                            if (is_cyborg_visor_part && rm.helmet > 0)
                                || (is_jackal_shield_part && !rm.jackal_shield_up)
                                || (is_add && rm.camo_alpha > 0)
                            {
                                continue;
                            }
                            let tint_stock_visor = is_cyborg_visor_part && rm.helmet == 0 && rm.visor_color > 0;
                            if tint_stock_visor {
                                let vi = (rm.visor_color as usize) % pack_format::campaign::VISOR_COLOR_COUNT;
                                let env_abgr = pack_format::campaign::VISOR_COLOR_ABGR[vi];
                                sys::sceGuTexEnvColor(env_abgr);
                                sys::sceGuTexFunc(TextureEffect::Blend, TextureColorComponent::Rgba);
                            }
                            if rm.camo_alpha > 0 {
                                let ca = rm.camo_alpha as u32;
                                let inv = (255u32).saturating_sub(ca);
                                let c_fix = (ca << 16) | (ca << 8) | ca;
                                let inv_fix = (inv << 16) | (inv << 8) | inv;
                                sys::sceGuEnable(GuState::Blend);
                                sys::sceGuBlendFunc(BlendOp::Add, BlendFactor::Fix, BlendFactor::Fix, c_fix, inv_fix);
                                sys::sceGuDepthMask(1);
                            }
                            sys::sceGuSetMatrix(MatrixMode::Model, &run_mats[slot]);
                            let gb = &run_bones[slot];
                            for k in 0..bc {
                                let global_b = (part.bones[k] as usize).min(MAX_SKEL_NODES - 1);
                                sys::sceGuBoneMatrix(k as u32, &gb[global_b]);
                            }
                            sys::sceGuDrawArray(
                                GuPrimitive::Triangles,
                                VertexType::from_bits_truncate(vtype_bits),
                                vlen,
                                ptr::null_mut(),
                                vptr,
                            );
                            tris += pt_tris;
                            if tint_stock_visor {
                                sys::sceGuTexFunc(TextureEffect::Modulate, TextureColorComponent::Rgba);
                            }
                            if rm.camo_alpha > 0 {
                                sys::sceGuDepthMask(0);
                                sys::sceGuBlendFunc(BlendOp::Add, BlendFactor::SrcAlpha, BlendFactor::OneMinusSrcAlpha, 0, 0);
                                if !is_energy {
                                    sys::sceGuDisable(GuState::Blend);
                                }
                            }
                            // Only run legacy 2nd-pass additive dyn_tint on non-hardware-lit models!
                            // Hardware-lit models receive Light 2 & Light 3 natively in 1 pass!
                            if !want_lit && rm.camo_alpha == 0 && rm.allow_extra_pass && rm.dyn_tint != 0 && rm.shield_fx == 0 && !is_energy {
                                sys::sceGuEnable(GuState::Blend);
                                sys::sceGuBlendFunc(BlendOp::Add, BlendFactor::Fix, BlendFactor::Fix, rm.dyn_tint, 0x00FF_FFFF);
                                sys::sceGuDepthFunc(DepthFunc::Equal);
                                sys::sceGuDepthMask(1);
                                sys::sceGuDrawArray(
                                    GuPrimitive::Triangles,
                                    VertexType::from_bits_truncate(vtype_bits),
                                    vlen,
                                    ptr::null_mut(),
                                    vptr,
                                );
                                sys::sceGuDepthFunc(DepthFunc::GreaterOrEqual);
                                sys::sceGuDepthMask(0);
                                sys::sceGuBlendFunc(BlendOp::Add, BlendFactor::SrcAlpha, BlendFactor::OneMinusSrcAlpha, 0, 0);
                                sys::sceGuDisable(GuState::Blend);
                                tris += pt_tris;
                            }
                        }
                    }
                } else if let Some(verts) = model_part_lit_vertices(bytes, part) {
                    let vlen = verts.len() as i32;
                    let vptr = verts.as_ptr() as *const c_void;
                    let pt_tris = (verts.len() / 3) as u32;
                    for slot in 0..run_len {
                        if is_jackal_shield_part && !run_meta[slot].jackal_shield_up {
                            continue;
                        }
                        sys::sceGuSetMatrix(MatrixMode::Model, &run_mats[slot]);
                        sys::sceGuDrawArray(
                            GuPrimitive::Triangles,
                            VertexType::TEXTURE_16BIT
                                | VertexType::COLOR_5650
                                | VertexType::NORMAL_8BIT
                                | VertexType::VERTEX_16BIT
                                | VertexType::TRANSFORM_3D,
                            vlen,
                            ptr::null_mut(),
                            vptr,
                        );
                        tris += pt_tris;
                    }
                } else if let Some(verts) = model_part_vertices(bytes, part) {
                    let vlen = verts.len() as i32;
                    let vptr = verts.as_ptr() as *const c_void;
                    let pt_tris = (verts.len() / 3) as u32;
                    for slot in 0..run_len {
                        if is_jackal_shield_part && !run_meta[slot].jackal_shield_up {
                            continue;
                        }
                        sys::sceGuSetMatrix(MatrixMode::Model, &run_mats[slot]);
                        sys::sceGuDrawArray(
                            GuPrimitive::Triangles,
                            VertexType::TEXTURE_16BIT
                                | VertexType::COLOR_5650
                                | VertexType::VERTEX_16BIT
                                | VertexType::TRANSFORM_3D,
                            vlen,
                            ptr::null_mut(),
                            vptr,
                        );
                        tris += pt_tris;
                    }
                }
            }
            if bip_lit_on {
                sys::sceGuDisable(GuState::Lighting);
                sys::sceGuLightMode(LightMode::SingleColor);
            }
            sys::sceGuEnable(GuState::CullFace);
            sys::sceGuDepthMask(0);
            sys::sceGuBlendFunc(BlendOp::Add, BlendFactor::SrcAlpha, BlendFactor::OneMinusSrcAlpha, 0, 0);
            sys::sceGuDisable(GuState::Blend);

            if any_custom_armor {
                for slot in 0..run_len {
                    let rm = run_meta[slot];
                    tris += draw_body_armor(rm.armor, key_clut, &run_mats[slot], &run_bones[slot],
                        m.center, inv_m_scale, rm.camo_alpha, tex_changes);
                    if rm.helmet > 0 {
                        tris += crate::helmets::draw_piece(
                            rm.helmet,
                            key_clut,
                            rm.visor_color,
                            rm.armor,
                            &rm.head_mat,
                            rm.camo_alpha,
                            tex_changes,
                        );
                    }
                }
                bound_tex = u16::MAX;
            }

            // Batched Personal Energy Shield Plasma Shell pass (binds VRAM SHIELD_PLASMA ONCE per squad & uses 4x lighter LOD1 mesh!)
            if any_shield {
                ensure_shield_plasma_textures();
                let sh_parts = model_lod1_parts(bytes, m).unwrap_or(parts);
                let is_gold = key_mid == 14;
                let ptex = if is_gold {
                    shield_plasma_gold_ptr()
                } else {
                    shield_plasma_cyan_ptr()
                };
                sys::sceGuEnable(GuState::Texture2D);
                sys::sceGuDisable(GuState::Dither);
                sys::sceGuEnable(GuState::Blend);
                sys::sceGuBlendFunc(BlendOp::Add, BlendFactor::SrcAlpha, BlendFactor::Fix, 0, 0x00FF_FFFF);
                sys::sceGuTexFunc(TextureEffect::Replace, TextureColorComponent::Rgba);
                sys::sceGuTexMode(TexturePixelFormat::Psm4444, 0, 0, 1);
                sys::sceGuTexFilter(TextureFilter::Linear, TextureFilter::Linear);
                sys::sceGuTexWrap(GuTexWrapMode::Repeat, GuTexWrapMode::Repeat);
                sys::sceGuTexImage(MipmapLevel::None, 64, 64, 64, ptex);
                sys::sceGuDepthFunc(DepthFunc::GreaterOrEqual);
                sys::sceGuDepthMask(1);
                sys::sceGuDisable(GuState::CullFace);
                sys::sceGuSendCommandi(sys::GeCommand::FogColor, 0);
                bound_tex = u16::MAX - 1;
                *tex_changes += 1;

                let sh_scl = ScePspFVector3 { x: 1.048, y: 1.048, z: 1.032 };
                let os_scl = ScePspFVector3 { x: 1.064, y: 1.064, z: 1.046 };
                for slot in 0..run_len {
                    let rm = run_meta[slot];
                    if rm.shield_fx == 0 {
                        continue;
                    }
                    sys::sceGumLoadMatrix(&run_mats[slot]);
                    sys::sceGumScale(if rm.shield_fx == 4 { &os_scl } else { &sh_scl });
                    sys::sceGumUpdateMatrix();
                    let passes: usize = if rm.shield_fx == 4 || (rm.shield_fx >= 2 && rm.shield_near) { 2 } else { 1 };
                    let gb = &run_bones[slot];
                    for pass in 0..passes {
                        let u_off = if pass == 0 { (rm.shield_phase * 1.45) % 1.0 } else { 1.0 - (rm.shield_phase * 2.15) % 1.0 };
                        let v_off = if pass == 0 { (rm.shield_phase * 2.35) % 1.0 } else { (rm.shield_phase * 1.80 + 0.37) % 1.0 };
                        let t_sc = if pass == 0 { 88.0 } else { 128.0 };
                        sys::sceGuTexScale(t_sc, t_sc);
                        sys::sceGuTexOffset(u_off, v_off);
                        for part in sh_parts {
                            if part.preset >= SurfacePreset::Additive as u8 || (part.flags & PART_FLAG_SKINNED) == 0 {
                                continue;
                            }
                            if let Some((vptr, vcnt)) = shared_skinned_part_ptr(bytes, part) {
                                let bc = (part.bone_count as usize).min(8);
                                for k in 0..bc {
                                    let global_b = (part.bones[k] as usize).min(MAX_SKEL_NODES - 1);
                                    sys::sceGuBoneMatrix(k as u32, &gb[global_b]);
                                }
                                let sh_norm = if (part.flags & PART_FLAG_NORMALS) != 0 {
                                    VertexType::NORMAL_8BIT
                                } else {
                                    VertexType::empty()
                                };
                                sys::sceGuDrawArray(
                                    GuPrimitive::Triangles,
                                    shared_weights_vtype(part)
                                        | VertexType::TEXTURE_16BIT
                                        | VertexType::COLOR_5650
                                        | sh_norm
                                        | VertexType::VERTEX_16BIT
                                        | VertexType::TRANSFORM_3D,
                                    vcnt as i32,
                                    ptr::null_mut(),
                                    vptr,
                                );
                                tris += (vcnt / 3) as u32;
                            }
                        }
                    }
                }
                sys::sceGuEnable(GuState::Dither);
                sys::sceGuEnable(GuState::CullFace);
                sys::sceGuDepthMask(0);
                sys::sceGuTexFunc(TextureEffect::Modulate, TextureColorComponent::Rgba);
                sys::sceGuTexScale(32.0, 32.0);
                sys::sceGuTexOffset(0.0, 0.0);
                sys::sceGuBlendFunc(BlendOp::Add, BlendFactor::SrcAlpha, BlendFactor::OneMinusSrcAlpha, 0, 0);
                sys::sceGuDisable(GuState::Blend);
                sys::sceGuSendCommandi(sys::GeCommand::FogColor, (fog_abgr & 0x00FF_FFFF) as i32);
            }

            bi_cursor = run_end;
        }

        // V8 Batched Holographic Color-Shifting Jackal Energy Gauntlet Shields (cyan -> amber -> crimson + hit flare!)
        {
            let mut jackal_sh_cnt = 0usize;
            for &(i, d2, _) in &vis_bips[..vis_bip_cnt] {
                let b = &world.bipeds[i];
                if b.model_id == 11 && b.health > 0.0 && b.shield > 0.0 && d2 <= 36.0 * 36.0 {
                    jackal_sh_cnt += 1;
                }
            }
            if jackal_sh_cnt > 0 {
                // 8-segment curved holographic dome (24 verts per Jackal) batched in 1 single draw call!
                let verts = sys::sceGuGetMemory((jackal_sh_cnt * 24 * core::mem::size_of::<TexShadowVert>()) as i32)
                    as *mut TexShadowVert;
                if !verts.is_null() {
                    ensure_shield_plasma_textures();
                    sys::sceGuEnable(GuState::Texture2D);
                    sys::sceGuDisable(GuState::CullFace);
                    sys::sceGuDisable(GuState::Dither);
                    sys::sceGuEnable(GuState::Blend);
                    sys::sceGuBlendFunc(BlendOp::Add, BlendFactor::SrcAlpha, BlendFactor::Fix, 0, 0x00FF_FFFF);
                    sys::sceGuTexMode(TexturePixelFormat::Psm4444, 0, 0, 1);
                    sys::sceGuTexImage(MipmapLevel::None, 32, 32, 32, particle_glow_ptr());
                    sys::sceGuTexFlush();
                    sys::sceGuTexFunc(TextureEffect::Modulate, TextureColorComponent::Rgba);
                    sys::sceGuTexFilter(TextureFilter::Linear, TextureFilter::Linear);
                    sys::sceGuTexWrap(GuTexWrapMode::Clamp, GuTexWrapMode::Clamp);
                    sys::sceGuTexScale(1.0, 1.0);
                    sys::sceGuTexOffset(0.0, 0.0);
                    sys::sceGuDepthMask(1);
                    sys::sceGuSendCommandi(sys::GeCommand::FogColor, 0);
                    sys::sceGumMatrixMode(MatrixMode::Model);
                    sys::sceGumLoadIdentity();
                    bound_tex = u16::MAX - 1;
                    *tex_changes += 1;

                    const RING_COS: [f32; 8] = [1.0, 0.7071, 0.0, -0.7071, -1.0, -0.7071, 0.0, 0.7071];
                    const RING_SIN: [f32; 8] = [0.0, 0.7071, 1.0, 0.7071, 0.0, -0.7071, -1.0, -0.7071];
                    let mut wi = 0usize;
                    for &(i, d2, _) in &vis_bips[..vis_bip_cnt] {
                        let b = &world.bipeds[i];
                        if b.model_id != 11 || b.health <= 0.0 || b.shield <= 0.0 || d2 > 36.0 * 36.0 {
                            continue;
                        }
                        let frac = (b.shield / b.max_shield.max(1.0)).clamp(0.0, 1.0);
                        let (pw, _) = psp_math::sin_cos_approx((world.tick_count as f32) * 0.42 + (i as f32) * 1.1);
                        let (core_col, rim_col) = if b.hit_flash_ticks > 0 {
                            (0xFCFF_FFFFu32, 0xF0FF_E8B8u32)
                        } else if frac > 0.65 {
                            // Vivid Halo CE electric cyan-blue full shield
                            (0xC8FF_F49Cu32, 0xDCFF_B828u32)
                        } else if frac > 0.30 {
                            // Damaged electric amber-gold shield
                            (0xCC70_E2FFu32, 0xE018_8CFFu32)
                        } else {
                            // Critical flickering crimson-orange warning shield!
                            let flk = 0.72 + 0.28 * pw;
                            let a_c = ((215.0 * flk) as u32) << 24;
                            let a_r = ((235.0 * flk) as u32) << 24;
                            (a_c | 0x0048_78FFu32, a_r | 0x0018_2EFFu32)
                        };
                        let (sy, cy) = psp_math::sin_cos_approx(b.yaw);
                        let base_fwd = [cy, sy, 0.0f32];
                        let base_left = [-sy, cy, 0.0f32];
                        let (sh_pose, sh_valid) = (*(&raw const JACKAL_SHIELD_POSE))[i & 31];
                        let (cx, cy_p, cz, fwd, left, up_v) = if sh_valid {
                            // Anchored directly to live animated Jackal `frame shield` (node 26) pos + forearm tilt!
                            let b_up = q_rot(sh_pose.rot, [0.0, 0.0, 1.0]);
                            let b_fwd = q_rot(sh_pose.rot, [1.0, 0.0, 0.0]);
                            // Blend 45% live forearm pitch/roll with facing normal so the energy dome tilts organically
                            // during crouch/sprint/stagger while staying oriented toward incoming fire!
                            let fx = base_fwd[0] * 0.65 + b_fwd[0] * 0.35;
                            let fy = base_fwd[1] * 0.65 + b_fwd[1] * 0.35;
                            let fz = b_fwd[2] * 0.45;
                            let finv = psp_math::rsqrtf_approx((fx * fx + fy * fy + fz * fz).max(1e-4));
                            let f = [fx * finv, fy * finv, fz * finv];
                            let ux0 = b_up[0] * 0.45;
                            let uy0 = b_up[1] * 0.45;
                            let uz0 = 0.70 + b_up[2] * 0.35;
                            // Gram-Schmidt orthonormalize `(left, up)` perpendicular to `f`
                            let lx0 = uz0 * f[1] - uy0 * f[2];
                            let ly0 = ux0 * f[2] - uz0 * f[0];
                            let lz0 = uy0 * f[0] - ux0 * f[1];
                            let linv = psp_math::rsqrtf_approx((lx0 * lx0 + ly0 * ly0 + lz0 * lz0).max(1e-4));
                            let l = [lx0 * linv, ly0 * linv, lz0 * linv];
                            let u = [
                                f[1] * l[2] - f[2] * l[1],
                                f[2] * l[0] - f[0] * l[2],
                                f[0] * l[1] - f[1] * l[0],
                            ];
                            (
                                sh_pose.pos[0] + f[0] * 0.08,
                                sh_pose.pos[1] + f[1] * 0.08,
                                sh_pose.pos[2] + 0.04,
                                f,
                                l,
                                u,
                            )
                        } else {
                            let hz = if b.crouching { 0.27f32 } else { 0.36f32 };
                            (
                                b.pos[0] + base_fwd[0] * 0.30 + base_left[0] * 0.13,
                                b.pos[1] + base_fwd[1] * 0.30 + base_left[1] * 0.13,
                                b.pos[2] + hz,
                                base_fwd,
                                base_left,
                                [0.0f32, 0.0, 1.0],
                            )
                        };
                        let apex = TexShadowVert {
                            u: 0.5,
                            v: 0.5,
                            color: core_col,
                            x: cx + fwd[0] * 0.075,
                            y: cy_p + fwd[1] * 0.075,
                            z: cz + fwd[2] * 0.075,
                        };
                        let rw = 0.25f32;
                        let rh = 0.33f32;
                        for seg in 0..8usize {
                            let nseg = (seg + 1) & 7;
                            let c0 = RING_COS[seg];
                            let s0 = RING_SIN[seg];
                            let c1 = RING_COS[nseg];
                            let s1 = RING_SIN[nseg];
                            let v1 = TexShadowVert {
                                u: 0.5 + c0 * 0.44,
                                v: 0.5 + s0 * 0.44,
                                color: rim_col,
                                x: cx + left[0] * (c0 * rw) + up_v[0] * (s0 * rh),
                                y: cy_p + left[1] * (c0 * rw) + up_v[1] * (s0 * rh),
                                z: cz + left[2] * (c0 * rw) + up_v[2] * (s0 * rh),
                            };
                            let v2 = TexShadowVert {
                                u: 0.5 + c1 * 0.44,
                                v: 0.5 + s1 * 0.44,
                                color: rim_col,
                                x: cx + left[0] * (c1 * rw) + up_v[0] * (s1 * rh),
                                y: cy_p + left[1] * (c1 * rw) + up_v[1] * (s1 * rh),
                                z: cz + left[2] * (c1 * rw) + up_v[2] * (s1 * rh),
                            };
                            verts.add(wi).write(apex);
                            verts.add(wi + 1).write(v1);
                            verts.add(wi + 2).write(v2);
                            wi += 3;
                        }
                    }
                    if wi > 0 {
                        sys::sceGumDrawArray(
                            GuPrimitive::Triangles,
                            VertexType::TEXTURE_32BITF | VertexType::COLOR_8888 | VertexType::VERTEX_32BITF | VertexType::TRANSFORM_3D,
                            wi as i32,
                            ptr::null_mut(),
                            verts as *const c_void,
                        );
                        tris += (wi / 3) as u32;
                    }
                    sys::sceGuTexWrap(GuTexWrapMode::Repeat, GuTexWrapMode::Repeat);
                    sys::sceGuTexScale(32.0, 32.0);
                    sys::sceGuTexOffset(0.0, 0.0);
                    sys::sceGuDepthMask(0);
                    sys::sceGuBlendFunc(BlendOp::Add, BlendFactor::SrcAlpha, BlendFactor::OneMinusSrcAlpha, 0, 0);
                    sys::sceGuDisable(GuState::Blend);
                    sys::sceGuEnable(GuState::Dither);
                    sys::sceGuEnable(GuState::CullFace);
                    sys::sceGuSendCommandi(sys::GeCommand::FogColor, (fog_abgr & 0x00FF_FFFF) as i32);
                }
            }
        }

        // V4 Deferred single-state soft Gaussian alpha-textured ground contact shadow pass!
        {
            let mut shad_started = false;
            for &(i, d2, _) in &vis_bips[..vis_bip_cnt] {
                if d2 > 24.0 * 24.0 || world.bipeds[i].active_camo_ticks > 0 {
                    continue;
                }
                if !shad_started {
                    ensure_shield_plasma_textures();
                    sys::sceGuEnable(GuState::Texture2D);
                    sys::sceGuDisable(GuState::CullFace);
                    sys::sceGuEnable(GuState::Blend);
                    sys::sceGuBlendFunc(BlendOp::Add, BlendFactor::SrcAlpha, BlendFactor::OneMinusSrcAlpha, 0, 0);
                    sys::sceGuTexMode(TexturePixelFormat::Psm4444, 0, 0, 1);
                    sys::sceGuTexImage(MipmapLevel::None, 32, 32, 32, contact_shadow_ptr());
                    sys::sceGuTexFlush();
                    sys::sceGuTexFunc(TextureEffect::Modulate, TextureColorComponent::Rgba);
                    sys::sceGuTexFilter(TextureFilter::Linear, TextureFilter::Linear);
                    sys::sceGuTexWrap(GuTexWrapMode::Clamp, GuTexWrapMode::Clamp);
                    sys::sceGuTexScale(1.0, 1.0);
                    sys::sceGuTexOffset(0.0, 0.0);
                    sys::sceGuDepthMask(1);
                    sys::sceGumMatrixMode(MatrixMode::Model);
                    shad_started = true;
                }
                let b = &world.bipeds[i];
                sys::sceGumLoadIdentity();
                let spos = ScePspFVector3 { x: b.pos[0], y: b.pos[1], z: b.pos[2] };
                sys::sceGumTranslate(&spos);
                if b.model_id == 23 {
                    let s = ScePspFVector3 { x: 0.40, y: 0.40, z: 1.0 };
                    sys::sceGumScale(&s);
                } else if b.model_id == 22 {
                    let s = ScePspFVector3 { x: 1.25, y: 1.25, z: 1.0 };
                    sys::sceGumScale(&s);
                }
                sys::sceGumDrawArray(
                    GuPrimitive::Triangles,
                    VertexType::TEXTURE_32BITF | VertexType::COLOR_8888 | VertexType::VERTEX_32BITF | VertexType::TRANSFORM_3D,
                    SHADOW_QUAD.len() as i32,
                    ptr::null_mut(),
                    SHADOW_QUAD.as_ptr() as *const c_void,
                );
                tris += (SHADOW_QUAD.len() / 3) as u32;
            }
            if shad_started {
                sys::sceGuTexWrap(GuTexWrapMode::Repeat, GuTexWrapMode::Repeat);
                sys::sceGuTexScale(32.0, 32.0);
                sys::sceGuTexOffset(0.0, 0.0);
                sys::sceGuDepthMask(0);
                sys::sceGuDisable(GuState::Blend);
                sys::sceGuEnable(GuState::CullFace);
                bound_tex = u16::MAX - 1;
            }
        }

        // 1c. Oddball 3P / Floor Retail Skull (`weapons\ball\ball`, `ModelId::Oddball`) with GE lighting!
        if pack_format::campaign::MpMatchConfig::is_mp_mission(world.script_vm.mission_id)
            && world.mp_config.mode.is_oddball()
        {
            if let Some(bm) = ball_m {
                let ball = world.mp_objective.ball;
                let carried_by_local = ball.state == halo_net::play::objective::FLAG_CARRIED
                    && (ball.carrier as usize) == world.player_index;
                if !carried_by_local {
                    let mut bp = ball.pos;
                    let mut yaw = (world.tick_count as f32) * 0.065;
                    let mut pitch = 0.0f32;
                    let mut scl_v = 2.05f32;
                    if ball.state == halo_net::play::objective::FLAG_CARRIED
                        && (ball.carrier as usize) < halo_sim::MAX_BIPEDS
                    {
                        let cb = &world.bipeds[ball.carrier as usize];
                        let (sy, cy) = halo_sim::sim_sin_cos(cb.yaw);
                        let mut swing = 0.0f32;
                        if cb.melee_cooldown > 0 {
                            let elapsed = (halo_sim::FLAG_MELEE_COOLDOWN_TICKS as i32
                                - cb.melee_cooldown as i32)
                                .max(0) as f32;
                            swing = if elapsed <= 6.0 {
                                elapsed / 6.0
                            } else {
                                (1.0 - (elapsed - 6.0) / 18.0).clamp(0.0, 1.0)
                            };
                        }
                        let fwd_off = 0.34 + 0.38 * swing;
                        let right_off = 0.18 - 0.14 * swing;
                        bp = [
                            cb.pos[0] + cy * fwd_off + sy * right_off,
                            cb.pos[1] + sy * fwd_off - cy * right_off,
                            cb.pos[2] + 1.05 + 0.12 * swing,
                        ];
                        yaw = cb.yaw;
                        pitch = -0.35 * swing;
                        scl_v = 1.35;
                    } else {
                        let (bob, _) = halo_sim::sim_sin_cos((world.tick_count as f32) * 0.10);
                        bp[2] += 0.34 + 0.055 * bob;
                    }
                    let visible = frustum_planes
                        .iter()
                        .all(|p| p[0] * bp[0] + p[1] * bp[1] + p[2] * bp[2] + p[3] >= -0.6);
                    if visible {
                        sys::sceGumMatrixMode(MatrixMode::Model);
                        sys::sceGumLoadIdentity();
                        let pos = ScePspFVector3 { x: bp[0], y: bp[1], z: bp[2] };
                        sys::sceGumTranslate(&pos);
                        sys::sceGumRotateZ(yaw);
                        if pitch != 0.0 {
                            sys::sceGumRotateY(pitch);
                        }
                        let scl = ScePspFVector3 { x: scl_v, y: scl_v, z: scl_v };
                        sys::sceGumScale(&scl);
                        tris += self.draw_model(bm, &mut bound_tex, tex_changes);
                    }
                }
            }
        }

        // 2. Step 3.2 & 4.5: Projectiles in flight (Frag Grenade mesh + Bullets/Rockets/Needles + Halo CE Glowing Plasma)
        let mut bolt_cnt = 0usize;
        let mut plasma_orb_cnt = 0usize;
        let mut plasma_bolt_cnt = 0usize;
        for (pi, p) in world.projectiles.iter().enumerate() {
            if !p.active {
                continue;
            }
            let ppos = overrides
                .and_then(|o| o.proj_pos.get(pi).copied().flatten())
                .unwrap_or(p.pos);
            if p.kind == ProjectileKind::FragGrenade {
                if let Some(gm) = gren_m {
                    sys::sceGumMatrixMode(MatrixMode::Model);
                    sys::sceGumLoadIdentity();
                    let pos = ScePspFVector3 { x: ppos[0], y: ppos[1], z: ppos[2] + 0.015 };
                    sys::sceGumTranslate(&pos);
                    let scl = ScePspFVector3 { x: 2.35, y: 2.35, z: 2.35 };
                    sys::sceGumScale(&scl);
                    let v2 = p.vel[0] * p.vel[0] + p.vel[1] * p.vel[1] + p.vel[2] * p.vel[2];
                    if v2 > 0.16 {
                        let spin = (world.tick_count as f32) * 0.34;
                        sys::sceGumRotateZ(spin);
                        sys::sceGumRotateX(spin * 0.72);
                    } else {
                        // Settled on ground: rest cleanly without spinning in place
                        sys::sceGumRotateX(1.35);
                    }
                    tris += self.draw_model(gm, &mut bound_tex, tex_changes);
                } else {
                    unmodeled_projectiles += 1;
                    bolt_cnt += 1; // Fallback only if FragGrenade 3D mesh is absent from shared.hpak
                }
            } else if matches!(p.kind, ProjectileKind::PlasmaGrenade | ProjectileKind::OverchargedPlasma | ProjectileKind::FuelRod) {
                plasma_orb_cnt += 1;
            } else if p.kind == ProjectileKind::PlasmaBolt {
                plasma_bolt_cnt += 1;
            } else {
                bolt_cnt += 1;
            }
        }
        for vb in &world.visual_bolts {
            if !vb.active { continue; }
            if vb.kind == 2 {
                plasma_orb_cnt += 1;
                plasma_bolt_cnt += 1;
            } else {
                plasma_bolt_cnt += 1;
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
                sys::sceGuSendCommandi(sys::GeCommand::FogColor, 0);
                sys::sceGuDepthMask(1);
                sys::sceGumMatrixMode(MatrixMode::Model);
                sys::sceGumLoadIdentity();
                let mut wi = 0usize;
                for (pi, p) in world.projectiles.iter().enumerate() {
                    if !p.active {
                        continue;
                    }
                    if matches!(
                        p.kind,
                        ProjectileKind::PlasmaGrenade
                            | ProjectileKind::OverchargedPlasma
                            | ProjectileKind::FuelRod
                            | ProjectileKind::PlasmaBolt
                    ) {
                        continue;
                    }
                    let ppos = overrides
                        .and_then(|o| o.proj_pos.get(pi).copied().flatten())
                        .unwrap_or(p.pos);
                    if p.kind == ProjectileKind::FragGrenade {
                        if gren_m.is_some() {
                            continue;
                        }
                        let w = 0.042f32;
                        let c = 0xCC70_8C70;
                        let rx = cam_right[0] * w;
                        let ry = cam_right[1] * w;
                        let rz = cam_right[2] * w;
                        let ux = cam_up[0] * w;
                        let uy = cam_up[1] * w;
                        let uz = cam_up[2] * w;
                        let (x, y, z) = (ppos[0], ppos[1], ppos[2]);
                        verts.add(wi).write(SimpleVert { color: c, x: x - rx - ux, y: y - ry - uy, z: z - rz - uz });
                        verts.add(wi + 1).write(SimpleVert { color: c, x: x + rx - ux, y: y + ry - uy, z: z + rz - uz });
                        verts.add(wi + 2).write(SimpleVert { color: c, x: x + rx + ux, y: y + ry + uy, z: z + rz + uz });
                        verts.add(wi + 3).write(SimpleVert { color: c, x: x - rx - ux, y: y - ry - uy, z: z - rz - uz });
                        verts.add(wi + 4).write(SimpleVert { color: c, x: x + rx + ux, y: y + ry + uy, z: z + rz + uz });
                        verts.add(wi + 5).write(SimpleVert { color: c, x: x - rx + ux, y: y - ry + uy, z: z - rz + uz });
                        wi += 6;
                        continue;
                    }
                    let (c_head, tail_dt, w) = if p.kind == ProjectileKind::Rocket {
                        (0xFF30_A4FFu32, 0.055f32, 0.068f32)
                    } else if p.kind == ProjectileKind::SniperBullet {
                        (0xF0D8_F4FFu32, 0.008f32, 0.011f32)
                    } else if p.kind == ProjectileKind::Needle {
                        (0xCCFF_58FFu32, 0.020f32, 0.011f32)
                    } else {
                        (0x5884_D4ECu32, 0.013f32, 0.0055f32)
                    };
                    let c_tail = c_head & 0x00FF_FFFF;
                    let tail = [
                        ppos[0] - p.vel[0] * tail_dt,
                        ppos[1] - p.vel[1] * tail_dt,
                        ppos[2] - p.vel[2] * tail_dt,
                    ];
                    let ux = cam_up[0] * w;
                    let uy = cam_up[1] * w;
                    let uz = cam_up[2] * w;
                    let v0 = SimpleVert { color: c_head, x: ppos[0] - ux, y: ppos[1] - uy, z: ppos[2] - uz };
                    let v1 = SimpleVert { color: c_head, x: ppos[0] + ux, y: ppos[1] + uy, z: ppos[2] + uz };
                    let v2 = SimpleVert { color: c_tail, x: tail[0] + ux * 0.25, y: tail[1] + uy * 0.25, z: tail[2] + uz * 0.25 };
                    let v3 = SimpleVert { color: c_tail, x: tail[0] - ux * 0.25, y: tail[1] - uy * 0.25, z: tail[2] - uz * 0.25 };
                    verts.add(wi).write(v0);
                    verts.add(wi + 1).write(v1);
                    verts.add(wi + 2).write(v2);
                    verts.add(wi + 3).write(v0);
                    verts.add(wi + 4).write(v2);
                    verts.add(wi + 5).write(v3);
                    wi += 6;
                }
                if wi > 0 {
                    sys::sceGumDrawArray(
                        GuPrimitive::Triangles,
                        VertexType::COLOR_8888 | VertexType::VERTEX_32BITF | VertexType::TRANSFORM_3D,
                        wi as i32,
                        ptr::null_mut(),
                        verts as *const c_void,
                    );
                    tris += (wi / 3) as u32;
                }
                sys::sceGuDepthMask(0);
                sys::sceGuBlendFunc(BlendOp::Add, BlendFactor::SrcAlpha, BlendFactor::OneMinusSrcAlpha, 0, 0);
                sys::sceGuDisable(GuState::Blend);
                sys::sceGuEnable(GuState::CullFace);
                sys::sceGuSendCommandi(sys::GeCommand::FogColor, (fog_abgr & 0x00FF_FFFF) as i32);
            }
        }

        // 2a. Authentic Halo CE Luminous Plasma Bolts, Overcharged EMP Orbs & Plasma Grenades!
        // Uses smooth radial `PARTICLE_GLOW_TEX` (zero flat square edges!) with layered outer corona,
        // velocity-aligned glowing plasma comet tail, and blazing white-hot inner core!
        if plasma_orb_cnt > 0 || plasma_bolt_cnt > 0 {
            #[repr(C)]
            #[derive(Clone, Copy)]
            struct PlasmaVert {
                u: f32,
                v: f32,
                color: u32,
                x: f32,
                y: f32,
                z: f32,
            }
            // Up to 24 verts (4 quads) per plasma bolt/orb: outer glow + hot core + streak sheath + inner core filament
            let total_verts = (plasma_orb_cnt * 18) + (plasma_bolt_cnt * 24);
            let verts = sys::sceGuGetMemory((total_verts * core::mem::size_of::<PlasmaVert>()) as i32)
                as *mut PlasmaVert;
            if !verts.is_null() {
                ensure_shield_plasma_textures();
                sys::sceGuEnable(GuState::Texture2D);
                sys::sceGuTexMode(TexturePixelFormat::Psm4444, 0, 0, 1);
                sys::sceGuTexFilter(psp::sys::TextureFilter::Linear, psp::sys::TextureFilter::Linear);
                sys::sceGuTexWrap(GuTexWrapMode::Clamp, GuTexWrapMode::Clamp);
                sys::sceGuTexFunc(TextureEffect::Modulate, TextureColorComponent::Rgba);
                sys::sceGuTexScale(1.0, 1.0);
                sys::sceGuTexOffset(0.0, 0.0);
                sys::sceGuTexImage(MipmapLevel::None, 32, 32, 32, particle_glow_ptr());
                sys::sceGuTexFlush();
                sys::sceGuDisable(GuState::CullFace);
                sys::sceGuDisable(GuState::Dither);
                sys::sceGuEnable(GuState::Blend);
                sys::sceGuBlendFunc(BlendOp::Add, BlendFactor::SrcAlpha, BlendFactor::Fix, 0, 0xFFFF_FFFF);
                sys::sceGuSendCommandi(sys::GeCommand::FogColor, 0);
                sys::sceGuDepthMask(1);
                sys::sceGumMatrixMode(MatrixMode::Model);
                sys::sceGumLoadIdentity();

                let mut wi = 0usize;
                let push_billboard = |verts: *mut PlasmaVert, wi: &mut usize, c: [f32; 3], r: f32, col: u32| {
                    let rx = cam_right[0] * r;
                    let ry = cam_right[1] * r;
                    let rz = cam_right[2] * r;
                    let ux = cam_up[0] * r;
                    let uy = cam_up[1] * r;
                    let uz = cam_up[2] * r;
                    let (x, y, z) = (c[0], c[1], c[2]);
                    let v0 = PlasmaVert { u: 0.0, v: 0.0, color: col, x: x - rx - ux, y: y - ry - uy, z: z - rz - uz };
                    let v1 = PlasmaVert { u: 1.0, v: 0.0, color: col, x: x + rx - ux, y: y + ry - uy, z: z + rz - uz };
                    let v2 = PlasmaVert { u: 1.0, v: 1.0, color: col, x: x + rx + ux, y: y + ry + uy, z: z + rz + uz };
                    let v3 = PlasmaVert { u: 0.0, v: 1.0, color: col, x: x - rx + ux, y: y - ry + uy, z: z - rz + uz };
                    verts.add(*wi).write(v0);
                    verts.add(*wi + 1).write(v1);
                    verts.add(*wi + 2).write(v2);
                    verts.add(*wi + 3).write(v0);
                    verts.add(*wi + 4).write(v2);
                    verts.add(*wi + 5).write(v3);
                    *wi += 6;
                };
                let push_plasma_bolt = |verts: *mut PlasmaVert, wi: &mut usize, head: [f32; 3], vel: [f32; 3], c_outer: u32, c_mid: u32, c_core: u32, len: f32, w_outer: f32| {
                    let spd = psp_math::sqrtf_approx(vel[0] * vel[0] + vel[1] * vel[1] + vel[2] * vel[2]).max(0.01);
                    let vd = [vel[0] / spd, vel[1] / spd, vel[2] / spd];
                    let to_cam = [cam_pos[0] - head[0], cam_pos[1] - head[1], cam_pos[2] - head[2]];
                    let sx0 = vd[1] * to_cam[2] - vd[2] * to_cam[1];
                    let sy0 = vd[2] * to_cam[0] - vd[0] * to_cam[2];
                    let sz0 = vd[0] * to_cam[1] - vd[1] * to_cam[0];
                    let sl = psp_math::sqrtf_approx(sx0 * sx0 + sy0 * sy0 + sz0 * sz0);
                    let side = if sl > 0.005 { [sx0 / sl, sy0 / sl, sz0 / sl] } else { cam_up };
                    // 1. Soft glowing circular plasma head halo + intense white-hot core (zero square edges even head-on!)
                    push_billboard(verts, wi, head, w_outer * 1.65, c_outer);
                    push_billboard(verts, wi, head, w_outer * 0.72, c_core);
                    // 2. Velocity-aligned glowing plasma comet sheath + white inner core filament
                    for &(half_w, blen, col_h, col_t) in &[
                        (w_outer, len, c_mid, c_outer & 0x00FF_FFFF),
                        (w_outer * 0.42, len * 0.68, c_core, c_mid & 0x00FF_FFFF),
                    ] {
                        let nose = [head[0] + vd[0] * (half_w * 0.8), head[1] + vd[1] * (half_w * 0.8), head[2] + vd[2] * (half_w * 0.8)];
                        let tail = [head[0] - vd[0] * blen, head[1] - vd[1] * blen, head[2] - vd[2] * blen];
                        let rx = side[0] * half_w;
                        let ry = side[1] * half_w;
                        let rz = side[2] * half_w;
                        let v0 = PlasmaVert { u: 0.0, v: 0.50, color: col_h, x: nose[0] - rx, y: nose[1] - ry, z: nose[2] - rz };
                        let v1 = PlasmaVert { u: 1.0, v: 0.50, color: col_h, x: nose[0] + rx, y: nose[1] + ry, z: nose[2] + rz };
                        let v2 = PlasmaVert { u: 1.0, v: 0.98, color: col_t, x: tail[0] + rx * 0.22, y: tail[1] + ry * 0.22, z: tail[2] + rz * 0.22 };
                        let v3 = PlasmaVert { u: 0.0, v: 0.98, color: col_t, x: tail[0] - rx * 0.22, y: tail[1] - ry * 0.22, z: tail[2] - rz * 0.22 };
                        verts.add(*wi).write(v0);
                        verts.add(*wi + 1).write(v1);
                        verts.add(*wi + 2).write(v2);
                        verts.add(*wi + 3).write(v0);
                        verts.add(*wi + 4).write(v2);
                        verts.add(*wi + 5).write(v3);
                        *wi += 6;
                    }
                };
                let push_plasma_orb = |verts: *mut PlasmaVert, wi: &mut usize, c: [f32; 3], r: f32, c_outer: u32, c_mid: u32, c_core: u32| {
                    push_billboard(verts, wi, c, r * 1.95, c_outer);
                    push_billboard(verts, wi, c, r * 1.15, c_mid);
                    push_billboard(verts, wi, c, r * 0.58, c_core);
                };

                let t_p = (world.tick_count as f32) * 0.85;
                let pulse_wave = psp_math::sin_cos_approx(t_p).0;
                for (pi, p) in world.projectiles.iter().enumerate() {
                    if !p.active { continue; }
                    let ppos = overrides
                        .and_then(|o| o.proj_pos.get(pi).copied().flatten())
                        .unwrap_or(p.pos);
                    match p.kind {
                        ProjectileKind::PlasmaBolt => {
                            // Classic Halo CE Covenant blue-cyan luminous plasma teardrop
                            push_plasma_bolt(verts, &mut wi, ppos, p.vel, 0xC8FF_9820, 0xF0FF_D858, 0xFFFF_FAF0, 0.56, 0.048);
                        }
                        ProjectileKind::PlasmaGrenade => {
                            let r = 0.095 + 0.025 * pulse_wave;
                            let flash = (p.fuse_ticks & 2) == 0;
                            push_plasma_orb(
                                verts, &mut wi, ppos, r,
                                if flash { 0xD0FF_A818 } else { 0xB8FF_7810 },
                                if flash { 0xF4FF_E860 } else { 0xE0FF_C430 },
                                0xFFFF_FCF4,
                            );
                        }
                        ProjectileKind::OverchargedPlasma => {
                            let r = 0.145 + 0.032 * pulse_wave;
                            push_plasma_orb(verts, &mut wi, ppos, r, 0xD038_F44C, 0xF470_FF84, 0xFFFF_FFF4);
                        }
                        ProjectileKind::FuelRod => {
                            let r = 0.145 + 0.035 * pulse_wave;
                            push_plasma_orb(verts, &mut wi, ppos, r, 0xD024_E844, 0xF450_FF70, 0xFFE8_FFE8);
                        }
                        _ => {}
                    }
                }
                for vb in &world.visual_bolts {
                    if !vb.active { continue; }
                    match vb.kind {
                        // Plasma Rifle: iconic Halo CE electric cobalt-cyan bolt with white-hot core
                        0 => push_plasma_bolt(verts, &mut wi, vb.pos, vb.vel, 0xD0FF_A020, 0xF4FF_DC60, 0xFFFF_FCF4, 0.62, 0.052),
                        // Plasma Pistol: vivid Halo CE neon emerald-green bolt with white-hot core
                        1 => push_plasma_bolt(verts, &mut wi, vb.pos, vb.vel, 0xD030_F048, 0xF468_FF80, 0xFFF0_FFF4, 0.52, 0.048),
                        // Overcharged Plasma Pistol EMP sphere + luminous emerald comet tail
                        _ => {
                            push_plasma_bolt(verts, &mut wi, vb.pos, vb.vel, 0xC82C_EE44, 0xF068_FF80, 0xFFF4_FFF8, 0.72, 0.088);
                            push_plasma_orb(verts, &mut wi, vb.pos, 0.165 + 0.035 * pulse_wave, 0xDC38_F44C, 0xF878_FF88, 0xFFFF_FFF4);
                        }
                    }
                }
                if wi > 0 {
                    sys::sceGumDrawArray(
                        GuPrimitive::Triangles,
                        VertexType::TEXTURE_32BITF
                            | VertexType::COLOR_8888
                            | VertexType::VERTEX_32BITF
                            | VertexType::TRANSFORM_3D,
                        wi as i32,
                        ptr::null_mut(),
                        verts as *const c_void,
                    );
                    tris += (wi / 3) as u32;
                }
                sys::sceGuDepthMask(0);
                sys::sceGuBlendFunc(BlendOp::Add, BlendFactor::SrcAlpha, BlendFactor::OneMinusSrcAlpha, 0, 0);
                sys::sceGuDisable(GuState::Blend);
                sys::sceGuEnable(GuState::Dither);
                sys::sceGuEnable(GuState::CullFace);
                sys::sceGuSendCommandi(sys::GeCommand::FogColor, (fog_abgr & 0x00FF_FFFF) as i32);
            }
        }

        // 2b. Iconic Halo CE Glowing Emerald-Green 3D Teleporter Portals (Blood Gulch rooftops & exit pads, Battle Creek arches)!
        let tp_cnt = (world.teleporter_count as usize).min(halo_sim::MAX_TELEPORTERS);
        if tp_cnt > 0 {
            #[repr(C)]
            #[derive(Clone, Copy)]
            struct TpVert {
                u: f32,
                v: f32,
                color: u32,
                x: f32,
                y: f32,
                z: f32,
            }
            // Up to 3 quads (18 verts) per teleporter: 2 swirling portal curtains in arch + 1 exit pad glow!
            let tp_verts = sys::sceGuGetMemory((tp_cnt * 18 * core::mem::size_of::<TpVert>()) as i32) as *mut TpVert;
            if !tp_verts.is_null() {
                ensure_shield_plasma_textures();
                sys::sceGuEnable(GuState::Texture2D);
                sys::sceGuTexMode(TexturePixelFormat::Psm4444, 0, 0, 1);
                sys::sceGuTexFilter(TextureFilter::Linear, TextureFilter::Linear);
                sys::sceGuTexWrap(GuTexWrapMode::Repeat, GuTexWrapMode::Repeat);
                sys::sceGuTexFunc(TextureEffect::Modulate, TextureColorComponent::Rgba);
                sys::sceGuTexScale(1.0, 1.0);
                sys::sceGuTexOffset(0.0, 0.0);
                sys::sceGuTexImage(MipmapLevel::None, 64, 64, 64, shield_plasma_cyan_ptr());
                sys::sceGuDisable(GuState::CullFace);
                sys::sceGuDisable(GuState::Dither);
                sys::sceGuEnable(GuState::Blend);
                sys::sceGuBlendFunc(BlendOp::Add, BlendFactor::SrcAlpha, BlendFactor::Fix, 0, 0xFFFF_FFFF);
                sys::sceGuSendCommandi(sys::GeCommand::FogColor, 0);
                sys::sceGuDepthMask(1);
                sys::sceGumMatrixMode(MatrixMode::Model);
                sys::sceGumLoadIdentity();

                let t_anim = (world.tick_count as f32) * 0.033;
                let pulse = 0.86 + 0.14 * psp_math::sin_cos_approx(t_anim * 4.2).0;
                let a1 = ((218.0 * pulse) as u32).min(245);
                let a2 = ((165.0 * pulse) as u32).min(210);
                let col_outer = (a1 << 24) | 0x0034_FF48; // Rich Halo CE emerald green (ABGR)
                let col_core = (a2 << 24) | 0x0088_FFA8;  // Bright swirling energy core
                let col_pad = (((175.0 * pulse) as u32).min(220) << 24) | 0x0038_FF50;
                let mut wi = 0usize;

                for ti in 0..tp_cnt {
                    let tp = world.teleporters[ti];
                    if !tp.active { continue; }
                    let (sy, cy) = psp_math::sin_cos_approx(tp.from_yaw);
                    // Fit snugly inside the inner stone teleporter arch opening (zero overhang!)
                    let sx = -sy * 0.33;
                    let sy_v = cy * 0.33;
                    let z_bot = tp.from_pos[2] + 0.02;
                    let z_top = tp.from_pos[2] + 0.95;
                    let u_scroll1 = (t_anim * 0.45) % 1.0;
                    let v_scroll1 = (t_anim * 0.72) % 1.0;
                    let u_scroll2 = 1.0 - ((t_anim * 0.62) % 1.0);
                    let v_scroll2 = (t_anim * 0.95) % 1.0;

                    for layer in 0..2 {
                        let off = if layer == 0 { -0.025f32 } else { 0.025f32 };
                        let cx = tp.from_pos[0] + cy * off;
                        let cy_p = tp.from_pos[1] + sy * off;
                        let (uo, vo, col) = if layer == 0 {
                            (u_scroll1, v_scroll1, col_outer)
                        } else {
                            (u_scroll2, v_scroll2, col_core)
                        };
                        let v0 = TpVert { u: uo, v: vo, color: col, x: cx - sx, y: cy_p - sy_v, z: z_bot };
                        let v1 = TpVert { u: uo + 1.0, v: vo, color: col, x: cx + sx, y: cy_p + sy_v, z: z_bot };
                        let v2 = TpVert { u: uo + 1.0, v: vo + 1.4, color: col, x: cx + sx, y: cy_p + sy_v, z: z_top };
                        let v3 = TpVert { u: uo, v: vo + 1.4, color: col, x: cx - sx, y: cy_p - sy_v, z: z_top };
                        tp_verts.add(wi).write(v0);
                        tp_verts.add(wi + 1).write(v1);
                        tp_verts.add(wi + 2).write(v2);
                        tp_verts.add(wi + 3).write(v0);
                        tp_verts.add(wi + 4).write(v2);
                        tp_verts.add(wi + 5).write(v3);
                        wi += 6;
                    }

                    // One-way canyon exit pads (Blood Gulch): glowing green swirl disc on stone exit platform!
                    let mut exit_is_from = false;
                    for oi in 0..tp_cnt {
                        let ox = tp.to_pos[0] - world.teleporters[oi].from_pos[0];
                        let oy = tp.to_pos[1] - world.teleporters[oi].from_pos[1];
                        if ox * ox + oy * oy < 1.0 { exit_is_from = true; break; }
                    }
                    if !exit_is_from {
                        let ex = tp.to_pos[0];
                        let ey = tp.to_pos[1];
                        let ez = tp.to_pos[2] + 0.08;
                        let r = 0.72f32;
                        let v0 = TpVert { u: u_scroll1, v: v_scroll1, color: col_pad, x: ex - r, y: ey - r, z: ez };
                        let v1 = TpVert { u: u_scroll1 + 1.0, v: v_scroll1, color: col_pad, x: ex + r, y: ey - r, z: ez };
                        let v2 = TpVert { u: u_scroll1 + 1.0, v: v_scroll1 + 1.0, color: col_pad, x: ex + r, y: ey + r, z: ez };
                        let v3 = TpVert { u: u_scroll1, v: v_scroll1 + 1.0, color: col_pad, x: ex - r, y: ey + r, z: ez };
                        tp_verts.add(wi).write(v0);
                        tp_verts.add(wi + 1).write(v1);
                        tp_verts.add(wi + 2).write(v2);
                        tp_verts.add(wi + 3).write(v0);
                        tp_verts.add(wi + 4).write(v2);
                        tp_verts.add(wi + 5).write(v3);
                        wi += 6;
                    }
                }

                if wi > 0 {
                    sys::sceGumDrawArray(
                        GuPrimitive::Triangles,
                        VertexType::TEXTURE_32BITF | VertexType::COLOR_8888 | VertexType::VERTEX_32BITF | VertexType::TRANSFORM_3D,
                        wi as i32,
                        ptr::null_mut(),
                        tp_verts as *const c_void,
                    );
                    tris += (wi / 3) as u32;
                }
                sys::sceGuBlendFunc(BlendOp::Add, BlendFactor::SrcAlpha, BlendFactor::OneMinusSrcAlpha, 0, 0);
                sys::sceGuDepthMask(0);
                sys::sceGuDisable(GuState::Blend);
                sys::sceGuEnable(GuState::Dither);
                sys::sceGuEnable(GuState::CullFace);
                sys::sceGuSendCommandi(sys::GeCommand::FogColor, (fog_abgr & 0x00FF_FFFF) as i32);
            }
        }

        // 2e. Banshee & Ghost thruster glows, antigravity hover lights, and acceleration/wingtip trails!
        tris += draw_banshee_glows_and_trails(world, overrides, cam_pos, cam_right, cam_up, fog_abgr);
        tris += draw_ghost_glows_and_trails(world, overrides, cam_pos, cam_right, cam_up, fog_abgr);

        // 3. Step 3.10 + V7: Particles (velocity-stretched ricochet spark streaks, soft glow puffs + rocket/needle aura!)
        let mut p_cnt = 0usize;
        for pt in &world.particles {
            if pt.active { p_cnt += 1; }
        }
        let mut extra_proj_glow = 0usize;
        for p in &world.projectiles {
            if p.active && matches!(p.kind, ProjectileKind::Rocket | ProjectileKind::Needle) {
                extra_proj_glow += 2;
            }
        }
        if p_cnt + extra_proj_glow > 0 {
            #[repr(C)]
            #[derive(Clone, Copy)]
            struct GlowVert {
                u: f32,
                v: f32,
                color: u32,
                x: f32,
                y: f32,
                z: f32,
            }
            let verts = sys::sceGuGetMemory(((p_cnt + extra_proj_glow) * 6 * core::mem::size_of::<GlowVert>()) as i32)
                as *mut GlowVert;
            if !verts.is_null() {
                ensure_shield_plasma_textures();
                sys::sceGuEnable(GuState::Texture2D);
                sys::sceGuTexMode(TexturePixelFormat::Psm4444, 0, 0, 1);
                sys::sceGuTexFilter(psp::sys::TextureFilter::Linear, psp::sys::TextureFilter::Linear);
                sys::sceGuTexWrap(GuTexWrapMode::Clamp, GuTexWrapMode::Clamp);
                sys::sceGuTexFunc(TextureEffect::Modulate, TextureColorComponent::Rgba);
                sys::sceGuTexScale(1.0, 1.0);
                sys::sceGuTexOffset(0.0, 0.0);
                sys::sceGuTexImage(MipmapLevel::None, 32, 32, 32, particle_glow_ptr());
                sys::sceGuTexFlush();
                sys::sceGuDisable(GuState::CullFace);
                sys::sceGuDisable(GuState::Dither);
                sys::sceGuEnable(GuState::Blend);
                sys::sceGuBlendFunc(BlendOp::Add, BlendFactor::SrcAlpha, BlendFactor::Fix, 0, 0xFFFF_FFFF);
                sys::sceGuSendCommandi(sys::GeCommand::FogColor, 0);
                sys::sceGuDepthMask(1);
                sys::sceGumMatrixMode(MatrixMode::Model);
                sys::sceGumLoadIdentity();
                let mut wi = 0usize;
                for pt in &world.particles {
                    if !pt.active { continue; }
                    let [x, y, z] = pt.pos;
                    let ddx = x - cam_pos[0];
                    let ddy = y - cam_pos[1];
                    let ddz = z - cam_pos[2];
                    let dist = psp_math::sqrtf_approx(ddx * ddx + ddy * ddy + ddz * ddz);
                    if dist < 0.35 { continue; }
                    // Soft near-camera scale clamp so explosions near the lens never block the entire screen!
                    let near_sc = if dist < 1.5 { (dist / 1.5).max(0.25) } else { 1.0 };
                    let s = pt.size * 1.45 * near_sc;
                    let c = pt.color_abgr;
                    // V7-2: Stretch fast spark particles along their screen-projected velocity vector into crisp ricochet streaks!
                    let v2 = pt.vel[0] * pt.vel[0] + pt.vel[1] * pt.vel[1] + pt.vel[2] * pt.vel[2];
                    let (rx, ry, rz, ux, uy, uz) = if v2 > 6.5 && pt.size <= 0.11 {
                        let vr = pt.vel[0] * cam_right[0] + pt.vel[1] * cam_right[1] + pt.vel[2] * cam_right[2];
                        let vu = pt.vel[0] * cam_up[0] + pt.vel[1] * cam_up[1] + pt.vel[2] * cam_up[2];
                        let vp2 = vr * vr + vu * vu;
                        if vp2 > 0.25 {
                            let inv_vp = psp_math::rsqrtf_approx(vp2);
                            let nr = vr * inv_vp;
                            let nu = vu * inv_vp;
                            let slen = (s * 3.6).min(0.42);
                            let swid = s * 0.48;
                            (
                                (cam_right[0] * nr + cam_up[0] * nu) * slen,
                                (cam_right[1] * nr + cam_up[1] * nu) * slen,
                                (cam_right[2] * nr + cam_up[2] * nu) * slen,
                                (-cam_right[0] * nu + cam_up[0] * nr) * swid,
                                (-cam_right[1] * nu + cam_up[1] * nr) * swid,
                                (-cam_right[2] * nu + cam_up[2] * nr) * swid,
                            )
                        } else {
                            (cam_right[0] * s, cam_right[1] * s, cam_right[2] * s, cam_up[0] * s, cam_up[1] * s, cam_up[2] * s)
                        }
                    } else {
                        (cam_right[0] * s, cam_right[1] * s, cam_right[2] * s, cam_up[0] * s, cam_up[1] * s, cam_up[2] * s)
                    };
                    let v0 = GlowVert { u: 0.0, v: 0.0, color: c, x: x - rx - ux, y: y - ry - uy, z: z - rz - uz };
                    let v1 = GlowVert { u: 1.0, v: 0.0, color: c, x: x + rx - ux, y: y + ry - uy, z: z + rz - uz };
                    let v2 = GlowVert { u: 1.0, v: 1.0, color: c, x: x + rx + ux, y: y + ry + uy, z: z + rz + uz };
                    let v3 = GlowVert { u: 0.0, v: 1.0, color: c, x: x - rx + ux, y: y - ry + uy, z: z - rz + uz };
                    verts.add(wi).write(v0);
                    verts.add(wi + 1).write(v1);
                    verts.add(wi + 2).write(v2);
                    verts.add(wi + 3).write(v0);
                    verts.add(wi + 4).write(v2);
                    verts.add(wi + 5).write(v3);
                    wi += 6;
                }
                // V7-2: Glowing fiery exhaust plume for rockets & neon magenta aura behind flying Needler crystals!
                for (pi, p) in world.projectiles.iter().enumerate() {
                    if !p.active || !matches!(p.kind, ProjectileKind::Rocket | ProjectileKind::Needle) {
                        continue;
                    }
                    let ppos = overrides
                        .and_then(|o| o.proj_pos.get(pi).copied().flatten())
                        .unwrap_or(p.pos);
                    let (r0, c0, r1, c1, lag) = if p.kind == ProjectileKind::Rocket {
                        (0.28f32, 0xF028_98FFu32, 0.16f32, 0xE8D0_F4FFu32, 0.018f32)
                    } else {
                        (0.11f32, 0xC8F0_48FFu32, 0.055f32, 0xE0FF_B8FFu32, 0.008f32)
                    };
                    let orbs: [([f32; 3], f32, u32); 2] = [
                        (ppos, r0, c0),
                        ([ppos[0] - p.vel[0] * lag, ppos[1] - p.vel[1] * lag, ppos[2] - p.vel[2] * lag], r1, c1),
                    ];
                    for &(op, s, col) in &orbs {
                        let rx = cam_right[0] * s;
                        let ry = cam_right[1] * s;
                        let rz = cam_right[2] * s;
                        let ux = cam_up[0] * s;
                        let uy = cam_up[1] * s;
                        let uz = cam_up[2] * s;
                        let v0 = GlowVert { u: 0.0, v: 0.0, color: col, x: op[0] - rx - ux, y: op[1] - ry - uy, z: op[2] - rz - uz };
                        let v1 = GlowVert { u: 1.0, v: 0.0, color: col, x: op[0] + rx - ux, y: op[1] + ry - uy, z: op[2] + rz - uz };
                        let v2 = GlowVert { u: 1.0, v: 1.0, color: col, x: op[0] + rx + ux, y: op[1] + ry + uy, z: op[2] + rz + uz };
                        let v3 = GlowVert { u: 0.0, v: 1.0, color: col, x: op[0] - rx + ux, y: op[1] - ry + uy, z: op[2] - rz + uz };
                        verts.add(wi).write(v0);
                        verts.add(wi + 1).write(v1);
                        verts.add(wi + 2).write(v2);
                        verts.add(wi + 3).write(v0);
                        verts.add(wi + 4).write(v2);
                        verts.add(wi + 5).write(v3);
                        wi += 6;
                    }
                }
                if wi > 0 {
                    sys::sceGumDrawArray(
                        GuPrimitive::Triangles,
                        VertexType::TEXTURE_32BITF | VertexType::COLOR_8888 | VertexType::VERTEX_32BITF | VertexType::TRANSFORM_3D,
                        wi as i32,
                        ptr::null_mut(),
                        verts as *const c_void,
                    );
                }
                sys::sceGuTexScale(32.0, 32.0);
                sys::sceGuTexWrap(GuTexWrapMode::Repeat, GuTexWrapMode::Repeat);
                sys::sceGuDepthMask(0);
                sys::sceGuBlendFunc(BlendOp::Add, BlendFactor::SrcAlpha, BlendFactor::OneMinusSrcAlpha, 0, 0);
                sys::sceGuDisable(GuState::Blend);
                sys::sceGuEnable(GuState::Dither);
                sys::sceGuEnable(GuState::CullFace);
                sys::sceGuSendCommandi(sys::GeCommand::FogColor, (fog_abgr & 0x00FF_FFFF) as i32);
                tris += (wi / 3) as u32;
            }
        }
        // V7-1: Ejecting brass shell casings & rising muzzle gunsmoke wisps!
        tris += step_and_draw_weapon_vfx(world, cam_pos, cam_fwd, cam_right, cam_up, fog_abgr);

        // 4. V4 Halo CE Textured Organic Blood Splatters (Human Crimson / Covenant Blue-Violet) & Charred Blast Scorches
        //    with smooth 5s retail `decals.c`-style alpha decay before disappearing (20s blood, 30s scorch)!
        let now_tick = world.tick_count;
        let decal_life = |kind: u8| -> u32 {
            if kind == halo_sim::DECAL_SCORCH {
                halo_sim::SCORCH_DECAL_LIFETIME_TICKS
            } else {
                halo_sim::BLOOD_DECAL_LIFETIME_TICKS
            }
        };
        let mut blood_cnt = 0usize;
        let mut scorch_cnt = 0usize;
        for d in &world.blood_decals {
            if !d.active { continue; }
            if now_tick.wrapping_sub(d.spawn_tick) >= decal_life(d.kind) { continue; }
            let dx = d.pos[0] - cam_pos[0];
            let dy = d.pos[1] - cam_pos[1];
            let dz = d.pos[2] - cam_pos[2];
            if dx * dx + dy * dy + dz * dz <= 42.0 * 42.0 {
                if d.kind == halo_sim::DECAL_SCORCH {
                    scorch_cnt += 1;
                } else {
                    blood_cnt += 1;
                }
            }
        }
        if blood_cnt + scorch_cnt > 0 {
            ensure_shield_plasma_textures();
            sys::sceGuEnable(GuState::Texture2D);
            sys::sceGuDisable(GuState::CullFace);
            sys::sceGuEnable(GuState::Blend);
            sys::sceGuBlendFunc(BlendOp::Add, BlendFactor::SrcAlpha, BlendFactor::OneMinusSrcAlpha, 0, 0);
            sys::sceGuTexMode(TexturePixelFormat::Psm4444, 0, 0, 1);
            sys::sceGuTexFunc(TextureEffect::Modulate, TextureColorComponent::Rgba);
            sys::sceGuTexFilter(TextureFilter::Linear, TextureFilter::Linear);
            sys::sceGuTexWrap(GuTexWrapMode::Clamp, GuTexWrapMode::Clamp);
            sys::sceGuTexScale(1.0, 1.0);
            sys::sceGuTexOffset(0.0, 0.0);
            sys::sceGuDepthMask(1);
            sys::sceGumMatrixMode(MatrixMode::Model);
            sys::sceGumLoadIdentity();

            for pass_scorch in [true, false] {
                let pcnt = if pass_scorch { scorch_cnt } else { blood_cnt };
                if pcnt == 0 {
                    continue;
                }
                let verts = sys::sceGuGetMemory((pcnt * 6 * core::mem::size_of::<TexShadowVert>()) as i32)
                    as *mut TexShadowVert;
                if verts.is_null() {
                    continue;
                }
                let tex_ptr = if pass_scorch { contact_shadow_ptr() } else { blood_splat_ptr() };
                sys::sceGuTexImage(MipmapLevel::None, 32, 32, 32, tex_ptr);
                sys::sceGuTexFlush();
                *tex_changes += 1;
                let mut wi = 0usize;
                for d in &world.blood_decals {
                    if !d.active || (d.kind == halo_sim::DECAL_SCORCH) != pass_scorch {
                        continue;
                    }
                    let life = decal_life(d.kind);
                    let age = now_tick.wrapping_sub(d.spawn_tick);
                    if age >= life {
                        continue;
                    }
                    let dx = d.pos[0] - cam_pos[0];
                    let dy = d.pos[1] - cam_pos[1];
                    let dz = d.pos[2] - cam_pos[2];
                    if dx * dx + dy * dy + dz * dz > 42.0 * 42.0 { continue; }
                    let n = d.normal;
                    let ref_v = if n[2].abs() < 0.9 { [0.0f32, 0.0, 1.0] } else { [1.0f32, 0.0, 0.0] };
                    let t1x = n[1] * ref_v[2] - n[2] * ref_v[1];
                    let t1y = n[2] * ref_v[0] - n[0] * ref_v[2];
                    let t1z = n[0] * ref_v[1] - n[1] * ref_v[0];
                    let t1l = psp_math::sqrtf_approx(t1x * t1x + t1y * t1y + t1z * t1z).max(1e-4);
                    let u0 = [t1x / t1l, t1y / t1l, t1z / t1l];
                    let v0 = [
                        n[1] * u0[2] - n[2] * u0[1],
                        n[2] * u0[0] - n[0] * u0[2],
                        n[0] * u0[1] - n[1] * u0[0],
                    ];
                    let (sa, ca) = psp_math::sin_cos_approx(d.angle);
                    let r = d.radius * if pass_scorch { 1.18 } else { 1.12 };
                    let ux = (u0[0] * ca + v0[0] * sa) * r;
                    let uy = (u0[1] * ca + v0[1] * sa) * r;
                    let uz = (u0[2] * ca + v0[2] * sa) * r;
                    let vx = (-u0[0] * sa + v0[0] * ca) * r;
                    let vy = (-u0[1] * sa + v0[1] * ca) * r;
                    let vz = (-u0[2] * sa + v0[2] * ca) * r;
                    // Authentic Halo CE semi-transparent wet blood decals (ground/floor textures show through!)
                    let base_col = match d.kind {
                        halo_sim::DECAL_BLOOD_ALIEN => 0x96CC_3E7Cu32, // Translucent Covenant blue-violet blood stain
                        halo_sim::DECAL_BLOOD_FLOOD => 0x8A28_5E54u32, // Translucent muted olive-ochre-brown Flood ichor stain
                        halo_sim::DECAL_SCORCH => 0xB414_1312u32,      // Soft translucent charred blast crater
                        _ => 0x9212_158Cu32,                           // Translucent wet dark crimson Human/Spartan blood stain
                    };
                    let rem = life - age;
                    let fade = if rem < halo_sim::BLOOD_DECAL_FADE_TICKS {
                        (rem as f32) / (halo_sim::BLOOD_DECAL_FADE_TICKS as f32)
                    } else {
                        1.0
                    };
                    let alpha = ((((base_col >> 24) & 0xFF) as f32) * fade) as u32;
                    let col = (alpha.min(255) << 24) | (base_col & 0x00FF_FFFF);
                    let cx = d.pos[0] + n[0] * 0.022;
                    let cy = d.pos[1] + n[1] * 0.022;
                    let cz = d.pos[2] + n[2] * 0.022;
                    let q0 = TexShadowVert { u: 0.0, v: 0.0, color: col, x: cx - ux - vx, y: cy - uy - vy, z: cz - uz - vz };
                    let q1 = TexShadowVert { u: 1.0, v: 0.0, color: col, x: cx + ux - vx, y: cy + uy - vy, z: cz + uz - vz };
                    let q2 = TexShadowVert { u: 1.0, v: 1.0, color: col, x: cx + ux + vx, y: cy + uy + vy, z: cz + uz + vz };
                    let q3 = TexShadowVert { u: 0.0, v: 1.0, color: col, x: cx - ux + vx, y: cy - uy + vy, z: cz - uz + vz };
                    verts.add(wi).write(q0);
                    verts.add(wi + 1).write(q1);
                    verts.add(wi + 2).write(q2);
                    verts.add(wi + 3).write(q0);
                    verts.add(wi + 4).write(q2);
                    verts.add(wi + 5).write(q3);
                    wi += 6;
                }
                if wi > 0 {
                    sys::sceGumDrawArray(
                        GuPrimitive::Triangles,
                        VertexType::TEXTURE_32BITF | VertexType::COLOR_8888 | VertexType::VERTEX_32BITF | VertexType::TRANSFORM_3D,
                        wi as i32,
                        ptr::null_mut(),
                        verts as *const c_void,
                    );
                    tris += (wi / 3) as u32;
                }
            }
            sys::sceGuTexWrap(GuTexWrapMode::Repeat, GuTexWrapMode::Repeat);
            sys::sceGuDepthMask(0);
            sys::sceGuDisable(GuState::Blend);
            sys::sceGuEnable(GuState::CullFace);
        }

        // 5. V8 Wall Bullet Holes & Molten-to-Charred Plasma Burn Marks (`world.decals`)!
        let mut imp_cnt = 0usize;
        let mut glow_cnt = 0usize;
        for d in &world.decals {
            if !d.active {
                continue;
            }
            let dx = d.pos[0] - cam_pos[0];
            let dy = d.pos[1] - cam_pos[1];
            let dz = d.pos[2] - cam_pos[2];
            if dx * dx + dy * dy + dz * dz <= 26.0 * 26.0 {
                imp_cnt += 1;
                if d.kind == halo_sim::DECAL_PLASMA_BURN && world.tick_count.saturating_sub(d.spawn_tick) < 60 {
                    glow_cnt += 1;
                }
            }
        }
        if imp_cnt > 0 {
            ensure_shield_plasma_textures();
            sys::sceGuEnable(GuState::Texture2D);
            sys::sceGuDisable(GuState::CullFace);
            sys::sceGuEnable(GuState::Blend);
            sys::sceGuBlendFunc(BlendOp::Add, BlendFactor::SrcAlpha, BlendFactor::OneMinusSrcAlpha, 0, 0);
            sys::sceGuTexMode(TexturePixelFormat::Psm4444, 0, 0, 1);
            sys::sceGuTexFunc(TextureEffect::Modulate, TextureColorComponent::Rgba);
            sys::sceGuTexFilter(TextureFilter::Linear, TextureFilter::Linear);
            sys::sceGuTexWrap(GuTexWrapMode::Clamp, GuTexWrapMode::Clamp);
            sys::sceGuTexScale(1.0, 1.0);
            sys::sceGuTexOffset(0.0, 0.0);
            sys::sceGuDepthMask(1);
            sys::sceGumMatrixMode(MatrixMode::Model);
            sys::sceGumLoadIdentity();

            // Pass A: Dark chipped bullet craters + charred soot plasma burn marks (1 batched call)
            let verts = sys::sceGuGetMemory((imp_cnt * 6 * core::mem::size_of::<TexShadowVert>()) as i32)
                as *mut TexShadowVert;
            if !verts.is_null() {
                sys::sceGuTexImage(MipmapLevel::None, 32, 32, 32, bullet_impact_ptr());
                sys::sceGuTexFlush();
                *tex_changes += 1;
                let mut wi = 0usize;
                for d in &world.decals {
                    if !d.active {
                        continue;
                    }
                    let dx = d.pos[0] - cam_pos[0];
                    let dy = d.pos[1] - cam_pos[1];
                    let dz = d.pos[2] - cam_pos[2];
                    if dx * dx + dy * dy + dz * dz > 26.0 * 26.0 {
                        continue;
                    }
                    let n = d.normal;
                    let ref_v = if n[2].abs() < 0.9 { [0.0f32, 0.0, 1.0] } else { [1.0f32, 0.0, 0.0] };
                    let t1x = n[1] * ref_v[2] - n[2] * ref_v[1];
                    let t1y = n[2] * ref_v[0] - n[0] * ref_v[2];
                    let t1z = n[0] * ref_v[1] - n[1] * ref_v[0];
                    let t1l = psp_math::sqrtf_approx(t1x * t1x + t1y * t1y + t1z * t1z).max(1e-4);
                    let u0 = [t1x / t1l, t1y / t1l, t1z / t1l];
                    let v0 = [
                        n[1] * u0[2] - n[2] * u0[1],
                        n[2] * u0[0] - n[0] * u0[2],
                        n[0] * u0[1] - n[1] * u0[0],
                    ];
                    let (sa, ca) = psp_math::sin_cos_approx(d.angle);
                    let is_plasma = d.kind == halo_sim::DECAL_PLASMA_BURN;
                    let r = d.radius * if is_plasma { 1.15 } else { 0.58 };
                    let ux = (u0[0] * ca + v0[0] * sa) * r;
                    let uy = (u0[1] * ca + v0[1] * sa) * r;
                    let uz = (u0[2] * ca + v0[2] * sa) * r;
                    let vx = (-u0[0] * sa + v0[0] * ca) * r;
                    let vy = (-u0[1] * sa + v0[1] * ca) * r;
                    let vz = (-u0[2] * sa + v0[2] * ca) * r;
                    let col = if is_plasma { 0xEC1E_1A18u32 } else { 0xE858_5A5Eu32 };
                    let cx = d.pos[0] + n[0] * 0.018;
                    let cy = d.pos[1] + n[1] * 0.018;
                    let cz = d.pos[2] + n[2] * 0.018;
                    let q0 = TexShadowVert { u: 0.0, v: 0.0, color: col, x: cx - ux - vx, y: cy - uy - vy, z: cz - uz - vz };
                    let q1 = TexShadowVert { u: 1.0, v: 0.0, color: col, x: cx + ux - vx, y: cy + uy - vy, z: cz + uz - vz };
                    let q2 = TexShadowVert { u: 1.0, v: 1.0, color: col, x: cx + ux + vx, y: cy + uy + vy, z: cz + uz + vz };
                    let q3 = TexShadowVert { u: 0.0, v: 1.0, color: col, x: cx - ux + vx, y: cy - uy + vy, z: cz - uz + vz };
                    verts.add(wi).write(q0);
                    verts.add(wi + 1).write(q1);
                    verts.add(wi + 2).write(q2);
                    verts.add(wi + 3).write(q0);
                    verts.add(wi + 4).write(q2);
                    verts.add(wi + 5).write(q3);
                    wi += 6;
                }
                if wi > 0 {
                    sys::sceGumDrawArray(
                        GuPrimitive::Triangles,
                        VertexType::TEXTURE_32BITF | VertexType::COLOR_8888 | VertexType::VERTEX_32BITF | VertexType::TRANSFORM_3D,
                        wi as i32,
                        ptr::null_mut(),
                        verts as *const c_void,
                    );
                    tris += (wi / 3) as u32;
                }
            }

            // Pass B: Molten orange-amber cooling ember core on fresh plasma burns (`age < 60` ticks = 2.0 s)
            if glow_cnt > 0 {
                let gverts = sys::sceGuGetMemory((glow_cnt * 6 * core::mem::size_of::<TexShadowVert>()) as i32)
                    as *mut TexShadowVert;
                if !gverts.is_null() {
                    sys::sceGuTexImage(MipmapLevel::None, 32, 32, 32, particle_glow_ptr());
                    sys::sceGuTexFlush();
                    *tex_changes += 1;
                    sys::sceGuDisable(GuState::Dither);
                    sys::sceGuBlendFunc(BlendOp::Add, BlendFactor::SrcAlpha, BlendFactor::Fix, 0, 0xFFFF_FFFF);
                    sys::sceGuSendCommandi(sys::GeCommand::FogColor, 0);
                    let mut wi = 0usize;
                    for d in &world.decals {
                        if !d.active || d.kind != halo_sim::DECAL_PLASMA_BURN {
                            continue;
                        }
                        let age = world.tick_count.saturating_sub(d.spawn_tick);
                        if age >= 60 {
                            continue;
                        }
                        let dx = d.pos[0] - cam_pos[0];
                        let dy = d.pos[1] - cam_pos[1];
                        let dz = d.pos[2] - cam_pos[2];
                        if dx * dx + dy * dy + dz * dz > 26.0 * 26.0 {
                            continue;
                        }
                        let cool = 1.0 - (age as f32) * (1.0 / 60.0);
                        let n = d.normal;
                        let ref_v = if n[2].abs() < 0.9 { [0.0f32, 0.0, 1.0] } else { [1.0f32, 0.0, 0.0] };
                        let t1x = n[1] * ref_v[2] - n[2] * ref_v[1];
                        let t1y = n[2] * ref_v[0] - n[0] * ref_v[2];
                        let t1z = n[0] * ref_v[1] - n[1] * ref_v[0];
                        let t1l = psp_math::sqrtf_approx(t1x * t1x + t1y * t1y + t1z * t1z).max(1e-4);
                        let u0 = [t1x / t1l, t1y / t1l, t1z / t1l];
                        let v0 = [
                            n[1] * u0[2] - n[2] * u0[1],
                            n[2] * u0[0] - n[0] * u0[2],
                            n[0] * u0[1] - n[1] * u0[0],
                        ];
                        let r = d.radius * (0.82 + 0.42 * cool);
                        let ux = u0[0] * r;
                        let uy = u0[1] * r;
                        let uz = u0[2] * r;
                        let vx = v0[0] * r;
                        let vy = v0[1] * r;
                        let vz = v0[2] * r;
                        let cr = (255.0 * (0.55 + 0.45 * cool).min(1.0)) as u32;
                        let cg = (225.0 * cool * cool) as u32;
                        let cb = (110.0 * cool * cool * cool) as u32;
                        let ca = (242.0 * cool) as u32;
                        let col = (ca << 24) | (cb << 16) | (cg << 8) | cr;
                        let cx = d.pos[0] + n[0] * 0.022;
                        let cy = d.pos[1] + n[1] * 0.022;
                        let cz = d.pos[2] + n[2] * 0.022;
                        let q0 = TexShadowVert { u: 0.0, v: 0.0, color: col, x: cx - ux - vx, y: cy - uy - vy, z: cz - uz - vz };
                        let q1 = TexShadowVert { u: 1.0, v: 0.0, color: col, x: cx + ux - vx, y: cy + uy - vy, z: cz + uz - vz };
                        let q2 = TexShadowVert { u: 1.0, v: 1.0, color: col, x: cx + ux + vx, y: cy + uy + vy, z: cz + uz + vz };
                        let q3 = TexShadowVert { u: 0.0, v: 1.0, color: col, x: cx - ux + vx, y: cy - uy + vy, z: cz - uz + vz };
                        gverts.add(wi).write(q0);
                        gverts.add(wi + 1).write(q1);
                        gverts.add(wi + 2).write(q2);
                        gverts.add(wi + 3).write(q0);
                        gverts.add(wi + 4).write(q2);
                        gverts.add(wi + 5).write(q3);
                        wi += 6;
                    }
                    if wi > 0 {
                        sys::sceGumDrawArray(
                            GuPrimitive::Triangles,
                            VertexType::TEXTURE_32BITF | VertexType::COLOR_8888 | VertexType::VERTEX_32BITF | VertexType::TRANSFORM_3D,
                            wi as i32,
                            ptr::null_mut(),
                            gverts as *const c_void,
                        );
                        tris += (wi / 3) as u32;
                    }
                    sys::sceGuEnable(GuState::Dither);
                    sys::sceGuBlendFunc(BlendOp::Add, BlendFactor::SrcAlpha, BlendFactor::OneMinusSrcAlpha, 0, 0);
                    sys::sceGuSendCommandi(sys::GeCommand::FogColor, (fog_abgr & 0x00FF_FFFF) as i32);
                }
            }

            sys::sceGuTexWrap(GuTexWrapMode::Repeat, GuTexWrapMode::Repeat);
            sys::sceGuDepthMask(0);
            sys::sceGuDisable(GuState::Blend);
            sys::sceGuEnable(GuState::CullFace);
        }

        disable_world_ge_lights();
        sys::sceGuTexFilter(TextureFilter::Linear, TextureFilter::Linear);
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
        if player.scoped || player.zoom_level > 0 || player.health <= 0.0 {
            return Some(0);
        }
        let id = match player.weapons[player.active_weapon as usize].kind {
            WeaponKind::AssaultRifle | WeaponKind::PlasmaRifle | WeaponKind::SniperRifle | WeaponKind::RocketLauncher | WeaponKind::Shotgun => ModelId::AssaultRifleFp,
            WeaponKind::Pistol | WeaponKind::PlasmaPistol | WeaponKind::Needler => ModelId::PistolFp,
        };
        let model = self.find_model(id)?;
        let mut bound_tex: u16 = u16::MAX - 1;

        // 1. Halo CE figure-8 walk bob + gentle idle breathing
        let spd = psp_math::sqrtf_approx(player.vel[0] * player.vel[0] + player.vel[1] * player.vel[1]);
        let move_blend = if player.on_ground { (spd / 2.2).clamp(0.0, 1.0) } else { 0.0 };
        let (ws, wc) = sim_sin_cos(player.anim_phase * 7.8);
        let (is_s, _) = sim_sin_cos(player.anim_phase * 1.9);
        let bob_x = ws * 0.0085 * move_blend;
        let bob_y = (wc.abs() - 0.5) * 0.0095 * move_blend + is_s * 0.0018 * (1.0 - move_blend);
        let bob_roll = -ws * 0.032 * move_blend;

        // 2. Firing recoil kickback + muzzle climb
        let fire_max = if matches!(id, ModelId::PistolFp) { 10.0f32 } else { 6.0f32 };
        let fire_t = (player.fire_anim_ticks as f32 / fire_max).clamp(0.0, 1.0);
        let fire_kick = fire_t * fire_t;
        let recoil_z = fire_kick * if matches!(id, ModelId::PistolFp) { 0.028 } else { 0.019 };
        let recoil_pitch = fire_kick * if matches!(id, ModelId::PistolFp) { 0.16 } else { 0.075 };
        let recoil_y = fire_kick * 0.006;

        // 3. Multi-stage reload tilt, drop, and magazine slap
        let mut rel_y = 0.0f32;
        let mut rel_pitch = 0.0f32;
        let mut rel_roll = 0.0f32;
        if player.reload_timer > 0 {
            let spec = player.current_weapon_spec();
            let u = 1.0 - (player.reload_timer as f32 / (spec.reload_ticks as f32).max(1.0));
            let env = if u < 0.18 {
                u / 0.18
            } else if u < 0.80 {
                1.0
            } else {
                ((1.0 - u) / 0.20).max(0.0)
            };
            let slap = if u > 0.72 && u < 0.88 {
                let (ss, _) = sim_sin_cos(((u - 0.72) / 0.16) * core::f32::consts::PI);
                ss * 0.022
            } else {
                0.0
            };
            rel_y = -0.072 * env + slap;
            rel_pitch = -0.34 * env;
            rel_roll = 0.42 * env;
        }

        // 4. Melee bash lunge & cross-screen swing (`melee_cooldown` weapon_cd -> 0)
        let mut melee_x = 0.0f32;
        let mut melee_y = 0.0f32;
        let mut melee_z = 0.0f32;
        let mut melee_yaw = 0.0f32;
        let mut melee_pitch = 0.0f32;
        if player.melee_cooldown > 0 {
            let wkind = player.weapons[(player.active_weapon as usize).min(1)].kind;
            let total_ticks = halo_sim::weapon_melee_cooldown_ticks(wkind) as f32;
            let hit_delay = halo_sim::weapon_melee_hit_delay_ticks(wkind) as f32;
            let u = (1.0 - (player.melee_cooldown as f32 / total_ticks)).clamp(0.0, 1.0);
            let peak = (hit_delay / total_ticks).clamp(0.08, 0.45);
            let thrust = if u < peak {
                u / peak
            } else {
                ((1.0 - u) / (1.0 - peak)).max(0.0)
            };
            melee_x = -0.075 * thrust;
            melee_y = 0.015 * thrust;
            melee_z = -0.095 * thrust;
            melee_yaw = 0.52 * thrust;
            melee_pitch = -0.24 * thrust;
        }

        // 5. Weapon switch lower/raise (`swap_anim_ticks` 12 -> 0)
        let swap_t = (player.swap_anim_ticks as f32 / 12.0).clamp(0.0, 1.0);
        let swap_y = -0.14 * swap_t * swap_t;
        let swap_pitch = -0.45 * swap_t;

        // 6. Frag grenade throw dip (`throw_anim_ticks` 14 -> 0)
        let throw_t = (player.throw_anim_ticks as f32 / 14.0).clamp(0.0, 1.0);
        let (ts, _) = sim_sin_cos(throw_t * core::f32::consts::PI);
        let throw_y = -0.055 * ts;
        let throw_x = 0.032 * ts;

        // 7. Shield-hit flinch
        let flinch_roll = if player.hit_flash_ticks > 0 {
            0.09 * (player.hit_flash_ticks as f32 / 6.0)
        } else {
            0.0
        };

        sys::sceGuDisable(GuState::Fog);
        sys::sceGuDisable(GuState::CullFace);
        sys::sceGuTexFunc(TextureEffect::Modulate, TextureColorComponent::Rgba);
        sys::sceGuTexScale(32.0, 32.0);
        sys::sceGuTexOffset(0.0, 0.0);

        sys::sceGumMatrixMode(MatrixMode::Projection);
        sys::sceGumPushMatrix();
        sys::sceGumLoadIdentity();
        sys::sceGumPerspective(52.0, 480.0 / 272.0, 0.015, 2.5);

        sys::sceGumMatrixMode(MatrixMode::View);
        sys::sceGumLoadIdentity();
        sys::sceGumMatrixMode(MatrixMode::Model);
        sys::sceGumLoadIdentity();

        let (mx, my, mz, aim_yaw, aim_pitch) = match id {
            ModelId::AssaultRifleFp => (0.062f32, -0.095f32, -0.042f32, 0.006f32, 0.008f32),
            _ => (0.0180f32, -0.0696f32, -0.1518f32, 0.006f32, 0.015f32),
        };
        let mount = ScePspFVector3 {
            x: mx + bob_x + melee_x + throw_x,
            y: my + bob_y + recoil_y + rel_y + melee_y + swap_y + throw_y,
            z: mz + recoil_z + melee_z,
        };
        sys::sceGumTranslate(&mount);
        sys::sceGumRotateY(aim_yaw + melee_yaw);
        sys::sceGumRotateZ(bob_roll + rel_roll + flinch_roll);
        sys::sceGumRotateX(aim_pitch + recoil_pitch + rel_pitch + melee_pitch + swap_pitch - core::f32::consts::FRAC_PI_2);
        sys::sceGumRotateZ(core::f32::consts::FRAC_PI_2);

        let tris = self.draw_model(model, &mut bound_tex, tex_changes);
        sys::sceGumMatrixMode(MatrixMode::Projection);
        sys::sceGumPopMatrix();
        sys::sceGumMatrixMode(MatrixMode::Model);
        sys::sceGuEnable(GuState::CullFace);
        sys::sceGuTexScale(1.0, 1.0);
        Some(tris)
    }

    /// CP-6: Render a live slowly rotating 3D Spartan on the right half of `MenuScreen::PlayerProfile`,
    /// tinted live with `armor_color` CLUT (`(color % MP_COLOR_COUNT) + 1`) and wearing `helmet`.
    pub unsafe fn draw_profile_spartan_preview(
        &self,
        armor_color: u8,
        helmet: u8,
        visor_color: u8,
        armor: pack_format::campaign::Armor,
        close: bool,
        yaw: f32,
        phase: f32,
        tex_changes: &mut u32,
    ) -> u32 {
        let Some(bytes) = self.bytes() else { return 0 };
        let Some(hdr) = parse_shared_header(bytes) else { return 0 };
        let Some(models) = shared_models(bytes, hdr) else { return 0 };
        let Some(m) = models.iter().find(|m| m.model_id == 14) else { return 0 };
        let Some(parts) = model_parts(bytes, m) else { return 0 };
        let textures = shared_textures(bytes, hdr).unwrap_or(&[]);

        let team_clut: u8 = (armor_color % (pack_format::campaign::MP_COLOR_COUNT as u8)) + 1;
        let nodes = model_nodes(bytes, m).unwrap_or(&[]);
        let anims = model_anims(bytes, m).unwrap_or(&[]);
        let ncnt = nodes.len().min(MAX_SKEL_NODES);
        let m_norm = Mat4::from_translation(Vec3::new(m.center[0], m.center[1], m.center[2]))
            .mul(&Mat4::from_scale(Vec3::new(m.scale[0], m.scale[1], m.scale[2])));
        let inv_m_scale = [
            1.0 / m.scale[0].max(1e-4),
            1.0 / m.scale[1].max(1e-4),
            1.0 / m.scale[2].max(1e-4),
        ];

        // Compute smooth looping idle skeleton pose for the preview Spartan.
        let mut bone_mats = [IDENT_PSP_MAT; MAX_SKEL_NODES];
        let mut has_anim_pose = false;
        let mut head_local = RigidPose::IDENTITY;
        if ncnt > 0 && !anims.is_empty() {
            let mut bind_l = [RigidPose::IDENTITY; MAX_SKEL_NODES];
            let mut bind_g = [RigidPose::IDENTITY; MAX_SKEL_NODES];
            let mut bind_inv = [RigidPose::IDENTITY; MAX_SKEL_NODES];
            for n in 0..ncnt {
                let bn = &nodes[n];
                let bl = RigidPose { rot: q_conj(bn.rot), pos: bn.pos };
                bind_l[n] = bl;
                bind_g[n] = if bn.parent >= 0 && (bn.parent as usize) < n {
                    pose_mul(bind_g[bn.parent as usize], bl)
                } else {
                    bl
                };
                bind_inv[n] = pose_inv(bind_g[n]);
            }
            if ncnt > CYBORG_HEAD_NODE {
                head_local = bind_g[CYBORG_HEAD_NODE];
            }
            if let Some(clip) = anims
                .iter()
                .find(|c| c.clip_kind == pack_format::ANIM_CLIP_IDLE)
                .or_else(|| anims.first())
            {
                if let Some(poses) = anim_clip_poses(bytes, clip) {
                    let fcnt = (clip.frame_count as usize).max(1);
                    let c_ncnt = clip.node_count as usize;
                    let raw_f = phase * 30.0;
                    let f_mod = raw_f - ((raw_f as u32 / fcnt as u32) as f32) * (fcnt as f32);
                    let f0 = (f_mod as usize) % fcnt;
                    let f1 = (f0 + 1) % fcnt;
                    let frac = (f_mod - (f0 as f32)).clamp(0.0, 1.0);
                    let p0_base = f0 * c_ncnt;
                    let p1_base = f1 * c_ncnt;
                    const INV_32767: f32 = 1.0 / 32767.0;
                    let mut anim_g = [RigidPose::IDENTITY; MAX_SKEL_NODES];
                    for n in 0..ncnt {
                        let bn = &nodes[n];
                        // In the close-up, keep arms clear of the chest and shoulders.
                        let al = if !close && n < c_ncnt && p0_base + n < poses.len() && p1_base + n < poses.len() {
                            let p0 = &poses[p0_base + n];
                            let p1 = &poses[p1_base + n];
                            let q0 = q_conj([
                                p0.rot[0] as f32 * INV_32767,
                                p0.rot[1] as f32 * INV_32767,
                                p0.rot[2] as f32 * INV_32767,
                                p0.rot[3] as f32 * INV_32767,
                            ]);
                            let q1 = q_conj([
                                p1.rot[0] as f32 * INV_32767,
                                p1.rot[1] as f32 * INV_32767,
                                p1.rot[2] as f32 * INV_32767,
                                p1.rot[3] as f32 * INV_32767,
                            ]);
                            RigidPose {
                                rot: q_nlerp(q0, q1, frac),
                                pos: [
                                    p0.pos[0] + (p1.pos[0] - p0.pos[0]) * frac,
                                    p0.pos[1] + (p1.pos[1] - p0.pos[1]) * frac,
                                    p0.pos[2] + (p1.pos[2] - p0.pos[2]) * frac,
                                ],
                            }
                        } else {
                            bind_l[n]
                        };
                        anim_g[n] = if bn.parent >= 0 && (bn.parent as usize) < n {
                            pose_mul(anim_g[bn.parent as usize], al)
                        } else {
                            al
                        };
                        let delta = pose_mul(anim_g[n], bind_inv[n]);
                        bone_mats[n] = delta_to_ge_bone_matrix_inv(delta, m.center, m.scale, inv_m_scale);
                    }
                    if ncnt > CYBORG_HEAD_NODE {
                        head_local = anim_g[CYBORG_HEAD_NODE];
                    }
                    has_anim_pose = true;
                }
            }
        }
        let use_custom_helmet = helmet > 0 && ncnt > CYBORG_HEAD_NODE;
        if use_custom_helmet {
            bone_mats[CYBORG_HEAD_NODE] =
                collapsed_head_bone_matrix(head_local.pos, m.center, inv_m_scale);
        }

        // Frame the 3D Spartan cleanly inside the right-hand Profile preview stage (304..460, 66..184).
        sys::sceGuDepthMask(0);
        sys::sceGuClearDepth(0);
        sys::sceGuClear(sys::ClearBuffer::DEPTH_BUFFER_BIT);
        sys::sceGuEnable(GuState::ScissorTest);
        sys::sceGuScissor(304, 68, 460, 182);
        sys::sceGuViewport(2048 - 240 + 382, 2048 - 136 + 125, 156, 118);

        sys::sceGuEnable(GuState::DepthTest);
        sys::sceGuDepthFunc(DepthFunc::GreaterOrEqual);
        sys::sceGuDepthMask(0);
        sys::sceGuEnable(GuState::CullFace);
        sys::sceGuDisable(GuState::Fog);
        sys::sceGuDisable(GuState::Blend);
        sys::sceGuEnable(GuState::Texture2D);
        sys::sceGuTexFunc(TextureEffect::Modulate, TextureColorComponent::Rgba);
        sys::sceGuTexFilter(TextureFilter::Linear, TextureFilter::Linear);
        sys::sceGuTexScale(32.0, 32.0);
        sys::sceGuTexOffset(0.0, 0.0);

        sys::sceGumMatrixMode(MatrixMode::Projection);
        sys::sceGumPushMatrix();
        sys::sceGumLoadIdentity();
        sys::sceGumPerspective(36.0, 156.0 / 126.0, 0.20, 16.0);

        // NOTE: rust-psp's `sceGumLookAt` has an upstream bug that leaves View as Identity!
        // Build the exact right-handed look-at matrix directly (matching `main.rs:3227`).
        sys::sceGumMatrixMode(MatrixMode::View);
        sys::sceGumPushMatrix();
        let cam_pos = if close { [0.61, 0.0, 0.59] } else { [1.28f32, 0.0, 0.38] };
        let target = [0.0f32, 0.0, if close { 0.56 } else { 0.35 }];
        let fx = target[0] - cam_pos[0];
        let fy = target[1] - cam_pos[1];
        let fz = target[2] - cam_pos[2];
        let fl = psp_math::rsqrtf_approx((fx * fx + fy * fy + fz * fz).max(1e-6));
        let fwd = [fx * fl, fy * fl, fz * fl];
        // right = normalize(cross(fwd, up=[0,0,1])) = normalize([fwd.y, -fwd.x, 0])
        let rl = psp_math::rsqrtf_approx((fwd[1] * fwd[1] + fwd[0] * fwd[0]).max(1e-6));
        let right = [fwd[1] * rl, -fwd[0] * rl, 0.0];
        // cam_up = cross(right, fwd)
        let cam_up = [
            right[1] * fwd[2] - right[2] * fwd[1],
            right[2] * fwd[0] - right[0] * fwd[2],
            right[0] * fwd[1] - right[1] * fwd[0],
        ];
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

        let preview_env = WorldLightEnv {
            sun_dir_world: [0.68, -0.45, 0.58],
            sun_rgb: [1.0, 0.96, 0.90],
            spec_rgb: [1.0, 0.98, 0.92],
            rim_rgb: [0.35, 0.58, 0.95],
            ambient_rgb: [0.54, 0.56, 0.62],
        };
        setup_world_ge_lights(&preview_env, &[]);

        for k in 0..8u32 {
            sys::sceGuBoneMatrix(k, &IDENT_PSP_MAT);
        }

        let model_mat = Mat4::from_rotation_z(yaw).mul(&m_norm);
        let psp_mat = mat4_to_psp_m(model_mat);
        sys::sceGumMatrixMode(MatrixMode::Model);
        sys::sceGumLoadIdentity();
        sys::sceGumUpdateMatrix();
        sys::sceGuSetMatrix(MatrixMode::Model, &psp_mat);

        let mut bound_tex = u16::MAX;
        let mut tris = 0u32;
        let mut lit_on = false;
        for part in parts {
            if use_custom_helmet
                && part.bone_count == 1
                && part.bones[0] == CYBORG_HEAD_NODE as u8
            {
                continue;
            }
            let is_add = part.preset >= SurfacePreset::Additive as u8;
            let has_normals = (part.flags & PART_FLAG_NORMALS) != 0;
            let want_lit = has_normals && !is_add;
            if want_lit && !lit_on {
                set_world_model_material(14);
                lit_on = true;
            } else if !want_lit && lit_on {
                sys::sceGuDisable(GuState::Lighting);
                sys::sceGuLightMode(LightMode::SingleColor);
                lit_on = false;
            }
            if is_add {
                // Authentic Halo CE `schi` additive glowing armor LEDs (`light shield` / `light shield generator`):
                // true One+One additive blend with Z-write off so dark pixels stay 100% transparent in Player Profile too!
                sys::sceGuEnable(GuState::Blend);
                sys::sceGuBlendFunc(BlendOp::Add, BlendFactor::Fix, BlendFactor::Fix, 0x00FF_FFFF, 0x00FF_FFFF);
                sys::sceGuDepthMask(1);
            } else {
                sys::sceGuDepthMask(0);
                sys::sceGuBlendFunc(BlendOp::Add, BlendFactor::SrcAlpha, BlendFactor::OneMinusSrcAlpha, 0, 0);
                sys::sceGuDisable(GuState::Blend);
            }
            let is_stock_visor = !use_custom_helmet
                && visor_color > 0
                && part.bone_count == 1
                && part.bones[0] == CYBORG_HEAD_NODE as u8;
            if is_stock_visor {
                let vi = (visor_color as usize) % pack_format::campaign::VISOR_COLOR_COUNT;
                sys::sceGuTexEnvColor(pack_format::campaign::VISOR_COLOR_ABGR[vi]);
                sys::sceGuTexFunc(TextureEffect::Blend, TextureColorComponent::Rgba);
            }
            self.bind_texture(bytes, textures, part.texture_index, team_clut, &mut bound_tex, tex_changes);
            let norm_flag = if has_normals { VertexType::NORMAL_8BIT } else { VertexType::empty() };
            if (part.flags & PART_FLAG_SKINNED) != 0 && has_anim_pose {
                if let Some((vptr, vcnt)) = shared_skinned_part_ptr(bytes, part) {
                    let bc = (part.bone_count as usize).min(8);
                    for k in 0..bc {
                        let gb_idx = (part.bones[k] as usize).min(MAX_SKEL_NODES - 1);
                        sys::sceGuBoneMatrix(k as u32, &bone_mats[gb_idx]);
                    }
                    let vtype = shared_weights_vtype(part)
                        | VertexType::TEXTURE_16BIT
                        | VertexType::COLOR_5650
                        | norm_flag
                        | VertexType::VERTEX_16BIT
                        | VertexType::TRANSFORM_3D;
                    sys::sceGuDrawArray(GuPrimitive::Triangles, vtype, vcnt as i32, ptr::null_mut(), vptr);
                    tris += (vcnt / 3) as u32;
                }
            } else if let Some(verts) = model_part_lit_vertices(bytes, part) {
                sys::sceGuDrawArray(
                    GuPrimitive::Triangles,
                    VertexType::TEXTURE_16BIT
                        | VertexType::COLOR_5650
                        | VertexType::NORMAL_8BIT
                        | VertexType::VERTEX_16BIT
                        | VertexType::TRANSFORM_3D,
                    verts.len() as i32,
                    ptr::null_mut(),
                    verts.as_ptr() as *const c_void,
                );
                tris += (verts.len() / 3) as u32;
            } else if let Some(verts) = model_part_vertices(bytes, part) {
                sys::sceGuDrawArray(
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
            if is_stock_visor {
                sys::sceGuTexFunc(TextureEffect::Modulate, TextureColorComponent::Rgba);
            }
        }

        if lit_on {
            sys::sceGuDisable(GuState::Lighting);
            sys::sceGuLightMode(LightMode::SingleColor);
        }
        sys::sceGuDepthMask(0);
        sys::sceGuBlendFunc(BlendOp::Add, BlendFactor::SrcAlpha, BlendFactor::OneMinusSrcAlpha, 0, 0);
        sys::sceGuDisable(GuState::Blend);
        if ncnt > 14 {
            tris += draw_body_armor(armor, team_clut, &psp_mat, &bone_mats, m.center, inv_m_scale, 0, tex_changes);
        }
        if use_custom_helmet {
            let h_ext = crate::helmets::helmet_extent();
            let h_mat = mat4_to_psp_m(
                Mat4::from_rotation_z(yaw)
                    .mul(&pose_to_mat4(head_local))
                    .mul(&Mat4::from_scale(Vec3::new(h_ext, h_ext, h_ext))),
            );
            tris += crate::helmets::draw_piece(helmet, team_clut, visor_color, armor, &h_mat, 0, tex_changes);
        }
        sys::sceGuDisable(GuState::Light0);
        sys::sceGuDisable(GuState::Light1);
        sys::sceGuDisable(GuState::Blend);
        sys::sceGuDepthMask(0);
        sys::sceGuEnable(GuState::CullFace);
        sys::sceGuTexScale(1.0, 1.0);
        sys::sceGumMatrixMode(MatrixMode::View);
        sys::sceGumPopMatrix();
        sys::sceGumMatrixMode(MatrixMode::Projection);
        sys::sceGumPopMatrix();
        sys::sceGumMatrixMode(MatrixMode::Model);
        sys::sceGuViewport(2048, 2048, 480, 272);
        sys::sceGuScissor(0, 0, 480, 272);
        tris
    }
}

/// Wave 3: Render 3D CTF Flags (metallic poles + animated waving Red/Blue cloth pennants + base beacons)
/// and 3D King of the Hill perimeter rings & vertical light columns in world space.
/// Strictly restores GU state (`CullFace`, `DepthMask`, `Blend`, `Texture2D`, `Fog`) for real PSP-3000 hardware.
pub unsafe fn draw_mp_objectives_3d(world: &World) -> u32 {
    use halo_net::play::objective::{FLAG_CARRIED, HILL_CONTESTED};
    use pack_format::campaign::MpMode;

    #[repr(C, align(4))]
    #[derive(Clone, Copy)]
    struct ObjVert {
        color: u32,
        x: f32,
        y: f32,
        z: f32,
    }

    let mode = world.mp_config.mode;
    if !mode.is_objective() {
        return 0;
    }

    sys::sceGumMatrixMode(MatrixMode::Model);
    sys::sceGumLoadIdentity();
    sys::sceGuDisable(GuState::Texture2D);
    sys::sceGuDisable(GuState::Lighting);
    sys::sceGuDisable(GuState::CullFace);
    sys::sceGuDisable(GuState::Fog);
    sys::sceGuEnable(GuState::DepthTest);

    let mut tris = 0u32;
    let phase = (world.tick_count as f32) * 0.14;

    if mode == MpMode::CaptureTheFlag {
        // 1. Draw both Red (0) & Blue (1) flags + glowing base rings!
        let team_cols: [(u32, u32, u32); 2] = [
            (0xFF28_28F0, 0xFF18_18A8, 0x5824_24E8), // Red: bright cloth, shaded cloth, translucent base halo
            (0xFFF0_6820, 0xFFA8_4410, 0x58E8_6820), // Blue: bright cloth, shaded cloth, translucent base halo
        ];
        for ft in 0..2 {
            let f = world.mp_objective.flags[ft];
            let (cloth_hi, cloth_lo, base_halo) = team_cols[ft];

            // Translucent ground capture ring around each team's home flag base
            sys::sceGuEnable(GuState::Blend);
            sys::sceGuBlendFunc(BlendOp::Add, BlendFactor::SrcAlpha, BlendFactor::OneMinusSrcAlpha, 0, 0);
            sys::sceGuDepthMask(1);
            const SEGS: usize = 12;
            let ring_ptr = sys::sceGuGetMemory((SEGS * 6 * core::mem::size_of::<ObjVert>()) as i32) as *mut ObjVert;
            if !ring_ptr.is_null() {
                let bp = f.base_pos;
                let r_in = 0.72f32;
                let r_out = 0.96f32;
                for s in 0..SEGS {
                    let a0 = (s as f32) * (core::f32::consts::TAU / SEGS as f32);
                    let a1 = ((s + 1) as f32) * (core::f32::consts::TAU / SEGS as f32);
                    let (s0, c0) = halo_sim::sim_sin_cos(a0);
                    let (s1, c1) = halo_sim::sim_sin_cos(a1);
                    let z = bp[2] + 0.06;
                    let i0 = ObjVert { color: base_halo, x: bp[0] + c0 * r_in, y: bp[1] + s0 * r_in, z };
                    let o0 = ObjVert { color: base_halo, x: bp[0] + c0 * r_out, y: bp[1] + s0 * r_out, z };
                    let i1 = ObjVert { color: base_halo, x: bp[0] + c1 * r_in, y: bp[1] + s1 * r_in, z };
                    let o1 = ObjVert { color: base_halo, x: bp[0] + c1 * r_out, y: bp[1] + s1 * r_out, z };
                    let o = s * 6;
                    *ring_ptr.add(o) = i0;
                    *ring_ptr.add(o + 1) = o0;
                    *ring_ptr.add(o + 2) = o1;
                    *ring_ptr.add(o + 3) = i0;
                    *ring_ptr.add(o + 4) = o1;
                    *ring_ptr.add(o + 5) = i1;
                }
                sys::sceGumDrawArray(
                    GuPrimitive::Triangles,
                    VertexType::COLOR_8888 | VertexType::VERTEX_32BITF | VertexType::TRANSFORM_3D,
                    (SEGS * 6) as i32,
                    ptr::null_mut(),
                    ring_ptr as *const c_void,
                );
                tris += (SEGS * 2) as u32;
            }
            sys::sceGuDepthMask(0);
            sys::sceGuDisable(GuState::Blend);

            // Skip drawing world 3P flag on local player's own head (local carrier sees 1P flag viewmodel!)
            if f.state == FLAG_CARRIED && f.carrier as usize == world.player_index {
                continue;
            }

            // When dropped away from base, draw a pulsing ground beacon ring around the upright pole
            // so defenders (touch-return) and attackers (re-grab) can immediately spot the drop point!
            if f.state == halo_net::play::objective::FLAG_DROPPED {
                let pulse_hi = ((world.tick_count / 8) & 1) == 0;
                let drop_ring_col = if ft == 0 {
                    if pulse_hi { 0xB038_48FFu32 } else { 0x6020_28C8u32 }
                } else if pulse_hi {
                    0xB0FF_B038u32
                } else {
                    0x60C8_7820u32
                };
                sys::sceGuEnable(GuState::Blend);
                sys::sceGuBlendFunc(BlendOp::Add, BlendFactor::SrcAlpha, BlendFactor::OneMinusSrcAlpha, 0, 0);
                sys::sceGuDepthMask(1);
                let ring_ptr = sys::sceGuGetMemory((SEGS * 6 * core::mem::size_of::<ObjVert>()) as i32) as *mut ObjVert;
                if !ring_ptr.is_null() {
                    let r_in = 0.42f32;
                    let r_out = 0.78f32;
                    let z = f.pos[2] + 0.05;
                    for s in 0..SEGS {
                        let a0 = (s as f32) * (core::f32::consts::TAU / SEGS as f32);
                        let a1 = ((s + 1) as f32) * (core::f32::consts::TAU / SEGS as f32);
                        let (s0, c0) = halo_sim::sim_sin_cos(a0);
                        let (s1, c1) = halo_sim::sim_sin_cos(a1);
                        let i0 = ObjVert { color: drop_ring_col, x: f.pos[0] + c0 * r_in, y: f.pos[1] + s0 * r_in, z };
                        let o0 = ObjVert { color: drop_ring_col, x: f.pos[0] + c0 * r_out, y: f.pos[1] + s0 * r_out, z };
                        let i1 = ObjVert { color: drop_ring_col, x: f.pos[0] + c1 * r_in, y: f.pos[1] + s1 * r_in, z };
                        let o1 = ObjVert { color: drop_ring_col, x: f.pos[0] + c1 * r_out, y: f.pos[1] + s1 * r_out, z };
                        let o = s * 6;
                        *ring_ptr.add(o) = i0;
                        *ring_ptr.add(o + 1) = o0;
                        *ring_ptr.add(o + 2) = o1;
                        *ring_ptr.add(o + 3) = i0;
                        *ring_ptr.add(o + 4) = o1;
                        *ring_ptr.add(o + 5) = i1;
                    }
                    sys::sceGumDrawArray(
                        GuPrimitive::Triangles,
                        VertexType::COLOR_8888 | VertexType::VERTEX_32BITF | VertexType::TRANSFORM_3D,
                        (SEGS * 6) as i32,
                        ptr::null_mut(),
                        ring_ptr as *const c_void,
                    );
                    tris += (SEGS * 2) as u32;
                }
                sys::sceGuDepthMask(0);
                sys::sceGuDisable(GuState::Blend);
            }

            let mut fp = f.pos;
            let mut dir_x = 1.0f32;
            let mut dir_y = 0.0f32;
            let mut swing_fwd = 0.0f32;
            let mut swing_side = 0.0f32;
            if f.state == FLAG_CARRIED && (f.carrier as usize) < halo_sim::MAX_BIPEDS {
                let cb = &world.bipeds[f.carrier as usize];
                let (sy, cy) = halo_sim::sim_sin_cos(cb.yaw);
                fp = [cb.pos[0] - cy * 0.22, cb.pos[1] - sy * 0.22, cb.pos[2] + 0.35];
                dir_x = -cy;
                dir_y = -sy;
                // 3rd-person Halo CE flag melee bash: whip the carried pole forward & across screen,
                // peaking at retail `key_frame_index = 6` (`melee_cooldown = 24`) and returning smoothly!
                if cb.melee_cooldown > 0 {
                    let elapsed = (halo_sim::FLAG_MELEE_COOLDOWN_TICKS as i32 - cb.melee_cooldown as i32).max(0) as f32;
                    let swing = if elapsed <= 6.0 {
                        elapsed / 6.0
                    } else {
                        (1.0 - (elapsed - 6.0) / 18.0).clamp(0.0, 1.0)
                    };
                    fp[0] += cy * (0.42 * swing);
                    fp[1] += sy * (0.42 * swing);
                    fp[2] += 0.10 * swing;
                    swing_fwd = 1.15 * swing;
                    swing_side = -0.35 * swing;
                }
            }
            let perp_x = -dir_y;
            let perp_y = dir_x;

            // Pole (2 crossed quads = 4 tris) + 3-segment waving cloth banner (6 tris) = 10 tris = 30 verts!
            const FLAG_VERTS: usize = 30;
            let vptr = sys::sceGuGetMemory((FLAG_VERTS * core::mem::size_of::<ObjVert>()) as i32) as *mut ObjVert;
            if !vptr.is_null() {
                let pole_h = 2.05f32;
                let pr = 0.032f32;
                let pole_hi = 0xFFD8_D8D8u32;
                let pole_lo = 0xFF8A_8A92u32;
                let top_off_x = (-dir_x) * swing_fwd + perp_x * swing_side;
                let top_off_y = (-dir_y) * swing_fwd + perp_y * swing_side;
                let top_off_z = -0.45 * swing_fwd;
                let tx = fp[0] + top_off_x;
                let ty = fp[1] + top_off_y;
                let tz = fp[2] + pole_h + top_off_z;
                let mut vi = 0usize;
                let mut push_quad = |a: ObjVert, b: ObjVert, c: ObjVert, d: ObjVert| {
                    *vptr.add(vi) = a;
                    *vptr.add(vi + 1) = b;
                    *vptr.add(vi + 2) = c;
                    *vptr.add(vi + 3) = a;
                    *vptr.add(vi + 4) = c;
                    *vptr.add(vi + 5) = d;
                    vi += 6;
                };
                // Pole strip A
                push_quad(
                    ObjVert { color: pole_lo, x: fp[0] - pr, y: fp[1], z: fp[2] },
                    ObjVert { color: pole_lo, x: fp[0] + pr, y: fp[1], z: fp[2] },
                    ObjVert { color: pole_hi, x: tx + pr, y: ty, z: tz },
                    ObjVert { color: pole_hi, x: tx - pr, y: ty, z: tz },
                );
                // Pole strip B
                push_quad(
                    ObjVert { color: pole_lo, x: fp[0], y: fp[1] - pr, z: fp[2] },
                    ObjVert { color: pole_lo, x: fp[0], y: fp[1] + pr, z: fp[2] },
                    ObjVert { color: pole_hi, x: tx, y: ty + pr, z: tz },
                    ObjVert { color: pole_hi, x: tx, y: ty - pr, z: tz },
                );
                // 3-segment waving pennant cloth near top of pole
                let top_z = tz - 0.04;
                let bot_z = tz - 0.66;
                let seg_len = 0.34f32;
                let mut prev_x = tx;
                let mut prev_y = ty;
                let mut prev_t = top_z;
                let mut prev_b = bot_z;
                for seg in 1..=3 {
                    let frac = (seg as f32) / 3.0;
                    let (sw, _) = halo_sim::sim_sin_cos(phase + (ft as f32) * 1.7 + (seg as f32) * 1.15);
                    let flutter = sw * 0.09 * frac;
                    let nx = tx + dir_x * (seg_len * seg as f32) + perp_x * flutter;
                    let ny = ty + dir_y * (seg_len * seg as f32) + perp_y * flutter;
                    let nt = top_z - 0.06 * frac;
                    let nb = bot_z + 0.14 * frac;
                    let col = if seg == 2 { cloth_lo } else { cloth_hi };
                    push_quad(
                        ObjVert { color: cloth_hi, x: prev_x, y: prev_y, z: prev_b },
                        ObjVert { color: col, x: nx, y: ny, z: nb },
                        ObjVert { color: col, x: nx, y: ny, z: nt },
                        ObjVert { color: cloth_hi, x: prev_x, y: prev_y, z: prev_t },
                    );
                    prev_x = nx;
                    prev_y = ny;
                    prev_t = nt;
                    prev_b = nb;
                }
                sys::sceGumDrawArray(
                    GuPrimitive::Triangles,
                    VertexType::COLOR_8888 | VertexType::VERTEX_32BITF | VertexType::TRANSFORM_3D,
                    vi as i32,
                    ptr::null_mut(),
                    vptr as *const c_void,
                );
                tris += (vi / 3) as u32;
            }
        }
    } else if mode.is_koth() {
        // Authentic Halo CE King of the Hill perimeter (`ChupathingyCE/source/game/game_engine_king.c:243-325`):
        // Renders upright glowing Bungie Forerunner notched-shield holographic markers
        // (`scenery\hilltop\bitmaps\hilltop`) tiled cleanly around EVERY edge of the exact retail
        // convex-hull hill polygon at `0.85 wu` height (with procedural Forerunner marker fallback
        // if an older un-recooked `hud.hpak` lacks `KothHilltop`).
        let hill = world.mp_objective.active_hill(world.script_vm.mission_id);
        let pts = hill.pts;
        let owner = world.mp_objective.hill_owner;
        let pulse = ((world.tick_count >> 2) & 1) == 0;
        // ABGR (`0xAABBGGRR`): iconic Halo CE translucent sunlit gold by default, clear state tints for hold/enemy/contested.
        let marker_col = if owner == HILL_CONTESTED {
            if pulse { 0xDC38_42FFu32 } else { 0xDC58_D2FFu32 }
        } else if owner >= 0 && owner as usize == world.player_index {
            0xDC68_F488u32 // Luminous gold-emerald: YOU control the hill
        } else if owner >= 0 {
            0xDC44_52FFu32 // Glowing crimson: Enemy controls the hill
        } else {
            0xDC54_D2FFu32 // Iconic Halo CE golden-amber Forerunner holo-markers
        };

        sys::sceGuEnable(GuState::Blend);
        sys::sceGuBlendFunc(BlendOp::Add, BlendFactor::SrcAlpha, BlendFactor::OneMinusSrcAlpha, 0, 0);
        sys::sceGuDepthMask(1);

        let n = pts.len();
        if n >= 3 {
            // Compute exact tile counts along each polygon edge (~1.70 wu per Bungie tall+short pylon pair)
            const MAX_TILES: usize = 48;
            let mut total_tiles = 0usize;
            let mut edge_tiles = [1usize; 12];
            for i in 0..n.min(12) {
                let p0 = pts[i];
                let p1 = pts[(i + 1) % n];
                let ex = p1[0] - p0[0];
                let ey = p1[1] - p0[1];
                let elen = psp_math::sqrtf_approx(ex * ex + ey * ey);
                let t = ((elen / 1.70) + 0.45) as usize;
                let tc = t.clamp(1, 8).min(MAX_TILES.saturating_sub(total_tiles));
                edge_tiles[i] = tc;
                total_tiles += tc;
            }
            let pylon_h = 0.78f32; // Retail Halo CE `game_engine_king.c:294`: `z + 0.8f`

            let hill_tex = crate::hud_assets::sprite_rect(pack_format::hud_pack::HudSpriteId::KothHilltop)
                .and_then(|rc| crate::hud_assets::bind_hud_atlas_3d().map(|dims| (rc, dims)));
            if let Some((rc, (aw, ah))) = hill_tex {
                #[repr(C, align(4))]
                #[derive(Clone, Copy)]
                struct HillTexVert {
                    u: f32,
                    v: f32,
                    color: u32,
                    x: f32,
                    y: f32,
                    z: f32,
                }
                let inv_w = 1.0f32 / (aw as f32).max(1.0);
                let inv_h = 1.0f32 / (ah as f32).max(1.0);
                let u0 = (rc.u as f32 + 0.5) * inv_w;
                let u1 = ((rc.u + rc.w) as f32 - 0.5) * inv_w;
                let v0 = (rc.v as f32 + 0.5) * inv_h;
                let v1 = ((rc.v + rc.h) as f32 - 0.5) * inv_h;

                let vptr = sys::sceGuGetMemory((total_tiles * 6 * core::mem::size_of::<HillTexVert>()) as i32)
                    as *mut HillTexVert;
                if !vptr.is_null() && total_tiles > 0 {
                    let mut vi = 0usize;
                    for i in 0..n.min(12) {
                        let tc = edge_tiles[i];
                        if tc == 0 {
                            continue;
                        }
                        let p0 = pts[i];
                        let p1 = pts[(i + 1) % n];
                        let inv_t = 1.0f32 / (tc as f32);
                        for s in 0..tc {
                            let f0 = (s as f32) * inv_t;
                            let f1 = ((s + 1) as f32) * inv_t;
                            let ax = p0[0] + (p1[0] - p0[0]) * f0;
                            let ay = p0[1] + (p1[1] - p0[1]) * f0;
                            let az = p0[2] + (p1[2] - p0[2]) * f0 + 0.02;
                            let bx = p0[0] + (p1[0] - p0[0]) * f1;
                            let by = p0[1] + (p1[1] - p0[1]) * f1;
                            let bz = p0[2] + (p1[2] - p0[2]) * f1 + 0.02;
                            *vptr.add(vi) = HillTexVert { u: u0, v: v1, color: marker_col, x: ax, y: ay, z: az };
                            *vptr.add(vi + 1) = HillTexVert { u: u1, v: v1, color: marker_col, x: bx, y: by, z: bz };
                            *vptr.add(vi + 2) = HillTexVert { u: u1, v: v0, color: marker_col, x: bx, y: by, z: bz + pylon_h };
                            *vptr.add(vi + 3) = HillTexVert { u: u0, v: v1, color: marker_col, x: ax, y: ay, z: az };
                            *vptr.add(vi + 4) = HillTexVert { u: u1, v: v0, color: marker_col, x: bx, y: by, z: bz + pylon_h };
                            *vptr.add(vi + 5) = HillTexVert { u: u0, v: v0, color: marker_col, x: ax, y: ay, z: az + pylon_h };
                            vi += 6;
                        }
                    }
                    sys::sceGumDrawArray(
                        GuPrimitive::Triangles,
                        VertexType::TEXTURE_32BITF | VertexType::COLOR_8888 | VertexType::VERTEX_32BITF | VertexType::TRANSFORM_3D,
                        vi as i32,
                        ptr::null_mut(),
                        vptr as *const c_void,
                    );
                    tris += (vi / 3) as u32;
                }
                sys::sceGuTexWrap(GuTexWrapMode::Repeat, GuTexWrapMode::Repeat);
            } else {
                // Crisp procedural Halo CE Forerunner notched tall-shield + short-chevron marker fallback
                // (never draws an ugly solid wall even on older un-recooked `hud.hpak` files!)
                let max_verts = total_tiles * 24;
                let vptr = sys::sceGuGetMemory((max_verts * core::mem::size_of::<ObjVert>()) as i32)
                    as *mut ObjVert;
                if !vptr.is_null() && total_tiles > 0 {
                    let mut vi = 0usize;
                    let mut push_rect_along = |p0: [f32; 3], p1: [f32; 3], f0: f32, f1: f32, z_lo: f32, z_hi: f32, col: u32| {
                        let ax = p0[0] + (p1[0] - p0[0]) * f0;
                        let ay = p0[1] + (p1[1] - p0[1]) * f0;
                        let az = p0[2] + (p1[2] - p0[2]) * f0;
                        let bx = p0[0] + (p1[0] - p0[0]) * f1;
                        let by = p0[1] + (p1[1] - p0[1]) * f1;
                        let bz = p0[2] + (p1[2] - p0[2]) * f1;
                        *vptr.add(vi) = ObjVert { color: col, x: ax, y: ay, z: az + z_lo };
                        *vptr.add(vi + 1) = ObjVert { color: col, x: bx, y: by, z: bz + z_lo };
                        *vptr.add(vi + 2) = ObjVert { color: col, x: bx, y: by, z: bz + z_hi };
                        *vptr.add(vi + 3) = ObjVert { color: col, x: ax, y: ay, z: az + z_lo };
                        *vptr.add(vi + 4) = ObjVert { color: col, x: bx, y: by, z: bz + z_hi };
                        *vptr.add(vi + 5) = ObjVert { color: col, x: ax, y: ay, z: az + z_hi };
                        vi += 6;
                    };
                    for i in 0..n.min(12) {
                        let tc = edge_tiles[i];
                        if tc == 0 {
                            continue;
                        }
                        let p0 = pts[i];
                        let p1 = pts[(i + 1) % n];
                        let inv_t = 1.0f32 / (tc as f32);
                        for s in 0..tc {
                            let base = (s as f32) * inv_t;
                            // Tall notched Forerunner shield: left fin + center core + right fin
                            push_rect_along(p0, p1, base + 0.08 * inv_t, base + 0.21 * inv_t, 0.02, 0.84, marker_col);
                            push_rect_along(p0, p1, base + 0.22 * inv_t, base + 0.34 * inv_t, 0.24, 0.72, marker_col);
                            push_rect_along(p0, p1, base + 0.35 * inv_t, base + 0.48 * inv_t, 0.02, 0.84, marker_col);
                            // Shorter companion Forerunner chevron beside it
                            push_rect_along(p0, p1, base + 0.64 * inv_t, base + 0.90 * inv_t, 0.02, 0.48, marker_col);
                        }
                    }
                    sys::sceGumDrawArray(
                        GuPrimitive::Triangles,
                        VertexType::COLOR_8888 | VertexType::VERTEX_32BITF | VertexType::TRANSFORM_3D,
                        vi as i32,
                        ptr::null_mut(),
                        vptr as *const c_void,
                    );
                    tris += (vi / 3) as u32;
                }
            }
        }
        sys::sceGuDepthMask(0);
        sys::sceGuDisable(GuState::Blend);
    } else if mode.is_oddball() {
        // Oddball pulsing gold-ivory beacon ring on ground when loose (`FLAG_AT_BASE` / `FLAG_DROPPED`)
        let ball = world.mp_objective.ball;
        if ball.state != FLAG_CARRIED {
            let pulse_hi = ((world.tick_count / 7) & 1) == 0;
            let ring_col = if pulse_hi { 0xB858_E8FFu32 } else { 0x6430_B0E0u32 };
            sys::sceGuEnable(GuState::Blend);
            sys::sceGuBlendFunc(BlendOp::Add, BlendFactor::SrcAlpha, BlendFactor::OneMinusSrcAlpha, 0, 0);
            sys::sceGuDepthMask(1);
            const SEGS: usize = 12;
            let ring_ptr = sys::sceGuGetMemory((SEGS * 6 * core::mem::size_of::<ObjVert>()) as i32) as *mut ObjVert;
            if !ring_ptr.is_null() {
                let r_in = 0.34f32;
                let r_out = 0.64f32;
                let z = ball.pos[2] + 0.05;
                for s in 0..SEGS {
                    let a0 = (s as f32) * (core::f32::consts::TAU / SEGS as f32);
                    let a1 = ((s + 1) as f32) * (core::f32::consts::TAU / SEGS as f32);
                    let (s0, c0) = halo_sim::sim_sin_cos(a0);
                    let (s1, c1) = halo_sim::sim_sin_cos(a1);
                    let i0 = ObjVert { color: ring_col, x: ball.pos[0] + c0 * r_in, y: ball.pos[1] + s0 * r_in, z };
                    let o0 = ObjVert { color: ring_col, x: ball.pos[0] + c0 * r_out, y: ball.pos[1] + s0 * r_out, z };
                    let i1 = ObjVert { color: ring_col, x: ball.pos[0] + c1 * r_in, y: ball.pos[1] + s1 * r_in, z };
                    let o1 = ObjVert { color: ring_col, x: ball.pos[0] + c1 * r_out, y: ball.pos[1] + s1 * r_out, z };
                    let o = s * 6;
                    *ring_ptr.add(o) = i0;
                    *ring_ptr.add(o + 1) = o0;
                    *ring_ptr.add(o + 2) = o1;
                    *ring_ptr.add(o + 3) = i0;
                    *ring_ptr.add(o + 4) = o1;
                    *ring_ptr.add(o + 5) = i1;
                }
                sys::sceGumDrawArray(
                    GuPrimitive::Triangles,
                    VertexType::COLOR_8888 | VertexType::VERTEX_32BITF | VertexType::TRANSFORM_3D,
                    (SEGS * 6) as i32,
                    ptr::null_mut(),
                    ring_ptr as *const c_void,
                );
                tris += (SEGS * 2) as u32;
            }
            sys::sceGuDepthMask(0);
            sys::sceGuDisable(GuState::Blend);
        }
    }

    sys::sceGuEnable(GuState::CullFace);
    sys::sceGuEnable(GuState::Texture2D);
    tris
}


/// Fallback first-person vertical CTF Flag pole when an older `fp_weapons.hpak` lacks `wid=8` (`weapons\flag\fp\fp`).
pub unsafe fn draw_fp_flag_viewmodel(_flag_team: u8, tick: u32, melee_cd: u8) -> u32 {
    #[repr(C, align(4))]
    #[derive(Clone, Copy)]
    struct ObjVert {
        color: u32,
        x: f32,
        y: f32,
        z: f32,
    }
    sys::sceGuDisable(GuState::Fog);
    sys::sceGuDisable(GuState::Texture2D);
    sys::sceGuDisable(GuState::Lighting);
    sys::sceGuDisable(GuState::CullFace);
    sys::sceGumMatrixMode(MatrixMode::View);
    sys::sceGumLoadIdentity();
    sys::sceGumMatrixMode(MatrixMode::Model);
    sys::sceGumLoadIdentity();

    let (bob_s, _) = halo_sim::sim_sin_cos((tick as f32) * 0.14);
    let swing = if melee_cd > 0 {
        let elapsed = (halo_sim::FLAG_MELEE_COOLDOWN_TICKS as i32 - melee_cd as i32).max(0) as f32;
        if elapsed <= 6.0 {
            (elapsed / 6.0) * 0.34
        } else {
            (1.0 - (elapsed - 6.0) / 20.0).clamp(0.0, 1.0) * 0.34
        }
    } else {
        0.0
    };
    let pos = ScePspFVector3 {
        x: 0.23 - swing * 0.48,
        y: -0.05 + bob_s * 0.008 + swing * 0.14,
        z: -0.52 - swing * 0.35,
    };
    sys::sceGumTranslate(&pos);
    sys::sceGumRotateZ(0.03 + swing * 0.9);
    sys::sceGumRotateX(-0.04 - swing * 0.7);

    let pole_hi = 0xFFE8_E2E4u32;
    let pole_mid = 0xFFB0_AAAEu32;
    let pole_lo = 0xFF68_6268u32;
    let vptr = sys::sceGuGetMemory((12 * core::mem::size_of::<ObjVert>()) as i32) as *mut ObjVert;
    let mut tris = 0u32;
    if !vptr.is_null() {
        let mut vi = 0usize;
        let mut push_quad = |a: ObjVert, b: ObjVert, c: ObjVert, d: ObjVert| {
            *vptr.add(vi) = a;
            *vptr.add(vi + 1) = b;
            *vptr.add(vi + 2) = c;
            *vptr.add(vi + 3) = a;
            *vptr.add(vi + 4) = c;
            *vptr.add(vi + 5) = d;
            vi += 6;
        };
        // Brushed vertical cylindrical flagpole shaft (matching retail Halo CE right-hand framing)
        push_quad(
            ObjVert { color: pole_lo, x: -0.026, y: -0.40, z: 0.0 },
            ObjVert { color: pole_hi, x: 0.004, y: -0.40, z: 0.015 },
            ObjVert { color: pole_hi, x: 0.004, y: 0.55, z: 0.015 },
            ObjVert { color: pole_lo, x: -0.026, y: 0.55, z: 0.0 },
        );
        push_quad(
            ObjVert { color: pole_hi, x: 0.004, y: -0.40, z: 0.015 },
            ObjVert { color: pole_mid, x: 0.028, y: -0.40, z: 0.0 },
            ObjVert { color: pole_mid, x: 0.028, y: 0.55, z: 0.0 },
            ObjVert { color: pole_hi, x: 0.004, y: 0.55, z: 0.015 },
        );
        sys::sceGumDrawArray(
            GuPrimitive::Triangles,
            VertexType::COLOR_8888 | VertexType::VERTEX_32BITF | VertexType::TRANSFORM_3D,
            vi as i32,
            ptr::null_mut(),
            vptr as *const c_void,
        );
        tris = (vi / 3) as u32;
    }
    sys::sceGuEnable(GuState::CullFace);
    sys::sceGuEnable(GuState::Texture2D);
    tris
}


/// Fallback first-person Oddball skull when an older `fp_weapons.hpak` lacks `wid=9` (`weapons\ball\fp\fp`).
pub unsafe fn draw_fp_ball_viewmodel(tick: u32, melee_cd: u8) -> u32 {
    #[repr(C, align(4))]
    #[derive(Clone, Copy)]
    struct ObjVert {
        color: u32,
        x: f32,
        y: f32,
        z: f32,
    }
    sys::sceGuDisable(GuState::Fog);
    sys::sceGuDisable(GuState::Texture2D);
    sys::sceGuDisable(GuState::Lighting);
    sys::sceGuDisable(GuState::CullFace);
    sys::sceGumMatrixMode(MatrixMode::View);
    sys::sceGumLoadIdentity();
    sys::sceGumMatrixMode(MatrixMode::Model);
    sys::sceGumLoadIdentity();

    let (bob_s, _) = halo_sim::sim_sin_cos((tick as f32) * 0.14);
    let swing = if melee_cd > 0 {
        let elapsed = (halo_sim::FLAG_MELEE_COOLDOWN_TICKS as i32 - melee_cd as i32).max(0) as f32;
        if elapsed <= 6.0 {
            (elapsed / 6.0) * 0.34
        } else {
            (1.0 - (elapsed - 6.0) / 20.0).clamp(0.0, 1.0) * 0.34
        }
    } else {
        0.0
    };
    let pos = ScePspFVector3 {
        x: 0.18 - swing * 0.36,
        y: -0.14 + bob_s * 0.010 + swing * 0.16,
        z: -0.44 - swing * 0.28,
    };
    sys::sceGumTranslate(&pos);
    sys::sceGumRotateY(-0.35 + swing * 0.8);
    sys::sceGumRotateX(0.10 - swing * 0.5);

    let hi = 0xFFD8_E4ECu32; // bone ivory highlight
    let mid = 0xFFB0_B8C2u32;
    let lo = 0xFF70_7882u32;
    let vptr = sys::sceGuGetMemory((24 * core::mem::size_of::<ObjVert>()) as i32) as *mut ObjVert;
    let mut tris = 0u32;
    if !vptr.is_null() {
        let r = 0.085f32;
        let t = ObjVert { color: hi, x: 0.0, y: r * 1.15, z: 0.0 };
        let b = ObjVert { color: lo, x: 0.0, y: -r * 0.95, z: 0.0 };
        let f = ObjVert { color: hi, x: 0.0, y: 0.0, z: r };
        let k = ObjVert { color: lo, x: 0.0, y: 0.0, z: -r };
        let l = ObjVert { color: mid, x: -r * 0.88, y: 0.0, z: 0.0 };
        let rg = ObjVert { color: mid, x: r * 0.88, y: 0.0, z: 0.0 };
        let faces: [(ObjVert, ObjVert, ObjVert); 8] = [
            (t, f, rg), (t, rg, k), (t, k, l), (t, l, f),
            (b, rg, f), (b, k, rg), (b, l, k), (b, f, l),
        ];
        for (i, (a, c, d)) in faces.iter().enumerate() {
            *vptr.add(i * 3) = *a;
            *vptr.add(i * 3 + 1) = *c;
            *vptr.add(i * 3 + 2) = *d;
        }
        sys::sceGumDrawArray(
            GuPrimitive::Triangles,
            VertexType::COLOR_8888 | VertexType::VERTEX_32BITF | VertexType::TRANSFORM_3D,
            24,
            ptr::null_mut(),
            vptr as *const c_void,
        );
        tris = 8;
    }
    sys::sceGuEnable(GuState::CullFace);
    sys::sceGuEnable(GuState::Texture2D);
    tris
}

/// Render translucent glowing cyan Forerunner containment barrier walls across ALL FOUR
/// walkable perimeter openings of the standalone `ff_halo` Firefight arena (South pass, West exit,
/// North valley, and East canyon gap). Restores all GU blend/cull/depth states for PSP-3000.
#[allow(dead_code)]
pub unsafe fn draw_firefight_barriers_3d(world: &World) -> u32 {
    use halo_sim::firefight::{FF_A30_X_MAX, FF_A30_X_MIN, FF_A30_Y_MAX, FF_A30_Y_MIN};

    if !world.firefight.active {
        return 0;
    }

    #[repr(C, align(4))]
    #[derive(Clone, Copy)]
    struct BarVert {
        color: u32,
        x: f32,
        y: f32,
        z: f32,
    }

    sys::sceGumMatrixMode(MatrixMode::Model);
    sys::sceGumLoadIdentity();
    sys::sceGuDisable(GuState::Texture2D);
    sys::sceGuDisable(GuState::Lighting);
    sys::sceGuDisable(GuState::CullFace);
    sys::sceGuDisable(GuState::Fog);
    sys::sceGuEnable(GuState::DepthTest);
    sys::sceGuEnable(GuState::Blend);
    sys::sceGuBlendFunc(BlendOp::Add, BlendFactor::SrcAlpha, BlendFactor::OneMinusSrcAlpha, 0, 0);
    sys::sceGuDepthMask(1);

    let pulse = 0.78 + 0.22 * halo_sim::sim_sin_cos((world.tick_count as f32) * 0.11).0;
    let a_wall = ((44.0 * pulse) as u32).clamp(24, 68);
    let a_rail = ((165.0 * pulse) as u32).clamp(110, 210);
    let col_lo = (a_wall << 24) | 0x00FF_C430; // soft Forerunner cyan-blue (ABGR)
    let col_hi = ((a_wall / 3) << 24) | 0x00FF_D860;
    let col_rail = (a_rail << 24) | 0x00FF_F078;

    // All 4 perimeter openings sealed corner-to-corner into the natural 85m canyon cliffs:
    // 1. South canyon pass (`y = FF_A30_Y_MIN`, `x = -25..22`)
    // 2. West valley & tunnel mouth (`x = FF_A30_X_MIN`, `y = 13.5..66.5`)
    // 3. North open valley (`y = FF_A30_Y_MAX`, `x = -25..22`)
    // 4. East ridge gap (`x = FF_A30_X_MAX`, `y = 31..55`)
    let walls: [([f32; 2], [f32; 2], f32, f32); 4] = [
        ([FF_A30_X_MIN, FF_A30_Y_MIN], [22.0, FF_A30_Y_MIN], 57.5, 71.0),
        ([FF_A30_X_MIN, FF_A30_Y_MIN], [FF_A30_X_MIN, FF_A30_Y_MAX], 57.5, 71.0),
        ([FF_A30_X_MIN, FF_A30_Y_MAX], [22.0, FF_A30_Y_MAX], 57.5, 71.0),
        ([FF_A30_X_MAX, 31.0], [FF_A30_X_MAX, 55.0], 57.5, 71.0),
    ];

    // Subdivide each barrier wall horizontally (~4.5 wu per segment) so real PSP-3000 GE hardware
    // NEVER guard-band clips long quads when the player walks right up against the barrier (`PAD=0.45`)!
    const SEGS_PER_WALL: [usize; 4] = [10, 12, 10, 6]; // 38 segments total × 24 verts = 912 verts (~14.6 KB transient)
    let total_segs: usize = SEGS_PER_WALL.iter().sum();
    let total_verts = total_segs * 24;
    let vptr = sys::sceGuGetMemory((total_verts * core::mem::size_of::<BarVert>()) as i32) as *mut BarVert;
    let mut tris = 0u32;
    if !vptr.is_null() {
        let mut cursor = 0usize;
        let scan_shift = ((world.tick_count % 90) as f32) * (1.2 / 90.0);
        for (wi, &(w0, w1, z0, z1)) in walls.iter().enumerate() {
            let segs = SEGS_PER_WALL[wi];
            let inv_s = 1.0 / (segs as f32);
            for s in 0..segs {
                let t0 = (s as f32) * inv_s;
                let t1 = ((s + 1) as f32) * inv_s;
                let p0 = [w0[0] + (w1[0] - w0[0]) * t0, w0[1] + (w1[1] - w0[1]) * t0];
                let p1 = [w0[0] + (w1[0] - w0[0]) * t1, w0[1] + (w1[1] - w0[1]) * t1];
                // Main curtain segment
                let q = [
                    BarVert { color: col_lo, x: p0[0], y: p0[1], z: z0 },
                    BarVert { color: col_lo, x: p1[0], y: p1[1], z: z0 },
                    BarVert { color: col_hi, x: p1[0], y: p1[1], z: z1 },
                    BarVert { color: col_lo, x: p0[0], y: p0[1], z: z0 },
                    BarVert { color: col_hi, x: p1[0], y: p1[1], z: z1 },
                    BarVert { color: col_hi, x: p0[0], y: p0[1], z: z1 },
                ];
                for v in q {
                    *vptr.add(cursor) = v;
                    cursor += 1;
                }
                // 3 horizontal glowing energy rails sliding gently upward
                for r in 0..3 {
                    let rz = z0 + 1.8 + (r as f32) * 3.1 + scan_shift;
                    let rh = 0.16f32;
                    let rq = [
                        BarVert { color: col_rail, x: p0[0], y: p0[1], z: rz },
                        BarVert { color: col_rail, x: p1[0], y: p1[1], z: rz },
                        BarVert { color: col_rail, x: p1[0], y: p1[1], z: rz + rh },
                        BarVert { color: col_rail, x: p0[0], y: p0[1], z: rz },
                        BarVert { color: col_rail, x: p1[0], y: p1[1], z: rz + rh },
                        BarVert { color: col_rail, x: p0[0], y: p0[1], z: rz + rh },
                    ];
                    for v in rq {
                        *vptr.add(cursor) = v;
                        cursor += 1;
                    }
                }
            }
        }
        sys::sceGumDrawArray(
            GuPrimitive::Triangles,
            VertexType::COLOR_8888 | VertexType::VERTEX_32BITF | VertexType::TRANSFORM_3D,
            cursor as i32,
            ptr::null_mut(),
            vptr as *const c_void,
        );
        tris = (cursor / 3) as u32;
    }

    sys::sceGuDepthMask(0);
    sys::sceGuDisable(GuState::Blend);
    sys::sceGuEnable(GuState::CullFace);
    sys::sceGuEnable(GuState::Texture2D);
    sys::sceGuEnable(GuState::Fog);
    tris
}
