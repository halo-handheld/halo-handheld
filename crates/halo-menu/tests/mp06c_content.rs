//! Run the native preflight against a read-only Memory Stick double.
extern crate self as psp;
#[path = "../../halo-psp/src/mp_content.rs"]
mod content;
use content::{Catalog, Failure};
use pack_format::{campaign::mission_by_id, slayer::{self, TAIL_BYTES}};
use halo_menu::lobby::{protocol::{Admission, Map, Guest, Message, Refusal, MAX_PACKET},
                       Lobby, Rules};
#[path = "mp06/card.rs"]
mod card;
use card::{build_mission_path, card, install, sys, FILES};

#[repr(align(16))]
struct Scratch([u8; 16384]);

fn prepare() -> Catalog {
    let packs = Catalog::prepare(&mut Scratch([0; 16384]).0);
    card(|c| assert!(c.open.is_none()));
    packs
}

#[test]
fn mp06c_digest_covers_all_files_handles_partial_reads_and_caches_manifest() {
    install(None);
    let first = prepare().manifest();
    assert_ne!(first.maps[Map::BattleCreek], 0);
    assert_ne!(first.maps[Map::BattleCreek], first.maps[Map::BloodGulch]);
    card(|c| c.max_read = Some(31));
    let cached = Catalog::prepare(&mut Scratch([0; 16384]).0[..1024]);
    let reads = card(|c| c.reads);
    assert_eq!(cached.manifest(), first);
    assert_eq!(cached.manifest(), first);
    assert_eq!(card(|c| c.reads), reads);
    for file in FILES {
        let path = format!("beavercreek/{file}");
        card(|c| c.files.get_mut(&path).unwrap()[8192] ^= 1);
        let remote = prepare().manifest();
        assert_ne!(remote.maps[Map::BattleCreek], first.maps[Map::BattleCreek]);
        assert_eq!(remote.maps[Map::BloodGulch], first.maps[Map::BloodGulch]);
        assert_eq!(first.check(remote, Rules::DUEL), Err(Refusal::Map));
        card(|c| c.files.get_mut(&path).unwrap()[8192] ^= 1);
    }
}

#[test]
fn mp06c_one_missing_or_invalid_map_does_not_disable_the_other() {
    for fault in 0..4 {
        install(None);
        card(|c| {
            let key = "beavercreek/shared.hpak";
            match fault {
                0 => { c.files.remove(key); }
                1 => c.files.get_mut(key).unwrap()[4] ^= 1,
                2 => c.files.get_mut(key).unwrap().truncate(10),
                _ => c.files.get_mut(key).unwrap()[8..12].fill(255),
            }
        });
        let packs = prepare();
        assert_eq!(packs.maps[Map::BattleCreek].unwrap_err().file, "shared.hpak");
        assert_eq!(packs.manifest().maps[Map::BattleCreek], 0);
        assert_ne!(packs.manifest().maps[Map::BloodGulch], 0);
    }
}

#[test]
fn mp06c_card_errors_release_descriptor_and_retry_with_no_stale_digest() {
    install(None);
    for (name, expected) in [("read", Failure::Read(-9)), ("eof", Failure::Read(0)),
                             ("seek", Failure::Size), ("close", Failure::Close(-12))] {
        card(|c| c.fault = Some(name));
        let packs = prepare();
        assert_eq!(packs.maps[Map::BattleCreek].unwrap_err().reason, expected);
        assert_eq!(packs.manifest().maps[Map::BloodGulch], 0);
    }
    card(|c| c.fault = None);
    assert!(prepare().maps[Map::BattleCreek].is_ok());
    assert_eq!(Catalog::prepare(&mut [0; 1]).maps[Map::BattleCreek].unwrap_err().reason, Failure::Scratch);
}

#[test]
fn mp06c_admission_rejects_same_size_pack_change_without_reserving_the_seat() {
    install(None);
    let original = prepare().manifest();
    let mut host = Admission::new(original, 41);
    let mut room = Lobby::new();
    card(|c| c.files.get_mut("beavercreek/props.hpak").unwrap()[7921] ^= 1);
    for (attempt, content, expected) in [
        (1, prepare().manifest(), Message::Reject(Refusal::Map)),
        (2, original, Message::Offer(room.rules())),
    ] {
        let mut guest = Guest::new(1u8, content, attempt, 0).unwrap();
        let mut buf = [0; MAX_PACKET];
        let hello = guest.poll(&mut Lobby::new(), 0).unwrap();
        let reply = host.receive(&mut room, 2u8,
                                 0, hello.encode(&mut buf).unwrap()).unwrap().unwrap();
        assert_eq!(reply.message, expected);
        assert!(!room.has_guest());
    }
}

#[test]
fn mp06c_installed_pack_preflight_when_test_directory_is_supplied() {
    let Some(root) = std::env::var_os("HALO_TEST_PACKS") else { return };
    install(Some(root.into()));
    let packs = prepare();
    for map in Map::ALL {
        let key = format!("{}/bsp0.hpak", mission_by_id(map as u8).code);
        // Older installed packs can still play offline. Network preflight must
        // flag their missing table explicitly, even if both consoles lack it.
        let legacy = card(|c| matches!(slayer::split(map as u8, &c.files[&key]),
                                       Err(slayer::Error::Missing)));
        if legacy {
            let issue = packs.maps[map].unwrap_err();
            assert_eq!(issue.file, "bsp0.hpak");
            assert_eq!(issue.reason, Failure::Starts(slayer::Error::Missing));
            assert_eq!(packs.manifest().maps[map], 0);
        } else {
            assert_ne!(packs.maps[map].unwrap(), 0);
        }
    }
    assert_eq!(prepare().manifest(), packs.manifest());
}

#[test]
fn mp08a_preflight_rejects_stale_truncated_or_swapped_starts_per_map() {
    let key = "beavercreek/bsp0.hpak";
    for (fault, expected) in [
        ("missing", slayer::Error::Missing), ("truncated", slayer::Error::Missing),
        ("swapped", slayer::Error::WrongMap), ("bsp", slayer::Error::WrongMap),
        ("version", slayer::Error::Version), ("count", slayer::Error::Count),
        ("length", slayer::Error::Length), ("coordinate", slayer::Error::Checksum),
        ("geometry", slayer::Error::Checksum),
    ] {
        install(None);
        card(|c| {
            let other = c.files["bloodgulch/bsp0.hpak"].clone();
            let file = c.files.get_mut(key).unwrap();
            let at = file.len() - TAIL_BYTES;
            match fault {
                "missing" => file.truncate(at),
                "truncated" => { file.pop(); }
                "swapped" => file[at..].copy_from_slice(&other[at..]),
                "bsp" => file[at + 6] = 1,
                "version" => file[at + 4] += 1,
                "count" => file[at + 7] = 255,
                "length" => file[at + 8] ^= 1,
                "coordinate" => file[at + 12] ^= 1,
                "geometry" => file[at - 1] ^= 1,
                _ => unreachable!(),
            }
            c.max_read = Some(17);
        });
        let packs = prepare();
        assert_eq!(packs.maps[Map::BattleCreek].unwrap_err().reason, Failure::Starts(expected), "{fault}");
        assert_eq!(
            packs.manifest().available(),
            Map::BloodGulch.mask() | Map::HangEmHigh.mask() | Map::ChillOut.mask() | Map::Wizard.mask() | Map::Damnation.mask() | Map::Sidewinder.mask() | Map::FirefightHalo.mask() | Map::FirefightSpark.mask()
        );
    }
}

#[test]
fn mp08a_valid_but_different_pool_refuses_only_that_map_and_old_build_is_blocked() {
    install(None);
    let first = prepare().manifest();
    assert_eq!(first.simulation, halo_net::lobby::SIMULATION_REVISION);
    let mut old = first;
    old.simulation -= 1;
    assert_eq!(first.check(old, Rules::DUEL), Err(Refusal::Simulation));
    card(|c| {
        let bytes = c.files.get_mut("beavercreek/bsp0.hpak").unwrap();
        let (base, table) = slayer::split(Map::BattleCreek as u8, bytes).unwrap();
        let mut rows: Vec<_> = table.iter().collect();
        rows[0].facing = 0.5;
        let new_tail = slayer::encode(Map::BattleCreek as u8, base, &rows).unwrap();
        let at = base.len();
        bytes[at..].copy_from_slice(&new_tail);
    });
    let changed = prepare().manifest();
    assert_eq!(changed.available(), first.available());
    assert_eq!(first.check(changed, Rules::DUEL), Err(Refusal::Map));
    assert_eq!(first.check(changed, Rules { map: Map::BloodGulch, ..Rules::DUEL }), Ok(()));
}

#[test]
fn mp08a_source_to_pack_to_lobby_and_duel_for_both_installed_maps() {
    use halo_net::lobby::Seat;
    use halo_sim::{World, multiplayer::{Duel, DuelError, Frame}};
    let Ok(maps) = std::env::var("HALO_AUDIT_MAPS") else { return };
    let packs = std::env::var_os("HALO_TEST_PACKS").expect("set HALO_TEST_PACKS with HALO_AUDIT_MAPS");
    install(Some(packs.into()));
    for (map, count) in [
        (Map::BattleCreek, 22),
        (Map::BloodGulch, 16),
        (Map::HangEmHigh, 28),
        (Map::ChillOut, 25),
        (Map::Wizard, 16),
        (Map::Damnation, 30),
    ] {
        let id = map as u8;
        let code = mission_by_id(id).code;
        let scenario = halo_tags::HaloMap::open(format!("{maps}/{code}.map")).unwrap();
        let key = format!("{code}/bsp0.hpak");
        // Exercise the real writer on a private copy, even after a future recook.
        card(|c| {
            let bytes = c.files.get_mut(&key).unwrap();
            match slayer::split(id, bytes) {
                Ok((base, _)) => { let at = base.len(); bytes.truncate(at); }
                Err(slayer::Error::Missing) => {}
                Err(e) => panic!("bad installed table for {code}: {e:?}"),
            }
            let base_len = bytes.len();
            assert_eq!(halo_cook::append_slayer_starts(&scenario, 0, bytes).unwrap(), count);
            assert_eq!(bytes.len(), base_len + TAIL_BYTES);
            // Existing offline BSP readers can still use the complete file.
            pack_format::validate_bsp(bytes).unwrap();
            let (base, table) = slayer::split(id, bytes).unwrap();
            assert_eq!(base.len(), base_len);
            assert_eq!(table.iter().collect::<Vec<_>>(), scenario.slayer_starts(0).unwrap());
            let mut world = World::new([99.; 3], 0.);
            world.tick_count = 101;
            let rules = Rules { map, ..Rules::DUEL };
            for (requested, pack, reason) in [
                (map.other(), &bytes[..], slayer::Error::WrongMap),
                (map, base, slayer::Error::Missing),
            ] {
                let bad = Rules { map: requested, ..rules };
                assert!(matches!(Duel::from_bsp(&mut world, bad, Seat::Host, pack),
                                 Err(DuelError::InvalidStarts(err)) if err == reason));
                assert_eq!(world.tick_count, 101);
            }
            let mut duel = Duel::from_bsp(&mut world, rules, Seat::Guest, bytes).unwrap();
            for tick in 0..30 {
                duel.advance(Frame { tick, ..Frame::default() }).unwrap();
            }
            assert_eq!(duel.world().tick_count, 30);
            assert_eq!(duel.world().wall_crossings, 0);
            assert_ne!(duel.player(Seat::Host).pos, duel.player(Seat::Guest).pos);
            assert!(duel.world().bipeds[..2].iter().all(|b| b.is_player && b.health > 0.));
        });
    }
    let packs = prepare();
    for map in Map::ALL { assert_ne!(packs.maps[map].unwrap(), 0); }
    assert_eq!(prepare().manifest(), packs.manifest());
}

fn loading_pair(map: Map) -> (Admission<u8>, Lobby, Guest<u8>, Lobby) {
    loading_pair_at(map, 1, 2, 0)
}

fn loading_pair_at(map: Map, a: u8, b: u8, offset: u32) -> (Admission<u8>, Lobby, Guest<u8>, Lobby) {
    use halo_net::lobby::Seat;
    let clock = |t| offset.wrapping_add(t);
    let game = prepare().manifest();
    let (mut h, mut g) = (Lobby::new(), Lobby::new());
    h.apply_rules(Seat::Host, Rules { map, ..Rules::DUEL }).unwrap();
    let mut host = Admission::new(game, 123);
    let mut guest = Guest::new(a, game, 456, offset).unwrap().with_loader();
    let mut buf = [0; MAX_PACKET];
    let hello = guest.poll(&mut g, clock(0)).unwrap();
    let offer = host.receive(&mut h, b, 1, hello.encode(&mut buf).unwrap()).unwrap().unwrap();
    guest.receive(&mut g, a, clock(2), offer.encode(&mut buf).unwrap()).unwrap();
    let accept = guest.accept(clock(3)).unwrap();
    let joined = host.receive(&mut h, b, 4, accept.encode(&mut buf).unwrap()).unwrap().unwrap();
    guest.receive(&mut g, a, clock(5), joined.encode(&mut buf).unwrap()).unwrap();
    h.set_ready(Seat::Host, h.revision(), true).unwrap();
    g.set_ready(Seat::Guest, g.revision(), true).unwrap();
    let ready = guest.poll(&mut g, clock(6)).unwrap();
    host.receive(&mut h, b, 7, ready.encode(&mut buf).unwrap()).unwrap();
    host.begin_load(&mut h, 8).unwrap();
    let (_, request) = host.poll(&mut h, 9).unwrap().unwrap();
    guest.receive(&mut g, a, clock(10), request.encode(&mut buf).unwrap()).unwrap();
    (host, h, guest, g)
}

#[test]
fn mp08b_staged_bytes_must_match_preflight_and_cancelled_jobs_cannot_reset_world() {
    use halo_net::lobby::LoadFailure;
    use halo_sim::{World, multiplayer::DuelLoad};
    for fault in ["bsp0.hpak", "shared.hpak", "props.hpak", "cancel", "missing"] {
        install(None);
        let (_, mut h, _, _) = loading_pair(Map::BattleCreek);
        let ticket = h.take_load().unwrap();
        let mut w = World::new([1.; 3], 0.);
        w.tick_count = 71;
        let reads = card(|c| c.reads);
        card(|c| {
            if fault == "missing" { c.files.get_mut("beavercreek/props.hpak").unwrap().clear(); }
            else if fault != "cancel" { c.files.get_mut(&format!("beavercreek/{fault}")).unwrap()[8000] ^= 1; }
            let [bsp, shared, props] = FILES.map(|name| &c.files[&format!("beavercreek/{name}")][..]);
            let mut job = DuelLoad::new(ticket, bsp, shared, props);
            let expected = match fault {
                "cancel" => {
                    assert!(job.step(&mut h, &mut w, 11).unwrap().is_none());
                    h.cancel_load(ticket.revision);
                    LoadFailure::Cancelled
                }
                "missing" => LoadFailure::Read,
                _ => LoadFailure::Content,
            };
            let result = (12..20).find_map(|now| job.step(&mut h, &mut w, now).err());
            assert_eq!(result, Some(expected));
            assert_eq!(w.tick_count, 71);
            assert!(!h.loading());
        });
        assert_eq!(reads, card(|c| c.reads));
    }
}

fn with_installed_maps(mut check: impl FnMut(Map, &str)) {
    let Ok(maps) = std::env::var("HALO_AUDIT_MAPS") else { return };
    let root = std::env::var_os("HALO_TEST_PACKS").unwrap();
    install(Some(root.into()));
    for map in Map::ALL {
        let id = map as u8;
        let code = mission_by_id(id).code;
        card(|c| {
            let bytes = c.files.get_mut(&format!("{code}/bsp0.hpak")).unwrap();
            if matches!(slayer::split(id, bytes), Err(slayer::Error::Missing)) {
                let scenario = halo_tags::HaloMap::open(format!("{maps}/{code}.map")).unwrap();
                halo_cook::append_slayer_starts(&scenario, 0, bytes).unwrap();
            }
        });
        check(map, code);
    }
}

#[test]
fn mp08b_two_loaders_check_all_three_installed_packs_and_hold_tick_zero() {
    use halo_sim::{World, multiplayer::DuelLoad};
    with_installed_maps(|map, code| {
        let (mut host, mut h, mut guest, mut g) = loading_pair(map);
        let reads = card(|c| c.reads);
        let mut worlds = [World::new([99.; 3], 0.), World::new([98.; 3], 0.)];
        card(|c| {
            let files = FILES.map(|name| &c.files[&format!("{code}/{name}")][..]);
            let steps: usize = files.iter().map(|f| f.len().div_ceil(slayer::MapCheck::CHUNK)).sum();
            let [bsp, shared, props] = files;
            for (room, world) in [&mut h, &mut g].into_iter().zip(&mut worlds) {
                let ticket = room.take_load().unwrap();
                let mut job = DuelLoad::new(ticket, bsp, shared, props);
                for _ in 1..steps {
                    assert!(job.step(room, world, 20).unwrap().is_none());
                }
                let duel = job.step(room, world, 21).unwrap().expect("final chunk");
                assert_eq!(duel.world().tick_count, 0);
                assert_eq!(duel.world().player_index, ticket.seat as usize);
                assert!(!room.load_status().unwrap().confirmed);
            }
        });
        assert_eq!(worlds[0].world_state_hash(), worlds[1].world_state_hash());
        assert_eq!(card(|c| c.reads), reads);
        for now in [500, 1000] {
            let mut buf = [0; MAX_PACKET];
            let report = guest.poll(&mut g, now).unwrap();
            let reply = host.receive(&mut h, 2, now, report.encode(&mut buf).unwrap()).unwrap().unwrap();
            guest.receive(&mut g, 1, now, reply.encode(&mut buf).unwrap()).unwrap();
        }
        assert!(h.load_status().unwrap().confirmed && g.load_status().unwrap().confirmed);
    });
}

#[path = "mp06/play.rs"]
mod play;
