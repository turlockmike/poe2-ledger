//! Self-contained native GPUI (`gpui 0.2.2`) Merchant tab for `poe2-ledger`.
//!
//! Reads per-league `reprice_sheet.json` (via `poe2_core::reprice`) and optional
//! `morning_craft_playbook.json` from `poe2_core::state::league_state_dir(&state_dir, &league)`
//! using mtime caching so idle rendering performs zero disk I/O.
//!
//! Features:
//! - Sub-toggle: `Reprice Map (12×12)` | `Craft Playbook`
//! - 12×12 (or 24×24 quad) visual Merchant Stash Grid with exact `(x, y, w, h)` tiles,
//!   tab selector pills with actionable `CUT` counts, red `CUT` / green `RAISE` / dimmed `HOLD`
//!   styling, tile inspector, one-click copy `new_price` to clipboard, and `Mark Done` toggle
//!   persisting `done_ids` back to `reprice_sheet.json` via `WebCmd::MarkRepriceDone`.
//! - Craft Playbook view with `All` / `GO` / `TRAP` filter and expandable strategy cards.

#![cfg(windows)]

use crate::gpui_app::LedgerApp;
use crate::web::WebCmd;
use gpui::{
    BoxShadow, ClipboardItem, Context, Div, ElementId, FontWeight, SharedString, Stateful, div,
    linear_color_stop, linear_gradient, point, prelude::*, px, rgb, rgba,
};
use poe2_core::reprice::{RepriceItem, RepriceSheet, load_reprice_sheet, ordered_tabs, reprice_sheet_path};
use poe2_core::state::league_state_dir;
use serde::{Deserialize, Deserializer, Serialize};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

// PoE2 Dark-Gold Palette (matching gpui_app.rs)
const CARD_TOP: u32 = 0x151310;
const CARD_BOT: u32 = 0x110f0c;
const RECESS_BG: u32 = 0x0d0b09;
const BORDER: u32 = 0x32291e;
const GOLD: u32 = 0xc8aa6e;
const GOLD_HI: u32 = 0xf0d79e;
const GOLD_DARK: u32 = 0x2b2318;
const TEXT: u32 = 0xece6da;
const TEXT_SOFT: u32 = 0xcfc6b6;
const MUTED: u32 = 0x93897a;
const DIM: u32 = 0x6c6356;
const GREEN: u32 = 0x4df273;
const RED_BRIGHT: u32 = 0xff6b63;
const AMBER: u32 = 0xf0b94a;
const BLUE: u32 = 0x7ab8e8;

const GRID_CANVAS_PX: f32 = 552.0;
const MTIME_POLL_COOLDOWN: Duration = Duration::from_secs(2);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum MerchantSubTab {
    #[default]
    RepriceMap,
    CraftPlaybook,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PlaybookFilter {
    #[default]
    All,
    Go,
    Trap,
}

fn deserialize_string_or_num<'de, D>(deserializer: D) -> Result<String, D::Error>
where
    D: Deserializer<'de>,
{
    let val = Option::<serde_json::Value>::deserialize(deserializer)?;
    Ok(match val {
        Some(serde_json::Value::String(s)) => s,
        Some(serde_json::Value::Number(n)) => {
            if let Some(f) = n.as_f64() {
                format!("{f:+.0}%")
            } else {
                n.to_string()
            }
        }
        Some(serde_json::Value::Null) | None => String::new(),
        Some(other) => other.to_string(),
    })
}

/// Strategy card entry loaded from per-league `morning_craft_playbook.json`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct PlaybookStrategy {
    #[serde(default)]
    pub id: String,
    #[serde(default, alias = "name")]
    pub title: String,
    #[serde(default)]
    pub category: String,
    #[serde(default)]
    pub verdict: String,
    #[serde(default)]
    pub slot: String,
    #[serde(default)]
    pub odds_label: String,
    #[serde(default)]
    pub avg_attempts: String,
    #[serde(default, alias = "base_cost")]
    pub cost_per_attempt: String,
    #[serde(default)]
    pub exit_summary: String,
    #[serde(default)]
    pub nocraft_baseline: String,
    #[serde(default)]
    pub ev_div: Option<f64>,
    #[serde(default, deserialize_with = "deserialize_string_or_num")]
    pub roi_pct: String,
    #[serde(default)]
    pub bankroll_rec: String,
    #[serde(default)]
    pub source: String,
    #[serde(default, alias = "steps")]
    pub decision_tree: Vec<String>,
    #[serde(default)]
    pub salvage_rules: Vec<String>,
    #[serde(default, alias = "notes")]
    pub pitfalls: String,
    #[serde(default)]
    pub updated_utc: String,
}

#[derive(Debug, Clone, Default, Deserialize)]
struct PlaybookFile {
    #[serde(default)]
    updated_utc: String,
    #[serde(default)]
    strategies: Vec<PlaybookStrategy>,
}

/// Parse `morning_craft_playbook.json` supporting either `{ "strategies": [...] }` or `[...]`.
pub fn parse_playbook_json(raw: &str) -> Result<(String, Vec<PlaybookStrategy>), String> {
    if let Ok(doc) = serde_json::from_str::<PlaybookFile>(raw)
        && (!doc.strategies.is_empty() || raw.contains("\"strategies\""))
    {
        return Ok((doc.updated_utc, doc.strategies));
    }
    serde_json::from_str::<Vec<PlaybookStrategy>>(raw)
        .map(|list| (String::new(), list))
        .map_err(|e| format!("invalid playbook json: {e}"))
}

#[derive(Debug, Default)]
pub struct MerchantUiState {
    pub sub_tab: MerchantSubTab,
    pub selected_tab: Option<String>,
    pub selected_item_id: Option<String>,
    pub playbook_filter: PlaybookFilter,
    pub expanded_strategy_id: Option<String>,

    cached_league: String,
    last_stat_check: Option<Instant>,
    reprice_cache_key: Option<(PathBuf, Option<SystemTime>)>,
    reprice_sheet: Option<RepriceSheet>,
    playbook_cache_key: Option<(PathBuf, Option<SystemTime>)>,
    playbook_updated_utc: String,
    playbook_strategies: Vec<PlaybookStrategy>,
}

impl MerchantUiState {
    /// Mtime-cached loader for `reprice_sheet.json` and `morning_craft_playbook.json`.
    /// Idle repaints do zero disk I/O (stat checks are throttled and file reads only happen on mtime change).
    pub fn ensure_loaded(&mut self, state_dir: &Path, league: &str, force: bool) {
        let league_changed = self.cached_league != league;
        if !force
            && !league_changed
            && self
                .last_stat_check
                .is_some_and(|t| t.elapsed() < MTIME_POLL_COOLDOWN)
        {
            return;
        }
        self.cached_league = league.to_string();
        self.last_stat_check = Some(Instant::now());

        // 1) Reprice sheet (mtime cached)
        let r_path = reprice_sheet_path(state_dir, league);
        let r_mtime = std::fs::metadata(&r_path)
            .ok()
            .and_then(|m| m.modified().ok());
        let r_key = (r_path, r_mtime);
        if force || self.reprice_cache_key.as_ref() != Some(&r_key) {
            self.reprice_cache_key = Some(r_key);
            self.reprice_sheet = if r_mtime.is_some() {
                load_reprice_sheet(state_dir, league)
            } else {
                None
            };
            if league_changed {
                self.selected_tab = None;
                self.selected_item_id = None;
            }
        }

        // 2) Morning craft playbook (mtime cached)
        let p_path = league_state_dir(state_dir, league).join("morning_craft_playbook.json");
        let p_mtime = std::fs::metadata(&p_path)
            .ok()
            .and_then(|m| m.modified().ok());
        let p_key = (p_path.clone(), p_mtime);
        if force || self.playbook_cache_key.as_ref() != Some(&p_key) {
            self.playbook_cache_key = Some(p_key);
            if p_mtime.is_some()
                && let Ok(raw) = std::fs::read_to_string(&p_path)
                && let Ok((updated, strats)) = parse_playbook_json(&raw)
            {
                self.playbook_updated_utc = updated;
                self.playbook_strategies = strats;
            } else {
                self.playbook_updated_utc.clear();
                self.playbook_strategies.clear();
            }
        }
    }

    /// Optimistically toggle `id` in the cached `reprice_sheet.done_ids` for 0ms UI responsiveness.
    pub fn toggle_done_local(&mut self, id: &str) -> bool {
        let Some(ref mut sheet) = self.reprice_sheet else {
            return false;
        };
        if let Some(pos) = sheet.done_ids.iter().position(|d| d == id) {
            sheet.done_ids.remove(pos);
            false
        } else {
            sheet.done_ids.push(id.to_string());
            true
        }
    }
}

pub(crate) fn render_merchant_tab(app: &mut LedgerApp, cx: &mut Context<LedgerApp>) -> Div {
    let state_dir = app.state_dir.clone();
    let league = app.snap.league.clone();
    app.merchant_ui.ensure_loaded(&state_dir, &league, false);

    let sub_tab = app.merchant_ui.sub_tab;
    let reprice_count = app
        .merchant_ui
        .reprice_sheet
        .as_ref()
        .map(|s| {
            let done: HashSet<&str> = s.done_ids.iter().map(String::as_str).collect();
            s.items
                .iter()
                .filter(|it| {
                    let act = it.action.to_ascii_uppercase();
                    (act == "CUT" || act == "RAISE") && !done.contains(it.id.as_str())
                })
                .count()
        })
        .unwrap_or(0);
    let playbook_count = app.merchant_ui.playbook_strategies.len();

    let header_bar = poe_card()
        .py(px(12.0))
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
                        "merch-sub-reprice",
                        &format!("Reprice Map (12×12) · {reprice_count}"),
                        sub_tab == MerchantSubTab::RepriceMap,
                    )
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.merchant_ui.sub_tab = MerchantSubTab::RepriceMap;
                        cx.notify();
                    })),
                )
                .child(
                    seg_btn(
                        "merch-sub-playbook",
                        &format!("Craft Playbook · {playbook_count}"),
                        sub_tab == MerchantSubTab::CraftPlaybook,
                    )
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.merchant_ui.sub_tab = MerchantSubTab::CraftPlaybook;
                        cx.notify();
                    })),
                ),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(8.0))
                .when(
                    sub_tab == MerchantSubTab::RepriceMap
                        && app
                            .merchant_ui
                            .reprice_sheet
                            .as_ref()
                            .is_some_and(|s| !s.at_utc.is_empty()),
                    |d| {
                        let ts = app
                            .merchant_ui
                            .reprice_sheet
                            .as_ref()
                            .map(|s| s.at_utc.chars().take(19).collect::<String>())
                            .unwrap_or_default();
                        d.child(status_pill(&format!("Sheet: {ts}"), MUTED, 0x171410, 0x2e251a))
                    },
                )
                .when(
                    sub_tab == MerchantSubTab::CraftPlaybook
                        && !app.merchant_ui.playbook_updated_utc.is_empty(),
                    |d| {
                        let ts: String = app
                            .merchant_ui
                            .playbook_updated_utc
                            .chars()
                            .take(19)
                            .collect();
                        d.child(status_pill(
                            &format!("Updated: {ts}"),
                            MUTED,
                            0x171410,
                            0x2e251a,
                        ))
                    },
                )
                .child(
                    poe_btn("merch-reload")
                        .child("Reload Files")
                        .on_click(cx.listener(|this, _, _, cx| {
                            let sd = this.state_dir.clone();
                            let lg = this.snap.league.clone();
                            this.merchant_ui.ensure_loaded(&sd, &lg, true);
                            this.show_toast("Reloaded merchant files", GOLD);
                            cx.notify();
                        })),
                ),
        );

    let body = match sub_tab {
        MerchantSubTab::RepriceMap => render_reprice_view(app, cx),
        MerchantSubTab::CraftPlaybook => render_playbook_view(app, cx),
    };

    div()
        .flex()
        .flex_col()
        .gap(px(14.0))
        .child(header_bar)
        .child(body)
}

fn render_reprice_view(app: &mut LedgerApp, cx: &mut Context<LedgerApp>) -> Div {
    let Some(sheet) = app.merchant_ui.reprice_sheet.clone() else {
        return poe_card()
            .py(px(34.0))
            .px(px(28.0))
            .flex()
            .flex_col()
            .items_center()
            .gap(px(10.0))
            .child(
                div()
                    .font_family("Georgia")
                    .text_size(px(18.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(rgb(GOLD_HI))
                    .child("No Merchant Reprice Sheet Found"),
            )
            .child(
                div()
                    .max_w(px(600.0))
                    .text_size(px(12.5))
                    .text_color(rgb(MUTED))
                    .child("Place a per-league reprice_sheet.json inside your active league state directory to visualize 12×12 Merchant Tabs, copy new prices with one click, and track completed reprices. In PoE2, press Alt+R to cycle the live in-game reprice overlay."),
            );
    };

    let tabs = ordered_tabs(&sheet);
    if tabs.is_empty() {
        return poe_card()
            .p(px(24.0))
            .child(
                div()
                    .text_size(px(13.0))
                    .text_color(rgb(MUTED))
                    .child("reprice_sheet.json contains no merchant tab items."),
            );
    }

    let active_tab = match app.merchant_ui.selected_tab.as_ref() {
        Some(t) if tabs.iter().any(|x| x == t) => t.clone(),
        _ => {
            let first = tabs[0].clone();
            app.merchant_ui.selected_tab = Some(first.clone());
            first
        }
    };

    let done_set: HashSet<String> = sheet.done_ids.iter().cloned().collect();
    let grid_dim = sheet
        .tabs
        .get(&active_tab)
        .map(|m| m.grid.max(12))
        .unwrap_or(12);

    let tab_items: Vec<RepriceItem> = sheet
        .items
        .iter()
        .filter(|it| it.tab == active_tab)
        .cloned()
        .collect();

    // Auto-select first actionable tile in tab if current selection isn't in this tab
    let selected_item = match app.merchant_ui.selected_item_id.as_ref() {
        Some(id) => tab_items.iter().find(|it| &it.id == id).cloned(),
        None => None,
    }
    .or_else(|| {
        tab_items
            .iter()
            .find(|it| {
                let a = it.action.to_ascii_uppercase();
                (a == "CUT" || a == "RAISE") && !done_set.contains(&it.id)
            })
            .or_else(|| tab_items.first())
            .cloned()
    });
    let selected_id = selected_item.as_ref().map(|it| it.id.clone());

    // Tab selector pills with actionable CUT counts
    let mut tab_pills = div().flex().flex_wrap().items_center().gap(px(6.0));
    for (ti, tab_name) in tabs.iter().enumerate() {
        let mut cut_left = 0usize;
        let mut raise_left = 0usize;
        let mut total_cnt = 0usize;
        for it in sheet.items.iter().filter(|i| &i.tab == tab_name) {
            total_cnt += 1;
            if done_set.contains(&it.id) {
                continue;
            }
            match it.action.to_ascii_uppercase().as_str() {
                "CUT" => cut_left += 1,
                "RAISE" => raise_left += 1,
                _ => {}
            }
        }
        let is_active = tab_name == &active_tab;
        let tab_clone = tab_name.clone();
        let mut pill = div()
            .id(("merch-tab-pill", ti))
            .px(px(11.0))
            .py(px(5.5))
            .rounded(px(4.0))
            .cursor_pointer()
            .border_1()
            .flex()
            .items_center()
            .gap(px(6.0))
            .bg(if is_active {
                rgb(GOLD_DARK)
            } else {
                rgb(0x14110d)
            })
            .border_color(rgb(if is_active { GOLD } else { BORDER }))
            .hover(|s| s.border_color(rgb(GOLD)))
            .on_click(cx.listener(move |this, _, _, cx| {
                this.merchant_ui.selected_tab = Some(tab_clone.clone());
                this.merchant_ui.selected_item_id = None;
                cx.notify();
            }))
            .child(
                div()
                    .text_size(px(12.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(rgb(if is_active { GOLD_HI } else { TEXT_SOFT }))
                    .child(tab_name.clone()),
            );

        if cut_left > 0 {
            pill = pill.child(
                div()
                    .px(px(5.5))
                    .py(px(1.0))
                    .rounded_full()
                    .bg(rgba(0xff6b6329))
                    .border_1()
                    .border_color(rgba(0xff6b6380))
                    .text_size(px(10.0))
                    .font_weight(FontWeight::BOLD)
                    .text_color(rgb(RED_BRIGHT))
                    .child(format!("{cut_left} CUT")),
            );
        } else if raise_left > 0 {
            pill = pill.child(
                div()
                    .px(px(5.5))
                    .py(px(1.0))
                    .rounded_full()
                    .bg(rgba(0x4df27324))
                    .border_1()
                    .border_color(rgba(0x4df27370))
                    .text_size(px(10.0))
                    .font_weight(FontWeight::BOLD)
                    .text_color(rgb(GREEN))
                    .child(format!("{raise_left} RAISE")),
            );
        } else {
            pill = pill.child(
                div()
                    .text_size(px(10.5))
                    .text_color(rgb(DIM))
                    .child(format!("{total_cnt}")),
            );
        }

        tab_pills = tab_pills.child(pill);
    }

    // 12×12 (or 24×24) Visual Grid Canvas
    let cell_px = GRID_CANVAS_PX / (grid_dim as f32);
    let mut grid_canvas = div()
        .relative()
        .w(px(GRID_CANVAS_PX))
        .h(px(GRID_CANVAS_PX))
        .flex_shrink_0()
        .rounded(px(5.0))
        .bg(rgb(0x0b0908))
        .border_1()
        .border_color(rgb(0x3f3324))
        .overflow_hidden();

    // Draw subtle column & row grid lines
    for i in 1..grid_dim {
        let offset = i as f32 * cell_px;
        grid_canvas = grid_canvas
            .child(
                div()
                    .absolute()
                    .left(px(offset))
                    .top(px(0.0))
                    .w(px(1.0))
                    .h(px(GRID_CANVAS_PX))
                    .bg(rgba(0x32291e55)),
            )
            .child(
                div()
                    .absolute()
                    .left(px(0.0))
                    .top(px(offset))
                    .w(px(GRID_CANVAS_PX))
                    .h(px(1.0))
                    .bg(rgba(0x32291e55)),
            );
    }

    // Place item tiles at exact (x, y, w, h)
    for (idx, it) in tab_items.iter().enumerate() {
        let act = it.action.to_ascii_uppercase();
        let is_done = done_set.contains(&it.id);
        let is_sel = selected_id.as_deref() == Some(it.id.as_str());

        let tile_x = (it.x as f32 * cell_px + 1.5).min(GRID_CANVAS_PX - cell_px);
        let tile_y = (it.y as f32 * cell_px + 1.5).min(GRID_CANVAS_PX - cell_px);
        let tile_w = (it.w.max(1) as f32 * cell_px - 3.0).max(16.0);
        let tile_h = (it.h.max(1) as f32 * cell_px - 3.0).max(16.0);

        let (bg_col, bdr_col, txt_col, badge_txt) = if is_done {
            (rgba(0x1f2b1f77), rgb(0x38573b), DIM, Some("✓"))
        } else {
            match act.as_str() {
                "CUT" => (rgba(0xe8484836), rgb(RED_BRIGHT), RED_BRIGHT, Some("CUT")),
                "RAISE" => (rgba(0x4df27328), rgb(GREEN), GREEN, Some("UP")),
                _ => (rgba(0x1e1a15aa), rgb(0x3a3125), MUTED, None),
            }
        };

        let price_str = if act == "HOLD" || is_done {
            it.current_price.clone()
        } else {
            it.new_price.clone()
        };
        let show_sub = !is_done && (act == "CUT" || act == "RAISE") && tile_h >= 42.0;
        let show_name = tile_w >= 72.0 && tile_h >= 66.0;
        let item_id_click = it.id.clone();

        let mut tile = div()
            .id(("merch-tile", idx))
            .absolute()
            .left(px(tile_x))
            .top(px(tile_y))
            .w(px(tile_w))
            .h(px(tile_h))
            .rounded(px(3.5))
            .cursor_pointer()
            .bg(bg_col)
            .border_1()
            .border_color(if is_sel { rgb(GOLD_HI) } else { bdr_col })
            .px(px(3.0))
            .py(px(2.0))
            .overflow_hidden()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(px(1.0))
            .hover(|s| s.border_color(rgb(GOLD_HI)))
            .on_click(cx.listener(move |this, _, _, cx| {
                this.merchant_ui.selected_item_id = Some(item_id_click.clone());
                cx.notify();
            }));

        if is_sel {
            tile = tile.border_2().shadow(vec![BoxShadow {
                color: rgba(0xf0d79e77).into(),
                offset: point(px(0.0), px(0.0)),
                blur_radius: px(10.0),
                spread_radius: px(0.0),
            }]);
        }

        if let Some(b) = badge_txt
            && tile_h >= 34.0
        {
            tile = tile.child(
                div()
                    .text_size(px(if grid_dim > 12 { 8.0 } else { 9.0 }))
                    .font_weight(FontWeight::BOLD)
                    .text_color(rgb(txt_col))
                    .child(b),
            );
        }

        tile = tile.child(
            div()
                .font_family("Consolas")
                .text_size(px(if grid_dim > 12 {
                    9.5
                } else if tile_w < 54.0 {
                    10.5
                } else {
                    12.5
                }))
                .font_weight(FontWeight::BOLD)
                .text_color(rgb(if is_done { DIM } else if act == "HOLD" { TEXT_SOFT } else { TEXT }))
                .truncate()
                .child(price_str),
        );

        if show_sub {
            tile = tile.child(
                div()
                    .font_family("Consolas")
                    .text_size(px(9.5))
                    .text_color(rgb(MUTED))
                    .truncate()
                    .child(format!("was {}", it.current_price)),
            );
        }

        if show_name {
            tile = tile.child(
                div()
                    .w_full()
                    .text_size(px(9.5))
                    .text_color(rgb(if is_done { DIM } else { MUTED }))
                    .truncate()
                    .child(it.name.clone()),
            );
        }

        grid_canvas = grid_canvas.child(tile);
    }

    // Right panel: Selected Tile Inspector + Actionable Queue
    let inspector_card = render_tile_inspector(selected_item.as_ref(), &done_set, cx);
    let queue_card = render_tab_queue(&tab_items, selected_id.as_deref(), &done_set, cx);

    let mut root = div().flex().flex_col().gap(px(14.0));
    root = root.child(
        poe_card()
            .py(px(12.0))
            .px(px(16.0))
            .flex()
            .flex_col()
            .gap(px(10.0))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(card_heading("Merchant Tabs"))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(10.0))
                            .text_size(px(11.0))
                            .child(legend_chip("CUT", RED_BRIGHT))
                            .child(legend_chip("RAISE", GREEN))
                            .child(legend_chip("HOLD", MUTED))
                            .child(legend_chip("DONE", 0x5c8a60)),
                    ),
            )
            .child(tab_pills),
    );

    root = root.child(
        div()
            .flex()
            .flex_wrap()
            .items_start()
            .gap(px(16.0))
            .child(
                poe_card()
                    .p(px(14.0))
                    .flex()
                    .flex_col()
                    .gap(px(8.0))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .font_family("Georgia")
                                    .text_size(px(14.5))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(rgb(GOLD_HI))
                                    .child(format!("Tab \"{active_tab}\" ({grid_dim}×{grid_dim})")),
                            )
                            .child(
                                div()
                                    .text_size(px(11.5))
                                    .text_color(rgb(MUTED))
                                    .child(format!("{} items · Alt+R HUD overlay", tab_items.len())),
                            ),
                    )
                    .child(grid_canvas),
            )
            .child(
                div()
                    .flex_1()
                    .min_w(px(340.0))
                    .flex()
                    .flex_col()
                    .gap(px(14.0))
                    .child(inspector_card)
                    .child(queue_card),
            ),
    );

    root
}

fn render_tile_inspector(
    item: Option<&RepriceItem>,
    done_set: &HashSet<String>,
    cx: &mut Context<LedgerApp>,
) -> Div {
    let Some(it) = item else {
        return poe_card().p(px(16.0)).child(
            div()
                .text_size(px(12.5))
                .text_color(rgb(MUTED))
                .child("Click any tile on the 12×12 Merchant Grid to inspect its price and mark it done."),
        );
    };

    let act = it.action.to_ascii_uppercase();
    let is_done = done_set.contains(&it.id);
    let act_col = match act.as_str() {
        "CUT" => RED_BRIGHT,
        "RAISE" => GREEN,
        _ => MUTED,
    };

    let copy_price = it.new_price.clone();
    let toggle_id = it.id.clone();

    poe_card()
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
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap(px(2.0))
                        .child(
                            div()
                                .font_family("Georgia")
                                .text_size(px(17.0))
                                .font_weight(FontWeight::BOLD)
                                .text_color(rgb(GOLD_HI))
                                .truncate()
                                .child(it.name.clone()),
                        )
                        .when(!it.base.is_empty(), |d| {
                            d.child(
                                div()
                                    .text_size(px(12.0))
                                    .text_color(rgb(MUTED))
                                    .child(it.base.clone()),
                            )
                        }),
                )
                .child(
                    div()
                        .px(px(8.0))
                        .py(px(3.0))
                        .rounded(px(4.0))
                        .bg(rgba((act_col << 8) | 0x26))
                        .border_1()
                        .border_color(rgb(act_col))
                        .text_size(px(11.0))
                        .font_weight(FontWeight::BOLD)
                        .text_color(rgb(act_col))
                        .child(if is_done {
                            format!("{act} · DONE")
                        } else {
                            act.clone()
                        }),
                ),
        )
        .child(
            div()
                .px(px(12.0))
                .py(px(10.0))
                .rounded(px(5.0))
                .bg(rgb(RECESS_BG))
                .border_1()
                .border_color(rgb(BORDER))
                .flex()
                .items_center()
                .justify_between()
                .gap(px(12.0))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(10.0))
                        .child(
                            div()
                                .font_family("Consolas")
                                .text_size(px(15.0))
                                .text_color(rgb(MUTED))
                                .child(it.current_price.clone()),
                        )
                        .child(div().text_size(px(14.0)).text_color(rgb(GOLD)).child("→"))
                        .child(
                            div()
                                .font_family("Consolas")
                                .text_size(px(20.0))
                                .font_weight(FontWeight::BOLD)
                                .text_color(rgb(act_col))
                                .child(it.new_price.clone()),
                        ),
                )
                .child(
                    div()
                        .font_family("Consolas")
                        .text_size(px(11.5))
                        .text_color(rgb(MUTED))
                        .child(format!(
                            "Col {} · Row {} ({}×{}) · {:.1}h",
                            it.x + 1,
                            it.y + 1,
                            it.w.max(1),
                            it.h.max(1),
                            it.age_hours
                        )),
                ),
        )
        .when(!it.reason.is_empty(), |d| {
            d.child(
                div()
                    .text_size(px(12.0))
                    .text_color(rgb(TEXT_SOFT))
                    .child(it.reason.clone()),
            )
        })
        .child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap(px(8.0))
                .child(
                    poe_primary_btn("merch-copy-price", &format!("Copy Price ({})", it.new_price))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            cx.write_to_clipboard(ClipboardItem::new_string(copy_price.clone()));
                            this.show_toast(
                                format!("Copied \"{copy_price}\" to clipboard"),
                                GOLD,
                            );
                            cx.notify();
                        })),
                )
                .child(
                    poe_btn("merch-toggle-done")
                        .child(if is_done {
                            "Undo Done"
                        } else {
                            "✓ Mark Reprice Done"
                        })
                        .on_click(cx.listener(move |this, _, _, cx| {
                            let now_done = this.merchant_ui.toggle_done_local(&toggle_id);
                            let _ = this.cmd_tx.send(WebCmd::MarkRepriceDone {
                                id: toggle_id.clone(),
                            });
                            this.show_toast(
                                if now_done {
                                    "Marked item repriced (saved)"
                                } else {
                                    "Re-opened item on reprice sheet"
                                },
                                if now_done { GREEN } else { AMBER },
                            );
                            cx.notify();
                        })),
                ),
        )
}

fn render_tab_queue(
    tab_items: &[RepriceItem],
    selected_id: Option<&str>,
    done_set: &HashSet<String>,
    cx: &mut Context<LedgerApp>,
) -> Div {
    let mut actionable: Vec<&RepriceItem> = tab_items
        .iter()
        .filter(|it| {
            let act = it.action.to_ascii_uppercase();
            act == "CUT" || act == "RAISE"
        })
        .collect();
    // Undone first, then CUT before RAISE, then row/col order
    actionable.sort_by(|a, b| {
        done_set
            .contains(&a.id)
            .cmp(&done_set.contains(&b.id))
            .then_with(|| a.y.cmp(&b.y))
            .then_with(|| a.x.cmp(&b.x))
    });

    let remaining = actionable
        .iter()
        .filter(|it| !done_set.contains(&it.id))
        .count();

    let mut rows = div().flex().flex_col().gap(px(5.0));
    if actionable.is_empty() {
        rows = rows.child(
            div()
                .text_size(px(12.0))
                .text_color(rgb(MUTED))
                .child("All items in this tab are HOLD — no cuts or raises needed."),
        );
    } else {
        for (idx, it) in actionable.iter().take(16).enumerate() {
            let is_done = done_set.contains(&it.id);
            let is_sel = selected_id == Some(it.id.as_str());
            let act = it.action.to_ascii_uppercase();
            let col = if is_done {
                DIM
            } else if act == "CUT" {
                RED_BRIGHT
            } else {
                GREEN
            };
            let id_click = it.id.clone();

            rows = rows.child(
                div()
                    .id(("merch-q-row", idx))
                    .px(px(10.0))
                    .py(px(6.5))
                    .rounded(px(4.0))
                    .cursor_pointer()
                    .bg(rgb(if is_sel { 0x201a12 } else { 0x13110d }))
                    .border_1()
                    .border_color(rgb(if is_sel { GOLD } else { 0x282118 }))
                    .hover(|s| s.border_color(rgb(GOLD)))
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(8.0))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.merchant_ui.selected_item_id = Some(id_click.clone());
                        cx.notify();
                    }))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .items_center()
                            .gap(px(7.0))
                            .child(
                                div()
                                    .font_family("Consolas")
                                    .text_size(px(10.5))
                                    .text_color(rgb(DIM))
                                    .child(format!("C{:02}R{:02}", it.x + 1, it.y + 1)),
                            )
                            .child(
                                div()
                                    .text_size(px(11.0))
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(rgb(col))
                                    .child(if is_done {
                                        "✓".to_string()
                                    } else {
                                        act.clone()
                                    }),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .text_size(px(12.0))
                                    .text_color(rgb(if is_done { DIM } else { TEXT }))
                                    .truncate()
                                    .child(it.name.clone()),
                            ),
                    )
                    .child(
                        div()
                            .flex_shrink_0()
                            .font_family("Consolas")
                            .text_size(px(11.5))
                            .font_weight(FontWeight::BOLD)
                            .text_color(rgb(col))
                            .child(format!("{} → {}", it.current_price, it.new_price)),
                    ),
            );
        }
    }

    poe_card()
        .flex()
        .flex_col()
        .gap(px(9.0))
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .child(card_heading("Actionable Queue"))
                .child(
                    div()
                        .text_size(px(11.5))
                        .text_color(rgb(MUTED))
                        .child(format!("{remaining} remaining")),
                ),
        )
        .child(rows)
}

fn render_playbook_view(app: &mut LedgerApp, cx: &mut Context<LedgerApp>) -> Div {
    let strategies = app.merchant_ui.playbook_strategies.clone();
    if strategies.is_empty() {
        return poe_card()
            .py(px(34.0))
            .px(px(28.0))
            .flex()
            .flex_col()
            .items_center()
            .gap(px(10.0))
            .child(
                div()
                    .font_family("Georgia")
                    .text_size(px(18.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(rgb(GOLD_HI))
                    .child("No Craft Playbook Loaded"),
            )
            .child(
                div()
                    .max_w(px(600.0))
                    .text_size(px(12.5))
                    .text_color(rgb(MUTED))
                    .child("Place an optional morning_craft_playbook.json inside your active league state directory to view verified GO / TRAP crafting strategies, base costs, EV/ROI, and step-by-step decision trees."),
            );
    }

    let filter = app.merchant_ui.playbook_filter;
    let expanded_id = app.merchant_ui.expanded_strategy_id.clone();

    let total_cnt = strategies.len();
    let go_cnt = strategies
        .iter()
        .filter(|s| s.verdict.eq_ignore_ascii_case("GO"))
        .count();
    let trap_cnt = strategies
        .iter()
        .filter(|s| s.verdict.eq_ignore_ascii_case("TRAP"))
        .count();

    let filtered: Vec<&PlaybookStrategy> = strategies
        .iter()
        .filter(|s| match filter {
            PlaybookFilter::All => true,
            PlaybookFilter::Go => s.verdict.eq_ignore_ascii_case("GO"),
            PlaybookFilter::Trap => s.verdict.eq_ignore_ascii_case("TRAP"),
        })
        .collect();

    let filter_bar = div()
        .flex()
        .items_center()
        .justify_between()
        .gap(px(10.0))
        .child(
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
                ),
        )
        .child(
            div()
                .text_size(px(11.5))
                .text_color(rgb(MUTED))
                .child("Click any strategy card to expand steps & pitfalls"),
        );

    let mut cards = div().flex().flex_col().gap(px(10.0));
    for (idx, strat) in filtered.iter().enumerate() {
        let key_id = if strat.id.is_empty() {
            format!("strat-{idx}")
        } else {
            strat.id.clone()
        };
        let is_expanded = expanded_id.as_deref() == Some(key_id.as_str());
        let verdict_up = strat.verdict.to_ascii_uppercase();
        let (v_col, v_bdr) = if verdict_up == "GO" {
            (GREEN, 0x2c663a)
        } else if verdict_up == "TRAP" {
            (RED_BRIGHT, 0x6e2a28)
        } else {
            (AMBER, 0x5c4620)
        };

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
                .p(px(14.0))
                .cursor_pointer()
                .flex()
                .flex_col()
                .gap(px(8.0))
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
                        .flex()
                        .flex_wrap()
                        .items_start()
                        .justify_between()
                        .gap(px(10.0))
                        .child(
                            div()
                                .flex_1()
                                .min_w(px(280.0))
                                .flex()
                                .flex_wrap()
                                .items_center()
                                .gap(px(8.0))
                                .child(
                                    div()
                                        .px(px(7.5))
                                        .py(px(2.0))
                                        .rounded(px(4.0))
                                        .bg(rgba((v_col << 8) | 0x26))
                                        .border_1()
                                        .border_color(rgb(v_col))
                                        .text_size(px(11.0))
                                        .font_weight(FontWeight::BOLD)
                                        .text_color(rgb(v_col))
                                        .child(if verdict_up.is_empty() {
                                            "NOTE".to_string()
                                        } else {
                                            verdict_up.clone()
                                        }),
                                )
                                .when(!strat.slot.is_empty(), |d| {
                                    d.child(status_pill(&strat.slot, GOLD_HI, 0x201a11, 0x5c4a2e))
                                })
                                .child(
                                    div()
                                        .font_family("Georgia")
                                        .text_size(px(14.5))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(rgb(TEXT))
                                        .child(strat.title.clone()),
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
                                        .font_family("Consolas")
                                        .text_size(px(14.5))
                                        .font_weight(FontWeight::BOLD)
                                        .text_color(rgb(ev_col))
                                        .child(ev_str),
                                )
                                .child(
                                    div()
                                        .text_size(px(11.0))
                                        .text_color(rgb(MUTED))
                                        .child(if is_expanded { "▲" } else { "▼" }),
                                ),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .gap(px(12.0))
                        .text_size(px(11.5))
                        .when(!strat.roi_pct.is_empty(), |d| {
                            d.child(kv_inline("ROI:", &strat.roi_pct, ev_col))
                        })
                        .when(!strat.cost_per_attempt.is_empty(), |d| {
                            d.child(kv_inline("Cost:", &strat.cost_per_attempt, TEXT_SOFT))
                        })
                        .when(!strat.bankroll_rec.is_empty(), |d| {
                            d.child(kv_inline("Bankroll:", &strat.bankroll_rec, GOLD))
                        }),
                )
                .when(!strat.exit_summary.is_empty(), |d| {
                    d.child(
                        div()
                            .text_size(px(11.5))
                            .text_color(rgb(MUTED))
                            .child(strat.exit_summary.clone()),
                    )
                }),
        );

        if is_expanded {
            let mut details = div()
                .px(px(14.0))
                .py(px(12.0))
                .border_t_1()
                .border_color(rgb(BORDER))
                .bg(rgb(RECESS_BG))
                .flex()
                .flex_col()
                .gap(px(8.0));

            if !strat.odds_label.is_empty() {
                details = details.child(kv_inline("Odds:", &strat.odds_label, BLUE));
            }
            if !strat.nocraft_baseline.is_empty() {
                details = details.child(kv_inline("Baseline:", &strat.nocraft_baseline, TEXT_SOFT));
            }
            if !strat.decision_tree.is_empty() {
                let mut step_list = div().flex().flex_col().gap(px(4.5)).child(
                    div()
                        .text_size(px(10.5))
                        .font_weight(FontWeight::BOLD)
                        .text_color(rgb(GOLD))
                        .child("STEPS / DECISION TREE"),
                );
                for step in &strat.decision_tree {
                    step_list = step_list.child(
                        div()
                            .pl(px(8.0))
                            .text_size(px(11.5))
                            .text_color(rgb(TEXT))
                            .child(format!("• {step}")),
                    );
                }
                details = details.child(step_list);
            }
            if !strat.salvage_rules.is_empty() {
                let mut salv = div().flex().flex_col().gap(px(4.0)).child(
                    div()
                        .text_size(px(10.5))
                        .font_weight(FontWeight::BOLD)
                        .text_color(rgb(GREEN))
                        .child("SALVAGE RULES"),
                );
                for rule in &strat.salvage_rules {
                    salv = salv.child(
                        div()
                            .pl(px(8.0))
                            .text_size(px(11.5))
                            .text_color(rgb(TEXT_SOFT))
                            .child(format!("• {rule}")),
                    );
                }
                details = details.child(salv);
            }
            if !strat.pitfalls.is_empty() {
                details = details.child(
                    div()
                        .px(px(10.0))
                        .py(px(7.0))
                        .rounded(px(4.0))
                        .bg(rgba(0xf0b94a16))
                        .border_1()
                        .border_color(rgba(0xf0b94a50))
                        .text_size(px(11.5))
                        .text_color(rgb(AMBER))
                        .child(format!("Pitfalls: {}", strat.pitfalls)),
                );
            }

            card = card.child(details);
        }

        cards = cards.child(card);
    }

    div()
        .flex()
        .flex_col()
        .gap(px(12.0))
        .child(poe_card().py(px(10.0)).px(px(14.0)).child(filter_bar))
        .child(cards)
}

// ----------------------------------------------------------------------------- Local UI Helpers

fn kv_inline(label: &str, value: &str, value_col: u32) -> Div {
    div()
        .flex()
        .flex_wrap()
        .items_baseline()
        .gap(px(5.0))
        .child(
            div()
                .text_size(px(11.0))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(rgb(MUTED))
                .child(label.to_string()),
        )
        .child(
            div()
                .text_size(px(11.5))
                .text_color(rgb(value_col))
                .child(value.to_string()),
        )
}

fn legend_chip(label: &str, col: u32) -> Div {
    div()
        .flex()
        .items_center()
        .gap(px(4.0))
        .child(div().size(px(8.0)).rounded(px(2.0)).bg(rgb(col)))
        .child(div().text_color(rgb(MUTED)).child(label.to_string()))
}

fn poe_card() -> Div {
    div()
        .bg(linear_gradient(
            180.0,
            linear_color_stop(rgb(CARD_TOP), 0.0),
            linear_color_stop(rgb(CARD_BOT), 1.0),
        ))
        .border_1()
        .border_color(rgb(BORDER))
        .rounded(px(6.0))
        .p(px(16.0))
        .shadow(vec![BoxShadow {
            color: rgba(0x00000052).into(),
            offset: point(px(0.0), px(6.0)),
            blur_radius: px(20.0),
            spread_radius: px(0.0),
        }])
}

fn card_heading(title: &str) -> Div {
    div()
        .font_family("Georgia")
        .text_size(px(15.5))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(rgb(TEXT))
        .child(title.to_string())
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
        .px(px(10.0))
        .py(px(3.5))
        .rounded(px(3.0))
        .cursor_pointer()
        .border_1()
        .text_size(px(11.5))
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
        .px(px(11.0))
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
        .text_size(px(12.0))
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

fn status_pill(text: &str, fg: u32, bg_hex: u32, border_hex: u32) -> Div {
    div()
        .px(px(8.5))
        .py(px(2.5))
        .rounded_full()
        .bg(rgb(bg_hex))
        .border_1()
        .border_color(rgb(border_hex))
        .text_size(px(11.0))
        .text_color(rgb(fg))
        .child(text.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_playbook_supports_wrapped_and_array_schemas() {
        let wrapped = r#"{
            "updated_utc": "2026-12-18T06:00:00Z",
            "strategies": [
                {
                    "id": "boots_go",
                    "title": "2S ES Boots",
                    "verdict": "GO",
                    "slot": "Boots (INT)",
                    "ev_div": 17.44,
                    "roi_pct": "+297% ROI",
                    "cost_per_attempt": "5.88d",
                    "decision_tree": ["Step 1", "Step 2"]
                },
                {
                    "id": "wand_trap",
                    "name": "Mid Wand Trap",
                    "verdict": "TRAP",
                    "ev_div": -0.3,
                    "roi_pct": -30,
                    "base_cost": "5c",
                    "steps": ["Skip"],
                    "notes": "Oversupplied"
                }
            ]
        }"#;
        let (ts, strats) = parse_playbook_json(wrapped).expect("wrapped parse");
        assert_eq!(ts, "2026-12-18T06:00:00Z");
        assert_eq!(strats.len(), 2);
        assert_eq!(strats[0].title, "2S ES Boots");
        assert_eq!(strats[0].roi_pct, "+297% ROI");
        assert_eq!(strats[1].title, "Mid Wand Trap");
        assert_eq!(strats[1].roi_pct, "-30%");
        assert_eq!(strats[1].pitfalls, "Oversupplied");

        let bare = r#"[{"name":"Simple","verdict":"GO","ev_div":2.5}]"#;
        let (ts2, strats2) = parse_playbook_json(bare).expect("bare parse");
        assert!(ts2.is_empty());
        assert_eq!(strats2.len(), 1);
        assert_eq!(strats2[0].title, "Simple");
    }

    #[test]
    fn merchant_ui_mtime_cache_loads_and_toggles_done() {
        let tmp = std::env::temp_dir().join(format!("poe2-merch-ui-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        let lg_dir = league_state_dir(&tmp, "Test League");
        std::fs::create_dir_all(&lg_dir).unwrap();

        let sheet = serde_json::json!({
            "at_utc": "2026-12-18T00:00:00Z",
            "items": [{
                "id": "item-1",
                "name": "Ghoul Road",
                "base": "Sekhema Sandals",
                "tab": "Boots",
                "x": 0, "y": 0, "w": 2, "h": 2,
                "current_price": "12d",
                "new_price": "10d",
                "action": "CUT"
            }],
            "done_ids": []
        });
        std::fs::write(lg_dir.join("reprice_sheet.json"), sheet.to_string()).unwrap();

        let mut ui = MerchantUiState::default();
        ui.ensure_loaded(&tmp, "Test League", true);
        assert!(ui.reprice_sheet.is_some());
        assert!(ui.toggle_done_local("item-1"));
        assert!(
            ui.reprice_sheet
                .as_ref()
                .unwrap()
                .done_ids
                .contains(&"item-1".to_string())
        );
        assert!(!ui.toggle_done_local("item-1"));

        let _ = std::fs::remove_dir_all(&tmp);
    }
}
