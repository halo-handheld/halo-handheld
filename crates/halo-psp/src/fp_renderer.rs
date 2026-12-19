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
    fp_clip_base_poses, fp_clip_frame_i16, fp_clips, fp_nodes, fp_parts,
    fp_texture_pixels, fp_textures, fp_weapon_by_id, parse_fp_header, FpPackHeader,
    FpTexDesc, FP_BLEND_ADDITIVE, FP_BLEND_ALPHA, FP_FMT_RGB565, FP_MAX_NODES,
    FP_NODE_ROLE_NEEDLE_MAX, FP_NODE_ROLE_NEEDLE_MIN, FP_NODE_ROLE_PR_ROD_LEFT,
    FP_NODE_ROLE_PR_ROD_RIGHT, FP_NODE_ROLE_PR_WING_LEFT, FP_NODE_ROLE_PR_WING_RIGHT,
    FP_POS_DEQUANT, FP_SPECIAL_AR_DIGIT_ONES, FP_SPECIAL_AR_DIGIT_TENS, FP_SPECIAL_EMISSIVE_CYAN,
    FP_SPECIAL_NONE,
};
use psp::sys::{
    self, BlendFactor, BlendOp, DepthFunc, DisplayPixelFormat, GuPrimitive, GuState, GuTexWrapMode,
    IoOpenFlags, IoWhence, MatrixMode, MipmapLevel, ScePspFMatrix4, ScePspFVector4,
    TextureColorComponent, TextureEffect, TextureFilter, TexturePixelFormat, VertexType,
};

static mut FP_PACK_PTR: *const u8 = ptr::null();
static mut FP_PACK_LEN: usize = 0;
/// Bitset of FP textures swizzled in-place into PSP GE 16B x 8R tiled layout on boot.
static mut FP_TEX_SWIZZLED: u64 = 0;
static mut FP_SWZ_BAND: [u16; 256 * 8] = [0; 256 * 8];
/// Dedicated 192 KB eDRAM VRAM staging slab holding 100% of the active FP weapon's textures,
/// uploaded strictly via GE `sceGuCopyImage` + `sceGuTexSync` on weapon/armor switch (zero hazard!).
static mut FP_VRAM_PTR: *mut u8 = ptr::null_mut();
static mut FP_VRAM_CAP: usize = 0;
static mut FP_VRAM_LOADED_KEY: u32 = u32::MAX;
static mut FP_VRAM_TEX_PTRS: [*const c_void; 64] = [ptr::null(); 64];
static mut FP_VRAM_MP_ARMOR_PTR: *const c_void = ptr::null();

pub unsafe fn set_fp_vram_slab(ptr: *mut u8, cap: usize) {
    FP_VRAM_PTR = ptr;
    FP_VRAM_CAP = cap;
    FP_VRAM_LOADED_KEY = u32::MAX;
    FP_VRAM_TEX_PTRS = [ptr::null(); 64];
    FP_VRAM_MP_ARMOR_PTR = ptr::null();
}

/// Reset FP VRAM upload state (e.g. if VRAM were ever re-initialized).
#[allow(dead_code)]
pub unsafe fn invalidate_fp_vram() {
    FP_VRAM_LOADED_KEY = u32::MAX;
}

#[inline]
fn mul_psp_mat(a: &ScePspFMatrix4, b: &ScePspFMatrix4) -> ScePspFMatrix4 {
    #[inline(always)]
    fn col(a: &ScePspFMatrix4, v: ScePspFVector4) -> ScePspFVector4 {
        ScePspFVector4 {
            x: a.x.x * v.x + a.y.x * v.y + a.z.x * v.z + a.w.x * v.w,
            y: a.x.y * v.x + a.y.y * v.y + a.z.y * v.z + a.w.y * v.w,
            z: a.x.z * v.x + a.y.z * v.y + a.z.z * v.z + a.w.z * v.w,
            w: a.x.w * v.x + a.y.w * v.y + a.z.w * v.z + a.w.w * v.w,
        }
    }
    ScePspFMatrix4 {
        x: col(a, b.x),
        y: col(a, b.y),
        z: col(a, b.z),
        w: col(a, b.w),
    }
}

#[inline]
fn weights_vtype(bc: usize) -> VertexType {
    match bc {
        0 | 1 => VertexType::empty(),
        2 => VertexType::WEIGHT_8BIT | VertexType::WEIGHTS2,
        3 => VertexType::WEIGHT_8BIT | VertexType::WEIGHTS3,
        4 => VertexType::WEIGHT_8BIT | VertexType::WEIGHTS4,
        5 => VertexType::WEIGHT_8BIT | VertexType::WEIGHTS5,
        6 => VertexType::WEIGHT_8BIT | VertexType::WEIGHTS6,
        7 => VertexType::WEIGHT_8BIT | VertexType::WEIGHTS7,
        _ => VertexType::WEIGHT_8BIT | VertexType::WEIGHTS8,
    }
}

/// Swizzle all 16-bit FP weapon/hand textures in-place into PSP GE native 16B x 8R tiled layout.
unsafe fn swizzle_fp_textures_in_place(buf: *mut u8, sz: usize) {
    FP_TEX_SWIZZLED = 0;
    let slice = core::slice::from_raw_parts(buf as *const u8, sz);
    let Some(hdr) = parse_fp_header(slice) else {
        return;
    };
    let tex_count = (hdr.tex_count as usize).min(64);
    let tex_off = hdr.tex_off as usize;
    let tex_stride = core::mem::size_of::<FpTexDesc>();
    if tex_off + tex_count * tex_stride > sz {
        return;
    }
    let tmp = &mut *(&raw mut FP_SWZ_BAND);
    for ti in 0..tex_count {
        let td = *(buf.add(tex_off + ti * tex_stride) as *const FpTexDesc);
        let w = td.width as usize;
        let h = td.height as usize;
        let doff = td.data_off as usize;
        let dlen = td.data_len as usize;
        let need = w.saturating_mul(h).saturating_mul(2);
        if w < 8 || h < 8 || w > 256 || (w & 7) != 0 || (h & 7) != 0 || (doff & 15) != 0 || dlen < need || doff + need > sz {
            continue;
        }
        let px_base = buf.add(doff) as *mut u16;
        let row_blocks = w >> 3;
        let band_u16 = w << 3;
        for by in 0..(h >> 3) {
            let band_ptr = px_base.add(by * band_u16);
            ptr::copy_nonoverlapping(band_ptr, tmp.as_mut_ptr(), band_u16);
            let mut out_i = 0usize;
            for bx in 0..row_blocks {
                let col_base = bx << 3;
                for r in 0..8usize {
                    let src_row = r * w + col_base;
                    for c in 0..8usize {
                        *band_ptr.add(out_i) = tmp[src_row + c];
                        out_i += 1;
                    }
                }
            }
        }
        FP_TEX_SWIZZLED |= 1u64 << ti;
    }
}

/// Compact all FP skinned parts in-place from `WEIGHTS8` (20 B/vert) to exact per-part `bone_count`
/// (`bc == 1` -> rigid 12 B/vert; `bc == 2..=7` -> `WEIGHTS{bc}` 14..20 B/vert; idempotent via `_pad[0]`).
unsafe fn compact_fp_parts_in_place(buf: *mut u8, sz: usize) {
    let slice = core::slice::from_raw_parts(buf as *const u8, sz);
    let Some(hdr) = parse_fp_header(slice) else {
        return;
    };
    let wcnt = hdr.weapon_count as usize;
    let woff = hdr.weapons_off as usize;
    let w_stride = core::mem::size_of::<pack_format::fp_pack::FpWeaponEntry>();
    let p_stride = core::mem::size_of::<pack_format::fp_pack::FpPart>();
    if woff + wcnt * w_stride > sz {
        return;
    }
    for wi in 0..wcnt {
        let weap = *(buf.add(woff + wi * w_stride) as *const pack_format::fp_pack::FpWeaponEntry);
        let pcnt = weap.part_count as usize;
        let poff = weap.parts_off as usize;
        if poff + pcnt * p_stride > sz {
            continue;
        }
        for pi in 0..pcnt {
            let p_ptr = buf.add(poff + pi * p_stride) as *mut pack_format::fp_pack::FpPart;
            let p = *p_ptr;
            if p._pad[0] != 0 {
                continue;
            }
            let bc = (p.bone_count as usize).min(8);
            let vcnt = p.vert_count as usize;
            let voff = p.vert_off as usize;
            if vcnt == 0 || voff + vcnt * 20 > sz {
                continue;
            }
            if bc == 1 {
                // Rigid 1-bone part -> 12 B/vert (`uv(4) + color(2) + pos(6)`), zero skinning cost!
                for vi in 0..vcnt {
                    let src = buf.add(voff + vi * 20 + 8);
                    let dst = buf.add(voff + vi * 12);
                    ptr::copy(src, dst, 12);
                }
            } else if bc >= 2 && bc <= 7 {
                let w_pad = (bc + 1) & !1;
                let new_stride = w_pad + 12;
                for vi in 0..vcnt {
                    let src = buf.add(voff + vi * 20);
                    let dst = buf.add(voff + vi * new_stride);
                    let mut tmp = [0u8; 20];
                    ptr::copy_nonoverlapping(src, tmp.as_mut_ptr(), 20);
                    ptr::copy_nonoverlapping(tmp.as_ptr(), dst, bc);
                    if w_pad > bc {
                        *dst.add(bc) = 0;
                    }
                    ptr::copy_nonoverlapping(tmp.as_ptr().add(8), dst.add(w_pad), 12);
                }
            }
            (*p_ptr)._pad[0] = 1;
        }
    }
}

/// 16-byte aligned 128x128 RGB565 cache for recolored Multiplayer first-person Spartan armor
/// gauntlets/forearms (`hands_armor`, tex index 1). Baked once per armor-color change (0 per-frame CPU/VRAM cost!).
#[repr(C, align(16))]
struct Align16FpArmor([u16; 128 * 128]);
static mut FP_ARMOR_TEX_BUF: Align16FpArmor = Align16FpArmor([0; 128 * 128]);
static mut FP_ARMOR_BAKED_COLOR: u8 = u8::MAX;

unsafe fn ensure_mp_fp_armor_tex(bytes: &[u8], td: &FpTexDesc, armor_color: u8) -> bool {
    if td.width != 128 || td.height != 128 || td.fmt != FP_FMT_RGB565 {
        return false;
    }
    let col_i = (armor_color as usize) % pack_format::campaign::MP_COLOR_COUNT;
    if FP_ARMOR_BAKED_COLOR == col_i as u8 {
        return true;
    }
    let Some(px_bytes) = fp_texture_pixels(bytes, td) else {
        return false;
    };
    if px_bytes.len() < 128 * 128 * 2 {
        return false;
    }
    let rgb = pack_format::campaign::MP_COLOR_RGB[col_i];
    let dst = &mut (*(&raw mut FP_ARMOR_TEX_BUF)).0;
    for i in 0..(128 * 128) {
        let p565 = u16::from_le_bytes([px_bytes[i * 2], px_bytes[i * 2 + 1]]);
        // PSP Psm5650 layout: bits [0..5]=R, [5..11]=G, [11..16]=B
        let r = ((p565 & 0x1F) as u32) << 3;
        let g = (((p565 >> 5) & 0x3F) as u32) << 2;
        let b = (((p565 >> 11) & 0x1F) as u32) << 3;
        // `tex[1]` (`hands_armor`) is exclusively Master Chief's armored gauntlets/forearms;
        // match `models.rs` 3P Spartan CLUT luminance-preserving tint verbatim!
        let v = ((r * 64 + g * 168 + b * 24) >> 8) as f32;
        let or = (v * (rgb[0] * 1.32 + 0.08)).min(255.0) as u16;
        let og = (v * (rgb[1] * 1.32 + 0.08)).min(255.0) as u16;
        let ob = (v * (rgb[2] * 1.32 + 0.08)).min(255.0) as u16;
        dst[i] = (or >> 3) | ((og >> 2) << 5) | ((ob >> 3) << 11);
    }
    sys::sceKernelDcacheWritebackRange(dst.as_ptr() as *const c_void, (128 * 128 * 2) as u32);
    FP_ARMOR_BAKED_COLOR = col_i as u8;
    true
}

unsafe fn bind_mp_fp_armor_tex() {
    let swz = if (FP_TEX_SWIZZLED & (1u64 << 1)) != 0 { 1 } else { 0 };
    let src = if !FP_VRAM_MP_ARMOR_PTR.is_null() {
        FP_VRAM_MP_ARMOR_PTR
    } else {
        (&(*(&raw const FP_ARMOR_TEX_BUF)).0).as_ptr() as *const c_void
    };
    sys::sceGuTexMode(TexturePixelFormat::Psm5650, 0, 0, swz);
    sys::sceGuTexImage(MipmapLevel::None, 128, 128, 128, src);
    sys::sceGuTexFunc(TextureEffect::Modulate, TextureColorComponent::Rgba);
    sys::sceGuTexFilter(TextureFilter::Linear, TextureFilter::Linear);
    sys::sceGuTexWrap(GuTexWrapMode::Repeat, GuTexWrapMode::Repeat);
}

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
fn q_from_x_angle(rad: f32) -> [f32; 4] {
    let (s, c) = psp_math::sin_cos_approx(rad * 0.5);
    [s, 0.0, 0.0, c]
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
        swizzle_fp_textures_in_place(raw_ptr, sz);
        compact_fp_parts_in_place(raw_ptr, sz);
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

/// Stage 100% of the active FP weapon's swizzled textures into dedicated 192 KB eDRAM VRAM via
/// GE-command-ordered `sceGuCopyImage` + `sceGuTexSync` ONLY on weapon/armor switch (zero CPU/GE hazard!).
unsafe fn ensure_fp_vram_uploaded(
    bytes: &[u8],
    hdr: &FpPackHeader,
    weap: &pack_format::fp_pack::FpWeaponEntry,
    parts: &[pack_format::fp_pack::FpPart],
    textures: &[FpTexDesc],
    use_mp_armor: bool,
    armor_color: u8,
) {
    if FP_VRAM_PTR.is_null() || FP_VRAM_CAP < 8192 {
        return;
    }
    let want_key = (weap.weapon_id as u32)
        | ((use_mp_armor as u32) << 8)
        | (((if use_mp_armor { armor_color } else { 0 }) as u32) << 16);
    if FP_VRAM_LOADED_KEY == want_key {
        return;
    }
    FP_VRAM_TEX_PTRS = [ptr::null(); 64];
    FP_VRAM_MP_ARMOR_PTR = ptr::null();

    let mut mask: u64 = 0;
    for part in parts {
        if (part.tex_index as usize) < 64 && (part.tex_index as usize) < textures.len() {
            mask |= 1u64 << part.tex_index;
        }
    }
    if weap.weapon_id == 0 {
        for &dt in &hdr.ar_digit_tex {
            if (dt as usize) < 64 && (dt as usize) < textures.len() {
                mask |= 1u64 << dt;
            }
        }
    }
    let mtex_idx = hdr.muzzle_flash_tex[(weap.weapon_id as usize).min(3)];
    if (mtex_idx as usize) < 64 && (mtex_idx as usize) < textures.len() {
        mask |= 1u64 << mtex_idx;
    }

    let mut cursor = 0usize;
    let mut uploaded_any = false;
    for ti in 0..textures.len().min(64) {
        if ((mask >> ti) & 1) == 0 {
            continue;
        }
        let td = &textures[ti];
        let w = td.width as usize;
        let h = td.height as usize;
        let need = w.saturating_mul(h).saturating_mul(2);
        if w == 0 || h == 0 || (w & 7) != 0 || need == 0 {
            continue;
        }
        let src_ptr: *const u8 = if use_mp_armor && ti == 1 && w == 128 && h == 128 {
            (&(*(&raw const FP_ARMOR_TEX_BUF)).0).as_ptr() as *const u8
        } else if let Some(px) = fp_texture_pixels(bytes, td) {
            if px.len() < need { continue; }
            px.as_ptr()
        } else {
            continue;
        };
        cursor = (cursor + 15) & !15;
        if cursor + need > FP_VRAM_CAP {
            continue;
        }
        let dst = FP_VRAM_PTR.add(cursor);
        sys::sceGuCopyImage(
            DisplayPixelFormat::Psm5650,
            0,
            0,
            w as i32,
            h as i32,
            w as i32,
            src_ptr as *mut c_void,
            0,
            0,
            w as i32,
            dst as *mut c_void,
        );
        if use_mp_armor && ti == 1 {
            FP_VRAM_MP_ARMOR_PTR = dst as *const c_void;
        } else {
            FP_VRAM_TEX_PTRS[ti] = dst as *const c_void;
        }
        cursor += need;
        uploaded_any = true;
    }
    if uploaded_any {
        sys::sceGuTexSync();
        sys::sceGuTexFlush();
    }
    FP_VRAM_LOADED_KEY = want_key;
}

unsafe fn bind_fp_tex(bytes: &[u8], td: &FpTexDesc, tex_idx: u16) {
    let src_ptr = if (tex_idx as usize) < 64 && !FP_VRAM_TEX_PTRS[tex_idx as usize].is_null() {
        FP_VRAM_TEX_PTRS[tex_idx as usize]
    } else if let Some(px) = fp_texture_pixels(bytes, td) {
        px.as_ptr() as *const c_void
    } else {
        return;
    };
    let fmt = if td.fmt == FP_FMT_RGB565 {
        TexturePixelFormat::Psm5650
    } else {
        TexturePixelFormat::Psm4444
    };
    let swz = if (tex_idx as usize) < 64 && ((FP_TEX_SWIZZLED >> tex_idx) & 1) != 0 { 1 } else { 0 };
    sys::sceGuTexMode(fmt, 0, 0, swz);
    sys::sceGuTexImage(
        MipmapLevel::None,
        td.width as i32,
        td.height as i32,
        td.width as i32,
        src_ptr,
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

        let role = nodes[n].role;
        let mut local = RigidPose { rot, pos };
        let mut needle_scale: f32 = 1.0;

        // 1. Halo CE Plasma Rifle (`wid == 2`) physical heat-vent wing & rod flare on high heat / overheat!
        if weap.weapon_id == 2 && role >= FP_NODE_ROLE_PR_WING_LEFT && role <= FP_NODE_ROLE_PR_ROD_RIGHT {
            let vent = if p.plasma_overheated {
                1.0f32
            } else {
                ((p.plasma_heat - 0.30) / 0.70).clamp(0.0, 1.0)
            };
            if vent > 0.01 {
                match role {
                    FP_NODE_ROLE_PR_ROD_LEFT => {
                        local.pos[1] += 0.015 * vent;
                        local.pos[2] += 0.008 * vent;
                    }
                    FP_NODE_ROLE_PR_ROD_RIGHT => {
                        local.pos[1] -= 0.015 * vent;
                        local.pos[2] += 0.008 * vent;
                    }
                    FP_NODE_ROLE_PR_WING_LEFT => {
                        local.rot = q_mul(local.rot, q_from_x_angle(0.32 * vent));
                    }
                    FP_NODE_ROLE_PR_WING_RIGHT => {
                        local.rot = q_mul(local.rot, q_from_x_angle(-0.32 * vent));
                    }
                    _ => {}
                }
            }
        }

        // 2. Iconic Halo CE Needler (`wid == 5`) live pink crystal spikes (`needle01..16` & `eneedle13`):
        //    - Deplete one-by-one as magazine fires `20 -> 0` (spent needles disappear completely!).
        //    - During reload (`ReloadFull`/`ReloadEmpty`), ALL spikes are gone (`u < 0.58`), then pop up
        //      in a snappy staggered spring wave (`0.58..0.88`) just like Halo CE!
        if weap.weapon_id == 5 && role >= FP_NODE_ROLE_NEEDLE_MIN && role <= FP_NODE_ROLE_NEEDLE_MAX {
            let slot = (role - FP_NODE_ROLE_NEEDLE_MIN) as usize; // 0..16
            let wslot = p.weapons[p.active_weapon as usize];
            let reloading = matches!(world.fp_weapon.state, FpAnimState::ReloadFull | FpAnimState::ReloadEmpty);
            let extend = if reloading {
                let u = (world.fp_weapon.state_ticks as f32 / (world.fp_weapon.state_duration.max(1) as f32)).clamp(0.0, 1.0);
                let after_ammo = (wslot.mag_ammo.saturating_add(wslot.reserve_ammo)).min(20) as usize;
                let target_spikes = if after_ammo == 0 { 0 } else { ((after_ammo * 16 + 19) / 20).min(16) };
                if slot >= target_spikes || u < 0.58 {
                    0.0f32
                } else {
                    let start = 0.58 + (slot as f32 / 16.0) * 0.16;
                    let t = ((u - start) / 0.11).clamp(0.0, 1.0);
                    if t <= 0.0 {
                        0.0
                    } else if t < 0.72 {
                        (t / 0.72) * 1.16
                    } else {
                        1.16 - 0.16 * ((t - 0.72) / 0.28)
                    }
                }
            } else {
                let cur_mag = wslot.mag_ammo as usize;
                let vis_spikes = if cur_mag == 0 { 0 } else { ((cur_mag * 16 + 19) / 20).min(16) };
                if slot < vis_spikes { 1.0f32 } else { 0.0f32 }
            };
            needle_scale = extend;
            if extend > 0.02 && extend < 1.15 {
                // Slide crystal vertically out of the top housing during spike-up wave!
                let retract = (1.0 - extend).clamp(-0.16, 1.0);
                local.pos[2] -= retract * 0.055;
            }
        }

        let par = nodes[n].parent;
        anim_g[n] = if par >= 0 && (par as usize) < n {
            pose_mul(anim_g[par as usize], local)
        } else {
            local
        };

        if needle_scale <= 0.02 {
            // Collapse spent / unloaded Needler crystal bone cleanly to zero inside weapon body
            let par_p = if par >= 0 && (par as usize) < n { anim_g[par as usize].pos } else { anim_g[n].pos };
            let inv_sx = if weap.scale[0].abs() > 1e-6 { 1.0 / weap.scale[0] } else { 1.0 };
            let inv_sy = if weap.scale[1].abs() > 1e-6 { 1.0 / weap.scale[1] } else { 1.0 };
            let inv_sz = if weap.scale[2].abs() > 1e-6 { 1.0 / weap.scale[2] } else { 1.0 };
            ge_bones[n] = ScePspFMatrix4 {
                x: ScePspFVector4 { x: 0.0, y: 0.0, z: 0.0, w: 0.0 },
                y: ScePspFVector4 { x: 0.0, y: 0.0, z: 0.0, w: 0.0 },
                z: ScePspFVector4 { x: 0.0, y: 0.0, z: 0.0, w: 0.0 },
                w: ScePspFVector4 {
                    x: (par_p[0] - weap.center[0]) * inv_sx,
                    y: (par_p[1] - weap.center[1]) * inv_sy,
                    z: (par_p[2] - weap.center[2]) * inv_sz,
                    w: 1.0,
                },
            };
        } else {
            let inv_bind = RigidPose {
                rot: nodes[n].inv_bind_rot,
                pos: nodes[n].inv_bind_pos,
            };
            let delta = pose_mul(anim_g[n], inv_bind);
            ge_bones[n] = delta_to_ge_bone_matrix(delta, weap.center, weap.scale);
        }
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
    // Pre-composed `base_model_mat = halo_to_psp * Translate(center + jitter) * Scale(scale)`!
    let jitter_mag = if weap.weapon_id == 3 && p.plasma_charge > 0.12 {
        0.0022 * p.plasma_charge
    } else if weap.weapon_id == 2 && (p.plasma_heat > 0.55 || p.plasma_overheated) {
        0.0016 * p.plasma_heat
    } else {
        0.0
    };
    let (js, jc) = if jitter_mag > 0.0 {
        psp_math::sin_cos_approx((world.tick_count as f32) * 2.9)
    } else {
        (0.0, 0.0)
    };
    let tx = weap.center[0];
    let ty = weap.center[1] + js * jitter_mag;
    let tz = weap.center[2] + jc * jitter_mag;
    let base_model_mat = ScePspFMatrix4 {
        x: ScePspFVector4 { x: 0.0, y: 0.0, z: -weap.scale[0], w: 0.0 },
        y: ScePspFVector4 { x: -weap.scale[1], y: 0.0, z: 0.0, w: 0.0 },
        z: ScePspFVector4 { x: 0.0, y: weap.scale[2], z: 0.0, w: 0.0 },
        w: ScePspFVector4 { x: -ty, y: tz, z: -tx, w: 1.0 },
    };
    sys::sceGumMatrixMode(MatrixMode::Model);
    sys::sceGumLoadMatrix(&base_model_mat);
    // Flush Projection + View + Model once so every FP part submits via direct `sceGuSetMatrix` + `sceGuDrawArray`!
    sys::sceGumUpdateMatrix();

    sys::sceGuDisable(GuState::Fog);
    sys::sceGuEnable(GuState::DepthTest);
    sys::sceGuEnable(GuState::Texture2D);
    sys::sceGuTexScale(16.0, 16.0);

    let mag_ammo = p.weapons[p.active_weapon as usize].mag_ammo as usize;
    let tens = (mag_ammo / 10).min(9);
    let ones = mag_ammo % 10;

    let is_mp = pack_format::campaign::MpMatchConfig::is_mp_mission(world.script_vm.mission_id);
    let use_mp_armor = is_mp
        && textures
            .get(1)
            .is_some_and(|td| ensure_mp_fp_armor_tex(bytes, td, p.armor_color));

    // Upload 100% of active weapon textures into dedicated 192 KB eDRAM VRAM via GE DMA on weapon switch!
    ensure_fp_vram_uploaded(bytes, hdr, weap, parts, textures, use_mp_armor, p.armor_color);

    let mut tris_drawn = 0u32;
    let mut last_tex: u16 = u16::MAX;
    let mut model_is_base = true;

    for part in parts {
        let vcnt = part.vert_count as usize;
        if vcnt < 3 {
            continue;
        }
        let voff = part.vert_off as usize;
        if voff >= bytes.len() {
            continue;
        }
        let vptr = bytes.as_ptr().add(voff) as *const c_void;
        // Live 3D MA5B digital ammo counter texture swap on `numbers` tens & ones quads!
        let tex_idx = match part.special {
            FP_SPECIAL_AR_DIGIT_TENS => hdr.ar_digit_tex[tens],
            FP_SPECIAL_AR_DIGIT_ONES => hdr.ar_digit_tex[ones],
            _ => part.tex_index,
        };
        let bc = (part.bone_count as usize).min(8);
        let is_weap_part = bc > 0 && nodes[(part.bone_map[0] as usize).min(ncnt - 1)].is_weapon != 0;
        // Texture index 1 in `fp_weapons.hpak` is exclusively `hands_armor` (never used by weapons).
        let bind_key = if use_mp_armor && tex_idx == 1 { 0xFFFEu16 } else { tex_idx };
        if bind_key != last_tex {
            if bind_key == 0xFFFEu16 {
                bind_mp_fp_armor_tex();
                *tex_changes += 1;
                last_tex = bind_key;
            } else if let Some(td) = textures.get(tex_idx as usize) {
                bind_fp_tex(bytes, td, tex_idx);
                *tex_changes += 1;
                last_tex = bind_key;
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

        let compacted = part._pad[0] != 0;
        let draw_vtype_bits = if compacted && bc == 1 {
            let gb0 = (part.bone_map[0] as usize).min(ncnt - 1);
            let rigid_m = mul_psp_mat(&base_model_mat, &ge_bones[gb0]);
            sys::sceGuSetMatrix(MatrixMode::Model, &rigid_m);
            model_is_base = false;
            (VertexType::TEXTURE_16BIT
                | VertexType::COLOR_5650
                | VertexType::VERTEX_16BIT
                | VertexType::TRANSFORM_3D)
                .bits()
        } else {
            if !model_is_base {
                sys::sceGuSetMatrix(MatrixMode::Model, &base_model_mat);
                model_is_base = true;
            }
            let bone_n = if compacted { bc.max(1) } else { 8 };
            for k in 0..bone_n {
                let gb = if k < bc { (part.bone_map[k] as usize).min(ncnt - 1) } else { 0 };
                sys::sceGuBoneMatrix(k as u32, &ge_bones[gb]);
            }
            let wv = if compacted { weights_vtype(bc) } else { VertexType::WEIGHT_8BIT | VertexType::WEIGHTS8 };
            (wv
                | VertexType::TEXTURE_16BIT
                | VertexType::COLOR_5650
                | VertexType::VERTEX_16BIT
                | VertexType::TRANSFORM_3D)
                .bits()
        };

        sys::sceGuDrawArray(
            GuPrimitive::Triangles,
            VertexType::from_bits_truncate(draw_vtype_bits),
            vcnt as i32,
            ptr::null_mut(),
            vptr,
        );
        tris_drawn += (vcnt / 3) as u32;

        // Live Halo CE Plasma Rifle (`wid==2`) & Plasma Pistol (`wid==3`) 3D heat/overcharge gun color shift!
        // Only tints weapon meshes (`is_weapon != 0`), never Master Chief's armored hands!
        if is_weap_part && (weap.weapon_id == 2 || weap.weapon_id == 3) && part.blend == 0 {
            let heat_t = if p.plasma_overheated {
                1.0f32
            } else {
                ((p.plasma_heat - 0.20) / 0.80).clamp(0.0, 1.0)
            };
            let charge_t = if weap.weapon_id == 3 {
                ((p.plasma_charge - 0.12) / 0.88).clamp(0.0, 1.0)
            } else {
                0.0f32
            };
            if heat_t > 0.02 || charge_t > 0.02 {
                let pulse = if p.plasma_overheated {
                    0.76 + 0.24 * psp_math::sin_cos_approx((world.tick_count as f32) * 1.45).0
                } else if charge_t > 0.80 {
                    0.82 + 0.18 * psp_math::sin_cos_approx((world.tick_count as f32) * 1.65).0
                } else {
                    1.0
                };
                let is_emissive = part.special == FP_SPECIAL_EMISSIVE_CYAN;
                let (src_fix, dst_fix) = if heat_t >= charge_t {
                    // Shift cool cyan coils/gauge & hull through warm amber -> blazing crimson-red on overheat!
                    let (sr, sg, sb, dr, dg, db) = if is_emissive {
                        let r = (245.0 * heat_t * pulse).clamp(0.0, 255.0) as u32;
                        let g = ((165.0 * (1.0 - heat_t) + 34.0 * heat_t) * heat_t * pulse).clamp(0.0, 255.0) as u32;
                        let b = (14.0 * heat_t).clamp(0.0, 255.0) as u32;
                        let dr = (105.0 * (1.0 - 0.55 * heat_t)) as u32;
                        let dg = (110.0 * (1.0 - 0.80 * heat_t)) as u32;
                        let db = (255.0 * (1.0 - 0.92 * heat_t)) as u32;
                        (r, g, b, dr, dg, db)
                    } else {
                        let r = (128.0 * heat_t * pulse).clamp(0.0, 255.0) as u32;
                        let g = ((64.0 * (1.0 - heat_t) + 22.0 * heat_t) * heat_t * pulse).clamp(0.0, 255.0) as u32;
                        let b = 4u32;
                        let dr = (255.0 - 25.0 * heat_t) as u32;
                        let dg = (255.0 - 85.0 * heat_t) as u32;
                        let db = (255.0 - 135.0 * heat_t) as u32;
                        (r, g, b, dr, dg, db)
                    };
                    ((sb << 16) | (sg << 8) | sr, (db << 16) | (dg << 8) | dr)
                } else {
                    // Plasma Pistol EMP overcharge: pulsing radioactive emerald-green energy glow!
                    let (sr, sg, sb, dr, dg, db) = if is_emissive {
                        let r = (70.0 * charge_t * pulse) as u32;
                        let g = (245.0 * charge_t * pulse) as u32;
                        let b = (85.0 * charge_t * pulse) as u32;
                        (r, g, b, 90u32, 130u32, 90u32)
                    } else {
                        let r = (24.0 * charge_t * pulse) as u32;
                        let g = (95.0 * charge_t * pulse) as u32;
                        let b = (32.0 * charge_t * pulse) as u32;
                        (r, g, b, 235u32, 255u32, 225u32)
                    };
                    ((sb << 16) | (sg << 8) | sr, (db << 16) | (dg << 8) | dr)
                };
                sys::sceGuDisable(GuState::Texture2D);
                sys::sceGuEnable(GuState::Blend);
                sys::sceGuBlendFunc(BlendOp::Add, BlendFactor::Fix, BlendFactor::Fix, src_fix, dst_fix);
                sys::sceGuDepthFunc(DepthFunc::Equal);
                sys::sceGuDepthMask(1);
                sys::sceGuDrawArray(
                    GuPrimitive::Triangles,
                    VertexType::from_bits_truncate(draw_vtype_bits),
                    vcnt as i32,
                    ptr::null_mut(),
                    vptr,
                );
                sys::sceGuDepthFunc(DepthFunc::GreaterOrEqual);
                sys::sceGuDepthMask(0);
                sys::sceGuDisable(GuState::Blend);
                sys::sceGuEnable(GuState::Texture2D);
                tris_drawn += (vcnt / 3) as u32;
            }
        }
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
            let is_plasma_fp = weap.weapon_id == 2 || weap.weapon_id == 3;
            let vert_cap = if is_plasma_fp { 12 } else { 6 };
            let verts = sys::sceGuGetMemory((vert_cap * core::mem::size_of::<FlashVert>()) as i32)
                as *mut FlashVert;
            if !verts.is_null() {
                bind_fp_tex(bytes, td, mtex_idx);
                *tex_changes += 1;
                sys::sceGuTexScale(1.0, 1.0);
                sys::sceGumMatrixMode(MatrixMode::Model);
                sys::sceGumLoadIdentity();
                sys::sceGuDisable(GuState::Dither);
                sys::sceGuEnable(GuState::Blend);
                sys::sceGuBlendFunc(BlendOp::Add, BlendFactor::SrcAlpha, BlendFactor::Fix, 0, 0xFFFF_FFFF);
                sys::sceGuDepthMask(1);
                sys::sceGuDisable(GuState::CullFace);

                let is_peak = p.fire_anim_ticks > flash_thresh;
                let (base_r, col0): (f32, u32) = if plasma_charging && p.fire_anim_ticks < flash_thresh {
                    // Glowing Halo CE neon-green Plasma Pistol overcharge ball growing at muzzle!
                    let pulse = 0.88 + 0.16 * psp_math::sin_cos_approx((world.tick_count as f32) * 0.9).0;
                    let r = (0.018 + 0.056 * p.plasma_charge) * pulse;
                    let a = ((110.0 + 140.0 * p.plasma_charge) as u32).min(250);
                    (r, (a << 24) | 0x0048_FF64)
                } else if plasma_heating && p.fire_anim_ticks < flash_thresh {
                    // Intensifying Halo CE Plasma Rifle vent/muzzle glow: cyan -> amber -> blazing red on overheat!
                    let pulse = if p.plasma_overheated {
                        0.75 + 0.25 * psp_math::sin_cos_approx((world.tick_count as f32) * 1.4).0
                    } else {
                        1.0
                    };
                    let r = (0.016 + 0.044 * p.plasma_heat) * pulse;
                    let a = ((80.0 + 155.0 * p.plasma_heat) as u32).min(238);
                    let rgb_abgr = if p.plasma_overheated || p.plasma_heat >= 0.72 {
                        0x0020_34FF // Blazing hot crimson-red!
                    } else if p.plasma_heat >= 0.38 {
                        0x0024_9CFF // Warm amber-orange!
                    } else {
                        0x00FF_B038 // Cool electric cyan!
                    };
                    (r, (a << 24) | rgb_abgr)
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

                let layers: &[(f32, f32, u32)] = if is_plasma_fp {
                    &[
                        (base_r * 1.15, ang0, col0),
                        (base_r * 0.54, -ang0 * 0.72 + 0.78, 0xF0FF_FAF4),
                    ]
                } else {
                    &[(base_r, ang0, col0)]
                };
                let mut wi = 0usize;
                for &(rad, ang, col) in layers {
                    let (s_a, c_a) = psp_math::sin_cos_approx(ang);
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
                sys::sceGuEnable(GuState::Dither);
                tris_drawn += (wi / 3) as u32;
            }
        }
    }

    sys::sceGuDepthMask(0);
    sys::sceGuDisable(GuState::Blend);
    sys::sceGuEnable(GuState::CullFace);
    sys::sceGuTexScale(1.0, 1.0);
    Some(tris_drawn)
}
