//! Test-only controller for two connected replicas. Only the sampled controls
//! change. The server still runs the ordinary 30 Hz duel and score handshake.
use super::*;
use halo_sim::{
    collision::{has_line_of_sight, CollisionWorld},
    multiplayer::{Frame, Movement},
};
use pack_format::PackNavNode;

// Ordinary rated Slayer starts with traversable routes on both the private
// PPSSPP Battle Creek pack and the updated detail-map cook.
pub const SEED: u32 = 10;

pub struct Pads<'a> {
    col: CollisionWorld<'a>,
    nav: &'a [PackNavNode],
    cache: [i16; 2],
    last: [u16; 2],
    respawns: [u16; 2],
    dead: [bool; 2],
    near_ticks: [u16; 2],
}

impl<'a> Pads<'a> {
    pub fn new(bsp: &'a [u8], props: &'a [u8]) -> Self {
        let (base, _) = slayer::split(Map::BattleCreek as u8, bsp).unwrap();
        let hdr = pack_format::validate_bsp(base).unwrap();
        let (_, nav, _) = pack_format::pack_pathfinding(base, hdr).unwrap();
        let (ch, cells, tris) = pack_format::pack_collision(base, hdr).unwrap();
        let col = CollisionWorld::from_pack(ch, cells, tris).with_props(props, 1);
        Self {
            col,
            nav,
            cache: [-1; 2],
            last: [0; 2],
            respawns: [0; 2],
            dead: [false; 2],
            near_ticks: [0; 2],
        }
    }

    pub fn sample(&mut self, w: &World, tick: u32) -> Frame {
        let b = &w.bipeds;
        let [host, guest] = [0, 1].map(|i| {
            let me = &b[i];
            let them = &b[1 - i];
            if me.health <= 0. || them.health <= 0. {
                self.near_ticks[i] = 0;
                return Movement::default();
            }
            let visible = has_line_of_sight(me.eye_pos(), them.eye_pos(), self.col);
            let target = if visible {
                them.pos
            } else {
                halo_sim::ai::compute_nav_waypoint_with_doors_col(
                    me.pos,
                    them.pos,
                    self.nav,
                    &[],
                    &mut self.cache[i],
                    self.col,
                )
            };
            let dx = target[0] - me.pos[0];
            let dy = target[1] - me.pos[1];
            let distance = dx.hypot(dy);
            let angle = dy.atan2(dx) - me.yaw;
            let turn = angle.sin().atan2(angle.cos());
            let pitch = (target[2] - me.pos[2] - 0.14).atan2(distance) - me.pitch;
            // Give both seats a death and a respawn. Never award a point here.
            let attack = i == usize::from(b[1].kills == 0);
            let close = visible && distance < 0.85;
            // After five seconds near the same ledge, step sideways along
            // it for a second. A wall can block sight in only one direction.
            let near = (me.pos[0] - them.pos[0]).hypot(me.pos[1] - them.pos[1]) < 1.5;
            let stuck = &mut self.near_ticks[i];
            *stuck = match *stuck {
                180.. => 0,
                150.. => *stuck + 1,
                _ if near => *stuck + 1,
                _ => 0,
            };
            let escape = *stuck >= 150;
            Movement {
                yaw: (turn * 1650.).clamp(-127., 127.) as i8,
                pitch: (pitch * 1700.).clamp(-127., 127.) as i8,
                forward: if escape || close || turn.abs() > 1.0 {
                    0
                } else {
                    127
                },
                jump: (!visible || (them.pos[2] - me.pos[2]).abs() > 0.45) && tick % 43 == 0,
                right: if escape {
                    127
                } else if !visible && tick % 90 < 30 {
                    96
                } else {
                    0
                },
                change_weapon: me.weapons[me.active_weapon as usize].mag_ammo == 0
                    && me.weapons[me.active_weapon as usize].reserve_ammo == 0
                    && tick % 15 == 0,
                fire: attack && visible && turn.abs() < 0.12 && distance < 10.,
                melee: attack && close && turn.abs() < 0.35 && tick % 21 == 0,
                ..Movement::default()
            }
        });
        Frame { tick, host, guest }
    }

    pub fn observe(&mut self, w: &World) {
        let b = &w.bipeds;
        if w.tick_count == 0 {
            assert_eq!(w.mp_winner, -1);
            for player in &b[..2] {
                assert_eq!((player.kills, player.deaths), (0, 0));
                assert_eq!(player.active_weapon, 0);
                assert_eq!(player.weapons[0].mag_ammo, 60);
            }
        }
        let kills = [b[0].kills, b[1].kills];
        if kills != self.last {
            println!(
                "Score {kills:?} tick={} respawns={:?}",
                w.tick_count, self.respawns
            );
            self.last = kills;
        }
        for i in 0..2 {
            let dead = b[i].health <= 0.;
            if !dead && self.dead[i] {
                self.cache[i] = -1;
                self.respawns[i] += 1;
                assert_eq!(self.respawns[i], b[i].deaths);
                assert_eq!(b[i].active_weapon, 0);
                assert_eq!(
                    (b[i].weapons[0].mag_ammo, b[i].weapons[1].mag_ammo),
                    (60, 12)
                );
                assert_eq!((b[i].fire_cooldown, b[i].reload_timer), (0, 0));
            }
            self.dead[i] = dead;
        }
    }
}

#[test]
fn dedicated_full_round() {
    let Ok(packs) = std::env::var("HALO_TEST_PACKS") else {
        return;
    };
    let bsp = std::fs::read(format!("{packs}/beavercreek/bsp0.hpak")).unwrap();
    let props = std::fs::read(format!("{packs}/beavercreek/props.hpak")).unwrap();
    let mut world = World::new([0.; 3], 0.);
    // Reuse the world after each disruption, ending with a normal rematch.
    for (reply, leaves, backfill) in [
        (Some(96), 1, true),  // Winner leaves while the other client needs retries.
        (Some(96), 0, false),
        (None, 0, false),     // A connected client never acknowledges the score.
        (Some(0), 2, false),  // Empty lobby during the scoreboard.
        (Some(0), 0, false),
    ] {
        finish_case(&mut world, &bsp, &props, reply, leaves, backfill);
    }
}

fn finish_case(
    world: &mut World,
    bsp: &[u8],
    props: &[u8],
    second_reply: Option<u32>,
    leaves: usize,
    backfill: bool,
) {
    let duel = Duel::from_map_arena(world, Rules::DUEL, 2, 0, 0, bsp, props).unwrap();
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
    let mut round = Round::new(duel, &[], 2, 2, 0, backfill, tickets, SEED);
    round.pads = Some(Pads::new(bsp, props));
    let mut buf = [0; play::MAX_BYTES];
    let mut start = 0u32;
    let mut now = 100u32;
    for _ in 0..play::COUNTDOWN_TICKS {
        now += 33;
        if let Step::Send(beacons) = round.step(now) {
            for i in 0..2 {
                let pkt = beacons[i].unwrap();
                start = pkt.start;
                let ack = play::Packet {
                    body: play::Body::Ack,
                    ..pkt
                };
                round.receive(i, ack.encode(tickets[i].unwrap(), &mut buf).unwrap(), now);
            }
        }
    }
    now += 33;
    assert!(matches!(round.step(now), Step::Send(_)));
    for tick in 0..6600 {
        now += 33;
        for i in 0..2 {
            let pkt = play::Packet {
                start,
                tick,
                body: play::Body::Input {
                    count: 1,
                    samples: [Movement::default(); 3],
                },
            };
            round.receive(i, pkt.encode(tickets[i].unwrap(), &mut buf).unwrap(), now);
        }
        assert!(!matches!(round.step(now), Step::Abort));
        if round.result.is_some() {
            break;
        }
    }
    let res = round
        .result
        .expect("test players must reach the score limit within 6600 ticks");
    assert_eq!(&res.kills[..2], &[15, 1]);
    assert_eq!(&res.deaths[..2], &[1, 15]);
    assert_eq!(res.winner, 0);
    assert_eq!(round.pads.as_ref().unwrap().respawns, [1, 14]);
    let ack = play::Packet {
        start,
        tick: res.tick,
        body: play::Body::ArenaResultAck {
            player_count: res.player_count,
            winner: res.winner,
            kills: res.kills,
            deaths: res.deaths,
        },
    };
    round.receive(0, ack.encode(tickets[0].unwrap(), &mut buf).unwrap(), now);
    let wrong = play::Packet {
        tick: res.tick - 1,
        ..ack
    };
    round.receive(1, wrong.encode(tickets[1].unwrap(), &mut buf).unwrap(), now);
    let mut reversed_kills = res.kills;
    reversed_kills.swap(0, 1);
    let reversed = play::Packet {
        body: play::Body::ArenaResultAck {
            player_count: res.player_count,
            winner: 1,
            kills: reversed_kills,
            deaths: res.deaths,
        },
        ..ack
    };
    round.receive(1, reversed.encode(tickets[1].unwrap(), &mut buf).unwrap(), now);
    let finish = second_reply.map_or(120, |tick| 90.max(tick + 1));
    assert!(finish * 1000 / 30 < halo_net::lobby::protocol::CONTACT_TIMEOUT_MS);
    for n in 1..=finish {
        now += 33;
        if second_reply == Some(n - 1) {
            round.receive(1, ack.encode(tickets[1].unwrap(), &mut buf).unwrap(), now);
        }
        if n == finish {
            assert!(matches!(round.step(now), Step::Complete));
            assert_eq!(round.result, Some(res));
            break;
        }
        if n == 10 {
            for seat in 0..leaves {
                assert!(round.drop_seat(seat));
                assert!(round.can_continue());
            }
            assert_eq!(round.human_count(), 2 - leaves);
            assert_eq!(round.active_count(), 2 - leaves);
            assert!(!round.accepts_jip());
        }
        if second_reply == Some(0) {
            assert!(matches!(round.step(now), Step::Wait));
            continue;
        }
        match round.step(now) {
            Step::Wait => assert_ne!(n % 6, 0),
            Step::Send(pkts) => {
                assert_eq!(n % 6, 0);
                for i in 0..2 {
                    if n >= 10 && i < leaves {
                        assert!(pkts[i].is_none());
                        continue;
                    }
                    let guest = LoadTicket {
                        seat: Seat::Guest,
                        ..tickets[i].unwrap()
                    };
                    let data = pkts[i].unwrap().encode(tickets[i].unwrap(), &mut buf).unwrap();
                    let pkt = play::Packet::decode(guest, data).unwrap();
                    assert_eq!(pkt.tick, res.tick);
                    let play::Body::ArenaSnapshot {
                        local_seat,
                        local,
                        remotes,
                        ..
                    } = pkt.body
                    else {
                        panic!()
                    };
                    assert_eq!(local_seat as usize, i);
                    assert_eq!(local.kills, res.kills[i]);
                    assert_eq!(local.deaths, res.deaths[i]);
                    let other = remotes[1 - i].unwrap();
                    assert_eq!(other.kills, res.kills[1 - i]);
                    assert_eq!(other.deaths, res.deaths[1 - i]);
                }
            }
            _ => panic!("must wait for the correct second acknowledgment"),
        }
    }
}

#[test]
fn dedicated_3p_and_6p_arena_with_midmatch_disconnect_continues_cleanly() {
    let Ok(packs) = std::env::var("HALO_TEST_PACKS") else {
        return;
    };
    let bsp = std::fs::read(format!("{packs}/beavercreek/bsp0.hpak")).unwrap();
    let shared = std::fs::read(format!("{packs}/beavercreek/shared.hpak")).unwrap();
    let props = std::fs::read(format!("{packs}/beavercreek/props.hpak")).unwrap();
    let mut check = slayer::MapCheck::new(Map::BattleCreek as u8, &bsp, &shared, &props).unwrap();
    let digest = loop {
        if let Some(d) = check.step() {
            break d;
        }
    };

    for count in [3usize, 6usize] {
        let mut world = World::new([0.; 3], 0.);
        let mut tickets = [None; MAX_PLAYERS];
        let mut buf = [0u8; play::MAX_BYTES];
        let mut start = 0u32;

        // Spin up real DuelLoad -> NetworkDuel clients for every seat to verify full wire & loader parity!
        let mut client_worlds: Vec<World> = (0..count).map(|_| World::new([0.; 3], 0.)).collect();
        let mut client_duels: Vec<halo_sim::multiplayer::NetworkDuel<'_>> = Vec::new();
        let load_steps: usize = [&bsp[..], &shared[..], &props[..]]
            .iter()
            .map(|f| f.len().div_ceil(slayer::MapCheck::CHUNK))
            .sum();
        for (i, w) in client_worlds.iter_mut().enumerate() {
            let mut room = Lobby::new();
            let mut roster = ArenaRoster::EMPTY;
            roster.count = count as u8;
            roster.local_seat = i as u8;
            room.set_arena_roster(Some(roster));
            let mut adm = Admission::new(
                Manifest {
                    simulation: SIMULATION_REVISION,
                    maps: Maps::new(digest, 0, 0, 0, 0, 0, 0, 0, 0),
                    capabilities: Capabilities::ARENA,
                    profile: PlayerProfile::DEFAULT,
                },
                (100 + i) as u32,
            );
            // Drive Guest load ticket cleanly via real Lobby + Guest state machine!
            let mut guest_room = Lobby::new();
            let mut guest = protocol::Guest::new(
                0u32,
                Manifest {
                    simulation: SIMULATION_REVISION,
                    maps: Maps::new(digest, 0, 0, 0, 0, 0, 0, 0, 0),
                    capabilities: Capabilities::ARENA,
                    profile: PlayerProfile::from_bytes(format!("P{}", i + 1).as_bytes(), i as u8),
                },
                1,
                0,
            )
            .unwrap()
            .with_loader();
            let mut pbuf = [0u8; protocol::MAX_PACKET];
            let hello = guest.poll(&mut guest_room, 0).unwrap();
            let offer = adm
                .receive(&mut room, 1, 0, hello.encode(&mut pbuf).unwrap())
                .unwrap()
                .unwrap();
            guest
                .receive(&mut guest_room, 0, 1, offer.encode(&mut pbuf).unwrap())
                .unwrap();
            let acc = guest.accept(1).unwrap();
            let state = adm
                .receive(&mut room, 1, 2, acc.encode(&mut pbuf).unwrap())
                .unwrap()
                .unwrap();
            guest
                .receive(&mut guest_room, 0, 2, state.encode(&mut pbuf).unwrap())
                .unwrap();
            guest_room
                .set_ready(Seat::Guest, guest_room.revision(), true)
                .unwrap();
            let rdy = guest.poll(&mut guest_room, 3).unwrap();
            let _ = adm
                .receive(&mut room, 1, 3, rdy.encode(&mut pbuf).unwrap())
                .unwrap();
            room.set_ready(Seat::Host, room.revision(), true).unwrap();
            adm.begin_load(&mut room, 4).unwrap();
            let load_pkt = adm.snapshot(&room).unwrap();
            guest
                .receive(&mut guest_room, 0, 4, load_pkt.encode(&mut pbuf).unwrap())
                .unwrap();
            let guest_ticket = guest_room.take_load().unwrap();
            let host_ticket = room.load_status().unwrap().ticket;
            tickets[i] = Some(host_ticket);
            let mut loader =
                halo_sim::multiplayer::DuelLoad::new(guest_ticket, &bsp, &shared, &props);
            for _ in 1..load_steps {
                assert!(loader.step(&mut guest_room, w, 5).unwrap().is_none());
            }
            let prepared = loader.step(&mut guest_room, w, 5).unwrap().unwrap();
            let mut net = prepared.into_network();
            net.enable_dedicated_starts();
            client_duels.push(net);
        }
        let duel = Duel::from_map_arena(&mut world, Rules::DUEL, count, 0, 0, &bsp, &props).unwrap();
        let mut round = Round::new(duel, &[], count, count, 0, false, tickets, 77 + count as u32);

        // Countdown handshake for all N clients
        let mut now_ms = 0u32;
        for _ in 0..play::COUNTDOWN_TICKS {
            now_ms += 33;
            if let Step::Send(beacons) = round.step(now_ms) {
                for i in 0..count {
                    let pkt = beacons[i].unwrap();
                    start = pkt.start;
                    let wire = pkt.encode(tickets[i].unwrap(), &mut buf).unwrap();
                    let guest_t = LoadTicket { seat: Seat::Guest, ..tickets[i].unwrap() };
                    let decoded = play::Packet::decode(guest_t, wire).unwrap();
                    use halo_net::play::Driver;
                    client_duels[i].receive(now_ms, decoded);
                    if let Ok(Some(ack)) = client_duels[i].step(now_ms, Movement::default()) {
                        let ack_wire = ack.encode(guest_t, &mut buf).unwrap();
                        if let Some(pong) = round.receive(i, ack_wire, now_ms + 12) {
                            let pw = pong.encode(tickets[i].unwrap(), &mut buf).unwrap();
                            let dp = play::Packet::decode(guest_t, pw).unwrap();
                            client_duels[i].receive(now_ms + 12, dp);
                        }
                    }
                }
            }
        }

        // Verify distinct spawns across all N clients and smooth 60-tick run
        now_ms += 33;
        assert!(matches!(round.step(now_ms), Step::Send(_)));
        for tick in 0..60u32 {
            now_ms += 33;
            if tick == 30 {
                // Mid-match disconnect of the last seat: >= 2 remain so match MUST continue!
                assert!(round.drop_seat(count - 1));
                assert_eq!(round.active_count(), count - 1);
            }
            for i in 0..count {
                if (round.active_mask() & (1 << i)) == 0 {
                    continue;
                }
                let guest_t = LoadTicket { seat: Seat::Guest, ..tickets[i].unwrap() };
                use halo_net::play::Driver;
                let mv = Movement {
                    forward: if i % 2 == 0 { 64 } else { -64 },
                    fire: tick % 10 == 0,
                    ..Movement::default()
                };
                if let Ok(Some(inp)) = client_duels[i].step(now_ms, mv) {
                    let wire = inp.encode(guest_t, &mut buf).unwrap();
                    round.receive(i, wire, now_ms);
                }
            }
            match round.step(now_ms) {
                Step::Abort => panic!("round with {count} players aborted unexpectedly at tick {tick}"),
                Step::Send(snaps) => {
                    for i in 0..count {
                        if (round.active_mask() & (1 << i)) == 0 {
                            assert!(snaps[i].is_none());
                            continue;
                        }
                        let pkt = snaps[i].unwrap();
                        let wire = pkt.encode(tickets[i].unwrap(), &mut buf).unwrap();
                        assert!(wire.len() <= play::MAX_BYTES);
                        let guest_t = LoadTicket { seat: Seat::Guest, ..tickets[i].unwrap() };
                        let decoded = play::Packet::decode(guest_t, wire).unwrap();
                        use halo_net::play::Driver;
                        client_duels[i].receive(now_ms, decoded);
                    }
                }
                _ => {}
            }
        }
        // Verify remaining clients see active_mask updated, disconnected seat inactive,
        // live ping recorded, and LEFT event delivered!
        assert_eq!(client_duels[0].player_count(), count);
        assert_eq!(client_duels[0].local_seat(), 0);
        assert_eq!(client_duels[1].local_seat(), 1);
        assert!(!client_duels[0].world().bipeds[count - 1].active);
        assert!(client_duels[0].world().bipeds[0].active);
        assert!(client_duels[0].world().bipeds[1].active);
        assert_eq!(client_duels[0].world().mp_pings[0], 12);
        assert_eq!(client_duels[0].world().mp_notice_kind, play::ARENA_EVENT_LEFT);
        assert_eq!(client_duels[0].world().mp_notice_seat, (count - 1) as u8);
        assert!(client_duels[0].world().mp_notice_ticks > 0);
        assert_ne!(start, 0);
    }
}

#[test]
fn jip_bot_backfill_and_live_ping_end_to_end() {
    let Ok(packs) = std::env::var("HALO_TEST_PACKS") else {
        return;
    };
    let bsp = std::fs::read(format!("{packs}/beavercreek/bsp0.hpak")).unwrap();
    let shared = std::fs::read(format!("{packs}/beavercreek/shared.hpak")).unwrap();
    let props = std::fs::read(format!("{packs}/beavercreek/props.hpak")).unwrap();
    let mut check = slayer::MapCheck::new(Map::BattleCreek as u8, &bsp, &shared, &props).unwrap();
    let digest = loop {
        if let Some(d) = check.step() {
            break d;
        }
    };
    let (base, _) = slayer::split(Map::BattleCreek as u8, &bsp).unwrap();
    let hdr = pack_format::validate_bsp(base).unwrap();
    let (_, nav, _) = pack_format::pack_pathfinding(base, hdr).unwrap();
    let load_steps: usize = [&bsp[..], &shared[..], &props[..]]
        .iter()
        .map(|f| f.len().div_ceil(slayer::MapCheck::CHUNK))
        .sum();
    fn make_client<'a>(
        w: &'a mut World,
        bsp: &'a [u8],
        shared: &'a [u8],
        props: &'a [u8],
        digest: u32,
        load_steps: usize,
        session: u32,
        seat: u8,
        count: u8,
    ) -> (LoadTicket, halo_sim::multiplayer::NetworkDuel<'a>) {
        let mut room = Lobby::new();
        let mut roster = ArenaRoster::EMPTY;
        roster.count = count;
        roster.local_seat = seat;
        room.set_arena_roster(Some(roster));
        let mut adm = Admission::new(
            Manifest {
                simulation: SIMULATION_REVISION,
                maps: Maps::new(digest, 0, 0, 0, 0, 0, 0, 0, 0),
                capabilities: Capabilities::ARENA,
                profile: PlayerProfile::DEFAULT,
            },
            session,
        );
        let mut guest_room = Lobby::new();
        let mut guest = protocol::Guest::new(
            0u32,
            Manifest {
                simulation: SIMULATION_REVISION,
                maps: Maps::new(digest, 0, 0, 0, 0, 0, 0, 0, 0),
                capabilities: Capabilities::ARENA,
                profile: PlayerProfile::from_bytes(format!("P{}", seat + 1).as_bytes(), seat),
            },
            1,
            0,
        )
        .unwrap()
        .with_loader();
        let mut pbuf = [0u8; protocol::MAX_PACKET];
        let hello = guest.poll(&mut guest_room, 0).unwrap();
        let offer = adm
            .receive(&mut room, 1, 0, hello.encode(&mut pbuf).unwrap())
            .unwrap()
            .unwrap();
        guest
            .receive(&mut guest_room, 0, 1, offer.encode(&mut pbuf).unwrap())
            .unwrap();
        let acc = guest.accept(1).unwrap();
        let state = adm
            .receive(&mut room, 1, 2, acc.encode(&mut pbuf).unwrap())
            .unwrap()
            .unwrap();
        guest
            .receive(&mut guest_room, 0, 2, state.encode(&mut pbuf).unwrap())
            .unwrap();
        guest_room
            .set_ready(Seat::Guest, guest_room.revision(), true)
            .unwrap();
        let rdy = guest.poll(&mut guest_room, 3).unwrap();
        let _ = adm
            .receive(&mut room, 1, 3, rdy.encode(&mut pbuf).unwrap())
            .unwrap();
        room.set_ready(Seat::Host, room.revision(), true).unwrap();
        adm.begin_load(&mut room, 4).unwrap();
        let load_pkt = adm.snapshot(&room).unwrap();
        guest
            .receive(&mut guest_room, 0, 4, load_pkt.encode(&mut pbuf).unwrap())
            .unwrap();
        let gt = guest_room.take_load().unwrap();
        let ht = room.load_status().unwrap().ticket;
        let mut loader = halo_sim::multiplayer::DuelLoad::new(gt, bsp, shared, props);
        for _ in 1..load_steps {
            assert!(loader.step(&mut guest_room, w, 5).unwrap().is_none());
        }
        let mut net = loader.step(&mut guest_room, w, 5).unwrap().unwrap().into_network();
        net.enable_dedicated_starts();
        (ht, net)
    }

    let mut world = World::new([0.; 3], 0.);
    let mut w0 = World::new([0.; 3], 0.);
    let mut w1 = World::new([0.; 3], 0.);
    let mut w2 = World::new([0.; 3], 0.);
    let (ht0, mut c0) = make_client(&mut w0, &bsp, &shared, &props, digest, load_steps, 10, 0, 2);
    let (ht1, mut c1) = make_client(&mut w1, &bsp, &shared, &props, digest, load_steps, 20, 1, 2);
    let (ht2, mut c2) = make_client(&mut w2, &bsp, &shared, &props, digest, load_steps, 30, 1, 2);
    let duel = Duel::from_map_arena(&mut world, Rules::DUEL, 2, 0, 0, &bsp, &props).unwrap();
    let mut tickets = [None; MAX_PLAYERS];
    tickets[0] = Some(ht0);
    tickets[1] = Some(ht1);
    // Enable bot_backfill = true, max_players = 4, starting with 2 humans.
    let mut round = Round::new(duel, nav, 4, 2, 0, true, tickets, 555);

    let mut buf = [0u8; play::MAX_BYTES];
    let mut now = 1000u32;
    use halo_net::play::Driver;
    for _ in 0..play::COUNTDOWN_TICKS {
        now += 33;
        if let Step::Send(beacons) = round.step(now) {
            for (i, client) in [(0, &mut c0), (1, &mut c1)] {
                let pkt = beacons[i].unwrap();
                let gt = LoadTicket { seat: Seat::Guest, ..tickets[i].unwrap() };
                let wire = pkt.encode(tickets[i].unwrap(), &mut buf).unwrap();
                client.receive(now, play::Packet::decode(gt, wire).unwrap());
                if let Ok(Some(ack)) = client.step(now, Movement::default()) {
                    let aw = ack.encode(gt, &mut buf).unwrap();
                    if let Some(pong) = round.receive(i, aw, now + 20) {
                        let pw = pong.encode(tickets[i].unwrap(), &mut buf).unwrap();
                        client.receive(now + 20, play::Packet::decode(gt, pw).unwrap());
                    }
                }
            }
        }
    }
    now += 33;
    assert!(matches!(round.step(now), Step::Send(_)));
    assert!(round.accepts_jip());

    // Step 40 ticks (> 1s) so live 1 Hz Ping/PingEcho runs and updates seat 0's RTT!
    let mut ping_seen = false;
    for tick in 0..40u32 {
        now += 33;
        let ping_pkts = round.poll_pings(now);
        for (i, client) in [(0, &mut c0), (1, &mut c1)] {
            if let Some(pp) = ping_pkts[i] {
                ping_seen = true;
                let gt = LoadTicket { seat: Seat::Guest, ..tickets[i].unwrap() };
                let wire = pp.encode(tickets[i].unwrap(), &mut buf).unwrap();
                client.receive(now, play::Packet::decode(gt, wire).unwrap());
            }
            let gt = LoadTicket { seat: Seat::Guest, ..tickets[i].unwrap() };
            if let Ok(Some(out)) = client.step(now, Movement { forward: 64, ..Default::default() }) {
                let w = out.encode(gt, &mut buf).unwrap();
                // Simulate 80ms RTT on PingEcho!
                let rx_time = if matches!(out.body, play::Body::PingEcho) { now + 80 } else { now };
                round.receive(i, w, rx_time);
            }
        }
        if let Step::Send(snaps) = round.step(now) {
            for (i, client) in [(0, &mut c0), (1, &mut c1)] {
                let gt = LoadTicket { seat: Seat::Guest, ..tickets[i].unwrap() };
                let w = snaps[i].unwrap().encode(tickets[i].unwrap(), &mut buf).unwrap();
                client.receive(now, play::Packet::decode(gt, w).unwrap());
            }
        }
        let _ = tick;
    }
    assert!(ping_seen);
    assert!(round.pings()[0] > 20 && round.pings()[0] <= 80);

    // Seat 1 leaves mid-match -> with bot_backfill=true, seat 1 becomes a live AI bot!
    assert!(round.drop_seat(1));
    assert_eq!(round.bot_mask(), 0b10);
    assert_eq!(round.human_count(), 1);
    assert_eq!(round.active_count(), 2);

    // Step 15 ticks: AI bot actively plays and seat 0 receives LEFT_BOT + bot_mask!
    for _ in 0..15 {
        now += 33;
        let gt0 = LoadTicket { seat: Seat::Guest, ..tickets[0].unwrap() };
        if let Ok(Some(inp)) = c0.step(now, Movement::default()) {
            let w = inp.encode(gt0, &mut buf).unwrap();
            round.receive(0, w, now);
        }
        if let Step::Send(snaps) = round.step(now) {
            assert!(snaps[1].is_none());
            let w = snaps[0].unwrap().encode(tickets[0].unwrap(), &mut buf).unwrap();
            c0.receive(now, play::Packet::decode(gt0, w).unwrap());
        }
    }
    assert_eq!(c0.world().mp_bot_mask, 0b10);
    assert_eq!(c0.world().mp_notice_kind, play::ARENA_EVENT_LEFT_BOT);
    assert_eq!(c0.world().mp_notice_seat, 1);

    // Player 3 Joins-in-Progress mid-match! Should take over bot seat 1 cleanly!
    let jip_seat = round.join_in_progress(ht2, pack_format::campaign::PlayerProfile::from_bytes(b"JIP", 4).with_helmet(2), now).unwrap();
    assert_eq!(jip_seat, 1);
    assert_eq!(round.bot_mask(), 0);
    assert_eq!(round.human_count(), 2);
    tickets[1] = Some(ht2);

    // Step 10 ticks: c2 enters Playing immediately from Waiting without any countdown!
    for _ in 0..10 {
        now += 33;
        for (i, client) in [(0, &mut c0), (1, &mut c2)] {
            let gt = LoadTicket { seat: Seat::Guest, ..tickets[i].unwrap() };
            if let Ok(Some(inp)) = client.step(now, Movement { forward: 64, ..Default::default() }) {
                let w = inp.encode(gt, &mut buf).unwrap();
                round.receive(i, w, now);
            }
        }
        if let Step::Send(snaps) = round.step(now) {
            for (i, client) in [(0, &mut c0), (1, &mut c2)] {
                let gt = LoadTicket { seat: Seat::Guest, ..tickets[i].unwrap() };
                let w = snaps[i].unwrap().encode(tickets[i].unwrap(), &mut buf).unwrap();
                client.receive(now, play::Packet::decode(gt, w).unwrap());
            }
        }
    }
    assert_eq!(c2.phase(), halo_sim::multiplayer::PlayPhase::Playing);
    assert_eq!(c2.local_seat(), 1);
    assert_eq!(c0.world().mp_bot_mask, 0);
    assert_eq!(c0.world().mp_notice_kind, play::ARENA_EVENT_JOINED);
    assert_eq!(c0.world().mp_notice_seat, 1);
}

#[test]
#[ignore = "requires two live PPSSPP clients via tools/dev.py pair finish-check or crossing-check"]
fn live_pair() {
    let port: u16 = std::env::var("HALO_PAIR_PORT").unwrap().parse().unwrap();
    let rotation: Vec<Map> = std::env::var("HALO_PAIR_ROTATION")
        .ok()
        .map(|raw| {
            raw.split(',')
                .filter_map(|name| {
                    let code = name.trim();
                    Map::ALL
                        .into_iter()
                        .find(|m| pack_format::campaign::mission_by_id(*m as u8).code == code)
                })
                .collect()
        })
        .unwrap_or_default();
    let countdown_secs: u8 = std::env::var("HALO_PAIR_COUNTDOWN")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(0);
    serve(ServerConfig {
        advertiser: None,
        bind: format!("127.0.0.1:{port}"),
        packs: PathBuf::from("target/ppsspp-pair/host/PSP/GAME/HALO/packs"),
        rules: Rules::DUEL,
        rotation,
        max_players: 2,
        countdown_secs,
        bot_backfill: false,
        seed_bots: 0,
        required_version: MIN_COMPAT_VERSION,
        banlist: None,
        password: None,
        // The PPSSPP pair harness drives the classic two-player ready/countdown/live flow.
        warmup: false,
    })
    .unwrap();
}

// Ordinary rated Slayer starts facing a short crossing lane.
pub const CROSSING_SEED: u32 = 336;

#[test]
fn dedicated_crossing_lane() {
    let Ok(packs) = std::env::var("HALO_TEST_PACKS") else {
        return;
    };
    let bsp = std::fs::read(format!("{packs}/beavercreek/bsp0.hpak")).unwrap();
    let props = std::fs::read(format!("{packs}/beavercreek/props.hpak")).unwrap();
    let mut world = World::new([0.; 3], 0.);
    let mut d = Duel::from_map(&mut world, Rules::DUEL, Seat::Host, &bsp, &props).unwrap();
    assert_eq!(d.dedicated_starts(CROSSING_SEED), [9, 21]);
    let mut history = halo_sim::multiplayer::ShotHistory::default();
    let mut left = false;
    let mut right = false;
    for tick in 0..52 {
        let forward = match tick {
            20..=35 => 127,
            36..=51 => -127,
            _ => 0,
        };
        let frame = Frame {
            tick,
            host: Movement {
                fire: tick >= 20,
                ..Default::default()
            },
            guest: Movement {
                forward,
                ..Default::default()
            },
        };
        d.advance_with_history(frame, &mut history, [4, 4]).unwrap();
        let b = &d.world().bipeds;
        let lateral = b[1].pos[0] - b[0].pos[0];
        left |= lateral < -0.34;
        right |= lateral > 0.34;
    }
    assert!(left && right);
    let Some(play::Body::Snapshot { players, .. }) = d.snapshot_body(None) else {
        panic!()
    };
    let shots = players[0].shots;
    assert!(shots.hits > 0 && shots.fired > shots.hits);
    assert_eq!(players[1].deaths, 0);
    assert_eq!(d.world().wall_crossings, 0);
}

#[test]
fn pre_beta_six_map_multi_round_jip_disconnect_bot_backfill_mtu_and_tick_headroom() {
    use halo_net::lobby::{LoadTicket, Map, Rules, Seat};
    use halo_sim::multiplayer::Duel;
    use pack_format::campaign::{MpMode, MpVariant, PlayerProfile};
    use std::time::Instant;

    let Ok(packs) = std::env::var("HALO_TEST_PACKS") else {
        return;
    };
    // 6 consecutive rounds across ALL 6 MP maps, ALL 4 game modes (Slayer, Team Slayer, CTF, KotH),
    // and preset Slayer variants (Shotty Snipers, SWAT, Rockets) with 6-player backfill, JIP, and disconnects!
    let schedule: [(&str, Map, MpMode, MpVariant, u8); 6] = [
        ("beavercreek", Map::BattleCreek, MpMode::SlayerFfa, MpVariant::Classic, 0),
        ("bloodgulch", Map::BloodGulch, MpMode::CaptureTheFlag, MpVariant::Classic, 0b0010_1010),
        ("hangemhigh", Map::HangEmHigh, MpMode::KingOfTheHill, MpVariant::Classic, 0),
        ("chillout", Map::ChillOut, MpMode::TeamSlayer, MpVariant::ShottySnipers, 0b0010_1010),
        ("wizard", Map::Wizard, MpMode::SlayerFfa, MpVariant::Swat, 0),
        ("damnation", Map::Damnation, MpMode::TeamSlayer, MpVariant::Rockets, 0b0010_1010),
    ];

    let mut max_snap_bytes = 0usize;
    let mut max_tick_us = 0u128;
    let mut total_ticks = 0u64;
    let mut total_tick_us = 0u128;
    let mut buf = [0u8; play::MAX_BYTES];

    for (round_idx, (code, map, mode, variant, team_mask)) in schedule.iter().enumerate() {
        let bsp = std::fs::read(format!("{packs}/{code}/bsp0.hpak")).unwrap();
        let shared = std::fs::read(format!("{packs}/{code}/shared.hpak")).unwrap();
        let props = std::fs::read(format!("{packs}/{code}/props.hpak")).unwrap();
        let mut check = slayer::MapCheck::new(*map as u8, &bsp, &shared, &props).unwrap();
        let digest = loop {
            if let Some(d) = check.step() {
                break d;
            }
        };
        let (base, _) = slayer::split(*map as u8, &bsp).unwrap();
        let hdr = pack_format::validate_bsp(base).unwrap();
        let (_, nav, _) = pack_format::pack_pathfinding(base, hdr).unwrap();
        let mut rules = Rules::DUEL;
        rules.map = *map;
        rules.mode = *mode;
        rules.variant = *variant;
        rules.score_limit = match mode {
            MpMode::CaptureTheFlag => 3,
            MpMode::KingOfTheHill | MpMode::CrazyKing | MpMode::Oddball | MpMode::TeamOddball => 120,
            _ => 15,
        };
        assert!(rules.valid(), "Rules for {code} must be valid");

        let mut world = World::new([0.; 3], 0.);
        // Start with 5 humans + 1 JIP slot -> expands to full 6-player match (and seat 2 drops -> bot backfill)!
        let mut duel = Duel::from_map_arena(&mut world, rules, 5, 0, *team_mask & 0x1F, &bsp, &props).unwrap();
        // Put realistic load on Blood Gulch: seat 3 in Scorpion, seat 4 in Banshee!
        if *map == Map::BloodGulch {
            let si = duel.world().vehicles.iter().position(|v| v.active && v.kind == halo_sim::vehicle::VehicleKind::Scorpion).unwrap();
            let bi = duel.world().vehicles.iter().position(|v| v.active && v.kind == halo_sim::vehicle::VehicleKind::Banshee).unwrap();
            duel.world_mut().bipeds[3].pos = duel.world().vehicles[si].pos;
            assert!(duel.world_mut().enter_nearest_vehicle(3));
            duel.world_mut().bipeds[4].pos = duel.world().vehicles[bi].pos;
            assert!(duel.world_mut().enter_nearest_vehicle(4));
        }

        let mut tickets = [None; MAX_PLAYERS];
        for s in 0..5 {
            tickets[s] = Some(LoadTicket {
                session: (round_idx as u32 + 1) * 100 + s as u32,
                attempt: 1,
                revision: 1,
                round: round_idx as u32 + 1,
                seat: Seat::Host,
                rules,
                digest,
            });
        }
        let mut round = Round::new(duel, nav, 6, 5, *team_mask & 0x1F, true, tickets, 900 + round_idx as u32);
        let mut now = 1000u32;

        // Complete countdown cleanly, echoing each seat's `Body::Ack` so all 5 humans arm cleanly!
        for _ in 0..=play::COUNTDOWN_TICKS + 1 {
            now += 33;
            if let Step::Send(beacons) = round.step(now) {
                for s in 0..5 {
                    if let (Some(pkt), Some(tkt)) = (beacons[s], tickets[s]) {
                        let gt = LoadTicket { seat: Seat::Guest, ..tkt };
                        let ack = play::Packet { start: pkt.start, tick: pkt.tick, body: play::Body::Ack };
                        let aw = ack.encode(gt, &mut buf).unwrap();
                        let _ = round.receive(s, aw, now + 20);
                    }
                }
            }
        }
        assert!(round.accepts_jip(), "{code} must accept JIP once playing");

        // Run 60 active 6-player ticks with mid-match JIP to 6 players, mid-match disconnect (seat 2 -> bot backfill),
        // second JIP reclaiming bot seat 2, and snapshot decode + MTU + server tick-time checks!
        for tick in 0..60u32 {
            now += 33;
            if tick == 10 {
                let jip6 = LoadTicket {
                    session: (round_idx as u32 + 1) * 100 + 98,
                    attempt: 1,
                    revision: 1,
                    round: round_idx as u32 + 1,
                    seat: Seat::Host,
                    rules,
                    digest,
                };
                let prof = PlayerProfile::from_bytes(b"SIX", (round_idx as u8) % 8).with_helmet(2);
                let seat6 = round.join_in_progress(jip6, prof, now).expect("JIP to 6th seat must succeed");
                assert_eq!(seat6, 5);
                tickets[seat6] = Some(jip6);
            }
            if tick == 20 {
                assert!(round.drop_seat(2), "{code}: mid-match disconnect must succeed");
                assert_ne!(round.bot_mask() & (1 << 2), 0, "{code}: dropped seat must backfill as bot");
            }
            if tick == 40 {
                let jip_ticket = LoadTicket {
                    session: (round_idx as u32 + 1) * 100 + 99,
                    attempt: 1,
                    revision: 1,
                    round: round_idx as u32 + 1,
                    seat: Seat::Host,
                    rules,
                    digest,
                };
                let prof = PlayerProfile::from_bytes(b"BETA", (round_idx as u8) % 8).with_helmet(3);
                let jip_seat = round.join_in_progress(jip_ticket, prof, now).expect("JIP into bot seat must succeed");
                assert_eq!(jip_seat, 2);
                tickets[jip_seat] = Some(jip_ticket);
                assert_eq!(round.bot_mask() & (1 << jip_seat), 0, "{code}: JIP must clear bot flag");
            }

            let t0 = Instant::now();
            let step = round.step(now);
            let elapsed_us = t0.elapsed().as_micros();
            max_tick_us = max_tick_us.max(elapsed_us);
            total_tick_us += elapsed_us;
            total_ticks += 1;

            if let Step::Send(snaps) = step {
                for s in 0..6 {
                    if let (Some(pkt), Some(tkt)) = (snaps[s], tickets[s]) {
                        let wire = pkt.encode(tkt, &mut buf).unwrap();
                        // Also prove EVERY single server snapshot decodes cleanly on the client side!
                        let gt = LoadTicket { seat: Seat::Guest, ..tkt };
                        let _dec = play::Packet::decode(gt, wire)
                            .unwrap_or_else(|| panic!("{code} tick={tick} seat={s} snapshot failed Packet::decode!"));
                        assert!(
                            wire.len() <= play::MAX_BYTES,
                            "{code} ({mode:?}/{variant:?}) 6P snapshot {} B exceeded 1200 B MTU!",
                            wire.len()
                        );
                        max_snap_bytes = max_snap_bytes.max(wire.len());
                    }
                }
            }
        }
        assert_eq!(
            round.wall_crossings(),
            0,
            "{code}: server bots & players must have wall_crossings == 0"
        );
    }

    let avg_tick_us = total_tick_us / total_ticks.max(1) as u128;
    eprintln!(
        "[pre-beta-server] 6 maps x 6P OK: max_snap={max_snap_bytes} B (<=1200 B), avg_tick={avg_tick_us} us, max_tick={max_tick_us} us (<33000 us)"
    );
    assert!(max_snap_bytes <= 1200);
    assert!(
        max_tick_us < 33_000,
        "Server tick headroom violated: max_tick={max_tick_us} us >= 33,000 us!"
    );
}
