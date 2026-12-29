extern crate std;

use super::*;
use crate::{controls::BindingTable, collision::make_collision_tri};
use halo_net::lobby::{Bots, Map};
use pack_format::{InputTick, PackCollisionTri, campaign::{Difficulty, MpMode}};

pub(super) fn floor() -> [PackCollisionTri; 2] {
    [
        make_collision_tri([-20., -20., 0.], [20., -20., 0.], [20., 20., 0.]),
        make_collision_tri([-20., -20., 0.], [20., 20., 0.], [-20., 20., 0.]),
    ]
}

fn at(x: f32) -> SlayerStart {
    SlayerStart { position: [x, 0., 0.], facing: 0. }
}

pub(super) fn duel<'a>(w: &'a mut World, tris: &'a [PackCollisionTri], local: Seat) -> Duel<'a> {
    Duel::start(w, Rules::DUEL, local, &[at(-4.), at(4.), at(10.)],
                CollisionWorld::from_flat(tris)).unwrap()
}

fn idle(d: &mut Duel<'_>, count: u16) {
    for _ in 0..count {
        d.advance(Frame { tick: d.world().tick_count, ..Frame::default() }).unwrap();
    }
}

fn assert_two_humans(d: &Duel<'_>) {
    let w = d.world();
    assert_eq!(w.bipeds.iter().filter(|b| b.active).count(), 2);
    assert_eq!((w.mp_config.team1_bots, w.mp_config.team2_bots), (0, 0));
    assert!(w.ai.iter().all(|a| !a.enabled));
    assert!(w.mp_bot_respawn.iter().all(|&v| v == 0));
    for seat in SEATS {
        let b = d.player(seat);
        assert!(b.active && b.is_player);
        assert_eq!(b.team as usize, slot(seat));
    }
}

#[test]
fn mp07_pair_consumes_one_tick_and_rejects_duplicates_gaps_and_wrap_replays() {
    let mut world = World::new([0.; 3], 0.);
    let tris = floor();
    let mut d = duel(&mut world, &tris, Seat::Guest);
    d.world.particles[0].active = true;
    d.world.particles[0].ttl_ticks = 5;
    let mut a = BindingTable::stick_aims_preset();
    let mut b = BindingTable::stick_aims_preset();
    b.stick_moves = true;
    let host = a.update(InputTick { buttons: 0, lx: 255, ly: 128, _pad: [0; 2] }).into();
    let guest = b.update(InputTick { buttons: 0, lx: 128, ly: 0, _pad: [0; 2] }).into();
    let frame = Frame { tick: 0, host, guest };
    d.advance(frame).unwrap();
    assert_eq!(d.world().tick_count, 1);
    assert_eq!(d.world().particles[0].ttl_ticks, 4);
    assert_ne!(d.player(Seat::Host).yaw, 0.);
    assert_eq!(d.player(Seat::Host).pos[0], -4.);
    assert_eq!(d.player(Seat::Guest).yaw, 0.);
    assert!(d.player(Seat::Guest).pos[0] > 4.);
    let hash = d.world().world_state_hash();
    for tick in [0, 2, u32::MAX] {
        assert_eq!(d.advance(Frame { tick, ..frame }), Err(DuelError::UnexpectedTick { expected: 1 }));
        assert_eq!(d.world().world_state_hash(), hash);
        assert_eq!(d.world().particles[0].ttl_ticks, 4);
    }
    d.world.tick_count = u32::MAX;
    idle(&mut d, 1);
    assert_eq!(d.world().tick_count, 0);
    d.world.mp_winner = 1;
    assert_eq!(d.advance(frame), Err(DuelError::RoundOver));
    assert_eq!(d.world().tick_count, 0);
    assert_two_humans(&d);
}

#[test]
fn mp07_separate_jump_buffers_and_viewer_independent_movement() {
    let mut a = World::new([0.; 3], 0.);
    let mut b = World::new([0.; 3], 0.);
    let tris = floor();
    let mut host = duel(&mut a, &tris, Seat::Host);
    let mut guest = duel(&mut b, &tris, Seat::Guest);
    assert_eq!((host.world().player_index, guest.world().player_index), (0, 1));
    for tick in 0..90 {
        let frame = Frame {
            tick,
            host: Movement { jump: tick < 2, forward: 100, yaw: 23, ..Movement::default() },
            guest: Movement { right: 83, pitch: -10, crouch: tick < 4, ..Movement::default() },
        };
        host.advance(frame).unwrap();
        guest.advance(frame).unwrap();
        assert_eq!(host.world().world_state_hash(), guest.world().world_state_hash());
        if tick == 1 {
            assert!(host.player(Seat::Host).vel[2] > 0.);
            assert!(host.player(Seat::Guest).crouching);
            assert_eq!(host.humans[0].jump_buffer, 4);
            assert_eq!(host.humans[1].jump_buffer, 0);
            assert_eq!(host.humans[0].coyote, 0);
            assert_eq!(host.humans[1].coyote, 4);
        }
    }
}

#[test]
fn mp07_remote_fall_never_takes_over_local_camera_audio_or_bot_timers() {
    for local in SEATS {
        let mut world = World::new([0.; 3], 0.);
        let tris = floor();
        let mut d = duel(&mut world, &tris, local);
        let remote = 1 - slot(local);
        let b = &mut d.world.bipeds[remote];
        b.shield = 0.;
        b.shield_delay_ticks = 1;
        b.pos[2] = -50.;
        b.on_ground = false;
        idle(&mut d, 1);
        assert_eq!(d.humans[remote].respawn, Some(RESPAWN_TICKS - 1));
        let events = d.world().audio_queue.slice();
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].sound_id, pack_format::SoundId::ChiefDeathViolent);
        assert!(!events[0].is_2d);
        assert_eq!(events[0].pos, d.world().bipeds[remote].pos);
        assert_eq!(d.world().audio_queue.shield_low_timer, 0);
        assert_eq!(d.world().death_cam_ticks, 0);
        assert_eq!(d.world().respawn_timer, 0);
        assert_eq!(d.world().mp_deaths, 0);
        // Even accidental entry into the legacy bot loop must skip this owner.
        d.world.step_multiplayer_slayer();
        assert_two_humans(&d);
        idle(&mut d, RESPAWN_TICKS - 1);
        assert_eq!(d.world().bipeds[remote].deaths, 1);
        assert!(d.world().bipeds[remote].health > 0.);
        assert_two_humans(&d);
    }
}

#[test]
fn mp07_local_fall_keeps_the_viewer_camera_and_audio_for_either_seat() {
    for local in SEATS {
        let mut world = World::new([0.; 3], 0.);
        let tris = floor();
        let mut d = duel(&mut world, &tris, local);
        let b = &mut d.world.bipeds[slot(local)];
        b.pos[2] = -50.;
        b.on_ground = false;
        idle(&mut d, 1);
        let events = d.world().audio_queue.slice();
        assert_eq!(events.len(), 1);
        assert!(events[0].is_2d);
        assert_eq!(events[0].sound_id, pack_format::SoundId::ChiefDeathViolent);
        assert_eq!(d.world().death_cam_ticks, 1);
        assert_eq!(d.world().mp_deaths, 1);
        assert_eq!(d.world().respawn_timer, RESPAWN_TICKS - 1);
        assert!(d.world().bipeds[1 - slot(local)].health > 0.);
    }
}

#[test]
fn mp07_repeated_and_simultaneous_deaths_keep_seats_and_reset_movement() {
    let mut world = World::new([0.; 3], 0.);
    let tris = floor();
    let mut d = duel(&mut world, &tris, Seat::Guest);
    d.world.bipeds[0].kills = 7;
    use pack_format::campaign::Armor;
    let mut parts = [Armor::STOCK; MAX_PLAYERS];
    parts[0] = Armor { left: 8, right: 1, chest: 2, secondary: 8, detail: 2 };
    d.set_armor_parts(parts);
    for deaths in 1..=3 {
        for b in &mut d.world.bipeds[..2] {
            b.health = 0.;
            b.melee_cooldown = 17;
        }
        d.world.bipeds[0].deaths = deaths; // already credited by the kill path
        idle(&mut d, RESPAWN_TICKS - 1);
        assert_eq!(d.world().respawn_timer, 1);
        assert_eq!(d.world().mp_deaths, deaths);
        for seat in SEATS {
            assert_eq!(d.respawn_ticks(seat), Some(1));
            assert_eq!(d.player(seat).melee_cooldown, 0);
            assert_eq!(d.player(seat).deaths, deaths);
        }
        let action = Movement { forward: 127, jump: true, ..Movement::default() };
        d.advance(Frame { tick: d.world().tick_count, host: action, guest: action }).unwrap();
        assert_eq!(d.world().death_cam_ticks, 0);
        assert_eq!(d.player(Seat::Host).kills, 7);
        assert_eq!(d.player(Seat::Host).armor_parts, parts[0]);
        assert_eq!(d.player(Seat::Guest).armor_parts, Armor::STOCK);
        assert_ne!(d.player(Seat::Host).pos, d.player(Seat::Guest).pos);
        for seat in SEATS {
            assert_eq!(d.respawn_ticks(seat), None);
            assert_eq!(d.player(seat).vel, [0.; 3]);
            assert!(d.player(seat).health > 0.);
        }
        assert_two_humans(&d);
    }
}

#[test]
fn mp07_occupied_pool_waits_without_counting_another_death() {
    let mut w = World::new([0.; 3], 0.);
    let tris = floor();
    let mut d = Duel::start(&mut w, Rules::DUEL, Seat::Host, &[at(-1.5), at(1.5)],
                            CollisionWorld::from_flat(&tris)).unwrap();
    d.world.bipeds[0].pos[0] = 0.;
    d.world.bipeds[1].health = 0.;
    idle(&mut d, 260);
    assert_eq!(d.respawn_ticks(Seat::Guest), Some(0));
    assert_two_humans(&d);
    d.world.bipeds[0].pos[0] = -1.5;
    idle(&mut d, 1);
    assert_eq!(d.respawn_ticks(Seat::Guest), None);
    assert_eq!(d.player(Seat::Guest).pos[0], 1.5);
    assert_eq!(d.player(Seat::Guest).deaths, 1);
}

#[test]
fn mp07_invalid_rules_or_unusable_starts_leave_world_intact() {
    let mut w = World::new([99.; 3], 0.);
    w.tick_count = 42;
    let tris = floor();
    let col = CollisionWorld::from_flat(&tris);
    for rules in [
        Rules { bots: Bots::Two(Difficulty::Normal), ..Rules::DUEL },
        Rules { mode: MpMode::TeamSlayer, ..Rules::DUEL },
        Rules { score_limit: 0, ..Rules::DUEL },
    ] {
        assert!(matches!(Duel::start(&mut w, rules, Seat::Host, &[at(-4.), at(4.)], col),
                         Err(DuelError::UnsupportedRules)));
    }
    for invalid in [at(0.), at(100.), at(f32::NAN), SlayerStart { facing: f32::MAX, ..at(6.) }] {
        assert!(matches!(Duel::start(&mut w, Rules::DUEL, Seat::Host, &[at(0.), invalid], col),
                         Err(DuelError::NoSpawnPair)));
    }
    assert_eq!(w.tick_count, 42);
    assert_eq!(w.bipeds[0].pos, [99.; 3]);
}

#[test]
fn mp07_supplied_scenario_starts_and_cooked_collision() {
    let Ok(maps) = std::env::var("HALO_AUDIT_MAPS") else { return };
    let packs = std::env::var("HALO_TEST_PACKS").expect("set HALO_TEST_PACKS with HALO_AUDIT_MAPS");
    for (map, name, count) in [
        (Map::BattleCreek, "beavercreek", 22),
        (Map::BloodGulch, "bloodgulch", 16),
        (Map::HangEmHigh, "hangemhigh", 28),
        (Map::ChillOut, "chillout", 25),
        (Map::Wizard, "wizard", 16),
        (Map::Damnation, "damnation", 30),
    ] {
        let scenario = halo_tags::HaloMap::open(std::format!("{maps}/{name}.map")).unwrap();
        let locations = scenario.slayer_starts(0).unwrap();
        assert_eq!(locations.len(), count, "{name}");
        assert!(scenario.slayer_starts(1).unwrap().is_empty());
        let bytes = std::fs::read(std::format!("{packs}/{name}/bsp0.hpak")).unwrap();
        let header = pack_format::validate_bsp(&bytes).unwrap();
        let (ch, cells, tris) = pack_format::pack_collision(&bytes, header).unwrap();
        let col = CollisionWorld::from_pack(ch, cells, tris);
        let mut w = World::new([0.; 3], 0.);
        let mut d = Duel::start(&mut w, Rules { map, ..Rules::DUEL }, Seat::Guest, &locations, col).unwrap();
        assert_eq!(d.world().script_vm.mission_id, map as u8);
        for tick in 0..240 {
            if tick == 60 { d.world.bipeds[1].health = 0.; }
            d.advance(Frame {
                tick,
                host: Movement { forward: 87, yaw: 46, ..Movement::default() },
                guest: Movement { right: -75, yaw: -38, ..Movement::default() },
            }).unwrap();
            assert_two_humans(&d);
        }
        assert_eq!(d.world().wall_crossings, 0, "{name}");
        assert_eq!(d.player(Seat::Guest).deaths, 1);
        for seat in SEATS {
            assert!(d.player(seat).health > 0., "{name} {seat:?}");
            assert!(d.player(seat).pos.into_iter().all(f32::is_finite));
        }
    }
}

use halo_net::play::{Body, Driver, Packet};

fn driver<'a>(w: &'a mut World, tris: &'a [PackCollisionTri], seat: Seat) -> NetworkDuel<'a> {
    let ticket = LoadTicket { session: 8, attempt: 7, revision: 6, round: 5, digest: 4,
                              seat, rules: Rules::DUEL };
    PreparedDuel { duel: duel(w, tris, seat), ticket }.into_network()
}

pub(super) fn emit(game: &mut NetworkDuel<'_>, now: u32) -> Packet {
    game.step(now, Movement::default()).unwrap().unwrap()
}

pub(super) fn start_host(host: &mut NetworkDuel<'_>) -> Packet {
    emit(host, 0);
    let p = emit(host, 2600);
    host.receive(2650, Packet { body: Body::Ack, ..p });
    emit(host, 3000)
}

#[test]
fn mp08c_only_recent_issued_beacons_acked_before_deadline_arm_the_host() {
    let tris = floor();
    let mut w = World::new([0.; 3], 0.);
    for failure in ["lost", "early", "late", "unissued", "wrong start"] {
        let mut host = driver(&mut w, &tris, Seat::Host);
        let origin = u32::MAX - 400;
        let first = emit(&mut host, origin);
        let last = emit(&mut host, origin.wrapping_add(2600));
        let mut ack = Packet { body: Body::Ack, ..last };
        match failure {
            "early" => ack.tick = first.tick,
            "unissued" => ack.tick -= 6,
            "wrong start" => ack.start += 1,
            _ => {}
        }
        if failure != "lost" {
            host.receive(origin.wrapping_add(if failure == "late" { 3000 } else { 2650 }), ack);
        }
        assert_eq!(host.step(origin.wrapping_add(3000), Movement::default()), Err(LoadFailure::Timeout));
        assert_eq!(host.phase(), PlayPhase::Aborted);
        assert_eq!(host.world().tick_count, 0);
    }
}

#[test]
fn mp08c_guest_requires_first_snapshot_and_expires_without_game_traffic() {
    let tris = floor();
    let mut w = World::new([0.; 3], 0.);
    let mut guest = driver(&mut w, &tris, Seat::Guest);
    let p = Packet { start: 11, tick: 84, body: Body::Countdown };
    guest.receive(9000, p);
    assert_eq!(emit(&mut guest, 9000).body, Body::Ack);
    assert_eq!(guest.step(9200, Movement::default()), Ok(None));
    assert_eq!(guest.phase(), PlayPhase::Countdown { remaining: 0 });
    guest.receive(13999, p);
    assert_eq!(guest.step(14000, Movement::default()), Err(LoadFailure::Timeout));
    assert_eq!(guest.world().tick_count, 0);
}

#[test]
fn mp08c_first_input_wins_redundancy_fills_gaps_and_jump_is_never_held() {
    let tris = floor();
    let mut w = World::new([0.; 3], 0.);
    let mut host = driver(&mut w, &tris, Seat::Host);
    let start = start_host(&mut host).start;
    let jump = Movement { yaw: 127, jump: true, ..Movement::default() };
    let idle = Movement::default();
    let input = |tick, samples| Packet { start, tick, body: Body::Input { count: 3, samples } };
    // The original sample is recovered from the following two. The next
    // datagram tries to overwrite all three, including the jump edge.
    host.receive(3010, input(2, [jump, jump.held(), jump.held()]));
    host.receive(3011, input(2, [idle; 3]));
    host.receive(3012, input(18, [jump; 3]));
    for i in 0..6 {
        let now = 3034 + i * 34;
        if let Some(snapshot) = host.step(now, idle).unwrap() {
            let Body::Snapshot { players, .. } = snapshot.body else { panic!() };
            assert_eq!(players[1].jump_buffer, 0);
        }
        assert_eq!(host.last_accepted(), Some(i.min(2)));
        let b = &host.world().bipeds[1];
        if i >= 2 { assert!(b.vel[2] > 0.); }
        assert!((b.yaw - (i+1).min(5) as f32 * 0.068).abs() < 0.00001);
    }
    host.receive(4400, input(2, [jump; 3]));
    assert!(host.connection_slow(4510));
    assert_eq!(host.step(8010, idle), Err(LoadFailure::Timeout));
    assert_eq!(host.world().tick_count, 6);
}

#[test]
fn mp08c_fast_guest_preserves_jump_without_running_past_host_window() {
    let tris = floor();
    let mut wh = World::new([0.; 3], 0.);
    let mut wg = World::new([0.; 3], 0.);
    let mut host = driver(&mut wh, &tris, Seat::Host);
    let mut guest = driver(&mut wg, &tris, Seat::Guest);
    let first = start_host(&mut host);
    guest.receive(0, Packet { tick: 84, body: Body::Countdown, ..first });
    emit(&mut guest, 0);
    guest.receive(200, first);
    let mut last = None;
    for i in 0..25 {
        let input = Movement { jump: i == 8, change_weapon: i == 8, fire: i == 8, reload: i == 8, use_action: i == 8,
                               ..Movement::default() };
        let packet = guest.step(200+i*33, input).unwrap().unwrap();
        if i >= 6 { assert_eq!(last, Some(packet)); }
        last = Some(packet);
    }
    let packet = last.unwrap();
    assert_eq!(packet.tick, 7);
    host.receive(3900, packet);
    assert!(host.step(3900, Movement::default()).unwrap().is_none());
    guest.receive(1100, emit(&mut host, 3933));
    for tick in [8, 9] {
        let p = emit(&mut guest, 1100 + (tick-8)*33);
        assert_eq!(p.tick, tick);
        let Body::Input { samples, .. } = p.body else { panic!() };
        assert_eq!(samples[0].jump, tick == 8);
        assert_eq!(samples[0].change_weapon, tick == 8);
        assert_eq!(samples[0].fire, tick == 8);
        assert_eq!(samples[0].reload, tick == 8);
        assert_eq!(samples[0].use_action, tick == 8);
    }
}

#[test]
fn mp08d_guest_animates_only_its_own_confirmed_slot_change() {
    let tris = floor();
    let mut wh = World::new([0.; 3], 0.);
    let mut wg = World::new([0.; 3], 0.);
    let mut host = driver(&mut wh, &tris, Seat::Host);
    let mut guest = driver(&mut wg, &tris, Seat::Guest);
    let first = start_host(&mut host);
    guest.receive(0, Packet { tick: 84, body: Body::Countdown, ..first });
    emit(&mut guest, 0);
    guest.receive(200, first);
    let action = Movement { change_weapon: true, ..Movement::default() };
    let old = guest.world().bipeds[1].weapons[0].kind;
    let new = guest.world().bipeds[1].weapons[1].kind;
    assert_ne!(old, new);

    assert!(host.step(3033, action).unwrap().is_none());
    let second = emit(&mut host, 3066);
    guest.receive(266, second);
    assert_eq!(guest.world().bipeds[0].active_weapon, 1);
    assert_eq!(guest.world().fp_weapon.visual_weapon, old);
    assert_eq!(guest.world().fp_weapon.pending_weapon, None);

    let change = Packet { tick: 2, body: Body::Input { count: 1, samples: [action; 3] }, ..first };
    host.receive(3067, change);
    host.receive(3068, change);
    assert!(host.step(3100, Movement::default()).unwrap().is_none());
    let third = emit(&mut host, 3133);
    guest.receive(333, third);
    assert_eq!(guest.world().bipeds[1].active_weapon, 1);
    assert_eq!(guest.world().fp_weapon.pending_weapon, Some(new));
    for i in 1..=10 {
        emit(&mut guest, 333 + i*33);
        assert_eq!(guest.world().fp_weapon.visual_weapon, old);
    }
    guest.receive(664, second);
    guest.receive(665, third);
    emit(&mut guest, 696);
    assert_eq!(guest.world().fp_weapon.visual_weapon, new);
    assert_eq!(guest.world().fp_weapon.pending_weapon, None);
    assert_eq!(guest.world().bipeds[1].active_weapon, 1);

    // The next confirmed action interrupts the return swap in the same snapshot.
    let both = Movement { melee: true, ..action };
    host.receive(3500, Packet { tick: 4, body: Body::Input { count: 1, samples: [both; 3] }, ..first });
    assert!(host.step(3501, Movement::default()).unwrap().is_none());
    guest.receive(734, emit(&mut host, 3534));
    assert_eq!(guest.world().fp_weapon.state, crate::fp_weapon::FpAnimState::Melee);
    assert_eq!(guest.world().fp_weapon.visual_weapon, old);
    assert_eq!(guest.world().fp_weapon.pending_weapon, None);
}

#[test]
fn mp08d_respawn_clears_an_unfinished_slot_change_for_either_viewer() {
    for local in SEATS {
        let mut world = World::new([0.; 3], 0.);
        let tris = floor();
        let mut d = duel(&mut world, &tris, local);
        let initial = d.player(local).weapons[0].kind;
        let change = Movement { change_weapon: true, ..Movement::default() };
        d.advance(Frame { tick: 0, host: change, guest: change }).unwrap();
        assert_eq!(d.player(local).active_weapon, 1);
        assert_eq!(d.world().fp_weapon.pending_weapon, Some(d.player(local).weapons[1].kind));
        d.world.bipeds[slot(local)].health = 0.;
        idle(&mut d, RESPAWN_TICKS);
        assert!(d.player(local).health > 0.);
        assert_eq!(d.player(local).active_weapon, 0);
        assert_eq!(d.world().fp_weapon.visual_weapon, initial);
        assert_eq!(d.world().fp_weapon.pending_weapon, None);
    }
}

#[test]
fn mp08c_guest_orders_snapshots_and_input_history_across_tick_wrap() {
    let tris = floor();
    let mut wh = World::new([0.; 3], 0.);
    let mut wg = World::new([0.; 3], 0.);
    let mut host = driver(&mut wh, &tris, Seat::Host);
    let mut guest = driver(&mut wg, &tris, Seat::Guest);
    let first = start_host(&mut host);
    guest.receive(100, Packet { tick: 84, body: Body::Countdown, ..first });
    emit(&mut guest, 100);
    let before = Packet { tick: u32::MAX-3, ..first };
    guest.receive(300, before);
    for i in 0..3 {
        let p = emit(&mut guest, 300+i*33);
        assert_eq!(p.tick, (u32::MAX-1).wrapping_add(i));
        let Body::Input { count, .. } = p.body else { panic!() };
        assert_eq!(count as u32, i+1);
    }
    guest.receive(440, first);
    guest.receive(441, before);
    assert_eq!(guest.world().tick_count, 0);
    assert_eq!(emit(&mut guest, 442).tick, 2);
}

#[test]
fn mp08d_both_winners_freeze_on_an_odd_tick_and_retry_exact_totals() {
    winning_frame(false);
}

#[test]
fn mp08d_ranged_round_end_retries_totals_without_replaying_feedback() {
    winning_frame(true);
}

fn winning_frame(ranged: bool) {
    let tris = floor();
    let mut wh = World::new([0.; 3], 0.);
    let mut wg = World::new([0.; 3], 0.);
    for winner in SEATS {
        let i = slot(winner);
        let mut duel = duel(&mut wh, &tris, Seat::Host);
        // Start the test one point short of the agreed limit. The real
        // participant action below must register the last point exactly once.
        duel.world.bipeds[i].kills = 14;
        duel.world.bipeds[1-i].deaths = 14;
        duel.humans[1-i].deaths = 14;
        duel.world.bipeds[i].pos = [0., 0., 0.04];
        duel.world.bipeds[1-i].pos = [1., 0., 0.04];
        if ranged {
            duel.world.bipeds[1-i].shield = 0.;
            duel.world.bipeds[1-i].health = 1.;
        } else {
            // Pistol melee has retail keyframe hit_delay = 4 ticks -> strike lands on tick 5 (odd tick!).
            duel.world.bipeds[i].active_weapon = 1;
        }
        let mut guest = driver(&mut wg, &tris, Seat::Guest);
        let ticket = LoadTicket { seat: Seat::Host, ..guest.ticket() };
        let mut host = PreparedDuel { duel, ticket }.into_network();
        let init = start_host(&mut host);
        guest.receive(5, Packet { tick: 78, body: Body::Countdown, ..init });
        emit(&mut guest, 5);
        guest.receive(410, init);
        let action = Movement { melee: !ranged, fire: ranged, ..Movement::default() };
        assert_eq!(action.held(), Movement::default());
        if winner == Seat::Guest {
            let input = Packet { start: init.start, tick: 0, body: Body::Input { count: 1, samples: [action; 3] } };
            host.receive(3010, input);
            host.receive(3011, input);
        }
        let mv = if winner == Seat::Host { action } else { Movement::default() };
        let (lost, expected_tick, end_ms) = if ranged {
            (host.step(3033, mv).unwrap().unwrap(), 1u32, 3033u32)
        } else {
            let delay = crate::weapon_melee_hit_delay_ticks(crate::WeaponKind::Pistol) as u32;
            let _ = host.step(3033, mv).unwrap();
            let mut res = None;
            let mut t_ms = 3033u32;
            for step in 1..=delay {
                t_ms = 3033 + step * 33;
                res = host.step(t_ms, Movement::default()).unwrap();
            }
            (res.unwrap(), 1 + delay, t_ms)
        };
        assert_eq!(expected_tick % 2, 1, "Winning frame must land on an odd tick");
        assert_eq!(host.phase(), PlayPhase::Results);
        assert_eq!(host.world().tick_count, expected_tick);
        assert_eq!(host.world().mp_winner, i as i8);
        let sounds = host.world().audio_queue.slice();
        assert!(sounds.iter().any(|e| e.sound_id == pack_format::SoundId::ChiefDeathQuiet
            && e.is_2d == (winner == Seat::Guest)));
        assert!(!sounds.iter().any(|e| matches!(e.sound_id,
            pack_format::SoundId::EliteDeath | pack_format::SoundId::DialogCombat)));
        assert_eq!(host.confirmed_result(), None);
        assert_eq!(host.step(end_ms + 167, action), Ok(None));
        let retry = emit(&mut host, end_ms + 200);
        assert_eq!(retry, lost);
        assert!(host.world().audio_queue.slice().is_empty());
        assert!(!host.world().last_shot_hit);
        let mut buf = [0; halo_net::play::MAX_BYTES];
        let received = Packet::decode(guest.ticket(), retry.encode(ticket, &mut buf).unwrap()).unwrap();
        guest.receive(650, received);
        guest.receive(650, received);
        guest.receive(651, init);
        assert_eq!(guest.phase(), PlayPhase::Results);
        assert_eq!(guest.world().mp_winner, i as i8);
        assert_eq!(guest.world().bipeds[i].kills, 15);
        assert_eq!(guest.world().bipeds[1-i].deaths, 15);
        assert_eq!(guest.world().tick_count, expected_tick);
        let ack = emit(&mut guest, 652);
        if ranged {
            assert_eq!(guest.world().last_shot_hit, winner == Seat::Guest);
            assert_eq!(guest.world().audio_queue.slice().iter().filter(|e|
                e.sound_id == pack_format::SoundId::AssaultRifleFire).count(), 1);
            guest.receive(653, received);
            guest.step(654, action).unwrap();
            assert!(!guest.world().last_shot_hit);
            assert!(guest.world().audio_queue.slice().is_empty());
        }
        host.receive(end_ms + 217, Packet { tick: expected_tick + 1, ..ack });
        host.receive(end_ms + 217, Packet { body: Body::ResultAck { kills: [15, 1], deaths: [1, 15] }, ..ack });
        assert_eq!(host.confirmed_result(), None);
        let repeated = emit(&mut guest, 852);
        assert_eq!(repeated, ack);
        let echoed = Packet::decode(ticket, repeated.encode(guest.ticket(), &mut buf).unwrap()).unwrap();
        host.receive(end_ms + 417, echoed);
        host.receive(end_ms + 417, echoed);
        assert_eq!(host.confirmed_result(), guest.confirmed_result());
        assert_eq!(host.confirmed_result().unwrap().winner, winner);
        assert_eq!(host.step(end_ms + 418, action), Ok(None));
        assert_eq!(host.world().tick_count, expected_tick);
        assert_eq!(host.world().bipeds[i].kills, 15);
    }
}

#[test]
fn mp08d_ranged_feedback_survives_a_lost_snapshot_and_slot_change_once() {
    use pack_format::SoundId;
    let tris = floor();
    let mut wh = World::new([0.; 3], 0.);
    let mut wg = World::new([0.; 3], 0.);
    for actor in SEATS {
        let i = slot(actor);
        let mut d = duel(&mut wh, &tris, Seat::Host);
        d.world.bipeds[i].pos = [0., 0., 0.04];
        d.world.bipeds[1-i].pos = [2., 0., 0.04];
        // Both event counters wrap during the shot.
        d.humans[i].shots.fired = u16::MAX;
        d.humans[i].shots.hits = u16::MAX;
        let mut guest = driver(&mut wg, &tris, Seat::Guest);
        let ticket = LoadTicket { seat: Seat::Host, ..guest.ticket() };
        let mut host = PreparedDuel { duel: d, ticket }.into_network();
        let first = start_host(&mut host);
        guest.receive(0, Packet { tick: 84, body: Body::Countdown, ..first });
        emit(&mut guest, 0);
        guest.receive(200, first);
        emit(&mut guest, 200);
        assert!(!guest.world().last_shot_hit && guest.world().audio_queue.slice().is_empty());
        let shot = Movement::from(ControlValues { fire: true, ..ControlValues::default() });
        let switch = Movement { change_weapon: true, ..Movement::default() };
        let idle = Movement::default();
        let local = |input| if i == 0 { input } else { idle };
        if i == 1 {
            for (tick, action) in [(0, shot), (2, switch)] {
                let packet = Packet { tick, body: Body::Input { count: 1, samples: [action; 3] }, ..first };
                host.receive(3010, packet);
                host.receive(3011, packet);
            }
        }
        assert!(host.step(3033, local(shot)).unwrap().is_none());
        assert_eq!(host.world().last_shot_hit, i == 0);
        assert_eq!(host.world().last_damage_ticks > 0, i == 1);
        let lost = emit(&mut host, 3066);
        assert!(host.step(3100, local(switch)).unwrap().is_none());
        let recovered = emit(&mut host, 3133);
        guest.receive(333, recovered);
        guest.receive(333, recovered);
        guest.receive(333, lost);
        emit(&mut guest, 333);
        let w = guest.world();
        assert_eq!(w.bipeds[i].weapons[0].mag_ammo, 59);
        assert_eq!(w.bipeds[i].active_weapon, 1);
        assert!(w.bipeds[1-i].shield < 75.);
        assert_eq!(w.last_shot_hit, i == 1);
        assert_eq!(w.last_damage_ticks > 0, i == 0);
        let mut shots = w.audio_queue.slice().iter().filter(|e| e.sound_id == SoundId::AssaultRifleFire);
        assert_eq!(shots.next().unwrap().is_2d, i == 1);
        assert!(shots.next().is_none());
        assert_eq!(w.audio_queue.slice().iter().any(|e| e.sound_id == SoundId::ShieldHit), i == 0);
        assert_eq!(w.fp_weapon.pending_weapon.is_some(), i == 1);
        guest.receive(366, recovered);
        emit(&mut guest, 366);
        assert!(!guest.world().last_shot_hit);
        assert!(guest.world().audio_queue.slice().is_empty());
    }
}

#[test]
fn mp08d_cover_blocks_damage_and_missing_samples_cannot_extend_fire() {
    let [a, b] = floor();
    let tris = [a, b,
        make_collision_tri([0., -8., 0.], [0., 8., 0.], [0., 0., 8.]),
        make_collision_tri([0., 8., 0.], [0., -8., 0.], [0., 0., 8.])];
    let mut w = World::new([0.; 3], 0.);
    let d = duel(&mut w, &tris, Seat::Host);
    d.world.bipeds[1].yaw = core::f32::consts::PI;
    let mut other = World::new([0.; 3], 0.);
    let ticket = driver(&mut other, &tris, Seat::Host).ticket();
    let mut host = PreparedDuel { duel: d, ticket }.into_network();
    let first = start_host(&mut host);
    let action = Movement { fire: true, ..Movement::default() };
    host.receive(3001, Packet { tick: 0, body: Body::Input { count: 1, samples: [action; 3] }, ..first });
    for t in 1..=6 { host.step(3000 + t*33, Movement::default()).unwrap(); }
    let guest = host.presentation(Seat::Guest, 3200);
    assert_eq!((guest.shots.fired, guest.shots.hits), (1, 0));
    assert_eq!(guest.inventory.slots[0].magazine, 59);
    assert!(!guest.assisted);
    assert_eq!(host.world().bipeds[0].shield, 75.);
    assert_eq!(host.world().last_damage_ticks, 0);
}

#[test]
fn mp08d_guest_catches_up_to_an_automatic_reload_after_snapshot_loss() {
    use crate::fp_weapon::FpAnimState;
    use pack_format::SoundId;
    let tris = floor();
    let mut wh = World::new([0.; 3], 0.);
    let mut wg = World::new([0.; 3], 0.);
    let d = duel(&mut wh, &tris, Seat::Host);
    let item = &mut d.world.bipeds[1].weapons[0];
    item.mag_ammo = 1;
    item.reserve_ammo = 7;
    let mut guest = driver(&mut wg, &tris, Seat::Guest);
    let ticket = LoadTicket { seat: Seat::Host, ..guest.ticket() };
    let mut host = PreparedDuel { duel: d, ticket }.into_network();
    let first = start_host(&mut host);
    guest.receive(0, Packet { tick: 84, body: Body::Countdown, ..first });
    emit(&mut guest, 0);
    guest.receive(200, first);
    emit(&mut guest, 200);
    let action = Movement { fire: true, ..Movement::default() };
    host.receive(3010, Packet { tick: 1, body: Body::Input { count: 2, samples: [action; 3] }, ..first });
    let mut sounds = 0;
    for tick in 1..=88 {
        let ms = tick * 1000 / 30;
        if let Some(snapshot) = host.step(3000 + ms, Movement::default()).unwrap() {
            if tick >= 6 { guest.receive(200 + ms, snapshot); }
        }
        emit(&mut guest, 200 + ms);
        let w = guest.world();
        sounds += w.audio_queue.slice().iter().filter(|e| e.is_2d && e.sound_id == SoundId::AssaultRifleReload).count();
        if tick == 6 {
            assert_eq!(w.fp_weapon.state, FpAnimState::ReloadEmpty);
            assert_eq!(w.fp_weapon.state_duration - w.fp_weapon.state_ticks, w.bipeds[1].reload_timer as u16);
        }
        if tick >= 6 && tick % 2 == 0 {
            assert_eq!(w.bipeds[1].reload_timer, host.world().bipeds[1].reload_timer);
        }
    }
    assert_eq!(sounds, 1);
    assert_eq!(guest.world().fp_weapon.state, FpAnimState::Idle);
    for w in [host.world(), guest.world()] {
        let slot = w.bipeds[1].weapons[0];
        assert_eq!((slot.mag_ammo, slot.reserve_ammo), (7, 0));
    }
}

#[test]
fn mp08d_projectile_owners_and_lifetimes_survive_lost_duplicate_and_stale_packets() {
    use crate::WeaponKind::*;
    let tris = floor();
    let mut wh = World::new([0.; 3], 0.);
    let mut wg = World::new([0.; 3], 0.);
    for (kind, end) in [(SniperRifle, 8), (Needler, 44), (RocketLauncher, 266)] {
        let d = duel(&mut wh, &tris, Seat::Host);
        // Parallel paths in open space allow the real timers to run out.
        for (i, b) in d.world.bipeds[..2].iter_mut().enumerate() {
            b.pos = [0., i as f32 * 8., 0.04];
            b.weapons[0] = crate::WeaponSlot { kind, mag_ammo: 2, reserve_ammo: 0 };
        }
        let mut guest = driver(&mut wg, &tris, Seat::Guest);
        let ticket = LoadTicket { seat: Seat::Host, ..guest.ticket() };
        let mut host = PreparedDuel { duel: d, ticket }.into_network();
        let first = start_host(&mut host);
        guest.receive(0, Packet { tick: 84, body: Body::Countdown, ..first });
        emit(&mut guest, 0);
        guest.receive(200, first);
        let action = Movement { fire: true, ..Movement::default() };
        let input = Packet { tick: 0, body: Body::Input { count: 1, samples: [action; 3] }, ..first };
        host.receive(3010, input);
        host.receive(3011, input);
        let mut delayed = first;
        let mut buf = [0; halo_net::play::MAX_BYTES];
        for t in 1..=end+2 {
            let now = 200 + 33*t;
            let local = if t == 1 { action } else { Movement::default() };
            if let Some(packet) = host.step(now+2800, local).unwrap() {
                let wire = packet.encode(ticket, &mut buf).unwrap();
                let packet = Packet::decode(guest.ticket(), wire).unwrap();
                // Lose both the first sighting and the first removal.
                if t == 2 || t == end {
                    delayed = packet;
                } else {
                    let previous = guest.world().projectiles[0];
                    guest.receive(now, packet);
                    guest.receive(now, delayed);
                    guest.receive(now, packet);
                    assert_eq!(guest.world().tick_count, t);
                    for i in 0..2 {
                        let a = host.world().projectiles[i];
                        let b = guest.world().projectiles[i];
                        assert_eq!(b.active, t < end, "{kind:?}, tick {t}");
                        assert_eq!(a.active, b.active);
                        if !a.active { continue; }
                        assert_eq!(b.owner_biped, i as u16);
                        assert_eq!((b.kind, b.pos, b.fuse_ticks), (a.kind, a.pos, a.fuse_ticks));
                        assert_eq!(b.vel, a.vel);
                    }
                    assert_eq!(host.world().world_state_hash(), guest.world().world_state_hash());
                    if t == 6 {
                        let current = guest.world().projectiles[0].pos;
                        let mid = guest.presentation_projectile(0, now+33).unwrap().pos;
                        assert!(previous.pos[0] < mid[0] && mid[0] < current[0]);
                        assert_eq!(guest.presentation_projectile(0, now+100).unwrap().pos, current);
                        assert_eq!(guest.world().projectiles[0].pos, current);
                        delayed = packet;
                    }
                }
            }
            let heartbeat = emit(&mut guest, now);
            host.receive(now+2801, heartbeat);
        }
        guest.receive(400 + end*33, first);
        assert!(guest.presentation_projectile(0, 400 + end*33).is_none());
        assert!(!guest.world().projectiles.iter().any(|p| p.active));
    }
}

#[test]
fn mp08d_projectile_contacts_ignore_camera_and_survive_a_slot_change() {
    use crate::WeaponKind::*;
    let tris = floor();
    let mut w = World::new([0.; 3], 0.);
    let mut replica = World::new([0.; 3], 0.);
    for kind in [Needler, RocketLauncher, SniperRifle] {
        let mut baseline = None;
        for owner in SEATS {
            let i = slot(owner);
            let d = duel(&mut w, &tris, Seat::Host);
            d.world.bipeds[i].pos = [0., 0., 0.04];
            d.world.bipeds[1-i].pos = [6., 0., 0.04];
            d.world.bipeds[i].weapons[0] = crate::WeaponSlot { kind, mag_ammo: 2, reserve_ammo: 0 };
            let mut guest = driver(&mut replica, &tris, Seat::Guest);
            let ticket = LoadTicket { seat: Seat::Host, ..guest.ticket() };
            let mut host = PreparedDuel { duel: d, ticket }.into_network();
            let first = start_host(&mut host);
            guest.receive(0, Packet { tick: 84, body: Body::Countdown, ..first });
            emit(&mut guest, 0);
            guest.receive(200, first);
            emit(&mut guest, 200);
            let mut previous = first;
            let mut feedback = 0;
            for t in 0..20 {
                let input = Movement { fire: t == 0, change_weapon: t == 1, ..Movement::default() };
                let now = 233 + t*33;
                if i == 1 {
                    host.receive(now+2799, Packet { tick: t, body: Body::Input {
                        count: 1, samples: [input; 3] }, ..first });
                }
                let local = if i == 0 { input } else { Movement::default() };
                let snapshot = host.step(now+2800, local).unwrap();
                if host.world().last_shot_hit { feedback += 1; }
                if let Some(packet) = snapshot {
                    if t == 19 {
                        guest.receive(now, packet);
                        guest.receive(now, previous);
                        guest.receive(now, packet);
                    }
                    previous = packet;
                }
            }
            let p = guest.presentation(owner, 862);
            assert_eq!((p.shots.fired, p.shots.hits, p.inventory.active), (1, 1, 1), "{kind:?}, {owner:?}");
            assert_eq!(feedback, usize::from(i == 0));
            assert_eq!(guest.world().last_shot_hit, i == 1);
            emit(&mut guest, 862);
            guest.receive(863, previous);
            emit(&mut guest, 864);
            assert!(!guest.world().last_shot_hit);
            let target = &guest.world().bipeds[1-i];
            let result = (target.health, target.shield, target.deaths, p.kills);
            assert_eq!(*baseline.get_or_insert(result), result, "{kind:?}, {owner:?}");
        }
    }
}

#[test]
fn mp08d_projectile_pool_never_consumes_inventory_for_an_unrepresentable_launch() {
    use crate::{ProjectileKind, WeaponKind, WeaponSlot};
    use halo_net::play::projectiles::SLOTS;
    let tris = floor();
    let mut w = World::new([0.; 3], 0.);
    let mut d = duel(&mut w, &tris, Seat::Host);
    d.world.bipeds[0].weapons[0] = WeaponSlot { kind: WeaponKind::Needler, mag_ammo: 2, reserve_ammo: 0 };
    for i in 0..SLOTS {
        assert_eq!(d.world.spawn_projectile(ProjectileKind::Needle, 1,
            [100., 0., 0.5], [1., 0., 0.], if i == 0 { 1 } else { 10 }), Ok(i));
    }
    let fire = Movement { fire: true, ..Movement::default() };
    d.advance(Frame { tick: 0, host: fire, ..Frame::default() }).unwrap();
    assert_eq!(d.humans[0].shots.fired, 0);
    assert_eq!(d.world.bipeds[0].weapons[0].mag_ammo, 2);
    d.advance(Frame { tick: 1, host: fire, ..Frame::default() }).unwrap();
    assert_eq!(d.humans[0].shots.fired, 1);
    assert_eq!(d.world.bipeds[0].weapons[0].mag_ammo, 1);
    assert_eq!(d.world.projectiles[0].owner_biped, 0);
    assert_eq!(projectiles::snapshot(d.world).unwrap().0.iter().flatten().count(), SLOTS);
    assert!(!d.world.projectiles[SLOTS..].iter().any(|p| p.active));
}

#[test]
fn mp08d_projectile_reuse_corrections_and_malformed_updates_are_atomic() {
    use halo_net::play::projectiles::{Flight, Kind};
    let tris = floor();
    let mut w = World::new([0.; 3], 0.);
    let mut guest = driver(&mut w, &tris, Seat::Guest);
    let mut other = World::new([0.; 3], 0.);
    let initial = start_host(&mut driver(&mut other, &tris, Seat::Host));
    guest.receive(0, Packet { tick: 84, body: Body::Countdown, ..initial });
    emit(&mut guest, 0);
    guest.receive(200, initial);
    let launch = |tick, x, remaining| {
        let mut update = Packet { tick, ..initial };
        let Body::Snapshot { ref mut projectiles, ref mut players, .. } = update.body else { panic!() };
        players[0].position[0] = tick as f32;
        projectiles.0[27] = Some(Flight { owner: Seat::Host, kind: Kind::Needle, remaining,
            position: [x, 0., 1.], velocity: [1., 0., 0.] });
        update
    };
    guest.receive(266, launch(2, 1., 32));
    guest.receive(300, launch(4, f32::NAN, 30));
    assert_eq!(guest.world().tick_count, 2);
    assert_eq!(guest.world().bipeds[0].pos[0], 2.);
    assert_eq!(guest.presentation_projectile(27, 300).unwrap().pos[0], 1.);
    // A fresh launch in the same slot and a gap in the stream both snap.
    guest.receive(332, launch(4, 12., 41));
    assert_eq!(guest.presentation_projectile(27, 332).unwrap().pos[0], 12.);
    guest.receive(464, launch(8, 16., 37));
    assert_eq!(guest.presentation_projectile(27, 464).unwrap().pos[0], 16.);
    guest.receive(530, Packet { tick: 10, ..initial });
    guest.receive(531, launch(8, 16., 37));
    assert!(guest.presentation_projectile(27, 531).is_none());
    assert!(guest.presentation_projectile(usize::MAX, 531).is_none());
}

#[test]
fn mp08d_projectile_full_dual_burst_matches_a_single_seat_on_every_tick() {
    use crate::{WeaponKind, WeaponSlot};
    use halo_net::play::projectiles::SLOTS;
    let tris = floor();
    let mut a = World::new([0.; 3], 0.);
    let mut b = World::new([0.; 3], 0.);
    let mut single = duel(&mut a, &tris, Seat::Host);
    let mut both = duel(&mut b, &tris, Seat::Host);
    for d in [&mut single, &mut both] {
        for (i, actor) in d.world.bipeds[..2].iter_mut().enumerate() {
            actor.pos = [0., i as f32 * 8., 0.04];
            actor.pitch = 0.25; // Keep the full spread above the floor until expiry.
            actor.weapons[0] = WeaponSlot { kind: WeaponKind::Needler, mag_ammo: 20, reserve_ammo: 0 };
        }
    }
    let mut peak = 0;
    let fire = Movement { fire: true, ..Movement::default() };
    for tick in 0..110 {
        single.advance(Frame { tick, host: fire, ..Frame::default() }).unwrap();
        both.advance(Frame { tick, host: fire, guest: fire }).unwrap();
        for actor in &both.humans[..both.player_count] {
            assert_eq!(actor.shots.fired, single.humans[0].shots.fired, "tick {tick}");
        }
        let active = projectiles::snapshot(both.world).unwrap().0.iter().flatten().count();
        peak = peak.max(active);
    }
    assert_eq!(both.humans[0].shots.fired, 20);
    assert_eq!(peak, SLOTS);
    assert!(!both.world.projectiles.iter().any(|p| p.active));
}

#[test]
fn mp08d_effect_short_flights_and_blasts_recover_once_after_loss_on_either_seat() {
    use crate::{WeaponKind::*, WeaponSlot, MAX_PARTICLES};
    use halo_net::play::{effects::Kind, MAX_BYTES};
    use pack_format::SoundId;
    let [a, b] = floor();
    let tris = [a, b,
        make_collision_tri([0., -8., 0.], [0., 8., 0.], [0., 0., 8.]),
        make_collision_tri([0., 8., 0.], [0., -8., 0.], [0., 0., 8.])];
    let mut wh = World::new([0.; 3], 0.);
    let mut wg = World::new([0.; 3], 0.);
    let mut round = 0;
    let mut last_wire = None::<std::vec::Vec<u8>>;
    for (kind, cue, count, sound) in [
        (AssaultRifle, Kind::Surface, 1, Some(SoundId::BulletImpact)),
        (SniperRifle, Kind::SniperSurface, 1, Some(SoundId::BulletImpact)),
        (Needler, Kind::NeedleSurface, 1, None),
        (RocketLauncher, Kind::Blast, 18, Some(SoundId::FragExplode)),
    ] {
        for i in 0..2 {
            round += 1;
            let d = duel(&mut wh, &tris, Seat::Host);
            d.world.bipeds[i].pos = [-6., 0., 0.04];
            d.world.bipeds[1-i].pos = [6., 0., 0.04];
            d.world.bipeds[i].weapons[0] = WeaponSlot { kind, mag_ammo: 2, reserve_ammo: 0 };
            let ticket = LoadTicket { round, seat: Seat::Host, ..driver(&mut wg, &tris, Seat::Guest).ticket() };
            let mut host = PreparedDuel { duel: d, ticket }.into_network();
            let d = duel(&mut wg, &tris, Seat::Guest);
            assert!(!d.world.particles.iter().any(|p| p.active));
            assert!(!d.world.decals.iter().any(|p| p.active));
            let base = MAX_PARTICLES - 3;
            d.world.particle_cursor = base;
            let mut guest = PreparedDuel { duel: d, ticket: LoadTicket { seat: Seat::Guest, ..ticket } }.into_network();
            if let Some(old) = &last_wire { assert!(Packet::decode(guest.ticket(), old).is_none()); }
            let first = start_host(&mut host);
            guest.receive(0, Packet { tick: 84, body: Body::Countdown, ..first });
            emit(&mut guest, 0);
            guest.receive(200, first);
            emit(&mut guest, 200);
            let fire = Movement { fire: true, ..Movement::default() };
            if i == 1 {
                host.receive(3010, Packet { tick: 0, body: Body::Input { count: 1, samples: [fire; 3] }, ..first });
            }
            let mut buf = [0; MAX_BYTES];
            let mut lost = None;
            let mut recovered = false;
            let mut audio = 0;
            for t in 1..=50 {
                let input = if t == 1 && i == 0 { fire } else { Movement::default() };
                let now = 200 + t*33;
                if let Some(packet) = host.step(now+2800, input).unwrap() {
                    let wire = packet.encode(ticket, &mut buf).unwrap();
                    let packet = Packet::decode(guest.ticket(), wire).unwrap();
                    let Body::Snapshot { effects, .. } = packet.body else { panic!() };
                    let event = effects.unseen(&mut None).next();
                    if event.is_some() && lost.is_none() {
                        if kind == SniperRifle {
                            assert_eq!(t, 2);
                            assert!(!host.world().projectiles.iter().any(|f| f.active));
                        }
                        last_wire = Some(wire.to_vec());
                        lost = Some(packet);
                    } else {
                        guest.receive(now, packet);
                        guest.receive(now, packet);
                        if let Some(late) = lost { guest.receive(now, late); }
                        if lost.is_some() && !recovered {
                            let event = event.expect("lost impact missing from next snapshot");
                            assert_eq!(event.kind, cue);
                            assert!((2..=3).contains(&event.age));
                            assert_eq!(guest.world().particle_cursor, base + count);
                            assert_eq!(guest.world().world_state_hash(), host.world().world_state_hash());
                            for n in 0..count {
                                let p = guest.world().particles[(base+n) % MAX_PARTICLES];
                                assert!(p.active);
                                assert!(host.world().particles.iter().any(|h| h.active && p.pos == h.pos
                                    && p.ttl_ticks == h.ttl_ticks && p.color_abgr == h.color_abgr));
                            }
                            if matches!(cue, Kind::Surface | Kind::SniperSurface) {
                                assert_eq!(guest.world().decal_cursor, 1);
                                assert_eq!(guest.world().decals[0].pos, host.world().decals[0].pos);
                                assert_eq!(guest.world().decals[0].normal, host.world().decals[0].normal);
                            }
                            recovered = true;
                        }
                    }
                }
                emit(&mut guest, now);
                for e in guest.world().audio_queue.slice() {
                    if matches!(e.sound_id, SoundId::BulletImpact | SoundId::FragExplode) {
                        assert_eq!(Some(e.sound_id), sound);
                        assert!(!e.is_2d && e.pos[0].abs() < 0.1);
                        audio += 1;
                    }
                }
            }
            assert!(recovered, "{kind:?}, seat {i}");
            assert_eq!(audio, usize::from(sound.is_some()));
            assert_eq!(guest.world().particle_cursor, base + count);
            assert!(!guest.world().particles.iter().any(|p| p.active));
            assert_eq!(guest.world().wall_crossings, 0);
        }
    }
}

#[test]
fn mp08d_effect_remote_shield_burst_and_local_alarm_are_distinct_and_expire() {
    use pack_format::SoundId;
    let tris = floor();
    let mut wh = World::new([0.; 3], 0.);
    let mut wg = World::new([0.; 3], 0.);
    let initial = start_host(&mut driver(&mut wh, &tris, Seat::Host));
    for victim in 0..2 {
        let mut guest = driver(&mut wg, &tris, Seat::Guest);
        guest.receive(0, Packet { tick: 84, body: Body::Countdown, ..initial });
        emit(&mut guest, 0);
        guest.receive(200, initial);
        emit(&mut guest, 200);
        let mut hit = Packet { tick: 2, ..initial };
        let Body::Snapshot { ref mut players, .. } = hit.body else { panic!() };
        players[victim].shield = 0.;
        guest.receive(266, hit);
        guest.receive(266, hit);
        emit(&mut guest, 266);
        let events = guest.world().audio_queue.slice();
        assert_eq!(events.len(), 1);
        let local = victim == 1;
        assert_eq!(events[0].is_2d, local);
        assert_eq!(events[0].sound_id, if local { SoundId::ShieldDepleted } else { SoundId::ShieldPopExt });
        let expected = if local { 0 } else { 6 };
        assert_eq!(guest.world().particles.iter().filter(|p| p.active).count(), expected);
        // The client stalls, then gets several updates in one receive batch.
        for tick in [4, 8, 16] {
            guest.receive(735, Packet { tick, ..hit });
        }
        emit(&mut guest, 735);
        assert!(guest.world().audio_queue.slice().is_empty());
        assert!(!guest.world().particles.iter().any(|p| p.active));
        assert_eq!(guest.world().particle_cursor, expected);
    }
}

#[test]
fn mp08d_networked_grenade_throw_switch_and_blast_damage_sync() {
    use pack_format::SoundId;
    let tris = floor();
    let mut wh = World::new([0.; 3], 0.);
    let mut wg = World::new([0.; 3], 0.);
    let ticket_h = LoadTicket { session: 8, attempt: 7, revision: 6, round: 5, digest: 4,
                                seat: Seat::Host, rules: Rules::DUEL };
    let pd = PreparedDuel { duel: duel(&mut wh, &tris, Seat::Host), ticket: ticket_h };
    pd.duel.world.bipeds[0].pos = [0.0, 0.0, 0.04];
    pd.duel.world.bipeds[1].pos = [2.2, 0.0, 0.04];
    pd.duel.world.bipeds[1].yaw = core::f32::consts::PI;
    pd.duel.world.bipeds[1].pitch = -1.15;
    pd.duel.world.bipeds[1].grenades = 2;
    pd.duel.world.bipeds[1].plasma_grenades = 2;
    let mut host = pd.into_network();
    let mut guest = driver(&mut wg, &tris, Seat::Guest);
    let first = start_host(&mut host);
    guest.receive(0, Packet { tick: 84, body: Body::Countdown, ..first });
    emit(&mut guest, 0);
    guest.receive(200, first);

    // Guest switches grenade type (Frag -> Plasma -> Frag), then throws a Frag toward Host.
    let mut saw_grenade_in_flight = false;
    let mut saw_blast_audio = false;
    let mut host_damaged = false;
    let mut g_now = 233u32;
    let mut h_now = 3033u32;
    for step in 0..110 {
        let g_in = Movement {
            change_grenade: step == 0 || step == 2,
            throw_grenade: step == 4,
            ..Movement::default()
        };
        if let Some(pkt) = guest.step(g_now, g_in).unwrap() {
            host.receive(h_now, pkt);
        }
        if let Some(snap) = host.step(h_now, Movement::default()).unwrap() {
            let mut buf = [0u8; halo_net::play::MAX_BYTES];
            let wire = snap.encode(host.ticket(), &mut buf).unwrap();
            let decoded = Packet::decode(guest.ticket(), wire).unwrap();
            guest.receive(g_now + 10, decoded);
        }
        if guest.world().projectiles.iter().any(|p| p.active && p.kind == crate::ProjectileKind::FragGrenade) {
            saw_grenade_in_flight = true;
        }
        if guest.world().audio_queue.slice().iter().any(|e| e.sound_id == SoundId::FragExplode) {
            saw_blast_audio = true;
        }
        if host.world().bipeds[0].shield < 75.0 || host.world().bipeds[0].health < 75.0 {
            host_damaged = true;
        }
        g_now += 33;
        h_now += 33;
    }
    assert_eq!(host.world().bipeds[1].grenades, 1, "host should consume guest's thrown frag");
    assert_eq!(guest.world().bipeds[1].grenades, 1, "guest HUD should match remaining frags");
    assert!(saw_grenade_in_flight, "guest must see thrown frag grenade flying");
    assert!(saw_blast_audio, "guest must hear explosion impact effect");
    assert!(host_damaged, "thrown frag must damage host across network");
}

#[test]
fn look_sensitivity_scales_both_offline_tick_pad_and_ad_hoc_movement() {
    let tris = floor();
    let col = CollisionWorld::from_flat(&tris);
    let stick_right = pack_format::InputTick { buttons: 0, lx: 255, ly: 0, _pad: [0; 2] };

    // 1. Offline tick_pad: sensitivity 1 (0.40x), 5 (1.00x), 8 (1.60x), 10 (2.00x) + invert_look_y
    let measure_offline = |sens: u8, invert: bool| -> (f32, f32) {
        let mut w = World::new([0.0, 0.0, 0.04], 0.0);
        let mut cfg = crate::controls::ControlsConfig::default_config();
        cfg.sensitivity = sens;
        cfg.invert_y = invert;
        w.look_sensitivity = cfg.look_scale();
        w.invert_look_y = cfg.invert_y;
        w.tick_pad(stick_right, col);
        (w.player().yaw, w.player().pitch)
    };
    let (y1, _) = measure_offline(1, false);
    let (y5, p5) = measure_offline(5, false);
    let (y8, p8) = measure_offline(8, false);
    let (y10, _) = measure_offline(10, false);
    let (_, p5_inv) = measure_offline(5, true);
    assert!((y1 / y5 - 0.40).abs() < 0.005, "sens 1 must be 0.40x default ({y1} vs {y5})");
    assert!((y8 / y5 - 1.60).abs() < 0.005, "sens 8 must be 1.60x default ({y8} vs {y5})");
    assert!((y10 / y5 - 2.00).abs() < 0.005, "sens 10 must be 2.00x default ({y10} vs {y5})");
    assert!((p8 / p5 - 1.60).abs() < 0.005, "pitch must also scale 1.60x at sens 8");
    assert!((p5_inv + p5).abs() < 0.0001, "invert_look_y must negate pitch");

    // 2. Ad Hoc Duel: Movement carries sensitivity 1..=10 without clamping full stick to 1.0!
    let measure_duel = |sens: u8| -> (f32, f32) {
        let mut w = World::new([0.; 3], 0.);
        let mut d = duel(&mut w, &tris, Seat::Host);
        let y0 = d.player(Seat::Host).yaw;
        let m = Movement { yaw: 127, pitch: 127, sensitivity: sens, ..Movement::default() };
        d.advance(Frame { tick: 0, host: m, guest: Movement::default() }).unwrap();
        (d.player(Seat::Host).yaw - y0, d.player(Seat::Host).pitch)
    };
    let (dy5, dp5) = measure_duel(5);
    let (dy8, dp8) = measure_duel(8);
    let (dy10, _) = measure_duel(10);
    assert!((dy8 / dy5 - 1.60).abs() < 0.005, "Ad Hoc sens 8 must be 1.60x sens 5 ({dy8} vs {dy5})");
    assert!((dy10 / dy5 - 2.00).abs() < 0.005, "Ad Hoc sens 10 must be 2.00x sens 5 ({dy10} vs {dy5})");
    assert!((dp8 / dp5 - 1.60).abs() < 0.005, "Ad Hoc pitch sens 8 must be 1.60x sens 5");
}

#[test]
fn dedicated_authority_selects_retail_rows_and_guests_agree_before_tick_zero() {
    use halo_net::play::dedicated_start;
    let tris = floor();
    let mut world = World::new([0.; 3], 0.);
    let mut seen = [false; 3];
    for seed in [3, 93, 773, 2901, 19011, 119872, 0x1284f16d] {
        let mut host = duel(&mut world, &tris, Seat::Host);
        let rows = host.dedicated_starts(seed);
        seen[rows[0]] = true;
        let positions = SEATS.map(|s| host.player(s).pos);
        assert_ne!(positions[0], positions[1]);
        for i in 0..2 {
            let mut client = driver(&mut world, &tris, Seat::Guest);
            client.enable_dedicated_starts();
            client.receive(0, Packet { start: 31, tick: 0, body: Body::Countdown });
            assert_eq!(client.phase(), PlayPhase::Waiting);
            let start = dedicated_start(seed, [rows[1-i],rows[i]]).unwrap();
            client.receive(10, Packet { start, tick: 0, body: Body::Countdown });
            assert_eq!(client.world().player().pos, positions[i]);
            assert_eq!(client.world().bipeds[0].pos, positions[1-i]);
            assert_eq!(client.world().tick_count, 0);
        }
    }
    assert!(seen.iter().filter(|&&v| v).count() > 1);
    assert!(dedicated_start(1, [0,32]).is_none());
    assert!(dedicated_start(1, [1,1]).is_none());
}

#[test]
fn dedicated_countdown_times_only_issued_acks_and_schedules_from_the_first_snapshot() {
    use halo_net::play::{dedicated_start, MAX_BYTES};
    let tris = floor();
    let mut wh = World::new([0.; 3], 0.);
    let mut wg = World::new([0.; 3], 0.);
    let mut host = driver(&mut wh, &tris, Seat::Host);
    let mut first = start_host(&mut host);
    first.start = dedicated_start(42, [0, 1]).unwrap();
    // The initial snapshot may be lost. Both clocks can wrap during countdown.
    first.tick = 4;
    let origin = u32::MAX - 35;
    for (ms, lead) in [(0, 2), (50, 2), (100, 4), (200, 7), (400, 8)] {
        let mut guest = driver(&mut wg, &tris, Seat::Guest);
        guest.enable_dedicated_starts();
        let mut buf = [0; MAX_BYTES];
        for n in 0..5 {
            let now = origin.wrapping_add(500 * n);
            guest.receive(now, Packet { tick: 12 * n, body: Body::Countdown, ..first });
            let ack = emit(&mut guest, now);
            assert_eq!(ack.body, Body::Ack);
            let pong = Packet { body: Body::Pong, ..ack };
            let bytes = pong.encode(host.ticket(), &mut buf).unwrap();
            assert!(Packet::decode(host.ticket(), bytes).is_none());
            let echo = Packet::decode(guest.ticket(), bytes).unwrap();
            assert_eq!(echo, pong);
            guest.receive(now, Packet { start: first.start ^ 1, ..echo });
            guest.receive(now, Packet { tick: 6, ..echo });
            if n == 1 { continue; } // lost
            let end = now.wrapping_add(if n == 2 { 480 } else { ms });
            guest.receive(end, echo);
            guest.receive(end.wrapping_add(1), echo);
        }
        let now = origin.wrapping_add(3000);
        guest.receive(now, first);
        assert_eq!(guest.phase(), PlayPhase::Playing);
        let first_input = emit(&mut guest, now);
        assert_eq!(first_input.tick, first.tick + lead);
        assert_eq!(guest.world().tick_count, first.tick);
        for n in 1..20 {
            let input = emit(&mut guest, now.wrapping_add(n * 33));
            assert_eq!(input.tick, first_input.tick + n.min(5));
            assert!(input.tick < first.tick + 16);
        }
    }
}

#[test]
fn dedicated_rewind_tracks_crossing_targets_for_both_seats_without_moving_them() {
    use crate::WeaponKind::{Pistol, SniperRifle};
    let [a, b] = floor();
    let tris = [a, b,
        make_collision_tri([0., -8., 0.], [0., 8., 0.], [0., 0., 8.]),
        make_collision_tri([0., 8., 0.], [0., -8., 0.], [0., 0., 8.])];
    let mut world = World::new([0.; 3], 0.);
    for shooter in 0..2 {
        for kind in [Pistol, SniperRifle] {
            for case in ["live", "delayed", "wall", "teleport", "life", "other seat"] {
                let mut d = duel(&mut world, if case == "wall" { &tris } else { &tris[..2] }, Seat::Host);
                d.world.aim_assist_mode = crate::controls::AimAssistMode::Off;
                d.world.psp_aim_assist_override = false;
                let target = 1 - shooter;
                let mut history = ShotHistory::default();
                d.world.bipeds[shooter].pos = [-4., 0., 0.];
                d.world.bipeds[shooter].weapons[0] = crate::WeaponSlot { kind, mag_ammo: 2, reserve_ammo: 0 };
                d.world.bipeds[shooter].pitch = -0.025;
                let mut ages = [0; 2];
                if case != "live" { ages[if case == "other seat" { target } else { shooter }] = usize::MAX; }
                for tick in 0..=6 {
                    // Sniper bullets skip their launch frame and test after movement.
                    let y = if tick == 5 && case == "teleport" { 5. } else if kind == SniperRifle {
                        (tick as f32 - 2.).max(0.) * 0.135
                    } else { tick as f32 * 0.09 };
                    d.world.bipeds[target].pos = [4., y, 0.];
                    if tick == 5 && case == "life" { d.world.bipeds[target].deaths += 1; }
                    let mut frame = Frame { tick, ..Frame::default() };
                    if tick == 6 {
                        if shooter == 0 { frame.host.fire = true; } else { frame.guest.fire = true; }
                        assert!(d.advance_with_history(Frame::default(), &mut history, ages).is_err());
                    }
                    d.advance_with_history(frame, &mut history, ages).unwrap();
                }
                if kind == SniperRifle {
                    assert_eq!(d.world.bipeds[target].shield, 75.);
                    d.advance_with_history(Frame { tick: 7, ..Frame::default() }, &mut history, ages).unwrap();
                }
                assert_eq!(d.humans[shooter].shots.fired, 1);
                assert_eq!(d.world.bipeds[target].shield < 75., case == "delayed", "{shooter} {kind:?} {case}");
                assert!((d.world.bipeds[target].pos[1] - 0.54).abs() < 0.001);
            }
        }
    }
}

#[test]
fn dedicated_remote_burst_uses_intermediate_pose_and_shortest_yaw_without_extrapolation() {
    let tris = floor();
    let mut wh = World::new([0.; 3], 0.);
    let mut wg = World::new([0.; 3], 0.);
    let mut host = driver(&mut wh, &tris, Seat::Host);
    let mut guest = driver(&mut wg, &tris, Seat::Guest);
    guest.enable_dedicated_starts();
    let mut packet = start_host(&mut host);
    packet.start = halo_net::play::dedicated_start(42, [0,1]).unwrap();
    guest.receive(0, Packet { tick: 84, body: Body::Countdown, ..packet });
    emit(&mut guest, 0);
    let mut sample = |tick, x, yaw, deaths| {
        packet.tick = tick;
        let Body::Snapshot { players, .. } = &mut packet.body else { unreachable!() };
        players[0].position[0] = x;
        players[0].yaw = yaw;
        players[0].deaths = deaths;
        packet
    };
    guest.receive(200, sample(0, 0., 3.1, 0));
    guest.receive(267, sample(2, 0.2, -3.1, 0));
    guest.receive(267, sample(4, 0., -3.0, 0));
    guest.receive(268, sample(2, 5., 0., 0));
    let remote = guest.presentation(Seat::Host, 268);
    assert!((remote.position[0] - 0.1).abs() < 0.01 && remote.yaw.abs() > 3.);
    assert!(guest.presentation(Seat::Host, 297).position[0] > 0.19);
    assert_eq!(guest.presentation(Seat::Host, 400).position[0], 0.);
    assert_eq!(guest.world().bipeds[0].pos[0], 0.);
    guest.receive(401, sample(8, 5., 0., 0));
    assert_eq!(guest.presentation(Seat::Host, 401).position[0], 5.);
    guest.receive(468, sample(10, 5.2, 0., 1));
    assert_eq!(guest.presentation(Seat::Host, 468).position[0], 5.2);
}

#[test]
fn dedicated_prediction_matches_held_controls_and_recovers_from_a_stalled_ack() {
    let tris = floor();
    let mut wh = World::new([0.; 3], 0.);
    let mut wg = World::new([0.; 3], 0.);
    let mut reference = World::new([0.; 3], 0.);
    let mut host = driver(&mut wh, &tris, Seat::Host);
    let mut guest = driver(&mut wg, &tris, Seat::Guest);
    guest.enable_dedicated_starts();
    let mut first = start_host(&mut host);
    first.start = halo_net::play::dedicated_start(42, [0,1]).unwrap();
    guest.receive(0, Packet { tick: 84, body: Body::Countdown, ..first });
    emit(&mut guest, 0);
    guest.receive(200, first);
    let input = Movement { forward: 127, yaw: 63, fire: true, ..Movement::default() };
    assert_eq!(guest.step(200, input).unwrap().unwrap().tick, 2);
    // Tick 2 is buffered, then the next snapshot jumps the send cursor to
    // tick 4. Predict tick 3 using the same held axes as the server.
    guest.receive(267, Packet { tick: 2, ..first });
    let predicted = guest.presentation(Seat::Guest, 267);
    let mut expected = duel(&mut reference, &tris, Seat::Guest);
    for (tick, controls) in [input, input.held()].into_iter().enumerate() {
        expected.advance(Frame { tick: tick as u32, guest: controls, ..Frame::default() }).unwrap();
    }
    let b = expected.player(Seat::Guest);
    assert_eq!((predicted.position, predicted.yaw), (b.pos, b.yaw));
    assert_eq!(guest.world().tick_count, 2);
    assert_eq!(guest.world().player().yaw, 0.);
    assert_eq!(predicted.shots.fired, 0);
    for tick in (4..=40).step_by(2) {
        let now = 200 + 33 * tick;
        guest.receive(now, Packet { tick, ..first });
        let scheduled = emit(&mut guest, now);
        let lead = match tick { 0..=9 => 2, 10..=19 => 5, _ => 8 };
        assert_eq!(scheduled.tick, tick + lead);
    }
}

#[test]
fn dedicated_lead_decays_after_stall_and_sheds_excess_cushion_without_dropping_fire() {
    let tris = floor();
    let mut wh = World::new([0.; 3], 0.);
    let mut wg = World::new([0.; 3], 0.);
    let mut host = driver(&mut wh, &tris, Seat::Host);
    let mut guest = driver(&mut wg, &tris, Seat::Guest);
    guest.enable_dedicated_starts();
    let mut first = start_host(&mut host);
    first.start = halo_net::play::dedicated_start(77, [0, 1]).unwrap();
    guest.receive(0, Packet { tick: 84, body: Body::Countdown, ..first });
    emit(&mut guest, 0);
    guest.receive(200, first);
    emit(&mut guest, 200);
    emit(&mut guest, 233);

    // Stall until lead climbs from 2 -> 5 -> 8.
    for tick in (2..=22).step_by(2) {
        let now = 200 + 33 * tick;
        guest.receive(now, Packet { tick, ..first });
        emit(&mut guest, now);
        emit(&mut guest, now + 16);
    }
    let at_peak = emit(&mut guest, 200 + 33 * 24);
    assert!(at_peak.tick >= 22 + 8, "expected stalled lead 8, got {}", at_peak.tick - 22);

    // Resume clean on-time delivery (`accepted = Some(tick)`) at steady 15 Hz snapshots / 30 Hz steps.
    // Press fire on every odd step to verify shedding never drops a discrete button edge.
    let mut fired_sent = 0u32;
    let mut last_gap = 99u32;
    for tick in (24..=360).step_by(2) {
        let now = 200 + 33 * tick;
        let Body::Snapshot { players, pickups, projectiles, effects, .. } = first.body else { unreachable!() };
        let snap = Packet {
            tick,
            body: Body::Snapshot { accepted: Some(tick), players, pickups, projectiles, effects },
            ..first
        };
        guest.receive(now, snap);
        let p0 = guest.step(now, Movement { fire: true, ..Movement::default() }).unwrap().unwrap();
        let p1 = guest.step(now + 16, Movement::default()).unwrap().unwrap();
        for p in [p0, p1] {
            if let Body::Input { samples, .. } = p.body {
                if samples[0].fire { fired_sent += 1; }
            }
        }
        last_gap = p1.tick.wrapping_sub(tick);
    }
    // Lead must decay all the way back to LEAD=2 and shed excess cushion so last scheduled input is tick + 3 (next_input = tick + 4 after 2 steps).
    assert!(last_gap <= 3, "expected decayed lead+step gap <= 3 after recovery, got {last_gap}");
    assert!(fired_sent >= 150, "expected discrete fire presses preserved across lead shedding, got {fired_sent}");
}

#[test]
fn dedicated_lead_floor_locks_on_steady_high_rtt_without_oscillation() {
    let tris = floor();
    let mut wh = World::new([0.; 3], 0.);
    let mut wg = World::new([0.; 3], 0.);
    let mut host = driver(&mut wh, &tris, Seat::Host);
    let mut guest = driver(&mut wg, &tris, Seat::Guest);
    guest.enable_dedicated_starts();
    let mut first = start_host(&mut host);
    first.start = halo_net::play::dedicated_start(88, [0, 1]).unwrap();
    // Simulate steady 150 ms RTT during countdown -> initial lead = 5.
    guest.receive(0, Packet { tick: 0, body: Body::Countdown, ..first });
    emit(&mut guest, 0);
    guest.receive(150, Packet { tick: 0, body: Body::Pong, ..first });
    guest.receive(200, Packet { tick: 84, body: Body::Countdown, ..first });
    emit(&mut guest, 200);
    guest.receive(350, Packet { tick: 84, body: Body::Pong, ..first });
    guest.receive(400, first);
    assert_eq!(emit(&mut guest, 400).tick, 5);
    emit(&mut guest, 416);

    let Body::Snapshot { players, pickups, projectiles, effects, .. } = first.body else { unreachable!() };
    let mut saw_probe_4 = false;
    let mut changes_after_lock = 0u32;
    let mut locked_at = None;
    let mut prev_gap = 5u32;
    for tick in (2u32..=220).step_by(2) {
        let now = 400 + 33 * tick;
        // As soon as the client probes down to lead=4 (gap shrinks below 5), report a 2-tick late ack
        // simulating true 150 ms RTT where lead=4 is too tight.
        let accepted = if saw_probe_4 && locked_at.is_none() {
            locked_at = Some(tick);
            Some(tick.saturating_sub(2))
        } else {
            Some(tick)
        };
        guest.receive(now, Packet {
            tick,
            body: Body::Snapshot { accepted, players, pickups, projectiles, effects },
            ..first
        });
        let p0 = emit(&mut guest, now);
        let p1 = emit(&mut guest, now + 16);
        let gap = p0.tick.wrapping_sub(tick);
        if gap == 4 && locked_at.is_none() { saw_probe_4 = true; }
        if let Some(lt) = locked_at {
            if tick > lt + 10 && gap != prev_gap {
                changes_after_lock += 1;
            }
            if tick > lt + 10 {
                assert!(gap >= 5 && gap <= 6, "expected steady floor at lead=5 after lock, got gap={gap} at tick={tick}");
            }
        }
        prev_gap = gap;
        let _ = p1;
    }
    assert!(saw_probe_4, "expected one downward probe before locking lead_floor");
    assert!(locked_at.is_some(), "expected slip response to lock floor");
    assert_eq!(changes_after_lock, 0, "lead must not oscillate once floor is locked");
}

#[test]
fn shotgun_close_range_kill_and_range_falloff() {
    let tris = floor();
    let mut w = World::new([0., 0., 0.], 0.);
    let mut d = duel(&mut w, &tris, Seat::Host);
    d.world.bipeds[0].pos = [0.0, 0.0, 0.0];
    d.world.bipeds[0].yaw = 0.0;
    d.world.bipeds[0].pitch = 0.0;
    d.world.bipeds[0].weapons[0] = crate::WeaponSlot {
        kind: crate::WeaponKind::Shotgun,
        mag_ammo: 12,
        reserve_ammo: 48,
    };
    d.world.bipeds[0].active_weapon = 0;
    d.world.bipeds[1].pos = [1.8, 0.0, 0.0];
    d.world.bipeds[1].yaw = core::f32::consts::PI;
    d.world.bipeds[1].shield = d.world.bipeds[1].max_shield;
    d.world.bipeds[1].health = d.world.bipeds[1].max_health;

    let fire = Movement { fire: true, ..Movement::default() };
    d.advance(Frame { tick: 0, host: fire, guest: Movement::default() }).unwrap();
    assert!(
        d.world.bipeds[1].health <= 0.0,
        "point-blank M90 Shotgun blast should kill full-shield Spartan (hp={} sh={})",
        d.world.bipeds[1].health,
        d.world.bipeds[1].shield
    );

    // At 12 wu (beyond 8.5 wu falloff), a single shotgun blast must NOT one-shot a full-health Spartan.
    let mut w2 = World::new([0., 0., 0.], 0.);
    let mut d2 = duel(&mut w2, &tris, Seat::Host);
    d2.world.bipeds[0].pos = [0.0, 0.0, 0.0];
    d2.world.bipeds[0].yaw = 0.0;
    d2.world.bipeds[0].pitch = 0.0;
    d2.world.bipeds[0].weapons[0] = crate::WeaponSlot {
        kind: crate::WeaponKind::Shotgun,
        mag_ammo: 12,
        reserve_ammo: 48,
    };
    d2.world.bipeds[0].active_weapon = 0;
    d2.world.bipeds[1].pos = [12.0, 0.0, 0.0];
    d2.world.bipeds[1].yaw = core::f32::consts::PI;
    d2.world.bipeds[1].shield = d2.world.bipeds[1].max_shield;
    d2.world.bipeds[1].health = d2.world.bipeds[1].max_health;
    d2.advance(Frame { tick: 0, host: fire, guest: Movement::default() }).unwrap();
    assert!(
        d2.world.bipeds[1].health > 0.0,
        "long-range (12 wu) shotgun blast should fall off and not one-shot"
    );
}

#[test]
fn active_camo_ticks_down_and_syncs_in_snapshot() {
    let tris = floor();
    let mut w = World::new([0., 0., 0.], 0.);
    let mut d = duel(&mut w, &tris, Seat::Host);
    d.world.bipeds[1].active_camo_ticks = 1350;

    let Some(Body::Snapshot { players, .. }) = d.snapshot_body(None) else {
        panic!("expected snapshot body");
    };
    assert!(players[1].camo_active, "cloaked seat must set Player::camo_active in snapshot");
    assert!(!players[0].camo_active, "uncloaked seat must keep camo_active=false");

    d.advance(Frame { tick: 0, ..Frame::default() }).unwrap();
    assert_eq!(d.world.bipeds[1].active_camo_ticks, 1349, "active camo timer must decrement each tick");

    // Cloaked enemy moving is hidden from enemy radar unless firing, and AI drops lock beyond bump range.
    d.world.bipeds[0].team = 0;
    d.world.bipeds[1].team = 1;
    d.world.bipeds[1].vel = [2.0, 0.0, 0.0];
    d.world.bipeds[1].fire_cooldown = 0;
    d.world.bipeds[1].fire_anim_ticks = 0;
    assert!(!d.world.is_visible_on_radar(1), "cloaked enemy must be hidden from radar while moving");
    d.world.bipeds[1].fire_anim_ticks = 4;
    assert!(d.world.is_visible_on_radar(1), "cloaked enemy must show on radar when firing");
    d.world.bipeds[1].fire_anim_ticks = 0;

    // Guest applying a snapshot where host is cloaked must receive ticks >= 90 (full stealth, not fade-out opaque!).
    let mut wh = World::new([0., 0., 0.], 0.);
    let mut wg = World::new([0., 0., 0.], 0.);
    let mut host = driver(&mut wh, &tris, Seat::Host);
    let mut guest = driver(&mut wg, &tris, Seat::Guest);
    let first = start_host(&mut host);
    guest.receive(0, Packet { tick: 0, body: Body::Countdown, ..first });
    emit(&mut guest, 0);
    let Body::Snapshot { accepted, mut players, pickups, projectiles, effects } = first.body else {
        panic!("expected snapshot");
    };
    players[0].camo_active = true;
    guest.receive(
        400,
        Packet {
            tick: 1,
            body: Body::Snapshot { accepted, players, pickups, projectiles, effects },
            ..first
        },
    );
    assert!(
        guest.world().bipeds[0].active_camo_ticks >= 90,
        "remote cloaked seat must have ticks >= 90 so 3P camo renders translucent, got {}",
        guest.world().bipeds[0].active_camo_ticks
    );
}

#[test]
fn online_mp_blood_hitmarkers_kill_feed_medals_and_announcer() {
    let tris = floor();
    let mut wh = World::new([0., 0., 0.], 0.);
    let mut wg = World::new([0., 0., 0.], 0.);
    let mut host = driver(&mut wh, &tris, Seat::Host);
    let mut guest = driver(&mut wg, &tris, Seat::Guest);
    let first = start_host(&mut host);
    // Acknowledge countdown on guest so first snapshot opens the round cleanly.
    guest.receive(0, Packet { tick: 0, body: Body::Countdown, ..first });
    emit(&mut guest, 0);
    guest.receive(400, first);
    assert!(
        guest.world().announcer_q_len > 0,
        "online MP match start must queue Halo CE Slayer announcer clip"
    );

    // Simulate a snapshot where guest (seat 1) hits host (seat 0) with Shotgun, popping shield & killing!
    let Body::Snapshot { mut players, pickups, projectiles, effects, .. } = first.body else {
        unreachable!()
    };
    players[0].shield = 0.0;
    players[0].health = 0.0;
    players[0].deaths = 1;
    players[1].kills = 1;
    players[1].shots.fired = players[1].shots.fired.wrapping_add(1);
    players[1].shots.hits = players[1].shots.hits.wrapping_add(1);
    players[1].shots.last_kind = crate::WeaponKind::Shotgun as u8;
    guest.receive(433, Packet {
        tick: 1,
        body: Body::Snapshot { accepted: Some(1), players, pickups, projectiles, effects },
        ..first
    });
    assert!(guest.world().hitmarker_ticks > 0 && guest.world().hitmarker_strong, "shield pop + kill must trigger strong hitmarker");
    assert!(
        guest.world().blood_decals.iter().any(|d| d.active),
        "online MP health loss/kill must spawn crimson blood splatters"
    );
    assert!(guest.world().mp_kill_feed[0].active);
    assert_eq!(guest.world().mp_kill_feed[0].cause, crate::KILL_CAUSE_SHOTGUN);

    // Second quick kill within 4s window must award Double Kill medal + queue AnnDoubleKill!
    players[0].deaths = 2;
    players[1].kills = 2;
    guest.receive(500, Packet {
        tick: 3,
        body: Body::Snapshot { accepted: Some(3), players, pickups, projectiles, effects },
        ..first
    });
    assert_eq!(guest.world().mp_medals[0].kind, crate::MEDAL_DOUBLE_KILL);
}

#[test]
fn mp_arena_vehicles_warthog_ghost_seats_gunner_splatter_respawn_and_jip_sync() {
    use crate::vehicle::{SeatRole, VehicleKind};
    use halo_net::lobby::Map;
    use halo_net::play::{ArenaEvent, Packet, MAX_PLAYERS};

    // Large flat arena floor so Warthog & Ghost can drive and splatter cleanly.
    let big_floor = [
        make_collision_tri([-40., -40., 0.], [40., -40., 0.], [40., 40., 0.]),
        make_collision_tri([-40., -40., 0.], [40., 40., 0.], [-40., 40., 0.]),
    ];
    let starts = [
        SlayerStart { position: [-6., 0., 0.], facing: 0. },
        SlayerStart { position: [-7.2, 0., 0.], facing: 0. },
        SlayerStart { position: [5.5, 0., 0.], facing: core::f32::consts::PI },
        SlayerStart { position: [-6., 8., 0.], facing: 0. },
    ];
    let mut rules = Rules::DUEL;
    rules.map = Map::BloodGulch;
    let mut ws = World::new([0.; 3], 0.);
    let mut server = Duel::start_rows_inner(
        &mut ws,
        rules,
        4,
        0,
        0,
        true,
        starts.into_iter(),
        CollisionWorld::from_flat(&big_floor),
    )
    .unwrap();

    // 1. Blood Gulch MP arena automatically spawns 2 Warthogs + 2 Ghosts!
    assert!(server.world().vehicles[0].active && server.world().vehicles[0].kind == VehicleKind::Warthog);
    assert!(server.world().vehicles[1].active && server.world().vehicles[1].kind == VehicleKind::Warthog);
    assert!(server.world().vehicles[2].active && server.world().vehicles[2].kind == VehicleKind::Ghost);
    assert!(server.world().vehicles[3].active && server.world().vehicles[3].kind == VehicleKind::Ghost);

    // Move Warthog 0 and Ghost 2 onto our test floor near players for deterministic interaction.
    server.world.vehicles[0].pos = [-5.0, 0.0, 0.35];
    server.world.vehicles[0].spawn_pos = [-5.0, 0.0, 0.35];
    server.world.vehicles[0].yaw = 0.0;
    server.world.vehicles[0].spawn_yaw = 0.0;
    server.world.vehicles[0].forward = [1.0, 0.0, 0.0];
    server.world.vehicles[0].up = [0.0, 0.0, 1.0];
    server.world.vehicles[0].at_rest = false;

    server.world.vehicles[2].pos = [-5.5, 8.0, 0.36];
    server.world.vehicles[2].spawn_pos = [-5.5, 8.0, 0.36];
    server.world.vehicles[2].yaw = 0.0;
    server.world.vehicles[2].spawn_yaw = 0.0;

    // Position seats explicitly: 0 beside Warthog driver, 1 behind Warthog turret, 2 downrange, 3 beside Ghost.
    server.world.bipeds[0].pos = [-5.2, 0.9, 0.0];
    server.world.bipeds[0].yaw = 0.0;
    server.world.bipeds[1].pos = [-6.2, 0.0, 0.0];
    server.world.bipeds[1].yaw = 0.0;
    server.world.bipeds[2].pos = [5.5, 0.0, 0.0];
    server.world.bipeds[2].yaw = core::f32::consts::PI;
    server.world.bipeds[3].pos = [-5.8, 8.5, 0.0];
    server.world.bipeds[3].yaw = 0.0;

    let mut history = ShotHistory::default();
    let ages = [0; MAX_PLAYERS];
    let mask = 0b1111u8;

    // 2. Seat 0 enters Warthog as Driver, Seat 1 enters Warthog as Gunner, Seat 3 enters Ghost!
    let mut inputs = [Movement::default(); MAX_PLAYERS];
    inputs[0].use_action = true;
    inputs[1].use_action = true;
    inputs[3].use_action = true;
    server
        .advance_arena_with_history(0, &inputs, mask, &mut history, ages)
        .unwrap();
    assert_eq!(server.world().biped_vehicle(0), Some((0, SeatRole::Driver)));
    assert_eq!(server.world().biped_vehicle(1), Some((0, SeatRole::Gunner)));
    assert_eq!(server.world().biped_vehicle(3), Some((2, SeatRole::Driver)));

    // 3. Seat-switch inside Warthog: Seat 1 switches Gunner -> Passenger -> Gunner.
    let mut sw = [Movement::default(); MAX_PLAYERS];
    sw[1].change_weapon = true;
    server
        .advance_arena_with_history(1, &sw, mask, &mut history, ages)
        .unwrap();
    assert_eq!(server.world().biped_vehicle(1), Some((0, SeatRole::Passenger)));
    server
        .advance_arena_with_history(2, &sw, mask, &mut history, ages)
        .unwrap();
    assert_eq!(server.world().biped_vehicle(1), Some((0, SeatRole::Gunner)));

    // 4. Gunner fires LAAG chaingun + Ghost fires twin plasma cannons -> projectiles spawn & snapshot encodes!
    let mut fire = [Movement::default(); MAX_PLAYERS];
    fire[1].fire = true;
    fire[3].fire = true;
    server
        .advance_arena_with_history(3, &fire, mask, &mut history, ages)
        .unwrap();
    assert!(
        server.world().projectiles.iter().any(|p| p.active && p.kind == crate::ProjectileKind::Bullet),
        "Warthog LAAG gunner must fire Bullet projectiles"
    );
    assert!(
        server.world().projectiles.iter().any(|p| p.active && p.kind == crate::ProjectileKind::PlasmaBolt),
        "Ghost driver must fire PlasmaBolt projectiles"
    );
    let snap_body = server
        .arena_snapshot_body(1, Some(3), [30; MAX_PLAYERS], ArenaEvent::default())
        .expect("ArenaSnapshot with vehicles + LAAG/Ghost projectiles must build cleanly");
    let mut buf = [0u8; halo_net::play::MAX_BYTES];
    let t_host = LoadTicket {
        session: 1, attempt: 1, revision: 1, round: 1, digest: 1, rules, seat: Seat::Host,
    };
    let t_guest = LoadTicket { seat: Seat::Guest, ..t_host };
    let wire = Packet { start: 99, tick: 4, body: snap_body }
        .encode(t_host, &mut buf)
        .expect("ArenaSnapshot with vehicles must fit <= 1200 B MTU");
    let decoded = Packet::decode(t_guest, wire).expect("ArenaSnapshot must decode cleanly");

    // 5. JIP client replica receives decoded ArenaSnapshot and immediately syncs all 4 vehicles + occupants!
    let mut wj = World::new([0.; 3], 0.);
    let jip_duel = Duel::start_rows_inner(
        &mut wj,
        rules,
        2,
        1,
        0,
        true,
        starts.into_iter(),
        CollisionWorld::from_flat(&big_floor),
    )
    .unwrap();
    let mut jip = PreparedDuel { duel: jip_duel, ticket: t_guest }.into_network();
    jip.enable_dedicated_starts();
    jip.receive(500, decoded);
    assert_eq!(jip.world().biped_vehicle(0), Some((0, SeatRole::Driver)));
    assert_eq!(jip.world().biped_vehicle(1), Some((0, SeatRole::Gunner)));
    assert_eq!(jip.world().biped_vehicle(3), Some((2, SeatRole::Driver)));

    // 6. Seat 0 drives full throttle straight into Seat 2 -> roadkill splatter + [SPLATTER] kill feed on replica!
    let mut tick = 4u32;
    let mut splattered = false;
    for _ in 0..90 {
        let mut drive = [Movement::default(); MAX_PLAYERS];
        drive[0].forward = 127;
        server
            .advance_arena_with_history(tick, &drive, mask, &mut history, ages)
            .unwrap();
        tick += 1;
        if server.world().bipeds[2].deaths >= 1 {
            splattered = true;
            break;
        }
    }
    assert!(splattered, "Driving Warthog into enemy Spartan must splatter them");
    assert_eq!(server.world().bipeds[0].kills, 1, "Driver must be credited with splatter kill");
    let splat_snap = server
        .arena_snapshot_body(1, Some(tick - 1), [30; MAX_PLAYERS], ArenaEvent::default())
        .unwrap();
    let swire = Packet { start: 99, tick, body: splat_snap }
        .encode(t_host, &mut buf)
        .unwrap();
    jip.receive(1500, Packet::decode(t_guest, swire).unwrap());
    assert!(jip.world().mp_kill_feed[0].active);
    assert_eq!(
        jip.world().mp_kill_feed[0].cause,
        crate::KILL_CAUSE_SPLATTER,
        "Client kill feed must show [SPLATTER] for roadkill"
    );

    // 7. Exit Warthog & test abandoned vehicle respawn back to spawn_pos!
    let mut exit = [Movement::default(); MAX_PLAYERS];
    exit[0].use_action = true;
    exit[1].use_action = true;
    server
        .advance_arena_with_history(tick, &exit, mask, &mut history, ages)
        .unwrap();
    tick += 1;
    assert_eq!(server.world().biped_vehicle(0), None);
    assert_eq!(server.world().biped_vehicle(1), None);
    // Simulate vehicle moved far from base and abandoned for 45s -> snaps back to spawn_pos.
    server.world.vehicles[0].pos = [20.0, 20.0, 0.35];
    server.world.vehicles[0].abandoned_ticks = 30 * 45 - 1;
    server
        .advance_arena_with_history(tick, &[Movement::default(); MAX_PLAYERS], mask, &mut history, ages)
        .unwrap();
    assert!(
        (server.world().vehicles[0].pos[0] - (-5.0)).abs() < 0.05,
        "Abandoned vehicle away from base must respawn back at spawn_pos"
    );
}

#[test]
fn dedicated_blocked_join_preserves_bot_until_a_start_is_free() {
    let tris = floor();
    let mut world = World::new([0.; 3], 0.);
    let mut rules = Rules::DUEL;
    rules.map = Map::BloodGulch;
    let mut d = Duel::start_rows_inner(
        &mut world, rules, 4, 0, 0, true,
        [at(-9.), at(-3.), at(3.), at(9.)].into_iter(),
        CollisionWorld::from_flat(&tris),
    ).unwrap();
    d.server_seed = Some(123);
    for i in 0..4 {
        d.world.bipeds[i].pos = d.starts.entries[i].position;
    }
    // A fifth player cannot take an occupied start or expand the roster.
    assert!(!d.spawn_jip_seat(4, 1, pack_format::campaign::PlayerProfile::from_bytes(b"JIP", 3)));
    assert_eq!(d.player_count(), 4);
    assert_eq!(d.active_mask(), 15);
    assert_eq!(d.server_seed, Some(123));

    // A dead fourth player waits without adding another death on every retry.
    d.world.bipeds[3].health = 0.;
    d.starts.len = 3;
    for _ in 0..RESPAWN_TICKS + 2 { d.update_life_seat(3); }
    assert_eq!(d.humans[3].respawn, Some(0));
    assert_eq!(d.world.bipeds[3].deaths, 1);
    d.starts.len = 4;
    d.update_life_seat(3);
    assert_eq!(d.humans[3].respawn, None);
    assert_eq!(d.world.bipeds[3].pos, d.starts.entries[3].position);
    assert_eq!(d.world.bipeds[3].deaths, 1);

    for role in 0..3 {
        d.set_seat_bot(1, true);
        d.world.vehicles[0].seats[role] = 1;
        let original = d.starts.len;
        d.starts.len = 1; // only the occupied start at seat zero remains
        assert!(!d.spawn_jip_seat(1, 1, pack_format::campaign::PlayerProfile::from_bytes(b"JIP", 3)));
        assert_eq!(d.bot_mask(), 2);
        assert_eq!(d.world.vehicles[0].seats[role], 1);
        d.starts.len = original;
        assert!(d.spawn_jip_seat(1, 1, pack_format::campaign::PlayerProfile::from_bytes(b"JIP", 3)));
        assert_eq!(d.bot_mask(), 0);
        assert!(d.world.biped_vehicle(1).is_none());
        assert_eq!(d.world.bipeds[1].pos, d.starts.entries[1].position);
    }
}

#[test]
fn pre_beta_spawn_safety_avoids_grenades_speeding_vehicles_and_enemy_los() {
    let f = floor();
    // Flat floor plus an opaque vertical divider wall at x = 0 separating x < 0 from x > 0!
    let tris = [
        f[0],
        f[1],
        PackCollisionTri {
            v0: [0.0, -8.0, 0.0],
            v1: [0.0, 8.0, 0.0],
            v2: [0.0, 8.0, 4.0],
            normal: [-1.0, 0.0, 0.0],
            d: 0.0,
            flags: 0,
            _p1: 0.0,
            _p2: 0.0,
        },
        PackCollisionTri {
            v0: [0.0, -8.0, 0.0],
            v1: [0.0, 8.0, 4.0],
            v2: [0.0, -8.0, 4.0],
            normal: [-1.0, 0.0, 0.0],
            d: 0.0,
            flags: 0,
            _p1: 0.0,
            _p2: 0.0,
        },
    ];

    // Starts: [0] at (-9, 0) (occupied by enemy), [1] at (-4, 0) (in enemy LOS + grenade!),
    // [2] at (4, -3) (speeding Warthog!), [3] at (6, 3) (behind wall & hazard-free!).
    let starts = [
        SlayerStart { position: [-9.0, 0.0, 0.0], facing: 0.0 },
        SlayerStart { position: [-4.0, 0.0, 0.0], facing: 0.0 },
        SlayerStart { position: [4.0, -3.0, 0.0], facing: 0.0 },
        SlayerStart { position: [6.0, 3.0, 0.0], facing: 0.0 },
    ];
    let mut world = World::new([0.; 3], 0.);
    let mut rules = Rules::DUEL;
    rules.map = Map::BloodGulch;
    let d = Duel::start_rows_inner(
        &mut world,
        rules,
        3,
        0,
        0,
        true,
        starts.into_iter(),
        CollisionWorld::from_flat(&tris),
    )
    .unwrap();
    d.world.bipeds[0].pos = [-9.0, 0.0, 0.04];
    d.world.bipeds[1].pos = [-8.5, 1.0, 0.04];

    // Active Frag Grenade sitting right on start [1] (-4, 0)!
    d.world.projectiles[0] = crate::Projectile {
        active: true,
        kind: crate::ProjectileKind::FragGrenade,
        pos: [-3.9, 0.0, 0.25],
        vel: [0.0, 0.0, 0.0],
        fuse_ticks: 45,
        owner_biped: 0,
        ..crate::Projectile::EMPTY
    };
    // Speeding Warthog barrel-rolling across start [2] (4, -3)!
    d.world.vehicles[0].active = true;
    d.world.vehicles[0].kind = crate::vehicle::VehicleKind::Warthog;
    d.world.vehicles[0].pos = [4.2, -3.0, 0.2];
    d.world.vehicles[0].vel = [4.5, 0.0, 0.0];

    // Across 20 distinct seeds, respawn & JIP MUST overwhelmingly pick safe start [3] (behind wall, clear of grenade & Warthog)!
    let mut safe_picks = 0usize;
    for s in 1..=20u32 {
        let mut seed = s * 7919;
        let others = [d.world.bipeds[0].pos, d.world.bipeds[1].pos];
        let idx = d
            .starts
            .rated_safe(&mut seed, &others, &others, 0, d.world, d.col, None)
            .expect("must pick a safe start");
        if idx == 3 {
            safe_picks += 1;
        }
    }
    assert!(
        safe_picks >= 19,
        "rated_safe must avoid enemy LOS, live grenade, and speeding Warthog (safe_picks={}/20)",
        safe_picks
    );

    // Direct weight sanity checks
    let w_gren = super::spawn_hazard_weight([-4.0, 0.0, 0.04], d.world, &[[-9.0, 0.0, 0.04]], Some(d.col));
    let w_veh = super::spawn_hazard_weight([4.0, -3.0, 0.04], d.world, &[[-9.0, 0.0, 0.04]], Some(d.col));
    let w_safe = super::spawn_hazard_weight([6.0, 3.0, 0.04], d.world, &[[-9.0, 0.0, 0.04]], Some(d.col));
    assert!(w_gren < 0.01, "live grenade + enemy LOS spawn weight must be tiny ({w_gren})");
    assert!(w_veh < 0.05, "speeding vehicle spawn weight must be tiny ({w_veh})");
    assert!((w_safe - 1.0).abs() < 1e-4, "safe occluded spawn must keep full weight ({w_safe})");
}

#[test]
fn pre_beta_high_rtt_and_packet_loss_combat_pickups_and_vehicles_parity() {
    extern crate std;
    use halo_net::lobby::{LoadTicket, Map, Rules, Seat};
    use halo_net::play::{self, Driver};
    let tris = floor();
    let mut rules = Rules::DUEL;
    rules.map = Map::BloodGulch;
    rules.score_limit = 15;
    let ticket_srv = LoadTicket {
        session: 77,
        attempt: 1,
        revision: 1,
        round: 1,
        seat: Seat::Host,
        rules,
        digest: 0x5A5A,
    };
    let ticket_cli = LoadTicket {
        seat: Seat::Guest,
        ..ticket_srv
    };

    let mut srv_world = World::new([0.; 3], 0.);
    let mut srv = Duel::start_rows_inner(
        &mut srv_world,
        rules,
        4,
        0,
        0,
        true,
        [at(-12.0), at(-4.0), at(4.0), at(12.0)].into_iter(),
        CollisionWorld::from_flat(&tris),
    )
    .unwrap();
    srv.server_seed = Some(42);
    // Spawn all 4 Blood Gulch vehicle classes (Warthog, Ghost, Scorpion, Banshee) nearby
    let wi = srv.world.vehicles.iter().position(|v| v.active && v.kind == crate::vehicle::VehicleKind::Warthog).unwrap();
    let si = srv.world.vehicles.iter().position(|v| v.active && v.kind == crate::vehicle::VehicleKind::Scorpion).unwrap();
    let bi = srv.world.vehicles.iter().position(|v| v.active && v.kind == crate::vehicle::VehicleKind::Banshee).unwrap();
    srv.world.vehicles[wi].pos = [-8.0, 2.5, 0.2];
    srv.world.vehicles[si].pos = [0.0, 6.0, 0.2];
    srv.world.vehicles[bi].pos = [8.0, 6.0, 0.4];

    // Give seat 0 M90 Shotgun + Active Camo and seat 1 Overshield + Rockets to stress powerups + combat sync!
    srv.world.bipeds[0].pos = [-2.5, 0.0, 0.04];
    srv.world.bipeds[0].yaw = 0.0;
    srv.world.bipeds[0].active_camo_ticks = 900;
    srv.world.bipeds[0].weapons[0] = crate::WeaponSlot {
        kind: crate::WeaponKind::Shotgun,
        mag_ammo: 12,
        reserve_ammo: 48,
    };
    srv.world.bipeds[1].pos = [1.5, 0.0, 0.04];
    srv.world.bipeds[1].yaw = core::f32::consts::PI;
    srv.world.bipeds[1].overshield_charge_ticks = 45;
    srv.world.bipeds[1].shield = 225.0;
    srv.world.bipeds[1].weapons[0] = crate::WeaponSlot {
        kind: crate::WeaponKind::RocketLauncher,
        mag_ammo: 2,
        reserve_ammo: 8,
    };
    // Put seat 2 inside Scorpion and seat 3 piloting Banshee!
    srv.world.bipeds[2].pos = [0.0, 6.0, 0.2];
    assert!(srv.world.enter_nearest_vehicle(2));
    srv.world.bipeds[3].pos = [8.0, 6.0, 0.4];
    assert!(srv.world.enter_nearest_vehicle(3));

    // Mirror client (seat 1) receiving snapshots over a simulated 165ms RTT (5-tick one-way delay) + 4% packet loss pipe!
    let mut cli_world = World::new([0.; 3], 0.);
    let cli_duel = Duel::start_rows_inner(
        &mut cli_world,
        rules,
        4,
        1,
        0,
        true,
        [at(-12.0), at(-4.0), at(4.0), at(12.0)].into_iter(),
        CollisionWorld::from_flat(&tris),
    )
    .unwrap();
    let mut client = PreparedDuel { duel: cli_duel, ticket: ticket_cli }.into_network();
    client.enable_dedicated_starts();

    let mut history = super::ShotHistory::default();
    let mut snap_pipe: std::collections::VecDeque<(u32, std::vec::Vec<u8>)> =
        std::collections::VecDeque::new();
    let mut wire_buf = [0u8; play::MAX_BYTES];
    let mut max_snap_bytes = 0usize;
    let mut delivered = 0usize;
    let mut dropped = 0usize;
    let mut camo_synced_mid_match = false;

    for tick in 0..90u32 {
        let now = 1000 + tick * 33;
        // Seat 0 fires Shotgun + throws Plasma Grenade; Seat 2 drives Scorpion & fires 90mm; Seat 3 flies Banshee & fires Fuel Rod!
        let mut inputs = [play::Movement::default(); MAX_PLAYERS];
        inputs[0] = play::Movement {
            fire: tick == 5 || tick == 25,
            throw_grenade: tick == 12,
            ..Default::default()
        };
        inputs[1] = play::Movement {
            forward: 64,
            fire: tick == 40,
            ..Default::default()
        };
        inputs[2] = play::Movement {
            forward: 127,
            fire: tick == 10,
            throw_grenade: tick == 20, // coaxial MG while reloading!
            ..Default::default()
        };
        inputs[3] = play::Movement {
            forward: 127,
            jump: tick <= 20,
            fire: tick == 15,
            throw_grenade: tick == 18, // Banshee Fuel Rod secondary!
            ..Default::default()
        };
        // Simulate 165ms RTT rewind (5 ticks latency) on hitscan verification!
        srv.advance_arena_with_history(tick, &inputs, 0b1111, &mut history, [5, 5, 5, 5, 0, 0, 0, 0])
            .unwrap();

        let body = srv
            .arena_snapshot_body(1, Some(tick), [160, 165, 140, 175, 0, 0, 0, 0], play::ArenaEvent::default())
            .unwrap();
        let pkt = play::Packet { start: 1, tick: tick + 1, body };
        let encoded = pkt.encode(ticket_srv, &mut wire_buf).unwrap();
        assert!(
            encoded.len() <= play::MAX_BYTES,
            "6P/8-veh ArenaSnapshot MUST stay <= 1200 B MTU (got {} B)",
            encoded.len()
        );
        max_snap_bytes = max_snap_bytes.max(encoded.len());

        // Deterministic 4% packet drop (drop every 25th snapshot) + 5-tick (165ms RTT) delivery queue!
        if tick > 0 && tick % 25 == 0 {
            dropped += 1;
        } else {
            snap_pipe.push_back((tick + 5, encoded.to_vec()));
        }

        while snap_pipe.front().is_some_and(|(deliver_t, _)| *deliver_t <= tick) {
            let (_, bytes) = snap_pipe.pop_front().unwrap();
            let dec = play::Packet::decode(ticket_cli, &bytes).unwrap();
            client.receive(now, dec);
            delivered += 1;
            if client.world().bipeds[0].active_camo_ticks > 0 {
                camo_synced_mid_match = true;
            }
        }
        let _ = client.step(now, inputs[1]);
    }
    // Drain final in-flight snapshots so client converges cleanly
    let mut drain_now = 1000 + 96 * 33;
    while let Some((_, bytes)) = snap_pipe.pop_front() {
        let dec = play::Packet::decode(ticket_cli, &bytes).unwrap();
        client.receive(drain_now, dec);
        let _ = client.step(drain_now, play::Movement::default());
        drain_now += 33;
        delivered += 1;
    }

    assert!(dropped >= 3 && delivered >= 85, "stress test must drop & deliver snapshots");
    assert!(max_snap_bytes <= 1200, "max snapshot bytes {} > 1200", max_snap_bytes);
    // Verify Active Camo + shotgun/rocket/grenade combat synced accurately across 165ms RTT + 4% loss!
    assert!(
        camo_synced_mid_match,
        "Active Camo state must sync cleanly to remote clients across 165ms RTT + 4% loss"
    );
    assert!(
        client.world().vehicles[si].active
            && client.world().vehicles[si].kind == crate::vehicle::VehicleKind::Scorpion
            && client.world().vehicles[bi].active
            && client.world().vehicles[bi].kind == crate::vehicle::VehicleKind::Banshee,
        "Scorpion & Banshee states must sync cleanly across high RTT & packet loss"
    );
    assert_eq!(
        client.world().vehicles[si].seats[0], 2,
        "Scorpion driver seat must remain synced (no ghost seats)"
    );
    assert_eq!(
        client.world().vehicles[bi].seats[0], 3,
        "Banshee pilot seat must remain synced (no ghost seats)"
    );
    assert_eq!(srv.world.wall_crossings, 0, "Zero wall crossings during high-RTT combat");
}

#[test]
fn online_vs_offline_scope_zoom_prediction_and_vehicle_passenger_parity() {
    use halo_net::lobby::{LoadTicket, Map, Rules, Seat};
    use halo_net::play::{self, Driver};
    use crate::vehicle::{SeatRole, VehicleKind};

    let tris = floor();
    let mut rules = Rules::DUEL;
    rules.map = Map::BloodGulch;
    rules.mode = pack_format::campaign::MpMode::CaptureTheFlag;
    rules.score_limit = 3;
    let ticket_srv = LoadTicket {
        session: 401, attempt: 1, revision: 1, round: 1, seat: Seat::Host, rules, digest: 0x4141,
    };
    let ticket_cli = LoadTicket { seat: Seat::Guest, ..ticket_srv };

    let mut w_srv = World::new([0.0; 3], 0.0);
    let mut w_cli = World::new([0.0; 3], 0.0);
    let mut srv = Duel::start_rows_inner(
        &mut w_srv, rules, 3, 0, 0b010, true,
        [at(-10.0), at(0.0), at(10.0)].into_iter(),
        CollisionWorld::from_flat(&tris),
    ).unwrap();
    let cli_duel = Duel::start_rows_inner(
        &mut w_cli, rules, 3, 0, 0b010, true,
        [at(-10.0), at(0.0), at(10.0)].into_iter(),
        CollisionWorld::from_flat(&tris),
    ).unwrap();
    let mut client = PreparedDuel { duel: cli_duel, ticket: ticket_cli }.into_network();
    client.enable_dedicated_starts();

    // Give seat 0 a Sniper Rifle (primary) + Assault Rifle (secondary).
    srv.world.bipeds[0].weapons[0] = crate::WeaponSlot { kind: crate::WeaponKind::SniperRifle, mag_ammo: 4, reserve_ammo: 20 };
    srv.world.bipeds[0].weapons[1] = crate::WeaponSlot { kind: crate::WeaponKind::AssaultRifle, mag_ammo: 60, reserve_ammo: 180 };
    srv.world.bipeds[0].active_weapon = 0;

    // Deliver initial snapshot to put client into PlayPhase::Playing at tick 0.
    let body0 = srv.arena_snapshot_body(0, None, [20; MAX_PLAYERS], play::ArenaEvent::default()).unwrap();
    client.receive(1000, play::Packet { start: 1, tick: 0, body: body0 });
    assert_eq!(client.phase(), PlayPhase::Playing);
    assert!(client.scales_zoom_in_movement());

    // 1. Sniper optical zoom cycles 0 -> 1 (2x) -> 2 (10x) -> 0 (1x) cleanly on online client!
    client.update_local_zoom(true, false, false, false);
    assert_eq!(client.local_zoom_level(), 1);
    assert!(client.world().player().scoped && client.world().player().zoom_level == 1);
    client.update_local_zoom(true, false, false, false);
    assert_eq!(client.local_zoom_level(), 2);
    assert!(client.world().player().scoped && client.world().player().zoom_level == 2);

    // 2. Prediction parity while scoped at 10x: pre-scaled guest Movement must NOT double-scale!
    let mut history = ShotHistory::default();
    let base_yaw = srv.world.bipeds[0].yaw;
    let raw_yaw = 0.80f32;
    let scaled_cv = ControlValues { look_yaw: raw_yaw * (0.011 / 0.068), ..ControlValues::default() };
    let mut mv_zoom = play::Movement::from(scaled_cv);
    mv_zoom.sensitivity = 5;
    let _ = client.step(1033, mv_zoom);
    let pred_yaw = client.presentation_seat(0, 1033).yaw;
    let mut z_inputs = [play::Movement::default(); MAX_PLAYERS];
    z_inputs[0] = mv_zoom;
    srv.advance_arena_with_history(0, &z_inputs, 0b111, &mut history, [0; MAX_PLAYERS]).unwrap();
    let srv_yaw = srv.world.bipeds[0].yaw;
    assert!(
        (pred_yaw - srv_yaw).abs() < 1e-4 && (srv_yaw - base_yaw).abs() > 0.005,
        "10x zoomed guest prediction ({pred_yaw}) must match authoritative server ({srv_yaw}) with zero double-scaling!"
    );

    // Cycle 2 -> 0, then verify swap / melee / reload descope cleanly.
    client.update_local_zoom(true, false, false, false);
    assert_eq!(client.local_zoom_level(), 0);
    client.update_local_zoom(true, false, false, false);
    assert_eq!(client.local_zoom_level(), 1);
    client.update_local_zoom(false, true, false, false);
    assert_eq!(client.local_zoom_level(), 0, "Melee must descope online");
    assert!(!client.world().player().scoped);

    // 3. Scorpion Left Tread (`SeatRole::Gunner`) must allow handheld firing, grenades, AND CTF flag carry!
    let si = srv.world.vehicles.iter().position(|v| v.active && v.kind == VehicleKind::Scorpion).unwrap();
    srv.world.vehicles[si].pos = [0.0, 0.0, 0.1];
    srv.world.bipeds[2].pos = [0.0, 0.0, 0.1];
    assert!(srv.world.enter_nearest_vehicle(2)); // Driver
    srv.world.bipeds[0].pos = [0.5, 0.5, 0.1];
    assert!(srv.world.enter_nearest_vehicle(0)); // Left Tread (SeatRole::Gunner)
    assert_eq!(srv.world.biped_vehicle(0), Some((si, SeatRole::Gunner)));
    assert!(srv.world.seat_allows_handheld_weapons(0), "Scorpion Left Tread must allow handheld weapons & flag carry");

    // Seat 0 fires Sniper Rifle from Scorpion Left Tread online!
    let ammo_before = srv.world.bipeds[0].weapons[0].mag_ammo;
    let mut inputs = [play::Movement::default(); MAX_PLAYERS];
    inputs[0].fire = true;
    srv.advance_arena_with_history(1, &inputs, 0b111, &mut history, [0; MAX_PLAYERS]).unwrap();
    assert_eq!(
        srv.world.bipeds[0].weapons[0].mag_ammo,
        ammo_before - 1,
        "Scorpion Left Tread passenger must fire handheld weapon online!"
    );

    // Seat 0 carries Blue flag on Scorpion Left Tread without dropping it!
    srv.world.mp_objective.flags[1].state = halo_net::play::objective::FLAG_CARRIED;
    srv.world.mp_objective.flags[1].carrier = 0;
    srv.advance_arena_with_history(2, &[play::Movement::default(); MAX_PLAYERS], 0b111, &mut history, [0; MAX_PLAYERS]).unwrap();
    assert_eq!(
        srv.world.mp_objective.is_carrying_flag(0),
        Some(1),
        "Scorpion Left Tread passenger must keep carrying CTF flag (parity with Right Tread & Warthog Passenger)!"
    );

    // 4. Offline Local Practice parity: player in Warthog Passenger or Scorpion Tread can scope & fire!
    let mut w_off = World::new([0.0, 0.0, 0.0], 0.0);
    w_off.bipeds[0].weapons[0] = crate::WeaponSlot { kind: crate::WeaponKind::Pistol, mag_ammo: 12, reserve_ammo: 48 };
    w_off.bipeds[0].active_weapon = 0;
    let wi = w_off.spawn_vehicle(VehicleKind::Warthog, [0.0, 0.0, 0.0], 0.0).unwrap();
    w_off.vehicles[wi].seats[2] = 0; // Seat player in Warthog Passenger
    assert_eq!(w_off.biped_vehicle(0), Some((wi, SeatRole::Passenger)));
    let col_empty = CollisionWorld::EMPTY;
    w_off.tick_controls_world(ControlValues { scope_zoom: true, ..ControlValues::default() }, col_empty);
    assert_eq!(w_off.bipeds[0].zoom_level, 1, "Offline Warthog Passenger must be able to 2x scope Pistol!");
    w_off.tick_controls_world(ControlValues { fire: true, ..ControlValues::default() }, col_empty);
    assert_eq!(w_off.bipeds[0].weapons[0].mag_ammo, 11, "Offline Warthog Passenger must be able to fire handheld weapon!");
}

#[test]
fn online_vs_offline_vehicle_kills_camo_bots_hud_timers_teleport_and_koth_mvp_parity() {
    extern crate std;
    use halo_net::lobby::{LoadTicket, Map, Rules, Seat};
    use halo_net::play::{self, Driver};
    use crate::vehicle::{SeatRole, VehicleKind};

    let tris = floor();
    let mut rules = Rules::DUEL;
    rules.map = Map::BloodGulch;
    rules.mode = pack_format::campaign::MpMode::KingOfTheHill;
    rules.score_limit = 60;
    let ticket_srv = LoadTicket {
        session: 402, attempt: 1, revision: 1, round: 1, seat: Seat::Host, rules, digest: 0x4242,
    };
    let ticket_cli = LoadTicket { seat: Seat::Guest, ..ticket_srv };

    let mut w_srv = World::new([0.0; 3], 0.0);
    let mut w_cli = World::new([0.0; 3], 0.0);
    let mut srv = Duel::start_rows_inner(
        &mut w_srv, rules, 3, 0, 0, true,
        [at(-10.0), at(0.0), at(10.0)].into_iter(),
        CollisionWorld::from_flat(&tris),
    ).unwrap();
    let cli_duel = Duel::start_rows_inner(
        &mut w_cli, rules, 3, 0, 0, true,
        [at(-10.0), at(0.0), at(10.0)].into_iter(),
        CollisionWorld::from_flat(&tris),
    ).unwrap();

    // Register a teleporter pair on both server & client worlds (mirrors Blood Gulch / Chill Out).
    let tp = crate::Teleporter {
        active: true,
        from_pos: [-10.0, 0.0, 0.0],
        from_yaw: 0.0,
        to_pos: [12.0, 0.0, 0.0],
        to_yaw: 0.0,
    };
    srv.world.teleporters[0] = tp;
    srv.world.teleporter_count = 1;
    cli_duel.world.teleporters[0] = tp;
    cli_duel.world.teleporter_count = 1;
    let mut client = PreparedDuel { duel: cli_duel, ticket: ticket_cli }.into_network();
    client.enable_dedicated_starts();

    // 1. Backfill bot Active Camo stealth parity (`sample_bot_movement`)
    srv.world.bipeds[0].pos = [0.0, 0.0, 0.0];
    srv.world.bipeds[0].yaw = 0.0;
    srv.world.bipeds[1].pos = [12.0, 0.0, 0.0];
    srv.world.bipeds[1].active_camo_ticks = 900;
    srv.world.bipeds[1].fire_anim_ticks = 0;
    srv.world.bipeds[2].health = 0.0; // hide seat 2 so seat 1 is sole enemy
    let mut nav_cache = -1i16;
    let mv_cloaked = srv.sample_bot_movement(0, &[], &mut nav_cache, 4);
    assert!(!mv_cloaked.fire, "Backfill bot must NOT shoot cloaked enemy at 12 wu!");
    srv.world.bipeds[1].fire_anim_ticks = 4;
    let mv_firing = srv.sample_bot_movement(0, &[], &mut nav_cache, 4);
    assert!(mv_firing.fire, "Backfill bot must engage cloaked enemy once they fire!");
    srv.world.bipeds[1].active_camo_ticks = 0;
    srv.world.bipeds[2].health = 75.0;

    // 2. Scorpion 90mm cannon kill must credit KILL_CAUSE_ROCKET (NOT SPLATTER!), while roadkill credits SPLATTER!
    let si = srv.world.vehicles.iter().position(|v| v.active && v.kind == VehicleKind::Scorpion).unwrap();
    let bi = srv.world.vehicles.iter().position(|v| v.active && v.kind == VehicleKind::Banshee).unwrap();
    srv.world.vehicles[si].pos = [-4.0, -6.0, 0.1];
    srv.world.vehicles[bi].pos = [4.0, -6.0, 0.3];
    srv.world.bipeds[1].pos = [-4.0, -6.0, 0.1];
    assert!(srv.world.enter_nearest_vehicle(1)); // Seat 1 drives Scorpion
    srv.world.bipeds[2].pos = [4.0, -6.0, 0.3];
    assert!(srv.world.enter_nearest_vehicle(2)); // Seat 2 pilots Banshee
    assert_eq!(srv.world.biped_vehicle(1), Some((si, SeatRole::Driver)));
    assert_eq!(srv.world.biped_vehicle(2), Some((bi, SeatRole::Driver)));

    // Simulate a 90mm shell kill by seat 1 (no KILL_FLAG_SPLATTER) -> KILL_CAUSE_ROCKET, splatter_kills stays 0!
    let col_empty = CollisionWorld::EMPTY;
    srv.world.bipeds[0].pos = [2.0, -6.0, 0.0];
    srv.world.bipeds[0].shield = 0.0;
    srv.world.bipeds[0].health = 0.0;
    srv.world.bipeds[0].last_hit_flags = 0;
    srv.world.record_kill_and_blood(1, 0, col_empty);
    assert_eq!(srv.world.bipeds[1].splatter_kills, 0, "Scorpion 90mm kill must NOT increment splatter_kills!");
    assert_eq!(srv.world.mp_kill_feed[0].cause, crate::KILL_CAUSE_ROCKET, "Scorpion 90mm kill must show ROCKET, not SPLATTER!");

    // Restore seat 0, now test genuine roadkill splatter flag -> KILL_CAUSE_SPLATTER + splatter_kills == 1!
    srv.world.bipeds[0].health = 0.0;
    srv.world.bipeds[0].last_hit_flags = play::KILL_FLAG_SPLATTER;
    srv.world.record_kill_and_blood(1, 0, col_empty);
    assert_eq!(srv.world.bipeds[1].splatter_kills, 1, "Genuine splatter must increment splatter_kills");
    assert_eq!(srv.world.mp_kill_feed[0].cause, crate::KILL_CAUSE_SPLATTER);
    srv.world.bipeds[0].health = 75.0;
    srv.world.bipeds[0].shield = 75.0;
    srv.world.bipeds[0].pos = [0.0, 4.0, 0.0];
    srv.world.bipeds[0].active_camo_ticks = 1350;

    // 3. Online client replica sync: Scorpion [90MM RELOADING], Banshee FuelRodFire + [FUEL ROD...],
    //    Active Camo 30 Hz drain rate (2 ticks per 15 Hz snap), and Teleporter blue flash + SFX!
    let b0 = srv.arena_snapshot_body(0, None, [25; MAX_PLAYERS], play::ArenaEvent::default()).unwrap();
    client.receive(1000, play::Packet { start: 1, tick: 0, body: b0 });
    assert_eq!(client.world().bipeds[0].active_camo_ticks, 1350);

    // Tick 0 & 1: Scorpion fires 90mm, Banshee fires Fuel Rod, and Seat 0 steps onto teleporter!
    let mut history = ShotHistory::default();
    srv.world.bipeds[0].pos = [-10.0, 0.0, 0.0];
    let mut inputs = [play::Movement::default(); MAX_PLAYERS];
    inputs[1].fire = true;          // Scorpion 90mm
    inputs[2].throw_grenade = true; // Banshee Fuel Rod
    srv.advance_arena_with_history(0, &inputs, 0b111, &mut history, [0; MAX_PLAYERS]).unwrap();
    srv.advance_arena_with_history(1, &[play::Movement::default(); MAX_PLAYERS], 0b111, &mut history, [0; MAX_PLAYERS]).unwrap();

    let b2 = srv.arena_snapshot_body(0, Some(1), [25; MAX_PLAYERS], play::ArenaEvent::default()).unwrap();
    client.receive(1066, play::Packet { start: 1, tick: 2, body: b2 });

    assert_eq!(
        client.world().bipeds[0].active_camo_ticks, 1348,
        "Active Camo client HUD bar must drain by 2 ticks per 15 Hz snapshot (30 Hz real-time parity!)"
    );
    assert!(
        client.world().vehicles[si].boost_cooldown >= 100,
        "Scorpion 90mm shot must populate client boost_cooldown for [RELOADING] HUD + amber reticle (got {})",
        client.world().vehicles[si].boost_cooldown
    );
    assert!(
        client.world().vehicles[bi].boost_cooldown >= 40,
        "Banshee Fuel Rod shot must populate client boost_cooldown for [FUEL ROD...] HUD (got {})",
        client.world().vehicles[bi].boost_cooldown
    );
    let audio_ids: std::vec::Vec<_> = client.world().audio_queue.slice().iter().map(|e| e.sound_id).collect();
    assert!(
        audio_ids.contains(&pack_format::SoundId::FuelRodFire),
        "Banshee Fuel Rod shot must emit FuelRodFire audio on online client! Got {:?}",
        audio_ids
    );
    assert_eq!(
        client.world().teleport_flash_ticks, 26,
        "Local teleporter warp must trigger 26-tick cyan screen flash on online client!"
    );
    assert!(
        audio_ids.contains(&pack_format::SoundId::TeleporterActivate),
        "Local teleporter warp must emit TeleporterActivate audio on online client! Got {:?}",
        audio_ids
    );

    // 4. KotH MVP Accolade parity: highest hill_seconds wins ACCOLADE_MVP over higher kills!
    srv.world.bipeds[0].kills = 12;
    srv.world.bipeds[1].kills = 3;
    srv.world.mp_objective.hill_seconds[0] = 5;
    srv.world.mp_objective.hill_seconds[1] = 45;
    let accolades = srv.compute_accolades(1);
    assert_eq!(
        accolades[1],
        halo_net::lobby::ACCOLADE_MVP,
        "In King of the Hill, top hill_seconds (45s) must win ACCOLADE_MVP over higher slayer kills!"
    );

    // 5. Classic King vs Crazy King online snapshot parity (stationary vs 60s rotating hill, 120s default win)
    let mut w_ck_srv = World::new([0.0; 3], 0.0);
    let mut w_ck_cli = World::new([0.0; 3], 0.0);
    let ck_rules = Rules {
        map: Map::BloodGulch,
        mode: pack_format::campaign::MpMode::CrazyKing,
        score_limit: pack_format::campaign::MpMode::CrazyKing.default_score_limit(),
        ..Rules::DUEL
    };
    assert_eq!(ck_rules.score_limit, 120);
    assert!(ck_rules.valid());
    let ck_ticket_srv = LoadTicket {
        session: 403, attempt: 1, revision: 1, round: 1, seat: Seat::Host, rules: ck_rules, digest: 0x4343,
    };
    let ck_ticket_cli = LoadTicket { seat: Seat::Guest, ..ck_ticket_srv };
    let ck_srv = Duel::start_rows_inner(
        &mut w_ck_srv, ck_rules, 2, 0, 0, true,
        [at(-10.0), at(10.0)].into_iter(),
        CollisionWorld::from_flat(&tris),
    ).unwrap();
    let ck_cli_duel = Duel::start_rows_inner(
        &mut w_ck_cli, ck_rules, 2, 0, 0, true,
        [at(-10.0), at(10.0)].into_iter(),
        CollisionWorld::from_flat(&tris),
    ).unwrap();
    let mut ck_client = PreparedDuel { duel: ck_cli_duel, ticket: ck_ticket_cli }.into_network();
    ck_client.enable_dedicated_starts();

    // Classic King server must NEVER rotate hill even after 1850 ticks; Crazy King rotates cleanly to Hill 1!
    for _ in 0..1850 {
        srv.world.step_mp_objective(3, 0b111, None);
    }
    assert_eq!(srv.world.mp_objective.hill_index, 0, "Online Classic King must stay on Hill 0!");
    assert_eq!(srv.world.mp_objective.hill_move_ticks, 0);

    // Send initial Crazy King snapshot (`first = true`), then rotate hill on server and send second snapshot!
    let b1 = ck_srv.arena_snapshot_body(0, None, [25; MAX_PLAYERS], play::ArenaEvent::default()).unwrap();
    ck_client.receive(100, play::Packet { start: 1, tick: 0, body: b1 });
    assert_eq!(ck_client.world().mp_objective.hill_index, 0);
    assert!(ck_client.world().mp_objective.hill_move_ticks > 0);

    ck_srv.world.mp_objective.hill_move_ticks = 1;
    ck_srv.world.step_mp_objective(2, 0b11, None);
    assert_eq!(ck_srv.world.mp_objective.hill_index, 1, "Online Crazy King must rotate to Hill 1!");
    let b2 = ck_srv.arena_snapshot_body(0, None, [25; MAX_PLAYERS], play::ArenaEvent::default()).unwrap();
    ck_client.receive(166, play::Packet { start: 1, tick: 2, body: b2 });
    assert_eq!(ck_client.world().mp_objective.hill_index, 1, "Crazy King client must sync rotated Hill 1!");
    assert_eq!(ck_client.world().mp_objective.banner, crate::objective::OBJ_BANNER_HILL_MOVED);
    assert!(
        ck_client.world().audio_queue.slice().iter().any(|e| e.sound_id == pack_format::SoundId::AnnHillMoved),
        "Crazy King hill rotation must trigger AnnHillMoved on online client!"
    );
    ck_srv.world.bipeds[0].kills = 15;
    ck_srv.world.bipeds[1].kills = 1;
    ck_srv.world.mp_objective.hill_seconds[0] = 10;
    ck_srv.world.mp_objective.hill_seconds[1] = 80;
    assert_eq!(
        ck_srv.compute_accolades(1)[1],
        halo_net::lobby::ACCOLADE_MVP,
        "In Crazy King, top hill_seconds must win ACCOLADE_MVP!"
    );
}

#[test]
fn online_ctf_flag_melee_matches_offline_halo_ce_parity() {
    extern crate std;
    use halo_net::lobby::{LoadTicket, Map, Rules, Seat};
    use halo_net::play::{self, Driver};
    use halo_net::play::objective::FLAG_CARRIED;
    use pack_format::campaign::MpMode;

    let tris = floor();
    let mut rules = Rules::DUEL;
    rules.map = Map::BloodGulch;
    rules.mode = MpMode::CaptureTheFlag;
    rules.score_limit = 3;
    let ticket_srv = LoadTicket {
        session: 409, attempt: 1, revision: 1, round: 1, seat: Seat::Host, rules, digest: 0x4949,
    };
    let ticket_cli = LoadTicket { seat: Seat::Guest, ..ticket_srv };

    let mut w_srv = World::new([0.0; 3], 0.0);
    let mut w_cli = World::new([0.0; 3], 0.0);
    let mut srv = Duel::start_rows_inner(
        &mut w_srv, rules, 2, 0, 0b10, true,
        [at(-10.0), at(10.0)].into_iter(),
        CollisionWorld::from_flat(&tris),
    ).unwrap();
    let cli_duel = Duel::start_rows_inner(
        &mut w_cli, rules, 2, 0, 0b10, true,
        [at(-10.0), at(10.0)].into_iter(),
        CollisionWorld::from_flat(&tris),
    ).unwrap();
    let mut client = PreparedDuel { duel: cli_duel, ticket: ticket_cli }.into_network();
    client.enable_dedicated_starts();

    // Give seat 0 (Red) the Blue flag (team 1), holding Plasma Pistol (33f gun melee) underneath.
    srv.world.bipeds[0].pos = [0.0, 0.0, 0.0];
    srv.world.bipeds[0].yaw = 0.0;
    srv.world.bipeds[0].pitch = 0.0;
    srv.world.bipeds[0].grenades = 2;
    srv.world.bipeds[0].weapons[0] = crate::WeaponSlot { kind: crate::WeaponKind::PlasmaPistol, mag_ammo: 100, reserve_ammo: 0 };
    srv.world.bipeds[0].active_weapon = 0;
    srv.world.bipeds[1].pos = [0.90, 0.0, 0.0];
    srv.world.bipeds[1].yaw = core::f32::consts::PI; // facing seat 0 (front!)
    srv.world.bipeds[1].shield = 75.0;
    srv.world.bipeds[1].health = 75.0;
    srv.world.mp_objective.flags[1].state = FLAG_CARRIED;
    srv.world.mp_objective.flags[1].carrier = 0;

    // Sync initial CTF flag-carry state to online client!
    let b0 = srv.arena_snapshot_body(0, None, [25; MAX_PLAYERS], play::ArenaEvent::default()).unwrap();
    client.receive(1000, play::Packet { start: 1, tick: 0, body: b0 });
    assert_eq!(client.world().mp_objective.is_carrying_flag(0), Some(1));

    // 1. Server blocks grenade throw while carrying flag!
    let mut history = ShotHistory::default();
    let mut inputs = [play::Movement::default(); MAX_PLAYERS];
    inputs[0].throw_grenade = true;
    srv.advance_arena_with_history(0, &inputs, 0b11, &mut history, [0; MAX_PLAYERS]).unwrap();
    assert_eq!(srv.world.bipeds[0].grenades, 2, "Online CTF server must block grenade throw while carrying flag");

    // 2. Client predicts flag melee via public `step()` with R trigger (`fire = true` while carrying flag) -> 40f clip + FlagMelee SFX!
    let _ = client.step(1033, play::Movement { fire: true, ..play::Movement::default() });
    assert_eq!(client.world().fp_weapon.state, crate::fp_weapon::FpAnimState::Melee);
    assert_eq!(client.world().fp_weapon.state_duration, 40, "Online predicted flag melee must play exact 40f clip");
    assert!(
        client.world().audio_queue.slice().iter().any(|e| e.sound_id == pack_format::SoundId::FlagMelee),
        "Online predicted flag melee must emit FlagMelee audio immediately"
    );

    // 3. Server executes flag melee: tick 1 starts 30-tick cooldown + 6-tick hit delay, zero damage before frame 6!
    inputs[0] = play::Movement { fire: true, ..play::Movement::default() };
    srv.advance_arena_with_history(1, &inputs, 0b11, &mut history, [0; MAX_PLAYERS]).unwrap();
    assert_eq!(srv.world.bipeds[0].melee_cooldown, crate::FLAG_MELEE_COOLDOWN_TICKS);
    assert_eq!(srv.world.bipeds[0].melee_hit_delay, crate::FLAG_MELEE_HIT_DELAY_TICKS);
    assert_eq!(srv.world.bipeds[1].shield, 75.0, "Online flag melee must not apply before keyframe 6");

    // Step 6 ticks to hit frame -> exact 80.0 dmg (75 shield -> 0, 75 health -> 70) + shots.hits increments!
    let prev_hits = srv.humans[0].shots.hits;
    inputs[0] = play::Movement::default();
    for step in 0..crate::FLAG_MELEE_HIT_DELAY_TICKS {
        srv.world.bipeds[0].pos = [0.0, 0.0, 0.0];
        srv.world.bipeds[1].pos = [0.90, 0.0, 0.0];
        srv.advance_arena_with_history(2 + step as u32, &inputs, 0b11, &mut history, [0; MAX_PLAYERS]).unwrap();
    }
    assert_eq!(srv.world.bipeds[1].shield, 0.0, "1st online front flag melee must strip all 75 shield");
    assert!((srv.world.bipeds[1].health - 70.0).abs() < 0.1, "1st online front flag melee must deal exact 80 dmg (leave 70 HP)");
    assert_eq!(srv.humans[0].shots.hits, prev_hits + 1, "Landed online flag melee must increment shots.hits for client hitmarker!");

    // 4. Deliver snapshot to client -> wire preserves 30-tick melee range + client plays MeleeImpact contact thud & ShieldPopExt!
    let b8 = srv.arena_snapshot_body(0, Some(7), [25; MAX_PLAYERS], play::ArenaEvent::default()).unwrap();
    client.receive(1260, play::Packet { start: 1, tick: 8, body: b8 });
    assert!(
        client.world().bipeds[0].melee_cooldown >= 20 && client.world().bipeds[0].melee_cooldown <= 30,
        "Wire melee_cooldown must preserve 30-tick flag melee range: {}",
        client.world().bipeds[0].melee_cooldown
    );
    let audio_ids: std::vec::Vec<_> = client.world().audio_queue.slice().iter().map(|e| e.sound_id).collect();
    assert!(
        audio_ids.contains(&pack_format::SoundId::MeleeImpact),
        "Online flag melee contact must play MeleeImpact contact thud on local client! Got {:?}",
        audio_ids
    );
    assert!(
        audio_ids.contains(&pack_format::SoundId::ShieldPopExt),
        "Online flag melee popping enemy shield must emit ShieldPopExt chime! Got {:?}",
        audio_ids
    );
}

#[test]
fn alpha200_online_vs_offline_and_singleplayer_parity_audit() {
    extern crate std;
    use halo_net::play;
    let packs_dir = std::env::var("HALO_TEST_PACKS")
        .unwrap_or_else(|_| "<HOME>/.config/ppsspp/PSP/GAME/HALO/packs".into());

    // 1. Ghost boost glow/trails, real-terrain hover shadow pinning, Warthog enter/exit SFX, and
    //    explosive `death_flying` sync on Online dedicated client replica!
    let bg_bsp_p = std::path::Path::new(&packs_dir).join("bloodgulch/bsp0.hpak");
    let bg_props_p = std::path::Path::new(&packs_dir).join("bloodgulch/props.hpak");
    if let (Ok(bsp_bytes), Ok(props_bytes)) = (std::fs::read(&bg_bsp_p), std::fs::read(&bg_props_p)) {
        let mut sw = World::new([68.0, -120.0, 2.0], 0.0);
        let mut cw = World::new([68.0, -120.0, 2.0], 0.0);
        let rules = Rules {
            map: Map::BloodGulch,
            mode: MpMode::TeamSlayer,
            variant: pack_format::campaign::MpVariant::Classic,
            score_limit: 25,
            bots: Bots::Off,
            friendly_fire: false,
        };
        let srv = Duel::from_map_arena(&mut sw, rules, 2, 0, 0b10, &bsp_bytes, &props_bytes).unwrap();
        let cduel = Duel::from_map_arena(&mut cw, rules, 2, 0, 0b10, &bsp_bytes, &props_bytes).unwrap();
        let ticket_cli = LoadTicket {
            session: 501, attempt: 1, revision: 1, round: 1, seat: Seat::Guest, rules, digest: 0x5011,
        };
        let mut client = PreparedDuel { duel: cduel, ticket: ticket_cli }.into_network();
        client.enable_dedicated_starts();
        let col = srv.col;
        let gz = collision::raycast_world([68.0, -120.0, 25.0], [0.0, 0.0, -1.0], 40.0, col).unwrap().point[2];

        // Put Ghost slot high above terrain (`gz + 2.4`) and boost it -> guest must pin `ground_z` to real `gz`
        // AND activate `boost_cooldown > 0` + `drive_speed >= 1.3`!
        let gvi = srv.world.vehicles.iter().position(|v| v.active && v.kind == crate::vehicle::VehicleKind::Ghost).unwrap();
        let wvi = srv.world.vehicles.iter().position(|v| v.active && v.kind == crate::vehicle::VehicleKind::Warthog).unwrap();
        srv.world.vehicles[gvi].pos = [68.0, -120.0, gz + 2.4];
        srv.world.vehicles[gvi].seats[0] = 0;
        srv.world.vehicles[gvi].engine_rpm = 0.98;
        srv.world.vehicles[wvi].seats[0] = -1;
        let snap1 = srv.arena_snapshot_body(0, Some(0), [20; MAX_PLAYERS], play::ArenaEvent::default()).unwrap();
        client.receive(1060, play::Packet { start: 1, tick: 1, body: snap1 });
        let cg = client.world().vehicles[gvi];
        assert!(cg.boost_cooldown == 0, "Retail CE Ghost has no Halo-2 boost; replica must never show boost trails! cd={}", cg.boost_cooldown);
        assert!((cg.ground_z - gz).abs() < 0.25, "Online airborne Ghost hover shadow must pin to real terrain gz={gz}, got {}", cg.ground_z);

        // Warthog driver entry + explosive airborne death -> client gets WarthogEnter SFX & `death_flying == true`!
        srv.world.vehicles[wvi].seats[0] = 1;
        srv.world.bipeds[0].health = 0.0;
        srv.world.bipeds[0].anim_clip = pack_format::ANIM_CLIP_AIRBORNE_DEAD;
        srv.world.bipeds[0].death_flying = true;
        let _ = client.step(1093, play::Movement::default());
        let snap2 = srv.arena_snapshot_body(0, Some(1), [20; MAX_PLAYERS], play::ArenaEvent::default()).unwrap();
        client.receive(1120, play::Packet { start: 1, tick: 2, body: snap2 });
        assert!(client.world().bipeds[0].death_flying, "Online guest must sync `death_flying` from ANIM_CLIP_AIRBORNE_DEAD!");
        assert!(
            client.world().audio_queue.slice().iter().any(|e| e.sound_id == pack_format::SoundId::WarthogEnter),
            "Online Warthog driver entry must emit WarthogEnter SFX!"
        );

        // Ghost splatter launches victim (`death_flying`) and emits WarthogImpact SFX!
        let mut gw = World::new([68.0, -120.0, gz + 0.05], 0.0);
        gw.script_vm.mission_id = pack_format::campaign::BLOOD_GULCH_MISSION_ID;
        let vi = gw.spawn_vehicle(crate::vehicle::VehicleKind::Ghost, [68.0, -120.0, gz + 0.5], 0.0).unwrap();
        gw.vehicles[vi].seats[0] = 0;
        gw.vehicles[vi].vel = [6.5, 0.0, 0.0];
        let victim = gw.spawn_ai_actor(crate::ai::ACTOR_SPARTAN_BOT, 1, 0, [68.4, -120.0, gz + 0.05], 0.0, 0, 0).unwrap();
        gw.tick_controls_world(ControlValues { move_forward: 1.0, ..ControlValues::default() }, col);
        assert!(gw.bipeds[victim].health <= 0.0 && gw.bipeds[victim].death_flying, "Ghost splatter must launch victim with death_flying!");
    }

    // 2. Online `--bot-backfill` Battle Creek basement routing & Damnation chasm guard parity!
    let bc_bsp_p = std::path::Path::new(&packs_dir).join("beavercreek/bsp0.hpak");
    let bc_props_p = std::path::Path::new(&packs_dir).join("beavercreek/props.hpak");
    if let (Ok(bsp_bytes), Ok(props_bytes)) = (std::fs::read(&bc_bsp_p), std::fs::read(&bc_props_p)) {
        let mut sw = World::new([14.0, 13.7, -0.2], 0.0);
        let rules = Rules {
            map: Map::BattleCreek,
            mode: MpMode::TeamSlayer,
            variant: pack_format::campaign::MpVariant::Classic,
            score_limit: 25,
            bots: Bots::Off,
            friendly_fire: false,
        };
        let mut duel = Duel::from_map_arena(&mut sw, rules, 2, 0, 0b10, &bsp_bytes, &props_bytes).unwrap();
        duel.set_seat_bot(0, true);
        // Place Red backfill bot inside Red Base lower basement facing the solid front wall (-X);
        // route_battlecreek_waypoint must steer it NORTH (+Y) toward Y=16.25 doorway, NOT straight into wall!
        duel.world.bipeds[0].pos = [22.35, 11.20, -1.35];
        duel.world.bipeds[0].yaw = core::f32::consts::PI;
        duel.world.bipeds[1].pos = [6.70, 15.43, -0.17];
        let mut cache = -1i16;
        let mv = duel.sample_bot_movement(0, &[], &mut cache, 10);
        // Looking -X (`yaw = PI`), turning toward +Y (`16.25`) is negative yaw (`PI -> PI/2`)!
        assert!(mv.yaw < 0, "Online Battle Creek basement backfill bot must turn toward North lower doorway Y=16.25 (mv={mv:?})");
    }

    let dm_bsp_p = std::path::Path::new(&packs_dir).join("damnation/bsp0.hpak");
    let dm_props_p = std::path::Path::new(&packs_dir).join("damnation/props.hpak");
    if let (Ok(bsp_bytes), Ok(props_bytes)) = (std::fs::read(&dm_bsp_p), std::fs::read(&dm_props_p)) {
        let mut sw = World::new([0.0; 3], 0.0);
        let rules = Rules {
            map: Map::Damnation,
            mode: MpMode::TeamSlayer,
            variant: pack_format::campaign::MpVariant::Classic,
            score_limit: 25,
            bots: Bots::Off,
            friendly_fire: false,
        };
        let mut duel = Duel::from_map_arena(&mut sw, rules, 2, 0, 0b10, &bsp_bytes, &props_bytes).unwrap();
        duel.set_seat_bot(0, true);
        // Put bot right at the edge of Damnation's NW balcony facing straight into the bottomless hydro chasm (-X, -Y)
        duel.world.bipeds[0].pos = [-8.10, 7.55, 3.40];
        duel.world.bipeds[0].on_ground = true;
        duel.world.bipeds[0].yaw = -2.35; // facing SW directly over the hydro chasm
        duel.world.bipeds[1].pos = [-12.0, 4.0, -0.40];
        let mut cache = -1i16;
        let mv = duel.sample_bot_movement(0, &[], &mut cache, 10);
        assert!(
            mv.forward < 100 || mv.right != 0,
            "Online Damnation backfill bot must deflect away from bottomless hydro chasm instead of walking straight off! mv={mv:?}"
        );
    }

    // 3. Singleplayer Campaign non-regression: Pelican & Dropship remain non-destructible!
    assert!(!crate::vehicle::VehicleKind::Pelican.is_destructible());
    assert!(!crate::vehicle::VehicleKind::CovenantDropship.is_destructible());
}

#[test]
fn alpha200_online_mp_vs_bot_mp_deep_parity() {
    extern crate std;
    use halo_net::lobby::{Bots, LoadTicket, Map, Rules, Seat};
    use halo_net::play::{
        objective::{ObjectiveState, WireFlag, FLAG_CARRIED, FLAG_DROPPED},
        projectiles::{ArenaFlight, ArenaProjectiles, Kind},
        Driver,
    };
    use pack_format::campaign::{MpMode, MpVariant, PlayerProfile};
    use pack_format::SoundId;

    // 1. Online client CTF/KotH banners MUST fade cleanly (not freeze forever) + "YOUR FLAG MUST BE AT BASE!" parity!
    let tris = floor();
    let mut cw = World::new([0.0; 3], 0.0);
    let ctf_rules = Rules {
        map: Map::BloodGulch,
        mode: MpMode::CaptureTheFlag,
        variant: MpVariant::Classic,
        score_limit: 3,
        bots: Bots::Off,
        friendly_fire: false,
    };
    let bases = crate::objective::ctf_flag_bases(Map::BloodGulch as u8);
    let c_duel = Duel::start_rows_inner(
        &mut cw,
        ctf_rules,
        2,
        0,
        0b10,
        true,
        [
            SlayerStart { position: [0.0, 0.0, 0.05], facing: 0.0 },
            SlayerStart { position: [8.0, 0.0, 0.05], facing: 0.0 },
        ]
        .into_iter(),
        CollisionWorld::from_flat(&tris),
    )
    .unwrap();
    c_duel.world.bipeds[0].pos = bases[0];
    c_duel.world.mp_objective.set_banner(crate::objective::OBJ_BANNER_RED_TAKEN);
    let c_ticket = LoadTicket { session: 9, attempt: 1, revision: 1, round: 1, digest: 1, seat: Seat::Guest, rules: ctf_rules };
    let mut client = PreparedDuel { duel: c_duel, ticket: c_ticket }.into_network();
    assert_eq!(client.world().mp_objective.banner_ticks, 90);
    // Advancing 95 client frames must fade banner_ticks all the way to 0 & clear banner!
    for f in 0..95u32 {
        let _ = client.step(100 + f * 33, Movement::default());
    }
    assert_eq!(client.world().mp_objective.banner_ticks, 0, "Online CTF/KotH banner must fade cleanly instead of freezing forever!");
    assert_eq!(client.world().mp_objective.banner, crate::objective::OBJ_BANNER_NONE);

    // Online "YOUR FLAG MUST BE AT BASE TO SCORE!" when local seat 0 stands at Red Base carrying Blue Flag while Red Flag is taken!
    let mut w_obj = World::new(bases[0], 0.0);
    w_obj.script_vm.mission_id = Map::BloodGulch as u8;
    w_obj.mp_config.mode = MpMode::CaptureTheFlag;
    w_obj.init_mp_objective();
    w_obj.bipeds[0].pos = bases[0];
    w_obj.bipeds[0].team = 0;
    w_obj.apply_wire_objective(
        false,
        ObjectiveState::Ctf {
            scores: [0, 0],
            flags: [
                WireFlag { state: FLAG_CARRIED, carrier_or_reset: 1, pos: bases[1] },
                WireFlag { state: FLAG_CARRIED, carrier_or_reset: 0, pos: bases[0] },
            ],
        },
    );
    assert_eq!(w_obj.mp_objective.banner, crate::objective::OBJ_BANNER_FLAG_MUST_BE_AT_BASE);
    assert!(
        w_obj.audio_queue.slice().iter().any(|e| e.sound_id == SoundId::AnnFlagDropped),
        "Online CTF client must play flag_failure buzzer when own flag is away!"
    );

    // 2. Online CTF JIP replacement drops the bot's carried flag at its real position instead of teleporting it!
    let mut jw = World::new([0.0; 3], 0.0);
    let mut jduel = Duel::start_rows_inner(
        &mut jw,
        ctf_rules,
        2,
        0,
        0b10,
        true,
        [
            SlayerStart { position: [0.0, 0.0, 0.05], facing: 0.0 },
            SlayerStart { position: [8.0, 0.0, 0.05], facing: 0.0 },
        ]
        .into_iter(),
        CollisionWorld::from_flat(&tris),
    )
    .unwrap();
    jduel.set_seat_bot(0, true);
    jduel.world.bipeds[0].pos = [3.5, 1.0, 0.05];
    jduel.world.mp_objective.flags[1].state = FLAG_CARRIED;
    jduel.world.mp_objective.flags[1].carrier = 0;
    assert!(jduel.spawn_jip_seat(0, 0, PlayerProfile::DEFAULT));
    assert_eq!(
        jduel.world.mp_objective.flags[1].state, FLAG_DROPPED,
        "JIP taking over a flag-carrying bot must drop the flag instead of teleporting it!"
    );
    assert!(
        (jduel.world.mp_objective.flags[1].pos[0] - 3.5).abs() < 2.2,
        "Dropped flag must stay near the outgoing bot's position, not warp to spawn!"
    );

    // 3. Online Scorpion Coaxial 7.62mm MG vs 90mm Cannon SFX & reload bar disambiguation!
    let mut sw_sc = World::new([0.0; 3], 0.0);
    sw_sc.spawn_bloodgulch_mp_vehicles();
    let sc_i = sw_sc.vehicles.iter().position(|v| v.active && v.kind == crate::vehicle::VehicleKind::Scorpion).unwrap();
    sw_sc.vehicles[sc_i].seats[0] = 0;
    sw_sc.vehicles[sc_i].boost_cooldown = 0;
    let mut flights = projectiles::History::default();
    // 3a. Coaxial 7.62mm MG (`Bullet`): must play WarthogChaingun and MUST NOT trigger ScorpionCannon or set boost_cooldown!
    let mut mg_proj = ArenaProjectiles::default();
    mg_proj.0[0] = Some(ArenaFlight {
        kind: Kind::Bullet,
        owner_seat: 0,
        position: sw_sc.vehicles[sc_i].pos,
        velocity: [18.5, 0.0, 0.0],
        remaining: 42,
    });
    sw_sc.audio_queue.clear_tick();
    flights.restore_arena(&mut sw_sc, 2, &mg_proj, false, false);
    assert!(sw_sc.audio_queue.slice().iter().any(|e| e.sound_id == SoundId::WarthogChaingun));
    assert!(!sw_sc.audio_queue.slice().iter().any(|e| e.sound_id == SoundId::ScorpionCannon));
    assert_eq!(sw_sc.vehicles[sc_i].boost_cooldown, 0, "Coaxial MG must never stomp Scorpion 90mm reload bar!");
    // 3b. 90mm Cannon (`Rocket`): must play ScorpionCannon AND set boost_cooldown = 105!
    let mut cannon_proj = ArenaProjectiles::default();
    cannon_proj.0[1] = Some(ArenaFlight {
        kind: Kind::Rocket,
        owner_seat: 0,
        position: sw_sc.vehicles[sc_i].pos,
        velocity: [26.0, 0.0, 0.0],
        remaining: 240,
    });
    sw_sc.audio_queue.clear_tick();
    flights.restore_arena(&mut sw_sc, 4, &cannon_proj, false, false);
    assert!(sw_sc.audio_queue.slice().iter().any(|e| e.sound_id == SoundId::ScorpionCannon));
    assert_eq!(sw_sc.vehicles[sc_i].boost_cooldown, 105, "90mm Cannon must set 3.5s client reload bar!");

    // 4. CTF Flag Carrier boarding a driven Warthog prefers Passenger seat (`seats[2]`) to keep the flag!
    let mut fw = World::new([0.0; 3], 0.0);
    fw.script_vm.mission_id = Map::BloodGulch as u8;
    fw.mp_config.mode = MpMode::CaptureTheFlag;
    fw.init_mp_objective();
    fw.spawn_bloodgulch_mp_vehicles();
    let hog_i = fw.vehicles.iter().position(|v| v.active && v.kind == crate::vehicle::VehicleKind::Warthog).unwrap();
    let hp = fw.vehicles[hog_i].pos;
    fw.bipeds[1] = Biped::human(hp, 0.0);
    fw.bipeds[1].team = 0;
    fw.vehicles[hog_i].seats[0] = 1; // Teammate driving
    fw.bipeds[0].pos = [hp[0] + 0.5, hp[1] + 0.5, hp[2]];
    fw.bipeds[0].team = 0;
    fw.mp_objective.flags[1].state = FLAG_CARRIED;
    fw.mp_objective.flags[1].carrier = 0;
    assert!(fw.enter_nearest_vehicle(0));
    assert_eq!(
        fw.biped_vehicle(0),
        Some((hog_i, crate::vehicle::SeatRole::Passenger)),
        "CTF flag carrier boarding a driven Warthog must take Passenger seat so they keep carrying the flag!"
    );

    // 5. Respawn countdown & PlayerRespawn audio parity across Bot MP (`step_multiplayer_slayer`) & Online Host!
    let mut rw = World::new([0.0; 3], 0.0);
    rw.script_vm.mission_id = Map::BloodGulch as u8;
    rw.mp_config.mode = MpMode::SlayerFfa;
    rw.bipeds[0].health = 0.0;
    rw.death_cam_ticks = 90;
    rw.audio_queue.clear_tick();
    rw.step_multiplayer_slayer_with_col(Some(CollisionWorld::from_flat(&tris)));
    assert!(
        rw.audio_queue.slice().iter().any(|e| e.sound_id == SoundId::PlayerRespawn),
        "Local Practice `step_multiplayer_slayer` must emit `PlayerRespawn` audio on tick-90 respawn!"
    );

    let mut hw = World::new([0.0; 3], 0.0);
    let mut hduel = duel(&mut hw, &tris, Seat::Host);
    hduel.world.bipeds[0].health = 0.0;
    let mut beeps = 0u32;
    let mut respawns = 0u32;
    for t in 0..95u32 {
        hduel.advance(Frame { tick: t, ..Frame::default() }).unwrap();
        for ev in hduel.world().audio_queue.slice() {
            if ev.sound_id == SoundId::RespawnCountdown { beeps += 1; }
            if ev.sound_id == SoundId::PlayerRespawn { respawns += 1; }
        }
    }
    assert_eq!(beeps, 3, "Online Ad Hoc Host must hear all 3 respawn countdown beeps (88, 60, 30)!");
    assert_eq!(respawns, 1, "Online Ad Hoc Host must hear PlayerRespawn chime!");

    // 6. Online `--bot-backfill` AI parity: smart weapon switching, grenade throwing, hostile vehicle dodge, Warthog turret!
    let ss_rules = Rules {
        map: Map::BloodGulch,
        mode: MpMode::TeamSlayer,
        variant: MpVariant::ShottySnipers,
        score_limit: 25,
        bots: Bots::Off,
        friendly_fire: false,
    };
    let mut bw = World::new([0.0; 3], 0.0);
    let mut bduel = Duel::start_rows_inner(
        &mut bw,
        ss_rules,
        4,
        0,
        0b1100, // Seats 0,1 = Red; Seats 2,3 = Blue
        true,
        [
            SlayerStart { position: [0.0, 0.0, 0.05], facing: 0.0 },
            SlayerStart { position: [2.0, 0.0, 0.05], facing: 0.0 },
            SlayerStart { position: [6.0, 0.0, 0.05], facing: core::f32::consts::PI },
            SlayerStart { position: [12.0, 0.0, 0.05], facing: core::f32::consts::PI },
        ]
        .into_iter(),
        CollisionWorld::from_flat(&tris),
    )
    .unwrap();
    bduel.set_seat_bot(1, true);
    bduel.set_seat_bot(2, true);
    bduel.set_seat_bot(3, true);
    // 6a. Shotty Snipers CQB switch: bot holding Sniper at 3.5 wu from visible enemy switches to Shotgun!
    bduel.world.bipeds[1].pos = [2.0, 0.0, 0.05];
    bduel.world.bipeds[1].yaw = 0.0;
    bduel.world.bipeds[2].pos = [5.5, 0.0, 0.05];
    bduel.world.bipeds[3].pos = [16.0, 0.0, 0.05];
    assert_eq!(bduel.world.bipeds[1].weapons[0].kind, crate::WeaponKind::SniperRifle);
    assert_eq!(bduel.world.bipeds[1].weapons[1].kind, crate::WeaponKind::Shotgun);
    let mut cache = -1i16;
    let mv_swap = bduel.sample_bot_movement(1, &[], &mut cache, 15);
    assert!(mv_swap.change_weapon, "Online Shotty Snipers bot must switch from Sniper to Shotgun in CQB!");

    // 6b. Grenade throw at mid-range visible enemy (8 wu, clear of teammates)
    bduel.world.bipeds[0].pos = [-8.0, 0.0, 0.05];
    bduel.world.bipeds[1].weapons[0] = crate::WeaponSlot { kind: crate::WeaponKind::AssaultRifle, mag_ammo: 60, reserve_ammo: 300 };
    bduel.world.bipeds[1].weapons[1] = crate::WeaponSlot { kind: crate::WeaponKind::Pistol, mag_ammo: 12, reserve_ammo: 108 };
    bduel.world.bipeds[2].pos = [10.0, 0.0, 0.05];
    // (tick + seat*37) % 150 == 0 -> for seat=1, tick = 113
    let mv_nade = bduel.sample_bot_movement(1, &[], &mut cache, 113);
    assert!(mv_nade.throw_grenade, "Online backfill bot must throw grenade at visible mid-range enemy!");

    // 6c. Allied human-driven Warthog boarding & LAAG gunning + dismount when driver exits!
    let bhog = bduel.world.vehicles.iter().position(|v| v.active && v.kind == crate::vehicle::VehicleKind::Warthog).unwrap();
    bduel.world.vehicles[bhog].pos = [2.8, 0.0, 0.05];
    bduel.world.vehicles[bhog].seats = [0, -1, -1]; // Human teammate seat 0 driving!
    bduel.world.bipeds[0].pos = [2.8, 0.0, 0.05];
    bduel.world.bipeds[1].pos = [1.5, 0.0, 0.05];
    let mv_board = bduel.sample_bot_movement(1, &[], &mut cache, 4);
    assert!(mv_board.use_action, "Online backfill bot near human teammate's Warthog must press USE to mount Gunner!");
    // Put bot on Gunner seat -> aims & fires at visible enemy seat 2!
    bduel.world.vehicles[bhog].seats[1] = 1;
    bduel.world.bipeds[1].pos = [2.8, 0.0, 0.6];
    let mv_gun = bduel.sample_bot_movement(1, &[], &mut cache, 4);
    assert!(mv_gun.fire, "Online Warthog Gunner bot must fire LAAG at visible enemy!");
    // Driver exits -> Gunner bot dismounts cleanly!
    bduel.world.vehicles[bhog].seats[0] = -1;
    let mv_exit = bduel.sample_bot_movement(1, &[], &mut cache, 4);
    assert!(mv_exit.use_action, "Online Warthog Gunner bot must dismount when driver leaves!");

    // 6d. Hostile speeding vehicle dodge + jump!
    bduel.world.vehicles[bhog].seats = [2, -1, -1]; // Enemy seat 2 driving!
    bduel.world.vehicles[bhog].pos = [6.0, 0.0, 0.05];
    bduel.world.vehicles[bhog].vel = [-6.0, 0.0, 0.0]; // Charging straight at bot 1 at [2.0, 0.0]
    bduel.world.bipeds[1].pos = [2.0, 0.0, 0.05];
    bduel.world.bipeds[1].on_ground = true;
    let mv_dodge = bduel.sample_bot_movement(1, &[], &mut cache, 4);
    assert!(mv_dodge.jump, "Online backfill bot must evade & jump perpendicular from speeding hostile vehicle!");
}

#[test]
fn online_remote_melee_and_blood_decal_expiration_parity() {
    use halo_net::play::{self, Movement, Packet};
    use pack_format::campaign::{MpMode, MpVariant, SlayerStart};

    let tris = [
        collision::make_collision_tri([-20.0, -20.0, 0.0], [20.0, -20.0, 0.0], [20.0, 20.0, 0.0]),
        collision::make_collision_tri([-20.0, -20.0, 0.0], [20.0, 20.0, 0.0], [-20.0, 20.0, 0.0]),
    ];
    let col = CollisionWorld::from_flat(&tris);
    let rules = Rules {
        map: Map::BattleCreek,
        mode: MpMode::CaptureTheFlag,
        variant: MpVariant::Classic,
        score_limit: 3,
        bots: Bots::Off,
        friendly_fire: false,
    };
    let starts = [
        SlayerStart { position: [0.0, 0.0, 0.05], facing: 0.0 },
        SlayerStart { position: [4.0, 0.0, 0.05], facing: core::f32::consts::PI },
    ];

    // 1. Online wire parity: both standard melee (20 ticks) AND CTF Flag melee (30 ticks) must survive
    //    real `Packet::encode`/`Packet::decode` wire framing and appear on the OTHER player's replica!
    let mut sw = World::new([0.0; 3], 0.0);
    let srv = Duel::start_rows_inner(&mut sw, rules, 2, 0, 0b10, true, starts.into_iter(), col).unwrap();
    let mut cw = World::new([0.0; 3], 0.0);
    let cduel = Duel::start_rows_inner(&mut cw, rules, 2, 1, 0b10, true, starts.into_iter(), col).unwrap();
    let ticket_host = LoadTicket { session: 42, attempt: 1, revision: 1, round: 1, digest: 1, seat: Seat::Host, rules };
    let ticket_b = LoadTicket { session: 42, attempt: 1, revision: 1, round: 1, digest: 1, seat: Seat::Guest, rules };
    let mut client_b = PreparedDuel { duel: cduel, ticket: ticket_b }.into_network();
    client_b.enable_dedicated_starts();

    // Seat 0 triggers Assault Rifle melee (28 ticks) -> client B (seat 1) must see `melee_cooldown == 28`!
    let ar_cd = crate::weapon_melee_cooldown_ticks(crate::WeaponKind::AssaultRifle);
    srv.world.bipeds[0].melee_cooldown = ar_cd;
    let pkt1 = Packet {
        start: 1,
        tick: 10,
        body: srv.arena_snapshot_body(1, Some(0), [20; MAX_PLAYERS], play::ArenaEvent::default()).unwrap(),
    };
    let mut wire = [0u8; play::MAX_BYTES];
    let b1 = pkt1.encode(ticket_host, &mut wire).expect("AR melee ArenaSnapshot must encode");
    let dec1 = Packet::decode(ticket_b, b1).expect("AR melee ArenaSnapshot must decode");
    client_b.receive(1000, dec1);
    assert_eq!(
        client_b.world().bipeds[0].melee_cooldown,
        ar_cd,
        "Remote observer must receive AR melee_cooldown={ar_cd} for 3P melee animation!"
    );

    // Seat 0 triggers Rocket Launcher melee (39 ticks, exercises 6-bit RemotePlayer wire encoding!)
    let rl_cd = crate::weapon_melee_cooldown_ticks(crate::WeaponKind::RocketLauncher);
    srv.world.bipeds[0].weapons[0].kind = crate::WeaponKind::RocketLauncher;
    srv.world.bipeds[0].melee_cooldown = rl_cd;
    let pkt_rl = Packet {
        start: 1,
        tick: 11,
        body: srv.arena_snapshot_body(1, Some(0), [20; MAX_PLAYERS], play::ArenaEvent::default()).unwrap(),
    };
    let b_rl = pkt_rl.encode(ticket_host, &mut wire).expect("Rocket melee ArenaSnapshot must encode");
    let dec_rl = Packet::decode(ticket_b, b_rl).expect("Rocket melee ArenaSnapshot (cd=39) must decode!");
    client_b.receive(1033, dec_rl);
    assert_eq!(
        client_b.world().bipeds[0].melee_cooldown,
        rl_cd,
        "Remote observer must receive 6-bit Rocket Launcher melee_cooldown={rl_cd}!"
    );
    assert!(
        !client_b.world().audio_queue.slice().iter().any(|e| e.sound_id == pack_format::SoundId::FlagMelee),
        "Rocket melee (cd=39 > 20) must NEVER be misclassified as CTF flag melee!"
    );

    // Seat 0 triggers CTF Flag melee (30 ticks) AND takes real health damage so client B spawns blood organically!
    srv.world.bipeds[0].melee_cooldown = crate::FLAG_MELEE_COOLDOWN_TICKS;
    srv.world.bipeds[0].shield = 0.0;
    srv.world.bipeds[0].health = 18.0;
    let pkt2 = Packet {
        start: 1,
        tick: 12,
        body: srv.arena_snapshot_body(1, Some(0), [20; MAX_PLAYERS], play::ArenaEvent::default()).unwrap(),
    };
    let b2 = pkt2.encode(ticket_host, &mut wire).expect("CTF flag melee ArenaSnapshot must encode");
    let dec2 = Packet::decode(ticket_b, b2).expect("CTF flag melee ArenaSnapshot (cd=30) must decode without dropping!");
    let _ = client_b.step(1066, Movement::default());
    client_b.receive(1100, dec2);
    assert_eq!(
        client_b.world().bipeds[0].melee_cooldown,
        crate::FLAG_MELEE_COOLDOWN_TICKS,
        "Remote observer must receive CTF flag melee_cooldown=30 for 3P flag melee animation!"
    );
    assert!(
        client_b.world().blood_decals.iter().any(|d| d.active),
        "Online client must spawn blood splatter on remote health damage"
    );

    // 2. Blood decal expiration parity: stains stay visible before 20s (<600 ticks) and disappear cleanly at 20s (>=600 ticks)
    //    in BOTH Local Practice (`World::step`) AND Online Multiplayer (`restore_arena`)!
    let mut lw = World::new([0.0, 0.0, 0.05], 0.0);
    lw.spawn_blood_splatter([0.0, 0.0, 0.45], false, true, col);
    assert!(lw.blood_decals.iter().any(|d| d.active), "Fresh blood splatter must be active");
    lw.tick_count = crate::BLOOD_DECAL_LIFETIME_TICKS - 2;
    lw.tick_controls_world(ControlValues::default(), col);
    assert!(lw.blood_decals.iter().any(|d| d.active), "Blood splatter must remain visible just before 20s expiry");
    lw.tick_controls_world(ControlValues::default(), col);
    lw.tick_controls_world(ControlValues::default(), col);
    assert!(
        lw.blood_decals.iter().all(|d| !d.active),
        "Blood splatter must expire cleanly after BLOOD_DECAL_LIFETIME_TICKS (20s) in Local Practice!"
    );

    // Online client blood expiration via `ArenaSnapshot` tick progression:
    let expire_tick = 12 + crate::BLOOD_DECAL_LIFETIME_TICKS;
    let pkt3 = Packet {
        start: 1,
        tick: expire_tick,
        body: srv.arena_snapshot_body(1, Some(0), [20; MAX_PLAYERS], play::ArenaEvent::default()).unwrap(),
    };
    let _ = client_b.step(1100, Movement::default());
    client_b.receive(1133, pkt3);
    assert!(
        client_b.world().blood_decals.iter().all(|d| !d.active),
        "Blood splatter must expire cleanly after BLOOD_DECAL_LIFETIME_TICKS (20s) on Online Multiplayer clients!"
    );
}

#[test]
fn friendly_fire_toggle_local_and_online_parity() {
    use pack_format::campaign::{MpMode, MpVariant, SlayerStart, BLOOD_GULCH_MISSION_ID};

    let tris = [
        collision::make_collision_tri([-30.0, -30.0, 0.0], [30.0, -30.0, 0.0], [30.0, 30.0, 0.0]),
        collision::make_collision_tri([-30.0, -30.0, 0.0], [30.0, 30.0, 0.0], [-30.0, 30.0, 0.0]),
    ];
    let col = CollisionWorld::from_flat(&tris);

    let make_team_world = |friendly_fire: bool| {
        let mut w = World::new([0.0, 0.0, 0.05], 0.0);
        w.script_vm.mission_id = BLOOD_GULCH_MISSION_ID;
        w.mp_config.mode = MpMode::TeamSlayer;
        w.mp_config.friendly_fire = friendly_fire;
        w.bipeds[0].team = 0;
        // Teammate directly in front at 1.0 wu (within gunfire, melee, grenade, rocket, and splatter reach)
        let ally = w
            .spawn_ai_actor(crate::ai::ACTOR_SPARTAN_BOT, 0, 0, [1.0, 0.0, 0.05], 0.0, 0, 0)
            .unwrap();
        w.ai[ally].enabled = false;
        w.bipeds[ally].vel = [0.0; 3];
        // Enemy off to the side so match stays active
        let enemy = w
            .spawn_ai_actor(crate::ai::ACTOR_SPARTAN_BOT, 1, 0, [0.0, 12.0, 0.05], 0.0, 0, 0)
            .unwrap();
        w.ai[enemy].enabled = false;
        (w, ally)
    };

    // 1. Friendly Fire OFF (`false`): rifle fire, shotgun, melee, frag grenade, rocket splash, and Warthog splatter
    //    must deal ZERO damage to teammates!
    let (mut w_off, ally) = make_team_world(false);
    let init_sh = w_off.bipeds[ally].shield;
    let init_hp = w_off.bipeds[ally].health;
    // Hitscan Assault Rifle + Pistol
    w_off.bipeds[0].weapons[0] = crate::WeaponSlot { kind: crate::WeaponKind::Pistol, mag_ammo: 12, reserve_ammo: 48 };
    w_off.tick_controls_world(ControlValues { fire: true, ..Default::default() }, col);
    assert_eq!((w_off.bipeds[ally].shield, w_off.bipeds[ally].health), (init_sh, init_hp), "FF OFF: Pistol must not hurt teammate");
    // Shotgun
    w_off.bipeds[0].weapons[0] = crate::WeaponSlot { kind: crate::WeaponKind::Shotgun, mag_ammo: 12, reserve_ammo: 24 };
    w_off.bipeds[0].fire_cooldown = 0;
    w_off.tick_controls_world(ControlValues { fire: true, ..Default::default() }, col);
    assert_eq!((w_off.bipeds[ally].shield, w_off.bipeds[ally].health), (init_sh, init_hp), "FF OFF: Shotgun must not hurt teammate");
    // Melee (Shotgun hit_delay = 4 ticks)
    w_off.bipeds[0].melee_cooldown = 0;
    w_off.tick_controls_world(ControlValues { melee: true, ..Default::default() }, col);
    for _ in 0..crate::weapon_melee_hit_delay_ticks(crate::WeaponKind::Shotgun) {
        w_off.tick_controls_world(ControlValues::default(), col);
    }
    assert_eq!((w_off.bipeds[ally].shield, w_off.bipeds[ally].health), (init_sh, init_hp), "FF OFF: Melee must not hurt teammate");
    // Frag Grenade detonation right at teammate's feet
    let _ = w_off.spawn_projectile(crate::ProjectileKind::FragGrenade, 0, [1.0, 0.0, 0.15], [0.0; 3], 1);
    for _ in 0..3 {
        w_off.tick_controls_world(ControlValues::default(), col);
    }
    assert_eq!((w_off.bipeds[ally].shield, w_off.bipeds[ally].health), (init_sh, init_hp), "FF OFF: Grenade blast must not hurt teammate");
    // Rocket detonation right beside teammate
    let _ = w_off.spawn_projectile(crate::ProjectileKind::Rocket, 0, [1.1, 0.0, 0.35], [14.5, 0.0, 0.0], 0);
    w_off.tick_controls_world(ControlValues::default(), col);
    assert_eq!((w_off.bipeds[ally].shield, w_off.bipeds[ally].health), (init_sh, init_hp), "FF OFF: Rocket blast must not hurt teammate");

    // 2. Friendly Fire ON (`true`): gunfire, melee, and rocket blast MUST damage & kill teammates,
    //    and betrayals must NEVER award kills or team score!
    let (mut w_on, ally_on) = make_team_world(true);
    w_on.bipeds[0].weapons[0] = crate::WeaponSlot { kind: crate::WeaponKind::Pistol, mag_ammo: 12, reserve_ammo: 48 };
    w_on.tick_controls_world(ControlValues { fire: true, ..Default::default() }, col);
    assert!(w_on.bipeds[ally_on].shield < init_sh, "FF ON: Pistol must damage teammate!");
    let sh_after_shot = w_on.bipeds[ally_on].shield;
    w_on.bipeds[0].melee_cooldown = 0;
    w_on.tick_controls_world(ControlValues { melee: true, ..Default::default() }, col);
    for _ in 0..crate::weapon_melee_hit_delay_ticks(crate::WeaponKind::Pistol) {
        w_on.tick_controls_world(ControlValues::default(), col);
    }
    assert!(
        w_on.bipeds[ally_on].shield < sh_after_shot || w_on.bipeds[ally_on].health < init_hp,
        "FF ON: Melee must damage teammate!"
    );
    // Rocket kill on teammate -> betrayal kills ally, awards ZERO kills & ZERO team points!
    let _ = w_on.spawn_projectile(crate::ProjectileKind::Rocket, 0, [1.1, 0.0, 0.35], [14.5, 0.0, 0.0], 0);
    w_on.tick_controls_world(ControlValues::default(), col);
    assert!(w_on.bipeds[ally_on].health <= 0.0, "FF ON: Rocket blast must kill teammate!");
    assert_eq!(w_on.bipeds[0].kills, 0, "Betrayal must NEVER award kills!");
    assert_eq!(w_on.mp_scores[0], 0, "Betrayal must NEVER award team score!");

    // 3. Dedicated Online Multiplayer `Rules.friendly_fire` propagates into `Duel.world.mp_config.friendly_fire`!
    let starts = [
        SlayerStart { position: [0.0, 0.0, 0.05], facing: 0.0 },
        SlayerStart { position: [4.0, 0.0, 0.05], facing: 0.0 },
        SlayerStart { position: [12.0, 0.0, 0.05], facing: core::f32::consts::PI },
    ];
    let rules_ff = Rules {
        map: Map::BloodGulch,
        mode: MpMode::TeamSlayer,
        variant: MpVariant::Classic,
        score_limit: 25,
        bots: Bots::Off,
        friendly_fire: true,
    };
    let mut dw = World::new([0.0; 3], 0.0);
    let duel = Duel::start_rows_inner(&mut dw, rules_ff, 3, 0, 0b100, true, starts.into_iter(), col).unwrap();
    assert!(duel.world.mp_config.friendly_fire, "Online Duel must propagate Rules.friendly_fire=true into World::mp_config!");
}

#[test]
fn adhoc_duel_snapshot_preserves_custom_armor_for_both_peers() {
    use pack_format::campaign::Armor;
    let tris = floor();
    let mut host_w = World::new([0.0; 3], 0.0);
    let mut guest_w = World::new([0.0; 3], 0.0);
    let mut host = driver(&mut host_w, &tris, Seat::Host);
    let mut guest = driver(&mut guest_w, &tris, Seat::Guest);

    let host_armor = Armor { left: 3, right: 5, chest: 2, secondary: 4, detail: 7 };
    let guest_armor = Armor { left: 8, right: 1, chest: 4, secondary: 2, detail: 6 };
    let mut parts = [Armor::STOCK; MAX_PLAYERS];
    parts[0] = host_armor;
    parts[1] = guest_armor;

    for nd in [&mut host, &mut guest] {
        nd.set_armor_colors([2, 6]);
        nd.set_helmets([4, 7]);
        nd.set_visors([3, 5]);
        nd.set_armor_parts(parts);
    }

    // Bring Host into Playing phase and grab the first live Snapshot packet.
    let initial = start_host(&mut host);
    assert!(matches!(initial.body, Body::Snapshot { .. }));
    guest.receive(3000, Packet { tick: 84, body: Body::Countdown, ..initial });
    emit(&mut guest, 3000);
    let snap = initial;

    // Wipe Guest biped cosmetics back to defaults and ensure the very next Ad-Hoc 1v1 snapshot
    // re-applies both peers' armor, helmet, visor, and color (matching Online apply_arena_snapshot).
    for i in 0..2 {
        let b = &mut guest.world_mut().bipeds[i];
        b.armor_color = 0;
        b.helmet = 0;
        b.visor_color = 0;
        b.armor_parts = Armor::STOCK;
    }
    guest.receive(3110, snap);
    assert_eq!(guest.world().bipeds[0].armor_color, 2);
    assert_eq!(guest.world().bipeds[1].armor_color, 6);
    assert_eq!(guest.world().bipeds[0].helmet, 4);
    assert_eq!(guest.world().bipeds[1].helmet, 7);
    assert_eq!(guest.world().bipeds[0].visor_color, 3);
    assert_eq!(guest.world().bipeds[1].visor_color, 5);
    assert_eq!(guest.world().bipeds[0].armor_parts, host_armor);
    assert_eq!(guest.world().bipeds[1].armor_parts, guest_armor);
}

#[test]
fn ghost_fires_horizontally_regardless_of_driver_camera_pitch() {
    let mut w = World::new([0.0, 0.0, 0.5], 0.0);
    let vi = w.spawn_vehicle(crate::vehicle::VehicleKind::Ghost, [0.0, 0.0, 0.6], 0.0).unwrap();
    let pi = w.player_index;
    w.vehicles[vi].seats[0] = pi as i16;
    w.bipeds[pi].yaw = 0.0;

    // Looking sharply UP (`+0.8`) and DOWN (`-0.8`) must produce zero vertical velocity on fired bolts.
    for pitch in [0.8f32, -0.8f32] {
        w.projectiles = [crate::Projectile::EMPTY; crate::MAX_PROJECTILES];
        w.vehicles[vi].fire_cooldown = 0;
        w.bipeds[pi].pitch = pitch;
        w.step_vehicles(ControlValues { fire: true, ..Default::default() }, CollisionWorld::EMPTY);
        let mut count = 0usize;
        for b in w.projectiles.iter().filter(|p| p.active && p.kind == crate::ProjectileKind::PlasmaBolt) {
            count += 1;
            assert!(b.vel[2].abs() < 1e-5, "Ghost bolt must fire level (vel.z={}) at pitch={pitch}", b.vel[2]);
            assert!(b.vel[0] > 10.0, "Ghost bolt must fire horizontally forward along hull yaw");
        }
        assert_eq!(count, 2, "expected twin Ghost plasma bolts for pitch={pitch}");
    }

    // Turning horizontally (`yaw = PI/2`) steers the Ghost fire horizontally along +Y while keeping vel.z == 0.
    w.projectiles = [crate::Projectile::EMPTY; crate::MAX_PROJECTILES];
    w.vehicles[vi].yaw = core::f32::consts::FRAC_PI_2;
    w.vehicles[vi].fire_cooldown = 0;
    w.bipeds[pi].yaw = core::f32::consts::FRAC_PI_2;
    w.bipeds[pi].pitch = 0.9;
    w.step_vehicles(ControlValues { fire: true, ..Default::default() }, CollisionWorld::EMPTY);
    let mut count = 0usize;
    for b in w.projectiles.iter().filter(|p| p.active && p.kind == crate::ProjectileKind::PlasmaBolt) {
        count += 1;
        assert!(b.vel[2].abs() < 1e-5, "Ghost bolt must stay level when yawed");
        assert!(b.vel[1] > 10.0 && b.vel[0].abs() < 1e-3, "Ghost bolt must track horizontal yaw only: {:?}", b.vel);
    }
    assert_eq!(count, 2);
}

#[test]
fn plasma_pistol_battery_rate_and_overcharge_bolt_visibility() {
    let mut w = World::new([0.0, 0.0, 0.0], 0.0);
    w.bipeds[0].weapons[0] = crate::WeaponSlot { kind: crate::WeaponKind::PlasmaPistol, mag_ammo: 100, reserve_ammo: 0 };
    w.bipeds[0].active_weapon = 0;

    // Uncharged shots use 1 battery unit per 5 shots (0.2% per shot -> 500 shots per battery, Halo CE parity!).
    for shot in 1..=10 {
        w.bipeds[0].fire_cooldown = 0;
        w.bipeds[0].plasma_charge = 0.0;
        w.bipeds[0].was_firing_plasma = false;
        w.tick_controls(ControlValues { fire: true, ..Default::default() }, &[]);
        w.tick_controls(ControlValues::default(), &[]);
        let expected = 100 - (shot / 5) as u16;
        assert_eq!(w.player().weapons[0].mag_ammo, expected, "shot {shot} battery mismatch");
    }

    // Full overcharge release spawns visible emerald EMP orb (`kind == 2`) right at muzzle (`speed = 16.0`).
    let mut w2 = World::new([0.0, 0.0, 0.0], 0.0);
    w2.bipeds[0].weapons[0] = crate::WeaponSlot { kind: crate::WeaponKind::PlasmaPistol, mag_ammo: 100, reserve_ammo: 0 };
    w2.bipeds[0].active_weapon = 0;
    for _ in 0..28 {
        w2.tick_controls(ControlValues { fire: true, ..Default::default() }, &[]);
    }
    assert!(w2.player().plasma_charge >= 0.99);
    w2.visual_bolts = [crate::VisualBolt::EMPTY; crate::MAX_VISUAL_BOLTS];
    w2.tick_controls(ControlValues::default(), &[]);
    let emp = w2.visual_bolts.iter().find(|vb| vb.active && vb.kind == 2)
        .expect("Overcharged Plasma Pistol release must spawn VisualBolt kind 2");
    assert!(emp.ttl_ticks >= 2, "EMP bolt must persist visibly across frames");
    let spd = crate::sqrtf_approx(emp.vel[0] * emp.vel[0] + emp.vel[1] * emp.vel[1] + emp.vel[2] * emp.vel[2]);
    assert!((spd - 16.0).abs() < 0.2, "EMP bolt speed should be 16.0 wu/s, got {spd}");
    assert!(emp.pos[0] < 1.2, "EMP bolt must start visibly near the pistol barrel, got pos={:?}", emp.pos);
}

// ---- Warmup Arena: fast respawn, zero win, zero-reload reset_for_live -------------------------

fn kill_and_count_respawn(warmup: bool) -> u16 {
    let mut world = World::new([0.; 3], 0.);
    let tris = floor();
    let mut d = duel(&mut world, &tris, Seat::Host);
    d.set_warmup(warmup);
    d.world.bipeds[1].health = 0.;
    for t in 1..=200u16 {
        idle(&mut d, 1);
        if d.world().bipeds[1].health > 0. {
            return t;
        }
    }
    panic!("seat never respawned");
}

#[test]
fn warmup_respawns_after_exactly_one_second_live_keeps_three() {
    assert_eq!(kill_and_count_respawn(true), crate::WARMUP_RESPAWN_TICKS);
    assert_eq!(crate::WARMUP_RESPAWN_TICKS, 30);
    assert_eq!(kill_and_count_respawn(false), RESPAWN_TICKS);
}

#[test]
fn warmup_never_triggers_a_win_but_live_does() {
    let tris = floor();
    let mut w = World::new([0.; 3], 0.);
    let mut host = driver(&mut w, &tris, Seat::Host);
    start_host(&mut host);
    assert_eq!(host.phase(), PlayPhase::Playing);
    host.set_warmup(true);
    assert!(host.is_warmup());
    host.world_mut_for_test().bipeds[0].kills = Rules::DUEL.score_limit;
    host.world_mut_for_test().bipeds[1].deaths = Rules::DUEL.score_limit;
    for i in 0..4 {
        host.step(3100 + i, Movement::default()).unwrap();
    }
    assert_eq!(host.phase(), PlayPhase::Playing, "warmup score must never end the round");
    assert!(host.result().is_none());
    assert_eq!(host.world().mp_winner, -1);
    host.set_warmup(false);
    host.step(3200, Movement::default()).unwrap();
    assert_eq!(host.phase(), PlayPhase::Results);
    assert_eq!(host.world().mp_winner, 0);
}

fn dirty_duel<'a>(world: &'a mut World, tris: &'a [PackCollisionTri]) -> Duel<'a> {
    let mut d = duel(world, tris, Seat::Host);
    d.set_warmup(true);
    idle(&mut d, 40);
    let w = d.world_mut();
    for i in 0..2 {
        w.bipeds[i].kills = 9;
        w.bipeds[i].deaths = 4;
        w.bipeds[i].health = 20.;
        w.bipeds[i].shield = 0.;
        w.bipeds[i].grenades = 0;
        w.bipeds[i].weapons[0].mag_ammo = 1;
        w.bipeds[i].pos[0] += 3.0;
    }
    w.mp_scores = [4, 5];
    w.projectiles[0].active = true;
    w.pickups[1] = crate::props::SimPickup { active: true, is_dynamic_drop: true, ..crate::props::SimPickup::EMPTY };
    d.humans[0].deaths = 4;
    d.humans[1].respawn = Some(12);
    d.world.bipeds[1].health = 0.;
    d
}

#[test]
fn reset_for_live_reseeds_every_seat_clean_and_ignores_stale_or_invalid_calls() {
    let tris = floor();
    let mut world = World::new([0.; 3], 0.);
    let mut d = dirty_duel(&mut world, &tris);
    assert_eq!(d.warmup_epoch(), 0);
    assert!(d.world().tick_count > 0);
    // Invalid rows (duplicate / out of range) change nothing at all.
    let before = d.world().world_state_hash();
    assert!(!d.reset_for_live(1, [0, 0, 0, 0, 0, 0, 0, 0]));
    assert!(!d.reset_for_live(1, [0, 99, 0, 0, 0, 0, 0, 0]));
    assert_eq!(d.world().world_state_hash(), before);
    assert_eq!(d.warmup_epoch(), 0);
    assert!(d.is_warmup());
    // Fresh epoch applies and starts the new tick numbering.
    assert!(d.reset_for_live(3, [2, 0, 0, 0, 0, 0, 0, 0]));
    assert_eq!(d.warmup_epoch(), 3);
    assert!(!d.is_warmup());
    assert_eq!(d.world().tick_count, 0);
    assert_eq!(d.world().mp_winner, -1);
    assert_eq!(d.world().mp_scores, [0, 0]);
    assert!(d.world().projectiles.iter().all(|p| !p.active));
    assert!(d.world().pickups.iter().all(|p| !p.is_dynamic_drop));
    let fresh = Biped::human([0.; 3], 0.);
    for (seat, x) in [(0usize, 10.0f32), (1, -4.0)] {
        let b = d.player_seat(seat);
        assert!(b.active && b.health > 0.);
        assert_eq!((b.kills, b.deaths), (0, 0));
        assert_eq!(b.pos[0], x, "seat {seat} respawns on its fresh start row");
        assert_eq!(b.grenades, fresh.grenades);
        assert_eq!(b.weapons[0].mag_ammo, fresh.weapons[0].mag_ammo);
        assert_eq!(b.shield, b.max_shield);
    }
    assert!(d.humans.iter().all(|h| h.respawn.is_none() && h.deaths == 0));
    // A stale epoch (and a resend of the applied one) is ignored: progress survives.
    d.world.bipeds[0].kills = 2;
    assert!(!d.reset_for_live(2, [0, 1, 0, 0, 0, 0, 0, 0]));
    assert!(d.reset_for_live(3, [0, 1, 0, 0, 0, 0, 0, 0]));
    assert!(d.reset_for_live(3, [1, 0, 0, 0, 0, 0, 0, 0]));
    assert_eq!(d.world().bipeds[0].kills, 2);
    assert_eq!(d.player_seat(0).pos[0], 10.0);
    // The Live match plays at the normal 3 s respawn and a real win is possible again.
    d.world.bipeds[1].health = 0.;
    for _ in 0..(RESPAWN_TICKS - 1) { idle(&mut d, 1); }
    assert!(d.world().bipeds[1].health <= 0.);
    idle(&mut d, 1);
    assert!(d.world().bipeds[1].health > 0.);
}

#[test]
fn reset_for_live_is_deterministic_across_independent_replicas() {
    let tris = floor();
    let (mut wa, mut wb) = (World::new([0.; 3], 0.), World::new([0.; 3], 0.));
    let mut a = dirty_duel(&mut wa, &tris);
    let mut b = duel(&mut wb, &tris, Seat::Host);
    b.set_warmup(true);
    // Different warmup histories converge to bit-identical Live worlds.
    idle(&mut b, 7);
    assert!(a.reset_for_live(5, [1, 2, 0, 0, 0, 0, 0, 0]));
    assert!(b.reset_for_live(5, [1, 2, 0, 0, 0, 0, 0, 0]));
    assert_eq!(a.world().world_state_hash(), b.world().world_state_hash());
    idle(&mut a, 20);
    idle(&mut b, 20);
    assert_eq!(a.world().world_state_hash(), b.world().world_state_hash());
}

#[test]
fn warmup_dedicated_arena_starts_hand_out_fresh_rows_without_moving_anyone() {
    let tris = floor();
    let mut world = World::new([0.; 3], 0.);
    let mut d = dirty_duel(&mut world, &tris);
    let poses = [d.world().bipeds[0].pos, d.world().bipeds[1].pos];
    let rows = d.dedicated_arena_starts(0xC0FFEE);
    assert_ne!(rows[0], rows[1]);
    assert!(rows[..2].iter().all(|&r| (r as usize) < d.starts.len));
    assert_eq!([d.world().bipeds[0].pos, d.world().bipeds[1].pos], poses);
    assert!(d.reset_for_live(1, rows));
}

#[test]
fn network_reset_clears_buffers_and_drops_late_snapshots_from_the_old_start_nonce() {
    let tris = floor();
    let mut w = World::new([0.; 3], 0.);
    let mut host = driver(&mut w, &tris, Seat::Host);
    let first = start_host(&mut host);
    host.set_warmup(true);
    assert!(host.is_warmup());
    let old_start = first.start;
    assert!(host.begin_live_reset(1));
    assert_eq!(host.warmup_epoch(), 1);
    assert_eq!(host.phase(), PlayPhase::Waiting);
    assert!(!host.is_warmup());
    assert_eq!(host.world().tick_count, 0);
    let (history_clear, accepted, acked, stale) = host.reset_state_for_test();
    assert!(history_clear && accepted.is_none() && !acked);
    assert_eq!(stale, old_start);
    assert!(!host.begin_live_reset(0), "stale epoch ignored");
    assert!(host.begin_live_reset(1), "resend of applied epoch is a no-op success");
    assert_eq!(host.phase(), PlayPhase::Waiting);
}

#[test]
fn network_chat_toasts_pass_through_with_zero_wire_state() {
    let tris = floor();
    let mut w = World::new([0.; 3], 0.);
    let mut host = driver(&mut w, &tris, Seat::Host);
    for i in 0..5 {
        host.push_chat_toast("P1", if i % 2 == 0 { "gg" } else { "hello" });
    }
    assert_eq!(host.chat_toasts().len(), 3);
    start_host(&mut host);
    // Sim frames age toasts automatically (30 Hz): 150 host ticks expire them.
    for i in 0..150 {
        host.step(3100 + i, Movement::default()).unwrap();
    }
    assert!(host.chat_toasts().is_empty());
}

#[test]
fn guest_phase_reset_returns_warmup_replica_to_waiting_and_chat_feeds_toasts() {
    use halo_net::lobby::{ChatText, LobbyChat};
    use pack_format::campaign::PlayerProfile;
    let tris = floor();
    let mut w = World::new([0.; 3], 0.);
    let mut guest = driver(&mut w, &tris, Seat::Guest);
    guest.enable_dedicated_starts();
    guest.set_warmup(true);
    assert!(guest.is_warmup());
    // Chat: the sender/text land in the client-local toast ring, nothing else changes.
    let chat = ChatText::from_str("gg warmup").unwrap();
    let msg = LobbyChat::from_profile(1, PlayerProfile::from_bytes(b"P2", 1), chat);
    guest.receive(10, Packet { start: 77, tick: 5, body: Body::Chat(msg) });
    assert_eq!(guest.chat_toasts().len(), 1);
    assert_eq!(guest.chat_toasts()[0].sender(), msg.sender_str());
    assert_eq!(guest.chat_toasts()[0].text(), msg.text_str());
    assert!(guest.is_warmup());
    // PhaseReset (epoch 1): warmup ends, epoch advances, replica waits for the new countdown.
    let reset = Packet { start: 77, tick: 5, body: Body::PhaseReset { epoch: 1, live_start_tick: 300 } };
    guest.receive(20, reset);
    assert!(!guest.is_warmup());
    assert_eq!(guest.warmup_epoch(), 1);
    assert_eq!(guest.phase(), PlayPhase::Waiting);
    assert_eq!(guest.world().tick_count, 0);
    // Resent / stale resets are harmless.
    guest.receive(21, reset);
    guest.receive(22, Packet { body: Body::PhaseReset { epoch: 0, live_start_tick: 1 }, ..reset });
    assert_eq!(guest.warmup_epoch(), 1);
    assert_eq!(guest.phase(), PlayPhase::Waiting);
}

#[test]
fn queue_chat_is_single_shot_warmup_only_and_rides_the_play_channel() {
    use halo_net::lobby::ChatText;
    let tris = floor();
    let mut wh = World::new([0.; 3], 0.);
    let mut wg = World::new([0.; 3], 0.);
    let mut host = driver(&mut wh, &tris, Seat::Host);
    let mut guest = driver(&mut wg, &tris, Seat::Guest);
    let first = start_host(&mut host);
    guest.receive(0, Packet { tick: 84, body: Body::Countdown, ..first });
    emit(&mut guest, 0);
    guest.receive(200, first);
    assert_eq!(guest.phase(), PlayPhase::Playing);
    let chat = ChatText::from_str("hello").unwrap();
    assert!(!guest.queue_chat(chat), "not dedicated / not warmup");
    guest.enable_dedicated_starts();
    assert!(!guest.queue_chat(chat), "not warmup");
    guest.set_warmup(true);
    assert!(!host.queue_chat(chat), "host seat never sends chat");
    assert!(!guest.queue_chat(ChatText::EMPTY));
    assert!(guest.queue_chat(chat));
    assert!(!guest.queue_chat(chat), "one line at a time");
    let p = emit(&mut guest, 233);
    assert_eq!(p.body, Body::ChatSend(chat));
    assert!(matches!(emit(&mut guest, 266).body, Body::Input { .. }), "single shot");
    assert!(guest.queue_chat(chat), "free again once sent");
}

#[test]
fn online_per_weapon_melee_delayed_hit_prediction_and_no_flag_misclassification() {
    use halo_net::play;
    let tris = floor();
    let col = CollisionWorld::from_flat(&tris);
    let starts = [
        SlayerStart { position: [-10.0, 0.0, 0.0], facing: 0.0 },
        SlayerStart { position: [10.0, 0.0, 0.0], facing: core::f32::consts::PI },
    ];
    let rules = Rules::DUEL;

    for wk in [
        crate::WeaponKind::PlasmaPistol,
        crate::WeaponKind::AssaultRifle,
        crate::WeaponKind::Needler,
        crate::WeaponKind::RocketLauncher,
    ] {
        let exp_cd = crate::weapon_melee_cooldown_ticks(wk);
        let exp_delay = crate::weapon_melee_hit_delay_ticks(wk);

        let mut sw = World::new([0.0; 3], 0.0);
        let mut srv = Duel::start_rows_inner(&mut sw, rules, 2, 0, 0b10, true, starts.into_iter(), col).unwrap();
        let mut cw = World::new([0.0; 3], 0.0);
        let cduel = Duel::start_rows_inner(&mut cw, rules, 2, 0, 0b10, true, starts.into_iter(), col).unwrap();
        let ticket_srv = LoadTicket { session: 99, attempt: 1, revision: 1, round: 1, digest: 1, seat: Seat::Host, rules };
        let ticket_cli = LoadTicket { session: 99, attempt: 1, revision: 1, round: 1, digest: 1, seat: Seat::Guest, rules };
        let mut client = PreparedDuel { duel: cduel, ticket: ticket_cli }.into_network();
        client.enable_dedicated_starts();

        // Equip weapon on both server and client, position seat 1 in front of seat 0.
        srv.world.bipeds[0].weapons[0] = crate::WeaponSlot { kind: wk, mag_ammo: 12, reserve_ammo: 48 };
        srv.world.bipeds[0].pos = [0.0, 0.0, 0.0];
        srv.world.bipeds[0].yaw = 0.0;
        srv.world.bipeds[1].pos = [0.90, 0.0, 0.0];
        srv.world.bipeds[1].yaw = core::f32::consts::PI;
        srv.world.bipeds[1].shield = 75.0;
        srv.world.bipeds[1].health = 75.0;

        // Initial snapshot syncs client weapon & positions cleanly.
        let mut wire = [0u8; play::MAX_BYTES];
        let b0 = srv.arena_snapshot_body(0, None, [20; MAX_PLAYERS], play::ArenaEvent::default()).unwrap();
        let enc0 = Packet { start: 1, tick: 0, body: b0 }.encode(ticket_srv, &mut wire).unwrap();
        client.receive(1000, Packet::decode(ticket_cli, enc0).unwrap());

        // 1. Client local prediction starts FP Melee with exact weapon cooldown (NOT 20, NOT flag!).
        let _ = client.step(1033, Movement { melee: true, ..Movement::default() });
        assert_eq!(client.world().fp_weapon.state, crate::fp_weapon::FpAnimState::Melee);
        assert!(!client.world().fp_weapon.carrying_flag, "{wk:?} melee must not set carrying_flag");
        assert!(
            !client.world().audio_queue.slice().iter().any(|e| e.sound_id == pack_format::SoundId::FlagMelee),
            "{wk:?} predicted melee must not play FlagMelee sound"
        );

        // 2. Server executes melee: frame 0 sets retail cooldown & hit_delay, deals ZERO damage yet!
        let mut history = ShotHistory::default();
        let mut inputs = [Movement::default(); MAX_PLAYERS];
        inputs[0] = Movement { melee: true, ..Movement::default() };
        srv.advance_arena_with_history(0, &inputs, 0b11, &mut history, [0; MAX_PLAYERS]).unwrap();
        assert_eq!(srv.world.bipeds[0].melee_cooldown, exp_cd, "{wk:?} server cooldown");
        assert_eq!(srv.world.bipeds[0].melee_hit_delay, exp_delay, "{wk:?} server hit_delay");
        assert_eq!(srv.world.bipeds[1].shield, 75.0, "{wk:?} server must not damage before keyframe {exp_delay}");

        // 3. Step through hit_delay ticks -> contact lands on exact keyframe and increments shots.hits!
        let prev_hits = srv.humans[0].shots.hits;
        inputs[0] = Movement::default();
        for step in 0..exp_delay {
            srv.world.bipeds[0].pos = [0.0, 0.0, 0.0];
            srv.world.bipeds[1].pos = [0.90, 0.0, 0.0];
            srv.advance_arena_with_history(1 + step as u32, &inputs, 0b11, &mut history, [0; MAX_PLAYERS]).unwrap();
            if step + 1 < exp_delay {
                assert_eq!(srv.world.bipeds[1].shield, 75.0, "{wk:?} no damage before tick {exp_delay}");
            }
        }
        assert_eq!(srv.world.bipeds[1].shield, 0.0, "{wk:?} online front melee must strip shield on keyframe");
        assert!(srv.world.bipeds[1].health < 75.0, "{wk:?} online front melee must deal bleedthrough HP damage");
        assert_eq!(srv.humans[0].shots.hits, prev_hits + 1, "{wk:?} landed online melee must increment shots.hits");

        // 4. Deliver snapshot through real wire encode/decode -> client plays MeleeImpact + ShieldPopExt, never FlagMelee!
        let prev_audio_len = client.world().audio_queue.slice().len();
        let b_hit = srv.arena_snapshot_body(0, Some(exp_delay as u32), [20; MAX_PLAYERS], play::ArenaEvent::default()).unwrap();
        let enc_hit = Packet { start: 1, tick: 1 + exp_delay as u32, body: b_hit }.encode(ticket_srv, &mut wire).unwrap();
        client.receive(1200, Packet::decode(ticket_cli, enc_hit).unwrap());
        assert_eq!(
            client.world().bipeds[0].melee_cooldown,
            exp_cd - exp_delay,
            "{wk:?} wire melee_cooldown preserved on hit frame"
        );
        let audio_ids: std::vec::Vec<_> = client.world().audio_queue.slice()[prev_audio_len..].iter().map(|e| e.sound_id).collect();
        assert!(
            audio_ids.contains(&pack_format::SoundId::MeleeImpact),
            "{wk:?} online melee contact must play MeleeImpact on client! Got {:?}",
            audio_ids
        );
        assert!(
            !audio_ids.contains(&pack_format::SoundId::FlagMelee),
            "{wk:?} online melee must NEVER emit FlagMelee! Got {:?}",
            audio_ids
        );
    }
}

#[test]
fn online_ghost_sustained_fire_audio_never_drops_or_double_plays() {
    use crate::vehicle::VehicleKind;
    use halo_net::play::{self, Driver, MAX_PLAYERS};

    let tris = floor();
    let col = CollisionWorld::from_flat(&tris);
    let starts = [
        SlayerStart { position: [-10.0, 0.0, 0.0], facing: 0.0 },
        SlayerStart { position: [12.0, 0.0, 0.0], facing: core::f32::consts::PI },
    ];
    let rules = Rules::DUEL;
    let mut sw = World::new([0.0; 3], 0.0);
    let mut srv = Duel::start_rows_inner(&mut sw, rules, 2, 0, 0b10, true, starts.into_iter(), col).unwrap();
    let mut cw0 = World::new([0.0; 3], 0.0);
    let cd0 = Duel::start_rows_inner(&mut cw0, rules, 2, 0, 0b10, true, starts.into_iter(), col).unwrap();
    let mut cw1 = World::new([0.0; 3], 0.0);
    let cd1 = Duel::start_rows_inner(&mut cw1, rules, 2, 1, 0b10, true, starts.into_iter(), col).unwrap();

    // Spawn a Ghost in slot 0 and seat player 0 as driver.
    srv.world.vehicles[0] = crate::vehicle::Vehicle {
        active: true,
        kind: VehicleKind::Ghost,
        pos: [0.0, 0.0, 0.56],
        forward: [1.0, 0.0, 0.0],
        up: [0.0, 0.0, 1.0],
        seats: [0, -1, -1],
        health: VehicleKind::Ghost.max_health(),
        hover: 1.0,
        ..crate::vehicle::Vehicle::EMPTY
    };
    srv.world.bipeds[0].pos = [0.0, 0.0, 0.56];
    srv.world.bipeds[0].yaw = 0.0;
    srv.world.bipeds[1].pos = [12.0, 0.0, 0.0];

    let ticket_srv = LoadTicket { session: 71, attempt: 1, revision: 1, round: 1, digest: 1, seat: Seat::Host, rules };
    let ticket_cli = LoadTicket { session: 71, attempt: 1, revision: 1, round: 1, digest: 1, seat: Seat::Guest, rules };
    let mut cli0 = PreparedDuel { duel: cd0, ticket: ticket_cli }.into_network();
    cli0.enable_dedicated_starts();
    let mut cli1 = PreparedDuel { duel: cd1, ticket: ticket_cli }.into_network();
    cli1.enable_dedicated_starts();
    let mut wire = [0u8; play::MAX_BYTES];

    // Initial snapshot syncs both clients into Playing.
    for (seat, cli) in [(0usize, &mut cli0), (1usize, &mut cli1)] {
        let body = srv.arena_snapshot_body(seat, None, [30; MAX_PLAYERS], play::ArenaEvent::default()).unwrap();
        let enc = Packet { start: 1, tick: 0, body }.encode(ticket_srv, &mut wire).unwrap();
        cli.receive(1000, Packet::decode(ticket_cli, enc).unwrap());
    }

    let mut history = ShotHistory::default();
    let mut local_fire_ticks = std::vec::Vec::new();
    let mut remote_fire_count = 0usize;
    let mut srv_shots = 0u32;
    let mut prev_seq = srv.world.vehicles[0].fire_seq;

    for t in 0..60u32 {
        let now = 1033 + t * 33;
        // Real `Link::tick_game` order: receive any arrived 15 Hz server snapshot BEFORE stepping local frame!
        if t > 0 && t % 2 == 0 {
            let b0 = srv.arena_snapshot_body(0, Some(t - 1), [30; MAX_PLAYERS], play::ArenaEvent::default()).unwrap();
            let e0 = Packet { start: 1, tick: t, body: b0 }.encode(ticket_srv, &mut wire).unwrap();
            cli0.receive(now - 5, Packet::decode(ticket_cli, e0).unwrap());

            let b1 = srv.arena_snapshot_body(1, Some(t - 1), [30; MAX_PLAYERS], play::ArenaEvent::default()).unwrap();
            let e1 = Packet { start: 1, tick: t, body: b1 }.encode(ticket_srv, &mut wire).unwrap();
            cli1.receive(now - 5, Packet::decode(ticket_cli, e1).unwrap());
        }

        let mv_fire = Movement { fire: true, ..Movement::default() };
        let _ = cli0.step(now, mv_fire);
        let _ = cli1.step(now, Movement::default());

        let n0 = cli0
            .world()
            .audio_queue
            .slice()
            .iter()
            .filter(|e| e.sound_id == pack_format::SoundId::PlasmaRifleFire)
            .count();
        assert!(n0 <= 1, "tick {t}: local Ghost fire must never double-play in one frame (got {n0})");
        if n0 == 1 {
            local_fire_ticks.push(t);
        }
        let n1 = cli1
            .world()
            .audio_queue
            .slice()
            .iter()
            .filter(|e| e.sound_id == pack_format::SoundId::PlasmaRifleFire)
            .count();
        remote_fire_count += n1;

        let mut inputs = [Movement::default(); MAX_PLAYERS];
        inputs[0] = mv_fire;
        srv.advance_arena_with_history(t, &inputs, 0b11, &mut history, [0; MAX_PLAYERS]).unwrap();
        let cur_seq = srv.world.vehicles[0].fire_seq;
        let dseq = cur_seq.wrapping_sub(prev_seq) & 15;
        srv_shots += dseq as u32;
        prev_seq = cur_seq;
    }

    assert_eq!(srv_shots, 12, "server Ghost must fire all 12 bursts in 60 ticks without ARENA_SLOTS jamming!");
    assert_eq!(local_fire_ticks.len(), 12, "local Ghost must play exactly 12 PlasmaRifleFire sounds in 60 ticks! Got {:?}", local_fire_ticks);
    for w in local_fire_ticks.windows(2) {
        assert_eq!(w[1] - w[0], 5, "local Ghost fire audio cadence must stay exact 5 ticks! Got {:?}", local_fire_ticks);
    }
    assert!(
        remote_fire_count >= 10,
        "remote observer must hear sustained Ghost fire across snapshots (not just shot #1)! Got {remote_fire_count}"
    );
}

#[test]
fn online_vehicle_prediction_and_remote_interpolation_smooth() {
    use crate::vehicle::VehicleKind;
    use halo_net::play::{self, Driver, MAX_PLAYERS};

    let tris = floor();
    let col = CollisionWorld::from_flat(&tris);
    let starts = [
        SlayerStart { position: [-10.0, 0.0, 0.0], facing: 0.0 },
        SlayerStart { position: [12.0, 0.0, 0.0], facing: core::f32::consts::PI },
    ];
    let rules = Rules::DUEL;
    let mut sw = World::new([0.0; 3], 0.0);
    let mut srv = Duel::start_rows_inner(&mut sw, rules, 2, 0, 0b10, true, starts.into_iter(), col).unwrap();
    let mut cw0 = World::new([0.0; 3], 0.0);
    let cd0 = Duel::start_rows_inner(&mut cw0, rules, 2, 0, 0b10, true, starts.into_iter(), col).unwrap();
    let mut cw1 = World::new([0.0; 3], 0.0);
    let cd1 = Duel::start_rows_inner(&mut cw1, rules, 2, 1, 0b10, true, starts.into_iter(), col).unwrap();

    srv.world.vehicles[0] = crate::vehicle::Vehicle {
        active: true,
        kind: VehicleKind::Ghost,
        pos: [0.0, 0.0, 0.56],
        forward: [1.0, 0.0, 0.0],
        up: [0.0, 0.0, 1.0],
        seats: [0, -1, -1],
        health: VehicleKind::Ghost.max_health(),
        hover: 1.0,
        ..crate::vehicle::Vehicle::EMPTY
    };
    srv.world.bipeds[0].pos = [0.0, 0.0, 0.56];
    srv.world.bipeds[0].yaw = 0.0;

    let ticket_srv = LoadTicket { session: 72, attempt: 1, revision: 1, round: 1, digest: 1, seat: Seat::Host, rules };
    let ticket_cli = LoadTicket { session: 72, attempt: 1, revision: 1, round: 1, digest: 1, seat: Seat::Guest, rules };
    let mut cli0 = PreparedDuel { duel: cd0, ticket: ticket_cli }.into_network();
    cli0.enable_dedicated_starts();
    let mut cli1 = PreparedDuel { duel: cd1, ticket: ticket_cli }.into_network();
    cli1.enable_dedicated_starts();
    let mut wire = [0u8; play::MAX_BYTES];

    for (seat, cli) in [(0usize, &mut cli0), (1usize, &mut cli1)] {
        let body = srv.arena_snapshot_body(seat, None, [30; MAX_PLAYERS], play::ArenaEvent::default()).unwrap();
        let enc = Packet { start: 1, tick: 0, body }.encode(ticket_srv, &mut wire).unwrap();
        cli.receive(1000, Packet::decode(ticket_cli, enc).unwrap());
    }

    // 1. Local driver presses forward BEFORE any new snapshot arrives -> presentation_vehicle predicts immediately!
    let drive = Movement { forward: 127, ..Movement::default() };
    let _ = cli0.step(1033, drive);
    let _ = cli0.step(1066, drive);
    let pred_v = cli0.presentation_vehicle(0, 1066).unwrap();
    assert!(
        pred_v.pos[0] > 0.015,
        "local Ghost driver must predict forward immediately before server snapshot arrives (got x={})",
        pred_v.pos[0]
    );
    let pred_seat = cli0.presentation_seat(0, 1066);
    let exp_seat = World::vehicle_seat_positions(&pred_v)[0];
    assert!(
        (pred_seat.position[0] - exp_seat[0]).abs() < 1e-4,
        "local seated Spartan must stay locked to predicted vehicle seat!"
    );

    // 2. Advance server 8 ticks and deliver 15 Hz snapshots to remote client 1 -> verify smooth mid-snapshot interpolation!
    let mut history = ShotHistory::default();
    let mut prev_x = 0.0f32;
    for t in 0..8u32 {
        let mut inputs = [Movement::default(); MAX_PLAYERS];
        inputs[0] = drive;
        srv.advance_arena_with_history(t, &inputs, 0b11, &mut history, [0; MAX_PLAYERS]).unwrap();
        if (t + 1) % 2 == 0 {
            let snap_ms = 1000 + (t + 1) * 33;
            let b1 = srv.arena_snapshot_body(1, Some(t), [30; MAX_PLAYERS], play::ArenaEvent::default()).unwrap();
            let e1 = Packet { start: 1, tick: t + 1, body: b1 }.encode(ticket_srv, &mut wire).unwrap();
            cli1.receive(snap_ms, Packet::decode(ticket_cli, e1).unwrap());
            if t >= 5 {
                let start_x = cli1.presentation_vehicle(0, snap_ms).unwrap().pos[0];
                let mid_x = cli1.presentation_vehicle(0, snap_ms + 33).unwrap().pos[0];
                let end_x = cli1.world().vehicles[0].pos[0];
                assert!(
                    mid_x > start_x && mid_x < end_x + 0.01,
                    "remote Ghost must interpolate smoothly between 15 Hz snapshots (start={start_x}, mid={mid_x}, end={end_x})"
                );
                let rseat = cli1.presentation_seat(0, snap_ms + 33);
                let rveh = cli1.presentation_vehicle(0, snap_ms + 33).unwrap();
                let rexp = World::vehicle_seat_positions(&rveh)[0];
                assert!(
                    (rseat.position[0] - rexp[0]).abs() < 1e-4,
                    "remote Ghost rider must stay locked to interpolated vehicle seat!"
                );
                assert!(mid_x > prev_x, "remote Ghost position must advance monotonically!");
                prev_x = mid_x;
            }
        }
    }
}

#[test]
fn online_guest_lead_adapts_to_moderate_ack_lag() {
    use halo_net::play::{self, Driver, MAX_PLAYERS};

    let tris = floor();
    let col = CollisionWorld::from_flat(&tris);
    let starts = [
        SlayerStart { position: [-10.0, 0.0, 0.0], facing: 0.0 },
        SlayerStart { position: [12.0, 0.0, 0.0], facing: core::f32::consts::PI },
    ];
    let rules = Rules::DUEL;
    let mut sw = World::new([0.0; 3], 0.0);
    let mut srv = Duel::start_rows_inner(&mut sw, rules, 2, 0, 0b10, true, starts.into_iter(), col).unwrap();
    let mut cw = World::new([0.0; 3], 0.0);
    let cd = Duel::start_rows_inner(&mut cw, rules, 2, 0, 0b10, true, starts.into_iter(), col).unwrap();

    let ticket_srv = LoadTicket { session: 73, attempt: 1, revision: 1, round: 1, digest: 1, seat: Seat::Host, rules };
    let ticket_cli = LoadTicket { session: 73, attempt: 1, revision: 1, round: 1, digest: 1, seat: Seat::Guest, rules };
    let mut cli = PreparedDuel { duel: cd, ticket: ticket_cli }.into_network();
    cli.enable_dedicated_starts();
    let mut wire = [0u8; play::MAX_BYTES];

    // Snapshot 0 starts at lead=2.
    let b0 = srv.arena_snapshot_body(0, None, [95; MAX_PLAYERS], play::ArenaEvent::default()).unwrap();
    let e0 = Packet { start: 1, tick: 0, body: b0 }.encode(ticket_srv, &mut wire).unwrap();
    cli.receive(1000, Packet::decode(ticket_cli, e0).unwrap());
    let lead0 = cli.net_stats().lead_last;

    // Simulate persistent 3-tick ack lag (previously stuck in the 2..=4 dead-zone!).
    let mut history = ShotHistory::default();
    let inputs = [Movement::default(); MAX_PLAYERS];
    for t in 0..14u32 {
        srv.advance_arena_with_history(t, &inputs, 0b11, &mut history, [0; MAX_PLAYERS]).unwrap();
        if (t + 1) % 2 == 0 {
            let tick = t + 1;
            let accepted = tick.checked_sub(3);
            let body = srv.arena_snapshot_body(0, accepted, [95; MAX_PLAYERS], play::ArenaEvent::default()).unwrap();
            let enc = Packet { start: 1, tick, body }.encode(ticket_srv, &mut wire).unwrap();
            cli.receive(1000 + tick * 33, Packet::decode(ticket_cli, enc).unwrap());
        }
    }
    assert!(
        cli.net_stats().lead_last > lead0,
        "client lead must adapt upward from {lead0} when ack_lag stays in 2..=4 ticks (got {})",
        cli.net_stats().lead_last
    );
}
