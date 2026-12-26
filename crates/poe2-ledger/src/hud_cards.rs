//! Direct2D HUD card builders, disk-cached model/comp loaders, and reprice helpers.
//!
//! Keeps all pure HUD card formatting, Well of Souls / Reforging Bench unveil OCR evaluation,
//! instant rare price-card construction, and mtime-cached artifact loading decoupled from the
//! main worker event loop in [`crate::hud_worker`].

use anyhow::Result;
use poe2_core::rare::{
    CraftPriceBook, CraftPriceRule, MarketCompBook, evaluate_rare_price_unified,
    parse_clipboard_item, parse_item_features,
};
use poe2_core::state::league_state_dir;
use poe2_craft_solver::{GbdtBank, Poe2Db, SolveReport};
use poe2_win::ocr::WinRtOcr;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// Format a Trade2 sync error calmly when GGG rate-limit cooldown / 429 is active so the
/// cached Craft Stash / Merchant sheet stays visible with a clear countdown notice instead of
/// a raw red error banner.
#[cfg(any(windows, test))]
pub(crate) fn format_trade2_sync_status_error(
    op_label: &str,
    err: &anyhow::Error,
    rl_path: &Path,
) -> String {
    let full = format!("{err:#}");
    let low = full.to_ascii_lowercase();
    if low.contains("not configured") {
        return format!("{op_label}: {full}");
    }
    let rem_cd = poe2_merchant::remaining_cooldown_secs(rl_path);
    let is_rate_limited = rem_cd > 0
        || low.contains("429")
        || low.contains("rate limited")
        || low.contains("rate-limit")
        || low.contains("cooldown")
        || low.contains("retry after")
        || low.contains("budget full");
    if is_rate_limited {
        let secs = if rem_cd > 0 { rem_cd } else { 60 };
        return format!(
            "Trade2 cooling down ({}) — showing cached sheet",
            poe2_merchant::format_cooldown_duration(secs)
        );
    }
    format!("{op_label}: {full}")
}

/// Select the next Merchant tab with pending `CUT`/`RAISE` price changes by tab name
/// (skipping finished/HOLD-only tabs so F6 never wastes presses or skips tabs after edits).
#[cfg(any(windows, test))]
pub(crate) fn next_pending_reprice_tab(
    sheet: &poe2_core::reprice::RepriceSheet,
    current_tab: Option<&str>,
) -> (Vec<String>, Option<(usize, String)>) {
    let all_tabs = poe2_core::reprice::ordered_tabs(sheet);
    let pending_tabs: Vec<String> = all_tabs
        .iter()
        .filter(|t| {
            let s = sheet.tab_summary(t);
            s.pending_cut + s.pending_raise > 0
        })
        .cloned()
        .collect();
    if pending_tabs.is_empty() {
        return (pending_tabs, None);
    }
    let next = match current_tab {
        None => Some((0, pending_tabs[0].clone())),
        Some(cur) => {
            if let Some(pos) = pending_tabs.iter().position(|t| t == cur) {
                if pos + 1 < pending_tabs.len() {
                    Some((pos + 1, pending_tabs[pos + 1].clone()))
                } else {
                    None
                }
            } else {
                // Current tab just became finished while open: jump straight to the next pending tab!
                Some((0, pending_tabs[0].clone()))
            }
        }
    };
    (pending_tabs, next)
}

pub(crate) fn load_craft_prices_cached<'a>(
    state_dir: &Path,
    league: &str,
    cache: &'a mut Option<(PathBuf, std::time::SystemTime, CraftPriceBook)>,
) -> Option<&'a CraftPriceBook> {
    let path = league_state_dir(state_dir, league).join("craft_prices.json");
    let mtime = std::fs::metadata(&path).ok()?.modified().ok()?;
    let needs_reload = match cache {
        Some((p, t, _)) => p != &path || *t != mtime,
        None => true,
    };
    if needs_reload {
        let book = CraftPriceBook::load_from_path(&path)?;
        tracing::info!(
            rules = book.rules.len(),
            path = %path.display(),
            "loaded local craft_prices.json"
        );
        *cache = Some((path, mtime, book));
    }
    cache.as_ref().map(|(_, _, b)| b)
}

pub(crate) fn load_market_comps_cached<'a>(
    state_dir: &Path,
    data_dir: &Path,
    league: &str,
    cache: &'a mut Option<(PathBuf, std::time::SystemTime, MarketCompBook)>,
) -> Option<&'a MarketCompBook> {
    let mut candidates = vec![
        league_state_dir(state_dir, league).join("market_comps.json"),
        state_dir.join("market_comps.json"),
        data_dir.join("market_comps.json"),
    ];
    if let Ok(env_p) = std::env::var("POE2_MARKET_COMPS")
        && !env_p.trim().is_empty()
    {
        candidates.insert(0, PathBuf::from(env_p.trim()));
    }
    let path = candidates.into_iter().find(|p| p.is_file())?;
    let mtime = std::fs::metadata(&path).ok()?.modified().ok()?;
    let needs_reload = match cache {
        Some((p, t, _)) => p != &path || *t != mtime,
        None => true,
    };
    if needs_reload {
        let book = MarketCompBook::load_from_path(&path)?;
        tracing::info!(
            listings = book.listings.len(),
            book_league = %book.league,
            path = %path.display(),
            "loaded local PoE2 1.0 market_comps.json"
        );
        *cache = Some((path, mtime, book));
    }
    cache
        .as_ref()
        .map(|(_, _, b)| b)
        .filter(|b| b.league.is_empty() || b.league.eq_ignore_ascii_case(league))
}

pub(crate) fn is_poe2_clipboard_item(raw: &str) -> bool {
    let trimmed = raw.trim_start_matches('\u{FEFF}').trim();
    if trimmed.is_empty() {
        return false;
    }
    trimmed.contains("Item Class:") || parse_clipboard_item(trimmed).is_some()
}

fn fmt_hud_craft_val(val_d: f64, cpd: f64) -> String {
    if !val_d.is_finite() {
        return "—".to_string();
    }
    let eff_cpd = if cpd.is_finite() && cpd > 0.0 {
        cpd
    } else {
        22.5
    };
    if val_d.abs() < 0.85 {
        let c = val_d * eff_cpd;
        if c.abs() < 10.0 {
            format!("{c:.1}c")
        } else {
            format!("{c:.0}c")
        }
    } else if val_d.abs() >= 100.0 {
        format!("{val_d:.1}d")
    } else {
        format!("{val_d:.2}d")
    }
}

fn fmt_hud_craft_delta(delta_d: f64, cpd: f64) -> String {
    if !delta_d.is_finite() {
        return "—".to_string();
    }
    if delta_d.abs() < 1e-4 {
        return "+0c".to_string();
    }
    let sign = if delta_d >= 0.0 { "+" } else { "-" };
    format!("{sign}{}", fmt_hud_craft_val(delta_d.abs(), cpd))
}

fn fmt_hud_compact_odds_val(val_d: f64, cpd: f64) -> String {
    if !val_d.is_finite() {
        return "—".to_string();
    }
    let eff_cpd = if cpd.is_finite() && cpd > 0.0 {
        cpd
    } else {
        22.5
    };
    let abs_d = val_d.abs();
    if abs_d < 0.85 {
        format!("{:.0}c", (val_d * eff_cpd).round())
    } else if abs_d >= 10.0 {
        format!("{:.0}d", val_d.round())
    } else {
        format!("{val_d:.1}d")
    }
}

/// Build a compact HIT / MISS odds line (e.g. `"52% HIT -> 50d · 48% MISS -> 16d"`) and exact
/// GPUI-parity `is_high_variance` flag (`hit_prob < 35%` or steep downside tail where miss drops
/// below 55% of current item value with `miss_prob >= 20%`) from `build_outcome_branches`.
fn build_hit_miss_line_and_variance(
    mv: &poe2_craft_solver::RankedMove,
    current_value_d: f64,
    cpd: f64,
) -> (Option<String>, bool) {
    if mv.kind.eq_ignore_ascii_case("stop") || mv.action == "STOP" {
        return (None, false);
    }
    let branches = poe2_merchant::build_outcome_branches(mv, current_value_d);
    if branches.len() < 2 {
        return (None, false);
    }
    let hit_prob: f64 = branches.iter().filter(|b| b.is_hit).map(|b| b.prob).sum();
    let miss_prob: f64 = branches.iter().filter(|b| !b.is_hit).map(|b| b.prob).sum();
    if hit_prob > 0.005 && miss_prob > 0.005 {
        let hit_ev: f64 = branches
            .iter()
            .filter(|b| b.is_hit)
            .map(|b| b.prob * b.ev_d)
            .sum::<f64>()
            / hit_prob;
        let miss_ev: f64 = branches
            .iter()
            .filter(|b| !b.is_hit)
            .map(|b| b.prob * b.ev_d)
            .sum::<f64>()
            / miss_prob;
        let hit_pct = (hit_prob * 100.0).round().clamp(1.0, 99.0) as i32;
        let miss_pct = 100 - hit_pct;
        let steep_downside = miss_prob >= 0.20
            && current_value_d >= 0.50
            && miss_ev < current_value_d * 0.55;
        let is_high_variance = hit_prob < 0.35 || steep_downside;
        return (
            Some(format!(
                "{hit_pct}% HIT -> {} · {miss_pct}% MISS -> {}",
                fmt_hud_compact_odds_val(hit_ev, cpd),
                fmt_hud_compact_odds_val(miss_ev, cpd)
            )),
            is_high_variance,
        );
    }
    // All branches beat as-is: split on move EV to still surface upside vs floor odds
    let high_prob: f64 = branches
        .iter()
        .filter(|b| b.ev_d >= mv.ev_d - 0.05)
        .map(|b| b.prob)
        .sum();
    let low_prob: f64 = branches
        .iter()
        .filter(|b| b.ev_d < mv.ev_d - 0.05)
        .map(|b| b.prob)
        .sum();
    if high_prob > 0.005 && low_prob > 0.005 {
        let high_ev: f64 = branches
            .iter()
            .filter(|b| b.ev_d >= mv.ev_d - 0.05)
            .map(|b| b.prob * b.ev_d)
            .sum::<f64>()
            / high_prob;
        let low_ev: f64 = branches
            .iter()
            .filter(|b| b.ev_d < mv.ev_d - 0.05)
            .map(|b| b.prob * b.ev_d)
            .sum::<f64>()
            / low_prob;
        let hi_pct = (high_prob * 100.0).round().clamp(1.0, 99.0) as i32;
        let lo_pct = 100 - hi_pct;
        return (
            Some(format!(
                "{hi_pct}% HIT -> {} · {lo_pct}% FLOOR -> {}",
                fmt_hud_compact_odds_val(high_ev, cpd),
                fmt_hud_compact_odds_val(low_ev, cpd)
            )),
            high_prob < 0.35,
        );
    }
    (None, false)
}

#[derive(Debug, Clone, Default)]
pub(crate) struct CraftHudMarketMeta {
    pub(crate) valuation_source: String,
    pub(crate) surface_age_secs: Option<u64>,
    pub(crate) live_comps_count: usize,
    pub(crate) live_comps_min_d: Option<f64>,
    pub(crate) live_comps_max_d: Option<f64>,
}

#[cfg(test)]
fn build_craft_solver_hud_card(
    report: &SolveReport,
    cpd: f64,
    anchor_x: i32,
    anchor_y: i32,
) -> poe2_core::models::HudUpgradeCard {
    build_craft_solver_hud_card_with_meta(report, None, cpd, anchor_x, anchor_y)
}

pub(crate) fn build_craft_solver_hud_card_with_meta(
    report: &SolveReport,
    market_meta: Option<&CraftHudMarketMeta>,
    cpd: f64,
    anchor_x: i32,
    anchor_y: i32,
) -> poe2_core::models::HudUpgradeCard {
    let top = report.ranked_lines.first();
    let is_stop = top.is_none_or(|m| m.kind.eq_ignore_ascii_case("stop") || m.action == "STOP");
    let lock_reason = report
        .lock_reason
        .clone()
        .or_else(|| report.corrupted.then(|| "CORRUPTED".to_string()));
    let rarity = if report.rarity.is_empty() {
        "Rare".to_string()
    } else {
        report.rarity.clone()
    };
    let val_str = fmt_hud_craft_val(report.current_value_d, cpd);
    let q30_str = fmt_hud_craft_val(report.current_floor_q30_d, cpd);

    let is_catalyse_stop =
        is_stop && top.is_some_and(|m| m.action.starts_with("STOP & CATALYSE:"));
    let slot_hdr = if let Some(ref reason) = lock_reason {
        format!("{} · {reason} · LOCKED", report.slot_key)
    } else if is_stop && report.vendor_for_gold {
        format!("{} · VENDOR", report.slot_key)
    } else if is_catalyse_stop {
        format!("{} · CATALYSE & LIST", report.slot_key)
    } else if is_stop {
        format!("{} · SELL AS-IS", report.slot_key)
    } else {
        format!("{} · CRAFT #1", report.slot_key)
    };

    let item_title = if report.item_name.is_empty() {
        report.base_type.clone()
    } else {
        report.item_name.clone()
    };

    let subtitle_rhs = if let Some(m) = top
        && !is_stop
    {
        let mut parts: Vec<String> = Vec::new();
        if !m.target_mod_text.is_empty() {
            let short_mod: String = m.target_mod_text.chars().take(36).collect();
            parts.push(format!("Click: {short_mod}"));
        }
        if !m.next_step_short.is_empty() {
            parts.push(format!("Next: {}", m.next_step_short));
        }
        if parts.is_empty() {
            format!("{} · i{} · {}", report.base_type, report.ilvl, report.slots)
        } else {
            parts.join(" · ")
        }
    } else {
        format!("{} · i{} · {}", report.base_type, report.ilvl, report.slots)
    };

    let (headline, detail) = if let Some(m) = top
        && !is_stop
    {
        let h = format!(
            "FLIP: #1 {} · EV {} ({} net)",
            m.short_name,
            fmt_hud_craft_val(m.ev_d, cpd),
            fmt_hud_craft_delta(m.gain_d, cpd)
        );
        let d = format!(
            "EV {} · Net {} · Cost {} · Sell {} · q30 {}",
            fmt_hud_craft_val(m.ev_d, cpd),
            fmt_hud_craft_delta(m.gain_d, cpd),
            fmt_hud_craft_val(m.cost_d, cpd),
            val_str,
            q30_str
        );
        (h, d)
    } else if report.vendor_for_gold {
        let h = format!("VENDOR FOR GOLD (< 2c) · {val_str}");
        let d = format!(
            "Sell {val_str} · Floor q30 {q30_str} · {} · i{}",
            report.slots, report.ilvl
        );
        (h, d)
    } else {
        let h = if let Some(ref skip) = report.min_net_skipped {
            format!("LIST: SELL AS-IS · {val_str} ({})", skip.hud_note)
        } else if is_catalyse_stop
            && let Some(m) = top
            && !m.target_mod_text.is_empty()
        {
            format!("FINISH: {} · {val_str}", m.target_mod_text)
        } else {
            format!("LIST: SELL AS-IS · {val_str} (q30 {q30_str})")
        };
        let d = format!(
            "Sell {val_str} · Floor q30 {q30_str} · Median {} · {}",
            fmt_hud_craft_val(report.current_median_q50_d, cpd),
            report.slots
        );
        (h, d)
    };

    let mut extra_lines: Vec<String> = Vec::new();
    if let Some(m2) = report.ranked_lines.get(1)
        && top.is_none_or(|m1| m2.short_name != m1.short_name)
    {
        extra_lines.push(format!(
            "#2 {} · EV {} ({} net, cost {})",
            m2.short_name,
            fmt_hud_craft_val(m2.ev_d, cpd),
            fmt_hud_craft_delta(m2.gain_d, cpd),
            fmt_hud_craft_val(m2.cost_d, cpd)
        ));
    }
    if let Some(w) = report.warnings.first() {
        let short_w: String = w.chars().take(72).collect();
        extra_lines.push(short_w);
    }

    // P0-1: AS-IS / LIST pill MUST ALWAYS reflect `report.current_value_d` (NEVER post-craft `top.ev_d`!)
    let list_price = poe2_merchant::format_listable_price(report.current_value_d, cpd);
    let list_is_div = list_price.ends_with('d');

    // P0-3: Multi-omen icon stack (all stacked omens + Forgemarks/Lords/Fluxes/stripped 2x)
    let (omen_icon_names, currency_icon_name) = if let Some(m) = top {
        poe2_core::icons::resolve_move_icon_stack(&m.action, &m.short_name, &m.kind)
    } else {
        (Vec::new(), Some("Divine Orb".to_string()))
    };
    let omen_icon_name = omen_icon_names.first().cloned();
    let move_name = top
        .map(|m| m.short_name.replace("2x ", "2× "))
        .unwrap_or_else(|| "Sell As-Is".to_string());
    let min_net_note = report.min_net_skipped.as_ref().map(|s| s.note.clone());
    let move_subline = if let Some(ref skip) = report.min_net_skipped {
        Some(skip.hud_note.clone())
    } else {
        top.and_then(|m| {
            if matches!(
                m.kind.as_str(),
                "ESSENCE_DESEC_CYCLE_P" | "ESSENCE_DESEC_CYCLE_S"
            ) {
                let slots_1b = poe2_craft_solver::format_target_slot_1based(&m.target_slot_id);
                let cyc_note = m
                    .action
                    .rfind("(~")
                    .and_then(|pos| m.action[pos + 1..].strip_suffix(')'))
                    .unwrap_or("Free Omen of Light Loop");
                if !slots_1b.is_empty() {
                    return Some(format!("{slots_1b} · {cyc_note}"));
                }
                return Some(cyc_note.to_string());
            }
            if matches!(m.kind.as_str(), "HIDE_2X_P" | "HIDE_2X_S") {
                let slots_1b = poe2_craft_solver::format_target_slot_1based(&m.target_slot_id);
                if !slots_1b.is_empty() {
                    return Some(format!("{slots_1b} · Reveal After Both"));
                }
                return Some("Stack 2 Veils · Reveal After Both".to_string());
            }
            if m.kind == "UNVEIL_FM" {
                let slots_1b = poe2_craft_solver::format_target_slot_1based(&m.target_slot_id);
                if !slots_1b.is_empty() {
                    return Some(format!("{slots_1b} · Locks Fractured"));
                }
            }
            if m.kind == "STOP"
                && m.action.starts_with("STOP & CATALYSE:")
                && !m.target_mod_text.is_empty()
            {
                return Some(m.target_mod_text.clone());
            }
            if matches!(m.kind.as_str(), "CATALYSE_P" | "CATALYSE_S")
                && let Some(cat_full) =
                    poe2_craft_solver::parser::extract_catalyst_name_from_action(&m.action)
            {
                return Some(format!("Apply 20× {cat_full} -> Omen + Exalt"));
            }
            if !m.kind.eq_ignore_ascii_case("stop")
                && m.action != "STOP"
                && (m.action.to_ascii_lowercase().contains("[no omen")
                    || m.badge.eq_ignore_ascii_case("NO OMEN")
                    || m.badge.eq_ignore_ascii_case("NO SIDE OMEN"))
            {
                return Some("NO OMEN NEEDED".to_string());
            }
            None
        })
    };

    // P1-1: Compute exact Abyssal Echoes YES/NO callout when both UNVEIL_ECHO and UNVEIL_NO_ECHO exist
    let (echo_callout, echo_recommended) = if report.min_net_skipped.is_some() {
        (None, None)
    } else {
        let m_echo = report.ranked_lines.iter().find(|m| m.kind == "UNVEIL_ECHO");
        let m_no = report.ranked_lines.iter().find(|m| m.kind == "UNVEIL_NO_ECHO");
        if let (Some(me), Some(mn)) = (m_echo, m_no) {
            let delta = me.ev_d - mn.ev_d;
            if delta > 1e-4 {
                (
                    Some(format!(
                        "ECHO BEFORE WELL: YES ({})",
                        fmt_hud_craft_delta(delta, cpd)
                    )),
                    Some(true),
                )
            } else {
                (
                    Some(format!("ECHO: NO ({})", fmt_hud_craft_delta(delta, cpd))),
                    Some(false),
                )
            }
        } else {
            (None, None)
        }
    };
    let net_d = top.map(|m| m.gain_d).unwrap_or(0.0);
    let ev_d = top.map(|m| m.ev_d).unwrap_or(report.current_value_d);
    let cost_d = top.map(|m| m.cost_d).unwrap_or(0.0);
    let net_str = fmt_hud_craft_delta(net_d, cpd);
    let ev_str = fmt_hud_craft_val(ev_d, cpd);
    let cost_str = fmt_hud_craft_val(cost_d, cpd);

    let min_buy_profit = report
        .min_net_skipped
        .as_ref()
        .map(|s| s.min_net_div.max(2.0))
        .unwrap_or(2.0);
    let (listed_ask_div, snipe_badge, snipe_tier) = if let Some(ask_d) = report.listed_ask_div {
        let profit = ev_d - ask_d;
        let ask_lbl = report
            .listed_ask_label
            .clone()
            .unwrap_or_else(|| fmt_hud_craft_val(ask_d, cpd));
        let (badge, tier) = if profit >= min_buy_profit {
            (format!("BUY +{profit:.1}d (Ask {ask_lbl})"), 1i8)
        } else if profit >= 0.0 {
            (format!("EVEN +{profit:.1}d (Ask {ask_lbl})"), 0i8)
        } else {
            (format!("PASS {profit:+.1}d (Ask {ask_lbl})"), -1i8)
        };
        (Some(ask_d), Some(badge), Some(tier))
    } else {
        (None, None, None)
    };

    let p_filled = report
        .visual_slots
        .prefixes
        .iter()
        .filter(|s| !s.empty)
        .count() as u8;
    let p_max = report.visual_slots.prefixes.len().clamp(1, 3) as u8;
    let s_filled = report
        .visual_slots
        .suffixes
        .iter()
        .filter(|s| !s.empty)
        .count() as u8;
    let s_max = report.visual_slots.suffixes.len().clamp(1, 3) as u8;

    let (target_is_prefix, target_is_fill) = if let Some(m) = top {
        let is_fill = m.target_mode == "add" || m.target_mode == "fill";
        let side = if m.target_slot_id.starts_with('P') || m.target_slot_id.starts_with('p') {
            Some(true)
        } else if m.target_slot_id.starts_with('S') || m.target_slot_id.starts_with('s') {
            Some(false)
        } else {
            None
        };
        (side, is_fill)
    } else {
        (None, false)
    };

    let comp_confidence = match report.comp_confidence {
        poe2_craft_solver::CompConfidence::High => "HIGH",
        poe2_craft_solver::CompConfidence::Medium => "MED",
        poe2_craft_solver::CompConfidence::Low => "LOW",
    }
    .to_string();

    let mut runner_ups: Vec<&poe2_craft_solver::RankedMove> = Vec::with_capacity(2);
    for mv in report.ranked_lines.iter().skip(1) {
        if top.is_some_and(|m1| mv.short_name == m1.short_name) {
            continue;
        }
        if runner_ups.iter().any(|prev| prev.short_name == mv.short_name) {
            continue;
        }
        runner_ups.push(mv);
        if runner_ups.len() >= 2 {
            break;
        }
    }
    let fmt_runner = |m: &poe2_craft_solver::RankedMove| -> (String, Option<String>, String, bool) {
        let (r_omen, r_curr) =
            poe2_core::icons::resolve_move_icon_names(&m.action, &m.short_name, &m.kind);
        let r_icon = r_curr.or(r_omen);
        let r_is_stop = m.kind.eq_ignore_ascii_case("stop") || m.action == "STOP";
        let r_val = if r_is_stop {
            poe2_merchant::format_listable_price(m.ev_d, cpd)
        } else {
            fmt_hud_craft_delta(m.gain_d, cpd)
        };
        let r_div = r_val.ends_with('d');
        (m.short_name.clone(), r_icon, r_val, r_div)
    };
    let (runner_up_name, runner_up_icon_name, runner_up_net, runner_up_is_div) =
        if let Some(m2) = runner_ups.first() {
            let (nm, ic, net, is_d) = fmt_runner(m2);
            (Some(nm), ic, Some(net), is_d)
        } else {
            (None, None, None, false)
        };
    let (runner_up2_name, runner_up2_icon_name, runner_up2_net) =
        if let Some(m3) = runner_ups.get(1) {
            let (nm, ic, net, _) = fmt_runner(m3);
            (Some(nm), ic, Some(net))
        } else {
            (None, None, None)
        };

    let (hit_miss_line, is_high_variance) = if !is_stop {
        top.map(|m| build_hit_miss_line_and_variance(m, report.current_value_d, cpd))
            .unwrap_or((None, false))
    } else {
        (None, false)
    };
    let cliff_tip = if report.current_value_d >= 3.0 || ev_d >= 5.0 {
        poe2_core::models::detect_es_cliff_tip(
            report.projected_es_greater,
            report.projected_es_perfect,
            report.quality,
            report.corrupted,
        )
    } else {
        None
    };
    let is_jackpot = poe2_core::models::is_jackpot_craft(report.current_value_d, ev_d);

    let target_mod_text = if let Some(m) = top
        && !is_stop
        && !m.target_mod_text.is_empty()
    {
        m.target_mod_text.chars().take(42).collect()
    } else {
        String::new()
    };

    let build_mod_row = |slot_tag: String,
                         is_prefix: bool,
                         slot: &poe2_craft_solver::VisualModSlot|
     -> poe2_core::models::HudCraftModRow {
        let is_rand_side = !is_stop
            && top.is_some_and(|m| {
                (is_prefix && m.target_slot_id.eq_ignore_ascii_case("RAND_P"))
                    || (!is_prefix && m.target_slot_id.eq_ignore_ascii_case("RAND_S"))
            });
        let is_random_candidate = is_rand_side && !slot.empty && !slot.fractured;
        let is_target = !is_stop
            && !is_rand_side
            && top.is_some_and(|m| {
                if !m.target_slot_id.is_empty() {
                    return poe2_craft_solver::slot_id_matches_target(&m.target_slot_id, &slot.id);
                }
                if m.target_mode == "unveil" {
                    return slot.veiled;
                }
                if !slot.empty && !m.target_mod_text.is_empty() {
                    return slot.text.eq_ignore_ascii_case(&m.target_mod_text);
                }
                false
            });
        let is_unveil = is_target && top.is_some_and(|m| m.target_mode == "unveil");
        let is_fill = is_target && !is_unveil && slot.empty;
        let text = if slot.empty {
            if is_prefix {
                "Open Prefix".to_string()
            } else {
                "Open Suffix".to_string()
            }
        } else {
            abbreviate_hud_mod_text(&slot.text)
        };
        poe2_core::models::HudCraftModRow {
            slot_tag,
            is_prefix,
            text,
            tier: if slot.empty { String::new() } else { slot.tier.clone() },
            empty: slot.empty,
            fractured: slot.fractured,
            desecrated: slot.desecrated,
            crafted: slot.crafted,
            is_target,
            is_fill,
            is_unveil,
            is_random_candidate,
        }
    };

    // P1-3: Normal bases render compact single-column pedestal (0 mod rows); Magic renders 1P / 1S only.
    let mut mod_rows: Vec<poe2_core::models::HudCraftModRow> = Vec::with_capacity(6);
    if !rarity.eq_ignore_ascii_case("normal") {
        let cap = if rarity.eq_ignore_ascii_case("magic") {
            1
        } else {
            3
        };
        for (idx, slot) in report.visual_slots.prefixes.iter().take(cap).enumerate() {
            mod_rows.push(build_mod_row(format!("P{}", idx + 1), true, slot));
        }
        for (idx, slot) in report.visual_slots.suffixes.iter().take(cap).enumerate() {
            mod_rows.push(build_mod_row(format!("S{}", idx + 1), false, slot));
        }
    }

    let warning_short = if let Some(ref reason) = lock_reason {
        Some(format!("{reason} · LOCKED"))
    } else {
        report
            .warnings
            .iter()
            .find(|w| w.contains("DO NOT"))
            .map(|w| w.chars().take(34).collect())
    };

    // P0-4: Honest market confidence & live surface staleness metadata
    let (valuation_source, surface_age_secs, live_comps_count, live_comps_min_d, live_comps_max_d) =
        if let Some(mm) = market_meta {
            let src = if mm.valuation_source.is_empty() {
                if report.engine.contains("Live Trade2 Surface") {
                    "LiveSurface".to_string()
                } else {
                    "GbdtFallback".to_string()
                }
            } else {
                mm.valuation_source.clone()
            };
            (
                src,
                mm.surface_age_secs,
                mm.live_comps_count,
                mm.live_comps_min_d,
                mm.live_comps_max_d,
            )
        } else if report.engine.contains("Live Trade2 Surface") {
            ("LiveSurface".to_string(), None, report.local_k_comps as usize, None, None)
        } else {
            ("GbdtFallback".to_string(), None, 0, None, None)
        };

    let unveil_picks: Vec<String> = top
        .map(|m| {
            m.unveil_picks
                .iter()
                .map(|p| format!("{} ({})", p.label, fmt_hud_craft_val(p.ev_d, cpd)))
                .collect()
        })
        .unwrap_or_default();
    let unveil_pick_hint = top.and_then(|m| m.unveil_pick_hint.clone());

    let craft_hud = poe2_core::models::HudCraftCard {
        item_name: item_title.clone(),
        base_type: report.base_type.clone(),
        slot_key: report.slot_key.clone(),
        p_filled,
        p_max,
        s_filled,
        s_max,
        target_is_prefix,
        target_is_fill,
        target_mod_text,
        comp_confidence,
        local_k_comps: report.local_k_comps,
        omen_icon_name,
        omen_icon_names,
        currency_icon_name,
        move_name,
        move_subline,
        net_is_div: net_str.ends_with('d'),
        net_positive: net_d >= 0.0,
        net_str,
        ev_is_div: ev_str.ends_with('d'),
        ev_str,
        cost_is_div: cost_str.ends_with('d'),
        cost_str,
        list_price,
        list_is_div,
        is_stop,
        vendor_for_gold: report.vendor_for_gold,
        runner_up_name,
        runner_up_icon_name,
        runner_up_net,
        runner_up_is_div,
        runner_up2_name,
        runner_up2_icon_name,
        runner_up2_net,
        mod_rows,
        warning_short,
        hit_miss_line,
        is_high_variance,
        cliff_tip,
        is_jackpot,
        valuation_source,
        surface_age_secs,
        live_comps_count,
        live_comps_min_d,
        live_comps_max_d,
        lock_reason,
        rarity,
        echo_callout,
        echo_recommended,
        unveil_picks,
        unveil_pick_hint,
        listed_ask_div,
        snipe_badge,
        snipe_tier,
        min_net_note,
    };

    poe2_core::models::HudUpgradeCard {
        anchor_x,
        anchor_y,
        verdict: poe2_core::models::UpgradeVerdict::PriceCheck,
        slot: slot_hdr,
        item_title,
        build_name: subtitle_rhs,
        dps_pct: 0.0,
        ehp_pct: 0.0,
        life_delta: 0.0,
        es_delta: 0.0,
        spirit_delta: 0.0,
        red_flags: extra_lines,
        elapsed_ms: report.elapsed_ms.round().max(0.0) as u64,
        price_headline: Some(headline),
        price_detail: Some(detail),
        craft_hud: Some(craft_hud),
    }
}

/// Abbreviate verbose PoE2 modifier lines cleanly so the 28-char Direct2D HUD affix column
/// never clips distinct mods ambiguously (e.g. Minion Crit Chance vs Minion Crit Damage Bonus).
pub(crate) fn abbreviate_hud_mod_text(raw: &str) -> String {
    let trimmed = raw.trim();
    let low = trimmed.to_ascii_lowercase();
    if low.starts_with("minions ") {
        let num = trimmed
            .split(|c: char| !c.is_ascii_digit() && c != '.' && c != '+')
            .find(|tok| tok.chars().any(|c| c.is_ascii_digit()))
            .unwrap_or("")
            .trim_start_matches('+');
        if !num.is_empty() {
            if low.contains("critical hit chance") || low.contains("critical strike chance") {
                return format!("Minions +{num}% Crit Chance");
            }
            if low.contains("critical damage bonus") || low.contains("critical strike multiplier") {
                return format!("Minions +{num}% Crit Dmg");
            }
            if low.contains("attack and cast speed") {
                return format!("Minions +{num}% Atk/Cast Spd");
            }
            if low.contains("maximum life") && low.contains("energy shield") {
                return format!("Minions +{num}% Life as ES");
            }
            if low.contains("maximum life") {
                return format!("Minions +{num}% Max Life");
            }
            if low.contains("all elemental resistances") {
                return format!("Minions +{num}% All Ele Res");
            }
            if low.contains("increased damage") && low.contains("recently") {
                return format!("Minions +{num}% Dmg (Hit)");
            }
            if low.contains("increased damage") {
                return format!("Minions +{num}% Damage");
            }
        }
    }
    let mut s = trimmed.to_string();
    for (from, to) in [
        ("increased Rarity of Items found", "Rarity"),
        ("increased Movement Speed", "Move Speed"),
        ("increased effect of Socketed Augment Items", "Augment Eff"),
        ("increased effect of Socketed Augments", "Augment Eff"),
        ("increased Reservation Efficiency of Skills", "Res Efficiency"),
        ("to Maximum Quality", "Max Quality"),
        ("to Level of all Minion Skills", "Minion Skills"),
        ("to Level of all Spell Skills", "Spell Skills"),
        ("to Level of all Melee Skills", "Melee Skills"),
        ("to Level of all Projectile Skills", "Proj Skills"),
        ("to Level of all Attack Skills", "Attack Skills"),
        ("to maximum Energy Shield", "Max ES"),
        ("increased Energy Shield", "Inc ES"),
        ("to maximum Life", "Max Life"),
        ("to maximum Mana", "Max Mana"),
        ("to Fire Resistance", "Fire Res"),
        ("to Cold Resistance", "Cold Res"),
        ("to Lightning Resistance", "Light Res"),
        ("to Chaos Resistance", "Chaos Res"),
        ("to all Elemental Resistances", "All Ele Res"),
        ("to Evasion Rating", "Evasion"),
        ("increased Cast Speed", "Cast Speed"),
        ("increased Attack Speed", "Attack Speed"),
    ] {
        if s.contains(from) {
            s = s.replace(from, to);
        }
    }
    s.chars().take(28).collect()
}

/// Resolve which item text `F8` Unveil rescan should evaluate without ever silently falling
/// back to a stale item when the clipboard currently holds a different (non-veiled) PoE2 item.
pub(crate) fn select_f8_unveil_item_text(
    clipboard_text: Option<&str>,
    last_craft_lab_text: Option<&str>,
) -> Option<String> {
    if let Some(clip) = clipboard_text {
        let trimmed = clip.trim();
        if !trimmed.is_empty()
            && (is_poe2_clipboard_item(trimmed) || trimmed.contains("Rarity:"))
        {
            if poe2_craft_solver::has_unrevealed_veil(trimmed) {
                return Some(trimmed.to_string());
            }
            // Clipboard holds a valid PoE2 item with no unrevealed veil (e.g. already unveiled
            // or a different item) — never silently fall back to stale `last_raw_text`!
            return None;
        }
    }
    last_craft_lab_text
        .map(str::trim)
        .filter(|t| !t.is_empty() && poe2_craft_solver::has_unrevealed_veil(t))
        .map(str::to_string)
}

/// Compute screen-space click-exemption rectangles covering BOTH the active Well of Souls /
/// Reforging Bench modal (choice boxes, CONFIRM, and `⟳ Echoes Reroll` button) AND the rendered
/// Unveil Advisor HUD card, so clicking inside the modal mid-decision never dismisses the HUD.
#[cfg(windows)]
pub(crate) fn compute_unveil_exempt_rects(
    client_box: poe2_core::models::PixelBox,
    ucard: &poe2_core::models::HudUnveilCard,
) -> [poe2_core::models::PixelBox; 2] {
    let view = poe2_core::models::GameView::new(client_box.width, client_box.height);
    let s = view.scale;

    let modal_rect = if let Some(rx) = ucard.modal_right_x {
        let left = (client_box.x + rx - (780.0 * s).round() as i32).max(client_box.x);
        let right = (client_box.x + rx + (24.0 * s).round() as i32)
            .min(client_box.x + client_box.width);
        let (top, bot) = if let (Some(&first_y), Some(&last_y)) =
            (ucard.choice_y_centers.first(), ucard.choice_y_centers.last())
        {
            let t = (client_box.y + first_y - (360.0 * s).round() as i32).max(client_box.y);
            let b = (client_box.y + last_y + (220.0 * s).round() as i32)
                .min(client_box.y + client_box.height);
            (t, b)
        } else {
            let t = client_box.y + ((client_box.height as f64) * 0.08).round() as i32;
            let b = client_box.y + ((client_box.height as f64) * 0.90).round() as i32;
            (t, b)
        };
        poe2_core::models::PixelBox::new(left, top, (right - left).max(1), (bot - top).max(1))
    } else {
        center_unveil_crop_box(client_box)
    };

    let card_local = poe2_win::overlay::win::compute_unveil_card_rect(
        ucard,
        client_box.width as f32,
        client_box.height as f32,
        s as f32,
    );
    let card_rect = poe2_core::models::PixelBox::new(
        client_box.x + card_local.left.floor() as i32,
        client_box.y + card_local.top.floor() as i32,
        card_local.width().ceil().max(1.0) as i32,
        card_local.height().ceil().max(1.0) as i32,
    );

    [modal_rect, card_rect]
}

/// Compute the playfield-aware capture rectangle covering BOTH possible PoE2 Well of Souls /
/// Reforging Bench modal positions:
/// - Left-center (`x ≈ 35%` of the 16:9 playfield) when the Inventory panel is open on the right.
/// - Dead-center (`x = 50%` of the 16:9 playfield) when Inventory is closed.
///
/// Works identically across 1080p, 1440p, 4K, and ultrawide (21:9 / 32:9) monitors via `GameView`
/// (`crop_left`). Runs strictly on manual `Ctrl+C` (veiled items only) or `F8`.
pub(crate) fn center_unveil_crop_box(
    client: poe2_core::models::PixelBox,
) -> poe2_core::models::PixelBox {
    let view = poe2_core::models::GameView::new(client.width, client.height);
    let pf_x = client.x + view.crop_left;
    let pf_w = (client.width - view.crop_left * 2).max(1);
    let pf_h = client.height.max(1);

    let x0 = (pf_x + ((pf_w as f64) * 0.10).round() as i32).max(client.x);
    let x1 = (pf_x + ((pf_w as f64) * 0.78).round() as i32).min(client.x + client.width);
    let y0 = (client.y + ((pf_h as f64) * 0.06).round() as i32).max(client.y);
    let y1 = (client.y + ((pf_h as f64) * 0.90).round() as i32).min(client.y + client.height);

    poe2_core::models::PixelBox {
        x: x0,
        y: y0,
        width: (x1 - x0).max(1),
        height: (y1 - y0).max(1),
    }
}

/// Returns `true` when the active HUD should auto-clear because PoE2 lost visibility/focus.
/// When `keep_overlay_visible_when_unfocused` is `true` (multi-monitor Alt+Tab ergonomics),
/// focus loss alone does NOT clear the HUD (PoE2 exit/minimize still clears via `current_win == None`,
/// and `Esc`, movement, or zone change still clear immediately).
pub(crate) fn should_clear_hud_for_focus_loss(
    visible_unobstructed: bool,
    keep_overlay_visible_when_unfocused: bool,
) -> bool {
    !visible_unobstructed && !keep_overlay_visible_when_unfocused
}

/// Compute the playfield-aware capture rectangle for PoE2 Expedition "Runeshape Combinations"
/// & Remnant panels (covers full active playfield while trimming ultrawide pillarbox margins).
pub(crate) fn expedition_crop_box(
    client: poe2_core::models::PixelBox,
) -> poe2_core::models::PixelBox {
    let view = poe2_core::models::GameView::new(client.width, client.height);
    let pf_x = client.x + view.crop_left;
    let pf_w = (client.width - view.crop_left * 2).max(1);
    let pf_h = client.height.max(1);
    poe2_core::models::PixelBox {
        x: pf_x.max(client.x),
        y: client.y,
        width: pf_w.min(client.width).max(1),
        height: pf_h,
    }
}

/// Single manual region-capture helper shared by Well of Souls Unveil and Expedition Runeshape
/// OCR (hides our HUD from capture for ~30ms via `WDA_EXCLUDEFROMCAPTURE` when visible).
fn capture_region_excluding_hud<'a>(
    crop_box: poe2_core::models::PixelBox,
    capturer: &'a mut poe2_win::capture::win::GdiCapturer,
    hud: Option<&poe2_win::overlay::win::CompositionHud>,
    hud_visible: bool,
) -> anyhow::Result<&'a poe2_cv::ImageBgr> {
    if hud_visible
        && let Some(h) = hud
    {
        h.set_capture_visible(false);
        std::thread::sleep(Duration::from_millis(30));
    }
    let captured = capturer.capture(crop_box);
    if hud_visible
        && let Some(h) = hud
    {
        h.set_capture_visible(true);
    }
    captured
}

/// Capture the active playfield (cleanly excluding our HUD via `WDA_EXCLUDEFROMCAPTURE`), run
/// positioned WinRT OCR, and build an [`poe2_core::models::ExpeditionOverlayCard`] if PoE2's
/// Expedition "Runeshape Combinations" / Remnant panel is visible. Invoked strictly on manual `F8`.
pub(crate) fn capture_and_build_expedition_card(
    client_box: poe2_core::models::PixelBox,
    capturer: &mut poe2_win::capture::win::GdiCapturer,
    ocr: &WinRtOcr,
    hud: Option<&poe2_win::overlay::win::CompositionHud>,
    hud_visible: bool,
    price_book: &poe2_core::market::PriceBook,
    t0: Instant,
) -> Option<poe2_core::models::ExpeditionOverlayCard> {
    let crop_box = expedition_crop_box(client_box);
    let frame = match capture_region_excluding_hud(crop_box, capturer, hud, hud_visible) {
        Ok(f) => f,
        Err(e) => {
            tracing::warn!(error = %e, crop = ?crop_box, "expedition panel capture failed");
            return None;
        }
    };
    let offset_x = crop_box.x - client_box.x;
    let offset_y = crop_box.y - client_box.y;
    scan_frame_and_build_expedition_card(frame, (offset_x, offset_y), ocr, price_book, t0)
}

/// Run positioned WinRT OCR on a captured playfield frame and parse Expedition Runeshape rewards.
pub(crate) fn scan_frame_and_build_expedition_card(
    frame: &poe2_cv::ImageBgr,
    crop_offset: (i32, i32),
    ocr: &WinRtOcr,
    price_book: &poe2_core::market::PriceBook,
    t0: Instant,
) -> Option<poe2_core::models::ExpeditionOverlayCard> {
    let raw_lines = match ocr.recognize_positioned_lines(frame) {
        Ok(lines) => lines,
        Err(e) => {
            tracing::warn!(error = %e, "expedition WinRT OCR failed");
            return None;
        }
    };
    let lines: Vec<(String, poe2_core::models::PixelBox)> = raw_lines
        .into_iter()
        .map(|l| {
            let b = poe2_core::models::PixelBox::new(
                crop_offset.0 + l.x.round() as i32,
                crop_offset.1 + l.y.round() as i32,
                l.w.round().max(1.0) as i32,
                l.h.round().max(1.0) as i32,
            );
            (l.text, b)
        })
        .collect();
    let mut card = poe2_core::expedition::parse_and_price_expedition_ocr(
        &lines,
        price_book,
        price_book.chaos_per_div,
        price_book.ex_per_div,
    )?;
    card.elapsed_ms = t0.elapsed().as_millis() as u64;
    tracing::info!(
        title = %card.title,
        rows = card.rows.len(),
        best_value_div = card.best_value_div,
        elapsed_ms = card.elapsed_ms,
        "parsed Expedition Runeshape prices via F8"
    );
    Some(card)
}

/// Capture the Well of Souls / Reforging Bench modal region (cleanly excluding our HUD via
/// `WDA_EXCLUDEFROMCAPTURE`), run positioned WinRT OCR, and build a top-to-bottom ordered
/// [`HudUnveilCard`]. Invoked strictly on manual `Ctrl+C` (veiled items) or `F8`.
#[allow(clippy::too_many_arguments)]
pub(crate) fn capture_and_build_unveil_card(
    client_box: poe2_core::models::PixelBox,
    item_text: &str,
    capturer: &mut poe2_win::capture::win::GdiCapturer,
    ocr: &WinRtOcr,
    hud: Option<&poe2_win::overlay::win::CompositionHud>,
    hud_visible: bool,
    state_dir: &Path,
    data_dir: &Path,
    league: &str,
    price_book: &poe2_core::market::PriceBook,
    gbdt_bank_cache: &mut Option<(PathBuf, std::time::SystemTime, GbdtBank)>,
    poe2db_cache: &mut Option<(PathBuf, std::time::SystemTime, Poe2Db)>,
    unveil_surface_cache: &mut std::collections::HashMap<
        PathBuf,
        (
            std::time::SystemTime,
            poe2_merchant::live_surface::LiveSurfaceValuator,
        ),
    >,
    t0: Instant,
) -> Option<poe2_core::models::HudUnveilCard> {
    let crop_box = center_unveil_crop_box(client_box);
    let frame = match capture_region_excluding_hud(crop_box, capturer, hud, hud_visible) {
        Ok(f) => f,
        Err(e) => {
            tracing::warn!(error = %e, crop = ?crop_box, "unveil modal capture failed");
            return None;
        }
    };
    let offset_x = crop_box.x - client_box.x;
    let offset_y = crop_box.y - client_box.y;
    scan_frame_and_build_unveil_card(
        frame,
        (offset_x, offset_y),
        item_text,
        ocr,
        state_dir,
        data_dir,
        league,
        price_book,
        gbdt_bank_cache,
        poe2db_cache,
        unveil_surface_cache,
        t0,
    )
}

/// Run positioned WinRT OCR on a captured modal frame, extract the 2–3 unveil/forgemark choices,
/// evaluate them through the active valuator (LiveSurface / GBDT) + `poe2db` tier lookup +
/// exact best-of-3 Echoes reroll EV, and build a top-to-bottom ordered [`HudUnveilCard`].
#[allow(clippy::too_many_arguments)]
pub(crate) fn scan_frame_and_build_unveil_card(
    frame: &poe2_cv::ImageBgr,
    crop_offset: (i32, i32),
    item_text: &str,
    ocr: &WinRtOcr,
    state_dir: &Path,
    data_dir: &Path,
    league: &str,
    price_book: &poe2_core::market::PriceBook,
    gbdt_bank_cache: &mut Option<(PathBuf, std::time::SystemTime, GbdtBank)>,
    poe2db_cache: &mut Option<(PathBuf, std::time::SystemTime, Poe2Db)>,
    unveil_surface_cache: &mut std::collections::HashMap<
        PathBuf,
        (
            std::time::SystemTime,
            poe2_merchant::live_surface::LiveSurfaceValuator,
        ),
    >,
    t0: Instant,
) -> Option<poe2_core::models::HudUnveilCard> {
    let raw_lines = match ocr.recognize_positioned_lines(frame) {
        Ok(lines) => lines,
        Err(e) => {
            tracing::warn!(error = %e, "unveil WinRT OCR failed");
            return None;
        }
    };
    let positioned: Vec<poe2_craft_solver::OcrTextLine> = raw_lines
        .iter()
        .map(|l| poe2_craft_solver::OcrTextLine {
            text: l.text.clone(),
            x: l.x,
            y: l.y,
            w: l.w,
            h: l.h,
        })
        .collect();
    let plain: Vec<String> = raw_lines.into_iter().map(|l| l.text).collect();

    let (choices, modal_right_x, choice_y_centers) =
        if let Some(layout) = poe2_craft_solver::unveil::parse_well_of_souls_ocr_positioned_with_layout(
            &positioned,
            frame.width as f32,
            frame.height as f32,
        ) {
            let rx = crop_offset.0 + layout.modal_right_x.round() as i32;
            let ys = layout
                .choice_y_centers
                .into_iter()
                .map(|y| crop_offset.1 + y.round() as i32)
                .collect();
            (layout.choices, Some(rx), ys)
        } else if let Some(fallback_choices) = poe2_craft_solver::parse_well_of_souls_ocr(&plain) {
            (fallback_choices, None, Vec::new())
        } else {
            tracing::debug!(
                ocr_lines = plain.len(),
                frame_w = frame.width,
                frame_h = frame.height,
                "unveil OCR did not detect Well of Souls / Reforging modal choices"
            );
            return None;
        };

    let detected_modal = poe2_craft_solver::detect_reveal_modal_kind(&plain);
    let gbdt = load_gbdt_bank_cached(state_dir, data_dir, league, gbdt_bank_cache);
    let poe2db = load_poe2db_cached(state_dir, data_dir, league, poe2db_cache);
    let empty_db = Poe2Db::empty();
    let db_ref = poe2db.unwrap_or(&empty_db);
    let sprices = crate::craft_lab_worker::solver_prices_from_book(price_book);
    let cpd = sprices.cpd.max(1.0);
    let league_dir = league_state_dir(state_dir, league);

    let surface_val: Option<&dyn poe2_craft_solver::LeafValuator> =
        poe2_craft_solver::parse_poe2_item(item_text, db_ref)
            .ok()
            .and_then(|parsed| {
                let (_, meta) = poe2_craft_solver::state_from_parsed(&parsed);
                let sp = poe2_merchant::live_surface_path(&league_dir, &parsed.slot_key);
                let val = crate::craft_lab_worker::load_live_surface_valuator_cached(
                    &sp,
                    unveil_surface_cache,
                )?;
                if val.covers_item(&meta) {
                    Some(val as &dyn poe2_craft_solver::LeafValuator)
                } else {
                    None
                }
            });

    let mut urep = match poe2_craft_solver::rank_unveil_choices_with_valuator(
        item_text,
        &choices,
        gbdt,
        surface_val,
        db_ref,
        &sprices,
    ) {
        Ok(r) => r,
        Err(e) => {
            tracing::warn!(error = %e, choices = ?choices, "unveil choice ranking failed");
            return None;
        }
    };

    // Keep HUD rows in exact top-to-bottom on-screen box order (#1, #2, #3 matching in-game boxes!)
    urep.choices.sort_by_key(|c| c.index);

    let modal_title = match detected_modal {
        poe2_craft_solver::RevealModalKind::ReforgingBench => "REFORGING BENCH",
        poe2_craft_solver::RevealModalKind::WellOfSouls => "WELL OF SOULS",
        poe2_craft_solver::RevealModalKind::Unknown => {
            if urep.is_forgemark_reveal {
                "REFORGING BENCH"
            } else {
                "WELL OF SOULS"
            }
        }
    }
    .to_string();

    let hud_choices: Vec<poe2_core::models::HudUnveilChoice> = urep
        .choices
        .into_iter()
        .map(|c| {
            let delta_label = if c.delta_vs_second_div >= 0.0 {
                format!("+{}", fmt_hud_craft_val(c.delta_vs_second_div, cpd))
            } else {
                format!("-{}", fmt_hud_craft_val(c.delta_vs_second_div.abs(), cpd))
            };
            poe2_core::models::HudUnveilChoice {
                box_index: c.index + 1,
                rank: c.rank,
                is_best: c.is_best,
                tier_label: c.tier_label,
                mod_side: c.mod_side,
                mod_text: c.mod_text,
                list_price: poe2_craft_solver::format_unveil_value_div(c.sell_div, cpd),
                sell_div: c.sell_div,
                mdp_ev_div: c.mdp_ev_div,
                delta_label,
                ev_div: c.ev_div,
            }
        })
        .collect();

    let top_pick = hud_choices
        .iter()
        .find(|c| c.is_best)
        .map(|c| {
            format!(
                "#{} [{}] {} ({})",
                c.box_index,
                c.tier_label,
                c.mod_text.replace('\n', " / "),
                c.list_price
            )
        })
        .unwrap_or_else(|| "none".to_string());
    let elapsed_ms = t0.elapsed().as_millis() as u64;
    tracing::info!(
        modal = %modal_title,
        detected_modal = ?detected_modal,
        slot = %urep.slot_key,
        ilvl = urep.ilvl,
        ocr_choices = ?choices,
        top_pick = %top_pick,
        reroll_ev_div = urep.reroll_ev_div,
        recommend_reroll = urep.recommend_reroll,
        elapsed_ms,
        "ranked unveil modal choices"
    );

    Some(poe2_core::models::HudUnveilCard {
        modal_title,
        item_name: urep.item_name,
        base_type: urep.base_type,
        slot_key: urep.slot_key,
        ilvl: urep.ilvl,
        reroll_ev_div: urep.reroll_ev_div,
        recommend_reroll: urep.recommend_reroll,
        verdict_banner: urep.verdict_banner,
        choices: hud_choices,
        elapsed_ms,
        modal_right_x,
        choice_y_centers,
    })
}

pub(crate) fn load_gbdt_bank_cached<'a>(
    state_dir: &Path,
    data_dir: &Path,
    league: &str,
    cache: &'a mut Option<(PathBuf, std::time::SystemTime, GbdtBank)>,
) -> Option<&'a GbdtBank> {
    let candidates = [
        league_state_dir(state_dir, league).join("eval_trees_1_0.bin"),
        state_dir.join("eval_trees_1_0.bin"),
        data_dir.join("eval_trees_1_0.bin"),
    ];
    let path = candidates.into_iter().find(|p| p.is_file())?;
    let mtime = std::fs::metadata(&path).ok()?.modified().ok()?;
    let needs_reload = match cache {
        Some((p, t, _)) => p != &path || *t != mtime,
        None => true,
    };
    if needs_reload {
        let bank = GbdtBank::load_from_file(&path).ok()?;
        tracing::info!(
            slots = bank.loaded_slot_count(),
            path = %path.display(),
            "loaded local PoE2 1.0 eval_trees_1_0.bin GBDT bank"
        );
        *cache = Some((path, mtime, bank));
    }
    cache.as_ref().map(|(_, _, b)| b)
}

pub(crate) fn load_poe2db_cached<'a>(
    state_dir: &Path,
    data_dir: &Path,
    league: &str,
    cache: &'a mut Option<(PathBuf, std::time::SystemTime, Poe2Db)>,
) -> Option<&'a Poe2Db> {
    let candidates = [
        league_state_dir(state_dir, league).join("poe2db_1_0.json"),
        state_dir.join("poe2db_1_0.json"),
        data_dir.join("poe2db_1_0.json"),
    ];
    let path = candidates.into_iter().find(|p| p.is_file())?;
    let mtime = std::fs::metadata(&path).ok()?.modified().ok()?;
    let needs_reload = match cache {
        Some((p, t, _)) => p != &path || *t != mtime,
        None => true,
    };
    if needs_reload {
        let db = Poe2Db::load_from_file(&path).ok()?;
        tracing::info!(
            slots = db.slot_count(),
            path = %path.display(),
            "loaded local PoE2 1.0 poe2db_1_0.json"
        );
        *cache = Some((path, mtime, db));
    }
    cache.as_ref().map(|(_, _, db)| db)
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn build_instant_price_card(
    raw_text: &str,
    item: &poe2_core::rare::ClipboardItem,
    book: Option<&CraftPriceBook>,
    comps: Option<&MarketCompBook>,
    bank: Option<&GbdtBank>,
    poe2db: Option<&Poe2Db>,
    chaos_per_div: f64,
    anchor_x: i32,
    anchor_y: i32,
) -> Option<poe2_core::models::HudUpgradeCard> {
    let t0 = Instant::now();
    let title = if item.name.is_empty() {
        item.base_type.clone()
    } else {
        item.name.clone()
    };
    let rules: &[CraftPriceRule] = book.map(|b| b.rules.as_slice()).unwrap_or(&[]);
    let matched = evaluate_rare_price_unified(
        raw_text,
        item,
        rules,
        comps,
        bank,
        poe2db,
        chaos_per_div,
    );
    if let Some(m) = matched {
        return Some(poe2_core::models::HudUpgradeCard {
            anchor_x,
            anchor_y,
            verdict: poe2_core::models::UpgradeVerdict::PriceCheck,
            slot: m.features.slot,
            item_title: title,
            build_name: item.base_type.clone(),
            dps_pct: 0.0,
            ehp_pct: 0.0,
            life_delta: 0.0,
            es_delta: 0.0,
            spirit_delta: 0.0,
            red_flags: Vec::new(),
            elapsed_ms: t0.elapsed().as_millis() as u64,
            price_headline: Some(m.headline),
            price_detail: Some(m.detail),
            craft_hud: None,
        });
    }
    // For craftable gear slots with no rule or comp hit, still show parsed ES20 / Res / mod count if craft_prices.json exists
    let book = book?;
    let f = parse_item_features(item);
    let tracked = matches!(
        f.slot.as_str(),
        "Ring" | "Amulet" | "Belt" | "Boots" | "Focus" | "Body Armour" | "Helmet" | "Gloves"
    );
    if !tracked || book.rules.is_empty() {
        return None;
    }
    let summary = f.summary_line();
    Some(poe2_core::models::HudUpgradeCard {
        anchor_x,
        anchor_y,
        verdict: poe2_core::models::UpgradeVerdict::PriceCheck,
        slot: f.slot,
        item_title: title,
        build_name: item.base_type.clone(),
        dps_pct: 0.0,
        ehp_pct: 0.0,
        life_delta: 0.0,
        es_delta: 0.0,
        spirit_delta: 0.0,
        red_flags: Vec::new(),
        elapsed_ms: t0.elapsed().as_millis() as u64,
        price_headline: Some("BELOW GUIDE FLOOR (No rule match)".to_string()),
        price_detail: if summary.is_empty() { None } else { Some(summary) },
        craft_hud: None,
    })
}

/// Build a clean in-game `PriceCheck` HUD card for a `Rarity: Unique` item, showing the
/// `poe.ninja` floor, roll percentile (`HIGH-ROLL` badge when top-rolled or roll-sensitive),
/// and live roll-filtered Trade2 comps (`median`, `q25–q75`, `Reliability`) once available.
#[allow(clippy::too_many_arguments)]
pub(crate) fn build_unique_price_hud_card(
    roll: &poe2_merchant::UniqueRollReport,
    ninja_floor_div: Option<f64>,
    live_comps: Option<&poe2_merchant::LiveCompsResult>,
    fetching_live: bool,
    cpd: f64,
    anchor_x: i32,
    anchor_y: i32,
    elapsed_ms: u64,
) -> poe2_core::models::HudUpgradeCard {
    let eff_cpd = if cpd.is_finite() && cpd > 0.0 { cpd } else { 25.0 };
    let fmt_val = |div: f64| -> String {
        if div >= 1.0 {
            format!("{div:.1}d")
        } else if div > 0.0 {
            format!("{:.0}c", (div * eff_cpd).max(1.0))
        } else {
            "0c".to_string()
        }
    };

    let floor_str = ninja_floor_div
        .filter(|v| v.is_finite() && *v > 0.0)
        .map(fmt_val);

    let roll_tag = if roll.range_mod_count > 0 {
        if roll.is_high_roll {
            format!("HIGH-ROLL {:.0}%", roll.roll_pct)
        } else {
            format!("Roll {:.0}%", roll.roll_pct)
        }
    } else if roll.is_roll_sensitive_unique {
        "ROLL-SENSITIVE".to_string()
    } else {
        "UNIQUE".to_string()
    };

    let (headline, detail) = if let Some(lc) = live_comps {
        if let Some(med) = lc.median_div.or(lc.floor_div) {
            let range_str = match (lc.q25_div, lc.q75_div) {
                (Some(q25), Some(q75)) if q75 > q25 * 1.05 => {
                    format!(" ({}–{})", fmt_val(q25), fmt_val(q75))
                }
                _ => String::new(),
            };
            let hl = format!(
                "TRADE2 ROLLS: {}{} · {}",
                fmt_val(med),
                range_str,
                lc.reliability.as_str().to_ascii_uppercase()
            );
            let floor_part = floor_str
                .as_deref()
                .map(|f| format!(" · Floor {f}"))
                .unwrap_or_default();
            let det = format!(
                "{roll_tag} · {} live comps{floor_part}",
                lc.comp_count
            );
            (hl, det)
        } else {
            let floor_part = floor_str
                .as_deref()
                .map(|f| format!(" · Floor {f}"))
                .unwrap_or_default();
            (
                format!("0 EXACT ROLL COMPS{floor_part}"),
                format!("{roll_tag} · 1-of-1 / check Trade2"),
            )
        }
    } else if fetching_live {
        let floor_part = floor_str
            .as_deref()
            .map(|f| format!("Floor {f} · "))
            .unwrap_or_default();
        (
            format!("{floor_part}{roll_tag}"),
            "Checking live Trade2 roll comps...".to_string(),
        )
    } else if let Some(ref f) = floor_str {
        (
            format!("FLOOR {f} · {roll_tag}"),
            if roll.is_high_roll {
                "High-roll Unique — verify on Trade2 before selling at floor".to_string()
            } else {
                "poe.ninja Unique floor".to_string()
            },
        )
    } else {
        (
            format!("UNIQUE · {roll_tag}"),
            "No poe.ninja floor — check Trade2".to_string(),
        )
    };

    poe2_core::models::HudUpgradeCard {
        anchor_x,
        anchor_y,
        verdict: poe2_core::models::UpgradeVerdict::PriceCheck,
        slot: "Unique".to_string(),
        item_title: if roll.name.is_empty() {
            "Unique Item".to_string()
        } else {
            roll.name.clone()
        },
        build_name: roll.base_type.clone(),
        dps_pct: 0.0,
        ehp_pct: 0.0,
        life_delta: 0.0,
        es_delta: 0.0,
        spirit_delta: 0.0,
        red_flags: Vec::new(),
        elapsed_ms,
        price_headline: Some(headline),
        price_detail: Some(detail),
        craft_hud: None,
    }
}

/// Toggle `id` inside the per-league `reprice_sheet.json` `done_ids` array (and sync sidecar
/// `reprice_done.json` if present) atomically via `poe2_merchant`.
pub(crate) fn toggle_reprice_done_atomic(state_dir: &Path, league: &str, id: &str) -> Result<bool> {
    let sheet_path = poe2_merchant::reprice_sheet_path(state_dir, league);
    let added = poe2_merchant::toggle_sheet_done_atomic(&sheet_path, id)?;
    let done_path = poe2_merchant::reprice_done_path(state_dir, league);
    if done_path.is_file()
        && let Ok(mut done_state) = poe2_merchant::DoneState::load(&done_path)
    {
        let changed = if added {
            done_state.insert(id.to_string())
        } else {
            done_state.remove(id)
        };
        if changed {
            let _ = done_state.save_atomic(&done_path);
        }
    }
    Ok(added)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn toggle_reprice_done_persists_and_preserves_extra_fields() {
        let dir = std::env::temp_dir().join(format!(
            "poe2-ledger-test-reprice-done-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        let lg_dir = league_state_dir(&dir, "Test League");
        std::fs::create_dir_all(&lg_dir).unwrap();
        let path = poe2_core::reprice::reprice_sheet_path(&dir, "Test League");
        std::fs::write(
            &path,
            r#"{"at_utc":"2026-12-18T00:00:00Z","extra_meta":42,"items":[],"done_ids":[]}"#,
        )
        .unwrap();

        assert!(toggle_reprice_done_atomic(&dir, "Test League", "item-abc").unwrap());
        let loaded = poe2_core::reprice::load_reprice_sheet(&dir, "Test League").unwrap();
        assert_eq!(loaded.done_ids, vec!["item-abc".to_string()]);
        let raw_after = std::fs::read_to_string(&path).unwrap();
        assert!(raw_after.contains("\"extra_meta\": 42"));

        assert!(!toggle_reprice_done_atomic(&dir, "Test League", "item-abc").unwrap());
        let loaded2 = poe2_core::reprice::load_reprice_sheet(&dir, "Test League").unwrap();
        assert!(loaded2.done_ids.is_empty());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn build_craft_solver_hud_card_populates_odds_cliff_jackpot_and_runner_ups() {
        let m1 = poe2_craft_solver::RankedMove {
            action: "Omen of Dextral Annulment + Orb of Annulment".to_string(),
            short_name: "Dextral Annul".to_string(),
            kind: "ANNUL_S".to_string(),
            badge: "HIGH EV".to_string(),
            ev_d: 44.0,
            floor_ev_d: Some(38.0),
            cost_d: 1.5,
            gain_d: 14.5,
            exp_total_spend_d: Some(1.5),
            std_d: Some(12.0),
            target_slot_id: "S2".to_string(),
            target_mod_text: "Low Life Regen".to_string(),
            target_mode: "strip".to_string(),
            next_step_short: "Exalt Suffix".to_string(),
            outcomes: vec![
                poe2_craft_solver::ActionOutcome {
                    label: "Strips dead suffix".to_string(),
                    prob: 0.52,
                    es_proj: 396,
                    ev_from_here_d: 50.0,
                    next_best: "Exalt Suffix".to_string(),
                    next_steps: vec!["Exalt Suffix".to_string()],
                    removed_mod: None,
                    added_mod: None,
                },
                poe2_craft_solver::ActionOutcome {
                    label: "Strips T1 Res".to_string(),
                    prob: 0.48,
                    es_proj: 396,
                    ev_from_here_d: 16.0,
                    next_best: "STOP".to_string(),
                    next_steps: vec!["Sell As-Is".to_string()],
                    removed_mod: None,
                    added_mod: None,
                },
            ],
            unveil_picks: Vec::new(),
            unveil_pick_hint: None,
        };
        let m2 = poe2_craft_solver::RankedMove {
            action: "Preserved Rib + Omen of Dextral Necromancy".to_string(),
            short_name: "Dextral Rib".to_string(),
            kind: "DESEC_S".to_string(),
            badge: "SAFE".to_string(),
            ev_d: 33.0,
            floor_ev_d: None,
            cost_d: 0.4,
            gain_d: 4.6,
            exp_total_spend_d: None,
            std_d: None,
            target_slot_id: String::new(),
            target_mod_text: String::new(),
            target_mode: String::new(),
            next_step_short: String::new(),
            outcomes: Vec::new(),
            unveil_picks: Vec::new(),
            unveil_pick_hint: None,
        };
        let m3 = poe2_craft_solver::RankedMove {
            action: "STOP".to_string(),
            short_name: "Sell As-Is".to_string(),
            kind: "STOP".to_string(),
            badge: "STOP".to_string(),
            ev_d: 28.0,
            floor_ev_d: None,
            cost_d: 0.0,
            gain_d: 0.0,
            exp_total_spend_d: None,
            std_d: None,
            target_slot_id: String::new(),
            target_mod_text: String::new(),
            target_mode: String::new(),
            next_step_short: String::new(),
            outcomes: Vec::new(),
            unveil_picks: Vec::new(),
            unveil_pick_hint: None,
        };
        let rep = SolveReport {
            engine: "Live Trade2 Surface".to_string(),
            item: "Dread Stride (Sekhema Sandals)".to_string(),
            item_name: "Dread Stride".to_string(),
            base_type: "Sekhema Sandals".to_string(),
            item_class: "Boots".to_string(),
            rarity: "Rare".to_string(),
            slot_key: "Boots (INT)".to_string(),
            slot_id: 0,
            ilvl: 82,
            quality: 20,
            sockets: 2,
            corrupted: false,
            lock_reason: None,
            slots: "3P / 2S".to_string(),
            visual_slots: Default::default(),
            chaos_per_div: 22.0,
            vendor_for_gold: false,
            projected_es_greater: 396,
            projected_es_perfect: 401,
            total_dps: 0.0,
            phys_dps: 0.0,
            ele_dps: 0.0,
            current_value_d: 28.0,
            current_floor_q30_d: 24.0,
            current_median_q50_d: 28.0,
            comp_confidence: poe2_craft_solver::CompConfidence::High,
            local_k_comps: 22,
            knn_median_div: Some(28.0),
            unk_poe2db_weights: 0,
            depth: 3,
            states_evaluated: 120,
            elapsed_ms: 8.5,
            warnings: Vec::new(),
            eval_attribution: Vec::new(),
            ranked_lines: vec![m1, m2, m3],
            mdp: None,
            listed_ask_div: None,
            listed_ask_label: None,
            min_net_skipped: None,
        };
        let card = build_craft_solver_hud_card(&rep, 22.0, 500, 500);
        let ch = card.craft_hud.expect("craft_hud present");
        // P0-1: AS-IS list_price MUST reflect current_value_d (28d), NEVER post-craft top.ev_d (44d)!
        assert_eq!(
            ch.list_price, "28d",
            "AS-IS list_price must reflect current_value_d (28d), not post-craft EV (44d)"
        );
        assert!(ch.is_jackpot, "top ev 44d >= 40d must trigger jackpot");
        assert_eq!(
            ch.hit_miss_line.as_deref(),
            Some("52% HIT -> 50d · 48% MISS -> 16d")
        );
        assert_eq!(
            ch.cliff_tip.as_deref(),
            Some("Q22% -> 403 ES (400+ cliff!)")
        );
        assert_eq!(ch.runner_up_name.as_deref(), Some("Dextral Rib"));
        assert_eq!(ch.runner_up2_name.as_deref(), Some("Sell As-Is"));
        assert!(ch.runner_up2_icon_name.is_some());
        assert_eq!(ch.runner_up2_net.as_deref(), Some("28d"));
    }

    #[test]
    fn build_craft_solver_hud_card_wave2c_2x_forgemark_echo_lock_and_stages() {
        let mk_slot = |id: &str, side: &str, num: u8, text: &str, empty: bool, veiled: bool, frac: bool| {
            poe2_craft_solver::VisualModSlot {
                id: id.into(),
                side: side.into(),
                slot_num: num,
                empty,
                text: text.into(),
                full_text: text.into(),
                tier: if empty { String::new() } else { "T3".into() },
                ilvl: 75,
                val: 0,
                status: if empty { "open" } else { "dead" }.into(),
                keep: false,
                fractured: frac,
                crafted: false,
                desecrated: veiled,
                veiled,
            }
        };
        let base_report = || SolveReport {
            engine: "Live Trade2 Surface".into(),
            item: "Test Item".into(),
            item_name: "Test Item".into(),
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
            slots: "3P / 2S".into(),
            visual_slots: poe2_craft_solver::VisualSlots {
                prefixes: vec![
                    mk_slot("P0", "P", 1, "35% MS", false, false, false),
                    mk_slot("P1", "P", 2, "+12 Mana", false, false, false),
                    mk_slot("P2", "P", 3, "+8 Life", false, false, false),
                ],
                suffixes: vec![
                    mk_slot("S0", "S", 1, "+42% Fire Res", false, false, true),
                    mk_slot("S1", "S", 2, "+10 Stun", false, false, false),
                    mk_slot("S2", "S", 3, "Open Slot", true, false, false),
                ],
                max_p: 3,
                max_s: 3,
            },
            chaos_per_div: 22.0,
            vendor_for_gold: false,
            projected_es_greater: 300,
            projected_es_perfect: 310,
            total_dps: 0.0,
            phys_dps: 0.0,
            ele_dps: 0.0,
            current_value_d: 10.0,
            current_floor_q30_d: 8.0,
            current_median_q50_d: 10.0,
            comp_confidence: poe2_craft_solver::CompConfidence::High,
            local_k_comps: 10,
            knn_median_div: Some(10.0),
            unk_poe2db_weights: 0,
            depth: 3,
            states_evaluated: 50,
            elapsed_ms: 4.0,
            warnings: Vec::new(),
            eval_attribution: Vec::new(),
            ranked_lines: Vec::new(),
            mdp: None,
            listed_ask_div: None,
            listed_ask_label: None,
            min_net_skipped: None,
        };

        // 1. Stacked 2x Forgemark highlights BOTH P2 & P3 rows + 1-indexed subline + strips "2x " for icon
        let mut rep_fm = base_report();
        rep_fm.ranked_lines.push(poe2_craft_solver::RankedMove {
            action: "2x Sanguine Iron (stack 2 veils -> Reveal)".into(),
            short_name: "2x Sanguine Iron".into(),
            kind: "HIDE_2X_P".into(),
            badge: "2x VEIL".into(),
            cost_d: 2.0,
            ev_d: 25.0,
            floor_ev_d: None,
            gain_d: 15.0,
            exp_total_spend_d: None,
            std_d: None,
            target_slot_id: "P1+P2".into(),
            target_mod_text: "+12 Mana + +8 Life".into(),
            target_mode: "remove".into(),
            next_step_short: "Reveal".into(),
            outcomes: Vec::new(),
            unveil_picks: Vec::new(),
            unveil_pick_hint: None,
        });
        let ch_fm = build_craft_solver_hud_card(&rep_fm, 22.0, 100, 100)
            .craft_hud
            .unwrap();
        assert_eq!(ch_fm.list_price, "10d");
        assert_eq!(ch_fm.move_name, "2× Sanguine Iron");
        assert_eq!(ch_fm.currency_icon_name.as_deref(), Some("Sanguine Iron"));
        assert_eq!(
            ch_fm.move_subline.as_deref(),
            Some("P2 + P3 · Reveal After Both")
        );
        let targeted: Vec<&str> = ch_fm
            .mod_rows
            .iter()
            .filter(|r| r.is_target)
            .map(|r| r.slot_tag.as_str())
            .collect();
        assert_eq!(targeted, vec!["P2", "P3"], "BOTH P2 and P3 must highlight on HIDE_2X_P");

        // 2. Unveil with Echo YES/NO callout + emerald is_unveil row
        let mut rep_unveil = base_report();
        rep_unveil.visual_slots.suffixes[1] = mk_slot("S1", "S", 2, "Desecrated Suffix", false, true, false);
        rep_unveil.ranked_lines = vec![
            poe2_craft_solver::RankedMove {
                action: "Unveil + Omen of Abyssal Echoes".into(),
                short_name: "Unveil + Abyssal Echoes".into(),
                kind: "UNVEIL_ECHO".into(),
                badge: "CHOOSE 1/3".into(),
                cost_d: 1.0,
                ev_d: 22.4,
                floor_ev_d: None,
                gain_d: 12.4,
                exp_total_spend_d: None,
                std_d: None,
                target_slot_id: "S1".into(),
                target_mod_text: "Desecrated mod (pick 1 of 3)".into(),
                target_mode: "unveil".into(),
                next_step_short: String::new(),
                outcomes: Vec::new(),
                unveil_picks: vec![
                    poe2_craft_solver::UnveilPickTarget {
                        label: "Chaos Res".into(),
                        ev_d: 28.0,
                        prob: 0.35,
                    },
                    poe2_craft_solver::UnveilPickTarget {
                        label: "Ele Res".into(),
                        ev_d: 24.0,
                        prob: 0.45,
                    },
                ],
                unveil_pick_hint: Some("PICK: Chaos Res (~28d) > Ele Res (~24d) · Reroll if miss".into()),
            },
            poe2_craft_solver::RankedMove {
                action: "Unveil (No Echo)".into(),
                short_name: "Unveil (No Echo)".into(),
                kind: "UNVEIL_NO_ECHO".into(),
                badge: "CHOOSE 1/3".into(),
                cost_d: 0.0,
                ev_d: 20.0,
                floor_ev_d: None,
                gain_d: 10.0,
                exp_total_spend_d: None,
                std_d: None,
                target_slot_id: "S1".into(),
                target_mod_text: "Desecrated mod (pick 1 of 3)".into(),
                target_mode: "unveil".into(),
                next_step_short: String::new(),
                outcomes: Vec::new(),
                unveil_picks: Vec::new(),
                unveil_pick_hint: None,
            },
        ];
        let ch_u = build_craft_solver_hud_card(&rep_unveil, 22.0, 100, 100)
            .craft_hud
            .unwrap();
        assert_eq!(ch_u.echo_recommended, Some(true));
        assert_eq!(
            ch_u.echo_callout.as_deref(),
            Some("ECHO BEFORE WELL: YES (+2.40d)")
        );
        assert_eq!(
            ch_u.unveil_pick_hint.as_deref(),
            Some("PICK: Chaos Res (~28d) > Ele Res (~24d) · Reroll if miss")
        );
        assert_eq!(ch_u.unveil_picks.len(), 2);
        let s2_row = ch_u.mod_rows.iter().find(|r| r.slot_tag == "S2").unwrap();
        assert!(s2_row.is_target && s2_row.is_unveil && !s2_row.is_fill);

        // 3. Sanctified lock_reason sets explicit SANCTIFIED · LOCKED pedestal cue
        let mut rep_lock = base_report();
        rep_lock.corrupted = true;
        rep_lock.lock_reason = Some("SANCTIFIED".into());
        let ch_lock = build_craft_solver_hud_card(&rep_lock, 22.0, 100, 100)
            .craft_hud
            .unwrap();
        assert_eq!(ch_lock.lock_reason.as_deref(), Some("SANCTIFIED"));
        assert_eq!(ch_lock.warning_short.as_deref(), Some("SANCTIFIED · LOCKED"));

        // 4. Normal base renders 0 mod_rows; Magic renders 1P/1S; RAND_S highlights only unfractured suffix
        let mut rep_norm = base_report();
        rep_norm.rarity = "Normal".into();
        let ch_norm = build_craft_solver_hud_card(&rep_norm, 22.0, 100, 100)
            .craft_hud
            .unwrap();
        assert!(ch_norm.mod_rows.is_empty(), "Normal base must use compact single-column pedestal");

        let mut rep_rand = base_report();
        rep_rand.ranked_lines.push(poe2_craft_solver::RankedMove {
            action: "Omen of Dextral Annulment + Orb of Annulment".into(),
            short_name: "Dextral Annul".into(),
            kind: "ANNUL_S".into(),
            badge: "STRIP".into(),
            cost_d: 0.5,
            ev_d: 14.0,
            floor_ev_d: None,
            gain_d: 4.0,
            exp_total_spend_d: None,
            std_d: None,
            target_slot_id: "RAND_S".into(),
            target_mod_text: "1 random Suffix".into(),
            target_mode: "random".into(),
            next_step_short: String::new(),
            outcomes: Vec::new(),
            unveil_picks: Vec::new(),
            unveil_pick_hint: None,
        });
        let ch_rand = build_craft_solver_hud_card(&rep_rand, 22.0, 100, 100)
            .craft_hud
            .unwrap();
        let rand_cands: Vec<&str> = ch_rand
            .mod_rows
            .iter()
            .filter(|r| r.is_random_candidate)
            .map(|r| r.slot_tag.as_str())
            .collect();
        // S1 is fractured, S2 is unfractured, S3 is empty -> only S2 is a random candidate!
        assert_eq!(rand_cands, vec!["S2"]);

        // 5. Hideout merchant Note: ~b/o snipe profit badge (BUY green / PASS red)
        let mut rep_buy = base_report();
        rep_buy.listed_ask_div = Some(5.0);
        rep_buy.listed_ask_label = Some("5d".into());
        rep_buy.ranked_lines.push(poe2_craft_solver::RankedMove {
            action: "Essence of Horror".into(),
            short_name: "Horror".into(),
            kind: "HORROR".into(),
            badge: "CRAFT".into(),
            cost_d: 0.4,
            ev_d: 24.8,
            floor_ev_d: None,
            gain_d: 14.8,
            exp_total_spend_d: None,
            std_d: None,
            target_slot_id: "S3".into(),
            target_mod_text: "Open Suffix".into(),
            target_mode: "add".into(),
            next_step_short: String::new(),
            outcomes: Vec::new(),
            unveil_picks: Vec::new(),
            unveil_pick_hint: None,
        });
        let ch_buy = build_craft_solver_hud_card(&rep_buy, 22.0, 100, 100)
            .craft_hud
            .unwrap();
        assert_eq!(ch_buy.snipe_badge.as_deref(), Some("BUY +19.8d (Ask 5d)"));
        assert_eq!(ch_buy.snipe_tier, Some(1));

        let mut rep_pass = base_report();
        rep_pass.current_value_d = 5.5;
        rep_pass.listed_ask_div = Some(9.0);
        rep_pass.listed_ask_label = Some("9d".into());
        let ch_pass = build_craft_solver_hud_card(&rep_pass, 22.0, 100, 100)
            .craft_hud
            .unwrap();
        assert_eq!(ch_pass.snipe_badge.as_deref(), Some("PASS -3.5d (Ask 9d)"));
        assert_eq!(ch_pass.snipe_tier, Some(-1));

        // 6. Min craft net profit threshold: +0.15d craft demoted at 1.0d min, +5.0d craft stays #1
        let mk_min_rep = |gain_d: f64| {
            let mut r = base_report();
            r.current_value_d = 2.0;
            r.current_floor_q30_d = 1.6;
            r.current_median_q50_d = 2.0;
            r.ranked_lines = vec![
                poe2_craft_solver::RankedMove {
                    action: "2x Incurable Hide".into(),
                    short_name: "2x Incurable Hide".into(),
                    kind: "HIDE_2X_P".into(),
                    badge: "2x VEIL".into(),
                    cost_d: 0.70,
                    ev_d: 2.0 + gain_d,
                    floor_ev_d: None,
                    gain_d,
                    exp_total_spend_d: None,
                    std_d: None,
                    target_slot_id: "P1+P2".into(),
                    target_mod_text: "+12 Mana + +8 Life".into(),
                    target_mode: "remove".into(),
                    next_step_short: "Reveal".into(),
                    outcomes: Vec::new(),
                    unveil_picks: Vec::new(),
                    unveil_pick_hint: None,
                },
                poe2_craft_solver::RankedMove {
                    action: "STOP".into(),
                    short_name: "Sell As-Is".into(),
                    kind: "STOP".into(),
                    badge: "DONE".into(),
                    cost_d: 0.0,
                    ev_d: 2.0,
                    floor_ev_d: None,
                    gain_d: 0.0,
                    exp_total_spend_d: None,
                    std_d: None,
                    target_slot_id: String::new(),
                    target_mod_text: String::new(),
                    target_mode: "none".into(),
                    next_step_short: String::new(),
                    outcomes: Vec::new(),
                    unveil_picks: Vec::new(),
                    unveil_pick_hint: None,
                },
            ];
            r
        };

        // 0.0d min -> +0.15d stays #1
        let mut r0 = mk_min_rep(0.15);
        r0.apply_min_craft_net_threshold(0.0);
        let ch0 = build_craft_solver_hud_card(&r0, 22.0, 100, 100).craft_hud.unwrap();
        assert!(!ch0.is_stop);
        assert_eq!(ch0.move_name, "2× Incurable Hide");
        assert!(ch0.min_net_note.is_none());

        // 1.0d min -> +0.15d demoted to #2, Sell As-Is promoted to #1 with crisp amber note
        let mut r1 = mk_min_rep(0.15);
        r1.listed_ask_div = Some(1.9);
        r1.listed_ask_label = Some("1.9d".into());
        assert!(r1.apply_min_craft_net_threshold(1.0));
        let ch1 = build_craft_solver_hud_card(&r1, 22.0, 100, 100).craft_hud.unwrap();
        assert!(ch1.is_stop);
        assert_eq!(ch1.move_name, "Sell As-Is");
        assert_eq!(ch1.runner_up_name.as_deref(), Some("2x Incurable Hide"));
        assert_eq!(
            ch1.move_subline.as_deref(),
            Some("Best craft +0.15d < 1.0d min")
        );
        assert_eq!(
            ch1.min_net_note.as_deref(),
            Some("Best craft +0.15d < 1.0d min (2x Incurable Hide)")
        );
        assert_ne!(ch1.snipe_tier, Some(1), "below min net must NOT emit green BUY badge");

        // 1.0d min -> +5.0d stays #1 untouched
        let mut r5 = mk_min_rep(5.0);
        assert!(!r5.apply_min_craft_net_threshold(1.0));
        let ch5 = build_craft_solver_hud_card(&r5, 22.0, 100, 100).craft_hud.unwrap();
        assert!(!ch5.is_stop);
        assert_eq!(ch5.move_name, "2× Incurable Hide");
        assert!(ch5.min_net_note.is_none());
    }

    #[test]
    fn f6_next_pending_reprice_tab_skips_hold_tabs_and_tracks_by_name() {
        use poe2_core::reprice::{RepriceItem, RepriceSheet};
        let mk = |id: &str, tab: &str, action: &str| RepriceItem {
            id: id.into(),
            name: id.into(),
            base: "Base".into(),
            tab: tab.into(),
            x: 0,
            y: 0,
            w: 1,
            h: 1,
            current_price: "10d".into(),
            new_price: "8d".into(),
            action: action.into(),
            age_hours: 1.0,
            reason: String::new(),
            inflation_bleed_pct: None,
        };
        let mut sheet = RepriceSheet {
            items: vec![
                mk("a", "Rings", "HOLD"),
                mk("b", "Boots", "CUT"),
                mk("c", "Gloves", "RAISE"),
            ],
            ..Default::default()
        };
        let (pending, first) = next_pending_reprice_tab(&sheet, None);
        assert_eq!(pending, vec!["Boots", "Gloves"]);
        assert_eq!(first, Some((0, "Boots".into())));

        // Even if Boots is marked done while open, F6 still advances to Gloves instead of skipping it!
        sheet.done_ids.push("b".into());
        let (pending2, second) = next_pending_reprice_tab(&sheet, Some("Boots"));
        assert_eq!(pending2, vec!["Gloves"]);
        assert_eq!(second, Some((0, "Gloves".into())));

        // Once Gloves is also finished, pending is empty -> banner triggers
        sheet.done_ids.push("c".into());
        let (pending3, third) = next_pending_reprice_tab(&sheet, Some("Gloves"));
        assert!(pending3.is_empty());
        assert_eq!(third, None);
    }

    #[test]
    fn trade2_sync_status_formats_429_as_calm_cached_cooldown_notice() {
        let dir = std::env::temp_dir().join(format!("poe2_ledger_cd_ui_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let rl_path = dir.join("trade2_rate_limit.json");

        poe2_merchant::record_pace(&rl_path, 605_000, Some(605));

        let err = anyhow::anyhow!(
            "Trade2 Wisdom-tab buyout scan failed: trade search rate limited (429), retry after 600s"
        );
        let msg = format_trade2_sync_status_error("Scan failed", &err, &rl_path);
        assert!(
            msg.starts_with("Trade2 cooling down (10m "),
            "expected calm cooldown notice with cached-sheet message, got: {msg}"
        );
        assert!(msg.contains("showing cached sheet"), "msg={msg}");
        assert!(!msg.to_ascii_lowercase().contains("failed"), "msg={msg}");

        let clean_path = dir.join("clean").join("clean_rl.json");
        let cfg_err = anyhow::anyhow!("Craft Stash account is not configured");
        let cfg_msg = format_trade2_sync_status_error("Scan failed", &cfg_err, &clean_path);
        assert!(cfg_msg.starts_with("Scan failed:"), "cfg_msg={cfg_msg}");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn hud_catalysing_exalt_surfaces_catalyst_name_and_minion_mods_abbreviate_uniquely() {
        // 1. short_action_name must surface exact Catalyst name for CATALYSE_P / CATALYSE_S
        let (short_flesh, _) = poe2_craft_solver::parser::short_action_name(
            "CATALYSE_P",
            "[NO Omen] Omen of Catalysing Exaltation + 20x Flesh Catalyst + Greater Exalted Orb (Prefix)",
        );
        assert_eq!(short_flesh, "Flesh Catalysing Exalt");
        let (short_chayula, _) = poe2_craft_solver::parser::short_action_name(
            "CATALYSE_S",
            "Dextral + Omen of Catalysing Exaltation + 20x Chayula's Catalyst + Perfect Exalted Orb (Suffix)",
        );
        assert_eq!(short_chayula, "Chayula's Catalysing Perf Exalt");

        // 2. HUD Craft Card builds move_name + move_subline with exact Catalyst instructions
        let mk_slot = |id: &str, side: &str, num: u8, text: &str, tier: &str, empty: bool| {
            poe2_craft_solver::VisualModSlot {
                id: id.into(),
                side: side.into(),
                slot_num: num,
                empty,
                text: text.into(),
                full_text: text.into(),
                tier: tier.into(),
                ilvl: 66,
                val: 0,
                status: if empty { "open" } else { "keep" }.into(),
                keep: !empty,
                fractured: false,
                crafted: false,
                desecrated: false,
                veiled: false,
            }
        };
        let rep = SolveReport {
            engine: "Live Trade2 Surface".into(),
            item: "Carrion Band (Ruby Ring i66)".into(),
            item_name: "Carrion Band".into(),
            base_type: "Ruby Ring".into(),
            item_class: "Rings".into(),
            rarity: "Rare".into(),
            slot_key: "Ring".into(),
            slot_id: 6,
            ilvl: 66,
            quality: 0,
            sockets: 0,
            corrupted: false,
            lock_reason: None,
            slots: "P=2/3 (open=1) | S=3/3 (open=0)".into(),
            visual_slots: poe2_craft_solver::VisualSlots {
                prefixes: vec![
                    mk_slot("P0", "P", 1, "+74 to Evasion Rating", "T6", false),
                    mk_slot("P1", "P", 2, "25% increased Cold Damage", "T3", false),
                    mk_slot("P2", "P", 3, "Open Prefix", "", true),
                ],
                suffixes: vec![
                    mk_slot(
                        "S0",
                        "S",
                        1,
                        "Minions have 34% increased Critical Hit Chance",
                        "T1",
                        false,
                    ),
                    mk_slot(
                        "S1",
                        "S",
                        2,
                        "Minions have 24% increased Critical Damage Bonus",
                        "T1",
                        false,
                    ),
                    mk_slot("S2", "S", 3, "+28% to Fire Resistance", "T4", false),
                ],
                max_p: 3,
                max_s: 3,
            },
            chaos_per_div: 28.0,
            vendor_for_gold: false,
            projected_es_greater: 0,
            projected_es_perfect: 0,
            total_dps: 0.0,
            phys_dps: 0.0,
            ele_dps: 0.0,
            current_value_d: 0.04,
            current_floor_q30_d: 0.03,
            current_median_q50_d: 0.04,
            comp_confidence: poe2_craft_solver::CompConfidence::High,
            local_k_comps: 10,
            knn_median_div: Some(0.04),
            unk_poe2db_weights: 0,
            depth: 3,
            states_evaluated: 100,
            elapsed_ms: 25.0,
            warnings: Vec::new(),
            eval_attribution: Vec::new(),
            ranked_lines: vec![poe2_craft_solver::RankedMove {
                kind: "CATALYSE_P".into(),
                action: "[NO Omen] Omen of Catalysing Exaltation + 20x Flesh Catalyst + Greater Exalted Orb (Prefix)".into(),
                short_name: short_flesh,
                badge: "NO SIDE OMEN".into(),
                cost_d: 0.60,
                ev_d: 2.10,
                floor_ev_d: None,
                gain_d: 2.06,
                exp_total_spend_d: None,
                std_d: None,
                target_slot_id: "P2".into(),
                target_mod_text: "Open Prefix Slot".into(),
                target_mode: "fill".into(),
                next_step_short: "Sell As-Is".into(),
                outcomes: Vec::new(),
                unveil_picks: Vec::new(),
                unveil_pick_hint: None,
            }],
            mdp: None,
            listed_ask_div: None,
            listed_ask_label: None,
            min_net_skipped: None,
        };

        let card = build_craft_solver_hud_card_with_meta(&rep, None, 28.0, 100, 100);
        let ch = card.craft_hud.expect("craft_hud present");
        assert!(
            ch.move_name.contains("Flesh"),
            "HUD move_name must include Catalyst name, got: {}",
            ch.move_name
        );
        assert_eq!(
            ch.move_subline.as_deref(),
            Some("Apply 20× Flesh Catalyst -> Omen + Exalt"),
            "HUD move_subline must tell user exact Catalyst to apply"
        );

        // 3. Minion mod abbreviations must NEVER clip ambiguously on the HUD
        let s1 = ch.mod_rows.iter().find(|r| r.slot_tag == "S1").expect("S1");
        let s2 = ch.mod_rows.iter().find(|r| r.slot_tag == "S2").expect("S2");
        assert_eq!(s1.text, "Minions +34% Crit Chance");
        assert_eq!(s2.text, "Minions +24% Crit Dmg");
        assert_ne!(s1.text, s2.text);
        assert!(s1.text.chars().count() <= 28 && s2.text.chars().count() <= 28);

        assert_eq!(
            abbreviate_hud_mod_text("Minions have 8% increased Attack and Cast Speed"),
            "Minions +8% Atk/Cast Spd"
        );
        assert_eq!(
            abbreviate_hud_mod_text("Minions have 18% increased maximum Life"),
            "Minions +18% Max Life"
        );
        assert_eq!(
            abbreviate_hud_mod_text("Minions deal 24% increased Damage"),
            "Minions +24% Damage"
        );
        assert_eq!(
            abbreviate_hud_mod_text("Minions deal 16% increased Damage if you've Hit Recently"),
            "Minions +16% Dmg (Hit)"
        );
        assert_eq!(
            abbreviate_hud_mod_text("Minions have +19% to all Elemental Resistances"),
            "Minions +19% All Ele Res"
        );
    }

    #[test]
    fn unveil_crop_box_covers_both_left_of_inventory_and_centered_modals() {
        // 1440p (2560x1440): must cover BOTH left-of-inventory Well of Souls (x ~ 500..1320)
        // AND dead-center Well of Souls (x ~ 880..1680), plus header (y ~ 140) through CONFIRM (y ~ 1150).
        let b1440 = center_unveil_crop_box(poe2_core::models::PixelBox::new(0, 0, 2560, 1440));
        assert!(b1440.x <= 320, "must cover left edge of left-shifted modal: {b1440:?}");
        assert!(
            b1440.x + b1440.width >= 1850,
            "must cover right edge of centered modal: {b1440:?}"
        );
        assert!(b1440.y <= 120, "must cover top header at 1440p: {b1440:?}");
        assert!(
            b1440.y + b1440.height >= 1250,
            "must cover bottom CONFIRM button at 1440p: {b1440:?}"
        );

        // 1080p (1920x1080)
        let b1080 = center_unveil_crop_box(poe2_core::models::PixelBox::new(0, 0, 1920, 1080));
        assert!(b1080.x <= 220 && b1080.x + b1080.width >= 1450);
        assert!(b1080.y <= 90 && b1080.y + b1080.height >= 940);

        // Ultrawide 21:9 (3440x1440, native active playfield) and 32:9 (5120x1440, pillarboxed at 2.4*h)
        let buw21 = center_unveil_crop_box(poe2_core::models::PixelBox::new(0, 0, 3440, 1440));
        assert!(buw21.x <= 400 && buw21.x + buw21.width >= 2600, "21:9 crop: {buw21:?}");
        let buw32 = center_unveil_crop_box(poe2_core::models::PixelBox::new(0, 0, 5120, 1440));
        assert!(buw32.x >= 832 && buw32.x <= 1250, "32:9 pillarbox crop_left respected: {buw32:?}");
        assert!(buw32.x + buw32.width >= 3400 && buw32.x + buw32.width <= 4288);
    }

    #[test]
    fn f8_unveil_item_selection_prevents_stale_item_mismatch() {
        let veiled_a = "Item Class: Boots\nRarity: Rare\nItem A\nSekhema Sandals\n--------\nItem Level: 82\n--------\nDesecrated Prefix";
        let unveiled_b = "Item Class: Gloves\nRarity: Rare\nItem B\nSirenscale Gloves\n--------\nItem Level: 82\n--------\n+42 to maximum Energy Shield";
        let veiled_b = "Item Class: Gloves\nRarity: Rare\nItem B\nSirenscale Gloves\n--------\nItem Level: 82\n--------\nDesecrated Suffix";

        // 1. Clipboard holds veiled Item B -> picks Item B over stale Item A
        assert_eq!(
            select_f8_unveil_item_text(Some(veiled_b), Some(veiled_a)).as_deref(),
            Some(veiled_b)
        );
        // 2. Clipboard holds non-veiled PoE2 Item B -> MUST NOT silently fall back to stale veiled Item A!
        assert_eq!(
            select_f8_unveil_item_text(Some(unveiled_b), Some(veiled_a)),
            None
        );
        // 3. Clipboard holds non-PoE2 text (e.g. trade whisper) + veiled last_raw_text -> uses veiled Item A
        assert_eq!(
            select_f8_unveil_item_text(Some("@Player Hi, I would like to buy"), Some(veiled_a))
                .as_deref(),
            Some(veiled_a)
        );
        // 4. Clipboard holds non-PoE2 text + non-veiled last_raw_text -> returns None
        assert_eq!(
            select_f8_unveil_item_text(Some("https://example.com"), Some(unveiled_b)),
            None
        );
    }

    #[test]
    fn build_craft_solver_hud_card_sets_no_omen_needed_subline_and_explicit_age() {
        let rep = SolveReport {
            engine: "Live Trade2 Surface".into(),
            item: "Dread Stride (Sekhema Sandals)".into(),
            item_name: "Dread Stride".into(),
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
            slots: "3P / 3S".into(),
            visual_slots: Default::default(),
            chaos_per_div: 22.0,
            vendor_for_gold: false,
            projected_es_greater: 350,
            projected_es_perfect: 360,
            total_dps: 0.0,
            phys_dps: 0.0,
            ele_dps: 0.0,
            current_value_d: 10.0,
            current_floor_q30_d: 8.0,
            current_median_q50_d: 10.0,
            comp_confidence: poe2_craft_solver::CompConfidence::High,
            local_k_comps: 10,
            knn_median_div: Some(10.0),
            unk_poe2db_weights: 0,
            depth: 3,
            states_evaluated: 50,
            elapsed_ms: 4.0,
            warnings: Vec::new(),
            eval_attribution: Vec::new(),
            ranked_lines: vec![poe2_craft_solver::RankedMove {
                action: "[NO Omen — 3/3 S full] Essence of Horror".into(),
                short_name: "Essence of Horror".into(),
                kind: "HORROR".into(),
                badge: "NO OMEN".into(),
                cost_d: 0.4,
                ev_d: 18.0,
                floor_ev_d: None,
                gain_d: 7.6,
                exp_total_spend_d: None,
                std_d: None,
                target_slot_id: "S2".into(),
                target_mod_text: "Dead Suffix".into(),
                target_mode: "remove".into(),
                next_step_short: "Sell As-Is".into(),
                outcomes: Vec::new(),
                unveil_picks: Vec::new(),
                unveil_pick_hint: None,
            }],
            mdp: None,
            listed_ask_div: None,
            listed_ask_label: None,
            min_net_skipped: None,
        };
        let meta = CraftHudMarketMeta {
            valuation_source: "LiveSurface".into(),
            surface_age_secs: Some(420),
            live_comps_count: 8,
            live_comps_min_d: Some(8.0),
            live_comps_max_d: Some(20.0),
        };
        let ch = build_craft_solver_hud_card_with_meta(&rep, Some(&meta), 22.0, 200, 200)
            .craft_hud
            .expect("craft_hud");
        assert_eq!(ch.move_subline.as_deref(), Some("NO OMEN NEEDED"));
        assert_eq!(ch.surface_age_secs, Some(420));
        #[cfg(windows)]
        assert!(poe2_win::overlay::win::is_hud_market_live_fresh(&ch));

        // Without market_meta, surface_age_secs is None and MUST NOT claim fresh live data
        let ch_no_meta = build_craft_solver_hud_card_with_meta(&rep, None, 22.0, 200, 200)
            .craft_hud
            .expect("craft_hud");
        assert_eq!(ch_no_meta.surface_age_secs, None);
        #[cfg(windows)]
        assert!(!poe2_win::overlay::win::is_hud_market_live_fresh(&ch_no_meta));
    }

    #[cfg(windows)]
    #[test]
    fn unveil_exempt_rects_protect_modal_choices_reroll_and_card_but_dismiss_far_outside() {
        let client = poe2_core::models::PixelBox::new(1920, 0, 2560, 1440);
        let ucard = poe2_core::models::HudUnveilCard {
            modal_title: "WELL OF SOULS".into(),
            item_name: "Dread Grip".into(),
            base_type: "Sirenscale Gloves".into(),
            slot_key: "Gloves (INT)".into(),
            ilvl: 82,
            reroll_ev_div: 5.5,
            recommend_reroll: true,
            verdict_banner: "REROLL w/ ECHOES".into(),
            choices: vec![
                poe2_core::models::HudUnveilChoice {
                    box_index: 1,
                    rank: 1,
                    is_best: true,
                    tier_label: "T3".into(),
                    mod_side: "P".into(),
                    mod_text: "+30 to maximum Energy Shield".into(),
                    list_price: "1.2d".into(),
                    sell_div: 1.2,
                    mdp_ev_div: 1.2,
                    delta_label: "+0.20d".into(),
                    ev_div: 1.2,
                },
            ],
            elapsed_ms: 15,
            modal_right_x: Some(1280),
            choice_y_centers: vec![560, 670, 780],
        };
        let rects = compute_unveil_exempt_rects(client, &ucard);
        // Click on choice #2 inside modal (screen space: 1920 + 950, 670) -> exempt!
        assert!(rects.iter().any(|r| r.holds(1920 + 950, 670)));
        // Click on Echoes Reroll / CONFIRM below choice #3 (screen space: 1920 + 950, 920) -> exempt!
        assert!(rects.iter().any(|r| r.holds(1920 + 950, 920)));
        // Click on the Unveil HUD card to the right of modal (screen space: 1920 + 1450, 620) -> exempt!
        assert!(rects.iter().any(|r| r.holds(1920 + 1450, 620)));
        // Click far outside on the left edge (screen space: 1920 + 60, 1300) -> NOT exempt (dismisses!)
        assert!(!rects.iter().any(|r| r.holds(1920 + 60, 1300)));
    }

    #[test]
    fn focus_loss_clear_policy_honors_keep_overlay_visible_when_unfocused() {
        assert!(should_clear_hud_for_focus_loss(false, false));
        assert!(!should_clear_hud_for_focus_loss(false, true));
        assert!(!should_clear_hud_for_focus_loss(true, false));
        assert!(!should_clear_hud_for_focus_loss(true, true));
    }

    #[test]
    fn expedition_crop_box_covers_standard_and_trims_ultrawide_pillarbox() {
        let std_1440 = expedition_crop_box(poe2_core::models::PixelBox::new(0, 0, 2560, 1440));
        assert_eq!(std_1440, poe2_core::models::PixelBox::new(0, 0, 2560, 1440));

        let uw_32_9 = expedition_crop_box(poe2_core::models::PixelBox::new(0, 0, 5120, 1440));
        assert!(uw_32_9.x > 0 && uw_32_9.width < 5120 && uw_32_9.height == 1440);
    }

    #[test]
    fn unique_price_hud_card_formats_floor_pending_and_live_roll_comps() {
        let roll = poe2_merchant::UniqueRollReport {
            name: "Constricting Command".into(),
            base_type: "Viper Cap".into(),
            roll_pct: 92.0,
            max_mod_pct: 96.0,
            range_mod_count: 2,
            is_roll_sensitive_unique: true,
            is_high_roll: true,
            mod_rolls: Vec::new(),
        };
        let pending = build_unique_price_hud_card(&roll, Some(1.5), None, true, 25.0, 100, 100, 3);
        assert!(pending.price_headline.as_deref().unwrap_or("").contains("HIGH-ROLL 92%"));
        assert!(pending.price_detail.as_deref().unwrap_or("").contains("Checking live Trade2"));

        let lc = poe2_merchant::LiveCompsResult {
            comp_count: 9,
            floor_div: Some(7.0),
            q25_div: Some(7.5),
            median_div: Some(8.2),
            q75_div: Some(9.5),
            reliability: poe2_merchant::PriceReliability::High,
            ..Default::default()
        };
        let live = build_unique_price_hud_card(&roll, Some(1.5), Some(&lc), false, 25.0, 100, 100, 420);
        let hl = live.price_headline.as_deref().unwrap_or("");
        assert!(hl.contains("8.2d") && hl.contains("HIGH"), "unexpected headline: {hl}");
        assert!(live.price_detail.as_deref().unwrap_or("").contains("9 live comps"));
    }
}
