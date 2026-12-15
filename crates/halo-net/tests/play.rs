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
    let m = Movement { jump: true, pitch: -120, right: 52, ..Movement::default() };
    for (sender, receiver, body, size) in [
        (Seat::Host, Seat::Guest, Body::Countdown, 32),
        (Seat::Guest, Seat::Host, Body::Ack, 32),
        (Seat::Guest, Seat::Host, Body::Input { count: 3, samples: [m, m.held(), m] }, 47),
        (Seat::Host, Seat::Guest, Body::Snapshot { accepted: Some(u32::MAX), players: players() }, 149),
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
    buf[36] = 4;
    assert!(Packet::decode(host, &buf[..37]).is_none());
    let valid = players();
    for bad in [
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
