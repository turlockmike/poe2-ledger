//! Native GPUI (`gpui 0.2.2`) **Stash** tab for `PoE2 Crafting Bench`.
//!
//! PoE Overlay II-inspired calm matte obsidian layout:
//! - Sleek top Net Worth header band (`2,320` + Divine orb · `▼ -208 today` + `ALL | div | c | ex`
//!   currency switcher + `[24h] [7d] [All]` + auto-ranged `96px` spline area chart).
//! - Clean 2-column body: Left (`196px`) borderless tonal Tab Breakdown with antique-gold left
//!   accent bar | Right `/ Search` + breathable Stash Contents table (`Item` · `Tab` · `Qty` ·
//!   `Total` with recessed `28px`/`32px` item icons, warm cream prices + natural orb icons, and
//!   subtle low-opacity mute toggles).

#![cfg(windows)]

use crate::gpui_app::{
    AMBER, BORDER, DIM, GOLD, GOLD_DARK, GOLD_HI, GREEN, LedgerApp, MUTED, RECESS_BG, RED, TEXT,
    TEXT_SOFT, col_sort_btn, poe_btn, poe_seg, seg_btn,
};
use crate::gpui_charts::{
    SplinePoint, build_uniform_x_ticks, render_eye_icon, render_spline_area_chart_with_height,
    spline_hit_index,
};
use crate::gpui_primitives::{FONT_DISPLAY, poe_surface, row_divider};
use crate::theme_presets::{DONUT_PALETTE, fmt_comma_int, fmt_div, fmt_div_signed, fmt_qty};
use chrono::{Duration as ChronoDuration, Local, Utc};
use gpui::{
    BoxShadow, Context, Div, FontWeight, KeyDownEvent, MouseButton, MouseMoveEvent, Window, div,
    point, prelude::*, px, relative, rgb, rgba,
};
use poe2_core::state::PricedItemCount;
use std::collections::HashMap;
use std::rc::Rc;

const COL_TAB_W: f32 = 138.0;
const COL_QTY_W: f32 = 64.0;
const COL_TOTAL_W: f32 = 124.0;
const COL_MUTE_W: f32 = 30.0;
const JACKPOT_DIV_THRESHOLD: f64 = 50.0;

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

/// Currency display preference for the Stash tab (`Auto` picks natural PoE2 denomination per row).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum CurrencyUnit {
    #[default]
    Auto,
    Divine,
    Chaos,
    Exalt,
}

/// Concrete orb denomination resolved for a single displayed value.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ResolvedCurrency {
    Divine,
    Chaos,
    Exalt,
}

impl ResolvedCurrency {
    pub(crate) const fn suffix(self) -> &'static str {
        match self {
            Self::Divine => "d",
            Self::Chaos => "c",
            Self::Exalt => "ex",
        }
    }

    pub(crate) const fn icon_name(self) -> &'static str {
        match self {
            Self::Divine => "Divine Orb",
            Self::Chaos => "Chaos Orb",
            Self::Exalt => "Exalted Orb",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct FormattedCurrency {
    pub amount_text: String,
    pub currency: ResolvedCurrency,
}

impl FormattedCurrency {
    pub(crate) fn with_suffix(&self) -> String {
        format!("{}{}", self.amount_text, self.currency.suffix())
    }
}

fn fmt_chaos_amount(v: f64) -> String {
    if !v.is_finite() {
        return "0".to_string();
    }
    if v.abs() >= 100.0 {
        fmt_comma_int(v.round() as i64)
    } else {
        format!("{:.1}", v)
    }
}

fn fmt_exalt_amount(v: f64) -> String {
    if !v.is_finite() {
        return "0".to_string();
    }
    let abs = v.abs();
    if abs >= 100.0 {
        fmt_comma_int(v.round() as i64)
    } else if abs >= 10.0 {
        format!("{}", v.round() as i64)
    } else {
        format!("{:.1}", v)
    }
}

impl CurrencyUnit {
    /// Resolve a Divine-denominated amount into its natural or forced display denomination using
    /// live `chaos_per_div` and `ex_per_div` exchange rates.
    pub(crate) fn format_value(
        self,
        val_div: f64,
        chaos_per_div: f64,
        ex_per_div: f64,
    ) -> FormattedCurrency {
        let safe_val = if val_div.is_finite() { val_div } else { 0.0 };
        let cpd_ok = chaos_per_div.is_finite() && chaos_per_div > 1e-6;
        let epd_ok = ex_per_div.is_finite() && ex_per_div > 1e-6;

        let (currency, scaled) = match self {
            Self::Divine => (ResolvedCurrency::Divine, safe_val),
            Self::Chaos => {
                if cpd_ok {
                    (ResolvedCurrency::Chaos, safe_val * chaos_per_div)
                } else {
                    (ResolvedCurrency::Divine, safe_val)
                }
            }
            Self::Exalt => {
                if epd_ok {
                    (ResolvedCurrency::Exalt, safe_val * ex_per_div)
                } else {
                    (ResolvedCurrency::Divine, safe_val)
                }
            }
            Self::Auto => {
                let abs = safe_val.abs();
                if !(1e-9..1.0).contains(&abs) {
                    (ResolvedCurrency::Divine, safe_val)
                } else if cpd_ok && abs * chaos_per_div >= 1.0 {
                    (ResolvedCurrency::Chaos, safe_val * chaos_per_div)
                } else if epd_ok {
                    (ResolvedCurrency::Exalt, safe_val * ex_per_div)
                } else {
                    (ResolvedCurrency::Divine, safe_val)
                }
            }
        };

        let amount_text = match currency {
            ResolvedCurrency::Divine => fmt_div(scaled),
            ResolvedCurrency::Chaos => fmt_chaos_amount(scaled),
            ResolvedCurrency::Exalt => fmt_exalt_amount(scaled),
        };
        FormattedCurrency {
            amount_text,
            currency,
        }
    }

    /// Format a compact single-line per-unit price (`"727d ea"`, `"18.1c ea"`, `"6.5ex ea"`).
    pub(crate) fn format_unit_price(
        self,
        unit_div: f64,
        chaos_per_div: f64,
        ex_per_div: f64,
    ) -> String {
        let fmt = self.format_value(unit_div, chaos_per_div, ex_per_div);
        format!("{} ea", fmt.with_suffix())
    }

    /// Format a signed delta respecting the selected currency unit (`"+22"`, `"-208"`, `"-3,744c"`).
    pub(crate) fn format_signed_delta(
        self,
        delta_div: f64,
        chaos_per_div: f64,
        ex_per_div: f64,
    ) -> String {
        if !delta_div.is_finite() || delta_div.abs() < 0.005 {
            return "0".to_string();
        }
        match self {
            Self::Auto | Self::Divine => fmt_div_signed(delta_div),
            Self::Chaos | Self::Exalt => {
                let sign = if delta_div > 0.0 { "+" } else { "-" };
                let fmt = self.format_value(delta_div.abs(), chaos_per_div, ex_per_div);
                format!("{sign}{}", fmt.with_suffix())
            }
        }
    }
}

impl LedgerApp {
    pub(crate) fn render_stash_tab(&self, window: &Window, cx: &mut Context<Self>) -> Div {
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

        // 1. Sleek Net Worth header band + 96px auto-ranged spline
        let net_worth_card = self.render_net_worth_bar(grand_unmuted_div, cx);

        // 2. Cohesive 2-column body: Left (196px) Tab Breakdown | Right Stash Contents table
        let left_tabs = self.render_tab_breakdown_list(&tab_totals, grand_unmuted_div, cx);
        let right_table = self.render_stash_contents(all_rows, &tab_colors, window, cx);

        div()
            .w_full()
            .max_w(px(1140.0))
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

    fn render_currency_unit_switcher(&self, cx: &mut Context<Self>) -> Div {
        self.render_currency_unit_switcher_with_prefix("cur-unit", cx)
    }

    pub(crate) fn render_currency_unit_switcher_with_prefix(
        &self,
        id_prefix: &'static str,
        cx: &mut Context<Self>,
    ) -> Div {
        let unit = self.stash_currency_unit;
        let orb_btn = |id: (&'static str, usize),
                       target: CurrencyUnit,
                       active: bool,
                       content: gpui::AnyElement| {
            let base = div()
                .id(id)
                .h(px(24.0))
                .px(px(7.5))
                .rounded(px(3.0))
                .cursor_pointer()
                .border_1()
                .flex()
                .items_center()
                .justify_center()
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.stash_currency_unit = target;
                    cx.notify();
                }))
                .child(content);
            if active {
                base.bg(rgb(GOLD_DARK))
                    .border_color(rgba(0xc8aa6e66))
                    .text_color(rgb(GOLD_HI))
            } else {
                base.border_color(rgba(0x00000000))
                    .text_color(rgb(MUTED))
                    .hover(|s| s.text_color(rgb(TEXT)).bg(rgba(0xffffff08)))
            }
        };

        poe_seg()
            .child(orb_btn(
                (id_prefix, 0),
                CurrencyUnit::Auto,
                unit == CurrencyUnit::Auto,
                div()
                    .text_size(px(10.5))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child("ALL")
                    .into_any_element(),
            ))
            .child(orb_btn(
                (id_prefix, 1),
                CurrencyUnit::Divine,
                unit == CurrencyUnit::Divine,
                self.div_icon(14.5),
            ))
            .child(orb_btn(
                (id_prefix, 2),
                CurrencyUnit::Chaos,
                unit == CurrencyUnit::Chaos,
                self.chaos_icon(14.5),
            ))
            .child(orb_btn(
                (id_prefix, 3),
                CurrencyUnit::Exalt,
                unit == CurrencyUnit::Exalt,
                self.exalt_icon(14.5),
            ))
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

        let cpd = self.snap.chaos_per_div;
        let epd = self.snap.ex_per_div;
        let hero_fmt = self
            .stash_currency_unit
            .format_value(current_total, cpd, epd);
        let hero_unit_word = match hero_fmt.currency {
            ResolvedCurrency::Divine => "div",
            ResolvedCurrency::Chaos => "chaos",
            ResolvedCurrency::Exalt => "ex",
        };

        let ranges = [
            (ChartRange::Day, "24h"),
            (ChartRange::Week, "7d"),
            (ChartRange::All, "All"),
        ];

        let pts_for_move = spline_pts.clone();
        let bounds_for_move = Rc::clone(&self.chart_bounds);

        poe_surface()
            .border_1()
            .border_color(rgba(0xffffff0a))
            .py(px(11.0))
            .px(px(16.0))
            .flex()
            .flex_col()
            .gap(px(6.0))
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
                            .gap(px(11.0))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(6.0))
                                    .child(
                                        div()
                                            .font_family(FONT_DISPLAY)
                                            .text_size(px(23.0))
                                            .font_weight(FontWeight::BOLD)
                                            .text_color(rgb(TEXT))
                                            .child(format!(
                                                "{} {hero_unit_word}",
                                                hero_fmt.amount_text
                                            )),
                                    )
                                    .child(self.icon_raw(hero_fmt.currency.icon_name(), 21.0)),
                            )
                            .when_some(delta_div, |d, dv| {
                                let (arrow, col) = if dv > 0.005 {
                                    ("▲", GREEN)
                                } else if dv < -0.005 {
                                    ("▼", RED)
                                } else {
                                    ("•", MUTED)
                                };
                                let delta_txt = self
                                    .stash_currency_unit
                                    .format_signed_delta(dv, cpd, epd);
                                d.child(
                                    div()
                                        .text_size(px(12.5))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(rgb(col))
                                        .child(format!("{arrow} {delta_txt} {range_word}")),
                                )
                            }),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.0))
                            .child(self.render_currency_unit_switcher(cx))
                            .child(poe_seg().children(ranges.into_iter().enumerate().map(
                                |(i, (r, lbl))| {
                                    seg_btn(("crng", i), lbl, self.chart_range == r).on_click(
                                        cx.listener(move |this, _, _, cx| {
                                            this.chart_range = r;
                                            this.chart_hover_idx = None;
                                            cx.notify();
                                        }),
                                    )
                                },
                            ))),
                    ),
            )
            .child(if spline_pts.is_empty() {
                div()
                    .h(px(96.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_size(px(12.5))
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
                        96.0,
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
        let cpd = self.snap.chaos_per_div;
        let epd = self.snap.ex_per_div;
        let grand_fmt = self.stash_currency_unit.format_value(grand_total, cpd, epd);

        let left_gold_accent = || {
            div()
                .absolute()
                .left_0()
                .top(px(5.0))
                .bottom(px(5.0))
                .w(px(2.0))
                .rounded_full()
                .bg(rgb(GOLD))
                .shadow(vec![BoxShadow {
                    color: rgba(0xc8aa6e88).into(),
                    offset: point(px(0.0), px(0.0)),
                    blur_radius: px(5.0),
                    spread_radius: px(0.0),
                }])
        };

        let mut list = poe_surface()
            .w(px(196.0))
            .flex_shrink_0()
            .p(px(8.0))
            .border_1()
            .border_color(rgba(0xffffff09))
            .flex()
            .flex_col()
            .gap(px(2.0))
            .child(
                div()
                    .px(px(8.0))
                    .py(px(4.0))
                    .text_size(px(11.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(rgb(MUTED))
                    .child("TABS"),
            )
            .child(
                div()
                    .id("stash-tab-all")
                    .relative()
                    .pl(px(9.0))
                    .pr(px(8.0))
                    .py(px(7.0))
                    .rounded(px(4.0))
                    .cursor_pointer()
                    .bg(if all_selected {
                        rgba(0xc8aa6e14)
                    } else {
                        rgba(0x00000000)
                    })
                    .hover(|s| s.bg(rgba(0xffffff07)))
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(6.0))
                    .when(all_selected, |d| d.child(left_gold_accent()))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.selected_tab_filter = None;
                        cx.notify();
                    }))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .items_center()
                            .gap(px(7.0))
                            .child(self.icon_raw("Mirror of Kalandra", 20.0))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .text_size(px(12.5))
                                    .font_weight(if all_selected {
                                        FontWeight::SEMIBOLD
                                    } else {
                                        FontWeight::MEDIUM
                                    })
                                    .text_color(rgb(if all_selected { GOLD_HI } else { TEXT }))
                                    .truncate()
                                    .child("All Tabs"),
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
                                    .text_size(px(12.0))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(rgb(if all_selected { TEXT } else { TEXT_SOFT }))
                                    .child(grand_fmt.amount_text),
                            )
                            .child(self.icon_raw(grand_fmt.currency.icon_name(), 13.0)),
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
            let tab_fmt = self.stash_currency_unit.format_value(val, cpd, epd);

            list = list.child(
                div()
                    .id(("stash-tab-row", i))
                    .relative()
                    .pl(px(9.0))
                    .pr(px(8.0))
                    .py(px(6.5))
                    .rounded(px(4.0))
                    .cursor_pointer()
                    .bg(if is_sel {
                        rgba(0xc8aa6e14)
                    } else {
                        rgba(0x00000000)
                    })
                    .hover(|s| s.bg(rgba(0xffffff07)))
                    .flex()
                    .flex_col()
                    .gap(px(4.5))
                    .when(is_sel, |d| d.child(left_gold_accent()))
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
                                            .flex_1()
                                            .min_w_0()
                                            .text_size(px(12.5))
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
                                    .gap(px(3.0))
                                    .child(
                                        div()
                                            .text_size(px(12.0))
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(rgb(if is_sel { TEXT } else { MUTED }))
                                            .child(tab_fmt.amount_text),
                                    )
                                    .child(self.icon_raw(tab_fmt.currency.icon_name(), 12.5)),
                            ),
                    )
                    .child(
                        div()
                            .w_full()
                            .h(px(2.5))
                            .rounded_full()
                            .bg(rgba(0xffffff08))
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
                query_low.is_empty()
                    || item.name.to_ascii_lowercase().contains(&query_low)
                    || tab.to_ascii_lowercase().contains(&query_low)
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
            .max_w(px(340.0))
            .h(px(30.0))
            .px(px(10.0))
            .rounded(px(4.0))
            .bg(rgb(RECESS_BG))
            .border_1()
            .border_color(if search_focused {
                rgba(0xc8aa6eaa)
            } else {
                rgba(0xffffff0f)
            })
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
                    .child(div().text_size(px(12.0)).text_color(rgb(DIM)).child("/"))
                    .child(if self.search_query.is_empty() {
                        div()
                            .flex()
                            .items_center()
                            .when(search_focused, |d| {
                                d.child(div().w(px(1.5)).h(px(13.0)).mr(px(2.0)).bg(rgb(GOLD)))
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

        let toolbar = div()
            .px(px(4.0))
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
                                .px(px(8.5))
                                .py(px(3.5))
                                .rounded_full()
                                .cursor_pointer()
                                .bg(rgba(0xf0b94a18))
                                .border_1()
                                .border_color(rgba(0xf0b94a55))
                                .text_size(px(11.5))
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
            .px(px(10.0))
            .py(px(7.0))
            .flex()
            .items_center()
            .gap(px(12.0))
            .child(
                div().flex_1().min_w_0().child(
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
                        self.render_ledger_row(i, tab_kind, tab_col, item, cx)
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

        poe_surface()
            .p(px(12.0))
            .border_1()
            .border_color(rgba(0xffffff09))
            .flex()
            .flex_col()
            .gap(px(8.0))
            .child(toolbar)
            .child(
                div()
                    .w_full()
                    .flex()
                    .flex_col()
                    .child(table_header)
                    .child(row_divider())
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
        cx: &mut Context<Self>,
    ) -> Div {
        let mute_key = (tab_kind.to_string(), item.name.clone());
        let muted = self.muted_items.contains(&mute_key);
        let cpd = self.snap.chaos_per_div;
        let epd = self.snap.ex_per_div;
        let total_fmt = self
            .stash_currency_unit
            .format_value(item.total_div, cpd, epd);
        let show_unit = item.count > 1 && item.unit_div > 1e-4;
        let unit_label = if show_unit {
            Some(
                self.stash_currency_unit
                    .format_unit_price(item.unit_div, cpd, epd),
            )
        } else {
            None
        };
        let total_color = if item.total_div >= JACKPOT_DIV_THRESHOLD {
            GOLD_HI
        } else {
            TEXT
        };

        div()
            .w_full()
            .min_h(px(46.0))
            .px(px(10.0))
            .py(px(7.0))
            .border_b_1()
            .border_color(rgba(0xffffff0a))
            .hover(|s| s.bg(rgba(0xffffff07)))
            .when(muted, |d| d.opacity(0.45))
            .flex()
            .items_center()
            .gap(px(12.0))
            // Col 1: Item (28px icon inside 32px recessed obsidian well + unclipped name)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .flex()
                    .items_center()
                    .gap(px(11.0))
                    .child(self.icon_recessed(&item.name, 32.0, 28.0))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_size(px(13.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(rgb(TEXT))
                            .truncate()
                            .child(item.name.clone()),
                    ),
            )
            // Col 2: Tab (representative 16px orb icon + subtle color dot + label)
            .child(
                div()
                    .w(px(COL_TAB_W))
                    .flex_shrink_0()
                    .overflow_hidden()
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .child(self.icon_raw(stash_tab_icon_name(tab_kind), 16.0))
                    .child(
                        div()
                            .size(px(5.0))
                            .rounded_full()
                            .flex_shrink_0()
                            .bg(rgb(tab_color)),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_size(px(12.0))
                            .text_color(rgb(MUTED))
                            .truncate()
                            .child(tab_kind.to_string()),
                    ),
            )
            // Col 3: Qty (clean proportional Inter numeral)
            .child(
                div()
                    .w(px(COL_QTY_W))
                    .flex_shrink_0()
                    .flex()
                    .justify_end()
                    .text_size(px(13.0))
                    .text_color(rgb(TEXT_SOFT))
                    .child(fmt_qty(item.count)),
            )
            // Col 4: Total (warm cream / jackpot gold + matching orb icon + muted unit price)
            .child(
                div()
                    .w(px(COL_TOTAL_W))
                    .flex_shrink_0()
                    .flex()
                    .flex_col()
                    .items_end()
                    .gap(px(1.0))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(4.5))
                            .child(
                                div()
                                    .text_size(px(13.5))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(rgb(total_color))
                                    .child(total_fmt.amount_text),
                            )
                            .child(self.icon_raw(total_fmt.currency.icon_name(), 15.0)),
                    )
                    .when_some(unit_label, |d, ul| {
                        d.child(
                            div()
                                .text_size(px(11.5))
                                .text_color(rgb(MUTED))
                                .child(ul),
                        )
                    }),
            )
            // Col 5: Subtle mute eye (dimmed until hovered)
            .child(
                div()
                    .w(px(COL_MUTE_W))
                    .flex_shrink_0()
                    .flex()
                    .justify_center()
                    .child(
                        div()
                            .id(("eye-mute", idx))
                            .size(px(24.0))
                            .rounded(px(4.0))
                            .cursor_pointer()
                            .opacity(if muted { 0.90 } else { 0.30 })
                            .flex()
                            .items_center()
                            .justify_center()
                            .hover(|s| s.opacity(1.0).bg(rgba(0xffffff0c)))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if !this.muted_items.remove(&mute_key) {
                                    this.muted_items.insert(mute_key.clone());
                                }
                                cx.notify();
                            }))
                            .child(render_eye_icon(muted, if muted { AMBER } else { DIM })),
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

    #[test]
    fn currency_unit_auto_picks_natural_div_chaos_ex_denominations() {
        let cpd = 18.0;
        let epd = 332.0;

        // >= 1.0 div stays Divine
        let hi = CurrencyUnit::Auto.format_value(2320.0, cpd, epd);
        assert_eq!(hi.currency, ResolvedCurrency::Divine);
        assert_eq!(hi.amount_text, "2,320");
        assert_eq!(hi.currency.icon_name(), "Divine Orb");

        let one = CurrencyUnit::Auto.format_value(1.25, cpd, epd);
        assert_eq!(one.currency, ResolvedCurrency::Divine);
        assert_eq!(one.amount_text, "1.25");

        // < 1.0 div and >= 1.0 chaos switches to Chaos
        let mid = CurrencyUnit::Auto.format_value(0.5, cpd, epd);
        assert_eq!(mid.currency, ResolvedCurrency::Chaos);
        assert_eq!(mid.amount_text, "9.0");
        assert_eq!(mid.currency.icon_name(), "Chaos Orb");
        assert_eq!(
            CurrencyUnit::Auto.format_unit_price(0.5, cpd, epd),
            "9.0c ea"
        );

        // < 1.0 chaos switches to Exalted
        let low = CurrencyUnit::Auto.format_value(0.02, cpd, epd);
        assert_eq!(low.currency, ResolvedCurrency::Exalt);
        assert_eq!(low.amount_text, "6.6");
        assert_eq!(low.currency.icon_name(), "Exalted Orb");
        assert_eq!(
            CurrencyUnit::Auto.format_unit_price(0.02, cpd, epd),
            "6.6ex ea"
        );

        // Zero stays Divine cleanly
        let zero = CurrencyUnit::Auto.format_value(0.0, cpd, epd);
        assert_eq!(zero.currency, ResolvedCurrency::Divine);
        assert_eq!(zero.amount_text, "0.00");
    }

    #[test]
    fn currency_unit_explicit_modes_and_missing_rate_fallbacks() {
        let cpd = 18.0;
        let epd = 332.0;

        let as_div = CurrencyUnit::Divine.format_value(0.5, cpd, epd);
        assert_eq!(as_div.currency, ResolvedCurrency::Divine);
        assert_eq!(as_div.amount_text, "0.50");

        let as_chaos = CurrencyUnit::Chaos.format_value(10.0, cpd, epd);
        assert_eq!(as_chaos.currency, ResolvedCurrency::Chaos);
        assert_eq!(as_chaos.amount_text, "180");

        let as_ex = CurrencyUnit::Exalt.format_value(1.0, cpd, epd);
        assert_eq!(as_ex.currency, ResolvedCurrency::Exalt);
        assert_eq!(as_ex.amount_text, "332");

        // Missing exchange rates fall back safely to Divine without NaN or zeroing
        let fallback_c = CurrencyUnit::Chaos.format_value(2.5, 0.0, 0.0);
        assert_eq!(fallback_c.currency, ResolvedCurrency::Divine);
        assert_eq!(fallback_c.amount_text, "2.50");

        let fallback_auto = CurrencyUnit::Auto.format_value(0.25, 0.0, 0.0);
        assert_eq!(fallback_auto.currency, ResolvedCurrency::Divine);
        assert_eq!(fallback_auto.amount_text, "0.25");

        // Signed deltas format cleanly in both Divine and Chaos modes
        assert_eq!(CurrencyUnit::Auto.format_signed_delta(-208.0, cpd, epd), "-208");
        assert_eq!(CurrencyUnit::Chaos.format_signed_delta(-10.0, cpd, epd), "-180c");
        assert_eq!(CurrencyUnit::Exalt.format_signed_delta(1.0, cpd, epd), "+332ex");
    }
}
