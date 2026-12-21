#!/usr/bin/env python3
"""Beginner-friendly GUI setup tool for Halo Handheld (PSP).

Uses Python's built-in tkinter (no extra pip packages required) and reuses
the validation and packaging helpers from tools/setup_game.py.

Converts YOUR OWN legal original Xbox Halo: Combat Evolved (.map files, version 5)
into PSP-ready game packs and builds EBOOT.PBP into a ready-to-copy HALO folder.
"""

from __future__ import annotations

import os
import platform
import queue
import shutil
import subprocess
import sys
import threading
from pathlib import Path

# Allow importing sibling setup_game.py regardless of current working directory.
THIS_DIR = Path(__file__).resolve().parent
if str(THIS_DIR) not in sys.path:
    sys.path.insert(0, str(THIS_DIR))

import setup_game as core  # noqa: E402

try:
    import tkinter as tk
    from tkinter import filedialog, messagebox, scrolledtext, ttk
except ImportError as exc:
    sys.stderr.write(
        "Tkinter (Python GUI library) is not installed on this system.\n"
        f"Details: {exc}\n\n"
        "To install it on Ubuntu/Debian/WSL2:\n"
        "  sudo apt install -y python3-tk\n\n"
        "Or just use the terminal version instead:\n"
        "  ./setup.sh\n"
    )
    raise SystemExit(1)


class SetupApp:
    def __init__(self, root: tk.Tk) -> None:
        self.root = root
        self.root.title("Halo Handheld (PSP) — Easy Setup")
        self.root.geometry("760x720")
        self.root.minsize(680, 620)

        self.log_queue: queue.Queue[tuple[str, str]] = queue.Queue()
        self.worker: threading.Thread | None = None
        self.active_proc: subprocess.Popen[str] | None = None
        self.cancel_event = threading.Event()
        self.verified_maps: dict[str, Path] = {}

        self.mode_var = tk.StringVar(value="mp")
        self.maps_var = tk.StringVar(value="")
        self.out_var = tk.StringVar(value=str(core.DEFAULT_OUT))
        self.master_var = tk.StringVar(value="")
        self.packs_only_var = tk.BooleanVar(value=False)
        self.psp_var = tk.StringVar(value="")
        self.status_var = tk.StringVar(value="Ready. Pick your Xbox .map folder to begin.")

        detected_psps = core.detect_psp_volumes()
        if detected_psps:
            self.psp_var.set(str(detected_psps[0]))

        self._build_ui()
        self.refresh_tools()
        self._poll_queue()

    def _build_ui(self) -> None:
        pad = {"padx": 12, "pady": 6}

        # Header
        header = ttk.Frame(self.root, padding=(14, 12, 14, 4))
        header.pack(fill="x")
        ttk.Label(
            header,
            text="Halo Handheld (PSP) — Easy Setup",
            font=("Helvetica", 18, "bold"),
        ).pack(anchor="w")
        ttk.Label(
            header,
            text=(
                "Uses YOUR OWN legal original Xbox Halo: Combat Evolved (.map files, version 5). "
                "Nothing copyrighted is downloaded or included."
            ),
            wraplength=710,
            justify="left",
        ).pack(anchor="w", pady=(2, 0))

        # Step 1: Build Tools Status
        tools_frame = ttk.LabelFrame(self.root, text="1. Build Tools Check", padding=10)
        tools_frame.pack(fill="x", **pad)
        self.tools_status_label = ttk.Label(tools_frame, text="Checking tools...", justify="left")
        self.tools_status_label.pack(side="left", fill="x", expand=True)
        btn_box = ttk.Frame(tools_frame)
        btn_box.pack(side="right")
        self.recheck_btn = ttk.Button(btn_box, text="Re-check Tools", command=self.refresh_tools)
        self.recheck_btn.pack(side="left", padx=(0, 6))
        self.help_btn = ttk.Button(btn_box, text="Install Help", command=self.show_install_help)
        self.help_btn.pack(side="left")

        # Step 2: Maps Folder
        maps_frame = ttk.LabelFrame(
            self.root,
            text="2. Original Xbox Halo CE .map Folder (ui, beavercreek, bloodgulch, hangemhigh)",
            padding=10,
        )
        maps_frame.pack(fill="x", **pad)
        row = ttk.Frame(maps_frame)
        row.pack(fill="x")
        ttk.Entry(row, textvariable=self.maps_var).pack(side="left", fill="x", expand=True, padx=(0, 6))
        ttk.Button(row, text="Browse...", command=self.browse_maps).pack(side="left", padx=(0, 6))
        ttk.Button(row, text="Verify Maps", command=self.verify_maps).pack(side="left")
        self.maps_status_label = ttk.Label(
            maps_frame,
            text="Select the folder containing your extracted Xbox .map files.",
            wraplength=700,
            justify="left",
        )
        self.maps_status_label.pack(anchor="w", pady=(6, 0))

        # Step 3: Options
        opts_frame = ttk.LabelFrame(self.root, text="3. Build Options", padding=10)
        opts_frame.pack(fill="x", **pad)

        mode_row = ttk.Frame(opts_frame)
        mode_row.pack(fill="x", pady=(0, 6))
        ttk.Radiobutton(
            mode_row,
            text="Multiplayer only (~30 MB, recommended for beta)",
            variable=self.mode_var,
            value="mp",
            command=self._on_mode_change,
        ).pack(side="left", padx=(0, 16))
        ttk.Radiobutton(
            mode_row,
            text="Campaign + MP (~180 MB)",
            variable=self.mode_var,
            value="all",
            command=self._on_mode_change,
        ).pack(side="left")

        # Output dir
        out_row = ttk.Frame(opts_frame)
        out_row.pack(fill="x", pady=3)
        ttk.Label(out_row, text="Output folder:", width=18).pack(side="left")
        ttk.Entry(out_row, textvariable=self.out_var).pack(side="left", fill="x", expand=True, padx=(0, 6))
        ttk.Button(out_row, text="Browse...", command=self.browse_out).pack(side="left")

        # Optional master.txt
        master_row = ttk.Frame(opts_frame)
        master_row.pack(fill="x", pady=3)
        ttk.Label(master_row, text="Server list (optional):", width=18).pack(side="left")
        ttk.Entry(master_row, textvariable=self.master_var).pack(side="left", fill="x", expand=True, padx=(0, 6))
        ttk.Label(master_row, text="e.g. HOST:27450").pack(side="left")

        # Optional PSP copy
        psp_row = ttk.Frame(opts_frame)
        psp_row.pack(fill="x", pady=3)
        ttk.Label(psp_row, text="Copy to PSP (optional):", width=18).pack(side="left")
        ttk.Entry(psp_row, textvariable=self.psp_var).pack(side="left", fill="x", expand=True, padx=(0, 6))
        ttk.Button(psp_row, text="Browse...", command=self.browse_psp).pack(side="left")

        ttk.Checkbutton(
            opts_frame,
            text="Server packs only (skip building EBOOT.PBP)",
            variable=self.packs_only_var,
            command=self.refresh_tools,
        ).pack(anchor="w", pady=(6, 0))

        # Action Buttons
        action_frame = ttk.Frame(self.root, padding=(12, 4))
        action_frame.pack(fill="x")
        self.build_btn = ttk.Button(
            action_frame,
            text="Build Game (EBOOT.PBP + Packs)",
            command=self.start_build,
        )
        self.build_btn.pack(side="left", padx=(0, 8))
        self.cancel_btn = ttk.Button(
            action_frame,
            text="Cancel",
            command=self.cancel_build,
            state="disabled",
        )
        self.cancel_btn.pack(side="left", padx=(0, 8))
        self.open_btn = ttk.Button(
            action_frame,
            text="Open Output Folder",
            command=self.open_output_folder,
        )
        self.open_btn.pack(side="left")

        # Progress bar + status
        prog_frame = ttk.Frame(self.root, padding=(12, 2))
        prog_frame.pack(fill="x")
        self.progress = ttk.Progressbar(prog_frame, mode="indeterminate")
        self.progress.pack(fill="x")
        ttk.Label(prog_frame, textvariable=self.status_var).pack(anchor="w", pady=(4, 0))

        # Live Log
        log_frame = ttk.LabelFrame(self.root, text="Build Log", padding=8)
        log_frame.pack(fill="both", expand=True, **pad)
        self.log_text = scrolledtext.ScrolledText(log_frame, height=12, state="disabled", wrap="word")
        self.log_text.pack(fill="both", expand=True)

    def _on_mode_change(self) -> None:
        if self.packs_only_var.get():
            self.build_btn.configure(text="Convert Packs Only")
        else:
            self.build_btn.configure(text="Build Game (EBOOT.PBP + Packs)")
        if self.maps_var.get().strip():
            self.verify_maps(silent=True)

    def refresh_tools(self) -> list[str]:
        need_eboot = not self.packs_only_var.get()
        missing = core.check_tools(need_eboot=need_eboot)
        self._on_mode_change()
        if not missing:
            self.tools_status_label.configure(
                text="OK — All required build tools found (Rust, cargo-psp, PSPDEV)."
                if need_eboot
                else "OK — Rust compiler found (ready for server packs)."
            )
        else:
            names = [m.splitlines()[0] for m in missing]
            self.tools_status_label.configure(
                text="Missing: " + ", ".join(names) + "  (click 'Install Help' for steps)"
            )
        return missing

    def show_install_help(self) -> None:
        missing = core.check_tools(need_eboot=not self.packs_only_var.get())
        if missing:
            msg = "Please install these free tools first:\n\n" + "\n\n".join(missing)
        else:
            msg = "All required build tools are already installed!"
        msg += "\n\nFull beginner guide: docs/HOW_TO_BUILD.md"
        messagebox.showinfo("Build Tool Setup Help", msg)

    def browse_maps(self) -> None:
        chosen = filedialog.askdirectory(title="Select Folder Containing Xbox Halo CE .map Files")
        if chosen:
            self.maps_var.set(chosen)
            self.verify_maps()

    def browse_out(self) -> None:
        chosen = filedialog.askdirectory(title="Select Output Folder for HALO/")
        if chosen:
            self.out_var.set(str(Path(chosen) / "HALO"))

    def browse_psp(self) -> None:
        chosen = filedialog.askdirectory(title="Select PSP Memory Stick Root Folder")
        if chosen:
            self.psp_var.set(chosen)

    def verify_maps(self, silent: bool = False) -> bool:
        raw = self.maps_var.get().strip()
        if not raw:
            self.maps_status_label.configure(text="Please choose your Xbox .map folder first.")
            return False
        maps_dir = core.clean_user_path(raw)
        if not maps_dir.is_dir():
            self.maps_status_label.configure(text=f"Folder does not exist: {maps_dir}")
            return False

        required = core.REQUIRED_MAPS_ALL if self.mode_var.get() == "all" else core.REQUIRED_MAPS_MP
        found_map: dict[str, Path] = {}
        problems: list[str] = []
        for name in required:
            p = core.find_map_file(maps_dir, name)
            if p is None:
                problems.append(f"Missing {name}.map")
                continue
            ok, reason = core.check_map_header(p)
            if not ok:
                problems.append(f"{p.name}: {reason}")
                continue
            found_map[name] = p

        self.verified_maps = found_map
        if problems:
            self.maps_status_label.configure(text="Issues found:\n  - " + "\n  - ".join(problems))
            if not silent:
                messagebox.showwarning(
                    "Map Check Found Issues",
                    "Some required Xbox Halo CE (version 5) maps are missing or invalid:\n\n- "
                    + "\n- ".join(problems)
                    + "\n\nMake sure you are using original Xbox (v5) maps, not PC (v7).",
                )
            return False

        self.maps_status_label.configure(
            text=f"OK — All {len(required)} required original Xbox (v5) maps verified!"
        )
        return True

    def _append_log(self, text: str) -> None:
        self.log_text.configure(state="normal")
        self.log_text.insert("end", text + "\n")
        self.log_text.see("end")
        self.log_text.configure(state="disabled")

    def _log(self, text: str) -> None:
        self.log_queue.put(("log", text))

    def _set_status(self, text: str) -> None:
        self.log_queue.put(("status", text))

    def _poll_queue(self) -> None:
        try:
            while True:
                kind, payload = self.log_queue.get_nowait()
                if kind == "log":
                    self._append_log(payload)
                elif kind == "status":
                    self.status_var.set(payload)
                elif kind == "done":
                    self._on_build_finished(ok=True, message=payload)
                elif kind == "error":
                    self._on_build_finished(ok=False, message=payload)
        except queue.Empty:
            pass
        self.root.after(80, self._poll_queue)

    def _run_step(self, cmd: list[str], cwd: Path | None = None) -> None:
        if self.cancel_event.is_set():
            raise RuntimeError("Cancelled by user.")
        self._log("  > " + " ".join(cmd))
        proc = subprocess.Popen(
            cmd,
            cwd=str(cwd or core.ROOT),
            stdout=subprocess.PIPE,
            stderr=subprocess.STDOUT,
            text=True,
            bufsize=1,
        )
        self.active_proc = proc
        assert proc.stdout is not None
        for line in proc.stdout:
            self._log(line.rstrip())
            if self.cancel_event.is_set():
                proc.terminate()
                break
        rc = proc.wait()
        self.active_proc = None
        if self.cancel_event.is_set():
            raise RuntimeError("Cancelled by user.")
        if rc != 0:
            raise RuntimeError(f"Command failed (exit code {rc}): {' '.join(cmd)}")

    def start_build(self) -> None:
        if self.worker is not None and self.worker.is_alive():
            return
        missing = self.refresh_tools()
        if missing:
            self.show_install_help()
            return
        if not self.verify_maps():
            return

        need_eboot = not self.packs_only_var.get()
        if need_eboot and platform.system() == "Windows":
            messagebox.showerror(
                "Windows WSL2 Required for EBOOT.PBP",
                "Building EBOOT.PBP requires macOS, Linux, or Windows WSL2 (Ubuntu).\n\n"
                "Open Ubuntu (WSL2) and run ./setup-gui.sh (or ./setup.sh) inside WSL2.\n"
                "You can still tick 'Server packs only' to cook packs on native Windows.",
            )
            return

        self.cancel_event.clear()
        self.build_btn.configure(state="disabled")
        self.recheck_btn.configure(state="disabled")
        self.cancel_btn.configure(state="normal")
        self.progress.start(12)
        self.log_text.configure(state="normal")
        self.log_text.delete("1.0", "end")
        self.log_text.configure(state="disabled")

        maps_files = dict(self.verified_maps)
        mode = self.mode_var.get()
        out_dir = core.clean_user_path(self.out_var.get() or str(core.DEFAULT_OUT))
        master_val = self.master_var.get().strip()
        psp_raw = self.psp_var.get().strip()

        def worker() -> None:
            try:
                core.ensure_path_env()
                self._set_status("Building asset converter (halo-cook)...")
                self._log("=== Building halo-cook (first run takes a few minutes) ===")
                self._run_step(["cargo", "build", "--release", "-p", "halo-cook"])
                cook_bin = core.ROOT / "target" / "release" / "halo-cook"
                if platform.system() == "Windows":
                    cook_bin = cook_bin.with_suffix(".exe")

                packs_dir = out_dir / "packs"
                ui_out = packs_dir / "ui"
                ui_out.mkdir(parents=True, exist_ok=True)

                self._set_status("Converting menu UI pack...")
                self._log("\n=== Converting menu UI pack (ui) ===")
                self._run_step([str(cook_bin), str(maps_files["ui"]), "--out", str(ui_out)])

                self._set_status("Converting HUD pack...")
                self._log("\n=== Converting HUD pack (hud.hpak) ===")
                self._run_step([str(cook_bin), str(maps_files["bloodgulch"]), "--hud", "--out", str(ui_out)])

                self._set_status("Converting first-person weapons pack (all 7 weapons)...")
                self._log("\n=== Converting FP weapons pack (fp_weapons.hpak) ===")
                self._run_step([str(cook_bin), str(maps_files["bloodgulch"]), "--fp", "--out", str(ui_out)])

                for name in core.MP_MAPS:
                    self._set_status(f"Converting multiplayer map: {name}...")
                    self._log(f"\n=== Converting MP map: {name} ===")
                    m_out = packs_dir / name
                    m_out.mkdir(parents=True, exist_ok=True)
                    self._run_step([str(cook_bin), str(maps_files[name]), "--out", str(m_out)])
                    self._run_step([str(cook_bin), str(maps_files[name]), "--props", "--out", str(m_out)])

                if mode == "all":
                    for name, extra_bsps in core.CAMPAIGN_MAPS:
                        self._set_status(f"Converting campaign mission: {name}...")
                        self._log(f"\n=== Converting campaign mission: {name} ===")
                        m_out = packs_dir / name
                        m_out.mkdir(parents=True, exist_ok=True)
                        self._run_step([str(cook_bin), str(maps_files[name]), "--all-bsps", "--out", str(m_out)])
                        for bsp in extra_bsps:
                            self._run_step([str(cook_bin), str(maps_files[name]), "--bsp", str(bsp), "--out", str(m_out)])
                        self._run_step([str(cook_bin), str(maps_files[name]), "--props", "--out", str(m_out)])
                        self._run_step([str(cook_bin), str(maps_files[name]), "--scripts", "--out", str(m_out)])

                if need_eboot:
                    self._set_status("Building PSP game file (EBOOT.PBP)...")
                    self._log("\n=== Building EBOOT.PBP ===")
                    self._run_step([str(core.ROOT / "tools" / "build-eboot.sh")])
                    built = core.ROOT / "target" / "mipsel-sony-psp" / "release" / "EBOOT.PBP"
                    if not built.is_file():
                        raise RuntimeError(f"Expected EBOOT.PBP at {built}, but it was not found.")
                    out_dir.mkdir(parents=True, exist_ok=True)
                    shutil.copy2(built, out_dir / "EBOOT.PBP")
                    self._log(f"Copied EBOOT.PBP -> {out_dir / 'EBOOT.PBP'}")

                if master_val:
                    out_dir.mkdir(parents=True, exist_ok=True)
                    (out_dir / "master.txt").write_text(master_val + "\n", encoding="utf-8")
                    self._log(f"Saved master.txt -> {out_dir / 'master.txt'}")

                if psp_raw:
                    psp_root = core.clean_user_path(psp_raw)
                    if psp_root.is_dir():
                        self._set_status("Copying HALO folder to PSP...")
                        dst = core.copy_to_psp(out_dir, psp_root)
                        self._log(f"Copied game to PSP -> {dst}")

                size_mb = core.dir_size_mb(out_dir)
                self.log_queue.put(("done", f"Done! Ready in {out_dir} ({size_mb:.1f} MB)."))
            except Exception as exc:
                self.log_queue.put(("error", str(exc)))

        self.worker = threading.Thread(target=worker, daemon=True)
        self.worker.start()

    def cancel_build(self) -> None:
        self.cancel_event.set()
        proc = self.active_proc
        if proc is not None:
            try:
                proc.terminate()
            except OSError:
                pass
        self._set_status("Cancelling...")

    def _on_build_finished(self, ok: bool, message: str) -> None:
        self.progress.stop()
        self.build_btn.configure(state="normal")
        self.recheck_btn.configure(state="normal")
        self.cancel_btn.configure(state="disabled")
        self.status_var.set(message)
        self._append_log("\n" + ("SUCCESS: " if ok else "ERROR: ") + message)
        if ok:
            messagebox.showinfo(
                "Setup Complete!",
                f"{message}\n\n"
                "Copy the 'HALO' folder to PSP/GAME/HALO on your PSP (or PPSSPP) and launch Halo Handheld!",
            )
        elif not self.cancel_event.is_set():
            messagebox.showerror("Build Failed", message)

    def open_output_folder(self) -> None:
        out_dir = core.clean_user_path(self.out_var.get() or str(core.DEFAULT_OUT))
        out_dir.mkdir(parents=True, exist_ok=True)
        sys_name = platform.system()
        if sys_name == "Darwin":
            subprocess.Popen(["open", str(out_dir)])
        elif sys_name == "Windows":
            subprocess.Popen(["explorer", str(out_dir)])
        else:
            subprocess.Popen(["xdg-open", str(out_dir)])


def main() -> int:
    root = tk.Tk()
    SetupApp(root)
    root.mainloop()
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
