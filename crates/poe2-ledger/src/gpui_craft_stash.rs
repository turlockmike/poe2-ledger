//! Fast-Sweep Visual GPUI (`gpui 0.2.2`) **Craft Stash** sub-view for `PoE2 Crafting Bench`.
//!
//! Streamlined hybrid layout (top sync/overflow bar lives in `gpui_merchant.rs`):
//! - Left: Tab pills + 4 clean verdict chips (`All` · `Craft` · `Sell` · `Junk` + `[✓ Mark All Junk Done]`)
//!   with contextual orb-bucket sub-row when `Craft` is selected, directly above the 12×12 visual grid.
//! - Right: Inspector (`[Open in Craft Lab]` / `[Copy Price]` / `[Done]`) + action-first queue.

#![cfg(windows)]

use crate::gpui_app::{ActiveTab, LedgerApp};
use crate::gpui_primitives::{
    BORDER, DIM, GOLD, GOLD_DARK, GOLD_HI, GREEN, MUTED, RECESS_BG, TEXT, TEXT_SOFT, card_heading,
    poe_btn, poe_card, poe_primary_btn, shortcut_hint_strip,
};
use crate::web::WebCmd;
use gpui::{
    BoxShadow, ClipboardItem, Context, Div, FontWeight, KeyDownEvent, MouseButton, Window, div,
    point, prelude::*, px, rgb, rgba,
};
use poe2_core::craft_stash::{format_compact_signed, format_compact_val};
use poe2_merchant::{
    CraftStashCache, CraftStashItem, CraftStashSheet, CraftStashSweepFilter, CraftVerdict,
    OrbBucket,
};
use std::collections::HashSet;
use std::path::Path;

const RED_BRIGHT: u32 = 0xff5e57;
const AMBER: u32 = 0xf0c850;
const BLUE: u32 = 0x66b8ff;

const GRID_CANVAS_PX: f32 = 576.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum CraftStashSort {
    #[default]
    NetGain,
    AsIs,
    Cost,
    Slot,
    Grid,
}

impl CraftStashSort {
    pub const ALL: [Self; 5] = [
        Self::NetGain,
        Self::AsIs,
        Self::Cost,
        Self::Slot,
        Self::Grid,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::NetGain => "Net Gain",
            Self::AsIs => "As-Is",
            Self::Cost => "Cost",
            Self::Slot => "Slot",
            Self::Grid => "Grid",
        }
    }
}

pub fn craft_stash_matches_search(item: &CraftStashItem, query_low: &str) -> bool {
    if query_low.is_empty() {
        return true;
    }
    item.name.to_ascii_lowercase().contains(query_low)
        || item.base.to_ascii_lowercase().contains(query_low)
        || item.slot.to_ascii_lowercase().contains(query_low)
        || item.best_move.to_ascii_lowercase().contains(query_low)
        || item.short_tag.to_ascii_lowercase().contains(query_low)
}

pub fn sort_craft_stash_items(
    list: &mut [&CraftStashItem],
    sort_mode: CraftStashSort,
    done_set: &HashSet<String>,
) {
    list.sort_by(|a, b| {
        done_set
            .contains(&a.id)
            .cmp(&done_set.contains(&b.id))
            .then_with(|| match sort_mode {
                CraftStashSort::NetGain => b.net_gain_d.total_cmp(&a.net_gain_d),
                CraftStashSort::AsIs => b.as_is_d.total_cmp(&a.as_is_d),
                CraftStashSort::Cost => a.step_cost_d.total_cmp(&b.step_cost_d),
                CraftStashSort::Slot => a
                    .slot
                    .cmp(&b.slot)
                    .then_with(|| b.net_gain_d.total_cmp(&a.net_gain_d)),
                CraftStashSort::Grid => a
                    .tab
                    .cmp(&b.tab)
                    .then_with(|| a.y.cmp(&b.y))
                    .then_with(|| a.x.cmp(&b.x)),
            })
            .then_with(|| a.y.cmp(&b.y))
            .then_with(|| a.x.cmp(&b.x))
    });
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum MinCraftCutoff {
    TwoChaos,
    QuarterDiv,
    #[default]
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
            Self::TwoChaos => "Any",
            Self::QuarterDiv => "0.25d",
            Self::HalfDiv => "0.5d",
            Self::OneDiv => "1.0d",
        }
    }

    pub fn short_label(self) -> &'static str {
        match self {
            Self::TwoChaos => "Any",
            Self::QuarterDiv => "0.25d",
            Self::HalfDiv => "0.5d",
            Self::OneDiv => "1d",
        }
    }

    pub fn min_gain_d(self) -> Option<f64> {
        match self {
            Self::TwoChaos => None,
            Self::QuarterDiv => Some(0.25),
            Self::HalfDiv => Some(0.50),
            Self::OneDiv => Some(1.00),
        }
    }

    pub fn to_setting_div(self) -> f64 {
        self.min_gain_d().unwrap_or(0.0)
    }

    pub fn from_setting_div(v: f64) -> Self {
        if !v.is_finite() || v < 0.125 {
            Self::TwoChaos
        } else if v < 0.375 {
            Self::QuarterDiv
        } else if v < 0.75 {
            Self::HalfDiv
        } else {
            Self::OneDiv
        }
    }
}

#[cfg(test)]
pub fn effective_verdict(item: &CraftStashItem, cutoff: MinCraftCutoff) -> CraftVerdict {
    effective_verdict_with_min_net(item, cutoff, 0.0, 22.5)
}

/// Resolve the live display/actionable verdict for a Craft Stash item honoring BOTH
/// the Craft Stash `Min Gain Cutoff (UI + F7 HUD)` (`cutoff`, matching
/// `poe2_core::craft_stash::build_craft_stash_hud_scene`) AND the global `min_craft_net_div`
/// net-profit floor.
pub fn effective_verdict_with_min_net(
    item: &CraftStashItem,
    cutoff: MinCraftCutoff,
    min_craft_net_div: f64,
    cpd: f64,
) -> CraftVerdict {
    let cutoff_d = cutoff.min_gain_d().unwrap_or(0.0);
    let global_net_d = if min_craft_net_div.is_finite() && min_craft_net_div > 0.0 {
        min_craft_net_div
    } else {
        0.0
    };
    let eff_min_gain = cutoff_d.max(global_net_d);
    match item.verdict {
        CraftVerdict::Craft if eff_min_gain > 0.0 && item.net_gain_d + 1e-9 < eff_min_gain => {
            let eff_cpd = if cpd.is_finite() && cpd > 0.0 { cpd } else { 22.5 };
            let junk_floor_d = 2.0 / eff_cpd;
            if item.as_is_d >= junk_floor_d {
                CraftVerdict::Sell
            } else {
                CraftVerdict::Junk
            }
        }
        other => other,
    }
}

/// Returns `true` when an item represents an unpriced / manual-check outcome (`CHK` / `CHECK`
/// with zero `as_is_d`) rather than a genuine priced `Sell As-Is` listing.
pub fn is_unpriced_check_item(item: &CraftStashItem) -> bool {
    (item.short_tag.eq_ignore_ascii_case("CHK")
        || item.short_tag.eq_ignore_ascii_case("CHECK")
        || item.top_kind.eq_ignore_ascii_case("CHECK"))
        && item.as_is_d <= 0.0
}

pub fn effective_matches_filter_with_min_net(
    filter: CraftStashSweepFilter,
    item: &CraftStashItem,
    cutoff: MinCraftCutoff,
    min_craft_net_div: f64,
    cpd: f64,
) -> bool {
    let eff = effective_verdict_with_min_net(item, cutoff, min_craft_net_div, cpd);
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
        CraftStashSweepFilter::SellAsIs => {
            eff == CraftVerdict::Sell && !is_unpriced_check_item(item)
        }
    }
}

pub fn effective_tab_pending_counts_with_min_net(
    sheet: &CraftStashSheet,
    tab: &str,
    cutoff: MinCraftCutoff,
    min_craft_net_div: f64,
) -> (usize, usize, usize) {
    let cpd = sheet.effective_cpd();
    let mut craft = 0usize;
    let mut sell = 0usize;
    let mut junk = 0usize;
    for it in sheet.items.iter().filter(|i| i.tab == tab) {
        if sheet.done_ids.contains(&it.id) {
            continue;
        }
        match effective_verdict_with_min_net(it, cutoff, min_craft_net_div, cpd) {
            CraftVerdict::Craft => craft += 1,
            CraftVerdict::Sell => {
                if !is_unpriced_check_item(it) {
                    sell += 1;
                }
            }
            CraftVerdict::Junk => junk += 1,
        }
    }
    (craft, sell, junk)
}

pub fn effective_undone_junk_ids_with_min_net(
    items: &[&CraftStashItem],
    done_set: &HashSet<String>,
    cutoff: MinCraftCutoff,
    min_craft_net_div: f64,
    cpd: f64,
) -> Vec<String> {
    items
        .iter()
        .copied()
        .filter(|it| {
            !done_set.contains(&it.id)
                && effective_verdict_with_min_net(it, cutoff, min_craft_net_div, cpd)
                    == CraftVerdict::Junk
        })
        .map(|it| it.id.clone())
        .collect()
}

/// Compact tile primary & optional secondary labels sized for the tile's grid footprint.
///
/// On `24×24` quad tabs (`grid_dim > 12`), any `w <= 1` column (`24px` wide, including `1×1`,
/// `1×2`, `1×3`, and `1×4` tiles) cannot fit 4-character words like `JUNK` or `EXALT` without
/// horizontal clipping, so we emit crisp 1–2 character glyphs (`×`, `★`/`+`, `$` or a <=2-char
/// compact price like `2d`).
pub fn craft_stash_tile_labels(
    item: &CraftStashItem,
    eff_verdict: CraftVerdict,
    is_done: bool,
    grid_dim: u32,
    cpd: f64,
) -> (String, Option<String>) {
    if is_done {
        return ("✓".to_string(), None);
    }
    let is_quad_narrow = grid_dim > 12 && item.w <= 1;
    match eff_verdict {
        CraftVerdict::Junk => (
            if is_quad_narrow {
                "×".to_string()
            } else {
                "JUNK".to_string()
            },
            None,
        ),
        CraftVerdict::Craft => {
            let hi = item.net_gain_d >= 1.0;
            let tag = if is_quad_narrow {
                if hi { "★".to_string() } else { "+".to_string() }
            } else if item.short_tag.is_empty() {
                "CRAFT".to_string()
            } else {
                item.short_tag.clone()
            };
            let sub = if is_quad_narrow {
                None
            } else {
                Some(format_compact_signed(item.net_gain_d, cpd))
            };
            (tag, sub)
        }
        CraftVerdict::Sell => {
            if is_unpriced_check_item(item) {
                if is_quad_narrow {
                    ("?".to_string(), None)
                } else {
                    ("CHK".to_string(), None)
                }
            } else {
                let price = poe2_merchant::format_listable_price(item.as_is_d, cpd);
                if is_quad_narrow {
                    let compact = if price.len() <= 2 {
                        price
                    } else {
                        "$".to_string()
                    };
                    (compact, None)
                } else {
                    (price, Some("SELL".to_string()))
                }
            }
        }
    }
}

fn is_craft_filter_group(f: CraftStashSweepFilter) -> bool {
    matches!(
        f,
        CraftStashSweepFilter::Craft
            | CraftStashSweepFilter::TransmuteAug
            | CraftStashSweepFilter::Essence
            | CraftStashSweepFilter::ExaltOmen
            | CraftStashSweepFilter::Desecrate
            | CraftStashSweepFilter::AnnulChaos
    )
}

#[derive(Debug, Default)]
pub struct CraftStashUiState {
    pub selected_tab: Option<String>,
    pub selected_item_id: Option<String>,
    pub sweep_filter: CraftStashSweepFilter,
    pub min_craft_cutoff: MinCraftCutoff,
    pub search_query: String,
    pub sort_mode: CraftStashSort,
    synced_cutoff_once: bool,
    last_seen_scan_seq: u64,
    cache: CraftStashCache,
}

impl CraftStashUiState {
    pub fn sync_cutoff_from_settings(&mut self, setting_div: f64) {
        if !self.synced_cutoff_once {
            self.synced_cutoff_once = true;
            self.min_craft_cutoff = MinCraftCutoff::from_setting_div(setting_div);
        }
    }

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

    pub fn sheet(&self) -> Option<&CraftStashSheet> {
        self.cache.sheet()
    }

    pub fn sheet_arc(&self) -> Option<std::sync::Arc<CraftStashSheet>> {
        self.cache.sheet_arc()
    }

    pub fn toggle_done_local(&mut self, id: &str) -> bool {
        self.cache.toggle_done_local(id)
    }

    pub fn mark_batch_done_local(&mut self, ids: &[String]) -> usize {
        self.cache.mark_batch_done_local(ids)
    }
}

pub(crate) fn render_craft_stash_view(
    app: &mut LedgerApp,
    window: &Window,
    cx: &mut Context<LedgerApp>,
) -> Div {
    let state_dir = app.state_dir.clone();
    let league = app.snap.league.clone();
    let scan_seq = app.snap.craft_stash_seq;
    app.merchant_ui
        .craft_stash
        .ensure_loaded(&state_dir, &league, scan_seq, false);

    let Some(sheet) = app.merchant_ui.craft_stash.sheet_arc() else {
        return render_craft_stash_empty(cx);
    };
    let tabs = sheet.ordered_tabs();
    if tabs.is_empty() {
        return render_craft_stash_empty(cx);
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
    let done_set: &HashSet<String> = &sheet.done_ids;
    let grid_dim = sheet.grid_dim_for_tab(&active_tab);
    let sweep_filter = app.merchant_ui.craft_stash.sweep_filter;
    let min_cutoff = app.merchant_ui.craft_stash.min_craft_cutoff;
    let min_net_div = app.snap.settings.min_craft_net_div;
    let sort_mode = app.merchant_ui.craft_stash.sort_mode;
    let query_low = app
        .merchant_ui
        .craft_stash
        .search_query
        .trim()
        .to_ascii_lowercase();
    let has_search = !query_low.is_empty();

    let tab_items: Vec<&CraftStashItem> = sheet.items_for_tab(&active_tab);

    let selected_item: Option<&CraftStashItem> = sheet.select_default_item(
        &active_tab,
        app.merchant_ui.craft_stash.selected_item_id.as_deref(),
    );
    let selected_id: Option<&str> = selected_item.map(|it| it.id.as_str());

    // Tab pills directly above the 12×12 grid
    let mut tab_pills = div().flex().flex_wrap().items_center().gap(px(6.0));
    for (ti, tab_name) in tabs.iter().enumerate() {
        let (pending_craft, pending_sell, pending_junk) =
            effective_tab_pending_counts_with_min_net(&sheet, tab_name, min_cutoff, min_net_div);
        let is_active = tab_name == &active_tab;
        let tab_clone = tab_name.clone();
        tab_pills = tab_pills.child(
            div()
                .id(("cs-tab-pill", ti))
                .px(px(10.0))
                .py(px(5.0))
                .rounded(px(4.0))
                .cursor_pointer()
                .border_1()
                .flex()
                .items_center()
                .gap(px(7.0))
                .bg(rgb(if is_active { GOLD_DARK } else { 0x14110d }))
                .border_color(rgb(if is_active { GOLD } else { BORDER }))
                .hover(|s| s.border_color(rgb(GOLD)))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.merchant_ui.craft_stash.selected_tab = Some(tab_clone.clone());
                    this.merchant_ui.craft_stash.selected_item_id = None;
                    cx.notify();
                }))
                .child(
                    div()
                        .text_size(px(12.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgb(if is_active { GOLD_HI } else { TEXT_SOFT }))
                        .child(tab_name.clone()),
                )
                .child(
                    div()
                        .font_family("Consolas")
                        .text_size(px(11.0))
                        .flex()
                        .items_center()
                        .gap(px(4.0))
                        .child(div().text_color(rgb(AMBER)).child(format!("{pending_craft}")))
                        .child(div().text_color(rgb(DIM)).child("·"))
                        .child(div().text_color(rgb(BLUE)).child(format!("{pending_sell}")))
                        .child(div().text_color(rgb(DIM)).child("·"))
                        .child(div().text_color(rgb(RED_BRIGHT)).child(format!("{pending_junk}"))),
                ),
        );
    }

    // 4 Clean Verdict Chips (`All` · `Craft (N)` · `Sell (N)` · `Junk (N)`) + `[✓ Mark All Junk Done]`
    let count_undone = |f: CraftStashSweepFilter| -> usize {
        tab_items
            .iter()
            .filter(|it| {
                !done_set.contains(&it.id)
                    && effective_matches_filter_with_min_net(f, it, min_cutoff, min_net_div, cpd)
            })
            .count()
    };
    let undone_junk_ids =
        effective_undone_junk_ids_with_min_net(&tab_items, done_set, min_cutoff, min_net_div, cpd);
    let undone_junk_cnt = undone_junk_ids.len();

    let primary_chips: &[(CraftStashSweepFilter, &str, &str, u32, bool)] = &[
        (
            CraftStashSweepFilter::All,
            "cs-f-all",
            "All",
            TEXT_SOFT,
            sweep_filter == CraftStashSweepFilter::All,
        ),
        (
            CraftStashSweepFilter::Craft,
            "cs-f-craft",
            "Craft",
            AMBER,
            is_craft_filter_group(sweep_filter),
        ),
        (
            CraftStashSweepFilter::SellAsIs,
            "cs-f-sell",
            "Sell",
            BLUE,
            sweep_filter == CraftStashSweepFilter::SellAsIs,
        ),
        (
            CraftStashSweepFilter::JunkSweep,
            "cs-f-junk",
            "Junk",
            RED_BRIGHT,
            sweep_filter == CraftStashSweepFilter::JunkSweep,
        ),
    ];

    let mut verdict_row = div().flex().flex_wrap().items_center().gap(px(6.0));
    for &(flt, cid, label, accent, active) in primary_chips {
        let cnt = count_undone(flt);
        verdict_row = verdict_row.child(
            div()
                .id(cid)
                .px(px(10.0))
                .py(px(4.5))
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
                        .text_size(px(12.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgb(if active { accent } else { TEXT_SOFT }))
                        .child(label),
                )
                .child(
                    div()
                        .font_family("Consolas")
                        .text_size(px(11.0))
                        .text_color(rgb(if active { TEXT } else { MUTED }))
                        .child(format!("({cnt})")),
                ),
        );
    }

    let junk_ids_click = undone_junk_ids.clone();
    let mark_junk_btn = div()
        .id("cs-mark-all-junk")
        .px(px(10.0))
        .py(px(4.5))
        .rounded(px(4.0))
        .cursor_pointer()
        .bg(if undone_junk_cnt > 0 {
            rgba(0xff5e5724)
        } else {
            rgb(0x171410)
        })
        .border_1()
        .border_color(rgb(if undone_junk_cnt > 0 {
            RED_BRIGHT
        } else {
            BORDER
        }))
        .text_size(px(12.0))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(rgb(if undone_junk_cnt > 0 {
            RED_BRIGHT
        } else {
            DIM
        }))
        .hover(|s| s.border_color(rgb(GOLD_HI)))
        .on_click(cx.listener(move |this, _, _, cx| {
            if junk_ids_click.is_empty() {
                this.show_toast("No pending Junk items left", MUTED);
                return;
            }
            let n = this
                .merchant_ui
                .craft_stash
                .mark_batch_done_local(&junk_ids_click);
            let _ = this.cmd_tx.send(WebCmd::MarkCraftStashBatchDone {
                ids: junk_ids_click.clone(),
            });
            this.show_toast(format!("Marked {n} Junk items done"), GREEN);
            cx.notify();
        }))
        .child(format!("✓ Mark All Junk Done ({undone_junk_cnt})"));

    // Contextual orb-bucket sub-row revealed ONLY when Craft is selected
    let craft_sub_row = is_craft_filter_group(sweep_filter).then(|| {
        let buckets: &[(CraftStashSweepFilter, &str, &str, u32)] = &[
            (CraftStashSweepFilter::Craft, "cs-b-all", "All Craft", AMBER),
            (
                CraftStashSweepFilter::TransmuteAug,
                "cs-b-trns",
                "Transmute/Aug",
                GOLD_HI,
            ),
            (CraftStashSweepFilter::Essence, "cs-b-ess", "Essence", 0xd59bff),
            (
                CraftStashSweepFilter::ExaltOmen,
                "cs-b-exalt",
                "Exalt/Omen",
                GREEN,
            ),
            (
                CraftStashSweepFilter::Desecrate,
                "cs-b-desec",
                "Desecrate",
                0x5eead4,
            ),
            (
                CraftStashSweepFilter::AnnulChaos,
                "cs-b-annul",
                "Annul/Chaos",
                RED_BRIGHT,
            ),
        ];
        let mut sub = div().flex().flex_wrap().items_center().gap(px(5.0));
        for &(flt, cid, lbl, col) in buckets {
            let active = sweep_filter == flt;
            let cnt = count_undone(flt);
            if flt != CraftStashSweepFilter::Craft && cnt == 0 && !active {
                continue;
            }
            sub = sub.child(
                div()
                    .id(cid)
                    .px(px(8.0))
                    .py(px(3.0))
                    .rounded(px(4.0))
                    .cursor_pointer()
                    .border_1()
                    .bg(if active {
                        rgba((col << 8) | 0x22)
                    } else {
                        rgb(RECESS_BG)
                    })
                    .border_color(rgb(if active { col } else { BORDER }))
                    .text_size(px(11.5))
                    .font_weight(if active {
                        FontWeight::SEMIBOLD
                    } else {
                        FontWeight::NORMAL
                    })
                    .text_color(rgb(if active { col } else { MUTED }))
                    .hover(move |s| s.border_color(rgb(col)).text_color(rgb(col)))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.merchant_ui.craft_stash.sweep_filter = flt;
                        cx.notify();
                    }))
                    .child(format!("{lbl} ({cnt})")),
            );
        }
        sub
    });

    // 12×12 Visual Grid Canvas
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
        let is_sel = selected_id == Some(it.id.as_str());
        let matches_sweep =
            effective_matches_filter_with_min_net(sweep_filter, it, min_cutoff, min_net_div, cpd);
        let matches_search = craft_stash_matches_search(it, &query_low);
        let dimmed = (sweep_filter.is_filtered() && (!matches_sweep || is_done))
            || (has_search && !matches_search);
        let eff_verdict = effective_verdict_with_min_net(it, min_cutoff, min_net_div, cpd);

        let (tile_x, tile_y, tile_w, tile_h) =
            it.tile_rect_in_canvas(GRID_CANVAS_PX, grid_dim, 1.5, 16.0);

        let (primary_lbl, sub_lbl) =
            craft_stash_tile_labels(it, eff_verdict, is_done, grid_dim, cpd);
        let (bg_col, bdr_col, accent_col) = if is_done {
            (rgba(0x1f2b1f77), rgb(0x38573b), DIM)
        } else {
            match eff_verdict {
                CraftVerdict::Junk => (rgba(0xe848483c), rgb(RED_BRIGHT), RED_BRIGHT),
                CraftVerdict::Craft => {
                    let hi = it.net_gain_d >= 1.0;
                    let col = if hi { GREEN } else { AMBER };
                    let bg = if hi {
                        rgba(0x4df2732b)
                    } else {
                        rgba(0xf0c8502e)
                    };
                    (bg, rgb(col), col)
                }
                CraftVerdict::Sell => (rgba(0x66b8ff28), rgb(BLUE), BLUE),
            }
        };

        let show_sub = sub_lbl.is_some() && tile_h >= 30.0;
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
            .px(px(if grid_dim > 12 { 1.5 } else { 3.0 }))
            .py(px(if grid_dim > 12 { 1.0 } else { 2.0 }))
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

        // Readable quad-grid micro labels (9.5px-10px) with strict clipping protection
        let primary_px = if grid_dim > 12 {
            9.5
        } else if tile_w < 54.0 {
            10.0
        } else {
            11.5
        };
        let sub_px = if grid_dim > 12 { 9.5 } else { 10.0 };

        tile = tile.child(
            div()
                .w_full()
                .flex()
                .justify_center()
                .overflow_hidden()
                .font_family("Consolas")
                .text_size(px(primary_px))
                .line_height(px(primary_px + 1.5))
                .font_weight(FontWeight::BOLD)
                .text_color(rgb(accent_col))
                .truncate()
                .child(primary_lbl),
        );

        if show_sub && let Some(sub) = sub_lbl {
            tile = tile.child(
                div()
                    .w_full()
                    .flex()
                    .justify_center()
                    .overflow_hidden()
                    .font_family("Consolas")
                    .text_size(px(sub_px))
                    .line_height(px(sub_px + 1.5))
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
                    .text_size(px(9.5))
                    .line_height(px(11.0))
                    .text_color(rgb(if is_done { DIM } else { MUTED }))
                    .truncate()
                    .child(it.display_label()),
            );
        }

        grid_canvas = grid_canvas.child(tile);
    }

    let search_box = render_craft_stash_search_box(app, window, cx);
    let inspector_card = render_craft_stash_inspector(
        selected_item,
        done_set,
        min_cutoff,
        min_net_div,
        cpd,
        cx,
    );
    let queue_card = render_sweep_queue(
        &tab_items,
        selected_id,
        done_set,
        sweep_filter,
        min_cutoff,
        min_net_div,
        sort_mode,
        &query_low,
        cpd,
        cx,
    );

    div()
        .w_full()
        .flex()
        .flex_col()
        .gap(px(12.0))
        .child(
            div()
                .w_full()
                .flex()
                .flex_wrap()
                .items_start()
                .gap(px(14.0))
                .child(
                    poe_card()
                        .p(px(14.0))
                        .flex()
                        .flex_col()
                        .gap(px(10.0))
                        .child(tab_pills)
                        .child(
                            div()
                                .flex()
                                .flex_wrap()
                                .items_center()
                                .justify_between()
                                .gap(px(8.0))
                                .child(verdict_row)
                                .child(mark_junk_btn),
                        )
                        .when_some(craft_sub_row, |d, sub| d.child(sub))
                        .child(search_box)
                        .child(grid_canvas),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w(px(350.0))
                        .flex()
                        .flex_col()
                        .gap(px(12.0))
                        .child(inspector_card)
                        .child(queue_card),
                ),
        )
        .child(shortcut_hint_strip(&[
            ("/", "Search"),
            ("C", "Copy Price"),
            ("T", "Trade2"),
            ("R", "Rescan"),
            ("Esc", "Clear Search"),
        ]))
}

fn render_craft_stash_search_box(
    app: &LedgerApp,
    window: &Window,
    cx: &mut Context<LedgerApp>,
) -> Div {
    let focused = app.craft_stash_search_focus.is_focused(window);
    let has_query = !app.merchant_ui.craft_stash.search_query.is_empty();

    div().w_full().child(
        div()
            .id("cs-search-box")
            .track_focus(&app.craft_stash_search_focus)
            .w_full()
            .h(px(30.0))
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
                    window.focus(&this.craft_stash_search_focus);
                    cx.notify();
                }),
            )
            .on_key_down(cx.listener(|this, ev: &KeyDownEvent, window, cx| {
                let ks = &ev.keystroke;
                if ks.modifiers.control && ks.key.eq_ignore_ascii_case("a") {
                    this.merchant_ui.craft_stash.search_query.clear();
                    cx.notify();
                    cx.stop_propagation();
                    return;
                }
                if ks.modifiers.control && ks.key.eq_ignore_ascii_case("v") {
                    if let Some(txt) = cx.read_from_clipboard().and_then(|c| c.text()) {
                        this.merchant_ui
                            .craft_stash
                            .search_query
                            .push_str(txt.trim());
                        cx.notify();
                    }
                    cx.stop_propagation();
                    return;
                }
                match ks.key.as_str() {
                    "backspace" => {
                        if ks.modifiers.control {
                            this.merchant_ui.craft_stash.search_query.clear();
                        } else {
                            this.merchant_ui.craft_stash.search_query.pop();
                        }
                        cx.notify();
                        cx.stop_propagation();
                    }
                    "escape" => {
                        if !this.merchant_ui.craft_stash.search_query.is_empty() {
                            this.merchant_ui.craft_stash.search_query.clear();
                        } else {
                            window.focus(&this.root_focus);
                        }
                        cx.notify();
                        cx.stop_propagation();
                    }
                    "space" if !ks.modifiers.control && !ks.modifiers.alt => {
                        this.merchant_ui.craft_stash.search_query.push(' ');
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
                            this.merchant_ui.craft_stash.search_query.push_str(ch);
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
                    .child(div().text_size(px(12.0)).text_color(rgb(MUTED)).child("/"))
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
                                    .child("Filter by item, base, slot, or top move…"),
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
                                    .child(app.merchant_ui.craft_stash.search_query.clone()),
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
                        .id("cs-search-clear")
                        .px(px(5.0))
                        .cursor_pointer()
                        .text_size(px(12.0))
                        .text_color(rgb(MUTED))
                        .hover(|s| s.text_color(rgb(GOLD_HI)))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.merchant_ui.craft_stash.search_query.clear();
                            cx.notify();
                        }))
                        .child("×"),
                )
            }),
    )
}

fn render_craft_stash_empty(cx: &mut Context<LedgerApp>) -> Div {
    poe_card()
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
                .max_w(px(480.0))
                .text_size(px(13.0))
                .text_color(rgb(MUTED))
                .child("Scan your crafting tabs to sort every item into Craft, Sell, or Junk."),
        )
        .child(
            poe_primary_btn("cs-empty-scan", "Scan my tabs").on_click(cx.listener(
                |this, _, _, cx| {
                    let cd = this.snap.trade2_cooldown_secs;
                    if cd > poe2_merchant::LONG_COOLDOWN_THRESHOLD_SECS {
                        this.show_toast(
                            format!(
                                "Trade2 cooling down ({}) — retry after cooldown",
                                poe2_merchant::format_cooldown_duration(cd)
                            ),
                            AMBER,
                        );
                    } else if this.snap.craft_stash_scanning
                        || this.snap.merchant_refreshing
                    {
                        this.show_toast("Another Trade2 sync is already in progress", AMBER);
                    } else {
                        let _ = this.cmd_tx.send(WebCmd::ScanCraftStash { force: false });
                        this.show_toast("Scanning Craft Stash tabs…", GOLD);
                    }
                    cx.notify();
                },
            )),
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
                || ln.starts_with('{')
                || ln.starts_with("Note:")
                || ln.to_ascii_lowercase().contains("merged modifier")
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
    min_net_div: f64,
    cpd: f64,
    cx: &mut Context<LedgerApp>,
) -> Div {
    let Some(it) = item else {
        return poe_card().p(px(16.0)).child(
            div()
                .text_size(px(13.0))
                .text_color(rgb(MUTED))
                .child("Select any item on the stash grid to inspect its verdict and best next orb."),
        );
    };

    let is_done = done_set.contains(&it.id);
    let eff_verdict = effective_verdict_with_min_net(it, cutoff, min_net_div, cpd);
    let cutoff_d = cutoff.min_gain_d().unwrap_or(0.0);
    let global_net_d = if min_net_div.is_finite() && min_net_div > 0.0 {
        min_net_div
    } else {
        0.0
    };
    let demoted = it.verdict == CraftVerdict::Craft && eff_verdict != CraftVerdict::Craft;
    let demoted_by_min_net = demoted && global_net_d > cutoff_d;
    let demoted_by_cutoff = demoted && !demoted_by_min_net;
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
    let copy_price = poe2_merchant::format_listable_price(it.as_is_d, cpd);
    let mods = extract_mod_preview(&it.item_text);

    let mut card = poe_card()
        .w_full()
        .min_w_0()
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
                                .child(it.display_label()),
                        )
                        .child(
                            div()
                                .font_family("Consolas")
                                .text_size(px(11.5))
                                .text_color(rgb(MUTED))
                                .child(format!(
                                    "{} · i{} · {} · Col {}, Row {}",
                                    it.rarity,
                                    it.ilvl,
                                    it.slot,
                                    it.x + 1,
                                    it.y + 1,
                                )),
                        ),
                )
                .child(
                    div()
                        .px(px(8.0))
                        .py(px(3.0))
                        .rounded(px(4.0))
                        .bg(rgba((v_col << 8) | 0x26))
                        .border_1()
                        .border_color(rgb(v_col))
                        .text_size(px(11.5))
                        .font_weight(FontWeight::BOLD)
                        .text_color(rgb(v_col))
                        .child(if is_done {
                            format!("{} · Done", eff_verdict.as_str())
                        } else if demoted_by_min_net {
                            format!(
                                "{} (<{} min)",
                                eff_verdict.as_str(),
                                poe2_craft_solver::fmt_min_div_threshold(min_net_div)
                            )
                        } else if demoted_by_cutoff {
                            format!("{} (<{} gain)", eff_verdict.as_str(), cutoff.label())
                        } else {
                            eff_verdict.as_str().to_string()
                        }),
                ),
        )
        .child(
            div()
                .px(px(12.0))
                .py(px(9.0))
                .rounded(px(5.0))
                .bg(rgb(RECESS_BG))
                .border_1()
                .border_color(rgb(BORDER))
                .flex()
                .flex_wrap()
                .items_center()
                .justify_between()
                .gap(px(12.0))
                .child(metric_cell("Sell Now", &format_compact_val(it.as_is_d, cpd), TEXT_SOFT))
                .child(metric_cell("Craft EV", &format_compact_val(it.opt_ev_d, cpd), GOLD_HI))
                .child(metric_cell(
                    "Expected Profit",
                    &format_compact_signed(it.net_gain_d, cpd),
                    if it.net_gain_d > 0.05 { GREEN } else { MUTED },
                ))
                .child(metric_cell("Cost", &format_compact_val(it.step_cost_d, cpd), MUTED)),
        )
        .child(
            div()
                .w_full()
                .min_w_0()
                .overflow_hidden()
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
                        .w_full()
                        .min_w_0()
                        .whitespace_normal()
                        .text_size(px(13.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgb(TEXT))
                        .child(it.best_move.clone()),
                )
                .when(!it.summary_line.is_empty(), |d| {
                    d.child(
                        div()
                            .w_full()
                            .min_w_0()
                            .whitespace_normal()
                            .text_size(px(12.0))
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
            .gap(px(3.0));
        for m in mods.iter().take(8) {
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
                    .text_size(px(12.0))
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
                            this.craft_lab_unread = false;
                            let _ = this.cmd_tx.send(WebCmd::SolveCraftText {
                                text: open_text.clone(),
                            });
                            this.show_toast("Opened item in Craft Lab…", GOLD);
                            cx.notify();
                        }),
                    ),
                )
            })
            .child(
                poe_btn("cs-copy-price")
                    .child(format!("Copy {copy_price}"))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(copy_price.clone()));
                        this.show_toast(format!("Copied \"{copy_price}\" to clipboard"), GREEN);
                        cx.notify();
                    })),
            )
            .child(
                poe_btn("cs-toggle-done")
                    .child(if is_done { "Undo Done" } else { "✓ Done" })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let now_done = this.merchant_ui.craft_stash.toggle_done_local(&toggle_id);
                        let _ = this.cmd_tx.send(WebCmd::ToggleCraftStashDone {
                            id: toggle_id.clone(),
                        });
                        this.show_toast(
                            if now_done {
                                "Marked item done"
                            } else {
                                "Re-opened item"
                            },
                            if now_done { GREEN } else { AMBER },
                        );
                        cx.notify();
                    })),
            ),
    );

    card
}

#[allow(clippy::too_many_arguments)]
fn render_sweep_queue(
    tab_items: &[&CraftStashItem],
    selected_id: Option<&str>,
    done_set: &HashSet<String>,
    filter: CraftStashSweepFilter,
    cutoff: MinCraftCutoff,
    min_net_div: f64,
    sort_mode: CraftStashSort,
    query_low: &str,
    cpd: f64,
    cx: &mut Context<LedgerApp>,
) -> Div {
    let mut list: Vec<&CraftStashItem> = tab_items
        .iter()
        .copied()
        .filter(|it| {
            effective_matches_filter_with_min_net(filter, it, cutoff, min_net_div, cpd)
                && craft_stash_matches_search(it, query_low)
        })
        .collect();
    sort_craft_stash_items(&mut list, sort_mode, done_set);

    let remaining = list.iter().filter(|it| !done_set.contains(&it.id)).count();

    let mut rows = div().flex().flex_col().gap(px(5.0));
    if list.is_empty() {
        rows = rows.child(
            div()
                .text_size(px(12.5))
                .text_color(rgb(MUTED))
                .child("No items match this filter."),
        );
    } else {
        for (idx, it) in list.iter().take(18).enumerate() {
            let is_done = done_set.contains(&it.id);
            let is_sel = selected_id == Some(it.id.as_str());
            let eff_verdict = effective_verdict_with_min_net(it, cutoff, min_net_div, cpd);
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
                                    .text_size(px(11.0))
                                    .text_color(rgb(DIM))
                                    .child(it.coord_compact()),
                            )
                            .child(
                                div()
                                    .font_family("Consolas")
                                    .text_size(px(11.0))
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(rgb(col))
                                    .child(row_tag),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .text_size(px(12.0))
                                    .text_color(rgb(if is_done { DIM } else { TEXT }))
                                    .truncate()
                                    .child(it.display_label()),
                            ),
                    )
                    .child(
                        div()
                            .flex_shrink_0()
                            .font_family("Consolas")
                            .text_size(px(11.5))
                            .font_weight(FontWeight::BOLD)
                            .text_color(rgb(col))
                            .child(right_val),
                    ),
            );
        }
    }

    let mut sort_pills = div().flex().flex_wrap().items_center().gap(px(4.0));
    for (si, opt) in CraftStashSort::ALL.iter().copied().enumerate() {
        let active = sort_mode == opt;
        sort_pills = sort_pills.child(
            div()
                .id(("cs-sort-pill", si))
                .px(px(7.5))
                .py(px(2.5))
                .rounded(px(3.5))
                .cursor_pointer()
                .border_1()
                .bg(rgb(if active { GOLD_DARK } else { RECESS_BG }))
                .border_color(rgb(if active { GOLD } else { BORDER }))
                .text_size(px(11.0))
                .font_weight(if active {
                    FontWeight::SEMIBOLD
                } else {
                    FontWeight::NORMAL
                })
                .text_color(rgb(if active { GOLD_HI } else { MUTED }))
                .hover(|s| s.border_color(rgb(GOLD)).text_color(rgb(TEXT)))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.merchant_ui.craft_stash.sort_mode = opt;
                    cx.notify();
                }))
                .child(opt.label()),
        );
    }

    poe_card()
        .p(px(14.0))
        .flex()
        .flex_col()
        .gap(px(9.0))
        .child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .child(card_heading(&format!("{remaining} items to handle")))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(5.0))
                        .child(
                            div()
                                .text_size(px(11.0))
                                .text_color(rgb(DIM))
                                .child("Sort:"),
                        )
                        .child(sort_pills),
                ),
        )
        .child(rows)
}

fn metric_cell(label: &str, value: &str, val_col: u32) -> Div {
    div()
        .flex()
        .flex_col()
        .gap(px(2.0))
        .child(
            div()
                .text_size(px(11.0))
                .text_color(rgb(MUTED))
                .child(label.to_string()),
        )
        .child(
            div()
                .font_family("Consolas")
                .text_size(px(15.0))
                .font_weight(FontWeight::BOLD)
                .text_color(rgb(val_col))
                .child(value.to_string()),
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mk_item(id: &str, verdict: CraftVerdict, as_is_d: f64, opt_ev_d: f64) -> CraftStashItem {
        CraftStashItem {
            id: id.into(),
            name: format!("Item {id}"),
            base: "Sekhema Sandals".into(),
            rarity: "Rare".into(),
            ilvl: 82,
            slot: "Boots (INT)".into(),
            tab: "Craft".into(),
            x: 0,
            y: 0,
            w: 2,
            h: 2,
            price_tag: "999 wisdom".into(),
            verdict,
            orb_bucket: OrbBucket::ExaltOmen,
            short_tag: "EXALT".into(),
            as_is_d,
            opt_ev_d,
            net_gain_d: (opt_ev_d - as_is_d).max(0.0),
            step_cost_d: 0.05,
            best_move: "Exalt Suffix".into(),
            top_kind: "EXALT_S".into(),
            summary_line: String::new(),
            item_text: String::new(),
        }
    }

    #[test]
    fn min_cutoff_roundtrips_with_settings_div() {
        assert_eq!(MinCraftCutoff::from_setting_div(0.0), MinCraftCutoff::TwoChaos);
        assert_eq!(MinCraftCutoff::from_setting_div(0.25), MinCraftCutoff::QuarterDiv);
        assert_eq!(MinCraftCutoff::from_setting_div(0.5), MinCraftCutoff::HalfDiv);
        assert_eq!(MinCraftCutoff::from_setting_div(1.0), MinCraftCutoff::OneDiv);
    }

    #[test]
    fn effective_verdict_demotes_low_net_gain_craft_items_matching_f7_hud() {
        // Low net gain (+0.10d < 0.50d) with low as_is (0.05d < 2c junk floor) -> Junk
        let low = mk_item("a", CraftVerdict::Craft, 0.05, 0.15);
        assert_eq!(effective_verdict(&low, MinCraftCutoff::HalfDiv), CraftVerdict::Junk);

        // High net gain (+1.30d >= 0.50d) -> remains Craft
        let high = mk_item("b", CraftVerdict::Craft, 0.2, 1.5);
        assert_eq!(effective_verdict(&high, MinCraftCutoff::HalfDiv), CraftVerdict::Craft);

        // High total EV (2.15d) but tiny net gain (+0.15d < 0.50d cutoff) with as_is >= junk floor
        // MUST demote to Sell (matching F7 HUD `item.net_gain_d < eff_min_gain`), NOT stay Craft!
        let penny = mk_item("c", CraftVerdict::Craft, 2.0, 2.15);
        assert_eq!(
            effective_verdict_with_min_net(&penny, MinCraftCutoff::HalfDiv, 0.0, 22.5),
            CraftVerdict::Sell
        );
        // Under "Any" cutoff (0.0d), penny craft stays Craft unless global min_craft_net_div demotes it
        assert_eq!(
            effective_verdict_with_min_net(&penny, MinCraftCutoff::TwoChaos, 0.0, 22.5),
            CraftVerdict::Craft
        );
        assert_eq!(
            effective_verdict_with_min_net(&penny, MinCraftCutoff::TwoChaos, 1.5, 22.5),
            CraftVerdict::Sell
        );
        let big = mk_item("d", CraftVerdict::Craft, 2.0, 5.0);
        assert_eq!(
            effective_verdict_with_min_net(&big, MinCraftCutoff::HalfDiv, 1.5, 22.5),
            CraftVerdict::Craft
        );
    }

    #[test]
    fn craft_stash_search_and_sort_modes_work() {
        let mut a = mk_item("a", CraftVerdict::Craft, 1.0, 4.0);
        a.slot = "Ring".into();
        a.step_cost_d = 0.5;
        a.best_move = "Preserved Rib".into();
        a.x = 5;
        a.y = 2;

        let mut b = mk_item("b", CraftVerdict::Sell, 8.0, 8.0);
        b.slot = "Amulet".into();
        b.step_cost_d = 0.01;
        b.best_move = "Sell As-Is".into();
        b.x = 1;
        b.y = 0;

        assert!(craft_stash_matches_search(&a, "preserved"));
        assert!(craft_stash_matches_search(&a, "ring"));
        assert!(!craft_stash_matches_search(&a, "amulet"));

        let done = HashSet::new();
        let mut list = vec![&a, &b];
        sort_craft_stash_items(&mut list, CraftStashSort::AsIs, &done);
        assert_eq!(list[0].id, "b");
        sort_craft_stash_items(&mut list, CraftStashSort::NetGain, &done);
        assert_eq!(list[0].id, "a");
        sort_craft_stash_items(&mut list, CraftStashSort::Cost, &done);
        assert_eq!(list[0].id, "b");
        sort_craft_stash_items(&mut list, CraftStashSort::Slot, &done);
        assert_eq!(list[0].id, "b");
        sort_craft_stash_items(&mut list, CraftStashSort::Grid, &done);
        assert_eq!(list[0].id, "b");
    }

    #[test]
    fn quad_grid_narrow_w1_tiles_use_compact_non_clipping_glyphs() {
        let mut junk_tall = mk_item("j1", CraftVerdict::Junk, 0.05, 0.05);
        junk_tall.w = 1;
        junk_tall.h = 3;
        assert_eq!(
            craft_stash_tile_labels(&junk_tall, CraftVerdict::Junk, false, 24, 30.0),
            ("×".to_string(), None)
        );
        assert_eq!(
            craft_stash_tile_labels(&junk_tall, CraftVerdict::Junk, false, 12, 30.0),
            ("JUNK".to_string(), None)
        );

        let mut craft_tall = mk_item("c1", CraftVerdict::Craft, 0.5, 1.0);
        craft_tall.w = 1;
        craft_tall.h = 2;
        assert_eq!(
            craft_stash_tile_labels(&craft_tall, CraftVerdict::Craft, false, 24, 30.0),
            ("+".to_string(), None)
        );
        craft_tall.net_gain_d = 2.5;
        assert_eq!(
            craft_stash_tile_labels(&craft_tall, CraftVerdict::Craft, false, 24, 30.0),
            ("★".to_string(), None)
        );
        // 2-wide quad tile has 48px width and keeps full tag + net gain
        craft_tall.w = 2;
        let (lbl2, sub2) =
            craft_stash_tile_labels(&craft_tall, CraftVerdict::Craft, false, 24, 30.0);
        assert_eq!(lbl2, "EXALT");
        assert!(sub2.is_some());

        // Narrow SELL tile keeps 2-char price (e.g. "2d") and falls back to "$" for wider strings
        let mut sell_short = mk_item("s1", CraftVerdict::Sell, 2.0, 2.0);
        sell_short.w = 1;
        sell_short.h = 3;
        assert_eq!(
            craft_stash_tile_labels(&sell_short, CraftVerdict::Sell, false, 24, 30.0),
            ("2d".to_string(), None)
        );
        let mut sell_long = mk_item("s2", CraftVerdict::Sell, 1.5, 1.5);
        sell_long.w = 1;
        sell_long.h = 3;
        assert_eq!(
            craft_stash_tile_labels(&sell_long, CraftVerdict::Sell, false, 24, 30.0),
            ("$".to_string(), None)
        );
        assert_eq!(
            craft_stash_tile_labels(&sell_long, CraftVerdict::Sell, true, 24, 30.0),
            ("✓".to_string(), None)
        );
    }

    #[test]
    fn extract_mod_preview_filters_raw_headers_notes_and_merged_placeholders() {
        let txt = "Item Class: Body Armours\nRarity: Rare\nTest Robe\nVile Robe\n\
--------\n\
Energy Shield: 950\n\
--------\n\
Item Level: 82\n\
--------\n\
{ Prefix Modifier \"Resplendent\" (Tier: 1) }\n\
+94 to maximum Energy Shield\n\
{ Prefix Modifier \"Seraphim's\" (Tier: 2) }\n\
(merged modifier — value included above)\n\
{ Suffix Modifier \"of Tzteosh\" (Tier: 1) }\n\
+44% to Fire Resistance\n\
--------\n\
Note: ~b/o 999 wisdom\n";
        let mods = extract_mod_preview(txt);
        assert_eq!(
            mods,
            vec![
                "+94 to maximum Energy Shield".to_string(),
                "+44% to Fire Resistance".to_string(),
            ]
        );
    }

    #[test]
    fn unpriced_check_items_render_chk_label_and_are_excluded_from_sell_filter() {
        let mut chk = mk_item("chk-1", CraftVerdict::Sell, 0.0, 0.0);
        chk.short_tag = "CHK".into();
        chk.top_kind = "CHECK".into();
        chk.orb_bucket = OrbBucket::Other;
        chk.w = 2;
        chk.h = 2;

        assert!(is_unpriced_check_item(&chk));
        assert_eq!(
            craft_stash_tile_labels(&chk, CraftVerdict::Sell, false, 12, 25.0),
            ("CHK".to_string(), None)
        );
        chk.w = 1;
        assert_eq!(
            craft_stash_tile_labels(&chk, CraftVerdict::Sell, false, 24, 25.0),
            ("?".to_string(), None)
        );
        assert!(
            !effective_matches_filter_with_min_net(
                CraftStashSweepFilter::SellAsIs,
                &chk,
                MinCraftCutoff::TwoChaos,
                0.0,
                25.0
            ),
            "unpriced CHK items must not flood the SellAsIs filter"
        );
        assert!(effective_matches_filter_with_min_net(
            CraftStashSweepFilter::All,
            &chk,
            MinCraftCutoff::TwoChaos,
            0.0,
            25.0
        ));
    }
}
