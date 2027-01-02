//! Data-driven Normal Crafting Base Opportunity Scanner (`poe2-merchant::base_scanner`).
//!
//! Evaluates uncorrupted `Rarity: Normal` crafting bases (Standard, Socket-Exceptional `+1S`,
//! and Quality-Exceptional `>20%`) from `<league_dir>/normal_base_prices.json` directly through
//! our pure-rules Bellman/MDP Craft Advisor (`advise_item_v3`), persists merged evaluations
//! atomically to `<league_dir>/base_craft_scan.json`, and builds verified 1-click Trade2 buy URLs.
//!
//! Zero hardcoded slot/mod lists, base names, or fallback prices, `#![forbid(unsafe_code)]`.

#![forbid(unsafe_code)]

use crate::craft_advisor::{
    CraftAdvisorRequest, DEFAULT_MIN_CONFIDENCE, advise_item_v3, estimate_rare_outcome_confidence,
};
use crate::local_model::{
    load_local_factor_model_cached_arc, load_model_overrides_cached_arc,
};
use crate::normal_bases::{
    NormalBasePriceEntry, NormalBasePriceTable, load_normal_base_prices_cached_arc,
};
use crate::paths::base_craft_scan_path;
use crate::recipes::build_trade2_search_url;
use crate::sheet::atomic_write_bytes;
use crate::v3_pricer::V3PriceSource;
use anyhow::{Context, Result};
use chrono::{DateTime, Utc};
use poe2_craft_solver::base_items::BaseItemsDb;
use poe2_craft_solver::{Poe2Db, SolverPrices, normal_max_sockets, resolve_slot_key, strip_base_prefixes};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

/// Current schema version for `<league_dir>/base_craft_scan.json`.
pub const BASE_CRAFT_SCAN_SCHEMA_VERSION: u32 = 1;

/// Default minimum Trade2 listing depth required for a base entry to be scanned.
pub const DEFAULT_BASE_SCAN_MIN_LISTED: u32 = 15;

/// Default minimum item level included in a batch base scan.
pub const DEFAULT_BASE_SCAN_MIN_ILVL: u32 = 75;

/// Default maximum number of bases evaluated in a single batch scan pass.
pub const DEFAULT_BASE_SCAN_LIMIT: usize = 120;

fn default_schema_version() -> u32 {
    BASE_CRAFT_SCAN_SCHEMA_VERSION
}

fn default_20() -> u32 {
    20
}

#[inline]
fn round_4dp(v: f64) -> f64 {
    if v.is_finite() {
        (v * 10_000.0).round() * 0.0001
    } else {
        0.0
    }
}

#[inline]
fn round_1dp(v: f64) -> f64 {
    if v.is_finite() {
        (v * 10.0).round() * 0.1
    } else {
        0.0
    }
}

fn now_epoch_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn format_utc_from_epoch(epoch_secs: u64) -> String {
    if epoch_secs > 0
        && let Some(dt) = DateTime::<Utc>::from_timestamp(epoch_secs as i64, 0)
    {
        return dt.format("%Y-%m-%dT%H:%M:%SZ").to_string();
    }
    Utc::now().format("%Y-%m-%dT%H:%M:%SZ").to_string()
}

/// Stable composite identity for one Normal crafting base bucket.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct BaseScanKey {
    pub base_type: String,
    pub ilvl_min: u32,
    pub sockets: u32,
    #[serde(default = "default_20")]
    pub max_quality: u32,
    pub exceptional: bool,
}

impl BaseScanKey {
    /// Construct a canonical key from a [`NormalBasePriceEntry`].
    pub fn from_entry(entry: &NormalBasePriceEntry) -> Self {
        Self {
            base_type: strip_base_prefixes(&entry.base_type).trim().to_string(),
            ilvl_min: entry.ilvl_min,
            sockets: entry.effective_sockets(),
            max_quality: entry.max_quality.max(20),
            exceptional: entry.exceptional,
        }
    }

    /// Canonical lowercase string key for O(1) HashMap / UI lookups.
    pub fn canonical_key(&self) -> String {
        base_entry_key(
            &self.base_type,
            self.ilvl_min,
            self.sockets,
            self.max_quality,
            self.exceptional,
        )
    }
}

/// Deterministic canonical string key for a Normal crafting base bucket.
pub fn base_entry_key(
    base_type: &str,
    ilvl_min: u32,
    sockets: u32,
    max_quality: u32,
    exceptional: bool,
) -> String {
    let norm = strip_base_prefixes(base_type).trim().to_ascii_lowercase();
    let q = max_quality.max(20);
    let exc = u8::from(exceptional);
    format!("{norm}|i{ilvl_min}|s{sockets}|q{q}|e{exc}")
}

/// Compact preview of one top outcome branch for a recommended Normal base craft.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct BaseOutcomePreview {
    pub prob_pct: f64,
    pub label: String,
    pub value_div: f64,
    pub is_hit: bool,
}

/// Evaluated crafting economics, best Bellman/MDP move, verbatim item text, and verified
/// 1-click Trade2 buy link for one Normal crafting base bucket.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct BaseCraftEvaluation {
    pub key: String,
    pub base_type: String,
    pub slot_key: String,
    pub ilvl_min: u32,
    pub exceptional: bool,
    pub normal_max_sockets: u32,
    pub sockets: u32,
    #[serde(default = "default_20")]
    pub max_quality: u32,
    pub total_listed: u32,
    pub sample_count: u32,
    pub base_price_div: f64,
    pub base_fast_div: f64,
    pub best_move_id: String,
    pub best_action: String,
    pub best_badge: String,
    pub craft_cost_div: f64,
    /// Full expected crafting spend across step 1 + downstream Bellman/MDP continuations & retries.
    #[serde(default)]
    pub total_expected_cost_div: f64,
    pub expected_value_div: f64,
    pub expected_net_div: f64,
    pub roi_pct: f64,
    pub hit_chance_pct: f64,
    pub confidence: u8,
    /// Calibrated confidence of the Normal base clearing floor (`normal_base_prices.json`).
    #[serde(default)]
    pub base_confidence: u8,
    /// Calibrated confidence of the predicted Rare craft outcome(s) in `LocalFactorModel`.
    #[serde(default)]
    pub outcome_confidence: u8,
    pub confidence_gated: bool,
    #[serde(default)]
    pub steps: Vec<String>,
    #[serde(default)]
    pub top_outcomes: Vec<BaseOutcomePreview>,
    pub item_text: String,
    pub trade_url: String,
    pub evaluated_at_utc: String,
}

impl BaseCraftEvaluation {
    /// Human-readable short type label (`"Normal"`, `"2S Exc"`, `"Q21+ Exc"`, `"Q24% Exc"`, etc.).
    pub fn variant_label(&self) -> String {
        if !self.exceptional {
            return "Normal".to_string();
        }
        let is_sock = self.sockets > self.normal_max_sockets;
        let is_qual = self.max_quality > 20;
        match (is_sock, is_qual) {
            (true, true) => format!("{}S Q21+", self.sockets),
            (true, false) => format!("{}S Exc", self.sockets),
            (false, true) => {
                if self.max_quality <= 30 {
                    format!("Q{}% Exc", self.max_quality)
                } else {
                    "Q21+ Exc".to_string()
                }
            }
            (false, false) => "Exc".to_string(),
        }
    }
}

/// Per-league persisted Normal crafting base scan cache (`<league_dir>/base_craft_scan.json`).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct BaseCraftScanCache {
    #[serde(default = "default_schema_version")]
    pub schema_version: u32,
    #[serde(default)]
    pub league: String,
    #[serde(default)]
    pub generated_at_utc: String,
    #[serde(default)]
    pub chaos_per_div: f64,
    #[serde(default)]
    pub ex_per_div: f64,
    #[serde(default)]
    pub entries: Vec<BaseCraftEvaluation>,
}

impl BaseCraftScanCache {
    /// Parse `base_craft_scan.json` from a JSON string.
    pub fn parse_json(raw: &str) -> Result<Self, serde_json::Error> {
        serde_json::from_str(raw)
    }

    /// Load `base_craft_scan.json` from disk, returning an empty cache if missing or invalid.
    pub fn load_optional(path: &Path) -> Self {
        let Ok(raw) = std::fs::read_to_string(path) else {
            return Self::default();
        };
        Self::parse_json(&raw).unwrap_or_default()
    }

    /// Atomically serialize and save this cache to disk.
    pub fn save_atomic(&self, path: &Path) -> Result<()> {
        let bytes = serde_json::to_vec_pretty(self).context("serialize BaseCraftScanCache")?;
        atomic_write_bytes(path, &bytes)
    }

    /// O(1) lookup map indexed by canonical [`BaseCraftEvaluation::key`].
    pub fn by_key_map(&self) -> HashMap<String, &BaseCraftEvaluation> {
        let mut map = HashMap::with_capacity(self.entries.len());
        for entry in &self.entries {
            map.insert(entry.key.clone(), entry);
        }
        map
    }
}

type BaseScanCacheMap = HashMap<PathBuf, (u64, u64, Arc<BaseCraftScanCache>)>;
static BASE_CRAFT_SCAN_CACHE: OnceLock<Mutex<BaseScanCacheMap>> = OnceLock::new();

/// Load `<league_dir>/base_craft_scan.json` with an in-process `(mtime, len)` cache
/// (`<0.01ms` warm hit, zero network). Returns an empty cache gracefully when missing.
pub fn load_base_craft_scan_cached_arc(league_dir: &Path) -> Arc<BaseCraftScanCache> {
    if league_dir.as_os_str().is_empty() {
        return Arc::new(BaseCraftScanCache::default());
    }
    let path = base_craft_scan_path(league_dir);
    let Ok(meta) = std::fs::metadata(&path) else {
        return Arc::new(BaseCraftScanCache::default());
    };
    let mtime_s = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_secs());
    let len = meta.len();

    let cache = BASE_CRAFT_SCAN_CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    if let Ok(guard) = cache.lock()
        && let Some((cm, cl, arc)) = guard.get(&path)
        && *cm == mtime_s
        && *cl == len
    {
        return Arc::clone(arc);
    }

    let loaded = Arc::new(BaseCraftScanCache::load_optional(&path));
    if let Ok(mut guard) = cache.lock() {
        if guard.len() >= 32 {
            guard.clear();
        }
        guard.insert(path, (mtime_s, len, Arc::clone(&loaded)));
    }
    loaded
}

/// Filtering and priority options for [`scan_normal_bases`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BaseScanOptions {
    /// Optional case-insensitive substring filter on `slot_key` or `base_type`.
    pub slot_filter: Option<String>,
    /// Minimum `total_listed` threshold (default: [`DEFAULT_BASE_SCAN_MIN_LISTED`] = `15`).
    pub min_listed: u32,
    /// Minimum `ilvl_min` threshold (default: [`DEFAULT_BASE_SCAN_MIN_ILVL`] = `75`).
    pub min_ilvl: u32,
    /// Optional filter on `exceptional` (`Some(true)` = exceptional only, `Some(false)` = standard
    /// only, `None` = both).
    pub exceptional_filter: Option<bool>,
    /// Maximum number of bases to evaluate in this pass (default: [`DEFAULT_BASE_SCAN_LIMIT`] = `120`).
    pub limit: usize,
}

impl Default for BaseScanOptions {
    fn default() -> Self {
        Self {
            slot_filter: None,
            min_listed: DEFAULT_BASE_SCAN_MIN_LISTED,
            min_ilvl: DEFAULT_BASE_SCAN_MIN_ILVL,
            exceptional_filter: None,
            limit: DEFAULT_BASE_SCAN_LIMIT,
        }
    }
}

/// Result returned by [`scan_normal_bases`], containing both the freshly evaluated entries from
/// this pass and the full merged [`BaseCraftScanCache`] persisted to disk.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct BaseScanRunResult {
    pub evaluated: Vec<BaseCraftEvaluation>,
    pub cache: BaseCraftScanCache,
    pub total_table_entries: usize,
    pub candidates_matched: usize,
    pub elapsed_ms: u64,
}

/// Sort order for browsing evaluated bases (`pcb bases list` and GPUI `Bases` tab).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum BaseSortOrder {
    /// Expected net crafting profit descending (`expected_net_div`).
    #[default]
    Net,
    /// Expected ROI percentage descending (`roi_pct`).
    Roi,
    /// Base clearing price ascending (`base_price_div`, cheapest entry bases first).
    Price,
    /// Trade2 listing count descending (`total_listed`, most liquid bases first).
    Listed,
}

/// Filter parameters for browsing cached [`BaseCraftEvaluation`] entries.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BaseListFilter {
    pub slot_filter: Option<String>,
    pub min_ilvl: u32,
    pub exceptional_only: bool,
    pub profitable_only: bool,
    pub sort: BaseSortOrder,
    pub limit: usize,
}

fn cmp_eval_net_desc(a: &BaseCraftEvaluation, b: &BaseCraftEvaluation) -> std::cmp::Ordering {
    b.expected_net_div
        .total_cmp(&a.expected_net_div)
        .then_with(|| b.roi_pct.total_cmp(&a.roi_pct))
        .then_with(|| b.total_listed.cmp(&a.total_listed))
        .then_with(|| a.key.cmp(&b.key))
}

/// Filter and sort a slice of [`BaseCraftEvaluation`] entries deterministically.
pub fn filter_and_sort_base_evaluations<'a>(
    entries: &'a [BaseCraftEvaluation],
    filter: &BaseListFilter,
) -> Vec<&'a BaseCraftEvaluation> {
    let slot_needle = filter
        .slot_filter
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_ascii_lowercase);

    let mut out: Vec<&'a BaseCraftEvaluation> = entries
        .iter()
        .filter(|e| {
            if e.ilvl_min < filter.min_ilvl {
                return false;
            }
            if filter.exceptional_only && !e.exceptional {
                return false;
            }
            if filter.profitable_only && (e.expected_net_div <= 0.0 || e.confidence_gated) {
                return false;
            }
            if let Some(ref needle) = slot_needle {
                let hit_slot = e.slot_key.to_ascii_lowercase().contains(needle);
                let hit_base = e.base_type.to_ascii_lowercase().contains(needle);
                if !hit_slot && !hit_base {
                    return false;
                }
            }
            true
        })
        .collect();

    match filter.sort {
        BaseSortOrder::Net => out.sort_by(|a, b| cmp_eval_net_desc(a, b)),
        BaseSortOrder::Roi => out.sort_by(|a, b| {
            b.roi_pct
                .total_cmp(&a.roi_pct)
                .then_with(|| cmp_eval_net_desc(a, b))
        }),
        BaseSortOrder::Price => out.sort_by(|a, b| {
            a.base_price_div
                .total_cmp(&b.base_price_div)
                .then_with(|| cmp_eval_net_desc(a, b))
        }),
        BaseSortOrder::Listed => out.sort_by(|a, b| {
            b.total_listed
                .cmp(&a.total_listed)
                .then_with(|| cmp_eval_net_desc(a, b))
        }),
    }

    if filter.limit > 0 && out.len() > filter.limit {
        out.truncate(filter.limit);
    }
    out
}

/// Fallback mapping from canonical `slot_key` to PoE2 clipboard `Item Class:` when a base is not
/// present in `base_items_1_0.json`.
fn fallback_item_class_from_slot_key(slot_key: &str) -> String {
    let low = slot_key.trim().to_ascii_lowercase();
    if low.starts_with("body armour") {
        return "Body Armours".to_string();
    }
    if low.starts_with("boots") {
        return "Boots".to_string();
    }
    if low.starts_with("gloves") {
        return "Gloves".to_string();
    }
    if low.starts_with("helmet") {
        return "Helmets".to_string();
    }
    if low == "focus" || low == "foci" {
        return "Foci".to_string();
    }
    if low == "buckler" || low == "bucklers" {
        return "Bucklers".to_string();
    }
    if low.contains("shield") || low == "targe" {
        return "Shields".to_string();
    }
    if low.starts_with("quiver") {
        return "Quivers".to_string();
    }
    if low.starts_with("belt") {
        return "Belts".to_string();
    }
    if low.starts_with("ring") {
        return "Rings".to_string();
    }
    if low.starts_with("amulet") {
        return "Amulets".to_string();
    }
    if low.starts_with("wand") {
        return "Wands".to_string();
    }
    if low.starts_with("sceptre") {
        return "Sceptres".to_string();
    }
    if low.starts_with("quarterstaff") || low.starts_with("quarterstaves") {
        return "Quarterstaves".to_string();
    }
    if low.starts_with("staff") || low.starts_with("staves") {
        return "Staves".to_string();
    }
    if low.starts_with("crossbow") {
        return "Crossbows".to_string();
    }
    if low.starts_with("bow") {
        return "Bows".to_string();
    }
    if low.starts_with("spear") {
        return "Spears".to_string();
    }
    if low.starts_with("talisman") {
        return "Talismans".to_string();
    }
    if low.starts_with("dagger") {
        return "Daggers".to_string();
    }
    if low.starts_with("claw") {
        return "Claws".to_string();
    }
    if low.starts_with("flail") {
        return "Flails".to_string();
    }
    if low.starts_with("trap") {
        return "Traps".to_string();
    }
    if low == "two-hand sword" || low == "two hand sword" {
        return "Two Hand Swords".to_string();
    }
    if low == "one-hand sword" || low == "one hand sword" {
        return "One Hand Swords".to_string();
    }
    if low == "two-hand mace" || low == "two hand mace" {
        return "Two Hand Maces".to_string();
    }
    if low == "one-hand mace" || low == "one hand mace" {
        return "One Hand Maces".to_string();
    }
    if low == "two-hand axe" || low == "two hand axe" {
        return "Two Hand Axes".to_string();
    }
    if low == "one-hand axe" || low == "one hand axe" {
        return "One Hand Axes".to_string();
    }
    if low.contains("jewel") || low.contains("time-lost") {
        return "Jewels".to_string();
    }
    if low.contains("tablet") {
        return "Tablet".to_string();
    }
    let trimmed = slot_key.trim();
    if trimmed.is_empty() {
        "Unknown".to_string()
    } else {
        trimmed.to_string()
    }
}

/// Effective synthesized quality (`21..=30`, or `21` for poe2way's `max_quality = 40` bucket)
/// ONLY for quality-exceptional bases (`max_quality > 20 && sockets <= normal_max_sockets`).
fn synthesized_quality_pct(sockets: u32, normal_max_sockets: u32, max_quality: u32) -> u8 {
    if max_quality > 20 && sockets <= normal_max_sockets {
        if max_quality <= 30 {
            max_quality as u8
        } else {
            21
        }
    } else {
        0
    }
}

/// Synthesize verbatim PoE2 1.0 `Rarity: Normal` clipboard text for a crafting base using
/// authoritative [`BaseItemsDb`] (`base_items_1_0.json`) metadata — zero hardcoded base stats.
#[allow(clippy::too_many_arguments)]
pub fn synthesize_normal_base_text(
    base_type: &str,
    slot_key: &str,
    ilvl_min: u32,
    sockets: u32,
    normal_max_sockets_val: u32,
    max_quality: u32,
    exceptional: bool,
    base_db: &BaseItemsDb,
) -> String {
    let clean_base = strip_base_prefixes(base_type).trim();
    let spec_opt = base_db.lookup(clean_base);
    let canonical_name = spec_opt.map_or(clean_base, |s| s.name.as_str());
    let item_class = spec_opt
        .map(|s| s.item_class.clone())
        .filter(|c| !c.trim().is_empty())
        .unwrap_or_else(|| fallback_item_class_from_slot_key(slot_key));

    let norm_max = if normal_max_sockets_val > 0 {
        normal_max_sockets_val
    } else {
        u32::from(normal_max_sockets(slot_key))
    };
    let synth_q = synthesized_quality_pct(sockets, norm_max, max_quality);
    let q_mult = 1.0 + (f64::from(synth_q) / 100.0);
    let aug_suffix = if synth_q > 0 { " (augmented)" } else { "" };

    let mut out = String::with_capacity(256);
    let _ = writeln!(out, "Item Class: {item_class}");
    let _ = writeln!(out, "Rarity: Normal");
    if exceptional {
        let _ = writeln!(out, "Exceptional {canonical_name}");
    } else {
        let _ = writeln!(out, "{canonical_name}");
    }

    let mut prop_lines: Vec<String> = Vec::new();
    if synth_q > 0 {
        prop_lines.push(format!("Quality: +{synth_q}% (augmented)"));
    }
    if let Some(spec) = spec_opt {
        if spec.ar > 0.0 {
            let v = (spec.ar * q_mult).round() as i64;
            prop_lines.push(format!("Armour: {v}{aug_suffix}"));
        }
        if spec.ev > 0.0 {
            let v = (spec.ev * q_mult).round() as i64;
            prop_lines.push(format!("Evasion Rating: {v}{aug_suffix}"));
        }
        if spec.es > 0.0 {
            let v = (spec.es * q_mult).round() as i64;
            prop_lines.push(format!("Energy Shield: {v}{aug_suffix}"));
        }
        if spec.phys_min > 0.0 && spec.phys_max > 0.0 {
            let pmin = (spec.phys_min * q_mult).round() as i64;
            let pmax = (spec.phys_max * q_mult).round() as i64;
            prop_lines.push(format!("Physical Damage: {pmin}-{pmax}{aug_suffix}"));
        }
        if spec.crit > 0.0 {
            prop_lines.push(format!("Critical Hit Chance: {:.2}%", spec.crit));
        }
        if spec.aps > 0.0 {
            prop_lines.push(format!("Attacks per Second: {:.2}", spec.aps));
        }
    }

    if !prop_lines.is_empty() {
        let _ = writeln!(out, "--------");
        for line in prop_lines {
            let _ = writeln!(out, "{line}");
        }
    }

    if sockets > 0 {
        let sock_count = sockets.min(6) as usize;
        let sock_str = vec!["S"; sock_count].join(" ");
        let _ = writeln!(out, "--------");
        let _ = writeln!(out, "Sockets: {sock_str}");
    }

    let eff_ilvl = ilvl_min.clamp(1, 100);
    let _ = writeln!(out, "--------");
    let _ = write!(out, "Item Level: {eff_ilvl}");
    out
}

/// Build the PoE2 1.0 Trade2 JSON search payload for buying a Normal crafting base with full
/// craft-base legality gates (`status: securable`, `rarity: normal`, `corrupted: false`,
/// `ilvl.min`, exact `rune_sockets` / `quality` filters, `sort: price asc`, zero currency lock).
pub fn build_normal_base_trade2_query(
    base_type: &str,
    ilvl_min: u32,
    sockets: u32,
    normal_max_sockets_val: u32,
    max_quality: u32,
    exceptional: bool,
) -> serde_json::Value {
    let clean_base = strip_base_prefixes(base_type).trim();
    let mut misc_filters = serde_json::Map::new();
    misc_filters.insert(
        "corrupted".to_string(),
        serde_json::json!({ "option": "false" }),
    );
    if ilvl_min > 1 {
        misc_filters.insert("ilvl".to_string(), serde_json::json!({ "min": ilvl_min }));
    }

    let mut equip_filters = serde_json::Map::new();
    if sockets > normal_max_sockets_val {
        equip_filters.insert(
            "rune_sockets".to_string(),
            serde_json::json!({ "min": sockets }),
        );
    } else if normal_max_sockets_val > 0 && !exceptional {
        equip_filters.insert(
            "rune_sockets".to_string(),
            serde_json::json!({ "max": normal_max_sockets_val }),
        );
    }
    if max_quality > 20 {
        equip_filters.insert("quality".to_string(), serde_json::json!({ "min": 21 }));
    }

    let mut filters = serde_json::Map::new();
    filters.insert(
        "type_filters".to_string(),
        serde_json::json!({
            "filters": {
                "rarity": { "option": "normal" }
            }
        }),
    );
    filters.insert(
        "misc_filters".to_string(),
        serde_json::json!({ "filters": misc_filters }),
    );
    if !equip_filters.is_empty() {
        filters.insert(
            "equipment_filters".to_string(),
            serde_json::json!({ "filters": equip_filters }),
        );
    }

    serde_json::json!({
        "query": {
            "status": { "option": "securable" },
            "type": clean_base,
            "filters": filters
        },
        "sort": { "price": "asc" }
    })
}

/// Build a verified durable 1-click PoE2 Trade2 search URL (`?q=<percent_encoded_json>`) for
/// buying a Normal crafting base (zero currency lock, full legality filters).
pub fn build_normal_base_trade2_url(
    league: &str,
    base_type: &str,
    ilvl_min: u32,
    sockets: u32,
    normal_max_sockets_val: u32,
    max_quality: u32,
    exceptional: bool,
) -> String {
    let query = build_normal_base_trade2_query(
        base_type,
        ilvl_min,
        sockets,
        normal_max_sockets_val,
        max_quality,
        exceptional,
    );
    build_trade2_search_url(league, &query)
}

/// Resolve the canonical `poe2db_1_0.json` slot key for a [`NormalBasePriceEntry`] using
/// `BaseItemsDb` first (ensuring exact canonical keys like `"One-Hand Mace"` even if an upstream
/// feed wrote `"One Hand Mace"`), falling back to `entry.slot_key`.
fn resolve_canonical_slot_key(entry: &NormalBasePriceEntry, base_db: &BaseItemsDb) -> String {
    let clean_base = strip_base_prefixes(&entry.base_type).trim();
    if let Some(spec) = base_db.lookup(clean_base) {
        return resolve_slot_key(
            &spec.item_class,
            &spec.name,
            spec.ar.round() as i32,
            spec.ev.round() as i32,
            spec.es.round() as i32,
        );
    }
    entry.slot_key.trim().to_string()
}

/// True when `slot_key` explicitly belongs to a non-craftable class (`waystone`, `trial-coin`,
/// `flask`, `charm`, `currency`, `gem`).
fn is_non_craftable_slot_label(slot_key: &str) -> bool {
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

/// Select the top `limit` outcomes ranked by EV contribution (`prob * value_div`) descending,
/// tie-broken by probability descending, value descending, and label ascending (Fix 13D).
pub fn select_top_outcomes_by_ev(
    outcomes: &[crate::craft_advisor::OutcomeDetail],
    limit: usize,
) -> Vec<BaseOutcomePreview> {
    let mut ordered: Vec<&crate::craft_advisor::OutcomeDetail> = outcomes.iter().collect();
    ordered.sort_by(|a, b| {
        let ev_a = a.prob.clamp(0.0, 1.0) * a.value_div.max(0.0);
        let ev_b = b.prob.clamp(0.0, 1.0) * b.value_div.max(0.0);
        ev_b.total_cmp(&ev_a)
            .then_with(|| b.prob.total_cmp(&a.prob))
            .then_with(|| b.value_div.total_cmp(&a.value_div))
            .then_with(|| a.label.cmp(&b.label))
    });
    ordered
        .into_iter()
        .take(limit)
        .map(|o| BaseOutcomePreview {
            prob_pct: round_1dp(o.prob.clamp(0.0, 1.0) * 100.0),
            label: o.label.clone(),
            value_div: round_4dp(o.value_div),
            is_hit: o.is_hit,
        })
        .collect()
}

/// Evaluate one [`NormalBasePriceEntry`] offline through our pure-rules Bellman/MDP Craft Advisor.
#[allow(clippy::too_many_arguments)]
pub fn evaluate_single_normal_base(
    entry: &NormalBasePriceEntry,
    league: &str,
    league_dir: &Path,
    pdb: &Poe2Db,
    base_db: &BaseItemsDb,
    prices: &SolverPrices,
    now_epoch_secs: u64,
) -> Option<BaseCraftEvaluation> {
    let clean_base = strip_base_prefixes(&entry.base_type).trim();
    if clean_base.is_empty() || entry.sample_count == 0 {
        return None;
    }

    let slot_key = resolve_canonical_slot_key(entry, base_db);
    if is_non_craftable_slot_label(&slot_key) || pdb.slot_db(&slot_key).is_none() {
        return None;
    }

    let eff_sockets = entry.effective_sockets();
    let norm_max = if entry.normal_max_sockets > 0 {
        entry.normal_max_sockets
    } else {
        u32::from(normal_max_sockets(&slot_key))
    };
    let max_quality = entry.max_quality.max(20);
    let eff_ilvl_u8 = entry.ilvl_min.clamp(1, 100) as u8;
    let synth_q = synthesized_quality_pct(eff_sockets, norm_max, max_quality);

    // Derive exact liquidity-calibrated base clearing floor via NormalBasePriceTable::lookup
    // so clearing price, fast price, and base freshness confidence match Stage A 100%.
    let single_table = NormalBasePriceTable {
        schema_version: crate::normal_bases::NORMAL_BASE_PRICES_SCHEMA_VERSION,
        league: league.to_string(),
        generated_at_utc: entry.fetched_at_utc.clone(),
        chaos_per_div: prices.effective_cpd(),
        slot_breakpoints: HashMap::new(),
        entries: vec![entry.clone()],
    };
    let base_lookup = single_table.lookup(
        clean_base,
        &slot_key,
        eff_ilvl_u8,
        eff_sockets.min(6) as u8,
        synth_q,
        now_epoch_secs,
    )?;

    let item_text = synthesize_normal_base_text(
        clean_base,
        &slot_key,
        entry.ilvl_min,
        eff_sockets,
        norm_max,
        max_quality,
        entry.exceptional,
        base_db,
    );

    let req = CraftAdvisorRequest {
        item_text: &item_text,
        league,
        league_dir,
        pdb,
        prices,
        allow_live_comps: false,
        no_cache: true,
        min_craft_net_div: 0.0,
        // Inspect the best move unconditionally while preserving real calibrated confidence
        // & confidence_gated truthfully below.
        min_confidence: 0,
        allow_auto_resolve_queue: false,
        poesessid: None,
        bin_override: None,
    };
    let report = advise_item_v3(&req).ok()?;
    let verdict = &report.verdict;

    let base_price_div = round_4dp(base_lookup.fair_div);
    let base_fast_div = round_4dp(base_lookup.fast_div);

    let is_stop_or_check = verdict.move_id == "stop"
        || verdict.badge.eq_ignore_ascii_case("STOP")
        || verdict.badge.eq_ignore_ascii_case("CHECK")
        || verdict.badge.eq_ignore_ascii_case("VENDOR");

    // In `advise_item_v3`, `verdict.ev_div` is ALREADY net of `verdict.cost_div`
    // (`gross_ev - craft_cost_div`), and `verdict.net_div == verdict.ev_div - root_unified`.
    // Never subtract `craft_cost_div` a second time!
    // Use FULL expected multi-step spend (`total_expected_cost_div.max(verdict.cost_div)`) for
    // `craft_cost_div` and `roi_pct` so multi-step MDP / Bellman chains never divide by step 1's
    // 1-chaos Transmute/Alchemy cost!
    let (craft_cost_div, total_expected_cost_div, expected_value_div, expected_net_div) =
        if is_stop_or_check {
            (0.0, 0.0, base_price_div, 0.0)
        } else {
            let total_spend = round_4dp(
                verdict
                    .total_expected_cost_div
                    .max(verdict.cost_div)
                    .max(0.0),
            );
            let ev = round_4dp(verdict.ev_div);
            let net = if (report.pricing.fair_div - base_price_div).abs() <= 1e-4 {
                round_4dp(verdict.net_div)
            } else {
                round_4dp(ev - base_price_div)
            };
            (total_spend, total_spend, ev, net)
        };

    let denom = (base_price_div + craft_cost_div).max(0.01);
    let roi_pct = round_1dp(100.0 * expected_net_div / denom);
    let hit_chance_pct = round_1dp(verdict.hit_prob.clamp(0.0, 1.0) * 100.0);

    let base_confidence = base_lookup.confidence;
    let outcome_confidence = if report.pricing.source == V3PriceSource::Unavailable {
        0
    } else if is_stop_or_check {
        base_confidence
    } else {
        let local_model = load_local_factor_model_cached_arc(league_dir, league);
        let model_overrides = load_model_overrides_cached_arc(league_dir);
        if let Ok(parsed_base) = poe2_craft_solver::parse_poe2_item(&item_text, pdb) {
            estimate_rare_outcome_confidence(
                &parsed_base,
                verdict,
                pdb,
                &local_model,
                &model_overrides,
                prices.effective_epd(),
            )
        } else {
            report.confidence_score
        }
    };
    let confidence = if report.pricing.source == V3PriceSource::Unavailable {
        0
    } else if is_stop_or_check {
        report.confidence_score.min(base_confidence)
    } else {
        report.confidence_score.min(base_confidence).min(outcome_confidence)
    };
    let confidence_gated = confidence < DEFAULT_MIN_CONFIDENCE;

    let best_action = if is_stop_or_check {
        if verdict.badge.eq_ignore_ascii_case("VENDOR") { "Vendor for Gold".to_string() } else { "Sell As-Is".to_string() }
    } else if !verdict.short_name.trim().is_empty() {
        verdict.short_name.clone()
    } else {
        verdict.action_label.clone()
    };

    let best_badge = if confidence_gated {
        "LOW_CONF".to_string()
    } else if verdict.badge.trim().is_empty() {
        "STOP".to_string()
    } else {
        verdict.badge.clone()
    };

    let top_outcomes = select_top_outcomes_by_ev(&verdict.outcomes, 4);

    let trade_url = build_normal_base_trade2_url(
        league, clean_base, entry.ilvl_min, eff_sockets, norm_max, max_quality, entry.exceptional,
    );

    let canonical_base_name = base_db
        .lookup(clean_base)
        .map_or_else(|| clean_base.to_string(), |s| s.name.clone());
    let key = base_entry_key(&canonical_base_name, entry.ilvl_min, eff_sockets, max_quality, entry.exceptional);

    Some(BaseCraftEvaluation {
        key,
        base_type: canonical_base_name,
        slot_key,
        ilvl_min: entry.ilvl_min,
        exceptional: entry.exceptional,
        normal_max_sockets: norm_max,
        sockets: eff_sockets,
        max_quality,
        total_listed: entry.total_listed,
        sample_count: entry.sample_count,
        base_price_div,
        base_fast_div,
        best_move_id: verdict.move_id.clone(),
        best_action,
        best_badge,
        craft_cost_div,
        total_expected_cost_div,
        expected_value_div,
        expected_net_div,
        roi_pct,
        hit_chance_pct,
        confidence,
        base_confidence,
        outcome_confidence,
        confidence_gated,
        steps: verdict.plan_steps.clone(),
        top_outcomes,
        item_text,
        trade_url,
        evaluated_at_utc: format_utc_from_epoch(now_epoch_secs),
    })
}

/// Batch-scan craftable Normal bases from `<league_dir>/normal_base_prices.json`, evaluate each
/// via [`evaluate_single_normal_base`], merge results into `<league_dir>/base_craft_scan.json`
/// (preserving previously scanned entries for other slots), save atomically, and return sorted
/// results.
pub fn scan_normal_bases(
    opts: &BaseScanOptions,
    league: &str,
    league_dir: &Path,
    pdb: &Poe2Db,
    base_db: &BaseItemsDb,
    prices: &SolverPrices,
) -> Result<BaseScanRunResult> {
    let t0 = Instant::now();
    let now_s = now_epoch_secs();
    let table = load_normal_base_prices_cached_arc(league_dir);
    let total_table_entries = table.entries.len();

    let slot_needle = opts
        .slot_filter
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_ascii_lowercase);

    // Filter eligible craftable entries and deduplicate:
    // - Non-exceptional normal-socket variants (`!exceptional && sockets <= normal_max_sockets`)
    //   are economically identical (`Artificer's Orb < 0.05c`), so collapse `0S`/`1S`/`2S` rows
    //   per `(normalized_base_type, ilvl_min, max_quality)` keeping the single cheapest liquid
    //   entry (`clearing_price_div` ascending, tie-breaking by highest `total_listed` / `sample_count`).
    // - Exceptional variants (`exceptional == true` or `sockets > normal_max_sockets`, e.g. 3S
    //   Greatsword, 2S Focus, Q21+) remain 100% separate!
    let mut dedup: HashMap<String, &NormalBasePriceEntry> = HashMap::new();
    for entry in &table.entries {
        if entry.sample_count == 0 || entry.total_listed < opts.min_listed {
            continue;
        }
        if entry.ilvl_min < opts.min_ilvl {
            continue;
        }
        if let Some(want_exc) = opts.exceptional_filter
            && entry.exceptional != want_exc
        {
            continue;
        }
        let resolved_slot = resolve_canonical_slot_key(entry, base_db);
        if is_non_craftable_slot_label(&resolved_slot) || pdb.slot_db(&resolved_slot).is_none() {
            continue;
        }
        if let Some(ref needle) = slot_needle {
            let hit = resolved_slot.to_ascii_lowercase().contains(needle)
                || entry.slot_key.to_ascii_lowercase().contains(needle)
                || entry.base_type.to_ascii_lowercase().contains(needle);
            if !hit {
                continue;
            }
        }
        let norm_max = if entry.normal_max_sockets > 0 {
            entry.normal_max_sockets
        } else {
            u32::from(normal_max_sockets(&resolved_slot))
        };
        let is_non_exc_normal_sock = !entry.exceptional && entry.effective_sockets() <= norm_max;
        let key = if is_non_exc_normal_sock {
            let norm_base = strip_base_prefixes(&entry.base_type)
                .trim()
                .to_ascii_lowercase();
            format!(
                "{norm_base}|i{}|q{}|nonexc",
                entry.ilvl_min,
                entry.max_quality.max(20)
            )
        } else {
            BaseScanKey::from_entry(entry).canonical_key()
        };
        let replace = dedup.get(&key).is_none_or(|prev| {
            if is_non_exc_normal_sock {
                let p_cur = entry.clearing_price_div().unwrap_or(f64::INFINITY);
                let p_prev = prev.clearing_price_div().unwrap_or(f64::INFINITY);
                if (p_cur - p_prev).abs() > 1e-6 {
                    p_cur < p_prev
                } else {
                    (entry.total_listed, entry.sample_count, entry.effective_sockets())
                        > (prev.total_listed, prev.sample_count, prev.effective_sockets())
                }
            } else {
                (entry.sample_count, entry.total_listed) > (prev.sample_count, prev.total_listed)
            }
        });
        if replace {
            dedup.insert(key, entry);
        }
    }

    let mut candidates: Vec<&NormalBasePriceEntry> = dedup.into_values().collect();
    let candidates_matched = candidates.len();

    // Prioritize endgame `ilvl_min >= 80` and highest liquidity (`total_listed`) first.
    candidates.sort_by(|a, b| {
        let a_hi = a.ilvl_min >= 80;
        let b_hi = b.ilvl_min >= 80;
        b_hi.cmp(&a_hi)
            .then_with(|| b.total_listed.cmp(&a.total_listed))
            .then_with(|| b.ilvl_min.cmp(&a.ilvl_min))
            .then_with(|| a.base_type.cmp(&b.base_type))
            .then_with(|| b.effective_sockets().cmp(&a.effective_sockets()))
            .then_with(|| b.max_quality.cmp(&a.max_quality))
    });

    if opts.limit > 0 && candidates.len() > opts.limit {
        candidates.truncate(opts.limit);
    }

    let mut evaluated: Vec<BaseCraftEvaluation> = Vec::with_capacity(candidates.len());
    for entry in candidates {
        if let Some(ev) =
            evaluate_single_normal_base(entry, league, league_dir, pdb, base_db, prices, now_s)
        {
            evaluated.push(ev);
        }
    }
    evaluated.sort_by(cmp_eval_net_desc);

    // Merge into existing `<league_dir>/base_craft_scan.json`, preserving previously scanned
    // entries for other slots/buckets while pruning superseded non-exceptional sibling socket rows.
    let non_exc_bucket = |ev: &BaseCraftEvaluation| -> Option<String> {
        (!ev.exceptional && ev.sockets <= ev.normal_max_sockets).then(|| {
            let norm_base = strip_base_prefixes(&ev.base_type)
                .trim()
                .to_ascii_lowercase();
            format!("{norm_base}|i{}|q{}", ev.ilvl_min, ev.max_quality.max(20))
        })
    };
    let fresh_non_exc_buckets: std::collections::HashSet<String> = evaluated
        .iter()
        .filter_map(non_exc_bucket)
        .collect();
    let scan_path = base_craft_scan_path(league_dir);
    let existing = BaseCraftScanCache::load_optional(&scan_path);
    let mut merged: HashMap<String, BaseCraftEvaluation> =
        HashMap::with_capacity(existing.entries.len() + evaluated.len());
    for old in existing.entries {
        if let Some(b) = non_exc_bucket(&old)
            && fresh_non_exc_buckets.contains(&b)
        {
            continue;
        }
        merged.insert(old.key.clone(), old);
    }
    for fresh in &evaluated {
        merged.insert(fresh.key.clone(), fresh.clone());
    }
    let mut merged_entries: Vec<BaseCraftEvaluation> = merged.into_values().collect();
    merged_entries.sort_by(cmp_eval_net_desc);

    let cache = BaseCraftScanCache {
        schema_version: BASE_CRAFT_SCAN_SCHEMA_VERSION,
        league: league.to_string(),
        generated_at_utc: format_utc_from_epoch(now_s),
        chaos_per_div: prices.effective_cpd(),
        ex_per_div: prices.effective_epd(),
        entries: merged_entries,
    };
    if !league_dir.as_os_str().is_empty() {
        cache.save_atomic(&scan_path)?;
    }

    Ok(BaseScanRunResult {
        evaluated,
        cache,
        total_table_entries,
        candidates_matched,
        elapsed_ms: t0.elapsed().as_millis() as u64,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::local_model::{
        DEFAULT_BASE_TYPE_KEY, DecayedStat, LOCAL_MODEL_SCHEMA_VERSION, LocalFactorModel,
        SlotFactorModel, save_local_factor_model_atomic,
    };
    use crate::paths::normal_base_prices_path;
    use poe2_craft_solver::base_items::base_items_db;
    use poe2_craft_solver::parse_poe2_item;
    use std::sync::atomic::{AtomicU64, Ordering};

    static TEST_SEQ: AtomicU64 = AtomicU64::new(0);

    struct TestDir(PathBuf);

    impl TestDir {
        fn new(label: &str) -> Self {
            let seq = TEST_SEQ.fetch_add(1, Ordering::Relaxed);
            let p = std::env::temp_dir().join(format!(
                "poe2-base-scanner-{label}-{}-{seq}",
                std::process::id()
            ));
            let _ = std::fs::remove_dir_all(&p);
            std::fs::create_dir_all(&p).expect("create temp test dir");
            Self(p)
        }
    }

    impl Drop for TestDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn test_poe2db() -> Poe2Db {
        let raw = r#"{
          "Helmet (INT)": {
            "prefix": [
              {"family":"LocalEnergyShield","tags":["defences"],"tiers":[
                {"ilvl":75,"weight":600,"str":"+(60—75) to maximum Energy Shield","name":"Blazing"},
                {"ilvl":50,"weight":1000,"str":"+(35—49) to maximum Energy Shield","name":"Shimmering"}
              ]},
              {"family":"LocalIncreasedEnergyShieldPercent","tags":["defences"],"tiers":[
                {"ilvl":75,"weight":600,"str":"(80—100)% increased Energy Shield","name":"Unfaltering"}
              ]},
              {"family":"IncreasedLife","tags":["life"],"tiers":[
                {"ilvl":65,"weight":1000,"str":"+(70—89) to maximum Life","name":"Athlete's"}
              ]}
            ],
            "suffix": [
              {"family":"IncreaseSocketedGemLevel","tags":["minion","gem"],"tiers":[
                {"ilvl":41,"weight":250,"str":"+2 to Level of all Minion Skills","name":"of the Necromancer"}
              ]},
              {"family":"ChaosResistance","tags":["chaos","resistance"],"tiers":[
                {"ilvl":75,"weight":400,"str":"+(23—25)% to Chaos Resistance","name":"of Expulsion"}
              ]},
              {"family":"Intelligence","tags":["attribute"],"tiers":[
                {"ilvl":66,"weight":1000,"str":"+(28—33) to Intelligence","name":"of the Genius"}
              ]}
            ]
          },
          "Ring": {
            "prefix": [
              {"family":"IncreasedLife","tags":["life"],"tiers":[
                {"ilvl":75,"weight":600,"str":"+(80—89) to maximum Life","name":"Athlete's"}
              ]},
              {"family":"EnergyShield","tags":["defences"],"tiers":[
                {"ilvl":72,"weight":500,"str":"+(40—49) to maximum Energy Shield","name":"Blazing"}
              ]},
              {"family":"IncreasedMana","tags":["mana"],"tiers":[
                {"ilvl":50,"weight":1500,"str":"+(50—65) to maximum Mana","name":"Sapphire"}
              ]}
            ],
            "suffix": [
              {"family":"ChaosResistance","tags":["chaos","resistance"],"tiers":[
                {"ilvl":75,"weight":350,"str":"+(23—25)% to Chaos Resistance","name":"of Expulsion"}
              ]},
              {"family":"ColdResistance","tags":["cold","resistance"],"tiers":[
                {"ilvl":72,"weight":1000,"str":"+(41—45)% to Cold Resistance","name":"of the Polar"}
              ]},
              {"family":"ItemFoundRarityIncrease","tags":["drop"],"tiers":[
                {"ilvl":40,"weight":600,"str":"(15—18)% increased Rarity of Items found","name":"of Archaeology"}
              ]}
            ]
          },
          "Bow": {
            "prefix": [
              {"family":"LocalPhysicalDamagePercent","tags":["physical","attack"],"tiers":[
                {"ilvl":82,"weight":250,"str":"(155—169)% increased Physical Damage","name":"Merciless"}
              ]},
              {"family":"LocalAddedPhysicalDamage","tags":["physical","attack"],"tiers":[
                {"ilvl":77,"weight":400,"str":"Adds (25—35) to (52—65) Physical Damage","name":"Flaring"}
              ]}
            ],
            "suffix": [
              {"family":"LocalAttackSpeed","tags":["attack","speed"],"tiers":[
                {"ilvl":77,"weight":600,"str":"(23—25)% increased Attack Speed","name":"of Celebration"}
              ]},
              {"family":"LocalCriticalStrikeChance","tags":["critical","attack"],"tiers":[
                {"ilvl":73,"weight":600,"str":"+(4.5—5.0)% to Critical Hit Chance","name":"of Incision"}
              ]}
            ]
          }
        }"#;
        Poe2Db::load_from_str(raw).expect("load inline test poe2db")
    }

    fn percent_decode(s: &str) -> String {
        let bytes = s.as_bytes();
        let mut out = Vec::with_capacity(bytes.len());
        let mut i = 0;
        while i < bytes.len() {
            if bytes[i] == b'%'
                && i + 2 < bytes.len()
                && let Ok(hex) = std::str::from_utf8(&bytes[i + 1..i + 3])
                && let Ok(v) = u8::from_str_radix(hex, 16)
            {
                out.push(v);
                i += 3;
                continue;
            }
            out.push(bytes[i]);
            i += 1;
        }
        String::from_utf8(out).expect("valid utf8 decoded query")
    }

    fn decode_trade2_url_query(url: &str) -> serde_json::Value {
        let (_, q_part) = url.split_once("?q=").expect("trade2 url must have ?q=");
        let decoded = percent_decode(q_part);
        serde_json::from_str(&decoded).expect("decoded ?q= must be valid JSON")
    }

    #[test]
    fn synthesize_normal_base_text_roundtrips_socket_exc_normal_and_quality_exc() {
        let pdb = test_poe2db();
        let base_db = base_items_db();

        // 1. Socket-exceptional: Sorcerous Tiara 2S i82
        let tiara_txt = synthesize_normal_base_text(
            "Sorcerous Tiara",
            "Helmet (INT)",
            82,
            2,
            1,
            20,
            true,
            base_db,
        );
        assert!(!tiara_txt.contains("Quality:"), "socket-exc must not emit Quality:\n{tiara_txt}");
        assert!(tiara_txt.contains("Energy Shield: 97"), "tiara_txt={tiara_txt}");
        assert!(tiara_txt.contains("Sockets: S S"), "tiara_txt={tiara_txt}");
        let parsed_tiara = parse_poe2_item(&tiara_txt, &pdb).expect("parse synthesized tiara");
        assert_eq!(parsed_tiara.rarity, "Normal");
        assert_eq!(parsed_tiara.base_type, "Sorcerous Tiara");
        assert_eq!(parsed_tiara.slot_key, "Helmet (INT)");
        assert_eq!(parsed_tiara.ilvl, 82);
        assert_eq!(parsed_tiara.sockets, 2);
        assert_eq!(parsed_tiara.quality, 0);
        assert_eq!(parsed_tiara.energy_shield, 97);

        // 2. Standard Normal: Gold Ring i82
        let ring_txt = synthesize_normal_base_text(
            "Gold Ring",
            "Ring",
            82,
            0,
            0,
            20,
            false,
            base_db,
        );
        assert!(!ring_txt.contains("Exceptional"), "ring_txt={ring_txt}");
        assert!(!ring_txt.contains("Sockets:"), "ring_txt={ring_txt}");
        assert!(!ring_txt.contains("Quality:"), "ring_txt={ring_txt}");
        let parsed_ring = parse_poe2_item(&ring_txt, &pdb).expect("parse synthesized ring");
        assert_eq!(parsed_ring.rarity, "Normal");
        assert_eq!(parsed_ring.base_type, "Gold Ring");
        assert_eq!(parsed_ring.slot_key, "Ring");
        assert_eq!(parsed_ring.ilvl, 82);
        assert_eq!(parsed_ring.sockets, 0);
        assert_eq!(parsed_ring.quality, 0);

        // 3. Quality-exceptional: Greatbow Q21+ (poe2way max_quality=40) 2S i80
        let bow_txt = synthesize_normal_base_text(
            "Greatbow",
            "Bow",
            80,
            2,
            2,
            40,
            true,
            base_db,
        );
        assert!(bow_txt.contains("Quality: +21% (augmented)"), "bow_txt={bow_txt}");
        assert!(bow_txt.contains("Physical Damage:"), "bow_txt={bow_txt}");
        assert!(bow_txt.contains("Attacks per Second:"), "bow_txt={bow_txt}");
        assert!(bow_txt.contains("Sockets: S S"), "bow_txt={bow_txt}");
        let parsed_bow = parse_poe2_item(&bow_txt, &pdb).expect("parse synthesized greatbow");
        assert_eq!(parsed_bow.rarity, "Normal");
        assert_eq!(parsed_bow.base_type, "Greatbow");
        assert_eq!(parsed_bow.slot_key, "Bow");
        assert_eq!(parsed_bow.ilvl, 80);
        assert_eq!(parsed_bow.sockets, 2);
        assert_eq!(parsed_bow.quality, 21);
        assert!(parsed_bow.phys_dps > 60.0, "expected phys_dps > 60, got {}", parsed_bow.phys_dps);
    }

    #[test]
    fn build_normal_base_trade2_url_enforces_all_legality_gates_without_currency_lock() {
        // 1. Socket-exceptional 2S i82 Sorcerous Tiara
        let url_sock = build_normal_base_trade2_url(
            "Conquerors of Wraeclast",
            "Exceptional Sorcerous Tiara",
            82,
            2,
            1,
            20,
            true,
        );
        assert!(url_sock.starts_with(
            "https://www.pathofexile.com/trade2/search/poe2/Conquerors%20of%20Wraeclast?q="
        ));
        let q_sock = decode_trade2_url_query(&url_sock);
        assert_eq!(q_sock["query"]["status"]["option"], "securable");
        assert_eq!(q_sock["query"]["type"], "Sorcerous Tiara");
        assert_eq!(
            q_sock["query"]["filters"]["type_filters"]["filters"]["rarity"]["option"],
            "normal"
        );
        assert_eq!(
            q_sock["query"]["filters"]["misc_filters"]["filters"]["corrupted"]["option"],
            "false"
        );
        assert_eq!(
            q_sock["query"]["filters"]["misc_filters"]["filters"]["ilvl"]["min"],
            82
        );
        assert_eq!(
            q_sock["query"]["filters"]["equipment_filters"]["filters"]["rune_sockets"]["min"],
            2
        );
        assert!(
            q_sock["query"]["filters"]["equipment_filters"]["filters"]
                .get("quality")
                .is_none()
        );
        assert_eq!(q_sock["sort"]["price"], "asc");
        assert!(
            q_sock["query"]["filters"].get("trade_filters").is_none(),
            "must NOT lock currency"
        );

        // 2. Standard Normal Sorcerous Tiara i82 (max 1 socket)
        let url_norm = build_normal_base_trade2_url(
            "Conquerors of Wraeclast",
            "Sorcerous Tiara",
            82,
            0,
            1,
            20,
            false,
        );
        let q_norm = decode_trade2_url_query(&url_norm);
        assert_eq!(
            q_norm["query"]["filters"]["equipment_filters"]["filters"]["rune_sockets"]["max"],
            1
        );
        assert!(
            q_norm["query"]["filters"]["equipment_filters"]["filters"]
                .get("quality")
                .is_none()
        );

        // 3. Quality-exceptional Greatbow Q21+ i80
        let url_qual = build_normal_base_trade2_url(
            "Conquerors of Wraeclast",
            "Greatbow",
            80,
            2,
            2,
            40,
            true,
        );
        let q_qual = decode_trade2_url_query(&url_qual);
        assert_eq!(
            q_qual["query"]["filters"]["equipment_filters"]["filters"]["quality"]["min"],
            21
        );
        assert!(
            q_qual["query"]["filters"]["equipment_filters"]["filters"]
                .get("rune_sockets")
                .is_none()
        );
        assert_eq!(q_qual["sort"]["price"], "asc");
    }

    #[test]
    fn cache_roundtrip_and_evaluate_single_and_batch_scan_merge() {
        let dir = TestDir::new("eval-and-cache");
        let league = "Conquerors of Wraeclast";
        let league_dir = dir.0.join("leagues").join("conquerors_of_wraeclast");
        std::fs::create_dir_all(&league_dir).unwrap();

        let now_s = now_epoch_secs();
        let now_rfc3339 = format_utc_from_epoch(now_s);

        // Seed a minimal valid LocalFactorModel so offline craft outcomes evaluate cleanly.
        let mut model = LocalFactorModel::default();
        model.schema_version = LOCAL_MODEL_SCHEMA_VERSION;
        model.league = league.to_string();
        model.updated_at_utc = now_rfc3339.clone();
        let mut helm_slot = SlotFactorModel::default();
        helm_slot.eval_count = 20;
        helm_slot.rolling_abs_log_err = 0.20;
        helm_slot.base_ex_by_type.insert(
            DEFAULT_BASE_TYPE_KEY.to_string(),
            DecayedStat {
                value: 120.0,
                weight: 40.0,
                samples: 40,
                last_seen_epoch_s: now_s,
            },
        );
        helm_slot.base_ex_by_type.insert(
            "Sorcerous Tiara".to_string(),
            DecayedStat {
                value: 160.0,
                weight: 25.0,
                samples: 25,
                last_seen_epoch_s: now_s,
            },
        );
        let mk_mod_curve = |roll: f64, log_mult: f64| crate::local_model::ModFactorCurve {
            knots: vec![crate::local_model::ModRollKnot {
                roll,
                log_mult,
                weight: 20.0,
                samples: 20,
                last_seen_epoch_s: now_s,
            }],
            total_samples: 20,
            last_seen_epoch_s: now_s,
        };
        helm_slot
            .mods
            .insert("+# to maximum Energy Shield".to_string(), mk_mod_curve(68.0, 0.3));
        helm_slot
            .mods
            .insert("#% increased Energy Shield".to_string(), mk_mod_curve(90.0, 0.3));
        helm_slot
            .mods
            .insert("+# to maximum Life".to_string(), mk_mod_curve(80.0, 0.1));
        helm_slot
            .mods
            .insert("+# to Level of all Minion Skills".to_string(), mk_mod_curve(2.0, 0.5));
        helm_slot
            .mods
            .insert("+#% to Chaos Resistance".to_string(), mk_mod_curve(24.0, 0.2));
        helm_slot
            .mods
            .insert("+# to Intelligence".to_string(), mk_mod_curve(30.0, 0.1));
        helm_slot
            .mods
            .insert("Energy Shield: #".to_string(), mk_mod_curve(200.0, 0.1));
        helm_slot
            .mods
            .insert("Item Rarity: Magic".to_string(), mk_mod_curve(1.0, -0.2));
        model.slots.insert("Helmet (INT)".to_string(), helm_slot);
        let mut ring_slot = SlotFactorModel::default();
        ring_slot.base_ex_by_type.insert(
            DEFAULT_BASE_TYPE_KEY.to_string(),
            DecayedStat {
                value: 100.0,
                weight: 30.0,
                samples: 30,
                last_seen_epoch_s: now_s,
            },
        );
        model.slots.insert("Ring".to_string(), ring_slot);
        save_local_factor_model_atomic(&league_dir, &model).unwrap();

        let tiara_entry = NormalBasePriceEntry {
            base_type: "Sorcerous Tiara".to_string(),
            slot_key: "Helmet (INT)".to_string(),
            ilvl_min: 82,
            exceptional: true,
            normal_max_sockets: 1,
            sockets: 2,
            sockets_min: Some(2),
            max_quality: 20,
            total_listed: 253,
            sample_count: 10,
            p10_div: Some(0.27),
            p25_div: Some(0.30),
            median_div: Some(0.38),
            source: "poe2way".to_string(),
            fetched_at_utc: now_rfc3339.clone(),
            ..Default::default()
        };
        let ring_entry = NormalBasePriceEntry {
            base_type: "Gold Ring".to_string(),
            slot_key: "Ring".to_string(),
            ilvl_min: 82,
            exceptional: false,
            normal_max_sockets: 0,
            sockets: 0,
            sockets_min: None,
            max_quality: 20,
            total_listed: 500,
            sample_count: 10,
            p10_div: Some(0.03),
            p25_div: Some(0.04),
            median_div: Some(0.05),
            source: "poe2way".to_string(),
            fetched_at_utc: now_rfc3339.clone(),
            ..Default::default()
        };
        let waystone_entry = NormalBasePriceEntry {
            base_type: "Waystone (Tier 15)".to_string(),
            slot_key: "waystone".to_string(),
            ilvl_min: 82,
            exceptional: false,
            normal_max_sockets: 0,
            sockets: 0,
            max_quality: 20,
            total_listed: 999,
            sample_count: 10,
            p25_div: Some(0.02),
            source: "poe2way".to_string(),
            fetched_at_utc: now_rfc3339.clone(),
            ..Default::default()
        };

        let table = NormalBasePriceTable {
            schema_version: 1,
            league: league.to_string(),
            generated_at_utc: now_rfc3339,
            chaos_per_div: 20.0,
            slot_breakpoints: HashMap::new(),
            entries: vec![tiara_entry.clone(), ring_entry, waystone_entry],
        };
        std::fs::write(
            normal_base_prices_path(&league_dir),
            serde_json::to_string_pretty(&table).unwrap(),
        )
        .unwrap();

        let pdb = test_poe2db();
        let base_db = base_items_db();
        let mut prices = SolverPrices::empty(20.0, 250.0);
        prices.insert("Perfect Orb of Transmutation", 1.0);
        prices.insert("Greater Orb of Transmutation", 0.1);
        prices.insert("Orb of Transmutation", 0.02);
        prices.insert("Perfect Orb of Augmentation", 1.0);
        prices.insert("Greater Orb of Augmentation", 0.1);
        prices.insert("Orb of Alchemy", 0.2);
        prices.insert("Greater Regal Orb", 0.4);
        prices.insert("Perfect Regal Orb", 1.6);
        prices.insert("Orb of Annulment", 3.0);

        // 1. Direct single evaluation
        let ev = evaluate_single_normal_base(
            &tiara_entry,
            league,
            &league_dir,
            &pdb,
            base_db,
            &prices,
            now_s,
        )
        .expect("single normal base evaluation");
        assert_eq!(ev.base_type, "Sorcerous Tiara");
        assert_eq!(ev.slot_key, "Helmet (INT)");
        assert!((ev.base_price_div - 0.30).abs() < 1e-4);
        assert!(ev.expected_value_div.is_finite());
        assert!(ev.expected_net_div.is_finite());
        assert!(ev.roi_pct.is_finite());
        assert!(!ev.best_action.is_empty());
        assert!(!ev.best_badge.is_empty());
        assert!(ev.trade_url.contains("https://www.pathofexile.com/trade2/search/poe2/"));
        assert!(ev.item_text.contains("Sorcerous Tiara"));
        assert!(ev.confidence >= 80, "expected >= 80 conf, got {}", ev.confidence);
        assert!(!ev.confidence_gated);

        // 2. Batch scan filtered to Ring, then second pass filtered to Helmet -> merges cleanly
        let ring_run = scan_normal_bases(
            &BaseScanOptions {
                slot_filter: Some("ring".to_string()),
                min_listed: 15,
                min_ilvl: 75,
                exceptional_filter: None,
                limit: 10,
            },
            league,
            &league_dir,
            &pdb,
            base_db,
            &prices,
        )
        .expect("ring scan");
        assert_eq!(ring_run.evaluated.len(), 1);
        assert_eq!(ring_run.evaluated[0].base_type, "Gold Ring");

        let helm_run = scan_normal_bases(
            &BaseScanOptions {
                slot_filter: Some("helmet".to_string()),
                min_listed: 15,
                min_ilvl: 75,
                exceptional_filter: Some(true),
                limit: 10,
            },
            league,
            &league_dir,
            &pdb,
            base_db,
            &prices,
        )
        .expect("helmet scan");
        assert_eq!(helm_run.evaluated.len(), 1);
        assert_eq!(helm_run.evaluated[0].base_type, "Sorcerous Tiara");
        // Cache preserves BOTH Gold Ring and Sorcerous Tiara, and excluded Waystone
        assert_eq!(helm_run.cache.entries.len(), 2);

        // 3. Atomic save/load roundtrip + cached arc loader + O(1) by_key_map
        let scan_path = base_craft_scan_path(&league_dir);
        let reloaded = BaseCraftScanCache::load_optional(&scan_path);
        assert_eq!(reloaded.schema_version, BASE_CRAFT_SCAN_SCHEMA_VERSION);
        assert_eq!(reloaded.entries.len(), 2);
        let map = reloaded.by_key_map();
        assert!(map.contains_key(&ev.key));
        let arc_cached = load_base_craft_scan_cached_arc(&league_dir);
        assert_eq!(arc_cached.entries.len(), 2);
    }

    #[test]
    fn base_scanner_caps_craft_confidence_by_rare_outcome_confidence_preventing_laundering() {
        let dir = TestDir::new("conf-laundering");
        let league = "Conquerors of Wraeclast";
        let league_dir = dir.0.join("leagues").join("conquerors_of_wraeclast");
        std::fs::create_dir_all(&league_dir).unwrap();

        let now_s = now_epoch_secs();
        let now_rfc3339 = format_utc_from_epoch(now_s);

        let raw_db = r#"{
          "Gloves (DEX)": {
            "prefix": [
              {"family":"IncreasedLife","tags":["life"],"tiers":[
                {"ilvl":75,"weight":1000,"str":"+(70—89) to maximum Life","name":"Athlete's"}
              ]},
              {"family":"LocalEvasionRating","tags":["defences"],"tiers":[
                {"ilvl":70,"weight":1000,"str":"+(60—75) to Evasion Rating","name":"Fleet"}
              ]}
            ],
            "suffix": [
              {"family":"Dexterity","tags":["attribute"],"tiers":[
                {"ilvl":66,"weight":1000,"str":"+(28—33) to Dexterity","name":"of the Wind"}
              ]},
              {"family":"ColdResistance","tags":["cold","resistance"],"tiers":[
                {"ilvl":72,"weight":1000,"str":"+(41—45)% to Cold Resistance","name":"of the Polar"}
              ]}
            ]
          }
        }"#;
        let pdb = Poe2Db::load_from_str(raw_db).expect("load gloves dex db");
        let base_db = base_items_db();

        // Sparse Gloves (DEX) model (n = 2 comps, inflated 20d Rare prior, no GBDT, no mod curves).
        let mut model = LocalFactorModel::default();
        model.schema_version = LOCAL_MODEL_SCHEMA_VERSION;
        model.league = league.to_string();
        model.updated_at_utc = now_rfc3339.clone();
        let mut sparse_gloves = SlotFactorModel::default();
        sparse_gloves.base_ex_by_type.insert(
            DEFAULT_BASE_TYPE_KEY.to_string(),
            DecayedStat {
                value: 4000.0, // 20d @ 200 ex/div
                weight: 2.0,
                samples: 2,
                last_seen_epoch_s: now_s,
            },
        );
        model.slots.insert("Gloves (DEX)".to_string(), sparse_gloves);
        save_local_factor_model_atomic(&league_dir, &model).unwrap();

        // High-confidence white base listing (n=10, 120 listed -> base_confidence ~ 90%).
        let bracers = NormalBasePriceEntry {
            base_type: "Polished Bracers".to_string(),
            slot_key: "Gloves (DEX)".to_string(),
            ilvl_min: 82,
            exceptional: true,
            normal_max_sockets: 1,
            sockets: 2,
            sockets_min: Some(2),
            max_quality: 20,
            total_listed: 120,
            sample_count: 10,
            p10_div: Some(0.04),
            p25_div: Some(0.05),
            median_div: Some(0.06),
            source: "poe2way".to_string(),
            fetched_at_utc: now_rfc3339.clone(),
            ..Default::default()
        };
        let table = NormalBasePriceTable {
            schema_version: 1,
            league: league.to_string(),
            generated_at_utc: now_rfc3339,
            chaos_per_div: 20.0,
            slot_breakpoints: HashMap::new(),
            entries: vec![bracers.clone()],
        };
        std::fs::write(
            normal_base_prices_path(&league_dir),
            serde_json::to_string_pretty(&table).unwrap(),
        )
        .unwrap();

        let mut prices = SolverPrices::empty(20.0, 200.0);
        prices.insert("Orb of Alchemy", 0.2);
        prices.insert("Orb of Transmutation", 0.02);
        prices.insert("Greater Orb of Transmutation", 0.1);
        prices.insert("Orb of Augmentation", 0.02);
        prices.insert("Regal Orb", 0.2);

        let ev = evaluate_single_normal_base(
            &bracers,
            league,
            &league_dir,
            &pdb,
            base_db,
            &prices,
            now_s,
        )
        .expect("evaluate polished bracers");

        assert!(
            ev.base_confidence >= 80,
            "white base listing depth should have high base_confidence, got {}",
            ev.base_confidence
        );
        assert!(
            ev.outcome_confidence < DEFAULT_MIN_CONFIDENCE,
            "sparse Gloves (DEX) (n=2) Rare outcome confidence must be < 50%, got {} (ev={ev:?})",
            ev.outcome_confidence
        );
        assert_eq!(
            ev.confidence,
            ev.base_confidence.min(ev.outcome_confidence),
            "overall confidence must be capped by Rare outcome confidence"
        );
        assert!(ev.confidence_gated, "sparse slot craft must be confidence_gated");
        assert_eq!(ev.best_badge, "LOW_CONF");

        // Profitable-only filter MUST exclude confidence-gated rows!
        let prof = filter_and_sort_base_evaluations(
            std::slice::from_ref(&ev),
            &BaseListFilter {
                profitable_only: true,
                ..Default::default()
            },
        );
        assert!(
            prof.is_empty(),
            "profitable_only filter must exclude confidence-gated crafts"
        );

        // Direct craft_advisor call with DEFAULT_MIN_CONFIDENCE must ALSO gate the speculative craft!
        let report = advise_item_v3(&CraftAdvisorRequest {
            item_text: &ev.item_text,
            league,
            league_dir: &league_dir,
            pdb: &pdb,
            prices: &prices,
            allow_live_comps: false,
            no_cache: true,
            min_craft_net_div: 0.0,
            min_confidence: DEFAULT_MIN_CONFIDENCE,
            allow_auto_resolve_queue: false,
            poesessid: None,
            bin_override: None,
        })
        .expect("advise polished bracers");
        assert!(
            report.confidence_gated,
            "craft_advisor must gate Normal->Rare craft on sparse slot (conf={})",
            report.confidence_score
        );
        assert!(report.confidence_score < DEFAULT_MIN_CONFIDENCE);
        assert_eq!(report.verdict.badge, "LOW_CONF");
    }

    #[test]
    fn base_scanner_roi_includes_full_multi_step_expected_craft_spend() {
        let dir = TestDir::new("multistep-roi");
        let league = "Conquerors of Wraeclast";
        let league_dir = dir.0.join("leagues").join("conquerors_of_wraeclast");
        std::fs::create_dir_all(&league_dir).unwrap();

        let now_s = now_epoch_secs();
        let now_rfc3339 = format_utc_from_epoch(now_s);

        let raw_db = r#"{
          "Focus": {
            "prefix": [
              {"family":"DefencesPercent","tags":["defences","energy_shield"],"tiers":[
                {"ilvl":65,"weight":400,"str":"(92—100)% increased Energy Shield","name":"Unassailable"},
                {"ilvl":2,"weight":1600,"str":"(15—26)% increased Energy Shield","name":"Protective"}
              ]},
              {"family":"BaseLocalDefences","tags":["defences","energy_shield"],"tiers":[
                {"ilvl":70,"weight":400,"str":"+(81—90) to maximum Energy Shield","name":"Incandescent"},
                {"ilvl":2,"weight":1600,"str":"+(10—15) to maximum Energy Shield","name":"Glimmering"}
              ]},
              {"family":"IncreasedMana","tags":["mana"],"tiers":[
                {"ilvl":50,"weight":1600,"str":"+(50—65) to maximum Mana","name":"Sapphire"}
              ]}
            ],
            "suffix": [
              {"family":"Intelligence","tags":["attribute"],"tiers":[
                {"ilvl":66,"weight":1000,"str":"+(28—33) to Intelligence","name":"of the Genius"}
              ]},
              {"family":"ColdResistance","tags":["cold","resistance"],"tiers":[
                {"ilvl":72,"weight":1000,"str":"+(41—45)% to Cold Resistance","name":"of the Polar"}
              ]}
            ]
          }
        }"#;
        let pdb = Poe2Db::load_from_str(raw_db).expect("load focus db");
        let base_db = base_items_db();

        // Well-trained Focus slot with a profitable 2-target T1 ES% + T1 Flat ES MDP archetype
        // where step 1 is a tiny 0.001d Transmute, while expected total remaining spend across
        // retries/regals/exalts is multiple Divines!
        let mut model = LocalFactorModel::default();
        model.schema_version = LOCAL_MODEL_SCHEMA_VERSION;
        model.league = league.to_string();
        model.updated_at_utc = now_rfc3339.clone();
        let mut focus_slot = SlotFactorModel::default();
        focus_slot.eval_count = 30;
        focus_slot.rolling_abs_log_err = 0.18;
        focus_slot.base_ex_by_type.insert(
            DEFAULT_BASE_TYPE_KEY.to_string(),
            DecayedStat {
                value: 20.0, // 0.10d generic rare
                weight: 50.0,
                samples: 50,
                last_seen_epoch_s: now_s,
            },
        );
        let mk_curve = |roll: f64, mult: f64| crate::local_model::ModFactorCurve {
            knots: vec![crate::local_model::ModRollKnot {
                roll,
                log_mult: mult.ln(),
                weight: 25.0,
                samples: 25,
                last_seen_epoch_s: now_s,
            }],
            total_samples: 25,
            last_seen_epoch_s: now_s,
        };
        focus_slot
            .mods
            .insert("#% increased Energy Shield".to_string(), mk_curve(96.0, 15.0));
        focus_slot
            .mods
            .insert("+# to maximum Energy Shield".to_string(), mk_curve(85.0, 15.0));
        focus_slot
            .mods
            .insert("Energy Shield: #".to_string(), mk_curve(350.0, 1.0));
        focus_slot.archetypes.push(crate::local_model::LearnedCraftArchetype {
            target_families: vec![
                ("prefix".to_string(), "DefencesPercent".to_string(), 1),
                ("prefix".to_string(), "BaseLocalDefences".to_string(), 1),
            ],
            min_sockets: 0,
            market_price_div: 25.0,
            base_cost_div: 0.05,
            support: 25,
        });
        model.slots.insert("Focus".to_string(), focus_slot);
        save_local_factor_model_atomic(&league_dir, &model).unwrap();

        let focus_entry = NormalBasePriceEntry {
            base_type: "Sacred Focus".to_string(),
            slot_key: "Focus".to_string(),
            ilvl_min: 82,
            exceptional: false,
            normal_max_sockets: 1,
            sockets: 1,
            max_quality: 20,
            total_listed: 200,
            sample_count: 10,
            p10_div: Some(0.04),
            p25_div: Some(0.05),
            median_div: Some(0.06),
            source: "poe2way".to_string(),
            fetched_at_utc: now_rfc3339.clone(),
            ..Default::default()
        };
        let table = NormalBasePriceTable {
            schema_version: 1,
            league: league.to_string(),
            generated_at_utc: now_rfc3339,
            chaos_per_div: 20.0,
            slot_breakpoints: HashMap::new(),
            entries: vec![focus_entry.clone()],
        };
        std::fs::write(
            normal_base_prices_path(&league_dir),
            serde_json::to_string_pretty(&table).unwrap(),
        )
        .unwrap();

        let mut prices = SolverPrices::empty(20.0, 200.0);
        prices.insert("Orb of Transmutation", 0.02); // 0.001d
        prices.insert("Greater Orb of Transmutation", 0.1);
        prices.insert("Perfect Orb of Transmutation", 2.0);
        prices.insert("Orb of Augmentation", 0.02);
        prices.insert("Greater Orb of Augmentation", 0.1);
        prices.insert("Perfect Orb of Augmentation", 2.0);
        prices.insert("Regal Orb", 0.2);
        prices.insert("Greater Regal Orb", 1.0);
        prices.insert("Perfect Regal Orb", 4.0);
        prices.insert("Exalted Orb", 0.2);
        prices.insert("Greater Exalted Orb", 1.0);
        prices.insert("Orb of Annulment", 5.0);
        prices.insert("Chaos Orb", 1.0);
        prices.insert("Orb of Alchemy", 0.2);

        let ev = evaluate_single_normal_base(
            &focus_entry,
            league,
            &league_dir,
            &pdb,
            base_db,
            &prices,
            now_s,
        )
        .expect("evaluate sacred focus");

        let rep = advise_item_v3(&CraftAdvisorRequest {
            item_text: &ev.item_text,
            league,
            league_dir: &league_dir,
            pdb: &pdb,
            prices: &prices,
            allow_live_comps: false,
            no_cache: true,
            min_craft_net_div: 0.0,
            min_confidence: 0,
            allow_auto_resolve_queue: false,
            poesessid: None,
            bin_override: None,
        })
        .expect("advise sacred focus");

        assert_eq!(ev.best_badge, "MDP", "expected MDP move, got {:?}", ev);
        assert!(
            ev.total_expected_cost_div > 0.15
                && ev.total_expected_cost_div > rep.verdict.cost_div * 2.0,
            "multi-step MDP expected total spend ({:.4}d) must vastly exceed step-1 cost ({:.4}d)",
            ev.total_expected_cost_div,
            rep.verdict.cost_div
        );
        assert!(
            (ev.craft_cost_div - ev.total_expected_cost_div).abs() < 1e-4,
            "craft_cost_div ({:.4}) must equal total_expected_cost_div ({:.4})",
            ev.craft_cost_div,
            ev.total_expected_cost_div
        );
        let expected_roi = round_1dp(
            100.0 * ev.expected_net_div / (ev.base_price_div + ev.craft_cost_div).max(0.01),
        );
        assert!(
            (ev.roi_pct - expected_roi).abs() <= 0.11,
            "roi_pct ({:.1}%) must divide by base + full expected craft spend ({:.1}%)",
            ev.roi_pct,
            expected_roi
        );
        let naive_step1_roi =
            100.0 * ev.expected_net_div / (ev.base_price_div + rep.verdict.cost_div).max(0.01);
        assert!(
            ev.roi_pct < naive_step1_roi * 0.75,
            "honest multi-step ROI ({:.1}%) must be strictly lower than naive step-1-only ROI ({:.1}%)",
            ev.roi_pct,
            naive_step1_roi
        );
    }

    #[test]
    fn bug13a_scan_normal_bases_deduplicates_non_exceptional_sockets_and_keeps_exceptional_separate() {
        let dir = TestDir::new("bug13a-dedup");
        let league = "Conquerors of Wraeclast";
        let league_dir = dir.0.clone();
        let now_s = now_epoch_secs();
        let now_rfc3339 = format_utc_from_epoch(now_s);

        let pdb = Poe2Db::load_from_str(
            r#"{
              "Two-Hand Sword": {
                "prefix": [
                  {"family":"LocalPhysicalDamage","tags":["damage","physical"],"tiers":[
                    {"ilvl":75,"weight":500,"str":"(140—169)% increased Physical Damage","name":"Cruel"}
                  ]}
                ],
                "suffix": [
                  {"family":"LocalIncreasedAttackSpeed","tags":["attack","speed"],"tiers":[
                    {"ilvl":75,"weight":500,"str":"(23—25)% increased Attack Speed","name":"of Celebration"}
                  ]}
                ]
              }
            }"#,
        )
        .expect("load 2h sword db");
        let base_db = base_items_db();

        let mut model = LocalFactorModel::new(league);
        model.schema_version = LOCAL_MODEL_SCHEMA_VERSION;
        let mut slot = SlotFactorModel::default();
        slot.eval_count = 20;
        slot.rolling_abs_log_err = 0.25;
        slot.base_ex_by_type.insert(
            DEFAULT_BASE_TYPE_KEY.to_string(),
            DecayedStat {
                value: 20.0,
                weight: 20.0,
                samples: 20,
                last_seen_epoch_s: now_s,
            },
        );
        model.slots.insert("Two-Hand Sword".to_string(), slot);
        save_local_factor_model_atomic(&league_dir, &model).unwrap();

        let mk_entry = |sockets: u32, exc: bool, p25: f64, listed: u32| NormalBasePriceEntry {
            base_type: "Greatsword".to_string(),
            slot_key: "Two-Hand Sword".to_string(),
            ilvl_min: 82,
            exceptional: exc,
            normal_max_sockets: 2,
            sockets,
            max_quality: 20,
            total_listed: listed,
            sample_count: 10,
            p10_div: Some(p25 * 0.9),
            p25_div: Some(p25),
            median_div: Some(p25 * 1.1),
            source: "poe2way".to_string(),
            fetched_at_utc: now_rfc3339.clone(),
            ..Default::default()
        };

        // 0S (0.04d), 1S (0.02d, cheapest!), and 2S (0.05d) are all non-exceptional -> must
        // collapse into ONE single row (1S at 0.02d), while 3S Exceptional (1.50d) stays separate!
        let table = NormalBasePriceTable {
            schema_version: 1,
            league: league.to_string(),
            generated_at_utc: now_rfc3339.clone(),
            chaos_per_div: 20.0,
            slot_breakpoints: HashMap::new(),
            entries: vec![
                mk_entry(0, false, 0.04, 150),
                mk_entry(1, false, 0.02, 120),
                mk_entry(2, false, 0.05, 200),
                mk_entry(3, true, 1.50, 40),
            ],
        };
        std::fs::write(
            normal_base_prices_path(&league_dir),
            serde_json::to_string_pretty(&table).unwrap(),
        )
        .unwrap();

        let mut prices = SolverPrices::empty(20.0, 200.0);
        prices.insert("Orb of Alchemy", 0.2);
        prices.insert("Greater Orb of Transmutation", 0.1);
        prices.insert("Perfect Orb of Transmutation", 2.0);

        let res = scan_normal_bases(
            &BaseScanOptions::default(),
            league,
            &league_dir,
            &pdb,
            base_db,
            &prices,
        )
        .expect("scan normal bases");

        assert_eq!(
            res.evaluated.len(),
            2,
            "Bug 13A: 0S/1S/2S non-exceptional Greatswords must collapse to 1 row + 1 separate 3S Exceptional row, got {:?}",
            res.evaluated
                .iter()
                .map(|e| (&e.base_type, e.sockets, e.exceptional, e.base_price_div))
                .collect::<Vec<_>>()
        );
        let non_exc = res
            .evaluated
            .iter()
            .find(|e| !e.exceptional)
            .expect("one non-exceptional row");
        assert_eq!(
            non_exc.sockets, 1,
            "must select cheapest liquid non-exceptional variant (1S @ 0.02d), got {}S @ {:.4}d",
            non_exc.sockets, non_exc.base_price_div
        );
        assert!((non_exc.base_price_div - 0.02).abs() < 1e-4);
        let exc = res
            .evaluated
            .iter()
            .find(|e| e.exceptional)
            .expect("separate 3S exceptional row");
        assert_eq!(exc.sockets, 3);
        assert!((exc.base_price_div - 1.50).abs() < 1e-4);
    }
}
