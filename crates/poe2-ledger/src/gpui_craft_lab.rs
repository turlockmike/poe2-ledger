//! Native GPUI (`gpui 0.2.2`) **Craft Lab** tab for `PoE2 Crafting Bench`.
//!
//! Answer-first layout:
//! - Slim 3-control top bar: `[Paste Item]` · plain-English live comps badge (click to update) ·
//!   `[Check Trade2]`.
//! - 2-column main card: Left PoE2 Item Mod Card (clean P1–P3 / S1–S3 with target highlight, max 1
//!   warning) | Right Hero Action Pedestal (Orb + Omen sockets, headline profit or 1-click copyable
//!   sell price, plain-English hit odds, and `#2` / `#3` runner-up rows).
//! - Collapsible `▸ Details (D)` drawer (default collapsed): Outcome branches, plain-English risk
//!   (`Bad luck / Typical / Good luck`), `What drives the price`, Live Trade2 Comps, and `[Copy Brief]`.
//! - Compact horizontal Recent Strip (last 5 solved items + `[All (N) ▾]` toggle).

#![cfg(windows)]

use crate::craft_lab_worker::{CraftHistoryEntry, CraftLabSnapshot};
use crate::gpui_app::LedgerApp;
use crate::gpui_primitives::{
    badge_chip, glow_dot, gold_hairline, poe_btn, poe_primary_btn, section_kicker,
    shortcut_hint_strip, status_pill,
};
use crate::web::WebCmd;
use gpui::{
    BoxShadow, ClipboardItem, Context, Div, FontWeight, div, linear_color_stop, linear_gradient,
    point, prelude::*, px, rgb, rgba,
};
use poe2_craft_solver::{
    CompConfidence, MdpSummary, PriceAttr, RankedMove, SolveReport, VisualModSlot,
};
use poe2_merchant::LiveCompsResult;

// PoE2 Obsidian & Antique-Gold Palette
const OBSIDIAN: u32 = 0x0b0a0d;
const STONE_TOP: u32 = 0x161310;
const STONE_BOT: u32 = 0x0e0c0f;
const RECESS_BG: u32 = 0x09080b;
const BORDER: u32 = 0x3a2f1d;
const GOLD_BORDER: u32 = 0x8a6d36;
const GOLD: u32 = 0xc8aa6e;
const GOLD_HI: u32 = 0xf0d79e;
const POE_MOD: u32 = 0x8888ff;
const POE_MOD_DESEC: u32 = 0x7de2a3;
const TEXT: u32 = 0xece6da;
const TEXT_SOFT: u32 = 0xcfc6b6;
const MUTED: u32 = 0x93897a;
const DIM: u32 = 0x6c6356;
const GREEN: u32 = 0x5ce8ab;
const RED: u32 = 0xff6b6b;
const CYAN: u32 = 0x6be4ff;
const AMBER: u32 = 0xf0b94a;
const BLUE: u32 = 0x7ab8e8;
const PURPLE: u32 = 0xb676e6;

#[derive(Debug, Clone, Default)]
pub struct CraftLabUiState {
    pub selected_move_idx: usize,
    pub last_seen_seq: u64,
    pub details_expanded: bool,
    pub show_all_history: bool,
}

/// One-click minimum crafting profit threshold presets surfaced in the Craft Lab header.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MinProfitPreset {
    Off,
    D1,
    D1_5,
    D2,
    D3,
    D5,
}

impl MinProfitPreset {
    pub const ALL: [Self; 6] = [
        Self::Off,
        Self::D1,
        Self::D1_5,
        Self::D2,
        Self::D3,
        Self::D5,
    ];

    pub const fn to_div(self) -> f64 {
        match self {
            Self::Off => 0.0,
            Self::D1 => 1.0,
            Self::D1_5 => 1.5,
            Self::D2 => 2.0,
            Self::D3 => 3.0,
            Self::D5 => 5.0,
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Off => "Off",
            Self::D1 => "1d",
            Self::D1_5 => "1.5d",
            Self::D2 => "2d",
            Self::D3 => "3d",
            Self::D5 => "5d",
        }
    }

    pub fn from_div(v: f64) -> Self {
        if !v.is_finite() || v <= 0.05 {
            Self::Off
        } else if v < 1.25 {
            Self::D1
        } else if v < 1.75 {
            Self::D1_5
        } else if v < 2.5 {
            Self::D2
        } else if v < 4.0 {
            Self::D3
        } else {
            Self::D5
        }
    }
}

/// Format a Divine value cleanly: Chaos under `0.85d`, Divines at or above `0.85d`.
pub fn fmt_craft_value(val_d: f64, cpd: f64) -> String {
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
        let c = val_d * eff_cpd;
        if c.abs() < 10.0 {
            format!("{c:.1}c")
        } else {
            format!("{c:.0}c")
        }
    } else if abs_d >= 100.0 {
        format!("{val_d:.1}d")
    } else {
        format!("{val_d:.2}d")
    }
}

/// Format a signed Divine delta (`+` / `-`), using Chaos under `0.85d` and Divines `>= 0.85d`.
pub fn fmt_craft_delta(delta_d: f64, cpd: f64) -> String {
    if !delta_d.is_finite() {
        return "—".to_string();
    }
    if delta_d.abs() < 1e-4 {
        return "+0c".to_string();
    }
    let sign = if delta_d >= 0.0 { "+" } else { "-" };
    format!("{sign}{}", fmt_craft_value(delta_d.abs(), cpd))
}

/// Format a probabilistic crafting hit rate into plain English.
pub fn format_plain_hit_odds(hit_prob: f64) -> String {
    if !hit_prob.is_finite() || hit_prob <= 0.0 {
        return "Long shot".to_string();
    }
    let p = hit_prob.clamp(0.0, 1.0);
    if p >= 0.99 {
        "100% win".to_string()
    } else if p >= 0.80 {
        format!("~{:.0}% win", (p * 100.0).round())
    } else if p >= 0.70 {
        "About 3 in 4 works".to_string()
    } else if p >= 0.60 {
        "About 2 in 3 works".to_string()
    } else if p >= 0.45 {
        "About 1 in 2 works".to_string()
    } else if p >= 0.29 {
        "About 1 in 3 works".to_string()
    } else if p >= 0.22 {
        "About 1 in 4 works".to_string()
    } else if p >= 0.17 {
        "About 1 in 5 works".to_string()
    } else {
        let pct = (p * 100.0).round().max(1.0);
        format!("{pct:.0}% chance to profit")
    }
}

/// Build a compact 3-line clipboard brief for the currently solved Craft Lab item.
pub fn format_craft_brief_clipboard(report: &SolveReport, cpd: f64) -> String {
    let title = if report.item_name.is_empty() {
        report.base_type.clone()
    } else if report.base_type.is_empty() {
        report.item_name.clone()
    } else {
        format!("{} ({})", report.item_name, report.base_type)
    };
    let top = report.ranked_lines.first();
    let top_ev = top.map(|m| m.ev_d).unwrap_or(report.current_value_d);
    let top_net = top.map(|m| m.gain_d).unwrap_or(0.0);
    let top_move = top
        .map(|m| m.short_name.as_str())
        .unwrap_or("Sell As-Is");
    let is_jackpot = poe2_core::models::is_jackpot_craft(report.current_value_d, top_ev);
    let es_or_dps = if report.projected_es_greater > 0 {
        format!(" | {} ES", report.projected_es_greater)
    } else if report.total_dps > 0.0 {
        format!(" | {:.0} DPS", report.total_dps)
    } else {
        String::new()
    };
    let jp_tag = if is_jackpot { " | ★ JACKPOT" } else { "" };
    let line1 = format!(
        "{title} | {} i{}{es_or_dps}{jp_tag}",
        report.slot_key, report.ilvl
    );
    let line2 = format!(
        "#1 {top_move} | EV {} | Net {} | Sell {}",
        fmt_craft_value(top_ev, cpd),
        fmt_craft_delta(top_net, cpd),
        poe2_merchant::format_listable_price(report.current_value_d, cpd)
    );
    let mut line3_parts: Vec<String> = Vec::new();
    if let Some(ref skip) = report.min_net_skipped {
        line3_parts.push(skip.note.clone());
    } else if let Some(m) = top
        && let Some(ref pick_hint) = m.unveil_pick_hint
        && !pick_hint.trim().is_empty()
    {
        line3_parts.push(pick_hint.clone());
    } else if let Some(m) = top
        && !m.target_mod_text.is_empty()
    {
        line3_parts.push(format!("Target: {}", m.target_mod_text));
    }
    if (report.current_value_d >= 3.0 || top_ev >= 5.0)
        && let Some(tip) = poe2_core::models::detect_es_cliff_tip(
            report.projected_es_greater,
            report.projected_es_perfect,
            report.quality,
            report.corrupted,
        )
    {
        line3_parts.push(format!("ES Cliff: {tip}"));
    }
    if let Some(m2) = report.ranked_lines.get(1)
        && top.is_none_or(|m1| m2.short_name != m1.short_name)
    {
        line3_parts.push(format!(
            "#2 {} ({})",
            m2.short_name,
            fmt_craft_delta(m2.gain_d, cpd)
        ));
    }
    if line3_parts.is_empty() {
        line3_parts.push(format!(
            "Floor q30 {} | {} comps ({})",
            fmt_craft_value(report.current_floor_q30_d, cpd),
            report.local_k_comps,
            report.slots
        ));
    }
    format!("{line1}\n{line2}\n{}", line3_parts.join(" | "))
}

/// Structured Step-1 Hit / Miss payoff split for the Craft Lab hero pedestal.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct HitMissSummary {
    pub hit_prob: f64,
    pub hit_ev_d: f64,
    pub miss_prob: f64,
    pub miss_ev_d: f64,
    pub total_ev_d: f64,
    pub is_high_variance: bool,
}

/// Derive explicit Step-1 Hit / Miss expected values and high-variance warning flag from a
/// probabilistic crafting move's outcome branches (`is_high_variance` when `hit_prob < 35%`
/// or steep downside tail where miss drops below 55% of current item value).
pub fn compute_hit_miss_summary(mv: &RankedMove, current_value_d: f64) -> Option<HitMissSummary> {
    if mv.kind.eq_ignore_ascii_case("stop") || mv.action == "STOP" {
        return None;
    }
    let branches = poe2_merchant::build_outcome_branches(mv, current_value_d);
    if branches.is_empty() {
        return None;
    }
    let hit_prob: f64 = branches
        .iter()
        .filter(|b| b.is_hit)
        .map(|b| b.prob)
        .sum::<f64>()
        .clamp(0.0, 1.0);
    let miss_prob: f64 = branches
        .iter()
        .filter(|b| !b.is_hit)
        .map(|b| b.prob)
        .sum::<f64>()
        .clamp(0.0, 1.0);

    if hit_prob > 0.005 && miss_prob > 0.005 {
        let hit_ev_d = branches
            .iter()
            .filter(|b| b.is_hit)
            .map(|b| b.prob * b.ev_d)
            .sum::<f64>()
            / hit_prob;
        let miss_ev_d = branches
            .iter()
            .filter(|b| !b.is_hit)
            .map(|b| b.prob * b.ev_d)
            .sum::<f64>()
            / miss_prob;
        let steep_downside = miss_prob >= 0.20
            && current_value_d >= 0.50
            && miss_ev_d < current_value_d * 0.55;
        let is_high_variance = hit_prob < 0.35 || steep_downside;
        return Some(HitMissSummary {
            hit_prob,
            hit_ev_d,
            miss_prob,
            miss_ev_d,
            total_ev_d: mv.ev_d,
            is_high_variance,
        });
    }

    // All branches beat as-is: split on move EV so players still see upside vs floor payoff
    let high_prob: f64 = branches
        .iter()
        .filter(|b| b.ev_d >= mv.ev_d - 0.05)
        .map(|b| b.prob)
        .sum::<f64>()
        .clamp(0.0, 1.0);
    let low_prob: f64 = branches
        .iter()
        .filter(|b| b.ev_d < mv.ev_d - 0.05)
        .map(|b| b.prob)
        .sum::<f64>()
        .clamp(0.0, 1.0);
    if high_prob > 0.005 && low_prob > 0.005 {
        let hit_ev_d = branches
            .iter()
            .filter(|b| b.ev_d >= mv.ev_d - 0.05)
            .map(|b| b.prob * b.ev_d)
            .sum::<f64>()
            / high_prob;
        let miss_ev_d = branches
            .iter()
            .filter(|b| b.ev_d < mv.ev_d - 0.05)
            .map(|b| b.prob * b.ev_d)
            .sum::<f64>()
            / low_prob;
        return Some(HitMissSummary {
            hit_prob: high_prob,
            hit_ev_d,
            miss_prob: low_prob,
            miss_ev_d,
            total_ev_d: mv.ev_d,
            is_high_variance: high_prob < 0.35,
        });
    }
    None
}

/// Format a compact relative duration string from seconds (`<1m`, `4m`, `2h`, `1d`).
pub fn fmt_surface_age_short(age_secs: u64) -> String {
    if age_secs < 60 {
        "<1m".to_string()
    } else if age_secs < 3600 {
        format!("{}m", age_secs / 60)
    } else if age_secs < 86_400 {
        format!("{}h", age_secs / 3600)
    } else {
        format!("{}d", age_secs / 86_400)
    }
}

/// Visual status descriptor for the active slot's Live Trade2 Surface in the Craft Lab header.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SurfaceBadgeInfo {
    pub label: String,
    pub dot_color: u32,
    pub fg: u32,
    pub bg: u32,
    pub border: u32,
    pub needs_update: bool,
}

/// Format the Craft Lab header live surface freshness & completeness status badge
/// (e.g. `Ring · Live 4m (12/12)` in emerald, `Focus · Partial 7/8` in amber,
/// `Gloves (STR) · GBDT Offline` in muted gold/coral).
pub fn format_gpui_surface_status(craft_snap: &CraftLabSnapshot) -> SurfaceBadgeInfo {
    let slot = craft_snap
        .report
        .as_ref()
        .map(|r| r.slot_key.as_str())
        .filter(|s| !s.is_empty())
        .unwrap_or("Item");
    let is_live = craft_snap.valuation_source == "LiveSurface" || craft_snap.surface_used;
    if is_live {
        let q_frac = if craft_snap.surface_total_queries > 0 {
            Some((
                craft_snap.surface_populated_queries,
                craft_snap.surface_total_queries,
            ))
        } else {
            None
        };
        let is_stale = craft_snap
            .surface_age_secs
            .is_some_and(|a| a > poe2_merchant::live_surface::LIVE_SURFACE_STALE_WARN_SECS);
        let age_txt = craft_snap
            .surface_age_secs
            .map(fmt_surface_age_short)
            .unwrap_or_else(|| "live".to_string());

        if is_stale {
            let frac = q_frac
                .map(|(p, t)| format!(" ({p}/{t})"))
                .unwrap_or_default();
            return SurfaceBadgeInfo {
                label: format!("{slot} · Stale {age_txt}{frac}"),
                dot_color: AMBER,
                fg: AMBER,
                bg: 0x241b0c,
                border: 0x664e22,
                needs_update: true,
            };
        }

        if let Some((pop, tot)) = q_frac
            && !craft_snap.surface_complete
            && pop < tot
        {
            return SurfaceBadgeInfo {
                label: format!("{slot} · Partial {pop}/{tot} · {age_txt}"),
                dot_color: AMBER,
                fg: AMBER,
                bg: 0x241b0c,
                border: 0x664e22,
                needs_update: true,
            };
        }

        if craft_snap.live_comps_count == 0 {
            return SurfaceBadgeInfo {
                label: format!("{slot} · Est. Only ({age_txt})"),
                dot_color: AMBER,
                fg: AMBER,
                bg: 0x241b0c,
                border: 0x664e22,
                needs_update: true,
            };
        }

        let frac = q_frac
            .map(|(p, t)| format!(" ({p}/{t})"))
            .unwrap_or_else(|| format!(" ({} comps)", craft_snap.live_comps_count));
        return SurfaceBadgeInfo {
            label: format!("{slot} · Live {age_txt}{frac}"),
            dot_color: GREEN,
            fg: GREEN,
            bg: 0x0d2219,
            border: 0x1f5940,
            needs_update: false,
        };
    }

    SurfaceBadgeInfo {
        label: format!("{slot} · GBDT Offline"),
        dot_color: 0xe68a5c,
        fg: AMBER,
        bg: 0x231811,
        border: 0x69422a,
        needs_update: true,
    }
}

/// Format the plain-English market comps badge (never uses `"LIVE 5c"` which reads as 5 chaos).
/// Returns `(label, dot_color, fg, bg, border, needs_update)`.
#[allow(dead_code)]
pub fn format_gpui_market_badge(
    craft_snap: &CraftLabSnapshot,
) -> (String, u32, u32, u32, u32, bool) {
    let fmt_d = |v: f64| -> String {
        if v >= 10.0 || (v - v.round()).abs() < 0.05 {
            format!("{:.0}", v)
        } else {
            format!("{:.1}", v)
        }
    };
    let is_live = craft_snap.valuation_source == "LiveSurface" || craft_snap.surface_used;
    if is_live {
        if let Some(age) = craft_snap.surface_age_secs
            && age > poe2_merchant::live_surface::LIVE_SURFACE_STALE_WARN_SECS
        {
            let hrs = (age as f64 / 3600.0).max(6.0);
            return (
                format!("Outdated ({hrs:.0}h ago) · click to update"),
                AMBER,
                AMBER,
                0x241b0c,
                0x664e22,
                true,
            );
        }
        if craft_snap.live_comps_count == 0 {
            return (
                "Estimate only · click to update".to_string(),
                AMBER,
                AMBER,
                0x241b0c,
                0x664e22,
                true,
            );
        }
        let range = match (craft_snap.live_comps_min_d, craft_snap.live_comps_max_d) {
            (Some(mn), Some(mx)) if mn.is_finite() && mx.is_finite() && mx > 0.0 => {
                let s_mn = fmt_d(mn);
                let s_mx = fmt_d(mx);
                if s_mn == s_mx {
                    format!(" · {s_mn}d")
                } else {
                    format!(" · {s_mn}–{s_mx}d")
                }
            }
            _ => String::new(),
        };
        let n = craft_snap.live_comps_count;
        let word = if n == 1 { "listing" } else { "listings" };
        return (
            format!("{n} live {word}{range}"),
            GREEN,
            GREEN,
            0x0d2219,
            0x1f5940,
            false,
        );
    }
    (
        "Estimate only · click to update".to_string(),
        AMBER,
        AMBER,
        0x241b0c,
        0x664e22,
        true,
    )
}

fn value_with_orb(app: &LedgerApp, val_str: &str, text_col: u32, font_px: f32, orb_px: f32) -> Div {
    let orb_name = if val_str.ends_with('d') {
        Some("Divine Orb")
    } else if val_str.ends_with('c') {
        Some("Chaos Orb")
    } else {
        None
    };
    let mut row = div()
        .flex()
        .items_center()
        .gap(px(4.0))
        .child(
            div()
                .font_family("Consolas")
                .text_size(px(font_px))
                .font_weight(FontWeight::BOLD)
                .text_color(rgb(text_col))
                .child(val_str.to_string()),
        );
    if let Some(orb) = orb_name {
        row = row.child(app.icon_raw(orb, orb_px));
    }
    row
}

pub(crate) fn render_craft_lab_tab(app: &mut LedgerApp, cx: &mut Context<LedgerApp>) -> Div {
    let state_dir = app.state_dir.clone();
    let league = app.snap.league.clone();
    let merch_seq = app.snap.merchant_seq;
    // Lightly ensure playbook strategies are cached for empty-state Craft Ideas (zero idle I/O)
    app.merchant_ui
        .ensure_loaded(&state_dir, &league, merch_seq, false);

    let craft_seq = app.snap.craft_lab.as_ref().map_or(0, |s| s.seq);
    if craft_seq != app.craft_lab_ui.last_seen_seq {
        app.craft_lab_ui.last_seen_seq = craft_seq;
        app.craft_lab_ui.selected_move_idx = 0;
    }

    let default_craft_snap = crate::craft_lab_worker::CraftLabSnapshot::default();
    let craft_snap = app.snap.craft_lab.as_ref().unwrap_or(&default_craft_snap);

    let cpd = if craft_snap.chaos_per_div > 0.0 {
        craft_snap.chaos_per_div
    } else if app.snap.chaos_per_div > 0.0 {
        app.snap.chaos_per_div
    } else {
        22.5
    };
    let selected_idx = app.craft_lab_ui.selected_move_idx;
    let details_open = app.craft_lab_ui.details_expanded;

    let mut root = div().w_full().min_w_0().flex().flex_col().gap(px(12.0));

    // 1. Slim Top Bar with Paste Item + Live Surface Freshness Badge + Min Profit pills + Interactive [Warm <Slot>] + [Check Trade2]
    root = root.child(render_top_bar(
        craft_snap,
        app.snap.surface_warming_slot.as_deref(),
        app.snap.settings.min_craft_net_div,
        cx,
    ));

    // Error banner
    if let Some(ref err) = craft_snap.last_error {
        root = root.child(
            div()
                .px(px(12.0))
                .py(px(8.0))
                .rounded(px(5.0))
                .bg(rgba(0xff6b6b1a))
                .border_1()
                .border_color(rgba(0xff6b6b66))
                .flex()
                .items_center()
                .gap(px(8.0))
                .child(glow_dot(RED))
                .child(div().text_size(px(12.5)).text_color(rgb(TEXT)).child(err.clone())),
        );
    }

    // 2. Main Answer-First 2-Column Split OR Friendly Empty State
    if let Some(ref report) = craft_snap.report {
        let clamped_idx = if report.ranked_lines.is_empty() {
            0
        } else {
            selected_idx.min(report.ranked_lines.len().saturating_sub(1))
        };
        let selected_move = report.ranked_lines.get(clamped_idx);

        let top_ev = report
            .ranked_lines
            .first()
            .map(|m| m.ev_d)
            .unwrap_or(report.current_value_d);
        let is_jackpot = poe2_core::models::is_jackpot_craft(report.current_value_d, top_ev);

        root = root.child(
            div()
                .w_full()
                .min_w_0()
                .rounded(px(6.0))
                .bg(rgb(OBSIDIAN))
                .border_1()
                .border_color(rgb(if is_jackpot { 0xffd466 } else { GOLD_BORDER }))
                .shadow(vec![BoxShadow {
                    color: rgba(if is_jackpot { 0xffd46638 } else { 0x00000080 }).into(),
                    offset: point(px(0.0), px(if is_jackpot { 0.0 } else { 8.0 })),
                    blur_radius: px(24.0),
                    spread_radius: px(0.0),
                }])
                .flex()
                .flex_row()
                .overflow_hidden()
                .child(render_item_card_left(
                    report,
                    selected_move,
                    craft_snap.last_raw_text.as_deref().unwrap_or(""),
                ))
                .child(render_hero_pedestal_right(
                    app,
                    report,
                    clamped_idx,
                    selected_move,
                    cpd,
                    cx,
                )),
        );

        // Live Well of Souls / Reforging Bench 3-Choice Ranking panel (when an unveil scan ran)
        if let Some(ref unveil) = craft_snap.last_unveil_card {
            root = root.child(render_unveil_ranking_panel(unveil, cpd));
        }

        // Collapsible `▸ Details (D)` bar (default collapsed)
        let brief_text = format_craft_brief_clipboard(report, cpd);
        let has_live_comps = craft_snap.live_comps_loading
            || craft_snap.live_comps_error.is_some()
            || craft_snap.live_comps.is_some();

        root = root.child(
            div()
                .w_full()
                .rounded(px(6.0))
                .bg(rgb(0x110f0d))
                .border_1()
                .border_color(rgb(if details_open { GOLD_BORDER } else { BORDER }))
                .flex()
                .flex_col()
                .child(
                    div()
                        .id("cl-details-toggle")
                        .w_full()
                        .px(px(14.0))
                        .py(px(9.0))
                        .cursor_pointer()
                        .hover(|s| s.bg(rgba(0xffffff05)))
                        .flex()
                        .items_center()
                        .justify_between()
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.craft_lab_ui.details_expanded =
                                !this.craft_lab_ui.details_expanded;
                            cx.notify();
                        }))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(8.0))
                                .child(
                                    div()
                                        .text_size(px(13.0))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(rgb(if details_open { GOLD_HI } else { TEXT_SOFT }))
                                        .child(if details_open {
                                            "▾ Details (D)"
                                        } else {
                                            "▸ Details (D)"
                                        }),
                                )
                                .child(
                                    div()
                                        .text_size(px(12.0))
                                        .text_color(rgb(MUTED))
                                        .child("Outcomes · Risk · Price drivers · Trade2 listings"),
                                ),
                        )
                        .when(details_open, |d| {
                            let bt = brief_text.clone();
                            d.child(
                                poe_btn("cl-copy-brief")
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        cx.write_to_clipboard(ClipboardItem::new_string(bt.clone()));
                                        this.show_toast("Copied craft brief", GREEN);
                                        cx.notify();
                                    }))
                                    .child("Copy Brief"),
                            )
                        }),
                )
                .when(details_open, |d| {
                    d.child(
                        div()
                            .w_full()
                            .p(px(14.0))
                            .border_t_1()
                            .border_color(rgb(BORDER))
                            .flex()
                            .flex_col()
                            .gap(px(12.0))
                            .when(has_live_comps, |inner| {
                                inner.child(render_live_comps_strip(app, craft_snap, cpd, cx))
                            })
                            .child(render_details_analytics(app, report, selected_move, cpd)),
                    )
                }),
        );
    } else {
        root = root.child(render_empty_state(app, craft_snap, cx));
    }

    // 3. Compact Horizontal Recent Strip (last 5 + [All (N) ▾])
    if !craft_snap.history.is_empty() {
        root = root.child(render_recent_strip(
            app,
            &craft_snap.history,
            app.craft_lab_ui.show_all_history,
            cpd,
            cx,
        ));
    }

    // 4. Sleek Discoverable Shortcut Strip
    root = root.child(shortcut_hint_strip(&[
        ("Ctrl+V", "Paste & Solve"),
        ("F8", "Unveil Scan"),
        ("[ / ]", "Moves"),
        ("C", "Copy Price"),
        ("W", "Warm Slot"),
        ("T", "Trade2 Comps"),
        ("D", "Details"),
    ]));

    root
}

/// Slim top bar: `[Paste Item]` · Live Surface Freshness Badge · `Min Profit` preset pills · `[Warm <Slot>]` · `[Check Trade2]`.
fn render_top_bar(
    craft_snap: &CraftLabSnapshot,
    warming_slot: Option<&str>,
    min_craft_net_div: f64,
    cx: &mut Context<LedgerApp>,
) -> Div {
    let surf_info = format_gpui_surface_status(craft_snap);
    let slot_for_warm = craft_snap
        .report
        .as_ref()
        .map(|r| r.slot_key.clone())
        .filter(|sk| poe2_merchant::live_surface::is_live_surface_supported(sk));
    let is_warming = warming_slot.is_some();
    let active_min = MinProfitPreset::from_div(min_craft_net_div);

    let min_profit_bar = div()
        .flex_shrink_0()
        .px(px(6.0))
        .py(px(3.0))
        .rounded(px(5.0))
        .bg(rgb(RECESS_BG))
        .border_1()
        .border_color(rgb(if active_min == MinProfitPreset::Off {
            BORDER
        } else {
            GOLD_BORDER
        }))
        .flex()
        .items_center()
        .gap(px(3.0))
        .child(
            div()
                .pr(px(4.0))
                .text_size(px(10.5))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(rgb(if active_min == MinProfitPreset::Off {
                    MUTED
                } else {
                    AMBER
                }))
                .child("MIN PROFIT"),
        )
        .children(MinProfitPreset::ALL.iter().copied().enumerate().map(|(i, opt)| {
            let active = active_min == opt;
            let is_off = opt == MinProfitPreset::Off;
            let (bg, bdr, fg) = if active {
                if is_off {
                    (0x1f1c18, GOLD_BORDER, TEXT)
                } else {
                    (0x2a1f0d, GOLD, GOLD_HI)
                }
            } else {
                (0x110f13, 0x262018, MUTED)
            };
            div()
                .id(("cl-min-profit", i))
                .px(px(6.5))
                .py(px(2.5))
                .rounded(px(3.5))
                .cursor_pointer()
                .bg(rgb(bg))
                .border_1()
                .border_color(rgb(bdr))
                .hover(|s| s.border_color(rgb(GOLD)).text_color(rgb(GOLD_HI)))
                .font_family("Consolas")
                .text_size(px(11.0))
                .font_weight(if active {
                    FontWeight::BOLD
                } else {
                    FontWeight::MEDIUM
                })
                .text_color(rgb(fg))
                .on_click(cx.listener(move |this, _, _, cx| {
                    let mut p = this.current_settings_payload();
                    p.min_craft_net_div = Some(opt.to_div());
                    let msg = if opt == MinProfitPreset::Off {
                        "Min craft profit: Off".to_string()
                    } else {
                        format!("Min craft profit: {} (re-evaluating…)", opt.label())
                    };
                    this.push_settings(p, Some(&msg), cx);
                }))
                .child(opt.label())
        }));

    let badge_slot = slot_for_warm.clone();
    let badge_el = div()
        .id("cl-comps-badge")
        .px(px(11.0))
        .py(px(5.0))
        .rounded_full()
        .bg(rgb(surf_info.bg))
        .border_1()
        .border_color(rgb(surf_info.border))
        .cursor_pointer()
        .hover(|s| s.border_color(rgb(GOLD)))
        .flex()
        .items_center()
        .gap(px(7.0))
        .on_click(cx.listener(move |this, _, _, cx| {
            if let Some(ref sk) = badge_slot {
                if this.snap.surface_warming_slot.is_none() {
                    let _ = this.cmd_tx.send(WebCmd::WarmCraftSurface {
                        slot_key: sk.clone(),
                    });
                    this.show_toast(format!("Warming {sk} surface in background…"), CYAN);
                } else {
                    this.show_toast("Surface warm already in progress…", AMBER);
                }
            } else {
                this.craft_lab_ui.details_expanded = true;
                let _ = this
                    .cmd_tx
                    .send(WebCmd::FetchCraftLiveComps { no_cache: false });
                this.show_toast("Checking live Trade2 listings…", GOLD);
            }
            cx.notify();
        }))
        .child(glow_dot(surf_info.dot_color))
        .child(
            div()
                .text_size(px(12.0))
                .font_weight(if surf_info.needs_update {
                    FontWeight::SEMIBOLD
                } else {
                    FontWeight::MEDIUM
                })
                .text_color(rgb(surf_info.fg))
                .child(surf_info.label),
        );

    let has_report = craft_snap.report.is_some();
    let is_low = craft_snap
        .report
        .as_ref()
        .is_some_and(|r| r.comp_confidence == CompConfidence::Low)
        || surf_info.needs_update;

    div()
        .w_full()
        .min_h(px(44.0))
        .px(px(14.0))
        .py(px(6.0))
        .rounded(px(6.0))
        .bg(linear_gradient(
            180.0,
            linear_color_stop(rgb(STONE_TOP), 0.0),
            linear_color_stop(rgb(STONE_BOT), 1.0),
        ))
        .border_1()
        .border_color(rgb(BORDER))
        .flex()
        .flex_wrap()
        .items_center()
        .justify_between()
        .gap(px(10.0))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(10.0))
                .min_w_0()
                .child(
                    poe_primary_btn(
                        "cl-solve-cb",
                        if craft_snap.solving {
                            "Solving…"
                        } else {
                            "Paste Item (Ctrl+V)"
                        },
                    )
                    .on_click(cx.listener(|this, _, _, cx| {
                        let _ = this.cmd_tx.send(WebCmd::SolveCraftClipboard { depth: 3 });
                        this.show_toast("Reading clipboard & solving…", GOLD);
                        cx.notify();
                    })),
                )
                .when(has_report, |d| d.child(badge_el)),
        )
        .child({
            let mut rhs = div()
                .flex_shrink_0()
                .flex()
                .flex_wrap()
                .items_center()
                .gap(px(8.0))
                .child(min_profit_bar);
            if has_report {
                if let Some(sk) = slot_for_warm {
                    let warm_label = if is_warming {
                        "Warming…".to_string()
                    } else {
                        format!("Warm {sk}")
                    };
                    let sk_click = sk.clone();
                    let mut warm_btn = poe_btn("cl-warm-slot")
                        .px(px(10.0))
                        .py(px(4.5))
                        .child(warm_label);
                    if is_warming {
                        warm_btn = warm_btn
                            .opacity(0.65)
                            .border_color(rgb(AMBER))
                            .text_color(rgb(AMBER));
                    } else {
                        warm_btn = warm_btn
                            .when(surf_info.needs_update, |b| {
                                b.border_color(rgb(CYAN)).text_color(rgb(CYAN))
                            })
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if this.snap.surface_warming_slot.is_none() {
                                    let _ = this.cmd_tx.send(WebCmd::WarmCraftSurface {
                                        slot_key: sk_click.clone(),
                                    });
                                    this.show_toast(
                                        format!("Warming {sk_click} surface in background…"),
                                        CYAN,
                                    );
                                    cx.notify();
                                }
                            }));
                    }
                    rhs = rhs.child(warm_btn);
                }
                let mut btn = poe_btn("cl-live-comps")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.craft_lab_ui.details_expanded = true;
                        let _ = this
                            .cmd_tx
                            .send(WebCmd::FetchCraftLiveComps { no_cache: false });
                        this.show_toast("Checking Trade2 listings…", GOLD);
                        cx.notify();
                    }))
                    .child(if craft_snap.live_comps_loading {
                        "Checking…"
                    } else {
                        "Check Trade2"
                    });
                if is_low && !craft_snap.live_comps_loading {
                    btn = btn.border_color(rgb(AMBER)).text_color(rgb(AMBER));
                }
                rhs = rhs.child(btn);
            }
            rhs
        })
}

/// Left Column: Clean PoE2 Item Mod Card (no duplicate P/S pip strip; max 1 warning).
fn render_item_card_left(
    report: &SolveReport,
    selected_move: Option<&RankedMove>,
    raw_text: &str,
) -> Div {
    let title = if report.item_name.is_empty() {
        report.base_type.to_ascii_uppercase()
    } else {
        report.item_name.to_ascii_uppercase()
    };
    let base_up = report.base_type.to_ascii_uppercase();

    let top_ev = report
        .ranked_lines
        .first()
        .map(|m| m.ev_d)
        .unwrap_or(report.current_value_d);
    let is_jackpot = poe2_core::models::is_jackpot_craft(report.current_value_d, top_ev);

    let header_plaque = div()
        .w_full()
        .px(px(16.0))
        .py(px(11.0))
        .bg(linear_gradient(
            180.0,
            linear_color_stop(rgb(if is_jackpot { 0x453112 } else { 0x302414 }), 0.0),
            linear_color_stop(rgb(if is_jackpot { 0x1e160a } else { 0x16110b }), 1.0),
        ))
        .border_b_1()
        .border_color(rgb(if is_jackpot { 0xffd466 } else { GOLD_BORDER }))
        .flex()
        .flex_col()
        .items_center()
        .gap(px(3.0))
        .child(
            div()
                .flex()
                .items_center()
                .justify_center()
                .gap(px(8.0))
                .child(
                    div()
                        .font_family("Georgia")
                        .text_size(px(16.5))
                        .font_weight(FontWeight::BOLD)
                        .text_color(rgb(if is_jackpot { 0xffe89e } else { GOLD_HI }))
                        .child(title),
                )
                .when(is_jackpot, |d| {
                    d.child(badge_chip("★ JACKPOT", 0xffe89e, 0x3b2a0b, 0xffd466))
                }),
        )
        .when(!report.item_name.is_empty(), |d| {
            d.child(
                div()
                    .font_family("Georgia")
                    .text_size(px(13.0))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(rgb(GOLD))
                    .child(base_up),
            )
        });

    let mut stat_chips = div()
        .w_full()
        .flex()
        .flex_wrap()
        .items_center()
        .justify_center()
        .gap(px(8.0));

    stat_chips = stat_chips.child(meta_tag(&report.slot_key, GOLD_HI));
    stat_chips = stat_chips.child(meta_tag(&format!("iLvl {}", report.ilvl), TEXT_SOFT));
    if report.quality > 0 {
        stat_chips = stat_chips.child(meta_tag(&format!("Q{}%", report.quality), BLUE));
    }
    if report.sockets > 0 {
        stat_chips = stat_chips.child(meta_tag(&format!("{}S", report.sockets), TEXT_SOFT));
    }
    if report.projected_es_greater > 0 {
        stat_chips = stat_chips.child(meta_tag(
            &format!("{} ES", report.projected_es_greater),
            POE_MOD,
        ));
        if (report.current_value_d >= 3.0 || top_ev >= 5.0)
            && let Some(tip) = poe2_core::models::detect_es_cliff_tip(
                report.projected_es_greater,
                report.projected_es_perfect,
                report.quality,
                report.corrupted,
            )
        {
            stat_chips = stat_chips.child(badge_chip(&tip, 0xa8f7ff, 0x0b2733, CYAN));
        }
    } else if report.total_dps > 0.0 {
        stat_chips = stat_chips.child(meta_tag(&format!("{:.0} DPS", report.total_dps), GOLD_HI));
    }

    let lock_reason = report.lock_reason.clone().or_else(|| {
        if report.corrupted {
            if raw_text.lines().any(|l| l.trim() == "Sanctified") {
                Some("SANCTIFIED".to_string())
            } else {
                Some("CORRUPTED".to_string())
            }
        } else {
            None
        }
    });
    if let Some(ref reason) = lock_reason {
        stat_chips = stat_chips.child(badge_chip(
            &format!("{reason} · LOCKED"),
            0xffb4b4,
            0x361217,
            RED,
        ));
    }

    let is_normal = report.rarity.eq_ignore_ascii_case("normal");
    let is_magic = report.rarity.eq_ignore_ascii_case("magic");
    let p_cap = if is_magic {
        1
    } else {
        report.visual_slots.prefixes.len().clamp(1, 3)
    };
    let s_cap = if is_magic {
        1
    } else {
        report.visual_slots.suffixes.len().clamp(1, 3)
    };

    let mut mod_list = div().w_full().flex().flex_col().gap(px(5.0));
    if is_normal {
        mod_list = mod_list.child(
            div()
                .w_full()
                .px(px(14.0))
                .py(px(16.0))
                .rounded(px(5.0))
                .bg(rgb(0x101319))
                .border_1()
                .border_color(rgb(0x285c6b))
                .flex()
                .flex_col()
                .items_center()
                .gap(px(4.0))
                .child(
                    div()
                        .text_size(px(13.0))
                        .font_weight(FontWeight::BOLD)
                        .text_color(rgb(CYAN))
                        .child("Clean Normal Base"),
                )
                .child(
                    div()
                        .text_size(px(12.5))
                        .text_color(rgb(MUTED))
                        .child("Upgrade with Orb of Transmutation or Alchemy."),
                ),
        );
    } else {
        mod_list = mod_list.child(section_kicker(if is_magic { "PREFIX" } else { "PREFIXES" }));
        for (idx, slot) in report.visual_slots.prefixes.iter().take(p_cap).enumerate() {
            mod_list = mod_list.child(render_mod_row(
                &format!("P{}", idx + 1),
                slot,
                true,
                selected_move,
            ));
        }
        mod_list = mod_list.child(div().h(px(6.0)));
        mod_list = mod_list.child(section_kicker(if is_magic { "SUFFIX" } else { "SUFFIXES" }));
        for (idx, slot) in report.visual_slots.suffixes.iter().take(s_cap).enumerate() {
            mod_list = mod_list.child(render_mod_row(
                &format!("S{}", idx + 1),
                slot,
                false,
                selected_move,
            ));
        }
    }

    let mut body = div()
        .w_full()
        .p(px(16.0))
        .flex()
        .flex_col()
        .gap(px(11.0))
        .child(stat_chips)
        .child(gold_hairline())
        .child(mod_list);

    // At most 1 concise warning banner
    if let Some(first_warn) = report.warnings.first() {
        let is_danger = first_warn.contains("DO NOT")
            || first_warn.contains("WARN")
            || first_warn.contains("Sanctified");
        let (bg, bdr, col) = if is_danger {
            (rgba(0xb92a2a22), rgba(0xd6454588), 0xffb4b4)
        } else {
            (rgba(0xc8aa6e18), rgba(0xc8aa6e66), GOLD_HI)
        };
        body = body.child(
            div()
                .w_full()
                .px(px(10.0))
                .py(px(7.0))
                .rounded(px(4.0))
                .bg(bg)
                .border_1()
                .border_color(bdr)
                .text_size(px(12.0))
                .text_color(rgb(col))
                .child(first_warn.clone()),
        );
    }

    div()
        .flex_1()
        .min_w_0()
        .border_r_1()
        .border_color(rgba(0xc8aa6e38))
        .bg(rgb(OBSIDIAN))
        .flex()
        .flex_col()
        .child(header_plaque)
        .child(body)
}

fn render_mod_row(
    slot_tag: &str,
    slot: &VisualModSlot,
    is_prefix: bool,
    selected_move: Option<&RankedMove>,
) -> Div {
    let is_stop = selected_move
        .is_none_or(|m| m.kind.eq_ignore_ascii_case("stop") || m.action == "STOP");
    let is_rand_side = !is_stop
        && selected_move.is_some_and(|m| {
            (is_prefix && m.target_slot_id.eq_ignore_ascii_case("RAND_P"))
                || (!is_prefix && m.target_slot_id.eq_ignore_ascii_case("RAND_S"))
        });
    let is_random_candidate = is_rand_side && !slot.empty && !slot.fractured;
    let is_target_slot = !is_stop
        && !is_rand_side
        && selected_move.is_some_and(|m| {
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
    let is_unveil = is_target_slot && selected_move.is_some_and(|m| m.target_mode == "unveil");
    let is_fill = is_target_slot && !is_unveil && slot.empty;
    let is_strip = is_target_slot && !is_unveil && !slot.empty;

    let (row_bg, row_bdr) = if is_unveil {
        (rgba(0x22c55e28), rgb(GREEN))
    } else if is_fill {
        (rgba(0x2e98b926), rgb(CYAN))
    } else if is_strip {
        (rgba(0xb92a2a2e), rgb(RED))
    } else if is_random_candidate {
        (rgba(0xc46b4b22), rgb(0xc46b4b))
    } else if slot.empty {
        (rgba(0x0f0e13cc), rgb(0x2a231b))
    } else {
        (rgba(0x131118dd), rgb(0x262018))
    };

    let text_col = if is_unveil {
        0xb8ffd9
    } else if is_fill {
        CYAN
    } else if is_strip {
        0xffa8a8
    } else if is_random_candidate {
        0xf2c6b8
    } else if slot.empty {
        DIM
    } else if slot.desecrated {
        POE_MOD_DESEC
    } else {
        POE_MOD
    };

    let tier_lbl = if slot.empty {
        "OPEN".to_string()
    } else if !slot.tier.is_empty() {
        slot.tier.clone()
    } else {
        "—".to_string()
    };
    let tier_col = if slot.empty {
        DIM
    } else if slot.tier == "T1" {
        GOLD_HI
    } else if slot.tier == "T2" {
        GOLD
    } else {
        MUTED
    };

    let display_text = if slot.empty {
        "Open Mod Slot".to_string()
    } else {
        slot.text.clone()
    };

    let mut row = div()
        .w_full()
        .min_w_0()
        .px(px(10.0))
        .py(px(7.0))
        .rounded(px(4.0))
        .bg(row_bg)
        .border_1()
        .border_color(row_bdr)
        .flex()
        .items_center()
        .justify_between()
        .gap(px(8.0))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .items_center()
                .gap(px(8.0))
                .child(
                    div()
                        .flex_shrink_0()
                        .w(px(22.0))
                        .font_family("Consolas")
                        .text_size(px(11.5))
                        .font_weight(FontWeight::BOLD)
                        .text_color(rgb(DIM))
                        .child(slot_tag.to_string()),
                )
                .child(
                    div()
                        .flex_shrink_0()
                        .px(px(5.5))
                        .py(px(1.5))
                        .rounded(px(3.0))
                        .bg(rgb(RECESS_BG))
                        .border_1()
                        .border_color(rgb(0x3a3022))
                        .font_family("Consolas")
                        .text_size(px(11.0))
                        .font_weight(FontWeight::BOLD)
                        .text_color(rgb(tier_col))
                        .child(tier_lbl),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .font_family("Georgia")
                        .text_size(px(13.0))
                        .text_color(rgb(text_col))
                        .child(display_text),
                ),
        );

    let mut rhs = div().flex_shrink_0().flex().items_center().gap(px(6.0));
    if !slot.empty && slot.ilvl > 0 {
        rhs = rhs.child(
            div()
                .font_family("Consolas")
                .text_size(px(11.0))
                .text_color(rgb(DIM))
                .child(format!("i{}", slot.ilvl)),
        );
    }
    if is_unveil {
        rhs = rhs.child(badge_chip("▶ UNVEIL", GREEN, 0x0c2b1e, GREEN));
    } else if is_fill {
        rhs = rhs.child(badge_chip("+ FILL", CYAN, 0x0d262e, CYAN));
    } else if is_strip {
        rhs = rhs.child(badge_chip("TARGET", RED, 0x361217, RED));
    } else if is_random_candidate {
        rhs = rhs.child(badge_chip("POOL", 0xf2c6b8, 0x291713, 0xc46b4b));
    }
    row = row.child(rhs);
    row
}

/// Right Column: Answer-First Hero Action Pedestal.
fn render_hero_pedestal_right(
    app: &LedgerApp,
    report: &SolveReport,
    selected_idx: usize,
    selected_move: Option<&RankedMove>,
    cpd: f64,
    cx: &mut Context<LedgerApp>,
) -> Div {
    let mut col = div()
        .w(px(395.0))
        .flex_shrink_0()
        .p(px(18.0))
        .bg(linear_gradient(
            180.0,
            linear_color_stop(rgb(0x16120e), 0.0),
            linear_color_stop(rgb(0x0c0b0e), 1.0),
        ))
        .flex()
        .flex_col()
        .gap(px(12.0));

    let lock_reason = report
        .lock_reason
        .clone()
        .or_else(|| report.corrupted.then(|| "CORRUPTED".to_string()));
    let sell_price_str = poe2_merchant::format_listable_price(report.current_value_d, cpd);

    if let Some(m) = selected_move {
        let is_stop = m.kind.eq_ignore_ascii_case("stop") || m.action == "STOP";
        let (omen_names, curr_name) =
            poe2_core::icons::resolve_move_icon_stack(&m.action, &m.short_name, &m.kind);
        let compact_sockets = omen_names.len() >= 2;

        // Orb + Omen Icon Sockets
        let mut sockets = div()
            .w_full()
            .py(px(2.0))
            .flex()
            .items_center()
            .justify_center()
            .gap(px(if compact_sockets { 6.0 } else { 10.0 }));

        for on in omen_names.iter().take(2) {
            sockets = sockets
                .child(pedestal_socket(app, on, true, compact_sockets))
                .child(
                    div()
                        .font_family("Georgia")
                        .text_size(px(if compact_sockets { 15.0 } else { 18.0 }))
                        .text_color(rgb(GOLD))
                        .child("+"),
                );
        }
        let curr_lbl = curr_name.as_deref().unwrap_or("Divine Orb");
        sockets = sockets.child(pedestal_socket(app, curr_lbl, false, compact_sockets));
        col = col.child(sockets);

        // Plain-English Action Title + Optional Stack / Echo Callout
        let action_title = if let Some(ref reason) = lock_reason {
            format!("{reason} · Sell As-Is")
        } else if is_stop {
            if report.vendor_for_gold {
                "Vendor / Disenchant".to_string()
            } else {
                "Sell As-Is".to_string()
            }
        } else {
            m.short_name.replace("2x ", "2× ")
        };

        let mut title_block = div()
            .w_full()
            .flex()
            .flex_col()
            .items_center()
            .gap(px(5.0))
            .child(
                div()
                    .font_family("Georgia")
                    .text_size(px(15.5))
                    .font_weight(FontWeight::BOLD)
                    .text_color(rgb(if lock_reason.is_some() { RED } else { TEXT }))
                    .child(action_title),
            );

        if selected_idx == 0
            && is_stop
            && let Some(ref skip) = report.min_net_skipped
        {
            title_block = title_block.child(badge_chip(&skip.note, AMBER, 0x241b0c, 0x7a5720));
        }

        if matches!(m.kind.as_str(), "HIDE_2X_P" | "HIDE_2X_S") {
            let slots_1b = poe2_craft_solver::format_target_slot_1based(&m.target_slot_id);
            let sub = if slots_1b.is_empty() {
                "Stack 2 Veils · Reveal After Both".to_string()
            } else {
                format!("{slots_1b} · Reveal After Both")
            };
            title_block = title_block.child(badge_chip(&sub, GOLD_HI, 0x261d0e, GOLD_BORDER));
        }

        let m_echo = report.ranked_lines.iter().find(|r| r.kind == "UNVEIL_ECHO");
        let m_no = report.ranked_lines.iter().find(|r| r.kind == "UNVEIL_NO_ECHO");
        if let (Some(me), Some(mn)) = (m_echo, m_no) {
            let delta = me.ev_d - mn.ev_d;
            if delta > 1e-4 {
                title_block = title_block.child(badge_chip(
                    &format!("Use Echoes before Well ({})", fmt_craft_delta(delta, cpd)),
                    GREEN,
                    0x0c2b1e,
                    GREEN,
                ));
            } else {
                title_block = title_block.child(badge_chip(
                    &format!("Skip Echoes ({})", fmt_craft_delta(delta, cpd)),
                    AMBER,
                    0x241b0c,
                    AMBER,
                ));
            }
        }

        if let Some(ref pick_hint) = m.unveil_pick_hint
            && !pick_hint.trim().is_empty()
        {
            title_block = title_block.child(
                div()
                    .w_full()
                    .px(px(10.0))
                    .py(px(6.0))
                    .rounded(px(5.0))
                    .bg(rgb(0x0b261c))
                    .border_1()
                    .border_color(rgb(0x34d399))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(
                        div()
                            .font_family("Consolas")
                            .text_size(px(11.5))
                            .font_weight(FontWeight::BOLD)
                            .text_color(rgb(0xb8ffd9))
                            .child(pick_hint.clone()),
                    ),
            );
        }

        // Huge Answer Headline
        if is_stop {
            let copy_sell = sell_price_str.clone();
            title_block = title_block
                .child(
                    div()
                        .id("cl-copy-sell-hero")
                        .mt(px(4.0))
                        .px(px(16.0))
                        .py(px(8.0))
                        .rounded(px(6.0))
                        .cursor_pointer()
                        .bg(rgb(0x1e1810))
                        .border_1()
                        .border_color(rgb(GOLD))
                        .hover(|s| s.bg(rgb(0x2b2216)).border_color(rgb(GOLD_HI)))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            cx.write_to_clipboard(ClipboardItem::new_string(copy_sell.clone()));
                            this.show_toast(format!("Copied \"{copy_sell}\" to clipboard"), GREEN);
                            cx.notify();
                        }))
                        .flex()
                        .items_center()
                        .gap(px(8.0))
                        .child(
                            div()
                                .font_family("Georgia")
                                .text_size(px(23.0))
                                .font_weight(FontWeight::BOLD)
                                .text_color(rgb(GOLD_HI))
                                .child(format!("Sell now · {sell_price_str}")),
                        )
                        .child(
                            div()
                                .text_size(px(12.0))
                                .text_color(rgb(MUTED))
                                .child("📋"),
                        ),
                )
                .child(
                    div()
                        .text_size(px(12.5))
                        .text_color(rgb(MUTED))
                        .child(format!(
                            "Safe floor {} · click price to copy",
                            fmt_craft_value(report.current_floor_q30_d, cpd)
                        )),
                );
        } else {
            let net_str = fmt_craft_delta(m.gain_d, cpd);
            let cost_str = fmt_craft_value(m.cost_d, cpd);
            let profit_col = if m.gain_d >= 0.0 { GREEN } else { RED };
            let profit_word = if m.gain_d >= 0.0 {
                "expected profit"
            } else {
                "expected loss"
            };
            let copy_sell = sell_price_str.clone();

            title_block = title_block
                .child(
                    div()
                        .mt(px(4.0))
                        .px(px(14.0))
                        .py(px(8.0))
                        .rounded(px(6.0))
                        .bg(rgb(if m.gain_d >= 0.0 { 0x0c1e16 } else { 0x241214 }))
                        .border_1()
                        .border_color(rgb(if m.gain_d >= 0.0 { 0x246b50 } else { 0x7c2d2e }))
                        .flex()
                        .items_baseline()
                        .gap(px(6.0))
                        .child(
                            div()
                                .font_family("Consolas")
                                .text_size(px(24.0))
                                .font_weight(FontWeight::BOLD)
                                .text_color(rgb(profit_col))
                                .child(net_str),
                        )
                        .child(
                            div()
                                .text_size(px(13.0))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(rgb(TEXT_SOFT))
                                .child(profit_word),
                        ),
                )
                // Clean 1-line summary: Sell now XXd (1-click copy) · Costs XXc
                .child(
                    div()
                        .mt(px(2.0))
                        .flex()
                        .items_center()
                        .gap(px(8.0))
                        .text_size(px(13.0))
                        .child(
                            div()
                                .id("cl-copy-sell-inline")
                                .px(px(7.0))
                                .py(px(2.0))
                                .rounded(px(4.0))
                                .cursor_pointer()
                                .bg(rgb(0x1a150e))
                                .border_1()
                                .border_color(rgb(BORDER))
                                .hover(|s| s.border_color(rgb(GOLD)).text_color(rgb(GOLD_HI)))
                                .text_color(rgb(GOLD_HI))
                                .font_weight(FontWeight::SEMIBOLD)
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    cx.write_to_clipboard(ClipboardItem::new_string(
                                        copy_sell.clone(),
                                    ));
                                    this.show_toast(
                                        format!("Copied \"{copy_sell}\" to clipboard"),
                                        GREEN,
                                    );
                                    cx.notify();
                                }))
                                .child(format!("Sell now {sell_price_str} 📋")),
                        )
                        .child(div().text_color(rgb(DIM)).child("·"))
                        .child(
                            div()
                                .text_color(rgb(TEXT_SOFT))
                                .child(format!("Costs {cost_str}")),
                        ),
                );

            // Step-1 Hit / Miss Payoff Split + Total EV + crisp HIGH VARIANCE badge
            if let Some(hms) = compute_hit_miss_summary(m, report.current_value_d) {
                let hit_pct = (hms.hit_prob * 100.0).round().clamp(1.0, 99.0) as i32;
                let miss_pct = (100 - hit_pct).max(1);
                let hit_val = fmt_craft_value(hms.hit_ev_d, cpd);
                let miss_val = fmt_craft_value(hms.miss_ev_d, cpd);
                let tot_ev = fmt_craft_value(hms.total_ev_d, cpd);
                let odds_text = format_plain_hit_odds(hms.hit_prob);

                let mut odds_hdr = div()
                    .w_full()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .justify_center()
                    .gap(px(6.0))
                    .child(
                        div()
                            .text_size(px(12.0))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(rgb(if hms.is_high_variance {
                                AMBER
                            } else if hms.hit_prob >= 0.70 {
                                GREEN
                            } else {
                                GOLD_HI
                            }))
                            .child(odds_text),
                    );
                if hms.is_high_variance {
                    odds_hdr = odds_hdr.child(badge_chip(
                        "HIGH VARIANCE",
                        0xffb86b,
                        0x331b0e,
                        0xe67e3e,
                    ));
                }

                let split_box = div()
                    .w_full()
                    .px(px(10.0))
                    .py(px(6.0))
                    .rounded(px(5.0))
                    .bg(rgb(if hms.is_high_variance {
                        0x19120c
                    } else {
                        RECESS_BG
                    }))
                    .border_1()
                    .border_color(rgb(if hms.is_high_variance {
                        0x7a4b22
                    } else {
                        0x30261a
                    }))
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .justify_center()
                    .gap(px(7.0))
                    .font_family("Consolas")
                    .text_size(px(11.5))
                    .child(
                        div()
                            .font_weight(FontWeight::BOLD)
                            .text_color(rgb(if hms.is_high_variance { AMBER } else { GREEN }))
                            .child(format!("Hit {hit_pct}% → {hit_val}")),
                    )
                    .child(div().text_color(rgb(DIM)).child("|"))
                    .child(
                        div()
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(rgb(0xff9e75))
                            .child(format!("Miss {miss_pct}% → {miss_val}")),
                    )
                    .child(div().text_color(rgb(DIM)).child("|"))
                    .child(
                        div()
                            .font_weight(FontWeight::BOLD)
                            .text_color(rgb(GOLD_HI))
                            .child(format!("EV {tot_ev}")),
                    );

                title_block = title_block.child(odds_hdr).child(split_box);
            } else {
                let branches = poe2_merchant::build_outcome_branches(m, report.current_value_d);
                if !branches.is_empty() {
                    let hit_prob: f64 = branches.iter().filter(|b| b.is_hit).map(|b| b.prob).sum();
                    let odds_text = format_plain_hit_odds(hit_prob);
                    title_block = title_block.child(
                        div()
                            .text_size(px(12.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(rgb(if hit_prob >= 0.70 {
                                GREEN
                            } else if hit_prob >= 0.40 {
                                GOLD_HI
                            } else {
                                AMBER
                            }))
                            .child(odds_text),
                    );
                }
            }
        }

        col = col.child(title_block);
    }

    // Runner-up options (#1 / #2 / #3)
    if report.ranked_lines.len() > 1 {
        col = col.child(gold_hairline());
        col = col.child(section_kicker("OTHER OPTIONS"));
        let mut list = div().w_full().flex().flex_col().gap(px(6.0));
        for (idx, mv) in report.ranked_lines.iter().take(3).enumerate() {
            let active = idx == selected_idx;
            let is_stop = mv.kind.eq_ignore_ascii_case("stop") || mv.action == "STOP";
            let (omen_names, curr_name) =
                poe2_core::icons::resolve_move_icon_stack(&mv.action, &mv.short_name, &mv.kind);
            let val_str = if is_stop {
                poe2_merchant::format_listable_price(mv.ev_d, cpd)
            } else {
                fmt_craft_delta(mv.gain_d, cpd)
            };
            let val_col = if is_stop {
                GOLD_HI
            } else if mv.gain_d >= 0.0 {
                GREEN
            } else {
                RED
            };

            let mut icons = div().flex_shrink_0().flex().items_center().gap(px(3.0));
            for on in omen_names.iter().take(2) {
                icons = icons.child(mini_socket(app, on, true));
            }
            icons = icons.child(mini_socket(
                app,
                curr_name.as_deref().unwrap_or("Divine Orb"),
                false,
            ));

            list = list.child(
                div()
                    .id(("cl-rank-mv", idx))
                    .w_full()
                    .px(px(10.0))
                    .py(px(7.0))
                    .rounded(px(5.0))
                    .cursor_pointer()
                    .bg(rgb(if active { 0x1b1610 } else { 0x100e13 }))
                    .border_1()
                    .border_color(rgb(if active { GOLD } else { 0x2c241b }))
                    .hover(|s| s.border_color(rgb(GOLD_BORDER)))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.craft_lab_ui.selected_move_idx = idx;
                        cx.notify();
                    }))
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(8.0))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .items_center()
                            .gap(px(7.0))
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .font_family("Consolas")
                                    .text_size(px(11.5))
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(rgb(if active { GOLD_HI } else { DIM }))
                                    .child(format!("#{}", idx + 1)),
                            )
                            .child(icons)
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .text_size(px(12.5))
                                    .font_weight(if active {
                                        FontWeight::SEMIBOLD
                                    } else {
                                        FontWeight::NORMAL
                                    })
                                    .text_color(rgb(if active { TEXT } else { TEXT_SOFT }))
                                    .truncate()
                                    .child(mv.short_name.clone()),
                            ),
                    )
                    .child(
                        div()
                            .flex_shrink_0()
                            .child(value_with_orb(app, &val_str, val_col, 12.5, 14.0)),
                    ),
            );
        }
        col = col.child(list);
    }

    col
}

fn pedestal_socket(app: &LedgerApp, item_name: &str, is_omen: bool, compact: bool) -> Div {
    let (bg, bdr, lbl_col) = if is_omen {
        (0x160e1c, PURPLE, 0xd9a6ff)
    } else {
        (0x16120d, GOLD, GOLD_HI)
    };
    let box_sz = if compact { 50.0 } else { 62.0 };
    let icon_sz = if compact { 38.0 } else { 46.0 };
    let max_lbl_w = if compact { 88.0 } else { 116.0 };
    div()
        .flex()
        .flex_col()
        .items_center()
        .gap(px(4.0))
        .child(
            div()
                .size(px(box_sz))
                .rounded(px(8.0))
                .bg(rgb(bg))
                .border_1()
                .border_color(rgb(bdr))
                .shadow(vec![BoxShadow {
                    color: rgba((bdr << 8) | 0x33).into(),
                    offset: point(px(0.0), px(0.0)),
                    blur_radius: px(14.0),
                    spread_radius: px(0.0),
                }])
                .flex()
                .items_center()
                .justify_center()
                .child(app.icon_raw(item_name, icon_sz)),
        )
        .child(
            div()
                .max_w(px(max_lbl_w))
                .text_size(px(11.0))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(rgb(lbl_col))
                .truncate()
                .child(short_currency_label(item_name)),
        )
}

fn mini_socket(app: &LedgerApp, item_name: &str, is_omen: bool) -> Div {
    let (bg, bdr) = if is_omen {
        (0x160e1c, 0x7b4ea3)
    } else {
        (0x16120d, 0x6b522c)
    };
    div()
        .size(px(26.0))
        .rounded(px(4.0))
        .bg(rgb(bg))
        .border_1()
        .border_color(rgb(bdr))
        .flex()
        .items_center()
        .justify_center()
        .child(app.icon_raw(item_name, 20.0))
}

fn short_currency_label(name: &str) -> String {
    name.replace("Omen of ", "")
        .replace(" Orb", "")
        .replace("Perfect Essence of ", "P.Ess ")
        .replace("Greater Essence of ", "G.Ess ")
        .replace("Essence of ", "Ess ")
}

fn render_live_comps_strip(
    app: &LedgerApp,
    craft_snap: &CraftLabSnapshot,
    cpd: f64,
    cx: &mut Context<LedgerApp>,
) -> Div {
    let mut card = div()
        .w_full()
        .px(px(14.0))
        .py(px(10.0))
        .rounded(px(6.0))
        .bg(rgb(0x13100d))
        .border_1()
        .border_color(rgb(GOLD_BORDER))
        .flex()
        .flex_col()
        .gap(px(8.0));

    if craft_snap.live_comps_loading {
        return card.child(
            div()
                .flex()
                .items_center()
                .gap(px(8.0))
                .child(glow_dot(AMBER))
                .child(
                    div()
                        .text_size(px(12.5))
                        .text_color(rgb(GOLD_HI))
                        .child("Checking live Trade2 listings…"),
                ),
        );
    }

    if let Some(ref err) = craft_snap.live_comps_error {
        return card.child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .child(
                    div()
                        .text_size(px(12.5))
                        .text_color(rgb(RED))
                        .child(format!("Could not fetch Trade2 listings: {err}")),
                )
                .child(
                    poe_btn("cl-comps-retry")
                        .on_click(cx.listener(|this, _, _, cx| {
                            let _ = this
                                .cmd_tx
                                .send(WebCmd::FetchCraftLiveComps { no_cache: true });
                            cx.notify();
                        }))
                        .child("Retry"),
                ),
        );
    }

    if let Some(ref res) = craft_snap.live_comps {
        card = card.child(render_live_comps_body(app, res, cpd, cx));
    }
    card
}

fn render_live_comps_body(
    app: &LedgerApp,
    res: &LiveCompsResult,
    cpd: f64,
    cx: &mut Context<LedgerApp>,
) -> Div {
    let floor_str = res
        .floor_div
        .map(|d| fmt_craft_value(d, cpd))
        .unwrap_or_else(|| "—".to_string());
    let med_str = res
        .median_div
        .map(|d| fmt_craft_value(d, cpd))
        .unwrap_or_else(|| "—".to_string());
    let trade_url = res.trade_url.clone();

    let mut hdr = div()
        .w_full()
        .flex()
        .flex_wrap()
        .items_center()
        .justify_between()
        .gap(px(8.0))
        .child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap(px(10.0))
                .child(section_kicker("LIVE TRADE2 LISTINGS"))
                .child(status_pill(
                    &format!("{} listings ({} matched)", res.comp_count, res.total_matches),
                    Some(GREEN),
                    TEXT_SOFT,
                    0x0d2219,
                    0x1f5940,
                ))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(4.0))
                        .child(div().text_size(px(12.0)).text_color(rgb(MUTED)).child("Lowest"))
                        .child(value_with_orb(app, &floor_str, GOLD_HI, 12.5, 14.0)),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(4.0))
                        .child(div().text_size(px(12.0)).text_color(rgb(MUTED)).child("Typical"))
                        .child(value_with_orb(app, &med_str, GREEN, 12.5, 14.0)),
                ),
        );

    let mut actions = div().flex().items_center().gap(px(6.0));
    if !trade_url.is_empty() {
        actions = actions.child(
            poe_btn("cl-comps-open-url")
                .on_click(cx.listener(move |this, _, _, cx| {
                    let _ = crate::build_worker::open_url_in_browser(&trade_url);
                    this.show_toast("Opened Trade2 in browser", GOLD);
                    cx.notify();
                }))
                .child("Open Trade2 ↗"),
        );
    }
    actions = actions.child(
        poe_btn("cl-comps-fresh")
            .on_click(cx.listener(|this, _, _, cx| {
                let _ = this
                    .cmd_tx
                    .send(WebCmd::FetchCraftLiveComps { no_cache: true });
                cx.notify();
            }))
            .child("Refresh"),
    );
    hdr = hdr.child(actions);

    let mut rows = div().w_full().flex().flex_col().gap(px(4.0));
    for listing in res.listings.iter().take(6) {
        let stats = if listing.key_stats.is_empty() {
            format!("{} (i{})", listing.base_type, listing.ilvl)
        } else {
            listing.key_stats.clone()
        };
        rows = rows.child(
            div()
                .w_full()
                .min_w_0()
                .px(px(8.0))
                .py(px(5.0))
                .rounded(px(4.0))
                .bg(rgb(RECESS_BG))
                .flex()
                .items_center()
                .justify_between()
                .gap(px(10.0))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_size(px(12.0))
                        .text_color(rgb(TEXT_SOFT))
                        .child(stats),
                )
                .child(
                    div()
                        .flex_shrink_0()
                        .font_family("Consolas")
                        .text_size(px(12.0))
                        .font_weight(FontWeight::BOLD)
                        .text_color(rgb(GOLD_HI))
                        .child(listing.price_label.clone()),
                ),
        );
    }

    div().flex().flex_col().gap(px(6.0)).child(hdr).child(rows)
}

fn render_details_analytics(
    app: &LedgerApp,
    report: &SolveReport,
    selected_move: Option<&RankedMove>,
    cpd: f64,
) -> Div {
    let mut row = div()
        .w_full()
        .min_w_0()
        .flex()
        .flex_wrap()
        .gap(px(12.0));

    if let Some(m) = selected_move {
        let branches = poe2_merchant::build_outcome_branches(m, report.current_value_d);
        if !branches.is_empty() {
            let mut out_card = div()
                .flex_1()
                .min_w(px(320.0))
                .p(px(12.0))
                .rounded(px(6.0))
                .bg(rgb(0x100e12))
                .border_1()
                .border_color(rgb(BORDER))
                .flex()
                .flex_col()
                .gap(px(7.0))
                .child(section_kicker("OUTCOME BRANCHES"));

            for b in branches.iter().take(6) {
                let p_pct = format!("{:>3.0}%", (b.prob * 100.0).min(100.0));
                let ev_s = fmt_craft_value(b.ev_d, cpd);
                let ev_col = if b.is_hit { GREEN } else { AMBER };
                let next_str = if b.next_steps.is_empty() {
                    "Sell As-Is".to_string()
                } else {
                    b.next_steps.join(" → ")
                };
                out_card = out_card.child(
                    div()
                        .w_full()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap(px(2.0))
                        .child(
                            div()
                                .w_full()
                                .min_w_0()
                                .flex()
                                .items_center()
                                .justify_between()
                                .gap(px(8.0))
                                .text_size(px(12.5))
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .flex()
                                        .items_center()
                                        .gap(px(6.0))
                                        .child(
                                            div()
                                                .flex_shrink_0()
                                                .w(px(38.0))
                                                .font_family("Consolas")
                                                .font_weight(FontWeight::BOLD)
                                                .text_color(rgb(GOLD))
                                                .child(p_pct),
                                        )
                                        .child(
                                            div()
                                                .flex_1()
                                                .min_w_0()
                                                .text_color(rgb(TEXT))
                                                .child(b.outcome.clone()),
                                        ),
                                )
                                .child(value_with_orb(app, &ev_s, ev_col, 12.0, 14.0)),
                        )
                        .child(
                            div()
                                .w_full()
                                .min_w_0()
                                .pl(px(44.0))
                                .text_size(px(11.5))
                                .text_color(rgb(CYAN))
                                .child(format!("Next: {next_str}")),
                        ),
                );
            }
            row = row.child(out_card);
        }
    }

    if report.mdp.is_some() || !report.eval_attribution.is_empty() {
        let mut right_card = div()
            .flex_1()
            .min_w(px(280.0))
            .p(px(12.0))
            .rounded(px(6.0))
            .bg(rgb(0x100e12))
            .border_1()
            .border_color(rgb(BORDER))
            .flex()
            .flex_col()
            .gap(px(10.0));

        if let Some(ref mdp) = report.mdp {
            right_card = right_card.child(render_plain_risk_profile(app, mdp, cpd));
        }
        if !report.eval_attribution.is_empty() {
            right_card = right_card.child(render_price_drivers(&report.eval_attribution, cpd));
        }
        row = row.child(right_card);
    }

    row
}

fn render_plain_risk_profile(app: &LedgerApp, mdp: &MdpSummary, cpd: f64) -> Div {
    let r = &mdp.rollout;
    div()
        .flex()
        .flex_col()
        .gap(px(6.0))
        .child(section_kicker("RISK RANGE"))
        .child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap(px(12.0))
                .text_size(px(12.5))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(5.0))
                        .child(div().text_color(rgb(MUTED)).child("Bad luck"))
                        .child(value_with_orb(
                            app,
                            &fmt_craft_value(r.p10_net_d, cpd),
                            AMBER,
                            12.5,
                            14.0,
                        )),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(5.0))
                        .child(div().text_color(rgb(MUTED)).child("Typical"))
                        .child(value_with_orb(
                            app,
                            &fmt_craft_value(r.p50_net_d, cpd),
                            GOLD_HI,
                            12.5,
                            14.0,
                        )),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(5.0))
                        .child(div().text_color(rgb(MUTED)).child("Good luck"))
                        .child(value_with_orb(
                            app,
                            &fmt_craft_value(r.p90_net_d, cpd),
                            GREEN,
                            12.5,
                            14.0,
                        )),
                ),
        )
}

fn render_price_drivers(attrs: &[PriceAttr], cpd: f64) -> Div {
    let mut chips = div().flex().flex_wrap().gap(px(6.0));
    for a in attrs.iter().take(6) {
        let delta = fmt_craft_delta(a.delta_d, cpd);
        let col = if a.delta_d >= 0.0 { GREEN } else { RED };
        chips = chips.child(
            div()
                .px(px(8.0))
                .py(px(3.5))
                .rounded(px(4.0))
                .bg(rgb(RECESS_BG))
                .border_1()
                .border_color(rgb(0x2d261d))
                .flex()
                .items_center()
                .gap(px(6.0))
                .text_size(px(12.0))
                .child(div().text_color(rgb(TEXT_SOFT)).child(a.feature.clone()))
                .child(
                    div()
                        .font_family("Consolas")
                        .font_weight(FontWeight::BOLD)
                        .text_color(rgb(col))
                        .child(delta),
                ),
        );
    }
    div()
        .flex()
        .flex_col()
        .gap(px(5.0))
        .child(section_kicker("WHAT DRIVES THE PRICE"))
        .child(chips)
}

fn render_empty_state(
    app: &LedgerApp,
    craft_snap: &CraftLabSnapshot,
    cx: &mut Context<LedgerApp>,
) -> Div {
    let go_ideas: Vec<_> = app
        .merchant_ui
        .strategies()
        .iter()
        .filter(|s| s.is_go())
        .take(3)
        .cloned()
        .collect();

    let mut card = div()
        .w_full()
        .py(px(44.0))
        .px(px(24.0))
        .rounded(px(6.0))
        .bg(rgb(OBSIDIAN))
        .border_1()
        .border_color(rgb(GOLD_BORDER))
        .flex()
        .flex_col()
        .items_center()
        .gap(px(12.0))
        .child(app.icon_raw("Divine Orb", 44.0))
        .child(
            div()
                .font_family("Georgia")
                .text_size(px(18.5))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(rgb(GOLD_HI))
                .child("Hover any item in PoE2 and press Ctrl+C"),
        )
        .child(
            div()
                .text_size(px(13.0))
                .text_color(rgb(MUTED))
                .child("Or copy an item and click Paste Item for instant sell value and best next orb."),
        )
        .child(
            poe_primary_btn(
                "cl-empty-solve",
                if craft_snap.solving {
                    "Solving…"
                } else {
                    "Paste Item"
                },
            )
            .on_click(cx.listener(|this, _, _, cx| {
                let _ = this.cmd_tx.send(WebCmd::SolveCraftClipboard { depth: 3 });
                this.show_toast("Reading clipboard & solving…", GOLD);
                cx.notify();
            })),
        );

    if !go_ideas.is_empty() {
        let mut ideas_row = div()
            .w_full()
            .max_w(px(860.0))
            .mt(px(14.0))
            .pt(px(14.0))
            .border_t_1()
            .border_color(rgb(BORDER))
            .flex()
            .flex_col()
            .gap(px(8.0))
            .child(section_kicker("CRAFT IDEAS"));
        let mut cards = div().w_full().grid().grid_cols(3).gap(px(10.0));
        for (i, idea) in go_ideas.into_iter().enumerate() {
            let ev_txt = idea
                .ev_div
                .map(|v| format!("{v:+.1}d EV"))
                .unwrap_or_default();
            let url = idea.buy_url.trim().to_string();
            let has_url = !url.is_empty();
            cards = cards.child(
                div()
                    .id(("cl-idea", i))
                    .p(px(12.0))
                    .rounded(px(5.0))
                    .bg(rgb(0x13100d))
                    .border_1()
                    .border_color(rgb(BORDER))
                    .when(has_url, |d| {
                        d.cursor_pointer()
                            .hover(|s| s.border_color(rgb(GOLD)))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                let _ = crate::build_worker::open_url_in_browser(&url);
                                this.show_toast("Opened Buy Base search", GOLD);
                                cx.notify();
                            }))
                    })
                    .flex()
                    .flex_col()
                    .gap(px(4.0))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(px(6.0))
                            .child(
                                div()
                                    .text_size(px(11.5))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(rgb(GOLD))
                                    .child(idea.slot),
                            )
                            .child(
                                div()
                                    .font_family("Consolas")
                                    .text_size(px(12.0))
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(rgb(GREEN))
                                    .child(ev_txt),
                            ),
                    )
                    .child(
                        div()
                            .text_size(px(12.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgb(TEXT))
                            .truncate()
                            .child(idea.title),
                    ),
            );
        }
        ideas_row = ideas_row.child(cards);
        card = card.child(ideas_row);
    }

    card
}

/// Live Well of Souls / Reforging Bench 3-Choice Ranking panel rendered right below the Hero Card.
fn render_unveil_ranking_panel(
    unveil: &poe2_core::models::HudUnveilCard,
    cpd: f64,
) -> Div {
    let modal_title = if unveil.modal_title.is_empty() {
        "WELL OF SOULS"
    } else {
        unveil.modal_title.as_str()
    };
    let item_label = if unveil.item_name.is_empty() {
        unveil.base_type.clone()
    } else if unveil.base_type.is_empty() {
        unveil.item_name.clone()
    } else {
        format!("{} ({})", unveil.item_name, unveil.base_type)
    };
    let panel_border = if unveil.recommend_reroll { AMBER } else { GREEN };

    let mut panel = div()
        .w_full()
        .rounded(px(6.0))
        .bg(linear_gradient(
            180.0,
            linear_color_stop(rgb(STONE_TOP), 0.0),
            linear_color_stop(rgb(STONE_BOT), 1.0),
        ))
        .border_1()
        .border_color(rgb(panel_border))
        .p(px(12.0))
        .flex()
        .flex_col()
        .gap(px(8.0));

    // Header row
    panel = panel.child(
        div()
            .w_full()
            .flex()
            .items_center()
            .justify_between()
            .gap(px(8.0))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .child(glow_dot(panel_border))
                    .child(
                        div()
                            .text_size(px(13.0))
                            .font_weight(FontWeight::BOLD)
                            .text_color(rgb(GOLD_HI))
                            .child(format!("{modal_title} — Live 3-Choice Ranking")),
                    )
                    .child(
                        div()
                            .text_size(px(12.0))
                            .text_color(rgb(MUTED))
                            .child(format!("{item_label} · {} i{}", unveil.slot_key, unveil.ilvl)),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .child(badge_chip("Ctrl+C Auto · F8 Rescan", GOLD, RECESS_BG, BORDER))
                    .child(
                        div()
                            .text_size(px(11.0))
                            .text_color(rgb(DIM))
                            .child(format!("{}ms", unveil.elapsed_ms)),
                    ),
            ),
    );

    // Emerald PICK #N or Amber REROLL w/ ECHOES verdict banner
    if !unveil.verdict_banner.is_empty() {
        let (bg, brd, fg) = if unveil.recommend_reroll {
            (0x281d0b, AMBER, 0xffd97d)
        } else {
            (0x0d281e, GREEN, 0x6ef2ba)
        };
        let mut banner = div()
            .w_full()
            .px(px(12.0))
            .py(px(7.0))
            .rounded(px(5.0))
            .bg(rgb(bg))
            .border_1()
            .border_color(rgb(brd))
            .flex()
            .items_center()
            .justify_between()
            .gap(px(8.0))
            .child(
                div()
                    .text_size(px(13.5))
                    .font_weight(FontWeight::BOLD)
                    .text_color(rgb(fg))
                    .child(unveil.verdict_banner.clone()),
            );
        if unveil.reroll_ev_div > 0.0 {
            banner = banner.child(
                div()
                    .text_size(px(11.5))
                    .text_color(rgb(TEXT_SOFT))
                    .child(format!(
                        "Echoes Reroll Avg: {}",
                        fmt_craft_value(unveil.reroll_ev_div, cpd)
                    )),
            );
        }
        panel = panel.child(banner);
    }

    // 3 Choice rows in exact top-to-bottom on-screen order (#1, #2, #3)
    for (idx, c) in unveil.choices.iter().take(3).enumerate() {
        let box_num = if c.box_index > 0 { c.box_index } else { idx + 1 };
        let (row_bg, row_brd) = if c.is_best {
            if unveil.recommend_reroll {
                (0x1f1a10, GOLD)
            } else {
                (0x10261d, GREEN)
            }
        } else {
            (RECESS_BG, BORDER)
        };
        let (tier_fg, tier_bg, tier_bdr) = match c.tier_label.as_str() {
            "T1" => (0x6ef2ba, 0x153324, GREEN),
            "T2" | "T3" => (0x93c5fd, 0x132638, BLUE),
            "D" => (POE_MOD_DESEC, 0x122e24, GREEN),
            "F" => (RED, 0x301818, RED),
            _ => (MUTED, 0x1e1c22, BORDER),
        };
        let has_mdp_upside = c.mdp_ev_div > c.sell_div + 0.05;
        let mod_disp = c.mod_text.replace('\n', " / ");

        let mut left_group = div()
            .min_w_0()
            .flex_1()
            .flex()
            .items_center()
            .gap(px(8.0))
            .child(
                div()
                    .w(px(24.0))
                    .flex_shrink_0()
                    .text_size(px(12.5))
                    .font_weight(FontWeight::BOLD)
                    .text_color(rgb(if c.is_best { GOLD_HI } else { MUTED }))
                    .child(format!("#{box_num}")),
            );

        if !c.tier_label.is_empty() {
            left_group = left_group.child(badge_chip(&c.tier_label, tier_fg, tier_bg, tier_bdr));
        }

        left_group = left_group.child(
            div()
                .min_w_0()
                .flex_1()
                .text_size(px(13.0))
                .font_weight(if c.is_best {
                    FontWeight::SEMIBOLD
                } else {
                    FontWeight::NORMAL
                })
                .text_color(rgb(if c.is_best { TEXT } else { TEXT_SOFT }))
                .child(mod_disp),
        );

        let mut right_group = div()
            .flex_shrink_0()
            .flex()
            .items_center()
            .gap(px(8.0));
        if has_mdp_upside {
            right_group = right_group.child(badge_chip(
                &format!("MDP {}", fmt_craft_value(c.mdp_ev_div, cpd)),
                CYAN,
                0x112430,
                CYAN,
            ));
        }
        right_group = right_group
            .child(
                div()
                    .text_size(px(13.0))
                    .font_weight(FontWeight::BOLD)
                    .text_color(rgb(if c.is_best {
                        if unveil.recommend_reroll { GOLD_HI } else { GREEN }
                    } else {
                        TEXT_SOFT
                    }))
                    .child(if c.is_best {
                        format!("★ {}", c.list_price)
                    } else {
                        c.list_price.clone()
                    }),
            )
            .child(
                div()
                    .w(px(62.0))
                    .text_size(px(12.0))
                    .text_color(rgb(if c.is_best { GREEN } else { MUTED }))
                    .child(c.delta_label.clone()),
            );

        panel = panel.child(
            div()
                .w_full()
                .px(px(10.0))
                .py(px(8.0))
                .rounded(px(5.0))
                .bg(rgb(row_bg))
                .border_1()
                .border_color(rgb(row_brd))
                .flex()
                .items_center()
                .justify_between()
                .gap(px(10.0))
                .child(left_group)
                .child(right_group),
        );
    }

    panel
}

/// Compact horizontal Recent Strip: last 5 solved items + `[All (N) ▾]` toggle.
fn render_recent_strip(
    app: &LedgerApp,
    history: &[CraftHistoryEntry],
    show_all: bool,
    cpd: f64,
    cx: &mut Context<LedgerApp>,
) -> Div {
    let total = history.len();
    let cap = if show_all { total.min(20) } else { 5 };

    let mut chips = div().flex().flex_wrap().items_center().gap(px(6.0));
    for (idx, entry) in history.iter().take(cap).enumerate() {
        let raw_clone = entry.raw_text.clone();
        let ev_str = poe2_merchant::format_listable_price(entry.best_ev_d, cpd);
        chips = chips.child(
            div()
                .id(("cl-hist-chip", idx))
                .px(px(10.0))
                .py(px(5.0))
                .rounded(px(5.0))
                .cursor_pointer()
                .bg(rgb(0x13110e))
                .border_1()
                .border_color(rgb(0x2c241b))
                .hover(|s| s.border_color(rgb(GOLD)))
                .on_click(cx.listener(move |this, _, _, cx| {
                    let _ = this.cmd_tx.send(WebCmd::SolveCraftText {
                        text: raw_clone.clone(),
                        depth: 3,
                    });
                    cx.notify();
                }))
                .flex()
                .items_center()
                .gap(px(7.0))
                .child(
                    div()
                        .max_w(px(210.0))
                        .truncate()
                        .text_size(px(12.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(rgb(TEXT))
                        .child(entry.item_title.clone()),
                )
                .child(value_with_orb(app, &ev_str, GOLD_HI, 11.5, 13.0)),
        );
    }

    if total > 5 {
        chips = chips.child(
            poe_btn("cl-hist-all-toggle")
                .px(px(9.0))
                .py(px(4.5))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.craft_lab_ui.show_all_history = !this.craft_lab_ui.show_all_history;
                    cx.notify();
                }))
                .child(if show_all {
                    "Less ▴".to_string()
                } else {
                    format!("All ({total}) ▾")
                }),
        );
    }

    div()
        .w_full()
        .px(px(12.0))
        .py(px(9.0))
        .rounded(px(6.0))
        .bg(rgb(STONE_BOT))
        .border_1()
        .border_color(rgb(BORDER))
        .flex()
        .flex_wrap()
        .items_center()
        .gap(px(10.0))
        .child(section_kicker("RECENT"))
        .child(chips)
}

// ----------------------------------------------------------------------------- Local Primitives

fn meta_tag(text: &str, col: u32) -> Div {
    div()
        .flex_shrink_0()
        .px(px(7.5))
        .py(px(2.5))
        .rounded(px(3.5))
        .bg(rgb(0x151318))
        .border_1()
        .border_color(rgb(0x342a1d))
        .font_family("Consolas")
        .text_size(px(11.5))
        .text_color(rgb(col))
        .child(text.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn craft_lab_ui_defaults_to_details_collapsed() {
        let ui = CraftLabUiState::default();
        assert!(!ui.details_expanded);
        assert!(!ui.show_all_history);
        assert_eq!(ui.selected_move_idx, 0);
    }

    #[test]
    fn market_badge_uses_plain_english_never_live_5c() {
        let mut snap = CraftLabSnapshot::default();
        let (lbl, _, _, _, _, needs_update) = format_gpui_market_badge(&snap);
        assert!(lbl.contains("Estimate only"));
        assert!(needs_update);

        snap.surface_used = true;
        snap.valuation_source = "LiveSurface".into();
        snap.surface_age_secs = Some(120);
        snap.live_comps_count = 5;
        snap.live_comps_min_d = Some(12.0);
        snap.live_comps_max_d = Some(18.0);
        let (lbl2, _, _, _, _, needs_update2) = format_gpui_market_badge(&snap);
        assert_eq!(lbl2, "5 live listings · 12–18d");
        assert!(!lbl2.contains("5c"));
        assert!(!needs_update2);
    }

    #[test]
    fn plain_hit_odds_formats_cleanly() {
        assert_eq!(format_plain_hit_odds(1.0), "100% win");
        assert_eq!(format_plain_hit_odds(0.51), "About 1 in 2 works");
        assert_eq!(format_plain_hit_odds(0.33), "About 1 in 3 works");
        assert_eq!(format_plain_hit_odds(0.25), "About 1 in 4 works");
    }

    #[test]
    fn fmt_craft_value_switches_at_0_85_div() {
        assert_eq!(fmt_craft_value(0.5, 20.0), "10c");
        assert_eq!(fmt_craft_value(0.2, 20.0), "4.0c");
        assert_eq!(fmt_craft_value(0.84, 22.0), "18c");
        assert_eq!(fmt_craft_value(0.85, 22.0), "0.85d");
        assert_eq!(fmt_craft_value(12.34, 22.0), "12.34d");
        assert_eq!(fmt_craft_delta(1.5, 22.0), "+1.50d");
        assert_eq!(fmt_craft_delta(-0.25, 20.0), "-5.0c");
    }

    #[test]
    fn format_craft_brief_clipboard_returns_three_compact_lines() {
        let rep = SolveReport {
            engine: "Live Trade2 Surface".to_string(),
            item: "Dread Stride".to_string(),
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
            current_value_d: 32.0,
            current_floor_q30_d: 28.0,
            current_median_q50_d: 32.0,
            comp_confidence: CompConfidence::High,
            local_k_comps: 15,
            knn_median_div: Some(32.0),
            unk_poe2db_weights: 0,
            depth: 3,
            states_evaluated: 80,
            elapsed_ms: 5.0,
            warnings: Vec::new(),
            eval_attribution: Vec::new(),
            ranked_lines: vec![RankedMove {
                action: "Exalted Orb".to_string(),
                short_name: "Exalt Suffix".to_string(),
                kind: "EXALT_S".to_string(),
                badge: "HIGH EV".to_string(),
                ev_d: 42.5,
                floor_ev_d: None,
                cost_d: 0.05,
                gain_d: 10.45,
                exp_total_spend_d: None,
                std_d: None,
                target_slot_id: "S3".to_string(),
                target_mod_text: "Open Suffix".to_string(),
                target_mode: "add".to_string(),
                next_step_short: String::new(),
                outcomes: Vec::new(),
                unveil_picks: Vec::new(),
                unveil_pick_hint: None,
            }],
            mdp: None,
            listed_ask_div: None,
            listed_ask_label: None,
            min_net_skipped: None,
        };
        let brief = format_craft_brief_clipboard(&rep, 22.0);
        let lines: Vec<&str> = brief.lines().collect();
        assert_eq!(lines.len(), 3, "brief must be 3 lines: {brief}");
        assert!(lines[0].contains("Dread Stride (Sekhema Sandals)"));
        assert!(lines[0].contains("Boots (INT) i82"));
        assert!(lines[0].contains("JACKPOT"));
        assert!(lines[1].contains("#1 Exalt Suffix"));
        assert!(lines[1].contains("EV 42.50d"));
        assert!(lines[1].contains("Net +10.45d"));
        assert!(lines[1].contains("Sell 32d"));
        assert!(lines[2].contains("400+ cliff"));
    }

    #[test]
    fn hit_miss_summary_flags_high_variance_below_35_pct_and_surface_badge_formats() {
        let risky = RankedMove {
            action: "Chaos Orb".into(),
            short_name: "Chaos Prefix".into(),
            kind: "CHAOS_P".into(),
            badge: "EV+".into(),
            ev_d: 11.4,
            floor_ev_d: None,
            cost_d: 0.2,
            gain_d: 2.4,
            exp_total_spend_d: None,
            std_d: None,
            target_slot_id: "P3".into(),
            target_mod_text: String::new(),
            target_mode: "reroll".into(),
            next_step_short: String::new(),
            outcomes: vec![
                poe2_craft_solver::ActionOutcome {
                    label: "T1 ES".into(),
                    prob: 0.28,
                    ev_from_here_d: 30.0,
                    next_best: "STOP".into(),
                    next_steps: vec![],
                    es_proj: 450,
                    removed_mod: None,
                    added_mod: None,
                },
                poe2_craft_solver::ActionOutcome {
                    label: "Miss".into(),
                    prob: 0.72,
                    ev_from_here_d: 4.2,
                    next_best: "STOP".into(),
                    next_steps: vec![],
                    es_proj: 310,
                    removed_mod: None,
                    added_mod: None,
                },
            ],
            unveil_picks: Vec::new(),
            unveil_pick_hint: None,
        };
        let hms = compute_hit_miss_summary(&risky, 9.0).expect("risky summary");
        assert!(hms.is_high_variance, "28% hit rate must trigger HIGH VARIANCE");
        assert!((hms.hit_ev_d - 30.0).abs() < 0.01);
        assert!((hms.miss_ev_d - 4.2).abs() < 0.01);

        let mut snap = CraftLabSnapshot {
            report: Some(SolveReport {
                engine: String::new(),
                item: String::new(),
                item_name: String::new(),
                base_type: String::new(),
                item_class: String::new(),
                rarity: "Rare".into(),
                slot_key: "Ring".into(),
                slot_id: 0,
                ilvl: 82,
                quality: 0,
                sockets: 0,
                corrupted: false,
                lock_reason: None,
                slots: String::new(),
                visual_slots: Default::default(),
                chaos_per_div: 22.0,
                vendor_for_gold: false,
                projected_es_greater: 0,
                projected_es_perfect: 0,
                total_dps: 0.0,
                phys_dps: 0.0,
                ele_dps: 0.0,
                current_value_d: 2.0,
                current_floor_q30_d: 1.5,
                current_median_q50_d: 2.0,
                comp_confidence: CompConfidence::High,
                local_k_comps: 10,
                knn_median_div: None,
                unk_poe2db_weights: 0,
                depth: 3,
                states_evaluated: 10,
                elapsed_ms: 1.0,
                warnings: vec![],
                eval_attribution: vec![],
                ranked_lines: vec![],
                mdp: None,
                listed_ask_div: None,
                listed_ask_label: None,
                min_net_skipped: None,
            }),
            ..Default::default()
        };
        assert_eq!(format_gpui_surface_status(&snap).label, "Ring · GBDT Offline");

        snap.surface_used = true;
        snap.valuation_source = "LiveSurface".into();
        snap.surface_age_secs = Some(240);
        snap.live_comps_count = 8;
        snap.surface_total_queries = 12;
        snap.surface_populated_queries = 12;
        snap.surface_complete = true;
        let ok = format_gpui_surface_status(&snap);
        assert_eq!(ok.label, "Ring · Live 4m (12/12)");
        assert!(!ok.needs_update);

        snap.surface_populated_queries = 7;
        snap.surface_total_queries = 8;
        snap.surface_complete = false;
        let partial = format_gpui_surface_status(&snap);
        assert_eq!(partial.label, "Ring · Partial 7/8 · 4m");
        assert!(partial.needs_update);
    }

    #[test]
    fn min_profit_presets_match_data_backed_values_and_round_trip() {
        let labels: Vec<&str> = MinProfitPreset::ALL.iter().map(|p| p.label()).collect();
        assert_eq!(labels, vec!["Off", "1d", "1.5d", "2d", "3d", "5d"]);
        for preset in MinProfitPreset::ALL {
            assert_eq!(MinProfitPreset::from_div(preset.to_div()), preset);
        }
        assert_eq!(MinProfitPreset::from_div(0.0), MinProfitPreset::Off);
        assert_eq!(MinProfitPreset::from_div(f64::NAN), MinProfitPreset::Off);
        assert_eq!(MinProfitPreset::from_div(1.5), MinProfitPreset::D1_5);
        assert_eq!(MinProfitPreset::from_div(10.0), MinProfitPreset::D5);
    }
}
