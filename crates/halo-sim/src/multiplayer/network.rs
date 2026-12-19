//! A fixed-step host and a read-only replica. Device clocks need no shared epoch.
//! Only Link::tick_game drives this after both load reports are confirmed.
mod motion;
use super::*;
use crate::{DT, GRAVITY, PLAYER_HEIGHT_CROUCH, PLAYER_RADIUS};
use halo_net::lobby::protocol::{newer, CONTACT_TIMEOUT_MS};
use halo_net::play::{Body, Driver, Inventory, InventorySlot, Packet, Player, RoundResult, BEACONS, BEACON_INTERVAL, COUNTDOWN_TICKS};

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
    result_acked: bool,
    last_result_tx: Option<u32>,
    motion: motion::Motion,
    lead_check: u32,
    lead_floor: u32,
    clean_snaps: u16,
    last_decay_tick: Option<u32>,
    excess_snaps: u8,
    shed_one: bool,
    flights: projectiles::History,
    last_effect: Option<u16>,
    particle_frames: u8,
}

impl<'a> PreparedDuel<'a> {
    /// Continue servicing the lobby with Link::tick_game. A pending local
    /// loader can finish before the peer is ready, leaving the driver idle.
    pub fn into_network(self) -> NetworkDuel<'a> {
        NetworkDuel {
            duel: self.duel, ticket: self.ticket, phase: PlayPhase::Waiting, dedicated: false,
            timing: Timing::default(), lead: LEAD,
            start: 0, since: 0, sent: 0, acknowledged: false,
            countdown: None, pending_ack: false, contact: None,
            history: History::default(), last_accepted: None, held: Movement::default(),
            #[cfg(feature = "duel-trace")]
            corrected: None,
            next_input: 0, pending: Movement::default(), guest_frame_open: false, motion: Default::default(), lead_check: 0,
            lead_floor: LEAD, clean_snaps: 0, last_decay_tick: None, excess_snaps: 0, shed_one: false,
            flights: projectiles::History::default(), last_effect: None, particle_frames: 0,
            result: None, result_acked: false, last_result_tx: None,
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
            (Seat::Guest, PlayPhase::Countdown { .. }, Body::Pong) if self.dedicated => {
                self.timing.echo(tick, now);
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
                    self.motion.push(previous, tick, &players[0], now.wrapping_sub(self.contact.unwrap()), self.dedicated);
                }
                self.begin_guest_frame();
                if first && tick == 0 {
                    // A round's initial state establishes the event counters.
                    for (h, p) in self.duel.humans.iter_mut().zip(players) { h.shots = p.shots; }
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
                self.restore(tick, players);
                for event in effects.unseen(&mut self.last_effect) {
                    self.duel.world.replay_impact(event);
                }
                self.contact = Some(now);
                self.phase = PlayPhase::Playing;
                self.freeze_if_won(now);
                self.last_accepted = accepted;
                if first {
                    self.lead = self.timing.lead();
                    self.lead_floor = LEAD;
                    self.clean_snaps = 0;
                    self.last_decay_tick = None;
                    self.excess_snaps = 0;
                    self.shed_one = false;
                    self.lead_check = tick;
                } else if self.dedicated {
                    // If a recent downward lead probe caused even a mild slip, step back
                    // immediately and raise the floor so lead never oscillates on steady high RTT.
                    if self.last_decay_tick.is_some_and(|dt| tick.wrapping_sub(dt) <= 24)
                        && accepted.is_none_or(|a| tick.wrapping_sub(a) >= 2)
                    {
                        self.lead = (self.lead + 1).min(MAX_LEAD);
                        self.lead_floor = self.lead;
                        self.last_decay_tick = None;
                        self.clean_snaps = 0;
                        self.lead_check = tick;
                    } else if accepted.is_none_or(|a| tick.wrapping_sub(a) >= 5) {
                        // A sudden RTT increase can make every sample arrive late.
                        // Give each change time to take effect before trying again.
                        self.clean_snaps = 0;
                        self.last_decay_tick = None;
                        if tick.wrapping_sub(self.lead_check) >= MAX_LEAD + 2 {
                            self.lead = (self.lead + 3).min(MAX_LEAD);
                            self.lead_check = tick;
                        }
                    } else if accepted.is_some_and(|a| tick.wrapping_sub(a) <= 1) {
                        // On-time server acceptance: gradually decay excess lead after a stall
                        // so moving-target shots stay close to the 133 ms server rewind ceiling.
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
                        self.clean_snaps = 0;
                    }
                }
                // Compare against the previous render at exactly its prediction
                // tick, before scheduling new movement. Skip overtaken cursors.
                #[cfg(feature = "duel-trace")]
                if !first && self.next_input.wrapping_sub(tick) <= self.lead + SLACK {
                    self.corrected = Some((self.next_input, self.presentation(Seat::Guest, now).position));
                }
                let target = tick.wrapping_add(self.lead);
                if first || newer(target, self.next_input) {
                    self.next_input = target;
                    self.excess_snaps = 0;
                    self.shed_one = false;
                } else if self.dedicated {
                    // Shed sustained excess send-cursor cushion (e.g. after lead decays or clock skew)
                    // only after 3 consecutive snapshots above target, avoiding jitter false triggers.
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
            self.duel.world.last_shot_hit = false;
        }
        if self.phase == PlayPhase::Results { return self.retry_result(now); }
        if self.phase != PlayPhase::Playing {
            return self.start_round(now);
        }
        if self.ticket.seat == Seat::Guest {
            // Advance the local view at 30 Hz between 15 Hz snapshots.
            let w = &mut *self.duel.world;
            let local = if w.bipeds[w.player_index].health > 0. {
                w.step_local_viewmodel();
                local
            } else {
                Movement::default()
            };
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

    pub fn phase(&self) -> PlayPhase { self.phase }
    pub fn world(&self) -> &World { self.duel.world() }
    #[cfg(feature = "duel-trace")]
    pub fn trace_view(&self) -> (u32, Option<(u32, [f32; 3])>, u16, u16) {
        let shots = self.duel.humans[slot(Seat::Guest)].shots;
        (self.next_input, self.corrected, shots.fired, shots.hits)
    }

    pub fn last_accepted(&self) -> Option<u32> { self.last_accepted }

    pub fn result(&self) -> Option<RoundResult> { self.result }

    fn freeze_if_won(&mut self, now: u32) -> bool {
        let scores = SEATS.map(|s| self.duel.player(s).kills);
        let deaths = SEATS.map(|s| self.duel.player(s).deaths);
        let Some(result) = RoundResult::from_totals(self.ticket, self.world().tick_count, scores, deaths)
            else { return false };
        self.duel.world.mp_winner = result.winner as i8;
        self.result = Some(result);
        self.phase = PlayPhase::Results;
        self.contact = Some(now);
        true
    }

    fn retry_result(&mut self, now: u32) -> Result<Option<Packet>, LoadFailure> {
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
        w.step_particles();
        self.particle_frames = self.particle_frames.saturating_add(1);
        w.last_shot_hit = false;
        w.last_damage_ticks = w.last_damage_ticks.saturating_sub(1);
    }

    fn restore(&mut self, tick: u32, players: [Player; 2]) {
        let w = &mut *self.duel.world;
        let old_notice = self.duel.humans[w.player_index].pickup.notice;
        let mut incoming = false;
        for (i, p) in players.into_iter().enumerate() {
            let previous = self.duel.humans[i].shots;
            let b = &mut w.bipeds[i];
            let (hp, shield) = (b.health, b.shield);
            let old = b.weapons[b.active_weapon as usize].kind;
            let respawned = p.health > 0. && (hp <= 0. || b.deaths != p.deaths);
            let fired = !respawned && p.shots.fired != previous.fired;
            let hit = !respawned && p.shots.hits != previous.hits;
            let melee = p.melee_cooldown > b.melee_cooldown;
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
            let shot_kind = crate::weapon_kind_from_sub(p.shots.last_kind);
            if i == w.player_index {
                w.aim_assist_active = p.assisted && p.health > 0.;
                w.last_shot_hit |= hit;
                if respawned || p.health <= 0. {
                    self.pending = Movement::default();
                    if respawned {
                        w.fp_weapon = crate::fp_weapon::FpWeaponController::new(current);
                        w.last_damage_ticks = 0;
                    }
                } else {
                    if current != old { w.fp_weapon.on_weapon_swap(old, current); }
                    if fired && current == shot_kind { w.fp_weapon.on_fire(current); }
                    if reloading {
                        w.fp_weapon.on_reload(current, selected.mag_ammo == 0);
                        // The opening frame may have been lost. Step advances once after receive.
                        w.fp_weapon.state_ticks = w.fp_weapon.state_duration.saturating_sub(p.reload_timer as u16 + 1);
                    }
                    if threw_grenade { w.fp_weapon.on_throw_grenade(current); }
                    if melee { w.fp_weapon.on_melee(current); }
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
            self.duel.humans[i] = Human { coyote: p.coyote, jump_buffer: p.jump_buffer,
                respawn: p.respawn, deaths: p.deaths, next_start: p.next_start as usize,
                shots: p.shots, assisted: p.assisted, pickup: p.pickup };
            if fired {
                w.play_fire_sound(i, shot_kind, false);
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
                    let bpos = [
                        eye[0] + sdir[0] * 0.42 + sy * 0.08,
                        eye[1] + sdir[1] * 0.42 - cy * 0.08,
                        eye[2] + sdir[2] * 0.42 - 0.06,
                    ];
                    let bvel = [sdir[0] * 36.0, sdir[1] * 36.0, sdir[2] * 36.0];
                    let bkind = if shot_kind == crate::WeaponKind::PlasmaPistol { 1 } else { 0 };
                    w.spawn_visual_bolt(bkind, bpos, bvel, 12);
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
            // Above the normal cap the shield drains on its own. That decay
            // must not make the guest hear damage on each snapshot.
            let shield_hit = p.shield < shield && (shield <= w.bipeds[i].max_shield
                || p.hit_flash_ticks > 0 || p.shield_delay > 0);
            if !respawned && (shield_hit || p.health < hp) {
                // Both actors are human. The shared feedback path selects
                // local HUD audio or the remote shield burst by camera seat.
                w.emit_damage_audio(i, shield, hp);
            }
        }
        if incoming { incoming_hit(w); }
        let local = players[w.player_index];
        items::show(w, local.pickup, old_notice);
        w.mp_deaths = local.deaths;
        w.mp_kills = local.kills;
        w.respawn_timer = local.respawn.unwrap_or(0);
        w.death_cam_ticks = local.respawn.map_or(0, |t| RESPAWN_TICKS.saturating_sub(t));
        w.death_cam_yaw = local.yaw + core::f32::consts::PI + 0.022 * w.death_cam_ticks as f32;
        w.tick_count = tick;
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

    /// Rendering only. Predict the guest on a copy, so reconciliation cannot
    /// repeat a world event, change the acknowledged tick or advance a timer.
    pub fn presentation(&self, seat: Seat, now: u32) -> Player {
        let mut p = self.duel.player_state(seat);
        if self.ticket.seat == Seat::Host || self.phase != PlayPhase::Playing || p.respawn.is_some() {
            return p;
        }
        if seat == Seat::Host {
            self.motion.render(self.world().tick_count, &mut p, now.wrapping_sub(self.contact.unwrap()), self.dedicated);
            return p;
        }
        let base = self.world().tick_count;
        let pending = self.next_input.wrapping_sub(base);
        if pending > self.lead + SLACK { return p; }
        let mut b = *self.duel.player(seat);
        let w = self.world();
        let col = self.duel.col.with_broken_glass(&w.broken_glass[..w.broken_glass_count as usize]);
        for n in 0..pending {
            let tick = base.wrapping_add(n);
            let input = match self.history.get(tick) {
                Some(input) => input,
                None if self.dedicated => self.history.held_or_idle(tick),
                None => continue,
            };
            let cv = ControlValues::from(input);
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
        Player { position: b.pos, velocity: b.vel, yaw: b.yaw, pitch: b.pitch,
            grounded: b.on_ground, ladder: b.on_ladder, crouching: b.crouching, ..p }
    }
}

impl Duel<'_> {
    /// Shared wire representation for local hosts and headless servers.
    pub fn snapshot_body(&self, accepted: Option<u32>) -> Option<Body> {
        Some(Body::Snapshot {
            accepted, players: SEATS.map(|s| self.player_state(s)),
            pickups: self.items.snapshot(self.world()),
            projectiles: projectiles::snapshot(self.world())?, effects: self.effects,
        })
    }

    fn player_state(&self, seat: Seat) -> Player {
        let b = self.player(seat);
        let h = self.humans[slot(seat)];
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
