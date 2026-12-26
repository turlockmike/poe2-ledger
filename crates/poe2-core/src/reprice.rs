//! Merchant Tab Reprice Overlay model, native Trade2 + `poe2-craft-solver` Merchant Reprice
//! scanner (`pcb merchant --refresh` & GPUI **"Refresh Merchant"** button), and 1440p `HudScene`
//! builder (`F6`).
//!
//! Reads & writes the per-league exchange file `<app_data_root>\leagues\<league>\reprice_sheet.json`
//! (primary `%LOCALAPPDATA%\poe2-crafting-bench\`, fallback `%LOCALAPPDATA%\poe2-ledger\`)
//! and maps item `(x, y, w, h)` grid coordinates onto PoE2's left-side 12×12 (or 24×24 quad)
//! stash/merchant panel in 1440p reference coordinates so `CompositionHud` can draw click-through
//! Direct2D price badges directly over the in-game Merchant Tab.

use crate::craft_stash::{
    discover_cached_tabs_and_tags, fast_slot_key_and_ilvl, format_compact_val,
    load_league_live_surfaces_for_slots, resolve_solver_artifact, solver_prices_from_book,
};
pub use crate::craft_stash::format_empty_tab_diagnostic;
use crate::market::{
    NinjaClient, TradeClient, TradeMerchantEntry, atomic_write_bytes, filter_merchant_entries,
};
use crate::models::{GameView, HudLabel, HudScene, PixelBox, PriceTier};
use crate::state::{HudTheme, league_state_dir};
use anyhow::{Context, Result, bail};
use chrono::{DateTime, Utc};
use poe2_craft_solver::{CraftSolverEngine, LeafValuator, ModPools, SolveReport};
use poe2_merchant::live_surface::LiveSurfaceValuator;
use poe2_merchant::{
    CraftStashConfig, DEFAULT_GRID_DIM, DoneState, INFLATION_BLEED_ALERT_PCT, QUAD_GRID_DIM,
    RateHistory, RepriceAction, SUPPORTED_SHEET_SCHEMA_VERSION, craft_stash_config_path,
    normalize_grid_dim, rate_history_path, reprice_done_path, tile_rect_in_grid,
};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

pub use crate::craft_stash::{build_craft_stash_overlay_frame, load_craft_stash_sheet};
pub use poe2_merchant::{
    DEFAULT_GRID_H, DEFAULT_GRID_W, DEFAULT_GRID_X, DEFAULT_GRID_Y, GridRect, RepriceItem,
    RepriceSheet, RepriceTabMeta, ordered_tabs, reprice_sheet_path,
};

/// Parameters for running a native Merchant Tab Trade2 scan + craft solver reprice pass.
#[derive(Debug, Clone)]
pub struct MerchantScanOptions {
    pub league: String,
    pub state_dir: PathBuf,
    pub data_dir: PathBuf,
    pub account_override: Option<String>,
    pub from_cache_only: bool,
    pub force_rescan: bool,
    /// Minimum net crafting profit (Divines) before recommending `CRAFT` instead of `HOLD`
    /// (`0.0` uses the default `1.5d` merchant pull-and-craft floor).
    pub min_craft_net_div: f64,
}

/// Direction for clean PoE2 merchant price rounding.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PriceDirection {
    Cut,
    Raise,
}

/// Compute listing age in hours from an RFC-3339 `indexed_utc` timestamp vs `now`, rounded to 0.1h.
pub fn compute_age_hours(indexed_utc: &str, now: DateTime<Utc>) -> f64 {
    let trimmed = indexed_utc.trim();
    if trimmed.is_empty() {
        return 0.0;
    }
    let Ok(indexed) = DateTime::parse_from_rfc3339(trimmed) else {
        return 0.0;
    };
    let secs = (now - indexed.with_timezone(&Utc)).num_seconds().max(0) as f64;
    ((secs / 3600.0) * 10.0).round() / 10.0
}

/// Convert a Trade2 listing buyout `(amount, currency)` into Divines using live `cpd` & `epd`.
pub fn ask_to_div(amount: f64, currency: &str, cpd: f64, epd: f64) -> f64 {
    if !amount.is_finite() || amount <= 0.0 {
        return 0.0;
    }
    let eff_cpd = if cpd.is_finite() && cpd > 0.0 {
        cpd
    } else {
        22.5
    };
    let eff_epd = if epd.is_finite() && epd > 0.0 {
        epd
    } else {
        200.0
    };
    match currency.trim().to_ascii_lowercase().as_str() {
        "divine" | "div" | "d" => amount,
        "chaos" | "c" => amount / eff_cpd,
        "exalted" | "ex" | "exa" => amount / eff_epd,
        _ => 0.0,
    }
}

/// Format an existing buyout price compactly (`"12d"`, `"45c"`, `"15ex"`).
pub fn format_listing_price(amount: f64, currency: &str, fallback_tag: &str) -> String {
    if !amount.is_finite() || amount <= 0.0 {
        return fallback_tag.trim().to_string();
    }
    let num = if (amount - amount.round()).abs() < 1e-6 {
        format!("{}", amount.round() as i64)
    } else {
        let s = format!("{amount:.2}");
        s.trim_end_matches('0').trim_end_matches('.').to_string()
    };
    match currency.trim().to_ascii_lowercase().as_str() {
        "divine" | "div" | "d" => format!("{num}d"),
        "chaos" | "c" => format!("{num}c"),
        "exalted" | "ex" | "exa" => format!("{num}ex"),
        "" => fallback_tag.trim().to_string(),
        other => format!("{num} {other}"),
    }
}

pub use poe2_merchant::format_listable_price;

/// Round a target Divine price to clean PoE2 Merchant Tab increments (`d` or `c`), never below `1c`.
///
/// For `PriceDirection::Cut`, returns `None` if `ask_div` is already at the `1c` floor, and
/// guarantees the returned price is strictly lower than `ask_div`.
/// For `PriceDirection::Raise`, guarantees the returned price is strictly higher than `ask_div`.
pub fn round_merchant_price(
    target_div: f64,
    cpd: f64,
    dir: PriceDirection,
    ask_div: f64,
) -> Option<(String, f64)> {
    let eff_cpd = if cpd.is_finite() && cpd > 0.0 {
        cpd
    } else {
        22.5
    };
    let floor_div = 1.0 / eff_cpd;

    match dir {
        PriceDirection::Cut => {
            if !ask_div.is_finite() || ask_div <= floor_div * 1.01 {
                return None;
            }
            let target = target_div.max(floor_div);
            if target >= 4.0 {
                let mut d = target.round().max(1.0);
                if d >= ask_div - 1e-6 {
                    d = (ask_div.floor() - 1.0).max(1.0);
                }
                if d >= ask_div - 1e-6 {
                    // Fallback to chaos below ask_div
                    let raw_c = (target * eff_cpd).min(ask_div * eff_cpd - 1.0);
                    let c = ((raw_c / 5.0).floor() * 5.0).max(1.0);
                    return Some((format!("{}c", c as u64), c / eff_cpd));
                }
                return Some((format!("{}d", d as u64), d));
            }
            if target >= 1.5 {
                let d_int = target.round();
                if d_int >= 1.0
                    && d_int < ask_div - 1e-6
                    && (d_int - target).abs() <= target * 0.12
                {
                    return Some((format!("{}d", d_int as u64), d_int));
                }
                let raw_c = target * eff_cpd;
                let max_c = (ask_div * eff_cpd - 1e-6).floor().max(1.0);
                let mut c = (raw_c / 5.0).round() * 5.0;
                if c >= ask_div * eff_cpd - 1e-6 {
                    c = (max_c / 5.0).floor() * 5.0;
                }
                if c < 1.0 || c >= ask_div * eff_cpd - 1e-6 {
                    c = (ask_div * eff_cpd - 1.0).floor().max(1.0);
                }
                return Some((format!("{}c", c as u64), c / eff_cpd));
            }
            if (0.94..=1.06).contains(&target) && 1.0 < ask_div - 1e-6 {
                return Some(("1d".to_string(), 1.0));
            }
            let raw_c = target * eff_cpd;
            let step = if raw_c >= 20.0 { 5.0 } else { 1.0 };
            let mut c = (raw_c / step).round() * step;
            if c >= ask_div * eff_cpd - 1e-6 {
                let max_c = (ask_div * eff_cpd - 1.0).floor().max(1.0);
                c = if step > 1.0 && max_c >= 20.0 {
                    (max_c / step).floor() * step
                } else {
                    max_c
                };
            }
            if c >= ask_div * eff_cpd - 1e-6 {
                c = (ask_div * eff_cpd - 1.0).floor().max(1.0);
            }
            c = c.max(1.0);
            if c / eff_cpd >= ask_div - 1e-9 {
                return None;
            }
            Some((format!("{}c", c as u64), c / eff_cpd))
        }
        PriceDirection::Raise => {
            if !ask_div.is_finite() || ask_div <= 0.0 {
                return None;
            }
            let target = target_div.max(ask_div * 1.10);
            if target >= 2.0 {
                let mut d = target.round().max(2.0);
                if d <= ask_div + 1e-6 {
                    d = ask_div.ceil() + 1.0;
                }
                return Some((format!("{}d", d as u64), d));
            }
            if (0.94..=1.06).contains(&target) && 1.0 > ask_div + 1e-6 {
                return Some(("1d".to_string(), 1.0));
            }
            let raw_c = target * eff_cpd;
            let step = if raw_c >= 20.0 { 5.0 } else { 1.0 };
            let mut c = (raw_c / step).round() * step;
            if c <= ask_div * eff_cpd + 1e-6 {
                c = ((ask_div * eff_cpd) / step).floor() * step + step;
            }
            c = c.max(1.0);
            Some((format!("{}c", c as u64), c / eff_cpd))
        }
    }
}

/// Apply PoE2 1.0 merchant repricing rules (including Cycle #21's `age_h < 12.0` HOLD cap)
/// to a single [`TradeMerchantEntry`] + optional depth-2 [`SolveReport`].
pub fn classify_merchant_item(
    entry: &TradeMerchantEntry,
    report: Option<&SolveReport>,
    now: DateTime<Utc>,
    cpd: f64,
    epd: f64,
) -> RepriceItem {
    classify_merchant_item_with_min_net(entry, report, now, cpd, epd, 0.0)
}

/// Classify a merchant listing honoring an explicit `min_craft_net_div` threshold
/// (effective craft promotion floor is `1.5_f64.max(min_craft_net_div)`).
pub fn classify_merchant_item_with_min_net(
    entry: &TradeMerchantEntry,
    report: Option<&SolveReport>,
    now: DateTime<Utc>,
    cpd: f64,
    epd: f64,
    min_craft_net_div: f64,
) -> RepriceItem {
    classify_merchant_item_with_rates(entry, report, now, cpd, epd, min_craft_net_div, None)
}

/// Classify a merchant listing with optional per-league [`RateHistory`] to compute Divine value
/// erosion (`inflation_bleed_pct`) on Chaos/Exalt listings and attach `INFLATION -X%` hints.
pub fn classify_merchant_item_with_rates(
    entry: &TradeMerchantEntry,
    report: Option<&SolveReport>,
    now: DateTime<Utc>,
    cpd: f64,
    epd: f64,
    min_craft_net_div: f64,
    rate_history: Option<&RateHistory>,
) -> RepriceItem {
    let eff_cpd = if cpd.is_finite() && cpd > 0.0 {
        cpd
    } else {
        22.5
    };
    let floor_div = 1.0 / eff_cpd;
    let age_hours = compute_age_hours(&entry.indexed_utc, now);
    let ask_div = ask_to_div(entry.price_amount, &entry.price_currency, eff_cpd, epd);
    let current_price =
        format_listing_price(entry.price_amount, &entry.price_currency, &entry.price_tag);

    let (model_d, opt_ev_d, top_kind, craft_tip, unverified_gbdt_only) = match report {
        Some(rep) => {
            let is_live = rep.engine.contains("Live Trade2 Surface");
            let unverified = !is_live
                && !rep.corrupted
                && (rep.engine.contains("GBDT")
                    || !poe2_merchant::live_surface::is_live_surface_supported(
                        rep.slot_key.trim(),
                    ));
            let q50 = if rep.current_median_q50_d.is_finite() && rep.current_median_q50_d > 0.0 {
                rep.current_median_q50_d
            } else {
                rep.current_value_d.max(0.0)
            };
            let top = rep.ranked_lines.first();
            let kind = top.map(|m| m.kind.as_str()).unwrap_or("STOP").to_string();
            let opt = top.map(|m| m.ev_d).unwrap_or(q50).max(0.0);
            let tip = match top {
                Some(mv)
                    if !unverified
                        && !mv.kind.eq_ignore_ascii_case("STOP")
                        && !mv.kind.eq_ignore_ascii_case("VENDOR") =>
                {
                    let step = if !mv.target_mod_text.is_empty() && mv.target_mode != "none" {
                        format!("{} -> {}", mv.short_name, mv.target_mod_text)
                    } else {
                        mv.short_name.clone()
                    };
                    let delta = (opt - q50).max(0.0);
                    format!(
                        "Craft: {step} (+{delta:.1}d EV -> {})",
                        format_compact_val(opt, eff_cpd)
                    )
                }
                _ => String::new(),
            };
            (q50, opt, kind, tip, unverified)
        }
        None => (0.0, 0.0, "STOP".to_string(), String::new(), false),
    };

    let high_roll_unique =
        poe2_merchant::analyze_unique_rolls(&entry.item_text).filter(|r| r.is_high_roll);

    let (action, new_price, reason) = if ask_div <= 0.0 {
        (
            RepriceAction::Hold,
            current_price.clone(),
            "Unpriced listing".to_string(),
        )
    } else if let Some(ref uroll) = high_roll_unique {
        // High-roll / roll-sensitive Unique guard: NEVER blindly emit CUT down to poe.ninja floor.
        let why = if uroll.range_mod_count > 0 {
            format!(
                "High-roll Unique ({:.0}% roll) — verify on Trade2 before cutting to poe.ninja floor",
                uroll.roll_pct
            )
        } else {
            format!(
                "High-roll Unique ({}) — verify on Trade2 before cutting to poe.ninja floor",
                uroll.name
            )
        };
        (RepriceAction::Hold, current_price.clone(), why)
    } else if !unverified_gbdt_only && age_hours >= 4.0 && model_d > 0.0 && ask_div > model_d * 1.15
    {
        // Overpriced vs model & sitting >= 4h -> CUT (~15-20% toward model_d, floor 1c)
        let target_div = (ask_div * 0.82)
            .max(model_d)
            .min(ask_div * 0.85)
            .max(floor_div);
        if let Some((np, _)) =
            round_merchant_price(target_div, eff_cpd, PriceDirection::Cut, ask_div)
        {
            (
                RepriceAction::Cut,
                np,
                format!(
                    "Overpriced vs model {} ({:.1}h)",
                    format_compact_val(model_d, eff_cpd),
                    age_hours
                ),
            )
        } else {
            (
                RepriceAction::Hold,
                current_price.clone(),
                format!("At 1c floor ({:.1}h)", age_hours),
            )
        }
    } else if age_hours >= 12.0 {
        // Cycle #21 rule: NEVER stay stuck in UNDERPRICED_HOLD once age >= 12h;
        // always Dutch-auction cut ~15-20% even if model_d > ask_div.
        let target_div = (ask_div * 0.82).max(floor_div);
        if let Some((np, _)) =
            round_merchant_price(target_div, eff_cpd, PriceDirection::Cut, ask_div)
        {
            let why = if unverified_gbdt_only {
                format!("Stale {:.1}h — Dutch auction cut (no live surface)", age_hours)
            } else if model_d > ask_div {
                format!(
                    "Stale {:.1}h — cut despite model {}",
                    age_hours,
                    format_compact_val(model_d, eff_cpd)
                )
            } else if model_d > 0.0 {
                format!(
                    "Stale {:.1}h (model {})",
                    age_hours,
                    format_compact_val(model_d, eff_cpd)
                )
            } else {
                format!("Stale {:.1}h — Dutch auction cut", age_hours)
            };
            (RepriceAction::Cut, np, why)
        } else {
            (
                RepriceAction::Hold,
                current_price.clone(),
                format!("Stale {:.1}h at 1c floor", age_hours),
            )
        }
    } else if !unverified_gbdt_only && age_hours < 12.0 && model_d >= ask_div * 1.50 && ask_div >= 0.5
    {
        // Fresh listing severely underpriced vs model -> RAISE
        let target_div = (ask_div * 0.35 + model_d * 0.65)
            .min(model_d)
            .min(ask_div * 2.5);
        if let Some((np, _)) =
            round_merchant_price(target_div, eff_cpd, PriceDirection::Raise, ask_div)
        {
            (
                RepriceAction::Raise,
                np,
                format!(
                    "Underpriced vs model {} ({:.1}h)",
                    format_compact_val(model_d, eff_cpd),
                    age_hours
                ),
            )
        } else {
            (
                RepriceAction::Hold,
                current_price.clone(),
                format!(
                    "Underpriced vs model {} ({:.1}h)",
                    format_compact_val(model_d, eff_cpd),
                    age_hours
                ),
            )
        }
    } else if !unverified_gbdt_only
        && opt_ev_d >= ask_div * 1.05
        && opt_ev_d - model_d
            >= if min_craft_net_div.is_finite() && min_craft_net_div > 1.5 {
                min_craft_net_div
            } else {
                1.5
            }
        && !top_kind.eq_ignore_ascii_case("STOP")
        && !top_kind.eq_ignore_ascii_case("VENDOR")
        && !craft_tip.is_empty()
    {
        (RepriceAction::Craft, current_price.clone(), craft_tip)
    } else {
        let why = if unverified_gbdt_only {
            format!("Holding ({:.1}h — no live surface)", age_hours)
        } else if model_d > 0.0 && age_hours < 4.0 {
            format!(
                "Fresh {:.1}h (model {})",
                age_hours,
                format_compact_val(model_d, eff_cpd)
            )
        } else if model_d > 0.0 {
            format!(
                "Fair vs model {} ({:.1}h)",
                format_compact_val(model_d, eff_cpd),
                age_hours
            )
        } else {
            format!("Holding ({:.1}h)", age_hours)
        };
        (RepriceAction::Hold, current_price.clone(), why)
    };

    let display_name = if !entry.name.trim().is_empty() {
        entry.name.clone()
    } else if let Some(rep) = report
        && !rep.item_name.trim().is_empty()
    {
        rep.item_name.clone()
    } else {
        entry.base_type.clone()
    };

    let base = if !entry.base_type.trim().is_empty() {
        entry.base_type.clone()
    } else if let Some(rep) = report {
        rep.base_type.clone()
    } else {
        String::new()
    };

    let inflation_bleed_pct = rate_history.and_then(|hist| {
        hist.compute_inflation_bleed_pct(&entry.indexed_utc, &entry.price_currency, eff_cpd, epd)
    });
    let reason = if let Some(bleed) = inflation_bleed_pct
        && bleed >= INFLATION_BLEED_ALERT_PCT
    {
        if reason.is_empty() {
            format!("INFLATION -{:.0}% Divine value since listing", bleed.round())
        } else {
            format!("{reason} · INFLATION -{:.0}%", bleed.round())
        }
    } else {
        reason
    };

    RepriceItem {
        id: entry.id.clone(),
        name: display_name,
        base,
        tab: entry.tab.clone(),
        x: entry.x,
        y: entry.y,
        w: entry.w.max(1),
        h: entry.h.max(1),
        current_price,
        new_price,
        action: action.as_str().to_string(),
        reason,
        age_hours,
        inflation_bleed_pct,
    }
}

/// Evaluate all fetched [`TradeMerchantEntry`] items in parallel across up to 8 threads using
/// `CraftSolverEngine::solve_item_with_pool_cache`, apply repricing rules, auto-detect `12` vs `24`
/// quad grid dimensions per tab, and assemble a deterministic [`RepriceSheet`].
pub fn evaluate_merchant_entries(
    entries: Vec<TradeMerchantEntry>,
    grid_override: &HashMap<String, u32>,
    engine: &CraftSolverEngine,
    now: DateTime<Utc>,
) -> RepriceSheet {
    evaluate_merchant_entries_with_min_net(entries, grid_override, engine, now, 0.0)
}

pub fn evaluate_merchant_entries_with_min_net(
    entries: Vec<TradeMerchantEntry>,
    grid_override: &HashMap<String, u32>,
    engine: &CraftSolverEngine,
    now: DateTime<Utc>,
    min_craft_net_div: f64,
) -> RepriceSheet {
    evaluate_merchant_entries_with_rates(entries, grid_override, engine, now, min_craft_net_div, None)
}

pub fn evaluate_merchant_entries_with_rates(
    entries: Vec<TradeMerchantEntry>,
    grid_override: &HashMap<String, u32>,
    engine: &CraftSolverEngine,
    now: DateTime<Utc>,
    min_craft_net_div: f64,
    rate_history: Option<&RateHistory>,
) -> RepriceSheet {
    let empty_surfaces: HashMap<String, LiveSurfaceValuator> = HashMap::new();
    evaluate_merchant_entries_with_surfaces(
        entries,
        grid_override,
        engine,
        now,
        min_craft_net_div,
        rate_history,
        &empty_surfaces,
    )
}

/// Evaluate all fetched [`TradeMerchantEntry`] items using preloaded per-slot
/// [`LiveSurfaceValuator`]s (full valuation parity with `pcb advise`, Craft Lab, Craft Stash,
/// and `Ctrl+C` HUD overlays).
#[allow(clippy::too_many_arguments)]
pub fn evaluate_merchant_entries_with_surfaces(
    entries: Vec<TradeMerchantEntry>,
    grid_override: &HashMap<String, u32>,
    engine: &CraftSolverEngine,
    now: DateTime<Utc>,
    min_craft_net_div: f64,
    rate_history: Option<&RateHistory>,
    surfaces: &HashMap<String, LiveSurfaceValuator>,
) -> RepriceSheet {
    let prices = engine.prices();
    let cpd = prices.cpd;
    let epd = prices.ex_per_div;
    let total_entries = entries.len();

    let mut groups: Vec<(&str, String, Vec<usize>)> = Vec::new();
    let mut text_to_group: HashMap<&str, usize> = HashMap::new();
    for (idx, entry) in entries.iter().enumerate() {
        if let Some(&g_idx) = text_to_group.get(entry.item_text.as_str()) {
            groups[g_idx].2.push(idx);
        } else {
            let g_idx = groups.len();
            text_to_group.insert(entry.item_text.as_str(), g_idx);
            let (slot_key, _) =
                fast_slot_key_and_ilvl(&entry.item_text, &entry.base_type, entry.ilvl);
            groups.push((entry.item_text.as_str(), slot_key, vec![idx]));
        }
    }

    let mut solved_by_idx: Vec<Option<SolveReport>> = vec![None; total_entries];
    if !groups.is_empty() {
        let max_workers = std::thread::available_parallelism()
            .map(|n| n.get())
            .unwrap_or(4)
            .clamp(1, 8);
        let num_workers = max_workers.min(groups.len());
        let total_unique = groups.len();
        if total_unique >= 8 {
            eprintln!(
                "[merchant] evaluating {total_entries} listings ({total_unique} unique) across {num_workers} threads..."
            );
        }

        let depth = 2u8;
        let include_mdp = false;

        let solve_one =
            |text: &str,
             slot_key: &str,
             local_pools: &mut HashMap<(String, u8), (ModPools, usize)>| {
                if text.trim().is_empty() {
                    Err("empty item text".into())
                } else {
                    let surface_val: Option<&dyn LeafValuator> = surfaces
                        .get(slot_key)
                        .map(|v| v as &dyn LeafValuator);
                    engine.solve_item_with_pool_cache_and_valuator(
                        text,
                        depth,
                        include_mdp,
                        local_pools,
                        surface_val,
                    )
                }
            };

        let group_reports: Vec<Result<SolveReport, String>> = if num_workers <= 1 {
            let mut local_pools: HashMap<(String, u8), (ModPools, usize)> = HashMap::new();
            groups
                .iter()
                .map(|(text, slot_key, _)| solve_one(text, slot_key, &mut local_pools))
                .collect()
        } else {
            let next_work = AtomicUsize::new(0);
            let completed = AtomicUsize::new(0);
            let groups_slice: &[(&str, String, Vec<usize>)] = &groups;
            let solve_ref = &solve_one;

            let worker_batches: Vec<Vec<(usize, Result<SolveReport, String>)>> =
                std::thread::scope(|s| {
                    let handles: Vec<_> = (0..num_workers)
                        .map(|_| {
                            let next_ref = &next_work;
                            let done_ref = &completed;
                            s.spawn(move || {
                                let mut local_pools: HashMap<(String, u8), (ModPools, usize)> =
                                    HashMap::new();
                                let mut batch = Vec::new();
                                loop {
                                    let g_idx = next_ref.fetch_add(1, Ordering::Relaxed);
                                    if g_idx >= groups_slice.len() {
                                        break;
                                    }
                                    let (text, ref slot_key, _) = groups_slice[g_idx];
                                    let rep = solve_ref(text, slot_key, &mut local_pools);
                                    batch.push((g_idx, rep));

                                    let done = done_ref.fetch_add(1, Ordering::Relaxed) + 1;
                                    if done.is_multiple_of(25) || done == total_unique {
                                        eprintln!(
                                            "[merchant] evaluated {done}/{total_unique} unique listings..."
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

        for ((_, _, indices), rep) in groups.into_iter().zip(group_reports) {
            if let Ok(report) = rep {
                for orig_idx in indices {
                    solved_by_idx[orig_idx] = Some(report.clone());
                }
            }
        }
    }

    let items: Vec<RepriceItem> = entries
        .iter()
        .enumerate()
        .map(|(idx, entry)| {
            classify_merchant_item_with_rates(
                entry,
                solved_by_idx[idx].as_ref(),
                now,
                cpd,
                epd,
                min_craft_net_div,
                rate_history,
            )
        })
        .collect();

    let mut tabs: HashMap<String, RepriceTabMeta> = HashMap::new();
    let mut max_extents: HashMap<String, u32> = HashMap::new();
    for it in &items {
        let ext = (it.x + it.w.max(1)).max(it.y + it.h.max(1));
        max_extents
            .entry(it.tab.clone())
            .and_modify(|m| *m = (*m).max(ext))
            .or_insert(ext);

        let meta = tabs.entry(it.tab.clone()).or_insert_with(|| RepriceTabMeta {
            name: it.tab.clone(),
            grid: DEFAULT_GRID_DIM,
            total: 0,
            cut: 0,
            hold: 0,
            raise: 0,
            craft: 0,
        });
        meta.total += 1;
        match it.parsed_action() {
            RepriceAction::Cut => meta.cut += 1,
            RepriceAction::Raise => meta.raise += 1,
            RepriceAction::Craft => meta.craft += 1,
            RepriceAction::Hold => meta.hold += 1,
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

    RepriceSheet {
        schema_version: Some(SUPPORTED_SHEET_SCHEMA_VERSION),
        at_utc: now.format("%Y-%m-%dT%H:%M:%SZ").to_string(),
        account: None,
        grid_rect: None,
        tabs,
        items,
        done_ids: Vec::new(),
    }
}

/// Shared end-to-end native runner for BOTH `pcb merchant --refresh` and the GPUI
/// **"Refresh Merchant"** button:
/// 1. Reads account & grid overrides from `craft_stash_config.json` (falling back to
///    `reprice_sheet.json`'s `account` field or `--account` override).
/// 2. Queries Trade2 `status: securable` Merchant Tab listings (excluding `wisdom`). Live scans
///    always fetch fresh `/api/trade2/fetch` payloads (never serving stale tab names, coordinates,
///    or prices from `merchant_item_cache.json` since Trade2 listing IDs do not change when a
///    player renames a merchant stash tab), then atomically persist the fresh live snapshot into
///    `merchant_item_cache.json` for offline `--from-cache` re-evaluation.
/// 3. Evaluates all listings in parallel across up to 8 threads via `CraftSolverEngine`
///    (`eval_trees_1_0.bin`, `poe2db_1_0.json`, and cached `poe.ninja` `SolverPrices`).
/// 4. Applies PoE2 1.0 repricing rules (including the `age_h < 12.0` HOLD cap), auto-detects
///    12×12 vs 24×24 quad grids, preserves `reprice_done.json`, and atomically writes
///    `reprice_sheet.json`.
const MERCHANT_ITEM_CACHE_SCHEMA_VERSION: u32 = 2;

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
struct MerchantItemCacheFile {
    schema_version: u32,
    entries: HashMap<String, TradeMerchantEntry>,
}

fn load_merchant_item_cache(
    path: &Path,
    from_cache_only: bool,
    force_rescan: bool,
) -> HashMap<String, TradeMerchantEntry> {
    if !from_cache_only {
        if force_rescan {
            eprintln!("[merchant] --force enabled: bypassing merchant_item_cache.json for full clean re-fetch");
        }
        // Always bypass listing-ID cache on live refreshes: renaming a Merchant Stash Tab in-game
        // (or moving/repricing items in place) preserves the Trade2 listing ID, so reusing cached
        // entries would freeze old tab names, coordinates, and prices.
        return HashMap::new();
    }
    let Ok(raw) = std::fs::read_to_string(path) else {
        return HashMap::new();
    };
    if let Ok(file) = serde_json::from_str::<MerchantItemCacheFile>(&raw) {
        return file.entries;
    }
    serde_json::from_str(&raw).unwrap_or_default()
}

pub fn run_merchant_reprice_scan(
    opts: &MerchantScanOptions,
    trade: Option<&TradeClient>,
) -> Result<RepriceSheet> {
    let cfg_path = craft_stash_config_path(&opts.state_dir, &opts.league);
    let mut cfg = CraftStashConfig::load(&cfg_path).unwrap_or_default();

    if let Some(acct) = poe2_merchant::resolve_merchant_account(
        &opts.state_dir,
        &opts.league,
        opts.account_override.as_deref(),
    ) {
        cfg.account = acct;
    }

    if !cfg.is_configured() {
        bail!(
            "Merchant account is not configured. Set \"account\" in {} (e.g. {{\"account\":\"YourName#1234\"}}) or pass --account.",
            cfg_path.display()
        );
    }

    let item_cache_path =
        league_state_dir(&opts.state_dir, &opts.league).join("merchant_item_cache.json");
    let mut item_cache =
        load_merchant_item_cache(&item_cache_path, opts.from_cache_only, opts.force_rescan);

    let mut prefilter_tabs: Vec<String> = Vec::new();
    let mut prefilter_tags: Vec<String> = Vec::new();
    let entries = if opts.from_cache_only {
        if item_cache.is_empty() {
            bail!(
                "No cached Merchant items found at {}. Run `pcb merchant --refresh` first.",
                item_cache_path.display()
            );
        }
        for e in item_cache.values() {
            if !e.tab.trim().is_empty() {
                prefilter_tabs.push(e.tab.trim().to_string());
            }
            if !e.price_tag.trim().is_empty() {
                prefilter_tags.push(e.price_tag.trim().to_string());
            }
        }
        let mut cached = filter_merchant_entries(
            item_cache.values().cloned().collect(),
            Some("wisdom"),
        );
        cached.sort_by(|a, b| {
            a.tab
                .cmp(&b.tab)
                .then_with(|| (a.y, a.x).cmp(&(b.y, b.x)))
                .then_with(|| a.id.cmp(&b.id))
        });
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
            .fetch_account_merchant_stash_cached(
                &opts.league,
                &cfg.account,
                Some("wisdom"),
                &mut item_cache,
            )
            .context("Trade2 Merchant Tab scan failed")?;

        // Retain live listing IDs + persist schema-v2 disk cache atomically so unchanged listings skip /fetch.
        let active_ids: HashSet<&str> = fetched.iter().map(|e| e.id.as_str()).collect();
        item_cache.retain(|k, _| active_ids.contains(k.as_str()));
        let cache_file = MerchantItemCacheFile {
            schema_version: MERCHANT_ITEM_CACHE_SCHEMA_VERSION,
            entries: item_cache,
        };
        if let Ok(bytes) = serde_json::to_vec(&cache_file) {
            let _ = atomic_write_bytes(&item_cache_path, &bytes);
        }
        fetched
    };

    if entries.is_empty() {
        let league_dir = league_state_dir(&opts.state_dir, &opts.league);
        let rl_path = poe2_merchant::trade2_rate_limit_path(&league_dir);
        let cooldown = poe2_merchant::remaining_cooldown_secs(&rl_path);
        if prefilter_tabs.is_empty() && prefilter_tags.is_empty() {
            let (stabs, stags) =
                discover_cached_tabs_and_tags(&league_dir.join("craft_stash_item_cache.json"));
            prefilter_tabs = stabs;
            prefilter_tags = stags;
        }
        let diag = format_empty_tab_diagnostic(
            "Merchant",
            &cfg.account,
            &opts.league,
            "public merchant buyouts (divine/chaos/exalted, excluding wisdom)",
            &prefilter_tabs,
            &prefilter_tags,
            (cooldown > 0).then_some(cooldown),
        );
        eprintln!("[merchant] {diag}");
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
    let solver_prices = solver_prices_from_book(&book);
    engine.set_prices(solver_prices.clone());

    let now = Utc::now();
    let rh_path = rate_history_path(&opts.state_dir, &opts.league);
    let rate_history = RateHistory::record_hourly_on_disk(
        &rh_path,
        now,
        solver_prices.cpd,
        solver_prices.ex_per_div,
    )
    .unwrap_or_else(|_| RateHistory::load(&rh_path));

    let league_dir = league_state_dir(&opts.state_dir, &opts.league);
    let batch_slots: HashSet<String> = entries
        .iter()
        .map(|e| fast_slot_key_and_ilvl(&e.item_text, &e.base_type, e.ilvl).0)
        .filter(|sk| !sk.is_empty() && !sk.eq_ignore_ascii_case("Unknown"))
        .collect();
    let (surfaces, _surface_mtimes) =
        load_league_live_surfaces_for_slots(&league_dir, Some(&batch_slots));
    if !surfaces.is_empty() {
        eprintln!(
            "[merchant] loaded {} live Trade2 slot surfaces for parity valuation",
            surfaces.len()
        );
    }

    let mut sheet = evaluate_merchant_entries_with_surfaces(
        entries,
        &cfg.grid_override,
        &engine,
        now,
        opts.min_craft_net_div,
        Some(&rate_history),
        &surfaces,
    );
    sheet.account = Some(cfg.account.clone());

    let sheet_path = reprice_sheet_path(&opts.state_dir, &opts.league);
    sheet
        .save_atomic(&sheet_path)
        .with_context(|| format!("failed to save {}", sheet_path.display()))?;

    // Preserve existing reprice_done.json sidecar state and merge it into the returned sheet.
    let done_path = reprice_done_path(&opts.state_dir, &opts.league);
    if let Ok(done) = DoneState::load(&done_path) {
        sheet.merge_done_state(&done);
    }

    Ok(sheet)
}

pub fn load_reprice_sheet(state_dir: &Path, league: &str) -> Option<RepriceSheet> {
    let mut sheet = RepriceSheet::load_for_league(state_dir, league)?;
    let done_path = reprice_done_path(state_dir, league);
    if let Ok(done) = DoneState::load(&done_path) {
        sheet.merge_done_state(&done);
    }
    Some(sheet)
}

/// Return merchant tab names in priority order (`ordered_tabs`), keeping only tabs that still
/// have at least one undone actionable item (`CUT`, `RAISE`, or `CRAFT`).
pub fn actionable_tab_names(sheet: &RepriceSheet) -> Vec<String> {
    let done = sheet.done_set();
    ordered_tabs(sheet)
        .into_iter()
        .filter(|tab| {
            sheet.items.iter().any(|it| {
                it.tab == *tab
                    && !done.contains(it.id.as_str())
                    && matches!(
                        it.parsed_action(),
                        RepriceAction::Cut | RepriceAction::Raise | RepriceAction::Craft
                    )
            })
        })
        .collect()
}

/// Format a concise F6 Reprice HUD header banner (`Reprice "{tab}" · {n} to change · F6 next`
/// or `Nothing left to reprice` when zero actionable items remain).
pub fn format_reprice_banner(
    tab_name: &str,
    tab_idx: usize,
    tab_count: usize,
    actionable_count: usize,
) -> String {
    if actionable_count == 0 {
        return "Nothing left to reprice".to_string();
    }
    if tab_count > 1 {
        format!(
            "Reprice \"{tab_name}\" · {actionable_count} to change · F6 next ({}/{})",
            tab_idx + 1,
            tab_count
        )
    } else {
        format!("Reprice \"{tab_name}\" · {actionable_count} to change · F6 next")
    }
}

/// Build a Direct2D `HudScene` overlaying a single merchant tab's actionable items directly on
/// PoE2's grid, plus the screen-space panel bounding box so clicks inside the tab do not dismiss
/// the overlay. Unchanged `HOLD` items are omitted to keep the stash art clean.
pub fn build_reprice_scene(
    sheet: &RepriceSheet,
    tab_name: &str,
    tab_idx: usize,
    tab_count: usize,
    screen: PixelBox,
    theme: &HudTheme,
) -> (HudScene, PixelBox) {
    let view = GameView::new(screen.width, screen.height);
    let grid_rect = sheet.grid_rect.unwrap_or_default();
    let grid_dim_u32 = sheet.grid_dim_for_tab(tab_name);
    let grid_dim = grid_dim_u32 as f64;

    let done = sheet.done_set();
    let mut labels = Vec::new();
    let mut cut_cnt = 0usize;
    let mut raise_cnt = 0usize;
    let mut craft_cnt = 0usize;

    for it in sheet.items.iter().filter(|i| i.tab == tab_name) {
        if done.contains(it.id.as_str()) {
            continue;
        }
        let rect = tile_rect_in_grid(it, grid_rect, grid_dim_u32);
        let x0 = rect.x.round() as i32;
        let y0 = rect.y.round() as i32;
        let x1 = (rect.x + rect.width).round() as i32;
        let y1 = (rect.y + rect.height).round() as i32;
        let bounds = PixelBox::new(x0, y0, (x1 - x0).max(16), (y1 - y0).max(16));

        match it.parsed_action() {
            RepriceAction::Cut => {
                cut_cnt += 1;
                labels.push(HudLabel {
                    bounds,
                    text: format!("▼ {}", it.new_price),
                    tier: PriceTier::Divine,
                    mark: Some("CUT".into()),
                    caption: Some(it.name.clone()),
                    highlight: true,
                    unit_hint: Some(format!("{}→", it.current_price)),
                    show_div_icon: false,
                    color: Some("#FF6B63".into()),
                    font_size: Some(if grid_dim > 12.0 { 13.0 } else { 17.5 }),
                    dim: false,
                });
            }
            RepriceAction::Raise => {
                raise_cnt += 1;
                labels.push(HudLabel {
                    bounds,
                    text: format!("▲ {}", it.new_price),
                    tier: PriceTier::High,
                    mark: Some("RAISE".into()),
                    caption: Some(it.name.clone()),
                    highlight: true,
                    unit_hint: Some(format!("{}→", it.current_price)),
                    show_div_icon: false,
                    color: Some("#7EE887".into()),
                    font_size: Some(if grid_dim > 12.0 { 13.0 } else { 17.5 }),
                    dim: false,
                });
            }
            RepriceAction::Craft => {
                craft_cnt += 1;
                labels.push(HudLabel {
                    bounds,
                    text: "CRAFT".to_string(),
                    tier: PriceTier::High,
                    mark: Some("CRAFT".into()),
                    caption: Some(it.name.clone()),
                    highlight: true,
                    unit_hint: Some(it.current_price.clone()),
                    show_div_icon: false,
                    color: Some("#F0C850".into()),
                    font_size: Some(if grid_dim > 12.0 { 11.5 } else { 15.0 }),
                    dim: false,
                });
            }
            RepriceAction::Hold => {
                // Omit grey noise labels on unchanged HOLD items so stash art stays clean.
            }
        }
    }

    let actionable_cnt = cut_cnt + raise_cnt + craft_cnt;
    let summary_line = format_reprice_banner(tab_name, tab_idx, tab_count, actionable_cnt);
    let summary_anchor = PixelBox::new(
        grid_rect.x.round() as i32,
        (grid_rect.y - 44.0).max(8.0).round() as i32,
        grid_rect.width.round() as i32,
        36,
    );

    // Screen-space bounding rect covering the Merchant Tab + header so clicking items inside
    // to reprice them never dismisses the overlay.
    let panel_x = ((grid_rect.x - 16.0).max(0.0) * view.scale).round() as i32 + view.crop_left + screen.x;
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    fn sample_sheet() -> RepriceSheet {
        let mut tabs = HashMap::new();
        tabs.insert(
            "Boots".into(),
            RepriceTabMeta {
                name: "Boots".into(),
                grid: 12,
                total: 2,
                cut: 1,
                hold: 1,
                raise: 0,
                craft: 0,
            },
        );
        tabs.insert(
            "2+d".into(),
            RepriceTabMeta {
                name: "2+d".into(),
                grid: 12,
                total: 2,
                cut: 2,
                hold: 0,
                raise: 0,
                craft: 0,
            },
        );
        RepriceSheet {
            schema_version: None,
            at_utc: "2026-12-17T09:00:00Z".into(),
            account: None,
            grid_rect: None,
            tabs,
            items: vec![
                RepriceItem {
                    id: "a".into(),
                    name: "Ghoul Road".into(),
                    base: "Sekhema Sandals".into(),
                    tab: "Boots".into(),
                    x: 0,
                    y: 0,
                    w: 2,
                    h: 2,
                    current_price: "12d".into(),
                    new_price: "11d".into(),
                    action: "CUT".into(),
                    reason: "Slow 10h".into(),
                    age_hours: 10.0,
                    inflation_bleed_pct: None,
                },
                RepriceItem {
                    id: "b".into(),
                    name: "Hold Boot".into(),
                    base: "Bound Sandals".into(),
                    tab: "Boots".into(),
                    x: 2,
                    y: 0,
                    w: 2,
                    h: 2,
                    current_price: "5d".into(),
                    new_price: "5d".into(),
                    action: "HOLD".into(),
                    reason: "Fresh".into(),
                    age_hours: 1.0,
                    inflation_bleed_pct: None,
                },
                RepriceItem {
                    id: "c".into(),
                    name: "Storm Bind".into(),
                    base: "Wide Belt".into(),
                    tab: "2+d".into(),
                    x: 4,
                    y: 8,
                    w: 2,
                    h: 1,
                    current_price: "4d".into(),
                    new_price: "95c".into(),
                    action: "CUT".into(),
                    reason: "Slow".into(),
                    age_hours: 10.0,
                    inflation_bleed_pct: None,
                },
                RepriceItem {
                    id: "d".into(),
                    name: "Victory Call".into(),
                    base: "Tasalian Focus".into(),
                    tab: "2+d".into(),
                    x: 10,
                    y: 2,
                    w: 2,
                    h: 2,
                    current_price: "30d".into(),
                    new_price: "27d".into(),
                    action: "CUT".into(),
                    reason: "Trim".into(),
                    age_hours: 5.0,
                    inflation_bleed_pct: None,
                },
            ],
            done_ids: Vec::new(),
        }
    }

    #[test]
    fn ordered_tabs_prioritizes_highest_cut_count() {
        let sheet = sample_sheet();
        let order = ordered_tabs(&sheet);
        assert_eq!(order, vec!["2+d".to_string(), "Boots".to_string()]);
    }

    #[test]
    fn build_scene_drops_holds_uses_directional_arrows_and_actionable_tabs() {
        let mut sheet = sample_sheet();
        // Add a RAISE item in Boots and a HOLD-only tab to verify filtering + arrow direction
        sheet.items.push(RepriceItem {
            id: "r1".into(),
            name: "Sky Tread".into(),
            base: "Sekhema Sandals".into(),
            tab: "Boots".into(),
            x: 4,
            y: 0,
            w: 2,
            h: 2,
            current_price: "18d".into(),
            new_price: "22d".into(),
            action: "RAISE".into(),
            reason: "Underpriced".into(),
            age_hours: 2.0,
            inflation_bleed_pct: None,
        });
        sheet.tabs.insert(
            "HoldOnly".into(),
            RepriceTabMeta {
                name: "HoldOnly".into(),
                grid: 12,
                total: 1,
                cut: 0,
                hold: 1,
                raise: 0,
                craft: 0,
            },
        );
        sheet.items.push(RepriceItem {
            id: "h1".into(),
            name: "Quiet Ring".into(),
            base: "Gold Ring".into(),
            tab: "HoldOnly".into(),
            x: 0,
            y: 0,
            w: 1,
            h: 1,
            current_price: "2d".into(),
            new_price: "2d".into(),
            action: "HOLD".into(),
            reason: "Fresh".into(),
            age_hours: 1.0,
            inflation_bleed_pct: None,
        });

        // actionable_tab_names excludes HoldOnly while preserving exact ordered_tabs priority order
        assert_eq!(
            actionable_tab_names(&sheet),
            vec!["Boots".to_string(), "2+d".to_string()]
        );

        let screen = PixelBox::new(0, 0, 2560, 1440);
        let (scene, panel) =
            build_reprice_scene(&sheet, "Boots", 1, 2, screen, &HudTheme::default());
        // Only CUT + RAISE emitted; HOLD item is dropped completely!
        assert_eq!(scene.labels.len(), 2);
        let cut = scene
            .labels
            .iter()
            .find(|l| l.mark.as_deref() == Some("CUT"))
            .expect("CUT label");
        assert_eq!(cut.text, "▼ 11d");
        assert_eq!(cut.unit_hint.as_deref(), Some("12d→"));
        assert_eq!(cut.bounds.x, 22);
        assert_eq!(cut.bounds.y, 168);
        assert_eq!(cut.bounds.width, 140);
        assert_eq!(cut.bounds.height, 140);

        let raise = scene
            .labels
            .iter()
            .find(|l| l.mark.as_deref() == Some("RAISE"))
            .expect("RAISE label");
        assert_eq!(raise.text, "▲ 22d");
        assert_eq!(raise.unit_hint.as_deref(), Some("18d→"));

        assert_eq!(
            scene.summary_lines[0],
            "Reprice \"Boots\" · 2 to change · F6 next (2/2)"
        );
        assert!(panel.holds(400, 500));
        assert!(!panel.holds(1600, 500));

        // Marking Boots' actionable items done removes it from actionable_tab_names and yields clean empty banner
        sheet.done_ids.push("a".into());
        sheet.done_ids.push("r1".into());
        assert_eq!(actionable_tab_names(&sheet), vec!["2+d".to_string()]);
        let (empty_scene, _) =
            build_reprice_scene(&sheet, "Boots", 0, 1, screen, &HudTheme::default());
        assert!(empty_scene.labels.is_empty());
        assert_eq!(empty_scene.summary_lines[0], "Nothing left to reprice");
    }

    fn make_merchant_entry(
        id: &str,
        tab: &str,
        x: u32,
        y: u32,
        amount: f64,
        currency: &str,
        indexed_utc: &str,
    ) -> TradeMerchantEntry {
        TradeMerchantEntry {
            id: id.into(),
            tab: tab.into(),
            x,
            y,
            w: 2,
            h: 2,
            price_amount: amount,
            price_currency: currency.into(),
            price_tag: format!("{amount} {currency}"),
            indexed_utc: indexed_utc.into(),
            name: "Ghoul Road".into(),
            base_type: "Sekhema Sandals".into(),
            rarity: "Rare".into(),
            ilvl: 82,
            item_text: "Item Class: Boots\nRarity: Rare\nGhoul Road\nSekhema Sandals\n--------\nItem Level: 82\n--------\n+30 to maximum Energy Shield".into(),
        }
    }

    fn make_solve_report(q50_d: f64, kind: &str, short_name: &str, ev_d: f64) -> SolveReport {
        use poe2_craft_solver::{RankedMove, VisualSlots};
        SolveReport {
            engine: "test".into(),
            item: "Ghoul Road".into(),
            item_name: "Ghoul Road".into(),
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
            chaos_per_div: 25.0,
            vendor_for_gold: false,
            projected_es_greater: 0,
            projected_es_perfect: 0,
            total_dps: 0.0,
            phys_dps: 0.0,
            ele_dps: 0.0,
            current_value_d: q50_d,
            current_floor_q30_d: q50_d * 0.85,
            current_median_q50_d: q50_d,
            comp_confidence: poe2_craft_solver::CompConfidence::Low,
            local_k_comps: 0,
            knn_median_div: None,
            unk_poe2db_weights: 0,
            depth: 2,
            states_evaluated: 8,
            elapsed_ms: 1.0,
            warnings: Vec::new(),
            eval_attribution: Vec::new(),
            ranked_lines: vec![RankedMove {
                action: short_name.into(),
                kind: kind.into(),
                short_name: short_name.into(),
                badge: String::new(),
                cost_d: 0.3,
                ev_d,
                floor_ev_d: None,
                gain_d: ev_d - q50_d,
                exp_total_spend_d: None,
                std_d: None,
                target_slot_id: String::new(),
                target_mod_text: String::new(),
                target_mode: "none".into(),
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
    fn reprice_rules_age_12h_never_stays_stuck_in_underpriced_hold() {
        let now = DateTime::parse_from_rfc3339("2026-12-18T18:00:00Z")
            .unwrap()
            .with_timezone(&Utc);
        // 13h old, listed at 5d while model thinks it's worth 9d (would be RAISE/HOLD if < 12h)
        let entry = make_merchant_entry("stale-under", "Boots", 0, 0, 5.0, "divine", "2026-12-18T05:00:00Z");
        let rep = make_solve_report(9.0, "STOP", "Sell As-Is", 9.0);
        let item = classify_merchant_item(&entry, Some(&rep), now, 25.0, 200.0);

        assert_eq!(item.parsed_action(), RepriceAction::Cut);
        assert_eq!(item.current_price, "5d");
        assert_eq!(item.new_price, "4d");
        assert!((item.age_hours - 13.0).abs() < 0.11);
        assert!(item.reason.contains("Stale 13.0h"));
    }

    #[test]
    fn reprice_rules_cut_raise_craft_hold_transitions_and_1c_floor() {
        let now = DateTime::parse_from_rfc3339("2026-12-18T18:00:00Z")
            .unwrap()
            .with_timezone(&Utc);

        // 1) CUT: age >= 4h and ask > model * 1.15
        let e_cut = make_merchant_entry("cut1", "Boots", 0, 0, 12.0, "divine", "2026-12-18T12:00:00Z");
        let r_cut = make_solve_report(8.0, "STOP", "Sell As-Is", 8.0);
        let i_cut = classify_merchant_item(&e_cut, Some(&r_cut), now, 25.0, 200.0);
        assert_eq!(i_cut.parsed_action(), RepriceAction::Cut);
        assert_eq!(i_cut.current_price, "12d");
        assert_eq!(i_cut.new_price, "10d");

        // 2) RAISE: age < 12h, model >= ask * 1.50, ask >= 0.5d
        let e_raise = make_merchant_entry("raise1", "2+d", 2, 0, 2.0, "divine", "2026-12-18T15:00:00Z");
        let r_raise = make_solve_report(4.0, "STOP", "Sell As-Is", 4.0);
        let i_raise = classify_merchant_item(&e_raise, Some(&r_raise), now, 25.0, 200.0);
        assert_eq!(i_raise.parsed_action(), RepriceAction::Raise);
        assert_eq!(i_raise.current_price, "2d");
        assert_eq!(i_raise.new_price, "3d");
        assert!(i_raise.reason.contains("Underpriced vs model"));

        // 3) CRAFT: opt_ev_d - model_d >= 1.5 and top_kind != STOP
        let e_craft = make_merchant_entry("craft1", "2+d", 4, 0, 4.0, "divine", "2026-12-18T16:30:00Z");
        let r_craft = make_solve_report(4.2, "HORROR", "Essence of Horror", 7.0);
        let i_craft = classify_merchant_item(&e_craft, Some(&r_craft), now, 25.0, 200.0);
        assert_eq!(i_craft.parsed_action(), RepriceAction::Craft);
        assert_eq!(i_craft.new_price, "4d");
        assert!(i_craft.reason.contains("Essence of Horror"));

        // 4) HOLD: fresh & fairly priced
        let e_hold = make_merchant_entry("hold1", "Boots", 6, 0, 5.0, "divine", "2026-12-18T17:00:00Z");
        let r_hold = make_solve_report(4.8, "STOP", "Sell As-Is", 4.8);
        let i_hold = classify_merchant_item(&e_hold, Some(&r_hold), now, 25.0, 200.0);
        assert_eq!(i_hold.parsed_action(), RepriceAction::Hold);
        assert_eq!(i_hold.new_price, "5d");

        // 5) 1c floor: never cuts below 1c even when 24h stale
        let e_floor = make_merchant_entry("floor1", "Dump", 8, 0, 1.0, "chaos", "2026-12-17T18:00:00Z");
        let r_floor = make_solve_report(0.01, "STOP", "Sell As-Is", 0.01);
        let i_floor = classify_merchant_item(&e_floor, Some(&r_floor), now, 25.0, 200.0);
        assert_eq!(i_floor.parsed_action(), RepriceAction::Hold);
        assert_eq!(i_floor.new_price, "1c");
        assert!(i_floor.reason.contains("1c floor"));
    }

    #[test]
    fn merchant_price_rounding_produces_clean_div_and_chaos_increments() {
        let cpd = 25.0;
        assert_eq!(
            round_merchant_price(24.6, cpd, PriceDirection::Cut, 30.0).map(|x| x.0),
            Some("25d".into())
        );
        assert_eq!(
            round_merchant_price(9.84, cpd, PriceDirection::Cut, 12.0).map(|x| x.0),
            Some("10d".into())
        );
        assert_eq!(
            round_merchant_price(1.64, cpd, PriceDirection::Cut, 2.0).map(|x| x.0),
            Some("40c".into())
        );
        assert_eq!(
            round_merchant_price(0.82, cpd, PriceDirection::Cut, 1.0).map(|x| x.0),
            Some("20c".into())
        );
        assert_eq!(
            round_merchant_price(0.04, cpd, PriceDirection::Cut, 2.0 / cpd).map(|x| x.0),
            Some("1c".into())
        );
        assert_eq!(
            round_merchant_price(0.02, cpd, PriceDirection::Cut, 1.0 / cpd),
            None
        );
        assert_eq!(
            round_merchant_price(3.3, cpd, PriceDirection::Raise, 2.0).map(|x| x.0),
            Some("3d".into())
        );
        assert_eq!(
            round_merchant_price(1.4, cpd, PriceDirection::Raise, 1.0).map(|x| x.0),
            Some("35c".into())
        );
    }

    #[test]
    fn offline_cached_merchant_scan_evaluates_preserves_done_and_detects_quad_grid() {
        let dir = std::env::temp_dir().join(format!(
            "poe2-merchant-cached-scan-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        let league = "Test League";
        let lg_dir = league_state_dir(&dir, league);
        std::fs::create_dir_all(&lg_dir).unwrap();

        // Shared craft_stash_config.json provides account
        let cfg = CraftStashConfig {
            account: "TestExile#1234".into(),
            ..Default::default()
        };
        cfg.save_atomic(&craft_stash_config_path(&dir, league))
            .unwrap();

        // Pre-existing reprice_done.json must be preserved
        let done = DoneState {
            done_ids: vec!["m-quad".into()],
        };
        done.save_atomic(&reprice_done_path(&dir, league)).unwrap();

        // Disk-backed merchant_item_cache.json with a 12x12 tab, a 24x24 quad tab, and a wisdom item (excluded)
        let mut cache: HashMap<String, TradeMerchantEntry> = HashMap::new();
        cache.insert(
            "m-boots".into(),
            make_merchant_entry("m-boots", "Boots", 0, 0, 10.0, "divine", "2026-01-01T00:00:00Z"),
        );
        cache.insert(
            "m-quad".into(),
            make_merchant_entry("m-quad", "QuadDump", 18, 20, 4.0, "divine", "2026-01-01T00:00:00Z"),
        );
        cache.insert(
            "m-wisdom".into(),
            make_merchant_entry("m-wisdom", "Craft", 0, 0, 999.0, "wisdom", "2026-01-01T00:00:00Z"),
        );
        std::fs::write(
            lg_dir.join("merchant_item_cache.json"),
            serde_json::to_string_pretty(&cache).unwrap(),
        )
        .unwrap();

        let opts = MerchantScanOptions {
            league: league.into(),
            state_dir: dir.clone(),
            data_dir: dir.join("empty_data"),
            account_override: None,
            from_cache_only: true,
            force_rescan: false,
            min_craft_net_div: 0.0,
        };
        let sheet = run_merchant_reprice_scan(&opts, None).expect("offline cached merchant scan");

        // Wisdom item excluded; 2 merchant items evaluated
        assert_eq!(sheet.items.len(), 2);
        assert!(sheet.items.iter().all(|i| i.id != "m-wisdom"));
        // Stale items (>= 12h old) are CUT
        assert!(sheet.items.iter().all(|i| i.is_cut()));
        // Auto-detected 12x12 vs 24x24 quad grid
        assert_eq!(sheet.grid_dim_for_tab("Boots"), 12);
        assert_eq!(sheet.grid_dim_for_tab("QuadDump"), 24);
        // Existing reprice_done.json preserved & merged
        assert!(sheet.done_set().contains("m-quad"));
        // reprice_sheet.json atomically written on disk
        let disk_sheet = load_reprice_sheet(&dir, league).expect("reload saved reprice_sheet.json");
        assert_eq!(disk_sheet.items.len(), 2);
        assert!(disk_sheet.done_set().contains("m-quad"));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn reprice_craft_action_blocked_when_opt_ev_below_ask_div() {
        let now = DateTime::parse_from_rfc3339("2026-12-18T18:00:00Z")
            .unwrap()
            .with_timezone(&Utc);
        // Listed at 16d (fresh 2h), model 4.0d, opt_ev 6.64d (gain 2.64d >= 1.5d, but 6.64 < 16*1.05):
        // must NOT recommend pulling a 16d listing to craft it into a 6.64d item!
        let e_high = make_merchant_entry("agony-16d", "2+d", 0, 0, 16.0, "divine", "2026-12-18T16:00:00Z");
        let r_low_ev = make_solve_report(4.0, "ESSENCE_RARE", "Essence of Hysteria", 6.64);
        let item_high = classify_merchant_item(&e_high, Some(&r_low_ev), now, 25.0, 200.0);
        assert_ne!(
            item_high.parsed_action(),
            RepriceAction::Craft,
            "must never recommend Craft when opt_ev_d (6.64d) < ask_div * 1.05 (16.8d)"
        );

        // Listed at 5d (fresh 2h), model 4.5d, opt_ev 7.0d (>= 5.25d and gain 2.5d >= 1.5d): Craft IS legal
        let e_good = make_merchant_entry("good-5d", "2+d", 2, 0, 5.0, "divine", "2026-12-18T16:00:00Z");
        let r_good_ev = make_solve_report(4.5, "HIDE_35", "Incurable Hide", 7.0);
        let item_good = classify_merchant_item(&e_good, Some(&r_good_ev), now, 25.0, 200.0);
        assert_eq!(item_good.parsed_action(), RepriceAction::Craft);

        // With min_craft_net_div = 3.0, +2.5d gain is below threshold -> HOLD instead of CRAFT
        let item_filtered =
            classify_merchant_item_with_min_net(&e_good, Some(&r_good_ev), now, 25.0, 200.0, 3.0);
        assert_eq!(item_filtered.parsed_action(), RepriceAction::Hold);
    }

    #[test]
    fn merchant_live_refresh_bypasses_listing_id_cache_so_renamed_tabs_refresh() {
        let dir = std::env::temp_dir().join(format!(
            "poe2_merchant_force_test_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let cache_path = dir.join("merchant_item_cache.json");
        let mut entries = HashMap::new();
        entries.insert(
            "m-1".into(),
            make_merchant_entry("m-1", "AI", 0, 0, 2.0, "divine", "2026-01-01T00:00:00Z"),
        );
        let file = MerchantItemCacheFile {
            schema_version: MERCHANT_ITEM_CACHE_SCHEMA_VERSION,
            entries,
        };
        std::fs::write(&cache_path, serde_json::to_vec(&file).unwrap()).unwrap();

        // Offline --from-cache mode loads disk cache cleanly
        assert_eq!(load_merchant_item_cache(&cache_path, true, false).len(), 1);
        // Live refresh (both normal and --force) must bypass stale listing-ID cache so
        // renamed tabs, moved items, and reprices always fetch fresh Trade2 metadata.
        assert!(
            load_merchant_item_cache(&cache_path, false, false).is_empty(),
            "live refresh must bypass merchant_item_cache.json so renamed tabs update"
        );
        assert!(
            load_merchant_item_cache(&cache_path, false, true).is_empty(),
            "force_rescan=true must bypass merchant_item_cache.json"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn inflation_bleed_alerts_detect_chaos_and_exalt_erosion_above_8pct_and_exempt_divines() {
        let t0 = DateTime::parse_from_rfc3339("2026-12-20T10:00:00Z")
            .unwrap()
            .with_timezone(&Utc);
        let t1 = DateTime::parse_from_rfc3339("2026-12-20T18:00:00Z")
            .unwrap()
            .with_timezone(&Utc);

        let mut hist = RateHistory::default();
        // At t0: 1d = 20c, 1d = 200ex
        assert!(hist.record_hourly(t0, 20.0, 200.0));
        // Duplicate same-hour tiny jitter is ignored
        assert!(!hist.record_hourly(t0 + chrono::Duration::minutes(15), 20.0, 200.0));
        // At t1: Chaos inflated to 25c/d (20% bleed), Exalt inflated to 250ex/d (20% bleed)
        assert!(hist.record_hourly(t1, 25.0, 250.0));
        assert_eq!(hist.snapshots.len(), 2);

        let chaos_entry =
            make_merchant_entry("c1", "Rings", 0, 0, 100.0, "chaos", "2026-12-20T10:30:00Z");
        let chaos_item =
            classify_merchant_item_with_rates(&chaos_entry, None, t1, 25.0, 250.0, 0.0, Some(&hist));
        assert_eq!(chaos_item.inflation_bleed_pct, Some(20.0));
        assert!(chaos_item.has_inflation_alert());
        assert_eq!(
            chaos_item.inflation_badge_label().as_deref(),
            Some("INFLATION -20%")
        );
        assert!(
            chaos_item.reason.contains("INFLATION -20%"),
            "reason must carry inflation hint: {}",
            chaos_item.reason
        );

        let exalt_entry =
            make_merchant_entry("e1", "Rings", 1, 0, 200.0, "exalted", "2026-12-20T10:30:00Z");
        let exalt_item =
            classify_merchant_item_with_rates(&exalt_entry, None, t1, 25.0, 250.0, 0.0, Some(&hist));
        assert_eq!(exalt_item.inflation_bleed_pct, Some(20.0));
        assert!(exalt_item.has_inflation_alert());

        // Divine listings never suffer Chaos/Exalt inflation bleed
        let div_entry =
            make_merchant_entry("d1", "Boots", 0, 0, 5.0, "divine", "2026-12-20T10:30:00Z");
        let div_item =
            classify_merchant_item_with_rates(&div_entry, None, t1, 25.0, 250.0, 0.0, Some(&hist));
        assert_eq!(div_item.inflation_bleed_pct, None);
        assert!(!div_item.has_inflation_alert());

        // Mild 5% inflation (20 -> 21.05c/d) must NOT trigger the >= 8% alert badge
        let mild_item =
            classify_merchant_item_with_rates(&chaos_entry, None, t1, 21.05, 210.0, 0.0, Some(&hist));
        assert!(mild_item.inflation_bleed_pct.unwrap_or(0.0) < 8.0);
        assert!(!mild_item.has_inflation_alert());
        assert_eq!(mild_item.inflation_badge_label(), None);
        assert!(!mild_item.reason.contains("INFLATION"));
    }

    #[test]
    fn merchant_evaluation_uses_live_surface_valuator_for_valuation_parity() {
        use poe2_merchant::live_surface::{LiveSlotSurface, SurfaceListing};

        let engine = CraftSolverEngine::from_parts(
            None,
            poe2_craft_solver::Poe2Db::empty(),
            poe2_craft_solver::SolverPrices::default(),
        );
        let now = DateTime::parse_from_rfc3339("2026-12-25T20:00:00Z")
            .unwrap()
            .with_timezone(&Utc);

        let listings: Vec<SurfaceListing> = [210.0, 220.0, 230.0, 240.0, 250.0]
            .into_iter()
            .enumerate()
            .map(|(i, es)| SurfaceListing {
                id: format!("b{i}"),
                base_type: "Sekhema Sandals".into(),
                ilvl: 82,
                sockets: 2,
                ms: 35,
                listed_es: es,
                proj_es: es,
                price_amount: 14.0 + i as f64,
                price_currency: "divine".into(),
                price_div: 14.0 + i as f64,
                price_label: format!("{}d", 14 + i),
                indexed_utc: "2026-12-25T18:00:00Z".into(),
                source_query: "s2_ms35_nohorror_es190".into(),
                ..Default::default()
            })
            .collect();
        let surf = LiveSlotSurface {
            schema_version: poe2_merchant::LIVE_SURFACE_SCHEMA_VERSION,
            league: "Conquerors of Wraeclast".into(),
            slot_key: "Boots (INT)".into(),
            slot_id: poe2_craft_solver::state::SLOT_BOOTS,
            fetched_at_utc: "2026-12-25T19:00:00Z".into(),
            fetched_at_epoch_s: 1_798_225_200,
            chaos_per_div: 25.0,
            ex_per_div: 350.0,
            queries: Vec::new(),
            listings,
            complete: true,
            missing_tags_count: 0,
            clean_base_floor_by_base: HashMap::new(),
        };
        let mut surfaces = HashMap::new();
        surfaces.insert(
            "Boots (INT)".to_string(),
            LiveSurfaceValuator::from_surface(surf),
        );

        let entry = TradeMerchantEntry {
            id: "boot-m1".into(),
            tab: "Boots".into(),
            x: 0,
            y: 0,
            w: 2,
            h: 2,
            price_amount: 2.0,
            price_currency: "divine".into(),
            price_tag: "2 divine".into(),
            indexed_utc: "2026-12-25T19:30:00Z".into(),
            name: "Storm Stride".into(),
            base_type: "Sekhema Sandals".into(),
            rarity: "Rare".into(),
            ilvl: 82,
            item_text: concat!(
                "Item Class: Boots\n",
                "Rarity: Rare\n",
                "Storm Stride\n",
                "Sekhema Sandals\n",
                "--------\n",
                "Quality: +20% (augmented)\n",
                "Energy Shield: 230 (augmented)\n",
                "--------\n",
                "Sockets: S S\n",
                "--------\n",
                "Item Level: 82\n",
                "--------\n",
                "35% increased Movement Speed\n",
                "+45 to maximum Energy Shield\n",
                "80% increased Energy Shield\n",
                "+40% to Fire Resistance",
            )
            .into(),
        };

        let sheet_with_surf = evaluate_merchant_entries_with_surfaces(
            vec![entry.clone()],
            &HashMap::new(),
            &engine,
            now,
            0.0,
            None,
            &surfaces,
        );
        let sheet_without_surf = evaluate_merchant_entries_with_rates(
            vec![entry],
            &HashMap::new(),
            &engine,
            now,
            0.0,
            None,
        );
        assert_eq!(
            sheet_with_surf.items[0].parsed_action(),
            RepriceAction::Raise,
            "2d ask vs ~16d LiveSurfaceValuator must trigger RAISE, got: {:?}",
            sheet_with_surf.items[0]
        );
        assert_ne!(
            sheet_with_surf.items[0].reason, sheet_without_surf.items[0].reason,
            "LiveSurfaceValuator must replace fallback model valuation in Merchant Reprice"
        );
    }

    #[test]
    fn high_roll_unique_never_emits_cut_in_merchant_reprice() {
        let now = DateTime::parse_from_rfc3339("2026-12-25T20:00:00Z")
            .unwrap()
            .with_timezone(&Utc);

        // 24h stale listing priced at 15d while model/floor says 1d -> MUST remain HOLD for high-roll Unique!
        let mut entry = make_merchant_entry(
            "u-ingenuity",
            "Uniques",
            0,
            0,
            15.0,
            "divine",
            "2026-12-24T20:00:00Z",
        );
        entry.name = "Ingenuity".into();
        entry.base_type = "Utility Belt".into();
        entry.rarity = "Unique".into();
        entry.item_text = "\
Item Class: Belts
Rarity: Unique
Ingenuity
Utility Belt
--------
Item Level: 82
--------
75(40-80)% increased bonuses gained from Equipped Rings"
            .into();

        let rep = make_solve_report(1.0, "STOP", "Sell As-Is", 1.0);
        let res = classify_merchant_item(&entry, Some(&rep), now, 25.0, 200.0);
        assert_eq!(
            res.parsed_action(),
            RepriceAction::Hold,
            "high-roll Unique must NEVER be auto-cut to poe.ninja floor: {:?}",
            res
        );
        assert_eq!(res.new_price, "15d");
        assert!(
            res.reason.contains("High-roll Unique (88% roll)")
                && res.reason.contains("verify on Trade2 before cutting to poe.ninja floor"),
            "unexpected high-roll unique reason: {}",
            res.reason
        );

        // Ordinary low-roll non-sensitive Unique still follows normal stale Dutch-auction CUT
        let mut low_u = make_merchant_entry(
            "u-low",
            "Uniques",
            2,
            0,
            5.0,
            "divine",
            "2026-12-24T20:00:00Z",
        );
        low_u.name = "Wanderlust".into();
        low_u.base_type = "Wrapped Sandals".into();
        low_u.rarity = "Unique".into();
        low_u.item_text = "\
Item Class: Boots
Rarity: Unique
Wanderlust
Wrapped Sandals
--------
Item Level: 70
--------
+12(10-20) to maximum Energy Shield
18(15-25)% increased Movement Speed"
            .into();
        let low_res = classify_merchant_item(&low_u, Some(&rep), now, 25.0, 200.0);
        assert_eq!(low_res.parsed_action(), RepriceAction::Cut);
    }

    #[test]
    fn reprice_exposes_empty_tab_diagnostic_for_zero_match_scans() {
        let diag = format_empty_tab_diagnostic(
            "Merchant",
            "TestExile#1234",
            "Conquerors of Wraeclast",
            "public merchant buyouts (excluding wisdom)",
            &["Wisdom1".into()],
            &["999 wisdom".into()],
            None,
        );
        assert!(diag.contains("0 Merchant items"));
        assert!(diag.contains("Wisdom1"));
        assert!(diag.contains("999 wisdom"));
    }
}
