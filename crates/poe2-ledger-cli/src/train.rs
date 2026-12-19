//! `train` subcommand: pure-Rust 20-slot strictly-monotonic Histogram GBDT trainer (`POE2TR02`).
//!
//! Reads JSONL training rows containing either:
//!   - pre-featurized vectors: `{"slot":"boots","features":[...28 floats...],"y":5.0,"w":3.0,"is_live":true}`
//!   - raw PoE2 item text:     `{"text":"Item Class: Boots\n...","y":5.0,"w":3.0,"is_live":true}`
//!     (automatically featurized via `FeaturizeMode::Projected`).
//!
//! Trains all present slots in parallel via `rayon`, enforces `0` monotonicity violations,
//! runs optional 5-fold cross-validation (`--cv`), and exports the exact `POE2TR02` binary.

use anyhow::{Context, Result, bail};
use clap::Args;
use poe2_craft_solver::{
    CraftSolverEngine, FeaturizeMode, GbdtBank, MAX_SLOT_FEATURES, NUM_CANONICAL_SLOTS,
    SlotTrainMetrics, TrainRow, slot_key_to_short, train_bank_with_db,
};
use serde::{Deserialize, Serialize};
use std::fmt::Write as _;
use std::fs::File;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};

use crate::craft_solve::resolve_solver_artifact;

#[derive(Args, Debug, Clone)]
pub struct TrainArgs {
    /// Input JSONL file with `{"slot","features","y","w","is_live"}` or `{"text","y","w","is_live"}` rows.
    #[arg(long)]
    pub input: PathBuf,
    /// Output `POE2TR02` binary tree bank path (e.g. `eval_trees_1_0.bin`).
    #[arg(long)]
    pub output: PathBuf,
    /// Run 5-fold cross-validation on every slot with `n_live >= 25` and report MedErr / w50 / MAE.
    #[arg(long)]
    pub cv: bool,
    /// Emit structured JSON summary to stdout.
    #[arg(long)]
    pub json: bool,
    /// Optional league name for resolving `poe2db_1_0.json` when featurizing raw `"text"` rows.
    #[arg(long)]
    pub league: Option<String>,
    /// Optional explicit path to `poe2db_1_0.json` for featurizing raw `"text"` rows.
    #[arg(long)]
    pub poe2db: Option<PathBuf>,
}

fn default_weight() -> f64 {
    1.0
}

fn default_is_live() -> bool {
    true
}

#[derive(Deserialize)]
struct TrainJsonlRow {
    #[serde(default)]
    slot: Option<String>,
    #[serde(default)]
    slot_id: Option<u8>,
    #[serde(default)]
    features: Option<Vec<f64>>,
    #[serde(default)]
    text: Option<String>,
    y: f64,
    #[serde(default = "default_weight")]
    w: f64,
    #[serde(default = "default_is_live")]
    is_live: bool,
}

#[derive(Serialize)]
struct TrainJsonSummary {
    output: String,
    bytes: usize,
    rows_read: usize,
    rows_skipped: usize,
    slots_trained: usize,
    elapsed_ms: f64,
    monotonicity_violations: usize,
    roundtrip_verified: bool,
    mean_med_rel_err_pct: Option<f64>,
    mean_within_50pct: Option<f64>,
    mean_mae_div: Option<f64>,
    slots: Vec<SlotTrainMetrics>,
}

/// Strictly resolve a canonical slot name (short name or poe2db slot key) to `0..20`.
pub fn parse_canonical_slot_id(raw: &str) -> Option<u8> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let low = trimmed.to_ascii_lowercase();
    let short = match low.as_str() {
        "boots" => "boots",
        "gloves" => "gloves",
        "helmet" => "helmet",
        "focus" => "focus",
        "body" => "body",
        "ring" => "ring",
        "belt" => "belt",
        "amulet" => "amulet",
        "quiver" => "quiver",
        "wand" => "wand",
        "sceptre" => "sceptre",
        "staff" => "staff",
        "bow" => "bow",
        "crossbow" => "crossbow",
        "sword" => "sword",
        "spear" => "spear",
        "quarterstaff" => "quarterstaff",
        "mace" => "mace",
        "shield" => "shield",
        "jewel" => "jewel",
        "other" | "unknown" => return None,
        _ => {
            let mapped = slot_key_to_short(trimmed);
            // `slot_key_to_short` falls back to "boots" on unknown strings — guard against false match.
            if mapped == "boots" && !low.contains("boot") {
                return None;
            }
            mapped
        }
    };
    Some(match short {
        "boots" => 0,
        "gloves" => 1,
        "helmet" => 2,
        "focus" => 3,
        "body" => 4,
        "ring" => 5,
        "belt" => 6,
        "amulet" => 7,
        "quiver" => 8,
        "wand" => 9,
        "sceptre" => 10,
        "staff" => 11,
        "bow" => 12,
        "crossbow" => 13,
        "sword" => 14,
        "spear" => 15,
        "quarterstaff" => 16,
        "mace" => 17,
        "shield" => 18,
        "jewel" => 19,
        _ => return None,
    })
}

/// Load training rows from a JSONL reader, featurizing raw `"text"` rows via `FeaturizeMode::Projected`.
pub fn load_train_rows_from_reader<R: BufRead>(
    reader: R,
    engine: Option<&CraftSolverEngine>,
) -> Result<(Vec<TrainRow>, usize)> {
    let mut rows = Vec::new();
    let mut skipped = 0usize;

    for (line_idx, line_res) in reader.lines().enumerate() {
        let line = line_res.with_context(|| format!("Failed reading JSONL line {}", line_idx + 1))?;
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let rec: TrainJsonlRow = match serde_json::from_str(trimmed) {
            Ok(r) => r,
            Err(_) => {
                skipped += 1;
                continue;
            }
        };
        if !rec.y.is_finite() || rec.y < 0.0 || !rec.w.is_finite() || rec.w <= 0.0 {
            skipped += 1;
            continue;
        }

        if let Some(feats) = rec.features {
            if feats.len() < 28
                || feats.len() > MAX_SLOT_FEATURES
                || feats.iter().any(|v| !v.is_finite())
            {
                skipped += 1;
                continue;
            }
            let slot_id = if let Some(id) = rec.slot_id {
                if (id as usize) < NUM_CANONICAL_SLOTS {
                    id
                } else {
                    skipped += 1;
                    continue;
                }
            } else if let Some(ref s) = rec.slot {
                match parse_canonical_slot_id(s) {
                    Some(id) => id,
                    None => {
                        skipped += 1;
                        continue;
                    }
                }
            } else {
                skipped += 1;
                continue;
            };
            rows.push(TrainRow {
                slot_id,
                features: feats,
                y: rec.y,
                w: rec.w,
                is_live: rec.is_live,
            });
        } else if let Some(ref txt) = rec.text {
            let Some(eng) = engine else {
                bail!("Input contains raw \"text\" rows but no CraftSolverEngine was initialized");
            };
            match eng.featurize_item(txt, FeaturizeMode::Projected) {
                Ok(rep) => {
                    let slot_id = rec
                        .slot_id
                        .filter(|&id| (id as usize) < NUM_CANONICAL_SLOTS)
                        .or_else(|| rec.slot.as_deref().and_then(parse_canonical_slot_id))
                        .unwrap_or(rep.slot_id);
                    rows.push(TrainRow {
                        slot_id,
                        features: rep.features,
                        y: rec.y,
                        w: rec.w,
                        is_live: rec.is_live,
                    });
                }
                Err(_) => {
                    skipped += 1;
                }
            }
        } else {
            skipped += 1;
        }
    }

    Ok((rows, skipped))
}

/// Run `pcb train`: load JSONL rows, train all slots in parallel, verify monotonicity & roundtrip,
/// write `POE2TR02` output file, and return formatted report string.
pub fn run_train(
    args: &TrainArgs,
    league: &str,
    state_dir: &Path,
    data_dir: &Path,
) -> Result<String> {
    let poe2db_path = args
        .poe2db
        .clone()
        .or_else(|| resolve_solver_artifact(state_dir, data_dir, league, "poe2db_1_0.json"));
    let engine = CraftSolverEngine::load_optional(None, poe2db_path.as_deref());

    let file = File::open(&args.input)
        .with_context(|| format!("Failed to open training JSONL {}", args.input.display()))?;
    let (rows, skipped) = load_train_rows_from_reader(BufReader::new(file), Some(&engine))?;
    if rows.is_empty() {
        bail!(
            "No valid training rows found in {} (skipped={skipped})",
            args.input.display()
        );
    }

    let report = train_bank_with_db(&rows, Some(engine.poe2db()), args.cv);
    if report.monotonicity_violations > 0 {
        bail!(
            "Refusing to export POE2TR03 bank: detected {} monotonicity violations!",
            report.monotonicity_violations
        );
    }

    let bytes_written = report
        .bank
        .save_to_file(&args.output)
        .map_err(|e| anyhow::anyhow!("Failed writing {}: {e}", args.output.display()))?;

    // Verify binary roundtrip immediately after export.
    let reloaded = GbdtBank::load_from_file(&args.output)
        .map_err(|e| anyhow::anyhow!("Roundtrip verification failed on {}: {e}", args.output.display()))?;
    if reloaded.loaded_slot_count() != report.bank.loaded_slot_count() {
        bail!(
            "Roundtrip slot count mismatch: wrote {} slots, reloaded {} slots",
            report.bank.loaded_slot_count(),
            reloaded.loaded_slot_count()
        );
    }

    if args.json {
        let summary = TrainJsonSummary {
            output: args.output.display().to_string(),
            bytes: bytes_written,
            rows_read: rows.len(),
            rows_skipped: skipped,
            slots_trained: report.bank.loaded_slot_count(),
            elapsed_ms: (report.elapsed_ms * 10.0).round() / 10.0,
            monotonicity_violations: report.monotonicity_violations,
            roundtrip_verified: true,
            mean_med_rel_err_pct: report.mean_med_rel_err_pct,
            mean_within_50pct: report.mean_within_50pct,
            mean_mae_div: report.mean_mae_div,
            slots: report.slot_metrics,
        };
        return Ok(serde_json::to_string_pretty(&summary)?);
    }

    let mut out = String::new();
    let _ = writeln!(
        out,
        "=== PURE-RUST MONOTONIC GBDT TRAINED in {:.0}ms ({} slots, {} rows, {} skipped) ===",
        report.elapsed_ms,
        report.bank.loaded_slot_count(),
        rows.len(),
        skipped
    );
    for m in &report.slot_metrics {
        let cv_s = match (m.med_rel_err_pct, m.within_50pct, m.mae_div) {
            (Some(med), Some(w50), Some(mae)) => {
                format!("MedErr={med:5.1}% | ±50%={w50:5.1}% | MAE={mae:.2}d")
            }
            _ => {
                if args.cv {
                    "anchor-prior (n_live < 25)".to_string()
                } else {
                    "cv skipped (--cv not set)".to_string()
                }
            }
        };
        let _ = writeln!(
            out,
            "  {:<13} [{:6}] n={:4} live={:3} anc={:3} | {} | trees={}/{}",
            m.slot, m.confidence, m.n, m.n_live, m.n_anchor, cv_s, m.q30_trees, m.q50_trees
        );
    }
    if let (Some(med), Some(w50), Some(mae)) = (
        report.mean_med_rel_err_pct,
        report.mean_within_50pct,
        report.mean_mae_div,
    ) {
        let _ = writeln!(
            out,
            "Mean CV ({} slots): MedErr={med:5.1}% | ±50%={w50:5.1}% | MAE={mae:.2}d",
            report
                .slot_metrics
                .iter()
                .filter(|m| m.med_rel_err_pct.is_some())
                .count()
        );
    }
    let _ = writeln!(
        out,
        "Monotonicity check: {} violations across {} slots (PASS)",
        report.monotonicity_violations,
        report.bank.loaded_slot_count()
    );
    let _ = writeln!(
        out,
        "Exported POE2TR03 binary: {} ({} bytes, roundtrip OK)",
        args.output.display(),
        bytes_written
    );
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use poe2_craft_solver::{N_BASE_FEATURES, Poe2Db, SolverPrices};
    use std::io::Cursor;

    #[test]
    fn parse_canonical_slot_id_handles_short_and_poe2db_keys() {
        assert_eq!(parse_canonical_slot_id("boots"), Some(0));
        assert_eq!(parse_canonical_slot_id("Boots (INT)"), Some(0));
        assert_eq!(parse_canonical_slot_id("Ring"), Some(5));
        assert_eq!(parse_canonical_slot_id("jewel"), Some(19));
        assert_eq!(parse_canonical_slot_id("Sapphire Jewel"), Some(19));
        assert_eq!(parse_canonical_slot_id("other"), None);
        assert_eq!(parse_canonical_slot_id("nonsense_slot"), None);
    }

    #[test]
    fn load_train_rows_supports_both_feature_vectors_and_item_text() {
        let boots_txt = "\
Item Class: Boots
Rarity: Rare
Storm Stride
Sekhema Sandals
--------
Energy Shield: 195 (augmented)
--------
Item Level: 82
--------
35% increased Movement Speed
+48 to maximum Energy Shield
+35% to Fire Resistance";

        let mut feats = vec![0.0f64; N_BASE_FEATURES];
        feats[0] = 280.0;
        feats[6] = 35.0;
        feats[24] = 1.0;

        let input = format!(
            "{}\n{}\n{}\n",
            serde_json::json!({"slot": "boots", "features": feats, "y": 4.5, "w": 3.0, "is_live": true}),
            serde_json::json!({"text": boots_txt, "y": 2.2, "w": 2.0, "is_live": true}),
            serde_json::json!({"slot": "other", "features": feats, "y": 1.0})
        );

        let engine = CraftSolverEngine::from_parts(None, Poe2Db::empty(), SolverPrices::default());
        let (rows, skipped) =
            load_train_rows_from_reader(Cursor::new(input.as_bytes()), Some(&engine))
                .expect("load rows");

        assert_eq!(rows.len(), 2);
        assert_eq!(skipped, 1);
        assert_eq!(rows[0].slot_id, 0);
        assert_eq!(rows[0].features[0], 280.0);
        assert_eq!(rows[1].slot_id, 0);
        // Projected mode projects sockets=1 on uncorrupted boots
        assert_eq!(rows[1].features[24], 1.0);
        assert_eq!(rows[1].features[6], 35.0);
    }
}
