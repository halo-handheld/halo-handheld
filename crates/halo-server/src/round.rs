//! Dedicated authoritative arena round for 2..=6 players with live RTT pings,
//! Option C mid-match leave handling (Halo 2/3 classic or `--bot-backfill`),
//! and Join-in-Progress (JIP).
use halo_net::{
    lobby::{ChatText, LoadTicket, LobbyChat},
    play::{
        ArenaEvent, ArenaRoundResult, Body, Movement, Packet, ARENA_EVENT_JOINED,
        ARENA_EVENT_LEFT, ARENA_EVENT_LEFT_BOT, BEACON_INTERVAL, COUNTDOWN_TICKS, MAX_PLAYERS,
    },
};

/// Lifecycle of a dedicated arena round.
/// `Warmup` is an unscored, always-joinable round that starts as soon as one human has loaded.
/// `Live` is the normal scored match (3-2-1 countdown, score limit, carnage report).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RoundPhase {
    Warmup,
    Live,
}

/// `PhaseReset` is re-sent on `BEACON_INTERVAL` for ~1 s (5 sends) until a seat proves it applied
/// the reset by sending any valid packet under the new `start` nonce.
const PHASE_RESET_SENDS: u8 = 5;
/// Ticks the sim is held after `begin_live` so `PhaseReset` always leaves before the first beacon.
const PHASE_RESET_HOLD_TICKS: u8 = 2;

/// Narrow seam onto the `halo-sim` Warmup API (`World::is_warmup`, `Duel::reset_for_live`).
/// `warmup-sim` lands those on a parallel branch; at final integration replace the two marked
/// bodies below with the real calls (exact lines are documented in each body).
trait WarmupSim {
    /// Mark the world as warmup (no score-limit win / stats / medals, 1 s respawn).
    fn warmup_enter(&mut self);
    /// Zero-reload reset of the world for the Live round. `false` means the reset was refused.
    fn warmup_reset_for_live(&mut self, epoch: u8, starts: [u8; MAX_PLAYERS]) -> bool;
    /// Fresh spawn rows for the Live round.
    fn warmup_fresh_starts(&mut self, nonce: u32) -> [u8; MAX_PLAYERS];
}

impl WarmupSim for Duel<'_> {
    fn warmup_enter(&mut self) {
        self.set_warmup(true);
    }
    fn warmup_reset_for_live(&mut self, epoch: u8, starts: [u8; MAX_PLAYERS]) -> bool {
        self.reset_for_live(epoch, starts)
    }
    fn warmup_fresh_starts(&mut self, nonce: u32) -> [u8; MAX_PLAYERS] {
        self.fresh_arena_starts(nonce)
    }
}
use halo_sim::multiplayer::{Duel, ShotHistory, MAX_REWIND};
use pack_format::{campaign::MpMode, PackNavNode};

#[derive(Default)]
struct Inputs {
    queue: [Option<(u32, Movement)>; 16],
    accepted: Option<u32>,
    applied: u32,
    late: u32,
    future: u32,
    held: Movement,
}

impl Inputs {
    fn push(&mut self, current: u32, tick: u32, m: Movement) -> bool {
        let delta = tick.wrapping_sub(current);
        if delta >= 16 {
            if current.wrapping_sub(tick) < 0x8000_0000 {
                self.late = self.late.saturating_add(1);
            } else {
                self.future = self.future.saturating_add(1);
            }
            return false;
        }
        let slot = &mut self.queue[tick as usize % 16];
        if slot.is_some() {
            return false;
        }
        *slot = Some((tick, m));
        true
    }
    fn take(&mut self, tick: u32) -> Movement {
        if let Some((_, m)) = self.queue[tick as usize % 16].take() {
            self.accepted = Some(tick);
            self.applied += 1;
            self.held = m.held();
            m
        } else if self.accepted.is_some_and(|t| tick.wrapping_sub(t) <= 2) {
            self.held
        } else {
            Movement::default()
        }
    }
}

pub struct Round<'a> {
    duel: Duel<'a>,
    nav: &'a [PackNavNode],
    mode: MpMode,
    score_limit: u16,
    max_players: usize,
    bot_backfill: bool,
    player_count: usize,
    active_mask: u8,
    team_mask: u8,
    bot_mask: u8,
    bot_nav_cache: [i16; MAX_PLAYERS],
    pub tickets: [Option<LoadTicket>; MAX_PLAYERS],
    inputs: [Inputs; MAX_PLAYERS],
    start: u32,
    starts: [u8; MAX_PLAYERS],
    elapsed: u32,
    echoed: [u16; MAX_PLAYERS],
    fast_echoes: [u32; MAX_PLAYERS],
    beacon_sent_ms: [u32; 16],
    pings: [u16; MAX_PLAYERS],
    last_ping_sent_ms: [u32; MAX_PLAYERS],
    event: ArenaEvent,
    rewind: [usize; MAX_PLAYERS],
    history: ShotHistory,
    last_input: [u32; MAX_PLAYERS],
    idle_ticks: [u32; MAX_PLAYERS],
    afk_warned: [bool; MAX_PLAYERS],
    pub result: Option<ArenaRoundResult>,
    done: [bool; MAX_PLAYERS],
    result_wait: u32,
    phase: RoundPhase,
    /// Monotonic Warmup -> Live reset generation (`0` until the first reset).
    epoch: u8,
    /// `start` nonce in force before the last reset; `PhaseReset` rides it so clients still accept it.
    prev_start: u32,
    /// Warmup world tick at the moment of the reset (ticks restart at 0 under the new `start`).
    live_start_tick: u32,
    hold_ticks: u8,
    reset_active: bool,
    reset_pending: [bool; MAX_PLAYERS],
    reset_sends: u8,
    reset_ticks: u32,
    chat_in: [Option<ChatText>; MAX_PLAYERS],
    #[cfg(test)]
    pub crossing: bool,
    #[cfg(test)]
    pub pads: Option<crate::match_check::Pads<'a>>,
}

pub enum Step {
    Wait,
    Send([Option<Packet>; MAX_PLAYERS]),
    Complete,
    Abort,
}

impl<'a> Round<'a> {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        mut duel: Duel<'a>,
        nav: &'a [PackNavNode],
        max_players: usize,
        player_count: usize,
        team_mask: u8,
        bot_backfill: bool,
        tickets: [Option<LoadTicket>; MAX_PLAYERS],
        nonce: u32,
    ) -> Self {
        let starts = duel.dedicated_arena_starts(nonce);
        let active_mask = ((1u16 << player_count) - 1) as u8;
        let mode = duel.world().mp_config.mode;
        let score_limit = duel.world().mp_config.score_limit;
        Self {
            duel,
            nav,
            mode,
            score_limit,
            max_players: max_players.clamp(2, MAX_PLAYERS),
            bot_backfill,
            player_count,
            active_mask,
            team_mask,
            bot_mask: 0,
            bot_nav_cache: [-1; MAX_PLAYERS],
            tickets,
            inputs: Default::default(),
            start: nonce.max(1),
            starts,
            elapsed: 0,
            echoed: [0; MAX_PLAYERS],
            fast_echoes: [0; MAX_PLAYERS],
            beacon_sent_ms: [0; 16],
            pings: [u16::MAX; MAX_PLAYERS],
            last_ping_sent_ms: [0; MAX_PLAYERS],
            event: ArenaEvent::default(),
            rewind: [0; MAX_PLAYERS],
            history: ShotHistory::default(),
            last_input: [0; MAX_PLAYERS],
            idle_ticks: [0; MAX_PLAYERS],
            afk_warned: [false; MAX_PLAYERS],
            result: None,
            done: [false; MAX_PLAYERS],
            result_wait: 0,
            phase: RoundPhase::Live,
            epoch: 0,
            prev_start: 0,
            live_start_tick: 0,
            hold_ticks: 0,
            reset_active: false,
            reset_pending: [false; MAX_PLAYERS],
            reset_sends: 0,
            reset_ticks: 0,
            chat_in: [None; MAX_PLAYERS],
            #[cfg(test)]
            crossing: false,
            #[cfg(test)]
            pads: None,
        }
    }

    /// Unscored Warmup round. Starts without a countdown so the first human (and every later
    /// joiner) enters through snapshots like Join-in-Progress. `tickets[s] == None` seats are
    /// vacated; a solo warmup is a 2-seat world with one vacated seat because the arena wire
    /// format and spawn tables need `player_count >= 2`.
    #[allow(clippy::too_many_arguments)]
    pub fn new_warmup(
        duel: Duel<'a>,
        nav: &'a [PackNavNode],
        max_players: usize,
        player_count: usize,
        team_mask: u8,
        bot_backfill: bool,
        tickets: [Option<LoadTicket>; MAX_PLAYERS],
        nonce: u32,
    ) -> Self {
        let mut r = Self::new(
            duel, nav, max_players, player_count.max(2), team_mask, bot_backfill, tickets, nonce,
        );
        r.phase = RoundPhase::Warmup;
        r.elapsed = COUNTDOWN_TICKS + 1;
        r.duel.warmup_enter();
        for s in 0..r.player_count {
            if r.tickets[s].is_some() {
                r.rewind[s] = 4.min(MAX_REWIND);
            } else {
                r.duel.deactivate_seat(s);
                r.active_mask &= !(1 << s);
            }
        }
        r
    }

    #[cfg(test)]
    pub fn phase(&self) -> RoundPhase {
        self.phase
    }

    pub fn is_warmup(&self) -> bool {
        self.phase == RoundPhase::Warmup
    }

    pub fn epoch(&self) -> u8 {
        self.epoch
    }

    /// Current `start` nonce stamped on every packet of this round.
    #[cfg(test)]
    pub fn start(&self) -> u32 {
        self.start
    }

    /// True during the post-`PhaseReset` 3-2-1 countdown of a Live round. New joiners are
    /// refused at the door but already-loading clients are queued until it ends.
    pub fn joins_queued(&self) -> bool {
        self.phase == RoundPhase::Live && self.elapsed <= COUNTDOWN_TICKS && self.result.is_none()
    }

    pub fn player_count(&self) -> usize {
        self.player_count
    }

    #[cfg(test)]
    pub fn active_mask(&self) -> u8 {
        self.active_mask
    }

    #[cfg(test)]
    pub fn wall_crossings(&self) -> u32 {
        self.duel.world().wall_crossings
    }

    pub fn bot_mask(&self) -> u8 {
        self.bot_mask
    }

    pub fn team_mask(&self) -> u8 {
        self.team_mask
    }

    pub fn accolades(&self, winner: u8) -> [u8; MAX_PLAYERS] {
        self.duel.compute_accolades(winner)
    }

    pub fn pings(&self) -> [u16; MAX_PLAYERS] {
        self.pings
    }

    pub fn late_counts(&self) -> [u32; MAX_PLAYERS] {
        core::array::from_fn(|i| self.inputs[i].late)
    }

    pub fn future_counts(&self) -> [u32; MAX_PLAYERS] {
        core::array::from_fn(|i| self.inputs[i].future)
    }

    pub fn human_mask(&self) -> u8 {
        self.active_mask & !self.bot_mask
    }

    pub fn human_count(&self) -> usize {
        self.human_mask().count_ones() as usize
    }

    pub fn active_count(&self) -> usize {
        self.active_mask.count_ones() as usize
    }

    /// True when the round has enough remaining combatants to continue under the active policy.
    pub fn can_continue(&self) -> bool {
        // Combat requirements no longer apply once the winning tick is frozen.
        // Finish the scoreboard and map rotation even if everyone disconnects.
        if self.result.is_some() {
            return true;
        }
        let humans = self.human_count();
        if humans == 0 {
            return false;
        }
        // A sole human can wait in Warmup indefinitely; Warmup never needs opponents.
        if self.phase == RoundPhase::Warmup {
            return true;
        }
        if self.bot_backfill {
            return humans >= 1 && self.active_count() >= 2;
        }
        if self.mode.is_team() {
            let mut red = 0usize;
            let mut blue = 0usize;
            for i in 0..self.player_count {
                if (self.active_mask & (1 << i)) == 0 {
                    continue;
                }
                if (self.team_mask & (1 << i)) == 0 {
                    red += 1;
                } else {
                    blue += 1;
                }
            }
            red >= 1 && blue >= 1
        } else {
            humans >= 2
        }
    }

    /// True when a new player can Join-in-Progress into this active round.
    pub fn accepts_jip(&self) -> bool {
        if self.result.is_some() {
            return false;
        }
        if self.phase == RoundPhase::Warmup {
            // Warmup is always joinable: no countdown gate, no score-limit lock.
            return self.human_count() < self.max_players;
        }
        if self.elapsed <= COUNTDOWN_TICKS {
            return false;
        }
        if self.human_count() >= self.max_players {
            return false;
        }
        // Lock out JIP in the final stretch so late joiners never load directly into Game Over.
        let lock_margin = if self.mode == MpMode::CaptureTheFlag { 1 } else if self.mode.is_koth() { 10 } else { 2 };
        let lock_at = self.score_limit.saturating_sub(lock_margin);
        if lock_at > 0 {
            let w = self.duel.world();
            let b = &w.bipeds;
            if self.mode == MpMode::CaptureTheFlag {
                if w.mp_objective.ctf_scores[0] >= lock_at || w.mp_objective.ctf_scores[1] >= lock_at {
                    return false;
                }
            } else if self.mode.is_koth() {
                if (0..self.player_count).any(|i| w.mp_objective.hill_seconds[i] >= lock_at) {
                    return false;
                }
            } else if self.mode.is_team() {
                let mut teams = [0u16; 2];
                for i in 0..self.player_count {
                    let t = ((self.team_mask >> i) & 1) as usize;
                    teams[t] = teams[t].saturating_add(b[i].kills);
                }
                if teams[0] >= lock_at || teams[1] >= lock_at {
                    return false;
                }
            } else if (0..self.player_count).any(|i| b[i].kills >= lock_at) {
                return false;
            }
        }
        true
    }

    fn emit_event(&mut self, kind: u8, seat: usize) {
        let next_seq = self.event.seq.wrapping_add(1).max(1);
        self.event = ArenaEvent {
            seq: next_seq,
            kind,
            seat: seat as u8,
        };
    }

    /// Seed AI Spartan bots up to `target_players` total active seats (clamped to `max_players`),
    /// balanced across Red/Blue in team modes, with clear `[BOT]` service-tag profiles.
    /// Existing bots are replaced 1-for-1 when real humans join via `join_in_progress`.
    /// Returns the number of bots added.
    pub fn seed_bots_to(
        &mut self,
        target_players: usize,
        seat_profiles: &mut [pack_format::campaign::PlayerProfile; MAX_PLAYERS],
    ) -> usize {
        if self.result.is_some() || self.human_count() == 0 {
            return 0;
        }
        let target = target_players.min(self.max_players);
        if self.active_count() >= target {
            return 0;
        }
        const BOT_NAMES: [&[u8]; MAX_PLAYERS] = [
            b"SARGE",
            b"GRIF",
            b"SIMMONS",
            b"CABOOSE",
            b"CHURCH",
            b"TUCKER",
            b"DONUT",
            b"TEX",
        ];
        const BOT_COLORS: [u8; MAX_PLAYERS] = [1, 4, 2, 3, 5, 6, 7, 0];
        let mut added = 0usize;
        let mut name_cursor = (self.start as usize) % BOT_NAMES.len();
        while self.active_count() < target {
            let Some(seat) = (0..self.player_count)
                .find(|&s| (self.active_mask & (1 << s)) == 0 && self.tickets[s].is_none())
                .or_else(|| (self.player_count < self.max_players).then_some(self.player_count))
            else {
                break;
            };
            let target_team = if self.mode.is_team() {
                let mut red = 0usize;
                let mut blue = 0usize;
                for i in 0..self.player_count {
                    if (self.active_mask & (1 << i)) == 0 {
                        continue;
                    }
                    if (self.team_mask & (1 << i)) == 0 {
                        red += 1;
                    } else {
                        blue += 1;
                    }
                }
                if blue < red {
                    1u8
                } else if red < blue {
                    0u8
                } else {
                    u8::from((self.team_mask & 1) == 0)
                }
            } else {
                0u8
            };
            let bidx = name_cursor % BOT_NAMES.len();
            name_cursor += 1;
            let profile = pack_format::campaign::PlayerProfile::from_bytes(
                BOT_NAMES[bidx],
                BOT_COLORS[bidx],
            )
            .with_service_tag(b"BOT");
            if !self.duel.spawn_jip_seat(seat, target_team, profile) {
                break;
            }
            self.duel.set_seat_bot(seat, true);
            self.player_count = self.duel.player_count();
            self.active_mask = self.duel.active_mask();
            self.team_mask = self.duel.team_mask();
            self.bot_mask = self.duel.bot_mask();
            self.tickets[seat] = None;
            self.inputs[seat] = Inputs::default();
            self.idle_ticks[seat] = 0;
            self.afk_warned[seat] = false;
            self.done[seat] = false;
            self.pings[seat] = u16::MAX;
            self.rewind[seat] = 0;
            self.bot_nav_cache[seat] = -1;
            self.last_input[seat] = self.duel.world().tick_count;
            seat_profiles[seat] = profile;
            added += 1;
        }
        added
    }

    /// Handle a human disconnecting mid-match.
    /// - Default (`bot_backfill == false`): Halo 2/3 classic — deactivate seat, emit `LEFT`.
    /// - `--bot-backfill`: replace leaver with AI Spartan bot, emit `LEFT_BOT`.
    /// Returns `true` if the round should continue, `false` if it must stop.
    pub fn drop_seat(&mut self, seat: usize) -> bool {
        if seat < self.player_count && (self.human_mask() & (1 << seat)) != 0 {
            self.tickets[seat] = None;
            self.done[seat] = true;
            self.pings[seat] = u16::MAX;
            if self.result.is_some() {
                // Stop sending to this seat without mutating the final world
                // snapshot or spawning a replacement bot during the hold.
                self.active_mask &= !(1 << seat);
                return true;
            }
            if self.phase == RoundPhase::Live && self.bot_backfill && self.human_count() > 1 {
                self.bot_mask |= 1 << seat;
                self.bot_nav_cache[seat] = -1;
                self.duel.set_seat_bot(seat, true);
                self.emit_event(ARENA_EVENT_LEFT_BOT, seat);
            } else if self.bot_backfill && self.human_count() == 1 {
                // Only this human was left — everyone left, stop cleanly.
                self.active_mask &= !(1 << seat);
                self.bot_mask &= !(1 << seat);
                self.duel.deactivate_seat(seat);
                self.emit_event(ARENA_EVENT_LEFT, seat);
            } else {
                self.active_mask &= !(1 << seat);
                self.bot_mask &= !(1 << seat);
                self.duel.deactivate_seat(seat);
                self.emit_event(ARENA_EVENT_LEFT, seat);
            }
        }
        self.can_continue()
    }

    /// Admit a newly loaded Join-in-Progress human directly into an open or bot-filled seat.
    pub fn join_in_progress(
        &mut self,
        ticket: LoadTicket,
        profile: pack_format::campaign::PlayerProfile,
        now_ms: u32,
    ) -> Option<usize> {
        if !self.accepts_jip() {
            return None;
        }
        let target_team = if self.mode.is_team() {
            let mut red_h = 0usize;
            let mut blue_h = 0usize;
            for i in 0..self.player_count {
                if (self.human_mask() & (1 << i)) == 0 {
                    continue;
                }
                if (self.team_mask & (1 << i)) == 0 {
                    red_h += 1;
                } else {
                    blue_h += 1;
                }
            }
            if blue_h < red_h { 1u8 } else { 0u8 }
        } else {
            0u8
        };
        // 1. Prefer replacing an AI backfill bot (matching target_team in Team Slayer first)
        let seat = (0..self.player_count)
            .find(|&s| {
                (self.bot_mask & (1 << s)) != 0
                    && (!self.mode.is_team()
                        || ((self.team_mask >> s) & 1) == target_team)
            })
            .or_else(|| (0..self.player_count).find(|&s| (self.bot_mask & (1 << s)) != 0))
            // 2. Otherwise reuse a vacated seat
            .or_else(|| (0..self.player_count).find(|&s| (self.active_mask & (1 << s)) == 0))
            // 3. Otherwise expand into a fresh seat up to max_players
            .or_else(|| (self.player_count < self.max_players).then_some(self.player_count))?;

        if !self.duel.spawn_jip_seat(seat, target_team, profile) {
            return None;
        }
        self.player_count = self.duel.player_count();
        self.active_mask = self.duel.active_mask();
        self.team_mask = self.duel.team_mask();
        self.bot_mask = self.duel.bot_mask();
        self.tickets[seat] = Some(ticket);
        self.history.forget_seat(seat);
        self.inputs[seat] = Inputs::default();
        self.idle_ticks[seat] = 0;
        self.afk_warned[seat] = false;
        self.done[seat] = false;
        self.last_input[seat] = self.duel.world().tick_count;
        self.rewind[seat] = 4.min(MAX_REWIND);
        self.pings[seat] = u16::MAX;
        self.last_ping_sent_ms[seat] = now_ms.wrapping_sub(950);
        self.bot_nav_cache[seat] = -1;
        self.emit_event(ARENA_EVENT_JOINED, seat);
        Some(seat)
    }

    /// Map smoothed RTT (ms) to bounded per-seat lag-compensation rewind ticks at 30 Hz.
    /// Baseline 3 ticks covers 15 Hz snapshot interpolation + input lead; each ~67 ms of RTT
    /// adds 1 half-RTT tick (33.3 ms), clamped to `MAX_REWIND` (6 ticks = 200 ms).
    fn rewind_ticks_for_rtt(rtt_ms: u16) -> usize {
        if rtt_ms == u16::MAX {
            return 3;
        }
        (3 + (rtt_ms as usize) / 67).min(MAX_REWIND)
    }

    fn record_ping(&mut self, seat: usize, rtt_ms: u32) {
        if seat >= self.player_count || rtt_ms > 9999 {
            return;
        }
        let sample = (rtt_ms.max(1)) as u16;
        let cur = self.pings[seat];
        self.pings[seat] = if cur == u16::MAX {
            sample
        } else {
            ((cur as u32 * 3 + sample as u32) / 4).clamp(1, 9999) as u16
        };
        self.rewind[seat] = Self::rewind_ticks_for_rtt(self.pings[seat]);
    }

    /// Issue lightweight 1 Hz `Body::Ping` probes to every active human during `Playing`.
    pub fn poll_pings(&mut self, now_ms: u32) -> [Option<Packet>; MAX_PLAYERS] {
        let mut out = [None; MAX_PLAYERS];
        // Warmup probes continuously so every seat has an RTT before the Live transition.
        let counting_down = self.phase == RoundPhase::Live && self.elapsed <= COUNTDOWN_TICKS;
        if counting_down || self.result.is_some() {
            return out;
        }
        let hmask = self.human_mask();
        for i in 0..self.player_count {
            if (hmask & (1 << i)) == 0 {
                continue;
            }
            if now_ms.wrapping_sub(self.last_ping_sent_ms[i]) >= 1000 {
                self.last_ping_sent_ms[i] = now_ms;
                out[i] = Some(Packet {
                    start: self.start,
                    tick: now_ms,
                    body: Body::Ping,
                });
            }
        }
        out
    }

    /// Every human has answered at least one RTT probe.
    fn all_humans_pinged(&self) -> bool {
        let hmask = self.human_mask();
        (0..self.player_count).all(|i| (hmask & (1 << i)) == 0 || self.pings[i] != u16::MAX)
    }

    /// Human seats split across both teams with sizes differing by at most one.
    pub fn humans_balanced(&self) -> bool {
        let (mut red, mut blue) = (0usize, 0usize);
        for i in 0..self.player_count {
            if (self.human_mask() & (1 << i)) == 0 {
                continue;
            }
            if (self.team_mask & (1 << i)) == 0 {
                red += 1;
            } else {
                blue += 1;
            }
        }
        red >= 1 && blue >= 1 && red.abs_diff(blue) <= 1
    }

    /// Warmup -> Live preconditions: at least two humans, balanced teams in team modes, and at
    /// least one ping echo from every human seat.
    pub fn ready_for_live(&self) -> bool {
        self.phase == RoundPhase::Warmup
            && self.human_count() >= 2
            && (!self.mode.is_team() || self.humans_balanced())
            && self.all_humans_pinged()
    }

    /// Flip Warmup -> Live. Resets the world in place (no map reload), bumps `epoch`, rotates the
    /// `start` nonce and re-arms the 3-2-1 `ArenaCountdown`. `PhaseReset` packets are emitted by
    /// `phase_reset_packets` (immediately, then on `BEACON_INTERVAL` until acknowledged).
    /// Returns `false` (nothing changed) when preconditions fail or the sim refuses the reset.
    pub fn begin_live(&mut self, nonce: u32) -> bool {
        if !self.ready_for_live() {
            return false;
        }
        let epoch = self.epoch.wrapping_add(1).max(1);
        let warmup_tick = self.duel.world().tick_count;
        let starts = self.duel.warmup_fresh_starts(nonce);
        if !self.duel.warmup_reset_for_live(epoch, starts) {
            return false;
        }
        let mut new_start = nonce.max(1);
        if new_start == self.start {
            new_start = new_start.wrapping_add(1).max(1);
        }
        self.prev_start = self.start;
        self.start = new_start;
        self.epoch = epoch;
        self.live_start_tick = warmup_tick;
        self.phase = RoundPhase::Live;
        self.starts = starts;
        self.player_count = self.duel.player_count();
        self.active_mask = self.duel.active_mask();
        self.team_mask = self.duel.team_mask();
        self.bot_mask = self.duel.bot_mask();
        self.elapsed = 0;
        self.hold_ticks = PHASE_RESET_HOLD_TICKS;
        self.echoed = [0; MAX_PLAYERS];
        self.fast_echoes = [0; MAX_PLAYERS];
        self.beacon_sent_ms = [0; 16];
        self.inputs = Default::default();
        self.history = ShotHistory::default();
        self.bot_nav_cache = [-1; MAX_PLAYERS];
        self.result = None;
        self.done = [false; MAX_PLAYERS];
        self.result_wait = 0;
        self.idle_ticks = [0; MAX_PLAYERS];
        self.afk_warned = [false; MAX_PLAYERS];
        self.chat_in = [None; MAX_PLAYERS];
        let tick = self.duel.world().tick_count;
        self.last_input = [tick; MAX_PLAYERS];
        let hmask = self.human_mask();
        self.reset_pending = core::array::from_fn(|i| (hmask & (1 << i)) != 0);
        self.reset_active = true;
        self.reset_sends = 0;
        self.reset_ticks = 0;
        true
    }

    /// `Body::PhaseReset` for every human seat that has not yet answered under the new `start`.
    /// Sent immediately after `begin_live`, then every `BEACON_INTERVAL` ticks for ~1 s.
    /// Packets carry the PREVIOUS `start` nonce so clients still in the warmup session accept them.
    pub fn phase_reset_packets(&mut self) -> [Option<Packet>; MAX_PLAYERS] {
        let mut out = [None; MAX_PLAYERS];
        if !self.reset_active {
            return out;
        }
        let hmask = self.human_mask();
        let pending = |s: &Self, i: usize| (hmask & (1 << i)) != 0 && s.reset_pending[i];
        if self.reset_sends >= PHASE_RESET_SENDS || !(0..self.player_count).any(|i| pending(self, i)) {
            self.reset_active = false;
            return out;
        }
        if self.reset_sends != 0
            && self.reset_ticks < self.reset_sends as u32 * BEACON_INTERVAL
        {
            return out;
        }
        for i in 0..self.player_count {
            if pending(self, i) {
                out[i] = Some(Packet {
                    start: self.prev_start,
                    tick: self.live_start_tick,
                    body: Body::PhaseReset {
                        epoch: self.epoch,
                        live_start_tick: self.live_start_tick,
                    },
                });
            }
        }
        self.reset_sends += 1;
        out
    }

    /// In-game chat lines received since the last call (one per seat per drain).
    pub fn take_chat(&mut self) -> [Option<ChatText>; MAX_PLAYERS] {
        core::mem::take(&mut self.chat_in)
    }

    /// Fan a broadcast chat line out to every human seat as `Body::Chat`.
    pub fn chat_packets(&self, msg: LobbyChat) -> [Option<Packet>; MAX_PLAYERS] {
        let mut out = [None; MAX_PLAYERS];
        let hmask = self.human_mask();
        for i in 0..self.player_count {
            if (hmask & (1 << i)) != 0 {
                out[i] = Some(Packet {
                    start: self.start,
                    tick: self.duel.world().tick_count,
                    body: Body::Chat(msg),
                });
            }
        }
        out
    }

    pub fn receive(&mut self, i: usize, bytes: &[u8], now_ms: u32) -> Option<Packet> {
        if i >= self.player_count || (self.human_mask() & (1 << i)) == 0 {
            return None;
        }
        let ticket = self.tickets[i]?;
        let pkt = Packet::decode(ticket, bytes)?;
        if pkt.start != self.start {
            return None;
        }
        // Any valid packet under the post-reset `start` nonce proves this seat applied `PhaseReset`.
        self.reset_pending[i] = false;
        let tick = self.duel.world().tick_count;
        match pkt.body {
            Body::Ack
                if self.elapsed <= COUNTDOWN_TICKS
                    && pkt.tick < self.elapsed
                    && pkt.tick % BEACON_INTERVAL == 0 =>
            {
                let idx = (pkt.tick / BEACON_INTERVAL) as usize;
                let bit = 1 << idx;
                if self.echoed[i] & bit == 0 {
                    self.echoed[i] |= bit;
                    if self.elapsed - pkt.tick == 1 {
                        self.fast_echoes[i] += 1;
                    }
                    if idx < self.beacon_sent_ms.len() {
                        let rtt = now_ms.wrapping_sub(self.beacon_sent_ms[idx]);
                        self.record_ping(i, rtt);
                    }
                    return Some(Packet {
                        body: Body::Pong,
                        ..pkt
                    });
                }
            }
            Body::PingEcho if self.elapsed > COUNTDOWN_TICKS => {
                let rtt = now_ms.wrapping_sub(pkt.tick);
                self.record_ping(i, rtt);
            }
            Body::ChatSend(chat) if self.elapsed > COUNTDOWN_TICKS && self.result.is_none() => {
                self.chat_in[i] = Some(chat);
            }
            Body::Input { count, samples }
                if self.elapsed > COUNTDOWN_TICKS && self.result.is_none() =>
            {
                for (j, m) in samples.into_iter().take(count as usize).enumerate() {
                    if self.inputs[i].push(tick, pkt.tick.wrapping_sub(j as u32), m) {
                        self.last_input[i] = tick;
                    }
                }
            }
            Body::ArenaResultAck {
                player_count,
                winner,
                kills,
                deaths,
            } if pkt.tick == tick => {
                if self.result.is_some_and(|r| {
                    r.player_count == player_count
                        && r.winner == winner
                        && r.kills == kills
                        && r.deaths == deaths
                }) && !self.done[i]
                {
                    println!(
                        "Result ack seat={} tick={tick} kills={:?} deaths={:?}",
                        i + 1,
                        &kills[..self.player_count],
                        &deaths[..self.player_count],
                    );
                    self.done[i] = true;
                }
            }
            _ => {}
        }
        None
    }

    /// Excludes held movement and neutral frames substituted after a gap.
    pub fn inputs_applied(&self) -> [u32; MAX_PLAYERS] {
        core::array::from_fn(|i| self.inputs[i].applied)
    }

    pub fn fired_counts(&self) -> [u16; MAX_PLAYERS] {
        let mut out = [0u16; MAX_PLAYERS];
        for i in 0..self.player_count {
            if let Some(Body::ArenaSnapshot { local, .. }) =
                self.duel.arena_snapshot_body(i, None, self.pings, self.event)
            {
                out[i] = local.shots.fired;
            }
        }
        out
    }

    pub fn step(&mut self, now_ms: u32) -> Step {
        if self.reset_active {
            self.reset_ticks = self.reset_ticks.saturating_add(1);
        }
        if self.hold_ticks > 0 {
            self.hold_ticks -= 1;
            return Step::Wait;
        }
        if self.elapsed < COUNTDOWN_TICKS {
            let tick = self.elapsed;
            self.elapsed += 1;
            if tick % BEACON_INTERVAL != 0 {
                return Step::Wait;
            }
            let bidx = (tick / BEACON_INTERVAL) as usize;
            if bidx < self.beacon_sent_ms.len() {
                self.beacon_sent_ms[bidx] = now_ms;
            }
            let mut out = [None; MAX_PLAYERS];
            for i in 0..self.player_count {
                if (self.human_mask() & (1 << i)) == 0 {
                    continue;
                }
                out[i] = Some(Packet {
                    start: self.start,
                    tick,
                    body: Body::ArenaCountdown {
                        local_seat: i as u8,
                        player_count: self.player_count as u8,
                        active_mask: self.active_mask,
                        team_mask: self.team_mask,
                        starts: self.starts,
                    },
                });
            }
            return Step::Send(out);
        }
        // A timing sample from earlier in the countdown cannot arm the match.
        const FINAL_SECOND: u32 = (COUNTDOWN_TICKS - 30) / BEACON_INTERVAL;
        if self.elapsed == COUNTDOWN_TICKS {
            for i in 0..self.player_count {
                if (self.human_mask() & (1 << i)) != 0 && (self.echoed[i] >> FINAL_SECOND) == 0 {
                    if !self.drop_seat(i) {
                        return Step::Abort;
                    }
                }
            }
        }
        if self.result.is_some() {
            // Leave a readable final board on all human clients. Never step the
            // simulation or repeat the winning action during the hold.
            self.result_wait += 1;
            let hmask = self.human_mask();
            let all_done = (0..self.player_count)
                .all(|i| (hmask & (1 << i)) == 0 || self.done[i]);
            if all_done {
                return if self.result_wait >= 90 {
                    Step::Complete
                } else {
                    Step::Wait
                };
            }
            // At 30 Hz leave one second for the lobby update before the
            // client's five-second contact timeout, even if every ACK is lost.
            if self.result_wait >= 120 {
                // ACKs confirm delivery, not the authoritative score. Bound
                // retries without cancelling the round for every client.
                println!("Result delivery timed out at tick {}", self.duel.world().tick_count);
                return Step::Complete;
            }
            if self.result_wait % 6 != 0 {
                return Step::Wait;
            }
        } else if self.elapsed == COUNTDOWN_TICKS {
            for i in 0..self.player_count {
                if (self.human_mask() & (1 << i)) == 0 {
                    self.rewind[i] = 0;
                    continue;
                }
                self.rewind[i] = if self.pings[i] != u16::MAX {
                    Self::rewind_ticks_for_rtt(self.pings[i])
                } else if self.fast_echoes[i] * 2 > self.echoed[i].count_ones() {
                    3
                } else {
                    MAX_REWIND
                };
                self.last_ping_sent_ms[i] = now_ms;
            }
            println!(
                "Dedicated rewind ticks={:?}",
                &self.rewind[..self.player_count]
            );
            self.elapsed += 1;
        } else {
            let tick = self.duel.world().tick_count;
            for i in 0..self.player_count {
                if (self.human_mask() & (1 << i)) != 0
                    && tick.wrapping_sub(self.last_input[i]) >= 150
                {
                    println!("Seat {} timed out mid-match.", i + 1);
                    if !self.drop_seat(i) {
                        return Step::Abort;
                    }
                }
            }
            let mut inputs = [Movement::default(); MAX_PLAYERS];
            const AFK_WARN_TICKS: u32 = 30 * 45;
            const AFK_KICK_TICKS: u32 = 30 * 60;
            // No AFK kick in team bot play or solo human-vs-bots matches.
            let skip_afk = (self.bot_mask != 0
                && (self.duel.world().mp_config.mode.is_team()
                    || self.human_mask().count_ones() <= 1))
                // A lone human waiting for an opponent in Warmup is not AFK.
                || (self.phase == RoundPhase::Warmup && self.human_count() <= 1);
            for i in 0..self.player_count {
                if (self.active_mask & (1 << i)) == 0 {
                    continue;
                }
                if (self.bot_mask & (1 << i)) != 0 {
                    inputs[i] =
                        self.duel
                            .sample_bot_movement(i, self.nav, &mut self.bot_nav_cache[i], tick);
                } else {
                    let m = self.inputs[i].take(tick);
                    let active = m.forward != 0
                        || m.right != 0
                        || m.yaw != 0
                        || m.pitch != 0
                        || m.jump
                        || m.crouch
                        || m.melee
                        || m.change_weapon
                        || m.fire
                        || m.reload
                        || m.use_action
                        || m.throw_grenade
                        || m.change_grenade;
                    #[cfg(test)]
                    let active = active || self.pads.is_some();
                    if skip_afk || active {
                        self.idle_ticks[i] = 0;
                        self.afk_warned[i] = false;
                    } else {
                        self.idle_ticks[i] = self.idle_ticks[i].saturating_add(1);
                        if self.idle_ticks[i] == AFK_WARN_TICKS && !self.afk_warned[i] {
                            self.afk_warned[i] = true;
                            println!("Seat {} AFK warning (45s idle — kick in 15s).", i + 1);
                        } else if self.idle_ticks[i] >= AFK_KICK_TICKS {
                            println!("Seat {} kicked for AFK (60s idle).", i + 1);
                            self.idle_ticks[i] = 0;
                            self.afk_warned[i] = false;
                            if !self.drop_seat(i) {
                                return Step::Abort;
                            }
                            continue;
                        }
                    }
                    inputs[i] = m;
                }
            }
            #[cfg(test)]
            if let Some(p) = self.pads.as_mut() {
                let f = p.sample(self.duel.world(), tick);
                inputs[0] = f.host;
                inputs[1] = f.guest;
            }
            let mut ages = self.rewind;
            for i in 0..self.player_count {
                if (self.bot_mask & (1 << i)) != 0 {
                    ages[i] = 0; // Server-local bots see live positions directly.
                }
            }
            #[cfg(test)]
            let ages = if self.pads.is_some() {
                [0; MAX_PLAYERS]
            } else {
                ages
            };
            if self
                .duel
                .advance_arena_with_history(tick, &inputs, self.active_mask, &mut self.history, ages)
                .is_err()
            {
                return Step::Abort;
            }
        }
        let tick = self.duel.world().tick_count;
        let b = &self.duel.world().bipeds;
        #[cfg(test)]
        if self.crossing {
            if let Some(Body::ArenaSnapshot { local, remotes, .. }) =
                self.duel.arena_snapshot_body(0, None, self.pings, self.event)
            {
                if let Some(target) = remotes[1] {
                    let [x, y, z] = target.position;
                    let shots = local.shots;
                    println!(
                        "Cross {tick} {x} {y} {z} {} {} {}",
                        shots.fired, shots.hits, target.deaths
                    );
                }
            }
        }
        #[cfg(test)]
        if self.result.is_none() {
            if let Some(p) = &mut self.pads {
                p.observe(self.duel.world());
            }
        }
        // Warmup is never scored: no result, no carnage, no winner.
        if self.result.is_none() && self.phase == RoundPhase::Live {
            let mut kills = [0u16; MAX_PLAYERS];
            let mut deaths = [0u16; MAX_PLAYERS];
            for i in 0..self.player_count {
                kills[i] = b[i].kills;
                deaths[i] = b[i].deaths;
            }
            if let Some(ref_ticket) = self.tickets[..self.player_count]
                .iter()
                .copied()
                .flatten()
                .next()
            {
                let res = if self.mode.is_objective() {
                    let winner = self.duel.world().mp_winner;
                    if winner >= 0 {
                        ArenaRoundResult::from_objective(
                            ref_ticket,
                            tick,
                            self.player_count as u8,
                            winner as u8,
                            kills,
                            deaths,
                        )
                    } else {
                        None
                    }
                } else {
                    ArenaRoundResult::from_totals(
                        ref_ticket,
                        tick,
                        self.player_count as u8,
                        self.team_mask,
                        kills,
                        deaths,
                    )
                };
                if let Some(res) = res {
                    self.result = Some(res);
                }
            }
        }
        if self.result.is_none() && tick % 2 != 0 {
            return Step::Wait;
        }
        let mut out = [None; MAX_PLAYERS];
        let hmask = self.human_mask();
        for i in 0..self.player_count {
            if (hmask & (1 << i)) == 0 {
                continue;
            }
            let Some(body) = self.duel.arena_snapshot_body(
                i,
                self.inputs[i].accepted,
                self.pings,
                self.event,
            ) else {
                return Step::Abort;
            };
            out[i] = Some(Packet {
                start: self.start,
                tick,
                body,
            });
        }
        Step::Send(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use halo_net::lobby::Seat;
    #[test]
    fn dedicated_reused_seat_starts_with_a_fresh_idle_budget() {
        let Ok(packs) = std::env::var("HALO_TEST_PACKS") else { return };
        let bsp = std::fs::read(format!("{packs}/beavercreek/bsp0.hpak")).unwrap();
        let props = std::fs::read(format!("{packs}/beavercreek/props.hpak")).unwrap();
        let rules = halo_net::lobby::Rules::DUEL;
        let mut world = halo_sim::World::new([0.; 3], 0.);
        let duel = Duel::from_map_arena(&mut world, rules, 3, 0, 0, &bsp, &props).unwrap();
        let ticket = |session| LoadTicket {
            session, attempt: 1, revision: 1, round: 1, digest: 1, rules, seat: Seat::Host,
        };
        let mut tickets = [None; MAX_PLAYERS];
        for i in 0..3 { tickets[i] = Some(ticket(i as u32 + 1)); }
        let mut round = Round::new(duel, &[], 6, 3, 0, false, tickets, 123);
        round.elapsed = COUNTDOWN_TICKS + 1;
        round.idle_ticks[1] = 1799;
        round.afk_warned[1] = true;
        round.idle_ticks[2] = 500;
        assert!(round.drop_seat(1));
        assert_eq!(round.join_in_progress(ticket(4), pack_format::campaign::PlayerProfile::DEFAULT, 100), Some(1));
        assert_eq!(round.idle_ticks[1], 0);
        assert!(!round.afk_warned[1]);
        assert_eq!(round.idle_ticks[2], 500);
    }

    #[test]
    fn dedicated_timing_echo_is_once_per_seat_and_early_probes_cannot_arm_play() {
        use halo_net::lobby::Rules;
        let Ok(packs) = std::env::var("HALO_TEST_PACKS") else {
            return;
        };
        let bsp = std::fs::read(format!("{packs}/beavercreek/bsp0.hpak")).unwrap();
        let props = std::fs::read(format!("{packs}/beavercreek/props.hpak")).unwrap();
        let rules = Rules::DUEL;
        let mut tickets = [None; MAX_PLAYERS];
        for i in 0..2 {
            tickets[i] = Some(LoadTicket {
                session: (i + 1) as u32,
                attempt: 1,
                revision: 1,
                round: 1,
                digest: 1,
                rules,
                seat: Seat::Host,
            });
        }
        let mut world = halo_sim::World::new([0.; 3], 0.);
        for both_ready in [false, true] {
            let duel = Duel::from_map_arena(&mut world, rules, 2, 0, 0, &bsp, &props).unwrap();
            let mut round = Round::new(duel, &[], 6, 2, 0, false, tickets, 123);
            let mut buf = [0; halo_net::play::MAX_BYTES];
            let mut delayed: Option<Packet> = None;
            let mut now = 100u32;
            for tick in 0..COUNTDOWN_TICKS {
                now += 33;
                let step = round.step(now);
                if let Some(ack) = delayed.take() {
                    let bytes = ack.encode(tickets[1].unwrap(), &mut buf).unwrap();
                    assert_eq!(
                        round.receive(1, bytes, now),
                        Some(Packet {
                            body: Body::Pong,
                            ..ack
                        })
                    );
                    assert!(round.receive(1, bytes, now).is_none());
                }
                let Step::Send(beacons) = step else {
                    continue;
                };
                for i in 0..2 {
                    let Some(beacon) = beacons[i] else { continue };
                    if !both_ready && i == 1 && tick >= COUNTDOWN_TICKS - 30 {
                        continue;
                    }
                    let ack = Packet {
                        body: Body::Ack,
                        ..beacon
                    };
                    let future = Packet {
                        tick: tick + BEACON_INTERVAL,
                        ..ack
                    };
                    assert!(round
                        .receive(i, future.encode(tickets[i].unwrap(), &mut buf).unwrap(), now)
                        .is_none());
                    let bytes = ack.encode(tickets[i].unwrap(), &mut buf).unwrap();
                    assert!(round.receive(1 - i, bytes, now).is_none());
                    if i == 1 && tick > 0 {
                        delayed = Some(ack);
                        continue;
                    }
                    assert_eq!(
                        round.receive(i, bytes, now),
                        Some(Packet {
                            body: Body::Pong,
                            ..ack
                        })
                    );
                    assert!(round.receive(i, bytes, now).is_none());
                }
            }
            if both_ready {
                assert!(matches!(round.step(now + 33), Step::Send(_)));
                assert_eq!(&round.rewind[..2], &[3, 3]);
            } else {
                assert!(matches!(round.step(now + 33), Step::Abort));
            }
        }
    }

    #[test]
    fn dynamic_rtt_updates_rewind_and_lands_high_rtt_hitscan_on_moving_target() {
        use halo_sim::collision::make_collision_tri;
        use halo_sim::{WeaponKind, WeaponSlot, World};
        use halo_net::lobby::Rules;

        // Verify RTT -> rewind mapping across LAN, US cross-country, and US<->EU latencies.
        assert_eq!(Round::rewind_ticks_for_rtt(u16::MAX), 3);
        assert_eq!(Round::rewind_ticks_for_rtt(15), 3);
        assert_eq!(Round::rewind_ticks_for_rtt(80), 4);
        assert_eq!(Round::rewind_ticks_for_rtt(150), 5);
        assert_eq!(Round::rewind_ticks_for_rtt(210), MAX_REWIND);
        assert_eq!(Round::rewind_ticks_for_rtt(500), MAX_REWIND);

        // End-to-end 200ms RTT (6-tick rewind) hitscan shot against a moving target.
        let floor = [
            make_collision_tri([-16., -16., 0.], [16., -16., 0.], [16., 16., 0.]),
            make_collision_tri([-16., -16., 0.], [16., 16., 0.], [-16., 16., 0.]),
        ];
        let starts = [
            pack_format::campaign::SlayerStart {
                position: [-4., 0., 0.],
                facing: 0.,
            },
            pack_format::campaign::SlayerStart {
                position: [4., 0., 0.],
                facing: core::f32::consts::PI,
            },
        ];
        let mut world = World::new([0.; 3], 0.);
        let duel = Duel::start(
            &mut world,
            Rules::DUEL,
            Seat::Host,
            &starts,
            halo_sim::collision::CollisionWorld::from_flat(&floor),
        )
        .unwrap();
        let mut tickets = [None; MAX_PLAYERS];
        for i in 0..2 {
            tickets[i] = Some(LoadTicket {
                session: (i + 1) as u32,
                attempt: 1,
                revision: 1,
                round: 1,
                digest: 1,
                rules: Rules::DUEL,
                seat: Seat::Host,
            });
        }
        let mut round = Round::new(duel, &[], 2, 2, 0, false, tickets, 77);
        // Fast-forward past countdown into live Playing state.
        round.elapsed = COUNTDOWN_TICKS + 1;
        round.duel.world_mut().aim_assist_mode = halo_sim::controls::AimAssistMode::Off;
        round.duel.world_mut().psp_aim_assist_override = false;
        // Simulate 210ms RTT PingEcho on seat 0 -> dynamically raises rewind[0] to MAX_REWIND (6).
        let mut buf = [0; halo_net::play::MAX_BYTES];
        let echo = Packet {
            start: round.start,
            tick: 1000,
            body: Body::PingEcho,
        };
        let bytes = echo.encode(tickets[0].unwrap(), &mut buf).unwrap();
        round.receive(0, bytes, 1210);
        assert_eq!(round.pings()[0], 210);
        assert_eq!(round.rewind[0], MAX_REWIND);

        // Seat 0 stands at (-4, 0, 0) aiming straight along +X; seat 1 crosses y=0 at tick 0
        // and moves smoothly to y=0.60 by tick 6 (outside live capsule radius ~0.28).
        round.duel.world_mut().bipeds[0].pos = [-4., 0., 0.];
        round.duel.world_mut().bipeds[0].yaw = 0.;
        round.duel.world_mut().bipeds[0].pitch = -0.025;
        round.duel.world_mut().bipeds[0].weapons[0] = WeaponSlot {
            kind: WeaponKind::Pistol,
            mag_ammo: 12,
            reserve_ammo: 0,
        };
        let initial_shield = round.duel.world().bipeds[1].shield;
        for tick in 0..=MAX_REWIND as u32 {
            round.duel.world_mut().bipeds[1].pos = [4., tick as f32 * 0.10, 0.];
            let mut m0 = Movement::default();
            if tick == MAX_REWIND as u32 {
                m0.fire = true;
            }
            let pkt0 = Packet {
                start: round.start,
                tick,
                body: Body::Input {
                    count: 1,
                    samples: [m0, Movement::default(), Movement::default()],
                },
            };
            let b0 = pkt0.encode(tickets[0].unwrap(), &mut buf).unwrap();
            round.receive(0, b0, 1210 + tick * 33);
            let pkt1 = Packet {
                start: round.start,
                tick,
                body: Body::Input {
                    count: 1,
                    samples: [Movement::default(); 3],
                },
            };
            let b1 = pkt1.encode(tickets[1].unwrap(), &mut buf).unwrap();
            round.receive(1, b1, 1210 + tick * 33);
            let _ = round.step(1210 + tick * 33);
        }
        assert!(
            round.duel.world().bipeds[1].shield < initial_shield,
            "210ms RTT hitscan shot with 6-tick rewind must hit moving target"
        );
    }

    #[test]
    fn team_bot_play_skips_afk_kick() {
        let Ok(packs) = std::env::var("HALO_TEST_PACKS") else {
            return;
        };
        let bsp = std::fs::read(format!("{packs}/beavercreek/bsp0.hpak")).unwrap();
        let props = std::fs::read(format!("{packs}/beavercreek/props.hpak")).unwrap();
        let rules = halo_net::lobby::Rules {
            mode: pack_format::campaign::MpMode::TeamSlayer,
            ..halo_net::lobby::Rules::DUEL
        };
        let mut world = halo_sim::World::new([0.; 3], 0.);
        let duel = Duel::from_map_arena(&mut world, rules, 3, 0, 0b010, &bsp, &props).unwrap();
        let ticket = |session| LoadTicket {
            session, attempt: 1, revision: 1, round: 1, digest: 1, rules, seat: Seat::Host,
        };
        let mut tickets = [None; MAX_PLAYERS];
        for i in 0..3 { tickets[i] = Some(ticket(i as u32 + 1)); }
        // Seat 2 is a bot (`bot_backfill = true` after seat 2 drops).
        let mut round = Round::new(duel, &[], 6, 3, 0b010, true, tickets, 123);
        assert!(round.drop_seat(2));
        assert_ne!(round.bot_mask() & (1 << 2), 0);
        round.elapsed = COUNTDOWN_TICKS + 1;
        round.idle_ticks[0] = 30 * 60;
        round.idle_ticks[1] = 30 * 60;
        let now = 1000u32;
        for i in 0..2 {
            round.last_input[i] = round.duel.world().tick_count;
        }
        let _ = round.step(now);
        assert_eq!(round.active_mask() & 0b011, 0b011, "humans in team bot play must not be AFK-kicked");
        assert_eq!(round.idle_ticks[0], 0);
        assert_eq!(round.idle_ticks[1], 0);
    }

    #[test]
    fn input_is_bounded_deduplicated_and_does_not_repeat_fire() {
        let mut q = Inputs::default();
        let m = Movement {
            fire: true,
            forward: 87,
            ..Default::default()
        };
        assert!(!q.push(8, 7, m));
        assert!(!q.push(8, 24, m));
        assert!(q.push(8, 9, m));
        assert!(!q.push(8, 9, Movement::default()));
        assert_eq!(q.take(8), Movement::default());
        assert_eq!(q.take(9), m);
        assert_eq!(q.take(10), m.held());
        assert_eq!(q.take(12), Movement::default());
        assert_eq!(q.applied, 1);
    }
}

#[cfg(test)]
mod warmup_tests {
    use super::*;
    use halo_net::lobby::{Rules, Seat};
    use halo_net::play::MAX_BYTES;
    use halo_sim::World;
    use pack_format::campaign::PlayerProfile;

    fn packs() -> Option<(Vec<u8>, Vec<u8>)> {
        let dir = std::env::var("HALO_TEST_PACKS").ok()?;
        Some((
            std::fs::read(format!("{dir}/beavercreek/bsp0.hpak")).unwrap(),
            std::fs::read(format!("{dir}/beavercreek/props.hpak")).unwrap(),
        ))
    }

    fn ticket(i: u32, rules: Rules) -> LoadTicket {
        LoadTicket { session: i + 1, attempt: 1, revision: 1, round: 1, digest: 1, rules, seat: Seat::Host }
    }

    fn as_client(t: LoadTicket) -> LoadTicket {
        LoadTicket { seat: Seat::Guest, ..t }
    }

    fn warm<'a>(
        world: &'a mut World,
        bsp: &'a [u8],
        props: &'a [u8],
        humans: usize,
        bot_backfill: bool,
        rules: Rules,
        team_mask: u8,
    ) -> Round<'a> {
        let duel = Duel::from_map_arena(world, rules, 2, 0, team_mask, bsp, props).unwrap();
        let mut tickets = [None; MAX_PLAYERS];
        for i in 0..humans {
            tickets[i] = Some(ticket(i as u32, rules));
        }
        Round::new_warmup(duel, &[], 6, 2, team_mask, bot_backfill, tickets, 123)
    }

    fn send(round: &mut Round<'_>, seat: usize, start: u32, tick: u32, body: Body, now: u32) -> Option<Packet> {
        let t = round.tickets[seat].unwrap();
        let mut buf = [0; MAX_BYTES];
        let bytes = Packet { start, tick, body }.encode(t, &mut buf).unwrap();
        round.receive(seat, bytes, now)
    }

    fn echo(round: &mut Round<'_>, seat: usize, now: u32) {
        let start = round.start();
        send(round, seat, start, now - 40, Body::PingEcho, now);
    }

    fn drive_input(round: &mut Round<'_>, seats: usize, tick: u32, now: u32) {
        let start = round.start();
        for seat in 0..seats {
            let body = Body::Input { count: 1, samples: [Movement::default(); 3] };
            send(round, seat, start, tick, body, now);
        }
    }

    #[test]
    fn solo_warmup_stays_open_unscored_and_never_aborts() {
        let Some((bsp, props)) = packs() else { return };
        let mut world = World::new([0.; 3], 0.);
        let mut round = warm(&mut world, &bsp, &props, 1, true, Rules::DUEL, 0);
        assert_eq!(round.phase(), RoundPhase::Warmup);
        assert_eq!(round.human_count(), 1);
        assert_eq!(round.active_mask(), 0b01, "spare seat is vacated, not a bot");
        assert_eq!(round.bot_mask(), 0);
        assert!(round.can_continue());
        assert!(round.accepts_jip(), "warmup is joinable from the first tick");
        for n in 0..300u32 {
            let tick = round.duel.world().tick_count;
            drive_input(&mut round, 1, tick, 2_000 + n * 33);
            // A leaked score must never end a warmup.
            round.duel.world_mut().bipeds[0].kills = 999;
            round.duel.world_mut().bipeds[0].deaths = 999;
            match round.step(2_000 + n * 33) {
                Step::Wait | Step::Send(_) => {}
                Step::Complete | Step::Abort => panic!("solo warmup ended at step {n}"),
            }
        }
        assert!(round.result.is_none(), "warmup never produces a result");
        assert_eq!(round.phase(), RoundPhase::Warmup);
        assert!(round.can_continue() && round.accepts_jip());
        // Dropping the last human is the only thing that ends it.
        assert!(!round.drop_seat(0));
    }

    #[test]
    fn warmup_pings_run_continuously_but_not_during_the_live_countdown() {
        let Some((bsp, props)) = packs() else { return };
        let mut world = World::new([0.; 3], 0.);
        let mut round = warm(&mut world, &bsp, &props, 2, false, Rules::DUEL, 0);
        let first = round.poll_pings(5_000);
        assert!(matches!(first[0], Some(Packet { body: Body::Ping, .. })));
        assert!(matches!(first[1], Some(Packet { body: Body::Ping, .. })));
        assert!(round.poll_pings(5_500).iter().all(Option::is_none));
        let third = round.poll_pings(6_000);
        assert!(third[0].is_some() && third[1].is_some() && third[2].is_none());
        echo(&mut round, 0, 6_040);
        echo(&mut round, 1, 6_040);
        assert!(round.begin_live(777));
        assert!(round.poll_pings(9_000).iter().all(Option::is_none), "no probes while 3-2-1 runs");
    }

    #[test]
    fn warmup_never_backfills_bots() {
        let Some((bsp, props)) = packs() else { return };
        let mut world = World::new([0.; 3], 0.);
        let mut round = warm(&mut world, &bsp, &props, 2, true, Rules::DUEL, 0);
        assert!(round.drop_seat(1));
        assert_eq!(round.bot_mask(), 0);
        assert_eq!(round.human_count(), 1);
        assert!(round.can_continue(), "one human may keep waiting in warmup");
    }

    #[test]
    fn late_join_open_through_warmup_then_refused_and_queued_during_live_countdown() {
        let Some((bsp, props)) = packs() else { return };
        let rules = Rules::DUEL;
        let mut world = World::new([0.; 3], 0.);
        let mut round = warm(&mut world, &bsp, &props, 2, false, rules, 0);
        let profile = PlayerProfile::DEFAULT;
        assert_eq!(round.join_in_progress(ticket(2, rules), profile, 3_000), Some(2), "3rd joins in warmup");
        assert!(round.accepts_jip() && !round.joins_queued());
        for seat in 0..3 {
            echo(&mut round, seat, 4_000);
        }
        assert!(round.ready_for_live());
        assert!(round.begin_live(4_242));
        assert_eq!(round.phase(), RoundPhase::Live);
        // Post-PhaseReset 3-2-1: refuse the door, queue the loaders.
        assert!(!round.accepts_jip());
        assert!(round.joins_queued());
        assert_eq!(round.join_in_progress(ticket(3, rules), profile, 4_100), None);
        // Run the whole countdown; after it ends Live JIP opens as usual.
        let mut now = 4_100;
        for _ in 0..(COUNTDOWN_TICKS + 4) {
            now += 33;
            if let Step::Send(beacons) = round.step(now) {
                for seat in 0..3 {
                    if let Some(b) = beacons[seat] {
                        assert_eq!(b.start, round.start());
                        if matches!(b.body, Body::ArenaCountdown { .. }) {
                            send(&mut round, seat, b.start, b.tick, Body::Ack, now);
                        }
                    }
                }
            }
            assert_eq!(round.accepts_jip(), !round.joins_queued() && round.elapsed > COUNTDOWN_TICKS);
        }
        assert!(round.elapsed > COUNTDOWN_TICKS && !round.joins_queued());
        assert!(round.accepts_jip(), "Live JIP reopens when the countdown ends");
        assert_eq!(round.human_count(), 3, "nobody was dropped by the reset");
    }

    #[test]
    fn begin_live_requires_two_humans_pings_and_balanced_teams() {
        let Some((bsp, props)) = packs() else { return };
        let mut world = World::new([0.; 3], 0.);
        let mut solo = warm(&mut world, &bsp, &props, 1, false, Rules::DUEL, 0);
        echo(&mut solo, 0, 3_000);
        assert!(!solo.ready_for_live() && !solo.begin_live(9));
        assert_eq!(solo.phase(), RoundPhase::Warmup);
        assert_eq!(solo.epoch(), 0);
        drop(solo);

        let mut world = World::new([0.; 3], 0.);
        let mut quiet = warm(&mut world, &bsp, &props, 2, false, Rules::DUEL, 0);
        echo(&mut quiet, 0, 3_000);
        assert!(!quiet.begin_live(9), "seat 1 has not echoed a ping yet");
        echo(&mut quiet, 1, 3_010);
        assert!(quiet.begin_live(9));
        drop(quiet);

        let team = Rules { mode: MpMode::TeamSlayer, ..Rules::DUEL };
        let mut world = World::new([0.; 3], 0.);
        // Both humans on the same team (team_mask 0): not balanced.
        let mut lopsided = warm(&mut world, &bsp, &props, 2, false, team, 0);
        echo(&mut lopsided, 0, 3_000);
        echo(&mut lopsided, 1, 3_000);
        assert!(!lopsided.humans_balanced() && !lopsided.begin_live(9));
        drop(lopsided);
        let mut world = World::new([0.; 3], 0.);
        let mut even = warm(&mut world, &bsp, &props, 2, false, team, 0b10);
        echo(&mut even, 0, 3_000);
        echo(&mut even, 1, 3_000);
        assert!(even.humans_balanced() && even.begin_live(9));
    }

    #[test]
    fn phase_reset_transition_rotates_start_resends_until_acked_then_runs_the_countdown() {
        let Some((bsp, props)) = packs() else { return };
        let rules = Rules::DUEL;
        let mut world = World::new([0.; 3], 0.);
        let mut round = warm(&mut world, &bsp, &props, 2, false, rules, 0);
        for _ in 0..10 {
            round.step(1_000);
        }
        echo(&mut round, 0, 2_000);
        echo(&mut round, 1, 2_000);
        let old_start = round.start();
        let warm_tick = round.duel.world().tick_count;
        assert!(round.begin_live(555_555));
        assert_eq!((round.phase(), round.epoch()), (RoundPhase::Live, 1));
        assert_ne!(round.start(), old_start, "new start nonce re-arms the countdown");
        assert!(round.result.is_none());

        // First send is immediate, rides the OLD start, and decodes for the client.
        let first = round.phase_reset_packets();
        for seat in 0..2 {
            let pkt = first[seat].expect("PhaseReset to every human seat");
            assert_eq!(pkt.start, old_start);
            assert_eq!(pkt.body, Body::PhaseReset { epoch: 1, live_start_tick: warm_tick });
            let mut buf = [0; MAX_BYTES];
            let bytes = pkt.encode(round.tickets[seat].unwrap(), &mut buf).unwrap();
            let client = as_client(round.tickets[seat].unwrap());
            assert_eq!(Packet::decode(client, bytes), Some(pkt));
        }
        assert!(round.phase_reset_packets().iter().all(Option::is_none), "resend waits one beacon interval");

        // The sim is held for two ticks so PhaseReset leaves before the first beacon.
        assert!(matches!(round.step(3_000), Step::Wait));
        assert!(matches!(round.step(3_033), Step::Wait));
        let Step::Send(beacons) = round.step(3_066) else { panic!("first live beacon") };
        let beacon = beacons[0].unwrap();
        assert_eq!(beacon.start, round.start());
        assert!(matches!(beacon.body, Body::ArenaCountdown { player_count: 2, .. }));

        // Resend on BEACON_INTERVAL for both unacked seats...
        for _ in 0..BEACON_INTERVAL {
            round.step(3_100);
        }
        let again = round.phase_reset_packets();
        assert!(again[0].is_some() && again[1].is_some());
        // ...then seat 0 acks with any packet under the new start and is left alone.
        let start = round.start();
        assert!(send(&mut round, 0, start, beacon.tick, Body::Ack, 3_150).is_some());
        for _ in 0..BEACON_INTERVAL {
            round.step(3_200);
        }
        let partial = round.phase_reset_packets();
        assert!(partial[0].is_none() && partial[1].is_some());
        // A seat that still talks under the OLD start never acks.
        assert!(send(&mut round, 1, old_start, 0, Body::Ack, 3_250).is_none());
        for _ in 0..BEACON_INTERVAL {
            round.step(3_300);
        }
        assert!(round.phase_reset_packets()[1].is_some());
        assert!(send(&mut round, 1, start, beacon.tick, Body::Ack, 3_350).is_some());
        for _ in 0..BEACON_INTERVAL {
            round.step(3_400);
        }
        assert!(round.phase_reset_packets().iter().all(Option::is_none), "fully acked: stop");
    }

    #[test]
    fn phase_reset_resends_stop_after_about_one_second_even_unacked() {
        let Some((bsp, props)) = packs() else { return };
        let mut world = World::new([0.; 3], 0.);
        let mut round = warm(&mut world, &bsp, &props, 2, false, Rules::DUEL, 0);
        echo(&mut round, 0, 2_000);
        echo(&mut round, 1, 2_000);
        assert!(round.begin_live(31));
        let mut sends = 0;
        for tick in 0..120u32 {
            if round.phase_reset_packets()[0].is_some() {
                sends += 1;
            }
            round.step(3_000 + tick * 33);
        }
        assert_eq!(sends, PHASE_RESET_SENDS as usize);
    }

    #[test]
    fn chat_send_is_queued_per_seat_and_fans_out_as_body_chat() {
        let Some((bsp, props)) = packs() else { return };
        let mut world = World::new([0.; 3], 0.);
        let mut round = warm(&mut world, &bsp, &props, 2, false, Rules::DUEL, 0);
        let chat = ChatText::from_str("gg warmup").unwrap();
        let start = round.start();
        assert!(send(&mut round, 1, start, 0, Body::ChatSend(chat), 2_000).is_none());
        let queued = round.take_chat();
        assert_eq!(queued[1], Some(chat));
        assert!(queued[0].is_none());
        assert!(round.take_chat().iter().all(Option::is_none), "drained once");

        let msg = LobbyChat::from_profile(7, PlayerProfile::from_bytes(b"P2", 1), chat);
        let out = round.chat_packets(msg);
        for seat in 0..2 {
            let pkt = out[seat].unwrap();
            assert_eq!(pkt.body, Body::Chat(msg));
            let mut buf = [0; MAX_BYTES];
            let bytes = pkt.encode(round.tickets[seat].unwrap(), &mut buf).unwrap();
            let client = as_client(round.tickets[seat].unwrap());
            assert_eq!(Packet::decode(client, bytes), Some(pkt));
        }
        assert!(out[2].is_none());
    }

    #[test]
    fn chat_is_ignored_during_the_live_countdown() {
        let Some((bsp, props)) = packs() else { return };
        let mut world = World::new([0.; 3], 0.);
        let mut round = warm(&mut world, &bsp, &props, 2, false, Rules::DUEL, 0);
        echo(&mut round, 0, 2_000);
        echo(&mut round, 1, 2_000);
        assert!(round.begin_live(99));
        let chat = ChatText::from_str("hi").unwrap();
        let start = round.start();
        send(&mut round, 0, start, 0, Body::ChatSend(chat), 2_100);
        assert!(round.take_chat().iter().all(Option::is_none));
    }

    #[test]
    fn seed_bots_balance_solo_team_warmup_and_swap_out_on_jip() {
        let Some((bsp, props)) = packs() else { return };
        let mut world = World::new([0.; 3], 0.);
        let mut rules = Rules::DUEL;
        rules.mode = MpMode::TeamSlayer;
        rules.score_limit = 25;
        let mut round = warm(&mut world, &bsp, &props, 1, true, rules, 0);
        let mut profiles = [PlayerProfile::DEFAULT; MAX_PLAYERS];
        assert_eq!(round.human_count(), 1);
        assert_eq!(round.bot_mask(), 0);

        let added = round.seed_bots_to(4, &mut profiles);
        assert_eq!(added, 3, "solo player + 3 seed bots = 2v2");
        assert_eq!(round.human_count(), 1);
        assert_eq!(round.bot_mask().count_ones(), 3);
        assert_eq!(round.active_count(), 4);
        for s in 0..4 {
            if (round.bot_mask() & (1 << s)) != 0 {
                assert_eq!(profiles[s].service_tag_str(), "BOT");
            }
        }
        // Check 2v2 team balance (2 Red, 2 Blue).
        let red = (0..round.player_count)
            .filter(|&s| (round.active_mask & (1 << s)) != 0 && (round.team_mask & (1 << s)) == 0)
            .count();
        assert_eq!(red, 2);

        // Humans #2, #3, #4 join and replace bots 1-for-1 down to 0 bots.
        for seq in 2..=4u8 {
            let t = ticket(seq as u32 + 10, rules);
            let p = PlayerProfile::from_bytes(b"HUMAN", seq);
            let seat = round.join_in_progress(t, p, 2_000 + seq as u32 * 50).expect("JIP replaces bot");
            assert_eq!(round.bot_mask() & (1 << seat), 0);
            assert_eq!(round.human_count(), seq as usize);
            assert_eq!(round.active_count(), 4);
        }
        assert_eq!(round.bot_mask(), 0, "all 3 bots replaced by humans");
    }
}
