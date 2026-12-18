//! `pcb market` subcommand: ad-free terminal & JSON PoE2 Market / Currency Exchange browser
//! backed by `poe2_core::market_browser::MarketBrowserClient`.

use anyhow::{Result, bail};
use clap::{Args, ValueEnum};
use poe2_core::market_browser::{
    EXCHANGE_CATEGORIES, MarketBrowserClient, MarketCategory, MarketPriceUnit, MarketRow,
    MarketSort, UNIQUE_CATEGORIES, filter_and_sort_rows, format_volume_compact,
    load_market_favorites,
};
use serde::{Deserialize, Serialize};
use std::fmt::Write as _;
use std::path::Path;

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum, Default)]
pub enum MarketSortArg {
    #[default]
    Price,
    Volume,
    Change,
    Name,
}

impl From<MarketSortArg> for MarketSort {
    fn from(arg: MarketSortArg) -> Self {
        match arg {
            MarketSortArg::Price => Self::Price,
            MarketSortArg::Volume => Self::Volume24h,
            MarketSortArg::Change => Self::Change7d,
            MarketSortArg::Name => Self::Name,
        }
    }
}

#[derive(Args, Debug, Clone)]
pub struct MarketArgs {
    /// Market category slug (e.g. currency, breach, essences, delirium, abyss, fragments,
    /// forgemarks, runes, ritual, soul-cores, idols, uncut-gems, expedition, lineage-gems,
    /// verisium, armour, weapons, accessories, jewels, flasks, charms, tablets,
    /// precursor-tablets, sanctum-relics, favorites).
    #[arg(long, default_value = "currency")]
    pub category: String,
    /// Case-insensitive substring filter on item name / base type.
    #[arg(long)]
    pub search: Option<String>,
    /// Sort column (`price`, `volume`, `change`, `name`).
    #[arg(long, value_enum, default_value_t = MarketSortArg::Price)]
    pub sort: MarketSortArg,
    /// Sort ascending instead of descending.
    #[arg(long)]
    pub asc: bool,
    /// Maximum rows to display (0 = all).
    #[arg(long, default_value_t = 25)]
    pub top: usize,
    /// Force live refresh from poe.ninja (bypass 5-minute disk cache).
    #[arg(long)]
    pub refresh: bool,
    /// Emit structured JSON to stdout for agents.
    #[arg(long)]
    pub json: bool,
    /// League name (defaults to configured active league or "Conquerors of Wraeclast").
    #[arg(long)]
    pub league: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MarketCliReport {
    pub league: String,
    pub category: String,
    pub category_slug: String,
    pub fetched_at: String,
    pub ex_per_div: f64,
    pub chaos_per_div: f64,
    pub total_rows: usize,
    pub displayed_rows: usize,
    pub rows: Vec<MarketRow>,
}

pub fn run_market(args: &MarketArgs, league: &str, state_dir: &Path) -> Result<String> {
    let Some(category) = MarketCategory::from_slug(&args.category) else {
        let valid: Vec<&str> = EXCHANGE_CATEGORIES
            .iter()
            .chain(UNIQUE_CATEGORIES.iter())
            .map(|c| c.slug())
            .collect();
        bail!(
            "Unknown market category '{}'. Valid categories: favorites, {}",
            args.category,
            valid.join(", ")
        );
    };

    let client = MarketBrowserClient::new(state_dir);

    let (fetched_at, ex_per_div, chaos_per_div, raw_rows) = if category == MarketCategory::Favorites {
        let favs = load_market_favorites(state_dir, league);
        let mut snaps = client.load_all_cached_categories(league);
        if args.refresh {
            for cat in MarketCategory::all_fetchable() {
                let has_fav = snaps.get(&cat).is_some_and(|s| {
                    s.rows.iter().any(|r| favs.contains(&r.favorite_key()))
                });
                if has_fav
                    && let Ok(fresh) = client.fetch_category(league, cat, true)
                {
                    snaps.insert(cat, fresh);
                }
            }
        }
        let rows = MarketBrowserClient::collect_favorites_rows(&snaps, &favs);
        let latest = snaps.values().map(|s| s.fetched_at).max();
        let rates = snaps
            .get(&MarketCategory::Currency)
            .or_else(|| snaps.values().next())
            .map(|s| (s.ex_per_div, s.chaos_per_div))
            .unwrap_or((0.0, 0.0));
        (
            latest
                .map(|t| t.format("%Y-%m-%dT%H:%M:%SZ").to_string())
                .unwrap_or_else(|| "cached".to_string()),
            rates.0,
            rates.1,
            rows,
        )
    } else {
        let snap = client.fetch_category(league, category, args.refresh)?;
        (
            snap.fetched_at.format("%Y-%m-%dT%H:%M:%SZ").to_string(),
            snap.ex_per_div,
            snap.chaos_per_div,
            snap.rows,
        )
    };

    let mut rows = filter_and_sort_rows(
        &raw_rows,
        args.search.as_deref().unwrap_or(""),
        args.sort.into(),
        args.asc,
    );
    let total_rows = rows.len();
    if args.top > 0 && rows.len() > args.top {
        rows.truncate(args.top);
    }

    let report = MarketCliReport {
        league: league.to_string(),
        category: category.label().to_string(),
        category_slug: category.slug().to_string(),
        fetched_at,
        ex_per_div,
        chaos_per_div,
        total_rows,
        displayed_rows: rows.len(),
        rows,
    };

    if args.json {
        return Ok(serde_json::to_string_pretty(&report)?);
    }

    Ok(render_market_table(&report, category.is_unique()))
}

pub fn render_market_table(report: &MarketCliReport, is_unique: bool) -> String {
    let mut out = String::new();
    let _ = writeln!(
        out,
        "PoE2 Market · {} · {} ({}/{}) | 1 Div = {:.0} Ex / {:.1} Chaos | Updated {}",
        report.category,
        report.league,
        report.displayed_rows,
        report.total_rows,
        report.ex_per_div,
        report.chaos_per_div,
        report.fetched_at
    );
    if report.rows.is_empty() {
        let _ = writeln!(out, "  (no matching items)");
        return out;
    }

    let vol_hdr = if is_unique { "Listings" } else { "24h Vol" };
    let _ = writeln!(
        out,
        "  {:>3}  {:<36} {:>9} {:>9} {:>9} {:>10} {:>9}",
        "#", "Item", "Div", "Chaos", "Ex", vol_hdr, "7d %"
    );
    let _ = writeln!(out, "  {}", "-".repeat(94));

    for (i, row) in report.rows.iter().enumerate() {
        let (div_s, _) = row.format_price(MarketPriceUnit::Divine);
        let (chaos_s, _) = row.format_price(MarketPriceUnit::Chaos);
        let (ex_s, _) = row.format_price(MarketPriceUnit::Exalted);
        let vol_s = format_volume_compact(row.volume_24h, row.listing_count);
        let chg_s = format!("{:+.1}%", row.change_7d_pct);
        let name_trunc: String = if row.name.chars().count() > 36 {
            let mut s: String = row.name.chars().take(33).collect();
            s.push_str("...");
            s
        } else {
            row.name.clone()
        };
        let _ = writeln!(
            out,
            "  {:>3}  {:<36} {:>8}d {:>8}c {:>7}ex {:>10} {:>9}",
            i + 1,
            name_trunc,
            div_s,
            chaos_s,
            ex_s,
            vol_s,
            chg_s
        );
    }

    out
}
