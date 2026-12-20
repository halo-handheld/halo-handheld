#!/usr/bin/env python3
"""Zero-dependency UDP health probe for `halo-server` (`HLRY` v1) and `halo-directory` (`HDIR` v1).

Usage:
  python3 deploy/probe_udp.py YOUR_SERVER_IP 27400
  python3 deploy/probe_udp.py --directory YOUR_SERVER_IP 27450 [--expect YOUR_SERVER_IP:27400]
"""
import argparse
import socket
import struct
import sys
import time

MAGIC = b"HLRY"
VERSION = 1
OP_LIST_ROOMS = 0x02
OP_ROOM_LIST = 0x82

HDIR_MAGIC = b"HDIR\x01"
HDIR_TAG_QUERY = 4
HDIR_TAG_LIST = 5
HDIR_HEADER = 14
HDIR_ROW = 35
HDIR_MAX_PACKET = HDIR_HEADER + 16 * HDIR_ROW
REGIONS = ["LAN", "US-EAST", "US-WEST", "US-CENT", "EU-WEST", "EU-EAST", "AP-EAST", "SA-EAST"]


def probe_lobby(host: str, port: int, timeout: float = 2.5) -> str:
    req = MAGIC + bytes([VERSION, OP_LIST_ROOMS]) + struct.pack("<I", 0xCAFEBABE)
    with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as sock:
        sock.settimeout(timeout)
        t0 = time.monotonic()
        sock.sendto(req, (host, port))
        data, _ = sock.recvfrom(1500)
        rtt_ms = (time.monotonic() - t0) * 1000.0
    if len(data) < 7 or data[:4] != MAGIC or data[4] != VERSION or data[5] != OP_ROOM_LIST:
        raise RuntimeError(f"unexpected reply ({len(data)} bytes): {data[:16]!r}")
    count = data[6]
    if count >= 1 and len(data) >= 7 + 28:
        code = data[7:15].rstrip(b"\x00 ").decode("ascii", errors="replace")
        label = data[19:35].rstrip(b"\x00 ").decode("ascii", errors="replace")
        return f"OK {host}:{port} rooms={count} code={code} info='{label}' rtt={rtt_ms:.1f}ms"
    return f"OK {host}:{port} rooms={count} (full or loading) rtt={rtt_ms:.1f}ms"


def probe_directory(host: str, port: int, expect: list[str], timeout: float = 2.5) -> str:
    req_id = 0x1122334455667788
    req = HDIR_MAGIC + bytes([HDIR_TAG_QUERY]) + struct.pack(">Q", req_id) + bytes(HDIR_MAX_PACKET - HDIR_HEADER)
    with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as sock:
        sock.settimeout(timeout)
        t0 = time.monotonic()
        sock.sendto(req, (host, port))
        data, _ = sock.recvfrom(1500)
        rtt_ms = (time.monotonic() - t0) * 1000.0
    if len(data) < HDIR_HEADER or data[:5] != HDIR_MAGIC or data[5] != HDIR_TAG_LIST:
        raise RuntimeError(f"unexpected HDIR reply ({len(data)} bytes): {data[:16]!r}")
    reply_id = struct.unpack(">Q", data[6:HDIR_HEADER])[0]
    if reply_id != req_id:
        raise RuntimeError(f"mismatched HDIR query id: got {reply_id:#x}, want {req_id:#x}")
    body = data[HDIR_HEADER:]
    if len(body) % HDIR_ROW != 0:
        raise RuntimeError(f"malformed HDIR list body length: {len(body)}")

    listed = []
    endpoints = set()
    for i in range(0, len(body), HDIR_ROW):
        row = body[i : i + HDIR_ROW]
        ip = ".".join(str(b) for b in row[0:4])
        srv_port = struct.unpack(">H", row[4:6])[0]
        endpoint = f"{ip}:{srv_port}"
        endpoints.add(endpoint)
        name = row[6:22].decode("ascii", errors="replace").strip()
        region_idx = row[22]
        region = REGIONS[region_idx] if region_idx < len(REGIONS) else f"R{region_idx}"
        players, cap = row[24], row[25]
        listed.append(f"{endpoint} '{name}' [{region}] {players}/{cap}")

    missing = [ep for ep in expect if ep not in endpoints]
    if missing:
        raise RuntimeError(f"directory {host}:{port} missing expected endpoint(s) {missing}; listed={listed}")
    return f"OK HDIR {host}:{port} servers={len(listed)} [{', '.join(listed)}] rtt={rtt_ms:.1f}ms"


def main() -> int:
    parser = argparse.ArgumentParser(description="UDP probe for halo-server and halo-directory")
    parser.add_argument("--directory", action="store_true", help="Probe HDIR v1 directory instead of HLRY lobby")
    parser.add_argument("--expect", action="append", default=[], help="Expected IP:PORT in HDIR directory list")
    parser.add_argument("host", help="Target IPv4 host")
    parser.add_argument("ports", nargs="+", type=int, help="Target UDP port(s)")
    args = parser.parse_args()

    failed = False
    for port in args.ports:
        try:
            if args.directory:
                print(probe_directory(args.host, port, args.expect))
            else:
                print(probe_lobby(args.host, port))
        except Exception as exc:
            print(f"FAIL {args.host}:{port}: {exc}", file=sys.stderr)
            failed = True
    return 1 if failed else 0


if __name__ == "__main__":
    raise SystemExit(main())
