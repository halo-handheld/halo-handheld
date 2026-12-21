//! Dynamic runtime path resolution relative to the launched `EBOOT.PBP` folder.
//!
//! Resolves assets, saves, configs, and logs relative to the directory captured from
//! PSP's `argv[0]` at `module_start` (with fallback to `ms0:/PSP/GAME/HALO/`).
//! This ensures full compatibility with:
//! - CategoryLite subfolders (`ms0:/PSP/GAME/CAT_*/HALO/EBOOT.PBP`)
//! - PSP Go internal storage (`ef0:/PSP/GAME/HALO/EBOOT.PBP`, `ef0:/PSP/GAME/CAT_*/HALO/EBOOT.PBP`)
//! - Renamed install folders (`ms0:/PSP/GAME/HaloCE/EBOOT.PBP`)
//! - Worker threads under ARK-4 CFW (which lack a kernel CWD and return `0x8002032C` for relative paths)

#[cfg(target_os = "psp")]
use psp::sys::{self, IoOpenFlags, SceUid};

pub const PATH_BUF_LEN: usize = 256;

const DEFAULT_APP_DIR: &[u8] = b"ms0:/PSP/GAME/HALO/";
const MAX_APP_DIR: usize = 191;

static mut APP_DIR_BUF: [u8; 192] = {
    let mut b = [0u8; 192];
    let mut i = 0;
    while i < DEFAULT_APP_DIR.len() {
        b[i] = DEFAULT_APP_DIR[i];
        i += 1;
    }
    b
};
static mut APP_DIR_LEN: usize = DEFAULT_APP_DIR.len();

/// Pure parser: given raw `argv[0]` bytes (optionally NUL-terminated), return the parent
/// directory prefix ending in `'/'` (or `'\\'`), requiring a PSP device prefix (`<dev>:/...`).
pub fn parse_app_dir(raw: &[u8]) -> Option<&[u8]> {
    let end = raw.iter().position(|&b| b == 0).unwrap_or(raw.len());
    let s = &raw[..end];
    if s.is_empty() {
        return None;
    }
    let last_sep = s.iter().rposition(|&b| b == b'/' || b == b'\\')?;
    let dir = &s[..=last_sep];
    // Require a valid PSP device prefix like `ms0:/`, `ef0:/`, `host0:/`, etc.
    let colon = dir.iter().position(|&b| b == b':')?;
    if colon == 0 || colon + 1 >= dir.len() {
        return None;
    }
    if dir[colon + 1] != b'/' && dir[colon + 1] != b'\\' {
        return None;
    }
    if dir.len() > MAX_APP_DIR {
        return None;
    }
    Some(dir)
}

/// Capture the launch directory from PSP `module_start(argc_bytes, argv)` and call `sceIoChdir`.
#[cfg(target_os = "psp")]
pub unsafe fn init_from_argv(argc_bytes: usize, argv: *const u8) {
    if argc_bytes > 0 && !argv.is_null() {
        let scan_len = argc_bytes.min(255);
        let raw = core::slice::from_raw_parts(argv, scan_len);
        if let Some(dir) = parse_app_dir(raw) {
            let dst = &mut *(&raw mut APP_DIR_BUF);
            let mut i = 0;
            while i < dir.len() {
                dst[i] = if dir[i] == b'\\' { b'/' } else { dir[i] };
                i += 1;
            }
            dst[dir.len()] = 0;
            APP_DIR_LEN = dir.len();
        }
    }
    // Also set the main thread's kernel CWD (needed under ARK-4 for any relative paths).
    let _ = sys::sceIoChdir((&raw const APP_DIR_BUF) as *const u8);
}

/// Return the resolved launch directory with trailing `'/'` (e.g. `"ms0:/PSP/GAME/CAT_FPS/HALO/"`).
pub fn app_dir() -> &'static str {
    unsafe {
        let len = APP_DIR_LEN;
        let slice = core::slice::from_raw_parts((&raw const APP_DIR_BUF) as *const u8, len);
        core::str::from_utf8(slice).unwrap_or("ms0:/PSP/GAME/HALO/")
    }
}

/// Build a NUL-terminated absolute path `<APP_DIR><parts...>\0` into `out`.
/// If the first part already begins with a PSP device prefix (`ms0:`, `ef0:`, `flash0:`, `host0:`),
/// it is copied verbatim without prepending `APP_DIR`.
pub fn app_path_parts<'a>(parts: &[&str], out: &'a mut [u8]) -> &'a [u8] {
    if out.is_empty() {
        return &out[..0];
    }
    let cap = out.len() - 1;
    let mut wi = 0usize;

    let has_device = parts
        .first()
        .map(|p| {
            let b = p.as_bytes();
            b.iter()
                .position(|&c| c == b':')
                .map(|idx| idx > 0 && idx + 1 < b.len() && b[idx + 1] == b'/')
                .unwrap_or(false)
        })
        .unwrap_or(false);

    if !has_device {
        let base = app_dir().as_bytes();
        let n = base.len().min(cap);
        out[..n].copy_from_slice(&base[..n]);
        wi = n;
    }

    for part in parts {
        let bytes = part.as_bytes();
        // Strip any trailing NULs passed by legacy byte literals
        let end = bytes.iter().position(|&b| b == 0).unwrap_or(bytes.len());
        let n = end.min(cap.saturating_sub(wi));
        out[wi..wi + n].copy_from_slice(&bytes[..n]);
        wi += n;
    }
    out[wi] = 0;
    &out[..wi + 1]
}

/// Build a NUL-terminated absolute path `<APP_DIR><rel>\0` into `out`.
pub fn app_path<'a>(rel: &str, out: &'a mut [u8]) -> &'a [u8] {
    app_path_parts(&[rel], out)
}

/// Resolve a NUL-terminated byte path (relative or already prefixed with a device like `ms0:/`)
/// into a NUL-terminated absolute path `<APP_DIR><rel>\0`.
pub fn resolve_z<'a>(raw_z: &[u8], out: &'a mut [u8]) -> &'a [u8] {
    let end = raw_z.iter().position(|&b| b == 0).unwrap_or(raw_z.len());
    let s = core::str::from_utf8(&raw_z[..end]).unwrap_or("");
    app_path(s, out)
}

/// Build a non-NUL-terminated absolute path `&str` (`<APP_DIR><parts...>`) into `out`.
pub fn app_dir_str<'a>(parts: &[&str], out: &'a mut [u8]) -> &'a str {
    let z = app_path_parts(parts, out);
    let len = z.len().saturating_sub(1);
    core::str::from_utf8(&z[..len]).unwrap_or("")
}

#[cfg(target_os = "psp")]
pub unsafe fn open_app_file(rel: &str, flags: IoOpenFlags, mode: i32) -> SceUid {
    let mut buf = [0u8; PATH_BUF_LEN];
    let path = app_path(rel, &mut buf);
    sys::sceIoOpen(path.as_ptr(), flags, mode)
}

#[cfg(target_os = "psp")]
pub unsafe fn mkdir_app(rel: &str, mode: i32) -> i32 {
    let mut buf = [0u8; PATH_BUF_LEN];
    let path = app_path(rel, &mut buf);
    sys::sceIoMkdir(path.as_ptr(), mode)
}

#[cfg(target_os = "psp")]
pub unsafe fn app_file_exists(rel: &str) -> bool {
    let fd = open_app_file(rel, IoOpenFlags::RD_ONLY, 0);
    if fd.0 >= 0 {
        sys::sceIoClose(fd);
        true
    } else {
        false
    }
}
