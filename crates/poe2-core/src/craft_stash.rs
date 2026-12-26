//! Shared Craft Stash (Wisdom Tabs) Trade2 scanner, `poe2-craft-solver` batch evaluator,
//! and Direct2D 1440p `HudScene` overlay builder (`F7`).
//!
//! Callable from BOTH the `pcb craft-stash` CLI and the native GPUI **"Scan Wisdom Tabs"** button.

use crate::market::{NinjaClient, PriceBook, TradeClient, TradeStashEntry};
use crate::models::{GameView, HudLabel, HudScene, PixelBox, PriceTier};
use crate::state::{HudTheme, league_state_dir};
use anyhow::{Context, Result, bail};
use chrono::Utc;
use poe2_craft_solver::{CraftSolverEngine, LeafValuator, ModPools, SolveReport, SolverPrices};
use poe2_merchant::live_surface::{
    LiveSurfaceValuator, SUPPORTED_SURFACE_SLOTS, load_live_surface,
};
use poe2_merchant::paths::live_surface_path;
use poe2_merchant::{
    CRAFT_STASH_SCHEMA_VERSION, CraftStashConfig, CraftStashItem, CraftStashSheet,
    CraftStashTabMeta, CraftVerdict, DEFAULT_GRID_DIM, DoneState, OrbBucket, QUAD_GRID_DIM,
    craft_stash_config_path, craft_stash_done_path, craft_stash_sheet_path, format_listable_price,
    is_corrupted_item_text, normalize_grid_dim, short_tag_for_move,
};
use rayon::prelude::*;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::SystemTime;

/// Minimum net EV gain (in Divines) over stopping required to recommend crafting (`~1c`).
pub const MIN_CRAFT_NET_GAIN_D: f64 = 0.05;

/// Parameters for running a live Craft Stash (Wisdom Tabs) Trade2 scan + solve.
#[derive(Debug, Clone)]
pub struct CraftStashScanOptions {
    pub league: String,
    pub state_dir: PathBuf,
    pub data_dir: PathBuf,
    pub account_override: Option<String>,
    pub currency_override: Option<String>,
    pub prices_override: Option<Vec<u32>>,
    pub from_cache_only: bool,
    pub force_rescan: bool,
    /// Optional minimum net crafting profit in Divines (`0.0` = use default `MIN_CRAFT_NET_GAIN_D`).
    pub min_craft_net_div: f64,
}

/// Locate a league-scoped solver artifact (`eval_trees_1_0.bin` or `poe2db_1_0.json`) in
/// `league_state_dir(&state_dir, &league)` first, falling back to `data_dir`.
pub fn resolve_solver_artifact(
    state_dir: &Path,
    data_dir: &Path,
    league: &str,
    filename: &str,
) -> Option<PathBuf> {
    let league_path = league_state_dir(state_dir, league).join(filename);
    if league_path.is_file() {
        return Some(league_path);
    }
    let data_path = data_dir.join(filename);
    if data_path.is_file() {
        return Some(data_path);
    }
    None
}

/// Build live dynamic [`SolverPrices`] from ALL entries in a `poe.ninja` [`PriceBook`].
/// Falls back to `fallback_cpd` / `fallback_epd` when the book lacks exchange rates,
/// and never invents hardcoded prices for missing currencies.
pub fn solver_prices_from_book_with_fallback(
    book: &PriceBook,
    fallback_cpd: f64,
    fallback_epd: f64,
) -> SolverPrices {
    let cpd = if book.chaos_per_div.is_finite() && book.chaos_per_div > 0.0 {
        book.chaos_per_div
    } else if fallback_cpd.is_finite() && fallback_cpd > 0.0 {
        fallback_cpd
    } else {
        22.5
    };
    let epd = if book.ex_per_div.is_finite() && book.ex_per_div > 0.0 {
        book.ex_per_div
    } else if fallback_epd.is_finite() && fallback_epd > 0.0 {
        fallback_epd
    } else {
        250.0
    };
    let mut pr = SolverPrices::empty(cpd, epd);
    for (name, p) in &book.by_name {
        let chaos = if p.chaos.is_finite() && p.chaos > 0.0 {
            Some(p.chaos)
        } else if p.divine.is_finite() && p.divine > 0.0 {
            Some(p.divine * cpd)
        } else if p.exalted.is_finite() && p.exalted > 0.0 && epd > 0.0 {
            Some((p.exalted / epd) * cpd)
        } else {
            None
        };
        if let Some(c) = chaos {
            pr.insert(name, c);
        }
    }
    pr
}

/// Build live dynamic [`SolverPrices`] from a cached `poe.ninja` [`PriceBook`].
pub fn solver_prices_from_book(book: &PriceBook) -> SolverPrices {
    solver_prices_from_book_with_fallback(book, 0.0, 0.0)
}

/// Format a Divine value compactly for tiles/HUD (`1.4d`, `18c`, `1.2c`).
pub fn format_compact_val(div: f64, cpd: f64) -> String {
    let eff_cpd = if cpd.is_finite() && cpd > 0.0 {
        cpd
    } else {
        22.5
    };
    if div.abs() < 0.85 {
        let c = div * eff_cpd;
        if c.abs() < 10.0 {
            format!("{c:.1}c")
        } else {
            format!("{c:.0}c")
        }
    } else if div.abs() >= 10.0 {
        format!("{div:.1}d")
    } else {
        format!("{div:.2}d")
    }
}

/// Format a signed Divine delta compactly (`+1.8d`, `+12c`).
pub fn format_compact_signed(div: f64, cpd: f64) -> String {
    let eff_cpd = if cpd.is_finite() && cpd > 0.0 {
        cpd
    } else {
        22.5
    };
    let sign = if div >= 0.0 { "+" } else { "-" };
    let abs_d = div.abs();
    if abs_d < 0.85 {
        let c = abs_d * eff_cpd;
        if c < 10.0 {
            format!("{sign}{c:.1}c")
        } else {
            format!("{sign}{c:.0}c")
        }
    } else if abs_d >= 10.0 {
        format!("{sign}{abs_d:.1}d")
    } else {
        format!("{sign}{abs_d:.2}d")
    }
}

/// Classify a solved [`TradeStashEntry`] into a [`CraftStashItem`] with verdict, orb bucket,
/// short badge tag, and human-readable summary line.
pub fn classify_solved_item(entry: &TradeStashEntry, report: &SolveReport) -> CraftStashItem {
    classify_solved_item_with_prices(entry, report, None)
}

/// Classify a solved [`TradeStashEntry`] with optional live `poe.ninja` [`SolverPrices`] lookup so
/// non-gear items (e.g. currencies like `Bloodvial of Eldra` or Reliquary Keys whose `slot_key` is
/// empty/unknown/non-craftable) are NEVER marked `JUNK` (`Vendor for Gold`).
pub fn classify_solved_item_with_prices(
    entry: &TradeStashEntry,
    report: &SolveReport,
    prices: Option<&SolverPrices>,
) -> CraftStashItem {
    classify_solved_item_with_min_net(entry, report, prices, 0.0)
}

/// Format a clear, actionable diagnostic when a Merchant or Craft Stash Trade2 scan finds `0`
/// matching items, surfacing any discovered public tabs / price-tags or active rate-limit cooldown.
pub fn format_empty_tab_diagnostic(
    scan_kind: &str,
    account: &str,
    league: &str,
    expected_filter: &str,
    discovered_tabs: &[String],
    discovered_price_tags: &[String],
    rate_limit_cooldown_secs: Option<u64>,
) -> String {
    let mut tabs: Vec<String> = discovered_tabs
        .iter()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect();
    tabs.sort();
    tabs.dedup();

    let mut tags: Vec<String> = discovered_price_tags
        .iter()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect();
    tags.sort();
    tags.dedup();

    let mut msg = format!(
        "0 {scan_kind} items matched for '{account}' in '{league}' (expected: {expected_filter})."
    );

    if let Some(secs) = rate_limit_cooldown_secs
        && secs > 0
    {
        msg.push_str(&format!(
            " Active GGG Trade2 rate-limit cooldown ({secs}s remaining) may have blocked results — wait and retry."
        ));
    }

    if !tabs.is_empty() || !tags.is_empty() {
        let mut parts = Vec::new();
        if !tabs.is_empty() {
            parts.push(format!("public tabs discovered: [{}]", tabs.join(", ")));
        }
        if !tags.is_empty() {
            parts.push(format!("price tags seen: [{}]", tags.join(", ")));
        }
        msg.push_str(&format!(
            " Observed {} — likely cause: mismatched tab name or price-tag currency/amount (verify your public tab buyout tag or craft_stash_config.json).",
            parts.join("; ")
        ));
    } else {
        msg.push_str(
            " No public tabs or buyout price tags were discovered — likely causes: (1) tab is not set to Public or lacks a matching price tag, (2) account name (including #discriminator) or league does not match, or (3) Trade2 indexing delay / rate-limit.",
        );
    }

    msg
}

/// Classify a solved [`TradeStashEntry`] honoring an explicit `min_craft_net_div` profit floor:
/// items whose best craft net EV falls below `min_craft_net_div` are demoted from `CRAFT` to
/// `SELL` (or `JUNK` if below the `2c` vendor floor).
pub fn classify_solved_item_with_min_net(
    entry: &TradeStashEntry,
    report: &SolveReport,
    prices: Option<&SolverPrices>,
    min_craft_net_div: f64,
) -> CraftStashItem {
    let cpd = if report.chaos_per_div.is_finite() && report.chaos_per_div > 0.0 {
        report.chaos_per_div
    } else if let Some(pr) = prices
        && pr.cpd.is_finite()
        && pr.cpd > 0.0
    {
        pr.cpd
    } else {
        22.5
    };
    let slot_trim = report.slot_key.trim();

    // High-roll / roll-sensitive Unique guard: NEVER blindly mark JUNK or undercut to poe.ninja floor.
    if let Some(uroll) =
        poe2_merchant::analyze_unique_rolls(&entry.item_text).filter(|r| r.is_high_roll)
    {
        let display_name = if !entry.name.trim().is_empty() {
            entry.name.clone()
        } else if !uroll.name.trim().is_empty() {
            uroll.name.clone()
        } else {
            entry.base_type.clone()
        };
        let base = if !entry.base_type.trim().is_empty() {
            entry.base_type.clone()
        } else if !uroll.base_type.trim().is_empty() {
            uroll.base_type.clone()
        } else {
            display_name.clone()
        };
        let ninja_div = prices
            .and_then(|pr| {
                pr.price_chaos(&display_name)
                    .or_else(|| pr.price_chaos(&base))
            })
            .map(|ch| ch / cpd)
            .unwrap_or(0.0);
        let as_is_d = report.current_value_d.max(0.0).max(ninja_div);
        let summary_line = if uroll.range_mod_count > 0 {
            format!("High-roll Unique ({:.0}% roll) — check Trade2", uroll.roll_pct)
        } else {
            format!("High-roll Unique ({display_name}) — check Trade2")
        };
        return CraftStashItem {
            id: entry.id.clone(),
            name: display_name,
            base,
            rarity: entry.rarity.clone(),
            ilvl: if entry.ilvl > 0 {
                entry.ilvl
            } else {
                report.ilvl
            },
            slot: if slot_trim.is_empty() {
                "Unique".to_string()
            } else {
                slot_trim.to_string()
            },
            tab: entry.tab.clone(),
            x: entry.x,
            y: entry.y,
            w: entry.w.max(1),
            h: entry.h.max(1),
            price_tag: entry.price_tag.clone(),
            verdict: CraftVerdict::Sell,
            orb_bucket: OrbBucket::SellAsIs,
            short_tag: "CHK".to_string(),
            as_is_d,
            opt_ev_d: as_is_d,
            net_gain_d: 0.0,
            step_cost_d: 0.0,
            best_move: "Check Trade2 (high-roll Unique)".to_string(),
            top_kind: "STOP".to_string(),
            summary_line,
            item_text: entry.item_text.clone(),
        };
    }
    let is_non_gear = slot_trim.is_empty()
        || slot_trim.eq_ignore_ascii_case("Unknown")
        || slot_trim.eq_ignore_ascii_case("Non-Craftable")
        || entry.rarity.eq_ignore_ascii_case("Currency")
        || entry.rarity.eq_ignore_ascii_case("Gem");
    if is_non_gear {
        let display_name = if !entry.name.trim().is_empty() {
            entry.name.clone()
        } else {
            entry.base_type.clone()
        };
        let base = if !entry.base_type.trim().is_empty() {
            entry.base_type.clone()
        } else {
            display_name.clone()
        };
        let ninja_chaos = prices.and_then(|pr| {
            pr.price_chaos(&base)
                .or_else(|| pr.price_chaos(&display_name))
        });
        let (as_is_d, short_tag, best_move, summary_line) = match ninja_chaos {
            Some(ch) if ch > 0.0 => {
                let d = ch / cpd;
                (
                    d,
                    "SELL".to_string(),
                    "Sell As-Is".to_string(),
                    format!("Sell As-Is {} (poe.ninja)", format_listable_price(d, cpd)),
                )
            }
            _ => (
                0.0,
                "CHECK".to_string(),
                "Inspect manually (non-gear)".to_string(),
                "Non-gear item — inspect manually (never auto-vendor)".to_string(),
            ),
        };
        return CraftStashItem {
            id: entry.id.clone(),
            name: display_name,
            base,
            rarity: entry.rarity.clone(),
            ilvl: entry.ilvl,
            slot: if slot_trim.is_empty() {
                "Non-Gear".to_string()
            } else {
                slot_trim.to_string()
            },
            tab: entry.tab.clone(),
            x: entry.x,
            y: entry.y,
            w: entry.w.max(1),
            h: entry.h.max(1),
            price_tag: entry.price_tag.clone(),
            verdict: CraftVerdict::Sell,
            orb_bucket: OrbBucket::Other,
            short_tag,
            as_is_d,
            opt_ev_d: as_is_d,
            net_gain_d: 0.0,
            step_cost_d: 0.0,
            best_move,
            top_kind: "STOP".to_string(),
            summary_line,
            item_text: entry.item_text.clone(),
        };
    }

    let junk_floor_d = 2.0 / cpd;
    let is_live_surface = report.engine.contains("Live Trade2 Surface");
    let as_is_d = report.current_value_d.max(0.0);

    let top = report.ranked_lines.first();
    let top_kind = top.map(|m| m.kind.as_str()).unwrap_or("STOP");
    let mut opt_ev_d = top.map(|m| m.ev_d).unwrap_or(as_is_d);
    let step_cost_d = top.map(|m| m.cost_d).unwrap_or(0.0);
    let mut net_gain_d = top.map(|m| m.gain_d).unwrap_or(opt_ev_d - as_is_d);

    if let Some(ref mdp) = report.mdp
        && !top_kind.eq_ignore_ascii_case("STOP")
        && mdp.optimal_ev_d > opt_ev_d
    {
        opt_ev_d = mdp.optimal_ev_d;
        net_gain_d = opt_ev_d - as_is_d;
    }

    let is_stop = top_kind.eq_ignore_ascii_case("STOP");
    let is_vendor_kind = top_kind.eq_ignore_ascii_case("VENDOR");
    let eff_min_net = if min_craft_net_div.is_finite() && min_craft_net_div > 0.0 {
        MIN_CRAFT_NET_GAIN_D.max(min_craft_net_div)
    } else {
        MIN_CRAFT_NET_GAIN_D
    };
    let below_custom_min = min_craft_net_div.is_finite()
        && min_craft_net_div > 0.0
        && !is_stop
        && !is_vendor_kind
        && net_gain_d >= MIN_CRAFT_NET_GAIN_D
        && net_gain_d < eff_min_net - 1e-9;

    // Uncovered-slot safety gate: when a Live Trade2 Surface was NOT used (either an
    // unsupported slot like Spear / Sacrificial Regalia, or a supported slot falling back
    // to offline GBDT because its surface hasn't been warmed yet like unwarmed Jewels),
    // offline GBDT estimates are unverified against live Trade2 comps and MUST NEVER promote
    // speculative `CRAFT` verdicts!
    let unverified_gbdt_only = !is_live_surface
        && !report.corrupted
        && (report.engine.contains("GBDT")
            || !poe2_merchant::live_surface::is_live_surface_supported(slot_trim));
    if unverified_gbdt_only {
        opt_ev_d = as_is_d;
        net_gain_d = 0.0;
    }

    let verdict = if report.vendor_for_gold
        || opt_ev_d < junk_floor_d
        || is_vendor_kind
        || (is_stop && as_is_d < junk_floor_d)
    {
        CraftVerdict::Junk
    } else if !unverified_gbdt_only && !is_stop && net_gain_d >= eff_min_net - 1e-9 {
        CraftVerdict::Craft
    } else if as_is_d >= junk_floor_d {
        CraftVerdict::Sell
    } else {
        CraftVerdict::Junk
    };

    let best_move = match verdict {
        CraftVerdict::Junk => "Vendor for Gold".to_string(),
        CraftVerdict::Sell if unverified_gbdt_only => "Check Trade2 (no live surface)".to_string(),
        CraftVerdict::Sell => "Sell As-Is".to_string(),
        CraftVerdict::Craft => match top {
            Some(mv) if !mv.target_mod_text.is_empty() && mv.target_mode != "none" => {
                format!("{} -> {}", mv.short_name, mv.target_mod_text)
            }
            Some(mv) => mv.short_name.clone(),
            None => "Craft".to_string(),
        },
    };

    let orb_bucket = OrbBucket::classify(verdict, top_kind, &best_move);
    let short_tag = if unverified_gbdt_only && verdict == CraftVerdict::Sell {
        "CHK".to_string()
    } else {
        short_tag_for_move(verdict, top_kind, &best_move)
    };

    let summary_line = match verdict {
        CraftVerdict::Junk => {
            format!(
                "Vendor for Gold (<2c; est {})",
                format_compact_val(opt_ev_d, cpd)
            )
        }
        CraftVerdict::Sell if unverified_gbdt_only => {
            format!(
                "No Live Surface for {} (offline GBDT est {} — check Trade2)",
                slot_trim,
                format_listable_price(as_is_d, cpd),
            )
        }
        CraftVerdict::Sell if below_custom_min => {
            let skipped = top.map(|m| m.short_name.as_str()).unwrap_or("craft");
            format!(
                "Sell As-Is {} (best {} < {} min: {skipped})",
                format_listable_price(as_is_d, cpd),
                poe2_craft_solver::fmt_craft_net_div(net_gain_d),
                poe2_craft_solver::fmt_min_div_threshold(min_craft_net_div),
            )
        }
        CraftVerdict::Sell => {
            format!("Sell As-Is {}", format_listable_price(as_is_d, cpd))
        }
        CraftVerdict::Craft => {
            format!(
                "{} | EV {} ({} net, cost {})",
                best_move,
                format_compact_val(opt_ev_d, cpd),
                format_compact_signed(net_gain_d, cpd),
                format_compact_val(step_cost_d, cpd),
            )
        }
    };

    let display_name = if !entry.name.trim().is_empty() {
        entry.name.clone()
    } else if !report.item_name.trim().is_empty() {
        report.item_name.clone()
    } else {
        entry.base_type.clone()
    };

    let base = if !entry.base_type.trim().is_empty() {
        entry.base_type.clone()
    } else {
        report.base_type.clone()
    };

    CraftStashItem {
        id: entry.id.clone(),
        name: display_name,
        base,
        rarity: entry.rarity.clone(),
        ilvl: if entry.ilvl > 0 {
            entry.ilvl
        } else {
            report.ilvl
        },
        slot: report.slot_key.clone(),
        tab: entry.tab.clone(),
        x: entry.x,
        y: entry.y,
        w: entry.w.max(1),
        h: entry.h.max(1),
        price_tag: entry.price_tag.clone(),
        verdict,
        orb_bucket,
        short_tag,
        as_is_d,
        opt_ev_d,
        net_gain_d,
        step_cost_d,
        best_move,
        top_kind: top_kind.to_string(),
        summary_line,
        item_text: entry.item_text.clone(),
    }
}

fn make_skipped_item(entry: &TradeStashEntry, err: &str) -> CraftStashItem {
    if let Some(uroll) =
        poe2_merchant::analyze_unique_rolls(&entry.item_text).filter(|r| r.is_high_roll)
    {
        let display_name = if !entry.name.trim().is_empty() {
            entry.name.clone()
        } else if !uroll.name.trim().is_empty() {
            uroll.name.clone()
        } else {
            entry.base_type.clone()
        };
        let summary_line = if uroll.range_mod_count > 0 {
            format!("High-roll Unique ({:.0}% roll) — check Trade2", uroll.roll_pct)
        } else {
            format!("High-roll Unique ({display_name}) — check Trade2")
        };
        return CraftStashItem {
            id: entry.id.clone(),
            name: display_name,
            base: entry.base_type.clone(),
            rarity: entry.rarity.clone(),
            ilvl: entry.ilvl,
            slot: "Unique".to_string(),
            tab: entry.tab.clone(),
            x: entry.x,
            y: entry.y,
            w: entry.w.max(1),
            h: entry.h.max(1),
            price_tag: entry.price_tag.clone(),
            verdict: CraftVerdict::Sell,
            orb_bucket: OrbBucket::SellAsIs,
            short_tag: "CHK".to_string(),
            as_is_d: 0.0,
            opt_ev_d: 0.0,
            net_gain_d: 0.0,
            step_cost_d: 0.0,
            best_move: "Check Trade2 (high-roll Unique)".to_string(),
            top_kind: "STOP".to_string(),
            summary_line,
            item_text: entry.item_text.clone(),
        };
    }
    CraftStashItem {
        id: entry.id.clone(),
        name: if entry.name.is_empty() {
            entry.base_type.clone()
        } else {
            entry.name.clone()
        },
        base: entry.base_type.clone(),
        rarity: entry.rarity.clone(),
        ilvl: entry.ilvl,
        slot: "Unknown".to_string(),
        tab: entry.tab.clone(),
        x: entry.x,
        y: entry.y,
        w: entry.w.max(1),
        h: entry.h.max(1),
        price_tag: entry.price_tag.clone(),
        verdict: CraftVerdict::Sell,
        orb_bucket: OrbBucket::Other,
        short_tag: "CHECK".to_string(),
        as_is_d: 0.0,
        opt_ev_d: 0.0,
        net_gain_d: 0.0,
        step_cost_d: 0.0,
        best_move: "Inspect manually".to_string(),
        top_kind: "STOP".to_string(),
        summary_line: format!("Solver skipped: {err}"),
        item_text: entry.item_text.clone(),
    }
}

/// Evaluate a list of fetched [`TradeStashEntry`] items with `engine` in parallel across up to 8
/// worker threads (lock-free dynamic work stealing + `item_text` deduplication), reusing any
/// unchanged item IDs from `existing_items`, auto-detecting `12` vs `24` quad grid dimensions per
/// tab, and assembling a deterministic [`CraftStashSheet`].
pub fn evaluate_trade_stash_entries(
    entries: Vec<TradeStashEntry>,
    league: &str,
    account: &str,
    grid_override: &HashMap<String, u32>,
    engine: &CraftSolverEngine,
    existing_items: Option<&HashMap<String, CraftStashItem>>,
) -> CraftStashSheet {
    let empty_surfaces: HashMap<String, LiveSurfaceValuator> = HashMap::new();
    evaluate_trade_stash_entries_with_surfaces(
        entries,
        league,
        account,
        grid_override,
        engine,
        existing_items,
        &empty_surfaces,
    )
}

fn parse_first_int_fast(line: &str) -> i32 {
    let mut in_num = false;
    let mut val: i32 = 0;
    for b in line.bytes() {
        if b.is_ascii_digit() {
            in_num = true;
            val = val.saturating_mul(10).saturating_add((b - b'0') as i32);
        } else if in_num {
            break;
        }
    }
    val
}

/// Cheaply derive `(slot_key, ilvl)` from PoE2 item header lines without running the full mod
/// parser (`parse_poe2_item`), avoiding double parsing per item and enabling pre-batch surface
/// filtering and shared `ModPools` precomputation.
pub(crate) fn fast_slot_key_and_ilvl(text: &str, fallback_base: &str, fallback_ilvl: u8) -> (String, u8) {
    let text = text.strip_prefix('\u{FEFF}').unwrap_or(text);
    let mut item_class = "";
    let mut header_base = "";
    let mut ilvl = if fallback_ilvl > 0 { fallback_ilvl } else { 82 };
    let mut armour = 0i32;
    let mut evasion = 0i32;
    let mut es = 0i32;

    let mut lines = text.lines().map(str::trim).filter(|l| !l.is_empty());
    while let Some(ln) = lines.next() {
        if let Some(rest) = ln.strip_prefix("Item Class:") {
            item_class = rest.trim();
        } else if let Some(rest) = ln.strip_prefix("Rarity:") {
            let rarity = rest.trim();
            if let Some(l1) = lines.next()
                && l1 != "--------"
            {
                let is_rare_or_unique = rarity.eq_ignore_ascii_case("rare")
                    || rarity.eq_ignore_ascii_case("unique");
                if is_rare_or_unique {
                    if let Some(l2) = lines.next() {
                        if l2 != "--------" {
                            header_base = l2;
                        } else {
                            header_base = l1;
                        }
                    } else {
                        header_base = l1;
                    }
                } else {
                    header_base = l1;
                }
            }
        } else if let Some(rest) = ln.strip_prefix("Item Level:") {
            if let Ok(v) = rest.trim().parse::<u8>() {
                ilvl = v;
            }
            break;
        } else if ln.starts_with("Energy Shield:") {
            es = parse_first_int_fast(ln).max(0);
        } else if ln.starts_with("Evasion Rating:") {
            evasion = parse_first_int_fast(ln).max(0);
        } else if ln.starts_with("Armour:") {
            armour = parse_first_int_fast(ln).max(0);
        }
    }

    let raw_base = if !header_base.is_empty() {
        header_base
    } else {
        fallback_base
    };
    let stripped = poe2_craft_solver::strip_base_prefixes(raw_base);
    let canonical_base = if poe2_craft_solver::lookup_base(stripped).is_some() {
        stripped
    } else if let Some(c) =
        poe2_craft_solver::extract_canonical_base_for_class(stripped, item_class)
    {
        c
    } else {
        stripped
    };
    let slot_key =
        poe2_craft_solver::resolve_slot_key(item_class, canonical_base, armour, evasion, es);
    (slot_key, ilvl)
}

/// Evaluate fetched [`TradeStashEntry`] items using preloaded per-slot [`LiveSurfaceValuator`]s
/// (matching `pcb advise`, Craft Lab, and live `Ctrl+C` HUD valuation parity).
pub fn evaluate_trade_stash_entries_with_surfaces(
    entries: Vec<TradeStashEntry>,
    league: &str,
    account: &str,
    grid_override: &HashMap<String, u32>,
    engine: &CraftSolverEngine,
    existing_items: Option<&HashMap<String, CraftStashItem>>,
    surfaces: &HashMap<String, LiveSurfaceValuator>,
) -> CraftStashSheet {
    evaluate_trade_stash_entries_with_surfaces_and_min_net(
        entries,
        league,
        account,
        grid_override,
        engine,
        existing_items,
        surfaces,
        0.0,
    )
}

/// Evaluate fetched [`TradeStashEntry`] items using preloaded per-slot [`LiveSurfaceValuator`]s
/// while enforcing a minimum crafting profit threshold (`min_craft_net_div`).
#[allow(clippy::too_many_arguments)]
pub fn evaluate_trade_stash_entries_with_surfaces_and_min_net(
    entries: Vec<TradeStashEntry>,
    league: &str,
    account: &str,
    grid_override: &HashMap<String, u32>,
    engine: &CraftSolverEngine,
    existing_items: Option<&HashMap<String, CraftStashItem>>,
    surfaces: &HashMap<String, LiveSurfaceValuator>,
    min_craft_net_div: f64,
) -> CraftStashSheet {
    struct UnsolvedGroup<'a> {
        text: &'a str,
        slot_key: String,
        ilvl: u8,
        indices: Vec<usize>,
    }

    let cpd = engine.prices().cpd;
    let total_entries = entries.len();
    let mut results: Vec<Option<CraftStashItem>> = vec![None; total_entries];
    let mut unsolved_groups: Vec<UnsolvedGroup<'_>> = Vec::new();
    let mut text_to_group: HashMap<&str, usize> = HashMap::new();
    let mut reused_count = 0usize;

    let eff_min_net = if min_craft_net_div.is_finite() && min_craft_net_div > 0.0 {
        MIN_CRAFT_NET_GAIN_D.max(min_craft_net_div)
    } else {
        MIN_CRAFT_NET_GAIN_D
    };

    for (idx, entry) in entries.iter().enumerate() {
        let can_reuse = existing_items
            .and_then(|prev_map| prev_map.get(&entry.id))
            .filter(|prev| {
                prev.item_text == entry.item_text
                    && !(prev.verdict == CraftVerdict::Craft
                        && prev.net_gain_d < eff_min_net - 1e-9)
                    && !(prev.verdict == CraftVerdict::Sell
                        && !prev.top_kind.eq_ignore_ascii_case("STOP")
                        && prev.net_gain_d >= eff_min_net - 1e-9)
            });
        if let Some(prev) = can_reuse {
            let mut reused = prev.clone();
            // Refresh live stash placement & price tag in case the item moved tabs/slots.
            reused.tab = entry.tab.clone();
            reused.x = entry.x;
            reused.y = entry.y;
            reused.w = entry.w.max(1);
            reused.h = entry.h.max(1);
            reused.price_tag = entry.price_tag.clone();
            results[idx] = Some(reused);
            reused_count += 1;
        } else if let Some(&g_idx) = text_to_group.get(entry.item_text.as_str()) {
            unsolved_groups[g_idx].indices.push(idx);
        } else {
            let g_idx = unsolved_groups.len();
            let (slot_key, ilvl) =
                fast_slot_key_and_ilvl(&entry.item_text, &entry.base_type, entry.ilvl);
            text_to_group.insert(entry.item_text.as_str(), g_idx);
            unsolved_groups.push(UnsolvedGroup {
                text: entry.item_text.as_str(),
                slot_key,
                ilvl,
                indices: vec![idx],
            });
        }
    }

    if !unsolved_groups.is_empty() {
        let max_workers = std::thread::available_parallelism()
            .map(|n| n.get())
            .unwrap_or(4)
            .clamp(1, 8);
        let num_workers = max_workers.min(unsolved_groups.len());
        let total_unique = unsolved_groups.len();
        let total_unsolved = total_entries - reused_count;

        if reused_count > 0 {
            eprintln!(
                "[craft-stash] reusing {reused_count} unchanged items, solving {total_unsolved} items ({total_unique} unique) across {num_workers} threads..."
            );
        } else if total_unique >= 8 {
            eprintln!(
                "[craft-stash] solving {total_unsolved} items ({total_unique} unique) in parallel across {num_workers} threads..."
            );
        }

        // Pre-build a shared read-only `ModPools` map for all unique `(slot_key, ilvl)` pairs
        // across the batch in parallel BEFORE spawning workers so 8 workers never redundantly
        // rebuild identical `ModPools` from `poe2db_1_0.json` up to 8x.
        let unique_pool_keys: Vec<(String, u8)> = {
            let mut seen: HashSet<(String, u8)> = HashSet::new();
            for g in &unsolved_groups {
                if !g.slot_key.is_empty() && !g.slot_key.eq_ignore_ascii_case("Unknown") {
                    seen.insert((g.slot_key.clone(), g.ilvl));
                }
            }
            seen.into_iter().collect()
        };
        let shared_pools: HashMap<(String, u8), (ModPools, usize)> = if unique_pool_keys.is_empty()
        {
            HashMap::new()
        } else {
            unique_pool_keys
                .par_iter()
                .map(|(sk, ilvl)| {
                    let built = engine.poe2db().build_mod_pools(sk, *ilvl);
                    ((sk.clone(), *ilvl), built)
                })
                .collect()
        };

        // Depth-2 batch triage (Normal items already expand 4-ply through Transmute->Augment->Regal/Essence->Exalt);
        // clicking "Open in Craft Lab" runs full depth-3 + infinite-horizon MDP + 3k risk rollouts.
        let depth = 2u8;
        let include_mdp = false;

        let solve_one =
            |g: &UnsolvedGroup<'_>,
             local_pools: &mut HashMap<(String, u8), (ModPools, usize)>| {
                let surface_val: Option<&dyn LeafValuator> = surfaces
                    .get(&g.slot_key)
                    .map(|v| v as &dyn LeafValuator);
                engine.solve_item_with_pool_cache_and_valuator(
                    g.text,
                    depth,
                    include_mdp,
                    local_pools,
                    surface_val,
                )
            };

        let solved_reports: Vec<Result<SolveReport, String>> = if num_workers <= 1 {
            let mut local_pools = shared_pools;
            unsolved_groups
                .iter()
                .map(|g| solve_one(g, &mut local_pools))
                .collect()
        } else {
            let next_work = AtomicUsize::new(0);
            let completed = AtomicUsize::new(0);
            let groups_slice: &[UnsolvedGroup<'_>] = &unsolved_groups;
            let shared_pools_ref = &shared_pools;

            let worker_batches: Vec<Vec<(usize, Result<SolveReport, String>)>> =
                std::thread::scope(|s| {
                    let handles: Vec<_> = (0..num_workers)
                        .map(|_| {
                            let next_ref = &next_work;
                            let done_ref = &completed;
                            let solve_ref = &solve_one;
                            s.spawn(move || {
                                let mut local_pools = shared_pools_ref.clone();
                                let mut batch = Vec::new();
                                loop {
                                    let g_idx = next_ref.fetch_add(1, Ordering::Relaxed);
                                    if g_idx >= groups_slice.len() {
                                        break;
                                    }
                                    let rep = solve_ref(&groups_slice[g_idx], &mut local_pools);
                                    batch.push((g_idx, rep));

                                    let done = done_ref.fetch_add(1, Ordering::Relaxed) + 1;
                                    if done.is_multiple_of(25) || done == total_unique {
                                        eprintln!(
                                            "[craft-stash] evaluated {done}/{total_unique} unique items..."
                                        );
                                    }
                                }
                                batch
                            })
                        })
                        .collect();

                    handles
                        .into_iter()
                        .map(|h| h.join().unwrap_or_default())
                        .collect()
                });

            let mut out: Vec<Option<Result<SolveReport, String>>> =
                (0..total_unique).map(|_| None).collect();
            for batch in worker_batches {
                for (g_idx, rep) in batch {
                    out[g_idx] = Some(rep);
                }
            }
            out.into_iter()
                .map(|r| r.unwrap_or_else(|| Err("worker did not return result".into())))
                .collect()
        };

        for (group, rep) in unsolved_groups.into_iter().zip(solved_reports) {
            match rep {
                Ok(report) => {
                    for orig_idx in group.indices {
                        results[orig_idx] = Some(classify_solved_item_with_min_net(
                            &entries[orig_idx],
                            &report,
                            Some(engine.prices()),
                            min_craft_net_div,
                        ));
                    }
                }
                Err(err) => {
                    for orig_idx in group.indices {
                        results[orig_idx] = Some(make_skipped_item(&entries[orig_idx], &err));
                    }
                }
            }
        }
    }

    let items: Vec<CraftStashItem> = results.into_iter().flatten().collect();

    // Build per-tab metadata with auto-detected 12 vs 24 quad grid (honoring grid_override)
    let mut tabs: HashMap<String, CraftStashTabMeta> = HashMap::new();
    let mut max_extents: HashMap<String, u32> = HashMap::new();
    for it in &items {
        let ext = (it.x + it.w.max(1)).max(it.y + it.h.max(1));
        max_extents
            .entry(it.tab.clone())
            .and_modify(|m| *m = (*m).max(ext))
            .or_insert(ext);

        let meta = tabs.entry(it.tab.clone()).or_insert_with(|| CraftStashTabMeta {
            name: it.tab.clone(),
            grid: DEFAULT_GRID_DIM,
            total: 0,
            craft: 0,
            sell: 0,
            junk: 0,
        });
        meta.total += 1;
        match it.verdict {
            CraftVerdict::Craft => meta.craft += 1,
            CraftVerdict::Sell => meta.sell += 1,
            CraftVerdict::Junk => meta.junk += 1,
        }
    }

    for (tab_name, meta) in &mut tabs {
        if let Some(&ov) = grid_override.get(tab_name) {
            meta.grid = normalize_grid_dim(ov);
        } else if max_extents.get(tab_name).copied().unwrap_or(0) > DEFAULT_GRID_DIM {
            meta.grid = QUAD_GRID_DIM;
        } else {
            meta.grid = DEFAULT_GRID_DIM;
        }
    }

    CraftStashSheet {
        schema_version: CRAFT_STASH_SCHEMA_VERSION,
        at_utc: Utc::now().format("%Y-%m-%dT%H:%M:%SZ").to_string(),
        league: league.to_string(),
        account: account.to_string(),
        chaos_per_div: cpd,
        grid_rect: None,
        tabs,
        items,
        done_ids: HashSet::new(),
    }
}

/// Evict stale or corrupted `craft_stash_item_cache.json` entries (e.g. raw Python dict-reprs,
/// `Item Class: Unknown`, or Magic items whose explicit mod lines were stripped) so `--refresh`
/// re-fetches and rebuilds them cleanly. Returns the number of evicted entries.
pub fn purge_corrupted_item_cache(cache: &mut HashMap<String, TradeStashEntry>) -> usize {
    let before = cache.len();
    cache.retain(|_, entry| !is_corrupted_item_text(&entry.item_text));
    before.saturating_sub(cache.len())
}

fn load_craft_stash_item_cache(
    path: &Path,
    from_cache_only: bool,
    force_rescan: bool,
) -> HashMap<String, TradeStashEntry> {
    if force_rescan && !from_cache_only {
        eprintln!(
            "[craft-stash] --force enabled: bypassing craft_stash_item_cache.json for full clean re-fetch"
        );
        return HashMap::new();
    }
    let mut item_cache: HashMap<String, TradeStashEntry> = std::fs::read_to_string(path)
        .ok()
        .and_then(|raw| serde_json::from_str(&raw).ok())
        .unwrap_or_default();
    let purged = purge_corrupted_item_cache(&mut item_cache);
    if purged > 0 {
        eprintln!(
            "[craft-stash] purged {purged} corrupted/stale item_cache entries for clean re-fetch"
        );
    }
    item_cache
}

/// Shared end-to-end runner for BOTH `pcb craft-stash --refresh` and the GPUI **"Scan Wisdom Tabs"** button:
/// 1. Loads `craft_stash_config.json` (applying any CLI overrides).
/// 2. Queries Trade2 public buyout listings for the configured account + Wisdom prices (`997/998/999`).
/// 3. Loads `eval_trees_1_0.bin`, `poe2db_1_0.json`, and cached `poe.ninja` currency rates.
/// 4. Runs `poe2-craft-solver` on every fetched item and classifies `CRAFT` / `SELL` / `JUNK`.
/// 5. Atomically persists `craft_stash_sheet.json` and merges any existing `craft_stash_done.json`.
pub fn run_craft_stash_scan(
    opts: &CraftStashScanOptions,
    trade: Option<&TradeClient>,
) -> Result<CraftStashSheet> {
    let cfg_path = craft_stash_config_path(&opts.state_dir, &opts.league);
    let mut cfg = CraftStashConfig::load(&cfg_path).unwrap_or_default();

    if let Some(ref acct) = opts.account_override
        && !acct.trim().is_empty()
    {
        cfg.account = acct.trim().to_string();
    }
    if let Some(ref cur) = opts.currency_override
        && !cur.trim().is_empty()
    {
        cfg.currency = cur.trim().to_string();
    }
    if let Some(ref prices) = opts.prices_override
        && !prices.is_empty()
    {
        cfg.prices = prices.clone();
    }

    if !cfg.is_configured() {
        bail!(
            "Craft Stash account is not configured. Create {} with {{\"account\":\"YourName#1234\",\"currency\":\"wisdom\",\"prices\":[997,998,999]}} or pass --account.",
            cfg_path.display()
        );
    }

    let item_cache_path =
        league_state_dir(&opts.state_dir, &opts.league).join("craft_stash_item_cache.json");
    let mut item_cache: HashMap<String, TradeStashEntry> =
        load_craft_stash_item_cache(&item_cache_path, opts.from_cache_only, opts.force_rescan);

    let entries = if opts.from_cache_only {
        if item_cache.is_empty() {
            bail!(
                "No cached Wisdom items found at {}. Run `pcb craft-stash --refresh` first.",
                item_cache_path.display()
            );
        }
        let mut cached: Vec<TradeStashEntry> = item_cache.values().cloned().collect();
        cached.sort_by(|a, b| a.tab.cmp(&b.tab).then_with(|| (a.y, a.x).cmp(&(b.y, b.x))));
        cached
    } else {
        let owned_trade;
        let client = match trade {
            Some(t) => t,
            None => {
                owned_trade = TradeClient::with_state_dir(&opts.state_dir);
                &owned_trade
            }
        };

        let fetched = client
            .fetch_account_buyout_stash_cached_with_checkpoint(
                &opts.league,
                &cfg.account,
                &cfg.currency,
                &cfg.prices,
                &mut item_cache,
                Some(&item_cache_path),
            )
            .context("Trade2 Wisdom-tab buyout scan failed")?;

        // Keep only current live IDs + persist cache atomically so unchanged items skip /fetch on rescan.
        let active_ids: HashSet<&str> = fetched.iter().map(|e| e.id.as_str()).collect();
        item_cache.retain(|k, _| active_ids.contains(k.as_str()));
        if let Ok(bytes) = serde_json::to_vec(&item_cache) {
            if let Some(parent) = item_cache_path.parent() {
                let _ = std::fs::create_dir_all(parent);
            }
            let tmp = item_cache_path.with_extension("json.tmp");
            if std::fs::write(&tmp, &bytes).is_ok() {
                let _ = std::fs::rename(&tmp, &item_cache_path);
            }
        }
        fetched
    };

    if entries.is_empty() {
        let league_dir = league_state_dir(&opts.state_dir, &opts.league);
        let rl_path = poe2_merchant::trade2_rate_limit_path(&league_dir);
        let cooldown = poe2_merchant::remaining_cooldown_secs(&rl_path);
        let (disc_tabs, disc_tags) = discover_cached_tabs_and_tags(&league_dir.join("merchant_item_cache.json"));
        let diag = format_empty_tab_diagnostic(
            "Craft Stash",
            &cfg.account,
            &opts.league,
            &cfg.prices_summary(),
            &disc_tabs,
            &disc_tags,
            (cooldown > 0).then_some(cooldown),
        );
        eprintln!("[craft-stash] {diag}");
    }

    let gbdt_path = resolve_solver_artifact(
        &opts.state_dir,
        &opts.data_dir,
        &opts.league,
        "eval_trees_1_0.bin",
    );
    let poe2db_path = resolve_solver_artifact(
        &opts.state_dir,
        &opts.data_dir,
        &opts.league,
        "poe2db_1_0.json",
    );
    let mut engine = CraftSolverEngine::load_optional(gbdt_path.as_deref(), poe2db_path.as_deref());

    let ninja = NinjaClient::new(opts.state_dir.join("ninja"));
    let book = ninja.load_cached_book(&opts.league);
    engine.set_prices(solver_prices_from_book(&book));

    let league_dir = league_state_dir(&opts.state_dir, &opts.league);
    let batch_slots: HashSet<String> = entries
        .iter()
        .map(|e| fast_slot_key_and_ilvl(&e.item_text, &e.base_type, e.ilvl).0)
        .filter(|sk| !sk.is_empty() && !sk.eq_ignore_ascii_case("Unknown"))
        .collect();
    let (surfaces, surface_mtimes) =
        load_league_live_surfaces_for_slots(&league_dir, Some(&batch_slots));
    if !surfaces.is_empty() {
        eprintln!(
            "[craft-stash] loaded {} live Trade2 slot surfaces for parity valuation",
            surfaces.len()
        );
    }

    let sheet_path = craft_stash_sheet_path(&opts.state_dir, &opts.league);
    let existing_items: Option<HashMap<String, CraftStashItem>> =
        if !opts.from_cache_only && !opts.force_rescan {
            load_reusable_existing_items(&sheet_path, gbdt_path.as_deref(), &surface_mtimes)
        } else {
            None
        };

    let mut sheet = evaluate_trade_stash_entries_with_surfaces_and_min_net(
        entries,
        &opts.league,
        &cfg.account,
        &cfg.grid_override,
        &engine,
        existing_items.as_ref(),
        &surfaces,
        opts.min_craft_net_div,
    );

    sheet
        .save_atomic(&sheet_path)
        .with_context(|| format!("failed to save {}", sheet_path.display()))?;

    let done_path = craft_stash_done_path(&opts.state_dir, &opts.league);
    if let Ok(done) = DoneState::load(&done_path) {
        sheet.merge_done_state(&done);
    }

    Ok(sheet)
}

/// Preload `live_surface_<slot>.json` valuators in `league_dir` in parallel via `rayon`,
/// restricted to `needed_slots` when provided (or all supported slots when `None`).
/// Returns both the slot-keyed valuator map and per-slot file `mtime`s for granular invalidation.
pub fn load_league_live_surfaces_for_slots(
    league_dir: &Path,
    needed_slots: Option<&HashSet<String>>,
) -> (
    HashMap<String, LiveSurfaceValuator>,
    HashMap<String, SystemTime>,
) {
    let slot_keys: Vec<&str> = SUPPORTED_SURFACE_SLOTS
        .iter()
        .chain(["Ruby Jewel", "Emerald Jewel"].iter())
        .copied()
        .filter(|&slot_key| needed_slots.is_none_or(|needed| needed.contains(slot_key)))
        .collect();

    let loaded: Vec<(String, LiveSurfaceValuator, Option<SystemTime>)> = slot_keys
        .par_iter()
        .filter_map(|&slot_key| {
            let path = live_surface_path(league_dir, slot_key);
            if !path.is_file() {
                return None;
            }
            let surf = load_live_surface(&path)?;
            let mt = path_mtime(&path);
            Some((
                slot_key.to_string(),
                LiveSurfaceValuator::from_surface(surf),
                mt,
            ))
        })
        .collect();

    let mut surfaces = HashMap::with_capacity(loaded.len());
    let mut mtimes = HashMap::with_capacity(loaded.len());
    for (slot_key, val, mt) in loaded {
        if let Some(t) = mt {
            mtimes.insert(slot_key.clone(), t);
        }
        surfaces.insert(slot_key, val);
    }
    (surfaces, mtimes)
}

/// Preload all available `live_surface_<slot>.json` valuators in `league_dir` across every
/// supported slot (plus `"Ruby Jewel"` and `"Emerald Jewel"`), returning both the slot-keyed
/// valuator map and per-slot file `mtime`s.
pub fn load_league_live_surfaces(
    league_dir: &Path,
) -> (
    HashMap<String, LiveSurfaceValuator>,
    HashMap<String, SystemTime>,
) {
    load_league_live_surfaces_for_slots(league_dir, None)
}

fn path_mtime(path: &Path) -> Option<SystemTime> {
    std::fs::metadata(path).ok()?.modified().ok()
}

/// Extract any known tab names and price tags from a cached JSON map (`merchant_item_cache.json`
/// or `craft_stash_item_cache.json`) so empty-tab diagnostics can report what WAS discovered.
pub(crate) fn discover_cached_tabs_and_tags(cache_path: &Path) -> (Vec<String>, Vec<String>) {
    let Ok(raw) = std::fs::read_to_string(cache_path) else {
        return (Vec::new(), Vec::new());
    };
    let Ok(val) = serde_json::from_str::<serde_json::Value>(&raw) else {
        return (Vec::new(), Vec::new());
    };
    let entries_obj = val
        .get("entries")
        .and_then(|e| e.as_object())
        .or_else(|| val.as_object());
    let Some(map) = entries_obj else {
        return (Vec::new(), Vec::new());
    };
    let mut tabs = Vec::new();
    let mut tags = Vec::new();
    for entry in map.values() {
        if let Some(t) = entry.get("tab").and_then(|v| v.as_str())
            && !t.trim().is_empty()
        {
            tabs.push(t.trim().to_string());
        }
        if let Some(p) = entry.get("price_tag").and_then(|v| v.as_str())
            && !p.trim().is_empty()
        {
            tags.push(p.trim().to_string());
        }
    }
    (tabs, tags)
}

/// Load existing `craft_stash_sheet.json` items for incremental reuse.
/// Invalidates the entire sheet if `eval_trees_1_0.bin` is newer than `sheet_path`, and performs
/// per-slot invalidation against `surface_mtimes` so refreshing one slot's `live_surface_<slot>.json`
/// only invalidates cached items in THAT slot.
fn load_reusable_existing_items(
    sheet_path: &Path,
    gbdt_path: Option<&Path>,
    surface_mtimes: &HashMap<String, SystemTime>,
) -> Option<HashMap<String, CraftStashItem>> {
    let sheet_mtime = path_mtime(sheet_path)?;
    if let Some(gbdt) = gbdt_path
        && let Some(gbdt_mtime) = path_mtime(gbdt)
        && gbdt_mtime > sheet_mtime
    {
        return None;
    }
    let sheet = CraftStashSheet::load(sheet_path).ok()?;
    let map: HashMap<String, CraftStashItem> = sheet
        .items
        .into_iter()
        .filter(|it| {
            !surface_mtimes
                .get(&it.slot)
                .is_some_and(|&surf_mtime| surf_mtime > sheet_mtime)
        })
        .map(|it| (it.id.clone(), it))
        .collect();
    (!map.is_empty()).then_some(map)
}

/// Load `craft_stash_sheet.json` for `league` and merge `craft_stash_done.json` sidecar IDs.
pub fn load_craft_stash_sheet(state_dir: &Path, league: &str) -> Option<CraftStashSheet> {
    let mut sheet = CraftStashSheet::load_for_league(state_dir, league)?;
    let done_path = craft_stash_done_path(state_dir, league);
    if let Ok(done) = DoneState::load(&done_path) {
        sheet.merge_done_state(&done);
    }
    Some(sheet)
}

/// Generate F7 Craft Stash overlay labels for a single tab, honoring a `min_gain_div` craft
/// cutoff so items below `min_gain_div` are never highlighted as `CRAFT` on the HUD (demoting to
/// `SELL` if sellable as-is, or a quiet dim `✕` if junk).
///
/// Returns `(labels, craft_cnt, sell_cnt, junk_cnt)`.
pub fn overlay_labels_with_min_gain(
    sheet: &CraftStashSheet,
    tab_name: &str,
    min_gain_div: f64,
) -> (Vec<HudLabel>, usize, usize, usize) {
    let grid_rect = sheet.grid_rect.unwrap_or_default();
    let grid_dim_u32 = sheet.grid_dim_for_tab(tab_name);
    let grid_dim = grid_dim_u32 as f64;
    let cpd = sheet.effective_cpd();
    let junk_floor_d = 2.0 / cpd;
    let eff_min_gain = if min_gain_div.is_finite() && min_gain_div > 0.0 {
        min_gain_div
    } else {
        0.0
    };

    let mut labels = Vec::new();
    let mut craft_cnt = 0usize;
    let mut sell_cnt = 0usize;
    let mut junk_cnt = 0usize;

    for it in sheet.items.iter().filter(|i| i.tab == tab_name) {
        if sheet.done_ids.contains(&it.id) {
            continue;
        }
        let rect = it.tile_rect_in_grid(grid_rect, grid_dim_u32);
        let x0 = rect.x.round() as i32;
        let y0 = rect.y.round() as i32;
        let x1 = (rect.x + rect.width).round() as i32;
        let y1 = (rect.y + rect.height).round() as i32;
        let bounds = PixelBox::new(x0, y0, (x1 - x0).max(16), (y1 - y0).max(16));

        let base_font = if grid_dim > 12.0 { 11.5 } else { 15.5 };
        let effective_verdict = match it.verdict {
            CraftVerdict::Craft if it.net_gain_d < eff_min_gain => {
                if it.as_is_d >= junk_floor_d {
                    CraftVerdict::Sell
                } else {
                    CraftVerdict::Junk
                }
            }
            other => other,
        };

        match effective_verdict {
            CraftVerdict::Junk => {
                junk_cnt += 1;
                labels.push(HudLabel {
                    bounds,
                    text: "✕".to_string(),
                    tier: PriceTier::Low,
                    mark: Some("JUNK".into()),
                    caption: Some(it.name.clone()),
                    highlight: false,
                    unit_hint: None,
                    show_div_icon: false,
                    color: Some("#A85C5C".into()),
                    font_size: Some(if grid_dim > 12.0 { 9.5 } else { 11.5 }),
                    dim: true,
                });
            }
            CraftVerdict::Craft => {
                craft_cnt += 1;
                let tag = if it.short_tag.trim().is_empty() {
                    "CRAFT".to_string()
                } else {
                    it.short_tag.clone()
                };
                let gain_hint = format_compact_signed(it.net_gain_d, cpd);
                let hex = if it.net_gain_d >= 1.0 {
                    "#4DF273"
                } else {
                    "#F0C850"
                };
                labels.push(HudLabel {
                    bounds,
                    text: tag,
                    tier: PriceTier::High,
                    mark: Some("CRAFT".into()),
                    caption: Some(it.best_move.clone()),
                    highlight: true,
                    unit_hint: Some(gain_hint),
                    show_div_icon: false,
                    color: Some(hex.into()),
                    font_size: Some(base_font),
                    dim: false,
                });
            }
            CraftVerdict::Sell => {
                sell_cnt += 1;
                let price = format_listable_price(it.as_is_d, cpd);
                labels.push(HudLabel {
                    bounds,
                    text: price,
                    tier: PriceTier::Normal,
                    mark: Some("SELL".into()),
                    caption: Some(it.name.clone()),
                    highlight: true,
                    unit_hint: Some("SELL".into()),
                    show_div_icon: false,
                    color: Some("#66B8FF".into()),
                    font_size: Some(if grid_dim > 12.0 { 11.0 } else { 14.5 }),
                    dim: false,
                });
            }
        }
    }

    (labels, craft_cnt, sell_cnt, junk_cnt)
}

/// Build a Direct2D `HudScene` overlaying a single Craft Stash (Wisdom) tab directly on PoE2's
/// stash grid (`F7`), applying a `min_gain_div` craft cutoff so filtered-out items do not display
/// as `CRAFT` on the HUD.
pub fn build_craft_stash_overlay_frame_with_min_gain(
    sheet: &CraftStashSheet,
    tab_name: &str,
    tab_idx: usize,
    tab_count: usize,
    screen: PixelBox,
    theme: &HudTheme,
    min_gain_div: f64,
) -> (HudScene, PixelBox) {
    let view = GameView::new(screen.width, screen.height);
    let grid_rect = sheet.grid_rect.unwrap_or_default();
    let (labels, craft_cnt, sell_cnt, junk_cnt) =
        overlay_labels_with_min_gain(sheet, tab_name, min_gain_div);

    let summary_line = if tab_count > 1 {
        format!(
            "Craft Stash \"{tab_name}\" · {craft_cnt} craft · {sell_cnt} sell · {junk_cnt} junk · F7 next ({}/{})",
            tab_idx + 1,
            tab_count
        )
    } else {
        format!(
            "Craft Stash \"{tab_name}\" · {craft_cnt} craft · {sell_cnt} sell · {junk_cnt} junk · F7 next"
        )
    };
    let summary_anchor = PixelBox::new(
        grid_rect.x.round() as i32,
        (grid_rect.y - 44.0).max(8.0).round() as i32,
        grid_rect.width.round() as i32,
        36,
    );

    let panel_x =
        ((grid_rect.x - 16.0).max(0.0) * view.scale).round() as i32 + view.crop_left + screen.x;
    let panel_y = ((grid_rect.y - 120.0).max(0.0) * view.scale).round() as i32 + screen.y;
    let panel_w = ((grid_rect.width + 64.0) * view.scale).round() as i32;
    let panel_h = ((grid_rect.height + 240.0) * view.scale).round() as i32;
    let panel_screen_rect = PixelBox::new(panel_x, panel_y, panel_w, panel_h);

    let scene = HudScene {
        screen,
        scale: view.scale,
        crop_left: view.crop_left,
        labels,
        summary_lines: vec![summary_line],
        summary_anchor: Some(summary_anchor),
        cutouts: Vec::new(),
        filter_badges: Vec::new(),
        upgrade_card: None,
        unveil_card: None,
        expedition_card: None,
        theme: theme.clone(),
    };
    (scene, panel_screen_rect)
}

/// Build a Direct2D `HudScene` overlaying a single Craft Stash (Wisdom) tab directly on PoE2's
/// stash grid (`F7`), plus the screen-space panel bounding box so clicks inside the stash do not
/// dismiss the overlay.
pub fn build_craft_stash_overlay_frame(
    sheet: &CraftStashSheet,
    tab_name: &str,
    tab_idx: usize,
    tab_count: usize,
    screen: PixelBox,
    theme: &HudTheme,
) -> (HudScene, PixelBox) {
    build_craft_stash_overlay_frame_with_min_gain(
        sheet, tab_name, tab_idx, tab_count, screen, theme, 0.0,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use poe2_craft_solver::{RankedMove, VisualSlots};

    fn sample_entry(id: &str, tab: &str, x: u32, y: u32) -> TradeStashEntry {
        TradeStashEntry {
            id: id.into(),
            tab: tab.into(),
            x,
            y,
            w: 2,
            h: 2,
            price_tag: "999 wisdom".into(),
            name: "Storm Stride".into(),
            base_type: "Sekhema Sandals".into(),
            rarity: "Rare".into(),
            ilvl: 82,
            item_text: "Item Class: Boots\nRarity: Rare\nStorm Stride\nSekhema Sandals".into(),
        }
    }

    fn make_report(
        as_is_d: f64,
        kind: &str,
        short_name: &str,
        ev_d: f64,
        cost_d: f64,
        vendor: bool,
    ) -> SolveReport {
        SolveReport {
            engine: "test".into(),
            item: "Storm Stride".into(),
            item_name: "Storm Stride".into(),
            base_type: "Sekhema Sandals".into(),
            item_class: "Boots".into(),
            rarity: "Rare".into(),
            slot_key: "Boots (INT)".into(),
            slot_id: 0,
            ilvl: 82,
            quality: 20,
            sockets: 2,
            corrupted: false,
            lock_reason: None,
            slots: String::new(),
            visual_slots: VisualSlots {
                prefixes: Vec::new(),
                suffixes: Vec::new(),
                max_p: 3,
                max_s: 3,
            },
            chaos_per_div: 20.0,
            vendor_for_gold: vendor,
            projected_es_greater: 0,
            projected_es_perfect: 0,
            total_dps: 0.0,
            phys_dps: 0.0,
            ele_dps: 0.0,
            current_value_d: as_is_d,
            current_floor_q30_d: as_is_d,
            current_median_q50_d: as_is_d,
            comp_confidence: poe2_craft_solver::CompConfidence::Low,
            local_k_comps: 0,
            knn_median_div: None,
            unk_poe2db_weights: 0,
            depth: 3,
            states_evaluated: 10,
            elapsed_ms: 1.0,
            warnings: Vec::new(),
            eval_attribution: Vec::new(),
            ranked_lines: vec![RankedMove {
                action: short_name.into(),
                kind: kind.into(),
                short_name: short_name.into(),
                badge: String::new(),
                cost_d,
                ev_d,
                floor_ev_d: None,
                gain_d: ev_d - as_is_d,
                exp_total_spend_d: None,
                std_d: None,
                target_slot_id: String::new(),
                target_mod_text: String::new(),
                target_mode: if vendor { "vendor" } else { "none" }.into(),
                next_step_short: String::new(),
                outcomes: Vec::new(),
                unveil_picks: Vec::new(),
                unveil_pick_hint: None,
            }],
            mdp: None,
            listed_ask_div: None,
            listed_ask_label: None,
            min_net_skipped: None,
        }
    }

    #[test]
    fn classify_solved_item_distinguishes_junk_sell_and_craft() {
        let entry = sample_entry("e1", "Craft", 0, 0);

        // < 2c (0.10d at 20c/d) -> JUNK
        let r_junk = make_report(0.03, "STOP", "Vendor for Gold", 0.03, 0.0, true);
        let junk = classify_solved_item(&entry, &r_junk);
        assert_eq!(junk.verdict, CraftVerdict::Junk);
        assert_eq!(junk.orb_bucket, OrbBucket::Junk);
        assert_eq!(junk.short_tag, "JUNK");

        // STOP with >= 2c -> SELL
        let r_sell = make_report(1.40, "STOP", "Sell As-Is", 1.40, 0.0, false);
        let sell = classify_solved_item(&entry, &r_sell);
        assert_eq!(sell.verdict, CraftVerdict::Sell);
        assert_eq!(sell.orb_bucket, OrbBucket::SellAsIs);
        assert_eq!(sell.short_tag, "SELL");

        // Positive net gain >= 0.05d -> CRAFT with matching orb bucket & short tag
        let r_craft = make_report(1.20, "HORROR", "Essence of Horror", 3.40, 0.80, false);
        let craft = classify_solved_item(&entry, &r_craft);
        assert_eq!(craft.verdict, CraftVerdict::Craft);
        assert_eq!(craft.orb_bucket, OrbBucket::Essence);
        assert_eq!(craft.short_tag, "HORROR");
        assert!((craft.net_gain_d - 2.20).abs() < 1e-6);

        // Tiny net gain (< 0.05d) on sellable item -> SELL instead of churning clicks
        let r_tiny = make_report(1.20, "EXALT_P", "Greater Exalt", 1.22, 0.05, false);
        let tiny = classify_solved_item(&entry, &r_tiny);
        assert_eq!(tiny.verdict, CraftVerdict::Sell);
    }

    #[test]
    fn build_craft_stash_overlay_frame_renders_all_verdicts_and_f7_banner() {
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
        let sheet = CraftStashSheet {
            schema_version: CRAFT_STASH_SCHEMA_VERSION,
            at_utc: "2026-12-18T12:00:00Z".into(),
            league: "Conquerors of Wraeclast".into(),
            account: "TestExile#1234".into(),
            chaos_per_div: 25.0,
            grid_rect: None,
            tabs,
            items: vec![
                classify_solved_item(
                    &sample_entry("c1", "Wisdom1", 0, 0),
                    &make_report(1.0, "ELDRA", "Bloodvial of Eldra", 2.8, 0.4, false),
                ),
                classify_solved_item(
                    &sample_entry("s1", "Wisdom1", 2, 0),
                    &make_report(1.4, "STOP", "Sell As-Is", 1.4, 0.0, false),
                ),
                classify_solved_item(
                    &sample_entry("j1", "Wisdom1", 4, 0),
                    &make_report(0.02, "STOP", "Vendor for Gold", 0.02, 0.0, true),
                ),
            ],
            done_ids: HashSet::new(),
        };

        let screen = PixelBox::new(0, 0, 2560, 1440);
        let (scene, panel) = build_craft_stash_overlay_frame(
            &sheet,
            "Wisdom1",
            0,
            3,
            screen,
            &HudTheme::default(),
        );
        assert_eq!(scene.labels.len(), 3);
        let craft_lbl = scene
            .labels
            .iter()
            .find(|l| l.text == "ELDRA")
            .expect("CRAFT ELDRA label");
        assert!(craft_lbl.highlight);
        assert_eq!(craft_lbl.unit_hint.as_deref(), Some("+1.80d"));
        assert_eq!(craft_lbl.bounds.x, 22);
        assert_eq!(craft_lbl.bounds.y, 168);

        let junk_lbl = scene
            .labels
            .iter()
            .find(|l| l.mark.as_deref() == Some("JUNK"))
            .expect("JUNK label");
        assert_eq!(junk_lbl.text, "✕");
        assert!(junk_lbl.dim);
        assert!(!junk_lbl.highlight);

        let sell_lbl = scene
            .labels
            .iter()
            .find(|l| l.unit_hint.as_deref() == Some("SELL"))
            .expect("SELL label");
        assert_eq!(sell_lbl.text, "35c");
        assert_eq!(sell_lbl.color.as_deref(), Some("#66B8FF"));

        let banner = &scene.summary_lines[0];
        assert!(banner.contains("Craft Stash \"Wisdom1\""));
        assert!(banner.contains("1 craft · 1 sell · 1 junk"));
        assert!(banner.contains("F7 next (1/3)"));
        assert!(panel.holds(400, 500));
        assert!(!panel.holds(1600, 500));

        // Min-gain cutoff filters sub-threshold CRAFT items out of CRAFT (demoting to SELL when valuable as-is)
        let (filtered_scene, _) = build_craft_stash_overlay_frame_with_min_gain(
            &sheet,
            "Wisdom1",
            0,
            3,
            screen,
            &HudTheme::default(),
            2.0,
        );
        assert!(
            filtered_scene
                .labels
                .iter()
                .all(|l| l.mark.as_deref() != Some("CRAFT")),
            "1.80d gain craft should not be flagged CRAFT under 2.0d min_gain cutoff"
        );
        assert_eq!(
            filtered_scene
                .labels
                .iter()
                .filter(|l| l.mark.as_deref() == Some("SELL"))
                .count(),
            2
        );
        assert!(filtered_scene.summary_lines[0].contains("0 craft · 2 sell · 1 junk"));
    }

    #[test]
    fn parallel_evaluation_matches_sequential_deterministically_and_respects_cache() {
        let mut engine = CraftSolverEngine::from_parts(
            None,
            poe2_craft_solver::Poe2Db::empty(),
            SolverPrices::default(),
        );

        let entries: Vec<TradeStashEntry> = (0..12)
            .map(|i| TradeStashEntry {
                id: format!("item-{i:02}"),
                tab: if i % 2 == 0 { "Wisdom1" } else { "Wisdom2" }.into(),
                x: (i % 6) as u32 * 2,
                y: (i / 6) as u32 * 2,
                w: 2,
                h: 2,
                price_tag: "999 wisdom".into(),
                name: if i % 3 == 0 {
                    String::new()
                } else {
                    format!("Storm Stride {i}")
                },
                base_type: "Sekhema Sandals".into(),
                rarity: if i % 3 == 0 { "Normal" } else { "Rare" }.into(),
                ilvl: 82,
                item_text: if i % 3 == 0 {
                    "Item Class: Boots\nRarity: Normal\nSekhema Sandals\n--------\nItem Level: 82"
                        .into()
                } else {
                    format!(
                        "Item Class: Boots\nRarity: Rare\nStorm Stride {i}\nSekhema Sandals\n--------\nItem Level: 82\n--------\n+30 to maximum Energy Shield"
                    )
                },
            })
            .collect();

        // Sequential reference evaluation
        let seq_items: Vec<CraftStashItem> = entries
            .iter()
            .map(|e| match engine.solve_item(&e.item_text, 2, false) {
                Ok(report) => classify_solved_item(e, &report),
                Err(err) => panic!("unexpected solve error: {err}"),
            })
            .collect();

        // Parallel evaluation without cache
        let par_sheet = evaluate_trade_stash_entries(
            entries.clone(),
            "Conquerors of Wraeclast",
            "TestExile#1234",
            &HashMap::new(),
            &engine,
            None,
        );
        assert_eq!(par_sheet.items.len(), seq_items.len());
        for (par, seq) in par_sheet.items.iter().zip(&seq_items) {
            assert_eq!(par.id, seq.id);
            assert_eq!(par.verdict, seq.verdict);
            assert_eq!(par.orb_bucket, seq.orb_bucket);
            assert_eq!(par.short_tag, seq.short_tag);
            assert_eq!(par.best_move, seq.best_move);
            assert!((par.opt_ev_d - seq.opt_ev_d).abs() < 1e-9);
            assert!((par.net_gain_d - seq.net_gain_d).abs() < 1e-9);
        }

        // Unchanged-ID cache reuse (with a sentinel verdict + moved slot coords)
        let mut cached_map = HashMap::new();
        let mut sentinel = par_sheet.items[0].clone();
        sentinel.summary_line = "CACHED_SENTINEL".into();
        sentinel.x = 99;
        cached_map.insert(sentinel.id.clone(), sentinel);

        let mut moved_entries = entries.clone();
        moved_entries[0].x = 4;
        moved_entries[0].y = 6;
        moved_entries[0].tab = "MovedTab".into();

        let cached_sheet = evaluate_trade_stash_entries(
            moved_entries,
            "Conquerors of Wraeclast",
            "TestExile#1234",
            &HashMap::new(),
            &engine,
            Some(&cached_map),
        );
        // Item 0 reused the cached solve result while updating live stash coords
        assert_eq!(cached_sheet.items[0].summary_line, "CACHED_SENTINEL");
        assert_eq!(cached_sheet.items[0].tab, "MovedTab");
        assert_eq!((cached_sheet.items[0].x, cached_sheet.items[0].y), (4, 6));
        // Remaining items solved fresh and match sequential output
        assert_eq!(cached_sheet.items[1].id, seq_items[1].id);
        assert_eq!(cached_sheet.items[1].summary_line, seq_items[1].summary_line);
    }

    #[test]
    fn purge_corrupted_item_cache_evicts_dict_repr_unknown_class_and_stripped_magic() {
        let mk = |id: &str, rarity: &str, txt: &str| TradeStashEntry {
            id: id.into(),
            tab: "Craft".into(),
            x: 0,
            y: 0,
            w: 2,
            h: 2,
            price_tag: "999 wisdom".into(),
            name: String::new(),
            base_type: "Noble Circlet".into(),
            rarity: rarity.into(),
            ilvl: 82,
            item_text: txt.into(),
        };

        let mut cache = HashMap::new();
        cache.insert(
            "bad-dict".into(),
            mk(
                "bad-dict",
                "Magic",
                "Item Class: Helmets\nRarity: Magic\nNoble Circlet\n--------\nItem Level: 82\n--------\n{'description': '74% increased Energy Shield'}",
            ),
        );
        cache.insert(
            "bad-unknown".into(),
            mk(
                "bad-unknown",
                "Magic",
                "Item Class: Unknown\nRarity: Magic\nNoble Circlet\n--------\nItem Level: 82\n--------\n74% increased Energy Shield",
            ),
        );
        cache.insert(
            "bad-stripped-magic".into(),
            mk(
                "bad-stripped-magic",
                "Magic",
                "Item Class: Body Armours\nRarity: Magic\nGrand Conjurer Mantle\n--------\nArmour: 442 (augmented)\n--------\nItem Level: 81",
            ),
        );
        cache.insert(
            "good-magic".into(),
            mk(
                "good-magic",
                "Magic",
                "Item Class: Helmets\nRarity: Magic\nDauntless Noble Circlet\n--------\nEnergy Shield: 136 (augmented)\n--------\nItem Level: 82\n--------\n74% increased Energy Shield",
            ),
        );
        cache.insert(
            "good-normal".into(),
            mk(
                "good-normal",
                "Normal",
                "Item Class: Helmets\nRarity: Normal\nNoble Circlet\n--------\nItem Level: 82",
            ),
        );

        let purged = purge_corrupted_item_cache(&mut cache);
        assert_eq!(purged, 3);
        assert!(!cache.contains_key("bad-dict"));
        assert!(!cache.contains_key("bad-unknown"));
        assert!(!cache.contains_key("bad-stripped-magic"));
        assert!(cache.contains_key("good-magic"));
        assert!(cache.contains_key("good-normal"));
    }

    #[test]
    fn craft_stash_force_rescan_bypasses_listing_id_cache() {
        let dir = std::env::temp_dir().join(format!(
            "poe2_craft_stash_force_test_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let cache_path = dir.join("craft_stash_item_cache.json");
        let mut entries: HashMap<String, TradeStashEntry> = HashMap::new();
        entries.insert("cs-1".into(), sample_entry("cs-1", "Wisdom1", 0, 0));
        std::fs::write(&cache_path, serde_json::to_vec(&entries).unwrap()).unwrap();

        assert_eq!(load_craft_stash_item_cache(&cache_path, false, false).len(), 1);
        assert!(
            load_craft_stash_item_cache(&cache_path, false, true).is_empty(),
            "force_rescan=true must bypass craft_stash_item_cache.json"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn solver_prices_from_book_maps_forgemarks_and_rejects_zero_or_missing() {
        use crate::market::{Price, PriceBook};

        let mut book = PriceBook::new("Conquerors of Wraeclast");
        book.chaos_per_div = 26.13;
        book.ex_per_div = 260.0;
        book.by_name.insert(
            "Crimson Iron".into(),
            Price {
                divine: 0.00417,
                exalted: 1.08,
                chaos: 0.109,
                listings: None,
                category: "Forgemarks".into(),
                ..Default::default()
            },
        );
        book.by_name.insert(
            "Sanguine Iron".into(),
            Price {
                divine: 0.7895,
                exalted: 205.0,
                chaos: 0.0, // fallback to divine * cpd when chaos==0
                listings: None,
                category: "Forgemarks".into(),
                ..Default::default()
            },
        );
        book.by_name.insert(
            "Broken Zero Orb".into(),
            Price {
                divine: 0.0,
                exalted: 0.0,
                chaos: 0.0,
                listings: None,
                category: "Forgemarks".into(),
                ..Default::default()
            },
        );

        let pr = solver_prices_from_book(&book);
        assert!(
            (pr.price_chaos("Crimson Iron").unwrap() - 0.109).abs() < 1e-6,
            "Crimson Iron chaos price preserved"
        );
        assert!(
            (pr.price_chaos("Sanguine Iron").unwrap() - 0.7895 * 26.13).abs() < 1e-4,
            "Sanguine Iron falls back cleanly to divine * cpd"
        );
        assert!(
            pr.price_chaos("Broken Zero Orb").is_none(),
            "Zero-priced entries MUST NOT be inserted as 0.00d"
        );
        assert!(
            pr.price_chaos("Undying Hide").is_none(),
            "Missing entries MUST return None (never 0.00d)"
        );
    }

    #[test]
    fn evaluate_with_live_surfaces_uses_surface_valuator_and_invalidates_on_newer_surface() {
        use poe2_merchant::live_surface::{
            LIVE_SURFACE_SCHEMA_VERSION, LiveSlotSurface, SurfaceListing,
        };

        let make_boot_listing = |id: &str, proj_es: f64, price_div: f64| SurfaceListing {
            id: id.into(),
            name: "Surface Boot".into(),
            base_type: "Sekhema Sandals".into(),
            ilvl: 82,
            sockets: 2,
            ms: 35,
            has_horror: false,
            has_cbf: false,
            has_chill_imm: false,
            has_cb_imm: false,
            has_grenade: false,
            listed_es: proj_es,
            proj_es,
            ele_res: 40.0,
            chaos_res: 0.0,
            int_attr: 0.0,
            rarity: 0.0,
            minion_skills: 0,
            spell_skills: 0,
            melee_skills: 0,
            proj_skills: 0,
            cast_speed: 0.0,
            atk_speed: 0.0,
            es_recharge: 0.0,
            crit_score: 0.0,
            more_spell_dmg: 0.0,
            flat_atk_dmg: 0.0,
            spirit: 0.0,
            quality: 20,
            eff_res_score: 40.0,
            fractured: false,
            crafted: false,
            desecrated: false,
            corrupted: false,
            price_amount: price_div,
            price_currency: "divine".into(),
            price_div,
            price_label: format!("{price_div}d"),
            indexed_utc: "2026-12-22T00:00:00Z".into(),
            key_stats: String::new(),
            source_query: "s2_ms35_nohorror_es190".into(),
            ..Default::default()
        };

        let surf = LiveSlotSurface {
            schema_version: LIVE_SURFACE_SCHEMA_VERSION,
            league: "Conquerors of Wraeclast".into(),
            slot_key: "Boots (INT)".into(),
            slot_id: poe2_craft_solver::state::SLOT_BOOTS,
            fetched_at_utc: "2026-12-22T00:00:00Z".into(),
            fetched_at_epoch_s: 1_766_361_600,
            chaos_per_div: 25.0,
            ex_per_div: 250.0,
            queries: Vec::new(),
            listings: vec![
                make_boot_listing("b1", 210.0, 14.0),
                make_boot_listing("b2", 220.0, 15.0),
                make_boot_listing("b3", 230.0, 16.0),
                make_boot_listing("b4", 240.0, 17.0),
                make_boot_listing("b5", 250.0, 18.0),
            ],
            clean_base_floor_by_base: HashMap::new(),
            ..Default::default()
        };

        let mut surfaces = HashMap::new();
        surfaces.insert(
            "Boots (INT)".to_string(),
            LiveSurfaceValuator::from_surface(surf),
        );

        let engine = CraftSolverEngine::from_parts(
            None,
            poe2_craft_solver::Poe2Db::empty(),
            SolverPrices::default(),
        );
        let boot_text = "Item Class: Boots\nRarity: Rare\nStorm Stride\nSekhema Sandals\n--------\nQuality: +20% (augmented)\nEnergy Shield: 230 (augmented)\n--------\nSockets: S S\n--------\nItem Level: 82\n--------\n35% increased Movement Speed\n+45 to maximum Energy Shield\n80% increased Energy Shield\n+40% to Fire Resistance";
        let entry = TradeStashEntry {
            id: "boot-surface-1".into(),
            tab: "Craft1".into(),
            x: 0,
            y: 0,
            w: 2,
            h: 2,
            price_tag: "999 wisdom".into(),
            name: "Storm Stride".into(),
            base_type: "Sekhema Sandals".into(),
            rarity: "Rare".into(),
            ilvl: 82,
            item_text: boot_text.into(),
        };

        let sheet_without = evaluate_trade_stash_entries(
            vec![entry.clone()],
            "Conquerors of Wraeclast",
            "TestExile#1234",
            &HashMap::new(),
            &engine,
            None,
        );
        let sheet_with = evaluate_trade_stash_entries_with_surfaces(
            vec![entry],
            "Conquerors of Wraeclast",
            "TestExile#1234",
            &HashMap::new(),
            &engine,
            None,
            &surfaces,
        );
        assert!(
            sheet_with.items[0].as_is_d > 10.0,
            "supplied LiveSurfaceValuator must drive as_is_d (~15d), got {} (without={})",
            sheet_with.items[0].as_is_d,
            sheet_without.items[0].as_is_d
        );
        assert!(
            (sheet_with.items[0].as_is_d - sheet_without.items[0].as_is_d).abs() > 5.0,
            "surface valuation must differ from raw fallback"
        );

        // Verify cache invalidation when a live surface mtime is newer than craft_stash_sheet.json
        let dir = std::env::temp_dir().join(format!(
            "poe2_craft_stash_surface_inv_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let sheet_path = dir.join("craft_stash_sheet.json");
        sheet_with.save_atomic(&sheet_path).unwrap();
        let sheet_mt = path_mtime(&sheet_path).unwrap();

        let older_surface_mt = sheet_mt - std::time::Duration::from_secs(60);
        let newer_surface_mt = sheet_mt + std::time::Duration::from_secs(60);
        let mut mtimes_older = HashMap::new();
        mtimes_older.insert("Boots (INT)".to_string(), older_surface_mt);
        let mut mtimes_newer = HashMap::new();
        mtimes_newer.insert("Boots (INT)".to_string(), newer_surface_mt);
        assert!(
            load_reusable_existing_items(&sheet_path, None, &mtimes_older).is_some(),
            "older surface must allow reusing cached sheet items"
        );
        assert!(
            load_reusable_existing_items(&sheet_path, None, &mtimes_newer).is_none(),
            "newer surface for the only slot in the sheet MUST invalidate its cached items"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn per_slot_surface_invalidation_only_invalidates_matching_slot_entries() {
        let dir = std::env::temp_dir().join(format!(
            "poe2_craft_stash_per_slot_inv_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let mut boot_item = classify_solved_item(
            &sample_entry("boot-1", "Craft1", 0, 0),
            &make_report(2.0, "STOP", "Sell As-Is", 2.0, 0.0, false),
        );
        boot_item.slot = "Boots (INT)".into();

        let mut helmet_rep = make_report(3.0, "STOP", "Sell As-Is", 3.0, 0.0, false);
        helmet_rep.slot_key = "Helmet (INT)".into();
        let mut helmet_item =
            classify_solved_item(&sample_entry("helm-1", "Craft1", 2, 0), &helmet_rep);
        helmet_item.slot = "Helmet (INT)".into();

        let mut focus_rep = make_report(1.5, "STOP", "Sell As-Is", 1.5, 0.0, false);
        focus_rep.slot_key = "Focus".into();
        let mut focus_item =
            classify_solved_item(&sample_entry("focus-1", "Craft1", 4, 0), &focus_rep);
        focus_item.slot = "Focus".into();

        let sheet = CraftStashSheet {
            schema_version: CRAFT_STASH_SCHEMA_VERSION,
            at_utc: "2026-12-23T00:00:00Z".into(),
            league: "Conquerors of Wraeclast".into(),
            account: "TestExile#1234".into(),
            chaos_per_div: 25.0,
            grid_rect: None,
            tabs: HashMap::new(),
            items: vec![boot_item, helmet_item, focus_item],
            done_ids: HashSet::new(),
        };

        let sheet_path = dir.join("craft_stash_sheet.json");
        sheet.save_atomic(&sheet_path).unwrap();
        let sheet_mt = path_mtime(&sheet_path).unwrap();

        // Only `Boots (INT)` surface refreshed; `Helmet (INT)` is older, `Focus` has no surface.
        let mut surface_mtimes = HashMap::new();
        surface_mtimes.insert(
            "Boots (INT)".to_string(),
            sheet_mt + std::time::Duration::from_secs(60),
        );
        surface_mtimes.insert(
            "Helmet (INT)".to_string(),
            sheet_mt - std::time::Duration::from_secs(60),
        );

        let reusable = load_reusable_existing_items(&sheet_path, None, &surface_mtimes)
            .expect("unaffected slots must remain reusable");
        assert!(
            !reusable.contains_key("boot-1"),
            "Boots (INT) item must be invalidated when Boots (INT) surface is newer"
        );
        assert!(
            reusable.contains_key("helm-1"),
            "Helmet (INT) item must remain cached when only Boots (INT) surface updated"
        );
        assert!(
            reusable.contains_key("focus-1"),
            "Focus item must remain cached when only Boots (INT) surface updated"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn non_gear_currency_and_keys_are_never_marked_junk() {
        let mut pr = SolverPrices::empty(25.0, 300.0);
        pr.insert("Bloodvial of Eldra", 55.0);

        let mut bloodvial = sample_entry("bv1", "~price 999 wisdom", 10, 19);
        bloodvial.name = String::new();
        bloodvial.base_type = "Bloodvial of Eldra".into();
        bloodvial.rarity = "Currency".into();
        let mut rep_empty_slot = make_report(0.0, "STOP", "Sell As-Is", 0.0, 0.0, true);
        rep_empty_slot.chaos_per_div = 25.0;
        rep_empty_slot.slot_key = String::new();

        let item_bv = classify_solved_item_with_prices(&bloodvial, &rep_empty_slot, Some(&pr));
        assert_eq!(item_bv.verdict, CraftVerdict::Sell);
        assert_eq!(item_bv.short_tag, "SELL");
        assert!((item_bv.as_is_d - 2.2).abs() < 0.05);

        let mut key = sample_entry("rk1", "~price 999 wisdom", 10, 3);
        key.name = String::new();
        key.base_type = "Twilight Reliquary Key".into();
        key.rarity = "Rare".into();
        let item_key = classify_solved_item_with_prices(&key, &rep_empty_slot, Some(&pr));
        assert_eq!(item_key.verdict, CraftVerdict::Sell);
        assert_eq!(item_key.short_tag, "CHECK");
        assert!(!item_key.best_move.contains("Vendor"));
    }

    #[test]
    fn classify_solved_item_honors_min_craft_net_div_threshold() {
        let entry = sample_entry("e-min", "Craft", 0, 0);

        // +0.15d net gain: CRAFT when threshold is 0.0, SELL when threshold is 1.0
        let rep_low = make_report(2.0, "HIDE_2X_P", "2x Incurable Hide", 2.15, 0.70, false);
        let item_off = classify_solved_item_with_min_net(&entry, &rep_low, None, 0.0);
        assert_eq!(item_off.verdict, CraftVerdict::Craft);

        let item_filtered = classify_solved_item_with_min_net(&entry, &rep_low, None, 1.0);
        assert_eq!(item_filtered.verdict, CraftVerdict::Sell);
        assert_eq!(item_filtered.best_move, "Sell As-Is");
        assert!(
            item_filtered.summary_line.contains("+0.15d < 1.0d min"),
            "unexpected summary: {}",
            item_filtered.summary_line
        );

        // +5.0d net gain: stays CRAFT even with threshold 1.0
        let rep_hi = make_report(2.0, "HIDE_2X_P", "2x Incurable Hide", 7.0, 0.70, false);
        let item_hi = classify_solved_item_with_min_net(&entry, &rep_hi, None, 1.0);
        assert_eq!(item_hi.verdict, CraftVerdict::Craft);
    }

    #[test]
    fn high_roll_unique_never_marked_junk_and_gets_chk_tag_in_craft_stash() {
        let mut entry = sample_entry("u-hi", "Wisdom1", 0, 0);
        entry.name = "Wanderlust".into();
        entry.base_type = "Wrapped Sandals".into();
        entry.rarity = "Unique".into();
        entry.item_text = "\
Item Class: Boots
Rarity: Unique
Wanderlust
Wrapped Sandals
--------
Item Level: 75
--------
+19(10-20) to maximum Energy Shield
24(15-25)% increased Movement Speed"
            .into();

        // Even when solver says vendor_for_gold=true and as_is_d=0.0, high-roll Unique must stay Sell + CHK!
        let rep_junk = make_report(0.0, "STOP", "Vendor for Gold", 0.0, 0.0, true);
        let classified = classify_solved_item(&entry, &rep_junk);
        assert_eq!(classified.verdict, CraftVerdict::Sell);
        assert_eq!(classified.short_tag, "CHK");
        assert!(
            classified.summary_line.contains("High-roll Unique")
                && classified.summary_line.contains("check Trade2"),
            "unexpected high-roll unique summary: {}",
            classified.summary_line
        );
    }

    #[test]
    fn empty_tab_diagnostic_reports_discovered_tabs_tags_and_rate_limits() {
        let with_tabs = format_empty_tab_diagnostic(
            "Craft Stash",
            "Exile#1234",
            "Conquerors of Wraeclast",
            "997/998/999 wisdom",
            &["Dump".into(), "Boots".into(), "Dump".into()],
            &["10 chaos".into(), "2 divine".into()],
            None,
        );
        assert!(with_tabs.contains("0 Craft Stash items"));
        assert!(with_tabs.contains("public tabs discovered: [Boots, Dump]"));
        assert!(with_tabs.contains("price tags seen: [10 chaos, 2 divine]"));
        assert!(with_tabs.contains("mismatched tab name or price-tag"));

        let no_tabs_rl = format_empty_tab_diagnostic(
            "Merchant",
            "Exile#1234",
            "Conquerors of Wraeclast",
            "public merchant buyouts",
            &[],
            &[],
            Some(42),
        );
        assert!(no_tabs_rl.contains("rate-limit cooldown (42s remaining)"));
        assert!(no_tabs_rl.contains("No public tabs or buyout price tags were discovered"));
    }
}
