#!/usr/bin/env python3
"""
Automated Halo CE Gameplay & Parity Test Harness (`tools/harness.py`).

Supports reusable stored `.inp` movement files (`tools/replays/*.inp`) AND
recording live user gameplay directly from PPSSPP (`recorded_input.inp`) so you
can replay exact player movements 1:1 across code changes!

Usage:
  # Run using stored reusable replay (`tools/replays/bloodgulch_full.inp`):
  python3 tools/harness.py bloodgulch

  # Replay a specific user-recorded or custom .inp file:
  python3 tools/harness.py bloodgulch --replay tools/replays/my_run.inp

  # Record YOUR OWN live PPSSPP gameplay into `tools/replays/<name>.inp`:
  python3 tools/harness.py record bloodgulch --name my_bloodgulch_run

  # Save the latest `recorded_input.inp` captured while DEBUG METRICS was ON:
  python3 tools/harness.py save-replay my_run

  # Regenerate the default stored `.inp` files in `tools/replays/`:
  python3 tools/harness.py bloodgulch --regenerate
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
REPLAYS_DIR = os.path.join(REPO, "tools", "replays")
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


def build_input_script(scenario: str = "full", duration_s: int = 8) -> list:
    """Build deterministic 30 Hz list of (buttons, lx, ly) tuples testing core Halo CE gameplay."""
    total_ticks = max(90, min(3600, duration_s * 30))
    ticks = [(0, 128, 128)] * total_ticks

    def fill(t0, t1, btns=0, lx=128, ly=128):
        for t in range(max(0, t0), min(total_ticks, t1)):
            b0, x0, y0 = ticks[t]
            ticks[t] = (b0 | btns, lx if lx != 128 else x0, ly if ly != 128 else y0)

    if scenario == "move":
        fill(15, 75, BTN_TRIANGLE, 190, 128)
        fill(75, 120, BTN_CIRCLE, 70, 118)
        fill(120, 165, BTN_SQUARE, 180, 138)
        fill(165, 210, BTN_CROSS, 128, 128)
        fill(45, 50, BTN_UP)
        fill(135, 140, BTN_UP)
    elif scenario == "combat":
        fill(10, 40, BTN_TRIANGLE, 180, 128)
        fill(40, 75, BTN_R, 128, 128)
        fill(80, 84, BTN_LEFT)
        fill(115, 119, BTN_RIGHT)
        fill(130, 170, BTN_R, 128, 128)
        fill(180, 184, BTN_L)
        fill(200, 212, BTN_L)
        fill(204, 208, BTN_R)
    else:
        # "full" Halo CE gameplay parity script (~8s = 240 ticks)
        fill(8, 24, 0, 196, 108)                 # Settle & camera pan
        fill(24, 52, BTN_TRIANGLE, 72, 148)      # Forward + pan
        fill(52, 66, BTN_CIRCLE, 184, 128)       # Strafe right + pan
        fill(68, 72, BTN_UP)                     # Jump #1
        fill(66, 98, BTN_TRIANGLE, 128, 128)     # Airborne forward travel
        fill(106, 130, BTN_DOWN | BTN_SQUARE, 118, 134)  # Crouch + strafe left
        fill(118, 140, BTN_R)                    # Fire Assault Rifle burst
        fill(146, 150, BTN_LEFT)                 # Reload tap
        fill(164, 168, BTN_RIGHT)                # Swap weapon tap (Pistol)
        fill(182, 186, BTN_SELECT)               # Scope zoom tap
        fill(192, 198, BTN_R)                    # Fire Pistol
        fill(202, 206, BTN_SELECT)               # Unscope
        fill(212, 216, BTN_UP)                   # Jump #2
        fill(218, 222, BTN_L)                    # Throw Frag Grenade
        fill(232, 244, BTN_L)                    # Hold L for melee chord
        fill(236, 240, BTN_R)                    # L+R Melee
        fill(244, total_ticks, BTN_TRIANGLE, 192, 110)

    return ticks


def write_inp(path: str, ticks: list):
    os.makedirs(os.path.dirname(path), exist_ok=True)
    with open(path, "wb") as f:
        for buttons, lx, ly in ticks:
            f.write(struct.pack("<IBBBB", buttons & 0xFFFFFFFF, lx & 0xFF, ly & 0xFF, 0, 0))


def read_inp_info(path: str) -> dict:
    data = open(path, "rb").read()
    n = len(data) // 8
    jumps = fires = moves = swaps = 0
    for i in range(n):
        btns, lx, ly, _, _ = struct.unpack_from("<IBBBB", data, i * 8)
        if btns & BTN_UP:
            jumps += 1
        if btns & BTN_R:
            fires += 1
        if (btns & (BTN_TRIANGLE | BTN_CROSS | BTN_SQUARE | BTN_CIRCLE)) or abs(lx - 128) > 25 or abs(ly - 128) > 25:
            moves += 1
        if btns & BTN_RIGHT:
            swaps += 1
    return {
        "ticks": n,
        "duration_s": round(n / 30.0, 2),
        "jump_ticks": jumps,
        "fire_ticks": fires,
        "move_or_aim_ticks": moves,
        "swap_ticks": swaps,
    }


def clean_flags():
    for pat in ("test_*.flag", "map_*.flag", "record_video.flag", "debug_log.flag", "record_input.flag", "harness.inp"):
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


def audit_csv(csv_path: str, scenario: str, is_custom_replay: bool = False) -> dict:
    rows = []
    with open(csv_path, "r", newline="") as f:
        for r in csv.DictReader(f):
            rows.append(r)

    if len(rows) < 20:
        return {"passed": False, "error": f"Too few telemetry rows ({len(rows)})"}

    fcol = lambda name: [float(r[name]) for r in rows]
    icol = lambda name: [int(r[name]) for r in rows]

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

    horiz_travel = sum(
        math.hypot(px[i] - px[i - 1], py[i] - py[i - 1])
        for i in range(1, len(rows))
    )
    yaw_span = max(yaw) - min(yaw)
    pitch_span = max(pitch) - min(pitch)
    max_vz = max(vz)
    min_pz_gnd = min((pz[i] for i in range(len(rows)) if gnd[i] == 1), default=pz[0])
    jump_rise = max(pz) - min_pz_gnd
    air_ticks = sum(1 for g in gnd if g == 0)
    gnd_transitions = sum(1 for i in range(1, len(gnd)) if gnd[i] != gnd[i - 1])
    ammo_spent = max(ammo) - min(ammo)
    distinct_weapons = sorted(set(weapons))
    avg_fps = sum(fps) / len(fps)
    max_tris = max(tris)
    has_nan = any(math.isnan(x) for x in px + py + pz + yaw + pitch + fps)

    checks = {
        "no_nans": not has_nan,
        "hud_sync": max(hud_mm) == 0,
        "tri_budget": max_tris <= 24000,
        "fps_target": avg_fps >= 22.0,
    }
    if not is_custom_replay:
        checks.update({
            "movement_travel": horiz_travel >= 1.2,
            "aim_look": yaw_span >= 0.25 or pitch_span >= 0.10,
            "jump_airborne": (max_vz >= 2.0 and air_ticks >= 5) if scenario in ("full", "move") else True,
            "crouch_works": (max(crouch) == 1) if scenario == "full" else True,
            "weapon_fire": (ammo_spent > 0 or max(proj) > 0) if scenario in ("full", "combat") else True,
            "weapon_swap": (len(distinct_weapons) >= 2) if scenario in ("full", "combat") else True,
        })
    else:
        checks.update({
            "movement_travel": horiz_travel >= 1.2,
            "aim_look": yaw_span >= 0.25 or pitch_span >= 0.10,
        })
    return {
        "passed": all(checks.values()),
        "rows": len(rows),
        "metrics": {
            "avg_fps": round(avg_fps, 2),
            "max_tris": max_tris,
            "near_plane_range": [round(min(near_p), 3), round(max(near_p), 3)],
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


def save_recorded_replay(name: str) -> int:
    src = os.path.join(HALO_DIR, "recorded_input.inp")
    if not os.path.isfile(src):
        sys.exit(f"No recorded input found at {src}. Play with DEBUG METRICS: YES or run `harness.py record <map> --name {name}` first.")
    os.makedirs(REPLAYS_DIR, exist_ok=True)
    fname = name if name.endswith(".inp") else f"{name}.inp"
    dst = os.path.join(REPLAYS_DIR, fname)
    shutil.copy2(src, dst)
    info = read_inp_info(dst)
    print(f"[save-replay] Saved {dst} ({info['ticks']} ticks = {info['duration_s']}s | move/aim={info['move_or_aim_ticks']}t, jump={info['jump_ticks']}t, fire={info['fire_ticks']}t)")
    return 0


def record_user_run(map_name: str, name: str) -> int:
    if map_name not in MAP_FLAGS:
        sys.exit(f"Unknown map '{map_name}'. Choose from: {list(MAP_FLAGS.keys())}")
    clean_flags()
    rec_src = os.path.join(HALO_DIR, "recorded_input.inp")
    if os.path.exists(rec_src):
        os.remove(rec_src)
    for fl in MAP_FLAGS[map_name] + ["record_input.flag", "debug_log.flag"]:
        open(os.path.join(HALO_DIR, fl), "wb").close()
    eboot = os.path.join(HALO_DIR, "EBOOT.PBP")
    print(f"[record:{map_name}] Launching PPSSPP — play normally, then close PPSSPP to save `tools/replays/{name}.inp`...")
    subprocess.run([PPSSPP, "--windowed", "--xres", "960", "--yres", "544", eboot], check=False)
    clean_flags()
    return save_recorded_replay(name)


def run_harness(map_name: str, scenario: str, duration_s: int, out_dir: str, splice_sec: float, replay_path: str = None, regenerate: bool = False):
    if map_name not in MAP_FLAGS:
        sys.exit(f"Unknown map '{map_name}'. Choose from: {list(MAP_FLAGS.keys())}")
    os.makedirs(out_dir, exist_ok=True)
    os.makedirs(PERF_DIR, exist_ok=True)
    os.makedirs(REPLAYS_DIR, exist_ok=True)

    is_custom = replay_path is not None
    if replay_path is None:
        user_rep = os.path.join(REPLAYS_DIR, f"user_{map_name}.inp")
        if not regenerate and scenario == "full" and os.path.isfile(user_rep):
            replay_path = user_rep
            is_custom = True
            print(f"[harness] Using recorded user replay -> {replay_path}")
        else:
            replay_path = os.path.join(REPLAYS_DIR, f"{map_name}_{scenario}.inp")
            if regenerate or not os.path.isfile(replay_path):
                ticks = build_input_script(scenario, duration_s)
                write_inp(replay_path, ticks)
                print(f"[harness] Generated & stored reusable replay -> {replay_path}")
            else:
                print(f"[harness] Reusing stored replay -> {replay_path}")
    else:
        if not os.path.isfile(replay_path):
            alt = os.path.join(REPLAYS_DIR, replay_path if replay_path.endswith(".inp") else f"{replay_path}.inp")
            if os.path.isfile(alt):
                replay_path = alt
            else:
                sys.exit(f"Replay file not found: {replay_path}")
        print(f"[harness] Replaying custom/user recording -> {replay_path}")

    info = read_inp_info(replay_path)
    num_ticks = min(3600, info["ticks"])
    if num_ticks == 0:
        sys.exit(f"Replay file {replay_path} has 0 ticks!")

    clean_flags()
    csv_src = os.path.join(HALO_DIR, "debug_metrics.csv")
    if os.path.exists(csv_src):
        os.remove(csv_src)

    shutil.copy2(replay_path, os.path.join(HALO_DIR, "harness.inp"))
    for fl in MAP_FLAGS[map_name] + ["record_video.flag", "debug_log.flag"]:
        open(os.path.join(HALO_DIR, fl), "wb").close()

    eboot = os.path.join(HALO_DIR, "EBOOT.PBP")
    if not os.path.isfile(eboot):
        sys.exit(f"EBOOT not found at {eboot}. Run `python3 tools/dev.py build` first.")

    est_s = num_ticks / 30.0
    timeout_s = max(20, int(est_s * 3.5) + 12)
    print(f"[harness:{map_name}/{scenario}] Replaying {num_ticks} ticks ({est_s:.1f}s) in PPSSPP (timeout {timeout_s}s)...")
    t0 = time.time()
    proc = subprocess.Popen(
        [PPSSPP, "--windowed", "--xres", "480", "--yres", "272", eboot],
        stdout=subprocess.DEVNULL,
        stderr=subprocess.DEVNULL,
    )
    deadline = t0 + timeout_s
    target_lines = num_ticks + 1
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

    ppms = sorted(glob.glob(os.path.join(PERF_DIR, "vid_*.ppm")))
    print(f"[harness:{map_name}] Finished in {elapsed:.1f}s | captured {len(ppms)} video frames")

    mp4_path = os.path.join(out_dir, "gameplay.mp4")
    splices = []
    contact_path = os.path.join(out_dir, "contact_sheet.png")
    ffmpeg_bin = find_ffmpeg()
    cap_fps = 5 if num_ticks > 900 else 10
    if ppms and ffmpeg_bin:
        subprocess.run(
            [
                ffmpeg_bin, "-y", "-loglevel", "error",
                "-framerate", str(cap_fps),
                "-i", os.path.join(PERF_DIR, "vid_%03d.ppm"),
                "-c:v", "libx264", "-pix_fmt", "yuv420p", "-crf", "20",
                mp4_path,
            ],
            check=False,
        )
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
        if splices:
            cols = 6 if len(splices) > 12 else min(3, len(splices))
            rows_g = math.ceil(len(splices) / cols)
            vf_tile = (
                f"scale=240:136,tile={cols}x{rows_g}:padding=2:color=black"
                if len(splices) > 12
                else f"tile={cols}x{rows_g}:padding=4:color=black"
            )
            subprocess.run(
                [
                    ffmpeg_bin, "-y", "-loglevel", "error",
                    "-i", os.path.join(out_dir, "splice_%02d.png"),
                    "-filter_complex", vf_tile,
                    contact_path,
                ],
                check=False,
            )

    report = {"passed": False, "error": "debug_metrics.csv not produced"}
    if os.path.isfile(csv_src):
        dst_csv = os.path.join(out_dir, "debug_metrics.csv")
        shutil.copy2(csv_src, dst_csv)
        report = audit_csv(dst_csv, scenario, is_custom_replay=is_custom)
    report["map"] = map_name
    report["scenario"] = scenario
    report["replay_file"] = replay_path
    report["video_frames"] = len(ppms)
    report["mp4"] = mp4_path if os.path.isfile(mp4_path) else None
    report["splices"] = splices
    report["contact_sheet"] = contact_path if os.path.isfile(contact_path) else None

    with open(os.path.join(out_dir, "parity_report.json"), "w") as f:
        json.dump(report, f, indent=2)

    clean_flags()

    print(f"=== Halo CE Gameplay Parity Audit ({map_name} / {os.path.basename(replay_path)}) ===")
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
    if len(sys.argv) >= 3 and sys.argv[1] == "save-replay":
        sys.exit(save_recorded_replay(sys.argv[2]))
    if len(sys.argv) >= 3 and sys.argv[1] == "record":
        ap = argparse.ArgumentParser(description="Record live PPSSPP user movements into tools/replays/<name>.inp")
        ap.add_argument("_cmd")
        ap.add_argument("map", choices=list(MAP_FLAGS.keys()))
        ap.add_argument("--name", required=True, help="Replay name to save under tools/replays/<name>.inp")
        args = ap.parse_args()
        sys.exit(record_user_run(args.map, args.name))

    ap = argparse.ArgumentParser(description="Halo CE PSP Automated Gameplay & Parity Test Harness")
    ap.add_argument("map", choices=list(MAP_FLAGS.keys()), help="Map to test")
    ap.add_argument("--scenario", choices=["full", "move", "combat"], default="full")
    ap.add_argument("--duration", type=int, default=8, help="Duration in seconds when generating a new replay (default 8s)")
    ap.add_argument("--splice", type=float, default=2.0, help="FFmpeg splice interval in seconds (default 2.0s)")
    ap.add_argument("--replay", default=None, help="Path or name of stored/user-recorded .inp file to replay")
    ap.add_argument("--regenerate", action="store_true", help="Regenerate stored default tools/replays/<map>_<scenario>.inp")
    ap.add_argument("--out", default=os.path.join(REPO, "harness_out"), help="Output directory")
    args = ap.parse_args()
    tag = os.path.splitext(os.path.basename(args.replay))[0] if args.replay else f"{args.map}_{args.scenario}"
    out_dir = os.path.join(args.out, tag)
    sys.exit(run_harness(args.map, args.scenario, args.duration, out_dir, args.splice, args.replay, args.regenerate))


if __name__ == "__main__":
    main()
