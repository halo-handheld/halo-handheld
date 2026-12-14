//! Run the native preflight against a read-only Memory Stick double.
extern crate self as psp;
#[path = "../../halo-psp/src/mp_content.rs"]
mod content;
use content::{Catalog, Failure};
use halo_menu::lobby::{protocol::{Admission, Map, Guest, Message, Refusal, MAX_PACKET},
                       Lobby, Rules};
use std::{cell::RefCell, collections::HashMap, ffi::{c_void, CStr}, path::PathBuf};

fn build_mission_path<'a>(code: &str, file: &str, out: &'a mut [u8; 96]) -> &'a [u8] {
    let path = format!("{code}/{file}\0");
    out[..path.len()].copy_from_slice(path.as_bytes());
    &out[..path.len()]
}

#[derive(Default)]
struct Card {
    files: HashMap<String, Vec<u8>>,
    open: Option<String>,
    position: usize,
    reads: usize,
    max_read: Option<usize>,
    fault: Option<&'static str>,
}
thread_local! { static CARD: RefCell<Card> = RefCell::default(); }
fn card<T>(f: impl FnOnce(&mut Card) -> T) -> T { CARD.with(|c| f(&mut c.borrow_mut())) }

#[allow(non_snake_case, non_camel_case_types)]
mod sys {
    use super::*;
    pub enum IoOpenFlags { RD_ONLY }
    pub enum IoWhence { End, Set }
    #[derive(Clone, Copy)]
    pub struct SceUid(pub i32);
    pub unsafe fn sceIoOpen(path: *const u8, _: IoOpenFlags, _: i32) -> SceUid {
        let name = CStr::from_ptr(path.cast()).to_str().unwrap();
        card(|c| {
            assert!(c.open.is_none(), "more than one open descriptor");
            if !c.files.contains_key(name) { return SceUid(-2); }
            c.open = Some(name.into());
            c.position = 0;
            SceUid(1)
        })
    }
    pub unsafe fn sceIoLseek(_: SceUid, offset: i64, whence: IoWhence) -> i64 {
        assert_eq!(offset, 0);
        card(|c| {
            if c.fault == Some("seek") { return -1; }
            c.position = match whence {
                IoWhence::End => c.files[c.open.as_ref().unwrap()].len(),
                IoWhence::Set => 0,
            };
            c.position as i64
        })
    }
    pub unsafe fn sceIoRead(_: SceUid, ptr: *mut c_void, len: u32) -> i32 {
        card(|c| {
            c.reads += 1;
            if c.fault == Some("read") { return -9; }
            if c.fault == Some("eof") { return 0; }
            let bytes = &c.files[c.open.as_ref().unwrap()][c.position..];
            let n = (len as usize).min(bytes.len()).min(c.max_read.unwrap_or(usize::MAX));
            std::ptr::copy_nonoverlapping(bytes.as_ptr(), ptr.cast(), n);
            c.position += n;
            n as i32
        })
    }
    pub unsafe fn sceIoClose(_: SceUid) -> i32 {
        card(|c| {
            assert!(c.open.take().is_some());
            if c.fault == Some("close") { -12 } else { 0 }
        })
    }
}

const FILES: [&str; 3] = ["bsp0.hpak", "shared.hpak", "props.hpak"];

fn install(root: Option<PathBuf>) {
    card(|c| {
        *c = Card::default();
        for code in ["beavercreek", "bloodgulch"] {
            for file in FILES {
                let name = format!("{code}/{file}");
                let data = if let Some(path) = &root {
                    std::fs::read(path.join(&name)).unwrap()
                } else {
                    let mut buf = vec![0; 8193];
                    let (magic, version) = match file {
                        "bsp0.hpak" => {
                            buf[28..32].copy_from_slice(&2048u32.to_le_bytes());
                            (pack_format::PACK_MAGIC, pack_format::PACK_VERSION)
                        }
                        "shared.hpak" => (pack_format::SHARED_MAGIC, pack_format::SHARED_VERSION),
                        _ => (pack_format::prop_pack::PROP_PACK_MAGIC, pack_format::prop_pack::PROP_PACK_VERSION),
                    };
                    buf[..4].copy_from_slice(&magic);
                    buf[4..8].copy_from_slice(&version.to_le_bytes());
                    buf[8..12].copy_from_slice(&1u32.to_le_bytes());
                    buf[12..16].copy_from_slice(&1024u32.to_le_bytes());
                    buf
                };
                c.files.insert(name, data);
            }
        }
    });
}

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
