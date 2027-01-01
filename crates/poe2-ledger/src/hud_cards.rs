//! Direct2D HUD card builders, disk-cached artifact loaders, and reprice helpers.
//!
//! Keeps all pure HUD card formatting (V3 Unified Live Pricer + Concrete-Outcome Craft Advisor,
//! V3 Well of Souls 3-way unveil picker, Unique high-roll comps, Expedition Runeshape OCR),
//! and mtime-cached disk loading decoupled from the main worker event loop in [`crate::hud_worker`].

use crate::hud_worker::surface::HudSurface;
use anyhow::Result;
use poe2_core::rare::{
    CraftPriceBook, CraftPriceRule, MarketCompBook, evaluate_rare_price_unified,
    parse_clipboard_item, parse_item_features,
};
use poe2_core::state::league_state_dir;
use poe2_craft_solver::Poe2Db;
use poe2_merchant::craft_advisor::{
    CraftAdvisorReport, V3UnveilContext, V3UnveilReport, evaluate_well_unveil_options_v3,
};
use poe2_merchant::live_comps::PriceReliability;
use poe2_merchant::v3_pricer::V3PriceSource;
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

/// Select the next Merchant tab with pending `CUT`/`RAISE`/`CRAFT` actions by tab name
/// (skipping finished/HOLD-only tabs so F6 never wastes presses or skips CRAFT-only tabs).
#[cfg(any(windows, test))]
pub(crate) fn next_pending_reprice_tab(
    sheet: &poe2_core::reprice::RepriceSheet,
    current_tab: Option<&str>,
) -> (Vec<String>, Option<(usize, String)>) {
    let all_tabs = poe2_core::reprice::ordered_tabs(sheet);
    let pending_tabs: Vec<String> = all_tabs
        .iter()
        .filter(|t| sheet.tab_summary(t).pending_actionable > 0)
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

pub(crate) fn fmt_hud_craft_val(val_d: f64, cpd: f64) -> String {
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

pub(crate) fn fmt_hud_craft_delta(delta_d: f64, cpd: f64) -> String {
    if !delta_d.is_finite() {
        return "—".to_string();
    }
    if delta_d.abs() < 1e-4 {
        return "+0c".to_string();
    }
    let sign = if delta_d >= 0.0 { "+" } else { "-" };
    format!("{sign}{}", fmt_hud_craft_val(delta_d.abs(), cpd))
}

/// Human-friendly badge label for a V3 pricing source.
pub(crate) fn v3_source_label(source: V3PriceSource) -> &'static str {
    match source {
        V3PriceSource::LiveCompsAndMl => "Live Trade2",
        V3PriceSource::LiveUnique => "Live Unique",
        V3PriceSource::PoeNinjaUnique => "poe.ninja Unique",
        V3PriceSource::LocalModel => "Local Model",
        V3PriceSource::MlPrior => "ML Prior",
        V3PriceSource::Vendor => "Vendor",
        V3PriceSource::Unavailable => "Unavailable",
    }
}

/// Subtle market spread note emitted ONLY when BOTH live Trade2 comps and Overlay ML exist
/// and diverge by `>= 2.5x` AND `>= 3.0d` (eliminates bogus stale-surface disagreement banners).
pub(crate) fn v3_live_vs_ml_spread_note(
    report: &CraftAdvisorReport,
    cpd: f64,
) -> Option<String> {
    let lc = report.pricing.live_comps.as_ref()?;
    if lc.comp_count == 0 {
        return None;
    }
    let live_anchor = lc
        .median_div
        .or(lc.q25_div)
        .or(lc.floor_div)
        .filter(|v| v.is_finite() && *v > 0.0)?;
    let ml_div = report
        .pricing
        .ml_estimate
        .as_ref()
        .map(|e| e.price_div)
        .filter(|v| v.is_finite() && *v > 0.0)?;
    let hi = live_anchor.max(ml_div);
    let lo = live_anchor.min(ml_div);
    if hi - lo >= 3.0 && hi / lo.max(0.05) >= 2.5 {
        Some(format!(
            "Spread: Live {} vs ML {}",
            fmt_hud_craft_val(live_anchor, cpd),
            fmt_hud_craft_val(ml_div, cpd)
        ))
    } else {
        None
    }
}

fn build_v3_mod_rows_from_parsed(
    parsed: &poe2_craft_solver::ParsedItem,
    target_slot: &str,
    target_mod: &str,
    move_id: &str,
    is_stop: bool,
) -> Vec<poe2_core::models::HudCraftModRow> {
    if parsed.rarity.eq_ignore_ascii_case("normal") {
        return Vec::new();
    }
    let (cap_p, cap_s) = parsed.max_prefix_suffix_caps();
    let (cap_p, cap_s) = (usize::from(cap_p.max(1)), usize::from(cap_s.max(1)));
    let target_slot_up = target_slot.trim().to_ascii_uppercase();
    let target_mod_low = target_mod.trim().to_ascii_lowercase();
    let is_fill_move = target_mod_low.contains("open") || target_slot_up.contains("OPEN");
    let is_unveil_move = move_id.contains("unveil");

    let prefixes: Vec<&poe2_craft_solver::ParsedMod> = parsed
        .mods
        .iter()
        .filter(|m| m.side == "prefix")
        .take(cap_p)
        .collect();
    let suffixes: Vec<&poe2_craft_solver::ParsedMod> = parsed
        .mods
        .iter()
        .filter(|m| m.side == "suffix")
        .take(cap_s)
        .collect();

    let mut rows = Vec::with_capacity(cap_p + cap_s);
    for (is_prefix, cap, list) in [(true, cap_p, &prefixes), (false, cap_s, &suffixes)] {
        let side_char = if is_prefix { 'P' } else { 'S' };
        let rand_side = !is_stop
            && ((is_prefix && target_slot_up == "RAND_P")
                || (!is_prefix && target_slot_up == "RAND_S"));
        for idx in 0..cap {
            let slot_tag = format!("{side_char}{}", idx + 1);
            if let Some(m) = list.get(idx) {
                let tier_lbl = if m.tier > 0 {
                    format!("T{}", m.tier)
                } else {
                    String::new()
                };
                let is_target = !is_stop
                    && !rand_side
                    && (target_slot_up.split('+').any(|tok| tok.trim() == slot_tag)
                        || (!target_mod_low.is_empty()
                            && m.text.to_ascii_lowercase().contains(&target_mod_low)));
                rows.push(poe2_core::models::HudCraftModRow {
                    slot_tag,
                    is_prefix,
                    text: abbreviate_hud_mod_text(&m.text),
                    tier: tier_lbl,
                    empty: false,
                    fractured: m.fractured,
                    desecrated: m.desecrated,
                    crafted: m.crafted,
                    is_target,
                    is_fill: false,
                    is_unveil: is_target && is_unveil_move,
                    is_random_candidate: rand_side && !m.fractured,
                });
            } else {
                let is_first_open = idx == list.len();
                let is_target = !is_stop
                    && is_first_open
                    && (target_slot_up.split('+').any(|tok| tok.trim() == slot_tag)
                        || (is_fill_move
                            && ((is_prefix && target_slot_up.starts_with('P'))
                                || (!is_prefix && target_slot_up.starts_with('S')))));
                rows.push(poe2_core::models::HudCraftModRow {
                    slot_tag,
                    is_prefix,
                    text: if is_prefix {
                        "Open Prefix".to_string()
                    } else {
                        "Open Suffix".to_string()
                    },
                    tier: String::new(),
                    empty: true,
                    fractured: false,
                    desecrated: false,
                    crafted: false,
                    is_target,
                    is_fill: is_target,
                    is_unveil: false,
                    is_random_candidate: false,
                });
            }
        }
    }
    rows
}

/// Build an instant (`<1ms`, zero network, zero subprocess) Frame 0 Direct2D skeleton HUD card
/// immediately when `Ctrl+C` copies a craftable PoE2 item. Displays exact item header, `P/S`,
/// observed -> projected ES, full tiered mod list (`T1/T2/F/D/C`), `"Est…"` placeholder, and
/// `[F9] Live Comps` hint while Stage A ML pricing runs in the background.
pub(crate) fn build_v3_instant_loading_hud_card(
    raw_text: &str,
    poe2db: Option<&Poe2Db>,
    anchor_x: i32,
    anchor_y: i32,
    elapsed_ms: u64,
) -> Option<poe2_core::models::HudUpgradeCard> {
    if raw_text.trim().is_empty() {
        return None;
    }
    let empty_db = Poe2Db::empty();
    let db_ref = poe2db.unwrap_or(&empty_db);
    let parsed = poe2_craft_solver::parse_poe2_item(raw_text, db_ref).ok()?;
    let (root, meta) = poe2_craft_solver::state_from_parsed(&parsed);
    let (max_prefixes, max_suffixes) = meta.max_ps();
    let prefixes = parsed.mods.iter().filter(|m| m.side == "prefix").count() as u8;
    let suffixes = parsed.mods.iter().filter(|m| m.side == "suffix").count() as u8;
    let is_atk_weapon = poe2_craft_solver::is_attack_weapon_slot(meta.slot_id);
    let (proj_a, _, _) = poe2_craft_solver::projected_defences(&root, &meta, false);
    let observed_es = if !is_atk_weapon { parsed.energy_shield } else { 0 };
    let projected_es = if !is_atk_weapon {
        proj_a.max(observed_es)
    } else {
        0
    };

    let item_title = if parsed.name.trim().is_empty() {
        parsed.base_type.clone()
    } else {
        parsed.name.clone()
    };
    let lock_reason = if parsed.corrupted {
        if raw_text.lines().any(|l| l.trim() == "Sanctified") {
            Some("SANCTIFIED".to_string())
        } else {
            Some("CORRUPTED".to_string())
        }
    } else if parsed.rarity.eq_ignore_ascii_case("Unique") {
        Some("UNIQUE".to_string())
    } else {
        None
    };

    let cliff_tip = if !parsed.corrupted && projected_es > observed_es && observed_es > 0 {
        Some(format!(
            "Unfinished Q{} {}S: {observed_es} -> {projected_es} ES",
            parsed.quality, parsed.sockets
        ))
    } else {
        None
    };

    let mod_rows = build_v3_mod_rows_from_parsed(&parsed, "", "", "loading", true);
    let rarity = if parsed.rarity.is_empty() {
        "Rare".to_string()
    } else {
        parsed.rarity.clone()
    };

    let craft_hud = poe2_core::models::HudCraftCard {
        item_name: item_title.clone(),
        base_type: parsed.base_type.clone(),
        slot_key: parsed.slot_key.clone(),
        p_filled: prefixes,
        p_max: max_prefixes.max(1),
        s_filled: suffixes,
        s_max: max_suffixes.max(1),
        target_is_prefix: None,
        target_is_fill: false,
        target_mod_text: String::new(),
        comp_confidence: "LOW".to_string(),
        local_k_comps: 0,
        omen_icon_name: None,
        omen_icon_names: Vec::new(),
        currency_icon_name: None,
        move_name: "Checking…".to_string(),
        move_subline: Some("ML estimate… · [F9] Live Comps".to_string()),
        net_is_div: false,
        net_positive: true,
        net_str: String::new(),
        ev_is_div: false,
        ev_str: "Est…".to_string(),
        cost_is_div: false,
        cost_str: String::new(),
        list_price: "Est…".to_string(),
        list_is_div: false,
        is_stop: true,
        vendor_for_gold: false,
        runner_up_name: None,
        runner_up_icon_name: None,
        runner_up_net: None,
        runner_up_is_div: false,
        runner_up2_name: None,
        runner_up2_icon_name: None,
        runner_up2_net: None,
        mod_rows,
        warning_short: lock_reason.as_ref().map(|r| format!("{r} · LOCKED")),
        hit_miss_line: None,
        is_high_variance: false,
        cliff_tip,
        is_jackpot: false,
        valuation_source: "ML Prior".to_string(),
        surface_age_secs: None,
        live_comps_count: 0,
        live_comps_min_d: None,
        live_comps_max_d: None,
        lock_reason,
        rarity,
        echo_callout: None,
        echo_recommended: None,
        unveil_picks: Vec::new(),
        unveil_pick_hint: None,
        listed_ask_div: None,
        snipe_badge: None,
        snipe_tier: None,
        min_net_note: None,
    };

    Some(poe2_core::models::HudUpgradeCard {
        anchor_x,
        anchor_y,
        verdict: poe2_core::models::UpgradeVerdict::PriceCheck,
        slot: format!("{} · LOADING · Est…", parsed.slot_key),
        item_title,
        build_name: format!("{} · i{} · Checking…", parsed.base_type, parsed.ilvl),
        dps_pct: 0.0,
        ehp_pct: 0.0,
        life_delta: 0.0,
        es_delta: 0.0,
        spirit_delta: 0.0,
        red_flags: Vec::new(),
        elapsed_ms,
        price_headline: Some("ESTIMATING… · [F9] Live Comps".to_string()),
        price_detail: Some(format!(
            "{} · i{} · {prefixes}P/{suffixes}S · Fetching ML estimate…",
            parsed.base_type, parsed.ilvl
        )),
        craft_hud: Some(craft_hud),
    })
}

/// Immediately stamp a visible `Ctrl+C` HUD card with a `"Fetching Live Trade2 Comps…"` badge
/// when the user presses `F9`, giving instant `<1ms` visual feedback while Trade2 runs.
pub(crate) fn mark_hud_card_fetching_live_comps(card: &mut poe2_core::models::HudUpgradeCard) {
    if let Some(ref mut ch) = card.craft_hud {
        ch.valuation_source = "Fetching Live…".to_string();
        ch.move_subline = Some("Fetching Live Trade2 Comps…".to_string());
    }
    card.price_detail = Some("Fetching Live Trade2 Comps…".to_string());
}

pub(crate) fn mark_hud_card_live_comps_failed(
    card: &mut poe2_core::models::HudUpgradeCard,
    reason: &str,
) {
    let short: String = reason.chars().take(72).collect();
    if let Some(ref mut ch) = card.craft_hud {
        ch.valuation_source = "Live Comps Failed".to_string();
        // Preserve `ch.move_subline` so the active move target/hint stays readable.
        if ch.warning_short.is_none() {
            ch.warning_short = Some("Live comps failed".to_string());
        }
    }
    card.price_detail = Some(short);
}

/// Condense a data-driven `detect_valuation_cliff_warning` string (`"<STAT> CLIFF: ..."`) into
/// a crisp 1-line HUD `cliff_tip` preserving the Q-step and `+Xd` payoff without 40-char truncation
/// (e.g. `"ES CLIFF: 322 -> Q22 327 ES (+7.8d)"`).
pub(crate) fn format_cliff_warning_tip(warn: &str) -> Option<String> {
    let (stat_raw, rest) = warn.split_once(" CLIFF:")?;
    let stat_tag = stat_raw.trim();
    if stat_tag.is_empty() {
        return None;
    }
    let rest = rest.trim();
    let cur_val = rest.split_whitespace().next().unwrap_or("").trim();
    let q_section = rest
        .split_once("— Q")
        .or_else(|| rest.split_once("- Q"))
        .or_else(|| rest.split_once(" Q"))
        .map(|(_, tail)| tail);
    let q_info = q_section.and_then(|tail| {
        let q_num: String = tail.chars().take_while(|c| c.is_ascii_digit()).collect();
        if q_num.is_empty() {
            return None;
        }
        let after_q = &tail[q_num.len()..];
        let target_stat = after_q
            .split_once('(')
            .and_then(|(_, inside)| inside.split_once(')'))
            .map(|(inside, _)| inside.trim())
            .filter(|s| !s.is_empty());
        Some((q_num, target_stat))
    });
    let delta_str = rest.split_once("by +").and_then(|(_, after_by)| {
        let tok = after_by
            .split(|c: char| c.is_whitespace() || matches!(c, '(' | ',' | ')'))
            .next()
            .unwrap_or("")
            .trim();
        (!tok.is_empty()).then_some(tok)
    });
    if !cur_val.is_empty()
        && let Some((q_num, target_stat)) = q_info
    {
        let mut out = match target_stat {
            Some(ts) => format!("{stat_tag} CLIFF: {cur_val} -> Q{q_num} {ts}"),
            None => format!("{stat_tag} CLIFF: {cur_val} -> Q{q_num}"),
        };
        if let Some(d) = delta_str {
            out.push_str(&format!(" (+{d})"));
        }
        return Some(out);
    }
    Some(warn.trim().chars().take(64).collect())
}

/// Extract a compact continuation cue (e.g. `"-> Reveal after"` / `"-> Essence of Horror"`)
/// from a move's `plan_steps` `"Next step: ..."` line.
pub(crate) fn extract_next_step_cue(plan_steps: &[String]) -> Option<String> {
    let step = plan_steps.iter().find_map(|s| {
        s.trim()
            .strip_prefix("Next step:")
            .map(str::trim)
            .filter(|t| !t.is_empty())
    })?;
    let core = step.split(" (~").next().unwrap_or(step).trim();
    let low = core.to_ascii_lowercase();
    if low.starts_with("reveal ") {
        return Some("-> Reveal after".to_string());
    }
    if low.starts_with("unveil ") {
        return Some("-> Unveil after".to_string());
    }
    let short = core.split('(').next().unwrap_or(core).trim();
    let compact: String = short.chars().take(24).collect();
    if compact.is_empty() {
        None
    } else {
        Some(format!("-> {}", compact.trim()))
    }
}

/// Populate the Direct2D HUD `PICK:` banner (`unveil_picks`, `unveil_pick_hint`) from the top
/// 2–3 `top_mod_odds` hits on unveil/desecrate moves (`unveil_required` / `unveil_echoes` /
/// `desecrate_*`).
fn build_unveil_pick_banner(
    v: &poe2_merchant::craft_advisor::AdvisorMove,
    echo_recommended: Option<bool>,
) -> (Vec<String>, Option<String>) {
    let eligible = v.move_id == "unveil_required"
        || v.move_id == "unveil_echoes"
        || v.move_id.starts_with("desecrate_");
    if !eligible || v.top_mod_odds.is_empty() {
        return (Vec::new(), None);
    }
    let mut picks: Vec<String> = Vec::with_capacity(3);
    for o in v.top_mod_odds.iter().take(3) {
        let label = abbreviate_hud_mod_text(&o.mod_text);
        let short_lbl: String = label.chars().take(22).collect();
        let pct = (o.prob * 100.0).clamp(0.0, 100.0).round() as u32;
        picks.push(format!("{} ({pct}%)", short_lbl.trim()));
    }
    if picks.is_empty() {
        return (Vec::new(), None);
    }
    let reroll_suffix = if v.move_id == "unveil_echoes" || echo_recommended == Some(true) {
        " · Reroll if miss"
    } else {
        ""
    };
    let mut banner = format!("PICK: {}", picks.join(" > "));
    if banner.chars().count() + reroll_suffix.chars().count() <= 72 {
        banner.push_str(reroll_suffix);
    } else if picks.len() >= 3 {
        let two = format!("PICK: {} > {}{reroll_suffix}", picks[0], picks[1]);
        if two.chars().count() <= 72 {
            banner = two;
        }
    }
    (picks, Some(banner))
}

/// Build the Direct2D `Ctrl+C` Craft/Price HUD card directly from a V3 [`CraftAdvisorReport`].
#[allow(clippy::too_many_arguments)]
pub(crate) fn build_v3_advisor_hud_card(
    report: &CraftAdvisorReport,
    raw_text: &str,
    poe2db: Option<&Poe2Db>,
    cpd: f64,
    epd: f64,
    anchor_x: i32,
    anchor_y: i32,
) -> poe2_core::models::HudUpgradeCard {
    let v = &report.verdict;
    let is_preview = v.move_id == "preview" || v.badge.eq_ignore_ascii_case("PREVIEW");
    let is_unavailable = !is_preview
        && (report.pricing.source == V3PriceSource::Unavailable
            || v.badge.eq_ignore_ascii_case("CHECK"));
    let is_stop = is_preview
        || v.move_id == "stop"
        || v.badge.eq_ignore_ascii_case("STOP")
        || v.badge.eq_ignore_ascii_case("VENDOR")
        || is_unavailable;
    let vendor_for_gold = !is_preview
        && !is_unavailable
        && (report.pricing.source == V3PriceSource::Vendor
            || v.badge.eq_ignore_ascii_case("VENDOR"));

    let lock_reason = if report.is_corrupted {
        if raw_text.lines().any(|l| l.trim() == "Sanctified") {
            Some("SANCTIFIED".to_string())
        } else {
            Some("CORRUPTED".to_string())
        }
    } else if report.rarity.eq_ignore_ascii_case("Unique") {
        Some("UNIQUE".to_string())
    } else {
        None
    };

    let src_label = v3_source_label(report.pricing.source);
    let rel_str = match report.pricing.reliability {
        PriceReliability::High => "High",
        PriceReliability::Moderate => "Moderate",
        PriceReliability::Low => "Low",
    };
    let comp_confidence = match report.pricing.reliability {
        PriceReliability::High => "HIGH",
        PriceReliability::Moderate => "MED",
        PriceReliability::Low => "LOW",
    }
    .to_string();

    let fair_str = fmt_hud_craft_val(report.pricing.fair_div, cpd);
    let fast_str = fmt_hud_craft_val(report.pricing.fast_div, cpd);
    let list_price = if is_unavailable {
        "CHECK".to_string()
    } else if is_preview && report.pricing.fair_div <= 0.0 {
        "…".to_string()
    } else {
        poe2_merchant::format_listable_price(report.pricing.fair_div, cpd)
    };
    let list_is_div = list_price.ends_with('d');

    let item_title = if report.item_name.trim().is_empty() {
        report.base_type.clone()
    } else {
        report.item_name.clone()
    };

    let has_live_comps = report
        .pricing
        .live_comps
        .as_ref()
        .is_some_and(|lc| lc.comp_count > 0)
        && matches!(
            report.pricing.source,
            V3PriceSource::LiveCompsAndMl | V3PriceSource::LiveUnique
        );
    let preview_fetches_live =
        is_preview && v.transparent_summary.to_ascii_lowercase().contains("live trade2");

    let slot_hdr = if let Some(ref reason) = lock_reason {
        format!("{} · {reason} · {src_label}", report.slot_key)
    } else if is_preview {
        if preview_fetches_live {
            format!("{} · PREVIEW · Live comps…", report.slot_key)
        } else {
            format!("{} · PREVIEW · Craft EV…", report.slot_key)
        }
    } else if is_unavailable {
        format!("{} · CHECK · {src_label}", report.slot_key)
    } else if vendor_for_gold {
        format!("{} · VENDOR", report.slot_key)
    } else if is_stop {
        format!("{} · SELL AS-IS · {src_label}", report.slot_key)
    } else {
        format!("{} · {} · {src_label}", report.slot_key, v.badge)
    };

    let mut comp_parts: Vec<String> = Vec::new();
    if let Some(ref lc) = report.pricing.live_comps
        && lc.comp_count > 0
    {
        let lo = lc
            .floor_div
            .map(|d| fmt_hud_craft_val(d, cpd))
            .unwrap_or_else(|| "—".to_string());
        let med = lc
            .median_div
            .or(lc.q25_div)
            .map(|d| fmt_hud_craft_val(d, cpd))
            .unwrap_or_else(|| lo.clone());
        comp_parts.push(format!("Live {lo}–{med} ({} comps)", lc.comp_count));
    }
    if let Some(ref ml) = report.pricing.ml_estimate
        && ml.price_div > 0.0
    {
        if report.pricing.source == V3PriceSource::LocalModel {
            comp_parts.push(format!("Local · c{}", ml.confidence));
        } else {
            comp_parts.push(format!(
                "ML {} ({}%)",
                fmt_hud_craft_val(ml.price_div, cpd),
                ml.confidence
            ));
        }
    }

    let spread_note = v3_live_vs_ml_spread_note(report, cpd);

    let (headline, detail) = if !is_stop {
        let h = format!(
            "#1 {} [{}] · EV {} ({} net) · Fair {fair_str} / Fast {fast_str} [{src_label} · {rel_str}]",
            v.short_name,
            v.badge,
            fmt_hud_craft_val(v.ev_div, cpd),
            fmt_hud_craft_delta(v.net_div, cpd),
        );
        let mut d_parts = vec![v.transparent_summary.clone()];
        if !comp_parts.is_empty() {
            d_parts.push(comp_parts.join(" · "));
        }
        (h, d_parts.join(" | "))
    } else if is_preview {
        let pending_lbl = if preview_fetches_live {
            "Live comps + craft EV…"
        } else {
            "Craft EV… · [F9] Live Comps"
        };
        let h = if report.pricing.fair_div > 0.0 {
            format!("ML PREVIEW · Fair {fair_str} / Fast {fast_str} · {pending_lbl}")
        } else {
            format!("PREVIEW · {pending_lbl}")
        };
        let d = if comp_parts.is_empty() {
            pending_lbl.to_string()
        } else {
            format!("{} | {pending_lbl}", comp_parts.join(" · "))
        };
        (h, d)
    } else if is_unavailable {
        let h = "CHECK MANUALLY · Pricer Unavailable".to_string();
        let d = v.transparent_summary.clone();
        (h, d)
    } else if vendor_for_gold {
        let h = format!("VENDOR FOR GOLD · {fair_str} [{src_label}]");
        let d = if comp_parts.is_empty() {
            format!("{} · i{}", report.base_type, report.ilvl)
        } else {
            comp_parts.join(" · ")
        };
        (h, d)
    } else {
        let h = format!(
            "SELL AS-IS · Fair {fair_str} / Fast {fast_str} [{src_label} · {rel_str}]"
        );
        let d = if comp_parts.is_empty() {
            format!("{} · i{}", report.base_type, report.ilvl)
        } else {
            comp_parts.join(" · ")
        };
        (h, d)
    };

    let mut extra_lines: Vec<String> = Vec::new();
    if let Some(m2) = report.alternatives.get(1)
        && m2.short_name != v.short_name
    {
        extra_lines.push(format!(
            "#2 {} · EV {} ({} net, cost {})",
            m2.short_name,
            fmt_hud_craft_val(m2.ev_div, cpd),
            fmt_hud_craft_delta(m2.net_div, cpd),
            fmt_hud_craft_val(m2.cost_div, cpd)
        ));
    }
    if let Some(ref fin_note) = report.pricing.unfinished_finish_note {
        extra_lines.push(fin_note.clone());
    }
    if let Some(ref sn) = spread_note {
        extra_lines.push(sn.clone());
    }
    if let Some(w) = report.warnings.first()
        && report.pricing.unfinished_finish_note.as_deref() != Some(w.as_str())
    {
        extra_lines.push(w.chars().take(72).collect());
    }

    let (omen_icon_names, currency_icon_name) =
        poe2_core::icons::resolve_move_icon_stack(&v.action_label, &v.short_name, &v.move_id);
    let omen_icon_name = omen_icon_names.first().cloned();

    let net_str = fmt_hud_craft_delta(v.net_div, cpd);
    let ev_str = fmt_hud_craft_val(v.ev_div, cpd);
    let cost_str = fmt_hud_craft_val(v.cost_div, cpd);

    // Subtle fast/comp summary or target subline under move_name
    let next_step_cue = (!is_stop && !is_preview && !is_unavailable)
        .then(|| extract_next_step_cue(&v.plan_steps))
        .flatten();
    let move_subline = if is_preview {
        Some(if preview_fetches_live {
            "Live comps + craft EV…".to_string()
        } else {
            "Craft EV… · [F9] Live Comps".to_string()
        })
    } else if is_unavailable {
        Some("Pricer unavailable — [F9] Live Comps".to_string())
    } else if !is_stop && v.move_id == "finish_catalyse" && !v.target_mod.is_empty() {
        // Show count + switch/re-applicable hint cleanly without repeating catalyst name.
        Some(v.target_mod.chars().take(42).collect())
    } else if !is_stop && !v.target_mod.is_empty() {
        let target_abbr = abbreviate_hud_mod_text(&v.target_mod);
        if let Some(ref cue) = next_step_cue {
            let max_t = 34usize.saturating_sub(cue.chars().count() + 1);
            let t_short: String = target_abbr.chars().take(max_t.max(8)).collect();
            Some(format!("{} {cue}", t_short.trim()))
        } else {
            Some(format!("{} · {target_abbr}", v.badge))
        }
    } else if !is_stop && !v.badge.is_empty() && !v.badge.eq_ignore_ascii_case("CRAFT") {
        if let Some(ref cue) = next_step_cue {
            Some(format!("{} {cue}", v.badge))
        } else {
            Some(v.badge.clone())
        }
    } else if !is_stop {
        next_step_cue
    } else if is_stop {
        if !has_live_comps {
            if comp_parts.is_empty() {
                Some("[F9] Live Comps".to_string())
            } else {
                Some(format!("{} · [F9] Live Comps", comp_parts.join(" · ")))
            }
        } else if !comp_parts.is_empty() {
            Some(comp_parts.join(" · "))
        } else {
            None
        }
    } else {
        None
    };

    // Transparent math formatted cleanly for Direct2D hit/miss band
    let hit_miss_line = if !is_stop && !v.transparent_summary.trim().is_empty() {
        Some(v.transparent_summary.replace(" / ", " · "))
    } else {
        None
    };
    let is_high_variance = !is_stop
        && (v.hit_prob < 0.35
            || (report.pricing.fair_div >= 0.50
                && v.expected_downside_div >= report.pricing.fair_div * 0.25));

    // Runner-up #2 and #3 for footer
    let fmt_alt = |m: &poe2_merchant::craft_advisor::AdvisorMove| -> (String, Option<String>, String, bool) {
        let (r_omen, r_curr) =
            poe2_core::icons::resolve_move_icon_names(&m.action_label, &m.short_name, &m.move_id);
        let r_icon = r_curr.or(r_omen);
        let alt_stop = m.move_id == "stop" || m.badge.eq_ignore_ascii_case("STOP");
        let r_val = if alt_stop {
            poe2_merchant::format_listable_price(m.ev_div, cpd)
        } else {
            fmt_hud_craft_delta(m.net_div, cpd)
        };
        let r_div = r_val.ends_with('d');
        (m.short_name.clone(), r_icon, r_val, r_div)
    };
    let (runner_up_name, runner_up_icon_name, runner_up_net, runner_up_is_div) =
        if let Some(m2) = report.alternatives.get(1) {
            let (nm, ic, net, is_d) = fmt_alt(m2);
            (Some(nm), ic, Some(net), is_d)
        } else {
            (None, None, None, false)
        };
    let (runner_up2_name, runner_up2_icon_name, runner_up2_net) =
        if let Some(m3) = report.alternatives.get(2) {
            let (nm, ic, net, _) = fmt_alt(m3);
            (Some(nm), ic, Some(net))
        } else {
            (None, None, None)
        };

    // Hideout merchant ask snipe badge (Note: ~b/o ...)
    let (listed_ask_div, snipe_badge, snipe_tier) =
        if let Some((ask_d, ask_lbl)) = crate::craft_lab_worker::parse_listed_ask_from_raw(raw_text, cpd, epd) {
            let profit = v.ev_div - ask_d;
            let (badge, tier) = if profit >= 2.0 {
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

    // Parse once for both mod rows and Perfect Iron Rune ES projection (avoids duplicate parse).
    let parsed_for_hud = if report.rarity.eq_ignore_ascii_case("normal") || raw_text.trim().is_empty() {
        None
    } else {
        let empty_db = Poe2Db::empty();
        let db_ref = poe2db.unwrap_or(&empty_db);
        poe2_craft_solver::parse_poe2_item(raw_text, db_ref).ok()
    };
    let projected_es_perfect = parsed_for_hud.as_ref().map_or(report.projected_es, |parsed| {
        let (root, meta) = poe2_craft_solver::state_from_parsed(parsed);
        if poe2_craft_solver::is_attack_weapon_slot(meta.slot_id) {
            0
        } else {
            let (perf_es, _, _) = poe2_craft_solver::projected_defences(&root, &meta, true);
            perf_es.max(report.projected_es)
        }
    });

    // Data-driven `CLIFF:` warning prioritized above unfinished Q20+Iron finish note, legacy
    // ES cliff tip, and on-demand `[F9] Live Comps` hint on craft cards.
    let data_cliff_tip = report
        .warnings
        .iter()
        .find_map(|w| format_cliff_warning_tip(w));
    let cliff_tip = if let Some(tip) = data_cliff_tip {
        Some(tip)
    } else if let Some(ref note) = report.pricing.unfinished_finish_note {
        let base: String = note.chars().take(54).collect();
        if !is_stop && !is_preview && !has_live_comps {
            Some(format!("{} · [F9] Live", base.chars().take(38).collect::<String>()))
        } else {
            Some(base)
        }
    } else if report.pricing.fair_div >= 3.0 || v.ev_div >= 5.0 {
        let es_tip = poe2_core::models::detect_es_cliff_tip(
            report.projected_es,
            projected_es_perfect,
            report.quality,
            report.is_corrupted,
        );
        if es_tip.is_some() {
            es_tip
        } else if !is_stop && !is_preview && !has_live_comps {
            Some("[F9] Live Comps".to_string())
        } else {
            None
        }
    } else if !is_stop && !is_preview && !has_live_comps {
        Some("[F9] Live Comps".to_string())
    } else {
        None
    };

    // Echoes YES/NO callout when comparing `unveil_echoes` vs `unveil_required`, plus promoted
    // `PICK:` banner from `v.top_mod_odds` on unveil/desecrate moves.
    let (echo_callout, echo_recommended) = if matches!(
        v.move_id.as_str(),
        "unveil_required" | "unveil_echoes"
    ) {
        let echo_mv = report
            .alternatives
            .iter()
            .find(|m| m.move_id == "unveil_echoes")
            .or_else(|| (v.move_id == "unveil_echoes").then_some(v));
        let plain_mv = report
            .alternatives
            .iter()
            .find(|m| m.move_id == "unveil_required")
            .or_else(|| (v.move_id == "unveil_required").then_some(v));
        if let (Some(em), Some(pm)) = (echo_mv, plain_mv) {
            let delta_d = em.net_div - pm.net_div;
            let rec = v.move_id == "unveil_echoes" || delta_d > 0.0;
            let tag = if rec { "YES" } else { "NO" };
            (
                Some(format!("ECHO: {tag} ({})", fmt_hud_craft_delta(delta_d, cpd))),
                Some(rec),
            )
        } else {
            (None, None)
        }
    } else {
        (None, None)
    };
    let (unveil_picks, unveil_pick_hint) = if is_stop {
        (Vec::new(), None)
    } else {
        build_unveil_pick_banner(v, echo_recommended)
    };

    let warning_short = if let Some(ref reason) = lock_reason {
        Some(format!("{reason} · LOCKED"))
    } else if let Some(ref sn) = spread_note {
        Some(sn.clone())
    } else {
        report
            .warnings
            .iter()
            .find(|w| w.contains("DO NOT") || w.contains("TRAP"))
            .map(|w| w.chars().take(40).collect())
    };

    let mod_rows = parsed_for_hud.as_ref().map_or_else(Vec::new, |parsed| {
        build_v3_mod_rows_from_parsed(parsed, &v.target_slot, &v.target_mod, &v.move_id, is_stop)
    });
    let target_is_prefix = if is_stop {
        None
    } else if v.target_slot.starts_with('P') || v.target_slot.starts_with('p') {
        Some(true)
    } else if v.target_slot.starts_with('S') || v.target_slot.starts_with('s') {
        Some(false)
    } else {
        None
    };
    let target_is_fill = !is_stop && v.target_mod.to_ascii_lowercase().contains("open");
    let is_jackpot = poe2_core::models::is_jackpot_craft(report.pricing.fair_div, v.ev_div);

    let live_comps_count = report
        .pricing
        .live_comps
        .as_ref()
        .map_or(0, |lc| lc.comp_count);
    let live_comps_min_d = (report.pricing.fast_div > 0.0).then_some(report.pricing.fast_div);
    let live_comps_max_d = report
        .pricing
        .live_comps
        .as_ref()
        .and_then(|lc| lc.q75_div.or(lc.median_div));

    let subtitle_rhs = if !is_stop && !v.target_mod.is_empty() {
        format!(
            "Target: {} · {} · i{}",
            abbreviate_hud_mod_text(&v.target_mod),
            report.base_type,
            report.ilvl
        )
    } else {
        format!("{} · i{} · {src_label} ({rel_str})", report.base_type, report.ilvl)
    };

    let craft_hud = poe2_core::models::HudCraftCard {
        item_name: item_title.clone(),
        base_type: report.base_type.clone(),
        slot_key: report.slot_key.clone(),
        p_filled: report.prefixes,
        p_max: report.max_prefixes.max(1),
        s_filled: report.suffixes,
        s_max: report.max_suffixes.max(1),
        target_is_prefix,
        target_is_fill,
        target_mod_text: v.target_mod.chars().take(42).collect(),
        comp_confidence,
        local_k_comps: live_comps_count as u32,
        omen_icon_name,
        omen_icon_names,
        currency_icon_name,
        move_name: v.short_name.clone(),
        move_subline,
        net_is_div: net_str.ends_with('d'),
        net_positive: v.net_div >= 0.0,
        net_str,
        ev_is_div: ev_str.ends_with('d'),
        ev_str,
        cost_is_div: cost_str.ends_with('d'),
        cost_str,
        list_price,
        list_is_div,
        is_stop,
        vendor_for_gold,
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
        valuation_source: if report.pricing.source == V3PriceSource::LocalModel {
            let conf = report
                .pricing
                .ml_estimate
                .as_ref()
                .map_or(0, |e| e.confidence);
            format!("Local · c{conf}")
        } else {
            src_label.to_string()
        },
        surface_age_secs: None,
        live_comps_count,
        live_comps_min_d,
        live_comps_max_d,
        lock_reason,
        rarity: if report.rarity.is_empty() {
            "Rare".to_string()
        } else {
            report.rarity.clone()
        },
        echo_callout,
        echo_recommended,
        unveil_picks,
        unveil_pick_hint,
        listed_ask_div,
        snipe_badge,
        snipe_tier,
        min_net_note: None,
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
        elapsed_ms: report.elapsed_ms,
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
        ("Energy Shield", "ES"),
        ("Movement Speed", "Move Spd"),
        ("Resistance", "Res"),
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

    let card_local = poe2_win::overlay::compute_unveil_card_rect(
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
/// Reforging Bench modal positions.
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
/// OCR (hides our HUD from capture for ~30ms via `WDA_EXCLUDEFROMCAPTURE`; `hud` is `Some` only while
/// a scene is on screen).
fn capture_region_excluding_hud<'a>(
    crop_box: poe2_core::models::PixelBox,
    capturer: &'a mut poe2_win::capture::win::GdiCapturer,
    hud: Option<&dyn HudSurface>,
) -> anyhow::Result<&'a poe2_cv::ImageBgr> {
    if let Some(h) = hud {
        h.set_capture_visible(false);
        std::thread::sleep(Duration::from_millis(30));
    }
    let captured = capturer.capture(crop_box);
    if let Some(h) = hud {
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
    hud: Option<&dyn HudSurface>,
    price_book: &poe2_core::market::PriceBook,
    t0: Instant,
) -> Option<poe2_core::models::ExpeditionOverlayCard> {
    let crop_box = expedition_crop_box(client_box);
    let frame = match capture_region_excluding_hud(crop_box, capturer, hud) {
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

/// Map a V3 [`V3UnveilReport`] into a top-to-bottom ordered [`poe2_core::models::HudUnveilCard`].
pub(crate) fn hud_unveil_card_from_v3(
    mut urep: V3UnveilReport,
    modal_title: String,
    ilvl: u8,
    cpd: f64,
    modal_right_x: Option<i32>,
    choice_y_centers: Vec<i32>,
    elapsed_ms: u64,
) -> poe2_core::models::HudUnveilCard {
    // Keep HUD rows in exact top-to-bottom on-screen box order (#1, #2, #3 matching in-game boxes!)
    urep.options.sort_by_key(|o| o.index);
    let is_forgemark =
        urep.is_forgemark_reveal || modal_title.eq_ignore_ascii_case("REFORGING BENCH");
    let effective_modal_title = if is_forgemark {
        "REFORGING BENCH".to_string()
    } else if modal_title.trim().is_empty() {
        "WELL OF SOULS".to_string()
    } else {
        modal_title
    };
    let tier_label = if is_forgemark { "F" } else { "D" };
    let mod_side = if urep.unveil_side.eq_ignore_ascii_case("prefix") {
        "P"
    } else if urep.unveil_side.eq_ignore_ascii_case("suffix") {
        "S"
    } else {
        ""
    };
    let best_idx = urep.best_index;
    let hud_choices: Vec<poe2_core::models::HudUnveilChoice> = urep
        .options
        .into_iter()
        .filter(|o| !o.option_text.trim().is_empty())
        .map(|o| {
            let is_best = o.index == best_idx;
            let delta_label = fmt_hud_craft_delta(o.delta_vs_second_div, cpd);
            let sell_div = if o.sell_div > 0.0 {
                o.sell_div
            } else {
                o.value_div
            };
            let mdp_ev_div = o.continuation_ev_div.max(sell_div).max(o.value_div);
            let ev_div = sell_div.max(mdp_ev_div);
            poe2_core::models::HudUnveilChoice {
                box_index: o.index + 1,
                rank: o.rank,
                is_best,
                tier_label: tier_label.to_string(),
                mod_side: mod_side.to_string(),
                mod_text: o.option_text,
                list_price: fmt_hud_craft_val(sell_div, cpd),
                sell_div,
                mdp_ev_div,
                delta_label,
                ev_div,
            }
        })
        .collect();

    let reroll_ev_div = if is_forgemark { 0.0 } else { urep.reroll_ev_div };
    let recommend_reroll = !is_forgemark && urep.recommend_echoes_reroll;

    poe2_core::models::HudUnveilCard {
        modal_title: effective_modal_title,
        item_name: urep.item_name,
        base_type: urep.base_type,
        slot_key: urep.slot_key,
        ilvl,
        reroll_ev_div,
        recommend_reroll,
        verdict_banner: urep.verdict_banner,
        choices: hud_choices,
        elapsed_ms,
        modal_right_x,
        choice_y_centers,
    }
}

/// Capture the Well of Souls / Reforging Bench modal region (cleanly excluding our HUD via
/// `WDA_EXCLUDEFROMCAPTURE`), run positioned WinRT OCR, and evaluate the 3 choices via
/// [`evaluate_well_unveil_v3`] (`~150ms` parallel normalized `poe2price`).
/// Invoked strictly on manual `Ctrl+C` (veiled items) or `F8`.
#[allow(clippy::too_many_arguments)]
pub(crate) fn capture_and_build_unveil_card(
    client_box: poe2_core::models::PixelBox,
    item_text: &str,
    capturer: &mut poe2_win::capture::win::GdiCapturer,
    ocr: &WinRtOcr,
    hud: Option<&dyn HudSurface>,
    state_dir: &Path,
    data_dir: &Path,
    league: &str,
    price_book: &poe2_core::market::PriceBook,
    poe2db_cache: &mut Option<(PathBuf, std::time::SystemTime, Poe2Db)>,
    t0: Instant,
) -> Option<poe2_core::models::HudUnveilCard> {
    let crop_box = center_unveil_crop_box(client_box);
    let frame = match capture_region_excluding_hud(crop_box, capturer, hud) {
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
        poe2db_cache,
        t0,
    )
}

/// Run positioned WinRT OCR on a captured modal frame, extract the 2–3 unveil/forgemark choices,
/// and rank them via V3 [`evaluate_well_unveil_v3`] (`~150ms` parallel normalized `poe2price`).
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
    poe2db_cache: &mut Option<(PathBuf, std::time::SystemTime, Poe2Db)>,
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
        if let Some(layout) =
            poe2_craft_solver::unveil::parse_well_of_souls_ocr_positioned_with_layout(
                &positioned,
                frame.width as f32,
                frame.height as f32,
            )
        {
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
    let poe2db = load_poe2db_cached(state_dir, data_dir, league, poe2db_cache);
    let empty_db = Poe2Db::empty();
    let db_ref = poe2db.unwrap_or(&empty_db);
    let sprices = crate::craft_lab_worker::solver_prices_from_book(price_book);
    let cpd = sprices.effective_cpd();
    let league_dir = league_state_dir(state_dir, league);

    let ctx = V3UnveilContext {
        league,
        league_dir: &league_dir,
        pdb: db_ref,
        prices: &sprices,
        no_cache: false,
        bin_override: None,
        is_reforging_bench: detected_modal == poe2_craft_solver::RevealModalKind::ReforgingBench,
    };
    let urep = match evaluate_well_unveil_options_v3(item_text, &choices, &ctx) {
        Ok(r) => r,
        Err(e) => {
            tracing::warn!(error = %e, choices = ?choices, "V3 unveil choice ranking failed");
            return None;
        }
    };

    let ilvl = poe2_craft_solver::parse_poe2_item(item_text, db_ref)
        .map(|p| p.ilvl)
        .unwrap_or(0);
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

    let elapsed_ms = t0.elapsed().as_millis() as u64;
    let card = hud_unveil_card_from_v3(
        urep,
        modal_title,
        ilvl,
        cpd,
        modal_right_x,
        choice_y_centers,
        elapsed_ms,
    );

    tracing::info!(
        modal = %card.modal_title,
        slot = %card.slot_key,
        ilvl = card.ilvl,
        verdict = %card.verdict_banner,
        recommend_reroll = card.recommend_reroll,
        elapsed_ms,
        "ranked V3 unveil modal choices"
    );

    Some(card)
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
        let db = match Poe2Db::load_from_file(&path) {
            Ok(db) => db,
            Err(err) => {
                tracing::warn!(
                    error = %err,
                    path = %path.display(),
                    "failed to load local PoE2 1.0 poe2db_1_0.json"
                );
                return None;
            }
        };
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
    item: &poe2_core::rare::ClipboardItem,
    book: Option<&CraftPriceBook>,
    comps: Option<&MarketCompBook>,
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
    let matched = evaluate_rare_price_unified(item, rules, comps);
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
            let det = format!("{roll_tag} · {} live comps{floor_part}", lc.comp_count);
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
    use poe2_merchant::craft_advisor::{AdvisorMove, OutcomeDetail, V3UnveilOption};
    use poe2_merchant::live_comps::LiveCompsResult;
    use poe2_merchant::poe2price::Poe2PriceEstimate;
    use poe2_merchant::v3_pricer::V3PriceVerdict;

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
    fn build_v3_advisor_hud_card_shows_unified_price_transparent_math_finish_note_and_spread() {
        let raw = "\
Item Class: Amulets
Rarity: Rare
Spirit Knot
Solar Amulet
--------
Item Level: 82
--------
+45 to Spirit
+3 to Level of all Minion Skills
+38% to Fire Resistance";

        let mv1 = AdvisorMove {
            move_id: "breach_essence".into(),
            short_name: "Essence of the Breach".into(),
            action_label: "Essence of the Breach + 34x Necrotic Catalyst".into(),
            badge: "CRAFT".into(),
            target_slot: "S3".into(),
            target_mod: "+38% to Fire Resistance".into(),
            cost_div: 1.5,
            ev_div: 15.5,
            net_div: 4.5,
            hit_prob: 0.67,
            expected_downside_div: 2.0,
            transparent_summary: "67% keep Spirit (17.2d) / 33% miss (1.9d) -> Net +4.5d".into(),
            outcomes: vec![
                OutcomeDetail {
                    label: "Keep Spirit".into(),
                    prob: 0.67,
                    value_div: 17.2,
                    is_hit: true,
                    synthesized_text: None,
                    continuation_confidence: None,
                },
                OutcomeDetail {
                    label: "Remove Spirit".into(),
                    prob: 0.33,
                    value_div: 1.9,
                    is_hit: false,
                    synthesized_text: None,
                    continuation_confidence: None,
                },
            ],
            plan_steps: vec!["Apply Essence of the Breach".into()],
            top_mod_odds: Vec::new(),
            ..Default::default()
        };
        let mv2 = AdvisorMove {
            move_id: "stop".into(),
            short_name: "Sell As-Is".into(),
            action_label: "STOP & Sell As-Is".into(),
            badge: "STOP".into(),
            ev_div: 11.0,
            net_div: 0.0,
            hit_prob: 1.0,
            transparent_summary: "Sell As-Is (11.00d)".into(),
            ..Default::default()
        };

        let rep = CraftAdvisorReport {
            item_name: "Spirit Knot".into(),
            base_type: "Solar Amulet".into(),
            slot_key: "Amulet".into(),
            rarity: "Rare".into(),
            ilvl: 82,
            quality: 0,
            sockets: 0,
            prefixes: 1,
            suffixes: 2,
            max_prefixes: 3,
            max_suffixes: 3,
            observed_es: 0,
            projected_es: 0,
            pricing: V3PriceVerdict {
                fair_div: 11.0,
                fast_div: 9.5,
                as_is_ml_div: 3.5,
                ml_estimate: Some(Poe2PriceEstimate {
                    price_div: 3.5,
                    confidence: 78,
                    ..Default::default()
                }),
                live_comps: Some(LiveCompsResult {
                    comp_count: 8,
                    floor_div: Some(9.0),
                    q25_div: Some(10.0),
                    median_div: Some(11.5),
                    q75_div: Some(13.0),
                    reliability: PriceReliability::High,
                    ..Default::default()
                }),
                source: V3PriceSource::LiveCompsAndMl,
                reliability: PriceReliability::High,
                unfinished_finish_note: Some(
                    "Unfinished Q0 2S (170 -> 265 ES after Q20 + Iron)".into(),
                ),
                ..Default::default()
            },
            verdict: mv1.clone(),
            alternatives: vec![mv1, mv2],
            warnings: Vec::new(),
            elapsed_ms: 140,
            ..Default::default()
        };

        let card = build_v3_advisor_hud_card(&rep, raw, None, 25.0, 250.0, 500, 500);
        let hl = card.price_headline.as_deref().unwrap_or("");
        assert!(hl.contains("Essence of the Breach") && hl.contains("Live Trade2") && hl.contains("High"));
        let det = card.price_detail.as_deref().unwrap_or("");
        assert!(det.contains("67% keep Spirit"));
        assert!(det.contains("Live 9.00d–11.50d (8 comps)"));
        assert!(det.contains("ML 3.50d (78%)"));

        let ch = card.craft_hud.expect("craft_hud");
        assert_eq!(ch.list_price, "11d");
        assert_eq!(ch.valuation_source, "Live Trade2");
        assert_eq!(ch.comp_confidence, "HIGH");
        assert_eq!(ch.runner_up_name.as_deref(), Some("Sell As-Is"));
        assert!(ch.hit_miss_line.as_deref().unwrap_or("").contains("67% keep Spirit"));
        assert!(ch.cliff_tip.as_deref().unwrap_or("").contains("170 -> 265 ES"));
        // 11.5d live vs 3.5d ML (>= 2.5x && >= 3d) -> subtle spread note in warning_short (NOT screaming red snipe_badge)
        assert!(ch.warning_short.as_deref().unwrap_or("").contains("Spread: Live"));
        assert!(ch.snipe_badge.is_none());
    }

    #[test]
    fn build_v3_advisor_hud_card_renders_stage_a_preview_with_subtle_live_comps_badge() {
        let raw = "\
Item Class: Gloves
Rarity: Rare
Phoenix Clutches
Sirenscale Gloves
--------
Energy Shield: 170 (augmented)
--------
Sockets: S S
--------
Item Level: 82
--------
+81 to maximum Energy Shield
25% increased Energy Shield
+38% to Fire Resistance";

        let preview_mv = AdvisorMove {
            move_id: "preview".into(),
            short_name: "ML Estimate".into(),
            action_label: "Fetching live Trade2 comps + craft EV…".into(),
            badge: "PREVIEW".into(),
            ev_div: 8.4,
            net_div: 0.0,
            hit_prob: 1.0,
            transparent_summary: "Fetching live Trade2 comps + craft EV…".into(),
            ..Default::default()
        };
        let rep = CraftAdvisorReport {
            item_name: "Phoenix Clutches".into(),
            base_type: "Sirenscale Gloves".into(),
            slot_key: "Gloves (INT)".into(),
            rarity: "Rare".into(),
            ilvl: 82,
            quality: 0,
            sockets: 2,
            prefixes: 2,
            suffixes: 1,
            max_prefixes: 3,
            max_suffixes: 3,
            observed_es: 170,
            projected_es: 264,
            pricing: V3PriceVerdict {
                fair_div: 8.4,
                fast_div: 6.55,
                as_is_ml_div: 1.2,
                projected_ml_div: Some(8.5),
                ml_estimate: Some(Poe2PriceEstimate {
                    price_div: 8.4,
                    confidence: 72,
                    ..Default::default()
                }),
                source: V3PriceSource::MlPrior,
                reliability: PriceReliability::Low,
                ..Default::default()
            },
            verdict: preview_mv.clone(),
            alternatives: vec![preview_mv],
            warnings: Vec::new(),
            elapsed_ms: 145,
            ..Default::default()
        };

        let card = build_v3_advisor_hud_card(&rep, raw, None, 25.0, 250.0, 500, 500);
        assert!(card.slot.contains("PREVIEW"));
        assert!(
            card.price_headline
                .as_deref()
                .unwrap_or("")
                .contains("Live comps + craft EV…")
        );
        let ch = card.craft_hud.expect("craft_hud");
        assert!(ch.is_stop);
        assert!(!ch.vendor_for_gold);
        assert_eq!(ch.move_name, "ML Estimate");
        assert_eq!(ch.move_subline.as_deref(), Some("Live comps + craft EV…"));
        assert_eq!(ch.list_price, "8d");
        assert_eq!(ch.p_filled, 2);
        assert_eq!(ch.s_filled, 1);

        // Frame 0 instant loading skeleton card (<1ms local parse, zero network)
        let mut loading = build_v3_instant_loading_hud_card(raw, None, 500, 500, 4)
            .expect("instant loading card");
        assert!(loading.slot.contains("LOADING"));
        let lch = loading.craft_hud.as_ref().expect("loading craft_hud");
        assert_eq!(lch.move_name, "Checking…");
        assert_eq!(lch.list_price, "Est…");
        assert_eq!(lch.p_filled, 2);
        assert_eq!(lch.s_filled, 1);
        assert_eq!(lch.mod_rows.len(), 6);
        assert!(lch.move_subline.as_deref().unwrap_or("").contains("[F9] Live Comps"));

        // Pressing F9 stamps "Fetching Live Trade2 Comps…" immediately
        mark_hud_card_fetching_live_comps(&mut loading);
        let fch = loading.craft_hud.as_ref().expect("fetching craft_hud");
        assert_eq!(fch.valuation_source, "Fetching Live…");
        assert_eq!(fch.move_subline.as_deref(), Some("Fetching Live Trade2 Comps…"));
    }

    #[test]
    fn hud_unveil_card_from_v3_orders_top_to_bottom_and_sets_reroll_flag() {
        let urep = V3UnveilReport {
            item_name: "Dread Grip".into(),
            base_type: "Sirenscale Gloves".into(),
            slot_key: "Gloves (INT)".into(),
            best_index: 1,
            best_value_div: 14.5,
            margin_over_second_div: 5.5,
            base_value_div: 6.0,
            echoes_cost_div: 1.2,
            reroll_ev_div: 10.2,
            is_forgemark_reveal: false,
            unveil_side: "prefix".into(),
            recommend_echoes_reroll: false,
            verdict_banner: "PICK Box#2 (14.50d, +5.50d) — Beats Reroll (avg 10.20d)".into(),
            options: vec![
                V3UnveilOption {
                    index: 1,
                    rank: 1,
                    option_text: "+52 to maximum Energy Shield".into(),
                    value_div: 14.5,
                    sell_div: 11.0,
                    continuation_ev_div: 14.5,
                    continuation_move: Some("Essence of Horror".into()),
                    delta_vs_second_div: 5.5,
                    synthesized_text: String::new(),
                },
                V3UnveilOption {
                    index: 2,
                    rank: 2,
                    option_text: "+38% to Fire Resistance".into(),
                    value_div: 9.0,
                    sell_div: 9.0,
                    continuation_ev_div: 9.0,
                    continuation_move: None,
                    delta_vs_second_div: -5.5,
                    synthesized_text: String::new(),
                },
                V3UnveilOption {
                    index: 0,
                    rank: 3,
                    option_text: "+12 to Accuracy Rating".into(),
                    value_div: 6.2,
                    sell_div: 6.2,
                    continuation_ev_div: 6.2,
                    continuation_move: None,
                    delta_vs_second_div: -8.3,
                    synthesized_text: String::new(),
                },
            ],
            elapsed_ms: 130,
        };
        let card = hud_unveil_card_from_v3(
            urep,
            "WELL OF SOULS".into(),
            82,
            25.0,
            Some(1200),
            vec![500, 620, 740],
            135,
        );
        assert_eq!(card.modal_title, "WELL OF SOULS");
        assert_eq!(card.choices.len(), 3);
        assert_eq!(card.choices[0].box_index, 1);
        assert_eq!(card.choices[1].box_index, 2);
        assert!(card.choices[1].is_best);
        assert_eq!(card.choices[1].tier_label, "D");
        assert_eq!(card.choices[1].mod_side, "P");
        assert_eq!(card.choices[1].list_price, "11.00d");
        assert!((card.choices[1].sell_div - 11.0).abs() < 1e-6);
        assert!((card.choices[1].mdp_ev_div - 14.5).abs() < 1e-6);
        assert!((card.choices[1].ev_div - 14.5).abs() < 1e-6);
        assert_eq!(card.choices[1].delta_label, "+5.50d");
        assert!((card.reroll_ev_div - 10.2).abs() < 1e-6);
        assert!(!card.recommend_reroll);
    }

    #[test]
    fn hud_unveil_card_from_v3_marks_forgemark_reveal_as_reforging_bench_with_f_badge_and_zero_reroll() {
        let urep = V3UnveilReport {
            item_name: "Brimstone Stride".into(),
            base_type: "Sekhema Sandals".into(),
            slot_key: "Boots (INT)".into(),
            best_index: 0,
            best_value_div: 18.0,
            margin_over_second_div: 6.0,
            base_value_div: 10.0,
            echoes_cost_div: 0.0,
            reroll_ev_div: 25.0, // Even if somehow nonzero, Forgemark card must suppress reroll!
            is_forgemark_reveal: true,
            unveil_side: "suffix".into(),
            recommend_echoes_reroll: true,
            verdict_banner: "PICK Box#1 (18.00d, +6.00d over 2nd)".into(),
            options: vec![
                V3UnveilOption {
                    index: 0,
                    rank: 1,
                    option_text: "+24% to Chaos Resistance".into(),
                    value_div: 18.0,
                    sell_div: 18.0,
                    continuation_ev_div: 18.0,
                    continuation_move: None,
                    delta_vs_second_div: 6.0,
                    synthesized_text: String::new(),
                },
                V3UnveilOption {
                    index: 1,
                    rank: 2,
                    option_text: "+35% to Cold Resistance".into(),
                    value_div: 12.0,
                    sell_div: 12.0,
                    continuation_ev_div: 12.0,
                    continuation_move: None,
                    delta_vs_second_div: -6.0,
                    synthesized_text: String::new(),
                },
            ],
            elapsed_ms: 14,
        };
        let card = hud_unveil_card_from_v3(
            urep,
            "WELL OF SOULS".into(),
            82,
            25.0,
            Some(1200),
            vec![500, 620],
            15,
        );
        assert_eq!(card.modal_title, "REFORGING BENCH");
        assert_eq!(card.reroll_ev_div, 0.0);
        assert!(!card.recommend_reroll);
        assert_eq!(card.choices[0].tier_label, "F");
        assert_eq!(card.choices[0].mod_side, "S");
        assert_eq!(card.choices[1].tier_label, "F");
        assert_eq!(card.choices[1].mod_side, "S");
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

        sheet.done_ids.push("b".into());
        let (pending2, second) = next_pending_reprice_tab(&sheet, Some("Boots"));
        assert_eq!(pending2, vec!["Gloves"]);
        assert_eq!(second, Some((0, "Gloves".into())));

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
        assert!(msg.starts_with("Trade2 cooling down (10m "), "got: {msg}");
        assert!(msg.contains("showing cached sheet"), "msg={msg}");
        assert!(!msg.to_ascii_lowercase().contains("failed"), "msg={msg}");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn minion_mods_abbreviate_uniquely() {
        assert_eq!(
            abbreviate_hud_mod_text("Minions have 34% increased Critical Hit Chance"),
            "Minions +34% Crit Chance"
        );
        assert_eq!(
            abbreviate_hud_mod_text("Minions have 24% increased Critical Damage Bonus"),
            "Minions +24% Crit Dmg"
        );
        assert_eq!(
            abbreviate_hud_mod_text("Minions have 8% increased Attack and Cast Speed"),
            "Minions +8% Atk/Cast Spd"
        );
        assert_eq!(
            abbreviate_hud_mod_text("Minions have +19% to all Elemental Resistances"),
            "Minions +19% All Ele Res"
        );
    }

    #[test]
    fn unveil_crop_box_covers_both_left_of_inventory_and_centered_modals() {
        let b1440 = center_unveil_crop_box(poe2_core::models::PixelBox::new(0, 0, 2560, 1440));
        assert!(b1440.x <= 320 && b1440.x + b1440.width >= 1850);
        assert!(b1440.y <= 120 && b1440.y + b1440.height >= 1250);
        let b1080 = center_unveil_crop_box(poe2_core::models::PixelBox::new(0, 0, 1920, 1080));
        assert!(b1080.x <= 220 && b1080.x + b1080.width >= 1450);
        let buw32 = center_unveil_crop_box(poe2_core::models::PixelBox::new(0, 0, 5120, 1440));
        assert!(buw32.x >= 832 && buw32.x <= 1250);
    }

    #[test]
    fn f8_unveil_item_selection_prevents_stale_item_mismatch() {
        let veiled_a = "Item Class: Boots\nRarity: Rare\nItem A\nSekhema Sandals\n--------\nItem Level: 82\n--------\nDesecrated Prefix";
        let unveiled_b = "Item Class: Gloves\nRarity: Rare\nItem B\nSirenscale Gloves\n--------\nItem Level: 82\n--------\n+42 to maximum Energy Shield";
        let veiled_b = "Item Class: Gloves\nRarity: Rare\nItem B\nSirenscale Gloves\n--------\nItem Level: 82\n--------\nDesecrated Suffix";

        assert_eq!(
            select_f8_unveil_item_text(Some(veiled_b), Some(veiled_a)).as_deref(),
            Some(veiled_b)
        );
        assert_eq!(select_f8_unveil_item_text(Some(unveiled_b), Some(veiled_a)), None);
        assert_eq!(
            select_f8_unveil_item_text(Some("@Player Hi, I would like to buy"), Some(veiled_a))
                .as_deref(),
            Some(veiled_a)
        );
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
            divine_rerolls_mod_identity: false,
            divine_reroll_sources: Vec::new(),
            divine_warning: None,
            mod_rolls: Vec::new(),
        };
        let pending = build_unique_price_hud_card(&roll, Some(1.5), None, true, 25.0, 100, 100, 3);
        assert!(pending.price_headline.as_deref().unwrap_or("").contains("HIGH-ROLL 92%"));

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

    #[test]
    fn local_model_hud_card_displays_local_conf_badge_and_f9_live_comps_hint() {
        let report = poe2_merchant::CraftAdvisorReport {
            item_name: "Storm Loop".into(),
            base_type: "Sapphire Ring".into(),
            slot_key: "Ring".into(),
            rarity: "Rare".into(),
            ilvl: 82,
            prefixes: 2,
            suffixes: 2,
            max_prefixes: 3,
            max_suffixes: 3,
            pricing: poe2_merchant::V3PriceVerdict {
                fair_div: 1.8,
                fast_div: 1.4,
                as_is_ml_div: 1.8,
                ml_estimate: Some(poe2_merchant::Poe2PriceEstimate {
                    price_ex: 450.0,
                    price_div: 1.8,
                    confidence: 82,
                    ..Default::default()
                }),
                source: V3PriceSource::LocalModel,
                reliability: PriceReliability::Moderate,
                ..Default::default()
            },
            verdict: poe2_merchant::AdvisorMove {
                move_id: "stop".into(),
                short_name: "Sell As-Is".into(),
                action_label: "STOP & Sell As-Is".into(),
                badge: "STOP".into(),
                ev_div: 1.8,
                hit_prob: 1.0,
                transparent_summary: "Sell As-Is at 1.80d".into(),
                ..Default::default()
            },
            ..Default::default()
        };

        let card = build_v3_advisor_hud_card(&report, "", None, 25.0, 250.0, 200, 200);
        let craft = card.craft_hud.as_ref().expect("craft hud card");
        assert_eq!(craft.valuation_source, "Local · c82");
        assert!(
            craft
                .move_subline
                .as_deref()
                .unwrap_or("")
                .contains("Local · c82")
        );
        assert!(
            craft
                .move_subline
                .as_deref()
                .unwrap_or("")
                .contains("[F9] Live Comps")
        );
        let (badge_lbl, badge_col) = poe2_win::overlay::format_hud_market_badge(craft);
        assert_eq!(badge_lbl, "Local · c82");
        assert_eq!(badge_col, "#7dd3fc");
        assert!(!poe2_win::overlay::is_hud_market_live_fresh(craft));
    }

    #[test]
    fn k23b_hud_card_wires_cliff_tip_pick_banner_echo_next_step_and_preserves_subline_on_failure() {
        use poe2_merchant::craft_advisor::{AdvisorMove, ModOddsEntry};
        use poe2_merchant::v3_pricer::V3PriceVerdict;

        // 1. Data-driven `CLIFF:` warning -> crisp 1-line `cliff_tip` prioritized above legacy tips
        let cliff_warn = "ES CLIFF: 322 ES sits just below a market breakpoint — Q22 (327 ES) jumps GBDT estimate by +7.8d (14.2d -> 22.0d, +55%).";
        assert_eq!(
            format_cliff_warning_tip(cliff_warn).as_deref(),
            Some("ES CLIFF: 322 -> Q22 327 ES (+7.8d)")
        );

        let breach_mv = AdvisorMove {
            move_id: "essence_breach".into(),
            short_name: "Sinistral + Breach".into(),
            action_label: "Omen of Sinistral Crystallisation + Essence of the Breach".into(),
            badge: "ESSENCE".into(),
            target_slot: "P2".into(),
            target_mod: "+12 to Accuracy Rating".into(),
            cost_div: 0.4,
            ev_div: 24.0,
            net_div: 6.5,
            hit_prob: 0.67,
            transparent_summary: "67% hit · 33% miss".into(),
            plan_steps: vec![
                "Apply Sinistral Crystallisation + Essence of the Breach".into(),
                "Next step: Reveal Bloodmark (Rithva) at Reforging Bench (5 mods) (~0.00d -> 24.40d)"
                    .into(),
            ],
            ..Default::default()
        };
        let rep = CraftAdvisorReport {
            item_name: "Doom Grip".into(),
            base_type: "Sirenscale Gloves".into(),
            slot_key: "Gloves (INT)".into(),
            rarity: "Rare".into(),
            ilvl: 82,
            quality: 20,
            sockets: 2,
            prefixes: 2,
            suffixes: 2,
            max_prefixes: 3,
            max_suffixes: 3,
            observed_es: 322,
            projected_es: 322,
            pricing: V3PriceVerdict {
                fair_div: 14.2,
                fast_div: 12.0,
                source: V3PriceSource::LocalModel,
                reliability: PriceReliability::Moderate,
                unfinished_finish_note: Some("Legacy note".into()),
                ..Default::default()
            },
            verdict: breach_mv.clone(),
            alternatives: vec![breach_mv],
            warnings: vec![cliff_warn.to_string()],
            ..Default::default()
        };
        let mut card = build_v3_advisor_hud_card(&rep, "", None, 25.0, 250.0, 400, 400);
        let ch = card.craft_hud.as_ref().expect("craft_hud");
        assert_eq!(
            ch.cliff_tip.as_deref(),
            Some("ES CLIFF: 322 -> Q22 327 ES (+7.8d)")
        );
        let orig_sub = ch.move_subline.clone().expect("move_subline");
        assert!(
            orig_sub.contains("-> Reveal after"),
            "continuation cue must surface in move_subline, got: {orig_sub}"
        );

        // 2. `mark_hud_card_live_comps_failed` preserves `move_subline` and surfaces badge status
        mark_hud_card_live_comps_failed(&mut card, "Trade2 timed out (429)");
        let ch_after = card.craft_hud.as_ref().expect("craft_hud after failure");
        assert_eq!(ch_after.move_subline.as_deref(), Some(orig_sub.as_str()));
        assert_eq!(ch_after.valuation_source, "Live Comps Failed");
        let (badge_lbl, _) = poe2_win::overlay::format_hud_market_badge(ch_after);
        assert_eq!(badge_lbl, "Live failed");
        assert_eq!(
            ch_after.warning_short.as_deref(),
            Some("Live comps failed")
        );

        // 3. `unveil_echoes` vs `unveil_required` populates `unveil_pick_hint` + `echo_callout`
        let echo_mv = AdvisorMove {
            move_id: "unveil_echoes".into(),
            short_name: "Echoes + Unveil (2x3)".into(),
            action_label: "Omen of Abyssal Echoes + Unveil at Well of Souls (2x3 Prefix)".into(),
            badge: "UNVEIL".into(),
            target_slot: "P3".into(),
            target_mod: "Unrevealed Prefix (2x3 Echoes, 12 mods)".into(),
            cost_div: 1.0,
            ev_div: 22.0,
            net_div: 7.0,
            hit_prob: 0.72,
            top_mod_odds: vec![
                ModOddsEntry {
                    mod_text: "+85 to maximum Energy Shield".into(),
                    prob: 0.31,
                    est_value_div: 28.0,
                    is_lord: false,
                },
                ModOddsEntry {
                    mod_text: "100% increased Energy Shield".into(),
                    prob: 0.24,
                    est_value_div: 23.0,
                    is_lord: false,
                },
            ],
            ..Default::default()
        };
        let plain_mv = AdvisorMove {
            move_id: "unveil_required".into(),
            short_name: "Unveil at Well (1x3)".into(),
            action_label: "Unveil at Well of Souls (1x3 Prefix)".into(),
            badge: "UNVEIL".into(),
            target_slot: "P3".into(),
            cost_div: 0.0,
            ev_div: 19.6,
            net_div: 4.6,
            hit_prob: 0.55,
            ..Default::default()
        };
        let unveil_rep = CraftAdvisorReport {
            item_name: "Soul Mantle".into(),
            base_type: "Sirenscale Gloves".into(),
            slot_key: "Gloves (INT)".into(),
            rarity: "Rare".into(),
            ilvl: 82,
            pricing: V3PriceVerdict {
                fair_div: 15.0,
                fast_div: 12.0,
                source: V3PriceSource::LocalModel,
                ..Default::default()
            },
            verdict: echo_mv.clone(),
            alternatives: vec![echo_mv, plain_mv],
            ..Default::default()
        };
        let ucard = build_v3_advisor_hud_card(&unveil_rep, "", None, 25.0, 250.0, 400, 400);
        let uch = ucard.craft_hud.expect("unveil craft_hud");
        assert_eq!(uch.echo_recommended, Some(true));
        assert!(
            uch.echo_callout
                .as_deref()
                .unwrap_or("")
                .starts_with("ECHO: YES (+2.40d)"),
            "got {:?}",
            uch.echo_callout
        );
        let pick = uch.unveil_pick_hint.as_deref().unwrap_or("");
        assert!(
            pick.starts_with("PICK:") && pick.contains("Max ES") && pick.contains("31%"),
            "unexpected unveil_pick_hint: {pick}"
        );
        assert!(pick.contains("Reroll if miss"), "got: {pick}");
    }
}
