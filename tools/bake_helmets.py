#!/usr/bin/env python3
"""Offline baker: converts the 7 original low-poly Halo 3-inspired helmet `.obj`
meshes into a compact, 16-byte-aligned PSP GE binary pack (`crates/halo-psp/assets/helmets.bin`).

Format (`HLM1`, all little-endian, 16-byte aligned for direct PSP GE DMA / `sceGuDrawArray`):
  Header (64 bytes):
    magic: [u8; 4] = b"HLM1"
    version: u32 = 1
    helmet_count: u32 = 7            # indices 1..=7 (0 = Stock CE Mark V)
    extent: f32 = 0.125              # vertex i16 [-32767..32767] -> [-extent..+extent] in node[12] local space
    armor_tex_off: u32               # 128x128 swizzled 8-bit indices (16384 B)
    visor_tex_off: u32               # 128x128 swizzled 8-bit indices (16384 B)
    armor_cluts_off: u32             # 9 x 1024 B ABGR8888 CLUTs (0=olive, 1..=8=MP_COLOR_RGB[0..8])
    visor_clut_off: u32              # 1 x 1024 B ABGR8888 CLUT (metallic gold visor)
    entries_off: u32                 # 7 x HelmetEntry (16 bytes each)
    _pad: [u32; 7]

  HelmetEntry (16 bytes):
    armor_verts_off: u32             # PackLitVertex[armor_vert_count] (16 B each, armor+trim+accent)
    armor_vert_count: u32
    visor_verts_off: u32             # PackLitVertex[visor_vert_count] (16 B each, visor)
    visor_vert_count: u32
"""
from __future__ import annotations

import math
import struct
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
DEFAULT_SRC = Path(
    "<HOME>/.gemini/antigravity/brain/<SESSION_ID>/scratch/helmets/v4/obj"
)
DEFAULT_OUT = ROOT / "crates" / "halo-psp" / "assets" / "helmets.bin"

HELMET_SLUGS = ["mark_vi", "recon", "eva", "odst", "cqb", "security", "scout"]

# Exact Cyborg node[12] calibration measured from Stock CE Mark V (`beavercreek/shared.hpak`)
# Stock CE Mark V pure node[12] head in node[12] local space:
#   up (+X):  [-0.0063, +0.0945] (height 0.1008, mid +0.0441)
#   fwd (+Y): [-0.0549, +0.0867] (depth  0.1416, mid +0.0159)
#   lft (+Z): [-0.0473, +0.0473] (width  0.0946, mid  0.0000)
HELMET_SCALE = 0.168
NODE12_OFF_X = 0.0365  # Halo model +Z (up)   -> node[12] local +X (snug on neck collar)
NODE12_OFF_Y = 0.0115  # Halo model +X (fwd)  -> node[12] local +Y
NODE12_OFF_Z = 0.0000  # Halo model +Y (left) -> node[12] local +Z
HELMET_EXTENT = 0.115  # Safe cube half-extent in node[12] local units (covers Security antenna)

# Exact `MP_COLOR_RGB` from `crates/pack-format/src/campaign.rs`
MP_COLOR_RGB = [
    (1.00, 0.14, 0.12),  # 0: Red
    (0.14, 0.38, 1.00),  # 1: Blue
    (0.18, 0.82, 0.24),  # 2: Green
    (0.98, 0.78, 0.14),  # 3: Gold
    (0.64, 0.20, 0.94),  # 4: Purple
    (0.12, 0.86, 0.92),  # 5: Cyan
    (1.00, 0.48, 0.08),  # 6: Orange
    (0.92, 0.94, 0.98),  # 7: White
]
OLIVE_RGB = (0.34, 0.42, 0.24)


def swizzle_8bit(linear: bytes, width: int, height: int) -> bytes:
    """Swizzle 8-bit indices into PSP GE 16B x 8R tile layout."""
    assert len(linear) == width * height and width % 16 == 0 and height % 8 == 0
    out = bytearray(len(linear))
    row_blocks = width // 16
    for y in range(height):
        by = y // 8
        ry = y % 8
        for x in range(width):
            bx = x // 16
            rx = x % 16
            out[(by * row_blocks + bx) * 128 + ry * 16 + rx] = linear[y * width + x]
    return bytes(out)


def pack_abgr(r: int, g: int, b: int, a: int = 255) -> bytes:
    r = max(0, min(255, r))
    g = max(0, min(255, g))
    b = max(0, min(255, b))
    return struct.pack("<BBBB", r, g, b, a)


def build_textures_and_cluts() -> tuple[bytes, bytes, bytes, bytes]:
    """Build shared 128x128 swizzled armor+trim+accent texture, 128x128 swizzled
    metallic gold visor texture, 9 armor CLUT palettes (0=olive, 1..8=MP colors),
    and 1 visor CLUT palette."""
    # ── Armor + Trim + Accent 128x128 indices ──────────────────────────────
    # Index ranges:
    #   0..128   -> armor plating ramp (tinted per MP_COLOR_RGB!)
    #   128..224 -> dark charcoal gunmetal / rubber / vents (neutral, untinted!)
    #   224..256 -> cool cyan / white optical LED accent (untinted!)
    armor_lin = bytearray(128 * 128)
    for y in range(128):
        for x in range(128):
            if y < 64:
                # Top half: armor plating (matches Blender V in [0.52..0.98] -> top half!)
                # Smooth subtle metallic variation matching stock `cyborg_armor` (no harsh stripes!)
                t = 1.0 - (y / 63.0)
                u01 = x / 127.0
                grain = 0.025 * math.sin(u01 * 18.0 * math.pi) * math.cos(t * 14.0 * math.pi)
                shade = 0.62 + 0.26 * t - 0.06 * abs(u01 - 0.5) + grain
                idx = max(0, min(127, int(round(shade * 127.0))))
                armor_lin[y * 128 + x] = idx
            elif x < 64:
                # Bottom-left: dark gunmetal charcoal / rubber / vents (matches Cyborg undersuit!)
                slat = 0.24 if ((y - 64) % 6) < 2 else 0.42
                idx = 128 + max(0, min(95, int(round(slat * 95.0))))
                armor_lin[y * 128 + x] = idx
            else:
                # Bottom-right: bright optical LED dot inside dark bezel
                lx, ly = x - 64, y - 64
                is_led = (12 <= lx <= 52) and (14 <= ly <= 48)
                armor_lin[y * 128 + x] = 248 if is_led else 142

    # 9 Armor CLUT palettes (index 0 = Olive, indices 1..=8 = MP_COLOR_RGB[0..8])
    # Calibrated to exact stock `cyborg_armor` luminance (p25=53, p50=92, p75=132) so
    # PSP GE hardware lighting & specular produce 1:1 matching color + shading with torso!
    armor_cluts = bytearray()
    for p_idx in range(9):
        for ci in range(256):
            if ci < 128:
                v = 34.0 + (ci / 127.0) * 98.0
                if p_idx == 0:
                    cr = int(v * (OLIVE_RGB[0] * 1.45 + 0.10))
                    cg = int(v * (OLIVE_RGB[1] * 1.45 + 0.10))
                    cb = int(v * (OLIVE_RGB[2] * 1.45 + 0.10))
                else:
                    rgb = MP_COLOR_RGB[p_idx - 1]
                    # Identical tint formula to `models.rs:1832` so head matches torso 1:1!
                    cr = int(v * (rgb[0] * 1.32 + 0.08))
                    cg = int(v * (rgb[1] * 1.32 + 0.08))
                    cb = int(v * (rgb[2] * 1.32 + 0.08))
                armor_cluts += pack_abgr(cr, cg, cb, 255)
            elif ci < 224:
                # Untinted neutral charcoal gunmetal / dark rubber (matches Cyborg undersuit!)
                t = (ci - 128) / 95.0
                gval = int(22 + t * 50)
                armor_cluts += pack_abgr(int(gval * 0.96), gval, int(gval * 1.05), 255)
            else:
                # Untinted pale cyan / white tactical sensor LED
                t = (ci - 224) / 31.0
                armor_cluts += pack_abgr(int(95 + t * 110), int(205 + t * 40), int(245 + t * 10), 255)

    # ── Dedicated Metallic Gold Visor 128x128 indices + CLUT ───────────────
    # Smooth, band-free gradient calibrated directly to stock `cyborg_visor` (`tex=29`):
    #   shadow=(114,82,23) -> mid=(228,169,45) -> highlight=(255,219,57)
    visor_lin = bytearray(128 * 128)
    for y in range(128):
        vv = y / 127.0
        for x in range(128):
            vu = x / 127.0
            # Gentle vertical dome gradient + subtle soft horizon reflection (no harsh banding!)
            dome = 0.72 - 0.34 * vv + 0.14 * math.cos((vu - 0.5) * math.pi)
            glint = 0.16 * math.exp(-((vv - 0.32) / 0.28) ** 2)
            val = max(0.0, min(1.0, dome + glint))
            visor_lin[y * 128 + x] = max(0, min(255, int(round(val * 255.0))))

    visor_clut = bytearray()
    for ci in range(256):
        t = ci / 255.0
        # Exact stock Halo CE `cyborg_visor` burnished amber-gold ramp (no washed-out white!)
        if t < 0.55:
            k = t / 0.55
            r = int(114 + k * (228 - 114))
            g = int(82 + k * (169 - 82))
            b = int(23 + k * (45 - 23))
        else:
            k = (t - 0.55) / 0.45
            r = int(228 + k * (255 - 228))
            g = int(169 + k * (219 - 169))
            b = int(45 + k * (57 - 45))
        visor_clut += pack_abgr(r, g, b, 255)

    return (
        swizzle_8bit(bytes(armor_lin), 128, 128),
        swizzle_8bit(bytes(visor_lin), 128, 128),
        bytes(armor_cluts),
        bytes(visor_clut),
    )


def parse_obj_split(obj_path: Path) -> tuple[list[tuple], list[tuple]]:
    """Parse an OBJ exported by Blender into (armor_tris, visor_tris), where each
    vertex is ((nx, ny, nz), (u, v), (x, y, z)) in Cyborg node[12] local space."""
    vs: list[tuple[float, float, float]] = []
    vts: list[tuple[float, float]] = []
    vns: list[tuple[float, float, float]] = []
    armor_verts: list[tuple] = []
    visor_verts: list[tuple] = []
    cur_is_visor = False

    def to_node12_pos(ox: float, oy: float, oz: float) -> tuple[float, float, float]:
        # Blender `wm.obj_export` writes Y-up, +Z-forward, +X-left (right-handed).
        # Cyclic permutation (oy, oz, ox) maps cleanly into Cyborg node[12] (+X=up, +Y=fwd, +Z=left)
        # with det = +1 (preserves CCW outward triangle winding!).
        x = (oy - 0.06) * HELMET_SCALE + NODE12_OFF_X
        y = (+oz) * HELMET_SCALE + NODE12_OFF_Y
        z = (+ox) * HELMET_SCALE + NODE12_OFF_Z
        return (x, y, z)

    def to_node12_norm(nx: float, ny: float, nz: float) -> tuple[float, float, float]:
        rx, ry, rz = ny, nz, nx
        ln = math.sqrt(rx * rx + ry * ry + rz * rz)
        if ln > 1e-6:
            rx, ry, rz = rx / ln, ry / ln, rz / ln
        return (rx, ry, rz)

    for raw in obj_path.read_text(encoding="utf-8").splitlines():
        line = raw.strip()
        if not line or line.startswith("#"):
            continue
        if line.startswith("v "):
            p = line.split()
            vs.append((float(p[1]), float(p[2]), float(p[3])))
        elif line.startswith("vt "):
            p = line.split()
            vts.append((float(p[1]), float(p[2])))
        elif line.startswith("vn "):
            p = line.split()
            vns.append((float(p[1]), float(p[2]), float(p[3])))
        elif line.startswith("usemtl "):
            mname = line.split(None, 1)[1].lower()
            cur_is_visor = "vis" in mname
        elif line.startswith("f "):
            toks = line.split()[1:]
            # Fan-triangulate and emit Clockwise winding to match `sceGuFrontFace(Clockwise)`!
            for i in range(1, len(toks) - 1):
                tri_toks = (toks[0], toks[i + 1], toks[i])
                dst = visor_verts if cur_is_visor else armor_verts
                for tok in tri_toks:
                    parts = tok.split("/")
                    vi = int(parts[0]) - 1
                    vti = int(parts[1]) - 1 if len(parts) > 1 and parts[1] else 0
                    vni = int(parts[2]) - 1 if len(parts) > 2 and parts[2] else 0
                    pos = to_node12_pos(*vs[vi])
                    uv = vts[vti] if vti < len(vts) else (0.5, 0.5)
                    nrm = to_node12_norm(*vns[vni]) if vni < len(vns) else (1.0, 0.0, 0.0)
                    # Flip V from Blender bottom-left to PSP top-left!
                    dst.append((pos, (uv[0], 1.0 - uv[1]), nrm))
    return smooth_vertex_normals(armor_verts, 68.0), smooth_vertex_normals(visor_verts, 180.0)


def smooth_vertex_normals(verts: list[tuple], crease_deg: float) -> list[tuple]:
    """Recompute silky area-weighted smooth vertex normals welded by 3D position
    (matching Halo CE Gouraud-shaded Cyborg smoothness on PSP GE!)."""
    cos_thresh = math.cos(math.radians(crease_deg))
    # 1. Compute geometric outward face normal (note CW winding -> cross(p2-p0, p1-p0) points outward!)
    tri_norms: list[tuple[float, float, float]] = []
    tri_areas: list[float] = []
    pos_map: dict[tuple[int, int, int], list[int]] = {}
    for ti in range(0, len(verts), 3):
        p0, p1, p2 = verts[ti][0], verts[ti + 1][0], verts[ti + 2][0]
        # CW winding: (p2 - p0) x (p1 - p0) is outward!
        ax, ay, az = p2[0] - p0[0], p2[1] - p0[1], p2[2] - p0[2]
        bx, by, bz = p1[0] - p0[0], p1[1] - p0[1], p1[2] - p0[2]
        cx = ay * bz - az * by
        cy = az * bx - ax * bz
        cz = ax * by - ay * bx
        ln = math.sqrt(cx * cx + cy * cy + cz * cz)
        if ln > 1e-10:
            fn = (cx / ln, cy / ln, cz / ln)
        else:
            fn = verts[ti][2]
        tri_norms.append(fn)
        tri_areas.append(max(ln, 1e-8))
        for k in range(3):
            p = verts[ti + k][0]
            key = (int(round(p[0] * 10000)), int(round(p[1] * 10000)), int(round(p[2] * 10000)))
            pos_map.setdefault(key, []).append(ti // 3)

    # 2. Average incident triangle normals within crease_deg for every triangle corner
    out: list[tuple] = []
    for ti in range(0, len(verts), 3):
        t_idx = ti // 3
        fn = tri_norms[t_idx]
        for k in range(3):
            pos, uv, _old_n = verts[ti + k]
            key = (int(round(pos[0] * 10000)), int(round(pos[1] * 10000)), int(round(pos[2] * 10000)))
            sx = sy = sz = 0.0
            for nb in pos_map[key]:
                nn = tri_norms[nb]
                dot = fn[0] * nn[0] + fn[1] * nn[1] + fn[2] * nn[2]
                if dot >= cos_thresh:
                    w = tri_areas[nb]
                    sx += nn[0] * w
                    sy += nn[1] * w
                    sz += nn[2] * w
            ln = math.sqrt(sx * sx + sy * sy + sz * sz)
            if ln > 1e-8:
                sn = (sx / ln, sy / ln, sz / ln)
            else:
                sn = fn
            out.append((pos, uv, sn))
    return out


def pack_lit_verts(verts: list[tuple]) -> bytes:
    """Pack into native 16-byte PSP `PackLitVertex`:
      i16 u, i16 v, u16 color565, i8 nx, i8 ny, i8 nz, u8 pad, i16 x, i16 y, i16 z
    Matches `sceGuTexScale(32.0, 32.0)` (so u=1.0 -> 1024; 1024/32767 * 32.0 = 1.0!).
    """
    out = bytearray()
    for (px, py, pz), (u, v), (nx, ny, nz) in verts:
        qu = max(-32767, min(32767, int(round(u * 1024.0))))
        qv = max(-32767, min(32767, int(round(v * 1024.0))))
        col565 = 0xFFFF
        qnx = max(-127, min(127, int(round(nx * 127.0))))
        qny = max(-127, min(127, int(round(ny * 127.0))))
        qnz = max(-127, min(127, int(round(nz * 127.0))))
        qx = max(-32767, min(32767, int(round((px / HELMET_EXTENT) * 32767.0))))
        qy = max(-32767, min(32767, int(round((py / HELMET_EXTENT) * 32767.0))))
        qz = max(-32767, min(32767, int(round((pz / HELMET_EXTENT) * 32767.0))))
        out += struct.pack("<hhHbbbBhhh", qu, qv, col565, qnx, qny, qnz, 0, qx, qy, qz)
    return bytes(out)


def align16(buf: bytearray) -> int:
    while len(buf) % 16 != 0:
        buf.append(0)
    return len(buf)


def main() -> int:
    src_dir = Path(sys.argv[1]) if len(sys.argv) > 1 else DEFAULT_SRC
    out_path = Path(sys.argv[2]) if len(sys.argv) > 2 else DEFAULT_OUT
    out_path.parent.mkdir(parents=True, exist_ok=True)

    armor_tex, visor_tex, armor_cluts, visor_clut = build_textures_and_cluts()
    buf = bytearray(64)  # Reserve 64B header

    entries_off = align16(buf)
    buf.extend(bytes(len(HELMET_SLUGS) * 16))

    armor_tex_off = align16(buf)
    buf.extend(armor_tex)

    visor_tex_off = align16(buf)
    buf.extend(visor_tex)

    armor_cluts_off = align16(buf)
    buf.extend(armor_cluts)

    visor_clut_off = align16(buf)
    buf.extend(visor_clut)

    entries_raw = bytearray()
    total_tris = 0
    for idx, slug in enumerate(HELMET_SLUGS, start=1):
        obj_p = src_dir / f"{slug}_v4.obj"
        if not obj_p.is_file():
            raise FileNotFoundError(f"Missing helmet OBJ: {obj_p}")
        av, vv = parse_obj_split(obj_p)
        # Sanity check all vertices fit cleanly inside HELMET_EXTENT
        all_p = [p for (p, _, _) in av + vv]
        max_abs = max(max(abs(c) for c in p) for p in all_p)
        assert max_abs <= HELMET_EXTENT * 0.99, f"{slug} exceeds HELMET_EXTENT={HELMET_EXTENT}: {max_abs:.4f}"

        av_off = align16(buf)
        buf.extend(pack_lit_verts(av))
        vv_off = align16(buf)
        buf.extend(pack_lit_verts(vv))

        entries_raw += struct.pack("<IIII", av_off, len(av), vv_off, len(vv))
        tris = (len(av) + len(vv)) // 3
        total_tris += tris
        print(f"  [{idx}] {slug:10s}: armor={len(av)//3:3d} tris, visor={len(vv)//3:3d} tris (total={tris}, max_coord={max_abs:.4f})")

    align16(buf)
    buf[entries_off : entries_off + len(entries_raw)] = entries_raw
    hdr = struct.pack(
        "<4sIIfIIIII7I",
        b"HLM1",
        1,
        len(HELMET_SLUGS),
        HELMET_EXTENT,
        armor_tex_off,
        visor_tex_off,
        armor_cluts_off,
        visor_clut_off,
        entries_off,
        0, 0, 0, 0, 0, 0, 0,
    )
    assert len(hdr) == 64
    buf[0:64] = hdr
    out_path.write_bytes(buf)
    print(f"Wrote {out_path} ({len(buf):,} bytes, {len(buf)/1024:.1f} KB, {total_tris} total tris)")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
