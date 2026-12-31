//! Device-side cancellable multiplayer duel loader and live session state.
//!
//! Reads `bsp0.hpak`, `shared.hpak`, and `props.hpak` incrementally into the
//! fixed boot slabs while keeping the 30 Hz lobby frame and ad hoc link alive.
//! Dropping `StagedLoader` or `DuelSession` immediately closes any open file
//! handle and releases the exclusive `&mut World` borrow before any subsequent
//! map load touches the fixed slabs.

use crate::models::{DuelRenderOverrides, RemoteRenderPose};
use core::ffi::c_void;
use halo_net::lobby::{LoadFailure, LoadTicket, Lobby, Seat};
use halo_sim::controls::{BindingTable, ControlsConfig};
use halo_sim::multiplayer::{DuelLoad, Movement, NetworkDuel, PlayPhase, PreparedDuel};
use halo_sim::{Biped, World};
use pack_format::campaign::mission_by_id;
use pack_format::{slayer, InputTick};
use psp::sys::{self, IoOpenFlags, IoWhence, SceUid};

const READ_CHUNK: usize = 64 * 1024;
const MAX_READ_PER_FRAME: usize = 512 * 1024;
const MAX_HASH_STEPS_PER_FRAME: usize = 16;

enum LoadPhase {
    Reading {
        file_idx: usize,
        fd: SceUid,
        offset: usize,
        size: usize,
        lengths: [usize; 3],
    },
    Checking {
        job: DuelLoad<'static>,
        lengths: [usize; 3],
    },
}

pub enum LoaderStep {
    Pending,
    Ready {
        prepared: PreparedDuel<'static>,
        bsp_len: usize,
        shared_len: usize,
        prop_len: usize,
    },
    Aborted,
}

pub struct StagedLoader {
    ticket: LoadTicket,
    bsp_ptr: *mut u8,
    bsp_cap: usize,
    shared_ptr: *mut u8,
    shared_cap: usize,
    prop_ptr: *mut u8,
    prop_cap: usize,
    phase: LoadPhase,
}

impl Drop for StagedLoader {
    fn drop(&mut self) {
        if let LoadPhase::Reading { fd, .. } = self.phase {
            if fd.0 >= 0 {
                unsafe {
                    sys::sceIoClose(fd);
                }
            }
        }
    }
}

impl StagedLoader {
    pub fn new(
        ticket: LoadTicket,
        bsp_slab: &mut [u8],
        shared_slab: &mut [u8],
        prop_slab: &mut [u8],
    ) -> Self {
        Self {
            ticket,
            bsp_ptr: bsp_slab.as_mut_ptr(),
            bsp_cap: bsp_slab.len(),
            shared_ptr: shared_slab.as_mut_ptr(),
            shared_cap: shared_slab.len(),
            prop_ptr: prop_slab.as_mut_ptr(),
            prop_cap: prop_slab.len(),
            phase: LoadPhase::Reading {
                file_idx: 0,
                fd: SceUid(-1),
                offset: 0,
                size: 0,
                lengths: [0; 3],
            },
        }
    }

    pub fn ticket(&self) -> LoadTicket {
        self.ticket
    }

    /// Perform bounded I/O or verification work for one 30 Hz menu frame.
    ///
    /// # Safety
    /// The three boot-time slabs and `world` must remain exclusively reserved
    /// for this loader and any resulting `PreparedDuel` until dropped.
    pub unsafe fn step(
        &mut self,
        room: &mut Lobby,
        world: &'static mut World,
        now_ms: u32,
    ) -> LoaderStep {
        if !room.load_pending(self.ticket, now_ms) {
            return LoaderStep::Aborted;
        }

        let slabs = [
            (self.bsp_ptr, self.bsp_cap),
            (self.shared_ptr, self.shared_cap),
            (self.prop_ptr, self.prop_cap),
        ];

        match &mut self.phase {
            LoadPhase::Reading { file_idx, fd, offset, size, lengths } => {
                let code = mission_by_id(self.ticket.rules.map as u8).code;
                let mut budget = MAX_READ_PER_FRAME;
                while budget > 0 && *file_idx < slayer::FILES.len() {
                    let (slab_ptr, slab_cap) = slabs[*file_idx];
                    if fd.0 < 0 {
                        let mut pbuf = [0u8; 256];
                        let path = crate::build_mission_path(code, slayer::FILES[*file_idx], &mut pbuf);
                        let opened = sys::sceIoOpen(path.as_ptr(), IoOpenFlags::RD_ONLY, 0);
                        if opened.0 < 0 {
                            room.finish_load(self.ticket, Err(LoadFailure::Read), now_ms);
                            return LoaderStep::Aborted;
                        }
                        let sz = sys::sceIoLseek(opened, 0, IoWhence::End);
                        if sz <= 0
                            || (sz as usize) > slab_cap
                            || sys::sceIoLseek(opened, 0, IoWhence::Set) != 0
                        {
                            sys::sceIoClose(opened);
                            room.finish_load(self.ticket, Err(LoadFailure::Read), now_ms);
                            return LoaderStep::Aborted;
                        }
                        *fd = opened;
                        *offset = 0;
                        *size = sz as usize;
                    }

                    let remain = size.saturating_sub(*offset);
                    let want = remain.min(READ_CHUNK).min(budget);
                    let n = sys::sceIoRead(*fd, slab_ptr.add(*offset) as *mut c_void, want as u32);
                    if n <= 0 || (n as usize) > want {
                        sys::sceIoClose(*fd);
                        *fd = SceUid(-1);
                        room.finish_load(self.ticket, Err(LoadFailure::Read), now_ms);
                        return LoaderStep::Aborted;
                    }
                    *offset += n as usize;
                    budget = budget.saturating_sub(n as usize);

                    if *offset >= *size {
                        sys::sceIoClose(*fd);
                        *fd = SceUid(-1);
                        lengths[*file_idx] = *size;
                        *file_idx += 1;
                        *offset = 0;
                        *size = 0;
                    }
                }

                if *file_idx >= slayer::FILES.len() {
                    let lens = *lengths;
                    let bsp = core::slice::from_raw_parts(self.bsp_ptr, lens[0]);
                    let shared = core::slice::from_raw_parts(self.shared_ptr, lens[1]);
                    let props = core::slice::from_raw_parts(self.prop_ptr, lens[2]);
                    let job = DuelLoad::new(self.ticket, bsp, shared, props);
                    self.phase = LoadPhase::Checking { job, lengths: lens };
                }
                LoaderStep::Pending
            }
            LoadPhase::Checking { job, lengths } => {
                let lens = *lengths;
                for _ in 0..MAX_HASH_STEPS_PER_FRAME {
                    match job.step(room, world, now_ms) {
                        Ok(None) => {}
                        Ok(Some(prepared)) => {
                            return LoaderStep::Ready {
                                prepared,
                                bsp_len: lens[0],
                                shared_len: lens[1],
                                prop_len: lens[2],
                            };
                        }
                        Err(_) => return LoaderStep::Aborted,
                    }
                }
                LoaderStep::Pending
            }
        }
    }
}

pub enum DuelSession {
    Idle,
    Loading(StagedLoader),
    WaitingConfirm {
        duel: NetworkDuel<'static>,
        ticket: LoadTicket,
    },
    Playing {
        duel: NetworkDuel<'static>,
        ticket: LoadTicket,
        controls: BindingTable,
    },
}

impl DuelSession {
    pub fn is_idle(&self) -> bool {
        matches!(self, Self::Idle)
    }

    pub fn is_playing(&self) -> bool {
        matches!(self, Self::Playing { .. })
    }

    pub fn active_ticket(&self) -> Option<LoadTicket> {
        match self {
            Self::Idle => None,
            Self::Loading(l) => Some(l.ticket()),
            Self::WaitingConfirm { ticket, .. } | Self::Playing { ticket, .. } => Some(*ticket),
        }
    }

    pub fn playing_world(&self) -> Option<&World> {
        match self {
            Self::Playing { duel, .. } => Some(duel.world()),
            _ => None,
        }
    }

    pub fn sync_controls(&mut self, cfg: &ControlsConfig) {
        if let Self::Playing { controls, .. } = self {
            controls.bindings = cfg.table.bindings;
            controls.crouch_toggle = cfg.table.crouch_toggle;
        }
    }

    /// Translate raw PSP input using local bindings, look sensitivity, optical scope zoom,
    /// and invert-Y into portable 6-byte `Movement` without clipping high sensitivities.
    pub fn sample_movement(
        controls: &mut BindingTable,
        cfg: &ControlsConfig,
        pad: InputTick,
        duel: &mut NetworkDuel<'_>,
    ) -> Movement {
        let mut cv = controls.update(pad);
        if cfg.invert_y {
            cv.look_pitch = -cv.look_pitch;
        }
        // Client-local helmet flashlight toggle in online Flood Firefight (`ff_spark`) — zero wire cost!
        if cv.flashlight
            && duel.world().script_vm.mission_id == pack_format::campaign::FIREFIGHT_SPARK_MISSION_ID
        {
            duel.toggle_local_flashlight(true);
        }
        duel.update_local_zoom(cv.scope_zoom, cv.melee, cv.reload, cv.change_weapon);
        if duel.scales_zoom_in_movement() {
            let zscale = match duel.local_zoom_level() {
                2 => 0.011 / 0.068,
                1 => 0.030 / 0.068,
                _ => 1.0,
            };
            if zscale < 1.0 {
                cv.look_yaw *= zscale;
                cv.look_pitch *= zscale;
            }
        }
        let mut m = Movement::from(cv);
        m.sensitivity = cfg.sensitivity.clamp(1, 10);
        m
    }

    /// Build render-only presentation poses on the guest/dedicated replica without mutating `World`.
    pub fn render_view(duel: &NetworkDuel<'_>, seat: Seat, now_ms: u32) -> (Biped, Option<DuelRenderOverrides>) {
        let mut local_player = *duel.world().player();
        if seat == Seat::Host || duel.phase() != PlayPhase::Playing {
            return (local_player, None);
        }
        let local_seat = duel.local_seat();
        let lp = duel.presentation_seat(local_seat, now_ms);
        if lp.respawn.is_none() {
            local_player.pos = lp.position;
            local_player.vel = lp.velocity;
            local_player.yaw = lp.yaw;
            local_player.pitch = lp.pitch;
            local_player.on_ground = lp.grounded;
            local_player.on_ladder = lp.ladder;
            local_player.crouching = lp.crouching;
        }
        let mut remotes = [None; halo_net::play::MAX_PLAYERS];
        let count = duel.player_count().min(halo_net::play::MAX_PLAYERS);
        let mask = duel.active_mask();
        for s in 0..count {
            if s == local_seat || (mask & (1 << s)) == 0 {
                continue;
            }
            let rp = duel.presentation_seat(s, now_ms);
            remotes[s] = Some(RemoteRenderPose {
                pos: rp.position,
                yaw: rp.yaw,
                pitch: rp.pitch,
                crouching: rp.crouching,
            });
        }
        let mut proj_pos = [None; 28];
        for (i, slot) in proj_pos.iter_mut().enumerate() {
            if let Some(p) = duel.presentation_projectile(i, now_ms) {
                *slot = Some(p.pos);
            }
        }
        let mut vehicles = [None; halo_net::play::vehicles::ARENA_VEHICLES];
        for (vi, slot) in vehicles.iter_mut().enumerate() {
            *slot = duel.presentation_vehicle(vi, now_ms);
        }
        let overrides = DuelRenderOverrides { remotes, proj_pos, vehicles };
        (local_player, Some(overrides))
    }
}
