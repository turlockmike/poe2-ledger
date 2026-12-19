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

fn now_epoch_millis() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// Strip PoE2 1.0 Trade2 inline bracket markup (`[Tag|Label]` -> `Label`, `[Label]` -> `Label`).
pub fn strip_poe2_markup(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(open) = rest.find('[') {
        out.push_str(&rest[..open]);
        let after = &rest[open + 1..];
        if let Some(close) = after.find(']') {
            let inside = &after[..close];
            if let Some(bar) = inside.rfind('|') {
                out.push_str(&inside[bar + 1..]);
            } else {
                out.push_str(inside);
            }
            rest = &after[close + 1..];
        } else {
            out.push('[');
            rest = after;
        }
    }
    out.push_str(rest);
    out
}

fn mod_notability_priority(clean_mod: &str) -> u8 {
    let low = clean_mod.to_ascii_lowercase();
    if low.contains("to level of all") {
        0
    } else if low.contains("increased movement speed")
        || low.contains("more spell damage")
        || (low.contains("to spirit") && !low.contains("increased"))
    {
        1
    } else if low.contains("minions have")
        || low.contains("minions deal")
        || low.contains("cast speed")
        || low.contains("mana cost efficiency")
        || low.contains("attack speed")
    {
        2
    } else if low.contains("chaos resistance")
        || low.contains("all elemental resistances")
        || low.contains("rarity of items found")
        || low.contains("critical")
    {
        3
    } else if low.contains("fire resistance")
        || low.contains("cold resistance")
        || low.contains("lightning resistance")
        || low.contains("to intelligence")
        || low.contains("to dexterity")
        || low.contains("to strength")
        || low.contains("to all attributes")
    {
        4
    } else if low.contains("to maximum life") || low.contains("to maximum mana") {
        5
    } else {
        6
    }
}

fn compact_mod_snippet(clean_mod: &str) -> String {
    let trimmed = clean_mod.trim();
    if trimmed.chars().count() <= 44 {
        trimmed.to_string()
    } else {
        let head: String = trimmed.chars().take(41).collect();
        format!("{head}...")
    }
}

/// Extract clean `key_stats` directly from GGG Trade2 `item.extended` (`es`/`ev`/`ar`/`dps`/`pdps`)
/// and top 2–3 notable explicit/desecrated/crafted/fractured mods with `[Tag|Label]` stripped.
pub fn extract_listing_key_stats(item: &serde_json::Value, ilvl: u8) -> String {
    let mut stat_bits: Vec<String> = Vec::new();
    let mut got_es = false;
    let mut got_ev = false;
    let mut got_ar = false;
    let mut got_dps = false;

    if let Some(ext) = item.get("extended") {
        if let Some(es) = ext.get("es").and_then(|v| v.as_f64())
            && es > 0.0
        {
            stat_bits.push(format!("{} ES", es.round() as i64));
            got_es = true;
        }
        if let Some(ev) = ext.get("ev").and_then(|v| v.as_f64())
            && ev > 0.0
        {
            stat_bits.push(format!("{} EV", ev.round() as i64));
            got_ev = true;
        }
        if let Some(ar) = ext.get("ar").and_then(|v| v.as_f64())
            && ar > 0.0
        {
            stat_bits.push(format!("{} AR", ar.round() as i64));
            got_ar = true;
        }
        if let Some(dps) = ext.get("dps").and_then(|v| v.as_f64())
            && dps > 0.0
        {
            let pdps = ext.get("pdps").and_then(|v| v.as_f64()).unwrap_or(0.0);
            if pdps > 0.0 && (dps - pdps).abs() > 1.0 {
                stat_bits.push(format!("{} DPS ({} pDPS)", dps.round() as i64, pdps.round() as i64));
            } else {
                stat_bits.push(format!("{} DPS", dps.round() as i64));
            }
            got_dps = true;
        }
    }

    // Fallback to `properties` with PoE2 1.0 `[Tag|Label]` markup stripped when `extended` lacks defences
    if (!got_es || !got_ev || !got_ar)
        && let Some(props) = item.get("properties").and_then(|v| v.as_array())
    {
        for p in props {
            let raw_name = p.get("name").and_then(|v| v.as_str()).unwrap_or("");
            let pname = strip_poe2_markup(raw_name);
            let pname_t = pname.trim();
            let abbr = match pname_t {
                "Energy Shield" if !got_es => {
                    got_es = true;
                    Some("ES")
                }
                "Evasion Rating" if !got_ev => {
                    got_ev = true;
                    Some("EV")
                }
                "Armour" if !got_ar => {
                    got_ar = true;
                    Some("AR")
                }
                _ => None,
            };
            if let Some(abbr) = abbr
                && let Some(val) = p
                    .get("values")
                    .and_then(|v| v.as_array())
                    .and_then(|a| a.first())
                    .and_then(|a| a.as_array())
                    .and_then(|a| a.first())
                    .and_then(|v| v.as_str())
            {
                stat_bits.push(format!("{val} {abbr}"));
            }
        }
    }
    let _ = got_dps;

    if ilvl > 0 {
        stat_bits.push(format!("i{ilvl}"));
    }

    // Include top 3 notable explicit/desecrated/crafted/fractured mods (markup stripped)
    let mut notable: Vec<(u8, usize, String)> = Vec::new();
    let mut seq = 0usize;
    for (field, tag) in [
        ("desecratedMods", Some("desec")),
        ("fracturedMods", Some("frac")),
        ("craftedMods", Some("craft")),
        ("explicitMods", None),
    ] {
        if let Some(arr) = item.get(field).and_then(|v| v.as_array()) {
            for mv in arr {
                let raw_opt = mv
                    .as_str()
                    .or_else(|| mv.get("description").and_then(|d| d.as_str()));
                if let Some(raw) = raw_opt {
                    let clean = strip_poe2_markup(raw).replace('\n', " / ");
                    let clean_t = clean.trim();
                    if clean_t.is_empty() {
                        continue;
                    }
                    let low = clean_t.to_ascii_lowercase();
                    // Skip pure local ES/EV/AR lines already summarized by extended defences
                    if (got_es || got_ev || got_ar)
                        && (low.contains("increased energy shield")
                            || low.contains("to maximum energy shield")
                            || low.contains("increased evasion")
                            || low.contains("to evasion rating")
                            || low.contains("increased armour")
                            || low.contains("to armour"))
                        && !low.contains("minions")
                        && !low.contains("life")
                        && !low.contains("mana")
                    {
                        continue;
                    }
                    let prio = mod_notability_priority(clean_t);
                    let snip = compact_mod_snippet(clean_t);
                    let decorated = match tag {
                        Some(t) => format!("{snip} ({t})"),
                        None => snip,
                    };
                    notable.push((prio, seq, decorated));
                    seq += 1;
                }
            }
        }
    }
    notable.sort_by_key(|&(prio, idx, _)| (prio, idx));
    for (_, _, mod_txt) in notable.into_iter().take(3) {
        stat_bits.push(mod_txt);
    }

    stat_bits.join(" · ")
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

/// Verified PoE2 1.0 GGG Trade2 `/api/trade2/data/filters` `type_filters.category` option IDs.
pub const VALID_TRADE2_CATEGORIES: &[&str] = &[
    "weapon",
    "weapon.onemelee",
    "weapon.unarmed",
    "weapon.claw",
    "weapon.dagger",
    "weapon.onesword",
    "weapon.oneaxe",
    "weapon.onemace",
    "weapon.spear",
    "weapon.flail",
    "weapon.twomelee",
    "weapon.twosword",
    "weapon.twoaxe",
    "weapon.twomace",
    "weapon.warstaff",
    "weapon.talisman",
    "weapon.ranged",
    "weapon.bow",
    "weapon.crossbow",
    "weapon.caster",
    "weapon.wand",
    "weapon.sceptre",
    "weapon.staff",
    "weapon.rod",
    "weapon.trap",
    "armour",
    "armour.helmet",
    "armour.chest",
    "armour.gloves",
    "armour.boots",
    "armour.quiver",
    "armour.shield",
    "armour.towershield",
    "armour.targe",
    "armour.crestshield",
    "armour.focus",
    "armour.buckler",
    "accessory",
    "accessory.amulet",
    "accessory.belt",
    "accessory.ring",
    "jewel",
    "flask",
    "flask.life",
    "flask.mana",
    "flask.charm",
];

/// Map a PoE2 solver `slot_key` (or PoE2 `Item Class` name) to its exact GGG Trade2
/// `type_filters.category.option` string verified against `/api/trade2/data/filters`.
pub fn slot_key_to_trade2_category(slot_key: &str) -> Option<&'static str> {
    let norm = slot_key
        .trim()
        .to_ascii_lowercase()
        .replace(['-', '_'], " ")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    let s = norm.as_str();
    if s.is_empty() {
        return None;
    }

    // Armour (specific shield/offhand subclasses before generic "shield")
    if s.starts_with("boots") {
        Some("armour.boots")
    } else if s.starts_with("gloves") {
        Some("armour.gloves")
    } else if s.starts_with("helmet") {
        Some("armour.helmet")
    } else if s.starts_with("body") || s.starts_with("chest") {
        Some("armour.chest")
    } else if s.starts_with("focus") || s == "foci" {
        Some("armour.focus")
    } else if s.starts_with("tower shield") {
        Some("armour.towershield")
    } else if s.starts_with("crest shield") {
        Some("armour.crestshield")
    } else if s.starts_with("targe") {
        Some("armour.targe")
    } else if s.starts_with("buckler") {
        Some("armour.buckler")
    } else if s.starts_with("shield") {
        Some("armour.shield")
    } else if s.starts_with("quiver") {
        Some("armour.quiver")
    // Accessories
    } else if s.starts_with("ring") {
        Some("accessory.ring")
    } else if s.starts_with("amulet") {
        Some("accessory.amulet")
    } else if s.starts_with("belt") {
        Some("accessory.belt")
    // Weapons (Quarterstaff before Staff; Crossbow before Bow)
    } else if s.starts_with("wand") {
        Some("weapon.wand")
    } else if s.starts_with("sceptre") {
        Some("weapon.sceptre")
    } else if s.starts_with("quarterstaff") || s.starts_with("quarterstaves") {
        Some("weapon.warstaff")
    } else if s.starts_with("staff") || s.starts_with("staves") {
        Some("weapon.staff")
    } else if s.starts_with("crossbow") {
        Some("weapon.crossbow")
    } else if s.starts_with("bow") {
        Some("weapon.bow")
    } else if s.starts_with("spear") {
        Some("weapon.spear")
    } else if s.starts_with("talisman") {
        Some("weapon.talisman")
    } else if s.starts_with("dagger") {
        Some("weapon.dagger")
    } else if s.starts_with("claw") {
        Some("weapon.claw")
    } else if s.starts_with("flail") {
        Some("weapon.flail")
    } else if s.starts_with("trap") {
        Some("weapon.trap")
    } else if s.starts_with("fishing rod") {
        Some("weapon.rod")
    } else if s.starts_with("one hand sword") || s.starts_with("one handed sword") {
        Some("weapon.onesword")
    } else if s.starts_with("two hand sword") || s.starts_with("two handed sword") {
        Some("weapon.twosword")
    } else if s.starts_with("one hand axe") || s.starts_with("one handed axe") {
        Some("weapon.oneaxe")
    } else if s.starts_with("two hand axe") || s.starts_with("two handed axe") {
        Some("weapon.twoaxe")
    } else if s.starts_with("one hand mace") || s.starts_with("one handed mace") {
        Some("weapon.onemace")
    } else if s.starts_with("two hand mace") || s.starts_with("two handed mace") {
        Some("weapon.twomace")
    // Jewels (Sapphire Jewel, Ruby Jewel, Emerald Jewel, Jewel, Jewels)
    } else if s.contains("jewel") {
        Some("jewel")
    // Flasks & Charms
    } else if s.starts_with("life flask") {
        Some("flask.life")
    } else if s.starts_with("mana flask") {
        Some("flask.mana")
    } else if s.starts_with("charm") {
        Some("flask.charm")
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

/// Split a compound modifier string (e.g. multi-line hybrid mods or Alloy templates like
/// `"(15—20)% increased Physical Damage+(7—10) to all Attributes"`) into individual stat clauses
/// so each stat matcher extracts ONLY its own clause's numeric value.
pub fn split_mod_clauses(raw: &str) -> Vec<&str> {
    let mut out = Vec::new();
    for line in raw.split('\n') {
        for part in line.split(" + ") {
            let bytes = part.as_bytes();
            let mut start = 0usize;
            for i in 1..bytes.len() {
                if bytes[i] == b'+' {
                    let prev = bytes[i - 1];
                    // Split right before `+` when glued onto a preceding clause (e.g. `Damage+(7—10)` or `)+(`)
                    if prev.is_ascii_alphabetic() || prev == b')' || prev == b'%' {
                        let seg = part[start..i].trim();
                        if !seg.is_empty() {
                            out.push(seg);
                        }
                        start = i;
                    }
                }
            }
            let tail = part[start..].trim();
            if !tail.is_empty() {
                out.push(tail);
            }
        }
    }
    out
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum StatFamily {
    MinionLvl,
    MeleeLvl,
    SpellLvl,
    LightSpellLvl,
    FireSpellLvl,
    ColdSpellLvl,
    ChaosSpellLvl,
    PhysSpellLvl,
    ProjLvl,
    AttackLvl,
    MoveSpeed,
    Spirit,
    MinionLife,
    MinionSpeed,
    MinionCritChance,
    MinionCritDmg,
    MinionAllRes,
    CastSpeed,
    ManaEff,
    MoreSpellDmg,
    Rarity,
    Life,
    ChaosRes,
    EleRes,
    Attrs,
}

fn stat_family_matches_factor(family: StatFamily, factor_text: &str) -> bool {
    let low = factor_text.trim().to_ascii_lowercase();
    match family {
        StatFamily::MinionLvl => low.contains("level of all minion skills"),
        StatFamily::MeleeLvl => low.contains("level of all melee skills"),
        StatFamily::SpellLvl => low.contains("level of all spell skills"),
        StatFamily::LightSpellLvl => low.contains("level of all lightning spell skills"),
        StatFamily::FireSpellLvl => low.contains("level of all fire spell skills"),
        StatFamily::ColdSpellLvl => low.contains("level of all cold spell skills"),
        StatFamily::ChaosSpellLvl => low.contains("level of all chaos spell skills"),
        StatFamily::PhysSpellLvl => low.contains("level of all physical spell skills"),
        StatFamily::ProjLvl => low.contains("level of all projectile skills"),
        StatFamily::AttackLvl => low.contains("level of all attack skills"),
        StatFamily::MoveSpeed => {
            (low.contains("increased movement speed") && !low.contains("minions"))
                || low.contains("pseudo_increased_movement_speed")
        }
        StatFamily::Spirit => {
            (low.contains("to spirit") && !low.contains("increased"))
                || low.contains("pseudo_total_spirit")
        }
        StatFamily::MinionLife => {
            low.contains("minions have") && low.contains("maximum life")
        }
        StatFamily::MinionSpeed => {
            low.contains("minions have") && low.contains("attack and cast speed")
        }
        StatFamily::MinionCritChance => {
            low.contains("minions have") && low.contains("critical hit chance")
        }
        StatFamily::MinionCritDmg => {
            low.contains("minions have") && low.contains("critical damage bonus")
        }
        StatFamily::MinionAllRes => {
            low.contains("minions have") && low.contains("all elemental resistances")
        }
        StatFamily::CastSpeed => low.contains("increased cast speed") && !low.contains("minions"),
        StatFamily::ManaEff => {
            low.contains("increased mana cost efficiency")
                && !low.contains("curses")
                && !low.contains("totems")
        }
        StatFamily::MoreSpellDmg => {
            low.contains("more spell damage")
                && !low.contains("cost life")
                && !low.contains("parried")
        }
        StatFamily::Rarity => low.contains("rarity of items found"),
        StatFamily::Life => {
            (low.contains("to maximum life") && !low.contains("minions"))
                || low.contains("pseudo_total_life")
        }
        StatFamily::ChaosRes => {
            (low.contains("chaos resistance") && !low.contains("minions"))
                || low.contains("pseudo_total_chaos_resistance")
        }
        StatFamily::EleRes => {
            ((low.contains("all elemental resistances")
                || low.contains("to fire resistance")
                || low.contains("to cold resistance")
                || low.contains("to lightning resistance"))
                && !low.contains("minions"))
                || low.contains("pseudo_total_elemental_resistance")
                || low.contains("pseudo_total_fire_resistance")
                || low.contains("pseudo_total_cold_resistance")
                || low.contains("pseudo_total_lightning_resistance")
        }
        StatFamily::Attrs => {
            low.contains("to all attributes")
                || low.contains("to strength")
                || low.contains("to dexterity")
                || low.contains("to intelligence")
                || low.contains("pseudo_total_attributes")
                || low.contains("pseudo_total_strength")
                || low.contains("pseudo_total_dexterity")
                || low.contains("pseudo_total_intelligence")
        }
    }
}

/// Compute a log-proportional priority delta from `poe2price -m` mod multipliers matching `family`.
/// - `factor >= 1.25`: boosts priority proportionally (`45.0 * ln(factor)`), so e.g.
///   `x21.26` (`+137.6`), `x3.31` (`+53.9`), `x2.24` (`+36.3`), `x1.70` (`+23.9`) cleanly win
///   top Trade2 filter slots over lower-impact affixes across any slot/patch.
/// - `0 < factor < 0.90`: slight penalty (`25.0 * ln(factor)`) so dead/drag stats fall behind.
/// - No matching factor (or empty `mod_factors`): `0.0` (exact deterministic baseline order).
fn poe2price_priority_delta(family: StatFamily, mod_factors: &[(String, f64)]) -> f64 {
    let mut best_factor: Option<f64> = None;
    for (txt, factor) in mod_factors {
        if !factor.is_finite() || *factor <= 0.0 {
            continue;
        }
        if stat_family_matches_factor(family, txt) {
            best_factor = Some(match best_factor {
                Some(prev) => prev.max(*factor),
                None => *factor,
            });
        }
    }
    match best_factor {
        Some(f) if f >= 1.25 => 45.0 * f.ln(),
        Some(f) if f < 0.90 => 25.0 * f.ln(),
        _ => 0.0,
    }
}

enum CandidateStatKind {
    Single { id: &'static str, min_v: u64 },
    MoreSpellCount { min_v: u64 },
}

struct CandidateStatFilter {
    order: usize,
    score: f64,
    cost: usize,
    label: String,
    kind: CandidateStatKind,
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

    // 2) Equipment filters (0.95x on 400+ ES cliff, 0.90x on 350+ ES / 600+ DPS, 0.85x below)
    let mut equip_f = serde_json::Map::new();
    if input.es >= 80.0 {
        let mult = if input.es >= 400.0 {
            0.95
        } else if input.es >= 350.0 {
            0.90
        } else {
            0.85
        };
        let min_es = (input.es * mult).floor() as u64;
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
        let mult = if input.total_dps >= 600.0 { 0.90 } else { 0.85 };
        let min_dps = (input.total_dps * mult).floor() as u64;
        equip_f.insert("dps".to_string(), serde_json::json!({ "min": min_dps }));
        filter_summary.push(format!("DPS>={min_dps}"));
    }
    if !equip_f.is_empty() {
        filters_obj.insert(
            "equipment_filters".to_string(),
            serde_json::json!({ "filters": equip_f }),
        );
    }

    // 3) Misc filters (corrupted flag + ilvl floor for high-tier craft bases)
    let mut misc_f = serde_json::Map::new();
    misc_f.insert(
        "corrupted".to_string(),
        serde_json::json!({ "option": if input.corrupted { "true" } else { "false" } }),
    );
    if input.corrupted {
        filter_summary.push("corrupted".to_string());
    }
    if input.ilvl >= 82 && input.slot_key.to_ascii_lowercase().starts_with("boots") {
        misc_f.insert("ilvl".to_string(), serde_json::json!({ "min": 82 }));
        filter_summary.push("ilvl>=82".to_string());
    } else if input.ilvl >= 80 {
        let min_ilvl = input.ilvl.saturating_sub(2);
        misc_f.insert("ilvl".to_string(), serde_json::json!({ "min": min_ilvl }));
        filter_summary.push(format!("ilvl>={min_ilvl}"));
    }
    if !misc_f.is_empty() {
        filters_obj.insert(
            "misc_filters".to_string(),
            serde_json::json!({ "filters": misc_f }),
        );
    }

    // Chase implicit base filtering (`query.type`) for high-value implicit bases
    let chase_base = CHASE_IMPLICIT_BASES
        .iter()
        .copied()
        .find(|b| b.eq_ignore_ascii_case(input.base_type.trim()));
    if let Some(base) = chase_base {
        filter_summary.push(base.to_string());
    }

    // 4) Extract high-signal stat filters (strictly <= MAX_UNAUTH_STAT_FILTERS = 4 across all groups)
    let mut minion_lvl = 0.0f64;
    let mut minion_desec = false;
    let mut melee_lvl = 0.0f64;
    let mut spell_lvl = 0.0f64;
    let mut proj_lvl = 0.0f64;
    let mut attack_lvl = 0.0f64;
    let mut lightning_spell_lvl = 0.0f64;
    let mut fire_spell_lvl = 0.0f64;
    let mut cold_spell_lvl = 0.0f64;
    let mut chaos_spell_lvl = 0.0f64;
    let mut phys_spell_lvl = 0.0f64;
    let mut minion_life = 0.0f64;
    let mut minion_crit_chance = 0.0f64;
    let mut minion_crit_dmg = 0.0f64;
    let mut minion_speed = 0.0f64;
    let mut minion_all_res = 0.0f64;
    let mut cast_speed = 0.0f64;
    let mut mana_eff = 0.0f64;
    let mut more_spell_dmg = 0.0f64;
    let mut move_speed = 0.0f64;
    let mut spirit = 0.0f64;
    let mut rarity = 0.0f64;
    let mut life = 0.0f64;
    let mut ele_res = 0.0f64;
    let mut chaos_res = 0.0f64;
    let mut attrs = 0.0f64;

    for raw_mod in &input.mods {
        let raw_has_desec = raw_mod.to_ascii_lowercase().contains("(desecrated)");
        for clause in split_mod_clauses(raw_mod) {
            let low = clause.to_ascii_lowercase();
            let val = first_number_in_mod(&low).unwrap_or(0.0);
            if val <= 0.0 {
                continue;
            }
            if low.contains("level of all minion skills") {
                minion_lvl = minion_lvl.max(val);
                if raw_has_desec
                    || low.contains("(desecrated)")
                    || input.slot_key.to_ascii_lowercase().starts_with("focus")
                {
                    minion_desec = true;
                }
            } else if low.contains("level of all melee skills") {
                melee_lvl = melee_lvl.max(val);
            } else if low.contains("level of all spell skills") {
                spell_lvl = spell_lvl.max(val);
            } else if low.contains("level of all projectile skills") {
                proj_lvl = proj_lvl.max(val);
            } else if low.contains("level of all attack skills") {
                attack_lvl = attack_lvl.max(val);
            } else if low.contains("level of all lightning spell skills") {
                lightning_spell_lvl = lightning_spell_lvl.max(val);
            } else if low.contains("level of all fire spell skills") {
                fire_spell_lvl = fire_spell_lvl.max(val);
            } else if low.contains("level of all cold spell skills") {
                cold_spell_lvl = cold_spell_lvl.max(val);
            } else if low.contains("level of all chaos spell skills") {
                chaos_spell_lvl = chaos_spell_lvl.max(val);
            } else if low.contains("level of all physical spell skills") {
                phys_spell_lvl = phys_spell_lvl.max(val);
            } else if low.contains("minions have") && low.contains("increased maximum life") {
                minion_life += val;
            } else if low.contains("minions have") && low.contains("critical hit chance") {
                minion_crit_chance += val;
            } else if low.contains("minions have") && low.contains("critical damage bonus") {
                minion_crit_dmg += val;
            } else if low.contains("minions have") && low.contains("attack and cast speed") {
                minion_speed += val;
            } else if low.contains("minions have") && low.contains("to all elemental resistances") {
                minion_all_res += val;
            } else if low.contains("increased cast speed") && !low.contains("minions") {
                cast_speed += val;
            } else if low.contains("increased mana cost efficiency")
                && !low.contains("curses")
                && !low.contains("totems")
            {
                mana_eff += val;
            } else if low.contains("more spell damage")
                && !low.contains("cost life")
                && !low.contains("parried")
            {
                more_spell_dmg += val;
            } else if low.contains("increased movement speed") && !low.contains("minions") {
                move_speed = move_speed.max(val);
            } else if low.contains("to spirit") && !low.contains("increased") {
                spirit += val;
            } else if low.contains("increased rarity of items found") {
                rarity += val;
            } else if low.contains("to maximum life") && !low.contains("minions") {
                life += val;
            } else if low.contains("to all elemental resistances") && !low.contains("minions") {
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
    }

    // Priority-ordered candidate stat filters (boosted by `poe2price -m` mod multipliers when present;
    // strictly capped at MAX_UNAUTH_STAT_FILTERS = 4 across `and` + optional `count` group).
    let mut candidates: Vec<CandidateStatFilter> = Vec::new();
    let mut push_cand = |family: StatFamily,
                         base_priority: f64,
                         id: &'static str,
                         min_v: u64,
                         label: String| {
        if min_v > 0 {
            let order = candidates.len();
            let score = base_priority + poe2price_priority_delta(family, &input.mod_factors);
            let (cost, kind) = if family == StatFamily::MoreSpellDmg {
                (
                    STAT_MORE_SPELL_DMG_IDS.len(),
                    CandidateStatKind::MoreSpellCount { min_v },
                )
            } else {
                (1, CandidateStatKind::Single { id, min_v })
            };
            candidates.push(CandidateStatFilter {
                order,
                score,
                cost,
                label,
                kind,
            });
        }
    };

    // Tier 1 (base 100): +Gem Level skills (highest baseline pricing leverage)
    if minion_lvl >= 1.0 {
        let stat_id = if minion_desec {
            STAT_MINION_LVL_DES
        } else {
            STAT_MINION_LVL_EXP
        };
        let min_v = minion_lvl.floor() as u64;
        push_cand(StatFamily::MinionLvl, 100.0, stat_id, min_v, format!("+{min_v} Minion"));
    }
    if melee_lvl >= 1.0 {
        let min_v = melee_lvl.floor() as u64;
        push_cand(StatFamily::MeleeLvl, 100.0, STAT_MELEE_LVL_EXP, min_v, format!("+{min_v} Melee"));
    }
    if spell_lvl >= 1.0 {
        let min_v = spell_lvl.floor() as u64;
        push_cand(StatFamily::SpellLvl, 100.0, STAT_SPELL_LVL_EXP, min_v, format!("+{min_v} Spell"));
    }
    if lightning_spell_lvl >= 1.0 {
        let min_v = lightning_spell_lvl.floor() as u64;
        push_cand(
            StatFamily::LightSpellLvl,
            100.0,
            STAT_LIGHTNING_SPELL_LVL_EXP,
            min_v,
            format!("+{min_v} LightSpell"),
        );
    }
    if fire_spell_lvl >= 1.0 {
        let min_v = fire_spell_lvl.floor() as u64;
        push_cand(
            StatFamily::FireSpellLvl,
            100.0,
            STAT_FIRE_SPELL_LVL_EXP,
            min_v,
            format!("+{min_v} FireSpell"),
        );
    }
    if cold_spell_lvl >= 1.0 {
        let min_v = cold_spell_lvl.floor() as u64;
        push_cand(
            StatFamily::ColdSpellLvl,
            100.0,
            STAT_COLD_SPELL_LVL_EXP,
            min_v,
            format!("+{min_v} ColdSpell"),
        );
    }
    if chaos_spell_lvl >= 1.0 {
        let min_v = chaos_spell_lvl.floor() as u64;
        push_cand(
            StatFamily::ChaosSpellLvl,
            100.0,
            STAT_CHAOS_SPELL_LVL_EXP,
            min_v,
            format!("+{min_v} ChaosSpell"),
        );
    }
    if phys_spell_lvl >= 1.0 {
        let min_v = phys_spell_lvl.floor() as u64;
        push_cand(
            StatFamily::PhysSpellLvl,
            100.0,
            STAT_PHYS_SPELL_LVL_EXP,
            min_v,
            format!("+{min_v} PhysSpell"),
        );
    }
    if proj_lvl >= 1.0 {
        let min_v = proj_lvl.floor() as u64;
        push_cand(StatFamily::ProjLvl, 100.0, STAT_PROJ_LVL_EXP, min_v, format!("+{min_v} Proj"));
    }
    if attack_lvl >= 1.0 {
        let min_v = attack_lvl.floor() as u64;
        push_cand(
            StatFamily::AttackLvl,
            100.0,
            STAT_ATTACK_LVL_EXP,
            min_v,
            format!("+{min_v} Attack"),
        );
    }

    // Tier 2 (base 65): Minion affixes, MS, Spirit, Cast Speed, Mana Efficiency, More Spell Damage, Rarity
    if move_speed >= 20.0 {
        let min_v = move_speed.floor() as u64;
        push_cand(
            StatFamily::MoveSpeed,
            65.0,
            STAT_MOVEMENT_SPEED,
            min_v,
            format!("{min_v}% MS"),
        );
    }
    if spirit >= 30.0 {
        let min_v = (spirit * 0.85).floor() as u64;
        push_cand(
            StatFamily::Spirit,
            65.0,
            STAT_SPIRIT_EXP,
            min_v,
            format!("Spirit>={min_v}"),
        );
    }
    if minion_life >= 20.0 {
        let min_v = (minion_life * 0.85).floor() as u64;
        push_cand(
            StatFamily::MinionLife,
            65.0,
            STAT_MINION_LIFE_EXP,
            min_v,
            format!("MinionLife>={min_v}%"),
        );
    }
    if minion_speed >= 6.0 {
        let min_v = (minion_speed * 0.80).floor().max(1.0) as u64;
        push_cand(
            StatFamily::MinionSpeed,
            65.0,
            STAT_MINION_SPEED_EXP,
            min_v,
            format!("MinionSpd>={min_v}%"),
        );
    }
    if minion_crit_chance >= 15.0 {
        let min_v = (minion_crit_chance * 0.85).floor() as u64;
        push_cand(
            StatFamily::MinionCritChance,
            65.0,
            STAT_MINION_CRIT_CHANCE_EXP,
            min_v,
            format!("MinionCrit>={min_v}%"),
        );
    }
    if minion_crit_dmg >= 15.0 {
        let min_v = (minion_crit_dmg * 0.85).floor() as u64;
        push_cand(
            StatFamily::MinionCritDmg,
            65.0,
            STAT_MINION_CRIT_DMG_EXP,
            min_v,
            format!("MinionCritDmg>={min_v}%"),
        );
    }
    if minion_all_res >= 10.0 {
        let min_v = (minion_all_res * 0.85).floor() as u64;
        push_cand(
            StatFamily::MinionAllRes,
            65.0,
            STAT_MINION_ALL_RES_EXP,
            min_v,
            format!("MinionRes>={min_v}%"),
        );
    }
    if cast_speed >= 15.0 {
        let min_v = (cast_speed * 0.85).floor() as u64;
        push_cand(
            StatFamily::CastSpeed,
            65.0,
            STAT_CAST_SPEED_EXP,
            min_v,
            format!("CastSpd>={min_v}%"),
        );
    }
    if mana_eff >= 10.0 {
        let min_v = (mana_eff * 0.85).floor() as u64;
        push_cand(
            StatFamily::ManaEff,
            65.0,
            STAT_MANA_EFF_EXP,
            min_v,
            format!("ManaEff>={min_v}%"),
        );
    }
    if more_spell_dmg >= 15.0 {
        let min_v = (more_spell_dmg * 0.85).floor() as u64;
        push_cand(
            StatFamily::MoreSpellDmg,
            65.0,
            "",
            min_v,
            format!("MoreSpell>={min_v}%"),
        );
    }
    if rarity >= 15.0 {
        let min_v = (rarity * 0.85).floor() as u64;
        push_cand(
            StatFamily::Rarity,
            65.0,
            STAT_RARITY_EXP,
            min_v,
            format!("Rarity>={min_v}%"),
        );
    }

    // Tier 3 (base 45): Core life, resists (EleRes >= 25%), and attributes (>= 20)
    if life >= 70.0 {
        let min_v = (life * 0.80).floor() as u64;
        push_cand(StatFamily::Life, 45.0, STAT_LIFE, min_v, format!("Life>={min_v}"));
    }
    if chaos_res >= 15.0 {
        let min_v = (chaos_res * 0.80).floor() as u64;
        push_cand(
            StatFamily::ChaosRes,
            45.0,
            STAT_CHAOS_RES,
            min_v,
            format!("ChaosRes>={min_v}%"),
        );
    }
    if ele_res >= 25.0 {
        let min_v = (ele_res * 0.80).floor() as u64;
        push_cand(
            StatFamily::EleRes,
            45.0,
            STAT_ELE_RES,
            min_v,
            format!("EleRes>={min_v}%"),
        );
    }
    if attrs >= 20.0 {
        let min_v = (attrs * 0.80).floor() as u64;
        push_cand(StatFamily::Attrs, 45.0, STAT_ATTRS, min_v, format!("Attr>={min_v}"));
    }

    // Rank highest priority score first; exact baseline order breaks ties when `mod_factors` is empty
    candidates.sort_by(|a, b| {
        b.score
            .total_cmp(&a.score)
            .then_with(|| a.order.cmp(&b.order))
    });

    let mut stat_filters: Vec<serde_json::Value> = Vec::new();
    let mut extra_stat_groups: Vec<serde_json::Value> = Vec::new();
    let mut extra_summary_labels: Vec<String> = Vec::new();
    let mut used_stat_slots: usize = 0;

    for cand in candidates {
        if used_stat_slots + cand.cost > MAX_UNAUTH_STAT_FILTERS {
            continue;
        }
        match cand.kind {
            CandidateStatKind::Single { id, min_v } => {
                stat_filters.push(serde_json::json!({
                    "id": id,
                    "value": { "min": min_v }
                }));
                filter_summary.push(cand.label);
                used_stat_slots += cand.cost;
            }
            CandidateStatKind::MoreSpellCount { min_v } => {
                let count_filters: Vec<serde_json::Value> = STAT_MORE_SPELL_DMG_IDS
                    .iter()
                    .map(|id| serde_json::json!({ "id": id, "value": { "min": min_v } }))
                    .collect();
                extra_stat_groups.push(serde_json::json!({
                    "type": "count",
                    "value": { "min": 1 },
                    "filters": count_filters
                }));
                extra_summary_labels.push(cand.label);
                used_stat_slots += cand.cost;
            }
        }
    }
    filter_summary.extend(extra_summary_labels);

    let mut stat_groups: Vec<serde_json::Value> = vec![serde_json::json!({
        "type": "and",
        "filters": stat_filters
    })];
    stat_groups.extend(extra_stat_groups);

    let mut query_inner = serde_json::Map::new();
    query_inner.insert(
        "status".to_string(),
        serde_json::json!({ "option": "securable" }),
    );
    if let Some(base) = chase_base {
        query_inner.insert("type".to_string(), serde_json::json!(base));
    }
    query_inner.insert("stats".to_string(), serde_json::Value::Array(stat_groups));
    query_inner.insert("filters".to_string(), serde_json::Value::Object(filters_obj));

    let query_body = serde_json::json!({
        "query": serde_json::Value::Object(query_inner),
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
        hit.stale = false;
        hit.elapsed_ms = 0.0;
        hit.ingested_new = 0;
        Some(hit)
    } else {
        None
    }
}

/// Look up any cached [`LiveCompsResult`] by `query_hash` regardless of TTL expiry (for graceful
/// stale fallback when GGG Trade2 returns HTTP 429).
pub fn lookup_stale_cached_live_comps(cache_path: &Path, query_hash: &str) -> Option<LiveCompsResult> {
    let raw = fs::read_to_string(cache_path).ok()?;
    let cache: LiveCompsCacheFile = serde_json::from_str(&raw).ok()?;
    let entry = cache.entries.get(query_hash)?;
    let mut hit = entry.clone();
    hit.from_cache = true;
    hit.stale = true;
    hit.elapsed_ms = 0.0;
    hit.ingested_new = 0;
    Some(hit)
}

/// Load cross-process Trade2 rate-limit state from `trade2_rate_limit.json`.
pub fn load_trade2_rate_limit(path: &Path) -> Trade2RateLimitState {
    fs::read_to_string(path)
        .ok()
        .and_then(|raw| serde_json::from_str(&raw).ok())
        .unwrap_or_default()
}

/// Atomically persist cross-process Trade2 rate-limit state to `trade2_rate_limit.json`.
pub fn save_trade2_rate_limit(path: &Path, state: &Trade2RateLimitState) {
    if let Ok(bytes) = serde_json::to_vec(state) {
        let _ = atomic_write_bytes(path, &bytes);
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

pub(crate) fn convert_price_to_div(amount: f64, currency: &str, cpd: f64, epd: f64) -> f64 {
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

pub(crate) fn format_price_label(amount: f64, currency: &str) -> String {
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

pub(crate) fn url_encode_segment(s: &str) -> String {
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

/// Parse GGG `Retry-After` (seconds) and `X-Rate-Limit-Ip-State` / `X-Rate-Limit-Ip` headers
/// into `(retry_after_secs, recommended_pace_ms)` WITHOUT sleeping unconditionally.
pub(crate) fn parse_rate_limit_headers(headers: &ureq::http::HeaderMap) -> (Option<u64>, u64) {
    let retry_after = headers
        .get("retry-after")
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.trim().parse::<u64>().ok());

    let mut pace_ms = 600u64;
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
                    pace_ms = pace_ms.max(window_s.min(10) * 1000);
                } else if used * 4 >= max_hits * 3 {
                    pace_ms = pace_ms.max(1500);
                }
            }
        }
    }
    (retry_after, pace_ms)
}

/// Apply cross-process pacing before an HTTP call.
/// Returns `Ok(Some(stale_hit))` if we are in a `>5s` 429 cooldown and a stale cached comp exists;
/// returns `Err(...)` if we are in a `>5s` 429 cooldown with no stale fallback.
fn check_cross_process_rate_limit(
    rl_path: &Path,
    cache_path: &Path,
    query_hash: &str,
) -> Result<Option<LiveCompsResult>> {
    let rl = load_trade2_rate_limit(rl_path);
    let now_ms = now_epoch_millis();
    if rl.retry_after_epoch_ms > now_ms {
        let rem_ms = rl.retry_after_epoch_ms - now_ms;
        if rem_ms > 5_000 {
            if let Some(stale) = lookup_stale_cached_live_comps(cache_path, query_hash) {
                return Ok(Some(stale));
            }
            let rem_s = rem_ms.div_ceil(1000);
            bail!("HTTP 429 cooldown ({rem_s}s remaining)");
        }
        std::thread::sleep(Duration::from_millis(rem_ms));
    } else if rl.next_allowed_epoch_ms > now_ms {
        let wait_ms = (rl.next_allowed_epoch_ms - now_ms).min(5_000);
        std::thread::sleep(Duration::from_millis(wait_ms));
    }
    Ok(None)
}

pub(crate) fn record_rate_limit_pace(rl_path: &Path, pace_ms: u64, retry_after_secs: Option<u64>) {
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

/// Fetch live Trade2 comps for `input` with 15-minute disk cache (`live_comps_cache.json`),
/// cross-process pacing (`trade2_rate_limit.json`), graceful stale fallback on HTTP 429,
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
    let rl_path = trade2_rate_limit_path(league_dir);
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

    if let Some(stale) = check_cross_process_rate_limit(&rl_path, &cache_path, &built.query_hash)? {
        return Ok(stale);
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

    let mut search_resp = None;
    for attempt in 0..2u8 {
        let resp = agent
            .post(&search_url)
            .header("User-Agent", TRADE2_USER_AGENT)
            .header("Accept", "application/json")
            .send_json(&built.query_body)
            .context("Trade2 search POST failed")?;
        let status = resp.status().as_u16();
        let (ra_opt, pace_ms) = parse_rate_limit_headers(resp.headers());
        if status == 429 {
            let ra_secs = ra_opt.unwrap_or(10).max(1);
            if ra_secs <= 5 && attempt == 0 {
                record_rate_limit_pace(&rl_path, ra_secs * 1000, None);
                std::thread::sleep(Duration::from_secs(ra_secs));
                continue;
            }
            record_rate_limit_pace(&rl_path, pace_ms, Some(ra_secs));
            if let Some(stale) = lookup_stale_cached_live_comps(&cache_path, &built.query_hash) {
                return Ok(stale);
            }
            bail!("HTTP 429 cooldown ({ra_secs}s remaining)");
        }
        record_rate_limit_pace(&rl_path, pace_ms, None);
        search_resp = Some(resp);
        break;
    }
    let mut search_resp = search_resp.expect("search_resp set");

    let status = search_resp.status().as_u16();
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
        let mut fetch_resp = None;
        for attempt in 0..2u8 {
            let resp = agent
                .get(&fetch_url)
                .header("User-Agent", TRADE2_USER_AGENT)
                .header("Accept", "application/json")
                .call()
                .context("Trade2 fetch GET failed")?;
            let f_status = resp.status().as_u16();
            let (ra_opt, pace_ms) = parse_rate_limit_headers(resp.headers());
            if f_status == 429 {
                let ra_secs = ra_opt.unwrap_or(10).max(1);
                if ra_secs <= 5 && attempt == 0 {
                    record_rate_limit_pace(&rl_path, ra_secs * 1000, None);
                    std::thread::sleep(Duration::from_secs(ra_secs));
                    continue;
                }
                record_rate_limit_pace(&rl_path, pace_ms, Some(ra_secs));
                if let Some(stale) = lookup_stale_cached_live_comps(&cache_path, &built.query_hash) {
                    return Ok(stale);
                }
                bail!("HTTP 429 cooldown ({ra_secs}s remaining)");
            }
            record_rate_limit_pace(&rl_path, pace_ms, None);
            fetch_resp = Some(resp);
            break;
        }
        let mut fetch_resp = fetch_resp.expect("fetch_resp set");

        let f_status = fetch_resp.status().as_u16();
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

                let key_stats = extract_listing_key_stats(item, ilvl);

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
                    key_stats,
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
        stale: false,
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
    fn query_builder_caps_stat_filters_at_4_and_uses_securable_asc_and_090x_high_es() {
        let input = LiveCompQueryInput {
            league: "Conquerors of Wraeclast".into(),
            slot_key: "Focus".into(),
            base_type: "Tasalian Focus".into(),
            ilvl: 82,
            corrupted: false,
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
            mod_factors: Vec::new(),
        };
        let q = build_live_comp_search_query(&input);
        assert_eq!(q.query_hash.len(), 16);
        assert_eq!(q.query_body["query"]["status"]["option"], "securable");
        assert_eq!(q.query_body["sort"]["price"], "asc");
        assert_eq!(
            q.query_body["query"]["filters"]["type_filters"]["filters"]["category"]["option"],
            "armour.focus"
        );
        // ES >= 400 uses 0.95x cliff floor (420 * 0.95 = 399)
        assert_eq!(
            q.query_body["query"]["filters"]["equipment_filters"]["filters"]["es"]["min"],
            399
        );
        // ES in [350, 400) uses 0.90x floor (370 * 0.90 = 333)
        let mut mid_es = input.clone();
        mid_es.es = 370.0;
        let q_mid = build_live_comp_search_query(&mid_es);
        assert_eq!(
            q_mid.query_body["query"]["filters"]["equipment_filters"]["filters"]["es"]["min"],
            333
        );
        assert_eq!(
            q.query_body["query"]["filters"]["misc_filters"]["filters"]["corrupted"]["option"],
            "false"
        );
        assert!(
            q.filter_summary.iter().any(|s| s == "ilvl>=80"),
            "filter_summary must transparently show ilvl>=N: {:?}",
            q.filter_summary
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

        // Corrupted flag must change query_hash & misc_filters
        let mut corr_input = input.clone();
        corr_input.corrupted = true;
        let q_corr = build_live_comp_search_query(&corr_input);
        assert_ne!(q.query_hash, q_corr.query_hash);
        assert_eq!(
            q_corr.query_body["query"]["filters"]["misc_filters"]["filters"]["corrupted"]["option"],
            "true"
        );

        // Deterministic hash check
        let q2 = build_live_comp_search_query(&input);
        assert_eq!(q.query_hash, q2.query_hash);
    }

    #[test]
    fn query_builder_supports_ring_minion_melee_skills_chase_bases_and_lowered_res_attr_thresholds() {
        // 1. Unset Ring with Minion Life + Minion Speed + Minion All Res
        let ring = LiveCompQueryInput {
            league: "Conquerors of Wraeclast".into(),
            slot_key: "Ring".into(),
            base_type: "Unset Ring".into(),
            ilvl: 82,
            corrupted: false,
            es: 0.0,
            ev: 0.0,
            ar: 0.0,
            total_dps: 0.0,
            mods: vec![
                "Minions have 38% increased maximum Life".into(),
                "Minions have 14% increased Attack and Cast Speed".into(),
                "Minions have +16% to all Elemental Resistances".into(),
            ],
            mod_factors: Vec::new(),
        };
        let qr = build_live_comp_search_query(&ring);
        assert_eq!(qr.query_body["query"]["type"], "Unset Ring");
        let r_filters = qr.query_body["query"]["stats"][0]["filters"].as_array().unwrap();
        let r_ids: Vec<&str> = r_filters.iter().filter_map(|f| f["id"].as_str()).collect();
        assert!(r_ids.contains(&STAT_MINION_LIFE_EXP), "missing minion life: {r_ids:?}");
        assert!(r_ids.contains(&STAT_MINION_SPEED_EXP), "missing minion speed: {r_ids:?}");
        assert!(r_ids.contains(&STAT_MINION_ALL_RES_EXP), "missing minion all res: {r_ids:?}");
        // Minion all res must NOT leak into player EleRes
        assert!(!r_ids.contains(&STAT_ELE_RES), "minion res leaked into player ele res: {r_ids:?}");

        // 2. Quarterstaff with +4 Melee Skills & high DPS (>=600 -> 0.90x floor)
        let qs = LiveCompQueryInput {
            league: "Conquerors of Wraeclast".into(),
            slot_key: "Quarterstaff".into(),
            base_type: "Gothic Quarterstaff".into(),
            ilvl: 81,
            corrupted: false,
            es: 0.0,
            ev: 0.0,
            ar: 0.0,
            total_dps: 700.0,
            mods: vec!["+4 to Level of all Melee Skills".into()],
            mod_factors: Vec::new(),
        };
        let qqs = build_live_comp_search_query(&qs);
        assert_eq!(
            qqs.query_body["query"]["filters"]["equipment_filters"]["filters"]["dps"]["min"],
            630
        );
        let q_filters = qqs.query_body["query"]["stats"][0]["filters"].as_array().unwrap();
        assert_eq!(q_filters[0]["id"], STAT_MELEE_LVL_EXP);
        assert_eq!(q_filters[0]["value"]["min"], 4);

        // 3. Focus with 31% Fire Res + 26 Int (lowered thresholds >=25% EleRes & >=20 Attr)
        let foc = LiveCompQueryInput {
            league: "Conquerors of Wraeclast".into(),
            slot_key: "Focus".into(),
            base_type: "Tasalian Focus".into(),
            ilvl: 80,
            corrupted: false,
            es: 280.0,
            ev: 0.0,
            ar: 0.0,
            total_dps: 0.0,
            mods: vec![
                "+31% to Fire Resistance".into(),
                "+26 to Intelligence".into(),
            ],
            mod_factors: Vec::new(),
        };
        let qf = build_live_comp_search_query(&foc);
        assert_eq!(
            qf.query_body["query"]["filters"]["equipment_filters"]["filters"]["es"]["min"],
            238 // 280 * 0.85
        );
        let f_ids: Vec<&str> = qf.query_body["query"]["stats"][0]["filters"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|f| f["id"].as_str())
            .collect();
        assert!(f_ids.contains(&STAT_ELE_RES), "31% Fire Res should not be dropped");
        assert!(f_ids.contains(&STAT_ATTRS), "26 Int should not be dropped");
    }

    #[test]
    fn key_stats_reads_extended_defences_and_strips_poe2_markup() {
        assert_eq!(
            strip_poe2_markup("[EnergyShield|Energy Shield]"),
            "Energy Shield"
        );
        let item = serde_json::json!({
            "extended": { "es": 418, "es_aug": true },
            "properties": [
                { "name": "[EnergyShield|Energy Shield]", "values": [["418", 1]] }
            ],
            "desecratedMods": ["+1 to Level of all [Minion] Skills"],
            "explicitMods": [
                "85% increased [EnergyShield|Energy Shield]",
                { "description": "+41% to [Resistances|Fire Resistance]" },
                { "description": "+33 to [Intelligence]" }
            ]
        });
        let ks = extract_listing_key_stats(&item, 82);
        assert!(ks.contains("418 ES"), "expected extended ES in key_stats: {ks}");
        assert!(ks.contains("i82"), "expected ilvl in key_stats: {ks}");
        assert!(ks.contains("+1 to Level of all Minion Skills"), "expected stripped mod: {ks}");
        assert!(ks.contains("Fire Resistance"), "expected stripped object-shaped Fire Res: {ks}");
        assert!(ks.contains("Intelligence"), "expected stripped object-shaped Int: {ks}");
        assert!(!ks.contains('['), "markup brackets must be stripped: {ks}");
    }

    #[test]
    fn compound_alloy_splitting_and_t1_9pct_minion_speed_filter() {
        // P0-1: Compound Alloy string must NOT grab `15` from Phys Damage for `to all Attributes`!
        let clauses = split_mod_clauses("(15—20)% increased Physical Damage+(7—10) to all Attributes");
        assert_eq!(
            clauses,
            vec![
                "(15—20)% increased Physical Damage",
                "+(7—10) to all Attributes"
            ]
        );
        let qs = LiveCompQueryInput {
            league: "Conquerors of Wraeclast".into(),
            slot_key: "Quarterstaff".into(),
            base_type: "Gothic Quarterstaff".into(),
            ilvl: 81,
            corrupted: false,
            es: 0.0,
            ev: 0.0,
            ar: 0.0,
            total_dps: 680.0,
            mods: vec![
                "+4 to Level of all Melee Skills".into(),
                "(15—20)% increased Physical Damage+(7—10) to all Attributes".into(),
            ],
            mod_factors: Vec::new(),
        };
        let q_qs = build_live_comp_search_query(&qs);
        let attrs_min = q_qs.query_body["query"]["stats"][0]["filters"]
            .as_array()
            .unwrap()
            .iter()
            .find(|f| f["id"] == STAT_ATTRS)
            .and_then(|f| f["value"]["min"].as_u64())
            .unwrap_or(0);
        // 7 * 3 * 0.80 = 16 (NEVER 15 * 3 * 0.80 = 36!)
        assert!(
            attrs_min <= 17,
            "compound alloy must NOT hallucinate Attr>=36, got Attr>={attrs_min}"
        );

        // P0-2: T1 9% Minion Attack and Cast Speed must trigger MinionSpd>=7%
        let ring = LiveCompQueryInput {
            league: "Conquerors of Wraeclast".into(),
            slot_key: "Ring".into(),
            base_type: "Unset Ring".into(),
            ilvl: 82,
            corrupted: false,
            es: 0.0,
            ev: 0.0,
            ar: 0.0,
            total_dps: 0.0,
            mods: vec![
                "Minions have 32% increased maximum Life".into(),
                "Minions have 9% increased Attack and Cast Speed".into(),
                "Minions have +16% to all Elemental Resistances".into(),
            ],
            mod_factors: Vec::new(),
        };
        let q_r = build_live_comp_search_query(&ring);
        let spd_filter = q_r.query_body["query"]["stats"][0]["filters"]
            .as_array()
            .unwrap()
            .iter()
            .find(|f| f["id"] == STAT_MINION_SPEED_EXP)
            .expect("T1 9% Minion AS must emit STAT_MINION_SPEED_EXP");
        assert_eq!(spd_filter["value"]["min"], 7);
    }

    #[test]
    fn disk_cache_hit_within_ttl_and_stale_fallback_during_429_cooldown() {
        let dir = TestDir::new("cache-ttl");
        let cache_path = live_comps_cache_path(&dir.0);
        let rl_path = trade2_rate_limit_path(&dir.0);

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
            stale: false,
            elapsed_ms: 420.0,
            total_matches: 14,
            comp_count: 2,
            floor_div: Some(8.0),
            median_div: Some(10.0),
            ingested_new: 2,
            filter_summary: vec!["armour.focus".into(), "ES>=378".into(), "+1 Minion".into()],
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
        assert!(!hit.stale);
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

        // Active >5s 429 cooldown returns stale cached comp instead of failing
        let future_ms = now_epoch_millis() + 30_000;
        save_trade2_rate_limit(
            &rl_path,
            &Trade2RateLimitState {
                next_allowed_epoch_ms: future_ms,
                retry_after_epoch_ms: future_ms,
            },
        );
        let fallback = check_cross_process_rate_limit(&rl_path, &cache_path, "0123456789abcdef")
            .expect("stale fallback should succeed")
            .expect("expected stale hit");
        assert!(fallback.from_cache);
        assert!(fallback.stale);

        // Without stale entry, fails fast with HTTP 429 cooldown message
        let err = check_cross_process_rate_limit(&rl_path, &cache_path, "missinghash00000")
            .expect_err("expected fast 429 cooldown error");
        assert!(err.to_string().contains("HTTP 429 cooldown"), "err={err}");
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

    #[test]
    fn poe2price_mod_factors_boost_high_multiplier_filters_into_top_4() {
        // Without mod_factors: +1 Minion, Spirit, MinionLife, Rarity win the 4 slots (EleRes, MinionCrit, MinionSpd dropped).
        // With poe2price -m factors: +1 Minion (x21.26), EleRes (x3.31), Minion Crit (x2.24), Minion AS (x1.70)
        // must automatically claim all 4 Trade2 filter slots!
        let mut inp = LiveCompQueryInput {
            league: "Conquerors of Wraeclast".into(),
            slot_key: "Focus".into(),
            base_type: "Sacred Focus".into(),
            ilvl: 82,
            corrupted: false,
            es: 410.0,
            ev: 0.0,
            ar: 0.0,
            total_dps: 0.0,
            mods: vec![
                "+1 to Level of all Minion Skills (desecrated)".into(),
                "+40 to Spirit".into(),
                "Minions have 32% increased maximum Life".into(),
                "Minions have 9% increased Attack and Cast Speed".into(),
                "Minions have 24% increased Critical Hit Chance".into(),
                "20% increased Rarity of Items found".into(),
                "+45% to Lightning Resistance".into(),
                "+37% to Cold Resistance".into(),
            ],
            mod_factors: Vec::new(),
        };

        let base_q = build_live_comp_search_query(&inp);
        let base_ids: Vec<&str> = base_q.query_body["query"]["stats"][0]["filters"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|f| f["id"].as_str())
            .collect();
        assert_eq!(base_ids.len(), MAX_UNAUTH_STAT_FILTERS);
        assert!(
            !base_ids.contains(&STAT_ELE_RES),
            "baseline without mod_factors should drop EleRes past cap: {base_ids:?}"
        );

        inp.mod_factors = vec![
            ("+1 to Level of all Minion Skills".into(), 21.26),
            ("pseudo_total_elemental_resistance".into(), 3.31),
            ("Minions have 24% increased Critical Hit Chance".into(), 2.24),
            ("Minions have 9% increased Attack and Cast Speed".into(), 1.70),
            ("+40 to Spirit".into(), 1.05),
            ("Minions have 32% increased maximum Life".into(), 1.02),
            ("20% increased Rarity of Items found".into(), 0.85),
        ];

        let boosted_q = build_live_comp_search_query(&inp);
        let boosted_ids: Vec<&str> = boosted_q.query_body["query"]["stats"][0]["filters"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|f| f["id"].as_str())
            .collect();
        assert_eq!(boosted_ids.len(), MAX_UNAUTH_STAT_FILTERS);
        assert_eq!(boosted_ids[0], STAT_MINION_LVL_DES);
        assert!(
            boosted_ids.contains(&STAT_ELE_RES),
            "x3.31 EleRes must win top-4 slot: {boosted_ids:?}"
        );
        assert!(
            boosted_ids.contains(&STAT_MINION_CRIT_CHANCE_EXP),
            "x2.24 Minion Crit must win top-4 slot: {boosted_ids:?}"
        );
        assert!(
            boosted_ids.contains(&STAT_MINION_SPEED_EXP),
            "x1.70 Minion AS must win top-4 slot: {boosted_ids:?}"
        );
        assert!(
            !boosted_ids.contains(&STAT_RARITY_EXP),
            "x0.85 Rarity must be displaced: {boosted_ids:?}"
        );
    }

    #[test]
    fn all_54_poe2_1_0_slots_and_item_classes_map_to_valid_trade2_categories() {
        let expected_54: &[(&str, &str)] = &[
            ("Amulet", "accessory.amulet"),
            ("Belt", "accessory.belt"),
            ("Body Armour (DEX)", "armour.chest"),
            ("Body Armour (DEX/INT)", "armour.chest"),
            ("Body Armour (INT)", "armour.chest"),
            ("Body Armour (STR)", "armour.chest"),
            ("Body Armour (STR/DEX)", "armour.chest"),
            ("Body Armour (STR/DEX/INT)", "armour.chest"),
            ("Body Armour (STR/INT)", "armour.chest"),
            ("Boots (DEX)", "armour.boots"),
            ("Boots (DEX/INT)", "armour.boots"),
            ("Boots (INT)", "armour.boots"),
            ("Boots (STR)", "armour.boots"),
            ("Boots (STR/DEX)", "armour.boots"),
            ("Boots (STR/INT)", "armour.boots"),
            ("Bow", "weapon.bow"),
            ("Buckler", "armour.buckler"),
            ("Claw", "weapon.claw"),
            ("Crest Shield", "armour.crestshield"),
            ("Crossbow", "weapon.crossbow"),
            ("Dagger", "weapon.dagger"),
            ("Emerald Jewel", "jewel"),
            ("Flail", "weapon.flail"),
            ("Focus", "armour.focus"),
            ("Gloves (DEX)", "armour.gloves"),
            ("Gloves (DEX/INT)", "armour.gloves"),
            ("Gloves (INT)", "armour.gloves"),
            ("Gloves (STR)", "armour.gloves"),
            ("Gloves (STR/DEX)", "armour.gloves"),
            ("Gloves (STR/INT)", "armour.gloves"),
            ("Helmet (DEX)", "armour.helmet"),
            ("Helmet (DEX/INT)", "armour.helmet"),
            ("Helmet (INT)", "armour.helmet"),
            ("Helmet (STR)", "armour.helmet"),
            ("Helmet (STR/DEX)", "armour.helmet"),
            ("Helmet (STR/INT)", "armour.helmet"),
            ("One-Hand Axe", "weapon.oneaxe"),
            ("One-Hand Mace", "weapon.onemace"),
            ("One-Hand Sword", "weapon.onesword"),
            ("Quarterstaff", "weapon.warstaff"),
            ("Quiver", "armour.quiver"),
            ("Ring", "accessory.ring"),
            ("Ruby Jewel", "jewel"),
            ("Sapphire Jewel", "jewel"),
            ("Sceptre", "weapon.sceptre"),
            ("Spear", "weapon.spear"),
            ("Staff", "weapon.staff"),
            ("Talisman", "weapon.talisman"),
            ("Targe", "armour.targe"),
            ("Tower Shield", "armour.towershield"),
            ("Two-Hand Axe", "weapon.twoaxe"),
            ("Two-Hand Mace", "weapon.twomace"),
            ("Two-Hand Sword", "weapon.twosword"),
            ("Wand", "weapon.wand"),
        ];
        assert_eq!(expected_54.len(), 54);
        for &(slot, want) in expected_54 {
            let got = slot_key_to_trade2_category(slot)
                .unwrap_or_else(|| panic!("slot '{slot}' returned None"));
            assert_eq!(got, want, "slot '{slot}' mapped to wrong Trade2 category");
            assert!(
                VALID_TRADE2_CATEGORIES.contains(&got),
                "category '{got}' for '{slot}' is not in VALID_TRADE2_CATEGORIES"
            );
        }

        // Also verify raw PoE2 Item Class plurals / hyphenless / Trap / Flask forms
        for &(raw_cls, want) in &[
            ("Two Hand Swords", "weapon.twosword"),
            ("One Hand Swords", "weapon.onesword"),
            ("Two-Handed Sword", "weapon.twosword"),
            ("Two Hand Axes", "weapon.twoaxe"),
            ("One Hand Axes", "weapon.oneaxe"),
            ("Two Hand Maces", "weapon.twomace"),
            ("One Hand Maces", "weapon.onemace"),
            ("Quarterstaves", "weapon.warstaff"),
            ("Staves", "weapon.staff"),
            ("Foci", "armour.focus"),
            ("Talismans", "weapon.talisman"),
            ("Traps", "weapon.trap"),
            ("Trap", "weapon.trap"),
            ("Shields", "armour.shield"),
            ("Jewels", "jewel"),
        ] {
            let got = slot_key_to_trade2_category(raw_cls)
                .unwrap_or_else(|| panic!("item class '{raw_cls}' returned None"));
            assert_eq!(got, want, "item class '{raw_cls}'");
            assert!(VALID_TRADE2_CATEGORIES.contains(&got));
        }

        // Regression test: Holy Longsword ("Two-Hand Sword") MUST emit type_filters.category = weapon.twosword
        // (never unfiltered across Quarterstaves / Talismans / Traps!)
        let sword = LiveCompQueryInput {
            league: "Conquerors of Wraeclast".into(),
            slot_key: "Two-Hand Sword".into(),
            base_type: "Holy Longsword".into(),
            ilvl: 81,
            corrupted: false,
            es: 0.0,
            ev: 0.0,
            ar: 0.0,
            total_dps: 428.0,
            mods: vec![
                "61% increased Physical Damage + +140 to Accuracy Rating".into(),
                "111% increased Physical Damage".into(),
                "+26 to Dexterity".into(),
            ],
            mod_factors: Vec::new(),
        };
        let built = build_live_comp_search_query(&sword);
        assert_eq!(
            built.query_body["query"]["filters"]["type_filters"]["filters"]["category"]["option"],
            "weapon.twosword",
            "Two-Hand Sword query must filter category=weapon.twosword"
        );
        // Must NOT pin query.type to Holy Longsword (not a chase-implicit base; compares all 2H swords)
        assert!(
            built.query_body["query"].get("type").is_none(),
            "Holy Longsword should use weapon.twosword category, not single-base query.type"
        );
        assert!(
            built.filter_summary.iter().any(|s| s == "weapon.twosword"),
            "filter_summary must show weapon.twosword: {:?}",
            built.filter_summary
        );
    }
}
