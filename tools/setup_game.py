#!/usr/bin/env python3
"""Beginner-friendly setup script for Halo Handheld (PSP).

Converts your OWN legal original Xbox Halo: Combat Evolved (.map files, version 5)
into PSP-ready game packs and builds EBOOT.PBP into a ready-to-copy HALO folder.

No copyrighted Halo assets are included, downloaded, or redistributed by this script.
"""

from __future__ import annotations

import argparse
import os
import platform
import shutil
import struct
import subprocess
import sys
import tempfile
import zipfile
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
DEFAULT_OUT = ROOT / "dist" / "HALO"
XBOX_MAP_VERSION = 5

UI_MAP = "ui"
MP_MAPS = ["beavercreek", "bloodgulch", "hangemhigh", "chillout", "wizard", "damnation", "sidewinder"]
CAMPAIGN_MAPS = [
    ("a10", [7, 8]),  # --all-bsps skips cutscene BSPs (space & hangar), so add them too
    ("a30", []),
    ("b30", []),
]

# `a30.map` is also checked in MP mode because Blood Gulch extracts the retail Xbox Banshee from it.
REQUIRED_MAPS_MP = [UI_MAP, "a30", *MP_MAPS]
REQUIRED_MAPS_ALL = list(dict.fromkeys([*REQUIRED_MAPS_MP, *(m for m, _ in CAMPAIGN_MAPS)]))


def print_header(title: str) -> None:
    print()
    print("=" * 60)
    print(f"  {title}")
    print("=" * 60)


def check_map_header(path: Path) -> tuple[bool, str]:
    """Verify a .map file is an original Xbox Halo CE (version 5) map."""
    try:
        with path.open("rb") as f:
            header = f.read(2048)
    except OSError as exc:
        return False, f"could not read file ({exc})"
    if len(header) < 2048:
        return False, "file is too small to be a Halo map"
    if header[:4] != b"daeh":
        return False, "not a Halo map file (missing header signature)"
    version = struct.unpack_from("<I", header, 4)[0]
    if version != XBOX_MAP_VERSION:
        if version == 7:
            return False, (
                "this looks like a PC/Gearbox map (version 7). "
                "Halo Handheld requires the original Xbox version (version 5)."
            )
        return False, f"wrong map version ({version}); expected original Xbox version 5"
    return True, "ok"


def ensure_path_env() -> None:
    """Add common Rust and PSPDEV install locations to PATH for this process."""
    home = Path.home()
    extra = [
        str(home / ".cargo" / "bin"),
        str(home / "pspdev" / "bin"),
        "/opt/homebrew/bin",
        "/usr/local/pspdev/bin",
    ]
    pspdev = os.environ.get("PSPDEV")
    if pspdev:
        extra.insert(0, str(Path(pspdev) / "bin"))
    current = os.environ.get("PATH", "")
    parts = current.split(os.pathsep) if current else []
    for p in reversed(extra):
        if p not in parts and Path(p).is_dir():
            parts.insert(0, p)
    os.environ["PATH"] = os.pathsep.join(parts)


def check_tools(need_eboot: bool, need_cook: bool = True) -> list[str]:
    """Check required command-line tools and return plain-English problems."""
    ensure_path_env()
    missing: list[str] = []

    if (need_cook or need_eboot) and (shutil.which("cargo") is None or shutil.which("rustc") is None):
        missing.append(
            "Rust compiler (cargo / rustc)\n"
            "  Install it from https://rustup.rs (run the one-line command there),\n"
            "  then close and reopen your terminal.\n"
            "  (Tip: Download the prebuilt setup bundle from GitHub Releases to skip Rust completely!)"
        )

    if need_eboot:
        if shutil.which("cargo-psp") is None:
            missing.append(
                "cargo-psp (PSP builder plugin for Rust)\n"
                "  Run: cargo install cargo-psp"
            )
        if shutil.which("mksfo") is None or shutil.which("pack-pbp") is None:
            missing.append(
                "PSPDEV tools (mksfo / pack-pbp)\n"
                "  Install PSPDEV from https://pspdev.github.io/installation.html\n"
                "  and make sure pspdev/bin is on your PATH.\n"
                "  (Tip: if you only want server map packs, re-run with --packs-only.)"
            )

    return missing


def clean_user_path(raw: str) -> Path:
    """Clean drag-and-drop paths from macOS/Linux terminals."""
    s = raw.strip()
    if (s.startswith('"') and s.endswith('"')) or (s.startswith("'") and s.endswith("'")):
        s = s[1:-1]
    # Unescape spaces added by drag-and-drop on macOS/Linux
    s = s.replace("\\ ", " ")
    return Path(s).expanduser().resolve()


def find_map_file(maps_dir: Path, name: str) -> Path | None:
    """Find `<name>.map` case-insensitively inside maps_dir."""
    exact = maps_dir / f"{name}.map"
    if exact.is_file():
        return exact
    target = f"{name}.map".lower()
    try:
        for entry in maps_dir.iterdir():
            if entry.is_file() and entry.name.lower() == target:
                return entry
    except OSError:
        return None
    return None


def resolve_maps_dir(folder: Path) -> tuple[Path, list[Path]]:
    """Accept either the `maps/` folder directly OR an extracted Xbox game root containing `maps/`.

    Returns `(effective_maps_dir, found_iso_files)`.
    """
    try:
        entries = list(folder.iterdir())
    except OSError:
        return folder, []

    if any(e.is_file() and e.suffix.lower() == ".map" for e in entries):
        return folder, []

    for sub in entries:
        if sub.is_dir() and sub.name.lower() == "maps":
            try:
                if any(f.is_file() and f.suffix.lower() == ".map" for f in sub.iterdir()):
                    return sub, []
            except OSError:
                pass

    isos = [e for e in entries if e.is_file() and e.suffix.lower() in (".iso", ".xiso")]
    return folder, isos


def prompt_maps_dir() -> Path:
    print()
    print("Where are your original Xbox Halo: Combat Evolved .map files?")
    print("(Tip: you can drag and drop the 'maps' folder right into this window and press Enter.)")
    while True:
        raw = input("Maps folder path: ").strip()
        if not raw:
            print("Please enter a folder path (or press Ctrl+C to quit).")
            continue
        p = clean_user_path(raw)
        if not p.is_dir():
            print(f"That folder does not exist: {p}")
            continue
        return p


def prompt_mode() -> str:
    print()
    print("Which maps do you want to convert?")
    print("  1) Multiplayer only  (faster, ~45 MB)  - ui + all 6 MP maps (Battle Creek, Blood Gulch, Hang 'Em High, Chill Out, Wizard, Damnation)")
    print("  2) Campaign + MP     (larger, ~180 MB) - adds Pillar of Autumn, Halo, Silent Cartographer")
    while True:
        choice = input("Choose 1 or 2 [1]: ").strip().lower()
        if choice in ("", "1", "mp"):
            return "mp"
        if choice in ("2", "all", "full"):
            return "all"
        print("Please type 1 or 2.")


def run_cmd(cmd: list[str], cwd: Path | None = None) -> None:
    pretty = " ".join(cmd)
    print(f"  > {pretty}")
    res = subprocess.run(cmd, cwd=str(cwd or ROOT))
    if res.returncode != 0:
        raise RuntimeError(f"Command failed (exit code {res.returncode}): {pretty}")


def cook_maps(cook_bin: Path, maps_files: dict[str, Path], out_dir: Path, mode: str) -> None:
    packs_dir = out_dir / "packs"
    packs_dir.mkdir(parents=True, exist_ok=True)

    # 1. Menu UI pack (ui.hpak, sounds.hbnk, music.hstr)
    print_header("Converting menu UI pack (ui)")
    ui_out = packs_dir / "ui"
    ui_out.mkdir(parents=True, exist_ok=True)
    run_cmd([str(cook_bin), str(maps_files["ui"]), "--out", str(ui_out)])

    # 2. Shared HUD atlas (uses sibling ui.map automatically when in the same folder)
    print_header("Converting visor HUD pack (hud.hpak)")
    run_cmd([str(cook_bin), str(maps_files["bloodgulch"]), "--hud", "--out", str(ui_out)])

    # 3. Shared first-person weapon & hands pack (bloodgulch has all 8 supported weapons)
    print_header("Converting first-person weapons pack (fp_weapons.hpak)")
    run_cmd([str(cook_bin), str(maps_files["bloodgulch"]), "--fp", "--out", str(ui_out)])

    # 4. Multiplayer maps
    for name in MP_MAPS:
        print_header(f"Converting multiplayer map: {name}")
        m_out = packs_dir / name
        m_out.mkdir(parents=True, exist_ok=True)
        run_cmd([str(cook_bin), str(maps_files[name]), "--out", str(m_out)])
        run_cmd([str(cook_bin), str(maps_files[name]), "--props", "--out", str(m_out)])

    # 4b. Standalone sliced Firefight arena (packs/ff_halo/) whenever a30.map is present
    if "a30" in maps_files:
        print_header("Converting Firefight arena: ff_halo")
        ff_out = packs_dir / "ff_halo"
        ff_out.mkdir(parents=True, exist_ok=True)
        run_cmd([str(cook_bin), str(maps_files["a30"]), "--firefight-halo", "--out", str(ff_out)])

    # 4c. Standalone sliced Flood Firefight arena (packs/ff_spark/) whenever c10.map is present
    if "c10" in maps_files:
        print_header("Converting Flood Firefight arena: ff_spark")
        ff_out = packs_dir / "ff_spark"
        ff_out.mkdir(parents=True, exist_ok=True)
        run_cmd([str(cook_bin), str(maps_files["c10"]), "--firefight-spark", "--out", str(ff_out)])

    # 5. Optional Campaign maps
    if mode == "all":
        for name, extra_bsps in CAMPAIGN_MAPS:
            print_header(f"Converting campaign mission: {name}")
            m_out = packs_dir / name
            m_out.mkdir(parents=True, exist_ok=True)
            run_cmd([str(cook_bin), str(maps_files[name]), "--all-bsps", "--out", str(m_out)])
            for bsp in extra_bsps:
                run_cmd([str(cook_bin), str(maps_files[name]), "--bsp", str(bsp), "--out", str(m_out)])
            run_cmd([str(cook_bin), str(maps_files[name]), "--props", "--out", str(m_out)])
            run_cmd([str(cook_bin), str(maps_files[name]), "--scripts", "--out", str(m_out)])


def auto_find_halo_cook() -> Path | None:
    """Look for a prebuilt halo-cook binary next to the repo/bundle or on PATH (zero Rust needed)."""
    exe = "halo-cook.exe" if platform.system() == "Windows" else "halo-cook"
    candidates = [
        ROOT / exe,
        ROOT / "bin" / exe,
        ROOT / "dist" / exe,
        ROOT / "target" / "cook-only" / "release" / exe,
    ]
    for folder in (ROOT, ROOT / "bin", ROOT / "releases"):
        if folder.is_dir():
            pats = ("halo-standalone-cook-*.exe", "halo-cook-*.exe") if platform.system() == "Windows" else ("halo-standalone-cook-*", "halo-cook-*")
            for pat in pats:
                for match in sorted(folder.glob(pat), reverse=True):
                    if match.is_file() and not match.name.endswith((".zip", ".tar.gz", ".sha256")):
                        candidates.append(match)
    on_path = shutil.which("halo-cook")
    if on_path:
        candidates.append(Path(on_path))
    for cand in candidates:
        if cand.is_file():
            if platform.system() != "Windows":
                try:
                    mode = cand.stat().st_mode
                    if (mode & 0o111) == 0:
                        cand.chmod(mode | 0o755)
                except OSError:
                    pass
            return cand
    return None


def find_extract_xiso() -> Path | None:
    """Locate extract-xiso (bundled next to setup, in Downloads, or on PATH)."""
    exe = "extract-xiso.exe" if platform.system() == "Windows" else "extract-xiso"
    candidates = [
        ROOT / exe,
        ROOT / "bin" / exe,
        Path.home() / "Downloads" / exe,
    ]
    on_path = shutil.which("extract-xiso")
    if on_path:
        candidates.append(Path(on_path))
    for cand in candidates:
        if cand.is_file():
            if platform.system() != "Windows":
                try:
                    mode = cand.stat().st_mode
                    if (mode & 0o111) == 0:
                        cand.chmod(mode | 0o755)
                except OSError:
                    pass
            return cand
    return None


def extract_iso(iso_path: Path, dest_dir: Path, log_fn=None) -> Path:
    """Extract an original Xbox Halo CE .iso/.xiso using extract-xiso and return its maps/ folder."""
    xiso = find_extract_xiso()
    if xiso is None:
        raise RuntimeError(
            "extract-xiso was not found. Download it from "
            "https://github.com/XboxDev/extract-xiso/releases, put it next to this folder "
            "(or in Downloads / PATH), and try again."
        )
    dest_dir.mkdir(parents=True, exist_ok=True)
    cmd = [str(xiso), "-x", str(iso_path), "-d", str(dest_dir)]
    msg = "  > " + " ".join(cmd)
    if log_fn:
        log_fn(msg)
    else:
        print(msg)
    proc = subprocess.Popen(cmd, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True)
    assert proc.stdout is not None
    for line in proc.stdout:
        line = line.rstrip()
        if log_fn:
            log_fn(line)
        else:
            print(line)
    rc = proc.wait()
    if rc != 0:
        raise RuntimeError(f"extract-xiso failed (exit code {rc}) on {iso_path.name}")
    maps_dir, _ = resolve_maps_dir(dest_dir)
    if not any(e.is_file() and e.suffix.lower() == ".map" for e in maps_dir.iterdir()):
        # Check one level deeper (some ISOs nest inside a subfolder)
        for sub in dest_dir.iterdir():
            if sub.is_dir():
                cand, _ = resolve_maps_dir(sub)
                if cand.is_dir() and any(f.is_file() and f.suffix.lower() == ".map" for f in cand.iterdir()):
                    return cand
        raise RuntimeError(f"Extracted {iso_path.name}, but could not find any .map files inside {dest_dir}")
    return maps_dir


def auto_find_eboot() -> Path | None:
    """Look for a prebuilt EBOOT.PBP or halo-handheld-*-psp.zip next to the repo."""
    for cand in (
        ROOT / "EBOOT.PBP",
        ROOT / "dist" / "EBOOT.PBP",
    ):
        if cand.is_file():
            return cand
    for folder in (ROOT, ROOT / "releases", ROOT / "dist"):
        if folder.is_dir():
            zips = sorted(folder.glob("halo-handheld-*-psp.zip"), reverse=True)
            if zips:
                return zips[0]
    return None


def install_prebuilt_eboot(src: Path, out_dir: Path) -> Path:
    """Copy a prebuilt EBOOT.PBP (or extract it from a halo-handheld-*-psp.zip) into out_dir."""
    out_dir.mkdir(parents=True, exist_ok=True)
    dst = out_dir / "EBOOT.PBP"
    if src.suffix.lower() == ".zip":
        with zipfile.ZipFile(src, "r") as zf:
            members = [m for m in zf.namelist() if m.endswith("EBOOT.PBP")]
            if not members:
                raise RuntimeError(f"No EBOOT.PBP found inside zip: {src}")
            with zf.open(members[0]) as fin, dst.open("wb") as fout:
                shutil.copyfileobj(fin, fout)
        print(f"  Extracted {members[0]} from {src.name} -> {dst}")
    else:
        if not src.is_file():
            raise RuntimeError(f"Prebuilt EBOOT.PBP not found: {src}")
        shutil.copy2(src, dst)
        print(f"  Copied prebuilt EBOOT.PBP -> {dst}")
    return dst


def build_halo_cook_isolated() -> Path:
    """Build halo-cook in a tiny temporary workspace with ZERO rust-psp / PSPDEV dependency."""
    target_dir = ROOT / "target" / "cook-only"
    with tempfile.TemporaryDirectory(prefix="halo-cook-") as tmp:
        ws = Path(tmp)
        crates_dir = ws / "crates"
        crates_dir.mkdir(parents=True)
        for name in ("pack-format", "halo-tags", "halo-cook"):
            shutil.copytree(ROOT / "crates" / name, crates_dir / name)
        (ws / "Cargo.toml").write_text(
            '[workspace]\n'
            'resolver = "2"\n'
            'members = ["crates/pack-format", "crates/halo-tags", "crates/halo-cook"]\n\n'
            '[workspace.package]\n'
            'edition = "2021"\n'
            'license = "AGPL-3.0-only"\n'
            'publish = false\n\n'
            '[workspace.dependencies]\n'
            'bytemuck = { version = "1.25", default-features = false, features = ["derive"] }\n'
            'miniz_oxide = { version = "0.9", default-features = false, features = ["with-alloc"] }\n'
            'pack-format = { path = "crates/pack-format" }\n'
            'halo-tags = { path = "crates/halo-tags" }\n',
            encoding="utf-8",
        )
        env = os.environ.copy()
        env["CARGO_TARGET_DIR"] = str(target_dir)
        print("  > cargo build --release -p halo-cook  (isolated host build, skips rust-psp)")
        res = subprocess.run(["cargo", "build", "--release", "-p", "halo-cook"], cwd=ws, env=env)
        if res.returncode != 0:
            raise RuntimeError("Command failed while building halo-cook (exit code %d)." % res.returncode)
    cook_bin = target_dir / "release" / "halo-cook"
    if platform.system() == "Windows":
        cook_bin = cook_bin.with_suffix(".exe")
    if not cook_bin.is_file():
        raise RuntimeError(f"Expected built halo-cook at {cook_bin}, but it was not found.")
    return cook_bin


def build_eboot(out_dir: Path) -> Path:
    print_header("Building PSP game file (EBOOT.PBP)")
    if platform.system() == "Windows":
        raise RuntimeError(
            "Building EBOOT.PBP requires macOS, Linux, or Windows WSL2 (Ubuntu).\n"
            "See docs/HOW_TO_BUILD.md for the easy WSL2 steps."
        )
    run_cmd([str(ROOT / "tools" / "build-eboot.sh")], cwd=ROOT)
    built = ROOT / "target" / "mipsel-sony-psp" / "release" / "EBOOT.PBP"
    if not built.is_file():
        raise RuntimeError(f"Expected built EBOOT.PBP at {built}, but it was not found.")
    out_dir.mkdir(parents=True, exist_ok=True)
    dst = out_dir / "EBOOT.PBP"
    shutil.copy2(built, dst)
    print(f"  Copied EBOOT.PBP -> {dst}")
    return dst


def dir_size_mb(path: Path) -> float:
    total = 0
    for root, _, files in os.walk(path):
        for fname in files:
            try:
                total += (Path(root) / fname).stat().st_size
            except OSError:
                pass
    return total / (1024.0 * 1024.0)


def detect_psp_volumes() -> list[Path]:
    found: list[Path] = []
    if platform.system() == "Darwin":
        vols = Path("/Volumes")
        if vols.is_dir():
            for entry in sorted(vols.iterdir()):
                if entry.is_dir() and "PSP" in entry.name.upper():
                    if (entry / "PSP").is_dir():
                        found.append(entry)
    return found


def copy_to_psp(src_halo_dir: Path, psp_root: Path) -> Path:
    dst = psp_root / "PSP" / "GAME" / "HALO"
    print_header(f"Copying game to PSP: {dst}")
    dst.mkdir(parents=True, exist_ok=True)
    for item in src_halo_dir.iterdir():
        target = dst / item.name
        if item.is_dir():
            shutil.copytree(item, target, dirs_exist_ok=True)
        else:
            shutil.copy2(item, target)
    try:
        subprocess.run(["sync"], check=False)
    except FileNotFoundError:
        pass
    print("  Done! You can safely eject your PSP now.")
    return dst


def parse_args() -> argparse.Namespace:
    p = argparse.ArgumentParser(
        description="Convert your legal Xbox Halo CE .map files and build EBOOT.PBP for PSP."
    )
    p.add_argument("--maps", type=str, help="Folder containing your original Xbox Halo CE .map files")
    p.add_argument(
        "--mode",
        choices=["mp", "all"],
        help="mp = multiplayer only (faster), all = campaign + multiplayer",
    )
    p.add_argument(
        "--out",
        type=str,
        default=str(DEFAULT_OUT),
        help="Output HALO folder (default: dist/HALO)",
    )
    p.add_argument(
        "--packs-only",
        action="store_true",
        help="Only convert .map files into packs/ (skip EBOOT.PBP completely)",
    )
    p.add_argument(
        "--eboot",
        type=str,
        help="Path to a prebuilt EBOOT.PBP or halo-handheld-*-psp.zip (skips cargo-psp & PSPDEV)",
    )
    p.add_argument(
        "--cook-bin",
        type=str,
        help="Path to a prebuilt halo-cook binary (skips Rust completely)",
    )
    p.add_argument(
        "--build-eboot",
        action="store_true",
        help="Force building EBOOT.PBP from source (requires cargo-psp)",
    )
    p.add_argument(
        "--master",
        type=str,
        help="Optional server browser address (e.g. myserver.example.com:27450) to save in master.txt",
    )
    p.add_argument(
        "--copy-to",
        type=str,
        help="Optional PSP Memory Stick root folder (copies to <PATH>/PSP/GAME/HALO)",
    )
    p.add_argument(
        "--check-only",
        action="store_true",
        help="Only check installed tools and verify .map files (do not build anything)",
    )
    return p.parse_args()


def main() -> int:
    args = parse_args()
    print_header("Halo Handheld (PSP) - Easy Setup")
    print("This tool uses YOUR OWN legal original Xbox Halo: Combat Evolved .map files")
    print("to build a playable PSP folder. Nothing copyrighted is downloaded or included.")

    prebuilt_eboot: Path | None = None
    if not args.packs_only and not args.build_eboot:
        if args.eboot:
            prebuilt_eboot = clean_user_path(args.eboot)
            if not prebuilt_eboot.is_file():
                print(f"\nError: --eboot file does not exist: {prebuilt_eboot}")
                return 1
        else:
            prebuilt_eboot = auto_find_eboot()

    prebuilt_cook: Path | None = None
    if args.cook_bin:
        prebuilt_cook = clean_user_path(args.cook_bin)
        if not prebuilt_cook.is_file():
            print(f"\nError: --cook-bin file does not exist: {prebuilt_cook}")
            return 1
    else:
        prebuilt_cook = auto_find_halo_cook()

    need_compile_eboot = (not args.packs_only) and (prebuilt_eboot is None)
    need_compile_cook = prebuilt_cook is None
    need_eboot = not args.packs_only

    # 1. Check required tools
    missing = check_tools(need_eboot=need_compile_eboot, need_cook=need_compile_cook)
    if missing:
        print_header("Missing Build Tools")
        print("Before running setup, please install these free tools:\n")
        for idx, item in enumerate(missing, 1):
            print(f"{idx}. {item}\n")
        print("Tip: Download the prebuilt Setup zip from GitHub Releases (includes halo-cook + EBOOT.PBP)")
        print("     to skip Rust, cargo-psp, and PSPDEV completely!")
        print("Full guide: docs/HOW_TO_BUILD.md")
        return 1
    if prebuilt_cook is not None:
        print(f"\n[OK] Using prebuilt halo-cook ({prebuilt_cook.name}) — skipping Rust build!")
    if prebuilt_eboot is not None:
        print(f"[OK] Using prebuilt EBOOT.PBP ({prebuilt_eboot.name}) — skipping cargo-psp & PSPDEV!")
    print("\n[OK] Ready to convert your maps.")

    # 2. Choose mode (mp vs all)
    if args.mode:
        mode = args.mode
    elif args.check_only:
        mode = "mp"
    elif sys.stdin.isatty():
        mode = prompt_mode()
    else:
        mode = "mp"

    required_names = REQUIRED_MAPS_ALL if mode == "all" else REQUIRED_MAPS_MP

    # 3. Locate and verify .map files
    if args.maps:
        maps_dir = clean_user_path(args.maps)
    elif sys.stdin.isatty():
        maps_dir = prompt_maps_dir()
    else:
        print("\nError: please pass --maps /path/to/your/maps")
        return 1

    if not maps_dir.exists():
        print(f"\nError: path does not exist: {maps_dir}")
        return 1

    iso_to_extract: Path | None = None
    if maps_dir.is_file() and maps_dir.suffix.lower() in (".iso", ".xiso"):
        iso_to_extract = maps_dir
    elif maps_dir.is_dir():
        maps_dir, isos = resolve_maps_dir(maps_dir)
        if isos:
            iso_to_extract = isos[0]
    else:
        print(f"\nError: expected a maps/ folder or Xbox .iso/.xiso file: {maps_dir}")
        return 1

    if iso_to_extract is not None:
        xiso = find_extract_xiso()
        if xiso is None:
            print(f"\nFound Xbox ISO file ({iso_to_extract.name}) — extract-xiso not found!")
            print("Download extract-xiso from https://github.com/XboxDev/extract-xiso/releases,")
            print(f"or unpack it yourself with:\n  extract-xiso -x \"{iso_to_extract}\"")
            return 1
        print_header(f"Extracting Xbox ISO: {iso_to_extract.name}")
        extract_dest = clean_user_path(args.out).parent / "_extracted_iso"
        try:
            maps_dir = extract_iso(iso_to_extract, extract_dest)
        except RuntimeError as exc:
            print(f"\nERROR: {exc}")
            return 1

    print_header(f"Checking your .map files ({maps_dir})")
    maps_files: dict[str, Path] = {}
    problems: list[str] = []
    for name in required_names:
        found = find_map_file(maps_dir, name)
        if found is None:
            problems.append(f"  - MISSING: {name}.map")
            continue
        ok, reason = check_map_header(found)
        if not ok:
            problems.append(f"  - INVALID: {found.name} ({reason})")
            continue
        print(f"  [OK] {found.name}")
        maps_files[name] = found

    # Optional Flood Firefight source maps (`c10.map` + sibling `c20.map` for Flood Carrier)
    for opt_name in ("c10", "c20"):
        if opt_name in maps_files:
            continue
        found = find_map_file(maps_dir, opt_name)
        if found is not None:
            ok, _ = check_map_header(found)
            if ok:
                print(f"  [OK] {found.name} (optional Flood Firefight)")
                maps_files[opt_name] = found

    if problems:
        print("\nSome required map files are missing or not compatible:")
        for line in problems:
            print(line)
        print("\nMake sure you copied the .map files from your original Xbox Halo CE disc/backup")
        print("(version 5), NOT the PC version (version 7). See docs/HOW_TO_BUILD.md for help.")
        return 1

    if args.check_only:
        print("\n[OK] Check complete! Everything looks ready to build.")
        return 0

    out_dir = clean_user_path(args.out)

    # 4. Use prebuilt halo-cook when available (zero Rust!), else build isolated
    try:
        if prebuilt_cook is not None:
            print_header(f"Using prebuilt asset converter ({prebuilt_cook.name})")
            cook_bin = prebuilt_cook
        else:
            print_header("Building asset converter (halo-cook)")
            print("The first build takes ~15-60 seconds. Please wait...")
            cook_bin = build_halo_cook_isolated()
        cook_maps(cook_bin, maps_files, out_dir, mode)

        # 5. Copy prebuilt EBOOT.PBP (preferred, zero cargo-psp/PSPDEV) or build from source
        if need_eboot:
            if prebuilt_eboot is not None:
                print_header("Adding prebuilt EBOOT.PBP")
                install_prebuilt_eboot(prebuilt_eboot, out_dir)
            else:
                build_eboot(out_dir)

        # 6. Copy ERROR_CODES.txt reference into the game folder alongside EBOOT.PBP
        for err_src in (ROOT / "ERROR_CODES.txt", ROOT / "docs" / "ERROR_CODES.txt"):
            if err_src.is_file():
                out_dir.mkdir(parents=True, exist_ok=True)
                shutil.copy2(err_src, out_dir / "ERROR_CODES.txt")
                break

        # 7. Optional master.txt for server browser
        if args.master:
            out_dir.mkdir(parents=True, exist_ok=True)
            (out_dir / "master.txt").write_text(args.master.strip() + "\n", encoding="utf-8")
            print(f"\n  Saved server browser address -> {out_dir / 'master.txt'}")
    except RuntimeError as exc:
        print(f"\nERROR: {exc}")
        print("See docs/HOW_TO_BUILD.md for common fixes.")
        return 1

    # 7. Summary
    print_header("All Done!")
    total_mb = dir_size_mb(out_dir)
    print(f"Your ready-to-play folder is here:\n  {out_dir}  ({total_mb:.1f} MB)\n")
    if need_eboot:
        print("How to play:")
        print("  - On a real PSP (2000/3000/Go with custom firmware):")
        print("      Copy the whole 'HALO' folder to:  PSP/GAME/HALO")
        print("      (Make sure 64 MB RAM / High Memory mode is enabled in your CFW.)")
        print("  - On PPSSPP (emulator):")
        print("      Copy the whole 'HALO' folder to PPSSPP's  PSP/GAME/HALO  folder,")
        print("      then launch 'Halo Handheld' from PPSSPP.")
    else:
        print("Your server/asset packs are in:")
        print(f"  {out_dir / 'packs'}")

    # 8. Optional copy to PSP
    if args.copy_to:
        copy_to_psp(out_dir, clean_user_path(args.copy_to))
    elif need_eboot and sys.stdin.isatty():
        psps = detect_psp_volumes()
        if psps:
            print(f"\nDetected PSP Memory Stick: {psps[0]}")
            ans = input("Copy the HALO folder to this PSP now? [y/N]: ").strip().lower()
            if ans in ("y", "yes"):
                copy_to_psp(out_dir, psps[0])

    return 0


if __name__ == "__main__":
    raise SystemExit(main())
