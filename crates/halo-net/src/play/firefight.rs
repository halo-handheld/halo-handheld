//! Compact authoritative Co-op Firefight state carried inside `ObjectiveState::Firefight`
//! in `Body::ArenaSnapshot` (`#![no_std]`, zero `alloc`).
//!
//! Designed for up to 4 human Spartans (`FF_MAX_PLAYERS = 4`) + 12 concurrent Covenant enemies
//! (`FF_MAX_WIRE_ENEMIES = 12`) + 1 Covenant Spirit Dropship:
//! - Header: 33 B (set/round/wave/lives/skulls/flags/timers/waves_cleared/team_score + 4×u32 player_scores)
//! - Optional Dropship: 10 B (quantized pos + yaw + pitch) when `dropship_phase != 0`
//! - Enemies: `count × 14 B` (slot, species/tint/weapon, quantized pos, yaw, state, hp/shield, anim/flash, sfx_cue)
//! Worst-case payload: `33 + 10 + 12*14 = 211 B` -> full 4P Firefight `ArenaSnapshot` stays ~760 B
//! (nearly 600 B below `play::MAX_BYTES = 1344`).

pub const FF_MAX_PLAYERS: usize = 4;
pub const FF_MAX_WIRE_ENEMIES: usize = 12;

/// One-shot 3D Covenant audio cue IDs packed into the low 4 bits of `WireFirefightEnemy::sfx_cue`
/// (high 4 bits carry a wrapping per-slot sequence counter for loss-tolerant deduplication).
pub const FF_SFX_NONE: u8 = 0;
pub const FF_SFX_ALERT: u8 = 1;
pub const FF_SFX_BERSERK: u8 = 2;
pub const FF_SFX_PAIN: u8 = 3;
pub const FF_SFX_DEATH: u8 = 4;
pub const FF_SFX_MELEE: u8 = 5;
pub const FF_SFX_GRENADE: u8 = 6;
pub const FF_SFX_FLEE: u8 = 7;
pub const FF_SFX_FIRE: u8 = 8;
pub const FF_SFX_SHIELD_POP: u8 = 9;

/// Exact byte length of one encoded `WireFirefightEnemy`.
pub const ENEMY_BYTES: usize = 14;
/// Exact byte length of the fixed `WireFirefight` header (excluding the `ObjectiveState` tag byte).
pub const HEADER_BYTES: usize = 33;
/// Exact byte length of the optional Spirit Dropship pose block.
pub const DROPSHIP_BYTES: usize = 10;
/// Worst-case `WireFirefight` wire length (excluding the `ObjectiveState` tag byte).
pub const MAX_BYTES: usize = HEADER_BYTES + DROPSHIP_BYTES + FF_MAX_WIRE_ENEMIES * ENEMY_BYTES;

fn quantize_pos(v: f32) -> i16 {
    let s = (v * 16.0).clamp(-32767.0, 32767.0);
    (s + if s < 0.0 { -0.5 } else { 0.5 }) as i16
}

fn dequantize_pos(q: i16) -> f32 {
    (q as f32) / 16.0
}

fn quantize_angle_u8(rad: f32) -> u8 {
    let tau = core::f32::consts::TAU;
    let mut a = rad % tau;
    if a < 0.0 {
        a += tau;
    }
    ((a / tau) * 256.0) as u8
}

fn dequantize_angle_u8(q: u8) -> f32 {
    (q as f32) * (core::f32::consts::TAU / 256.0)
}

fn quantize_angle_i16(rad: f32) -> i16 {
    let s = (rad * 4096.0).clamp(-32767.0, 32767.0);
    (s + if s < 0.0 { -0.5 } else { 0.5 }) as i16
}

fn dequantize_angle_i16(q: i16) -> f32 {
    (q as f32) / 4096.0
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct WireFirefightEnemy {
    /// Relative enemy slot `0..12` (maps to `World::bipeds[FF_MAX_PLAYERS + slot]`).
    pub slot: u8,
    /// `0=Elite, 1=Grunt, 2=Jackal, 3=Hunter`.
    pub actor_kind: u8,
    /// Armor color tint `0..7` (Blue/Red/White/Stealth/Gold Zealot).
    pub armor_tint: u8,
    /// Weapon subtype `0..7`.
    pub weapon_kind: u8,
    pub pos: [f32; 3],
    pub yaw: f32,
    /// Quantized horizontal speed `0..15` (`0.4 wu/s` steps -> `0..6.0 wu/s`).
    pub speed_4bit: u8,
    pub grounded: bool,
    pub dead: bool,
    pub crouching: bool,
    /// True when Elite is berserking or Grunt is fleeing.
    pub special: bool,
    /// `0..=255` normalized health fraction.
    pub health_pct: u8,
    /// `0..=255` normalized shield fraction.
    pub shield_pct: u8,
    /// Animation hint `0..15` (`0=idle, 1=run, 2=fire, 3=melee, 4=grenade, 5=flinch, 6=dive, 7=death`).
    pub anim_hint: u8,
    /// Hit-flash intensity `0..15` (drives shield flash & damage sparks on clients).
    pub hit_flash: u8,
    /// Packed `(seq_4bit << 4) | (cue_4bit & 0x0F)` one-shot 3D vocalization/SFX pulse.
    pub sfx_cue: u8,
}

impl WireFirefightEnemy {
    pub const EMPTY: Self = Self {
        slot: 0,
        actor_kind: 0,
        armor_tint: 0,
        weapon_kind: 0,
        pos: [0.0; 3],
        yaw: 0.0,
        speed_4bit: 0,
        grounded: true,
        dead: false,
        crouching: false,
        special: false,
        health_pct: 255,
        shield_pct: 0,
        anim_hint: 0,
        hit_flash: 0,
        sfx_cue: 0,
    };

    pub fn valid(self) -> bool {
        (self.slot as usize) < FF_MAX_WIRE_ENEMIES
            && self.actor_kind <= 3
            && self.armor_tint <= 7
            && self.weapon_kind <= 7
            && self.pos.into_iter().all(|v| v.is_finite() && v.abs() <= 2000.0)
            && self.yaw.is_finite()
    }

    fn write(self, dst: &mut [u8]) {
        dst[0] = self.slot;
        dst[1] = (self.actor_kind & 3) | ((self.armor_tint & 7) << 2) | ((self.weapon_kind & 7) << 5);
        dst[2..4].copy_from_slice(&quantize_pos(self.pos[0]).to_le_bytes());
        dst[4..6].copy_from_slice(&quantize_pos(self.pos[1]).to_le_bytes());
        dst[6..8].copy_from_slice(&quantize_pos(self.pos[2]).to_le_bytes());
        dst[8] = quantize_angle_u8(self.yaw);
        dst[9] = (self.speed_4bit & 0x0F)
            | ((self.grounded as u8) << 4)
            | ((self.dead as u8) << 5)
            | ((self.crouching as u8) << 6)
            | ((self.special as u8) << 7);
        dst[10] = self.health_pct;
        dst[11] = self.shield_pct;
        dst[12] = (self.anim_hint & 0x0F) | ((self.hit_flash & 0x0F) << 4);
        dst[13] = self.sfx_cue;
    }

    fn read(src: &[u8]) -> Option<Self> {
        let meta = src[1];
        let st = src[9];
        let af = src[12];
        let e = Self {
            slot: src[0],
            actor_kind: meta & 3,
            armor_tint: (meta >> 2) & 7,
            weapon_kind: (meta >> 5) & 7,
            pos: [
                dequantize_pos(i16::from_le_bytes([src[2], src[3]])),
                dequantize_pos(i16::from_le_bytes([src[4], src[5]])),
                dequantize_pos(i16::from_le_bytes([src[6], src[7]])),
            ],
            yaw: dequantize_angle_u8(src[8]),
            speed_4bit: st & 0x0F,
            grounded: (st & 0x10) != 0,
            dead: (st & 0x20) != 0,
            crouching: (st & 0x40) != 0,
            special: (st & 0x80) != 0,
            health_pct: src[10],
            shield_pct: src[11],
            anim_hint: af & 0x0F,
            hit_flash: (af >> 4) & 0x0F,
            sfx_cue: src[13],
        };
        e.valid().then_some(e)
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct WireFirefight {
    pub set: u8,
    pub round: u8,
    pub wave: u8,
    pub lives: u8,
    pub skulls: u8,
    pub bonus_round: bool,
    pub game_over: bool,
    pub banner_kind: u8,
    pub banner_ticks: u8,
    pub intermission_ticks: u8,
    pub total_waves_cleared: u16,
    pub team_score: u32,
    /// Per-player accumulated Firefight score across the entire match (`0..4`).
    pub player_scores: [u32; FF_MAX_PLAYERS],
    /// `0=inactive, 1=inbound, 2=hover_drop, 3=departing`.
    pub dropship_phase: u8,
    pub dropship_pos: [f32; 3],
    pub dropship_yaw: f32,
    pub dropship_pitch: f32,
    pub enemy_count: u8,
    pub enemies: [WireFirefightEnemy; FF_MAX_WIRE_ENEMIES],
}

impl Default for WireFirefight {
    fn default() -> Self {
        Self {
            set: 1,
            round: 1,
            wave: 1,
            lives: 5,
            skulls: 0,
            bonus_round: false,
            game_over: false,
            banner_kind: 0,
            banner_ticks: 0,
            intermission_ticks: 0,
            total_waves_cleared: 0,
            team_score: 0,
            player_scores: [0; FF_MAX_PLAYERS],
            dropship_phase: 0,
            dropship_pos: [0.0; 3],
            dropship_yaw: 0.0,
            dropship_pitch: 0.0,
            enemy_count: 0,
            enemies: [WireFirefightEnemy::EMPTY; FF_MAX_WIRE_ENEMIES],
        }
    }
}

impl WireFirefight {
    pub fn valid(&self) -> bool {
        if self.dropship_phase > 3
            || self.banner_kind > 31
            || (self.enemy_count as usize) > FF_MAX_WIRE_ENEMIES
        {
            return false;
        }
        if self.dropship_phase != 0
            && (!self.dropship_pos.into_iter().all(|v| v.is_finite() && v.abs() <= 2000.0)
                || !self.dropship_yaw.is_finite()
                || !self.dropship_pitch.is_finite())
        {
            return false;
        }
        self.enemies[..self.enemy_count as usize]
            .iter()
            .all(|e| e.valid())
    }

    pub(super) fn write(&self, dst: &mut [u8]) -> Option<usize> {
        if !self.valid() {
            return None;
        }
        let has_ship = self.dropship_phase != 0;
        let ec = self.enemy_count as usize;
        let need = HEADER_BYTES + if has_ship { DROPSHIP_BYTES } else { 0 } + ec * ENEMY_BYTES;
        if dst.len() < need {
            return None;
        }
        dst[0] = self.set;
        dst[1] = self.round;
        dst[2] = self.wave;
        dst[3] = self.lives;
        dst[4] = self.skulls;
        dst[5] = (self.bonus_round as u8)
            | ((self.game_over as u8) << 1)
            | ((self.banner_kind & 0x1F) << 3);
        dst[6] = self.banner_ticks;
        dst[7] = self.intermission_ticks;
        dst[8..10].copy_from_slice(&self.total_waves_cleared.to_le_bytes());
        dst[10..14].copy_from_slice(&self.team_score.to_le_bytes());
        for i in 0..FF_MAX_PLAYERS {
            let off = 14 + i * 4;
            dst[off..off + 4].copy_from_slice(&self.player_scores[i].to_le_bytes());
        }
        dst[30] = self.dropship_phase;
        dst[31] = self.enemy_count;
        dst[32] = 0; // reserved
        let mut off = HEADER_BYTES;
        if has_ship {
            dst[off..off + 2].copy_from_slice(&quantize_pos(self.dropship_pos[0]).to_le_bytes());
            dst[off + 2..off + 4].copy_from_slice(&quantize_pos(self.dropship_pos[1]).to_le_bytes());
            dst[off + 4..off + 6].copy_from_slice(&quantize_pos(self.dropship_pos[2]).to_le_bytes());
            dst[off + 6..off + 8].copy_from_slice(&quantize_angle_i16(self.dropship_yaw).to_le_bytes());
            dst[off + 8..off + 10].copy_from_slice(&quantize_angle_i16(self.dropship_pitch).to_le_bytes());
            off += DROPSHIP_BYTES;
        }
        for i in 0..ec {
            self.enemies[i].write(&mut dst[off..off + ENEMY_BYTES]);
            off += ENEMY_BYTES;
        }
        Some(off)
    }

    pub(super) fn read_prefix(src: &[u8]) -> Option<(Self, &[u8])> {
        if src.len() < HEADER_BYTES {
            return None;
        }
        let flags = src[5];
        let dropship_phase = src[30];
        let enemy_count = src[31];
        if dropship_phase > 3 || (enemy_count as usize) > FF_MAX_WIRE_ENEMIES {
            return None;
        }
        let has_ship = dropship_phase != 0;
        let ec = enemy_count as usize;
        let need = HEADER_BYTES + if has_ship { DROPSHIP_BYTES } else { 0 } + ec * ENEMY_BYTES;
        if src.len() < need {
            return None;
        }
        let mut player_scores = [0u32; FF_MAX_PLAYERS];
        for i in 0..FF_MAX_PLAYERS {
            let off = 14 + i * 4;
            player_scores[i] = u32::from_le_bytes([src[off], src[off + 1], src[off + 2], src[off + 3]]);
        }
        let mut off = HEADER_BYTES;
        let (dropship_pos, dropship_yaw, dropship_pitch) = if has_ship {
            let p = [
                dequantize_pos(i16::from_le_bytes([src[off], src[off + 1]])),
                dequantize_pos(i16::from_le_bytes([src[off + 2], src[off + 3]])),
                dequantize_pos(i16::from_le_bytes([src[off + 4], src[off + 5]])),
            ];
            let yaw = dequantize_angle_i16(i16::from_le_bytes([src[off + 6], src[off + 7]]));
            let pitch = dequantize_angle_i16(i16::from_le_bytes([src[off + 8], src[off + 9]]));
            off += DROPSHIP_BYTES;
            (p, yaw, pitch)
        } else {
            ([0.0; 3], 0.0, 0.0)
        };
        let mut enemies = [WireFirefightEnemy::EMPTY; FF_MAX_WIRE_ENEMIES];
        for i in 0..ec {
            enemies[i] = WireFirefightEnemy::read(&src[off..off + ENEMY_BYTES])?;
            off += ENEMY_BYTES;
        }
        let ff = Self {
            set: src[0],
            round: src[1],
            wave: src[2],
            lives: src[3],
            skulls: src[4],
            bonus_round: (flags & 1) != 0,
            game_over: (flags & 2) != 0,
            banner_kind: (flags >> 3) & 0x1F,
            banner_ticks: src[6],
            intermission_ticks: src[7],
            total_waves_cleared: u16::from_le_bytes([src[8], src[9]]),
            team_score: u32::from_le_bytes([src[10], src[11], src[12], src[13]]),
            player_scores,
            dropship_phase,
            dropship_pos,
            dropship_yaw,
            dropship_pitch,
            enemy_count,
            enemies,
        };
        ff.valid().then_some((ff, &src[off..]))
    }
}
