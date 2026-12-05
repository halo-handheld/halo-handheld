use perf_report::{evaluate, parse_csv, summarize, EvalOptions};
use std::{env, fs, process};

fn main() {
    let args: Vec<String> = env::args().skip(1).collect();
    if args.is_empty() {
        eprintln!("Usage: perf-report <run.csv> [--baseline <base.csv>] [--changed <field>]... [--bring-up] [--counts-only]");
        process::exit(2);
    }

    let mut run_path = None;
    let mut base_path = None;
    let mut opts = EvalOptions::default();
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--baseline" => {
                i += 1;
                base_path = args.get(i).cloned();
            }
            "--changed" => {
                i += 1;
                if let Some(f) = args.get(i) {
                    opts.changed_fields.insert(f.clone());
                }
            }
            "--bring-up" => opts.bring_up = true,
            "--audio-fallback" => opts.budgets.cpu_audio_ms = 3.0,
            "--counts-only" => opts.counts_only = true,
            p if !p.starts_with("--") => run_path = Some(p.to_string()),
            other => {
                eprintln!("Unknown argument: {}", other);
                process::exit(2);
            }
        }
        i += 1;
    }

    let run_path = run_path.expect("missing run CSV path");
    let run_txt = fs::read_to_string(&run_path).unwrap_or_else(|e| {
        eprintln!("Failed to read {}: {}", run_path, e);
        process::exit(1);
    });
    let run_rows = parse_csv(&run_txt).unwrap_or_else(|e| {
        eprintln!("Invalid CSV {}: {}", run_path, e);
        process::exit(1);
    });
    let run_sum = summarize(&run_rows);

    let base_sum = base_path.map(|bp| {
        let txt = fs::read_to_string(&bp).unwrap_or_else(|e| {
            eprintln!("Failed to read baseline {}: {}", bp, e);
            process::exit(1);
        });
        let rows = parse_csv(&txt).unwrap_or_else(|e| {
            eprintln!("Invalid baseline CSV {}: {}", bp, e);
            process::exit(1);
        });
        summarize(&rows)
    });

    println!("Frames: {} | Missed: {} (max consecutive: {})", run_sum.frames, run_sum.missed_frames, run_sum.consecutive_misses);
    println!("  vblanks        p50={:.1}  p99={:.1}  max={:.1}", run_sum.vblanks.p50, run_sum.vblanks.p99, run_sum.vblanks.max);
    println!("  cpu_sim_ms     p50={:.3} p99={:.3}", run_sum.cpu_sim_ms.p50, run_sum.cpu_sim_ms.p99);
    println!("  cpu_ai_ms      p50={:.3} p99={:.3}", run_sum.cpu_ai_ms.p50, run_sum.cpu_ai_ms.p99);
    println!("  cpu_script_ms  p50={:.3} p99={:.3}", run_sum.cpu_script_ms.p50, run_sum.cpu_script_ms.p99);
    println!("  cpu_list_ms    p50={:.3} p99={:.3}", run_sum.cpu_list_ms.p50, run_sum.cpu_list_ms.p99);
    println!("  ge_ms          p50={:.3} p99={:.3}", run_sum.ge_ms.p50, run_sum.ge_ms.p99);
    println!("  triangles      p50={:.0}  p99={:.0}", run_sum.triangles.p50, run_sum.triangles.p99);
    println!("  far_tris       p50={:.0}  p99={:.0}", run_sum.far_tile_triangles.p50, run_sum.far_tile_triangles.p99);
    println!("  tex_changes    p50={:.0}  p99={:.0}", run_sum.texture_changes.p50, run_sum.texture_changes.p99);
    println!("  arena_hw_kb    max={}", run_sum.arena_high_water_kb_max);
    println!("  underruns      max={}", run_sum.audio_underruns_max);

    let failures = evaluate(&run_sum, base_sum.as_ref(), &opts);
    if failures.is_empty() {
        println!("RESULT: PASS");
    } else {
        println!("RESULT: FAIL");
        for f in &failures {
            println!("  - {}", f);
        }
        process::exit(1);
    }
}
