//! Native GPUI (`gpui 0.2.2`) **Stash** tab for `PoE2 Crafting Bench`.
//!
//! Streamlined 2-part layout:
//! - Compact top Net Worth card (`347 div  ▲ +22 today` + `[24h] [7d] [All]` smooth 140px spline).
//! - Clean 2-column body: Left (`220px`) clickable Tab Breakdown list with div totals & % bar |
//!   Right `/ Search` + `Stash Contents` table (`Item` · `Tab` · `Qty` · `Total` + persisted
//!   `"N hidden · show"` toggle backed by `settings.hide_muted_stash`).

#![cfg(windows)]

use crate::gpui_app::{
    AMBER, BORDER, CARD_2, DIM, GOLD, GOLD_DARK, GOLD_HI, GREEN, LedgerApp, MUTED, RECESS_BG, RED,
    TEXT, TEXT_SOFT, col_sort_btn, poe_btn, poe_card, poe_seg, resolve_tier_index, seg_btn,
};
use crate::gpui_charts::{
    SplinePoint, build_uniform_x_ticks, render_eye_icon, render_spline_area_chart_with_height,
    spline_hit_index,
};
use crate::theme_presets::{DONUT_PALETTE, fmt_div, fmt_div_signed, fmt_qty, parse_hex_u32};
use chrono::{Duration as ChronoDuration, Local, Utc};
use gpui::{
    Context, Div, FontWeight, KeyDownEvent, MouseButton, MouseMoveEvent, Window, div, prelude::*,
    px, relative, rgb, rgba,
};
use poe2_core::state::{HudTier, PricedItemCount};
use std::collections::HashMap;
use std::rc::Rc;

const COL_TAB_W: f32 = 152.0;
const COL_QTY_W: f32 = 80.0;
const COL_TOTAL_W: f32 = 142.0;
const COL_MUTE_W: f32 = 38.0;

/// Representative PoE2 `.webp` icon name for every stash tab in the Tab Breakdown sidebar.
pub(crate) fn stash_tab_icon_name(tab_name: &str) -> &'static str {
    let low = tab_name.trim().to_ascii_lowercase();
    match low.as_str() {
        "orbs" | "currency" => "Divine Orb",
        "essence" | "essences" => "Essence of Horror",
        "delirium" => "Concentrated Liquid Isolation",
        "breach" => "Reaver Catalyst",
        "ritual" | "omens" => "Omen of Whittling",
        "abyss" => "Ancient Rib",
        "expedition" => "Void Flux",
        "tablets" => "Ancient Crisis Fragment",
        "socketable runen 2" | "socketable runes 2" => "Astrid's Creativity",
        "socketable runen" | "socketable runes" => "Greater Iron Rune",
        "socketable soul cores" => "Soul Core of Tacati",
        "socketable idole" | "socketable idols" => "Idol of Sirrius",
        "socketable 5" => "Ulaman's Gaze",
        _ if low.contains("runen 2") || low.contains("runes 2") => "Astrid's Creativity",
        _ if low.contains("rune") => "Greater Iron Rune",
        _ if low.contains("soul") => "Soul Core of Tacati",
        _ if low.contains("idol") => "Idol of Sirrius",
        _ if low.contains("essence") => "Essence of Horror",
        _ if low.contains("delirium") => "Concentrated Liquid Isolation",
        _ if low.contains("breach") => "Reaver Catalyst",
        _ if low.contains("ritual") || low.contains("omen") => "Omen of Whittling",
        _ if low.contains("abyss") => "Ancient Rib",
        _ if low.contains("expedition") => "Void Flux",
        _ if low.contains("tablet") || low.contains("fragment") => "Ancient Crisis Fragment",
        _ if low.contains("forgemark") || low.contains("hide") => "Undying Hide",
        _ if low.contains("gem") => "Uncut Skill Gem (Level 20)",
        _ => "Chaos Orb",
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum StashSortCol {
    Total,
    Qty,
    Name,
    Stash,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ChartRange {
    Day,
    Week,
    All,
}

impl LedgerApp {
    pub(crate) fn render_stash_tab(&self, window: &Window, cx: &mut Context<Self>) -> Div {
        let tiers = self.snap.theme.effective_tiers();
        let mut tabs_sorted: Vec<(&String, &poe2_core::state::StashTabState)> =
            self.snap.state.stash.iter().collect();
        tabs_sorted.sort_by(|a, b| b.1.total_div.total_cmp(&a.1.total_div));

        let mut tab_colors: HashMap<&str, u32> = HashMap::new();
        let mut tab_totals: Vec<(&str, f64, u32)> = Vec::new();
        let mut all_rows: Vec<(&str, &PricedItemCount)> = Vec::new();
        let mut grand_unmuted_div = 0.0f64;

        let mut color_idx = 0usize;
        for (kind, tab_state) in &tabs_sorted {
            let kind_str = kind.as_str();
            let mut t_unmuted = 0.0f64;
            for item in &tab_state.items {
                if !self.is_stash_item_muted(kind_str, &item.name) {
                    t_unmuted += item.total_div;
                }
                all_rows.push((kind_str, item));
            }
            grand_unmuted_div += t_unmuted;
            let col = DONUT_PALETTE[color_idx % DONUT_PALETTE.len()];
            tab_colors.insert(kind_str, col);
            if t_unmuted > 1e-6 || !tab_state.items.is_empty() {
                tab_totals.push((kind_str, t_unmuted, col));
                color_idx += 1;
            }
        }

        // 1. Compact Net Worth + 140px area spline
        let net_worth_card = self.render_net_worth_bar(grand_unmuted_div, cx);

        // 2. Clean 2-column body: Left (220px) Tab Breakdown | Right Stash Contents table
        let left_tabs = self.render_tab_breakdown_list(&tab_totals, grand_unmuted_div, cx);
        let right_table = self.render_stash_contents(all_rows, &tab_colors, &tiers, window, cx);

        div()
            .w_full()
            .flex()
            .flex_col()
            .gap(px(12.0))
            .child(net_worth_card)
            .child(
                div()
                    .w_full()
                    .flex()
                    .items_start()
                    .gap(px(14.0))
                    .child(left_tabs)
                    .child(div().flex_1().min_w_0().child(right_table)),
            )
    }

    fn render_net_worth_bar(&self, current_total: f64, cx: &mut Context<Self>) -> Div {
        let now = Utc::now();
        let cutoff = match self.chart_range {
            ChartRange::Day => Some(now - ChronoDuration::hours(24)),
            ChartRange::Week => Some(now - ChronoDuration::days(7)),
            ChartRange::All => None,
        };
        let range_word = match self.chart_range {
            ChartRange::Day => "today",
            ChartRange::Week => "7d",
            ChartRange::All => "all time",
        };

        let raw_pts: Vec<(chrono::DateTime<Utc>, f64)> = self
            .snap
            .history
            .iter()
            .filter(|p| cutoff.is_none_or(|c| p.timestamp >= c))
            .map(|p| (p.timestamp, p.total_div))
            .collect();

        let (spline_pts, x_ticks) = build_spline_points_and_ticks(&raw_pts, self.chart_range);
        let delta_div = match (raw_pts.first(), raw_pts.last()) {
            (Some(first), Some(last)) if raw_pts.len() >= 2 => Some(last.1 - first.1),
            _ => None,
        };

        let ranges = [
            (ChartRange::Day, "24h"),
            (ChartRange::Week, "7d"),
            (ChartRange::All, "All"),
        ];

        let pts_for_move = spline_pts.clone();
        let bounds_for_move = Rc::clone(&self.chart_bounds);

        poe_card()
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
                            .flex()
                            .items_center()
                            .gap(px(10.0))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(5.0))
                                    .child(
                                        div()
                                            .font_family("Georgia")
                                            .text_size(px(24.0))
                                            .font_weight(FontWeight::BOLD)
                                            .text_color(rgb(TEXT))
                                            .child(format!("{} div", fmt_div(current_total))),
                                    )
                                    .child(self.div_icon(22.0)),
                            )
                            .when_some(delta_div, |d, dv| {
                                let (arrow, col) = if dv > 0.005 {
                                    ("▲", GREEN)
                                } else if dv < -0.005 {
                                    ("▼", RED)
                                } else {
                                    ("•", MUTED)
                                };
                                d.child(
                                    div()
                                        .text_size(px(13.5))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(rgb(col))
                                        .child(format!(
                                            "{arrow} {} {range_word}",
                                            fmt_div_signed(dv)
                                        )),
                                )
                            }),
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
                    .h(px(140.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_size(px(13.0))
                    .text_color(rgb(MUTED))
                    .child("Press your scan key on a stash tab in PoE2 to track net worth over time.")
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
                    .child(render_spline_area_chart_with_height(
                        spline_pts,
                        x_ticks,
                        self.chart_hover_idx,
                        Rc::clone(&self.chart_bounds),
                        140.0,
                    ))
                    .into_any_element()
            })
    }

    #[inline]
    fn is_stash_item_muted(&self, tab: &str, name: &str) -> bool {
        !self.muted_items.is_empty()
            && self.muted_items.iter().any(|(t, n)| t == tab && n == name)
    }

    fn render_tab_breakdown_list(
        &self,
        tab_totals: &[(&str, f64, u32)],
        grand_total: f64,
        cx: &mut Context<Self>,
    ) -> Div {
        let all_selected = self.selected_tab_filter.is_none();

        let mut list = poe_card()
            .w(px(242.0))
            .flex_shrink_0()
            .p(px(10.0))
            .flex()
            .flex_col()
            .gap(px(4.0))
            .child(
                div()
                    .px(px(8.0))
                    .py(px(4.0))
                    .text_size(px(12.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(rgb(MUTED))
                    .child("Tabs"),
            )
            .child(
                div()
                    .id("stash-tab-all")
                    .px(px(9.0))
                    .py(px(7.0))
                    .rounded(px(4.0))
                    .cursor_pointer()
                    .border_1()
                    .bg(rgb(if all_selected { GOLD_DARK } else { 0x13110e }))
                    .border_color(rgb(if all_selected { GOLD } else { 0x00000000 }))
                    .hover(|s| s.bg(rgb(CARD_2)).border_color(rgb(BORDER)))
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(6.0))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.selected_tab_filter = None;
                        cx.notify();
                    }))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.0))
                            .child(self.icon_raw("Mirror of Kalandra", 20.0))
                            .child(
                                div()
                                    .text_size(px(13.0))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(rgb(if all_selected { GOLD_HI } else { TEXT }))
                                    .child("All Tabs"),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(4.0))
                            .child(
                                div()
                                    .font_family("Consolas")
                                    .text_size(px(12.5))
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(rgb(GOLD_HI))
                                    .child(format!("{}d", fmt_div(grand_total))),
                            )
                            .child(self.div_icon(14.0)),
                    ),
            );

        for (i, &(tab_name, val, col)) in tab_totals.iter().enumerate() {
            let is_sel = self.selected_tab_filter.as_deref() == Some(tab_name);
            let pct = if grand_total > 1e-6 {
                (val / grand_total).clamp(0.0, 1.0) as f32
            } else {
                0.0
            };
            let name_click = tab_name.to_string();

            list = list.child(
                div()
                    .id(("stash-tab-row", i))
                    .px(px(9.0))
                    .py(px(6.5))
                    .rounded(px(4.0))
                    .cursor_pointer()
                    .border_1()
                    .bg(rgb(if is_sel { GOLD_DARK } else { 0x12100d }))
                    .border_color(rgb(if is_sel { GOLD } else { 0x00000000 }))
                    .hover(|s| s.bg(rgb(CARD_2)).border_color(rgb(BORDER)))
                    .flex()
                    .flex_col()
                    .gap(px(4.5))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.selected_tab_filter =
                            if this.selected_tab_filter.as_deref() == Some(name_click.as_str()) {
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
                            .justify_between()
                            .gap(px(6.0))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .flex()
                                    .items_center()
                                    .gap(px(7.0))
                                    .child(self.icon_raw(stash_tab_icon_name(tab_name), 20.0))
                                    .child(
                                        div()
                                            .text_size(px(13.0))
                                            .font_weight(if is_sel {
                                                FontWeight::SEMIBOLD
                                            } else {
                                                FontWeight::NORMAL
                                            })
                                            .text_color(rgb(if is_sel { GOLD_HI } else { TEXT_SOFT }))
                                            .truncate()
                                            .child(tab_name.to_string()),
                                    ),
                            )
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .flex()
                                    .items_center()
                                    .gap(px(3.5))
                                    .child(
                                        div()
                                            .font_family("Consolas")
                                            .text_size(px(12.5))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(rgb(if is_sel { GOLD_HI } else { TEXT }))
                                            .child(format!("{}d", fmt_div(val))),
                                    )
                                    .child(self.div_icon(13.5)),
                            ),
                    )
                    .child(
                        div()
                            .w_full()
                            .h(px(3.5))
                            .rounded_full()
                            .bg(rgb(RECESS_BG))
                            .overflow_hidden()
                            .child(
                                div()
                                    .h_full()
                                    .w(relative(pct))
                                    .rounded_full()
                                    .bg(rgb(col)),
                            ),
                    ),
            );
        }

        if tab_totals.is_empty() {
            list = list.child(
                div()
                    .px(px(8.0))
                    .py(px(10.0))
                    .text_size(px(12.0))
                    .text_color(rgb(DIM))
                    .child("No tabs scanned yet"),
            );
        }

        list
    }

    fn render_stash_contents(
        &self,
        all_rows: Vec<(&str, &PricedItemCount)>,
        tab_colors: &HashMap<&str, u32>,
        tiers: &[HudTier],
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let hide_muted = self.snap.settings.hide_muted_stash;
        let query_low = self.search_query.trim().to_ascii_lowercase();
        let mut filtered: Vec<(&str, &PricedItemCount)> = all_rows
            .into_iter()
            .filter(|&(tab, item)| {
                let is_muted = self.is_stash_item_muted(tab, &item.name);
                if is_muted && hide_muted {
                    return false;
                }
                if let Some(ref wanted_tab) = self.selected_tab_filter
                    && tab != wanted_tab.as_str()
                {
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
                StashSortCol::Qty => a.1.count.cmp(&b.1.count),
                StashSortCol::Name => a.1.name.cmp(&b.1.name),
                StashSortCol::Stash => a
                    .0
                    .cmp(b.0)
                    .then_with(|| a.1.total_div.total_cmp(&b.1.total_div)),
            };
            if self.sort_asc { ord } else { ord.reverse() }
        });

        let search_focused = self.search_focus.is_focused(window);
        let search_box = div()
            .id("stash-search-box")
            .track_focus(&self.search_focus)
            .flex_1()
            .min_w(px(200.0))
            .max_w(px(360.0))
            .h(px(32.0))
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
                            window.focus(&this.root_focus);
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
                    .child(div().text_size(px(12.5)).text_color(rgb(MUTED)).child("/"))
                    .child(if self.search_query.is_empty() {
                        div()
                            .flex()
                            .items_center()
                            .when(search_focused, |d| {
                                d.child(div().w(px(1.5)).h(px(14.0)).mr(px(2.0)).bg(rgb(GOLD)))
                            })
                            .child(
                                div()
                                    .text_size(px(12.5))
                                    .text_color(rgb(DIM))
                                    .child("Search stash…"),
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
                                d.child(div().w(px(1.5)).h(px(14.0)).ml(px(1.0)).bg(rgb(GOLD)))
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

        let toolbar = div()
            .flex()
            .flex_wrap()
            .items_center()
            .justify_between()
            .gap(px(10.0))
            .child(search_box)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .when(!self.muted_items.is_empty(), |d| {
                        let n = self.muted_items.len();
                        d.child(
                            div()
                                .id("toggle-show-muted")
                                .px(px(9.0))
                                .py(px(4.0))
                                .rounded_full()
                                .cursor_pointer()
                                .bg(rgba(0xf0b94a1c))
                                .border_1()
                                .border_color(rgba(0xf0b94a70))
                                .text_size(px(12.0))
                                .text_color(rgb(AMBER))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    let mut p = this.current_settings_payload();
                                    p.hide_muted_stash = Some(!this.snap.settings.hide_muted_stash);
                                    this.push_settings(p, None, cx);
                                }))
                                .child(if hide_muted {
                                    format!("{n} hidden · show")
                                } else {
                                    format!("{n} hidden · hide")
                                }),
                        )
                    })
                    .child(
                        div()
                            .text_size(px(12.0))
                            .text_color(rgb(MUTED))
                            .child(format!("{} items", filtered.len())),
                    ),
            );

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
            .py(px(8.0))
            .bg(rgb(0x171410))
            .border_b_1()
            .border_color(rgb(BORDER))
            .flex()
            .items_center()
            .gap(px(10.0))
            .child(
                div().flex_1().min_w(px(180.0)).child(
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
                div().w(px(COL_TAB_W)).flex_shrink_0().child(
                    col_sort_btn(
                        "th-stash",
                        &sort_arrow(StashSortCol::Stash, "Tab"),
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
                            &sort_arrow(StashSortCol::Qty, "Qty"),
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
                    .w(px(COL_TOTAL_W))
                    .flex_shrink_0()
                    .flex()
                    .justify_end()
                    .child(
                        col_sort_btn(
                            "th-total",
                            &sort_arrow(StashSortCol::Total, "Total"),
                            self.sort_col == StashSortCol::Total,
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.toggle_sort(StashSortCol::Total, false);
                            cx.notify();
                        })),
                    ),
            )
            .child(div().w(px(COL_MUTE_W)).flex_shrink_0());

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
                    "No stash items scanned yet."
                } else {
                    "No items match your filter."
                })
        } else {
            div()
                .flex()
                .flex_col()
                .children(filtered.iter().take(limit).enumerate().map(
                    |(i, &(tab_kind, item))| {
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
        };

        poe_card()
            .p(px(14.0))
            .flex()
            .flex_col()
            .gap(px(10.0))
            .child(toolbar)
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
        let show_unit = item.count > 1 && item.unit_div > 1e-4;

        div()
            .w_full()
            .px(px(12.0))
            .py(px(6.5))
            .border_b_1()
            .border_color(rgba(0xfff0d20c))
            .hover(|s| s.bg(rgba(0xc8aa6e0e)))
            .when(muted, |d| d.opacity(0.45))
            .flex()
            .items_center()
            .gap(px(10.0))
            // Col 1: Item (26x26 crisp PoE2 icon inside 32px frame + 13.5px readable name)
            .child(
                div()
                    .flex_1()
                    .min_w(px(180.0))
                    .flex()
                    .items_center()
                    .gap(px(10.0))
                    .child(self.icon_framed(&item.name, 32.0))
                    .child(
                        div()
                            .text_size(px(13.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(rgb(TEXT))
                            .truncate()
                            .child(item.name.clone()),
                    ),
            )
            // Col 2: Tab (with representative 16px PoE2 icon + color indicator dot)
            .child(
                div()
                    .w(px(COL_TAB_W))
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .child(self.icon_raw(stash_tab_icon_name(tab_kind), 16.0))
                    .child(
                        div()
                            .size(px(6.0))
                            .rounded_full()
                            .flex_shrink_0()
                            .bg(rgb(tab_color)),
                    )
                    .child(
                        div()
                            .text_size(px(12.0))
                            .text_color(rgb(TEXT_SOFT))
                            .truncate()
                            .child(tab_kind.to_string()),
                    ),
            )
            // Col 3: Qty
            .child(
                div()
                    .w(px(COL_QTY_W))
                    .flex_shrink_0()
                    .flex()
                    .justify_end()
                    .font_family("Consolas")
                    .text_size(px(13.0))
                    .text_color(rgb(TEXT_SOFT))
                    .child(fmt_qty(item.count)),
            )
            // Col 4: Total (with Divine Orb icon & readable 12px unit price)
            .child(
                div()
                    .w(px(COL_TOTAL_W))
                    .flex_shrink_0()
                    .flex()
                    .flex_col()
                    .items_end()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(4.5))
                            .child(
                                div()
                                    .font_family("Consolas")
                                    .text_size(px(13.5))
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(rgb(tier_color))
                                    .child(fmt_div(item.total_div)),
                            )
                            .child(self.div_icon(15.0)),
                    )
                    .when(show_unit, |d| {
                        d.child(
                            div()
                                .font_family("Consolas")
                                .text_size(px(12.0))
                                .text_color(rgb(MUTED))
                                .child(format!("{}d ea", fmt_div(item.unit_div))),
                        )
                    }),
            )
            // Col 5: Subtle mute eye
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

    let (Some(first_pt), Some(last_pt)) = (sampled.first(), sampled.last()) else {
        return (Vec::new(), Vec::new());
    };
    let t0 = first_pt.0.timestamp_millis();
    let t1 = last_pt.0.timestamp_millis();
    let span = (t1 - t0).max(1) as f64;
    let fmt = match range {
        ChartRange::Day => "%H:%M",
        ChartRange::Week | ChartRange::All => "%b %d",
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stash_tab_icons_map_all_known_poe2_tabs() {
        assert_eq!(stash_tab_icon_name("Orbs"), "Divine Orb");
        assert_eq!(stash_tab_icon_name("Essence"), "Essence of Horror");
        assert_eq!(stash_tab_icon_name("Delirium"), "Concentrated Liquid Isolation");
        assert_eq!(stash_tab_icon_name("Breach"), "Reaver Catalyst");
        assert_eq!(stash_tab_icon_name("Ritual"), "Omen of Whittling");
        assert_eq!(stash_tab_icon_name("Abyss"), "Ancient Rib");
        assert_eq!(stash_tab_icon_name("Expedition"), "Void Flux");
        assert_eq!(stash_tab_icon_name("Tablets"), "Ancient Crisis Fragment");
        assert_eq!(stash_tab_icon_name("Socketable Runen"), "Greater Iron Rune");
        assert_eq!(stash_tab_icon_name("Socketable Runen 2"), "Astrid's Creativity");
        assert_eq!(stash_tab_icon_name("Socketable Soul Cores"), "Soul Core of Tacati");
        assert_eq!(stash_tab_icon_name("Socketable Idole"), "Idol of Sirrius");
        assert_eq!(stash_tab_icon_name("Socketable 5"), "Ulaman's Gaze");
    }
}
