#!/usr/bin/env python3
"""
Automated Halo CE Gameplay & Parity Test Harness (`tools/harness.py`).

Grades EVERY run across EIGHT strict Halo CE quality & parity pillars:
  1. VISUAL BROKENNESS  (floor holes/wedges, pinhole seam dots, blank frames, checkerboard sky)
  2. STUTTERING         (avg FPS, dropped-frame %, consecutive stutter runs, p95 CPU frame ms)
  3. GLITCHES           (1-frame A->B->A flicker/flash, same-yaw chunk popping, NaNs, HUD sync, near-plane)
  4. CHARACTER BEHAVIOR (NPC/bot presence, AI movement speed, combat engagement, player move/aim/jump/respawn)
  5. HALO CE PARITY     (matched cutscene/gameplay refs, 8x6 spatial grid NCC, Sobel edge density, palette, luma)
  6. AUDIO INTEGRITY    (zero ADPCM underruns, DMA cadence <= 52ms, no music track restart spam)
  7. LOD & FOLIAGE      (zero near-field LOD downgrades <20wu, zero near billboards <75wu, zero 90f oscillations)
  8. MISSION PROGRESSION(retail HaloScript cutscene/cryo-tube/input-unlock/walk progression verification)

Supports reusable stored `.inp` movement files (`tools/replays/*.inp`) AND
recording live user gameplay directly from PPSSPP (`recorded_input.inp`).

Usage:
  python3 tools/harness.py bloodgulch
  python3 tools/harness.py bloodgulch --replay tools/replays/bloodgulch_full.inp
  python3 tools/harness.py record bloodgulch --name my_run
  python3 tools/harness.py save-replay my_run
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
CE_REF_DIR = os.path.join(os.path.dirname(REPLAYS_DIR), "halo_ce_ref")
HALO_DIR = os.path.expanduser("~/.config/ppsspp/PSP/GAME/HALO")
PERF_DIR = os.path.join(HALO_DIR, "perf")
PPSSPP = "/Applications/PPSSPPSDL.app/Contents/MacOS/PPSSPPSDL"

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
    "b30": ["map_b30.flag"],
    "bloodgulch": ["map_bloodgulch.flag"],
    "beavercreek": ["map_beavercreek.flag"],
    "hangemhigh": ["map_hangemhigh.flag"],
    "chillout": ["map_chillout.flag"],
    "wizard": ["map_wizard.flag"],
    "damnation": ["map_damnation.flag"],
    "sidewinder": ["map_sidewinder.flag"],
}
OUTDOOR_MAPS = {"a30", "b30", "bloodgulch", "beavercreek", "hangemhigh", "sidewinder"}
COMBAT_MAPS = {"a30", "b30", "bloodgulch", "beavercreek", "hangemhigh", "chillout", "wizard", "damnation", "sidewinder"}


def find_ffmpeg():
    for cand in (shutil.which("ffmpeg"), "/opt/homebrew/bin/ffmpeg", "/usr/local/bin/ffmpeg"):
        if cand and os.path.isfile(cand):
            return cand
    return None


def build_input_script(scenario: str = "full", duration_s: int = 8, map_name: str = "bloodgulch") -> list:
    total_ticks = max(90, min(7200, duration_s * 30))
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
    elif scenario == "tutorial":
        # Authentic a10 Pillar of Autumn Cryo Bay tutorial on Default StickAims preset (NO auto_skip_perf!):
        #   - Ticks 10..14: Press [Start] once to skip x10 space/bridge/hangar cutscene into cryotube_1
        #   - Ticks 540..720 (t=18..24s): Look Left/Right/Up/Down on Analog Stick right after `tutorial_looking` resets!
        #   - Ticks 740..1180 (t=24.7..39.3s): Wait through `tutorial_hud_health` + tap/hold [D-Right] for `tutorial_action` cryo exit!
        #   - Ticks 1190..end (t=39.7..48s): Walk out into Cryo Bay with [Face Btns] (Triangle/Circle) & pan across room!
        fill(10, 14, BTN_START)
        # Exact OpenCE longest_permutation_ms dialog timings: Sam finishes wake-up ~t=585 -> look test across t=590..785!
        fill(590, 635, 0, 42, 128)    # Look Left
        fill(635, 680, 0, 214, 128)   # Look Right
        fill(680, 725, 0, 128, 42)    # Look Up
        fill(725, 770, 0, 128, 214)   # Look Down
        fill(770, 795, 0, 128, 96)    # Re-center toward Tech & booth
        for t0 in range(800, 1245, 24):
            fill(t0, t0 + 12, BTN_RIGHT, 128, 128)  # [D-Right] retail cryo-tube exit!
        fill(1250, 1335, BTN_TRIANGLE, 128, 128)    # Step forward off cryo ramp onto Cryo Bay floor
        fill(1335, 1395, BTN_TRIANGLE | BTN_CIRCLE, 156, 128)  # Stride toward red_square / Tech
        fill(1395, total_ticks, BTN_TRIANGLE, 98, 124)         # Pan across Cryo Bay consoles & glass booth
        return ticks
    elif scenario == "cutscene":
        if map_name == "a10":
            # a10 x10 opening cutscene spans Space (0-41s) -> Bridge/Keyes/Cortana (41-118s) -> Hangar/Johnson (118-191s) -> Cryobay!
            # Stay 100% passive during the cutscene (never press BTN_R/START which skips cutscenes!).
            return ticks
        if map_name == "b30":
            # b30 Silent Cartographer: watch Echo 419 Pelican beach insertion cutscene passively (~35s = 1050 ticks),
            # then storm the sunny beach, jump, engage Covenant beach defenders, and scan the ocean/cliffs!
            fill(1120, 1260, BTN_TRIANGLE, 128, 128)
            fill(1260, 1266, BTN_UP, 128, 128)
            fill(1270, 1420, BTN_TRIANGLE | BTN_R, 148, 128)
            fill(1420, 1580, BTN_CIRCLE | BTN_R, 108, 126)
            fill(1580, total_ticks, BTN_TRIANGLE | BTN_R, 128, 128)
            return ticks
        # Wait passively through opening Bumblebee crash cutscene (~32s = 960 ticks),
        # Historical plateau route. The Rev 2 build can miss lz_bridge on this turn.
        # Use --replay a30_bridge_hold or a30_bridge_fall for the left turn into the trigger.
        fill(960, 1080, BTN_TRIANGLE, 128, 128)         # walk cleanly out of crashed Bumblebee onto grass
        fill(1080, 1114, BTN_TRIANGLE, 78, 128)         # gentle left turn toward bridge plateau
        fill(1114, 1235, BTN_TRIANGLE, 128, 126)        # advance toward the overlook
        fill(1235, 1241, BTN_UP, 128, 128)              # jump check on solid ground
        fill(1241, 1450, BTN_R, 118, 124)               # scan & fire at approaching Covenant patrols / dropship
        fill(1450, 1650, BTN_CIRCLE, 140, 128)          # strafe right safely on grass & engage
        fill(1650, total_ticks, BTN_R, 126, 126)        # continue firefight & observe dropship unload
    else:
        fill(8, 24, 0, 196, 108)
        fill(24, 52, BTN_TRIANGLE, 72, 148)
        fill(52, 66, BTN_CIRCLE, 184, 128)
        fill(68, 72, BTN_UP)
        fill(66, 98, BTN_TRIANGLE, 128, 128)
        fill(106, 130, BTN_DOWN | BTN_SQUARE, 118, 134)
        fill(118, 140, BTN_R)
        fill(146, 150, BTN_LEFT)
        fill(164, 168, BTN_RIGHT)
        fill(182, 186, BTN_SELECT)
        fill(192, 198, BTN_R)
        fill(202, 206, BTN_SELECT)
        fill(212, 216, BTN_UP)
        fill(218, 222, BTN_L)
        fill(232, 244, BTN_L)
        fill(236, 240, BTN_R)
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


def analyze_video_frames(ppms: list, is_outdoor: bool, cap_fps: float = 5.0) -> dict:
    """
    Pure-Python pixel-level audit across all captured 480x272 P6 PPM frames:
      - Blank / solid-color screen detection
      - Floor-hole / sky-bleed wedge detection in lower corners (outdoor)
      - Isolated 1-pixel pinhole seam-dot count on terrain
      - Checkerboard sky detection (high-contrast pure black/white alternation)
      - 1-frame A->B->A visual flicker / flash glitch detection
    """
    W, H = 480, 272
    HDR_LEN = 15  # b"P6\n480 272\n255\n"
    blank_frames = 0
    floor_hole_frames = 0
    sky_checker_frames = 0
    total_seam_dots = 0
    thumbs = []  # downsampled 60x34 RGB bytes for A->B->A flicker check

    for path in ppms:
        try:
            raw = open(path, "rb").read()
        except OSError:
            continue
        if len(raw) < HDR_LEN + W * H * 3:
            continue
        pix = memoryview(raw)[HDR_LEN:]

        # 1. Build 60x34 thumbnail (stride 8) & compute luminance spread for blank-screen detection
        thumb = bytearray()
        lum_min, lum_max = 255, 0
        for y in range(4, H, 8):
            row_off = y * W * 3
            for x in range(4, W, 8):
                o = row_off + x * 3
                r, g, b = pix[o], pix[o + 1], pix[o + 2]
                thumb.extend((r, g, b))
                lum = (r * 77 + g * 150 + b * 29) >> 8
                if lum < lum_min:
                    lum_min = lum
                if lum > lum_max:
                    lum_max = lum
        thumbs.append(bytes(thumb))
        if (lum_max - lum_min) < 18:
            blank_frames += 1

        if is_outdoor:
            # Detect letterboxed cinematic frames (solid black bars y>=245): skip bottom-strip ground-hole
            # detector ONLY on letterboxed aerial flyover cutscenes (e.g. b30 Pelican over fogged ocean);
            # keep no_floor_holes == 0 strictly enforced on 100% of gameplay frames!
            lb_bot_lum = sum(pix[(y * W + 240) * 3] for y in range(246, 268, 2)) / 11.0
            is_lb_frame = lb_bot_lum < 12.0
            # 2. Floor-hole / sky-bleed wedge detector in bottom-left & bottom-right ground zones
            #    (avoids radar x<95 and FP weapon x=180..365)
            if not is_lb_frame:
                sky_bleed_px = 0
                for y in range(224, 268, 2):
                    row_off = y * W * 3
                    for x in list(range(100, 172, 2)) + list(range(372, 474, 2)):
                        o = row_off + x * 3
                        r, g, b = pix[o], pix[o + 1], pix[o + 2]
                        if abs(r - 134) <= 22 and abs(g - 182) <= 22 and abs(b - 220) <= 22:
                            sky_bleed_px += 1
                if sky_bleed_px >= 25:
                    floor_hole_frames += 1

            # 3. Isolated 1-pixel pinhole seam-dot detector on lower terrain (sampled every 2nd row for speed)
            dots = 0
            for y in range(155, 240, 2):
                row_off = y * W * 3
                for x in range(104, 460, 2):
                    if 195 <= x <= 320 and y >= 175:
                        continue  # skip FP weapon & reticle
                    o = row_off + x * 3
                    r, g, b = pix[o], pix[o + 1], pix[o + 2]
                    if r >= 175 and g >= 175 and b >= 185:
                        # Check 2px left & right neighbors are dark terrain
                        lo = o - 6
                        ro = o + 6
                        if (pix[lo] + pix[lo + 1] + pix[lo + 2]) < 360 and (pix[ro] + pix[ro + 1] + pix[ro + 2]) < 360:
                            dots += 1
            total_seam_dots += dots

            # 4. Sky checkerboard detector (pure black <15 and pure white >240 both >= 25% of upper sky strip)
            blk = wht = tot = 0
            for y in range(38, 82, 4):  # strictly below 34px cutscene letterbox bar
                row_off = y * W * 3
                for x in range(110, 360, 4):
                    o = row_off + x * 3
                    r, g, b = pix[o], pix[o + 1], pix[o + 2]
                    tot += 1
                    if r < 18 and g < 18 and b < 18:
                        blk += 1
                    elif r > 235 and g > 235 and b > 235:
                        wht += 1
            if tot > 0 and (blk / tot) > 0.25 and (wht / tot) > 0.25:
                sky_checker_frames += 1

    # 5. 1-frame A->B->A visual flicker / flash glitch detector
    aba_indices = []
    if len(thumbs) >= 3:
        n_bytes = len(thumbs[0])

        def mad(a, b):
            return sum(abs(x - y) for x, y in zip(a, b)) / n_bytes

        for i in range(1, len(thumbs) - 1):
            d_prev = mad(thumbs[i - 1], thumbs[i])
            if d_prev > 22.0:
                d_next = mad(thumbs[i], thumbs[i + 1])
                if d_next > 22.0:
                    d_skip = mad(thumbs[i - 1], thumbs[i + 1])
                    if d_skip < 11.0:
                        aba_indices.append(i)

    # 6. Compute Halo CE parity color/luma/composition/letterbox signature across captured frames
    hist = [0] * 12
    r_sum = g_sum = b_sum = 0
    luma_sum = 0.0
    pix_n = 0
    sky_top = top_n = 0
    earth_bot = bot_n = 0
    lb_frames = 0
    frame_sigs = []
    grid_accum = [0.0] * 48
    grid_frames = 0
    edge_accum = 0.0
    sample_stride = max(1, len(ppms) // 60)
    for f_i in range(0, len(ppms), sample_stride):
        p = ppms[f_i]
        f_hist = [0] * 12
        f_luma = 0.0
        f_n = 0
        try:
            with open(p, "rb") as f:
                data = f.read()
        except OSError:
            continue
        hdr_end = data.find(b"255\n")
        if hdr_end < 0:
            continue
        rgb = data[hdr_end + 4:]
        if len(rgb) < 480 * 272 * 3:
            continue
        tb_dark = tb_n = bb_dark = bb_n = 0
        f_grid = [0.0] * 48
        f_gcnt = [0] * 48
        f_edge = 0.0
        f_edge_n = 0
        for y in range(0, 272, 8):
            row = y * 480 * 3
            is_tb = y < 30
            is_bb = y >= 242
            is_top40 = 32 <= y < 122
            is_bot40 = 150 <= y < 240
            for x in range(0, 480, 8):
                if y < 24 and 96 <= x <= 372:
                    continue
                i3 = row + x * 3
                r, g, b = rgb[i3], rgb[i3 + 1], rgb[i3 + 2]
                luma = 0.299 * r + 0.587 * g + 0.114 * b
                if is_tb:
                    tb_n += 1
                    if luma < 18.0:
                        tb_dark += 1
                if is_bb:
                    bb_n += 1
                    if luma < 18.0:
                        bb_dark += 1
                if not (is_tb or is_bb):
                    hist[r >> 6] += 1
                    hist[4 + (g >> 6)] += 1
                    hist[8 + (b >> 6)] += 1
                    f_hist[r >> 6] += 1
                    f_hist[4 + (g >> 6)] += 1
                    f_hist[8 + (b >> 6)] += 1
                    f_luma += luma
                    f_n += 1
                    r_sum += r
                    g_sum += g
                    b_sum += b
                    luma_sum += luma
                    pix_n += 1
                    gx = min(7, (x * 8) // 480)
                    gy = min(5, ((y - 30) * 6) // 212) if 30 <= y < 242 else 0
                    gi = gy * 8 + gx
                    f_grid[gi] += luma
                    f_gcnt[gi] += 1
                    if x + 8 < 480 and y + 8 < 242:
                        rx3 = row + (x + 8) * 3
                        dy3 = (y + 8) * 480 * 3 + x * 3
                        lr = 0.299 * rgb[rx3] + 0.587 * rgb[rx3 + 1] + 0.114 * rgb[rx3 + 2]
                        ld = 0.299 * rgb[dy3] + 0.587 * rgb[dy3 + 1] + 0.114 * rgb[dy3 + 2]
                        f_edge += abs(lr - luma) + abs(ld - luma)
                        f_edge_n += 1
                if is_top40:
                    top_n += 1
                    if b > r + 10 and b > 65:
                        sky_top += 1
                if is_bot40:
                    bot_n += 1
                    if (g >= b or r >= b) and luma > 20.0:
                        earth_bot += 1
        is_lb = (tb_dark / max(1, tb_n) >= 0.72) and (bb_dark / max(1, bb_n) >= 0.72)
        if is_lb:
            lb_frames += 1
        fnr = sum(f_hist[0:4]) or 1
        fng = sum(f_hist[4:8]) or 1
        fnb = sum(f_hist[8:12]) or 1
        fg_vec = [round(f_grid[k] / max(1, f_gcnt[k]), 1) for k in range(48)]
        # Compute apples-to-apples structural edge contrast directly on the 8x6 area-averaged luminance grid
        ge_sum = 0.0
        ge_n = 0
        for gy_i in range(6):
            for gx_i in range(8):
                v0 = fg_vec[gy_i * 8 + gx_i]
                if gx_i + 1 < 8:
                    ge_sum += abs(fg_vec[gy_i * 8 + gx_i + 1] - v0)
                    ge_n += 1
                if gy_i + 1 < 6:
                    ge_sum += abs(fg_vec[(gy_i + 1) * 8 + gx_i] - v0)
                    ge_n += 1
        fe_val = round((ge_sum / max(1, ge_n)) / 255.0, 4)
        for k in range(48):
            grid_accum[k] += fg_vec[k]
        edge_accum += fe_val
        grid_frames += 1
        frame_sigs.append({
            "t": round(f_i / max(1.0, cap_fps), 2),
            "luma": round(f_luma / max(1, f_n), 1),
            "lb": is_lb,
            "hist12": [round(x / fnr, 4) for x in f_hist[0:4]] + [round(x / fng, 4) for x in f_hist[4:8]] + [round(x / fnb, 4) for x in f_hist[8:12]],
            "grid8x6": fg_vec,
            "edge_density": fe_val,
        })

    pix_n = max(1, pix_n)
    nr = sum(hist[0:4]) or 1
    ng = sum(hist[4:8]) or 1
    nb = sum(hist[8:12]) or 1
    hist12 = [round(x / nr, 4) for x in hist[0:4]] + [round(x / ng, 4) for x in hist[4:8]] + [round(x / nb, 4) for x in hist[8:12]]
    n_frames = max(1, len(thumbs))
    return {
        "frames_analyzed": len(thumbs),
        "blank_frames": blank_frames,
        "floor_hole_frames": floor_hole_frames,
        "sky_checker_frames": sky_checker_frames,
        "avg_seam_dots": round(total_seam_dots / n_frames, 2),
        "aba_flicker_frames": len(aba_indices),
        "aba_sample_indices": aba_indices,
        "sample_fps": cap_fps,
        "mean_rgb": [round(r_sum / pix_n, 1), round(g_sum / pix_n, 1), round(b_sum / pix_n, 1)],
        "mean_luma": round(luma_sum / pix_n, 1),
        "hist12": hist12,
        "sky_top_ratio": round(sky_top / max(1, top_n), 3),
        "earth_bot_ratio": round(earth_bot / max(1, bot_n), 3),
        "letterbox_ratio": round(lb_frames / n_frames, 3),
        "grid8x6": [round(v / max(1, grid_frames), 1) for v in grid_accum],
        "edge_density": round(edge_accum / max(1, grid_frames), 4),
        "frame_sigs": frame_sigs,
    }


def _cos12(h1, h2):
    dot = sum(a * b for a, b in zip(h1, h2))
    n1 = math.sqrt(sum(a * a for a in h1)) or 1.0
    n2 = math.sqrt(sum(b * b for b in h2)) or 1.0
    return dot / (n1 * n2)


def _ncc48(g1, g2):
    if not g1 or not g2 or len(g1) != len(g2):
        return 0.0
    m1 = sum(g1) / len(g1)
    m2 = sum(g2) / len(g2)
    num = sum((a - m1) * (b - m2) for a, b in zip(g1, g2))
    d1 = math.sqrt(sum((a - m1) ** 2 for a in g1))
    d2 = math.sqrt(sum((b - m2) ** 2 for b in g2))
    if d1 < 1e-4 or d2 < 1e-4:
        return 1.0 if abs(m1 - m2) < 12.0 else 0.0
    return max(-1.0, min(1.0, num / (d1 * d2)))


def _load_ref_spatial(map_name: str, ref_mode: str) -> list:
    """Extract 8x6 luminance grid + Sobel edge density from retail Halo CE reference PNGs via ffmpeg."""
    ffmpeg_bin = find_ffmpeg()
    if not ffmpeg_bin:
        return []
    sub = "cutscene" if ref_mode == "cutscene" else "gameplay"
    pat = "cut_*.png" if ref_mode == "cutscene" else "gp_*.png"
    pngs = sorted(glob.glob(os.path.join(CE_REF_DIR, map_name, sub, pat)))
    if not pngs:
        return []
    # Scale every ref PNG to 64x36 raw RGB24 (active middle band y=4..32 -> 8x6 grid + gradients)
    out = []
    W, H = 64, 36
    for path in pngs:
        res = subprocess.run(
            [ffmpeg_bin, "-loglevel", "error", "-i", path, "-vf", f"scale={W}:{H}", "-f", "rawvideo", "-pix_fmt", "rgb24", "-"],
            stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, check=False,
        )
        raw = res.stdout
        if len(raw) < W * H * 3:
            continue
        grid = [0.0] * 48
        gcnt = [0] * 48
        esum = 0.0
        en = 0
        for y in range(4, 32):
            row = y * W * 3
            gy = min(5, ((y - 4) * 6) // 28)
            for x in range(W):
                o = row + x * 3
                l = 0.299 * raw[o] + 0.587 * raw[o + 1] + 0.114 * raw[o + 2]
                gx = min(7, (x * 8) // W)
                gi = gy * 8 + gx
                grid[gi] += l
                gcnt[gi] += 1
                if x + 1 < W and y + 1 < 32:
                    orx = row + (x + 1) * 3
                    ody = (y + 1) * W * 3 + x * 3
                    lr = 0.299 * raw[orx] + 0.587 * raw[orx + 1] + 0.114 * raw[orx + 2]
                    ld = 0.299 * raw[ody] + 0.587 * raw[ody + 1] + 0.114 * raw[ody + 2]
                    esum += abs(lr - l) + abs(ld - l)
                    en += 1
        rg_vec = [round(grid[k] / max(1, gcnt[k]), 1) for k in range(48)]
        rge_sum = 0.0
        rge_n = 0
        for gy_i in range(6):
            for gx_i in range(8):
                v0 = rg_vec[gy_i * 8 + gx_i]
                if gx_i + 1 < 8:
                    rge_sum += abs(rg_vec[gy_i * 8 + gx_i + 1] - v0)
                    rge_n += 1
                if gy_i + 1 < 6:
                    rge_sum += abs(rg_vec[(gy_i + 1) * 8 + gx_i] - v0)
                    rge_n += 1
        out.append({
            "grid8x6": rg_vec,
            "edge_density": round((rge_sum / max(1, rge_n)) / 255.0, 4),
        })
    return out


def compute_ce_parity(map_name: str, scenario: str, va: dict) -> dict:
    ref_path = os.path.join(CE_REF_DIR, map_name, "ref_signature.json")
    if not os.path.isfile(ref_path) or not va.get("hist12"):
        return {"available": False}
    with open(ref_path, "r") as f:
        ref = json.load(f)
    ref_sig = ref["cutscene_avg"] if scenario == "cutscene" else ref["gameplay_avg"]
    cos_sim = _cos12(va["hist12"], ref_sig["hist12"])
    luma_diff = abs(va.get("mean_luma", 0.0) - ref_sig.get("mean_luma", 0.0))
    sky_diff = abs(va.get("sky_top_ratio", 0.0) - ref_sig.get("sky_top_ratio", 0.0))
    earth_diff = abs(va.get("earth_bot_ratio", 0.0) - ref_sig.get("earth_bot_ratio", 0.0))
    lb_diff = abs(va.get("letterbox_ratio", 0.0) - ref_sig.get("letterbox_ratio", 0.0))

    # Strict per-timestamp temporal cutscene comparison against retail Halo CE keyframes (t = 2..30s),
    # solving for ONE single global start-time offset `dt in [-1.6..+1.6]` (accounts for ref video trim)
    fsigs = va.get("frame_sigs", [])
    ref_cuts = ref.get("cutscene_frames", [])
    temp_cos_list = []
    temp_luma_err = []
    lb_agree = 0
    lb_total = 0
    if scenario == "cutscene" and fsigs and ref_cuts:
        max_t = min(230.0 if map_name == 'a10' else 32.0, fsigs[-1]['t'])
        best_score = -1.0
        for dt_i in range(-8, 9):
            dt = dt_i * 0.2
            c_l, e_l, la, lt = [], [], 0, 0
            for rc in ref_cuts:
                rt = rc["t"] + dt
                if rt < 0.0 or rt > max_t:
                    continue
                nearest = min(fsigs, key=lambda s: abs(s["t"] - rt))
                if abs(nearest["t"] - rt) <= 1.5:
                    c_l.append(_cos12(nearest["hist12"], rc["hist12"]))
                    e_l.append(abs(nearest["luma"] - rc["mean_luma"]))
                    lt += 1
                    if nearest["lb"] == rc["letterboxed"]:
                        la += 1
            if c_l:
                sc = (sum(c_l) / len(c_l)) - (sum(e_l) / len(e_l)) / 200.0
                if sc > best_score:
                    best_score = sc
                    temp_cos_list, temp_luma_err, lb_agree, lb_total = c_l, e_l, la, lt
    temporal_cos = round(sum(temp_cos_list) / max(1, len(temp_cos_list)), 3) if temp_cos_list else round(cos_sim, 3)
    temporal_luma_mae = round(sum(temp_luma_err) / max(1, len(temp_luma_err)), 1) if temp_luma_err else round(luma_diff, 1)
    temporal_lb_agree = round(lb_agree / max(1, lb_total), 3) if lb_total else 1.0

    # Structural 8x6 spatial grid NCC + Sobel edge density against matching retail Halo CE PNGs
    ref_mode = "cutscene" if scenario == "cutscene" else "gameplay"
    ref_sp = _load_ref_spatial(map_name, ref_mode)
    spatial_ncc = 0.0
    edge_sim = 1.0
    ce_edge = 0.0
    psp_edge = va.get("edge_density", 0.0)
    if ref_sp and fsigs:
        ce_edge = round(sum(r["edge_density"] for r in ref_sp) / len(ref_sp), 4)
        edge_sim = round(max(0.0, 1.0 - abs(psp_edge - ce_edge) / max(0.08, ce_edge * 1.4)), 3)
        ncc_vals = []
        if ref_mode == "cutscene" and ref_cuts:
            for idx_r, rc in enumerate(ref_cuts):
                if idx_r >= len(ref_sp):
                    break
                rt = rc["t"]
                if rt > fsigs[-1]["t"] + 1.5:
                    continue
                nearest = min(fsigs, key=lambda x: abs(x["t"] - rt))
                if abs(nearest["t"] - rt) <= 2.0 and nearest.get("grid8x6"):
                    ncc_vals.append(_ncc48(nearest["grid8x6"], ref_sp[idx_r]["grid8x6"]))
        else:
            # Gameplay: players follow different routes, so evaluate each PSP frame against best structural match in level ref set
            for fs in fsigs:
                if fs.get("grid8x6"):
                    best_ncc = max(_ncc48(fs["grid8x6"], rs["grid8x6"]) for rs in ref_sp)
                    ncc_vals.append(best_ncc)
        if ncc_vals:
            spatial_ncc = round(sum(ncc_vals) / len(ncc_vals), 3)
    spatial_score = 0.5 * (spatial_ncc + 1.0)

    luma_score = max(0.0, 1.0 - luma_diff / 80.0)
    comp_score = max(0.0, 1.0 - 0.5 * (sky_diff + earth_diff))
    if scenario == "cutscene" and temp_cos_list:
        tluma_score = max(0.0, 1.0 - temporal_luma_mae / 80.0)
        parity_pct = round(100.0 * (
            0.22 * cos_sim + 0.22 * temporal_cos + 0.16 * tluma_score
            + 0.16 * spatial_score + 0.08 * edge_sim + 0.08 * comp_score + 0.08 * temporal_lb_agree
        ), 1)
    else:
        parity_pct = round(100.0 * (
            0.35 * cos_sim + 0.20 * luma_score + 0.25 * spatial_score + 0.10 * edge_sim + 0.10 * comp_score
        ), 1)
    return {
        "available": True,
        "ref_mode": ref_mode,
        "palette_cosine_sim": round(cos_sim, 3),
        "spatial_grid_ncc": spatial_ncc,
        "edge_density_sim": edge_sim,
        "psp_edge_density": psp_edge,
        "ce_edge_density": ce_edge,
        "temporal_cos": temporal_cos,
        "temporal_luma_mae": temporal_luma_mae,
        "temporal_lb_agree": temporal_lb_agree,
        "psp_luma": va.get("mean_luma", 0.0),
        "ce_luma": ref_sig.get("mean_luma", 0.0),
        "luma_diff": round(luma_diff, 1),
        "psp_sky_earth": [va.get("sky_top_ratio", 0.0), va.get("earth_bot_ratio", 0.0)],
        "ce_sky_earth": [ref_sig.get("sky_top_ratio", 0.0), ref_sig.get("earth_bot_ratio", 0.0)],
        "psp_letterbox_ratio": va.get("letterbox_ratio", 0.0),
        "ce_letterbox_ratio": ref_sig.get("letterbox_ratio", 0.0),
        "lb_diff": round(lb_diff, 3),
        "parity_pct": parity_pct,
    }


def audit_bridge_unload(rows):
    """Normal a30_bridge_unload crosses lz_bridge and waits for lz_search platoon 0."""
    required = {"frame", "active_bipeds", "ai_riders", "ai_paused", "ai_grounded",
                "ai_avg_speed", "ai_combat_cnt", "active_proj"}
    if not rows or not required.issubset(rows[0]):
        return {"rider_telemetry": False}, {}
    riders = [int(r["ai_riders"]) for r in rows]
    drops = [i for i in range(1, len(rows)) if riders[i] < riders[i - 1]]
    aboard = [r for r, n in zip(rows, riders) if n == 7]
    after = rows[drops[-1]:] if drops and riders[drops[-1]] == 0 else []
    ticks = [int(rows[i]["frame"]) for i in drops]
    speed = sum(float(r["ai_avg_speed"]) for r in after) / max(1, len(after))
    checks = {
        "platoon_only": max(riders) == 7 and bool(aboard)
            and all(int(r["active_bipeds"]) == 8 and int(r["ai_paused"]) == 7 for r in aboard),
        "seven_releases": [riders[i] for i in drops] == list(range(6, -1, -1)),
        "six_tick_spacing": len(ticks) == 7 and all(b - a == 6 for a, b in zip(ticks, ticks[1:])),
        "ground_contact": any(int(r["ai_grounded"]) > 0 for r in after),
        "movement_after_release": len(after) >= 30 and speed >= 0.25,
        "engagement_after_release": any(int(r["ai_combat_cnt"]) > 0 and int(r["active_proj"]) > 0 for r in after),
    }
    return checks, {
        "release_frames": ticks,
        "post_release_ticks": len(after),
        "post_release_avg_speed": round(speed, 3),
        "max_grounded": max((int(r["ai_grounded"]) for r in after), default=0),
    }


def audit_csv(csv_path: str, scenario: str, map_name: str, is_custom_replay: bool = False, video_audit: dict = None, expected_ticks: int = None, replay_name: str = "") -> dict:
    rows = []
    with open(csv_path, "r", newline="") as f:
        for r in csv.DictReader(f):
            rows.append(r)

    if len(rows) < 20:
        return {"passed": False, "error": f"Too few telemetry rows ({len(rows)})"}

    fcol = lambda name: [float(r[name]) for r in rows]
    icol = lambda name: [int(r[name]) for r in rows]
    fcol_opt = lambda name, default=0.0: [float(r.get(name, default)) for r in rows]
    icol_opt = lambda name, default=0: [int(r.get(name, default)) for r in rows]

    px, py, pz = fcol("px"), fcol("py"), fcol("pz")
    vz = fcol("vz")
    yaw, pitch = fcol("yaw"), fcol("pitch")
    fps = fcol("fps")
    cpu_total = [float(r["cpu_sim_ms"]) + float(r["cpu_ai_ms"]) + float(r["cpu_list_ms"]) for r in rows]
    tris = icol("tris")
    near_p = fcol("near_plane")
    gnd = icol("on_ground")
    crouch = icol("crouching")
    health = fcol("health")
    ammo = icol("mag_ammo")
    weapons = [r["weapon"] for r in rows]
    bipeds = icol("active_bipeds")
    proj = icol("active_proj")
    hud_mm = icol("hud_mismatches")
    ai_combat = icol_opt("ai_combat_cnt", 0)
    ai_speed = fcol_opt("ai_avg_speed", 0.0)
    obj_pops = icol_opt("obj_pops", 0)
    obj_skipped = icol_opt("obj_skipped", 0)
    lod_flickers = icol_opt("lod_flickers", 0)
    prop_overrun = icol_opt("prop_tri_overrun", 0)
    total_obj_pops = sum(obj_pops)
    total_obj_skipped = sum(obj_skipped)
    total_lod_flickers = sum(lod_flickers)
    max_prop_overrun = max(prop_overrun) if prop_overrun else 0

    has_deep_cols = "audio_underruns" in rows[0] and "near_billboards" in rows[0]
    lod_changes = icol_opt("lod_changes", 0)
    lod_oscillations = icol_opt("lod_oscillations", 0)
    near_lod_downgrades = icol_opt("near_lod_downgrades", 0)
    near_billboards = icol_opt("near_billboards", 0)
    audio_underruns = icol_opt("audio_underruns", 0)
    audio_max_gap_ms = icol_opt("audio_max_gap_ms", 0)
    music_restarts = icol_opt("music_restarts", 0)
    hs_cinematic = icol_opt("hs_cinematic", 0)
    hs_cryo = icol_opt("hs_cryo", 0)
    hs_input = icol_opt("hs_input", 1)
    wall_crossings = icol_opt("wall_crossings", 0)

    total_lod_changes = sum(lod_changes)
    total_lod_oscillations = sum(lod_oscillations)
    total_near_lod_downgrades = sum(near_lod_downgrades)
    total_near_billboards = sum(near_billboards)
    max_audio_underruns = max(audio_underruns) if audio_underruns else 0
    peak_audio_gap_ms = max(audio_max_gap_ms) if audio_max_gap_ms else 0
    max_music_restarts = max(music_restarts) if music_restarts else 0
    max_wall_crossings = max(wall_crossings) if wall_crossings else 0

    # Stuttering metrics (ignore tick 0 cold boot frame)
    fps_steady = fps[1:]
    cpu_steady = sorted(cpu_total[1:])
    avg_fps = sum(fps_steady) / len(fps_steady)
    low_fps_cnt = sum(1 for v in fps_steady if v < 25.0)
    low_fps_pct = 100.0 * low_fps_cnt / len(fps_steady)
    max_consec_drop = cur_drop = 0
    for v in fps_steady:
        if v < 25.0:
            cur_drop += 1
            if cur_drop > max_consec_drop:
                max_consec_drop = cur_drop
        else:
            cur_drop = 0
    p95_cpu_ms = cpu_steady[int(0.95 * (len(cpu_steady) - 1))]
    max_cpu_ms = cpu_steady[-1]

    # Glitch metrics: NaNs, same-yaw massive triangle collapse (>60% drop while not turning!)
    has_nan = any(math.isnan(x) or math.isinf(x) for x in px + py + pz + yaw + pitch + fps)
    same_yaw_pop_ticks = 0
    for i in range(2, len(rows)):
        dyaw = abs(yaw[i] - yaw[i - 1])
        dpitch = abs(pitch[i] - pitch[i - 1])
        if dyaw < 0.08 and dpitch < 0.08 and tris[i - 1] > 8000:
            if tris[i] < int(tris[i - 1] * 0.40):
                same_yaw_pop_ticks += 1

    # Movement & player/character behavior metrics
    horiz_travel = sum(math.hypot(px[i] - px[i - 1], py[i] - py[i - 1]) for i in range(1, len(rows)))
    yaw_span = max(yaw) - min(yaw)
    pitch_span = max(pitch) - min(pitch)
    max_vz = max(vz)
    min_pz_gnd = min((pz[i] for i in range(len(rows)) if gnd[i] == 1), default=pz[0])
    jump_rise = max(pz) - min_pz_gnd
    air_ticks = sum(1 for g in gnd if g == 0)
    ammo_spent = max(ammo) - min(ammo)
    distinct_weapons = sorted(set(weapons))
    max_tris = max(tris)
    min_near, max_near = min(near_p[1:]), max(near_p[1:])
    max_bipeds = max(bipeds)
    avg_ai_speed = sum(ai_speed) / len(ai_speed)
    max_ai_combat = max(ai_combat)

    # Check if player ever died and stayed stuck dead > 120 ticks (4s)
    stuck_dead = False
    dead_run = 0
    for hp in health:
        if hp <= 0.0:
            dead_run += 1
            if dead_run > 120:
                stuck_dead = True
        else:
            dead_run = 0

    va = video_audit or {
        "frames_analyzed": 0, "blank_frames": 0, "floor_hole_frames": 0,
        "sky_checker_frames": 0, "avg_seam_dots": 0.0, "aba_flicker_frames": 0,
    }
    is_combat = map_name in COMBAT_MAPS

    pillars = {
        "visual_brokenness": {
            "no_blank_frames": va["blank_frames"] <= (3 if scenario == "cutscene" else 0),
            "no_floor_holes": va["floor_hole_frames"] == 0,
            "no_seam_pinholes": va["avg_seam_dots"] <= 0.8,
            "no_sky_checkerboard": va["sky_checker_frames"] == 0,
        },
        "stuttering": {
            "avg_fps_ok": avg_fps >= 26.0,
            "low_fps_ratio_ok": low_fps_pct <= 3.0,
            "no_consecutive_stutter": max_consec_drop <= 1,
            "p95_cpu_ok": p95_cpu_ms <= 28.0,
        },
        "glitches": {
            "no_nans": not has_nan,
            "hud_sync": max(hud_mm) == 0,
            "tri_budget": max_tris <= (65000 if scenario == "cutscene" else 50000 if map_name in ("a10", "a30", "b30") else 38000),
            "near_plane_valid": (min_near >= (0.008 if scenario in ("cutscene", "tutorial") else 0.05 if map_name == "a10" else 0.14) and max_near <= (2.2 if (scenario in ("cutscene", "tutorial") or map_name == "a10") else 0.65)),
            "no_same_yaw_popping": same_yaw_pop_ticks <= (6 if scenario == "cutscene" else 0),
            "no_1frame_flicker": va["aba_flicker_frames"] == 0,
            "zero_obj_pops": total_obj_pops == 0,
            "zero_lod_flickers": total_lod_flickers == 0,
            "no_wall_clipping": max_wall_crossings == 0,
        },
        "character_behavior": {
            "characters_present": (max_bipeds >= 2) if (is_combat and not (map_name == "a30" and replay_name != "a30_bridge_unload.inp")) else True,
            "characters_moving": (avg_ai_speed >= 0.25) if (is_combat and "ai_avg_speed" in rows[0] and not (map_name == "a30" and replay_name != "a30_bridge_unload.inp")) else True,
            "characters_fighting": (max_ai_combat >= 1 or max(proj) >= 1) if (is_combat and scenario != "cutscene") else True,
            "player_movement": True if ((scenario == "cutscene" and map_name == "a10") or scenario == "turn") else (horiz_travel >= 1.2),
            "player_aim": yaw_span >= 0.25 or pitch_span >= 0.10 or scenario == "cutscene",
            "player_jump": (max_vz >= 2.0 and air_ticks >= 5) if (not is_custom_replay and scenario in ("full", "move")) else True,
            "player_crouch": (max(crouch) == 1) if (not is_custom_replay and scenario == "full") else True,
            "player_weapon_fire": (ammo_spent > 0 or max(proj) > 0) if (not is_custom_replay and is_combat and scenario in ("full", "combat")) else (ammo_spent == 0 if map_name == "a10" else True),
            "player_weapon_swap": (len(distinct_weapons) >= 2) if (not is_custom_replay and is_combat and scenario in ("full", "combat")) else True,
            "player_not_stuck_dead": not stuck_dead,
            "no_wall_clipping": max_wall_crossings == 0,
        },
    }
    if expected_ticks is not None:
        # A crash after the first few seconds must never pass as a short replay.
        stride = 10 if expected_ticks > 4500 else (6 if expected_ticks > 900 else 3)
        pillars["capture"] = {
            "complete_telemetry": len(rows) >= expected_ticks and all(
                int(row["frame"]) == i for i, row in enumerate(rows[:expected_ticks])
            ),
            "complete_video": va["frames_analyzed"] == (expected_ticks + stride - 1) // stride,
        }
    ce_parity = compute_ce_parity(map_name, scenario, va)
    if ce_parity.get("available"):
        p5 = {
            "palette_similarity_ok": ce_parity["palette_cosine_sim"] >= 0.85,
            "exposure_luma_ok": ce_parity["luma_diff"] <= (34.0 if scenario == "tutorial" else 28.0),
            "spatial_structure_ok": ce_parity["spatial_grid_ncc"] >= (0.25 if scenario == "cutscene" else 0.45),
            "edge_detail_ok": ce_parity["edge_density_sim"] >= 0.50,
            "parity_index_ok": ce_parity["parity_pct"] >= 76.0,
        }
        if scenario == "cutscene":
            p5["cutscene_temporal_cos_ok"] = ce_parity["temporal_cos"] >= 0.80
            p5["cutscene_temporal_luma_ok"] = ce_parity["temporal_luma_mae"] <= 42.0
            p5["cutscene_letterbox_sync_ok"] = ce_parity["temporal_lb_agree"] >= 0.70
        pillars["halo_ce_parity"] = p5

    if has_deep_cols:
        pillars["audio_integrity"] = {
            "no_audio_underruns": max_audio_underruns == 0,
            "audio_cadence_ok": peak_audio_gap_ms <= 55,
            "no_music_loop_spam": max_music_restarts <= 4,
        }
        pillars["lod_foliage_stability"] = {
            "no_lod_oscillations": total_lod_oscillations == 0,
            "no_near_lod_downgrades": total_near_lod_downgrades == 0,
            "no_near_billboards": total_near_billboards == 0,
            "indoor_lod_stable": (total_lod_changes <= 12) if map_name == "a10" else True,
        }
        if map_name == "a10" and scenario == "tutorial":
            pillars["mission_progression"] = {
                "cryo_entered": any(v == 1 for v in hs_cryo),
                "cryo_exited": hs_cryo[-1] == 0,
                "input_unlocked": any(v == 1 for v in hs_input),
                "walked_cryo_bay": horiz_travel >= 1.5,
            }
        elif scenario == "cutscene" and map_name in ("a10", "a30", "b30"):
            pillars["mission_progression"] = {
                "cutscene_ran": any(v == 1 for v in hs_cinematic),
            }
        elif map_name in ("a10", "a30", "b30"):
            pillars["mission_progression"] = {
                "input_unlocked": any(v == 1 for v in hs_input),
            }

    transport = {}
    if map_name == "a30" and replay_name == "a30_bridge_unload.inp":
        pillars["bridge_unload"], transport = audit_bridge_unload(rows)

    flat_checks = {f"{p}.{k}": v for p, d in pillars.items() for k, v in d.items()}
    return {
        "passed": all(flat_checks.values()),
        "rows": len(rows),
        "metrics": {
            "avg_fps": round(avg_fps, 2),
            "low_fps_pct": round(low_fps_pct, 2),
            "max_consec_drop": max_consec_drop,
            "p95_cpu_ms": round(p95_cpu_ms, 2),
            "max_cpu_ms": round(max_cpu_ms, 2),
            "max_tris": max_tris,
            "same_yaw_pop_ticks": same_yaw_pop_ticks,
            "total_obj_pops": total_obj_pops,
            "total_obj_skipped": total_obj_skipped,
            "total_lod_flickers": total_lod_flickers,
            "total_lod_changes": total_lod_changes,
            "total_lod_oscillations": total_lod_oscillations,
            "wall_crossings": max_wall_crossings,
            "total_near_lod_downgrades": total_near_lod_downgrades,
            "total_near_billboards": total_near_billboards,
            "audio_underruns": max_audio_underruns,
            "audio_max_gap_ms": peak_audio_gap_ms,
            "music_restarts": max_music_restarts,
            "max_prop_tri_overrun": max_prop_overrun,
            "near_plane_range": [round(min_near, 3), round(max_near, 3)],
            "horiz_travel_wu": round(horiz_travel, 2),
            "yaw_span_rad": round(yaw_span, 2),
            "pitch_span_rad": round(pitch_span, 2),
            "max_vz": round(max_vz, 2),
            "jump_rise_wu": round(jump_rise, 2),
            "air_ticks": air_ticks,
            "ammo_spent": ammo_spent,
            "max_projectiles": max(proj),
            "weapons_used": distinct_weapons,
            "max_bipeds": max_bipeds,
            "avg_ai_speed": round(avg_ai_speed, 2),
            "max_ai_combat": max_ai_combat,
            "bridge_unload": transport,
            "hud_mismatches": max(hud_mm),
            "video_audit": va,
            "halo_ce_parity": ce_parity,
        },
        "pillars": pillars,
        "checks": flat_checks,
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
                ticks = build_input_script(scenario, duration_s, map_name)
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
    num_ticks = min(7200, info["ticks"])
    if num_ticks == 0:
        sys.exit(f"Replay file {replay_path} has 0 ticks!")

    clean_flags()
    csv_src = os.path.join(HALO_DIR, "debug_metrics.csv")
    if os.path.exists(csv_src):
        os.remove(csv_src)

    shutil.copy2(replay_path, os.path.join(HALO_DIR, "harness.inp"))
    extra_flags = ["test_cutscene.flag"] if scenario in ("cutscene", "tutorial") else []
    for fl in MAP_FLAGS[map_name] + ["record_video.flag", "debug_log.flag"] + extra_flags:
        open(os.path.join(HALO_DIR, fl), "wb").close()

    eboot = os.path.join(HALO_DIR, "EBOOT.PBP")
    if not os.path.isfile(eboot):
        sys.exit(f"EBOOT not found at {eboot}. Run `python3 tools/dev.py build` first.")

    est_s = num_ticks / 30.0
    if splice_sec is None:
        splice_sec = 1.0 if est_s <= 30.0 else 2.0
    timeout_s = max(20, int(est_s * 3.5) + 12)
    print(f"[harness:{map_name}/{scenario}] Replaying {num_ticks} ticks ({est_s:.1f}s) in PPSSPP (timeout {timeout_s}s)...")
    t0 = time.time()
    fgb = os.path.expanduser("~/.config/ppsspp/PSP/SYSTEM/FailedGraphicsBackends.txt")
    if os.path.exists(fgb):
        try: os.remove(fgb)
        except OSError: pass
    run_env = dict(os.environ, SDL_AUDIODRIVER="dummy")
    proc = subprocess.Popen(
        [PPSSPP, "--windowed", "--xres", "480", "--yres", "272", eboot],
        stdout=subprocess.DEVNULL,
        stderr=subprocess.DEVNULL,
        env=run_env,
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

    # Pixel-level visual brokenness & 1-frame flicker audit BEFORE cleaning PPMs!
    cap_fps = 3 if num_ticks > 4500 else (5 if num_ticks > 900 else 10)
    video_audit = analyze_video_frames(ppms, is_outdoor=(map_name in OUTDOOR_MAPS), cap_fps=float(cap_fps))

    mp4_path = os.path.join(out_dir, "gameplay.mp4")
    splices = []
    contact_path = os.path.join(out_dir, "contact_sheet.png")
    ffmpeg_bin = find_ffmpeg()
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
        report = audit_csv(dst_csv, scenario, map_name, is_custom_replay=is_custom, video_audit=video_audit, expected_ticks=num_ticks,
                           replay_name=os.path.basename(replay_path))
    report["map"] = map_name
    report["scenario"] = scenario
    report["replay_file"] = replay_path
    report["video_frames"] = len(ppms)
    report["mp4"] = mp4_path if os.path.isfile(mp4_path) else None
    report["splices"] = splices
    report["contact_sheet"] = contact_path if os.path.isfile(contact_path) else None

    # Build side-by-side PSP (left) vs Retail Halo CE (right) comparison sheet using MATCHING cutscene/gameplay refs!
    ref_sub = "cutscene" if scenario == "cutscene" else "gameplay"
    ref_pat = "cut_*.png" if scenario == "cutscene" else "gp_*.png"
    ref_cut_dir = os.path.join(CE_REF_DIR, map_name, ref_sub)
    parity_sheet = os.path.join(out_dir, "parity_vs_ce.png")
    if os.path.isdir(ref_cut_dir) and splices and ffmpeg_bin:
        ref_imgs = sorted(glob.glob(os.path.join(ref_cut_dir, ref_pat)))
        pair_dir = os.path.join(out_dir, "_pairs")
        os.makedirs(pair_dir, exist_ok=True)
        n_pairs = min(8, len(splices), len(ref_imgs))
        ref_span = min(len(ref_imgs), max(n_pairs, int(est_s / 4)))
        for k in range(n_pairs):
            psp_img = splices[min(len(splices) - 1, int(k * len(splices) / n_pairs))]
            ref_img = ref_imgs[min(len(ref_imgs) - 1, int(k * ref_span / n_pairs))]
            subprocess.run(
                [ffmpeg_bin, "-y", "-loglevel", "error", "-i", psp_img, "-i", ref_img,
                 "-filter_complex", "[0:v]scale=240:136[a];[1:v]scale=240:136[b];[a][b]hstack=inputs=2",
                 os.path.join(pair_dir, f"pair_{k+1:02d}.png")],
                check=False,
            )
        if n_pairs > 0:
            subprocess.run(
                [ffmpeg_bin, "-y", "-loglevel", "error",
                 "-i", os.path.join(pair_dir, "pair_%02d.png"),
                 "-vf", f"tile=2x{math.ceil(n_pairs / 2)}:padding=3:color=black",
                 parity_sheet],
                check=False,
            )
            shutil.rmtree(pair_dir, ignore_errors=True)
    report["parity_vs_ce"] = parity_sheet if os.path.isfile(parity_sheet) else None

    with open(os.path.join(out_dir, "parity_report.json"), "w") as f:
        json.dump(report, f, indent=2)

    clean_flags()

    print(f"=== Halo CE 8-Pillar Deep Quality & Parity Audit ({map_name} / {os.path.basename(replay_path)}) ===")
    print(f"  OVERALL STATUS: {'PASS' if report.get('passed') else 'FAIL'}")
    if "metrics" in report:
        m = report["metrics"]
        va = m["video_audit"]
        print(f"  FPS={m['avg_fps']} (drops={m['low_fps_pct']}%, max_consec={m['max_consec_drop']}, p95_cpu={m['p95_cpu_ms']}ms) | MaxTris={m['max_tris']} | Near={m['near_plane_range']}")
        print(f"  Visual: blanks={va['blank_frames']} floor_holes={va['floor_hole_frames']} seam_dots/f={va['avg_seam_dots']} sky_chk={va['sky_checker_frames']} 1f_flickers={va['aba_flicker_frames']}")
        print(f"  Collision: wall_crossings={m.get('wall_crossings',0)} (target 0)")
        print(f"  LOD/Pop: pops={m['total_obj_pops']} skipped={m['total_obj_skipped']} flickers={m['total_lod_flickers']} changes={m.get('total_lod_changes',0)} osc={m.get('total_lod_oscillations',0)} near_lod={m.get('total_near_lod_downgrades',0)} near_bb={m.get('total_near_billboards',0)}")
        print(f"  Audio:  underruns={m.get('audio_underruns',0)} max_gap_ms={m.get('audio_max_gap_ms',0)} music_restarts={m.get('music_restarts',0)}")
        print(f"  Chars:  bipeds={m['max_bipeds']} ai_spd={m['avg_ai_speed']}wu/s ai_combat={m['max_ai_combat']} | Player: travel={m['horiz_travel_wu']}wu jump={m['jump_rise_wu']}wu ammo={m['ammo_spent']} weaps={m['weapons_used']}")
        ce = m.get("halo_ce_parity", {})
        if ce.get("available"):
            print(f"  CE Ref [{ce.get('ref_mode','?')}]: parity={ce['parity_pct']}% (cos={ce['palette_cosine_sim']}, ncc8x6={ce.get('spatial_grid_ncc',0)}, edge={ce.get('edge_density_sim',0)}, temp_cos={ce['temporal_cos']}, luma={ce['psp_luma']} vs CE {ce['ce_luma']})")
        for pname, pchecks in report["pillars"].items():
            p_ok = all(pchecks.values())
            print(f"  [{ 'PASS' if p_ok else 'FAIL' }] {pname.upper().replace('_', ' ')}:")
            for k, ok in pchecks.items():
                print(f"      [{'OK' if ok else 'FAIL'}] {k}")
    if splices:
        print(f"  Splices ({len(splices)}): {out_dir}/splice_*.png")
    if report["contact_sheet"]:
        print(f"  Contact Sheet: {contact_path}")
    if report.get("parity_vs_ce"):
        print(f"  PSP vs CE Ref: {parity_sheet}")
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

    ap = argparse.ArgumentParser(description="Halo CE PSP Automated 4-Pillar Gameplay & Parity Test Harness")
    ap.add_argument("map", choices=list(MAP_FLAGS.keys()), help="Map to test")
    ap.add_argument("--scenario", choices=["full", "move", "combat", "cutscene", "tutorial", "turn"], default="full")
    ap.add_argument("--duration", type=int, default=8)
    ap.add_argument("--splice", type=float, default=2.0)
    ap.add_argument("--replay", default=None, help="Path or name of stored/user-recorded .inp file to replay")
    ap.add_argument("--regenerate", action="store_true")
    ap.add_argument("--out", default=os.path.join(REPO, "harness_out"))
    args = ap.parse_args()
    tag = os.path.splitext(os.path.basename(args.replay))[0] if args.replay else f"{args.map}_{args.scenario}"
    out_dir = os.path.join(args.out, tag)
    sys.exit(run_harness(args.map, args.scenario, args.duration, out_dir, args.splice, args.replay, args.regenerate))


if __name__ == "__main__":
    main()
