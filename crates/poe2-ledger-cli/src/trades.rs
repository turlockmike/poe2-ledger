//! `pcb trades` subcommand: ad-free terminal, JSON, and CSV Trade Tracker over
//! per-league `trades.jsonl` with optional `Client.txt` scanning and day-grouped P&L.

use anyhow::{Context, Result};
use chrono::{DateTime, Local, Utc};
use clap::{Args, ValueEnum};
use poe2_core::market::NinjaClient;
use poe2_core::trades::{TradeSyncReport, sync_trades_from_client_log};
use poe2_merchant::paths::{league_dir_under, resolve_league_dir, trades_path_in_league_dir};
use poe2_merchant::trades::{
    TradeDisplayUnit, TradeRecord, TradeSide, TradeSummary, TradeTimeWindow, export_trades_csv,
    read_trades, summarize_trades,
};
use serde::{Deserialize, Serialize};
use std::fmt::Write as _;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum, Default)]
pub enum TradeWindowArg {
    Today,
    #[value(name = "7d")]
    Days7,
    #[default]
    #[value(name = "30d")]
    Days30,
    All,
}

impl From<TradeWindowArg> for TradeTimeWindow {
    fn from(arg: TradeWindowArg) -> Self {
        match arg {
            TradeWindowArg::Today => Self::Today,
            TradeWindowArg::Days7 => Self::Days7,
            TradeWindowArg::Days30 => Self::Days30,
            TradeWindowArg::All => Self::All,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum, Default)]
pub enum TradeUnitArg {
    #[default]
    Div,
    Chaos,
    Ex,
}

impl From<TradeUnitArg> for TradeDisplayUnit {
    fn from(arg: TradeUnitArg) -> Self {
        match arg {
            TradeUnitArg::Div => Self::Div,
            TradeUnitArg::Chaos => Self::Chaos,
            TradeUnitArg::Ex => Self::Ex,
        }
    }
}

#[derive(Args, Debug, Clone)]
pub struct TradesArgs {
    /// Time window (`today`, `7d`, `30d`, `all`).
    #[arg(long, value_enum, default_value_t = TradeWindowArg::Days30)]
    pub window: TradeWindowArg,
    /// Display unit for totals (`div`, `chaos`, `ex`).
    #[arg(long, value_enum, default_value_t = TradeUnitArg::Div)]
    pub unit: TradeUnitArg,
    /// Case-insensitive substring filter on item name, player, currency, or source.
    #[arg(long)]
    pub search: Option<String>,
    /// Scan a PoE2 `Client.txt` file and idempotently append newly confirmed trades first.
    #[arg(long)]
    pub scan_log: Option<PathBuf>,
    /// Export the filtered trades to a CSV file.
    #[arg(long)]
    pub export_csv: Option<PathBuf>,
    /// League name (defaults to configured active league or "Conquerors of Wraeclast").
    #[arg(long)]
    pub league: Option<String>,
    /// Emit structured JSON to stdout for agents.
    #[arg(long)]
    pub json: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TradesCliReport {
    pub league: String,
    pub trades_path: String,
    pub window: String,
    pub unit: String,
    pub chaos_per_div: f64,
    pub ex_per_div: f64,
    pub total_earned: f64,
    pub total_spent: f64,
    pub profit: f64,
    pub sync: Option<TradeSyncReport>,
    pub exported_csv: Option<String>,
    pub summary: TradeSummary,
}

pub fn resolve_trades_file(explicit_state_dir: Option<&Path>, league: &str) -> PathBuf {
    let league_dir = match explicit_state_dir {
        Some(root) => league_dir_under(root, league),
        None => resolve_league_dir(league),
    };
    trades_path_in_league_dir(&league_dir)
}

pub fn run_trades(
    args: &TradesArgs,
    league: &str,
    explicit_state_dir: Option<&Path>,
    state_dir: &Path,
) -> Result<String> {
    let ninja = NinjaClient::new(state_dir.join("ninja"));
    let book = ninja.load_cached_book(league);
    let cpd = if book.chaos_per_div > 0.0 {
        book.chaos_per_div
    } else {
        25.0
    };
    let epd = if book.ex_per_div > 0.0 {
        book.ex_per_div
    } else {
        100.0
    };

    let sync_root = explicit_state_dir.unwrap_or(state_dir);
    let sync = if let Some(ref log_path) = args.scan_log {
        Some(sync_trades_from_client_log(log_path, league, sync_root, &book)?)
    } else {
        None
    };

    let path = sync
        .as_ref()
        .map(|s| s.trades_path.clone())
        .unwrap_or_else(|| resolve_trades_file(explicit_state_dir, league));
    let records = read_trades(&path);

    let window: TradeTimeWindow = args.window.into();
    let unit: TradeDisplayUnit = args.unit.into();
    let search = args.search.as_deref().unwrap_or("");
    let summary = summarize_trades(&records, window, search, Utc::now());

    let filtered_flat: Vec<TradeRecord> = summary
        .by_day
        .iter()
        .flat_map(|g| g.trades.iter().cloned())
        .collect();

    let exported_csv = if let Some(ref csv_path) = args.export_csv {
        export_trades_csv(csv_path, &filtered_flat)?;
        Some(csv_path.display().to_string())
    } else {
        None
    };

    if args.json {
        let report = TradesCliReport {
            league: league.to_string(),
            trades_path: path.display().to_string(),
            window: window.as_str().to_string(),
            unit: unit.as_str().to_string(),
            chaos_per_div: cpd,
            ex_per_div: epd,
            total_earned: unit.from_div(summary.total_earned_div, cpd, epd),
            total_spent: unit.from_div(summary.total_spent_div, cpd, epd),
            profit: unit.from_div(summary.profit_div, cpd, epd),
            sync,
            exported_csv,
            summary,
        };
        serde_json::to_string_pretty(&report).context("Failed to serialize TradesCliReport to JSON")
    } else {
        Ok(format_trades_terminal(
            league,
            &path,
            window,
            unit,
            cpd,
            epd,
            &summary,
            sync.as_ref(),
            exported_csv.as_deref(),
        ))
    }
}

fn truncate_chars(s: &str, max_chars: usize) -> String {
    let mut chars = s.chars();
    let head: String = chars.by_ref().take(max_chars).collect();
    if chars.next().is_some() && max_chars >= 3 {
        let trimmed: String = head.chars().take(max_chars - 3).collect();
        format!("{trimmed}...")
    } else {
        head
    }
}

fn format_trade_time(ts_utc: &str) -> String {
    if let Ok(dt) = DateTime::parse_from_rfc3339(ts_utc.trim()) {
        dt.with_timezone(&Local).format("%I:%M %p").to_string()
    } else {
        truncate_chars(ts_utc.trim(), 8)
    }
}

fn format_have_want(rec: &TradeRecord) -> String {
    let item_side = format!("{}x {}", rec.item_qty.max(1), truncate_chars(&rec.item_name, 26));
    let curr_side = format!("{}x {}", rec.price_amount_label(), short_currency(&rec.price_currency));
    match rec.side {
        TradeSide::Sell => format!("{item_side} <-> {curr_side}"),
        TradeSide::Buy => format!("{curr_side} <-> {item_side}"),
    }
}

fn short_currency(curr: &str) -> &str {
    match curr.trim().to_ascii_lowercase().as_str() {
        "divine orb" | "divine" => "Div",
        "chaos orb" | "chaos" => "Chaos",
        "exalted orb" | "exalted" => "Ex",
        "orb of annulment" => "Annul",
        _ => curr.trim(),
    }
}

#[allow(clippy::too_many_arguments)]
pub fn format_trades_terminal(
    league: &str,
    trades_path: &Path,
    window: TradeTimeWindow,
    unit: TradeDisplayUnit,
    cpd: f64,
    epd: f64,
    summary: &TradeSummary,
    sync: Option<&TradeSyncReport>,
    exported_csv: Option<&str>,
) -> String {
    let mut out = String::new();
    let suffix = unit.suffix();
    let _ = writeln!(
        out,
        "=== Trade Tracker: {} [{} | {}] ===",
        league,
        window.label(),
        unit.orb_name()
    );
    let _ = writeln!(out, "Ledger: {}", trades_path.display());

    if let Some(s) = sync {
        let _ = writeln!(
            out,
            "Scan: {} lines -> {} matched, {} merchant imported, +{} new ({} total)",
            s.scanned_lines, s.matched_trades, s.merchant_imported, s.newly_appended, s.total_trades
        );
    }
    if let Some(csv) = exported_csv {
        let _ = writeln!(out, "Exported CSV: {csv} ({} rows)", summary.trade_count);
    }

    let earned_str = unit.format_amount(summary.total_earned_div, cpd, epd);
    let spent_str = unit.format_amount(summary.total_spent_div, cpd, epd);
    let profit_str = unit.format_signed_amount(summary.profit_div, cpd, epd);
    let _ = writeln!(
        out,
        "KPI: Earned {earned_str}{suffix} | Spent {spent_str}{suffix} | Profit {profit_str}{suffix} | {} trade{}",
        summary.trade_count,
        if summary.trade_count == 1 { "" } else { "s" }
    );

    if summary.by_day.is_empty() {
        let _ = writeln!(
            out,
            "No trades found for this window. Run `pcb trades --scan-log <path-to-Client.txt>` to import trades."
        );
        return out;
    }

    for group in &summary.by_day {
        let d_earned = unit.format_amount(group.earned_div, cpd, epd);
        let d_spent = unit.format_amount(group.spent_div, cpd, epd);
        let d_net = unit.format_signed_amount(group.profit_div, cpd, epd);
        let _ = writeln!(out);
        let _ = writeln!(
            out,
            "--- {} ({}) | {} trade{} | Earned {d_earned}{suffix} | Spent {d_spent}{suffix} | Net {d_net}{suffix} ---",
            group.label,
            group.date_key,
            group.trades.len(),
            if group.trades.len() == 1 { "" } else { "s" }
        );
        let _ = writeln!(
            out,
            "  {:<44}  {:<18}  {:<8}  {:>6}  {:>8}",
            "Have <-> Want", "Player", "Source", "Dur", "Time"
        );
        for rec in &group.trades {
            let hw = truncate_chars(&format_have_want(rec), 44);
            let player = truncate_chars(&rec.player, 18);
            let _ = writeln!(
                out,
                "  {:<44}  {:<18}  {:<8}  {:>6}  {:>8}",
                hw,
                player,
                rec.source.label(),
                rec.duration_label(),
                format_trade_time(&rec.ts_utc)
            );
        }
    }

    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;
    use poe2_merchant::trades::{TRADES_SCHEMA_VERSION, TradeSource};

    #[test]
    fn format_trades_terminal_renders_kpis_and_have_want_rows() {
        let sell = TradeRecord {
            schema_version: TRADES_SCHEMA_VERSION,
            id: "tr-1".into(),
            ts_utc: "2026-12-18T14:30:00Z".into(),
            side: TradeSide::Sell,
            source: TradeSource::Whisper,
            player: "TraderOne".into(),
            item_name: "Woe Spur, Lattice Vest".into(),
            item_qty: 1,
            price_amount: 2.0,
            price_currency: "Divine Orb".into(),
            div_value: 2.0,
            chaos_per_div_at_time: 25.0,
            ex_per_div_at_time: 100.0,
            duration_secs: Some(32),
            raw_line: String::new(),
        };
        let buy = TradeRecord {
            schema_version: TRADES_SCHEMA_VERSION,
            id: "tr-2".into(),
            ts_utc: "2026-12-18T12:15:00Z".into(),
            side: TradeSide::Buy,
            source: TradeSource::Whisper,
            player: "TraderTwo".into(),
            item_name: "Enfolding Dawn".into(),
            item_qty: 1,
            price_amount: 25.0,
            price_currency: "Chaos Orb".into(),
            div_value: 1.0,
            chaos_per_div_at_time: 25.0,
            ex_per_div_at_time: 100.0,
            duration_secs: Some(42),
            raw_line: String::new(),
        };
        let now = Utc.with_ymd_and_hms(2026, 12, 18, 18, 0, 0).unwrap();
        let summary = summarize_trades(&[sell, buy], TradeTimeWindow::Days30, "", now);
        let text = format_trades_terminal(
            "Conquerors of Wraeclast",
            Path::new("trades.jsonl"),
            TradeTimeWindow::Days30,
            TradeDisplayUnit::Div,
            25.0,
            100.0,
            &summary,
            None,
            None,
        );
        assert!(text.contains("Earned 2.00d | Spent 1.00d | Profit +1.00d"));
        assert!(text.contains("1x Woe Spur, Lattice Vest <-> 2x Div"));
        assert!(text.contains("25x Chaos <-> 1x Enfolding Dawn"));
        assert!(text.contains("00:32"));
        assert!(text.contains("00:42"));
    }
}
