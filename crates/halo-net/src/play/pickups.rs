//! Each peer already has the same verified placement table. Only non-default
//! quantities, respawn timers and the small pool of dropped items go on wire.
use super::{valid_kind, InventorySlot};

pub const MAP_ITEMS: usize = 48;
pub const DROPS: usize = 8;
const DROP_BYTES: usize = 21;
pub(super) const MAX_BYTES: usize = 10 + 2 * MAP_ITEMS + DROP_BYTES * DROPS;

#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
pub enum Availability {
    #[default]
    Ready,
    Waiting(u16),
    Remaining(u16),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Drop {
    pub position: [f32; 3],
    pub yaw: f32,
    pub item: InventorySlot,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Pickups {
    pub count: u8,
    pub map: [Availability; MAP_ITEMS],
    pub drops: [Option<Drop>; DROPS],
}

impl Default for Pickups {
    fn default() -> Self {
        Self {
            count: 0,
            map: [Availability::Ready; MAP_ITEMS],
            drops: [None; DROPS],
        }
    }
}

/// The prompt references a map or drop slot. Notice numbers count completed
/// transfers, including repeat pickups of the same kind.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PickupView {
    pub grenades: u8,
    pub plasma: u8,
    pub charge: u8,
    pub prompt: Option<u8>,
    pub notice: u16,
    pub kind: u8,
    pub subtype: u8,
    pub ticks: u8,
}

impl PickupView {
    pub fn valid(self) -> bool {
        self.grenades <= 4 && self.plasma <= 4 && self.charge <= 45
            && self.prompt.is_none_or(|i| (i as usize) < MAP_ITEMS + DROPS)
            && self.ticks <= 90 && (self.ticks == 0) == (self.kind == 0)
            && match self.kind {
                0 => self.subtype == 0,
                1 => self.subtype == 0,
                2 => self.subtype == 1,
                3 => (3..=7).contains(&self.subtype) || self.subtype == 9,
                4 => self.subtype == 2,
                5 => valid_kind(self.subtype),
                6 => self.subtype == 8,
                7 => self.subtype == 10,
                _ => false,
            }
    }

    pub(super) fn write(self, dst: &mut [u8]) {
        dst[..6].copy_from_slice(&[self.grenades | self.plasma << 4, self.charge,
            self.prompt.unwrap_or(u8::MAX), self.kind, self.subtype, self.ticks]);
        dst[6..8].copy_from_slice(&self.notice.to_le_bytes());
    }

    pub(super) fn read(src: &[u8]) -> Self {
        Self {
            grenades: src[0] & 15, plasma: src[0] >> 4, charge: src[1],
            prompt: (src[2] != u8::MAX).then_some(src[2]), kind: src[3], subtype: src[4],
            ticks: src[5], notice: u16::from_le_bytes([src[6], src[7]]),
        }
    }
}

impl Pickups {
    pub fn valid(&self) -> bool {
        self.count as usize <= MAP_ITEMS && self.map.iter().enumerate().all(|(i, value)| match value {
            Availability::Ready => true,
            Availability::Waiting(n) | Availability::Remaining(n) =>
                i < self.count as usize && (1..=0x7fff).contains(n),
        }) && self.drops.iter().flatten().all(|d| valid_kind(d.item.kind)
            && d.position.iter().all(|v| v.is_finite() && v.abs() <= 65536.)
            && d.yaw.is_finite() && d.yaw.abs() <= 65536.)
    }

    pub(super) fn write(&self, dst: &mut [u8]) -> Option<usize> {
        if !self.valid() { return None; }
        let mut map_mask = 0u64;
        let mut drops = 0u8;
        let mut offset = 10;
        for (i, state) in self.map.iter().enumerate() {
            let value = match *state {
                Availability::Ready => continue,
                Availability::Waiting(t) => t,
                Availability::Remaining(n) => 0x8000 | n,
            };
            map_mask |= 1u64 << i;
            dst[offset..offset+2].copy_from_slice(&value.to_le_bytes());
            offset += 2;
        }
        for (i, drop) in self.drops.iter().enumerate() {
            let Some(d) = drop else { continue };
            drops |= 1 << i;
            for v in [d.position[0], d.position[1], d.position[2], d.yaw] {
                dst[offset..offset+4].copy_from_slice(&v.to_le_bytes());
                offset += 4;
            }
            d.item.write(&mut dst[offset..offset+5]);
            offset += 5;
        }
        dst[0] = self.count;
        dst[1..9].copy_from_slice(&map_mask.to_le_bytes());
        dst[9] = drops;
        Some(offset)
    }

    pub(super) fn read_prefix(src: &[u8]) -> Option<(Self, &[u8])> {
        let mut state = Self { count: *src.first()?, ..Self::default() };
        let mask = u64::from_le_bytes(src.get(1..9)?.try_into().ok()?);
        if (mask >> MAP_ITEMS) != 0 { return None; }
        let drops = *src.get(9)?;
        let size = 10 + 2 * mask.count_ones() as usize + DROP_BYTES * drops.count_ones() as usize;
        let (src, rest) = src.split_at_checked(size)?;
        let mut offset = 10;
        for (i, value) in state.map.iter_mut().enumerate() {
            if mask & (1u64 << i) == 0 { continue; }
            let n = u16::from_le_bytes([src[offset], src[offset+1]]);
            *value = if n & 0x8000 == 0 { Availability::Waiting(n) }
                     else { Availability::Remaining(n & 0x7fff) };
            offset += 2;
        }
        for (i, drop) in state.drops.iter_mut().enumerate() {
            if drops & (1 << i) == 0 { continue; }
            let [x, y, z, yaw] = [0, 4, 8, 12].map(|n| f32::from_bits(super::word(src, offset+n)));
            *drop = Some(Drop { position: [x, y, z], yaw, item: InventorySlot::read(&src[offset+16..offset+21]) });
            offset += DROP_BYTES;
        }
        state.valid().then_some((state, rest))
    }
}
