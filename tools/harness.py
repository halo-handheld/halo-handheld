#!/usr/bin/env python3
"""
Automated Halo CE Gameplay & Parity Test Harness (`tools/harness.py`).

Generates scripted binary `InputTick` gameplay sequences (`harness.inp`) that test:
  - Movement (forward, back, strafe left/right)
  - Camera aiming (yaw & pitch sweeps)
  - Jumping (verifies Halo CE vertical lift + on_ground transitions)
  - Crouching, Shooting, Reloading, Weapon Swapping, Scope Zoom, Grenades, Melee
  - Live Debug Metrics HUD + `debug_metrics.csv` telemetry logging

Runs PPSSPP headless/windowed with `record_video.flag` + `debug_log.flag`, then uses
`ffmpeg` to:
  1. Encode `gameplay.mp4` (10 fps H.264)
  2. Splice keyframes every 2 seconds (`splice_00s.png`, `splice_02s.png`, ...)
  3. Build a single `contact_sheet.png` for rapid visual inspection
  4. Audit `debug_metrics.csv` against Halo CE gameplay & performance parity gates!

Usage:
  python3 tools/harness.py bloodgulch
  python3 tools/harness.py beavercreek --scenario full --out /tmp/harness_bc
  python3 tools/harness.py a30 --duration 8
"""
import argparse
import csv
import glob
import json
import math
import os
import shutil
import struct
import subprocess
import sys
import time

REPO = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
HALO_DIR = os.path.expanduser("~/.config/ppsspp/PSP/GAME/HALO")
PERF_DIR = os.path.join(HALO_DIR, "perf")
PPSSPP = "/Applications/PPSSPPSDL.app/Contents/MacOS/PPSSPPSDL"

# Standard PSP button bitmasks (matches halo-sim/src/controls.rs `btn::*`)
BTN_SELECT   = 0x0000_0001
BTN_START    = 0x0000_0008
BTN_UP       = 0x0000_0010  # Jump
BTN_RIGHT    = 0x0000_0020  # Tap: ChangeWeapon, Hold: ChangeGrenade
BTN_DOWN     = 0x0000_0040  # Crouch
BTN_LEFT     = 0x0000_0080  # Tap: Reload, Hold: Use
BTN_L        = 0x0000_0100  # Tap: Grenade, Hold+R: Melee
BTN_R        = 0x0000_0200  # Fire / Plasma Charge
BTN_TRIANGLE = 0x0000_1000  # Move Forward (StickAims)
BTN_CIRCLE   = 0x0000_2000  # Strafe Right (StickAims)
BTN_CROSS    = 0x0000_4000  # Move Back (StickAims)
BTN_SQUARE   = 0x0000_8000  # Strafe Left (StickAims)

MAP_FLAGS = {
    "a10": [],
    "a30": ["map_a30.flag"],
    "bloodgulch": ["map_bloodgulch.flag"],
    "beavercreek": ["map_beavercreek.flag"],
}

def find_ffmpeg():
    for cand in (shutil.which("ffmpeg"), "/opt/homebrew/bin/ffmpeg", "/usr/local/bin/ffmpeg"):
        if cand and os.path.isfile(cand):
            return cand
    return None


def build_input_script(scenario: str = "full", duration_s: int = 9) -> list:
    """Build 30 Hz list of (buttons, lx, ly) tuples testing core Halo CE gameplay."""
    total_ticks = max(90, min(450, duration_s * 30))
    ticks = [(0, 128, 128)] * total_ticks

    def fill(t0, t1, btns=0, lx=128, ly=128):
        for t in range(max(0, t0), min(total_ticks, t1)):
            b0, x0, y0 = ticks[t]
            ticks[t] = (b0 | btns, lx if lx != 128 else x0, ly if ly != 128 else y0)

    if scenario == "move":
        fill(15, 75, BTN_TRIANGLE, 110, 128)
        fill(75, 120, BTN_CIRCLE, 148, 124)
        fill(120, 165, BTN_SQUARE, 108, 132)
        fill(165, 210, BTN_CROSS, 128, 128)
        fill(45, 50, BTN_UP)
        fill(135, 140, BTN_UP)
    elif scenario == "combat":
        fill(10, 40, BTN_TRIANGLE, 118, 128)
        fill(40, 75, BTN_R, 128, 128)            # Fire burst
        fill(80, 84, BTN_LEFT)                   # Reload tap
        fill(115, 119, BTN_RIGHT)                # Swap weapon tap
        fill(130, 170, BTN_R, 128, 128)          # Secondary weapon fire / plasma charge
        fill(180, 184, BTN_L)                    # Grenade tap
        fill(200, 212, BTN_L)                    # Melee chord prep
        fill(204, 208, BTN_R)                    # Melee chord
    else:
        # "full" Halo CE gameplay parity script (~9s = 270 ticks)
        # 0.0-0.8s (0..24): Settle & slight look pan right
        fill(8, 24, 0, 196, 108)
        # 0.8-2.0s (24..60): Move forward + strafe right + pan left
        fill(24, 52, BTN_TRIANGLE, 72, 148)
        fill(52, 66, BTN_CIRCLE, 184, 128)
        # 2.2-3.5s (66..105): Jump + forward airborne movement + land!
        fill(68, 72, BTN_UP)                     # Jump #1!
        fill(66, 98, BTN_TRIANGLE, 128, 128)
        # 3.5-4.8s (105..144): Crouch + strafe left + Assault Rifle fire burst
        fill(106, 130, BTN_DOWN | BTN_SQUARE, 118, 134)
        fill(118, 140, BTN_R)                    # Fire AR burst
        # 4.8-6.0s (144..180): Reload tap + Swap weapon (Pistol) + fire
        fill(146, 150, BTN_LEFT)                 # Reload tap (< 9 ticks)
        fill(164, 168, BTN_RIGHT)                # Swap weapon tap (< 9 ticks)
        fill(182, 186, BTN_SELECT)               # Scope zoom tap (Pistol 2x)
        fill(192, 198, BTN_R)                    # Fire Pistol
        fill(202, 206, BTN_SELECT)               # Unscope
        # 7.0-8.5s (210..255): Jump #2 + Grenade throw + Melee + Look sweep
        fill(212, 216, BTN_UP)                   # Jump #2!
        fill(218, 222, BTN_L)                    # Throw Frag Grenade tap
        fill(232, 244, BTN_L)                    # Hold L for melee chord
        fill(236, 240, BTN_R)                    # L+R Melee
        fill(244, total_ticks, BTN_TRIANGLE, 192, 110)

    return ticks


def write_inp(path: str, ticks: list):
    with open(path, "wb") as f:
        for buttons, lx, ly in ticks:
            f.write(struct.pack("<IBBBB", buttons & 0xFFFFFFFF, lx & 0xFF, ly & 0xFF, 0, 0))


def clean_flags():
    for pat in ("test_*.flag", "map_*.flag", "record_video.flag", "debug_log.flag", "harness.inp"):
        for f in glob.glob(os.path.join(HALO_DIR, pat)):
            try:
                os.remove(f)
            except OSError:
                pass
    for f in glob.glob(os.path.join(PERF_DIR, "vid_*.ppm")):
        try:
            os.remove(f)
        except OSError:
            pass


def audit_csv(csv_path: str, scenario: str) -> dict:
    rows = []
    with open(csv_path, "r", newline="") as f:
        reader = csv.DictReader(f)
        for r in reader:
            rows.append(r)

    if len(rows) < 30:
        return {"passed": False, "error": f"Too few telemetry rows ({len(rows)})"}

    def fcol(name):
        return [float(r[name]) for r in rows]

    def icol(name):
        return [int(r[name]) for r in rows]

    px, py, pz = fcol("px"), fcol("py"), fcol("pz")
    vz = fcol("vz")
    yaw, pitch = fcol("yaw"), fcol("pitch")
    fps = fcol("fps")
    tris = icol("tris")
    near_p = fcol("near_plane")
    gnd = icol("on_ground")
    crouch = icol("crouching")
    ammo = icol("mag_ammo")
    weapons = [r["weapon"] for r in rows]
    proj = icol("active_proj")
    hud_mm = icol("hud_mismatches")

    # Compute total horizontal path displacement & max jump height rise
    horiz_travel = sum(
        math.hypot(px[i] - px[i - 1], py[i] - py[i - 1])
        for i in range(1, len(rows))
    )
    yaw_span = max(yaw) - min(yaw)
    pitch_span = max(pitch) - min(pitch)
    max_vz = max(vz)
    min_pz_gnd = min((pz[i] for i in range(len(rows)) if gnd[i] == 1), default=pz[0])
    max_pz = max(pz)
    jump_rise = max_pz - min_pz_gnd
    air_ticks = sum(1 for g in gnd if g == 0)
    gnd_transitions = sum(1 for i in range(1, len(gnd)) if gnd[i] != gnd[i - 1])
    ammo_spent = max(ammo) - min(ammo)
    distinct_weapons = sorted(set(weapons))
    avg_fps = sum(fps) / len(fps)
    max_tris = max(tris)
    min_near = min(near_p)
    max_near = max(near_p)
    has_nan = any(math.isnan(x) for x in px + py + pz + yaw + pitch + fps)

    checks = {
        "no_nans": not has_nan,
        "hud_sync": max(hud_mm) == 0,
        "tri_budget": max_tris <= 24000,
        "fps_target": avg_fps >= 22.0,
        "movement_travel": horiz_travel >= 1.2,
        "aim_look": yaw_span >= 0.25 or pitch_span >= 0.10,
        "jump_airborne": (max_vz >= 2.0 and air_ticks >= 5) if scenario in ("full", "move") else True,
        "crouch_works": (max(crouch) == 1) if scenario == "full" else True,
        "weapon_fire": (ammo_spent > 0 or max(proj) > 0) if scenario in ("full", "combat") else True,
        "weapon_swap": (len(distinct_weapons) >= 2) if scenario in ("full", "combat") else True,
    }
    passed = all(checks.values())
    return {
        "passed": passed,
        "rows": len(rows),
        "metrics": {
            "avg_fps": round(avg_fps, 2),
            "max_tris": max_tris,
            "near_plane_range": [round(min_near, 3), round(max_near, 3)],
            "horiz_travel_wu": round(horiz_travel, 2),
            "yaw_span_rad": round(yaw_span, 2),
            "pitch_span_rad": round(pitch_span, 2),
            "max_vz": round(max_vz, 2),
            "jump_rise_wu": round(jump_rise, 2),
            "air_ticks": air_ticks,
            "gnd_transitions": gnd_transitions,
            "ammo_spent": ammo_spent,
            "max_projectiles": max(proj),
            "weapons_used": distinct_weapons,
            "hud_mismatches": max(hud_mm),
        },
        "checks": checks,
    }


def run_harness(map_name: str, scenario: str, duration_s: int, out_dir: str, splice_sec: float):
    if map_name not in MAP_FLAGS:
        sys.exit(f"Unknown map '{map_name}'. Choose from: {list(MAP_FLAGS.keys())}")
    os.makedirs(out_dir, exist_ok=True)
    os.makedirs(PERF_DIR, exist_ok=True)

    # 1. Clean old flags/frames and stage scripted harness.inp + flags
    clean_flags()
    csv_src = os.path.join(HALO_DIR, "debug_metrics.csv")
    if os.path.exists(csv_src):
        os.remove(csv_src)

    ticks = build_input_script(scenario, duration_s)
    write_inp(os.path.join(HALO_DIR, "harness.inp"), ticks)
    for fl in MAP_FLAGS[map_name] + ["record_video.flag", "debug_log.flag"]:
        open(os.path.join(HALO_DIR, fl), "wb").close()

    # 2. Launch PPSSPP and wait for scripted completion
    eboot = os.path.join(HALO_DIR, "EBOOT.PBP")
    if not os.path.isfile(eboot):
        sys.exit(f"EBOOT not found at {eboot}. Run `python3 tools/dev.py build` first.")

    timeout_s = max(18, duration_s * 3 + 12)
    print(f"[harness:{map_name}/{scenario}] Running {len(ticks)} ticks ({duration_s}s) in PPSSPP (timeout {timeout_s}s)...")
    t0 = time.time()
    proc = subprocess.Popen(
        [PPSSPP, "--windowed", "--xres", "480", "--yres", "272", eboot],
        stdout=subprocess.DEVNULL,
        stderr=subprocess.DEVNULL,
    )
    deadline = t0 + timeout_s
    target_lines = len(ticks) + 1  # header + N ticks
    while time.time() < deadline:
        if proc.poll() is not None:
            break
        if os.path.isfile(csv_src):
            try:
                with open(csv_src, "rb") as cf:
                    if cf.read().count(b"\n") >= target_lines:
                        time.sleep(0.25)
                        break
            except OSError:
                pass
        time.sleep(0.4)
    if proc.poll() is None:
        proc.terminate()
        try:
            proc.wait(timeout=2)
        except subprocess.TimeoutExpired:
            proc.kill()
    elapsed = time.time() - t0

    # 3. Copy telemetry CSV & convert PPMs with ffmpeg (gameplay.mp4 + 2s spliced PNGs + contact sheet)
    ppms = sorted(glob.glob(os.path.join(PERF_DIR, "vid_*.ppm")))
    print(f"[harness:{map_name}] Finished in {elapsed:.1f}s | captured {len(ppms)} video frames")

    mp4_path = os.path.join(out_dir, "gameplay.mp4")
    splices = []
    contact_path = os.path.join(out_dir, "contact_sheet.png")
    ffmpeg_bin = find_ffmpeg()
    if ppms and ffmpeg_bin:
        # Encode 10 fps gameplay video (1 frame captured every 3 ticks @ 30 Hz = 10 fps)
        subprocess.run(
            [
                ffmpeg_bin, "-y", "-loglevel", "error",
                "-framerate", "10",
                "-i", os.path.join(PERF_DIR, "vid_%03d.ppm"),
                "-c:v", "libx264", "-pix_fmt", "yuv420p", "-crf", "20",
                mp4_path,
            ],
            check=False,
        )
        # Splice every `splice_sec` seconds (default 2.0s -> fps = 0.5)
        fps_expr = f"fps=1/{splice_sec:g}"
        subprocess.run(
            [
                ffmpeg_bin, "-y", "-loglevel", "error",
                "-i", mp4_path,
                "-vf", fps_expr,
                os.path.join(out_dir, "splice_%02d.png"),
            ],
            check=False,
        )
        splices = sorted(glob.glob(os.path.join(out_dir, "splice_*.png")))
        # Build single contact sheet (horizontal/2-row grid of all 2-second splices)
        if splices:
            cols = min(3, len(splices))
            rows_g = math.ceil(len(splices) / cols)
            subprocess.run(
                [
                    ffmpeg_bin, "-y", "-loglevel", "error",
                    "-i", os.path.join(out_dir, "splice_%02d.png"),
                    "-filter_complex", f"tile={cols}x{rows_g}:padding=4:color=black",
                    contact_path,
                ],
                check=False,
            )

    report = {"passed": False, "error": "debug_metrics.csv not produced"}
    if os.path.isfile(csv_src):
        dst_csv = os.path.join(out_dir, "debug_metrics.csv")
        shutil.copy2(csv_src, dst_csv)
        report = audit_csv(dst_csv, scenario)
    report["map"] = map_name
    report["scenario"] = scenario
    report["video_frames"] = len(ppms)
    report["mp4"] = mp4_path if os.path.isfile(mp4_path) else None
    report["splices"] = splices
    report["contact_sheet"] = contact_path if os.path.isfile(contact_path) else None

    report_path = os.path.join(out_dir, "parity_report.json")
    with open(report_path, "w") as f:
        json.dump(report, f, indent=2)

    clean_flags()

    print(f"=== Halo CE Gameplay Parity Audit ({map_name} / {scenario}) ===")
    print(f"  STATUS: {'PASS' if report.get('passed') else 'FAIL'}")
    if "metrics" in report:
        m = report["metrics"]
        print(f"  FPS={m['avg_fps']} | MaxTris={m['max_tris']} | Near={m['near_plane_range']} | Travel={m['horiz_travel_wu']}wu | JumpRise={m['jump_rise_wu']}wu (vz={m['max_vz']}, air={m['air_ticks']}t) | AmmoSpent={m['ammo_spent']} | Weapons={m['weapons_used']}")
        for k, ok in report["checks"].items():
            print(f"    [{'OK' if ok else 'FAIL'}] {k}")
    if splices:
        print(f"  2s Splices ({len(splices)}): {out_dir}/splice_*.png")
    if report["contact_sheet"]:
        print(f"  Contact Sheet: {contact_path}")
    if report["mp4"]:
        print(f"  Video: {mp4_path}")
    return 0 if report.get("passed") else 1


def main():
    ap = argparse.ArgumentParser(description="Halo CE PSP Automated Gameplay & Parity Test Harness")
    ap.add_argument("map", choices=list(MAP_FLAGS.keys()), help="Map to test")
    ap.add_argument("--scenario", choices=["full", "move", "combat"], default="full")
    ap.add_argument("--duration", type=int, default=9, help="Script duration in seconds (default 9s)")
    ap.add_argument("--splice", type=float, default=2.0, help="FFmpeg splice interval in seconds (default 2.0s)")
    ap.add_argument("--out", default=os.path.join(REPO, "harness_out"), help="Output directory")
    args = ap.parse_args()
    out_dir = os.path.join(args.out, f"{args.map}_{args.scenario}")
    sys.exit(run_harness(args.map, args.scenario, args.duration, out_dir, args.splice))


if __name__ == "__main__":
    main()
