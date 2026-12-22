//! Native Ad-Free GPUI (`gpui 0.2.2`) Trade Tracker view for `PoE2 Crafting Bench`.
//!
//! Backed by `poe2_merchant::TradesCache` (mtime-cached per-league `trades.jsonl` with
//! zero idle disk I/O), `summarize_trades`, and `export_trades_csv`.
//!
//! Rendered as the `Trade Tracker` sub-tab inside the Market view so the top nav bar
//! stays clean while Market Exchange + Trade Tracker live side-by-side.

#![cfg(windows)]

use crate::gpui_app::{
    AMBER, BLUE, BORDER, BORDER_HI, CARD_2, DIM, GOLD, GOLD_DARK, GOLD_DIM, GOLD_HI, GREEN,
    LedgerApp, MUTED, RECESS_BG, TEXT, TEXT_SOFT, poe_btn, poe_card, poe_seg, seg_btn, status_pill,
};
use crate::web::WebCmd;
use chrono::{DateTime, Local, Utc};
use gpui::{
    Context, Div, FontWeight, KeyDownEvent, MouseButton, SharedString, Stateful, Window, div,
    prelude::*, px, rgb, rgba,
};
use poe2_merchant::paths::trades_export_csv_path;
use poe2_merchant::trades::{
    TradeDayGroup, TradeDisplayUnit, TradeRecord, TradeSide, TradeSource, TradeTimeWindow,
    TradesCache, export_trades_csv, summarize_trades,
};
use std::collections::HashSet;
use std::path::Path;

const RED_BRIGHT: u32 = 0xff5e57;
const ROW_BG: u32 = 0x13110e;
const ROW_BORDER: u32 = 0x241e16;
const KPI_BG: u32 = 0x161310;
const DAY_HDR_BG: u32 = 0x191510;

const COL_PLAYER_W: f32 = 148.0;
const COL_SOURCE_W: f32 = 94.0;
const COL_DUR_W: f32 = 76.0;
const COL_TIME_W: f32 = 88.0;

#[derive(Debug)]
pub struct TradesUiState {
    pub unit: TradeDisplayUnit,
    pub window: TradeTimeWindow,
    pub search_query: String,
    pub collapsed_days: HashSet<String>,
    pub export_status: Option<String>,
    last_seen_seq: u64,
    cache: TradesCache,
}

impl Default for TradesUiState {
    fn default() -> Self {
        Self {
            unit: TradeDisplayUnit::Div,
            window: TradeTimeWindow::Days30,
            search_query: String::new(),
            collapsed_days: HashSet::new(),
            export_status: None,
            last_seen_seq: 0,
            cache: TradesCache::new(),
        }
    }
}

impl TradesUiState {
    /// Mtime-cached loader for per-league `trades.jsonl` (zero idle disk I/O).
    pub fn ensure_loaded(
        &mut self,
        state_dir: &Path,
        league: &str,
        trades_seq: u64,
        force: bool,
    ) {
        let seq_changed = trades_seq != self.last_seen_seq;
        if seq_changed {
            self.last_seen_seq = trades_seq;
        }
        self.cache.ensure_loaded(state_dir, league, force || seq_changed);
    }

    pub fn trades(&self) -> &[TradeRecord] {
        self.cache.trades()
    }

    pub fn count(&self) -> usize {
        self.cache.count()
    }
}

fn format_local_clock(ts_utc: &str) -> String {
    if let Ok(dt) = DateTime::parse_from_rfc3339(ts_utc.trim()) {
        dt.with_timezone(&Local).format("%I:%M %p").to_string()
    } else {
        "—".to_string()
    }
}

fn short_currency_label(curr: &str) -> &'static str {
    match curr.trim().to_ascii_lowercase().as_str() {
        "divine orb" | "divine" | "div" => "Div",
        "chaos orb" | "chaos" => "Chaos",
        "exalted orb" | "exalted" | "ex" => "Ex",
        "orb of annulment" | "annul" => "Annul",
        "mirror of kalandra" | "mirror" => "Mirror",
        "regal orb" | "regal" => "Regal",
        "vaal orb" | "vaal" => "Vaal",
        "orb of alchemy" | "alch" => "Alch",
        _ => "",
    }
}

impl LedgerApp {
    /// Refresh trades cache for the active league (mtime-throttled).
    pub(crate) fn ensure_trades_ready(&mut self) {
        let state_dir = self.state_dir.clone();
        let league = self.snap.league.clone();
        let seq = self.snap.trades_seq;
        self.trades_ui.ensure_loaded(&state_dir, &league, seq, false);
    }

    pub(crate) fn render_trades_view(&mut self, window: &Window, cx: &mut Context<Self>) -> Div {
        self.ensure_trades_ready();

        let unit = self.trades_ui.unit;
        let time_window = self.trades_ui.window;
        let scanning = self.snap.trades_scanning;
        let scan_status = self.snap.trades_status.clone();
        let export_status = self.trades_ui.export_status.clone();

        let cpd = if self.snap.chaos_per_div > 0.0 {
            self.snap.chaos_per_div
        } else {
            25.0
        };
        let epd = if self.snap.ex_per_div > 0.0 {
            self.snap.ex_per_div
        } else {
            100.0
        };

        let summary = summarize_trades(
            self.trades_ui.trades(),
            time_window,
            &self.trades_ui.search_query,
            Utc::now(),
        );

        let units = [
            TradeDisplayUnit::Div,
            TradeDisplayUnit::Chaos,
            TradeDisplayUnit::Ex,
        ];
        let windows = [
            TradeTimeWindow::Today,
            TradeTimeWindow::Days7,
            TradeTimeWindow::Days30,
            TradeTimeWindow::All,
        ];

        // 1. Top Hero KPI Card
        let earned_str = unit.format_amount(summary.total_earned_div, cpd, epd);
        let spent_str = unit.format_amount(summary.total_spent_div, cpd, epd);
        let profit_str = unit.format_signed_amount(summary.profit_div, cpd, epd);
        let profit_color = if summary.profit_div >= -1e-6 {
            GREEN
        } else {
            RED_BRIGHT
        };
        let orb_name = unit.orb_name();

        let filtered_for_export: Vec<TradeRecord> = summary
            .by_day
            .iter()
            .flat_map(|g| g.trades.iter().cloned())
            .collect();

        let hero_card = poe_card()
            .flex()
            .flex_col()
            .gap(px(14.0))
            .border_color(rgb(BORDER_HI))
            // Header row: title + controls
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_start()
                    .justify_between()
                    .gap(px(12.0))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(3.0))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(10.0))
                                    .child(
                                        div()
                                            .font_family("Georgia")
                                            .text_size(px(22.0))
                                            .font_weight(FontWeight::BOLD)
                                            .text_color(rgb(GOLD_HI))
                                            .child("Trade Tracker"),
                                    )
                                    .when(scanning, |d| {
                                        d.child(status_pill(
                                            "Scanning Client.txt…",
                                            Some(GOLD),
                                            GOLD_HI,
                                            0x201a11,
                                            0x5c4a2e,
                                        ))
                                    })
                                    .when(!scanning, |d| {
                                        let badge = format!(
                                            "{} trade{}",
                                            summary.trade_count,
                                            if summary.trade_count == 1 { "" } else { "s" }
                                        );
                                        d.child(status_pill(
                                            &badge, None, MUTED, 0x171410, 0x2e251a,
                                        ))
                                    }),
                            )
                            .child(
                                div()
                                    .text_size(px(12.0))
                                    .text_color(rgb(MUTED))
                                    .child("Keep track of your earnings and spendings"),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .gap(px(8.0))
                            // Unit switcher (Div | Chaos | Ex)
                            .child(poe_seg().children(units.into_iter().enumerate().map(|(i, u)| {
                                seg_btn(("tr-unit", i), u.label(), unit == u).on_click(
                                    cx.listener(move |this, _, _, cx| {
                                        this.trades_ui.unit = u;
                                        cx.notify();
                                    }),
                                )
                            })))
                            // Time window pills (Today | 7d | 30d | All)
                            .child(
                                poe_seg().children(windows.into_iter().enumerate().map(|(i, w)| {
                                    seg_btn(("tr-win", i), w.short_label(), time_window == w)
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.trades_ui.window = w;
                                            cx.notify();
                                        }))
                                })),
                            )
                            // Scan Client.txt button
                            .child(
                                poe_btn("tr-scan-log")
                                    .child(if scanning {
                                        "Scanning…"
                                    } else {
                                        "Scan Client.txt"
                                    })
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        if !this.snap.trades_scanning {
                                            let _ = this.cmd_tx.send(WebCmd::ScanClientLogTrades);
                                            this.show_toast("Scanning Client.txt for trades…", GOLD);
                                            cx.notify();
                                        }
                                    })),
                            )
                            // Export CSV button
                            .child(
                                poe_btn("tr-export-csv")
                                    .child("Export CSV")
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        let dest = trades_export_csv_path(
                                            &this.state_dir,
                                            &this.snap.league,
                                        );
                                        match export_trades_csv(&dest, &filtered_for_export) {
                                            Ok(n) => {
                                                let msg = format!(
                                                    "Exported {n} trades -> {}",
                                                    dest.display()
                                                );
                                                this.trades_ui.export_status = Some(msg.clone());
                                                this.show_toast(msg, GREEN);
                                            }
                                            Err(err) => {
                                                let msg = format!("CSV export failed: {err}");
                                                this.trades_ui.export_status = Some(msg.clone());
                                                this.show_toast(msg, RED_BRIGHT);
                                            }
                                        }
                                        cx.notify();
                                    })),
                            ),
                    ),
            )
            // Subtle gold hairline divider
            .child(div().h(px(1.0)).w_full().bg(rgba(0xc8aa6e38)))
            // 3 Bold KPI cards
            .child(
                div()
                    .flex()
                    .gap(px(14.0))
                    .child(self.render_trade_kpi_card(
                        &earned_str,
                        orb_name,
                        "Total Earnings",
                        GREEN,
                        0x4df27330,
                    ))
                    .child(self.render_trade_kpi_card(
                        &spent_str,
                        orb_name,
                        "Total Spending",
                        RED_BRIGHT,
                        0xff5e5730,
                    ))
                    .child(self.render_trade_kpi_card(
                        &profit_str,
                        orb_name,
                        "Overall Profit",
                        profit_color,
                        if summary.profit_div >= -1e-6 {
                            0x4df27330
                        } else {
                            0xff5e5730
                        },
                    )),
            )
            // Optional status strip (scan or CSV export result)
            .when(scan_status.is_some() || export_status.is_some(), |d| {
                d.child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap(px(12.0))
                        .pt(px(2.0))
                        .when_some(scan_status, |row, st| {
                            row.child(
                                div()
                                    .text_size(px(11.5))
                                    .text_color(rgb(TEXT_SOFT))
                                    .child(SharedString::from(st)),
                            )
                        })
                        .when_some(export_status, |row, ex| {
                            row.child(
                                div()
                                    .text_size(px(11.5))
                                    .text_color(rgb(GREEN))
                                    .child(SharedString::from(ex)),
                            )
                        }),
                )
            });

        // 2. Trade History Card (Search + Collapsible Day Groups)
        let search_bar = self.render_trades_search_bar(window, cx);
        let history_card = poe_card()
            .flex()
            .flex_col()
            .gap(px(12.0))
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
                                    .font_family("Georgia")
                                    .text_size(px(17.0))
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(rgb(GOLD_HI))
                                    .child("Trade History"),
                            )
                            .child(status_pill(
                                time_window.label(),
                                None,
                                MUTED,
                                0x171410,
                                0x2e251a,
                            )),
                    )
                    .child(div().w(px(300.0)).child(search_bar)),
            )
            .child(if summary.by_day.is_empty() {
                div()
                    .py(px(34.0))
                    .px(px(20.0))
                    .rounded(px(6.0))
                    .bg(rgb(RECESS_BG))
                    .border_1()
                    .border_color(rgb(BORDER))
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap(px(6.0))
                    .child(
                        div()
                            .text_size(px(14.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgb(TEXT))
                            .child(if self.trades_ui.search_query.trim().is_empty() {
                                "No trades logged in this window yet"
                            } else {
                                "No trades match your search"
                            }),
                    )
                    .child(
                        div()
                            .text_size(px(12.0))
                            .text_color(rgb(MUTED))
                            .child(
                                "Click \"Scan Client.txt\" to import past trades, or trade in-game to auto-log accepted whispers to trades.jsonl.",
                            ),
                    )
            } else {
                div()
                    .flex()
                    .flex_col()
                    .gap(px(10.0))
                    .children(summary.by_day.iter().enumerate().map(|(day_idx, group)| {
                        self.render_trade_day_group(day_idx, group, unit, cpd, epd, cx)
                    }))
            });

        div()
            .flex()
            .flex_col()
            .gap(px(14.0))
            .child(hero_card)
            .child(history_card)
    }

    fn render_trade_kpi_card(
        &self,
        value_str: &str,
        orb_name: &str,
        label: &str,
        value_color: u32,
        accent_border: u32,
    ) -> Div {
        div()
            .flex_1()
            .min_w(px(190.0))
            .px(px(20.0))
            .py(px(16.0))
            .rounded(px(6.0))
            .bg(rgb(KPI_BG))
            .border_1()
            .border_color(rgba(accent_border))
            .flex()
            .flex_col()
            .gap(px(6.0))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(7.0))
                    .child(
                        div()
                            .font_family("Georgia")
                            .text_size(px(30.0))
                            .font_weight(FontWeight::BOLD)
                            .text_color(rgb(value_color))
                            .child(SharedString::from(value_str.to_string())),
                    )
                    .child(
                        div()
                            .text_size(px(15.0))
                            .text_color(rgb(MUTED))
                            .child("×"),
                    )
                    .child(self.icon_raw(orb_name, 24.0)),
            )
            .child(
                div()
                    .text_size(px(12.5))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(rgb(TEXT_SOFT))
                    .child(label.to_string()),
            )
    }

    fn render_trades_search_bar(&self, window: &Window, cx: &mut Context<Self>) -> Stateful<Div> {
        let focused = self.trades_search_focus.is_focused(window);
        let has_query = !self.trades_ui.search_query.is_empty();

        div()
            .id("tr-search-box")
            .track_focus(&self.trades_search_focus)
            .w_full()
            .h(px(34.0))
            .px(px(10.0))
            .rounded(px(5.0))
            .bg(rgb(RECESS_BG))
            .border_1()
            .border_color(rgb(if focused { GOLD } else { BORDER }))
            .flex()
            .items_center()
            .justify_between()
            .gap(px(8.0))
            .cursor_text()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, window, cx| {
                    this.trades_search_focus.focus(window);
                    cx.notify();
                }),
            )
            .on_key_down(cx.listener(|this, ev: &KeyDownEvent, window, cx| {
                let ks = &ev.keystroke;
                match ks.key.as_str() {
                    "backspace" => {
                        this.trades_ui.search_query.pop();
                        cx.notify();
                        cx.stop_propagation();
                    }
                    "escape" => {
                        if !this.trades_ui.search_query.is_empty() {
                            this.trades_ui.search_query.clear();
                        } else {
                            window.focus(&this.root_focus);
                        }
                        cx.notify();
                        cx.stop_propagation();
                    }
                    "space" if !ks.modifiers.control && !ks.modifiers.alt => {
                        this.trades_ui.search_query.push(' ');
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
                            this.trades_ui.search_query.push_str(ch);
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
                    .gap(px(7.0))
                    .min_w_0()
                    .flex_1()
                    .child(div().text_size(px(12.5)).text_color(rgb(MUTED)).child("⌕"))
                    .child(if !has_query {
                        div()
                            .flex()
                            .items_center()
                            .when(focused, |d| {
                                d.child(
                                    div()
                                        .w(px(1.5))
                                        .h(px(13.0))
                                        .mr(px(2.0))
                                        .bg(rgb(GOLD_HI)),
                                )
                            })
                            .child(
                                div()
                                    .text_size(px(12.0))
                                    .text_color(rgb(DIM))
                                    .child("Search item or player..."),
                            )
                    } else {
                        div()
                            .flex()
                            .items_center()
                            .min_w_0()
                            .child(
                                div()
                                    .text_size(px(12.0))
                                    .text_color(rgb(TEXT))
                                    .truncate()
                                    .child(self.trades_ui.search_query.clone()),
                            )
                            .when(focused, |d| {
                                d.child(
                                    div()
                                        .w(px(1.5))
                                        .h(px(13.0))
                                        .ml(px(1.5))
                                        .bg(rgb(GOLD_HI)),
                                )
                            })
                    }),
            )
            .when(has_query, |d| {
                d.child(
                    div()
                        .id("tr-search-clear")
                        .px(px(5.0))
                        .py(px(1.0))
                        .rounded(px(3.0))
                        .cursor_pointer()
                        .text_size(px(11.0))
                        .text_color(rgb(MUTED))
                        .hover(|s| s.text_color(rgb(GOLD_HI)).bg(rgba(0xffffff0c)))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.trades_ui.search_query.clear();
                            cx.notify();
                        }))
                        .child("✕"),
                )
            })
    }

    fn render_trade_day_group(
        &self,
        day_idx: usize,
        group: &TradeDayGroup,
        unit: TradeDisplayUnit,
        cpd: f64,
        epd: f64,
        cx: &mut Context<Self>,
    ) -> Div {
        let collapsed = self.trades_ui.collapsed_days.contains(&group.date_key);
        let date_key_click = group.date_key.clone();
        let orb_name = unit.orb_name();

        let earned_str = unit.format_amount(group.earned_div, cpd, epd);
        let spent_str = unit.format_amount(group.spent_div, cpd, epd);
        let net_is_profit = group.profit_div >= -1e-6;
        let net_abs_str = unit.format_amount(group.profit_div.abs(), cpd, epd);
        let net_word = if net_is_profit { "Profit" } else { "Loss" };
        let net_bg = if net_is_profit { 0x16291c } else { 0x351718 };
        let net_bdr = if net_is_profit { 0x2d6b3d } else { 0x7c2d2e };
        let net_fg = if net_is_profit { GREEN } else { RED_BRIGHT };

        let count_lbl = format!(
            "{} Trade{}",
            group.trades.len(),
            if group.trades.len() == 1 { "" } else { "s" }
        );

        div()
            .rounded(px(6.0))
            .bg(rgb(RECESS_BG))
            .border_1()
            .border_color(rgb(BORDER))
            .overflow_hidden()
            .flex()
            .flex_col()
            // Collapsible Day Header Bar
            .child(
                div()
                    .id(("tr-day-hdr", day_idx))
                    .px(px(14.0))
                    .py(px(10.0))
                    .bg(rgb(DAY_HDR_BG))
                    .border_b_1()
                    .border_color(rgb(if collapsed { DAY_HDR_BG } else { BORDER }))
                    .cursor_pointer()
                    .hover(|s| s.bg(rgb(CARD_2)))
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .justify_between()
                    .gap(px(10.0))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if this.trades_ui.collapsed_days.contains(&date_key_click) {
                            this.trades_ui.collapsed_days.remove(&date_key_click);
                        } else {
                            this.trades_ui
                                .collapsed_days
                                .insert(date_key_click.clone());
                        }
                        cx.notify();
                    }))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(12.0))
                            .child(
                                div()
                                    .font_family("Georgia")
                                    .text_size(px(15.0))
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(rgb(TEXT))
                                    .child(SharedString::from(group.label.clone())),
                            )
                            .child(
                                div()
                                    .text_size(px(12.0))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(rgb(MUTED))
                                    .child(SharedString::from(count_lbl)),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .gap(px(6.0))
                            // Earned pill
                            .child(self.day_metric_pill(
                                &earned_str,
                                orb_name,
                                "Earned",
                                0x1d1b17,
                                BORDER,
                                TEXT,
                            ))
                            // Spent pill
                            .child(self.day_metric_pill(
                                &spent_str,
                                orb_name,
                                "Spent",
                                0x1d1b17,
                                BORDER,
                                TEXT_SOFT,
                            ))
                            // Profit / Loss pill
                            .child(self.day_metric_pill(
                                &net_abs_str,
                                orb_name,
                                net_word,
                                net_bg,
                                net_bdr,
                                net_fg,
                            ))
                            // Collapse chevron
                            .child(
                                div()
                                    .pl(px(6.0))
                                    .text_size(px(13.0))
                                    .text_color(rgb(MUTED))
                                    .child(if collapsed { "▸" } else { "▾" }),
                            ),
                    ),
            )
            // Expanded table header + trade rows
            .when(!collapsed, |d| {
                d.child(
                    div()
                        .px(px(14.0))
                        .py(px(7.0))
                        .border_b_1()
                        .border_color(rgb(ROW_BORDER))
                        .flex()
                        .items_center()
                        .gap(px(10.0))
                        .text_size(px(11.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgb(DIM))
                        .child(div().flex_1().min_w_0().child("Have  ⇄  Want"))
                        .child(div().w(px(COL_PLAYER_W)).flex_shrink_0().child("Player"))
                        .child(div().w(px(COL_SOURCE_W)).flex_shrink_0().child("Source"))
                        .child(
                            div()
                                .w(px(COL_DUR_W))
                                .flex_shrink_0()
                                .flex()
                                .justify_end()
                                .child("Duration"),
                        )
                        .child(
                            div()
                                .w(px(COL_TIME_W))
                                .flex_shrink_0()
                                .flex()
                                .justify_end()
                                .child("Time ▾"),
                        ),
                )
                .child(
                    div()
                        .p(px(8.0))
                        .flex()
                        .flex_col()
                        .gap(px(5.0))
                        .children(
                            group
                                .trades
                                .iter()
                                .map(|rec| self.render_trade_row(rec)),
                        ),
                )
            })
    }

    fn day_metric_pill(
        &self,
        amount: &str,
        orb_name: &str,
        label: &str,
        bg_hex: u32,
        border_hex: u32,
        fg_hex: u32,
    ) -> Div {
        div()
            .px(px(8.0))
            .py(px(3.0))
            .rounded(px(4.0))
            .bg(rgb(bg_hex))
            .border_1()
            .border_color(rgb(border_hex))
            .flex()
            .items_center()
            .gap(px(4.0))
            .text_size(px(11.5))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(rgb(fg_hex))
            .child(SharedString::from(format!("{amount} ×")))
            .child(self.icon_raw(orb_name, 14.0))
            .child(SharedString::from(label.to_string()))
    }

    fn render_trade_row(&self, rec: &TradeRecord) -> Div {
        let item_side = div()
            .flex()
            .items_center()
            .gap(px(5.0))
            .min_w_0()
            .child(
                div()
                    .text_size(px(12.5))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(rgb(TEXT_SOFT))
                    .flex_shrink_0()
                    .child(SharedString::from(format!("{} ×", rec.item_qty.max(1)))),
            )
            .child(
                div()
                    .text_size(px(12.5))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(rgb(TEXT))
                    .truncate()
                    .child(SharedString::from(rec.item_name.clone())),
            );

        let curr_short = short_currency_label(&rec.price_currency);
        let curr_color = match rec.price_currency.to_ascii_lowercase().as_str() {
            s if s.contains("divine") => GOLD_HI,
            s if s.contains("chaos") => AMBER,
            _ => TEXT,
        };
        let curr_side = div()
            .flex()
            .items_center()
            .gap(px(5.0))
            .flex_shrink_0()
            .child(
                div()
                    .text_size(px(12.5))
                    .font_weight(FontWeight::BOLD)
                    .text_color(rgb(curr_color))
                    .child(SharedString::from(format!("{} ×", rec.price_amount_label()))),
            )
            .child(self.icon_raw(&rec.price_currency, 17.0))
            .when(!curr_short.is_empty(), |d| {
                d.child(
                    div()
                        .text_size(px(11.0))
                        .text_color(rgb(MUTED))
                        .child(curr_short),
                )
            });

        let (left_el, right_el) = match rec.side {
            TradeSide::Sell => (item_side, curr_side),
            TradeSide::Buy => (curr_side, item_side),
        };

        let (src_fg, src_bg, src_bdr) = match rec.source {
            TradeSource::Whisper => (GOLD_HI, GOLD_DARK, 0x5c4a2e),
            TradeSource::Merchant => (BLUE, 0x13202d, 0x2b4a69),
            TradeSource::Manual => (TEXT_SOFT, 0x1c1916, BORDER),
        };

        div()
            .px(px(10.0))
            .py(px(8.0))
            .rounded(px(5.0))
            .bg(rgb(ROW_BG))
            .border_1()
            .border_color(rgb(ROW_BORDER))
            .hover(|s| s.bg(rgb(0x1a1611)).border_color(rgb(BORDER_HI)))
            .flex()
            .items_center()
            .gap(px(10.0))
            // Have ⇄ Want column
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .gap(px(10.0))
                    .child(
                        div()
                            .w(px(210.0))
                            .min_w_0()
                            .flex()
                            .items_center()
                            .justify_end()
                            .child(left_el),
                    )
                    .child(
                        div()
                            .flex_shrink_0()
                            .text_size(px(13.0))
                            .text_color(rgb(GOLD_DIM))
                            .child("⇄"),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .items_center()
                            .child(right_el),
                    ),
            )
            // Player
            .child(
                div()
                    .w(px(COL_PLAYER_W))
                    .flex_shrink_0()
                    .text_size(px(12.5))
                    .text_color(rgb(TEXT_SOFT))
                    .truncate()
                    .child(SharedString::from(rec.player.clone())),
            )
            // Source pill
            .child(
                div()
                    .w(px(COL_SOURCE_W))
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .child(status_pill(
                        rec.source.label(),
                        None,
                        src_fg,
                        src_bg,
                        src_bdr,
                    )),
            )
            // Duration
            .child(
                div()
                    .w(px(COL_DUR_W))
                    .flex_shrink_0()
                    .flex()
                    .justify_end()
                    .text_size(px(12.0))
                    .text_color(rgb(MUTED))
                    .child(SharedString::from(rec.duration_label())),
            )
            // Time
            .child(
                div()
                    .w(px(COL_TIME_W))
                    .flex_shrink_0()
                    .flex()
                    .justify_end()
                    .text_size(px(12.0))
                    .text_color(rgb(MUTED))
                    .child(SharedString::from(format_local_clock(&rec.ts_utc))),
            )
    }
}
