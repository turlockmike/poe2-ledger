//! Live Trade2 Slot Surface (`live_surface_<slot>.json`) and `< 5µs` [`LiveSurfaceValuator`].
//!
//! Fetches a compact set of stratified live Trade2 queries (`status: securable`, `sort: price asc`,
//! `<= 4` stat filters, cross-process `trade2_rate_limit.json` pacing, 30-min disk TTL) and
//! builds an in-memory, outlier-resistant valuator implementing [`poe2_craft_solver::LeafValuator`].
//!
//! Zero hardcoded prices: all valuations derive from real fetched Trade2 listings normalized to
//! exact `Q20 + sockets × Greater Iron Rune` projected ES (`+28%` per socket with `Essence of Horror`,
//! `+18%` per socket without Horror).

#![forbid(unsafe_code)]

use crate::live_comps::{
    extract_listing_key_stats, load_trade2_rate_limit, save_trade2_rate_limit, strip_poe2_markup,
};
use crate::paths::{live_surface_path, trade2_rate_limit_path};
use crate::sheet::atomic_write_bytes;
use anyhow::{Context, Result, bail};
use chrono::Utc;
use poe2_craft_solver::parser::extract_midpoint_int;
use poe2_craft_solver::state::{
    CraftState, FAM_DESEC_CB, FAM_DESEC_RES_T1, FAM_DESEC_S, FAM_ELDRA_S, FAM_GOOD_CHAOS_RES,
    FAM_GOOD_INT, FAM_GOOD_RARITY, FAM_GOOD_RES, FAM_GOOD_RES_T1, FAM_MS, FLG_CRAFTED, FLG_FRAC,
    ItemMeta, LeafValuator, SLOT_BOOTS, mod_fam, mod_val, projected_es, slot_key_to_id,
};
use poe2_craft_solver::lookup_base;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::Path;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// Current schema version for `live_surface_<slot>.json`.
pub const LIVE_SURFACE_SCHEMA_VERSION: u32 = 1;

/// Default disk-cache TTL in seconds (30 minutes).
pub const LIVE_SURFACE_TTL_SECS: u64 = 1800;

const SURFACE_USER_AGENT: &str = "poe2-crafting-bench/2.0 (live-surface)";

// Verified PoE2 1.0 Trade2 stat IDs
const STAT_MOVEMENT_SPEED: &str = "pseudo.pseudo_increased_movement_speed";
const STAT_HORROR_CRAFT: &str = "crafted.stat_2081918629";

/// One parsed Trade2 listing normalized onto the `Q20 + sockets × Greater Iron` ES scale.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SurfaceListing {
    pub id: String,
    pub name: String,
    pub base_type: String,
    pub ilvl: u8,
    pub sockets: u8,
    pub ms: u8,
    pub has_horror: bool,
    pub has_cbf: bool,
    pub has_chill_imm: bool,
    pub has_cb_imm: bool,
    pub listed_es: f64,
    pub proj_es: f64,
    pub ele_res: f64,
    pub chaos_res: f64,
    pub int_attr: f64,
    pub rarity: f64,
    pub eff_res_score: f64,
    pub fractured: bool,
    pub crafted: bool,
    pub desecrated: bool,
    pub corrupted: bool,
    pub price_amount: f64,
    pub price_currency: String,
    pub price_div: f64,
    pub price_label: String,
    pub indexed_utc: String,
    pub key_stats: String,
    #[serde(default)]
    pub source_query: String,
}

/// Summary metadata for one Trade2 query executed while warming a slot surface.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SurfaceQueryMeta {
    pub tag: String,
    pub total_matches: u64,
    pub fetched_count: usize,
    #[serde(default)]
    pub search_id: String,
}

/// On-disk `live_surface_<slot>.json` payload (30-min TTL, atomic write).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct LiveSlotSurface {
    #[serde(default = "default_schema_version")]
    pub schema_version: u32,
    pub league: String,
    pub slot_key: String,
    pub slot_id: u8,
    pub fetched_at_utc: String,
    pub fetched_at_epoch_s: u64,
    pub chaos_per_div: f64,
    pub ex_per_div: f64,
    #[serde(default)]
    pub queries: Vec<SurfaceQueryMeta>,
    #[serde(default)]
    pub listings: Vec<SurfaceListing>,
}

/// One matching live Trade2 comp returned by [`LiveSurfaceValuator::matching_comps`].
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SurfaceCompMatch {
    pub id: String,
    pub name: String,
    pub base_type: String,
    pub price_div: f64,
    pub price_label: String,
    pub proj_es: f64,
    pub listed_es: f64,
    pub ms: u8,
    pub has_horror: bool,
    pub eff_res_score: f64,
    pub key_stats: String,
}

/// Summary stats for one `(sockets, ms_tier, has_horror)` stratum in a warmed surface.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct StratumSummary {
    pub label: String,
    pub count: usize,
    pub min_es: i32,
    pub max_es: i32,
    pub q25_div: f64,
    pub median_div: f64,
}

fn default_schema_version() -> u32 {
    LIVE_SURFACE_SCHEMA_VERSION
}

fn now_epoch_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn now_epoch_millis() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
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

fn convert_price_to_div(amount: f64, currency: &str, cpd: f64, epd: f64) -> f64 {
    let eff_cpd = if cpd.is_finite() && cpd > 0.0 { cpd } else { 22.5 };
    let eff_epd = if epd.is_finite() && epd > 0.0 { epd } else { 250.0 };
    match currency.trim().to_ascii_lowercase().as_str() {
        "divine" | "div" | "d" => amount,
        "chaos" | "c" => amount / eff_cpd,
        "exalted" | "ex" | "exalt" => amount / eff_epd,
        "mirror" => amount * 1000.0,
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

/// Load a persisted [`LiveSlotSurface`] from disk (ignoring TTL).
pub fn load_live_surface(path: &Path) -> Option<LiveSlotSurface> {
    let raw = fs::read_to_string(path).ok()?;
    let surf: LiveSlotSurface = serde_json::from_str(&raw).ok()?;
    if surf.listings.is_empty() {
        return None;
    }
    Some(surf)
}

/// Load a persisted [`LiveSlotSurface`] from disk only if it is within `ttl_secs`.
pub fn load_fresh_live_surface(
    path: &Path,
    now_epoch_s: u64,
    ttl_secs: u64,
) -> Option<LiveSlotSurface> {
    let surf = load_live_surface(path)?;
    if now_epoch_s.saturating_sub(surf.fetched_at_epoch_s) <= ttl_secs {
        Some(surf)
    } else {
        None
    }
}

/// Atomically write a [`LiveSlotSurface`] to disk.
pub fn save_live_surface_atomic(path: &Path, surface: &LiveSlotSurface) -> Result<()> {
    let bytes = serde_json::to_vec_pretty(surface).context("serialize live_surface JSON")?;
    atomic_write_bytes(path, &bytes)
}

/// Specification for one Trade2 query inside a slot surface profile.
struct SurfaceQuerySpec {
    tag: &'static str,
    max_fetch: usize,
    body: serde_json::Value,
}

fn boots_int_query_specs() -> Vec<SurfaceQuerySpec> {
    let make_body = |min_es: u64,
                     min_ms: Option<u64>,
                     max_ms: Option<u64>,
                     horror_mode: Option<bool>,
                     min_ilvl: Option<u64>,
                     fractured_false: bool|
     -> serde_json::Value {
        let mut equip_f = serde_json::Map::new();
        equip_f.insert("rune_sockets".into(), serde_json::json!({ "min": 2 }));
        if min_es > 0 {
            equip_f.insert("es".into(), serde_json::json!({ "min": min_es }));
        }

        let mut misc_f = serde_json::Map::new();
        misc_f.insert("corrupted".into(), serde_json::json!({ "option": "false" }));
        if fractured_false {
            misc_f.insert(
                "fractured_item".into(),
                serde_json::json!({ "option": "false" }),
            );
        }
        if let Some(il) = min_ilvl {
            misc_f.insert("ilvl".into(), serde_json::json!({ "min": il }));
        }

        let mut and_filters: Vec<serde_json::Value> = Vec::new();
        if min_ms.is_some() || max_ms.is_some() {
            let mut val = serde_json::Map::new();
            if let Some(mn) = min_ms {
                val.insert("min".into(), serde_json::json!(mn));
            }
            if let Some(mx) = max_ms {
                val.insert("max".into(), serde_json::json!(mx));
            }
            and_filters.push(serde_json::json!({
                "id": STAT_MOVEMENT_SPEED,
                "value": serde_json::Value::Object(val)
            }));
        }
        let mut stat_groups: Vec<serde_json::Value> = Vec::new();
        if horror_mode == Some(true) {
            and_filters.push(serde_json::json!({
                "id": STAT_HORROR_CRAFT,
                "value": { "min": 55 }
            }));
        }
        stat_groups.push(serde_json::json!({
            "type": "and",
            "filters": and_filters
        }));
        if horror_mode == Some(false) {
            stat_groups.push(serde_json::json!({
                "type": "not",
                "filters": [{ "id": STAT_HORROR_CRAFT }]
            }));
        }

        serde_json::json!({
            "query": {
                "status": { "option": "securable" },
                "stats": stat_groups,
                "filters": {
                    "type_filters": {
                        "filters": {
                            "category": { "option": "armour.boots" },
                            "rarity": { "option": "nonunique" }
                        }
                    },
                    "equipment_filters": {
                        "filters": serde_json::Value::Object(equip_f)
                    },
                    "misc_filters": {
                        "filters": serde_json::Value::Object(misc_f)
                    }
                }
            },
            "sort": { "price": "asc" }
        })
    };

    vec![
        SurfaceQuerySpec {
            tag: "s2_ms35_horror_es175",
            max_fetch: 30,
            body: make_body(175, Some(35), None, Some(true), None, false),
        },
        SurfaceQuerySpec {
            tag: "s2_ms35_horror_es275",
            max_fetch: 30,
            body: make_body(275, Some(35), None, Some(true), None, false),
        },
        SurfaceQuerySpec {
            tag: "s2_ms35_nohorror_es190",
            max_fetch: 20,
            body: make_body(190, Some(35), None, Some(false), None, false),
        },
        SurfaceQuerySpec {
            tag: "s2_ms30_horror_es170",
            max_fetch: 20,
            body: make_body(170, Some(30), Some(34), Some(true), None, false),
        },
        SurfaceQuerySpec {
            tag: "s2_ms25_horror_es170",
            max_fetch: 20,
            body: make_body(170, Some(25), Some(29), Some(true), None, false),
        },
        SurfaceQuerySpec {
            tag: "s2_i82_base_floor",
            max_fetch: 20,
            body: {
                let mut b = make_body(55, None, None, None, Some(82), true);
                if let Some(ef) = b
                    .get_mut("query")
                    .and_then(|q| q.get_mut("filters"))
                    .and_then(|f| f.get_mut("equipment_filters"))
                    .and_then(|e| e.get_mut("filters"))
                    .and_then(|m| m.as_object_mut())
                {
                    ef.insert("ar".into(), serde_json::json!({ "max": 0 }));
                    ef.insert("ev".into(), serde_json::json!({ "max": 0 }));
                }
                b
            },
        },
    ]
}

fn parse_rate_limit_headers(headers: &ureq::http::HeaderMap) -> (Option<u64>, u64) {
    let retry_after = headers
        .get("retry-after")
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.trim().parse::<u64>().ok());

    let mut pace_ms = 900u64;
    let state = headers
        .get("x-rate-limit-ip-state")
        .and_then(|v| v.to_str().ok());
    let limit = headers
        .get("x-rate-limit-ip")
        .and_then(|v| v.to_str().ok());
    if let (Some(st), Some(lim)) = (state, limit) {
        for (s_part, l_part) in st.split(',').zip(lim.split(',')) {
            let s_nums: Vec<u64> = s_part.split(':').filter_map(|x| x.parse().ok()).collect();
            let l_nums: Vec<u64> = l_part.split(':').filter_map(|x| x.parse().ok()).collect();
            if s_nums.len() >= 2 && l_nums.len() >= 2 && l_nums[0] > 0 {
                let used = s_nums[0];
                let max_hits = l_nums[0];
                let window_s = l_nums[1];
                if used + 1 >= max_hits {
                    pace_ms = pace_ms.max(window_s.min(12) * 1000);
                } else if used * 4 >= max_hits * 3 {
                    pace_ms = pace_ms.max(2200);
                }
            }
        }
    }
    (retry_after, pace_ms)
}

fn wait_for_rate_limit(rl_path: &Path, min_pace_ms: u64) -> Result<()> {
    let rl = load_trade2_rate_limit(rl_path);
    let now_ms = now_epoch_millis();
    if rl.retry_after_epoch_ms > now_ms {
        let rem_ms = rl.retry_after_epoch_ms - now_ms;
        if rem_ms > 20_000 {
            bail!("HTTP 429 cooldown ({}s remaining)", rem_ms.div_ceil(1000));
        }
        std::thread::sleep(Duration::from_millis(rem_ms));
    } else if rl.next_allowed_epoch_ms > now_ms {
        let wait_ms = (rl.next_allowed_epoch_ms - now_ms).min(15_000);
        std::thread::sleep(Duration::from_millis(wait_ms));
    } else if min_pace_ms > 0 {
        let _ = min_pace_ms;
    }
    Ok(())
}

fn record_pace(rl_path: &Path, pace_ms: u64, retry_after_secs: Option<u64>) {
    let now_ms = now_epoch_millis();
    let mut rl = load_trade2_rate_limit(rl_path);
    rl.next_allowed_epoch_ms = rl.next_allowed_epoch_ms.max(now_ms.saturating_add(pace_ms));
    if let Some(secs) = retry_after_secs {
        rl.retry_after_epoch_ms = rl
            .retry_after_epoch_ms
            .max(now_ms.saturating_add(secs.saturating_mul(1000)));
    }
    save_trade2_rate_limit(rl_path, &rl);
}

/// Extract normalized [`SurfaceListing`] from one GGG Trade2 `/fetch` result JSON object.
pub fn parse_trade2_surface_entry(
    entry: &serde_json::Value,
    chaos_per_div: f64,
    ex_per_div: f64,
    source_query: &str,
) -> Option<SurfaceListing> {
    let id = entry.get("id")?.as_str()?.to_string();
    let item = entry.get("item")?;
    let listing = entry.get("listing")?;
    let price = listing.get("price")?;
    let amount = price.get("amount")?.as_f64()?;
    let currency = price.get("currency")?.as_str()?.to_string();
    if !amount.is_finite() || amount <= 0.0 {
        return None;
    }
    let price_div = convert_price_to_div(amount, &currency, chaos_per_div, ex_per_div);
    if !price_div.is_finite() || price_div <= 0.0 || price_div > 500.0 {
        return None;
    }
    let corrupted = item
        .get("corrupted")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    if corrupted {
        return None;
    }

    let name = strip_poe2_markup(item.get("name").and_then(|v| v.as_str()).unwrap_or(""))
        .trim()
        .to_string();
    let base_type = strip_poe2_markup(item.get("baseType").and_then(|v| v.as_str()).unwrap_or(""))
        .trim()
        .to_string();
    let ilvl = item.get("ilvl").and_then(|v| v.as_u64()).unwrap_or(0).min(100) as u8;
    let sockets = item
        .get("sockets")
        .and_then(|v| v.as_array())
        .map(|a| a.len().min(6) as u8)
        .unwrap_or(0);
    let mut fractured = item
        .get("fractured")
        .and_then(|v| v.as_bool())
        .unwrap_or(false)
        || item
            .get("fracturedMods")
            .and_then(|v| v.as_array())
            .is_some_and(|a| !a.is_empty())
        || item
            .get("extended")
            .and_then(|e| e.get("hashes"))
            .and_then(|h| h.get("fractured"))
            .and_then(|v| v.as_array())
            .is_some_and(|a| !a.is_empty());
    let mut crafted = item
        .get("craftedMods")
        .and_then(|v| v.as_array())
        .is_some_and(|a| !a.is_empty())
        || item
            .get("extended")
            .and_then(|e| e.get("hashes"))
            .and_then(|h| h.get("crafted"))
            .and_then(|v| v.as_array())
            .is_some_and(|a| !a.is_empty());
    let mut desecrated = item
        .get("desecratedMods")
        .and_then(|v| v.as_array())
        .is_some_and(|a| !a.is_empty())
        || item
            .get("extended")
            .and_then(|e| e.get("hashes"))
            .and_then(|h| h.get("desecrated"))
            .and_then(|v| v.as_array())
            .is_some_and(|a| !a.is_empty());

    let listed_es = item
        .get("extended")
        .and_then(|e| e.get("es"))
        .and_then(|v| v.as_f64())
        .unwrap_or(0.0);
    let listed_ev = item
        .get("extended")
        .and_then(|e| e.get("ev"))
        .and_then(|v| v.as_f64())
        .unwrap_or(0.0);
    let listed_ar = item
        .get("extended")
        .and_then(|e| e.get("ar"))
        .and_then(|v| v.as_f64())
        .unwrap_or(0.0);
    // Keep pure ES boots for the Boots (INT) surface (skip hybrid AR/ES or EV/ES bases)
    if source_query.starts_with("s2_") && (listed_ev > 0.0 || listed_ar > 0.0) {
        return None;
    }

    // Collect explicit / desecrated / fractured / crafted mod lines (EXCLUDING runeMods so
    // socketed Resistance Runes do not inflate eff_res_score or distort projected ES!).
    // Note: GGG PoE2 1.0 Trade2 returns mod entries as either strings OR `{ "description": "..." }` objects.
    let mut flat_es = 0i32;
    let mut inc_es = 0i32;
    let mut ms = 0u8;
    let mut has_horror = false;
    let mut has_cbf = false;
    let mut has_chill_imm = false;
    let mut has_cb_imm = false;
    let mut ele_res = 0.0f64;
    let mut chaos_res = 0.0f64;
    let mut int_attr = 0.0f64;
    let mut rarity = 0.0f64;

    for field in [
        "explicitMods",
        "desecratedMods",
        "fracturedMods",
        "craftedMods",
    ] {
        let Some(arr) = item.get(field).and_then(|v| v.as_array()) else {
            continue;
        };
        for mv in arr {
            if let Some(dom) = mv.get("domain").and_then(|d| d.as_str()) {
                match dom {
                    "fractured" => fractured = true,
                    "crafted" => crafted = true,
                    "desecrated" => desecrated = true,
                    _ => {}
                }
            }
            if mv
                .get("flags")
                .and_then(|f| f.get("fractured"))
                .and_then(|v| v.as_bool())
                .unwrap_or(false)
            {
                fractured = true;
            }
            let Some(raw) = mv
                .as_str()
                .or_else(|| mv.get("description").and_then(|d| d.as_str()))
            else {
                continue;
            };
            let clean = strip_poe2_markup(raw);
            for line in clean.split('\n') {
                let low = line.trim().to_ascii_lowercase();
                if low.is_empty() {
                    continue;
                }
                let v = extract_midpoint_int(&low) as f64;
                if low.contains("effect of socketed augment") {
                    if v >= 50.0 || v == 0.0 {
                        has_horror = true;
                    }
                    continue;
                }
                if low.contains("cannot be frozen") {
                    has_cbf = true;
                    continue;
                }
                if low.contains("immune to chill") {
                    has_chill_imm = true;
                    continue;
                }
                if low.contains("corrupted blood") {
                    has_cb_imm = true;
                    continue;
                }
                if low.contains("increased movement speed") && !low.contains("minion") {
                    ms = ms.max((v.round() as u8).min(60));
                    continue;
                }
                if low.contains("to maximum energy shield")
                    && !low.contains("increased")
                    && !low.contains("minion")
                {
                    flat_es += v.round() as i32;
                    continue;
                }
                if low.contains("increased energy shield")
                    && !low.contains("recharge")
                    && !low.contains("minion")
                    && !low.contains("maximum")
                {
                    inc_es += v.round() as i32;
                    continue;
                }
                if !low.contains("minion") && !low.contains("enemies") && !low.contains("penetrates")
                {
                    if low.contains("to all elemental resistances") {
                        ele_res += 3.0 * v;
                    } else if low.contains("and chaos resistance") {
                        ele_res += v;
                        chaos_res += v;
                    } else if low.contains("to fire resistance")
                        || low.contains("to cold resistance")
                        || low.contains("to lightning resistance")
                    {
                        ele_res += v;
                    } else if low.contains("to chaos resistance") {
                        chaos_res += v;
                    }
                }
                if low.contains("to all attributes") {
                    int_attr += 2.5 * v;
                } else if low.contains("to intelligence")
                    || low.contains("to strength")
                    || low.contains("to dexterity")
                {
                    int_attr += v;
                }
                if low.contains("increased rarity of items found") {
                    rarity += v;
                }
            }
        }
    }

    // Exact Q20 + sockets * Greater Iron Rune ES projection (+28% per socket w/ Horror, +18% w/o Horror)
    let per_rune = if has_horror { 28 } else { 18 };
    let rune_inc = (sockets as i32) * per_rune;
    let proj_es = if let Some(spec) = lookup_base(&base_type).filter(|s| s.es > 0.0) {
        let base_es = spec.es.round() as i32;
        (((base_es + flat_es) as f64) * (1.0 + ((inc_es + rune_inc) as f64) * 0.01) * 1.20)
            .round()
    } else if listed_es > 0.0 {
        // Fallback when base is not in base_items table: adjust observed ES if rune ES was missing
        let mut obs_rune_es = 0i32;
        if let Some(arr) = item.get("runeMods").and_then(|v| v.as_array()) {
            for rv in arr {
                if let Some(rs) = rv
                    .as_str()
                    .or_else(|| rv.get("description").and_then(|d| d.as_str()))
                {
                    let rl = strip_poe2_markup(rs).to_ascii_lowercase();
                    if rl.contains("increased") && rl.contains("energy shield") {
                        obs_rune_es += extract_midpoint_int(&rl) as i32;
                    }
                }
            }
        }
        let denom = 1.0 + ((inc_es + obs_rune_es) as f64) * 0.01;
        let numer = 1.0 + ((inc_es + rune_inc) as f64) * 0.01;
        if denom > 0.1 {
            (listed_es * numer / denom).round()
        } else {
            listed_es.round()
        }
    } else {
        0.0
    };

    let eff_res_score = ele_res
        + 2.0 * chaos_res
        + 0.8 * int_attr
        + 1.5 * rarity
        + if has_cbf { 20.0 } else { 0.0 }
        + if has_cb_imm { 20.0 } else { 0.0 };

    let indexed_utc = listing
        .get("indexed")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let key_stats = extract_listing_key_stats(item, ilvl);

    Some(SurfaceListing {
        id,
        name,
        base_type,
        ilvl,
        sockets,
        ms,
        has_horror,
        has_cbf,
        has_chill_imm,
        has_cb_imm,
        listed_es: listed_es.round(),
        proj_es,
        ele_res,
        chaos_res,
        int_attr,
        rarity,
        eff_res_score: (eff_res_score * 10.0).round() * 0.1,
        fractured,
        crafted: crafted || has_horror,
        desecrated,
        corrupted,
        price_amount: amount,
        price_currency: currency.clone(),
        price_div: (price_div * 1000.0).round() * 0.001,
        price_label: format_price_label(amount, &currency),
        indexed_utc,
        key_stats,
        source_query: source_query.to_string(),
    })
}

/// Warm (or load fresh from disk cache) the Live Trade2 Slot Surface for `"Boots (INT)"`.
///
/// Uses cross-process `trade2_rate_limit.json` pacing, `X-Rate-Limit-Ip-State` / `Retry-After`,
/// and graceful fallback to stale disk cache if rate-limited.
pub fn warm_boots_int_surface(
    league: &str,
    league_dir: &Path,
    chaos_per_div: f64,
    ex_per_div: f64,
    force: bool,
) -> Result<LiveSlotSurface> {
    warm_slot_surface("Boots (INT)", league, league_dir, chaos_per_div, ex_per_div, force)
}

/// Warm (or load fresh from disk cache) a Live Trade2 Slot Surface for `slot_key`.
pub fn warm_slot_surface(
    slot_key: &str,
    league: &str,
    league_dir: &Path,
    chaos_per_div: f64,
    ex_per_div: f64,
    force: bool,
) -> Result<LiveSlotSurface> {
    let slot_id = slot_key_to_id(slot_key);
    let specs = if slot_id == SLOT_BOOTS {
        boots_int_query_specs()
    } else {
        bail!("Live Trade2 surface warming is not yet configured for slot '{slot_key}' (currently supported: Boots (INT))");
    };

    let surf_path = live_surface_path(league_dir, slot_key);
    let rl_path = trade2_rate_limit_path(league_dir);
    let now_s = now_epoch_secs();

    if !force
        && let Some(fresh) = load_fresh_live_surface(&surf_path, now_s, LIVE_SURFACE_TTL_SECS)
    {
        return Ok(fresh);
    }

    let eff_league = if league.trim().is_empty() {
        "Conquerors of Wraeclast"
    } else {
        league.trim()
    };
    let league_enc = url_encode_segment(eff_league);
    let search_url = format!("https://www.pathofexile.com/api/trade2/search/poe2/{league_enc}");

    let agent = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(20)))
        .http_status_as_error(false)
        .build()
        .new_agent();

    let mut seen_ids: HashSet<String> = HashSet::new();
    let mut listings: Vec<SurfaceListing> = Vec::new();
    let mut queries_meta: Vec<SurfaceQueryMeta> = Vec::new();
    let mut hit_rate_limit = false;

    for (q_idx, spec) in specs.iter().enumerate() {
        if let Err(e) = wait_for_rate_limit(&rl_path, 2600) {
            if !listings.is_empty() {
                hit_rate_limit = true;
                break;
            }
            if let Some(stale) = load_live_surface(&surf_path) {
                return Ok(stale);
            }
            return Err(e);
        }
        if q_idx > 0 {
            std::thread::sleep(Duration::from_millis(2400));
        }

        let mut search_resp = None;
        for attempt in 0..2u8 {
            let resp = match agent
                .post(&search_url)
                .header("User-Agent", SURFACE_USER_AGENT)
                .header("Accept", "application/json")
                .send_json(&spec.body)
            {
                Ok(r) => r,
                Err(err) => {
                    if !listings.is_empty() {
                        hit_rate_limit = true;
                        break;
                    }
                    if let Some(stale) = load_live_surface(&surf_path) {
                        return Ok(stale);
                    }
                    return Err(err).context("Trade2 surface search POST failed");
                }
            };
            let status = resp.status().as_u16();
            let (ra_opt, pace_ms) = parse_rate_limit_headers(resp.headers());
            if status == 429 {
                let ra_secs = ra_opt.unwrap_or(10).max(1);
                let rl_st = resp
                    .headers()
                    .get("x-rate-limit-ip-state")
                    .and_then(|v| v.to_str().ok())
                    .unwrap_or("-");
                eprintln!(
                    "[live_surface] 429 on search '{}' (Retry-After={}s, ip-state={})",
                    spec.tag, ra_secs, rl_st
                );
                if ra_secs <= 12 && attempt == 0 {
                    record_pace(&rl_path, ra_secs * 1000, None);
                    std::thread::sleep(Duration::from_secs(ra_secs));
                    continue;
                }
                record_pace(&rl_path, pace_ms, Some(ra_secs));
                hit_rate_limit = true;
                break;
            }
            record_pace(&rl_path, pace_ms.max(2200), None);
            search_resp = Some(resp);
            break;
        }
        if hit_rate_limit {
            break;
        }
        let Some(mut search_resp) = search_resp else {
            continue;
        };
        if search_resp.status().as_u16() >= 400 {
            continue;
        }
        let Ok(search_json) = search_resp.body_mut().read_json::<serde_json::Value>() else {
            continue;
        };

        let search_id = search_json
            .get("id")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        let total_matches = search_json
            .get("total")
            .and_then(|v| v.as_u64())
            .unwrap_or(0);
        let ids: Vec<String> = search_json
            .get("result")
            .and_then(|v| v.as_array())
            .map(|arr| {
                arr.iter()
                    .filter_map(|v| v.as_str().map(String::from))
                    .take(spec.max_fetch)
                    .collect()
            })
            .unwrap_or_default();

        let mut fetched_here = 0usize;
        if !search_id.is_empty() && !ids.is_empty() {
            for chunk in ids.chunks(10) {
                if wait_for_rate_limit(&rl_path, 1100).is_err() {
                    hit_rate_limit = true;
                    break;
                }
                std::thread::sleep(Duration::from_millis(950));
                let fetch_url = format!(
                    "https://www.pathofexile.com/api/trade2/fetch/{}?query={search_id}&realm=poe2",
                    chunk.join(",")
                );
                let mut fetch_resp = None;
                for attempt in 0..2u8 {
                    let Ok(resp) = agent
                        .get(&fetch_url)
                        .header("User-Agent", SURFACE_USER_AGENT)
                        .header("Accept", "application/json")
                        .call()
                    else {
                        break;
                    };
                    let f_status = resp.status().as_u16();
                    let (ra_opt, pace_ms) = parse_rate_limit_headers(resp.headers());
                    if f_status == 429 {
                        let ra_secs = ra_opt.unwrap_or(10).max(1);
                        let rl_st = resp
                            .headers()
                            .get("x-rate-limit-ip-state")
                            .and_then(|v| v.to_str().ok())
                            .unwrap_or("-");
                        eprintln!(
                            "[live_surface] 429 on fetch '{}' (Retry-After={}s, ip-state={})",
                            spec.tag, ra_secs, rl_st
                        );
                        if ra_secs <= 12 && attempt == 0 {
                            record_pace(&rl_path, ra_secs * 1000, None);
                            std::thread::sleep(Duration::from_secs(ra_secs));
                            continue;
                        }
                        record_pace(&rl_path, pace_ms, Some(ra_secs));
                        hit_rate_limit = true;
                        break;
                    }
                    record_pace(&rl_path, pace_ms.max(1100), None);
                    fetch_resp = Some(resp);
                    break;
                }
                if hit_rate_limit {
                    break;
                }
                let Some(mut fetch_resp) = fetch_resp else {
                    break;
                };
                if fetch_resp.status().as_u16() >= 400 {
                    continue;
                }
                let Ok(fetch_json) = fetch_resp.body_mut().read_json::<serde_json::Value>() else {
                    continue;
                };
                if let Some(arr) = fetch_json.get("result").and_then(|v| v.as_array()) {
                    for entry in arr {
                        if let Some(sl) = parse_trade2_surface_entry(
                            entry,
                            chaos_per_div,
                            ex_per_div,
                            spec.tag,
                        ) {
                            fetched_here += 1;
                            if seen_ids.insert(sl.id.clone()) {
                                listings.push(sl);
                            }
                        }
                    }
                }
            }
        }

        queries_meta.push(SurfaceQueryMeta {
            tag: spec.tag.to_string(),
            total_matches,
            fetched_count: fetched_here,
            search_id,
        });
        if hit_rate_limit {
            break;
        }
    }

    // If a later query hit 429 after earlier queries already fetched fresh listings, preserve the
    // fresh listings and merge any missing strata from existing disk cache!
    if hit_rate_limit
        && !listings.is_empty()
        && let Some(prev) = load_live_surface(&surf_path)
    {
        for old in prev.listings {
            if (old.ms > 0 || old.source_query == "s2_i82_base_floor") && seen_ids.insert(old.id.clone()) {
                listings.push(old);
            }
        }
    }

    if listings.is_empty() {
        if let Some(stale) = load_live_surface(&surf_path) {
            return Ok(stale);
        }
        bail!("Live Trade2 surface warming returned 0 listings for {slot_key}");
    }

    let surface = LiveSlotSurface {
        schema_version: LIVE_SURFACE_SCHEMA_VERSION,
        league: eff_league.to_string(),
        slot_key: slot_key.to_string(),
        slot_id,
        fetched_at_utc: Utc::now().format("%Y-%m-%dT%H:%M:%SZ").to_string(),
        fetched_at_epoch_s: now_epoch_secs(),
        chaos_per_div,
        ex_per_div,
        queries: queries_meta,
        listings,
    };
    save_live_surface_atomic(&surf_path, &surface)?;
    Ok(surface)
}

// =========================================================================
// Fast (< 5µs) Outlier-Resistant LiveSurfaceValuator
// =========================================================================

#[derive(Copy, Clone, Debug)]
struct CompactPoint {
    proj_es: f64,
    eff_res: f64,
    price_div: f64,
    #[allow(dead_code)]
    crafted: bool,
    #[allow(dead_code)]
    fractured: bool,
    listing_idx: usize,
}

#[derive(Copy, Clone, Eq, PartialEq, Hash, Debug)]
struct StratumKey {
    sockets: u8,
    ms_tier: u8,
    has_horror: bool,
}

#[inline]
fn bucket_ms(ms: u8) -> u8 {
    if ms >= 35 {
        35
    } else if ms >= 30 {
        30
    } else if ms >= 25 {
        25
    } else {
        0
    }
}

/// Zero-allocation stack-sorted robust quantile on up to 64 `(price_div, weight)` samples
/// with lowball-snipe & troll-high trimming.
///
/// Trade2 listings are unsold survivors (survivorship bias), so the true clearing/selling band
/// sits at `q18` (fast sell) .. `q28` (fair list), NOT the unsold median (`q50`).
fn robust_weighted_quantiles(pts: &[(f64, f64)]) -> (f64, f64) {
    if pts.is_empty() {
        return (0.0, 0.0);
    }
    if pts.len() == 1 {
        let p = pts[0].0;
        return (p * 0.85, p);
    }

    let mut buf = [(0.0f64, 0.0f64); 64];
    let mut n = 0usize;
    for &(p, w) in pts {
        if p.is_finite() && p > 0.0 && w.is_finite() && w > 0.0 {
            if n < buf.len() {
                buf[n] = (p, w);
                n += 1;
            } else {
                break;
            }
        }
    }
    if n == 0 {
        return (0.0, 0.0);
    }
    let slice = &mut buf[..n];
    slice.sort_by(|a, b| a.0.total_cmp(&b.0));

    // 1. Protect against lone 1d snipe / price-fixer outlier dragging a 10–15d stratum down!
    let mut start = 0usize;
    if n >= 4 && slice[0].0 < slice[1].0 * 0.55 {
        start = 1;
    }
    let mut end = n;
    // 2. Drop extreme mirror/troll high outliers (> 3.0x raw median)
    if end - start >= 4 {
        let raw_med = slice[start + (end - start) / 2].0;
        let cap = raw_med * 3.0;
        let mut new_end = end;
        while new_end > start + 3 && slice[new_end - 1].0 > cap {
            new_end -= 1;
        }
        end = new_end;
    }

    let cleaned = &slice[start..end];
    let tot_w: f64 = cleaned.iter().map(|&(_, w)| w).sum();
    if tot_w <= 0.0 {
        let m = cleaned[cleaned.len() / 2].0;
        return (m * 0.85, m);
    }

    // Smooth piecewise-linear weighted quantile (eliminates jumpiness on small neighbor sets)
    let w_quantile = |q: f64| -> f64 {
        let target = q * tot_w;
        let mut acc = 0.0f64;
        for i in 0..cleaned.len() {
            let (p, w) = cleaned[i];
            let next_acc = acc + w;
            if next_acc >= target {
                if i == 0 || w <= 0.0 {
                    return p;
                }
                let prev_p = cleaned[i - 1].0;
                let frac = ((target - acc) / w).clamp(0.0, 1.0);
                return prev_p + frac * (p - prev_p);
            }
            acc = next_acc;
        }
        cleaned.last().map(|x| x.0).unwrap_or(0.0)
    };

    // Survivorship-bias-aware clearing quantiles: q25 (fast sell) & q39 (fair list)
    let q_fast = if cleaned.len() >= 4 {
        w_quantile(0.25).max(cleaned[0].0 * 0.90)
    } else {
        w_quantile(0.25)
    };
    let q_fair = w_quantile(0.39).max(q_fast);
    (q_fast, q_fair)
}

/// Fast, zero-hardcoded-price Trade2 Slot Surface valuator implementing [`LeafValuator`].
pub struct LiveSurfaceValuator {
    slot_id: u8,
    surface: LiveSlotSurface,
    strata: HashMap<StratumKey, Vec<CompactPoint>>,
    /// Empirical `P(no_horror) / P(horror)` ratio computed directly from live surface strata.
    horror_discount_ratio: f64,
    /// Robust live floor (in Divines) for clean unfractured 2S i82+ bases (`ms < 25`).
    clean_base_floor_div: f64,
    /// Empirical ES-vs-price log-slope per stratum (Divines growth per +100 ES).
    stratum_es_slope: HashMap<StratumKey, f64>,
    /// Minimum observed `proj_es` anchor per stratum (for smooth decay below stratum min ES).
    stratum_min_es: HashMap<StratumKey, f64>,
}

impl LiveSurfaceValuator {
    /// Build a fast valuator from a warmed [`LiveSlotSurface`].
    pub fn from_surface(surface: LiveSlotSurface) -> Self {
        let slot_id = surface.slot_id;
        let mut strata: HashMap<StratumKey, Vec<CompactPoint>> = HashMap::new();
        let mut base_prices: Vec<(f64, f64)> = Vec::new();

        for (idx, l) in surface.listings.iter().enumerate() {
            if l.corrupted || !l.price_div.is_finite() || l.price_div <= 0.0 {
                continue;
            }
            if !l.fractured
                && !l.crafted
                && l.ilvl >= 82
                && l.sockets >= 2
                && (l.source_query == "s2_i82_base_floor" || l.ms < 25)
            {
                base_prices.push((l.price_div, 1.0));
            }
            let ms_tier = bucket_ms(l.ms);
            if ms_tier > 0 && l.proj_es >= 100.0 {
                let key = StratumKey {
                    sockets: l.sockets.min(2),
                    ms_tier,
                    has_horror: l.has_horror,
                };
                strata.entry(key).or_default().push(CompactPoint {
                    proj_es: l.proj_es,
                    eff_res: l.eff_res_score,
                    price_div: l.price_div,
                    crafted: l.crafted,
                    fractured: l.fractured,
                    listing_idx: idx,
                });
            }
        }

        let mut stratum_es_slope: HashMap<StratumKey, f64> = HashMap::new();
        let mut stratum_min_es: HashMap<StratumKey, f64> = HashMap::new();

        for (key, pts) in &mut strata {
            pts.sort_by(|a, b| a.proj_es.total_cmp(&b.proj_es));
            if !pts.is_empty() {
                // Anchor min_es at 10th percentile of stratum ES so 1 outlier low-ES listing doesn't skew decay
                let p10_idx = (pts.len() / 10).min(pts.len() - 1);
                stratum_min_es.insert(*key, pts[p10_idx].proj_es.max(150.0));
            }
            // Compute empirical log-price slope across ES from lower third vs upper third of stratum
            if pts.len() >= 8 {
                let third = pts.len() / 3;
                let lo_es: f64 =
                    pts[..third].iter().map(|p| p.proj_es).sum::<f64>() / (third as f64);
                let hi_es: f64 = pts[pts.len() - third..]
                    .iter()
                    .map(|p| p.proj_es)
                    .sum::<f64>()
                    / (third as f64);
                let lo_pw: Vec<(f64, f64)> = pts[..third].iter().map(|p| (p.price_div, 1.0)).collect();
                let hi_pw: Vec<(f64, f64)> = pts[pts.len() - third..]
                    .iter()
                    .map(|p| (p.price_div, 1.0))
                    .collect();
                let (_, lo_p) = robust_weighted_quantiles(&lo_pw);
                let (_, hi_p) = robust_weighted_quantiles(&hi_pw);
                let d_es = (hi_es - lo_es).max(20.0);
                if lo_p > 0.1 && hi_p > lo_p {
                    let slope = ((hi_p / lo_p).ln() / d_es).clamp(0.002, 0.015);
                    stratum_es_slope.insert(*key, slope);
                } else {
                    stratum_es_slope.insert(*key, 0.006);
                }
            } else {
                stratum_es_slope.insert(*key, 0.006);
            }
        }

        // Clean 2S i82+ base floor from live base query (trimmed floor)
        let clean_base_floor_div = if !base_prices.is_empty() {
            let (q22, _) = robust_weighted_quantiles(&base_prices);
            q22.max(0.05)
        } else {
            0.0
        };

        // Empirical Horror discount ratio from live 2S 35% MS NO-Horror vs Horror strata around ES 195-245
        let horror_discount_ratio = {
            let k_h = StratumKey {
                sockets: 2,
                ms_tier: 35,
                has_horror: true,
            };
            let k_nh = StratumKey {
                sockets: 2,
                ms_tier: 35,
                has_horror: false,
            };
            match (strata.get(&k_h), strata.get(&k_nh)) {
                (Some(h_pts), Some(nh_pts)) if h_pts.len() >= 4 && nh_pts.len() >= 4 => {
                    let h_mid: Vec<(f64, f64)> = h_pts
                        .iter()
                        .filter(|p| (185.0..=260.0).contains(&p.proj_es))
                        .map(|p| (p.price_div, 1.0))
                        .collect();
                    let nh_mid: Vec<(f64, f64)> = nh_pts
                        .iter()
                        .filter(|p| (185.0..=260.0).contains(&p.proj_es))
                        .map(|p| (p.price_div, 1.0))
                        .collect();
                    let (_, hp) = robust_weighted_quantiles(if h_mid.len() >= 3 {
                        &h_mid
                    } else {
                        &[]
                    });
                    let (_, nhp) = robust_weighted_quantiles(if nh_mid.len() >= 3 {
                        &nh_mid
                    } else {
                        &[]
                    });
                    if hp > 0.5 && nhp > 0.1 {
                        (nhp / hp).clamp(0.30, 0.72)
                    } else {
                        0.50
                    }
                }
                _ => 0.50,
            }
        };

        Self {
            slot_id,
            surface,
            strata,
            horror_discount_ratio,
            clean_base_floor_div,
            stratum_es_slope,
            stratum_min_es,
        }
    }

    /// Pure in-memory constructor for unit tests (zero disk/network I/O).
    pub fn from_listings(slot_key: &str, listings: Vec<SurfaceListing>) -> Self {
        let surface = LiveSlotSurface {
            schema_version: LIVE_SURFACE_SCHEMA_VERSION,
            league: "Test".into(),
            slot_key: slot_key.to_string(),
            slot_id: slot_key_to_id(slot_key),
            fetched_at_utc: String::new(),
            fetched_at_epoch_s: 0,
            chaos_per_div: 22.5,
            ex_per_div: 250.0,
            queries: Vec::new(),
            listings,
        };
        Self::from_surface(surface)
    }

    pub fn surface(&self) -> &LiveSlotSurface {
        &self.surface
    }

    pub fn clean_base_floor_div(&self) -> f64 {
        self.clean_base_floor_div
    }

    pub fn horror_discount_ratio(&self) -> f64 {
        self.horror_discount_ratio
    }

    /// True if this valuator covers `(meta.slot_id, meta.sockets)` with real live strata.
    pub fn covers_item(&self, meta: &ItemMeta) -> bool {
        meta.slot_id == self.slot_id && meta.sockets >= 2 && !self.strata.is_empty()
    }

    /// Summarize all populated strata in this surface for terminal diagnostics.
    pub fn strata_summaries(&self) -> Vec<StratumSummary> {
        let mut keys: Vec<StratumKey> = self.strata.keys().copied().collect();
        keys.sort_by_key(|k| (std::cmp::Reverse(k.sockets), std::cmp::Reverse(k.ms_tier), std::cmp::Reverse(k.has_horror)));
        let mut out = Vec::with_capacity(keys.len());
        for k in keys {
            let pts = &self.strata[&k];
            if pts.is_empty() {
                continue;
            }
            let pw: Vec<(f64, f64)> = pts.iter().map(|p| (p.price_div, 1.0)).collect();
            let (q25, med) = robust_weighted_quantiles(&pw);
            let h_tag = if k.has_horror { "Horror" } else { "NO-Horror" };
            out.push(StratumSummary {
                label: format!("{}S · {}% MS · {}", k.sockets, k.ms_tier, h_tag),
                count: pts.len(),
                min_es: pts.first().map(|p| p.proj_es.round() as i32).unwrap_or(0),
                max_es: pts.last().map(|p| p.proj_es.round() as i32).unwrap_or(0),
                q25_div: (q25 * 100.0).round() * 0.01,
                median_div: (med * 100.0).round() * 0.01,
            });
        }
        out
    }

    /// Extract `(proj_es, ms_tier, has_horror, eff_res_score, fractured, crafted)` from a solver state.
    #[inline]
    fn extract_state_stats(st: &CraftState, meta: &ItemMeta) -> (f64, u8, bool, f64, bool, bool) {
        let proj_es = projected_es(st, meta, false) as f64;
        let has_horror = st.has_horror();
        let flg = st.flags_union();
        let fractured = meta.fractured_item || (flg & FLG_FRAC) != 0;
        let crafted = (flg & FLG_CRAFTED) != 0;

        let mut ms = 0u8;
        let mut ele_res = 0.0f64;
        let mut chaos_res = 0.0f64;
        let mut int_attr = 0.0f64;
        let mut rarity = 0.0f64;
        let mut has_cbf = false;
        let mut has_cb = false;

        for i in 0..(st.len as usize) {
            let m = st.mods[i];
            let f = mod_fam(m);
            let v = mod_val(m) as f64;
            match f {
                FAM_MS => ms = ms.max(mod_val(m).min(60) as u8),
                FAM_GOOD_RES | FAM_GOOD_RES_T1 | FAM_DESEC_RES_T1 => ele_res += v,
                FAM_GOOD_CHAOS_RES => chaos_res += v,
                FAM_DESEC_S => {
                    let rv = if v > 0.0 { v } else { 15.0 };
                    ele_res += rv;
                    chaos_res += rv;
                }
                FAM_GOOD_INT => int_attr += if v > 0.0 { v } else { 28.0 },
                FAM_GOOD_RARITY => rarity += v,
                FAM_ELDRA_S => has_cbf = true,
                FAM_DESEC_CB => has_cb = true,
                _ => {}
            }
        }
        let eff_res_score = ele_res
            + 2.0 * chaos_res
            + 0.8 * int_attr
            + 1.5 * rarity
            + if has_cbf { 20.0 } else { 0.0 }
            + if has_cb { 20.0 } else { 0.0 };

        (
            proj_es,
            bucket_ms(ms),
            has_horror,
            eff_res_score,
            fractured,
            crafted,
        )
    }

    /// Evaluate `(fast_q25_d, fair_q45_d)` within one populated stratum using local ES+Res kernel
    /// weighting, outlier trimming, and smooth ES-slope / Res interpolation.
    fn eval_in_stratum(&self, key: StratumKey, proj_es: f64, eff_res: f64) -> Option<(f64, f64)> {
        let pts = self.strata.get(&key)?;
        if pts.is_empty() {
            return None;
        }
        let min_es_anchor = *self.stratum_min_es.get(&key).unwrap_or(&170.0);
        let query_es = proj_es.max(min_es_anchor);

        // Binary search to locate neighborhood around `query_es` in O(log n)
        let pos = pts.partition_point(|p| p.proj_es < query_es);
        let half_band = (query_es * 0.14).max(32.0);
        let wide_band = (query_es * 0.25).max(65.0);

        // Stack-friendly local neighbor collection (no heap churn for typical sizes)
        let mut lo = pos;
        while lo > 0 && query_es - pts[lo - 1].proj_es <= half_band {
            lo -= 1;
        }
        let mut hi = pos;
        while hi < pts.len() && pts[hi].proj_es - query_es <= half_band {
            hi += 1;
        }
        if hi - lo < 4 {
            while lo > 0 && query_es - pts[lo - 1].proj_es <= wide_band {
                lo -= 1;
            }
            while hi < pts.len() && pts[hi].proj_es - query_es <= wide_band {
                hi += 1;
            }
        }
        if hi - lo < 4 {
            // Take up to 8 closest neighbors around `pos`
            lo = pos.saturating_sub(4);
            hi = (lo + 8).min(pts.len());
            if hi - lo < 8 {
                lo = hi.saturating_sub(8);
            }
        }

        let slice = &pts[lo..hi];
        let mut weighted = [(0.0f64, 0.0f64); 64];
        let mut wn = 0usize;
        let mut sum_w = 0.0f64;
        let mut mean_es = 0.0f64;
        let mut mean_res = 0.0f64;
        for p in slice.iter().take(64) {
            let d_es = (p.proj_es - query_es) / 28.0;
            let d_res = (p.eff_res - eff_res) / 48.0;
            let w = (-0.5 * (d_es * d_es + 0.45 * d_res * d_res)).exp().max(1e-4);
            weighted[wn] = (p.price_div, w);
            wn += 1;
            sum_w += w;
            mean_es += w * p.proj_es;
            mean_res += w * p.eff_res;
        }
        if sum_w > 0.0 {
            mean_es /= sum_w;
            mean_res /= sum_w;
        }

        let (mut q_fast, mut q_fair) = robust_weighted_quantiles(&weighted[..wn]);

        // Smooth empirical ES extrapolation when query_es differs from neighbor centroid
        let slope = *self.stratum_es_slope.get(&key).unwrap_or(&0.006);
        let es_delta = (query_es - mean_es).clamp(-80.0, 90.0);
        let es_mult = (slope * es_delta).exp().clamp(0.55, 1.85);

        // Gentle suffix-quality multiplier (EleRes + 2xChaos + 0.8xInt + 1.5xRarity + 20xCBF)
        let res_delta = (eff_res - mean_res).clamp(-55.0, 75.0);
        let res_mult = (1.0 + 0.0040 * res_delta).clamp(0.75, 1.35);

        // Smooth sub-min-ES decay when item lacks ES prefixes (e.g. 1P/2S 109 ES vs 175 ES floor)
        let low_es_mult = if proj_es < min_es_anchor && min_es_anchor > 1.0 {
            (proj_es / min_es_anchor).clamp(0.20, 1.0).powf(2.5)
        } else {
            1.0
        };

        let mult = es_mult * res_mult * low_es_mult;
        q_fast *= mult;
        q_fair *= mult;

        Some((
            (q_fast.max(0.0) * 100.0).round() * 0.01,
            (q_fair.max(0.0) * 100.0).round() * 0.01,
        ))
    }

    /// Return the top `limit` closest live Trade2 listings matching `st` (or its post-Horror target
    /// stratum if `st` is pre-Horror and no direct NO-Horror stratum exists).
    pub fn matching_comps(
        &self,
        st: &CraftState,
        meta: &ItemMeta,
        limit: usize,
    ) -> Vec<SurfaceCompMatch> {
        if limit == 0 || !self.covers_item(meta) {
            return Vec::new();
        }
        let (proj_es, ms_tier, has_horror, eff_res, _, _) = Self::extract_state_stats(st, meta);
        let socks = meta.sockets.min(2);

        let key = if ms_tier == 0 {
            // Show clean base floor comps
            let mut bases: Vec<&SurfaceListing> = self
                .surface
                .listings
                .iter()
                .filter(|l| {
                    !l.corrupted
                        && !l.fractured
                        && l.sockets >= 2
                        && l.ilvl >= 82
                        && (l.source_query == "s2_i82_base_floor" || l.ms < 25)
                })
                .collect();
            bases.sort_by(|a, b| a.price_div.total_cmp(&b.price_div));
            return bases
                .into_iter()
                .take(limit)
                .map(|l| SurfaceCompMatch {
                    id: l.id.clone(),
                    name: l.name.clone(),
                    base_type: l.base_type.clone(),
                    price_div: l.price_div,
                    price_label: l.price_label.clone(),
                    proj_es: l.proj_es,
                    listed_es: l.listed_es,
                    ms: l.ms,
                    has_horror: l.has_horror,
                    eff_res_score: l.eff_res_score,
                    key_stats: l.key_stats.clone(),
                })
                .collect();
        } else {
            let direct = StratumKey {
                sockets: socks,
                ms_tier,
                has_horror,
            };
            if self.strata.get(&direct).is_some_and(|v| v.len() >= 2) {
                direct
            } else {
                StratumKey {
                    sockets: socks,
                    ms_tier,
                    has_horror: true,
                }
            }
        };

        let Some(pts) = self.strata.get(&key) else {
            return Vec::new();
        };

        // Rank by closeness in (proj_es, eff_res) while filtering obvious snipe outliers
        let mut scored: Vec<(f64, &SurfaceListing)> = pts
            .iter()
            .map(|p| {
                let l = &self.surface.listings[p.listing_idx];
                let d_es = (p.proj_es - proj_es) / 25.0;
                let d_res = (p.eff_res - eff_res) / 45.0;
                let dist = d_es * d_es + 0.35 * d_res * d_res;
                (dist, l)
            })
            .collect();
        scored.sort_by(|a, b| {
            a.0.total_cmp(&b.0)
                .then_with(|| a.1.price_div.total_cmp(&b.1.price_div))
        });

        let mut picked: Vec<&SurfaceListing> = scored
            .into_iter()
            .take(limit * 2)
            .map(|(_, l)| l)
            .collect();
        picked.sort_by(|a, b| a.price_div.total_cmp(&b.price_div));
        picked
            .into_iter()
            .take(limit)
            .map(|l| SurfaceCompMatch {
                id: l.id.clone(),
                name: l.name.clone(),
                base_type: l.base_type.clone(),
                price_div: l.price_div,
                price_label: l.price_label.clone(),
                proj_es: l.proj_es,
                listed_es: l.listed_es,
                ms: l.ms,
                has_horror: l.has_horror,
                eff_res_score: l.eff_res_score,
                key_stats: l.key_stats.clone(),
            })
            .collect()
    }
}

impl LeafValuator for LiveSurfaceValuator {
    fn eval_state(&self, st: &CraftState, meta: &ItemMeta) -> (f64, f64) {
        if st.is_chaos_cont() || meta.slot_id != self.slot_id {
            return (0.0, 0.0);
        }
        let (proj_es, ms_tier, has_horror, eff_res, fractured, crafted) =
            Self::extract_state_stats(st, meta);
        let socks = meta.sockets.min(2);
        let is_clean_base = !fractured && !crafted && meta.ilvl >= 82 && socks >= 2;

        // 1. No Movement Speed (< 25% MS): clean base retains live base floor; fractured is bricked.
        if ms_tier == 0 {
            if is_clean_base && self.clean_base_floor_div > 0.0 {
                // Slight bonus for high-ES non-MS clean base (e.g. T1+T1 ES ready to Rib/Chaos),
                // still cleanly below MS-rolled boots so crafting toward MS wins!
                let base_v = self.clean_base_floor_div;
                return (
                    (base_v * 0.85 * 100.0).round() * 0.01,
                    (base_v * 100.0).round() * 0.01,
                );
            }
            let salvage = if fractured {
                self.clean_base_floor_div * 0.20
            } else {
                self.clean_base_floor_div * 0.35
            };
            return (
                (salvage * 0.80 * 100.0).round() * 0.01,
                (salvage * 100.0).round() * 0.01,
            );
        }

        // 2. Direct stratum lookup for `(sockets, ms_tier, has_horror)`
        let direct_key = StratumKey {
            sockets: socks,
            ms_tier,
            has_horror,
        };
        let (mut q_fast, mut q_fair) = if self.strata.get(&direct_key).is_some_and(|v| v.len() >= 4)
        {
            self.eval_in_stratum(direct_key, proj_es, eff_res)
                .unwrap_or((0.0, 0.0))
        } else if !has_horror {
            // Derive NO-Horror value from matching Horror stratum × empirical live horror_discount_ratio
            let horror_key = StratumKey {
                sockets: socks,
                ms_tier,
                has_horror: true,
            };
            let (hf, hm) = self
                .eval_in_stratum(horror_key, proj_es, eff_res)
                .unwrap_or((0.0, 0.0));
            (
                hf * self.horror_discount_ratio,
                hm * self.horror_discount_ratio,
            )
        } else {
            // Fallback to nearest MS tier below or above
            let fallback_key = [35u8, 30, 25]
                .into_iter()
                .map(|mt| StratumKey {
                    sockets: socks,
                    ms_tier: mt,
                    has_horror: true,
                })
                .find(|k| self.strata.get(k).is_some_and(|v| !v.is_empty()));
            match fallback_key {
                Some(fk) => self.eval_in_stratum(fk, proj_es, eff_res).unwrap_or((0.0, 0.0)),
                None => (0.0, 0.0),
            }
        };

        // 3. Crafted-without-Horror permanent lockout penalty:
        //    In PoE2 1.0, `FLG_CRAFTED` (e.g. from Greater Essence or Essence of Hysteria) permanently
        //    blocks `Essence of Horror` (`60% Augment Effect`), so its true terminal value is strictly
        //    below uncrafted `NO-Horror` boots that buyers can slam Horror onto!
        if !has_horror && crafted {
            q_fast *= 0.55;
            q_fair *= 0.55;
        }

        // 4. Cap non-Horror value strictly below Horror value at the same item so slamming Horror on
        //    an eligible pre-Horror item always reflects the true Horror upgrade premium.
        if !has_horror {
            let horror_key = StratumKey {
                sockets: socks,
                ms_tier,
                has_horror: true,
            };
            if let Some((_, hm)) = self.eval_in_stratum(horror_key, proj_es, eff_res) {
                let max_no_horror = hm * (self.horror_discount_ratio + 0.12).min(0.75);
                if q_fair > max_no_horror {
                    let scale = max_no_horror / q_fair.max(1e-6);
                    q_fair = max_no_horror;
                    q_fast *= scale;
                }
            }
        }

        // 5. Clean unfractured, uncrafted 2S i82+ base is never worth less than its clean base floor!
        if is_clean_base && self.clean_base_floor_div > 0.0 {
            if st.is_magic() {
                // Magic 35% MS clean 2S i82 base retains full clean base floor (plus slight MS premium,
                // still well below crafted rare EV so Augment -> Regal -> Horror strictly beats STOP!)
                q_fair = q_fair.max(self.clean_base_floor_div);
                q_fast = q_fast.max(self.clean_base_floor_div * 0.85);
            } else {
                q_fair = q_fair.max(self.clean_base_floor_div);
                q_fast = q_fast.max(self.clean_base_floor_div * 0.85);
            }
        }

        (
            (q_fast.max(0.0) * 100.0).round() * 0.01,
            (q_fair.max(0.0) * 100.0).round() * 0.01,
        )
    }

    fn label(&self) -> &str {
        "Live Trade2 Surface"
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use poe2_craft_solver::state::{FAM_FLAT_ES, FAM_HORROR, FAM_PCT_ES, pack_mod};

    fn make_listing(
        id: &str,
        proj_es: f64,
        ms: u8,
        has_horror: bool,
        eff_res: f64,
        price_div: f64,
    ) -> SurfaceListing {
        SurfaceListing {
            id: id.into(),
            name: format!("Boot {id}"),
            base_type: "Luxurious Slippers".into(),
            ilvl: 82,
            sockets: 2,
            ms,
            has_horror,
            has_cbf: false,
            has_chill_imm: false,
            has_cb_imm: false,
            listed_es: proj_es,
            proj_es,
            ele_res: eff_res,
            chaos_res: 0.0,
            int_attr: 0.0,
            rarity: 0.0,
            eff_res_score: eff_res,
            fractured: false,
            crafted: has_horror,
            desecrated: false,
            corrupted: false,
            price_amount: price_div,
            price_currency: "divine".into(),
            price_div,
            price_label: format!("{price_div:.0}d"),
            indexed_utc: String::new(),
            key_stats: format!("{proj_es:.0} ES · {ms}% MS"),
            source_query: "test".into(),
        }
    }

    #[test]
    fn outlier_snipe_does_not_drag_stratum_down() {
        let listings = vec![
            make_listing("snipe", 220.0, 35, true, 40.0, 1.0), // lone 1d snipe outlier!
            make_listing("c1", 215.0, 35, true, 40.0, 10.0),
            make_listing("c2", 218.0, 35, true, 42.0, 11.0),
            make_listing("c3", 222.0, 35, true, 40.0, 12.0),
            make_listing("c4", 225.0, 35, true, 45.0, 14.0),
            make_listing("troll", 220.0, 35, true, 40.0, 200.0), // troll high outlier!
        ];
        let val = LiveSurfaceValuator::from_listings("Boots (INT)", listings);
        let meta = ItemMeta {
            slot_id: SLOT_BOOTS,
            base_es: 73,
            ilvl: 82,
            sockets: 2,
            quality: 20,
            ..ItemMeta::default()
        };
        let st = CraftState::from_slice(&[
            pack_mod(0, FAM_MS, 1, 82, 35, 0),
            pack_mod(0, FAM_PCT_ES, 3, 54, 71, 0),
            pack_mod(0, FAM_FLAT_ES, 4, 25, 20, 0),
            pack_mod(1, FAM_GOOD_RES_T1, 1, 65, 43, 0),
            pack_mod(1, FAM_HORROR, 1, 1, 60, FLG_CRAFTED),
        ]);
        let (fast, fair) = val.eval_state(&st, &meta);
        assert!(
            fast >= 8.0 && (10.0..=16.0).contains(&fair),
            "1d snipe & 200d troll must not corrupt 10-14d stratum: fast={fast}, fair={fair}"
        );
    }

    #[test]
    fn crafted_without_horror_is_strictly_below_horror() {
        let listings = vec![
            make_listing("h1", 210.0, 35, true, 40.0, 11.0),
            make_listing("h2", 215.0, 35, true, 40.0, 12.0),
            make_listing("h3", 220.0, 35, true, 40.0, 13.0),
            make_listing("h4", 225.0, 35, true, 40.0, 14.0),
            make_listing("nh1", 205.0, 35, false, 40.0, 6.0),
            make_listing("nh2", 210.0, 35, false, 40.0, 6.5),
            make_listing("nh3", 215.0, 35, false, 40.0, 7.0),
            make_listing("nh4", 220.0, 35, false, 40.0, 7.5),
        ];
        let val = LiveSurfaceValuator::from_listings("Boots (INT)", listings);
        let meta = ItemMeta {
            slot_id: SLOT_BOOTS,
            base_es: 73,
            ilvl: 82,
            sockets: 2,
            quality: 20,
            ..ItemMeta::default()
        };
        let st_horror = CraftState::from_slice(&[
            pack_mod(0, FAM_MS, 1, 82, 35, 0),
            pack_mod(0, FAM_PCT_ES, 1, 65, 92, 0),
            pack_mod(1, FAM_GOOD_RES_T1, 1, 65, 43, 0),
            pack_mod(1, FAM_HORROR, 1, 1, 60, FLG_CRAFTED),
        ]);
        let st_crafted_no_horror = CraftState::from_slice(&[
            pack_mod(0, FAM_MS, 1, 82, 35, 0),
            pack_mod(0, FAM_PCT_ES, 1, 65, 92, 0),
            pack_mod(1, FAM_GOOD_RES_T1, 1, 65, 43, FLG_CRAFTED),
        ]);
        let (_, v_horror) = val.eval_state(&st_horror, &meta);
        let (_, v_locked) = val.eval_state(&st_crafted_no_horror, &meta);
        assert!(
            v_horror > v_locked + 5.0,
            "Horror ({v_horror}d) must strongly beat crafted-locked NO-Horror ({v_locked}d)"
        );
    }

    #[test]
    fn parses_poe2_1_0_object_explicit_mods_and_horror_56pct_es() {
        let entry = serde_json::json!({
            "id": "abc123",
            "item": {
                "name": "Pain Spur",
                "baseType": "Luxurious Slippers",
                "ilvl": 82,
                "sockets": [{"group": 0, "type": "rune"}, {"group": 0, "type": "rune"}],
                "corrupted": false,
                "extended": { "es": 219 },
                "explicitMods": [
                    { "description": "23% increased [EnergyShield|Energy Shield]\n+25 to [StunThreshold|Stun Threshold]", "domain": "fractured", "flags": { "fractured": true } },
                    { "description": "71% increased [EnergyShield|Energy Shield]", "domain": "explicit" },
                    { "description": "35% increased Movement Speed", "domain": "explicit" },
                    { "description": "+43% to [Resistances|Cold Resistance]", "domain": "explicit" },
                    { "description": "60% increased effect of Socketed Augment Items", "domain": "crafted" }
                ],
                "runeMods": [
                    { "description": "56% increased [Armour|Armour], [Evasion|Evasion] and [EnergyShield|Energy Shield]", "domain": "rune" }
                ]
            },
            "listing": {
                "indexed": "2026-12-19T06:00:00Z",
                "price": { "amount": 12.0, "currency": "divine" }
            }
        });
        let sl = parse_trade2_surface_entry(&entry, 22.5, 250.0, "s2_ms35_horror_es175")
            .expect("should parse PoE2 1.0 object mods");
        assert_eq!(sl.sockets, 2);
        assert_eq!(sl.ms, 35);
        assert!(sl.has_horror);
        assert!(sl.fractured);
        assert!(sl.crafted);
        assert_eq!(sl.proj_es, 219.0, "73 * (1 + 0.94 + 0.56) * 1.20 = 219");
        assert_eq!(sl.ele_res, 43.0);
        assert_eq!(sl.eff_res_score, 43.0);
        assert_eq!(sl.price_div, 12.0);
    }
}
