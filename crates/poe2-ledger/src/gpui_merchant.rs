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
use crate::theme_presets::fmt_relative_age;
use crate::web::WebCmd;
use chrono::{DateTime, Utc};
use gpui::{
    BoxShadow, ClipboardItem, Context, Div, ElementId, FontWeight, SharedString, Stateful, div,
    linear_color_stop, linear_gradient, point, prelude::*, px, rgb, rgba,
};
use poe2_merchant::{
    AngeSalesCache, AngeSalesSnapshot, MerchantCache, PlaybookFilter, PlaybookStrategy,
    RepriceAction, RepriceItem, RepriceSheet, StrategyVerdict, coord_compact, tile_rect_in_canvas,
};
use std::collections::HashSet;
use std::path::Path;

// PoE2 Dark-Gold Palette
const CARD_TOP: u32 = 0x151310;
const CARD_BOT: u32 = 0x110f0c;
const CARD_2: u32 = 0x1b1713;
const RECESS_BG: u32 = 0x0d0b09;
const BORDER: u32 = 0x32291e;
const BORDER_HI: u32 = 0x665236;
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
}

pub(crate) fn render_merchant_tab(app: &mut LedgerApp, cx: &mut Context<LedgerApp>) -> Div {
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
        .sync_cutoff_from_settings(app.snap.settings.craft_stash_min_gain_div);

    let sub_tab = app.merchant_ui.sub_tab;
    let reprice_count = app
        .merchant_ui
        .sheet()
        .map(RepriceSheet::pending_price_changes)
        .unwrap_or(0);
    let playbook_count = app.merchant_ui.strategies().len();
    let overflow_open = app.merchant_ui.overflow_open;

    let is_busy = match sub_tab {
        MerchantSubTab::CraftStash => app.snap.craft_stash_scanning,
        _ => app.snap.merchant_refreshing,
    };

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
    let status_is_err = active_status.as_deref().is_some_and(|st| {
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
                        if this.merchant_ui.sub_tab == MerchantSubTab::CraftStash {
                            if !this.snap.craft_stash_scanning {
                                let _ = this.cmd_tx.send(WebCmd::ScanCraftStash { force: true });
                                this.show_toast("Running full Craft Stash rescan…", AMBER);
                            }
                        } else if !this.snap.merchant_refreshing {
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
                        if !this.snap.merchant_refreshing {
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
                                    p.craft_stash_min_gain_div = Some(opt.to_setting_div());
                                    this.push_settings(
                                        p,
                                        Some(&format!("Min craft cutoff set to {}", opt.short_label())),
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
                .when(status_is_err, |d| {
                    d.child(status_pill(
                        active_status.as_deref().unwrap_or("Sync error"),
                        RED_BRIGHT,
                        0x261414,
                        0x6e2a28,
                    ))
                })
                .when(!status_is_err, |d| {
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
                    poe_primary_btn(
                        "merch-sync-btn",
                        if is_busy { "↻ Syncing…" } else { "↻ Sync" },
                    )
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.merchant_ui.overflow_open = false;
                        if this.merchant_ui.sub_tab == MerchantSubTab::CraftStash {
                            if !this.snap.craft_stash_scanning {
                                let _ = this.cmd_tx.send(WebCmd::ScanCraftStash { force: false });
                                this.show_toast("Syncing Craft Stash tabs…", GOLD);
                            }
                        } else if !this.snap.merchant_refreshing {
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
        MerchantSubTab::CraftStash => crate::gpui_craft_stash::render_craft_stash_view(app, cx),
        MerchantSubTab::CraftPlaybook => render_playbook_view(app, cx),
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
                        .child("Skip")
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
                            ),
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

fn render_playbook_view(app: &mut LedgerApp, cx: &mut Context<LedgerApp>) -> Div {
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
        let verdict = strat.parsed_verdict();
        let verdict_up = strat.verdict.trim().to_ascii_uppercase();
        let (badge_lbl, v_col, v_bdr) = if strat.category.eq_ignore_ascii_case("high_end") {
            ("HIGH-END".to_string(), 0xf0b94a, 0x6b5220)
        } else if strat.category.eq_ignore_ascii_case("profit") {
            ("PROFIT".to_string(), 0x4df273, 0x2c663a)
        } else if strat.category.eq_ignore_ascii_case("rescue") {
            ("RESCUE".to_string(), 0x7ab8e8, 0x2a4e6e)
        } else {
            let (col, bdr) = match verdict {
                StrategyVerdict::Go => (GREEN, 0x2c663a),
                StrategyVerdict::Trap => (RED_BRIGHT, 0x6e2a28),
                StrategyVerdict::Watch | StrategyVerdict::Other => (AMBER, 0x5c4620),
            };
            let lbl = if verdict_up.is_empty() {
                "NOTE".to_string()
            } else {
                verdict_up.clone()
            };
            (lbl, col, bdr)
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
                                    d.child(status_pill(&strat.slot, GOLD_HI, 0x201a11, 0x5c4a2e))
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
                .flex_1()
                .min_w_0()
                .flex()
                .flex_wrap()
                .items_center()
                .gap(px(12.0))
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
                    kv_inline("Odds:", &strat.odds_label, BLUE)
                        .w_full()
                        .min_w_0(),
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
        .child(poe_card().w_full().min_w_0().py(px(10.0)).px(px(14.0)).child(filter_bar))
        .child(cards)
}

// ----------------------------------------------------------------------------- Local UI Helpers

fn starts_with_numbered_prefix(s: &str) -> bool {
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
        .min_w_0()
        .max_w_full()
        .flex()
        .flex_wrap()
        .items_baseline()
        .gap(px(5.0))
        .child(
            div()
                .flex_shrink_0()
                .text_size(px(12.0))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(rgb(MUTED))
                .child(label.to_string()),
        )
        .child(
            div()
                .min_w_0()
                .max_w_full()
                .text_size(px(12.0))
                .text_color(rgb(value_col))
                .child(value.to_string()),
        )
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
        .py(px(4.0))
        .rounded(px(3.0))
        .cursor_pointer()
        .border_1()
        .text_size(px(12.5))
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
        .text_size(px(12.5))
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
        .text_size(px(12.5))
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

fn trade_link_btn(
    id: impl Into<ElementId>,
    label: &str,
    fg: u32,
    bg_hex: u32,
    border_hex: u32,
) -> Stateful<Div> {
    div()
        .id(id)
        .px(px(10.0))
        .py(px(4.0))
        .rounded(px(4.0))
        .cursor_pointer()
        .bg(rgb(bg_hex))
        .border_1()
        .border_color(rgb(border_hex))
        .text_size(px(12.0))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(rgb(fg))
        .hover(move |s| s.border_color(rgb(GOLD_HI)).text_color(rgb(GOLD_HI)))
        .child(SharedString::from(label.to_string()))
}

fn status_pill(text: &str, fg: u32, bg_hex: u32, border_hex: u32) -> Div {
    div()
        .px(px(9.0))
        .py(px(3.0))
        .rounded_full()
        .bg(rgb(bg_hex))
        .border_1()
        .border_color(rgb(border_hex))
        .text_size(px(11.5))
        .text_color(rgb(fg))
        .child(text.to_string())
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
                price_amount: 12.0,
                price_currency: "divine".into(),
                price_label: "12d".into(),
                price_div: 12.0,
                mods: vec!["35% increased Movement Speed".into()],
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
}
