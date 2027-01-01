//! Merchant Tab Reprice Overlay model, native Trade2 + V3 Velocity-Driven Merchant Repricer
//! (`pcb merchant --refresh` & GPUI **"Refresh Merchant"** button), and 1440p `HudScene`
//! builder (`F6`).
//!
//! Reads & writes the per-league exchange file `<app_data_root>\leagues\<league>\reprice_sheet.json`
//! (primary `%LOCALAPPDATA%\poe2-crafting-bench\`, fallback `%LOCALAPPDATA%\poe2-ledger\`)
//! and maps item `(x, y, w, h)` grid coordinates onto PoE2's left-side 12×12 (or 24×24 quad)
//! stash/merchant panel in 1440p reference coordinates so `CompositionHud` can draw click-through
//! Direct2D price badges directly over the in-game Merchant Tab.

pub use crate::craft_stash::format_empty_tab_diagnostic;
use crate::craft_stash::{
    advise_item_v3_offline_with_model, discover_cached_tabs_and_tags, format_compact_val,
    load_craft_stash_config_checked, load_done_state_checked, load_poe2db_checked,
    map_advisor_move_to_kind, resolve_solver_artifact, solver_prices_from_book,
};
use crate::market::{
    NinjaClient, TradeClient, TradeMerchantEntry, atomic_write_bytes, filter_merchant_entries,
};
use crate::models::{GameView, HudLabel, HudScene, PixelBox, PriceTier};
use crate::state::{HudTheme, league_state_dir};
use anyhow::{Context, Result, bail};
use chrono::{DateTime, Utc};
use poe2_craft_solver::{Poe2Db, SolverPrices};
use poe2_merchant::craft_advisor::eval::price_outcome_texts_with_loaded_model;
use poe2_merchant::local_model::{
    load_local_factor_model_cached_arc, load_model_overrides_cached_arc,
};
use poe2_merchant::{
    CraftAdvisorReport, CraftAdvisorRequest, DEFAULT_GRID_DIM, DoneState,
    INFLATION_BLEED_ALERT_PCT, QUAD_GRID_DIM, RateHistory, RepriceAction,
    SUPPORTED_SHEET_SCHEMA_VERSION, V3PriceSource, advise_item_v3, craft_stash_config_path,
    normalize_grid_dim, rate_history_path, reprice_done_path, tile_rect_in_grid,
};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

pub use crate::craft_stash::{build_craft_stash_overlay_frame, load_craft_stash_sheet};
pub use poe2_merchant::{
    DEFAULT_GRID_H, DEFAULT_GRID_W, DEFAULT_GRID_X, DEFAULT_GRID_Y, GridRect, RepriceItem,
    RepriceSheet, RepriceTabMeta, ordered_tabs, reprice_sheet_path,
};

/// Maximum number of merchant listing groups per scan promoted to Pass 2 live Trade2 comp
/// confirmation so large stale merchant tabs stay polite on GGG Trade2 rate limits.
pub const MAX_MERCHANT_LIVE_COMP_CONFIRMATIONS: usize = 12;

/// Parameters for running a native Merchant Tab Trade2 scan + V3 velocity reprice pass.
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
/// Returns `None` when `indexed_utc` is empty or unparseable (never silently `0.0`).
pub fn compute_age_hours(indexed_utc: &str, now: DateTime<Utc>) -> Option<f64> {
    let trimmed = indexed_utc.trim();
    if trimmed.is_empty() {
        return None;
    }
    let indexed = DateTime::parse_from_rfc3339(trimmed).ok()?;
    let secs = (now - indexed.with_timezone(&Utc)).num_seconds().max(0) as f64;
    Some(((secs / 3600.0) * 10.0).round() / 10.0)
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

/// Compute Pass 3 velocity-decayed cut target in Divines based on listing age, V3 fair/fast
/// prices (anchored to live `q25` floor when available), and the `1c` floor:
/// - `age_hours >= 72.0` -> `(fair_div * 0.65).min(fast_div)`
/// - `age_hours >= 48.0` -> `(fair_div * 0.75).min(fast_div * 1.05)`
/// - `age_hours >= 24.0` -> `(fair_div * 0.85).min(fair_div)`
/// - `age_hours >= 12.0` -> `ask_div * 0.82` (Cycle #21 stale Dutch-auction cut)
/// - Never exceeds `ask_div * 0.85` on stale cuts so stale listings always step down cleanly.
pub fn velocity_decay_target_div(
    age_hours: f64,
    ask_div: f64,
    fair_div: f64,
    fast_div: f64,
    floor_div: f64,
) -> f64 {
    let eff_fast = if fast_div.is_finite() && fast_div > 0.0 {
        fast_div
    } else if fair_div.is_finite() && fair_div > 0.0 {
        fair_div * 0.80
    } else {
        0.0
    };

    if fair_div.is_finite() && fair_div > 0.0 {
        let decayed = if age_hours >= 72.0 {
            (fair_div * 0.65).min(eff_fast)
        } else if age_hours >= 48.0 {
            (fair_div * 0.75).min(eff_fast * 1.05)
        } else if age_hours >= 24.0 {
            (fair_div * 0.85).min(fair_div)
        } else {
            return (ask_div * 0.82).max(floor_div);
        };
        let capped = if decayed < ask_div {
            decayed
        } else {
            ask_div * 0.82
        };
        capped.max(floor_div)
    } else {
        // Never apply blind 20-35% age cuts when price evidence (`fair_div`) is missing.
        ask_div.max(floor_div)
    }
}

/// Apply PoE2 1.0 V3 velocity-driven merchant repricing rules (including Pass 3 listing-age
/// decay at 24h / 48h / 72h and Cycle #21's `age_h < 12.0` HOLD cap) to a single
/// [`TradeMerchantEntry`] + optional V3 [`CraftAdvisorReport`].
pub fn classify_merchant_item(
    entry: &TradeMerchantEntry,
    report: Option<&CraftAdvisorReport>,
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
    report: Option<&CraftAdvisorReport>,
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
    report: Option<&CraftAdvisorReport>,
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
    let age_hours_opt = compute_age_hours(&entry.indexed_utc, now);
    let age_hours = age_hours_opt.unwrap_or(0.0);
    let ask_div = ask_to_div(entry.price_amount, &entry.price_currency, eff_cpd, epd);
    let current_price =
        format_listing_price(entry.price_amount, &entry.price_currency, &entry.price_tag);

    let (
        fair_div,
        fast_anchor_div,
        opt_ev_d,
        craft_net_d,
        top_kind,
        craft_tip,
        is_live,
        has_price_evidence,
    ) = match report {
        Some(rep) => {
            let unavailable = rep.pricing.source == V3PriceSource::Unavailable;
            let fair = if !unavailable && rep.pricing.fair_div.is_finite() && rep.pricing.fair_div > 0.0 {
                rep.pricing.fair_div
            } else {
                0.0
            };
            let base_fast = if rep.pricing.fast_div.is_finite() && rep.pricing.fast_div > 0.0 {
                rep.pricing.fast_div
            } else {
                fair * 0.80
            };
            let live_q25 = rep
                .pricing
                .live_comps
                .as_ref()
                .and_then(|lc| lc.q25_div)
                .filter(|v| v.is_finite() && *v > 0.0);
            let fast_anchor = match live_q25 {
                Some(q25) if base_fast > 0.0 => base_fast.min(q25),
                Some(q25) => q25,
                None => base_fast,
            };
            let kind = map_advisor_move_to_kind(&rep.verdict);
            let is_stop_or_vendor = kind == "STOP" || kind == "VENDOR";
            let opt = rep.verdict.ev_div.max(0.0);
            let net = if is_stop_or_vendor {
                0.0
            } else {
                rep.verdict.net_div.max(0.0)
            };
            let tip = if !is_stop_or_vendor {
                let step = if !rep.verdict.target_mod.trim().is_empty() {
                    format!("{} -> {}", rep.verdict.short_name, rep.verdict.target_mod)
                } else {
                    rep.verdict.short_name.clone()
                };
                format!(
                    "Craft: {step} (+{net:.1}d EV -> {})",
                    format_compact_val(opt, eff_cpd)
                )
            } else {
                String::new()
            };
            let live = matches!(
                rep.pricing.source,
                V3PriceSource::LiveCompsAndMl | V3PriceSource::LiveUnique
            );
            (fair, fast_anchor, opt, net, kind, tip, live, fair > 0.0)
        }
        None => (0.0, 0.0, 0.0, 0.0, "STOP", String::new(), false, false),
    };

    let src_tag = if is_live { "live" } else { "V3" };
    let high_roll_unique =
        poe2_merchant::analyze_unique_rolls(&entry.item_text).filter(|r| r.is_high_roll);

    let craft_net_floor = if min_craft_net_div.is_finite() && min_craft_net_div > 1.5 {
        min_craft_net_div
    } else {
        1.5
    };
    let qualifies_for_craft = opt_ev_d >= ask_div * 1.05
        && craft_net_d >= craft_net_floor
        && top_kind != "STOP"
        && top_kind != "VENDOR"
        && !craft_tip.is_empty();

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
    } else if age_hours_opt.is_none() {
        (
            RepriceAction::Hold,
            current_price.clone(),
            "Unknown listing age — verify manually".to_string(),
        )
    } else if !has_price_evidence {
        // Pricer failed / Unavailable / fair_div <= 0.0: NEVER apply a blind 20-35% age cut!
        (
            RepriceAction::Hold,
            current_price.clone(),
            "No price evidence — verify manually".to_string(),
        )
    } else if age_hours >= 12.0 && fair_div >= ask_div * 1.50 {
        // Severely underpriced stale listing (e.g. 5d ask on a 50d item): NEVER recommend CUT!
        let target_div = (ask_div * 0.35 + fair_div * 0.65)
            .min(fair_div)
            .min(ask_div * 2.5);
        if let Some((np, _)) =
            round_merchant_price(target_div, eff_cpd, PriceDirection::Raise, ask_div)
        {
            (
                RepriceAction::Raise,
                np,
                format!(
                    "CHECK: stale {:.1}h but {src_tag} {} >= 1.5x ask — verify/raise instead of cutting",
                    age_hours,
                    format_compact_val(fair_div, eff_cpd)
                ),
            )
        } else {
            (
                RepriceAction::Hold,
                current_price.clone(),
                format!(
                    "CHECK: stale {:.1}h but {src_tag} {} >= 1.5x ask — verify manually",
                    age_hours,
                    format_compact_val(fair_div, eff_cpd)
                ),
            )
        }
    } else if qualifies_for_craft {
        // Prioritize profitable craft-and-relist BEFORE stale-age CUT branches so unfinished
        // items with strong +EV crafts are pulled to craft instead of dumped below craft value.
        (RepriceAction::Craft, current_price.clone(), craft_tip)
    } else if age_hours >= 24.0 {
        // Pass 3: Listing-Age Velocity Decay toward `fast_div` / live `q25` floor (24h / 48h / 72h).
        let target_div =
            velocity_decay_target_div(age_hours, ask_div, fair_div, fast_anchor_div, floor_div);
        if let Some((np, _)) =
            round_merchant_price(target_div, eff_cpd, PriceDirection::Cut, ask_div)
        {
            let decay_pct = if age_hours >= 72.0 {
                "72h+ decay"
            } else if age_hours >= 48.0 {
                "48h+ decay"
            } else {
                "24h+ decay"
            };
            let why = format!(
                "Stale {:.1}h ({decay_pct}; {src_tag} {}, fast {})",
                age_hours,
                format_compact_val(fair_div, eff_cpd),
                format_compact_val(fast_anchor_div, eff_cpd),
            );
            (RepriceAction::Cut, np, why)
        } else {
            (
                RepriceAction::Hold,
                current_price.clone(),
                format!("Stale {:.1}h at 1c floor", age_hours),
            )
        }
    } else if age_hours >= 4.0 && ask_div > fair_div * 1.15 {
        // Overpriced vs V3 fair & sitting >= 4h -> CUT (~15-20% toward fair_div, floor 1c)
        let target_div = (ask_div * 0.82)
            .max(fair_div)
            .min(ask_div * 0.85)
            .max(floor_div);
        if let Some((np, _)) =
            round_merchant_price(target_div, eff_cpd, PriceDirection::Cut, ask_div)
        {
            (
                RepriceAction::Cut,
                np,
                format!(
                    "Overpriced vs {src_tag} {} ({:.1}h)",
                    format_compact_val(fair_div, eff_cpd),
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
        // Cycle #21 rule: once age >= 12h (and fair_div < ask_div * 1.50), apply Dutch-auction cut
        // ~15-20% so listings don't stagnate under mild model optimism.
        let target_div = (ask_div * 0.82).max(floor_div);
        if let Some((np, _)) =
            round_merchant_price(target_div, eff_cpd, PriceDirection::Cut, ask_div)
        {
            let why = if fair_div > ask_div {
                format!(
                    "Stale {:.1}h — cut despite {src_tag} {}",
                    age_hours,
                    format_compact_val(fair_div, eff_cpd)
                )
            } else {
                format!(
                    "Stale {:.1}h ({src_tag} {})",
                    age_hours,
                    format_compact_val(fair_div, eff_cpd)
                )
            };
            (RepriceAction::Cut, np, why)
        } else {
            (
                RepriceAction::Hold,
                current_price.clone(),
                format!("Stale {:.1}h at 1c floor", age_hours),
            )
        }
    } else if age_hours < 12.0 && fair_div >= ask_div * 1.50 && ask_div >= 0.5 {
        // Fresh listing severely underpriced vs V3 -> RAISE
        let target_div = (ask_div * 0.35 + fair_div * 0.65)
            .min(fair_div)
            .min(ask_div * 2.5);
        if let Some((np, _)) =
            round_merchant_price(target_div, eff_cpd, PriceDirection::Raise, ask_div)
        {
            (
                RepriceAction::Raise,
                np,
                format!(
                    "Underpriced vs {src_tag} {} ({:.1}h)",
                    format_compact_val(fair_div, eff_cpd),
                    age_hours
                ),
            )
        } else {
            (
                RepriceAction::Hold,
                current_price.clone(),
                format!(
                    "Underpriced vs {src_tag} {} ({:.1}h)",
                    format_compact_val(fair_div, eff_cpd),
                    age_hours
                ),
            )
        }
    } else {
        let why = if age_hours < 4.0 {
            format!(
                "Fresh {:.1}h ({src_tag} {})",
                age_hours,
                format_compact_val(fair_div, eff_cpd)
            )
        } else {
            format!(
                "Fair vs {src_tag} {} ({:.1}h)",
                format_compact_val(fair_div, eff_cpd),
                age_hours
            )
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

/// Select up to `cap` merchant listing group indices for Pass 2 live Trade2 comp confirmation.
///
/// Each tuple in `candidates` is `(group_idx, ml_div, max_ask_div, max_age_hours)`.
/// Only groups qualifying under `ml_div >= 2.0 || max_age_hours >= 24.0` are eligible, prioritized
/// by `ml_div.max(max_ask_div)` descending (highest-value listings confirmed first, with
/// deterministic tie-breaking on `max_age_hours` descending then `group_idx` ascending).
pub(crate) fn select_merchant_live_comp_group_indices(
    candidates: &[(usize, f64, f64, f64)],
    allow_live_comps: bool,
    cap: usize,
) -> HashSet<usize> {
    if !allow_live_comps || cap == 0 {
        return HashSet::new();
    }
    let mut eligible: Vec<(usize, f64, f64)> = candidates
        .iter()
        .filter_map(|&(g_idx, ml_div, max_ask_div, max_age_hours)| {
            let clean_ml = if ml_div.is_finite() { ml_div.max(0.0) } else { 0.0 };
            let clean_ask = if max_ask_div.is_finite() {
                max_ask_div.max(0.0)
            } else {
                0.0
            };
            let clean_age = if max_age_hours.is_finite() {
                max_age_hours.max(0.0)
            } else {
                0.0
            };
            if clean_ml >= 2.0 || clean_age >= 24.0 {
                Some((g_idx, clean_ml.max(clean_ask), clean_age))
            } else {
                None
            }
        })
        .collect();
    eligible.sort_by(|a, b| {
        b.1.total_cmp(&a.1)
            .then_with(|| b.2.total_cmp(&a.2))
            .then_with(|| a.0.cmp(&b.0))
    });
    eligible.truncate(cap);
    eligible.into_iter().map(|(g_idx, _, _)| g_idx).collect()
}

/// Evaluate all fetched [`TradeMerchantEntry`] items with the 3-pass V3 Velocity-Driven Repricer:
/// - **Pass 1 (`0` Trade2 calls):** Score all unique listed items once via a pre-loaded
///   `Arc<LocalFactorModel>` + `Arc<ModelOverridesFile>` (`predict_item_local_scalar`, including
///   exact `Q20 + Greater Iron Runes` unfinished defence projection).
/// - **Pass 2 (Capped Selective Live Trade2 Comps):** Among items where `ml_div >= 2.0` OR
///   `age_hours >= 24.0` (and `allow_live_comps == true`), confirm the top
///   [`MAX_MERCHANT_LIVE_COMP_CONFIRMATIONS`] (`12`) highest-value groups (sorted by
///   `ml_div.max(ask_div)` descending) via `advise_item_v3` with `allow_live_comps: true`; all
///   other items run offline directly against the pre-loaded local model + disk-cached comps.
/// - **Pass 3 (Listing-Age Price Decay):** Apply 24h / 48h / 72h velocity decay toward `fast_div` /
///   live `q25` floor + clean PoE2 price rounding (`1c` floor) + auto-detected `12`/`24` quad grids.
#[allow(clippy::too_many_arguments)]
pub fn evaluate_merchant_entries_v3(
    entries: Vec<TradeMerchantEntry>,
    league: &str,
    league_dir: &Path,
    grid_override: &HashMap<String, u32>,
    pdb: &Poe2Db,
    prices: &SolverPrices,
    now: DateTime<Utc>,
    min_craft_net_div: f64,
    rate_history: Option<&RateHistory>,
    allow_live_comps: bool,
    poesessid: Option<&str>,
) -> RepriceSheet {
    let cpd = prices.effective_cpd();
    let epd = prices.effective_epd();
    let total_entries = entries.len();

    struct ListingGroup<'a> {
        text: &'a str,
        max_age_hours: f64,
        max_ask_div: f64,
        indices: Vec<usize>,
    }

    let mut groups: Vec<ListingGroup<'_>> = Vec::new();
    let mut text_to_group: HashMap<&str, usize> = HashMap::new();
    for (idx, entry) in entries.iter().enumerate() {
        let age_h = compute_age_hours(&entry.indexed_utc, now).unwrap_or(0.0);
        let ask_d = ask_to_div(entry.price_amount, &entry.price_currency, cpd, epd);
        if let Some(&g_idx) = text_to_group.get(entry.item_text.as_str()) {
            groups[g_idx].max_age_hours = groups[g_idx].max_age_hours.max(age_h);
            groups[g_idx].max_ask_div = groups[g_idx].max_ask_div.max(ask_d);
            groups[g_idx].indices.push(idx);
        } else {
            let g_idx = groups.len();
            text_to_group.insert(entry.item_text.as_str(), g_idx);
            groups.push(ListingGroup {
                text: entry.item_text.as_str(),
                max_age_hours: age_h,
                max_ask_div: ask_d,
                indices: vec![idx],
            });
        }
    }

    let mut reports_by_idx: Vec<Option<CraftAdvisorReport>> = vec![None; total_entries];
    if !groups.is_empty() {
        let total_unique = groups.len();
        if total_unique >= 4 {
            eprintln!(
                "[merchant] V3 Pass 1 pricing {total_entries} listings ({total_unique} unique) via native local ML model..."
            );
        }

        // Load LocalFactorModel + ModelOverridesFile ONCE for the entire sheet (zero per-item
        // double-projection or cache mutex/metadata thrash).
        let local_model = load_local_factor_model_cached_arc(league_dir, league);
        let model_overrides = load_model_overrides_cached_arc(league_dir);

        // Pass 1: Native LocalFactorModel prior (`0` Trade2 calls, `<5ms` across all unique items,
        // preserving exact `Q20 + Greater Iron Runes` projection via `predict_item_local_scalar`).
        let unique_texts: Vec<&str> = groups.iter().map(|g| g.text).collect();
        let group_ml_divs: Vec<f64> = price_outcome_texts_with_loaded_model(
            &unique_texts,
            &local_model,
            &model_overrides,
            epd,
            pdb,
        )
        .into_iter()
        .map(|opt| opt.unwrap_or(0.0))
        .collect();

        // Pass 2: Capped selective live Trade2 comp confirmation (top `MAX_MERCHANT_LIVE_COMP_CONFIRMATIONS`
        // prioritized by `ml_div.max(ask_div)` descending among `ml_div >= 2.0 || age_hours >= 24.0`).
        let live_candidates: Vec<(usize, f64, f64, f64)> = groups
            .iter()
            .enumerate()
            .filter(|(_, g)| !g.text.trim().is_empty())
            .map(|(g_idx, g)| (g_idx, group_ml_divs[g_idx], g.max_ask_div, g.max_age_hours))
            .collect();
        let live_group_indices = select_merchant_live_comp_group_indices(
            &live_candidates,
            allow_live_comps,
            MAX_MERCHANT_LIVE_COMP_CONFIRMATIONS,
        );
        let live_targets = live_group_indices.len();
        if live_targets > 0 {
            eprintln!(
                "[merchant] V3 Pass 2 fetching live Trade2 comps for {live_targets}/{total_unique} top high-value or stale (>=24h) listings (cap {MAX_MERCHANT_LIVE_COMP_CONFIRMATIONS})..."
            );
        }

        for (g_idx, group) in groups.iter().enumerate() {
            if group.text.trim().is_empty() {
                continue;
            }
            let want_live = live_group_indices.contains(&g_idx);
            let req = CraftAdvisorRequest {
                item_text: group.text,
                league,
                league_dir,
                pdb,
                prices,
                allow_live_comps: want_live,
                no_cache: false,
                min_craft_net_div,
                min_confidence: poe2_merchant::DEFAULT_MIN_CONFIDENCE,
                allow_auto_resolve_queue: want_live,
                poesessid,
                bin_override: None,
            };
            let advised = if want_live {
                advise_item_v3(&req)
            } else {
                advise_item_v3_offline_with_model(&req, &local_model, &model_overrides)
            };
            if let Ok(report) = advised {
                for &orig_idx in &group.indices {
                    reports_by_idx[orig_idx] = Some(report.clone());
                }
            }
            let done = g_idx + 1;
            if total_unique >= 8 && (done.is_multiple_of(25) || done == total_unique) {
                eprintln!("[merchant] V3 evaluated {done}/{total_unique} unique listings...");
            }
        }
    }

    // Pass 3: Listing-Age Velocity Decay + classification
    let items: Vec<RepriceItem> = entries
        .iter()
        .enumerate()
        .map(|(idx, entry)| {
            classify_merchant_item_with_rates(
                entry,
                reports_by_idx[idx].as_ref(),
                now,
                cpd,
                epd,
                min_craft_net_div,
                rate_history,
            )
        })
        .collect();

    let tabs = rebuild_reprice_tabs(&items, grid_override);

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

/// Returns `true` when a [`RepriceItem`] could not be priced (`Unavailable` / HTTP 429 / missing
/// local evidence) and fell back to the safe unpriced HOLD sentinel.
pub(crate) fn is_unpriced_reprice_item(item: &RepriceItem) -> bool {
    let low = item.reason.to_ascii_lowercase();
    low.contains("no price evidence")
        || low.contains("unavailable")
        || low.contains("rate-limited")
}

/// Rebuild per-tab counts and auto-detected 12×12 vs 24×24 quad dimensions from `items`.
pub(crate) fn rebuild_reprice_tabs(
    items: &[RepriceItem],
    grid_override: &HashMap<String, u32>,
) -> HashMap<String, RepriceTabMeta> {
    let mut tabs: HashMap<String, RepriceTabMeta> = HashMap::new();
    let mut max_extents: HashMap<String, u32> = HashMap::new();
    for it in items {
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

    tabs
}

/// Mass-degradation guard for Merchant Reprice scans: if an existing `reprice_sheet.json` had
/// priced items AND the new run fails to price `> 50%` of items (`Unavailable` / HTTP 429 /
/// `"No price evidence"`), preserve each failed item's prior priced verdict (when its ask price
/// hasn't changed), rebuild tab counts, and log a clear `tracing::warn!`.
///
/// Returns `(preserved_count, should_skip_disk_overwrite)`.
pub(crate) fn reconcile_degraded_reprice_sheet(
    new_sheet: &mut RepriceSheet,
    prev_sheet: Option<&RepriceSheet>,
    grid_override: &HashMap<String, u32>,
) -> (usize, bool) {
    let Some(prev) = prev_sheet else {
        return (0, false);
    };
    if prev.items.is_empty() || new_sheet.items.is_empty() {
        return (0, false);
    }

    let prev_priced: HashMap<&str, &RepriceItem> = prev
        .items
        .iter()
        .filter(|it| !is_unpriced_reprice_item(it))
        .map(|it| (it.id.as_str(), it))
        .collect();
    if prev_priced.is_empty() {
        return (0, false);
    }

    let total_new = new_sheet.items.len();
    let failed_new = new_sheet
        .items
        .iter()
        .filter(|it| is_unpriced_reprice_item(it))
        .count();
    let overlapping_prev = new_sheet
        .items
        .iter()
        .filter(|it| prev_priced.contains_key(it.id.as_str()))
        .count();
    let regressed = new_sheet
        .items
        .iter()
        .filter(|it| is_unpriced_reprice_item(it) && prev_priced.contains_key(it.id.as_str()))
        .count();

    let mass_degraded =
        failed_new * 2 > total_new || (overlapping_prev > 0 && regressed * 2 > overlapping_prev);
    if !mass_degraded {
        return (0, false);
    }

    let mut preserved = 0usize;
    for item in &mut new_sheet.items {
        if !is_unpriced_reprice_item(item) {
            continue;
        }
        let Some(&prev_item) = prev_priced.get(item.id.as_str()) else {
            continue;
        };
        if prev_item.current_price != item.current_price {
            continue;
        }
        item.action = prev_item.action.clone();
        item.new_price = prev_item.new_price.clone();
        item.reason = prev_item.reason.clone();
        if item.inflation_bleed_pct.is_none() {
            item.inflation_bleed_pct = prev_item.inflation_bleed_pct;
        }
        preserved += 1;
    }

    if preserved > 0 {
        new_sheet.tabs = rebuild_reprice_tabs(&new_sheet.items, grid_override);
        tracing::warn!(
            preserved,
            failed_new,
            total_new,
            "merchant reprice scan mass-degraded (>50% Unavailable/429); preserved previous priced verdicts instead of wiping sheet"
        );
        eprintln!(
            "[merchant] WARNING: {failed_new}/{total_new} listings lacked price evidence (Unavailable/429); preserved {preserved} prior priced verdicts instead of wiping reprice_sheet.json"
        );
        (preserved, false)
    } else {
        tracing::warn!(
            failed_new,
            total_new,
            prev_priced_count = prev_priced.len(),
            "merchant reprice scan mass-degraded (>50% Unavailable/429) with 0 preservable listings; refusing to overwrite existing priced reprice_sheet.json"
        );
        eprintln!(
            "[merchant] WARNING: {failed_new}/{total_new} listings lacked price evidence (Unavailable/429); keeping existing reprice_sheet.json on disk untouched"
        );
        (0, true)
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
/// 3. Evaluates all listings via the 3-pass V3 Velocity-Driven Repricer (`fetch_poe2price_batch`
///    + selective live Trade2 comps via `advise_item_v3` + 24h/48h/72h age decay).
/// 4. Auto-detects 12×12 vs 24×24 quad grids, preserves `reprice_done.json`, and atomically writes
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
    let mut cfg = load_craft_stash_config_checked(&cfg_path)?;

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

    let league_dir = league_state_dir(&opts.state_dir, &opts.league);
    let item_cache_path = league_dir.join("merchant_item_cache.json");
    let mut item_cache =
        load_merchant_item_cache(&item_cache_path, opts.from_cache_only, opts.force_rescan);

    let poesessid: Option<String> = trade.and_then(TradeClient::current_session_cookie);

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
        match serde_json::to_vec(&cache_file) {
            Ok(bytes) => {
                if let Err(e) = atomic_write_bytes(&item_cache_path, &bytes) {
                    tracing::warn!(
                        path = %item_cache_path.display(),
                        error = %e,
                        "failed to persist merchant_item_cache.json"
                    );
                }
            }
            Err(e) => {
                tracing::warn!(
                    path = %item_cache_path.display(),
                    error = %e,
                    "failed to serialize merchant_item_cache.json"
                );
            }
        }
        fetched
    };

    if entries.is_empty() {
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

    let poe2db_path = resolve_solver_artifact(
        &opts.state_dir,
        &opts.data_dir,
        &opts.league,
        "poe2db_1_0.json",
    );
    let pdb = load_poe2db_checked(poe2db_path.as_deref())?;

    let ninja = NinjaClient::new(opts.state_dir.join("ninja"));
    let book = ninja.load_cached_book(&opts.league);
    let solver_prices = solver_prices_from_book(&book);

    let now = Utc::now();
    let rh_path = rate_history_path(&opts.state_dir, &opts.league);
    let rate_history = RateHistory::record_hourly_on_disk(
        &rh_path,
        now,
        solver_prices.cpd,
        solver_prices.ex_per_div,
    )
    .unwrap_or_else(|_| RateHistory::load(&rh_path));

    let mut sheet = evaluate_merchant_entries_v3(
        entries,
        &opts.league,
        &league_dir,
        &cfg.grid_override,
        &pdb,
        &solver_prices,
        now,
        opts.min_craft_net_div,
        Some(&rate_history),
        !opts.from_cache_only,
        poesessid.as_deref(),
    );
    sheet.account = Some(cfg.account.clone());

    let sheet_path = reprice_sheet_path(&opts.state_dir, &opts.league);
    let prev_sheet = RepriceSheet::load(&sheet_path).ok();
    let (_, skip_overwrite) =
        reconcile_degraded_reprice_sheet(&mut sheet, prev_sheet.as_ref(), &cfg.grid_override);

    if !skip_overwrite {
        sheet
            .save_atomic(&sheet_path)
            .with_context(|| format!("failed to save {}", sheet_path.display()))?;
    }

    // Preserve existing reprice_done.json sidecar state and merge it into the returned sheet.
    let done_path = reprice_done_path(&opts.state_dir, &opts.league);
    let done = load_done_state_checked(&done_path)?;
    sheet.merge_done_state(&done);

    Ok(sheet)
}

pub fn load_reprice_sheet(state_dir: &Path, league: &str) -> Option<RepriceSheet> {
    let mut sheet = RepriceSheet::load_for_league(state_dir, league)?;
    let done_path = reprice_done_path(state_dir, league);
    match DoneState::load(&done_path) {
        Ok(done) => sheet.merge_done_state(&done),
        Err(err) => {
            tracing::warn!(
                path = %done_path.display(),
                error = %err,
                "corrupt reprice_done.json; returning sheet without done overlay"
            );
        }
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
    use poe2_merchant::{
        AdvisorMove, CraftStashConfig, LiveCompsResult, PriceReliability, V3PriceVerdict,
    };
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

        assert_eq!(
            actionable_tab_names(&sheet),
            vec!["Boots".to_string(), "2+d".to_string()]
        );

        let screen = PixelBox::new(0, 0, 2560, 1440);
        let (scene, panel) =
            build_reprice_scene(&sheet, "Boots", 1, 2, screen, &HudTheme::default());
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

    fn make_advisor_report(
        fair_div: f64,
        fast_div: f64,
        move_id: &str,
        badge: &str,
        short_name: &str,
        ev_div: f64,
        source: V3PriceSource,
    ) -> CraftAdvisorReport {
        let net_div = if move_id == "stop" || move_id == "vendor" {
            0.0
        } else {
            ev_div - fair_div
        };
        let verdict = AdvisorMove {
            move_id: move_id.into(),
            short_name: short_name.into(),
            action_label: short_name.into(),
            badge: badge.into(),
            target_slot: String::new(),
            target_mod: String::new(),
            cost_div: 0.3,
            ev_div,
            net_div,
            hit_prob: 0.8,
            expected_downside_div: 0.0,
            transparent_summary: format!("{short_name} (EV {ev_div:.2}d)"),
            outcomes: Vec::new(),
            plan_steps: Vec::new(),
            top_mod_odds: Vec::new(),
            ..Default::default()
        };
        CraftAdvisorReport {
            item_name: "Ghoul Road".into(),
            base_type: "Sekhema Sandals".into(),
            slot_key: "Boots (INT)".into(),
            rarity: "Rare".into(),
            ilvl: 82,
            quality: 20,
            sockets: 2,
            prefixes: 2,
            suffixes: 2,
            max_prefixes: 3,
            max_suffixes: 3,
            is_crafted: false,
            is_fractured: false,
            is_desecrated: false,
            is_corrupted: false,
            observed_es: 210,
            projected_es: 210,
            pricing: V3PriceVerdict {
                fair_div,
                fast_div,
                as_is_ml_div: fair_div,
                projected_ml_div: None,
                ml_estimate: None,
                live_comps: None,
                source,
                reliability: PriceReliability::Moderate,
                projected_es: Some(210),
                observed_es: Some(210),
                unfinished_finish_note: None,
                elapsed_ms: 4,
                ..Default::default()
            },
            verdict: verdict.clone(),
            alternatives: vec![verdict],
            warnings: Vec::new(),
            elapsed_ms: 8,
            depth: 2,
            search_depth_reached: 2,
            policy_states_explored: 1,
            confidence_score: 75,
            confidence_gated: false,
            confidence_error: None,
            auto_resolve_queued: false,
        }
    }

    #[test]
    fn reprice_rules_age_12h_never_stays_stuck_in_underpriced_hold() {
        let now = DateTime::parse_from_rfc3339("2026-12-18T18:00:00Z")
            .unwrap()
            .with_timezone(&Utc);
        // 13h old, listed at 5d while V3 thinks it's mildly worth 6.5d (< 1.5x ask -> Cycle #21 cut)
        let entry = make_merchant_entry("stale-under", "Boots", 0, 0, 5.0, "divine", "2026-12-18T05:00:00Z");
        let rep = make_advisor_report(6.5, 5.5, "stop", "STOP", "Sell As-Is", 6.5, V3PriceSource::LiveCompsAndMl);
        let item = classify_merchant_item(&entry, Some(&rep), now, 25.0, 200.0);

        assert_eq!(item.parsed_action(), RepriceAction::Cut);
        assert_eq!(item.current_price, "5d");
        assert_eq!(item.new_price, "4d");
        assert!((item.age_hours - 13.0).abs() < 0.11);
        assert!(item.reason.contains("Stale 13.0h"));
    }

    #[test]
    fn velocity_decay_applies_24h_48h_72h_tiers_toward_fast_and_live_q25_floor() {
        let now = DateTime::parse_from_rfc3339("2026-12-25T18:00:00Z")
            .unwrap()
            .with_timezone(&Utc);
        let mut rep = make_advisor_report(
            10.0,
            8.0,
            "stop",
            "STOP",
            "Sell As-Is",
            10.0,
            V3PriceSource::LiveCompsAndMl,
        );
        rep.pricing.live_comps = Some(LiveCompsResult {
            comp_count: 8,
            floor_div: Some(6.0),
            q25_div: Some(6.8),
            median_div: Some(9.5),
            q75_div: Some(11.0),
            reliability: PriceReliability::High,
            ..Default::default()
        });

        // 24h stale -> target = (10 * 0.85).min(10) = 8.5d -> rounds to 9d (strictly < 10d)
        let e24 = make_merchant_entry("age24", "Boots", 0, 0, 10.0, "divine", "2026-12-24T18:00:00Z");
        let i24 = classify_merchant_item(&e24, Some(&rep), now, 25.0, 200.0);
        assert_eq!(i24.parsed_action(), RepriceAction::Cut);
        assert_eq!(i24.new_price, "9d");
        assert!(i24.reason.contains("24h+ decay"));

        // 48h stale -> fast_anchor = min(8.0, q25=6.8) = 6.8; target = min(10*0.75=7.5, 6.8*1.05=7.14) = 7.14d -> 7d
        let e48 = make_merchant_entry("age48", "Boots", 0, 0, 10.0, "divine", "2026-12-23T18:00:00Z");
        let i48 = classify_merchant_item(&e48, Some(&rep), now, 25.0, 200.0);
        assert_eq!(i48.parsed_action(), RepriceAction::Cut);
        assert_eq!(i48.new_price, "7d");
        assert!(i48.reason.contains("48h+ decay"));

        // 72h stale -> target = min(10*0.65=6.5, 6.8) = 6.5d -> rounds cleanly to 7d (or 6d with lower fast_div)
        let e72 = make_merchant_entry("age72", "Boots", 0, 0, 10.0, "divine", "2026-12-22T18:00:00Z");
        let mut rep72 = rep.clone();
        rep72.pricing.live_comps.as_mut().unwrap().q25_div = Some(6.0);
        let i72 = classify_merchant_item(&e72, Some(&rep72), now, 25.0, 200.0);
        assert_eq!(i72.parsed_action(), RepriceAction::Cut);
        assert_eq!(i72.new_price, "6d");
        assert!(i72.reason.contains("72h+ decay"));
    }

    #[test]
    fn reprice_rules_cut_raise_craft_hold_transitions_and_1c_floor() {
        let now = DateTime::parse_from_rfc3339("2026-12-18T18:00:00Z")
            .unwrap()
            .with_timezone(&Utc);

        // 1) CUT: age >= 4h and ask > fair * 1.15
        let e_cut = make_merchant_entry("cut1", "Boots", 0, 0, 12.0, "divine", "2026-12-18T12:00:00Z");
        let r_cut = make_advisor_report(8.0, 6.5, "stop", "STOP", "Sell As-Is", 8.0, V3PriceSource::LiveCompsAndMl);
        let i_cut = classify_merchant_item(&e_cut, Some(&r_cut), now, 25.0, 200.0);
        assert_eq!(i_cut.parsed_action(), RepriceAction::Cut);
        assert_eq!(i_cut.current_price, "12d");
        assert_eq!(i_cut.new_price, "10d");

        // 2) RAISE: age < 12h, fair >= ask * 1.50, ask >= 0.5d
        let e_raise = make_merchant_entry("raise1", "2+d", 2, 0, 2.0, "divine", "2026-12-18T15:00:00Z");
        let r_raise = make_advisor_report(4.0, 3.2, "stop", "STOP", "Sell As-Is", 4.0, V3PriceSource::LiveCompsAndMl);
        let i_raise = classify_merchant_item(&e_raise, Some(&r_raise), now, 25.0, 200.0);
        assert_eq!(i_raise.parsed_action(), RepriceAction::Raise);
        assert_eq!(i_raise.current_price, "2d");
        assert_eq!(i_raise.new_price, "3d");
        assert!(i_raise.reason.contains("Underpriced vs live"));

        // 3) CRAFT: opt_ev_d >= ask * 1.05 and net >= 1.5d and move != STOP
        let e_craft = make_merchant_entry("craft1", "2+d", 4, 0, 4.0, "divine", "2026-12-18T16:30:00Z");
        let r_craft = make_advisor_report(
            4.2,
            3.5,
            "essence_horror",
            "HORROR",
            "Essence of Horror",
            7.0,
            V3PriceSource::LiveCompsAndMl,
        );
        let i_craft = classify_merchant_item(&e_craft, Some(&r_craft), now, 25.0, 200.0);
        assert_eq!(i_craft.parsed_action(), RepriceAction::Craft);
        assert_eq!(i_craft.new_price, "4d");
        assert!(i_craft.reason.contains("Essence of Horror"));

        // 4) HOLD: fresh & fairly priced
        let e_hold = make_merchant_entry("hold1", "Boots", 6, 0, 5.0, "divine", "2026-12-18T17:00:00Z");
        let r_hold = make_advisor_report(4.8, 4.0, "stop", "STOP", "Sell As-Is", 4.8, V3PriceSource::MlPrior);
        let i_hold = classify_merchant_item(&e_hold, Some(&r_hold), now, 25.0, 200.0);
        assert_eq!(i_hold.parsed_action(), RepriceAction::Hold);
        assert_eq!(i_hold.new_price, "5d");

        // 5) 1c floor: never cuts below 1c even when 24h stale
        let e_floor = make_merchant_entry("floor1", "Dump", 8, 0, 1.0, "chaos", "2026-12-17T18:00:00Z");
        let r_floor = make_advisor_report(0.01, 0.01, "vendor", "VENDOR", "Vendor for Gold", 0.01, V3PriceSource::Vendor);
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

        let cfg = CraftStashConfig {
            account: "TestExile#1234".into(),
            ..Default::default()
        };
        cfg.save_atomic(&craft_stash_config_path(&dir, league))
            .unwrap();

        let done = DoneState {
            done_ids: vec!["m-quad".into()],
        };
        done.save_atomic(&reprice_done_path(&dir, league)).unwrap();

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

        assert_eq!(sheet.items.len(), 2);
        assert!(sheet.items.iter().all(|i| i.id != "m-wisdom"));
        // With empty offline data and no price evidence, stale listings MUST HOLD (never blind CUT).
        assert!(
            sheet
                .items
                .iter()
                .all(|i| i.is_hold() && i.reason.contains("No price evidence")),
            "offline unpriced items must HOLD without price evidence: {:?}",
            sheet.items
        );
        assert_eq!(sheet.grid_dim_for_tab("Boots"), 12);
        assert_eq!(sheet.grid_dim_for_tab("QuadDump"), 24);
        assert!(sheet.done_set().contains("m-quad"));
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
        let e_high = make_merchant_entry("agony-16d", "2+d", 0, 0, 16.0, "divine", "2026-12-18T16:00:00Z");
        let r_low_ev = make_advisor_report(
            4.0,
            3.2,
            "essence_hysteria",
            "ESSENCE",
            "Essence of Hysteria",
            6.64,
            V3PriceSource::LiveCompsAndMl,
        );
        let item_high = classify_merchant_item(&e_high, Some(&r_low_ev), now, 25.0, 200.0);
        assert_ne!(
            item_high.parsed_action(),
            RepriceAction::Craft,
            "must never recommend Craft when opt_ev_d (6.64d) < ask_div * 1.05 (16.8d)"
        );

        let e_good = make_merchant_entry("good-5d", "2+d", 2, 0, 5.0, "divine", "2026-12-18T16:00:00Z");
        let r_good_ev = make_advisor_report(
            4.5,
            3.8,
            "forgemark_1x",
            "HIDE",
            "Incurable Hide",
            7.0,
            V3PriceSource::LiveCompsAndMl,
        );
        let item_good = classify_merchant_item(&e_good, Some(&r_good_ev), now, 25.0, 200.0);
        assert_eq!(item_good.parsed_action(), RepriceAction::Craft);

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

        assert_eq!(load_merchant_item_cache(&cache_path, true, false).len(), 1);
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
        assert!(hist.record_hourly(t0, 20.0, 200.0));
        assert!(!hist.record_hourly(t0 + chrono::Duration::minutes(15), 20.0, 200.0));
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

        let div_entry =
            make_merchant_entry("d1", "Boots", 0, 0, 5.0, "divine", "2026-12-20T10:30:00Z");
        let div_item =
            classify_merchant_item_with_rates(&div_entry, None, t1, 25.0, 250.0, 0.0, Some(&hist));
        assert_eq!(div_item.inflation_bleed_pct, None);
        assert!(!div_item.has_inflation_alert());

        let mild_item =
            classify_merchant_item_with_rates(&chaos_entry, None, t1, 21.05, 210.0, 0.0, Some(&hist));
        assert!(mild_item.inflation_bleed_pct.unwrap_or(0.0) < 8.0);
        assert!(!mild_item.has_inflation_alert());
        assert_eq!(mild_item.inflation_badge_label(), None);
        assert!(!mild_item.reason.contains("INFLATION"));
    }

    #[test]
    fn high_roll_unique_never_emits_cut_in_merchant_reprice() {
        let now = DateTime::parse_from_rfc3339("2026-12-25T20:00:00Z")
            .unwrap()
            .with_timezone(&Utc);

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

        let rep = make_advisor_report(1.0, 0.8, "stop", "STOP", "Sell As-Is", 1.0, V3PriceSource::MlPrior);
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

    #[test]
    fn no_price_evidence_never_applies_stale_age_cut() {
        let now = DateTime::parse_from_rfc3339("2026-12-26T18:00:00Z")
            .unwrap()
            .with_timezone(&Utc);
        let rep_unavail = make_advisor_report(
            0.0,
            0.0,
            "stop",
            "CHECK",
            "Check Manually",
            0.0,
            V3PriceSource::Unavailable,
        );
        let rep_zero = make_advisor_report(
            0.0,
            0.0,
            "stop",
            "STOP",
            "Sell As-Is",
            0.0,
            V3PriceSource::MlPrior,
        );

        for (id, indexed) in [
            ("stale-13h", "2026-12-26T05:00:00Z"),
            ("stale-24h", "2026-12-25T18:00:00Z"),
            ("stale-48h", "2026-12-24T18:00:00Z"),
            ("stale-96h", "2026-12-22T18:00:00Z"),
        ] {
            let entry = make_merchant_entry(id, "Boots", 0, 0, 10.0, "divine", indexed);
            for rep in [None, Some(&rep_unavail), Some(&rep_zero)] {
                let item = classify_merchant_item(&entry, rep, now, 25.0, 200.0);
                assert_eq!(
                    item.parsed_action(),
                    RepriceAction::Hold,
                    "{id} with no price evidence MUST HOLD, never CUT: {:?}",
                    item
                );
                assert_eq!(item.new_price, "10d");
                assert_eq!(item.reason, "No price evidence — verify manually");
            }
        }

        // Direct velocity_decay_target_div guard: never slash 20-35% when fair_div <= 0.0
        assert!((velocity_decay_target_div(96.0, 10.0, 0.0, 0.0, 0.04) - 10.0).abs() < 1e-9);
    }

    #[test]
    fn stale_severely_underpriced_listing_never_recommends_cut() {
        let now = DateTime::parse_from_rfc3339("2026-12-26T18:00:00Z")
            .unwrap()
            .with_timezone(&Utc);
        let rep_50d = make_advisor_report(
            50.0,
            40.0,
            "stop",
            "STOP",
            "Sell As-Is",
            50.0,
            V3PriceSource::LiveCompsAndMl,
        );

        // 5d ask on a 50d item across 13h, 36h, and 96h stale listings MUST NEVER CUT!
        for indexed in [
            "2026-12-26T05:00:00Z",
            "2026-12-25T06:00:00Z",
            "2026-12-22T18:00:00Z",
        ] {
            let entry = make_merchant_entry("under-50d", "Boots", 0, 0, 5.0, "divine", indexed);
            let item = classify_merchant_item(&entry, Some(&rep_50d), now, 25.0, 200.0);
            assert_ne!(
                item.parsed_action(),
                RepriceAction::Cut,
                "5d ask on 50d item at {indexed} MUST NOT recommend CUT: {:?}",
                item
            );
            assert_eq!(item.parsed_action(), RepriceAction::Raise);
            assert!(
                item.reason.contains("CHECK") && item.reason.contains("1.5x ask"),
                "expected CHECK/raise reason, got: {}",
                item.reason
            );
            assert_ne!(item.new_price, "4d");
        }
    }

    #[test]
    fn unparseable_or_empty_timestamp_returns_none_and_holds() {
        let now = DateTime::parse_from_rfc3339("2026-12-26T18:00:00Z")
            .unwrap()
            .with_timezone(&Utc);
        assert_eq!(compute_age_hours("", now), None);
        assert_eq!(compute_age_hours("   ", now), None);
        assert_eq!(compute_age_hours("not-a-timestamp", now), None);
        assert_eq!(compute_age_hours("2026-99-99T00:00:00Z", now), None);
        assert_eq!(compute_age_hours("2026-12-26T16:30:00Z", now), Some(1.5));

        // Even with a huge fair_div (would normally trigger fresh <12h RAISE if age defaulted to 0h!),
        // an unparseable timestamp MUST return HOLD.
        let entry = make_merchant_entry("bad-ts", "Boots", 0, 0, 2.0, "divine", "corrupt-date");
        let rep = make_advisor_report(
            10.0,
            8.0,
            "stop",
            "STOP",
            "Sell As-Is",
            10.0,
            V3PriceSource::LiveCompsAndMl,
        );
        let item = classify_merchant_item(&entry, Some(&rep), now, 25.0, 200.0);
        assert_eq!(item.parsed_action(), RepriceAction::Hold);
        assert_eq!(item.new_price, "2d");
        assert!(
            item.reason.contains("Unknown listing age"),
            "unexpected reason: {}",
            item.reason
        );
    }

    #[test]
    fn merchant_scan_propagates_corrupt_config_and_done_errors() {
        let dir = std::env::temp_dir().join(format!(
            "poe2-merchant-corrupt-test-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        let league = "CorruptMerchant";
        let lg_dir = league_state_dir(&dir, league);
        std::fs::create_dir_all(&lg_dir).unwrap();

        // Corrupt craft_stash_config.json MUST error instead of pretending "not configured"
        let cfg_path = craft_stash_config_path(&dir, league);
        std::fs::write(&cfg_path, "{ broken json").unwrap();
        let opts = MerchantScanOptions {
            league: league.into(),
            state_dir: dir.clone(),
            data_dir: dir.join("empty_data"),
            account_override: None,
            from_cache_only: true,
            force_rescan: false,
            min_craft_net_div: 0.0,
        };
        let err = run_merchant_reprice_scan(&opts, None)
            .expect_err("corrupt config must fail merchant scan");
        let msg = format!("{err:#}");
        assert!(
            msg.contains("corrupt config") && !msg.contains("not configured"),
            "unexpected merchant config error: {msg}"
        );

        // Fix config, populate cached merchant item, corrupt reprice_done.json -> MUST fail cleanly
        CraftStashConfig {
            account: "TestExile#1234".into(),
            ..Default::default()
        }
        .save_atomic(&cfg_path)
        .unwrap();
        let mut cache: HashMap<String, TradeMerchantEntry> = HashMap::new();
        cache.insert(
            "m-1".into(),
            make_merchant_entry("m-1", "Boots", 0, 0, 5.0, "divine", "2026-12-20T00:00:00Z"),
        );
        std::fs::write(
            lg_dir.join("merchant_item_cache.json"),
            serde_json::to_string(&cache).unwrap(),
        )
        .unwrap();
        std::fs::write(reprice_done_path(&dir, league), "{ not valid done json").unwrap();

        let done_err = run_merchant_reprice_scan(&opts, None)
            .expect_err("corrupt reprice_done.json must fail merchant scan");
        assert!(
            format!("{done_err:#}").contains("corrupt done-state"),
            "unexpected merchant done error: {done_err:#}"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn cached_merchant_scan_runs_offline_and_preserves_existing_priced_sheet() {
        let dir = std::env::temp_dir().join(format!(
            "poe2-merchant-cached-preserve-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        let league = "CachedMerchantPreserve";
        let lg_dir = league_state_dir(&dir, league);
        std::fs::create_dir_all(&lg_dir).unwrap();

        CraftStashConfig {
            account: "TestExile#1234".into(),
            ..Default::default()
        }
        .save_atomic(&craft_stash_config_path(&dir, league))
        .unwrap();

        let mut cache: HashMap<String, TradeMerchantEntry> = HashMap::new();
        cache.insert(
            "m-cut".into(),
            make_merchant_entry("m-cut", "Boots", 0, 0, 12.0, "divine", "2026-12-20T00:00:00Z"),
        );
        cache.insert(
            "m-raise".into(),
            make_merchant_entry("m-raise", "Boots", 2, 0, 2.0, "divine", "2026-12-26T16:00:00Z"),
        );
        cache.insert(
            "m-craft".into(),
            make_merchant_entry("m-craft", "Boots", 4, 0, 4.0, "divine", "2026-12-26T16:00:00Z"),
        );
        std::fs::write(
            lg_dir.join("merchant_item_cache.json"),
            serde_json::to_vec(&cache).unwrap(),
        )
        .unwrap();

        // Seed a working reprice_sheet.json with priced CUT / RAISE / CRAFT verdicts.
        let prev_items = vec![
            RepriceItem {
                id: "m-cut".into(),
                name: "Ghoul Road".into(),
                base: "Sekhema Sandals".into(),
                tab: "Boots".into(),
                x: 0,
                y: 0,
                w: 2,
                h: 2,
                current_price: "12d".into(),
                new_price: "9d".into(),
                action: "CUT".into(),
                reason: "Stale 72.0h (72h+ decay; live 10d, fast 8d)".into(),
                age_hours: 72.0,
                inflation_bleed_pct: None,
            },
            RepriceItem {
                id: "m-raise".into(),
                name: "Ghoul Road".into(),
                base: "Sekhema Sandals".into(),
                tab: "Boots".into(),
                x: 2,
                y: 0,
                w: 2,
                h: 2,
                current_price: "2d".into(),
                new_price: "3d".into(),
                action: "RAISE".into(),
                reason: "Underpriced vs live 4d (2.0h)".into(),
                age_hours: 2.0,
                inflation_bleed_pct: None,
            },
            RepriceItem {
                id: "m-craft".into(),
                name: "Ghoul Road".into(),
                base: "Sekhema Sandals".into(),
                tab: "Boots".into(),
                x: 4,
                y: 0,
                w: 2,
                h: 2,
                current_price: "4d".into(),
                new_price: "4d".into(),
                action: "CRAFT".into(),
                reason: "Craft: Essence of Horror (+2.8d EV -> 7.0d)".into(),
                age_hours: 2.0,
                inflation_bleed_pct: None,
            },
        ];
        let prev_sheet = RepriceSheet {
            schema_version: Some(SUPPORTED_SHEET_SCHEMA_VERSION),
            at_utc: "2026-12-26T18:00:00Z".into(),
            account: Some("TestExile#1234".into()),
            grid_rect: None,
            tabs: rebuild_reprice_tabs(&prev_items, &HashMap::new()),
            items: prev_items,
            done_ids: Vec::new(),
        };
        let sheet_path = reprice_sheet_path(&dir, league);
        prev_sheet.save_atomic(&sheet_path).unwrap();

        let t0 = std::time::Instant::now();
        let opts = MerchantScanOptions {
            league: league.into(),
            state_dir: dir.clone(),
            data_dir: dir.join("empty_data"),
            account_override: None,
            from_cache_only: true,
            force_rescan: false,
            min_craft_net_div: 0.0,
        };
        let sheet = run_merchant_reprice_scan(&opts, None).expect("cached merchant scan");
        assert!(
            t0.elapsed().as_secs_f64() < 5.0,
            "offline --cached merchant scan must never trigger live poe2price storms (took {:?})",
            t0.elapsed()
        );
        assert_eq!(sheet.tabs["Boots"].cut, 1);
        assert_eq!(sheet.tabs["Boots"].raise, 1);
        assert_eq!(sheet.tabs["Boots"].craft, 1);
        assert_eq!(sheet.tabs["Boots"].hold, 0);

        let disk_sheet = load_reprice_sheet(&dir, league).expect("reload reprice_sheet.json");
        assert_eq!(disk_sheet.tabs["Boots"].cut, 1);
        assert_eq!(disk_sheet.tabs["Boots"].raise, 1);
        assert_eq!(disk_sheet.tabs["Boots"].craft, 1);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn reconcile_degraded_reprice_sheet_preserves_on_mass_429_and_accepts_healthy_scans() {
        let prev = sample_sheet();

        // 1. Mass 429 (> 50% unpriced): 3 of 4 items degraded -> MUST preserve prior verdicts
        let mut degraded = prev.clone();
        for it in degraded.items.iter_mut().take(3) {
            it.action = "HOLD".into();
            it.new_price = it.current_price.clone();
            it.reason = "No price evidence — verify manually".into();
        }
        degraded.tabs = rebuild_reprice_tabs(&degraded.items, &HashMap::new());
        let (preserved, skip) =
            reconcile_degraded_reprice_sheet(&mut degraded, Some(&prev), &HashMap::new());
        assert_eq!(preserved, 3);
        assert!(!skip);
        assert_eq!(degraded.tabs["Boots"].cut, 1);
        assert_eq!(degraded.tabs["2+d"].cut, 2);

        // 2. Healthy scan (<= 50% unpriced: only 1 of 4 unpriced): accept fresh verdicts normally
        let mut healthy = prev.clone();
        healthy.items[0].action = "HOLD".into();
        healthy.items[0].new_price = healthy.items[0].current_price.clone();
        healthy.items[0].reason = "No price evidence — verify manually".into();
        healthy.tabs = rebuild_reprice_tabs(&healthy.items, &HashMap::new());
        let (preserved_h, skip_h) =
            reconcile_degraded_reprice_sheet(&mut healthy, Some(&prev), &HashMap::new());
        assert_eq!(preserved_h, 0);
        assert!(!skip_h);
        assert_eq!(healthy.items[0].action, "HOLD");
    }

    #[test]
    fn k27_pass2_live_comp_selection_caps_at_12_prioritized_by_value_desc() {
        // 30 stale (>=24h) groups with varying ml_div and ask_div values, plus fresh ineligible items
        let mut candidates: Vec<(usize, f64, f64, f64)> = Vec::new();
        for i in 0..30usize {
            let ml_div = (i as f64) * 0.5;
            let ask_div = if i == 3 { 40.0 } else { (i as f64) * 0.25 };
            candidates.push((i, ml_div, ask_div, 36.0));
        }
        // Fresh low-value item should never qualify
        candidates.push((100, 0.5, 100.0, 2.0));

        let selected = select_merchant_live_comp_group_indices(
            &candidates,
            true,
            MAX_MERCHANT_LIVE_COMP_CONFIRMATIONS,
        );
        assert_eq!(selected.len(), MAX_MERCHANT_LIVE_COMP_CONFIRMATIONS);
        assert_eq!(MAX_MERCHANT_LIVE_COMP_CONFIRMATIONS, 12);

        // Group 3 has ask_div=40.0 (highest value via ml_div.max(ask_div)), and groups 19..=29
        // have ml_div 9.5..=14.5 (next 11 highest). Together those 12 must be selected!
        assert!(selected.contains(&3), "high ask_div item (40d) must be prioritized");
        for hi in 19..30 {
            assert!(selected.contains(&hi), "top-value group {hi} must be selected");
        }
        assert!(
            !selected.contains(&18),
            "13th-ranked group 18 must be excluded by cap=12"
        );
        assert!(
            !selected.contains(&100),
            "fresh item with ml_div < 2.0 must never qualify for Pass 2 live comps"
        );

        // Disabled live comps -> empty selection
        assert!(
            select_merchant_live_comp_group_indices(
                &candidates,
                false,
                MAX_MERCHANT_LIVE_COMP_CONFIRMATIONS
            )
            .is_empty()
        );
    }

    #[test]
    fn k27_stale_unfinished_item_with_strong_craft_ev_recommends_craft_not_cut() {
        let now = DateTime::parse_from_rfc3339("2026-12-26T18:00:00Z")
            .unwrap()
            .with_timezone(&Utc);

        // 1. Stale 36h (>=24h) unfinished item listed at 5d, fair 4.5d, with +10d craft EV -> CRAFT (not CUT!)
        let e_stale_craft =
            make_merchant_entry("stale-craft-36h", "Boots", 0, 0, 5.0, "divine", "2026-12-25T06:00:00Z");
        let r_strong_craft = make_advisor_report(
            4.5,
            3.8,
            "essence_horror",
            "HORROR",
            "Essence of Horror",
            14.5,
            V3PriceSource::LiveCompsAndMl,
        );
        let res_36h = classify_merchant_item(&e_stale_craft, Some(&r_strong_craft), now, 25.0, 200.0);
        assert_eq!(
            res_36h.parsed_action(),
            RepriceAction::Craft,
            "stale 36h listing with +10d craft EV must recommend CRAFT instead of CUT: {:?}",
            res_36h
        );
        assert!(res_36h.reason.contains("Essence of Horror"));

        // 2. Also across 6h overpriced and 14h stale branches -> CRAFT
        let e_6h_over =
            make_merchant_entry("over-6h-craft", "Boots", 2, 0, 6.0, "divine", "2026-12-26T12:00:00Z");
        let res_6h = classify_merchant_item(&e_6h_over, Some(&r_strong_craft), now, 25.0, 200.0);
        assert_eq!(res_6h.parsed_action(), RepriceAction::Craft);

        let e_14h_stale =
            make_merchant_entry("stale-14h-craft", "Boots", 4, 0, 5.0, "divine", "2026-12-26T04:00:00Z");
        let res_14h = classify_merchant_item(&e_14h_stale, Some(&r_strong_craft), now, 25.0, 200.0);
        assert_eq!(res_14h.parsed_action(), RepriceAction::Craft);

        // 3. Stale 36h item whose craft is STOP (locked/finished) or below threshold still routes to CUT
        let r_stop = make_advisor_report(
            4.5,
            3.8,
            "stop",
            "STOP",
            "Sell As-Is",
            4.5,
            V3PriceSource::LiveCompsAndMl,
        );
        let res_stop = classify_merchant_item(&e_stale_craft, Some(&r_stop), now, 25.0, 200.0);
        assert_eq!(res_stop.parsed_action(), RepriceAction::Cut);

        let r_weak_craft = make_advisor_report(
            4.5,
            3.8,
            "exalt_open_p",
            "EXALT",
            "Exalted Orb",
            5.4,
            V3PriceSource::LiveCompsAndMl,
        );
        let res_weak = classify_merchant_item(&e_stale_craft, Some(&r_weak_craft), now, 25.0, 200.0);
        assert_eq!(
            res_weak.parsed_action(),
            RepriceAction::Cut,
            "stale 36h item with craft net below 1.5d floor must still CUT"
        );
    }
}
