use halo_net::lobby::{LoadTicket, Rules, Seat};
use halo_net::play::{Body, Movement, Packet, Player, COUNTDOWN_TICKS, MAX_BYTES};

fn ticket(seat: Seat) -> LoadTicket {
    LoadTicket { seat, session: 10, attempt: 11, revision: 12, round: 13,
        digest: 14, rules: Rules::DUEL }
}

fn frame(body: Body) -> Packet { Packet { start: 50, tick: 0, body } }

fn players() -> [Player; 2] {
    [
        Player { position: [1., 2., -3.], pitch: -1.38, health: 75., grounded: true,
            kills: 2, coyote: 4, next_start: 1, ..Player::default() },
        Player { respawn: Some(89), deaths: 2, death_ticks: 1, next_start: 3, ..Player::default() },
    ]
}

#[test]
fn mp08c_frames_bind_peer_direction_round_and_exact_length() {
    let m = Movement { jump: true, melee: true, change_weapon: true, fire: true, reload: true, pitch: -120, right: 52, ..Movement::default() };
    for (sender, receiver, body, size) in [
        (Seat::Host, Seat::Guest, Body::Countdown, 32),
        (Seat::Guest, Seat::Host, Body::Ack, 32),
        (Seat::Guest, Seat::Host, Body::Input { count: 3, samples: [m, m.held(), m] }, 47),
        (Seat::Host, Seat::Guest, Body::Snapshot { accepted: Some(u32::MAX), players: players() }, 199),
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
    buf[36] = 64;
    assert!(Packet::decode(host, &buf[..37]).is_none());
    let valid = players();
    for bad in [
        Player { anim_phase: f32::NAN, ..valid[0] }, Player { anim_clip: 5, ..valid[0] },
        Player { yaw: f32::NAN, ..valid[0] }, Player { health: 0., ..valid[0] },
        Player { velocity: [0., f32::INFINITY, 0.], ..valid[0] },
        Player { jump_buffer: 5, ..valid[0] }, Player { respawn: Some(91), ..valid[1] },
    ] {
        let p = frame(Body::Snapshot { accepted: None, players: [valid[0], bad] });
        assert!(Packet::decode(guest, p.encode(host, &mut buf).unwrap()).is_none());
    }
    for t in [0, 1, 0x8000_0000] {
        let p = frame(Body::Snapshot { accepted: Some(t), players: valid });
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
        let snapshot = frame(Body::Snapshot { accepted: None, players });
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
    let packet = frame(Body::Snapshot { accepted: None, players: actors });
    let mut buf = [0; MAX_BYTES];
    packet.encode(ticket(Seat::Host), &mut buf).unwrap();
    let guest = ticket(Seat::Guest);
    assert_eq!(Packet::decode(guest, &buf), Some(packet));
    for offset in [37 + 60, 37 + 81 + 60] {
        for (field, value) in [(0, 2), (1, 7), (6, 255)] {
            let mut bad = buf;
            bad[offset + field] = value;
            assert_eq!(Packet::decode(guest, &bad), None);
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
    let packet = frame(Body::Snapshot { accepted: None, players: actors });
    let mut buf = [0; MAX_BYTES];
    packet.encode(ticket(Seat::Host), &mut buf).unwrap();
    let guest = ticket(Seat::Guest);
    assert_eq!(Packet::decode(guest, &buf), Some(packet));
    for offset in [37, 37 + 81] {
        for (field, value) in [(40, 16), (75, 7), (76, 29), (77, 126), (78, 13), (79, 23), (80, 53)] {
            let mut bad = buf;
            bad[offset + field] = value;
            assert_eq!(Packet::decode(guest, &bad), None);
        }
    }
    let action = Movement { fire: true, reload: true, ..Movement::default() };
    assert_eq!(action.held(), Movement::default());
}
