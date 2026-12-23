//! Native GPUI (`gpui 0.2.2`) **Craft Playbook** sub-view extracted from `gpui_merchant.rs`.
//!
//! Renders the curated PoE2 1.0 crafting playbook with 3-category filter pills
//! (`All | 1. High-End | 2. Profit | 3. Rescue`, or fallback `All | GO | TRAP`),
//! color-coded category/verdict badges, wrapping `.w_full().min_w_0()` strategy steps,
//! direct `Buy Base ↗` / `Exit Comps ↗` Trade2 buttons, and clean expand/collapse cards.

#![cfg(windows)]

use crate::gpui_app::LedgerApp;
use crate::gpui_primitives::{
    AMBER, BLUE, BORDER, CARD_BOT, CARD_TOP, GOLD, GOLD_HI, GREEN, MUTED, RECESS_BG, RED_BRIGHT,
    TEXT, TEXT_SOFT, poe_card, poe_seg, seg_btn, shortcut_hint_strip, status_pill, trade_link_btn,
};
use gpui::{
    Context, Div, FontWeight, div, linear_color_stop, linear_gradient, prelude::*, px, rgb, rgba,
};
use poe2_merchant::{PlaybookFilter, PlaybookStrategy, StrategyVerdict};

pub(crate) fn render_playbook_view(app: &mut LedgerApp, cx: &mut Context<LedgerApp>) -> Div {
    let strategies: Vec<PlaybookStrategy> = app.merchant_ui.strategies().to_vec();
    if strategies.is_empty() {
        return poe_card().py(px(34.0)).px(px(28.0)).child(
            div()
                .text_size(px(13.0))
                .text_color(rgb(MUTED))
                .child("No craft playbook loaded."),
        );
    }

    let filter = app.merchant_ui.playbook_filter;
    let expanded_id = app.merchant_ui.expanded_strategy_id.clone();

    let total_cnt = strategies.len();
    let go_cnt = strategies.iter().filter(|s| s.is_go()).count();
    let trap_cnt = strategies.iter().filter(|s| s.is_trap()).count();
    let he_cnt = strategies
        .iter()
        .filter(|s| s.category.eq_ignore_ascii_case("high_end"))
        .count();
    let pr_cnt = strategies
        .iter()
        .filter(|s| s.category.eq_ignore_ascii_case("profit"))
        .count();
    let re_cnt = strategies
        .iter()
        .filter(|s| s.category.eq_ignore_ascii_case("rescue"))
        .count();
    let has_style_cats = he_cnt > 0 || pr_cnt > 0 || re_cnt > 0;

    let filtered: Vec<&PlaybookStrategy> = strategies
        .iter()
        .filter(|s| s.matches_filter(filter))
        .collect();

    let seg_buttons = if has_style_cats {
        poe_seg()
            .child(
                seg_btn(
                    "pb-f-all",
                    &format!("All ({total_cnt})"),
                    filter == PlaybookFilter::All,
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    this.merchant_ui.playbook_filter = PlaybookFilter::All;
                    cx.notify();
                })),
            )
            .child(
                seg_btn(
                    "pb-f-highend",
                    &format!("1. High-End ({he_cnt})"),
                    filter == PlaybookFilter::HighEnd,
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    this.merchant_ui.playbook_filter = PlaybookFilter::HighEnd;
                    cx.notify();
                })),
            )
            .child(
                seg_btn(
                    "pb-f-profit",
                    &format!("2. Profit ({pr_cnt})"),
                    filter == PlaybookFilter::Profit,
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    this.merchant_ui.playbook_filter = PlaybookFilter::Profit;
                    cx.notify();
                })),
            )
            .child(
                seg_btn(
                    "pb-f-rescue",
                    &format!("3. Rescue ({re_cnt})"),
                    filter == PlaybookFilter::Rescue,
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    this.merchant_ui.playbook_filter = PlaybookFilter::Rescue;
                    cx.notify();
                })),
            )
    } else {
        poe_seg()
            .child(
                seg_btn(
                    "pb-f-all",
                    &format!("All ({total_cnt})"),
                    filter == PlaybookFilter::All,
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    this.merchant_ui.playbook_filter = PlaybookFilter::All;
                    cx.notify();
                })),
            )
            .child(
                seg_btn(
                    "pb-f-go",
                    &format!("GO ({go_cnt})"),
                    filter == PlaybookFilter::Go,
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    this.merchant_ui.playbook_filter = PlaybookFilter::Go;
                    cx.notify();
                })),
            )
            .child(
                seg_btn(
                    "pb-f-trap",
                    &format!("TRAP ({trap_cnt})"),
                    filter == PlaybookFilter::Trap,
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    this.merchant_ui.playbook_filter = PlaybookFilter::Trap;
                    cx.notify();
                })),
            )
    };

    let filter_bar = div()
        .w_full()
        .min_w_0()
        .flex()
        .items_center()
        .justify_between()
        .gap(px(10.0))
        .child(seg_buttons);

    let mut cards = div().w_full().min_w_0().flex().flex_col().gap(px(10.0));
    for (idx, strat) in filtered.iter().enumerate() {
        let key_id = strat.effective_id(idx);
        let is_expanded = expanded_id.as_deref() == Some(key_id.as_str());
        let (badge_lbl, v_col, v_bdr) = playbook_badge_style(strat);

        let ev_str = strat
            .ev_div
            .map(|ev| format!("{ev:+.2}d EV"))
            .unwrap_or_else(|| "—".to_string());
        let ev_col = match strat.ev_div {
            Some(ev) if ev > 0.0 => GREEN,
            Some(ev) if ev < 0.0 => RED_BRIGHT,
            _ => MUTED,
        };
        let toggle_key = key_id.clone();

        let mut card = div()
            .w_full()
            .min_w_0()
            .overflow_hidden()
            .bg(linear_gradient(
                180.0,
                linear_color_stop(rgb(CARD_TOP), 0.0),
                linear_color_stop(rgb(CARD_BOT), 1.0),
            ))
            .border_1()
            .border_color(rgb(if is_expanded { GOLD } else { v_bdr }))
            .rounded(px(6.0))
            .flex()
            .flex_col();

        card = card.child(
            div()
                .id(("pb-card-hdr", idx))
                .w_full()
                .min_w_0()
                .px(px(14.0))
                .pt(px(12.0))
                .pb(px(10.0))
                .cursor_pointer()
                .flex()
                .flex_col()
                .gap(px(6.0))
                .hover(|s| s.bg(rgba(0xffffff05)))
                .on_click(cx.listener(move |this, _, _, cx| {
                    if this.merchant_ui.expanded_strategy_id.as_deref() == Some(toggle_key.as_str())
                    {
                        this.merchant_ui.expanded_strategy_id = None;
                    } else {
                        this.merchant_ui.expanded_strategy_id = Some(toggle_key.clone());
                    }
                    cx.notify();
                }))
                .child(
                    div()
                        .w_full()
                        .min_w_0()
                        .flex()
                        .flex_wrap()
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
                                .child(
                                    div()
                                        .flex_shrink_0()
                                        .px(px(7.5))
                                        .py(px(2.0))
                                        .rounded(px(4.0))
                                        .bg(rgba((v_col << 8) | 0x26))
                                        .border_1()
                                        .border_color(rgb(v_col))
                                        .text_size(px(11.5))
                                        .font_weight(FontWeight::BOLD)
                                        .text_color(rgb(v_col))
                                        .child(badge_lbl),
                                )
                                .when(!strat.slot.is_empty(), |d| {
                                    d.child(status_pill(
                                        &strat.slot,
                                        None,
                                        GOLD_HI,
                                        0x201a11,
                                        0x5c4a2e,
                                    ))
                                })
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .font_family("Georgia")
                                        .text_size(px(14.5))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(rgb(TEXT))
                                        .truncate()
                                        .child(strat.title.clone()),
                                ),
                        )
                        .child(
                            div()
                                .flex_shrink_0()
                                .flex()
                                .items_center()
                                .gap(px(6.0))
                                .child(app.icon_raw("Divine Orb", 17.0))
                                .child(
                                    div()
                                        .font_family("Consolas")
                                        .text_size(px(14.5))
                                        .font_weight(FontWeight::BOLD)
                                        .text_color(rgb(ev_col))
                                        .child(ev_str),
                                )
                                .child(
                                    div()
                                        .text_size(px(11.5))
                                        .text_color(rgb(MUTED))
                                        .child(if is_expanded { "▴" } else { "▾" }),
                                ),
                        ),
                ),
        );

        let buy_url = strat.buy_url.trim().to_string();
        let exit_url = strat.exit_url.trim().to_string();
        let has_metrics = !strat.roi_pct.is_empty()
            || !strat.cost_per_attempt.is_empty()
            || !strat.bankroll_rec.is_empty();
        let has_links = !buy_url.is_empty() || !exit_url.is_empty();
        if has_metrics || has_links {
            let mut metric_row = div()
                .w_full()
                .min_w_0()
                .px(px(14.0))
                .py(px(8.0))
                .border_t_1()
                .border_color(rgba(0x32291e99))
                .bg(rgba(0x0d0b09aa))
                .flex()
                .flex_wrap()
                .items_center()
                .justify_between()
                .gap(px(10.0));

            let metrics_left = div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap(px(14.0))
                .text_size(px(12.0))
                .when(!strat.roi_pct.is_empty(), |d| {
                    d.child(kv_inline("ROI:", &strat.roi_pct, ev_col))
                })
                .when(!strat.cost_per_attempt.is_empty(), |d| {
                    d.child(kv_inline("Cost:", &strat.cost_per_attempt, TEXT_SOFT))
                })
                .when(!strat.bankroll_rec.is_empty(), |d| {
                    d.child(kv_inline("Bankroll:", &strat.bankroll_rec, GOLD))
                });
            metric_row = metric_row.child(metrics_left);

            if has_links {
                let mut links_right = div()
                    .flex_shrink_0()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(px(8.0));
                if !buy_url.is_empty() {
                    let url = buy_url.clone();
                    links_right = links_right.child(
                        trade_link_btn(("pb-buy-url", idx), "Buy Base ↗", GOLD_HI, 0x261e12, GOLD)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                let _ = crate::build_worker::open_url_in_browser(&url);
                                this.show_toast("Opened Buy Base Trade2 search", GOLD);
                                cx.notify();
                            })),
                    );
                }
                if !exit_url.is_empty() {
                    let url = exit_url.clone();
                    links_right = links_right.child(
                        trade_link_btn(
                            ("pb-exit-url", idx),
                            "Exit Comps ↗",
                            GREEN,
                            0x132417,
                            0x2c663a,
                        )
                        .on_click(cx.listener(move |this, _, _, cx| {
                            let _ = crate::build_worker::open_url_in_browser(&url);
                            this.show_toast("Opened Exit Comps Trade2 search", GREEN);
                            cx.notify();
                        })),
                    );
                }
                metric_row = metric_row.child(links_right);
            }
            card = card.child(metric_row);
        }

        if is_expanded {
            let mut details = div()
                .w_full()
                .min_w_0()
                .px(px(14.0))
                .py(px(12.0))
                .border_t_1()
                .border_color(rgb(BORDER))
                .bg(rgb(RECESS_BG))
                .flex()
                .flex_col()
                .gap(px(8.0));
            if !strat.odds_label.is_empty() {
                details = details.child(
                    div()
                        .w_full()
                        .min_w_0()
                        .text_size(px(12.0))
                        .text_color(rgb(BLUE))
                        .child(format!("Odds: {}", strat.odds_label)),
                );
            }
            if !strat.decision_tree.is_empty() {
                for step in &strat.decision_tree {
                    let text = if starts_with_numbered_prefix(step) {
                        step.clone()
                    } else {
                        format!("• {step}")
                    };
                    details = details.child(
                        div()
                            .w_full()
                            .min_w_0()
                            .pl(px(8.0))
                            .text_size(px(12.0))
                            .text_color(rgb(TEXT))
                            .child(text),
                    );
                }
            }
            if !strat.pitfalls.is_empty() {
                details = details.child(
                    div()
                        .w_full()
                        .min_w_0()
                        .px(px(10.0))
                        .py(px(7.0))
                        .rounded(px(4.0))
                        .bg(rgba(0xf0b94a16))
                        .border_1()
                        .border_color(rgba(0xf0b94a50))
                        .text_size(px(12.0))
                        .text_color(rgb(AMBER))
                        .child(format!("Pitfalls: {}", strat.pitfalls)),
                );
            }
            card = card.child(details);
        }

        cards = cards.child(card);
    }

    div()
        .w_full()
        .min_w_0()
        .flex()
        .flex_col()
        .gap(px(12.0))
        .child(
            poe_card()
                .w_full()
                .min_w_0()
                .py(px(10.0))
                .px(px(14.0))
                .child(filter_bar),
        )
        .child(cards)
        .child(shortcut_hint_strip(&[
            ("T", "Open Trade2 Comps"),
            ("R", "Refresh"),
            ("1–5", "Tabs"),
        ]))
}

pub(crate) fn playbook_badge_style(strat: &PlaybookStrategy) -> (String, u32, u32) {
    if strat.category.eq_ignore_ascii_case("high_end") {
        ("HIGH-END".to_string(), AMBER, 0x6b5220)
    } else if strat.category.eq_ignore_ascii_case("profit") {
        ("PROFIT".to_string(), GREEN, 0x2c663a)
    } else if strat.category.eq_ignore_ascii_case("rescue") {
        ("RESCUE".to_string(), BLUE, 0x2a4e6e)
    } else {
        let verdict = strat.parsed_verdict();
        let verdict_up = strat.verdict.trim().to_ascii_uppercase();
        let (col, bdr) = match verdict {
            StrategyVerdict::Go => (GREEN, 0x2c663a),
            StrategyVerdict::Trap => (RED_BRIGHT, 0x6e2a28),
            StrategyVerdict::Watch | StrategyVerdict::Other => (AMBER, 0x5c4620),
        };
        let lbl = if verdict_up.is_empty() {
            "NOTE".to_string()
        } else {
            verdict_up
        };
        (lbl, col, bdr)
    }
}

pub(crate) fn starts_with_numbered_prefix(s: &str) -> bool {
    let t = s.trim_start();
    let mut chars = t.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    if !first.is_ascii_digit() {
        return false;
    }
    for c in chars {
        if c == '.' {
            return true;
        }
        if !c.is_ascii_digit() {
            return false;
        }
    }
    false
}

fn kv_inline(label: &str, value: &str, value_col: u32) -> Div {
    div()
        .flex_shrink_0()
        .flex()
        .items_baseline()
        .gap(px(5.0))
        .child(
            div()
                .flex_shrink_0()
                .whitespace_nowrap()
                .text_size(px(12.0))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(rgb(MUTED))
                .child(label.to_string()),
        )
        .child(
            div()
                .flex_shrink_0()
                .whitespace_nowrap()
                .text_size(px(12.0))
                .text_color(rgb(value_col))
                .child(value.to_string()),
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbered_prefix_detection_and_category_badges_work() {
        assert!(starts_with_numbered_prefix("1. Buy i82 base"));
        assert!(starts_with_numbered_prefix("  12. Reveal both veils"));
        assert!(!starts_with_numbered_prefix("Buy i82 base"));
        assert!(!starts_with_numbered_prefix(""));

        let mut strat = PlaybookStrategy {
            category: "high_end".into(),
            ..Default::default()
        };
        assert_eq!(playbook_badge_style(&strat).0, "HIGH-END");
        strat.category = "profit".into();
        assert_eq!(playbook_badge_style(&strat).0, "PROFIT");
        strat.category = "rescue".into();
        assert_eq!(playbook_badge_style(&strat).0, "RESCUE");
        strat.category.clear();
        strat.verdict = "trap".into();
        assert_eq!(playbook_badge_style(&strat).0, "TRAP");
    }
}
