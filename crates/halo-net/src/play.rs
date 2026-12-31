//! Duel channel. Each round has one host-selected start tick.
//! Input and snapshot ticks double as sequence numbers. Addresses and clocks
//! never cross this boundary. Integers and finite binary32 values are LE.
use crate::lobby::{
    protocol::newer, ChatText, LoadFailure, LoadTicket, LobbyChat, Seat, LOBBY_CHAT_MAX_LEN,
    MAX_ARENA_PLAYERS,
};
use pack_format::campaign::MpMode;

const MAGIC: &[u8; 4] = b"HPGM";
const VERSION: u8 = 1;
const HEADER: usize = 32;
pub const MAX_PLAYERS: usize = MAX_ARENA_PLAYERS;
pub mod effects;
use effects::Effects;
pub mod pickups;
pub mod projectiles;
pub mod vehicles;
pub mod objective;
pub mod firefight;
use projectiles::{ArenaProjectiles, Projectiles};
use pickups::{PickupView, Pickups};
use vehicles::ArenaVehicles;
use objective::ObjectiveState;
const PLAYER: usize = 89;
pub const REMOTE_PLAYER_BYTES: usize = 48;
const BASE: usize = 5 + 2 * PLAYER;
const ARENA_EVENT_OFF: usize = 8 + MAX_PLAYERS * 2;
const ARENA_HEADER: usize = ARENA_EVENT_OFF + 4;
const ARENA_COUNTDOWN_LEN: usize = 4 + MAX_PLAYERS;
const ARENA_RESULT_ACK_LEN: usize = 2 + MAX_PLAYERS * 4;
pub const MAX_BYTES: usize = 1344;
const _: () = assert!(HEADER + BASE + pickups::MAX_BYTES + projectiles::MAX_BYTES + 15 <= MAX_BYTES);
const _: () = assert!(
    HEADER
        + ARENA_HEADER
        + PLAYER
        + (MAX_PLAYERS - 1) * REMOTE_PLAYER_BYTES
        + pickups::MAX_BYTES
        + projectiles::ARENA_MAX_BYTES
        + vehicles::MAX_BYTES
        + objective::MAX_BYTES
        + 16
        <= MAX_BYTES
);
const _: () = assert!(MAX_BYTES <= crate::transport::RECEIVE_CAP);

/// Compact live HUD event broadcast in `Body::ArenaSnapshot`.
pub const ARENA_EVENT_NONE: u8 = 0;
pub const ARENA_EVENT_LEFT: u8 = 1;
pub const ARENA_EVENT_JOINED: u8 = 2;
pub const ARENA_EVENT_LEFT_BOT: u8 = 3;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ArenaEvent {
    pub seq: u8,
    pub kind: u8,
    pub seat: u8,
}

impl ArenaEvent {
    pub fn valid(self) -> bool {
        self.kind <= ARENA_EVENT_LEFT_BOT
            && (self.kind == ARENA_EVENT_NONE || (self.seat as usize) < MAX_PLAYERS)
    }
}
pub const COUNTDOWN_TICKS: u32 = 90;
pub const BEACON_INTERVAL: u32 = 6;
pub const BEACONS: usize = (COUNTDOWN_TICKS / BEACON_INTERVAL) as usize;
const _: () = assert!(COUNTDOWN_TICKS % BEACON_INTERVAL == 0 && BEACONS <= 16);

/// Dedicated sessions use the low ten bits of the opaque countdown ID
/// for two validated Slayer row numbers, always [opponent, local].
pub fn dedicated_start(nonce: u32, rows: [usize; 2]) -> Option<u32> {
    if rows[0] >= 32 || rows[1] >= 32 || rows[0] == rows[1] { return None; }
    Some((nonce << 10) | (rows[0] as u32) << 5 | rows[1] as u32)
}

pub fn dedicated_rows(start: u32) -> [usize; 2] {
    [((start >> 5) & 31) as usize, (start & 31) as usize]
}

/// Quantized after mapping local controls. Jump, melee and change_weapon are one-tick edges.
/// Fire is sampled every tick. A missing sample can only repeat crouch and axes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Movement {
    pub forward: i8,
    pub right: i8,
    pub yaw: i8,
    pub pitch: i8,
    pub jump: bool,
    pub crouch: bool,
    pub melee: bool,
    pub change_weapon: bool,
    pub fire: bool,
    pub reload: bool,
    pub use_action: bool,
    pub throw_grenade: bool,
    pub change_grenade: bool,
    /// Player look sensitivity `1..=10` (`0` = default `1.0x`), packed into top 4 bits of `flags`.
    pub sensitivity: u8,
}

impl Movement {
    /// Never replay an edge when substituting a missing continuous sample.
    pub fn held(self) -> Self {
        Self {
            jump: false, melee: false, change_weapon: false, fire: false, reload: false,
            use_action: false, throw_grenade: false, change_grenade: false, ..self
        }
    }
}

/// Stable pack subtype and counts. Asset indices are local to each pack
/// and never sent by a peer.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct InventorySlot {
    pub kind: u8,
    pub magazine: u16,
    pub reserve: u16,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Inventory {
    pub active: u8,
    pub slots: [InventorySlot; 2],
}

fn valid_kind(kind: u8) -> bool {
    use pack_format::prop_pack::*;
    matches!(kind, WEAP_SUB_AR | WEAP_SUB_PISTOL | WEAP_SUB_PLASMA_RIFLE | WEAP_SUB_PLASMA_PISTOL
        | WEAP_SUB_SNIPER | WEAP_SUB_NEEDLER | WEAP_SUB_ROCKET | WEAP_SUB_SHOTGUN)
}

impl InventorySlot {
    fn write(self, dst: &mut [u8]) {
        dst[0] = self.kind;
        dst[1..3].copy_from_slice(&self.magazine.to_le_bytes());
        dst[3..5].copy_from_slice(&self.reserve.to_le_bytes());
    }

    fn read(src: &[u8]) -> Self {
        Self { kind: src[0], magazine: u16::from_le_bytes([src[1], src[2]]),
               reserve: u16::from_le_bytes([src[3], src[4]]) }
    }
}

impl Inventory {
    pub fn valid(&self) -> bool {
        self.active < 2 && self.slots.iter().all(|slot| valid_kind(slot.kind))
    }

    fn write(self, dst: &mut [u8]) {
        dst[0] = self.active;
        for (bytes, slot) in dst[1..].chunks_exact_mut(5).zip(self.slots) {
            slot.write(bytes);
        }
    }

    fn read(src: &[u8]) -> Option<Self> {
        let mut items = Self { active: src[0], ..Self::default() };
        for (slot, bytes) in items.slots.iter_mut().zip(src[1..].chunks_exact(5)) {
            *slot = InventorySlot::read(bytes);
        }
        items.valid().then_some(items)
    }
}

/// Optional 4-bit kill-style flags packed into the high nibble of `Shots::last_kind`
/// (`last_kind & 0x0F` holds the weapon subtype `0..=7`).
pub const KILL_FLAG_HEADSHOT: u8 = 0x10;
pub const KILL_FLAG_STICKY: u8 = 0x20;
pub const KILL_FLAG_BACKSMACK: u8 = 0x40;
pub const KILL_FLAG_SPLATTER: u8 = 0x80;

/// Wrapping per-seat totals. A fresh snapshot can report a hit even when
/// another shot missed or the active item changed before the next send.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Shots {
    pub fired: u16,
    pub hits: u16,
    pub last_kind: u8,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Player {
    pub position: [f32; 3],
    pub velocity: [f32; 3],
    pub yaw: f32,
    pub pitch: f32,
    pub health: f32,
    pub shield: f32,
    pub grounded: bool,
    pub ladder: bool,
    pub crouching: bool,
    pub coyote: u8,
    pub jump_buffer: u8,
    pub respawn: Option<u16>,
    pub deaths: u16,
    pub kills: u16,
    pub shield_delay: u16,
    pub death_ticks: u16,
    pub next_start: u8,
    pub melee_cooldown: u8,
    pub anim_clip: u8,
    pub anim_phase: f32,
    pub inventory: Inventory,
    pub pickup: PickupView,
    pub shots: Shots,
    pub assisted: bool,
    pub fire_cooldown: u8,
    pub reload_timer: u8,
    pub fire_anim_ticks: u8,
    pub hit_flash_ticks: u8,
    pub shield_depleted_ticks: u8,
    pub selected_grenade: u8,
    pub grenade_cd: u8,
    pub throw_anim_ticks: u8,
    pub camo_active: bool,
}

/// Compact 48-byte snapshot for a remote player in a 2..=6 player dedicated arena match.
/// Position stays exact `f32` for crisp hit-capsule/interpolation alignment while orientation,
/// velocity, health, shield, and timers are packed cleanly with strict wire validation.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct RemotePlayer {
    pub position: [f32; 3],
    pub velocity: [f32; 3],
    pub yaw: f32,
    pub pitch: f32,
    pub health: f32,
    pub shield: f32,
    pub grounded: bool,
    pub ladder: bool,
    pub crouching: bool,
    pub respawn: Option<u16>,
    pub deaths: u16,
    pub kills: u16,
    pub death_ticks: u16,
    pub melee_cooldown: u8,
    pub anim_clip: u8,
    pub anim_phase: f32,
    pub active_weapon_slot: u8,
    pub active_weapon_kind: u8,
    pub shots: Shots,
    pub reload_timer: u8,
    pub fire_anim_ticks: u8,
    pub hit_flash_ticks: u8,
    pub shield_depleted_ticks: u8,
    pub throw_anim_ticks: u8,
    pub camo_active: bool,
}

impl RemotePlayer {
    pub fn from_player(p: Player) -> Self {
        let slot = (p.inventory.active as usize).min(1);
        Self {
            position: p.position,
            velocity: p.velocity,
            yaw: p.yaw,
            pitch: p.pitch,
            health: p.health,
            shield: p.shield,
            grounded: p.grounded,
            ladder: p.ladder,
            crouching: p.crouching,
            respawn: p.respawn,
            deaths: p.deaths,
            kills: p.kills,
            death_ticks: p.death_ticks,
            melee_cooldown: p.melee_cooldown,
            anim_clip: p.anim_clip,
            anim_phase: p.anim_phase,
            active_weapon_slot: slot as u8,
            active_weapon_kind: p.inventory.slots[slot].kind,
            shots: p.shots,
            reload_timer: p.reload_timer,
            fire_anim_ticks: p.fire_anim_ticks,
            hit_flash_ticks: p.hit_flash_ticks,
            shield_depleted_ticks: p.shield_depleted_ticks,
            throw_anim_ticks: p.throw_anim_ticks,
            camo_active: p.camo_active,
        }
    }

    pub fn to_player(self) -> Player {
        let mut inv = Inventory::default();
        inv.active = self.active_weapon_slot & 1;
        inv.slots[0].kind = pack_format::prop_pack::WEAP_SUB_AR;
        inv.slots[1].kind = pack_format::prop_pack::WEAP_SUB_PISTOL;
        inv.slots[inv.active as usize].kind = self.active_weapon_kind;
        Player {
            position: self.position,
            velocity: self.velocity,
            yaw: self.yaw,
            pitch: self.pitch,
            health: self.health,
            shield: self.shield,
            grounded: self.grounded,
            ladder: self.ladder,
            crouching: self.crouching,
            respawn: self.respawn,
            deaths: self.deaths,
            kills: self.kills,
            death_ticks: self.death_ticks,
            melee_cooldown: self.melee_cooldown,
            anim_clip: self.anim_clip,
            anim_phase: self.anim_phase,
            inventory: inv,
            shots: self.shots,
            reload_timer: self.reload_timer,
            fire_anim_ticks: self.fire_anim_ticks,
            hit_flash_ticks: self.hit_flash_ticks,
            shield_depleted_ticks: self.shield_depleted_ticks,
            throw_anim_ticks: self.throw_anim_ticks,
            camo_active: self.camo_active,
            ..Player::default()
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

    fn write(self, dst: &mut [u8]) {
        use core::f32::consts::PI;
        for (out, v) in dst[..12].chunks_exact_mut(4).zip(self.position) {
            out.copy_from_slice(&v.to_le_bytes());
        }
        for (out, v) in dst[12..18].chunks_exact_mut(2).zip(self.velocity) {
            let q = (v * 64.0).clamp(-32767.0, 32767.0) as i16;
            out.copy_from_slice(&q.to_le_bytes());
        }
        let yaw_q = (Self::wrap_pi(self.yaw) * (32767.0 / PI)).clamp(-32767.0, 32767.0) as i16;
        let pitch_q = (self.pitch * 16384.0).clamp(-22610.0, 22610.0) as i16;
        let health_q = if self.health <= 0.0 {
            0u16
        } else {
            ((self.health * 32.0).clamp(1.0, 32768.0)) as u16
        };
        let shield_q = if self.shield <= 0.0 {
            0u16
        } else {
            ((self.shield * 32.0).clamp(1.0, 32768.0)) as u16
        };
        dst[18..20].copy_from_slice(&yaw_q.to_le_bytes());
        dst[20..22].copy_from_slice(&pitch_q.to_le_bytes());
        dst[22..24].copy_from_slice(&health_q.to_le_bytes());
        dst[24..26].copy_from_slice(&shield_q.to_le_bytes());
        dst[26] = self.grounded as u8
            | ((self.ladder as u8) << 1)
            | ((self.crouching as u8) << 2)
            | ((self.active_weapon_slot & 1) << 3)
            | ((self.camo_active as u8) << 4)
            | (((self.melee_cooldown >> 5) & 1) << 5);
        dst[27] = self.active_weapon_kind;
        dst[28..30].copy_from_slice(&self.kills.to_le_bytes());
        dst[30..32].copy_from_slice(&self.deaths.to_le_bytes());
        dst[32] = self.respawn.map_or(u8::MAX, |r| r.min(90) as u8);
        dst[33..35].copy_from_slice(&self.death_ticks.to_le_bytes());
        dst[35] = self.anim_clip;
        let phase_q = (self.anim_phase * 32.0).clamp(0.0, 32000.0) as u16;
        dst[36..38].copy_from_slice(&phase_q.to_le_bytes());
        dst[38..40].copy_from_slice(&self.shots.fired.to_le_bytes());
        dst[40..42].copy_from_slice(&self.shots.hits.to_le_bytes());
        dst[42] = self.shots.last_kind;
        dst[43] = self.fire_anim_ticks;
        dst[44] = self.hit_flash_ticks;
        dst[45] = self.shield_depleted_ticks;
        let packed: u16 = (self.melee_cooldown as u16 & 31)
            | (((self.throw_anim_ticks as u16) & 15) << 5)
            | (((self.reload_timer as u16) & 127) << 9);
        dst[46..48].copy_from_slice(&packed.to_le_bytes());
    }

    fn read(src: &[u8], active: bool) -> Option<Self> {
        use core::f32::consts::PI;
        if src.len() < REMOTE_PLAYER_BYTES {
            return None;
        }
        let float = |i| f32::from_bits(word(src, i));
        let u16_at = |i: usize| u16::from_le_bytes([src[i], src[i + 1]]);
        let i16_at = |i: usize| i16::from_le_bytes([src[i], src[i + 1]]);
        if src[26] & !63 != 0 {
            return None;
        }
        let respawn = match src[32] {
            u8::MAX => None,
            v @ 0..=90 => Some(v as u16),
            _ => return None,
        };
        let packed = u16_at(46);
        let p = Self {
            position: [float(0), float(4), float(8)],
            velocity: [
                i16_at(12) as f32 / 64.0,
                i16_at(14) as f32 / 64.0,
                i16_at(16) as f32 / 64.0,
            ],
            yaw: (i16_at(18) as f32) * (PI / 32767.0),
            pitch: (i16_at(20) as f32) / 16384.0,
            health: (u16_at(22) as f32) / 32.0,
            shield: (u16_at(24) as f32) / 32.0,
            grounded: src[26] & 1 != 0,
            ladder: src[26] & 2 != 0,
            crouching: src[26] & 4 != 0,
            active_weapon_slot: (src[26] >> 3) & 1,
            active_weapon_kind: src[27],
            kills: u16_at(28),
            deaths: u16_at(30),
            respawn,
            death_ticks: u16_at(33),
            anim_clip: src[35],
            anim_phase: (u16_at(36) as f32) / 32.0,
            shots: Shots {
                fired: u16_at(38),
                hits: u16_at(40),
                last_kind: src[42],
            },
            fire_anim_ticks: src[43],
            hit_flash_ticks: src[44],
            shield_depleted_ticks: src[45],
            melee_cooldown: ((packed & 31) as u8) | (src[26] & 0x20),
            throw_anim_ticks: ((packed >> 5) & 15) as u8,
            reload_timer: ((packed >> 9) & 127) as u8,
            camo_active: src[26] & 16 != 0,
        };
        let life_ok = if active {
            (p.health == 0.0) == p.respawn.is_some()
        } else {
            p.health == 0.0 && p.respawn.is_none()
        };
        if !valid_kind(p.active_weapon_kind)
            || !valid_kind(p.shots.last_kind & 0x0F)
            || p.melee_cooldown > 45
            || p.throw_anim_ticks > 15
            || p.reload_timer > 125
            || p.fire_anim_ticks > 14
            || p.hit_flash_ticks > 22
            || p.shield_depleted_ticks > 52
            || p.anim_clip > pack_format::ANIM_CLIP_AIRBORNE_DEAD
            || !(0.0..=1000.0).contains(&p.anim_phase)
            || !p.position.iter().all(|v| v.is_finite() && v.abs() <= 65536.0)
            || !(-1.38..=1.38).contains(&p.pitch)
            || !(0.0..=1024.0).contains(&p.health)
            || !(0.0..=1024.0).contains(&p.shield)
            || !life_ok
        {
            return None;
        }
        Some(p)
    }
}

/// Immutable totals from the winning dedicated arena snapshot (2..=6 players).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ArenaRoundResult {
    pub round: u32,
    pub tick: u32,
    pub player_count: u8,
    /// FFA: winning seat `0..player_count`; Team Slayer: winning team (`0` = Red, `1` = Blue).
    pub winner: u8,
    pub kills: [u16; MAX_PLAYERS],
    pub deaths: [u16; MAX_PLAYERS],
}

impl ArenaRoundResult {
    pub fn from_totals(
        ticket: LoadTicket,
        tick: u32,
        player_count: u8,
        team_mask: u8,
        kills: [u16; MAX_PLAYERS],
        deaths: [u16; MAX_PLAYERS],
    ) -> Option<Self> {
        if !(2..=MAX_PLAYERS as u8).contains(&player_count) {
            return None;
        }
        let n = player_count as usize;
        if kills[n..].iter().any(|&v| v != 0) || deaths[n..].iter().any(|&v| v != 0) {
            return None;
        }
        let total_kills: u32 = kills[..n].iter().map(|&v| v as u32).sum();
        let total_deaths: u32 = deaths[..n].iter().map(|&v| v as u32).sum();
        if total_deaths < total_kills {
            return None;
        }
        let limit = ticket.rules.score_limit;
        let winner = if ticket.rules.mode == MpMode::TeamSlayer {
            let mut red = 0u32;
            let mut blue = 0u32;
            for i in 0..n {
                if (team_mask & (1 << i)) != 0 {
                    blue += kills[i] as u32;
                } else {
                    red += kills[i] as u32;
                }
            }
            if red >= limit as u32 && red > blue {
                0
            } else if blue >= limit as u32 && blue > red {
                1
            } else {
                return None;
            }
        } else {
            let mut best_seat = None;
            let mut best_kills = 0u16;
            let mut tie = false;
            for (i, &k) in kills[..n].iter().enumerate() {
                if k >= limit {
                    if best_seat.is_none() || k > best_kills {
                        best_seat = Some(i as u8);
                        best_kills = k;
                        tie = false;
                    } else if k == best_kills {
                        tie = true;
                    }
                }
            }
            if tie {
                return None;
            }
            best_seat?
        };
        Some(Self {
            round: ticket.round,
            tick,
            player_count,
            winner,
            kills,
            deaths,
        })
    }

    /// Construct a validated round result for objective modes (CTF / King of the Hill) where
    /// the authoritative winner is determined by flag captures or hill seconds rather than kills.
    pub fn from_objective(
        ticket: LoadTicket,
        tick: u32,
        player_count: u8,
        winner: u8,
        kills: [u16; MAX_PLAYERS],
        deaths: [u16; MAX_PLAYERS],
    ) -> Option<Self> {
        if !(2..=MAX_PLAYERS as u8).contains(&player_count) {
            return None;
        }
        let n = player_count as usize;
        if kills[n..].iter().any(|&v| v != 0) || deaths[n..].iter().any(|&v| v != 0) {
            return None;
        }
        let valid_winner = if ticket.rules.mode.is_team() {
            winner <= 1
        } else {
            winner < player_count
        };
        if !valid_winner {
            return None;
        }
        Some(Self {
            round: ticket.round,
            tick,
            player_count,
            winner,
            kills,
            deaths,
        })
    }
}

/// Immutable totals from the winning snapshot. These values never represent
/// increments. Winner is derived from the agreed score limit, never a vote.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RoundResult {
    pub round: u32,
    pub tick: u32,
    pub winner: Seat,
    pub kills: [u16; 2],
    pub deaths: [u16; 2],
}

impl RoundResult {
    pub fn from_totals(ticket: LoadTicket, tick: u32, kills: [u16; 2], deaths: [u16; 2]) -> Option<Self> {
        let limit = ticket.rules.score_limit;
        let winner = match kills {
            [a, b] if a == limit && b < limit => Seat::Host,
            [a, b] if b == limit && a < limit => Seat::Guest,
            _ => return None,
        };
        if deaths[1] < kills[0] || deaths[0] < kills[1] { return None; }
        Some(Self { round: ticket.round, tick, winner, kills, deaths })
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Body {
    Countdown,
    Ack,
    /// Optional dedicated-server echo of a countdown Ack. Same tick and start.
    Pong,
    /// Newest sample first, followed by up to two previous ticks.
    Input { count: u8, samples: [Movement; 3] },
    /// World state at the start of tick N, after applying inputs through N-1.
    Snapshot {
        accepted: Option<u32>, players: [Player; 2], pickups: Pickups,
        projectiles: Projectiles, effects: Effects,
    },
    ResultAck { kills: [u16; 2], deaths: [u16; 2] },
    /// Dedicated 2..=6 player arena countdown beacon with full validated Slayer start rows.
    ArenaCountdown {
        local_seat: u8,
        player_count: u8,
        active_mask: u8,
        team_mask: u8,
        starts: [u8; MAX_PLAYERS],
    },
    /// Dedicated 2..=6 player arena snapshot: bit-exact `Player` for `local_seat`
    /// plus compact `RemotePlayer` entries for every other seat `0..player_count`.
    ArenaSnapshot {
        accepted: Option<u32>,
        local_seat: u8,
        player_count: u8,
        active_mask: u8,
        team_mask: u8,
        bot_mask: u8,
        pings: [u16; MAX_PLAYERS],
        event: ArenaEvent,
        local: Player,
        remotes: [Option<RemotePlayer>; MAX_PLAYERS],
        pickups: Pickups,
        projectiles: ArenaProjectiles,
        vehicles: ArenaVehicles,
        objective: ObjectiveState,
        effects: Effects,
    },
    /// Dedicated 2..=6 player final scoreboard echo from client to server.
    ArenaResultAck {
        player_count: u8,
        winner: u8,
        kills: [u16; MAX_PLAYERS],
        deaths: [u16; MAX_PLAYERS],
    },
    /// 1 Hz live RTT probe from server to client (`tick` carries opaque server timestamp).
    /// Client replies with `Body::PingEcho` carrying the exact same `tick`.
    Ping,
    /// Client reply to `Body::Ping` carrying the echoed server timestamp in `tick`.
    PingEcho,
    /// Warmup -> Live transition (server to client, kind 12, 5 B payload). `epoch` is a
    /// monotonically increasing reset generation; `live_start_tick` is the server tick the
    /// fresh Live round starts on. Re-sent every `BEACON_INTERVAL` for ~1 s until the seat
    /// echoes (`PingEcho`/`Input`) or the normal ArenaCountdown flow replaces it.
    PhaseReset { epoch: u8, live_start_tick: u32 },
    /// Client -> server in-game chat line (kind 13, 37 B payload: len + 36 text bytes).
    ChatSend(ChatText),
    /// Server -> client broadcast chat line (kind 14, 55 B payload, same layout as `LobbyChat`
    /// without the lobby header: seq u32, sender_len, sender[12], color, text_len, text[36]).
    Chat(LobbyChat),
}

/// Wire size of `Body::ChatSend` (`ChatText`: length byte + 36 text bytes).
pub const CHAT_SEND_BYTES: usize = 1 + LOBBY_CHAT_MAX_LEN;
/// Wire size of `Body::Chat` (`LobbyChat`).
pub const CHAT_BYTES: usize = 4 + 1 + 12 + 1 + 1 + LOBBY_CHAT_MAX_LEN;
/// Wire size of `Body::PhaseReset`.
pub const PHASE_RESET_BYTES: usize = 5;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Packet {
    pub start: u32,
    pub tick: u32,
    pub body: Body,
}

/// Called only for the currently confirmed pair. The application drives one
/// fixed update at 30 Hz and supplies controls after local device mapping.
pub trait Driver {
    fn ticket(&self) -> LoadTicket;
    fn confirmed_result(&self) -> Option<RoundResult> { None }
    fn receive(&mut self, now: u32, packet: Packet);
    fn step(&mut self, now: u32, local: Movement) -> Result<Option<Packet>, LoadFailure>;
}

fn word(bytes: &[u8], i: usize) -> u32 {
    u32::from_le_bytes(bytes[i..i+4].try_into().unwrap())
}

impl Player {
    pub fn valid_equipment(&self) -> bool {
        self.inventory.valid() && self.pickup.valid() && valid_kind(self.shots.last_kind & 0x0F)
            && self.fire_cooldown <= 32 && self.reload_timer <= 125 && self.fire_anim_ticks <= 14
            && self.hit_flash_ticks <= 22 && self.shield_depleted_ticks <= 52
    }

    fn write(self, dst: &mut [u8]) {
        let [x, y, z] = self.position;
        let [a, b, c] = self.velocity;
        for (out, value) in dst[..40].chunks_exact_mut(4)
            .zip([x, y, z, a, b, c, self.yaw, self.pitch, self.health, self.shield]) {
            out.copy_from_slice(&value.to_le_bytes());
        }
        dst[40] = self.grounded as u8
            | (self.ladder as u8) << 1
            | (self.crouching as u8) << 2
            | (self.assisted as u8) << 3
            | ((self.selected_grenade & 1) << 4)
            | ((self.camo_active as u8) << 5);
        dst[41] = (self.coyote & 7) | ((self.grenade_cd & 31) << 3);
        dst[42] = (self.jump_buffer & 7) | ((self.throw_anim_ticks & 15) << 3);
        dst[43] = self.next_start;
        for (out, value) in dst[44..54].chunks_exact_mut(2).zip([
            self.respawn.unwrap_or(u16::MAX), self.deaths, self.kills, self.shield_delay, self.death_ticks,
        ]) {
            out.copy_from_slice(&value.to_le_bytes());
        }
        dst[54] = self.melee_cooldown;
        dst[55] = self.anim_clip;
        dst[56..60].copy_from_slice(&self.anim_phase.to_le_bytes());
        self.inventory.write(&mut dst[60..71]);
        dst[71..73].copy_from_slice(&self.shots.fired.to_le_bytes());
        dst[73..75].copy_from_slice(&self.shots.hits.to_le_bytes());
        dst[75..81].copy_from_slice(&[self.shots.last_kind, self.fire_cooldown, self.reload_timer,
            self.fire_anim_ticks, self.hit_flash_ticks, self.shield_depleted_ticks]);
        self.pickup.write(&mut dst[81..89]);
    }

    fn read(src: &[u8]) -> Option<Self> {
        let float = |i| f32::from_bits(word(src, i));
        let short = |i: usize| u16::from_le_bytes([src[i], src[i+1]]);
        let p = Self {
            position: [float(0), float(4), float(8)],
            velocity: [float(12), float(16), float(20)],
            yaw: float(24), pitch: float(28), health: float(32), shield: float(36),
            grounded: src[40] & 1 != 0, ladder: src[40] & 2 != 0, crouching: src[40] & 4 != 0,
            coyote: src[41] & 7, jump_buffer: src[42] & 7, next_start: src[43],
            respawn: (short(44) != u16::MAX).then_some(short(44)),
            deaths: short(46), kills: short(48), shield_delay: short(50), death_ticks: short(52), melee_cooldown: src[54],
            anim_clip: src[55], anim_phase: float(56),
            inventory: Inventory::read(&src[60..71])?,
            shots: Shots { fired: short(71), hits: short(73), last_kind: src[75] },
            assisted: src[40] & 8 != 0, fire_cooldown: src[76], reload_timer: src[77],
            fire_anim_ticks: src[78], hit_flash_ticks: src[79], shield_depleted_ticks: src[80],
            selected_grenade: (src[40] >> 4) & 1,
            grenade_cd: src[41] >> 3,
            throw_anim_ticks: (src[42] >> 3) & 15,
            camo_active: src[40] & 32 != 0,
            pickup: PickupView::read(&src[81..89]),
        };
        // Keep untrusted floats out of angle reduction and collision grid indexing.
        if src[40] & !63 != 0 || src[42] & 0x80 != 0 || p.melee_cooldown > 45 || p.grenade_cd > 20 || p.throw_anim_ticks > 15
            || !p.valid_equipment()
            || p.anim_clip > pack_format::ANIM_CLIP_AIRBORNE_DEAD || !(0.0..=1000.).contains(&p.anim_phase) || p.coyote > 4 || p.jump_buffer > 4
            || p.next_start as usize > pack_format::slayer::MAX_STARTS
            || !p.position.iter().all(|v| v.is_finite() && v.abs() <= 65536.)
            || !p.velocity.iter().all(|v| v.is_finite() && v.abs() <= 1024.)
            || !p.yaw.is_finite() || p.yaw.abs() > 65536.
            || !(-1.38..=1.38).contains(&p.pitch) || !(0.0..=1024.).contains(&p.health)
            || !(0.0..=1024.).contains(&p.shield) || p.respawn.is_some_and(|v| v > 90)
            || (p.health == 0.) != p.respawn.is_some() {
            return None;
        }
        Some(p)
    }
}

impl Packet {
    pub fn is_game(bytes: &[u8]) -> bool { bytes.starts_with(MAGIC) }

    pub fn encode<'a>(&self, ticket: LoadTicket, out: &'a mut [u8; MAX_BYTES]) -> Option<&'a [u8]> {
        let data = &mut out[HEADER..];
        let (kind, len) = match self.body {
            Body::Countdown => (1, 0),
            Body::Ack => (2, 0),
            Body::Pong => (6, 0),
            Body::ResultAck { kills, deaths } => {
                for (dst, n) in data.chunks_exact_mut(2).zip(kills.into_iter().chain(deaths)) {
                    dst.copy_from_slice(&n.to_le_bytes());
                }
                (5, 8)
            }
            Body::Input { count, samples } => {
                if !(1..=3).contains(&count) { return None; }
                for (dst, s) in data.chunks_exact_mut(6).zip(samples) {
                    if s.sensitivity > 10 { return None; }
                    let flags: u16 = s.jump as u16 | (s.crouch as u16) << 1
                        | (s.melee as u16) << 2 | (s.change_weapon as u16) << 3
                        | (s.fire as u16) << 4 | (s.reload as u16) << 5 | (s.use_action as u16) << 6
                        | (s.throw_grenade as u16) << 7 | (s.change_grenade as u16) << 8
                        | ((s.sensitivity as u16) << 12);
                    let [fl, fh] = flags.to_le_bytes();
                    dst.copy_from_slice(&[s.forward as u8, s.right as u8, s.yaw as u8, s.pitch as u8, fl, fh]);
                }
                (3, 6 * count as usize)
            }
            Body::Snapshot { accepted, players, pickups, projectiles, effects } => {
                data[0] = accepted.is_some() as u8;
                data[1..5].copy_from_slice(&accepted.unwrap_or(0).to_le_bytes());
                for (dst, p) in data[5..BASE].chunks_exact_mut(PLAYER).zip(players) { p.write(dst); }
                let offset = BASE + pickups.write(&mut data[BASE..])?;
                let offset = offset + projectiles.write(&mut data[offset..])?;
                (4, offset + effects.write(&mut data[offset..]))
            }
            Body::ArenaCountdown { local_seat, player_count, active_mask, team_mask, starts } => {
                if !(2..=MAX_PLAYERS as u8).contains(&player_count) || local_seat >= player_count {
                    return None;
                }
                if ((active_mask as u16) >> player_count) != 0
                    || ((team_mask as u16) >> player_count) != 0
                {
                    return None;
                }
                if starts[..player_count as usize].iter().any(|&s| s as usize >= pack_format::slayer::MAX_STARTS) {
                    return None;
                }
                data[0] = local_seat;
                data[1] = player_count;
                data[2] = active_mask;
                data[3] = team_mask;
                data[4..ARENA_COUNTDOWN_LEN].copy_from_slice(&starts);
                (7, ARENA_COUNTDOWN_LEN)
            }
            Body::ArenaSnapshot {
                accepted, local_seat, player_count, active_mask, team_mask, bot_mask,
                pings, event, local, remotes, pickups, projectiles, vehicles, objective, effects,
            } => {
                if !(2..=MAX_PLAYERS as u8).contains(&player_count) || local_seat >= player_count {
                    return None;
                }
                if ((active_mask as u16) >> player_count) != 0
                    || ((team_mask as u16) >> player_count) != 0
                    || ((bot_mask as u16) >> player_count) != 0
                    || !event.valid()
                {
                    return None;
                }
                data[0] = (accepted.is_some() as u8)
                    | ((local_seat & 7) << 1)
                    | ((player_count & 0x0F) << 4);
                data[1] = active_mask;
                data[2] = team_mask;
                data[3] = bot_mask;
                data[4..8].copy_from_slice(&accepted.unwrap_or(0).to_le_bytes());
                for (i, &ms) in pings.iter().enumerate() {
                    let off = 8 + i * 2;
                    data[off..off + 2].copy_from_slice(&ms.to_le_bytes());
                }
                data[ARENA_EVENT_OFF] = event.seq;
                data[ARENA_EVENT_OFF + 1] = event.kind;
                data[ARENA_EVENT_OFF + 2] = event.seat;
                data[ARENA_EVENT_OFF + 3] = 0;
                local.write(&mut data[ARENA_HEADER..ARENA_HEADER + PLAYER]);
                let mut offset = ARENA_HEADER + PLAYER;
                for seat in 0..player_count as usize {
                    if seat == local_seat as usize {
                        continue;
                    }
                    let remote = remotes[seat]?;
                    remote.write(&mut data[offset..offset + REMOTE_PLAYER_BYTES]);
                    offset += REMOTE_PLAYER_BYTES;
                }
                offset += pickups.write(&mut data[offset..])?;
                offset += projectiles.write(&mut data[offset..])?;
                offset += vehicles.write(&mut data[offset..])?;
                offset += objective.write(&mut data[offset..])?;
                if offset + 16 > data.len() {
                    return None;
                }
                (8, offset + effects.write(&mut data[offset..]))
            }
            Body::ArenaResultAck { player_count, winner, kills, deaths } => {
                if !(2..=MAX_PLAYERS as u8).contains(&player_count) || winner >= MAX_PLAYERS as u8 {
                    return None;
                }
                data[0] = player_count;
                data[1] = winner;
                for (i, &k) in kills.iter().enumerate() {
                    let off = 2 + i * 2;
                    data[off..off + 2].copy_from_slice(&k.to_le_bytes());
                }
                for (i, &d) in deaths.iter().enumerate() {
                    let off = 2 + MAX_PLAYERS * 2 + i * 2;
                    data[off..off + 2].copy_from_slice(&d.to_le_bytes());
                }
                (9, 2 + MAX_PLAYERS * 4)
            }
            Body::Ping => (10, 0),
            Body::PingEcho => (11, 0),
            Body::PhaseReset { epoch, live_start_tick } => {
                data[0] = epoch;
                data[1..5].copy_from_slice(&live_start_tick.to_le_bytes());
                (12, PHASE_RESET_BYTES)
            }
            Body::ChatSend(chat) => {
                if !chat.valid() { return None; }
                data[0] = chat.len;
                data[1..CHAT_SEND_BYTES].copy_from_slice(&chat.text);
                (13, CHAT_SEND_BYTES)
            }
            Body::Chat(msg) => {
                if !msg.valid() { return None; }
                data[0..4].copy_from_slice(&msg.seq.to_le_bytes());
                data[4] = msg.sender_len;
                data[5..17].copy_from_slice(&msg.sender);
                data[17] = msg.sender_color;
                data[18] = msg.text.len;
                data[19..CHAT_BYTES].copy_from_slice(&msg.text.text);
                (14, CHAT_BYTES)
            }
        };
        out[..4].copy_from_slice(MAGIC);
        out[4] = VERSION;
        out[5] = kind;
        out[6..8].copy_from_slice(&(len as u16).to_le_bytes());
        for (dst, value) in out[8..HEADER].chunks_exact_mut(4).zip([
            ticket.session, ticket.attempt, ticket.revision, ticket.round, self.start, self.tick,
        ]) { dst.copy_from_slice(&value.to_le_bytes()); }
        Some(&out[..HEADER + len])
    }

    pub fn decode(ticket: LoadTicket, bytes: &[u8]) -> Option<Self> {
        if !(HEADER..=MAX_BYTES).contains(&bytes.len()) || !Self::is_game(bytes) || bytes[4] != VERSION
            || u16::from_le_bytes([bytes[6], bytes[7]]) as usize != bytes.len() - HEADER
            || word(bytes, 8) != ticket.session || word(bytes, 12) != ticket.attempt
            || word(bytes, 16) != ticket.revision || word(bytes, 20) != ticket.round {
            return None;
        }
        let start = word(bytes, 24);
        let tick = word(bytes, 28);
        let data = &bytes[HEADER..];
        let body = match (ticket.seat, bytes[5], data.len()) {
            (Seat::Guest, 1, 0) if tick < COUNTDOWN_TICKS => Body::Countdown,
            (Seat::Guest, 6, 0) if tick < COUNTDOWN_TICKS && tick % BEACON_INTERVAL == 0 => Body::Pong,
            (Seat::Guest, 10, 0) => Body::Ping,
            (Seat::Host, 11, 0) => Body::PingEcho,
            (Seat::Guest, 12, PHASE_RESET_BYTES) => Body::PhaseReset {
                epoch: data[0],
                live_start_tick: word(data, 1),
            },
            (Seat::Host, 13, CHAT_SEND_BYTES) => {
                let mut text = [0u8; LOBBY_CHAT_MAX_LEN];
                text.copy_from_slice(&data[1..CHAT_SEND_BYTES]);
                let chat = ChatText { text, len: data[0] };
                if !chat.valid() { return None; }
                Body::ChatSend(chat)
            }
            (Seat::Guest, 14, CHAT_BYTES) => {
                let mut sender = [0u8; 12];
                sender.copy_from_slice(&data[5..17]);
                let mut text = [0u8; LOBBY_CHAT_MAX_LEN];
                text.copy_from_slice(&data[19..CHAT_BYTES]);
                let msg = LobbyChat {
                    seq: word(data, 0),
                    sender,
                    sender_len: data[4],
                    sender_color: data[17],
                    text: ChatText { text, len: data[18] },
                };
                if !msg.valid() { return None; }
                Body::Chat(msg)
            }
            (Seat::Host, 2, 0) if tick < COUNTDOWN_TICKS => Body::Ack,
            (Seat::Host, 3, 6 | 12 | 18) => {
                let mut samples = [Movement::default(); 3];
                for (s, src) in samples.iter_mut().zip(data.chunks_exact(6)) {
                    let flags = u16::from_le_bytes([src[4], src[5]]);
                    let sensitivity = (flags >> 12) as u8;
                    if (flags & 0x0e00) != 0 || sensitivity > 10 { return None; }
                    *s = Movement {
                        forward: src[0] as i8, right: src[1] as i8,
                        yaw: src[2] as i8, pitch: src[3] as i8,
                        jump: flags & 1 != 0, crouch: flags & 2 != 0,
                        melee: flags & 4 != 0, change_weapon: flags & 8 != 0,
                        fire: flags & 16 != 0, reload: flags & 32 != 0,
                        use_action: flags & 64 != 0, throw_grenade: flags & 128 != 0,
                        change_grenade: flags & 256 != 0,
                        sensitivity,
                    };
                }
                Body::Input { count: (data.len() / 6) as u8, samples }
            }
            (Seat::Guest, 4, n) if n >= BASE + 12 => {
                let accepted = match (data[0], word(data, 1)) {
                    (0, 0) => None,
                    (1, t) if newer(tick, t) => Some(t),
                    _ => return None,
                };
                let players = [
                    Player::read(&data[5..5+PLAYER])?, Player::read(&data[5+PLAYER..BASE])?,
                ];
                let (pickups, rest) = Pickups::read_prefix(&data[BASE..])?;
                let (projectiles, rest) = Projectiles::read_prefix(rest)?;
                let effects = Effects::read(rest)?;
                let kills = players.map(|p| p.kills);
                if players[0].deaths < kills[1] || players[1].deaths < kills[0] { return None; }
                if kills.iter().any(|&x| x >= ticket.rules.score_limit) {
                    RoundResult::from_totals(ticket, tick, kills, players.map(|p| p.deaths))?;
                }
                Body::Snapshot { accepted, players, pickups, projectiles, effects }
            }
            (Seat::Host, 5, 8) => {
                let read = |i: usize| u16::from_le_bytes([data[i], data[i + 1]]);
                let kills = [read(0), read(2)];
                let deaths = [read(4), read(6)];
                RoundResult::from_totals(ticket, tick, kills, deaths)?;
                Body::ResultAck { kills, deaths }
            }
            (Seat::Guest, 7, ARENA_COUNTDOWN_LEN) if tick < COUNTDOWN_TICKS => {
                let local_seat = data[0];
                let player_count = data[1];
                let active_mask = data[2];
                let team_mask = data[3];
                if !(2..=MAX_PLAYERS as u8).contains(&player_count)
                    || local_seat >= player_count
                    || ((active_mask as u16) >> player_count) != 0
                    || ((team_mask as u16) >> player_count) != 0
                {
                    return None;
                }
                let mut starts = [0u8; MAX_PLAYERS];
                starts.copy_from_slice(&data[4..ARENA_COUNTDOWN_LEN]);
                if starts[..player_count as usize].iter().any(|&s| s as usize >= pack_format::slayer::MAX_STARTS) {
                    return None;
                }
                Body::ArenaCountdown { local_seat, player_count, active_mask, team_mask, starts }
            }
            (Seat::Guest, 8, n) if n >= ARENA_HEADER + PLAYER + REMOTE_PLAYER_BYTES + 12 => {
                if data[ARENA_EVENT_OFF + 3] != 0 {
                    return None;
                }
                let has_acc = data[0] & 1;
                let local_seat = (data[0] >> 1) & 7;
                let player_count = data[0] >> 4;
                let active_mask = data[1];
                let team_mask = data[2];
                let bot_mask = data[3];
                if !(2..=MAX_PLAYERS as u8).contains(&player_count)
                    || local_seat >= player_count
                    || ((active_mask as u16) >> player_count) != 0
                    || ((team_mask as u16) >> player_count) != 0
                    || ((bot_mask as u16) >> player_count) != 0
                {
                    return None;
                }
                let accepted = match (has_acc, word(data, 4)) {
                    (0, 0) => None,
                    (1, t) if newer(tick, t) => Some(t),
                    _ => return None,
                };
                let mut pings = [u16::MAX; MAX_PLAYERS];
                for i in 0..MAX_PLAYERS {
                    let off = 8 + i * 2;
                    pings[i] = u16::from_le_bytes([data[off], data[off + 1]]);
                }
                let event = ArenaEvent {
                    seq: data[ARENA_EVENT_OFF],
                    kind: data[ARENA_EVENT_OFF + 1],
                    seat: data[ARENA_EVENT_OFF + 2],
                };
                if !event.valid() {
                    return None;
                }
                let local = Player::read(&data[ARENA_HEADER..ARENA_HEADER + PLAYER])?;
                let mut offset = ARENA_HEADER + PLAYER;
                let remotes_bytes = (player_count as usize - 1) * REMOTE_PLAYER_BYTES;
                if offset + remotes_bytes + 12 > n {
                    return None;
                }
                let mut remotes = [None; MAX_PLAYERS];
                for seat in 0..player_count as usize {
                    if seat == local_seat as usize {
                        continue;
                    }
                    let active = (active_mask & (1 << seat)) != 0;
                    let r = RemotePlayer::read(&data[offset..offset + REMOTE_PLAYER_BYTES], active)?;
                    remotes[seat] = Some(r);
                    offset += REMOTE_PLAYER_BYTES;
                }
                let (pickups, rest) = Pickups::read_prefix(&data[offset..])?;
                let (projectiles, rest) = ArenaProjectiles::read_prefix(rest)?;
                let (vehicles, rest) = ArenaVehicles::read_prefix(rest)?;
                let (objective, rest) = ObjectiveState::read_prefix(rest)?;
                let effects = Effects::read(rest)?;
                Body::ArenaSnapshot {
                    accepted, local_seat, player_count, active_mask, team_mask, bot_mask,
                    pings, event, local, remotes, pickups, projectiles, vehicles, objective, effects,
                }
            }
            (Seat::Host, 9, ARENA_RESULT_ACK_LEN) => {
                let player_count = data[0];
                let winner = data[1];
                if !(2..=MAX_PLAYERS as u8).contains(&player_count) || winner >= MAX_PLAYERS as u8 {
                    return None;
                }
                let mut kills = [0u16; MAX_PLAYERS];
                let mut deaths = [0u16; MAX_PLAYERS];
                for i in 0..MAX_PLAYERS {
                    let ko = 2 + i * 2;
                    let doff = 2 + MAX_PLAYERS * 2 + i * 2;
                    kills[i] = u16::from_le_bytes([data[ko], data[ko + 1]]);
                    deaths[i] = u16::from_le_bytes([data[doff], data[doff + 1]]);
                }
                let n = player_count as usize;
                if kills[n..].iter().any(|&v| v != 0) || deaths[n..].iter().any(|&v| v != 0) {
                    return None;
                }
                Body::ArenaResultAck { player_count, winner, kills, deaths }
            }
            _ => return None,
        };
        Some(Self { start, tick, body })
    }
}

#[cfg(test)]
mod warmup_tests {
    use super::*;
    use crate::lobby::{Rules, SIMULATION_REVISION};
    use pack_format::campaign::PlayerProfile;

    fn ticket(seat: Seat) -> LoadTicket {
        LoadTicket { seat, session: 10, attempt: 11, revision: 12, round: 13, digest: 14, rules: Rules::DUEL }
    }

    fn chat_msg(seq: u32, text: &str) -> LobbyChat {
        LobbyChat::from_profile(seq, PlayerProfile::from_bytes(b"ALEX", 3), ChatText::from_str(text).unwrap())
    }

    #[test]
    fn arena_8p_wire_is_revision_22() {
        assert_eq!(SIMULATION_REVISION, 22);
        assert_eq!(MAX_PLAYERS, 8);
    }

    #[test]
    fn phase_reset_kind_12_round_trips_with_exact_layout() {
        let packet = Packet { start: 77, tick: 123, body: Body::PhaseReset { epoch: 3, live_start_tick: 0xA1B2_C3D4 } };
        let mut buf = [0; MAX_BYTES];
        let data = packet.encode(ticket(Seat::Host), &mut buf).unwrap();
        assert_eq!(data.len(), HEADER + 5);
        assert_eq!(data[5], 12);
        assert_eq!(&data[6..8], &5u16.to_le_bytes());
        assert_eq!(data[HEADER], 3);
        assert_eq!(&data[HEADER + 1..], &0xA1B2_C3D4u32.to_le_bytes());
        assert_eq!(Packet::decode(ticket(Seat::Guest), data), Some(packet));
        // Direction bound: only the client may accept it.
        assert_eq!(Packet::decode(ticket(Seat::Host), data), None);
        // Wrong lengths are rejected.
        for len in 0..data.len() {
            assert_eq!(Packet::decode(ticket(Seat::Guest), &data[..len]), None);
        }
        let mut long = data.to_vec();
        long.push(0);
        long[6] = 6;
        assert_eq!(Packet::decode(ticket(Seat::Guest), &long), None);
    }

    #[test]
    fn chat_send_kind_13_round_trips_and_rejects_malformed() {
        let chat = ChatText::from_str("good luck!").unwrap();
        let packet = Packet { start: 1, tick: 9, body: Body::ChatSend(chat) };
        let mut buf = [0; MAX_BYTES];
        let data = packet.encode(ticket(Seat::Guest), &mut buf).unwrap().to_vec();
        assert_eq!(data.len(), HEADER + 37);
        assert_eq!(data[5], 13);
        assert_eq!(Packet::decode(ticket(Seat::Host), &data), Some(packet));
        assert_eq!(Packet::decode(ticket(Seat::Guest), &data), None);
        for len in 0..data.len() {
            assert_eq!(Packet::decode(ticket(Seat::Host), &data[..len]), None);
        }
        for (i, v) in [(HEADER, 0u8), (HEADER, 37), (HEADER, 200)] {
            let mut bad = data.clone();
            bad[i] = v;
            assert_eq!(Packet::decode(ticket(Seat::Host), &bad), None, "len byte {v}");
        }
        // Non-zero padding after `len`, invalid UTF-8 and control bytes are rejected.
        let mut bad = data.clone();
        bad[HEADER + 1 + 30] = b'X';
        assert_eq!(Packet::decode(ticket(Seat::Host), &bad), None);
        let mut bad = data.clone();
        bad[HEADER + 1] = 0xFF;
        assert_eq!(Packet::decode(ticket(Seat::Host), &bad), None);
        let mut bad = data.clone();
        bad[HEADER + 1] = 0x07;
        assert_eq!(Packet::decode(ticket(Seat::Host), &bad), None);
        // An invalid ChatText never encodes.
        let invalid = Packet { body: Body::ChatSend(ChatText::EMPTY), ..packet };
        assert!(invalid.encode(ticket(Seat::Guest), &mut buf).is_none());
    }

    #[test]
    fn chat_kind_14_round_trips_and_rejects_malformed() {
        let msg = chat_msg(41, "nice shot!");
        let packet = Packet { start: 1, tick: 9, body: Body::Chat(msg) };
        let mut buf = [0; MAX_BYTES];
        let data = packet.encode(ticket(Seat::Host), &mut buf).unwrap().to_vec();
        assert_eq!(data.len(), HEADER + 55);
        assert_eq!(data[5], 14);
        assert_eq!(&data[HEADER..HEADER + 4], &41u32.to_le_bytes());
        assert_eq!(Packet::decode(ticket(Seat::Guest), &data), Some(packet));
        assert_eq!(Packet::decode(ticket(Seat::Host), &data), None);
        for len in 0..data.len() {
            assert_eq!(Packet::decode(ticket(Seat::Guest), &data[..len]), None);
        }
        // seq 0, sender_len 0/13, and text_len 0 are invalid.
        for (i, v) in [(HEADER, 0u8), (HEADER + 4, 0), (HEADER + 4, 13), (HEADER + 18, 0), (HEADER + 18, 37)] {
            let mut bad = data.clone();
            if i == HEADER { bad[HEADER..HEADER + 4].copy_from_slice(&[0; 4]); } else { bad[i] = v; }
            assert_eq!(Packet::decode(ticket(Seat::Guest), &bad), None, "byte {i}={v}");
        }
        let seqless = Packet { body: Body::Chat(LobbyChat { seq: 0, ..msg }), ..packet };
        assert!(seqless.encode(ticket(Seat::Host), &mut buf).is_none());
    }

    #[test]
    fn multilingual_chat_survives_in_game_frames() {
        let chat = ChatText::from_str("스파르탄 GG").unwrap();
        let mut buf = [0; MAX_BYTES];
        let send = Packet { start: 0, tick: 0, body: Body::ChatSend(chat) };
        let data = send.encode(ticket(Seat::Guest), &mut buf).unwrap();
        assert_eq!(Packet::decode(ticket(Seat::Host), data), Some(send));
    }

    #[test]
    fn melee_cooldown_6bit_wire_roundtrip_and_caps() {
        assert_eq!(REMOTE_PLAYER_BYTES, 48, "Zero packet-size increase for 6-bit melee_cooldown");
        for camo in [false, true] {
            for cd in [0u8, 25, 27, 28, 30, 31, 32, 34, 36, 39, 45] {
                let mut p = Player::default();
                p.health = 75.0;
                p.shield = 75.0;
                p.camo_active = camo;
                p.melee_cooldown = cd;
                let mut pbuf = [0u8; PLAYER];
                p.write(&mut pbuf);
                let pdec = Player::read(&pbuf).expect("valid Player melee_cooldown must decode");
                assert_eq!(pdec.melee_cooldown, cd, "Player melee_cooldown roundtrip (camo={camo})");
                assert_eq!(pdec.camo_active, camo, "Player camo_active preserved");

                let rp = RemotePlayer::from_player(p);
                let mut rbuf = [0u8; REMOTE_PLAYER_BYTES];
                rp.write(&mut rbuf);
                let rdec = RemotePlayer::read(&rbuf, true)
                    .expect("valid RemotePlayer melee_cooldown must decode");
                assert_eq!(rdec.melee_cooldown, cd, "RemotePlayer 6-bit melee_cooldown roundtrip (camo={camo})");
                assert_eq!(rdec.camo_active, camo, "RemotePlayer camo_active independent of melee bit 5");
            }
        }
        // Values > 45 must be rejected by both Player::read and RemotePlayer::read.
        let mut bad_p = Player::default();
        bad_p.health = 75.0;
        bad_p.melee_cooldown = 46;
        let mut pbuf = [0u8; PLAYER];
        bad_p.write(&mut pbuf);
        assert!(Player::read(&pbuf).is_none(), "Player melee_cooldown=46 must be rejected");
        let mut rbuf = [0u8; REMOTE_PLAYER_BYTES];
        RemotePlayer::from_player(bad_p).write(&mut rbuf);
        assert!(RemotePlayer::read(&rbuf, true).is_none(), "RemotePlayer melee_cooldown=46 must be rejected");
        // Reserved bits 6 and 7 in dst[26] must still be rejected.
        let mut ok_p = Player::default();
        ok_p.health = 75.0;
        ok_p.melee_cooldown = 39;
        RemotePlayer::from_player(ok_p).write(&mut rbuf);
        assert!(RemotePlayer::read(&rbuf, true).is_some());
        for bad_bit in [0x40u8, 0x80u8] {
            let mut corrupted = rbuf;
            corrupted[26] |= bad_bit;
            assert!(
                RemotePlayer::read(&corrupted, true).is_none(),
                "RemotePlayer src[26] reserved bit {bad_bit:#x} must be rejected"
            );
        }
    }
}
