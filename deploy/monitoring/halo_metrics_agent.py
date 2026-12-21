#!/usr/bin/env python3
"""Zero-dependency Grafana Cloud metrics & Loki log collector for Halo Handheld.

Collects:
  1. Host metrics from /proc and os.statvfs (CPU, RAM, swap, load, disk, net, uptime).
  2. Docker container metrics via `docker stats --no-stream` and `docker inspect`.
  3. Live lobby state via HDIR v1 UDP Ping/Pong (players, capacity, map, mode,
     playing, open, version, simulation revision, rtt_ms).
  4. Optional HDIR v1 directory health via Query/List (registered lobbies, total players).
  5. Optional [STATS] / container logs shipped to Grafana Cloud Loki over HTTPS JSON.

Outbound HTTPS push only — zero new inbound ports, zero third-party Python packages.
"""
from __future__ import annotations

import argparse
import base64
import datetime as dt
import json
import os
import re
import signal
import socket
import struct
import subprocess
import sys
import time
import urllib.error
import urllib.request
from pathlib import Path
from typing import Any

# Structured [STATS] log patterns (matches crates/halo-server/src/main.rs & deploy/server_stats.py)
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

# Normalize Rust Debug enum formatting (e.g. BattleCreek -> beavercreek, TeamSlayer -> team)
_DEBUG_MAP_ALIASES = {
    "battlecreek": "beavercreek",
    "beavercreek": "beavercreek",
    "bloodgulch": "bloodgulch",
    "hangemhigh": "hangemhigh",
    "chillout": "chillout",
}
_DEBUG_MODE_ALIASES = {
    "teamslayer": "team",
    "team": "team",
    "slayer": "ffa",
    "ffa": "ffa",
}

# HDIR v1 wire constants (matches crates/halo-net/src/directory.rs)
HDIR_MAGIC = b"HDIR\x01"
HDIR_TAG_QUERY = 4
HDIR_TAG_LIST = 5
HDIR_TAG_PING = 6
HDIR_TAG_PONG = 7
HDIR_HEADER = 14
HDIR_INFO = 29
HDIR_ROW = 35
HDIR_MAX_PACKET = HDIR_HEADER + 16 * HDIR_ROW

REGIONS = ["LAN", "US-EAST", "US-WEST", "US-CENT", "EU-WEST", "EU-EAST", "AP-EAST", "SA-EAST"]
MAP_IDS = {
    10: "bloodgulch",
    11: "beavercreek",
    12: "hangemhigh",
    13: "chillout",
}
RELEASE_PHASES = {0: "ALPHA", 1: "BETA", 2: "RELEASE"}

_STOP = False


def _handle_stop(signum: int, _frame: Any) -> None:
    global _STOP
    _STOP = True


def escape_tag(value: str) -> str:
    """Escape a tag key/value for InfluxDB Line Protocol."""
    s = str(value).strip() or "unknown"
    return (
        s.replace("\\", "\\\\")
        .replace(",", "\\,")
        .replace("=", "\\=")
        .replace(" ", "\\ ")
    )


def format_line(
    measurement: str,
    tags: dict[str, Any],
    fields: dict[str, int | float],
    timestamp_ns: int,
) -> str:
    """Format a single InfluxDB Line Protocol line."""
    tag_str = ",".join(f"{escape_tag(k)}={escape_tag(str(v))}" for k, v in tags.items() if str(v) != "")
    field_parts = []
    for k, v in fields.items():
        if isinstance(v, bool):
            field_parts.append(f"{k}={1 if v else 0}")
        elif isinstance(v, int):
            field_parts.append(f"{k}={v}i")
        else:
            field_parts.append(f"{k}={v:.4f}")
    field_str = ",".join(field_parts)
    if tag_str:
        return f"{measurement},{tag_str} {field_str} {timestamp_ns}"
    return f"{measurement} {field_str} {timestamp_ns}"


def normalize_influx_url(url: str) -> str:
    """Accept a base Prometheus URL, /api/prom/push, or full /api/v1/push/influx/write URL."""
    u = url.strip().rstrip("/")
    if not u:
        return ""
    for suffix in ("/api/v1/push/influx/write", "/api/prom/push", "/api/v1/push"):
        if u.endswith(suffix):
            u = u[: -len(suffix)]
            break
    return f"{u}/api/v1/push/influx/write"


def normalize_loki_url(url: str) -> str:
    """Accept a base Loki URL or full /loki/api/v1/push URL."""
    u = url.strip().rstrip("/")
    if not u:
        return ""
    if u.endswith("/loki/api/v1/push"):
        return u
    return f"{u}/loki/api/v1/push"


# ── HDIR v1 UDP Probes ──────────────────────────────────────────────────────

def parse_hdir_info(info: bytes) -> dict[str, Any]:
    """Decode the 29-byte HDIR v1 Info struct."""
    if len(info) != HDIR_INFO:
        raise ValueError(f"invalid HDIR Info length: {len(info)}")
    name = info[0:16].decode("ascii", errors="replace").strip()
    region_idx = info[16]
    map_id = info[17]
    players = info[18]
    capacity = info[19]
    flags = info[20]
    phase_id, major, minor, patch = info[21], info[22], info[23], info[24]
    simulation = struct.unpack(">I", info[25:29])[0]

    region = REGIONS[region_idx] if region_idx < len(REGIONS) else f"R{region_idx}"
    map_name = MAP_IDS.get(map_id, f"map_{map_id}")
    phase = RELEASE_PHASES.get(phase_id, f"P{phase_id}")
    ver = f"{major}.{minor}.{patch}" if phase == "RELEASE" else f"{phase} {major}.{minor}.{patch}"

    return {
        "name": name,
        "region": region.lower(),
        "map": map_name,
        "players": players,
        "capacity": capacity,
        "team": bool(flags & 1),
        "mode": "team" if (flags & 1) else "ffa",
        "playing": bool(flags & 2),
        "open": bool(flags & 4),
        "version": ver,
        "simulation": simulation,
    }


def build_hdir_ping(req_id: int) -> bytes:
    return HDIR_MAGIC + bytes([HDIR_TAG_PING]) + struct.pack(">Q", req_id) + bytes(HDIR_INFO)


def build_hdir_query(req_id: int) -> bytes:
    return HDIR_MAGIC + bytes([HDIR_TAG_QUERY]) + struct.pack(">Q", req_id) + bytes(HDIR_MAX_PACKET - HDIR_HEADER)


def decode_hdir_pong(data: bytes, expected_id: int) -> dict[str, Any]:
    if len(data) != HDIR_HEADER + HDIR_INFO or data[:5] != HDIR_MAGIC or data[5] != HDIR_TAG_PONG:
        raise ValueError(f"unexpected HDIR Pong ({len(data)} bytes)")
    reply_id = struct.unpack(">Q", data[6:HDIR_HEADER])[0]
    if reply_id != expected_id:
        raise ValueError(f"mismatched HDIR Pong id: got {reply_id:#x}, want {expected_id:#x}")
    return parse_hdir_info(data[HDIR_HEADER:])


def decode_hdir_list(data: bytes, expected_id: int) -> list[dict[str, Any]]:
    if len(data) < HDIR_HEADER or data[:5] != HDIR_MAGIC or data[5] != HDIR_TAG_LIST:
        raise ValueError(f"unexpected HDIR List ({len(data)} bytes)")
    reply_id = struct.unpack(">Q", data[6:HDIR_HEADER])[0]
    if reply_id != expected_id:
        raise ValueError(f"mismatched HDIR List id: got {reply_id:#x}, want {expected_id:#x}")
    body = data[HDIR_HEADER:]
    if len(body) % HDIR_ROW != 0:
        raise ValueError(f"malformed HDIR List body length: {len(body)}")
    rows: list[dict[str, Any]] = []
    for i in range(0, len(body), HDIR_ROW):
        row = body[i : i + HDIR_ROW]
        ip = ".".join(str(b) for b in row[0:4])
        port = struct.unpack(">H", row[4:6])[0]
        parsed = parse_hdir_info(row[6:HDIR_ROW])
        parsed["ip"] = ip
        parsed["port"] = port
        rows.append(parsed)
    return rows


def probe_lobby_hdir(host: str, port: int, timeout: float = 2.0) -> tuple[dict[str, Any], float]:
    req_id = int.from_bytes(os.urandom(8), "big")
    req = build_hdir_ping(req_id)
    with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as sock:
        sock.settimeout(timeout)
        t0 = time.monotonic()
        sock.sendto(req, (host, port))
        data, _ = sock.recvfrom(1500)
        rtt_ms = (time.monotonic() - t0) * 1000.0
    return decode_hdir_pong(data, req_id), rtt_ms


def probe_directory_hdir(host: str, port: int, timeout: float = 2.0) -> tuple[list[dict[str, Any]], float]:
    req_id = int.from_bytes(os.urandom(8), "big")
    req = build_hdir_query(req_id)
    with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as sock:
        sock.settimeout(timeout)
        t0 = time.monotonic()
        sock.sendto(req, (host, port))
        data, _ = sock.recvfrom(1500)
        rtt_ms = (time.monotonic() - t0) * 1000.0
    return decode_hdir_list(data, req_id), rtt_ms


# ── Host Metrics (/proc & statvfs) ──────────────────────────────────────────

def read_cpu_times() -> tuple[int, int] | None:
    try:
        with open("/proc/stat", "r", encoding="utf-8") as fh:
            first = fh.readline()
    except OSError:
        return None
    parts = first.split()
    if len(parts) < 5 or parts[0] != "cpu":
        return None
    nums = [int(x) for x in parts[1:]]
    idle = nums[3] + (nums[4] if len(nums) > 4 else 0)
    total = sum(nums)
    return idle, total


def read_meminfo() -> dict[str, int]:
    info: dict[str, int] = {}
    try:
        with open("/proc/meminfo", "r", encoding="utf-8") as fh:
            for line in fh:
                if ":" not in line:
                    continue
                k, v = line.split(":", 1)
                toks = v.strip().split()
                if toks and toks[0].isdigit():
                    info[k] = int(toks[0]) * 1024
    except OSError:
        pass
    return info


def read_net_dev() -> tuple[int, int] | None:
    rx_total = 0
    tx_total = 0
    try:
        with open("/proc/net/dev", "r", encoding="utf-8") as fh:
            for line in fh.readlines()[2:]:
                if ":" not in line:
                    continue
                iface, rest = line.split(":", 1)
                iface = iface.strip()
                if iface == "lo" or iface.startswith(("docker", "br-", "veth")):
                    continue
                cols = rest.split()
                if len(cols) >= 9:
                    rx_total += int(cols[0])
                    tx_total += int(cols[8])
    except OSError:
        return None
    return rx_total, tx_total


def collect_host_metrics(
    base_tags: dict[str, str],
    prev_state: dict[str, Any],
    now_mono: float,
    timestamp_ns: int,
) -> list[str]:
    fields: dict[str, int | float] = {}

    cpu_now = read_cpu_times()
    if cpu_now is not None:
        cpu_prev = prev_state.get("cpu")
        if cpu_prev is not None:
            d_idle = cpu_now[0] - cpu_prev[0]
            d_total = cpu_now[1] - cpu_prev[1]
            if d_total > 0:
                fields["cpu_percent"] = max(0.0, min(100.0, 100.0 * (1.0 - d_idle / d_total)))
        prev_state["cpu"] = cpu_now

    mem = read_meminfo()
    if "MemTotal" in mem and mem["MemTotal"] > 0:
        mem_total = mem["MemTotal"]
        mem_avail = mem.get("MemAvailable", mem.get("MemFree", 0))
        mem_used = max(0, mem_total - mem_avail)
        fields["mem_total_bytes"] = mem_total
        fields["mem_available_bytes"] = mem_avail
        fields["mem_used_bytes"] = mem_used
        fields["mem_used_percent"] = 100.0 * mem_used / mem_total
    if "SwapTotal" in mem:
        swap_total = mem["SwapTotal"]
        swap_free = mem.get("SwapFree", 0)
        fields["swap_total_bytes"] = swap_total
        fields["swap_used_bytes"] = max(0, swap_total - swap_free)

    try:
        load1, load5, load15 = os.getloadavg()
        fields["load1"] = load1
        fields["load5"] = load5
        fields["load15"] = load15
    except OSError:
        pass

    try:
        st = os.statvfs("/")
        disk_total = st.f_frsize * st.f_blocks
        disk_avail = st.f_frsize * st.f_bavail
        disk_used = max(0, disk_total - st.f_frsize * st.f_bfree)
        if disk_total > 0:
            fields["disk_total_bytes"] = disk_total
            fields["disk_used_bytes"] = disk_used
            fields["disk_used_percent"] = 100.0 * disk_used / disk_total
            fields["disk_avail_bytes"] = disk_avail
    except OSError:
        pass

    try:
        with open("/proc/uptime", "r", encoding="utf-8") as fh:
            fields["uptime_seconds"] = float(fh.read().split()[0])
    except (OSError, ValueError, IndexError):
        pass

    net_now = read_net_dev()
    if net_now is not None:
        fields["net_rx_bytes"] = net_now[0]
        fields["net_tx_bytes"] = net_now[1]
        net_prev = prev_state.get("net")
        dt_s = now_mono - prev_state.get("net_ts", now_mono)
        if net_prev is not None and dt_s > 0.1:
            rx_diff = max(0, net_now[0] - net_prev[0])
            tx_diff = max(0, net_now[1] - net_prev[1])
            fields["net_rx_bps"] = (rx_diff * 8.0) / dt_s
            fields["net_tx_bps"] = (tx_diff * 8.0) / dt_s
        prev_state["net"] = net_now
        prev_state["net_ts"] = now_mono

    if not fields:
        return []
    return [format_line("halo_host", base_tags, fields, timestamp_ns)]


# ── Docker Container Metrics ────────────────────────────────────────────────

_SIZE_UNITS = {
    "b": 1,
    "kb": 1000,
    "mb": 1000**2,
    "gb": 1000**3,
    "tb": 1000**4,
    "kib": 1024,
    "mib": 1024**2,
    "gib": 1024**3,
    "tib": 1024**4,
}


def parse_human_bytes(raw: str) -> float:
    s = raw.strip()
    if not s:
        return 0.0
    i = 0
    while i < len(s) and (s[i].isdigit() or s[i] == "."):
        i += 1
    try:
        num = float(s[:i])
    except ValueError:
        return 0.0
    unit = s[i:].strip().lower()
    return num * _SIZE_UNITS.get(unit, 1)


def parse_docker_pair(raw: str) -> tuple[float, float]:
    parts = raw.split("/", 1)
    if len(parts) != 2:
        return 0.0, 0.0
    return parse_human_bytes(parts[0]), parse_human_bytes(parts[1])


def collect_docker_metrics(base_tags: dict[str, str], timestamp_ns: int) -> tuple[list[str], list[str]]:
    """Return (influx_lines, running_lobby_container_names)."""
    lines: list[str] = []
    lobby_containers: list[str] = []

    try:
        ps = subprocess.run(
            ["docker", "ps", "-a", "--filter", "name=^/halo-", "--format", "{{.Names}}"],
            capture_output=True,
            text=True,
            timeout=10,
            check=False,
        )
        if ps.returncode != 0:
            return lines, lobby_containers
        names = sorted(n.strip() for n in ps.stdout.splitlines() if n.strip())
    except (OSError, subprocess.SubprocessError):
        return lines, lobby_containers

    if not names:
        return lines, lobby_containers

    stats_by_name: dict[str, dict[str, Any]] = {}
    try:
        st = subprocess.run(
            [
                "docker",
                "stats",
                "--no-stream",
                "--format",
                '{"name":"{{.Name}}","cpu":"{{.CPUPerc}}","mem":"{{.MemUsage}}","mem_pct":"{{.MemPerc}}","net":"{{.NetIO}}","pids":"{{.PIDs}}"}',
                *names,
            ],
            capture_output=True,
            text=True,
            timeout=15,
            check=False,
        )
        for row in st.stdout.splitlines():
            row = row.strip()
            if not row:
                continue
            try:
                obj = json.loads(row)
                stats_by_name[obj["name"]] = obj
            except (json.JSONDecodeError, KeyError):
                continue
    except (OSError, subprocess.SubprocessError):
        pass

    inspect_by_name: dict[str, dict[str, Any]] = {}
    try:
        ins = subprocess.run(
            [
                "docker",
                "inspect",
                "--format",
                '{"name":"{{.Name}}","running":{{.State.Running}},"restarts":{{.RestartCount}}}',
                *names,
            ],
            capture_output=True,
            text=True,
            timeout=10,
            check=False,
        )
        for row in ins.stdout.splitlines():
            row = row.strip()
            if not row:
                continue
            try:
                obj = json.loads(row)
                cname = obj["name"].lstrip("/")
                inspect_by_name[cname] = obj
            except (json.JSONDecodeError, KeyError):
                continue
    except (OSError, subprocess.SubprocessError):
        pass

    for name in names:
        ins_obj = inspect_by_name.get(name, {})
        running = bool(ins_obj.get("running", name in stats_by_name))
        restarts = int(ins_obj.get("restarts", 0))
        if running and name != "halo-directory":
            lobby_containers.append(name)

        fields: dict[str, int | float] = {
            "up": 1 if running else 0,
            "restarts": restarts,
        }
        st_obj = stats_by_name.get(name)
        if st_obj:
            try:
                fields["cpu_percent"] = float(st_obj.get("cpu", "0").rstrip("%") or 0.0)
            except ValueError:
                pass
            try:
                fields["mem_used_percent"] = float(st_obj.get("mem_pct", "0").rstrip("%") or 0.0)
            except ValueError:
                pass
            mem_used, mem_limit = parse_docker_pair(st_obj.get("mem", ""))
            fields["mem_used_bytes"] = mem_used
            fields["mem_limit_bytes"] = mem_limit
            net_rx, net_tx = parse_docker_pair(st_obj.get("net", ""))
            fields["net_rx_bytes"] = net_rx
            fields["net_tx_bytes"] = net_tx
            try:
                fields["pids"] = int(st_obj.get("pids", "0") or 0)
            except ValueError:
                pass

        tags = {**base_tags, "container": name}
        lines.append(format_line("halo_container", tags, fields, timestamp_ns))

    return lines, lobby_containers


# ── Lobby & Directory HDIR Probes ───────────────────────────────────────────

def collect_hdir_metrics(
    cfg: dict[str, Any],
    base_tags: dict[str, str],
    timestamp_ns: int,
) -> list[str]:
    lines: list[str] = []
    timeout = float(cfg.get("udp_timeout_secs", 2.0))

    for lobby in cfg.get("lobbies", []):
        target_host = lobby.get("probe_host", "127.0.0.1")
        port = int(lobby["port"])
        lname = lobby["name"]
        lregion = lobby.get("region", base_tags["region"])
        fallback_title = lobby.get("title", lname)
        fallback_map = lobby.get("map", "unknown")
        fallback_mode = lobby.get("mode", "ffa")

        tags = {
            "host": base_tags["host"],
            "region": lregion,
            "lobby": lname,
            "port": str(port),
        }
        try:
            info, rtt_ms = probe_lobby_hdir(target_host, port, timeout=timeout)
            tags["title"] = info["name"] or fallback_title
            tags["map"] = info["map"]
            tags["mode"] = info["mode"]
            tags["version"] = info["version"]
            fields: dict[str, int | float] = {
                "up": 1,
                "players": int(info["players"]),
                "capacity": int(info["capacity"]),
                "playing": 1 if info["playing"] else 0,
                "open": 1 if info["open"] else 0,
                "rtt_ms": rtt_ms,
                "simulation": int(info["simulation"]),
            }
        except Exception:
            tags["title"] = fallback_title
            tags["map"] = fallback_map
            tags["mode"] = fallback_mode
            fields = {
                "up": 0,
                "players": 0,
                "capacity": int(lobby.get("max_players", 6)),
                "playing": 0,
                "open": 0,
            }
        lines.append(format_line("halo_lobby", tags, fields, timestamp_ns))

    dir_cfg = cfg.get("directory")
    if dir_cfg and dir_cfg.get("enabled"):
        dhost = dir_cfg.get("probe_host", "127.0.0.1")
        dport = int(dir_cfg.get("port", 27450))
        dtags = {**base_tags, "port": str(dport)}
        try:
            rows, rtt_ms = probe_directory_hdir(dhost, dport, timeout=timeout)
            total_players = sum(int(r["players"]) for r in rows)
            dfields: dict[str, int | float] = {
                "up": 1,
                "registered_lobbies": len(rows),
                "total_players": total_players,
                "rtt_ms": rtt_ms,
            }
        except Exception:
            dfields = {
                "up": 0,
                "registered_lobbies": 0,
                "total_players": 0,
            }
        lines.append(format_line("halo_directory", dtags, dfields, timestamp_ns))

    return lines


# ── [STATS] Event Counters (Region Join/Match Stats) + Optional Loki Shipping ──

def normalize_debug_map(raw: str) -> str:
    key = raw.strip().lower()
    return _DEBUG_MAP_ALIASES.get(key, key)


def normalize_debug_mode(raw: str) -> str:
    key = raw.strip().lower()
    return _DEBUG_MODE_ALIASES.get(key, key)


def parse_docker_ts_ns(raw_ts: str) -> int | None:
    if not raw_ts.endswith("Z") or "T" not in raw_ts:
        return None
    body = raw_ts[:-1]
    frac_ns = 0
    if "." in body:
        head, frac = body.split(".", 1)
        frac_ns = int(frac[:9].ljust(9, "0"))
    else:
        head = body
    try:
        parsed = dt.datetime.fromisoformat(head).replace(tzinfo=dt.timezone.utc)
        return int(parsed.timestamp()) * 1_000_000_000 + frac_ns
    except ValueError:
        return None


def collect_log_events_and_loki(
    cfg: dict[str, Any],
    base_tags: dict[str, str],
    containers: list[str],
    state: dict[str, Any],
    timestamp_ns: int,
    ship_loki: bool,
) -> tuple[list[str], list[dict[str, Any]]]:
    """Scan `docker logs` once per lobby to update persistent region join/match counters
    and optionally build Grafana Loki log push streams.

    Counters stay low-cardinality (`host`, `region`, `lobby`, and `map` for matches).
    Individual player names/client IDs remain exclusively in Loki logs.
    """
    filter_mode = cfg.get("loki_filter_mode", "stats")
    cursors: dict[str, str] = state.setdefault("log_cursors", {})
    lobby_counters: dict[str, dict[str, int]] = state.setdefault("lobby_counters", {})
    map_counters: dict[str, dict[str, int]] = state.setdefault("map_counters", {})

    # Map container name -> configured region (fallback to host region)
    region_by_lobby = {
        str(lob.get("name", "")): str(lob.get("region", base_tags["region"])).lower()
        for lob in cfg.get("lobbies", [])
    }

    now_utc = dt.datetime.now(dt.timezone.utc)
    now_iso = now_utc.strftime("%Y-%m-%dT%H:%M:%SZ")
    loki_first_cutoff_ns = int((now_utc - dt.timedelta(seconds=60)).timestamp()) * 1_000_000_000

    streams: list[dict[str, Any]] = []
    for cname in containers:
        lregion = region_by_lobby.get(cname, base_tags["region"])
        prev_cursor = cursors.get(cname, "")
        prev_ns = int(state.setdefault("log_cursor_ns", {}).get(cname, 0))
        is_first_scan = prev_ns == 0 and not prev_cursor
        # On first scan seed counters from the last 24h so region stats aren't blank;
        # Loki still only ships lines from the last 60s to avoid spamming old logs.
        since = prev_cursor or (now_utc - dt.timedelta(hours=24)).strftime("%Y-%m-%dT%H:%M:%SZ")
        try:
            res = subprocess.run(
                ["docker", "logs", "--timestamps", "--since", since, cname],
                capture_output=True,
                text=True,
                timeout=10,
                check=False,
            )
            combined = (res.stdout or "") + (res.stderr or "")
        except (OSError, subprocess.SubprocessError):
            continue

        lc = lobby_counters.setdefault(
            cname,
            {
                "joins_total": 0,
                "leaves_total": 0,
                "matches_started_total": 0,
                "matches_completed_total": 0,
                "match_duration_seconds_total": 0,
            },
        )
        newest_ns = prev_ns
        values: list[list[str]] = []
        last_loki_ns = 0

        for line in combined.splitlines():
            parts = line.split(" ", 1)
            if len(parts) != 2:
                continue
            raw_ts, msg = parts[0], parts[1].strip()
            if not msg:
                continue
            ts_ns = parse_docker_ts_ns(raw_ts)
            if ts_ns is None:
                continue
            if prev_ns and ts_ns <= prev_ns:
                continue
            if ts_ns > newest_ns:
                newest_ns = ts_ns

            if RE_STATS_JOIN.search(msg):
                lc["joins_total"] = lc.get("joins_total", 0) + 1
            elif RE_STATS_LEAVE.search(msg):
                lc["leaves_total"] = lc.get("leaves_total", 0) + 1
            elif m := RE_STATS_MATCH_START.search(msg):
                lc["matches_started_total"] = lc.get("matches_started_total", 0) + 1
                mname = normalize_debug_map(m.group(1))
                mmode = normalize_debug_mode(m.group(2))
                mk = f"{cname}|{mname}|{mmode}"
                mc = map_counters.setdefault(mk, {"started_total": 0, "completed_total": 0})
                mc["started_total"] = mc.get("started_total", 0) + 1
            elif m := RE_STATS_MATCH_END.search(msg):
                lc["matches_completed_total"] = lc.get("matches_completed_total", 0) + 1
                lc["match_duration_seconds_total"] = lc.get("match_duration_seconds_total", 0) + int(m.group(4))
                mname = normalize_debug_map(m.group(1))
                mmode = normalize_debug_mode(m.group(2))
                mk = f"{cname}|{mname}|{mmode}"
                mc = map_counters.setdefault(mk, {"started_total": 0, "completed_total": 0})
                mc["completed_total"] = mc.get("completed_total", 0) + 1

            if ship_loki:
                if filter_mode == "stats" and "[STATS]" not in msg:
                    continue
                if is_first_scan and ts_ns < loki_first_cutoff_ns:
                    continue
                loki_ts = ts_ns if ts_ns > last_loki_ns else last_loki_ns + 1
                last_loki_ns = loki_ts
                values.append([str(loki_ts), msg])

        if newest_ns > 0:
            state["log_cursor_ns"][cname] = newest_ns
            # Pass whole-second floored timestamp to docker --since; exact dedup uses log_cursor_ns.
            cursors[cname] = dt.datetime.fromtimestamp(
                max(0, newest_ns // 1_000_000_000 - 1), tz=dt.timezone.utc
            ).strftime("%Y-%m-%dT%H:%M:%SZ")
        else:
            cursors[cname] = now_iso
        if ship_loki and values:
            streams.append(
                {
                    "stream": {
                        "app": "halo-handheld",
                        "host": base_tags["host"],
                        "region": lregion,
                        "lobby": cname,
                    },
                    "values": values,
                }
            )

    # Emit persistent counters for all known lobbies on this host
    metric_lines: list[str] = []
    for cname, lc in sorted(lobby_counters.items()):
        lregion = region_by_lobby.get(cname, base_tags["region"])
        tags = {"host": base_tags["host"], "region": lregion, "lobby": cname}
        metric_lines.append(format_line("halo_events", tags, lc, timestamp_ns))

    for mk, mc in sorted(map_counters.items()):
        parts = mk.split("|", 2)
        if len(parts) != 3:
            continue
        cname, mname, mmode = parts
        lregion = region_by_lobby.get(cname, base_tags["region"])
        tags = {
            "host": base_tags["host"],
            "region": lregion,
            "lobby": cname,
            "map": mname,
            "mode": mmode,
        }
        metric_lines.append(format_line("halo_matches", tags, mc, timestamp_ns))

    return metric_lines, streams


# ── HTTP Push Helpers ───────────────────────────────────────────────────────

def _basic_auth_header(user: str, token: str) -> str:
    raw = f"{user}:{token}".encode("utf-8")
    return "Basic " + base64.b64encode(raw).decode("ascii")


def push_metrics(url: str, user: str, token: str, lines: list[str], timeout: float = 10.0) -> int:
    payload = ("\n".join(lines) + "\n").encode("utf-8")
    req = urllib.request.Request(
        url,
        data=payload,
        headers={
            "Authorization": _basic_auth_header(user, token),
            "Content-Type": "text/plain; charset=utf-8",
            "User-Agent": "HaloMetricsAgent/1.0",
        },
        method="POST",
    )
    with urllib.request.urlopen(req, timeout=timeout) as resp:
        return resp.status


def push_loki(url: str, user: str, token: str, streams: list[dict[str, Any]], timeout: float = 10.0) -> int:
    payload = json.dumps({"streams": streams}).encode("utf-8")
    req = urllib.request.Request(
        url,
        data=payload,
        headers={
            "Authorization": _basic_auth_header(user, token),
            "Content-Type": "application/json",
            "User-Agent": "HaloMetricsAgent/1.0",
        },
        method="POST",
    )
    with urllib.request.urlopen(req, timeout=timeout) as resp:
        return resp.status


# ── State Persistence & Main Loop ───────────────────────────────────────────

def load_state(path: Path | None) -> dict[str, Any]:
    if not path or not path.is_file():
        return {}
    try:
        return json.loads(path.read_text(encoding="utf-8"))
    except (OSError, json.JSONDecodeError):
        return {}


def save_state(path: Path | None, state: dict[str, Any]) -> None:
    if not path:
        return
    try:
        path.parent.mkdir(parents=True, exist_ok=True)
        persisted = {
            "log_cursors": state.get("log_cursors", {}),
            "log_cursor_ns": state.get("log_cursor_ns", {}),
            "lobby_counters": state.get("lobby_counters", {}),
            "map_counters": state.get("map_counters", {}),
        }
        tmp = path.with_suffix(".tmp")
        tmp.write_text(json.dumps(persisted), encoding="utf-8")
        tmp.replace(path)
    except OSError:
        pass


def run_once(cfg: dict[str, Any], prev_state: dict[str, Any], dry_run: bool, warm_cpu: bool = False) -> int:
    base_tags = {
        "host": cfg.get("host", socket.gethostname()),
        "region": cfg.get("region", "us-east").lower(),
    }
    if warm_cpu and "cpu" not in prev_state:
        cpu = read_cpu_times()
        if cpu is not None:
            prev_state["cpu"] = cpu
            time.sleep(0.2)

    now_mono = time.monotonic()
    timestamp_ns = time.time_ns()

    lines: list[str] = []
    lines.extend(collect_host_metrics(base_tags, prev_state, now_mono, timestamp_ns))
    docker_lines, lobby_containers = collect_docker_metrics(base_tags, timestamp_ns)
    lines.extend(docker_lines)
    lines.extend(collect_hdir_metrics(cfg, base_tags, timestamp_ns))

    loki_url = normalize_loki_url(cfg.get("loki_url", ""))
    loki_user = str(cfg.get("loki_user", "")).strip()
    token = str(cfg.get("token", "")).strip()
    ship_loki = bool(loki_url and loki_user and (token or dry_run))

    event_lines, loki_streams = collect_log_events_and_loki(
        cfg, base_tags, lobby_containers, prev_state, timestamp_ns, ship_loki=ship_loki
    )
    lines.extend(event_lines)

    if dry_run:
        print("\n".join(lines))
        if loki_url:
            count = sum(len(s["values"]) for s in loki_streams)
            print(f"# loki streams={len(loki_streams)} lines={count}")
        return 0

    metrics_url = normalize_influx_url(cfg.get("metrics_url", ""))
    metrics_user = str(cfg.get("metrics_user", "")).strip()
    rc = 0
    if metrics_url and metrics_user and token and lines:
        try:
            status = push_metrics(metrics_url, metrics_user, token, lines)
            if status >= 300:
                print(f"[metrics] unexpected HTTP {status}", file=sys.stderr)
                rc = 1
        except urllib.error.HTTPError as exc:
            body = exc.read().decode("utf-8", errors="replace")[:300]
            print(f"[metrics] HTTP {exc.code}: {body}", file=sys.stderr)
            rc = 1
        except Exception as exc:
            print(f"[metrics] push failed: {exc}", file=sys.stderr)
            rc = 1

    if loki_url and loki_user and token and loki_streams:
        try:
            status = push_loki(loki_url, loki_user, token, loki_streams)
            if status >= 300:
                print(f"[loki] unexpected HTTP {status}", file=sys.stderr)
                rc = 1
        except urllib.error.HTTPError as exc:
            body = exc.read().decode("utf-8", errors="replace")[:300]
            print(f"[loki] HTTP {exc.code}: {body}", file=sys.stderr)
            rc = 1
        except Exception as exc:
            print(f"[loki] push failed: {exc}", file=sys.stderr)
            rc = 1

    return rc


def main() -> int:
    ap = argparse.ArgumentParser(description="Halo Handheld Grafana Cloud metrics & Loki collector.")
    ap.add_argument("--config", type=Path, required=True, help="Path to JSON config file")
    ap.add_argument("--once", action="store_true", help="Collect/push once and exit")
    ap.add_argument("--dry-run", action="store_true", help="Print metrics instead of pushing to Grafana Cloud")
    args = ap.parse_args()

    cfg = json.loads(args.config.read_text(encoding="utf-8"))
    interval = max(10, int(cfg.get("interval_secs", 30)))
    state_path_raw = cfg.get("state_file", "")
    state_path = Path(state_path_raw) if state_path_raw else None
    state = load_state(state_path)

    if args.once:
        rc = run_once(cfg, state, dry_run=args.dry_run, warm_cpu=True)
        if not args.dry_run:
            save_state(state_path, state)
        return rc

    signal.signal(signal.SIGTERM, _handle_stop)
    signal.signal(signal.SIGINT, _handle_stop)

    print(
        f"halo-metrics-agent started host={cfg.get('host')} region={cfg.get('region')} "
        f"interval={interval}s lobbies={len(cfg.get('lobbies', []))}",
        flush=True,
    )
    while not _STOP:
        t0 = time.monotonic()
        run_once(cfg, state, dry_run=args.dry_run, warm_cpu=False)
        if not args.dry_run:
            save_state(state_path, state)
        elapsed = time.monotonic() - t0
        sleep_for = max(1.0, interval - elapsed)
        deadline = time.monotonic() + sleep_for
        while not _STOP and time.monotonic() < deadline:
            time.sleep(min(0.5, max(0.0, deadline - time.monotonic())))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
