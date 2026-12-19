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

use crate::paths::{live_comps_cache_path, live_comps_ingested_path};
use crate::sheet::atomic_write_bytes;
use anyhow::{Context, Result, bail};
use chrono::Utc;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::fs::{self, OpenOptions};
use std::io::{BufRead, BufReader, Write};
use std::path::Path;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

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
const STAT_SPIRIT_EXP: &str = "explicit.stat_3981240776";
const STAT_RARITY_EXP: &str = "explicit.stat_3917489142";
const STAT_MOVEMENT_SPEED: &str = "pseudo.pseudo_increased_movement_speed";
const STAT_ELE_RES: &str = "pseudo.pseudo_total_elemental_resistance";
const STAT_CHAOS_RES: &str = "pseudo.pseudo_total_chaos_resistance";
const STAT_LIFE: &str = "pseudo.pseudo_total_life";
const STAT_ATTRS: &str = "pseudo.pseudo_total_attributes";

/// Plain, solver-agnostic item summary used to build a PoE2 Trade2 comp query.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct LiveCompQueryInput {
    pub league: String,
    pub slot_key: String,
    pub base_type: String,
    pub ilvl: u8,
    pub es: f64,
    pub ev: f64,
    pub ar: f64,
    pub total_dps: f64,
    pub mods: Vec<String>,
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

fn default_schema_version() -> u32 {
    LIVE_COMPS_SCHEMA_VERSION
}

fn now_epoch_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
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

/// Map a PoE2 solver `slot_key` to a GGG Trade2 `type_filters.category.option` string.
pub fn slot_key_to_trade2_category(slot_key: &str) -> Option<&'static str> {
    let low = slot_key.trim().to_ascii_lowercase();
    if low.starts_with("boots") {
        Some("armour.boots")
    } else if low.starts_with("gloves") {
        Some("armour.gloves")
    } else if low.starts_with("helmet") {
        Some("armour.helmet")
    } else if low.starts_with("body") || low.starts_with("chest") {
        Some("armour.chest")
    } else if low.starts_with("focus") {
        Some("armour.focus")
    } else if low.starts_with("shield") {
        Some("armour.shield")
    } else if low.starts_with("buckler") {
        Some("armour.buckler")
    } else if low.starts_with("quiver") {
        Some("armour.quiver")
    } else if low.starts_with("ring") {
        Some("accessory.ring")
    } else if low.starts_with("amulet") {
        Some("accessory.amulet")
    } else if low.starts_with("belt") {
        Some("accessory.belt")
    } else if low.starts_with("wand") {
        Some("weapon.wand")
    } else if low.starts_with("sceptre") {
        Some("weapon.sceptre")
    } else if low.starts_with("quarterstaff") {
        Some("weapon.warstaff")
    } else if low.starts_with("staff") {
        Some("weapon.staff")
    } else if low.starts_with("bow") {
        Some("weapon.bow")
    } else if low.starts_with("crossbow") {
        Some("weapon.crossbow")
    } else if low.starts_with("spear") {
        Some("weapon.spear")
    } else if low.starts_with("one hand mace") || low.starts_with("one_hand_mace") {
        Some("weapon.onemace")
    } else if low.starts_with("two hand mace") || low.starts_with("two_hand_mace") {
        Some("weapon.twomace")
    } else if low.starts_with("jewel") {
        Some("jewel")
    } else {
        None
    }
}

fn first_number_in_mod(line: &str) -> Option<f64> {
    let bytes = line.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i].is_ascii_digit() {
            let start = i;
            while i < bytes.len() && (bytes[i].is_ascii_digit() || bytes[i] == b'.') {
                i += 1;
            }
            if let Ok(v) = line[start..i].parse::<f64>() {
                return Some(v);
            }
        }
        i += 1;
    }
    None
}

/// Build a clean, rate-limit-safe PoE2 Trade2 search query (max 4 stat filters, `securable`,
/// `sort: price asc`) from a parsed item summary.
pub fn build_live_comp_search_query(input: &LiveCompQueryInput) -> BuiltLiveCompQuery {
    let mut filter_summary: Vec<String> = Vec::new();
    let mut filters_obj = serde_json::Map::new();

    // 1) Type filters (category + nonunique)
    let mut type_f = serde_json::Map::new();
    type_f.insert(
        "rarity".to_string(),
        serde_json::json!({ "option": "nonunique" }),
    );
    if let Some(cat) = slot_key_to_trade2_category(&input.slot_key) {
        type_f.insert("category".to_string(), serde_json::json!({ "option": cat }));
        filter_summary.push(cat.to_string());
    }
    filters_obj.insert(
        "type_filters".to_string(),
        serde_json::json!({ "filters": type_f }),
    );

    // 2) Equipment filters (85% floor on primary defence or weapon DPS)
    let mut equip_f = serde_json::Map::new();
    if input.es >= 80.0 {
        let min_es = (input.es * 0.85).floor() as u64;
        equip_f.insert("es".to_string(), serde_json::json!({ "min": min_es }));
        filter_summary.push(format!("ES>={min_es}"));
    }
    if input.ev >= 120.0 {
        let min_ev = (input.ev * 0.85).floor() as u64;
        equip_f.insert("ev".to_string(), serde_json::json!({ "min": min_ev }));
        filter_summary.push(format!("EV>={min_ev}"));
    }
    if input.ar >= 120.0 {
        let min_ar = (input.ar * 0.85).floor() as u64;
        equip_f.insert("ar".to_string(), serde_json::json!({ "min": min_ar }));
        filter_summary.push(format!("AR>={min_ar}"));
    }
    if input.total_dps >= 150.0 {
        let min_dps = (input.total_dps * 0.85).floor() as u64;
        equip_f.insert("dps".to_string(), serde_json::json!({ "min": min_dps }));
        filter_summary.push(format!("DPS>={min_dps}"));
    }
    if !equip_f.is_empty() {
        filters_obj.insert(
            "equipment_filters".to_string(),
            serde_json::json!({ "filters": equip_f }),
        );
    }

    // 3) Misc filters (ilvl floor for high-tier craft bases)
    let mut misc_f = serde_json::Map::new();
    if input.ilvl >= 82 && input.slot_key.to_ascii_lowercase().starts_with("boots") {
        misc_f.insert("ilvl".to_string(), serde_json::json!({ "min": 82 }));
        filter_summary.push("ilvl>=82".to_string());
    } else if input.ilvl >= 80 {
        let min_ilvl = input.ilvl.saturating_sub(2);
        misc_f.insert("ilvl".to_string(), serde_json::json!({ "min": min_ilvl }));
    }
    if !misc_f.is_empty() {
        filters_obj.insert(
            "misc_filters".to_string(),
            serde_json::json!({ "filters": misc_f }),
        );
    }

    // 4) Extract high-signal stat filters (strictly <= MAX_UNAUTH_STAT_FILTERS = 4)
    let mut minion_lvl = 0.0f64;
    let mut minion_desec = false;
    let mut move_speed = 0.0f64;
    let mut spirit = 0.0f64;
    let mut rarity = 0.0f64;
    let mut life = 0.0f64;
    let mut ele_res = 0.0f64;
    let mut chaos_res = 0.0f64;
    let mut attrs = 0.0f64;

    for raw_mod in &input.mods {
        let low = raw_mod.to_ascii_lowercase();
        let val = first_number_in_mod(&low).unwrap_or(0.0);
        if val <= 0.0 {
            continue;
        }
        if low.contains("level of all minion skills") {
            minion_lvl = minion_lvl.max(val);
            if low.contains("(desecrated)") || input.slot_key.to_ascii_lowercase().starts_with("focus") {
                minion_desec = true;
            }
        } else if low.contains("increased movement speed") {
            move_speed = move_speed.max(val);
        } else if low.contains("to spirit") && !low.contains("increased") {
            spirit += val;
        } else if low.contains("increased rarity of items found") {
            rarity += val;
        } else if low.contains("to maximum life") && !low.contains("minions") {
            life += val;
        } else if low.contains("to all elemental resistances") {
            ele_res += val * 3.0;
        } else if (low.contains("to fire resistance")
            || low.contains("to cold resistance")
            || low.contains("to lightning resistance"))
            && !low.contains("minions")
        {
            ele_res += val;
        } else if low.contains("to chaos resistance") && !low.contains("minions") {
            chaos_res += val;
        } else if low.contains("to all attributes") {
            attrs += val * 3.0;
        } else if low.contains("to strength")
            || low.contains("to dexterity")
            || low.contains("to intelligence")
        {
            attrs += val;
        }
    }

    // Priority-ordered stat filters (capped at 4 for unauthenticated Trade2 safety)
    let mut stat_filters: Vec<serde_json::Value> = Vec::new();
    let mut push_stat = |id: &str, min_v: u64, label: String| {
        if stat_filters.len() < MAX_UNAUTH_STAT_FILTERS && min_v > 0 {
            stat_filters.push(serde_json::json!({
                "id": id,
                "value": { "min": min_v }
            }));
            filter_summary.push(label);
        }
    };

    if minion_lvl >= 1.0 {
        let stat_id = if minion_desec {
            STAT_MINION_LVL_DES
        } else {
            STAT_MINION_LVL_EXP
        };
        let min_v = minion_lvl.floor() as u64;
        push_stat(stat_id, min_v, format!("+{min_v} Minion"));
    }
    if move_speed >= 20.0 {
        let min_v = move_speed.floor() as u64;
        push_stat(STAT_MOVEMENT_SPEED, min_v, format!("{min_v}% MS"));
    }
    if spirit >= 30.0 {
        let min_v = (spirit * 0.85).floor() as u64;
        push_stat(STAT_SPIRIT_EXP, min_v, format!("Spirit>={min_v}"));
    }
    if rarity >= 15.0 {
        let min_v = (rarity * 0.85).floor() as u64;
        push_stat(STAT_RARITY_EXP, min_v, format!("Rarity>={min_v}%"));
    }
    if life >= 70.0 {
        let min_v = (life * 0.80).floor() as u64;
        push_stat(STAT_LIFE, min_v, format!("Life>={min_v}"));
    }
    if chaos_res >= 15.0 {
        let min_v = (chaos_res * 0.80).floor() as u64;
        push_stat(STAT_CHAOS_RES, min_v, format!("ChaosRes>={min_v}%"));
    }
    if ele_res >= 50.0 {
        let min_v = (ele_res * 0.80).floor() as u64;
        push_stat(STAT_ELE_RES, min_v, format!("EleRes>={min_v}%"));
    }
    if attrs >= 45.0 {
        let min_v = (attrs * 0.80).floor() as u64;
        push_stat(STAT_ATTRS, min_v, format!("Attr>={min_v}"));
    }

    let stats_arr = if stat_filters.is_empty() {
        serde_json::json!([{ "type": "and", "filters": [] }])
    } else {
        serde_json::json!([{ "type": "and", "filters": stat_filters }])
    };

    let query_body = serde_json::json!({
        "query": {
            "status": { "option": "securable" },
            "stats": stats_arr,
            "filters": filters_obj
        },
        "sort": { "price": "asc" }
    });

    let canonical = serde_json::to_string(&query_body).unwrap_or_default();
    let query_hash = query_hash_hex(&input.league, &canonical);

    BuiltLiveCompQuery {
        query_hash,
        query_body,
        filter_summary,
    }
}

/// Look up a cached [`LiveCompsResult`] by `query_hash` if within `ttl_secs`.
/// Returns `None` on miss, stale TTL, or missing/corrupt cache file.
pub fn lookup_cached_live_comps(
    cache_path: &Path,
    query_hash: &str,
    now_epoch_s: u64,
    ttl_secs: u64,
) -> Option<LiveCompsResult> {
    let raw = fs::read_to_string(cache_path).ok()?;
    let cache: LiveCompsCacheFile = serde_json::from_str(&raw).ok()?;
    let entry = cache.entries.get(query_hash)?;
    if now_epoch_s.saturating_sub(entry.fetched_at_epoch_s) <= ttl_secs {
        let mut hit = entry.clone();
        hit.from_cache = true;
        hit.elapsed_ms = 0.0;
        hit.ingested_new = 0;
        Some(hit)
    } else {
        None
    }
}

/// Atomically save/update a [`LiveCompsResult`] entry in `live_comps_cache.json`.
pub fn save_cached_live_comps_atomic(
    cache_path: &Path,
    result: &LiveCompsResult,
) -> Result<()> {
    let mut cache: LiveCompsCacheFile = fs::read_to_string(cache_path)
        .ok()
        .and_then(|raw| serde_json::from_str(&raw).ok())
        .unwrap_or_else(|| LiveCompsCacheFile {
            schema_version: LIVE_COMPS_SCHEMA_VERSION,
            entries: HashMap::new(),
        });
    cache.schema_version = LIVE_COMPS_SCHEMA_VERSION;
    cache.entries.insert(result.query_hash.clone(), result.clone());

    // Prune oldest entries if cache grows beyond MAX_CACHE_ENTRIES
    if cache.entries.len() > MAX_CACHE_ENTRIES {
        let mut by_age: Vec<(String, u64)> = cache
            .entries
            .iter()
            .map(|(k, v)| (k.clone(), v.fetched_at_epoch_s))
            .collect();
        by_age.sort_by_key(|&(_, ts)| ts);
        let drop_n = cache.entries.len().saturating_sub(MAX_CACHE_ENTRIES);
        for (k, _) in by_age.into_iter().take(drop_n) {
            cache.entries.remove(&k);
        }
    }

    let bytes = serde_json::to_vec_pretty(&cache).context("serialize live_comps_cache.json")?;
    atomic_write_bytes(cache_path, &bytes)
}

/// Append raw GGG Trade2 comp records to `live_comps_ingested.jsonl`, skipping any listing `id`
/// already present in the file. Returns the number of newly appended records.
pub fn append_ingested_live_comps(
    jsonl_path: &Path,
    records: &[IngestedLiveCompRecord],
) -> Result<usize> {
    if records.is_empty() {
        return Ok(0);
    }
    let mut seen_ids: HashSet<String> = HashSet::new();
    if let Ok(file) = fs::File::open(jsonl_path) {
        let reader = BufReader::new(file);
        for line in reader.lines().map_while(Result::ok) {
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }
            if let Ok(v) = serde_json::from_str::<serde_json::Value>(trimmed)
                && let Some(id) = v.get("id").and_then(|x| x.as_str())
            {
                seen_ids.insert(id.to_string());
            }
        }
    }

    let mut to_write: Vec<String> = Vec::new();
    for rec in records {
        if rec.id.is_empty() || !seen_ids.insert(rec.id.clone()) {
            continue;
        }
        let line = serde_json::to_string(rec).context("serialize IngestedLiveCompRecord")?;
        to_write.push(line);
    }
    if to_write.is_empty() {
        return Ok(0);
    }

    if let Some(parent) = jsonl_path.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent)
            .with_context(|| format!("create dir {}", parent.display()))?;
    }
    let mut file = OpenOptions::new()
        .create(true)
        .append(true)
        .open(jsonl_path)
        .with_context(|| format!("open {}", jsonl_path.display()))?;
    for line in &to_write {
        writeln!(file, "{line}")?;
    }
    file.flush()?;
    Ok(to_write.len())
}

fn convert_price_to_div(amount: f64, currency: &str, cpd: f64, epd: f64) -> f64 {
    let eff_cpd = if cpd.is_finite() && cpd > 0.0 { cpd } else { 22.5 };
    let eff_epd = if epd.is_finite() && epd > 0.0 { epd } else { 250.0 };
    match currency.trim().to_ascii_lowercase().as_str() {
        "divine" | "div" | "d" => amount,
        "chaos" | "c" => amount / eff_cpd,
        "exalted" | "ex" | "exalt" => amount / eff_epd,
        "mirror" => amount * 1000.0,
        "alch" | "alchemy" | "vaal" | "regal" | "augment" | "transmute" => amount / (eff_epd * 4.0),
        _ => amount / eff_epd,
    }
}

fn format_price_label(amount: f64, currency: &str) -> String {
    let cur_low = currency.trim().to_ascii_lowercase();
    let short_cur = match cur_low.as_str() {
        "divine" => "d",
        "chaos" => "c",
        "exalted" => "ex",
        other => other,
    };
    if (amount - amount.round()).abs() < 1e-6 {
        format!("{}{}", amount.round() as i64, short_cur)
    } else {
        format!("{amount:.1}{short_cur}")
    }
}

fn url_encode_segment(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// Respect GGG `X-Rate-Limit-*-State` / `Retry-After` headers so we never hammer Trade2.
fn respect_rate_limit_headers(headers: &ureq::http::HeaderMap) {
    if let Some(ra) = headers.get("retry-after").and_then(|v| v.to_str().ok())
        && let Ok(secs) = ra.trim().parse::<u64>()
    {
        std::thread::sleep(Duration::from_secs(secs.clamp(1, 30)));
        return;
    }
    // Check X-Rate-Limit-Ip-State vs X-Rate-Limit-Ip (format: "hits:period:penalty,...")
    let state = headers
        .get("x-rate-limit-ip-state")
        .and_then(|v| v.to_str().ok());
    let limit = headers
        .get("x-rate-limit-ip")
        .and_then(|v| v.to_str().ok());
    if let (Some(st), Some(lim)) = (state, limit) {
        let mut sleep_ms = 0u64;
        for (s_part, l_part) in st.split(',').zip(lim.split(',')) {
            let s_nums: Vec<u64> = s_part.split(':').filter_map(|x| x.parse().ok()).collect();
            let l_nums: Vec<u64> = l_part.split(':').filter_map(|x| x.parse().ok()).collect();
            if s_nums.len() >= 2 && l_nums.len() >= 2 && l_nums[0] > 0 {
                let used = s_nums[0];
                let max_hits = l_nums[0];
                let window_s = l_nums[1];
                if used + 1 >= max_hits {
                    sleep_ms = sleep_ms.max((window_s.min(10)) * 1000);
                } else if used * 4 >= max_hits * 3 {
                    sleep_ms = sleep_ms.max(1200);
                }
            }
        }
        if sleep_ms > 0 {
            std::thread::sleep(Duration::from_millis(sleep_ms));
        }
    }
}

/// Fetch live Trade2 comps for `input` with 15-minute disk cache (`live_comps_cache.json`)
/// and durable raw JSONL auto-ingest (`live_comps_ingested.jsonl`).
pub fn fetch_live_comps(
    input: &LiveCompQueryInput,
    league_dir: &Path,
    chaos_per_div: f64,
    ex_per_div: f64,
    no_cache: bool,
) -> Result<LiveCompsResult> {
    let t0 = Instant::now();
    let built = build_live_comp_search_query(input);
    let cache_path = live_comps_cache_path(league_dir);
    let now_s = now_epoch_secs();

    if !no_cache
        && let Some(hit) = lookup_cached_live_comps(
            &cache_path,
            &built.query_hash,
            now_s,
            LIVE_COMPS_CACHE_TTL_SECS,
        )
    {
        return Ok(hit);
    }

    let league = if input.league.trim().is_empty() {
        "Standard"
    } else {
        input.league.trim()
    };
    let league_enc = url_encode_segment(league);
    let search_url = format!("https://www.pathofexile.com/api/trade2/search/poe2/{league_enc}");

    let agent = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(15)))
        .http_status_as_error(false)
        .build()
        .new_agent();

    let mut search_resp = agent
        .post(&search_url)
        .header("User-Agent", TRADE2_USER_AGENT)
        .header("Accept", "application/json")
        .send_json(&built.query_body)
        .context("Trade2 search POST failed")?;

    let status = search_resp.status().as_u16();
    respect_rate_limit_headers(search_resp.headers());
    if status == 429 {
        bail!("Trade2 rate limit (HTTP 429) — please wait a few seconds before retrying");
    }
    if status >= 400 {
        let body = search_resp.body_mut().read_to_string().unwrap_or_default();
        bail!("Trade2 search HTTP {status}: {}", body.chars().take(240).collect::<String>());
    }

    let search_json: serde_json::Value = search_resp
        .body_mut()
        .read_json()
        .context("invalid JSON from Trade2 search")?;

    let search_id = search_json
        .get("id")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let total_matches = search_json
        .get("total")
        .and_then(|v| v.as_u64())
        .unwrap_or(0);
    let trade_url = if !search_id.is_empty() {
        format!("https://www.pathofexile.com/trade2/search/poe2/{league_enc}/{search_id}")
    } else {
        String::new()
    };

    let ids: Vec<String> = search_json
        .get("result")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|v| v.as_str().map(String::from))
                .take(MAX_FETCH_LISTINGS)
                .collect()
        })
        .unwrap_or_default();

    let mut listings: Vec<LiveCompListing> = Vec::new();
    let mut ingested_records: Vec<IngestedLiveCompRecord> = Vec::new();
    let now_utc = Utc::now().format("%Y-%m-%dT%H:%M:%SZ").to_string();

    if !ids.is_empty() && !search_id.is_empty() {
        // Gentle pause between search and fetch to stay comfortably inside GGG IP buckets
        std::thread::sleep(Duration::from_millis(350));
        let fetch_url = format!(
            "https://www.pathofexile.com/api/trade2/fetch/{}?query={search_id}&realm=poe2",
            ids.join(",")
        );
        let mut fetch_resp = agent
            .get(&fetch_url)
            .header("User-Agent", TRADE2_USER_AGENT)
            .header("Accept", "application/json")
            .call()
            .context("Trade2 fetch GET failed")?;

        let f_status = fetch_resp.status().as_u16();
        respect_rate_limit_headers(fetch_resp.headers());
        if f_status == 429 {
            bail!("Trade2 fetch rate limit (HTTP 429) — please wait a few seconds before retrying");
        }
        if f_status >= 400 {
            let body = fetch_resp.body_mut().read_to_string().unwrap_or_default();
            bail!("Trade2 fetch HTTP {f_status}: {}", body.chars().take(240).collect::<String>());
        }

        let fetch_json: serde_json::Value = fetch_resp
            .body_mut()
            .read_json()
            .context("invalid JSON from Trade2 fetch")?;

        if let Some(arr) = fetch_json.get("result").and_then(|v| v.as_array()) {
            for entry in arr {
                let Some(id) = entry.get("id").and_then(|v| v.as_str()) else {
                    continue;
                };
                let Some(item) = entry.get("item") else {
                    continue;
                };
                let Some(listing) = entry.get("listing") else {
                    continue;
                };
                let Some(price) = listing.get("price") else {
                    continue;
                };
                let Some(amount) = price.get("amount").and_then(|v| v.as_f64()) else {
                    continue;
                };
                let Some(currency) = price.get("currency").and_then(|v| v.as_str()) else {
                    continue;
                };
                if !amount.is_finite() || amount <= 0.0 {
                    continue;
                }
                let price_div = (convert_price_to_div(amount, currency, chaos_per_div, ex_per_div)
                    * 10_000.0)
                    .round()
                    * 0.0001;
                let name = item
                    .get("name")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string();
                let base_type = item
                    .get("baseType")
                    .or_else(|| item.get("typeLine"))
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string();
                let ilvl = item.get("ilvl").and_then(|v| v.as_u64()).unwrap_or(0) as u8;
                let indexed_utc = listing
                    .get("indexed")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string();

                let mut stat_bits: Vec<String> = Vec::new();
                if let Some(props) = item.get("properties").and_then(|v| v.as_array()) {
                    for p in props {
                        let pname = p.get("name").and_then(|v| v.as_str()).unwrap_or("");
                        if matches!(pname, "Energy Shield" | "Evasion Rating" | "Armour")
                            && let Some(val) = p
                                .get("values")
                                .and_then(|v| v.as_array())
                                .and_then(|a| a.first())
                                .and_then(|a| a.as_array())
                                .and_then(|a| a.first())
                                .and_then(|v| v.as_str())
                        {
                            let abbr = match pname {
                                "Energy Shield" => "ES",
                                "Evasion Rating" => "EV",
                                _ => "AR",
                            };
                            stat_bits.push(format!("{val} {abbr}"));
                        }
                    }
                }
                if ilvl > 0 {
                    stat_bits.push(format!("i{ilvl}"));
                }

                listings.push(LiveCompListing {
                    id: id.to_string(),
                    name,
                    base_type,
                    ilvl,
                    price_amount: amount,
                    price_currency: currency.to_string(),
                    price_div,
                    price_label: format_price_label(amount, currency),
                    indexed_utc,
                    key_stats: stat_bits.join(" · "),
                });

                ingested_records.push(IngestedLiveCompRecord {
                    schema_version: LIVE_COMPS_SCHEMA_VERSION,
                    ingested_at_utc: now_utc.clone(),
                    league: league.to_string(),
                    slot_key: input.slot_key.clone(),
                    query_hash: built.query_hash.clone(),
                    id: id.to_string(),
                    price_amount: amount,
                    price_currency: currency.to_string(),
                    item: item.clone(),
                    listing: listing.clone(),
                });
            }
        }
    }

    let mut div_prices: Vec<f64> = listings
        .iter()
        .map(|l| l.price_div)
        .filter(|p| p.is_finite() && *p > 0.0)
        .collect();
    div_prices.sort_by(f64::total_cmp);
    let floor_div = div_prices.first().copied();
    let median_div = if div_prices.is_empty() {
        None
    } else {
        let mid = div_prices.len() / 2;
        let m = if div_prices.len() % 2 == 1 {
            div_prices[mid]
        } else {
            0.5 * (div_prices[mid - 1] + div_prices[mid])
        };
        Some((m * 10_000.0).round() * 0.0001)
    };

    let ingested_path = live_comps_ingested_path(league_dir);
    let ingested_new = append_ingested_live_comps(&ingested_path, &ingested_records).unwrap_or(0);

    let result = LiveCompsResult {
        schema_version: LIVE_COMPS_SCHEMA_VERSION,
        league: league.to_string(),
        slot_key: input.slot_key.clone(),
        query_hash: built.query_hash,
        search_id,
        trade_url,
        fetched_at_utc: now_utc,
        fetched_at_epoch_s: now_s,
        from_cache: false,
        elapsed_ms: (t0.elapsed().as_secs_f64() * 10000.0).round() * 0.1,
        total_matches,
        comp_count: listings.len(),
        floor_div,
        median_div,
        ingested_new,
        filter_summary: built.filter_summary,
        listings,
    };

    let _ = save_cached_live_comps_atomic(&cache_path, &result);
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};

    static TMP_SEQ: AtomicU64 = AtomicU64::new(0);

    struct TestDir(PathBuf);
    impl TestDir {
        fn new(tag: &str) -> Self {
            let n = TMP_SEQ.fetch_add(1, Ordering::Relaxed);
            let p = std::env::temp_dir().join(format!(
                "poe2-live-comps-{tag}-{}-{n}",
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
    fn query_builder_caps_stat_filters_at_4_and_uses_securable_asc() {
        let input = LiveCompQueryInput {
            league: "Conquerors of Wraeclast".into(),
            slot_key: "Focus".into(),
            base_type: "Tasalian Focus".into(),
            ilvl: 82,
            es: 420.0,
            ev: 0.0,
            ar: 0.0,
            total_dps: 0.0,
            mods: vec![
                "+1 to Level of all Minion Skills (desecrated)".into(),
                "+45 to Spirit".into(),
                "22% increased Rarity of Items found".into(),
                "+95 to maximum Life".into(),
                "+28% to Chaos Resistance".into(),
                "+42% to Fire Resistance".into(),
                "+40% to Cold Resistance".into(),
                "+35 to Intelligence".into(),
            ],
        };
        let q = build_live_comp_search_query(&input);
        assert_eq!(q.query_hash.len(), 16);
        assert_eq!(q.query_body["query"]["status"]["option"], "securable");
        assert_eq!(q.query_body["sort"]["price"], "asc");
        assert_eq!(
            q.query_body["query"]["filters"]["type_filters"]["filters"]["category"]["option"],
            "armour.focus"
        );
        assert_eq!(
            q.query_body["query"]["filters"]["equipment_filters"]["filters"]["es"]["min"],
            357
        );
        let filters = q.query_body["query"]["stats"][0]["filters"]
            .as_array()
            .expect("filters array");
        assert!(
            filters.len() <= MAX_UNAUTH_STAT_FILTERS,
            "must never exceed 4 unauth filters, got {}",
            filters.len()
        );
        assert_eq!(filters[0]["id"], STAT_MINION_LVL_DES);
        assert_eq!(filters[0]["value"]["min"], 1);

        // Deterministic hash check
        let q2 = build_live_comp_search_query(&input);
        assert_eq!(q.query_hash, q2.query_hash);
    }

    #[test]
    fn disk_cache_hit_within_ttl_and_miss_after_expiry() {
        let dir = TestDir::new("cache-ttl");
        let cache_path = live_comps_cache_path(&dir.0);

        let sample = LiveCompsResult {
            schema_version: LIVE_COMPS_SCHEMA_VERSION,
            league: "Conquerors of Wraeclast".into(),
            slot_key: "Focus".into(),
            query_hash: "0123456789abcdef".into(),
            search_id: "abcXYZ".into(),
            trade_url: "https://www.pathofexile.com/trade2/search/poe2/Conquerors%20of%20Wraeclast/abcXYZ".into(),
            fetched_at_utc: "2026-12-19T00:00:00Z".into(),
            fetched_at_epoch_s: 1_700_000_000,
            from_cache: false,
            elapsed_ms: 420.0,
            total_matches: 14,
            comp_count: 2,
            floor_div: Some(8.0),
            median_div: Some(10.0),
            ingested_new: 2,
            filter_summary: vec!["armour.focus".into(), "ES>=357".into(), "+1 Minion".into()],
            listings: vec![
                LiveCompListing {
                    id: "c1".into(),
                    name: "Blight Ward".into(),
                    base_type: "Tasalian Focus".into(),
                    ilvl: 82,
                    price_amount: 8.0,
                    price_currency: "divine".into(),
                    price_div: 8.0,
                    price_label: "8d".into(),
                    indexed_utc: "2026-12-18T23:00:00Z".into(),
                    key_stats: "412 ES · i82".into(),
                },
            ],
        };

        save_cached_live_comps_atomic(&cache_path, &sample).expect("save cache");

        // Hit 10 minutes later (within 15-minute TTL)
        let hit = lookup_cached_live_comps(
            &cache_path,
            "0123456789abcdef",
            1_700_000_600,
            LIVE_COMPS_CACHE_TTL_SECS,
        )
        .expect("expected cache hit");
        assert!(hit.from_cache);
        assert_eq!(hit.elapsed_ms, 0.0);
        assert_eq!(hit.floor_div, Some(8.0));
        assert_eq!(hit.listings.len(), 1);

        // Miss 16 minutes later (expired)
        let miss = lookup_cached_live_comps(
            &cache_path,
            "0123456789abcdef",
            1_700_000_960,
            LIVE_COMPS_CACHE_TTL_SECS,
        );
        assert!(miss.is_none());
    }

    #[test]
    fn durable_jsonl_ingest_appends_raw_records_and_deduplicates_by_id() {
        let dir = TestDir::new("jsonl-ingest");
        let jsonl_path = live_comps_ingested_path(&dir.0);

        let mk_rec = |id: &str, amt: f64| IngestedLiveCompRecord {
            schema_version: LIVE_COMPS_SCHEMA_VERSION,
            ingested_at_utc: "2026-12-19T00:00:00Z".into(),
            league: "Conquerors of Wraeclast".into(),
            slot_key: "Focus".into(),
            query_hash: "0123456789abcdef".into(),
            id: id.into(),
            price_amount: amt,
            price_currency: "divine".into(),
            item: serde_json::json!({
                "rarity": "Rare",
                "baseType": "Tasalian Focus",
                "ilvl": 82,
                "explicitMods": ["+120 to maximum Energy Shield"]
            }),
            listing: serde_json::json!({
                "price": { "amount": amt, "currency": "divine" }
            }),
        };

        let n1 = append_ingested_live_comps(&jsonl_path, &[mk_rec("id-1", 8.0), mk_rec("id-2", 12.0)])
            .expect("first append");
        assert_eq!(n1, 2);

        // Second append with duplicate id-2 and new id-3 -> only id-3 appended
        let n2 = append_ingested_live_comps(&jsonl_path, &[mk_rec("id-2", 12.0), mk_rec("id-3", 15.0)])
            .expect("second append");
        assert_eq!(n2, 1);

        let raw = fs::read_to_string(&jsonl_path).unwrap();
        let lines: Vec<&str> = raw.lines().collect();
        assert_eq!(lines.len(), 3);
        let parsed0: IngestedLiveCompRecord = serde_json::from_str(lines[0]).unwrap();
        assert_eq!(parsed0.id, "id-1");
        assert_eq!(parsed0.item["baseType"], "Tasalian Focus");
    }
}
