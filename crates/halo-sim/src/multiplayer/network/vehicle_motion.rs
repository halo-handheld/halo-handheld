//! Smooth online vehicle interpolation + local reconciliation error smoothing (rendering only).
//! Mirrors `motion.rs` for the `ARENA_VEHICLES` slots so 15 Hz snapshots render at buttery 30/60 FPS
//! without freezing between snapshots or popping when server corrections arrive.
use super::HZ;
use crate::vehicle::{Vehicle, VehicleKind};
use crate::{lib_atan2, sim_sin_cos};
use psp_math::sqrtf_approx;

#[inline]
fn wrap_pi(mut a: f32) -> f32 {
    use core::f32::consts::{PI, TAU};
    a %= TAU;
    if a > PI {
        a -= TAU;
    } else if a < -PI {
        a += TAU;
    }
    a
}

#[inline]
fn lerp_angle(a: f32, b: f32, t: f32) -> f32 {
    wrap_pi(a + wrap_pi(b - a) * t)
}

#[inline]
fn norm3(v: [f32; 3], fallback: [f32; 3]) -> [f32; 3] {
    let l2 = v[0] * v[0] + v[1] * v[1] + v[2] * v[2];
    if l2 > 1e-8 {
        let inv = 1.0 / sqrtf_approx(l2);
        [v[0] * inv, v[1] * inv, v[2] * inv]
    } else {
        fallback
    }
}

#[derive(Clone, Copy)]
struct VehPose {
    tick: u32,
    kind: VehicleKind,
    pos: [f32; 3],
    vel: [f32; 3],
    yaw: f32,
    pitch: f32,
    up: [f32; 3],
    turret_yaw: f32,
    turret_pitch: f32,
    steer_angle: f32,
    ground_z: f32,
}

impl VehPose {
    fn from_vehicle(tick: u32, v: &Vehicle) -> Self {
        Self {
            tick,
            kind: v.kind,
            pos: v.pos,
            vel: v.vel,
            yaw: v.yaw,
            pitch: v.pitch,
            up: v.up,
            turret_yaw: v.turret_yaw,
            turret_pitch: v.turret_pitch,
            steer_angle: v.steer_angle,
            ground_z: v.ground_z,
        }
    }
}

#[derive(Default)]
pub(super) struct VehicleMotion {
    prior: [Option<VehPose>; 2],
    /// Distance behind the newest snapshot in thousandths of a simulation tick (`2000` = 2 ticks = 66.7ms).
    delay: u32,
}

impl VehicleMotion {
    fn remaining(&self, ms: u32) -> u32 {
        let elapsed = ms.min(1000) * HZ;
        let catch_up = (elapsed / 8).min(self.delay.saturating_sub(2000));
        self.delay.saturating_sub(elapsed + catch_up)
    }

    /// Record the previous authoritative vehicle pose right before a newer snapshot overwrites it.
    pub(super) fn push(
        &mut self,
        prev_tick: u32,
        prev: &Vehicle,
        tick: u32,
        next: &Vehicle,
        ms: u32,
        dedicated: bool,
    ) {
        let gap = tick.wrapping_sub(prev_tick);
        if !prev.active
            || !next.active
            || prev.kind != next.kind
            || gap == 0
            || (dedicated && gap > 8)
        {
            *self = Self::default();
            return;
        }
        let dx = next.pos[0] - prev.pos[0];
        let dy = next.pos[1] - prev.pos[1];
        let dz = next.pos[2] - prev.pos[2];
        // Snap cleanly on vehicle respawn / void reset (> 8 wu jump), smooth everything else.
        if dx * dx + dy * dy + dz * dz > 8.0 * 8.0 {
            *self = Self::default();
            return;
        }
        self.prior = [Some(VehPose::from_vehicle(prev_tick, prev)), self.prior[0]];
        self.delay = if dedicated {
            (self.remaining(ms) + gap * 1000).min(3000)
        } else {
            2000
        };
    }

    /// Interpolate `v` smoothly between recent snapshots, with bounded short velocity extrapolation
    /// (up to 100 ms) on mild Wi-Fi snapshot jitter so remote vehicles never hitch-freeze.
    pub(super) fn render(&self, tick: u32, v: &mut Vehicle, ms: u32, dedicated: bool) {
        let elapsed = ms.min(1000) * HZ;
        let catch_up = (elapsed / 8).min(self.delay.saturating_sub(2000));
        let consumed = elapsed + catch_up;
        if consumed > self.delay {
            // Snapshot is slightly late: gently extrapolate position with damped velocity (max 100 ms).
            let extra_ticks = (consumed - self.delay).min(3000) as f32 / 1000.0;
            let extra_s = extra_ticks / (HZ as f32);
            // Taper extrapolation after 1.5 ticks so vehicles never overshoot walls on packet loss.
            let damped_s = extra_s * (1.0 - (extra_ticks / 6.0).min(0.45));
            v.pos[0] += v.vel[0] * damped_s;
            v.pos[1] += v.vel[1] * damped_s;
            v.pos[2] += v.vel[2] * damped_s;
            return;
        }
        let mut age = self.delay - consumed;
        let mut end = VehPose::from_vehicle(tick, v);
        for start in self.prior.iter().flatten() {
            if age == 0 || start.kind != end.kind {
                return;
            }
            let span = if dedicated {
                end.tick.wrapping_sub(start.tick).max(1) * 1000
            } else {
                2000
            };
            if age <= span {
                let t = 1.0 - age as f32 / span as f32;
                for k in 0..3 {
                    v.pos[k] = start.pos[k] + (end.pos[k] - start.pos[k]) * t;
                    v.vel[k] = start.vel[k] + (end.vel[k] - start.vel[k]) * t;
                }
                v.yaw = lerp_angle(start.yaw, end.yaw, t);
                v.turret_yaw = lerp_angle(start.turret_yaw, end.turret_yaw, t);
                v.turret_pitch = start.turret_pitch + (end.turret_pitch - start.turret_pitch) * t;
                v.steer_angle = start.steer_angle + (end.steer_angle - start.steer_angle) * t;
                v.ground_z = start.ground_z + (end.ground_z - start.ground_z) * t;

                let up = norm3(
                    [
                        start.up[0] + (end.up[0] - start.up[0]) * t,
                        start.up[1] + (end.up[1] - start.up[1]) * t,
                        start.up[2] + (end.up[2] - start.up[2]) * t,
                    ],
                    [0.0, 0.0, 1.0],
                );
                let (sy, cy) = sim_sin_cos(v.yaw);
                let raw_fwd = [cy, sy, 0.0];
                let dfu = raw_fwd[0] * up[0] + raw_fwd[1] * up[1] + raw_fwd[2] * up[2];
                let fwd = norm3(
                    [raw_fwd[0] - up[0] * dfu, raw_fwd[1] - up[1] * dfu, raw_fwd[2] - up[2] * dfu],
                    [cy, sy, 0.0],
                );
                let left = [
                    up[1] * fwd[2] - up[2] * fwd[1],
                    up[2] * fwd[0] - up[0] * fwd[2],
                    up[0] * fwd[1] - up[1] * fwd[0],
                ];
                let f_xy = sqrtf_approx(fwd[0] * fwd[0] + fwd[1] * fwd[1]).max(1e-4);
                v.up = up;
                v.forward = fwd;
                v.pitch = if v.kind == VehicleKind::Banshee {
                    start.pitch + (end.pitch - start.pitch) * t
                } else {
                    lib_atan2(fwd[2], f_xy)
                };
                v.roll = lib_atan2(-left[2], up[2]);
                return;
            }
            age -= span;
            end = *start;
        }
    }
}

/// Smooth exponential reconciliation error decay for the locally driven vehicle so small
/// prediction vs. authoritative-server deltas glide out invisibly instead of snapping at 15 Hz.
#[derive(Default)]
pub(super) struct LocalVehSmooth {
    veh_idx: Option<usize>,
    err_pos: [f32; 3],
    err_yaw: f32,
}

impl LocalVehSmooth {
    pub(super) fn reset(&mut self) {
        *self = Self::default();
    }

    pub(super) fn decay_tick(&mut self) {
        for k in 0..3 {
            self.err_pos[k] *= 0.65;
            if self.err_pos[k].abs() < 0.004 {
                self.err_pos[k] = 0.0;
            }
        }
        self.err_yaw *= 0.65;
        if self.err_yaw.abs() < 0.002 {
            self.err_yaw = 0.0;
        }
    }

    /// Record visual continuity delta between the previously displayed local vehicle pose
    /// and the newly re-predicted pose after an authoritative snapshot arrives.
    pub(super) fn reconcile(&mut self, vi: usize, old_pos: [f32; 3], old_yaw: f32, new_pos: [f32; 3], new_yaw: f32) {
        if self.veh_idx != Some(vi) {
            self.veh_idx = Some(vi);
            self.err_pos = [0.0; 3];
            self.err_yaw = 0.0;
            return;
        }
        let dx = old_pos[0] - new_pos[0];
        let dy = old_pos[1] - new_pos[1];
        let dz = old_pos[2] - new_pos[2];
        let d2 = dx * dx + dy * dy + dz * dz;
        if d2 > 3.5 * 3.5 {
            // Large teleport / respawn / crash snap: accept authoritative pose immediately.
            self.err_pos = [0.0; 3];
            self.err_yaw = 0.0;
            return;
        }
        self.err_pos = [dx, dy, dz];
        self.err_yaw = wrap_pi(old_yaw - new_yaw).clamp(-0.65, 0.65);
    }

    pub(super) fn apply(&self, vi: usize, v: &mut Vehicle) {
        if self.veh_idx != Some(vi) {
            return;
        }
        if self.err_pos[0] == 0.0 && self.err_pos[1] == 0.0 && self.err_pos[2] == 0.0 && self.err_yaw == 0.0 {
            return;
        }
        v.pos[0] += self.err_pos[0];
        v.pos[1] += self.err_pos[1];
        v.pos[2] += self.err_pos[2];
        v.ground_z += self.err_pos[2];
        if self.err_yaw != 0.0 {
            v.yaw = wrap_pi(v.yaw + self.err_yaw);
            let (sy, cy) = sim_sin_cos(v.yaw);
            let raw_fwd = [cy, sy, 0.0];
            let dfu = raw_fwd[0] * v.up[0] + raw_fwd[1] * v.up[1] + raw_fwd[2] * v.up[2];
            v.forward = norm3(
                [raw_fwd[0] - v.up[0] * dfu, raw_fwd[1] - v.up[1] * dfu, raw_fwd[2] - v.up[2] * dfu],
                [cy, sy, 0.0],
            );
        }
    }
}
