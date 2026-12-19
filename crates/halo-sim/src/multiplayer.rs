//! Two human owners in one fixed-step world. A caller assembles a frame after
//! device-specific bindings, look inversion and network ordering have run.
//! The local seat selects the camera and HUD. Simulation order is always fixed.
use super::{Biped, CollisionWorld, ControlValues, World, collision, PLAYER_HEIGHT_STAND};
use halo_net::lobby::{Capabilities, LoadedMap, LoadFailure, LoadTicket, Lobby, Rules, Seat};
use pack_format::{campaign::{MpMatchConfig, SlayerStart}, slayer};

const SEATS: [Seat; 2] = [Seat::Host, Seat::Guest];
const RESPAWN_TICKS: u16 = 90;

fn slot(seat: Seat) -> usize {
    match seat { Seat::Host => 0, Seat::Guest => 1 }
}

pub use halo_net::play::Movement;
mod network;
mod rewind;
pub use rewind::{ShotHistory, MAX_REWIND};
pub(crate) use rewind::Targets;
mod items;
mod projectiles;
pub use network::{NetworkDuel, PlayPhase};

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

// The only other human is the source of a confirmed ranged hit in a duel.
fn incoming_hit(w: &mut World) {
    let local = w.player_index;
    let a = w.bipeds[local].pos;
    let b = w.bipeds[1 - local].pos;
    let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
    let length = crate::sqrtf_approx(dx * dx + dy * dy).max(0.0001);
    w.last_damage_dir = [dx / length, dy / length];
    w.last_damage_ticks = 24;
}

fn spawn(seat: Seat, start: SlayerStart) -> Biped {
    let mut b = Biped::human(start.position, start.facing);
    b.on_ground = true;
    // game_engine.c assigns each FFA participant their own team index.
    b.team = slot(seat) as u8;
    b.armor_color = b.team;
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
    // game_engine_get_distance_rating_for_spawn for a single FFA enemy.
    fn rated(&self, seed: &mut u32, other: Option<[f32; 3]>) -> Option<usize> {
        let mut best = None;
        let mut high = 0.0;
        for (i, start) in self.entries[..self.len].iter().enumerate() {
            let mut rating = 1.;
            if let Some([x,y,z]) = other {
                let [a,b,c] = start.position;
                let (dx,dy,dz) = (x-a,y-b,z-c);
                let d = crate::sqrtf_approx(dx*dx + dy*dy + dz*dz);
                rating = ((d - 2.) / 3.).clamp(0., 1.);
            }
            let roll = crate::blam_real_seed_random(seed);
            // Compare squared scores to avoid a second square root per row.
            let score = rating * rating * roll;
            if score > high { high = score; best = Some(i); }
        }
        best
    }

    fn pick(&self, cursor: usize, other: Option<[f32; 3]>) -> Option<(usize, SlayerStart)> {
        // game_engine_get_distance_rating_for_spawn, one FFA opponent.
        // Rating is zero through 2 units and rises to full at 5. Squared
        // distances preserve this ordering. Ties follow rotating scenario order.
        let mut best = None;
        let mut best_d2 = 4.0;
        for offset in 0..self.len {
            let i = (cursor + offset) % self.len;
            let start = self.entries[i];
            let Some([x, y, z]) = other else { return Some((i, start)) };
            let [a, b, c] = start.position;
            let (dx, dy, dz) = (x - a, y - b, z - c);
            let d2 = dx * dx + dy * dy + dz * dz;
            if d2 > best_d2 {
                best = Some((i, start));
                if d2 >= 25.0 { break; }
                best_d2 = d2;
            }
        }
        best
    }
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
        let mut duel = checked.map_err(DuelError::InvalidStarts)
            .and_then(|(base, table)| Duel::from_parts(world, ticket.rules, ticket.seat, base, table, self.props))
            .map_err(|_| {
                room.finish_load(ticket, Err(LoadFailure::Content), now);
                LoadFailure::Content
            })?;
        duel.set_armor_colors([
            room.profile(Seat::Host).ffa_color,
            room.profile(Seat::Guest).ffa_color,
        ]);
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
    humans: [Human; 2],
    footsteps: [u8; 2],
    armor_colors: [u8; 2],
    server_seed: Option<u32>,
    starts: Starts,
    items: items::Items,
    effects: halo_net::play::effects::Effects,
}

impl<'a> Duel<'a> {
    /// Start a fresh round in-place. Validate both starts before clearing the
    /// previous world. The loader supplies the selected map's Slayer rows and BSP.
    pub fn start(
        world: &'a mut World, rules: Rules, local: Seat,
        locations: &[SlayerStart], col: CollisionWorld<'a>,
    ) -> Result<Self, DuelError> {
        Self::start_rows(world, rules, local, locations.iter().copied(), col)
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
        Self::from_parts(world, rules, local, base, table, props)
    }

    fn from_parts(
        world: &'a mut World, rules: Rules, local: Seat, base: &'a [u8], table: slayer::Table<'_>,
        props: &'a [u8],
    ) -> Result<Self, DuelError> {
        let header = pack_format::validate_bsp(base).map_err(|_| DuelError::InvalidBsp)?;
        let (ch, cells, tris) = pack_format::pack_collision(base, header).ok_or(DuelError::InvalidBsp)?;
        let col = CollisionWorld::from_pack(ch, cells, tris).with_props(props, 1);
        Self::start_rows(world, rules, local, table.iter(), col)
    }

    fn start_rows(
        world: &'a mut World, rules: Rules, local: Seat,
        locations: impl ExactSizeIterator<Item = SlayerStart>, col: CollisionWorld<'a>,
    ) -> Result<Self, DuelError> {
        if !rules.valid() || !Capabilities::DUEL.supports(rules) {
            return Err(DuelError::UnsupportedRules);
        }
        let starts = Starts::load(locations, col)?;
        let items = items::Items::read(col.prop_bytes, rules.map as u8)?;
        let (i, j) = (0..starts.len).find_map(|i| {
            starts.pick(i + 1, Some(starts.entries[i].position)).map(|(j, _)| (i, j))
        }).ok_or(DuelError::NoSpawnPair)?;
        let indices = [i, j];
        let initial = starts.entries[indices[slot(local)]];
        world.reset_in_place(initial.position, initial.facing);
        world.script_vm.mission_id = rules.map as u8;
        world.player_index = slot(local);
        world.mp_config = MpMatchConfig {
            mode: rules.mode, score_limit: rules.score_limit,
            team1_bots: 0, team2_bots: 0, player_team: slot(local) as u8,
            ..MpMatchConfig::DEFAULT
        };
        let humans = SEATS.map(|seat| {
            let index = indices[slot(seat)];
            world.bipeds[slot(seat)] = spawn(seat, starts.entries[index]);
            Human { next_start: index + 1, ..Human::default() }
        });
        items.install(world, col);
        Ok(Self {
            world, col, humans, starts, items,
            footsteps: [0; 2], server_seed: None, armor_colors: [0, 1], effects: Default::default(),
        })
    }

    // Keep the exact cooked row order on both devices. The authority picks
    // indices only once and sends them with the countdown in each view's order.
    pub fn dedicated_starts(&mut self, mut seed: u32) -> [usize; 2] {
        let initial = self.humans.map(|h| h.next_start - 1);
        if self.world.tick_count != 0 { return initial; }
        let pair = self.starts.rated(&mut seed, None).and_then(|a| {
            let b = self.starts.rated(&mut seed, Some(self.starts.entries[a].position))?;
            Some([a,b])
        }).unwrap_or(initial);
        self.server_seed = Some(seed);
        self.apply_starts(pair);
        pair
    }

    fn apply_starts(&mut self, indices: [usize; 2]) -> bool {
        if self.world.tick_count != 0 || indices[0] == indices[1]
            || indices.iter().any(|&i| i >= self.starts.len) { return false; }
        for seat in SEATS {
            let i = slot(seat);
            let index = indices[i];
            let mut b = spawn(seat, self.starts.entries[index]);
            b.armor_color = self.armor_colors[i];
            self.world.bipeds[i] = b;
            self.humans[i].next_start = index + 1;
        }
        true
    }

    pub fn set_armor_colors(&mut self, colors: [u8; 2]) {
        let cap = pack_format::campaign::MP_COLOR_COUNT as u8;
        self.armor_colors = [colors[0] % cap, colors[1] % cap];
        self.world.bipeds[0].armor_color = self.armor_colors[0];
        self.world.bipeds[1].armor_color = self.armor_colors[1];
        self.world.mp_config.team1_color = self.armor_colors[0];
        self.world.mp_config.team2_color = self.armor_colors[1];
    }

    pub fn world(&self) -> &World { self.world }
    pub fn player(&self, seat: Seat) -> &Biped { &self.world.bipeds[slot(seat)] }
    pub fn respawn_ticks(&self, seat: Seat) -> Option<u16> { self.humans[slot(seat)].respawn }

    /// Consume exactly one complete pair. A stale or future frame has no effects.
    pub fn advance(&mut self, frame: Frame) -> Result<(), DuelError> {
        self.check_frame(&frame)?;
        self.advance_checked(frame, Targets::default(), Targets::default())
    }

    fn check_frame(&self, frame: &Frame) -> Result<(), DuelError> {
        let w = self.world();
        if frame.tick != w.tick_count {
            return Err(DuelError::UnexpectedTick { expected: w.tick_count });
        }
        if w.mp_winner >= 0 { return Err(DuelError::RoundOver); }
        Ok(())
    }

    fn advance_checked(&mut self, frame: Frame, rays: Targets, bullets: Targets) -> Result<(), DuelError> {
        let w = &mut *self.world;
        self.effects.advance();
        w.audio_queue.clear_tick();
        w.step_announcer_and_mp_hud();
        w.last_shot_hit = false;
        w.aim_assist_active = false;
        w.last_damage_ticks = w.last_damage_ticks.saturating_sub(1);
        let mut facing = [(0., 0.); 2];
        for (seat, input) in [(Seat::Host, frame.host), (Seat::Guest, frame.guest)] {
            self.humans[slot(seat)].assisted = false;
            let b = &mut w.bipeds[slot(seat)];
            if b.health <= 0.0 { continue; }
            let h = &mut self.humans[slot(seat)];
            let cv = ControlValues::from(input);
            b.apply_look(cv, false);
            if cv.change_weapon {
                let (old, new) = b.change_slot();
                if slot(seat) == w.player_index { w.fp_weapon.on_weapon_swap(old, new); }
            }
            facing[slot(seat)] = b.apply_movement(cv, &w.gameplay, true, &mut h.coyote, &mut h.jump_buffer);
        }
        // Resolve action edges only on the authoritative tick. Both players
        // have updated their facing before any contacts are evaluated.
        let glass = w.broken_glass;
        let col = self.col.with_broken_glass(&glass[..w.broken_glass_count as usize]);
        for (i, input) in [frame.host, frame.guest].into_iter().enumerate() {
            let b = &mut w.bipeds[i];
            let moving = b.health > 0. && b.on_ground && b.vel[0]*b.vel[0] + b.vel[1]*b.vel[1] > 0.35;
            let timer = &mut self.footsteps[i];
            if !moving { *timer = 4; }
            else if *timer == 0 {
                w.audio_queue.push_3d(pack_format::SoundId::Footstep, b.pos, 0.45);
                *timer = 13;
            } else { *timer -= 1; }
            // Keep counting down through death, including the losing frame.
            b.melee_cooldown = b.melee_cooldown.saturating_sub(1);
            b.throw_anim_ticks = b.throw_anim_ticks.saturating_sub(1);
            if b.health <= 0. || w.mp_winner >= 0 {
                b.grenade_cd = b.grenade_cd.saturating_sub(1);
                continue;
            }
            let eye = b.eye_pos();
            let kind = b.weapons[b.active_weapon as usize].kind;
            let mut controls = ControlValues::from(input);
            if controls.fire && !projectiles::has_capacity(w, kind) { controls.fire = false; }
            let targets = match kind {
                crate::WeaponKind::Needler | crate::WeaponKind::RocketLauncher => Targets::default(),
                _ => rays,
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
                if i != w.player_index { incoming_hit(w); }
            }
            if w.mp_winner < 0 {
                let can_throw = projectiles::has_grenade_capacity(w);
                w.player_grenade(i, controls, eye, col, can_throw);
            }
            if input.melee && w.mp_winner < 0 {
                let (sy, cy) = facing[i];
                let (sp, cp) = crate::sim_sin_cos(w.bipeds[i].pitch);
                w.player_melee(i, eye, [cy * cp, sy * cp, sp], col);
            }
        }
        let contacts = w.integrate_world(col, None, [frame.host.fire, frame.guest.fire], Some(&mut self.effects), bullets);
        projectiles::finish_tick(w);
        for (i, count) in contacts.into_iter().enumerate() {
            let shots = &mut self.humans[i].shots;
            shots.hits = shots.hits.wrapping_add(count);
            if i == w.player_index && count != 0 { w.last_shot_hit = true; }
        }
        if w.mp_winner < 0 {
            self.items.step(w, &mut self.humans, [frame.host.use_action, frame.guest.use_action], col);
        } else {
            for h in &mut self.humans { h.pickup.prompt = None; }
            w.pickup_hud.prompt_active = false;
        }
        for seat in SEATS { self.update_life(seat); }
        Ok(())
    }

    fn update_life(&mut self, seat: Seat) {
        let i = slot(seat);
        let w = &mut *self.world;
        let h = &mut self.humans[i];
        if w.bipeds[i].health > 0.0 { return; }
        let other = &w.bipeds[1 - i];
        let occupied = (other.health > 0.0).then_some(other.pos);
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
        let remaining = h.respawn.unwrap_or(RESPAWN_TICKS).saturating_sub(1);
        h.respawn = Some(remaining);
        if local {
            w.respawn_timer = remaining;
            w.death_cam_ticks = w.death_cam_ticks.saturating_add(1);
            w.death_cam_yaw += 0.022;
        }
        if remaining != 0 { return; }
        let chosen = if let Some(seed) = self.server_seed.as_mut() {
            self.starts.rated(seed, occupied).map(|i| (i, self.starts.entries[i]))
        } else { self.starts.pick(h.next_start, occupied) };
        let Some((index, start)) = chosen else { return };
        let kills = b.kills;
        *b = spawn(seat, start);
        b.armor_color = self.armor_colors[i];
        b.kills = kills;
        b.deaths = h.deaths;
        h.next_start = index + 1;
        h.respawn = None;
        h.assisted = false;
        if local {
            w.death_cam_ticks = 0;
            w.last_damage_ticks = 0;
            w.audio_queue.shield_low_timer = 0;
            w.fp_weapon = crate::fp_weapon::FpWeaponController::new(b.weapons[b.active_weapon as usize].kind);
        }
    }
}

#[cfg(test)]
mod tests;
