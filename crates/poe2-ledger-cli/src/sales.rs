//! `pcb sales` & `pcb login` subcommands:
//! - `pcb login`: opens the isolated PoE2 sign-in popup (`msedge.exe` / `chrome.exe`),
//!   verifies `POESESSID` against `/api/trade2/history/{league}`, and stores it in
//!   Windows Credential Manager (`poe2-ledger/poesessid`).
//! - `pcb sales [--refresh] [--limit N] [--json]`: reads `POESESSID` from `POE_SID` or
//!   Windows Credential Manager, fetches/caches Ange Merchant sales (`ange_sales.json`),
//!   and prints Today / 24h / By Slot / Recent Sales or structured JSON.

use anyhow::{Context, Result, bail};
use chrono::{DateTime, Local, Utc};
use clap::Args;
use poe2_core::market::NinjaClient;
use poe2_merchant::{
    AngeSale, AngeSalesSnapshot, AngeSalesSummary, ange_sales_path, fetch_ange_sales_with_options,
    league_dir_under, load_ange_sales_cache, resolve_league_dir, verify_ange_session,
};
use poe2_win::credential::{normalize_poe_session, read_poe_session};
use poe2_win::poe_login::run_poe_login;
use serde::{Deserialize, Serialize};
use std::fmt::Write as _;
use std::path::Path;

#[derive(Args, Debug, Clone)]
pub struct SalesArgs {
    /// Bypass the 5-minute disk cache and force a fresh `/api/trade2/history` fetch.
    #[arg(long)]
    pub refresh: bool,
    /// Maximum number of recent sales rows to display (0 = all).
    #[arg(long, default_value_t = 25)]
    pub limit: usize,
    /// League name (defaults to configured active league or "Conquerors of Wraeclast").
    #[arg(long)]
    pub league: Option<String>,
    /// Emit structured JSON to stdout for scripts and AI agents.
    #[arg(long)]
    pub json: bool,
}

#[derive(Args, Debug, Clone)]
pub struct LoginArgs {
    /// League name used to verify the `POESESSID` session against `/api/trade2/history/{league}`.
    #[arg(long)]
    pub league: Option<String>,
    /// Emit structured JSON confirmation (never prints the raw cookie).
    #[arg(long)]
    pub json: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SalesCliReport {
    pub league: String,
    pub fetched_at_utc: String,
    pub cache_path: String,
    pub chaos_per_div: f64,
    pub ex_per_div: f64,
    pub summary: AngeSalesSummary,
    pub sales: Vec<AngeSale>,
}

fn resolve_poe_session_from_env_or_cred() -> Option<String> {
    if let Ok(raw) = std::env::var("POE_SID") {
        let norm = normalize_poe_session(&raw);
        if !norm.is_empty() {
            return Some(norm);
        }
    }
    read_poe_session()
}

pub fn run_login(args: &LoginArgs, league: &str) -> Result<String> {
    let verify_lg = league.to_string();
    let _sid = run_poe_login(move |sid| verify_ange_session(&verify_lg, sid))?;

    if args.json {
        serde_json::to_string_pretty(&serde_json::json!({
            "ok": true,
            "league": league,
            "storage": "Windows Credential Manager",
            "target": poe2_win::credential::POE_SESSION_CRED_TARGET,
        }))
        .context("serialize login confirmation")
    } else {
        Ok(format!(
            "Signed in to PoE for league \"{league}\" and saved verified session to Windows Credential Manager."
        ))
    }
}

pub fn run_sales(
    args: &SalesArgs,
    league: &str,
    explicit_state_dir: Option<&Path>,
    state_dir: &Path,
) -> Result<String> {
    let league_dir = match explicit_state_dir {
        Some(root) => league_dir_under(root, league),
        None => resolve_league_dir(league),
    };
    let cache_path = ange_sales_path(&league_dir);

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

    let snapshot: AngeSalesSnapshot = if let Some(sid) = resolve_poe_session_from_env_or_cred() {
        fetch_ange_sales_with_options(league, &sid, epd, cpd, &cache_path, args.refresh)
            .map_err(|e| anyhow::anyhow!("{e}"))?
    } else if !args.refresh
        && let Some(cached) = load_ange_sales_cache(&cache_path)
    {
        cached
    } else {
        bail!(
            "No PoE session found in POE_SID or Windows Credential Manager. Run `pcb login` first."
        );
    };

    let summary = snapshot.summarize(Utc::now());
    let limited_sales: Vec<AngeSale> = if args.limit == 0 {
        snapshot.sales.clone()
    } else {
        snapshot.sales.iter().take(args.limit).cloned().collect()
    };

    let report = SalesCliReport {
        league: snapshot.league.clone(),
        fetched_at_utc: snapshot.fetched_at_utc.clone(),
        cache_path: cache_path.display().to_string(),
        chaos_per_div: snapshot.chaos_per_div,
        ex_per_div: snapshot.ex_per_div,
        summary,
        sales: limited_sales,
    };

    if args.json {
        serde_json::to_string_pretty(&report).context("serialize SalesCliReport to JSON")
    } else {
        Ok(format_sales_terminal(&report))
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

fn format_local_ts(ts_utc: &str) -> String {
    if let Ok(dt) = DateTime::parse_from_rfc3339(ts_utc.trim()) {
        dt.with_timezone(&Local).format("%m-%d %H:%M").to_string()
    } else {
        truncate_chars(ts_utc.trim(), 11)
    }
}

pub fn format_sales_terminal(report: &SalesCliReport) -> String {
    let mut out = String::new();
    let s = &report.summary;
    let _ = writeln!(
        out,
        "=== Ange Merchant Sales ({}) | Synced: {} ===",
        report.league, report.fetched_at_utc
    );
    let _ = writeln!(
        out,
        "Today: {:.2}d ({} sales) | Last 24h: {:.2}d ({} sales) | Total Loaded: {:.2}d ({} sales)",
        s.today_div, s.today_count, s.h24_div, s.h24_count, s.total_div, s.total_count
    );

    if !s.by_slot.is_empty() {
        let slot_parts: Vec<String> = s
            .by_slot
            .iter()
            .take(8)
            .map(|(slot, cnt, div_v)| format!("{slot}: {div_v:.1}d ({cnt})"))
            .collect();
        let _ = writeln!(out, "By Slot: {}", slot_parts.join(" | "));
    }

    let _ = writeln!(out);
    if report.sales.is_empty() {
        let _ = writeln!(out, "No completed Ange Merchant sales recorded.");
        return out;
    }

    let _ = writeln!(
        out,
        "Recent Sales (showing {} of {}):",
        report.sales.len(),
        s.total_count
    );
    let _ = writeln!(
        out,
        "  {:<11} {:>8} {:<12} {:<30} Key Mods",
        "Time", "Price", "Slot", "Item"
    );
    let _ = writeln!(out, "  {}", "-".repeat(96));
    for sale in &report.sales {
        let time = format_local_ts(&sale.time_utc);
        let title = truncate_chars(&sale.display_title(), 30);
        let mods = truncate_chars(
            &sale
                .mods
                .iter()
                .take(2)
                .cloned()
                .collect::<Vec<_>>()
                .join(" · "),
            44,
        );
        let _ = writeln!(
            out,
            "  {:<11} {:>8} {:<12} {:<30} {}",
            time,
            truncate_chars(&sale.price_label, 8),
            truncate_chars(&sale.slot_label, 12),
            title,
            mods
        );
    }

    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;
    use poe2_merchant::{parse_ange_history_json, save_ange_sales_cache_atomic};

    #[test]
    fn sales_terminal_and_json_report_format_cached_snapshot() {
        let dir = std::env::temp_dir().join(format!("pcb-sales-cli-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let league = "Test League";
        let lg_dir = league_dir_under(&dir, league);
        std::fs::create_dir_all(&lg_dir).unwrap();

        let raw = serde_json::json!({
            "result": [
                {
                    "item_id": "s1",
                    "time": "2026-12-19T14:00:00Z",
                    "price": { "amount": 10, "currency": "divine" },
                    "item": {
                        "name": "Ghoul Road",
                        "baseType": "Sekhema Sandals",
                        "ilvl": 82,
                        "extended": { "category": "armour", "subcategories": ["boots"] },
                        "explicitMods": ["35% increased Movement Speed"]
                    }
                },
                {
                    "item_id": "s2",
                    "time": "2026-12-19T12:00:00Z",
                    "price": { "amount": 50, "currency": "chaos" },
                    "item": {
                        "name": "Bramble Song",
                        "baseType": "Tasalian Focus",
                        "ilvl": 81,
                        "extended": { "category": "armour", "subcategories": ["focus"] },
                        "explicitMods": ["+2 to Level of all Spell Skills"]
                    }
                }
            ]
        });
        let now = Utc.with_ymd_and_hms(2026, 12, 19, 15, 0, 0).unwrap();
        let snap = parse_ange_history_json(&raw, league, 100.0, 25.0, now);
        save_ange_sales_cache_atomic(&ange_sales_path(&lg_dir), &snap).unwrap();

        let summary = snap.summarize(now);
        let report = SalesCliReport {
            league: league.into(),
            fetched_at_utc: snap.fetched_at_utc.clone(),
            cache_path: ange_sales_path(&lg_dir).display().to_string(),
            chaos_per_div: 25.0,
            ex_per_div: 100.0,
            summary,
            sales: snap.sales.clone(),
        };
        let txt = format_sales_terminal(&report);
        assert!(txt.contains("Ange Merchant Sales (Test League)"));
        assert!(txt.contains("Today: 12.00d (2 sales)"));
        assert!(txt.contains("Boots: 10.0d (1)"));
        assert!(txt.contains("Ghoul Road"));
        assert!(txt.contains("10d"));
        assert!(txt.contains("50c"));

        let _ = std::fs::remove_dir_all(&dir);
    }
}
