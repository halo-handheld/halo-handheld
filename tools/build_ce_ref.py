#!/usr/bin/env python3
"""
Deterministic Halo CE Reference Splicer (token-saving helper).
Splices retail Halo CE gameplay recordings (~/Desktop/haloce-gameplay/*.mp4) into
480x272 PSP-resolution keyframes, contact sheets, and compact JSON color/composition/cutscene
parity signatures stored in tools/halo_ce_ref/<level>/ for tools/harness.py!
"""
import argparse, json, math, os, subprocess, sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
REF_DIR = ROOT / "tools" / "halo_ce_ref"
DEFAULT_SRC_DIR = Path.home() / "Desktop" / "haloce-gameplay"

LEVEL_VIDEOS = {
    "a10": "level-pillar-of-autumn.mp4",
    "a30": "level-halo.mp4",
    "b30": "level-sielnt-cartagropher.mp4",
}


def find_ffmpeg():
    for c in ["/opt/homebrew/bin/ffmpeg", "/usr/local/bin/ffmpeg", "ffmpeg"]:
        if os.path.exists(c) or c == "ffmpeg":
            return c
    return "ffmpeg"


def find_ffprobe():
    for c in ["/opt/homebrew/bin/ffprobe", "/usr/local/bin/ffprobe", "ffprobe"]:
        if os.path.exists(c) or c == "ffprobe":
            return c
    return "ffprobe"


def video_duration(path: Path) -> float:
    out = subprocess.check_output(
        [find_ffprobe(), "-v", "error", "-show_entries", "format=duration",
         "-of", "default=noprint_wrappers=1:nokey=1", str(path)],
        text=True,
    ).strip()
    return float(out)


def analyze_rgb_frame(buf: bytes, w: int = 480, h: int = 272) -> dict:
    """Compute compact 12-bin RGB histogram + sky/ground/luma/letterbox signature for 480x272 RGB24."""
    hist = [0] * 12  # 4 bins each for R, G, B (0..63, 64..127, 128..191, 192..255)
    r_sum = g_sum = b_sum = 0
    luma_sum = 0.0
    n = 0
    sky_top = top_n = 0
    earth_bot = bot_n = 0
    top_bar_dark = top_bar_n = 0
    bot_bar_dark = bot_bar_n = 0

    for y in range(0, h, 4):
        row = y * w * 3
        is_top_bar = y < int(h * 0.11)
        is_bot_bar = y >= int(h * 0.89)
        is_top40 = int(h * 0.12) <= y < int(h * 0.45)
        is_bot40 = int(h * 0.55) <= y < int(h * 0.88)
        for x in range(0, w, 4):
            idx = row + x * 3
            r, g, b = buf[idx], buf[idx + 1], buf[idx + 2]
            luma = 0.299 * r + 0.587 * g + 0.114 * b
            if is_top_bar:
                top_bar_n += 1
                if luma < 18.0:
                    top_bar_dark += 1
            if is_bot_bar:
                bot_bar_n += 1
                if luma < 18.0:
                    bot_bar_dark += 1
            if not (is_top_bar or is_bot_bar):
                hist[r >> 6] += 1
                hist[4 + (g >> 6)] += 1
                hist[8 + (b >> 6)] += 1
                r_sum += r
                g_sum += g
                b_sum += b
                luma_sum += luma
                n += 1
            if is_top40:
                top_n += 1
                if b > r + 10 and b > 65:
                    sky_top += 1
            if is_bot40:
                bot_n += 1
                if (g >= b or r >= b) and luma > 20.0:
                    earth_bot += 1

    n = max(1, n)
    norm_r = sum(hist[0:4]) or 1
    norm_g = sum(hist[4:8]) or 1
    norm_b = sum(hist[8:12]) or 1
    h_vec = [round(x / norm_r, 4) for x in hist[0:4]] + \
            [round(x / norm_g, 4) for x in hist[4:8]] + \
            [round(x / norm_b, 4) for x in hist[8:12]]
    letterboxed = (top_bar_dark / max(1, top_bar_n) >= 0.80) and (bot_bar_dark / max(1, bot_bar_n) >= 0.80)
    return {
        "mean_rgb": [round(r_sum / n, 1), round(g_sum / n, 1), round(b_sum / n, 1)],
        "mean_luma": round(luma_sum / n, 1),
        "hist12": h_vec,
        "sky_top_ratio": round(sky_top / max(1, top_n), 3),
        "earth_bot_ratio": round(earth_bot / max(1, bot_n), 3),
        "letterboxed": letterboxed,
    }


def extract_frame_and_sig(ffmpeg: str, src: Path, t: float, out_png: Path) -> dict:
    # Fast input-seek (-ss before -i) -> scales to 480x272 PNG
    subprocess.run(
        [ffmpeg, "-y", "-v", "error", "-ss", f"{t:.2f}", "-i", str(src),
         "-frames:v", "1", "-vf", "scale=480:272:flags=lanczos", str(out_png)],
        check=True,
    )
    raw = subprocess.check_output(
        [ffmpeg, "-v", "error", "-i", str(out_png), "-f", "rawvideo", "-pix_fmt", "rgb24", "-"]
    )
    sig = analyze_rgb_frame(raw, 480, 272)
    sig["t"] = round(t, 2)
    sig["file"] = out_png.name
    return sig


def make_contact_sheet(ffmpeg: str, pattern: str, cols: int, rows: int, out_png: Path):
    subprocess.run(
        [ffmpeg, "-y", "-v", "error", "-i", pattern,
         "-vf", f"scale=240:136,tile={cols}x{rows}", str(out_png)],
        check=True,
    )


def build_level_ref(level: str, src_dir: Path, cut_secs: int = 120, cut_step: int = 4, gp_samples: int = 24):
    ffmpeg = find_ffmpeg()
    src = src_dir / LEVEL_VIDEOS[level]
    if not src.exists():
        print(f"[build_ce_ref] SKIP {level}: missing {src}", file=sys.stderr)
        return
    dur = video_duration(src)
    out = REF_DIR / level
    (out / "cutscene").mkdir(parents=True, exist_ok=True)
    (out / "gameplay").mkdir(parents=True, exist_ok=True)

    print(f"[build_ce_ref:{level}] Source {src.name} ({dur:.1f}s) -> {out}")
    cut_sigs = []
    times_cut = [t for t in range(2, min(int(dur) - 2, cut_secs) + 1, cut_step)]
    for i, t in enumerate(times_cut, 1):
        png = out / "cutscene" / f"cut_{i:02d}.png"
        cut_sigs.append(extract_frame_and_sig(ffmpeg, src, float(t), png))
    cols = 5
    rows = math.ceil(len(times_cut) / cols)
    make_contact_sheet(ffmpeg, str(out / "cutscene" / "cut_%02d.png"), cols, rows, out / "ref_cutscene_sheet.png")

    gp_start = min(dur * 0.12, float(cut_secs + 15))
    gp_end = max(gp_start + 30.0, dur - 20.0)
    gp_step = (gp_end - gp_start) / max(1, gp_samples - 1)
    gp_sigs = []
    for i in range(gp_samples):
        t = gp_start + i * gp_step
        png = out / "gameplay" / f"gp_{i+1:02d}.png"
        gp_sigs.append(extract_frame_and_sig(ffmpeg, src, t, png))
    make_contact_sheet(ffmpeg, str(out / "gameplay" / "gp_%02d.png"), 6, math.ceil(gp_samples / 6), out / "ref_gameplay_sheet.png")

    def avg_sig(sigs):
        n = max(1, len(sigs))
        return {
            "mean_rgb": [round(sum(s["mean_rgb"][k] for s in sigs) / n, 1) for k in range(3)],
            "mean_luma": round(sum(s["mean_luma"] for s in sigs) / n, 1),
            "hist12": [round(sum(s["hist12"][k] for s in sigs) / n, 4) for k in range(12)],
            "sky_top_ratio": round(sum(s["sky_top_ratio"] for s in sigs) / n, 3),
            "earth_bot_ratio": round(sum(s["earth_bot_ratio"] for s in sigs) / n, 3),
            "letterbox_ratio": round(sum(1 for s in sigs if s["letterboxed"]) / n, 3),
        }

    # Estimate cutscene end timestamp (last letterboxed frame in opening window)
    lb_times = [s["t"] for s in cut_sigs if s["letterboxed"]]
    meta = {
        "level": level,
        "source_video": str(src),
        "duration_s": round(dur, 1),
        "cutscene_window_s": cut_secs,
        "cutscene_step_s": cut_step,
        "estimated_cutscene_end_s": max(lb_times) if lb_times else 0.0,
        "cutscene_avg": avg_sig(cut_sigs),
        "gameplay_avg": avg_sig(gp_sigs),
        "cutscene_frames": cut_sigs,
        "gameplay_frames": gp_sigs,
    }
    (out / "ref_signature.json").write_text(json.dumps(meta, indent=2))
    print(f"[build_ce_ref:{level}] Built {len(cut_sigs)} cutscene + {len(gp_sigs)} gameplay refs | est_cutscene_end={meta['estimated_cutscene_end_s']}s")
    print(f"  Cutscene sheet: {out / 'ref_cutscene_sheet.png'}")
    print(f"  Gameplay sheet: {out / 'ref_gameplay_sheet.png'}")


if __name__ == "__main__":
    ap = argparse.ArgumentParser()
    ap.add_argument("levels", nargs="*", default=["a30", "a10", "b30"])
    ap.add_argument("--src-dir", default=str(DEFAULT_SRC_DIR))
    args = ap.parse_args()
    for lv in args.levels:
        cut_s = 120 if lv in ("a30", "b30") else 180
        cut_st = 4 if lv in ("a30", "b30") else 6
        build_level_ref(lv, Path(args.src_dir), cut_secs=cut_s, cut_step=cut_st, gp_samples=24)
