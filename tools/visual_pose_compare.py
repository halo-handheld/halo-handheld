#!/usr/bin/env python3
"""
tools/visual_pose_compare.py — Option 3: Same-Camera-Pose & Real-Gameplay Visual Parity Comparator

100% zero-dependency (Python stdlib + ffmpeg). Compares reference frames (from native Mac
OpenCE `HALO_SCREENSHOT_DIR` OR retail Halo CE captures in `tools/halo_ce_ref/<map>/`)
against PSP/PPSSPP captures using FIVE orthogonal structural visual metrics that global
color histograms miss:

  1. Multi-scale Structural SSIM (luminance/contrast/structure on unletterboxed playfield)
  2. 8x6 Spatial Grid NCC (catches missing Pelicans, wrong-side wingmen, horizon shift)
  3. Sobel Edge Structure Overlap (cosine similarity of gradient magnitude — invariant to
     PSP 16-bit shading/specular approximations while catching missing geometry/silhouettes)
  4. 3x2 Regional Chroma/Color Similarity (catches dark-olive Pelican, wrong river blue, fog washout)
  5. Vertical Horizon Profile Correlation (catches camera pitch / skybox vertical mismatch)

Outputs a machine-readable JSON verdict + a 3-column visual diff sheet ([Ref | Port | 3x Diff]).
"""

from __future__ import annotations

import argparse
import json
import math
import os
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
OPENCE_BIN = ROOT / ".oracle" / "opence" / "build" / "macos" / "halo"
OPENCE_ASSETS = ROOT / ".oracle" / "opence" / "assets"
FFMPEG = shutil.which("ffmpeg") or "/opt/homebrew/bin/ffmpeg"

THRESHOLDS = {
    "same_pose": {
        "ssim": 0.40,
        "spatial_ncc": 0.45,
        "edge_sim": 0.48,
        "chroma_sim": 0.78,
        "horizon_corr": 0.55,
        "composite": 0.55,
    },
    "retail_cutscene": {
        "ssim": 0.30,
        "spatial_ncc": 0.35,
        "edge_sim": 0.45,
        "chroma_sim": 0.76,
        "horizon_corr": 0.45,
        "composite": 0.50,
    },
    "retail_gameplay": {
        "ssim": 0.25,
        "spatial_ncc": 0.30,
        "edge_sim": 0.42,
        "chroma_sim": 0.75,
        "horizon_corr": 0.35,
        "composite": 0.45,
    },
}


def decode_rgb_unletterboxed(path: Path, w: int = 120, h: int = 68) -> bytes:
    """Decode image via ffmpeg, crop black letterbox/pillarbox borders, resize to w x h RGB24."""
    # First decode at 160x120 to detect active playfield bounding box reliably
    dw, dh = 160, 120
    raw = subprocess.check_output(
        [FFMPEG, "-v", "error", "-i", str(path), "-vf", f"scale={dw}:{dh}", "-f", "rawvideo", "-pix_fmt", "rgb24", "-"]
    )
    if len(raw) < dw * dh * 3:
        raise RuntimeError(f"ffmpeg decode failed for {path}")

    def row_luma(y: int) -> float:
        # Use median luma across row so thin debug HUD text in a black letterbox bar still strips cleanly
        off = y * dw * 3
        vals = []
        for x in range(0, dw, 4):
            i = off + x * 3
            vals.append(0.299 * raw[i] + 0.587 * raw[i + 1] + 0.114 * raw[i + 2])
        vals.sort()
        return vals[len(vals) // 2]

    def col_luma(x: int, y0: int, y1: int) -> float:
        s = 0.0
        n = 0
        for y in range(y0, y1, 3):
            i = (y * dw + x) * 3
            s += 0.299 * raw[i] + 0.587 * raw[i + 1] + 0.114 * raw[i + 2]
            n += 1
        return s / max(1, n)

    top = 0
    while top < dh // 3 and row_luma(top) < 8.0:
        top += 1
    bot = dh - 1
    while bot > (2 * dh) // 3 and row_luma(bot) < 8.0:
        bot -= 1
    if bot - top < dh // 3:
        top, bot = 0, dh - 1

    left = 0
    while left < dw // 4 and col_luma(left, top, bot + 1) < 8.0:
        left += 1
    right = dw - 1
    while right > (3 * dw) // 4 and col_luma(right, top, bot + 1) < 8.0:
        right -= 1
    if right - left < dw // 3:
        left, right = 0, dw - 1

    # Resample cropped active region to w x h using nearest/bilinear in pure Python (fast at 120x68)
    cw = max(1, right - left + 1)
    ch = max(1, bot - top + 1)
    out = bytearray(w * h * 3)
    oi = 0
    for yy in range(h):
        sy = top + int((yy + 0.5) * ch / h)
        sy = min(bot, max(top, sy))
        row_off = sy * dw * 3
        for xx in range(w):
            sx = left + int((xx + 0.5) * cw / w)
            sx = min(right, max(left, sx))
            si = row_off + sx * 3
            out[oi] = raw[si]
            out[oi + 1] = raw[si + 1]
            out[oi + 2] = raw[si + 2]
            oi += 3
    return bytes(out)


def rgb_to_gray(rgb: bytes) -> list[float]:
    n = len(rgb) // 3
    return [0.299 * rgb[i * 3] + 0.587 * rgb[i * 3 + 1] + 0.114 * rgb[i * 3 + 2] for i in range(n)]


def downsample_gray(g: list[float], w: int, h: int, nw: int, nh: int) -> list[float]:
    out = []
    for by in range(nh):
        y0 = (by * h) // nh
        y1 = max(y0 + 1, ((by + 1) * h) // nh)
        for bx in range(nw):
            x0 = (bx * w) // nw
            x1 = max(x0 + 1, ((bx + 1) * w) // nw)
            s = 0.0
            cnt = 0
            for y in range(y0, y1):
                off = y * w
                for x in range(x0, x1):
                    s += g[off + x]
                    cnt += 1
            out.append(s / max(1, cnt))
    return out


def compute_ssim(a: list[float], b: list[float], w: int, h: int, win: int = 8) -> float:
    c1 = (0.01 * 255.0) ** 2
    c2 = (0.03 * 255.0) ** 2
    scores = []
    for by in range(0, h - win + 1, win // 2):
        for bx in range(0, w - win + 1, win // 2):
            va_list = []
            vb_list = []
            for y in range(by, by + win):
                off = y * w + bx
                va_list.extend(a[off : off + win])
                vb_list.extend(b[off : off + win])
            n = len(va_list)
            ma = sum(va_list) / n
            mb = sum(vb_list) / n
            va = sum((x - ma) ** 2 for x in va_list) / n
            vb = sum((y - mb) ** 2 for y in vb_list) / n
            cov = sum((x - ma) * (y - mb) for x, y in zip(va_list, vb_list)) / n
            num = (2 * ma * mb + c1) * (2 * cov + c2)
            den = (ma * ma + mb * mb + c1) * (va + vb + c2)
            scores.append(num / max(den, 1e-6))
    return sum(scores) / max(1, len(scores))


def compute_ncc(a: list[float], b: list[float]) -> float:
    n = len(a)
    if n == 0:
        return 0.0
    ma = sum(a) / n
    mb = sum(b) / n
    num = sum((x - ma) * (y - mb) for x, y in zip(a, b))
    da = math.sqrt(sum((x - ma) ** 2 for x in a))
    db = math.sqrt(sum((y - mb) ** 2 for y in b))
    if da < 1e-5 or db < 1e-5:
        return 1.0 if abs(ma - mb) < 10.0 else 0.0
    return num / (da * db)


def sobel_mag(g: list[float], w: int, h: int) -> list[float]:
    out = []
    for y in range(1, h - 1):
        row = y * w
        for x in range(1, w - 1):
            tl, tc, tr = g[row - w + x - 1], g[row - w + x], g[row - w + x + 1]
            ml, mr = g[row + x - 1], g[row + x + 1]
            bl, bc, br = g[row + w + x - 1], g[row + w + x], g[row + w + x + 1]
            gx = -tl + tr - 2 * ml + 2 * mr - bl + br
            gy = -tl - 2 * tc - tr + bl + 2 * bc + br
            out.append(math.hypot(gx, gy))
    return out


def cosine_sim(a: list[float], b: list[float]) -> float:
    dot = sum(x * y for x, y in zip(a, b))
    na = math.sqrt(sum(x * x for x in a))
    nb = math.sqrt(sum(y * y for y in b))
    if na < 1e-6 or nb < 1e-6:
        return 1.0 if na < 1e-6 and nb < 1e-6 else 0.0
    return dot / (na * nb)


def compute_regional_chroma(rgb_a: bytes, rgb_b: bytes, w: int, h: int, cols: int = 3, rows: int = 2) -> float:
    sims = []
    for ry in range(rows):
        y0 = (ry * h) // rows
        y1 = ((ry + 1) * h) // rows
        for cx in range(cols):
            x0 = (cx * w) // cols
            x1 = ((cx + 1) * w) // cols
            ra = ga = ba = rb = gb = bb = 0.0
            cnt = 0
            for y in range(y0, y1):
                row_off = y * w * 3
                for x in range(x0, x1):
                    i = row_off + x * 3
                    ra += rgb_a[i]; ga += rgb_a[i + 1]; ba += rgb_a[i + 2]
                    rb += rgb_b[i]; gb += rgb_b[i + 1]; bb += rgb_b[i + 2]
                    cnt += 1
            va = [ra / cnt, ga / cnt, ba / cnt]
            vb = [rb / cnt, gb / cnt, bb / cnt]
            dist = math.sqrt(sum((va[k] - vb[k]) ** 2 for k in range(3))) / (255.0 * math.sqrt(3.0))
            cs = cosine_sim(va, vb)
            sims.append(0.5 * cs + 0.5 * max(0.0, 1.0 - dist * 2.0))
    return sum(sims) / max(1, len(sims))


def compare_pair(ref_path: Path, port_path: Path) -> tuple[dict, bytes]:
    w, h = 120, 68
    rgb_r = decode_rgb_unletterboxed(ref_path, w, h)
    rgb_p = decode_rgb_unletterboxed(port_path, w, h)
    g_r = rgb_to_gray(rgb_r)
    g_p = rgb_to_gray(rgb_p)

    ssim = compute_ssim(g_r, g_p, w, h, win=8)
    grid_r = downsample_gray(g_r, w, h, 8, 6)
    grid_p = downsample_gray(g_p, w, h, 8, 6)
    spatial_ncc = max(0.0, compute_ncc(grid_r, grid_p))

    eg_r = sobel_mag(downsample_gray(g_r, w, h, 60, 34), 60, 34)
    eg_p = sobel_mag(downsample_gray(g_p, w, h, 60, 34), 60, 34)
    edge_sim = cosine_sim(eg_r, eg_p)

    chroma_sim = compute_regional_chroma(rgb_r, rgb_p, w, h, 3, 2)

    row_r = [sum(g_r[y * w : (y + 1) * w]) / w for y in range(0, h, 2)]
    row_p = [sum(g_p[y * w : (y + 1) * w]) / w for y in range(0, h, 2)]
    horizon_corr = max(0.0, compute_ncc(row_r, row_p))

    composite = (
        0.25 * max(0.0, ssim)
        + 0.25 * spatial_ncc
        + 0.20 * edge_sim
        + 0.15 * chroma_sim
        + 0.15 * horizon_corr
    )

    # Build 3-panel raw RGB row (360 x 68): [Reference | PSP Port | 3x Amplified Abs Diff]
    strip_w = w * 3
    strip = bytearray(strip_w * h * 3)
    for y in range(h):
        for x in range(w):
            si = (y * w + x) * 3
            r1, g1, b1 = rgb_r[si], rgb_r[si + 1], rgb_r[si + 2]
            r2, g2, b2 = rgb_p[si], rgb_p[si + 1], rgb_p[si + 2]
            # Panel 0: Ref
            d0 = (y * strip_w + x) * 3
            strip[d0 : d0 + 3] = bytes((r1, g1, b1))
            # Panel 1: Port
            d1 = (y * strip_w + w + x) * 3
            strip[d1 : d1 + 3] = bytes((r2, g2, b2))
            # Panel 2: 3x Diff
            d2 = (y * strip_w + 2 * w + x) * 3
            strip[d2] = min(255, abs(r1 - r2) * 3)
            strip[d2 + 1] = min(255, abs(g1 - g2) * 3)
            strip[d2 + 2] = min(255, abs(b1 - b2) * 3)

    metrics = {
        "ref": str(ref_path),
        "port": str(port_path),
        "ssim": round(ssim, 4),
        "spatial_ncc": round(spatial_ncc, 4),
        "edge_sim": round(edge_sim, 4),
        "chroma_sim": round(chroma_sim, 4),
        "horizon_corr": round(horizon_corr, 4),
        "composite": round(composite, 4),
    }
    return metrics, bytes(strip)


def list_images(d: Path) -> list[Path]:
    exts = {".png", ".jpg", ".jpeg", ".bmp"}
    imgs = sorted([p for p in d.iterdir() if p.is_file() and p.suffix.lower() in exts])
    # If harness dir contains splice_*.png alongside contact_sheet/parity_vs_ce, select only splice frames
    splices = [p for p in imgs if p.name.startswith("splice_")]
    return splices if splices else imgs


def capture_opence_shots(map_name: str, ticks: int, every: int, seed: str, out_dir: Path, replay: str | None = None):
    out_dir.mkdir(parents=True, exist_ok=True)
    for f in list_images(out_dir):
        f.unlink()
    env = os.environ.copy()
    env.update({
        "HALO_DATA_ROOT": str(OPENCE_ASSETS),
        "HALO_HIDDEN_WINDOW": "1",
        "HALO_NO_AUDIO": "1",
        "HALO_INTERPOLATION": "0",
        "HALO_ORACLE_MAP": map_name,
        "HALO_ORACLE_SEED": seed,
        "HALO_ORACLE_TICKS": str(ticks),
        "HALO_ORACLE_TRACE": str(out_dir / "trace.jsonl"),
        "HALO_SCREENSHOT_DIR": str(out_dir),
        "HALO_SCREENSHOT_EVERY": str(every),
    })
    if replay:
        env["HALO_ORACLE_REPLAY"] = str(Path(replay).resolve())
    print(f"[visual_pose_compare] Capturing OpenCE reference shots ({map_name}, {ticks} ticks, every {every})...")
    subprocess.run([str(OPENCE_BIN)], env=env, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, check=True)
    return list_images(out_dir)


def main():
    ap = argparse.ArgumentParser(description="Option 3: Structural visual parity comparator (OpenCE/Retail CE vs PSP)")
    ap.add_argument("--ref", type=Path, help="Single reference image (OpenCE or retail CE)")
    ap.add_argument("--port", type=Path, help="Single port image (PPSSPP / PSP)")
    ap.add_argument("--ref-dir", type=Path, help="Directory of reference frames")
    ap.add_argument("--port-dir", type=Path, help="Directory of port frames (auto-filters splice_*.png)")
    ap.add_argument("--capture-opence", action="store_true", help="Capture fresh OpenCE frames headlessly as --ref-dir")
    ap.add_argument("--map", default="a30", help="Map name for --capture-opence")
    ap.add_argument("--ticks", type=int, default=180, help="Ticks for --capture-opence")
    ap.add_argument("--every", type=int, default=30, help="Screenshot stride in frames for --capture-opence")
    ap.add_argument("--seed", default="0xDEADBEEF", help="PRNG seed for --capture-opence")
    ap.add_argument("--replay", default=None, help="Shared .inp replay for --capture-opence")
    ap.add_argument("--mode", choices=list(THRESHOLDS.keys()), default="retail_cutscene", help="Tolerance profile")
    ap.add_argument("--max-pairs", type=int, default=12, help="Max frame pairs to compare & stitch")
    ap.add_argument("--sheet", type=Path, default=Path("/tmp/visual_pose_sheet.png"), help="Output 3-panel diff sheet")
    ap.add_argument("--out", type=Path, default=None, help="Output JSON report")
    args = ap.parse_args()

    pairs: list[tuple[Path, Path]] = []
    if args.ref and args.port:
        pairs = [(args.ref, args.port)]
    else:
        ref_dir = args.ref_dir
        if args.capture_opence:
            ref_dir = Path(f"/tmp/opence_shots_{args.map}")
            capture_opence_shots(args.map, args.ticks, args.every, args.seed, ref_dir, args.replay)
        if not ref_dir or not args.port_dir:
            ap.error("Provide (--ref and --port) OR (--ref-dir/--capture-opence and --port-dir)")
        r_imgs = list_images(ref_dir)
        p_imgs = list_images(args.port_dir)
        if not r_imgs or not p_imgs:
            raise SystemExit(f"Empty image dirs: ref={len(r_imgs)}, port={len(p_imgs)}")
        n = min(len(r_imgs), len(p_imgs), args.max_pairs)
        for i in range(n):
            ri = int(i * (len(r_imgs) - 1) / max(1, n - 1)) if n > 1 else 0
            pi = int(i * (len(p_imgs) - 1) / max(1, n - 1)) if n > 1 else 0
            pairs.append((r_imgs[ri], p_imgs[pi]))

    results = []
    raw_strips = []
    for rp, pp in pairs:
        m, strip = compare_pair(rp, pp)
        results.append(m)
        raw_strips.append(strip)

    # Encode vertical stacked 3-panel diff sheet at 2x scale (720 x 136*N) cleanly via ffmpeg
    if raw_strips:
        sw, sh_row = 360, 68
        total_h = sh_row * len(raw_strips)
        blob = b"".join(raw_strips)
        args.sheet.parent.mkdir(parents=True, exist_ok=True)
        p = subprocess.run(
            [
                FFMPEG, "-y", "-v", "error",
                "-f", "rawvideo", "-pix_fmt", "rgb24", "-s", f"{sw}x{total_h}", "-i", "-",
                "-vf", f"scale={sw*2}:{total_h*2}:flags=neighbor",
                str(args.sheet),
            ],
            input=blob,
            check=True,
        )

    def avg(key: str) -> float:
        return round(sum(r[key] for r in results) / max(1, len(results)), 4)

    summary = {
        "mode": args.mode,
        "pairs": len(results),
        "avg_ssim": avg("ssim"),
        "avg_spatial_ncc": avg("spatial_ncc"),
        "avg_edge_sim": avg("edge_sim"),
        "avg_chroma_sim": avg("chroma_sim"),
        "avg_horizon_corr": avg("horizon_corr"),
        "avg_composite": avg("composite"),
        "thresholds": THRESHOLDS[args.mode],
        "sheet": str(args.sheet),
    }
    th = THRESHOLDS[args.mode]
    checks = {
        "ssim_ok": summary["avg_ssim"] >= th["ssim"],
        "spatial_ncc_ok": summary["avg_spatial_ncc"] >= th["spatial_ncc"],
        "edge_sim_ok": summary["avg_edge_sim"] >= th["edge_sim"],
        "chroma_sim_ok": summary["avg_chroma_sim"] >= th["chroma_sim"],
        "horizon_corr_ok": summary["avg_horizon_corr"] >= th["horizon_corr"],
        "composite_ok": summary["avg_composite"] >= th["composite"],
    }
    summary["checks"] = checks
    summary["passed"] = all(checks.values())
    summary["frames"] = results

    print(f"\n=== VISUAL POSE COMPARE ({args.mode}, {len(results)} pairs) ===")
    print(f"  Composite : {summary['avg_composite']*100:.1f}% (min {th['composite']*100:.0f}%)")
    print(f"  SSIM      : {summary['avg_ssim']:.3f} (min {th['ssim']:.2f})")
    print(f"  8x6 NCC   : {summary['avg_spatial_ncc']:.3f} (min {th['spatial_ncc']:.2f})")
    print(f"  Sobel Edge: {summary['avg_edge_sim']:.3f} (min {th['edge_sim']:.2f})")
    print(f"  3x2 Chroma: {summary['avg_chroma_sim']:.3f} (min {th['chroma_sim']:.2f})")
    print(f"  Horizon   : {summary['avg_horizon_corr']:.3f} (min {th['horizon_corr']:.2f})")
    print(f"  Verdict   : {'PASS' if summary['passed'] else 'FAIL'}  |  Sheet: {args.sheet}")
    if args.out:
        args.out.parent.mkdir(parents=True, exist_ok=True)
        args.out.write_text(json.dumps(summary, indent=2))
    sys.exit(0 if summary["passed"] else 1)


if __name__ == "__main__":
    main()
