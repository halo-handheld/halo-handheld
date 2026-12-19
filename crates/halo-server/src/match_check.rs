//! Test-only controller for two connected replicas. Only the sampled controls
//! change. The server still runs the ordinary 30 Hz duel and score handshake.
use super::*;
use halo_sim::{
    collision::{check_wall_segment, CollisionWorld},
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
            let visible = check_wall_segment(me.eye_pos(), them.eye_pos(), self.col).is_none();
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
    // Normal finish, delayed reply after the display hold, then a player
    // going silent during postgame. Reuse one arena's world across rounds.
    for reply in [Some(0), Some(96), None] {
        finish_case(&mut world, &bsp, &props, reply);
    }
}

fn finish_case(world: &mut World, bsp: &[u8], props: &[u8], second_reply: Option<u32>) {
    let duel = Duel::from_map(world, Rules::DUEL, Seat::Host, bsp, props).unwrap();
    let tickets = [1, 2].map(|session| LoadTicket {
        session,
        attempt: 1,
        revision: 1,
        round: 1,
        digest: 1,
        rules: Rules::DUEL,
        seat: Seat::Host,
    });
    let mut round = Round::new(duel, tickets, SEED);
    round.pads = Some(Pads::new(bsp, props));
    let mut buf = [0; play::MAX_BYTES];
    let mut starts = [0; 2];
    for _ in 0..play::COUNTDOWN_TICKS {
        if let Step::Send(beacons) = round.step() {
            for (i, pkt) in beacons.into_iter().enumerate() {
                starts[i] = pkt.start;
                let ack = play::Packet {
                    body: play::Body::Ack,
                    ..pkt
                };
                round.receive(i, ack.encode(tickets[i], &mut buf).unwrap());
            }
        }
    }
    assert!(matches!(round.step(), Step::Send(_)));
    for tick in 0..5400 {
        for i in 0..2 {
            let pkt = play::Packet {
                start: starts[i],
                tick,
                body: play::Body::Input {
                    count: 1,
                    samples: [Movement::default(); 3],
                },
            };
            round.receive(i, pkt.encode(tickets[i], &mut buf).unwrap());
        }
        assert!(!matches!(round.step(), Step::Abort));
        if round.results.is_some() {
            break;
        }
    }
    let results = round
        .results
        .expect("test players must reach the score limit within 5400 ticks");
    assert_eq!(results[1].kills, [15, 1]);
    assert_eq!(results[0].kills, [1, 15]);
    assert_eq!(results[0].deaths, [15, 1]);
    assert_eq!(results[1].deaths, [1, 15]);
    assert_eq!(round.pads.as_ref().unwrap().respawns, [1, 14]);
    let ack = |i: usize| play::Packet {
        start: starts[i],
        tick: results[i].tick,
        body: play::Body::ResultAck {
            kills: results[i].kills,
            deaths: results[i].deaths,
        },
    };
    round.receive(0, ack(0).encode(tickets[0], &mut buf).unwrap());
    let wrong = play::Packet {
        tick: results[1].tick - 1,
        ..ack(1)
    };
    round.receive(1, wrong.encode(tickets[1], &mut buf).unwrap());
    let reversed = play::Packet {
        body: ack(0).body,
        ..ack(1)
    };
    round.receive(1, reversed.encode(tickets[1], &mut buf).unwrap());
    let finish = second_reply.map_or(150, |tick| 90.max(tick + 1));
    for n in 1..=finish {
        if second_reply == Some(n - 1) {
            round.receive(1, ack(1).encode(tickets[1], &mut buf).unwrap());
        }
        if n == finish {
            if second_reply.is_some() {
                assert!(matches!(round.step(), Step::Complete));
            } else {
                assert!(matches!(round.step(), Step::Abort));
            }
            break;
        }
        if second_reply == Some(0) {
            assert!(matches!(round.step(), Step::Wait));
            continue;
        }
        match round.step() {
            Step::Wait => assert_ne!(n % 6, 0),
            Step::Send(pkts) => {
                assert_eq!(n % 6, 0);
                for i in 0..2 {
                    let guest = LoadTicket {
                        seat: Seat::Guest,
                        ..tickets[i]
                    };
                    let data = pkts[i].encode(tickets[i], &mut buf).unwrap();
                    let pkt = play::Packet::decode(guest, data).unwrap();
                    assert_eq!(pkt.tick, results[i].tick);
                    let play::Body::Snapshot { players, .. } = pkt.body else {
                        panic!()
                    };
                    assert_eq!(players.map(|p| p.kills), results[i].kills);
                    assert_eq!(players.map(|p| p.deaths), results[i].deaths);
                }
            }
            _ => panic!("must wait for the correct second acknowledgment"),
        }
    }
}

#[test]
#[ignore = "requires two live PPSSPP clients via tools/dev.py pair finish-check or crossing-check"]
fn live_pair() {
    let port: u16 = std::env::var("HALO_PAIR_PORT").unwrap().parse().unwrap();
    serve(
        format!("127.0.0.1:{port}"),
        PathBuf::from("target/ppsspp-pair/host/PSP/GAME/HALO/packs"),
        Rules::DUEL,
    )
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
