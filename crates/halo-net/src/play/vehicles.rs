//! Compact authoritative vehicle snapshots for 2..=6 player dedicated arenas (Blood Gulch
//! Warthogs, Ghosts, Scorpions & Banshees). Uses 1 byte when no vehicles are active, and at most
//! 225 bytes with all 8 Blood Gulch vehicles active — keeping 6-player `ArenaSnapshot` <= 1200 B MTU.
use super::{word, MAX_PLAYERS};

pub const ARENA_VEHICLES: usize = 8;
pub const RECORD: usize = 28;
pub(super) const MAX_BYTES: usize = 1 + RECORD * ARENA_VEHICLES;

pub const KIND_WARTHOG: u8 = 0;
pub const KIND_GHOST: u8 = 1;
pub const KIND_BANSHEE: u8 = 2;
pub const KIND_SCORPION: u8 = 3;
pub const EMPTY_SEAT: u8 = 7;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ArenaVehicle {
    pub kind: u8,
    pub pos: [f32; 3],
    pub vel: [f32; 3],
    pub yaw: f32,
    pub up: [f32; 3],
    pub turret_yaw: f32,
    pub turret_pitch: f32,
    pub seats: [u8; 3],
    pub health: u8,
    pub engine_rpm: u8,
    pub firing: bool,
    pub steer: i8,
}

impl Default for ArenaVehicle {
    fn default() -> Self {
        Self {
            kind: KIND_WARTHOG,
            pos: [0.0; 3],
            vel: [0.0; 3],
            yaw: 0.0,
            up: [0.0, 0.0, 1.0],
            turret_yaw: 0.0,
            turret_pitch: 0.0,
            seats: [EMPTY_SEAT; 3],
            health: 175,
            engine_rpm: 0,
            firing: false,
            steer: 0,
        }
    }
}

fn wrap_pi(angle: f32) -> f32 {
    use core::f32::consts::{PI, TAU};
    let mut a = angle % TAU;
    if a > PI {
        a -= TAU;
    } else if a < -PI {
        a += TAU;
    }
    a
}

fn valid_seat(seat: u8) -> bool {
    seat == EMPTY_SEAT || (seat as usize) < MAX_PLAYERS
}

impl ArenaVehicle {
    pub fn valid(&self) -> bool {
        self.kind <= KIND_SCORPION
            && self.pos.iter().all(|v| v.is_finite() && v.abs() <= 65536.0)
            && self.vel.iter().all(|v| v.is_finite() && v.abs() <= 512.0)
            && self.yaw.is_finite()
            && self.up.iter().all(|v| v.is_finite() && v.abs() <= 1.05)
            && self.turret_yaw.is_finite()
            && self.turret_pitch.is_finite()
            && (-1.6..=1.6).contains(&self.turret_pitch)
            && self.seats.iter().all(|&s| valid_seat(s))
            && (-3..=3).contains(&self.steer)
    }

    fn write(&self, dst: &mut [u8]) {
        use core::f32::consts::PI;
        for (out, v) in dst[..12].chunks_exact_mut(4).zip(self.pos) {
            out.copy_from_slice(&v.to_le_bytes());
        }
        for (out, v) in dst[12..18].chunks_exact_mut(2).zip(self.vel) {
            let q = (v * 64.0).clamp(-32767.0, 32767.0) as i16;
            out.copy_from_slice(&q.to_le_bytes());
        }
        let yaw_q = (wrap_pi(self.yaw) * (32767.0 / PI)).clamp(-32767.0, 32767.0) as i16;
        dst[18..20].copy_from_slice(&yaw_q.to_le_bytes());
        dst[20] = ((self.up[0].clamp(-1.0, 1.0) * 127.0) as i8) as u8;
        dst[21] = ((self.up[1].clamp(-1.0, 1.0) * 127.0) as i8) as u8;
        dst[22] = ((wrap_pi(self.turret_yaw) * (127.0 / PI)).clamp(-127.0, 127.0) as i8) as u8;
        dst[23] = ((self.turret_pitch * 80.0).clamp(-127.0, 127.0) as i8) as u8;
        let steer_q = (self.steer.clamp(-3, 3) + 3) as u16;
        let meta: u16 = (self.seats[0] as u16 & 7)
            | ((self.seats[1] as u16 & 7) << 3)
            | ((self.seats[2] as u16 & 7) << 6)
            | ((self.kind as u16 & 1) << 9)
            | (((self.up[2] < 0.0) as u16) << 10)
            | ((self.firing as u16) << 11)
            | ((steer_q & 7) << 12)
            | (((self.kind as u16 >> 1) & 1) << 15);
        dst[24..26].copy_from_slice(&meta.to_le_bytes());
        dst[26] = self.health;
        dst[27] = self.engine_rpm;
    }

    fn read(src: &[u8]) -> Option<Self> {
        use core::f32::consts::PI;
        if src.len() < RECORD {
            return None;
        }
        let float = |i| f32::from_bits(word(src, i));
        let i16_at = |i: usize| i16::from_le_bytes([src[i], src[i + 1]]);
        let meta = u16::from_le_bytes([src[24], src[25]]);
        let steer_raw = ((meta >> 12) & 7) as i8;
        if steer_raw > 6 {
            return None;
        }
        let ux = (src[20] as i8) as f32 / 127.0;
        let uy = (src[21] as i8) as f32 / 127.0;
        let uz_sq = (1.0 - ux * ux - uy * uy).max(0.0);
        // Newton-Raphson sqrt for no_std compatibility
        let mut uz = if uz_sq > 0.0 { 0.5 * (uz_sq + 1.0) } else { 0.0 };
        if uz > 0.0 {
            for _ in 0..5 {
                uz = 0.5 * (uz + uz_sq / uz);
            }
        }
        if (meta & (1 << 10)) != 0 {
            uz = -uz;
        }
        let kind = (((meta >> 9) & 1) | (((meta >> 15) & 1) << 1)) as u8;
        let v = Self {
            kind,
            pos: [float(0), float(4), float(8)],
            vel: [
                i16_at(12) as f32 / 64.0,
                i16_at(14) as f32 / 64.0,
                i16_at(16) as f32 / 64.0,
            ],
            yaw: (i16_at(18) as f32) * (PI / 32767.0),
            up: [ux, uy, uz],
            turret_yaw: ((src[22] as i8) as f32) * (PI / 127.0),
            turret_pitch: ((src[23] as i8) as f32) / 80.0,
            seats: [
                (meta & 7) as u8,
                ((meta >> 3) & 7) as u8,
                ((meta >> 6) & 7) as u8,
            ],
            health: src[26],
            engine_rpm: src[27],
            firing: (meta & (1 << 11)) != 0,
            steer: steer_raw - 3,
        };
        v.valid().then_some(v)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ArenaVehicles(pub [Option<ArenaVehicle>; ARENA_VEHICLES]);

impl ArenaVehicles {
    pub fn valid(&self) -> bool {
        self.0.iter().flatten().all(ArenaVehicle::valid)
    }

    pub(super) fn write(&self, dst: &mut [u8]) -> Option<usize> {
        if !self.valid() {
            return None;
        }
        let mut mask = 0u8;
        let mut offset = 1;
        for (slot, entry) in self.0.iter().enumerate() {
            let Some(v) = entry else { continue };
            mask |= 1 << slot;
            v.write(&mut dst[offset..offset + RECORD]);
            offset += RECORD;
        }
        dst[0] = mask;
        Some(offset)
    }

    pub(super) fn read_prefix(src: &[u8]) -> Option<(Self, &[u8])> {
        let mask = *src.first()?;
        if ((mask as u16) >> ARENA_VEHICLES) != 0 {
            return None;
        }
        let need = 1 + RECORD * (mask.count_ones() as usize);
        let (block, rest) = src.split_at_checked(need)?;
        let mut out = Self::default();
        let mut rows = block[1..].chunks_exact(RECORD);
        for (slot, entry) in out.0.iter_mut().enumerate() {
            if (mask & (1 << slot)) == 0 {
                continue;
            }
            let row = rows.next()?;
            *entry = Some(ArenaVehicle::read(row)?);
        }
        out.valid().then_some((out, rest))
    }
}
