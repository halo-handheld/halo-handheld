//! Two human owners in one fixed-step world. A caller assembles a frame after
//! device-specific bindings, look inversion and network ordering have run.
//! The local seat selects the camera and HUD. Simulation order is always fixed.
use super::{Biped, CollisionWorld, ControlValues, World, collision, PLAYER_HEIGHT_STAND};
use halo_net::lobby::{Capabilities, LoadedMap, LoadFailure, LoadTicket, Lobby, Rules, Seat};
use halo_net::play::MAX_PLAYERS;
use pack_format::{campaign::{MpMatchConfig, MpMode, SlayerStart}, slayer};

const SEATS: [Seat; 2] = [Seat::Host, Seat::Guest];
const RESPAWN_TICKS: u16 = 90;

fn slot(seat: Seat) -> usize {
    match seat { Seat::Host => 0, Seat::Guest => 1 }
}

pub use halo_net::play::Movement;
mod network;
mod rewind;
pub use rewind::{ShotHistory, MAX_REWIND};
pub(crate) use rewind::{BulletTargets, Targets};
mod items;
mod projectiles;
pub use network::{NetStats, NetworkDuel, PlayPhase};
pub use crate::{ChatToast, CHAT_TOAST_TICKS, MAX_CHAT_TOASTS};

impl From<ControlValues> for Movement {
    fn from(cv: ControlValues) -> Self {
        fn axis(v: f32) -> i8 {
            if !v.is_finite() { return 0; }
            let scaled = v.clamp(-1.0, 1.0) * 127.0;
            (scaled + if scaled < 0.0 { -0.5 } else { 0.5 }) as i8
        }
        Self {
            forward: axis(cv.move_forward), right: axis(cv.move_right),
            yaw: axis(cv.look_yaw), pitch: axis(cv.look_pitch),
            jump: cv.jump, crouch: cv.crouch, melee: cv.melee, change_weapon: cv.change_weapon,
            fire: cv.fire, reload: cv.reload, use_action: cv.use_action,
            throw_grenade: cv.throw_grenade, change_grenade: cv.change_grenade,
            sensitivity: 0,
        }
    }
}

impl From<Movement> for ControlValues {
    fn from(input: Movement) -> ControlValues {
        fn axis(v: i8) -> f32 { v.max(-127) as f32 / 127.0 }
        let ls = crate::controls::sensitivity_scale(input.sensitivity);
        ControlValues {
            move_forward: axis(input.forward), move_right: axis(input.right),
            look_yaw: axis(input.yaw) * ls, look_pitch: axis(input.pitch) * ls,
            jump: input.jump, crouch: input.crouch, melee: input.melee, change_weapon: input.change_weapon,
            fire: input.fire, reload: input.reload, use_action: input.use_action,
            throw_grenade: input.throw_grenade, change_grenade: input.change_grenade,
            ..ControlValues::default()
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Frame {
    pub tick: u32,
    pub host: Movement,
    pub guest: Movement,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DuelError {
    UnsupportedRules,
    InvalidStarts(slayer::Error),
    InvalidBsp,
    InvalidItems,
    NoSpawnPair,
    UnexpectedTick { expected: u32 },
    RoundOver,
}

#[derive(Clone, Copy, Default)]
struct Human {
    coyote: u8,
    jump_buffer: u8,
    // None = alive. Some(0) waits for the other player to clear a start.
    respawn: Option<u16>,
    deaths: u16,
    next_start: usize,
    shots: halo_net::play::Shots,
    assisted: bool,
    pickup: halo_net::play::pickups::PickupView,
}

// Point directional damage indicator toward the confirmed attacker in a 2..=6 player match.
fn incoming_hit_from(w: &mut World, attacker: usize) {
    let local = w.player_index;
    if attacker == local || attacker >= crate::MAX_BIPEDS {
        return;
    }
    let a = w.bipeds[local].pos;
    let b = w.bipeds[attacker].pos;
    let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
    let length = crate::sqrtf_approx(dx * dx + dy * dy).max(0.0001);
    w.last_damage_dir = [dx / length, dy / length];
    w.last_damage_ticks = 24;
}

fn seat_team(mode: MpMode, seat_idx: usize, team_mask: u8) -> u8 {
    if mode.is_firefight() {
        crate::ai::TEAM_HUMAN
    } else if mode.is_team() {
        (team_mask >> seat_idx) & 1
    } else {
        seat_idx as u8
    }
}

fn seat_armor_color(mode: MpMode, seat_idx: usize, team_mask: u8, armor_colors: &[u8; MAX_PLAYERS]) -> u8 {
    if mode.is_team() {
        // 0-indexed `MP_COLOR_NAMES`: Team 0 = Red (0), Team 1 = Blue (1) matching Halo CE Team Slayer & CTF
        if ((team_mask >> seat_idx) & 1) == 0 { 0 } else { 1 }
    } else {
        armor_colors[seat_idx]
    }
}

/// Retail Halo CE base-proximity team-side classification (`game_engine_ctf.c:548-557`):
/// `0` = Red Base side (`dist_sq(pos, red_base) <= dist_sq(pos, blue_base)`), `1` = Blue Base side.
#[inline]
pub(crate) fn spawn_team_side(mission_id: u8, pos: [f32; 3]) -> u8 {
    let bases = crate::objective::ctf_flag_bases(mission_id);
    let dr = (pos[0] - bases[0][0]) * (pos[0] - bases[0][0])
        + (pos[1] - bases[0][1]) * (pos[1] - bases[0][1])
        + (pos[2] - bases[0][2]) * (pos[2] - bases[0][2]);
    let db = (pos[0] - bases[1][0]) * (pos[0] - bases[1][0])
        + (pos[1] - bases[1][1]) * (pos[1] - bases[1][1])
        + (pos[2] - bases[1][2]) * (pos[2] - bases[1][2]);
    if dr <= db { 0 } else { 1 }
}

fn spawn_seat(seat_idx: usize, team: u8, armor_color: u8, helmet: u8, start: SlayerStart) -> Biped {
    let mut b = Biped::human(start.position, start.facing);
    b.on_ground = true;
    b.team = team;
    b.armor_color = armor_color;
    b.helmet = helmet % (pack_format::campaign::HELMET_COUNT as u8);
    b.name_id = seat_idx as u8;
    b
}

/// Both retail BSPs have fewer than 32 eligible Slayer locations. Do floor
/// queries once at load time. Retrying an occupied start only scans this pool.
struct Starts {
    entries: [SlayerStart; slayer::MAX_STARTS],
    len: usize,
}

impl Starts {
    fn load(
        mut source: impl ExactSizeIterator<Item = SlayerStart>, col: CollisionWorld<'_>,
    ) -> Result<Self, DuelError> {
        if source.len() > slayer::MAX_STARTS || col.tris.is_empty() {
            return Err(DuelError::NoSpawnPair);
        }
        let first = source.next().ok_or(DuelError::NoSpawnPair)?;
        let mut pool = Self { entries: [first; slayer::MAX_STARTS], len: 0 };
        for start in core::iter::once(first).chain(source) {
            let [x, y, z] = start.position;
            // Reject malformed data before grid indexing or angle reduction.
            if !start.position.into_iter().all(f32::is_finite)
                || !start.facing.is_finite() || start.facing.abs() > core::f32::consts::TAU {
                continue;
            }
            let Some(hit) = collision::raycast_world(
                [x, y, z + 0.85], [0.0, 0.0, -1.0], 3.0, col,
            ) else { continue };
            if hit.normal[2].abs() < 0.55 { continue; }
            let position = [x, y, hit.point[2] + 0.04];
            if collision::raycast_world(position, [0.0, 0.0, 1.0], PLAYER_HEIGHT_STAND, col).is_some() {
                continue;
            }
            pool.entries[pool.len] = SlayerStart { position, ..start };
            pool.len += 1;
        }
        Ok(pool)
    }

    // players.c find_best_starting_location_index and game_engine.c
    // game_engine_get_distance_rating_for_spawn for 0..=5 living opponents.
    // Bit-exact match with single-opponent rating when `others.len() <= 1` and `team_filter == None`.
    fn rated_multi_team(
        &self,
        seed: &mut u32,
        others: &[[f32; 3]],
        used_mask: u32,
        team_filter: Option<(u8, u8)>,
    ) -> Option<usize> {
        let mut best_team = None;
        let mut high_team = 0.0f32;
        let mut best_any = None;
        let mut high_any = 0.0f32;
        for (i, start) in self.entries[..self.len].iter().enumerate() {
            let mut rating = 1.0f32;
            if !others.is_empty() {
                let [a, b, c] = start.position;
                let mut min_d = f32::INFINITY;
                for &[x, y, z] in others {
                    let (dx, dy, dz) = (x - a, y - b, z - c);
                    let d = crate::sqrtf_approx(dx * dx + dy * dy + dz * dz);
                    if d < min_d {
                        min_d = d;
                    }
                }
                rating = ((min_d - 2.) / 3.).clamp(0., 1.);
            }
            let roll = crate::blam_real_seed_random(seed);
            if i < 32 && (used_mask & (1u32 << i)) != 0 {
                continue;
            }
            // Compare squared scores to avoid a second square root per row.
            let score = rating * rating * roll;
            if score > high_any {
                high_any = score;
                best_any = Some(i);
            }
            if let Some((mid, want_team)) = team_filter {
                if spawn_team_side(mid, start.position) == (want_team & 1) && score > high_team {
                    high_team = score;
                    best_team = Some(i);
                }
            }
        }
        if team_filter.is_some() {
            best_team.or(best_any)
        } else {
            best_any
        }
    }

    /// Anti-spawn-trap scorer: combines Blam! distance rating with active explosive projectiles,
    /// speeding/overlapping vehicles, and direct hostile line-of-sight penalties (`<= 14 wu`).
    /// When `team_filter = Some((mission_id, team))`, strictly prefers spawns on that team's side
    /// (Red = 0, Blue = 1) and falls back to the full pool only if every team-side spawn is occupied.
    fn rated_safe(
        &self,
        seed: &mut u32,
        all_others: &[[f32; 3]],
        hostiles: &[[f32; 3]],
        used_mask: u32,
        world: &World,
        col: CollisionWorld<'_>,
        team_filter: Option<(u8, u8)>,
    ) -> Option<usize> {
        let mut best_team = None;
        let mut high_team = 0.0f32;
        let mut best_any = None;
        let mut high_any = 0.0f32;
        for (i, start) in self.entries[..self.len].iter().enumerate() {
            let mut rating = 1.0f32;
            if !all_others.is_empty() {
                let [a, b, c] = start.position;
                let mut min_d = f32::INFINITY;
                for &[x, y, z] in all_others {
                    let (dx, dy, dz) = (x - a, y - b, z - c);
                    let d = crate::sqrtf_approx(dx * dx + dy * dy + dz * dz);
                    if d < min_d {
                        min_d = d;
                    }
                }
                rating = ((min_d - 2.) / 3.).clamp(0., 1.);
            }
            let roll = crate::blam_real_seed_random(seed);
            if i < 32 && (used_mask & (1u32 << i)) != 0 {
                continue;
            }
            if rating <= 0.0 {
                continue;
            }
            let hazard = spawn_hazard_weight(start.position, world, hostiles, Some(col));
            let eff = rating * hazard;
            let score = eff * eff * roll;
            if score > high_any {
                high_any = score;
                best_any = Some(i);
            }
            if let Some((mid, want_team)) = team_filter {
                if spawn_team_side(mid, start.position) == (want_team & 1) && score > high_team {
                    high_team = score;
                    best_team = Some(i);
                }
            }
        }
        if team_filter.is_some() {
            best_team.or(best_any)
        } else {
            best_any
        }
    }

    fn rated(&self, seed: &mut u32, other: Option<[f32; 3]>) -> Option<usize> {
        let arr = other.map(|p| [p]);
        let slice: &[[f32; 3]] = match &arr {
            Some(a) => a,
            None => &[],
        };
        let mut best = None;
        let mut high = 0.0;
        for (i, start) in self.entries[..self.len].iter().enumerate() {
            let mut rating = 1.;
            if let Some(&[x, y, z]) = slice.first() {
                let [a, b, c] = start.position;
                let (dx, dy, dz) = (x - a, y - b, z - c);
                let d = crate::sqrtf_approx(dx * dx + dy * dy + dz * dz);
                rating = ((d - 2.) / 3.).clamp(0., 1.);
            }
            let roll = crate::blam_real_seed_random(seed);
            let score = rating * rating * roll;
            if score > high { high = score; best = Some(i); }
        }
        best
    }

    fn pick(&self, cursor: usize, other: Option<[f32; 3]>) -> Option<(usize, SlayerStart)> {
        self.pick_team(cursor, other, None)
    }

    fn pick_team(
        &self,
        cursor: usize,
        other: Option<[f32; 3]>,
        team_filter: Option<(u8, u8)>,
    ) -> Option<(usize, SlayerStart)> {
        // game_engine_get_distance_rating_for_spawn, one opponent.
        // Rating is zero through 2 units and rises to full at 5. Squared
        // distances preserve this ordering. Ties follow rotating scenario order.
        let mut best_team = None;
        let mut best_team_d2 = 4.0;
        let mut best_any = None;
        let mut best_any_d2 = 4.0;
        for offset in 0..self.len {
            let i = (cursor + offset) % self.len;
            let start = self.entries[i];
            let on_team = team_filter.map_or(true, |(mid, wt)| {
                spawn_team_side(mid, start.position) == (wt & 1)
            });
            let Some([x, y, z]) = other else {
                if on_team {
                    return Some((i, start));
                }
                if best_any.is_none() {
                    best_any = Some((i, start));
                }
                continue;
            };
            let [a, b, c] = start.position;
            let (dx, dy, dz) = (x - a, y - b, z - c);
            let d2 = dx * dx + dy * dy + dz * dz;
            if d2 > best_any_d2 {
                best_any = Some((i, start));
                best_any_d2 = d2;
                if team_filter.is_none() && d2 >= 25.0 {
                    break;
                }
            }
            if on_team && d2 > best_team_d2 {
                best_team = Some((i, start));
                best_team_d2 = d2;
                if d2 >= 25.0 {
                    break;
                }
            }
        }
        if team_filter.is_some() {
            best_team.or(best_any)
        } else {
            best_any
        }
    }
}

/// Anti-spawn-trap hazard multiplier in `(0.002..=1.0]` shared by Online Arena & Local Practice.
/// Penalizes spawns near live explosive projectiles (grenades/rockets/fuel rods), speeding or
/// overlapping vehicles, and direct unobstructed enemy line-of-sight (`<= 14 wu`).
pub(crate) fn spawn_hazard_weight(
    pos: [f32; 3],
    world: &World,
    hostiles: &[[f32; 3]],
    col: Option<CollisionWorld<'_>>,
) -> f32 {
    let mut weight = 1.0f32;
    for proj in &world.projectiles {
        if !proj.active {
            continue;
        }
        if !matches!(
            proj.kind,
            crate::ProjectileKind::FragGrenade
                | crate::ProjectileKind::PlasmaGrenade
                | crate::ProjectileKind::Rocket
                | crate::ProjectileKind::FuelRod
        ) {
            continue;
        }
        let dx = proj.pos[0] - pos[0];
        let dy = proj.pos[1] - pos[1];
        let dz = proj.pos[2] - pos[2];
        let d2 = dx * dx + dy * dy + dz * dz;
        if d2 < 2.2 * 2.2 {
            weight *= 0.005;
        } else if d2 < 4.5 * 4.5 {
            weight *= 0.04;
        }
    }
    for v in &world.vehicles {
        if !v.active {
            continue;
        }
        let dx = v.pos[0] - pos[0];
        let dy = v.pos[1] - pos[1];
        let dz = v.pos[2] - pos[2];
        let d2 = dx * dx + dy * dy + dz * dz;
        let moving = v.speed_wu() > 1.2;
        if d2 < 2.4 * 2.4 || (moving && d2 < 5.2 * 5.2) {
            weight *= 0.04;
        }
    }
    if let Some(c) = col {
        let spawn_eye = [pos[0], pos[1], pos[2] + 0.62];
        for &e in hostiles {
            let dx = e[0] - pos[0];
            let dy = e[1] - pos[1];
            let dz = e[2] - pos[2];
            let d2 = dx * dx + dy * dy + dz * dz;
            if d2 <= 14.0 * 14.0 {
                let enemy_eye = [e[0], e[1], e[2] + 0.62];
                if collision::has_line_of_sight(enemy_eye, spawn_eye, c) {
                    weight *= 0.22;
                }
            }
        }
    }
    weight.max(0.002)
}

/// This view deliberately exposes no simulation step. Loader completion
/// alone cannot advance a match. A cancelled ticket invalidates the view.
pub struct PreparedDuel<'a> {
    duel: Duel<'a>,
    ticket: LoadTicket,
}

impl PreparedDuel<'_> {
    pub fn world(&self) -> &World { self.duel.world() }

    pub fn confirmed(&self, room: &Lobby) -> bool {
        room.load_status().is_some_and(|s| s.ticket == self.ticket && s.confirmed)
    }
}

/// A single ticket and the exact immutable pack slices staged for it. Service
/// the link between calls and keep the returned duel idle until the host starts
/// a countdown. Drop the prepared duel if the room invalidates its ticket.
pub struct DuelLoad<'a> {
    ticket: LoadTicket,
    check: Option<slayer::MapCheck<'a>>,
    shared: &'a [u8],
    props: &'a [u8],
}

impl<'a> DuelLoad<'a> {
    pub fn new(ticket: LoadTicket, bsp: &'a [u8], shared: &'a [u8], props: &'a [u8]) -> Self {
        let check = slayer::MapCheck::new(ticket.rules.map as u8, bsp, shared, props);
        Self { ticket, check, shared, props }
    }

    /// None means there are more bytes to check. The last step validates
    /// the BSP and constructs the two spawn slots before reporting success.
    pub fn step<'w>(
        &mut self, room: &mut Lobby, world: &'w mut World, now: u32,
    ) -> Result<Option<PreparedDuel<'w>>, LoadFailure> where 'a: 'w {
        let ticket = self.ticket;
        if !room.load_pending(ticket, now) {
            return Err(room.load_failure().unwrap_or(LoadFailure::Cancelled));
        }
        let Some(check) = &mut self.check else {
            room.finish_load(ticket, Err(LoadFailure::Read), now);
            return Err(LoadFailure::Read);
        };
        let Some(digest) = check.step() else { return Ok(None) };
        let checked = check.checked_bsp();
        let actual = LoadedMap { map: ticket.rules.map, digest };
        if digest != ticket.digest || !self.valid_tables() {
            room.finish_load(ticket, Err(LoadFailure::Content), now);
            return Err(LoadFailure::Content);
        }
        let roster = room.arena_roster();
        let arena_mode = roster.is_some();
        let (pcount, local_seat, tmask) = match roster {
            Some(r) => {
                let pc = (r.count as usize).clamp(2, MAX_PLAYERS);
                (pc, (r.local_seat as usize).min(pc - 1), r.team_mask)
            }
            None => (2, slot(ticket.seat), 0),
        };
        let mut duel = checked
            .map_err(DuelError::InvalidStarts)
            .and_then(|(base, table)| {
                Duel::from_parts_inner(
                    world,
                    ticket.rules,
                    pcount,
                    local_seat,
                    tmask,
                    arena_mode,
                    base,
                    table,
                    self.props,
                )
            })
            .map_err(|_| {
                room.finish_load(ticket, Err(LoadFailure::Content), now);
                LoadFailure::Content
            })?;
        if let Some(r) = roster {
            duel.set_arena_armor_colors(core::array::from_fn(|i| r.slots[i].ffa_color));
            duel.set_arena_helmets(core::array::from_fn(|i| r.slots[i].helmet));
            duel.set_armor_parts(core::array::from_fn(|i| r.slots[i].armor));
            duel.set_arena_visors(core::array::from_fn(|i| r.slots[i].visor_color));
        } else {
            duel.set_armor_colors([
                room.profile(Seat::Host).ffa_color,
                room.profile(Seat::Guest).ffa_color,
            ]);
            duel.set_helmets([
                room.profile(Seat::Host).helmet,
                room.profile(Seat::Guest).helmet,
            ]);
            let mut parts = [pack_format::campaign::Armor::STOCK; MAX_PLAYERS];
            parts[0] = room.profile(Seat::Host).armor;
            parts[1] = room.profile(Seat::Guest).armor;
            duel.set_armor_parts(parts);
            duel.set_visors([
                room.profile(Seat::Host).visor_color,
                room.profile(Seat::Guest).visor_color,
            ]);
        }
        room.finish_load(ticket, Ok(actual), now);
        Ok(Some(PreparedDuel { duel, ticket }))
    }

    fn valid_tables(&self) -> bool {
        use pack_format::prop_pack;
        let Some(sh) = pack_format::parse_shared_header(self.shared) else { return false };
        let Some(ph) = prop_pack::parse_prop_header(self.props) else { return false };
        sh.model_count != 0 && pack_format::shared_models(self.shared, sh).is_some()
            && pack_format::shared_textures(self.shared, sh).is_some()
            && prop_pack::prop_models(self.props, ph).len() == ph.model_count as usize
            && prop_pack::prop_placements(self.props, ph).len() == ph.placement_count as usize
            && prop_pack::prop_textures(self.props, ph).len() == ph.tex_count as usize
    }
}

/// Exclusively borrows the existing world. Holding the duel prevents callers
/// from also advancing the offline controller, checkpoint, bot or round loops.
pub struct Duel<'a> {
    world: &'a mut World,
    col: CollisionWorld<'a>,
    player_count: usize,
    active_mask: u8,
    team_mask: u8,
    bot_mask: u8,
    arena_mode: bool,
    humans: [Human; MAX_PLAYERS],
    footsteps: [u8; MAX_PLAYERS],
    armor_colors: [u8; MAX_PLAYERS],
    helmets: [u8; MAX_PLAYERS],
    visors: [u8; MAX_PLAYERS],
    parts: [pack_format::campaign::Armor; MAX_PLAYERS],
    server_seed: Option<u32>,
    starts: Starts,
    items: items::Items,
    effects: halo_net::play::effects::Effects,
    /// Warmup -> Live reset generation (`0` until the first `reset_for_live`). Stale epochs are ignored.
    epoch: u8,
    /// Dedicated-server spawn nonce, kept so `reset_for_live` can reseed deterministically.
    seed_nonce: u32,
}

/// Outcome classification for a Warmup -> Live reset request.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LiveReset {
    /// `epoch` is older than the current generation: ignore.
    Stale,
    /// This epoch was already applied and the world is live: resend, nothing to do.
    Applied,
    /// Fresh epoch (or still warming up): the reset will run.
    Pending,
}

impl<'a> Duel<'a> {
    /// Start a fresh round in-place. Validate both starts before clearing the
    /// previous world. The loader supplies the selected map's Slayer rows and BSP.
    pub fn start(
        world: &'a mut World, rules: Rules, local: Seat,
        locations: &[SlayerStart], col: CollisionWorld<'a>,
    ) -> Result<Self, DuelError> {
        Self::start_rows_inner(world, rules, 2, slot(local), 0, false, locations.iter().copied(), col)
    }

    /// Validate the same bytes used for collision before publishing either
    /// player. Handheld loaders must still compare the round's full manifest.
    pub fn from_bsp(
        world: &'a mut World, rules: Rules, local: Seat, pack: &'a [u8],
    ) -> Result<Self, DuelError> {
        Self::from_map(world, rules, local, pack, &[])
    }

    /// A dedicated host uses the same collision, item placements and start table as the clients.
    pub fn from_map(
        world: &'a mut World, rules: Rules, local: Seat, pack: &'a [u8], props: &'a [u8],
    ) -> Result<Self, DuelError> {
        let (base, table) = slayer::split(rules.map as u8, pack).map_err(DuelError::InvalidStarts)?;
        Self::from_parts_inner(world, rules, 2, slot(local), 0, false, base, table, props)
    }

    /// Construct a 2..=6 player dedicated arena world supporting FFA and Team Slayer.
    pub fn from_map_arena(
        world: &'a mut World,
        rules: Rules,
        player_count: usize,
        local_seat: usize,
        team_mask: u8,
        pack: &'a [u8],
        props: &'a [u8],
    ) -> Result<Self, DuelError> {
        let (base, table) = slayer::split(rules.map as u8, pack).map_err(DuelError::InvalidStarts)?;
        Self::from_parts_inner(world, rules, player_count, local_seat, team_mask, true, base, table, props)
    }

    #[cfg(test)]
    fn from_parts(
        world: &'a mut World, rules: Rules, local: Seat, base: &'a [u8], table: slayer::Table<'_>,
        props: &'a [u8],
    ) -> Result<Self, DuelError> {
        Self::from_parts_inner(world, rules, 2, slot(local), 0, false, base, table, props)
    }

    fn from_parts_inner(
        world: &'a mut World,
        rules: Rules,
        player_count: usize,
        local_seat: usize,
        team_mask: u8,
        arena_mode: bool,
        base: &'a [u8],
        table: slayer::Table<'_>,
        props: &'a [u8],
    ) -> Result<Self, DuelError> {
        let header = pack_format::validate_bsp(base).map_err(|_| DuelError::InvalidBsp)?;
        let (ch, cells, tris) = pack_format::pack_collision(base, header).ok_or(DuelError::InvalidBsp)?;
        let col = CollisionWorld::from_pack(ch, cells, tris).with_props(props, 1);
        Self::start_rows_inner(world, rules, player_count, local_seat, team_mask, arena_mode, table.iter(), col)
    }

    fn start_rows_inner(
        world: &'a mut World,
        rules: Rules,
        player_count: usize,
        local_seat: usize,
        team_mask: u8,
        arena_mode: bool,
        locations: impl ExactSizeIterator<Item = SlayerStart>,
        col: CollisionWorld<'a>,
    ) -> Result<Self, DuelError> {
        let caps = if arena_mode { Capabilities::ARENA } else { Capabilities::DUEL };
        if !rules.valid() || !caps.supports(rules)
            || !(2..=MAX_PLAYERS).contains(&player_count)
            || local_seat >= player_count
        {
            return Err(DuelError::UnsupportedRules);
        }
        let starts = Starts::load(locations, col)?;
        if starts.len < player_count {
            return Err(DuelError::NoSpawnPair);
        }
        let map_id = rules.map as u8;
        let items = items::Items::read(col.prop_bytes, map_id, rules.variant)?;
        let mut indices = [0usize; MAX_PLAYERS];
        let mut used_mask: u32 = 0;
        if rules.mode.is_team() {
            for s in 0..player_count {
                let st = seat_team(rules.mode, s, team_mask);
                let mut best_team = None;
                let mut best_team_d2 = -1.0f32;
                let mut best_any = None;
                let mut best_any_d2 = -1.0f32;
                for cand in 0..starts.len {
                    if cand < 32 && (used_mask & (1u32 << cand)) != 0 {
                        continue;
                    }
                    let p = starts.entries[cand].position;
                    let mut min_d2 = f32::INFINITY;
                    for &prev in &indices[..s] {
                        let q = starts.entries[prev].position;
                        let (dx, dy, dz) = (p[0] - q[0], p[1] - q[1], p[2] - q[2]);
                        let d2 = dx * dx + dy * dy + dz * dz;
                        if d2 < min_d2 { min_d2 = d2; }
                    }
                    if s == 0 { min_d2 = 1.0; }
                    if min_d2 > best_any_d2 {
                        best_any_d2 = min_d2;
                        best_any = Some(cand);
                    }
                    if spawn_team_side(map_id, p) == (st & 1) && min_d2 > best_team_d2 {
                        best_team_d2 = min_d2;
                        best_team = Some(cand);
                    }
                }
                let picked = best_team.or(best_any).ok_or(DuelError::NoSpawnPair)?;
                indices[s] = picked;
                if picked < 32 { used_mask |= 1u32 << picked; }
            }
        } else {
            let (i0, i1) = (0..starts.len).find_map(|i| {
                starts.pick(i + 1, Some(starts.entries[i].position)).map(|(j, _)| (i, j))
            }).ok_or(DuelError::NoSpawnPair)?;
            indices[0] = i0;
            indices[1] = i1;
            used_mask = (1u32 << i0) | (1u32 << i1);
            for s in 2..player_count {
                // Pick an unused start maximizing minimum distance to already-placed spawns.
                let mut best = None;
                let mut best_min_d2 = -1.0f32;
                for cand in 0..starts.len {
                    if cand < 32 && (used_mask & (1u32 << cand)) != 0 {
                        continue;
                    }
                    let p = starts.entries[cand].position;
                    let mut min_d2 = f32::INFINITY;
                    for &prev in &indices[..s] {
                        let q = starts.entries[prev].position;
                        let (dx, dy, dz) = (p[0] - q[0], p[1] - q[1], p[2] - q[2]);
                        let d2 = dx * dx + dy * dy + dz * dz;
                        if d2 < min_d2 { min_d2 = d2; }
                    }
                    if min_d2 > best_min_d2 {
                        best_min_d2 = min_d2;
                        best = Some(cand);
                    }
                }
                let picked = best.ok_or(DuelError::NoSpawnPair)?;
                indices[s] = picked;
                if picked < 32 { used_mask |= 1u32 << picked; }
            }
        }
        let initial = starts.entries[indices[local_seat]];
        world.reset_in_place(initial.position, initial.facing);
        world.script_vm.mission_id = rules.map as u8;
        world.configure_mp_teleporters(rules.map as u8);
        world.player_index = local_seat;
        let default_colors: [u8; MAX_PLAYERS] = core::array::from_fn(|i| i as u8);
        world.mp_config = MpMatchConfig {
            mode: rules.mode, variant: rules.variant, score_limit: rules.score_limit,
            team1_bots: 0, team2_bots: 0,
            player_team: seat_team(rules.mode, local_seat, team_mask),
            team1_color: if rules.mode.is_team() { 0 } else { default_colors[0] },
            team2_color: if rules.mode.is_team() { 1 } else { default_colors[1] },
            friendly_fire: rules.friendly_fire,
            ..MpMatchConfig::DEFAULT
        };
        world.init_mp_objective();
        let mut humans = [Human::default(); MAX_PLAYERS];
        for s in 0..player_count {
            let index = indices[s];
            let team = seat_team(rules.mode, s, team_mask);
            let color = seat_armor_color(rules.mode, s, team_mask, &default_colors);
            world.bipeds[s] = spawn_seat(s, team, color, 0, starts.entries[index]);
            world.apply_mp_variant_loadout(s, false);
            humans[s] = Human { next_start: index + 1, ..Human::default() };
        }
        for s in player_count..MAX_PLAYERS {
            world.bipeds[s] = Biped::EMPTY;
        }
        items.install(world, col);
        if rules.mode.is_firefight() {
            if rules.map == halo_net::lobby::Map::FirefightSpark {
                world.init_c10_firefight_coop(player_count as u8, Some(col));
            } else {
                world.init_a30_firefight_coop(player_count as u8, Some(col));
            }
        }
        if arena_mode
            && matches!(
                rules.map,
                halo_net::lobby::Map::BloodGulch | halo_net::lobby::Map::Sidewinder
            )
        {
            world.spawn_mp_vehicles_for_map(rules.map as u8);
        } else if !rules.mode.is_firefight() {
            world.vehicles = [crate::vehicle::Vehicle::EMPTY; crate::vehicle::MAX_VEHICLES];
        }
        let active_mask = ((1u16 << player_count) - 1) as u8;
        Ok(Self {
            world, col, player_count, active_mask, team_mask, bot_mask: 0, arena_mode,
            humans, starts, items,
            footsteps: [0; MAX_PLAYERS], server_seed: None,
            armor_colors: default_colors, helmets: [0; MAX_PLAYERS], visors: [0; MAX_PLAYERS],
            parts: [pack_format::campaign::Armor::STOCK; MAX_PLAYERS], effects: Default::default(),
            epoch: 0, seed_nonce: 0,
        })
    }

    // Keep the exact cooked row order on both devices. The authority picks
    // indices only once and sends them with the countdown in each view's order.
    pub fn dedicated_starts(&mut self, mut seed: u32) -> [usize; 2] {
        if self.seed_nonce == 0 { self.seed_nonce = seed; }
        let initial = [self.humans[0].next_start - 1, self.humans[1].next_start - 1];
        if self.world.tick_count != 0 { return initial; }
        let mode = self.world.mp_config.mode;
        let mid = self.world.script_vm.mission_id;
        let pair = if mode.is_team() {
            let t0 = seat_team(mode, 0, self.team_mask);
            let t1 = seat_team(mode, 1, self.team_mask);
            self.starts.rated_multi_team(&mut seed, &[], 0, Some((mid, t0))).and_then(|a| {
                let mask = if a < 32 { 1u32 << a } else { 0 };
                let b = self.starts.rated_multi_team(
                    &mut seed,
                    &[self.starts.entries[a].position],
                    mask,
                    Some((mid, t1)),
                )?;
                Some([a, b])
            }).unwrap_or(initial)
        } else {
            self.starts.rated(&mut seed, None).and_then(|a| {
                let b = self.starts.rated(&mut seed, Some(self.starts.entries[a].position))?;
                Some([a, b])
            }).unwrap_or(initial)
        };
        self.server_seed = Some(seed);
        self.apply_starts(pair);
        pair
    }

    /// Pick `player_count` well-separated Slayer starts on a dedicated arena server.
    /// In Team Slayer & CTF, strictly spawns Red seats on Red side and Blue seats on Blue side.
    /// In FFA / KotH, spreads all seats across the entire map (`player_count == 2` matches `dedicated_starts` bit-exact).
    pub fn dedicated_arena_starts(&mut self, mut seed: u32) -> [u8; MAX_PLAYERS] {
        if self.seed_nonce == 0 { self.seed_nonce = seed; }
        let mut out = [0u8; MAX_PLAYERS];
        for i in 0..self.player_count {
            out[i] = self.humans[i].next_start.saturating_sub(1) as u8;
        }
        if self.world.tick_count != 0 {
            // While warming up the world is already ticking: hand out fresh Live spawn rows
            // without touching any seat (the real placement happens in `reset_for_live`).
            if self.world.is_warmup {
                return self.fresh_arena_starts(seed);
            }
            return out;
        }
        if self.player_count == 2 {
            let pair = self.dedicated_starts(seed);
            out[0] = pair[0] as u8;
            out[1] = pair[1] as u8;
            return out;
        }
        let mode = self.world.mp_config.mode;
        let mid = self.world.script_vm.mission_id;
        let mut positions = [[0.0f32; 3]; MAX_PLAYERS];
        let mut used_mask = 0u32;
        let mut picked = [0usize; MAX_PLAYERS];
        let mut ok = true;
        for i in 0..self.player_count {
            let tf = mode.is_team().then(|| (mid, seat_team(mode, i, self.team_mask)));
            let Some(idx) = self.starts.rated_multi_team(&mut seed, &positions[..i], used_mask, tf) else {
                ok = false;
                break;
            };
            picked[i] = idx;
            positions[i] = self.starts.entries[idx].position;
            if idx < 32 { used_mask |= 1u32 << idx; }
        }
        self.server_seed = Some(seed);
        if ok {
            for i in 0..self.player_count {
                out[i] = picked[i] as u8;
            }
            self.apply_arena_starts(out);
        }
        out
    }

    fn apply_starts(&mut self, indices: [usize; 2]) -> bool {
        if self.world.tick_count != 0 || indices[0] == indices[1]
            || indices.iter().any(|&i| i >= self.starts.len) { return false; }
        let mode = self.world.mp_config.mode;
        for seat in SEATS {
            let i = slot(seat);
            let index = indices[i];
            let team = seat_team(mode, i, self.team_mask);
            let color = seat_armor_color(mode, i, self.team_mask, &self.armor_colors);
            self.world.bipeds[i] = spawn_seat(i, team, color, self.helmets[i], self.starts.entries[index]);
            self.world.bipeds[i].armor_parts = self.parts[i];
            self.world.bipeds[i].visor_color = self.visors[i];
            self.world.apply_mp_variant_loadout(i, false);
            self.humans[i].next_start = index + 1;
        }
        true
    }

    fn apply_arena_starts(&mut self, starts: [u8; MAX_PLAYERS]) -> bool {
        if self.world.tick_count != 0 {
            return false;
        }
        for i in 0..self.player_count {
            let idx = starts[i] as usize;
            if idx >= self.starts.len {
                return false;
            }
            for j in 0..i {
                if starts[j] == starts[i] {
                    return false;
                }
            }
        }
        let mode = self.world.mp_config.mode;
        for i in 0..self.player_count {
            let idx = starts[i] as usize;
            let team = seat_team(mode, i, self.team_mask);
            let color = seat_armor_color(mode, i, self.team_mask, &self.armor_colors);
            let mut b = spawn_seat(i, team, color, self.helmets[i], self.starts.entries[idx]);
            b.armor_parts = self.parts[i];
            b.visor_color = self.visors[i];
            let inactive = (self.active_mask & (1 << i)) == 0;
            self.world.bipeds[i] = b;
            self.world.apply_mp_variant_loadout(i, false);
            if inactive {
                self.world.bipeds[i].active = false;
                self.world.bipeds[i].health = 0.0;
            }
            self.humans[i].next_start = idx + 1;
        }
        for i in self.player_count..MAX_PLAYERS {
            self.world.bipeds[i] = Biped::EMPTY;
        }
        true
    }

    /// Pick fresh, well-separated, team-side-correct Live spawn rows for every seat WITHOUT
    /// moving anyone (safe mid-Warmup). Falls back to the seats' current rows if the pool is too small.
    pub fn fresh_arena_starts(&mut self, mut seed: u32) -> [u8; MAX_PLAYERS] {
        let mut out = [0u8; MAX_PLAYERS];
        for i in 0..self.player_count {
            out[i] = self.humans[i].next_start.saturating_sub(1) as u8;
        }
        let mode = self.world.mp_config.mode;
        let mid = self.world.script_vm.mission_id;
        let mut positions = [[0.0f32; 3]; MAX_PLAYERS];
        let mut used_mask = 0u32;
        let mut picked = [0u8; MAX_PLAYERS];
        for i in 0..self.player_count {
            let tf = mode.is_team().then(|| (mid, seat_team(mode, i, self.team_mask)));
            let Some(idx) = self.starts.rated_multi_team(&mut seed, &positions[..i], used_mask, tf) else {
                return out;
            };
            picked[i] = idx as u8;
            positions[i] = self.starts.entries[idx].position;
            if idx < 32 { used_mask |= 1u32 << idx; }
        }
        picked
    }

    /// Enable / disable Warmup rules (no score-limit win, 1 s respawns, no persistent stats).
    pub fn set_warmup(&mut self, on: bool) { self.world.is_warmup = on; }
    pub fn is_warmup(&self) -> bool { self.world.is_warmup }
    /// Current Warmup -> Live reset generation (`0` = never reset).
    pub fn warmup_epoch(&self) -> u8 { self.epoch }

    /// Classify a reset request against the current generation (wrap-aware `u8` compare).
    pub fn live_reset_state(&self, epoch: u8) -> LiveReset {
        let ahead = epoch.wrapping_sub(self.epoch);
        if ahead >= 128 {
            LiveReset::Stale
        } else if ahead == 0 && !self.world.is_warmup {
            LiveReset::Applied
        } else {
            LiveReset::Pending
        }
    }

    fn live_starts_valid(&self, starts: &[u8; MAX_PLAYERS]) -> bool {
        for i in 0..self.player_count {
            if (self.active_mask & (1 << i)) == 0 {
                continue;
            }
            let idx = starts[i] as usize;
            if idx >= self.starts.len || (0..i).any(|j| (self.active_mask & (1 << j)) != 0 && starts[j] == starts[i]) {
                return false;
            }
        }
        true
    }

    /// Deterministic zero-reload Warmup -> Live reset. Returns `false` (and changes nothing) when
    /// `epoch` is stale (`< warmup_epoch()`) or `starts` is invalid for an active seat; returns
    /// `true` without re-running when this epoch is already live (safe for resent `PhaseReset`).
    /// On success: world/score/objective/pickup/vehicle/effect state is cleared
    /// (`World::reset_mp_for_live`), `tick_count = 0`, every seat respawns at `starts` with full
    /// shield / ammo / grenades, per-seat life state and footstep/effect rings are cleared, items are
    /// re-installed, and the RNG / server spawn seed are re-derived from `(seed_nonce, epoch)`.
    pub fn reset_for_live(&mut self, epoch: u8, starts: [u8; MAX_PLAYERS]) -> bool {
        self.reset_for_live_inner(epoch, Some(starts))
    }

    /// Client replica half: same reset but keeps every seat on its current start row; the
    /// authoritative `ArenaCountdown` rows re-seed the poses via `configure_arena`.
    pub(crate) fn reset_for_live_in_place(&mut self, epoch: u8) -> bool {
        self.reset_for_live_inner(epoch, None)
    }

    fn reset_for_live_inner(&mut self, epoch: u8, starts: Option<[u8; MAX_PLAYERS]>) -> bool {
        match self.live_reset_state(epoch) {
            LiveReset::Stale => return false,
            LiveReset::Applied => return true,
            LiveReset::Pending => {}
        }
        let mut rows = [0u8; MAX_PLAYERS];
        for i in 0..MAX_PLAYERS {
            rows[i] = self.humans[i].next_start.saturating_sub(1) as u8;
        }
        let rows = starts.unwrap_or(rows);
        if self.starts.len == 0 || !self.live_starts_valid(&rows) {
            return false;
        }
        let glass = self.world.broken_glass;
        let glass_len = self.world.broken_glass_count as usize;
        let col = self.col.with_broken_glass(&glass[..glass_len]);
        self.world.reset_mp_for_live_with_col(Some(col));
        self.epoch = epoch;
        self.world.rng_state = 0x1357_9BDF ^ (epoch as u32).wrapping_mul(0x9E37_79B9);
        if self.server_seed.is_some() {
            self.server_seed = Some((self.seed_nonce ^ (epoch as u32).wrapping_mul(0x9E37_79B9)).max(1));
        }
        let mode = self.world.mp_config.mode;
        for i in 0..self.player_count {
            let active = (self.active_mask & (1 << i)) != 0;
            let idx = if active { rows[i] as usize } else { (rows[i] as usize).min(self.starts.len - 1) };
            let team = seat_team(mode, i, self.team_mask);
            let color = seat_armor_color(mode, i, self.team_mask, &self.armor_colors);
            let mut b = spawn_seat(i, team, color, self.helmets[i], self.starts.entries[idx]);
            b.armor_parts = self.parts[i];
            b.visor_color = self.visors[i];
            self.world.bipeds[i] = b;
            self.world.apply_mp_variant_loadout(i, false);
            if !active {
                self.world.bipeds[i].active = false;
                self.world.bipeds[i].health = 0.0;
            }
            self.humans[i] = Human { next_start: idx + 1, ..Human::default() };
        }
        for i in self.player_count..MAX_PLAYERS {
            self.world.bipeds[i] = Biped::EMPTY;
            self.humans[i] = Human::default();
        }
        self.footsteps = [0; MAX_PLAYERS];
        self.effects = Default::default();
        // Fresh pickup pool (drops gone, ammo / timers back to retail) and drop-slot cursor.
        for p in &mut self.world.pickups {
            *p = crate::props::SimPickup::EMPTY;
        }
        self.items.install(self.world, col);
        self.items.reset_runtime();
        let pi = self.world.player_index.min(MAX_PLAYERS - 1);
        let kind = {
            let b = &self.world.bipeds[pi];
            b.weapons[(b.active_weapon as usize).min(1)].kind
        };
        self.world.fp_weapon = crate::fp_weapon::FpWeaponController::new(kind);
        true
    }

    /// Reconfigure a dedicated client replica upon receiving `Body::ArenaCountdown`.
    pub fn configure_arena(
        &mut self,
        local_seat: usize,
        player_count: usize,
        active_mask: u8,
        team_mask: u8,
        starts: [u8; MAX_PLAYERS],
        armor_colors: [u8; MAX_PLAYERS],
    ) -> bool {
        if self.world.tick_count != 0
            || !(2..=MAX_PLAYERS).contains(&player_count)
            || local_seat >= player_count
        {
            return false;
        }
        self.arena_mode = true;
        self.player_count = player_count;
        self.active_mask = active_mask;
        self.team_mask = team_mask;
        let cap = pack_format::campaign::MP_COLOR_COUNT as u8;
        for i in 0..MAX_PLAYERS {
            self.armor_colors[i] = armor_colors[i] % cap;
        }
        self.world.player_index = local_seat;
        let mode = self.world.mp_config.mode;
        self.world.mp_config.player_team = seat_team(mode, local_seat, team_mask);
        if mode.is_team() {
            self.world.mp_config.team1_color = 0;
            self.world.mp_config.team2_color = 1;
        } else {
            self.world.mp_config.team1_color = self.armor_colors[0];
            self.world.mp_config.team2_color = self.armor_colors[1];
        }
        self.apply_arena_starts(starts)
    }

    /// Cleanly vacate a seat that disconnected mid-match while >= 2 players remain.
    pub fn deactivate_seat(&mut self, seat: usize) {
        if seat >= self.player_count {
            return;
        }
        let glass = self.world.broken_glass;
        let col = self.col.with_broken_glass(&glass[..self.world.broken_glass_count as usize]);
        self.world.drop_carried_flag(seat, Some(col));
        self.world.clear_biped_vehicle_seats(seat);
        self.active_mask &= !(1 << seat);
        self.bot_mask &= !(1 << seat);
        let b = &mut self.world.bipeds[seat];
        b.active = false;
        b.health = 0.0;
        b.shield = 0.0;
        b.vel = [0.0; 3];
        self.humans[seat].respawn = None;
        self.humans[seat].pickup.prompt = None;
    }

    /// Mark or clear a seat as AI bot-controlled (used by `--bot-backfill`).
    pub fn set_seat_bot(&mut self, seat: usize, is_bot: bool) {
        if seat >= MAX_PLAYERS {
            return;
        }
        if is_bot {
            self.bot_mask |= 1 << seat;
            self.active_mask |= 1 << seat;
        } else {
            self.bot_mask &= !(1 << seat);
        }
        self.world.mp_bot_mask = self.bot_mask;
    }

    /// Spawn a Join-in-Progress human cleanly into `seat` (either an open slot or taking over a bot).
    pub fn spawn_jip_seat(&mut self, seat: usize, team: u8, profile: pack_format::campaign::PlayerProfile) -> bool {
        if seat >= MAX_PLAYERS || self.starts.len == 0 {
            return false;
        }
        let mode = self.world.mp_config.mode;
        let mut others = [[0.0f32; 3]; MAX_PLAYERS];
        let mut other_cnt = 0usize;
        let mut hostiles = [[0.0f32; 3]; MAX_PLAYERS];
        let mut hostile_cnt = 0usize;
        let seat_tm_preview = if mode.is_team() { team & 1 } else { seat as u8 };
        for j in 0..self.player_count {
            if j == seat || (self.active_mask & (1 << j)) == 0 {
                continue;
            }
            let ob = &self.world.bipeds[j];
            if ob.active && ob.health > 0.0 {
                others[other_cnt] = ob.pos;
                other_cnt += 1;
                if !mode.is_team() || ob.team != seat_tm_preview {
                    hostiles[hostile_cnt] = ob.pos;
                    hostile_cnt += 1;
                }
            }
        }
        // Select before replacing a bot or expanding the roster. A failed join
        // must leave both the incumbent and the next spawn roll untouched.
        let mut seed = self.server_seed.unwrap_or(1);
        let jip_tf = mode.is_team().then(|| (self.world.script_vm.mission_id, seat_tm_preview));
        let Some(idx) = self.starts.rated_safe(
            &mut seed,
            &others[..other_cnt],
            &hostiles[..hostile_cnt],
            0,
            self.world,
            self.col,
            jip_tf,
        ) else {
            return false;
        };
        if self.server_seed.is_some() {
            self.server_seed = Some(seed);
        }
        // Drop any carried CTF flag at the outgoing bot/seat's actual position before spawning the JIP human!
        let glass = self.world.broken_glass;
        let col = self.col.with_broken_glass(&glass[..self.world.broken_glass_count as usize]);
        self.world.drop_carried_flag(seat, Some(col));
        self.world.clear_biped_vehicle_seats(seat);
        let cap = pack_format::campaign::MP_COLOR_COUNT as u8;
        let hcap = pack_format::campaign::HELMET_COUNT as u8;
        self.player_count = self.player_count.max(seat + 1);
        self.active_mask |= 1 << seat;
        self.bot_mask &= !(1 << seat);
        if team != 0 {
            self.team_mask |= 1 << seat;
        } else {
            self.team_mask &= !(1 << seat);
        }
        self.armor_colors[seat] = profile.ffa_color % cap;
        self.helmets[seat] = profile.helmet % hcap;
        self.parts[seat] = profile.armor;
        self.visors[seat] = profile.visor_color;
        let mode = self.world.mp_config.mode;
        let seat_tm = seat_team(mode, seat, self.team_mask);
        let color = seat_armor_color(mode, seat, self.team_mask, &self.armor_colors);
        self.world.bipeds[seat] = spawn_seat(seat, seat_tm, color, self.helmets[seat], self.starts.entries[idx]);
        self.world.bipeds[seat].armor_parts = self.parts[seat];
        self.world.bipeds[seat].visor_color = self.visors[seat];
        self.world.apply_mp_variant_loadout(seat, false);
        self.humans[seat] = Human {
            next_start: idx + 1,
            ..Human::default()
        };
        self.footsteps[seat] = 0;
        self.world.mp_bot_mask = self.bot_mask;
        true
    }

    /// Generate fair Normal-difficulty Spartan AI controls for a `--bot-backfill` seat.
    pub fn sample_bot_movement(
        &self,
        seat: usize,
        nav: &[pack_format::PackNavNode],
        cache: &mut i16,
        tick: u32,
    ) -> Movement {
        if seat >= self.player_count || (self.active_mask & (1 << seat)) == 0 {
            return Movement::default();
        }
        let me = &self.world.bipeds[seat];
        if !me.active || me.health <= 0.0 {
            *cache = -1;
            return Movement::default();
        }
        let glass = self.world.broken_glass;
        let col = self
            .col
            .with_broken_glass(&glass[..self.world.broken_glass_count as usize]);
        let mode = self.world.mp_config.mode;
        let obj_plan = self.world.mp_objective_bot_plan(seat);
        let obj_active = obj_plan.role != crate::objective::BotObjectiveRole::None;
        let active_hill = if mode.is_koth() {
            Some(self.world.mp_objective.active_hill(self.world.script_vm.mission_id))
        } else {
            None
        };
        // Pre-check whether a close ground threat is right in front of this bot (ground CQB takes priority over sky AA!).
        let mut has_close_ground = false;
        for j in 0..self.player_count {
            if j == seat || (self.active_mask & (1 << j)) == 0 {
                continue;
            }
            let them = &self.world.bipeds[j];
            if !them.active || them.health <= 0.0 || (mode.is_team() && them.team == me.team) {
                continue;
            }
            if them.active_camo_ticks > 0 && them.fire_anim_ticks == 0 {
                continue;
            }
            let in_ban = self.world.biped_vehicle(j).is_some_and(|(vi, _)| {
                self.world.vehicles[vi].kind == crate::vehicle::VehicleKind::Banshee
            });
            if !in_ban {
                let (dx, dy, dz) = (them.pos[0] - me.pos[0], them.pos[1] - me.pos[1], them.pos[2] - me.pos[2]);
                if dx * dx + dy * dy + dz * dz <= 10.5 * 10.5 {
                    has_close_ground = true;
                    break;
                }
            }
        }
        let my_wk = me.weapons[(me.active_weapon as usize).min(1)].kind;
        let aa_w_bonus = |wk: crate::WeaponKind, d: f32| -> f32 {
            match wk {
                crate::WeaponKind::SniperRifle | crate::WeaponKind::RocketLauncher => -24.0,
                crate::WeaponKind::Pistol
                | crate::WeaponKind::AssaultRifle
                | crate::WeaponKind::PlasmaRifle => -8.0,
                _ if d <= 14.0 => 0.0,
                _ => 32.0,
            }
        };

        let mut best_target: Option<(usize, f32, f32, bool)> = None;
        for j in 0..self.player_count {
            if j == seat || (self.active_mask & (1 << j)) == 0 {
                continue;
            }
            let them = &self.world.bipeds[j];
            if !them.active || them.health <= 0.0 {
                continue;
            }
            if mode.is_team() && them.team == me.team {
                continue;
            }
            let j_veh_vi = self.world.biped_vehicle(j).map(|(vi, _)| vi);
            let j_ban_vi = j_veh_vi.filter(|&vi| {
                self.world.vehicles[vi].kind == crate::vehicle::VehicleKind::Banshee
            });
            let j_koth_veh_holder = mode.is_koth()
                && j_veh_vi.is_some()
                && (obj_plan.priority_enemy == Some(j)
                    || active_hill.is_some_and(|h| h.contains_point(them.pos)));
            let t_pt = j_veh_vi.map_or(them.eye_pos(), |vi| self.world.vehicles[vi].com_world());
            let dx = t_pt[0] - me.pos[0];
            let dy = t_pt[1] - me.pos[1];
            let dz = t_pt[2] - me.pos[2];
            let d2 = dx * dx + dy * dy + dz * dz;
            // Respect Active Camo stealth identically to Offline bots: cloaked targets
            // stay hidden beyond close bump range (`3.5 wu`) unless actively firing (vehicle hulls are never cloaked).
            if j_veh_vi.is_none() && them.active_camo_ticks > 0 && them.fire_anim_ticks == 0 && d2 > 3.5 * 3.5 {
                continue;
            }
            let vis = collision::has_line_of_sight(me.eye_pos(), t_pt, col);
            // Objective target priority: enemy CTF carrier, carrier pursuers/blockers, base campers, or KotH holder!
            let mut score_d2 = d2;
            if j_koth_veh_holder {
                // Aggressively focus-fire any armored vehicle (Warthog/Ghost/Scorpion/Banshee) holding the active hill!
                score_d2 *= 0.06;
            } else if obj_plan.priority_enemy == Some(j) {
                score_d2 *= 0.16;
            } else if mode == MpMode::CaptureTheFlag {
                let eflag = self.world.mp_objective.flags[1 - (me.team as usize).min(1)];
                if eflag.state == halo_net::play::objective::FLAG_CARRIED
                    && (eflag.carrier as usize) < crate::MAX_BIPEDS
                    && eflag.carrier as usize != seat
                {
                    let cpos = self.world.bipeds[eflag.carrier as usize].pos;
                    let (cdx, cdy, cdz) = (them.pos[0] - cpos[0], them.pos[1] - cpos[1], them.pos[2] - cpos[2]);
                    if cdx * cdx + cdy * cdy + cdz * cdz <= 16.0 * 16.0 {
                        score_d2 *= 0.32;
                    }
                }
            } else if active_hill.is_some_and(|h| h.contains_point(them.pos)) {
                score_d2 *= 0.35;
            }
            // Smart Anti-Air distribution: deterministically assign at most 1-2 best-equipped unobstructed bots
            // to engage a player-piloted Banshee in the sky so the rest keep playing ground combat & objectives
            // (lifted completely if that Banshee is actively controlling the KotH hill!).
            if j_ban_vi.is_some() && !j_koth_veh_holder {
                let d_me = crate::sqrtf_approx(d2);
                let my_aa_score = d_me + aa_w_bonus(my_wk, d_me) + if has_close_ground { 24.0 } else { 0.0 };
                let mut squad_bots = 1u32;
                let mut better_aa = 0u32;
                for k in 0..self.player_count {
                    if k == seat || (self.bot_mask & (1 << k)) == 0 || (self.active_mask & (1 << k)) == 0 {
                        continue;
                    }
                    let ob = &self.world.bipeds[k];
                    if !ob.active || ob.health <= 0.0 || (mode.is_team() && ob.team != me.team) {
                        continue;
                    }
                    squad_bots += 1;
                    if !collision::has_line_of_sight(ob.eye_pos(), t_pt, col) {
                        continue;
                    }
                    let (odx, ody, odz) = (t_pt[0] - ob.pos[0], t_pt[1] - ob.pos[1], t_pt[2] - ob.pos[2]);
                    let od = crate::sqrtf_approx(odx * odx + ody * ody + odz * odz);
                    let owk = ob.weapons[(ob.active_weapon as usize).min(1)].kind;
                    let o_score = od + aa_w_bonus(owk, od);
                    if o_score + 0.05 < my_aa_score || ((o_score - my_aa_score).abs() <= 0.05 && k < seat) {
                        better_aa += 1;
                    }
                }
                let max_aa = if squad_bots >= 3 { 2u32 } else { 1u32 };
                let cqb_only = !matches!(
                    my_wk,
                    crate::WeaponKind::SniperRifle
                        | crate::WeaponKind::RocketLauncher
                        | crate::WeaponKind::Pistol
                        | crate::WeaponKind::AssaultRifle
                        | crate::WeaponKind::PlasmaRifle
                ) && d_me > 14.0;
                if vis && better_aa < max_aa && !has_close_ground && !cqb_only && d_me <= 72.0 {
                    let mult = if matches!(my_wk, crate::WeaponKind::SniperRifle | crate::WeaponKind::RocketLauncher) {
                        0.10
                    } else {
                        0.24
                    };
                    score_d2 *= mult;
                } else if d_me > 14.0 {
                    // Hard squad AA cap (matches offline `ai.rs`): keep excess & CQB bots focused on ground combat/objectives!
                    continue;
                } else {
                    score_d2 *= 4.50;
                }
            }
            let better = match best_target {
                None => true,
                Some((_, bscore, _, bvis)) => (vis && !bvis) || (vis == bvis && score_d2 < bscore),
            };
            if better {
                best_target = Some((j, score_d2, d2, vis));
            }
        }
        use crate::objective::BotObjectiveRole;
        let carrying_flag = self.world.mp_objective.is_carrying_objective_weapon(seat);
        let cur_w = me.weapons[(me.active_weapon as usize).min(1)];
        let other_w = me.weapons[1 - (me.active_weapon as usize).min(1)];
        let out_of_ammo = cur_w.mag_ammo == 0 && cur_w.reserve_ammo == 0;
        let other_has_ammo = other_w.mag_ammo > 0 || other_w.reserve_ammo > 0;
        let my_tier = crate::ai::mp_weapon_tier(cur_w.kind as u8);

        // 0. Seated vehicle AI parity (Warthog Gunner aims/fires LAAG with Banshee lead; dismounts cleanly
        //    if driver leaves/dies or is hostile; never hogs empty/non-gunner seats away from humans!).
        if let Some((vi, role)) = self.world.biped_vehicle(seat) {
            let v = &self.world.vehicles[vi];
            let drv = v.seats[0];
            let allied_driver = drv >= 0
                && (drv as usize) < self.player_count
                && (self.active_mask & (1 << drv as usize)) != 0
                && self.world.bipeds[drv as usize].active
                && self.world.bipeds[drv as usize].health > 0.0
                && mode.is_team()
                && self.world.bipeds[drv as usize].team == me.team;
            if role == crate::vehicle::SeatRole::Gunner
                && v.kind == crate::vehicle::VehicleKind::Warthog
                && allied_driver
            {
                if let Some((ti, _, _, vis)) = best_target {
                    if vis {
                        let t_veh = self.world.biped_vehicle(ti).map(|(bvi, _)| bvi);
                        let mut tpos = t_veh.map_or(self.world.bipeds[ti].eye_pos(), |bvi| {
                            self.world.vehicles[bvi].com_world()
                        });
                        let raw_dx = tpos[0] - me.pos[0];
                        let raw_dy = tpos[1] - me.pos[1];
                        let raw_dz = tpos[2] - (me.pos[2] + 0.35);
                        let raw_d = crate::sqrtf_approx(raw_dx * raw_dx + raw_dy * raw_dy + raw_dz * raw_dz).max(0.1);
                        if let Some(bvi) = t_veh {
                            let vv = self.world.vehicles[bvi].vel;
                            let t_lead = (raw_d / 24.0).clamp(0.0, 0.85) * 0.72;
                            tpos = [tpos[0] + vv[0] * t_lead, tpos[1] + vv[1] * t_lead, tpos[2] + vv[2] * t_lead];
                        }
                        let gdx = tpos[0] - me.pos[0];
                        let gdy = tpos[1] - me.pos[1];
                        let gdz = tpos[2] - (me.pos[2] + 0.35);
                        let gdist_xy = crate::sqrtf_approx(gdx * gdx + gdy * gdy).max(0.01);
                        let mut g_ang = crate::lib_atan2(gdy, gdx) - me.yaw;
                        while g_ang > core::f32::consts::PI { g_ang -= core::f32::consts::TAU; }
                        while g_ang < -core::f32::consts::PI { g_ang += core::f32::consts::TAU; }
                        let g_pitch = crate::lib_atan2(gdz, gdist_xy) - me.pitch;
                        let max_r = if t_veh.is_some() { 38.0f32 } else { 24.0f32 };
                        let burst = (tick + seat as u32 * 5) % 24 < 12;
                        return Movement {
                            yaw: (g_ang * 850.0).clamp(-96.0, 96.0) as i8,
                            pitch: (g_pitch * 900.0).clamp(-80.0, 80.0) as i8,
                            fire: burst && g_ang.abs() < 0.25 && g_pitch.abs() < 0.30 && raw_d < max_r,
                            ..Movement::default()
                        };
                    }
                }
                return Movement::default();
            }
            return Movement { use_action: true, ..Movement::default() };
        }

        let flag_blocker = carrying_flag
            .then(|| best_target.filter(|&(_, _, d2, vis)| vis && d2 < 1.35 * 1.35))
            .flatten();
        let tps = &self.world.teleporters[..(self.world.teleporter_count as usize).min(crate::MAX_TELEPORTERS)];
        let mission_id = self.world.script_vm.mission_id;
        let is_bc = mission_id == pack_format::campaign::BATTLE_CREEK_MISSION_ID;
        let route_mp_goal = |from: [f32; 3], goal: [f32; 3], cache: &mut i16| -> [f32; 3] {
            if !nav.is_empty() {
                crate::ai::compute_nav_waypoint_full(from, goal, nav, &[], tps, cache, col)
            } else if is_bc {
                crate::ai::route_battlecreek_waypoint(from, goal)
            } else {
                goal
            }
        };

        let obj_no_detour = carrying_flag
            || matches!(
                obj_plan.role,
                BotObjectiveRole::CtfCarryHome
                    | BotObjectiveRole::CtfReturnDropped
                    | BotObjectiveRole::KothHoldHill
                    | BotObjectiveRole::OddballHold
                    | BotObjectiveRole::OddballChase
            );
        let escort_busy = matches!(
            obj_plan.role,
            BotObjectiveRole::CtfEscortCarrier | BotObjectiveRole::CtfDefendHome
        ) && obj_plan.priority_enemy.is_some();

        // 1. Incoming speeding hostile vehicle evasion (Warthog/Ghost/Scorpion dodge + jump, parity with offline `ai.rs`)
        let mut dodge_goal: Option<[f32; 3]> = None;
        let mut dodge_jump = false;
        for v in &self.world.vehicles {
            if !v.active
                || matches!(
                    v.kind,
                    crate::vehicle::VehicleKind::Pelican | crate::vehicle::VehicleKind::CovenantDropship
                )
            {
                continue;
            }
            let drv = v.seats[0];
            if drv >= 0
                && (drv as usize) < self.player_count
                && mode.is_team()
                && self.world.bipeds[drv as usize].team == me.team
            {
                continue;
            }
            let vspd = crate::sqrtf_approx(v.vel[0] * v.vel[0] + v.vel[1] * v.vel[1]);
            if vspd < 1.8 {
                continue;
            }
            let (rx, ry, rz) = (me.pos[0] - v.pos[0], me.pos[1] - v.pos[1], me.pos[2] - v.pos[2]);
            let dist = crate::sqrtf_approx(rx * rx + ry * ry);
            if dist < 0.3 || dist > 13.5 || rz.abs() > 2.4 {
                continue;
            }
            let (vx_u, vy_u) = (v.vel[0] / vspd, v.vel[1] / vspd);
            let fwd_proj = rx * vx_u + ry * vy_u;
            let lat_off = rx * (-vy_u) + ry * vx_u;
            if fwd_proj > -0.4 && lat_off.abs() < 3.0 {
                let side_sign = if lat_off >= 0.0 { 1.0f32 } else { -1.0f32 };
                dodge_goal = Some([
                    me.pos[0] + (-vy_u * side_sign) * 4.5,
                    me.pos[1] + (vx_u * side_sign) * 4.5,
                    me.pos[2],
                ]);
                dodge_jump = dist < 6.5 && me.on_ground;
                break;
            }
        }

        // 2. Allied human Warthog Gunner boarding on Blood Gulch team modes (parity with offline `ai.rs` 4B)
        let mut hog_board_goal: Option<[f32; 3]> = None;
        let mut want_board_hog = false;
        if !obj_no_detour
            && dodge_goal.is_none()
            && mode.is_team()
            && matches!(
                mission_id,
                pack_format::campaign::BLOOD_GULCH_MISSION_ID
                    | pack_format::campaign::SIDEWINDER_MISSION_ID
            )
        {
            let mut best_hog: Option<([f32; 3], f32)> = None;
            for v in &self.world.vehicles {
                if !v.active
                    || v.kind != crate::vehicle::VehicleKind::Warthog
                    || v.health < 110.0
                    || v.is_flipped()
                    || v.seats[1] >= 0
                {
                    continue;
                }
                let drv = v.seats[0];
                if drv >= 0
                    && (drv as usize) < self.player_count
                    && (self.bot_mask & (1 << drv as usize)) == 0
                    && self.world.bipeds[drv as usize].team == me.team
                {
                    let (dx, dy, dz) = (v.pos[0] - me.pos[0], v.pos[1] - me.pos[1], v.pos[2] - me.pos[2]);
                    let d2 = dx * dx + dy * dy + dz * dz;
                    if d2 < 12.5 * 12.5 && best_hog.map_or(true, |(_, bd)| d2 < bd) {
                        best_hog = Some((v.pos, d2));
                    }
                }
            }
            if let Some((vp, d2)) = best_hog {
                hog_board_goal = Some(vp);
                if d2 <= 2.65 * 2.65 {
                    want_board_hog = true;
                }
            }
        }

        // 3. Floor Weapon / Overshield / Active Camo / Health Pack seeking & authoritative `[USE]` weapon swap
        //    (parity with offline `ai.rs` §9 — uses the exact same `Items::step` rules as humans!).
        let mut want_pickup_use = false;
        if !carrying_flag && !obj_no_detour && !want_board_hog {
            if let Some(pid) = self.humans[seat].pickup.prompt {
                let pk = self.world.pickups[pid as usize];
                if pk.active && pk.is_weapon {
                    let pt = crate::ai::mp_weapon_tier(pk.subtype);
                    let pk_has_ammo = pk.ammo_loaded > 0 || pk.ammo_reserve > 0;
                    if pk_has_ammo && (pt > my_tier || (out_of_ammo && !other_has_ammo)) {
                        want_pickup_use = true;
                    }
                }
            }
        }
        let mut pickup_goal: Option<[f32; 3]> = None;
        let enemy_very_close = best_target.is_some_and(|(_, _, d2, vis)| vis && d2 < 5.5 * 5.5);
        if !carrying_flag
            && !obj_no_detour
            && dodge_goal.is_none()
            && hog_board_goal.is_none()
            && !enemy_very_close
            && !want_pickup_use
        {
            use pack_format::prop_pack::{
                EQIP_SUB_ACTIVE_CAMO, EQIP_SUB_HEALTH_PACK, EQIP_SUB_OVERSHIELD,
            };
            let is_tight_indoor = matches!(
                mission_id,
                pack_format::campaign::CHILL_OUT_MISSION_ID
                    | pack_format::campaign::WIZARD_MISSION_ID
                    | pack_format::campaign::DAMNATION_MISSION_ID
            );
            let max_pk_dz = if is_tight_indoor { 0.55f32 } else { 1.8f32 };
            let max_pk_d2 = if obj_plan.commit_to_goal || escort_busy {
                3.2 * 3.2
            } else if is_tight_indoor {
                5.5 * 5.5
            } else {
                11.0 * 11.0
            };
            let mut best_pk: Option<([f32; 3], f32, u8)> = None;
            for pid in self.items.ids() {
                let pk = self.world.pickups[pid];
                if !pk.active || pk.respawn_ticks > 0 {
                    continue;
                }
                if (pk.pos[2] - me.pos[2]).abs() > max_pk_dz {
                    continue;
                }
                let (dx, dy) = (pk.pos[0] - me.pos[0], pk.pos[1] - me.pos[1]);
                let d2 = dx * dx + dy * dy;
                if d2 > max_pk_d2 {
                    continue;
                }
                let prio: u8 = if pk.is_weapon {
                    if !crate::props::can_swap(me, &pk) || (pk.ammo_loaded == 0 && pk.ammo_reserve == 0) {
                        0
                    } else {
                        let pt = crate::ai::mp_weapon_tier(pk.subtype);
                        if pt > my_tier {
                            pt
                        } else if out_of_ammo && !other_has_ammo {
                            3
                        } else {
                            0
                        }
                    }
                } else if pk.subtype == EQIP_SUB_OVERSHIELD && me.max_shield > 0.0 && me.shield <= me.max_shield + 1.0 {
                    5
                } else if pk.subtype == EQIP_SUB_ACTIVE_CAMO && me.active_camo_ticks == 0 {
                    5
                } else if pk.subtype == EQIP_SUB_HEALTH_PACK && me.health < 55.0 {
                    4
                } else {
                    0
                };
                if prio == 0 {
                    continue;
                }
                if collision::check_wall_segment(me.pos, pk.pos, col).is_some() {
                    continue;
                }
                if best_pk.map_or(true, |(_, bd2, bp)| prio > bp || (prio == bp && d2 < bd2)) {
                    best_pk = Some((pk.pos, d2, prio));
                }
            }
            if let Some((ppos, _, _)) = best_pk {
                pickup_goal = Some(ppos);
            }
        }

        let mut support_fighting_threat = false;
        let (move_goal, visible, aim_pos, can_shoot) = if let Some(dg) = dodge_goal {
            if let Some((ti, _, _, vis)) = best_target {
                let them = &self.world.bipeds[ti];
                (dg, vis, if vis { them.pos } else { dg }, vis)
            } else {
                (dg, false, dg, false)
            }
        } else if let Some(hg) = hog_board_goal {
            let g = route_mp_goal(me.pos, hg, cache);
            if let Some((ti, _, _, vis)) = best_target {
                let them = &self.world.bipeds[ti];
                (g, vis, if vis { them.pos } else { hg }, vis)
            } else {
                (g, false, hg, false)
            }
        } else if let Some((ti, _, _, _)) = flag_blocker {
            let them = &self.world.bipeds[ti];
            (them.pos, true, them.pos, false)
        } else if carrying_flag || obj_plan.role == BotObjectiveRole::CtfReturnDropped {
            let og = obj_plan.goal;
            let g = route_mp_goal(me.pos, og, cache);
            if let Some((ti, _, _, vis)) = best_target {
                let them = &self.world.bipeds[ti];
                if !carrying_flag && vis {
                    (g, true, them.pos, true)
                } else {
                    (g, false, og, false)
                }
            } else {
                (g, false, og, false)
            }
        } else if obj_plan.role == BotObjectiveRole::KothHoldHill {
            // Inside active KotH hill: stay anchored inside the hill polygon while dueling attackers!
            let g = obj_plan.goal;
            if let Some((ti, _, _, vis)) = best_target {
                let them = &self.world.bipeds[ti];
                (g, vis, them.pos, vis)
            } else {
                (g, false, g, false)
            }
        } else if let Some(pg) = pickup_goal {
            let g = route_mp_goal(me.pos, pg, cache);
            if let Some((ti, _, _, vis)) = best_target {
                let them = &self.world.bipeds[ti];
                (g, vis, if vis { them.pos } else { g }, vis)
            } else {
                (g, false, g, false)
            }
        } else if let Some((ti, _, d2, vis)) = best_target {
            let them = &self.world.bipeds[ti];
            // In CTF & KotH, keep moving toward objective goal while shooting unless in immediate CQB (< 4.2 wu),
            // OR when an escort/base-defender spots a threat to our carrier/base (fight & clear them aggressively!).
            support_fighting_threat = matches!(
                obj_plan.role,
                BotObjectiveRole::CtfEscortCarrier | BotObjectiveRole::CtfDefendHome
            ) && vis
                && (obj_plan.priority_enemy == Some(ti) || d2 <= 18.0 * 18.0);
            let push_obj = obj_active
                && !support_fighting_threat
                && (!vis || (obj_plan.commit_to_goal && d2 > 4.2 * 4.2));
            let nav_dst = if push_obj { obj_plan.goal } else { them.pos };
            let g = if vis && !push_obj {
                them.pos
            } else {
                route_mp_goal(me.pos, nav_dst, cache)
            };
            (g, vis, them.pos, vis)
        } else if obj_active {
            let og = obj_plan.goal;
            let g = route_mp_goal(me.pos, og, cache);
            (g, false, og, false)
        } else if let Some(cp) = crate::ai::mp_control_point(mission_id, ((tick / 210) as usize + seat * 3) as u8) {
            // Slayer patrol when all opponents are currently respawning (parity with offline `ai.rs`)!
            let g = route_mp_goal(me.pos, cp, cache);
            (g, false, g, false)
        } else {
            return Movement::default();
        };

        // Decouple aim direction (aim at visible threat when shooting, else look along movement route)
        // from movement stick (`forward`/`right` projected into facing frame) so bots can push onto
        // hills and flags while accurately shooting enemies (including ALL vehicles with center-of-mass + lead!).
        let target_veh_vi = best_target.and_then(|(ti, _, _, vis)| {
            if !vis {
                return None;
            }
            self.world.biped_vehicle(ti).map(|(vi, _)| vi)
        });
        let target_ban_vi = target_veh_vi
            .filter(|&vi| self.world.vehicles[vi].kind == crate::vehicle::VehicleKind::Banshee);
        let target_is_koth_veh = mode.is_koth()
            && best_target.is_some_and(|(ti, _, _, vis)| {
                vis && target_veh_vi.is_some()
                    && (obj_plan.priority_enemy == Some(ti)
                        || active_hill.is_some_and(|h| h.contains_point(self.world.bipeds[ti].pos)))
            });
        let eff_aim_pos = if let Some(vvi) = target_veh_vi {
            let v = &self.world.vehicles[vvi];
            let com = v.com_world();
            let (bdx, bdy, bdz) = (com[0] - me.pos[0], com[1] - me.pos[1], com[2] - me.pos[2]);
            let bd = crate::sqrtf_approx(bdx * bdx + bdy * bdy + bdz * bdz);
            let lead_t = match cur_w.kind {
                crate::WeaponKind::RocketLauncher | crate::WeaponKind::Needler => (bd / 14.5).clamp(0.0, 0.95) * 0.72,
                crate::WeaponKind::SniperRifle => (bd / 60.0).clamp(0.0, 0.45) * 0.75,
                _ => 0.08,
            };
            [com[0] + v.vel[0] * lead_t, com[1] + v.vel[1] * lead_t, com[2] + v.vel[2] * lead_t]
        } else {
            aim_pos
        };
        let adx = eff_aim_pos[0] - me.pos[0];
        let ady = eff_aim_pos[1] - me.pos[1];
        let adist = crate::sqrtf_approx(adx * adx + ady * ady).max(0.01);
        let mut angle = crate::lib_atan2(ady, adx) - me.yaw;
        while angle > core::f32::consts::PI {
            angle -= core::f32::consts::TAU;
        }
        while angle < -core::f32::consts::PI {
            angle += core::f32::consts::TAU;
        }
        let aim_dz = if target_veh_vi.is_some() {
            eff_aim_pos[2] - me.eye_pos()[2]
        } else {
            eff_aim_pos[2] - me.pos[2] - 0.12
        };
        let mut desired_pitch = crate::lib_atan2(aim_dz, adist) - me.pitch;
        let dist_3d = crate::sqrtf_approx(adx * adx + ady * ady + aim_dz * aim_dz);

        let mdx = move_goal[0] - me.pos[0];
        let mdy = move_goal[1] - me.pos[1];
        let mdist = crate::sqrtf_approx(mdx * mdx + mdy * mdy).max(0.01);
        let (sy, cy) = crate::sim_sin_cos(me.yaw);
        let force_project_goal = dodge_goal.is_some() || hog_board_goal.is_some() || pickup_goal.is_some();
        let (mut fwd_stick, mut right_stick) = if me.on_ladder {
            // Actively climb ladders smoothly when touching climbable surfaces (parity with offline `ai.rs`)!
            (if move_goal[2] >= me.pos[2] - 0.15 { 112i8 } else { -96i8 }, 0i8)
        } else if force_project_goal && mdist > 0.35 {
            let lf = (mdx * cy + mdy * sy) / mdist;
            let lr = (mdx * sy - mdy * cy) / mdist;
            ((lf * 118.0).clamp(-118.0, 118.0) as i8, (lr * 118.0).clamp(-118.0, 118.0) as i8)
        } else if obj_plan.role == BotObjectiveRole::KothHoldHill {
            // Hold ground inside the active KotH hill: gently strafe only if it keeps us inside the hill!
            let s_dir = if ((tick / 32 + seat as u32) & 1) == 0 { 1.0f32 } else { -1.0f32 };
            let probe = [me.pos[0] + sy * s_dir * 0.85, me.pos[1] - cy * s_dir * 0.85];
            let can_strafe = active_hill.is_some_and(|h| h.contains_point_2d(probe[0], probe[1], -0.25));
            if visible && can_strafe {
                (0i8, if s_dir > 0.0 { 72 } else { -72 })
            } else if mdist > 0.75 {
                let lf = (mdx * cy + mdy * sy) / mdist;
                let lr = (mdx * sy - mdy * cy) / mdist;
                ((lf * 92.0).clamp(-100.0, 100.0) as i8, (lr * 92.0).clamp(-100.0, 100.0) as i8)
            } else {
                (0, 0)
            }
        } else if can_shoot && obj_active && obj_plan.commit_to_goal && !support_fighting_threat && mdist > 1.2 {
            // Move-and-shoot toward objective waypoint projected into our aim frame!
            let lf = (mdx * cy + mdy * sy) / mdist;
            let lr = (mdx * sy - mdy * cy) / mdist;
            ((lf * 114.0).clamp(-114.0, 114.0) as i8, (lr * 105.0).clamp(-105.0, 105.0) as i8)
        } else if !visible
            && matches!(obj_plan.role, BotObjectiveRole::CtfEscortCarrier | BotObjectiveRole::CtfDefendHome)
            && mdist < 1.35
        {
            // Hold overwatch / base-guard position crisply instead of orbiting the marker!
            (0, 0)
        } else {
            let strafe: i8 = if visible && (adist < 8.0 || support_fighting_threat || target_ban_vi.is_some()) {
                if ((tick / 35 + seat as u32) & 1) == 0 { 80 } else { -80 }
            } else {
                0
            };
            let fwd: i8 = if visible && (adist < 2.2 || target_ban_vi.is_some()) {
                0
            } else if angle.abs() > 1.1 {
                32
            } else {
                112
            };
            (fwd, strafe)
        };

        // CTF friendly flag-carrier right-of-way: sidestep out of the carrier's lane so teammates never body-block!
        if mode == MpMode::CaptureTheFlag && !carrying_flag && !(visible && adist < 3.2) {
            let eflag = self.world.mp_objective.flags[1 - (me.team as usize).min(1)];
            if eflag.state == halo_net::play::objective::FLAG_CARRIED
                && (eflag.carrier as usize) < self.player_count
                && eflag.carrier as usize != seat
            {
                let cb = &self.world.bipeds[eflag.carrier as usize];
                if cb.active && cb.health > 0.0 && (me.pos[2] - cb.pos[2]).abs() < 1.35 {
                    let (ox, oy) = (me.pos[0] - cb.pos[0], me.pos[1] - cb.pos[1]);
                    let od2 = ox * ox + oy * oy;
                    if od2 > 1e-4 && od2 < 2.1 * 2.1 {
                        let od = crate::sqrtf_approx(od2);
                        let (ux, uy) = (ox / od, oy / od);
                        let lf = ux * cy + uy * sy;
                        let lr = ux * sy - uy * cy;
                        fwd_stick = ((fwd_stick as f32) * 0.35 + lf * 95.0).clamp(-110.0, 110.0) as i8;
                        right_stick = ((right_stick as f32) * 0.35 + lr * 105.0).clamp(-110.0, 110.0) as i8;
                    }
                }
            }
        }

        // Wall/corner stuck recovery (parity with offline `ai.rs`): sidestep, jump, and refresh nav node when stalled.
        let mut stuck_jump = false;
        if !visible
            && me.on_ground
            && !me.on_ladder
            && fwd_stick.abs() > 40
            && (me.vel[0] * me.vel[0] + me.vel[1] * me.vel[1]) < 0.20
            && tick > 10
        {
            right_stick = if ((tick / 16 + seat as u32) & 1) == 0 { 96 } else { -96 };
            stuck_jump = (tick % 18) == 0;
            if (tick % 16) == 0 {
                *cache = -1;
            }
        }

        // Bottomless-chasm cliff guard (parity with offline `ai.rs`): never let online `--bot-backfill`
        // bots strafe or walk off Damnation's hydro chasm into the void!
        if me.on_ground && !me.on_ladder && !col.tris.is_empty() && (fwd_stick != 0 || right_stick != 0) {
            let fn_s = (fwd_stick as f32) / 127.0;
            let rn_s = (right_stick as f32) / 127.0;
            let wx = cy * fn_s + sy * rn_s;
            let wy = sy * fn_s - cy * rn_s;
            let wl = crate::sqrtf_approx(wx * wx + wy * wy);
            if wl > 0.15 {
                let (ux, uy) = (wx / wl, wy / wl);
                let bsp_only = col.without_props();
                let is_abyss = |dx: f32, dy: f32| -> bool {
                    let px = me.pos[0] + dx * 0.85;
                    let py = me.pos[1] + dy * 0.85;
                    if collision::check_wall_segment(me.pos, [px, py, me.pos[2]], bsp_only).is_some() {
                        return false;
                    }
                    collision::raycast_world([px, py, me.pos[2] + 1.35], [0.0, 0.0, -1.0], 6.00, bsp_only).is_none()
                };
                if is_abyss(ux, uy) {
                    let cands = [(-uy, ux), (uy, -ux), (-ux, -uy)];
                    let mut safe = (-ux, -uy);
                    for &(cx, cy_c) in &cands {
                        if !is_abyss(cx, cy_c) {
                            safe = (cx, cy_c);
                            break;
                        }
                    }
                    let lf = safe.0 * cy + safe.1 * sy;
                    let lr = safe.0 * sy - safe.1 * cy;
                    fwd_stick = (lf * 100.0).clamp(-100.0, 100.0) as i8;
                    right_stick = (lr * 100.0).clamp(-100.0, 100.0) as i8;
                    *cache = -1;
                }
            }
        }

        // Smart variant & range weapon switching (Shotty Snipers CQB/range, Rocket self-blast safety, Anti-Air, empty mag)
        let smart_swap = !carrying_flag
            && me.reload_timer == 0
            && other_has_ammo
            && other_w.kind != cur_w.kind
            && (out_of_ammo
                || (visible
                    && cur_w.kind == crate::WeaponKind::RocketLauncher
                    && adist < 3.8
                    && other_w.kind != crate::WeaponKind::RocketLauncher)
                || (visible
                    && cur_w.kind == crate::WeaponKind::SniperRifle
                    && adist < 5.5
                    && matches!(
                        other_w.kind,
                        crate::WeaponKind::Shotgun
                            | crate::WeaponKind::AssaultRifle
                            | crate::WeaponKind::Pistol
                            | crate::WeaponKind::PlasmaRifle
                            | crate::WeaponKind::Needler
                    ))
                || (visible
                    && cur_w.kind == crate::WeaponKind::Shotgun
                    && adist > 11.5
                    && matches!(
                        other_w.kind,
                        crate::WeaponKind::SniperRifle
                            | crate::WeaponKind::Pistol
                            | crate::WeaponKind::AssaultRifle
                            | crate::WeaponKind::RocketLauncher
                            | crate::WeaponKind::PlasmaRifle
                    ))
                || (target_veh_vi.is_some()
                    && adist >= 4.2
                    && cur_w.kind != crate::WeaponKind::RocketLauncher
                    && other_w.kind == crate::WeaponKind::RocketLauncher)
                || (target_veh_vi.is_some()
                    && matches!(
                        cur_w.kind,
                        crate::WeaponKind::Shotgun | crate::WeaponKind::PlasmaPistol | crate::WeaponKind::Needler
                    )
                    && dist_3d > 14.0
                    && matches!(
                        other_w.kind,
                        crate::WeaponKind::SniperRifle
                            | crate::WeaponKind::RocketLauncher
                            | crate::WeaponKind::Pistol
                            | crate::WeaponKind::AssaultRifle
                            | crate::WeaponKind::PlasmaRifle
                    )));

        // Fair grenade throwing (Frag & Plasma): mid-range visible enemies when clear of friendly teammates!
        // Escalate strongly against enemy vehicles (especially vehicles controlling an active KotH hill).
        let (gren_min_d, gren_max_d, gren_period, gren_seed) = if target_is_koth_veh {
            (3.5f32, 18.0f32, 45u32, 17u32)
        } else if target_veh_vi.is_some() {
            (3.8f32, 15.5f32, 75u32, 29u32)
        } else {
            (4.2f32, 13.5f32, 150u32, 37u32)
        };
        let ban_too_high = target_ban_vi.is_some() && aim_dz > if target_is_koth_veh { 5.5 } else { 2.0 };
        let mut want_grenade = false;
        if !carrying_flag
            && visible
            && can_shoot
            && !ban_too_high
            && me.grenade_cd == 0
            && (me.grenades > 0 || me.plasma_grenades > 0)
            && adist >= gren_min_d
            && adist <= gren_max_d
            && angle.abs() < if target_is_koth_veh { 0.34 } else { 0.25 }
            && (tick + seat as u32 * gren_seed) % gren_period == 0
        {
            let mut ally_near_blast = false;
            if mode.is_team() {
                for k in 0..self.player_count {
                    if k == seat || (self.active_mask & (1 << k)) == 0 {
                        continue;
                    }
                    let ob = &self.world.bipeds[k];
                    if ob.active && ob.health > 0.0 && ob.team == me.team {
                        let (gx, gy, gz) = (ob.pos[0] - eff_aim_pos[0], ob.pos[1] - eff_aim_pos[1], ob.pos[2] - eff_aim_pos[2]);
                        if gx * gx + gy * gy + gz * gz < 3.2 * 3.2 {
                            ally_near_blast = true;
                            break;
                        }
                    }
                }
            }
            want_grenade = !ally_near_blast;
        }
        if want_grenade && target_veh_vi.is_some() {
            // Pitch up for ballistic gravity compensation so grenades thrown at 10-18 wu land on the vehicle!
            let use_plasma = (me.selected_grenade == 1 && me.plasma_grenades > 0) || me.grenades == 0;
            let throw_spd = if use_plasma { 8.4f32 } else { 9.2f32 };
            let g_grav = if use_plasma { crate::GRAVITY * 0.65 } else { crate::GRAVITY * 0.52 };
            let t_flight = (adist / throw_spd).clamp(0.25, 2.0);
            let want_vz = ((aim_dz / t_flight) - 0.5 * g_grav * t_flight - 1.25).clamp(-throw_spd * 0.85, throw_spd * 0.90);
            let gren_pitch = crate::lib_atan2(want_vz, throw_spd).clamp(-0.6, 1.05);
            desired_pitch = gren_pitch - me.pitch;
        }

        // Fair Normal-level burst firing (sustained anti-vehicle duty cycle when breaking a KotH vehicle!)
        let fire_burst = if target_is_koth_veh {
            (tick + seat as u32 * 7) % 24 < 20
        } else {
            (tick + seat as u32 * 7) % 24 < 14
        };
        let max_fire_d = if target_veh_vi.is_some() {
            match cur_w.kind {
                crate::WeaponKind::SniperRifle => 85.0f32,
                crate::WeaponKind::RocketLauncher => 62.0f32,
                crate::WeaponKind::Pistol | crate::WeaponKind::PlasmaRifle => 44.0f32,
                crate::WeaponKind::AssaultRifle => 36.0f32,
                crate::WeaponKind::Shotgun => 14.0f32,
                _ => 22.0f32,
            }
        } else {
            match cur_w.kind {
                crate::WeaponKind::SniperRifle => 45.0f32,
                crate::WeaponKind::RocketLauncher => 26.0f32,
                crate::WeaponKind::Pistol | crate::WeaponKind::PlasmaRifle => 22.0f32,
                _ => 16.0f32,
            }
        };
        let fire_ok = if want_grenade || smart_swap {
            false
        } else if target_veh_vi.is_some() {
            can_shoot && fire_burst && angle.abs() < 0.24 && desired_pitch.abs() < 0.28 && dist_3d < max_fire_d
        } else {
            can_shoot && fire_burst && angle.abs() < 0.18 && adist < max_fire_d
        };
        Movement {
            yaw: (angle * 850.0).clamp(-96.0, 96.0) as i8,
            pitch: (desired_pitch * 900.0).clamp(-80.0, 80.0) as i8,
            forward: fwd_stick,
            right: right_stick,
            jump: dodge_jump || stuck_jump || ((!visible || (move_goal[2] - me.pos[2]) > 0.5) && tick % 53 == 0),
            fire: fire_ok,
            throw_grenade: want_grenade,
            change_grenade: target_is_koth_veh
                && me.selected_grenade == 0
                && me.plasma_grenades > 0
                && tick % 12 == 0,
            use_action: want_board_hog || want_pickup_use,
            melee: if carrying_flag {
                flag_blocker.is_some() && adist < 1.25 && angle.abs() < 0.45 && me.melee_cooldown == 0
            } else {
                visible && adist < 0.9 && angle.abs() < 0.35 && tick % 25 == 0
            },
            change_weapon: smart_swap && tick % 15 == 0,
            reload: !carrying_flag && cur_w.mag_ammo == 0 && cur_w.reserve_ammo > 0 && tick % 20 == 0,
            ..Movement::default()
        }
    }

    pub fn bot_mask(&self) -> u8 { self.bot_mask }

    pub fn set_armor_colors(&mut self, colors: [u8; 2]) {
        let cap = pack_format::campaign::MP_COLOR_COUNT as u8;
        self.armor_colors[0] = colors[0] % cap;
        self.armor_colors[1] = colors[1] % cap;
        if !self.world.mp_config.mode.is_team() {
            self.world.bipeds[0].armor_color = self.armor_colors[0];
            self.world.bipeds[1].armor_color = self.armor_colors[1];
            self.world.mp_config.team1_color = self.armor_colors[0];
            self.world.mp_config.team2_color = self.armor_colors[1];
        }
    }

    pub fn set_arena_armor_colors(&mut self, colors: [u8; MAX_PLAYERS]) {
        let cap = pack_format::campaign::MP_COLOR_COUNT as u8;
        let mode = self.world.mp_config.mode;
        for i in 0..MAX_PLAYERS {
            self.armor_colors[i] = colors[i] % cap;
            if i < self.player_count {
                self.world.bipeds[i].armor_color =
                    seat_armor_color(mode, i, self.team_mask, &self.armor_colors);
            }
        }
        if !mode.is_team() {
            self.world.mp_config.team1_color = self.armor_colors[0];
            self.world.mp_config.team2_color = self.armor_colors[1];
        }
    }

    pub fn set_helmets(&mut self, helmets: [u8; 2]) {
        let cap = pack_format::campaign::HELMET_COUNT as u8;
        self.helmets[0] = helmets[0] % cap;
        self.helmets[1] = helmets[1] % cap;
        self.world.bipeds[0].helmet = self.helmets[0];
        self.world.bipeds[1].helmet = self.helmets[1];
    }

    pub fn set_arena_helmets(&mut self, helmets: [u8; MAX_PLAYERS]) {
        let cap = pack_format::campaign::HELMET_COUNT as u8;
        for i in 0..MAX_PLAYERS {
            self.helmets[i] = helmets[i] % cap;
            if i < self.player_count {
                self.world.bipeds[i].helmet = self.helmets[i];
            }
        }
    }

    pub fn set_visors(&mut self, visors: [u8; 2]) {
        let cap = pack_format::campaign::VISOR_COLOR_COUNT as u8;
        self.visors[0] = visors[0] % cap;
        self.visors[1] = visors[1] % cap;
        self.world.bipeds[0].visor_color = self.visors[0];
        self.world.bipeds[1].visor_color = self.visors[1];
    }

    pub fn set_armor_parts(&mut self, parts: [pack_format::campaign::Armor; MAX_PLAYERS]) {
        self.parts = parts;
        for (i, a) in parts.into_iter().enumerate().take(self.player_count) {
            self.world.bipeds[i].armor_parts = a;
        }
    }

    pub fn set_arena_visors(&mut self, visors: [u8; MAX_PLAYERS]) {
        let cap = pack_format::campaign::VISOR_COLOR_COUNT as u8;
        for i in 0..MAX_PLAYERS {
            self.visors[i] = visors[i] % cap;
            if i < self.player_count {
                self.world.bipeds[i].visor_color = self.visors[i];
            }
        }
    }

    /// Compute one fun, unique post-match accolade per seat (`ACCOLADE_*`) from real match telemetry.
    pub fn compute_accolades(&self, winner: u8) -> [u8; MAX_PLAYERS] {
        use halo_net::lobby::{
            ACCOLADE_ASSASSIN, ACCOLADE_DEMOLITIONIST, ACCOLADE_MVP, ACCOLADE_NONE,
            ACCOLADE_PACIFIST, ACCOLADE_ROADKILL, ACCOLADE_SHARPSHOOTER, ACCOLADE_SURVIVOR,
            ACCOLADE_UNSTOPPABLE,
        };
        let mut out = [ACCOLADE_NONE; MAX_PLAYERS];
        let n = self.player_count.min(MAX_PLAYERS);
        if n == 0 {
            return out;
        }
        // 1. MVP: top objective score in KotH / Crazy King (`hill_seconds`) or Oddball (`ball_seconds`), else top kills
        let is_koth = self.world.mp_config.mode.is_koth();
        let is_oddball = self.world.mp_config.mode.is_oddball();
        let is_ff = self.world.mp_config.mode.is_firefight();
        let mut mvp = (winner as usize).min(n - 1);
        for i in 0..n {
            let a = &self.world.bipeds[i];
            let b = &self.world.bipeds[mvp];
            let better = if is_ff {
                let sa = if i < halo_net::play::firefight::FF_MAX_PLAYERS {
                    self.world.firefight.player_scores[i]
                } else {
                    0
                };
                let sb = if mvp < halo_net::play::firefight::FF_MAX_PLAYERS {
                    self.world.firefight.player_scores[mvp]
                } else {
                    0
                };
                sa > sb
                    || (sa == sb && a.kills > b.kills)
                    || (sa == sb && a.kills == b.kills && a.deaths < b.deaths)
            } else if is_koth || is_oddball {
                let ah = if is_oddball {
                    self.world.mp_objective.ball_seconds[i]
                } else {
                    self.world.mp_objective.hill_seconds[i]
                };
                let bh = if is_oddball {
                    self.world.mp_objective.ball_seconds[mvp]
                } else {
                    self.world.mp_objective.hill_seconds[mvp]
                };
                ah > bh
                    || (ah == bh && a.kills > b.kills)
                    || (ah == bh && a.kills == b.kills && a.deaths < b.deaths)
            } else {
                a.kills > b.kills || (a.kills == b.kills && a.deaths < b.deaths)
            };
            if better {
                mvp = i;
            }
        }
        let mvp_earned = if is_koth {
            self.world.mp_objective.hill_seconds[mvp] > 0 || self.world.bipeds[mvp].kills > 0
        } else if is_oddball {
            self.world.mp_objective.ball_seconds[mvp] > 0 || self.world.bipeds[mvp].kills > 0
        } else {
            self.world.bipeds[mvp].kills > 0
        };
        if mvp_earned {
            out[mvp] = ACCOLADE_MVP;
        }
        // 2. Specialty awards for remaining seats (never overwrite MVP)
        let pick_best = |out: &mut [u8; MAX_PLAYERS], badge: u8, score: fn(&Biped) -> u16, min_val: u16| {
            let mut best: Option<(usize, u16)> = None;
            for i in 0..n {
                if out[i] != ACCOLADE_NONE { continue; }
                let v = score(&self.world.bipeds[i]);
                if v >= min_val && best.is_none_or(|(_, bv)| v > bv) {
                    best = Some((i, v));
                }
            }
            if let Some((idx, _)) = best {
                out[idx] = badge;
            }
        };
        pick_best(&mut out, ACCOLADE_UNSTOPPABLE, |b| b.best_spree, 4);
        pick_best(&mut out, ACCOLADE_SHARPSHOOTER, |b| b.headshot_kills, 2);
        pick_best(&mut out, ACCOLADE_DEMOLITIONIST, |b| b.grenade_kills, 1);
        pick_best(&mut out, ACCOLADE_ASSASSIN, |b| b.melee_kills, 1);
        pick_best(&mut out, ACCOLADE_ROADKILL, |b| b.splatter_kills, 1);
        // 3. Survivor (fewest deaths among remaining with >=1 kill) or Pacifist (0 kills)
        let mut survivor: Option<(usize, u16)> = None;
        for i in 0..n {
            if out[i] != ACCOLADE_NONE { continue; }
            let b = &self.world.bipeds[i];
            if b.kills == 0 {
                out[i] = ACCOLADE_PACIFIST;
            } else if survivor.is_none_or(|(_, d)| b.deaths < d) {
                survivor = Some((i, b.deaths));
            }
        }
        if let Some((idx, _)) = survivor {
            out[idx] = ACCOLADE_SURVIVOR;
        }
        out
    }

    /// Server-side Co-op Firefight AI & Wave Director tick (30 Hz):
    /// advances the Covenant Spirit Dropship, dynamic player-count difficulty scaling,
    /// full Halo CE Covenant AI (Elites/Grunts/Jackals targeting all active co-op Spartans),
    /// downed teammate wave-clear revives, and per-slot 3D audio cue harvesting.
    pub fn step_arena_firefight_ai(&mut self, nav: &[pack_format::PackNavNode]) {
        if !self.world.mp_config.mode.is_firefight() || !self.world.firefight.active || self.world.mp_winner >= 0 {
            return;
        }
        let prev_waves = self.world.firefight.total_waves_cleared;
        let prev_bonus = self.world.firefight.bonus_round;
        let glass = self.world.broken_glass;
        let col = self
            .col
            .with_broken_glass(&glass[..self.world.broken_glass_count as usize]);
        self.world.step_firefight(col);
        let view = crate::ai::AiViewParams::from_player(self.world);
        self.world.step_ai(col, nav, &[], view, false);
        self.world.harvest_firefight_sfx_from_audio_queue();

        // Classic ODST/Reach Firefight: clearing a Wave, Round, or Bonus Round revives any downed teammate waiting on 0 lives!
        let bonus_finished = prev_bonus && !self.world.firefight.bonus_round;
        if self.world.firefight.total_waves_cleared > prev_waves || bonus_finished {
            let is_spark_ff =
                self.world.script_vm.mission_id == pack_format::campaign::FIREFIGHT_SPARK_MISSION_ID;
            let n = self.player_count.min(halo_net::play::firefight::FF_MAX_PLAYERS);
            for i in 0..n {
                if (self.active_mask & (1 << i)) != 0 && self.world.bipeds[i].health <= 0.0 {
                    let start = self.starts.entries[i % self.starts.len.max(1)];
                    let kills = self.world.bipeds[i].kills;
                    let deaths = self.humans[i].deaths;
                    let color = seat_armor_color(MpMode::Firefight, i, self.team_mask, &self.armor_colors);
                    let mut nb = spawn_seat(i, crate::ai::TEAM_HUMAN, color, self.helmets[i], start);
                    nb.armor_parts = self.parts[i];
                    nb.visor_color = self.visors[i];
                    nb.flashlight = is_spark_ff;
                    nb.kills = kills;
                    nb.deaths = deaths;
                    self.world.bipeds[i] = nb;
                    self.world.apply_mp_variant_loadout(i, false);
                    self.humans[i].respawn = None;
                }
            }
        }
        if self.world.firefight.game_over && self.world.mp_winner < 0 {
            self.world.mp_winner =
                self.world.best_firefight_scorer_seat(self.player_count, self.active_mask) as i8;
        }
    }

    pub fn player_count(&self) -> usize { self.player_count }
    pub fn active_mask(&self) -> u8 { self.active_mask }
    pub fn team_mask(&self) -> u8 { self.team_mask }
    pub fn world(&self) -> &World { self.world }
    pub fn world_mut(&mut self) -> &mut World { self.world }
    pub fn player(&self, seat: Seat) -> &Biped { &self.world.bipeds[slot(seat)] }
    pub fn player_seat(&self, seat_idx: usize) -> &Biped { &self.world.bipeds[seat_idx] }
    pub fn respawn_ticks(&self, seat: Seat) -> Option<u16> { self.humans[slot(seat)].respawn }

    /// Consume exactly one complete pair. A stale or future frame has no effects.
    pub fn advance(&mut self, frame: Frame) -> Result<(), DuelError> {
        self.check_tick(frame.tick)?;
        let mut inputs = [Movement::default(); MAX_PLAYERS];
        inputs[0] = frame.host;
        inputs[1] = frame.guest;
        self.advance_arena_checked(&inputs, [Targets::default(); MAX_PLAYERS], BulletTargets::default())
    }

    fn check_tick(&self, tick: u32) -> Result<(), DuelError> {
        let w = self.world();
        if tick != w.tick_count {
            return Err(DuelError::UnexpectedTick { expected: w.tick_count });
        }
        if w.mp_winner >= 0 { return Err(DuelError::RoundOver); }
        Ok(())
    }

    fn advance_arena_checked(
        &mut self,
        inputs: &[Movement; MAX_PLAYERS],
        rays: [Targets; MAX_PLAYERS],
        bullets: BulletTargets,
    ) -> Result<(), DuelError> {
        let n = self.player_count;
        let arena = self.arena_mode;
        let active_mask = self.active_mask;
        let w = &mut *self.world;
        self.effects.advance();
        w.audio_queue.clear_tick();
        w.step_announcer_and_mp_hud();
        w.last_shot_hit = false;
        w.aim_assist_active = false;
        w.last_damage_ticks = w.last_damage_ticks.saturating_sub(1);
        w.teleport_flash_ticks = w.teleport_flash_ticks.saturating_sub(1);
        let mut facing = [(0.0f32, 0.0f32); MAX_PLAYERS];
        let mut fire_flags = [false; MAX_PLAYERS];
        let mut use_flags = [false; MAX_PLAYERS];
        let glass = w.broken_glass;
        let col = self.col.with_broken_glass(&glass[..w.broken_glass_count as usize]);
        let cvs: [ControlValues; MAX_PLAYERS] = core::array::from_fn(|i| ControlValues::from(inputs[i]));
        let veh_consumed = if arena && w.mp_winner < 0 {
            let proj_cap = Some(halo_net::play::projectiles::ARENA_SLOTS);
            w.step_mp_arena_vehicles(&cvs, active_mask, n, proj_cap, col)
        } else {
            [false; MAX_PLAYERS]
        };
        for i in 0..n {
            self.humans[i].assisted = false;
            if (active_mask & (1 << i)) == 0 {
                continue;
            }
            let input = inputs[i];
            fire_flags[i] = input.fire;
            use_flags[i] = input.use_action && !veh_consumed[i];
            let in_veh = w.biped_vehicle(i);
            let b = &mut w.bipeds[i];
            if !b.active || b.health <= 0.0 { continue; }
            if in_veh.is_some() {
                let (sy, cy) = crate::sim_sin_cos(b.yaw);
                facing[i] = (sy, cy);
                continue;
            }
            let h = &mut self.humans[i];
            let cv = cvs[i];
            let carrying_flag_before = w.mp_objective.is_carrying_objective_weapon(i);
            if carrying_flag_before && cv.change_weapon {
                w.drop_carried_flag(i, Some(col));
            }
            let b = &mut w.bipeds[i];
            b.apply_look(cv, false);
            if cv.change_weapon && !carrying_flag_before {
                let (old, new) = b.change_slot();
                if i == w.player_index { w.fp_weapon.on_weapon_swap(old, new); }
            }
            facing[i] = b.apply_movement(cv, &w.gameplay, true, &mut h.coyote, &mut h.jump_buffer);
        }
        // Resolve action edges only on the authoritative tick. All active players
        // have updated their facing before any contacts are evaluated.
        for i in 0..n {
            if (active_mask & (1 << i)) == 0 {
                continue;
            }
            let input = inputs[i];
            let in_veh = w.biped_vehicle(i);
            let b = &mut w.bipeds[i];
            let moving = in_veh.is_none()
                && b.active
                && b.health > 0.
                && b.on_ground
                && b.vel[0] * b.vel[0] + b.vel[1] * b.vel[1] > 0.35;
            let timer = &mut self.footsteps[i];
            if !moving { *timer = 4; }
            else if *timer == 0 {
                w.audio_queue.push_3d(pack_format::SoundId::Footstep, b.pos, 0.45);
                *timer = 13;
            } else { *timer -= 1; }
            // Keep counting down through death, including the losing frame.
            b.melee_cooldown = b.melee_cooldown.saturating_sub(1);
            b.throw_anim_ticks = b.throw_anim_ticks.saturating_sub(1);
            if !b.active || b.health <= 0. || w.mp_winner >= 0 {
                b.melee_hit_delay = 0;
                b.grenade_cd = b.grenade_cd.saturating_sub(1);
                continue;
            }
            // Drivers & Warthog LAAG gunners control vehicle weapons only;
            // Warthog passengers and Scorpion left/right tread riders can shoot & throw grenades!
            if !w.seat_allows_handheld_weapons(i) {
                w.bipeds[i].melee_hit_delay = 0;
                w.bipeds[i].grenade_cd = w.bipeds[i].grenade_cd.saturating_sub(1);
                continue;
            }
            if w.tick_pending_flag_melee(i, col) {
                let h = &mut self.humans[i];
                h.shots.hits = h.shots.hits.wrapping_add(1);
                if i != w.player_index { incoming_hit_from(w, i); }
            }
            let b = &mut w.bipeds[i];
            let eye = b.eye_pos();
            let kind = b.weapons[b.active_weapon as usize].kind;
            let carrying_flag = w.mp_objective.is_carrying_objective_weapon(i);
            let mut controls = cvs[i];
            if carrying_flag {
                controls.fire = false;
                // Retail `weapons\flag\flag.weap`: `_weapon_prevents_grenade_throwing_bit` (0x40).
                controls.throw_grenade = false;
            }
            if controls.fire && !projectiles::has_capacity_for(w, kind, arena) { controls.fire = false; }
            let targets = match kind {
                crate::WeaponKind::Needler | crate::WeaponKind::RocketLauncher => Targets::default(),
                _ => rays[i],
            };
            let action = w.player_ranged(i, controls, col, facing[i], Some(&mut self.effects), targets);
            let h = &mut self.humans[i];
            h.assisted = action.assisted;
            if action.fired {
                h.shots.fired = h.shots.fired.wrapping_add(1);
                h.shots.last_kind = kind as u8;
            }
            if action.hit {
                h.shots.hits = h.shots.hits.wrapping_add(1);
                if i != w.player_index { incoming_hit_from(w, i); }
            } else if action.veh_hit {
                h.shots.hits = h.shots.hits.wrapping_add(1);
            }
            if w.mp_winner < 0 {
                let can_throw = projectiles::has_grenade_capacity_for(w, arena);
                w.player_grenade(i, controls, eye, col, can_throw);
            }
            if (input.melee || (carrying_flag && input.fire)) && in_veh.is_none() && w.mp_winner < 0 {
                let (sy, cy) = facing[i];
                let (sp, cp) = crate::sim_sin_cos(w.bipeds[i].pitch);
                if w.player_melee(i, eye, [cy * cp, sy * cp, sp], col) {
                    let h = &mut self.humans[i];
                    h.shots.hits = h.shots.hits.wrapping_add(1);
                    if i != w.player_index { incoming_hit_from(w, i); }
                }
            }
        }
        let contacts = w.integrate_world(col, None, fire_flags, Some(&mut self.effects), bullets);
        projectiles::finish_tick_for(w, arena);
        for i in 0..n {
            let count = contacts[i];
            let shots = &mut self.humans[i].shots;
            shots.hits = shots.hits.wrapping_add(count);
            if w.bipeds[i].last_kill_flags != 0 {
                shots.last_kind = (shots.last_kind & 0x0F) | (w.bipeds[i].last_kill_flags & 0xF0);
                w.bipeds[i].last_kill_flags = 0;
            }
            if i == w.player_index && count != 0 {
                w.last_shot_hit = true;
                w.trigger_hitmarker(false);
            }
        }
        if w.mp_winner < 0 {
            self.items.step(w, &mut self.humans[..n], &use_flags[..n], col);
            w.step_mp_objective(n, active_mask as u64, Some(col));
        } else {
            for h in &mut self.humans[..n] { h.pickup.prompt = None; }
            w.pickup_hud.prompt_active = false;
        }
        for i in 0..n { self.update_life_seat(i); }
        if self.world.is_warmup {
            // Warmup is never scored: no result can ever latch.
            self.world.mp_winner = -1;
            self.world.mp_round_end_ticks = 0;
        }
        Ok(())
    }

    fn update_life_seat(&mut self, i: usize) {
        if (self.active_mask & (1 << i)) == 0 {
            return;
        }
        let n = self.player_count;
        let w = &mut *self.world;
        let h = &mut self.humans[i];
        if w.bipeds[i].health > 0.0 { return; }
        let was_in_veh = w.biped_vehicle(i).is_some();
        w.clear_biped_vehicle_seats(i);
        if was_in_veh {
            w.bipeds[i].on_ground = false;
            w.clamp_biped_above_floor(i, self.col);
        }
        let mode_cur = w.mp_config.mode;
        let my_tm = seat_team(mode_cur, i, self.team_mask);
        let mut enemies = [[0.0f32; 3]; MAX_PLAYERS];
        let mut enemy_cnt = 0usize;
        let mut hostiles = [[0.0f32; 3]; MAX_PLAYERS];
        let mut hostile_cnt = 0usize;
        for j in 0..n {
            if j == i || (self.active_mask & (1 << j)) == 0 {
                continue;
            }
            let ob = &w.bipeds[j];
            if ob.active && ob.health > 0.0 {
                enemies[enemy_cnt] = ob.pos;
                enemy_cnt += 1;
                if !mode_cur.is_team() || ob.team != my_tm {
                    hostiles[hostile_cnt] = ob.pos;
                    hostile_cnt += 1;
                }
            }
        }
        let occupied = (enemy_cnt > 0).then_some(enemies[0]);
        let b = &mut w.bipeds[i];
        let local = i == w.player_index;
        if h.respawn.is_none() {
            // A credited kill already incremented deaths. Falls have no killer.
            h.deaths = b.deaths.max(h.deaths.saturating_add(1));
            b.deaths = h.deaths;
            h.coyote = 0;
            h.jump_buffer = 0;
            if local {
                w.mp_deaths = h.deaths;
                w.death_cam_ticks = 0;
                w.death_cam_yaw = b.yaw + core::f32::consts::PI;
            }
        }
        let respawn_ticks = if w.is_warmup { crate::WARMUP_RESPAWN_TICKS } else { RESPAWN_TICKS };
        let remaining = h.respawn.unwrap_or(respawn_ticks).saturating_sub(1);
        h.respawn = Some(remaining);
        if local {
            w.respawn_timer = remaining;
            w.death_cam_ticks = w.death_cam_ticks.saturating_add(1);
            w.death_cam_yaw += 0.022;
            if matches!(remaining, 88 | 60 | 30) {
                w.audio_queue.push_2d(pack_format::SoundId::RespawnCountdown, 0.92);
            }
        }
        if remaining != 0 { return; }
        // Co-op Firefight shared lives pool & Game Over detection:
        if mode_cur.is_firefight() && w.firefight.active {
            if w.firefight.game_over {
                h.respawn = Some(1);
                return;
            }
            if !w.firefight.bonus_round {
                if w.firefight.lives > 0 {
                    w.firefight.lives -= 1;
                    if w.firefight.lives == 0 {
                        w.firefight.trigger_banner(crate::firefight::FF_BANNER_LAST_LIFE, 120);
                    }
                } else {
                    // Zero lives left: stay downed (revived if squad clears the wave);
                    // if ALL active Spartans are now down, trigger Game Over!
                    h.respawn = Some(1);
                    let any_alive = (0..n).any(|j| {
                        (self.active_mask & (1 << j)) != 0
                            && w.bipeds[j].active
                            && w.bipeds[j].health > 0.0
                    });
                    if !any_alive {
                        w.firefight.game_over = true;
                        w.firefight.trigger_banner(crate::firefight::FF_BANNER_GAME_OVER, 255);
                        w.mp_winner = w.best_firefight_scorer_seat(n, self.active_mask) as i8;
                    }
                    return;
                }
            }
        }
        let respawn_tf = mode_cur.is_team().then(|| (w.script_vm.mission_id, my_tm));
        let chosen = if let Some(seed) = self.server_seed.as_mut() {
            self.starts
                .rated_safe(seed, &enemies[..enemy_cnt], &hostiles[..hostile_cnt], 0, w, self.col, respawn_tf)
                .map(|idx| (idx, self.starts.entries[idx]))
        } else {
            self.starts.pick_team(h.next_start, occupied, respawn_tf)
        };
        let Some((index, start)) = chosen else { return };
        let b = &mut w.bipeds[i];
        let kills = b.kills;
        let best_spree = b.best_spree;
        let headshot_kills = b.headshot_kills;
        let grenade_kills = b.grenade_kills;
        let melee_kills = b.melee_kills;
        let splatter_kills = b.splatter_kills;
        let weapon_kills = b.weapon_kills;
        let mode = w.mp_config.mode;
        let team = seat_team(mode, i, self.team_mask);
        let color = seat_armor_color(mode, i, self.team_mask, &self.armor_colors);
        let is_spark_ff = w.script_vm.mission_id == pack_format::campaign::FIREFIGHT_SPARK_MISSION_ID;
        *b = spawn_seat(i, team, color, self.helmets[i], start);
        b.armor_parts = self.parts[i];
        b.visor_color = self.visors[i];
        b.flashlight = is_spark_ff;
        b.kills = kills;
        b.deaths = h.deaths;
        b.best_spree = best_spree;
        b.headshot_kills = headshot_kills;
        b.grenade_kills = grenade_kills;
        b.melee_kills = melee_kills;
        b.splatter_kills = splatter_kills;
        b.weapon_kills = weapon_kills;
        w.apply_mp_variant_loadout(i, false);
        h.next_start = index + 1;
        h.respawn = None;
        h.assisted = false;
        if local {
            w.death_cam_ticks = 0;
            w.spectate_target = None;
            w.last_damage_ticks = 0;
            w.audio_queue.shield_low_timer = 0;
            w.audio_queue.push_2d(pack_format::SoundId::PlayerRespawn, 0.92);
        }
    }
}

#[cfg(test)]
mod tests;
