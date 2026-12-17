//! A short history of host-confirmed cosmetic events. Renderer assets and
//! sound IDs stay local. Gameplay state always gets the packet budget first.

pub const CAPACITY: usize = 12;
pub const HISTORY_TICKS: u8 = 6;
const SEQUENCE: u16 = 0x0fff;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Kind {
    Surface = 0, SniperSurface, SniperBlocked, NeedleSurface, NeedleBlocked,
    SniperShield, SniperBody, Hit, Critical, Plasma, Charged, ShieldBreak,
    NeedleHit, NeedleBurst, NeedlePop, Blast,
}

impl Kind {
    fn parse(raw: u8) -> Option<Self> {
        use Kind::*;
        [Surface, SniperSurface, SniperBlocked, NeedleSurface, NeedleBlocked,
         SniperShield, SniperBody, Hit, Critical, Plasma, Charged, ShieldBreak,
         NeedleHit, NeedleBurst, NeedlePop, Blast].get(raw as usize).copied()
    }

    fn directed(self) -> bool {
        use Kind::*;
        matches!(self, Surface | SniperSurface | SniperBlocked | NeedleSurface |
                 NeedleBlocked | SniperShield | SniperBody)
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Impact {
    pub kind: Kind,
    pub position: [f32; 3],
    pub direction: [f32; 3],
    pub age: u8,
}

impl Impact {
    fn valid(&self) -> bool {
        if self.age >= HISTORY_TICKS || !self.position.iter().all(|v| v.is_finite() && v.abs() <= 65536.) {
            return false;
        }
        if !self.kind.directed() { return self.direction == [0.; 3]; }
        if !self.direction.iter().all(|v| v.is_finite() && v.abs() <= 1.01) { return false; }
        let [x, y, z] = self.direction;
        (0.95..=1.05).contains(&(x*x + y*y + z*z))
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Effects {
    // Newest first. IDs of subsequent entries are implicit decrements.
    newest: u16,
    events: [Option<Impact>; CAPACITY],
}

impl Effects {
    pub fn advance(&mut self) {
        for entry in &mut self.events {
            let Some(event) = entry else { break };
            event.age += 1;
            if event.age >= HISTORY_TICKS { *entry = None; }
        }
    }

    pub fn record(&mut self, kind: Kind, position: [f32; 3], direction: [f32; 3]) {
        let event = Impact { kind, position, direction, age: 0 };
        if !event.valid() { return; }
        self.events.rotate_right(1);
        self.events[0] = Some(event);
        self.newest = self.newest.wrapping_add(1) & SEQUENCE;
    }

    /// Call once per accepted snapshot. An empty, budget-limited update
    /// must not retire an event that could still fit in the next update.
    pub fn unseen(&self, cursor: &mut Option<u16>) -> impl Iterator<Item = Impact> + '_ {
        let delta = cursor.map_or(CAPACITY, |old| (self.newest.wrapping_sub(old) & SEQUENCE) as usize);
        let count = if delta > (SEQUENCE / 2) as usize || self.events[0].is_none() {
            0
        } else {
            *cursor = Some(self.newest);
            delta.min(CAPACITY)
        };
        self.events[..count].iter().rev().flatten().copied()
    }

    pub(super) fn write(&self, dst: &mut [u8]) -> usize {
        let mut count = 0;
        let mut offset = 2;
        for event in self.events.iter().flatten() {
            let size = if event.kind.directed() { 25 } else { 13 };
            let Some(row) = dst.get_mut(offset..offset + size) else { break };
            row[0] = event.kind as u8 | event.age << 5;
            let floats = event.position.into_iter().chain(event.direction);
            for (field, v) in row[1..].chunks_exact_mut(4).zip(floats) {
                field.copy_from_slice(&v.to_le_bytes());
            }
            offset += size;
            count += 1;
        }
        dst[..2].copy_from_slice(&(self.newest << 4 | count).to_le_bytes());
        offset
    }

    pub(super) fn read(src: &[u8]) -> Option<Self> {
        let header = u16::from_le_bytes(src.get(..2)?.try_into().ok()?);
        let mut out = Self { newest: header >> 4, ..Self::default() };
        let mut rest = &src[2..];
        let mut age = 0;
        for entry in out.events.get_mut(..(header & 15) as usize)? {
            let tag = *rest.first()?;
            let kind = Kind::parse(tag & 31)?;
            let (row, tail) = rest.split_at_checked(if kind.directed() { 25 } else { 13 })?;
            let field = |i| f32::from_bits(super::word(row, i));
            let event = Impact { kind, age: tag >> 5, position: [1, 5, 9].map(field),
                direction: if kind.directed() { [13, 17, 21].map(field) } else { [0.; 3] } };
            if event.age < age || !event.valid() { return None; }
            age = event.age;
            *entry = Some(event);
            rest = tail;
        }
        rest.is_empty().then_some(out)
    }
}
