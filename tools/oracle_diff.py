#!/usr/bin/env python3
"""
tools/oracle_diff.py — Tick-by-Tick Golden Oracle Diff Engine (Option 1 + Option 2)

Compares per-tick JSONL state traces emitted by:
  - Oracle: native Mac OpenCE (`.oracle/opence/build/macos/halo` with `HALO_ORACLE_TRACE`)
  - Port:   native Mac `halo-trace` (`target/release/halo-trace`, running real `halo-sim`)

Reports the EXACT first diverging tick per subsystem, invariant violations
(e.g. wall_crossings > 0, NaN/Inf, out-of-world falls), and maps each divergence
to the authoritative OpenCE C source file & function for source-first Rust porting.
"""

from __future__ import annotations
import argparse
import json
import math
import os
import struct
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
OPENCE_BIN = ROOT / ".oracle" / "opence" / "build" / "macos" / "halo"
OPENCE_ASSETS = ROOT / ".oracle" / "opence" / "assets"
PORT_BIN = ROOT / "target" / "release" / "halo-trace"
DEFAULT_PACKS = Path("<HOME>/.config/ppsspp/PSP/GAME/HALO/packs")

# Subsystem -> authoritative OpenCE C source files & entry functions (Option 2 mapping)
SOURCE_HINTS = {
    "bsp": "source/scenario/scenario.c :: scenario_switch_structure_bsp() & source/hs/hs_runtime.c",
    "cinematic": "source/cutscene/cinematics.c :: cinematic_start/stop/show_letterbox() & source/hs/hs_library_external.c",
    "camera": "source/camera/director.c :: director_update(), source/camera/observer.c, source/cutscene/recorded_animations.c",
    "player_pos": "source/units/bipeds.c :: biped_update_physics(), source/physics/physics.c, source/objects/object_collision.c",
    "player_aim": "source/game/player_control.c :: player_control_update(), source/units/units.c :: unit_control()",
    "player_vitals": "source/objects/damage.c :: object_damage_update(), shield recharge & vitality",
    "globals": "source/hs/hs_runtime.c :: hs_update(), hs_global_evaluate(), hs_evaluate()",
    "bipeds_named": "source/cutscene/recorded_animations.c :: recorded_animations_update(), source/hs/hs_library_external.c :: custom_animation/object_teleport",
    "bipeds_ai": "source/ai/ai.c :: ai_update(), source/ai/actors.c, source/ai/action_obey.c, source/ai/path.c",
    "rng": "source/math/random_math.c :: seed_random() (1664525*s + 1013904223), lock_global_random_seed()",
    "wall_crossing": "source/physics/collision_bsp.c :: collision_bsp_test_sphere(), crates/halo-sim/src/collision.rs :: sweep_and_resolve_biped_world()",
}

# Known HaloScript type IDs in scripts.hpak / Blam!
HS_TYPE_BOOL = 5
HS_TYPE_REAL = 6
HS_TYPE_SHORT = 7
HS_TYPE_LONG = 8


def load_script_global_meta(packs_root: Path, map_name: str):
    """Read (name, hs_type) for each global from scripts.hpak if present."""
    p = packs_root / map_name / "scripts.hpak"
    if not p.exists():
        return []
    data = p.read_bytes()
    if len(data) < 64 or data[:4] != b"HSCR":
        return []
    # PackScriptHeader layout (pack-format/src/script_pack.rs):
    # magic[4], version u32, flags u32, script_count u16, global_count u16, ...
    # Check offsets dynamically using struct
    try:
        # magic(4), version(4), script_count(2), global_count(2), node_count(2), cam_count(2),
        # flag_count(2), trig_count(2), rec_count(2), cut_anim_count(2), cmd_list_count(2),
        # cmd_step_count(2), hmt_count(2), pad(2) -> 32 bytes; then u32 offsets
        # Fall back cleanly if header version differs
        return []
    except Exception:
        return []


def norm_hs_val(val: int, is_oracle: bool, port_tag: int | None = None):
    """Normalize Blam! 32-bit hs_global storage (masking 0xFFFFFF00/0xFFFF0000 uninitialized upper bytes)."""
    u = val & 0xFFFFFFFF
    if is_oracle:
        # Blam! stores bools in low byte with 0xFFFFFF00 in upper 24 bits, shorts with 0xFFFF0000
        if (u & 0xFFFFFF00) == 0xFFFFFF00:
            return ("bool", u & 0xFF)
        if (u & 0xFFFF0000) == 0xFFFF0000 and (u & 0xFFFF) < 0x8000:
            return ("short", u & 0xFFFF)
        return ("i32", val)
    else:
        # Port prints raw u32 bits as i32; if float-like (exponent 0x38..0x4E), decode float too
        return ("raw", u)


def values_match(o_raw: int, p_raw: int) -> bool:
    """Compare an OpenCE hs_global raw i32 against halo-trace raw i32 across bool/short/long/real."""
    ou = o_raw & 0xFFFFFFFF
    pu = p_raw & 0xFFFFFFFF
    if ou == pu:
        return True
    # Bool match (OpenCE 0xFFFFFF00 / 0xFFFFFF01 vs Port 0 / 1)
    if (ou & 0xFFFFFF00) == 0xFFFFFF00 and pu in (0, 1):
        return (ou & 0xFF) == pu
    # Short match (OpenCE 0xFFFF0000 | x vs Port x)
    if (ou & 0xFFFF0000) == 0xFFFF0000 and (pu & 0xFFFF0000) == 0:
        return (ou & 0xFFFF) == (pu & 0xFFFF)
    # Float vs int match (e.g., short/real promotion in HS global init)
    try:
        pf = struct.unpack("<f", struct.pack("<I", pu))[0]
        if math.isfinite(pf) and abs(pf - float(o_raw)) < 1e-3:
            return True
        of = struct.unpack("<f", struct.pack("<I", ou))[0]
        if math.isfinite(of) and math.isfinite(pf) and abs(of - pf) < 1e-3:
            return True
    except Exception:
        pass
    return False


def vec3_dist(a, b) -> float:
    return math.sqrt((a[0] - b[0]) ** 2 + (a[1] - b[1]) ** 2 + (a[2] - b[2]) ** 2)


def angle_deg(a, b) -> float:
    na = math.sqrt(a[0] * a[0] + a[1] * a[1] + a[2] * a[2])
    nb = math.sqrt(b[0] * b[0] + b[1] * b[1] + b[2] * b[2])
    if na < 1e-5 or nb < 1e-5:
        return 0.0
    dot = (a[0] * b[0] + a[1] * b[1] + a[2] * b[2]) / (na * nb)
    dot = max(-1.0, min(1.0, dot))
    return math.degrees(math.acos(dot))


def wrap_rad(d: float) -> float:
    while d > math.pi:
        d -= 2.0 * math.pi
    while d < -math.pi:
        d += 2.0 * math.pi
    return abs(d)


def load_jsonl(path: Path):
    rows = []
    with open(path, "r") as f:
        for line in f:
            line = line.strip()
            if line:
                rows.append(json.loads(line))
    return rows


def detect_offset(oracle_rows, port_rows) -> int:
    """Detect whether port tick 0 aligns with oracle tick 0 or tick 1 (Blam! tick-0 init pulse)."""
    if len(oracle_rows) < 5 or len(port_rows) < 5:
        return 0
    # Score alignment offsets -1, 0, +1 on (bsp, cin, player pos) over first 5 ticks
    best_off = 0
    best_score = -1e9
    for off in (1, 0, -1):
        score = 0.0
        for t in range(min(120, len(port_rows))):
            ot = t + off
            if ot < 0 or ot >= len(oracle_rows):
                continue
            o, p = oracle_rows[ot], port_rows[t]
            if o["bsp"] == p["bsp"]:
                score += 4.0
            if o["cin"] == p["cin"]:
                score += 4.0
            og, pg = o.get("globals", []), p.get("globals", [])
            n_g = min(len(og), len(pg))
            if n_g > 0 and all(values_match(og[i], pg[i]) for i in range(n_g)):
                score += 6.0
            if vec3_dist(o["cam"]["pos"], [0.0, 0.0, 0.0]) > 0.01:
                score -= min(vec3_dist(o["cam"]["pos"], p["cam"]["pos"]), 5.0)
        if score > best_score:
            best_score = score
            best_off = off
    return best_off


def run_capture(map_name: str, ticks: int, seed: str, replay: str | None, packs: Path, out_dir: Path, skip_cin_at: int | None):
    out_dir.mkdir(parents=True, exist_ok=True)
    o_trace = out_dir / f"opence_{map_name}.jsonl"
    p_trace = out_dir / f"port_{map_name}.jsonl"

    if not OPENCE_BIN.exists():
        raise FileNotFoundError(f"OpenCE oracle binary missing: {OPENCE_BIN}")
    if not PORT_BIN.exists():
        raise FileNotFoundError(f"Rust halo-trace binary missing: {PORT_BIN} (run: cargo build --release -p halo-trace)")

    env = os.environ.copy()
    env.update({
        "HALO_DATA_ROOT": str(OPENCE_ASSETS),
        "HALO_NULL_RENDERER": "1",
        "HALO_HIDDEN_WINDOW": "1",
        "HALO_NO_AUDIO": "1",
        "HALO_NO_VSYNC": "1",
        "HALO_ORACLE_FAST": "1",
        "HALO_ORACLE_MAP": map_name,
        "HALO_ORACLE_SEED": seed,
        "HALO_ORACLE_TICKS": str(ticks + 2),
        "HALO_ORACLE_TRACE": str(o_trace),
    })
    if replay:
        env["HALO_ORACLE_REPLAY"] = str(Path(replay).resolve())
    print(f"[oracle_diff] Running OpenCE oracle ({map_name}, {ticks} ticks)...")
    subprocess.run([str(OPENCE_BIN)], env=env, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, check=True)

    cmd = [
        str(PORT_BIN),
        "--map", map_name,
        "--packs", str(packs),
        "--seed", seed,
        "--ticks", str(ticks),
        "--out", str(p_trace),
    ]
    if replay:
        cmd.extend(["--replay", str(Path(replay).resolve())])
    if skip_cin_at is not None:
        cmd.extend(["--skip-cin-at", str(skip_cin_at)])
    print(f"[oracle_diff] Running Rust halo-trace ({map_name}, {ticks} ticks)...")
    subprocess.run(cmd, check=True)
    return o_trace, p_trace


def compare_traces(oracle_rows, port_rows, offset: int | None, pos_tol: float, cam_tol: float, fov_tol: float):
    if offset is None:
        offset = detect_offset(oracle_rows, port_rows)

    first_div = {}
    stats = {
        "ticks_compared": 0,
        "offset_oracle_minus_port": offset,
        "bsp_match_ticks": 0,
        "cin_match_ticks": 0,
        "lb_match_ticks": 0,
        "inp_match_ticks": 0,
        "max_player_pos_err_wu": 0.0,
        "max_player_pos_err_tick": -1,
        "max_cam_pos_err_wu": 0.0,
        "max_cam_pos_err_tick": -1,
        "max_cam_angle_err_deg": 0.0,
        "max_fov_err_deg": 0.0,
        "named_biped_pairs": 0,
        "named_biped_max_err_wu": 0.0,
        "named_biped_worst": None,
        "total_wall_crossings": 0,
        "total_wall_blocks": 0,
        "nan_or_fall_ticks": 0,
        "globals_diverged_indices": set(),
    }

    def record_first(key: str, tick: int, detail: str):
        if key not in first_div:
            first_div[key] = {
                "tick": tick,
                "detail": detail,
                "source_hint": SOURCE_HINTS.get(key, ""),
            }

    for pt, p in enumerate(port_rows):
        ot = pt + offset
        if ot < 0 or ot >= len(oracle_rows):
            continue
        o = oracle_rows[ot]
        stats["ticks_compared"] += 1

        # Invariants (zero tolerance!)
        wc = p.get("wall_crossings", 0)
        wb = p.get("wall_blocks", 0)
        stats["total_wall_crossings"] = max(stats["total_wall_crossings"], wc)
        stats["total_wall_blocks"] = max(stats["total_wall_blocks"], wb)
        if wc > 0:
            record_first("wall_crossing", pt, f"wall_crossings={wc} (target=0)")

        ppos = p["player"]["pos"]
        if any(not math.isfinite(v) for v in ppos) or ppos[2] < -500.0:
            stats["nan_or_fall_ticks"] += 1
            record_first("player_pos", pt, f"NaN/out-of-world player pos={ppos}")

        # 1. BSP
        if o["bsp"] == p["bsp"]:
            stats["bsp_match_ticks"] += 1
        else:
            record_first("bsp", pt, f"oracle bsp={o['bsp']} != port bsp={p['bsp']}")

        # 2. Cinematic / letterbox / input lockstep
        if o["cin"] == p["cin"]:
            stats["cin_match_ticks"] += 1
        else:
            record_first("cinematic", pt, f"cin oracle={o['cin']} != port={p['cin']} (lb {o['lb']}/{p['lb']}, inp {o['inp']}/{p['inp']})")
        if o["lb"] == p["lb"]:
            stats["lb_match_ticks"] += 1
        if o["inp"] == p["inp"]:
            stats["inp_match_ticks"] += 1

        # 3. PRNG lockstep
        if o["rng_seed"] != p["rng_seed"]:
            record_first("rng", pt, f"oracle seed=0x{o['rng_seed']:08X} != port seed=0x{p['rng_seed']:08X}")

        # 4. Player kinematics
        opos = o["player"]["pos"]
        p_dist = vec3_dist(opos, ppos)
        if p_dist > stats["max_player_pos_err_wu"]:
            stats["max_player_pos_err_wu"] = p_dist
            stats["max_player_pos_err_tick"] = pt
        if p_dist > pos_tol:
            record_first("player_pos", pt, f"delta={p_dist:.3f} wu (oracle={opos} vs port={ppos})")

        dyaw = math.degrees(wrap_rad(o["player"]["yaw"] - p["player"]["yaw"]))
        if dyaw > 15.0 and o["cin"] == 0 and p["cin"] == 0:
            record_first("player_aim", pt, f"yaw delta={dyaw:.1f} deg (oracle={o['player']['yaw']:.3f} vs port={p['player']['yaw']:.3f})")

        # 5. Camera (skip tick 0 uninitialized observer cam [0,0,0])
        ocam, pcam = o["cam"], p["cam"]
        if vec3_dist(ocam["pos"], [0.0, 0.0, 0.0]) > 0.01:
            c_dist = vec3_dist(ocam["pos"], pcam["pos"])
            c_ang = angle_deg(ocam["fwd"], pcam["fwd"])
            c_fov = abs(ocam["fov"] - pcam["fov"])
            if c_dist > stats["max_cam_pos_err_wu"]:
                stats["max_cam_pos_err_wu"] = c_dist
                stats["max_cam_pos_err_tick"] = pt
            stats["max_cam_angle_err_deg"] = max(stats["max_cam_angle_err_deg"], c_ang)
            stats["max_fov_err_deg"] = max(stats["max_fov_err_deg"], c_fov)
            if c_dist > cam_tol or c_ang > 12.0 or c_fov > fov_tol:
                record_first(
                    "camera",
                    pt,
                    f"pos_err={c_dist:.3f}wu ang_err={c_ang:.1f}deg fov={ocam['fov']:.1f}/{pcam['fov']:.1f} "
                    f"(oracle={ocam['pos']} vs port={pcam['pos']})",
                )

        # 6. HaloScript globals
        og, pg = o.get("globals", []), p.get("globals", [])
        n_g = min(len(og), len(pg))
        for gi in range(n_g):
            if not values_match(og[gi], pg[gi]):
                stats["globals_diverged_indices"].add(gi)
                record_first("globals", pt, f"global[{gi}] oracle={og[gi]} (0x{og[gi]&0xFFFFFFFF:08X}) != port={pg[gi]} (0x{pg[gi]&0xFFFFFFFF:08X})")

        # 7. Named cutscene/mission bipeds (`name >= 0`)
        o_named = {b["name"]: b for b in o.get("bipeds", []) if b.get("name", -1) >= 0}
        p_named = {b["name"]: b for b in p.get("bipeds", []) if b.get("name", -1) >= 0}
        for name_idx, pb in p_named.items():
            ob = o_named.get(name_idx)
            if ob is not None:
                stats["named_biped_pairs"] += 1
                bd = vec3_dist(ob["pos"], pb["pos"])
                if bd > stats["named_biped_max_err_wu"]:
                    stats["named_biped_max_err_wu"] = bd
                    stats["named_biped_worst"] = {
                        "tick": pt, "name_idx": name_idx, "err_wu": round(bd, 3),
                        "oracle_pos": ob["pos"], "port_pos": pb["pos"],
                    }
                if bd > pos_tol:
                    record_first(
                        "bipeds_named",
                        pt,
                        f"named biped[{name_idx}] err={bd:.3f}wu (oracle={ob['pos']} vs port={pb['pos']})",
                    )

        # 8. Active AI/NPC biped count drift
        o_ai_cnt = sum(1 for b in o.get("bipeds", []) if b.get("ai", -1) >= 0)
        p_ai_cnt = sum(1 for b in p.get("bipeds", []) if b.get("ai", -1) >= 0)
        if abs(o_ai_cnt - p_ai_cnt) >= 4 and pt >= 5:
            record_first("bipeds_ai", pt, f"active AI actors oracle={o_ai_cnt} vs port={p_ai_cnt}")

    tc = max(1, stats["ticks_compared"])
    stats["globals_diverged_indices"] = sorted(stats["globals_diverged_indices"])
    summary = {
        "ticks_compared": stats["ticks_compared"],
        "offset_oracle_minus_port": offset,
        "bsp_match_pct": round(100.0 * stats["bsp_match_ticks"] / tc, 1),
        "cin_match_pct": round(100.0 * stats["cin_match_ticks"] / tc, 1),
        "lb_match_pct": round(100.0 * stats["lb_match_ticks"] / tc, 1),
        "inp_match_pct": round(100.0 * stats["inp_match_ticks"] / tc, 1),
        "max_player_pos_err_wu": round(stats["max_player_pos_err_wu"], 4),
        "max_player_pos_err_tick": stats["max_player_pos_err_tick"],
        "max_cam_pos_err_wu": round(stats["max_cam_pos_err_wu"], 4),
        "max_cam_pos_err_tick": stats["max_cam_pos_err_tick"],
        "max_cam_angle_err_deg": round(stats["max_cam_angle_err_deg"], 2),
        "max_fov_err_deg": round(stats["max_fov_err_deg"], 2),
        "named_biped_pairs": stats["named_biped_pairs"],
        "named_biped_max_err_wu": round(stats["named_biped_max_err_wu"], 3),
        "named_biped_worst": stats["named_biped_worst"],
        "wall_crossings": stats["total_wall_crossings"],
        "wall_blocks": stats["total_wall_blocks"],
        "nan_or_fall_ticks": stats["nan_or_fall_ticks"],
        "globals_diverged_count": len(stats["globals_diverged_indices"]),
        "globals_diverged_indices": stats["globals_diverged_indices"][:24],
        "first_divergences": first_div,
    }
    return summary


def print_report(map_label: str, rep: dict):
    print(f"\n==================== ORACLE DIFF REPORT: {map_label} ====================")
    print(f"Ticks compared : {rep['ticks_compared']}  (oracle = port + {rep['offset_oracle_minus_port']})")
    print(f"BSP lockstep   : {rep['bsp_match_pct']}%")
    print(f"Cinematic sync : cin={rep['cin_match_pct']}%  lb={rep['lb_match_pct']}%  inp={rep['inp_match_pct']}%")
    print(f"Player max err : {rep['max_player_pos_err_wu']:.3f} wu (at tick {rep['max_player_pos_err_tick']})")
    print(f"Camera max err : pos={rep['max_cam_pos_err_wu']:.3f} wu (t={rep['max_cam_pos_err_tick']}), ang={rep['max_cam_angle_err_deg']:.1f} deg, fov={rep['max_fov_err_deg']:.1f} deg")
    print(f"Named bipeds   : {rep['named_biped_pairs']} pairs, max_err={rep['named_biped_max_err_wu']:.3f} wu"
          + (f" ({rep['named_biped_worst']})" if rep["named_biped_worst"] else ""))
    print(f"HS globals diff: {rep['globals_diverged_count']} indices {rep['globals_diverged_indices']}")
    print(f"Invariants     : wall_crossings={rep['wall_crossings']} (target 0), wall_blocks={rep['wall_blocks']}, nan_or_fall={rep['nan_or_fall_ticks']}")
    print("--- First Diverging Tick Per Subsystem (Option 2 Source Hints) ---")
    if not rep["first_divergences"]:
        print("  ALL SUBSYSTEMS LOCKSTEP CLEAN!")
    else:
        for k, v in sorted(rep["first_divergences"].items(), key=lambda kv: kv[1]["tick"]):
            print(f"  [t={v['tick']:4d}] {k:14s}: {v['detail']}")
            if v["source_hint"]:
                print(f"             -> {v['source_hint']}")
    print("=========================================================================\n")


def main():
    ap = argparse.ArgumentParser(description="Tick-by-tick OpenCE vs halo-sim parity diff engine")
    ap.add_argument("--map", default="a10", help="Map name (a10, a30, b30, bloodgulch, beavercreek)")
    ap.add_argument("--oracle", type=Path, help="Existing OpenCE JSONL trace (skips launching OpenCE)")
    ap.add_argument("--port", type=Path, help="Existing halo-trace JSONL trace (skips launching halo-trace)")
    ap.add_argument("--ticks", type=int, default=600, help="Ticks to capture when running both engines")
    ap.add_argument("--seed", default="0xDEADBEEF", help="Shared Blam! PRNG seed")
    ap.add_argument("--replay", default=None, help="Shared 8-byte/tick .inp replay file")
    ap.add_argument("--skip-cin-at", type=int, default=None, help="Tick to skip cutscene in halo-trace")
    ap.add_argument("--packs", type=Path, default=DEFAULT_PACKS, help="Path to cooked packs dir")
    ap.add_argument("--offset", type=int, default=None, help="Manual oracle_tick - port_tick offset")
    ap.add_argument("--pos-tol", type=float, default=0.35, help="Position tolerance in world units")
    ap.add_argument("--cam-tol", type=float, default=0.50, help="Camera position tolerance in world units")
    ap.add_argument("--fov-tol", type=float, default=3.0, help="Camera FOV tolerance in degrees")
    ap.add_argument("--out", type=Path, default=None, help="Write JSON diff report to file")
    ap.add_argument("--work-dir", type=Path, default=Path("/tmp/oracle_diff_run"), help="Trace output directory")
    args = ap.parse_args()

    if args.oracle and args.port:
        o_path, p_path = args.oracle, args.port
    else:
        o_path, p_path = run_capture(args.map, args.ticks, args.seed, args.replay, args.packs, args.work_dir, args.skip_cin_at)

    o_rows = load_jsonl(o_path)
    p_rows = load_jsonl(p_path)
    rep = compare_traces(o_rows, p_rows, args.offset, args.pos_tol, args.cam_tol, args.fov_tol)
    print_report(args.map, rep)
    if args.out:
        args.out.parent.mkdir(parents=True, exist_ok=True)
        args.out.write_text(json.dumps(rep, indent=2))
        print(f"[oracle_diff] Saved report -> {args.out}")
    # Fail exit code if hard physical invariants break (wall clipping or NaN/falls)
    if rep["wall_crossings"] > 0 or rep["nan_or_fall_ticks"] > 0:
        sys.exit(2)


if __name__ == "__main__":
    main()
