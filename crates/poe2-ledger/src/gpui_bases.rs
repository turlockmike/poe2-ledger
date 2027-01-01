//! Native GPUI (`gpui 0.2.2`) **Bases** tab for `PoE2 Crafting Bench`.
//!
//! PoE Overlay II-inspired matte obsidian browser for all Normal & Exceptional crafting bases
//! across item levels (`normal_base_prices.json`), overlaid with cached Bellman/MDP crafting
//! profitability (`base_craft_scan.json`), non-blocking background batch & single-base scans,
//! 1-click Trade2 buy links, and direct Craft Lab handoff.

#![cfg(windows)]

use crate::gpui_app::{
    AMBER, ActiveTab, BORDER, DIM, GOLD, GOLD_DARK, GOLD_HI, GREEN, LedgerApp, MUTED, RECESS_BG,
    RED, TEXT, TEXT_SOFT, col_sort_btn, poe_btn, poe_primary_btn, poe_seg, seg_btn, status_pill,
};
use crate::gpui_ledger::CurrencyUnit;
use crate::gpui_primitives::{
    BLUE, FONT_DISPLAY, FONT_MONO, FONT_UI, badge_chip, poe_surface, row_divider,
    shortcut_hint_strip, trade_link_btn,
};
use crate::theme_presets::fmt_comma_int;
use crate::web::WebCmd;
use chrono::{DateTime, Utc};
use gpui::{
    BoxShadow, Context, Div, FontWeight, KeyDownEvent, MouseButton, SharedString, Window, div,
    point, prelude::*, px, rgb, rgba,
};
use poe2_core::market::NinjaClient;
use poe2_core::state::league_state_dir;
use poe2_craft_solver::base_items::base_items_db;
use poe2_craft_solver::{Poe2Db, normal_max_sockets, strip_base_prefixes};
use poe2_merchant::base_scanner::{
    BASE_CRAFT_SCAN_SCHEMA_VERSION, BaseCraftEvaluation, BaseCraftScanCache, BaseScanKey,
    BaseScanOptions, DEFAULT_BASE_SCAN_LIMIT, DEFAULT_BASE_SCAN_MIN_LISTED,
    build_normal_base_trade2_url, evaluate_single_normal_base, load_base_craft_scan_cached_arc,
    scan_normal_bases, synthesize_normal_base_text,
};
use poe2_merchant::normal_bases::{NormalBasePriceEntry, load_normal_base_prices_cached_arc};
use poe2_merchant::paths::base_craft_scan_path;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

const VISIBLE_ROW_LIMIT: usize = 80;

// Strict aligned table column widths (header == every row)
const COL_ILVL_W: f32 = 128.0;
const COL_BASE_PRICE_W: f32 = 90.0;
const COL_BEST_CRAFT_W: f32 = 158.0;
const COL_EV_W: f32 = 86.0;
const COL_NET_W: f32 = 94.0;
const COL_ROI_W: f32 = 76.0;
const COL_LISTED_W: f32 = 56.0;
const COL_BUY_W: f32 = 64.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum BasesKindFilter {
    #[default]
    All,
    Exceptional,
    Normal,
}

impl BasesKindFilter {
    pub(crate) const ALL: [Self; 3] = [Self::All, Self::Exceptional, Self::Normal];

    pub(crate) const fn label(self) -> &'static str {
        match self {
            Self::All => "All",
            Self::Exceptional => "Exceptional",
            Self::Normal => "Normal",
        }
    }

    pub(crate) const fn matches(self, exceptional: bool) -> bool {
        match self {
            Self::All => true,
            Self::Exceptional => exceptional,
            Self::Normal => !exceptional,
        }
    }

    pub(crate) const fn to_scan_filter(self) -> Option<bool> {
        match self {
            Self::All => None,
            Self::Exceptional => Some(true),
            Self::Normal => Some(false),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum BasesIlvlFilter {
    #[default]
    All,
    I75,
    I80,
    I81,
    I82,
    I83,
}

impl BasesIlvlFilter {
    pub(crate) const ALL: [Self; 6] = [
        Self::All,
        Self::I75,
        Self::I80,
        Self::I81,
        Self::I82,
        Self::I83,
    ];

    pub(crate) const fn label(self) -> &'static str {
        match self {
            Self::All => "All",
            Self::I75 => "75+",
            Self::I80 => "80",
            Self::I81 => "81",
            Self::I82 => "82",
            Self::I83 => "83+",
        }
    }

    pub(crate) const fn matches(self, ilvl_min: u32) -> bool {
        match self {
            Self::All => true,
            Self::I75 => ilvl_min >= 75,
            Self::I80 => ilvl_min == 80,
            Self::I81 => ilvl_min == 81,
            Self::I82 => ilvl_min == 82,
            Self::I83 => ilvl_min >= 83,
        }
    }

    pub(crate) const fn scan_min_ilvl(self) -> u32 {
        match self {
            Self::All | Self::I75 => 75,
            Self::I80 => 80,
            Self::I81 => 81,
            Self::I82 => 82,
            Self::I83 => 83,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum BasesSortCol {
    #[default]
    Net,
    Roi,
    BasePrice,
    Ev,
    Listed,
    Ilvl,
    Name,
}

#[derive(Debug)]
pub struct BasesUiState {
    pub(crate) slot: Option<String>,
    pub(crate) kind: BasesKindFilter,
    pub(crate) ilvl: BasesIlvlFilter,
    pub(crate) profitable_only: bool,
    pub(crate) min_listed: u32,
    pub(crate) search_query: String,
    pub(crate) sort_col: BasesSortCol,
    pub(crate) sort_desc: bool,
    pub(crate) expanded_key: Option<String>,
    pub(crate) scanning: Arc<AtomicBool>,
    pub(crate) scan_status: Arc<Mutex<Option<String>>>,
    pub(crate) scan_seq: Arc<AtomicU64>,
    pub(crate) last_seen_scan_seq: u64,
    pub(crate) analyzing_key: Arc<Mutex<Option<String>>>,
}

impl Default for BasesUiState {
    fn default() -> Self {
        Self {
            slot: None,
            kind: BasesKindFilter::All,
            ilvl: BasesIlvlFilter::All,
            profitable_only: false,
            min_listed: DEFAULT_BASE_SCAN_MIN_LISTED,
            search_query: String::new(),
            sort_col: BasesSortCol::Net,
            sort_desc: true,
            expanded_key: None,
            scanning: Arc::new(AtomicBool::new(false)),
            scan_status: Arc::new(Mutex::new(None)),
            scan_seq: Arc::new(AtomicU64::new(0)),
            last_seen_scan_seq: 0,
            analyzing_key: Arc::new(Mutex::new(None)),
        }
    }
}

impl BasesUiState {
    /// Returns `true` if a background batch scan or single-base evaluation completed since last poll.
    pub(crate) fn poll_background_changed(&mut self) -> bool {
        let cur = self.scan_seq.load(Ordering::Acquire);
        if cur != self.last_seen_scan_seq {
            self.last_seen_scan_seq = cur;
            true
        } else {
            false
        }
    }

    pub(crate) fn is_scanning(&self) -> bool {
        self.scanning.load(Ordering::Acquire)
    }

    pub(crate) fn current_status(&self) -> Option<String> {
        self.scan_status
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    pub(crate) fn current_analyzing_key(&self) -> Option<String> {
        self.analyzing_key
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    pub(crate) fn toggle_sort(&mut self, col: BasesSortCol, default_desc: bool) {
        if self.sort_col == col {
            self.sort_desc = !self.sort_desc;
        } else {
            self.sort_col = col;
            self.sort_desc = default_desc;
        }
    }
}

/// Pure view-model row joining a live [`NormalBasePriceEntry`] with any cached
/// [`BaseCraftEvaluation`].
#[derive(Debug, Clone)]
pub(crate) struct BaseRowView {
    pub key: String,
    pub entry: NormalBasePriceEntry,
    pub base_type: String,
    pub slot_key: String,
    pub ilvl_min: u32,
    pub exceptional: bool,
    pub sockets: u32,
    pub normal_max_sockets: u32,
    pub max_quality: u32,
    pub total_listed: u32,
    pub base_price_div: f64,
    pub eval: Option<BaseCraftEvaluation>,
}

impl BaseRowView {
    #[inline]
    pub(crate) fn is_profitable(&self) -> bool {
        self.eval
            .as_ref()
            .is_some_and(|e| e.expected_net_div > 0.0 && !e.confidence_gated)
    }

    pub(crate) fn ilvl_chip_label(&self) -> String {
        if self.ilvl_min <= 1 {
            "<75".to_string()
        } else if self.ilvl_min == 75 || self.ilvl_min >= 83 {
            format!("i{}+", self.ilvl_min)
        } else {
            format!("i{}", self.ilvl_min)
        }
    }

    pub(crate) fn variant_badge_label(&self) -> String {
        if !self.exceptional {
            return "Normal".to_string();
        }
        let is_sock = self.sockets > self.normal_max_sockets;
        let is_qual = self.max_quality > 20;
        match (is_sock, is_qual) {
            (true, true) => format!("EXC {}S Q21+", self.sockets),
            (true, false) => format!("EXC {}S", self.sockets),
            (false, true) => {
                if self.max_quality <= 30 {
                    format!("EXC Q{}%", self.max_quality)
                } else {
                    "EXC Q21+".to_string()
                }
            }
            (false, false) => "EXC".to_string(),
        }
    }

    pub(crate) fn trade_url(&self, league: &str) -> String {
        if let Some(ref ev) = self.eval
            && !ev.trade_url.trim().is_empty()
        {
            return ev.trade_url.clone();
        }
        build_normal_base_trade2_url(
            league,
            &self.base_type,
            self.ilvl_min,
            self.sockets,
            self.normal_max_sockets,
            self.max_quality,
            self.exceptional,
        )
    }

    pub(crate) fn craft_lab_item_text(&self) -> String {
        if let Some(ref ev) = self.eval
            && !ev.item_text.trim().is_empty()
        {
            return ev.item_text.clone();
        }
        synthesize_normal_base_text(
            &self.base_type,
            &self.slot_key,
            self.ilvl_min,
            self.sockets,
            self.normal_max_sockets,
            self.max_quality,
            self.exceptional,
            base_items_db(),
        )
    }
}

/// Summary entry for one slot in the Left Slot Rail.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct SlotRailSummary {
    pub slot_key: String,
    pub variant_count: usize,
    pub profitable_count: usize,
    pub total_listed: u64,
}

/// True for non-craftable classes (`waystone`, `trial-coin`, `flask`, `charm`, `currency`, `gem`).
pub(crate) fn is_non_craftable_slot(slot_key: &str) -> bool {
    let low = slot_key.trim().to_ascii_lowercase();
    if low.is_empty() {
        return true;
    }
    low.contains("waystone")
        || low.contains("trial-coin")
        || low.contains("trial coin")
        || low.contains("ultimatum")
        || low.contains("barya")
        || low.contains("flask")
        || low.contains("charm")
        || low.contains("currency")
        || low.contains("gem")
}

/// Liquidity-calibrated base clearing floor from a raw [`NormalBasePriceEntry`].
pub(crate) fn clearing_price_from_entry(entry: &NormalBasePriceEntry) -> f64 {
    [
        entry.p25_div,
        entry.fresh_24h_median_div,
        entry.median_div,
        entry.p10_div,
        entry.min_div,
    ]
    .into_iter()
    .flatten()
    .find(|v| v.is_finite() && *v > 0.0)
    .unwrap_or(0.0)
}

/// Join deduplicated [`NormalBasePriceEntry`] rows with cached [`BaseCraftEvaluation`]s.
pub(crate) fn build_base_rows(
    entries: &[NormalBasePriceEntry],
    scan_cache: &BaseCraftScanCache,
) -> Vec<BaseRowView> {
    let eval_map = scan_cache.by_key_map();
    let mut dedup: HashMap<String, &NormalBasePriceEntry> = HashMap::with_capacity(entries.len());
    for entry in entries {
        if entry.sample_count == 0 {
            continue;
        }
        let key = BaseScanKey::from_entry(entry).canonical_key();
        let replace = dedup.get(&key).is_none_or(|prev| {
            (entry.sample_count, entry.total_listed) > (prev.sample_count, prev.total_listed)
        });
        if replace {
            dedup.insert(key, entry);
        }
    }

    let mut rows = Vec::with_capacity(dedup.len());
    for (key, entry) in dedup {
        let eval = eval_map.get(&key).copied().cloned();
        let base_type = eval
            .as_ref()
            .map(|e| e.base_type.clone())
            .unwrap_or_else(|| strip_base_prefixes(&entry.base_type).trim().to_string());
        let slot_key = eval
            .as_ref()
            .map(|e| e.slot_key.clone())
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| entry.slot_key.trim().to_string());
        let sockets = entry.effective_sockets();
        let norm_max = if entry.normal_max_sockets > 0 {
            entry.normal_max_sockets
        } else {
            u32::from(normal_max_sockets(&slot_key))
        };
        let max_quality = entry.max_quality.max(20);
        let base_price_div = eval
            .as_ref()
            .map(|e| e.base_price_div)
            .filter(|v| v.is_finite() && *v > 0.0)
            .unwrap_or_else(|| clearing_price_from_entry(entry));

        rows.push(BaseRowView {
            key,
            entry: entry.clone(),
            base_type,
            slot_key,
            ilvl_min: entry.ilvl_min,
            exceptional: entry.exceptional,
            sockets,
            normal_max_sockets: norm_max,
            max_quality,
            total_listed: entry.total_listed,
            base_price_div,
            eval,
        });
    }
    rows
}

/// Build the ordered Left Slot Rail summaries: sorted by profitable count desc, then total listed desc.
/// Non-craftable slots (`waystone`, `trial-coin`, `flask`, `charm`, etc.) are skipped unless `search_active`.
pub(crate) fn build_slot_rail_summaries(
    rows: &[BaseRowView],
    search_active: bool,
) -> Vec<SlotRailSummary> {
    let mut by_slot: HashMap<&str, (usize, usize, u64)> = HashMap::new();
    for r in rows {
        if !search_active && is_non_craftable_slot(&r.slot_key) {
            continue;
        }
        if r.slot_key.trim().is_empty() {
            continue;
        }
        let acc = by_slot.entry(r.slot_key.as_str()).or_insert((0, 0, 0));
        acc.0 += 1;
        if r.is_profitable() {
            acc.1 += 1;
        }
        acc.2 += u64::from(r.total_listed);
    }
    let mut out: Vec<SlotRailSummary> = by_slot
        .into_iter()
        .map(
            |(slot_key, (variant_count, profitable_count, total_listed))| SlotRailSummary {
                slot_key: slot_key.to_string(),
                variant_count,
                profitable_count,
                total_listed,
            },
        )
        .collect();
    out.sort_by(|a, b| {
        b.profitable_count
            .cmp(&a.profitable_count)
            .then_with(|| b.total_listed.cmp(&a.total_listed))
            .then_with(|| a.slot_key.cmp(&b.slot_key))
    });
    out
}

/// Filter and sort base rows deterministically according to the active UI controls.
#[allow(clippy::too_many_arguments)]
pub(crate) fn filter_and_sort_base_rows<'a>(
    rows: &'a [BaseRowView],
    slot_filter: Option<&str>,
    kind: BasesKindFilter,
    ilvl: BasesIlvlFilter,
    profitable_only: bool,
    min_listed: u32,
    search_query: &str,
    sort_col: BasesSortCol,
    sort_desc: bool,
) -> Vec<&'a BaseRowView> {
    let q = search_query.trim().to_ascii_lowercase();
    let search_active = !q.is_empty();

    let mut out: Vec<&'a BaseRowView> = rows
        .iter()
        .filter(|r| {
            if !search_active && slot_filter.is_none() && is_non_craftable_slot(&r.slot_key) {
                return false;
            }
            if let Some(slot) = slot_filter
                && !r.slot_key.eq_ignore_ascii_case(slot)
            {
                return false;
            }
            if !kind.matches(r.exceptional) {
                return false;
            }
            if !ilvl.matches(r.ilvl_min) {
                return false;
            }
            if r.total_listed < min_listed {
                return false;
            }
            if profitable_only && !r.is_profitable() {
                return false;
            }
            if search_active {
                let hit = r.base_type.to_ascii_lowercase().contains(&q)
                    || r.slot_key.to_ascii_lowercase().contains(&q)
                    || r.variant_badge_label().to_ascii_lowercase().contains(&q)
                    || r.eval
                        .as_ref()
                        .is_some_and(|e| e.best_action.to_ascii_lowercase().contains(&q));
                if !hit {
                    return false;
                }
            }
            true
        })
        .collect();

    let eval_tier = |r: &BaseRowView| -> u8 {
        match r.eval.as_ref() {
            Some(e) if !e.confidence_gated => 2,
            Some(_) => 1,
            None => 0,
        }
    };

    out.sort_by(|a, b| {
        let primary = match sort_col {
            BasesSortCol::Net => {
                // Keep confidence-passing scanned entries ahead of gated/unscanned entries
                let tier_ord = eval_tier(b).cmp(&eval_tier(a));
                if tier_ord != std::cmp::Ordering::Equal {
                    return tier_ord;
                }
                let av = a.eval.as_ref().map_or(f64::NEG_INFINITY, |e| e.expected_net_div);
                let bv = b.eval.as_ref().map_or(f64::NEG_INFINITY, |e| e.expected_net_div);
                let ord = av.total_cmp(&bv);
                if sort_desc { ord.reverse() } else { ord }
            }
            BasesSortCol::Roi => {
                let tier_ord = eval_tier(b).cmp(&eval_tier(a));
                if tier_ord != std::cmp::Ordering::Equal {
                    return tier_ord;
                }
                let av = a.eval.as_ref().map_or(f64::NEG_INFINITY, |e| e.roi_pct);
                let bv = b.eval.as_ref().map_or(f64::NEG_INFINITY, |e| e.roi_pct);
                let ord = av.total_cmp(&bv);
                if sort_desc { ord.reverse() } else { ord }
            }
            BasesSortCol::Ev => {
                let scanned_ord = b.eval.is_some().cmp(&a.eval.is_some());
                if scanned_ord != std::cmp::Ordering::Equal {
                    return scanned_ord;
                }
                let av = a
                    .eval
                    .as_ref()
                    .map_or(f64::NEG_INFINITY, |e| e.expected_value_div);
                let bv = b
                    .eval
                    .as_ref()
                    .map_or(f64::NEG_INFINITY, |e| e.expected_value_div);
                let ord = av.total_cmp(&bv);
                if sort_desc { ord.reverse() } else { ord }
            }
            BasesSortCol::BasePrice => {
                let ord = a.base_price_div.total_cmp(&b.base_price_div);
                if sort_desc { ord.reverse() } else { ord }
            }
            BasesSortCol::Listed => {
                let ord = a.total_listed.cmp(&b.total_listed);
                if sort_desc { ord.reverse() } else { ord }
            }
            BasesSortCol::Ilvl => {
                let ord = a.ilvl_min.cmp(&b.ilvl_min);
                if sort_desc { ord.reverse() } else { ord }
            }
            BasesSortCol::Name => {
                let ord = a.base_type.cmp(&b.base_type);
                if sort_desc { ord.reverse() } else { ord }
            }
        };

        primary
            .then_with(|| b.total_listed.cmp(&a.total_listed))
            .then_with(|| b.ilvl_min.cmp(&a.ilvl_min))
            .then_with(|| a.base_type.cmp(&b.base_type))
            .then_with(|| a.key.cmp(&b.key))
    });

    out
}

fn resolve_poe2db_path(state_dir: &Path, data_dir: Option<&Path>, league: &str) -> Option<PathBuf> {
    let league_path = league_state_dir(state_dir, league).join("poe2db_1_0.json");
    if league_path.is_file() {
        return Some(league_path);
    }
    let state_path = state_dir.join("poe2db_1_0.json");
    if state_path.is_file() {
        return Some(state_path);
    }
    if let Some(d) = data_dir {
        let data_path = d.join("poe2db_1_0.json");
        if data_path.is_file() {
            return Some(data_path);
        }
    }
    None
}

fn now_epoch_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn format_utc_now(epoch_secs: u64) -> String {
    if epoch_secs > 0
        && let Some(dt) = DateTime::<Utc>::from_timestamp(epoch_secs as i64, 0)
    {
        return dt.format("%Y-%m-%dT%H:%M:%SZ").to_string();
    }
    Utc::now().format("%Y-%m-%dT%H:%M:%SZ").to_string()
}

fn fmt_signed_currency(unit: CurrencyUnit, delta_div: f64, cpd: f64, epd: f64) -> (String, &'static str) {
    if !delta_div.is_finite() || delta_div.abs() < 1e-4 {
        let f = unit.format_value(0.0, cpd, epd);
        return ("0".to_string(), f.currency.icon_name());
    }
    let sign = if delta_div > 0.0 { "+" } else { "-" };
    let fmt = unit.format_value(delta_div.abs(), cpd, epd);
    (format!("{sign}{}", fmt.amount_text), fmt.currency.icon_name())
}

fn badge_style_for_move(badge: &str, confidence_gated: bool) -> (u32, u32, u32) {
    if confidence_gated || badge.eq_ignore_ascii_case("LOW_CONF") {
        return (AMBER, 0x241b0c, 0x664e22);
    }
    match badge.to_ascii_uppercase().as_str() {
        "MAGIC" | "TRANSMUTE" => (BLUE, 0x101c28, 0x294c6b),
        "ALCHEMY" | "RARE" => (GOLD_HI, GOLD_DARK, GOLD),
        "MDP" | "CRAFT" | "EXALT" | "DESECRATE" | "ESSENCE" => (GREEN, 0x0e2418, 0x23593a),
        _ => (MUTED, 0x161411, BORDER),
    }
}

struct BoolResetGuard(Arc<AtomicBool>);
impl Drop for BoolResetGuard {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}

struct KeyClearGuard(Arc<Mutex<Option<String>>>);
impl Drop for KeyClearGuard {
    fn drop(&mut self) {
        if let Ok(mut g) = self.0.lock() {
            *g = None;
        }
    }
}

impl LedgerApp {
    /// Launch a non-blocking background batch profit scan for the current filter scope (or top
    /// 120 liquid craftable bases when `All Slots` is selected).
    pub(crate) fn trigger_bases_batch_scan(&mut self, cx: &mut Context<Self>) {
        if self
            .bases_ui
            .scanning
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_err()
        {
            self.show_toast("Base profit scan already running…", AMBER);
            cx.notify();
            return;
        }

        let state_dir = self.state_dir.clone();
        let data_dir = self.data_dir.clone();
        let league = self.snap.league.clone();
        let league_dir = league_state_dir(&state_dir, &league);
        let fallback_cpd = self.snap.chaos_per_div;
        let fallback_epd = self.snap.ex_per_div;

        let opts = BaseScanOptions {
            slot_filter: self.bases_ui.slot.clone(),
            min_listed: self.bases_ui.min_listed.max(1),
            min_ilvl: self.bases_ui.ilvl.scan_min_ilvl(),
            exceptional_filter: self.bases_ui.kind.to_scan_filter(),
            limit: DEFAULT_BASE_SCAN_LIMIT,
        };

        let scanning = Arc::clone(&self.bases_ui.scanning);
        let status_arc = Arc::clone(&self.bases_ui.scan_status);
        let seq_arc = Arc::clone(&self.bases_ui.scan_seq);
        let scope_lbl = opts
            .slot_filter
            .clone()
            .unwrap_or_else(|| "top 120 liquid bases".to_string());

        if let Ok(mut g) = status_arc.lock() {
            *g = Some(format!("Scanning {scope_lbl}…"));
        }
        self.show_toast(format!("Scanning profit crafts for {scope_lbl}…"), GOLD);
        cx.notify();

        let (done_tx, done_rx) = futures::channel::oneshot::channel::<(String, u32)>();

        std::thread::Builder::new()
            .name("poe2-bases-scan".into())
            .spawn(move || {
                let _reset = BoolResetGuard(scanning);
                let result: Result<(String, u32), String> = (|| {
                    let pdb_path = resolve_poe2db_path(&state_dir, data_dir.as_deref(), &league)
                        .ok_or_else(|| "Missing poe2db_1_0.json in data/state dir".to_string())?;
                    let pdb = Poe2Db::load_from_file(&pdb_path)
                        .map_err(|e| format!("Failed to load poe2db_1_0.json: {e}"))?;
                    let ninja = NinjaClient::new(state_dir.join("ninja"));
                    let book = ninja.load_cached_book(&league);
                    let prices = crate::craft_lab_worker::solver_prices_from_book_with_fallback(
                        &book,
                        fallback_cpd,
                        fallback_epd,
                    );
                    let base_db = base_items_db();
                    let run =
                        scan_normal_bases(&opts, &league, &league_dir, &pdb, base_db, &prices)
                            .map_err(|e| format!("Base scan failed: {e}"))?;
                    let prof_n = run
                        .evaluated
                        .iter()
                        .filter(|e| e.expected_net_div > 0.0 && !e.confidence_gated)
                        .count();
                    let secs = run.elapsed_ms as f64 / 1000.0;
                    let msg = format!(
                        "Scanned {} bases · {} profitable · {:.1}s",
                        run.evaluated.len(),
                        prof_n,
                        secs
                    );
                    Ok((msg, if prof_n > 0 { GREEN } else { GOLD }))
                })();

                let (msg, col) = match result {
                    Ok(ok) => ok,
                    Err(err) => (err, RED),
                };
                if let Ok(mut g) = status_arc.lock() {
                    *g = Some(msg.clone());
                }
                seq_arc.fetch_add(1, Ordering::Release);
                let _ = done_tx.send((msg, col));
            })
            .ok();

        cx.spawn(async move |this, cx| {
            if let Ok((msg, col)) = done_rx.await {
                let _ = this.update(cx, |app, cx| {
                    app.bases_ui.last_seen_scan_seq =
                        app.bases_ui.scan_seq.load(Ordering::Acquire);
                    app.show_toast(msg, col);
                    cx.notify();
                });
            }
        })
        .detach();
    }

    /// Evaluate a single Normal crafting base on-demand (`<50ms`) on a background thread and merge
    /// it atomically into `<league_dir>/base_craft_scan.json`.
    pub(crate) fn trigger_single_base_analyze(
        &mut self,
        entry: NormalBasePriceEntry,
        row_key: String,
        cx: &mut Context<Self>,
    ) {
        {
            let mut guard = self
                .bases_ui
                .analyzing_key
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            if guard.as_deref() == Some(row_key.as_str()) {
                return;
            }
            *guard = Some(row_key.clone());
        }

        let state_dir = self.state_dir.clone();
        let data_dir = self.data_dir.clone();
        let league = self.snap.league.clone();
        let league_dir = league_state_dir(&state_dir, &league);
        let fallback_cpd = self.snap.chaos_per_div;
        let fallback_epd = self.snap.ex_per_div;

        let analyzing_arc = Arc::clone(&self.bases_ui.analyzing_key);
        let status_arc = Arc::clone(&self.bases_ui.scan_status);
        let seq_arc = Arc::clone(&self.bases_ui.scan_seq);
        let label = strip_base_prefixes(&entry.base_type).trim().to_string();

        cx.notify();
        let (done_tx, done_rx) = futures::channel::oneshot::channel::<(String, u32)>();

        std::thread::Builder::new()
            .name("poe2-base-eval".into())
            .spawn(move || {
                let _clear = KeyClearGuard(analyzing_arc);
                let result: Result<(String, u32), String> = (|| {
                    let pdb_path = resolve_poe2db_path(&state_dir, data_dir.as_deref(), &league)
                        .ok_or_else(|| "Missing poe2db_1_0.json".to_string())?;
                    let pdb = Poe2Db::load_from_file(&pdb_path)
                        .map_err(|e| format!("Failed to load poe2db_1_0.json: {e}"))?;
                    let ninja = NinjaClient::new(state_dir.join("ninja"));
                    let book = ninja.load_cached_book(&league);
                    let prices = crate::craft_lab_worker::solver_prices_from_book_with_fallback(
                        &book,
                        fallback_cpd,
                        fallback_epd,
                    );
                    let base_db = base_items_db();
                    let now_s = now_epoch_secs();

                    let eval = evaluate_single_normal_base(
                        &entry,
                        &league,
                        &league_dir,
                        &pdb,
                        base_db,
                        &prices,
                        now_s,
                    )
                    .ok_or_else(|| format!("Cannot evaluate {label} (non-craftable or no pool)"))?;

                    let scan_path = base_craft_scan_path(&league_dir);
                    let mut cache = BaseCraftScanCache::load_optional(&scan_path);
                    cache.schema_version = BASE_CRAFT_SCAN_SCHEMA_VERSION;
                    cache.league = league.clone();
                    cache.generated_at_utc = format_utc_now(now_s);
                    cache.chaos_per_div = prices.effective_cpd();
                    cache.ex_per_div = prices.effective_epd();
                    if let Some(pos) = cache.entries.iter().position(|e| e.key == eval.key) {
                        cache.entries[pos] = eval.clone();
                    } else {
                        cache.entries.push(eval.clone());
                    }
                    cache.entries.sort_by(|a, b| {
                        b.expected_net_div
                            .total_cmp(&a.expected_net_div)
                            .then_with(|| b.roi_pct.total_cmp(&a.roi_pct))
                            .then_with(|| a.key.cmp(&b.key))
                    });
                    cache
                        .save_atomic(&scan_path)
                        .map_err(|e| format!("Failed to save base_craft_scan.json: {e}"))?;

                    let col = if eval.expected_net_div > 0.0 && !eval.confidence_gated {
                        GREEN
                    } else {
                        GOLD
                    };
                    Ok((
                        format!("Analyzed {label} i{} · {}", eval.ilvl_min, eval.best_action),
                        col,
                    ))
                })();

                let (msg, col) = match result {
                    Ok(ok) => ok,
                    Err(err) => (err, AMBER),
                };
                if let Ok(mut g) = status_arc.lock() {
                    *g = Some(msg.clone());
                }
                seq_arc.fetch_add(1, Ordering::Release);
                let _ = done_tx.send((msg, col));
            })
            .ok();

        cx.spawn(async move |this, cx| {
            if let Ok((msg, col)) = done_rx.await {
                let _ = this.update(cx, |app, cx| {
                    app.bases_ui.last_seen_scan_seq =
                        app.bases_ui.scan_seq.load(Ordering::Acquire);
                    app.show_toast(msg, col);
                    cx.notify();
                });
            }
        })
        .detach();
    }

    pub(crate) fn render_bases_tab(&mut self, window: &Window, cx: &mut Context<Self>) -> Div {
        let league_dir = league_state_dir(&self.state_dir, &self.snap.league);
        let table = load_normal_base_prices_cached_arc(&league_dir);
        let scan_cache = load_base_craft_scan_cached_arc(&league_dir);

        let all_rows = build_base_rows(&table.entries, &scan_cache);
        let total_variants = table.entries.len();
        let unique_slots: usize = table
            .entries
            .iter()
            .map(|e| e.slot_key.as_str())
            .filter(|s| !s.trim().is_empty())
            .collect::<HashSet<_>>()
            .len();
        let scanned_count = scan_cache.entries.len();
        let total_profitable = all_rows.iter().filter(|r| r.is_profitable()).count();
        let source_label = table
            .entries
            .first()
            .map(|e| e.source.trim())
            .filter(|s| !s.is_empty())
            .unwrap_or("poe2way");

        let search_active = !self.bases_ui.search_query.trim().is_empty();
        let slot_summaries = build_slot_rail_summaries(&all_rows, search_active);

        let filtered = filter_and_sort_base_rows(
            &all_rows,
            self.bases_ui.slot.as_deref(),
            self.bases_ui.kind,
            self.bases_ui.ilvl,
            self.bases_ui.profitable_only,
            self.bases_ui.min_listed,
            &self.bases_ui.search_query,
            self.bases_ui.sort_col,
            self.bases_ui.sort_desc,
        );

        let header = self.render_bases_header(
            total_variants,
            unique_slots,
            scanned_count,
            total_profitable,
            source_label,
            cx,
        );

        let left_rail = self.render_bases_slot_rail(
            &slot_summaries,
            all_rows
                .iter()
                .filter(|r| search_active || !is_non_craftable_slot(&r.slot_key))
                .count(),
            total_profitable,
            cx,
        );

        let right_pane = self.render_bases_main_pane(&filtered, total_variants == 0, window, cx);

        div()
            .w_full()
            .flex()
            .flex_col()
            .gap(px(12.0))
            .child(header)
            .child(
                div()
                    .w_full()
                    .flex()
                    .items_start()
                    .gap(px(14.0))
                    .child(left_rail)
                    .child(div().flex_1().min_w_0().child(right_pane)),
            )
            .child(shortcut_hint_strip(&[
                ("/", "Search bases"),
                ("Esc", "Clear / Collapse"),
                ("7", "Bases tab"),
                ("Click row", "Expand craft plan & Trade2"),
            ]))
    }

    fn render_bases_header(
        &self,
        total_variants: usize,
        unique_slots: usize,
        scanned_count: usize,
        total_profitable: usize,
        source_label: &str,
        cx: &mut Context<Self>,
    ) -> Div {
        let is_scanning = self.bases_ui.is_scanning();
        let status_note = self.bases_ui.current_status();

        let subtitle = if total_variants == 0 {
            "No normal_base_prices.json found for this league yet".to_string()
        } else if total_profitable > 0 {
            format!(
                "{} variants · {} slots · {} profit-scanned ({} +EV) · {}",
                fmt_comma_int(total_variants as i64),
                unique_slots,
                fmt_comma_int(scanned_count as i64),
                total_profitable,
                source_label,
            )
        } else {
            format!(
                "{} variants · {} slots · {} profit-scanned · {}",
                fmt_comma_int(total_variants as i64),
                unique_slots,
                fmt_comma_int(scanned_count as i64),
                source_label,
            )
        };

        poe_surface()
            .border_1()
            .border_color(rgba(0xffffff0a))
            .py(px(12.0))
            .px(px(16.0))
            .flex()
            .flex_wrap()
            .items_center()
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
                            .gap(px(9.0))
                            .child(self.icon_raw("Perfect Orb of Transmutation", 22.0))
                            .child(
                                div()
                                    .font_family(FONT_DISPLAY)
                                    .text_size(px(20.0))
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(rgb(TEXT))
                                    .child("Crafting Bases"),
                            ),
                    )
                    .child(
                        div()
                            .text_size(px(12.0))
                            .text_color(rgb(MUTED))
                            .child(subtitle),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(px(9.0))
                    .when_some(status_note, |d, note| {
                        d.child(
                            div()
                                .max_w(px(300.0))
                                .truncate()
                                .text_size(px(11.5))
                                .text_color(rgb(MUTED))
                                .child(note),
                        )
                    })
                    .child(self.render_currency_unit_switcher_with_prefix("bases-cur-unit", cx))
                    .child(if is_scanning {
                        status_pill("Scanning…", Some(AMBER), AMBER, 0x241b0c, 0x664e22)
                            .into_any_element()
                    } else {
                        let scan_lbl = if let Some(ref s) = self.bases_ui.slot {
                            format!("Scan {s}")
                        } else {
                            "Scan Profit".to_string()
                        };
                        poe_primary_btn("bases-scan-profit-btn", &scan_lbl)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.trigger_bases_batch_scan(cx);
                            }))
                            .into_any_element()
                    }),
            )
    }

    fn render_bases_slot_rail(
        &self,
        slots: &[SlotRailSummary],
        total_craftable_variants: usize,
        total_profitable: usize,
        cx: &mut Context<Self>,
    ) -> Div {
        let all_selected = self.bases_ui.slot.is_none();

        let left_gold_accent = || {
            div()
                .absolute()
                .left_0()
                .top(px(5.0))
                .bottom(px(5.0))
                .w(px(2.0))
                .rounded_full()
                .bg(rgb(GOLD))
                .shadow(vec![BoxShadow {
                    color: rgba(0xc8aa6e88).into(),
                    offset: point(px(0.0), px(0.0)),
                    blur_radius: px(5.0),
                    spread_radius: px(0.0),
                }])
        };

        let mut rows_col = div()
            .id("bases-slot-rail-scroll")
            .max_h(px(740.0))
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .gap(px(2.0))
            .child(
                div()
                    .id("bases-slot-all")
                    .relative()
                    .pl(px(9.0))
                    .pr(px(8.0))
                    .py(px(7.0))
                    .rounded(px(4.0))
                    .cursor_pointer()
                    .bg(if all_selected {
                        rgba(0xc8aa6e14)
                    } else {
                        rgba(0x00000000)
                    })
                    .hover(|s| s.bg(rgba(0xffffff07)))
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(6.0))
                    .when(all_selected, |d| d.child(left_gold_accent()))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.bases_ui.slot = None;
                        this.bases_ui.expanded_key = None;
                        cx.notify();
                    }))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_size(px(12.5))
                            .font_weight(if all_selected {
                                FontWeight::SEMIBOLD
                            } else {
                                FontWeight::MEDIUM
                            })
                            .text_color(rgb(if all_selected { GOLD_HI } else { TEXT }))
                            .truncate()
                            .child("All Slots"),
                    )
                    .child(
                        div()
                            .flex_shrink_0()
                            .flex()
                            .items_center()
                            .gap(px(5.0))
                            .when(total_profitable > 0, |d| {
                                d.child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(3.0))
                                        .child(div().size(px(5.5)).rounded_full().bg(rgb(GREEN)))
                                        .child(
                                            div()
                                                .text_size(px(10.5))
                                                .font_weight(FontWeight::BOLD)
                                                .text_color(rgb(GREEN))
                                                .child(total_profitable.to_string()),
                                        ),
                                )
                            })
                            .child(
                                div()
                                    .text_size(px(11.0))
                                    .text_color(rgb(MUTED))
                                    .child(fmt_comma_int(total_craftable_variants as i64)),
                            ),
                    ),
            );

        for (idx, s) in slots.iter().enumerate() {
            let is_sel = self
                .bases_ui
                .slot
                .as_deref()
                .is_some_and(|cur| cur.eq_ignore_ascii_case(&s.slot_key));
            let click_slot = s.slot_key.clone();
            rows_col = rows_col.child(
                div()
                    .id(("bases-slot-item", idx))
                    .relative()
                    .pl(px(9.0))
                    .pr(px(8.0))
                    .py(px(6.0))
                    .rounded(px(4.0))
                    .cursor_pointer()
                    .bg(if is_sel {
                        rgba(0xc8aa6e14)
                    } else {
                        rgba(0x00000000)
                    })
                    .hover(|st| st.bg(rgba(0xffffff07)))
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(6.0))
                    .when(is_sel, |d| d.child(left_gold_accent()))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.bases_ui.slot = if this
                            .bases_ui
                            .slot
                            .as_deref()
                            .is_some_and(|cur| cur.eq_ignore_ascii_case(&click_slot))
                        {
                            None
                        } else {
                            Some(click_slot.clone())
                        };
                        this.bases_ui.expanded_key = None;
                        cx.notify();
                    }))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_size(px(12.0))
                            .font_weight(if is_sel {
                                FontWeight::SEMIBOLD
                            } else {
                                FontWeight::NORMAL
                            })
                            .text_color(rgb(if is_sel { GOLD_HI } else { TEXT_SOFT }))
                            .truncate()
                            .child(s.slot_key.clone()),
                    )
                    .child(
                        div()
                            .flex_shrink_0()
                            .flex()
                            .items_center()
                            .gap(px(5.0))
                            .when(s.profitable_count > 0, |d| {
                                d.child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(2.5))
                                        .child(div().size(px(5.0)).rounded_full().bg(rgb(GREEN)))
                                        .child(
                                            div()
                                                .text_size(px(10.5))
                                                .font_weight(FontWeight::BOLD)
                                                .text_color(rgb(GREEN))
                                                .child(s.profitable_count.to_string()),
                                        ),
                                )
                            })
                            .child(
                                div()
                                    .text_size(px(11.0))
                                    .text_color(rgb(DIM))
                                    .child(s.variant_count.to_string()),
                            ),
                    ),
            );
        }

        poe_surface()
            .w(px(184.0))
            .flex_shrink_0()
            .p(px(8.0))
            .border_1()
            .border_color(rgba(0xffffff09))
            .flex()
            .flex_col()
            .gap(px(4.0))
            .child(
                div()
                    .px(px(8.0))
                    .py(px(3.0))
                    .text_size(px(10.5))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(rgb(MUTED))
                    .child("CRAFTABLE SLOTS"),
            )
            .child(rows_col)
    }

    fn render_bases_main_pane(
        &self,
        filtered: &[&BaseRowView],
        table_empty: bool,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let search_focused = self.bases_search_focus.is_focused(window);
        let search_box = div()
            .id("bases-search-box")
            .track_focus(&self.bases_search_focus)
            .flex_1()
            .min_w(px(180.0))
            .max_w(px(280.0))
            .h(px(30.0))
            .px(px(10.0))
            .rounded(px(4.0))
            .bg(rgb(RECESS_BG))
            .border_1()
            .border_color(if search_focused {
                rgba(0xc8aa6eaa)
            } else {
                rgba(0xffffff0f)
            })
            .cursor_text()
            .flex()
            .items_center()
            .justify_between()
            .gap(px(6.0))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, window, cx| {
                    window.focus(&this.bases_search_focus);
                    cx.notify();
                }),
            )
            .on_key_down(cx.listener(|this, ev: &KeyDownEvent, window, cx| {
                let ks = &ev.keystroke;
                if ks.modifiers.control && ks.key.eq_ignore_ascii_case("a") {
                    this.bases_ui.search_query.clear();
                    cx.notify();
                    cx.stop_propagation();
                    return;
                }
                if ks.modifiers.control && ks.key.eq_ignore_ascii_case("v") {
                    if let Some(txt) = cx.read_from_clipboard().and_then(|c| c.text()) {
                        this.bases_ui.search_query.push_str(txt.trim());
                        cx.notify();
                    }
                    cx.stop_propagation();
                    return;
                }
                match ks.key.as_str() {
                    "backspace" => {
                        if ks.modifiers.control {
                            this.bases_ui.search_query.clear();
                        } else {
                            this.bases_ui.search_query.pop();
                        }
                        cx.notify();
                        cx.stop_propagation();
                    }
                    "escape" => {
                        if !this.bases_ui.search_query.is_empty() {
                            this.bases_ui.search_query.clear();
                        } else {
                            window.focus(&this.root_focus);
                        }
                        cx.notify();
                        cx.stop_propagation();
                    }
                    "space" if !ks.modifiers.control && !ks.modifiers.alt => {
                        this.bases_ui.search_query.push(' ');
                        cx.notify();
                        cx.stop_propagation();
                    }
                    _ if !ks.modifiers.control && !ks.modifiers.alt && !ks.modifiers.platform => {
                        if let Some(ch) = ks.key_char.as_deref()
                            && !ch.chars().any(char::is_control)
                        {
                            this.bases_ui.search_query.push_str(ch);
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
                    .child(div().text_size(px(12.0)).text_color(rgb(DIM)).child("/"))
                    .child(if self.bases_ui.search_query.is_empty() {
                        div()
                            .flex()
                            .items_center()
                            .when(search_focused, |d| {
                                d.child(div().w(px(1.5)).h(px(13.0)).mr(px(2.0)).bg(rgb(GOLD)))
                            })
                            .child(
                                div()
                                    .text_size(px(12.5))
                                    .text_color(rgb(DIM))
                                    .child("Search base…"),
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
                                    .child(self.bases_ui.search_query.clone()),
                            )
                            .when(search_focused, |d| {
                                d.child(div().w(px(1.5)).h(px(13.0)).ml(px(1.0)).bg(rgb(GOLD)))
                            })
                    }),
            )
            .when(!self.bases_ui.search_query.is_empty(), |d| {
                d.child(
                    div()
                        .id("bases-search-clear")
                        .px(px(4.0))
                        .cursor_pointer()
                        .text_size(px(13.0))
                        .text_color(rgb(MUTED))
                        .hover(|s| s.text_color(rgb(GOLD_HI)))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.bases_ui.search_query.clear();
                            cx.notify();
                        }))
                        .child("×"),
                )
            });

        let kind_seg = poe_seg().children(BasesKindFilter::ALL.into_iter().enumerate().map(
            |(i, k)| {
                seg_btn(("bases-kind", i), k.label(), self.bases_ui.kind == k).on_click(
                    cx.listener(move |this, _, _, cx| {
                        this.bases_ui.kind = k;
                        cx.notify();
                    }),
                )
            },
        ));

        let ilvl_chips = poe_seg().children(BasesIlvlFilter::ALL.into_iter().enumerate().map(
            |(i, il)| {
                seg_btn(("bases-ilvl", i), il.label(), self.bases_ui.ilvl == il).on_click(
                    cx.listener(move |this, _, _, cx| {
                        this.bases_ui.ilvl = il;
                        cx.notify();
                    }),
                )
            },
        ));

        let prof_on = self.bases_ui.profitable_only;
        let liq_on = self.bases_ui.min_listed >= DEFAULT_BASE_SCAN_MIN_LISTED;

        let toggle_chip = |id: &'static str, label: &'static str, active: bool, accent: u32| {
            div()
                .id(id)
                .px(px(9.5))
                .py(px(4.5))
                .rounded(px(4.0))
                .cursor_pointer()
                .border_1()
                .bg(if active {
                    rgba((accent << 8) | 0x20)
                } else {
                    rgb(RECESS_BG)
                })
                .border_color(if active {
                    rgb(accent)
                } else {
                    rgb(BORDER)
                })
                .text_size(px(11.5))
                .font_weight(if active {
                    FontWeight::SEMIBOLD
                } else {
                    FontWeight::MEDIUM
                })
                .text_color(rgb(if active { accent } else { MUTED }))
                .hover(|s| s.border_color(rgb(GOLD)).text_color(rgb(TEXT)))
                .child(SharedString::from(label))
        };

        let filter_bar = div()
            .flex()
            .flex_wrap()
            .items_center()
            .justify_between()
            .gap(px(8.0))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(px(8.0))
                    .child(search_box)
                    .child(kind_seg)
                    .child(ilvl_chips)
                    .child(
                        toggle_chip("bases-prof-only", "Profitable Only", prof_on, GREEN).on_click(
                            cx.listener(|this, _, _, cx| {
                                this.bases_ui.profitable_only = !this.bases_ui.profitable_only;
                                cx.notify();
                            }),
                        ),
                    )
                    .child(
                        toggle_chip("bases-liquid-only", "Liquid (15+)", liq_on, GOLD_HI).on_click(
                            cx.listener(|this, _, _, cx| {
                                this.bases_ui.min_listed =
                                    if this.bases_ui.min_listed >= DEFAULT_BASE_SCAN_MIN_LISTED {
                                        0
                                    } else {
                                        DEFAULT_BASE_SCAN_MIN_LISTED
                                    };
                                cx.notify();
                            }),
                        ),
                    ),
            )
            .child(
                div()
                    .text_size(px(11.5))
                    .text_color(rgb(MUTED))
                    .child(format!("{} bases", fmt_comma_int(filtered.len() as i64))),
            );

        let sort_arrow = |col: BasesSortCol, label: &str| -> String {
            if self.bases_ui.sort_col == col {
                format!("{label} {}", if self.bases_ui.sort_desc { "▼" } else { "▲" })
            } else {
                label.to_string()
            }
        };

        let table_header = div()
            .w_full()
            .px(px(10.0))
            .py(px(7.0))
            .flex()
            .items_center()
            .gap(px(8.0))
            .child(
                div().flex_1().min_w(px(150.0)).child(
                    col_sort_btn(
                        "bth-name",
                        &sort_arrow(BasesSortCol::Name, "Base"),
                        self.bases_ui.sort_col == BasesSortCol::Name,
                    )
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.bases_ui.toggle_sort(BasesSortCol::Name, false);
                        cx.notify();
                    })),
                ),
            )
            .child(
                div().w(px(COL_ILVL_W)).flex_shrink_0().child(
                    col_sort_btn(
                        "bth-ilvl",
                        &sort_arrow(BasesSortCol::Ilvl, "iLvl / Type"),
                        self.bases_ui.sort_col == BasesSortCol::Ilvl,
                    )
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.bases_ui.toggle_sort(BasesSortCol::Ilvl, true);
                        cx.notify();
                    })),
                ),
            )
            .child(
                div()
                    .w(px(COL_BASE_PRICE_W))
                    .flex_shrink_0()
                    .flex()
                    .justify_end()
                    .child(
                        col_sort_btn(
                            "bth-price",
                            &sort_arrow(BasesSortCol::BasePrice, "Base Price"),
                            self.bases_ui.sort_col == BasesSortCol::BasePrice,
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.bases_ui.toggle_sort(BasesSortCol::BasePrice, false);
                            cx.notify();
                        })),
                    ),
            )
            .child(
                div()
                    .w(px(COL_BEST_CRAFT_W))
                    .flex_shrink_0()
                    .text_size(px(11.5))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(rgb(MUTED))
                    .child("Best Craft"),
            )
            .child(
                div()
                    .w(px(COL_EV_W))
                    .flex_shrink_0()
                    .flex()
                    .justify_end()
                    .child(
                        col_sort_btn(
                            "bth-ev",
                            &sort_arrow(BasesSortCol::Ev, "EV"),
                            self.bases_ui.sort_col == BasesSortCol::Ev,
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.bases_ui.toggle_sort(BasesSortCol::Ev, true);
                            cx.notify();
                        })),
                    ),
            )
            .child(
                div()
                    .w(px(COL_NET_W))
                    .flex_shrink_0()
                    .flex()
                    .justify_end()
                    .child(
                        col_sort_btn(
                            "bth-net",
                            &sort_arrow(BasesSortCol::Net, "Net Profit"),
                            self.bases_ui.sort_col == BasesSortCol::Net,
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.bases_ui.toggle_sort(BasesSortCol::Net, true);
                            cx.notify();
                        })),
                    ),
            )
            .child(
                div()
                    .w(px(COL_ROI_W))
                    .flex_shrink_0()
                    .flex()
                    .justify_end()
                    .child(
                        col_sort_btn(
                            "bth-roi",
                            &sort_arrow(BasesSortCol::Roi, "ROI"),
                            self.bases_ui.sort_col == BasesSortCol::Roi,
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.bases_ui.toggle_sort(BasesSortCol::Roi, true);
                            cx.notify();
                        })),
                    ),
            )
            .child(
                div()
                    .w(px(COL_LISTED_W))
                    .flex_shrink_0()
                    .flex()
                    .justify_end()
                    .child(
                        col_sort_btn(
                            "bth-listed",
                            &sort_arrow(BasesSortCol::Listed, "Listed"),
                            self.bases_ui.sort_col == BasesSortCol::Listed,
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.bases_ui.toggle_sort(BasesSortCol::Listed, true);
                            cx.notify();
                        })),
                    ),
            )
            .child(
                div()
                    .w(px(COL_BUY_W))
                    .flex_shrink_0()
                    .flex()
                    .justify_end()
                    .text_size(px(11.5))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(rgb(MUTED))
                    .child("Buy"),
            );

        let show_slot_subline = self.bases_ui.slot.is_none();
        let analyzing_key = self.bases_ui.current_analyzing_key();
        let visible_n = filtered.len().min(VISIBLE_ROW_LIMIT);

        let body = if filtered.is_empty() {
            div()
                .py(px(40.0))
                .px(px(16.0))
                .flex()
                .flex_col()
                .items_center()
                .gap(px(8.0))
                .child(
                    div()
                        .text_size(px(13.5))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(rgb(TEXT_SOFT))
                        .child(if table_empty {
                            "No base market prices loaded for this league."
                        } else if self.bases_ui.profitable_only {
                            "No profitable bases match your current filters."
                        } else {
                            "No bases match your current filters."
                        }),
                )
                .child(
                    div()
                        .text_size(px(12.0))
                        .text_color(rgb(MUTED))
                        .child(if self.bases_ui.profitable_only {
                            "Click Scan Profit to evaluate crafting EV, or turn off Profitable Only."
                        } else {
                            "Try clearing search, selecting All Slots, or relaxing ilvl / Liquid filters."
                        }),
                )
        } else {
            let mut col = div().flex().flex_col();
            for (idx, row) in filtered.iter().take(visible_n).enumerate() {
                let expanded = self
                    .bases_ui
                    .expanded_key
                    .as_deref()
                    .is_some_and(|k| k == row.key);
                let is_analyzing = analyzing_key
                    .as_deref()
                    .is_some_and(|k| k == row.key);
                col = col.child(self.render_base_row(
                    idx,
                    row,
                    show_slot_subline,
                    expanded,
                    is_analyzing,
                    cx,
                ));
            }
            if filtered.len() > visible_n {
                col = col.child(
                    div()
                        .py(px(10.0))
                        .px(px(12.0))
                        .flex()
                        .justify_center()
                        .text_size(px(11.5))
                        .text_color(rgb(MUTED))
                        .child(format!(
                            "Showing {} of {} — narrow filters or search",
                            visible_n,
                            fmt_comma_int(filtered.len() as i64)
                        )),
                );
            }
            col
        };

        poe_surface()
            .p(px(12.0))
            .border_1()
            .border_color(rgba(0xffffff09))
            .flex()
            .flex_col()
            .gap(px(8.0))
            .child(filter_bar)
            .child(
                div()
                    .w_full()
                    .flex()
                    .flex_col()
                    .child(table_header)
                    .child(row_divider())
                    .child(body),
            )
    }

    fn render_base_row(
        &self,
        idx: usize,
        row: &BaseRowView,
        show_slot_subline: bool,
        expanded: bool,
        is_analyzing: bool,
        cx: &mut Context<Self>,
    ) -> Div {
        let cpd = self.snap.chaos_per_div;
        let epd = self.snap.ex_per_div;
        let unit = self.stash_currency_unit;
        let base_fmt = unit.format_value(row.base_price_div, cpd, epd);
        let trade_url = row.trade_url(&self.snap.league);
        let buy_label = row.base_type.clone();
        let buy_ilvl = row.ilvl_min;
        let toggle_key = row.key.clone();

        let row_bg = if expanded {
            rgba(0xc8aa6e0e)
        } else {
            rgba(0x00000000)
        };

        let type_badge = if row.exceptional {
            badge_chip(&row.variant_badge_label(), GOLD_HI, GOLD_DARK, GOLD)
        } else {
            badge_chip("Normal", MUTED, 0x161411, BORDER)
        };

        let ilvl_chip = div()
            .flex_shrink_0()
            .px(px(5.5))
            .py(px(1.5))
            .rounded(px(3.5))
            .bg(rgb(RECESS_BG))
            .border_1()
            .border_color(rgb(BORDER))
            .font_family(FONT_UI)
            .text_size(px(10.5))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(rgb(if row.ilvl_min >= 82 { TEXT } else { TEXT_SOFT }))
            .child(row.ilvl_chip_label());

        let best_craft_cell = if let Some(ref ev) = row.eval {
            let (fg, bg, bdr) = badge_style_for_move(&ev.best_badge, ev.confidence_gated);
            let badge_lbl = if ev.confidence_gated || ev.best_badge.eq_ignore_ascii_case("LOW_CONF") {
                "Low Conf"
            } else {
                ev.best_badge.as_str()
            };
            div()
                .w(px(COL_BEST_CRAFT_W))
                .flex_shrink_0()
                .overflow_hidden()
                .flex()
                .flex_col()
                .gap(px(2.5))
                .child(
                    div()
                        .text_size(px(12.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(rgb(if row.is_profitable() { TEXT } else { TEXT_SOFT }))
                        .truncate()
                        .child(ev.best_action.clone()),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(4.0))
                        .child(badge_chip(badge_lbl, fg, bg, bdr)),
                )
        } else {
            div()
                .w(px(COL_BEST_CRAFT_W))
                .flex_shrink_0()
                .text_size(px(12.0))
                .text_color(rgb(DIM))
                .child("—")
        };

        let ev_cell = if let Some(ref ev) = row.eval {
            let ev_fmt = unit.format_value(ev.expected_value_div, cpd, epd);
            div()
                .w(px(COL_EV_W))
                .flex_shrink_0()
                .flex()
                .items_center()
                .justify_end()
                .gap(px(3.5))
                .child(
                    div()
                        .text_size(px(12.5))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(rgb(TEXT))
                        .child(ev_fmt.amount_text),
                )
                .child(self.icon_raw(ev_fmt.currency.icon_name(), 13.5))
        } else {
            div()
                .w(px(COL_EV_W))
                .flex_shrink_0()
                .flex()
                .justify_end()
                .text_size(px(12.0))
                .text_color(rgb(DIM))
                .child("—")
        };

        let net_cell = if let Some(ref ev) = row.eval {
            let pos = ev.expected_net_div > 1e-4 && !ev.confidence_gated;
            let neg = ev.expected_net_div < -1e-4;
            let col = if pos {
                GREEN
            } else if neg {
                RED
            } else {
                MUTED
            };
            let (txt, orb_name) = fmt_signed_currency(unit, ev.expected_net_div, cpd, epd);
            div()
                .w(px(COL_NET_W))
                .flex_shrink_0()
                .flex()
                .items_center()
                .justify_end()
                .gap(px(3.5))
                .child(
                    div()
                        .text_size(px(12.5))
                        .font_weight(if pos {
                            FontWeight::BOLD
                        } else {
                            FontWeight::MEDIUM
                        })
                        .text_color(rgb(col))
                        .child(txt),
                )
                .when(ev.expected_net_div.abs() >= 1e-4, |d| {
                    d.child(self.icon_raw(orb_name, 13.5))
                })
        } else {
            div()
                .w(px(COL_NET_W))
                .flex_shrink_0()
                .flex()
                .justify_end()
                .text_size(px(12.0))
                .text_color(rgb(DIM))
                .child("—")
        };

        let roi_cell = if let Some(ref ev) = row.eval {
            let pos = ev.roi_pct > 0.05 && !ev.confidence_gated;
            let roi_col = if pos {
                GREEN
            } else if ev.roi_pct < -0.05 {
                RED
            } else {
                MUTED
            };
            let conf_col = if ev.confidence_gated { AMBER } else { DIM };
            div()
                .w(px(COL_ROI_W))
                .flex_shrink_0()
                .flex()
                .flex_col()
                .items_end()
                .gap(px(1.5))
                .child(
                    div()
                        .text_size(px(12.0))
                        .font_weight(if pos {
                            FontWeight::SEMIBOLD
                        } else {
                            FontWeight::NORMAL
                        })
                        .text_color(rgb(roi_col))
                        .child(format!("{:+.0}%", ev.roi_pct)),
                )
                .child(
                    div()
                        .text_size(px(10.0))
                        .text_color(rgb(conf_col))
                        .child(format!("{}% conf", ev.confidence)),
                )
        } else {
            div()
                .w(px(COL_ROI_W))
                .flex_shrink_0()
                .flex()
                .justify_end()
                .text_size(px(12.0))
                .text_color(rgb(DIM))
                .child("—")
        };

        let main_row = div()
            .id(("base-row", idx))
            .w_full()
            .min_h(px(44.0))
            .px(px(10.0))
            .py(px(6.5))
            .cursor_pointer()
            .bg(row_bg)
            .hover(|s| s.bg(rgba(0xffffff07)))
            .flex()
            .items_center()
            .gap(px(8.0))
            .on_click(cx.listener(move |this, _, _, cx| {
                this.bases_ui.expanded_key =
                    if this.bases_ui.expanded_key.as_deref() == Some(toggle_key.as_str()) {
                        None
                    } else {
                        Some(toggle_key.clone())
                    };
                cx.notify();
            }))
            // Col 1: Base icon + name + subtle slot subline
            .child(
                div()
                    .flex_1()
                    .min_w(px(150.0))
                    .overflow_hidden()
                    .flex()
                    .items_center()
                    .gap(px(9.0))
                    .child(self.icon_recessed(&row.base_type, 30.0, 24.0))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap(px(1.0))
                            .child(
                                div()
                                    .text_size(px(13.0))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(rgb(if expanded { GOLD_HI } else { TEXT }))
                                    .truncate()
                                    .child(row.base_type.clone()),
                            )
                            .when(show_slot_subline && !row.slot_key.is_empty(), |d| {
                                d.child(
                                    div()
                                        .text_size(px(10.5))
                                        .text_color(rgb(MUTED))
                                        .truncate()
                                        .child(row.slot_key.clone()),
                                )
                            }),
                    ),
            )
            // Col 2: iLvl / Type
            .child(
                div()
                    .w(px(COL_ILVL_W))
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .gap(px(5.0))
                    .child(ilvl_chip)
                    .child(type_badge),
            )
            // Col 3: Base Price
            .child(if row.base_price_div > 0.0 {
                div()
                    .w(px(COL_BASE_PRICE_W))
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .justify_end()
                    .gap(px(3.5))
                    .child(
                        div()
                            .text_size(px(12.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgb(TEXT_SOFT))
                            .child(base_fmt.amount_text),
                    )
                    .child(self.icon_raw(base_fmt.currency.icon_name(), 13.5))
            } else {
                div()
                    .w(px(COL_BASE_PRICE_W))
                    .flex_shrink_0()
                    .flex()
                    .justify_end()
                    .text_size(px(12.0))
                    .text_color(rgb(DIM))
                    .child("—")
            })
            // Col 4: Best Craft
            .child(best_craft_cell)
            // Col 5: EV
            .child(ev_cell)
            // Col 6: Net Profit
            .child(net_cell)
            // Col 7: ROI + Conf
            .child(roi_cell)
            // Col 8: Listed
            .child(
                div()
                    .w(px(COL_LISTED_W))
                    .flex_shrink_0()
                    .flex()
                    .justify_end()
                    .text_size(px(12.0))
                    .text_color(rgb(MUTED))
                    .child(fmt_comma_int(i64::from(row.total_listed))),
            )
            // Col 9: Buy Trade2 button
            .child(
                div()
                    .w(px(COL_BUY_W))
                    .flex_shrink_0()
                    .flex()
                    .justify_end()
                    .child(
                        trade_link_btn(("base-buy", idx), "Trade ↗", GOLD_HI, 0x1b1610, BORDER)
                            .px(px(7.5))
                            .py(px(3.0))
                            .text_size(px(11.0))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                let _ = crate::build_worker::open_url_in_browser(&trade_url);
                                this.show_toast(
                                    format!("Opened Trade2 for {buy_label} i{buy_ilvl}"),
                                    GOLD,
                                );
                                cx.notify();
                            })),
                    ),
            );

        let mut wrapper = div().w_full().flex().flex_col().child(main_row);
        if expanded {
            wrapper = wrapper.child(self.render_base_detail_drawer(idx, row, is_analyzing, cx));
        }
        wrapper.child(row_divider())
    }

    fn render_base_detail_drawer(
        &self,
        idx: usize,
        row: &BaseRowView,
        is_analyzing: bool,
        cx: &mut Context<Self>,
    ) -> Div {
        let cpd = self.snap.chaos_per_div;
        let epd = self.snap.ex_per_div;
        let unit = self.stash_currency_unit;
        let trade_url = row.trade_url(&self.snap.league);
        let buy_name = row.base_type.clone();
        let entry_for_eval = row.entry.clone();
        let key_for_eval = row.key.clone();
        let craft_lab_text = row.craft_lab_item_text();
        let lab_name = row.base_type.clone();

        let body = if let Some(ref ev) = row.eval {
            let base_fmt = unit.format_value(ev.base_price_div, cpd, epd);
            let spend_div = ev.total_expected_cost_div.max(ev.craft_cost_div);
            let cost_fmt = unit.format_value(spend_div, cpd, epd);
            let ev_fmt = unit.format_value(ev.expected_value_div, cpd, epd);
            let (net_txt, _) = fmt_signed_currency(unit, ev.expected_net_div, cpd, epd);
            let conf_detail = if ev.base_confidence > 0 && ev.outcome_confidence < ev.base_confidence {
                format!(
                    "Confidence: {}% (Base {}% · Outcome {}%{})",
                    ev.confidence,
                    ev.base_confidence,
                    ev.outcome_confidence,
                    if ev.confidence_gated { " · gated" } else { "" }
                )
            } else {
                format!(
                    "Confidence: {}%{}",
                    ev.confidence,
                    if ev.confidence_gated { " (gated)" } else { "" }
                )
            };
            let mut steps_col = div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(px(5.0))
                .child(
                    div()
                        .text_size(px(11.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgb(GOLD))
                        .child("CRAFT PLAN"),
                );

            if ev.steps.is_empty() {
                steps_col = steps_col.child(
                    div()
                        .text_size(px(12.0))
                        .text_color(rgb(TEXT_SOFT))
                        .child(format!("{} — no further crafting steps required.", ev.best_action)),
                );
            } else {
                for (si, step) in ev.steps.iter().enumerate() {
                    steps_col = steps_col.child(
                        div()
                            .flex()
                            .items_start()
                            .gap(px(6.0))
                            .child(
                                div()
                                    .font_family(FONT_MONO)
                                    .text_size(px(11.0))
                                    .text_color(rgb(GOLD))
                                    .child(format!("{}.", si + 1)),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .text_size(px(12.0))
                                    .text_color(rgb(TEXT_SOFT))
                                    .child(step.clone()),
                            ),
                    );
                }
            }

            steps_col = steps_col.child(
                div()
                    .pt(px(4.0))
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(px(8.0))
                    .text_size(px(11.5))
                    .text_color(rgb(MUTED))
                    .child(format!("Base: {}", base_fmt.with_suffix()))
                    .child("·")
                    .child(format!("Est. Craft Spend: {}", cost_fmt.with_suffix()))
                    .child("·")
                    .child(format!("EV: {}", ev_fmt.with_suffix()))
                    .child("·")
                    .child(format!("Net: {net_txt}"))
                    .child("·")
                    .child(format!("ROI: {:+.0}%", ev.roi_pct))
                    .child("·")
                    .child(format!("Hit: {:.1}%", ev.hit_chance_pct))
                    .child("·")
                    .child(
                        div()
                            .text_color(rgb(if ev.confidence_gated { AMBER } else { TEXT_SOFT }))
                            .child(conf_detail),
                    ),
            );

            let mut outcomes_col = div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(px(4.0))
                .child(
                    div()
                        .text_size(px(11.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgb(GOLD))
                        .child("HIT / MISS OUTCOMES"),
                );

            if ev.top_outcomes.is_empty() {
                outcomes_col = outcomes_col.child(
                    div()
                        .text_size(px(12.0))
                        .text_color(rgb(DIM))
                        .child("No branch outcome breakdown recorded."),
                );
            } else {
                for o in &ev.top_outcomes {
                    let val_fmt = unit.format_value(o.value_div, cpd, epd);
                    outcomes_col = outcomes_col.child(
                        div()
                            .px(px(8.0))
                            .py(px(4.5))
                            .rounded(px(4.0))
                            .bg(rgb(RECESS_BG))
                            .border_1()
                            .border_color(if o.is_hit {
                                rgba(0x4df27333)
                            } else {
                                rgba(0xffffff09)
                            })
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(px(8.0))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .flex()
                                    .items_center()
                                    .gap(px(7.0))
                                    .child(
                                        div()
                                            .w(px(44.0))
                                            .flex_shrink_0()
                                            .font_family(FONT_MONO)
                                            .text_size(px(11.0))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(rgb(if o.is_hit { GREEN } else { MUTED }))
                                            .child(format!("{:.1}%", o.prob_pct)),
                                    )
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .text_size(px(12.0))
                                            .text_color(rgb(if o.is_hit { TEXT } else { TEXT_SOFT }))
                                            .truncate()
                                            .child(o.label.clone()),
                                    ),
                            )
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .flex()
                                    .items_center()
                                    .gap(px(3.0))
                                    .child(
                                        div()
                                            .text_size(px(12.0))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(rgb(if o.is_hit { GREEN } else { MUTED }))
                                            .child(val_fmt.amount_text),
                                    )
                                    .child(self.icon_raw(val_fmt.currency.icon_name(), 12.5)),
                            ),
                    );
                }
            }

            div()
                .w_full()
                .flex()
                .items_start()
                .gap(px(16.0))
                .child(steps_col)
                .child(outcomes_col)
        } else {
            let p10 = row
                .entry
                .p10_div
                .map(|v| unit.format_value(v, cpd, epd).with_suffix())
                .unwrap_or_else(|| "—".to_string());
            let p25 = row
                .entry
                .p25_div
                .map(|v| unit.format_value(v, cpd, epd).with_suffix())
                .unwrap_or_else(|| "—".to_string());
            let med = row
                .entry
                .median_div
                .map(|v| unit.format_value(v, cpd, epd).with_suffix())
                .unwrap_or_else(|| "—".to_string());
            div()
                .w_full()
                .flex()
                .flex_col()
                .gap(px(5.0))
                .child(
                    div()
                        .text_size(px(12.5))
                        .text_color(rgb(TEXT_SOFT))
                        .child("Not profit-scanned yet — click Analyze to solve Bellman/MDP crafting EV for this base in <50ms."),
                )
                .child(
                    div()
                        .text_size(px(11.5))
                        .text_color(rgb(MUTED))
                        .child(format!(
                            "Market Floor: p10 {p10} · p25 {p25} · median {med} · {} samples · {} listed · {}",
                            row.entry.sample_count,
                            fmt_comma_int(i64::from(row.total_listed)),
                            if row.entry.source.is_empty() {
                                "poe2way"
                            } else {
                                row.entry.source.as_str()
                            }
                        )),
                )
        };

        let analyze_label = if is_analyzing {
            "Analyzing…"
        } else if row.eval.is_some() {
            "Re-analyze"
        } else {
            "Analyze (<50ms)"
        };

        div()
            .w_full()
            .px(px(16.0))
            .py(px(12.0))
            .bg(rgb(0x0e0c0a))
            .border_l_2()
            .border_color(rgb(GOLD))
            .flex()
            .flex_col()
            .gap(px(12.0))
            .child(body)
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(px(8.0))
                    .child(
                        poe_primary_btn(("base-drawer-buy", idx), "Buy Base on Trade2 ↗")
                            .on_click(cx.listener(move |this, _, _, cx| {
                                let _ = crate::build_worker::open_url_in_browser(&trade_url);
                                this.show_toast(
                                    format!("Opened Trade2 search for {buy_name}"),
                                    GOLD,
                                );
                                cx.notify();
                            })),
                    )
                    .child(
                        poe_btn(("base-drawer-analyze", idx))
                            .child(analyze_label)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if !is_analyzing {
                                    this.trigger_single_base_analyze(
                                        entry_for_eval.clone(),
                                        key_for_eval.clone(),
                                        cx,
                                    );
                                }
                            })),
                    )
                    .child(
                        poe_btn(("base-drawer-craftlab", idx))
                            .child("Open in Craft Lab")
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.active_tab = ActiveTab::CraftLab;
                                this.craft_lab_unread = false;
                                let _ = this.cmd_tx.send(WebCmd::SolveCraftText {
                                    text: craft_lab_text.clone(),
                                });
                                this.show_toast(format!("Opened {lab_name} in Craft Lab…"), GOLD);
                                cx.notify();
                            })),
                    ),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use poe2_merchant::base_scanner::base_entry_key;

    #[allow(clippy::too_many_arguments)]
    fn sample_entry(
        base: &str,
        slot: &str,
        ilvl: u32,
        exc: bool,
        sockets: u32,
        norm_max: u32,
        max_q: u32,
        listed: u32,
        p25: f64,
    ) -> NormalBasePriceEntry {
        NormalBasePriceEntry {
            base_type: base.to_string(),
            slot_key: slot.to_string(),
            ilvl_min: ilvl,
            exceptional: exc,
            normal_max_sockets: norm_max,
            sockets,
            max_quality: max_q,
            total_listed: listed,
            sample_count: 10,
            p25_div: Some(p25),
            source: "poe2way".to_string(),
            ..Default::default()
        }
    }

    fn sample_eval(
        entry: &NormalBasePriceEntry,
        action: &str,
        ev: f64,
        net: f64,
        roi: f64,
        conf: u8,
        gated: bool,
    ) -> BaseCraftEvaluation {
        let key = base_entry_key(
            &entry.base_type,
            entry.ilvl_min,
            entry.effective_sockets(),
            entry.max_quality.max(20),
            entry.exceptional,
        );
        BaseCraftEvaluation {
            key,
            base_type: entry.base_type.clone(),
            slot_key: entry.slot_key.clone(),
            ilvl_min: entry.ilvl_min,
            exceptional: entry.exceptional,
            normal_max_sockets: entry.normal_max_sockets,
            sockets: entry.effective_sockets(),
            max_quality: entry.max_quality.max(20),
            total_listed: entry.total_listed,
            sample_count: entry.sample_count,
            base_price_div: entry.p25_div.unwrap_or(0.0),
            best_action: action.to_string(),
            best_badge: "MAGIC".to_string(),
            expected_value_div: ev,
            expected_net_div: net,
            roi_pct: roi,
            confidence: conf,
            confidence_gated: gated,
            ..Default::default()
        }
    }

    #[test]
    fn filters_by_slot_kind_ilvl_profitable_liquid_and_search() {
        let e1 = sample_entry("Sorcerous Tiara", "Helmet (INT)", 82, true, 2, 1, 20, 140, 0.35);
        let e2 = sample_entry("Sorcerous Tiara", "Helmet (INT)", 80, false, 1, 1, 20, 420, 0.05);
        let e3 = sample_entry("Gemini Bow", "Bow", 83, true, 2, 2, 24, 30, 1.20);
        let e4 = sample_entry("Thin Base", "Bow", 82, false, 2, 2, 20, 5, 0.02);
        let e5 = sample_entry("Waystone (Tier 15)", "Waystone", 82, false, 0, 0, 20, 999, 0.10);

        let cache = BaseCraftScanCache {
            entries: vec![
                sample_eval(&e1, "Perf. Transmute", 0.95, 0.55, 137.5, 84, false),
                sample_eval(&e2, "Sell As-Is", 0.05, 0.0, 0.0, 80, false),
                sample_eval(&e3, "Orb of Alchemy", 2.10, 0.80, 61.5, 50, true), // confidence gated
            ],
            ..Default::default()
        };

        let rows = build_base_rows(&[e1, e2, e3, e4, e5], &cache);
        assert_eq!(rows.len(), 5);

        // Non-craftable Waystone is hidden by default unless searched
        let default_view = filter_and_sort_base_rows(
            &rows,
            None,
            BasesKindFilter::All,
            BasesIlvlFilter::All,
            false,
            15,
            "",
            BasesSortCol::Net,
            true,
        );
        assert_eq!(default_view.len(), 3);
        assert_eq!(default_view[0].base_type, "Sorcerous Tiara");
        assert!(default_view[0].exceptional);

        // Searching explicitly surfaces Waystone
        let searched = filter_and_sort_base_rows(
            &rows,
            None,
            BasesKindFilter::All,
            BasesIlvlFilter::All,
            false,
            0,
            "waystone",
            BasesSortCol::Listed,
            true,
        );
        assert_eq!(searched.len(), 1);
        assert_eq!(searched[0].slot_key, "Waystone");

        // Kind filter: Exceptional only
        let exc_only = filter_and_sort_base_rows(
            &rows,
            None,
            BasesKindFilter::Exceptional,
            BasesIlvlFilter::All,
            false,
            15,
            "",
            BasesSortCol::BasePrice,
            false,
        );
        assert_eq!(exc_only.len(), 2);
        assert_eq!(exc_only[0].base_type, "Sorcerous Tiara");
        assert_eq!(exc_only[1].base_type, "Gemini Bow");

        // ilvl chip filter: 83+
        let i83_only = filter_and_sort_base_rows(
            &rows,
            None,
            BasesKindFilter::All,
            BasesIlvlFilter::I83,
            false,
            15,
            "",
            BasesSortCol::Ilvl,
            true,
        );
        assert_eq!(i83_only.len(), 1);
        assert_eq!(i83_only[0].base_type, "Gemini Bow");
        assert_eq!(i83_only[0].variant_badge_label(), "EXC Q24%");

        // Profitable Only excludes confidence-gated rows and zero-net rows
        let prof_only = filter_and_sort_base_rows(
            &rows,
            None,
            BasesKindFilter::All,
            BasesIlvlFilter::All,
            true,
            15,
            "",
            BasesSortCol::Net,
            true,
        );
        assert_eq!(prof_only.len(), 1);
        assert_eq!(prof_only[0].base_type, "Sorcerous Tiara");

        // Slot filter
        let bow_all = filter_and_sort_base_rows(
            &rows,
            Some("Bow"),
            BasesKindFilter::All,
            BasesIlvlFilter::All,
            false,
            0,
            "",
            BasesSortCol::Name,
            false,
        );
        assert_eq!(bow_all.len(), 2);
        assert_eq!(bow_all[0].base_type, "Gemini Bow");
        assert_eq!(bow_all[1].base_type, "Thin Base");
    }

    #[test]
    fn slot_rail_sorts_by_profitable_then_listed_and_skips_non_craftable() {
        let e_helm = sample_entry("Sorcerous Tiara", "Helmet (INT)", 82, true, 2, 1, 20, 100, 0.3);
        let e_ring = sample_entry("Amethyst Ring", "Ring", 82, false, 0, 0, 20, 900, 0.1);
        let e_way = sample_entry("Waystone (Tier 15)", "Waystone", 82, false, 0, 0, 20, 5000, 0.1);
        let cache = BaseCraftScanCache {
            entries: vec![sample_eval(&e_helm, "Perf. Transmute", 0.9, 0.5, 140.0, 85, false)],
            ..Default::default()
        };
        let rows = build_base_rows(&[e_helm, e_ring, e_way], &cache);
        let rail = build_slot_rail_summaries(&rows, false);
        assert_eq!(rail.len(), 2);
        assert_eq!(rail[0].slot_key, "Helmet (INT)");
        assert_eq!(rail[0].profitable_count, 1);
        assert_eq!(rail[1].slot_key, "Ring");
        assert_eq!(rail[1].profitable_count, 0);
    }

    #[test]
    fn bases_tab_slug_is_wired() {
        assert_eq!(ActiveTab::from_slug("bases"), Some(ActiveTab::Bases));
        assert_eq!(ActiveTab::from_slug("base"), Some(ActiveTab::Bases));
        assert_eq!(ActiveTab::from_slug("crafting_bases"), Some(ActiveTab::Bases));
        assert!(ActiveTab::PRIMARY.contains(&ActiveTab::Bases));
        assert_eq!(ActiveTab::PRIMARY[6], ActiveTab::Bases);
    }

    #[test]
    fn sorting_keeps_scanned_ahead_on_profit_cols_and_unscanned_build_trade_url() {
        let unscanned = sample_entry("Keth Ring", "Ring", 82, false, 0, 0, 20, 900, 0.12);
        let scanned_low = sample_entry("Sorcerous Tiara", "Helmet (INT)", 82, true, 2, 1, 20, 140, 0.35);
        let scanned_hi = sample_entry("Gemini Bow", "Bow", 83, true, 3, 2, 20, 40, 1.10);

        let cache = BaseCraftScanCache {
            entries: vec![
                sample_eval(&scanned_low, "Perf. Transmute", 0.50, 0.10, 25.0, 82, false),
                sample_eval(&scanned_hi, "Orb of Alchemy", 2.80, 1.40, 100.0, 88, false),
            ],
            ..Default::default()
        };
        let rows = build_base_rows(&[unscanned, scanned_low, scanned_hi], &cache);

        // Sort by Net desc: scanned_hi -> scanned_low -> unscanned
        let by_net = filter_and_sort_base_rows(
            &rows,
            None,
            BasesKindFilter::All,
            BasesIlvlFilter::All,
            false,
            0,
            "",
            BasesSortCol::Net,
            true,
        );
        assert_eq!(by_net[0].base_type, "Gemini Bow");
        assert_eq!(by_net[1].base_type, "Sorcerous Tiara");
        assert_eq!(by_net[2].base_type, "Keth Ring");

        // Sort by ROI desc: scanned_hi (100%) -> scanned_low (25%) -> unscanned
        let by_roi = filter_and_sort_base_rows(
            &rows,
            None,
            BasesKindFilter::All,
            BasesIlvlFilter::All,
            false,
            0,
            "",
            BasesSortCol::Roi,
            true,
        );
        assert_eq!(by_roi[0].base_type, "Gemini Bow");
        assert_eq!(by_roi[1].base_type, "Sorcerous Tiara");
        assert_eq!(by_roi[2].base_type, "Keth Ring");

        // Sort by EV desc: scanned_hi (2.80) -> scanned_low (0.50) -> unscanned
        let by_ev = filter_and_sort_base_rows(
            &rows,
            None,
            BasesKindFilter::All,
            BasesIlvlFilter::All,
            false,
            0,
            "",
            BasesSortCol::Ev,
            true,
        );
        assert_eq!(by_ev[0].base_type, "Gemini Bow");
        assert_eq!(by_ev[1].base_type, "Sorcerous Tiara");
        assert_eq!(by_ev[2].base_type, "Keth Ring");

        // Unscanned row still generates a verified Trade2 buy URL and Craft Lab item text
        let keth = by_net[2];
        assert!(keth.eval.is_none());
        let url = keth.trade_url("Conquerors of Wraeclast");
        assert!(url.contains("pathofexile.com/trade2/search/poe2/"));
        assert!(url.contains("Keth"));
        let item_txt = keth.craft_lab_item_text();
        assert!(item_txt.contains("Rarity: Normal"));
        assert!(item_txt.contains("Keth Ring"));
        assert!(item_txt.contains("Item Level: 82"));
    }
}
