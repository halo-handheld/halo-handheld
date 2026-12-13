#!/usr/bin/env python3
"""Index retail scenario metadata and flag missing VM references for human review.

Usage: python3 tools/mission_audit.py --maps /path/to/maps --out harness_out/coverage
Optional --a30-csv points to the harness debug_metrics.csv for a bridge route.
"""
import argparse
import collections
import csv
import json
import os
from pathlib import Path
import re
import subprocess
import sys

ROOT = Path(__file__).resolve().parents[1]
HEADERS = {
    "SCRIPT": "script type builtin_sites",
    "CALL": "script operation sites mapped review",
    "SQUAD": "encounter squad palette actor_kind team normal_count starts",
    "ENCOUNTER": "index name bsp squads normal_count firing_positions",
    "TRIGGER": "name origin forward up extents",
    "COMMAND": "name atoms points",
    "REC": "name ticks keys",
}


def bridge_crossing(rows, path):
    # The retail a30 bridge is axis aligned. Mirror hs_volume_contains Z tolerance.
    name, *vectors = next(row for row in rows if row[0] == "lz_bridge")
    origin, forward, up, size = map(json.loads, vectors)
    if forward != [1, 0, 0] or up != [0, 0, 1]:
        raise ValueError("Bridge orientation changed, review oriented bounds")
    inside = []
    with path.open(newline="") as f:
        for row in csv.DictReader(f):
            local = [float(row[k]) - x for k, x in zip(("px", "py", "pz"), origin)]
            if (0 <= local[0] <= size[0] and 0 <= local[1] <= size[1]
                    and -0.35 <= local[2] <= size[2] + 0.35):
                inside.append(int(row["frame"]))
    return f"{name} samples={len(inside)} first={inside[:1]} last={inside[-1:]}"


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--maps", required=True, type=Path)
    parser.add_argument("--out", type=Path, default=ROOT / "harness_out/coverage")
    parser.add_argument("--a30-csv", type=Path)
    args = parser.parse_args()
    dev = [sys.executable, "tools/dev.py"]
    temp = subprocess.check_output(dev + ["temp"], cwd=ROOT, text=True)
    print(temp.strip())
    avg = re.search(r"soc_avg=([0-9.]+)", temp)
    if avg and float(avg[1]) >= 56:
        sys.exit("Wait for soc_avg below 56 C before running this scan")
    result = subprocess.run(
        dev + ["test", "mission_audit", "--nocapture"], cwd=ROOT, check=True,
        env=dict(os.environ, HALO_AUDIT_MAPS=str(args.maps.resolve())),
        stdout=subprocess.PIPE, text=True,
    )
    # Conservative lexical cross-check. A symbol's presence cannot prove semantics.
    mapping = (ROOT / "crates/pack-format/src/script_pack.rs").read_text()
    source = (ROOT / "crates/halo-sim/src/hs_vm.rs").read_text()
    names = dict(re.findall(r'"([^"\n]+)"\s*=>\s*([A-Z_0-9]+),', mapping))
    references = set(re.findall(r'hs_op::([A-Z_0-9]+)', source))
    for mission in ("a10", "a30"):
        tables = collections.defaultdict(list)
        summary = []
        totals = collections.Counter()
        for line in result.stdout.splitlines():
            kind, *fields = line.split("\t")
            if fields[:1] != [mission]:
                continue
            if kind in ("MAP", "TABLES", "AI_REF"):
                summary.append(line)
            if kind not in HEADERS:
                continue
            row = fields[1:]
            if kind == "CALL":
                _, op, sites, mapped = row
                if mapped == "false":
                    status = "unknown"
                elif op not in names:
                    status = "check_alias"
                elif names[op] not in references:
                    status = "no_vm_symbol"
                else:
                    status = "review_semantics"
                totals[status] += int(sites)
                row.append(status)
            tables[kind].append(row)
        if not tables["CALL"] or not tables["ENCOUNTER"]:
            sys.exit(f"Missing inventory for {mission}")
        if mission == "a30" and args.a30_csv:
            summary.append(bridge_crossing(tables["TRIGGER"], args.a30_csv))
        summary.append(str(dict(totals)))
        dest = args.out / mission
        dest.mkdir(parents=True, exist_ok=True)
        for kind, rows in tables.items():
            with (dest / f"{kind.lower()}.tsv").open("w", newline="") as f:
                writer = csv.writer(f, delimiter="\t", lineterminator="\n")
                writer.writerow(HEADERS[kind].split())
                writer.writerows(rows)
        print(*summary, sep="\n")
        (dest / "summary.txt").write_text("\n".join(summary) + "\n")
    subprocess.run(dev + ["temp"], cwd=ROOT, check=True)


if __name__ == "__main__":
    main()
