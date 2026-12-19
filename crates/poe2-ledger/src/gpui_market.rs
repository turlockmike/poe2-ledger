//! Native Ad-Free GPUI (`gpui 0.2.2`) Market / Currency Exchange & Unique Browser tab
//! for `PoE2 Crafting Bench`.
//!
//! Backed by `poe2_core::market_browser::MarketBrowserClient` with 5-minute per-category
//! disk caching, atomic `market_favorites.json` persistence, non-blocking background
//! refreshes, real GPUI `canvas` 7-day sparklines, and instant search/sort/unit switching.

#![cfg(windows)]

use crate::gpui_app::{
    AMBER, BORDER, BORDER_HI, CARD_2, DIM, GOLD, GOLD_DARK, GOLD_HI, GREEN, LedgerApp, MUTED,
    RECESS_BG, TEXT, TEXT_SOFT, col_sort_btn, poe_btn, poe_card, poe_seg, seg_btn, status_pill,
};
use crate::theme_presets::fmt_relative_age;
use chrono::Local;
use gpui::{
    AnyElement, Context, Div, FontWeight, KeyDownEvent, MouseButton, PathBuilder, Pixels,
    SharedString, Window, canvas, div, linear_color_stop, linear_gradient, point, prelude::*, px,
    rgb, rgba,
};
use poe2_core::market_browser::{
    EXCHANGE_CATEGORIES, MarketBrowserClient, MarketCatalogSnapshot, MarketCategory,
    MarketPriceUnit, MarketRow, MarketSort, UNIQUE_CATEGORIES, filter_and_sort_rows,
    format_volume_compact, load_market_favorites, save_market_favorites,
};
use std::collections::{HashMap, HashSet};

const RED_BRIGHT: u32 = 0xff5e57;
const ROW_BG: u32 = 0x13110e;
const ROW_BORDER: u32 = 0x241e16;

// Strict aligned table column widths (header == every row)
const COL_PRICE_W: f32 = 136.0;
const COL_VOL_W: f32 = 104.0;
const COL_HIST_W: f32 = 186.0;
const COL_FAV_W: f32 = 44.0;
const DEFAULT_ROW_LIMIT: usize = 150;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum MarketSubTab {
    #[default]
    Exchange,
    TradeTracker,
}

#[derive(Debug)]
pub struct MarketUiState {
    pub sub_tab: MarketSubTab,
    pub active_category: MarketCategory,
    pub unit: MarketPriceUnit,
    pub sort_col: MarketSort,
    pub sort_asc: bool,
    pub search_query: String,
    pub loaded_league: String,
    pub snapshots: HashMap<MarketCategory, MarketCatalogSnapshot>,
    pub favorites: HashSet<String>,
    pub loading_category: Option<MarketCategory>,
    pub last_error: Option<String>,
    pub show_all_rows: bool,
    fetch_gen: u64,
}

impl Default for MarketUiState {
    fn default() -> Self {
        Self {
            sub_tab: MarketSubTab::Exchange,
            active_category: MarketCategory::Currency,
            unit: MarketPriceUnit::All,
            sort_col: MarketSort::Price,
            sort_asc: false,
            search_query: String::new(),
            loaded_league: String::new(),
            snapshots: HashMap::new(),
            favorites: HashSet::new(),
            loading_category: None,
            last_error: None,
            show_all_rows: false,
            fetch_gen: 0,
        }
    }
}

#[inline]
fn pf(p: Pixels) -> f32 {
    f32::from(p)
}

/// GPU-vector 7-day polyline sparkline with subtle directional tint under the curve.
pub(crate) fn render_market_sparkline(points: Vec<f64>, change_7d_pct: f64) -> AnyElement {
    let positive = change_7d_pct >= 0.0;
    let stroke_hex = if positive { GREEN } else { RED_BRIGHT };
    let fill_top = if positive {
        rgba(0x4df27328)
    } else {
        rgba(0xff5e5728)
    };
    let fill_bot = if positive {
        rgba(0x4df27302)
    } else {
        rgba(0xff5e5702)
    };

    canvas(
        |bounds, _, _| bounds,
        move |bounds, _, window, _| {
            let w = pf(bounds.size.width);
            let h = pf(bounds.size.height);
            if points.len() < 2 || w < 10.0 || h < 6.0 {
                // Draw subtle flat baseline when no history data exists
                let mid_y = pf(bounds.origin.y) + h * 0.5;
                let mut flat = PathBuilder::stroke(px(1.2));
                flat.move_to(point(px(pf(bounds.origin.x) + 2.0), px(mid_y)));
                flat.line_to(point(px(pf(bounds.origin.x) + w - 2.0), px(mid_y)));
                if let Ok(p) = flat.build() {
                    window.paint_path(p, rgb(DIM));
                }
                return;
            }

            let pad_x = 2.5f32;
            let pad_y = 3.0f32;
            let left = pf(bounds.origin.x) + pad_x;
            let plot_w = (w - pad_x * 2.0).max(1.0);
            let top = pf(bounds.origin.y) + pad_y;
            let bottom = pf(bounds.origin.y) + h - pad_y;
            let plot_h = (bottom - top).max(1.0);

            let min_v = points.iter().copied().fold(f64::INFINITY, f64::min);
            let max_v = points.iter().copied().fold(f64::NEG_INFINITY, f64::max);
            let span = (max_v - min_v).abs();

            let n = points.len();
            let coords: Vec<(f32, f32)> = points
                .iter()
                .enumerate()
                .map(|(i, &val)| {
                    let x = left + (i as f32 / (n - 1) as f32) * plot_w;
                    let norm = if span < 1e-9 {
                        0.5f32
                    } else {
                        ((val - min_v) / span).clamp(0.0, 1.0) as f32
                    };
                    let y = bottom - norm * plot_h;
                    (x, y)
                })
                .collect();

            let mut area = PathBuilder::fill();
            let mut stroke = PathBuilder::stroke(px(1.8));
            area.move_to(point(px(coords[0].0), px(bottom)));
            area.line_to(point(px(coords[0].0), px(coords[0].1)));
            stroke.move_to(point(px(coords[0].0), px(coords[0].1)));

            for &(x, y) in &coords[1..] {
                area.line_to(point(px(x), px(y)));
                stroke.line_to(point(px(x), px(y)));
            }
            area.line_to(point(px(coords.last().unwrap().0), px(bottom)));
            area.close();

            if let Ok(area_path) = area.build() {
                window.paint_path(
                    area_path,
                    linear_gradient(
                        180.0,
                        linear_color_stop(fill_top, 0.0),
                        linear_color_stop(fill_bot, 1.0),
                    ),
                );
            }
            if let Ok(stroke_path) = stroke.build() {
                window.paint_path(stroke_path, rgb(stroke_hex));
            }
        },
    )
    .w(px(96.0))
    .h(px(26.0))
    .flex_shrink_0()
    .into_any_element()
}

impl LedgerApp {
    /// Ensure market disk cache & favorites are loaded for the active league and trigger
    /// a non-blocking background fetch if the active category is uncached or stale.
    pub(crate) fn ensure_market_ready(&mut self, cx: &mut Context<Self>) {
        let league = self.snap.league.clone();
        if self.market_ui.loaded_league != league {
            let client = MarketBrowserClient::new(&self.state_dir);
            self.market_ui.snapshots = client.load_all_cached_categories(&league);
            self.market_ui.favorites = load_market_favorites(&self.state_dir, &league);
            self.market_ui.loaded_league = league;
            self.market_ui.last_error = None;
            self.market_ui.loading_category = None;
            self.market_ui.show_all_rows = false;
        }

        let cat = self.market_ui.active_category;
        if cat != MarketCategory::Favorites {
            let needs_fetch = match self.market_ui.snapshots.get(&cat) {
                Some(snap) => !MarketBrowserClient::is_fresh(snap),
                None => true,
            };
            if needs_fetch && self.market_ui.loading_category != Some(cat) {
                self.spawn_market_fetch(cat, false, cx);
            }
        }
    }

    pub(crate) fn select_market_category(
        &mut self,
        category: MarketCategory,
        cx: &mut Context<Self>,
    ) {
        self.market_ui.active_category = category;
        self.market_ui.last_error = None;
        self.market_ui.show_all_rows = false;

        if category != MarketCategory::Favorites {
            // Instant 0ms disk load if not yet in memory
            if !self.market_ui.snapshots.contains_key(&category) {
                let client = MarketBrowserClient::new(&self.state_dir);
                if let Some(snap) = client.load_cached_category(&self.snap.league, category) {
                    self.market_ui.snapshots.insert(category, snap);
                }
            }
            let needs_fetch = match self.market_ui.snapshots.get(&category) {
                Some(snap) => !MarketBrowserClient::is_fresh(snap),
                None => true,
            };
            if needs_fetch {
                self.spawn_market_fetch(category, false, cx);
            }
        }
        cx.notify();
    }

    pub(crate) fn spawn_market_fetch(
        &mut self,
        category: MarketCategory,
        force: bool,
        cx: &mut Context<Self>,
    ) {
        if category == MarketCategory::Favorites {
            self.refresh_favorite_categories(cx);
            return;
        }

        self.market_ui.fetch_gen = self.market_ui.fetch_gen.wrapping_add(1);
        let fetch_seq = self.market_ui.fetch_gen;
        self.market_ui.loading_category = Some(category);
        self.market_ui.last_error = None;

        let state_dir = self.state_dir.clone();
        let league = self.snap.league.clone();

        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    let client = MarketBrowserClient::new(&state_dir);
                    client.fetch_category(&league, category, force)
                })
                .await;

            let _ = this.update(cx, |app, cx| {
                if app.market_ui.loading_category == Some(category)
                    && app.market_ui.fetch_gen == fetch_seq
                {
                    app.market_ui.loading_category = None;
                }
                match result {
                    Ok(snap) => {
                        app.market_ui.snapshots.insert(category, snap);
                        app.market_ui.last_error = None;
                    }
                    Err(err) => {
                        app.market_ui.last_error = Some(format!("{err}"));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn refresh_favorite_categories(&mut self, cx: &mut Context<Self>) {
        let mut cats_to_refresh: Vec<MarketCategory> = Vec::new();
        for cat in MarketCategory::all_fetchable() {
            let has_fav = self.market_ui.snapshots.get(&cat).is_some_and(|s| {
                s.rows
                    .iter()
                    .any(|r| self.market_ui.favorites.contains(&r.favorite_key()))
            });
            if has_fav {
                cats_to_refresh.push(cat);
            }
        }
        if cats_to_refresh.is_empty() {
            self.show_toast("Star items in any category to track Favorites", MUTED);
            cx.notify();
            return;
        }

        self.market_ui.fetch_gen = self.market_ui.fetch_gen.wrapping_add(1);
        let fetch_seq = self.market_ui.fetch_gen;
        self.market_ui.loading_category = Some(MarketCategory::Favorites);
        self.market_ui.last_error = None;

        let state_dir = self.state_dir.clone();
        let league = self.snap.league.clone();

        cx.spawn(async move |this, cx| {
            let fetched = cx
                .background_executor()
                .spawn(async move {
                    let client = MarketBrowserClient::new(&state_dir);
                    let mut out = Vec::new();
                    for cat in cats_to_refresh {
                        if let Ok(snap) = client.fetch_category(&league, cat, true) {
                            out.push((cat, snap));
                        }
                    }
                    out
                })
                .await;

            let _ = this.update(cx, |app, cx| {
                if app.market_ui.fetch_gen == fetch_seq {
                    app.market_ui.loading_category = None;
                }
                for (cat, snap) in fetched {
                    app.market_ui.snapshots.insert(cat, snap);
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn toggle_market_favorite(&mut self, fav_key: String, item_name: &str, cx: &mut Context<Self>) {
        let added = if self.market_ui.favorites.contains(&fav_key) {
            self.market_ui.favorites.remove(&fav_key);
            false
        } else {
            self.market_ui.favorites.insert(fav_key);
            true
        };
        if let Err(err) =
            save_market_favorites(&self.state_dir, &self.snap.league, &self.market_ui.favorites)
        {
            self.show_toast(format!("Failed to save favorites: {err}"), RED_BRIGHT);
        } else if added {
            self.show_toast(format!("Pinned {item_name} to Favorites"), GOLD);
        } else {
            self.show_toast(format!("Removed {item_name} from Favorites"), MUTED);
        }
        cx.notify();
    }

    fn toggle_market_sort(&mut self, col: MarketSort, cx: &mut Context<Self>) {
        if self.market_ui.sort_col == col {
            self.market_ui.sort_asc = !self.market_ui.sort_asc;
        } else {
            self.market_ui.sort_col = col;
            self.market_ui.sort_asc = matches!(col, MarketSort::Name);
        }
        cx.notify();
    }

    fn market_currency_icon(&self, unit_tag: &str, size_px: f32) -> AnyElement {
        let item_name = match unit_tag {
            "div" => "Divine Orb",
            "chaos" => "Chaos Orb",
            _ => "Exalted Orb",
        };
        self.icon_raw(item_name, size_px)
    }

    pub(crate) fn render_market_tab(&mut self, window: &Window, cx: &mut Context<Self>) -> Div {
        self.ensure_trades_ready();
        let sub_tab = self.market_ui.sub_tab;
        let trade_count = self.trades_ui.count();
        let trades_lbl = format!("Trade Tracker · {trade_count}");

        let sub_tab_bar = poe_card()
            .py(px(10.0))
            .px(px(16.0))
            .flex()
            .flex_wrap()
            .items_center()
            .justify_between()
            .gap(px(10.0))
            .child(
                poe_seg()
                    .child(
                        seg_btn(
                            "mkt-sub-exchange",
                            "Exchange",
                            sub_tab == MarketSubTab::Exchange,
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.market_ui.sub_tab = MarketSubTab::Exchange;
                            cx.notify();
                        })),
                    )
                    .child(
                        seg_btn(
                            "mkt-sub-trades",
                            &trades_lbl,
                            sub_tab == MarketSubTab::TradeTracker,
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.market_ui.sub_tab = MarketSubTab::TradeTracker;
                            cx.notify();
                        })),
                    ),
            )
            .child(
                div()
                    .text_size(px(11.5))
                    .text_color(rgb(MUTED))
                    .child(if sub_tab == MarketSubTab::Exchange {
                        "Live poe.ninja Exchange & Uniques · 100% ad-free"
                    } else {
                        "Append-only trades.jsonl ledger · live Client.txt whisper pairing"
                    }),
            );

        if sub_tab == MarketSubTab::TradeTracker {
            return div()
                .w_full()
                .flex()
                .flex_col()
                .gap(px(14.0))
                .child(sub_tab_bar)
                .child(self.render_trades_view(window, cx));
        }

        self.ensure_market_ready(cx);

        let active_cat = self.market_ui.active_category;
        let is_loading = self.market_ui.loading_category == Some(active_cat);
        let fav_count = self.market_ui.favorites.len();

        // Active snapshot metadata & raw rows
        let (raw_rows, updated_at, snap_epd, snap_cpd) = if active_cat == MarketCategory::Favorites
        {
            let rows = MarketBrowserClient::collect_favorites_rows(
                &self.market_ui.snapshots,
                &self.market_ui.favorites,
            );
            let latest = self
                .market_ui
                .snapshots
                .values()
                .map(|s| s.fetched_at)
                .max();
            let rates = self
                .market_ui
                .snapshots
                .get(&MarketCategory::Currency)
                .or_else(|| self.market_ui.snapshots.values().next())
                .map(|s| (s.ex_per_div, s.chaos_per_div))
                .unwrap_or((self.snap.ex_per_div, self.snap.chaos_per_div));
            (rows, latest, rates.0, rates.1)
        } else if let Some(snap) = self.market_ui.snapshots.get(&active_cat) {
            (
                snap.rows.clone(),
                Some(snap.fetched_at),
                snap.ex_per_div,
                snap.chaos_per_div,
            )
        } else {
            (
                Vec::new(),
                None,
                self.snap.ex_per_div,
                self.snap.chaos_per_div,
            )
        };

        let epd = if snap_epd > 0.0 {
            snap_epd
        } else {
            self.snap.ex_per_div
        };
        let cpd = if snap_cpd > 0.0 {
            snap_cpd
        } else {
            self.snap.chaos_per_div
        };

        let total_cat_rows = raw_rows.len();
        let filtered = filter_and_sort_rows(
            &raw_rows,
            &self.market_ui.search_query,
            self.market_ui.sort_col,
            self.market_ui.sort_asc,
        );
        let filtered_len = filtered.len();
        let display_cap = if self.market_ui.show_all_rows {
            filtered_len
        } else {
            filtered_len.min(DEFAULT_ROW_LIMIT)
        };

        // 1. Left Sidebar (PERSONAL / EXCHANGE / UNIQUES)
        let sidebar = self.render_market_sidebar(active_cat, fav_count, cx);

        // 2. Right Main Content Panel
        let updated_str = match updated_at {
            Some(dt) => {
                let local_str = dt.with_timezone(&Local).format("%b %d, %I:%M %p");
                let age = fmt_relative_age(Some(dt));
                format!("7d · {} · {local_str} ({age})", self.snap.league)
            }
            None if is_loading => format!("Fetching {} from poe.ninja…", active_cat.label()),
            None => format!("7d · {} · Click Refresh to load", self.snap.league),
        };

        let ticker_text = if epd > 0.0 && cpd > 0.0 {
            format!("1× Div ↔ {:.0}× Ex ↔ {:.1}× Chaos", epd, cpd)
        } else if epd > 0.0 {
            format!("1× Div ↔ {:.0}× Ex", epd)
        } else {
            "Rates loading…".to_string()
        };

        let units = [
            MarketPriceUnit::All,
            MarketPriceUnit::Divine,
            MarketPriceUnit::Chaos,
            MarketPriceUnit::Exalted,
        ];

        let header_bar = div()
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
                                    .text_size(px(21.0))
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(rgb(GOLD_HI))
                                    .child(active_cat.label()),
                            )
                            .when(is_loading, |d| {
                                d.child(status_pill(
                                    "Refreshing…",
                                    Some(GOLD),
                                    GOLD_HI,
                                    0x201a11,
                                    0x5c4a2e,
                                ))
                            })
                            .when(!is_loading && total_cat_rows > 0, |d| {
                                let count_lbl = if filtered_len != total_cat_rows {
                                    format!("{filtered_len} / {total_cat_rows} items")
                                } else {
                                    format!("{total_cat_rows} items")
                                };
                                d.child(status_pill(&count_lbl, None, MUTED, 0x171410, 0x2e251a))
                            }),
                    )
                    .child(
                        div()
                            .text_size(px(12.0))
                            .text_color(rgb(MUTED))
                            .child(updated_str),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(px(8.0))
                    .child(status_pill(&ticker_text, None, GOLD_HI, 0x201a11, 0x5c4a2e))
                    .child(poe_seg().children(units.into_iter().enumerate().map(|(i, u)| {
                        seg_btn(("mkt-unit", i), u.label(), self.market_ui.unit == u).on_click(
                            cx.listener(move |this, _, _, cx| {
                                this.market_ui.unit = u;
                                cx.notify();
                            }),
                        )
                    })))
                    .child(
                        poe_btn("mkt-refresh")
                            .child(if is_loading { "Refreshing…" } else { "Refresh" })
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if this.market_ui.loading_category.is_none() {
                                    let cat = this.market_ui.active_category;
                                    this.spawn_market_fetch(cat, true, cx);
                                    cx.notify();
                                }
                            })),
                    ),
            );

        // Search input bar
        let search_bar = self.render_market_search_bar(window, cx);

        // Error banner (if any)
        let err_banner = self.market_ui.last_error.clone().map(|err| {
            div()
                .px(px(12.0))
                .py(px(8.0))
                .rounded(px(4.0))
                .bg(rgba(0xff5e5718))
                .border_1()
                .border_color(rgba(0xff5e5777))
                .flex()
                .items_center()
                .justify_between()
                .gap(px(10.0))
                .child(
                    div()
                        .text_size(px(12.0))
                        .text_color(rgb(RED_BRIGHT))
                        .child(format!("Market fetch warning: {err}")),
                )
                .child(poe_btn("mkt-retry").child("Retry").on_click(cx.listener(
                    |this, _, _, cx| {
                        let cat = this.market_ui.active_category;
                        this.spawn_market_fetch(cat, true, cx);
                        cx.notify();
                    },
                )))
        });

        // Table Header
        let sort_arrow = |col: MarketSort, base: &str| -> String {
            if self.market_ui.sort_col == col {
                if self.market_ui.sort_asc {
                    format!("{base} ▴")
                } else {
                    format!("{base} ▾")
                }
            } else {
                base.to_string()
            }
        };
        let vol_col_label = if active_cat.is_unique() {
            "Listings"
        } else {
            "24h Volume"
        };

        let table_header = div()
            .px(px(12.0))
            .py(px(7.0))
            .border_b_1()
            .border_color(rgb(BORDER))
            .flex()
            .items_center()
            .gap(px(10.0))
            .child(
                div().flex_1().min_w_0().child(
                    col_sort_btn(
                        "mkt-sort-name",
                        &sort_arrow(MarketSort::Name, "Item"),
                        self.market_ui.sort_col == MarketSort::Name,
                    )
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.toggle_market_sort(MarketSort::Name, cx);
                    })),
                ),
            )
            .child(
                div()
                    .w(px(COL_PRICE_W))
                    .flex_shrink_0()
                    .flex()
                    .justify_end()
                    .child(
                        col_sort_btn(
                            "mkt-sort-price",
                            &sort_arrow(MarketSort::Price, "Price"),
                            self.market_ui.sort_col == MarketSort::Price,
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.toggle_market_sort(MarketSort::Price, cx);
                        })),
                    ),
            )
            .child(
                div()
                    .w(px(COL_VOL_W))
                    .flex_shrink_0()
                    .flex()
                    .justify_end()
                    .child(
                        col_sort_btn(
                            "mkt-sort-vol",
                            &sort_arrow(MarketSort::Volume24h, vol_col_label),
                            self.market_ui.sort_col == MarketSort::Volume24h,
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.toggle_market_sort(MarketSort::Volume24h, cx);
                        })),
                    ),
            )
            .child(
                div()
                    .w(px(COL_HIST_W))
                    .flex_shrink_0()
                    .flex()
                    .justify_end()
                    .child(
                        col_sort_btn(
                            "mkt-sort-chg",
                            &sort_arrow(MarketSort::Change7d, "7d History"),
                            self.market_ui.sort_col == MarketSort::Change7d,
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.toggle_market_sort(MarketSort::Change7d, cx);
                        })),
                    ),
            )
            .child(
                div()
                    .w(px(COL_FAV_W))
                    .flex_shrink_0()
                    .flex()
                    .justify_center()
                    .text_size(px(12.0))
                    .text_color(rgb(MUTED))
                    .child("★"),
            );

        // Table Rows
        let show_category_sub = active_cat == MarketCategory::Favorites;
        let body_rows: AnyElement = if filtered.is_empty() {
            let empty_msg = if is_loading {
                format!("Loading {} from poe.ninja…", active_cat.label())
            } else if active_cat == MarketCategory::Favorites && fav_count == 0 {
                "No bookmarked items yet. Click ☆ on any Exchange or Unique item to pin it to Favorites.".to_string()
            } else if !self.market_ui.search_query.trim().is_empty() {
                format!(
                    "No items matching \"{}\" in {}.",
                    self.market_ui.search_query.trim(),
                    active_cat.label()
                )
            } else {
                format!("No {} market rows loaded yet. Click Refresh.", active_cat.label())
            };
            div()
                .py(px(42.0))
                .flex()
                .items_center()
                .justify_center()
                .text_size(px(13.0))
                .text_color(rgb(MUTED))
                .child(empty_msg)
                .into_any_element()
        } else {
            let mut list = div().flex().flex_col().gap(px(4.0)).pt(px(4.0));
            for (idx, row) in filtered.iter().take(display_cap).enumerate() {
                list = list.child(self.render_market_row(idx, row, show_category_sub, cx));
            }
            if filtered_len > display_cap {
                let remaining = filtered_len - display_cap;
                list = list.child(
                    div()
                        .pt(px(8.0))
                        .flex()
                        .justify_center()
                        .child(
                            poe_btn("mkt-show-all")
                                .child(format!("Show all {filtered_len} items (+{remaining} more)"))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.market_ui.show_all_rows = true;
                                    cx.notify();
                                })),
                        ),
                );
            }
            list.into_any_element()
        };

        let main_panel = poe_card()
            .flex_1()
            .min_w_0()
            .flex()
            .flex_col()
            .gap(px(12.0))
            .child(header_bar)
            .child(search_bar)
            .when_some(err_banner, |d, b| d.child(b))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .child(table_header)
                    .child(body_rows),
            );

        let exchange_body = div()
            .w_full()
            .flex()
            .items_start()
            .gap(px(14.0))
            .child(sidebar)
            .child(main_panel);

        div()
            .w_full()
            .flex()
            .flex_col()
            .gap(px(14.0))
            .child(sub_tab_bar)
            .child(exchange_body)
    }

    fn render_market_sidebar(
        &self,
        active_cat: MarketCategory,
        fav_count: usize,
        cx: &mut Context<Self>,
    ) -> Div {
        let section_hdr = |title: &str| {
            div()
                .px(px(10.0))
                .pt(px(10.0))
                .pb(px(4.0))
                .text_size(px(10.0))
                .font_weight(FontWeight::BOLD)
                .text_color(rgb(DIM))
                .child(title.to_string())
        };

        let cat_row = |id_idx: usize,
                       cat: MarketCategory,
                       badge: Option<String>,
                       cx: &mut Context<Self>| {
            let is_active = active_cat == cat;
            let cached_count = if cat == MarketCategory::Favorites {
                None
            } else {
                self.market_ui.snapshots.get(&cat).map(|s| s.rows.len())
            };
            let right_badge = badge.or_else(|| cached_count.map(|n| n.to_string()));
            let is_loading = self.market_ui.loading_category == Some(cat);

            let mut row = div()
                .id(("mkt-side", id_idx))
                .px(px(10.0))
                .py(px(6.5))
                .rounded(px(4.0))
                .cursor_pointer()
                .border_1()
                .flex()
                .items_center()
                .justify_between()
                .gap(px(6.0))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.select_market_category(cat, cx);
                }));

            row = if is_active {
                row.bg(rgb(GOLD_DARK))
                    .border_color(rgb(GOLD))
                    .text_color(rgb(GOLD_HI))
            } else {
                row.bg(rgba(0x00000000))
                    .border_color(rgba(0x00000000))
                    .text_color(rgb(TEXT_SOFT))
                    .hover(|s| s.bg(rgb(CARD_2)).border_color(rgb(BORDER)).text_color(rgb(GOLD_HI)))
            };

            let prefix = if cat == MarketCategory::Favorites {
                "★ "
            } else {
                ""
            };
            row.child(
                div()
                    .text_size(px(12.5))
                    .font_weight(if is_active {
                        FontWeight::SEMIBOLD
                    } else {
                        FontWeight::NORMAL
                    })
                    .truncate()
                    .child(format!("{prefix}{}", cat.label())),
            )
            .when_some(right_badge, |d, b| {
                d.child(
                    div()
                        .px(px(5.5))
                        .py(px(1.0))
                        .rounded_full()
                        .bg(if is_active || cat == MarketCategory::Favorites {
                            rgba(0xc8aa6e28)
                        } else {
                            rgba(0xffffff0a)
                        })
                        .text_size(px(10.5))
                        .text_color(rgb(if is_loading {
                            GOLD
                        } else if is_active || cat == MarketCategory::Favorites {
                            GOLD_HI
                        } else {
                            DIM
                        }))
                        .child(if is_loading { "…".to_string() } else { b }),
                )
            })
        };

        let mut rail = div()
            .id("mkt-sidebar-scroll")
            .w(px(214.0))
            .flex_shrink_0()
            .p(px(10.0))
            .rounded(px(6.0))
            .bg(linear_gradient(
                180.0,
                linear_color_stop(rgb(0x14120f), 0.0),
                linear_color_stop(rgb(0x0f0d0a), 1.0),
            ))
            .border_1()
            .border_color(rgb(BORDER))
            .flex()
            .flex_col()
            .gap(px(2.0))
            .child(section_hdr("PERSONAL"))
            .child(cat_row(
                0,
                MarketCategory::Favorites,
                Some(fav_count.to_string()),
                cx,
            ))
            .child(section_hdr("EXCHANGE"));

        let mut id_counter = 1usize;
        for &cat in EXCHANGE_CATEGORIES {
            rail = rail.child(cat_row(id_counter, cat, None, cx));
            id_counter += 1;
        }
        rail = rail.child(section_hdr("UNIQUES"));
        for &cat in UNIQUE_CATEGORIES {
            rail = rail.child(cat_row(id_counter, cat, None, cx));
            id_counter += 1;
        }

        div().flex_shrink_0().child(rail)
    }

    fn render_market_search_bar(&self, window: &Window, cx: &mut Context<Self>) -> Div {
        let focused = self.market_search_focus.is_focused(window);
        let has_query = !self.market_ui.search_query.is_empty();

        div()
            .w_full()
            .child(
                div()
                    .id("mkt-search-box")
                    .track_focus(&self.market_search_focus)
                    .w_full()
                    .h(px(34.0))
                    .px(px(12.0))
                    .rounded(px(4.0))
                    .bg(rgb(RECESS_BG))
                    .border_1()
                    .border_color(rgb(if focused { GOLD } else { BORDER }))
                    .cursor_text()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(8.0))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, window, cx| {
                            window.focus(&this.market_search_focus);
                            cx.notify();
                        }),
                    )
                    .on_key_down(cx.listener(|this, ev: &KeyDownEvent, window, cx| {
                        let ks = &ev.keystroke;
                        if ks.modifiers.control && ks.key.eq_ignore_ascii_case("a") {
                            this.market_ui.search_query.clear();
                            cx.notify();
                            cx.stop_propagation();
                            return;
                        }
                        if ks.modifiers.control && ks.key.eq_ignore_ascii_case("v") {
                            if let Some(txt) = cx.read_from_clipboard().and_then(|c| c.text()) {
                                this.market_ui.search_query.push_str(txt.trim());
                                cx.notify();
                            }
                            cx.stop_propagation();
                            return;
                        }
                        match ks.key.as_str() {
                            "backspace" => {
                                if ks.modifiers.control {
                                    this.market_ui.search_query.clear();
                                } else {
                                    this.market_ui.search_query.pop();
                                }
                                cx.notify();
                                cx.stop_propagation();
                            }
                            "escape" => {
                                if !this.market_ui.search_query.is_empty() {
                                    this.market_ui.search_query.clear();
                                } else {
                                    window.blur();
                                }
                                cx.notify();
                                cx.stop_propagation();
                            }
                            "space" if !ks.modifiers.control && !ks.modifiers.alt => {
                                this.market_ui.search_query.push(' ');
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
                                    this.market_ui.search_query.push_str(ch);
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
                            .gap(px(8.0))
                            .min_w_0()
                            .flex_1()
                            .child(div().text_size(px(13.0)).text_color(rgb(MUTED)).child("⌕"))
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
                                            .child("Search items..."),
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
                                            .child(self.market_ui.search_query.clone()),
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
                                .id("mkt-search-clear")
                                .px(px(6.0))
                                .py(px(2.0))
                                .rounded(px(3.0))
                                .cursor_pointer()
                                .text_size(px(11.5))
                                .text_color(rgb(MUTED))
                                .hover(|s| s.text_color(rgb(GOLD_HI)).bg(rgba(0xffffff0c)))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.market_ui.search_query.clear();
                                    cx.notify();
                                }))
                                .child("✕"),
                        )
                    }),
            )
    }

    fn render_market_row(
        &self,
        idx: usize,
        row: &MarketRow,
        show_category_sub: bool,
        cx: &mut Context<Self>,
    ) -> Div {
        let fav_key = row.favorite_key();
        let is_fav = self.market_ui.favorites.contains(&fav_key);
        let (price_str, unit_tag) = row.format_price(self.market_ui.unit);
        let price_color = match unit_tag {
            "div" => GOLD_HI,
            "chaos" => AMBER,
            _ => TEXT,
        };
        let vol_str = format_volume_compact(row.volume_24h, row.listing_count);
        let chg_color = if row.change_7d_pct >= 0.0 {
            GREEN
        } else {
            RED_BRIGHT
        };
        let chg_str = format!("{:+.1}%", row.change_7d_pct);

        let subtitle: Option<String> = match (&row.base_type, show_category_sub) {
            (Some(base), true) => Some(format!("{base} · {}", row.category)),
            (Some(base), false) => Some(format!("{base} · {}", row.category)),
            (None, true) => Some(row.category.clone()),
            (None, false) => None,
        };

        let fav_name = row.name.clone();
        let fav_key_click = fav_key.clone();

        div()
            .px(px(12.0))
            .py(px(7.5))
            .rounded(px(5.0))
            .bg(rgb(ROW_BG))
            .border_1()
            .border_color(rgb(ROW_BORDER))
            .hover(|s| s.bg(rgb(0x1a1611)).border_color(rgb(BORDER_HI)))
            .flex()
            .items_center()
            .gap(px(10.0))
            // Item column
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .gap(px(10.0))
                    .child(self.icon_framed(&row.name, 30.0))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .min_w_0()
                            .gap(px(1.0))
                            .child(
                                div()
                                    .text_size(px(13.0))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(rgb(TEXT))
                                    .truncate()
                                    .child(SharedString::from(row.name.clone())),
                            )
                            .when_some(subtitle, |d, sub| {
                                d.child(
                                    div()
                                        .text_size(px(10.5))
                                        .text_color(rgb(DIM))
                                        .truncate()
                                        .child(SharedString::from(sub)),
                                )
                            }),
                    ),
            )
            // Price column
            .child(
                div()
                    .w(px(COL_PRICE_W))
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .justify_end()
                    .gap(px(5.0))
                    .child(
                        div()
                            .text_size(px(13.5))
                            .font_weight(FontWeight::BOLD)
                            .text_color(rgb(price_color))
                            .child(SharedString::from(price_str)),
                    )
                    .child(self.market_currency_icon(unit_tag, 17.0))
                    .child(
                        div()
                            .text_size(px(10.5))
                            .text_color(rgb(MUTED))
                            .child(match unit_tag {
                                "div" => "d",
                                "chaos" => "c",
                                _ => "ex",
                            }),
                    ),
            )
            // 24h Volume / Listings column
            .child(
                div()
                    .w(px(COL_VOL_W))
                    .flex_shrink_0()
                    .flex()
                    .justify_end()
                    .text_size(px(12.5))
                    .text_color(rgb(TEXT_SOFT))
                    .child(SharedString::from(vol_str)),
            )
            // 7d History sparkline + % delta
            .child(
                div()
                    .w(px(COL_HIST_W))
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .justify_end()
                    .gap(px(8.0))
                    .child(render_market_sparkline(row.sparkline.clone(), row.change_7d_pct))
                    .child(
                        div()
                            .w(px(64.0))
                            .flex()
                            .justify_end()
                            .text_size(px(12.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgb(chg_color))
                            .child(SharedString::from(chg_str)),
                    ),
            )
            // ★ Bookmark toggle
            .child(
                div()
                    .w(px(COL_FAV_W))
                    .flex_shrink_0()
                    .flex()
                    .justify_center()
                    .child(
                        div()
                            .id(("mkt-fav", idx))
                            .w(px(28.0))
                            .h(px(28.0))
                            .rounded(px(4.0))
                            .cursor_pointer()
                            .border_1()
                            .bg(rgb(if is_fav { GOLD_DARK } else { 0x171410 }))
                            .border_color(rgb(if is_fav { GOLD } else { BORDER }))
                            .hover(|s| s.border_color(rgb(GOLD)).text_color(rgb(GOLD_HI)))
                            .flex()
                            .items_center()
                            .justify_center()
                            .text_size(px(13.5))
                            .text_color(rgb(if is_fav { GOLD_HI } else { MUTED }))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.toggle_market_favorite(
                                    fav_key_click.clone(),
                                    &fav_name,
                                    cx,
                                );
                            }))
                            .child(if is_fav { "★" } else { "☆" }),
                    ),
            )
    }
}
