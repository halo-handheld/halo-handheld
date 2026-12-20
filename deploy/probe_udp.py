#!/usr/bin/env python3
"""Zero-dependency UDP health probe for `halo-server` (`HLRY` v1 ListRooms).

Usage:
  python3 deploy/probe_udp.py <US_EAST_IP> 27400
  python3 deploy/probe_udp.py 127.0.0.1 27400 27401 27402
"""
import socket
import struct
import sys
import time

MAGIC = b"HLRY"
VERSION = 1
OP_LIST_ROOMS = 0x02
OP_ROOM_LIST = 0x82


def probe(host: str, port: int, timeout: float = 2.5) -> str:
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


def main() -> int:
    if len(sys.argv) < 3:
        print(f"Usage: {sys.argv[0]} <host> <port> [port2 ...]", file=sys.stderr)
        return 2
    host = sys.argv[1]
    ports = [int(p) for p in sys.argv[2:]]
    failed = False
    for port in ports:
        try:
            print(probe(host, port))
        except Exception as exc:
            print(f"FAIL {host}:{port}: {exc}", file=sys.stderr)
            failed = True
    return 1 if failed else 0


if __name__ == "__main__":
    raise SystemExit(main())
