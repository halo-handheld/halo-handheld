//! Exercise the portable transport and both real staged loaders together.
//! Only this test double has addressable queues and a packet loss schedule.
use super::{card, loading_pair_at, with_installed_maps, Lobby, Map, FILES};
use halo_net::{
    lobby::{LoadFailure, Seat},
    play::{Body, Driver, Packet},
    transport::{Fault, Link, Peer, Received, Transport, RECEIVE_CAP},
};
use halo_sim::{World, multiplayer::{DuelLoad, Movement, NetworkDuel, PlayPhase}};
use pack_format::slayer::MapCheck;
use std::{cell::RefCell, collections::VecDeque};

type Queue = RefCell<VecDeque<(u8, Vec<u8>)>>;

struct Cable<'a> {
    address: u8,
    rx: &'a Queue,
    tx: &'a Queue,
}

impl Transport for Cable<'_> {
    type Address = u8;
    type Error = Fault;

    fn validate(&self, dst: Option<u8>) -> Result<(), Fault> {
        if dst.is_some_and(|a| a != 3 - self.address) { return Err(Fault::InvalidPeer); }
        Ok(())
    }
    fn maintain(&mut self, _: u32) -> Result<(), Fault> { Ok(()) }
    fn receive<'a>(&mut self, buf: &'a mut [u8; RECEIVE_CAP]) -> Result<Received<'a, u8>, Fault> {
        let Some((a, data)) = self.rx.borrow_mut().pop_front() else { return Ok(Received::Idle) };
        buf[..data.len()].copy_from_slice(&data);
        Ok(Received::Datagram(a, &buf[..data.len()]))
    }
    fn send(&mut self, dst: u8, data: &[u8]) -> Result<(), Fault> {
        self.validate(Some(dst))?;
        self.tx.borrow_mut().push_back((self.address, data.to_vec()));
        Ok(())
    }
}

fn load<'a>(room: &mut Lobby, world: &'a mut World, files: [&'a [u8]; 3], now: u32) -> NetworkDuel<'a> {
    let steps: usize = files.iter().map(|f| f.len().div_ceil(MapCheck::CHUNK)).sum();
    let [bsp, shared, props] = files;
    let mut job = DuelLoad::new(room.take_load().unwrap(), bsp, shared, props);
    for _ in 1..steps { assert!(job.step(room, world, now).unwrap().is_none()); }
    job.step(room, world, now).unwrap().unwrap().into_network()
}

fn run(map: Map, code: &str, a: u8, wrong_sender: bool) {
    let b = 3 - a;
    let offset = u32::MAX - 2450;
    let clock = |t| offset.wrapping_add(t);
    let (host, mut h, guest, mut g) = loading_pair_at(map, a, b, offset);
    let (hx, gx) = (Queue::default(), Queue::default());
    let mut host = Link::new(Cable { address: a, rx: &hx, tx: &gx }, Peer::Host(host)).unwrap();
    let mut guest = Link::new(Cable { address: b, rx: &gx, tx: &hx }, Peer::Guest(guest)).unwrap();
    let mut wh = World::new([0.; 3], 0.);
    let mut wg = World::new([0.; 3], 0.);
    card(|c| {
        let files = FILES.map(|name| &c.files[&format!("{code}/{name}")][..]);
        let mut server = load(&mut h, &mut wh, files, 20);
        let mut replica = load(&mut g, &mut wg, files, clock(20));
        let inputs = [Movement { forward: 80, yaw: 16, ..Movement::default() },
                      Movement { right: -66, pitch: 6, ..Movement::default() }];
        let mut beacon = None;
        let mut delayed = None;
        let mut updates = 0;
        let mut recovered = 0;
        let mut predicted = false;
        let mut interpolated = false;
        for frame in 0..230 {
            let now = 30 + frame * 1000 / 30;
            let guest_now = clock(now);
            let old = replica.world().tick_count;
            let previous_yaw = replica.world().bipeds[0].yaw;
            host.tick_game(&mut h, now, &mut server, inputs[(a-1) as usize]).unwrap();
            let tick = server.world().tick_count;
            if matches!(server.phase(), PlayPhase::Countdown { .. }) {
                assert!(h.load_status().unwrap().confirmed);
                beacon.get_or_insert(now);
            }
            if server.phase() == PlayPhase::Playing {
                assert!(now - beacon.unwrap() >= 3000);
                if tick >= 5 { assert_eq!(server.last_accepted(), Some(tick-1)); }
            } else { assert_eq!(tick, 0); }
            // Lose the first snapshot. Delay tick 12 until after tick 14,
            // then deliver an exact duplicate of the newer frame as well.
            gx.borrow_mut().retain(|(src, bytes)| {
                let Some(p) = Packet::decode(replica.ticket(), bytes) else { return true };
                if let Body::Snapshot { .. } = p.body {
                    if p.tick == 0 { return false; }
                    if p.tick == 12 { delayed = Some((*src, bytes.clone())); return false; }
                }
                true
            });
            if tick == 14 {
                let mut tx = gx.borrow_mut();
                let copy = tx.back().unwrap().clone();
                tx.push_back(delayed.take().unwrap());
                tx.push_back(copy);
            }
            guest.tick_game(&mut g, guest_now, &mut replica, inputs[(b-1) as usize]).unwrap();
            hx.borrow_mut().retain_mut(|(src, bytes)| {
                let Some(p) = Packet::decode(server.ticket(), bytes) else { return true };
                match p.body {
                    Body::Ack if wrong_sender => *src = 99,
                    Body::Input { .. } if (12..=13).contains(&p.tick) => { recovered += 1; return false; }
                    _ => {}
                }
                true
            });
            if tick < 2 { assert_ne!(replica.phase(), PlayPhase::Playing); }
            let current = replica.world().tick_count;
            if current != old {
                assert_eq!(current, tick);
                assert_eq!(server.world().world_state_hash(), replica.world().world_state_hash());
                assert_eq!(server.last_accepted(), replica.last_accepted());
                updates += 1;
                let hash = replica.world().world_state_hash();
                let local = replica.presentation(Seat::Guest, guest_now);
                predicted |= local.position != replica.world().bipeds[1].pos;
                let remote = replica.presentation(Seat::Host, guest_now.wrapping_add(33));
                let yaw = replica.world().bipeds[0].yaw;
                interpolated |= remote.yaw > previous_yaw && remote.yaw < yaw;
                assert_eq!(hash, replica.world().world_state_hash());
            }
        }
        if wrong_sender {
            assert_eq!(server.phase(), PlayPhase::Aborted);
            assert_eq!(h.load_failure(), Some(LoadFailure::Timeout));
            assert!(!h.loading() && !g.loading());
            for room in [&h, &g] {
                assert!(!room.is_ready(Seat::Host) && !room.is_ready(Seat::Guest));
            }
            assert_eq!(updates, 0);
        } else {
            assert_eq!(recovered, 2);
            assert!(updates >= 45 && predicted);
            if a == 1 { assert!(interpolated); }
            assert_eq!(server.world().wall_crossings, 0);
            assert_eq!(replica.phase(), PlayPhase::Playing);
            let tick = server.world().tick_count;
            h.cancel_load(h.revision());
            for now in (7800..8500).step_by(33) {
                host.tick_game(&mut h, now, &mut server, Movement::default()).unwrap();
                guest.tick_game(&mut g, clock(now), &mut replica, Movement::default()).unwrap();
            }
            assert_eq!(server.world().tick_count, tick);
            assert!(!h.loading() && !g.loading());
        }
    });
}

#[test]
fn mp08c_installed_pair_survives_loss_reordering_and_swapped_devices() {
    with_installed_maps(|map, code| {
        for host in [1, 2] { run(map, code, host, false); }
    });
}

#[test]
fn mp08c_wrong_sender_ack_cancels_both_loaders_without_moving() {
    with_installed_maps(|map, code| run(map, code, 1, true));
}
