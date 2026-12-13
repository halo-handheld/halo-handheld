//! Authentic First-Person Master Chief Hands + Weapon Hardware-Skinned Renderer (Phase 10C).
//!
//! Loads `ms0:/PSP/GAME/HALO/packs/ui/fp_weapons.hpak` (~1.9 MB) once at boot into `mission_arena`
//! and renders Master Chief's armored green hands (`characters\cyborg\fp\fp`) merged cleanly into
//! each weapon's unified Bungie `antr` skeleton (`AssaultRifle`, `Pistol`, `PlasmaRifle`,
//! `PlasmaPistol`) using PSP GE hardware 8-bone skinning (`sceGuBoneMatrix`), smooth nlerp
//! keyframe interpolation, and live 3D `numbers_plate[0..9]` texture-swapped MA5B ammo digits!

use core::ffi::c_void;
use core::ptr;
use halo_prof::Arena;
use halo_sim::fp_weapon::FpAnimState;
use halo_sim::World;
use pack_format::fp_pack::{
    fp_clip_base_poses, fp_clip_frame_i16, fp_clips, fp_nodes, fp_part_verts, fp_parts,
    fp_texture_pixels, fp_textures, fp_weapon_by_id, parse_fp_header, FpPackHeader, FpTexDesc,
    FP_BLEND_ADDITIVE, FP_BLEND_ALPHA, FP_FMT_RGB565, FP_MAX_NODES, FP_POS_DEQUANT,
    FP_SPECIAL_AR_DIGIT_ONES, FP_SPECIAL_AR_DIGIT_TENS, FP_SPECIAL_NONE,
};
use psp::sys::{
    self, BlendFactor, BlendOp, GuPrimitive, GuState, GuTexWrapMode, IoOpenFlags, IoWhence,
    MatrixMode, MipmapLevel, ScePspFMatrix4, ScePspFVector3, ScePspFVector4, TextureColorComponent,
    TextureEffect, TextureFilter, TexturePixelFormat, VertexType,
};

static mut FP_PACK_PTR: *const u8 = ptr::null();
static mut FP_PACK_LEN: usize = 0;

#[derive(Clone, Copy)]
struct RigidPose {
    rot: [f32; 4],
    pos: [f32; 3],
}

impl RigidPose {
    const IDENTITY: Self = Self {
        rot: [0.0, 0.0, 0.0, 1.0],
        pos: [0.0, 0.0, 0.0],
    };
}

#[inline]
fn q_conj(q: [f32; 4]) -> [f32; 4] {
    [-q[0], -q[1], -q[2], q[3]]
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
fn q_rot(q: [f32; 4], v: [f32; 3]) -> [f32; 3] {
    let r = q_mul(q_mul(q, [v[0], v[1], v[2], 0.0]), q_conj(q));
    [r[0], r[1], r[2]]
}

#[inline]
fn q_nlerp(a: [f32; 4], b: [f32; 4], t: f32) -> [f32; 4] {
    let dot = a[0] * b[0] + a[1] * b[1] + a[2] * b[2] + a[3] * b[3];
    let sb = if dot < 0.0 { -1.0f32 } else { 1.0f32 };
    let r = [
        a[0] + (b[0] * sb - a[0]) * t,
        a[1] + (b[1] * sb - a[1]) * t,
        a[2] + (b[2] * sb - a[2]) * t,
        a[3] + (b[3] * sb - a[3]) * t,
    ];
    let l2 = r[0] * r[0] + r[1] * r[1] + r[2] * r[2] + r[3] * r[3];
    if l2 > 1e-8 {
        let inv = 1.0 / psp_math::sqrtf_approx(l2);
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
        pos: [
            parent.pos[0] + rp[0],
            parent.pos[1] + rp[1],
            parent.pos[2] + rp[2],
        ],
    }
}

#[inline]
fn delta_to_ge_bone_matrix(delta: RigidPose, center: [f32; 3], scale: [f32; 3]) -> ScePspFMatrix4 {
    let [qx, qy, qz, qw] = delta.rot;
    let xx = qx * qx;
    let yy = qy * qy;
    let zz = qz * qz;
    let xy = qx * qy;
    let xz = qx * qz;
    let yz = qy * qz;
    let wx = qw * qx;
    let wy = qw * qy;
    let wz = qw * qz;

    let r00 = 1.0 - 2.0 * (yy + zz);
    let r01 = 2.0 * (xy - wz);
    let r02 = 2.0 * (xz + wy);
    let r10 = 2.0 * (xy + wz);
    let r11 = 1.0 - 2.0 * (xx + zz);
    let r12 = 2.0 * (yz - wx);
    let r20 = 2.0 * (xz - wy);
    let r21 = 2.0 * (yz + wx);
    let r22 = 1.0 - 2.0 * (xx + yy);

    let inv_sx = 1.0 / scale[0].max(1e-4);
    let inv_sy = 1.0 / scale[1].max(1e-4);
    let inv_sz = 1.0 / scale[2].max(1e-4);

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
            x: (rc0 + delta.pos[0] - center[0]) * inv_sx,
            y: (rc1 + delta.pos[1] - center[1]) * inv_sy,
            z: (rc2 + delta.pos[2] - center[2]) * inv_sz,
            w: 1.0,
        },
    }
}

pub fn init_fp_weapons(arena: &mut Arena) -> bool {
    unsafe {
        if !FP_PACK_PTR.is_null() {
            return true;
        }
        let fd = sys::sceIoOpen(
            b"ms0:/PSP/GAME/HALO/packs/ui/fp_weapons.hpak\0".as_ptr(),
            IoOpenFlags::RD_ONLY,
            0o777,
        );
        if fd.0 < 0 {
            return false;
        }
        let fsize = sys::sceIoLseek(fd, 0, IoWhence::End);
        sys::sceIoLseek(fd, 0, IoWhence::Set);
        if fsize <= 0 || (fsize as usize) > 4 * 1024 * 1024 {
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
        if parse_fp_header(slice).is_none() {
            return false;
        }
        sys::sceKernelDcacheWritebackAll();
        FP_PACK_PTR = raw_ptr as *const u8;
        FP_PACK_LEN = sz;
        true
    }
}

fn fp_slice() -> Option<(&'static [u8], &'static FpPackHeader)> {
    unsafe {
        if FP_PACK_PTR.is_null() || FP_PACK_LEN == 0 {
            return None;
        }
        let s = core::slice::from_raw_parts(FP_PACK_PTR, FP_PACK_LEN);
        let h = parse_fp_header(s)?;
        Some((s, h))
    }
}

unsafe fn bind_fp_tex(bytes: &[u8], td: &FpTexDesc) {
    let Some(px) = fp_texture_pixels(bytes, td) else {
        return;
    };
    let fmt = if td.fmt == FP_FMT_RGB565 {
        TexturePixelFormat::Psm5650
    } else {
        TexturePixelFormat::Psm4444
    };
    sys::sceGuTexMode(fmt, 0, 0, 0);
    sys::sceGuTexImage(
        MipmapLevel::None,
        td.width as i32,
        td.height as i32,
        td.width as i32,
        px.as_ptr() as *const c_void,
    );
    sys::sceGuTexFunc(TextureEffect::Modulate, TextureColorComponent::Rgba);
    sys::sceGuTexFilter(TextureFilter::Linear, TextureFilter::Linear);
    sys::sceGuTexWrap(GuTexWrapMode::Repeat, GuTexWrapMode::Repeat);
}

/// Render Master Chief's authentic armored FP hands + active Bungie weapon driven by real `antr`
/// skeletal animation clips. Returns `Some(tris_drawn)` if rendered, `None` if pack missing.
pub unsafe fn draw_fp_weapon_rig(world: &World, tex_changes: &mut u32) -> Option<u32> {
    let p = world.player();
    // Hidden while scoped (2x Pistol zoom) or Unarmed (Cryo Bay tutorial!)
    if p.scoped || p.zoom_level > 0 || world.biped_vehicle(world.player_index).is_some() || world.fp_weapon.state == FpAnimState::Unarmed {
        return Some(0);
    }

    let (bytes, hdr) = fp_slice()?;
    let wid = world.fp_weapon.visual_weapon.fp_id();
    let weap = fp_weapon_by_id(bytes, hdr, wid)?;
    let nodes = fp_nodes(bytes, weap);
    let parts = fp_parts(bytes, weap);
    let clips = fp_clips(bytes, weap);
    let textures = fp_textures(bytes, hdr);
    let ncnt = (nodes.len()).min(FP_MAX_NODES);
    if ncnt == 0 || parts.is_empty() || clips.is_empty() {
        return None;
    }

    // Select matching real Bungie `antr` clip (falling back cleanly to Idle if a clip is absent)
    let want_kind = world.fp_weapon.active_clip_kind() as u8;
    let clip = clips
        .iter()
        .find(|c| c.kind == want_kind)
        .or_else(|| clips.iter().find(|c| c.kind == 0))
        .unwrap_or(&clips[0]);

    let base_poses = fp_clip_base_poses(bytes, clip, ncnt);
    let fcnt = clip.frame_count as usize;
    if fcnt == 0 || base_poses.len() < ncnt {
        return None;
    }

    // Compute exact smooth sub-frame keyframe interpolation matching retail 30 Hz `orig_frames`!
    let orig_f = (clip.orig_frames as f32).max(1.0);
    let tick_f = world.fp_weapon.clip_tick_f32();
    let (f0, f1, frac) = if fcnt == 1 {
        (0usize, 0usize, 0.0f32)
    } else if clip.looping != 0 {
        let phase = (tick_f % orig_f) / orig_f;
        let kf = phase * (fcnt as f32);
        let i0 = (kf as usize) % fcnt;
        let i1 = (i0 + 1) % fcnt;
        (i0, i1, kf - (kf as usize) as f32)
    } else {
        let u = (tick_f / (orig_f - 1.0).max(1.0)).clamp(0.0, 1.0);
        let kf = u * ((fcnt - 1) as f32);
        let i0 = (kf as usize).min(fcnt - 1);
        let i1 = (i0 + 1).min(fcnt - 1);
        (i0, i1, kf - i0 as f32)
    };

    let f0_dyn = fp_clip_frame_i16(bytes, clip, f0);
    let f1_dyn = fp_clip_frame_i16(bytes, clip, f1);
    let has_dyn = !f0_dyn.is_empty() && f0_dyn.len() == f1_dyn.len();
    let mut r_cur = 0usize;
    let mut p_cur = (clip.rot_mask.count_ones() as usize) * 4;
    const INV_Q15: f32 = 1.0 / 32767.0;

    // Evaluate unified 41..44-node forward kinematics in Halo FP camera space -> PSP GE bone matrices!
    // Static channels (~78% of bones) skip nlerp/lerp & frame-stream reads completely for PSP D-cache speed!
    let mut anim_g = [RigidPose::IDENTITY; FP_MAX_NODES];
    let mut ge_bones = [ScePspFMatrix4 {
        x: ScePspFVector4 { x: 1.0, y: 0.0, z: 0.0, w: 0.0 },
        y: ScePspFVector4 { x: 0.0, y: 1.0, z: 0.0, w: 0.0 },
        z: ScePspFVector4 { x: 0.0, y: 0.0, z: 1.0, w: 0.0 },
        w: ScePspFVector4 { x: 0.0, y: 0.0, z: 0.0, w: 1.0 },
    }; FP_MAX_NODES];

    for n in 0..ncnt {
        let bp = &base_poses[n];
        let bit = 1u64 << n;
        // Bungie `antr` stores conjugate local quaternions (-x, -y, -z, w)
        let rot = if has_dyn && (clip.rot_mask & bit) != 0 && r_cur + 4 <= f0_dyn.len() {
            let q0 = q_conj([
                f0_dyn[r_cur] as f32 * INV_Q15,
                f0_dyn[r_cur + 1] as f32 * INV_Q15,
                f0_dyn[r_cur + 2] as f32 * INV_Q15,
                f0_dyn[r_cur + 3] as f32 * INV_Q15,
            ]);
            let q1 = q_conj([
                f1_dyn[r_cur] as f32 * INV_Q15,
                f1_dyn[r_cur + 1] as f32 * INV_Q15,
                f1_dyn[r_cur + 2] as f32 * INV_Q15,
                f1_dyn[r_cur + 3] as f32 * INV_Q15,
            ]);
            r_cur += 4;
            q_nlerp(q0, q1, frac)
        } else {
            q_conj([
                bp.rot[0] as f32 * INV_Q15,
                bp.rot[1] as f32 * INV_Q15,
                bp.rot[2] as f32 * INV_Q15,
                bp.rot[3] as f32 * INV_Q15,
            ])
        };

        let pos = if has_dyn && (clip.pos_mask & bit) != 0 && p_cur + 3 <= f0_dyn.len() {
            let p0 = [
                f0_dyn[p_cur] as f32 * FP_POS_DEQUANT,
                f0_dyn[p_cur + 1] as f32 * FP_POS_DEQUANT,
                f0_dyn[p_cur + 2] as f32 * FP_POS_DEQUANT,
            ];
            let p1 = [
                f1_dyn[p_cur] as f32 * FP_POS_DEQUANT,
                f1_dyn[p_cur + 1] as f32 * FP_POS_DEQUANT,
                f1_dyn[p_cur + 2] as f32 * FP_POS_DEQUANT,
            ];
            p_cur += 3;
            [
                p0[0] + (p1[0] - p0[0]) * frac,
                p0[1] + (p1[1] - p0[1]) * frac,
                p0[2] + (p1[2] - p0[2]) * frac,
            ]
        } else {
            [
                bp.pos[0] as f32 * FP_POS_DEQUANT,
                bp.pos[1] as f32 * FP_POS_DEQUANT,
                bp.pos[2] as f32 * FP_POS_DEQUANT,
            ]
        };

        let local = RigidPose { rot, pos };
        let par = nodes[n].parent;
        anim_g[n] = if par >= 0 && (par as usize) < n {
            pose_mul(anim_g[par as usize], local)
        } else {
            local
        };

        let inv_bind = RigidPose {
            rot: nodes[n].inv_bind_rot,
            pos: nodes[n].inv_bind_pos,
        };
        let delta = pose_mul(anim_g[n], inv_bind);
        ge_bones[n] = delta_to_ge_bone_matrix(delta, weap.center, weap.scale);
    }

    // Exact retail Halo CE 16:9 Hor+ vertical FOV (48.11 deg -> 70 deg 4:3 equiv) so Master Chief's
    // unmodeled left elbow/shoulder stump stays framed out of view during AR/Pistol reloads!
    sys::sceGumMatrixMode(MatrixMode::Projection);
    sys::sceGumLoadIdentity();
    sys::sceGumPerspective(48.11, 480.0 / 272.0, 0.01, 2.5);

    sys::sceGumMatrixMode(MatrixMode::View);
    sys::sceGumLoadIdentity();

    // Right-handed rotation from Halo camera space (+X fwd, +Y left, +Z up) to PSP View (+X right, +Y up, -Z fwd):
    //   psp_x = -halo_y, psp_y = +halo_z, psp_z = -halo_x  (det = +1, exact winding preserved!)
    let halo_to_psp = ScePspFMatrix4 {
        x: ScePspFVector4 { x: 0.0, y: 0.0, z: -1.0, w: 0.0 },
        y: ScePspFVector4 { x: -1.0, y: 0.0, z: 0.0, w: 0.0 },
        z: ScePspFVector4 { x: 0.0, y: 1.0, z: 0.0, w: 0.0 },
        w: ScePspFVector4 { x: 0.0, y: 0.0, z: 0.0, w: 1.0 },
    };
    sys::sceGumMatrixMode(MatrixMode::Model);
    sys::sceGumLoadMatrix(&halo_to_psp);
    let jitter_mag = if weap.weapon_id == 3 && p.plasma_charge > 0.12 {
        0.0022 * p.plasma_charge
    } else if weap.weapon_id == 2 && (p.plasma_heat > 0.55 || p.plasma_overheated) {
        0.0016 * p.plasma_heat
    } else {
        0.0
    };
    let (js, jc) = if jitter_mag > 0.0 {
        halo_sim::sim_sin_cos((world.tick_count as f32) * 2.9)
    } else {
        (0.0, 0.0)
    };
    let trans = ScePspFVector3 {
        x: weap.center[0],
        y: weap.center[1] + js * jitter_mag,
        z: weap.center[2] + jc * jitter_mag,
    };
    let scl = ScePspFVector3 { x: weap.scale[0], y: weap.scale[1], z: weap.scale[2] };
    sys::sceGumTranslate(&trans);
    sys::sceGumScale(&scl);

    sys::sceGuDisable(GuState::Fog);
    sys::sceGuEnable(GuState::DepthTest);
    sys::sceGuEnable(GuState::Texture2D);
    sys::sceGuTexScale(16.0, 16.0);

    let mag_ammo = p.weapons[p.active_weapon as usize].mag_ammo as usize;
    let tens = (mag_ammo / 10).min(9);
    let ones = mag_ammo % 10;

    let mut tris_drawn = 0u32;
    let mut last_tex: u16 = u16::MAX;

    for part in parts {
        let verts = fp_part_verts(bytes, part);
        if verts.len() < 3 {
            continue;
        }
        // Live 3D MA5B digital ammo counter texture swap on `numbers` tens & ones quads!
        let tex_idx = match part.special {
            FP_SPECIAL_AR_DIGIT_TENS => hdr.ar_digit_tex[tens],
            FP_SPECIAL_AR_DIGIT_ONES => hdr.ar_digit_tex[ones],
            _ => part.tex_index,
        };
        if tex_idx != last_tex {
            if let Some(td) = textures.get(tex_idx as usize) {
                bind_fp_tex(bytes, td);
                *tex_changes += 1;
                last_tex = tex_idx;
            }
        }

        match part.blend {
            FP_BLEND_ADDITIVE => {
                sys::sceGuEnable(GuState::Blend);
                sys::sceGuBlendFunc(BlendOp::Add, BlendFactor::SrcAlpha, BlendFactor::Fix, 0, 0xFFFF_FFFF);
                sys::sceGuDepthMask(1);
                sys::sceGuDisable(GuState::CullFace);
            }
            FP_BLEND_ALPHA => {
                sys::sceGuEnable(GuState::Blend);
                sys::sceGuBlendFunc(BlendOp::Add, BlendFactor::SrcAlpha, BlendFactor::OneMinusSrcAlpha, 0, 0);
                sys::sceGuDepthMask(1);
                sys::sceGuDisable(GuState::CullFace);
            }
            _ => {
                sys::sceGuBlendFunc(BlendOp::Add, BlendFactor::SrcAlpha, BlendFactor::OneMinusSrcAlpha, 0, 0);
                sys::sceGuDisable(GuState::Blend);
                sys::sceGuDepthMask(0);
                if part.special != FP_SPECIAL_NONE {
                    sys::sceGuDisable(GuState::CullFace);
                } else {
                    sys::sceGuEnable(GuState::CullFace);
                }
            }
        }

        let bc = (part.bone_count as usize).min(8);
        for k in 0..8 {
            let gb = if k < bc { (part.bone_map[k] as usize).min(ncnt - 1) } else { 0 };
            sys::sceGuBoneMatrix(k as u32, &ge_bones[gb]);
        }

        sys::sceGumDrawArray(
            GuPrimitive::Triangles,
            VertexType::WEIGHT_8BIT
                | VertexType::WEIGHTS8
                | VertexType::TEXTURE_16BIT
                | VertexType::COLOR_5650
                | VertexType::VERTEX_16BIT
                | VertexType::TRANSFORM_3D,
            verts.len() as i32,
            ptr::null_mut(),
            verts.as_ptr() as *const c_void,
        );
        tris_drawn += (verts.len() / 3) as u32;
    }

    // Real Bungie Xbox FP muzzle flash (`flash h ar fp` / `flash h pistol` / `flash c generic muzzle`)
    // drawn right at the animated 3D `frame gun` barrel tip!
    let flash_thresh = if weap.weapon_id == 1 { 8 } else { 4 };
    let plasma_charging = weap.weapon_id == 3 && p.plasma_charge > 0.08;
    let plasma_heating = weap.weapon_id == 2 && p.plasma_heat > 0.12;
    if p.fire_anim_ticks >= flash_thresh || plasma_charging || plasma_heating {
        let mtex_idx = hdr.muzzle_flash_tex[(weap.weapon_id as usize).min(3)];
        if let Some(td) = textures.get(mtex_idx as usize) {
            let gn = (weap.gun_node as usize).min(ncnt - 1);
            let gp = anim_g[gn];
            let mr = q_rot(gp.rot, weap.muzzle_local_pos);
            let mh = [gp.pos[0] + mr[0], gp.pos[1] + mr[1], gp.pos[2] + mr[2]];
            // Convert Halo camera space -> PSP View space (`psp_x = -hy, psp_y = +hz, psp_z = -hx`)
            let px = -mh[1];
            let py = mh[2];
            let pz = -mh[0];

            #[repr(C, align(4))]
            #[derive(Clone, Copy)]
            struct FlashVert {
                u: f32,
                v: f32,
                color: u32,
                x: f32,
                y: f32,
                z: f32,
            }
            let verts = sys::sceGuGetMemory((6 * core::mem::size_of::<FlashVert>()) as i32)
                as *mut FlashVert;
            if !verts.is_null() {
                bind_fp_tex(bytes, td);
                *tex_changes += 1;
                sys::sceGuTexScale(1.0, 1.0);
                sys::sceGumMatrixMode(MatrixMode::Model);
                sys::sceGumLoadIdentity();
                sys::sceGuEnable(GuState::Blend);
                sys::sceGuBlendFunc(BlendOp::Add, BlendFactor::SrcAlpha, BlendFactor::Fix, 0, 0xFFFF_FFFF);
                sys::sceGuDepthMask(1);
                sys::sceGuDisable(GuState::CullFace);

                let is_peak = p.fire_anim_ticks > flash_thresh;
                let (base_r, col0): (f32, u32) = if plasma_charging && p.fire_anim_ticks < flash_thresh {
                    // Glowing Halo CE neon-green Plasma Pistol overcharge ball growing at muzzle!
                    let pulse = 0.88 + 0.16 * halo_sim::sim_sin_cos((world.tick_count as f32) * 0.9).0;
                    let r = (0.018 + 0.056 * p.plasma_charge) * pulse;
                    let a = ((110.0 + 140.0 * p.plasma_charge) as u32).min(250);
                    (r, (a << 24) | 0x0048_FF64)
                } else if plasma_heating && p.fire_anim_ticks < flash_thresh {
                    // Intensifying electric-blue Plasma Rifle vent/muzzle glow as trigger is held!
                    let pulse = if p.plasma_overheated {
                        0.75 + 0.25 * halo_sim::sim_sin_cos((world.tick_count as f32) * 1.4).0
                    } else {
                        1.0
                    };
                    let r = (0.014 + 0.040 * p.plasma_heat) * pulse;
                    let a = ((70.0 + 150.0 * p.plasma_heat) as u32).min(230);
                    (r, (a << 24) | 0x00FF_B038)
                } else if weap.weapon_id == 0 {
                    (if is_peak { 0.068 } else { 0.048 }, if is_peak { 0xE8D8_F2FF } else { 0x90A0_D4FF })
                } else if weap.weapon_id == 2 {
                    (if is_peak { 0.058 } else { 0.038 }, if is_peak { 0xF0FF_C040 } else { 0xA0FF_9828 })
                } else if weap.weapon_id == 3 {
                    (if is_peak { 0.062 } else { 0.040 }, if is_peak { 0xF060_FF80 } else { 0xA038_E850 })
                } else {
                    (if is_peak { 0.048 } else { 0.034 }, if is_peak { 0xE8D8_F2FF } else { 0x90A0_D4FF })
                };
                let ang0 = (world.tick_count as f32) * if plasma_charging { -0.55 } else { 2.13 };

                let layers = [(base_r, ang0, col0)];
                let mut wi = 0usize;
                for &(rad, ang, col) in &layers {
                    let (s_a, c_a) = halo_sim::sim_sin_cos(ang);
                    let rx = c_a * rad;
                    let ry = s_a * rad;
                    let ux = -s_a * rad;
                    let uy = c_a * rad;
                    let v0 = FlashVert { u: 0.0, v: 0.0, color: col, x: px - rx - ux, y: py - ry - uy, z: pz };
                    let v1 = FlashVert { u: 1.0, v: 0.0, color: col, x: px + rx - ux, y: py + ry - uy, z: pz };
                    let v2 = FlashVert { u: 1.0, v: 1.0, color: col, x: px + rx + ux, y: py + ry + uy, z: pz };
                    let v3 = FlashVert { u: 0.0, v: 1.0, color: col, x: px - rx + ux, y: py - ry + uy, z: pz };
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
                    VertexType::TEXTURE_32BITF
                        | VertexType::COLOR_8888
                        | VertexType::VERTEX_32BITF
                        | VertexType::TRANSFORM_3D,
                    wi as i32,
                    ptr::null_mut(),
                    verts as *const c_void,
                );
                tris_drawn += 2;
            }
        }
    }

    sys::sceGuDepthMask(0);
    sys::sceGuDisable(GuState::Blend);
    sys::sceGuEnable(GuState::CullFace);
    sys::sceGuTexScale(1.0, 1.0);
    Some(tris_drawn)
}
