//! A fixed-step host and a read-only replica. Device clocks need no shared epoch.
//! Only Link::tick_game drives this after both load reports are confirmed.
mod motion;
mod vehicle_motion;
use super::*;
use crate::{DT, GRAVITY, PLAYER_HEIGHT_CROUCH, PLAYER_RADIUS};
use halo_net::lobby::protocol::{newer, CONTACT_TIMEOUT_MS};
use halo_net::play::{
    ArenaEvent, ArenaRoundResult, Body, Driver, Inventory, InventorySlot, Packet, Player,
    RemotePlayer, RoundResult, BEACONS, BEACON_INTERVAL, COUNTDOWN_TICKS, MAX_PLAYERS,
};

const HZ: u32 = crate::TICK_HZ as u32;
const START_MS: u32 = COUNTDOWN_TICKS * 1000 / HZ;
const RETRY_TICKS: u32 = BEACON_INTERVAL;
const LEAD: u32 = 2;
const WINDOW: usize = 16;
// Leave space for three two-tick snapshot intervals, even on a slow path.
const SLACK: u32 = 6;
const MAX_LEAD: u32 = 8;
const _: () = assert!(MAX_LEAD + SLACK < WINDOW as u32);

/// Time only our own countdown ACKs. Reordering, lost probes and unrelated
/// clocks on the two devices must not change when simulation starts.
#[derive(Default)]
struct Timing {
    sent: [Option<u32>; BEACONS],
    samples: [u16; BEACONS],
    count: usize,
}

impl Timing {
    fn probe(&mut self, tick: u32) -> Option<&mut Option<u32>> {
        if tick % BEACON_INTERVAL != 0 { return None; }
        self.sent.get_mut((tick / BEACON_INTERVAL) as usize)
    }

    fn echo(&mut self, tick: u32, now: u32) {
        let Some(sent) = self.probe(tick).and_then(Option::take) else { return };
        let ms = now.wrapping_sub(sent);
        if ms > START_MS { return; }
        self.samples[self.count] = ms as u16;
        self.count += 1;
    }

    fn lead(&mut self) -> u32 {
        if self.count == 0 { return LEAD; }
        let samples = &mut self.samples[..self.count];
        samples.sort_unstable();
        // A snapshot has already travelled one way before the client
        // schedules input. Budget the full return trip and one retry tick.
        let ms = samples[self.count / 2] as u32;
        (ms * HZ / 1000 + 1).clamp(LEAD, MAX_LEAD)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PlayPhase {
    Waiting,
    Countdown { remaining: u32 },
    Playing,
    Results,
    Aborted,
}

#[derive(Default)]
struct History([Option<(u32, Movement)>; WINDOW]);

impl History {
    fn get(&self, tick: u32) -> Option<Movement> {
        self.0[tick as usize % WINDOW].filter(|&(t, _)| t == tick).map(|(_, m)| m)
    }

    // Same two-tick continuous-input fallback as the server. Never repeat actions.
    fn held_or_idle(&self, tick: u32) -> Movement {
        (1..=2).find_map(|age| self.get(tick.wrapping_sub(age))).map(Movement::held).unwrap_or_default()
    }

    fn put(&mut self, tick: u32, input: Movement) {
        self.0[tick as usize % WINDOW] = Some((tick, input));
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct NetStats {
    pub frames: u32,
    pub snaps: u32,
    pub snap_gap_max_ms: u32,
    pub frame_dt_max_ms: u32,
    pub lead_min: u8,
    pub lead_max: u8,
    pub lead_last: u8,
    pub lead_bumps: u32,
    pub ack_lag_max: u32,
    pub gap_fills: u32,
    pub ping_last_ms: u16,
    pub ping_max_ms: u16,
    pub pred_shots: u32,
    pub pred_grenades: u32,
    pub pred_melees: u32,
    pub pred_swaps: u32,
}

#[derive(Default)]
struct PredActions {
    fire_cd: u8,
    unacked_shots: u16,
    grenade_cd: u8,
    unacked_grenade: u8,
    melee_cd: u8,
    unacked_melee: u8,
    unacked_reload: u8,
    unacked_gswitch: u8,
    unacked_swap: Option<(u8, u8)>, // (target_slot, ttl_ticks)
    /// Local vehicle weapon fire prediction (Ghost plasma, Warthog LAAG, Banshee plasma/fuel-rod, Scorpion 90mm/MG).
    veh_fire_cd: u8,
    veh_unacked_shots: u8,
    veh_unacked_ttl: u8,
    veh_sec_cd: u8,
    veh_unacked_sec: u8,
    last_step_ms: Option<u32>,
}

impl PredActions {
    fn tick_down(&mut self) {
        self.fire_cd = self.fire_cd.saturating_sub(1);
        self.grenade_cd = self.grenade_cd.saturating_sub(1);
        self.unacked_grenade = self.unacked_grenade.saturating_sub(1);
        self.melee_cd = self.melee_cd.saturating_sub(1);
        self.unacked_melee = self.unacked_melee.saturating_sub(1);
        self.unacked_reload = self.unacked_reload.saturating_sub(1);
        self.unacked_gswitch = self.unacked_gswitch.saturating_sub(1);
        self.veh_fire_cd = self.veh_fire_cd.saturating_sub(1);
        self.veh_unacked_ttl = self.veh_unacked_ttl.saturating_sub(1);
        if self.veh_unacked_ttl == 0 {
            self.veh_unacked_shots = 0;
        }
        self.veh_sec_cd = self.veh_sec_cd.saturating_sub(1);
        self.veh_unacked_sec = self.veh_unacked_sec.saturating_sub(1);
        if let Some((slot, ttl)) = self.unacked_swap {
            if ttl <= 1 {
                self.unacked_swap = None;
            } else {
                self.unacked_swap = Some((slot, ttl - 1));
            }
        }
    }
    fn reset_actions(&mut self) {
        self.fire_cd = 0;
        self.unacked_shots = 0;
        self.grenade_cd = 0;
        self.unacked_grenade = 0;
        self.melee_cd = 0;
        self.unacked_melee = 0;
        self.unacked_reload = 0;
        self.unacked_gswitch = 0;
        self.unacked_swap = None;
        self.veh_fire_cd = 0;
        self.veh_unacked_shots = 0;
        self.veh_unacked_ttl = 0;
        self.veh_sec_cd = 0;
        self.veh_unacked_sec = 0;
    }
}

pub struct NetworkDuel<'a> {
    duel: Duel<'a>,
    ticket: LoadTicket,
    phase: PlayPhase,
    dedicated: bool,
    timing: Timing,
    lead: u32,
    start: u32,
    since: u32,
    sent: u16,
    acknowledged: bool,
    countdown: Option<u32>,
    pending_ack: bool,
    contact: Option<u32>,
    history: History,
    last_accepted: Option<u32>,
    held: Movement,
    next_input: u32,
    #[cfg(feature = "duel-trace")]
    corrected: Option<(u32, [f32; 3])>,
    pending: Movement,
    guest_frame_open: bool,
    result: Option<RoundResult>,
    arena_result: Option<ArenaRoundResult>,
    result_acked: bool,
    last_result_tx: Option<u32>,
    motions: [motion::Motion; MAX_PLAYERS],
    veh_motions: [vehicle_motion::VehicleMotion; halo_net::play::vehicles::ARENA_VEHICLES],
    veh_smooth: vehicle_motion::LocalVehSmooth,
    arena_mode: bool,
    arena_local_seat: usize,
    arena_player_count: usize,
    arena_active_mask: u8,
    arena_team_mask: u8,
    pending_pong: Option<u32>,
    pong_defer: u8,
    last_arena_event_seq: u8,
    lead_check: u32,
    lead_floor: u32,
    clean_snaps: u16,
    late_snaps: u8,
    last_decay_tick: Option<u32>,
    excess_snaps: u8,
    shed_one: bool,
    flights: projectiles::History,
    last_effect: Option<u16>,
    particle_frames: u8,
    pred: PredActions,
    local_zoom_level: u8,
    stats: NetStats,
    /// `Packet.start` nonce retired by the last Warmup -> Live reset (`0` = none). Late snapshots
    /// still carrying it must never revive the pre-reset world.
    stale_start: u32,
    /// Warmup chat line queued by the local player; sent once as `Body::ChatSend` (guest side).
    pending_chat: Option<halo_net::lobby::ChatText>,
}

impl<'a> PreparedDuel<'a> {
    /// Continue servicing the lobby with Link::tick_game. A pending local
    /// loader can finish before the peer is ready, leaving the driver idle.
    pub fn into_network(self) -> NetworkDuel<'a> {
        let arena_mode = self.duel.arena_mode;
        let arena_local_seat = self.duel.world().player_index;
        let arena_player_count = self.duel.player_count;
        let arena_active_mask = self.duel.active_mask;
        let arena_team_mask = self.duel.team_mask;
        NetworkDuel {
            duel: self.duel, ticket: self.ticket, phase: PlayPhase::Waiting, dedicated: false,
            timing: Timing::default(), lead: LEAD,
            start: 0, since: 0, sent: 0, acknowledged: false,
            countdown: None, pending_ack: false, contact: None,
            history: History::default(), last_accepted: None, held: Movement::default(),
            #[cfg(feature = "duel-trace")]
            corrected: None,
            next_input: 0, pending: Movement::default(), guest_frame_open: false,
            motions: core::array::from_fn(|_| motion::Motion::default()),
            veh_motions: core::array::from_fn(|_| vehicle_motion::VehicleMotion::default()),
            veh_smooth: vehicle_motion::LocalVehSmooth::default(),
            arena_mode,
            arena_local_seat,
            arena_player_count,
            arena_active_mask,
            arena_team_mask,
            pending_pong: None,
            pong_defer: 0,
            last_arena_event_seq: 0,
            lead_check: 0,
            lead_floor: LEAD, clean_snaps: 0, late_snaps: 0, last_decay_tick: None, excess_snaps: 0, shed_one: false,
            flights: projectiles::History::default(), last_effect: None, particle_frames: 0,
            pred: PredActions::default(),
            local_zoom_level: 0,
            stats: NetStats { lead_min: u8::MAX, ..NetStats::default() },
            result: None, arena_result: None, result_acked: false, last_result_tx: None,
            stale_start: 0,
            pending_chat: None,
        }
    }
}

impl Driver for NetworkDuel<'_> {
    fn ticket(&self) -> LoadTicket { self.ticket }

    fn confirmed_result(&self) -> Option<RoundResult> {
        if self.phase == PlayPhase::Results && (self.ticket.seat == Seat::Guest || self.result_acked) {
            self.result
        } else { None }
    }

    fn receive(&mut self, now: u32, packet: Packet) {
        let Packet { start, tick, body } = packet;
        if self.phase == PlayPhase::Aborted || self.timed_out(now) { return; }
        if self.phase != PlayPhase::Waiting && self.start != start { return; }
        match (self.ticket.seat, self.phase, body) {
            (Seat::Host, PlayPhase::Countdown { .. }, Body::Ack) => {
                // Only an echo of an issued beacon in the final second can arm play.
                if now.wrapping_sub(self.since) < START_MS
                    && (COUNTDOWN_TICKS - HZ..COUNTDOWN_TICKS).contains(&tick)
                    && tick % RETRY_TICKS == 0 && self.sent & (1 << (tick / RETRY_TICKS)) != 0 {
                    self.acknowledged = true;
                }
            }
            (Seat::Guest, PlayPhase::Waiting | PlayPhase::Countdown { .. }, Body::Countdown) => {
                if tick >= COUNTDOWN_TICKS || self.countdown.is_some_and(|t| t >= tick) { return; }
                if self.dedicated && self.phase == PlayPhase::Waiting
                    && !self.duel.apply_starts(halo_net::play::dedicated_rows(start)) { return; }
                self.start = start;
                self.countdown = Some(tick);
                self.pending_ack = true;
                self.contact = Some(now);
                self.phase = PlayPhase::Countdown { remaining: COUNTDOWN_TICKS - tick };
            }
            (Seat::Guest, PlayPhase::Waiting | PlayPhase::Countdown { .. }, Body::ArenaCountdown {
                local_seat, player_count, active_mask, team_mask, starts,
            }) => {
                if tick >= COUNTDOWN_TICKS || self.countdown.is_some_and(|t| t >= tick) { return; }
                if self.phase == PlayPhase::Waiting {
                    let colors = self.duel.armor_colors;
                    if !self.duel.configure_arena(
                        local_seat as usize,
                        player_count as usize,
                        active_mask,
                        team_mask,
                        starts,
                        colors,
                    ) {
                        return;
                    }
                    self.dedicated = true;
                    self.arena_mode = true;
                    self.arena_local_seat = local_seat as usize;
                    self.arena_player_count = player_count as usize;
                    self.arena_active_mask = active_mask;
                    self.arena_team_mask = team_mask;
                }
                self.start = start;
                self.countdown = Some(tick);
                self.pending_ack = true;
                self.contact = Some(now);
                self.phase = PlayPhase::Countdown { remaining: COUNTDOWN_TICKS - tick };
            }
            // Warmup -> Live: the server announces the zero-reload reset under the OLD start nonce
            // (accepted by the nonce gate above). Resends of an applied epoch are no-ops, and the
            // new `ArenaCountdown` nonce is then accepted from `Waiting`.
            (Seat::Guest, _, Body::PhaseReset { epoch, .. }) if self.dedicated => {
                self.begin_live_reset(epoch);
            }
            // Shared Warmup chat broadcast: purely client-local toast, no sim state.
            (Seat::Guest, _, Body::Chat(msg)) => {
                self.duel.world.push_chat_toast(msg.sender_str(), msg.text_str());
                self.contact = Some(now);
            }
            (Seat::Guest, PlayPhase::Countdown { .. }, Body::Pong) if self.dedicated => {
                self.timing.echo(tick, now);
            }
            (Seat::Guest, PlayPhase::Playing | PlayPhase::Results, Body::Ping) => {
                self.pending_pong = Some(tick);
                self.contact = Some(now);
            }
            (Seat::Host, PlayPhase::Results, Body::ResultAck { kills, deaths }) => {
                if self.result.is_some_and(|r| r.tick == tick && r.kills == kills && r.deaths == deaths) {
                    self.result_acked = true;
                }
            }
            (Seat::Host, PlayPhase::Playing, Body::Input { count, samples }) => {
                let current = self.world().tick_count;
                for (i, sample) in samples.into_iter().take(count as usize).enumerate() {
                    let t = tick.wrapping_sub(i as u32);
                    if t.wrapping_sub(current) < WINDOW as u32 && self.history.get(t).is_none() {
                        self.history.put(t, sample);
                        self.contact = Some(now);
                    }
                }
            }
            (Seat::Guest, phase, Body::Snapshot { accepted, players, pickups, projectiles, effects }) => {
                if self.stale_start != 0 && start == self.stale_start { return; }
                let first = matches!(phase, PlayPhase::Countdown { .. }) && self.acknowledged;
                if !first && (phase != PlayPhase::Playing || !newer(tick, self.world().tick_count)) {
                    return;
                }
                if players.iter().any(|p| !p.valid_equipment()
                    || !(1..=self.duel.starts.len).contains(&(p.next_start as usize))) {
                    return;
                }
                if players.iter().enumerate().any(|(i, p)| {
                    let b = &self.world().bipeds[i];
                    p.kills < b.kills || p.deaths < b.deaths
                }) { return; }
                if !projectiles.valid() || !self.duel.items.accepts(self.world(), &pickups, &players) {
                    return;
                }
                if !first {
                    let previous = (self.world().tick_count, self.duel.player_state(Seat::Host));
                    self.motions[0].push(previous, tick, &players[0], now.wrapping_sub(self.contact.unwrap()), self.dedicated);
                }
                self.begin_guest_frame();
                if first && tick == 0 {
                    // A round's initial state establishes the event counters.
                    for (h, p) in self.duel.humans.iter_mut().zip(players) { h.shots = p.shots; }
                    for bd in &mut self.duel.world.blood_decals { *bd = crate::Decal::EMPTY; }
                    self.duel.world.announce_mp_match_start();
                }
                // A stalled client may receive several snapshots before the
                // next local step. Never advance gameplay on the replica.
                if !first {
                    let gap = tick.wrapping_sub(self.world().tick_count);
                    self.duel.world.catch_up_particles(gap.saturating_sub(self.particle_frames as u32));
                }
                self.particle_frames = 0;
                self.duel.items.restore(self.duel.world, &pickups);
                self.flights.restore(self.duel.world, tick, &projectiles);
                self.restore(tick, first, players);
                for event in effects.unseen(&mut self.last_effect) {
                    self.duel.world.replay_impact(event);
                }
                self.contact = Some(now);
                self.phase = PlayPhase::Playing;
                self.freeze_if_won(now);
                self.update_guest_lead(first, tick, accepted, now);
            }
            (Seat::Guest, phase, Body::ArenaSnapshot {
                accepted, local_seat, player_count, active_mask, team_mask, bot_mask,
                pings, event, local, remotes, pickups, projectiles, vehicles, objective, effects,
            }) => {
                if self.stale_start != 0 && start == self.stale_start { return; }
                let jip_first = phase == PlayPhase::Waiting && self.dedicated;
                let first = jip_first || (matches!(phase, PlayPhase::Countdown { .. }) && self.acknowledged);
                if !first && (phase != PlayPhase::Playing || !newer(tick, self.world().tick_count)) {
                    return;
                }
                let lseat = local_seat as usize;
                let pcount = player_count as usize;
                if jip_first {
                    self.start = start;
                    self.acknowledged = true;
                    self.arena_mode = true;
                    self.arena_local_seat = lseat;
                    self.arena_player_count = pcount;
                    self.arena_active_mask = active_mask;
                    self.arena_team_mask = team_mask;
                    self.duel.arena_mode = true;
                    self.duel.player_count = pcount;
                    self.duel.active_mask = active_mask;
                    self.duel.team_mask = team_mask;
                    self.duel.world.player_index = lseat;
                    self.duel.world.mp_config.player_team =
                        seat_team(self.duel.world.mp_config.mode, lseat, team_mask);
                    // Ensure all seats up to pcount have initialized Biped structs before restore_arena.
                    for s in 0..pcount {
                        if !self.duel.world.bipeds[s].is_player {
                            let mut b = Biped::human(local.position, local.yaw);
                            b.name_id = s as u8;
                            self.duel.world.bipeds[s] = b;
                        }
                    }
                } else {
                    if !self.arena_mode || lseat != self.arena_local_seat || pcount < self.arena_player_count || pcount > MAX_PLAYERS {
                        return;
                    }
                    // Mid-match JIP: grow player_count cleanly when a new player joins an active match!
                    if pcount > self.arena_player_count {
                        for s in self.arena_player_count..pcount {
                            let rp = remotes[s].map_or(local, RemotePlayer::to_player);
                            let mut b = Biped::human(rp.position, rp.yaw);
                            b.name_id = s as u8;
                            self.duel.world.bipeds[s] = b;
                            self.duel.humans[s].shots = rp.shots;
                            self.motions[s] = motion::Motion::default();
                        }
                        self.arena_player_count = pcount;
                        self.duel.player_count = pcount;
                    }
                }
                if !local.valid_equipment() || !(1..=self.duel.starts.len).contains(&(local.next_start as usize)) {
                    return;
                }
                if !jip_first
                    && (local.kills < self.world().bipeds[lseat].kills
                        || local.deaths < self.world().bipeds[lseat].deaths)
                {
                    return;
                }
                for s in 0..pcount {
                    if s == lseat { continue; }
                    let Some(r) = remotes[s] else { return };
                    // If a previously vacated seat is reused by a JIP player, its kills/deaths reset to 0!
                    let seat_was_active = (self.arena_active_mask & (1 << s)) != 0;
                    let seat_now_active = (active_mask & (1 << s)) != 0;
                    let reused_seat = !seat_was_active && seat_now_active;
                    if !jip_first && !reused_seat {
                        let b = &self.world().bipeds[s];
                        if r.kills < b.kills || r.deaths < b.deaths {
                            return;
                        }
                    }
                }
                if !projectiles.valid() || !vehicles.valid() || !objective.valid() || !self.duel.items.accepts(self.world(), &pickups, &[local]) {
                    return;
                }
                let prev_tick = self.world().tick_count;
                let snap_dt_ms = if !first { now.wrapping_sub(self.contact.unwrap()) } else { 0 };
                let prev_vehicles: [crate::vehicle::Vehicle; halo_net::play::vehicles::ARENA_VEHICLES] =
                    core::array::from_fn(|vi| self.duel.world.vehicles[vi]);
                let old_local_veh = if !first {
                    if let Some((vi, crate::vehicle::SeatRole::Driver)) = self.duel.world.biped_vehicle(lseat) {
                        self.presentation_vehicle(vi, now).map(|pv| (vi, pv.pos, pv.yaw))
                    } else {
                        None
                    }
                } else {
                    None
                };
                if !first {
                    self.stats.snap_gap_max_ms = self.stats.snap_gap_max_ms.max(snap_dt_ms);
                    for s in 0..pcount {
                        if s == lseat || (active_mask & (1 << s)) == 0 {
                            continue;
                        }
                        if let Some(r) = remotes[s] {
                            let prev = (prev_tick, self.duel.player_state_seat(s));
                            let rp = r.to_player();
                            self.motions[s].push(prev, tick, &rp, snap_dt_ms, true);
                        }
                    }
                }
                self.begin_guest_frame();
                if first && (tick == 0 || jip_first) {
                    self.duel.humans[lseat].shots = local.shots;
                    for s in 0..pcount {
                        if s != lseat {
                            if let Some(r) = remotes[s] {
                                self.duel.humans[s].shots = r.shots;
                            }
                        }
                    }
                    for bd in &mut self.duel.world.blood_decals { *bd = crate::Decal::EMPTY; }
                    if !jip_first {
                        self.duel.world.announce_mp_match_start();
                    }
                }
                if !first {
                    let gap = tick.wrapping_sub(self.world().tick_count);
                    self.duel.world.catch_up_particles(gap.saturating_sub(self.particle_frames as u32));
                }
                self.particle_frames = 0;
                self.arena_active_mask = active_mask;
                self.arena_team_mask = team_mask;
                self.duel.active_mask = active_mask;
                self.duel.team_mask = team_mask;
                self.duel.bot_mask = bot_mask;
                self.duel.world.mp_pings = pings;
                self.duel.world.mp_bot_mask = bot_mask;
                self.stats.snaps = self.stats.snaps.saturating_add(1);
                if let Some(&my_ping) = pings.get(lseat) {
                    if my_ping < u16::MAX {
                        self.stats.ping_last_ms = my_ping;
                        self.stats.ping_max_ms = self.stats.ping_max_ms.max(my_ping);
                    }
                }
                if event.seq != 0 && event.seq != self.last_arena_event_seq {
                    self.last_arena_event_seq = event.seq;
                    if !jip_first && event.kind != halo_net::play::ARENA_EVENT_NONE {
                        self.duel.world.mp_notice_kind = event.kind;
                        self.duel.world.mp_notice_seat = event.seat;
                        self.duel.world.mp_notice_ticks = 120;
                    }
                }
                let glass = self.duel.world.broken_glass;
                let glass_len = self.duel.world.broken_glass_count as usize;
                let vcol = self.duel.col.with_broken_glass(&glass[..glass_len]);
                self.duel.items.restore(self.duel.world, &pickups);
                let suppress_fire_veh = if self.pred.veh_unacked_shots > 0 {
                    vehicles.0.iter().enumerate().find_map(|(vi, opt)| {
                        let sv = (*opt)?;
                        let is_op = match sv.kind {
                            halo_net::play::vehicles::KIND_WARTHOG => sv.seats[1] as usize == lseat,
                            halo_net::play::vehicles::KIND_GHOST
                            | halo_net::play::vehicles::KIND_BANSHEE
                            | halo_net::play::vehicles::KIND_SCORPION => sv.seats[0] as usize == lseat,
                            _ => false,
                        };
                        is_op.then_some(vi)
                    })
                } else {
                    None
                };
                let is_ff_snap = matches!(objective, halo_net::play::objective::ObjectiveState::Firefight(_));
                if !is_ff_snap {
                    let shot_deltas = self.duel.world.restore_arena_vehicles_ex(&vehicles, vcol, suppress_fire_veh);
                    if let Some(vi) = suppress_fire_veh {
                        self.pred.veh_unacked_shots = self.pred.veh_unacked_shots.saturating_sub(shot_deltas[vi]);
                        if self.pred.veh_unacked_shots == 0 {
                            self.pred.veh_unacked_ttl = 0;
                        }
                    }
                    if !first {
                        for vi in 0..halo_net::play::vehicles::ARENA_VEHICLES {
                            self.veh_motions[vi].push(
                                prev_tick,
                                &prev_vehicles[vi],
                                tick,
                                &self.duel.world.vehicles[vi],
                                snap_dt_ms,
                                true,
                            );
                        }
                    } else {
                        self.veh_motions = core::array::from_fn(|_| vehicle_motion::VehicleMotion::default());
                        self.veh_smooth.reset();
                    }
                }
                self.flights.restore_arena(
                    self.duel.world,
                    tick,
                    &projectiles,
                    self.pred.veh_unacked_sec > 0,
                    self.pred.veh_unacked_shots > 0,
                );
                self.restore_arena(tick, first, lseat, pcount, active_mask, team_mask, local, remotes);
                self.duel.world.apply_wire_objective(first, objective);
                self.sync_local_zoom();
                for event in effects.unseen(&mut self.last_effect) {
                    self.duel.world.replay_impact(event);
                }
                self.contact = Some(now);
                self.phase = PlayPhase::Playing;
                self.freeze_if_arena_won(now);
                self.last_accepted = accepted;
                self.update_guest_lead(first, tick, accepted, now);
                // Smoothly blend any small discrepancy between our previously rendered local driven vehicle
                // and the newly re-predicted vehicle pose after this authoritative snapshot!
                if !first {
                    if let Some((vi, crate::vehicle::SeatRole::Driver)) = self.duel.world.biped_vehicle(lseat) {
                        if let Some((old_vi, old_pos, old_yaw)) = old_local_veh {
                            if old_vi == vi {
                                let fresh = self.predict_local_vehicle_raw(vi);
                                self.veh_smooth.reconcile(vi, old_pos, old_yaw, fresh.pos, fresh.yaw);
                            } else {
                                self.veh_smooth.reset();
                            }
                        } else {
                            self.veh_smooth.reset();
                        }
                    } else {
                        self.veh_smooth.reset();
                    }
                }
            }
            _ => {}
        }
    }

    fn step(&mut self, now: u32, local: Movement) -> Result<Option<Packet>, LoadFailure> {
        self.contact.get_or_insert(now);
        if self.phase == PlayPhase::Aborted || self.timed_out(now) {
            return self.abort(LoadFailure::Timeout);
        }
        if self.ticket.seat == Seat::Guest {
            self.begin_guest_frame();
            self.guest_frame_open = false;
        } else if self.phase == PlayPhase::Results {
            // Retrying the frozen result must not repeat the winning action.
            self.duel.world.audio_queue.clear_tick();
            self.duel.world.step_announcer_and_mp_hud();
            self.duel.world.last_shot_hit = false;
        }
        if self.phase == PlayPhase::Results { return self.retry_result(now); }
        if self.phase != PlayPhase::Playing {
            return self.start_round(now);
        }
        if self.ticket.seat == Seat::Guest {
            self.stats.frames = self.stats.frames.saturating_add(1);
            if let Some(prev_ms) = self.pred.last_step_ms {
                let dt = now.wrapping_sub(prev_ms);
                if dt < 10_000 {
                    self.stats.frame_dt_max_ms = self.stats.frame_dt_max_ms.max(dt);
                }
            }
            self.pred.last_step_ms = Some(now);
            self.pred.tick_down();
            self.veh_smooth.decay_tick();
            // Advance the local view and head-anchored hover nametags at 30 Hz between 15 Hz snapshots.
            let glass = self.duel.world.broken_glass;
            let glass_len = self.duel.world.broken_glass_count as usize;
            let col = self.duel.col.with_broken_glass(&glass[..glass_len]);
            let w = &mut *self.duel.world;
            w.teleport_flash_ticks = w.teleport_flash_ticks.saturating_sub(1);
            w.step_reticle_hover_name(col);
            let local = if w.bipeds[w.player_index].health > 0. {
                w.step_local_viewmodel();
                local
            } else {
                self.pred.reset_actions();
                self.local_zoom_level = 0;
                w.bipeds[w.player_index].zoom_level = 0;
                w.bipeds[w.player_index].scoped = false;
                Movement::default()
            };
            if self.arena_mode && self.dedicated {
                self.predict_local_actions(local);
            }
            // A faster device must not outrun the host's receive window. If
            // full, repeat the last bundle unchanged until a snapshot arrives.
            self.pending = Movement {
                jump: self.pending.jump || local.jump,
                melee: self.pending.melee || local.melee,
                change_weapon: self.pending.change_weapon || local.change_weapon,
                reload: self.pending.reload || local.reload,
                use_action: self.pending.use_action || local.use_action,
                fire: self.pending.fire || local.fire,
                throw_grenade: self.pending.throw_grenade || local.throw_grenade,
                change_grenade: self.pending.change_grenade || local.change_grenade,
                ..local
            };
            let hold_excess = core::mem::take(&mut self.shed_one);
            if !hold_excess && self.next_input.wrapping_sub(self.world().tick_count) < self.lead + SLACK {
                self.history.put(self.next_input, core::mem::take(&mut self.pending));
                self.next_input = self.next_input.wrapping_add(1);
            }
            // Reply to 1 Hz live server RTT ping promptly, but defer up to 3 ticks if the
            // player just pressed a combat action so shots/grenades/D-pad never stall 33 ms.
            let has_action = local.fire
                || local.throw_grenade
                || local.melee
                || local.change_weapon
                || local.change_grenade
                || local.jump
                || local.reload
                || local.use_action;
            // One queued Warmup chat line rides the play channel in place of this tick's input
            // bundle (inputs are 3x redundant, so one skipped datagram costs nothing).
            if let Some(chat) = self.pending_chat.take() {
                return Ok(Some(Packet {
                    start: self.start,
                    tick: self.next_input.wrapping_sub(1),
                    body: Body::ChatSend(chat),
                }));
            }
            if self.pending_pong.is_some() {
                if !has_action || self.pong_defer >= 3 {
                    self.pong_defer = 0;
                    let ping_token = self.pending_pong.take().unwrap();
                    return Ok(Some(Packet { start: self.start, tick: ping_token, body: Body::PingEcho }));
                } else {
                    self.pong_defer += 1;
                }
            }
            let tick = self.next_input.wrapping_sub(1);
            let mut samples = [Movement::default(); 3];
            let mut count = 0;
            for (i, sample) in samples.iter_mut().enumerate() {
                let Some(input) = self.history.get(tick.wrapping_sub(i as u32)) else { break };
                *sample = input;
                count += 1;
            }
            return Ok(Some(Packet { start: self.start, tick, body: Body::Input { count, samples } }));
        }
        let tick = self.world().tick_count;
        let guest = if let Some(m) = self.history.get(tick) {
            self.last_accepted = Some(tick);
            self.held = m.held();
            m
        } else if self.last_accepted.is_some_and(|t| tick.wrapping_sub(t) <= 2) {
            self.held
        } else {
            Movement::default()
        };
        if self.duel.advance(Frame { tick, host: local, guest }).is_err() {
            return self.abort(LoadFailure::Cancelled);
        }
        if self.freeze_if_won(now) { return self.retry_result(now); }
        if self.world().tick_count % 2 == 0 { self.snapshot() } else { Ok(None) }
    }
}

impl NetworkDuel<'_> {
    pub fn enable_dedicated_starts(&mut self) { self.dedicated = true; }

    /// Warmup rules on/off (no score-limit win, 1 s respawns, nothing persisted).
    pub fn set_warmup(&mut self, on: bool) { self.duel.set_warmup(on); }
    pub fn is_warmup(&self) -> bool { self.duel.is_warmup() }
    pub fn warmup_epoch(&self) -> u8 { self.duel.warmup_epoch() }

    /// Client-local Warmup chat toast (`sender: text`), zero wire cost. Newest 3 lines, 150 ticks each.
    pub fn push_chat_toast(&mut self, sender: &str, text: &str) {
        self.duel.world.push_chat_toast(sender, text);
    }
    /// Live toasts, oldest first (max 3). Aged automatically once per sim / replica frame.
    pub fn chat_toasts(&self) -> &[crate::ChatToast] { self.duel.world.chat_toasts() }
    pub fn step_chat_toasts(&mut self) { self.duel.world.step_chat_toasts(); }

    /// Zero-reload Warmup -> Live reset, authoritative side (`starts` from
    /// `Duel::dedicated_arena_starts` / `fresh_arena_starts`). Deterministic; ignores
    /// `epoch < warmup_epoch()`; returns `true` without re-running if already applied.
    /// Also clears every prediction / input-history / motion buffer and returns to `Waiting`
    /// so the next `ArenaCountdown` nonce is accepted.
    pub fn reset_for_live(&mut self, epoch: u8, starts: [u8; MAX_PLAYERS]) -> bool {
        match self.duel.live_reset_state(epoch) {
            LiveReset::Stale => return false,
            LiveReset::Applied => return true,
            LiveReset::Pending => {}
        }
        if !self.duel.reset_for_live(epoch, starts) { return false; }
        self.clear_play_buffers();
        true
    }

    /// Replica side of `Body::PhaseReset`: same reset, but every seat stays on its current start
    /// row until the authoritative `ArenaCountdown` rows arrive. Ignores stale epochs.
    pub fn begin_live_reset(&mut self, epoch: u8) -> bool {
        match self.duel.live_reset_state(epoch) {
            LiveReset::Stale => return false,
            LiveReset::Applied => return true,
            LiveReset::Pending => {}
        }
        if !self.duel.reset_for_live_in_place(epoch) { return false; }
        self.clear_play_buffers();
        true
    }

    /// Queue one Warmup/arena chat line for the dedicated server (`Body::ChatSend`). The server
    /// echoes it back as `Body::Chat` for everyone, which feeds [`Self::chat_toasts`]. Returns
    /// `false` (nothing queued) for non-dedicated play, an unfinished previous line, or when the
    /// round is not in Warmup. Single-shot: a lost datagram drops the line (the server also
    /// rate-limits each client to one line per 2 s).
    pub fn queue_chat(&mut self, text: halo_net::lobby::ChatText) -> bool {
        if self.ticket.seat != Seat::Guest || !self.dedicated || !self.is_warmup()
            || self.pending_chat.is_some() || !text.valid() || text.len == 0 {
            return false;
        }
        self.pending_chat = Some(text);
        true
    }

    #[cfg(test)]
    pub(super) fn world_mut_for_test(&mut self) -> &mut World { self.duel.world }

    #[cfg(test)]
    pub(super) fn reset_state_for_test(&self) -> (bool, Option<u32>, bool, u32) {
        (self.history.0.iter().all(Option::is_none), self.last_accepted, self.acknowledged, self.stale_start)
    }

    fn clear_play_buffers(&mut self) {
        if self.start != 0 { self.stale_start = self.start; }
        self.phase = PlayPhase::Waiting;
        self.timing = Timing::default();
        self.lead = LEAD;
        self.start = 0;
        self.since = 0;
        self.sent = 0;
        self.acknowledged = false;
        self.countdown = None;
        self.pending_ack = false;
        self.history = History::default();
        self.last_accepted = None;
        self.held = Movement::default();
        self.next_input = 0;
        self.pending = Movement::default();
        self.guest_frame_open = false;
        self.result = None;
        self.arena_result = None;
        self.result_acked = false;
        self.last_result_tx = None;
        self.motions = core::array::from_fn(|_| motion::Motion::default());
        self.veh_motions = core::array::from_fn(|_| vehicle_motion::VehicleMotion::default());
        self.veh_smooth.reset();
        self.pending_pong = None;
        self.pending_chat = None;
        self.pong_defer = 0;
        self.last_arena_event_seq = 0;
        self.lead_check = 0;
        self.lead_floor = LEAD;
        self.clean_snaps = 0;
        self.late_snaps = 0;
        self.last_decay_tick = None;
        self.excess_snaps = 0;
        self.shed_one = false;
        self.flights = projectiles::History::default();
        self.last_effect = None;
        self.particle_frames = 0;
        self.pred = PredActions::default();
        self.local_zoom_level = 0;
        #[cfg(feature = "duel-trace")]
        { self.corrected = None; }
    }
    pub fn set_armor_colors(&mut self, colors: [u8; 2]) {
        self.duel.set_armor_colors(colors);
    }
    pub fn set_arena_armor_colors(&mut self, colors: [u8; MAX_PLAYERS]) {
        self.duel.set_arena_armor_colors(colors);
    }
    pub fn set_helmets(&mut self, helmets: [u8; 2]) {
        self.duel.set_helmets(helmets);
    }
    pub fn set_arena_helmets(&mut self, helmets: [u8; MAX_PLAYERS]) {
        self.duel.set_arena_helmets(helmets);
    }
    pub fn set_visors(&mut self, visors: [u8; 2]) {
        self.duel.set_visors(visors);
    }

    pub fn set_armor_parts(&mut self, parts: [pack_format::campaign::Armor; MAX_PLAYERS]) {
        self.duel.set_armor_parts(parts);
    }

    pub fn set_arena_visors(&mut self, visors: [u8; MAX_PLAYERS]) {
        self.duel.set_arena_visors(visors);
    }

    pub fn take_hitmarker_audio(&mut self) -> u8 {
        let k = self.duel.world.hitmarker_audio_pending;
        self.duel.world.hitmarker_audio_pending = crate::HITMARKER_NONE;
        k
    }
    /// Edge-triggered client-local death-cam spectating (`[L]` prev / `[R]` next) across living teammates.
    pub fn update_death_spectate(&mut self, prev_edge: bool, next_edge: bool) -> Option<usize> {
        self.duel.world.update_death_spectate(prev_edge, next_edge)
    }
    pub fn is_arena(&self) -> bool { self.arena_mode }
    pub fn local_seat(&self) -> usize {
        if self.arena_mode { self.arena_local_seat } else { slot(self.ticket.seat) }
    }
    pub fn player_count(&self) -> usize {
        if self.arena_mode { self.arena_player_count } else { 2 }
    }
    pub fn active_mask(&self) -> u8 { self.duel.active_mask }

    pub fn phase(&self) -> PlayPhase { self.phase }
    pub fn world(&self) -> &World { self.duel.world() }
    #[cfg(test)]
    pub(super) fn world_mut(&mut self) -> &mut World { &mut self.duel.world }
    #[cfg(feature = "duel-trace")]
    pub fn trace_view(&self) -> (u32, Option<(u32, [f32; 3])>, u16, u16) {
        let seat = self.local_seat();
        let shots = self.duel.humans[seat].shots;
        (self.next_input, self.corrected, shots.fired, shots.hits)
    }

    pub fn last_accepted(&self) -> Option<u32> { self.last_accepted }

    pub fn net_stats(&self) -> NetStats {
        let mut s = self.stats;
        if s.lead_min == u8::MAX { s.lead_min = 0; }
        s
    }

    /// Current client-side optical zoom stage (`0` = 1x, `1` = 2x, `2` = 10x).
    pub fn local_zoom_level(&self) -> u8 {
        self.local_zoom_level
    }

    /// Guest/dedicated clients pre-scale `Movement` look axes by Halo's zoom ratio
    /// because the authoritative server holds `zoom_level = 0`. Local Host applies
    /// `zoom_level` directly inside `Biped::apply_look`.
    pub fn scales_zoom_in_movement(&self) -> bool {
        self.ticket.seat == Seat::Guest
    }

    /// Client-local helmet flashlight setter for dark online co-op maps (`ff_spark`) — zero wire overhead.
    pub fn set_local_flashlight(&mut self, on: bool) {
        let lseat = self.local_seat();
        let w = &mut *self.duel.world;
        if lseat < w.bipeds.len() {
            w.bipeds[lseat].flashlight = on;
        }
    }

    /// Client-local helmet flashlight toggle for dark online co-op maps (`ff_spark`) with click SFX.
    pub fn toggle_local_flashlight(&mut self, play_sfx: bool) {
        let lseat = self.local_seat();
        let w = &mut *self.duel.world;
        if lseat < w.bipeds.len() {
            w.bipeds[lseat].flashlight = !w.bipeds[lseat].flashlight;
            if play_sfx {
                w.audio_queue.push_2d(pack_format::SoundId::AssaultRifleDryFire, 0.55);
            }
        }
    }

    /// Apply local `[SELECT]` scope toggle and Offline-identical descope rules
    /// (death, weapon swap, reload, melee, flag carry, non-scopeable weapon, or
    /// Driver/LAAG vehicle seat) directly to the local player's `Biped` for FOV,
    /// FP weapon hiding, HUD scope vignette, and long-range hover nametags.
    pub fn update_local_zoom(&mut self, toggle: bool, melee: bool, reload: bool, swap: bool) {
        let lseat = self.local_seat();
        let w = &mut *self.duel.world;
        if self.phase != PlayPhase::Playing || lseat >= w.bipeds.len() {
            self.local_zoom_level = 0;
            if lseat < w.bipeds.len() {
                w.bipeds[lseat].zoom_level = 0;
                w.bipeds[lseat].scoped = false;
            }
            return;
        }
        let carrying_flag = w.mp_objective.is_carrying_objective_weapon(lseat);
        let can_scope = w.bipeds[lseat].active
            && w.bipeds[lseat].health > 0.0
            && !w.fp_weapon.unarmed
            && !carrying_flag
            && w.seat_allows_handheld_weapons(lseat);
        if !can_scope || melee || reload || swap {
            self.local_zoom_level = 0;
            w.bipeds[lseat].zoom_level = 0;
            w.bipeds[lseat].scoped = false;
            return;
        }
        let b = &mut w.bipeds[lseat];
        let kind = b.weapons[(b.active_weapon as usize).min(1)].kind;
        let max_zoom: u8 = match kind {
            crate::WeaponKind::SniperRifle => 2,
            crate::WeaponKind::Pistol | crate::WeaponKind::RocketLauncher => 1,
            _ => 0,
        };
        if max_zoom == 0 {
            self.local_zoom_level = 0;
        } else if toggle {
            self.local_zoom_level = (self.local_zoom_level + 1) % (max_zoom + 1);
        } else if self.local_zoom_level > max_zoom {
            self.local_zoom_level = 0;
        }
        b.zoom_level = self.local_zoom_level;
        b.scoped = self.local_zoom_level > 0;
    }

    fn sync_local_zoom(&mut self) {
        self.update_local_zoom(false, false, false, false);
    }

    /// Immediate zero-latency local visual/audio feedback for dedicated arena combat actions
    /// (fire, grenade throw, melee, weapon swap, reload, grenade switch).
    /// Authoritative damage, ammo, cooldowns, and spawns remain 100% server-controlled;
    /// incoming snapshots deduplicate against these pending predictions.
    fn predict_local_actions(&mut self, local: Movement) {
        let lseat = self.local_seat();
        let w = &mut *self.duel.world;
        if lseat >= w.bipeds.len() || w.bipeds[lseat].health <= 0. || w.fp_weapon.unarmed {
            return;
        }
        // 0. Zero-latency local vehicle weapon fire prediction (Ghost twin plasma, Warthog LAAG,
        // Banshee twin plasma + Fuel Rod, Scorpion 90mm Cannon + Coaxial MG).
        // Authoritative projectiles, damage, and `fire_seq` stay 100% server-controlled; incoming
        // snapshots deduplicate against `veh_unacked_shots` / `veh_unacked_sec`.
        if let Some((vi, role)) = w.biped_vehicle(lseat) {
            let v = w.vehicles[vi];
            match (v.kind, role) {
                (crate::vehicle::VehicleKind::Ghost, crate::vehicle::SeatRole::Driver) => {
                    if local.fire && self.pred.veh_fire_cd == 0 {
                        self.pred.veh_fire_cd = 5;
                        self.pred.veh_unacked_shots = self.pred.veh_unacked_shots.saturating_add(1);
                        self.pred.veh_unacked_ttl = 24;
                        self.stats.pred_shots = self.stats.pred_shots.saturating_add(1);
                        w.audio_queue.push_2d(pack_format::SoundId::PlasmaRifleFire, 0.90);
                        for side in [-0.36f32, 0.36f32] {
                            let m = v.local_to_world([0.78, -side, 0.18]);
                            w.spawn_particle(m, [0.0, 0.0, 0.12], 0xFFFF_E850, 0.06, 2);
                        }
                    }
                    return;
                }
                (crate::vehicle::VehicleKind::Warthog, crate::vehicle::SeatRole::Gunner) => {
                    if local.fire && self.pred.veh_fire_cd == 0 {
                        self.pred.veh_fire_cd = 3;
                        self.pred.veh_unacked_shots = self.pred.veh_unacked_shots.saturating_add(1);
                        self.pred.veh_unacked_ttl = 24;
                        self.stats.pred_shots = self.stats.pred_shots.saturating_add(1);
                        let pivot = v.local_to_world([-0.52, 0.0, 1.04]);
                        w.audio_queue.push_2d(pack_format::SoundId::WarthogChaingun, 0.95);
                        w.spawn_particle(pivot, [0.0, 0.0, 0.15], 0xE040_D0FF, 0.055, 2);
                    }
                    return;
                }
                (crate::vehicle::VehicleKind::Banshee, crate::vehicle::SeatRole::Driver) => {
                    if local.fire && self.pred.veh_fire_cd == 0 {
                        self.pred.veh_fire_cd = 5;
                        self.pred.veh_unacked_shots = self.pred.veh_unacked_shots.saturating_add(1);
                        self.pred.veh_unacked_ttl = 24;
                        self.stats.pred_shots = self.stats.pred_shots.saturating_add(1);
                        w.audio_queue.push_2d(pack_format::SoundId::PlasmaRifleFire, 0.92);
                        for side in [-0.52f32, 0.52f32] {
                            let m = v.local_to_world([1.05, -side, 0.45]);
                            w.spawn_particle(m, [0.0, 0.0, 0.10], 0xFFFF_E040, 0.07, 2);
                        }
                    }
                    if local.throw_grenade && self.pred.veh_sec_cd == 0 && v.boost_cooldown == 0 {
                        self.pred.veh_sec_cd = 45;
                        self.pred.veh_unacked_sec = 24;
                        w.vehicles[vi].boost_cooldown = 45;
                        w.audio_queue.push_2d(pack_format::SoundId::FuelRodFire, 0.96);
                        let m = v.local_to_world([1.18, 0.0, 0.32]);
                        w.spawn_particle(m, [0.0, 0.0, 0.3], 0xFF48_FF60, 0.18, 6);
                    }
                    return;
                }
                (crate::vehicle::VehicleKind::Scorpion, crate::vehicle::SeatRole::Driver) => {
                    if local.fire && self.pred.veh_sec_cd == 0 && v.boost_cooldown == 0 {
                        self.pred.veh_sec_cd = 105;
                        self.pred.veh_unacked_sec = 24;
                        w.vehicles[vi].boost_cooldown = 105;
                        w.audio_queue.push_2d(pack_format::SoundId::ScorpionCannon, 1.0);
                        w.hs_vm.add_explosion_shake(0.32);
                        let pivot = v.local_to_world([-0.70, 0.0, 1.25]);
                        w.spawn_particle(pivot, [0.0, 0.0, 0.55], 0xF058_B8FF, 0.34, 8);
                        w.spawn_particle(pivot, [0.0, 0.0, 0.95], 0xB898_A4B0, 0.42, 16);
                    }
                    if local.throw_grenade && self.pred.veh_fire_cd == 0 {
                        self.pred.veh_fire_cd = 4;
                        self.pred.veh_unacked_shots = self.pred.veh_unacked_shots.saturating_add(1);
                        self.pred.veh_unacked_ttl = 24;
                        self.stats.pred_shots = self.stats.pred_shots.saturating_add(1);
                        w.audio_queue.push_2d(pack_format::SoundId::WarthogChaingun, 0.88);
                        let pivot = v.local_to_world([-0.70, 0.0, 1.21]);
                        w.spawn_particle(pivot, [0.0, 0.0, 0.12], 0xE040_D0FF, 0.06, 2);
                    }
                    return;
                }
                _ => {}
            }
        }
        // Drivers and Warthog LAAG gunners do not fire/reload/swap handheld weapons;
        // Warthog passengers and Scorpion left/right tread riders do!
        if !w.seat_allows_handheld_weapons(lseat) {
            return;
        }
        let b = w.bipeds[lseat];
        let active_slot = self
            .pred
            .unacked_swap
            .map_or((b.active_weapon as usize).min(1), |(slot, _)| (slot as usize).min(1));
        let cur_slot = b.weapons[active_slot];
        let cur_kind = cur_slot.kind;

        let carrying_flag = w.mp_objective.is_carrying_objective_weapon(lseat);
        // 1. Weapon swap (D-Right tap; drops the carried flag instead of swapping guns)
        if local.change_weapon && !carrying_flag {
            let next_slot = 1 - active_slot;
            let next_kind = b.weapons[next_slot].kind;
            if next_kind != cur_kind {
                w.fp_weapon.on_weapon_swap(cur_kind, next_kind);
                self.pred.unacked_swap = Some((next_slot as u8, 22));
                self.pred.fire_cd = 10; // match swap raise gate
                self.stats.pred_swaps = self.stats.pred_swaps.saturating_add(1);
            }
        }

        // 2. Switch grenade type (L + D-Right)
        if local.change_grenade && b.grenades > 0 && b.plasma_grenades > 0 && self.pred.unacked_gswitch == 0 {
            w.audio_queue.push_2d(pack_format::SoundId::AssaultRifleDryFire, 0.55);
            self.pred.unacked_gswitch = 20;
        }

        // 3. Melee (D-Left, or R trigger while carrying the CTF flag or Oddball skull!)
        if (local.melee || (carrying_flag && local.fire)) && b.melee_cooldown == 0 && self.pred.melee_cd == 0 {
            if carrying_flag {
                if w.mp_objective.is_carrying_ball(lseat) {
                    w.fp_weapon.on_ball_melee();
                } else {
                    w.fp_weapon.on_flag_melee();
                }
                w.audio_queue.push_2d(pack_format::SoundId::FlagMelee, 0.92);
                self.pred.melee_cd = crate::FLAG_MELEE_COOLDOWN_TICKS;
                self.pred.unacked_melee = crate::FLAG_MELEE_COOLDOWN_TICKS + 2;
            } else {
                let cd = crate::weapon_melee_cooldown_ticks(cur_kind);
                w.fp_weapon.on_melee(cur_kind);
                w.audio_queue.push_2d(pack_format::SoundId::MeleeImpact, 0.42);
                self.pred.melee_cd = cd;
                self.pred.unacked_melee = cd + 2;
            }
            self.stats.pred_melees = self.stats.pred_melees.saturating_add(1);
        }

        // 4. Throw grenade (L tap — blocked while carrying CTF flag, matching retail `_weapon_prevents_grenade_throwing_bit`)
        if local.throw_grenade && !carrying_flag && b.grenade_cd == 0 && self.pred.grenade_cd == 0 {
            let use_plasma = b.selected_grenade == 1 && b.plasma_grenades > 0;
            let has_gren = if use_plasma { b.plasma_grenades > 0 } else { b.grenades > 0 };
            if has_gren {
                w.fp_weapon.on_throw_grenade(cur_kind);
                w.audio_queue.push_2d(pack_format::SoundId::FragThrow, 0.88);
                self.pred.grenade_cd = 18;
                self.pred.unacked_grenade = 22;
                self.stats.pred_grenades = self.stats.pred_grenades.saturating_add(1);
            }
        }

        // 5. Reload (L hold)
        if local.reload
            && !carrying_flag
            && b.reload_timer == 0
            && b.melee_cooldown == 0
            && self.pred.melee_cd == 0
            && self.pred.unacked_reload == 0
            && !matches!(cur_kind, crate::WeaponKind::PlasmaRifle | crate::WeaponKind::PlasmaPistol)
        {
            let spec = b.current_weapon_spec();
            if cur_slot.mag_ammo < spec.mag_size && cur_slot.reserve_ammo > 0 {
                w.fp_weapon.on_reload(cur_kind, cur_slot.mag_ammo == 0);
                if cur_kind != crate::WeaponKind::Shotgun {
                    w.play_reload_sound(lseat, cur_kind);
                }
                self.pred.unacked_reload = 22;
            }
        }

        // 6. Primary fire (R)
        let busy_throw = b.throw_anim_ticks > 0 || self.pred.grenade_cd > 3;
        let busy_reload = b.reload_timer > 0 || self.pred.unacked_reload > 0;
        let busy_melee = b.melee_cooldown > 0 || self.pred.melee_cd > 0;
        if local.fire
            && !carrying_flag
            && !busy_throw
            && !busy_reload
            && !busy_melee
            && self.pred.fire_cd == 0
            && (b.fire_cooldown <= 1 || self.pred.unacked_shots > 0)
        {
            let eff_mag = cur_slot.mag_ammo.saturating_sub(self.pred.unacked_shots);
            if eff_mag > 0 {
                let spec = b.current_weapon_spec();
                let cd = spec.fire_cooldown_ticks.max(2);
                self.pred.fire_cd = cd;
                self.pred.unacked_shots = self.pred.unacked_shots.saturating_add(1);
                self.stats.pred_shots = self.stats.pred_shots.saturating_add(1);
                w.fp_weapon.on_fire(cur_kind);
                w.play_fire_sound(lseat, cur_kind, false);
                if matches!(cur_kind, crate::WeaponKind::PlasmaRifle | crate::WeaponKind::PlasmaPistol) {
                    let (sy, cy) = crate::sim_sin_cos(b.yaw);
                    let (sp, cp) = crate::sim_sin_cos(b.pitch);
                    let sdir = [cy * cp, sy * cp, sp];
                    let eye = [
                        b.pos[0],
                        b.pos[1],
                        b.pos[2] + if b.crouching { crate::PLAYER_EYE_CROUCH } else { crate::PLAYER_EYE_STAND },
                    ];
                    let bpos = [
                        eye[0] + sdir[0] * 0.42 + sy * 0.08,
                        eye[1] + sdir[1] * 0.42 - cy * 0.08,
                        eye[2] + sdir[2] * 0.42 - 0.06,
                    ];
                    let bvel = [sdir[0] * 36.0, sdir[1] * 36.0, sdir[2] * 36.0];
                    let bkind = if cur_kind == crate::WeaponKind::PlasmaPistol { 1 } else { 0 };
                    w.spawn_visual_bolt(bkind, bpos, bvel, 12);
                }
            }
        }
    }

    pub fn result(&self) -> Option<RoundResult> { self.result }
    pub fn arena_result(&self) -> Option<ArenaRoundResult> { self.arena_result }

    fn update_guest_lead(&mut self, first: bool, tick: u32, accepted: Option<u32>, now: u32) {
        self.last_accepted = accepted;
        if let Some(a) = accepted {
            let lag = tick.wrapping_sub(a);
            if lag < 1000 {
                self.stats.ack_lag_max = self.stats.ack_lag_max.max(lag);
            }
        }
        let prev_lead = self.lead;
        if first {
            // On mid-match JIP (`timing.count == 0 && tick > 0`), start with 1 extra tick of headroom
            // (100 ms) so 60-100 ms ping players don't drop inputs on frame 1; low-ping links decay to 2 in ~1s.
            self.lead = if self.dedicated && self.timing.count == 0 && tick > 0 {
                3.clamp(LEAD, MAX_LEAD)
            } else {
                self.timing.lead()
            };
            self.lead_floor = LEAD;
            self.clean_snaps = 0;
            self.late_snaps = 0;
            self.last_decay_tick = None;
            self.excess_snaps = 0;
            self.shed_one = false;
            self.lead_check = tick;
        } else if self.dedicated {
            if self.last_decay_tick.is_some_and(|dt| tick.wrapping_sub(dt) <= 24)
                && accepted.is_none_or(|a| tick.wrapping_sub(a) >= 2)
            {
                self.lead = (self.lead + 1).min(MAX_LEAD);
                self.lead_floor = self.lead;
                self.last_decay_tick = None;
                self.clean_snaps = 0;
                self.late_snaps = 0;
                self.lead_check = tick;
            } else if accepted.is_none_or(|a| tick.wrapping_sub(a) >= 5) {
                self.clean_snaps = 0;
                self.late_snaps = 0;
                self.last_decay_tick = None;
                if tick.wrapping_sub(self.lead_check) >= MAX_LEAD + 2 {
                    self.lead = (self.lead + 3).min(MAX_LEAD);
                    self.lead_check = tick;
                }
            } else if accepted.is_some_and(|a| tick.wrapping_sub(a) <= 1) {
                self.late_snaps = 0;
                self.clean_snaps = self.clean_snaps.saturating_add(1);
                if self.clean_snaps >= 180 && self.lead_floor > LEAD {
                    self.lead_floor -= 1;
                }
                if self.lead > self.lead_floor
                    && self.clean_snaps >= 15
                    && tick.wrapping_sub(self.lead_check) >= 24
                {
                    self.lead -= 1;
                    self.clean_snaps = 0;
                    self.lead_check = tick;
                    self.last_decay_tick = Some(tick);
                }
            } else {
                // Persistent 2..=4 tick ack lag (e.g. Wi-Fi RTT rose 60-130 ms or JIP):
                // gently step lead up by +1 after 2 consecutive late snapshots so inputs stop dropping!
                self.clean_snaps = 0;
                self.late_snaps = self.late_snaps.saturating_add(1);
                if self.late_snaps >= 2 && tick.wrapping_sub(self.lead_check) >= 6 {
                    self.lead = (self.lead + 1).min(MAX_LEAD);
                    self.late_snaps = 0;
                    self.lead_check = tick;
                }
            }
        }
        if !first && self.lead > prev_lead {
            self.stats.lead_bumps = self.stats.lead_bumps.saturating_add(1);
        }
        let l8 = self.lead.min(255) as u8;
        self.stats.lead_min = self.stats.lead_min.min(l8);
        self.stats.lead_max = self.stats.lead_max.max(l8);
        self.stats.lead_last = l8;
        #[cfg(feature = "duel-trace")]
        if !first && self.next_input.wrapping_sub(tick) <= self.lead + SLACK {
            let local_pos = self.presentation_seat(self.local_seat(), now).position;
            self.corrected = Some((self.next_input, local_pos));
        }
        #[cfg(not(feature = "duel-trace"))]
        let _ = now;
        let target = tick.wrapping_add(self.lead);
        if first || newer(target, self.next_input) {
            // Backfill short PSP frame-dip gaps (1..=6 ticks) with continuous held movement
            // (never repeating edge actions) so the 3-sample redundant Input bundle stays contiguous!
            if self.dedicated && !first {
                let gap = target.wrapping_sub(self.next_input);
                if (1..=6).contains(&gap) {
                    for g in 0..gap {
                        let fill_tick = self.next_input.wrapping_add(g);
                        let fill_mv = self.history.held_or_idle(fill_tick);
                        self.history.put(fill_tick, fill_mv);
                        self.stats.gap_fills = self.stats.gap_fills.saturating_add(1);
                    }
                }
            }
            self.next_input = target;
            self.excess_snaps = 0;
            self.shed_one = false;
        } else if self.dedicated {
            if self.next_input != target && newer(self.next_input, target) {
                self.excess_snaps = self.excess_snaps.saturating_add(1);
                if self.excess_snaps >= 3 {
                    self.excess_snaps = 0;
                    self.shed_one = true;
                }
            } else {
                self.excess_snaps = 0;
                self.shed_one = false;
            }
        }
    }

    fn freeze_if_won(&mut self, now: u32) -> bool {
        if self.duel.world.is_warmup { return false; }
        let scores = SEATS.map(|s| self.duel.player(s).kills);
        let deaths = SEATS.map(|s| self.duel.player(s).deaths);
        let Some(result) = RoundResult::from_totals(self.ticket, self.world().tick_count, scores, deaths)
            else { return false };
        self.duel.world.mp_winner = result.winner as i8;
        self.duel.world.queue_announcer(pack_format::SoundId::AnnGameOver);
        self.result = Some(result);
        self.phase = PlayPhase::Results;
        self.contact = Some(now);
        true
    }

    fn freeze_if_arena_won(&mut self, now: u32) -> bool {
        if self.duel.world.is_warmup { return false; }
        let n = self.arena_player_count;
        let mut kills = [0u16; MAX_PLAYERS];
        let mut deaths = [0u16; MAX_PLAYERS];
        for i in 0..n {
            kills[i] = self.duel.world.bipeds[i].kills;
            deaths[i] = self.duel.world.bipeds[i].deaths;
        }
        let Some(res) = (if self.ticket.rules.mode.is_objective() || self.ticket.rules.mode.is_firefight() {
            let winner = self.duel.world.mp_winner;
            if winner >= 0 {
                ArenaRoundResult::from_objective(
                    self.ticket,
                    self.world().tick_count,
                    n as u8,
                    winner as u8,
                    kills,
                    deaths,
                )
            } else {
                None
            }
        } else {
            ArenaRoundResult::from_totals(
                self.ticket,
                self.world().tick_count,
                n as u8,
                self.arena_team_mask,
                kills,
                deaths,
            )
        }) else {
            return false;
        };
        self.duel.world.mp_winner = res.winner as i8;
        self.duel.world.queue_announcer(pack_format::SoundId::AnnGameOver);
        self.arena_result = Some(res);
        self.phase = PlayPhase::Results;
        self.contact = Some(now);
        true
    }

    fn retry_result(&mut self, now: u32) -> Result<Option<Packet>, LoadFailure> {
        if let Some(ar) = self.arena_result {
            if self.result_acked || self.last_result_tx.is_some_and(|t| now.wrapping_sub(t) < 200) {
                return Ok(None);
            }
            self.last_result_tx = Some(now);
            return Ok(Some(Packet {
                start: self.start,
                tick: ar.tick,
                body: Body::ArenaResultAck {
                    player_count: ar.player_count,
                    winner: ar.winner,
                    kills: ar.kills,
                    deaths: ar.deaths,
                },
            }));
        }
        let Some(r) = self.result else { return Ok(None) };
        if self.result_acked || self.last_result_tx.is_some_and(|t| now.wrapping_sub(t) < 200) {
            return Ok(None);
        }
        self.last_result_tx = Some(now);
        if self.ticket.seat == Seat::Host { return self.snapshot(); }
        Ok(Some(Packet { start: self.start, tick: r.tick,
            body: Body::ResultAck { kills: r.kills, deaths: r.deaths } }))
    }

    pub fn connection_slow(&self, now: u32) -> bool {
        matches!(self.phase, PlayPhase::Playing | PlayPhase::Results) && self.contact.is_some_and(|t| now.wrapping_sub(t) >= 1500)
    }

    fn timed_out(&self, now: u32) -> bool {
        self.contact.is_some_and(|t| now.wrapping_sub(t) >= CONTACT_TIMEOUT_MS)
    }

    fn abort(&mut self, reason: LoadFailure) -> Result<Option<Packet>, LoadFailure> {
        self.phase = PlayPhase::Aborted;
        Err(reason)
    }

    fn start_round(&mut self, now: u32) -> Result<Option<Packet>, LoadFailure> {
        if self.ticket.seat == Seat::Guest {
            let Some(tick) = self.countdown else { return Ok(None) };
            let elapsed = now.wrapping_sub(self.contact.unwrap()) * HZ / 1000;
            // Even at zero the guest waits for an authoritative snapshot.
            self.phase = PlayPhase::Countdown { remaining: COUNTDOWN_TICKS.saturating_sub(tick + elapsed) };
            if !self.pending_ack { return Ok(None); }
            self.pending_ack = false;
            if self.dedicated {
                if let Some(sent) = self.timing.probe(tick) { *sent = Some(now); }
            }
            self.acknowledged = true;
            return Ok(Some(Packet { start: self.start, tick, body: Body::Ack }));
        }
        if self.phase == PlayPhase::Waiting {
            self.since = now;
            self.start = (now as u64 * HZ as u64 / 1000) as u32 + COUNTDOWN_TICKS;
        }
        let elapsed = now.wrapping_sub(self.since) * HZ / 1000;
        if elapsed >= COUNTDOWN_TICKS {
            if !self.acknowledged { return self.abort(LoadFailure::Timeout); }
            self.phase = PlayPhase::Playing;
            self.contact = Some(now);
            self.duel.world.announce_mp_match_start();
            return self.snapshot();
        }
        self.phase = PlayPhase::Countdown { remaining: COUNTDOWN_TICKS - elapsed };
        let index = elapsed / RETRY_TICKS;
        if self.sent & (1 << index) != 0 { return Ok(None); }
        self.sent |= 1 << index;
        Ok(Some(Packet { start: self.start, tick: index * RETRY_TICKS, body: Body::Countdown }))
    }

    fn snapshot(&mut self) -> Result<Option<Packet>, LoadFailure> {
        let Some(body) = self.duel.snapshot_body(self.last_accepted) else {
            return self.abort(LoadFailure::Content);
        };
        Ok(Some(Packet { start: self.start, tick: self.world().tick_count, body }))
    }

    // Link receives zero or more packets before step. Clear once per guest
    // update, preserving feedback from any fresh snapshot in that batch.
    fn begin_guest_frame(&mut self) {
        if self.guest_frame_open { return; }
        self.guest_frame_open = true;
        let w = &mut *self.duel.world;
        w.audio_queue.clear_tick();
        w.step_chat_toasts();
        w.step_particles();
        self.particle_frames = self.particle_frames.saturating_add(1);
        w.last_shot_hit = false;
        w.last_damage_ticks = w.last_damage_ticks.saturating_sub(1);
        w.mp_objective.banner_ticks = w.mp_objective.banner_ticks.saturating_sub(1);
        if w.mp_objective.banner_ticks == 0 {
            w.mp_objective.banner = crate::objective::OBJ_BANNER_NONE;
        }
        w.mp_objective.flag_failure_cd = w.mp_objective.flag_failure_cd.saturating_sub(1);
        w.step_announcer_and_mp_hud();
    }

    #[allow(clippy::too_many_arguments)]
    fn emit_snapshot_kill_feed(
        w: &mut World,
        suppress: bool,
        local_seat: usize,
        count: usize,
        prev_active: [bool; MAX_PLAYERS],
        mut prev_kills: [u16; MAX_PLAYERS],
        prev_deaths: [u16; MAX_PLAYERS],
        killer_melee: [bool; MAX_PLAYERS],
        killer_shot: [bool; MAX_PLAYERS],
        killer_weapon: [u8; MAX_PLAYERS],
        killer_flags: [u8; MAX_PLAYERS],
    ) {
        if suppress {
            return;
        }
        for v in 0..count {
            if !prev_active[v] || w.bipeds[v].deaths <= prev_deaths[v] {
                continue;
            }
            let killer = (0..count).find(|&k| {
                k != v && prev_active[k] && w.bipeds[k].kills > prev_kills[k]
            });
            let (is_suicide, k_idx) = match killer {
                Some(k) => {
                    prev_kills[k] = prev_kills[k].saturating_add(1);
                    (false, k)
                }
                None => (true, v),
            };
            let mut kflags = if is_suicide { 0 } else { killer_flags[k_idx] };
            let cause = if is_suicide {
                crate::KILL_CAUSE_UNKNOWN
            } else if (kflags & halo_net::play::KILL_FLAG_SPLATTER) != 0 {
                crate::KILL_CAUSE_SPLATTER
            } else if (kflags & halo_net::play::KILL_FLAG_STICKY) != 0 {
                crate::KILL_CAUSE_GRENADE
            } else if let Some((vi, seat)) = w.biped_vehicle(k_idx) {
                match (w.vehicles[vi].kind, seat) {
                    (crate::vehicle::VehicleKind::Warthog, crate::vehicle::SeatRole::Gunner) => {
                        crate::KILL_CAUSE_TURRET
                    }
                    (crate::vehicle::VehicleKind::Scorpion, crate::vehicle::SeatRole::Driver) => {
                        crate::KILL_CAUSE_ROCKET
                    }
                    (
                        crate::vehicle::VehicleKind::Banshee | crate::vehicle::VehicleKind::Ghost,
                        crate::vehicle::SeatRole::Driver,
                    ) => crate::KILL_CAUSE_TURRET,
                    (_, crate::vehicle::SeatRole::Passenger)
                    | (crate::vehicle::VehicleKind::Scorpion, crate::vehicle::SeatRole::Gunner) => {
                        killer_weapon[k_idx]
                    }
                    (_, crate::vehicle::SeatRole::Driver) => {
                        kflags |= halo_net::play::KILL_FLAG_SPLATTER;
                        crate::KILL_CAUSE_SPLATTER
                    }
                    _ => crate::KILL_CAUSE_TURRET,
                }
            } else if killer_melee[k_idx]
                || (w.bipeds[k_idx].fire_anim_ticks == 0 && {
                    let kb = &w.bipeds[k_idx];
                    let kw = kb.weapons[(kb.active_weapon as usize).min(1)].kind;
                    let kflag = w.mp_objective.is_carrying_flag(k_idx).is_some();
                    crate::is_in_melee_hit_window(kw, kflag, kb.melee_cooldown)
                })
            {
                crate::KILL_CAUSE_MELEE
            } else if !killer_shot[k_idx] && w.bipeds[k_idx].fire_anim_ticks == 0 && w.bipeds[k_idx].throw_anim_ticks > 0 {
                crate::KILL_CAUSE_GRENADE
            } else {
                killer_weapon[k_idx]
            };
            let is_first_strike = !is_suicide && !w.mp_first_strike_awarded;
            if is_first_strike {
                w.mp_first_strike_awarded = true;
            }
            w.push_kill_feed(crate::KillFeedEntry {
                active: true,
                killer_name_id: k_idx as u8,
                victim_name_id: v as u8,
                killer_is_player: !is_suicide && k_idx == local_seat,
                victim_is_player: v == local_seat,
                killer_color: w.bipeds[k_idx].armor_color,
                victim_color: w.bipeds[v].armor_color,
                is_suicide,
                cause,
                ttl_ticks: 180,
            });
            if v == local_seat {
                w.mp_life_streak = 0;
                w.mp_multikill_count = 0;
                w.mp_multikill_timer = 0;
                w.bipeds[local_seat].current_spree = 0;
                if !is_suicide {
                    w.mp_killed_by_name_id = k_idx as u8;
                    w.mp_killed_by_ticks = 105;
                }
            } else if !is_suicide && k_idx == local_seat {
                w.mp_you_killed_name_id = v as u8;
                w.mp_you_killed_ticks = 95;
                w.trigger_hitmarker_kind(crate::HITMARKER_KILL);
                // Track local match telemetry for Career Stats (`best_spree`, `weapon_kills`).
                w.bipeds[local_seat].current_spree = w.bipeds[local_seat].current_spree.saturating_add(1);
                if w.bipeds[local_seat].current_spree > w.bipeds[local_seat].best_spree {
                    w.bipeds[local_seat].best_spree = w.bipeds[local_seat].current_spree;
                }
                if (cause as usize) < 8 {
                    w.bipeds[local_seat].weapon_kills[cause as usize] =
                        w.bipeds[local_seat].weapon_kills[cause as usize].saturating_add(1);
                }
                // 5 new Halo skill medals (First Strike, Sticky, Backsmack, Splatter, Headshot)!
                if is_first_strike {
                    w.award_skill_medal(crate::MEDAL_FIRST_STRIKE);
                }
                if (kflags & halo_net::play::KILL_FLAG_STICKY) != 0 {
                    w.award_skill_medal(crate::MEDAL_STICKY);
                } else if (kflags & halo_net::play::KILL_FLAG_BACKSMACK) != 0 {
                    w.award_skill_medal(crate::MEDAL_BACKSMACK);
                } else if (kflags & halo_net::play::KILL_FLAG_SPLATTER) != 0 {
                    w.award_skill_medal(crate::MEDAL_SPLATTER);
                } else if (kflags & halo_net::play::KILL_FLAG_HEADSHOT) != 0 {
                    w.award_skill_medal(crate::MEDAL_HEADSHOT);
                }
                // Multi-kill window (4.0s / 120 ticks): Double Kill -> Triple Kill -> Killtacular!
                if w.mp_multikill_timer > 0 {
                    w.mp_multikill_count = w.mp_multikill_count.saturating_add(1);
                } else {
                    w.mp_multikill_count = 1;
                }
                w.mp_multikill_timer = crate::MP_MULTIKILL_WINDOW_TICKS;
                match w.mp_multikill_count {
                    2 => {
                        w.push_mp_medal(crate::MEDAL_DOUBLE_KILL);
                        w.queue_announcer(pack_format::SoundId::AnnDoubleKill);
                    }
                    3 => {
                        w.push_mp_medal(crate::MEDAL_TRIPLE_KILL);
                        w.queue_announcer(pack_format::SoundId::AnnTripleKill);
                    }
                    n if n >= 4 => {
                        w.push_mp_medal(crate::MEDAL_KILLTACULAR);
                        w.queue_announcer(pack_format::SoundId::AnnKilltacular);
                    }
                    _ => {}
                }
                // Consecutive life kill streak: 5 = Killing Spree, 10 = Running Riot!
                w.mp_life_streak = w.mp_life_streak.saturating_add(1);
                if w.mp_life_streak == 5 {
                    w.push_mp_medal(crate::MEDAL_KILLING_SPREE);
                    w.queue_announcer(pack_format::SoundId::AnnKillingSpree);
                } else if w.mp_life_streak == 10 {
                    w.push_mp_medal(crate::MEDAL_RUNNING_RIOT);
                    w.queue_announcer(pack_format::SoundId::AnnRunningRiot);
                }
            }
        }
    }

    fn restore(&mut self, tick: u32, first: bool, players: [Player; 2]) {
        let w = &mut *self.duel.world;
        let old_notice = self.duel.humans[w.player_index].pickup.notice;
        let mut prev_active = [false; MAX_PLAYERS];
        let mut prev_kills = [0u16; MAX_PLAYERS];
        let mut prev_deaths = [0u16; MAX_PLAYERS];
        let mut killer_melee = [false; MAX_PLAYERS];
        let mut killer_shot = [false; MAX_PLAYERS];
        let mut killer_weapon = [crate::KILL_CAUSE_UNKNOWN; MAX_PLAYERS];
        let mut killer_flags = [0u8; MAX_PLAYERS];
        let mut local_hit_now = false;
        let mut enemy_shield_broke = false;
        for i in 0..2 {
            prev_active[i] = w.bipeds[i].active;
            prev_kills[i] = w.bipeds[i].kills;
            prev_deaths[i] = w.bipeds[i].deaths;
        }
        let mut incoming = false;
        let glass = w.broken_glass;
        let glass_len = w.broken_glass_count as usize;
        let col = self.duel.col.with_broken_glass(&glass[..glass_len]);
        let camo_step = tick.wrapping_sub(w.tick_count).clamp(1, 4) as u16;
        let mut teleports = [(false, [0.0f32; 3], [0.0f32; 3]); 2];
        for (i, p) in players.into_iter().enumerate() {
            let previous = self.duel.humans[i].shots;
            let b = &mut w.bipeds[i];
            let prev_pos = b.pos;
            let (hp, shield) = (b.health, b.shield);
            let old = b.weapons[b.active_weapon as usize].kind;
            let respawned = p.health > 0. && (hp <= 0. || b.deaths != p.deaths);
            if !first && !respawned && hp > 0.0 && p.health > 0.0 {
                teleports[i] = (true, prev_pos, p.position);
            }
            let fired = !respawned && p.shots.fired != previous.fired;
            let hit = !respawned && p.shots.hits != previous.hits;
            let melee = p.melee_cooldown > b.melee_cooldown;
            let is_flag_melee = w.mp_objective.is_carrying_objective_weapon(i);
            killer_melee[i] = melee;
            killer_shot[i] = hit || fired;
            killer_weapon[i] = p.shots.last_kind & 0x0F;
            killer_flags[i] = p.shots.last_kind & 0xF0;
            let threw_grenade = !respawned && p.grenade_cd > b.grenade_cd;
            let switched_grenade = !respawned && p.selected_grenade != b.selected_grenade
                && p.pickup.grenades == b.grenades && p.pickup.plasma == b.plasma_grenades;
            b.active_weapon = p.inventory.active;
            b.weapons = p.inventory.slots.map(|item| crate::WeaponSlot {
                kind: crate::weapon_kind_from_sub(item.kind),
                mag_ammo: item.magazine, reserve_ammo: item.reserve,
            });
            let selected = b.weapons[b.active_weapon as usize];
            let current = selected.kind;
            let reloading = p.reload_timer > 0 && (old != current || p.reload_timer > b.reload_timer);
            let shot_kind = crate::weapon_kind_from_sub(p.shots.last_kind & 0x0F);
            if i == w.player_index {
                w.aim_assist_active = p.assisted && p.health > 0.;
                w.last_shot_hit |= hit;
                local_hit_now |= hit;
                if respawned || p.health <= 0. {
                    self.pending = Movement::default();
                    self.local_zoom_level = 0;
                    if respawned {
                        w.fp_weapon = crate::fp_weapon::FpWeaponController::new(current);
                        w.last_damage_ticks = 0;
                    }
                } else {
                    if current != old {
                        self.local_zoom_level = 0;
                        w.fp_weapon.on_weapon_swap(old, current);
                    }
                    if fired && current == shot_kind { w.fp_weapon.on_fire(current); }
                    if reloading {
                        self.local_zoom_level = 0;
                        if current == crate::WeaponKind::Shotgun {
                            if p.reload_timer <= 12 {
                                w.fp_weapon.on_shotgun_shell();
                            } else if p.reload_timer <= 15 {
                                w.fp_weapon.on_reload(current, selected.mag_ammo == 0);
                            } else if p.reload_timer <= 24 {
                                w.fp_weapon.on_shotgun_exit(false);
                            } else {
                                w.fp_weapon.on_shotgun_exit(true);
                            }
                        } else {
                            w.fp_weapon.on_reload(current, selected.mag_ammo == 0);
                        }
                        // The opening frame may have been lost. Step advances once after receive.
                        w.fp_weapon.state_ticks = w.fp_weapon.state_duration.saturating_sub(p.reload_timer as u16 + 1);
                    }
                    if threw_grenade { w.fp_weapon.on_throw_grenade(current); }
                    if melee {
                        if is_flag_melee {
                            if w.mp_objective.is_carrying_ball(i) {
                                w.fp_weapon.on_ball_melee();
                            } else {
                                w.fp_weapon.on_flag_melee();
                            }
                        } else {
                            w.fp_weapon.on_melee(current);
                        }
                    }
                }
            } else {
                incoming = hit;
            }
            b.grenades = p.pickup.grenades;
            b.plasma_grenades = p.pickup.plasma;
            b.selected_grenade = p.selected_grenade;
            b.grenade_cd = p.grenade_cd;
            b.throw_anim_ticks = p.throw_anim_ticks;
            b.overshield_charge_ticks = p.pickup.charge;
            b.fire_cooldown = p.fire_cooldown;
            b.reload_timer = p.reload_timer;
            b.fire_anim_ticks = p.fire_anim_ticks;
            b.hit_flash_ticks = p.hit_flash_ticks;
            b.shield_depleted_ticks = p.shield_depleted_ticks;
            b.active_camo_ticks = if p.camo_active {
                if i == w.player_index {
                    if b.active_camo_ticks > 1 {
                        b.active_camo_ticks.saturating_sub(camo_step).max(1)
                    } else {
                        1350
                    }
                } else {
                    120
                }
            } else {
                0
            };
            b.pos = p.position;
            b.vel = p.velocity;
            b.yaw = p.yaw;
            b.pitch = p.pitch;
            b.health = p.health;
            b.shield = p.shield;
            b.on_ground = p.grounded;
            b.on_ladder = p.ladder;
            b.crouching = p.crouching;
            b.deaths = p.deaths;
            b.kills = p.kills;
            b.shield_delay_ticks = p.shield_delay;
            b.death_ticks = p.death_ticks;
            b.melee_cooldown = p.melee_cooldown;
            b.anim_clip = p.anim_clip;
            b.anim_phase = p.anim_phase;
            b.death_flying = p.health <= 0.0 && p.anim_clip == pack_format::ANIM_CLIP_AIRBORNE_DEAD;
            b.name_id = i as u8;
            let mode = w.mp_config.mode;
            b.team = seat_team(mode, i, self.duel.team_mask);
            b.armor_color = seat_armor_color(mode, i, self.duel.team_mask, &self.duel.armor_colors);
            b.helmet = self.duel.helmets[i];
            b.armor_parts = self.duel.parts[i];
            b.visor_color = self.duel.visors[i];
            self.duel.humans[i] = Human { coyote: p.coyote, jump_buffer: p.jump_buffer,
                respawn: p.respawn, deaths: p.deaths, next_start: p.next_start as usize,
                shots: p.shots, assisted: p.assisted, pickup: p.pickup };
            if fired {
                let is_emp = shot_kind == crate::WeaponKind::PlasmaPistol && p.fire_cooldown >= 12;
                w.play_fire_sound(i, shot_kind, is_emp);
                // Show luminous flying Halo CE plasma bolt on the guest replica too!
                if matches!(shot_kind, crate::WeaponKind::PlasmaRifle | crate::WeaponKind::PlasmaPistol) {
                    let (sy, cy) = crate::sim_sin_cos(p.yaw);
                    let (sp, cp) = crate::sim_sin_cos(p.pitch);
                    let sdir = [cy * cp, sy * cp, sp];
                    let eye = [
                        p.position[0],
                        p.position[1],
                        p.position[2] + if p.crouching { crate::PLAYER_EYE_CROUCH } else { crate::PLAYER_EYE_STAND },
                    ];
                    let (start_t, spd, right_off, down_off, bkind, ttl) = if is_emp {
                        (0.28f32, 16.0f32, 0.09f32, 0.07f32, 2u8, 18u8)
                    } else {
                        let k = if shot_kind == crate::WeaponKind::PlasmaPistol { 1u8 } else { 0u8 };
                        (0.42f32, 36.0f32, 0.08f32, 0.06f32, k, 12u8)
                    };
                    let bpos = [
                        eye[0] + sdir[0] * start_t + sy * right_off,
                        eye[1] + sdir[1] * start_t - cy * right_off,
                        eye[2] + sdir[2] * start_t - down_off,
                    ];
                    let bvel = [sdir[0] * spd, sdir[1] * spd, sdir[2] * spd];
                    w.spawn_visual_bolt(bkind, bpos, bvel, ttl);
                }
            }
            if threw_grenade {
                if i == w.player_index {
                    w.audio_queue.push_2d(pack_format::SoundId::FragThrow, 0.88);
                } else {
                    w.audio_queue.push_3d(pack_format::SoundId::FragThrow, p.position, 0.88);
                }
            }
            if switched_grenade && i == w.player_index {
                w.audio_queue.push_2d(pack_format::SoundId::AssaultRifleDryFire, 0.55);
            }
            if reloading { w.play_reload_sound(i, current); }
            if melee {
                let (sid, vol) = if is_flag_melee {
                    (pack_format::SoundId::FlagMelee, 0.92)
                } else {
                    (pack_format::SoundId::MeleeImpact, 0.42)
                };
                if i == w.player_index {
                    w.audio_queue.push_2d(sid, vol);
                } else {
                    w.audio_queue.push_3d(sid, p.position, vol);
                }
            }
            // Above the normal cap the shield drains on its own. That decay
            // must not make the guest hear damage on each snapshot.
            let shield_hit = p.shield < shield && (shield <= w.bipeds[i].max_shield
                || p.hit_flash_ticks > 0 || p.shield_delay > 0);
            if !respawned && (shield_hit || p.health < hp) {
                // Both actors are human. The shared feedback path selects
                // local HUD audio or the remote shield burst by camera seat.
                w.emit_damage_audio(i, shield, hp);
                if p.health < hp {
                    w.spawn_blood_splatter(
                        [p.position[0], p.position[1], p.position[2] + 0.42],
                        false,
                        p.health <= 0.0,
                        col,
                    );
                }
                if i != w.player_index && shield > 0.0 && p.shield <= 0.0 {
                    enemy_shield_broke = true;
                }
            }
        }
        if local_hit_now {
            w.trigger_hitmarker(enemy_shield_broke);
            if enemy_shield_broke {
                w.audio_queue.push_2d(pack_format::SoundId::ShieldPopExt, 0.55);
            }
            let lb = &w.bipeds[w.player_index];
            let lw = lb.weapons[(lb.active_weapon as usize).min(1)].kind;
            let lflag = w.mp_objective.is_carrying_flag(w.player_index).is_some();
            if crate::is_in_melee_hit_window(lw, lflag, lb.melee_cooldown) && lb.fire_anim_ticks == 0 {
                w.audio_queue.push_2d(pack_format::SoundId::MeleeImpact, 0.95);
                w.hs_vm.add_explosion_shake(0.16);
            }
        }
        for (i, &(check, prev_pos, new_pos)) in teleports.iter().enumerate() {
            if check {
                detect_client_teleport(w, i, prev_pos, new_pos);
            }
        }
        if incoming { incoming_hit_from(w, 1 - w.player_index); }
        let local_seat = w.player_index;
        Self::emit_snapshot_kill_feed(
            w, first, local_seat, 2, prev_active, prev_kills, prev_deaths,
            killer_melee, killer_shot, killer_weapon, killer_flags,
        );
        let local = players[local_seat];
        items::show(w, local.pickup, old_notice);
        w.mp_deaths = local.deaths;
        w.mp_kills = local.kills;
        let prev_respawn = w.respawn_timer;
        let new_respawn = local.respawn.unwrap_or(0);
        if !first {
            if prev_respawn > 0 && new_respawn == 0 {
                w.audio_queue.push_2d(pack_format::SoundId::PlayerRespawn, 0.92);
            } else if new_respawn > 0 {
                let psec = prev_respawn.div_ceil(30);
                let nsec = new_respawn.div_ceil(30);
                if (prev_respawn == 0 || nsec < psec) && (1..=3).contains(&nsec) {
                    w.audio_queue.push_2d(pack_format::SoundId::RespawnCountdown, 0.92);
                }
            }
        }
        w.respawn_timer = new_respawn;
        w.death_cam_ticks = local.respawn.map_or(0, |t| RESPAWN_TICKS.saturating_sub(t));
        w.death_cam_yaw = local.yaw + core::f32::consts::PI + 0.022 * w.death_cam_ticks as f32;
        w.validate_spectate_target();
        w.tick_count = tick;
        w.step_blood_decals();
        self.sync_local_zoom();
    }

    #[allow(clippy::too_many_arguments)]
    fn restore_arena(
        &mut self,
        tick: u32,
        first: bool,
        local_seat: usize,
        player_count: usize,
        active_mask: u8,
        team_mask: u8,
        local: Player,
        remotes: [Option<RemotePlayer>; MAX_PLAYERS],
    ) {
        let w = &mut *self.duel.world;
        w.player_index = local_seat;
        let old_notice = self.duel.humans[local_seat].pickup.notice;
        let mut prev_active = [false; MAX_PLAYERS];
        let mut prev_kills = [0u16; MAX_PLAYERS];
        let mut prev_deaths = [0u16; MAX_PLAYERS];
        let mut killer_melee = [false; MAX_PLAYERS];
        let mut killer_shot = [false; MAX_PLAYERS];
        let mut killer_weapon = [crate::KILL_CAUSE_UNKNOWN; MAX_PLAYERS];
        let mut killer_flags = [0u8; MAX_PLAYERS];
        let mut local_hit_now = false;
        let mut enemy_shield_broke = false;
        for i in 0..player_count {
            prev_active[i] = w.bipeds[i].active;
            prev_kills[i] = w.bipeds[i].kills;
            prev_deaths[i] = w.bipeds[i].deaths;
        }
        let mut incoming_attacker: Option<usize> = None;
        let local_prev_hp = w.bipeds[local_seat].health;
        let local_prev_sh = w.bipeds[local_seat].shield;
        let glass = w.broken_glass;
        let glass_len = w.broken_glass_count as usize;
        let col = self.duel.col.with_broken_glass(&glass[..glass_len]);
        let camo_step = tick.wrapping_sub(w.tick_count).clamp(1, 4) as u16;
        let mut teleports = [(false, [0.0f32; 3], [0.0f32; 3]); MAX_PLAYERS];
        for i in 0..player_count {
            let active = (active_mask & (1 << i)) != 0;
            let p = if i == local_seat {
                local
            } else {
                remotes[i].map_or_else(Player::default, RemotePlayer::to_player)
            };
            let previous = self.duel.humans[i].shots;
            let b = &mut w.bipeds[i];
            if !active {
                b.active = false;
                b.health = 0.0;
                b.shield = 0.0;
                b.kills = p.kills;
                b.deaths = p.deaths;
                self.duel.humans[i].respawn = None;
                continue;
            }
            b.active = true;
            let prev_pos = b.pos;
            let (hp, shield) = (b.health, b.shield);
            let old = b.weapons[b.active_weapon as usize].kind;
            let respawned = p.health > 0. && (hp <= 0. || b.deaths != p.deaths);
            if !first && !respawned && hp > 0.0 && p.health > 0.0 {
                teleports[i] = (true, prev_pos, p.position);
            }
            let fired = !respawned && p.shots.fired != previous.fired;
            let hit = !respawned && p.shots.hits != previous.hits;
            let melee = p.melee_cooldown > b.melee_cooldown;
            let is_flag_melee = w.mp_objective.is_carrying_objective_weapon(i);
            killer_melee[i] = melee;
            killer_shot[i] = hit || fired;
            killer_weapon[i] = p.shots.last_kind & 0x0F;
            killer_flags[i] = p.shots.last_kind & 0xF0;
            let threw_grenade = if i == local_seat {
                !respawned && p.grenade_cd > b.grenade_cd
            } else {
                !respawned && p.throw_anim_ticks > b.throw_anim_ticks
            };
            let switched_grenade = i == local_seat
                && !respawned
                && p.selected_grenade != b.selected_grenade
                && p.pickup.grenades == b.grenades
                && p.pickup.plasma == b.plasma_grenades;
            b.active_weapon = p.inventory.active;
            if i == local_seat {
                b.weapons = p.inventory.slots.map(|item| crate::WeaponSlot {
                    kind: crate::weapon_kind_from_sub(item.kind),
                    mag_ammo: item.magazine,
                    reserve_ammo: item.reserve,
                });
            } else {
                let slot_i = (b.active_weapon as usize).min(1);
                b.weapons[slot_i].kind = crate::weapon_kind_from_sub(p.inventory.slots[slot_i].kind);
            }
            let selected = b.weapons[(b.active_weapon as usize).min(1)];
            let current = selected.kind;
            let reloading = p.reload_timer > 0 && (old != current || p.reload_timer > b.reload_timer);
            let shot_kind = crate::weapon_kind_from_sub(p.shots.last_kind & 0x0F);
            let shot_delta = if !respawned {
                p.shots.fired.wrapping_sub(previous.fired)
            } else {
                0
            };
            let mut emit_fire_fx = fired;
            let mut emit_grenade_fx = threw_grenade;
            let mut emit_gswitch_fx = switched_grenade;
            let mut emit_melee_fx = melee;
            let mut emit_reload_fx = reloading
                && (current != crate::WeaponKind::Shotgun || p.reload_timer <= 12);
            if i == local_seat {
                w.aim_assist_active = p.assisted && p.health > 0.;
                w.last_shot_hit |= hit;
                local_hit_now |= hit;
                if respawned || p.health <= 0. {
                    self.pending = Movement::default();
                    self.pred.reset_actions();
                    self.local_zoom_level = 0;
                    if respawned {
                        w.fp_weapon = crate::fp_weapon::FpWeaponController::new(current);
                        w.last_damage_ticks = 0;
                    }
                } else {
                    if current != old {
                        self.local_zoom_level = 0;
                        if self.pred.unacked_swap.is_some_and(|(slot, _)| slot == p.inventory.active) {
                            self.pred.unacked_swap = None;
                        } else {
                            w.fp_weapon.on_weapon_swap(old, current);
                        }
                    }
                    if shot_delta > 0 {
                        if self.pred.unacked_shots > 0 {
                            let consumed = shot_delta.min(self.pred.unacked_shots);
                            self.pred.unacked_shots -= consumed;
                            if consumed == shot_delta {
                                emit_fire_fx = false;
                            }
                        }
                        if emit_fire_fx && current == shot_kind {
                            w.fp_weapon.on_fire(current);
                        }
                    }
                    if reloading {
                        self.local_zoom_level = 0;
                        if current == crate::WeaponKind::Shotgun {
                            if p.reload_timer <= 12 {
                                // Shell-by-shell insert loop: always restart 12f shell clip & play SFX!
                                self.pred.unacked_reload = 0;
                                w.fp_weapon.on_shotgun_shell();
                            } else if p.reload_timer <= 15 {
                                emit_reload_fx = false;
                                if self.pred.unacked_reload > 0 {
                                    self.pred.unacked_reload = 0;
                                } else {
                                    w.fp_weapon.on_reload(current, selected.mag_ammo == 0);
                                }
                            } else if p.reload_timer <= 24 {
                                emit_reload_fx = false;
                                self.pred.unacked_reload = 0;
                                w.fp_weapon.on_shotgun_exit(false);
                            } else {
                                emit_reload_fx = false;
                                self.pred.unacked_reload = 0;
                                w.fp_weapon.on_shotgun_exit(true);
                            }
                        } else if self.pred.unacked_reload > 0 {
                            self.pred.unacked_reload = 0;
                            emit_reload_fx = false;
                        } else {
                            w.fp_weapon.on_reload(current, selected.mag_ammo == 0);
                        }
                        w.fp_weapon.state_ticks = w.fp_weapon.state_duration.saturating_sub(p.reload_timer as u16 + 1);
                    }
                    if threw_grenade {
                        if self.pred.unacked_grenade > 0 {
                            self.pred.unacked_grenade = 0;
                            emit_grenade_fx = false;
                        } else {
                            w.fp_weapon.on_throw_grenade(current);
                        }
                    }
                    if switched_grenade && self.pred.unacked_gswitch > 0 {
                        self.pred.unacked_gswitch = 0;
                        emit_gswitch_fx = false;
                    }
                    if melee {
                        if self.pred.unacked_melee > 0 {
                            self.pred.unacked_melee = 0;
                            emit_melee_fx = false;
                        } else if is_flag_melee {
                            w.fp_weapon.on_flag_melee();
                        } else {
                            w.fp_weapon.on_melee(current);
                        }
                    }
                }
                b.grenades = p.pickup.grenades;
                b.plasma_grenades = p.pickup.plasma;
                b.selected_grenade = p.selected_grenade;
                b.grenade_cd = p.grenade_cd;
                b.overshield_charge_ticks = p.pickup.charge;
                b.fire_cooldown = p.fire_cooldown;
                b.shield_delay_ticks = p.shield_delay;
            } else if hit {
                incoming_attacker = Some(i);
            }
            b.throw_anim_ticks = p.throw_anim_ticks;
            b.reload_timer = p.reload_timer;
            b.fire_anim_ticks = p.fire_anim_ticks;
            b.hit_flash_ticks = p.hit_flash_ticks;
            b.shield_depleted_ticks = p.shield_depleted_ticks;
            b.active_camo_ticks = if p.camo_active {
                if i == w.player_index {
                    if b.active_camo_ticks > 1 {
                        b.active_camo_ticks.saturating_sub(camo_step).max(1)
                    } else {
                        1350
                    }
                } else {
                    120
                }
            } else {
                0
            };
            b.pos = p.position;
            b.vel = p.velocity;
            b.yaw = p.yaw;
            b.pitch = p.pitch;
            b.health = p.health;
            b.shield = p.shield;
            b.on_ground = p.grounded;
            b.on_ladder = p.ladder;
            b.crouching = p.crouching;
            b.deaths = p.deaths;
            b.kills = p.kills;
            b.death_ticks = p.death_ticks;
            b.melee_cooldown = p.melee_cooldown;
            b.anim_clip = p.anim_clip;
            b.anim_phase = p.anim_phase;
            b.death_flying = p.health <= 0.0 && p.anim_clip == pack_format::ANIM_CLIP_AIRBORNE_DEAD;
            b.name_id = i as u8;
            let mode = w.mp_config.mode;
            b.team = seat_team(mode, i, team_mask);
            b.armor_color = seat_armor_color(mode, i, team_mask, &self.duel.armor_colors);
            b.helmet = self.duel.helmets[i];
            b.armor_parts = self.duel.parts[i];
            b.visor_color = self.duel.visors[i];
            self.duel.humans[i] = Human {
                coyote: p.coyote,
                jump_buffer: p.jump_buffer,
                respawn: p.respawn,
                deaths: p.deaths,
                next_start: if i == local_seat { p.next_start as usize } else { self.duel.humans[i].next_start },
                shots: p.shots,
                assisted: p.assisted,
                pickup: p.pickup,
            };
            if emit_fire_fx {
                let is_emp = shot_kind == crate::WeaponKind::PlasmaPistol && p.fire_cooldown >= 12;
                w.play_fire_sound(i, shot_kind, is_emp);
                if matches!(shot_kind, crate::WeaponKind::PlasmaRifle | crate::WeaponKind::PlasmaPistol) {
                    let (sy, cy) = crate::sim_sin_cos(p.yaw);
                    let (sp, cp) = crate::sim_sin_cos(p.pitch);
                    let sdir = [cy * cp, sy * cp, sp];
                    let eye = [
                        p.position[0],
                        p.position[1],
                        p.position[2] + if p.crouching { crate::PLAYER_EYE_CROUCH } else { crate::PLAYER_EYE_STAND },
                    ];
                    let (start_t, spd, right_off, down_off, bkind, ttl) = if is_emp {
                        (0.28f32, 16.0f32, 0.09f32, 0.07f32, 2u8, 18u8)
                    } else {
                        let k = if shot_kind == crate::WeaponKind::PlasmaPistol { 1u8 } else { 0u8 };
                        (0.42f32, 36.0f32, 0.08f32, 0.06f32, k, 12u8)
                    };
                    let bpos = [
                        eye[0] + sdir[0] * start_t + sy * right_off,
                        eye[1] + sdir[1] * start_t - cy * right_off,
                        eye[2] + sdir[2] * start_t - down_off,
                    ];
                    let bvel = [sdir[0] * spd, sdir[1] * spd, sdir[2] * spd];
                    w.spawn_visual_bolt(bkind, bpos, bvel, ttl);
                }
            }
            if emit_grenade_fx {
                if i == local_seat {
                    w.audio_queue.push_2d(pack_format::SoundId::FragThrow, 0.88);
                } else {
                    w.audio_queue.push_3d(pack_format::SoundId::FragThrow, p.position, 0.88);
                }
            }
            if emit_gswitch_fx && i == local_seat {
                w.audio_queue.push_2d(pack_format::SoundId::AssaultRifleDryFire, 0.55);
            }
            if emit_reload_fx { w.play_reload_sound(i, current); }
            if emit_melee_fx {
                let (sid, vol) = if is_flag_melee {
                    (pack_format::SoundId::FlagMelee, 0.92)
                } else {
                    (pack_format::SoundId::MeleeImpact, 0.42)
                };
                if i == local_seat {
                    w.audio_queue.push_2d(sid, vol);
                } else {
                    w.audio_queue.push_3d(sid, p.position, vol);
                }
            }
            let shield_hit = p.shield < shield
                && (shield <= w.bipeds[i].max_shield || p.hit_flash_ticks > 0 || p.shield_delay > 0);
            if !respawned && (shield_hit || p.health < hp) {
                w.emit_damage_audio(i, shield, hp);
                if p.health < hp {
                    w.spawn_blood_splatter(
                        [p.position[0], p.position[1], p.position[2] + 0.42],
                        false,
                        p.health <= 0.0,
                        col,
                    );
                }
                if i != local_seat && shield > 0.0 && p.shield <= 0.0 {
                    enemy_shield_broke = true;
                }
            }
        }
        if local_hit_now {
            w.trigger_hitmarker(enemy_shield_broke);
            if enemy_shield_broke {
                w.audio_queue.push_2d(pack_format::SoundId::ShieldPopExt, 0.55);
            }
            let lb = &w.bipeds[w.player_index];
            let lw = lb.weapons[(lb.active_weapon as usize).min(1)].kind;
            let lflag = w.mp_objective.is_carrying_flag(w.player_index).is_some();
            if crate::is_in_melee_hit_window(lw, lflag, lb.melee_cooldown) && lb.fire_anim_ticks == 0 {
                w.audio_queue.push_2d(pack_format::SoundId::MeleeImpact, 0.95);
                w.hs_vm.add_explosion_shake(0.16);
            }
        }
        for (i, &(check, prev_pos, new_pos)) in teleports[..player_count].iter().enumerate() {
            if check {
                detect_client_teleport(w, i, prev_pos, new_pos);
            }
        }
        // Only point directional indicator when the local player actually took damage.
        if (local.health < local_prev_hp || local.shield < local_prev_sh) && local.respawn.is_none() {
            if let Some(attacker) = incoming_attacker {
                incoming_hit_from(w, attacker);
            }
        }
        Self::emit_snapshot_kill_feed(
            w, first, local_seat, player_count, prev_active, prev_kills, prev_deaths,
            killer_melee, killer_shot, killer_weapon, killer_flags,
        );
        if w.mp_config.mode == MpMode::TeamSlayer {
            let mut scores = [0u16; 2];
            for i in 0..player_count {
                let ts = ((team_mask >> i) & 1) as usize;
                scores[ts] = scores[ts].saturating_add(w.bipeds[i].kills);
            }
            w.mp_scores = scores;
        }
        items::show(w, local.pickup, old_notice);
        w.mp_deaths = local.deaths;
        w.mp_kills = local.kills;
        let prev_respawn = w.respawn_timer;
        let new_respawn = local.respawn.unwrap_or(0);
        if !first {
            if prev_respawn > 0 && new_respawn == 0 {
                w.audio_queue.push_2d(pack_format::SoundId::PlayerRespawn, 0.92);
            } else if new_respawn > 0 {
                let psec = prev_respawn.div_ceil(30);
                let nsec = new_respawn.div_ceil(30);
                if (prev_respawn == 0 || nsec < psec) && (1..=3).contains(&nsec) {
                    w.audio_queue.push_2d(pack_format::SoundId::RespawnCountdown, 0.92);
                }
            }
        }
        w.respawn_timer = new_respawn;
        w.death_cam_ticks = local.respawn.map_or(0, |t| RESPAWN_TICKS.saturating_sub(t));
        w.death_cam_yaw = local.yaw + core::f32::consts::PI + 0.022 * w.death_cam_ticks as f32;
        w.validate_spectate_target();
        w.tick_count = tick;
        w.step_blood_decals();
        self.sync_local_zoom();
    }
}

/// Detect when a live biped warped through a map teleporter between consecutive 15 Hz
/// snapshots and play the matching local 2D cyan flash + audio / remote 3D audio + FX.
fn detect_client_teleport(w: &mut World, seat: usize, prev_pos: [f32; 3], new_pos: [f32; 3]) {
    let tc = (w.teleporter_count as usize).min(crate::MAX_TELEPORTERS);
    if tc == 0 || w.biped_vehicle(seat).is_some() {
        return;
    }
    let dx = new_pos[0] - prev_pos[0];
    let dy = new_pos[1] - prev_pos[1];
    let dz = new_pos[2] - prev_pos[2];
    if dx * dx + dy * dy + dz * dz < 5.5 * 5.5 {
        return;
    }
    for ti in 0..tc {
        let tp = w.teleporters[ti];
        if !tp.active {
            continue;
        }
        let ex = new_pos[0] - tp.to_pos[0];
        let ey = new_pos[1] - tp.to_pos[1];
        let ez = new_pos[2] - tp.to_pos[2];
        if ex * ex + ey * ey <= 2.4 * 2.4 && ez.abs() <= 2.4 {
            if seat == w.player_index {
                w.teleport_flash_ticks = 26;
                w.audio_queue.push_2d(pack_format::SoundId::TeleporterActivate, 0.95);
            } else {
                w.audio_queue.push_3d(pack_format::SoundId::TeleporterActivate, new_pos, 0.80);
            }
            for k in 0..6 {
                let ang = (k as f32) * (core::f32::consts::TAU / 6.0);
                let (sa, ca) = crate::sim_sin_cos(ang);
                w.spawn_particle(
                    [tp.from_pos[0], tp.from_pos[1], tp.from_pos[2] + 0.5],
                    [ca * 1.6, sa * 1.6, 1.3],
                    0xE858_FF58,
                    0.14,
                    12,
                );
                w.spawn_particle(
                    [new_pos[0], new_pos[1], new_pos[2] + 0.5],
                    [ca * 1.8, sa * 1.8, 1.5],
                    0xF078_FF78,
                    0.16,
                    14,
                );
            }
            break;
        }
    }
}

impl NetworkDuel<'_> {
    /// Interpolate between consecutive accepted positions on a copy.
    /// A missing snapshot, removal or reused slot snaps to the host state.
    pub fn presentation_projectile(&self, index: usize, now: u32) -> Option<crate::Projectile> {
        let mut p = *self.world().projectiles.get(index)?;
        if !p.active { return None; }
        if self.phase == PlayPhase::Playing && self.ticket.seat == Seat::Guest {
            if let Some(old) = self.flights.previous(index) {
                let elapsed = now.wrapping_sub(self.contact?);
                let t = elapsed as f32 * crate::TICK_HZ / 2000.;
                if t < 1. {
                    p.pos = core::array::from_fn(|k| old[k] + (p.pos[k] - old[k]) * t);
                }
            }
        }
        Some(p)
    }

    /// Predict the locally driven vehicle forward through unacked `self.history` inputs (no smoothing offset).
    fn predict_local_vehicle_raw(&self, vi: usize) -> crate::vehicle::Vehicle {
        let w = self.world();
        let mut v = w.vehicles[vi];
        if !v.active {
            return v;
        }
        let base = w.tick_count;
        let pending = self.next_input.wrapping_sub(base);
        if pending == 0 || pending > self.lead + SLACK {
            return v;
        }
        let lseat = self.local_seat();
        let mut byaw = self.duel.player_seat(lseat).yaw;
        let mut bpitch = self.duel.player_seat(lseat).pitch;
        let col = self.duel.col.with_broken_glass(&w.broken_glass[..w.broken_glass_count as usize]);
        for n in 0..pending {
            let tick = base.wrapping_add(n);
            let input = match self.history.get(tick) {
                Some(input) => input,
                None if self.dedicated => self.history.held_or_idle(tick),
                None => continue,
            };
            let cv = ControlValues::from(input);
            let mut dyaw = cv.look_yaw * 0.068;
            if v.kind == crate::vehicle::VehicleKind::Warthog
                && cv.look_yaw.abs() < 0.05
                && cv.move_right.abs() > 0.15
            {
                dyaw -= cv.move_right * 0.055;
            }
            byaw += dyaw;
            bpitch = (bpitch + cv.look_pitch * 0.055).clamp(-1.05, 1.05);
            v.predict_local_step(byaw, bpitch, cv, col);
        }
        v
    }

    /// Render-only vehicle pose: predicts the locally driven vehicle forward at 0 ms latency
    /// (with smooth reconciliation error decay), predicts local Warthog LAAG turret aim directly,
    /// and smoothly interpolates/extrapolates all remote & unpiloted vehicles across 15 Hz snapshots.
    pub fn presentation_vehicle(&self, vi: usize, now: u32) -> Option<crate::vehicle::Vehicle> {
        if vi >= halo_net::play::vehicles::ARENA_VEHICLES {
            return None;
        }
        let w = self.world();
        let mut v = w.vehicles[vi];
        if !v.active {
            return None;
        }
        if self.ticket.seat == Seat::Host || self.phase != PlayPhase::Playing {
            return Some(v);
        }
        let lseat = self.local_seat();
        if v.seats[0] == lseat as i16 && self.duel.player_seat(lseat).health > 0.0 {
            let mut pv = self.predict_local_vehicle_raw(vi);
            self.veh_smooth.apply(vi, &mut pv);
            return Some(pv);
        }
        if let Some(contact) = self.contact {
            self.veh_motions[vi].render(w.tick_count, &mut v, now.wrapping_sub(contact), self.dedicated);
        }
        // Local Warthog LAAG gunner gets 0 ms full-precision turret yaw/pitch prediction!
        if v.kind == crate::vehicle::VehicleKind::Warthog
            && v.seats[1] == lseat as i16
            && self.duel.player_seat(lseat).health > 0.0
        {
            let base = w.tick_count;
            let pending = self.next_input.wrapping_sub(base);
            if pending <= self.lead + SLACK {
                let mut ty = self.duel.player_seat(lseat).yaw;
                let mut tp = self.duel.player_seat(lseat).pitch;
                for n in 0..pending {
                    let tick = base.wrapping_add(n);
                    let input = match self.history.get(tick) {
                        Some(input) => input,
                        None if self.dedicated => self.history.held_or_idle(tick),
                        None => continue,
                    };
                    let cv = ControlValues::from(input);
                    ty += cv.look_yaw * 0.068;
                    tp = (tp + cv.look_pitch * 0.055).clamp(-1.05, 1.05);
                }
                v.turret_yaw = ty;
                v.turret_pitch = tp;
            }
        }
        Some(v)
    }

    /// Rendering only. Predict the local seat on a copy, and smoothly interpolate
    /// every remote seat (`0..player_count`, `seat != local_seat`).
    pub fn presentation_seat(&self, seat_idx: usize, now: u32) -> Player {
        let mut p = self.duel.player_state_seat(seat_idx);
        if self.ticket.seat == Seat::Host || self.phase != PlayPhase::Playing || p.respawn.is_some() {
            return p;
        }
        let w = self.world();
        let in_veh = w.biped_vehicle(seat_idx);
        if seat_idx != self.local_seat() {
            if let Some((vi, role)) = in_veh {
                if let Some(pv) = self.presentation_vehicle(vi, now) {
                    let seats = World::vehicle_seat_positions(&pv);
                    p.position = seats[role as usize];
                    p.velocity = pv.vel;
                    if let Some(contact) = self.contact {
                        let mut look_p = p;
                        self.motions[seat_idx].render(w.tick_count, &mut look_p, now.wrapping_sub(contact), self.dedicated);
                        p.yaw = look_p.yaw;
                        p.pitch = look_p.pitch;
                    }
                    return p;
                }
            }
            if let Some(contact) = self.contact {
                self.motions[seat_idx].render(
                    w.tick_count,
                    &mut p,
                    now.wrapping_sub(contact),
                    self.dedicated,
                );
            }
            return p;
        }
        let base = w.tick_count;
        let pending = self.next_input.wrapping_sub(base);
        if pending > self.lead + SLACK { return p; }
        let mut b = *self.duel.player_seat(seat_idx);
        // `self.history` look axes are already pre-scaled by the local zoom ratio on guests,
        // matching the authoritative server (`zoom_level = 0`, look_scale = 0.068).
        b.zoom_level = 0;
        b.scoped = false;
        let col = self.duel.col.with_broken_glass(&w.broken_glass[..w.broken_glass_count as usize]);
        for n in 0..pending {
            let tick = base.wrapping_add(n);
            let input = match self.history.get(tick) {
                Some(input) => input,
                None if self.dedicated => self.history.held_or_idle(tick),
                None => continue,
            };
            let cv = ControlValues::from(input);
            if let Some((vi, role)) = in_veh {
                let mut dyaw = cv.look_yaw * 0.068;
                if role == crate::vehicle::SeatRole::Driver
                    && w.vehicles[vi].kind == crate::vehicle::VehicleKind::Warthog
                    && cv.look_yaw.abs() < 0.05
                    && cv.move_right.abs() > 0.15
                {
                    dyaw -= cv.move_right * 0.055;
                }
                b.yaw += dyaw;
                b.pitch = (b.pitch + cv.look_pitch * 0.055).clamp(-1.05, 1.05);
                continue;
            }
            b.apply_look(cv, false);
            b.apply_movement(cv, &self.world().gameplay, true, &mut p.coyote, &mut p.jump_buffer);
            if !b.on_ground && !b.on_ladder { b.vel[2] += GRAVITY * DT; }
            let next = core::array::from_fn(|k| b.pos[k] + b.vel[k] * DT);
            let height = if b.crouching { PLAYER_HEIGHT_CROUCH } else { PLAYER_HEIGHT_STAND };
            let (hit, _) = collision::sweep_and_resolve_biped_world(
                b.pos, next, b.vel, PLAYER_RADIUS, height, 2, col,
            );
            b.pos = hit.pos;
            b.vel = hit.vel;
            b.on_ground = hit.on_ground;
            b.on_ladder = hit.on_ladder;
        }
        if let Some((vi, role)) = in_veh {
            if let Some(pv) = self.presentation_vehicle(vi, now) {
                let seats = World::vehicle_seat_positions(&pv);
                b.pos = seats[role as usize];
                b.vel = pv.vel;
            }
        }
        Player { position: b.pos, velocity: b.vel, yaw: b.yaw, pitch: b.pitch,
            grounded: b.on_ground, ladder: b.on_ladder, crouching: b.crouching, ..p }
    }

    /// 2-player presentation wrapper (used by native 1v1 Ad Hoc and existing tests).
    pub fn presentation(&self, seat: Seat, now: u32) -> Player {
        self.presentation_seat(slot(seat), now)
    }
}

impl Duel<'_> {
    /// Shared wire representation for local hosts and headless 1v1 servers.
    pub fn snapshot_body(&self, accepted: Option<u32>) -> Option<Body> {
        Some(Body::Snapshot {
            accepted, players: SEATS.map(|s| self.player_state(s)),
            pickups: self.items.snapshot(self.world()),
            projectiles: projectiles::snapshot(self.world())?, effects: self.effects,
        })
    }

    /// Dedicated 2..=6 player arena snapshot tailored to `local_seat`.
    pub fn arena_snapshot_body(
        &self,
        local_seat: usize,
        accepted: Option<u32>,
        pings: [u16; MAX_PLAYERS],
        event: ArenaEvent,
    ) -> Option<Body> {
        if local_seat >= self.player_count {
            return None;
        }
        let local = self.player_state_seat(local_seat);
        let mut remotes = [None; MAX_PLAYERS];
        for s in 0..self.player_count {
            if s == local_seat {
                continue;
            }
            remotes[s] = Some(RemotePlayer::from_player(self.player_state_seat(s)));
        }
        Some(Body::ArenaSnapshot {
            accepted,
            local_seat: local_seat as u8,
            player_count: self.player_count as u8,
            active_mask: self.active_mask,
            team_mask: self.team_mask,
            bot_mask: self.bot_mask,
            pings,
            event,
            local,
            remotes,
            pickups: self.items.snapshot(self.world()),
            projectiles: projectiles::snapshot_arena(self.world(), self.player_count)?,
            vehicles: if self.world().mp_config.mode.is_firefight() {
                halo_net::play::vehicles::ArenaVehicles::default()
            } else {
                self.world().snapshot_arena_vehicles()
            },
            objective: if self.world().mp_config.mode.is_firefight() {
                halo_net::play::objective::ObjectiveState::Firefight(self.world().snapshot_wire_firefight())
            } else {
                self.world().mp_objective.to_wire(self.world().mp_config.mode, self.player_count)
            },
            effects: self.effects,
        })
    }

    fn player_state(&self, seat: Seat) -> Player {
        self.player_state_seat(slot(seat))
    }

    fn player_state_seat(&self, seat_idx: usize) -> Player {
        let b = self.player_seat(seat_idx);
        let h = self.humans[seat_idx];
        Player {
            position: b.pos, velocity: b.vel, yaw: b.yaw, pitch: b.pitch,
            health: b.health, shield: b.shield, grounded: b.on_ground,
            ladder: b.on_ladder, crouching: b.crouching, coyote: h.coyote,
            jump_buffer: h.jump_buffer, respawn: h.respawn, deaths: h.deaths,
            kills: b.kills, shield_delay: b.shield_delay_ticks, death_ticks: b.death_ticks,
            next_start: h.next_start as u8, melee_cooldown: b.melee_cooldown,
            anim_clip: b.anim_clip, anim_phase: b.anim_phase,
            shots: h.shots, assisted: h.assisted, fire_cooldown: b.fire_cooldown,
            reload_timer: b.reload_timer, fire_anim_ticks: b.fire_anim_ticks,
            hit_flash_ticks: b.hit_flash_ticks, shield_depleted_ticks: b.shield_depleted_ticks,
            selected_grenade: b.selected_grenade, grenade_cd: b.grenade_cd,
            throw_anim_ticks: b.throw_anim_ticks,
            camo_active: b.active_camo_ticks > 0,
            pickup: halo_net::play::pickups::PickupView {
                grenades: b.grenades, plasma: b.plasma_grenades,
                charge: b.overshield_charge_ticks, ..h.pickup
            },
            inventory: Inventory {
                active: b.active_weapon,
                slots: b.weapons.map(|item| InventorySlot {
                    kind: item.kind as u8, magazine: item.mag_ammo, reserve: item.reserve_ammo,
                }),
            },
        }
    }
}
