//! Opt-in checks for the freshly cooked retail packs. Set HALO_TEST_PACKS
//! to the directory that contains a10/ and a30/.
use pack_format::prop_pack::*;
use std::{fs, path::PathBuf};

#[test]
fn hangar_and_bridge_have_distinct_full_rate_cycles() {
    let Some(dir) = std::env::var_os("HALO_TEST_PACKS") else { return };
    let bytes = fs::read(PathBuf::from(dir).join("a10/props.hpak")).unwrap();
    let hdr = parse_prop_header(&bytes).unwrap();
    let models = prop_models(&bytes, hdr);
    let placements = prop_placements(&bytes, hdr);
    let names = prop_names(&bytes, hdr);
    let named_model = |name: &str| {
        let id = names.iter().position(|n| {
            let end = n.name.iter().position(|&c| c == 0).unwrap_or(n.name.len());
            n.name[..end].eq_ignore_ascii_case(name.as_bytes())
        }).unwrap();
        let pl = placements.iter().find(|p| p.name_index == id as i16).unwrap();
        &models[pl.model_index as usize]
    };
    for (name, run, samples, milliworld) in [
        ("keyes_x10", false, 32, 500),
        ("johnson", false, 30, 423),
        ("grunt_1", true, 20, 1400),
    ] {
        let m = named_model(name);
        let gait = prop_gait(&bytes, m, run);
        assert_eq!(gait.len(), samples, "{name}");
        assert_eq!(gait.last().unwrap().root_pos[0], milliworld, "{name}");
        assert!(gait.windows(2).any(|p| p[0].limb_quat[7..] != p[1].limb_quat[7..]));
        let mut old = *m;
        old.motion_page = 0;
        assert!(prop_gait(&bytes, &old, run).is_empty());
        let truncated = &bytes[..usize::from(m.motion_page) * 256 + 1];
        assert!(prop_gait(truncated, m, run).is_empty());
    }
}

type Vec3 = [f32; 3];

fn sub(a: Vec3, b: Vec3) -> Vec3 {
    core::array::from_fn(|i| a[i] - b[i])
}

fn cross(a: Vec3, b: Vec3) -> Vec3 {
    [a[1]*b[2]-a[2]*b[1], a[2]*b[0]-a[0]*b[2], a[0]*b[1]-a[1]*b[0]]
}

fn dot(a: Vec3, b: Vec3) -> f32 {
    a[0]*b[0] + a[1]*b[1] + a[2]*b[2]
}

// Möller–Trumbore with an unnormalized ray. Its parameter is camera depth.
fn hit(dir: Vec3, [a, b, c]: [Vec3; 3]) -> Option<f32> {
    let e = sub(b, a);
    let f = sub(c, a);
    let p = cross(dir, f);
    let det = dot(e, p);
    if det.abs() < 1e-9 { return None; }
    let t = sub([0.; 3], a);
    let u = dot(t, p) / det;
    if !(0.0..=1.0).contains(&u) { return None; }
    let q = cross(t, e);
    let v = dot(dir, q) / det;
    if v < 0.0 || v + u > 1.0 { return None; }
    let depth = dot(f, q) / det;
    (depth > 0.).then_some(depth)
}

#[test]
fn bridge_horizon_survives_sky_clip() {
    let Some(dir) = std::env::var_os("HALO_TEST_PACKS") else { return };
    let bytes = fs::read(PathBuf::from(dir).join("a30/props.hpak")).unwrap();
    let hdr = parse_prop_header(&bytes).unwrap();
    let sky = prop_placements(&bytes, hdr).iter()
        .find(|p| p.kind == PROP_KIND_SKY && p.subtype == 0).unwrap();
    let model = &prop_models(&bytes, hdr)[sky.model_index as usize];
    // a30_bridge_unload, looking down the log after landing.
    let eye = [23.951, -97.585, 58.73];
    let (center, scale) = sky_transform(eye, model);
    let (s, c) = 3.169f32.sin_cos();
    for (x, y) in [(80., 195.), (80., 227.), (130., 200.)] {
        let h = (x - 240.) * 0.63707 / 136.;
        let d = [c + s*h, s - c*h, (136. - y)*0.63707 / 136.];
        let mut nearest = f32::MAX;
        for part in prop_parts(&bytes, model) {
            for tri in prop_verts(&bytes, part).chunks_exact(3) {
                let points = core::array::from_fn(|i| {
                    let v = tri[i];
                    let q = [v.x, v.y, v.z];
                    core::array::from_fn(|k| center[k] - eye[k] + q[k] as f32 * scale[k] / 32768.)
                });
                if let Some(depth) = hit(d, points) {
                    nearest = nearest.min(depth);
                }
            }
        }
        assert!(nearest > OUTDOOR_SKY_NEAR + SKY_CLIP_MARGIN && nearest < 0.48,
                "expected a horizon layer inside the world clip at {x},{y}, got {nearest}");
    }
}
