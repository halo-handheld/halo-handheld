//! Compact authoritative objective state for CTF & King of the Hill in `Body::ArenaSnapshot`.
//! Uses 1 byte in Slayer (`None`), 10 bytes in King of the Hill, and 19 bytes in Capture the Flag
//! (`MAX_BYTES = 20`) — keeping worst-case 6-player `ArenaSnapshot` strictly <= 1,200 B MTU.
use super::firefight::WireFirefight;
use super::MAX_PLAYERS;

pub const MAX_BYTES: usize = 20;

pub const FLAG_AT_BASE: u8 = 0;
pub const FLAG_CARRIED: u8 = 1;
pub const FLAG_DROPPED: u8 = 2;

pub const HILL_NEUTRAL: i8 = -1;
pub const HILL_CONTESTED: i8 = -2;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct WireFlag {
    /// `FLAG_AT_BASE` (0), `FLAG_CARRIED` (1), or `FLAG_DROPPED` (2).
    pub state: u8,
    /// Seat index (`0..MAX_PLAYERS`) if carried; remaining reset seconds (`0..=30`) if dropped; `0` at base.
    pub carrier_or_reset: u8,
    /// Quantized world position (1/16 wu resolution, exact range ±2047 wu).
    pub pos: [f32; 3],
}

impl WireFlag {
    pub fn valid(self) -> bool {
        if !self.pos.into_iter().all(|v| v.is_finite() && v.abs() <= 2000.0) {
            return false;
        }
        match self.state {
            FLAG_AT_BASE => self.carrier_or_reset == 0,
            FLAG_CARRIED => (self.carrier_or_reset as usize) < MAX_PLAYERS,
            FLAG_DROPPED => self.carrier_or_reset <= 60,
            _ => false,
        }
    }

    fn quantize(v: f32) -> i16 {
        let s = (v * 16.0).clamp(-32767.0, 32767.0);
        (s + if s < 0.0 { -0.5 } else { 0.5 }) as i16
    }

    fn dequantize(q: i16) -> f32 {
        (q as f32) / 16.0
    }

    fn write(self, dst: &mut [u8]) {
        dst[0] = self.state;
        dst[1] = self.carrier_or_reset;
        dst[2..4].copy_from_slice(&Self::quantize(self.pos[0]).to_le_bytes());
        dst[4..6].copy_from_slice(&Self::quantize(self.pos[1]).to_le_bytes());
        dst[6..8].copy_from_slice(&Self::quantize(self.pos[2]).to_le_bytes());
    }

    fn read(src: &[u8]) -> Option<Self> {
        let f = Self {
            state: src[0],
            carrier_or_reset: src[1],
            pos: [
                Self::dequantize(i16::from_le_bytes([src[2], src[3]])),
                Self::dequantize(i16::from_le_bytes([src[4], src[5]])),
                Self::dequantize(i16::from_le_bytes([src[6], src[7]])),
            ],
        };
        f.valid().then_some(f)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum ObjectiveState {
    #[default]
    None,
    Ctf {
        /// `[red_captures, blue_captures]`
        scores: [u8; 2],
        /// `[red_flag, blue_flag]`
        flags: [WireFlag; 2],
    },
    Koth {
        /// Active retail hill index (`0..16`).
        hill_index: u8,
        /// Remaining seconds until next hill rotation (`0..=60`).
        move_secs: u8,
        /// `HILL_NEUTRAL` (-1), `HILL_CONTESTED` (-2), or controlling seat index (`0..MAX_PLAYERS`).
        owner: i8,
        /// Per-seat accumulated hill control seconds (`0..=255`).
        scores: [u8; MAX_PLAYERS],
    },
    Oddball {
        /// Skull state (`FLAG_AT_BASE` = freshly spawned, `FLAG_CARRIED`, `FLAG_DROPPED`).
        ball: WireFlag,
        /// Per-seat accumulated skull carry seconds (`0..=255`).
        scores: [u8; MAX_PLAYERS],
    },
    /// 4-player Co-op Firefight state (wave/round/lives/per-player scores + Spirit Dropship + <=12 Covenant).
    Firefight(WireFirefight),
}

impl ObjectiveState {
    pub fn valid(self) -> bool {
        match self {
            Self::None => true,
            Self::Ctf { flags, .. } => flags[0].valid() && flags[1].valid(),
            Self::Koth { hill_index, move_secs, owner, .. } => {
                hill_index < 16
                    && move_secs <= 120
                    && (owner == HILL_NEUTRAL
                        || owner == HILL_CONTESTED
                        || (owner >= 0 && (owner as usize) < MAX_PLAYERS))
            }
            Self::Oddball { ball, .. } => ball.valid(),
            Self::Firefight(ff) => ff.valid(),
        }
    }

    pub(super) fn write(self, dst: &mut [u8]) -> Option<usize> {
        if !self.valid() {
            return None;
        }
        match self {
            Self::None => {
                if dst.is_empty() { return None; }
                dst[0] = 0;
                Some(1)
            }
            Self::Ctf { scores, flags } => {
                if dst.len() < 19 { return None; }
                dst[0] = 1;
                dst[1] = scores[0];
                dst[2] = scores[1];
                flags[0].write(&mut dst[3..11]);
                flags[1].write(&mut dst[11..19]);
                Some(19)
            }
            Self::Koth { hill_index, move_secs, owner, scores } => {
                let len = 4 + MAX_PLAYERS;
                if dst.len() < len { return None; }
                dst[0] = 2;
                dst[1] = hill_index;
                dst[2] = move_secs;
                dst[3] = owner as u8;
                dst[4..len].copy_from_slice(&scores);
                Some(len)
            }
            Self::Oddball { ball, scores } => {
                let len = 9 + MAX_PLAYERS;
                if dst.len() < len { return None; }
                dst[0] = 3;
                ball.write(&mut dst[1..9]);
                dst[9..len].copy_from_slice(&scores);
                Some(len)
            }
            Self::Firefight(ff) => {
                if dst.is_empty() { return None; }
                dst[0] = 4;
                let n = ff.write(&mut dst[1..])?;
                Some(1 + n)
            }
        }
    }

    pub(super) fn read_prefix(src: &[u8]) -> Option<(Self, &[u8])> {
        let &tag = src.first()?;
        match tag {
            0 => Some((Self::None, &src[1..])),
            1 => {
                if src.len() < 19 { return None; }
                let st = Self::Ctf {
                    scores: [src[1], src[2]],
                    flags: [WireFlag::read(&src[3..11])?, WireFlag::read(&src[11..19])?],
                };
                st.valid().then_some((st, &src[19..]))
            }
            2 => {
                let len = 4 + MAX_PLAYERS;
                if src.len() < len { return None; }
                let mut scores = [0u8; MAX_PLAYERS];
                scores.copy_from_slice(&src[4..len]);
                let st = Self::Koth {
                    hill_index: src[1],
                    move_secs: src[2],
                    owner: src[3] as i8,
                    scores,
                };
                st.valid().then_some((st, &src[len..]))
            }
            3 => {
                let len = 9 + MAX_PLAYERS;
                if src.len() < len { return None; }
                let ball = WireFlag::read(&src[1..9])?;
                let mut scores = [0u8; MAX_PLAYERS];
                scores.copy_from_slice(&src[9..len]);
                let st = Self::Oddball { ball, scores };
                st.valid().then_some((st, &src[len..]))
            }
            4 => {
                let (ff, rest) = WireFirefight::read_prefix(&src[1..])?;
                Some((Self::Firefight(ff), rest))
            }
            _ => None,
        }
    }
}
