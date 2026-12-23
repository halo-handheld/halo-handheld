#!/usr/bin/env python3
"""Guarded release cutter & sanitized release-notes extractor for Halo Handheld.

Versioning Convention (AGENTS.md Rule 15):
  - Patch (`1.1.1`): small bug fixes / tuning, wire-compatible when possible
  - Minor (`1.1.0`, `1.2.0`): new maps, cosmetics, features, or breaking net/sim updates (`--breaking`)
  - Phase (`BETA 1.0.0`, `RELEASE 1.0.0`): major milestone transitions

Usage:
  python3 tools/release.py ALPHA 1.1.0 --breaking --dry-run
  python3 tools/release.py ALPHA 1.1.0 --breaking
  python3 tools/release.py --extract-notes alpha-v1.1.0
  python3 tools/release.py --verify-tag alpha-v1.1.0
  python3 tools/release.py --build-bundle alpha-v1.1.0 --bundle-label macos-arm64 --bundle-eboot dist/EBOOT.PBP --bundle-cook target/cook-only/release/halo-cook --bundle-out dist/halo-handheld-installer-alpha-v1.1.0-macos-arm64.zip
"""
from __future__ import annotations

import argparse
import datetime
import glob
import hashlib
import os
import platform
import re
import shutil
import stat
import subprocess
import sys
import zipfile
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
CONTENT_RS = ROOT / "crates" / "halo-net" / "src" / "lobby" / "content.rs"
LOBBY_RS = ROOT / "crates" / "halo-net" / "src" / "lobby.rs"
CHANGELOG = ROOT / "CHANGELOG.md"
DOCKERFILE = ROOT / "deploy" / "Dockerfile.server"
GROUP_VARS = ROOT / "deploy" / "ansible" / "group_vars" / "all.yml"
HOST_VARS_DIR = ROOT / "deploy" / "ansible" / "host_vars"

SECTIONS = ("### New features:", "### Improvements:", "### Bug fixes:")

# Ops/internal keywords that must NEVER appear in public GitHub or Discord release notes.
PRIVATE_KEYWORDS = (
    "ansible",
    "grafana",
    "loki",
    "prometheus",
    "monitoring",
    "metrics",
    "playbook",
    "vps",
    "nanode",
    "linode",
    "halo-us-east",
    "halo-eu-west",
    "deploy/",
    "secrets.yml",
    "dockerfile",
    "docker",
    "ci/cd",
    "workflow",
    "webhook",
    "uncommitted",
)


def parse_semver(raw: str) -> tuple[int, int, int]:
    parts = raw.strip().split(".")
    if len(parts) != 3 or not all(p.isdigit() for p in parts):
        raise ValueError(f"Expected MAJOR.MINOR.PATCH, got {raw!r}")
    nums = tuple(int(p) for p in parts)
    if any(n < 0 or n > 255 for n in nums):
        raise ValueError(f"Version components must be 0..=255, got {raw!r}")
    return nums  # type: ignore[return-value]


def format_tag(phase: str, major: int, minor: int, patch: int) -> str:
    if phase == "RELEASE":
        return f"v{major}.{minor}.{patch}"
    return f"{phase.lower()}-v{major}.{minor}.{patch}"


def format_display(phase: str, major: int, minor: int, patch: int) -> str:
    if phase == "RELEASE":
        return f"{major}.{minor}.{patch}"
    return f"{phase} {major}.{minor}.{patch}"


def read_stamped_version() -> tuple[str, int, int, int, int]:
    content = CONTENT_RS.read_text(encoding="utf-8")
    m = re.search(
        r"pub const GAME_VERSION:\s*GameVersion\s*=\s*GameVersion\s*\{([^}]*)\};",
        content,
    )
    if not m:
        raise RuntimeError(f"Could not read GAME_VERSION from {CONTENT_RS}")
    body = m.group(1)
    phase = re.search(r"phase:\s*ReleasePhase::(\w+)", body).group(1).upper()
    major = int(re.search(r"major:\s*(\d+)", body).group(1))
    minor = int(re.search(r"minor:\s*(\d+)", body).group(1))
    patch = int(re.search(r"patch:\s*(\d+)", body).group(1))
    lobby = LOBBY_RS.read_text(encoding="utf-8")
    sim = int(re.search(r"pub const SIMULATION_REVISION:\s*u32\s*=\s*(\d+);", lobby).group(1))
    return phase, major, minor, patch, sim


def sanitize_bullet(line: str) -> str | None:
    """Strip internal file paths, commit hashes, and drop ops-only bullets."""
    low = line.lower()
    if any(kw in low for kw in PRIVATE_KEYWORDS):
        return None
    # Strip trailing parenthetical commit hashes / repo file paths like (`a9c0788`, `crates/...`)
    cleaned = re.sub(
        r"\s*\((?:`[0-9a-f]{7,40}`|`[^`]*(?:/|\.rs|\.py|\.yml|\.yaml|\.md)`|,\s*|uncommitted)+\)",
        "",
        line,
        flags=re.IGNORECASE,
    )
    # Strip internal `; note: ...` clauses inside parentheticals
    cleaned = re.sub(r";\s*note:[^)]+", "", cleaned, flags=re.IGNORECASE)
    # Strip standalone inline backticked commit hashes or repo paths
    cleaned = re.sub(r"`(?:crates|deploy|tools)/[^`]+`", "", cleaned)
    cleaned = re.sub(r"\s*\(`?[0-9a-f]{7,12}`?\)", "", cleaned)
    cleaned = re.sub(r"\s+\(\s*,?\s*\)", "", cleaned)
    cleaned = re.sub(r"\s{2,}", " ", cleaned).strip()
    if cleaned in ("-", "- "):
        return None
    return cleaned


def extract_section_block(changelog_text: str, heading_match: str) -> str | None:
    lines = changelog_text.splitlines()
    start = None
    for i, line in enumerate(lines):
        if line.startswith("## [") and heading_match.lower() in line.lower():
            start = i
            break
    if start is None:
        return None
    end = len(lines)
    for j in range(start + 1, len(lines)):
        if lines[j].startswith("## [") or lines[j].strip() == "---":
            end = j
            break
    return "\n".join(lines[start:end])


def sanitize_changelog_block(block: str) -> str:
    """Produce strictly player-facing 3-section release notes (Bug fixes / New features / Improvements)."""
    buckets: dict[str, list[str]] = {sec: [] for sec in SECTIONS}
    cur: str | None = None
    for raw in block.splitlines():
        s = raw.strip()
        if s in buckets:
            cur = s
            continue
        if cur and s.startswith("- "):
            clean = sanitize_bullet(s)
            if clean:
                buckets[cur].append(clean)
    out_lines: list[str] = []
    for sec in SECTIONS:
        out_lines.append(sec)
        if buckets[sec]:
            out_lines.extend(buckets[sec])
        else:
            out_lines.append("- None.")
        out_lines.append("")
    return "\n".join(out_lines).rstrip() + "\n"


def tag_to_heading_needle(tag: str) -> str:
    t = tag.strip()
    if t.lower().startswith("alpha-v"):
        return f"[ALPHA {t[7:]}]"
    if t.lower().startswith("beta-v"):
        return f"[BETA {t[6:]}]"
    if t.lower().startswith("v"):
        return f"[{t[1:]}]"
    return f"[{t}]"


def cmd_extract_notes(tag: str) -> int:
    text = CHANGELOG.read_text(encoding="utf-8")
    needle = tag_to_heading_needle(tag)
    block = extract_section_block(text, needle)
    if block is None:
        # Fallback to [Unreleased] if tag isn't rolled yet (e.g. previewing before cut)
        block = extract_section_block(text, "[Unreleased]")
    if block is None:
        print(f"ERROR: Could not find {needle} or [Unreleased] in {CHANGELOG}", file=sys.stderr)
        return 1
    sys.stdout.write(sanitize_changelog_block(block))
    return 0


def cmd_verify_tag(tag: str) -> int:
    phase, maj, min_, pat, sim = read_stamped_version()
    expected = format_tag(phase, maj, min_, pat)
    if tag.strip() != expected:
        print(
            f"ERROR: Git tag {tag!r} does not match stamped GAME_VERSION ({expected}, sim={sim})!",
            file=sys.stderr,
        )
        return 1
    print(f"OK: tag {tag} matches GAME_VERSION ({format_display(phase, maj, min_, pat)}, sim={sim})")
    return 0


def roll_changelog(display: str, tag: str, sim: int, breaking: bool) -> str:
    text = CHANGELOG.read_text(encoding="utf-8")
    unrel_m = re.search(r"## \[Unreleased\]\n(.*?)(?=\n---|\n## \[|\Z)", text, flags=re.DOTALL)
    if not unrel_m:
        raise RuntimeError("Could not find `## [Unreleased]` section in CHANGELOG.md")
    body = unrel_m.group(1)
    # Strip any italic target hint line right under ## [Unreleased]
    body_lines = [
        ln for ln in body.splitlines()
        if not ln.strip().startswith("*Target:")
    ]
    clean_body = "\n".join(body_lines).strip()
    if not any(ln.strip().startswith("- ") for ln in body_lines):
        raise RuntimeError("CHANGELOG.md `## [Unreleased]` has no bullets to release!")

    today = datetime.date.today().isoformat()
    compat_note = "breaking wire/sim cut" if breaking else "wire-compatible"
    fresh_unreleased = (
        "## [Unreleased]\n\n"
        "### Bug fixes:\n\n"
        "### New features:\n\n"
        "### Improvements:\n\n"
        "---\n\n"
        f"## [{display}] — {today}\n"
        f"*Tag: `{tag}` | `SIMULATION_REVISION = {sim}` ({compat_note})*\n\n"
        f"{clean_body}"
    )
    return text[: unrel_m.start()] + fresh_unreleased + text[unrel_m.end() :]


def update_deploy_versions(phase: str, maj: int, min_: int, pat: int, breaking: bool) -> None:
    img_ver = f"{phase.lower()}-{maj}.{min_}.{pat}" if phase != "RELEASE" else f"{maj}.{min_}.{pat}"
    cli_ver = f"{phase}:{maj}.{min_}.{pat}"
    if DOCKERFILE.is_file():
        df = DOCKERFILE.read_text(encoding="utf-8")
        df = re.sub(
            r'org\.opencontainers\.image\.version="[^"]+"',
            f'org.opencontainers.image.version="{img_ver}"',
            df,
        )
        DOCKERFILE.write_text(df, encoding="utf-8")
    if GROUP_VARS.is_file():
        gv = GROUP_VARS.read_text(encoding="utf-8")
        gv = re.sub(
            r'halo_server_image:\s*"halo-server:[^"]+"',
            f'halo_server_image: "halo-server:{img_ver}"',
            gv,
        )
        if breaking:
            gv = re.sub(r'require_version:\s*"[^"]+"', f'require_version: "{cli_ver}"', gv)
        GROUP_VARS.write_text(gv, encoding="utf-8")
    if breaking and HOST_VARS_DIR.is_dir():
        for hp in sorted(HOST_VARS_DIR.glob("*.yml")):
            hv = hp.read_text(encoding="utf-8")
            hv2 = re.sub(r'require_version:\s*"[^"]+"', f'require_version: "{cli_ver}"', hv)
            if hv2 != hv:
                hp.write_text(hv2, encoding="utf-8")


def sha256_file(path: Path) -> str:
    h = hashlib.sha256()
    with path.open("rb") as f:
        for chunk in iter(lambda: f.read(1024 * 1024), b""):
            h.update(chunk)
    return h.hexdigest()


def host_bundle_label() -> str:
    sys_name = platform.system()
    mach = platform.machine().lower()
    if sys_name == "Darwin":
        arch = "arm64" if "arm" in mach or "aarch64" in mach else "x64"
        return f"macos-{arch}"
    if sys_name == "Windows":
        return "windows-x64"
    arch = "arm64" if "aarch64" in mach or "arm64" in mach else "x64"
    return f"linux-{arch}"


def build_readme_setup(tag: str) -> bytes:
    return (
        f"Halo Handheld ({tag}) — Easy Setup (No Rust / PSPDEV Needed!)\n\n"
        "1. Double-click:\n"
        '     - Windows: "Setup Halo Handheld.bat" (requires Python 3)\n'
        '     - macOS:   "Setup Halo Handheld.command"\n'
        "     - Linux:   run ./setup-gui.sh\n"
        "2. Pick your original Xbox Halo CE maps/ folder (or Halo.iso if extract-xiso is installed).\n"
        "3. Click Build — outputs dist/HALO/ containing EBOOT.PBP + packs/.\n"
        "4. Copy the HALO folder to PSP/GAME/HALO on your PSP (2000/3000/Go) or PPSSPP!\n\n"
        "Updating later?\n"
        "  - Code/UI-only updates: replace PSP/GAME/HALO/EBOOT.PBP.\n"
        "  - New maps/weapons/SFX updates: re-run Setup to refresh packs/ AND replace EBOOT.PBP.\n"
    ).encode("utf-8")


def _zip_write_bytes(zf: zipfile.ZipFile, arcname: str, data: bytes, executable: bool) -> None:
    zi = zipfile.ZipInfo(arcname, date_time=(2026, 1, 1, 0, 0, 0))
    zi.compress_type = zipfile.ZIP_DEFLATED
    zi.create_system = 3  # Unix attributes for consistent permissions everywhere
    mode = (stat.S_IFREG | 0o755) if executable else (stat.S_IFREG | 0o644)
    zi.external_attr = mode << 16
    zf.writestr(zi, data, compress_type=zipfile.ZIP_DEFLATED, compresslevel=9)


def build_deterministic_setup_bundle(
    tag: str,
    label: str,
    eboot_path: Path,
    cook_bin_path: Path,
    out_zip: Path,
) -> str:
    """Create a reproducible, zero-toolchain Setup zip bundling EBOOT.PBP + updated halo-cook."""
    if not eboot_path.is_file() or eboot_path.stat().st_size == 0:
        raise RuntimeError(f"Missing or empty EBOOT.PBP: {eboot_path}")
    if not cook_bin_path.is_file() or cook_bin_path.stat().st_size == 0:
        raise RuntimeError(f"Missing or empty halo-cook binary: {cook_bin_path}")

    is_win = label.startswith("windows")
    cook_name = "halo-cook.exe" if is_win else "halo-cook"
    prefix = "Halo-Handheld-Setup"
    entries: list[tuple[str, bytes, bool]] = [
        (f"{prefix}/EBOOT.PBP", eboot_path.read_bytes(), False),
        (f"{prefix}/{cook_name}", cook_bin_path.read_bytes(), not is_win),
        (f"{prefix}/README-SETUP.txt", build_readme_setup(tag), False),
        (f"{prefix}/ERROR_CODES.txt", (ROOT / "docs" / "ERROR_CODES.txt").read_bytes(), False),
        (f"{prefix}/Setup Halo Handheld.bat", (ROOT / "Setup Halo Handheld.bat").read_bytes(), False),
        (f"{prefix}/Setup Halo Handheld.command", (ROOT / "Setup Halo Handheld.command").read_bytes(), True),
        (f"{prefix}/setup-gui.sh", (ROOT / "setup-gui.sh").read_bytes(), True),
        (f"{prefix}/setup.sh", (ROOT / "setup.sh").read_bytes(), True),
        (f"{prefix}/tools/setup_game.py", (ROOT / "tools" / "setup_game.py").read_bytes(), True),
        (f"{prefix}/tools/setup_gui.py", (ROOT / "tools" / "setup_gui.py").read_bytes(), True),
    ]
    entries.sort(key=lambda item: item[0])

    out_zip.parent.mkdir(parents=True, exist_ok=True)
    with zipfile.ZipFile(out_zip, "w", compression=zipfile.ZIP_DEFLATED, compresslevel=9) as zf:
        for arcname, data, executable in entries:
            _zip_write_bytes(zf, arcname, data, executable)
    return sha256_file(out_zip)


def build_local_release_bundles(tag: str, dist_dir: Path) -> None:
    """Build fresh EBOOT.PBP + isolated halo-cook and package the deterministic Setup zip locally."""
    tools_dir = str(ROOT / "tools")
    if tools_dir not in sys.path:
        sys.path.insert(0, tools_dir)
    import setup_game  # noqa: E402

    print("\n[release] Building fresh isolated halo-cook (Rule 16)...")
    cook_bin = setup_game.build_halo_cook_isolated()
    label = host_bundle_label()
    cook_ext = ".exe" if label.startswith("windows") else ""
    tagged_cook = dist_dir / f"halo-standalone-cook-{tag}-{label}{cook_ext}"
    shutil.copy2(cook_bin, tagged_cook)

    print("\n[release] Building fresh release EBOOT.PBP (MEMSIZE=1, profiler off)...")
    eboot_dst = dist_dir / "EBOOT.PBP"
    if platform.system() != "Windows":
        env = os.environ.copy()
        env["CARGO_BUILD_JOBS"] = "1"
        env["PATH"] = f"{Path.home() / '.cargo' / 'bin'}:{Path.home() / 'pspdev' / 'bin'}:{env.get('PATH', '')}"
        run([str(ROOT / "tools" / "build-eboot.sh"), "--release", "--no-default-features"], env=env)
        built_eboot = ROOT / "target" / "mipsel-sony-psp" / "release" / "EBOOT.PBP"
        shutil.copy2(built_eboot, eboot_dst)
    elif not eboot_dst.is_file():
        raise RuntimeError(f"Building EBOOT.PBP on Windows requires WSL2/CI (or pre-placed {eboot_dst}).")

    bundle_zip = dist_dir / f"halo-handheld-installer-{tag}-{label}.zip"
    digest = build_deterministic_setup_bundle(tag, label, eboot_dst, tagged_cook, bundle_zip)

    sums_path = dist_dir / f"SHA256SUMS-{tag}.txt"
    sum_lines = [
        f"{sha256_file(eboot_dst)}  {eboot_dst.name}",
        f"{sha256_file(tagged_cook)}  {tagged_cook.name}",
        f"{digest}  {bundle_zip.name}",
    ]
    sums_path.write_text("\n".join(sum_lines) + "\n", encoding="utf-8")
    print(f"[release] Deterministic bundle ready: {bundle_zip} (SHA256={digest[:16]}...)")
    print(f"[release] Checksums saved to: {sums_path}")


def run(cmd: list[str], env: dict[str, str] | None = None) -> None:
    print("+", " ".join(cmd))
    subprocess.run(cmd, cwd=ROOT, env=env, check=True)


def main() -> int:
    ap = argparse.ArgumentParser(description="Cut a versioned Halo Handheld release cleanly.")
    ap.add_argument("phase", nargs="?", choices=["ALPHA", "BETA", "RELEASE"])
    ap.add_argument("version", nargs="?", help="MAJOR.MINOR.PATCH (each 0..=255)")
    ap.add_argument("--breaking", action="store_true", help="Bump MIN_COMPAT_VERSION + SIMULATION_REVISION")
    ap.add_argument("--dry-run", action="store_true", help="Preview changes and sanitized notes without editing/tagging")
    ap.add_argument("--allow-dirty", action="store_true", help="Allow cutting from a dirty git working tree")
    ap.add_argument("--skip-tests", action="store_true", help="Skip `cargo test --locked` preflight")
    ap.add_argument("--skip-bundle", action="store_true", help="Skip local deterministic Setup bundle build (EBOOT.PBP + halo-cook)")
    ap.add_argument("--extract-notes", metavar="TAG", help="Print sanitized 3-section release notes for TAG")
    ap.add_argument("--verify-tag", metavar="TAG", help="Verify TAG matches stamped GAME_VERSION")
    ap.add_argument("--build-bundle", metavar="TAG", help="Build a deterministic zero-toolchain Setup zip (used by both local cuts and CI)")
    ap.add_argument("--bundle-label", help="Platform label for --build-bundle (e.g. macos-arm64, linux-x64, windows-x64)")
    ap.add_argument("--bundle-eboot", help="Path to EBOOT.PBP for --build-bundle")
    ap.add_argument("--bundle-cook", help="Path to halo-cook binary for --build-bundle")
    ap.add_argument("--bundle-out", help="Output .zip path for --build-bundle")
    args = ap.parse_args()

    if args.extract_notes:
        return cmd_extract_notes(args.extract_notes)
    if args.verify_tag:
        return cmd_verify_tag(args.verify_tag)
    if args.build_bundle:
        if not all([args.bundle_label, args.bundle_eboot, args.bundle_cook, args.bundle_out]):
            ap.error("--build-bundle requires --bundle-label, --bundle-eboot, --bundle-cook, and --bundle-out")
        digest = build_deterministic_setup_bundle(
            args.build_bundle,
            args.bundle_label,
            Path(args.bundle_eboot),
            Path(args.bundle_cook),
            Path(args.bundle_out),
        )
        print(f"OK: built deterministic bundle {args.bundle_out} (SHA256={digest})")
        return 0

    if not args.phase or not args.version:
        ap.error("Provide PHASE and VERSION (e.g. `ALPHA 1.1.0`), or use --extract-notes / --verify-tag.")

    maj, min_, pat = parse_semver(args.version)
    tag = format_tag(args.phase, maj, min_, pat)
    display = format_display(args.phase, maj, min_, pat)

    # Check tag doesn't already exist
    existing = subprocess.run(
        ["git", "rev-parse", "-q", "--verify", f"refs/tags/{tag}"],
        cwd=ROOT,
        capture_output=True,
        text=True,
    )
    if existing.returncode == 0:
        print(f"ERROR: Tag `{tag}` already exists! Bump forward instead of reusing tags.", file=sys.stderr)
        return 1

    if not args.dry_run and not args.allow_dirty:
        st = subprocess.run(["git", "status", "--porcelain"], cwd=ROOT, capture_output=True, text=True, check=True)
        if st.stdout.strip():
            print("ERROR: Working tree has uncommitted changes. Commit or pass --allow-dirty.", file=sys.stderr)
            return 1

    cur_phase, cur_maj, cur_min, cur_pat, cur_sim = read_stamped_version()
    already_stamped = (cur_phase, cur_maj, cur_min, cur_pat) == (args.phase, maj, min_, pat)
    next_sim = cur_sim if (already_stamped or not args.breaking) else cur_sim + 1

    # Preview sanitized notes from [Unreleased]
    unrel_block = extract_section_block(CHANGELOG.read_text(encoding="utf-8"), "[Unreleased]")
    if not unrel_block:
        print("ERROR: Missing `## [Unreleased]` in CHANGELOG.md", file=sys.stderr)
        return 1
    sanitized = sanitize_changelog_block(unrel_block)

    if args.dry_run:
        lbl = host_bundle_label()
        print(f"[DRY RUN] Would cut {display} (tag `{tag}`, SIMULATION_REVISION={next_sim}, breaking={args.breaking})")
        if not args.skip_bundle:
            print(f"[DRY RUN] Would build deterministic bundle: dist/halo-handheld-installer-{tag}-{lbl}.zip (fresh EBOOT.PBP + halo-cook)")
        print("\n--- Sanitized Public / Discord / GitHub Release Notes ---")
        print(sanitized)
        return 0

    if not already_stamped:
        bump_cmd = [sys.executable, str(ROOT / "tools" / "bump_version.py"), args.phase, args.version]
        if args.breaking:
            bump_cmd.append("--breaking")
        run(bump_cmd)
    else:
        print(f"[release] GAME_VERSION already stamped at {display} (SIMULATION_REVISION={cur_sim})")

    _, _, _, _, final_sim = read_stamped_version()
    update_deploy_versions(args.phase, maj, min_, pat, args.breaking)
    CHANGELOG.write_text(roll_changelog(display, tag, final_sim, args.breaking), encoding="utf-8")

    dist_dir = ROOT / "dist"
    dist_dir.mkdir(exist_ok=True)
    notes_path = dist_dir / f"release-notes-{tag}.md"
    notes_path.write_text(sanitized, encoding="utf-8")

    if not args.skip_tests:
        env = os.environ.copy()
        env["CARGO_BUILD_JOBS"] = "1"
        env["PATH"] = f"{Path.home() / '.cargo' / 'bin'}:{env.get('PATH', '')}"
        run(["cargo", "test", "--locked", "-p", "pack-format", "-p", "halo-net", "-p", "halo-menu", "-p", "halo-sim", "-p", "halo-server"], env=env)

    run(["git", "add", "crates/halo-net/src/lobby/content.rs", "crates/halo-net/src/lobby.rs", "CHANGELOG.md", "deploy/Dockerfile.server", "deploy/ansible/group_vars/all.yml"])
    for hp in sorted(HOST_VARS_DIR.glob("*.yml")):
        rel = str(hp.relative_to(ROOT))
        ignored = subprocess.run(["git", "check-ignore", "-q", rel], cwd=ROOT)
        if ignored.returncode != 0:
            run(["git", "add", rel])
    run(["git", "commit", "-m", f"chore(release): cut {display} ({tag})"])
    run(["git", "tag", "-a", tag, "-m", f"Halo Handheld {display}"])

    if not args.skip_bundle:
        build_local_release_bundles(tag, dist_dir)

    print(f"\nRelease {display} tagged locally as `{tag}`!")
    print(f"Sanitized public release notes saved to: {notes_path}")
    print("\nWhen ready to publish to GitHub Releases + notify PSP clients:")
    print(f"  git push origin main --tags")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
