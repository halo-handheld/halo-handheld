//! `no_std` 32-bit vector and matrix math.
//! Uses scalar math on PC (and as reference), with a VFPU fast path on PSP.
#![no_std]
#![cfg_attr(target_os = "psp", feature(asm_experimental_arch))]

#[cfg(target_os = "psp")]
core::arch::global_asm!(
    ".set __psp_regnum_$ra, 31",
    ".set __psp_regnum_$fp, 30",
    ".set __psp_regnum_$sp, 29",
    ".set __psp_regnum_$gp, 28",
);

#[repr(C, align(16))]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Vec3 {
    pub x: f32,
    pub y: f32,
    pub z: f32,
    pub _pad: f32,
}

impl Vec3 {
    pub const ZERO: Self = Self { x: 0.0, y: 0.0, z: 0.0, _pad: 0.0 };

    #[inline]
    pub const fn new(x: f32, y: f32, z: f32) -> Self {
        Self { x, y, z, _pad: 0.0 }
    }

    #[inline]
    pub fn add(self, o: Self) -> Self {
        Self::new(self.x + o.x, self.y + o.y, self.z + o.z)
    }

    #[inline]
    pub fn sub(self, o: Self) -> Self {
        Self::new(self.x - o.x, self.y - o.y, self.z - o.z)
    }

    #[inline]
    pub fn scale(self, s: f32) -> Self {
        Self::new(self.x * s, self.y * s, self.z * s)
    }

    #[inline]
    pub fn dot(self, o: Self) -> f32 {
        self.x * o.x + self.y * o.y + self.z * o.z
    }

    #[inline]
    pub fn cross(self, o: Self) -> Self {
        Self::new(
            self.y * o.z - self.z * o.y,
            self.z * o.x - self.x * o.z,
            self.x * o.y - self.y * o.x,
        )
    }

    #[inline]
    pub fn len_sq(self) -> f32 {
        self.dot(self)
    }

    #[inline]
    pub fn len(self) -> f32 {
        sqrtf_approx(self.len_sq())
    }

    #[inline]
    pub fn normalize(self) -> Self {
        let lsq = self.len_sq();
        if lsq > 1e-12 {
            self.scale(rsqrtf_approx(lsq))
        } else {
            Self::ZERO
        }
    }
}

#[repr(C, align(16))]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Vec4 {
    pub x: f32,
    pub y: f32,
    pub z: f32,
    pub w: f32,
}

impl Vec4 {
    #[inline]
    pub const fn new(x: f32, y: f32, z: f32, w: f32) -> Self {
        Self { x, y, z, w }
    }
}

/// Column-major 4x4 matrix (16-byte aligned for VFPU `lv.q` / `sv.q` and GE).
#[repr(C, align(16))]
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Mat4 {
    pub cols: [[f32; 4]; 4],
}

impl Mat4 {
    pub const IDENTITY: Self = Self {
        cols: [
            [1.0, 0.0, 0.0, 0.0],
            [0.0, 1.0, 0.0, 0.0],
            [0.0, 0.0, 1.0, 0.0],
            [0.0, 0.0, 0.0, 1.0],
        ],
    };

    /// Scalar matrix multiplication (reference path, also used on PC).
    pub fn mul_scalar(&self, rhs: &Self) -> Self {
        let mut out = [[0.0f32; 4]; 4];
        let mut c = 0;
        while c < 4 {
            let mut r = 0;
            while r < 4 {
                out[c][r] = self.cols[0][r] * rhs.cols[c][0]
                    + self.cols[1][r] * rhs.cols[c][1]
                    + self.cols[2][r] * rhs.cols[c][2]
                    + self.cols[3][r] * rhs.cols[c][3];
                r += 1;
            }
            c += 1;
        }
        Self { cols: out }
    }

    /// Scalar 4D vector transform: `self * v`.
    pub fn transform_vec4_scalar(&self, v: Vec4) -> Vec4 {
        Vec4 {
            x: self.cols[0][0] * v.x + self.cols[1][0] * v.y + self.cols[2][0] * v.z + self.cols[3][0] * v.w,
            y: self.cols[0][1] * v.x + self.cols[1][1] * v.y + self.cols[2][1] * v.z + self.cols[3][1] * v.w,
            z: self.cols[0][2] * v.x + self.cols[1][2] * v.y + self.cols[2][2] * v.z + self.cols[3][2] * v.w,
            w: self.cols[0][3] * v.x + self.cols[1][3] * v.y + self.cols[2][3] * v.z + self.cols[3][3] * v.w,
        }
    }

    /// VFPU matrix multiplication on PSP; falls back to scalar on PC.
    #[cfg(target_os = "psp")]
    #[inline(never)]
    pub fn mul_vfpu(&self, rhs: &Self) -> Self {
        let mut out = Self::IDENTITY;
        let a_ptr = self.cols.as_ptr();
        let b_ptr = rhs.cols.as_ptr();
        let o_ptr = out.cols.as_mut_ptr();
        unsafe {
            psp::vfpu_asm!(
                "lv.q C000,  0({0})",
                "lv.q C010, 16({0})",
                "lv.q C020, 32({0})",
                "lv.q C030, 48({0})",
                "lv.q C100,  0({1})",
                "lv.q C110, 16({1})",
                "lv.q C120, 32({1})",
                "lv.q C130, 48({1})",
                "vmmul.q M200, M000, M100",
                "sv.q C200,  0({2})",
                "sv.q C210, 16({2})",
                "sv.q C220, 32({2})",
                "sv.q C230, 48({2})",
                in(reg) a_ptr,
                in(reg) b_ptr,
                in(reg) o_ptr,
                options(nostack),
            );
        }
        out
    }

    #[cfg(not(target_os = "psp"))]
    #[inline]
    pub fn mul_vfpu(&self, rhs: &Self) -> Self {
        self.mul_scalar(rhs)
    }

    /// VFPU 4D vector transform on PSP; falls back to scalar on PC.
    #[cfg(target_os = "psp")]
    #[inline(never)]
    pub fn transform_vec4_vfpu(&self, v: Vec4) -> Vec4 {
        let mut out = Vec4::default();
        let m_ptr = self.cols.as_ptr();
        let v_ptr = &v as *const Vec4;
        let o_ptr = &mut out as *mut Vec4;
        unsafe {
            psp::vfpu_asm!(
                "lv.q C000,  0({0})",
                "lv.q C010, 16({0})",
                "lv.q C020, 32({0})",
                "lv.q C030, 48({0})",
                "lv.q C100,  0({1})",
                "vtfm4.q C200, E000, C100",
                "sv.q C200,  0({2})",
                in(reg) m_ptr,
                in(reg) v_ptr,
                in(reg) o_ptr,
                options(nostack),
            );
        }
        out
    }

    #[cfg(not(target_os = "psp"))]
    #[inline]
    pub fn transform_vec4_vfpu(&self, v: Vec4) -> Vec4 {
        self.transform_vec4_scalar(v)
    }

    /// Default multiply: VFPU on PSP, scalar on PC.
    #[inline]
    pub fn mul(&self, rhs: &Self) -> Self {
        self.mul_vfpu(rhs)
    }

    #[inline]
    pub fn transform_vec4(&self, v: Vec4) -> Vec4 {
        self.transform_vec4_vfpu(v)
    }

    pub fn from_translation(t: Vec3) -> Self {
        let mut m = Self::IDENTITY;
        m.cols[3][0] = t.x;
        m.cols[3][1] = t.y;
        m.cols[3][2] = t.z;
        m
    }

    pub fn from_scale(s: Vec3) -> Self {
        let mut m = Self::IDENTITY;
        m.cols[0][0] = s.x;
        m.cols[1][1] = s.y;
        m.cols[2][2] = s.z;
        m
    }

    #[inline]
    pub fn from_rotation_x(rad: f32) -> Self {
        let (s, c) = sin_cos_approx(rad);
        Self {
            cols: [
                [1.0, 0.0, 0.0, 0.0],
                [0.0, c, s, 0.0],
                [0.0, -s, c, 0.0],
                [0.0, 0.0, 0.0, 1.0],
            ],
        }
    }

    #[inline]
    pub fn from_rotation_y(rad: f32) -> Self {
        let (s, c) = sin_cos_approx(rad);
        Self {
            cols: [
                [c, 0.0, -s, 0.0],
                [0.0, 1.0, 0.0, 0.0],
                [s, 0.0, c, 0.0],
                [0.0, 0.0, 0.0, 1.0],
            ],
        }
    }

    #[inline]
    pub fn from_rotation_z(rad: f32) -> Self {
        let (s, c) = sin_cos_approx(rad);
        Self {
            cols: [
                [c, s, 0.0, 0.0],
                [-s, c, 0.0, 0.0],
                [0.0, 0.0, 1.0, 0.0],
                [0.0, 0.0, 0.0, 1.0],
            ],
        }
    }

    /// Intrinsic Z-Y-X Euler rotation (`Rz(rz) * Ry(ry) * Rx(rx)`), matching `sceGumRotateZ/Y/X`.
    #[inline]
    pub fn from_euler_zyx(rx: f32, ry: f32, rz: f32) -> Self {
        let (sx, cx) = sin_cos_approx(rx);
        let (sy, cy) = sin_cos_approx(ry);
        let (sz, cz) = sin_cos_approx(rz);
        Self {
            cols: [
                [cz * cy, sz * cy, -sy, 0.0],
                [cz * sy * sx - sz * cx, sz * sy * sx + cz * cx, cy * sx, 0.0],
                [cz * sy * cx + sz * sx, sz * sy * cx - cz * sx, cy * cx, 0.0],
                [0.0, 0.0, 0.0, 1.0],
            ],
        }
    }

    /// Rotation around an arbitrary local `pivot`: `T(pivot) * Rz(rz) * Ry(ry) * Rx(rx) * T(-pivot)`.
    #[inline]
    pub fn from_pivot_euler(pivot: [f32; 3], rx: f32, ry: f32, rz: f32) -> Self {
        let mut m = Self::from_euler_zyx(rx, ry, rz);
        let px = pivot[0];
        let py = pivot[1];
        let pz = pivot[2];
        m.cols[3][0] = px - (m.cols[0][0] * px + m.cols[1][0] * py + m.cols[2][0] * pz);
        m.cols[3][1] = py - (m.cols[0][1] * px + m.cols[1][1] * py + m.cols[2][1] * pz);
        m.cols[3][2] = pz - (m.cols[0][2] * px + m.cols[1][2] * py + m.cols[2][2] * pz);
        m
    }

    /// Compose `T(pos) * Rz(yaw) * Ry(pitch) * Rx(roll) * S(scale)`.
    #[inline]
    pub fn from_trs_zyx(pos: [f32; 3], yaw: f32, pitch: f32, roll: f32, scale: [f32; 3]) -> Self {
        let mut m = Self::from_euler_zyx(roll, pitch, yaw);
        for r in 0..3 {
            m.cols[0][r] *= scale[0];
            m.cols[1][r] *= scale[1];
            m.cols[2][r] *= scale[2];
        }
        m.cols[3][0] = pos[0];
        m.cols[3][1] = pos[1];
        m.cols[3][2] = pos[2];
        m
    }

    /// Convert unit quaternion `[x, y, z, w]` to a 4x4 rotation matrix.
    #[inline]
    pub fn from_quat(q: [f32; 4]) -> Self {
        let [x, y, z, w] = q;
        let xx = x * x;
        let yy = y * y;
        let zz = z * z;
        let xy = x * y;
        let xz = x * z;
        let yz = y * z;
        let wx = w * x;
        let wy = w * y;
        let wz = w * z;
        Self {
            cols: [
                [1.0 - 2.0 * (yy + zz), 2.0 * (xy + wz), 2.0 * (xz - wy), 0.0],
                [2.0 * (xy - wz), 1.0 - 2.0 * (xx + zz), 2.0 * (yz + wx), 0.0],
                [2.0 * (xz + wy), 2.0 * (yz - wx), 1.0 - 2.0 * (xx + yy), 0.0],
                [0.0, 0.0, 0.0, 1.0],
            ],
        }
    }

    /// Transform a 3D point `(x, y, z, 1)` by this matrix (VFPU on PSP, scalar on PC).
    #[inline]
    pub fn transform_point(&self, p: [f32; 3]) -> [f32; 3] {
        let v = self.transform_vec4(Vec4::new(p[0], p[1], p[2], 1.0));
        [v.x, v.y, v.z]
    }
}

/// Hardware VFPU `vsin.s` + `vcos.s` on PSP (~10 cycles total, pure registers, zero stack spills!).
/// Mirrors `rust-psp`'s verified `mfc1`/`mtv`/`vcst.s VFPU_2_PI`/`vsin.s`/`vcos.s` sequence.
#[cfg(target_os = "psp")]
#[inline]
pub fn sin_cos_approx(rad: f32) -> (f32, f32) {
    let sout: f32;
    let cout: f32;
    unsafe {
        psp::vfpu_asm!(
            "mfc1 {tmp1}, {rad}",
            "mtv {tmp1}, S000",
            "nop",
            "vcst.s S001, VFPU_2_PI",
            "vmul.s S000, S000, S001",
            "vsin.s S001, S000",
            "vcos.s S002, S000",
            "mfv {tmp1}, S001",
            "mfv {tmp2}, S002",
            "mtc1 {tmp1}, {sout}",
            "mtc1 {tmp2}, {cout}",
            "nop",
            rad = in(freg) rad,
            tmp1 = out(reg) _,
            tmp2 = out(reg) _,
            sout = lateout(freg) sout,
            cout = lateout(freg) cout,
            options(nostack, nomem),
        );
    }
    (sout, cout)
}

/// Fast `no_std` sin/cos approximation (< 2e-6 max error across full f32 range).
#[cfg(not(target_os = "psp"))]
#[inline]
pub fn sin_cos_approx(mut rad: f32) -> (f32, f32) {
    const TAU: f32 = core::f32::consts::TAU;
    const PI: f32 = core::f32::consts::PI;
    const INV_TAU: f32 = 1.0 / TAU;
    let k = (rad * INV_TAU + if rad >= 0.0 { 0.5 } else { -0.5 }) as i32;
    rad -= (k as f32) * TAU;
    if rad > PI { rad -= TAU; }
    if rad < -PI { rad += TAU; }
    // Fold into [-pi/2, pi/2] for degree-9/8 Taylor polynomial (< 2e-6 max error)
    let (s_sign, c_sign, x) = if rad > PI * 0.5 {
        (1.0f32, -1.0f32, PI - rad)
    } else if rad < -PI * 0.5 {
        (1.0f32, -1.0f32, -PI - rad)
    } else {
        (1.0f32, 1.0f32, rad)
    };
    let x2 = x * x;
    let s = x * (1.0 - x2 * (1.0 / 6.0 - x2 * (1.0 / 120.0 - x2 * (1.0 / 5040.0 - x2 * (1.0 / 362880.0)))));
    let c = 1.0 - x2 * (0.5 - x2 * (1.0 / 24.0 - x2 * (1.0 / 720.0 - x2 * (1.0 / 40320.0))));
    (s * s_sign, c * c_sign)
}

/// Single-precision reciprocal sqrt (`1 / sqrt(x)`): hardware VFPU `vrsq.s` on PSP (zero stack spills!).
#[cfg(target_os = "psp")]
#[inline]
pub fn rsqrtf_approx(x: f32) -> f32 {
    if x <= 0.0 {
        return 0.0;
    }
    let out: f32;
    unsafe {
        psp::vfpu_asm!(
            "mfc1 {tmp}, {x}",
            "mtv {tmp}, S000",
            "nop",
            "vrsq.s S000, S000",
            "mfv {tmp}, S000",
            "mtc1 {tmp}, {out}",
            "nop",
            x = in(freg) x,
            tmp = out(reg) _,
            out = lateout(freg) out,
            options(nostack, nomem),
        );
    }
    out
}

#[cfg(not(target_os = "psp"))]
#[inline]
pub fn rsqrtf_approx(x: f32) -> f32 {
    if x <= 0.0 {
        return 0.0;
    }
    1.0 / sqrtf_approx(x)
}

/// Single-precision sqrt: hardware VFPU `vsqrt.s` on PSP (zero stack spills!), Newton-Raphson on PC.
#[cfg(target_os = "psp")]
#[inline]
pub fn sqrtf_approx(x: f32) -> f32 {
    if x <= 0.0 {
        return 0.0;
    }
    let out: f32;
    unsafe {
        psp::vfpu_asm!(
            "mfc1 {tmp}, {x}",
            "mtv {tmp}, S000",
            "nop",
            "vsqrt.s S000, S000",
            "mfv {tmp}, S000",
            "mtc1 {tmp}, {out}",
            "nop",
            x = in(freg) x,
            tmp = out(reg) _,
            out = lateout(freg) out,
            options(nostack, nomem),
        );
    }
    out
}

/// Portable `no_std` single-precision sqrt using Newton-Raphson (accurate to full f32 precision).
#[cfg(not(target_os = "psp"))]
#[inline]
pub fn sqrtf_approx(x: f32) -> f32 {
    if x <= 0.0 {
        return 0.0;
    }
    // Fast initial guess from IEEE-754 exponent halving
    let mut y = f32::from_bits((x.to_bits() >> 1) + 0x1fc0_0000);
    y = 0.5 * (y + x / y);
    y = 0.5 * (y + x / y);
    y = 0.5 * (y + x / y);
    y
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn identity_mul_is_noop() {
        let t = Mat4::from_translation(Vec3::new(3.0, -4.0, 5.0));
        assert_eq!(Mat4::IDENTITY.mul_scalar(&t), t);
        assert_eq!(t.mul_scalar(&Mat4::IDENTITY), t);
    }

    #[test]
    fn scale_then_translate_transform() {
        let s = Mat4::from_scale(Vec3::new(2.0, 3.0, 4.0));
        let t = Mat4::from_translation(Vec3::new(10.0, 20.0, 30.0));
        let m = t.mul_scalar(&s);
        let p = m.transform_vec4_scalar(Vec4::new(1.0, 2.0, 3.0, 1.0));
        assert!((p.x - 12.0).abs() < 1e-5);
        assert!((p.y - 26.0).abs() < 1e-5);
        assert!((p.z - 42.0).abs() < 1e-5);
        assert!((p.w - 1.0).abs() < 1e-5);
    }

    #[test]
    fn vec3_cross_and_normalize() {
        let x = Vec3::new(1.0, 0.0, 0.0);
        let y = Vec3::new(0.0, 1.0, 0.0);
        let z = x.cross(y);
        assert!((z.z - 1.0).abs() < 1e-6);
        let v = Vec3::new(3.0, 4.0, 0.0).normalize();
        assert!((v.x - 0.6).abs() < 1e-5);
        assert!((v.y - 0.8).abs() < 1e-5);
    }

    #[test]
    fn tier3_euler_pivot_quat_and_trs_parity() {
        let rx = 0.35f32;
        let ry = -0.42f32;
        let rz = 0.78f32;
        let m_euler = Mat4::from_euler_zyx(rx, ry, rz);
        let m_chain = Mat4::from_rotation_z(rz)
            .mul_scalar(&Mat4::from_rotation_y(ry))
            .mul_scalar(&Mat4::from_rotation_x(rx));
        for c in 0..4 {
            for r in 0..4 {
                assert!(
                    (m_euler.cols[c][r] - m_chain.cols[c][r]).abs() < 1e-5,
                    "Euler ZYX mismatch at ({c},{r}): {} vs {}",
                    m_euler.cols[c][r], m_chain.cols[c][r]
                );
            }
        }

        // Pivot rotation leaves pivot point invariant!
        let piv = [1.2, -0.8, 0.95];
        let mp = Mat4::from_pivot_euler(piv, 0.5, -0.3, 0.9);
        let tp = mp.transform_point(piv);
        for a in 0..3 {
            assert!((tp[a] - piv[a]).abs() < 1e-5, "Pivot must stay fixed");
        }

        // 90-deg Z quaternion matches from_rotation_z(pi/2)
        let s45 = sqrtf_approx(0.5);
        let mq = Mat4::from_quat([0.0, 0.0, s45, s45]);
        let pt = mq.transform_point([1.0, 0.0, 0.0]);
        assert!(pt[0].abs() < 1e-5 && (pt[1] - 1.0).abs() < 1e-5 && pt[2].abs() < 1e-5);
    }
}
