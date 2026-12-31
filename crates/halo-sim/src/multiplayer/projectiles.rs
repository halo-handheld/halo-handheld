//! Translate the shared simulation pool to the 1v1 and 2..=6 player protocols.
//! Only the host/server runs collision, lifetime, scoring and damage.
use super::*;
use crate::{Projectile, ProjectileKind, WeaponKind};
use halo_net::play::projectiles::{
    ArenaFlight, ArenaProjectiles, Flight, Kind, Projectiles, ARENA_SLOTS, SLOTS,
};
use halo_net::play::MAX_PLAYERS;

// One temporary launch per seat can overlap an object's final sweep.
const POOL: usize = SLOTS + SEATS.len();
const ARENA_POOL: usize = ARENA_SLOTS + MAX_PLAYERS;
const _: () = assert!(POOL <= crate::MAX_PROJECTILES);
const _: () = assert!(ARENA_POOL <= crate::MAX_PROJECTILES);

pub(super) fn has_capacity_for(w: &World, kind: WeaponKind, arena: bool) -> bool {
    let (slots, pool) = if arena { (ARENA_SLOTS, ARENA_POOL) } else { (SLOTS, POOL) };
    // The shared allocator uses the first vacant slot. Apply backpressure
    // before spending inventory, leaving the offline pool unrestricted.
    if !matches!(kind, WeaponKind::Needler | WeaponKind::RocketLauncher | WeaponKind::SniperRifle)
        || w.projectiles[..slots].iter().any(|p| !p.active) {
        return true;
    }
    // Zero-timer objects still get their last collision check this tick.
    // Count any launch already borrowing space during this same frame.
    w.projectiles[..pool].iter().filter(|p| p.active && p.fuse_ticks != 0).count() < slots
}

pub(super) fn has_grenade_capacity_for(w: &World, arena: bool) -> bool {
    let (slots, pool) = if arena { (ARENA_SLOTS, ARENA_POOL) } else { (SLOTS, POOL) };
    if w.projectiles[..slots].iter().any(|p| !p.active) {
        return true;
    }
    w.projectiles[..pool].iter().filter(|p| p.active && p.fuse_ticks != 0).count() < slots
}

pub(super) fn finish_tick_for(w: &mut World, arena: bool) {
    let (slots, pool) = if arena { (ARENA_SLOTS, ARENA_POOL) } else { (SLOTS, POOL) };
    let (stable, temporary) = w.projectiles[..pool].split_at_mut(slots);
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
                ProjectileKind::Bullet => Kind::Bullet,
                ProjectileKind::PlasmaBolt => Kind::PlasmaBolt,
                ProjectileKind::FuelRod => Kind::FuelRod,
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

pub(super) fn snapshot_arena(w: &World, player_count: usize) -> Option<ArenaProjectiles> {
    let mut out = ArenaProjectiles::default();
    let ff = w.firefight.active || w.mp_config.mode.is_firefight();
    let mut slot_out = 0usize;
    for (i, p) in w.projectiles.iter().enumerate().filter(|(_, p)| p.active) {
        let owner_seat = if (p.owner_biped as usize) < player_count {
            p.owner_biped as u8
        } else if ff {
            // Covenant projectiles ride seat 7 (< MAX_PLAYERS) so all co-op clients see plasma bolts, needles & grenades!
            (MAX_PLAYERS - 1) as u8
        } else {
            return None;
        };
        let target_slot = if ff {
            if slot_out >= ARENA_SLOTS {
                break;
            }
            let s = slot_out;
            slot_out += 1;
            s
        } else {
            i
        };
        let Some(dst) = out.0.get_mut(target_slot) else {
            if ff {
                break;
            }
            return None;
        };
        let kind = match p.kind {
            ProjectileKind::Needle => Kind::Needle,
            ProjectileKind::Rocket => Kind::Rocket,
            ProjectileKind::SniperBullet => Kind::Sniper,
            ProjectileKind::FragGrenade => Kind::FragGrenade,
            ProjectileKind::PlasmaGrenade => Kind::PlasmaGrenade,
            ProjectileKind::Bullet => Kind::Bullet,
            ProjectileKind::PlasmaBolt => Kind::PlasmaBolt,
            ProjectileKind::FuelRod => Kind::FuelRod,
            _ => {
                if ff {
                    continue;
                }
                return None;
            }
        };
        *dst = Some(ArenaFlight {
            kind,
            owner_seat,
            position: p.pos,
            velocity: p.vel,
            // Firefight AI uses range-based lifetimes. Only bound the replica's
            // timer, leaving the authoritative projectile and damage unchanged.
            remaining: if ff && p.owner_biped as usize >= player_count {
                p.fuse_ticks.min(match kind {
                    Kind::Needle => 42,
                    Kind::Bullet | Kind::PlasmaBolt => 60,
                    _ => u16::MAX,
                })
            } else {
                p.fuse_ticks
            },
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
                Kind::Bullet => ProjectileKind::Bullet,
                Kind::PlasmaBolt => ProjectileKind::PlasmaBolt,
                Kind::FuelRod => ProjectileKind::FuelRod,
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

    pub(super) fn restore_arena(
        &mut self,
        w: &mut World,
        tick: u32,
        flights: &ArenaProjectiles,
        suppress_local_veh_sec: bool,
        suppress_local_veh_mg: bool,
    ) {
        let adjacent = tick.wrapping_sub(w.tick_count) == 2;
        for i in 0..SLOTS {
            self.0[i] = None;
            let Some(f) = flights.0.get(i).copied().flatten() else {
                if w.projectiles[i].active {
                    w.projectiles[i] = Projectile::EMPTY;
                }
                continue;
            };
            let p = &mut w.projectiles[i];
            let kind = match f.kind {
                Kind::Needle => ProjectileKind::Needle,
                Kind::Rocket => ProjectileKind::Rocket,
                Kind::Sniper => ProjectileKind::SniperBullet,
                Kind::FragGrenade => ProjectileKind::FragGrenade,
                Kind::PlasmaGrenade => ProjectileKind::PlasmaGrenade,
                Kind::Bullet => ProjectileKind::Bullet,
                Kind::PlasmaBolt => ProjectileKind::PlasmaBolt,
                Kind::FuelRod => ProjectileKind::FuelRod,
            };
            let owner = f.owner_seat as u16;
            let same_flight = p.fuse_ticks.checked_sub(2) == Some(f.remaining)
                || (matches!(kind, ProjectileKind::FragGrenade | ProjectileKind::PlasmaGrenade)
                    && f.remaining <= p.fuse_ticks
                    && (0..3).all(|k| (p.pos[k] - f.position[k]).abs() < 2.5));
            let is_existing = adjacent && p.active && p.kind == kind && p.owner_biped == owner && same_flight;
            if is_existing {
                self.0[i] = Some(p.pos);
            }
            *p = Projectile {
                active: true, kind, owner_biped: owner, pos: f.position, vel: f.velocity,
                fuse_ticks: f.remaining, ..Projectile::EMPTY
            };
            // Sync Banshee Fuel Rod + Scorpion 90mm Cannon audio/FX/reload bars on online clients.
            // (Scorpion Coaxial MG is driven cleanly from `ArenaVehicle::fire_seq` + local prediction!)
            if !is_existing {
                let owner_idx = owner as usize;
                let is_local = owner_idx == w.player_index;
                if kind == ProjectileKind::FuelRod && f.remaining >= 110 {
                    if !(is_local && suppress_local_veh_sec) {
                        if is_local {
                            w.audio_queue.push_2d(pack_format::SoundId::FuelRodFire, 0.96);
                        } else {
                            w.audio_queue.push_3d(pack_format::SoundId::FuelRodFire, f.position, 0.96);
                        }
                    }
                    if owner_idx < crate::MAX_BIPEDS {
                        if let Some((vi, crate::vehicle::SeatRole::Driver)) = w.biped_vehicle(owner_idx) {
                            if w.vehicles[vi].kind == crate::vehicle::VehicleKind::Banshee {
                                w.vehicles[vi].boost_cooldown = 45;
                            }
                        }
                    }
                } else if owner_idx < crate::MAX_BIPEDS {
                    if let Some((vi, crate::vehicle::SeatRole::Driver)) = w.biped_vehicle(owner_idx) {
                        if w.vehicles[vi].kind == crate::vehicle::VehicleKind::Scorpion {
                            if kind == ProjectileKind::Rocket && f.remaining >= 225 {
                                w.vehicles[vi].boost_cooldown = 105; // 3.5s Halo CE 90mm cannon reload
                                if !(is_local && suppress_local_veh_sec) {
                                    if is_local {
                                        w.audio_queue.push_2d(pack_format::SoundId::ScorpionCannon, 1.0);
                                        w.hs_vm.add_explosion_shake(0.32);
                                    } else {
                                        w.audio_queue.push_3d(pack_format::SoundId::ScorpionCannon, f.position, 0.98);
                                    }
                                    w.spawn_particle(f.position, [0.0, 0.0, 0.55], 0xF058_B8FF, 0.34, 8);
                                    w.spawn_particle(f.position, [0.0, 0.0, 0.95], 0xB898_A4B0, 0.42, 16);
                                }
                            } else if kind == ProjectileKind::Bullet
                                && f.remaining >= 36
                                && w.vehicles[vi].fire_seq == 0
                                && !(is_local && suppress_local_veh_mg)
                            {
                                // Legacy fallback only when `fire_seq == 0` (old tests without `fire_seq`)
                                if is_local {
                                    w.audio_queue.push_2d(pack_format::SoundId::WarthogChaingun, 0.88);
                                } else {
                                    w.audio_queue.push_3d(pack_format::SoundId::WarthogChaingun, f.position, 0.88);
                                }
                                w.spawn_particle(f.position, [0.0, 0.0, 0.12], 0xE040_D0FF, 0.06, 2);
                            }
                        }
                    }
                }
            }
        }
    }

    pub(super) fn previous(&self, index: usize) -> Option<[f32; 3]> {
        self.0.get(index).copied().flatten()
    }
}

#[test]
fn firefight_long_ai_flights_preserve_authoritative_timers() {
    let mut world = World::new([0.; 3], 0.);
    world.firefight.active = true;
    for (kind, lifetime, expected) in [
        (ProjectileKind::PlasmaBolt, 107, 60),
        (ProjectileKind::PlasmaBolt, 122, 60),
        (ProjectileKind::Needle, 90, 42),
        (ProjectileKind::Bullet, 180, 60),
        (ProjectileKind::PlasmaBolt, 18, 18),
    ] {
        world.projectiles[0] = Projectile {
            active: true, kind, owner_biped: 4, fuse_ticks: lifetime, ..Projectile::EMPTY
        };
        let snapshot = snapshot_arena(&world, 2).expect("Covenant shot must not cancel a round");
        assert_eq!(snapshot.0[0].unwrap().remaining, expected);
        assert_eq!(world.projectiles[0].fuse_ticks, lifetime);
    }
    world.firefight.active = false;
    assert!(snapshot_arena(&world, 2).is_none());
}
