//! Self-contained native GPUI (`gpui 0.2.2`) Craft Lab tab for `PoE2 Crafting Bench`.
//!
//! Renders the live Expectimax + Infinite-Horizon MDP crafting advisor backed by
//! `poe2-craft-solver` and `crate::craft_lab_worker`:
//! - Top action strip (`Read Clipboard & Solve`, `Depth 2 / 3` toggle, GBDT model status pill, Sell As-Is value)
//! - Hero Action Card (`#1` move, glowing target pill, big EV/net/cost, `① → ② → ③` step pipeline)
//! - Interactive 2-Column Mod Board (`Prefixes` | `Suffixes`) with dynamic `✕ CLICK` / `+ FILL` highlights
//! - Clickable Ranked Options (`#1–#6`) with expandable top outcome branches
//! - Leave-One-Out Price Attribution chips & Exact MDP `p10 — p50 — p90` visual risk bar
//! - Clickable Recent `Ctrl+C` History (`<= 25` items)

#![cfg(windows)]

use crate::craft_lab_worker::{CraftHistoryEntry, CraftLabSnapshot};
use crate::gpui_app::LedgerApp;
use crate::web::WebCmd;
use gpui::{
    BoxShadow, Context, Div, ElementId, FontWeight, SharedString, Stateful, div, linear_color_stop,
    linear_gradient, point, prelude::*, px, relative, rgb, rgba,
};
use poe2_craft_solver::{
    CompConfidence, MdpSummary, PriceAttr, RankedMove, SolveReport, VisualModSlot,
};
use poe2_merchant::LiveCompsResult;

// PoE2 Dark-Gold Palette (matching gpui_app.rs)
const CARD_TOP: u32 = 0x151310;
const CARD_BOT: u32 = 0x110f0c;
const RECESS_BG: u32 = 0x0d0b09;
const BORDER: u32 = 0x32291e;
const HERO_BDR: u32 = 0x6b5638;
const GOLD: u32 = 0xc8aa6e;
const GOLD_HI: u32 = 0xf0d79e;
const GOLD_DARK: u32 = 0x2b2318;
const TEXT: u32 = 0xece6da;
const TEXT_SOFT: u32 = 0xcfc6b6;
const MUTED: u32 = 0x93897a;
const DIM: u32 = 0x6c6356;
const GREEN: u32 = 0x4df273;
const RED: u32 = 0xe86868;
const RED_BRIGHT: u32 = 0xff5a5a;
const TEAL: u32 = 0x38d9c0;
const AMBER: u32 = 0xf0b94a;
const BLUE: u32 = 0x7ab8e8;
const PURPLE: u32 = 0xc490ff;

#[derive(Debug, Clone)]
pub struct CraftLabUiState {
    pub depth: u8,
    pub selected_move_idx: usize,
    pub last_seen_seq: u64,
}

impl Default for CraftLabUiState {
    fn default() -> Self {
        Self {
            depth: 3,
            selected_move_idx: 0,
            last_seen_seq: 0,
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

pub(crate) fn render_craft_lab_tab(app: &mut LedgerApp, cx: &mut Context<LedgerApp>) -> Div {
    let craft_snap = app.snap.craft_lab.clone().unwrap_or_default();
    if craft_snap.seq != app.craft_lab_ui.last_seen_seq {
        app.craft_lab_ui.last_seen_seq = craft_snap.seq;
        app.craft_lab_ui.selected_move_idx = 0;
    }

    let cpd = if craft_snap.chaos_per_div > 0.0 {
        craft_snap.chaos_per_div
    } else if app.snap.chaos_per_div > 0.0 {
        app.snap.chaos_per_div
    } else {
        22.5
    };
    let depth = app.craft_lab_ui.depth;
    let selected_idx = app.craft_lab_ui.selected_move_idx;

    let mut root = div().flex().flex_col().gap(px(14.0));

    // 1. Top Action Strip
    root = root.child(render_action_strip(&craft_snap, depth, cpd, cx));

    // Error banner if manual clipboard solve failed
    if let Some(ref err) = craft_snap.last_error {
        root = root.child(
            div()
                .px(px(14.0))
                .py(px(10.0))
                .rounded(px(5.0))
                .bg(rgba(0xe868681a))
                .border_1()
                .border_color(rgba(0xe8686866))
                .flex()
                .items_center()
                .gap(px(8.0))
                .child(glow_dot(RED))
                .child(
                    div()
                        .text_size(px(12.5))
                        .text_color(rgb(TEXT))
                        .child(err.clone()),
                ),
        );
    }

    // 2. Main Solver Content OR Clean Empty State
    if let Some(ref report) = craft_snap.report {
        let clamped_idx = if report.ranked_lines.is_empty() {
            0
        } else {
            selected_idx.min(report.ranked_lines.len().saturating_sub(1))
        };
        let selected_move = report.ranked_lines.get(clamped_idx);

        // Item Metadata + Comp Confidence Badge + 1-Click Live Trade2 Comps + Warnings Strip
        root = root.child(render_item_header(report, &craft_snap, cpd, cx));

        // Inline Live Trade2 Comps Strip (when loading, errored, or populated)
        if craft_snap.live_comps_loading
            || craft_snap.live_comps_error.is_some()
            || craft_snap.live_comps.is_some()
        {
            root = root.child(render_live_comps_strip(&craft_snap, cpd, cx));
        }

        // Hero Action Card (#1 Optimal Move)
        if let Some(top_move) = report.ranked_lines.first() {
            root = root.child(render_hero_action_card(
                report,
                top_move,
                clamped_idx,
                selected_move,
                cpd,
                cx,
            ));
        }

        // Interactive 2-Column Mod Board (Prefixes | Suffixes)
        root = root.child(render_mod_board(report, selected_move));

        // Ranked Options (#1-#6) with expandable branch outcomes
        root = root.child(render_ranked_options(report, clamped_idx, cpd, cx));

        // Leave-One-Out Attribution Chips + Exact MDP Risk Bar
        if !report.eval_attribution.is_empty() || report.mdp.is_some() {
            let mut analytics = div().flex().flex_col().gap(px(14.0));
            if !report.eval_attribution.is_empty() {
                analytics = analytics.child(render_attribution_card(&report.eval_attribution, cpd));
            }
            if let Some(ref mdp) = report.mdp {
                analytics = analytics.child(render_mdp_risk_card(mdp, cpd));
            }
            root = root.child(analytics);
        }
    } else {
        root = root.child(render_empty_state(&craft_snap, depth, cx));
    }

    // 3. Recent Ctrl+C History (<= 25 clickable rows)
    if !craft_snap.history.is_empty() {
        root = root.child(render_history_card(&craft_snap.history, cpd, cx));
    }

    root
}

fn render_action_strip(
    craft_snap: &CraftLabSnapshot,
    depth: u8,
    cpd: f64,
    cx: &mut Context<LedgerApp>,
) -> Div {
    let model_pill = if craft_snap.gbdt_loaded {
        let db_tag = if craft_snap.poe2db_loaded {
            " · poe2db OK"
        } else {
            " · no poe2db"
        };
        status_pill(
            &format!("{} slots GBDT loaded{db_tag}", craft_snap.gbdt_slots),
            Some(GREEN),
            TEXT_SOFT,
            0x141b14,
            0x2a4a2e,
        )
    } else {
        status_pill(
            "Piecewise fallback (no eval_trees_1_0.bin)",
            Some(AMBER),
            AMBER,
            0x1d1810,
            0x544222,
        )
    };

    let sell_val_pill = craft_snap.report.as_ref().map(|r| {
        let val_str = poe2_merchant::format_listable_price(r.current_value_d, cpd);
        let floor_str = fmt_craft_value(r.current_floor_q30_d, cpd);
        status_pill(
            &format!("Sell As-Is: {val_str} (q30 {floor_str})"),
            Some(if r.vendor_for_gold { AMBER } else { GOLD }),
            GOLD_HI,
            0x201a11,
            0x5c4a2e,
        )
    });

    let last_raw = craft_snap.last_raw_text.clone();
    let last_raw_d3 = last_raw.clone();

    poe_card()
        .py(px(12.0))
        .px(px(16.0))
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
                .gap(px(10.0))
                .child(
                    poe_primary_btn("craft-read-clip", "Read Clipboard & Solve").on_click(
                        cx.listener(|this, _, _, cx| {
                            let d = this.craft_lab_ui.depth;
                            let _ = this.cmd_tx.send(WebCmd::SolveCraftClipboard { depth: d });
                            this.show_toast("Reading clipboard & solving…", GOLD);
                            cx.notify();
                        }),
                    ),
                )
                .child(
                    poe_seg()
                        .child(
                            seg_btn("craft-depth-2", "Depth 2", depth == 2).on_click(
                                cx.listener(move |this, _, _, cx| {
                                    this.craft_lab_ui.depth = 2;
                                    if let Some(ref txt) = last_raw {
                                        let _ = this.cmd_tx.send(WebCmd::SolveCraftText {
                                            text: txt.clone(),
                                            depth: 2,
                                        });
                                    }
                                    cx.notify();
                                }),
                            ),
                        )
                        .child(
                            seg_btn("craft-depth-3", "Depth 3", depth == 3).on_click(
                                cx.listener(move |this, _, _, cx| {
                                    this.craft_lab_ui.depth = 3;
                                    if let Some(ref txt) = last_raw_d3 {
                                        let _ = this.cmd_tx.send(WebCmd::SolveCraftText {
                                            text: txt.clone(),
                                            depth: 3,
                                        });
                                    }
                                    cx.notify();
                                }),
                            ),
                        ),
                )
                .when(craft_snap.solving, |d| {
                    d.child(status_pill(
                        "Solving Expectimax + MDP…",
                        Some(TEAL),
                        TEAL,
                        0x101c1a,
                        0x245950,
                    ))
                }),
        )
        .child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap(px(8.0))
                .child(model_pill)
                .when_some(sell_val_pill, |d, pill| d.child(pill)),
        )
}

fn render_empty_state(
    craft_snap: &CraftLabSnapshot,
    depth: u8,
    cx: &mut Context<LedgerApp>,
) -> Div {
    let mut card = poe_card()
        .py(px(34.0))
        .px(px(28.0))
        .flex()
        .flex_col()
        .items_center()
        .gap(px(12.0))
        .child(
            div()
                .font_family("Georgia")
                .text_size(px(19.0))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(rgb(GOLD_HI))
                .child("PoE2 1.0 Expectimax & MDP Craft Solver Ready"),
        )
        .child(
            div()
                .max_w(px(640.0))
                .text_size(px(12.5))
                .text_color(rgb(MUTED))
                .child("Hover any item in Path of Exile 2 and press Ctrl+C (or Ctrl+Alt+C for exact tiers) — Craft Lab automatically evaluates every legal PoE2 1.0 crafting path, highlights the exact mod to click, and computes infinite-horizon p10 / p50 / p90 risk rollouts."),
        )
        .child(
            poe_primary_btn("craft-empty-solve", "Read Clipboard & Solve Now").on_click(
                cx.listener(move |this, _, _, cx| {
                    let _ = this.cmd_tx.send(WebCmd::SolveCraftClipboard { depth });
                    this.show_toast("Reading clipboard & solving…", GOLD);
                    cx.notify();
                }),
            ),
        );

    if !craft_snap.gbdt_loaded || !craft_snap.poe2db_loaded {
        card = card.child(
            div()
                .mt(px(6.0))
                .px(px(14.0))
                .py(px(8.0))
                .rounded(px(5.0))
                .bg(rgb(RECESS_BG))
                .border_1()
                .border_color(rgb(BORDER))
                .text_size(px(11.5))
                .text_color(rgb(DIM))
                .child("Tip: Place eval_trees_1_0.bin and poe2db_1_0.json inside your active league state folder for full 20-slot Quantile GBDT pricing and exact mod-pool weights (hot-reloaded automatically)."),
        );
    }

    card
}

fn render_item_header(
    report: &SolveReport,
    craft_snap: &CraftLabSnapshot,
    cpd: f64,
    cx: &mut Context<LedgerApp>,
) -> Div {
    let (comp_label, comp_dot, comp_fg, comp_bg, comp_bdr) = match report.comp_confidence {
        CompConfidence::High => (
            match report.knn_median_div {
                Some(med) => format!(
                    "HIGH COMP DATA ({} local · kNN {})",
                    report.local_k_comps,
                    fmt_craft_value(med, cpd)
                ),
                None => format!("HIGH COMP DATA ({} local)", report.local_k_comps),
            },
            GREEN,
            GREEN,
            0x131d15,
            0x2d5c37,
        ),
        CompConfidence::Medium => (
            match report.knn_median_div {
                Some(med) => format!(
                    "MED COMP DATA ({} local · kNN {})",
                    report.local_k_comps,
                    fmt_craft_value(med, cpd)
                ),
                None => format!("MED COMP DATA ({} local)", report.local_k_comps),
            },
            AMBER,
            AMBER,
            0x1e1810,
            0x5c4620,
        ),
        CompConfidence::Low => (
            match report.knn_median_div {
                Some(med) => format!(
                    "LOW COMP DATA ({} local · kNN {})",
                    report.local_k_comps,
                    fmt_craft_value(med, cpd)
                ),
                None => format!("LOW COMP DATA ({} local)", report.local_k_comps),
            },
            RED,
            RED_BRIGHT,
            0x241212,
            0x6e2626,
        ),
    };

    let live_btn_label = if craft_snap.live_comps_loading {
        "Fetching Trade2 Comps…"
    } else if craft_snap.live_comps.is_some() {
        "Refresh Trade2 Comps"
    } else {
        "Live Trade2 Comps"
    };
    let live_btn = poe_btn("craft-live-comps-btn")
        .bg(rgb(if report.comp_confidence == CompConfidence::Low {
            0x2a1b14
        } else {
            0x1a1712
        }))
        .border_color(rgb(if report.comp_confidence == CompConfidence::Low {
            AMBER
        } else {
            HERO_BDR
        }))
        .text_color(rgb(GOLD_HI))
        .on_click(cx.listener(|this, _, _, _| {
            let _ = this.cmd_tx.send(WebCmd::FetchCraftLiveComps { no_cache: false });
        }))
        .child(live_btn_label);

    let mut stats_row = div()
        .flex()
        .flex_wrap()
        .items_center()
        .gap(px(8.0))
        .child(status_pill(&report.slot_key, None, GOLD_HI, 0x201a11, 0x5c4a2e))
        .child(status_pill(&report.slots, None, TEXT_SOFT, 0x171410, 0x2e251a))
        .child(status_pill(
            &comp_label,
            Some(comp_dot),
            comp_fg,
            comp_bg,
            comp_bdr,
        ))
        .child(live_btn)
        .child(status_pill(
            &format!(
                "Depth {} · {} states · {:.1}ms",
                report.depth, report.states_evaluated, report.elapsed_ms
            ),
            None,
            MUTED,
            0x171410,
            0x2e251a,
        ));

    if report.projected_es_greater > 0 {
        stats_row = stats_row.child(status_pill(
            &format!(
                "Proj ES: {} (Greater) / {} (Perfect)",
                report.projected_es_greater, report.projected_es_perfect
            ),
            None,
            BLUE,
            0x121820,
            0x283e54,
        ));
    }
    if report.total_dps > 1.0 {
        stats_row = stats_row.child(status_pill(
            &format!(
                "DPS: {:.0} (p{:.0} / e{:.0})",
                report.total_dps, report.phys_dps, report.ele_dps
            ),
            None,
            AMBER,
            0x1c1710,
            0x4d3c1e,
        ));
    }
    if report.corrupted {
        stats_row = stats_row.child(status_pill(
            "CORRUPTED",
            Some(RED),
            RED_BRIGHT,
            0x241212,
            0x6e2626,
        ));
    }

    let mut card = poe_card()
        .py(px(12.0))
        .px(px(16.0))
        .flex()
        .flex_col()
        .gap(px(8.0))
        .child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .justify_between()
                .gap(px(10.0))
                .child(
                    div()
                        .font_family("Georgia")
                        .text_size(px(16.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgb(GOLD_HI))
                        .child(report.item.clone()),
                )
                .child(
                    div()
                        .text_size(px(12.0))
                        .text_color(rgb(MUTED))
                        .child(format!(
                            "As-Is {} · Floor {} · Rate 1d = {:.1}c",
                            fmt_craft_value(report.current_value_d, cpd),
                            fmt_craft_value(report.current_floor_q30_d, cpd),
                            cpd
                        )),
                ),
        )
        .child(stats_row);

    if !report.warnings.is_empty() {
        let mut warn_box = div().flex().flex_col().gap(px(5.0)).pt(px(4.0));
        for w in &report.warnings {
            warn_box = warn_box.child(
                div()
                    .px(px(10.0))
                    .py(px(5.5))
                    .rounded(px(4.0))
                    .bg(rgba(0xf0b94a16))
                    .border_1()
                    .border_color(rgba(0xf0b94a4d))
                    .flex()
                    .items_center()
                    .gap(px(7.0))
                    .child(
                        div()
                            .text_size(px(11.5))
                            .font_weight(FontWeight::BOLD)
                            .text_color(rgb(AMBER))
                            .child("!"),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_size(px(11.5))
                            .text_color(rgb(TEXT_SOFT))
                            .child(w.clone()),
                    ),
            );
        }
        card = card.child(warn_box);
    }

    card
}

fn render_live_comps_strip(
    craft_snap: &CraftLabSnapshot,
    cpd: f64,
    cx: &mut Context<LedgerApp>,
) -> Div {
    let mut card = poe_card()
        .py(px(10.0))
        .px(px(14.0))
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
                        .text_size(px(12.0))
                        .text_color(rgb(TEXT_SOFT))
                        .child("Querying PoE2 Trade2 (securable, 15m disk cache)…"),
                ),
        );
    }

    if let Some(ref err) = craft_snap.live_comps_error {
        return card.child(
            div()
                .flex()
                .items_center()
                .gap(px(8.0))
                .child(glow_dot(RED))
                .child(
                    div()
                        .text_size(px(12.0))
                        .text_color(rgb(RED_BRIGHT))
                        .child(err.clone()),
                ),
        );
    }

    let Some(ref res): Option<LiveCompsResult> = craft_snap.live_comps else {
        return card;
    };

    let cache_pill = if res.from_cache {
        status_pill("CACHED 0ms", Some(TEAL), TEAL, 0x101c1a, 0x244d46)
    } else {
        status_pill(
            &format!("LIVE · {:.0}ms · +{} ingested", res.elapsed_ms, res.ingested_new),
            Some(GREEN),
            GREEN,
            0x131d15,
            0x2d5c37,
        )
    };
    let floor_str = res
        .floor_div
        .map(|v| fmt_craft_value(v, cpd))
        .unwrap_or_else(|| "—".to_string());
    let med_str = res
        .median_div
        .map(|v| fmt_craft_value(v, cpd))
        .unwrap_or_else(|| "—".to_string());

    let header = div()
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
                .gap(px(8.0))
                .child(
                    div()
                        .text_size(px(12.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgb(GOLD_HI))
                        .child(format!(
                            "Live Trade2 Comps · {} fetched ({} matches) · Floor {} · Median {}",
                            res.comp_count, res.total_matches, floor_str, med_str
                        )),
                )
                .child(cache_pill),
        )
        .child(
            poe_btn("craft-live-comps-force-btn")
                .on_click(cx.listener(|this, _, _, _| {
                    let _ = this.cmd_tx.send(WebCmd::FetchCraftLiveComps { no_cache: true });
                }))
                .child("Force Fresh"),
        );

    card = card.child(header);

    if !res.filter_summary.is_empty() {
        card = card.child(
            div()
                .text_size(px(11.0))
                .text_color(rgb(MUTED))
                .child(format!("Filters: {}", res.filter_summary.join(" · "))),
        );
    }

    if res.listings.is_empty() {
        card = card.child(
            div()
                .text_size(px(11.5))
                .text_color(rgb(AMBER))
                .child("No active securable listings matched these filters right now."),
        );
    } else {
        let mut strip = div().flex().flex_wrap().gap(px(6.0));
        for l in res.listings.iter().take(6) {
            let item_lbl = if l.key_stats.is_empty() {
                l.base_type.clone()
            } else {
                format!("{} · {}", l.base_type, l.key_stats)
            };
            strip = strip.child(
                div()
                    .px(px(9.0))
                    .py(px(5.0))
                    .rounded(px(4.0))
                    .bg(rgb(RECESS_BG))
                    .border_1()
                    .border_color(rgb(BORDER))
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .child(
                        div()
                            .text_size(px(12.0))
                            .font_weight(FontWeight::BOLD)
                            .text_color(rgb(GOLD_HI))
                            .child(l.price_label.clone()),
                    )
                    .child(
                        div()
                            .text_size(px(11.0))
                            .text_color(rgb(TEXT_SOFT))
                            .child(item_lbl),
                    ),
            );
        }
        card = card.child(strip);
    }

    card
}

fn render_hero_action_card(
    report: &SolveReport,
    top: &RankedMove,
    selected_idx: usize,
    selected_move: Option<&RankedMove>,
    cpd: f64,
    cx: &mut Context<LedgerApp>,
) -> Div {
    let is_vendor = report.vendor_for_gold || top.target_mode == "vendor";
    let is_stop = top.kind == "STOP";

    let border_col = if is_vendor {
        AMBER
    } else if top.target_mode == "remove" {
        RED
    } else if top.target_mode == "add" || top.target_mode == "unveil" {
        TEAL
    } else {
        HERO_BDR
    };

    // Target pill styling
    let target_pill = if is_vendor {
        div()
            .px(px(12.0))
            .py(px(5.5))
            .rounded(px(5.0))
            .bg(rgba(0xf0b94a26))
            .border_1()
            .border_color(rgb(AMBER))
            .shadow(vec![BoxShadow {
                color: rgba(0xf0b94a55).into(),
                offset: point(px(0.0), px(0.0)),
                blur_radius: px(12.0),
                spread_radius: px(0.0),
            }])
            .flex()
            .items_center()
            .gap(px(7.0))
            .child(
                div()
                    .text_size(px(12.5))
                    .font_weight(FontWeight::BOLD)
                    .text_color(rgb(AMBER))
                    .child("VENDOR FOR GOLD (< 2c)"),
            )
            .when(!top.target_mod_text.is_empty(), |d| {
                d.child(
                    div()
                        .text_size(px(11.5))
                        .text_color(rgb(TEXT_SOFT))
                        .child(format!("· {}", top.target_mod_text)),
                )
            })
    } else if top.target_mode == "remove" && !top.target_mod_text.is_empty() {
        div()
            .px(px(12.0))
            .py(px(5.5))
            .rounded(px(5.0))
            .bg(rgba(0xff5a5a26))
            .border_1()
            .border_color(rgb(RED_BRIGHT))
            .shadow(vec![BoxShadow {
                color: rgba(0xff5a5a66).into(),
                offset: point(px(0.0), px(0.0)),
                blur_radius: px(14.0),
                spread_radius: px(0.0),
            }])
            .flex()
            .items_center()
            .gap(px(6.0))
            .child(
                div()
                    .text_size(px(12.5))
                    .font_weight(FontWeight::BOLD)
                    .text_color(rgb(RED_BRIGHT))
                    .child(format!("✕ Click Mod: {}", top.target_mod_text)),
            )
    } else if (top.target_mode == "add" || top.target_mode == "unveil")
        && !top.target_mod_text.is_empty()
    {
        let prefix = if top.target_mode == "unveil" {
            "✦ Unveil:"
        } else {
            "+ Target:"
        };
        div()
            .px(px(12.0))
            .py(px(5.5))
            .rounded(px(5.0))
            .bg(rgba(0x38d9c022))
            .border_1()
            .border_color(rgb(TEAL))
            .shadow(vec![BoxShadow {
                color: rgba(0x38d9c055).into(),
                offset: point(px(0.0), px(0.0)),
                blur_radius: px(12.0),
                spread_radius: px(0.0),
            }])
            .flex()
            .items_center()
            .gap(px(6.0))
            .child(
                div()
                    .text_size(px(12.5))
                    .font_weight(FontWeight::BOLD)
                    .text_color(rgb(TEAL))
                    .child(format!("{prefix} {}", top.target_mod_text)),
            )
    } else if top.target_mode == "random" && !top.target_mod_text.is_empty() {
        div()
            .px(px(12.0))
            .py(px(5.5))
            .rounded(px(5.0))
            .bg(rgba(0xf0b94a1f))
            .border_1()
            .border_color(rgb(AMBER))
            .flex()
            .items_center()
            .gap(px(6.0))
            .child(
                div()
                    .text_size(px(12.5))
                    .font_weight(FontWeight::BOLD)
                    .text_color(rgb(AMBER))
                    .child(format!("Target: {}", top.target_mod_text)),
            )
    } else {
        div()
            .px(px(12.0))
            .py(px(5.5))
            .rounded(px(5.0))
            .bg(rgba(0x4df2731a))
            .border_1()
            .border_color(rgba(0x4df27370))
            .child(
                div()
                    .text_size(px(12.5))
                    .font_weight(FontWeight::BOLD)
                    .text_color(rgb(GREEN))
                    .child(if top.target_mod_text.is_empty() {
                        "Ready to list".to_string()
                    } else {
                        top.target_mod_text.clone()
                    }),
            )
    };

    // ① → ② → ③ Step Pipeline
    let step1 = top.short_name.clone();
    let step2 = if is_vendor {
        "Sell to NPC".to_string()
    } else if is_stop {
        "List on Merchant Tab".to_string()
    } else if !top.next_step_short.is_empty() {
        top.next_step_short.clone()
    } else {
        "Evaluate outcome".to_string()
    };
    let step3 = if is_vendor {
        "Collect Gold".to_string()
    } else if is_stop {
        format!("Exit {}", poe2_merchant::format_listable_price(top.ev_d, cpd))
    } else if let Some(best_out) = top.outcomes.first() {
        format!(
            "Exit ~{}",
            poe2_merchant::format_listable_price(best_out.ev_from_here_d, cpd)
        )
    } else {
        "Sell Finished".to_string()
    };

    let gain_color = if top.gain_d > 0.005 {
        GREEN
    } else if top.gain_d < -0.005 {
        RED
    } else {
        GOLD_HI
    };

    let ev_color = if is_vendor { AMBER } else { GOLD_HI };

    let mut card = div()
        .bg(linear_gradient(
            180.0,
            linear_color_stop(rgb(0x1d1812), 0.0),
            linear_color_stop(rgb(0x110e0b), 1.0),
        ))
        .border_1()
        .border_color(rgb(border_col))
        .rounded(px(6.0))
        .p(px(18.0))
        .shadow(vec![BoxShadow {
            color: rgba(0x00000066).into(),
            offset: point(px(0.0), px(8.0)),
            blur_radius: px(24.0),
            spread_radius: px(0.0),
        }])
        .flex()
        .flex_col()
        .gap(px(14.0))
        .child(
            div()
                .flex()
                .flex_wrap()
                .items_start()
                .justify_between()
                .gap(px(16.0))
                .child(
                    div()
                        .flex_1()
                        .min_w(px(300.0))
                        .flex()
                        .flex_col()
                        .gap(px(8.0))
                        .child(
                            div()
                                .flex()
                                .flex_wrap()
                                .items_center()
                                .gap(px(8.0))
                                .child(
                                    div()
                                        .px(px(7.0))
                                        .py(px(2.0))
                                        .rounded(px(4.0))
                                        .bg(rgb(GOLD_DARK))
                                        .border_1()
                                        .border_color(rgb(GOLD))
                                        .text_size(px(11.0))
                                        .font_weight(FontWeight::BOLD)
                                        .text_color(rgb(GOLD_HI))
                                        .child("#1 BEST MOVE"),
                                )
                                .child(
                                    div()
                                        .font_family("Georgia")
                                        .text_size(px(22.0))
                                        .font_weight(FontWeight::BOLD)
                                        .text_color(rgb(TEXT))
                                        .child(top.short_name.clone()),
                                )
                                .when(!top.badge.is_empty(), |d| {
                                    d.child(
                                        div()
                                            .px(px(8.0))
                                            .py(px(2.5))
                                            .rounded_full()
                                            .bg(rgba(0xc8aa6e24))
                                            .border_1()
                                            .border_color(rgba(0xc8aa6e66))
                                            .text_size(px(11.0))
                                            .font_weight(FontWeight::BOLD)
                                            .text_color(rgb(GOLD_HI))
                                            .child(top.badge.clone()),
                                    )
                                }),
                        )
                        .child(div().flex().flex_wrap().items_center().gap(px(8.0)).child(target_pill))
                        .child(
                            div()
                                .text_size(px(11.5))
                                .text_color(rgb(MUTED))
                                .child(top.action.clone()),
                        ),
                )
                .child(
                    div()
                        .px(px(16.0))
                        .py(px(10.0))
                        .rounded(px(5.0))
                        .bg(rgb(RECESS_BG))
                        .border_1()
                        .border_color(rgb(BORDER))
                        .flex()
                        .items_center()
                        .gap(px(18.0))
                        .child(metric_col("EXPECTED VALUE", fmt_craft_value(top.ev_d, cpd), ev_color, true))
                        .child(metric_col(
                            "NET GAIN",
                            fmt_craft_delta(top.gain_d, cpd),
                            gain_color,
                            false,
                        ))
                        .child(metric_col(
                            "STEP COST",
                            if top.cost_d <= 0.0001 {
                                "0c".to_string()
                            } else {
                                fmt_craft_value(top.cost_d, cpd)
                            },
                            TEXT_SOFT,
                            false,
                        )),
                ),
        )
        // ① → ② → ③ Step Pipeline
        .child(
            div()
                .px(px(12.0))
                .py(px(9.0))
                .rounded(px(5.0))
                .bg(rgb(RECESS_BG))
                .border_1()
                .border_color(rgb(0x282118))
                .flex()
                .flex_wrap()
                .items_center()
                .gap(px(10.0))
                .child(pipeline_step("①", &step1, true))
                .child(div().text_size(px(13.0)).text_color(rgb(GOLD)).child("→"))
                .child(pipeline_step("②", &step2, false))
                .child(div().text_size(px(13.0)).text_color(rgb(GOLD)).child("→"))
                .child(pipeline_step("③", &step3, false)),
        );

    if selected_idx > 0
        && let Some(sel) = selected_move
    {
        card = card.child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .px(px(10.0))
                .py(px(6.0))
                .rounded(px(4.0))
                .bg(rgba(0x7ab8e818))
                .border_1()
                .border_color(rgba(0x7ab8e855))
                .child(
                    div()
                        .text_size(px(11.5))
                        .text_color(rgb(BLUE))
                        .child(format!(
                            "Mod Board highlighting selected alternative #{}: {} ({})",
                            selected_idx + 1,
                            sel.short_name,
                            if sel.target_mod_text.is_empty() {
                                sel.badge.as_str()
                            } else {
                                sel.target_mod_text.as_str()
                            }
                        )),
                )
                .child(
                    poe_btn("craft-reset-sel")
                        .py(px(2.5))
                        .px(px(8.0))
                        .text_size(px(11.0))
                        .child("Reset to #1")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.craft_lab_ui.selected_move_idx = 0;
                            cx.notify();
                        })),
                ),
        );
    }

    card
}

fn render_mod_board(report: &SolveReport, selected_move: Option<&RankedMove>) -> Div {
    let target_id = selected_move
        .map(|m| m.target_slot_id.as_str())
        .unwrap_or("");
    let target_mode = selected_move
        .map(|m| m.target_mode.as_str())
        .unwrap_or("none");

    let build_col = |heading: &str, slots: &[VisualModSlot], max_slots: u8| -> Div {
        let filled = slots.iter().filter(|s| !s.empty).count();
        let mut col = div()
            .flex_1()
            .min_w(px(300.0))
            .flex()
            .flex_col()
            .gap(px(8.0))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .pb(px(4.0))
                    .border_b_1()
                    .border_color(rgb(0x2a2219))
                    .child(
                        div()
                            .font_family("Georgia")
                            .text_size(px(14.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgb(GOLD_HI))
                            .child(heading.to_string()),
                    )
                    .child(
                        div()
                            .text_size(px(11.5))
                            .text_color(rgb(MUTED))
                            .child(format!("{filled}/{max_slots} filled")),
                    ),
            );

        for slot in slots {
            col = col.child(render_mod_slot_row(slot, target_id, target_mode));
        }
        col
    };

    poe_card()
        .flex()
        .flex_col()
        .gap(px(12.0))
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .child(card_heading("Interactive Mod Board"))
                .child(
                    div()
                        .text_size(px(11.5))
                        .text_color(rgb(MUTED))
                        .child("Click any ranked option below to preview its target slot"),
                ),
        )
        .child(
            div()
                .flex()
                .flex_wrap()
                .gap(px(16.0))
                .child(build_col(
                    "Prefixes",
                    &report.visual_slots.prefixes,
                    report.visual_slots.max_p,
                ))
                .child(build_col(
                    "Suffixes",
                    &report.visual_slots.suffixes,
                    report.visual_slots.max_s,
                )),
        )
}

fn render_mod_slot_row(slot: &VisualModSlot, target_id: &str, target_mode: &str) -> Div {
    let is_direct_target = !target_id.is_empty() && target_id == slot.id;
    let is_rand_side_target = !slot.empty
        && !slot.fractured
        && ((target_id == "RAND_P" && slot.side == "P")
            || (target_id == "RAND_S" && slot.side == "S"));

    let (status_label, status_color) = match slot.status.as_str() {
        "keep" => ("KEEP", GREEN),
        "dead" => ("DEAD", RED),
        "fractured" => ("LOCKED", AMBER),
        "crafted" => ("CRAFT", BLUE),
        "desecrated" => ("DESEC", 0x7ee887),
        "veiled" => ("VEILED", PURPLE),
        _ => ("OPEN", DIM),
    };

    let (bg_col, bdr_col, action_badge): (gpui::Rgba, gpui::Rgba, Option<(&str, u32)>) =
        if is_direct_target && target_mode == "remove" {
            (
                rgba(0xff5a5a26),
                rgb(RED_BRIGHT),
                Some(("✕ CLICK", RED_BRIGHT)),
            )
        } else if is_direct_target && (target_mode == "add" || target_mode == "unveil") {
            let lbl = if target_mode == "unveil" {
                "✦ UNVEIL"
            } else {
                "+ FILL"
            };
            (rgba(0x38d9c024), rgb(TEAL), Some((lbl, TEAL)))
        } else if is_rand_side_target {
            (rgba(0xf0b94a16), rgba(0xf0b94a88), Some(("RANDOM", AMBER)))
        } else if slot.empty {
            (rgb(RECESS_BG), rgb(0x261f17), None)
        } else {
            (rgb(0x16130f), rgb(0x2e261c), None)
        };

    let mut row = div()
        .px(px(11.0))
        .py(px(9.0))
        .rounded(px(5.0))
        .bg(bg_col)
        .border_1()
        .border_color(bdr_col)
        .flex()
        .items_center()
        .justify_between()
        .gap(px(8.0));

    if is_direct_target {
        let glow_hex = if target_mode == "remove" {
            0xff5a5a55
        } else {
            0x38d9c050
        };
        row = row.shadow(vec![BoxShadow {
            color: rgba(glow_hex).into(),
            offset: point(px(0.0), px(0.0)),
            blur_radius: px(12.0),
            spread_radius: px(0.0),
        }]);
    }

    let slot_tag = format!("{}{}", slot.side, slot.slot_num);
    let mut meta_parts = Vec::new();
    if !slot.tier.is_empty() {
        meta_parts.push(slot.tier.clone());
    }
    if slot.ilvl > 0 {
        meta_parts.push(format!("i{}", slot.ilvl));
    }
    let meta_str = meta_parts.join(" · ");

    row.child(
        div()
            .flex_1()
            .min_w_0()
            .flex()
            .items_center()
            .gap(px(8.0))
            .child(
                div()
                    .w(px(26.0))
                    .flex_shrink_0()
                    .font_family("Consolas")
                    .text_size(px(11.0))
                    .font_weight(FontWeight::BOLD)
                    .text_color(rgb(if slot.empty { DIM } else { GOLD }))
                    .child(slot_tag),
            )
            .child(
                div()
                    .px(px(6.0))
                    .py(px(1.5))
                    .rounded(px(3.0))
                    .flex_shrink_0()
                    .bg(rgba((status_color << 8) | 0x22))
                    .border_1()
                    .border_color(rgba((status_color << 8) | 0x66))
                    .text_size(px(10.0))
                    .font_weight(FontWeight::BOLD)
                    .text_color(rgb(status_color))
                    .child(status_label),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_size(px(12.5))
                    .font_weight(if is_direct_target {
                        FontWeight::SEMIBOLD
                    } else {
                        FontWeight::NORMAL
                    })
                    .text_color(rgb(if slot.empty { DIM } else { TEXT }))
                    .truncate()
                    .child(slot.text.clone()),
            ),
    )
    .child(
        div()
            .flex_shrink_0()
            .flex()
            .items_center()
            .gap(px(7.0))
            .when(!meta_str.is_empty(), |d| {
                d.child(
                    div()
                        .font_family("Consolas")
                        .text_size(px(11.0))
                        .text_color(rgb(MUTED))
                        .child(meta_str),
                )
            })
            .when_some(action_badge, |d, (lbl, col)| {
                d.child(
                    div()
                        .px(px(7.5))
                        .py(px(2.0))
                        .rounded(px(4.0))
                        .bg(rgba((col << 8) | 0x2e))
                        .border_1()
                        .border_color(rgb(col))
                        .text_size(px(10.5))
                        .font_weight(FontWeight::BOLD)
                        .text_color(rgb(col))
                        .child(lbl),
                )
            }),
    )
}

fn render_ranked_options(
    report: &SolveReport,
    selected_idx: usize,
    cpd: f64,
    cx: &mut Context<LedgerApp>,
) -> Div {
    let mut list = div().flex().flex_col().gap(px(7.0));

    for (idx, mv) in report.ranked_lines.iter().take(6).enumerate() {
        let selected = idx == selected_idx;
        let gain_col = if mv.gain_d > 0.005 {
            GREEN
        } else if mv.gain_d < -0.005 {
            RED
        } else {
            MUTED
        };

        let mut row_box = div()
            .rounded(px(5.0))
            .bg(if selected {
                rgb(0x1e1912)
            } else {
                rgb(0x13110d)
            })
            .border_1()
            .border_color(rgb(if selected { GOLD } else { 0x2a2219 }))
            .flex()
            .flex_col();

        let header = div()
            .id(("craft-opt-row", idx))
            .px(px(12.0))
            .py(px(9.0))
            .cursor_pointer()
            .flex()
            .items_center()
            .justify_between()
            .gap(px(10.0))
            .hover(|s| s.bg(rgba(0xffffff06)))
            .on_click(cx.listener(move |this, _, _, cx| {
                this.craft_lab_ui.selected_move_idx = idx;
                cx.notify();
            }))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .child(
                        div()
                            .w(px(26.0))
                            .flex_shrink_0()
                            .font_family("Consolas")
                            .text_size(px(12.0))
                            .font_weight(FontWeight::BOLD)
                            .text_color(rgb(if idx == 0 { GOLD_HI } else { MUTED }))
                            .child(format!("#{}", idx + 1)),
                    )
                    .child(
                        div()
                            .text_size(px(13.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgb(if selected { GOLD_HI } else { TEXT }))
                            .child(mv.short_name.clone()),
                    )
                    .when(!mv.badge.is_empty(), |d| {
                        d.child(
                            div()
                                .px(px(6.5))
                                .py(px(1.5))
                                .rounded(px(3.0))
                                .bg(rgb(0x211b13))
                                .border_1()
                                .border_color(rgb(0x463825))
                                .text_size(px(10.0))
                                .font_weight(FontWeight::BOLD)
                                .text_color(rgb(GOLD))
                                .child(mv.badge.clone()),
                        )
                    })
                    .when(!mv.target_mod_text.is_empty(), |d| {
                        let t_col = match mv.target_mode.as_str() {
                            "remove" => RED,
                            "add" | "unveil" => TEAL,
                            "vendor" => AMBER,
                            _ => MUTED,
                        };
                        d.child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .text_size(px(11.5))
                                .text_color(rgb(t_col))
                                .truncate()
                                .child(mv.target_mod_text.clone()),
                        )
                    }),
            )
            .child(
                div()
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .gap(px(14.0))
                    .child(
                        div()
                            .w(px(68.0))
                            .text_size(px(11.5))
                            .text_color(rgb(MUTED))
                            .child(if mv.cost_d <= 0.0001 {
                                "Cost 0c".to_string()
                            } else {
                                format!("Cost {}", fmt_craft_value(mv.cost_d, cpd))
                            }),
                    )
                    .child(
                        div()
                            .w(px(74.0))
                            .font_family("Consolas")
                            .text_size(px(12.5))
                            .font_weight(FontWeight::BOLD)
                            .text_color(rgb(GOLD_HI))
                            .child(format!("EV {}", fmt_craft_value(mv.ev_d, cpd))),
                    )
                    .child(
                        div()
                            .w(px(68.0))
                            .font_family("Consolas")
                            .text_size(px(12.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgb(gain_col))
                            .child(fmt_craft_delta(mv.gain_d, cpd)),
                    ),
            );

        row_box = row_box.child(header);

        // Expand top outcome branches when selected
        if selected && !mv.outcomes.is_empty() {
            let mut branches = div()
                .px(px(14.0))
                .pb(px(10.0))
                .pt(px(6.0))
                .border_t_1()
                .border_color(rgb(0x2c2419))
                .bg(rgb(RECESS_BG))
                .flex()
                .flex_col()
                .gap(px(4.5))
                .child(
                    div()
                        .text_size(px(10.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgb(MUTED))
                        .child("TOP OUTCOME BRANCHES"),
                );

            for out in mv.outcomes.iter().take(5) {
                let pct = (out.prob * 100.0).clamp(0.0, 100.0);
                branches = branches.child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(10.0))
                        .text_size(px(11.5))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .items_center()
                                .gap(px(8.0))
                                .child(
                                    div()
                                        .w(px(48.0))
                                        .flex_shrink_0()
                                        .font_family("Consolas")
                                        .font_weight(FontWeight::BOLD)
                                        .text_color(rgb(GOLD))
                                        .child(format!("{pct:.1}%")),
                                )
                                .when(out.es_proj > 0, |d| {
                                    d.child(
                                        div()
                                            .w(px(62.0))
                                            .flex_shrink_0()
                                            .text_color(rgb(BLUE))
                                            .child(format!("{} ES", out.es_proj)),
                                    )
                                })
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .text_color(rgb(TEXT_SOFT))
                                        .truncate()
                                        .child(format!("Next: {}", out.next_best)),
                                ),
                        )
                        .child(
                            div()
                                .flex_shrink_0()
                                .font_family("Consolas")
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(rgb(GOLD_HI))
                                .child(fmt_craft_value(out.ev_from_here_d, cpd)),
                        ),
                );
            }

            row_box = row_box.child(branches);
        }

        list = list.child(row_box);
    }

    poe_card()
        .flex()
        .flex_col()
        .gap(px(10.0))
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .child(card_heading("Ranked Crafting Lines (#1–#6)"))
                .child(
                    div()
                        .text_size(px(11.5))
                        .text_color(rgb(MUTED))
                        .child("Click a row to inspect branch outcomes & highlight target mod"),
                ),
        )
        .child(list)
}

fn render_attribution_card(attrs: &[PriceAttr], cpd: f64) -> Div {
    let mut chips = div().flex().flex_wrap().gap(px(8.0));
    for attr in attrs {
        let positive = attr.delta_d >= 0.0;
        let col = if positive { GREEN } else { RED };
        chips = chips.child(
            div()
                .px(px(10.0))
                .py(px(6.0))
                .rounded(px(5.0))
                .bg(rgb(RECESS_BG))
                .border_1()
                .border_color(rgba((col << 8) | 0x44))
                .flex()
                .items_center()
                .gap(px(7.0))
                .child(
                    div()
                        .text_size(px(11.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgb(TEXT))
                        .child(attr.label.clone()),
                )
                .child(
                    div()
                        .font_family("Consolas")
                        .text_size(px(11.0))
                        .text_color(rgb(MUTED))
                        .child(format!("({:.0})", attr.value)),
                )
                .child(
                    div()
                        .font_family("Consolas")
                        .text_size(px(11.5))
                        .font_weight(FontWeight::BOLD)
                        .text_color(rgb(col))
                        .child(fmt_craft_delta(attr.delta_d, cpd)),
                ),
        );
    }

    poe_card()
        .flex()
        .flex_col()
        .gap(px(10.0))
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .child(card_heading("Leave-One-Out Price Attribution"))
                .child(
                    div()
                        .text_size(px(11.5))
                        .text_color(rgb(MUTED))
                        .child("Marginal median price contribution per feature"),
                ),
        )
        .child(chips)
}

fn render_mdp_risk_card(mdp: &MdpSummary, cpd: f64) -> Div {
    let r = &mdp.rollout;
    let lo = r.p10_net_d.min(0.0).min(r.p50_net_d);
    let hi = r.p90_net_d.max(r.p50_net_d).max(lo + 0.1);
    let span = (hi - lo).max(0.01);

    let frac = |v: f64| -> f32 { ((v - lo) / span).clamp(0.0, 1.0) as f32 };
    let p10_f = frac(r.p10_net_d);
    let p50_f = frac(r.p50_net_d);
    let p90_f = frac(r.p90_net_d);
    let zero_f = frac(0.0);
    let range_w = (p90_f - p10_f).max(0.02);

    poe_card()
        .flex()
        .flex_col()
        .gap(px(12.0))
        .child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .child(card_heading("Infinite-Horizon MDP Risk Distribution (3,000 Rollouts)"))
                .child(
                    div()
                        .text_size(px(11.5))
                        .text_color(rgb(MUTED))
                        .child(format!(
                            "{} states · {} policy iters · {:.1}ms",
                            mdp.states_in_mdp, mdp.policy_iterations, mdp.elapsed_ms
                        )),
                ),
        )
        // Visual p10 — p50 — p90 bar
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(6.0))
                .child(
                    div()
                        .relative()
                        .w_full()
                        .h(px(22.0))
                        .rounded(px(5.0))
                        .bg(rgb(RECESS_BG))
                        .border_1()
                        .border_color(rgb(BORDER))
                        .overflow_hidden()
                        // p10 -> p90 shaded range bar
                        .child(
                            div()
                                .absolute()
                                .top(px(3.0))
                                .bottom(px(3.0))
                                .left(relative(p10_f))
                                .w(relative(range_w))
                                .rounded(px(3.0))
                                .bg(linear_gradient(
                                    90.0,
                                    linear_color_stop(
                                        rgb(if r.p10_net_d < 0.0 { RED } else { AMBER }),
                                        0.0,
                                    ),
                                    linear_color_stop(rgb(GREEN), 1.0),
                                )),
                        )
                        // Zero break-even marker
                        .when(lo < 0.0 && hi > 0.0, |d| {
                            d.child(
                                div()
                                    .absolute()
                                    .top(px(0.0))
                                    .bottom(px(0.0))
                                    .left(relative(zero_f))
                                    .w(px(1.5))
                                    .bg(rgba(0xffffff66)),
                            )
                        })
                        // p50 median diamond/marker
                        .child(
                            div()
                                .absolute()
                                .top(px(1.0))
                                .bottom(px(1.0))
                                .left(relative(p50_f))
                                .w(px(3.5))
                                .rounded(px(2.0))
                                .bg(rgb(GOLD_HI)),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .font_family("Consolas")
                        .text_size(px(11.5))
                        .child(
                            div()
                                .text_color(rgb(if r.p10_net_d < 0.0 { RED } else { TEXT_SOFT }))
                                .child(format!("p10 Net: {}", fmt_craft_delta(r.p10_net_d, cpd))),
                        )
                        .child(
                            div()
                                .font_weight(FontWeight::BOLD)
                                .text_color(rgb(GOLD_HI))
                                .child(format!("p50 Median: {}", fmt_craft_delta(r.p50_net_d, cpd))),
                        )
                        .child(
                            div()
                                .text_color(rgb(GREEN))
                                .child(format!("p90 Upside: {}", fmt_craft_delta(r.p90_net_d, cpd))),
                        ),
                ),
        )
        // Compact KPI strip for MDP stats
        .child(
            div()
                .flex()
                .flex_wrap()
                .gap(px(14.0))
                .pt(px(2.0))
                .child(small_kpi(
                    "MDP Optimal EV",
                    fmt_craft_value(mdp.optimal_ev_d, cpd),
                    GOLD_HI,
                ))
                .child(small_kpi(
                    "q30 Floor EV",
                    fmt_craft_value(mdp.optimal_floor_ev_d, cpd),
                    TEXT_SOFT,
                ))
                .child(small_kpi(
                    "Expected Spend",
                    fmt_craft_value(mdp.optimal_exp_spend_d, cpd),
                    AMBER,
                ))
                .child(small_kpi(
                    "p90 Spend",
                    fmt_craft_value(r.p90_spend_d, cpd),
                    MUTED,
                ))
                .child(small_kpi(
                    "p90 Exit",
                    fmt_craft_value(r.p90_exit_d, cpd),
                    GREEN,
                ))
                .child(small_kpi(
                    "Std Dev",
                    format!("±{}", fmt_craft_value(mdp.optimal_std_d, cpd)),
                    MUTED,
                ))
                .child(small_kpi(
                    "30d+ Jackpot",
                    format!("{:.1}%", r.pct_hit_30d),
                    if r.pct_hit_30d >= 5.0 { GREEN } else { MUTED },
                )),
        )
}

fn render_history_card(
    history: &[CraftHistoryEntry],
    cpd: f64,
    cx: &mut Context<LedgerApp>,
) -> Div {
    let mut rows = div().flex().flex_col().gap(px(5.0));
    for (idx, entry) in history.iter().enumerate() {
        let raw_clone = entry.raw_text.clone();
        let time_short = entry
            .at_utc
            .get(11..19)
            .unwrap_or(entry.at_utc.as_str())
            .to_string();
        rows = rows.child(
            div()
                .id(("craft-hist-row", entry.id as usize))
                .px(px(11.0))
                .py(px(7.0))
                .rounded(px(4.0))
                .cursor_pointer()
                .bg(rgb(if idx == 0 { 0x1b1711 } else { 0x12100c }))
                .border_1()
                .border_color(rgb(if idx == 0 { 0x4c3d28 } else { 0x261f17 }))
                .hover(|s| s.border_color(rgb(GOLD)))
                .flex()
                .items_center()
                .justify_between()
                .gap(px(10.0))
                .on_click(cx.listener(move |this, _, _, cx| {
                    let depth = this.craft_lab_ui.depth;
                    let _ = this.cmd_tx.send(WebCmd::SolveCraftText {
                        text: raw_clone.clone(),
                        depth,
                    });
                    this.show_toast("Reloading item from history…", GOLD);
                    cx.notify();
                }))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .items_center()
                        .gap(px(8.0))
                        .child(
                            div()
                                .font_family("Consolas")
                                .text_size(px(11.0))
                                .text_color(rgb(DIM))
                                .child(time_short),
                        )
                        .child(
                            div()
                                .px(px(6.0))
                                .py(px(1.0))
                                .rounded(px(3.0))
                                .bg(rgb(0x1d1812))
                                .text_size(px(10.5))
                                .text_color(rgb(GOLD))
                                .child(entry.slot_key.clone()),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .text_size(px(12.0))
                                .text_color(rgb(TEXT))
                                .truncate()
                                .child(entry.item_title.clone()),
                        ),
                )
                .child(
                    div()
                        .flex_shrink_0()
                        .flex()
                        .items_center()
                        .gap(px(10.0))
                        .child(
                            div()
                                .text_size(px(11.5))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(rgb(if entry.vendor_for_gold { AMBER } else { TEXT_SOFT }))
                                .child(entry.best_action.clone()),
                        )
                        .child(
                            div()
                                .w(px(64.0))
                                .font_family("Consolas")
                                .text_size(px(11.5))
                                .font_weight(FontWeight::BOLD)
                                .text_color(rgb(if entry.vendor_for_gold { AMBER } else { GOLD_HI }))
                                .child(fmt_craft_value(entry.best_ev_d, cpd)),
                        ),
                ),
        );
    }

    poe_card()
        .flex()
        .flex_col()
        .gap(px(9.0))
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .child(card_heading(&format!(
                    "Recent Ctrl+C History ({})",
                    history.len()
                )))
                .child(
                    div()
                        .text_size(px(11.5))
                        .text_color(rgb(MUTED))
                        .child("Click any solved item to reload it"),
                ),
        )
        .child(rows)
}

// ----------------------------------------------------------------------------- Local UI Helpers

fn metric_col(label: &str, value: String, color: u32, large: bool) -> Div {
    div()
        .flex()
        .flex_col()
        .gap(px(2.0))
        .child(
            div()
                .text_size(px(10.0))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(rgb(MUTED))
                .child(label.to_string()),
        )
        .child(
            div()
                .font_family("Consolas")
                .text_size(px(if large { 22.0 } else { 15.0 }))
                .font_weight(FontWeight::BOLD)
                .text_color(rgb(color))
                .child(value),
        )
}

fn small_kpi(label: &str, value: String, color: u32) -> Div {
    div()
        .px(px(10.0))
        .py(px(6.0))
        .rounded(px(4.0))
        .bg(rgb(RECESS_BG))
        .border_1()
        .border_color(rgb(0x282118))
        .flex()
        .flex_col()
        .gap(px(1.5))
        .child(
            div()
                .text_size(px(10.0))
                .text_color(rgb(DIM))
                .child(label.to_string()),
        )
        .child(
            div()
                .font_family("Consolas")
                .text_size(px(12.5))
                .font_weight(FontWeight::BOLD)
                .text_color(rgb(color))
                .child(value),
        )
}

fn pipeline_step(num: &str, text: &str, active: bool) -> Div {
    div()
        .flex()
        .items_center()
        .gap(px(6.0))
        .child(
            div()
                .text_size(px(13.0))
                .font_weight(FontWeight::BOLD)
                .text_color(rgb(if active { GOLD_HI } else { GOLD }))
                .child(num.to_string()),
        )
        .child(
            div()
                .text_size(px(12.0))
                .font_weight(if active {
                    FontWeight::SEMIBOLD
                } else {
                    FontWeight::NORMAL
                })
                .text_color(rgb(if active { TEXT } else { TEXT_SOFT }))
                .child(text.to_string()),
        )
}

fn poe_card() -> Div {
    div()
        .bg(linear_gradient(
            180.0,
            linear_color_stop(rgb(CARD_TOP), 0.0),
            linear_color_stop(rgb(CARD_BOT), 1.0),
        ))
        .border_1()
        .border_color(rgb(BORDER))
        .rounded(px(6.0))
        .p(px(16.0))
        .shadow(vec![BoxShadow {
            color: rgba(0x00000052).into(),
            offset: point(px(0.0), px(6.0)),
            blur_radius: px(20.0),
            spread_radius: px(0.0),
        }])
}

fn card_heading(title: &str) -> Div {
    div()
        .font_family("Georgia")
        .text_size(px(15.5))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(rgb(TEXT))
        .child(title.to_string())
}

fn poe_seg() -> Div {
    div()
        .flex()
        .items_center()
        .gap(px(2.0))
        .p(px(2.0))
        .bg(rgb(RECESS_BG))
        .border_1()
        .border_color(rgb(BORDER))
        .rounded(px(4.0))
}

fn seg_btn(id: impl Into<ElementId>, label: &str, active: bool) -> Stateful<Div> {
    let base = div()
        .id(id)
        .px(px(10.0))
        .py(px(3.5))
        .rounded(px(3.0))
        .cursor_pointer()
        .border_1()
        .text_size(px(11.5))
        .font_weight(FontWeight::SEMIBOLD)
        .child(SharedString::from(label.to_string()));
    if active {
        base.bg(rgb(GOLD_DARK))
            .border_color(rgba(0xc8aa6e73))
            .text_color(rgb(GOLD_HI))
    } else {
        base.border_color(rgba(0x00000000))
            .text_color(rgb(MUTED))
            .hover(|s| s.text_color(rgb(TEXT)).bg(rgba(0xffffff08)))
    }
}

fn poe_btn(id: impl Into<ElementId>) -> Stateful<Div> {
    div()
        .id(id)
        .px(px(11.0))
        .py(px(5.0))
        .rounded(px(4.0))
        .cursor_pointer()
        .bg(linear_gradient(
            180.0,
            linear_color_stop(rgb(0x211c16), 0.0),
            linear_color_stop(rgb(0x171410), 1.0),
        ))
        .border_1()
        .border_color(rgb(BORDER))
        .text_size(px(12.0))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(rgb(TEXT))
        .hover(|s| s.border_color(rgb(GOLD)).text_color(rgb(GOLD_HI)))
}

fn poe_primary_btn(id: impl Into<ElementId>, label: &str) -> Stateful<Div> {
    div()
        .id(id)
        .px(px(12.0))
        .py(px(5.5))
        .rounded(px(4.0))
        .cursor_pointer()
        .bg(linear_gradient(
            180.0,
            linear_color_stop(rgb(0x3b2f1c), 0.0),
            linear_color_stop(rgb(0x261e12), 1.0),
        ))
        .border_1()
        .border_color(rgb(GOLD))
        .text_size(px(12.0))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(rgb(GOLD_HI))
        .hover(|s| {
            s.bg(linear_gradient(
                180.0,
                linear_color_stop(rgb(0x4b3b23), 0.0),
                linear_color_stop(rgb(0x312617), 1.0),
            ))
        })
        .child(SharedString::from(label.to_string()))
}

fn glow_dot(color: u32) -> Div {
    div()
        .size(px(7.0))
        .rounded_full()
        .flex_shrink_0()
        .bg(rgb(color))
        .shadow(vec![BoxShadow {
            color: rgba((color << 8) | 0x99).into(),
            offset: point(px(0.0), px(0.0)),
            blur_radius: px(7.0),
            spread_radius: px(0.0),
        }])
}

fn status_pill(
    text: &str,
    dot_color: Option<u32>,
    fg: u32,
    bg_hex: u32,
    border_hex: u32,
) -> Div {
    div()
        .px(px(8.5))
        .py(px(2.5))
        .rounded_full()
        .bg(rgb(bg_hex))
        .border_1()
        .border_color(rgb(border_hex))
        .flex()
        .items_center()
        .gap(px(6.0))
        .when_some(dot_color, |d, dc| d.child(glow_dot(dc)))
        .child(
            div()
                .text_size(px(11.5))
                .text_color(rgb(fg))
                .child(text.to_string()),
        )
}

#[cfg(test)]
mod tests {
    use super::*;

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
}
