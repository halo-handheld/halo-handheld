//! Translate the shared simulation pool to the two-player protocol.
//! Only the host runs collision, lifetime, scoring and damage.
use super::*;
use crate::{Projectile, ProjectileKind, WeaponKind};
use halo_net::play::projectiles::{Flight, Kind, Projectiles, SLOTS};

// One temporary launch per seat can overlap an object's final sweep.
const POOL: usize = SLOTS + SEATS.len();
const _: () = assert!(POOL <= crate::MAX_PROJECTILES);

pub(super) fn has_capacity(w: &World, kind: WeaponKind) -> bool {
    // The shared allocator uses the first vacant slot. Apply backpressure
    // before spending inventory, leaving the offline pool unrestricted.
    if !matches!(kind, WeaponKind::Needler | WeaponKind::RocketLauncher | WeaponKind::SniperRifle)
        || w.projectiles[..SLOTS].iter().any(|p| !p.active) {
        return true;
    }
    // Zero-timer objects still get their last collision check this tick.
    // Count any launch already borrowing space during this same frame.
    w.projectiles[..POOL].iter().filter(|p| p.active && p.fuse_ticks != 0).count() < SLOTS
}

pub(super) fn has_grenade_capacity(w: &World) -> bool {
    if w.projectiles[..SLOTS].iter().any(|p| !p.active) {
        return true;
    }
    w.projectiles[..POOL].iter().filter(|p| p.active && p.fuse_ticks != 0).count() < SLOTS
}

pub(super) fn finish_tick(w: &mut World) {
    let (stable, temporary) = w.projectiles[..POOL].split_at_mut(SLOTS);
    for launch in temporary.iter_mut().filter(|p| p.active) {
        // Only move new launches, before they acquire a visible network ID.
        if let Some(slot) = stable.iter_mut().find(|p| !p.active) {
            *slot = core::mem::replace(launch, Projectile::EMPTY);
        }
    }
}

pub(super) fn snapshot(w: &World) -> Option<Projectiles> {
    let mut out = Projectiles::default();
    for (i, p) in w.projectiles.iter().enumerate().filter(|(_, p)| p.active) {
        // Fail closed if a new simulation type or allocator bypasses the
        // supported set. Never send an incomplete snapshot that erases it.
        *out.0.get_mut(i)? = Some(Flight {
            kind: match p.kind {
                ProjectileKind::Needle => Kind::Needle,
                ProjectileKind::Rocket => Kind::Rocket,
                ProjectileKind::SniperBullet => Kind::Sniper,
                ProjectileKind::FragGrenade => Kind::FragGrenade,
                ProjectileKind::PlasmaGrenade => Kind::PlasmaGrenade,
                _ => return None,
            },
            owner: *SEATS.get(p.owner_biped as usize)?,
            position: p.pos,
            velocity: p.vel,
            remaining: p.fuse_ticks,
        });
    }
    out.valid().then_some(out)
}

#[derive(Default)]
pub(super) struct History([Option<[f32; 3]>; SLOTS]);

impl History {
    pub(super) fn restore(&mut self, w: &mut World, tick: u32, flights: &Projectiles) {
        let adjacent = tick.wrapping_sub(w.tick_count) == 2;
        for ((p, old), entry) in w.projectiles.iter_mut().zip(&mut self.0).zip(&flights.0) {
            *old = None;
            let Some(f) = entry else {
                if p.active { *p = Projectile::EMPTY; }
                continue;
            };
            let kind = match f.kind {
                Kind::Needle => ProjectileKind::Needle,
                Kind::Rocket => ProjectileKind::Rocket,
                Kind::Sniper => ProjectileKind::SniperBullet,
                Kind::FragGrenade => ProjectileKind::FragGrenade,
                Kind::PlasmaGrenade => ProjectileKind::PlasmaGrenade,
            };
            let owner = slot(f.owner) as u16;
            // Each supported timer decreases once per tick after launch (frag grenades
            // can also clamp their fuse on first bounce, so accept nearby motion too).
            let same_flight = p.fuse_ticks.checked_sub(2) == Some(f.remaining)
                || (matches!(kind, ProjectileKind::FragGrenade | ProjectileKind::PlasmaGrenade)
                    && f.remaining <= p.fuse_ticks
                    && (0..3).all(|k| (p.pos[k] - f.position[k]).abs() < 2.5));
            if adjacent && p.active && p.kind == kind && p.owner_biped == owner && same_flight {
                *old = Some(p.pos);
            }
            *p = Projectile {
                active: true, kind, owner_biped: owner, pos: f.position, vel: f.velocity,
                fuse_ticks: f.remaining, ..Projectile::EMPTY
            };
        }
    }

    pub(super) fn previous(&self, index: usize) -> Option<[f32; 3]> {
        self.0.get(index).copied().flatten()
    }
}
