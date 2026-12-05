#!/usr/bin/env python3
"""Insert or set MEMSIZE=1 (u32) in a PSP PARAM.SFO file (enables 64 MB RAM on PSP-2000/3000/Go & PPSSPP)."""
import struct
import sys

def patch_sfo(path: str):
    data = open(path, "rb").read()
    magic, ver, key_off, data_off, count = struct.unpack_from("<4sIIII", data, 0)
    assert magic == b"\x00PSF", f"Not a PSF/SFO file: {magic!r}"

    entries = {}
    for i in range(count):
        k_rel, fmt, d_len, d_max, d_rel = struct.unpack_from("<HHIII", data, 20 + i * 16)
        k_start = key_off + k_rel
        k_end = data.index(b"\x00", k_start)
        key = data[k_start:k_end].decode("ascii")
        val = data[data_off + d_rel : data_off + d_rel + d_max]
        entries[key] = (fmt, d_len, d_max, val)

    # Add MEMSIZE = 1 (fmt 0x0404 = int32 LE)
    entries["MEMSIZE"] = (0x0404, 4, 4, struct.pack("<I", 1))

    keys_sorted = sorted(entries.keys())
    key_table = bytearray()
    data_table = bytearray()
    index_table = bytearray()

    for key in keys_sorted:
        fmt, d_len, d_max, val = entries[key]
        k_rel = len(key_table)
        key_table.extend(key.encode("ascii") + b"\x00")
        while len(data_table) % 4 != 0:
            data_table.append(0)
        d_rel = len(data_table)
        padded_val = val.ljust(d_max, b"\x00")[:d_max]
        data_table.extend(padded_val)
        index_table.extend(struct.pack("<HHIII", k_rel, fmt, d_len, d_max, d_rel))

    while len(key_table) % 4 != 0:
        key_table.append(0)

    new_key_off = 20 + len(index_table)
    new_data_off = new_key_off + len(key_table)
    hdr = struct.pack("<4sIIII", b"\x00PSF", ver, new_key_off, new_data_off, len(keys_sorted))

    with open(path, "wb") as f:
        f.write(hdr + index_table + key_table + data_table)
    print(f"Patched {path} with MEMSIZE=1 ({len(keys_sorted)} SFO entries)")

if __name__ == "__main__":
    patch_sfo(sys.argv[1])
