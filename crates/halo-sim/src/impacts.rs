//! Local presentation of confirmed impacts. The host and replica use the
//! same particle and sound recipes, with no collision queries or damage here.
use super::{sim_sin_cos, Particle, World, DT, MAX_PARTICLES};
use halo_net::play::effects::{Effects, Impact, Kind};
use pack_format::SoundId;

impl Particle {
    fn advance(&mut self) {
        if !self.active { return; }
        for k in 0..3 { self.pos[k] += self.vel[k] * DT; }
        if self.ttl_ticks > 0 { self.ttl_ticks -= 1; }
        else { self.active = false; }
    }
}

impl World {
    pub(super) fn step_particles(&mut self) {
        for pt in &mut self.particles { pt.advance(); }
        for vb in &mut self.visual_bolts {
            if !vb.active { continue; }
            for k in 0..3 { vb.pos[k] += vb.vel[k] * DT; }
            if vb.ttl_ticks > 1 { vb.ttl_ticks -= 1; } else { vb.active = false; }
        }
    }

    pub(super) fn catch_up_particles(&mut self, ticks: u32) {
        if ticks == 0 { return; }
        for pt in self.particles.iter_mut().filter(|p| p.active) {
            // No loop proportional to a remote tick gap.
            if ticks > pt.ttl_ticks as u32 { pt.active = false; }
            else { for _ in 0..ticks { pt.advance(); } }
        }
        for vb in self.visual_bolts.iter_mut().filter(|v| v.active) {
            if ticks >= vb.ttl_ticks as u32 { vb.active = false; }
            else {
                let dt_all = DT * (ticks as f32);
                for k in 0..3 { vb.pos[k] += vb.vel[k] * dt_all; }
                vb.ttl_ticks = vb.ttl_ticks.saturating_sub(ticks as u8);
            }
        }
    }

    pub(super) fn impact(&mut self, history: &mut Option<&mut Effects>, kind: Kind,
                         pos: [f32; 3], direction: [f32; 3]) {
        if let Some(log) = history { log.record(kind, pos, direction); }
        self.present_impact(kind, pos, direction);
    }

    pub(super) fn replay_impact(&mut self, event: Impact) {
        let start = self.particle_cursor;
        self.present_impact(event.kind, event.position, event.direction);
        // Host particles take their first step on the contact tick. Age just
        // this event's particles, including when the ring wraps mid-burst.
        for i in 0..self.particle_cursor.wrapping_sub(start) {
            let pt = &mut self.particles[start.wrapping_add(i) % MAX_PARTICLES];
            for _ in 0..=event.age { pt.advance(); }
        }
    }

    fn present_impact(&mut self, kind: Kind, pos: [f32; 3], d: [f32; 3]) {
        use Kind::*;
        match kind {
            Surface | SniperSurface | SniperBlocked => {
                self.add_decal(pos, d);
                let (speed, lift, color, size, ttl, gain) = match kind {
                    Surface => (1.1, 0.35, 0xFFE8_E0B8, 0.045, 5, 0.45),
                    SniperSurface => (1.4, 0.5, 0xFFE8_E0C8, 0.055, 6, 0.65),
                    _ => (1.2, 0.4, 0xFFE8_E0C8, 0.055, 6, 0.),
                };
                self.spawn_particle(pos, [d[0]*speed, d[1]*speed, d[2]*speed+lift], color, size, ttl);
                if gain > 0. { self.audio_queue.push_3d(SoundId::BulletImpact, pos, gain); }
            }
            NeedleSurface | NeedleBlocked => {
                let (speed, size) = if kind == NeedleBlocked { (0.9, 0.06) } else { (0.8, 0.05) };
                self.spawn_particle(pos, d.map(|v| v*speed), 0xFFFF_48FF, size, 5);
            }
            SniperShield => self.spawn_particle(pos, [-d[0]*1.1, -d[1]*1.1, 0.9], 0xFFFF_D048, 0.085, 7),
            SniperBody => self.spawn_particle(pos, [-d[0]*0.9, -d[1]*0.9, 1.0], 0xFF28_28E8, 0.075, 8),
            Hit | Critical | Plasma => {
                let sound = if kind == Plasma { SoundId::PlasmaRifleHit } else { SoundId::BulletImpact };
                self.audio_queue.push_3d(sound, pos, 0.65);
                let color = if kind == Critical { 0xFF40_40FF } else { 0xFF80_FF40 };
                self.spawn_particle(pos, [0., 0., 0.8], color, 0.055, 6);
            }
            Charged => {
                self.audio_queue.push_3d(SoundId::PlasmaRifleHit, pos, 0.95);
                self.spawn_particle(pos, [0., 0., 1.], 0xFF40_FF60, 0.14, 10);
            }
            ShieldBreak => self.shield_sparks(pos, 0xFFFF_F098),
            NeedleHit => {
                self.audio_queue.push_3d(SoundId::BulletImpact, pos, 0.75);
                self.spawn_particle(pos, [0., 0., 0.7], 0xFFFF_40FF, 0.055, 6);
            }
            NeedlePop => self.spawn_particle(pos, [0., 0., 1.4], 0xFFFF_60FF, 0.11, 10),
            NeedleBurst => {
                self.audio_queue.push_3d(SoundId::NeedlerSupercombine, pos, 1.0);
                for k in 0..14 {
                    let (sa, ca) = sim_sin_cos(k as f32 * (core::f32::consts::TAU / 14.0));
                    let color = if k & 1 == 0 { 0xE0FF_48FF } else { 0xD8FF_B8FF };
                    self.spawn_particle(pos, [ca*2.8, sa*2.8, 1.8 + (k%3) as f32*0.4], color, 0.14, 13);
                }
            }
            Blast => {
                self.audio_queue.push_3d(SoundId::FragExplode, pos, 1.0);
                for k in 0..12 {
                    let (sa, ca) = sim_sin_cos(k as f32 * (core::f32::consts::TAU / 12.0));
                    let color = if k & 1 == 0 { 0xFF28_94FF } else { 0xE868_E8FF };
                    self.spawn_particle(pos, [ca*3.8, sa*3.8, 3.], color, 0.28, 18);
                }
                for k in 0..6 {
                    let (sa, ca) = sim_sin_cos(k as f32 * (core::f32::consts::TAU / 6.0));
                    self.spawn_particle([pos[0], pos[1], pos[2]+0.3], [ca*1.8, sa*1.8, 2.4], 0xB898_9898, 0.34, 24);
                }
            }
        }
    }

    pub(super) fn shield_sparks(&mut self, pos: [f32; 3], color: u32) {
        for k in 0..6 {
            let (sa, ca) = sim_sin_cos(k as f32 * (core::f32::consts::TAU / 6.0));
            self.spawn_particle(pos, [ca*1.8, sa*1.8, 1.0], color, 0.10, 14);
        }
    }
}
