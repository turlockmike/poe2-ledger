//! Native Ad-Free GPUI (`gpui 0.2.2`) Market / Currency Exchange & Unique Browser tab
//! for `PoE2 Crafting Bench`.
//!
//! Backed by `poe2_core::market_browser::MarketBrowserClient` with 5-minute per-category
//! disk caching, atomic `market_favorites.json` persistence, non-blocking background
//! refreshes, real GPUI `canvas` 7-day sparklines, and instant search/sort/unit switching.

#![cfg(windows)]

use crate::gpui_app::{
    AMBER, BORDER, BORDER_HI, CARD_2, DIM, GOLD, GOLD_DARK, GOLD_HI, GREEN, LedgerApp, MUTED,
    RECESS_BG, TEXT, TEXT_SOFT, col_sort_btn, poe_btn, poe_card, poe_seg, status_pill,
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
use std::sync::Arc;

const RED_BRIGHT: u32 = 0xff5e57;
const ROW_BG: u32 = 0x13110e;
const ROW_BORDER: u32 = 0x241e16;

// Strict aligned table column widths (header == every row)
const COL_PRICE_W: f32 = 136.0;
const COL_VOL_W: f32 = 104.0;
const COL_HIST_W: f32 = 186.0;
const COL_FAV_W: f32 = 44.0;
const DEFAULT_ROW_LIMIT: usize = 150;

#[derive(Debug, Clone, PartialEq, Eq)]
struct MarketRowsCacheKey {
    market_revision: u64,
    active_category: MarketCategory,
    show_all_exchange: bool,
    search_all_currencies: bool,
    search_query: String,
    sort_col: MarketSort,
    sort_asc: bool,
}

#[derive(Debug)]
struct CachedMarketRows {
    key: MarketRowsCacheKey,
    rows: Arc<Vec<MarketRow>>,
    total_rows: usize,
    is_multi_category: bool,
}

#[derive(Debug)]
pub struct MarketUiState {
    pub active_category: MarketCategory,
    /// When `true`, displays all 15 `EXCHANGE_CATEGORIES` unified in one sorted list.
    pub show_all_exchange: bool,
    /// When `true` (default), typing a search query in any Exchange category searches across
    /// all 15 `EXCHANGE_CATEGORIES` simultaneously.
    pub search_all_currencies: bool,
    pub unit: MarketPriceUnit,
    pub sort_col: MarketSort,
    pub sort_asc: bool,
    pub search_query: String,
    pub loaded_league: String,
    pub snapshots: HashMap<MarketCategory, MarketCatalogSnapshot>,
    pub favorites: HashSet<String>,
    /// Monotonic revision bumped whenever `snapshots` or `favorites` changes; invalidates `cached_rows`.
    pub market_revision: u64,
    cached_rows: Option<CachedMarketRows>,
    pub loading_category: Option<MarketCategory>,
    pub warming_all_exchange: bool,
    pub last_error: Option<String>,
    pub show_all_rows: bool,
    pub show_uniques_section: bool,
    fetch_gen: u64,
    warm_gen: u64,
}

impl Default for MarketUiState {
    fn default() -> Self {
        Self {
            active_category: MarketCategory::Currency,
            show_all_exchange: false,
            search_all_currencies: true,
            unit: MarketPriceUnit::All,
            sort_col: MarketSort::Price,
            sort_asc: false,
            search_query: String::new(),
            loaded_league: String::new(),
            snapshots: HashMap::new(),
            favorites: HashSet::new(),
            market_revision: 0,
            cached_rows: None,
            loading_category: None,
            warming_all_exchange: false,
            last_error: None,
            show_all_rows: false,
            show_uniques_section: false,
            fetch_gen: 0,
            warm_gen: 0,
        }
    }
}

impl MarketUiState {
    #[inline]
    pub(crate) fn bump_revision(&mut self) {
        self.market_revision = self.market_revision.wrapping_add(1);
        self.cached_rows = None;
    }

    /// Return cached filtered & sorted `MarketRow`s keyed by `(market_revision, category,
    /// show_all_exchange, search_all_currencies, search_query, sort_col, sort_asc)` so idle GPUI
    /// paints share an `Arc<Vec<MarketRow>>` with zero re-filtering, re-cloning, or re-sorting.
    pub(crate) fn resolved_rows_cached(&mut self) -> (Arc<Vec<MarketRow>>, usize, bool) {
        if let Some(ref c) = self.cached_rows
            && c.key.market_revision == self.market_revision
            && c.key.active_category == self.active_category
            && c.key.show_all_exchange == self.show_all_exchange
            && c.key.search_all_currencies == self.search_all_currencies
            && c.key.sort_col == self.sort_col
            && c.key.sort_asc == self.sort_asc
            && c.key.search_query == self.search_query
        {
            return (Arc::clone(&c.rows), c.total_rows, c.is_multi_category);
        }
        let (rows, total_rows, is_multi_category) = resolve_market_rows(
            &self.snapshots,
            &self.favorites,
            self.active_category,
            self.show_all_exchange,
            self.search_all_currencies,
            &self.search_query,
            self.sort_col,
            self.sort_asc,
        );
        let rows_arc = Arc::new(rows);
        self.cached_rows = Some(CachedMarketRows {
            key: MarketRowsCacheKey {
                market_revision: self.market_revision,
                active_category: self.active_category,
                show_all_exchange: self.show_all_exchange,
                search_all_currencies: self.search_all_currencies,
                search_query: self.search_query.clone(),
                sort_col: self.sort_col,
                sort_asc: self.sort_asc,
            },
            rows: Arc::clone(&rows_arc),
            total_rows,
            is_multi_category,
        });
        (rows_arc, total_rows, is_multi_category)
    }
}

/// Representative PoE2 `.webp` icon name for every Market category in the Ange sidebar.
pub(crate) fn market_category_icon_name(cat: MarketCategory) -> &'static str {
    match cat {
        MarketCategory::Favorites => "Divine Orb",
        MarketCategory::Currency => "Divine Orb",
        MarketCategory::Essences => "Essence of Horror",
        MarketCategory::Delirium => "Concentrated Liquid Isolation",
        MarketCategory::Breach => "Reaver Catalyst",
        MarketCategory::Abyss => "Ancient Rib",
        MarketCategory::Fragments => "Ancient Crisis Fragment",
        MarketCategory::Forgemarks => "Undying Hide",
        MarketCategory::Runes => "Perfect Iron Rune",
        MarketCategory::Ritual => "Omen of Whittling",
        MarketCategory::SoulCores => "Soul Core of Tacati",
        MarketCategory::Idols => "Idol of Sirrius",
        MarketCategory::UncutGems => "Uncut Skill Gem (Level 20)",
        MarketCategory::Expedition => "Void Flux",
        MarketCategory::LineageSupportGems => "Dialla's Desire",
        MarketCategory::Verisium => "Sovereign Alloy",
        MarketCategory::UniqueArmours => "Temporalis",
        MarketCategory::UniqueWeapons => "Tangletongue",
        MarketCategory::UniqueAccessories => "Astramentis",
        MarketCategory::UniqueJewels => "Against the Darkness",
        MarketCategory::UniqueFlasks => "Melting Maelstrom",
        MarketCategory::UniqueCharms => "Rite of Passage",
        MarketCategory::UniqueTablets => "The Grand Project",
        MarketCategory::PrecursorTablets => "Irradiated Tablet",
        MarketCategory::UniqueSanctumRelics => "Zarokh's Reliquary Key: Against the Darkness",
    }
}

/// Collect deduplicated rows across all 15 `EXCHANGE_CATEGORIES`.
pub(crate) fn collect_all_exchange_rows(
    snapshots: &HashMap<MarketCategory, MarketCatalogSnapshot>,
) -> Vec<MarketRow> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for &cat in EXCHANGE_CATEGORIES {
        if let Some(snap) = snapshots.get(&cat) {
            for row in &snap.rows {
                if seen.insert(row.favorite_key()) {
                    out.push(row.clone());
                }
            }
        }
    }
    out
}

/// Pure helper selecting and filtering Market rows, supporting:
/// - `"All Currencies"` unified view (`show_all_exchange == true`)
/// - Automatic cross-currency search across all 15 `EXCHANGE_CATEGORIES` whenever `search_query`
///   is non-empty (and `search_all_currencies` is enabled on an Exchange category)
/// - `Favorites` and individual Exchange/Unique categories.
///
/// Returns `(filtered_sorted_rows, total_source_rows, is_multi_category)`.
#[allow(clippy::too_many_arguments)]
pub(crate) fn resolve_market_rows(
    snapshots: &HashMap<MarketCategory, MarketCatalogSnapshot>,
    favorites: &HashSet<String>,
    active_cat: MarketCategory,
    show_all_exchange: bool,
    search_all_currencies: bool,
    search_query: &str,
    sort_col: MarketSort,
    sort_asc: bool,
) -> (Vec<MarketRow>, usize, bool) {
    let has_query = !search_query.trim().is_empty();
    let global_exchange_search = has_query
        && search_all_currencies
        && !active_cat.is_unique()
        && active_cat != MarketCategory::Favorites;

    let (raw_rows, is_multi_category) = if show_all_exchange || global_exchange_search {
        (collect_all_exchange_rows(snapshots), true)
    } else if active_cat == MarketCategory::Favorites {
        (
            MarketBrowserClient::collect_favorites_rows(snapshots, favorites),
            true,
        )
    } else if let Some(snap) = snapshots.get(&active_cat) {
        (snap.rows.clone(), false)
    } else {
        (Vec::new(), false)
    };

    let total_rows = raw_rows.len();
    let filtered = filter_and_sort_rows(&raw_rows, search_query, sort_col, sort_asc);
    (filtered, total_rows, is_multi_category)
}

#[inline]
pub(crate) fn should_commit_market_fetch(
    current_gen: u64,
    task_gen: u64,
    current_league: &str,
    task_league: &str,
) -> bool {
    current_gen == task_gen && current_league == task_league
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
            if let Some(&(last_x, _)) = coords.last() {
                area.line_to(point(px(last_x), px(bottom)));
            }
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
    /// a single gentle background warmup for any missing or stale Exchange categories so
    /// cross-currency search always covers all 15 Exchange categories.
    pub(crate) fn ensure_market_ready(&mut self, cx: &mut Context<Self>) {
        let league = self.snap.league.clone();
        if self.market_ui.loaded_league != league {
            let client = MarketBrowserClient::new(&self.state_dir);
            self.market_ui.snapshots = client.load_all_cached_categories(&league);
            self.market_ui.favorites = load_market_favorites(&self.state_dir, &league);
            self.market_ui.loaded_league = league;
            self.market_ui.bump_revision();
            self.market_ui.last_error = None;
            self.market_ui.loading_category = None;
            self.market_ui.warming_all_exchange = false;
            self.market_ui.fetch_gen = self.market_ui.fetch_gen.wrapping_add(1);
            self.market_ui.warm_gen = self.market_ui.warm_gen.wrapping_add(1);
            self.market_ui.show_all_rows = false;
        }

        // Warm any missing or stale categories across all 15 EXCHANGE_CATEGORIES in one gentle task
        let any_exchange_stale = EXCHANGE_CATEGORIES.iter().any(|cat| {
            self.market_ui
                .snapshots
                .get(cat)
                .is_none_or(|snap| !MarketBrowserClient::is_fresh(snap))
        });
        if any_exchange_stale && !self.market_ui.warming_all_exchange {
            self.spawn_warm_all_exchange(false, cx);
        }

        // If a Unique category is selected and missing/stale, fetch it too
        let cat = self.market_ui.active_category;
        if !self.market_ui.show_all_exchange && cat.is_unique() {
            let needs_fetch = self
                .market_ui
                .snapshots
                .get(&cat)
                .is_none_or(|snap| !MarketBrowserClient::is_fresh(snap));
            if needs_fetch && self.market_ui.loading_category != Some(cat) {
                self.spawn_market_fetch(cat, false, cx);
            }
        }
    }

    pub(crate) fn select_all_exchange(&mut self, cx: &mut Context<Self>) {
        self.market_ui.show_all_exchange = true;
        self.market_ui.last_error = None;
        self.market_ui.show_all_rows = false;
        if !self.market_ui.warming_all_exchange {
            self.spawn_warm_all_exchange(false, cx);
        }
        cx.notify();
    }

    pub(crate) fn select_market_category(
        &mut self,
        category: MarketCategory,
        cx: &mut Context<Self>,
    ) {
        self.market_ui.show_all_exchange = false;
        self.market_ui.active_category = category;
        self.market_ui.last_error = None;
        self.market_ui.show_all_rows = false;

        if category != MarketCategory::Favorites {
            // Instant 0ms disk load if not yet in memory
            if !self.market_ui.snapshots.contains_key(&category) {
                let client = MarketBrowserClient::new(&self.state_dir);
                if let Some(snap) = client.load_cached_category(&self.snap.league, category) {
                    self.market_ui.snapshots.insert(category, snap);
                    self.market_ui.bump_revision();
                }
            }
            let needs_fetch = self
                .market_ui
                .snapshots
                .get(&category)
                .is_none_or(|snap| !MarketBrowserClient::is_fresh(snap));
            if needs_fetch {
                self.spawn_market_fetch(category, false, cx);
            }
        }
        cx.notify();
    }

    /// Gently warm all missing/stale (or all 15 when `force == true`) `EXCHANGE_CATEGORIES`
    /// in a single non-blocking background task, streaming each snapshot into memory as it lands.
    pub(crate) fn spawn_warm_all_exchange(&mut self, force: bool, cx: &mut Context<Self>) {
        let mut cats: Vec<MarketCategory> = EXCHANGE_CATEGORIES
            .iter()
            .copied()
            .filter(|cat| {
                force
                    || self
                        .market_ui
                        .snapshots
                        .get(cat)
                        .is_none_or(|snap| !MarketBrowserClient::is_fresh(snap))
            })
            .collect();
        if cats.is_empty() {
            return;
        }
        // Prioritize the currently active exchange category first so it lands immediately
        if !self.market_ui.show_all_exchange
            && let Some(pos) = cats.iter().position(|c| *c == self.market_ui.active_category)
            && pos > 0
        {
            let active = cats.remove(pos);
            cats.insert(0, active);
        }

        self.market_ui.warm_gen = self.market_ui.warm_gen.wrapping_add(1);
        let warm_seq = self.market_ui.warm_gen;
        self.market_ui.warming_all_exchange = true;
        if force {
            self.market_ui.last_error = None;
        }

        let state_dir = self.state_dir.clone();
        let league = self.snap.league.clone();

        cx.spawn(async move |this, cx| {
            let client = Arc::new(MarketBrowserClient::new(&state_dir));
            for cat in cats {
                let client_bg = Arc::clone(&client);
                let league_bg = league.clone();
                let res = cx
                    .background_executor()
                    .spawn(async move { client_bg.fetch_category(&league_bg, cat, force) })
                    .await;

                let keep_going = this.update(cx, |app, cx| {
                    if !should_commit_market_fetch(
                        app.market_ui.warm_gen,
                        warm_seq,
                        &app.snap.league,
                        &league,
                    ) {
                        return false;
                    }
                    if let Ok(snap) = res {
                        app.market_ui.snapshots.insert(cat, snap);
                        app.market_ui.bump_revision();
                        cx.notify();
                    }
                    true
                });
                if !matches!(keep_going, Ok(true)) {
                    return;
                }
            }

            let _ = this.update(cx, |app, cx| {
                if should_commit_market_fetch(
                    app.market_ui.warm_gen,
                    warm_seq,
                    &app.snap.league,
                    &league,
                ) {
                    app.market_ui.warming_all_exchange = false;
                    cx.notify();
                }
            });
        })
        .detach();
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
        let league_check = league.clone();

        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    let client = MarketBrowserClient::new(&state_dir);
                    client.fetch_category(&league, category, force)
                })
                .await;

            let _ = this.update(cx, |app, cx| {
                if !should_commit_market_fetch(
                    app.market_ui.fetch_gen,
                    fetch_seq,
                    &app.snap.league,
                    &league_check,
                ) {
                    return;
                }
                if app.market_ui.loading_category == Some(category) {
                    app.market_ui.loading_category = None;
                }
                match result {
                    Ok(snap) => {
                        app.market_ui.snapshots.insert(category, snap);
                        app.market_ui.bump_revision();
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
        let league_check = league.clone();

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
                if !should_commit_market_fetch(
                    app.market_ui.fetch_gen,
                    fetch_seq,
                    &app.snap.league,
                    &league_check,
                ) {
                    return;
                }
                app.market_ui.loading_category = None;
                if !fetched.is_empty() {
                    for (cat, snap) in fetched {
                        app.market_ui.snapshots.insert(cat, snap);
                    }
                    app.market_ui.bump_revision();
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
        self.market_ui.bump_revision();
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

    pub(crate) fn render_market_exchange_body(
        &mut self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Div {
        self.ensure_market_ready(cx);

        let active_cat = self.market_ui.active_category;
        let show_all_exchange = self.market_ui.show_all_exchange;
        let is_warming = self.market_ui.warming_all_exchange;
        let is_loading = if show_all_exchange {
            is_warming
        } else {
            self.market_ui.loading_category == Some(active_cat)
                || (active_cat.is_exchange()
                    && !self.market_ui.snapshots.contains_key(&active_cat)
                    && is_warming)
        };
        let fav_count = self.market_ui.favorites.len();

        let (filtered, total_cat_rows, is_multi_category) = self.market_ui.resolved_rows_cached();

        let updated_at = if !show_all_exchange && active_cat == MarketCategory::Favorites {
            self.market_ui
                .snapshots
                .values()
                .map(|s| s.fetched_at)
                .max()
        } else if show_all_exchange || is_multi_category {
            EXCHANGE_CATEGORIES
                .iter()
                .filter_map(|c| self.market_ui.snapshots.get(c).map(|s| s.fetched_at))
                .max()
        } else {
            self.market_ui.snapshots.get(&active_cat).map(|s| s.fetched_at)
        };

        let exchange_loaded_count = EXCHANGE_CATEGORIES
            .iter()
            .filter(|c| self.market_ui.snapshots.contains_key(c))
            .count();

        let filtered_len = filtered.len();
        let display_cap = if self.market_ui.show_all_rows {
            filtered_len
        } else {
            filtered_len.min(DEFAULT_ROW_LIMIT)
        };

        // 1. Left Category Sidebar with real PoE2 .webp icons (PoE Overlay II style)
        let sidebar = self.render_market_sidebar(active_cat, show_all_exchange, fav_count, cx);

        // 2. Right Main Content Panel
        let has_query = !self.market_ui.search_query.trim().is_empty();
        let is_global_exchange_search =
            is_multi_category && has_query && active_cat != MarketCategory::Favorites;
        let cat_title: &str = if show_all_exchange {
            "All Currencies"
        } else if is_global_exchange_search {
            "All Currencies (Search)"
        } else {
            active_cat.label()
        };
        let header_icon_name: &str = if show_all_exchange || is_global_exchange_search {
            "Mirror of Kalandra"
        } else {
            market_category_icon_name(active_cat)
        };

        let updated_str = match updated_at {
            Some(dt) => {
                let local_str = dt.with_timezone(&Local).format("%I:%M %p");
                let age = fmt_relative_age(Some(dt));
                if is_warming {
                    format!("Syncing {exchange_loaded_count}/15 categories… · {age}")
                } else {
                    format!("Updated {age} ({local_str})")
                }
            }
            None if is_loading => format!("Loading {cat_title}…"),
            None => "Click Refresh to load".to_string(),
        };

        let units = [
            (MarketPriceUnit::All, None),
            (MarketPriceUnit::Divine, Some("Divine Orb")),
            (MarketPriceUnit::Chaos, Some("Chaos Orb")),
            (MarketPriceUnit::Exalted, Some("Exalted Orb")),
        ];

        let unit_switcher = poe_seg().children(units.into_iter().enumerate().map(|(i, (u, icon))| {
            let active = self.market_ui.unit == u;
            let mut btn = div()
                .id(("mkt-unit", i))
                .px(px(9.0))
                .py(px(4.0))
                .rounded(px(3.5))
                .cursor_pointer()
                .border_1()
                .flex()
                .items_center()
                .gap(px(5.0))
                .text_size(px(12.0))
                .font_weight(FontWeight::SEMIBOLD)
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.market_ui.unit = u;
                    cx.notify();
                }));

            btn = if active {
                btn.bg(rgb(GOLD_DARK))
                    .border_color(rgba(0xc8aa6e88))
                    .text_color(rgb(GOLD_HI))
            } else {
                btn.border_color(rgba(0x00000000))
                    .text_color(rgb(MUTED))
                    .hover(|s| s.text_color(rgb(TEXT)).bg(rgba(0xffffff08)))
            };

            if let Some(icon_name) = icon {
                btn = btn.child(self.icon_raw(icon_name, 16.0));
            }
            btn.child(u.label())
        }));

        let header_bar = div()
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
                    .child(if !show_all_exchange && active_cat == MarketCategory::Favorites {
                        div()
                            .w(px(24.0))
                            .h(px(24.0))
                            .flex()
                            .items_center()
                            .justify_center()
                            .text_size(px(18.0))
                            .text_color(rgb(GOLD_HI))
                            .child("★")
                            .into_any_element()
                    } else {
                        self.icon_raw(header_icon_name, 24.0)
                    })
                    .child(
                        div()
                            .font_family("Georgia")
                            .text_size(px(20.0))
                            .font_weight(FontWeight::BOLD)
                            .text_color(rgb(GOLD_HI))
                            .child(cat_title),
                    )
                    .child(
                        div()
                            .text_size(px(12.0))
                            .text_color(rgb(MUTED))
                            .child(updated_str),
                    )
                    .when(!is_loading && total_cat_rows > 0, |d| {
                        let count_lbl = if filtered_len != total_cat_rows {
                            format!("{filtered_len} / {total_cat_rows}")
                        } else {
                            format!("{total_cat_rows} items")
                        };
                        d.child(status_pill(&count_lbl, None, MUTED, 0x171410, 0x2e251a))
                    }),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(px(8.0))
                    .child(unit_switcher)
                    .child(
                        poe_btn("mkt-refresh")
                            .child(if is_loading { "↻ …" } else { "↻ Refresh" })
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if this.market_ui.show_all_exchange {
                                    if !this.market_ui.warming_all_exchange {
                                        this.spawn_warm_all_exchange(true, cx);
                                        cx.notify();
                                    }
                                } else if this.market_ui.loading_category.is_none() {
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
                        if this.market_ui.show_all_exchange {
                            this.spawn_warm_all_exchange(true, cx);
                        } else {
                            let cat = this.market_ui.active_category;
                            this.spawn_market_fetch(cat, true, cx);
                        }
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
        let vol_col_label = if !show_all_exchange && active_cat.is_unique() {
            "Listings"
        } else {
            "24h Volume"
        };

        let table_header = div()
            .px(px(12.0))
            .py(px(8.0))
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
                    .text_size(px(12.5))
                    .text_color(rgb(MUTED))
                    .child("★"),
            );

        // Table Rows
        let show_category_pill = is_multi_category || active_cat == MarketCategory::Favorites;
        let body_rows: AnyElement = if filtered.is_empty() {
            let empty_msg = if is_loading {
                format!("Loading {cat_title} from poe.ninja…")
            } else if !show_all_exchange && active_cat == MarketCategory::Favorites && fav_count == 0
            {
                "No bookmarked items yet. Click ☆ on any Exchange or Unique item to pin it to Favorites.".to_string()
            } else if has_query {
                format!(
                    "No items matching \"{}\" in {cat_title}.",
                    self.market_ui.search_query.trim(),
                )
            } else {
                format!("No {cat_title} market rows loaded yet. Click Refresh.")
            };
            div()
                .py(px(42.0))
                .flex()
                .items_center()
                .justify_center()
                .text_size(px(13.5))
                .text_color(rgb(MUTED))
                .child(empty_msg)
                .into_any_element()
        } else {
            let mut list = div().flex().flex_col().gap(px(4.0)).pt(px(4.0));
            for (idx, row) in filtered.iter().take(display_cap).enumerate() {
                list = list.child(self.render_market_row(idx, row, show_category_pill, cx));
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

        div()
            .w_full()
            .flex()
            .items_start()
            .gap(px(14.0))
            .child(sidebar)
            .child(main_panel)
    }

    fn render_market_sidebar(
        &self,
        active_cat: MarketCategory,
        show_all_exchange: bool,
        fav_count: usize,
        cx: &mut Context<Self>,
    ) -> Div {
        let total_exchange_items: usize = EXCHANGE_CATEGORIES
            .iter()
            .filter_map(|c| self.market_ui.snapshots.get(c).map(|s| s.rows.len()))
            .sum();
        let active_in_uniques = !show_all_exchange && active_cat.is_unique();
        let uniques_expanded = self.market_ui.show_uniques_section || active_in_uniques;

        let cat_row = |id_idx: usize,
                       cat: MarketCategory,
                       badge: Option<String>,
                       cx: &mut Context<Self>| {
            let is_active = !show_all_exchange && active_cat == cat;
            let cached_count = if cat == MarketCategory::Favorites {
                None
            } else {
                self.market_ui.snapshots.get(&cat).map(|s| s.rows.len())
            };
            let right_badge = badge.or_else(|| cached_count.map(|n| n.to_string()));
            let is_loading = self.market_ui.loading_category == Some(cat);

            let mut row = div()
                .id(("mkt-side", id_idx))
                .px(px(9.0))
                .py(px(6.5))
                .rounded(px(4.5))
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
                    .hover(|s| {
                        s.bg(rgb(CARD_2))
                            .border_color(rgb(BORDER))
                            .text_color(rgb(GOLD_HI))
                    })
            };

            let left_icon: AnyElement = if cat == MarketCategory::Favorites {
                div()
                    .w(px(20.0))
                    .h(px(20.0))
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_size(px(14.5))
                    .text_color(rgb(GOLD_HI))
                    .child("★")
                    .into_any_element()
            } else {
                self.icon_raw(market_category_icon_name(cat), 20.0)
            };

            row.child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .child(left_icon)
                    .child(
                        div()
                            .text_size(px(13.0))
                            .font_weight(if is_active {
                                FontWeight::SEMIBOLD
                            } else {
                                FontWeight::NORMAL
                            })
                            .truncate()
                            .child(cat.label()),
                    ),
            )
            .when_some(right_badge, |d, b| {
                d.child(
                    div()
                        .px(px(6.0))
                        .py(px(1.0))
                        .rounded_full()
                        .bg(if is_active || cat == MarketCategory::Favorites {
                            rgba(0xc8aa6e28)
                        } else {
                            rgba(0xffffff0a)
                        })
                        .font_family("Consolas")
                        .text_size(px(11.0))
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

        // Top "All Currencies" unified row
        let mut all_curr_row = div()
            .id("mkt-side-all-exchange")
            .px(px(9.0))
            .py(px(7.0))
            .rounded(px(4.5))
            .cursor_pointer()
            .border_1()
            .flex()
            .items_center()
            .justify_between()
            .gap(px(6.0))
            .on_click(cx.listener(|this, _, _, cx| {
                this.select_all_exchange(cx);
            }));

        all_curr_row = if show_all_exchange {
            all_curr_row
                .bg(rgb(GOLD_DARK))
                .border_color(rgb(GOLD))
                .text_color(rgb(GOLD_HI))
        } else {
            all_curr_row
                .bg(rgba(0x00000000))
                .border_color(rgba(0x00000000))
                .text_color(rgb(TEXT_SOFT))
                .hover(|s| {
                    s.bg(rgb(CARD_2))
                        .border_color(rgb(BORDER))
                        .text_color(rgb(GOLD_HI))
                })
        };

        all_curr_row = all_curr_row
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .child(self.icon_raw("Mirror of Kalandra", 20.0))
                    .child(
                        div()
                            .text_size(px(13.0))
                            .font_weight(if show_all_exchange {
                                FontWeight::SEMIBOLD
                            } else {
                                FontWeight::MEDIUM
                            })
                            .truncate()
                            .child("All Currencies"),
                    ),
            )
            .when(total_exchange_items > 0, |d| {
                d.child(
                    div()
                        .px(px(6.0))
                        .py(px(1.0))
                        .rounded_full()
                        .bg(if show_all_exchange {
                            rgba(0xc8aa6e28)
                        } else {
                            rgba(0xffffff0a)
                        })
                        .font_family("Consolas")
                        .text_size(px(11.0))
                        .text_color(rgb(if show_all_exchange { GOLD_HI } else { DIM }))
                        .child(total_exchange_items.to_string()),
                )
            });

        let mut rail = div()
            .id("mkt-sidebar-scroll")
            .w(px(222.0))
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
            .gap(px(2.5))
            .child(
                div()
                    .px(px(8.0))
                    .pb(px(3.0))
                    .text_size(px(10.5))
                    .font_weight(FontWeight::BOLD)
                    .text_color(rgb(DIM))
                    .child("EXCHANGE"),
            )
            .child(all_curr_row)
            .child(cat_row(
                0,
                MarketCategory::Favorites,
                Some(fav_count.to_string()),
                cx,
            ))
            .child(div().h(px(1.0)).w_full().my(px(4.0)).bg(rgb(BORDER)));

        let mut id_counter = 1usize;
        for &cat in EXCHANGE_CATEGORIES {
            rail = rail.child(cat_row(id_counter, cat, None, cx));
            id_counter += 1;
        }

        rail = rail.child(div().h(px(1.0)).w_full().my(px(5.0)).bg(rgb(BORDER)));

        let uniques_count = UNIQUE_CATEGORIES.len();
        rail = rail.child(
            div()
                .id("mkt-uniques-toggle")
                .px(px(9.0))
                .py(px(6.0))
                .rounded(px(4.0))
                .cursor_pointer()
                .text_size(px(12.0))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(rgb(MUTED))
                .hover(|s| s.text_color(rgb(GOLD_HI)).bg(rgb(CARD_2)))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.market_ui.show_uniques_section = !this.market_ui.show_uniques_section;
                    cx.notify();
                }))
                .child(if uniques_expanded {
                    format!("Uniques ({uniques_count}) ▾")
                } else {
                    format!("Uniques ({uniques_count}) ▸")
                }),
        );

        if uniques_expanded {
            for &cat in UNIQUE_CATEGORIES {
                rail = rail.child(cat_row(id_counter, cat, None, cx));
                id_counter += 1;
            }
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
                                    window.focus(&this.root_focus);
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
                                            .text_size(px(13.0))
                                            .text_color(rgb(DIM))
                                            .child(if self.market_ui.show_all_exchange
                                                || (self.market_ui.search_all_currencies
                                                    && !self.market_ui.active_category.is_unique()
                                                    && self.market_ui.active_category
                                                        != MarketCategory::Favorites)
                                            {
                                                "Search all 15 Exchange categories (e.g. whittling, hide, rune, divine)…"
                                            } else {
                                                "Search items…"
                                            }),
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
        show_category_pill: bool,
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

        let fav_name = row.name.clone();
        let fav_key_click = fav_key.clone();

        div()
            .px(px(12.0))
            .py(px(8.0))
            .rounded(px(5.0))
            .bg(rgb(ROW_BG))
            .border_1()
            .border_color(rgb(ROW_BORDER))
            .hover(|s| s.bg(rgb(0x1a1611)).border_color(rgb(BORDER_HI)))
            .flex()
            .items_center()
            .gap(px(10.0))
            // Item column (28x28 crisp PoE2 icon inside 34px frame + 14px name + optional category pill)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .gap(px(11.0))
                    .child(self.icon_framed(&row.name, 34.0))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .min_w_0()
                            .gap(px(2.0))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(8.0))
                                    .min_w_0()
                                    .child(
                                        div()
                                            .text_size(px(14.0))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(rgb(TEXT))
                                            .truncate()
                                            .child(SharedString::from(row.name.clone())),
                                    )
                                    .when(show_category_pill && !row.category.is_empty(), |d| {
                                        d.child(
                                            div()
                                                .flex_shrink_0()
                                                .px(px(6.5))
                                                .py(px(1.5))
                                                .rounded(px(3.5))
                                                .bg(rgb(0x1c1711))
                                                .border_1()
                                                .border_color(rgb(0x3a2f20))
                                                .text_size(px(11.0))
                                                .font_weight(FontWeight::MEDIUM)
                                                .text_color(rgb(GOLD))
                                                .child(SharedString::from(row.category.clone())),
                                        )
                                    }),
                            )
                            .when_some(row.base_type.clone(), |d, base| {
                                d.child(
                                    div()
                                        .text_size(px(11.5))
                                        .text_color(rgb(MUTED))
                                        .truncate()
                                        .child(SharedString::from(base)),
                                )
                            }),
                    ),
            )
            // Price column (with 16px Divine/Chaos/Exalted .webp icon)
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
                            .font_family("Consolas")
                            .text_size(px(14.0))
                            .font_weight(FontWeight::BOLD)
                            .text_color(rgb(price_color))
                            .child(SharedString::from(price_str)),
                    )
                    .child(self.market_currency_icon(unit_tag, 16.0))
                    .child(
                        div()
                            .text_size(px(11.5))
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
                    .font_family("Consolas")
                    .text_size(px(13.0))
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
                            .font_family("Consolas")
                            .text_size(px(12.5))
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
                            .text_size(px(14.0))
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

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Utc;

    fn mk_row(id: &str, name: &str, category: &str, price_div: f64) -> MarketRow {
        MarketRow {
            id: id.into(),
            name: name.into(),
            base_type: None,
            category: category.into(),
            price_div,
            price_chaos: price_div * 25.0,
            price_ex: price_div * 300.0,
            volume_24h: 1000.0,
            sparkline: vec![0.0, 5.0],
            change_7d_pct: 5.0,
            listing_count: None,
            icon_url: None,
        }
    }

    fn mk_snap(cat: MarketCategory, rows: Vec<MarketRow>) -> MarketCatalogSnapshot {
        MarketCatalogSnapshot {
            league: "Conquerors of Wraeclast".into(),
            category: cat,
            fetched_at: Utc::now(),
            ex_per_div: 300.0,
            chaos_per_div: 25.0,
            rows,
        }
    }

    #[test]
    fn cross_currency_search_and_all_exchange_mode_cover_all_categories() {
        let mut snaps = HashMap::new();
        snaps.insert(
            MarketCategory::Currency,
            mk_snap(
                MarketCategory::Currency,
                vec![mk_row("divine", "Divine Orb", "Currency", 1.0)],
            ),
        );
        snaps.insert(
            MarketCategory::Forgemarks,
            mk_snap(
                MarketCategory::Forgemarks,
                vec![mk_row("undying-hide", "Undying Hide", "Forgemarks", 2.5)],
            ),
        );
        snaps.insert(
            MarketCategory::Ritual,
            mk_snap(
                MarketCategory::Ritual,
                vec![mk_row("whittling", "Omen of Whittling", "Ritual", 4.0)],
            ),
        );
        let favs = HashSet::new();

        // While viewing Currency with empty search -> only Currency rows
        let (rows_cur, total_cur, is_multi_cur) = resolve_market_rows(
            &snaps,
            &favs,
            MarketCategory::Currency,
            false,
            true,
            "",
            MarketSort::Price,
            false,
        );
        assert_eq!(total_cur, 1);
        assert_eq!(rows_cur.len(), 1);
        assert!(!is_multi_cur);
        assert_eq!(rows_cur[0].name, "Divine Orb");

        // Typing "hide" while still on Currency automatically searches ALL 15 Exchange categories!
        let (rows_search, total_search, is_multi_search) = resolve_market_rows(
            &snaps,
            &favs,
            MarketCategory::Currency,
            false,
            true,
            "hide",
            MarketSort::Price,
            false,
        );
        assert_eq!(total_search, 3);
        assert!(is_multi_search);
        assert_eq!(rows_search.len(), 1);
        assert_eq!(rows_search[0].name, "Undying Hide");
        assert_eq!(rows_search[0].category, "Forgemarks");

        // All Currencies mode returns all exchange categories sorted descending by price
        let (rows_all, total_all, is_multi_all) = resolve_market_rows(
            &snaps,
            &favs,
            MarketCategory::Currency,
            true,
            true,
            "",
            MarketSort::Price,
            false,
        );
        assert_eq!(total_all, 3);
        assert!(is_multi_all);
        assert_eq!(rows_all[0].name, "Omen of Whittling");
        assert_eq!(rows_all[1].name, "Undying Hide");
        assert_eq!(rows_all[2].name, "Divine Orb");
    }

    #[test]
    fn every_market_category_has_non_empty_icon_name() {
        for cat in MarketCategory::all_fetchable() {
            assert!(
                !market_category_icon_name(cat).is_empty(),
                "missing icon name for {cat:?}"
            );
        }
    }

    #[test]
    fn market_ui_state_caches_filtered_rows_and_invalidates_on_key_or_revision_change() {
        let mut ui = MarketUiState::default();
        ui.snapshots.insert(
            MarketCategory::Currency,
            mk_snap(
                MarketCategory::Currency,
                vec![
                    mk_row("divine", "Divine Orb", "Currency", 1.0),
                    mk_row("chaos", "Chaos Orb", "Currency", 0.04),
                ],
            ),
        );
        ui.bump_revision();

        let (r1, tot1, _) = ui.resolved_rows_cached();
        let (r2, tot2, _) = ui.resolved_rows_cached();
        assert_eq!(tot1, 2);
        assert_eq!(tot2, 2);
        assert!(
            Arc::ptr_eq(&r1, &r2),
            "unchanged render key must reuse the exact Arc<Vec<MarketRow>> without re-sorting"
        );

        ui.search_query = "chaos".into();
        let (r3, _, _) = ui.resolved_rows_cached();
        assert!(!Arc::ptr_eq(&r1, &r3));
        assert_eq!(r3.len(), 1);
        assert_eq!(r3[0].name, "Chaos Orb");

        ui.search_query.clear();
        ui.sort_asc = true;
        let (r4, _, _) = ui.resolved_rows_cached();
        assert_eq!(r4[0].name, "Chaos Orb");

        ui.bump_revision();
        let (r5, _, _) = ui.resolved_rows_cached();
        assert!(!Arc::ptr_eq(&r4, &r5));
    }

    #[test]
    fn should_commit_market_fetch_rejects_stale_gen_or_league_switch() {
        assert!(should_commit_market_fetch(3, 3, "Standard", "Standard"));
        assert!(!should_commit_market_fetch(4, 3, "Standard", "Standard"));
        assert!(!should_commit_market_fetch(
            3,
            3,
            "Conquerors of Wraeclast",
            "Standard"
        ));
    }
}
