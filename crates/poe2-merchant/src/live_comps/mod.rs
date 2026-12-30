//! Headless, disk-cached 1-click Live Trade2 Comps fallback (`live_comps_cache.json` +
//! durable append-only `live_comps_ingested.jsonl`).
//!
//! Zero UI/OS coupling (Invariant #9: Data Outlives Software):
//! - Ephemeral 15-minute TTL disk cache keyed by deterministic FNV-1a query hash (`0ms` cache hit).
//! - Durable append-only JSONL preserving raw GGG `item` + `listing` facts so `eval_model.py`
//!   permanently learns from every live Trade2 check on next retrain.
//! - Strict GGG Trade2 rate-limit safety: max 4 stat filters (unauthenticated limit),
//!   `status: securable`, `sort: price asc`, single `/fetch` batch (`<= 10`), and automatic
//!   `X-Rate-Limit-*` / `Retry-After` backoff.

#![forbid(unsafe_code)]

mod fetch;
mod listing;
mod query;
mod stats_catalog;
mod store;

use crate::paths::{live_comps_cache_path, live_comps_ingested_path, trade2_rate_limit_path};
use crate::sheet::atomic_write_bytes;
use anyhow::{Context, Result, bail};
use chrono::Utc;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::fs::{self, OpenOptions};
use std::io::{BufRead, BufReader, Write};
use std::path::Path;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

pub use fetch::*;
pub use listing::*;
pub use query::*;
pub use stats_catalog::*;
pub use store::*;

/// Current schema version for `live_comps_cache.json` and `live_comps_ingested.jsonl`.
pub const LIVE_COMPS_SCHEMA_VERSION: u32 = 1;

/// Default disk-cache TTL in seconds (15 minutes).
pub const LIVE_COMPS_CACHE_TTL_SECS: u64 = 900;

/// Maximum unauthenticated Trade2 stat filters allowed per search query.
pub const MAX_UNAUTH_STAT_FILTERS: usize = 4;

/// Maximum listings fetched per Trade2 search (1 `/fetch` batch).
pub const MAX_FETCH_LISTINGS: usize = 10;

/// Maximum cached query entries retained in `live_comps_cache.json`.
const MAX_CACHE_ENTRIES: usize = 200;

const TRADE2_USER_AGENT: &str = "poe2-crafting-bench/2.0 (live-comps)";

// Verified PoE2 1.0 Trade2 stat IDs
const STAT_MINION_LVL_EXP: &str = "explicit.stat_2162097452";
#[cfg(test)]
const STAT_MINION_LVL_DES: &str = "desecrated.stat_2162097452";
const STAT_MELEE_LVL_EXP: &str = "explicit.stat_9187492";
const STAT_SPELL_LVL_EXP: &str = "explicit.stat_124131830";
const STAT_PROJ_LVL_EXP: &str = "explicit.stat_1202301673";
const STAT_ATTACK_LVL_EXP: &str = "explicit.stat_3035140377";
const STAT_LIGHTNING_SPELL_LVL_EXP: &str = "explicit.stat_1545858329";
const STAT_FIRE_SPELL_LVL_EXP: &str = "explicit.stat_591105508";
const STAT_COLD_SPELL_LVL_EXP: &str = "explicit.stat_2254480358";
const STAT_CHAOS_SPELL_LVL_EXP: &str = "explicit.stat_4226189338";
const STAT_PHYS_SPELL_LVL_EXP: &str = "explicit.stat_1600707273";
const STAT_MINION_LIFE_EXP: &str = "explicit.stat_770672621";
const STAT_MINION_CRIT_CHANCE_EXP: &str = "explicit.stat_491450213";
const STAT_MINION_CRIT_DMG_EXP: &str = "explicit.stat_1854213750";
const STAT_MINION_SPEED_EXP: &str = "explicit.stat_3091578504";
const STAT_MINION_ALL_RES_EXP: &str = "explicit.stat_1423639565";
const STAT_MINION_DMG_EXP: &str = "explicit.stat_1589917703";
const STAT_MINION_DMG_RECENT_EXP: &str = "explicit.stat_2337295272";
#[cfg(test)]
const STAT_MINION_DMG_RECENT_DES: &str = "desecrated.stat_2337295272";
const STAT_MAX_QUALITY_CRAFT: &str = "crafted.stat_2039822488";
const STAT_HORROR_CRAFT: &str = "crafted.stat_2081918629";
const STAT_PCT_MAX_ES_EXP: &str = "explicit.stat_2482852589";
const STAT_CAST_SPEED_EXP: &str = "explicit.stat_2891184298";
const STAT_MANA_EFF_EXP: &str = "explicit.stat_4101445926";
const STAT_MORE_SPELL_DMG_IDS: [&str; 3] = [
    "explicit.stat_2886964002",
    "explicit.stat_586295982",
    "explicit.stat_3217704906",
];
const STAT_SPIRIT_EXP: &str = "explicit.stat_3981240776";
const STAT_SPIRIT_IMP: &str = "implicit.stat_3981240776";
const STAT_PCT_SPIRIT_EXP: &str = "explicit.stat_3984865854";
const STAT_RARITY_EXP: &str = "explicit.stat_3917489142";
const STAT_RARITY_IMP: &str = "implicit.stat_3917489142";
const STAT_SPELL_DMG_EXP: &str = "explicit.stat_2974417149";
const STAT_ELE_ATK_DMG_EXP: &str = "explicit.stat_387439868";
const STAT_CHAOS_DMG_EXP: &str = "explicit.stat_736967255";
const STAT_PHYS_DMG_EXP: &str = "explicit.stat_1509134228";
const STAT_ATK_SPEED_EXP: &str = "explicit.stat_681332047";
const STAT_CRIT_CHANCE_EXP: &str = "explicit.stat_587431675";
const STAT_WEAPON_LOCAL_CRIT_CHANCE_EXP: &str = "explicit.stat_2375316951";
const STAT_ATK_CRIT_CHANCE_EXP: &str = "explicit.stat_2194114101";
const STAT_LOCAL_CRIT_CHANCE_EXP: &str = "explicit.stat_518292764";
const STAT_SPELL_CRIT_CHANCE_EXP: &str = "explicit.stat_737908626";
const STAT_CRIT_DMG_EXP: &str = "explicit.stat_3556824919";
const STAT_FLAT_CRIT_DMG_EXP: &str = "explicit.stat_2694482655";
const STAT_SPELL_CRIT_DMG_EXP: &str = "explicit.stat_274716455";
const STAT_ATK_CRIT_DMG_EXP: &str = "explicit.stat_3714003708";
const STAT_ARMOUR_TO_ELE_EXP: &str = "explicit.stat_3362812763";
const STAT_MOVEMENT_SPEED: &str = "pseudo.pseudo_increased_movement_speed";
const STAT_ELE_RES: &str = "pseudo.pseudo_total_elemental_resistance";
const STAT_CHAOS_RES: &str = "pseudo.pseudo_total_chaos_resistance";
const STAT_LIFE: &str = "pseudo.pseudo_total_life";
const STAT_ATTRS: &str = "pseudo.pseudo_total_attributes";
const STAT_STR_PSEUDO: &str = "pseudo.pseudo_total_strength";
const STAT_DEX_PSEUDO: &str = "pseudo.pseudo_total_dexterity";
const STAT_INT_PSEUDO: &str = "pseudo.pseudo_total_intelligence";

// Verified PoE2 1.0 explicit stat IDs for high-roll Unique Trade2 queries
const STAT_ALL_ATTRS_EXP: &str = "explicit.stat_1379411836";
const STAT_ALL_ELE_RES_EXP: &str = "explicit.stat_2901986750";
const STAT_FIRE_RES_EXP: &str = "explicit.stat_3372524247";
const STAT_COLD_RES_EXP: &str = "explicit.stat_4220027924";
const STAT_LIGHT_RES_EXP: &str = "explicit.stat_1671376347";
const STAT_CHAOS_RES_EXP: &str = "explicit.stat_2923486259";
const STAT_LIFE_EXP: &str = "explicit.stat_3299347043";
const STAT_ES_INC_EXP: &str = "explicit.stat_4015621042";
const STAT_MS_EXP: &str = "explicit.stat_2250533757";
const STAT_RING_BONUS_EXP: &str = "explicit.stat_2793222406";
const STAT_QUIVER_BONUS_EXP: &str = "explicit.stat_1200678966";
const STAT_SOCKET_AUG_EFF_EXP: &str = "explicit.stat_2081918629";

/// Chase implicit bases whose exact base type meaningfully shifts comp pricing.
pub const CHASE_IMPLICIT_BASES: &[&str] = &[
    "Unset Ring",
    "Breach Ring",
    "Mnemonic Ring",
    "Solar Amulet",
    "Gold Amulet",
    "Gold Ring",
    "Amethyst Ring",
];

/// Returns `true` if `base_type` is one of PoE2 1.0's [`CHASE_IMPLICIT_BASES`] whose exact base
/// type meaningfully shifts Trade2 market pricing (`Unset Ring`, `Breach Ring`, `Solar Amulet`,
/// `Gold Amulet`, `Gold Ring`, `Amethyst Ring`, `Mnemonic Ring`).
pub fn is_chase_implicit_base(base_type: &str) -> bool {
    let trimmed = base_type.trim();
    !trimmed.is_empty()
        && CHASE_IMPLICIT_BASES
            .iter()
            .any(|b| b.eq_ignore_ascii_case(trimmed))
}

/// Confidence rating for a live comp price estimate derived from sample count,
/// interquartile dispersion (`q75 / q25`), and median listing age.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum PriceReliability {
    High,
    Moderate,
    #[default]
    Low,
}

impl PriceReliability {
    pub const fn as_str(&self) -> &'static str {
        match self {
            Self::High => "High",
            Self::Moderate => "Moderate",
            Self::Low => "Low",
        }
    }
}

impl std::fmt::Display for PriceReliability {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Classify live comp reliability from sample size, quartile spread, and listing freshness.
///
/// - `High`: `comp_count >= 8 && q25 > 0.0 && (q75 / q25) <= 2.2 && median_age_hours <= 48.0`
/// - `Moderate`: `comp_count >= 3 && (q25 <= 0.0 || (q75 / q25) <= 4.5)`
/// - `Low`: otherwise.
pub fn compute_price_reliability(
    comp_count: usize,
    q25: f64,
    q75: f64,
    median_age_hours: f64,
) -> PriceReliability {
    let finite_q = q25.is_finite() && q75.is_finite();
    if comp_count >= 8
        && finite_q
        && q25 > 0.0
        && (q75 / q25) <= 2.2
        && median_age_hours.is_finite()
        && median_age_hours <= 48.0
    {
        PriceReliability::High
    } else if comp_count >= 3 && finite_q && (q25 <= 0.0 || (q75 / q25) <= 4.5) {
        PriceReliability::Moderate
    } else {
        PriceReliability::Low
    }
}

/// Plain, solver-agnostic item summary used to build a PoE2 Trade2 comp query.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct LiveCompQueryInput {
    pub league: String,
    pub slot_key: String,
    pub base_type: String,
    pub ilvl: u8,
    #[serde(default)]
    pub corrupted: bool,
    /// True when the item is `Sanctified` (distinct from `Corrupted` on Trade2 `misc_filters`).
    #[serde(default)]
    pub is_sanctified: bool,
    pub es: f64,
    pub ev: f64,
    pub ar: f64,
    pub total_dps: f64,
    /// Physical DPS for martial weapons (used for `pdps` filter; falls back to `total_dps` only if `<= 0.0`).
    #[serde(default)]
    pub phys_dps: f64,
    pub mods: Vec<String>,
    /// Optional `(mod_text, multiplier)` pairs from `poe2price -m` used to dynamically boost
    /// high-leverage stat filters into GGG's 4-filter unauthenticated cap.
    #[serde(default)]
    pub mod_factors: Vec<(String, f64)>,
    /// Optional minimum Quality filter (`misc_filters.filters.quality.min`), e.g. `34` for Q34+
    /// `+4 Minion` Amulets or `50` for Q50+ catalyzed Breach Rings.
    #[serde(default)]
    pub min_quality: Option<u8>,
    /// Optional minimum Rune Sockets filter (`equipment_filters.filters.rune_sockets.min`).
    #[serde(default)]
    pub min_sockets: Option<u8>,
    /// Optional explicit exact base type override (`query.type`). Note: [`CHASE_IMPLICIT_BASES`]
    /// are automatically pinned even when this is `None`.
    #[serde(default)]
    pub exact_base_type: Option<String>,
    /// True when the item carries at least one Desecrated modifier.
    #[serde(default)]
    pub is_desecrated: bool,
    /// True when the item carries `Essence of Horror` (`60% increased effect of Socketed Augment Items`).
    #[serde(default)]
    pub has_horror: bool,
    /// True when the item carries `Essence of the Breach` (`+20% to Maximum Quality`).
    #[serde(default)]
    pub has_max_quality_20: bool,
}

/// Built Trade2 search payload + deterministic hash & trade URL.
#[derive(Clone, Debug)]
pub struct BuiltLiveCompQuery {
    pub query_hash: String,
    pub query_body: serde_json::Value,
    pub filter_summary: Vec<String>,
}

/// One parsed live Trade2 listing returned to CLI & Craft Lab UI.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct LiveCompListing {
    pub id: String,
    pub name: String,
    pub base_type: String,
    pub ilvl: u8,
    pub price_amount: f64,
    pub price_currency: String,
    pub price_div: f64,
    pub price_label: String,
    pub indexed_utc: String,
    #[serde(default)]
    pub key_stats: String,
    /// Optional parsed defences & modifiers extracted from GGG Trade2 `item` JSON for
    /// Item-vs-Comp dominance reconciliation (`k82`).
    #[serde(default)]
    pub es: i32,
    #[serde(default)]
    pub ev: i32,
    #[serde(default)]
    pub ar: i32,
    #[serde(default)]
    pub total_dps: f64,
    #[serde(default)]
    pub sockets: u8,
    #[serde(default)]
    pub quality: u8,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub mods: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub implicits: Vec<String>,
}

/// Complete Live Trade2 Comps result (either from 15m disk cache or fresh GGG Trade2 fetch).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct LiveCompsResult {
    pub schema_version: u32,
    pub league: String,
    pub slot_key: String,
    pub query_hash: String,
    #[serde(default)]
    pub search_id: String,
    #[serde(default)]
    pub trade_url: String,
    pub fetched_at_utc: String,
    pub fetched_at_epoch_s: u64,
    pub from_cache: bool,
    #[serde(default)]
    pub stale: bool,
    #[serde(default)]
    pub relaxed: bool,
    pub elapsed_ms: f64,
    pub total_matches: u64,
    pub comp_count: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub floor_div: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub q25_div: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub median_div: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub q75_div: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub median_age_hours: Option<f64>,
    #[serde(default)]
    pub reliability: PriceReliability,
    #[serde(default)]
    pub ingested_new: usize,
    #[serde(default)]
    pub filter_summary: Vec<String>,
    #[serde(default)]
    pub listings: Vec<LiveCompListing>,
}

/// Alias for [`LiveCompsResult`] used in summary contexts.
pub type LiveCompSummary = LiveCompsResult;

/// On-disk `live_comps_cache.json` envelope (ephemeral 15-minute TTL cache).
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct LiveCompsCacheFile {
    #[serde(default = "default_schema_version")]
    pub schema_version: u32,
    #[serde(default)]
    pub entries: HashMap<String, LiveCompsResult>,
}

/// Durable raw comp record appended to `live_comps_ingested.jsonl` for offline market audits.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct IngestedLiveCompRecord {
    pub schema_version: u32,
    pub ingested_at_utc: String,
    pub league: String,
    pub slot_key: String,
    pub query_hash: String,
    pub id: String,
    pub price_amount: f64,
    pub price_currency: String,
    pub item: serde_json::Value,
    pub listing: serde_json::Value,
}

/// Cross-process Trade2 rate-limit pacing state persisted to `trade2_rate_limit.json`.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Trade2RateLimitState {
    #[serde(default)]
    pub next_allowed_epoch_ms: u64,
    #[serde(default)]
    pub retry_after_epoch_ms: u64,
    /// Rolling epoch-ms timestamps of recent Trade2 `/search` POSTs (pruned to 310s).
    #[serde(default)]
    pub recent_search_epochs_ms: Vec<u64>,
    /// Rolling epoch-ms timestamps of recent unauthenticated Trade2 `/fetch` GETs (pruned to 305s).
    #[serde(default)]
    pub recent_fetch_epochs_ms: Vec<u64>,
}

fn default_schema_version() -> u32 {
    LIVE_COMPS_SCHEMA_VERSION
}

fn now_epoch_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

#[cfg(test)]
fn now_epoch_millis() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// Deterministic 64-bit FNV-1a hex hash (16 lowercase hex chars).
pub fn query_hash_hex(league: &str, canonical_json: &str) -> String {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in league.trim().to_ascii_lowercase().as_bytes() {
        h ^= *b as u64;
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    h ^= 0xff;
    h = h.wrapping_mul(0x0000_0100_0000_01b3);
    for b in canonical_json.as_bytes() {
        h ^= *b as u64;
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    format!("{h:016x}")
}

#[cfg(test)]
mod tests;
