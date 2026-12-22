//! Self-contained native GPUI (`gpui 0.2.2`) Merchant tab for `PoE2 Crafting Bench`.
//!
//! Backed by `poe2_merchant::MerchantCache`, reading per-league `reprice_sheet.json`,
//! `reprice_done.json`, and optional `morning_craft_playbook.json` with mtime caching
//! so idle rendering performs zero disk I/O.
//!
//! Features:
//! - Sub-toggle: `Reprice Map (12×12)` | `Craft Playbook`
//! - 12×12 (or 24×24 quad) visual Merchant Stash Grid with exact `(x, y, w, h)` tiles,
//!   tab selector pills with actionable `CUT` counts, red `CUT` / green `RAISE` / amber `CRAFT` /
//!   dimmed `HOLD` styling, tile inspector, one-click copy `new_price` to clipboard, and
//!   `Mark Done` toggle persisting `done_ids` via `WebCmd::MarkRepriceDone`.
//! - Craft Playbook view with `All` / `GO` / `TRAP` filter and expandable strategy cards.

#![cfg(windows)]

use crate::gpui_app::LedgerApp;
use crate::web::WebCmd;
use chrono::{DateTime, Local, Utc};
use gpui::{
    BoxShadow, ClipboardItem, Context, Div, ElementId, FontWeight, SharedString, Stateful, div,
    linear_color_stop, linear_gradient, point, prelude::*, px, rgb, rgba,
};
use poe2_merchant::{
    AngeSale, AngeSalesCache, AngeSalesSnapshot, MerchantCache, PlaybookFilter, PlaybookStrategy,
    RepriceAction, RepriceItem, RepriceSheet, StrategyVerdict, coord_compact, tile_rect_in_canvas,
};
use std::collections::HashSet;
use std::path::Path;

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

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum MerchantSubTab {
    #[default]
    RepriceMap,
    AngeSales,
    CraftPlaybook,
    CraftStash,
}

#[derive(Debug, Default)]
pub struct MerchantUiState {
    pub sub_tab: MerchantSubTab,
    pub selected_tab: Option<String>,
    pub selected_item_id: Option<String>,
    pub playbook_filter: PlaybookFilter,
    pub expanded_strategy_id: Option<String>,
    pub craft_stash: crate::gpui_craft_stash::CraftStashUiState,
    last_seen_refresh_seq: u64,
    last_seen_ange_seq: u64,
    cache: MerchantCache,
    ange_cache: AngeSalesCache,
}

impl MerchantUiState {
    /// Mtime-cached loader for `reprice_sheet.json`, `reprice_done.json`, and
    /// `morning_craft_playbook.json` via `poe2_merchant::MerchantCache`.
    /// Idle repaints do zero disk I/O (stat checks are throttled and file reads only happen on mtime change).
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
        let status = self.cache.ensure_loaded(state_dir, league, force || seq_changed);
        if status.league_changed {
            self.selected_tab = None;
            self.selected_item_id = None;
        } else if status.sheet_reloaded || status.done_reloaded {
            self.cache
                .reconcile_selection(&mut self.selected_tab, &mut self.selected_item_id);
        }
    }

    /// Mtime-cached loader for per-league `ange_sales.json` (zero idle disk I/O).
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

    pub fn strategies(&self) -> &[PlaybookStrategy] {
        self.cache.strategies()
    }

    pub fn playbook_updated_utc(&self) -> &str {
        self.cache.playbook_updated_utc()
    }

    /// Optimistically toggle `id` in the cached `reprice_sheet.done_ids` for 0ms UI responsiveness.
    pub fn toggle_done_local(&mut self, id: &str) -> bool {
        self.cache.toggle_done_local(id)
    }
}

pub(crate) fn render_merchant_tab(app: &mut LedgerApp, cx: &mut Context<LedgerApp>) -> Div {
    let state_dir = app.state_dir.clone();
    let league = app.snap.league.clone();
    let scan_seq = app.snap.craft_stash_seq;
    let merch_seq = app.snap.merchant_seq;
    let merch_refreshing = app.snap.merchant_refreshing;
    let merch_status = app.snap.merchant_status.clone();
    let ange_seq = app.snap.ange_seq;
    let ange_connected = app.snap.ange_connected;
    let ange_logging_in = app.snap.ange_logging_in;
    let ange_refreshing = app.snap.ange_refreshing;
    let ange_status = app.snap.ange_status.clone();
    app.merchant_ui
        .ensure_loaded(&state_dir, &league, merch_seq, false);
    app.merchant_ui
        .ensure_ange_loaded(&state_dir, &league, ange_seq, false);
    app.merchant_ui
        .craft_stash
        .ensure_loaded(&state_dir, &league, scan_seq, false);

    let sub_tab = app.merchant_ui.sub_tab;
    let reprice_count = app
        .merchant_ui
        .sheet()
        .map(RepriceSheet::pending_price_changes)
        .unwrap_or(0);
    let ange_count = app
        .merchant_ui
        .ange_snapshot()
        .map(|s| s.sales.len())
        .unwrap_or(0);
    let playbook_count = app.merchant_ui.strategies().len();
    let craft_stash_count = app.merchant_ui.craft_stash.pending_count();

    let mut auth_bar = div().flex().flex_wrap().items_center().gap(px(8.0));
    if ange_connected {
        auth_bar = auth_bar
            .child(status_pill("Ange Connected", GREEN, 0x132417, 0x2c663a))
            .child(
                poe_btn("ange-refresh-sales-btn")
                    .child(if ange_refreshing {
                        "Refreshing..."
                    } else {
                        "Refresh Sales"
                    })
                    .on_click(cx.listener(|this, _, _, cx| {
                        if this.snap.ange_refreshing {
                            return;
                        }
                        let _ = this
                            .cmd_tx
                            .send(WebCmd::RefreshAngeSales { force: true });
                        this.show_toast("Refreshing live Ange Merchant sales...", GOLD);
                        cx.notify();
                    })),
            )
            .child(
                div()
                    .id("ange-signout-btn")
                    .px(px(8.0))
                    .py(px(4.5))
                    .rounded(px(4.0))
                    .cursor_pointer()
                    .border_1()
                    .border_color(rgb(BORDER))
                    .text_size(px(11.0))
                    .text_color(rgb(MUTED))
                    .hover(|s| s.border_color(rgb(RED_BRIGHT)).text_color(rgb(RED_BRIGHT)))
                    .child("Sign Out")
                    .on_click(cx.listener(|this, _, _, cx| {
                        let _ = this.cmd_tx.send(WebCmd::AngeLogout);
                        this.show_toast("Signed out of PoE (cleared Windows Credential)", MUTED);
                        cx.notify();
                    })),
            );
    } else if ange_logging_in {
        auth_bar = auth_bar.child(status_pill(
            "Waiting for sign-in...",
            AMBER,
            0x241d10,
            0x664e22,
        ));
    } else {
        auth_bar = auth_bar.child(
            poe_primary_btn("ange-signin-btn", "Sign in to PoE").on_click(cx.listener(
                |this, _, _, cx| {
                    if this.snap.ange_logging_in {
                        return;
                    }
                    let _ = this.cmd_tx.send(WebCmd::AngeLogin);
                    this.show_toast(
                        "Opening isolated PoE sign-in window (never touches personal browser profile)...",
                        GOLD,
                    );
                    cx.notify();
                },
            )),
        );
    }

    if let Some(ref st) = ange_status
        && !(ange_logging_in && st.eq_ignore_ascii_case("Waiting for sign-in..."))
    {
        let low = st.to_ascii_lowercase();
        let (fg, bg, bdr) = if low.contains("expired")
            || low.contains("failed")
            || low.contains("error")
            || low.contains("closed")
            || low.contains("timed out")
        {
            (RED_BRIGHT, 0x261414, 0x6e2a28)
        } else if ange_refreshing || ange_logging_in || low.contains("loading") {
            (AMBER, 0x241d10, 0x664e22)
        } else {
            (MUTED, 0x171410, 0x2e251a)
        };
        auth_bar = auth_bar.child(status_pill(st, fg, bg, bdr));
    }

    let header_bar = poe_card()
        .py(px(12.0))
        .px(px(16.0))
        .flex()
        .flex_col()
        .gap(px(10.0))
        .child(
            div()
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
                                "merch-sub-ange-sales",
                                &format!("Ange Sales · {ange_count}"),
                                sub_tab == MerchantSubTab::AngeSales,
                            )
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.merchant_ui.sub_tab = MerchantSubTab::AngeSales;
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
                        )
                        .child(
                            seg_btn(
                                "merch-sub-craft-stash",
                                &format!("Craft Stash (Wisdom) · {craft_stash_count}"),
                                sub_tab == MerchantSubTab::CraftStash,
                            )
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.merchant_ui.sub_tab = MerchantSubTab::CraftStash;
                                cx.notify();
                            })),
                        ),
                )
                .child(auth_bar),
        )
        .child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .pt(px(6.0))
                .border_t_1()
                .border_color(rgba(0x32291e88))
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap(px(8.0))
                        .when(sub_tab == MerchantSubTab::RepriceMap, |d| {
                            let btn_lbl = if merch_refreshing {
                                "Refreshing..."
                            } else {
                                "Refresh Merchant"
                            };
                            let mut row = d
                                .child(
                                    poe_primary_btn("merch-refresh-btn", btn_lbl).on_click(
                                        cx.listener(move |this, _, _, cx| {
                                            if this.snap.merchant_refreshing {
                                                return;
                                            }
                                            let _ = this.cmd_tx.send(
                                                WebCmd::RefreshMerchantSheet { force: false },
                                            );
                                            this.show_toast(
                                                "Refreshing Merchant tabs via Trade2 + Craft Solver...",
                                                GOLD,
                                            );
                                            cx.notify();
                                        }),
                                    ),
                                )
                                .child(
                                    poe_btn("merch-force-rescan-btn")
                                        .child(if merch_refreshing {
                                            "Rescanning..."
                                        } else {
                                            "Force Rescan"
                                        })
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            if this.snap.merchant_refreshing {
                                                return;
                                            }
                                            let _ = this.cmd_tx.send(
                                                WebCmd::RefreshMerchantSheet { force: true },
                                            );
                                            this.show_toast(
                                                "Force rescanning Merchant tabs (bypassing listing cache)...",
                                                AMBER,
                                            );
                                            cx.notify();
                                        })),
                                );
                            if let Some(ref st) = merch_status {
                                let low = st.to_ascii_lowercase();
                                let (fg, bg, bdr) = if low.contains("failed")
                                    || low.contains("error")
                                    || low.contains("not configured")
                                {
                                    (RED_BRIGHT, 0x261414, 0x6e2a28)
                                } else if merch_refreshing {
                                    (AMBER, 0x241d10, 0x664e22)
                                } else {
                                    (GREEN, 0x132417, 0x2c663a)
                                };
                                row = row.child(status_pill(st, fg, bg, bdr));
                            }
                            row
                        })
                        .when(
                            sub_tab == MerchantSubTab::RepriceMap
                                && app
                                    .merchant_ui
                                    .sheet()
                                    .is_some_and(|s| !s.at_utc.is_empty()),
                            |d| {
                                let ts = app
                                    .merchant_ui
                                    .sheet()
                                    .map(|s| s.at_utc.chars().take(19).collect::<String>())
                                    .unwrap_or_default();
                                d.child(status_pill(
                                    &format!("Sheet: {ts}"),
                                    MUTED,
                                    0x171410,
                                    0x2e251a,
                                ))
                            },
                        )
                        .when(
                            sub_tab == MerchantSubTab::AngeSales
                                && app
                                    .merchant_ui
                                    .ange_snapshot()
                                    .is_some_and(|s| !s.fetched_at_utc.is_empty()),
                            |d| {
                                let ts = app
                                    .merchant_ui
                                    .ange_snapshot()
                                    .map(|s| {
                                        s.fetched_at_utc.chars().take(19).collect::<String>()
                                    })
                                    .unwrap_or_default();
                                d.child(status_pill(
                                    &format!("Synced: {ts}"),
                                    MUTED,
                                    0x171410,
                                    0x2e251a,
                                ))
                            },
                        )
                        .when(
                            sub_tab == MerchantSubTab::CraftPlaybook
                                && !app.merchant_ui.playbook_updated_utc().is_empty(),
                            |d| {
                                let ts: String = app
                                    .merchant_ui
                                    .playbook_updated_utc()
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
                        .when(
                            sub_tab == MerchantSubTab::CraftStash
                                && app
                                    .merchant_ui
                                    .craft_stash
                                    .sheet()
                                    .is_some_and(|s| !s.at_utc.is_empty()),
                            |d| {
                                let ts = app
                                    .merchant_ui
                                    .craft_stash
                                    .sheet()
                                    .map(|s| s.at_utc.chars().take(19).collect::<String>())
                                    .unwrap_or_default();
                                d.child(status_pill(
                                    &format!("Scanned: {ts}"),
                                    MUTED,
                                    0x171410,
                                    0x2e251a,
                                ))
                            },
                        ),
                )
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap(px(6.0))
                        .when(sub_tab != MerchantSubTab::CraftStash, |d| {
                            d.child(
                                poe_btn("merch-refresh-live-tabs-btn")
                                    .child(if merch_refreshing {
                                        "Syncing Tabs..."
                                    } else {
                                        "Refresh Live Tabs"
                                    })
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        if this.snap.merchant_refreshing {
                                            return;
                                        }
                                        let _ = this.cmd_tx.send(WebCmd::RefreshLiveMerchantTabs);
                                        this.show_toast(
                                            "Refreshing live Merchant tabs from Trade2...",
                                            GOLD,
                                        );
                                        cx.notify();
                                    })),
                            )
                        })
                        .child(
                            poe_btn("merch-reload")
                                .child("Reload Files")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    let sd = this.state_dir.clone();
                                    let lg = this.snap.league.clone();
                                    let seq = this.snap.craft_stash_seq;
                                    let mseq = this.snap.merchant_seq;
                                    let aseq = this.snap.ange_seq;
                                    this.merchant_ui.ensure_loaded(&sd, &lg, mseq, true);
                                    this.merchant_ui.ensure_ange_loaded(&sd, &lg, aseq, true);
                                    this.merchant_ui
                                        .craft_stash
                                        .ensure_loaded(&sd, &lg, seq, true);
                                    this.show_toast(
                                        "Reloaded merchant, Ange sales & craft stash files",
                                        GOLD,
                                    );
                                    cx.notify();
                                })),
                        ),
                ),
        );

    let body = match sub_tab {
        MerchantSubTab::RepriceMap => render_reprice_view(app, cx),
        MerchantSubTab::AngeSales => render_ange_sales_view(app, cx),
        MerchantSubTab::CraftPlaybook => render_playbook_view(app, cx),
        MerchantSubTab::CraftStash => crate::gpui_craft_stash::render_craft_stash_view(app, cx),
    };

    div()
        .flex()
        .flex_col()
        .gap(px(14.0))
        .child(header_bar)
        .child(body)
}

fn render_reprice_view(app: &mut LedgerApp, cx: &mut Context<LedgerApp>) -> Div {
    let Some(sheet) = app.merchant_ui.sheet().cloned() else {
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
                    .child("Click \"Refresh Merchant\" above (or run `pcb merchant --refresh`) to scan your instant-buyout Merchant Tabs via Trade2 + Craft Solver and populate the 12×12 reprice grid. In PoE2, press F6 to cycle the live in-game reprice overlay (and F7 for Craft Stash)."),
            );
    };

    let tabs = sheet.ordered_tabs();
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
    let grid_dim = sheet.grid_dim_for_tab(&active_tab);

    let tab_items: Vec<RepriceItem> = sheet
        .items_for_tab(&active_tab)
        .into_iter()
        .cloned()
        .collect();

    // Auto-select first actionable tile in tab if current selection isn't in this tab
    let selected_item = sheet
        .select_default_item(&active_tab, app.merchant_ui.selected_item_id.as_deref())
        .cloned();
    let selected_id = selected_item.as_ref().map(|it| it.id.clone());

    // Tab selector pills with actionable CUT counts
    let mut tab_pills = div().flex().flex_wrap().items_center().gap(px(6.0));
    for (ti, tab_name) in tabs.iter().enumerate() {
        let summary = sheet.tab_summary(tab_name);
        let cut_left = summary.pending_cut;
        let raise_left = summary.pending_raise;
        let total_cnt = summary.total;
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
        let act = it.parsed_action();
        let is_done = done_set.contains(&it.id);
        let is_sel = selected_id.as_deref() == Some(it.id.as_str());

        let (tile_x, tile_y, tile_w, tile_h) =
            tile_rect_in_canvas(it, GRID_CANVAS_PX, grid_dim, 1.5, 16.0);

        let (bg_col, bdr_col, txt_col, badge_txt) = if is_done {
            (rgba(0x1f2b1f77), rgb(0x38573b), DIM, Some("✓"))
        } else {
            match act {
                RepriceAction::Cut => (rgba(0xe8484836), rgb(RED_BRIGHT), RED_BRIGHT, Some("CUT")),
                RepriceAction::Raise => (rgba(0x4df27328), rgb(GREEN), GREEN, Some("UP")),
                RepriceAction::Craft => (rgba(0xf0b94a28), rgb(AMBER), AMBER, Some("CRAFT")),
                RepriceAction::Hold => (rgba(0x1e1a15aa), rgb(0x3a3125), MUTED, None),
            }
        };

        let price_str = it.display_price(is_done).to_string();
        let show_sub = !is_done && act.is_price_change() && tile_h >= 42.0;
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
                                    .child(format!("{} items · F6 HUD overlay", tab_items.len())),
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

    let act = it.parsed_action();
    let act_label = act.as_str();
    let is_done = done_set.contains(&it.id);
    let act_col = match act {
        RepriceAction::Cut => RED_BRIGHT,
        RepriceAction::Raise => GREEN,
        RepriceAction::Craft => AMBER,
        RepriceAction::Hold => MUTED,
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
                            format!("{act_label} · DONE")
                        } else {
                            act_label.to_string()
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
        .filter(|it| it.is_price_change())
        .collect();
    // Undone first, then row/col order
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
            let act = it.parsed_action();
            let col = if is_done {
                DIM
            } else if act == RepriceAction::Cut {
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
                                    .child(coord_compact(it)),
                            )
                            .child(
                                div()
                                    .text_size(px(11.0))
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(rgb(col))
                                    .child(if is_done {
                                        "✓".to_string()
                                    } else {
                                        act.as_str().to_string()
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
    let strategies: Vec<PlaybookStrategy> = app.merchant_ui.strategies().to_vec();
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
    let go_cnt = strategies.iter().filter(|s| s.is_go()).count();
    let trap_cnt = strategies.iter().filter(|s| s.is_trap()).count();

    let filtered: Vec<&PlaybookStrategy> = strategies
        .iter()
        .filter(|s| filter.matches(s.parsed_verdict()))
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
        let key_id = strat.effective_id(idx);
        let is_expanded = expanded_id.as_deref() == Some(key_id.as_str());
        let verdict = strat.parsed_verdict();
        let verdict_up = strat.verdict.trim().to_ascii_uppercase();
        let (v_col, v_bdr) = match verdict {
            StrategyVerdict::Go => (GREEN, 0x2c663a),
            StrategyVerdict::Trap => (RED_BRIGHT, 0x6e2a28),
            StrategyVerdict::Watch | StrategyVerdict::Other => (AMBER, 0x5c4620),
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

        let has_links = !strat.buy_url.trim().is_empty()
            || !strat.exit_url.trim().is_empty()
            || !strat.nocraft_url.trim().is_empty();

        card = card.child(
            div()
                .id(("pb-card-hdr", idx))
                .w_full()
                .min_w_0()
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
                        .w_full()
                        .min_w_0()
                        .flex()
                        .flex_wrap()
                        .items_start()
                        .justify_between()
                        .gap(px(10.0))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .flex_wrap()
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
                                        .min_w_0()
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
                                        .text_size(px(11.0))
                                        .text_color(rgb(MUTED))
                                        .child(if is_expanded { "▲" } else { "▼" }),
                                ),
                        ),
                )
                .child(
                    div()
                        .w_full()
                        .min_w_0()
                        .flex()
                        .flex_wrap()
                        .items_center()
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
                            .w_full()
                            .min_w_0()
                            .text_size(px(11.5))
                            .text_color(rgb(MUTED))
                            .child(strat.exit_summary.clone()),
                    )
                }),
        );

        if has_links {
            let buy_url = strat.buy_url.trim().to_string();
            let exit_url = strat.exit_url.trim().to_string();
            let nocraft_url = strat.nocraft_url.trim().to_string();
            let mut link_row = div()
                .w_full()
                .px(px(14.0))
                .py(px(8.0))
                .border_t_1()
                .border_color(rgba(0x32291e99))
                .bg(rgba(0x0d0b09aa))
                .flex()
                .flex_wrap()
                .items_center()
                .gap(px(8.0));
            if !buy_url.is_empty() {
                let url = buy_url.clone();
                link_row = link_row.child(
                    trade_link_btn(("pb-buy-url", idx), "Buy Base ↗", GOLD_HI, 0x261e12, GOLD)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            match crate::build_worker::open_url_in_browser(&url) {
                                Ok(()) => this.show_toast("Opened Buy Base Trade2 search", GOLD),
                                Err(e) => this.show_toast(format!("Failed to open link: {e}"), RED_BRIGHT),
                            }
                            cx.notify();
                        })),
                );
            }
            if !exit_url.is_empty() {
                let url = exit_url.clone();
                link_row = link_row.child(
                    trade_link_btn(("pb-exit-url", idx), "Exit Comps ↗", GREEN, 0x132417, 0x2c663a)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            match crate::build_worker::open_url_in_browser(&url) {
                                Ok(()) => this.show_toast("Opened Exit Comps Trade2 search", GREEN),
                                Err(e) => this.show_toast(format!("Failed to open link: {e}"), RED_BRIGHT),
                            }
                            cx.notify();
                        })),
                );
            }
            if !nocraft_url.is_empty() {
                let url = nocraft_url.clone();
                link_row = link_row.child(
                    trade_link_btn(("pb-nocraft-url", idx), "No-Craft ↗", BLUE, 0x121c26, 0x2f5373)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            match crate::build_worker::open_url_in_browser(&url) {
                                Ok(()) => this.show_toast("Opened No-Craft Trade2 baseline", BLUE),
                                Err(e) => this.show_toast(format!("Failed to open link: {e}"), RED_BRIGHT),
                            }
                            cx.notify();
                        })),
                );
            }
            card = card.child(link_row);
        }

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

// ----------------------------------------------------------------------------- Ange Sales View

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

fn ange_kpi_card(title: &str, headline: &str, sub: &str, accent: u32) -> Div {
    poe_card()
        .flex_1()
        .min_w(px(180.0))
        .py(px(12.0))
        .px(px(14.0))
        .flex()
        .flex_col()
        .gap(px(3.0))
        .child(
            div()
                .text_size(px(11.0))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(rgb(MUTED))
                .child(title.to_string()),
        )
        .child(
            div()
                .font_family("Georgia")
                .text_size(px(21.0))
                .font_weight(FontWeight::BOLD)
                .text_color(rgb(accent))
                .truncate()
                .child(headline.to_string()),
        )
        .child(
            div()
                .text_size(px(11.5))
                .text_color(rgb(TEXT_SOFT))
                .truncate()
                .child(sub.to_string()),
        )
}

fn render_ange_sales_row(idx: usize, sale: &AngeSale) -> Div {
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
    let price_sub = if sale.price_currency.eq_ignore_ascii_case("divine") || sale.price_div <= 0.0 {
        String::new()
    } else {
        format!("({:.2}d)", sale.price_div)
    };

    let mods_line = if sale.mods.is_empty() {
        "—".to_string()
    } else {
        sale.mods
            .iter()
            .take(3)
            .cloned()
            .collect::<Vec<_>>()
            .join(" · ")
    };

    let row_bg = if idx.is_multiple_of(2) {
        0x14110d
    } else {
        0x110e0b
    };

    div()
        .w_full()
        .px(px(12.0))
        .py(px(8.0))
        .bg(rgb(row_bg))
        .border_b_1()
        .border_color(rgba(0x32291e66))
        .flex()
        .items_center()
        .gap(px(12.0))
        .child(
            div()
                .w(px(116.0))
                .flex_shrink_0()
                .font_family("Consolas")
                .text_size(px(11.0))
                .text_color(rgb(MUTED))
                .truncate()
                .child(time_str),
        )
        .child(
            div()
                .w(px(230.0))
                .flex_shrink_0()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(px(1.0))
                .child(
                    div()
                        .font_family("Georgia")
                        .text_size(px(12.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgb(GOLD_HI))
                        .truncate()
                        .child(title),
                )
                .when(!sub_base.is_empty(), |d| {
                    d.child(
                        div()
                            .text_size(px(10.5))
                            .text_color(rgb(MUTED))
                            .truncate()
                            .child(sub_base),
                    )
                }),
        )
        .child(
            div().w(px(98.0)).flex_shrink_0().child(status_pill(
                &sale.slot_label,
                BLUE,
                0x131c24,
                0x29445c,
            )),
        )
        .child(
            div()
                .w(px(92.0))
                .flex_shrink_0()
                .flex()
                .flex_col()
                .items_end()
                .child(
                    div()
                        .font_family("Consolas")
                        .text_size(px(12.5))
                        .font_weight(FontWeight::BOLD)
                        .text_color(rgb(price_col))
                        .child(sale.price_label.clone()),
                )
                .when(!price_sub.is_empty(), |d| {
                    d.child(
                        div()
                            .font_family("Consolas")
                            .text_size(px(10.0))
                            .text_color(rgb(DIM))
                            .child(price_sub),
                    )
                }),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .text_size(px(11.5))
                .text_color(rgb(TEXT_SOFT))
                .truncate()
                .child(mods_line),
        )
}

fn render_ange_sales_view(app: &mut LedgerApp, cx: &mut Context<LedgerApp>) -> Div {
    let ange_connected = app.snap.ange_connected;
    let ange_logging_in = app.snap.ange_logging_in;
    let ange_refreshing = app.snap.ange_refreshing;
    let snapshot = app.merchant_ui.ange_snapshot().cloned();

    let Some(snap) = snapshot else {
        let mut empty = poe_card()
            .py(px(34.0))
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
                        "No Ange Sales Loaded Yet"
                    } else {
                        "Connect PoE to View Live Ange Merchant Sales"
                    }),
            )
            .child(
                div()
                    .max_w(px(620.0))
                    .text_size(px(12.5))
                    .text_color(rgb(MUTED))
                    .child(if ange_connected {
                        "Click \"Refresh Sales\" to fetch your completed instant-buyout Merchant sales from pathofexile.com/api/trade2/history (cached for 5 minutes)."
                    } else {
                        "Click \"Sign in to PoE\" to open a dedicated, isolated browser popup (never touches your personal browser profile) and save your verified session into Windows Credential Manager."
                    }),
            );

        if ange_connected {
            empty = empty.child(
                poe_primary_btn(
                    "ange-empty-refresh",
                    if ange_refreshing {
                        "Refreshing..."
                    } else {
                        "Refresh Sales"
                    },
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    if this.snap.ange_refreshing {
                        return;
                    }
                    let _ = this
                        .cmd_tx
                        .send(WebCmd::RefreshAngeSales { force: true });
                    this.show_toast("Refreshing live Ange Merchant sales...", GOLD);
                    cx.notify();
                })),
            );
        } else if ange_logging_in {
            empty = empty.child(status_pill(
                "Waiting for sign-in...",
                AMBER,
                0x241d10,
                0x664e22,
            ));
        } else {
            empty = empty.child(
                poe_primary_btn("ange-empty-signin", "Sign in to PoE").on_click(cx.listener(
                    |this, _, _, cx| {
                        if this.snap.ange_logging_in {
                            return;
                        }
                        let _ = this.cmd_tx.send(WebCmd::AngeLogin);
                        this.show_toast("Opening isolated PoE sign-in window...", GOLD);
                        cx.notify();
                    },
                )),
            );
        }

        return empty;
    };

    let summary = snap.summarize(Utc::now());
    let top_slot_title = summary
        .top_slot()
        .map(|(s, _, _)| s.clone())
        .unwrap_or_else(|| "—".to_string());
    let top_slot_sub = summary
        .top_slot()
        .map(|(_, cnt, div_val)| format!("{} · {} sale{}", fmt_ange_div(*div_val), cnt, if *cnt == 1 { "" } else { "s" }))
        .unwrap_or_else(|| "No sales yet".to_string());

    let kpi_strip = div()
        .flex()
        .flex_wrap()
        .gap(px(12.0))
        .child(ange_kpi_card(
            "Today",
            &fmt_ange_div(summary.today_div),
            &format!(
                "{} sale{}",
                summary.today_count,
                if summary.today_count == 1 { "" } else { "s" }
            ),
            GREEN,
        ))
        .child(ange_kpi_card(
            "Last 24h",
            &fmt_ange_div(summary.h24_div),
            &format!(
                "{} sale{}",
                summary.h24_count,
                if summary.h24_count == 1 { "" } else { "s" }
            ),
            GOLD_HI,
        ))
        .child(ange_kpi_card(
            "Total Loaded",
            &fmt_ange_div(summary.total_div),
            &format!(
                "{} sale{}",
                summary.total_count,
                if summary.total_count == 1 { "" } else { "s" }
            ),
            GOLD,
        ))
        .child(ange_kpi_card(
            "Top Slot",
            &top_slot_title,
            &top_slot_sub,
            BLUE,
        ));

    let mut root = div().flex().flex_col().gap(px(14.0)).child(kpi_strip);

    if !summary.by_slot.is_empty() {
        let mut slot_chips = div().flex().flex_wrap().items_center().gap(px(6.0));
        for (slot, cnt, div_val) in summary.by_slot.iter().take(10) {
            slot_chips = slot_chips.child(status_pill(
                &format!("{slot} · {} ({cnt})", fmt_ange_div(*div_val)),
                TEXT_SOFT,
                0x171410,
                0x362b1f,
            ));
        }
        root = root.child(
            poe_card()
                .py(px(10.0))
                .px(px(14.0))
                .flex()
                .flex_col()
                .gap(px(8.0))
                .child(card_heading("Revenue by Slot"))
                .child(slot_chips),
        );
    }

    let table_header = div()
        .w_full()
        .px(px(12.0))
        .py(px(8.0))
        .bg(rgb(RECESS_BG))
        .border_b_1()
        .border_color(rgb(BORDER))
        .flex()
        .items_center()
        .gap(px(12.0))
        .text_size(px(10.5))
        .font_weight(FontWeight::BOLD)
        .text_color(rgb(GOLD))
        .child(div().w(px(116.0)).flex_shrink_0().child("TIME"))
        .child(div().w(px(230.0)).flex_shrink_0().child("ITEM NAME + BASE"))
        .child(div().w(px(98.0)).flex_shrink_0().child("SLOT"))
        .child(
            div()
                .w(px(92.0))
                .flex_shrink_0()
                .flex()
                .justify_end()
                .child("PRICE"),
        )
        .child(div().flex_1().child("KEY MODS"));

    let mut rows_col = div().flex().flex_col();
    if snap.sales.is_empty() {
        rows_col = rows_col.child(
            div()
                .py(px(24.0))
                .px(px(16.0))
                .text_size(px(12.5))
                .text_color(rgb(MUTED))
                .child("No completed Ange Merchant sales returned for this league yet."),
        );
    } else {
        for (idx, sale) in snap.sales.iter().enumerate() {
            rows_col = rows_col.child(render_ange_sales_row(idx, sale));
        }
    }

    let table_card = poe_card()
        .p(px(0.0))
        .overflow_hidden()
        .flex()
        .flex_col()
        .child(
            div()
                .px(px(14.0))
                .py(px(10.0))
                .flex()
                .items_center()
                .justify_between()
                .border_b_1()
                .border_color(rgb(BORDER))
                .child(card_heading(&format!(
                    "Completed Ange Merchant Sales ({})",
                    snap.sales.len()
                )))
                .child(
                    div()
                        .text_size(px(11.0))
                        .text_color(rgb(MUTED))
                        .child(format!(
                            "{} · 1d = {:.0}ex / {:.1}c",
                            snap.league, snap.ex_per_div, snap.chaos_per_div
                        )),
                ),
        )
        .child(table_header)
        .child(
            div()
                .id("ange-sales-scroll")
                .max_h(px(540.0))
                .overflow_y_scroll()
                .child(rows_col),
        );

    root.child(table_card)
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
        .text_size(px(11.5))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(rgb(fg))
        .hover(move |s| s.border_color(rgb(GOLD_HI)).text_color(rgb(GOLD_HI)))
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
    use poe2_merchant::{CraftPlaybook, league_dir_under};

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
        let pb = CraftPlaybook::parse_json(wrapped).expect("wrapped parse");
        assert_eq!(pb.updated_utc, "2026-12-18T06:00:00Z");
        assert_eq!(pb.strategies.len(), 2);
        assert_eq!(pb.strategies[0].title, "2S ES Boots");
        assert_eq!(pb.strategies[0].roi_pct, "+297% ROI");
        assert_eq!(pb.strategies[1].title, "Mid Wand Trap");
        assert_eq!(pb.strategies[1].roi_pct, "-30%");
        assert_eq!(pb.strategies[1].pitfalls, "Oversupplied");

        let bare = r#"[{"name":"Simple","verdict":"GO","ev_div":2.5}]"#;
        let pb2 = CraftPlaybook::parse_json(bare).expect("bare parse");
        assert!(pb2.updated_utc.is_empty());
        assert_eq!(pb2.strategies.len(), 1);
        assert_eq!(pb2.strategies[0].title, "Simple");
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
        assert!(ui.toggle_done_local("item-1"));
        assert!(
            ui.sheet()
                .unwrap()
                .done_ids
                .contains(&"item-1".to_string())
        );
        assert!(!ui.toggle_done_local("item-1"));

        // Bumping refresh_seq forces immediate auto-reload even when force == false
        let updated = serde_json::json!({
            "at_utc": "2026-12-18T12:00:00Z",
            "items": [{
                "id": "item-2",
                "name": "Storm Stride",
                "base": "Sekhema Sandals",
                "tab": "Boots",
                "x": 2, "y": 0, "w": 2, "h": 2,
                "current_price": "8d",
                "new_price": "7d",
                "action": "CUT"
            }],
            "done_ids": []
        });
        std::fs::write(lg_dir.join("reprice_sheet.json"), updated.to_string()).unwrap();
        ui.ensure_loaded(&tmp, "Test League", 1, false);
        assert_eq!(ui.sheet().unwrap().items[0].id, "item-2");

        // AngeSalesCache reloads immediately when ange_seq bumps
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
}
