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
            // Lose the slot change and shot in sample 12, then its first retry.
            let guest_input = Movement {
                change_weapon: tick == 10, fire: tick == 10, reload: tick == 20,
                ..inputs[(b-1) as usize]
            };
            guest.tick_game(&mut g, guest_now, &mut replica, guest_input).unwrap();
            hx.borrow_mut().retain_mut(|(src, bytes)| {
                let Some(p) = Packet::decode(server.ticket(), bytes) else { return true };
                match p.body {
                    Body::Ack if wrong_sender => *src = 99,
                    Body::Input { samples, .. } if (12..=13).contains(&p.tick) => {
                        let sample = samples[(p.tick - 12) as usize];
                        assert!(sample.change_weapon && sample.fire);
                        recovered += 1;
                        return false;
                    }
                    _ => {}
                }
                true
            });
            if tick < 2 { assert_ne!(replica.phase(), PlayPhase::Playing); }
            let current = replica.world().tick_count;
            if current != old {
                assert_eq!(current, tick);
                assert_eq!(replica.world().bipeds[1].active_weapon, (tick > 12) as u8);
                assert_eq!(replica.world().bipeds[0].active_weapon, 0);
                let remote = replica.presentation(Seat::Guest, guest_now);
                assert_eq!(remote.shots.fired, (tick > 12) as u16);
                assert_eq!(remote.reload_timer, server.world().bipeds[1].reload_timer);
                if tick == 14 { assert_eq!(remote.inventory.slots[1].magazine, 11); }
                if tick == 24 { assert!(remote.reload_timer > 0); }
                if tick == 100 { assert_eq!(remote.inventory.slots[1].magazine, 12); }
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

#[test]
fn mp08d_battle_creek_paired_replay() {
    paired_replay(false);
}

#[test]
fn mp08d_battle_creek_ranged_replay() {
    paired_replay(true);
}

fn paired_replay(ranged: bool) {
    use halo_sim::collision::{CollisionWorld, check_wall_segment};
    use std::io::Write;
    with_installed_maps(|map, code| {
        if map != Map::BattleCreek { return; }
        let (host, mut h, guest, mut g) = loading_pair_at(map, 1, 2, 0);
        let (hx, gx) = (Queue::default(), Queue::default());
        let mut host = Link::new(Cable { address: 1, rx: &hx, tx: &gx }, Peer::Host(host)).unwrap();
        let mut guest = Link::new(Cable { address: 2, rx: &gx, tx: &hx }, Peer::Guest(guest)).unwrap();
        let mut wh = World::new([0.; 3], 0.);
        let mut wg = World::new([0.; 3], 0.);
        let mut log = std::env::var_os(if ranged { "HALO_RANGED_TRACE" } else { "HALO_DUEL_TRACE" })
            .map(|p| std::io::BufWriter::new(std::fs::File::create_new(p).unwrap()));
        card(|c| {
            let files = FILES.map(|name| &c.files[&format!("{code}/{name}")][..]);
            let mut server = load(&mut h, &mut wh, files, 20);
            let mut replica = load(&mut g, &mut wg, files, 20);
            let (base, _) = pack_format::slayer::split(map as u8, files[0]).unwrap();
            let hdr = pack_format::validate_bsp(base).unwrap();
            let (_, nav, _) = pack_format::pack_pathfinding(base, hdr).unwrap();
            let (ch, cells, tris) = pack_format::pack_collision(base, hdr).unwrap();
            let col = CollisionWorld::from_pack(ch, cells, tris).with_props(files[2], 1);
            let mut cache = [-1; 2];
            let mut scores = [0; 2];
            let mut totals = [(0, 0); 2];
            let mut feedback = [false; 2];
            let mut impacts = [Vec::new(), Vec::new()];
            let mut respawned = false;
            for frame in 0..700 {
                let now = 30 + frame * 1000 / 30;
                let tick = server.world().tick_count;
                // Generate two local pad recordings. Only normalized control samples
                // cross the cable. Neither seat writes positions, damage or scores.
                let [left, right] = [0, 1].map(|i| {
                    let view = if i == 0 { server.world() } else { replica.world() };
                    let me = &view.bipeds[i];
                    let them = &view.bipeds[1-i];
                    if me.health <= 0. || them.health <= 0. { return Movement::default(); }
                    let visible = check_wall_segment(me.eye_pos(), them.eye_pos(), col).is_none();
                    // Cross the courtyard before converging. These are stick
                    // targets, never spawn coordinates or corrections.
                    let approach = tick < 133;
                    let target = if approach {
                        match (i, tick) {
                            (0, 0..=68) => [5.7, 20.65, 0.],
                            (0, 69..=103) => [7.55, 20.28, 0.],
                            (0, _) => [7.5, 18.7, 0.],
                            (_, 0..=54) => [9.25, 14.2, 0.],
                            (_, 55..=100) => [7.6, 16.4, 0.],
                            _ => [7.53, 17.25, 0.],
                        }
                    } else if visible { them.pos } else {
                        halo_sim::ai::compute_nav_waypoint_with_doors_col(
                            me.pos, them.pos, nav, &[], &mut cache[i], col)
                    };
                    let dx = target[0] - me.pos[0];
                    let dy = target[1] - me.pos[1];
                    let distance = dx.hypot(dy);
                    let delta = dy.atan2(dx) - me.yaw;
                    let turn = delta.sin().atan2(delta.cos());
                    let close = distance < if approach { 0.21 } else { 1.65 };
                    Movement {
                        yaw: (turn * 850.).clamp(-110., 110.) as i8,
                        forward: if turn.abs() > 1.05 || close { 0 } else { 112 },
                        right: if close && !approach { if i == 0 { 42 } else { -28 } } else { 0 },
                        change_weapon: matches!((i, tick), (0, 34 | 102) | (1, 94)),
                        jump: tick == 44 || (!visible && !approach && tick % 65 == 48),
                        fire: ranged && !approach && visible && turn.abs() < 0.25,
                        melee: !ranged && !approach && visible && close && turn.abs() < 0.7
                            && tick % (21 + 7 * i as u32) == 0,
                        ..Movement::default()
                    }
                });
                host.tick_game(&mut h, now, &mut server, left).unwrap();
                guest.tick_game(&mut g, now, &mut replica, right).unwrap();
                let w = server.world();
                if !matches!(server.phase(), PlayPhase::Playing | PlayPhase::Results) { continue; }
                feedback[0] |= w.last_shot_hit;
                feedback[1] |= replica.world().last_shot_hit;
                if ranged {
                    for (buffer, world) in impacts.iter_mut().zip([w, replica.world()]) {
                        for e in world.audio_queue.slice() {
                            if matches!(e.sound_id, pack_format::SoundId::BulletImpact | pack_format::SoundId::PlasmaRifleHit) {
                                assert!(!e.is_2d && !e.is_stop);
                                buffer.push((e.sound_id, e.pos, e.volume));
                            }
                        }
                    }
                }
                if w.tick_count == replica.world().tick_count {
                    // The guest may deliver two ticks together. By each accepted
                    // snapshot the ordered sound types, positions and gains match.
                    assert_eq!(impacts[0], impacts[1], "tick {}", w.tick_count);
                    assert_eq!(w.decal_cursor, replica.world().decal_cursor);
                    assert_eq!(w.world_state_hash(), replica.world().world_state_hash());
                    for i in 0..2 {
                        let (a, b) = (&w.bipeds[i], &replica.world().bipeds[i]);
                        let seat = [Seat::Host, Seat::Guest][i];
                        let shots = server.presentation(seat, now).shots;
                        assert_eq!(shots, replica.presentation(seat, now).shots);
                        totals[i] = (shots.fired, shots.hits);
                        assert_eq!((a.fire_cooldown, a.fire_anim_ticks, a.hit_flash_ticks, a.shield_depleted_ticks),
                                   (b.fire_cooldown, b.fire_anim_ticks, b.hit_flash_ticks, b.shield_depleted_ticks));
                        respawned |= a.deaths > 0 && a.health > 0.;
                        assert_eq!((a.anim_clip, a.anim_phase), (b.anim_clip, b.anim_phase));
                        assert_eq!(a.active_weapon, b.active_weapon);
                        for (x, y) in a.weapons.iter().zip(b.weapons) {
                            assert_eq!((x.kind, x.mag_ammo, x.reserve_ammo), (y.kind, y.mag_ammo, y.reserve_ammo));
                        }
                        assert_eq!((a.kills, a.deaths, a.melee_cooldown), (b.kills, b.deaths, b.melee_cooldown));
                    }
                    assert_eq!(w.bipeds[1].kills, replica.world().mp_kills);
                    assert_eq!(w.bipeds[1].deaths, replica.world().mp_deaths);
                }
                scores = [w.bipeds[0].kills, w.bipeds[1].kills];
                if let Some(out) = log.as_mut() {
                    write!(out, "{},{}", w.tick_count, replica.world().tick_count).unwrap();
                    for p in &w.bipeds[..2] {
                        write!(out, ",{},{},{},{},{},{},{},{},{},{},{},{},{}",
                            p.pos[0],p.pos[1],p.pos[2],p.yaw,p.pitch,p.anim_clip,p.anim_phase,
                            p.health,p.shield,p.kills,p.deaths,p.melee_cooldown,p.death_ticks).unwrap();
                    }
                    // Preserve the 28 pose columns. Resolve the two new item IDs
                    // through the local prop pack when rendering this recording.
                    for p in &w.bipeds[..2] {
                        write!(out, ",{},{}", p.active_weapon, p.weapons[p.active_weapon as usize].kind as u8).unwrap();
                    }
                    if ranged {
                        for seat in [Seat::Host, Seat::Guest] {
                            let action = server.presentation(seat, now);
                            write!(out, ",{},{},{}", action.shots.fired, action.shots.hits, action.fire_anim_ticks).unwrap();
                        }
                    }
                    for event in w.audio_queue.slice() {
                        if !event.is_stop {
                            write!(out, ",{}:{}", event.sound_id as u16, event.volume).unwrap();
                        }
                    }
                    writeln!(out).unwrap();
                }
                if server.phase() == PlayPhase::Results { break; }
            }
            if ranged {
                assert!(totals.iter().all(|&(shots, hits)| shots >= hits && hits > 0), "{totals:?}");
                assert_eq!(feedback, [true, true]);
                assert!(!impacts[1].is_empty());
                assert!(respawned);
            }
            assert_eq!(server.world().wall_crossings, 0);
            assert!(scores[0] + scores[1] > 0, "no points in paired replay");
        });
    });
}

#[test]
fn mp08d_inventory_draws_from_installed_props_for_each_map() {
    use pack_format::prop_pack::{parse_prop_header, prop_models, prop_lod_parts,
        prop_verts, prop_textures, prop_texture_pixels};
    with_installed_maps(|map, code| {
        let (_, mut room, _, _) = loading_pair_at(map, 1, 2, 0);
        let mut w = World::new([0.; 3], 0.);
        card(|c| {
            let files = FILES.map(|name| &c.files[&format!("{code}/{name}")][..]);
            let game = load(&mut room, &mut w, files, 20);
            let props = files[2];
            let header = parse_prop_header(props).unwrap();
            let models = prop_models(props, header);
            let textures = prop_textures(props, header);
            for b in &game.world().bipeds[..2] {
                let ids = b.weapons.map(|slot| header.pickup_model_idx[slot.kind as usize]);
                assert_ne!(ids[0], ids[1]);
                for id in ids {
                    let model = &models[id as usize];
                    let parts = prop_lod_parts(props, model, 0);
                    assert!(!parts.is_empty(), "{code} missing model {id}");
                    for part in parts {
                        assert!(prop_verts(props, part).len() >= 3);
                        let tex = &textures[part.tex_index as usize];
                        assert!(!prop_texture_pixels(props, tex).unwrap().is_empty());
                    }
                }
            }
        });
    });
}
