//! Duel channel. Each round has one host-selected start tick.
//! Input and snapshot ticks double as sequence numbers. Addresses and clocks
//! never cross this boundary. Integers and finite binary32 values are LE.
use crate::lobby::{protocol::newer, LoadFailure, LoadTicket, Seat};

const MAGIC: &[u8; 4] = b"HPGM";
const VERSION: u8 = 1;
const HEADER: usize = 32;
pub mod effects;
use effects::Effects;
pub mod pickups;
pub mod projectiles;
use projectiles::Projectiles;
use pickups::{PickupView, Pickups};
const PLAYER: usize = 89;
const BASE: usize = 5 + 2 * PLAYER;
pub const MAX_BYTES: usize = 1200;
const _: () = assert!(HEADER + BASE + pickups::MAX_BYTES + projectiles::MAX_BYTES + 15 <= MAX_BYTES);
const _: () = assert!(MAX_BYTES <= crate::transport::RECEIVE_CAP);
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
        | WEAP_SUB_SNIPER | WEAP_SUB_NEEDLER | WEAP_SUB_ROCKET)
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
}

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
        self.inventory.valid() && self.pickup.valid() && valid_kind(self.shots.last_kind)
            && self.fire_cooldown <= 28 && self.reload_timer <= 125 && self.fire_anim_ticks <= 12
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
            | ((self.selected_grenade & 1) << 4);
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
            pickup: PickupView::read(&src[81..89]),
        };
        // Keep untrusted floats out of angle reduction and collision grid indexing.
        if src[40] & !31 != 0 || src[42] & 0x80 != 0 || p.melee_cooldown > 20 || p.grenade_cd > 20 || p.throw_anim_ticks > 15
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
            _ => return None,
        };
        Some(Self { start, tick, body })
    }
}
