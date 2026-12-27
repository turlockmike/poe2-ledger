//! `pcb filter` subcommand: PoE2 1.0.1 ground loot filter (`.filter`) auditor,
//! deprecated-base healer, and non-destructive NeverSink live-price composer.

use anyhow::{Context, Result};
use clap::{Args, Subcommand};
use poe2_core::loot_filter::{
    AuditSeverity, FilterAuditReport, FilterHealReport, FilterSyncReport, SyncTierConfig,
    audit_filter, compose_synced_filter, heal_filter, write_filter_non_destructive,
};
use poe2_core::market::{CxClient, NinjaClient};
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Args, Debug, Clone)]
pub struct FilterArgs {
    #[command(subcommand)]
    pub action: FilterAction,
}

#[derive(Subcommand, Debug, Clone)]
pub enum FilterAction {
    /// Audit a `.filter` file for PoE2 1.0.1 renamed/removed BaseTypes, PoE1 syntax traps,
    /// and accidentally hidden valuable drops.
    Audit {
        /// Path to the `.filter` file to audit.
        file: PathBuf,
        /// Emit structured JSON to stdout.
        #[arg(long)]
        json: bool,
    },
    /// Auto-heal PoE2 1.0.1 renamed/removed BaseTypes and PoE1 syntax traps, writing
    /// non-destructively to `--out`.
    Heal {
        /// Source `.filter` file (never modified in place).
        file: PathBuf,
        /// Destination path for the healed `.filter` file (must differ from source).
        #[arg(long)]
        out: PathBuf,
        /// Emit structured JSON summary to stdout.
        #[arg(long)]
        json: bool,
    },
    /// Non-destructively prepend live-priced S/A/B tier currency/chase override blocks from
    /// `PriceBook` ahead of `<base_filter>`, writing atomically to `--out`.
    Sync {
        /// Source base `.filter` file (e.g. NeverSink; never modified in place).
        base_filter: PathBuf,
        /// Destination path for the composed `.filter` file (must differ from source).
        #[arg(long)]
        out: PathBuf,
        /// League name (defaults to configured active league or "Conquerors of Wraeclast").
        #[arg(long)]
        league: Option<String>,
        /// Refresh live poe.ninja prices before composing (otherwise uses disk cache / 30m refresh).
        #[arg(long)]
        refresh: bool,
        /// Cross-check poe.ninja prices against GGG's public hourly Currency Exchange digest (`web.poecdn.com`).
        #[arg(long)]
        cx_guard: bool,
        /// S-tier Divine threshold.
        #[arg(long, default_value_t = 5.0)]
        s_tier_div: f64,
        /// A-tier Divine threshold.
        #[arg(long, default_value_t = 1.0)]
        a_tier_div: f64,
        /// B-tier Divine threshold.
        #[arg(long, default_value_t = 0.20)]
        b_tier_div: f64,
        /// Emit structured JSON summary to stdout.
        #[arg(long)]
        json: bool,
    },
}

pub fn run_filter(args: &FilterArgs, default_league: &str, state_dir: &Path) -> Result<String> {
    match &args.action {
        FilterAction::Audit { file, json } => {
            let text = std::fs::read_to_string(file)
                .with_context(|| format!("Failed to read filter {}", file.display()))?;
            let report = audit_filter(&text);
            if *json {
                return serde_json::to_string_pretty(&report)
                    .context("Failed to serialize FilterAuditReport");
            }
            Ok(format_audit_terminal(file, &report))
        }
        FilterAction::Heal { file, out, json } => {
            let text = std::fs::read_to_string(file)
                .with_context(|| format!("Failed to read filter {}", file.display()))?;
            let (healed, report) = heal_filter(&text);
            write_filter_non_destructive(file, out, &healed)?;
            if *json {
                return serde_json::to_string_pretty(&serde_json::json!({
                    "source": file.display().to_string(),
                    "out": out.display().to_string(),
                    "report": report,
                }))
                .context("Failed to serialize FilterHealReport");
            }
            Ok(format_heal_terminal(file, out, &report))
        }
        FilterAction::Sync {
            base_filter,
            out,
            league,
            refresh,
            cx_guard,
            s_tier_div,
            a_tier_div,
            b_tier_div,
            json,
        } => {
            let text = std::fs::read_to_string(base_filter)
                .with_context(|| format!("Failed to read base filter {}", base_filter.display()))?;
            let lg = league
                .as_deref()
                .filter(|s| !s.trim().is_empty())
                .unwrap_or(default_league);
            let ninja = NinjaClient::new(state_dir.join("ninja"));
            let mut book = if *refresh {
                ninja.fetch_book(lg, true)?
            } else {
                let cached = ninja.load_cached_book(lg);
                if cached.by_name.is_empty() {
                    ninja.load_or_refresh_exchange(lg, 1800)
                } else {
                    cached
                }
            };

            if *cx_guard {
                let now_s = SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .map(|d| d.as_secs())
                    .unwrap_or(0);
                let cx = CxClient::new(state_dir.join("cx"));
                if let Ok(digest) = cx.fetch_recent_digest(lg, now_s, 6) {
                    let _ = book.apply_cx_guard(&digest, None);
                }
            }

            let cfg = SyncTierConfig {
                s_tier_div: *s_tier_div,
                a_tier_div: *a_tier_div,
                b_tier_div: *b_tier_div,
                ..SyncTierConfig::default()
            };
            let (composed, report) = compose_synced_filter(&text, &book, cfg);
            write_filter_non_destructive(base_filter, out, &composed)?;
            if *json {
                return serde_json::to_string_pretty(&serde_json::json!({
                    "source": base_filter.display().to_string(),
                    "out": out.display().to_string(),
                    "report": report,
                }))
                .context("Failed to serialize FilterSyncReport");
            }
            Ok(format_sync_terminal(base_filter, out, &report))
        }
    }
}

fn format_audit_terminal(path: &Path, rep: &FilterAuditReport) -> String {
    let mut out = String::new();
    let status = if rep.healthy { "HEALTHY" } else { "ISSUES FOUND" };
    let _ = writeln!(
        out,
        "=== PoE2 1.0.1 Loot Filter Audit: {} [{status}] ===",
        path.display()
    );
    let _ = writeln!(
        out,
        "Blocks: {} (Show={}, Hide={}, Minimal={}) | Checklist: {}/{} passed | Errors: {} | Warnings: {}",
        rep.total_blocks,
        rep.show_blocks,
        rep.hide_blocks,
        rep.minimal_blocks,
        rep.checklist_passed,
        rep.checklist_total,
        rep.error_count,
        rep.warning_count
    );
    if rep.issues.is_empty() {
        let _ = writeln!(out, "No deprecated BaseTypes, PoE1 traps, or hidden valuables detected.");
        return out;
    }
    let _ = writeln!(out);
    for issue in &rep.issues {
        let sev = match issue.severity {
            AuditSeverity::Error => "ERR ",
            AuditSeverity::Warning => "WARN",
        };
        let ln = issue
            .line_no
            .map(|n| format!("L{n}"))
            .unwrap_or_else(|| "   ".to_string());
        let _ = writeln!(out, "  [{sev}] {ln:>5} | {}", issue.message);
        if let Some(ref sug) = issue.suggestion {
            let _ = writeln!(out, "              -> {sug}");
        }
    }
    out
}

fn format_heal_terminal(src: &Path, out_path: &Path, rep: &FilterHealReport) -> String {
    let mut out = String::new();
    let _ = writeln!(
        out,
        "=== PoE2 1.0.1 Loot Filter Heal ==="
    );
    let _ = writeln!(out, "Source: {} (untouched)", src.display());
    let _ = writeln!(out, "Output: {}", out_path.display());
    let _ = writeln!(
        out,
        "Fixed:  renamed={} | removed_basetypes={} | poe1_traps={} | dead_blocks_disabled={}",
        rep.renamed_count,
        rep.removed_basetypes_count,
        rep.syntax_traps_fixed,
        rep.dead_blocks_commented
    );
    for act in &rep.actions {
        let _ = writeln!(out, "  L{:>4} [{}] {}", act.line_no, act.kind, act.detail);
    }
    let _ = writeln!(
        out,
        "Post-heal audit: {} errors, {} warnings (checklist {}/{})",
        rep.audit_after.error_count,
        rep.audit_after.warning_count,
        rep.audit_after.checklist_passed,
        rep.audit_after.checklist_total
    );
    out
}

fn format_sync_terminal(src: &Path, out_path: &Path, rep: &FilterSyncReport) -> String {
    let mut out = String::new();
    let _ = writeln!(
        out,
        "=== PoE2 Live-Price Loot Filter Sync ({}) ===",
        rep.league
    );
    let _ = writeln!(out, "Base:    {} (untouched)", src.display());
    let _ = writeln!(out, "Output:  {}", out_path.display());
    let _ = writeln!(
        out,
        "Tiers:   S={} | A={} | B={} | Skipped outliers={} | Skipped thin={}",
        rep.s_tier_count,
        rep.a_tier_count,
        rep.b_tier_count,
        rep.skipped_outliers,
        rep.skipped_thin_liquidity
    );
    let _ = writeln!(
        out,
        "Note:    Reload the new filter manually in PoE2 (Options -> Game -> Item Filter)."
    );
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::CommandFactory;

    #[derive(clap::Parser)]
    struct TestFilterCli {
        #[command(flatten)]
        filter: FilterArgs,
    }

    #[test]
    fn filter_sync_help_has_no_duplicate_default_text() {
        let mut cmd = TestFilterCli::command();
        let sync = cmd
            .find_subcommand_mut("sync")
            .expect("filter sync subcommand");
        let help = sync.render_help().to_string();
        assert!(
            !help.contains("(default:"),
            "filter sync --help must not duplicate clap [default: ...]:\n{help}"
        );
        assert!(
            help.contains("[default: 0.2]"),
            "filter sync --help should still display clap default:\n{help}"
        );
    }
}
