//! `craft-stash` subcommand: Wisdom-tab Trade2 scanner + `poe2-craft-solver` triage,
//! 12x12 / 24x24 ASCII stash map (`C`=Craft, `S`=Sell, `J`=Junk, `.`=Empty), actionable ranked table,
//! and structured JSON output for agents.

use anyhow::{Context, Result, bail};
use clap::{Args, ValueEnum};
use poe2_core::craft_stash::{
    CraftStashScanOptions, format_compact_signed, format_compact_val, load_craft_stash_sheet,
    run_craft_stash_scan,
};
use poe2_merchant::{
    CRAFT_STASH_SHEET_FILENAME, CraftStashItem, CraftStashSheet, CraftTabSummary, CraftVerdict,
    craft_stash_sheet_path, normalize_grid_dim,
};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::fmt::Write as _;
use std::path::Path;

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum, Default)]
pub enum CraftStashFilterArg {
    #[default]
    All,
    Craft,
    Sell,
    Junk,
}

impl CraftStashFilterArg {
    pub fn matches(self, verdict: CraftVerdict) -> bool {
        match self {
            Self::All => true,
            Self::Craft => verdict == CraftVerdict::Craft,
            Self::Sell => verdict == CraftVerdict::Sell,
            Self::Junk => verdict == CraftVerdict::Junk,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::All => "all",
            Self::Craft => "craft",
            Self::Sell => "sell",
            Self::Junk => "junk",
        }
    }
}

#[derive(Args, Debug, Clone)]
pub struct CraftStashArgs {
    /// Run a live Trade2 Wisdom-tab buyout scan + craft solver pass and save `craft_stash_sheet.json`.
    #[arg(long)]
    pub refresh: bool,
    /// Bypass `craft_stash_item_cache.json` and perform a full clean Trade2 re-fetch + re-solve (with `--refresh`).
    #[arg(long)]
    pub force: bool,
    /// Re-evaluate cached Wisdom items from `craft_stash_item_cache.json` without hitting Trade2.
    #[arg(long)]
    pub cached: bool,
    /// Override PoE2 Trade2 account name (e.g. `Account#1234`); defaults to `craft_stash_config.json`.
    #[arg(long)]
    pub account: Option<String>,
    /// Override Trade2 buyout currency slug (default: `wisdom`).
    #[arg(long)]
    pub currency: Option<String>,
    /// Override comma-separated buyout prices (default: `997,998,999`).
    #[arg(long)]
    pub prices: Option<String>,
    /// Filter output to a single stash tab name.
    #[arg(long)]
    pub tab: Option<String>,
    /// Filter table rows by verdict (`all`, `craft`, `sell`, `junk`).
    #[arg(long, value_enum, default_value_t = CraftStashFilterArg::All)]
    pub filter: CraftStashFilterArg,
    /// Minimum net crafting profit in Divines; crafts below this are demoted from `CRAFT` to `SELL`/`JUNK` (default: 0.0).
    #[arg(long = "min-net", value_name = "DIV", default_value_t = 0.0)]
    pub min_net: f64,
    /// Emit structured JSON to stdout.
    #[arg(long)]
    pub json: bool,
    /// League name (defaults to configured active league or "Conquerors of Wraeclast").
    #[arg(long)]
    pub league: Option<String>,
}

/// Parse a comma-separated list of buyout prices (e.g. `"997,998,999"`).
pub fn parse_prices_csv(raw: &str) -> Result<Vec<u32>> {
    let mut out = Vec::new();
    for part in raw.split(',') {
        let trimmed = part.trim();
        if trimmed.is_empty() {
            continue;
        }
        let val = trimmed
            .parse::<u32>()
            .with_context(|| format!("Invalid price '{trimmed}' in --prices (expected integer)"))?;
        if val > 0 && !out.contains(&val) {
            out.push(val);
        }
    }
    if out.is_empty() {
        bail!("--prices must contain at least one positive integer (e.g. 997,998,999)");
    }
    Ok(out)
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CraftStashTabReport {
    #[serde(flatten)]
    pub summary: CraftTabSummary,
    pub items: Vec<CraftStashItem>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CraftStashReport {
    pub league: String,
    pub account: String,
    pub at_utc: String,
    pub chaos_per_div: f64,
    pub tab_filter: Option<String>,
    pub verdict_filter: String,
    pub done_ids: Vec<String>,
    pub tabs: Vec<CraftStashTabReport>,
    pub ranked_items: Vec<CraftStashItem>,
}

pub fn build_craft_stash_report(
    sheet: &CraftStashSheet,
    tab_filter: Option<&str>,
    filter: CraftStashFilterArg,
) -> CraftStashReport {
    let mut tabs = Vec::new();
    let mut ranked_items = Vec::new();

    for tab_name in sheet.matching_tabs(tab_filter) {
        let summary = sheet.tab_summary(&tab_name);
        let items: Vec<CraftStashItem> = sheet
            .items_for_tab(&tab_name)
            .into_iter()
            .cloned()
            .collect();
        for it in &items {
            if !sheet.done_ids.contains(&it.id) && filter.matches(it.verdict) {
                ranked_items.push(it.clone());
            }
        }
        tabs.push(CraftStashTabReport { summary, items });
    }

    // Sort ranked table: CRAFT (highest net gain desc) -> SELL (highest as-is desc) -> JUNK (tab/coord)
    ranked_items.sort_by(|a, b| {
        let rank = |v: CraftVerdict| match v {
            CraftVerdict::Craft => 0u8,
            CraftVerdict::Sell => 1u8,
            CraftVerdict::Junk => 2u8,
        };
        rank(a.verdict)
            .cmp(&rank(b.verdict))
            .then_with(|| match a.verdict {
                CraftVerdict::Craft => b.net_gain_d.total_cmp(&a.net_gain_d),
                CraftVerdict::Sell => b.as_is_d.total_cmp(&a.as_is_d),
                CraftVerdict::Junk => a.tab.cmp(&b.tab).then_with(|| (a.y, a.x).cmp(&(b.y, b.x))),
            })
            .then_with(|| a.tab.cmp(&b.tab))
            .then_with(|| (a.y, a.x).cmp(&(b.y, b.x)))
    });

    let mut done_ids: Vec<String> = sheet.done_ids.iter().cloned().collect();
    done_ids.sort();

    CraftStashReport {
        league: sheet.league.clone(),
        account: sheet.account.clone(),
        at_utc: sheet.at_utc.clone(),
        chaos_per_div: sheet.effective_cpd(),
        tab_filter: tab_filter.map(str::to_string),
        verdict_filter: filter.as_str().to_string(),
        done_ids,
        tabs,
        ranked_items,
    }
}

/// Render a crisp 12x12 or 24x24 ASCII stash map (`C`=Craft, `S`=Sell, `J`=Junk, `.`=Empty, `ok`=Done).
pub fn render_craft_stash_ascii_grid(
    items: &[CraftStashItem],
    done_ids: &HashSet<&str>,
    grid_dim: u32,
) -> String {
    let norm_dim = normalize_grid_dim(grid_dim);
    let dim = norm_dim as usize;
    let mut cells: Vec<Vec<&'static str>> = vec![vec!["."; dim]; dim];

    for it in items {
        let Some(bounds) = it.cell_bounds(norm_dim) else {
            continue;
        };
        let tok = if done_ids.contains(it.id.as_str()) {
            "ok"
        } else {
            match it.verdict {
                CraftVerdict::Craft => "C",
                CraftVerdict::Sell => "S",
                CraftVerdict::Junk => "J",
            }
        };
        for dy in 0..(bounds.h as usize) {
            let cy = bounds.y as usize + dy;
            for dx in 0..(bounds.w as usize) {
                let cx = bounds.x as usize + dx;
                if dx == 0 && dy == 0 {
                    cells[cy][cx] = tok;
                } else if cells[cy][cx] == "." {
                    cells[cy][cx] = ":";
                }
            }
        }
    }

    const CELL_W: usize = 3;
    let mut out = String::new();

    let _ = write!(out, "    |");
    for c in 1..=dim {
        let lbl = format!("{c:02}");
        let _ = write!(out, "{lbl:^CELL_W$}|");
    }
    let _ = writeln!(out);

    let _ = write!(out, "----+");
    for _ in 0..dim {
        let _ = write!(out, "{:-<CELL_W$}+", "");
    }
    let _ = writeln!(out);

    for (r_idx, row) in cells.iter().enumerate() {
        let r_lbl = format!("R{:02}", r_idx + 1);
        let _ = write!(out, "{r_lbl:<4}|");
        for cell in row {
            let _ = write!(out, "{cell:^CELL_W$}|");
        }
        let _ = writeln!(out);
    }

    out
}

fn truncate_str(s: &str, max_chars: usize) -> String {
    let mut chars = s.chars();
    let head: String = chars.by_ref().take(max_chars).collect();
    if chars.next().is_some() && max_chars >= 3 {
        let trimmed: String = head.chars().take(max_chars - 3).collect();
        format!("{trimmed}...")
    } else {
        head
    }
}

pub fn format_craft_stash_terminal(report: &CraftStashReport) -> String {
    let mut out = String::new();
    let done_set: HashSet<&str> = report.done_ids.iter().map(String::as_str).collect();
    let cpd = report.chaos_per_div;

    let updated = if report.at_utc.is_empty() {
        "n/a"
    } else {
        &report.at_utc
    };
    let _ = writeln!(
        out,
        "=== Craft Stash (Wisdom Tabs) — {} | Updated: {} ===",
        report.league, updated
    );
    let _ = writeln!(
        out,
        "Legend: C = CRAFT | S = SELL | J = JUNK | ok = DONE | : = multi-cell | . = empty (In-game HUD: F7)"
    );

    if report.tabs.is_empty() {
        let _ = writeln!(out);
        if let Some(ref filter) = report.tab_filter {
            let _ = writeln!(out, "No Craft Stash tab matched --tab \"{filter}\".");
        } else {
            let _ = writeln!(
                out,
                "No items in craft_stash_sheet.json (run `pcb craft-stash --refresh` to scan Wisdom tabs)."
            );
        }
        return out;
    }

    for tab in &report.tabs {
        let s = &tab.summary;
        let _ = writeln!(out);
        let _ = writeln!(
            out,
            "--- Tab \"{}\" ({}x{}) | total={} | CRAFT={} ({} left) | SELL={} ({} left) | JUNK={} ({} left) ---",
            s.name,
            s.grid,
            s.grid,
            s.total,
            s.craft,
            s.pending_craft,
            s.sell,
            s.pending_sell,
            s.junk,
            s.pending_junk,
        );
        out.push_str(&render_craft_stash_ascii_grid(&tab.items, &done_set, s.grid));
    }

    let _ = writeln!(out);
    if report.ranked_items.is_empty() {
        let _ = writeln!(
            out,
            "Ranked Items (filter={}): none pending.",
            report.verdict_filter
        );
    } else {
        let _ = writeln!(
            out,
            "Ranked Actionable Items (filter={}, {} pending):",
            report.verdict_filter,
            report.ranked_items.len()
        );
        let _ = writeln!(
            out,
            "  {:<12} {:<11} {:<5} {:<6} {:>7} {:>7} {:>8}  {:<26}  Item",
            "Tab", "Coord", "Verd", "Tag", "As-Is", "EV", "Net", "Best Move"
        );
        let _ = writeln!(out, "  {}", "-".repeat(112));
        for it in &report.ranked_items {
            let as_is = format_compact_val(it.as_is_d, cpd);
            let ev = format_compact_val(it.opt_ev_d, cpd);
            let net = if it.verdict == CraftVerdict::Craft {
                format_compact_signed(it.net_gain_d, cpd)
            } else {
                "-".to_string()
            };
            let _ = writeln!(
                out,
                "  {:<12} {:<11} {:<5} {:<6} {:>7} {:>7} {:>8}  {:<26}  {}",
                truncate_str(&it.tab, 12),
                it.coord_label(),
                it.verdict.as_str(),
                truncate_str(&it.short_tag, 6),
                as_is,
                ev,
                net,
                truncate_str(&it.best_move, 26),
                truncate_str(&it.display_label(), 32),
            );
        }
    }

    out
}

pub fn run_craft_stash(
    args: &CraftStashArgs,
    league: &str,
    state_dir: &Path,
    data_dir: &Path,
) -> Result<String> {
    let prices_override = match args.prices.as_deref() {
        Some(csv) => Some(parse_prices_csv(csv)?),
        None => None,
    };

    let mut sheet = if args.refresh || args.cached {
        let opts = CraftStashScanOptions {
            league: league.to_string(),
            state_dir: state_dir.to_path_buf(),
            data_dir: data_dir.to_path_buf(),
            account_override: args.account.clone(),
            currency_override: args.currency.clone(),
            prices_override,
            from_cache_only: args.cached && !args.refresh,
            force_rescan: args.force,
            min_craft_net_div: args.min_net.max(0.0),
        };
        let trade = poe2_core::market::TradeClient::with_state_dir(state_dir)
            .with_session_cookie(poe2_win::credential::read_poe_session());
        run_craft_stash_scan(&opts, Some(&trade))?
    } else {
        match load_craft_stash_sheet(state_dir, league) {
            Some(s) => s,
            None => {
                let expected = craft_stash_sheet_path(state_dir, league);
                bail!(
                    "No {CRAFT_STASH_SHEET_FILENAME} found at {}. Run `pcb craft-stash --refresh` to scan your Wisdom tabs.",
                    expected.display()
                );
            }
        }
    };

    if args.min_net.is_finite() && args.min_net > 0.0 {
        let cpd = sheet.effective_cpd();
        let junk_floor_d = 2.0 / cpd;
        for it in &mut sheet.items {
            if it.verdict == CraftVerdict::Craft && it.net_gain_d < args.min_net - 1e-9 {
                it.verdict = if it.as_is_d >= junk_floor_d {
                    CraftVerdict::Sell
                } else {
                    CraftVerdict::Junk
                };
                if it.verdict == CraftVerdict::Sell {
                    it.short_tag = "SELL".to_string();
                    it.best_move = "Sell As-Is".to_string();
                } else {
                    it.short_tag = "JUNK".to_string();
                    it.best_move = "Vendor for Gold".to_string();
                }
            }
        }
    }

    let report = build_craft_stash_report(&sheet, args.tab.as_deref(), args.filter);
    if args.json {
        serde_json::to_string_pretty(&report)
            .context("Failed to serialize CraftStashReport to JSON")
    } else {
        Ok(format_craft_stash_terminal(&report))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use poe2_merchant::{CRAFT_STASH_SCHEMA_VERSION, CraftStashTabMeta, OrbBucket};
    use std::collections::HashMap;

    fn sample_sheet() -> CraftStashSheet {
        let mut tabs = HashMap::new();
        tabs.insert(
            "Wisdom1".into(),
            CraftStashTabMeta {
                name: "Wisdom1".into(),
                grid: 12,
                total: 3,
                craft: 1,
                sell: 1,
                junk: 1,
            },
        );
        CraftStashSheet {
            schema_version: CRAFT_STASH_SCHEMA_VERSION,
            at_utc: "2026-12-18T12:00:00Z".into(),
            league: "Conquerors of Wraeclast".into(),
            account: "TestExile#1234".into(),
            chaos_per_div: 25.0,
            grid_rect: None,
            tabs,
            items: vec![
                CraftStashItem {
                    id: "c1".into(),
                    name: "Ghoul Tread".into(),
                    base: "Sekhema Sandals".into(),
                    rarity: "Rare".into(),
                    ilvl: 82,
                    slot: "Boots (INT)".into(),
                    tab: "Wisdom1".into(),
                    x: 0,
                    y: 0,
                    w: 2,
                    h: 2,
                    price_tag: "999 wisdom".into(),
                    verdict: CraftVerdict::Craft,
                    orb_bucket: OrbBucket::Essence,
                    short_tag: "HORROR".into(),
                    as_is_d: 1.5,
                    opt_ev_d: 4.2,
                    net_gain_d: 2.7,
                    step_cost_d: 0.7,
                    best_move: "Essence of Horror".into(),
                    top_kind: "HORROR".into(),
                    summary_line: String::new(),
                    item_text: String::new(),
                },
                CraftStashItem {
                    id: "s1".into(),
                    name: "Storm Ring".into(),
                    base: "Sapphire Ring".into(),
                    rarity: "Rare".into(),
                    ilvl: 81,
                    slot: "Ring".into(),
                    tab: "Wisdom1".into(),
                    x: 2,
                    y: 0,
                    w: 1,
                    h: 1,
                    price_tag: "998 wisdom".into(),
                    verdict: CraftVerdict::Sell,
                    orb_bucket: OrbBucket::SellAsIs,
                    short_tag: "SELL".into(),
                    as_is_d: 1.4,
                    opt_ev_d: 1.4,
                    net_gain_d: 0.0,
                    step_cost_d: 0.0,
                    best_move: "Sell As-Is".into(),
                    top_kind: "STOP".into(),
                    summary_line: String::new(),
                    item_text: String::new(),
                },
                CraftStashItem {
                    id: "j1".into(),
                    name: "Brick Gloves".into(),
                    base: "Suede Bracers".into(),
                    rarity: "Rare".into(),
                    ilvl: 68,
                    slot: "Gloves (DEX)".into(),
                    tab: "Wisdom1".into(),
                    x: 4,
                    y: 0,
                    w: 2,
                    h: 2,
                    price_tag: "997 wisdom".into(),
                    verdict: CraftVerdict::Junk,
                    orb_bucket: OrbBucket::Junk,
                    short_tag: "JUNK".into(),
                    as_is_d: 0.02,
                    opt_ev_d: 0.02,
                    net_gain_d: 0.0,
                    step_cost_d: 0.0,
                    best_move: "Vendor for Gold".into(),
                    top_kind: "STOP".into(),
                    summary_line: String::new(),
                    item_text: String::new(),
                },
            ],
            done_ids: HashSet::new(),
        }
    }

    #[test]
    fn parse_prices_csv_handles_whitespace_and_rejects_invalid() {
        assert_eq!(parse_prices_csv("997, 998, 999").unwrap(), vec![997, 998, 999]);
        assert_eq!(parse_prices_csv("999,999").unwrap(), vec![999]);
        assert!(parse_prices_csv("").is_err());
        assert!(parse_prices_csv("abc").is_err());
    }

    #[test]
    fn ascii_grid_and_terminal_report_render_c_s_j_and_table() {
        let sheet = sample_sheet();
        let rep = build_craft_stash_report(&sheet, None, CraftStashFilterArg::All);
        let txt = format_craft_stash_terminal(&rep);
        assert!(txt.contains("Tab \"Wisdom1\" (12x12)"));
        assert!(txt.contains("| C | : | S | . | J | : |"));
        assert!(txt.contains("HORROR"));
        assert!(txt.contains("Essence of Horror"));
        assert!(txt.contains("F7"));
    }
}
