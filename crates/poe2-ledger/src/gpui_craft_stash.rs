//! Fast-Sweep Visual GPUI (`gpui 0.2.2`) Craft Stash (Wisdom Tabs) sub-view for `PoE2 Crafting Bench`.
//!
//! Backed by `poe2_merchant::CraftStashCache` (`craft_stash_config.json`, `craft_stash_sheet.json`,
//! `craft_stash_done.json`) with mtime caching so idle rendering does zero disk I/O.
//!
//! Features:
//! - **"Scan Wisdom Tabs"** button triggering background Trade2 + Craft Solver refresh
//! - Configured account & Wisdom price status pill (or setup hint if unconfigured)
//! - Tab pills with live `C: N · S: N · J: N` counts
//! - Fast-Sweep Filter Chips: `All` | `Junk Sweep` | `Craft` | `Transmute/Aug` | `Essence` |
//!   `Exalt/Omen` | `Desecrate` | `Sell As-Is` (non-matching tiles dim to 20% opacity!)
//! - 1-click **"Mark All Junk Done"** per tab (atomic `craft_stash_done.json`)
//! - 12×12 / 24×24 visual PoE2 grid canvas (red `JUNK`, gold/emerald `CRAFT` + short orb tag + `+EV`,
//!   cool blue `SELL` + price)
//! - Right-side Tile Inspector with **"Open in Craft Lab"** and **"Mark Done"** toggle.

#![cfg(windows)]

use crate::gpui_app::{ActiveTab, LedgerApp};
use crate::web::WebCmd;
use gpui::{
    BoxShadow, Context, Div, ElementId, FontWeight, SharedString, Stateful, div, linear_color_stop,
    linear_gradient, point, prelude::*, px, rgb, rgba,
};
use poe2_core::craft_stash::{format_compact_signed, format_compact_val};
use poe2_merchant::{
    CraftStashCache, CraftStashConfig, CraftStashItem, CraftStashSheet, CraftStashSweepFilter,
    CraftVerdict, OrbBucket, craft_stash_config_path,
};
use std::collections::HashSet;
use std::path::Path;

// PoE2 Dark-Gold Palette (matching gpui_merchant.rs / gpui_app.rs)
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
const RED_BRIGHT: u32 = 0xff5e57;
const AMBER: u32 = 0xf0c850;
const BLUE: u32 = 0x66b8ff;

const GRID_CANVAS_PX: f32 = 552.0;

/// Client-side minimum expected value cutoff for crafting items in Craft Stash.
/// Default `TwoChaos` (`2c`) preserves exact solver verdicts; higher cutoffs
/// demote low-EV `CRAFT` items (`opt_ev_d < min_d && as_is_d < min_d`) to `JUNK`
/// in 0ms without re-scanning.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum MinCraftCutoff {
    #[default]
    TwoChaos,
    QuarterDiv,
    HalfDiv,
    OneDiv,
}

impl MinCraftCutoff {
    pub const ALL: [Self; 4] = [
        Self::TwoChaos,
        Self::QuarterDiv,
        Self::HalfDiv,
        Self::OneDiv,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::TwoChaos => "2c",
            Self::QuarterDiv => "0.25d",
            Self::HalfDiv => "0.5d",
            Self::OneDiv => "1.0d",
        }
    }

    pub fn min_ev_d(self) -> Option<f64> {
        match self {
            Self::TwoChaos => None,
            Self::QuarterDiv => Some(0.25),
            Self::HalfDiv => Some(0.50),
            Self::OneDiv => Some(1.00),
        }
    }
}

/// Compute the effective visual & sweep verdict for a Craft Stash item under `cutoff`.
/// When `cutoff` is above `2c`: any `CRAFT` item with `opt_ev_d < min_d` and `as_is_d < min_d`
/// is visually treated as `JUNK`; items with `as_is_d >= min_d` stay `SELL`.
pub fn effective_verdict(item: &CraftStashItem, cutoff: MinCraftCutoff) -> CraftVerdict {
    let Some(min_d) = cutoff.min_ev_d() else {
        return item.verdict;
    };
    match item.verdict {
        CraftVerdict::Craft => {
            if item.opt_ev_d >= min_d {
                CraftVerdict::Craft
            } else if item.as_is_d >= min_d {
                CraftVerdict::Sell
            } else {
                CraftVerdict::Junk
            }
        }
        CraftVerdict::Sell => CraftVerdict::Sell,
        CraftVerdict::Junk => CraftVerdict::Junk,
    }
}

/// Check whether `item` matches `filter` under the active client-side `cutoff`.
pub fn effective_matches_filter(
    filter: CraftStashSweepFilter,
    item: &CraftStashItem,
    cutoff: MinCraftCutoff,
) -> bool {
    let eff = effective_verdict(item, cutoff);
    match filter {
        CraftStashSweepFilter::All => true,
        CraftStashSweepFilter::JunkSweep => eff == CraftVerdict::Junk,
        CraftStashSweepFilter::Craft => eff == CraftVerdict::Craft,
        CraftStashSweepFilter::TransmuteAug => {
            eff == CraftVerdict::Craft && item.orb_bucket == OrbBucket::TransmuteAug
        }
        CraftStashSweepFilter::Essence => {
            eff == CraftVerdict::Craft && item.orb_bucket == OrbBucket::Essence
        }
        CraftStashSweepFilter::ExaltOmen => {
            eff == CraftVerdict::Craft && item.orb_bucket == OrbBucket::ExaltOmen
        }
        CraftStashSweepFilter::Desecrate => {
            eff == CraftVerdict::Craft && item.orb_bucket == OrbBucket::Desecrate
        }
        CraftStashSweepFilter::AnnulChaos => {
            eff == CraftVerdict::Craft && item.orb_bucket == OrbBucket::AnnulChaos
        }
        CraftStashSweepFilter::SellAsIs => eff == CraftVerdict::Sell,
    }
}

/// Compute `(pending_craft, pending_sell, pending_junk)` for a tab under `cutoff`.
pub fn effective_tab_pending_counts(
    sheet: &CraftStashSheet,
    tab: &str,
    cutoff: MinCraftCutoff,
) -> (usize, usize, usize) {
    let mut craft = 0usize;
    let mut sell = 0usize;
    let mut junk = 0usize;
    for it in sheet.items.iter().filter(|i| i.tab == tab) {
        if sheet.done_ids.contains(&it.id) {
            continue;
        }
        match effective_verdict(it, cutoff) {
            CraftVerdict::Craft => craft += 1,
            CraftVerdict::Sell => sell += 1,
            CraftVerdict::Junk => junk += 1,
        }
    }
    (craft, sell, junk)
}

/// Return all undone item IDs in `items` whose effective verdict under `cutoff` is `JUNK`.
pub fn effective_undone_junk_ids(
    items: &[CraftStashItem],
    done_set: &HashSet<String>,
    cutoff: MinCraftCutoff,
) -> Vec<String> {
    items
        .iter()
        .filter(|it| !done_set.contains(&it.id) && effective_verdict(it, cutoff) == CraftVerdict::Junk)
        .map(|it| it.id.clone())
        .collect()
}

#[derive(Debug, Default)]
pub struct CraftStashUiState {
    pub selected_tab: Option<String>,
    pub selected_item_id: Option<String>,
    pub sweep_filter: CraftStashSweepFilter,
    pub min_craft_cutoff: MinCraftCutoff,
    last_seen_scan_seq: u64,
    cache: CraftStashCache,
}

impl CraftStashUiState {
    pub fn ensure_loaded(&mut self, state_dir: &Path, league: &str, scan_seq: u64, force: bool) {
        let seq_changed = scan_seq != self.last_seen_scan_seq;
        if seq_changed {
            self.last_seen_scan_seq = scan_seq;
        }
        let status = self
            .cache
            .ensure_loaded(state_dir, league, force || seq_changed);
        if status.league_changed {
            self.selected_tab = None;
            self.selected_item_id = None;
        }
        if status.league_changed || status.sheet_reloaded || status.done_reloaded {
            self.reconcile_selection();
        }
    }

    /// Reconcile `selected_tab` and `selected_item_id` against the currently loaded sheet so a
    /// removed/renamed Wisdom tab never leaves the Craft Stash grid blank.
    pub fn reconcile_selection(&mut self) {
        let Some(sheet) = self.cache.sheet() else {
            self.selected_tab = None;
            self.selected_item_id = None;
            return;
        };
        let tabs = sheet.ordered_tabs();
        if tabs.is_empty() {
            self.selected_tab = None;
            self.selected_item_id = None;
            return;
        }
        let valid_tab = self
            .selected_tab
            .as_ref()
            .is_some_and(|t| tabs.iter().any(|x| x == t));
        if !valid_tab {
            self.selected_tab = Some(tabs[0].clone());
            self.selected_item_id = None;
            return;
        }
        if let Some(ref tab) = self.selected_tab
            && let Some(ref item_id) = self.selected_item_id
            && !sheet
                .items
                .iter()
                .any(|it| it.tab == *tab && it.id == *item_id)
        {
            self.selected_item_id = None;
        }
    }

    pub fn config(&self) -> Option<&CraftStashConfig> {
        self.cache.config()
    }

    pub fn sheet(&self) -> Option<&CraftStashSheet> {
        self.cache.sheet()
    }

    pub fn pending_count(&self) -> usize {
        self.cache
            .sheet()
            .map(CraftStashSheet::pending_count)
            .unwrap_or(0)
    }

    pub fn toggle_done_local(&mut self, id: &str) -> bool {
        self.cache.toggle_done_local(id)
    }

    pub fn mark_batch_done_local(&mut self, ids: &[String]) -> usize {
        self.cache.mark_batch_done_local(ids)
    }
}

pub(crate) fn render_craft_stash_view(app: &mut LedgerApp, cx: &mut Context<LedgerApp>) -> Div {
    let state_dir = app.state_dir.clone();
    let league = app.snap.league.clone();
    let scan_seq = app.snap.craft_stash_seq;
    app.merchant_ui
        .craft_stash
        .ensure_loaded(&state_dir, &league, scan_seq, false);

    let scanning = app.snap.craft_stash_scanning;
    let scan_status = app.snap.craft_stash_status.clone();
    let cfg = app.merchant_ui.craft_stash.config().cloned();
    let cfg_path_hint = craft_stash_config_path(&state_dir, &league);

    // Top control bar: Scan Wisdom Tabs button + configured account/prices status pill + scan status
    let acct_pill = match &cfg {
        Some(c) if c.is_configured() => status_pill(
            &format!("{} · {}", c.account, c.prices_summary()),
            GOLD_HI,
            0x201a11,
            0x5c4a2e,
        ),
        _ => status_pill(
            &format!("Account not configured — set {}", cfg_path_hint.display()),
            AMBER,
            0x241d10,
            0x664e22,
        ),
    };

    let scan_btn_label = if scanning {
        "Refreshing Stash..."
    } else {
        "Refresh Stash"
    };

    let controls_bar = poe_card()
        .py(px(12.0))
        .px(px(16.0))
        .flex()
        .flex_wrap()
        .items_center()
        .justify_between()
        .gap(px(10.0))
        .child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap(px(10.0))
                .child(
                    poe_primary_btn("cs-scan-btn", scan_btn_label).on_click(cx.listener(
                        move |this, _, _, cx| {
                            if this.snap.craft_stash_scanning {
                                return;
                            }
                            let msg = "Refreshing Craft Stash...".to_string();
                            this.snap.craft_stash_scanning = true;
                            this.snap.craft_stash_status = Some(msg.clone());
                            if let Ok(mut guard) = this.snap_shared.lock() {
                                guard.craft_stash_scanning = true;
                                guard.craft_stash_status = Some(msg);
                            }
                            let _ = this.cmd_tx.send(WebCmd::ScanCraftStash { force: false });
                            this.show_toast(
                                "Refreshing Craft Stash (Wisdom tabs) via Trade2 + Craft Solver...",
                                GOLD,
                            );
                            cx.notify();
                        },
                    )),
                )
                .child(
                    poe_btn("cs-force-rescan-btn")
                        .child(if scanning { "Scanning..." } else { "Force Rescan" })
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if this.snap.craft_stash_scanning {
                                return;
                            }
                            let msg = "Force rescanning Craft Stash...".to_string();
                            this.snap.craft_stash_scanning = true;
                            this.snap.craft_stash_status = Some(msg.clone());
                            if let Ok(mut guard) = this.snap_shared.lock() {
                                guard.craft_stash_scanning = true;
                                guard.craft_stash_status = Some(msg);
                            }
                            let _ = this.cmd_tx.send(WebCmd::ScanCraftStash { force: true });
                            this.show_toast(
                                "Force rescanning Craft Stash (bypassing listing cache)...",
                                AMBER,
                            );
                            cx.notify();
                        })),
                )
                .child(acct_pill),
        )
        .child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap(px(8.0))
                .when_some(scan_status, |d, st| {
                    let is_err = st.to_ascii_lowercase().contains("failed")
                        || st.to_ascii_lowercase().contains("error")
                        || st.to_ascii_lowercase().contains("not configured");
                    let (fg, bg, bdr) = if is_err {
                        (RED_BRIGHT, 0x261414, 0x6e2a28)
                    } else {
                        (GREEN, 0x132417, 0x2c663a)
                    };
                    d.child(status_pill(&st, fg, bg, bdr))
                })
                .child(status_pill(
                    "In-Game HUD: F7 next · Esc clear",
                    MUTED,
                    0x171410,
                    0x2e251a,
                )),
        );

    let Some(sheet) = app.merchant_ui.craft_stash.sheet().cloned() else {
        return div()
            .flex()
            .flex_col()
            .gap(px(14.0))
            .child(controls_bar)
            .child(
                poe_card()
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
                            .child("No Craft Stash (Wisdom) Sheet Yet"),
                    )
                    .child(
                        div()
                            .max_w(px(640.0))
                            .text_size(px(12.5))
                            .text_color(rgb(MUTED))
                            .child("Price your crafting tabs at 997 / 998 / 999 Scrolls of Wisdom, configure your account in craft_stash_config.json, and click \"Scan Wisdom Tabs\" (or run `pcb craft-stash --refresh`) to triage every item into CRAFT, SELL, and JUNK with 1-click sweeps and live F7 in-game overlays."),
                    ),
            );
    };

    let tabs = sheet.ordered_tabs();
    if tabs.is_empty() {
        return div()
            .flex()
            .flex_col()
            .gap(px(14.0))
            .child(controls_bar)
            .child(
                poe_card().p(px(24.0)).child(
                    div()
                        .text_size(px(13.0))
                        .text_color(rgb(MUTED))
                        .child("craft_stash_sheet.json contains no scanned items. Click \"Scan Wisdom Tabs\" to refresh."),
                ),
            );
    }

    let active_tab = match app.merchant_ui.craft_stash.selected_tab.as_ref() {
        Some(t) if tabs.iter().any(|x| x == t) => t.clone(),
        _ => {
            let first = tabs[0].clone();
            app.merchant_ui.craft_stash.selected_tab = Some(first.clone());
            first
        }
    };

    let cpd = sheet.effective_cpd();
    let done_set: HashSet<String> = sheet.done_ids.clone();
    let grid_dim = sheet.grid_dim_for_tab(&active_tab);
    let sweep_filter = app.merchant_ui.craft_stash.sweep_filter;
    let min_cutoff = app.merchant_ui.craft_stash.min_craft_cutoff;

    let tab_items: Vec<CraftStashItem> = sheet
        .items_for_tab(&active_tab)
        .into_iter()
        .cloned()
        .collect();

    let selected_item = sheet
        .select_default_item(
            &active_tab,
            app.merchant_ui.craft_stash.selected_item_id.as_deref(),
        )
        .cloned();
    let selected_id = selected_item.as_ref().map(|it| it.id.clone());

    // Tab pills with live `C: N · S: N · J: N` counts
    let mut tab_pills = div().flex().flex_wrap().items_center().gap(px(6.0));
    for (ti, tab_name) in tabs.iter().enumerate() {
        let (pending_craft, pending_sell, pending_junk) =
            effective_tab_pending_counts(&sheet, tab_name, min_cutoff);
        let is_active = tab_name == &active_tab;
        let tab_clone = tab_name.clone();
        tab_pills = tab_pills.child(
            div()
                .id(("cs-tab-pill", ti))
                .px(px(11.0))
                .py(px(5.5))
                .rounded(px(4.0))
                .cursor_pointer()
                .border_1()
                .flex()
                .items_center()
                .gap(px(8.0))
                .bg(if is_active {
                    rgb(GOLD_DARK)
                } else {
                    rgb(0x14110d)
                })
                .border_color(rgb(if is_active { GOLD } else { BORDER }))
                .hover(|s| s.border_color(rgb(GOLD)))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.merchant_ui.craft_stash.selected_tab = Some(tab_clone.clone());
                    this.merchant_ui.craft_stash.selected_item_id = None;
                    cx.notify();
                }))
                .child(
                    div()
                        .text_size(px(12.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgb(if is_active { GOLD_HI } else { TEXT_SOFT }))
                        .child(tab_name.clone()),
                )
                .child(
                    div()
                        .font_family("Consolas")
                        .text_size(px(10.5))
                        .flex()
                        .items_center()
                        .gap(px(4.0))
                        .child(
                            div()
                                .text_color(rgb(AMBER))
                                .child(format!("C:{pending_craft}")),
                        )
                        .child(div().text_color(rgb(DIM)).child("·"))
                        .child(
                            div()
                                .text_color(rgb(BLUE))
                                .child(format!("S:{pending_sell}")),
                        )
                        .child(div().text_color(rgb(DIM)).child("·"))
                        .child(
                            div()
                                .text_color(rgb(RED_BRIGHT))
                                .child(format!("J:{pending_junk}")),
                        ),
                ),
        );
    }

    // Fast-Sweep Filter Chips + Min Craft EV Cutoff Pill + 1-click "Mark All Junk Done" button
    let count_undone = |f: CraftStashSweepFilter| -> usize {
        tab_items
            .iter()
            .filter(|it| !done_set.contains(&it.id) && effective_matches_filter(f, it, min_cutoff))
            .count()
    };
    let undone_junk_ids = effective_undone_junk_ids(&tab_items, &done_set, min_cutoff);
    let undone_junk_cnt = undone_junk_ids.len();

    let sweep_chips: &[(CraftStashSweepFilter, &str, &str, u32)] = &[
        (CraftStashSweepFilter::All, "cs-f-all", "All", TEXT_SOFT),
        (
            CraftStashSweepFilter::JunkSweep,
            "cs-f-junk",
            "Junk Sweep",
            RED_BRIGHT,
        ),
        (CraftStashSweepFilter::Craft, "cs-f-craft", "Craft", AMBER),
        (
            CraftStashSweepFilter::TransmuteAug,
            "cs-f-trns",
            "Transmute/Aug",
            GOLD_HI,
        ),
        (
            CraftStashSweepFilter::Essence,
            "cs-f-ess",
            "Essence",
            0xd59bff,
        ),
        (
            CraftStashSweepFilter::ExaltOmen,
            "cs-f-exalt",
            "Exalt/Omen",
            GREEN,
        ),
        (
            CraftStashSweepFilter::Desecrate,
            "cs-f-desec",
            "Desecrate",
            0x5eead4,
        ),
        (
            CraftStashSweepFilter::SellAsIs,
            "cs-f-sell",
            "Sell As-Is",
            BLUE,
        ),
    ];

    let mut chip_row = div().flex().flex_wrap().items_center().gap(px(6.0));
    for &(flt, cid, label, accent) in sweep_chips {
        let active = sweep_filter == flt;
        let cnt = count_undone(flt);
        chip_row = chip_row.child(
            div()
                .id(cid)
                .px(px(9.5))
                .py(px(4.0))
                .rounded(px(4.0))
                .cursor_pointer()
                .border_1()
                .bg(if active {
                    rgba((accent << 8) | 0x26)
                } else {
                    rgb(0x14110d)
                })
                .border_color(if active { rgb(accent) } else { rgb(BORDER) })
                .hover(move |s| s.border_color(rgb(accent)))
                .flex()
                .items_center()
                .gap(px(5.0))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.merchant_ui.craft_stash.sweep_filter = flt;
                    cx.notify();
                }))
                .child(
                    div()
                        .text_size(px(11.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgb(if active { accent } else { TEXT_SOFT }))
                        .child(label),
                )
                .child(
                    div()
                        .font_family("Consolas")
                        .text_size(px(10.5))
                        .text_color(rgb(if active { TEXT } else { MUTED }))
                        .child(format!("{cnt}")),
                ),
        );
    }

    let mut min_craft_pills = div()
        .flex()
        .items_center()
        .gap(px(2.0))
        .p(px(2.0))
        .rounded(px(4.0))
        .bg(rgb(RECESS_BG))
        .border_1()
        .border_color(rgb(BORDER));
    for (ci, opt) in MinCraftCutoff::ALL.iter().copied().enumerate() {
        let active = min_cutoff == opt;
        let active_col = if opt.min_ev_d().is_some() {
            AMBER
        } else {
            GOLD_HI
        };
        min_craft_pills = min_craft_pills.child(
            div()
                .id(("cs-min-ev", ci))
                .px(px(7.5))
                .py(px(3.0))
                .rounded(px(3.0))
                .cursor_pointer()
                .font_family("Consolas")
                .text_size(px(11.0))
                .font_weight(if active {
                    FontWeight::BOLD
                } else {
                    FontWeight::MEDIUM
                })
                .bg(if active {
                    rgba((active_col << 8) | 0x26)
                } else {
                    rgba(0x00000000)
                })
                .border_1()
                .border_color(if active {
                    rgb(active_col)
                } else {
                    rgba(0x00000000)
                })
                .text_color(rgb(if active { active_col } else { MUTED }))
                .hover(move |s| s.text_color(rgb(GOLD_HI)))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.merchant_ui.craft_stash.min_craft_cutoff = opt;
                    cx.notify();
                }))
                .child(opt.label()),
        );
    }

    let min_craft_bar = div()
        .flex()
        .items_center()
        .gap(px(6.0))
        .child(
            div()
                .text_size(px(11.0))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(rgb(MUTED))
                .child("Min Craft:"),
        )
        .child(min_craft_pills);

    let junk_ids_click = undone_junk_ids.clone();
    let mark_junk_btn = div()
        .id("cs-mark-all-junk")
        .px(px(11.0))
        .py(px(5.0))
        .rounded(px(4.0))
        .cursor_pointer()
        .bg(if undone_junk_cnt > 0 {
            rgba(0xff5e5726)
        } else {
            rgb(0x171410)
        })
        .border_1()
        .border_color(rgb(if undone_junk_cnt > 0 {
            RED_BRIGHT
        } else {
            BORDER
        }))
        .text_size(px(11.5))
        .font_weight(FontWeight::BOLD)
        .text_color(rgb(if undone_junk_cnt > 0 {
            RED_BRIGHT
        } else {
            DIM
        }))
        .hover(|s| s.border_color(rgb(GOLD_HI)))
        .on_click(cx.listener(move |this, _, _, cx| {
            if junk_ids_click.is_empty() {
                this.show_toast("No pending Junk items left in this tab", MUTED);
                return;
            }
            let n = this
                .merchant_ui
                .craft_stash
                .mark_batch_done_local(&junk_ids_click);
            let _ = this.cmd_tx.send(WebCmd::MarkCraftStashBatchDone {
                ids: junk_ids_click.clone(),
            });
            this.show_toast(format!("Marked {n} Junk items done (saved)"), GREEN);
            cx.notify();
        }))
        .child(format!("✓ Mark All Junk Done ({undone_junk_cnt})"));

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
        let is_done = done_set.contains(&it.id);
        let is_sel = selected_id.as_deref() == Some(it.id.as_str());
        let matches_sweep = effective_matches_filter(sweep_filter, it, min_cutoff);
        let dimmed = sweep_filter.is_filtered() && (!matches_sweep || is_done);
        let eff_verdict = effective_verdict(it, min_cutoff);

        let (tile_x, tile_y, tile_w, tile_h) =
            it.tile_rect_in_canvas(GRID_CANVAS_PX, grid_dim, 1.5, 16.0);

        let (bg_col, bdr_col, accent_col, primary_lbl, sub_lbl) = if is_done {
            (
                rgba(0x1f2b1f77),
                rgb(0x38573b),
                DIM,
                "✓".to_string(),
                None,
            )
        } else {
            match eff_verdict {
                CraftVerdict::Junk => (
                    rgba(0xe848483c),
                    rgb(RED_BRIGHT),
                    RED_BRIGHT,
                    "JUNK".to_string(),
                    None,
                ),
                CraftVerdict::Craft => {
                    let hi = it.net_gain_d >= 1.0;
                    let col = if hi { GREEN } else { AMBER };
                    let bg = if hi {
                        rgba(0x4df2732b)
                    } else {
                        rgba(0xf0c8502e)
                    };
                    let tag = if it.short_tag.is_empty() {
                        "CRAFT".to_string()
                    } else {
                        it.short_tag.clone()
                    };
                    (
                        bg,
                        rgb(col),
                        col,
                        tag,
                        Some(format_compact_signed(it.net_gain_d, cpd)),
                    )
                }
                CraftVerdict::Sell => (
                    rgba(0x66b8ff28),
                    rgb(BLUE),
                    BLUE,
                    poe2_merchant::format_listable_price(it.as_is_d, cpd),
                    Some("SELL".to_string()),
                ),
            }
        };

        let show_sub = sub_lbl.is_some() && tile_h >= 34.0;
        let show_name = tile_w >= 72.0 && tile_h >= 66.0;
        let item_id_click = it.id.clone();

        let mut tile = div()
            .id(("cs-tile", idx))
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
            .when(dimmed && !is_sel, |d| d.opacity(0.20))
            .hover(|s| s.border_color(rgb(GOLD_HI)))
            .on_click(cx.listener(move |this, _, _, cx| {
                this.merchant_ui.craft_stash.selected_item_id = Some(item_id_click.clone());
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

        tile = tile.child(
            div()
                .font_family("Consolas")
                .text_size(px(if grid_dim > 12 {
                    8.5
                } else if tile_w < 54.0 {
                    9.5
                } else {
                    11.5
                }))
                .font_weight(FontWeight::BOLD)
                .text_color(rgb(accent_col))
                .truncate()
                .child(primary_lbl),
        );

        if show_sub && let Some(sub) = sub_lbl {
            tile = tile.child(
                div()
                    .font_family("Consolas")
                    .text_size(px(if grid_dim > 12 { 8.0 } else { 10.0 }))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(rgb(TEXT))
                    .truncate()
                    .child(sub),
            );
        }

        if show_name {
            tile = tile.child(
                div()
                    .w_full()
                    .text_size(px(9.0))
                    .text_color(rgb(if is_done { DIM } else { MUTED }))
                    .truncate()
                    .child(it.display_label()),
            );
        }

        grid_canvas = grid_canvas.child(tile);
    }

    let inspector_card =
        render_craft_stash_inspector(selected_item.as_ref(), &done_set, min_cutoff, cpd, cx);
    let queue_card = render_sweep_queue(
        &tab_items,
        selected_id.as_deref(),
        &done_set,
        sweep_filter,
        min_cutoff,
        cpd,
        cx,
    );

    div()
        .flex()
        .flex_col()
        .gap(px(14.0))
        .child(controls_bar)
        .child(
            poe_card()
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
                        .gap(px(8.0))
                        .child(card_heading("Wisdom Craft Tabs"))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(10.0))
                                .text_size(px(11.0))
                                .child(legend_chip("CRAFT (+EV)", AMBER))
                                .child(legend_chip("CRAFT (>=1d)", GREEN))
                                .child(legend_chip("SELL", BLUE))
                                .child(legend_chip("JUNK", RED_BRIGHT))
                                .child(legend_chip("DONE", 0x5c8a60)),
                        ),
                )
                .child(tab_pills)
                .child(
                    div()
                        .pt(px(6.0))
                        .border_t_1()
                        .border_color(rgb(BORDER))
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .justify_between()
                        .gap(px(8.0))
                        .child(chip_row)
                        .child(
                            div()
                                .flex()
                                .flex_wrap()
                                .items_center()
                                .gap(px(8.0))
                                .child(min_craft_bar)
                                .child(mark_junk_btn),
                        ),
                ),
        )
        .child(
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
                                        .child(format!(
                                            "Tab \"{active_tab}\" ({grid_dim}×{grid_dim})"
                                        )),
                                )
                                .child(
                                    div()
                                        .text_size(px(11.5))
                                        .text_color(rgb(MUTED))
                                        .child(format!("{} items · F7 HUD overlay", tab_items.len())),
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
        )
}

fn extract_mod_preview(item_text: &str) -> Vec<String> {
    let mut mods = Vec::new();
    let sections: Vec<&str> = item_text.split("--------").collect();
    if sections.len() < 2 {
        return mods;
    }
    for sec in sections.iter().skip(1) {
        for raw in sec.lines() {
            let ln = raw.trim();
            if ln.is_empty()
                || ln.starts_with("Item Level:")
                || ln.starts_with("Quality:")
                || ln.starts_with("Sockets:")
                || ln.starts_with("Energy Shield:")
                || ln.starts_with("Armour:")
                || ln.starts_with("Evasion Rating:")
                || ln.starts_with("Physical Damage:")
                || ln.starts_with("Elemental Damage:")
                || ln.starts_with("Chaos Damage:")
                || ln.starts_with("Critical Hit Chance:")
                || ln.starts_with("Attacks per Second:")
                || ln.starts_with("Spirit:")
                || ln.starts_with("Block chance:")
                || ln.starts_with("Requirements:")
                || ln.starts_with("Level:")
                || ln.starts_with("Str:")
                || ln.starts_with("Dex:")
                || ln.starts_with("Int:")
            {
                continue;
            }
            mods.push(ln.to_string());
        }
    }
    mods
}

fn render_craft_stash_inspector(
    item: Option<&CraftStashItem>,
    done_set: &HashSet<String>,
    cutoff: MinCraftCutoff,
    cpd: f64,
    cx: &mut Context<LedgerApp>,
) -> Div {
    let Some(it) = item else {
        return poe_card().p(px(16.0)).child(
            div()
                .text_size(px(12.5))
                .text_color(rgb(MUTED))
                .child("Click any tile on the Craft Stash grid to inspect its verdict, EV breakdown, and best crafting move."),
        );
    };

    let is_done = done_set.contains(&it.id);
    let eff_verdict = effective_verdict(it, cutoff);
    let demoted_by_cutoff = it.verdict == CraftVerdict::Craft && eff_verdict == CraftVerdict::Junk;
    let v_col = match eff_verdict {
        CraftVerdict::Junk => RED_BRIGHT,
        CraftVerdict::Sell => BLUE,
        CraftVerdict::Craft => {
            if it.net_gain_d >= 1.0 {
                GREEN
            } else {
                AMBER
            }
        }
    };

    let open_text = it.item_text.clone();
    let has_text = !open_text.trim().is_empty();
    let toggle_id = it.id.clone();
    let mods = extract_mod_preview(&it.item_text);

    let mut card = poe_card()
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
                        .gap(px(3.0))
                        .child(
                            div()
                                .font_family("Georgia")
                                .text_size(px(17.0))
                                .font_weight(FontWeight::BOLD)
                                .text_color(rgb(GOLD_HI))
                                .truncate()
                                .child(it.display_label()),
                        )
                        .child(
                            div()
                                .font_family("Consolas")
                                .text_size(px(11.0))
                                .text_color(rgb(MUTED))
                                .child(format!(
                                    "{} · i{} · {} · C{},R{} ({}×{})",
                                    it.rarity,
                                    it.ilvl,
                                    it.slot,
                                    it.x + 1,
                                    it.y + 1,
                                    it.w.max(1),
                                    it.h.max(1)
                                )),
                        ),
                )
                .child(
                    div()
                        .flex_shrink_0()
                        .flex()
                        .flex_col()
                        .items_end()
                        .gap(px(4.0))
                        .child(
                            div()
                                .px(px(8.0))
                                .py(px(3.0))
                                .rounded(px(4.0))
                                .bg(rgba((v_col << 8) | 0x26))
                                .border_1()
                                .border_color(rgb(v_col))
                                .text_size(px(11.0))
                                .font_weight(FontWeight::BOLD)
                                .text_color(rgb(v_col))
                                .child(if is_done {
                                    format!("{} · DONE", eff_verdict.as_str())
                                } else if demoted_by_cutoff {
                                    format!("JUNK (<{})", cutoff.label())
                                } else if eff_verdict == CraftVerdict::Sell
                                    && it.verdict == CraftVerdict::Craft
                                {
                                    "SELL · AS-IS".to_string()
                                } else {
                                    format!("{} · {}", eff_verdict.as_str(), it.short_tag)
                                }),
                        )
                        .child(status_pill(
                            it.orb_bucket.label(),
                            TEXT_SOFT,
                            0x171410,
                            BORDER,
                        )),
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
                .flex_wrap()
                .items_center()
                .justify_between()
                .gap(px(12.0))
                .child(metric_cell("As-Is", &format_compact_val(it.as_is_d, cpd), TEXT_SOFT))
                .child(metric_cell("Craft EV", &format_compact_val(it.opt_ev_d, cpd), GOLD_HI))
                .child(metric_cell(
                    "Net Gain",
                    &format_compact_signed(it.net_gain_d, cpd),
                    if it.net_gain_d > 0.05 { GREEN } else { MUTED },
                ))
                .child(metric_cell(
                    "Step Cost",
                    &format_compact_val(it.step_cost_d, cpd),
                    MUTED,
                )),
        )
        .child(
            div()
                .px(px(12.0))
                .py(px(8.0))
                .rounded(px(4.0))
                .bg(rgba((v_col << 8) | 0x16))
                .border_1()
                .border_color(rgba((v_col << 8) | 0x55))
                .flex()
                .flex_col()
                .gap(px(2.0))
                .child(
                    div()
                        .text_size(px(10.0))
                        .font_weight(FontWeight::BOLD)
                        .text_color(rgb(v_col))
                        .child("#1 BEST MOVE"),
                )
                .child(
                    div()
                        .text_size(px(13.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgb(TEXT))
                        .child(it.best_move.clone()),
                )
                .when(!it.summary_line.is_empty(), |d| {
                    d.child(
                        div()
                            .text_size(px(11.0))
                            .text_color(rgb(MUTED))
                            .child(it.summary_line.clone()),
                    )
                }),
        );

    if !mods.is_empty() {
        let mut mod_list = div()
            .px(px(10.0))
            .py(px(8.0))
            .rounded(px(4.0))
            .bg(rgb(RECESS_BG))
            .border_1()
            .border_color(rgb(BORDER))
            .flex()
            .flex_col()
            .gap(px(2.5));
        for m in mods.iter().take(10) {
            let col = if m.ends_with("(fractured)") {
                AMBER
            } else if m.ends_with("(desecrated)") {
                0x5eead4
            } else if m.ends_with("(implicit)") || m.ends_with("(rune)") {
                BLUE
            } else if m == "Corrupted" {
                RED_BRIGHT
            } else {
                TEXT_SOFT
            };
            mod_list = mod_list.child(
                div()
                    .text_size(px(11.0))
                    .text_color(rgb(col))
                    .child(m.clone()),
            );
        }
        card = card.child(mod_list);
    }

    card = card.child(
        div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(8.0))
            .when(has_text, |d| {
                d.child(
                    poe_primary_btn("cs-open-craft-lab", "Open in Craft Lab").on_click(
                        cx.listener(move |this, _, _, cx| {
                            this.active_tab = ActiveTab::CraftLab;
                            let _ = this.cmd_tx.send(WebCmd::SolveCraftText {
                                text: open_text.clone(),
                                depth: 3,
                            });
                            this.show_toast("Opened item in Craft Lab & solving...", GOLD);
                            cx.notify();
                        }),
                    ),
                )
            })
            .child(
                poe_btn("cs-toggle-done")
                    .child(if is_done {
                        "Undo Done"
                    } else {
                        "✓ Mark Done"
                    })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let now_done = this.merchant_ui.craft_stash.toggle_done_local(&toggle_id);
                        let _ = this.cmd_tx.send(WebCmd::ToggleCraftStashDone {
                            id: toggle_id.clone(),
                        });
                        this.show_toast(
                            if now_done {
                                "Marked Craft Stash tile done (saved)"
                            } else {
                                "Re-opened Craft Stash tile"
                            },
                            if now_done { GREEN } else { AMBER },
                        );
                        cx.notify();
                    })),
            ),
    );

    card
}

fn render_sweep_queue(
    tab_items: &[CraftStashItem],
    selected_id: Option<&str>,
    done_set: &HashSet<String>,
    filter: CraftStashSweepFilter,
    cutoff: MinCraftCutoff,
    cpd: f64,
    cx: &mut Context<LedgerApp>,
) -> Div {
    let mut list: Vec<&CraftStashItem> = tab_items
        .iter()
        .filter(|it| effective_matches_filter(filter, it, cutoff))
        .collect();
    list.sort_by(|a, b| {
        done_set
            .contains(&a.id)
            .cmp(&done_set.contains(&b.id))
            .then_with(|| b.net_gain_d.total_cmp(&a.net_gain_d))
            .then_with(|| a.y.cmp(&b.y))
            .then_with(|| a.x.cmp(&b.x))
    });

    let remaining = list.iter().filter(|it| !done_set.contains(&it.id)).count();

    let mut rows = div().flex().flex_col().gap(px(5.0));
    if list.is_empty() {
        rows = rows.child(
            div()
                .text_size(px(12.0))
                .text_color(rgb(MUTED))
                .child("No items match the active sweep filter in this tab."),
        );
    } else {
        for (idx, it) in list.iter().take(18).enumerate() {
            let is_done = done_set.contains(&it.id);
            let is_sel = selected_id == Some(it.id.as_str());
            let eff_verdict = effective_verdict(it, cutoff);
            let col = if is_done {
                DIM
            } else {
                match eff_verdict {
                    CraftVerdict::Junk => RED_BRIGHT,
                    CraftVerdict::Sell => BLUE,
                    CraftVerdict::Craft => {
                        if it.net_gain_d >= 1.0 {
                            GREEN
                        } else {
                            AMBER
                        }
                    }
                }
            };
            let right_val = match eff_verdict {
                CraftVerdict::Craft => format_compact_signed(it.net_gain_d, cpd),
                CraftVerdict::Sell => poe2_merchant::format_listable_price(it.as_is_d, cpd),
                CraftVerdict::Junk => "JUNK".to_string(),
            };
            let row_tag = if is_done {
                "✓".to_string()
            } else if eff_verdict == CraftVerdict::Junk {
                "JUNK".to_string()
            } else if eff_verdict == CraftVerdict::Sell && it.verdict == CraftVerdict::Craft {
                "SELL".to_string()
            } else {
                it.short_tag.clone()
            };
            let id_click = it.id.clone();

            rows = rows.child(
                div()
                    .id(("cs-q-row", idx))
                    .px(px(10.0))
                    .py(px(6.0))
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
                        this.merchant_ui.craft_stash.selected_item_id = Some(id_click.clone());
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
                                    .child(it.coord_compact()),
                            )
                            .child(
                                div()
                                    .font_family("Consolas")
                                    .text_size(px(10.5))
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(rgb(col))
                                    .child(row_tag),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .text_size(px(11.5))
                                    .text_color(rgb(if is_done { DIM } else { TEXT }))
                                    .truncate()
                                    .child(it.display_label()),
                            ),
                    )
                    .child(
                        div()
                            .flex_shrink_0()
                            .font_family("Consolas")
                            .text_size(px(11.0))
                            .font_weight(FontWeight::BOLD)
                            .text_color(rgb(col))
                            .child(right_val),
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
                .child(card_heading("Sweep Queue"))
                .child(
                    div()
                        .text_size(px(11.5))
                        .text_color(rgb(MUTED))
                        .child(format!("{remaining} remaining")),
                ),
        )
        .child(rows)
}

// ----------------------------------------------------------------------------- Local UI Helpers

fn metric_cell(label: &str, value: &str, val_col: u32) -> Div {
    div()
        .flex()
        .flex_col()
        .gap(px(1.5))
        .child(
            div()
                .text_size(px(10.0))
                .text_color(rgb(MUTED))
                .child(label.to_string()),
        )
        .child(
            div()
                .font_family("Consolas")
                .text_size(px(14.5))
                .font_weight(FontWeight::BOLD)
                .text_color(rgb(val_col))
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

// Keep OrbBucket referenced for future bucket-color styling without unused-import warnings.
const _: fn(OrbBucket) -> &'static str = OrbBucket::label;

#[cfg(test)]
mod tests {
    use super::*;

    fn mk_item(
        id: &str,
        verdict: CraftVerdict,
        orb_bucket: OrbBucket,
        as_is_d: f64,
        opt_ev_d: f64,
    ) -> CraftStashItem {
        CraftStashItem {
            id: id.to_string(),
            name: String::new(),
            base: "Volant Quiver".to_string(),
            rarity: "Rare".to_string(),
            ilvl: 82,
            slot: "quiver".to_string(),
            tab: "Craft1".to_string(),
            x: 0,
            y: 0,
            w: 2,
            h: 3,
            price_tag: "998 wisdom".to_string(),
            verdict,
            orb_bucket,
            short_tag: "P.TRN".to_string(),
            as_is_d,
            opt_ev_d,
            net_gain_d: (opt_ev_d - as_is_d).max(0.0),
            step_cost_d: 0.05,
            best_move: "Perfect Transmute".to_string(),
            top_kind: "TRANSMUTE".to_string(),
            summary_line: String::new(),
            item_text: String::new(),
        }
    }

    #[test]
    fn min_craft_cutoff_effective_verdict_and_sweep_behavior() {
        let low_craft = mk_item("c_low", CraftVerdict::Craft, OrbBucket::TransmuteAug, 0.05, 0.30);
        let mid_craft = mk_item("c_mid", CraftVerdict::Craft, OrbBucket::Essence, 0.10, 0.65);
        let high_craft = mk_item("c_hi", CraftVerdict::Craft, OrbBucket::ExaltOmen, 0.40, 1.40);
        let as_is_sell_craft = mk_item("c_sell", CraftVerdict::Craft, OrbBucket::ExaltOmen, 0.60, 0.45);
        let sell_item = mk_item("s1", CraftVerdict::Sell, OrbBucket::SellAsIs, 0.70, 0.70);
        let junk_item = mk_item("j1", CraftVerdict::Junk, OrbBucket::Junk, 0.01, 0.01);

        // Default 2c cutoff preserves all original solver verdicts
        assert_eq!(MinCraftCutoff::default(), MinCraftCutoff::TwoChaos);
        assert_eq!(effective_verdict(&low_craft, MinCraftCutoff::TwoChaos), CraftVerdict::Craft);
        assert_eq!(effective_verdict(&sell_item, MinCraftCutoff::TwoChaos), CraftVerdict::Sell);
        assert_eq!(effective_verdict(&junk_item, MinCraftCutoff::TwoChaos), CraftVerdict::Junk);

        // At 0.5d cutoff: low_craft (0.30d < 0.50d, as_is 0.05d < 0.50d) -> JUNK
        assert_eq!(effective_verdict(&low_craft, MinCraftCutoff::HalfDiv), CraftVerdict::Junk);
        assert!(effective_matches_filter(
            CraftStashSweepFilter::JunkSweep,
            &low_craft,
            MinCraftCutoff::HalfDiv
        ));
        assert!(!effective_matches_filter(
            CraftStashSweepFilter::Craft,
            &low_craft,
            MinCraftCutoff::HalfDiv
        ));
        assert!(!effective_matches_filter(
            CraftStashSweepFilter::TransmuteAug,
            &low_craft,
            MinCraftCutoff::HalfDiv
        ));

        // mid_craft (0.65d >= 0.50d) stays CRAFT at 0.5d, becomes JUNK at 1.0d
        assert_eq!(effective_verdict(&mid_craft, MinCraftCutoff::HalfDiv), CraftVerdict::Craft);
        assert_eq!(effective_verdict(&mid_craft, MinCraftCutoff::OneDiv), CraftVerdict::Junk);

        // high_craft (1.40d >= 1.0d) stays CRAFT even at 1.0d
        assert_eq!(effective_verdict(&high_craft, MinCraftCutoff::OneDiv), CraftVerdict::Craft);

        // Items with as_is_d >= min_craft_ev_d stay SELL
        assert_eq!(
            effective_verdict(&as_is_sell_craft, MinCraftCutoff::HalfDiv),
            CraftVerdict::Sell
        );
        assert!(effective_matches_filter(
            CraftStashSweepFilter::SellAsIs,
            &as_is_sell_craft,
            MinCraftCutoff::HalfDiv
        ));
        assert_eq!(effective_verdict(&sell_item, MinCraftCutoff::HalfDiv), CraftVerdict::Sell);

        // Pending counts & "Mark All Junk Done" IDs update instantaneously with cutoff
        let items = vec![low_craft, mid_craft, high_craft, sell_item, junk_item];
        let mut sheet = CraftStashSheet {
            items: items.clone(),
            ..Default::default()
        };
        sheet.done_ids.insert("j1".to_string());

        assert_eq!(
            effective_tab_pending_counts(&sheet, "Craft1", MinCraftCutoff::TwoChaos),
            (3, 1, 0)
        );
        assert_eq!(
            effective_tab_pending_counts(&sheet, "Craft1", MinCraftCutoff::HalfDiv),
            (2, 1, 1)
        );
        assert_eq!(
            effective_tab_pending_counts(&sheet, "Craft1", MinCraftCutoff::OneDiv),
            (1, 1, 2)
        );
        assert_eq!(
            effective_undone_junk_ids(&items, &sheet.done_ids, MinCraftCutoff::HalfDiv),
            vec!["c_low".to_string()]
        );
        assert_eq!(
            effective_undone_junk_ids(&items, &sheet.done_ids, MinCraftCutoff::OneDiv),
            vec!["c_low".to_string(), "c_mid".to_string()]
        );
    }

    #[test]
    fn craft_stash_ui_reconciles_ghost_tab_and_stale_item_on_reload() {
        let dir = std::env::temp_dir().join(format!(
            "poe2_gpui_craft_stash_reconcile_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        let league = "TestLeague";
        let sheet_path = poe2_merchant::craft_stash_sheet_path(&dir, league);

        let mut old_item = mk_item("old-1", CraftVerdict::Craft, OrbBucket::Essence, 0.5, 1.5);
        old_item.tab = "~price 997 wisdom".to_string();
        let mut keep_item = mk_item("keep-1", CraftVerdict::Sell, OrbBucket::SellAsIs, 1.0, 1.0);
        keep_item.tab = "~price 999 wisdom".to_string();

        let sheet1 = CraftStashSheet {
            league: league.to_string(),
            items: vec![old_item, keep_item.clone()],
            ..Default::default()
        };
        sheet1.save_atomic(&sheet_path).unwrap();

        let mut ui = CraftStashUiState::default();
        ui.ensure_loaded(&dir, league, 1, true);
        assert_eq!(ui.selected_tab.as_deref(), Some("~price 997 wisdom"));
        ui.selected_item_id = Some("old-1".to_string());

        // Reload a new sheet where `~price 997 wisdom` disappeared and only `~price 999 wisdom` remains
        let sheet2 = CraftStashSheet {
            league: league.to_string(),
            items: vec![keep_item],
            ..Default::default()
        };
        sheet2.save_atomic(&sheet_path).unwrap();

        ui.ensure_loaded(&dir, league, 2, false);
        assert_eq!(
            ui.selected_tab.as_deref(),
            Some("~price 999 wisdom"),
            "disappeared selected_tab must reconcile cleanly to an existing tab"
        );
        assert_eq!(
            ui.selected_item_id, None,
            "stale selected_item_id from removed tab must be cleared"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }
}
