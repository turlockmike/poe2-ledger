//! Native GPUI (`gpui 0.2.2`) **Sales** & **Ange** tab entrypoints for `PoE2 Crafting Bench`.
//!
//! - **Ange** (`ActiveTab::Ange`): delegates directly to the ad-free live `poe.ninja`
//!   currency & crafting exchange browser (`gpui_market.rs`).
//! - **Sales** (`ActiveTab::Sales`): standalone top-level completed Ange Merchant sales tab
//!   with local-calendar-date `Today`, `Last 24 Hours`, and `Last 100 Sales` KPIs, real PoE2
//!   currency icons, clickable slot filter chips, instant `/` search, expandable mod details (`D`),
//!   and optional `Whisper Trades (N)` toggle when `trades.jsonl` has entries.

#![cfg(windows)]

use crate::gpui_app::{
    AMBER, BLUE, BORDER, BORDER_HI, CARD_2, DIM, GOLD, GOLD_DARK, GOLD_HI, GREEN, LedgerApp, MUTED,
    RECESS_BG, RED, TEXT, TEXT_SOFT, poe_btn, poe_card, poe_primary_btn,
};
use crate::web::WebCmd;
use chrono::{DateTime, Duration as ChronoDuration, Local, TimeZone, Utc};
use gpui::{
    AnyElement, BoxShadow, Context, Div, FontWeight, KeyDownEvent, MouseButton, SharedString,
    Window, div, point, prelude::*, px, rgb, rgba,
};
use poe2_merchant::paths::trades_export_csv_path;
use poe2_merchant::trades::export_trades_csv;
use poe2_merchant::{AngeSale, AngeSalesSummary};
use std::collections::{HashMap, HashSet};

const RED_BRIGHT: u32 = 0xff6b63;

#[derive(Debug, Default)]
pub struct AngeUiState {
    pub show_whisper_trades: bool,
    pub selected_slot: Option<String>,
    pub search_query: String,
    pub expanded_sale_ids: HashSet<String>,
    pub expand_all_details: bool,
    pub overflow_open: bool,
}

/// Summarize Ange sales using the caller's calendar timezone (so "Today" matches the user's
/// local midnight rather than UTC midnight!).
pub fn summarize_ange_sales_in_tz<Tz: TimeZone>(
    sales: &[AngeSale],
    now: DateTime<Tz>,
) -> AngeSalesSummary {
    let today_date = now.date_naive();
    let now_utc = now.with_timezone(&Utc);
    let cutoff_24h = now_utc - ChronoDuration::hours(24);
    let tz = now.timezone();

    let mut today_div = 0.0;
    let mut today_count = 0usize;
    let mut h24_div = 0.0;
    let mut h24_count = 0usize;
    let mut total_div = 0.0;
    let mut slot_map: HashMap<String, (usize, f64)> = HashMap::new();

    for sale in sales {
        let div_val = if sale.price_div.is_finite() && sale.price_div > 0.0 {
            sale.price_div
        } else {
            0.0
        };
        total_div += div_val;

        if let Some(dt_utc) = sale.parsed_time() {
            let local_date = dt_utc.with_timezone(&tz).date_naive();
            if local_date == today_date {
                today_div += div_val;
                today_count += 1;
            }
            if dt_utc >= cutoff_24h {
                h24_div += div_val;
                h24_count += 1;
            }
        }

        let slot = if sale.slot_label.trim().is_empty() {
            "Other".to_string()
        } else {
            sale.slot_label.trim().to_string()
        };
        let entry = slot_map.entry(slot).or_insert((0, 0.0));
        entry.0 += 1;
        entry.1 += div_val;
    }

    let mut by_slot: Vec<(String, usize, f64)> = slot_map
        .into_iter()
        .map(|(k, (cnt, d))| (k, cnt, (d * 10_000.0).round() * 0.0001))
        .collect();
    by_slot.sort_by(|a, b| {
        b.2.total_cmp(&a.2)
            .then_with(|| b.1.cmp(&a.1))
            .then_with(|| a.0.cmp(&b.0))
    });

    AngeSalesSummary {
        today_div: (today_div * 10_000.0).round() * 0.0001,
        today_count,
        h24_div: (h24_div * 10_000.0).round() * 0.0001,
        h24_count,
        total_div: (total_div * 10_000.0).round() * 0.0001,
        total_count: sales.len(),
        by_slot,
    }
}

pub fn summarize_ange_sales_local(sales: &[AngeSale]) -> AngeSalesSummary {
    summarize_ange_sales_in_tz(sales, Local::now())
}

fn fmt_ange_div(v: f64) -> String {
    if !v.is_finite() || v <= 0.0 {
        "0d".to_string()
    } else if v >= 100.0 {
        format!("{v:.0}d")
    } else if (v - v.round()).abs() < 0.05 {
        format!("{:.0}d", v.round())
    } else {
        format!("{v:.1}d")
    }
}

fn format_ange_sale_time(ts_utc: &str) -> String {
    if let Ok(dt) = DateTime::parse_from_rfc3339(ts_utc.trim()) {
        dt.with_timezone(&Local).format("%b %d %I:%M %p").to_string()
    } else {
        ts_utc.chars().take(16).collect()
    }
}

/// Aggregated clearing price summary (count, total, median, average) for a filtered slice of sales.
#[derive(Debug, Clone, PartialEq)]
pub struct SlotClearingStats {
    pub count: usize,
    pub total_div: f64,
    pub median_div: f64,
    pub avg_div: f64,
}

/// Compute count, total, exact median, and average clearing price (in Divines) for `sales`.
pub fn compute_slot_clearing_stats(sales: &[&AngeSale]) -> Option<SlotClearingStats> {
    if sales.is_empty() {
        return None;
    }
    let mut vals: Vec<f64> = sales
        .iter()
        .filter_map(|s| (s.price_div.is_finite() && s.price_div > 0.0).then_some(s.price_div))
        .collect();
    let count = sales.len();
    if vals.is_empty() {
        return Some(SlotClearingStats {
            count,
            total_div: 0.0,
            median_div: 0.0,
            avg_div: 0.0,
        });
    }
    vals.sort_by(|a, b| a.total_cmp(b));
    let total_div: f64 = vals.iter().sum();
    let avg_div = total_div / vals.len() as f64;
    let mid = vals.len() / 2;
    let median_div = if vals.len().is_multiple_of(2) {
        (vals[mid - 1] + vals[mid]) * 0.5
    } else {
        vals[mid]
    };
    Some(SlotClearingStats {
        count,
        total_div,
        median_div,
        avg_div,
    })
}

/// Build compact `(label, accent_color)` stat pills for an Ange sale row using already-captured
/// `AngeSale` fields (`2S`/`3S`, `Q21%`/`Q60%`, `335 ES`/`525 AR`/`610 DPS`, `FRAC`/`CORR`).
pub fn format_ange_sale_stat_pills(sale: &AngeSale) -> Vec<(String, u32)> {
    let mut pills: Vec<(String, u32)> = Vec::with_capacity(6);
    if sale.sockets > 0 {
        pills.push((format!("{}S", sale.sockets), TEXT_SOFT));
    }
    if sale.quality > 0 {
        pills.push((format!("Q{}%", sale.quality), BLUE));
    }
    if sale.weapon_dps.is_finite() && sale.weapon_dps >= 1.0 {
        pills.push((format!("{} DPS", sale.weapon_dps.round() as u32), GOLD_HI));
    }
    if sale.energy_shield > 0 {
        pills.push((format!("{} ES", sale.energy_shield), BLUE));
    }
    if sale.armour > 0 {
        pills.push((format!("{} AR", sale.armour), TEXT_SOFT));
    }
    if sale.evasion > 0 {
        pills.push((format!("{} EV", sale.evasion), GREEN));
    }
    if sale.fractured {
        pills.push(("FRAC".to_string(), GOLD_HI));
    }
    if sale.corrupted {
        pills.push(("CORR".to_string(), RED_BRIGHT));
    }
    pills
}

fn sale_matches_query(sale: &AngeSale, query_low: &str) -> bool {
    if query_low.is_empty() {
        return true;
    }
    if sale.item_name.to_ascii_lowercase().contains(query_low)
        || sale.base_type.to_ascii_lowercase().contains(query_low)
        || sale.slot_label.to_ascii_lowercase().contains(query_low)
        || sale.price_label.to_ascii_lowercase().contains(query_low)
        || sale
            .mods
            .iter()
            .any(|m| m.to_ascii_lowercase().contains(query_low))
    {
        return true;
    }
    if sale.fractured && "fractured".contains(query_low) {
        return true;
    }
    if sale.corrupted && "corrupted".contains(query_low) {
        return true;
    }
    format_ange_sale_stat_pills(sale)
        .iter()
        .any(|(lbl, _)| lbl.to_ascii_lowercase().contains(query_low))
}

impl LedgerApp {
    /// `ActiveTab::Ange` renders the live Market / Currency Exchange browser directly.
    pub(crate) fn render_ange_tab(&mut self, window: &Window, cx: &mut Context<Self>) -> Div {
        self.render_market_exchange_body(window, cx)
    }

    /// `ActiveTab::Sales` renders the standalone Ange Sales History tab (plus optional Whisper Trades).
    pub(crate) fn render_sales_tab(&mut self, window: &Window, cx: &mut Context<Self>) -> Div {
        let state_dir = self.state_dir.clone();
        let league = self.snap.league.clone();
        let ange_seq = self.snap.ange_seq;
        self.merchant_ui
            .ensure_ange_loaded(&state_dir, &league, ange_seq, false);
        self.ensure_trades_ready();

        let trades_count = self.trades_ui.count();
        if trades_count == 0 && self.ange_ui.show_whisper_trades {
            self.ange_ui.show_whisper_trades = false;
        }
        let show_whispers = self.ange_ui.show_whisper_trades;
        let ange_connected = self.snap.ange_connected;
        let ange_logging_in = self.snap.ange_logging_in;
        let ange_refreshing = self.snap.ange_refreshing;
        let overflow_open = self.ange_ui.overflow_open;

        // Clean top bar for Sales History
        let mut left_bar = div()
            .flex()
            .items_center()
            .gap(px(10.0))
            .child(self.icon_raw("Hinekora's Lock", 20.0))
            .child(
                div()
                    .font_family("Georgia")
                    .text_size(px(16.0))
                    .font_weight(FontWeight::BOLD)
                    .text_color(rgb(GOLD_HI))
                    .child("Ange Sales History"),
            );

        if trades_count > 0 {
            let active = show_whispers;
            left_bar = left_bar.child(
                div()
                    .id("ange-whisper-toggle")
                    .px(px(10.0))
                    .py(px(4.5))
                    .rounded(px(4.0))
                    .cursor_pointer()
                    .border_1()
                    .bg(rgb(if active { GOLD_DARK } else { 0x16130f }))
                    .border_color(rgb(if active { GOLD } else { BORDER }))
                    .text_size(px(12.5))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(rgb(if active { GOLD_HI } else { TEXT_SOFT }))
                    .hover(|s| s.border_color(rgb(GOLD)).text_color(rgb(GOLD_HI)))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.ange_ui.show_whisper_trades = !this.ange_ui.show_whisper_trades;
                        this.ange_ui.overflow_open = false;
                        cx.notify();
                    }))
                    .child(format!("Whisper Trades ({trades_count})")),
            );
        }

        let mut right_bar = div().flex().items_center().gap(px(8.0));

        if ange_connected {
            right_bar = right_bar
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.0))
                        .px(px(10.0))
                        .py(px(4.0))
                        .rounded_full()
                        .bg(rgb(0x122116))
                        .border_1()
                        .border_color(rgb(0x285a35))
                        .child(div().size(px(7.0)).rounded_full().bg(rgb(GREEN)))
                        .child(
                            div()
                                .text_size(px(12.0))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(rgb(TEXT_SOFT))
                                .child("Connected"),
                        ),
                )
                .child(
                    poe_btn("ange-refresh-btn")
                        .px(px(10.0))
                        .py(px(4.5))
                        .child(if ange_refreshing {
                            "↻ Syncing…"
                        } else {
                            "↻ Refresh"
                        })
                        .on_click(cx.listener(|this, _, _, cx| {
                            if !this.snap.ange_refreshing {
                                let _ = this
                                    .cmd_tx
                                    .send(WebCmd::RefreshAngeSales { force: true });
                                this.show_toast("Refreshing Ange sales…", GOLD);
                                cx.notify();
                            }
                        })),
                );
        } else if ange_logging_in {
            right_bar = right_bar.child(
                div()
                    .px(px(10.0))
                    .py(px(4.0))
                    .rounded_full()
                    .bg(rgb(0x241d10))
                    .border_1()
                    .border_color(rgb(0x664e22))
                    .text_size(px(12.0))
                    .text_color(rgb(AMBER))
                    .child("Waiting for sign-in…"),
            );
        }

        // Compact `⋯` overflow menu for Whisper log scan & CSV export
        let all_trades_export = self.trades_ui.trades().to_vec();
        let mut overflow_wrap = div().relative().child(
            poe_btn("ange-overflow-btn")
                .px(px(9.0))
                .py(px(4.5))
                .child("⋯")
                .on_click(cx.listener(|this, _, _, cx| {
                    this.ange_ui.overflow_open = !this.ange_ui.overflow_open;
                    cx.notify();
                })),
        );
        if overflow_open {
            let scanning = self.snap.trades_scanning;
            overflow_wrap = overflow_wrap.child(
                div()
                    .id("ange-overflow-menu")
                    .absolute()
                    .top(px(34.0))
                    .right(px(0.0))
                    .w(px(192.0))
                    .occlude()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| {
                        cx.stop_propagation();
                    })
                    .p(px(6.0))
                    .rounded(px(6.0))
                    .bg(rgb(0x16130f))
                    .border_1()
                    .border_color(rgb(BORDER_HI))
                    .shadow(vec![BoxShadow {
                        color: rgba(0x000000bb).into(),
                        offset: point(px(0.0), px(8.0)),
                        blur_radius: px(22.0),
                        spread_radius: px(0.0),
                    }])
                    .flex()
                    .flex_col()
                    .gap(px(4.0))
                    .child(
                        div()
                            .id("ange-ov-scan-client")
                            .px(px(10.0))
                            .py(px(6.0))
                            .rounded(px(4.0))
                            .cursor_pointer()
                            .text_size(px(12.5))
                            .text_color(rgb(TEXT))
                            .hover(|s| s.bg(rgb(CARD_2)).text_color(rgb(GOLD_HI)))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.ange_ui.overflow_open = false;
                                if !this.snap.trades_scanning {
                                    let _ = this.cmd_tx.send(WebCmd::ScanClientLogTrades);
                                    this.show_toast("Scanning Client.txt for whisper trades…", GOLD);
                                }
                                cx.notify();
                            }))
                            .child(if scanning {
                                "Scanning Client.txt…"
                            } else {
                                "Scan Client.txt"
                            }),
                    )
                    .child(
                        div()
                            .id("ange-ov-export-csv")
                            .px(px(10.0))
                            .py(px(6.0))
                            .rounded(px(4.0))
                            .cursor_pointer()
                            .text_size(px(12.5))
                            .text_color(rgb(TEXT))
                            .hover(|s| s.bg(rgb(CARD_2)).text_color(rgb(GOLD_HI)))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.ange_ui.overflow_open = false;
                                let dest = trades_export_csv_path(
                                    &this.state_dir,
                                    &this.snap.league,
                                );
                                match export_trades_csv(&dest, &all_trades_export) {
                                    Ok(n) => {
                                        this.show_toast(
                                            format!("Exported {n} trades to CSV"),
                                            GREEN,
                                        );
                                    }
                                    Err(e) => {
                                        this.show_toast(
                                            format!("CSV export failed: {e}"),
                                            RED_BRIGHT,
                                        );
                                    }
                                }
                                cx.notify();
                            }))
                            .child("Export Trades CSV"),
                    ),
            );
        }
        right_bar = right_bar.child(overflow_wrap);

        let top_bar = div()
            .w_full()
            .h(px(44.0))
            .px(px(14.0))
            .rounded(px(6.0))
            .bg(rgb(0x14120f))
            .border_1()
            .border_color(rgb(BORDER))
            .flex()
            .items_center()
            .justify_between()
            .gap(px(10.0))
            .child(left_bar)
            .child(right_bar);

        let body = if show_whispers {
            self.render_trades_view(window, cx)
        } else {
            self.render_ange_sales_body(window, cx)
        };

        div()
            .w_full()
            .flex()
            .flex_col()
            .gap(px(12.0))
            .child(top_bar)
            .child(body)
    }

    fn render_ange_sales_body(&self, window: &Window, cx: &mut Context<Self>) -> Div {
        let ange_connected = self.snap.ange_connected;
        let ange_logging_in = self.snap.ange_logging_in;
        let ange_refreshing = self.snap.ange_refreshing;
        let Some(snap) = self.merchant_ui.ange_snapshot() else {
            return poe_card()
                .py(px(40.0))
                .px(px(28.0))
                .flex()
                .flex_col()
                .items_center()
                .gap(px(12.0))
                .child(
                    div()
                        .font_family("Georgia")
                        .text_size(px(18.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgb(GOLD_HI))
                        .child(if ange_connected {
                            "No Ange sales yet"
                        } else {
                            "Sign in to see your Ange sales"
                        }),
                )
                .child(
                    div()
                        .max_w(px(460.0))
                        .text_size(px(13.0))
                        .text_color(rgb(MUTED))
                        .child(if ange_connected {
                            "Refresh to pull your latest completed Merchant sales."
                        } else {
                            "Connect your Path of Exile account to track completed Merchant sales automatically."
                        }),
                )
                .child(if ange_connected {
                    poe_primary_btn(
                        "ange-empty-refresh",
                        if ange_refreshing {
                            "Refreshing…"
                        } else {
                            "Refresh Sales"
                        },
                    )
                    .on_click(cx.listener(|this, _, _, cx| {
                        if !this.snap.ange_refreshing {
                            let _ = this
                                .cmd_tx
                                .send(WebCmd::RefreshAngeSales { force: true });
                            this.show_toast("Refreshing Ange sales…", GOLD);
                            cx.notify();
                        }
                    }))
                    .into_any_element()
                } else if ange_logging_in {
                    div()
                        .px(px(12.0))
                        .py(px(6.0))
                        .rounded(px(4.0))
                        .bg(rgb(0x241d10))
                        .border_1()
                        .border_color(rgb(0x664e22))
                        .text_size(px(12.5))
                        .text_color(rgb(AMBER))
                        .child("Waiting for sign-in…")
                        .into_any_element()
                } else {
                    poe_primary_btn("ange-empty-signin", "Sign in to PoE")
                        .on_click(cx.listener(|this, _, _, cx| {
                            if !this.snap.ange_logging_in {
                                let _ = this.cmd_tx.send(WebCmd::AngeLogin);
                                this.show_toast("Opening PoE sign-in window…", GOLD);
                                cx.notify();
                            }
                        }))
                        .into_any_element()
                });
        };

        let summary = summarize_ange_sales_local(&snap.sales);

        // 1. 3 Clean KPI Cards: Today | Last 24 Hours | Last 100 Sales (with Divine Orb icons)
        let kpi_strip = div()
            .grid()
            .grid_cols(3)
            .gap(px(12.0))
            .child(ange_kpi_card(
                "Today",
                &fmt_ange_div(summary.today_div),
                self.div_icon(20.0),
                &format!("{} sold", summary.today_count),
                GREEN,
            ))
            .child(ange_kpi_card(
                "Last 24 Hours",
                &fmt_ange_div(summary.h24_div),
                self.div_icon(20.0),
                &format!("{} sold", summary.h24_count),
                GOLD_HI,
            ))
            .child(ange_kpi_card(
                "Last 100 Sales",
                &fmt_ange_div(summary.total_div),
                self.div_icon(20.0),
                &format!("{} sold", summary.total_count),
                GOLD,
            ));

        // 2. Clickable Slot Filter Chips + `/ Search sales`
        let selected_slot = self.ange_ui.selected_slot.as_deref();
        let mut slot_row = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(6.0))
            .child(
                div()
                    .id("ange-slot-all")
                    .px(px(10.0))
                    .py(px(4.0))
                    .rounded_full()
                    .cursor_pointer()
                    .border_1()
                    .bg(rgb(if selected_slot.is_none() {
                        GOLD_DARK
                    } else {
                        0x15120f
                    }))
                    .border_color(rgb(if selected_slot.is_none() {
                        GOLD
                    } else {
                        BORDER
                    }))
                    .text_size(px(12.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(rgb(if selected_slot.is_none() {
                        GOLD_HI
                    } else {
                        TEXT_SOFT
                    }))
                    .hover(|s| s.border_color(rgb(GOLD)))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.ange_ui.selected_slot = None;
                        cx.notify();
                    }))
                    .child("All"),
            );

        for (i, (slot, cnt, div_val)) in summary.by_slot.iter().take(10).enumerate() {
            let active = selected_slot == Some(slot.as_str());
            let slot_click = slot.clone();
            slot_row = slot_row.child(
                div()
                    .id(("ange-slot-chip", i))
                    .px(px(10.0))
                    .py(px(4.0))
                    .rounded_full()
                    .cursor_pointer()
                    .border_1()
                    .bg(rgb(if active { GOLD_DARK } else { 0x15120f }))
                    .border_color(rgb(if active { GOLD } else { BORDER }))
                    .text_size(px(12.0))
                    .font_weight(if active {
                        FontWeight::SEMIBOLD
                    } else {
                        FontWeight::NORMAL
                    })
                    .text_color(rgb(if active { GOLD_HI } else { TEXT_SOFT }))
                    .hover(|s| s.border_color(rgb(GOLD)))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if this.ange_ui.selected_slot.as_deref() == Some(slot_click.as_str()) {
                            this.ange_ui.selected_slot = None;
                        } else {
                            this.ange_ui.selected_slot = Some(slot_click.clone());
                        }
                        cx.notify();
                    }))
                    .child(format!("{slot} ({cnt}) · {}", fmt_ange_div(*div_val))),
            );
        }

        let search_box = self.render_ange_search_box(window, cx);

        let filter_bar = div()
            .w_full()
            .flex()
            .flex_wrap()
            .items_center()
            .justify_between()
            .gap(px(10.0))
            .child(slot_row)
            .child(div().w(px(260.0)).child(search_box));

        // 3. Filtered Sales Table (Time · Item · Slot · Price + expandable mod details)
        let query_low = self.ange_ui.search_query.trim().to_ascii_lowercase();
        let filtered_sales: Vec<&AngeSale> = snap
            .sales
            .iter()
            .filter(|s| {
                if let Some(wanted) = selected_slot {
                    let s_slot = if s.slot_label.trim().is_empty() {
                        "Other"
                    } else {
                        s.slot_label.trim()
                    };
                    if !s_slot.eq_ignore_ascii_case(wanted) {
                        return false;
                    }
                }
                sale_matches_query(s, &query_low)
            })
            .collect();

        let clearing_pill = compute_slot_clearing_stats(&filtered_sales).map(|st| {
            let scope = selected_slot.unwrap_or("All Slots");
            let label = format!(
                "{scope} · {} sold · med {} · avg {}",
                st.count,
                fmt_ange_div(st.median_div),
                fmt_ange_div(st.avg_div)
            );
            div()
                .flex()
                .items_center()
                .child(
                    div()
                        .px(px(10.5))
                        .py(px(4.0))
                        .rounded_full()
                        .bg(rgb(0x161411))
                        .border_1()
                        .border_color(rgb(0x4a3b24))
                        .font_family("Consolas")
                        .text_size(px(12.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgb(GOLD_HI))
                        .child(label),
                )
        });

        let table_header = div()
            .w_full()
            .px(px(14.0))
            .py(px(9.0))
            .bg(rgb(RECESS_BG))
            .border_b_1()
            .border_color(rgb(BORDER))
            .flex()
            .items_center()
            .gap(px(12.0))
            .text_size(px(12.0))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(rgb(MUTED))
            .child(div().w(px(136.0)).flex_shrink_0().child("Time"))
            .child(div().flex_1().min_w_0().child("Item"))
            .child(div().w(px(116.0)).flex_shrink_0().child("Slot"))
            .child(
                div()
                    .w(px(124.0))
                    .flex_shrink_0()
                    .flex()
                    .justify_end()
                    .child("Price"),
            )
            .child(
                div()
                    .id("ange-toggle-all-details")
                    .w(px(80.0))
                    .flex_shrink_0()
                    .flex()
                    .justify_end()
                    .cursor_pointer()
                    .text_color(rgb(if self.ange_ui.expand_all_details {
                        GOLD_HI
                    } else {
                        DIM
                    }))
                    .hover(|s| s.text_color(rgb(GOLD_HI)))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.ange_ui.expand_all_details = !this.ange_ui.expand_all_details;
                        cx.notify();
                    }))
                    .child(if self.ange_ui.expand_all_details {
                        "Details ▾"
                    } else {
                        "Details ▸"
                    }),
            );

        let mut rows_col = div().flex().flex_col();
        if filtered_sales.is_empty() {
            rows_col = rows_col.child(
                div()
                    .py(px(28.0))
                    .px(px(16.0))
                    .text_size(px(13.5))
                    .text_color(rgb(MUTED))
                    .child("No sales match the current filter."),
            );
        } else {
            for (idx, sale) in filtered_sales.iter().enumerate() {
                let expanded = self.ange_ui.expand_all_details
                    || self.ange_ui.expanded_sale_ids.contains(&sale.id);
                rows_col = rows_col.child(self.render_ange_sale_row(idx, sale, expanded, cx));
            }
        }

        let table_card = poe_card()
            .p(px(0.0))
            .overflow_hidden()
            .flex()
            .flex_col()
            .child(table_header)
            .child(
                div()
                    .id("ange-sales-scroll")
                    .max_h(px(560.0))
                    .overflow_y_scroll()
                    .child(rows_col),
            );

        div()
            .w_full()
            .flex()
            .flex_col()
            .gap(px(12.0))
            .child(kpi_strip)
            .child(filter_bar)
            .when_some(clearing_pill, |d, pill| d.child(pill))
            .child(table_card)
    }

    fn render_ange_search_box(&self, window: &Window, cx: &mut Context<Self>) -> Div {
        let focused = self.ange_search_focus.is_focused(window);
        let has_query = !self.ange_ui.search_query.is_empty();

        div().w_full().child(
            div()
                .id("ange-search-box")
                .track_focus(&self.ange_search_focus)
                .w_full()
                .h(px(32.0))
                .px(px(10.0))
                .rounded(px(5.0))
                .bg(rgb(RECESS_BG))
                .border_1()
                .border_color(rgb(if focused { GOLD } else { BORDER }))
                .cursor_text()
                .flex()
                .items_center()
                .justify_between()
                .gap(px(6.0))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, window, cx| {
                        window.focus(&this.ange_search_focus);
                        cx.notify();
                    }),
                )
                .on_key_down(cx.listener(|this, ev: &KeyDownEvent, window, cx| {
                    let ks = &ev.keystroke;
                    if ks.modifiers.control && ks.key.eq_ignore_ascii_case("a") {
                        this.ange_ui.search_query.clear();
                        cx.notify();
                        cx.stop_propagation();
                        return;
                    }
                    if ks.modifiers.control && ks.key.eq_ignore_ascii_case("v") {
                        if let Some(txt) = cx.read_from_clipboard().and_then(|c| c.text()) {
                            this.ange_ui.search_query.push_str(txt.trim());
                            cx.notify();
                        }
                        cx.stop_propagation();
                        return;
                    }
                    match ks.key.as_str() {
                        "backspace" => {
                            if ks.modifiers.control {
                                this.ange_ui.search_query.clear();
                            } else {
                                this.ange_ui.search_query.pop();
                            }
                            cx.notify();
                            cx.stop_propagation();
                        }
                        "escape" => {
                            if !this.ange_ui.search_query.is_empty() {
                                this.ange_ui.search_query.clear();
                            } else {
                                window.focus(&this.root_focus);
                            }
                            cx.notify();
                            cx.stop_propagation();
                        }
                        "space" if !ks.modifiers.control && !ks.modifiers.alt => {
                            this.ange_ui.search_query.push(' ');
                            cx.notify();
                            cx.stop_propagation();
                        }
                        _ if !ks.modifiers.control
                            && !ks.modifiers.alt
                            && !ks.modifiers.platform =>
                        {
                            if let Some(ch) = ks.key_char.as_deref()
                                && !ch.chars().any(char::is_control)
                            {
                                this.ange_ui.search_query.push_str(ch);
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
                        .flex_1()
                        .child(div().text_size(px(12.5)).text_color(rgb(MUTED)).child("/"))
                        .child(if !has_query {
                            div()
                                .flex()
                                .items_center()
                                .when(focused, |d| {
                                    d.child(
                                        div()
                                            .w(px(1.5))
                                            .h(px(14.0))
                                            .mr(px(2.0))
                                            .bg(rgb(GOLD_HI)),
                                    )
                                })
                                .child(
                                    div()
                                        .text_size(px(12.5))
                                        .text_color(rgb(DIM))
                                        .child("Search sales…"),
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
                                        .child(self.ange_ui.search_query.clone()),
                                )
                                .when(focused, |d| {
                                    d.child(
                                        div()
                                            .w(px(1.5))
                                            .h(px(14.0))
                                            .ml(px(1.5))
                                            .bg(rgb(GOLD_HI)),
                                    )
                                })
                        }),
                )
                .when(has_query, |d| {
                    d.child(
                        div()
                            .id("ange-search-clear")
                            .px(px(5.0))
                            .cursor_pointer()
                            .text_size(px(12.0))
                            .text_color(rgb(MUTED))
                            .hover(|s| s.text_color(rgb(GOLD_HI)))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.ange_ui.search_query.clear();
                                cx.notify();
                            }))
                            .child("×"),
                    )
                }),
        )
    }
    fn render_ange_sale_row(
        &self,
        idx: usize,
        sale: &AngeSale,
        expanded: bool,
        cx: &mut Context<LedgerApp>,
    ) -> Div {
        let time_str = format_ange_sale_time(&sale.time_utc);
        let title = if !sale.item_name.trim().is_empty() {
            sale.item_name.clone()
        } else {
            sale.base_type.clone()
        };
        let sub_base = if !sale.item_name.trim().is_empty()
            && !sale.base_type.trim().is_empty()
            && !sale.item_name.eq_ignore_ascii_case(&sale.base_type)
        {
            if sale.ilvl > 0 {
                format!("{} · i{}", sale.base_type, sale.ilvl)
            } else {
                sale.base_type.clone()
            }
        } else if sale.ilvl > 0 {
            format!("i{}", sale.ilvl)
        } else {
            String::new()
        };

        let price_col = if sale.price_div >= 5.0 {
            GOLD_HI
        } else if sale.price_div >= 1.0 {
            GREEN
        } else {
            TEXT_SOFT
        };
        let price_sub = if sale.price_currency.eq_ignore_ascii_case("divine") || sale.price_div <= 0.0
        {
            String::new()
        } else {
            format!("({:.2}d)", sale.price_div)
        };
        let price_icon = self
            .currency_icon_for_label(&sale.price_currency, 16.0)
            .or_else(|| self.currency_icon_for_label(&sale.price_label, 16.0));

        let row_bg = if idx.is_multiple_of(2) {
            0x14110d
        } else {
            0x110e0b
        };
        let sale_id = sale.id.clone();
        let has_mods = !sale.mods.is_empty();

        let stat_pills = format_ange_sale_stat_pills(sale);
        let has_meta_line = !sub_base.is_empty() || !stat_pills.is_empty();

        let mut wrapper = div()
            .w_full()
            .bg(rgb(row_bg))
            .border_b_1()
            .border_color(rgba(0x32291e66))
            .flex()
            .flex_col();

        wrapper = wrapper.child(
            div()
                .id(("ange-sale-row", idx))
                .w_full()
                .px(px(14.0))
                .py(px(9.5))
                .cursor_pointer()
                .hover(|s| s.bg(rgba(0xc8aa6e0c)))
                .flex()
                .items_center()
                .gap(px(12.0))
                .on_click(cx.listener(move |this, _, _, cx| {
                    if !this.ange_ui.expanded_sale_ids.remove(&sale_id) {
                        this.ange_ui.expanded_sale_ids.insert(sale_id.clone());
                    }
                    cx.notify();
                }))
                .child(
                    div()
                        .w(px(136.0))
                        .flex_shrink_0()
                        .font_family("Consolas")
                        .text_size(px(12.5))
                        .text_color(rgb(MUTED))
                        .truncate()
                        .child(time_str),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap(px(2.0))
                        .child(
                            div()
                                .font_family("Georgia")
                                .text_size(px(13.5))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(rgb(GOLD_HI))
                                .truncate()
                                .child(title),
                        )
                        .when(has_meta_line, |d| {
                            let mut meta_row = div()
                                .flex()
                                .flex_wrap()
                                .items_center()
                                .gap(px(5.0));
                            if !sub_base.is_empty() {
                                meta_row = meta_row.child(
                                    div()
                                        .text_size(px(12.0))
                                        .text_color(rgb(MUTED))
                                        .truncate()
                                        .child(sub_base),
                                );
                            }
                            for (lbl, col) in stat_pills {
                                meta_row = meta_row.child(
                                    div()
                                        .px(px(5.5))
                                        .py(px(1.0))
                                        .rounded(px(3.5))
                                        .bg(rgba((col << 8) | 0x1a))
                                        .border_1()
                                        .border_color(rgba((col << 8) | 0x55))
                                        .font_family("Consolas")
                                        .text_size(px(10.5))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(rgb(col))
                                        .child(lbl),
                                );
                            }
                            d.child(meta_row)
                        }),
                )
                .child(
                    div().w(px(116.0)).flex_shrink_0().child(
                        div()
                            .px(px(8.5))
                            .py(px(2.5))
                            .rounded_full()
                            .bg(rgb(0x131c24))
                            .border_1()
                            .border_color(rgb(0x29445c))
                            .text_size(px(12.0))
                            .text_color(rgb(BLUE))
                            .truncate()
                            .child(SharedString::from(if sale.slot_label.is_empty() {
                                "Other".to_string()
                            } else {
                                sale.slot_label.clone()
                            })),
                    ),
                )
                .child(
                    div()
                        .w(px(124.0))
                        .flex_shrink_0()
                        .flex()
                        .flex_col()
                        .items_end()
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(5.0))
                                .child(
                                    div()
                                        .font_family("Consolas")
                                        .text_size(px(13.5))
                                        .font_weight(FontWeight::BOLD)
                                        .text_color(rgb(price_col))
                                        .child(sale.price_label.clone()),
                                )
                                .when_some(price_icon, |d, icon| d.child(icon)),
                        )
                        .when(!price_sub.is_empty(), |d| {
                            d.child(
                                div()
                                    .font_family("Consolas")
                                    .text_size(px(12.0))
                                    .text_color(rgb(DIM))
                                    .child(price_sub),
                            )
                        }),
                )
                .child(
                    div()
                        .w(px(80.0))
                        .flex_shrink_0()
                        .flex()
                        .justify_end()
                        .text_size(px(12.0))
                        .text_color(rgb(if has_mods { MUTED } else { DIM }))
                        .child(if !has_mods {
                            "—"
                        } else if expanded {
                            "Hide ▾"
                        } else {
                            "Mods ▸"
                        }),
                ),
        );

        if expanded && has_mods {
            wrapper = wrapper.child(
                div()
                    .w_full()
                    .px(px(24.0))
                    .py(px(8.0))
                    .bg(rgb(RECESS_BG))
                    .border_t_1()
                    .border_color(rgba(0x32291e55))
                    .flex()
                    .flex_wrap()
                    .gap(px(8.0))
                    .children(sale.mods.iter().map(|m| {
                        div()
                            .px(px(8.5))
                            .py(px(3.5))
                            .rounded(px(4.0))
                            .bg(rgb(0x16141a))
                            .border_1()
                            .border_color(rgb(0x2e2620))
                            .text_size(px(12.5))
                            .text_color(rgb(TEXT_SOFT))
                            .child(m.clone())
                    })),
            );
        }

        wrapper
    }
}

fn ange_kpi_card(
    title: &str,
    headline: &str,
    icon: AnyElement,
    sub: &str,
    accent: u32,
) -> Div {
    poe_card()
        .py(px(13.0))
        .px(px(16.0))
        .flex()
        .flex_col()
        .gap(px(4.0))
        .child(
            div()
                .text_size(px(12.5))
                .font_weight(FontWeight::MEDIUM)
                .text_color(rgb(MUTED))
                .child(title.to_string()),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(8.0))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.0))
                        .child(
                            div()
                                .font_family("Georgia")
                                .text_size(px(24.0))
                                .font_weight(FontWeight::BOLD)
                                .text_color(rgb(accent))
                                .child(headline.to_string()),
                        )
                        .child(icon),
                )
                .child(
                    div()
                        .text_size(px(13.0))
                        .text_color(rgb(TEXT_SOFT))
                        .child(sub.to_string()),
                ),
        )
}

#[allow(dead_code)]
const _: u32 = RED;

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::FixedOffset;

    fn mk_sale(id: &str, time_utc: &str, div: f64, slot: &str) -> AngeSale {
        AngeSale {
            id: id.into(),
            time_utc: time_utc.into(),
            item_name: format!("Item {id}"),
            base_type: "Sekhema Sandals".into(),
            slot_label: slot.into(),
            ilvl: 82,
            rarity: "Rare".into(),
            price_amount: div,
            price_currency: "divine".into(),
            price_label: format!("{div}d"),
            price_div: div,
            mods: vec!["35% increased Movement Speed".into()],
            ..Default::default()
        }
    }

    #[test]
    fn ange_today_uses_local_calendar_date_across_utc_midnight() {
        // EST (UTC-5): local time is 2026-12-22 20:00:00-05:00 == 2026-12-23T01:00:00Z.
        // In UTC, the date has already rolled over to Dec 23!
        let est = FixedOffset::west_opt(5 * 3600).unwrap();
        let now_local = est.with_ymd_and_hms(2026, 12, 22, 20, 0, 0).unwrap();

        let sales = vec![
            // 2026-12-22 18:00 EST (2026-12-22T23:00:00Z): Today in EST, yesterday in UTC!
            mk_sale("s1", "2026-12-22T23:00:00Z", 12.0, "Boots"),
            // 2026-12-22 19:30 EST (2026-12-23T00:30:00Z): Today in both EST and UTC
            mk_sale("s2", "2026-12-23T00:30:00Z", 8.0, "Focus"),
            // 2026-12-21 22:00 EST (2026-12-22T03:00:00Z): Yesterday in EST (still inside 24h)
            mk_sale("s3", "2026-12-22T03:00:00Z", 5.0, "Boots"),
        ];

        let summary = summarize_ange_sales_in_tz(&sales, now_local);
        assert_eq!(summary.today_count, 2, "both Dec 22 local sales must count as Today");
        assert!((summary.today_div - 20.0).abs() < 1e-6);
        assert_eq!(summary.h24_count, 3);
        assert!((summary.h24_div - 25.0).abs() < 1e-6);
        assert_eq!(summary.total_count, 3);
        assert!((summary.total_div - 25.0).abs() < 1e-6);
        assert_eq!(summary.by_slot[0].0, "Boots");
        assert!((summary.by_slot[0].2 - 17.0).abs() < 1e-6);
    }

    #[test]
    fn ange_sales_ui_state_defaults_cleanly() {
        let state = AngeUiState::default();
        assert!(!state.show_whisper_trades);
        assert!(state.selected_slot.is_none());
        assert!(state.search_query.is_empty());
    }

    #[test]
    fn k24b_ange_stat_pills_clearing_stats_and_query_matching() {
        let mut s1 = mk_sale("g1", "2026-12-22T23:00:00Z", 18.0, "Gloves");
        s1.sockets = 2;
        s1.quality = 21;
        s1.energy_shield = 335;
        s1.fractured = true;

        let mut s2 = mk_sale("g2", "2026-12-22T23:30:00Z", 23.0, "Gloves");
        s2.sockets = 3;
        s2.quality = 60;
        s2.armour = 525;
        s2.weapon_dps = 610.4;
        s2.corrupted = true;

        let mut s3 = mk_sale("g3", "2026-12-23T00:00:00Z", 19.3, "Gloves");
        s3.evasion = 410;

        let pills1: Vec<String> = format_ange_sale_stat_pills(&s1)
            .into_iter()
            .map(|(l, _)| l)
            .collect();
        assert_eq!(pills1, vec!["2S", "Q21%", "335 ES", "FRAC"]);

        let pills2: Vec<String> = format_ange_sale_stat_pills(&s2)
            .into_iter()
            .map(|(l, _)| l)
            .collect();
        assert_eq!(pills2, vec!["3S", "Q60%", "610 DPS", "525 AR", "CORR"]);

        // Search queries match sockets, quality, fractured, corrupted, and stats
        assert!(sale_matches_query(&s1, "2s"));
        assert!(sale_matches_query(&s1, "fractured"));
        assert!(sale_matches_query(&s1, "335 es"));
        assert!(!sale_matches_query(&s1, "corrupted"));
        assert!(sale_matches_query(&s2, "q60"));
        assert!(sale_matches_query(&s2, "corrupted"));
        assert!(sale_matches_query(&s2, "610 dps"));

        // Per-slot median & average clearing stats (odd and even counts)
        let refs_odd = vec![&s1, &s2, &s3];
        let stats_odd = compute_slot_clearing_stats(&refs_odd).expect("stats");
        assert_eq!(stats_odd.count, 3);
        assert!((stats_odd.median_div - 19.3).abs() < 1e-6);
        assert!((stats_odd.avg_div - 20.1).abs() < 1e-6);

        let refs_even = vec![&s1, &s2];
        let stats_even = compute_slot_clearing_stats(&refs_even).expect("stats");
        assert_eq!(stats_even.count, 2);
        assert!((stats_even.median_div - 20.5).abs() < 1e-6);
        assert!((stats_even.avg_div - 20.5).abs() < 1e-6);
    }
}
