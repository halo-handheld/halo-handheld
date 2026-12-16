use halo_net::lobby::{LoadTicket, Rules, Seat};
use halo_net::play::{Body, Movement, Packet, Player, COUNTDOWN_TICKS, MAX_BYTES};

fn ticket(seat: Seat) -> LoadTicket {
    LoadTicket { seat, session: 10, attempt: 11, revision: 12, round: 13,
        digest: 14, rules: Rules::DUEL }
}

fn frame(body: Body) -> Packet { Packet { start: 50, tick: 0, body } }

fn snapshot(accepted: Option<u32>, players: [Player; 2]) -> Body {
    Body::Snapshot { accepted, players, pickups: Default::default(), projectiles: Default::default() }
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
    let m = Movement { jump: true, melee: true, change_weapon: true, fire: true, reload: true, use_action: true, pitch: -120, right: 52, ..Movement::default() };
    for (sender, receiver, body, size) in [
        (Seat::Host, Seat::Guest, Body::Countdown, 32),
        (Seat::Guest, Seat::Host, Body::Ack, 32),
        (Seat::Guest, Seat::Host, Body::Input { count: 3, samples: [m, m.held(), m] }, 47),
        (Seat::Host, Seat::Guest, snapshot(Some(u32::MAX), players()), 225),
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
    buf[36] = 128;
    assert!(Packet::decode(host, &buf[..37]).is_none());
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
        for (field, value) in [(0, 2), (1, 7), (6, 255)] {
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
        for (field, value) in [(40, 16), (75, 7), (76, 29), (77, 126), (78, 13), (79, 23), (80, 53)] {
            let mut bad = buf;
            bad[offset + field] = value;
            assert_eq!(Packet::decode(guest, &bad[..len]), None);
        }
    }
    let action = Movement { fire: true, reload: true, use_action: true, ..Movement::default() };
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
    actors[0].pickup = PickupView { grenades: 3, plasma: 2, charge: 8, prompt: Some(39),
        notice: 65535, kind: 6, subtype: 8, ticks: 53 };
    let packet = frame(Body::Snapshot { projectiles: Default::default(), accepted: None, players: actors, pickups: state });
    let mut buf = [0; halo_net::play::MAX_BYTES];
    let data = packet.encode(ticket(Seat::Host), &mut buf).unwrap();
    assert_eq!(data.len(), 457);
    assert!(data.len() <= halo_net::transport::RECEIVE_CAP);
    let receiver = ticket(Seat::Guest);
    assert_eq!(Packet::decode(receiver, data), Some(packet));
    for n in 221..data.len() {
        let mut bad = data[..n].to_vec();
        bad[6..8].copy_from_slice(&((n - 32) as u16).to_le_bytes());
        assert!(Packet::decode(receiver, &bad).is_none());
    }
    // Count, sparse masks, zero delay, invalid ID and non-finite position.
    for (at, value) in [(215, 31), (215, 33), (216, 0), (220, 3), (301, 7),
                        (118, 5), (119, 46), (120, 40), (121, 7), (122, 9), (123, 91)] {
        let mut bad = data.to_vec();
        bad[at] = value;
        assert!(Packet::decode(receiver, &bad).is_none(), "offset {at}");
    }
    let mut bad = data.to_vec();
    bad[221..223].fill(0);
    assert!(Packet::decode(receiver, &bad).is_none());
    let mut bad = data.to_vec();
    bad[285..289].copy_from_slice(&f32::NAN.to_le_bytes());
    assert!(Packet::decode(receiver, &bad).is_none());

    // Maximum item pressure and active flights must fit together.
    use halo_net::play::projectiles::{Flight, Kind, Projectiles};
    let projectiles = Projectiles(core::array::from_fn(|i| Some(Flight {
        kind: [Kind::Needle, Kind::Rocket, Kind::Sniper][i % 3],
        owner: if i % 2 == 0 { Seat::Guest } else { Seat::Host },
        remaining: 7, position: [i as f32, -34., 0.1], velocity: [0., -4.5, 14.],
    })));
    let packet = frame(Body::Snapshot { projectiles, accepted: None, players: actors, pickups: state });
    let data = packet.encode(ticket(Seat::Host), &mut buf).unwrap();
    assert_eq!(data.len(), MAX_BYTES);
    assert_eq!(MAX_BYTES, 1185);
    assert_eq!(Packet::decode(receiver, data), Some(packet));
}

#[test]
fn mp08d_projectile_wire_rejects_invalid_masks_timers_and_nonfinite_values() {
    use halo_net::play::projectiles::{Flight, Kind, Projectiles};
    let f = Flight { kind: Kind::Sniper, owner: Seat::Guest, remaining: 7,
        position: [-2.5, 0.375, 100.], velocity: [-998.38, 0.013, 4.25] };
    let make = |flight| {
        let mut projectiles = Projectiles::default();
        projectiles.0[27] = Some(flight);
        frame(Body::Snapshot { projectiles, accepted: None, players: players(), pickups: Default::default() })
    };
    let (host, guest) = (ticket(Seat::Host), ticket(Seat::Guest));
    let mut buf = [0; MAX_BYTES];
    let data = make(f).encode(host, &mut buf).unwrap();
    assert_eq!(data.len(), 251);
    assert_eq!(data[221..226], [0, 0, 0, 8, 62]);
    let decoded = Packet::decode(guest, data).unwrap();
    assert_eq!(decoded, make(f));
    assert_eq!(decoded.encode(host, &mut [0; MAX_BYTES]).unwrap(), data);

    for n in 221..data.len() {
        let mut bad = data[..n].to_vec();
        bad[6..8].copy_from_slice(&((n - 32) as u16).to_le_bytes());
        assert!(Packet::decode(guest, &bad).is_none());
    }
    for (at, value) in [(221, 1), (224, 0), (224, 16), (225, 63), (225, 6), (225, 70), (226, 128)] {
        let mut bad = data.to_vec();
        bad[at] = value;
        assert!(Packet::decode(guest, &bad).is_none(), "offset {at}");
    }
    for (at, value) in [(227, f32::NAN), (239, f32::INFINITY), (247, -1025.)] {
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
