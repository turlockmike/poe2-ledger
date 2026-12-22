//! `pcb brief`: Deterministic PoE2 1.0 Craft Brief builder (legal moves, cached Trade2 comps,
//! `poe2price -m` estimate, and slot memory).

use crate::craft_solve::{
    ItemInputSource, read_item_text, resolve_solver_artifact, solver_prices_from_book,
};
use anyhow::{Context, Result};
use clap::Args;
use poe2_core::market::NinjaClient;
use poe2_core::state::league_state_dir;
use poe2_craft_solver::CraftSolverEngine;
use poe2_merchant::{CraftBriefOptions, build_craft_brief};
use std::path::{Path, PathBuf};

#[derive(Args, Debug, Clone)]
pub struct BriefArgs {
    /// Read raw PoE2 item text (`Ctrl+C` / `Ctrl+Alt+C`) from a file.
    #[arg(long, conflicts_with_all = ["stdin", "clipboard"])]
    pub file: Option<PathBuf>,
    /// Read raw PoE2 item text from stdin.
    #[arg(long, conflicts_with = "clipboard")]
    pub stdin: bool,
    /// Read raw PoE2 item text from the OS clipboard.
    #[arg(long)]
    pub clipboard: bool,
    /// League name (defaults to configured active league or "Conquerors of Wraeclast").
    #[arg(long)]
    pub league: Option<String>,
    /// Skip live Trade2 comp fetches (100% offline deterministic brief).
    #[arg(long)]
    pub offline: bool,
    /// Bypass the 15-minute live Trade2 comps disk cache.
    #[arg(long)]
    pub no_cache: bool,
    /// Emit structured JSON to stdout.
    #[arg(long)]
    pub json: bool,
}

fn input_source_from_flags(file: Option<PathBuf>, stdin: bool, clipboard: bool) -> ItemInputSource {
    if let Some(p) = file {
        ItemInputSource::File(p)
    } else if stdin {
        ItemInputSource::Stdin
    } else if clipboard {
        ItemInputSource::Clipboard
    } else {
        ItemInputSource::Auto
    }
}

fn build_engine_for_brief(
    state_dir: &Path,
    data_dir: &Path,
    league: &str,
    offline: bool,
) -> CraftSolverEngine {
    let poe2db_path = resolve_solver_artifact(state_dir, data_dir, league, "poe2db_1_0.json");
    let mut engine = CraftSolverEngine::load_optional(None, poe2db_path.as_deref());
    let ninja = NinjaClient::new(state_dir.join("ninja"));
    let book = if offline {
        ninja.load_cached_book(league)
    } else {
        ninja.load_or_refresh_exchange(league, 1800)
    };
    engine.set_prices(solver_prices_from_book(&book));
    engine
}

/// Execute `pcb brief`.
pub fn run_brief(args: &BriefArgs, league: &str, state_dir: &Path, data_dir: &Path) -> Result<String> {
    let league_dir = league_state_dir(state_dir, league);
    let source = input_source_from_flags(args.file.clone(), args.stdin, args.clipboard);
    let item_text = read_item_text(&source)?;
    let mut engine = build_engine_for_brief(state_dir, data_dir, league, args.offline);

    let opts = CraftBriefOptions {
        league: league.to_string(),
        league_dir,
        data_dir: Some(data_dir.to_path_buf()),
        live_comps: !args.offline,
        no_cache_comps: args.no_cache,
    };
    let brief = build_craft_brief(&item_text, &mut engine, &opts)?;

    if args.json {
        serde_json::to_string_pretty(&brief).context("serialize CraftBrief as JSON")
    } else {
        Ok(brief.to_compact_prompt())
    }
}
