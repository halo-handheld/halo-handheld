//! Offline non-indexed `GuPrimitive::TriangleStrip` builder for PSP GE.
//!
//! The PSP Graphics Engine has no post-transform vertex cache for indexed triangles, so
//! `GuPrimitive::Triangles` transforms 3 vertices per triangle. Stitched non-indexed
//! `GuPrimitive::TriangleStrip` reuses the previous 2 transformed vertices in hardware,
//! reducing GE T&L vertex transforms and vertex-buffer DMA traffic by ~35-55%.

use pack_format::PackVertex;
use std::collections::HashMap;

#[inline]
fn vert_key(v: &PackVertex) -> [u16; 6] {
    [
        v.u as u16,
        v.v as u16,
        v.color565,
        v.x as u16,
        v.y as u16,
        v.z as u16,
    ]
}

/// Convert a batch of quantized `PackVertex` triangles into a single stitched non-indexed
/// `GuPrimitive::TriangleStrip` preserving exact winding order for every non-degenerate triangle.
/// Returns `Some(strip_verts)` ONLY when the strip saves at least 4 vertices vs raw `Triangles`.
pub fn stripify_pack_verts(tri_verts: &[PackVertex]) -> Option<Vec<PackVertex>> {
    let n_tris = tri_verts.len() / 3;
    if n_tris < 3 {
        return None;
    }

    // 1. Deduplicate identical quantized vertices (position + UV + RGB565 must all match).
    let mut uniq: Vec<PackVertex> = Vec::with_capacity(n_tris + 4);
    let mut vmap: HashMap<[u16; 6], u32> = HashMap::with_capacity(n_tris + 4);
    let mut tris: Vec<[u32; 3]> = Vec::with_capacity(n_tris);
    for ch in tri_verts.chunks_exact(3) {
        let mut ids = [0u32; 3];
        for (k, v) in ch.iter().enumerate() {
            let key = vert_key(v);
            let id = *vmap.entry(key).or_insert_with(|| {
                let idx = uniq.len() as u32;
                uniq.push(*v);
                idx
            });
            ids[k] = id;
        }
        // Drop already-degenerate triangles (zero area).
        if ids[0] == ids[1] || ids[1] == ids[2] || ids[0] == ids[2] {
            continue;
        }
        tris.push(ids);
    }
    if tris.len() < 3 {
        return None;
    }

    // 2. Build directed half-edge map: edge `(a, b)` -> list of `(tri_idx, third_vert)`.
    let mut edge_map: HashMap<(u32, u32), Vec<(usize, u32)>> = HashMap::with_capacity(tris.len() * 3);
    for (ti, &[a, b, c]) in tris.iter().enumerate() {
        edge_map.entry((a, b)).or_default().push((ti, c));
        edge_map.entry((b, c)).or_default().push((ti, a));
        edge_map.entry((c, a)).or_default().push((ti, b));
    }

    // 3. Compute initial neighbor count (reverse-edge adjacency) so we seed from boundary corners.
    let mut degree = vec![0u16; tris.len()];
    for (ti, &[a, b, c]) in tris.iter().enumerate() {
        let mut d = 0u16;
        for rev in [(b, a), (c, b), (a, c)] {
            if let Some(list) = edge_map.get(&rev) {
                if list.iter().any(|&(nti, _)| nti != ti) {
                    d += 1;
                }
            }
        }
        degree[ti] = d;
    }

    let mut order: Vec<usize> = (0..tris.len()).collect();
    order.sort_by_key(|&ti| degree[ti]);

    let mut used = vec![false; tris.len()];
    let mut stitched: Vec<u32> = Vec::with_capacity(tris.len() * 2);
    let mut strip: Vec<u32> = Vec::with_capacity(64);

    let pick_next = |want: (u32, u32), used: &[bool], degree: &[u16]| -> Option<(usize, u32)> {
        let list = edge_map.get(&want)?;
        let mut best: Option<(usize, u32, u16)> = None;
        for &(nti, third) in list {
            if used[nti] {
                continue;
            }
            let d = degree[nti];
            if best.map_or(true, |(_, _, bd)| d < bd) {
                best = Some((nti, third, d));
            }
        }
        best.map(|(nti, third, _)| (nti, third))
    };

    for seed in order {
        if used[seed] {
            continue;
        }
        used[seed] = true;
        let [a, b, c] = tris[seed];
        // Try all 3 cyclic rotations of the seed triangle to find one with a continuation across `(v1, v2)`.
        let rots = [[a, b, c], [b, c, a], [c, a, b]];
        let mut chosen = rots[0];
        let mut best_deg = u16::MAX;
        for rot in rots {
            // Next triangle (ni = 1, odd) needs directed edge `(rot[2], rot[1])`.
            if let Some((nti, _)) = pick_next((rot[2], rot[1]), &used, &degree) {
                if degree[nti] < best_deg {
                    best_deg = degree[nti];
                    chosen = rot;
                }
            }
        }

        strip.clear();
        strip.extend_from_slice(&chosen);

        loop {
            let k = strip.len();
            let ni = k - 2; // parity of the triangle about to be appended
            let p = strip[k - 2];
            let q = strip[k - 1];
            let want = if (ni & 1) == 1 { (q, p) } else { (p, q) };
            if let Some((nti, r)) = pick_next(want, &used, &degree) {
                used[nti] = true;
                strip.push(r);
                continue;
            }
            // No direct edge continuation across `(p, q)`: try a 2-vert degenerate turn onto the
            // other outgoing edge `(a, q)` of the last triangle (cheaper than breaking the strip!).
            let a = strip[k - 3];
            let turn_want = if (ni & 1) == 1 { (a, q) } else { (q, a) };
            if let Some((nti, r)) = pick_next(turn_want, &used, &degree) {
                used[nti] = true;
                strip.push(q);
                strip.push(a);
                strip.push(r);
                continue;
            }
            break;
        }

        // Stitch onto `stitched` with guaranteed EVEN start index for `strip[0]` and zero non-degenerate bridge tris.
        if stitched.is_empty() {
            stitched.extend_from_slice(&strip);
        } else {
            let prev_last = *stitched.last().unwrap();
            let first = strip[0];
            if (stitched.len() & 1) == 1 {
                stitched.push(prev_last);
            }
            stitched.push(prev_last);
            stitched.push(first);
            stitched.extend_from_slice(&strip);
        }
    }

    if stitched.len() + 3 < tri_verts.len() {
        Some(stitched.into_iter().map(|id| uniq[id as usize]).collect())
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn canonical_tri(tri: [PackVertex; 3]) -> [[u16; 6]; 3] {
        let k = [vert_key(&tri[0]), vert_key(&tri[1]), vert_key(&tri[2])];
        // Preserve cyclic winding order (rotate smallest vertex key to index 0)
        let r0 = [k[0], k[1], k[2]];
        let r1 = [k[1], k[2], k[0]];
        let r2 = [k[2], k[0], k[1]];
        r0.min(r1).min(r2)
    }

    fn unpack_strip_tris(strip: &[PackVertex]) -> Vec<[[u16; 6]; 3]> {
        let mut out = Vec::new();
        for i in 0..strip.len().saturating_sub(2) {
            let (a, b, c) = if (i & 1) == 0 {
                (strip[i], strip[i + 1], strip[i + 2])
            } else {
                (strip[i + 1], strip[i], strip[i + 2])
            };
            let ka = vert_key(&a);
            let kb = vert_key(&b);
            let kc = vert_key(&c);
            if ka == kb || kb == kc || ka == kc {
                continue; // hardware degenerate bridge triangle
            }
            out.push(canonical_tri([a, b, c]));
        }
        out
    }

    fn make_vert(x: i16, y: i16) -> PackVertex {
        PackVertex { u: x * 64, v: y * 64, color565: 0xFFFF, x: x * 100, y: y * 100, z: 0 }
    }

    #[test]
    fn stripify_terrain_grid_preserves_exact_winding_and_halves_verts() {
        let mut verts = Vec::new();
        for y in 0..8i16 {
            for x in 0..8i16 {
                let v00 = make_vert(x, y);
                let v10 = make_vert(x + 1, y);
                let v01 = make_vert(x, y + 1);
                let v11 = make_vert(x + 1, y + 1);
                verts.extend_from_slice(&[v00, v10, v01]);
                verts.extend_from_slice(&[v10, v11, v01]);
            }
        }
        let strip = stripify_pack_verts(&verts).expect("grid should compress to strip");
        assert!(
            strip.len() * 100 <= verts.len() * 55,
            "expected >=45% vertex reduction, got {} -> {}",
            verts.len(),
            strip.len()
        );
        let mut expected: Vec<_> = verts
            .chunks_exact(3)
            .map(|c| canonical_tri([c[0], c[1], c[2]]))
            .collect();
        let mut actual = unpack_strip_tris(&strip);
        expected.sort();
        actual.sort();
        assert_eq!(actual, expected);
    }

    #[test]
    fn stripify_disconnected_islands_and_odd_strips_match_1_to_1() {
        let mut verts = Vec::new();
        // Island 1: 3-tri strip `[a, b, c, d, e]` (length 5 -> ODD!)
        let a = make_vert(0, 0);
        let b = make_vert(1, 0);
        let c = make_vert(0, 1);
        let d = make_vert(1, 1);
        let e = make_vert(0, 2);
        verts.extend_from_slice(&[a, b, c, c, b, d, c, d, e]);
        // Island 2: 2-tri quad (length 4 -> EVEN!)
        let p = make_vert(10, 0);
        let q = make_vert(11, 0);
        let r = make_vert(10, 1);
        let s = make_vert(11, 1);
        verts.extend_from_slice(&[p, q, r, r, q, s]);
        // Island 3: isolated singleton triangle (length 3 -> ODD!)
        let u = make_vert(20, 0);
        let v = make_vert(21, 0);
        let w = make_vert(20, 1);
        verts.extend_from_slice(&[u, v, w]);
        // Island 4: 6-tri strip (length 8 -> EVEN!)
        let g0 = make_vert(30, 0);
        let g1 = make_vert(31, 0);
        let g2 = make_vert(30, 1);
        let g3 = make_vert(31, 1);
        let g4 = make_vert(30, 2);
        let g5 = make_vert(31, 2);
        let g6 = make_vert(30, 3);
        let g7 = make_vert(31, 3);
        verts.extend_from_slice(&[
            g0, g1, g2, g2, g1, g3, g2, g3, g4, g4, g3, g5, g4, g5, g6, g6, g5, g7,
        ]);

        let strip = stripify_pack_verts(&verts).expect("multi-island should compress");
        let mut expected: Vec<_> = verts
            .chunks_exact(3)
            .map(|c| canonical_tri([c[0], c[1], c[2]]))
            .collect();
        let mut actual = unpack_strip_tris(&strip);
        expected.sort();
        actual.sort();
        assert_eq!(actual, expected);
    }

    #[test]
    fn stripify_fan_and_turns_preserve_exact_winding() {
        // 8-triangle radial fan around a center vertex (forces degenerate turns!)
        let center = make_vert(5, 5);
        let ring = [
            make_vert(6, 5), make_vert(6, 6), make_vert(5, 6), make_vert(4, 6),
            make_vert(4, 5), make_vert(4, 4), make_vert(5, 4), make_vert(6, 4),
        ];
        let mut verts = Vec::new();
        for i in 0..8 {
            verts.extend_from_slice(&[center, ring[i], ring[(i + 1) % 8]]);
        }
        // Plus an attached quad off ring[0]..ring[1]
        let ext = make_vert(7, 6);
        verts.extend_from_slice(&[ring[1], ring[0], ext]);
        let strip = stripify_pack_verts(&verts).expect("fan + quad should compress");
        let mut expected: Vec<_> = verts
            .chunks_exact(3)
            .map(|c| canonical_tri([c[0], c[1], c[2]]))
            .collect();
        let mut actual = unpack_strip_tris(&strip);
        expected.sort();
        actual.sort();
        assert_eq!(actual, expected);
    }
}
