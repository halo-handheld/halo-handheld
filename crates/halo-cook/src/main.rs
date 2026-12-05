use halo_cook::{cook_bsp_with_pathfinding, shared_pack::cook_shared_pack, CookOptions};
use pack_format::ViewConfig;
use halo_tags::{ai::{extract_encounters, extract_pathfinding}, HaloMap};
use std::{env, fs, path::Path, process};

fn main() {
    let args: Vec<String> = env::args().skip(1).collect();
    if args.is_empty() {
        eprintln!("Usage: halo-cook <map_file> [--out <dir>] [--bsp <index>] [--no-split]");
        process::exit(2);
    }

    let mut map_path = None;
    let mut out_dir = None;
    let mut bsp_index: Option<usize> = None;
    let mut opts = CookOptions::default();

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--out" => {
                i += 1;
                out_dir = args.get(i).cloned();
            }
            "--bsp" => {
                i += 1;
                bsp_index = args.get(i).and_then(|s| s.parse().ok());
            }
            "--no-split" => opts.split_edges = false,
            p if !p.starts_with("--") => map_path = Some(p.to_string()),
            other => {
                eprintln!("Unknown arg: {}", other);
                process::exit(2);
            }
        }
        i += 1;
    }

    let map_path = map_path.expect("missing map path");
    let map = HaloMap::open(&map_path).unwrap_or_else(|e| {
        eprintln!("Failed to open {}: {}", map_path, e);
        process::exit(1);
    });

    println!(
        "Map: {} (build {}, Xbox v{}, {} tags)",
        map.header.name,
        map.header.build,
        map.header.version,
        map.tags.len()
    );
    println!("Tag-list SHA-256: {}", map.tag_list_sha256());
    if let Some((pos, facing)) = map.player_start() {
        opts.spawn_pos = pos;
        opts.spawn_facing = facing;
        println!("Player start: ({:.2}, {:.2}, {:.2}) facing={:.3} rad", pos[0], pos[1], pos[2], facing);
    }
    opts.view_config = match map.header.name.as_str() {
        "a10" => ViewConfig::PILLAR_OF_AUTUMN,
        "a30" => ViewConfig::HALO_OUTDOOR,
        "b30" => ViewConfig::SILENT_CARTOGRAPHER_OUTDOOR,
        _ => ViewConfig::PILLAR_OF_AUTUMN,
    };

    let bsps = map.extract_bsps().unwrap_or_else(|e| {
        eprintln!("Failed to extract BSPs: {}", e);
        process::exit(1);
    });

    for b in &bsps {
        println!(
            "  BSP[{}] {} | tris={} clusters={} portals={} area={:.1} m^2 | bounds=({:.1}..{:.1}, {:.1}..{:.1}, {:.1}..{:.1})",
            b.index,
            b.name,
            b.surfaces.len(),
            b.clusters.len(),
            b.portal_count,
            b.ground_area,
            b.bounds_min[0], b.bounds_max[0],
            b.bounds_min[1], b.bounds_max[1],
            b.bounds_min[2], b.bounds_max[2],
        );
    }

    let encounters = extract_encounters(&map, &bsps).unwrap_or_else(|e| {
        eprintln!("Warning: encounter extraction failed: {}", e);
        halo_tags::ai::ScenarioEncounters { encounters: Vec::new() }
    });
    if !encounters.encounters.is_empty() {
        let largest = encounters.encounters.iter().max_by_key(|e| e.total_actors);
        println!(
            "Encounter Report ({} encounters; largest: {} with {} actors):",
            encounters.encounters.len(),
            largest.map(|e| e.name.as_str()).unwrap_or("-"),
            largest.map(|e| e.total_actors).unwrap_or(0),
        );
        for (ei, e) in encounters.encounters.iter().enumerate() {
            if e.total_actors > 0 || !e.firing_positions.is_empty() {
                println!(
                    "    enc[{:2}] {:22} bsp={:2} actors={:2} squads={:2} firing_pos={:3}",
                    ei, e.name, e.bsp_index, e.total_actors, e.squads.len(), e.firing_positions.len()
                );
            }
        }
    }

    if let Some(dir) = out_dir {
        fs::create_dir_all(&dir).unwrap();
        let targets: Vec<usize> = match bsp_index {
            Some(idx) => vec![idx],
            None => {
                // Default: largest ground-area BSP (Step 1.2/1.3: outdoor section of b30)
                let best = bsps
                    .iter()
                    .max_by(|a, b| a.ground_area.total_cmp(&b.ground_area))
                    .map(|b| b.index)
                    .unwrap_or(0);
                vec![best]
            }
        };
        for bi in targets {
            let bsp = &bsps[bi];
            let pf = extract_pathfinding(&map, bi).ok();
            let (pack, stats) = cook_bsp_with_pathfinding(bsp, &opts, pf.as_ref()).unwrap_or_else(|e| {
                eprintln!("Cook failed for BSP {}: {}", bi, e);
                process::exit(1);
            });
            let out_path = Path::new(&dir).join(format!("bsp{}.hpak", bi));
            fs::write(&out_path, &pack).unwrap();
            let mb = stats.pack_bytes as f64 / (1024.0 * 1024.0);
            println!(
                "Cooked {} -> {} ({:.2} MB / 9.00 MB slot) | clusters={} far_tiles={} ({} KB) | tris={} -> {} (+{:.2}%) | col_tris={} | nav_nodes={} ({} KB) | textures={} ({} KB VRAM, mean_err={:.2}/255)",
                stats.bsp_name,
                out_path.display(),
                mb,
                stats.clusters,
                stats.far_tile_count,
                stats.far_terrain_bytes / 1024,
                stats.input_triangles,
                stats.output_triangles,
                stats.added_triangle_pct,
                stats.collision_tris,
                stats.nav_nodes,
                stats.pathfinding_bytes / 1024,
                stats.texture_count,
                stats.texture_vram_bytes / 1024,
                stats.mean_palette_err,
            );
            if stats.pack_bytes > 9 * 1024 * 1024 {
                eprintln!("WARNING: pack exceeds 9 MB level section slot!");
                process::exit(1);
            }
        }
        // Step 3.1: Also cook mission shared pack (FP weapons, grenades, characters)
        let (sh_buf, sh_stats) = cook_shared_pack(&map, Some(&encounters));
        let sh_path = Path::new(&dir).join("shared.hpak");
        fs::write(&sh_path, &sh_buf).unwrap();
        println!(
            "Cooked shared pack -> {} ({:.1} KB / 10 MB row) | models={} textures={} ({} KB VRAM) | encounters={} squads={} firing_pos={}",
            sh_path.display(),
            sh_stats.pack_bytes as f64 / 1024.0,
            sh_stats.model_count,
            sh_stats.texture_count,
            sh_stats.texture_vram_bytes / 1024,
            sh_stats.encounter_count,
            sh_stats.squad_count,
            sh_stats.firing_pos_count,
        );
        for (name, parts, tris) in &sh_stats.model_summary {
            println!("    model {:38} parts={:2} (<=8 bones) tris={}", name, parts, tris);
        }
    }
}
