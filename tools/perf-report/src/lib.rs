//! Reads profiler CSV captures and evaluates all `phases/README.md` budgets and fail rules.
use std::collections::HashSet;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Row {
    pub frame: u32,
    pub vblanks: u32,
    pub cpu_sim_ms: f64,
    pub cpu_ai_ms: f64,
    pub cpu_script_ms: f64,
    pub cpu_list_ms: f64,
    pub ge_ms: f64,
    pub triangles: u32,
    pub far_tile_triangles: u32,
    pub texture_changes: u32,
    pub cpu_audio_ms: f64,
    pub audio_voices: u32,
    pub audio_underruns: u32,
    pub arena_high_water_kb: u32,
}

#[derive(Clone, Copy, Debug)]
pub struct Budgets {
    pub cpu_sim_ms: f64,
    pub cpu_ai_ms: f64,
    pub cpu_script_ms: f64,
    pub cpu_list_ms: f64,
    pub ge_ms: f64,
    pub triangles: u32,
    pub far_tile_triangles: u32,
    pub texture_changes: u32,
    pub cpu_audio_ms: f64,
    pub audio_underruns: u32,
    pub arena_high_water_kb: u32,
}

impl Default for Budgets {
    fn default() -> Self {
        Self {
            cpu_sim_ms: 8.0,
            cpu_ai_ms: 5.0,
            cpu_script_ms: 3.0,
            cpu_list_ms: 8.0,
            ge_ms: 28.0,
            triangles: 15_000,
            far_tile_triangles: 3_000,
            texture_changes: 150,
            cpu_audio_ms: 0.5,
            audio_underruns: 0,
            arena_high_water_kb: 19_456,
        }
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub struct FieldStats {
    pub p50: f64,
    pub p99: f64,
    pub max: f64,
}

#[derive(Clone, Debug)]
pub struct Summary {
    pub frames: usize,
    pub missed_frames: usize,
    pub consecutive_misses: usize,
    pub vblanks: FieldStats,
    pub cpu_sim_ms: FieldStats,
    pub cpu_ai_ms: FieldStats,
    pub cpu_script_ms: FieldStats,
    pub cpu_list_ms: FieldStats,
    pub ge_ms: FieldStats,
    pub triangles: FieldStats,
    pub far_tile_triangles: FieldStats,
    pub texture_changes: FieldStats,
    pub cpu_audio_ms: FieldStats,
    pub audio_voices: FieldStats,
    pub audio_underruns_max: u32,
    pub arena_high_water_kb_max: u32,
}

#[derive(Clone, Debug, Default)]
pub struct EvalOptions {
    pub budgets: Budgets,
    /// Fields intentionally added/changed in this step (exempt from the 5% regression rule).
    pub changed_fields: HashSet<String>,
    /// Bring-up steps (1.3-1.7): record triangles/far_tile_triangles/texture_changes/ge_ms without failing on their budgets.
    pub bring_up: bool,
    /// Check count fields only (for PPSSPP headless CI runs where timing is not hardware-accurate).
    pub counts_only: bool,
}

pub fn parse_csv(text: &str) -> Result<Vec<Row>, String> {
    let mut rows = Vec::new();
    for (idx, raw_line) in text.lines().enumerate() {
        let line = raw_line.trim();
        if line.is_empty() || (idx == 0 && line.starts_with("frame,")) {
            continue;
        }
        let cols: Vec<&str> = line.split(',').collect();
        if cols.len() != 14 {
            return Err(format!("line {}: expected 14 columns, got {}", idx + 1, cols.len()));
        }
        let p_u32 = |c: usize| -> Result<u32, String> {
            cols[c].trim().parse::<u32>().map_err(|e| format!("line {} col {}: {}", idx + 1, c, e))
        };
        let p_f64 = |c: usize| -> Result<f64, String> {
            cols[c].trim().parse::<f64>().map_err(|e| format!("line {} col {}: {}", idx + 1, c, e))
        };
        rows.push(Row {
            frame: p_u32(0)?,
            vblanks: p_u32(1)?,
            cpu_sim_ms: p_f64(2)?,
            cpu_ai_ms: p_f64(3)?,
            cpu_script_ms: p_f64(4)?,
            cpu_list_ms: p_f64(5)?,
            ge_ms: p_f64(6)?,
            triangles: p_u32(7)?,
            far_tile_triangles: p_u32(8)?,
            texture_changes: p_u32(9)?,
            cpu_audio_ms: p_f64(10)?,
            audio_voices: p_u32(11)?,
            audio_underruns: p_u32(12)?,
            arena_high_water_kb: p_u32(13)?,
        });
    }
    if rows.is_empty() {
        return Err("CSV contains no data rows".into());
    }
    Ok(rows)
}

fn stats(mut vals: Vec<f64>) -> FieldStats {
    vals.sort_by(|a, b| a.total_cmp(b));
    let n = vals.len();
    let pct = |p: f64| -> f64 {
        let idx = ((p * (n as f64)).ceil() as usize).saturating_sub(1).min(n - 1);
        vals[idx]
    };
    FieldStats {
        p50: pct(0.50),
        p99: pct(0.99),
        max: vals[n - 1],
    }
}

pub fn summarize(rows: &[Row]) -> Summary {
    let mut missed_frames = 0usize;
    let mut consecutive_misses = 0usize;
    let mut cur_streak = 0usize;
    for r in rows {
        if r.vblanks >= 3 {
            missed_frames += 1;
            cur_streak += 1;
            if cur_streak > consecutive_misses {
                consecutive_misses = cur_streak;
            }
        } else {
            cur_streak = 0;
        }
    }
    Summary {
        frames: rows.len(),
        missed_frames,
        consecutive_misses,
        vblanks: stats(rows.iter().map(|r| r.vblanks as f64).collect()),
        cpu_sim_ms: stats(rows.iter().map(|r| r.cpu_sim_ms).collect()),
        cpu_ai_ms: stats(rows.iter().map(|r| r.cpu_ai_ms).collect()),
        cpu_script_ms: stats(rows.iter().map(|r| r.cpu_script_ms).collect()),
        cpu_list_ms: stats(rows.iter().map(|r| r.cpu_list_ms).collect()),
        ge_ms: stats(rows.iter().map(|r| r.ge_ms).collect()),
        triangles: stats(rows.iter().map(|r| r.triangles as f64).collect()),
        far_tile_triangles: stats(rows.iter().map(|r| r.far_tile_triangles as f64).collect()),
        texture_changes: stats(rows.iter().map(|r| r.texture_changes as f64).collect()),
        cpu_audio_ms: stats(rows.iter().map(|r| r.cpu_audio_ms).collect()),
        audio_voices: stats(rows.iter().map(|r| r.audio_voices as f64).collect()),
        audio_underruns_max: rows.iter().map(|r| r.audio_underruns).max().unwrap_or(0),
        arena_high_water_kb_max: rows.iter().map(|r| r.arena_high_water_kb).max().unwrap_or(0),
    }
}

/// Evaluate all README fail rules. Returns a list of failure messages (empty = PASS).
pub fn evaluate(run: &Summary, baseline: Option<&Summary>, opts: &EvalOptions) -> Vec<String> {
    let mut failures = Vec::new();
    let b = &opts.budgets;

    // Count budgets (always checked, except bring-up exempts triangles/far_tile_triangles/texture_changes)
    if !opts.bring_up {
        if run.triangles.p99 > b.triangles as f64 {
            failures.push(format!("triangles p99 {:.1} > budget {}", run.triangles.p99, b.triangles));
        }
        if run.far_tile_triangles.p99 > b.far_tile_triangles as f64 {
            failures.push(format!(
                "far_tile_triangles p99 {:.1} > budget {}",
                run.far_tile_triangles.p99, b.far_tile_triangles
            ));
        }
        if run.texture_changes.p99 > b.texture_changes as f64 {
            failures.push(format!(
                "texture_changes p99 {:.1} > budget {}",
                run.texture_changes.p99, b.texture_changes
            ));
        }
    }
    if run.arena_high_water_kb_max > b.arena_high_water_kb {
        failures.push(format!(
            "arena_high_water_kb max {} > budget {}",
            run.arena_high_water_kb_max, b.arena_high_water_kb
        ));
    }

    if !opts.counts_only {
        // Time budgets
        let time_checks = [
            ("cpu_sim_ms", run.cpu_sim_ms.p99, b.cpu_sim_ms, false),
            ("cpu_ai_ms", run.cpu_ai_ms.p99, b.cpu_ai_ms, false),
            ("cpu_script_ms", run.cpu_script_ms.p99, b.cpu_script_ms, false),
            ("cpu_list_ms", run.cpu_list_ms.p99, b.cpu_list_ms, false),
            ("cpu_audio_ms", run.cpu_audio_ms.p99, b.cpu_audio_ms, false),
            ("ge_ms", run.ge_ms.p99, b.ge_ms, opts.bring_up),
        ];
        for (name, val, budget, skip) in time_checks {
            if !skip && val > budget {
                failures.push(format!("{} p99 {:.3} ms > budget {:.3} ms", name, val, budget));
            }
        }
        if run.audio_underruns_max > b.audio_underruns {
            failures.push(format!(
                "audio_underruns max {} > budget {}",
                run.audio_underruns_max, b.audio_underruns
            ));
        }

        // Missed-frame rule: at most 1 in 1,000, and no 2 in a row.
        if run.consecutive_misses >= 2 {
            failures.push(format!("{} missed frames in a row (max allowed: 1)", run.consecutive_misses));
        }
        if run.missed_frames * 1000 > run.frames {
            failures.push(format!(
                "missed frames {} / {} exceeds 1 in 1,000",
                run.missed_frames, run.frames
            ));
        }

        // 5% regression rule against baseline (if provided).
        if let Some(base) = baseline {
            let cmp_fields = [
                ("cpu_sim_ms", run.cpu_sim_ms.p99, base.cpu_sim_ms.p99),
                ("cpu_ai_ms", run.cpu_ai_ms.p99, base.cpu_ai_ms.p99),
                ("cpu_script_ms", run.cpu_script_ms.p99, base.cpu_script_ms.p99),
                ("cpu_list_ms", run.cpu_list_ms.p99, base.cpu_list_ms.p99),
                ("cpu_audio_ms", run.cpu_audio_ms.p99, base.cpu_audio_ms.p99),
                ("ge_ms", run.ge_ms.p99, base.ge_ms.p99),
            ];
            for (name, cur, old) in cmp_fields {
                if opts.changed_fields.contains(name) {
                    continue;
                }
                if old > 0.0 && cur > old * 1.05 + 1e-9 {
                    let pct = ((cur - old) / old) * 100.0;
                    failures.push(format!(
                        "{} p99 regressed +{:.2}% ({:.3} vs baseline {:.3}, limit +5%)",
                        name, pct, cur, old
                    ));
                }
            }
        }
    }

    failures
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make_rows(n: usize, base: Row) -> Vec<Row> {
        (0..n)
            .map(|i| {
                let mut r = base;
                r.frame = i as u32;
                r
            })
            .collect()
    }

    fn clean_row() -> Row {
        Row {
            frame: 0,
            vblanks: 2,
            cpu_sim_ms: 2.0,
            cpu_ai_ms: 0.0,
            cpu_script_ms: 0.0,
            cpu_list_ms: 1.0,
            ge_ms: 4.0,
            triangles: 100,
            far_tile_triangles: 0,
            texture_changes: 2,
            cpu_audio_ms: 0.0,
            audio_voices: 0,
            audio_underruns: 0,
            arena_high_water_kb: 1024,
        }
    }

    #[test]
    fn no_baseline_checks_budgets_only() {
        let rows = make_rows(1000, clean_row());
        let s = summarize(&rows);
        assert!(evaluate(&s, None, &EvalOptions::default()).is_empty());

        let mut bad = clean_row();
        bad.ge_ms = 29.0;
        let s_bad = summarize(&make_rows(1000, bad));
        let errs = evaluate(&s_bad, None, &EvalOptions::default());
        assert!(errs.iter().any(|e| e.contains("ge_ms")));
    }

    #[test]
    fn arena_and_underruns_use_max() {
        let mut rows = make_rows(1000, clean_row());
        rows[500].arena_high_water_kb = 19_457;
        rows[600].audio_underruns = 1;
        let s = summarize(&rows);
        let errs = evaluate(&s, None, &EvalOptions::default());
        assert!(errs.iter().any(|e| e.contains("arena_high_water_kb")));
        assert!(errs.iter().any(|e| e.contains("audio_underruns")));
    }

    #[test]
    fn five_percent_rule_4pct_passes_6pct_fails_and_changed_skips() {
        let base = summarize(&make_rows(1000, clean_row()));

        let mut r4 = clean_row();
        r4.ge_ms = 4.0 * 1.04;
        let s4 = summarize(&make_rows(1000, r4));
        assert!(evaluate(&s4, Some(&base), &EvalOptions::default()).is_empty());

        let mut r6 = clean_row();
        r6.ge_ms = 4.0 * 1.06;
        let s6 = summarize(&make_rows(1000, r6));
        let errs = evaluate(&s6, Some(&base), &EvalOptions::default());
        assert!(errs.iter().any(|e| e.contains("ge_ms") && e.contains("regressed")));

        let mut opts = EvalOptions::default();
        opts.changed_fields.insert("ge_ms".into());
        assert!(evaluate(&s6, Some(&base), &opts).is_empty());
    }

    #[test]
    fn missed_frame_rule_1_passes_2_or_consecutive_fails() {
        let mut rows1 = make_rows(1000, clean_row());
        rows1[100].vblanks = 3;
        assert!(evaluate(&summarize(&rows1), None, &EvalOptions::default()).is_empty());

        let mut rows2 = make_rows(1000, clean_row());
        rows2[100].vblanks = 3;
        rows2[500].vblanks = 3;
        let errs2 = evaluate(&summarize(&rows2), None, &EvalOptions::default());
        assert!(errs2.iter().any(|e| e.contains("1 in 1,000")));

        let mut rows_consec = make_rows(2000, clean_row());
        rows_consec[100].vblanks = 3;
        rows_consec[101].vblanks = 3;
        let errs_c = evaluate(&summarize(&rows_consec), None, &EvalOptions::default());
        assert!(errs_c.iter().any(|e| e.contains("in a row")));
    }
}
