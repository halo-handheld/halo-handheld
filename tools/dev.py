#!/usr/bin/env python3
"""
Deterministic, token-saving dev/cook/test/build/capture/inspect CLI for `halo-psp-port`.
Automated pair checks need websocket-client. Video review reels need ffmpeg.

Usage:
  python3 tools/dev.py temp
  python3 tools/dev.py test [filter]
  python3 tools/dev.py build
  python3 tools/dev.py probe
  python3 tools/dev.py pair prepare|build|probe|run|check
  python3 tools/dev.py cook <map> [--bsp 0 | --shared | --props | --scripts | --all]
  python3 tools/dev.py capture <map> --frames 1,12,60 [--out <dir>] [--flags f1,f2] [--timeout 50] [--mp4]
  python3 tools/dev.py inspect <map>
  python3 tools/dev.py clean-ppsspp
  python3 tools/dev.py sync-psp
  python3 tools/dev.py verify
"""
import argparse
import glob
import hashlib
import os
import shutil
import struct
import subprocess
import sys
import time
import zlib

REPO = os.path.abspath(os.path.join(os.path.dirname(__file__), ".."))
MAPS_DIR = "<HOME>/Desktop/halo-psp-plan/extracted-rev2/maps"
HALO_DIR = "<HOME>/.config/ppsspp/PSP/GAME/HALO"
PSP_VOL = "/Volumes/PSP/PSP/GAME/HALO"
PPSSPP = "/Applications/PPSSPPSDL.app/Contents/MacOS/PPSSPPSDL"
CHECK_TEMP = "<HOME>/.gemini/antigravity/scratch/check_temp.py"
DEFAULT_CAP_ROOT = "<HOME>/.gemini/antigravity/brain/<SESSION_ID>/scratch/captures"

MAX_SKEL_NODES = 34  # halo-psp/src/models.rs
SHARED_PACK_CAP_BYTES = 3200 * 1024
BSP_PACK_CAP_BYTES = 7 * 1024 * 1024
EBOOT_CAP_BYTES = 5 * 1024 * 1024      # container EBOOT.PBP storage size (Memory Stick)
PRX_RAM_CAP_BYTES = 4 * 1024 * 1024    # halo-psp.prx = actual loaded PSP RAM footprint

def cargo_env():
    env = os.environ.copy()
    cargo_bin = os.path.expanduser("~/.cargo/bin")
    if cargo_bin not in env.get("PATH", ""):
        env["PATH"] = f"{cargo_bin}:{env.get('PATH', '')}"
    env["CARGO_BUILD_JOBS"] = "1"
    return env

def sha256(path):
    h = hashlib.sha256()
    with open(path, "rb") as f:
        for chunk in iter(lambda: f.read(65536), b""):
            h.update(chunk)
    return h.hexdigest()

def check_temp(enforce=True):
    if not os.path.exists(CHECK_TEMP):
        print("[temp] check_temp.py not found; skipping")
        return True
    while True:
        res = subprocess.run([sys.executable, CHECK_TEMP], capture_output=True, text=True)
        out = (res.stdout + res.stderr).strip()
        print(f"[temp] {out}")
        if not enforce or "soc_avg=" not in out:
            return True
        try:
            avg = float(out.split("soc_avg=")[1].split("C")[0])
        except ValueError:
            return True
        if avg < 56.0:
            return True
        print(f"[temp] WARNING: soc_avg={avg:.1f}C >= 56.0C — pausing 60s to cool down...")
        time.sleep(60)


def run(cmd, cwd=REPO, check=True):
    print(f"+ {' '.join(cmd)}")
    return subprocess.run(cmd, cwd=cwd, env=cargo_env(), check=check)

def clean_ppsspp():
    perf_dir = os.path.join(HALO_DIR, "perf")
    removed = 0
    for pat in [os.path.join(HALO_DIR, "*.flag"), os.path.join(perf_dir, "vid_*.ppm")]:
        for p in glob.glob(pat):
            os.remove(p)
            removed += 1
    print(f"[clean] Removed {removed} temp flag/ppm files from {HALO_DIR}")

def ppm_to_png(src_ppm, dst_png):
    with open(src_ppm, "rb") as f:
        data = f.read()
    i, tokens = 0, []
    while len(tokens) < 4:
        while data[i:i+1] in (b" ", b"\t", b"\r", b"\n"):
            i += 1
        if data[i:i+1] == b"#":
            i = data.index(b"\n", i) + 1
            continue
        j = i
        while data[j:j+1] not in (b" ", b"\t", b"\r", b"\n"):
            j += 1
        tokens.append(data[i:j])
        i = j
    i += 1
    w, h = int(tokens[1]), int(tokens[2])
    rgb = data[i:i + w * h * 3]
    def chunk(tag, body):
        return struct.pack(">I", len(body)) + tag + body + struct.pack(">I", zlib.crc32(tag + body) & 0xFFFFFFFF)
    raw = b"".join(b"\x00" + rgb[y*w*3:(y+1)*w*3] for y in range(h))
    png = b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", w, h, 8, 2, 0, 0, 0)) + chunk(b"IDAT", zlib.compress(raw, 6)) + chunk(b"IEND", b"")
    with open(dst_png, "wb") as f:
        f.write(png)

def cmd_temp(_args):
    check_temp(enforce=False)

def cmd_test(args):
    cmd = ["cargo", "test", "--workspace", "--exclude", "halo-psp"]
    if args.filter:
        cmd.append(args.filter)
    if args.nocapture:
        cmd += ["--", "--nocapture"]
    run(cmd)

def cmd_probe(_args):
    """Test the link protocol and build its standalone, normal-memory EBOOT."""
    probe = os.path.join(REPO, "tools", "adhoc-probe")
    check_temp(enforce=True)
    run(["cargo", "test", "--lib", "--locked"], cwd=probe)
    check_temp(enforce=True)
    run(["cargo", "psp", "--release"], cwd=probe)
    out = os.path.join(probe, "target/mipsel-sony-psp/release")
    # This mksfo overwrites DISC_ID with a retail default unless --bare is set.
    # Keep XMB metadata, PPSSPP and the adhocctl product code in sync.
    run(["mksfo", "--bare", "-s", "TITLE=PSP Link Check", "-s", "DISC_ID=HBLC00001",
         "-s", "CATEGORY=MG", "-s", "DISC_VERSION=1.00", "-s", "PSP_SYSTEM_VER=1.00",
         "-d", "BOOTABLE=1", "-d", "PARENTAL_LEVEL=1", "-d", "REGION=32768",
         "PSP Link Check", "PARAM.SFO"], cwd=out)
    run(["pack-pbp", "EBOOT.PBP", "PARAM.SFO", "NULL", "NULL", "NULL", "NULL",
         "NULL", "adhoc-probe.prx", "NULL"], cwd=out)
    pbp = os.path.join(out, "EBOOT.PBP")
    print(f"[probe] {pbp} SHA256={sha256(pbp)}")

def cmd_build(_args, destination=None):
    check_temp(enforce=True)
    trace = destination and getattr(_args, 'action', '') in ('crossing-build', 'crossing-check')
    run(["./tools/build-eboot.sh"] + (["--duel-trace" if trace else "--duel"] if destination else []))
    build = "target/ppsspp-pair/build" if trace else "target"
    src = os.path.join(REPO, build, "mipsel-sony-psp/release/EBOOT.PBP")
    dst = os.path.join(destination or HALO_DIR, "EBOOT.PBP")
    sz = os.path.getsize(src)
    prx = os.path.join(os.path.dirname(src), "halo-psp.prx")
    prx_sz = os.path.getsize(prx) if os.path.isfile(prx) else None
    if prx_sz is None:
        print(f"[build] WARNING: {prx} not found; PRX RAM cap not checked")
    else:
        assert prx_sz <= PRX_RAM_CAP_BYTES, f"halo-psp.prx RAM footprint too large: {prx_sz} > {PRX_RAM_CAP_BYTES}"
        print(f"[build] PRX (RAM)      {prx_sz/1048576:.2f} MiB / {PRX_RAM_CAP_BYTES/1048576:.0f} MiB cap")
    print(f"[build] EBOOT (storage) {sz/1048576:.2f} MiB / {EBOOT_CAP_BYTES/1048576:.0f} MiB cap")
    assert sz <= EBOOT_CAP_BYTES, f"EBOOT.PBP too large: {sz} > {EBOOT_CAP_BYTES}"
    os.makedirs(os.path.dirname(dst), exist_ok=True)
    shutil.copy2(src, dst)
    h1, h2 = sha256(src), sha256(dst)
    assert h1 == h2, "SHA-256 mismatch after staging EBOOT.PBP!"
    err_doc = os.path.join(REPO, "docs", "ERROR_CODES.txt")
    if os.path.isfile(err_doc):
        shutil.copy2(err_doc, os.path.join(destination or HALO_DIR, "ERROR_CODES.txt"))
    print(f"[build] OK EBOOT.PBP ({sz/1024:.0f} KB, MEMSIZE=1) SHA256={h1[:16]}... staged -> {dst}")

def cmd_cook(args, destination=None):
    check_temp(enforce=True)
    run(["cargo", "build", "--release", "-p", "halo-cook"])
    cook_bin = os.path.join(REPO, "target/release/halo-cook")
    map_file = os.path.join(MAPS_DIR, f"{args.map}.map")
    out_dir = os.path.join(destination or HALO_DIR, "packs", args.map)
    os.makedirs(out_dir, exist_ok=True)
    if not os.path.exists(map_file):
        sys.exit(f"Map not found: {map_file}")

    modes = []
    if args.all:
        modes = [["--bsp", "0"], ["--props"], ["--scripts"]]
    else:
        if args.bsp is not None:
            modes.append(["--bsp", str(args.bsp)])
        if args.shared:
            modes.append(["--shared-only"])
        if args.props:
            modes.append(["--props"])
        if args.scripts:
            modes.append(["--scripts"])
        if not modes:
            modes = [["--bsp", "0"], ["--props"]]

    for m in modes:
        run([cook_bin, map_file, *m, "--out", out_dir])

    # Enforce PSP-3000 slab budgets automatically!
    sh_p = os.path.join(out_dir, "shared.hpak")
    if os.path.exists(sh_p):
        sz = os.path.getsize(sh_p)
        print(f"[budget] {args.map}/shared.hpak = {sz/1024:.1f} KB / {SHARED_PACK_CAP_BYTES/1024:.0f} KB")
        assert sz <= SHARED_PACK_CAP_BYTES, f"{sh_p} exceeds SHARED_PACK_CAP ({sz} > {SHARED_PACK_CAP_BYTES})!"
    for name, limit_kib in (("props.hpak", 9216), ("scripts.hpak", 960), ("sounds.hbnk", 1792)):
        path = os.path.join(out_dir, name)
        if os.path.isfile(path) and os.path.getsize(path) > limit_kib * 1024:
            sys.exit(f"{path} exceeds {limit_kib} KiB runtime capacity")
    for bp in sorted(glob.glob(os.path.join(out_dir, "bsp*.hpak"))):
        sz = os.path.getsize(bp)
        print(f"[budget] {args.map}/{os.path.basename(bp)} = {sz/1024/1024:.2f} MB / {BSP_PACK_CAP_BYTES/1024/1024:.1f} MB")
        assert sz <= BSP_PACK_CAP_BYTES, f"{bp} exceeds 7 MiB BSP slot!"
    check_temp(enforce=False)

def cmd_capture(args):
    check_temp(enforce=True)
    perf_dir = os.path.join(HALO_DIR, "perf")
    out_dir = args.out or os.path.join(DEFAULT_CAP_ROOT, args.map)
    os.makedirs(perf_dir, exist_ok=True)
    os.makedirs(out_dir, exist_ok=True)
    clean_ppsspp()

    frames = [int(x.strip()) for x in args.frames.split(",") if x.strip()]
    max_frame = max(frames)
    flags = ["record_video.flag"]
    if args.map == "a10":
        flags.append("test_cutscene.flag")
    elif args.map == "a30":
        flags += ["map_a30.flag", "test_a30_lz.flag"]
    elif args.map == "b30":
        flags.append("map_b30.flag")
    elif args.map == "bloodgulch":
        flags.append("map_bloodgulch.flag")
    elif args.map == "beavercreek":
        flags.append("map_beavercreek.flag")
    elif args.map == "hangemhigh":
        flags.append("map_hangemhigh.flag")
    elif args.map == "chillout":
        flags.append("map_chillout.flag")
    elif args.map == "wizard":
        flags.append("map_wizard.flag")
    elif args.map == "damnation":
        flags.append("map_damnation.flag")
    elif args.map == "sidewinder":
        flags.append("map_sidewinder.flag")
    elif args.map == "menu":
        flags.append("test_menu.flag")
    if args.flags:
        for fl in args.flags.split(","):
            fl = fl.strip()
            if fl and fl not in flags:
                flags.append(fl)

    for fl in flags:
        open(os.path.join(HALO_DIR, fl), "w").close()

    proc = subprocess.Popen(
        [PPSSPP, "--windowed", "--xres", "480", "--yres", "272", os.path.join(HALO_DIR, "EBOOT.PBP")],
        stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
    )
    target = os.path.join(perf_dir, f"vid_{max_frame:03d}.ppm")
    t0 = time.time()
    try:
        while time.time() - t0 < args.timeout:
            if os.path.exists(target) and os.path.getsize(target) > 100000:
                break
            if proc.poll() is not None:
                break
            time.sleep(0.35)
    finally:
        proc.terminate()
        try:
            proc.wait(timeout=4)
        except subprocess.TimeoutExpired:
            proc.kill()

    ppms = sorted(glob.glob(os.path.join(perf_dir, "vid_*.ppm")))
    print(f"[capture:{args.map}] {time.time()-t0:.1f}s | captured {len(ppms)} frames")
    saved = []
    for n in frames:
        p = os.path.join(perf_dir, f"vid_{n:03d}.ppm")
        if os.path.exists(p) and os.path.getsize(p) > 100000:
            dst = os.path.join(out_dir, f"vid_{n:03d}.png")
            ppm_to_png(p, dst)
            saved.append(dst)
            print(f"  -> {dst}")

    if args.mp4 and shutil.which("ffmpeg") and ppms:
        mp4 = os.path.join(out_dir, f"{args.map}_review.mp4")
        subprocess.run(
            ["ffmpeg", "-y", "-framerate", "15", "-i", os.path.join(perf_dir, "vid_%03d.ppm"),
             "-c:v", "libx264", "-pix_fmt", "yuv420p", mp4],
            stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, check=False,
        )
        if os.path.exists(mp4):
            print(f"  -> {mp4}")

    clean_ppsspp()
    check_temp(enforce=False)

def cmd_inspect(args):
    pdir = os.path.join(HALO_DIR, "packs", args.map)
    if not os.path.isdir(pdir):
        sys.exit(f"Pack directory not found: {pdir}")
    print(f"=== Inspect {args.map} ({pdir}) ===")
    for fn in sorted(os.listdir(pdir)):
        fp = os.path.join(pdir, fn)
        print(f"  {fn:22} {os.path.getsize(fp)/1024:8.1f} KB")
    sh = os.path.join(pdir, "shared.hpak")
    if os.path.exists(sh):
        with open(sh, "rb") as f:
            b = f.read()
        magic, ver, mcnt, moff, tcnt, toff = struct.unpack_from("<4sIIIII", b, 0)
        if moff + 80 * mcnt > len(b):
            sys.exit(f"Invalid shared model table in {sh}")
        print(f"  shared.hpak: models={mcnt} textures={tcnt}/256 size={len(b)/1024:.1f}KB/{SHARED_PACK_CAP_BYTES/1024:.0f}KB")
        for i in range(mcnt):
            mid, pcnt, poff, ncnt, noff, tris, cx, cy, cz, sx, sy, sz, u0, u1, acnt, aoff = struct.unpack_from("<6I8f2I", b, moff + i * 80)
            warn = " [WARN: 0 ANIMS!]" if (mid in (3, 4, 5, 10, 11, 12, 13, 14) and acnt == 0) else ""
            if ncnt > MAX_SKEL_NODES:
                # Match models.rs MAX_SKEL_NODES and PackModelPart's 8-entry palette.
                bones = set()
                lod_count, lod_offset = struct.unpack_from("<II", b, moff + i * 80 + 64)
                for count, offset in [(pcnt, poff), (lod_count, lod_offset)]:
                    if offset + count * 32 > len(b):
                        sys.exit(f"Invalid part table for model {mid}")
                    for j in range(count):
                        base = offset + j * 32
                        if struct.unpack_from("<I", b, base + 20)[0] & 1:
                            bones.update(b[base + 4:base + 4 + min(b[base + 3], 8)])
                warn += f" [skeleton >{MAX_SKEL_NODES}, clamped palette indices={sorted(k for k in bones if k >= MAX_SKEL_NODES)}]"
            print(f"    mdl[{i:2}] id={mid:2} parts={pcnt:2} nodes={ncnt:2} tris={tris:4} anims={acnt}{warn}")

def cmd_sync_psp(_args):
    if not os.path.isdir("/Volumes/PSP"):
        sys.exit("PSP SD card (/Volumes/PSP) is not mounted!")
    os.makedirs(PSP_VOL, exist_ok=True)
    src_eboot = os.path.join(REPO, "target/mipsel-sony-psp/release/EBOOT.PBP")
    dst_eboot = os.path.join(PSP_VOL, "EBOOT.PBP")
    shutil.copy2(src_eboot, dst_eboot)
    assert sha256(src_eboot) == sha256(dst_eboot), "EBOOT SHA-256 mismatch on SD card!"
    src_packs = os.path.join(HALO_DIR, "packs")
    dst_packs = os.path.join(PSP_VOL, "packs")
    shutil.copytree(src_packs, dst_packs, dirs_exist_ok=True)
    print(f"[sync-psp] Synced EBOOT.PBP ({sha256(dst_eboot)[:16]}...) & packs -> {PSP_VOL}")

def cmd_harness(args):
    check_temp(enforce=True)
    cmd = [
        sys.executable,
        os.path.join(REPO, "tools/harness.py"),
        args.map,
        "--scenario", args.scenario,
        "--duration", str(args.duration),
        *(["--splice", str(args.splice)] if args.splice is not None else []),
        "--out", args.out,
    ]
    if args.replay:
        cmd += ["--replay", args.replay]
    run(cmd)
    check_temp(enforce=False)

def cmd_verify(_args):
    check_temp(enforce=True)
    run(["cargo", "test", "--workspace", "--exclude", "halo-psp"])
    cmd_build(None)
    clean_ppsspp()
    check_temp(enforce=False)
    print("[verify] ALL GATES PASSED (tests + MEMSIZE=1 EBOOT + SHA256 + hygiene)")

def cmd_server(args):
    check_temp()
    run(["cargo", "build", "--release", "-p", "halo-server"])
    if not args.build_only:
        cmd = ["target/release/halo-server", "--bind", args.bind, "--map", args.map,
               "--limit", str(args.limit), "--packs", args.packs, "--name", args.name, "--region", args.region]
        if args.master:
            cmd += ["--master", args.master]
        if args.no_discovery:
            cmd += ["--no-discovery"]
        run(cmd)

def cmd_pair(args):
    if args.team and args.action != "server-check":
        raise SystemExit("--team requires pair server-check")
    sys.dont_write_bytecode = True
    if args.action not in ("server-check", "finish-check", "crossing-check", "dedicated") and (any(args.rtt_ms) or args.loss_pct):
        raise SystemExit("Simulated delay and loss require pair dedicated, server-check, crossing-check or finish-check.")
    if not all(0 <= ms <= 1000 for ms in args.rtt_ms) or not 0 <= args.loss_pct <= 100:
        raise SystemExit("Use 0–1000 ms per player and 0–100 percent packet loss.")
    if args.play_rtt_ms is not None and (args.action != "server-check"
            or not all(0 <= ms <= 1000 for ms in args.play_rtt_ms)):
        raise SystemExit("--play-rtt-ms requires server-check and two delays from 0 to 1000 ms.")
    if args.runner_burst and args.action != 'crossing-check':
        raise SystemExit("--runner-burst requires pair crossing-check")
    if args.action in ("finish-check", "crossing-check"):
        import json
        if args.map != "beavercreek" or args.ip:
            raise SystemExit(f"{args.action} uses Battle Creek on loopback.")
        check_temp()
        # Launch the test binary directly so cleanup reaps the actual listener.
        build = subprocess.run(["cargo", "test", "-p", "halo-server", "--no-run",
                                "--message-format=json-render-diagnostics"],
                               cwd=REPO, env=cargo_env(), stdout=subprocess.PIPE, check=True)
        args.test_server, = [m["executable"] for m in map(json.loads, build.stdout.splitlines())
                             if m.get("executable") and m["target"]["name"] == "halo-server"]
    if args.action in ("server-check", "recovery-check", "directory-check", "dedicated", "server-lan"):
        cmd_server(argparse.Namespace(build_only=True))
    from ppsspp_pair import pair
    pair(args, REPO, HALO_DIR, PPSSPP, check_temp, cmd_build, cmd_cook, cmd_probe)

def main():
    ap = argparse.ArgumentParser(description="halo-psp-port deterministic dev/test tool")
    sub = ap.add_subparsers(dest="cmd", required=True)

    sub.add_parser("temp").set_defaults(fn=cmd_temp)

    p_t = sub.add_parser("test")
    p_t.add_argument("filter", nargs="?")
    p_t.add_argument("--nocapture", action="store_true")
    p_t.set_defaults(fn=cmd_test)

    sub.add_parser("probe").set_defaults(fn=cmd_probe)
    server = sub.add_parser("server", help="Authoritative LAN Slayer server")
    server.add_argument("--bind", default="127.0.0.1:27400")
    server.add_argument("--map", default="beavercreek", choices=["beavercreek", "bloodgulch", "hangemhigh", "chillout", "wizard", "damnation", "sidewinder"])
    server.add_argument("--limit", type=int, default=15, choices=[15, 25, 50])
    server.add_argument("--packs", default="target/ppsspp-pair/host/PSP/GAME/HALO/packs")
    server.add_argument("--build-only", action="store_true")
    server.add_argument("--name", default="SLAYER01")
    server.add_argument("--region", default="lan")
    server.add_argument("--master", help="Announce to the specified directory HOST:PORT")
    server.add_argument("--no-discovery", action="store_true", help="Direct IP only")
    server.set_defaults(fn=cmd_server)
    pair = sub.add_parser("pair", help="Isolated PPSSPP multiplayer test (pair, LAN Ad Hoc, or dedicated UDP relay)")
    pair.add_argument("action", choices=["prepare", "build", "probe", "run", "check", "keyboard-check", "armor-check", "recovery-check", "directory-check", "lan", "online", "relay-check", "server-check", "crossing-build", "crossing-check", "finish-check", "finish-clip", "dedicated", "server-lan"])
    pair.add_argument("--map", default="beavercreek", choices=["beavercreek","bloodgulch","hangemhigh","chillout","wizard","damnation","sidewinder"])
    pair.add_argument("--ip", default=None, help="Override Mac LAN IP for `pair lan`/`pair online` (auto-detected if omitted)")
    pair.add_argument("--port", type=int, default=27400, help="UDP relay port for `pair online` (default: 27400)")
    pair.add_argument("--rtt-ms", nargs=2, type=int, default=(0, 0), metavar=("P1", "P2"),
                      help="Added round-trip delay per player for dedicated, server-check, crossing-check or finish-check")
    pair.add_argument("--team", action="store_true", help="Run server-check in Team Slayer")
    pair.add_argument("--runner-burst", action="store_true",
                      help="Drop six runner input packets at the first movement in crossing-check")
    pair.add_argument("--play-rtt-ms", nargs=2, type=int, metavar=("P1", "P2"),
                      help="Change added RTT at tick 60 of the first server-check match")
    pair.add_argument("--loss-pct", type=int, default=0,
                      help="Simulated packet loss per direction for dedicated, server-check, crossing-check or finish-check")
    pair.set_defaults(fn=cmd_pair)
    sub.add_parser("build").set_defaults(fn=cmd_build)

    p_c = sub.add_parser("cook")
    p_c.add_argument("map")
    p_c.add_argument("--bsp", type=int)
    p_c.add_argument("--shared", action="store_true")
    p_c.add_argument("--props", action="store_true")
    p_c.add_argument("--scripts", action="store_true")
    p_c.add_argument("--all", action="store_true")
    p_c.set_defaults(fn=cmd_cook)

    p_cap = sub.add_parser("capture")
    p_cap.add_argument("map")
    p_cap.add_argument("--frames", required=True)
    p_cap.add_argument("--out")
    p_cap.add_argument("--flags")
    p_cap.add_argument("--timeout", type=float, default=50.0)
    p_cap.add_argument("--mp4", action="store_true")
    p_cap.set_defaults(fn=cmd_capture)

    p_i = sub.add_parser("inspect")
    p_i.add_argument("map")
    p_i.set_defaults(fn=cmd_inspect)

    sub.add_parser("clean-ppsspp").set_defaults(fn=lambda _: clean_ppsspp())
    sub.add_parser("sync-psp").set_defaults(fn=cmd_sync_psp)
    p_har = sub.add_parser("harness", help="Run scripted gameplay harness + ffmpeg 2s splicer + Halo CE parity audit")
    p_har.add_argument("map", choices=["a10", "a30", "b30", "bloodgulch", "beavercreek", "hangemhigh", "chillout", "wizard", "damnation", "sidewinder"])
    p_har.add_argument("--scenario", choices=["full", "move", "combat", "cutscene"], default="full")
    p_har.add_argument("--duration", type=int, default=9)
    p_har.add_argument("--splice", type=float, default=None)
    p_har.add_argument("--replay", default=None, help="Stored or user-recorded .inp replay file")
    p_har.add_argument("--out", default=os.path.join(REPO, "harness_out"))
    p_har.set_defaults(fn=cmd_harness)

    sub.add_parser("verify").set_defaults(fn=cmd_verify)

    args = ap.parse_args()
    args.fn(args)

if __name__ == "__main__":
    main()
