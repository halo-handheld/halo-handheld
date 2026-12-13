#!/usr/bin/env python3
"""Read the last launch attempt without writing to the Memory Stick."""
import argparse
from pathlib import Path

STAGES = {
    "READY": "Menu initialized. No difficulty selection logged.",
    "DIFFICULTY": "Entered difficulty selection. Check the first menu frame.",
    "CONFIRM": "Difficulty accepted. Loading frame presentation is unconfirmed.",
    "LOADING_VISIBLE": "Loading frame presented. Blocking load has not logged its start.",
    "LOAD_START": "Load started. Check the previous draw and background reader.",
    "MENU_RETIRED": "Level read or validation in progress.",
    "BSP": "Initial level accepted. Check shared pack loading.",
    "GROUPS": "Scenario tables read. Audio handoff is next.",
    "SHARED": "Audio handoff started. Check the reader and sound bank.",
    "AUDIO_RETURN": "Audio returned. Check prop loading.",
    "PROPS": "Props read. Check script loading.",
    "SCRIPTS": "Scripts read. Check initialization and spawn.",
    "SPAWN": "World initialized. Check graphics setup.",
    "LOAD_DONE": "Level initialized. First display list unconfirmed.",
    "GU": "Draw started. No matching submission yet.",
    "SUBMITTED": "Display list submitted. Graphics wait has not logged a return.",
    "SYNC_RETURN": "Graphics wait returned. Buffer presentation unconfirmed.",
    "SWAPPED": "A buffer was presented.",
    "BSP_REQUEST": "Waiting for a streamed level section.",
    "BSP_READY": "Section read completed. Check texture upload and scene setup.",
}


def inspect_trace(text):
    """Only count matching, ordered draw events after LOAD_DONE in the latest attempt."""
    result = {"stage": "NO_TRACE", "detail": "No complete trace record.", "presented": []}
    pending = {}
    loaded = False
    for line in text.splitlines(keepends=True):
        if not line.endswith("\n"):
            # A power loss may truncate the last Memory Stick write.
            result["partial_record"] = True
            break
        parts = line.split()
        if len(parts) < 2 or not parts[0].isdigit():
            continue
        stage = parts[1]
        fields = dict(token.split("=", 1) for token in parts[2:] if "=" in token)
        if "BOOT_START" in parts:
            stage = "BOOT_START"
        if stage in ("BOOT_START", "DIFFICULTY", "CONFIRM", "LOAD_START"):
            preserve = stage == "LOAD_START" and result["stage"] in ("CONFIRM", "LOADING_VISIBLE")
            if not preserve:
                result = {"presented": []}
            pending.clear()
            loaded = False
        if result.get("failed"):
            continue  # menu redraws after an error do not prove mission presentation
        if stage == "BOOT_START":
            result.update(stage=stage, detail="Boot started. Menu readiness unconfirmed.")
            continue
        if stage in ("BSP_FAILED", "LOAD_FAILED"):
            result.update(stage=stage, failed=True, detail=" ".join(parts[2:]))
            continue
        if stage not in STAGES:
            continue
        result.update(stage=stage, detail=STAGES[stage])
        if "mid" in fields:
            result["mission"] = fields["mid"]
        if stage == "CONFIRM":
            result["difficulty"] = fields.get("difficulty")
        if stage == "LOADING_VISIBLE":
            result["loading_visible"] = True
        if stage == "GROUPS":
            result["groups"] = (fields.get("tagged"), fields.get("total"))
        if stage == "BSP_REQUEST":
            result["pending_bsp"] = fields.get("bsp")
        if stage == "BSP_READY" and fields.get("bsp") == result.get("pending_bsp"):
            result.pop("pending_bsp", None)
        if stage == "LOAD_DONE":
            loaded = True
        frame = fields.get("frame", "")
        if not loaded:
            if stage == "SWAPPED":
                result["detail"] = "Menu frame presented. No mission initialization logged."
            continue
        if not frame.isdigit():
            continue
        if stage == "GU":
            pending[frame] = stage
        elif stage == "SUBMITTED" and pending.get(frame) == "GU":
            pending[frame] = stage
        elif stage == "SYNC_RETURN" and pending.get(frame) == "SUBMITTED" and fields.get("state") == "0":
            pending[frame] = stage
        elif stage == "SWAPPED" and pending.pop(frame, None) == "SYNC_RETURN":
            if frame not in result["presented"]:
                result["presented"].append(frame)
    return result


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("trace", type=Path, nargs="+", help="perf/boot_trace.txt from the PSP")
    args = parser.parse_args()
    for path in args.trace:
        try:
            result = inspect_trace(path.read_text(errors="replace"))
        except OSError as problem:
            parser.error(str(problem))
        print(path)
        print(f"  Mission ID {result.get('mission', '?')}   Difficulty ID {result.get('difficulty', '?')}")
        print(f"  {result['stage']}   {result['detail']}")
        frames = ", ".join(result["presented"]) or "none confirmed"
        print(f"  Confirmed mission frames   {frames}")
        if result.get("partial_record"):
            print("  The last record is incomplete.")
        if result.get("pending_bsp"):
            print(f"  Section {result['pending_bsp']} has no matching ready record.")
        if "groups" in result and result["groups"][0] != result["groups"][1]:
            print("  Legacy squad metadata detected. Check the shared pack version.")


if __name__ == "__main__":
    main()
