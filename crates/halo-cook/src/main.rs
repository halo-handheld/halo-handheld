use halo_cook::{audio::{cook_firefight_audio, cook_firefight_spark_audio, cook_mission_audio_with_extra, cook_ui_audio_with_mp}, cook_bsp_with_pathfinding, shared_pack::{cook_firefight_shared_pack, cook_firefight_spark_shared_pack, cook_shared_pack_with_extra}, fp_pack::cook_fp_weapons_pack, hud_pack::cook_hud_pack_with_extras, prop_pack::{cook_firefight_props_pack, cook_props_pack, dump_gameplay_report}, script_pack::cook_scripts_pack, ui_pack::cook_ui_pack, CookOptions};
use pack_format::ViewConfig;
use halo_tags::{ai::{extract_encounters, extract_pathfinding}, script::{extract_scenario_scripts, ScriptFuncStatus}, HaloMap};
use std::{env, fs, path::Path, process};

fn main() {
    let args: Vec<String> = env::args().skip(1).collect();
    if args.is_empty() {
        eprintln!("Usage: halo-cook <map_file> [--out <dir>] [--bsp <index>] [--no-split]");
        eprintln!("       halo-cook --wizard [--no-open] [--port <port>]");
        eprintln!("       halo-cook --extract-iso <file.iso> --out <dir> [--maps a,b,c]");
        process::exit(2);
    }

    if args[0] == "--wizard" {
        let mut no_open = false;
        let mut port: u16 = 0;
        let mut j = 1;
        while j < args.len() {
            match args[j].as_str() {
                "--no-open" => no_open = true,
                "--port" => {
                    j += 1;
                    port = args.get(j).and_then(|s| s.parse().ok()).unwrap_or(0);
                }
                other => {
                    eprintln!("Unknown --wizard arg: {}", other);
                    process::exit(2);
                }
            }
            j += 1;
        }
        process::exit(halo_cook::wizard::run_wizard(no_open, port));
    }

    if args[0] == "--extract-iso" {
        let Some(iso_arg) = args.get(1) else {
            eprintln!("Usage: halo-cook --extract-iso <file.iso> --out <dir> [--maps a,b,c]");
            process::exit(2);
        };
        let mut ext_out = Path::new("extracted_maps").to_path_buf();
        let mut filter_maps: Option<Vec<String>> = None;
        let mut j = 2;
        while j < args.len() {
            match args[j].as_str() {
                "--out" => {
                    j += 1;
                    if let Some(d) = args.get(j) {
                        ext_out = Path::new(d).to_path_buf();
                    }
                }
                "--maps" => {
                    j += 1;
                    if let Some(list) = args.get(j) {
                        filter_maps = Some(
                            list.split(',')
                                .map(|s| s.trim().to_ascii_lowercase())
                                .filter(|s| !s.is_empty())
                                .collect(),
                        );
                    }
                }
                other => {
                    eprintln!("Unknown --extract-iso arg: {}", other);
                    process::exit(2);
                }
            }
            j += 1;
        }
        let mut reader = halo_cook::xiso::XisoReader::open(Path::new(iso_arg)).unwrap_or_else(|e| {
            eprintln!("ISO error: {}", e);
            process::exit(1);
        });
        println!("Opened Xbox ISO (partition base 0x{:X})", reader.partition_base());
        let entries = reader.list_maps().unwrap_or_else(|e| {
            eprintln!("ISO list failed: {}", e);
            process::exit(1);
        });
        let mut extracted = 0usize;
        for entry in entries {
            let Some(stem) = entry.map_stem() else { continue };
            if let Some(ref flt) = filter_maps {
                if !flt.iter().any(|k| k == &stem) {
                    continue;
                }
            }
            let dest = ext_out.join(&entry.name);
            reader.extract_file(&entry, &dest).unwrap_or_else(|e| {
                eprintln!("Extract failed for {}: {}", entry.path, e);
                process::exit(1);
            });
            println!("  Extracted {} -> {} ({:.1} MB)", entry.path, dest.display(), entry.size as f64 / (1024.0 * 1024.0));
            extracted += 1;
        }
        println!("Done — extracted {} .map file(s) into {}", extracted, ext_out.display());
        return;
    }

    let mut map_path = None;
    let mut out_dir = None;
    let mut bsp_index: Option<usize> = None;
    let mut all_gameplay_bsps = false;
    let mut audio_only = false;
    let mut shared_only = false;
    let mut hud_only = false;
    let mut fp_only = false;
    let mut props_only = false;
    let mut scripts_only = false;
    let mut dump_gameplay = false;
    let mut firefight_halo = false;
    let mut firefight_spark = false;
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
            "--all-bsps" => all_gameplay_bsps = true,
            "--audio-only" => audio_only = true,
            "--shared-only" => shared_only = true,
            "--hud" => hud_only = true,
            "--fp" => fp_only = true,
            "--props" => props_only = true,
            "--scripts" => scripts_only = true,
            "--dump-gameplay" => dump_gameplay = true,
            "--firefight-halo" => firefight_halo = true,
            "--firefight-spark" => firefight_spark = true,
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
    opts.view_config = pack_format::campaign::mission_by_code(&map.header.name)
        .map(|m| m.default_view)
        .unwrap_or(ViewConfig::PILLAR_OF_AUTUMN);

    // Phase 10C: Cook unified Master Chief FP hands + weapon skeletal pack (`fp_weapons.hpak`)
    if firefight_halo {
        let out_dir = out_dir.unwrap_or_else(|| "ff_halo".to_string());
        fs::create_dir_all(&out_dir).expect("create ff_halo out dir");

        // Visual terrain slice keeps surrounding valley hills seamless (zero sky-gap edges behind barriers),
        // while collision & navmesh stay tightly clipped around the [-25..35, 13.5..66.5] containment bowl!
        let bsp_slice = ([-66.0f32, 64.0], [-14.0f32, 96.0]);
        let col_slice = ([-30.0f32, 40.0], [9.0f32, 71.0]);
        let prop_slice = ([-46.0f32, 54.0], [-2.0f32, 84.0]);

        let bsps = map.extract_bsps().expect("extract a30 bsps");
        let pf = extract_pathfinding(&map, 0);
        let mut ff_opts = CookOptions::default();
        ff_opts.spawn_pos = [4.80, 34.50, 63.95];
        ff_opts.spawn_facing = 2.75;
        ff_opts.view_config = ViewConfig::HALO_OUTDOOR;
        ff_opts.slice_xy = Some(bsp_slice);
        ff_opts.col_slice_xy = Some(col_slice);

        let (mut bsp_bytes, bsp_st) = cook_bsp_with_pathfinding(&bsps[0], &ff_opts, pf.ok().as_ref())
            .expect("cook sliced ff_halo bsp0");
        // Append verified 4-player co-op Forerunner fort deck starts (`SLYR` MP08 tail)
        // so `halo-server` and online clients can host/join 4P Co-op Firefight (`COVENANT FIREFIGHT`).
        let ff_starts = [
            pack_format::campaign::SlayerStart { position: [4.80, 34.50, 64.05], facing: 2.75 },
            pack_format::campaign::SlayerStart { position: [6.60, 35.80, 64.05], facing: 2.75 },
            pack_format::campaign::SlayerStart { position: [6.40, 33.10, 64.05], facing: 2.75 },
            pack_format::campaign::SlayerStart { position: [8.40, 34.60, 64.05], facing: 2.75 },
        ];
        let ff_tail = pack_format::slayer::encode(
            pack_format::campaign::FIREFIGHT_HALO_MISSION_ID,
            &bsp_bytes,
            &ff_starts,
        )
        .expect("encode ff_halo co-op SLYR tail");
        bsp_bytes.extend_from_slice(&ff_tail);
        let bsp_path = Path::new(&out_dir).join("bsp0.hpak");
        fs::write(&bsp_path, &bsp_bytes).expect("write ff_halo bsp0.hpak");
        println!(
            "Cooked Firefight BSP -> {} ({:.1} KB) | clusters={} tris={}->{} col={} nav={} tex={} ({} KB VRAM)",
            bsp_path.display(),
            bsp_st.pack_bytes as f64 / 1024.0,
            bsp_st.clusters,
            bsp_st.input_triangles,
            bsp_st.output_triangles,
            bsp_st.collision_tris,
            bsp_st.nav_nodes,
            bsp_st.texture_count,
            bsp_st.texture_vram_bytes / 1024,
        );

        let (sh_bytes, sh_st) = cook_firefight_shared_pack(&map);
        let sh_path = Path::new(&out_dir).join("shared.hpak");
        fs::write(&sh_path, &sh_bytes).expect("write ff_halo shared.hpak");
        println!(
            "Cooked Firefight shared -> {} ({:.1} KB) | models={} textures={} ({} KB VRAM) | ZERO soldiers/encounters/scripts",
            sh_path.display(),
            sh_st.pack_bytes as f64 / 1024.0,
            sh_st.model_count,
            sh_st.texture_count,
            sh_st.texture_vram_bytes / 1024,
        );
        for (name, parts, tris) in &sh_st.model_summary {
            println!("    model {:38} parts={:2} tris={}", name, parts, tris);
        }

        let (prop_bytes, prop_st) = cook_firefight_props_pack(&map, prop_slice)
            .expect("cook ff_halo props.hpak");
        let prop_path = Path::new(&out_dir).join("props.hpak");
        fs::write(&prop_path, &prop_bytes).expect("write ff_halo props.hpak");
        println!(
            "Cooked Firefight props -> {} ({:.1} KB) | models={} textures={} placements={}",
            prop_path.display(),
            prop_st.pack_bytes as f64 / 1024.0,
            prop_st.model_count,
            prop_st.tex_count,
            prop_st.placement_count,
        );

        let sibling_mp_map = Path::new(&map_path).parent().and_then(|parent| {
            ["bloodgulch.map", "beavercreek.map", "chillout.map", "hangemhigh.map"]
                .iter()
                .map(|n| parent.join(n))
                .find(|p| p.exists())
                .and_then(|p| HaloMap::open(&p).ok())
        });
        if let Some(ref mp) = sibling_mp_map {
            println!("Loaded sibling {}.map for Jeff Steitzer Firefight announcer & respawn audio", mp.header.name);
        }
        let cooked_audio = cook_firefight_audio(&map, sibling_mp_map.as_ref())
            .expect("cook ff_halo sounds.hbnk");
        let bank_path = Path::new(&out_dir).join("sounds.hbnk");
        fs::write(&bank_path, &cooked_audio.bank_bytes).expect("write ff_halo sounds.hbnk");
        for st in &cooked_audio.streams {
            fs::write(Path::new(&out_dir).join(&st.filename), &st.bytes).expect("write stream");
        }
        println!(
            "Cooked Firefight audio -> {} ({:.1} KB) | sfx={} streams={} | ZERO Cortana campaign dialog",
            bank_path.display(),
            cooked_audio.stats.bank_bytes as f64 / 1024.0,
            cooked_audio.stats.resident_count,
            cooked_audio.stats.stream_count,
        );
        return;
    }

    if firefight_spark {
        let out_dir = out_dir.unwrap_or_else(|| "ff_spark".to_string());
        fs::create_dir_all(&out_dir).expect("create ff_spark out dir");

        // Decoupled visual vs collision slices for `c10.map` BSP 0 (`c10_exteriora`) misty swamp basin:
        // Playable containment box: x in [-147.0, -100.0], y in [-42.0, -2.0], floor Z ~ 38.2..44.5.
        // Visual skirt widened +30..35 wu so distant mossy cliffs, giant swamp trees & Forerunner silhouette
        // fade seamlessly into swamp mist with ZERO sky-gap slice edges!
        let bsp_slice = ([-176.0f32, -66.0], [-74.0f32, 23.0]);
        let col_slice = ([-153.0f32, -94.0], [-48.0f32, 4.0]);
        let prop_slice = ([-162.0f32, -82.0], [-58.0f32, 14.0]);

        let bsps = map.extract_bsps().expect("extract c10 bsps");
        let pf = extract_pathfinding(&map, 0);
        let mut ff_opts = CookOptions::default();
        ff_opts.spawn_pos = [-120.00, -20.00, 38.48];
        ff_opts.spawn_facing = 0.80;
        ff_opts.view_config = ViewConfig::SWAMP_OUTDOOR;
        ff_opts.slice_xy = Some(bsp_slice);
        ff_opts.col_slice_xy = Some(col_slice);
        // Authentic retail `c10` dark moonlit swamp prebaked lighting: low enough (`floor=30`) that
        // shadows feel spooky & flashlight-worthy while retaining crisp mud/moss/bark texture diffs!
        ff_opts.lightmap_floor = 30;
        ff_opts.lightmap_gain = 1.65;
        ff_opts.high_fidelity_textures = true;

        let (mut bsp_bytes, bsp_st) = cook_bsp_with_pathfinding(&bsps[0], &ff_opts, pf.ok().as_ref())
            .expect("cook sliced ff_spark bsp0");
        // Append verified 4-player co-op swamp clearing starts (`SLYR` MP08 tail)
        let ff_starts = [
            pack_format::campaign::SlayerStart { position: [-120.00, -20.00, 38.55], facing: 0.80 },
            pack_format::campaign::SlayerStart { position: [-118.40, -18.60, 38.55], facing: 0.80 },
            pack_format::campaign::SlayerStart { position: [-121.60, -18.60, 38.55], facing: 0.80 },
            pack_format::campaign::SlayerStart { position: [-120.00, -17.20, 38.55], facing: 0.80 },
        ];
        let ff_tail = pack_format::slayer::encode(
            pack_format::campaign::FIREFIGHT_SPARK_MISSION_ID,
            &bsp_bytes,
            &ff_starts,
        )
        .expect("encode ff_spark co-op SLYR tail");
        bsp_bytes.extend_from_slice(&ff_tail);
        let bsp_path = Path::new(&out_dir).join("bsp0.hpak");
        fs::write(&bsp_path, &bsp_bytes).expect("write ff_spark bsp0.hpak");
        println!(
            "Cooked Firefight Spark BSP -> {} ({:.1} KB) | clusters={} tris={}->{} col={} nav={} tex={} ({} KB VRAM)",
            bsp_path.display(),
            bsp_bytes.len() as f64 / 1024.0,
            bsp_st.clusters,
            bsp_st.input_triangles,
            bsp_st.output_triangles,
            bsp_st.collision_tris,
            bsp_st.nav_nodes,
            bsp_st.texture_count,
            bsp_st.texture_vram_bytes / 1024,
        );

        // Open optional sibling `c20.map` (The Library) for authentic retail Flood Carrier Form model, antr & audio!
        let sibling_c20_map = Path::new(&map_path).parent().and_then(|parent| {
            let p = parent.join("c20.map");
            if p.exists() { HaloMap::open(&p).ok() } else { None }
        });
        if let Some(ref c20) = sibling_c20_map {
            println!("Loaded sibling {}.map for authentic retail Flood Carrier Form model, animations & audio", c20.header.name);
        }

        let (sh_bytes, sh_st) = cook_firefight_spark_shared_pack(&map, sibling_c20_map.as_ref());
        let sh_path = Path::new(&out_dir).join("shared.hpak");
        fs::write(&sh_path, &sh_bytes).expect("write ff_spark shared.hpak");
        println!(
            "Cooked Firefight Spark shared -> {} ({:.1} KB) | models={} textures={} ({} KB VRAM) | ZERO soldiers/encounters/scripts",
            sh_path.display(),
            sh_st.pack_bytes as f64 / 1024.0,
            sh_st.model_count,
            sh_st.texture_count,
            sh_st.texture_vram_bytes / 1024,
        );
        for (name, parts, tris) in &sh_st.model_summary {
            println!("    model {:44} parts={:2} tris={}", name, parts, tris);
        }

        let (prop_bytes, prop_st) = cook_firefight_props_pack(&map, prop_slice)
            .expect("cook ff_spark props.hpak");
        let prop_path = Path::new(&out_dir).join("props.hpak");
        fs::write(&prop_path, &prop_bytes).expect("write ff_spark props.hpak");
        println!(
            "Cooked Firefight Spark props -> {} ({:.1} KB) | models={} textures={} placements={} names={}",
            prop_path.display(),
            prop_st.pack_bytes as f64 / 1024.0,
            prop_st.model_count,
            prop_st.tex_count,
            prop_st.placement_count,
            prop_st.name_count,
        );

        let sibling_mp_map = Path::new(&map_path).parent().and_then(|parent| {
            ["bloodgulch.map", "beavercreek.map", "chillout.map", "hangemhigh.map"]
                .iter()
                .map(|n| parent.join(n))
                .find(|p| p.exists())
                .and_then(|p| HaloMap::open(&p).ok())
        });
        if let Some(ref mp) = sibling_mp_map {
            println!("Loaded sibling {}.map for Jeff Steitzer Firefight announcer & respawn audio", mp.header.name);
        }
        let cooked_audio = cook_firefight_spark_audio(&map, sibling_c20_map.as_ref(), sibling_mp_map.as_ref())
            .expect("cook ff_spark sounds.hbnk");
        let bank_path = Path::new(&out_dir).join("sounds.hbnk");
        fs::write(&bank_path, &cooked_audio.bank_bytes).expect("write ff_spark sounds.hbnk");
        for st in &cooked_audio.streams {
            fs::write(Path::new(&out_dir).join(&st.filename), &st.bytes).expect("write ff_spark stream");
            println!(
                "    stream {:26} dur={:.2}s ({:.1} KB)",
                st.filename,
                st.duration_ms as f64 / 1000.0,
                st.bytes.len() as f64 / 1024.0,
            );
        }
        println!(
            "Cooked Firefight Spark audio -> {} ({:.1} KB) | sfx={} streams={} | ZERO Cortana campaign dialog",
            bank_path.display(),
            cooked_audio.stats.bank_bytes as f64 / 1024.0,
            cooked_audio.stats.resident_count,
            cooked_audio.stats.stream_count,
        );
        return;
    }

    if dump_gameplay {
        dump_gameplay_report(&map);
        return;
    }

    if props_only {
        let out_dir = out_dir.unwrap_or_else(|| "out".to_string());
        fs::create_dir_all(&out_dir).expect("create out dir");
        match cook_props_pack(&map) {
            Ok((bytes, st)) => {
                let p = Path::new(&out_dir).join("props.hpak");
                fs::write(&p, &bytes).expect("write props.hpak");
                println!(
                    "Cooked props pack -> {} ({:.1} KB) | models={} textures={} placements={} (machines={} pickups={} names={})",
                    p.display(),
                    st.pack_bytes as f64 / 1024.0,
                    st.model_count,
                    st.tex_count,
                    st.placement_count,
                    st.machine_count,
                    st.pickup_count,
                    st.name_count,
                );
            }
            Err(e) => {
                eprintln!("Props pack cook failed: {}", e);
                process::exit(1);
            }
        }
        return;
    }

    if scripts_only {
        if let Some(dir) = out_dir {
            fs::create_dir_all(&dir).unwrap();
            let out_file = Path::new(&dir).join("scripts.hpak");
            if let Err(e) = cook_scripts_pack(&map, &out_file) {
                eprintln!("Scripts pack cook failed: {}", e);
                process::exit(1);
            }
            match halo_cook::audio::cook_script_audio_pack(&map) {
                Ok((sa_bytes, sa_cnt)) => {
                    let sa_path = Path::new(&dir).join("script_audio.hpak");
                    fs::write(&sa_path, &sa_bytes).unwrap();
                    println!(
                        "Cooked script audio pack -> {} ({:.1} KB) | clips={}",
                        sa_path.display(),
                        sa_bytes.len() as f64 / 1024.0,
                        sa_cnt
                    );
                }
                Err(e) => eprintln!("Warning: script audio cook skipped: {}", e),
            }
        }
        return;
    }

    if fp_only {
        if let Some(dir) = out_dir {
            fs::create_dir_all(&dir).unwrap();
            let (fp_bytes, fp_stats) = cook_fp_weapons_pack(&map).unwrap_or_else(|e| {
                eprintln!("FP weapons pack cook failed: {}", e);
                process::exit(1);
            });
            let fp_path = Path::new(&dir).join("fp_weapons.hpak");
            fs::write(&fp_path, &fp_bytes).unwrap();
            println!(
                "Cooked FP weapons pack -> {} ({:.1} KB) | weapons={} textures={}",
                fp_path.display(),
                fp_stats.pack_bytes as f64 / 1024.0,
                fp_stats.weapon_count,
                fp_stats.tex_count,
            );
            for (nm, nodes, parts, tris, clips) in &fp_stats.summary {
                println!(
                    "    fp {:16} nodes={:2} parts={:2} (<=8 bones) tris={:4} clips={:2}",
                    nm, nodes, parts, tris, clips
                );
            }
        }
        return;
    }

    // Phase 10B: Cook shared single-atlas Bungie visor HUD pack (`hud.hpak`) from any campaign/MP `.map`
    // (automatically loads sibling `ui.map` when present to cook authentic Bungie MP gametype icons!)
    if hud_only {
        if let Some(dir) = out_dir {
            fs::create_dir_all(&dir).unwrap();
            let ui_map = Path::new(&map_path)
                .parent()
                .map(|p| p.join("ui.map"))
                .filter(|p| p.exists())
                .and_then(|p| HaloMap::open(&p).ok());
            if ui_map.is_some() {
                println!("Loaded sibling ui.map for Bungie MP gametype HUD icons (Slayer/CTF/KOTH/Oddball/Race)");
            }
            let mp_map = if map.decode_bitmap_by_path("scenery\\hilltop\\bitmaps\\hilltop", 0).is_some() {
                None
            } else {
                Path::new(&map_path).parent().and_then(|parent| {
                    ["bloodgulch.map", "beavercreek.map", "hangemhigh.map", "chillout.map", "wizard.map", "damnation.map", "sidewinder.map"]
                        .iter()
                        .map(|n| parent.join(n))
                        .find(|p| p.exists())
                        .and_then(|p| HaloMap::open(&p).ok())
                })
            };
            if mp_map.is_some() {
                println!("Loaded sibling MP map for authentic Bungie King of the Hill Forerunner marker texture");
            }
            let (hud_bytes, hud_stats, _rgba) =
                cook_hud_pack_with_extras(&map, ui_map.as_ref(), mp_map.as_ref()).unwrap_or_else(|e| {
                    eprintln!("HUD pack cook failed: {}", e);
                    process::exit(1);
                });
            let hud_path = Path::new(&dir).join("hud.hpak");
            fs::write(&hud_path, &hud_bytes).unwrap();
            println!(
                "Cooked HUD pack -> {} ({:.1} KB) | sprites={} atlas={}x{} (used_rows={})",
                hud_path.display(),
                hud_stats.pack_bytes as f64 / 1024.0,
                hud_stats.sprite_count,
                hud_stats.atlas_width,
                hud_stats.atlas_height,
                hud_stats.atlas_used_rows,
            );
        }
        return;
    }

    // Phase 10A: Dedicated authentic UI pack cooking for `ui.map`
    if map.header.name.eq_ignore_ascii_case("ui") {
        if let Some(dir) = out_dir {
            fs::create_dir_all(&dir).unwrap();
            let (ui_bytes, ui_stats) = cook_ui_pack(&map).unwrap_or_else(|e| {
                eprintln!("UI pack cook failed: {}", e);
                process::exit(1);
            });
            let ui_path = Path::new(&dir).join("ui.hpak");
            fs::write(&ui_path, &ui_bytes).unwrap();
            println!(
                "Cooked UI pack -> {} ({:.1} KB) | fonts={} sprites={} scene_tex={} meshes={} tris={} cams={}",
                ui_path.display(),
                ui_stats.pack_bytes as f64 / 1024.0,
                ui_stats.font_count,
                ui_stats.sprite_count,
                ui_stats.scene_tex_count,
                ui_stats.mesh_parts,
                ui_stats.total_tris,
                ui_stats.camera_count,
            );
            let sibling_mp = Path::new(&map_path).parent().and_then(|parent| {
                ["bloodgulch.map", "beavercreek.map", "hangemhigh.map", "chillout.map", "wizard.map", "damnation.map", "sidewinder.map"]
                    .iter()
                    .map(|n| parent.join(n))
                    .find(|p| p.exists())
                    .and_then(|p| HaloMap::open(&p).ok())
            });
            if let Some(ref mp) = sibling_mp {
                println!("Loaded sibling {}.map for iconic MP countdown timer beeps", mp.header.name);
            }
            let cooked_audio = cook_ui_audio_with_mp(&map, sibling_mp.as_ref()).unwrap_or_else(|e| {
                eprintln!("UI audio cook failed: {}", e);
                process::exit(1);
            });
            let bank_path = Path::new(&dir).join("sounds.hbnk");
            fs::write(&bank_path, &cooked_audio.bank_bytes).unwrap();
            for st in &cooked_audio.streams {
                fs::write(Path::new(&dir).join(&st.filename), &st.bytes).unwrap();
            }
            println!(
                "Cooked UI audio -> {} ({:.1} KB bank) | sfx={} streams={} ({:.1} KB) | theme_snr={:.1} dB",
                bank_path.display(),
                cooked_audio.stats.bank_bytes as f64 / 1024.0,
                cooked_audio.stats.resident_count,
                cooked_audio.stats.stream_count,
                cooked_audio.stats.stream_disk_bytes as f64 / 1024.0,
                cooked_audio.stats.music_snr_db,
            );
            for st in &cooked_audio.streams {
                println!(
                    "    stream {:20} dur={:.2}s ({:.1} KB)",
                    st.filename,
                    st.duration_ms as f64 / 1000.0,
                    st.bytes.len() as f64 / 1024.0,
                );
            }
        }
        return;
    }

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
        let scripts = extract_scenario_scripts(&map, &bsps).unwrap_or_else(|e| {
            eprintln!("Warning: script extraction failed: {}", e);
            halo_tags::script::ScenarioScripts {
                trigger_volumes: Vec::new(),
                camera_points: Vec::new(),
                bsp_switches: Vec::new(),
                coverage: Vec::new(),
                script_count: 0,
                global_count: 0,
                total_call_sites: 0,
                unknown_count: 0,
            }
        });

        // Step 5.1: Print HaloScript Coverage Report grouped by family
        {
            let mut fam_counts: std::collections::BTreeMap<&str, (usize, u32, usize)> = std::collections::BTreeMap::new();
            let mut ported = 0usize;
            let mut stubs = 0usize;
            let mut missing = 0usize;
            for c in &scripts.coverage {
                match c.status {
                    ScriptFuncStatus::Ported => ported += 1,
                    ScriptFuncStatus::Stub => stubs += 1,
                    ScriptFuncStatus::Missing => missing += 1,
                }
                let e = fam_counts.entry(c.family.as_str()).or_insert((0, 0, 0));
                e.0 += 1;
                e.1 += c.calls;
                if c.status == ScriptFuncStatus::Stub { e.2 += 1; }
            }
            println!(
                "Script Coverage Report ({} scripts, {} globals, {} unique fns, {} calls | ported={} stub={} missing={} unknown={}):",
                scripts.script_count, scripts.global_count, scripts.coverage.len(), scripts.total_call_sites,
                ported, stubs, missing, scripts.unknown_count
            );
            for (fam, (fns, calls, st)) in &fam_counts {
                println!("    family {:12} fns={:3} calls={:4} stubs={}", fam, fns, calls, st);
            }
        }

        // Step 5.7: Print Switch Report
        if !scripts.bsp_switches.is_empty() {
            println!("BSP Switch Report ({} switch triggers):", scripts.bsp_switches.len());
            for sw in &scripts.bsp_switches {
                println!(
                    "    {:8} bsp {} -> {} | switch=({:.1},{:.1},{:.1}) load_start=({:.1},{:.1},{:.1}) r={:.1}wu",
                    sw.name, sw.from_bsp, sw.to_bsp,
                    sw.switch_pos[0], sw.switch_pos[1], sw.switch_pos[2],
                    sw.load_start_pos[0], sw.load_start_pos[1], sw.load_start_pos[2],
                    sw.load_radius_wu
                );
            }
        }

        let targets: Vec<usize> = if all_gameplay_bsps {
            bsps.iter()
                .filter(|b| !b.name.contains("space") && !b.name.contains("hangar"))
                .map(|b| b.index)
                .collect()
        } else {
            match bsp_index {
                Some(idx) => vec![idx],
                None => {
                    let best = bsps
                        .iter()
                        .max_by(|a, b| a.ground_area.total_cmp(&b.ground_area))
                        .map(|b| b.index)
                        .unwrap_or(0);
                    vec![best]
                }
            }
        };
        if !audio_only && !shared_only {
        let is_mp_map = pack_format::campaign::mission_by_code(&map.header.name)
            .is_some_and(|m| pack_format::campaign::MpMatchConfig::is_mp_mission(m.id));
        for bi in targets {
            let bsp = &bsps[bi];
            let mut bsp_opts = opts.clone();
            if is_mp_map {
                // Upgrade all eligible MP BSP textures (>=256px) to 256x256 swizzled mipmapped PsmT8
                // with retail detail-map baking for noticeably crisper walls, floors, cliffs & bases!
                bsp_opts.high_fidelity_textures = true;
            }
            let bname_low = bsp.name.to_ascii_lowercase();
            if bname_low.ends_with("b30b") || bname_low.contains("\\b30b") {
                bsp_opts.view_config = ViewConfig::PILLAR_OF_AUTUMN;
            }
            let pf = extract_pathfinding(&map, bi).ok();
            let (mut pack, mut stats) = cook_bsp_with_pathfinding(bsp, &bsp_opts, pf.as_ref()).unwrap_or_else(|e| {
                eprintln!("Cook failed for BSP {}: {}", bi, e);
                process::exit(1);
            });
            let starts = halo_cook::append_slayer_starts(&map, bi, &mut pack).unwrap_or_else(|e| {
                eprintln!("Cook failed for BSP {}: {}", bi, e);
                process::exit(1);
            });
            if starts != 0 {
                println!("Packaged {starts} Slayer starts in BSP {bi}");
            }
            stats.pack_bytes = pack.len();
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
        }
        // Wave 4: When cooking `bloodgulch.map`, open sibling `a30.map` (fallback `b30`/`b40`/`c40`)
        // from the user's own Xbox `maps/` folder to cook genuine retail Banshee model + audio!
        let sibling_banshee_map = if map.header.name.eq_ignore_ascii_case("bloodgulch") {
            Path::new(&map_path).parent().and_then(|parent| {
                ["a30.map", "b30.map", "b40.map", "c40.map"]
                    .iter()
                    .map(|n| parent.join(n))
                    .find(|p| p.exists())
                    .and_then(|p| HaloMap::open(&p).ok())
            })
        } else {
            None
        };
        if let Some(ref bm) = sibling_banshee_map {
            println!("Loaded sibling {}.map for genuine retail Blood Gulch Banshee model & audio", bm.header.name);
        }
        let sh_stats = if !audio_only {
            let (sh_buf, sh_stats) = cook_shared_pack_with_extra(&map, sibling_banshee_map.as_ref(), Some(&encounters), Some(&scripts));
        let sh_path = Path::new(&dir).join("shared.hpak");
        fs::write(&sh_path, &sh_buf).unwrap();
        println!(
            "Cooked shared pack -> {} ({:.1} KB / 10 MB row) | models={} textures={} ({} KB VRAM) | encounters={} squads={} firing_pos={} | triggers={} cams={} switches={}",
            sh_path.display(),
            sh_stats.pack_bytes as f64 / 1024.0,
            sh_stats.model_count,
            sh_stats.texture_count,
            sh_stats.texture_vram_bytes / 1024,
            sh_stats.encounter_count,
            sh_stats.squad_count,
            sh_stats.firing_pos_count,
            sh_stats.trigger_count,
            sh_stats.camera_count,
            sh_stats.switch_count,
        );
            Some(sh_stats)
        } else { None };
        if let Some(sh_stats) = sh_stats {
            for (name, parts, tris) in &sh_stats.model_summary {
                println!("    model {:38} parts={:2} (<=8 bones) tris={}", name, parts, tris);
            }
        }
        // Phase 7: Cook mission audio bank (`sounds.hbnk`) + ADPCM stream files (`*.hstr`)
        if !shared_only {
        let cooked_audio = cook_mission_audio_with_extra(&map, sibling_banshee_map.as_ref()).unwrap_or_else(|e| {
            eprintln!("Audio cook failed: {}", e);
            process::exit(1);
        });
        let bank_path = Path::new(&dir).join("sounds.hbnk");
        if cooked_audio.bank_bytes.len() > pack_format::SOUND_BANK_MAX_BYTES {
            eprintln!(
                "ERROR: cooked {} ({} B) exceeds PSP SOUND_BANK_MAX_BYTES ({} B) — sound bank would fail to load on PSP!",
                bank_path.display(),
                cooked_audio.bank_bytes.len(),
                pack_format::SOUND_BANK_MAX_BYTES,
            );
            process::exit(1);
        }
        fs::write(&bank_path, &cooked_audio.bank_bytes).unwrap();
        for st in &cooked_audio.streams {
            let sp = Path::new(&dir).join(&st.filename);
            fs::write(&sp, &st.bytes).unwrap();
        }
        println!(
            "Cooked audio -> {} ({:.1} KB bank + {} KB stream bufs = {} KB / 5120 KB) | sfx={} streams={} ({:.1} KB on disk) | music_snr={:.1} dB | limit={} ms | subtitles={}",
            bank_path.display(),
            cooked_audio.stats.bank_bytes as f64 / 1024.0,
            cooked_audio.stats.stream_buf_kb,
            cooked_audio.stats.total_audio_ram_kb,
            cooked_audio.stats.resident_count,
            cooked_audio.stats.stream_count,
            cooked_audio.stats.stream_disk_bytes as f64 / 1024.0,
            cooked_audio.stats.music_snr_db,
            cooked_audio.stats.length_limit_ms,
            cooked_audio.stats.has_subtitles,
        );
        for st in &cooked_audio.streams {
            println!("    stream {:20} dur={:.2}s ({:.1} KB)", st.filename, st.duration_ms as f64 / 1000.0, st.bytes.len() as f64 / 1024.0);
        }
        }
    }
}
