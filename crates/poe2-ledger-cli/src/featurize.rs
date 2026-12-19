//! `featurize` subcommand: streaming JSONL single-source-of-truth Rust 28-feature extractor + GBDT scorer.
//!
//! Loads `eval_trees_1_0.bin` and `poe2db_1_0.json` once, reads `{"id":"...","text":"..."}` lines
//! on stdin, and streams `{"id":"...","slot":"...","slot_id":0,"features":[...28 floats...],"q30_d":0.0,"q50_d":0.0}`
//! lines to stdout.

use anyhow::{Context, Result};
use clap::{Args, ValueEnum};
use poe2_craft_solver::{CraftSolverEngine, FeaturizeMode};
use serde::{Deserialize, Serialize};
use std::io::{BufRead, BufWriter, Write};
use std::path::Path;

use crate::craft_solve::resolve_solver_artifact;

#[derive(Copy, Clone, Debug, Eq, PartialEq, ValueEnum)]
pub enum FeaturizeModeArg {
    /// Exact observed defences / weapon DPS and observed sockets (matches Trade2 listings).
    Actual,
    /// Crafting rollout projection (Q20, `sockets.max(1)` on uncorrupted items, Iron Runes).
    Projected,
}

impl From<FeaturizeModeArg> for FeaturizeMode {
    fn from(arg: FeaturizeModeArg) -> Self {
        match arg {
            FeaturizeModeArg::Actual => FeaturizeMode::Actual,
            FeaturizeModeArg::Projected => FeaturizeMode::Projected,
        }
    }
}

#[derive(Args, Debug, Clone)]
pub struct FeaturizeArgs {
    /// Feature extraction mode: `actual` (observed Trade2 stats) or `projected` (Q20/runes craft rollout).
    #[arg(long, value_enum, default_value_t = FeaturizeModeArg::Actual)]
    pub mode: FeaturizeModeArg,
    /// League name or slug (defaults to configured active league or "Conquerors of Wraeclast").
    #[arg(long)]
    pub league: Option<String>,
}

#[derive(Deserialize)]
struct FeaturizeInput {
    #[serde(default)]
    id: String,
    text: String,
}

#[derive(Serialize)]
struct FeaturizeOutput<'a> {
    id: &'a str,
    slot: String,
    slot_id: u8,
    features: Vec<f64>,
    feature_names: Vec<String>,
    q30_d: f64,
    q50_d: f64,
}

#[derive(Serialize)]
struct FeaturizeErrorOutput<'a> {
    id: &'a str,
    error: String,
}

/// Stream JSONL item inputs through a loaded [`CraftSolverEngine`] and emit JSONL feature vectors + GBDT prices.
pub fn featurize_jsonl_stream<R: BufRead, W: Write>(
    engine: &CraftSolverEngine,
    mode: FeaturizeMode,
    reader: R,
    mut writer: W,
) -> Result<usize> {
    let mut count = 0usize;
    for line_res in reader.lines() {
        let line = line_res.context("Failed reading line from stdin")?;
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        match serde_json::from_str::<FeaturizeInput>(trimmed) {
            Ok(req) => match engine.featurize_item(&req.text, mode) {
                Ok(rep) => {
                    let out = FeaturizeOutput {
                        id: &req.id,
                        slot: rep.slot,
                        slot_id: rep.slot_id,
                        features: rep.features,
                        feature_names: rep.feature_names,
                        q30_d: rep.q30_d,
                        q50_d: rep.q50_d,
                    };
                    serde_json::to_writer(&mut writer, &out)
                        .context("Failed serializing featurize output")?;
                    writer.write_all(b"\n")?;
                }
                Err(err) => {
                    let out = FeaturizeErrorOutput {
                        id: &req.id,
                        error: err,
                    };
                    serde_json::to_writer(&mut writer, &out)
                        .context("Failed serializing featurize error")?;
                    writer.write_all(b"\n")?;
                }
            },
            Err(err) => {
                let out = FeaturizeErrorOutput {
                    id: "",
                    error: format!("invalid JSONL input: {err}"),
                };
                serde_json::to_writer(&mut writer, &out)
                    .context("Failed serializing JSON parse error")?;
                writer.write_all(b"\n")?;
            }
        }
        count += 1;
    }
    writer.flush().context("Failed flushing stdout")?;
    Ok(count)
}

/// Load solver artifacts once and stream stdin JSONL -> stdout JSONL.
pub fn run_featurize(
    args: &FeaturizeArgs,
    league: &str,
    state_dir: &Path,
    data_dir: &Path,
) -> Result<()> {
    let gbdt_path = resolve_solver_artifact(state_dir, data_dir, league, "eval_trees_1_0.bin");
    let poe2db_path = resolve_solver_artifact(state_dir, data_dir, league, "poe2db_1_0.json");
    let engine = CraftSolverEngine::load_optional(gbdt_path.as_deref(), poe2db_path.as_deref());

    let stdin = std::io::stdin();
    let stdout = std::io::stdout();
    let writer = BufWriter::new(stdout.lock());
    featurize_jsonl_stream(&engine, args.mode.into(), stdin.lock(), writer)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use poe2_craft_solver::{Poe2Db, SolverPrices};
    use std::io::Cursor;

    #[test]
    fn featurize_stream_actual_vs_projected_mode() {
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

        let belt_txt = "\
Item Class: Belts
Rarity: Rare
Bramble Clasp
Mail Belt
--------
Item Level: 82
--------
Has 2 Charm Slots (implicit)
--------
+120 to maximum Life
+1 Charm Slot";

        let input = format!(
            "{}\n{}\n",
            serde_json::json!({"id": "b1", "text": boots_txt}),
            serde_json::json!({"id": "t1", "text": belt_txt})
        );
        let engine = CraftSolverEngine::from_parts(None, Poe2Db::empty(), SolverPrices::default());

        let mut out_actual = Vec::new();
        let n = featurize_jsonl_stream(
            &engine,
            FeaturizeMode::Actual,
            Cursor::new(input.as_bytes()),
            &mut out_actual,
        )
        .expect("actual stream");
        assert_eq!(n, 2);
        let lines_a: Vec<serde_json::Value> = String::from_utf8(out_actual)
            .unwrap()
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect();
        assert_eq!(lines_a[0]["id"], "b1");
        assert_eq!(lines_a[0]["slot"], "boots");
        assert_eq!(lines_a[0]["slot_id"], 0);
        // Actual mode matches Trade2 `item.extended`: Q20-normalizes uncorrupted Q0 ES (195*1.2=234)
        // while keeping observed sockets=0 (no 1S/Iron-Rune projection!).
        assert_eq!(lines_a[0]["features"][0].as_f64().unwrap(), 234.0);
        assert_eq!(lines_a[0]["features"][6].as_f64().unwrap(), 35.0);
        assert_eq!(lines_a[0]["features"][24].as_f64().unwrap(), 0.0);

        // Belt: Has 2 Charm Slots (implicit) + +1 Charm Slot (explicit) = 3!
        assert_eq!(lines_a[1]["id"], "t1");
        assert_eq!(lines_a[1]["slot"], "belt");
        assert_eq!(lines_a[1]["slot_id"], 6);
        assert_eq!(lines_a[1]["features"][13].as_f64().unwrap(), 3.0);

        let mut out_proj = Vec::new();
        featurize_jsonl_stream(
            &engine,
            FeaturizeMode::Projected,
            Cursor::new(input.as_bytes()),
            &mut out_proj,
        )
        .expect("projected stream");
        let lines_p: Vec<serde_json::Value> = String::from_utf8(out_proj)
            .unwrap()
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect();
        // Projected mode projects Q20 + 1S + Iron Rune on uncorrupted boots
        assert_eq!(lines_p[0]["features"][24].as_f64().unwrap(), 1.0);
        assert!(lines_p[0]["features"][0].as_f64().unwrap() > 150.0);
    }
}
