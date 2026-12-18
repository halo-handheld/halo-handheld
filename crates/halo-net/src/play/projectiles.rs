//! A complete set of in-flight objects, ordered by stable duel slot.
//! A zero bit retires that slot even if the previous snapshot was lost.
use crate::lobby::Seat;

// Fit all slots beside the maximum pickup state in one 1200-byte datagram.
// Keep all six floats exact so the authoritative and replica hashes agree.
pub const SLOTS: usize = 28;
const RECORD: usize = 26;
pub(super) const MAX_BYTES: usize = 4 + RECORD * SLOTS;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Needle,
    Rocket,
    Sniper,
    FragGrenade,
    PlasmaGrenade,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Flight {
    pub kind: Kind,
    pub owner: Seat,
    pub remaining: u16,
    pub position: [f32; 3],
    pub velocity: [f32; 3],
}

impl Flight {
    fn valid(&self) -> bool {
        // The last movement step for a needle, rocket, or grenade can leave zero ticks.
        let (timer, speed) = match self.kind {
            Kind::Needle => (self.remaining <= 42, 32.),
            Kind::Rocket => (self.remaining <= 265, 32.),
            Kind::Sniper => ((1..=7).contains(&self.remaining), 1024.),
            Kind::FragGrenade => (self.remaining <= 180, 32.),
            Kind::PlasmaGrenade => (self.remaining <= 120, 32.),
        };
        timer && self.position.iter().all(|v| v.is_finite() && v.abs() <= 65536.)
            && self.velocity.iter().all(|v| v.is_finite() && v.abs() <= speed)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Projectiles(pub [Option<Flight>; SLOTS]);

impl Projectiles {
    pub fn valid(&self) -> bool { self.0.iter().flatten().all(Flight::valid) }

    pub(super) fn write(&self, dst: &mut [u8]) -> Option<usize> {
        if !self.valid() { return None; }
        let mut mask = 0u32;
        let mut offset = 4;
        for (slot, entry) in self.0.iter().enumerate() {
            let Some(f) = entry else { continue };
            mask |= 1 << slot;
            let row = &mut dst[offset..offset + RECORD];
            let kind = match f.kind {
                Kind::Needle => 0,
                Kind::Rocket => 1,
                Kind::Sniper => 2,
                Kind::FragGrenade => 3,
                Kind::PlasmaGrenade => 4,
            };
            let flags = kind | ((f.owner == Seat::Guest) as u16) << 3 | f.remaining << 4;
            row[..2].copy_from_slice(&flags.to_le_bytes());
            let values = f.position.into_iter().chain(f.velocity);
            for (dst, v) in row[2..].chunks_exact_mut(4).zip(values) {
                dst.copy_from_slice(&v.to_le_bytes());
            }
            offset += RECORD;
        }
        dst[..4].copy_from_slice(&mask.to_le_bytes());
        Some(offset)
    }

    pub(super) fn read_prefix(src: &[u8]) -> Option<(Self, &[u8])> {
        let mask = u32::from_le_bytes(src.get(..4)?.try_into().ok()?);
        if mask >> SLOTS != 0 { return None; }
        let (src, rest) = src.split_at_checked(4 + RECORD * mask.count_ones() as usize)?;
        let mut out = Self::default();
        let mut rows = src[4..].chunks_exact(RECORD);
        for (slot, entry) in out.0.iter_mut().enumerate() {
            if mask & (1 << slot) == 0 { continue; }
            let row = rows.next()?;
            let flags = u16::from_le_bytes([row[0], row[1]]);
            let kind = match flags & 7 {
                0 => Kind::Needle,
                1 => Kind::Rocket,
                2 => Kind::Sniper,
                3 => Kind::FragGrenade,
                4 => Kind::PlasmaGrenade,
                _ => return None,
            };
            let value = |i| f32::from_bits(super::word(row, i));
            *entry = Some(Flight {
                kind,
                owner: if flags & 8 == 0 { Seat::Host } else { Seat::Guest },
                remaining: flags >> 4,
                position: [2, 6, 10].map(value),
                velocity: [14, 18, 22].map(value),
            });
        }
        out.valid().then_some((out, rest))
    }
}
