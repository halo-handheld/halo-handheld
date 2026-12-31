//! Zero-Python, zero-external-dependency local web Setup Wizard (`halo-cook --wizard`).
//!
//! Designed for non-technical players:
//! - Double-click `Setup Halo Handheld` -> opens in the default browser (no Python, WSL, Git, or Rust).
//! - Reads original Xbox `.iso` / `.xiso` images directly via `crate::xiso` (no `extract-xiso` needed).
//! - Remembers the player's Xbox path across updates.
//! - Auto-detects plugged-in PSP USB drives.
//! - Save-safe updater: overwrites ONLY `EBOOT.PBP`, `ERROR_CODES.txt`, and `packs/` —
//!   never touches `profile.bin`, `stats.bin`, `controls.bin`, `server.txt`, or checkpoints.
//!
//! Security: binds strictly to `127.0.0.1` with a random per-launch `X-Halo-Token`.

use crate::xiso::{IsoEntry, XisoReader};
use std::collections::HashMap;
use std::env;
use std::fs::{self, File};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{SystemTime, UNIX_EPOCH};

const XBOX_MAP_VERSION: u32 = 5;
const MP_MAPS: &[&str] = &[
    "beavercreek",
    "bloodgulch",
    "hangemhigh",
    "chillout",
    "wizard",
    "damnation",
    "sidewinder",
];
/// `a30.map` is included in MP mode because Blood Gulch extracts the retail Xbox Banshee from it.
const REQUIRED_MAPS_MP: &[&str] = &[
    "ui",
    "a30",
    "beavercreek",
    "bloodgulch",
    "hangemhigh",
    "chillout",
    "wizard",
    "damnation",
    "sidewinder",
];
const USER_SAVE_MARKERS: &[&str] = &["profile.bin", "stats.bin", "controls.bin", "server.txt"];

#[derive(Clone, Debug)]
struct WizardConfig {
    last_maps: String,
    last_out: String,
    last_target_mode: String, // "psp" | "folder"
}

impl Default for WizardConfig {
    fn default() -> Self {
        Self {
            last_maps: String::new(),
            last_out: default_out_dir().to_string_lossy().into_owned(),
            last_target_mode: String::new(),
        }
    }
}

fn config_path() -> PathBuf {
    #[cfg(target_os = "macos")]
    {
        if let Ok(home) = env::var("HOME") {
            return PathBuf::from(home)
                .join("Library")
                .join("Application Support")
                .join("HaloHandheld")
                .join("wizard.cfg");
        }
    }
    #[cfg(target_os = "windows")]
    {
        if let Ok(appdata) = env::var("APPDATA") {
            return PathBuf::from(appdata).join("HaloHandheld").join("wizard.cfg");
        }
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        if let Ok(xdg) = env::var("XDG_CONFIG_HOME") {
            if !xdg.is_empty() {
                return PathBuf::from(xdg).join("halo-handheld").join("wizard.cfg");
            }
        }
        if let Ok(home) = env::var("HOME") {
            return PathBuf::from(home)
                .join(".config")
                .join("halo-handheld")
                .join("wizard.cfg");
        }
    }
    exe_base_dir().join("wizard.cfg")
}

fn load_config() -> WizardConfig {
    let mut cfg = WizardConfig::default();
    let Ok(text) = fs::read_to_string(config_path()) else {
        return cfg;
    };
    for line in text.lines() {
        let Some((k, v)) = line.split_once('=') else {
            continue;
        };
        let val = v.trim();
        match k.trim() {
            "last_maps" => cfg.last_maps = val.to_string(),
            "last_out" if !val.is_empty() => cfg.last_out = val.to_string(),
            "last_target_mode" => cfg.last_target_mode = val.to_string(),
            _ => {}
        }
    }
    cfg
}

fn save_config(cfg: &WizardConfig) {
    let path = config_path();
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    let body = format!(
        "last_maps={}\nlast_out={}\nlast_target_mode={}\n",
        cfg.last_maps, cfg.last_out, cfg.last_target_mode
    );
    let _ = fs::write(path, body);
}

fn exe_base_dir() -> PathBuf {
    env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|d| d.to_path_buf()))
        .unwrap_or_else(|| env::current_dir().unwrap_or_else(|_| PathBuf::from(".")))
}

fn default_out_dir() -> PathBuf {
    let base = exe_base_dir();
    if base.join("EBOOT.PBP").is_file() || base.join("README-SETUP.txt").is_file() {
        return base.join("dist").join("HALO");
    }
    if base.file_name().map(|n| n == "release").unwrap_or(false) {
        if let Some(repo) = base.parent().and_then(|p| p.parent()) {
            if repo.join("Cargo.toml").is_file() {
                return repo.join("dist").join("HALO");
            }
        }
    }
    env::current_dir()
        .unwrap_or(base)
        .join("dist")
        .join("HALO")
}

fn find_bundled_eboot() -> Option<PathBuf> {
    let base = exe_base_dir();
    let mut candidates = vec![
        base.join("EBOOT.PBP"),
        base.join("dist").join("EBOOT.PBP"),
    ];
    if let Some(parent) = base.parent() {
        candidates.push(parent.join("EBOOT.PBP"));
        candidates.push(parent.join("mipsel-sony-psp").join("release").join("EBOOT.PBP"));
        if let Some(grandparent) = parent.parent() {
            candidates.push(grandparent.join("EBOOT.PBP"));
            candidates.push(grandparent.join("dist").join("EBOOT.PBP"));
            candidates.push(grandparent.join("target").join("mipsel-sony-psp").join("release").join("EBOOT.PBP"));
        }
    }
    if let Ok(cwd) = env::current_dir() {
        candidates.push(cwd.join("EBOOT.PBP"));
        candidates.push(cwd.join("dist").join("EBOOT.PBP"));
        candidates.push(cwd.join("target").join("mipsel-sony-psp").join("release").join("EBOOT.PBP"));
    }
    candidates.into_iter().find(|p| p.is_file())
}

fn find_bundled_error_codes() -> Option<PathBuf> {
    let base = exe_base_dir();
    let mut candidates = vec![
        base.join("ERROR_CODES.txt"),
        base.join("docs").join("ERROR_CODES.txt"),
    ];
    if let Some(repo) = base.parent().and_then(|p| p.parent()) {
        candidates.push(repo.join("docs").join("ERROR_CODES.txt"));
        candidates.push(repo.join("ERROR_CODES.txt"));
    }
    if let Ok(cwd) = env::current_dir() {
        candidates.push(cwd.join("ERROR_CODES.txt"));
        candidates.push(cwd.join("docs").join("ERROR_CODES.txt"));
    }
    candidates.into_iter().find(|p| p.is_file())
}

#[derive(Clone, Debug)]
struct InstallTarget {
    id: String,
    kind: &'static str, // "psp"
    label: String,
    halo_dir: PathBuf,
    has_existing: bool,
    has_saves: bool,
}

fn check_existing(halo_dir: &Path) -> (bool, bool) {
    let has_existing = halo_dir.join("EBOOT.PBP").is_file();
    let has_saves = USER_SAVE_MARKERS.iter().any(|f| halo_dir.join(f).is_file());
    (has_existing, has_saves)
}

fn detect_install_targets() -> Vec<InstallTarget> {
    let mut targets = Vec::new();
    let mut seen = Vec::<PathBuf>::new();
    let mut push_target = |id: String, kind: &'static str, label: String, game_dir: PathBuf| {
        if !game_dir.is_dir() {
            return;
        }
        let halo_dir = game_dir.join("HALO");
        if seen.iter().any(|p| p == &halo_dir) {
            return;
        }
        let (has_existing, has_saves) = check_existing(&halo_dir);
        seen.push(halo_dir.clone());
        targets.push(InstallTarget {
            id,
            kind,
            label,
            halo_dir,
            has_existing,
            has_saves,
        });
    };

    #[cfg(target_os = "macos")]
    {
        if let Ok(entries) = fs::read_dir("/Volumes") {
            for e in entries.flatten() {
                let vol = e.path();
                if !vol.is_dir() {
                    continue;
                }
                let name = e.file_name().to_string_lossy().into_owned();
                let game = vol.join("PSP").join("GAME");
                if game.is_dir() {
                    push_target(
                        format!("psp-{}", name),
                        "psp",
                        format!("PSP via USB ({})", name),
                        game,
                    );
                }
            }
        }
    }

    #[cfg(target_os = "windows")]
    {
        for letter in b'D'..=b'Z' {
            let root = PathBuf::from(format!("{}:\\", letter as char));
            let game = root.join("PSP").join("GAME");
            if game.is_dir() {
                push_target(
                    format!("psp-{}", letter as char),
                    "psp",
                    format!("PSP via USB ({}:)", letter as char),
                    game,
                );
            }
        }
    }

    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        let user = env::var("USER").unwrap_or_default();
        let mut roots = vec![PathBuf::from("/mnt")];
        if !user.is_empty() {
            roots.push(PathBuf::from("/media").join(&user));
            roots.push(PathBuf::from("/run/media").join(&user));
        }
        for r in roots {
            if let Ok(entries) = fs::read_dir(&r) {
                for e in entries.flatten() {
                    let vol = e.path();
                    let name = e.file_name().to_string_lossy().into_owned();
                    let game = vol.join("PSP").join("GAME");
                    if game.is_dir() {
                        push_target(
                            format!("psp-{}", name),
                            "psp",
                            format!("PSP via USB ({})", name),
                            game,
                        );
                    }
                }
            }
        }
    }

    targets
}

#[derive(Clone, Debug)]
struct MapChip {
    name: String,
    ok: bool,
    message: String,
}

#[derive(Clone, Debug)]
enum MapSource {
    Folder {
        files: HashMap<String, PathBuf>,
    },
    Iso {
        iso_path: PathBuf,
        entries: HashMap<String, IsoEntry>,
    },
}

#[derive(Clone, Debug)]
struct VerifyResult {
    ok: bool,
    error: String,
    resolved: String,
    is_iso: bool,
    items: Vec<MapChip>,
    source: Option<MapSource>,
}

fn clean_user_path(raw: &str) -> PathBuf {
    let mut s = raw.trim();
    if (s.starts_with('"') && s.ends_with('"')) || (s.starts_with('\'') && s.ends_with('\'')) {
        if s.len() >= 2 {
            s = &s[1..s.len() - 1];
        }
    }
    let unescaped = s.replace("\\ ", " ");
    if let Some(rest) = unescaped.strip_prefix("~/") {
        if let Ok(home) = env::var("HOME").or_else(|_| env::var("USERPROFILE")) {
            return PathBuf::from(home).join(rest);
        }
    }
    PathBuf::from(unescaped)
}

fn check_disk_map_header(path: &Path) -> Result<(), String> {
    let mut f = File::open(path).map_err(|e| format!("could not read ({})", e))?;
    let mut hdr = [0u8; 2048];
    let n = f.read(&mut hdr).map_err(|e| format!("read error ({})", e))?;
    if n < 2048 {
        return Err("file is too small to be a Halo map".to_string());
    }
    if &hdr[0..4] != b"daeh" {
        return Err("not a Halo map file".to_string());
    }
    let ver = u32::from_le_bytes([hdr[4], hdr[5], hdr[6], hdr[7]]);
    if ver != XBOX_MAP_VERSION {
        return Err(version_mismatch_msg(ver));
    }
    Ok(())
}

fn version_mismatch_msg(ver: u32) -> String {
    if ver == 7 {
        "PC/Gearbox map (v7) — need original Xbox (v5)".to_string()
    } else {
        format!("wrong map version ({}) — need Xbox v5", ver)
    }
}

fn is_iso_file(path: &Path) -> bool {
    path.is_file()
        && path
            .extension()
            .and_then(|e| e.to_str())
            .map(|e| {
                let l = e.to_ascii_lowercase();
                l == "iso" || l == "xiso"
            })
            .unwrap_or(false)
}

fn find_map_in_dir(dir: &Path, stem: &str) -> Option<PathBuf> {
    let exact = dir.join(format!("{}.map", stem));
    if exact.is_file() {
        return Some(exact);
    }
    let target = format!("{}.map", stem).to_ascii_lowercase();
    let entries = fs::read_dir(dir).ok()?;
    for e in entries.flatten() {
        let p = e.path();
        if p.is_file()
            && p.file_name()
                .map(|n| n.to_string_lossy().to_ascii_lowercase() == target)
                .unwrap_or(false)
        {
            return Some(p);
        }
    }
    None
}

fn resolve_source_dir(folder: &Path) -> (PathBuf, Option<PathBuf>) {
    let Ok(entries) = fs::read_dir(folder) else {
        return (folder.to_path_buf(), None);
    };
    let mut has_maps = false;
    let mut maps_sub: Option<PathBuf> = None;
    let mut first_iso: Option<PathBuf> = None;
    for e in entries.flatten() {
        let p = e.path();
        if p.is_file() {
            let ext = p
                .extension()
                .and_then(|s| s.to_str())
                .map(|s| s.to_ascii_lowercase())
                .unwrap_or_default();
            if ext == "map" {
                has_maps = true;
            } else if (ext == "iso" || ext == "xiso") && first_iso.is_none() {
                first_iso = Some(p);
            }
        } else if p.is_dir()
            && p.file_name()
                .map(|n| n.to_string_lossy().eq_ignore_ascii_case("maps"))
                .unwrap_or(false)
        {
            maps_sub = Some(p);
        }
    }
    if has_maps {
        return (folder.to_path_buf(), None);
    }
    if let Some(sub) = maps_sub {
        return (sub, None);
    }
    (folder.to_path_buf(), first_iso)
}

fn verify_source(raw: &str) -> VerifyResult {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return VerifyResult {
            ok: false,
            error: "Choose your Xbox Halo CE folder or .iso file first.".to_string(),
            resolved: String::new(),
            is_iso: false,
            items: Vec::new(),
            source: None,
        };
    }
    let picked = clean_user_path(trimmed);
    if !picked.exists() {
        return VerifyResult {
            ok: false,
            error: format!("Path not found: {}", picked.display()),
            resolved: String::new(),
            is_iso: false,
            items: Vec::new(),
            source: None,
        };
    }

    let iso_opt = if is_iso_file(&picked) {
        Some(picked.clone())
    } else if picked.is_dir() {
        resolve_source_dir(&picked).1
    } else {
        None
    };

    if let Some(iso_path) = iso_opt {
        let mut reader = match XisoReader::open(&iso_path) {
            Ok(r) => r,
            Err(e) => {
                return VerifyResult {
                    ok: false,
                    error: e,
                    resolved: iso_path.to_string_lossy().into_owned(),
                    is_iso: true,
                    items: Vec::new(),
                    source: None,
                };
            }
        };
        let all_maps = match reader.list_maps() {
            Ok(m) => m,
            Err(e) => {
                return VerifyResult {
                    ok: false,
                    error: format!("Could not read ISO contents: {}", e),
                    resolved: iso_path.to_string_lossy().into_owned(),
                    is_iso: true,
                    items: Vec::new(),
                    source: None,
                };
            }
        };
        let mut by_stem: HashMap<String, IsoEntry> = HashMap::new();
        for e in all_maps {
            if let Some(stem) = e.map_stem() {
                // Prefer maps inside a `maps/` folder if duplicates exist.
                let better = by_stem
                    .get(&stem)
                    .map(|old| {
                        !old.path.to_ascii_lowercase().contains("maps/")
                            && e.path.to_ascii_lowercase().contains("maps/")
                    })
                    .unwrap_or(true);
                if better {
                    by_stem.insert(stem, e);
                }
            }
        }
        let mut items = Vec::new();
        let mut chosen = HashMap::new();
        let mut all_ok = true;
        for &stem in REQUIRED_MAPS_MP {
            let Some(entry) = by_stem.get(stem).cloned() else {
                items.push(MapChip {
                    name: format!("{}.map", stem),
                    ok: false,
                    message: "Missing in ISO".to_string(),
                });
                all_ok = false;
                continue;
            };
            match reader.read_map_version(&entry) {
                Ok(XBOX_MAP_VERSION) => {
                    items.push(MapChip {
                        name: entry.name.clone(),
                        ok: true,
                        message: "Valid Xbox v5 (in ISO)".to_string(),
                    });
                    chosen.insert(stem.to_string(), entry);
                }
                Ok(ver) => {
                    items.push(MapChip {
                        name: entry.name.clone(),
                        ok: false,
                        message: version_mismatch_msg(ver),
                    });
                    all_ok = false;
                }
                Err(e) => {
                    items.push(MapChip {
                        name: entry.name.clone(),
                        ok: false,
                        message: e,
                    });
                    all_ok = false;
                }
            }
        }
        return VerifyResult {
            ok: all_ok,
            error: String::new(),
            resolved: iso_path.to_string_lossy().into_owned(),
            is_iso: true,
            items,
            source: all_ok.then_some(MapSource::Iso {
                iso_path,
                entries: chosen,
            }),
        };
    }

    if !picked.is_dir() {
        return VerifyResult {
            ok: false,
            error: "Please pick your Halo.iso file or extracted maps/ folder.".to_string(),
            resolved: String::new(),
            is_iso: false,
            items: Vec::new(),
            source: None,
        };
    }

    let (maps_dir, _) = resolve_source_dir(&picked);
    let mut items = Vec::new();
    let mut files = HashMap::new();
    let mut all_ok = true;
    for &stem in REQUIRED_MAPS_MP {
        let Some(found) = find_map_in_dir(&maps_dir, stem) else {
            items.push(MapChip {
                name: format!("{}.map", stem),
                ok: false,
                message: "Missing".to_string(),
            });
            all_ok = false;
            continue;
        };
        match check_disk_map_header(&found) {
            Ok(()) => {
                items.push(MapChip {
                    name: found
                        .file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or_else(|| format!("{}.map", stem)),
                    ok: true,
                    message: "Valid Xbox v5".to_string(),
                });
                files.insert(stem.to_string(), found);
            }
            Err(e) => {
                items.push(MapChip {
                    name: found
                        .file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or_else(|| format!("{}.map", stem)),
                    ok: false,
                    message: e,
                });
                all_ok = false;
            }
        }
    }
    VerifyResult {
        ok: all_ok,
        error: String::new(),
        resolved: maps_dir.to_string_lossy().into_owned(),
        is_iso: false,
        items,
        source: all_ok.then_some(MapSource::Folder { files }),
    }
}

/// Copy `src_dir` into `dst_dir` overwriting matching files while NEVER deleting unrelated files.
fn copy_dir_merge(src: &Path, dst: &Path) -> Result<(), String> {
    fs::create_dir_all(dst)
        .map_err(|e| format!("Could not create {}: {}", dst.display(), e))?;
    let entries =
        fs::read_dir(src).map_err(|e| format!("Could not read {}: {}", src.display(), e))?;
    for entry in entries {
        let entry = entry.map_err(|e| format!("Directory read error: {}", e))?;
        let sp = entry.path();
        let dp = dst.join(entry.file_name());
        if sp.is_dir() {
            copy_dir_merge(&sp, &dp)?;
        } else {
            fs::copy(&sp, &dp)
                .map_err(|e| format!("Failed to copy {} -> {}: {}", sp.display(), dp.display(), e))?;
        }
    }
    Ok(())
}

/// Save-safe install/update into a PSP `PSP/GAME/HALO` folder:
/// ONLY overwrites `EBOOT.PBP`, `ERROR_CODES.txt`, and `packs/`.
/// Guarantees `profile.bin`, `stats.bin`, `controls.bin`, `server.txt`, `master.txt`,
/// checkpoints, and any other user files stay 100% untouched.
pub fn save_safe_install(src_halo_dir: &Path, dst_halo_dir: &Path) -> Result<bool, String> {
    let had_saves = check_existing(dst_halo_dir).1;
    fs::create_dir_all(dst_halo_dir)
        .map_err(|e| format!("Could not create {}: {}", dst_halo_dir.display(), e))?;

    let src_eboot = src_halo_dir.join("EBOOT.PBP");
    if src_eboot.is_file() {
        fs::copy(&src_eboot, dst_halo_dir.join("EBOOT.PBP"))
            .map_err(|e| format!("Failed to copy EBOOT.PBP: {}", e))?;
    }
    let src_err = src_halo_dir.join("ERROR_CODES.txt");
    if src_err.is_file() {
        fs::copy(&src_err, dst_halo_dir.join("ERROR_CODES.txt"))
            .map_err(|e| format!("Failed to copy ERROR_CODES.txt: {}", e))?;
    }
    let src_packs = src_halo_dir.join("packs");
    if src_packs.is_dir() {
        copy_dir_merge(&src_packs, &dst_halo_dir.join("packs"))?;
    }
    Ok(had_saves)
}

fn dir_size_mb(path: &Path) -> f64 {
    fn walk(p: &Path, sum: &mut u64) {
        let Ok(entries) = fs::read_dir(p) else {
            return;
        };
        for e in entries.flatten() {
            let child = e.path();
            if child.is_dir() {
                walk(&child, sum);
            } else if let Ok(m) = child.metadata() {
                *sum = sum.saturating_add(m.len());
            }
        }
    }
    let mut total = 0u64;
    walk(path, &mut total);
    (total as f64) / (1024.0 * 1024.0)
}

#[derive(Default)]
struct BuildState {
    running: bool,
    result: String, // "idle" | "running" | "ok" | "error" | "cancelled"
    status: String,
    step: usize,
    total_steps: usize,
    logs: Vec<String>,
    cancelled: bool,
    active_child: Option<Child>,
    last_out_dir: String,
}

impl BuildState {
    fn new() -> Self {
        Self {
            running: false,
            result: "idle".to_string(),
            status: "Ready.".to_string(),
            step: 0,
            total_steps: 0,
            logs: Vec::new(),
            cancelled: false,
            active_child: None,
            last_out_dir: default_out_dir().to_string_lossy().into_owned(),
        }
    }

    fn reset(&mut self, out_dir: String, total_steps: usize) {
        self.running = true;
        self.result = "running".to_string();
        self.status = "Starting...".to_string();
        self.step = 0;
        self.total_steps = total_steps;
        self.logs.clear();
        self.cancelled = false;
        self.active_child = None;
        self.last_out_dir = out_dir;
    }

    fn log(&mut self, line: String) {
        self.logs.push(line);
        if self.logs.len() > 2500 {
            let drain = self.logs.len() - 1800;
            self.logs.drain(0..drain);
        }
    }

    fn finish(&mut self, result: &str, message: String) {
        self.running = false;
        self.result = result.to_string();
        self.status = message.clone();
        if result == "ok" {
            self.step = self.total_steps;
        }
        self.active_child = None;
        self.log(format!("\n[{}] {}", result.to_ascii_uppercase(), message));
    }
}

fn run_self_cook(state: &Arc<Mutex<BuildState>>, args: &[String]) -> Result<(), String> {
    let exe = env::current_exe().map_err(|e| format!("current_exe failed: {}", e))?;
    if state.lock().unwrap().cancelled {
        return Err("Cancelled by user.".to_string());
    }
    {
        let mut st = state.lock().unwrap();
        st.log(format!("  > halo-cook {}", args.join(" ")));
    }
    let mut child = Command::new(&exe)
        .args(args)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("Failed to run halo-cook: {}", e))?;

    let stdout = child.stdout.take();
    let stderr = child.stderr.take();
    {
        let mut st = state.lock().unwrap();
        st.active_child = Some(child);
    }

    let st_err = Arc::clone(state);
    let err_thread = stderr.map(|se| {
        thread::spawn(move || {
            for line in BufReader::new(se).lines().map_while(Result::ok) {
                st_err.lock().unwrap().log(line);
            }
        })
    });
    if let Some(so) = stdout {
        for line in BufReader::new(so).lines().map_while(Result::ok) {
            state.lock().unwrap().log(line);
        }
    }
    if let Some(t) = err_thread {
        let _ = t.join();
    }

    let status = {
        let mut st = state.lock().unwrap();
        let Some(mut c) = st.active_child.take() else {
            return Err("Cancelled by user.".to_string());
        };
        drop(st);
        c.wait().map_err(|e| format!("wait failed: {}", e))?
    };
    if state.lock().unwrap().cancelled {
        return Err("Cancelled by user.".to_string());
    }
    if !status.success() {
        return Err(format!("halo-cook failed ({}) on {}", status, args.join(" ")));
    }
    Ok(())
}

fn build_worker(
    state: Arc<Mutex<BuildState>>,
    source: MapSource,
    out_dir: PathBuf,
    install_target: Option<PathBuf>,
    install_label: String,
    custom_eboot: Option<PathBuf>,
    packs_only: bool,
) {
    let mut temp_iso_dir: Option<PathBuf> = None;
    let res: Result<String, String> = (|| {
        let mut step_idx = 0usize;
        let advance = |st: &Arc<Mutex<BuildState>>, idx: &mut usize, msg: String| {
            *idx += 1;
            let mut guard = st.lock().unwrap();
            guard.step = *idx;
            guard.status = msg.clone();
            guard.log(format!("\n=== {} ===", msg));
        };

        // 1. Resolve map files (extract only needed .map files directly from .iso if given).
        let map_files: HashMap<String, PathBuf> = match source {
            MapSource::Folder { files, .. } => files,
            MapSource::Iso { iso_path, entries } => {
                advance(
                    &state,
                    &mut step_idx,
                    format!("Reading maps directly from {}...", iso_path.file_name().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default()),
                );
                let tmp = env::temp_dir().join(format!("halo-handheld-iso-{}", std::process::id()));
                let _ = fs::remove_dir_all(&tmp);
                fs::create_dir_all(&tmp).map_err(|e| format!("Could not create temp dir: {}", e))?;
                temp_iso_dir = Some(tmp.clone());

                let mut reader = XisoReader::open(&iso_path)?;
                let mut extracted = HashMap::new();
                for &stem in REQUIRED_MAPS_MP {
                    if state.lock().unwrap().cancelled {
                        return Err("Cancelled by user.".to_string());
                    }
                    let entry = entries
                        .get(stem)
                        .ok_or_else(|| format!("Missing {}.map inside ISO", stem))?;
                    let dest = tmp.join(format!("{}.map", stem));
                    state.lock().unwrap().log(format!(
                        "  Extracting {} ({:.1} MB)...",
                        entry.name,
                        entry.size as f64 / (1024.0 * 1024.0)
                    ));
                    reader.extract_file(entry, &dest)?;
                    extracted.insert(stem.to_string(), dest);
                }
                // Also extract optional Flood Firefight source maps (`c10.map` + sibling `c20.map` for Flood Carrier) if present in ISO.
                for &stem in &["c10", "c20"] {
                    if state.lock().unwrap().cancelled {
                        return Err("Cancelled by user.".to_string());
                    }
                    if let Some(entry) = entries.get(stem) {
                        let dest = tmp.join(format!("{}.map", stem));
                        state.lock().unwrap().log(format!(
                            "  Extracting {} ({:.1} MB)...",
                            entry.name,
                            entry.size as f64 / (1024.0 * 1024.0)
                        ));
                        reader.extract_file(entry, &dest)?;
                        extracted.insert(stem.to_string(), dest);
                    }
                }
                extracted
            }
        };

        // Ensure sibling `ui.map` / `a30.map` checks work seamlessly even if user maps had mixed case.
        let packs_dir = out_dir.join("packs");
        let ui_out = packs_dir.join("ui");
        fs::create_dir_all(&ui_out).map_err(|e| format!("Could not create packs/ui: {}", e))?;

        let s = |k: &str| -> Result<String, String> {
            map_files
                .get(k)
                .map(|p| p.to_string_lossy().into_owned())
                .ok_or_else(|| format!("Missing {}.map", k))
        };

        // 2. Cook UI + HUD + FP weapons
        advance(&state, &mut step_idx, "Converting menu UI & audio...".to_string());
        run_self_cook(&state, &[s("ui")?, "--out".into(), ui_out.to_string_lossy().into_owned()])?;

        advance(&state, &mut step_idx, "Converting visor HUD...".to_string());
        run_self_cook(&state, &[s("bloodgulch")?, "--hud".into(), "--out".into(), ui_out.to_string_lossy().into_owned()])?;

        advance(&state, &mut step_idx, "Converting first-person weapons...".to_string());
        run_self_cook(&state, &[s("bloodgulch")?, "--fp".into(), "--out".into(), ui_out.to_string_lossy().into_owned()])?;

        // 3. Cook all 6 multiplayer maps
        for &m in MP_MAPS {
            let m_out = packs_dir.join(m);
            fs::create_dir_all(&m_out)
                .map_err(|e| format!("Could not create {}: {}", m_out.display(), e))?;
            advance(&state, &mut step_idx, format!("Converting map: {}...", m));
            run_self_cook(&state, &[s(m)?, "--out".into(), m_out.to_string_lossy().into_owned()])?;
            run_self_cook(&state, &[s(m)?, "--props".into(), "--out".into(), m_out.to_string_lossy().into_owned()])?;
        }

        // 3b. Auto-cook standalone sliced Firefight arena (`packs/ff_halo/`) whenever `a30.map` is present
        if let Ok(a30_src) = s("a30") {
            let ff_out = packs_dir.join("ff_halo");
            fs::create_dir_all(&ff_out)
                .map_err(|e| format!("Could not create {}: {}", ff_out.display(), e))?;
            advance(&state, &mut step_idx, "Building Firefight arena (ff_halo)...".to_string());
            run_self_cook(
                &state,
                &[
                    a30_src,
                    "--firefight-halo".into(),
                    "--out".into(),
                    ff_out.to_string_lossy().into_owned(),
                ],
            )?;
        }

        // 3c. Auto-cook standalone sliced Flood Firefight arena (`packs/ff_spark/`) whenever `c10.map` is present
        if let Ok(c10_src) = s("c10") {
            let ff_out = packs_dir.join("ff_spark");
            fs::create_dir_all(&ff_out)
                .map_err(|e| format!("Could not create {}: {}", ff_out.display(), e))?;
            advance(&state, &mut step_idx, "Building Flood Firefight arena (ff_spark)...".to_string());
            run_self_cook(
                &state,
                &[
                    c10_src,
                    "--firefight-spark".into(),
                    "--out".into(),
                    ff_out.to_string_lossy().into_owned(),
                ],
            )?;
        }

        // 4. Copy EBOOT.PBP + ERROR_CODES.txt
        if !packs_only {
            advance(&state, &mut step_idx, "Packaging EBOOT.PBP...".to_string());
            let eboot_src = custom_eboot
                .or_else(find_bundled_eboot)
                .ok_or_else(|| "Prebuilt EBOOT.PBP not found next to halo-cook. Place EBOOT.PBP in the same folder and try again.".to_string())?;
            fs::create_dir_all(&out_dir)
                .map_err(|e| format!("Could not create {}: {}", out_dir.display(), e))?;
            fs::copy(&eboot_src, out_dir.join("EBOOT.PBP"))
                .map_err(|e| format!("Failed to copy EBOOT.PBP: {}", e))?;
            state.lock().unwrap().log(format!("  Copied EBOOT.PBP from {}", eboot_src.display()));
            if let Some(err_src) = find_bundled_error_codes() {
                let _ = fs::copy(&err_src, out_dir.join("ERROR_CODES.txt"));
                state.lock().unwrap().log("  Copied ERROR_CODES.txt".to_string());
            }
        }

        let size_mb = dir_size_mb(&out_dir);

        // 5. Optional save-safe direct install/update to PSP
        if let Some(dst_halo) = install_target {
            advance(
                &state,
                &mut step_idx,
                format!("Copying to {}...", install_label),
            );
            let had_saves = save_safe_install(&out_dir, &dst_halo)?;
            return Ok(if had_saves {
                "Done! PSP updated. Your saves stayed safe.".to_string()
            } else {
                "Done! Installed to PSP. Safe to unplug.".to_string()
            });
        }

        if packs_only {
            Ok(format!("Done! Packs saved to {} ({:.0} MB).", packs_dir.display(), size_mb))
        } else {
            Ok(format!("Done! Copy {} to PSP/GAME/HALO ({:.0} MB).", out_dir.display(), size_mb))
        }
    })();

    if let Some(tmp) = temp_iso_dir {
        let _ = fs::remove_dir_all(tmp);
    }

    let mut st = state.lock().unwrap();
    match res {
        Ok(msg) => st.finish("ok", msg),
        Err(msg) if st.cancelled => st.finish("cancelled", msg),
        Err(msg) => st.finish("error", msg),
    }
}

fn generate_token() -> String {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(0);
    let pid = std::process::id() as u64;
    let stack_hint = (&nanos as *const u64) as usize as u64;
    let mut a = nanos ^ pid.wrapping_mul(0x9e37_79b9_7f4a_7c15) ^ stack_hint;
    a = (a ^ (a >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    a = (a ^ (a >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    let b = (a ^ (a >> 31)).wrapping_mul(0xd6e8_feb8_6659_fd93);
    format!("{:016x}{:016x}", a ^ stack_hint, b ^ nanos.rotate_left(17))
}

fn json_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// Minimal flat JSON string/bool parser (handles our own UI POST bodies cleanly, zero deps).
fn parse_json_flat(body: &str) -> HashMap<String, String> {
    let mut map = HashMap::new();
    let bytes = body.as_bytes();
    let mut i = 0;
    let skip_ws = |idx: &mut usize| {
        while *idx < bytes.len() && bytes[*idx].is_ascii_whitespace() {
            *idx += 1;
        }
    };
    let read_str = |idx: &mut usize| -> Option<String> {
        if *idx >= bytes.len() || bytes[*idx] != b'"' {
            return None;
        }
        *idx += 1;
        let mut s = String::new();
        while *idx < bytes.len() {
            let b = bytes[*idx];
            *idx += 1;
            if b == b'"' {
                return Some(s);
            }
            if b == b'\\' && *idx < bytes.len() {
                let esc = bytes[*idx];
                *idx += 1;
                match esc {
                    b'"' => s.push('"'),
                    b'\\' => s.push('\\'),
                    b'/' => s.push('/'),
                    b'n' => s.push('\n'),
                    b'r' => s.push('\r'),
                    b't' => s.push('\t'),
                    b'u' if *idx + 4 <= bytes.len() => {
                        if let Ok(hex) = std::str::from_utf8(&bytes[*idx..*idx + 4]) {
                            if let Ok(code) = u32::from_str_radix(hex, 16) {
                                if let Some(ch) = char::from_u32(code) {
                                    s.push(ch);
                                }
                            }
                        }
                        *idx += 4;
                    }
                    other => s.push(other as char),
                }
            } else {
                // Preserve UTF-8 multi-byte sequences safely by collecting bytes.
                let start = *idx - 1;
                let char_len = if b < 0x80 {
                    1
                } else if b & 0xE0 == 0xC0 {
                    2
                } else if b & 0xF0 == 0xE0 {
                    3
                } else {
                    4
                };
                let end = (start + char_len).min(bytes.len());
                *idx = end;
                s.push_str(&String::from_utf8_lossy(&bytes[start..end]));
            }
        }
        None
    };

    skip_ws(&mut i);
    if i >= bytes.len() || bytes[i] != b'{' {
        return map;
    }
    i += 1;
    loop {
        skip_ws(&mut i);
        if i >= bytes.len() || bytes[i] == b'}' {
            break;
        }
        let Some(key) = read_str(&mut i) else {
            break;
        };
        skip_ws(&mut i);
        if i >= bytes.len() || bytes[i] != b':' {
            break;
        }
        i += 1;
        skip_ws(&mut i);
        if i >= bytes.len() {
            break;
        }
        let val = if bytes[i] == b'"' {
            read_str(&mut i).unwrap_or_default()
        } else {
            let start = i;
            while i < bytes.len() && bytes[i] != b',' && bytes[i] != b'}' {
                i += 1;
            }
            body[start..i].trim().to_string()
        };
        map.insert(key, val);
        skip_ws(&mut i);
        if i < bytes.len() && bytes[i] == b',' {
            i += 1;
        }
    }
    map
}

fn pick_native(is_iso: bool, prompt: &str) -> Result<String, bool> {
    let safe_prompt = prompt.replace('"', "'");
    #[cfg(target_os = "macos")]
    {
        let script = if is_iso {
            format!(
                "POSIX path of (choose file of type {{\"iso\",\"xiso\"}} with prompt \"{}\")",
                safe_prompt
            )
        } else {
            format!(
                "POSIX path of (choose folder with prompt \"{}\")",
                safe_prompt
            )
        };
        let out = Command::new("osascript").args(["-e", &script]).output();
        return match out {
            Ok(o) if o.status.success() => Ok(String::from_utf8_lossy(&o.stdout).trim().to_string()),
            Ok(_) => Ok(String::new()),
            Err(_) => Err(false),
        };
    }
    #[cfg(target_os = "windows")]
    {
        let ps = if is_iso {
            "Add-Type -AssemblyName System.Windows.Forms; $d = New-Object System.Windows.Forms.OpenFileDialog; $d.Filter = 'Xbox ISO (*.iso;*.xiso)|*.iso;*.xiso|All files (*.*)|*.*'; if ($d.ShowDialog() -eq 'OK') { Write-Output $d.FileName }"
        } else {
            "Add-Type -AssemblyName System.Windows.Forms; $d = New-Object System.Windows.Forms.FolderBrowserDialog; if ($d.ShowDialog() -eq 'OK') { Write-Output $d.SelectedPath }"
        };
        let out = Command::new("powershell")
            .args(["-NoProfile", "-STA", "-Command", ps])
            .output();
        return match out {
            Ok(o) if o.status.success() => Ok(String::from_utf8_lossy(&o.stdout).trim().to_string()),
            Ok(_) => Ok(String::new()),
            Err(_) => Err(false),
        };
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        let z_args: Vec<String> = if is_iso {
            vec![
                "--file-selection".into(),
                format!("--title={}", safe_prompt),
                "--file-filter=Xbox ISO | *.iso *.xiso *.ISO *.XISO".into(),
            ]
        } else {
            vec![
                "--file-selection".into(),
                "--directory".into(),
                format!("--title={}", safe_prompt),
            ]
        };
        if let Ok(o) = Command::new("zenity").args(&z_args).output() {
            return if o.status.success() {
                Ok(String::from_utf8_lossy(&o.stdout).trim().to_string())
            } else {
                Ok(String::new())
            };
        }
        let k_flag = if is_iso { "--getopenfilename" } else { "--getexistingdirectory" };
        if let Ok(o) = Command::new("kdialog").args([k_flag, "."]).output() {
            return if o.status.success() {
                Ok(String::from_utf8_lossy(&o.stdout).trim().to_string())
            } else {
                Ok(String::new())
            };
        }
        Err(false)
    }
}

fn open_folder_native(path: &Path) {
    let _ = fs::create_dir_all(path);
    #[cfg(target_os = "macos")]
    let _ = Command::new("open").arg(path).spawn();
    #[cfg(target_os = "windows")]
    let _ = Command::new("explorer").arg(path).spawn();
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    let _ = Command::new("xdg-open").arg(path).spawn();
}

fn open_browser(url: &str) {
    #[cfg(target_os = "macos")]
    let _ = Command::new("open").arg(url).spawn();
    #[cfg(target_os = "windows")]
    let _ = Command::new("cmd").args(["/C", "start", "", url]).spawn();
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    let _ = Command::new("xdg-open").arg(url).spawn();
}

fn targets_json(targets: &[InstallTarget]) -> String {
    let parts: Vec<String> = targets
        .iter()
        .map(|t| {
            format!(
                "{{\"id\":{},\"kind\":{},\"label\":{},\"halo_dir\":{},\"has_existing\":{},\"has_saves\":{}}}",
                json_escape(&t.id),
                json_escape(t.kind),
                json_escape(&t.label),
                json_escape(&t.halo_dir.to_string_lossy()),
                t.has_existing,
                t.has_saves
            )
        })
        .collect();
    format!("[{}]", parts.join(","))
}

fn verify_json(v: &VerifyResult) -> String {
    let chips: Vec<String> = v
        .items
        .iter()
        .map(|c| {
            format!(
                "{{\"name\":{},\"ok\":{},\"message\":{}}}",
                json_escape(&c.name),
                c.ok,
                json_escape(&c.message)
            )
        })
        .collect();
    format!(
        "{{\"ok\":{},\"error\":{},\"resolved\":{},\"is_iso\":{},\"items\":[{}]}}",
        v.ok,
        json_escape(&v.error),
        json_escape(&v.resolved),
        v.is_iso,
        chips.join(",")
    )
}

fn send_response(mut stream: TcpStream, code: u16, reason: &str, ctype: &str, body: &[u8]) {
    let hdr = format!(
        "HTTP/1.1 {} {}\r\nContent-Type: {}\r\nContent-Length: {}\r\nConnection: close\r\nCache-Control: no-store\r\n\r\n",
        code,
        reason,
        ctype,
        body.len()
    );
    let _ = stream.write_all(hdr.as_bytes());
    let _ = stream.write_all(body);
    let _ = stream.flush();
}

fn query_param<'a>(query: &'a str, key: &str) -> Option<&'a str> {
    query.split('&').find_map(|pair| {
        let (k, v) = pair.split_once('=')?;
        (k == key).then_some(v)
    })
}

fn handle_client(mut stream: TcpStream, token: &str, state: &Arc<Mutex<BuildState>>) {
    let mut header_bytes = Vec::new();
    let mut tmp = [0u8; 4096];
    let header_end;
    loop {
        match stream.read(&mut tmp) {
            Ok(0) => return,
            Ok(n) => {
                header_bytes.extend_from_slice(&tmp[..n]);
                if let Some(pos) = header_bytes.windows(4).position(|w| w == b"\r\n\r\n") {
                    header_end = pos + 4;
                    break;
                }
                if header_bytes.len() > 64 * 1024 {
                    send_response(stream, 400, "Bad Request", "application/json", b"{\"error\":\"Headers too large\"}");
                    return;
                }
            }
            Err(_) => return,
        }
    }

    let head = String::from_utf8_lossy(&header_bytes[..header_end]).into_owned();
    let mut lines = head.lines();
    let req_line = lines.next().unwrap_or("");
    let mut parts = req_line.split_whitespace();
    let method = parts.next().unwrap_or("");
    let raw_target = parts.next().unwrap_or("/");
    let (path, query) = raw_target.split_once('?').unwrap_or((raw_target, ""));

    let mut content_len = 0usize;
    let mut req_token = String::new();
    for line in lines {
        if let Some((k, v)) = line.split_once(':') {
            let kl = k.trim().to_ascii_lowercase();
            if kl == "content-length" {
                content_len = v.trim().parse().unwrap_or(0);
            } else if kl == "x-halo-token" {
                req_token = v.trim().to_string();
            }
        }
    }

    if content_len > 256 * 1024 {
        send_response(stream, 413, "Payload Too Large", "application/json", b"{\"error\":\"Body too large\"}");
        return;
    }

    let mut body_bytes = header_bytes[header_end..].to_vec();
    while body_bytes.len() < content_len {
        match stream.read(&mut tmp) {
            Ok(0) => break,
            Ok(n) => body_bytes.extend_from_slice(&tmp[..n]),
            Err(_) => return,
        }
    }
    body_bytes.truncate(content_len);
    let body_str = String::from_utf8_lossy(&body_bytes).into_owned();

    if method == "GET" && path == "/" {
        let html = HTML_PAGE.replace("__TOKEN__", token);
        send_response(stream, 200, "OK", "text/html; charset=utf-8", html.as_bytes());
        return;
    }

    if req_token != token {
        send_response(stream, 403, "Forbidden", "application/json", b"{\"error\":\"Unauthorized\"}");
        return;
    }

    match (method, path) {
        ("GET", "/api/init") => {
            let cfg = load_config();
            let targets = detect_install_targets();
            let eboot = find_bundled_eboot()
                .map(|p| p.to_string_lossy().into_owned())
                .unwrap_or_default();
            let body = format!(
                "{{\"last_maps\":{},\"default_out\":{},\"last_target_mode\":{},\"bundled_eboot\":{},\"targets\":{}}}",
                json_escape(&cfg.last_maps),
                json_escape(&cfg.last_out),
                json_escape(&cfg.last_target_mode),
                json_escape(&eboot),
                targets_json(&targets)
            );
            send_response(stream, 200, "OK", "application/json", body.as_bytes());
        }
        ("GET", "/api/targets") => {
            let targets = detect_install_targets();
            let body = format!("{{\"targets\":{}}}", targets_json(&targets));
            send_response(stream, 200, "OK", "application/json", body.as_bytes());
        }
        ("GET", "/api/status") => {
            let since: usize = query_param(query, "since")
                .and_then(|s| s.parse().ok())
                .unwrap_or(0);
            let st = state.lock().unwrap();
            let slice = if since < st.logs.len() {
                &st.logs[since..]
            } else {
                &[]
            };
            let logs_json: Vec<String> = slice.iter().map(|l| json_escape(l)).collect();
            let body = format!(
                "{{\"running\":{},\"result\":{},\"status\":{},\"step\":{},\"total_steps\":{},\"logs\":[{}],\"next\":{},\"out_dir\":{}}}",
                st.running,
                json_escape(&st.result),
                json_escape(&st.status),
                st.step,
                st.total_steps,
                logs_json.join(","),
                st.logs.len(),
                json_escape(&st.last_out_dir)
            );
            send_response(stream, 200, "OK", "application/json", body.as_bytes());
        }
        ("POST", "/api/verify") => {
            let req = parse_json_flat(&body_str);
            let maps = req.get("maps").map(|s| s.as_str()).unwrap_or("");
            let res = verify_source(maps);
            if res.ok {
                let mut cfg = load_config();
                cfg.last_maps = res.resolved.clone();
                save_config(&cfg);
            }
            send_response(stream, 200, "OK", "application/json", verify_json(&res).as_bytes());
        }
        ("POST", "/api/pick") => {
            let req = parse_json_flat(&body_str);
            let kind = req.get("kind").map(|s| s.as_str()).unwrap_or("folder");
            let prompt = req.get("prompt").map(|s| s.as_str()).unwrap_or("Select Halo CE Xbox folder");
            let resp = match pick_native(kind == "iso", prompt) {
                Ok(p) => format!("{{\"path\":{},\"unsupported\":false}}", json_escape(&p)),
                Err(_) => "{\"path\":\"\",\"unsupported\":true}".to_string(),
            };
            send_response(stream, 200, "OK", "application/json", resp.as_bytes());
        }
        ("POST", "/api/open-out") => {
            let req = parse_json_flat(&body_str);
            let raw = req.get("path").map(|s| s.as_str()).unwrap_or("");
            let target = if raw.trim().is_empty() {
                default_out_dir()
            } else {
                clean_user_path(raw)
            };
            open_folder_native(&target);
            send_response(stream, 200, "OK", "application/json", b"{\"ok\":true}");
        }
        ("POST", "/api/cancel") => {
            let mut st = state.lock().unwrap();
            st.cancelled = true;
            if let Some(ref mut child) = st.active_child {
                let _ = child.kill();
            }
            send_response(stream, 200, "OK", "application/json", b"{\"ok\":true}");
        }
        ("POST", "/api/build") => {
            {
                let st = state.lock().unwrap();
                if st.running {
                    send_response(stream, 409, "Conflict", "application/json", b"{\"started\":false,\"error\":\"A build is already running.\"}");
                    return;
                }
            }
            let req = parse_json_flat(&body_str);
            let maps_raw = req.get("maps").cloned().unwrap_or_default();
            let packs_only = req.get("packs_only").map(|v| v == "true").unwrap_or(false);
            let target_id = req.get("target_id").cloned().unwrap_or_default();
            let out_raw = req.get("out").cloned().unwrap_or_default();

            let verify = verify_source(&maps_raw);
            if !verify.ok {
                let err = if verify.error.is_empty() {
                    "Fix missing or invalid Xbox v5 .map files in Step 1.".to_string()
                } else {
                    verify.error
                };
                let body = format!("{{\"started\":false,\"error\":{}}}", json_escape(&err));
                send_response(stream, 400, "Bad Request", "application/json", body.as_bytes());
                return;
            }
            let source = verify.source.unwrap();

            if !packs_only && find_bundled_eboot().is_none() {
                send_response(
                    stream,
                    400,
                    "Bad Request",
                    "application/json",
                    b"{\"started\":false,\"error\":\"EBOOT.PBP was not found next to halo-cook. Download the full Setup zip (includes EBOOT.PBP) or tick Server packs only.\"}",
                );
                return;
            }

            let out_dir = if out_raw.trim().is_empty() {
                default_out_dir()
            } else {
                clean_user_path(&out_raw)
            };

            let mut install_target = None;
            let mut install_label = String::new();
            let mut target_mode = "folder".to_string();
            if !packs_only && !target_id.is_empty() && target_id != "folder" {
                if let Some(t) = detect_install_targets().into_iter().find(|t| t.id == target_id) {
                    target_mode = t.kind.to_string();
                    install_label = t.label;
                    install_target = Some(t.halo_dir);
                }
            }

            let mut cfg = load_config();
            cfg.last_maps = verify.resolved;
            cfg.last_out = out_dir.to_string_lossy().into_owned();
            cfg.last_target_mode = target_mode;
            save_config(&cfg);

            let has_a30 = match &source {
                MapSource::Folder { files, .. } => files.contains_key("a30"),
                MapSource::Iso { entries, .. } => entries.contains_key("a30"),
            };
            let has_c10 = match &source {
                MapSource::Folder { files, .. } => files.contains_key("c10"),
                MapSource::Iso { entries, .. } => entries.contains_key("c10"),
            };
            // Step counts: (1 if ISO) + 3 (ui, hud, fp) + MP_MAPS + (1 if ff_halo) + (1 if ff_spark) + (1 if EBOOT) + (1 if install)
            let total_steps = (if matches!(source, MapSource::Iso { .. }) { 1 } else { 0 })
                + 3
                + MP_MAPS.len()
                + (if has_a30 { 1 } else { 0 })
                + (if has_c10 { 1 } else { 0 })
                + (if packs_only { 0 } else { 1 })
                + (if install_target.is_some() { 1 } else { 0 });

            let display_out = install_target
                .as_ref()
                .map(|p| p.to_string_lossy().into_owned())
                .unwrap_or_else(|| out_dir.to_string_lossy().into_owned());
            state.lock().unwrap().reset(display_out, total_steps);

            let st_clone = Arc::clone(state);
            thread::spawn(move || {
                build_worker(
                    st_clone,
                    source,
                    out_dir,
                    install_target,
                    install_label,
                    None,
                    packs_only,
                );
            });
            send_response(stream, 200, "OK", "application/json", b"{\"started\":true}");
        }
        _ => send_response(stream, 404, "Not Found", "application/json", b"{\"error\":\"Not found\"}"),
    }
}

pub fn run_wizard(no_open: bool, port: u16) -> i32 {
    let listener = match TcpListener::bind(("127.0.0.1", port)) {
        Ok(l) => l,
        Err(e) => {
            eprintln!("Failed to start Halo Handheld Setup Wizard: {}", e);
            return 1;
        }
    };
    let bound_port = listener.local_addr().map(|a| a.port()).unwrap_or(port);
    let url = format!("http://127.0.0.1:{}/", bound_port);
    let token = generate_token();
    let state = Arc::new(Mutex::new(BuildState::new()));

    println!("Halo Handheld Setup: {}", url);
    println!("Close this window when you're done.");

    if !no_open {
        let u = url.clone();
        thread::spawn(move || {
            thread::sleep(std::time::Duration::from_millis(200));
            open_browser(&u);
        });
    }

    for conn in listener.incoming() {
        let Ok(stream) = conn else { continue };
        let tok = token.clone();
        let st = Arc::clone(&state);
        thread::spawn(move || handle_client(stream, &tok, &st));
    }
    0
}

const HTML_PAGE: &str = r#"<!doctype html>
<html lang="en">
<head>
  <meta charset="utf-8" />
  <meta name="viewport" content="width=device-width, initial-scale=1" />
  <title>Halo Handheld (PSP) — Easy Setup</title>
  <style>
    :root {
      --bg: #08101c; --panel: #0e1828; --soft: #132136; --border: #233856;
      --text: #eaf3ff; --muted: #93abc7; --cyan: #4cd2ff; --cyan-dim: rgba(76,210,255,0.14);
      --green: #4ade80; --green-dim: rgba(74,222,128,0.14);
      --amber: #fbbf24; --amber-dim: rgba(251,191,36,0.14);
      --red: #f87171; --red-dim: rgba(248,113,113,0.14);
      --mono: ui-monospace, SFMono-Regular, Menlo, Monaco, Consolas, monospace;
      --sans: -apple-system, BlinkMacSystemFont, "Segoe UI", Roboto, Helvetica, Arial, sans-serif;
    }
    * { box-sizing: border-box; }
    body {
      margin: 0; font-family: var(--sans); color: var(--text);
      background: radial-gradient(900px 420px at 50% -120px, rgba(76,210,255,0.16), transparent), var(--bg);
      padding: 24px 16px 48px;
    }
    .wrap { max-width: 780px; margin: 0 auto; }
    .eyebrow {
      font-family: var(--mono); font-size: 11px; letter-spacing: 0.14em;
      text-transform: uppercase; color: var(--cyan); margin-bottom: 6px;
    }
    h1 { margin: 0 0 6px; font-size: 26px; letter-spacing: -0.02em; }
    .sub { color: var(--muted); font-size: 14px; margin: 0 0 18px; line-height: 1.5; }
    .card {
      background: var(--panel); border: 1px solid var(--border);
      border-radius: 14px; padding: 18px; margin-bottom: 14px;
    }
    .card-head { display: flex; justify-content: space-between; align-items: center; gap: 10px; margin-bottom: 10px; }
    .card h2 { margin: 0; font-size: 15.5px; display: flex; align-items: center; gap: 9px; }
    .step {
      font-family: var(--mono); font-size: 11px; color: var(--cyan);
      background: var(--cyan-dim); border: 1px solid rgba(76,210,255,0.35);
      border-radius: 6px; padding: 2px 7px;
    }
    .row { display: flex; gap: 8px; align-items: center; margin-bottom: 8px; flex-wrap: wrap; }
    input[type="text"] {
      flex: 1; min-width: 220px; background: #070d16; color: var(--text);
      border: 1px solid var(--border); border-radius: 8px; padding: 9px 11px;
      font-family: var(--mono); font-size: 12.5px; outline: none;
    }
    input[type="text"]:focus { border-color: var(--cyan); }
    button {
      background: var(--soft); color: var(--text); border: 1px solid var(--border);
      border-radius: 8px; padding: 8px 13px; font-size: 13px; font-weight: 600; cursor: pointer;
    }
    button:hover:not(:disabled) { border-color: var(--cyan); background: #182a45; }
    button:disabled { opacity: 0.45; cursor: not-allowed; }
    button.primary {
      background: #1496cc; border-color: #4cd2ff; color: #04111d;
      padding: 12px 22px; font-size: 15px; font-weight: 700;
    }
    button.primary:hover:not(:disabled) { background: #4cd2ff; }
    button.danger { border-color: rgba(248,113,113,0.5); color: var(--red); }
    .maps-list { display: flex; flex-wrap: wrap; gap: 7px; margin-top: 10px; }
    .chip {
      font-family: var(--mono); font-size: 11.5px; padding: 4px 9px; border-radius: 7px;
      border: 1px solid var(--border); background: var(--soft);
    }
    .chip.ok { border-color: rgba(74,222,128,0.45); background: var(--green-dim); color: var(--green); }
    .chip.bad { border-color: rgba(248,113,113,0.45); background: var(--red-dim); color: var(--red); }
    .targets { display: grid; gap: 8px; margin-bottom: 10px; }
    .target {
      display: flex; align-items: center; gap: 10px; cursor: pointer;
      background: var(--soft); border: 1px solid var(--border); border-radius: 10px; padding: 10px 12px;
    }
    .target.selected { border-color: var(--cyan); background: rgba(76,210,255,0.09); }
    .target-body { flex: 1; }
    .target-title { font-size: 14px; font-weight: 600; }
    .target-sub { font-size: 12px; color: var(--muted); font-family: var(--mono); margin-top: 2px; }
    .badge {
      font-family: var(--mono); font-size: 10.5px; font-weight: 700;
      padding: 2px 7px; border-radius: 999px; background: var(--green-dim); color: var(--green);
    }
    .safe-note {
      font-size: 12.5px; color: #bbf7d0; background: var(--green-dim);
      border: 1px solid rgba(74,222,128,0.35); border-radius: 9px; padding: 8px 11px; margin-top: 8px;
    }
    .warn-note {
      font-size: 12.5px; color: #fde68a; background: var(--amber-dim);
      border: 1px solid rgba(251,191,36,0.35); border-radius: 9px; padding: 8px 11px; margin-top: 8px;
    }
    .progress-wrap { height: 10px; background: #070d16; border: 1px solid var(--border); border-radius: 999px; overflow: hidden; margin: 12px 0 8px; }
    .progress-bar { height: 100%; width: 0%; background: linear-gradient(90deg, #1496cc, #4cd2ff); transition: width 0.25s; }
    .status-bar {
      font-size: 13.5px; padding: 11px 13px; border-radius: 9px;
      background: var(--soft); border: 1px solid var(--border); margin: 8px 0 10px; line-height: 1.45;
    }
    .status-bar.ok { border-color: rgba(74,222,128,0.45); background: var(--green-dim); color: #bbf7d0; }
    .status-bar.error { border-color: rgba(248,113,113,0.45); background: var(--red-dim); color: #fecaca; }
    .status-bar.running { border-color: rgba(76,210,255,0.45); background: var(--cyan-dim); color: #dff3ff; }
    pre.log {
      background: #050a11; border: 1px solid var(--border); border-radius: 10px;
      padding: 12px; height: 210px; overflow: auto; font-family: var(--mono);
      font-size: 11.5px; line-height: 1.45; margin: 8px 0 0; white-space: pre-wrap; color: #c7d9ee;
    }
    .hint { font-size: 12.5px; color: var(--muted); line-height: 1.5; }
    .chk { display: inline-flex; align-items: center; gap: 6px; font-size: 12.5px; color: var(--muted); cursor: pointer; margin-top: 8px; }
    .head-row { display: flex; justify-content: space-between; align-items: flex-start; gap: 12px; flex-wrap: wrap; }
    .guide-toggle {
      font-size: 12.5px; padding: 7px 12px; border-color: rgba(76,210,255,0.45);
      background: var(--cyan-dim); color: var(--cyan); white-space: nowrap;
    }
    .guide-toggle:hover:not(:disabled) { background: rgba(76,210,255,0.22); }
    .guide-panel {
      display: none; background: var(--panel); border: 1px solid rgba(76,210,255,0.35);
      border-radius: 14px; padding: 18px; margin-bottom: 14px; line-height: 1.55; font-size: 13px;
    }
    .guide-panel.open { display: block; }
    .guide-panel h2 { margin: 0 0 8px; font-size: 15.5px; color: var(--cyan); }
    .guide-panel h3 { margin: 14px 0 6px; font-size: 13.5px; color: var(--text); }
    .guide-panel p { margin: 4px 0 8px; color: var(--muted); }
    .guide-panel ul, .guide-panel ol { margin: 4px 0 8px 18px; padding: 0; color: var(--muted); }
    .guide-panel li { margin-bottom: 4px; }
    .guide-panel strong { color: var(--text); }
    .guide-panel code {
      font-family: var(--mono); font-size: 11.5px; color: #dff3ff;
      background: #070d16; border: 1px solid var(--border); border-radius: 5px; padding: 1px 5px;
    }
    .guide-panel pre {
      background: #050a11; border: 1px solid var(--border); border-radius: 9px;
      padding: 10px 12px; font-family: var(--mono); font-size: 11.5px;
      color: #c7d9ee; overflow-x: auto; margin: 6px 0 8px; line-height: 1.45;
    }
    .guide-grid { display: grid; grid-template-columns: repeat(auto-fit, minmax(260px, 1fr)); gap: 12px; margin-top: 8px; }
    .guide-box { background: var(--soft); border: 1px solid var(--border); border-radius: 10px; padding: 12px 14px; }
    .guide-box h3 { margin-top: 0; }
    .footer-note { font-size: 12px; color: var(--muted); text-align: center; margin-top: 14px; }
  </style>
</head>
<body>
  <div class="wrap">
    <div class="head-row">
      <div>
        <div class="eyebrow">Halo Handheld Setup</div>
        <h1>Install Halo Handheld</h1>
        <p class="sub">Pick your own Xbox Halo CE <code>.iso</code> or <code>maps</code> folder. Your saves stay safe.</p>
      </div>
      <button id="guideToggleBtn" class="guide-toggle" type="button" aria-expanded="false" aria-controls="guidePanel">Show Instructions</button>
    </div>

    <div id="guidePanel" class="guide-panel" aria-hidden="true">
      <h2>Halo Handheld (PSP) — Install Guide</h2>
      <p>No Halo game files are included. Supply your own legal copy of <strong>original Xbox Halo: Combat Evolved</strong> (<code>.iso</code> or <code>maps</code> folder — PC maps will not work). Campaign is locked during testing (Multiplayer only).</p>
      <div class="safe-note" style="margin-bottom:10px;">
        <strong>Already installed and updating?</strong> Just re-run the newest Installer zip for your OS — it updates <code>EBOOT.PBP</code>, <code>ERROR_CODES.txt</code>, and <code>packs/</code> automatically while keeping your saves untouched.
      </div>
      <div class="guide-grid">
        <div class="guide-box">
          <h3>What You Need</h3>
          <ul>
            <li><strong>PSP-2000, PSP-3000, or PSP Go</strong> (64 MB RAM required — PSP-1000 will not work), or PPSSPP set to PSP-2000/3000.</li>
            <li><strong>Custom Firmware:</strong> ARK-4 / ARK-5 recommended (built-in WPA2).</li>
            <li><strong>2.4 GHz Wi-Fi</strong> passing <em>Network Settings → Infrastructure Mode → Test Connection</em> (PSP cannot use 5 GHz).</li>
            <li>Your legal <strong>original Xbox Halo CE</strong> <code>.iso</code> or unpacked <code>maps/</code> folder.</li>
            <li>No Rust, Python, WSL2, or <code>extract-xiso</code> needed.</li>
          </ul>
        </div>
        <div class="guide-box">
          <h3>Easy Setup (This Wizard)</h3>
          <ol>
            <li>Unzip the Installer for your OS:<br />
              <code>halo-handheld-installer-*-windows-x64.zip</code><br />
              <code>halo-handheld-installer-*-macos-arm64.zip</code><br />
              <code>halo-handheld-installer-*-linux-x64.zip</code>
            </li>
            <li>Launch <code>Setup Halo Handheld.bat</code> (Windows), <code>Setup Halo Handheld.command</code> (Mac — right-click → Open once if blocked), or <code>./setup-gui.sh</code> (Linux).</li>
            <li>Pick your Xbox <strong>Halo.iso</strong> or <code>maps/</code> folder, pick your USB-connected PSP (or a folder), and click <strong>Build &amp; Install</strong>.</li>
            <li>Eject, launch <strong>Game → Memory Stick → Halo Handheld</strong>, and open <strong>Multiplayer → Server Browser</strong>.</li>
          </ol>
        </div>
      </div>
      <h3>If You Saved to a Folder</h3>
      <p>Copy the entire <code>HALO</code> folder into <code>PSP/GAME/</code> on your PSP so it looks like:</p>
      <pre>PSP/GAME/HALO/EBOOT.PBP
PSP/GAME/HALO/packs/...</pre>
      <h3>Advanced / Terminal Usage (Optional)</h3>
      <pre>./halo-cook --wizard --no-open                  # open manually (optional: --port 8080)
./halo-cook --extract-iso Halo.iso --out ./maps # extract Xbox maps from an .iso
./halo-cook ./maps/bloodgulch.map --out ./packs/bloodgulch
./setup.sh --maps "/path/to/maps" --mode mp     # full CLI setup (uses Python)</pre>
      <p style="margin-bottom:0;">On Windows, use <code>halo-cook.exe</code> instead of <code>./halo-cook</code>. Need help? Post a screenshot in <strong>#installation-help</strong> with your OS, PSP model, and any error code (<code>E1xx</code>–<code>E4xx</code>).</p>
    </div>

    <div id="ebootWarn" class="warn-note" style="display:none;margin-bottom:14px;">
      <code>EBOOT.PBP</code> not found. Use the full Installer zip or check <strong>Server packs only</strong>.
    </div>

    <div class="card">
      <div class="card-head">
        <h2><span class="step">1</span> Your Xbox Halo Game</h2>
      </div>
      <div class="row">
        <input id="mapsInput" type="text" placeholder="Halo.iso or maps folder" />
        <button id="pickIsoBtn">Pick .ISO</button>
        <button id="pickFolderBtn">Pick Folder</button>
      </div>
      <div id="mapsMsg" class="hint">Original Xbox Halo CE only.</div>
      <div id="mapsList" class="maps-list"></div>
    </div>

    <div class="card">
      <div class="card-head">
        <h2><span class="step">2</span> Install To</h2>
        <button id="refreshTargetsBtn">Refresh</button>
      </div>
      <div id="targetsList" class="targets"></div>
      <div id="folderRow" class="row" style="display:none;margin-top:8px;">
        <input id="outInput" type="text" />
        <button id="pickOutBtn">Browse…</button>
      </div>
      <div class="safe-note">Updates only the game and maps. Your saves stay safe.</div>
      <details style="margin-top:10px;">
        <summary class="hint" style="cursor:pointer;">Advanced</summary>
        <label class="chk"><input id="packsOnly" type="checkbox" /> Server packs only</label>
      </details>
    </div>

    <div class="card">
      <div class="card-head">
        <h2><span class="step">3</span> Build</h2>
      </div>
      <div class="row">
        <button id="buildBtn" class="primary">Build &amp; Install</button>
        <button id="cancelBtn" class="danger" disabled>Cancel</button>
        <button id="openOutBtn">Open Folder</button>
      </div>
      <div class="progress-wrap"><div id="progressBar" class="progress-bar"></div></div>
      <div id="statusBar" class="status-bar">Ready.</div>
      <details id="logDetails">
        <summary class="hint" style="cursor:pointer;">Show log</summary>
        <pre id="logBox" class="log"></pre>
      </details>
    </div>

    <div class="footer-note">Need help? Share any error code (like <code>E204</code>) in Discord.</div>
  </div>

  <script>
    const TOKEN = "__TOKEN__";
    const guideBtn = document.getElementById("guideToggleBtn");
    const guidePanel = document.getElementById("guidePanel");
    if (guideBtn && guidePanel) {
      guideBtn.addEventListener("click", () => {
        const open = guidePanel.classList.toggle("open");
        guideBtn.setAttribute("aria-expanded", open ? "true" : "false");
        guidePanel.setAttribute("aria-hidden", open ? "false" : "true");
        guideBtn.textContent = open ? "Hide Instructions" : "Show Instructions";
      });
    }
    let logCursor = 0;
    let selectedTarget = "folder";
    let detectedTargets = [];
    let lastOutDir = "";

    async function api(path, opts = {}) {
      const headers = Object.assign({ "X-Halo-Token": TOKEN, "Content-Type": "application/json" }, opts.headers || {});
      const res = await fetch(path, Object.assign({}, opts, { headers }));
      return res.json();
    }

    function updateBuildLabel() {
      const btn = document.getElementById("buildBtn");
      const packsOnly = document.getElementById("packsOnly").checked;
      document.getElementById("folderRow").style.display = (selectedTarget === "folder" || packsOnly) ? "flex" : "none";
      if (packsOnly) {
        btn.textContent = "Build Packs";
        return;
      }
      const t = detectedTargets.find(x => x.id === selectedTarget);
      if (t) {
        btn.textContent = t.has_existing ? "Update PSP" : "Install to PSP";
      } else {
        btn.textContent = "Build Game";
      }
    }

    function renderTargets(targets, preferMode) {
      detectedTargets = targets || [];
      const list = document.getElementById("targetsList");
      list.innerHTML = "";
      if (preferMode) {
        const match = detectedTargets.find(t => t.kind === preferMode);
        if (match) selectedTarget = match.id;
      } else if (!detectedTargets.some(t => t.id === selectedTarget) && selectedTarget !== "folder") {
        selectedTarget = detectedTargets[0] ? detectedTargets[0].id : "folder";
      }

      for (const t of detectedTargets) {
        const div = document.createElement("div");
        div.className = "target" + (selectedTarget === t.id ? " selected" : "");
        const badge = t.has_saves
          ? `<span class="badge">SAVES KEPT SAFE</span>`
          : (t.has_existing ? `<span class="badge">UPDATE</span>` : "");
        div.innerHTML = `<input type="radio" name="tgt" ${selectedTarget === t.id ? "checked" : ""} />`
          + `<div class="target-body"><div class="target-title">${t.label}</div><div class="target-sub">${t.halo_dir}</div></div>${badge}`;
        div.onclick = () => { selectedTarget = t.id; renderTargets(detectedTargets); };
        list.appendChild(div);
      }

      const fdiv = document.createElement("div");
      fdiv.className = "target" + (selectedTarget === "folder" ? " selected" : "");
      fdiv.innerHTML = `<input type="radio" name="tgt" ${selectedTarget === "folder" ? "checked" : ""} />`
        + `<div class="target-body"><div class="target-title">Save to folder</div>`
        + `<div class="target-sub">Copy to PSP/GAME/HALO when done</div></div>`;
      fdiv.onclick = () => { selectedTarget = "folder"; renderTargets(detectedTargets); };
      list.appendChild(fdiv);
      updateBuildLabel();
    }

    async function verifyMaps() {
      const maps = document.getElementById("mapsInput").value.trim();
      const msg = document.getElementById("mapsMsg");
      const list = document.getElementById("mapsList");
      list.innerHTML = "";
      if (!maps) {
        msg.textContent = "Original Xbox Halo CE only.";
        return false;
      }
      msg.textContent = "Checking maps…";
      const data = await api("/api/verify", { method: "POST", body: JSON.stringify({ maps }) });
      if (data.error) {
        msg.textContent = data.error;
        return false;
      }
      if (data.resolved) document.getElementById("mapsInput").value = data.resolved;
      msg.textContent = data.ok
        ? "All maps ready."
        : "Some maps are missing or not original Xbox v5.";
      for (const item of data.items) {
        const s = document.createElement("span");
        s.className = "chip " + (item.ok ? "ok" : "bad");
        s.textContent = item.ok ? `✓ ${item.name}` : `✕ ${item.name} — ${item.message}`;
        list.appendChild(s);
      }
      return data.ok;
    }

    async function pickPath(kind) {
      const prompt = kind === "iso"
        ? "Select your legal original Xbox Halo CE .iso file"
        : "Select your extracted Xbox Halo CE folder (or maps/ folder)";
      const data = await api("/api/pick", { method: "POST", body: JSON.stringify({ kind, prompt }) });
      if (data.path) {
        document.getElementById("mapsInput").value = data.path;
        await verifyMaps();
      } else if (data.unsupported) {
        alert("Native picker is unavailable on this system — paste the path into the box directly.");
      }
    }

    async function poll() {
      try {
        const s = await api(`/api/status?since=${logCursor}`);
        if (s.logs && s.logs.length) {
          const box = document.getElementById("logBox");
          box.textContent += s.logs.join("\n") + "\n";
          box.scrollTop = box.scrollHeight;
          logCursor = s.next;
        }
        lastOutDir = s.out_dir || lastOutDir;
        const pct = s.total_steps > 0 ? Math.min(100, Math.round((s.step / s.total_steps) * 100)) : 0;
        document.getElementById("progressBar").style.width = (s.result === "ok" ? 100 : pct) + "%";
        const bar = document.getElementById("statusBar");
        bar.textContent = s.status;
        bar.className = "status-bar " + (s.result === "ok" ? "ok" : s.result === "error" ? "error" : s.running ? "running" : "");
        document.getElementById("buildBtn").disabled = s.running;
        document.getElementById("cancelBtn").disabled = !s.running;
        if (s.result === "error") document.getElementById("logDetails").open = true;
      } catch (e) {}
      setTimeout(poll, 350);
    }

    document.getElementById("pickIsoBtn").onclick = () => pickPath("iso");
    document.getElementById("pickFolderBtn").onclick = () => pickPath("folder");
    document.getElementById("mapsInput").onchange = verifyMaps;
    document.getElementById("packsOnly").onchange = updateBuildLabel;
    document.getElementById("refreshTargetsBtn").onclick = async () => {
      const data = await api("/api/targets");
      renderTargets(data.targets);
    };
    document.getElementById("pickOutBtn").onclick = async () => {
      const data = await api("/api/pick", { method: "POST", body: JSON.stringify({ kind: "folder", prompt: "Select output folder" }) });
      if (data.path) {
        document.getElementById("outInput").value = data.path.replace(/[\\/]+$/, "") + "/HALO";
      }
    };
    document.getElementById("buildBtn").onclick = async () => {
      logCursor = 0;
      document.getElementById("logBox").textContent = "";
      document.getElementById("progressBar").style.width = "2%";
      const payload = {
        maps: document.getElementById("mapsInput").value.trim(),
        out: document.getElementById("outInput").value.trim(),
        target_id: selectedTarget,
        packs_only: document.getElementById("packsOnly").checked,
      };
      const res = await api("/api/build", { method: "POST", body: JSON.stringify(payload) });
      if (!res.started) {
        const bar = document.getElementById("statusBar");
        bar.className = "status-bar error";
        bar.textContent = res.error || "Could not start build.";
      }
    };
    document.getElementById("cancelBtn").onclick = () => api("/api/cancel", { method: "POST" });
    document.getElementById("openOutBtn").onclick = () => api("/api/open-out", {
      method: "POST",
      body: JSON.stringify({ path: lastOutDir || document.getElementById("outInput").value.trim() }),
    });

    (async () => {
      const init = await api("/api/init");
      document.getElementById("outInput").value = init.default_out || "";
      lastOutDir = init.default_out || "";
      if (!init.bundled_eboot) {
        document.getElementById("ebootWarn").style.display = "block";
      }
      const prefer = init.last_target_mode || (init.targets && init.targets.find(t => t.kind === "psp") ? "psp" : (init.targets && init.targets[0] ? init.targets[0].kind : "folder"));
      renderTargets(init.targets, prefer);
      if (init.last_maps) {
        document.getElementById("mapsInput").value = init.last_maps;
        await verifyMaps();
      }
      poll();
    })();
  </script>
</body>
</html>
"#;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn save_safe_install_preserves_user_saves_and_refreshes_game_files() {
        let base = env::temp_dir().join(format!("halo_safe_install_{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        let src = base.join("src");
        let dst = base.join("dst");
        fs::create_dir_all(src.join("packs/bloodgulch")).unwrap();
        fs::create_dir_all(dst.join("packs/bloodgulch")).unwrap();

        fs::write(src.join("EBOOT.PBP"), b"NEW_EBOOT").unwrap();
        fs::write(src.join("ERROR_CODES.txt"), b"E204").unwrap();
        fs::write(src.join("packs/bloodgulch/props.hpak"), b"NEW_PROPS").unwrap();

        fs::write(dst.join("EBOOT.PBP"), b"OLD_EBOOT").unwrap();
        fs::write(dst.join("packs/bloodgulch/props.hpak"), b"OLD_PROPS").unwrap();
        fs::write(dst.join("profile.bin"), b"KEEP_PROFILE").unwrap();
        fs::write(dst.join("stats.bin"), b"KEEP_STATS").unwrap();
        fs::write(dst.join("controls.bin"), b"KEEP_CTRLS").unwrap();
        fs::write(dst.join("server.txt"), b"KEEP_SERVER").unwrap();

        let had_saves = save_safe_install(&src, &dst).expect("save_safe_install");
        assert!(had_saves);
        assert_eq!(fs::read(dst.join("EBOOT.PBP")).unwrap(), b"NEW_EBOOT");
        assert_eq!(fs::read(dst.join("ERROR_CODES.txt")).unwrap(), b"E204");
        assert_eq!(fs::read(dst.join("packs/bloodgulch/props.hpak")).unwrap(), b"NEW_PROPS");
        assert_eq!(fs::read(dst.join("profile.bin")).unwrap(), b"KEEP_PROFILE");
        assert_eq!(fs::read(dst.join("stats.bin")).unwrap(), b"KEEP_STATS");
        assert_eq!(fs::read(dst.join("controls.bin")).unwrap(), b"KEEP_CTRLS");
        assert_eq!(fs::read(dst.join("server.txt")).unwrap(), b"KEEP_SERVER");

        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn json_flat_parser_handles_paths_and_booleans() {
        let parsed = parse_json_flat(r#"{"maps":"C:\\Users\\Alice\\Halo \"CE\".iso","packs_only":true,"target_id":"psp-E"}"#);
        assert_eq!(parsed.get("maps").map(String::as_str), Some(r#"C:\Users\Alice\Halo "CE".iso"#));
        assert_eq!(parsed.get("packs_only").map(String::as_str), Some("true"));
        assert_eq!(parsed.get("target_id").map(String::as_str), Some("psp-E"));
    }
}
