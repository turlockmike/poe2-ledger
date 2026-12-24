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
const STAT_CAST_SPEED_EXP: &str = "explicit.stat_2891184298";
const STAT_MANA_EFF_EXP: &str = "explicit.stat_4101445926";
const STAT_MORE_SPELL_DMG_IDS: [&str; 3] = [
    "explicit.stat_2886964002",
    "explicit.stat_586295982",
    "explicit.stat_3217704906",
];
const STAT_SPIRIT_EXP: &str = "explicit.stat_3981240776";
const STAT_RARITY_EXP: &str = "explicit.stat_3917489142";
const STAT_MOVEMENT_SPEED: &str = "pseudo.pseudo_increased_movement_speed";
const STAT_ELE_RES: &str = "pseudo.pseudo_total_elemental_resistance";
const STAT_CHAOS_RES: &str = "pseudo.pseudo_total_chaos_resistance";
const STAT_LIFE: &str = "pseudo.pseudo_total_life";
const STAT_ATTRS: &str = "pseudo.pseudo_total_attributes";

/// Chase implicit bases whose exact base type meaningfully shifts comp pricing.
const CHASE_IMPLICIT_BASES: &[&str] = &[
    "Unset Ring",
    "Breach Ring",
    "Mnemonic Ring",
    "Solar Amulet",
    "Gold Ring",
    "Amethyst Ring",
];

/// Plain, solver-agnostic item summary used to build a PoE2 Trade2 comp query.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct LiveCompQueryInput {
    pub league: String,
    pub slot_key: String,
    pub base_type: String,
    pub ilvl: u8,
    #[serde(default)]
    pub corrupted: bool,
    pub es: f64,
    pub ev: f64,
    pub ar: f64,
    pub total_dps: f64,
    pub mods: Vec<String>,
    /// Optional `(mod_text, multiplier)` pairs from `poe2price -m` used to dynamically boost
    /// high-leverage stat filters into GGG's 4-filter unauthenticated cap.
    #[serde(default)]
    pub mod_factors: Vec<(String, f64)>,
}

/// Built Trade2 search payload + deterministic hash & trade URL.
#[derive(Clone, Debug)]
pub struct BuiltLiveCompQuery {
    pub query_hash: String,
    pub query_body: serde_json::Value,
    pub filter_summary: Vec<String>,
}

/// One parsed live Trade2 listing returned to CLI & Craft Lab UI.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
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
}

/// Complete Live Trade2 Comps result (either from 15m disk cache or fresh GGG Trade2 fetch).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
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
    pub elapsed_ms: f64,
    pub total_matches: u64,
    pub comp_count: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub floor_div: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub median_div: Option<f64>,
    #[serde(default)]
    pub ingested_new: usize,
    #[serde(default)]
    pub filter_summary: Vec<String>,
    #[serde(default)]
    pub listings: Vec<LiveCompListing>,
}

/// On-disk `live_comps_cache.json` envelope (ephemeral 15-minute TTL cache).
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct LiveCompsCacheFile {
    #[serde(default = "default_schema_version")]
    pub schema_version: u32,
    #[serde(default)]
    pub entries: HashMap<String, LiveCompsResult>,
}

/// Durable raw comp record appended to `live_comps_ingested.jsonl` for GBDT retraining.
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
