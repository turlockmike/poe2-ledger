//! Native GPUI (`gpui 0.2.2`) **Merchant** tab for `PoE2 Crafting Bench`.
//!
//! Best-of-Both Hybrid layout:
//! - Unified 44px mode bar: `Reprice (N)` | `Craft Stash` (+ subtle `Playbook` pill only when
//!   strategies are loaded), relative check age + `F6/F7 HUD`, `[↻ Sync]`, and `[⋯]` overflow
//!   (`Full Rescan`, `Sync Live Tabs`, and Craft Stash `Min Gain Cutoff`).
//! - **Reprice**: Tab pills directly above the full 12×12 visual stash grid (pending tabs first),
//!   Action Inspector with `20d → 14d` banner & ONE primary `[Copy 14d & Next (Enter)]` CTA +
//!   `Undo (U)` + `Skip`, and an action-first queue leading with `N prices to change` and
//!   collapsing `M are fine ▸` by default.

#![cfg(windows)]

use crate::gpui_app::LedgerApp;
use crate::gpui_craft_stash::MinCraftCutoff;
use crate::gpui_primitives::{
    AMBER, BORDER, BORDER_HI, CARD_2, DIM, GOLD, GOLD_DARK, GOLD_HI, GREEN, MUTED, RECESS_BG,
    RED_BRIGHT, TEXT, TEXT_SOFT, card_heading, poe_btn, poe_card, poe_primary_btn, poe_seg,
    seg_btn, shortcut_hint_strip, status_pill,
};
use crate::theme_presets::fmt_relative_age;
use crate::web::WebCmd;
use chrono::{DateTime, Utc};
use gpui::{
    BoxShadow, ClipboardItem, Context, Div, FontWeight, Window, div, point, prelude::*, px, rgb,
    rgba,
};
use poe2_merchant::{
    AngeSalesCache, AngeSalesSnapshot, DEFAULT_PLAYBOOK_POLL_COOLDOWN, MerchantCache,
    PlaybookFilter, PlaybookStrategy, RepriceAction, RepriceItem, RepriceSheet, coord_compact,
    load_playbook_favorites, order_strategies_with_favorites, resolve_playbook_favorites_path,
    save_playbook_favorites, tile_rect_in_canvas,
};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::time::{Instant, SystemTime};

const GRID_CANVAS_PX: f32 = 576.0;

/// Format a crisp, zero-clipping 2-line layout for `1×1` Merchant grid tiles
/// (`Line 1`: inline arrow + new price, e.g. `▼26ex` / `▲4d` / `1c`;
/// `Line 2`: optional muted old price, e.g. `3c`, only on active price changes).
pub(crate) fn format_compact_1x1_tile_lines(
    item: &RepriceItem,
    is_done: bool,
) -> (String, Option<String>) {
    let act = item.parsed_action();
    let price = item.display_price(is_done);
    if is_done {
        let done_price = if item.is_price_change() && !item.new_price.is_empty() {
            item.new_price.as_str()
        } else {
            price
        };
        return (format!("✓{done_price}"), None);
    }
    match act {
        RepriceAction::Cut => (format!("▼{price}"), Some(item.current_price.clone())),
        RepriceAction::Raise => (format!("▲{price}"), Some(item.current_price.clone())),
        RepriceAction::Craft => (format!("★{price}"), None),
        RepriceAction::Hold => (price.to_string(), None),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum MerchantSubTab {
    #[default]
    RepriceMap,
    CraftStash,
    CraftPlaybook,
}

#[derive(Debug, Default)]
pub struct MerchantUiState {
    pub sub_tab: MerchantSubTab,
    pub selected_tab: Option<String>,
    pub selected_item_id: Option<String>,
    pub undo_stack: Vec<String>,
    pub show_hold_items: bool,
    pub overflow_open: bool,
    pub playbook_filter: PlaybookFilter,
    pub expanded_strategy_id: Option<String>,
    pub playbook_favorites: Vec<String>,
    playbook_favorites_loaded_league: Option<String>,
    playbook_favorites_cache_key: Option<(PathBuf, Option<SystemTime>)>,
    playbook_favorites_last_stat: Option<Instant>,
    pub craft_stash: crate::gpui_craft_stash::CraftStashUiState,
    last_seen_refresh_seq: u64,
    last_seen_ange_seq: u64,
    cache: MerchantCache,
    ange_cache: AngeSalesCache,
}

impl MerchantUiState {
    pub fn ensure_loaded(
        &mut self,
        state_dir: &Path,
        league: &str,
        refresh_seq: u64,
        force: bool,
    ) {
        let seq_changed = refresh_seq != self.last_seen_refresh_seq;
        if seq_changed {
            self.last_seen_refresh_seq = refresh_seq;
        }
        let status = self
            .cache
            .ensure_loaded(state_dir, league, force || seq_changed);
        if status.league_changed {
            self.selected_tab = None;
            self.selected_item_id = None;
            self.undo_stack.clear();
        } else if status.sheet_reloaded || status.done_reloaded {
            self.cache
                .reconcile_selection(&mut self.selected_tab, &mut self.selected_item_id);
        }

        let league_key = league.trim();
        let league_or_seq = force
            || seq_changed
            || status.league_changed
            || self.playbook_favorites_loaded_league.as_deref() != Some(league_key);
        let should_stat_favs = league_or_seq
            || self
                .playbook_favorites_last_stat
                .is_none_or(|t| t.elapsed() >= DEFAULT_PLAYBOOK_POLL_COOLDOWN);
        if should_stat_favs {
            self.playbook_favorites_last_stat = Some(Instant::now());
            let fav_path = resolve_playbook_favorites_path(state_dir, league);
            let fav_mtime = std::fs::metadata(&fav_path)
                .ok()
                .and_then(|m| m.modified().ok());
            let next_key = (fav_path, fav_mtime);
            if league_or_seq || self.playbook_favorites_cache_key.as_ref() != Some(&next_key) {
                self.playbook_favorites_cache_key = Some(next_key);
                self.playbook_favorites = load_playbook_favorites(state_dir, league);
                self.playbook_favorites_loaded_league = Some(league_key.to_string());
                if self.playbook_filter == PlaybookFilter::Favorites
                    && self.playbook_favorites.is_empty()
                {
                    self.playbook_filter = PlaybookFilter::All;
                }
            }
        }
    }

    /// Toggle strategy `id` in `playbook_favorites` and persist atomically to
    /// `playbook_favorites.json`. Returns `Ok(true)` if pinned, `Ok(false)` if unpinned.
    pub fn toggle_playbook_favorite(
        &mut self,
        state_dir: &Path,
        league: &str,
        id: &str,
    ) -> anyhow::Result<bool> {
        let needle = id.trim();
        let mut next = self.playbook_favorites.clone();
        let now_pinned = if let Some(pos) = next.iter().position(|x| x == needle) {
            next.remove(pos);
            false
        } else if !needle.is_empty() {
            next.push(needle.to_string());
            true
        } else {
            false
        };
        save_playbook_favorites(state_dir, league, &next)?;
        let fav_path = resolve_playbook_favorites_path(state_dir, league);
        let fav_mtime = std::fs::metadata(&fav_path)
            .ok()
            .and_then(|m| m.modified().ok());
        self.playbook_favorites_cache_key = Some((fav_path, fav_mtime));
        self.playbook_favorites_last_stat = Some(Instant::now());
        self.playbook_favorites = next;
        self.playbook_favorites_loaded_league = Some(league.trim().to_string());
        if !now_pinned
            && self.playbook_filter == PlaybookFilter::Favorites
            && self.playbook_favorites.is_empty()
        {
            self.playbook_filter = PlaybookFilter::All;
        }
        Ok(now_pinned)
    }

    pub fn ensure_ange_loaded(
        &mut self,
        state_dir: &Path,
        league: &str,
        ange_seq: u64,
        force: bool,
    ) {
        let seq_changed = ange_seq != self.last_seen_ange_seq;
        if seq_changed {
            self.last_seen_ange_seq = ange_seq;
        }
        self.ange_cache
            .ensure_loaded(state_dir, league, force || seq_changed);
    }

    pub fn ange_snapshot(&self) -> Option<&AngeSalesSnapshot> {
        self.ange_cache.snapshot()
    }

    pub fn sheet(&self) -> Option<&RepriceSheet> {
        self.cache.sheet()
    }

    pub fn sheet_arc(&self) -> Option<std::sync::Arc<RepriceSheet>> {
        self.cache.sheet_arc()
    }

    pub fn strategies(&self) -> &[PlaybookStrategy] {
        self.cache.strategies()
    }

    /// Mark `id` as done (returns `true` if newly marked done, `false` if already done).
    pub fn mark_done_local(&mut self, id: &str) -> bool {
        let already_done = self
            .cache
            .sheet()
            .is_some_and(|s| s.done_ids.iter().any(|d| d == id));
        if already_done {
            false
        } else {
            self.cache.toggle_done_local(id)
        }
    }

    /// Unmark `id` from done (returns `true` if it was done and is now unmarked).
    pub fn unmark_done_local(&mut self, id: &str) -> bool {
        let already_done = self
            .cache
            .sheet()
            .is_some_and(|s| s.done_ids.iter().any(|d| d == id));
        if already_done {
            !self.cache.toggle_done_local(id)
        } else {
            false
        }
    }
}

/// Order Merchant tabs so tabs with pending price changes (`CUT` + `RAISE`) always come first
/// (sorted descending by pending count), followed by remaining tabs in their sheet order.
pub fn ordered_reprice_tabs_pending_first(sheet: &RepriceSheet) -> Vec<String> {
    let base = sheet.ordered_tabs();
    let mut with_key: Vec<(usize, usize, String)> = base
        .into_iter()
        .enumerate()
        .map(|(orig_idx, name)| {
            let s = sheet.tab_summary(&name);
            let pending = s.pending_cut + s.pending_raise;
            (pending, orig_idx, name)
        })
        .collect();
    with_key.sort_by(|a, b| {
        (b.0 > 0)
            .cmp(&(a.0 > 0))
            .then_with(|| b.0.cmp(&a.0))
            .then_with(|| a.1.cmp(&b.1))
    });
    with_key.into_iter().map(|(_, _, name)| name).collect()
}

/// Ordered undone price-change items for a tab (top-to-bottom, left-to-right).
pub fn pending_items_in_tab<'a>(
    sheet: &'a RepriceSheet,
    tab: &str,
    done_set: &HashSet<String>,
) -> Vec<&'a RepriceItem> {
    let mut list: Vec<&RepriceItem> = sheet
        .items_for_tab(tab)
        .into_iter()
        .filter(|it| it.is_price_change() && !done_set.contains(&it.id))
        .collect();
    list.sort_by(|a, b| a.y.cmp(&b.y).then_with(|| a.x.cmp(&b.x)));
    list
}

/// Pick the next undone price-change `(tab, item_id)` after `after_id` (staying in `current_tab`
/// first, then moving to the next pending tab if the current tab is complete).
pub fn next_pending_reprice_item(
    sheet: &RepriceSheet,
    current_tab: &str,
    after_id: Option<&str>,
    done_set: &HashSet<String>,
) -> Option<(String, String)> {
    let cur_pending = pending_items_in_tab(sheet, current_tab, done_set);
    if !cur_pending.is_empty() {
        if let Some(aid) = after_id
            && let Some(pos) = cur_pending.iter().position(|it| it.id == aid)
            && let Some(next) = cur_pending.get(pos + 1)
        {
            return Some((current_tab.to_string(), next.id.clone()));
        }
        return Some((current_tab.to_string(), cur_pending[0].id.clone()));
    }
    for tab in ordered_reprice_tabs_pending_first(sheet) {
        if tab == current_tab {
            continue;
        }
        let next_tab_pending = pending_items_in_tab(sheet, &tab, done_set);
        if let Some(first) = next_tab_pending.first() {
            return Some((tab, first.id.clone()));
        }
    }
    None
}

/// Pure testable state transition for **Copy & Next**: marks the selected item done, records it
/// on `undo_stack`, advances `(selected_tab, selected_item_id)` to the next undone price change,
/// and returns `(copied_price, marked_item_id)`.
#[cfg(test)]
pub fn apply_reprice_copy_and_next(
    sheet: &mut RepriceSheet,
    selected_tab: &mut Option<String>,
    selected_item_id: &mut Option<String>,
    undo_stack: &mut Vec<String>,
) -> Option<(String, String, bool)> {
    let tabs = ordered_reprice_tabs_pending_first(sheet);
    if tabs.is_empty() {
        return None;
    }
    let active_tab = match selected_tab.as_ref() {
        Some(t) if tabs.iter().any(|x| x == t) => t.clone(),
        _ => tabs[0].clone(),
    };
    let item = sheet
        .select_default_item(&active_tab, selected_item_id.as_deref())?
        .clone();
    let price = item.new_price.clone();
    let id = item.id.clone();

    let newly_marked = if !sheet.done_ids.iter().any(|d| d == &id) {
        sheet.done_ids.push(id.clone());
        undo_stack.push(id.clone());
        true
    } else {
        false
    };

    let done_set: HashSet<String> = sheet.done_ids.iter().cloned().collect();
    if let Some((next_tab, next_id)) =
        next_pending_reprice_item(sheet, &active_tab, Some(&id), &done_set)
    {
        *selected_tab = Some(next_tab);
        *selected_item_id = Some(next_id);
    } else {
        *selected_tab = Some(active_tab);
        *selected_item_id = Some(id.clone());
    }
    Some((price, id, newly_marked))
}

fn fmt_utc_age(ts_utc: &str) -> Option<String> {
    let dt = DateTime::parse_from_rfc3339(ts_utc.trim())
        .ok()?
        .with_timezone(&Utc);
    Some(fmt_relative_age(Some(dt)))
}

impl LedgerApp {
    /// Execute `[Copy <price> & Next]` (also bound to `Enter` in Merchant Reprice).
    pub(crate) fn merchant_copy_and_next(&mut self, cx: &mut Context<Self>) {
        let Some(sheet_arc) = self.merchant_ui.sheet_arc() else {
            return;
        };
        let tabs = ordered_reprice_tabs_pending_first(&sheet_arc);
        if tabs.is_empty() {
            return;
        }
        let active_tab = match self.merchant_ui.selected_tab.as_ref() {
            Some(t) if tabs.iter().any(|x| x == t) => t.clone(),
            _ => tabs[0].clone(),
        };
        let Some(item) = sheet_arc
            .select_default_item(&active_tab, self.merchant_ui.selected_item_id.as_deref())
        else {
            return;
        };

        let price = item.new_price.clone();
        let id = item.id.clone();
        cx.write_to_clipboard(ClipboardItem::new_string(price.clone()));

        if self.merchant_ui.mark_done_local(&id) {
            self.merchant_ui.undo_stack.push(id.clone());
            let _ = self.cmd_tx.send(WebCmd::MarkRepriceDone { id: id.clone() });
        }

        if let Some(updated_sheet) = self.merchant_ui.sheet() {
            let done_set: HashSet<String> = updated_sheet.done_ids.iter().cloned().collect();
            if let Some((next_tab, next_id)) =
                next_pending_reprice_item(updated_sheet, &active_tab, Some(&id), &done_set)
            {
                self.merchant_ui.selected_tab = Some(next_tab);
                self.merchant_ui.selected_item_id = Some(next_id);
            }
        }
        self.show_toast(format!("Copied \"{price}\" & marked done"), GREEN);
        cx.notify();
    }

    /// Skip the currently selected pending item without marking it done.
    pub(crate) fn merchant_skip_current(&mut self, cx: &mut Context<Self>) {
        let Some(sheet) = self.merchant_ui.sheet() else {
            return;
        };
        let tabs = ordered_reprice_tabs_pending_first(sheet);
        if tabs.is_empty() {
            return;
        }
        let active_tab = match self.merchant_ui.selected_tab.as_ref() {
            Some(t) if tabs.iter().any(|x| x == t) => t.clone(),
            _ => tabs[0].clone(),
        };
        let done_set: HashSet<String> = sheet.done_ids.iter().cloned().collect();
        let cur_id = self.merchant_ui.selected_item_id.as_deref();
        if let Some((next_tab, next_id)) =
            next_pending_reprice_item(sheet, &active_tab, cur_id, &done_set)
        {
            self.merchant_ui.selected_tab = Some(next_tab);
            self.merchant_ui.selected_item_id = Some(next_id);
            cx.notify();
        }
    }

    /// Undo the last marked-done item (also bound to `U` in Merchant Reprice).
    pub(crate) fn merchant_undo_last(&mut self, cx: &mut Context<Self>) {
        let Some(last_id) = self.merchant_ui.undo_stack.pop() else {
            self.show_toast("Nothing to undo", MUTED);
            cx.notify();
            return;
        };
        if self.merchant_ui.unmark_done_local(&last_id) {
            let _ = self.cmd_tx.send(WebCmd::MarkRepriceDone {
                id: last_id.clone(),
            });
        }
        if let Some(sheet) = self.merchant_ui.sheet()
            && let Some(item) = sheet.items.iter().find(|it| it.id == last_id)
        {
            self.merchant_ui.selected_tab = Some(item.tab.clone());
            self.merchant_ui.selected_item_id = Some(last_id);
        }
        self.show_toast("Undid last reprice", AMBER);
        cx.notify();
    }

    /// Copy the currently selected Merchant item's recommended list price (bound to `C`).
    pub(crate) fn merchant_copy_selected_price(&mut self, cx: &mut Context<Self>) {
        match self.merchant_ui.sub_tab {
            MerchantSubTab::RepriceMap => {
                let Some(sheet_arc) = self.merchant_ui.sheet_arc() else {
                    return;
                };
                let tabs = ordered_reprice_tabs_pending_first(&sheet_arc);
                let Some(active_tab) = self
                    .merchant_ui
                    .selected_tab
                    .as_ref()
                    .filter(|t| tabs.iter().any(|x| x == *t))
                    .cloned()
                    .or_else(|| tabs.first().cloned())
                else {
                    return;
                };
                let Some(item) = sheet_arc.select_default_item(
                    &active_tab,
                    self.merchant_ui.selected_item_id.as_deref(),
                ) else {
                    return;
                };
                let price = if item.new_price.is_empty() {
                    item.current_price.clone()
                } else {
                    item.new_price.clone()
                };
                cx.write_to_clipboard(ClipboardItem::new_string(price.clone()));
                self.show_toast(format!("Copied \"{price}\" to clipboard"), GREEN);
                cx.notify();
            }
            MerchantSubTab::CraftStash => {
                let Some(sheet_arc) = self.merchant_ui.craft_stash.sheet_arc() else {
                    return;
                };
                let tabs = sheet_arc.ordered_tabs();
                let Some(active_tab) = self
                    .merchant_ui
                    .craft_stash
                    .selected_tab
                    .as_ref()
                    .filter(|t| tabs.iter().any(|x| x == *t))
                    .cloned()
                    .or_else(|| tabs.first().cloned())
                else {
                    return;
                };
                let Some(item) = sheet_arc.select_default_item(
                    &active_tab,
                    self.merchant_ui.craft_stash.selected_item_id.as_deref(),
                ) else {
                    return;
                };
                let cpd = sheet_arc.effective_cpd();
                let price = poe2_merchant::format_listable_price(item.as_is_d, cpd);
                cx.write_to_clipboard(ClipboardItem::new_string(price.clone()));
                self.show_toast(format!("Copied \"{price}\" to clipboard"), GREEN);
                cx.notify();
            }
            MerchantSubTab::CraftPlaybook => {}
        }
    }

    /// Open Trade2 comps URL for the current Merchant context (bound to `T`).
    pub(crate) fn merchant_open_trade_comps(&mut self, cx: &mut Context<Self>) {
        match self.merchant_ui.sub_tab {
            MerchantSubTab::CraftPlaybook => {
                let filter = self.merchant_ui.playbook_filter;
                let expanded = self.merchant_ui.expanded_strategy_id.as_deref();
                let ordered = order_strategies_with_favorites(
                    self.merchant_ui.strategies(),
                    &self.merchant_ui.playbook_favorites,
                );
                let visible: Vec<(usize, &PlaybookStrategy)> = ordered
                    .into_iter()
                    .filter(|(_, s, pin_rank)| {
                        s.matches_filter_with_favorites(filter, pin_rank.is_some())
                    })
                    .map(|(orig_idx, s, _)| (orig_idx, s))
                    .collect();
                let url = visible
                    .iter()
                    .find(|(orig_idx, s)| {
                        expanded.is_some_and(|e| s.effective_id(*orig_idx) == e)
                    })
                    .or_else(|| visible.first())
                    .and_then(|(_, s)| {
                        let exit = s.exit_url.trim();
                        let buy = s.buy_url.trim();
                        let buy_alt = s.buy_url_alt.trim();
                        if !exit.is_empty() {
                            Some(exit.to_string())
                        } else if !buy.is_empty() {
                            Some(buy.to_string())
                        } else if !buy_alt.is_empty() {
                            Some(buy_alt.to_string())
                        } else {
                            None
                        }
                    });
                if let Some(u) = url {
                    let _ = crate::build_worker::open_url_in_browser(&u);
                    self.show_toast("Opened Trade2 comps in browser", GREEN);
                    cx.notify();
                } else {
                    self.show_toast("No Trade2 link on selected strategy", MUTED);
                    cx.notify();
                }
            }
            MerchantSubTab::RepriceMap | MerchantSubTab::CraftStash => {
                let league = if self.snap.league.trim().is_empty() {
                    "Standard"
                } else {
                    self.snap.league.trim()
                };
                let enc = league.replace(' ', "%20");
                let url = format!("https://www.pathofexile.com/trade2/search/poe2/{enc}");
                let _ = crate::build_worker::open_url_in_browser(&url);
                self.show_toast("Opened PoE2 Trade2 in browser", GOLD);
                cx.notify();
            }
        }
    }
}

pub(crate) fn render_merchant_tab(
    app: &mut LedgerApp,
    window: &Window,
    cx: &mut Context<LedgerApp>,
) -> Div {
    let state_dir = app.state_dir.clone();
    let league = app.snap.league.clone();
    let scan_seq = app.snap.craft_stash_seq;
    let merch_seq = app.snap.merchant_seq;
    app.merchant_ui
        .ensure_loaded(&state_dir, &league, merch_seq, false);
    app.merchant_ui
        .craft_stash
        .ensure_loaded(&state_dir, &league, scan_seq, false);
    app.merchant_ui
        .craft_stash
        .sync_cutoff_from_settings(app.snap.settings.min_craft_net_div);

    let sub_tab = app.merchant_ui.sub_tab;
    let reprice_count = app
        .merchant_ui
        .sheet()
        .map(RepriceSheet::pending_price_changes)
        .unwrap_or(0);
    let playbook_count = app.merchant_ui.strategies().len();
    let overflow_open = app.merchant_ui.overflow_open;

    let is_any_trade2_busy = app.snap.merchant_refreshing
        || app.snap.craft_stash_scanning;
    let is_busy = match sub_tab {
        MerchantSubTab::CraftStash => app.snap.craft_stash_scanning,
        _ => app.snap.merchant_refreshing,
    };
    let cooldown_secs = app.snap.trade2_cooldown_secs;

    // Concise relative check time + HUD hint
    let checked_str = match sub_tab {
        MerchantSubTab::CraftStash => app
            .merchant_ui
            .craft_stash
            .sheet()
            .and_then(|s| fmt_utc_age(&s.at_utc))
            .map(|a| format!("Checked {a} · F7 HUD"))
            .unwrap_or_else(|| "F7 HUD".to_string()),
        _ => app
            .merchant_ui
            .sheet()
            .and_then(|s| fmt_utc_age(&s.at_utc))
            .map(|a| format!("Checked {a} · F6 HUD"))
            .unwrap_or_else(|| "F6 HUD".to_string()),
    };

    let active_status = match sub_tab {
        MerchantSubTab::CraftStash => app.snap.craft_stash_status.clone(),
        _ => app.snap.merchant_status.clone(),
    };
    let status_is_cooldown = cooldown_secs > poe2_merchant::LONG_COOLDOWN_THRESHOLD_SECS
        || active_status
            .as_deref()
            .is_some_and(|st| st.to_ascii_lowercase().contains("cooling down"));
    let cooldown_notice = if cooldown_secs > 0 {
        format!(
            "Trade2 cooling down ({}) — showing cached sheet",
            poe2_merchant::format_cooldown_duration(cooldown_secs)
        )
    } else {
        active_status
            .clone()
            .unwrap_or_else(|| "Trade2 cooling down — showing cached sheet".to_string())
    };
    let status_is_waiting = !status_is_cooldown
        && active_status
            .as_deref()
            .is_some_and(|st| st.to_ascii_lowercase().contains("waiting"));
    let status_is_err = !status_is_cooldown
        && !status_is_waiting
        && active_status.as_deref().is_some_and(|st| {
            let low = st.to_ascii_lowercase();
            low.contains("failed") || low.contains("error") || low.contains("not configured")
        });

    let mut mode_seg = poe_seg()
        .child(
            seg_btn(
                "merch-sub-reprice",
                &if reprice_count > 0 {
                    format!("Reprice ({reprice_count})")
                } else {
                    "Reprice".to_string()
                },
                sub_tab == MerchantSubTab::RepriceMap,
            )
            .on_click(cx.listener(|this, _, _, cx| {
                this.merchant_ui.sub_tab = MerchantSubTab::RepriceMap;
                this.merchant_ui.overflow_open = false;
                cx.notify();
            })),
        )
        .child(
            seg_btn(
                "merch-sub-craft-stash",
                "Craft Stash",
                sub_tab == MerchantSubTab::CraftStash,
            )
            .on_click(cx.listener(|this, _, _, cx| {
                this.merchant_ui.sub_tab = MerchantSubTab::CraftStash;
                this.merchant_ui.overflow_open = false;
                cx.notify();
            })),
        );

    if playbook_count > 0 {
        mode_seg = mode_seg.child(
            seg_btn(
                "merch-sub-playbook",
                &format!("Playbook ({playbook_count})"),
                sub_tab == MerchantSubTab::CraftPlaybook,
            )
            .on_click(cx.listener(|this, _, _, cx| {
                this.merchant_ui.sub_tab = MerchantSubTab::CraftPlaybook;
                this.merchant_ui.overflow_open = false;
                cx.notify();
            })),
        );
    }

    // Overflow `⋯` dropdown
    let min_cutoff = app.merchant_ui.craft_stash.min_craft_cutoff;
    let mut overflow_wrap = div().relative().child(
        poe_btn("merch-overflow-btn")
            .px(px(9.0))
            .py(px(4.5))
            .child("⋯")
            .on_click(cx.listener(|this, _, _, cx| {
                this.merchant_ui.overflow_open = !this.merchant_ui.overflow_open;
                cx.notify();
            })),
    );
    if overflow_open {
        let mut menu = div()
            .id("merchant-overflow-menu")
            .absolute()
            .top(px(34.0))
            .right(px(0.0))
            .w(px(236.0))
            .occlude()
            .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| {
                cx.stop_propagation();
            })
            .p(px(8.0))
            .rounded(px(6.0))
            .bg(rgb(0x16130f))
            .border_1()
            .border_color(rgb(BORDER_HI))
            .shadow(vec![BoxShadow {
                color: rgba(0x000000cc).into(),
                offset: point(px(0.0), px(8.0)),
                blur_radius: px(24.0),
                spread_radius: px(0.0),
            }])
            .flex()
            .flex_col()
            .gap(px(5.0))
            .child(
                div()
                    .id("merch-ov-full-rescan")
                    .px(px(10.0))
                    .py(px(6.0))
                    .rounded(px(4.0))
                    .cursor_pointer()
                    .text_size(px(12.5))
                    .text_color(rgb(TEXT))
                    .hover(|s| s.bg(rgb(CARD_2)).text_color(rgb(GOLD_HI)))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.merchant_ui.overflow_open = false;
                        let cd = this.snap.trade2_cooldown_secs;
                        if cd > poe2_merchant::LONG_COOLDOWN_THRESHOLD_SECS {
                            this.show_toast(
                                format!(
                                    "Trade2 cooling down ({}) — showing cached sheet",
                                    poe2_merchant::format_cooldown_duration(cd)
                                ),
                                AMBER,
                            );
                        } else if this.snap.merchant_refreshing
                            || this.snap.craft_stash_scanning
                        {
                            this.show_toast("Another Trade2 sync is already in progress", AMBER);
                        } else if this.merchant_ui.sub_tab == MerchantSubTab::CraftStash {
                            let _ = this.cmd_tx.send(WebCmd::ScanCraftStash { force: true });
                            this.show_toast("Running full Craft Stash rescan…", AMBER);
                        } else {
                            let _ = this
                                .cmd_tx
                                .send(WebCmd::RefreshMerchantSheet { force: true });
                            this.show_toast("Running full Merchant rescan…", AMBER);
                        }
                        cx.notify();
                    }))
                    .child("Full Rescan (bypass cache)"),
            )
            .child(
                div()
                    .id("merch-ov-live-tabs")
                    .px(px(10.0))
                    .py(px(6.0))
                    .rounded(px(4.0))
                    .cursor_pointer()
                    .text_size(px(12.5))
                    .text_color(rgb(TEXT))
                    .hover(|s| s.bg(rgb(CARD_2)).text_color(rgb(GOLD_HI)))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.merchant_ui.overflow_open = false;
                        let cd = this.snap.trade2_cooldown_secs;
                        if cd > poe2_merchant::LONG_COOLDOWN_THRESHOLD_SECS {
                            this.show_toast(
                                format!(
                                    "Trade2 cooling down ({}) — showing cached sheet",
                                    poe2_merchant::format_cooldown_duration(cd)
                                ),
                                AMBER,
                            );
                        } else if this.snap.merchant_refreshing
                            || this.snap.craft_stash_scanning
                        {
                            this.show_toast("Another Trade2 sync is already in progress", AMBER);
                        } else {
                            let _ = this.cmd_tx.send(WebCmd::RefreshLiveMerchantTabs);
                            this.show_toast("Syncing live Merchant tabs…", GOLD);
                        }
                        cx.notify();
                    }))
                    .child("Sync Live Tabs"),
            );

        if sub_tab == MerchantSubTab::CraftStash {
            menu = menu
                .child(div().h(px(1.0)).w_full().my(px(2.0)).bg(rgb(BORDER)))
                .child(
                    div()
                        .px(px(6.0))
                        .text_size(px(11.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgb(MUTED))
                        .child("Min Gain Cutoff (UI + F7 HUD)"),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(4.0))
                        .px(px(4.0))
                        .children(MinCraftCutoff::ALL.iter().copied().enumerate().map(|(i, opt)| {
                            let active = min_cutoff == opt;
                            div()
                                .id(("merch-ov-cutoff", i))
                                .flex_1()
                                .py(px(4.0))
                                .rounded(px(4.0))
                                .cursor_pointer()
                                .border_1()
                                .bg(rgb(if active { GOLD_DARK } else { RECESS_BG }))
                                .border_color(rgb(if active { GOLD } else { BORDER }))
                                .flex()
                                .justify_center()
                                .font_family("Consolas")
                                .text_size(px(11.5))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(rgb(if active { GOLD_HI } else { TEXT_SOFT }))
                                .hover(|s| s.border_color(rgb(GOLD)))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.merchant_ui.craft_stash.min_craft_cutoff = opt;
                                    this.merchant_ui.overflow_open = false;
                                    let mut p = this.current_settings_payload();
                                    let cutoff_d = opt.to_setting_div();
                                    p.min_craft_net_div = Some(cutoff_d);
                                    p.craft_stash_min_gain_div = Some(cutoff_d);
                                    this.push_settings(
                                        p,
                                        Some(&format!("Min craft profit set to {}", opt.short_label())),
                                        cx,
                                    );
                                }))
                                .child(opt.short_label())
                        })),
                );
        }

        overflow_wrap = overflow_wrap.child(menu);
    }

    // ONE clean 44px top bar
    let sync_btn_label = if is_busy {
        "↻ Syncing…".to_string()
    } else if cooldown_secs > poe2_merchant::LONG_COOLDOWN_THRESHOLD_SECS {
        format!("⏳ {}", poe2_merchant::format_cooldown_duration(cooldown_secs))
    } else if is_any_trade2_busy {
        "↻ Busy…".to_string()
    } else {
        "↻ Sync".to_string()
    };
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
        .child(mode_seg)
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(8.0))
                .when(status_is_cooldown, |d| {
                    d.child(status_pill(
                        &cooldown_notice,
                        None,
                        AMBER,
                        0x231d12,
                        0x5e4a23,
                    ))
                })
                .when(status_is_waiting, |d| {
                    d.child(status_pill(
                        active_status
                            .as_deref()
                            .unwrap_or("Waiting — Trade2 sync in progress"),
                        None,
                        AMBER,
                        0x231d12,
                        0x5e4a23,
                    ))
                })
                .when(status_is_err, |d| {
                    d.child(status_pill(
                        active_status.as_deref().unwrap_or("Sync error"),
                        None,
                        RED_BRIGHT,
                        0x261414,
                        0x6e2a28,
                    ))
                })
                .when(!status_is_cooldown && !status_is_waiting && !status_is_err, |d| {
                    d.child(
                        div()
                            .text_size(px(12.0))
                            .text_color(rgb(if is_busy { AMBER } else { MUTED }))
                            .child(if is_busy {
                                "Syncing…".to_string()
                            } else {
                                checked_str
                            }),
                    )
                })
                .child(
                    poe_primary_btn("merch-sync-btn", &sync_btn_label)
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.merchant_ui.overflow_open = false;
                            let cd = this.snap.trade2_cooldown_secs;
                            if cd > poe2_merchant::LONG_COOLDOWN_THRESHOLD_SECS {
                                this.show_toast(
                                    format!(
                                        "Trade2 cooling down ({}) — showing cached sheet",
                                        poe2_merchant::format_cooldown_duration(cd)
                                    ),
                                    AMBER,
                                );
                            } else if this.snap.merchant_refreshing
                                || this.snap.craft_stash_scanning
                            {
                                this.show_toast(
                                    "Another Trade2 sync is already in progress",
                                    AMBER,
                                );
                            } else if this.merchant_ui.sub_tab == MerchantSubTab::CraftStash {
                                let _ = this.cmd_tx.send(WebCmd::ScanCraftStash { force: false });
                                this.show_toast("Syncing Craft Stash tabs…", GOLD);
                            } else {
                                let _ = this
                                    .cmd_tx
                                    .send(WebCmd::RefreshMerchantSheet { force: false });
                                this.show_toast("Syncing Merchant tabs…", GOLD);
                            }
                            cx.notify();
                        })),
                )
                .child(overflow_wrap),
        );

    let body = match sub_tab {
        MerchantSubTab::RepriceMap => render_reprice_view(app, cx),
        MerchantSubTab::CraftStash => {
            crate::gpui_craft_stash::render_craft_stash_view(app, window, cx)
        }
        MerchantSubTab::CraftPlaybook => crate::gpui_playbook::render_playbook_view(app, cx),
    };

    div()
        .w_full()
        .flex()
        .flex_col()
        .gap(px(12.0))
        .child(top_bar)
        .child(body)
}

fn render_reprice_view(app: &mut LedgerApp, cx: &mut Context<LedgerApp>) -> Div {
    let Some(sheet) = app.merchant_ui.sheet_arc() else {
        return poe_card()
            .py(px(42.0))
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
                    .child("Nothing scanned yet."),
            )
            .child(
                div()
                    .max_w(px(460.0))
                    .text_size(px(13.0))
                    .text_color(rgb(MUTED))
                    .child("Scan your Merchant tabs to see which listings should be lowered or raised."),
            )
            .child(
                poe_primary_btn("merch-empty-scan", "Scan my tabs").on_click(cx.listener(
                    |this, _, _, cx| {
                        if !this.snap.merchant_refreshing {
                            let _ = this
                                .cmd_tx
                                .send(WebCmd::RefreshMerchantSheet { force: false });
                            this.show_toast("Scanning Merchant tabs…", GOLD);
                            cx.notify();
                        }
                    },
                )),
            );
    };

    let tabs = ordered_reprice_tabs_pending_first(&sheet);
    if tabs.is_empty() {
        return poe_card()
            .py(px(36.0))
            .px(px(24.0))
            .flex()
            .flex_col()
            .items_center()
            .gap(px(10.0))
            .child(
                div()
                    .text_size(px(14.0))
                    .text_color(rgb(MUTED))
                    .child("Nothing scanned yet."),
            )
            .child(
                poe_primary_btn("merch-empty-scan2", "Scan my tabs").on_click(cx.listener(
                    |this, _, _, cx| {
                        if !this.snap.merchant_refreshing {
                            let _ = this
                                .cmd_tx
                                .send(WebCmd::RefreshMerchantSheet { force: false });
                            this.show_toast("Scanning Merchant tabs…", GOLD);
                            cx.notify();
                        }
                    },
                )),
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
    let grid_dim = sheet.grid_dim_for_tab(&active_tab);
    let tab_items: Vec<&RepriceItem> = sheet.items_for_tab(&active_tab);

    let selected_item: Option<&RepriceItem> =
        sheet.select_default_item(&active_tab, app.merchant_ui.selected_item_id.as_deref());
    let selected_id: Option<&str> = selected_item.map(|it| it.id.as_str());
    let can_undo = !app.merchant_ui.undo_stack.is_empty();
    let show_hold = app.merchant_ui.show_hold_items;

    // Tab pills directly above the visual 12×12 stash grid (pending tabs first: `Boots · 4`)
    let mut tab_pills = div().flex().flex_wrap().items_center().gap(px(6.0));
    for (ti, tab_name) in tabs.iter().enumerate() {
        let summary = sheet.tab_summary(tab_name);
        let pending = summary.pending_cut + summary.pending_raise;
        let is_active = tab_name == &active_tab;
        let tab_clone = tab_name.clone();

        let mut pill = div()
            .id(("merch-tab-pill", ti))
            .px(px(10.0))
            .py(px(5.0))
            .rounded(px(4.0))
            .cursor_pointer()
            .border_1()
            .flex()
            .items_center()
            .gap(px(6.0))
            .bg(rgb(if is_active { GOLD_DARK } else { 0x14110d }))
            .border_color(rgb(if is_active { GOLD } else { BORDER }))
            .hover(|s| s.border_color(rgb(GOLD)))
            .on_click(cx.listener(move |this, _, _, cx| {
                this.merchant_ui.selected_tab = Some(tab_clone.clone());
                this.merchant_ui.selected_item_id = None;
                cx.notify();
            }))
            .child(
                div()
                    .text_size(px(12.5))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(rgb(if is_active { GOLD_HI } else { TEXT_SOFT }))
                    .child(tab_name.clone()),
            );

        if pending > 0 {
            let badge_col = if summary.pending_cut > 0 {
                RED_BRIGHT
            } else {
                GREEN
            };
            pill = pill.child(
                div()
                    .px(px(6.0))
                    .py(px(1.0))
                    .rounded_full()
                    .bg(rgba((badge_col << 8) | 0x26))
                    .border_1()
                    .border_color(rgba((badge_col << 8) | 0x77))
                    .font_family("Consolas")
                    .text_size(px(11.0))
                    .font_weight(FontWeight::BOLD)
                    .text_color(rgb(badge_col))
                    .child(pending.to_string()),
            );
        } else {
            pill = pill.child(
                div()
                    .font_family("Consolas")
                    .text_size(px(11.0))
                    .text_color(rgb(DIM))
                    .child("✓"),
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

    for (idx, it) in tab_items.iter().enumerate() {
        let act = it.parsed_action();
        let is_done = done_set.contains(&it.id);
        let is_sel = selected_id == Some(it.id.as_str());

        let (tile_x, tile_y, tile_w, tile_h) =
            tile_rect_in_canvas(it, GRID_CANVAS_PX, grid_dim, 1.5, 16.0);

        let (bg_col, bdr_col, txt_col, badge_txt) = if is_done {
            (rgba(0x1f2b1f77), rgb(0x38573b), DIM, Some("✓"))
        } else {
            match act {
                RepriceAction::Cut => (rgba(0xe8484836), rgb(RED_BRIGHT), RED_BRIGHT, Some("▼")),
                RepriceAction::Raise => (rgba(0x4df27328), rgb(GREEN), GREEN, Some("▲")),
                RepriceAction::Craft => (rgba(0xf0b94a28), rgb(AMBER), AMBER, Some("CRAFT")),
                RepriceAction::Hold => (rgba(0x1e1a15aa), rgb(0x3a3125), MUTED, None),
            }
        };

        let price_str = it.display_price(is_done).to_string();
        let is_one_by_one = it.w <= 1 && it.h <= 1;
        let show_sub = !is_one_by_one && !is_done && act.is_price_change() && tile_h >= 46.0;
        let show_name = !is_one_by_one && tile_w >= 72.0 && tile_h >= 66.0;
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
            .px(px(if is_one_by_one { 1.5 } else { 4.0 }))
            .py(px(if is_one_by_one { 1.0 } else { 2.5 }))
            .overflow_hidden()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(px(if is_one_by_one { 1.0 } else { 2.0 }))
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

        if is_one_by_one {
            // Strict zero-clipping 2-line layout inside 48x48 (1x1) grid cells:
            // Line 1: inline arrow + new price (e.g. `▼26ex`, `▲4d`, `1c`)
            // Line 2 (price changes only): muted old price (e.g. `3c`)
            let (line1, line2) = format_compact_1x1_tile_lines(it, is_done);
            let l1_color = if is_done {
                DIM
            } else if act == RepriceAction::Hold {
                TEXT_SOFT
            } else if act.is_price_change() {
                TEXT
            } else {
                txt_col
            };
            tile = tile.child(
                div()
                    .w_full()
                    .flex()
                    .justify_center()
                    .overflow_hidden()
                    .font_family("Consolas")
                    .text_size(px(if grid_dim > 12 { 8.5 } else { 11.0 }))
                    .line_height(px(if grid_dim > 12 { 10.0 } else { 13.0 }))
                    .font_weight(FontWeight::BOLD)
                    .text_color(rgb(l1_color))
                    .truncate()
                    .child(line1),
            );
            if let Some(old_p) = line2
                && grid_dim <= 12
            {
                tile = tile.child(
                    div()
                        .w_full()
                        .flex()
                        .justify_center()
                        .overflow_hidden()
                        .font_family("Consolas")
                        .text_size(px(9.5))
                        .line_height(px(11.0))
                        .text_color(rgb(MUTED))
                        .truncate()
                        .child(old_p),
                );
            }
        } else {
            if let Some(b) = badge_txt
                && tile_h >= 34.0
            {
                tile = tile.child(
                    div()
                        .text_size(px(if grid_dim > 12 { 9.0 } else { 10.0 }))
                        .line_height(px(if grid_dim > 12 { 10.5 } else { 12.0 }))
                        .font_weight(FontWeight::BOLD)
                        .text_color(rgb(txt_col))
                        .child(b),
                );
            }

            tile = tile.child(
                div()
                    .font_family("Consolas")
                    .text_size(px(if grid_dim > 12 { 10.0 } else { 13.0 }))
                    .line_height(px(if grid_dim > 12 { 12.0 } else { 15.5 }))
                    .font_weight(FontWeight::BOLD)
                    .text_color(rgb(if is_done {
                        DIM
                    } else if act == RepriceAction::Hold {
                        TEXT_SOFT
                    } else {
                        TEXT
                    }))
                    .truncate()
                    .child(price_str),
            );

            if show_sub {
                tile = tile.child(
                    div()
                        .font_family("Consolas")
                        .text_size(px(10.5))
                        .line_height(px(13.0))
                        .text_color(rgb(MUTED))
                        .truncate()
                        .child(format!("was {}", it.current_price)),
                );
            }

            if show_name {
                tile = tile.child(
                    div()
                        .w_full()
                        .text_size(px(10.5))
                        .line_height(px(13.0))
                        .text_color(rgb(if is_done { DIM } else { TEXT_SOFT }))
                        .truncate()
                        .child(it.name.clone()),
                );
            }
        }

        grid_canvas = grid_canvas.child(tile);
    }

    let inspector_card = render_tile_inspector(app, selected_item, &done_set, can_undo, cx);
    let queue_card = render_tab_queue(&tab_items, selected_id, &done_set, show_hold, cx);

    // Tab pills across the top, then a strict side-by-side row:
    // Left = 576px 12x12 Grid | Right = Action Inspector + Pending Queue (never pushed off bottom!)
    div()
        .w_full()
        .flex()
        .flex_col()
        .gap(px(12.0))
        .child(
            poe_card()
                .py(px(10.0))
                .px(px(14.0))
                .child(tab_pills),
        )
        .child(
            div()
                .w_full()
                .flex()
                .items_start()
                .gap(px(16.0))
                .child(
                    poe_card()
                        .p(px(12.0))
                        .flex_shrink_0()
                        .child(grid_canvas),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w(px(320.0))
                        .flex()
                        .flex_col()
                        .gap(px(12.0))
                        .child(inspector_card)
                        .child(queue_card),
                ),
        )
        .child(shortcut_hint_strip(&[
            ("Enter", "Copy & Next"),
            ("S", "Skip"),
            ("U", "Undo"),
            ("C", "Copy Price"),
            ("T", "Trade2"),
            ("R", "Sync"),
        ]))
}

fn render_tile_inspector(
    app: &LedgerApp,
    item: Option<&RepriceItem>,
    done_set: &HashSet<String>,
    can_undo: bool,
    cx: &mut Context<LedgerApp>,
) -> Div {
    let Some(it) = item else {
        return poe_card().p(px(16.0)).child(
            div()
                .text_size(px(13.0))
                .text_color(rgb(MUTED))
                .child("Select any item on the stash grid to inspect its price."),
        );
    };

    let act = it.parsed_action();
    let is_done = done_set.contains(&it.id);
    let (act_label, act_col) = match act {
        RepriceAction::Cut => ("▼ Lower", RED_BRIGHT),
        RepriceAction::Raise => ("▲ Raise", GREEN),
        RepriceAction::Craft => ("Craft", AMBER),
        RepriceAction::Hold => ("Price OK", MUTED),
    };

    let copy_price = it.new_price.clone();

    poe_card()
        .p(px(16.0))
        .flex()
        .flex_col()
        .gap(px(11.0))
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
                                .text_size(px(16.5))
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
                        .flex()
                        .flex_col()
                        .items_end()
                        .gap(px(4.0))
                        .child(
                            div()
                                .px(px(8.0))
                                .py(px(3.0))
                                .rounded(px(4.0))
                                .bg(rgba((act_col << 8) | 0x24))
                                .border_1()
                                .border_color(rgb(act_col))
                                .text_size(px(11.5))
                                .font_weight(FontWeight::BOLD)
                                .text_color(rgb(act_col))
                                .child(if is_done {
                                    format!("{act_label} · Done")
                                } else {
                                    act_label.to_string()
                                }),
                        )
                        .when_some(it.inflation_badge_label(), |d, badge| {
                            d.child(
                                div()
                                    .px(px(7.0))
                                    .py(px(2.0))
                                    .rounded(px(4.0))
                                    .bg(rgba((AMBER << 8) | 0x26))
                                    .border_1()
                                    .border_color(rgb(AMBER))
                                    .font_family("Consolas")
                                    .text_size(px(10.5))
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(rgb(AMBER))
                                    .child(badge),
                            )
                        }),
                ),
        )
        // Price Banner: `was 3c -> 26ex` with subtle currency .webp icons + slot coordinates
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
                                .flex()
                                .items_center()
                                .gap(px(5.0))
                                .child(
                                    div()
                                        .font_family("Consolas")
                                        .text_size(px(16.0))
                                        .text_color(rgb(MUTED))
                                        .child(it.current_price.clone()),
                                )
                                .when_some(
                                    app.currency_icon_for_label(&it.current_price, 16.0),
                                    |d, icon| d.child(icon),
                                ),
                        )
                        .child(div().text_size(px(15.0)).text_color(rgb(GOLD)).child("→"))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(6.0))
                                .child(
                                    div()
                                        .font_family("Consolas")
                                        .text_size(px(22.0))
                                        .font_weight(FontWeight::BOLD)
                                        .text_color(rgb(act_col))
                                        .child(it.new_price.clone()),
                                )
                                .when_some(
                                    app.currency_icon_for_label(&it.new_price, 20.0),
                                    |d, icon| d.child(icon),
                                ),
                        ),
                )
                .child(
                    div()
                        .font_family("Consolas")
                        .text_size(px(12.5))
                        .text_color(rgb(MUTED))
                        .child(format!(
                            "Col {} · Row {} · {:.0}h",
                            it.x + 1,
                            it.y + 1,
                            it.age_hours
                        )),
                ),
        )
        .when(!it.reason.is_empty(), |d| {
            d.child(
                div()
                    .text_size(px(13.0))
                    .text_color(rgb(TEXT_SOFT))
                    .child(it.reason.clone()),
            )
        })
        .when_some(it.inflation_bleed_pct.filter(|&p| p >= poe2_merchant::INFLATION_BLEED_ALERT_PCT), |d, bleed| {
            d.child(
                div()
                    .px(px(10.0))
                    .py(px(6.0))
                    .rounded(px(4.0))
                    .bg(rgb(0x231b0e))
                    .border_1()
                    .border_color(rgb(0x735622))
                    .text_size(px(11.5))
                    .text_color(rgb(AMBER))
                    .child(format!(
                        "Inflation bleed: this listing lost {:.1}% of its Divine value since indexing — consider repricing in Divines or adjusting ask.",
                        bleed
                    )),
            )
        })
        // ONE primary CTA `[Copy 14d & Next (Enter)]` + `Undo (U)` + `Skip`
        .child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap(px(8.0))
                .child(
                    poe_primary_btn(
                        "merch-copy-next",
                        &format!("Copy {copy_price} & Next (Enter)"),
                    )
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.merchant_copy_and_next(cx);
                    })),
                )
                .child(
                    poe_btn("merch-undo-last")
                        .when(!can_undo, |b| b.text_color(rgb(DIM)))
                        .child("Undo (U)")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.merchant_undo_last(cx);
                        })),
                )
                .child(
                    poe_btn("merch-skip-item")
                        .child("Skip (S)")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.merchant_skip_current(cx);
                        })),
                ),
        )
}

fn render_tab_queue(
    tab_items: &[&RepriceItem],
    selected_id: Option<&str>,
    done_set: &HashSet<String>,
    show_hold: bool,
    cx: &mut Context<LedgerApp>,
) -> Div {
    let mut actionable: Vec<&RepriceItem> = tab_items
        .iter()
        .copied()
        .filter(|it| it.is_price_change())
        .collect();
    actionable.sort_by(|a, b| {
        done_set
            .contains(&a.id)
            .cmp(&done_set.contains(&b.id))
            .then_with(|| a.y.cmp(&b.y))
            .then_with(|| a.x.cmp(&b.x))
    });

    let hold_items: Vec<&RepriceItem> = tab_items
        .iter()
        .copied()
        .filter(|it| !it.is_price_change())
        .collect();

    let pending_cnt = actionable
        .iter()
        .filter(|it| !done_set.contains(&it.id))
        .count();

    let mut rows = div().flex().flex_col().gap(px(5.0));
    if actionable.is_empty() {
        rows = rows.child(
            div()
                .text_size(px(12.5))
                .text_color(rgb(GREEN))
                .child("All prices in this tab look good."),
        );
    } else {
        for (idx, it) in actionable.iter().take(18).enumerate() {
            let is_done = done_set.contains(&it.id);
            let is_sel = selected_id == Some(it.id.as_str());
            let act = it.parsed_action();
            let (tag, col) = if is_done {
                ("✓", DIM)
            } else if act == RepriceAction::Cut {
                ("▼ Lower", RED_BRIGHT)
            } else {
                ("▲ Raise", GREEN)
            };
            let id_click = it.id.clone();

            rows = rows.child(
                div()
                    .id(("merch-q-row", idx))
                    .px(px(10.0))
                    .py(px(7.0))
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
                                    .text_size(px(11.0))
                                    .text_color(rgb(DIM))
                                    .child(coord_compact(it)),
                            )
                            .child(
                                div()
                                    .text_size(px(11.5))
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(rgb(col))
                                    .child(tag),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .text_size(px(12.5))
                                    .text_color(rgb(if is_done { DIM } else { TEXT }))
                                    .truncate()
                                    .child(it.name.clone()),
                            )
                            .when_some(it.inflation_badge_label(), |d, badge| {
                                d.child(
                                    div()
                                        .flex_shrink_0()
                                        .px(px(5.0))
                                        .py(px(1.0))
                                        .rounded(px(3.0))
                                        .bg(rgba((AMBER << 8) | 0x24))
                                        .border_1()
                                        .border_color(rgb(0x735622))
                                        .font_family("Consolas")
                                        .text_size(px(9.5))
                                        .font_weight(FontWeight::BOLD)
                                        .text_color(rgb(AMBER))
                                        .child(badge),
                                )
                            }),
                    )
                    .child(
                        div()
                            .flex_shrink_0()
                            .font_family("Consolas")
                            .text_size(px(12.0))
                            .font_weight(FontWeight::BOLD)
                            .text_color(rgb(col))
                            .child(format!("{} → {}", it.current_price, it.new_price)),
                    ),
            );
        }
    }

    let mut card = poe_card()
        .p(px(14.0))
        .flex()
        .flex_col()
        .gap(px(9.0))
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .child(card_heading(&if pending_cnt == 1 {
                    "1 price to change".to_string()
                } else {
                    format!("{pending_cnt} prices to change")
                })),
        )
        .child(rows);

    // Collapsible `M are fine ▸` section (collapsed by default)
    if !hold_items.is_empty() {
        let hold_n = hold_items.len();
        card = card.child(
            div()
                .id("merch-toggle-hold")
                .pt(px(6.0))
                .border_t_1()
                .border_color(rgb(BORDER))
                .cursor_pointer()
                .text_size(px(12.5))
                .font_weight(FontWeight::MEDIUM)
                .text_color(rgb(MUTED))
                .hover(|s| s.text_color(rgb(GOLD_HI)))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.merchant_ui.show_hold_items = !this.merchant_ui.show_hold_items;
                    cx.notify();
                }))
                .child(if show_hold {
                    format!("{hold_n} are fine ▾")
                } else {
                    format!("{hold_n} are fine ▸")
                }),
        );
        if show_hold {
            let mut hold_rows = div().flex().flex_col().gap(px(4.0));
            for (hi, it) in hold_items.iter().take(24).enumerate() {
                let is_sel = selected_id == Some(it.id.as_str());
                let id_click = it.id.clone();
                hold_rows = hold_rows.child(
                    div()
                        .id(("merch-hold-row", hi))
                        .px(px(10.0))
                        .py(px(5.5))
                        .rounded(px(4.0))
                        .cursor_pointer()
                        .bg(rgb(if is_sel { 0x1b1711 } else { 0x100e0b }))
                        .border_1()
                        .border_color(rgb(if is_sel { GOLD } else { 0x221c15 }))
                        .hover(|s| s.border_color(rgb(BORDER_HI)))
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
                                .text_size(px(12.0))
                                .text_color(rgb(TEXT_SOFT))
                                .truncate()
                                .child(format!("{} · {}", coord_compact(it), it.name)),
                        )
                        .child(
                            div()
                                .font_family("Consolas")
                                .text_size(px(11.5))
                                .text_color(rgb(MUTED))
                                .child(it.current_price.clone()),
                        ),
                );
            }
            card = card.child(hold_rows);
        }
    }

    card
}

#[cfg(test)]
mod tests {
    use super::*;
    use poe2_merchant::{AngeSale, CraftPlaybook, league_dir_under};

    fn mk_reprice_item(id: &str, tab: &str, x: u32, y: u32, action: &str, cur: &str, new: &str) -> RepriceItem {
        RepriceItem {
            id: id.into(),
            name: format!("Item {id}"),
            base: "Sekhema Sandals".into(),
            tab: tab.into(),
            x,
            y,
            w: 2,
            h: 2,
            current_price: cur.into(),
            new_price: new.into(),
            action: action.into(),
            age_hours: 12.0,
            reason: "Comps lower".into(),
            inflation_bleed_pct: None,
        }
    }

    #[test]
    fn reprice_tabs_order_pending_first_and_copy_next_advances() {
        let mut sheet = RepriceSheet {
            at_utc: "2026-12-22T00:00:00Z".into(),
            items: vec![
                mk_reprice_item("h1", "Rings", 0, 0, "HOLD", "5d", "5d"),
                mk_reprice_item("c1", "Gloves", 0, 0, "CUT", "10d", "8d"),
                mk_reprice_item("c2", "Boots", 0, 0, "CUT", "20d", "14d"),
                mk_reprice_item("c3", "Boots", 2, 0, "RAISE", "10d", "12d"),
            ],
            done_ids: Vec::new(),
            ..Default::default()
        };

        let ordered = ordered_reprice_tabs_pending_first(&sheet);
        assert_eq!(ordered, vec!["Boots", "Gloves", "Rings"]);

        let mut sel_tab = Some("Boots".to_string());
        let mut sel_item = Some("c2".to_string());
        let mut undo_stack = Vec::new();

        // Step 1: Copy c2 -> advances to c3 in Boots
        let r1 = apply_reprice_copy_and_next(&mut sheet, &mut sel_tab, &mut sel_item, &mut undo_stack)
            .expect("step 1");
        assert_eq!(r1, ("14d".into(), "c2".into(), true));
        assert_eq!(sel_tab.as_deref(), Some("Boots"));
        assert_eq!(sel_item.as_deref(), Some("c3"));
        assert_eq!(undo_stack, vec!["c2"]);

        // Step 2: Copy c3 -> finishes Boots and jumps to Gloves (c1)
        let r2 = apply_reprice_copy_and_next(&mut sheet, &mut sel_tab, &mut sel_item, &mut undo_stack)
            .expect("step 2");
        assert_eq!(r2, ("12d".into(), "c3".into(), true));
        assert_eq!(sel_tab.as_deref(), Some("Gloves"));
        assert_eq!(sel_item.as_deref(), Some("c1"));
        assert_eq!(undo_stack, vec!["c2", "c3"]);
    }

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
                }
            ]
        }"#;
        let pb = CraftPlaybook::parse_json(wrapped).expect("wrapped parse");
        assert_eq!(pb.strategies.len(), 1);
        assert_eq!(pb.strategies[0].title, "2S ES Boots");
    }

    #[test]
    fn merchant_ui_mtime_cache_loads_and_toggles_done() {
        let tmp = std::env::temp_dir().join(format!("poe2-merch-ui-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        let lg_dir = league_dir_under(&tmp, "Test League");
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
        ui.ensure_loaded(&tmp, "Test League", 0, true);
        assert!(ui.sheet().is_some());
        assert!(ui.mark_done_local("item-1"));
        assert!(!ui.mark_done_local("item-1"));
        assert!(ui.unmark_done_local("item-1"));

        let ange_snap = AngeSalesSnapshot {
            schema_version: poe2_merchant::ANGE_SALES_SCHEMA_VERSION,
            fetched_at_utc: "2026-12-19T12:00:00Z".into(),
            fetched_at_epoch_s: 1_797_681_600,
            league: "Test League".into(),
            chaos_per_div: 25.0,
            ex_per_div: 100.0,
            sales: vec![AngeSale {
                id: "s1".into(),
                time_utc: "2026-12-19T11:30:00Z".into(),
                item_name: "Ghoul Road".into(),
                base_type: "Sekhema Sandals".into(),
                slot_label: "Boots".into(),
                ilvl: 82,
                rarity: "Rare".into(),
                price_amount: 12.0,
                price_currency: "divine".into(),
                price_label: "12d".into(),
                price_div: 12.0,
                mods: vec!["35% increased Movement Speed".into()],
                ..Default::default()
            }],
        };
        poe2_merchant::save_ange_sales_cache_atomic(
            &poe2_merchant::ange_sales_path(&lg_dir),
            &ange_snap,
        )
        .expect("save ange cache");
        ui.ensure_ange_loaded(&tmp, "Test League", 1, false);
        assert_eq!(ui.ange_snapshot().expect("ange loaded").sales.len(), 1);

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn compact_1x1_tile_lines_are_two_lines_max_without_was_prefix() {
        let mut cut = mk_reprice_item("c1", "3c", 1, 0, "CUT", "3c", "26ex");
        cut.w = 1;
        cut.h = 1;
        assert_eq!(
            format_compact_1x1_tile_lines(&cut, false),
            ("▼26ex".into(), Some("3c".into()))
        );
        assert_eq!(
            format_compact_1x1_tile_lines(&cut, true),
            ("✓26ex".into(), None)
        );

        let mut raise = mk_reprice_item("r1", "3c", 2, 0, "RAISE", "2d", "4d");
        raise.w = 1;
        raise.h = 1;
        assert_eq!(
            format_compact_1x1_tile_lines(&raise, false),
            ("▲4d".into(), Some("2d".into()))
        );

        let mut hold = mk_reprice_item("h1", "3c", 3, 0, "HOLD", "1c", "1c");
        hold.w = 1;
        hold.h = 1;
        assert_eq!(
            format_compact_1x1_tile_lines(&hold, false),
            ("1c".into(), None)
        );
    }

    #[test]
    fn merchant_ui_playbook_favorites_toggle_persists_and_reloads_per_league() {
        let tmp = std::env::temp_dir().join(format!(
            "poe2-merch-ui-pbfav-test-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&tmp);

        let mut ui = MerchantUiState::default();
        ui.ensure_loaded(&tmp, "League Alpha", 0, false);
        assert!(ui.playbook_favorites.is_empty());

        // Pin two strategies in order
        assert!(
            ui.toggle_playbook_favorite(&tmp, "League Alpha", "strat_two")
                .expect("pin strat_two")
        );
        assert!(
            ui.toggle_playbook_favorite(&tmp, "League Alpha", "strat_one")
                .expect("pin strat_one")
        );
        assert_eq!(ui.playbook_favorites, vec!["strat_two", "strat_one"]);

        // Fresh UI reloads exact pin order from disk
        let mut ui2 = MerchantUiState::default();
        ui2.ensure_loaded(&tmp, "League Alpha", 0, false);
        assert_eq!(ui2.playbook_favorites, vec!["strat_two", "strat_one"]);

        // Switching league isolates favorites per league
        ui2.playbook_filter = PlaybookFilter::Favorites;
        ui2.ensure_loaded(&tmp, "League Beta", 0, false);
        assert!(ui2.playbook_favorites.is_empty());
        assert_eq!(ui2.playbook_filter, PlaybookFilter::All);

        // Unpinning last favorite resets Favorites filter back to All
        ui2.ensure_loaded(&tmp, "League Alpha", 0, false);
        ui2.playbook_filter = PlaybookFilter::Favorites;
        assert!(
            !ui2.toggle_playbook_favorite(&tmp, "League Alpha", "strat_two")
                .expect("unpin strat_two")
        );
        assert_eq!(ui2.playbook_filter, PlaybookFilter::Favorites);
        assert!(
            !ui2.toggle_playbook_favorite(&tmp, "League Alpha", "strat_one")
                .expect("unpin strat_one")
        );
        assert!(ui2.playbook_favorites.is_empty());
        assert_eq!(ui2.playbook_filter, PlaybookFilter::All);

        // External update to `playbook_favorites.json` hot-reloads via mtime check
        save_playbook_favorites(&tmp, "League Alpha", &["strat_ext".to_string()])
            .expect("external save favorites");
        // Clear poll timer so test doesn't sleep 2s for poll cooldown
        ui2.playbook_favorites_last_stat = None;
        ui2.ensure_loaded(&tmp, "League Alpha", 0, false);
        assert_eq!(ui2.playbook_favorites, vec!["strat_ext"]);

        let _ = std::fs::remove_dir_all(&tmp);
    }
}
