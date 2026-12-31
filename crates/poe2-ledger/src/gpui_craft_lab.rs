//! Native GPUI (`gpui 0.2.2`) **Craft Lab** tab for `PoE2 Crafting Bench` (V3).
//!
//! Powered by the V3 Unified Live Pricer + Concrete-Outcome Craft Advisor (`CraftAdvisorReport`)
//! and the 10-slot Declarative Live Recipe Scanner (`RecipeEvalSheet`):
//! - Slim top bar: `[Paste Item (Ctrl+V)]` · Unified V3 Price Source & Reliability pill ·
//!   `Min Profit` preset pills · `[Scan 10-Slot Recipes]` · `[Check Trade2]`.
//! - Unified Price Header: Fair / Fast price + `Live Trade2` floor/q25/med + `ML Prior` est/range/conf
//!   + `PriceReliability` pill + unfinished Q20/Iron ES jump callout.
//! - 2-column main card: Left PoE2 Item Mod Card (P1–P3 / S1–S3 with target highlight) |
//!   Right Verdict Hero Pedestal (Orb + Omen sockets, headline profit or 1-click copyable sell price,
//!   transparent math summary, `OutcomeDetail` breakdown rows, and clickable `#1..#6` Alternatives table).
//! - Collapsible `▸ Live Comps & Brief (D)` drawer: Live Trade2 Comps table with clickable search URL
//!   and `[Copy Brief]`.
//! - **10-Slot Craft Recipes** panel: live profit/ROI table with clickable `[Buy ↗]` & `[Sell ↗]` Trade2 links.
//! - Compact horizontal Recent Strip (last 5 solved items + `[All (N) ▾]` toggle).

#![cfg(windows)]

use crate::craft_lab_worker::{CraftHistoryEntry, CraftLabSnapshot};
use crate::gpui_app::LedgerApp;
use crate::gpui_primitives::{
    badge_chip, glow_dot, gold_hairline, poe_btn, poe_primary_btn, section_kicker,
    shortcut_hint_strip, status_pill,
};
use crate::hud_cards::{v3_live_vs_ml_spread_note, v3_source_label};
use crate::web::WebCmd;
use gpui::{
    BoxShadow, ClipboardItem, Context, Div, FontWeight, div, linear_color_stop, linear_gradient,
    point, prelude::*, px, rgb, rgba,
};
use poe2_craft_solver::Poe2Db;
use poe2_merchant::craft_advisor::{AdvisorMove, CraftAdvisorReport};
use poe2_merchant::live_comps::{LiveCompsResult, PriceReliability};
use poe2_merchant::recipes::{RecipeEvalSheet, RecipeLiveEval};
use poe2_merchant::v3_pricer::V3PriceSource;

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

/// Build a compact 3-line clipboard brief directly from a V3 [`CraftAdvisorReport`].
pub fn format_craft_brief_v3(report: &CraftAdvisorReport, cpd: f64) -> String {
    let title = if report.item_name.trim().is_empty() {
        report.base_type.clone()
    } else if report.base_type.trim().is_empty() {
        report.item_name.clone()
    } else {
        format!("{} ({})", report.item_name, report.base_type)
    };
    let v = &report.verdict;
    let src = v3_source_label(report.pricing.source);
    let rel = report.pricing.reliability.as_str();
    let es_tag = if report.projected_es > 0 {
        if report.projected_es > report.observed_es && report.observed_es > 0 {
            format!(" | {}->{} ES", report.observed_es, report.projected_es)
        } else {
            format!(" | {} ES", report.projected_es)
        }
    } else {
        String::new()
    };
    let line1 = format!(
        "{title} | {} i{}{es_tag} | {src} ({rel})",
        report.slot_key, report.ilvl
    );
    let line2 = format!(
        "#1 {} [{}] | EV {} | Net {} | Fair {} / Fast {}",
        v.short_name,
        v.badge,
        fmt_craft_value(v.ev_div, cpd),
        fmt_craft_delta(v.net_div, cpd),
        fmt_craft_value(report.pricing.fair_div, cpd),
        fmt_craft_value(report.pricing.fast_div, cpd),
    );
    let mut line3_parts: Vec<String> = Vec::new();
    if !v.transparent_summary.trim().is_empty() {
        line3_parts.push(v.transparent_summary.clone());
    }
    if let Some(m2) = report.alternatives.get(1)
        && m2.short_name != v.short_name
    {
        line3_parts.push(format!(
            "#2 {} ({})",
            m2.short_name,
            fmt_craft_delta(m2.net_div, cpd)
        ));
    }
    if let Some(ref fin) = report.pricing.unfinished_finish_note {
        line3_parts.push(fin.clone());
    }
    format!("{line1}\n{line2}\n{}", line3_parts.join(" | "))
}

/// Visual badge descriptor for the V3 unified pricing source & reliability pill.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct V3SourceBadge {
    pub label: String,
    pub dot_color: u32,
    pub fg: u32,
    pub bg: u32,
    pub border: u32,
}

pub fn v3_price_source_badge(report: &CraftAdvisorReport) -> V3SourceBadge {
    let src = v3_source_label(report.pricing.source);
    let rel = match report.pricing.reliability {
        PriceReliability::High => "High",
        PriceReliability::Moderate => "Moderate",
        PriceReliability::Low => "Low",
    };
    let comps_n = report
        .pricing
        .live_comps
        .as_ref()
        .map_or(0, |lc| lc.comp_count);
    let label = if comps_n > 0 {
        format!("{} · {src} ({comps_n} comps · {rel})", report.slot_key)
    } else {
        format!("{} · {src} ({rel})", report.slot_key)
    };
    let (dot_color, fg, bg, border) = match (report.pricing.source, report.pricing.reliability) {
        (V3PriceSource::LiveCompsAndMl | V3PriceSource::LiveUnique, PriceReliability::High) => {
            (GREEN, GREEN, 0x0d2219, 0x1f5940)
        }
        (V3PriceSource::LiveCompsAndMl | V3PriceSource::LiveUnique, PriceReliability::Moderate) => {
            (CYAN, CYAN, 0x0b222c, 0x1f5266)
        }
        (V3PriceSource::PoeNinjaUnique, PriceReliability::High) => {
            (GREEN, GREEN, 0x0d2219, 0x1f5940)
        }
        (V3PriceSource::PoeNinjaUnique, _) => (CYAN, CYAN, 0x0b222c, 0x1f5266),
        (V3PriceSource::LocalModel, _) => (CYAN, CYAN, 0x0b222c, 0x1f5266),
        (V3PriceSource::MlPrior, PriceReliability::Moderate | PriceReliability::High) => {
            (GOLD_HI, GOLD_HI, 0x221b0f, GOLD_BORDER)
        }
        (V3PriceSource::Vendor, _) => (MUTED, MUTED, 0x18161a, BORDER),
        (V3PriceSource::Unavailable, _) => (AMBER, AMBER, 0x241b0c, 0x664e22),
        _ => (AMBER, AMBER, 0x241b0c, 0x664e22),
    };
    V3SourceBadge {
        label,
        dot_color,
        fg,
        bg,
        border,
    }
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
    let data_dir_opt = app.data_dir.clone();
    app.merchant_ui
        .ensure_loaded(&state_dir, &league, merch_seq, false);
    app.sim_ui
        .ensure_loaded(&state_dir, data_dir_opt.as_deref(), &league, false);

    let craft_seq = app.snap.craft_lab.as_ref().map_or(0, |s| s.seq);
    if craft_seq != app.craft_lab_ui.last_seen_seq {
        app.craft_lab_ui.last_seen_seq = craft_seq;
        app.craft_lab_ui.selected_move_idx = 0;
    }

    let default_craft_snap = CraftLabSnapshot::default();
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

    // 1. Slim Top Bar: Paste Item · V3 Source Pill · Min Profit · Scan 10-Slot Recipes · Check Trade2
    root = root.child(render_top_bar(
        craft_snap,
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

    // 2. Unified Price Header + 2-Column Main Card OR Empty State
    if let Some(ref report) = craft_snap.advisor_report {
        let clamped_idx = if report.alternatives.is_empty() {
            0
        } else {
            selected_idx.min(report.alternatives.len().saturating_sub(1))
        };
        let selected_move = report
            .alternatives
            .get(clamped_idx)
            .unwrap_or(&report.verdict);
        let is_jackpot =
            poe2_core::models::is_jackpot_craft(report.pricing.fair_div, report.verdict.ev_div);

        // Unified Price Header Bar (Live Trade2 floor/q25/med + ML Prior est/range/conf + Reliability)
        root = root.child(render_unified_price_header(app, report, cpd, cx));

        // 2-Column Split: Item Mod Card | Verdict Pedestal + Outcome Breakdown + Alternatives (#1..#6)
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
                    app.sim_ui.db(),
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

        // Live Well of Souls 3-Choice Ranking panel (when an unveil scan ran)
        if let Some(ref unveil) = craft_snap.last_unveil_card {
            root = root.child(render_unveil_ranking_panel(unveil, cpd));
        }

        // Collapsible Live Comps & Brief drawer
        let brief_text = format_craft_brief_v3(report, cpd);
        let live_comps_ref = craft_snap
            .live_comps
            .as_ref()
            .or(report.pricing.live_comps.as_ref());
        let comps_summary_hint = match live_comps_ref {
            Some(lc) if lc.comp_count > 0 => format!(
                "{} live listings · floor {} · med {}",
                lc.comp_count,
                lc.floor_div
                    .map(|d| fmt_craft_value(d, cpd))
                    .unwrap_or_else(|| "—".into()),
                lc.median_div
                    .map(|d| fmt_craft_value(d, cpd))
                    .unwrap_or_else(|| "—".into())
            ),
            _ => "Live Trade2 listings & clipboard brief".to_string(),
        };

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
                                            "▾ Live Comps & Brief (D)"
                                        } else {
                                            "▸ Live Comps & Brief (D)"
                                        }),
                                )
                                .child(
                                    div()
                                        .text_size(px(12.0))
                                        .text_color(rgb(MUTED))
                                        .child(comps_summary_hint),
                                ),
                        )
                        .child({
                            let bt = brief_text.clone();
                            poe_btn("cl-copy-brief")
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    cx.write_to_clipboard(ClipboardItem::new_string(bt.clone()));
                                    this.show_toast("Copied V3 craft brief", GREEN);
                                    cx.notify();
                                }))
                                .child("Copy Brief")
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
                            .gap(px(10.0))
                            .child(render_live_comps_strip(
                                app,
                                craft_snap,
                                live_comps_ref,
                                cpd,
                                cx,
                            )),
                    )
                }),
        );
    } else {
        root = root.child(render_empty_state(app, craft_snap, cx));
    }

    // 3. 10-Slot Declarative Craft Recipes Scanner panel
    root = root.child(render_recipes_panel(app, craft_snap, cpd, cx));

    // 4. Compact Horizontal Recent Strip (last 5 + [All (N) ▾])
    if !craft_snap.history.is_empty() {
        root = root.child(render_recent_strip(
            app,
            &craft_snap.history,
            app.craft_lab_ui.show_all_history,
            cpd,
            cx,
        ));
    }

    // 5. Sleek Discoverable Shortcut Strip
    root = root.child(shortcut_hint_strip(&[
        ("Ctrl+V", "Paste & Evaluate"),
        ("F8", "Unveil Scan"),
        ("[ / ]", "Alternatives"),
        ("C", "Copy Price"),
        ("T", "Trade2 Comps"),
        ("D", "Live Comps"),
    ]));

    root
}

/// Slim top bar: `[Paste Item]` · V3 Source/Reliability pill · `Min Profit` preset pills ·
/// `[Scan 10-Slot Recipes]` · `[Check Trade2]`.
fn render_top_bar(
    craft_snap: &CraftLabSnapshot,
    min_craft_net_div: f64,
    cx: &mut Context<LedgerApp>,
) -> Div {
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
                    let min_d = opt.to_div();
                    p.min_craft_net_div = Some(min_d);
                    p.craft_stash_min_gain_div = Some(min_d);
                    let msg = if opt == MinProfitPreset::Off {
                        "Min craft profit: Off".to_string()
                    } else {
                        format!("Min craft profit: {} (re-ranking…)", opt.label())
                    };
                    this.push_settings(p, Some(&msg), cx);
                }))
                .child(opt.label())
        }));

    let has_report = craft_snap.advisor_report.is_some();

    let mut left_group = div()
        .flex()
        .items_center()
        .gap(px(10.0))
        .min_w_0()
        .child(
            poe_primary_btn(
                "cl-solve-cb",
                if craft_snap.solving {
                    "Evaluating…"
                } else {
                    "Paste Item (Ctrl+V)"
                },
            )
            .on_click(cx.listener(|this, _, _, cx| {
                let _ = this.cmd_tx.send(WebCmd::SolveCraftClipboard);
                this.show_toast("Evaluating clipboard item via V3 Advisor…", GOLD);
                cx.notify();
            })),
        );

    if let Some(ref rep) = craft_snap.advisor_report {
        let b = v3_price_source_badge(rep);
        left_group = left_group.child(
            div()
                .id("cl-v3-source-badge")
                .px(px(11.0))
                .py(px(5.0))
                .rounded_full()
                .bg(rgb(b.bg))
                .border_1()
                .border_color(rgb(b.border))
                .flex()
                .items_center()
                .gap(px(7.0))
                .child(glow_dot(b.dot_color))
                .child(
                    div()
                        .text_size(px(12.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(rgb(b.fg))
                        .child(b.label),
                ),
        );
    }

    let mut rhs = div()
        .flex_shrink_0()
        .flex()
        .flex_wrap()
        .items_center()
        .gap(px(8.0))
        .child(min_profit_bar);

    let mut scan_btn = poe_btn("cl-scan-recipes")
        .px(px(10.0))
        .py(px(4.5))
        .child(if craft_snap.recipes_loading {
            "Scanning Recipes…"
        } else {
            "Scan 10-Slot Recipes"
        });
    if craft_snap.recipes_loading {
        scan_btn = scan_btn
            .opacity(0.65)
            .border_color(rgb(AMBER))
            .text_color(rgb(AMBER));
    } else {
        scan_btn = scan_btn
            .border_color(rgb(GOLD_BORDER))
            .text_color(rgb(GOLD_HI))
            .on_click(cx.listener(|this, _, _, cx| {
                this.trigger_scan_craft_recipes(false, cx);
            }));
    }
    rhs = rhs.child(scan_btn);

    if has_report {
        let mut btn = poe_btn("cl-live-comps")
            .on_click(cx.listener(|this, _, _, cx| {
                this.craft_lab_ui.details_expanded = true;
                let _ = this
                    .cmd_tx
                    .send(WebCmd::FetchCraftLiveComps { no_cache: true });
                this.show_toast("Refreshing live Trade2 listings…", GOLD);
                cx.notify();
            }))
            .child(if craft_snap.live_comps_loading {
                "Checking…"
            } else {
                "Check Trade2"
            });
        if craft_snap
            .advisor_report
            .as_ref()
            .is_some_and(|r| r.pricing.reliability == PriceReliability::Low)
            && !craft_snap.live_comps_loading
        {
            btn = btn.border_color(rgb(AMBER)).text_color(rgb(AMBER));
        }
        rhs = rhs.child(btn);
    }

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
        .child(left_group)
        .child(rhs)
}

/// Unified V3 Price Header strip: Fair/Fast price + Live Trade2 floor/q25/med + ML Prior est/range/conf
/// + Reliability pill + unfinished Q20/Iron ES jump callout + subtle spread note if >= 2.5x & >= 3d.
fn render_unified_price_header(
    app: &LedgerApp,
    report: &CraftAdvisorReport,
    cpd: f64,
    cx: &mut Context<LedgerApp>,
) -> Div {
    let p = &report.pricing;
    let fair_str = fmt_craft_value(p.fair_div, cpd);
    let fast_str = fmt_craft_value(p.fast_div, cpd);
    let (rel_label, rel_fg, rel_bg, rel_bdr) = match p.reliability {
        PriceReliability::High => ("HIGH RELIABILITY", GREEN, 0x0d2219, 0x1f5940),
        PriceReliability::Moderate => ("MODERATE", CYAN, 0x0b222c, 0x1f5266),
        PriceReliability::Low => ("LOW RELIABILITY", AMBER, 0x241b0c, 0x664e22),
    };

    let mut top_row = div()
        .w_full()
        .flex()
        .flex_wrap()
        .items_center()
        .justify_between()
        .gap(px(10.0))
        .child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap(px(12.0))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.0))
                        .child(div().text_size(px(11.5)).text_color(rgb(MUTED)).child("FAIR"))
                        .child(value_with_orb(app, &fair_str, GOLD_HI, 16.0, 16.0)),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.0))
                        .child(div().text_size(px(11.5)).text_color(rgb(MUTED)).child("FAST"))
                        .child(value_with_orb(app, &fast_str, TEXT_SOFT, 14.0, 14.0)),
                )
                .child(badge_chip(
                    v3_source_label(p.source),
                    GOLD_HI,
                    0x1e1810,
                    GOLD_BORDER,
                ))
                .child(badge_chip(rel_label, rel_fg, rel_bg, rel_bdr)),
        );

    let mut sources_rhs = div()
        .flex()
        .flex_wrap()
        .items_center()
        .gap(px(10.0));

    if let Some(ref lc) = p.live_comps
        && lc.comp_count > 0
    {
        let floor_s = lc
            .floor_div
            .map(|d| fmt_craft_value(d, cpd))
            .unwrap_or_else(|| "—".into());
        let q25_s = lc
            .q25_div
            .map(|d| fmt_craft_value(d, cpd))
            .unwrap_or_else(|| "—".into());
        let med_s = lc
            .median_div
            .map(|d| fmt_craft_value(d, cpd))
            .unwrap_or_else(|| "—".into());
        sources_rhs = sources_rhs.child(status_pill(
            &format!("Live Trade2: {floor_s} / q25 {q25_s} / med {med_s} ({} comps)", lc.comp_count),
            Some(GREEN),
            TEXT_SOFT,
            0x0d1f18,
            0x1f5940,
        ));
        if !lc.trade_url.trim().is_empty() {
            let url = lc.trade_url.clone();
            sources_rhs = sources_rhs.child(
                poe_btn("cl-hdr-open-trade2")
                    .px(px(8.0))
                    .py(px(3.0))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let _ = crate::build_worker::open_url_in_browser(&url);
                        this.show_toast("Opened Trade2 comps in browser", GOLD);
                        cx.notify();
                    }))
                    .child("Trade2 ↗"),
            );
        }
    }

    if let Some(ref ml) = p.ml_estimate
        && ml.price_div > 0.0
    {
        let est_s = fmt_craft_value(ml.price_div, cpd);
        let range_s = if ml.low_div > 0.0 && ml.high_div > ml.low_div {
            format!(
                " ({}–{})",
                fmt_craft_value(ml.low_div, cpd),
                fmt_craft_value(ml.high_div, cpd)
            )
        } else {
            String::new()
        };
        sources_rhs = sources_rhs.child(status_pill(
            &format!("ML Prior: {est_s}{range_s} · {}% conf", ml.confidence),
            Some(BLUE),
            TEXT_SOFT,
            0x111824,
            0x2a4563,
        ));
    }

    top_row = top_row.child(sources_rhs);

    let spread_note = v3_live_vs_ml_spread_note(report, cpd);
    let mut wrap = div()
        .w_full()
        .px(px(14.0))
        .py(px(9.0))
        .rounded(px(6.0))
        .bg(rgb(0x12100e))
        .border_1()
        .border_color(rgb(BORDER))
        .flex()
        .flex_col()
        .gap(px(6.0))
        .child(top_row);

    if p.unfinished_finish_note.is_some() || spread_note.is_some() {
        let mut notes_row = div().flex().flex_wrap().items_center().gap(px(8.0));
        if let Some(ref fin_note) = p.unfinished_finish_note {
            notes_row = notes_row.child(badge_chip(fin_note, 0xa8f7ff, 0x0b2733, CYAN));
        }
        if let Some(ref sn) = spread_note {
            notes_row = notes_row.child(badge_chip(sn, AMBER, 0x241b0c, 0x664e22));
        }
        wrap = wrap.child(notes_row);
    }

    wrap
}

/// Left Column: Clean PoE2 Item Mod Card parsed from raw item text with target highlight.
fn render_item_card_left(
    report: &CraftAdvisorReport,
    selected_move: &AdvisorMove,
    raw_text: &str,
    poe2db: Option<&Poe2Db>,
) -> Div {
    let title = if report.item_name.trim().is_empty() {
        report.base_type.to_ascii_uppercase()
    } else {
        report.item_name.to_ascii_uppercase()
    };
    let base_up = report.base_type.to_ascii_uppercase();
    let is_jackpot =
        poe2_core::models::is_jackpot_craft(report.pricing.fair_div, report.verdict.ev_div);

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
        .when(!report.item_name.trim().is_empty(), |d| {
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
    stat_chips = stat_chips.child(meta_tag(
        &format!(
            "{}/{}P · {}/{}S",
            report.prefixes, report.max_prefixes, report.suffixes, report.max_suffixes
        ),
        MUTED,
    ));
    if report.projected_es > 0 {
        let es_lbl = if report.observed_es > 0 && report.projected_es > report.observed_es {
            format!("{} → {} ES", report.observed_es, report.projected_es)
        } else {
            format!("{} ES", report.projected_es)
        };
        stat_chips = stat_chips.child(meta_tag(&es_lbl, POE_MOD));
    }
    if report.is_fractured {
        stat_chips = stat_chips.child(badge_chip("FRACTURED", GOLD_HI, 0x261d0e, GOLD_BORDER));
    }
    if report.is_crafted {
        stat_chips = stat_chips.child(badge_chip("CRAFTED", CYAN, 0x0d242e, 0x275f73));
    }
    if report.is_desecrated {
        stat_chips = stat_chips.child(badge_chip("DESECRATED", POE_MOD_DESEC, 0x0e281d, 0x276b4c));
    }
    if report.is_corrupted {
        let lock_lbl = if raw_text.lines().any(|l| l.trim() == "Sanctified") {
            "SANCTIFIED · LOCKED"
        } else {
            "CORRUPTED · LOCKED"
        };
        stat_chips = stat_chips.child(badge_chip(lock_lbl, 0xffb4b4, 0x361217, RED));
    }

    let is_stop = selected_move.move_id == "stop"
        || selected_move.badge.eq_ignore_ascii_case("STOP")
        || selected_move.badge.eq_ignore_ascii_case("VENDOR");
    let is_unveil_move = selected_move.move_id.contains("unveil");
    let target_slot_up = selected_move.target_slot.trim().to_ascii_uppercase();
    let target_mod_low = selected_move.target_mod.trim().to_ascii_lowercase();

    let empty_db = Poe2Db::empty();
    let db_ref = poe2db.unwrap_or(&empty_db);
    let parsed_opt = poe2_craft_solver::parse_poe2_item(raw_text, db_ref).ok();
    let is_normal = report.rarity.eq_ignore_ascii_case("normal");
    let p_cap = report.max_prefixes.clamp(1, 3) as usize;
    let s_cap = report.max_suffixes.clamp(1, 3) as usize;

    let mut mod_list = div().w_full().flex().flex_col().gap(px(5.0));
    if is_normal {
        mod_list = mod_list.child(
            div()
                .w_full()
                .px(px(14.0))
                .py(px(14.0))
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
                        .text_size(px(12.0))
                        .text_color(rgb(MUTED))
                        .child("Upgrade with Orb of Transmutation or Alchemy."),
                ),
        );
    } else if let Some(ref parsed) = parsed_opt {
        let prefixes: Vec<_> = parsed
            .mods
            .iter()
            .filter(|m| m.side == "prefix")
            .take(p_cap)
            .collect();
        let suffixes: Vec<_> = parsed
            .mods
            .iter()
            .filter(|m| m.side == "suffix")
            .take(s_cap)
            .collect();

        mod_list = mod_list.child(section_kicker("PREFIXES"));
        for idx in 0..p_cap {
            let tag = format!("P{}", idx + 1);
            mod_list = mod_list.child(render_parsed_mod_row(
                &tag,
                prefixes.get(idx).copied(),
                idx == prefixes.len(),
                true,
                is_stop,
                is_unveil_move,
                &target_slot_up,
                &target_mod_low,
            ));
        }
        mod_list = mod_list.child(div().h(px(6.0)));
        mod_list = mod_list.child(section_kicker("SUFFIXES"));
        for idx in 0..s_cap {
            let tag = format!("S{}", idx + 1);
            mod_list = mod_list.child(render_parsed_mod_row(
                &tag,
                suffixes.get(idx).copied(),
                idx == suffixes.len(),
                false,
                is_stop,
                is_unveil_move,
                &target_slot_up,
                &target_mod_low,
            ));
        }
    }

    let mut body = div()
        .w_full()
        .p(px(16.0))
        .flex()
        .flex_col()
        .gap(px(10.0))
        .child(stat_chips)
        .child(gold_hairline())
        .child(mod_list);

    // Always surface any data-driven `CLIFF:` warnings first (never crowded out by `.take(2)`),
    // followed by up to 2 other warnings.
    let cliff_warns: Vec<&String> = report
        .warnings
        .iter()
        .filter(|w| w.contains(" CLIFF:"))
        .collect();
    let other_warns: Vec<&String> = report
        .warnings
        .iter()
        .filter(|w| !w.contains(" CLIFF:"))
        .take(2)
        .collect();
    for warn in cliff_warns.into_iter().chain(other_warns) {
        let is_cliff = warn.contains(" CLIFF:");
        let is_danger =
            warn.contains("DO NOT") || warn.contains("TRAP") || warn.contains("Sanctified");
        let (bg, bdr, col) = if is_cliff {
            (rgba(0x6be4ff24), rgba(0x6be4ffaa), CYAN)
        } else if is_danger {
            (rgba(0xb92a2a22), rgba(0xd6454588), 0xffb4b4)
        } else {
            (rgba(0xc8aa6e18), rgba(0xc8aa6e66), GOLD_HI)
        };
        body = body.child(
            div()
                .w_full()
                .px(px(10.0))
                .py(px(6.0))
                .rounded(px(4.0))
                .bg(bg)
                .border_1()
                .border_color(bdr)
                .text_size(px(11.5))
                .text_color(rgb(col))
                .child(warn.clone()),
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

#[allow(clippy::too_many_arguments)]
fn render_parsed_mod_row(
    slot_tag: &str,
    m_opt: Option<&poe2_craft_solver::ParsedMod>,
    is_first_open: bool,
    is_prefix: bool,
    is_stop: bool,
    is_unveil_move: bool,
    target_slot_up: &str,
    target_mod_low: &str,
) -> Div {
    let is_fill_move = target_mod_low.contains("open") || target_slot_up.contains("OPEN");
    let slot_matches = target_slot_up
        .split('+')
        .any(|tok| tok.trim() == slot_tag);
    let rand_side = !is_stop
        && ((is_prefix && target_slot_up == "RAND_P")
            || (!is_prefix && target_slot_up == "RAND_S"));

    let (
        is_fill,
        is_unveil,
        is_strip,
        is_random_cand,
        tier_lbl,
        display_text,
        is_desec,
        is_frac,
        is_crafted,
    ) = if let Some(m) = m_opt {
        let is_target = !is_stop
            && !rand_side
            && (slot_matches
                || (!target_mod_low.is_empty()
                    && m.text.to_ascii_lowercase().contains(target_mod_low)));
        let unveil_hit = is_target && is_unveil_move;
        (
            false,
            unveil_hit,
            is_target && !unveil_hit,
            rand_side && !m.fractured,
            if m.tier > 0 {
                format!("T{}", m.tier)
            } else {
                "—".into()
            },
            m.text.clone(),
            m.desecrated,
            m.fractured,
            m.crafted,
        )
    } else {
        let is_fill = !is_stop
            && is_first_open
            && (slot_matches
                || (is_fill_move
                    && ((is_prefix && target_slot_up.starts_with('P'))
                        || (!is_prefix && target_slot_up.starts_with('S')))));
        (
            is_fill,
            false,
            false,
            false,
            "OPEN".to_string(),
            if is_prefix {
                "Open Prefix Slot".to_string()
            } else {
                "Open Suffix Slot".to_string()
            },
            false,
            false,
            false,
        )
    };

    let (row_bg, row_bdr) = if is_unveil {
        (rgba(0x45e69e24), rgb(0x45e69e))
    } else if is_fill {
        (rgba(0x2e98b926), rgb(CYAN))
    } else if is_strip {
        (rgba(0xb92a2a2e), rgb(RED))
    } else if is_random_cand {
        (rgba(0xc46b4b22), rgb(0xc46b4b))
    } else if m_opt.is_none() {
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
    } else if is_random_cand {
        0xf2c6b8
    } else if m_opt.is_none() {
        DIM
    } else if is_desec {
        POE_MOD_DESEC
    } else {
        POE_MOD
    };

    let tier_col = if m_opt.is_none() {
        DIM
    } else if tier_lbl == "T1" {
        GOLD_HI
    } else if tier_lbl == "T2" {
        GOLD
    } else {
        MUTED
    };

    let mut rhs = div().flex_shrink_0().flex().items_center().gap(px(5.0));
    if is_frac {
        rhs = rhs.child(badge_chip("FRAC", GOLD_HI, 0x261d0e, GOLD_BORDER));
    }
    if is_crafted {
        rhs = rhs.child(badge_chip("CRAFT", CYAN, 0x0d242e, 0x275f73));
    }
    if is_unveil {
        rhs = rhs.child(badge_chip("REVEAL", 0xb8ffd9, 0x0c2b1e, 0x45e69e));
    } else if is_fill {
        rhs = rhs.child(badge_chip("+ FILL", CYAN, 0x0d262e, CYAN));
    } else if is_strip {
        rhs = rhs.child(badge_chip("TARGET", RED, 0x361217, RED));
    } else if is_random_cand {
        rhs = rhs.child(badge_chip("POOL", 0xf2c6b8, 0x291713, 0xc46b4b));
    }

    div()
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
        )
        .child(rhs)
}

/// Right Column: Verdict Pedestal + Transparent Outcome Breakdown (`OutcomeDetail`) +
/// Alternatives Table (`#1..#6`).
fn render_hero_pedestal_right(
    app: &LedgerApp,
    report: &CraftAdvisorReport,
    selected_idx: usize,
    m: &AdvisorMove,
    cpd: f64,
    cx: &mut Context<LedgerApp>,
) -> Div {
    let mut col = div()
        .w(px(450.0))
        .flex_shrink_0()
        .p(px(16.0))
        .bg(linear_gradient(
            180.0,
            linear_color_stop(rgb(0x16120e), 0.0),
            linear_color_stop(rgb(0x0c0b0e), 1.0),
        ))
        .flex()
        .flex_col()
        .gap(px(11.0));

    let is_stop = m.move_id == "stop"
        || m.badge.eq_ignore_ascii_case("STOP")
        || m.badge.eq_ignore_ascii_case("VENDOR")
        || m.badge.eq_ignore_ascii_case("CHECK");
    let vendor_for_gold = report.pricing.source == V3PriceSource::Vendor
        || m.badge.eq_ignore_ascii_case("VENDOR");
    let sell_price_str = poe2_merchant::format_listable_price(report.pricing.fair_div, cpd);

    let (omen_names, curr_name) =
        poe2_core::icons::resolve_move_icon_stack(&m.action_label, &m.short_name, &m.move_id);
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

    // Verdict Title + Badge + Target Mod
    let mut title_block = div()
        .w_full()
        .flex()
        .flex_col()
        .items_center()
        .gap(px(5.0))
        .child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .justify_center()
                .gap(px(7.0))
                .child(
                    div()
                        .font_family("Georgia")
                        .text_size(px(15.5))
                        .font_weight(FontWeight::BOLD)
                        .text_color(rgb(if report.is_corrupted { RED } else { TEXT }))
                        .child(if vendor_for_gold {
                            "Vendor / Disenchant".to_string()
                        } else {
                            m.short_name.clone()
                        }),
                )
                .when(!m.badge.is_empty(), |d| {
                    let (fg, bg, bdr) = if is_stop {
                        (GOLD_HI, 0x261d0e, GOLD_BORDER)
                    } else if m.net_div >= 0.0 {
                        (GREEN, 0x0d2219, 0x1f5940)
                    } else {
                        (RED, 0x2b1215, 0x7c2d2e)
                    };
                    d.child(badge_chip(&m.badge, fg, bg, bdr))
                }),
        );

    if !is_stop && !m.target_mod.trim().is_empty() {
        let tgt = if !m.target_slot.is_empty() {
            format!("Target {}: {}", m.target_slot, m.target_mod)
        } else {
            format!("Target: {}", m.target_mod)
        };
        title_block = title_block.child(
            div()
                .text_size(px(11.5))
                .text_color(rgb(CYAN))
                .child(tgt),
        );
    }

    // Hero Answer Box
    if is_stop {
        let copy_sell = sell_price_str.clone();
        title_block = title_block
            .child(
                div()
                    .id("cl-copy-sell-hero")
                    .mt(px(3.0))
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
                            .text_size(px(22.0))
                            .font_weight(FontWeight::BOLD)
                            .text_color(rgb(GOLD_HI))
                            .child(format!("Sell now · {sell_price_str}")),
                    )
                    .child(div().text_size(px(12.0)).text_color(rgb(MUTED)).child("📋")),
            )
            .child(
                div()
                    .text_size(px(12.0))
                    .text_color(rgb(MUTED))
                    .child(format!(
                        "Fast sale {} · click price to copy",
                        fmt_craft_value(report.pricing.fast_div, cpd)
                    )),
            );
    } else {
        let net_str = fmt_craft_delta(m.net_div, cpd);
        let ev_str = fmt_craft_value(m.ev_div, cpd);
        let cost_str = fmt_craft_value(m.cost_div, cpd);
        let profit_col = if m.net_div >= 0.0 { GREEN } else { RED };
        let copy_sell = sell_price_str.clone();

        title_block = title_block
            .child(
                div()
                    .mt(px(3.0))
                    .px(px(14.0))
                    .py(px(7.0))
                    .rounded(px(6.0))
                    .bg(rgb(if m.net_div >= 0.0 { 0x0c1e16 } else { 0x241214 }))
                    .border_1()
                    .border_color(rgb(if m.net_div >= 0.0 { 0x246b50 } else { 0x7c2d2e }))
                    .flex()
                    .items_baseline()
                    .gap(px(8.0))
                    .child(
                        div()
                            .font_family("Consolas")
                            .text_size(px(23.0))
                            .font_weight(FontWeight::BOLD)
                            .text_color(rgb(profit_col))
                            .child(net_str),
                    )
                    .child(
                        div()
                            .text_size(px(12.5))
                            .text_color(rgb(TEXT_SOFT))
                            .child(format!("net · EV {ev_str}")),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .text_size(px(12.0))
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
                                cx.write_to_clipboard(ClipboardItem::new_string(copy_sell.clone()));
                                this.show_toast(
                                    format!("Copied \"{copy_sell}\" to clipboard"),
                                    GREEN,
                                );
                                cx.notify();
                            }))
                            .child(format!("Sell now {sell_price_str} 📋")),
                    )
                    .child(div().text_color(rgb(DIM)).child("·"))
                    .child(div().text_color(rgb(TEXT_SOFT)).child(format!("Cost {cost_str}")))
                    .child(div().text_color(rgb(DIM)).child("·"))
                    .child(
                        div()
                            .text_color(rgb(if m.hit_prob < 0.35 { AMBER } else { GREEN }))
                            .child(format!("{:.0}% hit", (m.hit_prob * 100.0).clamp(0.0, 100.0))),
                    ),
            );
    }

    // Transparent Math Summary line
    if !m.transparent_summary.trim().is_empty() {
        title_block = title_block.child(
            div()
                .w_full()
                .px(px(10.0))
                .py(px(6.0))
                .rounded(px(4.0))
                .bg(rgb(RECESS_BG))
                .border_1()
                .border_color(rgb(0x2e261b))
                .font_family("Consolas")
                .text_size(px(11.5))
                .text_color(rgb(GOLD_HI))
                .child(m.transparent_summary.clone()),
        );
    }
    col = col.child(title_block);

    // Concrete Outcome Breakdown Rows (`OutcomeDetail`)
    if !m.outcomes.is_empty() {
        let mut out_box = div()
            .w_full()
            .p(px(9.0))
            .rounded(px(5.0))
            .bg(rgb(0x0f0d12))
            .border_1()
            .border_color(rgb(0x2c241b))
            .flex()
            .flex_col()
            .gap(px(5.0))
            .child(section_kicker("OUTCOME BREAKDOWN"));

        for o in m.outcomes.iter().take(6) {
            let prob_s = format!("{:>3.0}%", (o.prob * 100.0).clamp(0.0, 100.0));
            let val_s = fmt_craft_value(o.value_div, cpd);
            let (tag_txt, tag_fg, tag_bg, tag_bdr) = if o.is_hit {
                ("HIT", GREEN, 0x0d2219, 0x1f5940)
            } else {
                ("MISS", AMBER, 0x241b0c, 0x664e22)
            };
            out_box = out_box.child(
                div()
                    .w_full()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(6.0))
                    .text_size(px(11.5))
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
                                    .w(px(34.0))
                                    .font_family("Consolas")
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(rgb(GOLD))
                                    .child(prob_s),
                            )
                            .child(badge_chip(tag_txt, tag_fg, tag_bg, tag_bdr))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .text_color(rgb(TEXT_SOFT))
                                    .child(o.label.clone()),
                            ),
                    )
                    .child(value_with_orb(
                        app,
                        &val_s,
                        if o.is_hit { GREEN } else { AMBER },
                        11.5,
                        13.0,
                    )),
            );
        }
        col = col.child(out_box);
    }

    // Plan steps (concise)
    if !is_stop && !m.plan_steps.is_empty() {
        let mut steps_el = div()
            .w_full()
            .flex()
            .flex_col()
            .gap(px(3.0))
            .child(section_kicker("PLAN STEPS"));
        for (i, step) in m.plan_steps.iter().take(4).enumerate() {
            steps_el = steps_el.child(
                div()
                    .text_size(px(11.5))
                    .text_color(rgb(TEXT_SOFT))
                    .child(format!("{}. {step}", i + 1)),
            );
        }
        col = col.child(steps_el);
    }

    // Alternatives Table (#1..#6)
    if report.alternatives.len() > 1 {
        col = col.child(gold_hairline());
        col = col.child(section_kicker("ALTERNATIVES (#1–#6)"));
        let mut list = div().w_full().flex().flex_col().gap(px(5.0));
        for (idx, mv) in report.alternatives.iter().take(6).enumerate() {
            let active = idx == selected_idx;
            let alt_stop = mv.move_id == "stop"
                || mv.badge.eq_ignore_ascii_case("STOP")
                || mv.badge.eq_ignore_ascii_case("VENDOR");
            let (omen_ns, curr_n) = poe2_core::icons::resolve_move_icon_stack(
                &mv.action_label,
                &mv.short_name,
                &mv.move_id,
            );
            let val_str = if alt_stop {
                poe2_merchant::format_listable_price(mv.ev_div, cpd)
            } else {
                fmt_craft_delta(mv.net_div, cpd)
            };
            let val_col = if alt_stop {
                GOLD_HI
            } else if mv.net_div >= 0.0 {
                GREEN
            } else {
                RED
            };
            let cost_str = if mv.cost_div > 0.0 {
                fmt_craft_value(mv.cost_div, cpd)
            } else {
                "0c".to_string()
            };

            let mut icons = div().flex_shrink_0().flex().items_center().gap(px(3.0));
            for on in omen_ns.iter().take(1) {
                icons = icons.child(mini_socket(app, on, true));
            }
            icons = icons.child(mini_socket(
                app,
                curr_n.as_deref().unwrap_or("Divine Orb"),
                false,
            ));

            list = list.child(
                div()
                    .id(("cl-rank-mv", idx))
                    .w_full()
                    .px(px(9.0))
                    .py(px(6.0))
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
                            .gap(px(6.0))
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .font_family("Consolas")
                                    .text_size(px(11.0))
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(rgb(if active { GOLD_HI } else { DIM }))
                                    .child(format!("#{}", idx + 1)),
                            )
                            .child(icons)
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .text_size(px(12.0))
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
                            .flex()
                            .items_center()
                            .gap(px(8.0))
                            .when(!alt_stop, |d| {
                                d.child(
                                    div()
                                        .font_family("Consolas")
                                        .text_size(px(10.5))
                                        .text_color(rgb(MUTED))
                                        .child(format!("-{cost_str}")),
                                )
                            })
                            .child(value_with_orb(app, &val_str, val_col, 12.0, 13.0)),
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
    let box_sz = if compact { 48.0 } else { 58.0 };
    let icon_sz = if compact { 36.0 } else { 44.0 };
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
        .size(px(24.0))
        .rounded(px(4.0))
        .bg(rgb(bg))
        .border_1()
        .border_color(rgb(bdr))
        .flex()
        .items_center()
        .justify_center()
        .child(app.icon_raw(item_name, 18.0))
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
    live_comps: Option<&LiveCompsResult>,
    cpd: f64,
    cx: &mut Context<LedgerApp>,
) -> Div {
    let mut card = div()
        .w_full()
        .px(px(12.0))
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
                        .child("Refreshing live Trade2 listings…"),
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

    if let Some(res) = live_comps {
        card = card.child(render_live_comps_body(app, res, cpd, cx));
    } else {
        card = card.child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .child(
                    div()
                        .text_size(px(12.0))
                        .text_color(rgb(MUTED))
                        .child("No live Trade2 listings fetched yet for this item (priced via ML Prior)."),
                )
                .child(
                    poe_btn("cl-comps-fetch-now")
                        .on_click(cx.listener(|this, _, _, cx| {
                            let _ = this
                                .cmd_tx
                                .send(WebCmd::FetchCraftLiveComps { no_cache: true });
                            this.show_toast("Checking live Trade2 listings…", GOLD);
                            cx.notify();
                        }))
                        .child("Fetch Live Comps"),
                ),
        );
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
    let q25_str = res
        .q25_div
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
                .child(section_kicker("LIVE TRADE2 COMPS"))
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
                        .child(div().text_size(px(11.5)).text_color(rgb(MUTED)).child("Floor"))
                        .child(value_with_orb(app, &floor_str, GOLD_HI, 12.0, 13.0)),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(4.0))
                        .child(div().text_size(px(11.5)).text_color(rgb(MUTED)).child("q25"))
                        .child(value_with_orb(app, &q25_str, CYAN, 12.0, 13.0)),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(4.0))
                        .child(div().text_size(px(11.5)).text_color(rgb(MUTED)).child("Med"))
                        .child(value_with_orb(app, &med_str, GREEN, 12.0, 13.0)),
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
    for listing in res.listings.iter().take(8) {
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

/// 10-Slot Declarative Craft Recipes live profit/ROI scanner table with clickable Buy/Sell links.
fn render_recipes_panel(
    app: &LedgerApp,
    craft_snap: &CraftLabSnapshot,
    cpd: f64,
    cx: &mut Context<LedgerApp>,
) -> Div {
    let mut panel = div()
        .w_full()
        .rounded(px(6.0))
        .bg(linear_gradient(
            180.0,
            linear_color_stop(rgb(STONE_TOP), 0.0),
            linear_color_stop(rgb(STONE_BOT), 1.0),
        ))
        .border_1()
        .border_color(rgb(BORDER))
        .p(px(12.0))
        .flex()
        .flex_col()
        .gap(px(8.0));

    let count_lbl = craft_snap
        .recipes_sheet
        .as_ref()
        .map(|s| format!("{} live recipes · updated {}", s.results.len(), s.updated_utc))
        .unwrap_or_else(|| "10 PoE2 1.0 slots · live Trade2 buy/sell floors + poe.ninja orb costs".to_string());

    let header = div()
        .w_full()
        .flex()
        .flex_wrap()
        .items_center()
        .justify_between()
        .gap(px(8.0))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(8.0))
                .child(section_kicker("10-SLOT LIVE CRAFT RECIPES"))
                .child(div().text_size(px(11.5)).text_color(rgb(MUTED)).child(count_lbl)),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(6.0))
                .child(
                    poe_btn("cl-recipes-scan-cached")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.trigger_scan_craft_recipes(false, cx);
                        }))
                        .child(if craft_snap.recipes_loading {
                            "Scanning…"
                        } else {
                            "Scan 10-Slot Recipes"
                        }),
                )
                .child(
                    poe_btn("cl-recipes-scan-fresh")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.trigger_scan_craft_recipes(true, cx);
                        }))
                        .child("Force Live"),
                ),
        );
    panel = panel.child(header);

    if craft_snap.recipes_loading {
        panel = panel.child(
            div()
                .flex()
                .items_center()
                .gap(px(8.0))
                .child(glow_dot(AMBER))
                .child(
                    div()
                        .text_size(px(12.0))
                        .text_color(rgb(GOLD_HI))
                        .child("Scanning live Trade2 buy & sell floors across all 10 PoE2 1.0 crafting slots…"),
                ),
        );
    }

    if let Some(ref err) = craft_snap.recipes_error {
        panel = panel.child(
            div()
                .px(px(10.0))
                .py(px(6.0))
                .rounded(px(4.0))
                .bg(rgba(0xf0b94a1a))
                .border_1()
                .border_color(rgba(0xf0b94a55))
                .text_size(px(11.5))
                .text_color(rgb(AMBER))
                .child(err.clone()),
        );
    }

    if let Some(ref sheet) = craft_snap.recipes_sheet {
        panel = panel.child(render_recipes_table(app, sheet, cpd, cx));
    }

    panel
}

fn render_recipes_table(
    app: &LedgerApp,
    sheet: &RecipeEvalSheet,
    cpd: f64,
    cx: &mut Context<LedgerApp>,
) -> Div {
    let mut list = div().w_full().flex().flex_col().gap(px(5.0));
    for (idx, r) in sheet.results.iter().enumerate() {
        list = list.child(render_recipe_row(app, idx, r, cpd, cx));
    }
    list
}

fn render_recipe_row(
    app: &LedgerApp,
    idx: usize,
    r: &RecipeLiveEval,
    cpd: f64,
    cx: &mut Context<LedgerApp>,
) -> Div {
    let profitable = r.expected_profit_div > 0.0;
    let profit_col = if profitable { GREEN } else { RED };
    let profit_str = fmt_craft_delta(r.expected_profit_div, cpd);
    let roi_str = format!("{:+.0}% ROI", r.roi_pct);
    let buy_str = fmt_craft_value(r.buy_div, cpd);
    let mats_str = fmt_craft_value(r.mat_cost_div, cpd);
    let sell_str = fmt_craft_value(r.sell_div, cpd);
    let buy_url = r.buy_url.clone();
    let sell_url = r.sell_url.clone();

    div()
        .w_full()
        .px(px(10.0))
        .py(px(7.0))
        .rounded(px(5.0))
        .bg(rgb(RECESS_BG))
        .border_1()
        .border_color(rgb(if profitable { 0x1f5940 } else { BORDER }))
        .flex()
        .flex_wrap()
        .items_center()
        .justify_between()
        .gap(px(8.0))
        .child(
            div()
                .flex_1()
                .min_w(px(240.0))
                .flex()
                .flex_col()
                .gap(px(2.0))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(7.0))
                        .child(badge_chip(&r.slot, GOLD_HI, 0x1f1910, GOLD_BORDER))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .text_size(px(12.5))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(rgb(TEXT))
                                .child(r.title.clone()),
                        ),
                )
                .child(
                    div()
                        .text_size(px(11.0))
                        .text_color(rgb(MUTED))
                        .child(format!(
                            "Buy {buy_str} ({} stock) + Mats {mats_str} → Sell {sell_str} ({} stock) · {:.0}% hit",
                            r.buy_stock,
                            r.sell_stock,
                            (r.hit_prob * 100.0).clamp(0.0, 100.0),
                        )),
                ),
        )
        .child(
            div()
                .flex_shrink_0()
                .flex()
                .items_center()
                .gap(px(8.0))
                .child(value_with_orb(app, &profit_str, profit_col, 13.0, 14.0))
                .child(badge_chip(
                    &roi_str,
                    profit_col,
                    if profitable { 0x0d2219 } else { 0x261214 },
                    if profitable { 0x1f5940 } else { 0x7c2d2e },
                ))
                .when(!buy_url.is_empty(), |d| {
                    let u = buy_url.clone();
                    d.child(
                        poe_btn(("cl-rec-buy", idx))
                            .px(px(8.0))
                            .py(px(3.5))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                let _ = crate::build_worker::open_url_in_browser(&u);
                                this.show_toast("Opened Buy Base Trade2 search", GOLD);
                                cx.notify();
                            }))
                            .child("Buy ↗"),
                    )
                })
                .when(!sell_url.is_empty(), |d| {
                    let u = sell_url.clone();
                    d.child(
                        poe_btn(("cl-rec-sell", idx))
                            .px(px(8.0))
                            .py(px(3.5))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                let _ = crate::build_worker::open_url_in_browser(&u);
                                this.show_toast("Opened Output Trade2 search", GREEN);
                                cx.notify();
                            }))
                            .child("Sell ↗"),
                    )
                }),
        )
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
        .py(px(36.0))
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
                .child("Instant V3 Live Trade2 + ML valuation, transparent outcome math, and best next orb."),
        )
        .child(
            poe_primary_btn(
                "cl-empty-solve",
                if craft_snap.solving {
                    "Evaluating…"
                } else {
                    "Paste Item"
                },
            )
            .on_click(cx.listener(|this, _, _, cx| {
                let _ = this.cmd_tx.send(WebCmd::SolveCraftClipboard);
                this.show_toast("Reading clipboard & evaluating…", GOLD);
                cx.notify();
            })),
        );

    if !go_ideas.is_empty() {
        let mut ideas_row = div()
            .w_full()
            .max_w(px(860.0))
            .mt(px(12.0))
            .pt(px(12.0))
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
                            .child(format!("{modal_title} — V3 3-Choice Ranking")),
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
                        "Echoes Reroll Target: {}",
                        fmt_craft_value(unveil.reroll_ev_div, cpd)
                    )),
            );
        }
        panel = panel.child(banner);
    }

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
        let mod_disp = c.mod_text.replace('\n', " / ");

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
                .child(
                    div()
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
                        )
                        .child(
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
                        ),
                )
                .child(
                    div()
                        .flex_shrink_0()
                        .flex()
                        .items_center()
                        .gap(px(8.0))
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
                        ),
                ),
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
    use poe2_merchant::v3_pricer::V3PriceVerdict;

    #[test]
    fn craft_lab_ui_defaults_to_details_collapsed() {
        let ui = CraftLabUiState::default();
        assert!(!ui.details_expanded);
        assert!(!ui.show_all_history);
        assert_eq!(ui.selected_move_idx, 0);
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
    fn v3_source_badge_and_brief_format_cleanly() {
        let mv1 = AdvisorMove {
            move_id: "breach".into(),
            short_name: "Essence of the Breach".into(),
            action_label: "Essence of the Breach".into(),
            badge: "CRAFT".into(),
            cost_div: 1.5,
            ev_div: 15.5,
            net_div: 4.5,
            hit_prob: 0.67,
            transparent_summary: "67% keep Spirit (17.2d) / 33% miss (1.9d) -> Net +4.5d".into(),
            ..Default::default()
        };
        let rep = CraftAdvisorReport {
            item_name: "Spirit Knot".into(),
            base_type: "Solar Amulet".into(),
            slot_key: "Amulet".into(),
            rarity: "Rare".into(),
            ilvl: 82,
            pricing: V3PriceVerdict {
                fair_div: 11.0,
                fast_div: 9.5,
                live_comps: Some(LiveCompsResult {
                    comp_count: 9,
                    floor_div: Some(9.0),
                    q25_div: Some(10.0),
                    median_div: Some(11.2),
                    reliability: PriceReliability::High,
                    ..Default::default()
                }),
                source: V3PriceSource::LiveCompsAndMl,
                reliability: PriceReliability::High,
                ..Default::default()
            },
            verdict: mv1.clone(),
            alternatives: vec![mv1],
            ..Default::default()
        };

        let badge = v3_price_source_badge(&rep);
        assert_eq!(badge.label, "Amulet · Live Trade2 (9 comps · High)");
        assert_eq!(badge.dot_color, GREEN);

        let brief = format_craft_brief_v3(&rep, 25.0);
        let lines: Vec<&str> = brief.lines().collect();
        assert_eq!(lines.len(), 3);
        assert!(lines[0].contains("Spirit Knot (Solar Amulet)"));
        assert!(lines[1].contains("#1 Essence of the Breach"));
        assert!(lines[2].contains("67% keep Spirit"));
    }

    #[test]
    fn min_profit_presets_round_trip() {
        let labels: Vec<&str> = MinProfitPreset::ALL.iter().map(|p| p.label()).collect();
        assert_eq!(labels, vec!["Off", "1d", "1.5d", "2d", "3d", "5d"]);
        for preset in MinProfitPreset::ALL {
            assert_eq!(MinProfitPreset::from_div(preset.to_div()), preset);
        }
        assert_eq!(MinProfitPreset::from_div(f64::NAN), MinProfitPreset::Off);
    }
}
