use halo_net::lobby::{LoadTicket, Rules, Seat};
use halo_net::play::{Body, Movement, Packet, Player, COUNTDOWN_TICKS, MAX_BYTES};

fn ticket(seat: Seat) -> LoadTicket {
    LoadTicket { seat, session: 10, attempt: 11, revision: 12, round: 13,
        digest: 14, rules: Rules::DUEL }
}

fn frame(body: Body) -> Packet { Packet { start: 50, tick: 0, body } }

fn snapshot(accepted: Option<u32>, players: [Player; 2]) -> Body {
    Body::Snapshot { effects: Default::default(), accepted, players, pickups: Default::default(), projectiles: Default::default() }
}

fn players() -> [Player; 2] {
    [
        Player { position: [1., 2., -3.], pitch: -1.38, health: 75., grounded: true,
            kills: 2, coyote: 4, next_start: 1, ..Player::default() },
        Player { respawn: Some(89), deaths: 2, death_ticks: 1, next_start: 3, ..Player::default() },
    ]
}

#[test]
fn mp08c_frames_bind_peer_direction_round_and_exact_length() {
    let m = Movement {
        jump: true, melee: true, change_weapon: true, fire: true, reload: true,
        use_action: true, throw_grenade: true, change_grenade: true,
        pitch: -120, right: 52, sensitivity: 8, ..Movement::default()
    };
    for (sender, receiver, body, size) in [
        (Seat::Host, Seat::Guest, Body::Countdown, 32),
        (Seat::Guest, Seat::Host, Body::Ack, 32),
        (Seat::Guest, Seat::Host, Body::Input { count: 3, samples: [m, m.held(), m] }, 50),
        (Seat::Host, Seat::Guest, snapshot(Some(u32::MAX), players()), 231),
    ] {
        let packet = frame(body);
        let mut buf = [0; MAX_BYTES];
        let data = packet.encode(ticket(sender), &mut buf).unwrap();
        assert_eq!(data.len(), size);
        assert_eq!(Packet::decode(ticket(receiver), data), Some(packet));
        assert_eq!(Packet::decode(ticket(sender), data), None);
        for len in 0..size { assert_eq!(Packet::decode(ticket(receiver), &data[..len]), None); }
        for i in [0, 4, 6, 8, 12, 16, 20] {
            let mut bad = data.to_vec();
            bad[i] ^= 1;
            assert_eq!(Packet::decode(ticket(receiver), &bad), None);
        }
    }
}

#[test]
fn mp08c_rejects_invalid_actions_timers_floats_and_impossible_acknowledgments() {
    let mut buf = [0; MAX_BYTES];
    let host = ticket(Seat::Host);
    let guest = ticket(Seat::Guest);
    let mut packet = frame(Body::Ack);
    packet.tick = COUNTDOWN_TICKS;
    assert!(Packet::decode(host, packet.encode(guest, &mut buf).unwrap()).is_none());
    frame(Body::Input { count: 1, samples: [Movement::default(); 3] }).encode(guest, &mut buf).unwrap();
    buf[37] = 2; // reserved bit 9 in u16 flags
    assert!(Packet::decode(host, &buf[..38]).is_none());
    buf[37] = 0xB0; // sensitivity = 11 (> 10) in bits 12..15
    assert!(Packet::decode(host, &buf[..38]).is_none());
    let valid = players();
    for bad in [
        Player { anim_phase: f32::NAN, ..valid[0] }, Player { anim_clip: 5, ..valid[0] },
        Player { yaw: f32::NAN, ..valid[0] }, Player { health: 0., ..valid[0] },
        Player { velocity: [0., f32::INFINITY, 0.], ..valid[0] },
        Player { jump_buffer: 5, ..valid[0] }, Player { respawn: Some(91), ..valid[1] },
    ] {
        let p = frame(snapshot(None, [valid[0], bad]));
        assert!(Packet::decode(guest, p.encode(host, &mut buf).unwrap()).is_none());
    }
    for t in [0, 1, 0x8000_0000] {
        let p = frame(snapshot(Some(t), valid));
        assert!(Packet::decode(guest, p.encode(host, &mut buf).unwrap()).is_none());
    }
}

#[test]
fn mp08d_result_requires_one_winner_and_consistent_round_and_deaths() {
    let mut buf = [0; MAX_BYTES];
    let host = ticket(Seat::Host);
    let guest = ticket(Seat::Guest);
    for (kills, deaths) in [([14, 14], [14, 14]), ([15, 15], [15, 15]),
        ([16, 0], [0, 16]), ([0, 15], [14, 0])] {
        let ack = frame(Body::ResultAck { kills, deaths });
        assert_eq!(Packet::decode(host, ack.encode(guest, &mut buf).unwrap()), None);
        let mut players = players();
        for i in 0..2 { players[i].kills = kills[i]; players[i].deaths = deaths[i]; }
        let snapshot = frame(snapshot(None, players));
        let decoded = Packet::decode(guest, snapshot.encode(host, &mut buf).unwrap());
        // A 14-14 tie is a legal mid-round snapshot but cannot close a round.
        assert_eq!(decoded, (kills == [14, 14]).then_some(snapshot));
    }
    let ack = frame(Body::ResultAck { kills: [7, 15], deaths: [16, 7] });
    let data = ack.encode(guest, &mut buf).unwrap();
    assert_eq!(Packet::decode(host, data), Some(ack));
    assert_eq!(Packet::decode(guest, data), None);
    assert_eq!(Packet::decode(LoadTicket { round: host.round+1, ..host }, data), None);
}

#[test]
fn mp08d_inventory_slot_and_item_ids_are_validated_for_both_seats() {
    use halo_net::play::{Inventory, InventorySlot};
    let mut actors = players();
    actors[1].inventory = Inventory {
        active: 1,
        slots: [InventorySlot { kind: 0, magazine: 7, reserve: 512 },
                InventorySlot { kind: 1, magazine: 2, reserve: 100 }],
    };
    let packet = frame(snapshot(None, actors));
    let mut buf = [0; MAX_BYTES];
    let len = packet.encode(ticket(Seat::Host), &mut buf).unwrap().len();
    let guest = ticket(Seat::Guest);
    assert_eq!(Packet::decode(guest, &buf[..len]), Some(packet));
    for offset in [37 + 60, 37 + 89 + 60] {
        for (field, value) in [(0, 2), (1, 8), (6, 255)] {
            let mut bad = buf;
            bad[offset + field] = value;
            assert_eq!(Packet::decode(guest, &bad[..len]), None);
        }
    }
}

#[test]
fn mp08d_confirmed_ranged_feedback_has_valid_ids_and_bounded_timers() {
    let mut actors = players();
    let p = &mut actors[0];
    p.shots = halo_net::play::Shots { fired: 65535, hits: 300, last_kind: 1 };
    p.assisted = true;
    p.fire_cooldown = 8;
    p.reload_timer = 67;
    p.fire_anim_ticks = 10;
    p.hit_flash_ticks = 16;
    p.shield_depleted_ticks = 52;
    let packet = frame(snapshot(None, actors));
    let mut buf = [0; MAX_BYTES];
    let len = packet.encode(ticket(Seat::Host), &mut buf).unwrap().len();
    let guest = ticket(Seat::Guest);
    assert_eq!(Packet::decode(guest, &buf[..len]), Some(packet));
    for offset in [37, 37 + 89] {
        for (field, value) in [(40, 64), (75, 8), (76, 33), (77, 126), (78, 15), (79, 23), (80, 53)] {
            let mut bad = buf;
            bad[offset + field] = value;
            assert_eq!(Packet::decode(guest, &bad[..len]), None);
        }
    }
    let action = Movement { fire: true, reload: true, use_action: true, throw_grenade: true, change_grenade: true, ..Movement::default() };
    assert_eq!(action.held(), Movement::default());
}

#[test]
fn mp08d_pickup_snapshot_is_sparse_and_bounded_even_with_a_full_drop_pool() {
    use halo_net::play::{InventorySlot, pickups::*};
    let mut state = Pickups { count: MAP_ITEMS as u8, ..Pickups::default() };
    for (i, entry) in state.map.iter_mut().enumerate() {
        *entry = if i % 2 == 0 { Availability::Waiting(5400) } else { Availability::Remaining(23) };
    }
    for (i, drop) in state.drops.iter_mut().enumerate() {
        *drop = Some(Drop { position: [i as f32, -3., 0.06], yaw: 1.5,
            item: InventorySlot { kind: 1, magazine: 8, reserve: 116 } });
    }
    let mut actors = players();
    actors[0].pickup = PickupView { grenades: 3, plasma: 2, charge: 8, prompt: Some((MAP_ITEMS + DROPS - 1) as u8),
        notice: 65535, kind: 6, subtype: 8, ticks: 53 };
    let packet = frame(Body::Snapshot { effects: Default::default(), projectiles: Default::default(), accepted: None, players: actors, pickups: state });
    let mut buf = [0; halo_net::play::MAX_BYTES];
    let data = packet.encode(ticket(Seat::Host), &mut buf).unwrap();
    assert_eq!(data.len(), 495);
    assert!(data.len() <= halo_net::transport::RECEIVE_CAP);
    let receiver = ticket(Seat::Guest);
    assert_eq!(Packet::decode(receiver, data), Some(packet));
    for n in 225..data.len() {
        let mut bad = data[..n].to_vec();
        bad[6..8].copy_from_slice(&((n - 32) as u16).to_le_bytes());
        assert!(Packet::decode(receiver, &bad).is_none());
    }
    // Count, sparse masks, zero delay, invalid ID and non-finite position.
    for (at, value) in [(215, (MAP_ITEMS - 1) as u8), (215, (MAP_ITEMS + 1) as u8), (216, 0), (224, 3), (337, 8),
                        (118, 5), (119, 46), (120, (MAP_ITEMS + DROPS) as u8), (121, 8), (122, 11), (123, 91)] {
        let mut bad = data.to_vec();
        bad[at] = value;
        assert!(Packet::decode(receiver, &bad).is_none(), "offset {at}");
    }
    let mut bad = data.to_vec();
    bad[225..227].fill(0);
    assert!(Packet::decode(receiver, &bad).is_none());
    let mut bad = data.to_vec();
    bad[321..325].copy_from_slice(&f32::NAN.to_le_bytes());
    assert!(Packet::decode(receiver, &bad).is_none());

    // Maximum item pressure and active flights must fit together.
    use halo_net::play::projectiles::{Flight, Kind, Projectiles};
    let projectiles = Projectiles(core::array::from_fn(|i| Some(Flight {
        kind: [Kind::Needle, Kind::Rocket, Kind::Sniper, Kind::FragGrenade, Kind::PlasmaGrenade][i % 5],
        owner: if i % 2 == 0 { Seat::Guest } else { Seat::Host },
        remaining: 7, position: [i as f32, -34., 0.1], velocity: [0., -4.5, 14.],
    })));
    let packet = frame(Body::Snapshot { effects: Default::default(), projectiles, accepted: None, players: actors, pickups: state });
    let data = packet.encode(ticket(Seat::Host), &mut buf).unwrap();
    assert_eq!(data.len(), 1223);
    assert_eq!(MAX_BYTES, 1344);
    assert_eq!(Packet::decode(receiver, data), Some(packet));

    // Cosmetic history can shrink. The full inventory and flight set cannot.
    use halo_net::play::effects::{Effects, Kind as Cue};
    let encode = |effects| {
        let p = frame(Body::Snapshot { effects, projectiles, accepted: None, players: actors, pickups: state });
        let mut buf = [0; MAX_BYTES];
        let wire = p.encode(ticket(Seat::Host), &mut buf).unwrap();
        let Body::Snapshot { effects, projectiles: flights, pickups, .. } =
            Packet::decode(receiver, wire).unwrap().body else { panic!() };
        assert_eq!((flights, pickups), (projectiles, state));
        (wire.len(), effects)
    };
    let mut effects = Effects::default();
    effects.record(Cue::Surface, [1.; 3], [0., 0., 1.]);
    let (len, kept) = encode(effects);
    assert!(len <= MAX_BYTES);
    let mut cursor = None;
    assert_eq!(kept.unseen(&mut cursor).count(), 1);
    effects.record(Cue::Blast, [2.; 3], [0.; 3]);
    let (len, both) = encode(effects);
    assert!(len <= MAX_BYTES);
    assert_eq!(both.unseen(&mut cursor).next().unwrap().kind, Cue::Blast);
    assert_eq!(effects.unseen(&mut cursor).count(), 0);
}

#[test]
fn mp08d_projectile_wire_rejects_invalid_masks_timers_and_nonfinite_values() {
    use halo_net::play::projectiles::{Flight, Kind, Projectiles};
    let f = Flight { kind: Kind::Sniper, owner: Seat::Guest, remaining: 7,
        position: [-2.5, 0.375, 100.], velocity: [-998.38, 0.013, 4.25] };
    let make = |flight| {
        let mut projectiles = Projectiles::default();
        projectiles.0[27] = Some(flight);
        frame(Body::Snapshot { effects: Default::default(), projectiles, accepted: None, players: players(), pickups: Default::default() })
    };
    let (host, guest) = (ticket(Seat::Host), ticket(Seat::Guest));
    let mut buf = [0; MAX_BYTES];
    let data = make(f).encode(host, &mut buf).unwrap();
    assert_eq!(data.len(), 257);
    assert_eq!(data[225..230], [0, 0, 0, 8, 122]);
    let decoded = Packet::decode(guest, data).unwrap();
    assert_eq!(decoded, make(f));
    assert_eq!(decoded.encode(host, &mut [0; MAX_BYTES]).unwrap(), data);

    for n in 225..data.len() {
        let mut bad = data[..n].to_vec();
        bad[6..8].copy_from_slice(&((n - 32) as u16).to_le_bytes());
        assert!(Packet::decode(guest, &bad).is_none());
    }
    for (at, value) in [(225, 1), (228, 0), (228, 16), (229, 125), (229, 10), (229, 138), (230, 128)] {
        let mut bad = data.to_vec();
        bad[at] = value;
        assert!(Packet::decode(guest, &bad).is_none(), "offset {at}");
    }
    for (at, value) in [(231, f32::NAN), (243, f32::INFINITY), (251, -1025.)] {
        let mut bad = data.to_vec();
        bad[at..at+4].copy_from_slice(&value.to_le_bytes());
        assert!(Packet::decode(guest, &bad).is_none());
    }
    for invalid in [Flight { velocity: [f32::NAN; 3], ..f },
        Flight { kind: Kind::Needle, velocity: [33.; 3], ..f },
        Flight { position: [f32::INFINITY; 3], ..f },
        Flight { kind: Kind::Rocket, remaining: 266, velocity: [0.; 3], ..f }] {
        assert!(make(invalid).encode(host, &mut buf).is_none());
    }
}

#[test]
fn mp08d_effect_roundtrip_rejects_invalid_event_history_and_wrong_round() {
    use halo_net::play::effects::Kind;
    let mut packet = frame(snapshot(None, players()));
    let Body::Snapshot { ref mut effects, .. } = packet.body else { panic!() };
    effects.record(Kind::Blast, [1., 2., 3.], [0.; 3]);
    effects.advance();
    effects.record(Kind::Surface, [0.; 3], [1., 0., 0.]);
    let guest = ticket(Seat::Guest);
    let mut buf = [0; MAX_BYTES];
    let wire = packet.encode(ticket(Seat::Host), &mut buf).unwrap();
    assert_eq!(wire.len(), 231 + 25 + 13);
    assert_eq!(Packet::decode(guest, wire), Some(packet));
    assert_eq!(Packet::decode(LoadTicket { round: guest.round + 1, ..guest }, wire), None);
    assert_eq!(Packet::decode(ticket(Seat::Host), wire), None);
    for n in 229..wire.len() {
        let mut short = wire[..n].to_vec();
        short[6..8].copy_from_slice(&((n - 32) as u16).to_le_bytes());
        assert_eq!(Packet::decode(guest, &short), None);
    }
    for (at, value) in [(229, 0), (229, 15), (231, 31), (231, 2 << 5), (256, 6 << 5)] {
        let mut bad = wire.to_vec();
        bad[at] = value;
        assert!(Packet::decode(guest, &bad).is_none(), "offset {at}");
    }
    for (at, value) in [(232, f32::NAN), (244, 0.), (248, f32::INFINITY), (257, 65537.)] {
        let mut bad = wire.to_vec();
        bad[at..at+4].copy_from_slice(&value.to_le_bytes());
        assert!(Packet::decode(guest, &bad).is_none(), "offset {at}");
    }
}

#[test]
fn mp08d_effect_history_is_bounded_and_repeated_events_survive_sequence_wrap() {
    use halo_net::play::effects::{Effects, Kind, CAPACITY, HISTORY_TICKS};
    let mut log = Effects::default();
    let mut cursor = None;
    for i in 0..4095 {
        log.record(Kind::Hit, [i as f32, 0., 0.], [0.; 3]);
    }
    let seen: Vec<_> = log.unseen(&mut cursor).collect();
    assert_eq!(seen.len(), CAPACITY);
    assert_eq!(seen[0].position[0], (4095 - CAPACITY) as f32);
    assert_eq!(cursor, Some(4095));
    let old = log;
    for _ in 0..2 { log.record(Kind::Hit, [1.; 3], [0.; 3]); }
    assert_eq!(log.unseen(&mut cursor).count(), 2);
    assert_eq!(cursor, Some(1));
    assert_eq!(old.unseen(&mut cursor).count(), 0);
    assert_eq!(log.unseen(&mut cursor).count(), 0);
    for _ in 0..HISTORY_TICKS { log.advance(); }
    assert_eq!(log.unseen(&mut None).count(), 0);
    log.record(Kind::Surface, [0.; 3], [0.; 3]);
    log.record(Kind::Blast, [f32::NAN; 3], [0.; 3]);
    assert_eq!(log.unseen(&mut cursor).count(), 0);
}

#[test]
fn arena_six_player_countdown_snapshot_and_result_ack_fit_in_1200_bytes() {
    use halo_net::play::{
        effects::Kind as FxKind,
        pickups::{Availability, Drop, Pickups, DROPS, MAP_ITEMS},
        projectiles::{ArenaFlight, ArenaProjectiles, Kind as ProjKind, ARENA_SLOTS},
        ArenaRoundResult, RemotePlayer, MAX_PLAYERS,
    };
    let (host, guest) = (ticket(Seat::Host), ticket(Seat::Guest));
    let mut buf = [0u8; MAX_BYTES];

    // 1. ArenaCountdown with 8 players (4v4) & team mask
    let cd = Packet {
        start: 0x1234_5678,
        tick: 12,
        body: Body::ArenaCountdown {
            local_seat: 7,
            player_count: 8,
            active_mask: 0b1111_1111,
            team_mask: 0b1111_0000,
            starts: [0, 3, 7, 11, 14, 19, 2, 5],
        },
    };
    let wire = cd.encode(host, &mut buf).unwrap();
    assert_eq!(Packet::decode(guest, wire), Some(cd));

    // 2. Worst-case 8-player (4v4) ArenaSnapshot: 1 exact Player + 7 RemotePlayers +
    //    32 non-ready map pickups + 8 dynamic drops + 12 rockets + 8 vehicles + CTF + effects <= 1344 B!
    let base_players = players();
    let mut local = base_players[0];
    local.kills = 4;
    local.deaths = 2;
    let mut remotes = [None; MAX_PLAYERS];
    for s in 0..MAX_PLAYERS {
        if s == 2 { continue; }
        let mut p = base_players[1];
        p.position = [s as f32 * 4.5, -12.25, 1.5];
        p.velocity = [0.25, -0.5, 0.125];
        p.yaw = -1.2 + s as f32 * 0.4;
        p.pitch = 0.25;
        p.kills = s as u16;
        p.deaths = (s + 1) as u16;
        remotes[s] = Some(RemotePlayer::from_player(p));
    }
    let mut pickups = Pickups { count: MAP_ITEMS as u8, ..Pickups::default() };
    for i in 0..MAP_ITEMS {
        pickups.map[i] = Availability::Waiting(300);
    }
    for i in 0..DROPS {
        pickups.drops[i] = Some(Drop {
            position: [i as f32, 1.0, 0.5],
            yaw: 0.5,
            item: local.inventory.slots[0],
        });
    }
    let mut projectiles = ArenaProjectiles::default();
    for i in 0..ARENA_SLOTS {
        projectiles.0[i] = Some(ArenaFlight {
            kind: if i % 3 == 0 { ProjKind::FuelRod } else { ProjKind::Rocket },
            owner_seat: (i % MAX_PLAYERS) as u8,
            remaining: if i % 3 == 0 { 110 } else { 200 },
            position: [i as f32, 2.0, 3.0],
            velocity: [5.0, -3.0, 0.0],
        });
    }
    let mut effects = halo_net::play::effects::Effects::default();
    effects.record(FxKind::Blast, [1.0, 2.0, 3.0], [0.0; 3]);
    let mut vehicles = halo_net::play::vehicles::ArenaVehicles::default();
    for i in 0..halo_net::play::vehicles::ARENA_VEHICLES {
        let kind = match i {
            0 | 1 => halo_net::play::vehicles::KIND_WARTHOG,
            2 | 3 => halo_net::play::vehicles::KIND_GHOST,
            4 | 5 => halo_net::play::vehicles::KIND_SCORPION,
            _ => halo_net::play::vehicles::KIND_BANSHEE,
        };
        vehicles.0[i] = Some(halo_net::play::vehicles::ArenaVehicle {
            kind,
            pos: [50.0 + i as f32 * 10.0, -100.0, 1.5],
            vel: [4.0, -2.0, 0.5],
            yaw: 1.25 - i as f32 * 0.5,
            up: [0.1, -0.05, 0.99],
            turret_yaw: -0.75,
            turret_pitch: 0.25,
            seats: [
                if i == 0 { 0 } else if i == 1 { 7 } else { halo_net::play::vehicles::EMPTY_SEAT },
                if i == 0 { 1 } else { halo_net::play::vehicles::EMPTY_SEAT },
                halo_net::play::vehicles::EMPTY_SEAT,
            ],
            health: 175,
            engine_rpm: 180,
            firing: i == 0,
            steer: -2,
            fire_seq: (i as u8 * 3) & 15,
        });
    }
    let snap = Packet {
        start: 0x1234_5678,
        tick: 100,
        body: Body::ArenaSnapshot {
            accepted: Some(98),
            local_seat: 2,
            player_count: 8,
            active_mask: 0b1111_1111,
            team_mask: 0b1111_0000,
            bot_mask: 0b1000_0000,
            pings: [24, 65, 112, 240, 1000, 88, 42, u16::MAX],
            event: halo_net::play::ArenaEvent {
                seq: 3,
                kind: halo_net::play::ARENA_EVENT_LEFT_BOT,
                seat: 7,
            },
            local,
            remotes,
            pickups,
            projectiles,
            vehicles,
            objective: halo_net::play::objective::ObjectiveState::Ctf {
                scores: [2, 1],
                flags: [
                    halo_net::play::objective::WireFlag {
                        state: halo_net::play::objective::FLAG_CARRIED,
                        carrier_or_reset: 7,
                        pos: [95.69, -159.45, -0.10],
                    },
                    halo_net::play::objective::WireFlag {
                        state: halo_net::play::objective::FLAG_DROPPED,
                        carrier_or_reset: 22,
                        pos: [40.25, -79.125, 0.0],
                    },
                ],
            },
            effects,
        },
    };
    let wire = snap.encode(host, &mut buf).unwrap();
    assert!(wire.len() <= MAX_BYTES, "worst-case 8p+8v+ctf snapshot exceeded {} B: {}", MAX_BYTES, wire.len());
    let decoded = Packet::decode(guest, wire).expect("valid 8p arena snapshot must decode");
    let Body::ArenaSnapshot { local_seat, player_count, bot_mask, pings, event, remotes: dec_remotes, projectiles: dec_proj, vehicles: dec_veh, objective: dec_obj, .. } = decoded.body else {
        panic!("expected ArenaSnapshot");
    };
    assert!(matches!(dec_obj, halo_net::play::objective::ObjectiveState::Ctf { scores: [2, 1], .. }));

    // Verify Oddball ObjectiveState round-trip too (17 bytes <= MAX_BYTES = 20)
    let mut oddball_snap = snap;
    if let Body::ArenaSnapshot { ref mut objective, .. } = oddball_snap.body {
        *objective = halo_net::play::objective::ObjectiveState::Oddball {
            ball: halo_net::play::objective::WireFlag {
                state: halo_net::play::objective::FLAG_CARRIED,
                carrier_or_reset: 5,
                pos: [-0.625, -5.875, 0.125],
            },
            scores: [12, 45, 0, 88, 3, 102, 7, 19],
        };
    }
    let ob_wire = oddball_snap.encode(host, &mut buf).unwrap();
    assert!(ob_wire.len() <= MAX_BYTES);
    let ob_dec = Packet::decode(guest, ob_wire).expect("Oddball snapshot must decode");
    if let Body::ArenaSnapshot { objective: halo_net::play::objective::ObjectiveState::Oddball { ball, scores }, .. } = ob_dec.body {
        assert_eq!(ball.state, halo_net::play::objective::FLAG_CARRIED);
        assert_eq!(ball.carrier_or_reset, 5);
        assert_eq!(scores[5], 102);
    } else {
        panic!("expected Oddball objective");
    }
    assert_eq!((local_seat, player_count, bot_mask), (2, 8, 0b1000_0000));
    assert_eq!(pings, [24, 65, 112, 240, 1000, 88, 42, u16::MAX]);
    assert_eq!(event.kind, halo_net::play::ARENA_EVENT_LEFT_BOT);
    assert_eq!(dec_veh.0[0].unwrap().seats, [0, 1, halo_net::play::vehicles::EMPTY_SEAT]);
    assert_eq!(dec_veh.0[1].unwrap().seats, [7, halo_net::play::vehicles::EMPTY_SEAT, halo_net::play::vehicles::EMPTY_SEAT]);
    assert_eq!(dec_veh.0[0].unwrap().firing, true);
    assert_eq!(dec_veh.0[2].unwrap().kind, halo_net::play::vehicles::KIND_GHOST);

    // Ping / PingEcho live RTT round-trip (directionally isolated!)
    let ping = Packet { start: 0x1234_5678, tick: 42_500, body: Body::Ping };
    let pwire = ping.encode(host, &mut buf).unwrap();
    assert_eq!(Packet::decode(guest, pwire), Some(ping));
    assert_eq!(Packet::decode(host, pwire), None);
    let echo = Packet { start: 0x1234_5678, tick: 42_500, body: Body::PingEcho };
    let qwire = echo.encode(guest, &mut buf).unwrap();
    assert_eq!(Packet::decode(host, qwire), Some(echo));
    assert_eq!(Packet::decode(guest, qwire), None);
    assert!(dec_remotes[2].is_none());
    for s in 0..8 {
        if s != 2 {
            let r = dec_remotes[s].unwrap();
            assert_eq!(r.position, remotes[s].unwrap().position);
            assert_eq!(r.kills, s as u16);
        }
    }
    assert_eq!(
        dec_proj.0[ARENA_SLOTS - 1].unwrap().owner_seat,
        ((ARENA_SLOTS - 1) % MAX_PLAYERS) as u8
    );

    // 3. ArenaResultAck round-trip (8 players)
    let kills = [15, 9, 7, 5, 3, 1, 8, 4];
    let deaths = [4, 7, 8, 9, 6, 6, 5, 7];
    let res = ArenaRoundResult::from_totals(host, 2000, 8, 0, kills, deaths).unwrap();
    assert_eq!(res.winner, 0);
    let ack = Packet {
        start: 0x1234_5678,
        tick: 2000,
        body: Body::ArenaResultAck { player_count: 8, winner: res.winner, kills, deaths },
    };
    let wire = ack.encode(guest, &mut buf).unwrap();
    assert_eq!(Packet::decode(host, wire), Some(ack));
}

#[test]
fn arena_snapshot_accepts_jip_reused_seat_with_deaths_below_kills() {
    use halo_net::play::{
        pickups::Pickups, projectiles::ArenaProjectiles, RemotePlayer, MAX_PLAYERS,
    };
    let (host, guest) = (ticket(Seat::Host), ticket(Seat::Guest));
    let mut buf = [0u8; MAX_BYTES];
    let base_players = players();
    // Simulate Seat 0 having 3 kills from a player who left and was replaced by a JIP player (0 deaths).
    let mut local = base_players[0];
    local.kills = 3;
    local.deaths = 0;
    let mut remotes = [None; MAX_PLAYERS];
    let mut jip = base_players[1];
    jip.kills = 0;
    jip.deaths = 0;
    remotes[1] = Some(RemotePlayer::from_player(jip));
    let snap = Packet {
        start: 0x1234_5678,
        tick: 2580,
        body: Body::ArenaSnapshot {
            accepted: Some(2502),
            local_seat: 0,
            player_count: 2,
            active_mask: 0b11,
            team_mask: 0,
            bot_mask: 0,
            pings: [63, 72, u16::MAX, u16::MAX, u16::MAX, u16::MAX, u16::MAX, u16::MAX],
            event: halo_net::play::ArenaEvent {
                seq: 2,
                kind: halo_net::play::ARENA_EVENT_JOINED,
                seat: 1,
            },
            local,
            remotes,
            pickups: Pickups::default(),
            projectiles: ArenaProjectiles::default(),
            vehicles: halo_net::play::vehicles::ArenaVehicles::default(),
            objective: halo_net::play::objective::ObjectiveState::None,
            effects: halo_net::play::effects::Effects::default(),
        },
    };
    let wire = snap.encode(host, &mut buf).unwrap();
    assert!(Packet::decode(guest, wire).is_some(), "JIP reused seat must decode even when total_deaths < total_kills");
}
