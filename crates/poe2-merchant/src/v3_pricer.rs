//! V3 Unified Live Pricer (`poe2-merchant`): combines Stage A native `LocalFactorModel`
//! (`local_factor_model.json` + hand-tuned `model_overrides.json`, with `Ctrl+Alt+C` normalization
//! and unfinished `Q0`/empty-socket defence projection) with Stage B gated 2-step auto-relaxing
//! live Trade2 comps (`live_comps::fetch_live_comps_auto`) and Unique roll-filtered comps
//! (`unique_rolls` + `fetch_unique_high_roll_comps`).
//!
//! Zero external `poe2price` binary dependency, zero personal paths, `#![forbid(unsafe_code)]`.

#![forbid(unsafe_code)]

mod normal;

use crate::brief::live_comp_input_from_parsed;
use crate::history::hash_item_text;
    #[cfg(test)]
    use crate::live_comps::build_live_comp_search_query;
    use crate::live_comps::{
        LIVE_COMPS_CACHE_TTL_SECS, LiveCompsResult, PriceReliability,
        build_live_comp_query_with_model, fetch_live_comps_auto_with_model,
        fetch_unique_high_roll_comps, is_chase_implicit_base, lookup_cached_live_comps,
        lookup_cached_unique_high_roll_comps,
    };
use crate::local_model::{
    CompBracketSummary, LocalFactorModel, ModelObservationRecord, ModelOverridesFile,
    append_model_observation, extract_model_features, load_local_factor_model_cached_arc,
    load_model_overrides_cached_arc, stale_ask_clearing_factor, update_local_factor_model_locked,
};
use crate::normal_bases::NormalBasePriceLookup;
use crate::paths::live_comps_cache_path;
use crate::poe2price::{
    Poe2PriceEstimate, normalize_ctrl_alt_c_for_poe2price,
    project_unfinished_defences_for_poe2price, projected_defences_preserving_non_iron_runes,
};
use crate::unique_rolls::analyze_unique_rolls;
use anyhow::Result;
use chrono::Utc;
use poe2_craft_solver::{
    ItemMeta, ParsedItem, Poe2Db, is_attack_weapon_slot, parse_poe2_item, state_from_parsed,
};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

/// Primary valuation source selected by the V3 Unified Live Pricer.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum V3PriceSource {
    /// Reconciled live Trade2 comps + `poe2price -m` model.
    LiveCompsAndMl,
    /// Roll-filtered live Trade2 comps for a `Rarity: Unique` item.
    LiveUnique,
    /// Local on-disk `poe.ninja` Unique price book floor (`ninja/<league>/Unique*.json`).
    PoeNinjaUnique,
    /// High-confidence `< 2ms` self-learning local factor model (`local_factor_model.json`).
    LocalModel,
    /// Normalized/projected `poe2price -m` prior (offline, gated skip, or live comps unavailable).
    #[default]
    MlPrior,
    /// Low-value vendor trash (fast-path skip, zero Trade2 calls).
    Vendor,
    /// Pricer unavailable, rate-limited (HTTP 429), or offline with no cached estimate/live comps.
    Unavailable,
}

impl V3PriceSource {
    pub const fn as_str(&self) -> &'static str {
        match self {
            Self::LiveCompsAndMl => "LiveCompsAndMl",
            Self::LiveUnique => "LiveUnique",
            Self::PoeNinjaUnique => "PoeNinjaUnique",
            Self::LocalModel => "LocalModel",
            Self::MlPrior => "MlPrior",
            Self::Vendor => "Vendor",
            Self::Unavailable => "Unavailable",
        }
    }
}

impl std::fmt::Display for V3PriceSource {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Input parameters for [`price_item_v3`].
#[derive(Clone, Debug)]
pub struct V3PriceRequest {
    pub item_text: String,
    pub league: String,
    pub league_dir: PathBuf,
    pub chaos_per_div: f64,
    pub ex_per_div: f64,
    /// Permit Stage B live Trade2 comp lookups when [`should_auto_fetch_live_comps`] triggers.
    pub allow_live_comps: bool,
    /// Offline mode: use `<1ms` disk caches only, zero subprocess/network calls on cache miss.
    pub offline: bool,
    /// Bypass ephemeral disk caches (`poe2price_cache.json` and `live_comps_cache.json`).
    pub no_cache: bool,
    /// Optional `POESESSID` cookie for authenticated Trade2 `/fetch` budget (`45/305s`).
    pub poesessid: Option<String>,
    /// Optional explicit `poe2price` binary path override (primarily for CLI/tests).
    pub poe2price_bin: Option<PathBuf>,
    /// Optional pre-parsed [`ParsedItem`] so callers that already parsed do not re-parse.
    pub parsed: Option<ParsedItem>,
    /// Optional pre-computed finishing cost in Divines (Q20 + Greater Iron Runes + Artificer's Orbs).
    /// When `None`, estimated conservatively from `chaos_per_div` + missing quality/sockets/runes.
    pub finishing_cost_div: Option<f64>,
    /// Optional pre-loaded `LocalFactorModel` so batch scanners avoid redundant cache mutex /
    /// `fs::metadata` checks per item.
    pub preloaded_model: Option<Arc<LocalFactorModel>>,
    /// Optional pre-loaded `ModelOverridesFile` paired with `preloaded_model`.
    pub preloaded_overrides: Option<Arc<ModelOverridesFile>>,
    /// Optional minimum confidence target (`0..=100`); when `allow_live_comps` is true and
    /// Stage A ML confidence falls below `min_confidence.max(60)`, Stage B attempts live Trade2
    /// comp resolution automatically.
    pub min_confidence: u8,
}

impl V3PriceRequest {
    /// Construct a standard online V3 pricing request with sensible defaults.
    pub fn new(
        item_text: impl Into<String>,
        league: impl Into<String>,
        league_dir: PathBuf,
        chaos_per_div: f64,
        ex_per_div: f64,
    ) -> Self {
        Self {
            item_text: item_text.into(),
            league: league.into(),
            league_dir,
            chaos_per_div,
            ex_per_div,
            allow_live_comps: true,
            offline: false,
            no_cache: false,
            poesessid: None,
            poe2price_bin: None,
            parsed: None,
            finishing_cost_div: None,
            preloaded_model: None,
            preloaded_overrides: None,
            min_confidence: 0,
        }
    }
}

fn default_liquidity_factor() -> f64 {
    1.0
}

/// Unified V3 pricing verdict combining Stage A (`LocalFactorModel` normalized/projected) and
/// Stage B (gated live Trade2 comps) with transparent liquidity / sell-through calibration.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct V3PriceVerdict {
    pub fair_div: f64,
    pub fast_div: f64,
    pub as_is_ml_div: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub projected_ml_div: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ml_estimate: Option<Poe2PriceEstimate>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub live_comps: Option<LiveCompsResult>,
    pub source: V3PriceSource,
    pub reliability: PriceReliability,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub projected_es: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub observed_es: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unfinished_finish_note: Option<String>,
    /// Data-driven liquidity / sell-through calibration multiplier in `(0.0, 1.0]` (`1.0` = liquid
    /// fresh clearing estimate; `< 1.0` = stale live comps or thin upper-tail ask-price discount).
    #[serde(default = "default_liquidity_factor")]
    pub liquidity_factor: f64,
    /// Human-readable liquidity & sell-through explanation for Outcome #5 explainability.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub liquidity_note: Option<String>,
    /// Offline Comp-Bracketing summary (`Floor` / `Near` / `Ceiling`) from Stage A (`k81`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub comp_bracket: Option<CompBracketSummary>,
    /// Explainable Live Trade2 Item-vs-Comp dominance adjustment note when live comps are
    /// systematically stronger or weaker than the queried item (`k82`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dominance_note: Option<String>,
    pub elapsed_ms: u64,
}

impl Default for V3PriceVerdict {
    fn default() -> Self {
        Self {
            fair_div: 0.0,
            fast_div: 0.0,
            as_is_ml_div: 0.0,
            projected_ml_div: None,
            ml_estimate: None,
            live_comps: None,
            source: V3PriceSource::default(),
            reliability: PriceReliability::default(),
            projected_es: None,
            observed_es: None,
            unfinished_finish_note: None,
            liquidity_factor: 1.0,
            liquidity_note: None,
            comp_bracket: None,
            dominance_note: None,
            elapsed_ms: 0,
        }
    }
}

impl V3PriceVerdict {
    /// True when this verdict was anchored by `normal_base_prices.json` (liquidity-calibrated
    /// Normal crafting base clearing floor) rather than `LocalFactorModel` alone.
    #[inline]
    pub fn is_normal_base_floor(&self) -> bool {
        self.liquidity_note
            .as_deref()
            .is_some_and(|n| n.starts_with("Normal base floor"))
    }

    /// Empirically calibrated confidence score (`0..=100`) combining Stage A local-model
    /// calibration (slot sample depth, residual accuracy, feature coverage, model freshness)
    /// and Stage B live Trade2 comp support (`75..=95%` for High/Moderate live comps).
    pub fn calibrated_confidence(&self) -> u8 {
        if self.source == V3PriceSource::Unavailable {
            return 0;
        }
        let ml_conf = self
            .ml_estimate
            .as_ref()
            .map_or(0, |e| e.confidence.min(95) as u8);

        if let Some(ref lc) = self.live_comps
            && lc.comp_count > 0
        {
            let live_conf: u8 = if lc.stale {
                let base = if lc.comp_count >= 5 { 56 } else { 42 };
                base.max((f64::from(ml_conf) * 0.80).round() as u8).min(60)
            } else {
                match lc.reliability {
                    PriceReliability::High => (84 + lc.comp_count.min(11) as u8).min(95),
                    PriceReliability::Moderate => (75 + lc.comp_count.min(10) as u8).min(85),
                    PriceReliability::Low => {
                        if lc.comp_count >= 3 {
                            (64 + lc.comp_count.min(10) as u8).min(74).max(ml_conf)
                        } else if lc.comp_count == 2 {
                            58u8.max(ml_conf.saturating_add(12).min(72))
                        } else if ml_conf > 0 {
                            ((u16::from(ml_conf) + 52) / 2).min(65) as u8
                        } else {
                            48
                        }
                    }
                }
            };
            return live_conf.min(95);
        }

        if self.source == V3PriceSource::PoeNinjaUnique {
            return match self.reliability {
                PriceReliability::High => 86,
                PriceReliability::Moderate => 76,
                PriceReliability::Low => 58,
            };
        }

        ml_conf
    }
}

const NINJA_UNIQUE_CACHE_FILES: &[&str] = &[
    "UniqueArmours.json",
    "UniqueWeapons.json",
    "UniqueAccessories.json",
    "UniqueJewels.json",
    "UniqueFlasks.json",
    "UniqueCharms.json",
    "UniqueSanctumRelics.json",
    "UniqueTablets.json",
];

#[derive(Default)]
struct NinjaUniqueBookCache {
    dir: PathBuf,
    sig: (usize, u64),
    by_lower_name: HashMap<String, (f64, u32)>,
}

static NINJA_UNIQUE_CACHE: OnceLock<Mutex<NinjaUniqueBookCache>> = OnceLock::new();

fn ninja_unique_to_div(v: &serde_json::Value) -> f64 {
    let core = v.get("core");
    let primary = core
        .and_then(|c| c.get("primary"))
        .and_then(|p| p.as_str())
        .unwrap_or("divine");
    if primary == "divine" {
        return 1.0;
    }
    core.and_then(|c| c.get("rates"))
        .and_then(|r| r.get("divine"))
        .and_then(serde_json::Value::as_f64)
        .filter(|x| x.is_finite() && *x > 0.0)
        .unwrap_or(1.0)
}

fn ninja_unique_dir_for_league(league_dir: &Path, league: &str) -> Option<PathBuf> {
    let safe_league: String = league
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
        .collect();
    // Standard layout: `<state_dir>/leagues/<league_slug>` -> `<state_dir>/ninja/<SafeLeague>`.
    if let Some(state_dir) = league_dir.parent().and_then(Path::parent) {
        let cand = state_dir.join("ninja").join(&safe_league);
        if cand.is_dir() {
            return Some(cand);
        }
    }
    // Also support tests/callers passing a flat directory containing `ninja/<SafeLeague>` directly.
    let direct = league_dir.join("ninja").join(&safe_league);
    if direct.is_dir() {
        return Some(direct);
    }
    None
}

/// Look up a `Rarity: Unique` item's local on-disk `poe.ninja` Divine floor price and listing
/// count from `<state_dir>/ninja/<SafeLeague>/Unique*.json` (zero network, `<0.05ms` cached).
pub fn lookup_cached_ninja_unique_div(
    league_dir: &Path,
    league: &str,
    unique_name: &str,
) -> Option<(f64, u32)> {
    let target = unique_name.trim().to_ascii_lowercase();
    if target.is_empty() {
        return None;
    }
    let ninja_dir = ninja_unique_dir_for_league(league_dir, league)?;

    let mut file_count = 0usize;
    let mut max_mtime_s = 0u64;
    for fname in NINJA_UNIQUE_CACHE_FILES {
        if let Ok(meta) = std::fs::metadata(ninja_dir.join(fname)) {
            file_count += 1;
            if let Ok(mod_t) = meta.modified()
                && let Ok(dur) = mod_t.duration_since(UNIX_EPOCH)
            {
                max_mtime_s = max_mtime_s.max(dur.as_secs());
            }
        }
    }
    if file_count == 0 {
        return None;
    }

    let sig = (file_count, max_mtime_s);
    let cache = NINJA_UNIQUE_CACHE.get_or_init(|| Mutex::new(NinjaUniqueBookCache::default()));
    if let Ok(guard) = cache.lock()
        && guard.dir == ninja_dir
        && guard.sig == sig
    {
        return guard.by_lower_name.get(&target).copied();
    }

    let mut by_lower_name: HashMap<String, (f64, u32)> = HashMap::new();
    for fname in NINJA_UNIQUE_CACHE_FILES {
        let Ok(raw) = std::fs::read_to_string(ninja_dir.join(fname)) else {
            continue;
        };
        let Ok(wrapper) = serde_json::from_str::<serde_json::Value>(&raw) else {
            continue;
        };
        let payload_val = if let Some(body_str) = wrapper.get("body").and_then(|v| v.as_str()) {
            let Ok(parsed_body) = serde_json::from_str::<serde_json::Value>(body_str) else {
                continue;
            };
            parsed_body
        } else {
            wrapper
        };
        let Some(lines) = payload_val.get("lines").and_then(|l| l.as_array()) else {
            continue;
        };
        let to_div = ninja_unique_to_div(&payload_val);
        for line in lines {
            if line
                .get("corrupted")
                .and_then(serde_json::Value::as_bool)
                .unwrap_or(false)
            {
                continue;
            }
            let base = line
                .get("baseType")
                .and_then(serde_json::Value::as_str)
                .unwrap_or("");
            if base.starts_with("Runemastered ") || base.starts_with("Runeforged ") {
                continue;
            }
            let Some(name) = line.get("name").and_then(serde_json::Value::as_str) else {
                continue;
            };
            let Some(pv) = line.get("primaryValue").and_then(serde_json::Value::as_f64) else {
                continue;
            };
            let div = pv * to_div;
            if !div.is_finite() || div <= 0.0 {
                continue;
            }
            let listings = line
                .get("listingCount")
                .and_then(serde_json::Value::as_u64)
                .unwrap_or(0) as u32;
            let key = name.trim().to_ascii_lowercase();
            by_lower_name
                .entry(key)
                .and_modify(|e| {
                    if listings > e.1 {
                        *e = (div, listings);
                    }
                })
                .or_insert((div, listings));
        }
    }

    let hit = by_lower_name.get(&target).copied();
    if let Ok(mut guard) = cache.lock() {
        guard.dir = ninja_dir;
        guard.sig = sig;
        guard.by_lower_name = by_lower_name;
    }
    hit
}

fn now_epoch_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn round_4dp(v: f64) -> f64 {
    if v.is_finite() && v > 0.0 {
        (v * 10_000.0).round() * 0.0001
    } else {
        0.0
    }
}

fn first_number_in_str(s: &str) -> Option<f64> {
    let bytes = s.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i].is_ascii_digit() {
            let start = i;
            while i < bytes.len() && (bytes[i].is_ascii_digit() || bytes[i] == b'.') {
                i += 1;
            }
            if let Ok(v) = s[start..i].parse::<f64>() {
                return Some(v);
            }
        }
        i += 1;
    }
    None
}

fn has_high_plus_skill_mod(parsed: &ParsedItem) -> bool {
    for m in &parsed.mods {
        let low = m.text.to_ascii_lowercase();
        if !low.contains("level of all ") || !low.contains(" skills") {
            continue;
        }
        if let Some(raw_val) = first_number_in_str(&low) {
            let eff = if m.quality_inc_pct > 0 {
                (raw_val * (1.0 + (m.quality_inc_pct as f64) * 0.01)).floor()
            } else {
                raw_val
            };
            if eff >= 3.0 {
                return true;
            }
        }
    }
    false
}

/// PoE2 1.0 pure game rule: an uncorrupted item whose rune socket count strictly exceeds
/// its slot's normal `Artificer's Orb` cap (`2S` Helmet/Gloves/Boots/Focus/Shield/1H,
/// `3S` Body Armour/2H Weapon) is an Exceptional `+1` socket crafting base.
pub fn is_exceptional_uncorrupted_item(slot_key: &str, sockets: u8, corrupted: bool) -> bool {
    !corrupted && sockets > poe2_craft_solver::normal_max_sockets(slot_key)
}

/// Convenience wrapper for [`is_exceptional_uncorrupted_item`] on a [`ParsedItem`].
pub fn is_exceptional_uncorrupted(parsed: &ParsedItem) -> bool {
    is_exceptional_uncorrupted_item(&parsed.slot_key, parsed.sockets, parsed.corrupted)
}

/// Decide whether an item warrants an automatic Stage B Live Trade2 comp lookup.
///
/// Returns `true` when ANY of the following holds:
/// - `ml_div >= 0.50` (meaningful value)
/// - `ml_conf < 60` (low ML confidence or unavailable ML estimate)
/// - `is_exceptional_uncorrupted(parsed)` (exceptional `+1` socket uncorrupted base)
/// - `parsed.quality >= 34` (catalyzed Q34+ Amulet / Q40-60 Breach Ring)
/// - `parsed.fractured_item` (fractured / Forgemark / Bloodmark item)
/// - [`is_chase_implicit_base`] (`Unset Ring`, `Breach Ring`, `Solar Amulet`, `Gold Amulet`,
///   `Gold Ring`, `Amethyst Ring`, `Mnemonic Ring`)
/// - Any `+3` / `+4` (or higher) skill level modifier
///
/// Clear vendor trash (`ml_div < 0.50 && ml_conf >= 60` on a plain base) returns `false` so it
/// prices in `~50ms` with `0` Trade2 calls.
pub fn should_auto_fetch_live_comps(parsed: &ParsedItem, ml_div: f64, ml_conf: u32) -> bool {
    if !ml_div.is_finite() || ml_div >= 0.50 || ml_conf < 60 {
        return true;
    }
    if is_exceptional_uncorrupted(parsed) || parsed.quality >= 34 || parsed.fractured_item {
        return true;
    }
    if is_chase_implicit_base(&parsed.base_type) {
        return true;
    }
    if has_high_plus_skill_mod(parsed) {
        return true;
    }
    false
}

/// Reconcile Stage A (`poe2price -m`) and Stage B (live Trade2 comps) into `(fair_div, fast_div,
/// source, reliability)`.
///
/// - **High/Moderate live comps (`comp_count >= 4 && reliability != Low`)**: anchor directly to
///   live Trade2 (`fair = 0.60 * q25 + 0.40 * median`, `fast = q25.min(floor * 1.15)`), never
///   allowing a wild ML outlier to override live Trade2.
/// - **Sparse live comps (`1..=3` listings or `Low` reliability)**: log-blend live anchor with ML
///   (`0.55 * ln(live) + 0.45 * ln(ml)`), clamped within sane bounds of live floor/high.
/// - **Offline / no live comps**: fall back cleanly to ML prior (`fair = ml`, `fast = (ml * 0.78).max(low)`),
///   `Vendor` ONLY when an ML estimate was actually received (`0 < ml < 0.08d && conf >= 60`), or
///   `Unavailable` when `ml <= 0` and no live comps exist (rate-limited, offline, or missing binary).
pub fn reconcile_v3_price(
    ml_div: f64,
    ml_low_div: f64,
    _ml_high_div: f64,
    ml_conf: u32,
    live_comps: Option<&LiveCompsResult>,
    is_unique: bool,
) -> (f64, f64, V3PriceSource, PriceReliability) {
    let eff_ml = if ml_div.is_finite() && ml_div > 0.0 {
        ml_div
    } else {
        0.0
    };
    let eff_ml_low = if ml_low_div.is_finite() && ml_low_div > 0.0 {
        ml_low_div
    } else {
        0.0
    };

    if let Some(lc) = live_comps
        && lc.comp_count > 0
    {
        let floor = lc.floor_div.filter(|v| v.is_finite() && *v > 0.0).unwrap_or(0.0);
        let q25 = lc.q25_div.filter(|v| v.is_finite() && *v > 0.0).unwrap_or(floor);
        let median = lc
            .median_div
            .filter(|v| v.is_finite() && *v > 0.0)
            .unwrap_or(q25);
        let q75 = lc
            .q75_div
            .filter(|v| v.is_finite() && *v > 0.0)
            .unwrap_or(median);
        let src = if is_unique {
            V3PriceSource::LiveUnique
        } else {
            V3PriceSource::LiveCompsAndMl
        };

        let eff_rel = if lc.stale {
            PriceReliability::Low
        } else {
            lc.reliability
        };
        if !lc.stale && lc.comp_count >= 4 && eff_rel != PriceReliability::Low && median > 0.0 {
            let fair_raw = if q25 > 0.0 && median >= q25 {
                0.60 * q25 + 0.40 * median
            } else {
                median
            };
            let fast_cap = if floor > 0.0 && (q25 <= 0.0 || floor >= q25 * 0.35) {
                q25.min(floor * 1.15)
            } else {
                q25
            };
            let fast_raw = if fast_cap > 0.0 {
                fast_cap.min(fair_raw)
            } else {
                fair_raw * 0.85
            };
            return (round_4dp(fair_raw), round_4dp(fast_raw), src, eff_rel);
        }

        // Sparse (1..=3 comps), stale 429 fallback, or Low reliability: log-blend live anchor with ML (clamped to sane bounds)
        let live_anchor = if median > 0.0 {
            median
        } else if q25 > 0.0 {
            q25
        } else {
            floor
        };
        if live_anchor > 0.0 {
            let fair_raw = if !is_unique && eff_ml > 0.0 {
                let blended = (0.55 * live_anchor.ln() + 0.45 * eff_ml.ln()).exp();
                let lo_bound = if floor > 0.0 && (q25 <= 0.0 || floor >= q25 * 0.35) {
                    (floor * 0.55).min(live_anchor * 0.60)
                } else {
                    live_anchor * 0.55
                };
                let hi_bound = (q75.max(live_anchor) * 1.80).max(live_anchor * 1.60);
                blended.clamp(lo_bound, hi_bound)
            } else {
                live_anchor
            };
            let fast_raw = if floor > 0.0 && (q25 <= 0.0 || floor >= q25 * 0.35) {
                (fair_raw * 0.82).min(floor * 1.05).min(fair_raw)
            } else if q25 > 0.0 {
                (fair_raw * 0.82).min(q25).min(fair_raw)
            } else {
                fair_raw * 0.80
            };
            return (round_4dp(fair_raw), round_4dp(fast_raw), src, eff_rel);
        }
    }

    // Offline or live comps unavailable -> normalized/projected ML prior
    if eff_ml > 0.0 {
        let fair_raw = eff_ml;
        let fast_raw = (eff_ml * 0.78).max(eff_ml_low).min(fair_raw);
        if !is_unique && eff_ml < 0.08 && ml_conf >= 60 {
            return (
                round_4dp(fair_raw),
                round_4dp(fast_raw),
                V3PriceSource::Vendor,
                PriceReliability::Low,
            );
        }
        let rel = if ml_conf >= 70 {
            PriceReliability::Moderate
        } else {
            PriceReliability::Low
        };
        return (
            round_4dp(fair_raw),
            round_4dp(fast_raw),
            V3PriceSource::MlPrior,
            rel,
        );
    }

    (0.0, 0.0, V3PriceSource::Unavailable, PriceReliability::Low)
}

pub(crate) fn estimate_simple_finish_cost_div(parsed: &ParsedItem, meta: &ItemMeta, chaos_per_div: f64) -> f64 {
    if parsed.corrupted {
        return 0.0;
    }
    let cpd = if chaos_per_div.is_finite() && chaos_per_div > 0.0 {
        chaos_per_div
    } else {
        25.0
    };
    let missing_q = 20u8.saturating_sub(parsed.quality) as f64;
    let missing_socks = meta.sockets.saturating_sub(parsed.sockets) as f64;
    let eff_iron_socks = meta
        .sockets
        .saturating_sub(meta.astrids_rune_sockets);
    let filled_iron = if parsed.filled_iron_rune_sockets > 0 {
        parsed.filled_iron_rune_sockets
    } else if parsed.rune_es_inc > 0 || parsed.rune_phys_inc > 0 {
        parsed
            .filled_rune_sockets
            .saturating_sub(meta.astrids_rune_sockets)
    } else {
        0
    }
    .min(eff_iron_socks);
    let missing_runes = eff_iron_socks.saturating_sub(filled_iron) as f64;
    // Conservative chaos equivalents (~0.08c/Scrap, ~0.5c/Greater Iron Rune, ~0.5c/Artificer's Orb)
    let cost_c = missing_q * 0.08 + missing_runes * 0.5 + missing_socks * 0.5;
    round_4dp(cost_c / cpd)
}

/// Derive transparent live-comp liquidity calibration `(liquidity_factor, liquidity_note)` purely
/// from observed listing age (`lc.median_age_hours`), interquartile spread (`q75 / q25`), comp
/// count, and the league's empirically learned within-query `ask_staleness_slope`.
pub fn compute_live_comps_liquidity(
    lc: &LiveCompsResult,
    ask_staleness_slope: f64,
) -> (f64, Option<String>) {
    if lc.comp_count == 0 {
        return (1.0, None);
    }
    let age_opt = lc.median_age_hours.filter(|h| h.is_finite() && *h >= 0.0);
    let factor = age_opt.map_or(1.0, |h| {
        round_4dp(stale_ask_clearing_factor(h, ask_staleness_slope))
    });
    let spread_opt = match (lc.q25_div, lc.q75_div) {
        (Some(q25), Some(q75)) if q25.is_finite() && q75.is_finite() && q25 > 0.0 && q75 >= q25 => {
            Some(q75 / q25)
        }
        _ => None,
    };
    let spread_part = spread_opt
        .filter(|&s| s >= 1.8)
        .map(|s| format!(", {s:.1}x spread"))
        .unwrap_or_default();
    let note = match age_opt {
        Some(age_h) if factor < 0.995 => Some(format!(
            "Stale live comps x{factor:.2} ({age_h:.0}h med age, {} comps{spread_part})",
            lc.comp_count
        )),
        Some(age_h) if age_h > 48.0 => Some(format!(
            "Slow-moving comps ({age_h:.0}h med age, {} comps{spread_part})",
            lc.comp_count
        )),
        Some(age_h) => Some(format!(
            "Fresh live comps ({age_h:.1}h med age, {} comps{spread_part})",
            lc.comp_count
        )),
        None => Some(format!(
            "Live comps ({} comps{spread_part})",
            lc.comp_count
        )),
    };
    (factor, note)
}

/// Live Trade2 Item-vs-Comp dominance reconciliation summary (`k82`).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct LiveCompDominanceSummary {
    pub live_floor: usize,
    pub live_near: usize,
    pub live_ceiling: usize,
    pub median_delta: f64,
    pub adjustment_factor: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

/// Compare the user's item `x` against each fetched live Trade2 comp `c` using the learned
/// `LocalFactorModel` dominance gap `Δ(x, c) = f_hat(x) - f_hat(c)` (`k82`).
///
/// - Classifies each parsed comp into `live_floor` (`Δ > +0.18`, weaker than `x`), `live_near`
///   (`|Δ| <= 0.18`), or `live_ceiling` (`Δ < -0.18`, stronger than `x`).
/// - When `median Δ < -0.25` (comps systematically stronger than `x`) or `median Δ > +0.25`
///   (comps systematically weaker than `x`), returns a bounded dominance multiplier
///   `exp(clamp(0.5 * median_delta, -0.8, 0.8))` plus an explicit explanation note.
pub fn compute_live_comps_dominance(
    parsed: &ParsedItem,
    item_text: &str,
    lc: &LiveCompsResult,
    model: &LocalFactorModel,
    overrides: &ModelOverridesFile,
    ex_per_div: f64,
) -> Option<LiveCompDominanceSummary> {
    if lc.listings.len() < 2 {
        return None;
    }
    let pred_x = model.predict_item_local_fast(
        overrides,
        &parsed.slot_key,
        &parsed.base_type,
        item_text,
        parsed,
        ex_per_div,
    );
    if !pred_x.price_ex.is_finite() || pred_x.price_ex <= 0.0 {
        return None;
    }
    let f_hat_x = pred_x.price_ex.ln();

    let mut deltas: Vec<f64> = Vec::with_capacity(lc.listings.len());
    let mut live_floor = 0usize;
    let mut live_near = 0usize;
    let mut live_ceiling = 0usize;

    for listing in &lc.listings {
        if listing.mods.is_empty()
            && listing.implicits.is_empty()
            && listing.es <= 0
            && listing.ev <= 0
            && listing.ar <= 0
            && listing.total_dps <= 0.0
        {
            continue;
        }
        let comp_parsed = ParsedItem {
            name: listing.name.clone(),
            base_type: if listing.base_type.trim().is_empty() {
                parsed.base_type.clone()
            } else {
                listing.base_type.clone()
            },
            slot_key: parsed.slot_key.clone(),
            rarity: parsed.rarity.clone(),
            ilvl: if listing.ilvl > 0 {
                listing.ilvl
            } else {
                parsed.ilvl
            },
            quality: listing.quality,
            sockets: listing.sockets,
            energy_shield: listing.es,
            evasion: listing.ev,
            armour: listing.ar,
            total_dps: listing.total_dps,
            implicits: listing.implicits.clone(),
            mods: listing
                .mods
                .iter()
                .map(|m| poe2_craft_solver::ParsedMod {
                    text: m.clone(),
                    ..Default::default()
                })
                .collect(),
            ..Default::default()
        };
        let pred_c = model.predict_item_local_fast(
            overrides,
            &comp_parsed.slot_key,
            &comp_parsed.base_type,
            "",
            &comp_parsed,
            ex_per_div,
        );
        if !pred_c.price_ex.is_finite() || pred_c.price_ex <= 0.0 {
            continue;
        }
        let delta = f_hat_x - pred_c.price_ex.ln();
        if delta > 0.18 {
            live_floor += 1;
        } else if delta < -0.18 {
            live_ceiling += 1;
        } else {
            live_near += 1;
        }
        deltas.push(delta);
    }

    if deltas.len() < 2 {
        return None;
    }
    deltas.sort_by(f64::total_cmp);
    let mid = deltas.len() / 2;
    let median_delta = if deltas.len() % 2 == 1 {
        deltas[mid]
    } else {
        0.5 * (deltas[mid - 1] + deltas[mid])
    };

    let (adjustment_factor, note) = if median_delta < -0.25 {
        let f = round_4dp((0.5 * median_delta).clamp(-0.8, 0.8).exp());
        (
            f,
            Some(format!(
                "Live comps stronger than item -> discounted below ceiling (x{f:.2}, med Δ={median_delta:+.2}, floor {live_floor} · near {live_near} · ceil {live_ceiling})"
            )),
        )
    } else if median_delta > 0.25 {
        let f = round_4dp((0.5 * median_delta).clamp(-0.8, 0.8).exp());
        (
            f,
            Some(format!(
                "Live comps weaker than item -> marked up above floor (x{f:.2}, med Δ={median_delta:+.2}, floor {live_floor} · near {live_near} · ceil {live_ceiling})"
            )),
        )
    } else {
        (1.0, None)
    };

    Some(LiveCompDominanceSummary {
        live_floor,
        live_near,
        live_ceiling,
        median_delta: (median_delta * 10_000.0).round() * 0.0001,
        adjustment_factor,
        note,
    })
}

/// Intermediate output from Stage A ([`stage_a_price_item_v3`]), containing the parsed item
/// state and preliminary ML-only [`V3PriceVerdict`] ready for immediate progressive display
/// while [`finish_stage_b_live_comps`] runs in parallel with Stage C craft evaluation.
#[derive(Clone, Debug)]
pub struct StageAPriceResult {
    pub parsed: ParsedItem,
    pub is_unique: bool,
    pub preliminary_verdict: V3PriceVerdict,
    proj_text: Option<String>,
    proj_parsed: Option<ParsedItem>,
    finish_cost_div: f64,
    ask_staleness_slope: f64,
    local_model: Option<Arc<LocalFactorModel>>,
    overrides: Option<Arc<ModelOverridesFile>>,
    normal_base_hit: Option<NormalBasePriceLookup>,
    started_at: Instant,
}

/// Run ONLY Stage A of the V3 Unified Live Pricer: parse item + normalized `poe2price -m`
/// (plus parallel projected `Q20 + Greater Iron Rune` `poe2price -m` when unfinished).
///
/// Makes **zero** Trade2 network calls (`~150ms` uncached, `0ms` cached) and produces a
/// preliminary [`V3PriceVerdict`] suitable for instant progressive HUD rendering before
/// [`finish_stage_b_live_comps`] reconciles live Trade2 comparables.
pub fn stage_a_price_item_v3(req: &V3PriceRequest) -> Result<StageAPriceResult> {
    let t0 = Instant::now();
    let parsed = match req.parsed.clone() {
        Some(p) => p,
        None => {
            let pdb = Poe2Db::default();
            parse_poe2_item(&req.item_text, &pdb)
                .map_err(|e| anyhow::anyhow!("Failed to parse PoE2 item: {e}"))?
        }
    };

    // Unique item Stage A path: instant (<0.05ms) lookup in local on-disk `poe.ninja` Unique
    // price book (`<state_dir>/ninja/<SafeLeague>/Unique*.json`) + roll analysis; roll-filtered
    // live Trade2 comps run in Stage B when enabled or cached.
    if parsed.rarity.eq_ignore_ascii_case("Unique") {
        let roll_report = analyze_unique_rolls(&req.item_text);
        let unique_name = roll_report
            .as_ref()
            .map(|r| r.name.as_str())
            .filter(|s| !s.trim().is_empty())
            .unwrap_or(parsed.name.as_str());
        let ninja_floor = lookup_cached_ninja_unique_div(&req.league_dir, &req.league, unique_name);
        let ask_staleness_slope = req
            .preloaded_model
            .as_ref()
            .map_or_else(
                || load_local_factor_model_cached_arc(&req.league_dir, &req.league).ask_staleness_slope,
                |m| m.ask_staleness_slope,
            );
        let (fair_div, fast_div, source, reliability) = if let Some((floor_div, listings)) =
            ninja_floor
        {
            let fair = round_4dp(floor_div);
            let fast = if fair >= 0.05 {
                round_4dp(fair * 0.90)
            } else {
                fair
            };
            let is_high_roll = roll_report.as_ref().is_some_and(|r| r.is_high_roll);
            let rel = if is_high_roll {
                // High-roll Uniques can command well above the poe.ninja floor — signal Moderate
                // reliability so users know F9 roll-filtered comps can refine further.
                PriceReliability::Moderate
            } else if listings >= 20 {
                PriceReliability::High
            } else if listings >= 5 {
                PriceReliability::Moderate
            } else {
                PriceReliability::Low
            };
            (fair, fast, V3PriceSource::PoeNinjaUnique, rel)
        } else {
            (0.0, 0.0, V3PriceSource::Unavailable, PriceReliability::Low)
        };
        let preliminary_verdict = V3PriceVerdict {
            fair_div,
            fast_div,
            as_is_ml_div: 0.0,
            projected_ml_div: None,
            ml_estimate: None,
            live_comps: None,
            source,
            reliability,
            projected_es: None,
            observed_es: (parsed.energy_shield > 0).then_some(parsed.energy_shield),
            unfinished_finish_note: None,
            liquidity_factor: 1.0,
            liquidity_note: None,
            comp_bracket: None,
            dominance_note: None,
            elapsed_ms: t0.elapsed().as_millis() as u64,
        };
        return Ok(StageAPriceResult {
            parsed,
            is_unique: true,
            preliminary_verdict,
            proj_text: None,
            proj_parsed: None,
            finish_cost_div: 0.0,
            ask_staleness_slope,
            local_model: None,
            overrides: None,
            normal_base_hit: None,
            started_at: t0,
        });
    }

    if let Some(res) = normal::try_stage_a_normal_base(req, &parsed, t0) {
        return Ok(res);
    }

    // Rare / Magic / Normal Stage A path
    let (_root, meta) = state_from_parsed(&parsed);
    let is_atk_weapon = is_attack_weapon_slot(meta.slot_id);
    let (proj_a, proj_b, proj_c, _) = projected_defences_preserving_non_iron_runes(&parsed, false);
    let observed_es = (!is_atk_weapon && parsed.energy_shield > 0).then_some(parsed.energy_shield);
    let projected_es =
        (!is_atk_weapon && (parsed.energy_shield > 0 || meta.base_es > 0) && proj_a > 0)
            .then_some(proj_a.max(parsed.energy_shield));

    // Stage A: Local Factor Model (<0.2ms fast path for confident <5d items) with poe2price -m backup
    let proj_text_opt = project_unfinished_defences_for_poe2price(&req.item_text, &parsed);
    let local_model = req
        .preloaded_model
        .clone()
        .unwrap_or_else(|| load_local_factor_model_cached_arc(&req.league_dir, &req.league));
    let overrides = req
        .preloaded_overrides
        .clone()
        .unwrap_or_else(|| load_model_overrides_cached_arc(&req.league_dir));

    let local_as_is = local_model.predict_item_local(
        &overrides,
        &parsed.slot_key,
        &parsed.base_type,
        &req.item_text,
        &parsed,
        req.ex_per_div,
    );
    let proj_parsed_opt: Option<ParsedItem> = proj_text_opt.as_ref().map(|_| {
        let mut pp = parsed.clone();
        pp.quality = pp.quality.max(20);
        pp.sockets = pp.sockets.max(meta.sockets);
        if is_atk_weapon {
            if proj_a > 0 {
                pp.total_dps = f64::from(proj_a).max(pp.total_dps);
            }
            if proj_b > 0 {
                pp.phys_dps = f64::from(proj_b).max(pp.phys_dps);
            }
        } else {
            if pp.energy_shield > 0 || meta.base_es > 0 {
                pp.energy_shield = proj_a.max(pp.energy_shield);
            }
            if pp.evasion > 0 || meta.base_ev > 0 {
                pp.evasion = proj_b.max(pp.evasion);
            }
            if pp.armour > 0 || meta.base_ar > 0 {
                pp.armour = proj_c.max(pp.armour);
            }
        }
        pp
    });
    let local_proj_opt = proj_text_opt.as_deref().zip(proj_parsed_opt.as_ref()).map(
        |(pt, pp)| {
            local_model.predict_item_local(
                &overrides,
                &pp.slot_key,
                &pp.base_type,
                pt,
                pp,
                req.ex_per_div,
            )
        },
    );

    // Pure Native Stage A:
    // Price exclusively using our own calibrated `LocalFactorModel` (`local_factor_model.json` +
    // `model_overrides.json`, trained from real Trade2 surfaces, live comps, and completed Ange
    // sales). Zero external `poe2price` subprocesses or third-party APIs; untrained slots return
    // `Unavailable` in Stage A and escalate to Stage B Live Trade2 Comps.
    let item_title = if parsed.name.trim().is_empty() {
        parsed.base_type.clone()
    } else {
        format!("{}, {}", parsed.name.trim(), parsed.base_type.trim())
    };
    let norm_hash = hash_item_text(&normalize_ctrl_alt_c_for_poe2price(&req.item_text));

    let as_is_est = (local_as_is.price_div.is_finite() && local_as_is.price_div > 0.0).then(|| {
        local_as_is.to_poe2price_estimate(&req.league, &norm_hash, &item_title, req.ex_per_div)
    });
    let proj_est = local_proj_opt
        .as_ref()
        .zip(proj_text_opt.as_deref())
        .filter(|(lp, _)| lp.price_div.is_finite() && lp.price_div > 0.0)
        .map(|(lp, pt)| {
            lp.to_poe2price_estimate(&req.league, &hash_item_text(pt), &item_title, req.ex_per_div)
        });
    let used_local_model = as_is_est.is_some() || proj_est.is_some();
    let as_is_ml_div = as_is_est.as_ref().map_or(0.0, |e| e.price_div);
    let projected_ml_div = proj_est.as_ref().map(|e| e.price_div);

    let finish_cost_div = req
        .finishing_cost_div
        .unwrap_or_else(|| estimate_simple_finish_cost_div(&parsed, &meta, req.chaos_per_div));
    let eff_epd = if req.ex_per_div.is_finite() && req.ex_per_div > 0.0 {
        req.ex_per_div
    } else {
        250.0
    };

    let finish_tag = if parsed.quality < 20 {
        "Q20 + Iron"
    } else {
        "Iron Runes"
    };
    let as_is_liq = (local_as_is.liquidity_factor, local_as_is.liquidity_note.clone());
    let proj_liq = local_proj_opt
        .as_ref()
        .map_or((1.0, None), |lp| (lp.liquidity_factor, lp.liquidity_note.clone()));
    let mut chosen_liq = as_is_liq;
    let mut chosen_bracket = local_as_is.comp_bracket.clone();
    let proj_bracket = local_proj_opt
        .as_ref()
        .and_then(|lp| lp.comp_bracket.clone());
    let mut unfinished_finish_note: Option<String> = None;
    let chosen_ml: Option<Poe2PriceEstimate> = match (as_is_est, proj_est) {
        (Some(as_is), Some(mut proj)) => {
            let net_proj = round_4dp((proj.price_div - finish_cost_div).max(0.0));
            if let (Some(obs), Some(pes)) = (observed_es, projected_es)
                && pes > obs
            {
                let gain = round_4dp((net_proj - as_is.price_div).max(0.0));
                unfinished_finish_note = Some(format!(
                    "Unfinished Q{} {}S ({obs} -> {pes} ES after {finish_tag}): proj {:.2}d (net +{:.2}d after {:.2}d finish)",
                    parsed.quality, parsed.sockets, proj.price_div, gain, finish_cost_div
                ));
            }
            if net_proj > as_is.price_div {
                chosen_liq = proj_liq;
                chosen_bracket = proj_bracket;
                proj.price_div = net_proj;
                proj.low_div = round_4dp((proj.low_div - finish_cost_div).max(0.0));
                proj.high_div = round_4dp((proj.high_div - finish_cost_div).max(0.0));
                proj.price_ex = round_4dp(proj.price_div * eff_epd);
                proj.low_ex = round_4dp(proj.low_div * eff_epd);
                proj.high_ex = round_4dp(proj.high_div * eff_epd);
                Some(proj)
            } else {
                Some(as_is)
            }
        }
        (None, Some(mut proj)) => {
            chosen_liq = proj_liq;
            chosen_bracket = proj_bracket;
            let net_proj = round_4dp((proj.price_div - finish_cost_div).max(0.0));
            if let (Some(obs), Some(pes)) = (observed_es, projected_es)
                && pes > obs
            {
                unfinished_finish_note = Some(format!(
                    "Unfinished Q{} {}S ({obs} -> {pes} ES after {finish_tag}): proj {:.2}d (net {:.2}d)",
                    parsed.quality, parsed.sockets, proj.price_div, net_proj
                ));
            }
            proj.price_div = net_proj;
            proj.low_div = round_4dp((proj.low_div - finish_cost_div).max(0.0));
            proj.high_div = round_4dp((proj.high_div - finish_cost_div).max(0.0));
            proj.price_ex = round_4dp(proj.price_div * eff_epd);
            proj.low_ex = round_4dp(proj.low_div * eff_epd);
            proj.high_ex = round_4dp(proj.high_div * eff_epd);
            Some(proj)
        }
        (as_is, None) => {
            if proj_text_opt.is_some()
                && let (Some(obs), Some(pes)) = (observed_es, projected_es)
                && pes > obs
            {
                unfinished_finish_note = Some(format!(
                    "Unfinished Q{} {}S ({obs} -> {pes} ES after {finish_tag})",
                    parsed.quality, parsed.sockets
                ));
            }
            as_is
        }
    };

    let eff_ml_div = chosen_ml.as_ref().map_or(0.0, |e| e.price_div);
    let eff_ml_low = chosen_ml.as_ref().map_or(0.0, |e| e.low_div);
    let eff_ml_high = chosen_ml.as_ref().map_or(0.0, |e| e.high_div);
    let eff_ml_conf = chosen_ml.as_ref().map_or(0, |e| e.confidence);

    let is_exceptional = is_exceptional_uncorrupted(&parsed);
    let (fair_div, raw_fast_div, mut source, mut reliability) =
        reconcile_v3_price(eff_ml_div, eff_ml_low, eff_ml_high, eff_ml_conf, None, false);
    let fast_div = if chosen_liq.0 < 0.995 && fair_div > 0.0 {
        round_4dp((raw_fast_div * (0.85 + 0.15 * chosen_liq.0)).min(fair_div))
    } else {
        raw_fast_div
    };
    if used_local_model
        && (source == V3PriceSource::MlPrior
            || (is_exceptional && source == V3PriceSource::Vendor))
    {
        source = V3PriceSource::LocalModel;
    } else if is_exceptional && source == V3PriceSource::Vendor {
        source = V3PriceSource::MlPrior;
    }
    if is_exceptional && !parsed.rarity.eq_ignore_ascii_case("Rare") {
        reliability = PriceReliability::Low;
    }

    let preliminary_verdict = V3PriceVerdict {
        fair_div,
        fast_div,
        as_is_ml_div,
        projected_ml_div,
        ml_estimate: chosen_ml,
        live_comps: None,
        source,
        reliability,
        projected_es,
        observed_es,
        unfinished_finish_note,
        liquidity_factor: chosen_liq.0,
        liquidity_note: chosen_liq.1,
        comp_bracket: chosen_bracket,
        dominance_note: None,
        elapsed_ms: t0.elapsed().as_millis() as u64,
    };

    let ask_staleness_slope = local_model.ask_staleness_slope;
    Ok(StageAPriceResult {
        parsed,
        is_unique: false,
        preliminary_verdict,
        proj_text: proj_text_opt,
        proj_parsed: proj_parsed_opt,
        finish_cost_div,
        ask_staleness_slope,
        local_model: Some(local_model),
        overrides: Some(overrides),
        normal_base_hit: None,
        started_at: t0,
    })
}

/// Apply Stage B live-comp reconciliation, online teacher observation (always on the projected
/// finished item when Stage B queried projected defences), and unfinished-item `finish_cost_div`
/// deduction.
#[allow(clippy::too_many_arguments)]
fn reconcile_and_observe_stage_b(
    req: &V3PriceRequest,
    parsed: &ParsedItem,
    preliminary_verdict: &mut V3PriceVerdict,
    proj_text: Option<&str>,
    proj_parsed: Option<&ParsedItem>,
    finish_cost_div: f64,
    ask_staleness_slope: f64,
    local_model: Option<&LocalFactorModel>,
    overrides: Option<&ModelOverridesFile>,
    live_comps: Option<LiveCompsResult>,
    started_at: Instant,
) {
    let eff_ml_div = preliminary_verdict
        .ml_estimate
        .as_ref()
        .map_or(0.0, |e| e.price_div);
    let eff_ml_low = preliminary_verdict
        .ml_estimate
        .as_ref()
        .map_or(0.0, |e| e.low_div);
    let eff_ml_high = preliminary_verdict
        .ml_estimate
        .as_ref()
        .map_or(0.0, |e| e.high_div);
    let eff_ml_conf = preliminary_verdict
        .ml_estimate
        .as_ref()
        .map_or(0, |e| e.confidence);

    let is_exceptional = is_exceptional_uncorrupted(parsed);
    let has_live_comps = live_comps.as_ref().is_some_and(|lc| lc.comp_count > 0);
    let stage_b_projected = proj_text.is_some() && proj_parsed.is_some();
    let was_local_model = preliminary_verdict.source == V3PriceSource::LocalModel;

    // When Stage B queried projected finished defences on an unfinished item, reconcile against
    // the projected finished ML prior so the reconciled anchor is on the same finished basis.
    let reconcile_ml_div = if has_live_comps && stage_b_projected {
        preliminary_verdict.projected_ml_div.unwrap_or(eff_ml_div)
    } else {
        eff_ml_div
    };
    let (raw_live_fair_div, raw_live_fast_div, mut source, mut reliability) = reconcile_v3_price(
        reconcile_ml_div,
        eff_ml_low,
        eff_ml_high,
        eff_ml_conf,
        live_comps.as_ref(),
        false,
    );
    let (live_fair_div, live_fast_div) = if let Some(ref lc) = live_comps
        && lc.comp_count > 0
    {
        let (liq_f, liq_note) = compute_live_comps_liquidity(lc, ask_staleness_slope);
        preliminary_verdict.liquidity_factor = liq_f;
        preliminary_verdict.liquidity_note = liq_note;

        // Live Trade2 Item-vs-Comp dominance reconciliation (`k82`): discount when fetched comps
        // are systematically stronger than the queried item, or mark up when comps are weaker.
        let mut dom_factor = 1.0_f64;
        if let Some(lm) = local_model {
            let empty_ov = ModelOverridesFile::default();
            let eff_ov = overrides.unwrap_or(&empty_ov);
            let (cmp_parsed, cmp_text) = match (proj_parsed, proj_text) {
                (Some(pp), Some(pt)) if stage_b_projected => (pp, pt),
                _ => (parsed, req.item_text.as_str()),
            };
            if let Some(dom) = compute_live_comps_dominance(
                cmp_parsed,
                cmp_text,
                lc,
                lm,
                eff_ov,
                req.ex_per_div,
            ) {
                dom_factor = dom.adjustment_factor;
                preliminary_verdict.dominance_note = dom.note;
            }
        }

        let total_adj = liq_f * dom_factor;
        if (total_adj - 1.0).abs() > 0.005 && raw_live_fair_div > 0.0 {
            let adj_fair = round_4dp((raw_live_fair_div * total_adj).max(0.01));
            let adj_fast = round_4dp((raw_live_fast_div * total_adj).max(0.01)).min(adj_fair);
            (adj_fair, adj_fast)
        } else {
            (raw_live_fair_div, raw_live_fast_div)
        }
    } else {
        (raw_live_fair_div, raw_live_fast_div)
    };
    if was_local_model
        && (source == V3PriceSource::MlPrior
            || (is_exceptional && source == V3PriceSource::Vendor))
    {
        source = V3PriceSource::LocalModel;
    } else if is_exceptional && source == V3PriceSource::Vendor {
        source = V3PriceSource::MlPrior;
    }
    if is_exceptional && !has_live_comps && !parsed.rarity.eq_ignore_ascii_case("Rare") {
        reliability = PriceReliability::Low;
    }

    // Online teacher update from fresh high/moderate-reliability live Trade2 comps.
    // Whenever Stage B queried projected finished defences, teach `LocalFactorModel` on the
    // projected finished `(proj_text, proj_parsed)` with the pre-deduction finished `live_fair_div`
    // so unfinished items never corrupt finished-item weights.
    if let Some(ref lc) = live_comps
        && !lc.from_cache
        && !lc.stale
        && lc.comp_count >= 4
        && lc.reliability != PriceReliability::Low
        && live_fair_div.is_finite()
        && live_fair_div > 0.0
    {
        let (obs_text, obs_parsed) = match (proj_text, proj_parsed) {
            (Some(pt), Some(pp)) => (pt, pp),
            _ => (req.item_text.as_str(), parsed),
        };
        let epd = if req.ex_per_div.is_finite() && req.ex_per_div > 0.0 {
            req.ex_per_div
        } else {
            250.0
        };
        let live_fair_ex = live_fair_div * epd;
        let now_s = now_epoch_secs();
        let overrides = load_model_overrides_cached_arc(&req.league_dir);
        let mut prior_pred_ex = 0.0f64;
        let mut prior_conf = 0u32;
        let mut observed_live = false;
        if let Err(err) =
            update_local_factor_model_locked(&req.league_dir, &req.league, |model| {
                let prior = model.predict_item_local_fast(
                    &overrides,
                    &obs_parsed.slot_key,
                    &obs_parsed.base_type,
                    obs_text,
                    obs_parsed,
                    epd,
                );
                prior_pred_ex = prior.price_ex;
                prior_conf = prior.confidence;
                observed_live = model.observe_live_comps(
                    &overrides,
                    &obs_parsed.slot_key,
                    &obs_parsed.base_type,
                    obs_text,
                    obs_parsed,
                    live_fair_ex,
                    lc.reliability,
                    lc.comp_count,
                    now_s,
                );
                observed_live
            })
        {
            eprintln!(
                "[poe2-merchant] warning: failed to save Stage B live comps model update: {err}"
            );
        }
        if observed_live {
            let norm_hash = hash_item_text(&normalize_ctrl_alt_c_for_poe2price(obs_text));
            let item_title = if obs_parsed.name.trim().is_empty() {
                obs_parsed.base_type.clone()
            } else {
                format!("{}, {}", obs_parsed.name.trim(), obs_parsed.base_type.trim())
            };
            let mod_keys: Vec<String> = extract_model_features(obs_text, obs_parsed)
                .into_iter()
                .filter(|(k, _)| !crate::gbdt::is_gbdt_structural_feature(k))
                .map(|(k, _)| k)
                .collect();
            if let Err(err) = append_model_observation(
                &req.league_dir,
                &ModelObservationRecord {
                    timestamp_utc: Utc::now().format("%Y-%m-%dT%H:%M:%SZ").to_string(),
                    item_hash: norm_hash,
                    slot_key: obs_parsed.slot_key.clone(),
                    base_type: obs_parsed.base_type.clone(),
                    item_name: item_title,
                    local_pred_ex: (prior_pred_ex > 0.0).then_some(prior_pred_ex),
                    local_conf: prior_conf,
                    poe2price_ex: (!was_local_model)
                        .then(|| preliminary_verdict.ml_estimate.as_ref().map(|e| e.price_ex))
                        .flatten(),
                    live_comps_fair_ex: Some(live_fair_ex),
                    live_comps_count: lc.comp_count,
                    mod_keys,
                },
            ) {
                eprintln!(
                    "[poe2-merchant] warning: failed to append Stage B model observation: {err}"
                );
            }
        }
    }

    // Deduct finishing cost from Stage B's unfinished-item verdict (Stage B queried projected
    // Q20 + Greater Iron Rune finished defences; Stage A already deducted finish_cost_div when
    // no live comps were used).
    let (fair_div, fast_div) =
        if has_live_comps && stage_b_projected && finish_cost_div > 0.0 && live_fair_div > 0.0 {
            let net_fair = round_4dp((live_fair_div - finish_cost_div).max(0.01));
            let net_fast = round_4dp((live_fast_div - finish_cost_div).max(0.01)).min(net_fair);
            (net_fair, net_fast)
        } else {
            (live_fair_div, live_fast_div)
        };

    preliminary_verdict.fair_div = fair_div;
    preliminary_verdict.fast_div = fast_div;
    preliminary_verdict.live_comps = live_comps;
    preliminary_verdict.source = source;
    preliminary_verdict.reliability = reliability;
    preliminary_verdict.elapsed_ms = started_at.elapsed().as_millis() as u64;
}

/// Complete Stage B of the V3 Unified Live Pricer: run gated live Trade2 comp lookup
/// (`fetch_live_comps_auto` for Rares/Magics/Normals or `fetch_unique_high_roll_comps` for
/// Uniques) and reconcile with the Stage A ML estimate into the final [`V3PriceVerdict`].
pub fn finish_stage_b_live_comps(
    req: &V3PriceRequest,
    stage_a: StageAPriceResult,
) -> Result<V3PriceVerdict> {
    let StageAPriceResult {
        parsed,
        is_unique,
        mut preliminary_verdict,
        proj_text,
        proj_parsed,
        finish_cost_div,
        ask_staleness_slope,
        local_model,
        overrides,
        normal_base_hit,
        started_at,
    } = stage_a;

    if is_unique {
        let live_comps = if req.allow_live_comps {
            if req.offline {
                lookup_cached_unique_high_roll_comps(&req.item_text, &req.league, &req.league_dir)
            } else {
                fetch_unique_high_roll_comps(
                    &req.item_text,
                    &req.league,
                    &req.league_dir,
                    req.chaos_per_div,
                    req.ex_per_div,
                    req.no_cache,
                    req.poesessid.as_deref(),
                )
                .ok()
            }
        } else if !req.no_cache && live_comps_cache_path(&req.league_dir).is_file() {
            // Instant (<1ms) disk-cache reuse with ZERO Trade2 network calls when live fetch is deferred
            lookup_cached_unique_high_roll_comps(&req.item_text, &req.league, &req.league_dir)
        } else {
            None
        };
        let has_live_unique = live_comps.as_ref().is_some_and(|lc| lc.comp_count > 0);
        if has_live_unique {
            let ml_est = preliminary_verdict.ml_estimate.as_ref();
            let as_is_ml_div = ml_est.map_or(0.0, |e| e.price_div);
            let ml_low = ml_est.map_or(0.0, |e| e.low_div);
            let ml_high = ml_est.map_or(0.0, |e| e.high_div);
            let ml_conf = ml_est.map_or(0, |e| e.confidence);
            let (raw_fair_div, raw_fast_div, source, reliability) = reconcile_v3_price(
                as_is_ml_div,
                ml_low,
                ml_high,
                ml_conf,
                live_comps.as_ref(),
                true,
            );
            let (fair_div, fast_div) = if let Some(ref lc) = live_comps
                && lc.comp_count > 0
            {
                let (liq_f, liq_note) = compute_live_comps_liquidity(lc, ask_staleness_slope);
                preliminary_verdict.liquidity_factor = liq_f;
                preliminary_verdict.liquidity_note = liq_note;
                if liq_f < 0.995 && raw_fair_div > 0.0 {
                    let adj_fair = round_4dp((raw_fair_div * liq_f).max(0.01));
                    let adj_fast = round_4dp((raw_fast_div * liq_f).max(0.01)).min(adj_fair);
                    (adj_fair, adj_fast)
                } else {
                    (raw_fair_div, raw_fast_div)
                }
            } else {
                (raw_fair_div, raw_fast_div)
            };

            preliminary_verdict.fair_div = fair_div;
            preliminary_verdict.fast_div = fast_div;
            preliminary_verdict.live_comps = live_comps;
            preliminary_verdict.source = source;
            preliminary_verdict.reliability = reliability;
        } else if preliminary_verdict.source != V3PriceSource::PoeNinjaUnique {
            preliminary_verdict.fair_div = 0.0;
            preliminary_verdict.fast_div = 0.0;
            preliminary_verdict.live_comps = live_comps;
            preliminary_verdict.source = V3PriceSource::Unavailable;
            preliminary_verdict.reliability = PriceReliability::Low;
        } else {
            preliminary_verdict.live_comps = live_comps;
        }
        preliminary_verdict.elapsed_ms = started_at.elapsed().as_millis() as u64;
        return Ok(preliminary_verdict);
    }

    let eff_ml_div = preliminary_verdict
        .ml_estimate
        .as_ref()
        .map_or(0.0, |e| e.price_div);
    let eff_ml_conf = preliminary_verdict
        .ml_estimate
        .as_ref()
        .map_or(0, |e| e.confidence);

    // Stage B: Gated Live Trade2 Comps (with 2-step auto-relaxation).
    // When `allow_live_comps == false` (instant Ctrl+C mode), still reuse any fresh on-disk
    // `live_comps_cache.json` entry in <1ms with ZERO Trade2 network calls!
    // When a fresh, high-confidence `normal_base_prices.json` floor already priced this Normal
    // crafting base (`!stale && conf >= 80 && !no_cache`), avoid redundant Trade2 searches unless
    // confidence still sits below `req.min_confidence`.
    let conf_trigger = req.allow_live_comps && eff_ml_conf < u32::from(req.min_confidence);
    let fresh_normal_floor = normal_base_hit
        .as_ref()
        .is_some_and(|h| !h.stale && h.confidence >= 80 && !req.no_cache);
    let model_ref = local_model.as_deref();
    let overrides_ref = overrides.as_deref();
    let live_comps = if conf_trigger
        || (!fresh_normal_floor && should_auto_fetch_live_comps(&parsed, eff_ml_div, eff_ml_conf))
    {
        let cache_path = live_comps_cache_path(&req.league_dir);
        if req.allow_live_comps {
            let mut lc_input = live_comp_input_from_parsed(&parsed, &req.league);
            if let Some(ref est) = preliminary_verdict.ml_estimate {
                lc_input.mod_factors = est.as_factor_pairs();
            }
            if req.offline {
                let now_s = now_epoch_secs();
                let tight =
                    build_live_comp_query_with_model(&lc_input, model_ref, overrides_ref, false);
                lookup_cached_live_comps(
                    &cache_path,
                    &tight.query_hash,
                    now_s,
                    LIVE_COMPS_CACHE_TTL_SECS,
                )
                .or_else(|| {
                    let relaxed = build_live_comp_query_with_model(
                        &lc_input,
                        model_ref,
                        overrides_ref,
                        true,
                    );
                    lookup_cached_live_comps(
                        &cache_path,
                        &relaxed.query_hash,
                        now_s,
                        LIVE_COMPS_CACHE_TTL_SECS,
                    )
                })
            } else {
                fetch_live_comps_auto_with_model(
                    &lc_input,
                    model_ref,
                    overrides_ref,
                    &req.league_dir,
                    req.chaos_per_div,
                    req.ex_per_div,
                    req.no_cache,
                    req.poesessid.as_deref(),
                )
                .ok()
            }
        } else if !req.no_cache && cache_path.is_file() {
            let mut lc_input = live_comp_input_from_parsed(&parsed, &req.league);
            if let Some(ref est) = preliminary_verdict.ml_estimate {
                lc_input.mod_factors = est.as_factor_pairs();
            }
            let now_s = now_epoch_secs();
            let tight =
                build_live_comp_query_with_model(&lc_input, model_ref, overrides_ref, false);
            lookup_cached_live_comps(
                &cache_path,
                &tight.query_hash,
                now_s,
                LIVE_COMPS_CACHE_TTL_SECS,
            )
            .or_else(|| {
                let relaxed =
                    build_live_comp_query_with_model(&lc_input, model_ref, overrides_ref, true);
                lookup_cached_live_comps(
                    &cache_path,
                    &relaxed.query_hash,
                    now_s,
                    LIVE_COMPS_CACHE_TTL_SECS,
                )
            })
        } else {
            None
        }
    } else {
        None
    };

    if normal_base_hit.is_some() && !live_comps.as_ref().is_some_and(|lc| lc.comp_count > 0) {
        preliminary_verdict.live_comps = live_comps;
        preliminary_verdict.elapsed_ms = started_at.elapsed().as_millis() as u64;
        return Ok(preliminary_verdict);
    }

    reconcile_and_observe_stage_b(
        req,
        &parsed,
        &mut preliminary_verdict,
        proj_text.as_deref(),
        proj_parsed.as_ref(),
        finish_cost_div,
        ask_staleness_slope,
        model_ref,
        overrides_ref,
        live_comps,
        started_at,
    );
    Ok(preliminary_verdict)
}

/// Run the V3 Unified Live Pricer end-to-end on a raw PoE2 clipboard item.
///
/// - **Uniques**: analyzes explicit roll percentiles via [`analyze_unique_rolls`] and fetches
///   roll-filtered live Trade2 comps via [`fetch_unique_high_roll_comps`] (or `<1ms` disk cache when
///   offline).
/// - **Rares / Magics / Normals**:
///   1. Stage A runs normalized `poe2price -m` (and projected `Q20 + Greater Iron Rune` `poe2price -m`
///      when unfinished, picking `max(as_is, projected - finish_cost)`).
///   2. Stage B runs gated 2-step auto-relaxing [`fetch_live_comps_auto`] using Stage A's mod
///      multipliers whenever `req.allow_live_comps && should_auto_fetch_live_comps(...)`.
///   3. Reconciles via [`reconcile_v3_price`] into a crisp [`V3PriceVerdict`].
pub fn price_item_v3(req: &V3PriceRequest) -> Result<V3PriceVerdict> {
    let stage_a = stage_a_price_item_v3(req)?;
    finish_stage_b_live_comps(req, stage_a)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::local_model::{LocalFactorModel, ModelOverridesFile, save_local_factor_model_atomic};
    use crate::live_comps::{
        LIVE_COMPS_SCHEMA_VERSION, save_cached_live_comps_atomic, unique_high_roll_query_hash,
    };
    use crate::poe2price::Poe2PriceModFactor;
    use poe2_craft_solver::ParsedMod;
    use std::fs;
    use std::sync::atomic::{AtomicU64, Ordering};

    static TMP_SEQ: AtomicU64 = AtomicU64::new(0);

    struct TestDir(PathBuf);
    impl TestDir {
        fn new(label: &str) -> Self {
            let n = TMP_SEQ.fetch_add(1, Ordering::Relaxed);
            let p = std::env::temp_dir().join(format!(
                "poe2-v3-pricer-{label}-{}-{n}",
                std::process::id()
            ));
            let _ = fs::remove_dir_all(&p);
            fs::create_dir_all(&p).unwrap();
            Self(p)
        }
    }
    impl Drop for TestDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn auto_fetch_gating_skips_vendor_trash_and_enables_chase_or_uncertain_items() {
        // Clear vendor trash: plain base, 1S, Q0, not fractured, no +3 skill, ML 0.04d conf 82 -> false
        let plain_trash = ParsedItem {
            slot_key: "Ring".into(),
            base_type: "Iron Ring".into(),
            sockets: 0,
            quality: 0,
            fractured_item: false,
            ..Default::default()
        };
        assert!(!should_auto_fetch_live_comps(&plain_trash, 0.04, 82));
        assert!(!should_auto_fetch_live_comps(&plain_trash, 0.49, 60));

        // ML >= 0.50d -> true
        assert!(should_auto_fetch_live_comps(&plain_trash, 0.50, 85));
        // ML conf < 60 -> true
        assert!(should_auto_fetch_live_comps(&plain_trash, 0.05, 59));

        // 2S base -> true even with low ML & high conf
        let mut two_sock = plain_trash.clone();
        two_sock.sockets = 2;
        assert!(should_auto_fetch_live_comps(&two_sock, 0.10, 90));

        // Q34+ catalyzed item -> true
        let mut q34 = plain_trash.clone();
        q34.quality = 34;
        assert!(should_auto_fetch_live_comps(&q34, 0.10, 90));

        // Fractured item -> true
        let mut frac = plain_trash.clone();
        frac.fractured_item = true;
        assert!(should_auto_fetch_live_comps(&frac, 0.10, 90));

        // Chase implicit bases -> true
        for base in [
            "Unset Ring",
            "Breach Ring",
            "Solar Amulet",
            "Gold Amulet",
            "Gold Ring",
            "Amethyst Ring",
            "Mnemonic Ring",
        ] {
            let mut chase = plain_trash.clone();
            chase.base_type = base.into();
            assert!(
                should_auto_fetch_live_comps(&chase, 0.05, 92),
                "chase base '{base}' must trigger live comps"
            );
        }

        // +3/+4 skill mod -> true
        let mut plus_skill = plain_trash.clone();
        plus_skill.mods.push(ParsedMod {
            side: "suffix".into(),
            text: "+3 to Level of all Minion Skills".into(),
            ..Default::default()
        });
        assert!(should_auto_fetch_live_comps(&plus_skill, 0.05, 92));
    }

    #[test]
    fn reconcile_v3_price_anchors_high_reliability_blends_sparse_and_falls_back_offline() {
        // 1. High-reliability live comps (>= 4 listings, High): wild 120d ML outlier must NOT override ~10d Trade2!
        let high_lc = LiveCompsResult {
            comp_count: 9,
            floor_div: Some(8.5),
            q25_div: Some(9.5),
            median_div: Some(11.0),
            q75_div: Some(13.0),
            reliability: PriceReliability::High,
            ..Default::default()
        };
        let (fair, fast, src, rel) =
            reconcile_v3_price(120.0, 50.0, 200.0, 80, Some(&high_lc), false);
        assert_eq!(src, V3PriceSource::LiveCompsAndMl);
        assert_eq!(rel, PriceReliability::High);
        // 0.60 * 9.5 + 0.40 * 11.0 = 10.1d
        assert!((fair - 10.1).abs() < 1e-4, "expected 10.1d, got {fair}");
        // q25.min(floor * 1.15) = 9.5.min(9.775) = 9.5d
        assert!((fast - 9.5).abs() < 1e-4, "expected 9.5d, got {fast}");

        // 2. Sparse 2-comp Low reliability: log-blend 0.55 * live + 0.45 * ml, clamped cleanly
        let sparse_lc = LiveCompsResult {
            comp_count: 2,
            floor_div: Some(10.0),
            q25_div: Some(10.5),
            median_div: Some(12.0),
            q75_div: Some(13.5),
            reliability: PriceReliability::Low,
            ..Default::default()
        };
        let (fair_sp, fast_sp, src_sp, rel_sp) =
            reconcile_v3_price(20.0, 8.0, 35.0, 40, Some(&sparse_lc), false);
        assert_eq!(src_sp, V3PriceSource::LiveCompsAndMl);
        assert_eq!(rel_sp, PriceReliability::Low);
        let expected_blend = (0.55 * 12.0f64.ln() + 0.45 * 20.0f64.ln()).exp();
        assert!(
            (fair_sp - expected_blend).abs() < 0.01,
            "expected log-blend ~{expected_blend:.3}d, got {fair_sp}"
        );
        assert!(fast_sp > 0.0 && fast_sp <= fair_sp);

        // Extreme ML outlier (500d) on sparse 2-comp (10..13.5d) gets clamped to sane live ceiling (<= 1.8 * 13.5 = 24.3d)
        let (fair_clamped, _, _, _) =
            reconcile_v3_price(500.0, 200.0, 900.0, 20, Some(&sparse_lc), false);
        assert!(
            fair_clamped <= 24.31,
            "sparse blend must clamp wild ML outliers, got {fair_clamped}"
        );

        // 3. Offline ML fallback (no live comps)
        let (fair_off, fast_off, src_off, rel_off) =
            reconcile_v3_price(6.0, 4.0, 9.0, 78, None, false);
        assert_eq!(src_off, V3PriceSource::MlPrior);
        assert_eq!(rel_off, PriceReliability::Moderate);
        assert!((fair_off - 6.0).abs() < 1e-4);
        assert!((fast_off - 4.68).abs() < 1e-4);

        // 4. Clear vendor trash offline (< 0.08d, conf >= 60) -> Vendor
        let (fair_v, _, src_v, _) = reconcile_v3_price(0.03, 0.02, 0.05, 80, None, false);
        assert_eq!(src_v, V3PriceSource::Vendor);
        assert!((fair_v - 0.03).abs() < 1e-4);

        // 5. Unique with live comps -> LiveUnique
        let (fair_u, _, src_u, _) =
            reconcile_v3_price(2.0, 1.0, 4.0, 70, Some(&high_lc), true);
        assert_eq!(src_u, V3PriceSource::LiveUnique);
        assert!((fair_u - 10.1).abs() < 1e-4);

        // 6. Missing/rate-limited ML (`0.0`) with no live comps -> Unavailable (NEVER Vendor!)
        let (fair_unavail, fast_unavail, src_unavail, rel_unavail) =
            reconcile_v3_price(0.0, 0.0, 0.0, 0, None, false);
        assert_eq!(src_unavail, V3PriceSource::Unavailable);
        assert_eq!(rel_unavail, PriceReliability::Low);
        assert!((fair_unavail - 0.0).abs() < 1e-6);
        assert!((fast_unavail - 0.0).abs() < 1e-6);
    }

    #[test]
    fn price_item_v3_projects_unfinished_armour_and_uses_cached_live_comps_offline() {
        let dir = TestDir::new("e2e-offline");
        let league = "Conquerors of Wraeclast";
        let phoenix = "\
Item Class: Gloves
Rarity: Rare
Phoenix Clutches
Sirenscale Gloves
--------
Energy Shield: 170 (augmented)
--------
Sockets: S S
--------
Item Level: 82
--------
+81 to maximum Energy Shield
25% increased Energy Shield
+38% to Fire Resistance";

        let pdb = Poe2Db::default();
        let parsed = parse_poe2_item(phoenix, &pdb).expect("parse Phoenix Clutches");
        let proj_text = project_unfinished_defences_for_poe2price(phoenix, &parsed)
            .expect("unfinished Q0 2S must project");

        // Train native LocalFactorModel on Gloves (INT) so 170 ES (~1.2d) projects to ~264 ES (~8.5d)
        let now_s = now_epoch_secs();
        let mut model = LocalFactorModel::new(league);
        let train_est = |price_div: f64, es: f64, es_f: f64| Poe2PriceEstimate {
            price_ex: price_div * 250.0,
            price_div,
            confidence: 78,
            mod_factors: vec![
                Poe2PriceModFactor {
                    factor: es_f,
                    text: format!("Energy Shield: {es}"),
                },
                Poe2PriceModFactor {
                    factor: 2.4,
                    text: "+38% to Fire Resistance".into(),
                },
            ],
            ..Default::default()
        };
        for i in 0..5u64 {
            model.observe_poe2price(
                &parsed.slot_key,
                &parsed.base_type,
                &train_est(1.2, 170.0, 1.0),
                now_s.saturating_sub(300) + i * 10,
            );
            model.observe_poe2price(
                &parsed.slot_key,
                &parsed.base_type,
                &train_est(8.5, 264.0, 7.0),
                now_s.saturating_sub(200) + i * 10,
            );
        }
        save_local_factor_model_atomic(&dir.0, &model).unwrap();

        // Seed cached live comps matching the projected input + native ML mod factors
        let mut lc_inp = live_comp_input_from_parsed(&parsed, league);
        let proj_parsed = parse_poe2_item(&proj_text, &pdb).expect("parse projected Phoenix");
        let local_proj_factors = model
            .predict_item_local(
                &ModelOverridesFile::default(),
                &parsed.slot_key,
                &parsed.base_type,
                &proj_text,
                &proj_parsed,
                250.0,
            )
            .to_poe2price_estimate(league, "h", "Phoenix Clutches", 250.0)
            .as_factor_pairs();
        lc_inp.mod_factors = local_proj_factors;
        let built = build_live_comp_search_query(&lc_inp);
        let lc_cache = live_comps_cache_path(&dir.0);
        save_cached_live_comps_atomic(
            &lc_cache,
            &LiveCompsResult {
                schema_version: LIVE_COMPS_SCHEMA_VERSION,
                league: league.into(),
                slot_key: parsed.slot_key.clone(),
                query_hash: built.query_hash.clone(),
                fetched_at_epoch_s: now_s,
                comp_count: 8,
                floor_div: Some(7.5),
                q25_div: Some(8.0),
                median_div: Some(9.0),
                q75_div: Some(10.5),
                reliability: PriceReliability::High,
                ..Default::default()
            },
        )
        .unwrap();

        let mut req = V3PriceRequest::new(phoenix, league, dir.0.clone(), 25.0, 250.0);
        req.offline = true;
        req.finishing_cost_div = Some(0.10);
        let verdict = price_item_v3(&req).expect("v3 price verdict");

        assert_eq!(verdict.source, V3PriceSource::LiveCompsAndMl);
        assert_eq!(verdict.reliability, PriceReliability::High);
        assert_eq!(verdict.observed_es, Some(170));
        assert!(verdict.projected_es.unwrap_or(0) > 250);
        assert!(
            verdict.as_is_ml_div > 0.5 && verdict.as_is_ml_div < 3.0,
            "expected as-is local ML ~1.2d, got {}",
            verdict.as_is_ml_div
        );
        let proj_div = verdict.projected_ml_div.expect("projected_ml_div");
        assert!(
            proj_div > verdict.as_is_ml_div * 3.0,
            "projected ES ML ({proj_div}) must exceed as-is ({}) by >3x",
            verdict.as_is_ml_div
        );
        assert!(verdict.unfinished_finish_note.is_some());
        // Live comps High anchor: 0.60 * 8.0 + 0.40 * 9.0 = 8.4d finished, minus 0.10d finish cost = 8.3d / 7.9d
        assert!((verdict.fair_div - 8.3).abs() < 1e-4, "got {}", verdict.fair_div);
        assert!((verdict.fast_div - 7.9).abs() < 1e-4, "got {}", verdict.fast_div);

        // Unique offline cached path
        let ingenuity = "\
Item Class: Belts
Rarity: Unique
Ingenuity
Utility Belt
--------
Item Level: 82
--------
78(40-80)% increased bonuses gained from Equipped Rings";
        let (uhash, _, _) = unique_high_roll_query_hash(ingenuity, league).unwrap();
        save_cached_live_comps_atomic(
            &lc_cache,
            &LiveCompsResult {
                schema_version: LIVE_COMPS_SCHEMA_VERSION,
                league: league.into(),
                slot_key: "Unique".into(),
                query_hash: uhash,
                fetched_at_epoch_s: now_s,
                comp_count: 9,
                floor_div: Some(14.0),
                q25_div: Some(15.0),
                median_div: Some(16.0),
                q75_div: Some(18.0),
                reliability: PriceReliability::High,
                ..Default::default()
            },
        )
        .unwrap();
        let mut ureq = V3PriceRequest::new(ingenuity, league, dir.0.clone(), 25.0, 250.0);
        ureq.offline = true;
        let uverdict = price_item_v3(&ureq).expect("unique v3 verdict");
        assert_eq!(uverdict.source, V3PriceSource::LiveUnique);
        assert!((uverdict.fair_div - 15.4).abs() < 1e-4);
    }

    #[test]
    fn confidence_gate_routes_confident_sub_5d_to_local_model_and_chase_or_unseen_to_backup() {
        use crate::local_model::LocalFactorModel;

        let dir = TestDir::new("local-model-gate");
        let league = "Conquerors of Wraeclast";
        let ring_text = "\
Item Class: Rings
Rarity: Rare
Storm Loop
Sapphire Ring
--------
Item Level: 82
--------
+25% to Cold Resistance (implicit)
--------
+80 to maximum Life
+35% to Fire Resistance
+30% to Lightning Resistance";

        let pdb = Poe2Db::default();
        let parsed = parse_poe2_item(ring_text, &pdb).expect("parse Sapphire Ring");

        // Train local model on 6 consistent observations (~1.5d = 375 ex)
        let mut model = LocalFactorModel::new(league);
        let t0 = now_epoch_secs().saturating_sub(300);
        let train_est = |price_ex: f64| Poe2PriceEstimate {
            price_ex,
            price_div: price_ex / 250.0,
            confidence: 82,
            mod_factors: vec![
                Poe2PriceModFactor {
                    factor: 1.5,
                    text: "+25% to Cold Resistance".into(),
                },
                Poe2PriceModFactor {
                    factor: 2.0,
                    text: "+80 to maximum Life".into(),
                },
                Poe2PriceModFactor {
                    factor: 1.8,
                    text: "+35% to Fire Resistance".into(),
                },
                Poe2PriceModFactor {
                    factor: 1.6,
                    text: "+30% to Lightning Resistance".into(),
                },
            ],
            ..Default::default()
        };
        for i in 0..6u64 {
            model.observe_poe2price(&parsed.slot_key, &parsed.base_type, &train_est(375.0), t0 + i * 10);
        }
        save_local_factor_model_atomic(&dir.0, &model).unwrap();

        // Point poe2price_bin to a non-existent binary -> ANY subprocess attempt would fail!
        let missing_bin = dir.0.join("missing-poe2price.exe");
        let mut req = V3PriceRequest::new(ring_text, league, dir.0.clone(), 25.0, 250.0);
        req.allow_live_comps = false;
        req.poe2price_bin = Some(missing_bin.clone());

        // 1. Confident (<5d) item hits LocalModel in <2ms with 0 subprocess calls
        let v_fast = price_item_v3(&req).expect("fast local verdict");
        assert_eq!(v_fast.source, V3PriceSource::LocalModel);
        assert!(v_fast.fair_div > 1.0 && v_fast.fair_div < 2.2, "got {}", v_fast.fair_div);
        assert!(v_fast.ml_estimate.is_some());
        assert!(!v_fast.ml_estimate.as_ref().unwrap().mod_factors.is_empty());

        // 2. Unseen chase mod lowers confidence, and when poe2price backup is unavailable
        //    we gracefully keep the LocalModel estimate (so HUD/advisor never shows Unavailable)
        //    while flagging lower confidence for Stage B live-comp escalation.
        let unseen_ring = "\
Item Class: Rings
Rarity: Rare
Chaos Loop
Sapphire Ring
--------
Item Level: 82
--------
+25% to Cold Resistance (implicit)
--------
+80 to maximum Life
+25% to Chaos Resistance
Minions have 20% increased Critical Hit Chance";
        let mut req_unseen = V3PriceRequest::new(unseen_ring, league, dir.0.clone(), 25.0, 250.0);
        req_unseen.allow_live_comps = false;
        req_unseen.poe2price_bin = Some(missing_bin.clone());
        let v_unseen = price_item_v3(&req_unseen).expect("unseen fallback verdict");
        assert_eq!(v_unseen.source, V3PriceSource::LocalModel);
        assert!(
            v_unseen.ml_estimate.as_ref().unwrap().confidence
                < v_fast.ml_estimate.as_ref().unwrap().confidence,
            "unseen chase mod must lower confidence"
        );

        // 3. High-value (>= 5d) item is served directly by our native LocalModel (no 5d cap!)
        let mut model_high = LocalFactorModel::new(league);
        for i in 0..6u64 {
            model_high.observe_poe2price(
                &parsed.slot_key,
                &parsed.base_type,
                &train_est(2000.0), // 8.0d
                t0 + 100 + i * 10,
            );
        }
        save_local_factor_model_atomic(&dir.0, &model_high).unwrap();
        let v_chase = price_item_v3(&req).expect("high-value native local verdict");
        assert_eq!(v_chase.source, V3PriceSource::LocalModel);
        assert!(v_chase.fair_div >= 5.0, "expected >= 5d native estimate, got {}", v_chase.fair_div);

        // 4. Completely untrained slot still returns Unavailable when poe2price & live comps are disabled
        let empty_model = LocalFactorModel::new(league);
        save_local_factor_model_atomic(&dir.0, &empty_model).unwrap();
        let v_untrained = price_item_v3(&req).expect("untrained verdict");
        assert_eq!(v_untrained.source, V3PriceSource::Unavailable);
    }

    #[test]
    fn stage_b_unfinished_deducts_finish_cost_and_observes_projected_finished_item() {
        let dir = TestDir::new("stage-b-proj-observe");
        let league = "Conquerors of Wraeclast";
        let phoenix = "\
Item Class: Gloves
Rarity: Rare
Phoenix Clutches
Sirenscale Gloves
--------
Energy Shield: 170 (augmented)
--------
Sockets: S S
--------
Item Level: 82
--------
+81 to maximum Energy Shield
25% increased Energy Shield
+38% to Fire Resistance";

        let pdb = Poe2Db::default();
        let parsed = parse_poe2_item(phoenix, &pdb).expect("parse Phoenix Clutches");
        let proj_text = project_unfinished_defences_for_poe2price(phoenix, &parsed)
            .expect("unfinished Q0 2S must project");
        let now_s = now_epoch_secs();

        // Seed LocalFactorModel on Gloves (INT) so Stage A runs cleanly and observe_live_comps accepts updates
        let mut model = LocalFactorModel::new(league);
        let train_est = |price_div: f64, es: f64, es_f: f64| Poe2PriceEstimate {
            price_ex: price_div * 250.0,
            price_div,
            confidence: 78,
            mod_factors: vec![
                Poe2PriceModFactor {
                    factor: es_f,
                    text: format!("Energy Shield: {es}"),
                },
                Poe2PriceModFactor {
                    factor: 2.0,
                    text: "+38% to Fire Resistance".into(),
                },
            ],
            ..Default::default()
        };
        for i in 0..5u64 {
            model.observe_poe2price(
                &parsed.slot_key,
                &parsed.base_type,
                &train_est(1.2, 170.0, 1.0),
                now_s.saturating_sub(300) + i * 10,
            );
            model.observe_poe2price(
                &parsed.slot_key,
                &parsed.base_type,
                &train_est(8.5, 264.0, 6.5),
                now_s.saturating_sub(200) + i * 10,
            );
        }
        save_local_factor_model_atomic(&dir.0, &model).unwrap();

        let mut req = V3PriceRequest::new(phoenix, league, dir.0.clone(), 25.0, 250.0);
        req.offline = true;
        req.finishing_cost_div = Some(0.25);

        let stage_a = stage_a_price_item_v3(&req).expect("stage A");
        let mut verdict = stage_a.preliminary_verdict.clone();
        // Fresh (from_cache: false) High live comps: finished fair = 0.60*8.5 + 0.40*9.5 = 8.9d, fast = 8.5d
        let fresh_lc = LiveCompsResult {
            schema_version: LIVE_COMPS_SCHEMA_VERSION,
            league: league.into(),
            slot_key: parsed.slot_key.clone(),
            fetched_at_epoch_s: now_s,
            from_cache: false,
            stale: false,
            comp_count: 8,
            floor_div: Some(8.0),
            q25_div: Some(8.5),
            median_div: Some(9.5),
            q75_div: Some(11.0),
            reliability: PriceReliability::High,
            ..Default::default()
        };
        reconcile_and_observe_stage_b(
            &req,
            &stage_a.parsed,
            &mut verdict,
            stage_a.proj_text.as_deref(),
            stage_a.proj_parsed.as_ref(),
            stage_a.finish_cost_div,
            stage_a.ask_staleness_slope,
            stage_a.local_model.as_deref(),
            stage_a.overrides.as_deref(),
            Some(fresh_lc.clone()),
            stage_a.started_at,
        );

        // Stage B unfinished verdict deducts finish_cost_div (0.25d): 8.9 - 0.25 = 8.65d, 8.5 - 0.25 = 8.25d
        assert!((verdict.fair_div - 8.65).abs() < 1e-4, "got {}", verdict.fair_div);
        assert!((verdict.fast_div - 8.25).abs() < 1e-4, "got {}", verdict.fast_div);

        // Verify observation log recorded the PROJECTED finished item hash & pre-deduction finished fair_ex (8.9 * 250)
        let obs_path = crate::paths::model_observations_path(&dir.0);
        let obs_raw = fs::read_to_string(&obs_path).expect("model observations written");
        let last_line = obs_raw.lines().last().expect("at least one observation");
        let obs_rec: ModelObservationRecord =
            serde_json::from_str(last_line).expect("parse observation record");
        let expected_proj_hash = hash_item_text(&normalize_ctrl_alt_c_for_poe2price(&proj_text));
        let unfinished_hash = hash_item_text(&normalize_ctrl_alt_c_for_poe2price(phoenix));
        assert_ne!(expected_proj_hash, unfinished_hash);
        assert_eq!(
            obs_rec.item_hash, expected_proj_hash,
            "Stage B teacher observation must record projected finished item, not unfinished item"
        );
        assert!(
            (obs_rec.live_comps_fair_ex.unwrap_or(0.0) - 8.9 * 250.0).abs() < 1e-3,
            "teacher target must be finished live fair_ex (8.9 * 250), got {:?}",
            obs_rec.live_comps_fair_ex
        );

        // Clamp check: if finish_cost_div exceeds finished live price, fair_div/fast_div clamp cleanly >= 0.01
        let mut clamp_verdict = stage_a.preliminary_verdict.clone();
        reconcile_and_observe_stage_b(
            &req,
            &stage_a.parsed,
            &mut clamp_verdict,
            stage_a.proj_text.as_deref(),
            stage_a.proj_parsed.as_ref(),
            20.0,
            stage_a.ask_staleness_slope,
            stage_a.local_model.as_deref(),
            stage_a.overrides.as_deref(),
            Some(LiveCompsResult {
                from_cache: true,
                ..fresh_lc
            }),
            stage_a.started_at,
        );
        assert!((clamp_verdict.fair_div - 0.01).abs() < 1e-6);
        assert!((clamp_verdict.fast_div - 0.01).abs() < 1e-6);
    }

    #[test]
    fn bottom_outlier_bait_does_not_collapse_fast_div_and_normal_2s_body_not_exceptional() {
        // 1. High-reliability comps with a stray 1ex (0.004d) price-fixer floor vs 8.0d q25:
        //    fast_div must anchor on q25 (8.0d), NEVER collapse to 0.004 * 1.15 = 0.0046d!
        let bait_high = LiveCompsResult {
            comp_count: 8,
            floor_div: Some(0.004),
            q25_div: Some(8.0),
            median_div: Some(9.0),
            q75_div: Some(10.5),
            reliability: PriceReliability::High,
            ..Default::default()
        };
        let (fair, fast, _, _) = reconcile_v3_price(8.5, 6.0, 11.0, 80, Some(&bait_high), false);
        assert!((fair - 8.4).abs() < 1e-4, "got {fair}");
        assert!(
            (fast - 8.0).abs() < 1e-4,
            "stray 1ex floor must not collapse fast_div, got {fast}"
        );

        // 2. Sparse comps with a stray 1ex floor: fast_div must anchor on q25/fair, not 0.0042d
        let bait_sparse = LiveCompsResult {
            comp_count: 3,
            floor_div: Some(0.004),
            q25_div: Some(5.0),
            median_div: Some(8.0),
            q75_div: Some(10.0),
            reliability: PriceReliability::Low,
            ..Default::default()
        };
        let (fair_sp, fast_sp, _, _) =
            reconcile_v3_price(8.0, 6.0, 10.0, 75, Some(&bait_sparse), false);
        assert!(
            fast_sp >= 4.5 && fast_sp <= fair_sp,
            "sparse stray 1ex floor must not collapse fast_div, got fast={fast_sp}, fair={fair_sp}"
        );

        // 3. Normal 2S Body Armour (normal_max_sockets == 2) must NOT be exceptional or trigger Stage B
        let normal_2s_body = ParsedItem {
            slot_key: "Body Armour (INT)".into(),
            base_type: "Vile Robe".into(),
            sockets: 2,
            corrupted: false,
            ..Default::default()
        };
        assert!(!is_exceptional_uncorrupted(&normal_2s_body));
        assert!(
            !should_auto_fetch_live_comps(&normal_2s_body, 0.10, 90),
            "normal 2S Body Armour must NOT over-trigger Stage B"
        );

        // 3S uncorrupted Body Armour IS exceptional and triggers Stage B
        let mut exc_3s_body = normal_2s_body.clone();
        exc_3s_body.sockets = 3;
        assert!(is_exceptional_uncorrupted(&exc_3s_body));
        assert!(should_auto_fetch_live_comps(&exc_3s_body, 0.10, 90));

        // Corrupted 2S Gloves are NOT exceptional uncorrupted bases
        let corr_2s_gloves = ParsedItem {
            slot_key: "Gloves (INT)".into(),
            base_type: "Sirenscale Gloves".into(),
            sockets: 2,
            corrupted: true,
            ..Default::default()
        };
        assert!(!is_exceptional_uncorrupted(&corr_2s_gloves));
        assert!(!should_auto_fetch_live_comps(&corr_2s_gloves, 0.10, 90));
    }

    #[test]
    fn jewel_with_percent_max_es_does_not_leak_projected_es_header() {
        let dir = TestDir::new("jewel-no-proj-es");
        let league = "Conquerors of Wraeclast";
        let jewel_txt = "\
Item Class: Jewels
Rarity: Rare
Soul Eye
Sapphire
--------
Item Level: 80
--------
16% increased maximum Energy Shield
14% increased Minion Damage
8% increased Cast Speed";
        let mut req = V3PriceRequest::new(jewel_txt, league, dir.0.clone(), 15.0, 380.0);
        req.offline = true;
        let verdict = price_item_v3(&req).expect("jewel v3 verdict");
        assert_eq!(
            verdict.observed_es, None,
            "Jewel must have observed_es=None"
        );
        assert_eq!(
            verdict.projected_es, None,
            "Jewel with % increased max ES must NOT leak projected_es as armour ES"
        );
    }

    #[test]
    fn k67_stale_live_comps_apply_liquidity_discount_and_surface_explainable_note() {
        let fresh_lc = LiveCompsResult {
            comp_count: 8,
            floor_div: Some(9.5),
            q25_div: Some(10.0),
            median_div: Some(11.0),
            q75_div: Some(12.5),
            median_age_hours: Some(4.5),
            reliability: PriceReliability::High,
            ..Default::default()
        };
        let (f_fresh, note_fresh) = compute_live_comps_liquidity(&fresh_lc, 0.12);
        assert!((f_fresh - 1.0).abs() < 1e-6, "fresh comps must stay 1.0x, got {f_fresh}");
        assert!(
            note_fresh.as_deref().is_some_and(|n| n.contains("Fresh live comps")),
            "got {note_fresh:?}"
        );

        let stale_lc = LiveCompsResult {
            median_age_hours: Some(120.0),
            q75_div: Some(25.0),
            ..fresh_lc
        };
        let (f_stale, note_stale) = compute_live_comps_liquidity(&stale_lc, 0.12);
        assert!(
            f_stale < 0.90 && f_stale > 0.70,
            "5-day unsold comps with beta=0.12 must discount cleanly, got {f_stale}"
        );
        assert!(
            note_stale
                .as_deref()
                .is_some_and(|n| n.contains("Stale live comps") && n.contains("spread")),
            "expected stale + spread liquidity_note, got {note_stale:?}"
        );
    }

    #[test]
    fn k82_live_comps_dominance_discounts_below_ceiling_and_marks_up_above_floor() {
        let mut model = LocalFactorModel::new("Conquerors of Wraeclast");
        let ov = ModelOverridesFile::default();
        let now_s = 1_750_100_000u64;
        let slot = model.slots.entry("Focus".into()).or_default();
        slot.base_ex_by_type.insert(
            crate::local_model::DEFAULT_BASE_TYPE_KEY.into(),
            crate::local_model::DecayedStat {
                value: 100.0,
                weight: 20.0,
                samples: 40,
                last_seen_epoch_s: now_s,
            },
        );
        let es_curve = slot.mods.entry("Energy Shield: #".into()).or_default();
        es_curve.observe(220.0, 0.20, 15.0, now_s);
        es_curve.observe(420.0, 1.80, 15.0, now_s);
        es_curve.total_samples = 30;
        let spell_curve = slot
            .mods
            .entry("+# to Level of all Spell Skills".into())
            .or_default();
        spell_curve.observe(1.0, 2.00, 15.0, now_s);
        spell_curve.total_samples = 30;

        // Weak queried Focus (220 ES, no +1 Spell)
        let weak_parsed = ParsedItem {
            name: "Grim Ward".into(),
            base_type: "Leyline Focus".into(),
            slot_key: "Focus".into(),
            rarity: "Rare".into(),
            ilvl: 81,
            energy_shield: 220,
            ..Default::default()
        };
        // Stronger live Trade2 comps (420 ES + +1 Spell, priced 20d)
        let strong_lc = LiveCompsResult {
            comp_count: 4,
            floor_div: Some(18.0),
            q25_div: Some(19.0),
            median_div: Some(21.0),
            q75_div: Some(23.0),
            median_age_hours: Some(2.0),
            reliability: PriceReliability::Moderate,
            listings: (0..4)
                .map(|i| crate::live_comps::LiveCompListing {
                    id: format!("c{i}"),
                    base_type: "Leyline Focus".into(),
                    ilvl: 82,
                    price_amount: 20.0,
                    price_currency: "divine".into(),
                    price_div: 20.0,
                    price_label: "20d".into(),
                    es: 420,
                    mods: vec!["+1 to Level of all Spell Skills".into()],
                    ..Default::default()
                })
                .collect(),
            ..Default::default()
        };

        let dom_ceil = compute_live_comps_dominance(&weak_parsed, "", &strong_lc, &model, &ov, 250.0)
            .expect("dominance computed for parsed live comps");
        assert_eq!(dom_ceil.live_ceiling, 4);
        assert!(dom_ceil.median_delta < -0.25, "expected negative delta, got {:?}", dom_ceil);
        assert!(
            dom_ceil.adjustment_factor < 0.70,
            "stronger live comps must discount below ceiling: {:?}",
            dom_ceil
        );
        assert!(
            dom_ceil
                .note
                .as_deref()
                .is_some_and(|n| n.contains("Live comps stronger than item -> discounted below ceiling")),
            "unexpected note: {:?}",
            dom_ceil.note
        );

        // Verify Stage B reconciliation applies the dominance discount and sets dominance_note
        let dir = TestDir::new("k82-dom");
        let req = V3PriceRequest::new("", "Conquerors of Wraeclast", dir.0.clone(), 25.0, 250.0);
        let mut verdict = V3PriceVerdict {
            source: V3PriceSource::LocalModel,
            ml_estimate: Some(Poe2PriceEstimate {
                price_div: 1.0,
                confidence: 80,
                ..Default::default()
            }),
            ..Default::default()
        };
        reconcile_and_observe_stage_b(
            &req,
            &weak_parsed,
            &mut verdict,
            None,
            None,
            0.0,
            0.0,
            Some(&model),
            Some(&ov),
            Some(LiveCompsResult {
                from_cache: true,
                ..strong_lc
            }),
            Instant::now(),
        );
        let unadjusted = 0.60 * 19.0 + 0.40 * 21.0; // 19.8d
        assert!(
            verdict.fair_div < unadjusted * 0.75,
            "Stage B must discount fair_div ({}) below unadjusted ceiling ({unadjusted})",
            verdict.fair_div
        );
        assert!(
            verdict
                .dominance_note
                .as_deref()
                .is_some_and(|n| n.contains("discounted below ceiling")),
            "verdict must surface dominance_note: {:?}",
            verdict.dominance_note
        );

        // Symmetric check: strong queried item vs weaker live comps -> marked up above floor
        let strong_parsed = ParsedItem {
            energy_shield: 420,
            mods: vec![poe2_craft_solver::ParsedMod {
                text: "+1 to Level of all Spell Skills".into(),
                ..Default::default()
            }],
            ..weak_parsed
        };
        let weak_lc = LiveCompsResult {
            comp_count: 4,
            listings: (0..4)
                .map(|i| crate::live_comps::LiveCompListing {
                    id: format!("w{i}"),
                    base_type: "Leyline Focus".into(),
                    ilvl: 81,
                    price_amount: 1.0,
                    price_currency: "divine".into(),
                    price_div: 1.0,
                    price_label: "1d".into(),
                    es: 220,
                    ..Default::default()
                })
                .collect(),
            ..Default::default()
        };
        let dom_floor = compute_live_comps_dominance(&strong_parsed, "", &weak_lc, &model, &ov, 250.0)
            .expect("dominance computed for floor comps");
        assert_eq!(dom_floor.live_floor, 4);
        assert!(dom_floor.median_delta > 0.25);
        assert!(dom_floor.adjustment_factor > 1.30);
        assert!(
            dom_floor
                .note
                .as_deref()
                .is_some_and(|n| n.contains("Live comps weaker than item -> marked up above floor")),
            "unexpected floor note: {:?}",
            dom_floor.note
        );
    }

    #[test]
    fn unique_prices_from_local_ninja_cache_and_falls_back_cleanly_when_missing() {
        let dir = TestDir::new("unique-ninja-floor");
        let league = "Conquerors of Wraeclast";
        let league_dir = dir.0.join("leagues").join("conquerors_of_wraeclast");
        let ninja_dir = dir.0.join("ninja").join("Conquerors_of_Wraeclast");
        fs::create_dir_all(&league_dir).unwrap();
        fs::create_dir_all(&ninja_dir).unwrap();

        let body = serde_json::json!({
            "core": { "primary": "divine", "rates": { "divine": 1.0, "chaos": 16.0, "exalted": 320.0 } },
            "lines": [
                {
                    "name": "Siegebreaker",
                    "baseType": "Ornate Belt",
                    "primaryValue": 0.0008,
                    "listingCount": 19178,
                    "corrupted": false
                },
                {
                    "name": "Headhunter",
                    "baseType": "Heavy Belt",
                    "primaryValue": 42.5,
                    "listingCount": 420,
                    "corrupted": false
                }
            ]
        });
        let cached = serde_json::json!({
            "fetched_at": "2026-12-30T21:00:00Z",
            "etag": null,
            "body": body.to_string()
        });
        fs::write(
            ninja_dir.join("UniqueAccessories.json"),
            serde_json::to_string(&cached).unwrap(),
        )
        .unwrap();

        let siegebreaker_txt = "\
Item Class: Belts
Rarity: Unique
Siegebreaker
Ornate Belt
--------
Item Level: 82
--------
+61(60-100) to maximum Life
+20(20-30) to Strength
Minions have 22(20-30)% increased maximum Life";

        let mut req = V3PriceRequest::new(siegebreaker_txt, league, league_dir.clone(), 16.0, 320.0);
        req.allow_live_comps = false;
        req.offline = true;
        let v = price_item_v3(&req).expect("Siegebreaker verdict");
        assert_eq!(v.source, V3PriceSource::PoeNinjaUnique);
        assert!((v.fair_div - 0.0008).abs() < 1e-6, "got {}", v.fair_div);
        assert_eq!(v.reliability, PriceReliability::High);
        assert!(v.calibrated_confidence() >= 80);

        // Missing Unique genuinely absent from local price book & live Trade2 comps -> Unavailable
        let missing_unique = "\
Item Class: Belts
Rarity: Unique
Unlisted Mystery Belt
Ornate Belt
--------
Item Level: 82
--------
+61(60-100) to maximum Life";
        let mut req2 = V3PriceRequest::new(missing_unique, league, league_dir, 16.0, 320.0);
        req2.allow_live_comps = false;
        req2.offline = true;
        let v2 = price_item_v3(&req2).expect("missing unique verdict");
        assert_eq!(v2.source, V3PriceSource::Unavailable);
        assert_eq!(v2.fair_div, 0.0);
    }

    #[test]
    fn k96_normal_base_prices_json_prices_socket_and_quality_exceptional_bases_with_high_conf() {
        let dir = TestDir::new("normal-base-v3");
        let league = "Conquerors of Wraeclast";
        let league_dir = dir.0.join("leagues").join("conquerors_of_wraeclast");
        fs::create_dir_all(&league_dir).unwrap();

        let now_rfc3339 = Utc::now().format("%Y-%m-%dT%H:%M:%SZ").to_string();
        let table_json = serde_json::json!({
            "schema_version": 1,
            "league": league,
            "generated_at_utc": now_rfc3339,
            "chaos_per_div": 18.28,
            "entries": [
                {
                    "base_type": "Sorcerous Tiara",
                    "slot_key": "Helmet (INT)",
                    "ilvl_min": 82,
                    "exceptional": true,
                    "normal_max_sockets": 1,
                    "sockets": 2,
                    "max_quality": 20,
                    "total_listed": 253,
                    "sample_count": 10,
                    "p10_div": 0.27,
                    "p25_div": 0.30,
                    "median_div": 0.38,
                    "source": "poe2way",
                    "fetched_at_utc": now_rfc3339
                },
                {
                    "base_type": "Crown Mace",
                    "slot_key": "One Hand Mace",
                    "ilvl_min": 82,
                    "exceptional": true,
                    "normal_max_sockets": 1,
                    "sockets": 1,
                    "max_quality": 23,
                    "total_listed": 45,
                    "sample_count": 8,
                    "p10_div": 0.50,
                    "p25_div": 0.60,
                    "median_div": 0.80,
                    "source": "poe2way",
                    "fetched_at_utc": now_rfc3339
                }
            ]
        });
        fs::write(
            crate::paths::normal_base_prices_path(&league_dir),
            serde_json::to_string_pretty(&table_json).unwrap(),
        )
        .unwrap();

        // 1. Socket-exceptional white 2S i82 Sorcerous Tiara -> 0.30d, High reliability, >= 88% conf
        let tiara_2s = "\
Item Class: Helmets
Rarity: Normal
Exceptional Sorcerous Tiara
--------
Energy Shield: 97
--------
Sockets: S S
--------
Item Level: 82";
        let mut req = V3PriceRequest::new(tiara_2s, league, league_dir.clone(), 18.28, 333.4);
        req.allow_live_comps = false;
        req.offline = true;
        let v = price_item_v3(&req).expect("2S Sorcerous Tiara verdict");
        assert!((v.fair_div - 0.30).abs() < 1e-4, "expected 0.30d, got {}", v.fair_div);
        assert!((v.fast_div - 0.27).abs() < 1e-4, "expected 0.27d, got {}", v.fast_div);
        assert_eq!(v.reliability, PriceReliability::High);
        assert!(v.calibrated_confidence() >= 88, "got conf {}", v.calibrated_confidence());
        assert!(
            v.liquidity_note
                .as_deref()
                .is_some_and(|n| n.starts_with("Normal base floor") && n.contains("2S")),
            "expected transparent normal base floor note, got {:?}",
            v.liquidity_note
        );

        // 2. Quality-exceptional Q24% 1S Crown Mace -> matches max_quality=23 entry (0.60d)
        let mace_q24 = "\
Item Class: One Hand Maces
Rarity: Normal
Exceptional Crown Mace
--------
Quality: +24% (augmented)
Physical Damage: 50-103 (augmented)
--------
Sockets: S
--------
Item Level: 82";
        let mut req_q = V3PriceRequest::new(mace_q24, league, league_dir.clone(), 18.28, 333.4);
        req_q.allow_live_comps = false;
        req_q.offline = true;
        let vq = price_item_v3(&req_q).expect("Q24 Crown Mace verdict");
        assert!((vq.fair_div - 0.60).abs() < 1e-4, "expected 0.60d, got {}", vq.fair_div);
        assert_eq!(vq.reliability, PriceReliability::High);

        // 3. Corrupted Normal base must NOT use uncorrupted NormalBasePriceTable
        let corrupted_tiara = format!("{tiara_2s}\n--------\nCorrupted");
        let mut req_c = V3PriceRequest::new(corrupted_tiara, league, league_dir, 18.28, 333.4);
        req_c.allow_live_comps = false;
        req_c.offline = true;
        let vc = price_item_v3(&req_c).expect("corrupted verdict");
        assert!(
            !vc.liquidity_note
                .as_deref()
                .is_some_and(|n| n.starts_with("Normal base floor")),
            "corrupted normal base must not use uncorrupted NormalBasePriceTable"
        );
    }

    #[test]
    fn bug15a_normal_base_magic_calibration_uses_max_of_normal_and_zero_mod_magic_baseline() {
        use crate::local_model::{
            DEFAULT_BASE_TYPE_KEY, DecayedStat, LOCAL_MODEL_SCHEMA_VERSION, LocalFactorModel,
            ModFactorCurve, ModRollKnot, SlotFactorModel,
        };
        use crate::normal_bases::{NormalBasePriceEntry, NormalBasePriceTable};

        let dir = std::env::temp_dir().join(format!(
            "poe2-v3-bug15a-normal-magic-cal-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        let league = "Bug15aLeague";
        let league_dir = dir.join("leagues").join("bug15aleague");
        std::fs::create_dir_all(&league_dir).unwrap();

        let table = NormalBasePriceTable {
            schema_version: 1,
            league: league.to_string(),
            generated_at_utc: "2027-01-01T00:00:00Z".to_string(),
            chaos_per_div: 20.0,
            slot_breakpoints: Default::default(),
            entries: vec![NormalBasePriceEntry {
                base_type: "Ancestral Tiara".to_string(),
                slot_key: "Helmet (INT)".to_string(),
                ilvl_min: 81,
                exceptional: true,
                normal_max_sockets: 1,
                sockets: 2,
                max_quality: 20,
                total_listed: 120,
                sample_count: 12,
                p10_div: Some(8.80),
                p25_div: Some(9.40),
                median_div: Some(10.20),
                source: "trade2".to_string(),
                fetched_at_utc: "2027-01-01T00:00:00Z".to_string(),
                ..Default::default()
            }],
        };
        fs::write(
            crate::paths::normal_base_prices_path(&league_dir),
            serde_json::to_string_pretty(&table).unwrap(),
        )
        .unwrap();

        // Build a LocalFactorModel where `Item Rarity: Normal` carries a steeper penalty (~14d)
        // than `Item Rarity: Magic` (~24d) on `Ancestral Tiara i81 2S` (base 30d Rare prior).
        let epd = 250.0;
        let now_s = now_epoch_secs();
        let mut slot = SlotFactorModel::default();
        slot.eval_count = 40;
        slot.rolling_abs_log_err = 0.20;
        slot.base_ex_by_type.insert(
            DEFAULT_BASE_TYPE_KEY.to_string(),
            DecayedStat { value: 30.0 * epd, weight: 50.0, samples: 50, last_seen_epoch_s: now_s },
        );
        slot.base_ex_by_type.insert(
            "Ancestral Tiara".to_string(),
            DecayedStat { value: 30.0 * epd, weight: 40.0, samples: 40, last_seen_epoch_s: now_s },
        );
        slot.mods.insert(
            "Item Rarity: Normal".to_string(),
            ModFactorCurve {
                knots: vec![ModRollKnot {
                    roll: 1.0,
                    log_mult: (14.0_f64 / 30.0).ln(),
                    weight: 25.0,
                    samples: 25,
                    last_seen_epoch_s: now_s,
                }],
                total_samples: 25,
                last_seen_epoch_s: now_s,
            },
        );
        slot.mods.insert(
            "Item Rarity: Magic".to_string(),
            ModFactorCurve {
                knots: vec![ModRollKnot {
                    roll: 1.0,
                    log_mult: (24.0_f64 / 30.0).ln(),
                    weight: 25.0,
                    samples: 25,
                    last_seen_epoch_s: now_s,
                }],
                total_samples: 25,
                last_seen_epoch_s: now_s,
            },
        );
        let mut model = LocalFactorModel::default();
        model.schema_version = LOCAL_MODEL_SCHEMA_VERSION;
        model.slots.insert("Helmet (INT)".to_string(), slot);

        let tiara_i81_2s = "\
Item Class: Helmets
Rarity: Normal
Exceptional Ancestral Tiara
--------
Energy Shield: 97
--------
Sockets: S S
--------
Item Level: 81";
        let mut req = V3PriceRequest::new(tiara_i81_2s, league, league_dir, 20.0, epd);
        req.allow_live_comps = false;
        req.offline = true;
        req.preloaded_model = Some(std::sync::Arc::new(model));
        let v = price_item_v3(&req).expect("i81 2S Ancestral Tiara verdict");
        assert!((v.fair_div - 9.40).abs() < 1e-4, "expected 9.40d normal base floor, got {}", v.fair_div);
        assert!(
            v.as_is_ml_div >= 22.0,
            "Bug 15A: as_is_ml_div must reflect max(normal_ml=~14d, magic_0mod_ml=~24d), got {:.2}d",
            v.as_is_ml_div
        );
        let magic_scale = crate::craft_advisor::eval::compute_normal_base_magic_scale(&v);
        let scaled_junk_magic = 24.0 * magic_scale;
        assert!(
            scaled_junk_magic <= 9.40 + 0.05,
            "Bug 15A: Magic junk Transmute (24d raw ML * scale={magic_scale:.4} = {scaled_junk_magic:.2}d) must NOT exceed 9.40d white base!"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
