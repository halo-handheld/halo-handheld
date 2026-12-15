extern crate std;

use super::*;
use crate::{controls::BindingTable, collision::make_collision_tri};
use halo_net::lobby::{Bots, Map};
use pack_format::{InputTick, PackCollisionTri, campaign::{Difficulty, MpMode}};

fn floor() -> [PackCollisionTri; 2] {
    [
        make_collision_tri([-20., -20., 0.], [20., -20., 0.], [20., 20., 0.]),
        make_collision_tri([-20., -20., 0.], [20., 20., 0.], [-20., 20., 0.]),
    ]
}

fn at(x: f32) -> SlayerStart {
    SlayerStart { position: [x, 0., 0.], facing: 0. }
}

fn duel<'a>(w: &'a mut World, tris: &'a [PackCollisionTri], local: Seat) -> Duel<'a> {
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
    for deaths in 1..=3 {
        for b in &mut d.world.bipeds[..2] { b.health = 0.; }
        d.world.bipeds[0].deaths = deaths; // already credited by the kill path
        idle(&mut d, RESPAWN_TICKS - 1);
        assert_eq!(d.world().respawn_timer, 1);
        assert_eq!(d.world().mp_deaths, deaths);
        for seat in SEATS {
            assert_eq!(d.respawn_ticks(seat), Some(1));
            assert_eq!(d.player(seat).deaths, deaths);
        }
        let action = Movement { forward: 127, jump: true, ..Movement::default() };
        d.advance(Frame { tick: d.world().tick_count, host: action, guest: action }).unwrap();
        assert_eq!(d.world().death_cam_ticks, 0);
        assert_eq!(d.player(Seat::Host).kills, 7);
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
    for (map, name, count) in [(Map::BattleCreek, "beavercreek", 22), (Map::BloodGulch, "bloodgulch", 16)] {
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
