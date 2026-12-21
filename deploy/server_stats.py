#!/usr/bin/env python3
"""Summarize player joins, peak concurrency, and matches across Halo Handheld servers.

Reads host details from deploy/ansible/inventory.ini (gitignored) and queries
timestamped Docker logs from every halo-* lobby container via SSH.

Examples:
  python3 deploy/server_stats.py                 # Last 24 hours (with 12h buckets)
  python3 deploy/server_stats.py --since 12h     # Last 12 hours
  python3 deploy/server_stats.py --since 7d      # Last 7 days
  python3 deploy/server_stats.py --discord-webhook "$HALO_STATS_WEBHOOK"
"""
from __future__ import annotations

import argparse
import collections
import datetime as dt
import json
import os
import re
import shlex
import subprocess
import sys
import urllib.request
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
DEFAULT_INVENTORY = ROOT / "deploy" / "ansible" / "inventory.ini"

RE_STATS_JOIN = re.compile(
    r'\[STATS\]\s+join\s+seat=(\d+)\s+active=(\d+)/(\d+)\s+client=([0-9a-f]+)\s+name="([^"]*)"'
)
RE_STATS_LEAVE = re.compile(
    r'\[STATS\]\s+leave\s+seat=(\d+)\s+active=(\d+)/(\d+)\s+client=([0-9a-f]+)\s+name="([^"]*)"'
)
RE_STATS_MATCH_START = re.compile(
    r"\[STATS\]\s+match_start\s+map=(\S+)\s+mode=(\S+)\s+players=(\d+)"
)
RE_STATS_MATCH_END = re.compile(
    r'\[STATS\]\s+match_end\s+map=(\S+)\s+mode=(\S+)\s+players=(\d+)\s+duration_s=(\d+)\s+winner="([^"]*)"'
)
# Legacy fallback patterns for logs emitted prior to [STATS] lines
RE_LEGACY_SEAT = re.compile(r"Reserved seat (\d+)/(\d+)")
RE_LEGACY_LOADING = re.compile(r"Loading (\S+) for (\d+) players")
RE_LEGACY_FINAL = re.compile(r"Final score \[")


def parse_inventory(path: Path) -> list[dict[str, str]]:
    if not path.is_file():
        raise FileNotFoundError(
            f"Inventory not found at {path}. Copy inventory.ini.example or pass --inventory."
        )
    hosts: list[dict[str, str]] = []
    group_vars: dict[str, str] = {}
    in_vars = False
    for raw in path.read_text(encoding="utf-8").splitlines():
        line = raw.split("#", 1)[0].strip()
        if not line:
            continue
        if line.startswith("[") and line.endswith("]"):
            in_vars = ":vars" in line
            continue
        if in_vars:
            if "=" in line:
                k, v = line.split("=", 1)
                group_vars[k.strip()] = v.strip()
            continue
        tokens = shlex.split(line)
        if not tokens:
            continue
        entry: dict[str, str] = {"alias": tokens[0]}
        for tok in tokens[1:]:
            if "=" in tok:
                k, v = tok.split("=", 1)
                entry[k] = v
        if "ansible_host" in entry:
            hosts.append(entry)
    for h in hosts:
        for k, v in group_vars.items():
            h.setdefault(k, v)
    return hosts


def parse_since_seconds(spec: str) -> int:
    m = re.fullmatch(r"(\d+)([smhdw])", spec.strip().lower())
    if not m:
        raise ValueError(f"Invalid --since duration {spec!r} (examples: 12h, 24h, 7d)")
    n, unit = int(m.group(1)), m.group(2)
    mult = {"s": 1, "m": 60, "h": 3600, "d": 86400, "w": 604800}[unit]
    return n * mult


def ssh_run(host: dict[str, str], remote_cmd: str) -> str:
    user = host.get("ansible_user", "halo")
    ip = host["ansible_host"]
    key = host.get("ansible_ssh_private_key_file")
    cmd = [
        "ssh",
        "-o",
        "BatchMode=yes",
        "-o",
        "ConnectTimeout=8",
        "-o",
        "StrictHostKeyChecking=accept-new",
    ]
    if key:
        cmd += ["-i", os.path.expanduser(key)]
    cmd += [f"{user}@{ip}", remote_cmd]
    res = subprocess.run(cmd, capture_output=True, text=True, check=False)
    if res.returncode != 0:
        raise RuntimeError(f"SSH to {host['alias']} failed: {res.stderr.strip() or res.stdout.strip()}")
    return res.stdout


def fetch_host_logs(host: dict[str, str], since: str) -> dict[str, list[str]]:
    # List running halo-* lobby containers (excluding halo-directory) and fetch their timestamped logs.
    names_raw = ssh_run(
        host,
        "docker ps --format '{{.Names}}' | grep '^halo-' | grep -v '^halo-directory$' | sort || true",
    )
    containers = [c.strip() for c in names_raw.splitlines() if c.strip()]
    out: dict[str, list[str]] = {}
    for name in containers:
        safe = shlex.quote(name)
        safe_since = shlex.quote(since)
        raw = ssh_run(host, f"docker logs --timestamps --since {safe_since} {safe} 2>&1 || true")
        out[name] = raw.splitlines()
    return out


def parse_ts(line: str) -> tuple[dt.datetime | None, str]:
    parts = line.split(" ", 1)
    if len(parts) == 2 and "T" in parts[0] and parts[0].endswith("Z"):
        # Truncate nanoseconds to microseconds for Python 3.9+ fromisoformat
        raw_ts = parts[0][:-1]
        if "." in raw_ts:
            head, frac = raw_ts.split(".", 1)
            raw_ts = f"{head}.{frac[:6].ljust(6, '0')}"
        try:
            parsed = dt.datetime.fromisoformat(raw_ts).replace(tzinfo=dt.timezone.utc)
            return parsed, parts[1]
        except ValueError:
            pass
    return None, line


def analyze_logs(
    host_alias: str, container: str, lines: list[str], bucket_secs: int
) -> dict:
    has_structured = any("[STATS]" in ln for ln in lines)
    joins = 0
    unique_clients: set[str] = set()
    player_names: collections.Counter[str] = collections.Counter()
    peak_active = 0
    cur_active = 0
    matches_started = 0
    matches_ended = 0
    maps_played: collections.Counter[str] = collections.Counter()
    total_match_secs = 0
    bucket_joins: collections.Counter[int] = collections.Counter()
    bucket_matches: collections.Counter[int] = collections.Counter()

    for line in lines:
        ts, msg = parse_ts(line)
        bucket = int(ts.timestamp() // bucket_secs) if ts else None

        if m := RE_STATS_JOIN.search(msg):
            joins += 1
            active = int(m.group(2))
            cur_active = active
            peak_active = max(peak_active, active)
            unique_clients.add(m.group(4))
            pname = m.group(5).strip()
            if pname:
                player_names[pname] += 1
            if bucket is not None:
                bucket_joins[bucket] += 1
            continue

        if m := RE_STATS_LEAVE.search(msg):
            cur_active = int(m.group(2))
            continue

        if m := RE_STATS_MATCH_START.search(msg):
            matches_started += 1
            maps_played[m.group(1)] += 1
            peak_active = max(peak_active, int(m.group(3)))
            if bucket is not None:
                bucket_matches[bucket] += 1
            continue

        if m := RE_STATS_MATCH_END.search(msg):
            matches_ended += 1
            total_match_secs += int(m.group(4))
            continue

        # Fallback for older logs before [STATS] lines existed
        if not has_structured:
            if m := RE_LEGACY_SEAT.search(msg):
                joins += 1
                peak_active = max(peak_active, int(m.group(1)))
                if bucket is not None:
                    bucket_joins[bucket] += 1
            elif m := RE_LEGACY_LOADING.search(msg):
                matches_started += 1
                maps_played[m.group(1)] += 1
                peak_active = max(peak_active, int(m.group(2)))
                if bucket is not None:
                    bucket_matches[bucket] += 1
            elif RE_LEGACY_FINAL.search(msg):
                matches_ended += 1

    return {
        "host": host_alias,
        "lobby": container,
        "joins": joins,
        "unique_clients": sorted(unique_clients),
        "player_names": dict(player_names),
        "peak_active": peak_active,
        "current_active": cur_active,
        "matches_started": matches_started,
        "matches_ended": matches_ended,
        "maps": dict(maps_played),
        "total_match_secs": total_match_secs,
        "bucket_joins": dict(bucket_joins),
        "bucket_matches": dict(bucket_matches),
        "structured": has_structured,
    }


def format_report(
    results: list[dict], since: str, bucket_hours: int, now_utc: dt.datetime
) -> str:
    total_joins = sum(r["joins"] for r in results)
    all_clients: set[str] = set()
    all_names: collections.Counter[str] = collections.Counter()
    all_maps: collections.Counter[str] = collections.Counter()
    total_started = sum(r["matches_started"] for r in results)
    total_ended = sum(r["matches_ended"] for r in results)
    peak_sum = sum(r["peak_active"] for r in results)
    bucket_joins: collections.Counter[int] = collections.Counter()
    bucket_matches: collections.Counter[int] = collections.Counter()

    for r in results:
        all_clients.update(r["unique_clients"])
        all_names.update(r["player_names"])
        all_maps.update(r["maps"])
        for k, v in r["bucket_joins"].items():
            bucket_joins[int(k)] += v
        for k, v in r["bucket_matches"].items():
            bucket_matches[int(k)] += v

    lines = [
        f"Halo Handheld Server Stats — Last {since} (generated {now_utc.strftime('%Y-%m-%d %H:%M UTC')})",
        "=" * 74,
        f"Totals: {total_joins} joins | {len(all_clients)} unique clients | "
        f"{total_started} matches started ({total_ended} completed) | peak sum={peak_sum}",
        "",
        f"{'SERVER':<14} {'LOBBY':<18} {'JOINS':>5} {'UNIQ':>5} {'PEAK':>5} {'MATCH':>7}  TOP MAP",
        "-" * 74,
    ]
    for r in results:
        top_map = max(r["maps"].items(), key=lambda kv: kv[1])[0] if r["maps"] else "-"
        match_col = f"{r['matches_started']}/{r['matches_ended']}"
        lines.append(
            f"{r['host']:<14} {r['lobby']:<18} {r['joins']:>5} "
            f"{len(r['unique_clients']):>5} {r['peak_active']:>5} {match_col:>7}  {top_map}"
        )

    if all_names:
        top_players = ", ".join(f"{name} ({cnt})" for name, cnt in all_names.most_common(12))
        lines += ["", f"Players seen: {top_players}"]

    if all_maps:
        map_summary = ", ".join(f"{m}: {c}" for m, c in all_maps.most_common())
        lines += [f"Maps played:  {map_summary}"]

    bucket_secs = bucket_hours * 3600
    all_buckets = sorted(set(bucket_joins.keys()) | set(bucket_matches.keys()))
    if all_buckets:
        lines += ["", f"Activity by {bucket_hours}h window (UTC):"]
        for b in all_buckets:
            start = dt.datetime.fromtimestamp(b * bucket_secs, tz=dt.timezone.utc)
            end = start + dt.timedelta(seconds=bucket_secs)
            lines.append(
                f"  {start.strftime('%Y-%m-%d %H:%M')} - {end.strftime('%H:%M')} UTC: "
                f"{bucket_joins[b]} joins, {bucket_matches[b]} matches"
            )

    return "\n".join(lines)


def post_discord(webhook_url: str, report: str) -> None:
    payload = json.dumps({"content": f"```\n{report[:1900]}\n```"}).encode("utf-8")
    req = urllib.request.Request(
        webhook_url,
        data=payload,
        headers={
            "Content-Type": "application/json",
            "User-Agent": "HaloHandheldStats/1.0",
        },
        method="POST",
    )
    with urllib.request.urlopen(req, timeout=10) as resp:
        if resp.status >= 300:
            raise RuntimeError(f"Discord webhook returned HTTP {resp.status}")


def main() -> int:
    ap = argparse.ArgumentParser(description="Halo Handheld server activity summary.")
    ap.add_argument("--since", default="24h", help="Lookback window (e.g. 12h, 24h, 7d). Default: 24h")
    ap.add_argument("--bucket-hours", type=int, default=12, help="Time bucket size in hours. Default: 12")
    ap.add_argument("--inventory", type=Path, default=DEFAULT_INVENTORY)
    ap.add_argument("--json", action="store_true", help="Output raw JSON")
    ap.add_argument(
        "--discord-webhook",
        default=os.environ.get("HALO_STATS_WEBHOOK", ""),
        help="Optional Discord webhook URL to post the summary",
    )
    args = ap.parse_args()

    parse_since_seconds(args.since)
    hosts = parse_inventory(args.inventory)
    if not hosts:
        print("No hosts found in inventory.", file=sys.stderr)
        return 1

    bucket_secs = max(1, args.bucket_hours) * 3600
    results: list[dict] = []
    errors: list[str] = []

    for h in hosts:
        try:
            logs_by_container = fetch_host_logs(h, args.since)
            for cname, lines in logs_by_container.items():
                results.append(analyze_logs(h["alias"], cname, lines, bucket_secs))
        except Exception as e:
            errors.append(f"{h['alias']}: {e}")

    now_utc = dt.datetime.now(dt.timezone.utc)
    if args.json:
        print(json.dumps({"since": args.since, "generated_utc": now_utc.isoformat(), "lobbies": results, "errors": errors}, indent=2))
    else:
        report = format_report(results, args.since, args.bucket_hours, now_utc)
        print(report)
        if errors:
            print("\nWarnings:", file=sys.stderr)
            for err in errors:
                print(f"  - {err}", file=sys.stderr)
        if args.discord_webhook:
            post_discord(args.discord_webhook, report)
            print("\nPosted summary to Discord webhook.")

    return 0 if results else 1


if __name__ == "__main__":
    raise SystemExit(main())
