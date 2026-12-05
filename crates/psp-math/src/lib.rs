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
        let l = self.len();
        if l > 1e-6 {
            self.scale(1.0 / l)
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
    #[inline(never)]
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
    #[inline(never)]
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
}

/// Portable `no_std` single-precision sqrt using Newton-Raphson (accurate to full f32 precision).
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
}
