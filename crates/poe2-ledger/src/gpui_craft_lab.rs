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
    AnyElement, BoxShadow, Context, Div, ElementId, FontWeight, SharedString, Stateful, div,
    linear_color_stop, linear_gradient, point, prelude::*, px, rgb, rgba,
};
use poe2_craft_solver::{
    CompConfidence, MdpSummary, PriceAttr, RankedMove, SolveReport, VisualModSlot,
};
use poe2_merchant::{
    BriefCompSummary, LiveCompsResult, NEON_MODEL_FAST, NEON_MODEL_LOW, NEON_MODEL_MEDIUM,
    NeonJudgeResult,
};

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

        // Inline Live Trade2 Comps Strip (when loading / errored / populated / from Neon brief)
        let brief_as_is = craft_snap
            .neon_brief
            .as_ref()
            .and_then(|b| b.as_is_comps.as_ref());
        if craft_snap.live_comps_loading
            || craft_snap.live_comps_error.is_some()
            || craft_snap.live_comps.is_some()
            || brief_as_is.is_some()
        {
            root = root.child(render_live_comps_strip(app, &craft_snap, cpd, cx));
        }

        // Option 2 Two-Column "Wraeclast Altar": Left PoE2 Item Card | Right Currency Pedestal
        root = root.child(
            div()
                .w_full()
                .min_w_0()
                .rounded(px(6.0))
                .bg(rgb(OBSIDIAN))
                .border_1()
                .border_color(rgb(GOLD_BORDER))
                .shadow(vec![BoxShadow {
                    color: rgba(0x00000080).into(),
                    offset: point(px(0.0), px(8.0)),
                    blur_radius: px(24.0),
                    spread_radius: px(0.0),
                }])
                .flex()
                .flex_row()
                .overflow_hidden()
                .child(render_item_card_left(report, selected_move))
                .child(render_currency_pedestal_right(
                    app,
                    &craft_snap,
                    report,
                    clamped_idx,
                    selected_move,
                    cpd,
                    cx,
                )),
        );

        // Compact secondary analytics row (Top Outcomes + MDP Risk + Attribution)
        let has_outcomes = selected_move.is_some_and(|m| !m.outcomes.is_empty());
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

    // Left: Solve CTA + Depth toggle + GBDT dot
    let left = div()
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
        .child(status_pill(
            &if craft_snap.gbdt_loaded {
                format!("GBDT {}s", craft_snap.gbdt_slots)
            } else {
                "Fallback".to_string()
            },
            Some(if craft_snap.gbdt_loaded { GREEN } else { AMBER }),
            TEXT_SOFT,
            0x111014,
            0x2d261d,
        ));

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

    // Right: Neon Auto toggle + Low/Med selector + Ask Neon + Flag + Comp badge + Live Trade2 Comps
    let mut right = div().flex().flex_wrap().items_center().gap(px(8.0));

    let neon_auto_on = craft_snap.neon_auto;
    let mut auto_btn = poe_btn("cl-neon-auto")
        .on_click(cx.listener(move |this, _, _, cx| {
            let next = !neon_auto_on;
            let _ = this.cmd_tx.send(WebCmd::SetNeonAuto(next));
            this.show_toast(
                if next {
                    "Neon Auto: ON (auto-judges on Ctrl+C)"
                } else {
                    "Neon Auto: OFF (manual Ask Neon)"
                },
                if next { CYAN } else { MUTED },
            );
            cx.notify();
        }))
        .child(if neon_auto_on {
            "Neon Auto: ON"
        } else {
            "Neon Auto: OFF"
        });
    if neon_auto_on {
        auto_btn = auto_btn
            .bg(rgb(0x0c2128))
            .border_color(rgb(CYAN))
            .text_color(rgb(CYAN));
    }
    right = right.child(auto_btn);

    let is_fast = craft_snap.neon_model == NEON_MODEL_FAST;
    let is_med = craft_snap.neon_model == NEON_MODEL_MEDIUM;
    let is_low = !is_fast && !is_med;
    right = right.child(
        poe_seg()
            .child(
                seg_btn("cl-neon-fast", "Fast", is_fast).on_click(cx.listener(|this, _, _, cx| {
                    let _ = this
                        .cmd_tx
                        .send(WebCmd::SetNeonModel(NEON_MODEL_FAST.to_string()));
                    this.show_toast("Judge model: gemini-4-hydrogen-low (~3.3s)", CYAN);
                    cx.notify();
                })),
            )
            .child(
                seg_btn("cl-neon-low", "Low", is_low).on_click(cx.listener(|this, _, _, cx| {
                    let _ = this
                        .cmd_tx
                        .send(WebCmd::SetNeonModel(NEON_MODEL_LOW.to_string()));
                    this.show_toast("Judge model: gemini-4-neon-low (default)", CYAN);
                    cx.notify();
                })),
            )
            .child(
                seg_btn("cl-neon-med", "Med", is_med).on_click(cx.listener(|this, _, _, cx| {
                    let _ = this
                        .cmd_tx
                        .send(WebCmd::SetNeonModel(NEON_MODEL_MEDIUM.to_string()));
                    this.show_toast("Judge model: gemini-4-neon-medium", CYAN);
                    cx.notify();
                })),
            ),
    );

    if let Some(ref rep) = craft_snap.report {
        let ask_lbl = if craft_snap.neon_loading {
            "Asking Neon…"
        } else {
            "Ask Neon"
        };
        let mut ask_btn = poe_btn("cl-ask-neon")
            .on_click(cx.listener(|this, _, _, cx| {
                let _ = this.cmd_tx.send(WebCmd::AskNeonJudge { no_cache: true });
                this.show_toast("Asking Gemini Neon…", CYAN);
                cx.notify();
            }))
            .child(ask_lbl);
        if craft_snap.neon_loading {
            ask_btn = ask_btn.border_color(rgb(CYAN)).text_color(rgb(CYAN));
        }
        right = right.child(ask_btn);

        if craft_snap.neon_verdict.is_some() {
            if craft_snap.neon_flagged {
                right = right.child(status_pill(
                    "Flagged for daily recalibration",
                    Some(AMBER),
                    AMBER,
                    0x241b0c,
                    0x664e22,
                ));
            } else {
                right = right.child(
                    poe_btn("cl-neon-flag")
                        .on_click(cx.listener(|this, _, _, cx| {
                            let _ = this.cmd_tx.send(WebCmd::FlagNeonVerdict {
                                note: "Flagged from Craft Lab UI".to_string(),
                            });
                            this.show_toast("Flagged for daily recalibration", AMBER);
                            cx.notify();
                        }))
                        .child("👎 Flag"),
                );
            }
        }

        let (lbl, dot, fg, bg, bdr) = match rep.comp_confidence {
            CompConfidence::High => (
                format!("HIGH COMP · {}", rep.local_k_comps),
                GREEN,
                GREEN,
                0x0d2219,
                0x1f5940,
            ),
            CompConfidence::Medium => (
                format!("MED COMP · {}", rep.local_k_comps),
                AMBER,
                AMBER,
                0x241b0c,
                0x664e22,
            ),
            CompConfidence::Low => (
                format!("LOW COMP · {}", rep.local_k_comps),
                RED,
                AMBER,
                0x2b160c,
                0x8a4d22,
            ),
        };
        right = right.child(status_pill(&lbl, Some(dot), fg, bg, bdr));

        let is_low = rep.comp_confidence == CompConfidence::Low;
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
    }

    bar = bar.child(left).child(rate_pill).child(right);
    bar
}

/// Left Column of Option 2 ("Wraeclast Altar"): Authentic PoE2 Rare Item Card.
fn render_item_card_left(report: &SolveReport, selected_move: Option<&RankedMove>) -> Div {
    let title = if report.item_name.is_empty() {
        report.base_type.to_ascii_uppercase()
    } else {
        report.item_name.to_ascii_uppercase()
    };
    let base_up = report.base_type.to_ascii_uppercase();

    // Header Plaque (Dark-Gold Serif)
    let header_plaque = div()
        .w_full()
        .px(px(16.0))
        .py(px(10.0))
        .bg(linear_gradient(
            180.0,
            linear_color_stop(rgb(0x302414), 0.0),
            linear_color_stop(rgb(0x16110b), 1.0),
        ))
        .border_b_1()
        .border_color(rgb(GOLD_BORDER))
        .flex()
        .flex_col()
        .items_center()
        .gap(px(2.0))
        .child(
            div()
                .font_family("Georgia")
                .text_size(px(16.0))
                .font_weight(FontWeight::BOLD)
                .text_color(rgb(GOLD_HI))
                .child(title),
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
    } else if report.total_dps > 0.0 {
        stat_chips = stat_chips.child(meta_tag(
            &format!("DPS {:.0}", report.total_dps),
            GOLD_HI,
        ));
    }
    if report.corrupted {
        stat_chips = stat_chips.child(meta_tag("CORRUPTED", RED));
    }

    // Visual P ■■□  S ■■■ pips
    let p_filled = report
        .visual_slots
        .prefixes
        .iter()
        .filter(|s| !s.empty)
        .count();
    let s_filled = report
        .visual_slots
        .suffixes
        .iter()
        .filter(|s| !s.empty)
        .count();
    let pips_row = div()
        .flex()
        .items_center()
        .justify_center()
        .gap(px(14.0))
        .child(render_ps_pips(
            "P",
            p_filled,
            report.visual_slots.prefixes.len().clamp(1, 3),
            selected_move,
            true,
        ))
        .child(render_ps_pips(
            "S",
            s_filled,
            report.visual_slots.suffixes.len().clamp(1, 3),
            selected_move,
            false,
        ));

    // Clean PoE2 `#8888ff` Mod List (P1–P3 / S1–S3)
    let mut mod_list = div().w_full().flex().flex_col().gap(px(4.0));
    mod_list = mod_list.child(section_kicker("PREFIXES"));
    for (idx, slot) in report.visual_slots.prefixes.iter().enumerate() {
        mod_list = mod_list.child(render_mod_row(
            &format!("P{}", idx + 1),
            slot,
            true,
            selected_move,
        ));
    }
    mod_list = mod_list.child(div().h(px(6.0)));
    mod_list = mod_list.child(section_kicker("SUFFIXES"));
    for (idx, slot) in report.visual_slots.suffixes.iter().enumerate() {
        mod_list = mod_list.child(render_mod_row(
            &format!("S{}", idx + 1),
            slot,
            false,
            selected_move,
        ));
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
        .child(
            div()
                .w_full()
                .p(px(16.0))
                .flex()
                .flex_col()
                .gap(px(10.0))
                .child(stat_chips)
                .child(pips_row)
                .child(gold_hairline())
                .child(mod_list),
        )
}

fn render_ps_pips(
    label: &str,
    filled: usize,
    max_slots: usize,
    selected_move: Option<&RankedMove>,
    is_prefix: bool,
) -> Div {
    let target_side_match = selected_move.is_some_and(|m| {
        if is_prefix {
            m.target_slot_id.starts_with('P') || m.target_slot_id.starts_with('p')
        } else {
            m.target_slot_id.starts_with('S') || m.target_slot_id.starts_with('s')
        }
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
    let is_target_slot = selected_move.is_some_and(|m| {
        if !m.target_slot_id.is_empty() && m.target_slot_id.eq_ignore_ascii_case(&slot.id) {
            return true;
        }
        let side_ok = if is_prefix {
            m.target_slot_id.starts_with('P') || m.target_slot_id.starts_with('p')
        } else {
            m.target_slot_id.starts_with('S') || m.target_slot_id.starts_with('s')
        };
        if !side_ok {
            return false;
        }
        if slot.empty {
            m.target_mode == "add" || m.target_mode == "fill"
        } else if !m.target_mod_text.is_empty() {
            slot.text.eq_ignore_ascii_case(&m.target_mod_text)
        } else {
            false
        }
    });
    let is_fill = is_target_slot && slot.empty;
    let is_strip = is_target_slot && !slot.empty;

    let (row_bg, row_bdr) = if is_fill {
        (rgba(0x2e98b926), rgb(CYAN))
    } else if is_strip {
        (rgba(0xb92a2a2e), rgb(RED))
    } else if slot.empty {
        (rgba(0x0f0e13cc), rgb(0x2a231b))
    } else {
        (rgba(0x131118dd), rgb(0x262018))
    };

    let text_col = if is_fill {
        CYAN
    } else if is_strip {
        0xffa8a8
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
    if is_fill {
        rhs = rhs.child(badge_chip("+ FILL", CYAN, 0x0d262e, CYAN));
    } else if is_strip {
        rhs = rhs.child(badge_chip("TARGET", RED, 0x361217, RED));
    }
    row = row.child(rhs);
    row
}

/// Right Column of Option 2 ("Wraeclast Altar"): Dark-Iron Currency Pedestal.
fn render_currency_pedestal_right(
    app: &LedgerApp,
    craft_snap: &CraftLabSnapshot,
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

    // Neon loading or non-blocking fallback notice
    if craft_snap.neon_loading {
        col = col.child(status_pill(
            "Asking Gemini Neon… (showing Offline Est.)",
            Some(CYAN),
            CYAN,
            0x0c2128,
            0x245d6d,
        ));
    } else if craft_snap.neon_error.is_some() && craft_snap.neon_verdict.is_none() {
        col = col.child(status_pill(
            "Neon unavailable — showing live comps + legal moves",
            Some(AMBER),
            MUTED,
            0x18130d,
            0x4a3922,
        ));
    }

    if let Some(ref neon_res) = craft_snap.neon_verdict
        && selected_idx == 0
    {
        col = col.child(render_neon_verdict_pedestal(app, neon_res));
    } else if let Some(m) = selected_move {
        let is_stop = m.kind == "stop" || m.action == "STOP";
        let (omen_name, curr_name) =
            poe2_core::icons::resolve_move_icon_names(&m.action, &m.short_name, &m.kind);

        // Pedestal Title (explicitly tagged Offline Est. when Neon isn't active)
        let title_kicker = if craft_snap.neon_verdict.is_none() {
            format!("OFFLINE EST. · MOVE #{}", selected_idx + 1)
        } else {
            format!("OFFLINE MOVE #{}", selected_idx + 1)
        };
        col = col.child(
            div()
                .w_full()
                .flex()
                .items_center()
                .justify_between()
                .child(section_kicker(&title_kicker))
                .child(
                    div()
                        .font_family("Consolas")
                        .text_size(px(10.5))
                        .text_color(rgb(DIM))
                        .child(format!("{:.0}ms", report.elapsed_ms)),
                ),
        );

        // Large Bevelled PoE2 Icon Socket(s): [Omen] + [Currency]
        let mut sockets = div()
            .w_full()
            .py(px(4.0))
            .flex()
            .items_center()
            .justify_center()
            .gap(px(10.0));

        if let Some(ref on) = omen_name {
            sockets = sockets
                .child(pedestal_socket(app, on, true))
                .child(
                    div()
                        .font_family("Georgia")
                        .text_size(px(18.0))
                        .text_color(rgb(GOLD))
                        .child("+"),
                );
        }
        let curr_lbl = curr_name.as_deref().unwrap_or("Divine Orb");
        sockets = sockets.child(pedestal_socket(app, curr_lbl, false));

        col = col.child(sockets);

        // Concise Move Name under sockets
        col = col.child(
            div()
                .w_full()
                .flex()
                .justify_center()
                .child(
                    div()
                        .font_family("Georgia")
                        .text_size(px(13.5))
                        .font_weight(FontWeight::BOLD)
                        .text_color(rgb(if is_stop {
                            if report.vendor_for_gold { AMBER } else { GOLD_HI }
                        } else {
                            GOLD_HI
                        }))
                        .child(m.short_name.clone()),
                ),
        );

        col = col.child(gold_hairline());

        // 2×2 Numeric KPI Grid: NET | EV / COST | LIST (with inline Divine/Chaos orb icons)
        let net_str = fmt_craft_delta(m.gain_d, cpd);
        let ev_str = fmt_craft_value(m.ev_d, cpd);
        let cost_str = fmt_craft_value(m.cost_d, cpd);
        let list_d = if is_stop { report.current_value_d } else { m.ev_d };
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
                        "LIST",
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
            let is_stop = mv.kind == "stop" || mv.action == "STOP";
            let (omen_name, curr_name) =
                poe2_core::icons::resolve_move_icon_names(&mv.action, &mv.short_name, &mv.kind);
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
            if let Some(ref on) = omen_name {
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

fn pedestal_socket(app: &LedgerApp, item_name: &str, is_omen: bool) -> Div {
    let (bg, bdr, lbl_col) = if is_omen {
        (0x160e1c, PURPLE, 0xd9a6ff)
    } else {
        (0x16120d, GOLD, GOLD_HI)
    };
    div()
        .flex()
        .flex_col()
        .items_center()
        .gap(px(4.0))
        .child(
            div()
                .size(px(60.0))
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
                .child(app.icon_raw(item_name, 44.0)),
        )
        .child(
            div()
                .max_w(px(110.0))
                .text_size(px(10.0))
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
    } else if let Some(ref brief) = craft_snap.neon_brief
        && let Some(ref as_is) = brief.as_is_comps
    {
        card = card.child(render_brief_comps_body(
            app,
            as_is,
            brief.outcome_comps.as_ref(),
            cpd,
            cx,
        ));
    }
    card
}

fn render_neon_verdict_pedestal(app: &LedgerApp, res: &NeonJudgeResult) -> Div {
    let v = &res.verdict;
    let (v_fg, v_bg, v_bdr) = match v.verdict.as_str() {
        "CRAFT" | "WHITTLE" => (GREEN, 0x0d2219, 0x1f5940),
        "VENDOR" => (AMBER, 0x241b0c, 0x664e22),
        "HOLD" => (CYAN, 0x0c2128, 0x245d6d),
        _ => (GOLD_HI, 0x21190d, GOLD_BORDER),
    };
    let conf_col = match v.confidence.as_str() {
        "HIGH" => GREEN,
        "MEDIUM" => AMBER,
        _ => RED,
    };
    let timing_lbl = if res.from_cache {
        "0ms cached".to_string()
    } else {
        format!("{:.1}s", res.latency_ms as f64 / 1000.0)
    };
    let model_short = if res.model.ends_with("medium") {
        "Neon Med"
    } else {
        "Neon Low"
    };

    let (fb_omen, fb_curr) = poe2_core::icons::resolve_move_icon_names(
        &v.recommended_move,
        &v.recommended_move,
        if v.is_craft_action() { "craft" } else { "stop" },
    );
    let omen_name = v.omen.clone().or(fb_omen);
    let curr_name = v
        .currency
        .clone()
        .or(fb_curr)
        .unwrap_or_else(|| {
            if v.list_price.ends_with('d') {
                "Divine Orb".to_string()
            } else {
                "Chaos Orb".to_string()
            }
        });

    let mut box_col = div().w_full().flex().flex_col().gap(px(10.0));

    // Header: NEON VERDICT pill + confidence/timing
    box_col = box_col.child(
        div()
            .w_full()
            .flex()
            .items_center()
            .justify_between()
            .gap(px(6.0))
            .child(status_pill(
                &format!("NEON VERDICT · {}", v.verdict),
                Some(v_fg),
                v_fg,
                v_bg,
                v_bdr,
            ))
            .child(status_pill(
                &format!("{} · {} · {}", v.confidence, model_short, timing_lbl),
                Some(conf_col),
                TEXT_SOFT,
                RECESS_BG,
                BORDER,
            )),
    );

    // Official PoE2 [Omen] + [Currency] WebP icon sockets
    let mut sockets = div()
        .w_full()
        .py(px(4.0))
        .flex()
        .items_center()
        .justify_center()
        .gap(px(10.0));
    if let Some(ref on) = omen_name {
        sockets = sockets.child(pedestal_socket(app, on, true)).child(
            div()
                .font_family("Georgia")
                .text_size(px(18.0))
                .text_color(rgb(GOLD))
                .child("+"),
        );
    }
    sockets = sockets.child(pedestal_socket(app, &curr_name, false));
    box_col = box_col.child(sockets);

    // Recommended Move Name
    box_col = box_col.child(
        div()
            .w_full()
            .flex()
            .justify_center()
            .child(
                div()
                    .font_family("Georgia")
                    .text_size(px(14.0))
                    .font_weight(FontWeight::BOLD)
                    .text_color(rgb(v_fg))
                    .child(v.recommended_move.clone()),
            ),
    );

    // Integer LIST & optional EXIT buyouts with Divine/Chaos orb icons
    let mut buyout_row = div()
        .w_full()
        .flex()
        .gap(px(8.0))
        .child(kpi_tile(
            app,
            "LIST",
            &v.list_price,
            GOLD_HI,
            0x1a150e,
            GOLD_BORDER,
        ));
    if let Some(ref exit_p) = v.target_exit {
        buyout_row = buyout_row.child(kpi_tile(
            app,
            "EXIT",
            exit_p,
            GREEN,
            0x0b1d16,
            0x246b50,
        ));
    }
    box_col = box_col.child(buyout_row);

    // Concise 1-line reason + live comps summary
    if !v.reason.is_empty() {
        box_col = box_col.child(
            div()
                .w_full()
                .px(px(10.0))
                .py(px(7.0))
                .rounded(px(4.0))
                .bg(rgb(RECESS_BG))
                .border_1()
                .border_color(rgb(0x28363e))
                .text_size(px(11.5))
                .text_color(rgb(TEXT))
                .child(v.reason.clone()),
        );
    }
    if !v.live_comps_summary.is_empty() {
        box_col = box_col.child(
            div()
                .w_full()
                .text_size(px(10.5))
                .text_color(rgb(MUTED))
                .child(format!("Comps: {}", v.live_comps_summary)),
        );
    }

    box_col
}

fn render_brief_comps_body(
    app: &LedgerApp,
    as_is: &BriefCompSummary,
    outcome: Option<&BriefCompSummary>,
    cpd: f64,
    cx: &mut Context<LedgerApp>,
) -> Div {
    let floor_str = as_is
        .floor_div
        .map(|d| fmt_craft_value(d, cpd))
        .unwrap_or_else(|| "—".to_string());
    let med_str = as_is
        .median_div
        .map(|d| fmt_craft_value(d, cpd))
        .unwrap_or_else(|| "—".to_string());
    let trade_url = as_is.trade_url.clone();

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
                .child(section_kicker("LIVE TRADE2 COMPS (BRIEF)"))
                .child(status_pill(
                    &format!("{} comps ({} total)", as_is.comp_count, as_is.total_matches),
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
            poe_btn("cl-brief-comps-url")
                .on_click(cx.listener(move |this, _, _, cx| {
                    let _ = crate::build_worker::open_url_in_browser(&trade_url);
                    this.show_toast("Opened Trade2 comps in browser", GOLD);
                    cx.notify();
                }))
                .child("Open Trade2 ↗"),
        );
    }
    hdr = hdr.child(actions);

    let mut body = div().flex().flex_col().gap(px(5.0)).child(hdr);
    for l in as_is.listings.iter().take(4) {
        let stats = if l.key_stats.is_empty() {
            format!("{} (i{})", l.base_type, l.ilvl)
        } else {
            l.key_stats.clone()
        };
        let age = if l.age_label.is_empty() {
            String::new()
        } else {
            format!(" · {}", l.age_label)
        };
        body = body.child(
            div()
                .w_full()
                .min_w_0()
                .px(px(8.0))
                .py(px(3.5))
                .rounded(px(4.0))
                .bg(rgb(RECESS_BG))
                .flex()
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_size(px(11.0))
                        .text_color(rgb(TEXT_SOFT))
                        .child(format!("{stats}{age}")),
                )
                .child(
                    div()
                        .flex_shrink_0()
                        .font_family("Consolas")
                        .text_size(px(11.0))
                        .font_weight(FontWeight::BOLD)
                        .text_color(rgb(GOLD_HI))
                        .child(l.price_label.clone()),
                ),
        );
    }
    if let Some(oc) = outcome {
        let oc_floor = oc
            .floor_div
            .map(|d| fmt_craft_value(d, cpd))
            .unwrap_or_else(|| "—".to_string());
        let oc_med = oc
            .median_div
            .map(|d| fmt_craft_value(d, cpd))
            .unwrap_or_else(|| "—".to_string());
        body = body.child(
            div()
                .text_size(px(11.0))
                .text_color(rgb(CYAN))
                .child(format!(
                    "Post-Craft ({}): n={} · Floor {} · Med {}",
                    oc.move_tested.as_deref().unwrap_or("Outcome"),
                    oc.total_matches,
                    oc_floor,
                    oc_med
                )),
        );
    }
    body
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

    // Top Outcome Branches for selected move
    if let Some(m) = selected_move
        && !m.outcomes.is_empty()
    {
        let mut out_card = div()
            .flex_1()
            .min_w(px(280.0))
            .p(px(12.0))
            .rounded(px(6.0))
            .bg(rgb(0x100e12))
            .border_1()
            .border_color(rgb(BORDER))
            .flex()
            .flex_col()
            .gap(px(6.0))
            .child(section_kicker("TOP OUTCOMES"));

        for o in m.outcomes.iter().take(4) {
            let p_pct = format!("{:.1}%", o.prob * 100.0);
            let ev_s = fmt_craft_value(o.ev_from_here_d, cpd);
            out_card = out_card.child(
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
                                    .w(px(40.0))
                                    .font_family("Consolas")
                                    .text_color(rgb(GOLD))
                                    .child(p_pct),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .text_color(rgb(TEXT_SOFT))
                                    .child(o.label.clone()),
                            ),
                    )
                    .child(value_with_orb(app, &ev_s, GREEN, 11.5, 13.0)),
            );
        }
        row = row.child(out_card);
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
}
