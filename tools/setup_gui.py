#!/usr/bin/env python3
"""Zero-dependency local web GUI setup tool for Halo Handheld (PSP).

Why a local web UI instead of Tkinter?
- macOS's built-in Python 3.9 ships legacy Tk 8.5, which renders blank dark windows on modern macOS.
- Python's built-in `http.server` + `webbrowser` works identically on macOS, Linux, and Windows/WSL2
  with zero extra installs, zero pip packages, and a clean modern UI.

Security:
- Binds strictly to 127.0.0.1 on a random ephemeral port.
- Every API call requires a random per-launch token embedded in the served page.

Reuses all validation and packaging helpers from tools/setup_game.py.
Uses YOUR OWN legal original Xbox Halo: Combat Evolved (.map files, version 5).
"""

from __future__ import annotations

import json
import os
import platform
import secrets
import shutil
import subprocess
import sys
import threading
import webbrowser
from http import HTTPStatus
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from urllib.parse import parse_qs, urlparse

THIS_DIR = Path(__file__).resolve().parent
if str(THIS_DIR) not in sys.path:
    sys.path.insert(0, str(THIS_DIR))

import setup_game as core  # noqa: E402

TOKEN = secrets.token_urlsafe(24)


class BuildState:
    def __init__(self) -> None:
        self.lock = threading.Lock()
        self.running = False
        self.status = "Ready. Choose your original Xbox .map folder to begin."
        self.logs: list[str] = []
        self.result: str = "idle"  # idle | running | ok | error | cancelled
        self.cancel_event = threading.Event()
        self.active_proc: subprocess.Popen[str] | None = None
        self.last_out_dir: str = str(core.DEFAULT_OUT)

    def reset_for_run(self, out_dir: str) -> None:
        with self.lock:
            self.running = True
            self.status = "Starting build..."
            self.logs = []
            self.result = "running"
            self.cancel_event.clear()
            self.last_out_dir = out_dir

    def log(self, line: str) -> None:
        with self.lock:
            self.logs.append(line)
            if len(self.logs) > 2000:
                self.logs = self.logs[-1500:]

    def set_status(self, text: str) -> None:
        with self.lock:
            self.status = text

    def finish(self, result: str, message: str) -> None:
        with self.lock:
            self.running = False
            self.result = result
            self.status = message
            self.active_proc = None
            self.logs.append(f"\n[{result.upper()}] {message}")

    def snapshot(self, since: int) -> dict:
        with self.lock:
            return {
                "running": self.running,
                "result": self.result,
                "status": self.status,
                "logs": self.logs[since:],
                "next": len(self.logs),
                "out_dir": self.last_out_dir,
            }


STATE = BuildState()


def pick_folder_native(prompt: str) -> str:
    """Open a native OS folder picker when available; return '' if cancelled or unsupported."""
    sys_name = platform.system()
    try:
        if sys_name == "Darwin":
            script = f'POSIX path of (choose folder with prompt "{prompt}")'
            res = subprocess.run(["osascript", "-e", script], capture_output=True, text=True)
            return res.stdout.strip() if res.returncode == 0 else ""
        if sys_name == "Linux":
            if shutil.which("zenity"):
                res = subprocess.run(
                    ["zenity", "--file-selection", "--directory", f"--title={prompt}"],
                    capture_output=True,
                    text=True,
                )
                return res.stdout.strip() if res.returncode == 0 else ""
            if shutil.which("kdialog"):
                res = subprocess.run(
                    ["kdialog", "--getexistingdirectory", str(Path.home())],
                    capture_output=True,
                    text=True,
                )
                return res.stdout.strip() if res.returncode == 0 else ""
    except OSError:
        return ""
    return ""


def open_folder_native(path: Path) -> None:
    path.mkdir(parents=True, exist_ok=True)
    sys_name = platform.system()
    if sys_name == "Darwin":
        subprocess.Popen(["open", str(path)])
    elif sys_name == "Windows":
        subprocess.Popen(["explorer", str(path)])
    else:
        subprocess.Popen(["xdg-open", str(path)])


def check_tools_detail(need_eboot: bool) -> dict:
    core.ensure_path_env()
    rust_ok = shutil.which("cargo") is not None and shutil.which("rustc") is not None
    cargo_psp_ok = shutil.which("cargo-psp") is not None
    pspdev_ok = shutil.which("mksfo") is not None and shutil.which("pack-pbp") is not None
    prebuilt_cook = core.auto_find_halo_cook()
    prebuilt = core.auto_find_eboot() if need_eboot else None
    need_compile_cook = prebuilt_cook is None
    need_compile = need_eboot and prebuilt is None
    missing = core.check_tools(need_eboot=need_compile, need_cook=need_compile_cook)
    tools = []
    if prebuilt_cook is not None:
        tools.append({
            "name": f"Prebuilt Converter ({prebuilt_cook.name})",
            "ok": True,
            "required": True,
            "fix": "",
        })
    else:
        tools.append({"name": "Rust (cargo / rustc)", "ok": rust_ok, "required": True, "fix": "https://rustup.rs"})
    if prebuilt is not None:
        tools.append({
            "name": f"Prebuilt EBOOT ({prebuilt.name})",
            "ok": True,
            "required": True,
            "fix": "",
        })
    if need_compile:
        tools.extend([
            {"name": "cargo-psp", "ok": cargo_psp_ok, "required": True, "fix": "cargo install cargo-psp"},
            {
                "name": "PSPDEV (mksfo / pack-pbp)",
                "ok": pspdev_ok,
                "required": True,
                "fix": "https://pspdev.github.io/installation.html",
            },
        ])
    xiso = core.find_extract_xiso()
    if xiso is not None:
        tools.append({"name": f"ISO Extractor ({xiso.name})", "ok": True, "required": False, "fix": ""})
    return {
        "ok": len(missing) == 0,
        "tools": tools,
        "prebuilt_cook": str(prebuilt_cook) if prebuilt_cook is not None else "",
        "prebuilt_eboot": str(prebuilt) if prebuilt is not None else "",
        "has_xiso": xiso is not None,
        "missing_text": "\n\n".join(missing),
        "platform": platform.system(),
    }


def validate_maps(raw_path: str, mode: str) -> dict:
    if not raw_path.strip():
        return {"ok": False, "error": "Enter or pick your Xbox .iso file or extracted maps/ folder.", "items": []}
    picked = core.clean_user_path(raw_path)
    xiso = core.find_extract_xiso()
    if picked.is_file() and picked.suffix.lower() in (".iso", ".xiso"):
        if xiso is not None:
            return {
                "ok": True,
                "error": "",
                "items": [{"name": picked.name, "ok": True, "message": "Xbox ISO ready — will auto-extract with extract-xiso!"}],
                "resolved": str(picked),
                "is_iso": True,
            }
        return {
            "ok": False,
            "error": (
                f"You selected an ISO file ({picked.name}), and extract-xiso was not found. "
                "Download extract-xiso from https://github.com/XboxDev/extract-xiso/releases "
                "and place it in this folder (or Downloads), or extract the ISO first."
            ),
            "items": [],
        }
    if not picked.is_dir():
        return {"ok": False, "error": f"Folder or ISO not found: {picked}", "items": []}

    maps_dir, isos = core.resolve_maps_dir(picked)
    if isos:
        if xiso is not None:
            return {
                "ok": True,
                "error": "",
                "items": [{"name": isos[0].name, "ok": True, "message": "Xbox ISO found — will auto-extract with extract-xiso!"}],
                "resolved": str(isos[0]),
                "is_iso": True,
            }
        names = ", ".join(p.name for p in isos[:3])
        return {
            "ok": False,
            "error": (
                f"Found ISO file(s) ({names}), and extract-xiso was not found. "
                "Put extract-xiso in this folder (or Downloads) so Setup can extract it automatically, "
                "or unpack it manually first."
            ),
            "items": [],
        }

    required = core.REQUIRED_MAPS_ALL if mode == "all" else core.REQUIRED_MAPS_MP
    items = []
    all_ok = True
    for name in required:
        found = core.find_map_file(maps_dir, name)
        if found is None:
            items.append({"name": f"{name}.map", "ok": False, "message": "Missing"})
            all_ok = False
            continue
        ok, reason = core.check_map_header(found)
        items.append(
            {
                "name": found.name,
                "ok": ok,
                "message": "Valid Xbox v5" if ok else reason,
            }
        )
        if not ok:
            all_ok = False
    return {"ok": all_ok, "error": "", "items": items, "resolved": str(maps_dir)}


def run_step(cmd: list[str], cwd: Path | None = None) -> None:
    if STATE.cancel_event.is_set():
        raise RuntimeError("Cancelled by user.")
    STATE.log("  > " + " ".join(cmd))
    proc = subprocess.Popen(
        cmd,
        cwd=str(cwd or core.ROOT),
        stdout=subprocess.PIPE,
        stderr=subprocess.STDOUT,
        text=True,
        bufsize=1,
    )
    with STATE.lock:
        STATE.active_proc = proc
    assert proc.stdout is not None
    for line in proc.stdout:
        STATE.log(line.rstrip())
        if STATE.cancel_event.is_set():
            proc.terminate()
            break
    rc = proc.wait()
    with STATE.lock:
        STATE.active_proc = None
    if STATE.cancel_event.is_set():
        raise RuntimeError("Cancelled by user.")
    if rc != 0:
        raise RuntimeError(f"Command failed (exit code {rc}): {' '.join(cmd)}")


def build_worker(
    maps_dir: Path,
    mode: str,
    out_dir: Path,
    packs_only: bool,
    master_val: str,
    psp_raw: str,
) -> None:
    try:
        core.ensure_path_env()
        if maps_dir.is_file() and maps_dir.suffix.lower() in (".iso", ".xiso"):
            STATE.set_status(f"Extracting Xbox ISO ({maps_dir.name})...")
            STATE.log(f"=== Extracting Xbox ISO: {maps_dir.name} ===")
            maps_dir = core.extract_iso(maps_dir, out_dir.parent / "_extracted_iso", log_fn=STATE.log)
            STATE.log(f"Using extracted maps folder: {maps_dir}")

        required = core.REQUIRED_MAPS_ALL if mode == "all" else core.REQUIRED_MAPS_MP
        maps_files: dict[str, Path] = {}
        for name in required:
            found = core.find_map_file(maps_dir, name)
            if found is None:
                raise RuntimeError(f"Missing {name}.map in {maps_dir}")
            ok, reason = core.check_map_header(found)
            if not ok:
                raise RuntimeError(f"Invalid {found.name}: {reason}")
            maps_files[name] = found

        prebuilt_cook = core.auto_find_halo_cook()
        if prebuilt_cook is not None:
            STATE.set_status(f"Using prebuilt converter ({prebuilt_cook.name})...")
            STATE.log(f"=== Using prebuilt halo-cook ({prebuilt_cook.name}) — zero Rust build! ===")
            cook_bin = prebuilt_cook
        else:
            STATE.set_status("Building asset converter (halo-cook)...")
            STATE.log("=== Building halo-cook (isolated host build, skips rust-psp) ===")
            cook_bin = core.build_halo_cook_isolated()
        STATE.log(f"Ready: {cook_bin}")

        packs_dir = out_dir / "packs"
        ui_out = packs_dir / "ui"
        ui_out.mkdir(parents=True, exist_ok=True)

        STATE.set_status("Converting menu UI pack (ui)...")
        STATE.log("\n=== Converting menu UI pack (ui) ===")
        run_step([str(cook_bin), str(maps_files["ui"]), "--out", str(ui_out)])

        STATE.set_status("Converting HUD pack (hud.hpak)...")
        STATE.log("\n=== Converting HUD pack (hud.hpak) ===")
        run_step([str(cook_bin), str(maps_files["bloodgulch"]), "--hud", "--out", str(ui_out)])

        STATE.set_status("Converting first-person weapons pack (all 8 weapons)...")
        STATE.log("\n=== Converting FP weapons pack (fp_weapons.hpak) ===")
        run_step([str(cook_bin), str(maps_files["bloodgulch"]), "--fp", "--out", str(ui_out)])

        for name in core.MP_MAPS:
            STATE.set_status(f"Converting multiplayer map: {name}...")
            STATE.log(f"\n=== Converting MP map: {name} ===")
            m_out = packs_dir / name
            m_out.mkdir(parents=True, exist_ok=True)
            run_step([str(cook_bin), str(maps_files[name]), "--out", str(m_out)])
            run_step([str(cook_bin), str(maps_files[name]), "--props", "--out", str(m_out)])

        if mode == "all":
            for name, extra_bsps in core.CAMPAIGN_MAPS:
                STATE.set_status(f"Converting campaign mission: {name}...")
                STATE.log(f"\n=== Converting campaign mission: {name} ===")
                m_out = packs_dir / name
                m_out.mkdir(parents=True, exist_ok=True)
                run_step([str(cook_bin), str(maps_files[name]), "--all-bsps", "--out", str(m_out)])
                for bsp in extra_bsps:
                    run_step([str(cook_bin), str(maps_files[name]), "--bsp", str(bsp), "--out", str(m_out)])
                run_step([str(cook_bin), str(maps_files[name]), "--props", "--out", str(m_out)])
                run_step([str(cook_bin), str(maps_files[name]), "--scripts", "--out", str(m_out)])

        if not packs_only:
            prebuilt = core.auto_find_eboot()
            if prebuilt is not None:
                STATE.set_status("Adding prebuilt EBOOT.PBP...")
                STATE.log(f"\n=== Extracting/copying prebuilt EBOOT.PBP ({prebuilt.name}) ===")
                dst = core.install_prebuilt_eboot(prebuilt, out_dir)
                STATE.log(f"Copied prebuilt EBOOT.PBP -> {dst}")
            else:
                STATE.set_status("Building PSP game file (EBOOT.PBP)...")
                STATE.log("\n=== Building EBOOT.PBP ===")
                run_step([str(core.ROOT / "tools" / "build-eboot.sh")])
                built = core.ROOT / "target" / "mipsel-sony-psp" / "release" / "EBOOT.PBP"
                if not built.is_file():
                    raise RuntimeError(f"Expected EBOOT.PBP at {built}, but it was not found.")
                out_dir.mkdir(parents=True, exist_ok=True)
                shutil.copy2(built, out_dir / "EBOOT.PBP")
                STATE.log(f"Copied EBOOT.PBP -> {out_dir / 'EBOOT.PBP'}")

        if master_val:
            out_dir.mkdir(parents=True, exist_ok=True)
            (out_dir / "master.txt").write_text(master_val + "\n", encoding="utf-8")
            STATE.log(f"Saved master.txt -> {out_dir / 'master.txt'}")

        if psp_raw:
            psp_root = core.clean_user_path(psp_raw)
            if psp_root.is_dir():
                STATE.set_status("Copying HALO folder to PSP...")
                dst = core.copy_to_psp(out_dir, psp_root)
                STATE.log(f"Copied game to PSP -> {dst}")

        size_mb = core.dir_size_mb(out_dir)
        STATE.finish("ok", f"All done! Ready in {out_dir} ({size_mb:.1f} MB). Copy the HALO folder to PSP/GAME/HALO.")
    except Exception as exc:
        if STATE.cancel_event.is_set():
            STATE.finish("cancelled", "Build cancelled.")
        else:
            STATE.finish("error", str(exc))


HTML_PAGE = r"""<!DOCTYPE html>
<html lang="en">
<head>
  <meta charset="UTF-8" />
  <meta name="viewport" content="width=device-width, initial-scale=1.0" />
  <title>Halo Handheld (PSP) — Easy Setup</title>
  <style>
    :root {
      --bg: #070d16;
      --card: #0e1828;
      --soft: #132136;
      --border: #1e3554;
      --text: #e6eef8;
      --muted: #93abc7;
      --cyan: #4cd2ff;
      --cyan-dim: rgba(76, 210, 255, 0.14);
      --green: #4ade80;
      --green-dim: rgba(74, 222, 128, 0.14);
      --amber: #fbbf24;
      --amber-dim: rgba(251, 191, 36, 0.14);
      --red: #f87171;
      --red-dim: rgba(248, 113, 113, 0.14);
      --mono: ui-monospace, SFMono-Regular, Menlo, Monaco, Consolas, monospace;
      --sans: -apple-system, BlinkMacSystemFont, "Segoe UI", Roboto, Helvetica, Arial, sans-serif;
    }
    * { box-sizing: border-box; }
    body {
      margin: 0;
      font-family: var(--sans);
      color: var(--text);
      background:
        radial-gradient(ellipse 900px 360px at 50% -60px, rgba(76, 210, 255, 0.16), transparent 70%),
        var(--bg);
      padding: 24px 18px 48px;
    }
    .wrap { max-width: 820px; margin: 0 auto; }
    h1 { margin: 0 0 6px; font-size: 26px; letter-spacing: -0.02em; }
    .sub { color: var(--muted); font-size: 14px; margin: 0 0 20px; }
    .eyebrow {
      display: inline-block; font-family: var(--mono); font-size: 11px; letter-spacing: 0.1em;
      text-transform: uppercase; color: var(--cyan); background: var(--cyan-dim);
      border: 1px solid rgba(76, 210, 255, 0.35); border-radius: 999px;
      padding: 3px 10px; margin-bottom: 10px;
    }
    .card {
      background: var(--card); border: 1px solid var(--border); border-radius: 14px;
      padding: 16px 18px; margin-bottom: 14px;
      box-shadow: 0 12px 30px rgba(0,0,0,0.28);
    }
    .card-head {
      display: flex; align-items: center; justify-content: space-between;
      gap: 10px; margin-bottom: 10px;
    }
    .card h2 { margin: 0; font-size: 15px; display: flex; align-items: center; gap: 8px; }
    .step {
      font-family: var(--mono); font-size: 11px; color: var(--cyan);
      background: var(--cyan-dim); border: 1px solid rgba(76,210,255,0.35);
      border-radius: 6px; padding: 2px 7px;
    }
    .tools { display: grid; grid-template-columns: repeat(auto-fit, minmax(210px, 1fr)); gap: 10px; }
    .tool {
      background: var(--soft); border: 1px solid var(--border); border-radius: 10px;
      padding: 10px 12px; font-size: 13px;
    }
    .tool.ok { border-color: rgba(74, 222, 128, 0.45); }
    .tool.bad { border-color: rgba(248, 113, 113, 0.45); }
    .pill {
      display: inline-block; font-family: var(--mono); font-size: 10.5px; font-weight: 700;
      padding: 2px 7px; border-radius: 999px; margin-bottom: 4px;
    }
    .pill-ok { background: var(--green-dim); color: var(--green); }
    .pill-bad { background: var(--red-dim); color: var(--red); }
    .pill-opt { background: var(--amber-dim); color: var(--amber); }
    .row { display: flex; gap: 8px; align-items: center; margin-bottom: 8px; flex-wrap: wrap; }
    .row label.lbl { width: 170px; font-size: 13px; color: var(--muted); }
    input[type="text"] {
      flex: 1; min-width: 220px; background: #070d16; color: var(--text);
      border: 1px solid var(--border); border-radius: 8px; padding: 8px 11px;
      font-family: var(--mono); font-size: 12.5px; outline: none;
    }
    input[type="text"]:focus { border-color: var(--cyan); }
    button {
      background: var(--soft); color: var(--text); border: 1px solid var(--border);
      border-radius: 8px; padding: 8px 13px; font-size: 13px; font-weight: 600;
      cursor: pointer; transition: border-color 0.15s, background 0.15s;
    }
    button:hover:not(:disabled) { border-color: var(--cyan); background: #182a45; }
    button:disabled { opacity: 0.45; cursor: not-allowed; }
    button.primary {
      background: #1496cc; border-color: #4cd2ff; color: #04111d;
      padding: 10px 18px; font-size: 14px; font-weight: 700;
    }
    button.primary:hover:not(:disabled) { background: #4cd2ff; }
    button.danger { border-color: rgba(248,113,113,0.5); color: var(--red); }
    .maps-list { display: flex; flex-wrap: wrap; gap: 7px; margin-top: 8px; }
    .chip {
      font-family: var(--mono); font-size: 11.5px; padding: 4px 9px; border-radius: 7px;
      border: 1px solid var(--border); background: var(--soft);
    }
    .chip.ok { border-color: rgba(74,222,128,0.45); background: var(--green-dim); color: var(--green); }
    .chip.bad { border-color: rgba(248,113,113,0.45); background: var(--red-dim); color: var(--red); }
    .radios { display: flex; flex-wrap: wrap; gap: 14px; margin-bottom: 10px; font-size: 13.5px; }
    .radios label, .chk { display: inline-flex; align-items: center; gap: 6px; cursor: pointer; font-size: 13.5px; }
    .disabled-opt { opacity: 0.45; cursor: not-allowed !important; }
    .status-bar {
      font-size: 13.5px; padding: 10px 12px; border-radius: 9px;
      background: var(--soft); border: 1px solid var(--border); margin: 10px 0;
    }
    .status-bar.ok { border-color: rgba(74,222,128,0.45); background: var(--green-dim); color: #bbf7d0; }
    .status-bar.error { border-color: rgba(248,113,113,0.45); background: var(--red-dim); color: #fecaca; }
    .status-bar.running { border-color: rgba(76,210,255,0.45); background: var(--cyan-dim); color: #dff3ff; }
    pre.log {
      background: #050a11; border: 1px solid var(--border); border-radius: 10px;
      padding: 12px; height: 220px; overflow: auto; font-family: var(--mono);
      font-size: 12px; line-height: 1.45; margin: 0; white-space: pre-wrap; color: #c7d9ee;
    }
    .hint { font-size: 12px; color: var(--muted); }
  </style>
</head>
<body>
  <div class="wrap">
    <div class="eyebrow">Halo Handheld · Local Setup Wizard</div>
    <h1>Build Your Own PSP Game (<code>EBOOT.PBP</code>)</h1>
    <p class="sub">
      Uses <strong>your own legal original Xbox Halo: Combat Evolved (v5)</strong> <code>.map</code> files.
      Nothing copyrighted is downloaded or included. Runs privately on your computer.
    </p>

    <div class="card">
      <div class="card-head">
        <h2><span class="step">1</span> Build Tools Check</h2>
        <button id="recheckBtn">Re-check Tools</button>
      </div>
      <div id="toolsGrid" class="tools"></div>
    </div>

    <div class="card">
      <div class="card-head">
        <h2><span class="step">2</span> Original Xbox Halo CE Folder (extracted ISO or <code>maps/</code>)</h2>
      </div>
      <div class="row">
        <input id="mapsInput" type="text" placeholder="/path/to/extracted-halo  (or its maps/ folder)" />
        <button id="browseMapsBtn">Browse…</button>
        <button id="verifyBtn">Verify Maps</button>
      </div>
      <div id="mapsMsg" class="hint">
        You can pick either the <strong>extracted Xbox game folder</strong> (with a <code>maps/</code> subfolder inside)
        or the <strong><code>maps/</code> folder directly</strong>. Raw <code>.iso</code> / <code>.xiso</code> files must be extracted first.
      </div>
      <div id="mapsList" class="maps-list"></div>
      <details style="margin-top:10px;background:#070d16;border:1px solid var(--border);border-radius:9px;padding:10px 12px;font-size:13px;">
        <summary style="cursor:pointer;color:var(--cyan);font-weight:600;">Only have a single .iso / .xiso file? How to extract your .map files (1 minute)</summary>
        <div style="margin-top:8px;color:var(--muted);line-height:1.55;">
          <p style="margin:0 0 6px;">Download the free tool <strong>extract-xiso</strong>: <span style="color:var(--text);font-family:var(--mono);font-size:12px;">https://github.com/XboxDev/extract-xiso/releases</span></p>
          <p style="margin:0 0 4px;"><strong style="color:var(--text);">Easy drag-and-drop command (macOS / Linux / Windows WSL2):</strong></p>
          <pre style="margin:4px 0 8px;background:#0e1828;border:1px solid var(--border);border-radius:7px;padding:8px;font-family:var(--mono);font-size:12px;color:#dff3ff;overflow-x:auto;">extract-xiso -x "/path/to/your/Halo.iso"</pre>
          <p style="margin:0 0 4px;"><strong style="color:var(--text);">No command line (Windows GUI option):</strong></p>
          <p style="margin:0 0 6px;">Use <strong>Repackinator</strong> or <strong>extract-xiso</strong> — drag your legal Xbox Halo CE <code>.iso</code> onto <code>extract-xiso.exe</code> and it unpacks into a folder automatically.</p>
          <p style="margin:0;">When it finishes, click <strong>Browse…</strong> above and select that unpacked folder (or its <code>maps/</code> subfolder). We'll check all required files automatically!</p>
        </div>
      </details>
    </div>

    <div class="card">
      <div class="card-head">
        <h2><span class="step">3</span> Build Options</h2>
      </div>
      <div class="radios">
        <label><input type="radio" name="mode" value="mp" checked /> Multiplayer only (~30 MB)</label>
        <label class="disabled-opt" title="Locked during closed beta"><input type="radio" name="mode" value="all" disabled /> Campaign + MP (~180 MB) — locked for beta</label>
      </div>
      <div class="row">
        <label class="lbl">Output folder</label>
        <input id="outInput" type="text" />
        <button id="browseOutBtn">Browse…</button>
      </div>
      <label class="chk"><input id="packsOnly" type="checkbox" /> Server packs only (skip building <code>EBOOT.PBP</code>) <span class="hint">— only for hosting a dedicated server</span></label>
    </div>

    <div class="card">
      <div class="row" style="margin-bottom:4px;">
        <button id="buildBtn" class="primary">Build Game (EBOOT.PBP + Packs)</button>
        <button id="cancelBtn" class="danger" disabled>Cancel</button>
        <button id="openOutBtn">Open Output Folder</button>
      </div>
      <div id="statusBar" class="status-bar">Ready. Choose your original Xbox .map folder to begin.</div>
      <pre id="logBox" class="log"></pre>
    </div>
  </div>

  <script>
    const TOKEN = "__TOKEN__";
    let logCursor = 0;

    async function api(path, opts = {}) {
      const headers = Object.assign({ "X-Halo-Token": TOKEN, "Content-Type": "application/json" }, opts.headers || {});
      const res = await fetch(path, Object.assign({}, opts, { headers }));
      return res.json();
    }

    function modeVal() {
      return "mp";
    }

    async function refreshTools() {
      const packsOnly = document.getElementById("packsOnly").checked;
      document.getElementById("buildBtn").textContent = packsOnly ? "Convert Packs Only" : "Build Game (EBOOT.PBP + Packs)";
      const data = await api(`/api/tools?packs_only=${packsOnly ? 1 : 0}`);
      const grid = document.getElementById("toolsGrid");
      grid.innerHTML = "";
      for (const t of data.tools) {
        const div = document.createElement("div");
        const cls = t.ok ? "ok" : (t.required ? "bad" : "");
        const pillCls = t.ok ? "pill-ok" : (t.required ? "pill-bad" : "pill-opt");
        const pillTxt = t.ok ? "OK" : (t.required ? "MISSING" : "OPTIONAL");
        div.className = "tool " + cls;
        div.innerHTML = `<span class="pill ${pillCls}">${pillTxt}</span><div><strong>${t.name}</strong></div>` +
          (t.ok ? "" : `<div class="hint" style="margin-top:4px;word-break:break-word;">${t.fix}</div>`);
        grid.appendChild(div);
      }
    }

    async function verifyMaps() {
      const maps = document.getElementById("mapsInput").value.trim();
      const data = await api("/api/verify-maps", {
        method: "POST",
        body: JSON.stringify({ maps, mode: modeVal() }),
      });
      const msg = document.getElementById("mapsMsg");
      const list = document.getElementById("mapsList");
      list.innerHTML = "";
      if (data.error) {
        msg.textContent = data.error;
        return false;
      }
      msg.textContent = data.ok ? "All required original Xbox (v5) maps verified!" : "Some maps are missing or incompatible (need Xbox v5, not PC v7).";
      for (const item of data.items) {
        const s = document.createElement("span");
        s.className = "chip " + (item.ok ? "ok" : "bad");
        s.textContent = `${item.ok ? "✓" : "✕"} ${item.name} — ${item.message}`;
        list.appendChild(s);
      }
      return data.ok;
    }

    async function browse(targetId, promptText, suffix = "") {
      const data = await api("/api/pick-folder", {
        method: "POST",
        body: JSON.stringify({ prompt: promptText }),
      });
      if (data.path) {
        document.getElementById(targetId).value = data.path.replace(/\/+$/, "") + suffix;
        if (targetId === "mapsInput") verifyMaps();
      } else if (data.unsupported) {
        alert("Folder picker is not available on this OS — please paste the folder path directly.");
      }
    }

    async function poll() {
      try {
        const s = await api(`/api/status?since=${logCursor}`);
        if (s.logs && s.logs.length) {
          const box = document.getElementById("logBox");
          box.textContent += s.logs.join("\n") + "\n";
          box.scrollTop = box.scrollHeight;
          logCursor = s.next;
        }
        const bar = document.getElementById("statusBar");
        bar.textContent = s.status;
        bar.className = "status-bar " + (s.result === "ok" ? "ok" : s.result === "error" ? "error" : s.running ? "running" : "");
        document.getElementById("buildBtn").disabled = s.running;
        document.getElementById("cancelBtn").disabled = !s.running;
      } catch (e) {}
      setTimeout(poll, 400);
    }

    document.getElementById("recheckBtn").onclick = refreshTools;
    document.getElementById("packsOnly").onchange = refreshTools;
    document.getElementById("verifyBtn").onclick = verifyMaps;
    document.getElementById("browseMapsBtn").onclick = () => browse("mapsInput", "Select folder with original Xbox Halo CE .map files");
    document.getElementById("browseOutBtn").onclick = () => browse("outInput", "Select output folder", "/HALO");

    document.getElementById("buildBtn").onclick = async () => {
      logCursor = 0;
      document.getElementById("logBox").textContent = "";
      const payload = {
        maps: document.getElementById("mapsInput").value.trim(),
        mode: modeVal(),
        out: document.getElementById("outInput").value.trim(),
        packs_only: document.getElementById("packsOnly").checked,
      };
      const res = await api("/api/build", { method: "POST", body: JSON.stringify(payload) });
      if (!res.started) {
        const bar = document.getElementById("statusBar");
        bar.className = "status-bar error";
        bar.textContent = res.error || "Could not start build.";
      }
    };

    document.getElementById("cancelBtn").onclick = () => api("/api/cancel", { method: "POST" });
    document.getElementById("openOutBtn").onclick = () => api("/api/open-out", {
      method: "POST",
      body: JSON.stringify({ out: document.getElementById("outInput").value.trim() }),
    });

    (async () => {
      const init = await api("/api/init");
      document.getElementById("outInput").value = init.default_out;
      await refreshTools();
      poll();
    })();
  </script>
</body>
</html>
"""


class Handler(BaseHTTPRequestHandler):
    def log_message(self, format: str, *args) -> None:
        return  # Keep terminal clean.

    def _send_json(self, code: int, obj: dict) -> None:
        raw = json.dumps(obj).encode("utf-8")
        self.send_response(code)
        self.send_header("Content-Type", "application/json; charset=utf-8")
        self.send_header("Content-Length", str(len(raw)))
        self.end_headers()
        self.wfile.write(raw)

    def _authed(self) -> bool:
        return self.headers.get("X-Halo-Token") == TOKEN

    def _read_json(self) -> dict:
        length = int(self.headers.get("Content-Length", "0"))
        if length <= 0:
            return {}
        return json.loads(self.rfile.read(length).decode("utf-8"))

    def do_GET(self) -> None:
        parsed = urlparse(self.path)
        if parsed.path == "/":
            body = HTML_PAGE.replace("__TOKEN__", TOKEN).encode("utf-8")
            self.send_response(HTTPStatus.OK)
            self.send_header("Content-Type", "text/html; charset=utf-8")
            self.send_header("Content-Length", str(len(body)))
            self.end_headers()
            self.wfile.write(body)
            return
        if not self._authed():
            self._send_json(HTTPStatus.FORBIDDEN, {"error": "Unauthorized"})
            return
        qs = parse_qs(parsed.query)
        if parsed.path == "/api/init":
            psps = core.detect_psp_volumes()
            self._send_json(
                HTTPStatus.OK,
                {
                    "default_out": str(core.DEFAULT_OUT),
                    "detected_psp": str(psps[0]) if psps else "",
                },
            )
            return
        if parsed.path == "/api/tools":
            packs_only = qs.get("packs_only", ["0"])[0] == "1"
            self._send_json(HTTPStatus.OK, check_tools_detail(need_eboot=not packs_only))
            return
        if parsed.path == "/api/status":
            since = int(qs.get("since", ["0"])[0])
            self._send_json(HTTPStatus.OK, STATE.snapshot(since))
            return
        self._send_json(HTTPStatus.NOT_FOUND, {"error": "Not found"})

    def do_POST(self) -> None:
        if not self._authed():
            self._send_json(HTTPStatus.FORBIDDEN, {"error": "Unauthorized"})
            return
        parsed = urlparse(self.path)
        if parsed.path == "/api/verify-maps":
            body = self._read_json()
            self._send_json(HTTPStatus.OK, validate_maps(body.get("maps", ""), body.get("mode", "mp")))
            return
        if parsed.path == "/api/pick-folder":
            body = self._read_json()
            sys_name = platform.system()
            supported = sys_name == "Darwin" or (
                sys_name == "Linux" and (shutil.which("zenity") is not None or shutil.which("kdialog") is not None)
            )
            path = pick_folder_native(body.get("prompt", "Select folder")) if supported else ""
            self._send_json(HTTPStatus.OK, {"path": path, "unsupported": not supported})
            return
        if parsed.path == "/api/open-out":
            body = self._read_json()
            out_dir = core.clean_user_path(body.get("out") or str(core.DEFAULT_OUT))
            open_folder_native(out_dir)
            self._send_json(HTTPStatus.OK, {"ok": True})
            return
        if parsed.path == "/api/cancel":
            STATE.cancel_event.set()
            with STATE.lock:
                proc = STATE.active_proc
            if proc is not None:
                try:
                    proc.terminate()
                except OSError:
                    pass
            self._send_json(HTTPStatus.OK, {"ok": True})
            return
        if parsed.path == "/api/build":
            body = self._read_json()
            with STATE.lock:
                if STATE.running:
                    self._send_json(HTTPStatus.CONFLICT, {"started": False, "error": "A build is already running."})
                    return
            packs_only = bool(body.get("packs_only", False))
            tools = check_tools_detail(need_eboot=not packs_only)
            if not tools["ok"]:
                self._send_json(HTTPStatus.BAD_REQUEST, {"started": False, "error": "Missing required build tools (see Step 1)."})
                return
            if not packs_only and platform.system() == "Windows" and not tools.get("prebuilt_eboot"):
                self._send_json(
                    HTTPStatus.BAD_REQUEST,
                    {"started": False, "error": "Building EBOOT.PBP from source requires macOS, Linux, or Windows WSL2. Place a prebuilt EBOOT.PBP in this folder to build on native Windows!"},
                )
                return
            mode = body.get("mode", "mp")
            v = validate_maps(body.get("maps", ""), mode)
            if not v["ok"]:
                self._send_json(HTTPStatus.BAD_REQUEST, {"started": False, "error": v["error"] or "Fix missing/invalid .map files in Step 2."})
                return
            out_dir = core.clean_user_path(body.get("out") or str(core.DEFAULT_OUT))
            STATE.reset_for_run(str(out_dir))
            t = threading.Thread(
                target=build_worker,
                args=(
                    Path(v["resolved"]),
                    mode,
                    out_dir,
                    packs_only,
                    (body.get("master") or "").strip(),
                    (body.get("psp") or "").strip(),
                ),
                daemon=True,
            )
            t.start()
            self._send_json(HTTPStatus.OK, {"started": True})
            return
        self._send_json(HTTPStatus.NOT_FOUND, {"error": "Not found"})


def main() -> int:
    server = ThreadingHTTPServer(("127.0.0.1", 0), Handler)
    port = server.server_address[1]
    url = f"http://127.0.0.1:{port}/"
    print(f"Halo Handheld Setup GUI running at {url}")
    print("Press Ctrl+C in this window to stop the setup server when you're finished.")
    if "--no-open" not in sys.argv:
        threading.Timer(0.25, lambda: webbrowser.open(url)).start()
    try:
        server.serve_forever()
    except KeyboardInterrupt:
        print("\nSetup GUI stopped.")
    finally:
        server.server_close()
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
