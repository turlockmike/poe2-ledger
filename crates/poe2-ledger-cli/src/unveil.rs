//! `pcb unveil` subcommand: passive Well of Souls unveil choice ranker powered by
//! `poe2-craft-solver::rank_unveil_choices`.

use crate::craft_solve::{ItemInputSource, read_item_text, resolve_solver_artifact, solver_prices_from_book};
use anyhow::Result;
use clap::Args;
use poe2_core::market::NinjaClient;
use poe2_craft_solver::CraftSolverEngine;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};

#[derive(Args, Debug, Clone)]
pub struct UnveilArgs {
    /// Path to raw PoE2 item text file, or `-` to read from stdin (defaults to stdin/clipboard).
    #[arg(long)]
    pub item: Option<String>,
    /// Candidate unveiled mod line(s) from the Well of Souls (pass 2–3 times).
    #[arg(long = "choice", required = true)]
    pub choices: Vec<String>,
    /// League name (defaults to configured active league or "Conquerors of Wraeclast").
    #[arg(long)]
    pub league: Option<String>,
    /// Emit structured `poe2_craft_solver::UnveilReport` JSON to stdout.
    #[arg(long)]
    pub json: bool,
}

pub fn run_unveil(
    args: &UnveilArgs,
    league: &str,
    state_dir: &Path,
    data_dir: &Path,
) -> Result<String> {
    let input = match args.item.as_deref() {
        Some("-") | Some("stdin") => ItemInputSource::Stdin,
        Some(p) => ItemInputSource::File(PathBuf::from(p)),
        None => ItemInputSource::Auto,
    };
    let item_text = read_item_text(&input)?;

    let gbdt_path = resolve_solver_artifact(state_dir, data_dir, league, "eval_trees_1_0.bin");
    let poe2db_path = resolve_solver_artifact(state_dir, data_dir, league, "poe2db_1_0.json");

    let mut engine = CraftSolverEngine::load_optional(gbdt_path.as_deref(), poe2db_path.as_deref());
    let ninja = NinjaClient::new(state_dir.join("ninja"));
    if let Ok(book) = ninja.fetch_book(league, false) {
        engine.set_prices(solver_prices_from_book(&book));
    }

    // Allow `\n` escape sequences in CLI `--choice` arguments for 2-line hybrid mods
    let normalized_choices: Vec<String> = args
        .choices
        .iter()
        .map(|c| c.replace("\\n", "\n"))
        .collect();

    let report = engine
        .rank_unveil(&item_text, &normalized_choices)
        .map_err(|e| anyhow::anyhow!("Unveil ranking failed: {e}"))?;

    if args.json {
        return Ok(serde_json::to_string_pretty(&report)?);
    }

    let mut out = String::new();
    let title = if report.item_name.is_empty() {
        report.base_type.clone()
    } else {
        format!("{} ({})", report.item_name, report.base_type)
    };
    let _ = writeln!(
        out,
        "WELL OF SOULS · {title} [{} i{}] ({:.2}ms)",
        report.slot_key, report.ilvl, report.elapsed_ms
    );
    for c in &report.choices {
        let tag = if c.is_best { "#1 TAKE" } else { "       " };
        let delta = if c.delta_vs_second_div >= 0.0 {
            format!("+{:.2}d", c.delta_vs_second_div)
        } else {
            format!("{:.2}d", c.delta_vs_second_div)
        };
        let single_line = c.mod_text.replace('\n', " / ");
        let _ = writeln!(
            out,
            "  [{tag}] #{rank}  {list:>4}  ({delta:>7})  EV {ev:.2}d  |  {single_line}",
            rank = c.rank,
            list = c.list_price,
            ev = c.ev_div,
        );
    }
    Ok(out)
}
