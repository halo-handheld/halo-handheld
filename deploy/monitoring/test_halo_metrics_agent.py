#!/usr/bin/env python3
"""Unit tests for deploy/monitoring/halo_metrics_agent.py and dashboard/alert assets."""
from __future__ import annotations

import json
import re
import struct
import sys
import unittest
from pathlib import Path
from unittest import mock

MONITORING_DIR = Path(__file__).resolve().parent
sys.path.insert(0, str(MONITORING_DIR))

import halo_metrics_agent as agent  # noqa: E402


def _make_info(
    name: str = "US-EAST SLAYER",
    region_idx: int = 1,
    map_id: int = 11,
    players: int = 3,
    capacity: int = 6,
    team: bool = False,
    playing: bool = True,
    open_seat: bool = True,
    phase: int = 0,
    major: int = 1,
    minor: int = 0,
    patch: int = 1,
    simulation: int = 15,
) -> bytes:
    raw_name = name.encode("ascii").ljust(16, b" ")[:16]
    flags = (1 if team else 0) | (2 if playing else 0) | (4 if open_seat else 0)
    return (
        raw_name
        + bytes([region_idx, map_id, players, capacity, flags, phase, major, minor, patch])
        + struct.pack(">I", simulation)
    )


class TestHaloMetricsAgent(unittest.TestCase):
    def test_hdir_ping_pong_roundtrip(self) -> None:
        req_id = 0x0102030405060708
        ping = agent.build_hdir_ping(req_id)
        self.assertEqual(len(ping), 14 + 29)
        self.assertEqual(ping[:6], b"HDIR\x01\x06")
        self.assertEqual(struct.unpack(">Q", ping[6:14])[0], req_id)

        info = _make_info(
            name="EU-WEST GULCH",
            region_idx=4,
            map_id=10,
            players=4,
            capacity=6,
            team=True,
            playing=True,
            open_seat=True,
        )
        pong = b"HDIR\x01\x07" + struct.pack(">Q", req_id) + info
        parsed = agent.decode_hdir_pong(pong, req_id)
        self.assertEqual(parsed["name"], "EU-WEST GULCH")
        self.assertEqual(parsed["region"], "eu-west")
        self.assertEqual(parsed["map"], "bloodgulch")
        self.assertEqual(parsed["mode"], "team")
        self.assertEqual(parsed["players"], 4)
        self.assertEqual(parsed["capacity"], 6)
        self.assertTrue(parsed["playing"])
        self.assertTrue(parsed["open"])
        self.assertEqual(parsed["version"], "ALPHA 1.0.1")
        self.assertEqual(parsed["simulation"], 15)

        with self.assertRaises(ValueError):
            agent.decode_hdir_pong(pong, req_id + 1)

    def test_hdir_list_decode(self) -> None:
        req_id = 0xDEADBEEFCAFEBABE
        query = agent.build_hdir_query(req_id)
        self.assertEqual(len(query), agent.HDIR_MAX_PACKET)
        row = bytes([198, 51, 100, 10]) + struct.pack(">H", 27402) + _make_info(name="US-EAST HANGEM", map_id=12, players=2)
        pkt = b"HDIR\x01\x05" + struct.pack(">Q", req_id) + row
        rows = agent.decode_hdir_list(pkt, req_id)
        self.assertEqual(len(rows), 1)
        self.assertEqual(rows[0]["ip"], "198.51.100.10")
        self.assertEqual(rows[0]["port"], 27402)
        self.assertEqual(rows[0]["map"], "hangemhigh")
        self.assertEqual(rows[0]["players"], 2)

    def test_influx_line_protocol_escaping(self) -> None:
        line = agent.format_line(
            "halo_lobby",
            {"host": "halo-us-east", "title": "US-EAST SLAYER", "note": "a,b=c"},
            {"up": 1, "players": 2, "rtt_ms": 1.23456},
            1700000000000000000,
        )
        self.assertEqual(
            line,
            r"halo_lobby,host=halo-us-east,title=US-EAST\ SLAYER,note=a\,b\=c up=1i,players=2i,rtt_ms=1.2346 1700000000000000000",
        )

    def test_url_normalization(self) -> None:
        self.assertEqual(
            agent.normalize_influx_url("https://prometheus-prod-13.grafana.net/"),
            "https://prometheus-prod-13.grafana.net/api/v1/push/influx/write",
        )
        self.assertEqual(
            agent.normalize_influx_url("https://prometheus-prod-13.grafana.net/api/prom/push"),
            "https://prometheus-prod-13.grafana.net/api/v1/push/influx/write",
        )
        self.assertEqual(
            agent.normalize_loki_url("https://logs-prod-006.grafana.net"),
            "https://logs-prod-006.grafana.net/loki/api/v1/push",
        )

    def test_log_events_region_counters_and_dedup(self) -> None:
        fake_logs = "\n".join(
            [
                '2026-12-21T16:00:00.100000000Z [STATS] join seat=0 active=1/6 client=aaaabbbb name="CHIEF"',
                '2026-12-21T16:00:00.500000000Z noise line that loki stats filter skips',
                '2026-12-21T16:00:01.000000000Z [STATS] match_start map=BattleCreek mode=Slayer players=2',
                '2026-12-21T16:05:00.000000000Z [STATS] match_end map=BattleCreek mode=TeamSlayer players=2 duration_s=300 winner="CHIEF"',
                '2026-12-21T16:05:01.000000000Z [STATS] leave seat=0 active=0/6 client=aaaabbbb name="CHIEF"',
            ]
        )
        cfg = {
            "loki_filter_mode": "stats",
            "lobbies": [{"name": "halo-beavercreek", "region": "eu-west"}],
        }
        base_tags = {"host": "halo-eu-west", "region": "eu-west"}
        state: dict = {"log_cursor_ns": {"halo-beavercreek": 1}, "log_cursors": {"halo-beavercreek": "2026-12-21T15:59:00Z"}}
        fake_proc = mock.Mock(stdout=fake_logs, stderr="", returncode=0)
        with mock.patch.object(agent.subprocess, "run", return_value=fake_proc):
            lines, streams = agent.collect_log_events_and_loki(
                cfg, base_tags, ["halo-beavercreek"], state, 1700000000000000000, ship_loki=True
            )
            # Second run with identical docker output MUST NOT double-count!
            lines2, streams2 = agent.collect_log_events_and_loki(
                cfg, base_tags, ["halo-beavercreek"], state, 1700000000000000000, ship_loki=True
            )

        self.assertIn("halo_events,host=halo-eu-west,region=eu-west,lobby=halo-beavercreek joins_total=1i,leaves_total=1i,matches_started_total=1i,matches_completed_total=1i,match_duration_seconds_total=300i", lines[0])
        self.assertTrue(any("halo_matches,host=halo-eu-west,region=eu-west,lobby=halo-beavercreek,map=beavercreek,mode=ffa started_total=1i,completed_total=0i" in ln for ln in lines))
        self.assertTrue(any("halo_matches,host=halo-eu-west,region=eu-west,lobby=halo-beavercreek,map=beavercreek,mode=team started_total=0i,completed_total=1i" in ln for ln in lines))
        # Loki stream skipped noise line and shipped 4 [STATS] lines
        self.assertEqual(len(streams), 1)
        self.assertEqual(len(streams[0]["values"]), 4)
        self.assertEqual(lines, lines2)
        self.assertEqual(streams2, [])

    def test_hdir_v2_firefight_and_image_version_parsing(self) -> None:
        self.assertEqual(agent.parse_image_version("halo-server:beta-1.0.1"), "BETA 1.0.1")
        self.assertEqual(agent.parse_image_version("halo-server:beta-1.1.0"), "BETA 1.1.0")
        self.assertEqual(agent.parse_image_version("halo-server:v1.2.0"), "1.2.0")
        self.assertIsNone(agent.parse_image_version("halo-server:latest"))

        req_id = 0x2233445566778899
        ping_v2 = agent.build_hdir_ping(req_id, v2=True)
        self.assertEqual(len(ping_v2), 14 + 33)
        self.assertEqual(ping_v2[:6], b"HDIR\x02\x06")

        raw_name = b"COVENANT FIREFIGHT  "
        flags = 1 | 2 | 4 | 8 | 0x80  # Firefight + playing + open
        info_v2 = (
            raw_name
            + bytes([0x80 | 1, 17, 3, 4, flags, 1, 1, 1, 0])
            + struct.pack(">I", 22)
        )
        pong_v2 = b"HDIR\x02\x07" + struct.pack(">Q", req_id) + info_v2
        parsed = agent.decode_hdir_pong(pong_v2, req_id)
        self.assertEqual(parsed["name"], "COVENANT FIREFIGHT")
        self.assertEqual(parsed["region"], "us-east")
        self.assertTrue(parsed["locked"])
        self.assertEqual(parsed["map"], "ff_halo")
        self.assertEqual(parsed["mode"], "firefight")
        self.assertEqual(parsed["players"], 3)
        self.assertEqual(parsed["capacity"], 4)
        self.assertEqual(parsed["version"], "BETA 1.1.0")
        self.assertEqual(parsed["proto"], "v2")
        self.assertEqual(parsed["simulation"], 22)

    def test_dashboard_json_valid_and_metrics_match(self) -> None:
        dash_path = MONITORING_DIR / "grafana-dashboard.json"
        dash = json.loads(dash_path.read_text(encoding="utf-8"))
        self.assertEqual(dash["uid"], "halo-handheld-servers")
        var_names = [v["name"] for v in dash["templating"]["list"]]
        self.assertEqual(var_names, ["region", "host", "version"])

        known_metrics = {
            "halo_host_cpu_percent",
            "halo_host_mem_used_percent",
            "halo_host_disk_used_percent",
            "halo_host_net_rx_bps",
            "halo_host_net_tx_bps",
            "halo_container_up",
            "halo_container_restarts",
            "halo_container_cpu_percent",
            "halo_container_mem_used_bytes",
            "halo_lobby_up",
            "halo_lobby_players",
            "halo_lobby_capacity",
            "halo_lobby_playing",
            "halo_lobby_open",
            "halo_lobby_rtt_ms",
            "halo_lobby_simulation",
            "halo_directory_up",
            "halo_directory_v1_up",
            "halo_directory_v2_up",
            "halo_directory_v1_lobbies",
            "halo_directory_v2_lobbies",
            "halo_directory_registered_lobbies",
            "halo_directory_rtt_ms",
            "halo_events_joins_total",
            "halo_events_matches_started_total",
            "halo_matches_started_total",
        }
        raw = dash_path.read_text(encoding="utf-8")
        referenced = set(re.findall(r"\bhalo_(?:host|container|lobby|directory|events|matches)_[a-z0-9_]+", raw))
        self.assertTrue(referenced.issubset(known_metrics), f"Unknown metrics in dashboard: {referenced - known_metrics}")


if __name__ == "__main__":
    unittest.main()
