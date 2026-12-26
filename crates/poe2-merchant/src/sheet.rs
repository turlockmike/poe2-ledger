//! Canonical Merchant Reprice Sheet model, atomic `reprice_done.json` sidecar persistence,
//! 12×12 / 24×24 grid coordinate helpers, filtering/summaries, and mtime-cached [`MerchantCache`].

use crate::craft_stash::CraftStashConfig;
use crate::live_comps::{format_price_label, url_encode_segment};
use crate::rate_limit::{
    FETCH_MIN_PACE_MS, record_response_headers, wait_for_fetch_rate_limit_with_max,
    wait_for_search_rate_limit_with_max,
};
use crate::paths::{
    craft_stash_config_path, league_dir_under, reprice_done_path, reprice_sheet_path,
    trade2_rate_limit_path,
};
use crate::playbook::{CraftPlaybook, PlaybookCache, PlaybookStrategy};
use anyhow::{Context, Result, bail};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant, SystemTime};

/// Standard PoE2 stash / merchant tab dimension (12×12).
pub const DEFAULT_GRID_DIM: u32 = 12;

/// Quad PoE2 stash / merchant tab dimension (24×24).
pub const QUAD_GRID_DIM: u32 = 24;

/// Measured 1440p reference inner grid of PoE2's left-side 12×12 / 24×24 stash & merchant panel.
pub const DEFAULT_GRID_X: f64 = 22.0;
pub const DEFAULT_GRID_Y: f64 = 168.0;
pub const DEFAULT_GRID_W: f64 = 842.0;
pub const DEFAULT_GRID_H: f64 = 842.0;

/// Default cooldown between filesystem `stat` checks in [`MerchantCache`].
pub const DEFAULT_POLL_COOLDOWN: Duration = Duration::from_secs(2);

/// Highest `reprice_sheet.json` `schema_version` supported by this build.
pub const SUPPORTED_SHEET_SCHEMA_VERSION: u32 = 1;

static TMP_COUNTER: AtomicU64 = AtomicU64::new(0);

fn default_grid_dim() -> u32 {
    DEFAULT_GRID_DIM
}

fn default_span() -> u32 {
    1
}

/// Reference rectangle of the stash/merchant grid in 1440p coordinates.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct GridRect {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

impl Default for GridRect {
    fn default() -> Self {
        Self {
            x: DEFAULT_GRID_X,
            y: DEFAULT_GRID_Y,
            width: DEFAULT_GRID_W,
            height: DEFAULT_GRID_H,
        }
    }
}

/// Clamped integer cell coordinates inside a 12×12 or 24×24 stash grid.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct CellBounds {
    pub x: u32,
    pub y: u32,
    pub w: u32,
    pub h: u32,
}

/// Floating-point pixel rectangle mapped from grid coordinates.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct PixelRect {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

/// Normalized action classification for a [`RepriceItem`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "UPPERCASE")]
pub enum RepriceAction {
    Cut,
    Raise,
    Craft,
    Hold,
}

impl RepriceAction {
    /// Parse an action string case-insensitively (`CUT`, `RAISE`, `CRAFT`, fallback `HOLD`).
    pub fn parse(raw: &str) -> Self {
        match raw.trim().to_ascii_uppercase().as_str() {
            "CUT" => Self::Cut,
            "RAISE" => Self::Raise,
            "CRAFT" => Self::Craft,
            _ => Self::Hold,
        }
    }

    /// Canonical uppercase label.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Cut => "CUT",
            Self::Raise => "RAISE",
            Self::Craft => "CRAFT",
            Self::Hold => "HOLD",
        }
    }

    /// `true` for `CUT`, `RAISE`, or `CRAFT`.
    pub fn is_actionable(self) -> bool {
        matches!(self, Self::Cut | Self::Raise | Self::Craft)
    }

    /// `true` for direct merchant price edits (`CUT` or `RAISE`).
    pub fn is_price_change(self) -> bool {
        matches!(self, Self::Cut | Self::Raise)
    }
}

impl fmt::Display for RepriceAction {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Per-tab metadata stored inside `reprice_sheet.json`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RepriceTabMeta {
    #[serde(default)]
    pub name: String,
    #[serde(default = "default_grid_dim")]
    pub grid: u32,
    #[serde(default)]
    pub total: usize,
    #[serde(default)]
    pub cut: usize,
    #[serde(default)]
    pub hold: usize,
    #[serde(default)]
    pub raise: usize,
    #[serde(default)]
    pub craft: usize,
}

/// Minimum Divine value erosion percentage on Chaos/Exalt listings that triggers an
/// `INFLATION -X%` bleed alert in Merchant repricing sheets and the GPUI Merchant tab.
pub const INFLATION_BLEED_ALERT_PCT: f64 = 8.0;

/// One listed item on a merchant tab in `reprice_sheet.json`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RepriceItem {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub base: String,
    pub tab: String,
    pub x: u32,
    pub y: u32,
    #[serde(default = "default_span")]
    pub w: u32,
    #[serde(default = "default_span")]
    pub h: u32,
    #[serde(default)]
    pub current_price: String,
    #[serde(default)]
    pub new_price: String,
    #[serde(default)]
    pub action: String,
    #[serde(default)]
    pub reason: String,
    #[serde(default)]
    pub age_hours: f64,
    /// Optional Divine value erosion (%) on Chaos/Exalt listings caused by currency inflation
    /// since `indexed_utc`. Values `>= INFLATION_BLEED_ALERT_PCT` (8%) surface an `INFLATION -X%` alert.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub inflation_bleed_pct: Option<f64>,
}

impl RepriceItem {
    /// Parsed [`RepriceAction`] for this item.
    pub fn parsed_action(&self) -> RepriceAction {
        RepriceAction::parse(&self.action)
    }

    pub fn is_cut(&self) -> bool {
        self.parsed_action() == RepriceAction::Cut
    }

    pub fn is_raise(&self) -> bool {
        self.parsed_action() == RepriceAction::Raise
    }

    pub fn is_craft(&self) -> bool {
        self.parsed_action() == RepriceAction::Craft
    }

    pub fn is_hold(&self) -> bool {
        self.parsed_action() == RepriceAction::Hold
    }

    pub fn is_actionable(&self) -> bool {
        self.parsed_action().is_actionable()
    }

    pub fn is_price_change(&self) -> bool {
        self.parsed_action().is_price_change()
    }

    /// Returns `true` if the listing age meets or exceeds `min_age_hours`.
    pub fn is_stale(&self, min_age_hours: f64) -> bool {
        self.age_hours >= min_age_hours
    }

    /// Effective price to display on a tile (`current_price` for HOLD/DONE or empty `new_price`).
    pub fn display_price(&self, is_done: bool) -> &str {
        if is_done || self.is_hold() || self.new_price.trim().is_empty() {
            self.current_price.trim()
        } else {
            self.new_price.trim()
        }
    }

    /// Human-readable item label combining `name` and `base` without duplication.
    pub fn display_label(&self) -> String {
        if self.base.is_empty() || self.name.contains(&self.base) {
            self.name.clone()
        } else {
            format!("{} ({})", self.name, self.base)
        }
    }

    /// Returns `true` when this listing has lost `>= INFLATION_BLEED_ALERT_PCT` (8%) of its
    /// Divine value due to Chaos/Exalt inflation since listing.
    pub fn has_inflation_alert(&self) -> bool {
        self.inflation_bleed_pct
            .is_some_and(|pct| pct.is_finite() && pct >= INFLATION_BLEED_ALERT_PCT)
    }

    /// Formatted badge label (e.g. `"INFLATION -14%"`) when inflation bleed exceeds 8%.
    pub fn inflation_badge_label(&self) -> Option<String> {
        let pct = self.inflation_bleed_pct?;
        if pct.is_finite() && pct >= INFLATION_BLEED_ALERT_PCT {
            Some(format!("INFLATION -{:.0}%", pct.round()))
        } else {
            None
        }
    }
}

/// One hourly `(cpd, epd)` currency rate observation for a league.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct RateSnapshot {
    pub epoch_s: i64,
    pub cpd: f64,
    pub epd: f64,
}

/// Per-league lightweight hourly `(cpd, epd)` rate snapshot sidecar (`rate_history.json`)
/// used to detect Divine value erosion (`INFLATION -X%`) on Chaos and Exalted merchant listings.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct RateHistory {
    #[serde(default)]
    pub snapshots: Vec<RateSnapshot>,
}

const MAX_RATE_HISTORY_SNAPSHOTS: usize = 720; // 30 days of hourly samples
const MAX_RATE_LOOKUP_SKEW_SECS: i64 = 12 * 3600;

impl RateHistory {
    /// Load `rate_history.json`, returning an empty history if missing or unreadable.
    pub fn load(path: &Path) -> Self {
        std::fs::read_to_string(path)
            .ok()
            .and_then(|raw| serde_json::from_str::<Self>(&raw).ok())
            .unwrap_or_default()
    }

    /// Atomically persist `rate_history.json` via temp file + retry-hardened rename.
    pub fn save_atomic(&self, path: &Path) -> Result<()> {
        let json =
            serde_json::to_string_pretty(self).context("failed to serialize RateHistory")?;
        atomic_write_bytes(path, json.as_bytes())
    }

    /// Record an hourly `(cpd, epd)` snapshot (at most one bucket per UTC hour, keeping up to
    /// 30 days of history). Returns `true` if the history changed.
    pub fn record_hourly(&mut self, now: DateTime<Utc>, cpd: f64, epd: f64) -> bool {
        if !cpd.is_finite() || cpd <= 0.0 || !epd.is_finite() || epd <= 0.0 {
            return false;
        }
        let now_s = now.timestamp();
        let hour_bucket = now_s.div_euclid(3600);
        self.snapshots.sort_by_key(|s| s.epoch_s);

        if let Some(last) = self.snapshots.last_mut()
            && last.epoch_s.div_euclid(3600) == hour_bucket
        {
            if (last.cpd - cpd).abs() < 0.01 && (last.epd - epd).abs() < 0.05 {
                return false;
            }
            last.epoch_s = now_s;
            last.cpd = cpd;
            last.epd = epd;
            return true;
        }

        self.snapshots.push(RateSnapshot {
            epoch_s: now_s,
            cpd,
            epd,
        });
        if self.snapshots.len() > MAX_RATE_HISTORY_SNAPSHOTS {
            let drop_n = self.snapshots.len() - MAX_RATE_HISTORY_SNAPSHOTS;
            self.snapshots.drain(0..drop_n);
        }
        true
    }

    /// Load, record an hourly `(cpd, epd)` snapshot if needed, and atomically persist to `path`.
    pub fn record_hourly_on_disk(
        path: &Path,
        now: DateTime<Utc>,
        cpd: f64,
        epd: f64,
    ) -> Result<Self> {
        let mut hist = Self::load(path);
        if hist.record_hourly(now, cpd, epd) {
            hist.save_atomic(path)?;
        }
        Ok(hist)
    }

    /// Look up the closest historical rate snapshot for `target_epoch_s` (preferring the latest
    /// snapshot at or before `target_epoch_s`, falling back to the earliest snapshot within 12h).
    pub fn rate_at(&self, target_epoch_s: i64) -> Option<RateSnapshot> {
        if self.snapshots.is_empty() {
            return None;
        }
        let mut best_before: Option<RateSnapshot> = None;
        let mut best_after: Option<RateSnapshot> = None;
        for &snap in &self.snapshots {
            if snap.epoch_s <= target_epoch_s {
                if best_before.is_none_or(|b| snap.epoch_s > b.epoch_s) {
                    best_before = Some(snap);
                }
            } else if best_after.is_none_or(|a| snap.epoch_s < a.epoch_s) {
                best_after = Some(snap);
            }
        }
        if let Some(before) = best_before {
            return Some(before);
        }
        if let Some(after) = best_after
            && after.epoch_s - target_epoch_s <= MAX_RATE_LOOKUP_SKEW_SECS
        {
            return Some(after);
        }
        None
    }

    /// Compute Divine value erosion percentage since `indexed_utc` for Chaos or Exalted listings.
    ///
    /// Example: if a `100c` listing was indexed when `1d = 20c` (`5.0d`) and now `1d = 25c`
    /// (`4.0d`), erosion is `(1 - 20/25) * 100 = 20.0%`. Returns `None` for Divine listings,
    /// missing rate history, or zero/negative erosion (currency appreciation).
    pub fn compute_inflation_bleed_pct(
        &self,
        indexed_utc: &str,
        currency: &str,
        current_cpd: f64,
        current_epd: f64,
    ) -> Option<f64> {
        let cur = currency.trim().to_ascii_lowercase();
        let is_chaos = matches!(cur.as_str(), "chaos" | "c");
        let is_exalt = matches!(cur.as_str(), "exalted" | "ex" | "exa");
        if !is_chaos && !is_exalt {
            return None;
        }
        let indexed = DateTime::parse_from_rfc3339(indexed_utc.trim()).ok()?;
        let old = self.rate_at(indexed.timestamp())?;
        let (old_rate, cur_rate) = if is_chaos {
            (old.cpd, current_cpd)
        } else {
            (old.epd, current_epd)
        };
        if !old_rate.is_finite() || old_rate <= 0.0 || !cur_rate.is_finite() || cur_rate <= 0.0 {
            return None;
        }
        let bleed_pct = (1.0 - (old_rate / cur_rate)) * 100.0;
        if bleed_pct.is_finite() && bleed_pct > 0.05 {
            Some((bleed_pct * 10.0).round() / 10.0)
        } else {
            None
        }
    }
}

/// Computed per-tab summary counts derived from a [`RepriceSheet`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TabRepriceSummary {
    pub name: String,
    pub grid: u32,
    pub total: usize,
    pub cut: usize,
    pub raise: usize,
    pub craft: usize,
    pub hold: usize,
    pub done: usize,
    pub pending_cut: usize,
    pub pending_raise: usize,
    pub pending_craft: usize,
    pub pending_actionable: usize,
}

/// Query filter for selecting items from a [`RepriceSheet`].
#[derive(Debug, Clone, Default)]
pub struct RepriceFilter {
    /// Optional tab name (exact match preferred, ASCII case-insensitive fallback).
    pub tab: Option<String>,
    /// Optional explicit whitelist of actions.
    pub actions: Option<Vec<RepriceAction>>,
    /// If set, only keep items with `age_hours >= min_age_hours`.
    pub min_age_hours: Option<f64>,
    /// Include items already marked done (default `false`).
    pub include_done: bool,
    /// Require `CUT`/`RAISE`/`CRAFT` when `actions` is `None`.
    pub only_actionable: bool,
}

/// Top-level per-league `reprice_sheet.json` payload.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct RepriceSheet {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub schema_version: Option<u32>,
    #[serde(default)]
    pub at_utc: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account: Option<String>,
    #[serde(default)]
    pub grid_rect: Option<GridRect>,
    #[serde(default)]
    pub tabs: HashMap<String, RepriceTabMeta>,
    #[serde(default)]
    pub items: Vec<RepriceItem>,
    #[serde(default)]
    pub done_ids: Vec<String>,
}

impl RepriceSheet {
    /// Returns a human-readable warning when the sheet declares a newer `schema_version`
    /// than supported by this build (`> 1`).
    pub fn schema_warning(&self) -> Option<String> {
        let v = self.schema_version?;
        if v > SUPPORTED_SHEET_SCHEMA_VERSION {
            Some(format!(
                "reprice_sheet.json uses schema_version {v} (supported: <= {SUPPORTED_SHEET_SCHEMA_VERSION}); some fields may be ignored — consider updating PoE2 Crafting Bench."
            ))
        } else {
            None
        }
    }
    /// Parse a `reprice_sheet.json` string.
    pub fn parse_json(raw: &str) -> Result<Self> {
        serde_json::from_str::<Self>(raw).context("invalid reprice_sheet.json")
    }

    /// Read and parse `reprice_sheet.json` from an explicit file path.
    pub fn load(path: &Path) -> Result<Self> {
        let raw = std::fs::read_to_string(path)
            .with_context(|| format!("failed to read reprice sheet at {}", path.display()))?;
        Self::parse_json(&raw)
    }

    /// Load `reprice_sheet.json` for `league` under `root`, returning `None` if missing or invalid.
    pub fn load_for_league(root: &Path, league: &str) -> Option<Self> {
        let path = reprice_sheet_path(root, league);
        Self::load(&path).ok()
    }

    /// Atomically persist `reprice_sheet.json` to `path` via temp file + rename.
    pub fn save_atomic(&self, path: &Path) -> Result<()> {
        let json = serde_json::to_string_pretty(self)
            .context("failed to serialize RepriceSheet to JSON")?;
        atomic_write_bytes(path, json.as_bytes())
    }

    /// Merge IDs from a sidecar [`DoneState`] into `self.done_ids` without duplicates.
    pub fn merge_done_state(&mut self, done: &DoneState) {
        let mut seen: HashSet<String> = self.done_ids.iter().cloned().collect();
        for id in &done.done_ids {
            if seen.insert(id.clone()) {
                self.done_ids.push(id.clone());
            }
        }
    }

    /// Borrowed set of completed item IDs.
    pub fn done_set(&self) -> HashSet<&str> {
        self.done_ids.iter().map(String::as_str).collect()
    }

    /// Normalized grid dimension (`12` or `24`) for `tab`.
    pub fn grid_dim_for_tab(&self, tab: &str) -> u32 {
        let raw = self.tabs.get(tab).map(|m| m.grid).unwrap_or(DEFAULT_GRID_DIM);
        normalize_grid_dim(raw)
    }

    /// Order tabs by undone price-change (`CUT` + `RAISE`) count descending,
    /// then total items descending, then tab name ascending.
    pub fn ordered_tabs(&self) -> Vec<String> {
        ordered_tabs(self)
    }

    /// Resolve a UI `selected_tab` against currently live tabs in [`Self::ordered_tabs`].
    ///
    /// Keeps `current` only when it still exists in the live sheet; otherwise falls back to
    /// the first live tab (or `None` if the sheet has no items), preventing empty ghost tabs
    /// after in-game tab renames.
    pub fn resolve_selected_tab(&self, current: Option<&str>) -> Option<String> {
        let live = self.ordered_tabs();
        if let Some(cur) = current
            && live.iter().any(|t| t == cur)
        {
            return Some(cur.to_string());
        }
        live.into_iter().next()
    }

    /// Drop any stale/empty keys in `self.tabs` that have zero matching entries in `self.items`.
    pub fn prune_stale_tabs(&mut self) {
        let live: HashSet<&str> = self.items.iter().map(|it| it.tab.as_str()).collect();
        self.tabs.retain(|k, _| live.contains(k.as_str()));
    }

    /// Resolve a `tab_filter` against `ordered_tabs` (exact match first, then case-insensitive).
    pub fn matching_tabs(&self, tab_filter: Option<&str>) -> Vec<String> {
        let all = self.ordered_tabs();
        let Some(filter) = tab_filter else {
            return all;
        };
        let exact: Vec<String> = all.iter().filter(|t| t.as_str() == filter).cloned().collect();
        if !exact.is_empty() {
            exact
        } else {
            all.into_iter()
                .filter(|t| t.eq_ignore_ascii_case(filter))
                .collect()
        }
    }

    /// Compute [`TabRepriceSummary`] for a single tab name.
    pub fn tab_summary(&self, tab: &str) -> TabRepriceSummary {
        let done_set = self.done_set();
        let grid = self.grid_dim_for_tab(tab);
        let mut total = 0usize;
        let mut cut = 0usize;
        let mut raise = 0usize;
        let mut craft = 0usize;
        let mut hold = 0usize;
        let mut done = 0usize;
        let mut pending_cut = 0usize;
        let mut pending_raise = 0usize;
        let mut pending_craft = 0usize;

        for it in self.items.iter().filter(|i| i.tab == tab) {
            total += 1;
            let is_done = done_set.contains(it.id.as_str());
            if is_done {
                done += 1;
            }
            match it.parsed_action() {
                RepriceAction::Cut => {
                    cut += 1;
                    if !is_done {
                        pending_cut += 1;
                    }
                }
                RepriceAction::Raise => {
                    raise += 1;
                    if !is_done {
                        pending_raise += 1;
                    }
                }
                RepriceAction::Craft => {
                    craft += 1;
                    if !is_done {
                        pending_craft += 1;
                    }
                }
                RepriceAction::Hold => {
                    hold += 1;
                }
            }
        }

        TabRepriceSummary {
            name: tab.to_string(),
            grid,
            total,
            cut,
            raise,
            craft,
            hold,
            done,
            pending_cut,
            pending_raise,
            pending_craft,
            pending_actionable: pending_cut + pending_raise + pending_craft,
        }
    }

    /// Compute [`TabRepriceSummary`] entries in canonical [`ordered_tabs`] order.
    pub fn tab_summaries(&self, tab_filter: Option<&str>) -> Vec<TabRepriceSummary> {
        self.matching_tabs(tab_filter)
            .into_iter()
            .map(|tab| self.tab_summary(&tab))
            .collect()
    }

    /// Return all items belonging to `tab`, sorted in reading order `(y, x)`.
    pub fn items_for_tab(&self, tab: &str) -> Vec<&RepriceItem> {
        let mut items: Vec<&RepriceItem> = self.items.iter().filter(|it| it.tab == tab).collect();
        items.sort_by_key(|it| (it.y, it.x));
        items
    }

    /// Count undone `CUT` + `RAISE` items across the whole sheet (for UI badge counts).
    pub fn pending_price_changes(&self) -> usize {
        let done_set = self.done_set();
        self.items
            .iter()
            .filter(|it| it.is_price_change() && !done_set.contains(it.id.as_str()))
            .count()
    }

    /// Return undone actionable items (`CUT`, `RAISE`, and optionally `CRAFT`), optionally scoped to `tab`.
    pub fn actionable_items(&self, tab: Option<&str>, include_craft: bool) -> Vec<&RepriceItem> {
        let done_set = self.done_set();
        let mut out: Vec<&RepriceItem> = self
            .items
            .iter()
            .filter(|it| match tab {
                Some(t) => it.tab == t || it.tab.eq_ignore_ascii_case(t),
                None => true,
            })
            .filter(|it| !done_set.contains(it.id.as_str()))
            .filter(|it| {
                if include_craft {
                    it.is_actionable()
                } else {
                    it.is_price_change()
                }
            })
            .collect();
        out.sort_by(|a, b| a.tab.cmp(&b.tab).then_with(|| (a.y, a.x).cmp(&(b.y, b.x))));
        out
    }

    /// Return `CUT` items, optionally scoped to `tab` and optionally including done items.
    pub fn cut_items(&self, tab: Option<&str>, include_done: bool) -> Vec<&RepriceItem> {
        let filter = RepriceFilter {
            tab: tab.map(str::to_string),
            actions: Some(vec![RepriceAction::Cut]),
            min_age_hours: None,
            include_done,
            only_actionable: false,
        };
        self.filter_items(&filter)
    }

    /// Return items whose listing `age_hours >= min_age_hours`, sorted oldest first.
    pub fn stale_items(
        &self,
        min_age_hours: f64,
        tab: Option<&str>,
        include_done: bool,
    ) -> Vec<&RepriceItem> {
        let filter = RepriceFilter {
            tab: tab.map(str::to_string),
            actions: None,
            min_age_hours: Some(min_age_hours),
            include_done,
            only_actionable: false,
        };
        let mut items = self.filter_items(&filter);
        items.sort_by(|a, b| {
            b.age_hours
                .total_cmp(&a.age_hours)
                .then_with(|| a.tab.cmp(&b.tab))
                .then_with(|| (a.y, a.x).cmp(&(b.y, b.x)))
        });
        items
    }

    /// General-purpose item filter supporting tab, action, stale-age, and done filtering.
    pub fn filter_items(&self, filter: &RepriceFilter) -> Vec<&RepriceItem> {
        let done_set = self.done_set();
        let tab_matches = filter.tab.as_deref().map(|f| self.matching_tabs(Some(f)));

        let mut out: Vec<&RepriceItem> = self
            .items
            .iter()
            .filter(|it| match &tab_matches {
                Some(tabs) => tabs.iter().any(|t| t == &it.tab),
                None => true,
            })
            .filter(|it| filter.include_done || !done_set.contains(it.id.as_str()))
            .filter(|it| match &filter.actions {
                Some(acts) => acts.contains(&it.parsed_action()),
                None if filter.only_actionable => it.is_actionable(),
                None => true,
            })
            .filter(|it| match filter.min_age_hours {
                Some(min_h) => it.is_stale(min_h),
                None => true,
            })
            .collect();
        out.sort_by(|a, b| a.tab.cmp(&b.tab).then_with(|| (a.y, a.x).cmp(&(b.y, b.x))));
        out
    }

    /// Ordered actionable queue for a single tab: undone items first, then reading order `(y, x)`.
    pub fn tab_queue(&self, tab: &str, include_craft: bool) -> Vec<&RepriceItem> {
        let done_set = self.done_set();
        let mut items: Vec<&RepriceItem> = self
            .items
            .iter()
            .filter(|it| it.tab == tab)
            .filter(|it| {
                if include_craft {
                    it.is_actionable()
                } else {
                    it.is_price_change()
                }
            })
            .collect();
        items.sort_by(|a, b| {
            done_set
                .contains(a.id.as_str())
                .cmp(&done_set.contains(b.id.as_str()))
                .then_with(|| a.y.cmp(&b.y))
                .then_with(|| a.x.cmp(&b.x))
        });
        items
    }

    /// Select the active item for a tab inspector: keeps `current_id` if present in `tab`,
    /// otherwise picks the first undone `CUT`/`RAISE` item, falling back to the first item in `tab`.
    pub fn select_default_item<'a>(
        &'a self,
        tab: &str,
        current_id: Option<&str>,
    ) -> Option<&'a RepriceItem> {
        let tab_items: Vec<&RepriceItem> = self.items.iter().filter(|it| it.tab == tab).collect();
        if let Some(id) = current_id
            && let Some(found) = tab_items.iter().copied().find(|it| it.id == id)
        {
            return Some(found);
        }
        let done_set = self.done_set();
        tab_items
            .iter()
            .copied()
            .find(|it| it.is_price_change() && !done_set.contains(it.id.as_str()))
            .or_else(|| tab_items.first().copied())
    }

    /// Toggle `id` in `self.done_ids` in memory. Returns `true` if `id` is now marked done.
    pub fn toggle_done_local(&mut self, id: &str) -> bool {
        if let Some(pos) = self.done_ids.iter().position(|d| d == id) {
            self.done_ids.remove(pos);
            false
        } else {
            self.done_ids.push(id.to_string());
            true
        }
    }
}

/// Order tabs by undone price-change (`CUT` + `RAISE`) count descending,
/// then total items descending, then tab name ascending.
pub fn ordered_tabs(sheet: &RepriceSheet) -> Vec<String> {
    let done: HashSet<&str> = sheet.done_ids.iter().map(String::as_str).collect();
    let mut counts: HashMap<&str, (usize, usize)> = HashMap::new();
    for it in &sheet.items {
        let entry = counts.entry(it.tab.as_str()).or_insert((0, 0));
        entry.1 += 1;
        if it.is_price_change() && !done.contains(it.id.as_str()) {
            entry.0 += 1;
        }
    }
    let mut tabs: Vec<(&str, usize, usize)> = counts
        .into_iter()
        .map(|(name, (actionable, total))| (name, actionable, total))
        .collect();
    tabs.sort_by(|a, b| {
        b.1.cmp(&a.1)
            .then_with(|| b.2.cmp(&a.2))
            .then_with(|| a.0.cmp(b.0))
    });
    tabs.into_iter().map(|(n, _, _)| n.to_string()).collect()
}

/// Normalize a stash grid dimension to `[12, 24]` (standard 12×12 or quad 24×24).
pub fn normalize_grid_dim(dim: u32) -> u32 {
    dim.clamp(DEFAULT_GRID_DIM, QUAD_GRID_DIM)
}

/// Returns `true` when `dim` represents a 24×24 quad tab.
pub fn is_quad_grid(dim: u32) -> bool {
    dim > DEFAULT_GRID_DIM
}

/// Validate and clamp an item's `(x, y, w, h)` cell coordinates against `grid_dim`.
/// Returns `None` if the item's origin `(x, y)` lies outside `[0, dim)`.
pub fn item_cell_bounds(item: &RepriceItem, grid_dim: u32) -> Option<CellBounds> {
    let dim = normalize_grid_dim(grid_dim);
    if item.x >= dim || item.y >= dim {
        return None;
    }
    let w = item.w.max(1).min(dim - item.x);
    let h = item.h.max(1).min(dim - item.y);
    Some(CellBounds {
        x: item.x,
        y: item.y,
        w,
        h,
    })
}

/// Returns `true` if an item's origin `(x, y)` lies inside `[0, normalize_grid_dim(grid_dim))`.
pub fn item_in_bounds(item: &RepriceItem, grid_dim: u32) -> bool {
    let dim = normalize_grid_dim(grid_dim);
    item.x < dim && item.y < dim
}

/// Map an item's grid coordinates onto an arbitrary [`GridRect`] (such as the 1440p PoE2 overlay grid).
pub fn tile_rect_in_grid(item: &RepriceItem, grid_rect: GridRect, grid_dim: u32) -> PixelRect {
    let dim = normalize_grid_dim(grid_dim) as f64;
    let cell_w = grid_rect.width / dim;
    let cell_h = grid_rect.height / dim;
    let x0 = grid_rect.x + item.x as f64 * cell_w;
    let y0 = grid_rect.y + item.y as f64 * cell_h;
    let x1 = grid_rect.x + (item.x + item.w.max(1)) as f64 * cell_w;
    let y1 = grid_rect.y + (item.y + item.h.max(1)) as f64 * cell_h;
    PixelRect {
        x: x0,
        y: y0,
        width: (x1 - x0).max(0.0),
        height: (y1 - y0).max(0.0),
    }
}

/// Map an item's grid coordinates onto a square UI canvas of `canvas_px × canvas_px` pixels
/// with per-edge inset `padding_px` and minimum tile extent `min_px`.
pub fn tile_rect_in_canvas(
    item: &RepriceItem,
    canvas_px: f32,
    grid_dim: u32,
    padding_px: f32,
    min_px: f32,
) -> (f32, f32, f32, f32) {
    let dim = normalize_grid_dim(grid_dim) as f32;
    let cell_px = canvas_px / dim;
    let max_origin = (canvas_px - cell_px).max(0.0);
    let tile_x = (item.x as f32 * cell_px + padding_px).min(max_origin);
    let tile_y = (item.y as f32 * cell_px + padding_px).min(max_origin);
    let tile_w = (item.w.max(1) as f32 * cell_px - 2.0 * padding_px).max(min_px);
    let tile_h = (item.h.max(1) as f32 * cell_px - 2.0 * padding_px).max(min_px);
    (tile_x, tile_y, tile_w, tile_h)
}

/// 1-based coordinate string with dimensions, e.g. `"C01,R01 (2x2)"`.
pub fn coord_label(item: &RepriceItem) -> String {
    format!(
        "C{:02},R{:02} ({}x{})",
        item.x + 1,
        item.y + 1,
        item.w.max(1),
        item.h.max(1)
    )
}

/// Compact 1-based coordinate string, e.g. `"C01R01"`.
pub fn coord_compact(item: &RepriceItem) -> String {
    format!("C{:02}R{:02}", item.x + 1, item.y + 1)
}

/// Write `bytes` to `path` atomically via a same-directory temp file + jittered-retry rename.
pub(crate) fn atomic_write_bytes(path: &Path, bytes: &[u8]) -> Result<()> {
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent).with_context(|| {
            format!("failed to create parent directory {}", parent.display())
        })?;
    }

    let seq = TMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    let pid = std::process::id();
    let file_name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "file".to_string());
    let tmp_path = path.with_file_name(format!("{file_name}.tmp.{pid}.{seq}"));

    {
        use std::io::Write;
        let mut f = std::fs::File::create(&tmp_path)
            .with_context(|| format!("failed to create temp file {}", tmp_path.display()))?;
        f.write_all(bytes)
            .with_context(|| format!("failed to write temp file {}", tmp_path.display()))?;
        f.sync_all()
            .with_context(|| format!("failed to sync temp file {}", tmp_path.display()))?;
    }

    // Retry atomic rename up to 5x with small deterministic jittered backoff to survive transient
    // Windows AV scanners or concurrent reader handles. NEVER fall back to non-atomic fs::write!
    let mut last_err: Option<std::io::Error> = None;
    for attempt in 0..5u64 {
        match std::fs::rename(&tmp_path, path) {
            Ok(()) => return Ok(()),
            Err(e) => {
                last_err = Some(e);
                if attempt < 4 {
                    let jitter =
                        ((pid as u64).wrapping_mul(31) ^ seq.wrapping_mul(17) ^ attempt) % 13;
                    let backoff_ms = (10u64 << attempt).min(60) + jitter;
                    std::thread::sleep(Duration::from_millis(backoff_ms));
                }
            }
        }
    }

    let _ = std::fs::remove_file(&tmp_path);
    match last_err {
        Some(e) => Err(anyhow::Error::new(e))
            .with_context(|| format!("atomic rename failed for {}", path.display())),
        None => anyhow::bail!("atomic rename failed for {}", path.display()),
    }
}

/// Persistent sidecar (`reprice_done.json`) tracking completed item IDs independently
/// of regenerated `reprice_sheet.json` files.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DoneState {
    #[serde(default, alias = "ids")]
    pub done_ids: Vec<String>,
}

impl DoneState {
    /// Parse `reprice_done.json`, accepting either `{ "done_ids": [...] }` or a bare `[...]` array.
    pub fn parse_json(raw: &str) -> Result<Self> {
        let trimmed = raw.trim_start();
        if trimmed.starts_with('[') {
            let done_ids: Vec<String> =
                serde_json::from_str(trimmed).context("invalid reprice_done.json array")?;
            return Ok(Self { done_ids });
        }
        serde_json::from_str::<Self>(trimmed).context("invalid reprice_done.json object")
    }

    /// Load `reprice_done.json` from `path`. Returns an empty [`DoneState`] if the file does not exist.
    pub fn load(path: &Path) -> Result<Self> {
        match std::fs::read_to_string(path) {
            Ok(raw) => Self::parse_json(&raw),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(e) => Err(e).with_context(|| format!("failed to read {}", path.display())),
        }
    }

    /// Atomically persist `reprice_done.json` via temp file + rename.
    pub fn save_atomic(&self, path: &Path) -> Result<()> {
        let json = serde_json::to_string_pretty(self)
            .context("failed to serialize DoneState to JSON")?;
        atomic_write_bytes(path, json.as_bytes())
    }

    /// Returns `true` if `id` is marked done.
    pub fn contains(&self, id: &str) -> bool {
        self.done_ids.iter().any(|d| d == id)
    }

    /// Mark `id` done. Returns `true` if newly inserted, `false` if already present.
    pub fn insert(&mut self, id: impl Into<String>) -> bool {
        let id = id.into();
        if self.contains(&id) {
            false
        } else {
            self.done_ids.push(id);
            true
        }
    }

    /// Remove `id` from the done list. Returns `true` if it was present.
    pub fn remove(&mut self, id: &str) -> bool {
        if let Some(pos) = self.done_ids.iter().position(|d| d == id) {
            self.done_ids.remove(pos);
            true
        } else {
            false
        }
    }

    /// Toggle `id` in memory. Returns `true` if `id` is now marked done, `false` if undone.
    pub fn toggle(&mut self, id: &str) -> bool {
        if self.remove(id) {
            false
        } else {
            self.done_ids.push(id.to_string());
            true
        }
    }

    /// Load `reprice_done.json`, toggle `id`, and atomically save back to disk.
    /// Returns `true` if `id` is now marked done, `false` if undone.
    pub fn toggle_and_save(path: &Path, id: &str) -> Result<bool> {
        let mut state = Self::load(path)?;
        let now_done = state.toggle(id);
        state.save_atomic(path)?;
        Ok(now_done)
    }

    /// Borrowed set of done IDs.
    pub fn as_set(&self) -> HashSet<&str> {
        self.done_ids.iter().map(String::as_str).collect()
    }

    /// Remove any done IDs that are no longer present in `sheet`. Returns how many were pruned.
    pub fn prune_to_sheet(&mut self, sheet: &RepriceSheet) -> usize {
        let valid: HashSet<&str> = sheet.items.iter().map(|it| it.id.as_str()).collect();
        let before = self.done_ids.len();
        self.done_ids.retain(|id| valid.contains(id.as_str()));
        before - self.done_ids.len()
    }
}

/// Toggle `id` directly inside `reprice_sheet.json`'s `done_ids` array and save atomically,
/// preserving any unknown top-level JSON keys.
///
/// Returns `true` if `id` was added to `done_ids`, or `false` if it was removed.
pub fn toggle_sheet_done_atomic(sheet_path: &Path, id: &str) -> Result<bool> {
    let raw = std::fs::read_to_string(sheet_path)
        .with_context(|| format!("failed to read {}", sheet_path.display()))?;
    let mut sheet = RepriceSheet::parse_json(&raw)?;
    let added = sheet.toggle_done_local(id);

    let serialized = if let Ok(mut doc) = serde_json::from_str::<serde_json::Value>(&raw)
        && let Some(obj) = doc.as_object_mut()
    {
        obj.insert("done_ids".to_string(), serde_json::json!(sheet.done_ids));
        serde_json::to_string_pretty(&doc)?
    } else {
        serde_json::to_string_pretty(&sheet)?
    };

    atomic_write_bytes(sheet_path, serialized.as_bytes())?;
    Ok(added)
}

/// Status returned by [`MerchantCache::ensure_loaded`] describing what changed on disk.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct MerchantLoadStatus {
    pub league_changed: bool,
    pub sheet_reloaded: bool,
    pub done_reloaded: bool,
    pub playbook_reloaded: bool,
}

impl MerchantLoadStatus {
    /// Returns `true` if any underlying file or active league changed.
    pub fn any_changed(self) -> bool {
        self.league_changed || self.sheet_reloaded || self.done_reloaded || self.playbook_reloaded
    }
}

/// Mtime-cached loader combining `reprice_sheet.json`, `reprice_done.json`, and
/// `morning_craft_playbook.json` for zero-I/O idle UI rendering.
#[derive(Debug)]
pub struct MerchantCache {
    poll_cooldown: Duration,
    cached_league: String,
    last_stat_check: Option<Instant>,
    sheet_cache_key: Option<(PathBuf, Option<SystemTime>)>,
    raw_sheet: Option<RepriceSheet>,
    done_cache_key: Option<(PathBuf, Option<SystemTime>)>,
    done_state: DoneState,
    merged_sheet: Option<std::sync::Arc<RepriceSheet>>,
    playbook_cache: PlaybookCache,
}

impl Default for MerchantCache {
    fn default() -> Self {
        Self::new()
    }
}

impl MerchantCache {
    /// Create a new cache with the default 2-second poll cooldown.
    pub fn new() -> Self {
        Self::with_cooldown(DEFAULT_POLL_COOLDOWN)
    }

    /// Create a new cache with a custom `stat` poll cooldown.
    pub fn with_cooldown(poll_cooldown: Duration) -> Self {
        Self {
            poll_cooldown,
            cached_league: String::new(),
            last_stat_check: None,
            sheet_cache_key: None,
            raw_sheet: None,
            done_cache_key: None,
            done_state: DoneState::default(),
            merged_sheet: None,
            playbook_cache: PlaybookCache::with_cooldown(poll_cooldown),
        }
    }

    /// Refresh all merchant files for `league` under `root` when the cooldown expires,
    /// the league changes, or `force` is true.
    pub fn ensure_loaded(&mut self, root: &Path, league: &str, force: bool) -> MerchantLoadStatus {
        self.ensure_loaded_with_fallback(root, None, league, force)
    }

    /// Same as [`Self::ensure_loaded`], with an optional fallback `data_dir` for
    /// `morning_craft_playbook.json`.
    pub fn ensure_loaded_with_fallback(
        &mut self,
        root: &Path,
        data_dir: Option<&Path>,
        league: &str,
        force: bool,
    ) -> MerchantLoadStatus {
        let league_changed = self.cached_league != league;
        if !force
            && !league_changed
            && self
                .last_stat_check
                .is_some_and(|t| t.elapsed() < self.poll_cooldown)
        {
            return MerchantLoadStatus::default();
        }
        self.cached_league = league.to_string();
        self.last_stat_check = Some(Instant::now());

        let mut status = MerchantLoadStatus {
            league_changed,
            ..MerchantLoadStatus::default()
        };

        // 1) reprice_sheet.json
        let s_path = reprice_sheet_path(root, league);
        let s_mtime = std::fs::metadata(&s_path)
            .ok()
            .and_then(|m| m.modified().ok());
        let s_key = (s_path.clone(), s_mtime);
        if force || self.sheet_cache_key.as_ref() != Some(&s_key) {
            self.sheet_cache_key = Some(s_key);
            self.raw_sheet = if s_mtime.is_some() {
                RepriceSheet::load(&s_path).ok()
            } else {
                None
            };
            status.sheet_reloaded = true;
        }

        // 2) reprice_done.json
        let d_path = reprice_done_path(root, league);
        let d_mtime = std::fs::metadata(&d_path)
            .ok()
            .and_then(|m| m.modified().ok());
        let d_key = (d_path.clone(), d_mtime);
        if force || self.done_cache_key.as_ref() != Some(&d_key) {
            self.done_cache_key = Some(d_key);
            self.done_state = if d_mtime.is_some() {
                DoneState::load(&d_path).unwrap_or_default()
            } else {
                DoneState::default()
            };
            status.done_reloaded = true;
        }

        if status.sheet_reloaded || status.done_reloaded {
            self.rebuild_merged_sheet();
        }

        // 3) morning_craft_playbook.json
        status.playbook_reloaded =
            self.playbook_cache
                .ensure_loaded_for_league(root, data_dir, league, force || league_changed);

        status
    }

    fn rebuild_merged_sheet(&mut self) {
        self.merged_sheet = self.raw_sheet.clone().map(|mut sheet| {
            sheet.merge_done_state(&self.done_state);
            std::sync::Arc::new(sheet)
        });
    }

    /// Force the next `ensure_loaded` call to re-stat and reload all files.
    pub fn invalidate(&mut self) {
        self.last_stat_check = None;
        self.sheet_cache_key = None;
        self.done_cache_key = None;
        self.playbook_cache.invalidate();
    }

    /// Cached reprice sheet with sidecar `reprice_done.json` IDs merged in.
    pub fn sheet(&self) -> Option<&RepriceSheet> {
        self.merged_sheet.as_deref()
    }

    /// Zero-clone `Arc` handle to the cached merged reprice sheet for GPUI render frames.
    pub fn sheet_arc(&self) -> Option<std::sync::Arc<RepriceSheet>> {
        self.merged_sheet.clone()
    }

    /// Mutable access to the cached merged reprice sheet (copy-on-write via `Arc::make_mut`).
    pub fn sheet_mut(&mut self) -> Option<&mut RepriceSheet> {
        self.merged_sheet.as_mut().map(std::sync::Arc::make_mut)
    }

    /// Cached sidecar [`DoneState`].
    pub fn done_state(&self) -> &DoneState {
        &self.done_state
    }

    /// Reconcile UI tab & item selection against the currently loaded sheet.
    ///
    /// Clears or falls back `selected_tab` cleanly to the first live tab whenever a previously
    /// selected tab disappears (e.g. after an in-game merchant tab rename), and clears
    /// `selected_item_id` if that item no longer lives in the active tab.
    pub fn reconcile_selection(
        &self,
        selected_tab: &mut Option<String>,
        selected_item_id: &mut Option<String>,
    ) {
        let Some(sheet) = self.merged_sheet.as_ref() else {
            *selected_tab = None;
            *selected_item_id = None;
            return;
        };
        let next_tab = sheet.resolve_selected_tab(selected_tab.as_deref());
        let tab_changed = *selected_tab != next_tab;
        *selected_tab = next_tab;
        if tab_changed {
            *selected_item_id = None;
        } else if let (Some(tab), Some(item_id)) =
            (selected_tab.as_deref(), selected_item_id.as_deref())
            && !sheet
                .items
                .iter()
                .any(|it| it.tab == tab && it.id == item_id)
        {
            *selected_item_id = None;
        }
    }

    /// Cached [`CraftPlaybook`], if loaded.
    pub fn playbook(&self) -> Option<&CraftPlaybook> {
        self.playbook_cache.playbook()
    }

    /// Cached playbook strategies slice.
    pub fn strategies(&self) -> &[PlaybookStrategy] {
        self.playbook_cache.strategies()
    }

    /// Cached playbook `updated_utc` timestamp.
    pub fn playbook_updated_utc(&self) -> &str {
        self.playbook_cache.updated_utc()
    }

    /// Optimistically toggle `id` in memory for 0ms UI responsiveness.
    /// Returns `true` if `id` is now marked done, `false` if undone.
    pub fn toggle_done_local(&mut self, id: &str) -> bool {
        if let Some(ref mut sheet) = self.merged_sheet {
            let added = Arc::make_mut(sheet).toggle_done_local(id);
            if added {
                self.done_state.insert(id.to_string());
            } else {
                self.done_state.remove(id);
            }
            added
        } else {
            self.done_state.toggle(id)
        }
    }

    /// Toggle `id` in memory AND atomically persist `reprice_done.json` under `root`/`league`.
    /// Returns `true` if `id` is now marked done, `false` if undone.
    pub fn toggle_done_and_persist(
        &mut self,
        root: &Path,
        league: &str,
        id: &str,
    ) -> Result<bool> {
        let now_done = self.toggle_done_local(id);
        let d_path = reprice_done_path(root, league);
        self.done_state.save_atomic(&d_path)?;
        let d_mtime = std::fs::metadata(&d_path)
            .ok()
            .and_then(|m| m.modified().ok());
        self.done_cache_key = Some((d_path, d_mtime));
        Ok(now_done)
    }
}

/// Format a Divine valuation as a strictly valid PoE2 integer buyout price (`1d`, `3d`, `50c`, `17c`).
///
/// Players cannot list decimal Divine prices like `2.58d` in PoE2:
/// - `<= 0` or non-finite returns `"0c"`.
/// - `>= 3.0d` rounds to whole Divines (`3d`, `9d`, ...).
/// - Cleanly near `1d` (`0.92..=1.08`), `2d` (`1.88..=2.12`), or `3d` (`2.88..3.0`) rounds to whole Divines (`1d`, `2d`, `3d`).
/// - Fractional `< 3.0d` converts to whole Chaos (step `5c` when `>= 20c`, step `1c` below `20c`, minimum `1c`).
pub fn format_listable_price(div_val: f64, chaos_per_div: f64) -> String {
    if !div_val.is_finite() || div_val <= 0.0 {
        return "0c".to_string();
    }
    let eff_cpd = if chaos_per_div.is_finite() && chaos_per_div > 0.0 {
        chaos_per_div
    } else {
        22.5
    };
    if div_val >= 3.0 {
        return format!("{}d", div_val.round().max(3.0) as u64);
    }
    if (2.88..3.0).contains(&div_val) {
        return "3d".to_string();
    }
    if (1.88..=2.12).contains(&div_val) {
        return "2d".to_string();
    }
    if (0.92..=1.08).contains(&div_val) {
        return "1d".to_string();
    }
    let raw_c = div_val * eff_cpd;
    let c = if raw_c >= 20.0 {
        ((raw_c / 5.0).round() * 5.0).max(20.0) as u64
    } else {
        raw_c.round().max(1.0) as u64
    };
    format!("{c}c")
}

// ----------------------------------------------------------------------------- Native Trade2 Live Tab Sync

const TRADE2_BASE_URL: &str = "https://www.pathofexile.com";
const MERCHANT_SYNC_UA: &str = "poe2-crafting-bench/2.0 (merchant-tabs)";
const MAX_TRADE2_COOLDOWN_WAIT_MS: u64 = 45_000;

/// Minimal live listing extracted from a GGG Trade2 `/api/trade2/fetch` result entry.
#[derive(Debug, Clone, PartialEq)]
pub struct LiveTradeListing {
    pub id: String,
    pub name: String,
    pub base: String,
    pub tab: String,
    pub x: u32,
    pub y: u32,
    pub w: u32,
    pub h: u32,
    pub price_amount: f64,
    pub price_currency: String,
    pub indexed_utc: String,
}

/// Summary returned by [`refresh_merchant_tabs_from_trade2`].
#[derive(Debug, Clone)]
pub struct LiveTabRefreshResult {
    pub sheet: RepriceSheet,
    pub account: String,
    pub fetched: usize,
    pub total_live: usize,
    pub tab_names: Vec<String>,
}

/// Resolve the seller account name cleanly without hardcoding any personal account:
/// 1. Explicit `account_override` (if non-empty)
/// 2. Per-league `craft_stash_config.json` (`account`)
/// 3. Existing `reprice_sheet.json` (`account`)
pub fn resolve_merchant_account(
    state_dir: &Path,
    league: &str,
    account_override: Option<&str>,
) -> Option<String> {
    if let Some(ov) = account_override
        && !ov.trim().is_empty()
    {
        return Some(ov.trim().to_string());
    }
    let cfg_path = craft_stash_config_path(state_dir, league);
    if let Ok(cfg) = CraftStashConfig::load(&cfg_path)
        && cfg.is_configured()
    {
        return Some(cfg.account.trim().to_string());
    }
    if let Some(sheet) = RepriceSheet::load_for_league(state_dir, league)
        && let Some(acct) = sheet.account
        && !acct.trim().is_empty()
    {
        return Some(acct.trim().to_string());
    }
    None
}

/// Parse one entry from `/api/trade2/fetch`'s `result` array into a [`LiveTradeListing`].
pub fn parse_live_trade_listing(entry: &serde_json::Value) -> Option<LiveTradeListing> {
    let listing = entry.get("listing")?;
    let item = entry.get("item")?;
    let id = entry
        .get("id")
        .and_then(|v| v.as_str())
        .or_else(|| item.get("id").and_then(|v| v.as_str()))?
        .trim()
        .to_string();
    if id.is_empty() {
        return None;
    }

    let stash = listing.get("stash");
    let tab = stash
        .and_then(|s| s.get("name"))
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("Merchant")
        .to_string();
    let x = stash
        .and_then(|s| s.get("x"))
        .and_then(|v| v.as_u64())
        .unwrap_or(0) as u32;
    let y = stash
        .and_then(|s| s.get("y"))
        .and_then(|v| v.as_u64())
        .unwrap_or(0) as u32;
    let w = item
        .get("w")
        .and_then(|v| v.as_u64())
        .unwrap_or(1)
        .max(1) as u32;
    let h = item
        .get("h")
        .and_then(|v| v.as_u64())
        .unwrap_or(1)
        .max(1) as u32;

    let price = listing.get("price");
    let price_amount = price
        .and_then(|p| p.get("amount"))
        .and_then(|v| v.as_f64())
        .unwrap_or(0.0);
    let price_currency = price
        .and_then(|p| p.get("currency"))
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim()
        .to_string();

    let indexed_utc = listing
        .get("indexed")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim()
        .to_string();

    let base = item
        .get("baseType")
        .or_else(|| item.get("typeLine"))
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim()
        .to_string();
    let raw_name = item
        .get("name")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim()
        .to_string();
    let name = if raw_name.is_empty() {
        base.clone()
    } else {
        raw_name
    };

    Some(LiveTradeListing {
        id,
        name,
        base,
        tab,
        x,
        y,
        w,
        h,
        price_amount,
        price_currency,
        indexed_utc,
    })
}

/// Rebuild a fresh [`RepriceSheet`] strictly from live Trade2 listings, pruning all renamed/old
/// tab names and vanished/sold items cleanly.
///
/// For any live listing whose `id` AND `current_price` match the previous sheet, existing solver
/// `action`/`new_price`/`reason` are preserved while `tab`, `(x, y, w, h)`, and `age_hours` are
/// updated strictly from the live listing. Items that were repriced or newly listed default to
/// `HOLD` (`"Live Trade2 sync"`). Wisdom-priced craft stash items are excluded.
pub fn build_live_refreshed_sheet(
    prev: Option<&RepriceSheet>,
    account: &str,
    live_listings: &[LiveTradeListing],
    grid_override: &HashMap<String, u32>,
    now: DateTime<Utc>,
) -> RepriceSheet {
    let prev_by_id: HashMap<&str, &RepriceItem> = prev
        .map(|s| s.items.iter().map(|it| (it.id.as_str(), it)).collect())
        .unwrap_or_default();
    let prev_done: HashSet<&str> = prev.map(RepriceSheet::done_set).unwrap_or_default();

    let mut items: Vec<RepriceItem> = Vec::with_capacity(live_listings.len());
    let mut kept_done: Vec<String> = Vec::new();
    let mut seen_ids: HashSet<&str> = HashSet::new();

    for entry in live_listings {
        if entry.price_currency.eq_ignore_ascii_case("wisdom") {
            continue;
        }
        if !seen_ids.insert(entry.id.as_str()) {
            continue;
        }
        let current_price = if entry.price_amount.is_finite() && entry.price_amount > 0.0 {
            format_price_label(entry.price_amount, &entry.price_currency)
        } else {
            String::new()
        };
        let age_hours = compute_listing_age_hours(&entry.indexed_utc, now);

        let (action, new_price, reason, inflation_bleed_pct) =
            match prev_by_id.get(entry.id.as_str()) {
                Some(old) if old.current_price == current_price => {
                    if prev_done.contains(entry.id.as_str()) {
                        kept_done.push(entry.id.clone());
                    }
                    (
                        old.action.clone(),
                        old.new_price.clone(),
                        old.reason.clone(),
                        old.inflation_bleed_pct,
                    )
                }
                _ => (
                    RepriceAction::Hold.as_str().to_string(),
                    current_price.clone(),
                    "Live Trade2 sync".to_string(),
                    None,
                ),
            };

        items.push(RepriceItem {
            id: entry.id.clone(),
            name: entry.name.clone(),
            base: entry.base.clone(),
            tab: entry.tab.clone(),
            x: entry.x,
            y: entry.y,
            w: entry.w.max(1),
            h: entry.h.max(1),
            current_price,
            new_price,
            action,
            reason,
            age_hours,
            inflation_bleed_pct,
        });
    }

    items.sort_by(|a, b| {
        a.tab
            .to_ascii_lowercase()
            .cmp(&b.tab.to_ascii_lowercase())
            .then_with(|| (a.y, a.x).cmp(&(b.y, b.x)))
            .then_with(|| a.id.cmp(&b.id))
    });

    // Rebuild tabs strictly from live items (zero stale/renamed tab remnants).
    let mut tabs: HashMap<String, RepriceTabMeta> = HashMap::new();
    let mut max_extents: HashMap<String, u32> = HashMap::new();
    for it in &items {
        let ext = (it.x + it.w.max(1)).max(it.y + it.h.max(1));
        max_extents
            .entry(it.tab.clone())
            .and_modify(|m| *m = (*m).max(ext))
            .or_insert(ext);

        let meta = tabs.entry(it.tab.clone()).or_insert_with(|| RepriceTabMeta {
            name: it.tab.clone(),
            grid: DEFAULT_GRID_DIM,
            total: 0,
            cut: 0,
            hold: 0,
            raise: 0,
            craft: 0,
        });
        meta.total += 1;
        match it.parsed_action() {
            RepriceAction::Cut => meta.cut += 1,
            RepriceAction::Raise => meta.raise += 1,
            RepriceAction::Craft => meta.craft += 1,
            RepriceAction::Hold => meta.hold += 1,
        }
    }

    for (tab_name, meta) in &mut tabs {
        if let Some(&ov) = grid_override.get(tab_name) {
            meta.grid = normalize_grid_dim(ov);
        } else if max_extents.get(tab_name).copied().unwrap_or(0) > DEFAULT_GRID_DIM {
            meta.grid = QUAD_GRID_DIM;
        } else {
            meta.grid = DEFAULT_GRID_DIM;
        }
    }

    RepriceSheet {
        schema_version: Some(SUPPORTED_SHEET_SCHEMA_VERSION),
        at_utc: now.format("%Y-%m-%dT%H:%M:%SZ").to_string(),
        account: (!account.trim().is_empty()).then(|| account.trim().to_string()),
        grid_rect: prev.and_then(|s| s.grid_rect),
        tabs,
        items,
        done_ids: kept_done,
    }
}

fn compute_listing_age_hours(indexed_utc: &str, now: DateTime<Utc>) -> f64 {
    let trimmed = indexed_utc.trim();
    if trimmed.is_empty() {
        return 0.0;
    }
    let Ok(indexed) = DateTime::parse_from_rfc3339(trimmed) else {
        return 0.0;
    };
    let secs = (now - indexed.with_timezone(&Utc)).num_seconds().max(0) as f64;
    ((secs / 3600.0) * 10.0).round() / 10.0
}

fn build_securable_search_payload(
    account: &str,
    currency_band: Option<(&str, u32)>,
    sort_dir: &str,
) -> serde_json::Value {
    let mut tf = serde_json::Map::new();
    tf.insert(
        "account".to_string(),
        serde_json::json!({ "input": account }),
    );
    if let Some((curr, min_val)) = currency_band {
        tf.insert(
            "price".to_string(),
            serde_json::json!({ "option": curr, "min": min_val }),
        );
    }
    serde_json::json!({
        "query": {
            "status": { "option": "securable" },
            "filters": {
                "trade_filters": { "filters": tf }
            }
        },
        "sort": { "price": sort_dir }
    })
}

fn trade2_post_search(
    agent: &ureq::Agent,
    rl_path: &Path,
    url: &str,
    body: &serde_json::Value,
) -> Result<serde_json::Value> {
    let _ = wait_for_search_rate_limit_with_max(rl_path, MAX_TRADE2_COOLDOWN_WAIT_MS)?;
    let mut resp = agent
        .post(url)
        .header("User-Agent", MERCHANT_SYNC_UA)
        .header("Accept", "application/json")
        .send_json(body)
        .context("Trade2 merchant search request failed")?;
    let status = resp.status().as_u16();
    let (retry_after, _pace_ms) = record_response_headers(rl_path, resp.headers(), status == 429);
    if status == 429 {
        let ra = retry_after.unwrap_or(60);
        bail!("Trade2 search rate limited (429), retry after {ra}s");
    }
    if !(200..300).contains(&status) {
        bail!("Trade2 search HTTP {status}");
    }
    resp.body_mut()
        .read_json()
        .context("invalid JSON from Trade2 merchant search")
}

fn trade2_get_fetch(
    agent: &ureq::Agent,
    rl_path: &Path,
    url: &str,
) -> Result<serde_json::Value> {
    let _ =
        wait_for_fetch_rate_limit_with_max(rl_path, FETCH_MIN_PACE_MS, MAX_TRADE2_COOLDOWN_WAIT_MS)?;
    let mut resp = agent
        .get(url)
        .header("User-Agent", MERCHANT_SYNC_UA)
        .header("Accept", "application/json")
        .call()
        .context("Trade2 merchant fetch request failed")?;
    let status = resp.status().as_u16();
    let (retry_after, _pace_ms) = record_response_headers(rl_path, resp.headers(), status == 429);
    if status == 429 {
        let ra = retry_after.unwrap_or(60);
        bail!("Trade2 fetch rate limited (429), retry after {ra}s");
    }
    if !(200..300).contains(&status) {
        bail!("Trade2 fetch HTTP {status}");
    }
    resp.body_mut()
        .read_json()
        .context("invalid JSON from Trade2 merchant fetch")
}

/// Natively refresh live Merchant Tab names, coordinates, and prices directly from GGG Trade2
/// without using any stale item-ID cache, cooperating with per-league `trade2_rate_limit.json`.
///
/// Reads seller account cleanly from `account_override`, `craft_stash_config.json`, or existing
/// `reprice_sheet.json`, rebuilds `tabs` strictly from currently live listings (pruning renamed
/// and vanished tabs cleanly), preserves existing solver recommendations for unchanged prices,
/// and atomically writes `reprice_sheet.json`.
pub fn refresh_merchant_tabs_from_trade2(
    state_dir: &Path,
    league: &str,
    account_override: Option<&str>,
) -> Result<LiveTabRefreshResult> {
    let account = resolve_merchant_account(state_dir, league, account_override).ok_or_else(|| {
        let cfg_p = craft_stash_config_path(state_dir, league);
        anyhow::anyhow!(
            "Merchant account is not configured. Set \"account\" in {} (e.g. {{\"account\":\"YourName#1234\"}}) or ensure reprice_sheet.json has an \"account\" field.",
            cfg_p.display()
        )
    })?;

    let league_dir = league_dir_under(state_dir, league);
    let rl_path = trade2_rate_limit_path(&league_dir);
    let sheet_path = reprice_sheet_path(state_dir, league);
    let prev_sheet = RepriceSheet::load(&sheet_path).ok();
    let grid_override = CraftStashConfig::load_for_league(state_dir, league)
        .map(|c| c.grid_override)
        .unwrap_or_default();

    let agent = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(20)))
        .http_status_as_error(false)
        .build()
        .new_agent();

    let search_url = format!(
        "{TRADE2_BASE_URL}/api/trade2/search/poe2/{}",
        url_encode_segment(league)
    );

    let mut seen_ids: HashSet<String> = HashSet::new();
    let mut live_listings: Vec<LiveTradeListing> = Vec::new();

    let mut run_batch = |body: &serde_json::Value| -> Result<(usize, usize)> {
        let sjson = trade2_post_search(&agent, &rl_path, &search_url, body)?;
        let Some(qid) = sjson.get("id").and_then(|v| v.as_str()) else {
            return Ok((0, 0));
        };
        let total = sjson.get("total").and_then(|v| v.as_u64()).unwrap_or(0) as usize;
        let all_ids: Vec<&str> = sjson
            .get("result")
            .and_then(|v| v.as_array())
            .map(|arr| arr.iter().filter_map(|v| v.as_str()).collect())
            .unwrap_or_default();
        let returned_len = all_ids.len();

        let fresh_ids: Vec<&str> = all_ids
            .into_iter()
            .filter(|id| seen_ids.insert((*id).to_string()))
            .collect();

        for chunk in fresh_ids.chunks(10) {
            let fetch_url = format!(
                "{TRADE2_BASE_URL}/api/trade2/fetch/{}?query={qid}&realm=poe2",
                chunk.join(",")
            );
            let fjson = trade2_get_fetch(&agent, &rl_path, &fetch_url)?;
            if let Some(arr) = fjson.get("result").and_then(|v| v.as_array()) {
                for entry in arr {
                    if let Some(parsed) = parse_live_trade_listing(entry) {
                        live_listings.push(parsed);
                    }
                }
            }
        }
        Ok((total, returned_len))
    };

    let broad_body = build_securable_search_payload(&account, None, "desc");
    let (broad_total, broad_ret) = run_batch(&broad_body)?;

    if broad_total > broad_ret {
        for &(curr, min_val) in &[("divine", 1u32), ("chaos", 1u32), ("exalted", 1u32)] {
            let q_desc = build_securable_search_payload(&account, Some((curr, min_val)), "desc");
            let (band_total, band_ret) = run_batch(&q_desc)?;
            if band_total > band_ret {
                let q_asc = build_securable_search_payload(&account, Some((curr, min_val)), "asc");
                let _ = run_batch(&q_asc)?;
            }
        }
    }

    let mut sheet = build_live_refreshed_sheet(
        prev_sheet.as_ref(),
        &account,
        &live_listings,
        &grid_override,
        Utc::now(),
    );
    sheet
        .save_atomic(&sheet_path)
        .with_context(|| format!("failed to save {}", sheet_path.display()))?;

    let done_path = reprice_done_path(state_dir, league);
    if let Ok(done) = DoneState::load(&done_path) {
        sheet.merge_done_state(&done);
    }

    let tab_names = sheet.ordered_tabs();
    let fetched = sheet.items.len();
    Ok(LiveTabRefreshResult {
        sheet,
        account,
        fetched,
        total_live: broad_total.max(fetched),
        tab_names,
    })
}
