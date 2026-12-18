//! Stash / Ledger tab for `PoE2 Crafting Bench` (`gpui 0.2.2`).
//!
//! Extracted from `gpui_app.rs` — owns Stash Value Over Time spline card,
//! Value Breakdown donut card, Snapshot Details table, filters, and rows.

#![cfg(windows)]

use crate::gpui_app::{
    AMBER, BORDER, CARD_2, DIM, GOLD, GOLD_HI, GREEN, LedgerApp, MUTED, RECESS_BG, RED, TEXT,
    TEXT_SOFT, card_heading, col_sort_btn, poe_btn, poe_card, poe_seg, resolve_tier_index,
    seg_btn, status_pill, tier_filter_pill,
};
use crate::gpui_charts::{
    DonutSlice, SplinePoint, build_donut_slices, build_uniform_x_ticks, donut_hit_slice,
    render_donut_ring_chart, render_eye_icon, render_spline_area_chart, spline_hit_index,
};
use crate::theme_presets::{
    DONUT_PALETTE, fmt_comma_int, fmt_div, fmt_div_signed, fmt_qty, parse_hex_u32,
};
use chrono::{Duration as ChronoDuration, Local, Utc};
use gpui::{
    Context, Div, FontWeight, KeyDownEvent, MouseButton, MouseDownEvent, MouseMoveEvent, Window,
    div, prelude::*, px, rgb, rgba,
};
use poe2_core::state::{HudTier, PricedItemCount};
use std::collections::HashMap;
use std::rc::Rc;

// Strict shared column widths for Snapshot Details (header == every row)
const COL_STASH_W: f32 = 152.0;
const COL_QTY_W: f32 = 76.0;
const COL_UNIT_W: f32 = 108.0;
const COL_TOTAL_W: f32 = 120.0;
const COL_MUTE_W: f32 = 46.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum StashViewMode {
    List,
    Stashes,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum StashSortCol {
    Total,
    Unit,
    Qty,
    Name,
    Stash,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ChartRange {
    All,
    Day,
    SixHours,
    OneHour,
}

impl LedgerApp {
    pub(crate) fn render_stash_tab(&self, window: &Window, cx: &mut Context<Self>) -> Div {
        let tiers = self.snap.theme.effective_tiers();
        let mut tabs_sorted: Vec<(&String, &poe2_core::state::StashTabState)> =
            self.snap.state.stash.iter().collect();
        tabs_sorted.sort_by(|a, b| b.1.total_div.total_cmp(&a.1.total_div));

        // Assign stable PoE2 muted jewel color per non-empty tab
        let mut tab_colors: HashMap<String, u32> = HashMap::new();
        let mut donut_input: Vec<(String, f64, u32)> = Vec::new();
        let mut all_rows: Vec<(String, PricedItemCount)> = Vec::new();
        let mut grand_unmuted_div = 0.0f64;

        let mut color_idx = 0usize;
        for (kind, tab_state) in &tabs_sorted {
            let mut t_unmuted = 0.0f64;
            for item in &tab_state.items {
                if !self.muted_items.contains(&((*kind).clone(), item.name.clone())) {
                    t_unmuted += item.total_div;
                }
                all_rows.push(((*kind).clone(), item.clone()));
            }
            grand_unmuted_div += t_unmuted;
            let col = DONUT_PALETTE[color_idx % DONUT_PALETTE.len()];
            tab_colors.insert((*kind).clone(), col);
            if t_unmuted > 1e-6 {
                donut_input.push(((*kind).clone(), t_unmuted, col));
                color_idx += 1;
            }
        }
        let slices = build_donut_slices(&donut_input);

        // 1. Top 2-column chart grid (1.06fr Spline | 0.94fr Donut)
        let spline_card = self.render_spline_card(grand_unmuted_div, cx);
        let donut_card = self.render_donut_card(slices, grand_unmuted_div, cx);
        let top_grid = div()
            .flex()
            .gap(px(16.0))
            .child(div().flex_grow().min_w_0().w(px(540.0)).child(spline_card))
            .child(div().flex_grow().min_w_0().w(px(480.0)).child(donut_card));

        // 2. Snapshot Details table
        let details_card = self.render_snapshot_details(all_rows, &tab_colors, &tiers, window, cx);

        div()
            .flex()
            .flex_col()
            .gap(px(16.0))
            .child(top_grid)
            .child(details_card)
    }

    fn render_spline_card(&self, current_total: f64, cx: &mut Context<Self>) -> Div {
        let now = Utc::now();
        let cutoff = match self.chart_range {
            ChartRange::All => None,
            ChartRange::Day => Some(now - ChronoDuration::hours(24)),
            ChartRange::SixHours => Some(now - ChronoDuration::hours(6)),
            ChartRange::OneHour => Some(now - ChronoDuration::hours(1)),
        };

        let raw_pts: Vec<(chrono::DateTime<Utc>, f64)> = self
            .snap
            .history
            .iter()
            .filter(|p| cutoff.is_none_or(|c| p.timestamp >= c))
            .map(|p| (p.timestamp, p.total_div))
            .collect();

        let (spline_pts, x_ticks) = build_spline_points_and_ticks(&raw_pts, self.chart_range);
        let (delta_div, delta_pct) = if raw_pts.len() >= 2 {
            let first = raw_pts.first().unwrap().1;
            let last = raw_pts.last().unwrap().1;
            let d = last - first;
            let pct = if first.abs() > 1e-6 {
                (d / first) * 100.0
            } else {
                0.0
            };
            (Some(d), Some(pct))
        } else {
            (None, None)
        };

        let ex_equiv = if self.snap.ex_per_div > 0.0 {
            format!(
                "≈ {} ex",
                fmt_comma_int((current_total * self.snap.ex_per_div).round() as i64)
            )
        } else {
            String::new()
        };

        let ranges = [
            (ChartRange::All, "All"),
            (ChartRange::Day, "24h"),
            (ChartRange::SixHours, "6h"),
            (ChartRange::OneHour, "1h"),
        ];

        let pts_for_move = spline_pts.clone();
        let bounds_for_move = Rc::clone(&self.chart_bounds);

        poe_card()
            .h_full()
            .flex()
            .flex_col()
            .gap(px(12.0))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_start()
                    .justify_between()
                    .gap(px(10.0))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(3.0))
                            .child(card_heading("Stash Value Over Time"))
                            .child(
                                div()
                                    .flex()
                                    .flex_wrap()
                                    .items_center()
                                    .gap(px(8.0))
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap(px(4.0))
                                            .child(
                                                div()
                                                    .text_size(px(20.0))
                                                    .font_weight(FontWeight::BOLD)
                                                    .text_color(rgb(TEXT))
                                                    .child(fmt_div(current_total)),
                                            )
                                            .child(self.div_icon(18.0)),
                                    )
                                    .when_some(delta_div, |d, dv| {
                                        let col = if dv > 0.005 {
                                            GREEN
                                        } else if dv < -0.005 {
                                            RED
                                        } else {
                                            MUTED
                                        };
                                        let pct_s = delta_pct
                                            .map(|p| format!(" ({:+.1}%)", p))
                                            .unwrap_or_default();
                                        d.child(
                                            div()
                                                .text_size(px(12.5))
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(rgb(col))
                                                .child(format!("{}d{pct_s}", fmt_div_signed(dv))),
                                        )
                                    })
                                    .when(!ex_equiv.is_empty(), |d| {
                                        d.child(
                                            div()
                                                .text_size(px(11.5))
                                                .text_color(rgb(DIM))
                                                .child(ex_equiv),
                                        )
                                    })
                                    .when(!self.muted_items.is_empty(), |d| {
                                        d.child(
                                            div()
                                                .text_size(px(11.0))
                                                .text_color(rgb(AMBER))
                                                .child(format!(
                                                    "Excl. {} muted",
                                                    self.muted_items.len()
                                                )),
                                        )
                                    }),
                            ),
                    )
                    .child(
                        poe_seg().children(ranges.into_iter().enumerate().map(|(i, (r, lbl))| {
                            seg_btn(("crng", i), lbl, self.chart_range == r).on_click(
                                cx.listener(move |this, _, _, cx| {
                                    this.chart_range = r;
                                    this.chart_hover_idx = None;
                                    cx.notify();
                                }),
                            )
                        })),
                    ),
            )
            .child(if spline_pts.is_empty() {
                div()
                    .h(px(222.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_size(px(12.5))
                    .text_color(rgb(MUTED))
                    .child("Open your stash in PoE2 to record wealth snapshots over time.")
                    .into_any_element()
            } else {
                div()
                    .id("spline-chart-wrap")
                    .w_full()
                    .on_mouse_move(cx.listener(move |this, ev: &MouseMoveEvent, _, cx| {
                        let next = spline_hit_index(
                            ev.position.x,
                            bounds_for_move.get(),
                            &pts_for_move,
                        );
                        if this.chart_hover_idx != next {
                            this.chart_hover_idx = next;
                            cx.notify();
                        }
                    }))
                    .on_hover(cx.listener(|this, hovered: &bool, _, cx| {
                        if !hovered && this.chart_hover_idx.is_some() {
                            this.chart_hover_idx = None;
                            cx.notify();
                        }
                    }))
                    .child(render_spline_area_chart(
                        spline_pts,
                        x_ticks,
                        self.chart_hover_idx,
                        Rc::clone(&self.chart_bounds),
                    ))
                    .into_any_element()
            })
    }

    fn render_donut_card(
        &self,
        slices: Vec<DonutSlice>,
        grand_total: f64,
        cx: &mut Context<Self>,
    ) -> Div {
        let active_slice = self
            .donut_hover_tab
            .as_deref()
            .or(self.selected_tab_filter.as_deref())
            .and_then(|name| slices.iter().find(|s| s.name == name));

        let center_val = active_slice.map(|s| s.value).unwrap_or(grand_total);
        let center_sub = active_slice
            .map(|s| format!("{} · {:.0}%", s.name, s.pct))
            .unwrap_or_else(|| format!("{} tabs", slices.len()));

        let slices_for_move = slices.clone();
        let slices_for_click = slices.clone();
        let bounds_for_move = Rc::clone(&self.donut_bounds);
        let bounds_for_click = Rc::clone(&self.donut_bounds);

        poe_card()
            .h_full()
            .flex()
            .flex_col()
            .gap(px(12.0))
            .child(
                div()
                    .flex()
                    .items_start()
                    .justify_between()
                    .gap(px(10.0))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(2.0))
                            .child(card_heading("Value Breakdown"))
                            .child(
                                div()
                                    .text_size(px(12.0))
                                    .text_color(rgb(MUTED))
                                    .child("Click any slice or category to filter Snapshot Details."),
                            ),
                    )
                    .when_some(self.selected_tab_filter.clone(), |d, tab| {
                        d.child(
                            div()
                                .id("donut-clear-filter")
                                .px(px(9.0))
                                .py(px(3.0))
                                .rounded_full()
                                .cursor_pointer()
                                .bg(rgba(0xc8aa6e22))
                                .border_1()
                                .border_color(rgb(GOLD))
                                .text_size(px(11.5))
                                .text_color(rgb(GOLD_HI))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.selected_tab_filter = None;
                                    cx.notify();
                                }))
                                .child(format!("Filtered: {tab} ×")),
                        )
                    }),
            )
            .child(if slices.is_empty() {
                div()
                    .h(px(222.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_size(px(12.5))
                    .text_color(rgb(MUTED))
                    .child("No priced stash tabs scanned yet.")
            } else {
                let slice_count = slices.len();
                div()
                    .flex_1()
                    .flex()
                    .items_center()
                    .gap(px(18.0))
                    .child(
                        div()
                            .id("donut-ring-wrap")
                            .relative()
                            .w(px(216.0))
                            .h(px(216.0))
                            .flex_shrink_0()
                            .cursor_pointer()
                            .on_mouse_move(cx.listener(
                                move |this, ev: &MouseMoveEvent, _, cx| {
                                    let hit = donut_hit_slice(
                                        ev.position,
                                        bounds_for_move.get(),
                                        &slices_for_move,
                                    );
                                    if this.donut_hover_tab != hit {
                                        this.donut_hover_tab = hit;
                                        cx.notify();
                                    }
                                },
                            ))
                            .on_hover(cx.listener(|this, hovered: &bool, _, cx| {
                                if !hovered && this.donut_hover_tab.is_some() {
                                    this.donut_hover_tab = None;
                                    cx.notify();
                                }
                            }))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                                    if let Some(hit) = donut_hit_slice(
                                        ev.position,
                                        bounds_for_click.get(),
                                        &slices_for_click,
                                    ) {
                                        this.selected_tab_filter =
                                            if this.selected_tab_filter.as_deref()
                                                == Some(hit.as_str())
                                            {
                                                None
                                            } else {
                                                Some(hit)
                                            };
                                        cx.notify();
                                    }
                                }),
                            )
                            .child(render_donut_ring_chart(
                                slices.clone(),
                                self.selected_tab_filter.clone(),
                                self.donut_hover_tab.clone(),
                                Rc::clone(&self.donut_bounds),
                            ))
                            // Center readout inside donut hole
                            .child(
                                div()
                                    .absolute()
                                    .inset_0()
                                    .flex()
                                    .flex_col()
                                    .items_center()
                                    .justify_center()
                                    .gap(px(2.0))
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap(px(3.0))
                                            .child(
                                                div()
                                                    .text_size(px(19.0))
                                                    .font_weight(FontWeight::BOLD)
                                                    .text_color(rgb(TEXT))
                                                    .child(fmt_div(center_val)),
                                            )
                                            .child(self.div_icon(16.0)),
                                    )
                                    .child(
                                        div()
                                            .max_w(px(108.0))
                                            .truncate()
                                            .text_size(px(11.0))
                                            .text_color(rgb(MUTED))
                                            .child(center_sub),
                                    ),
                            ),
                    )
                    // Right-aligned clean vertical legend with visible scroll hint when > 7 tabs
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap(px(4.0))
                            .child(
                                div()
                                    .id("donut-legend-scroll")
                                    .w_full()
                                    .max_h(px(206.0))
                                    .overflow_y_scroll()
                                    .flex()
                                    .flex_col()
                                    .gap(px(2.0))
                                    .children(slices.iter().enumerate().map(|(i, s)| {
                                        let is_sel = self.selected_tab_filter.as_deref()
                                            == Some(s.name.as_str());
                                        let name_click = s.name.clone();
                                        let name_hover = s.name.clone();
                                        div()
                                            .id(("legend-row", i))
                                            .px(px(8.0))
                                            .py(px(3.5))
                                            .rounded(px(4.0))
                                            .cursor_pointer()
                                            .border_1()
                                            .bg(if is_sel {
                                                rgba(0xc8aa6e1f)
                                            } else {
                                                rgba(0x00000000)
                                            })
                                            .border_color(if is_sel {
                                                rgba(0xc8aa6e80)
                                            } else {
                                                rgba(0x00000000)
                                            })
                                            .hover(|st| st.bg(rgb(CARD_2)).border_color(rgb(BORDER)))
                                            .flex()
                                            .items_center()
                                            .justify_between()
                                            .gap(px(8.0))
                                            .on_hover(cx.listener(
                                                move |this, hovered: &bool, _, cx| {
                                                    let next = if *hovered {
                                                        Some(name_hover.clone())
                                                    } else if this.donut_hover_tab.as_deref()
                                                        == Some(name_hover.as_str())
                                                    {
                                                        None
                                                    } else {
                                                        return;
                                                    };
                                                    if this.donut_hover_tab != next {
                                                        this.donut_hover_tab = next;
                                                        cx.notify();
                                                    }
                                                },
                                            ))
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.selected_tab_filter =
                                                    if this.selected_tab_filter.as_deref()
                                                        == Some(name_click.as_str())
                                                    {
                                                        None
                                                    } else {
                                                        Some(name_click.clone())
                                                    };
                                                cx.notify();
                                            }))
                                            .child(
                                                div()
                                                    .flex()
                                                    .items_center()
                                                    .gap(px(8.0))
                                                    .min_w_0()
                                                    .child(
                                                        div()
                                                            .size(px(9.0))
                                                            .rounded_full()
                                                            .flex_shrink_0()
                                                            .bg(rgb(s.color)),
                                                    )
                                                    .child(
                                                        div()
                                                            .text_size(px(12.0))
                                                            .text_color(rgb(TEXT_SOFT))
                                                            .truncate()
                                                            .child(s.name.clone()),
                                                    ),
                                            )
                                            .child(
                                                div()
                                                    .flex()
                                                    .items_center()
                                                    .gap(px(5.0))
                                                    .flex_shrink_0()
                                                    .child(
                                                        div()
                                                            .text_size(px(12.0))
                                                            .font_weight(FontWeight::SEMIBOLD)
                                                            .text_color(rgb(GOLD_HI))
                                                            .child(format!("{}d", fmt_div(s.value))),
                                                    )
                                                    .child(
                                                        div()
                                                            .w(px(30.0))
                                                            .flex()
                                                            .justify_end()
                                                            .text_size(px(11.0))
                                                            .text_color(rgb(MUTED))
                                                            .child(format!("{:.0}%", s.pct)),
                                                    ),
                                            )
                                    })),
                            )
                            .when(slice_count > 7, |d| {
                                d.child(
                                    div()
                                        .px(px(8.0))
                                        .text_size(px(10.5))
                                        .text_color(rgb(DIM))
                                        .child(format!(
                                            "Scroll to view all {slice_count} priced tabs ▾"
                                        )),
                                )
                            }),
                    )
            })
    }

    fn render_snapshot_details(
        &self,
        all_rows: Vec<(String, PricedItemCount)>,
        tab_colors: &HashMap<String, u32>,
        tiers: &[HudTier],
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let query_low = self.search_query.trim().to_ascii_lowercase();
        let mut filtered: Vec<(String, PricedItemCount)> = all_rows
            .into_iter()
            .filter(|(tab, item)| {
                let is_muted = self.muted_items.contains(&(tab.clone(), item.name.clone()));
                if is_muted && !self.show_muted_rows {
                    return false;
                }
                if let Some(ref wanted_tab) = self.selected_tab_filter
                    && tab != wanted_tab
                {
                    return false;
                }
                if let Some(wanted_tier) = self.selected_tier_filter
                    && resolve_tier_index(tiers, item.total_div) != wanted_tier
                {
                    return false;
                }
                if self.min_total_div > 0.0 && item.total_div < self.min_total_div {
                    return false;
                }
                if self.min_unit_div > 0.0 && item.unit_div < self.min_unit_div {
                    return false;
                }
                if !query_low.is_empty()
                    && !item.name.to_ascii_lowercase().contains(&query_low)
                    && !tab.to_ascii_lowercase().contains(&query_low)
                {
                    return false;
                }
                true
            })
            .collect();

        filtered.sort_by(|a, b| {
            let ord = match self.sort_col {
                StashSortCol::Total => a.1.total_div.total_cmp(&b.1.total_div),
                StashSortCol::Unit => a.1.unit_div.total_cmp(&b.1.unit_div),
                StashSortCol::Qty => a.1.count.cmp(&b.1.count),
                StashSortCol::Name => a.1.name.cmp(&b.1.name),
                StashSortCol::Stash => a
                    .0
                    .cmp(&b.0)
                    .then_with(|| a.1.total_div.total_cmp(&b.1.total_div)),
            };
            if self.sort_asc { ord } else { ord.reverse() }
        });

        let visible_sum: f64 = filtered
            .iter()
            .filter(|(tab, it)| !self.muted_items.contains(&(tab.clone(), it.name.clone())))
            .map(|(_, it)| it.total_div)
            .sum();

        let active_vfilter_count = usize::from(self.selected_tier_filter.is_some())
            + usize::from(self.min_total_div > 0.0)
            + usize::from(self.min_unit_div > 0.0);

        let search_focused = self.search_focus.is_focused(window);
        let search_box = div()
            .id("stash-search-box")
            .track_focus(&self.search_focus)
            .flex_1()
            .min_w(px(220.0))
            .max_w(px(460.0))
            .h(px(30.0))
            .px(px(10.0))
            .rounded(px(4.0))
            .bg(rgb(RECESS_BG))
            .border_1()
            .border_color(rgb(if search_focused { GOLD } else { BORDER }))
            .cursor_text()
            .flex()
            .items_center()
            .justify_between()
            .gap(px(6.0))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, window, cx| {
                    window.focus(&this.search_focus);
                    cx.notify();
                }),
            )
            .on_key_down(cx.listener(|this, ev: &KeyDownEvent, window, cx| {
                let ks = &ev.keystroke;
                if ks.modifiers.control && ks.key.eq_ignore_ascii_case("a") {
                    this.search_query.clear();
                    cx.notify();
                    cx.stop_propagation();
                    return;
                }
                if ks.modifiers.control && ks.key.eq_ignore_ascii_case("v") {
                    if let Some(txt) = cx.read_from_clipboard().and_then(|c| c.text()) {
                        this.search_query.push_str(txt.trim());
                        cx.notify();
                    }
                    cx.stop_propagation();
                    return;
                }
                match ks.key.as_str() {
                    "backspace" => {
                        if ks.modifiers.control {
                            this.search_query.clear();
                        } else {
                            this.search_query.pop();
                        }
                        cx.notify();
                        cx.stop_propagation();
                    }
                    "escape" => {
                        if !this.search_query.is_empty() {
                            this.search_query.clear();
                        } else {
                            window.blur();
                        }
                        cx.notify();
                        cx.stop_propagation();
                    }
                    "space" if !ks.modifiers.control && !ks.modifiers.alt => {
                        this.search_query.push(' ');
                        cx.notify();
                        cx.stop_propagation();
                    }
                    _ if !ks.modifiers.control && !ks.modifiers.alt && !ks.modifiers.platform => {
                        if let Some(ch) = ks.key_char.as_deref()
                            && !ch.chars().any(char::is_control)
                        {
                            this.search_query.push_str(ch);
                            cx.notify();
                            cx.stop_propagation();
                        }
                    }
                    _ => {}
                }
            }))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .min_w_0()
                    .child(div().text_size(px(12.0)).text_color(rgb(MUTED)).child("⌕"))
                    .child(if self.search_query.is_empty() {
                        div()
                            .flex()
                            .items_center()
                            .when(search_focused, |d| {
                                d.child(div().w(px(1.5)).h(px(13.0)).mr(px(2.0)).bg(rgb(GOLD)))
                            })
                            .child(
                                div()
                                    .text_size(px(12.0))
                                    .text_color(rgb(DIM))
                                    .child("Search items or stash…"),
                            )
                    } else {
                        div()
                            .flex()
                            .items_center()
                            .min_w_0()
                            .child(
                                div()
                                    .text_size(px(12.5))
                                    .text_color(rgb(TEXT))
                                    .truncate()
                                    .child(self.search_query.clone()),
                            )
                            .when(search_focused, |d| {
                                d.child(div().w(px(1.5)).h(px(13.0)).ml(px(1.0)).bg(rgb(GOLD)))
                            })
                    }),
            )
            .when(!self.search_query.is_empty(), |d| {
                d.child(
                    div()
                        .id("search-clear")
                        .px(px(4.0))
                        .cursor_pointer()
                        .text_size(px(13.0))
                        .text_color(rgb(MUTED))
                        .hover(|s| s.text_color(rgb(GOLD_HI)))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.search_query.clear();
                            cx.notify();
                        }))
                        .child("×"),
                )
            });

        // Compact single-row Snapshot toolbar
        let toolbar = div()
            .flex()
            .flex_wrap()
            .items_center()
            .justify_between()
            .gap(px(10.0))
            .child(
                div()
                    .flex_1()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(px(10.0))
                    .child(card_heading("Snapshot Details"))
                    .child(search_box)
                    .child(
                        poe_seg()
                            .child(
                                seg_btn(
                                    "view-list",
                                    "LIST",
                                    self.stash_mode == StashViewMode::List,
                                )
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.stash_mode = StashViewMode::List;
                                    cx.notify();
                                })),
                            )
                            .child(
                                seg_btn(
                                    "view-stashes",
                                    "STASHES",
                                    self.stash_mode == StashViewMode::Stashes,
                                )
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.stash_mode = StashViewMode::Stashes;
                                    cx.notify();
                                })),
                            ),
                    )
                    .child(
                        poe_btn("toggle-vfilters")
                            .when(self.show_value_filters || active_vfilter_count > 0, |b| {
                                b.border_color(rgb(GOLD)).text_color(rgb(GOLD_HI))
                            })
                            .child(if active_vfilter_count > 0 {
                                format!("Value Filters ({active_vfilter_count}) ▾")
                            } else {
                                "Value Filters ▾".to_string()
                            })
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.show_value_filters = !this.show_value_filters;
                                cx.notify();
                            })),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(px(8.0))
                    .when(!self.muted_items.is_empty(), |d| {
                        let n = self.muted_items.len();
                        d.child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(4.0))
                                .child(
                                    div()
                                        .id("toggle-show-muted")
                                        .px(px(8.0))
                                        .py(px(3.0))
                                        .rounded_full()
                                        .cursor_pointer()
                                        .bg(rgba(0xf0b94a1c))
                                        .border_1()
                                        .border_color(rgba(0xf0b94a70))
                                        .text_size(px(11.5))
                                        .text_color(rgb(AMBER))
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.show_muted_rows = !this.show_muted_rows;
                                            cx.notify();
                                        }))
                                        .child(if self.show_muted_rows {
                                            format!("Hiding {n} muted (shown)")
                                        } else {
                                            format!("{n} hidden · Inspect")
                                        }),
                                )
                                .child(
                                    poe_btn("restore-muted")
                                        .child("Show all")
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.muted_items.clear();
                                            this.show_muted_rows = false;
                                            this.show_toast("Restored all hidden items", GOLD);
                                            cx.notify();
                                        })),
                                ),
                        )
                    })
                    .child(status_pill(
                        &format!("{} items · {} d", filtered.len(), fmt_div(visible_sum)),
                        None,
                        GOLD_HI,
                        0x171410,
                        0x2e251a,
                    )),
            );

        // Collapsible Value Filters drawer
        let min_tot_presets: &[f64] = &[0.0, 0.1, 0.5, 1.0, 5.0, 10.0, 25.0];
        let min_unit_presets: &[f64] = &[0.0, 0.05, 0.25, 1.0, 5.0];
        let vfilter_drawer = div()
            .px(px(14.0))
            .py(px(10.0))
            .rounded(px(5.0))
            .bg(rgb(0x0f0d0b))
            .border_1()
            .border_color(rgb(0x352b1e))
            .flex()
            .flex_wrap()
            .items_center()
            .justify_between()
            .gap(px(12.0))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(px(5.0))
                    .child(div().text_size(px(11.5)).text_color(rgb(MUTED)).child("Tier:"))
                    .child(
                        tier_filter_pill(
                            "vf-tier-all",
                            "All",
                            GOLD_HI,
                            self.selected_tier_filter.is_none(),
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.selected_tier_filter = None;
                            cx.notify();
                        })),
                    )
                    .children(tiers.iter().enumerate().map(|(i, tier)| {
                        let col = parse_hex_u32(&tier.color);
                        tier_filter_pill(
                            ("vf-tier", i),
                            &tier.label,
                            col,
                            self.selected_tier_filter == Some(i),
                        )
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.selected_tier_filter = if this.selected_tier_filter == Some(i) {
                                None
                            } else {
                                Some(i)
                            };
                            cx.notify();
                        }))
                    })),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(px(10.0))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(4.0))
                            .child(div().text_size(px(11.5)).text_color(rgb(MUTED)).child("Min Total:"))
                            .children(min_tot_presets.iter().enumerate().map(|(i, &v)| {
                                let lbl = if v == 0.0 {
                                    "Any".to_string()
                                } else {
                                    format!("≥{v}d")
                                };
                                tier_filter_pill(
                                    ("vf-mt", i),
                                    &lbl,
                                    GOLD_HI,
                                    (self.min_total_div - v).abs() < 0.001,
                                )
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.min_total_div = v;
                                    cx.notify();
                                }))
                            })),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(4.0))
                            .child(div().text_size(px(11.5)).text_color(rgb(MUTED)).child("Min Unit:"))
                            .children(min_unit_presets.iter().enumerate().map(|(i, &v)| {
                                let lbl = if v == 0.0 {
                                    "Any".to_string()
                                } else {
                                    format!("≥{v}d")
                                };
                                tier_filter_pill(
                                    ("vf-mu", i),
                                    &lbl,
                                    GOLD_HI,
                                    (self.min_unit_div - v).abs() < 0.001,
                                )
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.min_unit_div = v;
                                    cx.notify();
                                }))
                            })),
                    ),
            );

        // Strict-width Table Header (identical widths to every row)
        let sort_arrow = |col: StashSortCol, label: &str| -> String {
            if self.sort_col == col {
                format!("{label} {}", if self.sort_asc { "▲" } else { "▼" })
            } else {
                label.to_string()
            }
        };

        let table_header = div()
            .w_full()
            .px(px(12.0))
            .py(px(9.0))
            .bg(rgb(0x171410))
            .border_b_1()
            .border_color(rgb(BORDER))
            .flex()
            .items_center()
            .gap(px(10.0))
            .child(
                div()
                    .flex_1()
                    .min_w(px(200.0))
                    .child(
                        col_sort_btn(
                            "th-item",
                            &sort_arrow(StashSortCol::Name, "Item"),
                            self.sort_col == StashSortCol::Name,
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.toggle_sort(StashSortCol::Name, true);
                            cx.notify();
                        })),
                    ),
            )
            .child(
                div()
                    .w(px(COL_STASH_W))
                    .flex_shrink_0()
                    .child(
                        col_sort_btn(
                            "th-stash",
                            &sort_arrow(StashSortCol::Stash, "Stash"),
                            self.sort_col == StashSortCol::Stash,
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.toggle_sort(StashSortCol::Stash, true);
                            cx.notify();
                        })),
                    ),
            )
            .child(
                div()
                    .w(px(COL_QTY_W))
                    .flex_shrink_0()
                    .flex()
                    .justify_end()
                    .child(
                        col_sort_btn(
                            "th-qty",
                            &sort_arrow(StashSortCol::Qty, "Units"),
                            self.sort_col == StashSortCol::Qty,
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.toggle_sort(StashSortCol::Qty, false);
                            cx.notify();
                        })),
                    ),
            )
            .child(
                div()
                    .w(px(COL_UNIT_W))
                    .flex_shrink_0()
                    .flex()
                    .justify_end()
                    .child(
                        col_sort_btn(
                            "th-unit",
                            &sort_arrow(StashSortCol::Unit, "Unit Value"),
                            self.sort_col == StashSortCol::Unit,
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.toggle_sort(StashSortCol::Unit, false);
                            cx.notify();
                        })),
                    ),
            )
            .child(
                div()
                    .w(px(COL_TOTAL_W))
                    .flex_shrink_0()
                    .flex()
                    .justify_end()
                    .child(
                        col_sort_btn(
                            "th-total",
                            &sort_arrow(StashSortCol::Total, "Total Value"),
                            self.sort_col == StashSortCol::Total,
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.toggle_sort(StashSortCol::Total, false);
                            cx.notify();
                        })),
                    ),
            )
            .child(
                div()
                    .w(px(COL_MUTE_W))
                    .flex_shrink_0()
                    .flex()
                    .justify_center()
                    .text_size(px(11.5))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(rgb(MUTED))
                    .child("Mute"),
            );

        let limit = if self.show_all_rows {
            filtered.len()
        } else {
            60.min(filtered.len())
        };

        let table_body = if filtered.is_empty() {
            div()
                .py(px(36.0))
                .flex()
                .justify_center()
                .text_size(px(13.0))
                .text_color(rgb(MUTED))
                .child(if self.snap.state.stash.is_empty() {
                    "Open your Stash in Path of Exile 2 to populate live wealth tracking."
                } else {
                    "No items match the current search or filter criteria."
                })
        } else if self.stash_mode == StashViewMode::List {
            div()
                .flex()
                .flex_col()
                .children(filtered.iter().take(limit).enumerate().map(
                    |(i, (tab_kind, item))| {
                        let tab_col = tab_colors.get(tab_kind).copied().unwrap_or(GOLD);
                        self.render_ledger_row(i, tab_kind, tab_col, item, tiers, cx)
                    },
                ))
                .when(filtered.len() > limit, |d| {
                    let total_n = filtered.len();
                    d.child(
                        div()
                            .py(px(10.0))
                            .flex()
                            .justify_center()
                            .border_t_1()
                            .border_color(rgb(BORDER))
                            .child(
                                poe_btn("show-all-rows")
                                    .child(format!("Show all {total_n} items"))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.show_all_rows = true;
                                        cx.notify();
                                    })),
                            ),
                    )
                })
        } else {
            // Collapsible STASHES accordion
            let mut order: Vec<String> = Vec::new();
            let mut grouped: HashMap<String, Vec<PricedItemCount>> = HashMap::new();
            for (k, it) in &filtered {
                if !grouped.contains_key(k) {
                    order.push(k.clone());
                }
                grouped.entry(k.clone()).or_default().push(it.clone());
            }
            order.sort_by(|a, b| {
                let ta: f64 = grouped[a].iter().map(|i| i.total_div).sum();
                let tb: f64 = grouped[b].iter().map(|i| i.total_div).sum();
                tb.total_cmp(&ta)
            });

            let mut row_seq = 0usize;
            div()
                .flex()
                .flex_col()
                .children(order.into_iter().enumerate().map(|(gi, kind)| {
                    let items = grouped.remove(&kind).unwrap_or_default();
                    let tab_col = tab_colors.get(&kind).copied().unwrap_or(GOLD);
                    let collapsed = self.collapsed_tabs.contains(&kind);
                    let group_div: f64 = items
                        .iter()
                        .filter(|it| !self.muted_items.contains(&(kind.clone(), it.name.clone())))
                        .map(|it| it.total_div)
                        .sum();
                    let group_units: u32 = items.iter().map(|it| it.count).sum();
                    let k_toggle = kind.clone();

                    let mut children_rows = Vec::new();
                    if !collapsed {
                        for it in &items {
                            let idx = row_seq;
                            row_seq += 1;
                            children_rows
                                .push(self.render_ledger_row(idx, &kind, tab_col, it, tiers, cx));
                        }
                    }

                    div()
                        .flex()
                        .flex_col()
                        .child(
                            div()
                                .id(("acc-hdr", gi))
                                .px(px(12.0))
                                .py(px(9.0))
                                .cursor_pointer()
                                .bg(rgb(0x16130f))
                                .border_b_1()
                                .border_color(rgb(BORDER))
                                .hover(|s| s.bg(rgb(CARD_2)))
                                .flex()
                                .items_center()
                                .justify_between()
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    if !this.collapsed_tabs.remove(&k_toggle) {
                                        this.collapsed_tabs.insert(k_toggle.clone());
                                    }
                                    cx.notify();
                                }))
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(8.0))
                                        .child(
                                            div()
                                                .text_size(px(12.0))
                                                .text_color(rgb(GOLD))
                                                .child(if collapsed { "▸" } else { "▾" }),
                                        )
                                        .child(div().size(px(9.0)).rounded_full().bg(rgb(tab_col)))
                                        .child(
                                            div()
                                                .font_family("Georgia")
                                                .text_size(px(13.5))
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(rgb(GOLD_HI))
                                                .child(kind.clone()),
                                        )
                                        .child(
                                            div()
                                                .text_size(px(11.5))
                                                .text_color(rgb(MUTED))
                                                .child(format!(
                                                    "{} stacks · {} units",
                                                    items.len(),
                                                    fmt_qty(group_units)
                                                )),
                                        ),
                                )
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(4.0))
                                        .child(
                                            div()
                                                .text_size(px(13.0))
                                                .font_weight(FontWeight::BOLD)
                                                .text_color(rgb(GOLD_HI))
                                                .child(fmt_div(group_div)),
                                        )
                                        .child(self.div_icon(14.0)),
                                ),
                        )
                        .children(children_rows)
                }))
        };

        poe_card()
            .flex()
            .flex_col()
            .gap(px(12.0))
            .child(toolbar)
            .when(self.show_value_filters, |d| d.child(vfilter_drawer))
            .child(
                div()
                    .w_full()
                    .rounded(px(5.0))
                    .bg(rgb(0x0f0d0b))
                    .border_1()
                    .border_color(rgb(0x262018))
                    .overflow_hidden()
                    .flex()
                    .flex_col()
                    .child(table_header)
                    .child(table_body),
            )
    }

    fn toggle_sort(&mut self, col: StashSortCol, default_asc: bool) {
        if self.sort_col == col {
            self.sort_asc = !self.sort_asc;
        } else {
            self.sort_col = col;
            self.sort_asc = default_asc;
        }
    }

    fn render_ledger_row(
        &self,
        idx: usize,
        tab_kind: &str,
        tab_color: u32,
        item: &PricedItemCount,
        tiers: &[HudTier],
        cx: &mut Context<Self>,
    ) -> Div {
        let mute_key = (tab_kind.to_string(), item.name.clone());
        let muted = self.muted_items.contains(&mute_key);
        let tier_idx = resolve_tier_index(tiers, item.total_div);
        let tier_color = tiers
            .get(tier_idx)
            .map(|t| parse_hex_u32(&t.color))
            .unwrap_or(TEXT);

        div()
            .w_full()
            .px(px(12.0))
            .py(px(6.0))
            .border_b_1()
            .border_color(rgba(0xfff0d20c))
            .hover(|s| s.bg(rgba(0xc8aa6e0e)))
            .when(muted, |d| d.opacity(0.45))
            .flex()
            .items_center()
            .gap(px(10.0))
            // Col 1: Item
            .child(
                div()
                    .flex_1()
                    .min_w(px(200.0))
                    .flex()
                    .items_center()
                    .gap(px(10.0))
                    .child(self.icon_framed(&item.name, 32.0))
                    .child(
                        div()
                            .text_size(px(13.0))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(rgb(TEXT))
                            .truncate()
                            .child(item.name.clone()),
                    ),
            )
            // Col 2: Stash (subtle dark pill with Donut dot)
            .child(
                div()
                    .w(px(COL_STASH_W))
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .child(
                        div()
                            .max_w(px(COL_STASH_W - 4.0))
                            .px(px(7.0))
                            .py(px(2.0))
                            .rounded(px(4.0))
                            .bg(rgb(0x181410))
                            .border_1()
                            .border_color(rgb(0x2c241b))
                            .flex()
                            .items_center()
                            .gap(px(6.0))
                            .child(
                                div()
                                    .size(px(7.5))
                                    .rounded_full()
                                    .flex_shrink_0()
                                    .bg(rgb(tab_color)),
                            )
                            .child(
                                div()
                                    .text_size(px(11.5))
                                    .text_color(rgb(TEXT_SOFT))
                                    .truncate()
                                    .child(tab_kind.to_string()),
                            ),
                    ),
            )
            // Col 3: Units (right-aligned exact comma qty)
            .child(
                div()
                    .w(px(COL_QTY_W))
                    .flex_shrink_0()
                    .flex()
                    .justify_end()
                    .text_size(px(12.5))
                    .text_color(rgb(TEXT_SOFT))
                    .child(fmt_qty(item.count)),
            )
            // Col 4: Unit Value (right-aligned + inline Divine icon)
            .child(
                div()
                    .w(px(COL_UNIT_W))
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .justify_end()
                    .gap(px(4.0))
                    .child(
                        div()
                            .text_size(px(12.5))
                            .text_color(rgb(MUTED))
                            .child(fmt_div(item.unit_div)),
                    )
                    .child(self.div_icon(14.0)),
            )
            // Col 5: Total Value (right-aligned, bold tier color + inline Divine icon)
            .child(
                div()
                    .w(px(COL_TOTAL_W))
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .justify_end()
                    .gap(px(4.0))
                    .child(
                        div()
                            .text_size(px(13.0))
                            .font_weight(FontWeight::BOLD)
                            .text_color(rgb(tier_color))
                            .child(fmt_div(item.total_div)),
                    )
                    .child(self.div_icon(15.0)),
            )
            // Col 6: Mute (crisp 15×15 GPU-vector eye / slashed-eye icon)
            .child(
                div()
                    .w(px(COL_MUTE_W))
                    .flex_shrink_0()
                    .flex()
                    .justify_center()
                    .child(
                        div()
                            .id(("eye-mute", idx))
                            .size(px(26.0))
                            .rounded(px(4.0))
                            .cursor_pointer()
                            .flex()
                            .items_center()
                            .justify_center()
                            .hover(|s| s.bg(rgb(CARD_2)))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if !this.muted_items.remove(&mute_key) {
                                    this.muted_items.insert(mute_key.clone());
                                }
                                cx.notify();
                            }))
                            .child(render_eye_icon(muted, if muted { AMBER } else { MUTED })),
                    ),
            )
    }
}

pub(crate) fn build_spline_points_and_ticks(
    raw: &[(chrono::DateTime<Utc>, f64)],
    range: ChartRange,
) -> (Vec<SplinePoint>, Vec<(f32, String)>) {
    if raw.is_empty() {
        return (Vec::new(), Vec::new());
    }
    // Downsample gently to at most 80 smooth points while preserving endpoints
    let sampled: Vec<(chrono::DateTime<Utc>, f64)> = if raw.len() <= 80 {
        raw.to_vec()
    } else {
        let mut out = Vec::with_capacity(80);
        let step = (raw.len() - 1) as f64 / 79.0;
        for i in 0..80 {
            let idx = (i as f64 * step).round() as usize;
            out.push(raw[idx.min(raw.len() - 1)]);
        }
        out
    };

    let t0 = sampled.first().unwrap().0.timestamp_millis();
    let t1 = sampled.last().unwrap().0.timestamp_millis();
    let span = (t1 - t0).max(1) as f64;
    let fmt = match range {
        ChartRange::All => "%b %d %H:%M",
        _ => "%H:%M",
    };

    let pts = sampled
        .iter()
        .enumerate()
        .map(|(i, (ts, val))| {
            let x_norm = if sampled.len() == 1 {
                0.5
            } else if t1 == t0 {
                i as f32 / (sampled.len() - 1) as f32
            } else {
                ((ts.timestamp_millis() - t0) as f64 / span).clamp(0.0, 1.0) as f32
            };
            let label = ts.with_timezone(&Local).format(fmt).to_string();
            SplinePoint {
                x_norm,
                value: *val,
                label,
            }
        })
        .collect();
    let x_ticks = build_uniform_x_ticks(t0, t1, fmt, 5);
    (pts, x_ticks)
}
