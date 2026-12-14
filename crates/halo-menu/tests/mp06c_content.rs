//! Run the native preflight against a read-only Memory Stick double.
extern crate self as psp;
#[path = "../../halo-psp/src/mp_content.rs"]
mod content;
use content::{Catalog, Failure};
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
    assert_ne!(packs.maps[Map::BattleCreek].unwrap(), 0);
    assert_ne!(packs.maps[Map::BloodGulch].unwrap(), 0);
    assert_eq!(prepare().manifest(), packs.manifest());
}
