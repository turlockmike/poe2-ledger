//! Native GPUI (`gpui 0.2.2`) Craft Lab tab — **Option 2 ("Wraeclast Altar")** Icon-First Layout.
//!
//! Minimal chrome, zero prose:
//! - Top bar: `Read Clipboard & Solve`, `Depth 2/3`, live currency rate pill (with Divine/Chaos/Exalt icons),
//!   Wave 3B `HIGH / MED / LOW COMP` badge, and 1-click `Live Trade2 Comps` button.
//! - Left Column — Authentic PoE2 Item Card: ornate dark-gold serif header plaque, pure obsidian body,
//!   muted stat summary (`ES` / `DPS` / `iLvl` / `Q%` / `Sockets`), visual `P/S` pips, and clean PoE2
//!   `#8888ff` mod list (`P1–P3` / `S1–S3`) with subtle cyan (`+ FILL`) / crimson (`TARGET`) highlights.
//! - Right Column — Dark-Iron Currency Pedestal: large bevelled `[Omen]` + `[Currency]` WebP icon sockets,
//!   2×2 `NET / EV / COST / LIST` KPIs with inline Divine/Chaos orb icons, and compact icon-first
//!   `#1 / #2 / #3` clickable ranked move selector cards.

#![cfg(windows)]

use crate::craft_lab_worker::{CraftHistoryEntry, CraftLabSnapshot};
use crate::gpui_app::LedgerApp;
use crate::web::WebCmd;
use gpui::{
    AnyElement, BoxShadow, ClipboardItem, Context, Div, ElementId, FontWeight, SharedString,
    Stateful, div, linear_color_stop, linear_gradient, point, prelude::*, px, rgb, rgba,
};
use poe2_craft_solver::{
    CompConfidence, MdpSummary, PriceAttr, RankedMove, SolveReport, VisualModSlot,
};
use poe2_merchant::LiveCompsResult;

// PoE2 Obsidian & Antique-Gold Palette (Option 2 — Wraeclast Altar)
const OBSIDIAN: u32 = 0x0b0a0d;
const STONE_TOP: u32 = 0x161310;
const STONE_BOT: u32 = 0x0e0c0f;
const RECESS_BG: u32 = 0x09080b;
const BORDER: u32 = 0x3a2f1d;
const GOLD_BORDER: u32 = 0x8a6d36;
const GOLD: u32 = 0xc8aa6e;
const GOLD_HI: u32 = 0xf0d79e;
const GOLD_DARK: u32 = 0x2b2318;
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
    if let Some(m) = top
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
    let epd = if craft_snap.ex_per_div > 0.0 {
        craft_snap.ex_per_div
    } else if app.snap.ex_per_div > 0.0 {
        app.snap.ex_per_div
    } else {
        280.0
    };
    let depth = app.craft_lab_ui.depth;
    let selected_idx = app.craft_lab_ui.selected_move_idx;

    let mut root = div().w_full().min_w_0().flex().flex_col().gap(px(12.0));

    // 1. Minimal Top Bar
    root = root.child(render_top_bar(app, &craft_snap, depth, cpd, epd, cx));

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
                .child(div().text_size(px(12.0)).text_color(rgb(TEXT)).child(err.clone())),
        );
    }

    // 2. Main Wraeclast Altar OR Empty State
    if let Some(ref report) = craft_snap.report {
        let clamped_idx = if report.ranked_lines.is_empty() {
            0
        } else {
            selected_idx.min(report.ranked_lines.len().saturating_sub(1))
        };
        let selected_move = report.ranked_lines.get(clamped_idx);

        // Inline Live Trade2 Comps Strip (when loading / errored / populated)
        if craft_snap.live_comps_loading
            || craft_snap.live_comps_error.is_some()
            || craft_snap.live_comps.is_some()
        {
            root = root.child(render_live_comps_strip(app, &craft_snap, cpd, cx));
        }

        // Option 2 Two-Column "Wraeclast Altar": Left PoE2 Item Card | Right Currency Pedestal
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
                .child(render_currency_pedestal_right(
                    app,
                    report,
                    clamped_idx,
                    selected_move,
                    cpd,
                    cx,
                )),
        );

        // Compact secondary analytics row (Outcomes + MDP Risk + Attribution)
        let has_outcomes =
            selected_move.is_some_and(|m| m.kind != "STOP" && !m.outcomes.is_empty());
        if has_outcomes || report.mdp.is_some() || !report.eval_attribution.is_empty() {
            root = root.child(render_compact_analytics(
                app,
                report,
                selected_move,
                cpd,
            ));
        }
    } else {
        root = root.child(render_empty_state(app, &craft_snap, depth, cx));
    }

    // 3. Compact Recent Ctrl+C History
    if !craft_snap.history.is_empty() {
        root = root.child(render_history_strip(app, &craft_snap.history, depth, cpd, cx));
    }

    root
}

fn render_top_bar(
    app: &LedgerApp,
    craft_snap: &CraftLabSnapshot,
    depth: u8,
    cpd: f64,
    epd: f64,
    cx: &mut Context<LedgerApp>,
) -> Div {
    let last_raw = craft_snap.last_raw_text.clone();
    let last_raw_d3 = last_raw.clone();

    let mut bar = div()
        .w_full()
        .px(px(14.0))
        .py(px(10.0))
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
        .gap(px(10.0));

        // Left: Solve CTA + Depth toggle + Honest Market Confidence / Staleness pill + optional Warm button
        let (mkt_lbl, mkt_dot, mkt_fg, mkt_bg, mkt_bdr) = format_gpui_market_badge(craft_snap);
        let mut left = div()
        .flex()
        .flex_wrap()
        .items_center()
        .gap(px(8.0))
        .child(
            poe_primary_btn(
                "cl-solve-cb",
                if craft_snap.solving {
                    "Solving…"
                } else {
                    "Read Clipboard & Solve"
                },
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                let d = this.craft_lab_ui.depth;
                let _ = this.cmd_tx.send(WebCmd::SolveCraftClipboard { depth: d });
                this.show_toast("Reading clipboard & solving…", GOLD);
                cx.notify();
            })),
        )
        .child(
            poe_seg()
                .child(seg_btn("cl-d2", "D2", depth == 2).on_click(cx.listener(
                    move |this, _, _, cx| {
                        this.craft_lab_ui.depth = 2;
                        if let Some(ref txt) = last_raw {
                            let _ = this.cmd_tx.send(WebCmd::SolveCraftText {
                                text: txt.clone(),
                                depth: 2,
                            });
                        }
                        cx.notify();
                    },
                )))
                .child(seg_btn("cl-d3", "D3", depth != 2).on_click(cx.listener(
                    move |this, _, _, cx| {
                        this.craft_lab_ui.depth = 3;
                        if let Some(ref txt) = last_raw_d3 {
                            let _ = this.cmd_tx.send(WebCmd::SolveCraftText {
                                text: txt.clone(),
                                depth: 3,
                            });
                        }
                        cx.notify();
                    },
                ))),
        )
        .child(status_pill(&mkt_lbl, Some(mkt_dot), mkt_fg, mkt_bg, mkt_bdr));

    if let Some(ref rep) = craft_snap.report
        && poe2_merchant::live_surface::is_live_surface_supported(&rep.slot_key)
    {
        let warm_slot = rep.slot_key.clone();
        let warm_toast = format!("Warming {} surface in background…", rep.slot_key);
        left = left.child(
            poe_btn("cl-warm-surface")
                .px(px(8.0))
                .py(px(3.0))
                .text_size(px(10.5))
                .border_color(rgb(0x285c6b))
                .text_color(rgb(CYAN))
                .on_click(cx.listener(move |this, _, _, cx| {
                    let _ = this.cmd_tx.send(WebCmd::WarmCraftSurface {
                        slot_key: warm_slot.clone(),
                    });
                    this.show_toast(warm_toast.clone(), CYAN);
                    cx.notify();
                }))
                .child("Warm"),
        );
    }

    // Center: Currency Rate Pill (1 [Div] = X [Chaos] · Y [Exalt])
    let rate_pill = div()
        .px(px(10.0))
        .py(px(4.0))
        .rounded_full()
        .bg(rgb(RECESS_BG))
        .border_1()
        .border_color(rgb(BORDER))
        .flex()
        .items_center()
        .gap(px(6.0))
        .text_size(px(11.5))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(3.0))
                .font_family("Consolas")
                .font_weight(FontWeight::BOLD)
                .text_color(rgb(GOLD_HI))
                .child("1")
                .child(app.icon_raw("Divine Orb", 15.0)),
        )
        .child(div().text_color(rgb(DIM)).child("="))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(3.0))
                .font_family("Consolas")
                .text_color(rgb(TEXT_SOFT))
                .child(format!("{cpd:.0}"))
                .child(app.icon_raw("Chaos Orb", 15.0)),
        )
        .child(div().text_color(rgb(DIM)).child("·"))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(3.0))
                .font_family("Consolas")
                .text_color(rgb(TEXT_SOFT))
                .child(format!("{epd:.0}"))
                .child(app.icon_raw("Exalted Orb", 15.0)),
        );

    // Right: Honest Comp / Surface Staleness Badge + 1-Click Live Trade2 Comps button
    let mut right = div().flex().items_center().gap(px(8.0));
    if let Some(ref rep) = craft_snap.report {
        let is_stale_or_gbdt = !craft_snap.surface_used
            || craft_snap
                .surface_age_secs
                .is_some_and(|a| a > poe2_merchant::live_surface::LIVE_SURFACE_STALE_WARN_SECS)
            || craft_snap.live_comps_count == 0;
        let is_low = rep.comp_confidence == CompConfidence::Low || is_stale_or_gbdt;
        let btn_lbl = if craft_snap.live_comps_loading {
            "Fetching Comps…"
        } else if is_low {
            "▲ Live Trade2 Comps"
        } else {
            "Live Trade2 Comps"
        };
        let mut live_btn = poe_btn("cl-live-comps")
            .on_click(cx.listener(|this, _, _, cx| {
                let _ = this
                    .cmd_tx
                    .send(WebCmd::FetchCraftLiveComps { no_cache: false });
                this.show_toast("Fetching live Trade2 comps…", GOLD);
                cx.notify();
            }))
            .child(btn_lbl);
        if is_low {
            live_btn = live_btn
                .border_color(rgb(AMBER))
                .text_color(rgb(AMBER));
        }
        right = right.child(live_btn);

        let brief_text = format_craft_brief_clipboard(rep, cpd);
        right = right.child(
            poe_btn("cl-copy-brief")
                .on_click(cx.listener(move |this, _, _, cx| {
                    cx.write_to_clipboard(ClipboardItem::new_string(brief_text.clone()));
                    this.show_toast("Copied craft brief to clipboard", GREEN);
                    cx.notify();
                }))
                .child("Copy Brief"),
        );
    }

    bar = bar.child(left).child(rate_pill).child(right);
    bar
}

/// Left Column of Option 2 ("Wraeclast Altar"): Authentic PoE2 Rare Item Card.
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

    // Header Plaque (Dark-Gold Serif, gleaming antique-gold highlight on Jackpot items)
    let header_plaque = div()
        .w_full()
        .px(px(16.0))
        .py(px(10.0))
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
                        .text_size(px(16.0))
                        .font_weight(FontWeight::BOLD)
                        .text_color(rgb(if is_jackpot { 0xffe89e } else { GOLD_HI }))
                        .child(title),
                )
                .when(is_jackpot, |d| {
                    d.child(
                        badge_chip("★ JACKPOT", 0xffe89e, 0x3b2a0b, 0xffd466).shadow(vec![
                            BoxShadow {
                                color: rgba(0xffd46655).into(),
                                offset: point(px(0.0), px(0.0)),
                                blur_radius: px(8.0),
                                spread_radius: px(0.0),
                            },
                        ]),
                    )
                }),
        )
        .when(!report.item_name.is_empty(), |d| {
            d.child(
                div()
                    .font_family("Georgia")
                    .text_size(px(12.5))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(rgb(GOLD))
                    .child(base_up),
            )
        });

    // Muted Stat Summary + Visual P/S Pips
    let mut stat_chips = div()
        .w_full()
        .flex()
        .flex_wrap()
        .items_center()
        .justify_center()
        .gap(px(8.0))
        .text_size(px(11.5))
        .text_color(rgb(MUTED));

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
            &format!("ES {} (proj)", report.projected_es_greater),
            POE_MOD,
        ));
        let top_ev_d = report
            .ranked_lines
            .first()
            .map_or(report.current_value_d, |m| m.ev_d);
        if (report.current_value_d >= 3.0 || top_ev_d >= 5.0)
            && let Some(tip) = poe2_core::models::detect_es_cliff_tip(
                report.projected_es_greater,
                report.projected_es_perfect,
                report.quality,
                report.corrupted,
            )
        {
            stat_chips = stat_chips.child(badge_chip(
                &format!("ES CLIFF · {tip}"),
                0xa8f7ff,
                0x0b2733,
                CYAN,
            ));
        }
    } else if report.total_dps > 0.0 {
        stat_chips = stat_chips.child(meta_tag(
            &format!("DPS {:.0}", report.total_dps),
            GOLD_HI,
        ));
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

    // Visual P ■■□  S ■■■ pips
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
    let p_filled = report
        .visual_slots
        .prefixes
        .iter()
        .take(p_cap)
        .filter(|s| !s.empty)
        .count();
    let s_filled = report
        .visual_slots
        .suffixes
        .iter()
        .take(s_cap)
        .filter(|s| !s.empty)
        .count();
    let pips_row = div()
        .flex()
        .items_center()
        .justify_center()
        .gap(px(14.0))
        .child(render_ps_pips("P", p_filled, p_cap, selected_move, true))
        .child(render_ps_pips("S", s_filled, s_cap, selected_move, false));

    // Clean PoE2 `#8888ff` Mod List (Normal compact note, Magic 1P/1S, Rare P1–P3 / S1–S3)
    let mut mod_list = div().w_full().flex().flex_col().gap(px(4.0));
    if is_normal {
        mod_list = mod_list.child(
            div()
                .w_full()
                .px(px(12.0))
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
                        .font_family("Consolas")
                        .text_size(px(11.5))
                        .font_weight(FontWeight::BOLD)
                        .text_color(rgb(CYAN))
                        .child("NORMAL BASE · TRANSMUTE / ALCH"),
                )
                .child(
                    div()
                        .text_size(px(11.0))
                        .text_color(rgb(MUTED))
                        .child("Clean white base — upgrade via Orb of Transmutation or Alchemy."),
                ),
        );
    } else {
        mod_list = mod_list.child(section_kicker(if is_magic {
            "PREFIX (MAGIC 1P)"
        } else {
            "PREFIXES"
        }));
        for (idx, slot) in report.visual_slots.prefixes.iter().take(p_cap).enumerate() {
            mod_list = mod_list.child(render_mod_row(
                &format!("P{}", idx + 1),
                slot,
                true,
                selected_move,
            ));
        }
        mod_list = mod_list.child(div().h(px(6.0)));
        mod_list = mod_list.child(section_kicker(if is_magic {
            "SUFFIX (MAGIC 1S)"
        } else {
            "SUFFIXES"
        }));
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
        .gap(px(10.0))
        .child(stat_chips)
        .child(pips_row)
        .child(gold_hairline())
        .child(mod_list);

    if !report.warnings.is_empty() {
        let mut warn_box = div()
            .w_full()
            .flex()
            .flex_col()
            .gap(px(5.0))
            .pt(px(4.0));
        for w in report.warnings.iter().take(4) {
            let is_danger = w.contains("DO NOT") || w.contains("WARN") || w.contains("Sanctified");
            let (bg, bdr, col) = if is_danger {
                (rgba(0xb92a2a22), rgba(0xd6454588), 0xffb4b4)
            } else {
                (rgba(0xc8aa6e18), rgba(0xc8aa6e66), GOLD_HI)
            };
            warn_box = warn_box.child(
                div()
                    .w_full()
                    .px(px(9.0))
                    .py(px(5.0))
                    .rounded(px(4.0))
                    .bg(bg)
                    .border_1()
                    .border_color(bdr)
                    .text_size(px(11.0))
                    .text_color(rgb(col))
                    .child(w.clone()),
            );
        }
        body = body.child(warn_box);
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

fn render_ps_pips(
    label: &str,
    filled: usize,
    max_slots: usize,
    selected_move: Option<&RankedMove>,
    is_prefix: bool,
) -> Div {
    let target_side_match = selected_move.is_some_and(|m| {
        m.target_slot_id.split('+').any(|part| {
            let p = part.trim();
            if is_prefix {
                p.starts_with('P') || p.starts_with('p') || p.eq_ignore_ascii_case("RAND_P")
            } else {
                p.starts_with('S') || p.starts_with('s') || p.eq_ignore_ascii_case("RAND_S")
            }
        })
    });
    let is_fill = selected_move.is_some_and(|m| m.target_mode == "add" || m.target_mode == "fill");

    let mut row = div()
        .flex()
        .items_center()
        .gap(px(4.0))
        .child(
            div()
                .font_family("Consolas")
                .text_size(px(10.5))
                .font_weight(FontWeight::BOLD)
                .text_color(rgb(MUTED))
                .child(label.to_string()),
        );
    for i in 0..max_slots {
        let is_f = i < filled;
        let is_next_fill = target_side_match && is_fill && i == filled;
        let is_strip = target_side_match && !is_fill && i + 1 == filled;
        let (bg, bdr) = if is_next_fill {
            (CYAN, CYAN)
        } else if is_strip {
            (RED, RED)
        } else if is_f {
            (GOLD, GOLD)
        } else {
            (RECESS_BG, 0x3b3124)
        };
        row = row.child(
            div()
                .size(px(8.0))
                .rounded(px(1.5))
                .bg(rgb(bg))
                .border_1()
                .border_color(rgb(bdr)),
        );
    }
    row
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
        .py(px(6.0))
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
                .gap(px(7.0))
                .child(
                    div()
                        .flex_shrink_0()
                        .w(px(20.0))
                        .font_family("Consolas")
                        .text_size(px(10.5))
                        .font_weight(FontWeight::BOLD)
                        .text_color(rgb(DIM))
                        .child(slot_tag.to_string()),
                )
                .child(
                    div()
                        .flex_shrink_0()
                        .px(px(5.0))
                        .py(px(1.0))
                        .rounded(px(3.0))
                        .bg(rgb(RECESS_BG))
                        .border_1()
                        .border_color(rgb(0x3a3022))
                        .font_family("Consolas")
                        .text_size(px(10.0))
                        .font_weight(FontWeight::BOLD)
                        .text_color(rgb(tier_col))
                        .child(tier_lbl),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .font_family("Georgia")
                        .text_size(px(12.5))
                        .text_color(rgb(text_col))
                        .child(display_text),
                ),
        );

    let mut rhs = div().flex_shrink_0().flex().items_center().gap(px(5.0));
    if !slot.empty && slot.ilvl > 0 {
        rhs = rhs.child(
            div()
                .font_family("Consolas")
                .text_size(px(10.0))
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

/// Right Column of Option 2 ("Wraeclast Altar"): Dark-Iron Currency Pedestal.
fn render_currency_pedestal_right(
    app: &LedgerApp,
    report: &SolveReport,
    selected_idx: usize,
    selected_move: Option<&RankedMove>,
    cpd: f64,
    cx: &mut Context<LedgerApp>,
) -> Div {
    let mut col = div()
        .w(px(370.0))
        .flex_shrink_0()
        .p(px(16.0))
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
    if let Some(m) = selected_move {
        let is_stop = m.kind.eq_ignore_ascii_case("stop") || m.action == "STOP";
        let (omen_names, curr_name) =
            poe2_core::icons::resolve_move_icon_stack(&m.action, &m.short_name, &m.kind);
        let compact_sockets = omen_names.len() >= 2;

        // Pedestal Title (crimson LOCKED banner when item is Sanctified/Corrupted/Mirrored/Unique)
        col = col.child(
            div()
                .w_full()
                .flex()
                .items_center()
                .justify_between()
                .child(if let Some(ref reason) = lock_reason {
                    badge_chip(&format!("{reason} · LOCKED"), 0xffb4b4, 0x361217, RED)
                } else {
                    section_kicker(&format!("OPTIMAL MOVE #{}", selected_idx + 1))
                })
                .child(
                    div()
                        .font_family("Consolas")
                        .text_size(px(10.5))
                        .text_color(rgb(DIM))
                        .child(format!("{:.0}ms", report.elapsed_ms)),
                ),
        );

        // Large Bevelled PoE2 Icon Socket(s): [Omen1] + [Omen2] + [Currency]
        let mut sockets = div()
            .w_full()
            .py(px(4.0))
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

        // Concise Move Name under sockets (plus 2x Forgemark / Echo YES-NO / Multi-Omen callout)
        let move_display = if let Some(ref reason) = lock_reason {
            format!("{reason} · LOCKED")
        } else {
            m.short_name.replace("2x ", "2× ")
        };
        let mut title_block = div()
            .w_full()
            .flex()
            .flex_col()
            .items_center()
            .gap(px(4.0))
            .child(
                div()
                    .font_family("Georgia")
                    .text_size(px(13.5))
                    .font_weight(FontWeight::BOLD)
                    .text_color(rgb(if lock_reason.is_some() {
                        RED
                    } else if is_stop {
                        if report.vendor_for_gold { AMBER } else { GOLD_HI }
                    } else {
                        GOLD_HI
                    }))
                    .child(move_display),
            );

        if matches!(m.kind.as_str(), "HIDE_2X_P" | "HIDE_2X_S") {
            let slots_1b = poe2_craft_solver::format_target_slot_1based(&m.target_slot_id);
            let sub = if slots_1b.is_empty() {
                "Stack 2 Veils · Reveal After Both".to_string()
            } else {
                format!("{slots_1b} · Reveal After Both")
            };
            title_block = title_block.child(badge_chip(&sub, GOLD_HI, 0x261d0e, GOLD_BORDER));
        } else if omen_names.len() >= 2 {
            let stack_txt: Vec<String> = omen_names
                .iter()
                .take(2)
                .map(|n| short_currency_label(n))
                .collect();
            title_block = title_block.child(badge_chip(
                &format!("STACK: {}", stack_txt.join(" + ")),
                0xd9a6ff,
                0x1b1026,
                PURPLE,
            ));
        }

        // Explicit ECHO: YES / NO callout when both UNVEIL_ECHO and UNVEIL_NO_ECHO are ranked
        let m_echo = report.ranked_lines.iter().find(|r| r.kind == "UNVEIL_ECHO");
        let m_no = report.ranked_lines.iter().find(|r| r.kind == "UNVEIL_NO_ECHO");
        if let (Some(me), Some(mn)) = (m_echo, m_no) {
            let delta = me.ev_d - mn.ev_d;
            if delta > 1e-4 {
                title_block = title_block.child(badge_chip(
                    &format!("ECHO BEFORE WELL: YES ({})", fmt_craft_delta(delta, cpd)),
                    GREEN,
                    0x0c2b1e,
                    GREEN,
                ));
            } else {
                title_block = title_block.child(badge_chip(
                    &format!("ECHO: NO ({})", fmt_craft_delta(delta, cpd)),
                    AMBER,
                    0x241b0c,
                    AMBER,
                ));
            }
        }

        col = col.child(title_block);

        col = col.child(gold_hairline());

        // 2×2 Numeric KPI Grid: NET | EV / COST | LIST (with inline Divine/Chaos orb icons)
        let net_str = fmt_craft_delta(m.gain_d, cpd);
        let ev_str = fmt_craft_value(m.ev_d, cpd);
        let cost_str = fmt_craft_value(m.cost_d, cpd);
        let list_label = if is_stop { "LIST" } else { "AS-IS" };
        let list_d = report.current_value_d;
        let list_str = poe2_merchant::format_listable_price(list_d, cpd);
        let net_col = if m.gain_d >= 0.0 { GREEN } else { RED };

        let kpi_grid = div()
            .w_full()
            .flex()
            .flex_col()
            .gap(px(8.0))
            .child(
                div()
                    .w_full()
                    .flex()
                    .gap(px(8.0))
                    .child(kpi_tile(
                        app,
                        "NET",
                        &net_str,
                        net_col,
                        if m.gain_d > 0.0 { 0x0b1d16 } else { RECESS_BG },
                        if m.gain_d > 0.0 { 0x246b50 } else { BORDER },
                    ))
                    .child(kpi_tile(
                        app,
                        "EV",
                        &ev_str,
                        GOLD_HI,
                        RECESS_BG,
                        BORDER,
                    )),
            )
            .child(
                div()
                    .w_full()
                    .flex()
                    .gap(px(8.0))
                    .child(kpi_tile(
                        app,
                        "COST",
                        &cost_str,
                        TEXT_SOFT,
                        RECESS_BG,
                        BORDER,
                    ))
                    .child(kpi_tile(
                        app,
                        list_label,
                        &list_str,
                        GOLD_HI,
                        0x1a150e,
                        GOLD_BORDER,
                    )),
            );

        col = col.child(kpi_grid);
    }

    // Compact Icon-First #1 / #2 / #3 Ranked Move Selector Cards
    if !report.ranked_lines.is_empty() {
        col = col.child(gold_hairline());
        col = col.child(section_kicker("RANKED MOVES"));
        let mut list = div().w_full().flex().flex_col().gap(px(6.0));
        for (idx, mv) in report.ranked_lines.iter().take(4).enumerate() {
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
                                    .child(mv.short_name.clone()),
                            ),
                    )
                    .child(
                        div()
                            .flex_shrink_0()
                            .child(value_with_orb(app, &val_str, val_col, 12.0, 14.0)),
                    ),
            );
        }
        col = col.child(list);
    }

    col
}

fn format_gpui_market_badge(
    craft_snap: &CraftLabSnapshot,
) -> (String, u32, u32, u32, u32) {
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
            let hrs = (age as f64 / 3600.0).max(6.1);
            return (
                format!("STALE {hrs:.1}h · {}c", craft_snap.live_comps_count),
                RED,
                RED,
                0x2b1214,
                0x8a2f34,
            );
        }
        if craft_snap.live_comps_count == 0 {
            return (
                "LIVE 0m · Extrap".to_string(),
                AMBER,
                AMBER,
                0x241b0c,
                0x664e22,
            );
        }
        let range = match (craft_snap.live_comps_min_d, craft_snap.live_comps_max_d) {
            (Some(mn), Some(mx)) if mn.is_finite() && mx.is_finite() && mx > 0.0 => {
                let s_mn = fmt_d(mn);
                let s_mx = fmt_d(mx);
                if s_mn == s_mx {
                    format!("{s_mn}d")
                } else {
                    format!("{s_mn}–{s_mx}d")
                }
            }
            _ => {
                let age_m = craft_snap.surface_age_secs.unwrap_or(0) / 60;
                format!("{age_m}m")
            }
        };
        return (
            format!("LIVE {}c · {range}", craft_snap.live_comps_count),
            GREEN,
            GREEN,
            0x0d2219,
            0x1f5940,
        );
    }
    (
        "EST · No Live Surface".to_string(),
        AMBER,
        AMBER,
        0x241b0c,
        0x664e22,
    )
}

fn pedestal_socket(app: &LedgerApp, item_name: &str, is_omen: bool, compact: bool) -> Div {
    let (bg, bdr, lbl_col) = if is_omen {
        (0x160e1c, PURPLE, 0xd9a6ff)
    } else {
        (0x16120d, GOLD, GOLD_HI)
    };
    let box_sz = if compact { 48.0 } else { 60.0 };
    let icon_sz = if compact { 36.0 } else { 44.0 };
    let max_lbl_w = if compact { 82.0 } else { 110.0 };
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
                .text_size(px(if compact { 9.5 } else { 10.0 }))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(rgb(lbl_col))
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

fn kpi_tile(
    app: &LedgerApp,
    label: &str,
    value: &str,
    val_col: u32,
    bg_hex: u32,
    bdr_hex: u32,
) -> Div {
    div()
        .flex_1()
        .min_w_0()
        .px(px(10.0))
        .py(px(8.0))
        .rounded(px(5.0))
        .bg(rgb(bg_hex))
        .border_1()
        .border_color(rgb(bdr_hex))
        .flex()
        .flex_col()
        .gap(px(3.0))
        .child(
            div()
                .font_family("Consolas")
                .text_size(px(9.5))
                .font_weight(FontWeight::BOLD)
                .text_color(rgb(MUTED))
                .child(label.to_string()),
        )
        .child(value_with_orb(app, value, val_col, 15.0, 16.0))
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
                        .text_size(px(12.0))
                        .text_color(rgb(GOLD_HI))
                        .child("Querying GGG Trade2 (status: securable)…"),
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
                        .text_size(px(12.0))
                        .text_color(rgb(RED))
                        .child(format!("Live Comps error: {err}")),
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
                .child(section_kicker("LIVE TRADE2 COMPS"))
                .child(status_pill(
                    &format!("{} comps ({} total)", res.comp_count, res.total_matches),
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
                        .child(div().text_size(px(11.0)).text_color(rgb(MUTED)).child("Floor"))
                        .child(value_with_orb(app, &floor_str, GOLD_HI, 12.0, 14.0)),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(4.0))
                        .child(div().text_size(px(11.0)).text_color(rgb(MUTED)).child("Med"))
                        .child(value_with_orb(app, &med_str, GREEN, 12.0, 14.0)),
                ),
        );

    let mut actions = div().flex().items_center().gap(px(6.0));
    if !trade_url.is_empty() {
        actions = actions.child(
            poe_btn("cl-comps-open-url")
                .on_click(cx.listener(move |this, _, _, cx| {
                    let _ = crate::build_worker::open_url_in_browser(&trade_url);
                    this.show_toast("Opened Trade2 comps in browser", GOLD);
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
            .child("Force Fresh"),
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
                .py(px(4.0))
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
                        .text_size(px(11.5))
                        .text_color(rgb(TEXT_SOFT))
                        .child(stats),
                )
                .child(
                    div()
                        .flex_shrink_0()
                        .font_family("Consolas")
                        .text_size(px(11.5))
                        .font_weight(FontWeight::BOLD)
                        .text_color(rgb(GOLD_HI))
                        .child(listing.price_label.clone()),
                ),
        );
    }

    div().flex().flex_col().gap(px(6.0)).child(hdr).child(rows)
}

fn render_compact_analytics(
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

    // Top Outcome Branches for selected move (using shared `OutcomeBranch` builder)
    if let Some(m) = selected_move {
        let branches = poe2_merchant::build_outcome_branches(m, report.current_value_d);
        if !branches.is_empty() {
            let hdr_label = if branches.len() > 1 {
                "OUTCOMES"
            } else {
                "TOP OUTCOMES"
            };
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
                .child(section_kicker(hdr_label));

            for b in branches.iter().take(6) {
                let p_pct = format!("{:>3.0}%", (b.prob * 100.0).min(100.0));
                let ev_s = fmt_craft_value(b.ev_d, cpd);
                let ev_col = if b.is_hit { GREEN } else { AMBER };
                let next_str = if b.next_steps.is_empty() {
                    "Sell As-Is".to_string()
                } else {
                    b.next_steps.join(" -> ")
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
                                                .w(px(36.0))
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
                                .child(value_with_orb(app, &ev_s, ev_col, 11.5, 13.0)),
                        )
                        .child(
                            div()
                                .w_full()
                                .min_w_0()
                                .pl(px(42.0))
                                .text_size(px(10.5))
                                .text_color(rgb(CYAN))
                                .child(format!("Next: {next_str}")),
                        ),
                );
            }
            row = row.child(out_card);
        }
    }

    // MDP Risk Summary + Attribution Chips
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
            .gap(px(8.0));

        if let Some(ref mdp) = report.mdp {
            right_card = right_card.child(render_mdp_compact(app, mdp, cpd));
        }
        if !report.eval_attribution.is_empty() {
            right_card = right_card.child(render_attr_chips(&report.eval_attribution, cpd));
        }
        row = row.child(right_card);
    }

    row
}

fn render_mdp_compact(app: &LedgerApp, mdp: &MdpSummary, cpd: f64) -> Div {
    let r = &mdp.rollout;
    div()
        .flex()
        .flex_col()
        .gap(px(5.0))
        .child(section_kicker("MDP RISK PROFILE"))
        .child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap(px(10.0))
                .text_size(px(11.5))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(4.0))
                        .child(div().text_color(rgb(MUTED)).child("p10"))
                        .child(value_with_orb(app, &fmt_craft_value(r.p10_net_d, cpd), AMBER, 11.5, 13.0)),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(4.0))
                        .child(div().text_color(rgb(MUTED)).child("p50"))
                        .child(value_with_orb(app, &fmt_craft_value(r.p50_net_d, cpd), GOLD_HI, 11.5, 13.0)),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(4.0))
                        .child(div().text_color(rgb(MUTED)).child("p90"))
                        .child(value_with_orb(app, &fmt_craft_value(r.p90_net_d, cpd), GREEN, 11.5, 13.0)),
                )
                .child(
                    div()
                        .font_family("Consolas")
                        .text_size(px(11.0))
                        .text_color(rgb(TEXT_SOFT))
                        .child(format!("30d+ {:.0}%", r.pct_hit_30d)),
                ),
        )
}

fn render_attr_chips(attrs: &[PriceAttr], cpd: f64) -> Div {
    let mut chips = div().flex().flex_wrap().gap(px(6.0));
    for a in attrs.iter().take(6) {
        let delta = fmt_craft_delta(a.delta_d, cpd);
        let col = if a.delta_d >= 0.0 { GREEN } else { RED };
        chips = chips.child(
            div()
                .px(px(7.0))
                .py(px(2.5))
                .rounded(px(4.0))
                .bg(rgb(RECESS_BG))
                .border_1()
                .border_color(rgb(0x2d261d))
                .flex()
                .items_center()
                .gap(px(5.0))
                .text_size(px(11.0))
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
        .gap(px(4.0))
        .child(section_kicker("PRICE DRIVERS"))
        .child(chips)
}

fn render_empty_state(
    app: &LedgerApp,
    craft_snap: &CraftLabSnapshot,
    depth: u8,
    cx: &mut Context<LedgerApp>,
) -> Div {
    div()
        .w_full()
        .py(px(48.0))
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
                .text_size(px(18.0))
                .font_weight(FontWeight::BOLD)
                .text_color(rgb(GOLD_HI))
                .child("WRAECLAST ALTAR"),
        )
        .child(
            div()
                .text_size(px(12.5))
                .text_color(rgb(MUTED))
                .child("Press Ctrl+C on any item in PoE2 to evaluate."),
        )
        .child(
            poe_primary_btn(
                "cl-empty-solve",
                if craft_snap.solving {
                    "Solving…"
                } else {
                    "Read Clipboard & Solve"
                },
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                let _ = this.cmd_tx.send(WebCmd::SolveCraftClipboard { depth });
                this.show_toast("Reading clipboard & solving…", GOLD);
                cx.notify();
            })),
        )
}

fn render_history_strip(
    app: &LedgerApp,
    history: &[CraftHistoryEntry],
    depth: u8,
    cpd: f64,
    cx: &mut Context<LedgerApp>,
) -> Div {
    let mut rows = div().w_full().flex().flex_col().gap(px(4.0));
    for (idx, entry) in history.iter().take(12).enumerate() {
        let raw_clone = entry.raw_text.clone();
        let ev_str = poe2_merchant::format_listable_price(entry.best_ev_d, cpd);
        rows = rows.child(
            div()
                .id(("cl-hist-row", idx))
                .w_full()
                .min_w_0()
                .px(px(10.0))
                .py(px(6.0))
                .rounded(px(4.0))
                .cursor_pointer()
                .bg(rgb(0x100e12))
                .border_1()
                .border_color(rgb(0x251f17))
                .hover(|s| s.border_color(rgb(GOLD_BORDER)))
                .on_click(cx.listener(move |this, _, _, cx| {
                    let _ = this.cmd_tx.send(WebCmd::SolveCraftText {
                        text: raw_clone.clone(),
                        depth,
                    });
                    cx.notify();
                }))
                .flex()
                .items_center()
                .justify_between()
                .gap(px(10.0))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .items_center()
                        .gap(px(8.0))
                        .child(meta_tag(&entry.slot_key, GOLD))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .font_family("Georgia")
                                .text_size(px(12.0))
                                .text_color(rgb(TEXT))
                                .child(entry.item_title.clone()),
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
                                .text_size(px(11.5))
                                .text_color(rgb(MUTED))
                                .child(entry.best_action.clone()),
                        )
                        .child(value_with_orb(app, &ev_str, GOLD_HI, 11.5, 13.0)),
                ),
        );
    }

    div()
        .w_full()
        .p(px(12.0))
        .rounded(px(6.0))
        .bg(rgb(STONE_BOT))
        .border_1()
        .border_color(rgb(BORDER))
        .flex()
        .flex_col()
        .gap(px(8.0))
        .child(section_kicker("RECENT ITEMS"))
        .child(rows)
}

// ----------------------------------------------------------------------------- UI Primitives

fn gold_hairline() -> Div {
    div()
        .w_full()
        .h(px(1.0))
        .bg(rgba(0xc8aa6e55))
}

fn section_kicker(text: &str) -> Div {
    div()
        .font_family("Consolas")
        .text_size(px(10.0))
        .font_weight(FontWeight::BOLD)
        .text_color(rgb(GOLD))
        .child(text.to_string())
}

fn meta_tag(text: &str, col: u32) -> Div {
    div()
        .flex_shrink_0()
        .px(px(6.5))
        .py(px(2.0))
        .rounded(px(3.5))
        .bg(rgb(0x151318))
        .border_1()
        .border_color(rgb(0x342a1d))
        .font_family("Consolas")
        .text_size(px(10.5))
        .text_color(rgb(col))
        .child(text.to_string())
}

fn badge_chip(text: &str, fg: u32, bg: u32, bdr: u32) -> Div {
    div()
        .px(px(5.5))
        .py(px(1.5))
        .rounded(px(3.0))
        .bg(rgb(bg))
        .border_1()
        .border_color(rgb(bdr))
        .font_family("Consolas")
        .text_size(px(9.5))
        .font_weight(FontWeight::BOLD)
        .text_color(rgb(fg))
        .child(text.to_string())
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
        .px(px(9.0))
        .py(px(3.5))
        .rounded(px(3.0))
        .cursor_pointer()
        .border_1()
        .text_size(px(11.0))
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
        .px(px(10.0))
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
        .text_size(px(11.5))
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
                .text_size(px(11.0))
                .text_color(rgb(fg))
                .child(text.to_string()),
        )
}

#[allow(dead_code)]
fn _unused_any_element(_: AnyElement) {}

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
            }],
            mdp: None,
            listed_ask_div: None,
            listed_ask_label: None,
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
}
