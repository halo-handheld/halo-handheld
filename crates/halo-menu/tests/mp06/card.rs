use std::{cell::RefCell, collections::HashMap, ffi::{c_void, CStr}, path::PathBuf};

pub(super) fn build_mission_path<'a>(code: &str, file: &str, out: &'a mut [u8]) -> &'a [u8] {
    let path = format!("{code}/{file}\0");
    out[..path.len()].copy_from_slice(path.as_bytes());
    &out[..path.len()]
}

#[derive(Default)]
pub(super) struct Card {
    pub(super) files: HashMap<String, Vec<u8>>,
    pub(super) open: Option<String>,
    position: usize,
    pub(super) reads: usize,
    pub(super) max_read: Option<usize>,
    pub(super) fault: Option<&'static str>,
}
thread_local! { static CARD: RefCell<Card> = RefCell::default(); }
pub(super) fn card<T>(f: impl FnOnce(&mut Card) -> T) -> T { CARD.with(|c| f(&mut c.borrow_mut())) }

#[allow(non_snake_case, non_camel_case_types)]
pub(super) mod sys {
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

pub(super) const FILES: [&str; 3] = ["bsp0.hpak", "shared.hpak", "props.hpak"];

pub(super) fn install(root: Option<PathBuf>) {
    card(|c| {
        *c = Card::default();
        for code in ["beavercreek", "bloodgulch", "hangemhigh", "chillout", "wizard", "damnation", "sidewinder", "ff_halo", "ff_spark"] {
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
                    if file == "bsp0.hpak" {
                        use pack_format::{campaign::{mission_by_code, SlayerStart}, slayer};
                        let id = mission_by_code(code).unwrap().id;
                        let rows = [-4., 4.].map(|x| SlayerStart { position: [x, 0., 0.], facing: 0. });
                        let tail = slayer::encode(id, &buf, &rows).unwrap();
                        buf.extend_from_slice(&tail);
                    }
                    buf
                };
                c.files.insert(name, data);
            }
        }
    });
}
