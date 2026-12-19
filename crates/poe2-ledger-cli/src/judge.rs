//! `pcb brief` and `pcb judge`: Deterministic PoE2 1.0 Craft Brief builder,
//! `agy` Gemini Neon Judge invocation, and daily recalibration digest printer.

use crate::craft_solve::{
    ItemInputSource, read_item_text, resolve_solver_artifact, solver_prices_from_book,
};
use anyhow::{Context, Result};
use clap::Args;
use poe2_core::market::NinjaClient;
use poe2_core::state::league_state_dir;
use poe2_craft_solver::CraftSolverEngine;
use poe2_merchant::{
    CraftBrief, CraftBriefOptions, DEFAULT_NEON_MODEL, NeonJudgeOptions, NeonJudgeResult,
    build_craft_brief, format_recalibration_digest, judge_with_neon, read_recent_judge_evals,
    read_recent_neon_decisions, read_trades, trades_path_in_league_dir,
};
use std::fmt::Write as _;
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
    /// Print recent `neon_decisions.jsonl`, flagged `judge_eval.jsonl`, and `trades.jsonl` sales for daily recalibration.
    #[arg(long, num_args = 0..=1, default_missing_value = "25", value_name = "N")]
    pub recalibrate_log: Option<usize>,
    /// Emit structured JSON to stdout.
    #[arg(long)]
    pub json: bool,
}

#[derive(Args, Debug, Clone)]
pub struct JudgeArgs {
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
    /// Gemini Neon model ID passed to `agy --model` (default: `gemini-4-neon-low`).
    #[arg(long, default_value = DEFAULT_NEON_MODEL)]
    pub model: String,
    /// Bypass the 20m Neon verdict cache (keeps cached Trade2 comps unless `--refresh-comps` is also set).
    #[arg(long)]
    pub no_cache: bool,
    /// Also bypass the 15m Trade2 live comps disk cache and force-refresh comps.
    #[arg(long)]
    pub refresh_comps: bool,
    /// Skip live Trade2 comp fetches (offline Craft Brief -> Neon Judge).
    #[arg(long)]
    pub offline: bool,
    /// Print a crisp summary of recent `neon_decisions.jsonl` + `judge_eval.jsonl` flags + `trades.jsonl` sales.
    #[arg(long, num_args = 0..=1, default_missing_value = "25", value_name = "N")]
    pub recent: Option<usize>,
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

fn build_engine_for_brief(state_dir: &Path, data_dir: &Path, league: &str) -> CraftSolverEngine {
    let poe2db_path = resolve_solver_artifact(state_dir, data_dir, league, "poe2db_1_0.json");
    let mut engine = CraftSolverEngine::load_optional(None, poe2db_path.as_deref());
    let ninja = NinjaClient::new(state_dir.join("ninja"));
    let book = ninja.load_cached_book(league);
    engine.set_prices(solver_prices_from_book(&book));
    engine
}

fn format_recalibration_output(league_dir: &Path, limit: usize, json: bool) -> Result<String> {
    if json {
        let decisions = read_recent_neon_decisions(league_dir, limit);
        let evals = read_recent_judge_evals(league_dir, limit);
        let mut sales = read_trades(&trades_path_in_league_dir(league_dir));
        sales.retain(|t| t.side == poe2_merchant::TradeSide::Sell);
        sales.sort_by(|a, b| b.ts_utc.cmp(&a.ts_utc));
        sales.truncate(limit.min(50));
        let payload = serde_json::json!({
            "league_dir": league_dir.display().to_string(),
            "decisions": decisions,
            "flagged_evals": evals,
            "recent_sales": sales,
        });
        return serde_json::to_string_pretty(&payload)
            .context("serialize recalibration digest as JSON");
    }
    Ok(format_recalibration_digest(league_dir, limit))
}

/// Execute `pcb brief`.
pub fn run_brief(args: &BriefArgs, league: &str, state_dir: &Path, data_dir: &Path) -> Result<String> {
    let league_dir = league_state_dir(state_dir, league);
    if let Some(limit) = args.recalibrate_log {
        return format_recalibration_output(&league_dir, limit, args.json);
    }

    let source = input_source_from_flags(args.file.clone(), args.stdin, args.clipboard);
    let item_text = read_item_text(&source)?;
    let mut engine = build_engine_for_brief(state_dir, data_dir, league);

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

/// Execute `pcb judge`.
pub fn run_judge(args: &JudgeArgs, league: &str, state_dir: &Path, data_dir: &Path) -> Result<String> {
    let league_dir = league_state_dir(state_dir, league);
    if let Some(limit) = args.recent {
        return format_recalibration_output(&league_dir, limit, args.json);
    }

    let source = input_source_from_flags(args.file.clone(), args.stdin, args.clipboard);
    let item_text = read_item_text(&source)?;
    let mut engine = build_engine_for_brief(state_dir, data_dir, league);

    let brief_opts = CraftBriefOptions {
        league: league.to_string(),
        league_dir: league_dir.clone(),
        data_dir: Some(data_dir.to_path_buf()),
        live_comps: !args.offline,
        no_cache_comps: args.refresh_comps,
    };
    let brief = build_craft_brief(&item_text, &mut engine, &brief_opts)?;

    let judge_opts = NeonJudgeOptions {
        league_dir,
        model: args.model.clone(),
        no_cache: args.no_cache,
        ..NeonJudgeOptions::new(PathBuf::new())
    };
    let res = judge_with_neon(&brief, &judge_opts)?;

    if args.json {
        let payload = serde_json::json!({
            "judge": res,
            "brief": brief,
        });
        serde_json::to_string_pretty(&payload).context("serialize NeonJudgeResult as JSON")
    } else {
        Ok(format_judge_terminal(&brief, &res))
    }
}

/// Format [`NeonJudgeResult`] + [`CraftBrief`] into a crisp terminal verdict readout.
pub fn format_judge_terminal(brief: &CraftBrief, res: &NeonJudgeResult) -> String {
    let mut out = String::new();
    let v = &res.verdict;
    let title = if brief.item.name.is_empty() {
        brief.item.base_type.clone()
    } else {
        format!("{} ({})", brief.item.name, brief.item.base_type)
    };
    let cache_tag = if res.from_cache {
        "CACHED 0ms".to_string()
    } else {
        format!("{}ms", res.latency_ms)
    };

    let _ = writeln!(
        out,
        "=== Gemini Neon Judge ({} | {} | {}) ===",
        brief.league, res.model, cache_tag
    );
    let _ = writeln!(
        out,
        "Item:       {} | {} | i{} | P:{}/{} S:{}/{}",
        title,
        brief.item.slot_key,
        brief.item.ilvl,
        brief.item.prefixes,
        brief.item.max_prefixes,
        brief.item.suffixes,
        brief.item.max_suffixes
    );
    let exit_part = v
        .target_exit
        .as_deref()
        .map(|e| format!(" | Target Exit: {e}"))
        .unwrap_or_default();
    let _ = writeln!(
        out,
        "VERDICT:    [{}] {} | List: {}{} | Conf: {}",
        v.verdict, v.recommended_move, v.list_price, exit_part, v.confidence
    );
    let mut icons = Vec::new();
    if let Some(ref o) = v.omen {
        icons.push(format!("Omen={o}"));
    }
    if let Some(ref c) = v.currency {
        icons.push(format!("Currency={c}"));
    }
    if !icons.is_empty() {
        let _ = writeln!(out, "Materials:  {}", icons.join(" + "));
    }
    let _ = writeln!(out, "Reason:     {}", v.reason);
    if !v.live_comps_summary.is_empty() {
        let _ = writeln!(out, "Comps:      {}", v.live_comps_summary);
    }
    if let Some(ref c) = brief.as_is_comps
        && !c.trade_url.is_empty()
    {
        let _ = writeln!(out, "Trade2 URL: {}", c.trade_url);
    }
    out
}
