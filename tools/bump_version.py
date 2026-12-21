#!/usr/bin/env python3
"""Bump Halo Handheld's stamped GAME_VERSION (and optionally MIN_COMPAT_VERSION + SIMULATION_REVISION).

Usage:
  python3 tools/bump_version.py ALPHA 1.0.1             # wire-compatible patch/minor cut
  python3 tools/bump_version.py BETA 1.0.0              # phase cut, keeps old clients compatible
  python3 tools/bump_version.py BETA 1.1.0 --breaking   # bumps MIN_COMPAT_VERSION + SIMULATION_REVISION
  python3 tools/bump_version.py RELEASE 1.0.0 --breaking
"""
from __future__ import annotations

import argparse
import re
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
CONTENT_RS = ROOT / "crates" / "halo-net" / "src" / "lobby" / "content.rs"
LOBBY_RS = ROOT / "crates" / "halo-net" / "src" / "lobby.rs"

PHASE_MAP = {
    "ALPHA": "ReleasePhase::Alpha",
    "BETA": "ReleasePhase::Beta",
    "RELEASE": "ReleasePhase::Release",
}


def parse_semver(raw: str) -> tuple[int, int, int]:
    parts = raw.strip().split(".")
    if len(parts) != 3 or not all(p.isdigit() for p in parts):
        raise ValueError(f"Expected MAJOR.MINOR.PATCH, got {raw!r}")
    nums = tuple(int(p) for p in parts)
    if any(n < 0 or n > 255 for n in nums):
        raise ValueError(f"Version components must be 0..=255, got {raw!r}")
    return nums  # type: ignore[return-value]


def main() -> int:
    ap = argparse.ArgumentParser(description="Bump Halo Handheld GAME_VERSION cleanly.")
    ap.add_argument("phase", choices=["ALPHA", "BETA", "RELEASE"])
    ap.add_argument("version", help="MAJOR.MINOR.PATCH (each 0..=255)")
    ap.add_argument(
        "--breaking",
        action="store_true",
        help="Also bump SIMULATION_REVISION by +1 and set MIN_COMPAT_VERSION = GAME_VERSION",
    )
    args = ap.parse_args()

    major, minor, patch = parse_semver(args.version)
    phase_enum = PHASE_MAP[args.phase]
    display = f"{major}.{minor}.{patch}" if args.phase == "RELEASE" else f"{args.phase} {major}.{minor}.{patch}"
    cli_ver = f"{args.phase}:{major}.{minor}.{patch}"

    content = CONTENT_RS.read_text(encoding="utf-8")
    gv_pat = re.compile(
        r"(pub const GAME_VERSION:\s*GameVersion\s*=\s*GameVersion\s*\{)[^}]*(\};)"
    )
    new_body = (
        f"\n    phase: {phase_enum},\n"
        f"    major: {major},\n"
        f"    minor: {minor},\n"
        f"    patch: {patch},\n"
    )
    content_new, count = gv_pat.subn(rf"\1{new_body}\2", content, count=1)
    if count != 1:
        print(f"ERROR: Could not find GAME_VERSION in {CONTENT_RS}", file=sys.stderr)
        return 1

    mc_pat = re.compile(r"pub const MIN_COMPAT_VERSION:\s*GameVersion\s*=\s*[^;]+;")
    if args.breaking:
        content_new, mc_count = mc_pat.subn(
            "pub const MIN_COMPAT_VERSION: GameVersion = GAME_VERSION;",
            content_new,
            count=1,
        )
    else:
        # Preserve the existing minimum version value explicitly when GAME_VERSION moves ahead.
        cur_gv = gv_pat.search(content)
        assert cur_gv
        old_phase = re.search(r"phase:\s*(ReleasePhase::\w+)", cur_gv.group(0)).group(1)
        old_maj = re.search(r"major:\s*(\d+)", cur_gv.group(0)).group(1)
        old_min = re.search(r"minor:\s*(\d+)", cur_gv.group(0)).group(1)
        old_pat = re.search(r"patch:\s*(\d+)", cur_gv.group(0)).group(1)
        if re.search(r"pub const MIN_COMPAT_VERSION:\s*GameVersion\s*=\s*GAME_VERSION;", content):
            min_expr = (
                "pub const MIN_COMPAT_VERSION: GameVersion = GameVersion {\n"
                f"    phase: {old_phase},\n"
                f"    major: {old_maj},\n"
                f"    minor: {old_min},\n"
                f"    patch: {old_pat},\n"
                "};"
            )
            content_new, mc_count = mc_pat.subn(min_expr, content_new, count=1)
        else:
            mc_count = 1
    if mc_count != 1:
        print(f"ERROR: Could not update MIN_COMPAT_VERSION in {CONTENT_RS}", file=sys.stderr)
        return 1

    CONTENT_RS.write_text(content_new, encoding="utf-8")

    sim_note = "unchanged"
    if args.breaking:
        lobby = LOBBY_RS.read_text(encoding="utf-8")
        sim_pat = re.compile(r"(pub const SIMULATION_REVISION:\s*u32\s*=\s*)(\d+)(;)")
        m = sim_pat.search(lobby)
        if not m:
            print(f"ERROR: Could not find SIMULATION_REVISION in {LOBBY_RS}", file=sys.stderr)
            return 1
        old_sim = int(m.group(2))
        new_sim = old_sim + 1
        LOBBY_RS.write_text(sim_pat.sub(rf"\g<1>{new_sim}\3", lobby, count=1), encoding="utf-8")
        sim_note = f"{old_sim} -> {new_sim}"

    tag = f"{args.phase.lower()}-v{major}.{minor}.{patch}"
    print(f"Updated GAME_VERSION -> {display}")
    print(f"SIMULATION_REVISION: {sim_note}")
    print("\nNext steps:")
    print(f"  1. Roll `## [Unreleased]` into `## [{display}]` (tag `{tag}`) in CHANGELOG.md")
    print("  2. cargo test --locked -p halo-net -p halo-menu -p halo-server")
    print("  3. python3 tools/dev.py build")
    if args.breaking:
        print(f"  4. Update require_version: \"{cli_ver}\" in deploy/ansible/group_vars/all.yml & host_vars/*.yml, then redeploy US + EU VPS")
    print(f"  5. git commit -am \"Release {display}\" && git tag {tag} && git push origin main --tags")
    print("  6. Regenerate source zip: git archive --format=zip --prefix=halo-handheld/ -o ~/Desktop/halo-handheld-src.zip HEAD")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
