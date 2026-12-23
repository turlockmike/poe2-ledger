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
    CraftState, FAM_ALL_RES, FAM_ATK_SPEED, FAM_BOW_PROJ_DMG, FAM_CAST_SPEED, FAM_CHARM_SLOTS,
    FAM_CRAFTED_CHASE, FAM_CRIT_CHANCE, FAM_CRIT_MULTI, FAM_DESEC_CB, FAM_DESEC_RES_T1,
    FAM_DESEC_S, FAM_ELDRA_S, FAM_ES_RECHARGE, FAM_FLAT_ATK, FAM_FLAT_ELE, FAM_FLAT_ES,
    FAM_GOOD_CHAOS_RES, FAM_GOOD_INT, FAM_GOOD_LIFE, FAM_GOOD_MANA, FAM_GOOD_RARITY, FAM_GOOD_RES,
    FAM_GOOD_RES_T1, FAM_GOOD_SPIRIT, FAM_MELEE_LVL, FAM_MINION, FAM_MS, FAM_PCT_ES, FAM_PHYS_PCT,
    FAM_PROJ_LVL, FAM_SPELL_DMG, FAM_SPELL_LVL, FLG_CRAFTED, FLG_DESEC, FLG_FM_VEILED, FLG_FRAC,
    FLG_VEILED, GREATER_IRON_RUNE_PCT, ItemMeta, LeafValuator, SCEPTRE_TIER_META,
    SCEPTRE_TIER_RATTLING, SLOT_AMULET, SLOT_BELT, SLOT_BODY, SLOT_BOOTS, SLOT_BOW, SLOT_CROSSBOW,
    SLOT_FOCUS, SLOT_GLOVES, SLOT_HELMET, SLOT_JEWEL, SLOT_QUARTERSTAFF, SLOT_QUIVER, SLOT_RING,
    SLOT_SCEPTRE, SLOT_SWORD, SLOT_WAND, crafting_base_floor_d, iron_rune_pct_per_socket, mod_fam,
    mod_side, mod_val, projected_defences, projected_es, sceptre_base_tier_from_name,
    slot_key_to_id,
};
use poe2_craft_solver::{
    compute_belt_flask_score, compute_mod_minion_score, is_top_tier_base, is_top_tier_base_name,
    lookup_base,
};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::Path;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// Current schema version for `live_surface_<slot>.json`.
pub const LIVE_SURFACE_SCHEMA_VERSION: u32 = 1;

/// Default disk-cache TTL in seconds (4 hours) to avoid unnecessary GGG API churn.
pub const LIVE_SURFACE_TTL_SECS: u64 = 14_400;

/// Explicit staleness warning threshold in seconds (6 hours).
pub const LIVE_SURFACE_STALE_WARN_SECS: u64 = 21_600;

const SURFACE_USER_AGENT: &str = "poe2-crafting-bench/2.0 (live-surface)";

/// Canonical slot ID alias for `Two-Hand Sword` Live Trade2 Surfaces (`SLOT_SWORD`).
pub const SLOT_TWO_HAND_SWORD: u8 = SLOT_SWORD;

/// All 18 canonical PoE2 1.0 high-value slots with configured Live Trade2 Slot Surfaces.
pub const SUPPORTED_SURFACE_SLOTS: &[&str] = &[
    "Boots (INT)",
    "Gloves (INT)",
    "Gloves (STR/INT)",
    "Gloves (DEX/INT)",
    "Helmet (INT)",
    "Focus",
    "Body Armour (INT)",
    "Amulet",
    "Two-Hand Sword",
    "Crossbow",
    "Sceptre",
    "Ring",
    "Belt",
    "Wand",
    "Quarterstaff",
    "Bow",
    "Quiver",
    "Sapphire Jewel",
];

// Verified PoE2 1.0 Trade2 stat IDs
const STAT_MOVEMENT_SPEED: &str = "pseudo.pseudo_increased_movement_speed";
const STAT_HORROR_CRAFT: &str = "crafted.stat_2081918629";
const STAT_MINION_LVL_EXP: &str = "explicit.stat_2162097452";
const STAT_MINION_LVL_DES: &str = "desecrated.stat_2162097452";
const STAT_MINION_LVL_FRAC: &str = "fractured.stat_2162097452";
const STAT_SPELL_LVL_EXP: &str = "explicit.stat_124131830";
const STAT_SPELL_LVL_FRAC: &str = "fractured.stat_124131830";
const STAT_MELEE_LVL_EXP: &str = "explicit.stat_9187492";
const STAT_MELEE_LVL_FRAC: &str = "fractured.stat_9187492";
const STAT_ATTACK_LVL_EXP: &str = "explicit.stat_3035140377";
const STAT_ATTACK_LVL_CRAFT: &str = "crafted.stat_3035140377";
const STAT_PROJ_LVL_EXP: &str = "explicit.stat_1202301673";
const STAT_PROJ_LVL_FRAC: &str = "fractured.stat_1202301673";
const STAT_GRENADE_DOUBLE_DES: &str = "desecrated.stat_538981065";
const STAT_GRENADE_CD_DES: &str = "desecrated.stat_2250681686";
const STAT_SPIRIT_EXP: &str = "explicit.stat_3981240776";
const STAT_SPIRIT_DES: &str = "desecrated.stat_3981240776";
const STAT_SPIRIT_FRAC: &str = "fractured.stat_3981240776";
const STAT_LIGHTNING_SPELL_LVL_EXP: &str = "explicit.stat_1545858329";
const STAT_FIRE_SPELL_LVL_EXP: &str = "explicit.stat_591105508";
const STAT_COLD_SPELL_LVL_EXP: &str = "explicit.stat_2254480358";
const STAT_PHYS_SPELL_LVL_EXP: &str = "explicit.stat_1600707273";
const STAT_CAST_SPEED_EXP: &str = "explicit.stat_2891184298";
const STAT_MINION_SPEED_EXP: &str = "explicit.stat_3091578504";
const STAT_PCT_SPIRIT_EXP: &str = "explicit.stat_3984865854";
const STAT_ALLY_ATK_SPEED_EXP: &str = "explicit.stat_1998951374";
const STAT_MINION_CRIT_CHANCE_EXP: &str = "explicit.stat_491450213";
const STAT_MINION_CRIT_DMG_EXP: &str = "explicit.stat_1854213750";
const STAT_MINION_ALL_RES_EXP: &str = "explicit.stat_1423639565";
const STAT_MINION_LIFE_EXP: &str = "explicit.stat_770672621";
const STAT_MINION_AOE_EXP: &str = "explicit.stat_3811191316";
const STAT_OFFERING_DUR_EXP: &str = "explicit.stat_2957407601";
const STAT_MELEE_SPLASH_CRAFT: &str = "crafted.stat_3249412463";
const STAT_MELEE_SPLASH_EXP: &str = "explicit.stat_3249412463";
const STAT_MELEE_SPLASH_FRAC: &str = "fractured.stat_3249412463";
const STAT_RARITY_EXP: &str = "explicit.stat_3917489142";
const STAT_ELE_RES: &str = "pseudo.pseudo_total_elemental_resistance";
const STAT_CHAOS_RES: &str = "pseudo.pseudo_total_chaos_resistance";
const STAT_LIFE: &str = "pseudo.pseudo_total_life";

/// Canonicalize a supported Live Trade2 Slot Surface slot key, returning `(canonical_key, slot_id)`.
fn resolve_supported_surface_slot(slot_key: &str) -> Option<(&'static str, u8)> {
    match slot_key.trim().to_ascii_lowercase().as_str() {
        "boots (int)" | "boots_int" => Some(("Boots (INT)", SLOT_BOOTS)),
        "gloves (int)" | "gloves_int" => Some(("Gloves (INT)", SLOT_GLOVES)),
        "gloves (str/int)" | "gloves_str_int" => Some(("Gloves (STR/INT)", SLOT_GLOVES)),
        "gloves (dex/int)" | "gloves_dex_int" => Some(("Gloves (DEX/INT)", SLOT_GLOVES)),
        "helmet (int)" | "helmet_int" => Some(("Helmet (INT)", SLOT_HELMET)),
        "focus" | "foci" => Some(("Focus", SLOT_FOCUS)),
        "body armour (int)" | "body_armour_int" | "body" => Some(("Body Armour (INT)", SLOT_BODY)),
        "amulet" | "amulets" => Some(("Amulet", SLOT_AMULET)),
        "two-hand sword" | "two_hand_sword" | "two hand sword" | "two-hand swords"
        | "twohand_sword" | "2h sword" => Some(("Two-Hand Sword", SLOT_TWO_HAND_SWORD)),
        "crossbow" | "crossbows" | "xbow" => Some(("Crossbow", SLOT_CROSSBOW)),
        "sceptre" | "sceptres" => Some(("Sceptre", SLOT_SCEPTRE)),
        "ring" | "rings" => Some(("Ring", SLOT_RING)),
        "belt" | "belts" => Some(("Belt", SLOT_BELT)),
        "wand" | "wands" => Some(("Wand", SLOT_WAND)),
        "quarterstaff" | "quarterstaves" | "warstaff" => Some(("Quarterstaff", SLOT_QUARTERSTAFF)),
        "bow" | "bows" => Some(("Bow", SLOT_BOW)),
        "quiver" | "quivers" => Some(("Quiver", SLOT_QUIVER)),
        "sapphire jewel" | "sapphire_jewel" | "jewel" | "jewels" => {
            Some(("Sapphire Jewel", SLOT_JEWEL))
        }
        "ruby jewel" | "ruby_jewel" => Some(("Ruby Jewel", SLOT_JEWEL)),
        "emerald jewel" | "emerald_jewel" => Some(("Emerald Jewel", SLOT_JEWEL)),
        _ => None,
    }
}

/// True if `slot_key` has a configured Live Trade2 Slot Surface profile (18 slots + Ruby/Emerald Jewels).
pub fn is_live_surface_supported(slot_key: &str) -> bool {
    resolve_supported_surface_slot(slot_key).is_some()
}

#[inline]
fn is_hybrid_gloves_slot(slot_id: u8, slot_key: &str) -> bool {
    slot_id == SLOT_GLOVES && !slot_key.eq_ignore_ascii_case("Gloves (INT)")
}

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
    #[serde(default)]
    pub has_grenade: bool,
    pub listed_es: f64,
    pub proj_es: f64,
    pub ele_res: f64,
    pub chaos_res: f64,
    pub int_attr: f64,
    pub rarity: f64,
    #[serde(default)]
    pub minion_skills: u8,
    #[serde(default)]
    pub spell_skills: u8,
    #[serde(default)]
    pub melee_skills: u8,
    #[serde(default)]
    pub proj_skills: u8,
    #[serde(default)]
    pub cast_speed: f64,
    #[serde(default)]
    pub atk_speed: f64,
    #[serde(default)]
    pub es_recharge: f64,
    #[serde(default)]
    pub crit_score: f64,
    #[serde(default)]
    pub more_spell_dmg: f64,
    #[serde(default)]
    pub flat_atk_dmg: f64,
    #[serde(default)]
    pub spirit: f64,
    #[serde(default)]
    pub quality: u8,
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

impl SurfaceListing {
    /// True if this Crossbow listing carries a high-impact Grenade modifier
    /// (Grenade Cooldown Use, Double-Grenade detonation chance, or Grenade Damage),
    /// or came from a Desecrated / Grenade Crossbow surface query.
    #[inline]
    pub fn has_grenade_mod(&self) -> bool {
        self.has_grenade
            || self.key_stats.to_ascii_lowercase().contains("grenade")
            || (self.source_query.starts_with("xb_")
                && (self.source_query.contains("desec") || self.source_query.contains("grenade")))
    }

    /// True if this Two-Hand Sword listing carries a Ready Stance / Buried Blades Abyssal modifier.
    #[inline]
    pub fn has_ready_stance(&self) -> bool {
        let low = self.key_stats.to_ascii_lowercase();
        self.flat_atk_dmg >= 40.0
            || low.contains("ready stance")
            || low.contains("buried blades")
    }

    /// True if this Belt listing belongs to the Minion Belt archetype (Melee Splash / Minion Life /
    /// Minion AoE / Offering Duration).
    #[inline]
    pub fn has_minion_belt_mod(&self) -> bool {
        let low = self.key_stats.to_ascii_lowercase();
        self.minion_skills > 0
            || self.more_spell_dmg >= 25.0
            || self.source_query.starts_with("bl_minion_")
            || low.contains("melee splash")
            || low.contains("minion")
            || low.contains("offering")
    }

    /// True if this Ring listing belongs to the Minion Ring archetype (Minion Crit Chance/Dmg,
    /// Minion All Ele Res, Minion Max Life, or Minion Damage).
    #[inline]
    pub fn has_minion_ring_mod(&self) -> bool {
        let low = self.key_stats.to_ascii_lowercase();
        self.minion_skills > 0
            || self.more_spell_dmg >= 30.0
            || self.source_query.starts_with("rg_minion_")
            || low.contains("minion")
    }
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

/// On-disk `live_surface_<slot>.json` payload (4-hour TTL, atomic write).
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
    #[serde(default)]
    pub clean_base_floor_by_base: HashMap<String, f64>,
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
    #[serde(default)]
    pub sockets: u8,
    #[serde(default)]
    pub minion_skills: u8,
    #[serde(default)]
    pub spell_skills: u8,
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

/// Declarative Trade2 query builder replacing per-slot JSON closures.
struct SurfaceQueryBuilder {
    category: &'static str,
    rarity_opt: &'static str,
    base_type: Option<&'static str>,
    min_ar: Option<u64>,
    min_ev: Option<u64>,
    max_ar_zero: bool,
    max_ev_zero: bool,
    min_es: Option<u64>,
    min_dps: Option<u64>,
    min_pdps: Option<u64>,
    min_sockets: Option<u64>,
    max_sockets: Option<u64>,
    min_ilvl: Option<u64>,
    min_quality: Option<u64>,
    fractured_false: bool,
    desecrated_opt: Option<&'static str>,
    and_filters: Vec<serde_json::Value>,
    extra_groups: Vec<serde_json::Value>,
}

impl SurfaceQueryBuilder {
    fn new(category: &'static str) -> Self {
        Self {
            category,
            rarity_opt: "nonunique",
            base_type: None,
            min_ar: None,
            min_ev: None,
            max_ar_zero: false,
            max_ev_zero: false,
            min_es: None,
            min_dps: None,
            min_pdps: None,
            min_sockets: None,
            max_sockets: None,
            min_ilvl: None,
            min_quality: None,
            fractured_false: false,
            desecrated_opt: None,
            and_filters: Vec::new(),
            extra_groups: Vec::new(),
        }
    }

    fn rarity(mut self, r: &'static str) -> Self { self.rarity_opt = r; self }
    fn base_type(mut self, bt: &'static str) -> Self { self.base_type = Some(bt); self }
    fn pure_int(mut self) -> Self { self.max_ar_zero = true; self.max_ev_zero = true; self }
    fn hybrid_str_int(mut self) -> Self { self.min_ar = Some(1); self.max_ev_zero = true; self }
    fn hybrid_dex_int(mut self) -> Self { self.min_ev = Some(1); self.max_ar_zero = true; self }
    fn min_es(mut self, v: u64) -> Self { if v > 0 { self.min_es = Some(v); } self }
    fn min_dps(mut self, v: u64) -> Self { if v > 0 { self.min_dps = Some(v); } self }
    fn min_pdps(mut self, v: u64) -> Self { if v > 0 { self.min_pdps = Some(v); } self }
    fn sockets(mut self, mn: u64, mx: Option<u64>) -> Self { self.min_sockets = Some(mn); self.max_sockets = mx; self }
    fn min_ilvl(mut self, v: u64) -> Self { self.min_ilvl = Some(v); self }
    fn min_quality(mut self, v: u64) -> Self { self.min_quality = Some(v); self }
    fn unfractured(mut self) -> Self { self.fractured_false = true; self }
    fn desecrated(mut self, opt: &'static str) -> Self { self.desecrated_opt = Some(opt); self }

    fn horror(mut self, mode: Option<bool>) -> Self {
        match mode {
            Some(true) => self.and_filters.push(serde_json::json!({ "id": STAT_HORROR_CRAFT, "value": { "min": 55 } })),
            Some(false) => self.extra_groups.push(serde_json::json!({ "type": "not", "filters": [{ "id": STAT_HORROR_CRAFT }] })),
            None => {}
        }
        self
    }

    fn stat_range(mut self, id: &str, mn: Option<u64>, mx: Option<u64>) -> Self {
        if mn.is_some() || mx.is_some() {
            let mut val = serde_json::Map::new();
            if let Some(a) = mn { val.insert("min".into(), serde_json::json!(a)); }
            if let Some(b) = mx { val.insert("max".into(), serde_json::json!(b)); }
            self.and_filters.push(serde_json::json!({ "id": id, "value": serde_json::Value::Object(val) }));
        }
        self
    }

    fn group(mut self, g: serde_json::Value) -> Self { self.extra_groups.push(g); self }

    fn build(self, tag: &'static str, max_fetch: usize) -> SurfaceQuerySpec {
        let mut equip_f = serde_json::Map::new();
        if let Some(ar) = self.min_ar {
            equip_f.insert("ar".into(), serde_json::json!({ "min": ar }));
        } else if self.max_ar_zero {
            equip_f.insert("ar".into(), serde_json::json!({ "max": 0 }));
        }
        if let Some(ev) = self.min_ev {
            equip_f.insert("ev".into(), serde_json::json!({ "min": ev }));
        } else if self.max_ev_zero {
            equip_f.insert("ev".into(), serde_json::json!({ "max": 0 }));
        }
        if let Some(es) = self.min_es {
            equip_f.insert("es".into(), serde_json::json!({ "min": es }));
        }
        if let Some(dps) = self.min_dps {
            equip_f.insert("dps".into(), serde_json::json!({ "min": dps }));
        }
        if let Some(pdps) = self.min_pdps {
            equip_f.insert("pdps".into(), serde_json::json!({ "min": pdps }));
        }
        if let Some(mn) = self.min_sockets {
            let mut sock = serde_json::Map::new();
            sock.insert("min".into(), serde_json::json!(mn));
            if let Some(mx) = self.max_sockets {
                sock.insert("max".into(), serde_json::json!(mx));
            }
            equip_f.insert("rune_sockets".into(), serde_json::Value::Object(sock));
        }
        let mut misc_f = serde_json::Map::new();
        misc_f.insert("corrupted".into(), serde_json::json!({ "option": "false" }));
        if self.fractured_false {
            misc_f.insert("fractured_item".into(), serde_json::json!({ "option": "false" }));
        }
        if let Some(des) = self.desecrated_opt {
            misc_f.insert("desecrated".into(), serde_json::json!({ "option": des }));
        }
        if let Some(il) = self.min_ilvl {
            misc_f.insert("ilvl".into(), serde_json::json!({ "min": il }));
        }
        if let Some(q) = self.min_quality {
            misc_f.insert("quality".into(), serde_json::json!({ "min": q }));
        }
        let mut stat_groups: Vec<serde_json::Value> = Vec::new();
        if !self.and_filters.is_empty() || self.extra_groups.is_empty() {
            stat_groups.push(serde_json::json!({ "type": "and", "filters": self.and_filters }));
        }
        stat_groups.extend(self.extra_groups);

        let mut filters_obj = serde_json::Map::new();
        filters_obj.insert(
            "type_filters".into(),
            serde_json::json!({ "filters": { "category": { "option": self.category }, "rarity": { "option": self.rarity_opt } } }),
        );
        if !equip_f.is_empty() {
            filters_obj.insert(
                "equipment_filters".into(),
                serde_json::json!({ "filters": serde_json::Value::Object(equip_f) }),
            );
        }
        filters_obj.insert(
            "misc_filters".into(),
            serde_json::json!({ "filters": serde_json::Value::Object(misc_f) }),
        );

        let mut query_obj = serde_json::Map::new();
        query_obj.insert("status".into(), serde_json::json!({ "option": "securable" }));
        if let Some(bt) = self.base_type {
            query_obj.insert("type".into(), serde_json::json!(bt));
        }
        query_obj.insert("stats".into(), serde_json::Value::Array(stat_groups));
        query_obj.insert("filters".into(), serde_json::Value::Object(filters_obj));

        SurfaceQuerySpec {
            tag,
            max_fetch,
            body: serde_json::json!({
                "query": serde_json::Value::Object(query_obj),
                "sort": { "price": "asc" }
            }),
        }
    }
}

fn boots_int_query_specs() -> Vec<SurfaceQuerySpec> {
    let b = || SurfaceQueryBuilder::new("armour.boots").pure_int().sockets(2, None);
    vec![
        b().min_es(175).stat_range(STAT_MOVEMENT_SPEED, Some(35), None).horror(Some(true)).build("s2_ms35_horror_es175", 30),
        b().min_es(275).stat_range(STAT_MOVEMENT_SPEED, Some(35), None).horror(Some(true)).build("s2_ms35_horror_es275", 30),
        b().min_es(190).stat_range(STAT_MOVEMENT_SPEED, Some(35), None).horror(Some(false)).build("s2_ms35_nohorror_es190", 20),
        b().min_es(170).stat_range(STAT_MOVEMENT_SPEED, Some(30), Some(34)).horror(Some(true)).build("s2_ms30_horror_es170", 20),
        b().min_es(170).stat_range(STAT_MOVEMENT_SPEED, Some(25), Some(29)).horror(Some(true)).build("s2_ms25_horror_es170", 20),
        b().min_es(55).min_ilvl(82).unfractured().build("s2_i82_base_floor", 20),
        SurfaceQueryBuilder::new("armour.boots")
            .pure_int()
            .sockets(1, Some(1))
            .min_es(170)
            .stat_range(STAT_MOVEMENT_SPEED, Some(30), None)
            .build("s1_ms30_es170", 20),
    ]
}

fn gloves_int_query_specs() -> Vec<SurfaceQuerySpec> {
    let g = || SurfaceQueryBuilder::new("armour.gloves").pure_int();
    vec![
        g().sockets(2, None).min_es(140).horror(Some(true)).build("g2_horror_es140", 30),
        g().sockets(2, None).min_es(240).horror(Some(true)).build("g2_horror_es240", 30),
        g().sockets(2, None).min_es(160).horror(Some(false)).build("g2_nohorror_es160", 20),
        g().sockets(1, Some(1)).min_es(160).horror(Some(false)).build("g1_nohorror_es160", 20),
        g().sockets(1, Some(1)).min_es(220).horror(Some(false)).build("g1_nohorror_es220", 25),
        g().sockets(2, None).min_es(40).min_ilvl(80).unfractured().build("g2_i80_base_floor", 20),
    ]
}

fn gloves_hybrid_query_specs(kind: &str) -> Vec<SurfaceQuerySpec> {
    let g = || {
        let b = SurfaceQueryBuilder::new("armour.gloves");
        if kind.eq_ignore_ascii_case("dex_int") {
            b.hybrid_dex_int()
        } else {
            b.hybrid_str_int()
        }
    };
    vec![
        g().sockets(2, None).min_es(70).horror(Some(true)).build("g2_hyb_horror_es70", 30),
        g().sockets(2, None).min_es(115).horror(Some(true)).build("g2_hyb_horror_es115", 30),
        g().sockets(2, None).min_es(80).horror(Some(false)).build("g2_hyb_nohorror_es80", 20),
        g().sockets(1, Some(1)).min_es(80).horror(Some(false)).build("g1_hyb_nohorror_es80", 20),
        g().sockets(2, None).min_es(25).min_ilvl(80).unfractured().build("g2_hyb_i80_base_floor", 20),
    ]
}

fn focus_query_specs() -> Vec<SurfaceQuerySpec> {
    let f = || SurfaceQueryBuilder::new("armour.focus");
    let minion = || serde_json::json!({
        "type": "count", "value": { "min": 1 },
        "filters": [
            { "id": STAT_MINION_LVL_DES, "value": { "min": 1 } },
            { "id": STAT_MINION_LVL_EXP, "value": { "min": 1 } }
        ]
    });
    let noskill = || serde_json::json!({
        "type": "not",
        "filters": [
            { "id": STAT_MINION_LVL_DES },
            { "id": STAT_MINION_LVL_EXP },
            { "id": STAT_SPELL_LVL_EXP }
        ]
    });
    vec![
        f().min_es(200).group(minion()).build("f_m1_es200", 30),
        f().min_es(360).group(minion()).build("f_m1_es360", 30),
        f().min_es(200).stat_range(STAT_SPELL_LVL_EXP, Some(1), Some(1)).build("f_s1_es200", 20),
        f().min_es(340).stat_range(STAT_SPELL_LVL_EXP, Some(1), Some(1)).build("f_s1_es340", 20),
        f().min_es(400).group(noskill()).build("f_es400_noskill", 20),
        f().min_es(490).group(noskill()).build("f_es490_noskill", 20),
    ]
}

fn helmet_int_query_specs() -> Vec<SurfaceQuerySpec> {
    let h = || SurfaceQueryBuilder::new("armour.helmet").pure_int();
    let minion2 = || serde_json::json!({
        "type": "count", "value": { "min": 1 },
        "filters": [
            { "id": STAT_MINION_LVL_EXP, "value": { "min": 2 } },
            { "id": STAT_MINION_LVL_DES, "value": { "min": 2 } }
        ]
    });
    let no_minion = || serde_json::json!({
        "type": "not",
        "filters": [
            { "id": STAT_MINION_LVL_EXP },
            { "id": STAT_MINION_LVL_DES }
        ]
    });
    vec![
        h().sockets(2, None).min_es(300).group(minion2()).build("h_2s_m2_es300", 25),
        h().min_es(300).group(minion2()).build("h_m2_es300", 25),
        h().sockets(2, None).min_es(240).group(no_minion()).build("h_2s_es240_noskill", 25),
        h().sockets(2, None).min_es(360).group(no_minion()).build("h_2s_es360_noskill", 25),
        h().min_es(380).group(no_minion()).build("h_es380_noskill", 20),
        h().min_es(80).sockets(2, None).min_ilvl(80).unfractured().build("h_2s_i80_base", 20),
    ]
}

fn body_armour_int_query_specs() -> Vec<SurfaceQuerySpec> {
    let b = || SurfaceQueryBuilder::new("armour.chest").pure_int();
    let spirit = |min_sp: u64| serde_json::json!({
        "type": "count", "value": { "min": 1 },
        "filters": [
            { "id": STAT_SPIRIT_EXP, "value": { "min": min_sp } },
            { "id": STAT_SPIRIT_DES, "value": { "min": min_sp } },
            { "id": STAT_SPIRIT_FRAC, "value": { "min": min_sp } }
        ]
    });
    vec![
        b().min_es(920).build("b_es920", 20),
        b().min_es(1050).build("b_es1050", 30),
        b().min_es(1120).build("b_es1120", 20),
        // Explicit 3S finished mid-tier queries so 650-950 ES 3S robes anchor on real finished comps
        // rather than extrapolating downward from 860+ Spirit / 1050+ endgame strata.
        b().rarity("rare")
            .sockets(3, None)
            .min_es(800)
            .build("b_3s_es800", 25),
        b().rarity("rare")
            .sockets(3, None)
            .min_es(650)
            .group(spirit(45))
            .build("b_3s_spirit45_es650", 25),
        b().min_es(800).group(spirit(45)).build("b_spirit45_es800", 20),
        b().min_es(860).group(spirit(45)).build("b_spirit45_es860", 20),
        b().base_type("Vile Robe")
            .min_es(185)
            .sockets(3, None)
            .min_quality(25)
            .min_ilvl(79)
            .unfractured()
            .build("b_3s_q25_base", 20),
    ]
}

fn amulet_query_specs() -> Vec<SurfaceQuerySpec> {
    let a = || SurfaceQueryBuilder::new("accessory.amulet");
    let skill_count = |exp_id: &str, frac_id: &str, min_lvl: u64| {
        serde_json::json!({
            "type": "count", "value": { "min": 1 },
            "filters": [
                { "id": exp_id, "value": { "min": min_lvl } },
                { "id": frac_id, "value": { "min": min_lvl } }
            ]
        })
    };
    // 2 Spirit filters (explicit + fractured) paired with 2 Spell filters = 4 total (GGG unauth cap).
    let spirit_pair = |min_sp: u64| {
        serde_json::json!({
            "type": "count", "value": { "min": 1 },
            "filters": [
                { "id": STAT_SPIRIT_EXP, "value": { "min": min_sp } },
                { "id": STAT_SPIRIT_FRAC, "value": { "min": min_sp } }
            ]
        })
    };
    let spirit_all = |min_sp: u64| {
        serde_json::json!({
            "type": "count", "value": { "min": 1 },
            "filters": [
                { "id": STAT_SPIRIT_EXP, "value": { "min": min_sp } },
                { "id": STAT_SPIRIT_DES, "value": { "min": min_sp } },
                { "id": STAT_SPIRIT_FRAC, "value": { "min": min_sp } }
            ]
        })
    };
    vec![
        a().group(skill_count(STAT_SPELL_LVL_EXP, STAT_SPELL_LVL_FRAC, 3))
            .group(spirit_pair(35))
            .build("a_spell3_spirit", 25),
        a().group(skill_count(STAT_SPELL_LVL_EXP, STAT_SPELL_LVL_FRAC, 3))
            .build("a_spell3", 20),
        a().group(skill_count(STAT_MELEE_LVL_EXP, STAT_MELEE_LVL_FRAC, 3))
            .group(spirit_pair(35))
            .build("a_melee3_spirit", 25),
        a().group(skill_count(STAT_MELEE_LVL_EXP, STAT_MELEE_LVL_FRAC, 3))
            .build("a_melee3", 20),
        a().group(skill_count(STAT_MINION_LVL_EXP, STAT_MINION_LVL_FRAC, 3))
            .group(spirit_pair(35))
            .build("a_minion3_spirit", 25),
        a().group(skill_count(STAT_MINION_LVL_EXP, STAT_MINION_LVL_FRAC, 3))
            .build("a_minion3", 20),
        a().group(skill_count(STAT_PROJ_LVL_EXP, STAT_PROJ_LVL_FRAC, 3))
            .build("a_proj3", 20),
        a().base_type("Gold Amulet")
            .stat_range(STAT_RARITY_EXP, Some(16), None)
            .group(spirit_pair(35))
            .build("a_gold_rarity_spirit", 25),
        a().stat_range(STAT_RARITY_EXP, Some(24), None)
            .stat_range(STAT_SPIRIT_EXP, Some(35), None)
            .stat_range(STAT_CHAOS_RES, Some(14), None)
            .build("a_rarity_spirit_chaos", 20),
        a().group(spirit_all(45)).build("a_spirit45", 20),
    ]
}

fn two_hand_sword_query_specs() -> Vec<SurfaceQuerySpec> {
    let sw = || SurfaceQueryBuilder::new("weapon.twosword");
    // Separate +4-5 Melee chase query from +3 Attack (Battle essence) so price-asc listings never bury +4-5 Melee!
    let melee4 = || {
        serde_json::json!({
            "type": "count", "value": { "min": 1 },
            "filters": [
                { "id": STAT_MELEE_LVL_EXP, "value": { "min": 4 } },
                { "id": STAT_MELEE_LVL_FRAC, "value": { "min": 4 } }
            ]
        })
    };
    let atk3 = || {
        serde_json::json!({
            "type": "count", "value": { "min": 1 },
            "filters": [
                { "id": STAT_ATTACK_LVL_EXP, "value": { "min": 3 } },
                { "id": STAT_ATTACK_LVL_CRAFT, "value": { "min": 3 } }
            ]
        })
    };
    let no_skill_2h = || {
        serde_json::json!({
            "type": "not",
            "filters": [
                { "id": STAT_ATTACK_LVL_EXP, "value": { "min": 3 } },
                { "id": STAT_ATTACK_LVL_CRAFT, "value": { "min": 3 } },
                { "id": STAT_MELEE_LVL_EXP, "value": { "min": 4 } },
                { "id": STAT_MELEE_LVL_FRAC, "value": { "min": 4 } }
            ]
        })
    };
    vec![
        sw().sockets(2, Some(2))
            .min_pdps(650)
            .group(melee4())
            .build("tws_2s_pdps650_melee4", 25),
        sw().sockets(2, Some(2))
            .min_pdps(550)
            .group(atk3())
            .build("tws_2s_pdps550_atk3", 25),
        sw().sockets(2, Some(2))
            .min_pdps(700)
            .group(atk3())
            .build("tws_2s_pdps700_atk3", 25),
        sw().sockets(2, None)
            .min_pdps(850)
            .build("tws_2s_pdps850", 25),
        sw().sockets(3, None)
            .min_pdps(700)
            .build("tws_3s_pdps700", 25),
        sw().sockets(2, Some(2))
            .min_pdps(550)
            .group(no_skill_2h())
            .build("tws_2s_pdps550_noskill", 20),
        sw().sockets(2, None)
            .min_pdps(700)
            .min_ilvl(82)
            .unfractured()
            .build("tws_2s_pdps700_base", 20),
    ]
}

fn crossbow_query_specs() -> Vec<SurfaceQuerySpec> {
    let xb = || SurfaceQueryBuilder::new("weapon.crossbow");
    let proj5 = || {
        serde_json::json!({
            "type": "count", "value": { "min": 1 },
            "filters": [
                { "id": STAT_PROJ_LVL_EXP, "value": { "min": 5 } },
                { "id": STAT_PROJ_LVL_FRAC, "value": { "min": 5 } }
            ]
        })
    };
    let no_proj5 = || {
        serde_json::json!({
            "type": "not",
            "filters": [
                { "id": STAT_PROJ_LVL_EXP, "value": { "min": 5 } },
                { "id": STAT_PROJ_LVL_FRAC, "value": { "min": 5 } }
            ]
        })
    };
    let grenade_desec = || {
        serde_json::json!({
            "type": "count", "value": { "min": 1 },
            "filters": [
                { "id": STAT_GRENADE_DOUBLE_DES, "value": { "min": 15 } },
                { "id": STAT_GRENADE_CD_DES, "value": { "min": 1 } }
            ]
        })
    };
    vec![
        xb().sockets(2, None)
            .min_dps(450)
            .group(proj5())
            .build("xb_2s_dps450_proj5", 25),
        xb().sockets(2, None)
            .min_dps(450)
            .group(proj5())
            .group(grenade_desec())
            .build("xb_2s_dps450_proj5_grenade", 25),
        xb().sockets(2, None)
            .min_dps(600)
            .group(proj5())
            .build("xb_2s_dps600_proj5", 25),
        xb().sockets(2, None)
            .min_dps(750)
            .group(proj5())
            .build("xb_2s_dps750_proj5", 25),
        xb().sockets(2, None)
            .min_dps(600)
            .desecrated("true")
            .group(proj5())
            .build("xb_2s_dps600_proj5_desec", 25),
        xb().sockets(2, None)
            .min_dps(600)
            .group(no_proj5())
            .build("xb_2s_dps600_noproj", 20),
        xb().sockets(2, None)
            .min_ilvl(81)
            .unfractured()
            .build("xb_2s_i81_base", 20),
    ]
}

fn sceptre_query_specs() -> Vec<SurfaceQuerySpec> {
    let sc = || SurfaceQueryBuilder::new("weapon.sceptre");
    let m4 = || {
        serde_json::json!({
            "type": "count", "value": { "min": 1 },
            "filters": [
                { "id": STAT_MINION_LVL_EXP, "value": { "min": 4 } },
                { "id": STAT_MINION_LVL_FRAC, "value": { "min": 4 } }
            ]
        })
    };
    // Sceptres roll `#% increased Spirit` (explicit.stat_3984865854) and
    // `Allies in your Presence have #% increased Attack Speed` (explicit.stat_1998951374) —
    // NOT Jewel-only `Minions have #% increased Attack and Cast Speed`!
    // Explicit `Rattling Sceptre` queries (`type: "Rattling Sceptre"`) are mandatory because
    // generic `weapon.sceptre` `price: asc` queries fill up with 1ex-2d Omen/Stoic/Clasped/off-meta
    // bases long before reaching 15d+ Rattling Sceptres (`Skeletal Warrior` implicit).
    vec![
        sc().base_type("Rattling Sceptre")
            .group(m4())
            .stat_range(STAT_PCT_SPIRIT_EXP, Some(45), None)
            .stat_range(STAT_ALLY_ATK_SPEED_EXP, Some(15), None)
            .build("sc_rattling_m4_ally_spd", 25),
        sc().base_type("Rattling Sceptre")
            .group(m4())
            .stat_range(STAT_PCT_SPIRIT_EXP, Some(45), None)
            .build("sc_rattling_m4_sp45", 25),
        sc().base_type("Rattling Sceptre")
            .group(m4())
            .build("sc_rattling_m4_all", 20),
        sc().base_type("Rattling Sceptre")
            .min_ilvl(78)
            .unfractured()
            .build("sc_rattling_i78_base", 15),
        sc().group(m4())
            .stat_range(STAT_PCT_SPIRIT_EXP, Some(55), None)
            .build("sc_m4_sp55", 25),
        sc().group(m4())
            .stat_range(STAT_PCT_SPIRIT_EXP, Some(45), None)
            .stat_range(STAT_ALLY_ATK_SPEED_EXP, Some(15), None)
            .build("sc_m4_spirit_ally", 25),
        sc().group(m4())
            .stat_range(STAT_PCT_SPIRIT_EXP, Some(45), None)
            .build("sc_m4_spirit", 25),
        sc().stat_range(STAT_MINION_LVL_EXP, Some(3), Some(3))
            .stat_range(STAT_PCT_SPIRIT_EXP, Some(45), None)
            .build("sc_m3_spirit", 20),
    ]
}

fn ring_query_specs() -> Vec<SurfaceQuerySpec> {
    let rg = || SurfaceQueryBuilder::new("accessory.ring");
    let minion_crit_any = || {
        serde_json::json!({
            "type": "count", "value": { "min": 1 },
            "filters": [
                { "id": STAT_MINION_CRIT_CHANCE_EXP, "value": { "min": 20 } },
                { "id": STAT_MINION_CRIT_DMG_EXP, "value": { "min": 15 } }
            ]
        })
    };
    vec![
        rg().base_type("Breach Ring")
            .stat_range(STAT_ELE_RES, Some(80), None)
            .build("rg_breach_res", 25),
        rg().base_type("Breach Ring")
            .min_ilvl(82)
            .unfractured()
            .build("rg_breach_base", 20),
        rg().stat_range(STAT_ELE_RES, Some(90), None)
            .stat_range(STAT_CHAOS_RES, Some(18), None)
            .build("rg_res_chaos", 25),
        rg().base_type("Gold Ring")
            .stat_range(STAT_RARITY_EXP, Some(16), None)
            .stat_range(STAT_CHAOS_RES, Some(14), None)
            .build("rg_gold_rarity_chaos", 20),
        rg().stat_range(STAT_RARITY_EXP, Some(18), None)
            .stat_range(STAT_ELE_RES, Some(60), None)
            .build("rg_rarity_res", 20),
        rg().stat_range(STAT_MINION_CRIT_CHANCE_EXP, Some(20), None)
            .stat_range(STAT_MINION_CRIT_DMG_EXP, Some(15), None)
            .build("rg_minion_crit", 25),
        rg().group(minion_crit_any())
            .stat_range(STAT_MINION_ALL_RES_EXP, Some(18), None)
            .build("rg_minion_crit_res", 20),
    ]
}

fn belt_query_specs() -> Vec<SurfaceQuerySpec> {
    let bl = || SurfaceQueryBuilder::new("accessory.belt");
    let melee_splash_any = || {
        serde_json::json!({
            "type": "count", "value": { "min": 1 },
            "filters": [
                { "id": STAT_MELEE_SPLASH_CRAFT },
                { "id": STAT_MELEE_SPLASH_EXP },
                { "id": STAT_MELEE_SPLASH_FRAC }
            ]
        })
    };
    let minion_belt_sec = || {
        serde_json::json!({
            "type": "count", "value": { "min": 1 },
            "filters": [
                { "id": STAT_MINION_AOE_EXP, "value": { "min": 14 } },
                { "id": STAT_OFFERING_DUR_EXP, "value": { "min": 30 } },
                { "id": STAT_MELEE_SPLASH_CRAFT }
            ]
        })
    };
    vec![
        bl().stat_range(STAT_LIFE, Some(100), None)
            .stat_range(STAT_ELE_RES, Some(70), None)
            .stat_range(STAT_CHAOS_RES, Some(18), None)
            .build("bl_life_res_chaos", 25),
        bl().stat_range(STAT_LIFE, Some(110), None)
            .stat_range(STAT_ELE_RES, Some(80), None)
            .build("bl_life_res", 25),
        bl().stat_range(STAT_ELE_RES, Some(60), None)
            .stat_range(STAT_CHAOS_RES, Some(20), None)
            .build("bl_res_chaos", 20),
        bl().group(melee_splash_any())
            .build("bl_minion_splash", 25),
        bl().stat_range(STAT_MINION_LIFE_EXP, Some(18), None)
            .group(minion_belt_sec())
            .build("bl_minion_life_aoe", 25),
        bl().min_ilvl(82).unfractured().build("bl_i82_base", 20),
    ]
}

fn wand_query_specs() -> Vec<SurfaceQuerySpec> {
    let wd = || SurfaceQueryBuilder::new("weapon.wand");
    let spell_min = |mn: u64, mx: Option<u64>| {
        let mut val = serde_json::Map::new();
        val.insert("min".into(), serde_json::json!(mn));
        if let Some(m) = mx {
            val.insert("max".into(), serde_json::json!(m));
        }
        let v = serde_json::Value::Object(val);
        serde_json::json!({
            "type": "count", "value": { "min": 1 },
            "filters": [
                { "id": STAT_LIGHTNING_SPELL_LVL_EXP, "value": v.clone() },
                { "id": STAT_FIRE_SPELL_LVL_EXP, "value": v.clone() },
                { "id": STAT_COLD_SPELL_LVL_EXP, "value": v.clone() },
                { "id": STAT_PHYS_SPELL_LVL_EXP, "value": v }
            ]
        })
    };
    let spell4_ele3 = || {
        serde_json::json!({
            "type": "count", "value": { "min": 1 },
            "filters": [
                { "id": STAT_LIGHTNING_SPELL_LVL_EXP, "value": { "min": 4 } },
                { "id": STAT_FIRE_SPELL_LVL_EXP, "value": { "min": 4 } },
                { "id": STAT_COLD_SPELL_LVL_EXP, "value": { "min": 4 } }
            ]
        })
    };
    vec![
        wd().group(spell4_ele3())
            .stat_range(STAT_CAST_SPEED_EXP, Some(20), None)
            .build("wd_spell4_cast", 25),
        wd().group(spell_min(5, None)).build("wd_spell5", 25),
        wd().group(spell_min(4, Some(4))).build("wd_spell4", 25),
        wd().group(spell_min(3, Some(3))).build("wd_spell3", 20),
        wd().min_ilvl(81).unfractured().build("wd_i81_base", 20),
    ]
}

fn quarterstaff_query_specs() -> Vec<SurfaceQuerySpec> {
    let qs = || SurfaceQueryBuilder::new("weapon.warstaff");
    vec![
        qs().sockets(2, None).min_pdps(500).build("qs_2s_pdps500", 25),
        qs().sockets(2, None).min_pdps(650).build("qs_2s_pdps650", 25),
        qs().sockets(2, None).min_pdps(800).build("qs_2s_pdps800", 25),
        qs().sockets(2, None).min_dps(650).build("qs_2s_dps650", 20),
        qs().sockets(2, None)
            .min_ilvl(82)
            .unfractured()
            .build("qs_2s_i82_base", 20),
    ]
}

fn bow_query_specs() -> Vec<SurfaceQuerySpec> {
    let bw = || SurfaceQueryBuilder::new("weapon.bow");
    let proj4 = || {
        serde_json::json!({
            "type": "count", "value": { "min": 1 },
            "filters": [
                { "id": STAT_PROJ_LVL_EXP, "value": { "min": 4 } },
                { "id": STAT_PROJ_LVL_FRAC, "value": { "min": 4 } }
            ]
        })
    };
    let no_proj4 = || {
        serde_json::json!({
            "type": "not",
            "filters": [
                { "id": STAT_PROJ_LVL_EXP, "value": { "min": 4 } },
                { "id": STAT_PROJ_LVL_FRAC, "value": { "min": 4 } }
            ]
        })
    };
    vec![
        bw().sockets(2, None)
            .min_pdps(400)
            .group(proj4())
            .build("bw_2s_pdps400_proj4", 25),
        bw().sockets(2, None)
            .min_dps(550)
            .group(proj4())
            .build("bw_2s_dps550_proj4", 25),
        bw().sockets(2, None)
            .min_dps(450)
            .group(no_proj4())
            .build("bw_2s_dps450_noproj", 20),
        bw().sockets(2, None)
            .min_ilvl(82)
            .unfractured()
            .build("bw_2s_i82_base", 20),
    ]
}

fn quiver_query_specs() -> Vec<SurfaceQuerySpec> {
    let qv = || SurfaceQueryBuilder::new("armour.quiver");
    let proj2 = || {
        serde_json::json!({
            "type": "count", "value": { "min": 1 },
            "filters": [
                { "id": STAT_PROJ_LVL_EXP, "value": { "min": 2 } },
                { "id": STAT_PROJ_LVL_FRAC, "value": { "min": 2 } }
            ]
        })
    };
    vec![
        qv().group(proj2()).build("qv_proj2", 25),
        qv().group(proj2())
            .stat_range(STAT_LIFE, Some(70), None)
            .build("qv_proj2_life", 25),
        qv().stat_range(STAT_PROJ_LVL_EXP, Some(1), Some(1))
            .build("qv_proj1", 20),
        qv().min_ilvl(82).unfractured().build("qv_i82_base", 20),
    ]
}

fn jewel_query_specs(canon_key: &str) -> Vec<SurfaceQuerySpec> {
    let jw = || SurfaceQueryBuilder::new("jewel");
    let minion_jw = || {
        serde_json::json!({
            "type": "count", "value": { "min": 1 },
            "filters": [
                { "id": STAT_MINION_SPEED_EXP, "value": { "min": 3 } },
                { "id": STAT_MINION_CRIT_DMG_EXP, "value": { "min": 16 } },
                { "id": STAT_MINION_CRIT_CHANCE_EXP, "value": { "min": 12 } }
            ]
        })
    };
    match canon_key {
        "Ruby Jewel" => vec![
            jw().base_type("Ruby Jewel").min_ilvl(75).build("jw_ruby_all", 25),
            jw().base_type("Ruby Jewel").min_ilvl(80).unfractured().build("jw_ruby_i80", 20),
        ],
        "Emerald Jewel" => vec![
            jw().base_type("Emerald Jewel").min_ilvl(75).build("jw_emerald_all", 25),
            jw().base_type("Emerald Jewel").min_ilvl(80).unfractured().build("jw_emerald_i80", 20),
        ],
        _ => vec![
            jw().base_type("Sapphire Jewel")
                .stat_range(STAT_CAST_SPEED_EXP, Some(3), None)
                .build("jw_sapphire_cast", 25),
            jw().base_type("Sapphire Jewel")
                .group(minion_jw())
                .build("jw_sapphire_minion", 25),
            jw().base_type("Sapphire Jewel")
                .min_ilvl(75)
                .build("jw_sapphire_all", 25),
            jw().base_type("Ruby Jewel")
                .min_ilvl(75)
                .build("jw_ruby_all", 20),
            jw().base_type("Emerald Jewel")
                .min_ilvl(75)
                .build("jw_emerald_all", 20),
        ],
    }
}

/// Pure GGG multi-window rate-limit parser honoring ALL rules in `x-rate-limit-rules` (`ip`,
/// `account`, etc.) and ALL `(used, max_hits, window_s)` tuples WITHOUT any artificial 12s cap.
/// Reserves 40% headroom (`used >= max_hits * 0.6`) to prevent 60s/300s sliding-window 429 bans.
pub fn parse_rate_limit_header_pairs<'a>(
    rules_hdr: Option<&str>,
    retry_after_hdr: Option<&str>,
    lookup: impl Fn(&str) -> Option<&'a str>,
) -> (Option<u64>, u64) {
    let retry_after = retry_after_hdr.and_then(|s| s.trim().parse::<u64>().ok());
    let mut pace_ms = 2200u64;

    let mut rules: Vec<String> = rules_hdr
        .map(|r| {
            r.split(',')
                .map(|s| s.trim().to_ascii_lowercase())
                .filter(|s| !s.is_empty())
                .collect()
        })
        .unwrap_or_default();
    if rules.is_empty() {
        rules.push("ip".to_string());
    }

    for rule in rules {
        let state_key = format!("x-rate-limit-{rule}-state");
        let limit_key = format!("x-rate-limit-{rule}");
        let (Some(st), Some(lim)) = (lookup(&state_key), lookup(&limit_key)) else {
            continue;
        };
        for (s_part, l_part) in st.split(',').zip(lim.split(',')) {
            let s_nums: Vec<u64> = s_part.split(':').filter_map(|x| x.trim().parse().ok()).collect();
            let l_nums: Vec<u64> = l_part.split(':').filter_map(|x| x.trim().parse().ok()).collect();
            if s_nums.len() >= 2 && l_nums.len() >= 2 && l_nums[0] > 0 {
                let used = s_nums[0];
                let max_hits = l_nums[0];
                let window_s = l_nums[1].max(1);
                let active_penalty_s = s_nums.get(2).copied().unwrap_or(0);
                if active_penalty_s > 0 {
                    pace_ms = pace_ms.max(active_penalty_s.saturating_mul(1000));
                }
                if used + 1 >= max_hits {
                    // Full window cooldown — NO 12s cap!
                    pace_ms = pace_ms.max(window_s.saturating_mul(1000));
                } else if used.saturating_mul(10) >= max_hits.saturating_mul(6) {
                    // Reserve 40% headroom across short (5-15s) and long (60s/300s) sliding windows.
                    let remaining = max_hits.saturating_sub(used).max(1);
                    let spread_ms = window_s.saturating_mul(1000) / remaining;
                    let avg_slot_ms = window_s.saturating_mul(1000) / max_hits;
                    let target_ms = if used.saturating_mul(10) >= max_hits.saturating_mul(8) {
                        spread_ms.max(avg_slot_ms).min(window_s.saturating_mul(1000))
                    } else {
                        avg_slot_ms.saturating_mul(2).max(3000).min(window_s.saturating_mul(1000))
                    };
                    pace_ms = pace_ms.max(target_ms);
                }
            }
        }
    }
    (retry_after, pace_ms)
}

fn parse_rate_limit_headers(headers: &ureq::http::HeaderMap) -> (Option<u64>, u64) {
    let rules_hdr = headers
        .get("x-rate-limit-rules")
        .and_then(|v| v.to_str().ok());
    let retry_hdr = headers.get("retry-after").and_then(|v| v.to_str().ok());
    parse_rate_limit_header_pairs(rules_hdr, retry_hdr, |k| {
        headers.get(k).and_then(|v| v.to_str().ok())
    })
}

fn wait_for_rate_limit(rl_path: &Path, min_pace_ms: u64) -> Result<()> {
    let rl = load_trade2_rate_limit(rl_path);
    let now_ms = now_epoch_millis();
    if rl.retry_after_epoch_ms > now_ms {
        let rem_ms = rl.retry_after_epoch_ms - now_ms;
        if rem_ms > 30_000 {
            bail!("HTTP 429 cooldown ({}s remaining)", rem_ms.div_ceil(1000));
        }
        std::thread::sleep(Duration::from_millis(rem_ms));
    } else if rl.next_allowed_epoch_ms > now_ms {
        let wait_ms = rl.next_allowed_epoch_ms - now_ms;
        if wait_ms > 30_000 {
            bail!("Trade2 rate-limit window cooldown ({}s remaining)", wait_ms.div_ceil(1000));
        }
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
    let quality = item
        .get("properties")
        .and_then(|v| v.as_array())
        .and_then(|arr| {
            arr.iter().find_map(|pr| {
                let nm = strip_poe2_markup(pr.get("name").and_then(|s| s.as_str()).unwrap_or(""))
                    .to_ascii_lowercase();
                if nm.contains("quality") {
                    let val_s = pr
                        .get("values")
                        .and_then(|v| v.as_array())
                        .and_then(|a| a.first())
                        .and_then(|v| v.as_array())
                        .and_then(|a| a.first())
                        .and_then(|s| s.as_str())
                        .unwrap_or("");
                    Some(extract_midpoint_int(val_s).min(100) as u8)
                } else {
                    None
                }
            })
        })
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
    let listed_dps = item
        .get("extended")
        .and_then(|e| e.get("dps"))
        .and_then(|v| v.as_f64())
        .unwrap_or(0.0);
    let listed_pdps = item
        .get("extended")
        .and_then(|e| e.get("pdps"))
        .and_then(|v| v.as_f64())
        .unwrap_or(0.0);
    let subcat_low = item
        .get("extended")
        .and_then(|e| e.get("subcategories"))
        .and_then(|v| v.as_array())
        .and_then(|a| a.first())
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    // Keep pure ES items for pure-ES surfaces (skip hybrid AR/ES or EV/ES bases),
    // while preserving hybrid Gloves queries (`g1_hyb_*` / `g2_hyb_*`) that require AR+ES or EV+ES.
    let is_hybrid_gloves_query =
        source_query.starts_with("g1_hyb_") || source_query.starts_with("g2_hyb_");
    let is_pure_es_query = !is_hybrid_gloves_query
        && (source_query.starts_with("s2_")
            || source_query.starts_with("g1_")
            || source_query.starts_with("g2_")
            || source_query.starts_with("h_")
            || source_query.starts_with("f_")
            || source_query.starts_with("b_"));
    if is_pure_es_query && (listed_ev > 0.0 || listed_ar > 0.0) {
        return None;
    }

    let bt_low = base_type.to_ascii_lowercase();
    let is_focus =
        source_query.starts_with("f_") || bt_low.contains("focus") || bt_low.contains("foci");
    let is_gloves = source_query.starts_with("g1_")
        || source_query.starts_with("g2_")
        || bt_low.contains("glove");
    let is_helmet = source_query.starts_with("h_")
        || bt_low.contains("tiara")
        || bt_low.contains("circlet")
        || bt_low.contains("crown")
        || bt_low.contains("diadem")
        || bt_low.contains("veil")
        || bt_low.contains("mask");
    let is_body = source_query.starts_with("b_")
        || bt_low.contains("robe")
        || bt_low.contains("raiment")
        || bt_low.contains("mantle")
        || bt_low.contains("vestment");
    let is_amulet = source_query.starts_with("a_") || bt_low.contains("amulet");
    let is_crossbow =
        source_query.starts_with("xb_") || subcat_low == "crossbow" || bt_low.contains("crossbow");
    let is_bow = !is_crossbow
        && (source_query.starts_with("bw_") || subcat_low == "bow" || bt_low.contains("bow"));
    let is_quarterstaff = source_query.starts_with("qs_")
        || subcat_low == "warstaff"
        || bt_low.contains("quarterstaff");
    let is_2h_sword = source_query.starts_with("tws_")
        || subcat_low == "twosword"
        || bt_low.contains("greatsword")
        || bt_low.contains("claymore")
        || bt_low.contains("flamberge")
        || bt_low.contains("zweihander")
        || bt_low.contains("broadblade")
        || bt_low.contains("longsword")
        || bt_low.contains("two-hand sword")
        || bt_low.contains("two hand sword");
    let is_sceptre =
        source_query.starts_with("sc_") || subcat_low == "sceptre" || bt_low.contains("sceptre");
    let is_ring =
        source_query.starts_with("rg_") || subcat_low == "ring" || bt_low.contains("ring");
    let is_belt =
        source_query.starts_with("bl_") || subcat_low == "belt" || bt_low.contains("belt");
    let is_wand =
        source_query.starts_with("wd_") || subcat_low == "wand" || bt_low.contains("wand");
    let is_quiver =
        source_query.starts_with("qv_") || subcat_low == "quiver" || bt_low.contains("quiver");
    let is_jewel =
        source_query.starts_with("jw_") || subcat_low == "jewel" || bt_low.contains("jewel");
    let is_atk_weapon = is_2h_sword || is_crossbow || is_bow || is_quarterstaff;

    // Collect explicit / desecrated / fractured / crafted mod lines (EXCLUDING runeMods so
    // socketed Resistance Runes do not inflate eff_res_score or distort projected ES!).
    // Note: GGG PoE2 1.0 Trade2 returns mod entries as either strings OR `{ "description": "..." }` objects.
    let mut flat_es = 0i32;
    let mut inc_es = 0i32;
    let mut pct_max_es = 0.0f64;
    let mut phys_pct = 0i32;
    let mut flat_phys = 0.0f64;
    let mut flat_ele = 0.0f64;
    let mut max_life = 0.0f64;
    let mut max_mana = 0.0f64;
    let mut charm_slots = 0u8;
    let mut minion_score = 0.0f64;
    let mut has_melee_splash = false;
    let mut flask_score = 0.0f64;
    let mut ms = 0u8;
    let mut has_horror = false;
    let mut has_cbf = false;
    let mut has_chill_imm = false;
    let mut has_cb_imm = false;
    let mut has_grenade = is_crossbow
        && (source_query.contains("desec") || source_query.contains("grenade"));
    let mut ele_res = 0.0f64;
    let mut chaos_res = 0.0f64;
    let mut int_attr = 0.0f64;
    let mut rarity = 0.0f64;
    let mut minion_skills = 0u8;
    let mut spell_skills = 0u8;
    let mut melee_skills = 0u8;
    let mut proj_skills = 0u8;
    let mut cast_speed = 0.0f64;
    let mut atk_speed = 0.0f64;
    let mut es_recharge = 0.0f64;
    let mut crit_score = 0.0f64;
    let mut more_spell_dmg = 0.0f64;
    let mut flat_atk_dmg = 0.0f64;
    let mut spirit = 0.0f64;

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
                if low.contains("to level of all minion skills") {
                    minion_skills = minion_skills.max((v.round() as u8).clamp(1, 5));
                    continue;
                }
                if low.contains("to level of all") && low.contains("spell skills") {
                    spell_skills = spell_skills.max((v.round() as u8).clamp(1, 5));
                    continue;
                }
                if low.contains("to level of all attack skills") {
                    if is_crossbow || is_bow {
                        proj_skills = proj_skills.max((v.round() as u8).clamp(1, 5));
                    } else {
                        melee_skills = melee_skills.max((v.round() as u8).clamp(1, 5));
                    }
                    continue;
                }
                if low.contains("to level of all melee skills") {
                    melee_skills = melee_skills.max((v.round() as u8).clamp(1, 5));
                    continue;
                }
                if low.contains("to level of all projectile skills") {
                    proj_skills = proj_skills.max((v.round() as u8).clamp(1, 5));
                    continue;
                }
                // Crossbow & Two-Hand Sword Abyssal / Desecrated chase modifiers
                if is_crossbow {
                    if low.contains("grenade skills have") && low.contains("cooldown use") {
                        flat_atk_dmg += v.max(1.0) * 60.0;
                        has_grenade = true;
                        continue;
                    }
                    if low.contains("grenades have") && low.contains("activate a second time") {
                        flat_atk_dmg += v.max(15.0) * 3.0;
                        has_grenade = true;
                        continue;
                    }
                    if low.contains("increased grenade damage") {
                        flat_atk_dmg += v * 0.55;
                        has_grenade = true;
                        continue;
                    }
                    if low.contains("increased reload speed")
                        || (low.contains("reload") && low.contains("immediate"))
                    {
                        flat_atk_dmg += v;
                        continue;
                    }
                }
                if is_2h_sword
                    && (low.contains("from ready stance")
                        || low.contains("buried blades are in your presence")
                        || low.contains("empowered attacks deal"))
                    && low.contains("increased damage")
                {
                    flat_atk_dmg += v.max(45.0);
                    continue;
                }
                if is_atk_weapon {
                    if low.contains("increased physical damage") {
                        phys_pct += v.round() as i32;
                        continue;
                    }
                    if low.contains("adds ")
                        && low.contains("physical damage")
                        && !low.contains("to attacks")
                    {
                        flat_phys += parse_added_range_mid(&low);
                        continue;
                    }
                    if low.contains("adds ")
                        && (low.contains("fire damage")
                            || low.contains("cold damage")
                            || low.contains("lightning damage"))
                        && !low.contains("to attacks")
                    {
                        flat_ele += parse_added_range_mid(&low);
                        continue;
                    }
                }
                if low.contains("to maximum life")
                    && !low.contains("regen")
                    && !low.contains("leech")
                    && !low.contains("minion")
                {
                    max_life += v;
                } else if is_amulet && low.contains("increased maximum life") && !low.contains("minion")
                {
                    max_life += v * 8.0;
                }
                if low.contains("to maximum mana") && !low.contains("regen") && !low.contains("leech")
                {
                    max_mana += v;
                } else if (is_amulet || is_ring) && low.contains("increased maximum mana") {
                    max_mana += v * 8.0;
                }
                if low.contains("charm slot") {
                    charm_slots = charm_slots.max((v.round() as u8).min(6));
                }
                if is_belt || is_ring || is_amulet {
                    let ms_val = compute_mod_minion_score(&low, v as f32) as f64;
                    if ms_val > 0.0 {
                        minion_score += ms_val;
                        if low.contains("melee splash") {
                            has_melee_splash = true;
                        }
                    }
                    if is_belt {
                        flask_score += compute_belt_flask_score(&low, v as f32) as f64;
                    }
                }
                if is_sceptre || is_jewel {
                    if low.contains("minions deal") && low.contains("increased damage") {
                        more_spell_dmg += v;
                        continue;
                    }
                    if low.contains("minions have") && low.contains("attack and cast speed") {
                        cast_speed += v * 2.0;
                        continue;
                    }
                    if low.contains("allies in your presence")
                        && (low.contains("critical") || low.contains("increased damage"))
                    {
                        crit_score += v;
                        continue;
                    }
                }
                if is_wand && low.contains("increased spell damage") {
                    more_spell_dmg += v * 0.7;
                    continue;
                }
                if is_quiver
                    && (low.contains("increased damage with bow")
                        || low.contains("increased projectile speed"))
                {
                    flat_atk_dmg += v;
                    continue;
                }
                if (is_2h_sword || is_crossbow || is_bow || is_quarterstaff)
                    && low.contains("gain ")
                    && low.contains("damage as extra")
                    && !low.contains("runic ward")
                {
                    more_spell_dmg += v;
                    continue;
                }
                if low.contains("increased movement speed") && !low.contains("minion") {
                    ms = ms.max((v.round() as u8).min(60));
                    continue;
                }
                if low.contains("increased energy shield recharge rate")
                    || low.contains("faster start of energy shield recharge")
                {
                    es_recharge += v;
                    continue;
                }
                if low.contains("to spirit") && !low.contains("reservation") && !low.contains("minion") {
                    spirit += v;
                    continue;
                }
                if low.contains("to maximum energy shield")
                    && !low.contains("increased")
                    && !low.contains("minion")
                {
                    flat_es += v.round() as i32;
                    continue;
                }
                if low.contains("increased maximum energy shield")
                    && !low.contains("recharge")
                    && !low.contains("minion")
                {
                    pct_max_es += v;
                    continue;
                }
                if (low.contains("increased energy shield")
                    || (low.contains("increased ") && low.contains("and energy shield")))
                    && !low.contains("recharge")
                    && !low.contains("minion")
                    && !low.contains("maximum")
                    && !low.contains("from equipped")
                {
                    inc_es += v.round() as i32;
                    continue;
                }
                if low.contains("increased cast speed") && !low.contains("minion") {
                    cast_speed += v;
                    continue;
                }
                if low.contains("increased attack speed")
                    && !low.contains("minion")
                    && !low.contains("companion")
                {
                    atk_speed += v;
                    continue;
                }
                if low.contains("more spell damage") {
                    more_spell_dmg += v;
                    continue;
                }
                if !low.contains("minion")
                    && (low.contains("critical hit chance")
                        || low.contains("critical strike chance")
                        || low.contains("critical damage bonus")
                        || low.contains("critical spell damage bonus")
                        || low.contains("critical strike multiplier"))
                {
                    crit_score += v;
                    continue;
                }
                if low.contains("adds ")
                    && low.contains("damage to attacks")
                    && (low.contains("physical")
                        || low.contains("fire")
                        || low.contains("cold")
                        || low.contains("lightning"))
                {
                    flat_atk_dmg += v;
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

    // Amulet / Belt / Ring / Quiver implicits (e.g. Solar Amulet Spirit, Heavy Belt Charm Slots, Gold/Amethyst Ring)
    if (is_amulet || is_belt || is_ring || is_quiver || is_sceptre)
        && let Some(arr) = item.get("implicitMods").and_then(|v| v.as_array())
    {
        for mv in arr {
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
                if low.contains("charm slot") {
                    charm_slots = charm_slots.max((v.round() as u8).min(6));
                } else if low.contains("to spirit")
                    && !low.contains("reservation")
                    && !low.contains("minion")
                {
                    spirit += v;
                } else if low.contains("to maximum life") && !low.contains("regen") {
                    max_life += v;
                } else if low.contains("to maximum mana") && !low.contains("regen") {
                    max_mana += v;
                } else if is_belt && compute_belt_flask_score(&low, v as f32) > 0.0 {
                    flask_score += (compute_belt_flask_score(&low, v as f32) as f64) * 0.6;
                } else if low.contains("increased maximum energy shield")
                    && !low.contains("recharge")
                    && !low.contains("minion")
                {
                    pct_max_es += v;
                } else if low.contains("to maximum energy shield")
                    && !low.contains("increased")
                    && !low.contains("minion")
                {
                    flat_es += v.round() as i32;
                } else if low.contains("to all elemental resistances") {
                    ele_res += 3.0 * v;
                } else if low.contains("to fire resistance")
                    || low.contains("to cold resistance")
                    || low.contains("to lightning resistance")
                {
                    ele_res += v;
                } else if low.contains("to chaos resistance") {
                    chaos_res += v;
                } else if low.contains("to all attributes") {
                    int_attr += 2.5 * v;
                } else if low.contains("to intelligence")
                    || low.contains("to strength")
                    || low.contains("to dexterity")
                {
                    int_attr += v;
                } else if low.contains("increased rarity of items found") {
                    rarity += v;
                } else if low.contains("critical hit chance") {
                    crit_score += v;
                }
            }
        }
    }

    // Sceptre base Spirit from item properties header (e.g. `Spirit: 185 (augmented)`)
    if is_sceptre
        && let Some(arr) = item.get("properties").and_then(|v| v.as_array())
    {
        for pr in arr {
            let nm = strip_poe2_markup(pr.get("name").and_then(|s| s.as_str()).unwrap_or(""))
                .to_ascii_lowercase();
            if nm == "spirit"
                && let Some(val_s) = pr
                    .get("values")
                    .and_then(|v| v.as_array())
                    .and_then(|a| a.first())
                    .and_then(|v| v.as_array())
                    .and_then(|a| a.first())
                    .and_then(|s| s.as_str())
            {
                spirit = spirit.max(extract_midpoint_int(val_s) as f64);
            }
        }
    }

    // Exact Q20 + sockets * Greater Iron Rune ES/DPS projection:
    // - 2S Boots/Gloves: +28% per socket w/ Horror (+56% total) vs +18% per socket w/o Horror (+36% total)
    // - Focus / Gloves / Helmet: uncorrupted 0S items project 1 Artificer socket (+18% Greater Iron)
    // - Attack Weapons (2H Sword / Crossbow / Bow / Quarterstaff): Q20 + sockets × 18% Iron Runes via lookup_base
    let eff_sockets = if is_focus || is_gloves || is_helmet {
        sockets.max(1)
    } else {
        sockets
    };
    let mut obs_rune_es = 0i32;
    let mut obs_rune_phys = 0i32;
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
                if rl.contains("increased") && rl.contains("physical damage") {
                    obs_rune_phys += extract_midpoint_int(&rl) as i32;
                }
            }
        }
    }
    let per_rune = iron_rune_pct_per_socket(false, has_horror && !is_focus, false);
    let rune_inc = ((eff_sockets as i32) * per_rune).max(obs_rune_es);
    let q_mult = 1.0 + (quality.max(20) as f64) * 0.01;
    let (listed_stat_out, proj_es) = if is_atk_weapon {
        let want_pdps = is_2h_sword || is_quarterstaff;
        let listed_v = if want_pdps {
            if listed_pdps > 0.0 { listed_pdps } else { listed_dps }
        } else if listed_dps > 0.0 {
            listed_dps
        } else {
            listed_pdps
        };
        let proj_v = if let Some(spec) =
            lookup_base(&base_type).filter(|s| s.aps > 0.0 && (s.phys_min + s.phys_max) > 0.0)
        {
            let wep_rune_inc = ((sockets as i32) * GREATER_IRON_RUNE_PCT).max(obs_rune_phys);
            let base_phys_avg = 0.5 * (spec.phys_min + spec.phys_max);
            let proj_phys_avg = (base_phys_avg + flat_phys)
                * (1.0 + ((phys_pct + wep_rune_inc) as f64) * 0.01)
                * q_mult;
            let eff_aps = spec.aps * (1.0 + atk_speed * 0.01);
            let calc_pdps = proj_phys_avg * eff_aps;
            let calc_edps = if listed_dps > listed_pdps && listed_pdps > 0.0 {
                (listed_dps - listed_pdps).max(flat_ele * eff_aps)
            } else {
                flat_ele * eff_aps
            };
            let calc_tot = calc_pdps + calc_edps;
            // GGG Trade2 `extended.pdps` already normalizes to Q20 and includes all real hybrid phys
            // mods plus any socketed `obs_rune_phys`. Scale `listed_pdps` up to `wep_rune_inc`
            // (`sockets * 18%` Iron Runes) so unparsed hybrid phys mods never undercut real DPS,
            // while still matching `projected_defences` cleanly!
            let listed_pdps_norm = if listed_pdps > 0.0 {
                if wep_rune_inc > obs_rune_phys {
                    let denom = 1.0 + ((phys_pct + obs_rune_phys) as f64) * 0.01;
                    let numer = 1.0 + ((phys_pct + wep_rune_inc) as f64) * 0.01;
                    listed_pdps * (numer / denom).clamp(1.0, 1.50)
                } else {
                    listed_pdps
                }
            } else {
                0.0
            };
            let eff_pdps = calc_pdps.max(listed_pdps_norm);
            let eff_tot = eff_pdps + calc_edps;
            let computed = if want_pdps { eff_pdps } else { eff_tot };
            if computed > 0.0 {
                computed
            } else if listed_v > 0.0 {
                listed_v
            } else {
                calc_tot
            }
        } else {
            listed_v
        };
        (listed_v.round(), proj_v.round())
    } else if is_amulet {
        (listed_es.round(), spirit.round())
    } else if is_sceptre {
        // Normalize uncorrupted Sceptre Spirit to Q20 (`Arcanist's Etcher`) so Q0 and Q20 listings
        // share the exact same scale as `extract_state_stats` (`100 * 1.20 * (1 + pct/100)`).
        let listed_sp = spirit.round();
        let proj_sp = if !corrupted && quality < 20 && spirit > 0.0 {
            let cur_q = 1.0 + (quality as f64) * 0.01;
            (spirit * (1.20 / cur_q)).round()
        } else {
            listed_sp
        };
        (listed_sp, proj_sp)
    } else if is_ring {
        let primary = max_life * 0.5 + (flat_es as f64) * 1.4 + minion_score * 0.9 + rarity * 1.6;
        (listed_es.round(), primary.round())
    } else if is_belt {
        let primary =
            max_life + (flat_es as f64) * 1.4 + (charm_slots as f64) * 40.0 + minion_score * 0.9;
        (listed_es.round(), primary.round())
    } else if is_wand {
        let primary = more_spell_dmg + cast_speed * 2.0 + crit_score * 0.6;
        (listed_es.round(), primary.round())
    } else if is_quiver {
        let primary = flat_atk_dmg + max_life * 0.5 + atk_speed * 3.0 + crit_score * 0.8;
        (listed_es.round(), primary.round())
    } else if is_jewel {
        let primary = pct_max_es * 3.0
            + more_spell_dmg * 2.0
            + cast_speed * 6.0
            + atk_speed * 6.0
            + crit_score * 2.0
            + (ms as f64) * 15.0;
        (listed_es.round(), primary.round())
    } else if let Some(spec) = lookup_base(&base_type).filter(|s| s.es > 0.0) {
        let base_es = spec.es.round() as i32;
        (
            listed_es.round(),
            (((base_es + flat_es) as f64) * (1.0 + ((inc_es + rune_inc) as f64) * 0.01) * q_mult)
                .round(),
        )
    } else if listed_es > 0.0 {
        let denom = 1.0 + ((inc_es + obs_rune_es) as f64) * 0.01;
        let numer = 1.0 + ((inc_es + rune_inc) as f64) * 0.01;
        let p = if denom > 0.1 {
            (listed_es * numer / denom).round()
        } else {
            listed_es.round()
        };
        (listed_es.round(), p)
    } else {
        (listed_es.round(), 0.0)
    };

    if is_belt {
        if has_melee_splash || minion_score >= 25.0 || source_query.starts_with("bl_minion_") {
            minion_skills = 1;
        }
        more_spell_dmg = more_spell_dmg.max(minion_score);
    } else if is_ring {
        if minion_score >= 30.0 || source_query.starts_with("rg_minion_") {
            minion_skills = 1;
        }
        more_spell_dmg = more_spell_dmg.max(minion_score);
    }

    let eff_res_score = if is_2h_sword || is_quarterstaff {
        compute_two_hand_sword_suffix_score(
            atk_speed,
            crit_score,
            int_attr,
            flat_atk_dmg,
            more_spell_dmg,
        )
    } else if is_crossbow || is_bow {
        compute_crossbow_suffix_score(
            atk_speed,
            crit_score,
            int_attr,
            flat_atk_dmg,
            more_spell_dmg,
        )
    } else if is_amulet {
        compute_amulet_suffix_score(
            pct_max_es,
            ele_res,
            chaos_res,
            int_attr,
            rarity,
            cast_speed,
            crit_score,
            flat_es as f64,
        ) + 0.35 * max_life
            + 0.15 * max_mana
            + 0.80 * minion_score
    } else if is_sceptre {
        more_spell_dmg
            + cast_speed * 2.0
            + atk_speed * 2.0
            + crit_score * 1.1
            + int_attr * 0.8
            + ele_res * 0.5
    } else if is_ring {
        compute_ring_suffix_score(
            ele_res,
            chaos_res,
            int_attr,
            rarity,
            flat_atk_dmg,
            max_life,
            max_mana,
            cast_speed,
            atk_speed,
            crit_score,
            minion_score,
        )
    } else if is_belt {
        compute_belt_suffix_score(
            ele_res,
            chaos_res,
            int_attr,
            max_life,
            max_mana,
            flask_score,
            minion_score,
        )
    } else if is_wand {
        cast_speed * 2.2 + crit_score * 0.8 + more_spell_dmg * 0.7 + int_attr * 0.7
    } else if is_quiver {
        atk_speed * 2.5 + crit_score * 1.0 + flat_atk_dmg * 0.8 + max_life * 0.4 + int_attr * 0.5
    } else if is_jewel {
        pct_max_es * 2.0 + more_spell_dmg + cast_speed * 4.0 + atk_speed * 4.0 + crit_score * 1.5
    } else if is_focus {
        compute_focus_suffix_score(
            minion_skills,
            ele_res,
            chaos_res,
            int_attr,
            es_recharge,
            cast_speed,
            crit_score,
            more_spell_dmg,
        )
    } else if is_helmet {
        compute_helmet_suffix_score(ele_res, chaos_res, int_attr, rarity, es_recharge)
    } else if is_body {
        compute_body_suffix_score(ele_res, chaos_res, int_attr, es_recharge, has_cb_imm)
    } else if is_gloves {
        compute_gloves_suffix_score(
            ele_res,
            chaos_res,
            int_attr,
            rarity,
            atk_speed,
            cast_speed,
            crit_score,
            melee_skills,
            flat_atk_dmg,
        )
    } else {
        compute_boots_suffix_score(ele_res, chaos_res, int_attr, rarity, has_cbf, has_cb_imm)
    };

    let indexed_utc = listing
        .get("indexed")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let key_stats = extract_listing_key_stats(item, ilvl);
    if is_crossbow && key_stats.to_ascii_lowercase().contains("grenade") {
        has_grenade = true;
    }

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
        has_grenade,
        listed_es: listed_stat_out,
        proj_es,
        ele_res,
        chaos_res,
        int_attr,
        rarity,
        minion_skills,
        spell_skills,
        melee_skills,
        proj_skills,
        cast_speed,
        atk_speed,
        es_recharge,
        crit_score,
        more_spell_dmg,
        flat_atk_dmg,
        spirit,
        quality,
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

#[inline]
fn compute_boots_suffix_score(
    ele_res: f64,
    chaos_res: f64,
    int_attr: f64,
    rarity: f64,
    has_cbf: bool,
    has_cb_imm: bool,
) -> f64 {
    // PoE2 1.0 tier-for-tier exchange rate: T1 Ele Res (41-45%, mid 43) vs T1 Chaos Res (24-27%, mid 25.5) -> 1.70x
    ele_res
        + 1.70 * chaos_res
        + 0.8 * int_attr
        + 1.5 * rarity
        + if has_cbf { 42.0 } else { 0.0 }
        + if has_cb_imm { 32.0 } else { 0.0 }
}

#[allow(clippy::too_many_arguments)]
#[inline]
fn compute_gloves_suffix_score(
    ele_res: f64,
    chaos_res: f64,
    int_attr: f64,
    rarity: f64,
    atk_speed: f64,
    cast_speed: f64,
    crit_score: f64,
    melee_skills: u8,
    flat_atk_dmg: f64,
) -> f64 {
    ele_res
        + 1.70 * chaos_res
        + 0.8 * int_attr
        + 1.5 * rarity
        + 2.2 * atk_speed
        + 1.6 * cast_speed
        + 0.6 * crit_score
        + 18.0 * (melee_skills as f64)
        + 0.35 * flat_atk_dmg
}

#[allow(clippy::too_many_arguments)]
#[inline]
fn compute_focus_suffix_score(
    minion_skills: u8,
    ele_res: f64,
    chaos_res: f64,
    int_attr: f64,
    es_recharge: f64,
    cast_speed: f64,
    crit_score: f64,
    more_spell_dmg: f64,
) -> f64 {
    if minion_skills > 0 {
        // Minion Focus buyers prize Resistances, Chaos Res, Int, and ES Recharge Rate;
        // Player Cast Speed, Spell Crit, & Spell Damage do not scale Minions and add zero premium.
        ele_res + 1.70 * chaos_res + 0.9 * int_attr + 1.25 * es_recharge
    } else {
        ele_res
            + 1.70 * chaos_res
            + 0.8 * int_attr
            + 1.10 * es_recharge
            + 1.60 * cast_speed
            + 0.45 * crit_score
            + 1.00 * more_spell_dmg
    }
}

#[inline]
fn compute_helmet_suffix_score(
    ele_res: f64,
    chaos_res: f64,
    int_attr: f64,
    rarity: f64,
    es_recharge: f64,
) -> f64 {
    ele_res + 1.80 * chaos_res + 0.95 * int_attr + 1.60 * rarity + 1.20 * es_recharge
}

#[inline]
fn compute_body_suffix_score(
    ele_res: f64,
    chaos_res: f64,
    int_attr: f64,
    es_recharge: f64,
    has_cb_imm: bool,
) -> f64 {
    ele_res
        + 2.00 * chaos_res
        + 1.05 * int_attr
        + 1.35 * es_recharge
        + if has_cb_imm { 28.0 } else { 0.0 }
}

#[allow(clippy::too_many_arguments)]
#[inline]
fn compute_amulet_suffix_score(
    pct_max_es: f64,
    ele_res: f64,
    chaos_res: f64,
    int_attr: f64,
    rarity: f64,
    cast_speed: f64,
    crit_score: f64,
    flat_es: f64,
) -> f64 {
    1.45 * pct_max_es
        + ele_res
        + 1.75 * chaos_res
        + int_attr
        + 1.85 * rarity
        + 2.20 * cast_speed
        + 0.85 * crit_score
        + 0.75 * flat_es
}

#[allow(clippy::too_many_arguments)]
#[inline]
fn compute_ring_suffix_score(
    ele_res: f64,
    chaos_res: f64,
    int_attr: f64,
    rarity: f64,
    flat_atk_dmg: f64,
    max_life: f64,
    max_mana: f64,
    cast_speed: f64,
    atk_speed: f64,
    crit_score: f64,
    minion_score: f64,
) -> f64 {
    let eff_atk_spd = if minion_score >= 30.0 { 0.0 } else { atk_speed };
    let eff_flat_atk = if minion_score >= 30.0 { 0.0 } else { flat_atk_dmg };
    ele_res
        + 1.85 * chaos_res
        + 0.85 * int_attr
        + 1.85 * rarity
        + 0.90 * eff_flat_atk
        + 0.35 * max_life
        + 0.18 * max_mana
        + 2.00 * cast_speed
        + 1.80 * eff_atk_spd
        + 0.80 * crit_score
        + minion_score
}

#[allow(clippy::too_many_arguments)]
#[inline]
fn compute_belt_suffix_score(
    ele_res: f64,
    chaos_res: f64,
    int_attr: f64,
    max_life: f64,
    max_mana: f64,
    flask_score: f64,
    minion_score: f64,
) -> f64 {
    ele_res
        + 1.85 * chaos_res
        + 0.85 * int_attr
        + 0.45 * max_life
        + 0.15 * max_mana
        + 0.50 * flask_score
        + minion_score
}

#[inline]
fn compute_two_hand_sword_suffix_score(
    atk_speed: f64,
    crit_score: f64,
    int_attr: f64,
    ready_stance_score: f64,
    extra_dmg: f64,
) -> f64 {
    2.00 * atk_speed
        + 0.90 * crit_score
        + 0.45 * int_attr
        + 1.00 * ready_stance_score
        + 1.20 * extra_dmg
}

#[inline]
fn compute_crossbow_suffix_score(
    atk_speed: f64,
    crit_score: f64,
    int_attr: f64,
    grenade_score: f64,
    extra_dmg: f64,
) -> f64 {
    1.80 * atk_speed
        + 0.80 * crit_score
        + 0.40 * int_attr
        + 1.00 * grenade_score
        + 1.20 * extra_dmg
}

/// Warm (or load fresh from disk cache) the Live Trade2 Slot Surface for `"Two-Hand Sword"`.
pub fn warm_two_hand_sword_surface(
    league: &str,
    league_dir: &Path,
    chaos_per_div: f64,
    ex_per_div: f64,
    force: bool,
) -> Result<LiveSlotSurface> {
    warm_slot_surface(
        "Two-Hand Sword",
        league,
        league_dir,
        chaos_per_div,
        ex_per_div,
        force,
    )
}

/// Warm (or load fresh from disk cache) the Live Trade2 Slot Surface for `"Crossbow"`.
pub fn warm_crossbow_surface(
    league: &str,
    league_dir: &Path,
    chaos_per_div: f64,
    ex_per_div: f64,
    force: bool,
) -> Result<LiveSlotSurface> {
    warm_slot_surface("Crossbow", league, league_dir, chaos_per_div, ex_per_div, force)
}

/// Warm (or load fresh from disk cache) the Live Trade2 Slot Surface for `"Amulet"`.
pub fn warm_amulet_surface(
    league: &str,
    league_dir: &Path,
    chaos_per_div: f64,
    ex_per_div: f64,
    force: bool,
) -> Result<LiveSlotSurface> {
    warm_slot_surface("Amulet", league, league_dir, chaos_per_div, ex_per_div, force)
}

/// Warm (or load fresh from disk cache) the Live Trade2 Slot Surface for `"Body Armour (INT)"`.
pub fn warm_body_armour_int_surface(
    league: &str,
    league_dir: &Path,
    chaos_per_div: f64,
    ex_per_div: f64,
    force: bool,
) -> Result<LiveSlotSurface> {
    warm_slot_surface(
        "Body Armour (INT)",
        league,
        league_dir,
        chaos_per_div,
        ex_per_div,
        force,
    )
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

/// Warm (or load fresh from disk cache) the Live Trade2 Slot Surface for `"Gloves (INT)"`.
pub fn warm_gloves_int_surface(
    league: &str,
    league_dir: &Path,
    chaos_per_div: f64,
    ex_per_div: f64,
    force: bool,
) -> Result<LiveSlotSurface> {
    warm_slot_surface("Gloves (INT)", league, league_dir, chaos_per_div, ex_per_div, force)
}

/// Warm (or load fresh from disk cache) the Live Trade2 Slot Surface for `"Helmet (INT)"`.
pub fn warm_helmet_int_surface(
    league: &str,
    league_dir: &Path,
    chaos_per_div: f64,
    ex_per_div: f64,
    force: bool,
) -> Result<LiveSlotSurface> {
    warm_slot_surface(
        "Helmet (INT)",
        league,
        league_dir,
        chaos_per_div,
        ex_per_div,
        force,
    )
}

/// Warm (or load fresh from disk cache) the Live Trade2 Slot Surface for `"Focus"`.
pub fn warm_focus_surface(
    league: &str,
    league_dir: &Path,
    chaos_per_div: f64,
    ex_per_div: f64,
    force: bool,
) -> Result<LiveSlotSurface> {
    warm_slot_surface("Focus", league, league_dir, chaos_per_div, ex_per_div, force)
}

/// Extract midpoint of `"adds X to Y ..."` attack damage lines for weapon DPS normalization.
fn parse_added_range_mid(low: &str) -> f64 {
    let mut nums: Vec<f64> = Vec::new();
    let mut cur = String::new();
    for ch in low.chars() {
        if ch.is_ascii_digit() || ch == '.' {
            cur.push(ch);
        } else if !cur.is_empty() {
            if let Ok(v) = cur.parse::<f64>() {
                nums.push(v);
                if nums.len() >= 2 {
                    break;
                }
            }
            cur.clear();
        }
    }
    if nums.len() < 2 && !cur.is_empty() && let Ok(v) = cur.parse::<f64>() {
        nums.push(v);
    }
    match nums.as_slice() {
        [a, b, ..] => 0.5 * (a + b),
        [a] => *a,
        _ => 0.0,
    }
}

/// Merge newly fetched surface listings/queries with a pre-warm snapshot (`prev`) so that a
/// mid-warm HTTP 429 NEVER overwrites or wipes previously cached un-fetched strata!
/// All listings from `prev` whose `source_query` is NOT in `completed_tags` are preserved (deduped by `id`).
pub fn merge_surface_with_previous(
    listings: &[SurfaceListing],
    queries_meta: &[SurfaceQueryMeta],
    prev: Option<&LiveSlotSurface>,
    completed_tags: &HashSet<String>,
) -> (Vec<SurfaceListing>, Vec<SurfaceQueryMeta>) {
    let mut out_listings: Vec<SurfaceListing> = Vec::with_capacity(listings.len() + prev.map_or(0, |p| p.listings.len()));
    let mut seen_ids: HashSet<String> = HashSet::with_capacity(listings.len() * 2 + 16);
    for l in listings {
        if seen_ids.insert(l.id.clone()) {
            out_listings.push(l.clone());
        }
    }
    let mut out_queries: Vec<SurfaceQueryMeta> = queries_meta.to_vec();
    let mut seen_q: HashSet<String> = out_queries.iter().map(|q| q.tag.clone()).collect();

    if let Some(old_surf) = prev {
        for old in &old_surf.listings {
            if !completed_tags.contains(&old.source_query) && seen_ids.insert(old.id.clone()) {
                out_listings.push(old.clone());
            }
        }
        for oq in &old_surf.queries {
            if !completed_tags.contains(&oq.tag) && seen_q.insert(oq.tag.clone()) {
                out_queries.push(oq.clone());
            }
        }
    }
    (out_listings, out_queries)
}

/// Compute per-base clean crafting floor (`HashMap<lowercase_base_type, floor_div>`) from surface listings.
fn compute_clean_base_floors_by_base(
    slot_id: u8,
    slot_key: &str,
    listings: &[SurfaceListing],
) -> HashMap<String, f64> {
    let is_hyb_gloves = is_hybrid_gloves_slot(slot_id, slot_key);
    let mut by_base: HashMap<String, Vec<(f64, f64)>> = HashMap::new();
    for l in listings {
        if l.corrupted || l.fractured || l.crafted || !l.price_div.is_finite() || l.price_div <= 0.0 {
            continue;
        }
        let is_base_sample = l.source_query.contains("base")
            || match slot_id {
                SLOT_BOOTS => l.ilvl >= 82 && l.sockets >= 2 && l.ms < 25,
                SLOT_GLOVES => {
                    let es_cap = if is_hyb_gloves { 65.0 } else { 115.0 };
                    l.ilvl >= 80 && l.sockets >= 2 && !l.has_horror && l.proj_es < es_cap
                }
                SLOT_HELMET => l.ilvl >= 80 && l.sockets >= 2 && l.proj_es < 220.0,
                SLOT_BODY => l.ilvl >= 79 && l.sockets >= 3 && l.quality >= 25 && l.proj_es < 400.0,
                SLOT_TWO_HAND_SWORD => l.ilvl >= 82 && l.sockets >= 2 && l.melee_skills < 3,
                SLOT_CROSSBOW => l.ilvl >= 81 && l.sockets >= 2 && l.proj_skills < 5,
                SLOT_SCEPTRE => l.ilvl >= 78 && l.minion_skills < 3 && l.proj_es < 140.0,
                _ => false,
            };
        let is_base_sample = if slot_id == SLOT_SCEPTRE {
            is_base_sample && l.ilvl >= 78 && l.minion_skills < 3 && l.proj_es < 140.0
        } else {
            is_base_sample
        };
        if is_base_sample && !l.base_type.trim().is_empty() {
            by_base
                .entry(l.base_type.trim().to_ascii_lowercase())
                .or_default()
                .push((l.price_div, 1.0));
        }
    }
    let mut out = HashMap::new();
    for (bt, pts) in by_base {
        if !pts.is_empty() {
            let (q25, _) = robust_weighted_quantiles(&pts);
            if q25 > 0.0 {
                out.insert(bt, round_surface_div(q25));
            }
        }
    }
    out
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
    let Some((canon_key, slot_id)) = resolve_supported_surface_slot(slot_key) else {
        bail!(
            "Live Trade2 surface warming is not yet configured for slot '{slot_key}' (supported: {})",
            SUPPORTED_SURFACE_SLOTS.join(", ")
        );
    };
    let specs = match slot_id {
        SLOT_BOOTS => boots_int_query_specs(),
        SLOT_GLOVES => match canon_key {
            "Gloves (STR/INT)" => gloves_hybrid_query_specs("str_int"),
            "Gloves (DEX/INT)" => gloves_hybrid_query_specs("dex_int"),
            _ => gloves_int_query_specs(),
        },
        SLOT_HELMET => helmet_int_query_specs(),
        SLOT_FOCUS => focus_query_specs(),
        SLOT_BODY => body_armour_int_query_specs(),
        SLOT_AMULET => amulet_query_specs(),
        SLOT_TWO_HAND_SWORD => two_hand_sword_query_specs(),
        SLOT_CROSSBOW => crossbow_query_specs(),
        SLOT_SCEPTRE => sceptre_query_specs(),
        SLOT_RING => ring_query_specs(),
        SLOT_BELT => belt_query_specs(),
        SLOT_WAND => wand_query_specs(),
        SLOT_QUARTERSTAFF => quarterstaff_query_specs(),
        SLOT_BOW => bow_query_specs(),
        SLOT_QUIVER => quiver_query_specs(),
        SLOT_JEWEL => jewel_query_specs(canon_key),
        _ => unreachable!(),
    };

    let surf_path = live_surface_path(league_dir, canon_key);
    let rl_path = trade2_rate_limit_path(league_dir);
    let now_s = now_epoch_secs();

    if !force
        && let Some(fresh) = load_fresh_live_surface(&surf_path, now_s, LIVE_SURFACE_TTL_SECS)
    {
        return Ok(fresh);
    }

    // Snapshot existing disk surface BEFORE the query loop so a mid-warm 429 NEVER wipes
    // previously fetched strata during intermediate atomic saves!
    let prev_surface = load_live_surface(&surf_path);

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
    let mut completed_tags: HashSet<String> = HashSet::new();
    let mut hit_rate_limit = false;

    for (q_idx, spec) in specs.iter().enumerate() {
        if let Err(e) = wait_for_rate_limit(&rl_path, 4500) {
            if !listings.is_empty() {
                hit_rate_limit = true;
                break;
            }
            if let Some(stale) = prev_surface {
                return Ok(stale);
            }
            return Err(e);
        }
        if q_idx > 0 {
            std::thread::sleep(Duration::from_millis(4500));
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
                    if let Some(stale) = prev_surface {
                        return Ok(stale);
                    }
                    return Err(err).context("Trade2 surface search POST failed");
                }
            };
            let status = resp.status().as_u16();
            let (ra_opt, pace_ms) = parse_rate_limit_headers(resp.headers());
            if status == 429 {
                let ra_secs = ra_opt.unwrap_or(10).max(1);
                let rl_rules = resp
                    .headers()
                    .get("x-rate-limit-rules")
                    .and_then(|v| v.to_str().ok())
                    .unwrap_or("-");
                let rl_st = resp
                    .headers()
                    .get("x-rate-limit-ip-state")
                    .and_then(|v| v.to_str().ok())
                    .unwrap_or("-");
                eprintln!(
                    "[live_surface] 429 on search '{}' (Retry-After={}s, rules={}, ip-state={})",
                    spec.tag, ra_secs, rl_rules, rl_st
                );
                if ra_secs <= 15 && attempt == 0 {
                    record_pace(&rl_path, ra_secs * 1000, None);
                    std::thread::sleep(Duration::from_secs(ra_secs));
                    continue;
                }
                record_pace(&rl_path, pace_ms.max(ra_secs * 1000), Some(ra_secs));
                hit_rate_limit = true;
                break;
            }
            record_pace(&rl_path, pace_ms.max(4500), None);
            search_resp = Some(resp);
            break;
        }
        if hit_rate_limit {
            break;
        }
        let Some(mut search_resp) = search_resp else {
            continue;
        };
        let search_status = search_resp.status().as_u16();
        if search_status >= 400 {
            let body_snip = search_resp
                .body_mut()
                .read_to_string()
                .unwrap_or_default();
            let snip: String = body_snip.chars().take(180).collect();
            eprintln!(
                "[live_surface] HTTP {search_status} on search '{}': {snip}",
                spec.tag
            );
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
        let mut query_interrupted = false;
        if !search_id.is_empty() && !ids.is_empty() {
            for chunk in ids.chunks(10) {
                if wait_for_rate_limit(&rl_path, 2200).is_err() {
                    hit_rate_limit = true;
                    query_interrupted = true;
                    break;
                }
                std::thread::sleep(Duration::from_millis(2200));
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
                        let rl_rules = resp
                            .headers()
                            .get("x-rate-limit-rules")
                            .and_then(|v| v.to_str().ok())
                            .unwrap_or("-");
                        let rl_st = resp
                            .headers()
                            .get("x-rate-limit-ip-state")
                            .and_then(|v| v.to_str().ok())
                            .unwrap_or("-");
                        eprintln!(
                            "[live_surface] 429 on fetch '{}' (Retry-After={}s, rules={}, ip-state={})",
                            spec.tag, ra_secs, rl_rules, rl_st
                        );
                        if ra_secs <= 15 && attempt == 0 {
                            record_pace(&rl_path, ra_secs * 1000, None);
                            std::thread::sleep(Duration::from_secs(ra_secs));
                            continue;
                        }
                        record_pace(&rl_path, pace_ms.max(ra_secs * 1000), Some(ra_secs));
                        hit_rate_limit = true;
                        query_interrupted = true;
                        break;
                    }
                    record_pace(&rl_path, pace_ms.max(2200), None);
                    fetch_resp = Some(resp);
                    break;
                }
                if hit_rate_limit {
                    break;
                }
                let Some(mut fetch_resp) = fetch_resp else {
                    break;
                };
                let f_status = fetch_resp.status().as_u16();
                if f_status >= 400 {
                    let body_snip = fetch_resp
                        .body_mut()
                        .read_to_string()
                        .unwrap_or_default();
                    let snip: String = body_snip.chars().take(180).collect();
                    eprintln!(
                        "[live_surface] HTTP {f_status} on fetch '{}': {snip}",
                        spec.tag
                    );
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

        if !query_interrupted {
            completed_tags.insert(spec.tag.to_string());
        }
        queries_meta.push(SurfaceQueryMeta {
            tag: spec.tag.to_string(),
            total_matches,
            fetched_count: fetched_here,
            search_id,
        });

        // Partial-save merged with un-fetched strata from `prev_surface` so a mid-warm 429 or
        // crash NEVER destroys previously cached strata!
        if fetched_here > 0 && !listings.is_empty() {
            let (merged_listings, merged_queries) = merge_surface_with_previous(
                &listings,
                &queries_meta,
                prev_surface.as_ref(),
                &completed_tags,
            );
            let by_base = compute_clean_base_floors_by_base(slot_id, canon_key, &merged_listings);
            let partial = LiveSlotSurface {
                schema_version: LIVE_SURFACE_SCHEMA_VERSION,
                league: eff_league.to_string(),
                slot_key: canon_key.to_string(),
                slot_id,
                fetched_at_utc: Utc::now().format("%Y-%m-%dT%H:%M:%SZ").to_string(),
                fetched_at_epoch_s: now_epoch_secs(),
                chaos_per_div,
                ex_per_div,
                queries: merged_queries,
                listings: merged_listings,
                clean_base_floor_by_base: by_base,
            };
            let _ = save_live_surface_atomic(&surf_path, &partial);
        }

        if hit_rate_limit {
            break;
        }
    }

    // Merge un-fetched strata from the pre-warm snapshot on partial/429 completion
    let (final_listings, final_queries) = if hit_rate_limit || completed_tags.len() < specs.len() {
        merge_surface_with_previous(
            &listings,
            &queries_meta,
            prev_surface.as_ref(),
            &completed_tags,
        )
    } else {
        (listings, queries_meta)
    };

    if final_listings.is_empty() {
        if let Some(stale) = prev_surface {
            return Ok(stale);
        }
        bail!("Live Trade2 surface warming returned 0 listings for {canon_key}");
    }

    let by_base = compute_clean_base_floors_by_base(slot_id, canon_key, &final_listings);
    let surface = LiveSlotSurface {
        schema_version: LIVE_SURFACE_SCHEMA_VERSION,
        league: eff_league.to_string(),
        slot_key: canon_key.to_string(),
        slot_id,
        fetched_at_utc: Utc::now().format("%Y-%m-%dT%H:%M:%SZ").to_string(),
        fetched_at_epoch_s: now_epoch_secs(),
        chaos_per_div,
        ex_per_div,
        queries: final_queries,
        listings: final_listings,
        clean_base_floor_by_base: by_base,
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

#[derive(Copy, Clone, Eq, PartialEq, Hash, Debug, Default)]
pub(crate) struct StratumKey {
    sockets: u8,
    ms_tier: u8,
    has_horror: bool,
    minion_skills: u8,
    spell_skills: u8,
    melee_skills: u8,
    proj_skills: u8,
    spirit_tier: u8,
    has_grenade: bool,
    base_tier: u8,
}

#[inline]
fn body_base_tier_from_name(base_type: &str) -> u8 {
    if is_top_tier_base_name(base_type) {
        2
    } else {
        1
    }
}

#[inline]
fn body_base_tier_from_meta(meta: &ItemMeta) -> u8 {
    if is_top_tier_base(meta) {
        2
    } else {
        1
    }
}

#[inline]
fn jewel_base_tier_from_name(base_type: &str) -> u8 {
    let low = base_type.trim().to_ascii_lowercase();
    if low.contains("ruby") {
        1
    } else if low.contains("emerald") {
        2
    } else {
        0
    }
}

#[inline]
fn jewel_base_tier_from_meta(meta: &ItemMeta) -> u8 {
    match meta.canonical_slot_key() {
        Some("Ruby Jewel") => 1,
        Some("Emerald Jewel") => 2,
        _ => 0,
    }
}

#[inline]
fn ring_base_tier_from_name(base_type: &str) -> u8 {
    let low = base_type.trim().to_ascii_lowercase();
    if low.contains("breach ring") {
        2
    } else if low.contains("mnemonic ring") || low.contains("unset ring") {
        1
    } else {
        0
    }
}

#[inline]
fn ring_base_tier_from_meta(meta: &ItemMeta) -> u8 {
    if meta.is_breach_ring {
        2
    } else if meta.is_mnemonic_ring {
        1
    } else {
        0
    }
}

#[derive(Copy, Clone, Debug)]
struct ExtractedStateStats {
    proj_es: f64,
    ms_tier: u8,
    has_horror: bool,
    minion_skills: u8,
    spell_skills: u8,
    melee_skills: u8,
    proj_skills: u8,
    spirit_tier: u8,
    has_grenade: bool,
    eff_res: f64,
    rarity: f64,
    chaos_res: f64,
    minion_score: f64,
    has_melee_splash: bool,
    fractured: bool,
    crafted: bool,
    desecrated: bool,
    fm_veiled: bool,
}

#[inline]
fn bucket_sword_skill(melee_skills: u8) -> u8 {
    if melee_skills >= 4 {
        4
    } else if melee_skills >= 3 {
        3
    } else {
        0
    }
}

#[inline]
fn bucket_xbow_proj(proj_skills: u8) -> u8 {
    if proj_skills >= 5 {
        5
    } else if proj_skills >= 3 {
        3
    } else {
        0
    }
}

#[inline]
fn bucket_spirit(spirit: f64) -> u8 {
    if spirit >= 55.0 {
        2
    } else if spirit >= 45.0 {
        1
    } else {
        0
    }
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
/// sits at `q25` (fast sell) .. `fair_q` (`q39` on Boots/Gloves, `q46` on Focus), NOT the unsold median (`q50`).
fn robust_weighted_quantiles(pts: &[(f64, f64)]) -> (f64, f64) {
    robust_weighted_quantiles_cfg(pts, false, 0.39)
}

fn robust_weighted_quantiles_cfg(
    pts: &[(f64, f64)],
    filter_low_weight: bool,
    fair_q: f64,
) -> (f64, f64) {
    if pts.is_empty() {
        return (0.0, 0.0);
    }
    if pts.len() == 1 {
        let p = pts[0].0;
        return (p * 0.85, p);
    }

    let mut buf = [(0.0f64, 0.0f64); 64];
    let mut n = 0usize;
    if filter_low_weight {
        let mut max_w = 0.0f64;
        for &(p, w) in pts {
            if p.is_finite() && p > 0.0 && w.is_finite() && w > 0.0 && w > max_w {
                max_w = w;
            }
        }
        if max_w <= 0.0 {
            return (0.0, 0.0);
        }
        // Keep only meaningfully weighted neighbors (>= 5% of peak weight) so irrelevant low-weight
        // items cannot skew outlier trimming or quantiles (e.g. 0-Res 10d Focuses vs 114-Score 45d Focuses).
        let w_floor = max_w * 0.05;
        for &(p, w) in pts {
            if p.is_finite() && p > 0.0 && w.is_finite() && w >= w_floor {
                if n < buf.len() {
                    buf[n] = (p, w);
                    n += 1;
                } else {
                    break;
                }
            }
        }
    }
    if n < 3 {
        n = 0;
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
    }
    if n == 0 {
        return (0.0, 0.0);
    }
    let slice = &mut buf[..n];
    slice.sort_by(|a, b| a.0.total_cmp(&b.0));

    // 1. Protect against up to 2 lowball snipe / price-fixer outliers dragging a stratum down!
    let mut start = 0usize;
    if n >= 6 && slice[1].0 < slice[2].0 * 0.55 {
        start = 2;
    } else if (n >= 4 && slice[0].0 < slice[1].0 * 0.55)
        || (n == 3 && slice[0].0 < slice[1].0 * 0.35)
    {
        start = 1;
    }
    let mut end = n;
    // 2. Drop extreme mirror/troll high outliers (> 3.0x median)
    if end - start >= 4 {
        let med_ref = if filter_low_weight {
            let sub_tot_w: f64 = slice[start..end].iter().map(|&(_, w)| w).sum();
            let mut acc_w = 0.0f64;
            let mut w_med = slice[start + (end - start) / 2].0;
            for &(p, w) in &slice[start..end] {
                acc_w += w;
                if acc_w >= 0.5 * sub_tot_w {
                    w_med = p;
                    break;
                }
            }
            w_med
        } else {
            slice[start + (end - start) / 2].0
        };
        let cap = med_ref * 3.0;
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

    // Survivorship-bias-aware clearing quantiles: q25 (fast sell) & fair_q (fair list)
    let q_fast = if cleaned.len() >= 4 {
        w_quantile(0.25).max(cleaned[0].0 * 0.90)
    } else {
        w_quantile(0.25)
    };
    let q_fair = w_quantile(fair_q).max(q_fast);
    (q_fast, q_fair)
}

/// Fast, zero-hardcoded-price Trade2 Slot Surface valuator implementing [`LeafValuator`].
pub struct LiveSurfaceValuator {
    slot_id: u8,
    surface: LiveSlotSurface,
    strata: HashMap<StratumKey, Vec<CompactPoint>>,
    /// Empirical `P(no_horror) / P(horror)` ratio computed directly from live surface strata.
    horror_discount_ratio: f64,
    /// Empirical `P(1S) / P(2S)` ratio for Gloves (INT).
    one_socket_ratio: f64,
    /// Robust live floor (in Divines) for clean unfractured 2S bases (`i82+` Boots / `i80+` Gloves).
    clean_base_floor_div: f64,
    /// Robust live base floor grouped by lowercase `base_type` (e.g. `"vile robe"` -> `14.5`).
    clean_base_floor_by_base: HashMap<String, f64>,
    /// Empirical ES-vs-price log-slope per stratum (Divines growth per +1 ES).
    stratum_es_slope: HashMap<StratumKey, f64>,
    /// Empirical suffix-quality log-slope per stratum (used by Focus strata).
    stratum_res_slope: HashMap<StratumKey, f64>,
    /// Minimum observed `proj_es` anchor per stratum (for smooth decay below stratum min ES).
    stratum_min_es: HashMap<StratumKey, f64>,
}

#[inline]
fn round_surface_div(v: f64) -> f64 {
    let clamped = v.max(0.0);
    if clamped < 0.1 {
        (clamped * 1000.0).round() * 0.001
    } else {
        (clamped * 100.0).round() * 0.01
    }
}

fn listing_eff_score_for_slot(l: &SurfaceListing, slot_id: u8) -> f64 {
    match slot_id {
        SLOT_FOCUS => compute_focus_suffix_score(
            l.minion_skills,
            l.ele_res,
            l.chaos_res,
            l.int_attr,
            l.es_recharge,
            l.cast_speed,
            l.crit_score,
            l.more_spell_dmg,
        ),
        SLOT_GLOVES => compute_gloves_suffix_score(
            l.ele_res,
            l.chaos_res,
            l.int_attr,
            l.rarity,
            l.atk_speed,
            l.cast_speed,
            l.crit_score,
            l.melee_skills,
            l.flat_atk_dmg,
        ),
        SLOT_HELMET => compute_helmet_suffix_score(
            l.ele_res,
            l.chaos_res,
            l.int_attr,
            l.rarity,
            l.es_recharge,
        ),
        SLOT_BOOTS => compute_boots_suffix_score(
            l.ele_res,
            l.chaos_res,
            l.int_attr,
            l.rarity,
            l.has_cbf,
            l.has_cb_imm,
        ),
        SLOT_BODY => compute_body_suffix_score(
            l.ele_res,
            l.chaos_res,
            l.int_attr,
            l.es_recharge,
            l.has_cb_imm,
        ),
        SLOT_AMULET => l.eff_res_score.max(compute_amulet_suffix_score(
            0.0,
            l.ele_res,
            l.chaos_res,
            l.int_attr,
            l.rarity,
            l.cast_speed,
            l.crit_score,
            0.0,
        )),
        SLOT_TWO_HAND_SWORD => l.eff_res_score.max(compute_two_hand_sword_suffix_score(
            l.atk_speed,
            l.crit_score,
            l.int_attr,
            l.flat_atk_dmg,
            l.more_spell_dmg,
        )),
        SLOT_CROSSBOW => l.eff_res_score.max(compute_crossbow_suffix_score(
            l.atk_speed,
            l.crit_score,
            l.int_attr,
            l.flat_atk_dmg,
            l.more_spell_dmg,
        )),
        _ => l.eff_res_score,
    }
}

fn listing_to_comp_match(l: &SurfaceListing, slot_id: u8) -> SurfaceCompMatch {
    let proj_es = if slot_id == SLOT_AMULET {
        l.spirit.max(l.proj_es)
    } else {
        l.proj_es
    };
    SurfaceCompMatch {
        id: l.id.clone(),
        name: l.name.clone(),
        base_type: l.base_type.clone(),
        price_div: l.price_div,
        price_label: l.price_label.clone(),
        proj_es,
        listed_es: l.listed_es,
        ms: l.ms,
        has_horror: l.has_horror,
        sockets: l.sockets,
        minion_skills: l.minion_skills,
        spell_skills: l.spell_skills,
        eff_res_score: (listing_eff_score_for_slot(l, slot_id) * 10.0).round() * 0.1,
        key_stats: l.key_stats.clone(),
    }
}

impl LiveSurfaceValuator {
    #[inline]
    fn is_hybrid_gloves(&self) -> bool {
        is_hybrid_gloves_slot(self.slot_id, &self.surface.slot_key)
    }

    /// Build a fast valuator from a warmed [`LiveSlotSurface`].
    pub fn from_surface(surface: LiveSlotSurface) -> Self {
        let slot_id = surface.slot_id;
        let is_hyb_gloves = is_hybrid_gloves_slot(slot_id, &surface.slot_key);
        let mut strata: HashMap<StratumKey, Vec<CompactPoint>> = HashMap::new();
        let mut base_prices: Vec<(f64, f64)> = Vec::new();

        for (idx, l) in surface.listings.iter().enumerate() {
            if l.corrupted || !l.price_div.is_finite() || l.price_div <= 0.0 {
                continue;
            }
            match slot_id {
                SLOT_BOOTS => {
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
                            ..Default::default()
                        };
                        strata.entry(key).or_default().push(CompactPoint {
                            proj_es: l.proj_es,
                            eff_res: listing_eff_score_for_slot(l, SLOT_BOOTS),
                            price_div: l.price_div,
                            crafted: l.crafted,
                            fractured: l.fractured,
                            listing_idx: idx,
                        });
                    }
                }
                SLOT_GLOVES => {
                    let base_es_cap = if is_hyb_gloves { 65.0 } else { 115.0 };
                    let min_stratum_es = if is_hyb_gloves { 35.0 } else { 55.0 };
                    if !l.fractured
                        && !l.crafted
                        && !l.has_horror
                        && l.ilvl >= 80
                        && l.sockets >= 2
                        && (l.source_query == "g2_i80_base_floor"
                            || l.source_query == "g2_hyb_i80_base_floor"
                            || l.proj_es < base_es_cap)
                    {
                        base_prices.push((l.price_div, 1.0));
                    }
                    if l.proj_es >= min_stratum_es {
                        let key = StratumKey {
                            sockets: l.sockets.clamp(1, 2),
                            has_horror: l.has_horror,
                            ..Default::default()
                        };
                        strata.entry(key).or_default().push(CompactPoint {
                            proj_es: l.proj_es,
                            eff_res: listing_eff_score_for_slot(l, SLOT_GLOVES),
                            price_div: l.price_div,
                            crafted: l.crafted,
                            fractured: l.fractured,
                            listing_idx: idx,
                        });
                    }
                }
                SLOT_HELMET => {
                    if !l.fractured
                        && !l.crafted
                        && l.ilvl >= 80
                        && l.sockets >= 2
                        && (l.source_query == "h_2s_i80_base" || l.proj_es < 220.0)
                    {
                        base_prices.push((l.price_div, 1.0));
                    }
                    if l.proj_es >= 180.0 {
                        let key = StratumKey {
                            sockets: l.sockets.clamp(1, 2),
                            minion_skills: l.minion_skills.min(2),
                            ..Default::default()
                        };
                        strata.entry(key).or_default().push(CompactPoint {
                            proj_es: l.proj_es,
                            eff_res: listing_eff_score_for_slot(l, SLOT_HELMET),
                            price_div: l.price_div,
                            crafted: l.crafted,
                            fractured: l.fractured,
                            listing_idx: idx,
                        });
                    }
                }
                SLOT_FOCUS if l.proj_es >= 100.0 => {
                    let key = StratumKey {
                        minion_skills: l.minion_skills.min(2),
                        spell_skills: l.spell_skills.min(2),
                        ..Default::default()
                    };
                    strata.entry(key).or_default().push(CompactPoint {
                        proj_es: l.proj_es,
                        eff_res: listing_eff_score_for_slot(l, SLOT_FOCUS),
                        price_div: l.price_div,
                        crafted: l.crafted,
                        fractured: l.fractured,
                        listing_idx: idx,
                    });
                }
                SLOT_BODY => {
                    if !l.fractured
                        && !l.crafted
                        && l.ilvl >= 79
                        && l.sockets >= 3
                        && l.quality >= 25
                        && is_top_tier_base_name(&l.base_type)
                        && (l.source_query == "b_3s_q25_base" || l.proj_es < 300.0)
                    {
                        base_prices.push((l.price_div, 1.0));
                    }
                    if l.proj_es >= 500.0 {
                        let key = StratumKey {
                            sockets: l.sockets.clamp(2, 3),
                            spirit_tier: bucket_spirit(l.spirit),
                            base_tier: body_base_tier_from_name(&l.base_type),
                            ..Default::default()
                        };
                        strata.entry(key).or_default().push(CompactPoint {
                            proj_es: l.proj_es,
                            eff_res: listing_eff_score_for_slot(l, SLOT_BODY),
                            price_div: l.price_div,
                            crafted: l.crafted,
                            fractured: l.fractured,
                            listing_idx: idx,
                        });
                    }
                }
                SLOT_AMULET => {
                    let has_any_skill = l.minion_skills > 0
                        || l.spell_skills > 0
                        || l.melee_skills > 0
                        || l.proj_skills > 0;
                    let rarity_tier = if !has_any_skill
                        && (l.rarity >= 30.0
                            || l.source_query == "a_gold_rarity_spirit"
                            || l.source_query == "a_rarity_spirit_chaos")
                    {
                        1
                    } else {
                        0
                    };
                    let key = StratumKey {
                        minion_skills: l.minion_skills.min(3),
                        spell_skills: l.spell_skills.min(3),
                        melee_skills: l.melee_skills.min(3),
                        proj_skills: l.proj_skills.min(3),
                        base_tier: rarity_tier,
                        ..Default::default()
                    };
                    strata.entry(key).or_default().push(CompactPoint {
                        proj_es: l.spirit.max(l.proj_es),
                        eff_res: listing_eff_score_for_slot(l, SLOT_AMULET),
                        price_div: l.price_div,
                        crafted: l.crafted,
                        fractured: l.fractured,
                        listing_idx: idx,
                    });
                }
                SLOT_TWO_HAND_SWORD => {
                    if !l.fractured
                        && !l.crafted
                        && l.ilvl >= 82
                        && l.sockets >= 2
                        && l.source_query == "tws_2s_pdps700_base"
                        && l.proj_es < 350.0
                    {
                        base_prices.push((l.price_div, 1.0));
                    }
                    if l.proj_es >= 350.0 {
                        let key = StratumKey {
                            sockets: l.sockets.clamp(2, 3),
                            melee_skills: bucket_sword_skill(l.melee_skills),
                            ..Default::default()
                        };
                        strata.entry(key).or_default().push(CompactPoint {
                            proj_es: l.proj_es,
                            eff_res: listing_eff_score_for_slot(l, SLOT_TWO_HAND_SWORD),
                            price_div: l.price_div,
                            crafted: l.crafted,
                            fractured: l.fractured,
                            listing_idx: idx,
                        });
                    }
                }
                SLOT_CROSSBOW => {
                    // Only clean white/magic crafting bases (<300 DPS, never 450+ DPS bricked rares!)
                    // should populate `base_prices` for the Normal base floor!
                    if !l.fractured
                        && !l.crafted
                        && l.ilvl >= 81
                        && l.sockets >= 2
                        && l.source_query == "xb_2s_i81_base"
                        && l.proj_es < 300.0
                    {
                        base_prices.push((l.price_div, 1.0));
                    }
                    if l.proj_es >= 300.0 {
                        let key = StratumKey {
                            sockets: l.sockets.clamp(1, 2),
                            proj_skills: bucket_xbow_proj(l.proj_skills),
                            has_grenade: l.has_grenade_mod(),
                            ..Default::default()
                        };
                        strata.entry(key).or_default().push(CompactPoint {
                            proj_es: l.proj_es,
                            eff_res: listing_eff_score_for_slot(l, SLOT_CROSSBOW),
                            price_div: l.price_div,
                            crafted: l.crafted,
                            fractured: l.fractured,
                            listing_idx: idx,
                        });
                    }
                }
                SLOT_SCEPTRE => {
                    let bt = sceptre_base_tier_from_name(&l.base_type);
                    if !l.fractured
                        && !l.crafted
                        && l.ilvl >= 78
                        && l.minion_skills < 3
                        && l.proj_es < 140.0
                        && (l.source_query == "sc_i78_base"
                            || l.source_query == "sc_rattling_i78_base")
                    {
                        base_prices.push((l.price_div, 1.0));
                    }
                    let key = StratumKey {
                        minion_skills: l.minion_skills.min(4),
                        base_tier: bt,
                        ..Default::default()
                    };
                    strata.entry(key).or_default().push(CompactPoint {
                        proj_es: l.proj_es.max(l.spirit),
                        eff_res: listing_eff_score_for_slot(l, SLOT_SCEPTRE),
                        price_div: l.price_div,
                        crafted: l.crafted,
                        fractured: l.fractured,
                        listing_idx: idx,
                    });
                }
                SLOT_RING => {
                    if l.source_query == "rg_breach_base" {
                        if !l.fractured && !l.crafted && l.ilvl >= 82 {
                            base_prices.push((l.price_div, 1.0));
                        }
                        continue;
                    }
                    let key = StratumKey {
                        base_tier: ring_base_tier_from_name(&l.base_type),
                        minion_skills: u8::from(l.has_minion_ring_mod()),
                        ..Default::default()
                    };
                    strata.entry(key).or_default().push(CompactPoint {
                        proj_es: l.proj_es,
                        eff_res: listing_eff_score_for_slot(l, SLOT_RING),
                        price_div: l.price_div,
                        crafted: l.crafted,
                        fractured: l.fractured,
                        listing_idx: idx,
                    });
                }
                SLOT_BELT => {
                    if l.source_query == "bl_i82_base" {
                        if !l.fractured && !l.crafted && l.ilvl >= 82 {
                            base_prices.push((l.price_div, 1.0));
                        }
                        continue;
                    }
                    let key = StratumKey {
                        minion_skills: u8::from(l.has_minion_belt_mod()),
                        ..Default::default()
                    };
                    strata.entry(key).or_default().push(CompactPoint {
                        proj_es: l.proj_es,
                        eff_res: listing_eff_score_for_slot(l, SLOT_BELT),
                        price_div: l.price_div,
                        crafted: l.crafted,
                        fractured: l.fractured,
                        listing_idx: idx,
                    });
                }
                SLOT_WAND => {
                    if !l.fractured && !l.crafted && l.ilvl >= 81 && l.source_query == "wd_i81_base"
                    {
                        base_prices.push((l.price_div, 1.0));
                    }
                    let key = StratumKey {
                        spell_skills: l.spell_skills.min(5),
                        ..Default::default()
                    };
                    strata.entry(key).or_default().push(CompactPoint {
                        proj_es: l.proj_es,
                        eff_res: listing_eff_score_for_slot(l, SLOT_WAND),
                        price_div: l.price_div,
                        crafted: l.crafted,
                        fractured: l.fractured,
                        listing_idx: idx,
                    });
                }
                SLOT_QUARTERSTAFF => {
                    if !l.fractured
                        && !l.crafted
                        && l.ilvl >= 82
                        && l.sockets >= 2
                        && l.source_query == "qs_2s_i82_base"
                    {
                        base_prices.push((l.price_div, 1.0));
                    }
                    if l.proj_es >= 300.0 {
                        let key = StratumKey {
                            sockets: l.sockets.clamp(1, 3),
                            ..Default::default()
                        };
                        strata.entry(key).or_default().push(CompactPoint {
                            proj_es: l.proj_es,
                            eff_res: listing_eff_score_for_slot(l, SLOT_QUARTERSTAFF),
                            price_div: l.price_div,
                            crafted: l.crafted,
                            fractured: l.fractured,
                            listing_idx: idx,
                        });
                    }
                }
                SLOT_BOW => {
                    if !l.fractured
                        && !l.crafted
                        && l.ilvl >= 82
                        && l.sockets >= 2
                        && l.source_query == "bw_2s_i82_base"
                    {
                        base_prices.push((l.price_div, 1.0));
                    }
                    if l.proj_es >= 250.0 {
                        let key = StratumKey {
                            sockets: l.sockets.clamp(1, 2),
                            proj_skills: if l.proj_skills >= 4 { 4 } else { 0 },
                            ..Default::default()
                        };
                        strata.entry(key).or_default().push(CompactPoint {
                            proj_es: l.proj_es,
                            eff_res: listing_eff_score_for_slot(l, SLOT_BOW),
                            price_div: l.price_div,
                            crafted: l.crafted,
                            fractured: l.fractured,
                            listing_idx: idx,
                        });
                    }
                }
                SLOT_QUIVER => {
                    if !l.fractured && !l.crafted && l.ilvl >= 82 && l.source_query == "qv_i82_base"
                    {
                        base_prices.push((l.price_div, 1.0));
                    }
                    let key = StratumKey {
                        proj_skills: l.proj_skills.min(2),
                        ..Default::default()
                    };
                    strata.entry(key).or_default().push(CompactPoint {
                        proj_es: l.proj_es,
                        eff_res: listing_eff_score_for_slot(l, SLOT_QUIVER),
                        price_div: l.price_div,
                        crafted: l.crafted,
                        fractured: l.fractured,
                        listing_idx: idx,
                    });
                }
                SLOT_JEWEL => {
                    let key = StratumKey {
                        base_tier: jewel_base_tier_from_name(&l.base_type),
                        ..Default::default()
                    };
                    strata.entry(key).or_default().push(CompactPoint {
                        proj_es: l.proj_es,
                        eff_res: listing_eff_score_for_slot(l, SLOT_JEWEL),
                        price_div: l.price_div,
                        crafted: l.crafted,
                        fractured: l.fractured,
                        listing_idx: idx,
                    });
                }
                _ => {}
            }
        }

        let mut stratum_es_slope: HashMap<StratumKey, f64> = HashMap::new();
        let mut stratum_res_slope: HashMap<StratumKey, f64> = HashMap::new();
        let mut stratum_min_es: HashMap<StratumKey, f64> = HashMap::new();

        for (key, pts) in &mut strata {
            pts.sort_by(|a, b| a.proj_es.total_cmp(&b.proj_es));
            if !pts.is_empty() {
                // Anchor min_es at the 2nd-lowest ES in the stratum (immune to 1 bad-parse outlier
                // AND immune to high-ES queries inflating p10 above real low-ES comps, e.g. 184 ES Boots).
                let lo_idx = 1usize.min(pts.len() - 1);
                let floor_anchor = match slot_id {
                    SLOT_GLOVES => {
                        if is_hyb_gloves {
                            45.0
                        } else {
                            75.0
                        }
                    }
                    SLOT_FOCUS => 160.0,
                    SLOT_HELMET => 220.0,
                    SLOT_BODY => 600.0,
                    SLOT_AMULET
                    | SLOT_RING
                    | SLOT_BELT
                    | SLOT_WAND
                    | SLOT_QUIVER
                    | SLOT_JEWEL => 0.0,
                    SLOT_SCEPTRE => 100.0,
                    SLOT_TWO_HAND_SWORD => 450.0,
                    SLOT_QUARTERSTAFF => 400.0,
                    SLOT_CROSSBOW | SLOT_BOW => 350.0,
                    _ => 150.0,
                };
                stratum_min_es.insert(*key, pts[lo_idx].proj_es.max(floor_anchor));
            }
            // Compute empirical log-price slope across ES / Spirit / DPS from lower third vs upper third
            let (min_es_slope, max_es_slope, default_es_slope, min_d_es) = match slot_id {
                SLOT_FOCUS => (0.002, 0.018, 0.006, 20.0),
                SLOT_HELMET => (0.002, 0.020, 0.006, 20.0),
                SLOT_BODY => (0.002, 0.024, 0.006, 20.0),
                SLOT_AMULET => (0.008, 0.065, 0.028, 12.0),
                SLOT_SCEPTRE => (0.008, 0.055, 0.022, 12.0),
                SLOT_TWO_HAND_SWORD => (0.002, 0.018, 0.007, 40.0),
                SLOT_CROSSBOW => (0.002, 0.020, 0.008, 40.0),
                _ => (0.002, 0.015, 0.006, 20.0),
            };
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
                let d_es = (hi_es - lo_es).max(min_d_es);
                if lo_p > 0.05 && hi_p > lo_p {
                    let slope = ((hi_p / lo_p).ln() / d_es).clamp(min_es_slope, max_es_slope);
                    stratum_es_slope.insert(*key, slope);
                } else {
                    stratum_es_slope.insert(*key, default_es_slope);
                }
            } else {
                stratum_es_slope.insert(*key, default_es_slope);
            }

            // For Focus, Helmet (INT), Body Armour (INT), Amulet, Two-Hand Sword, and Crossbow,
            // also compute empirical log-price slope across suffix/secondary quality (`eff_res`).
            if matches!(
                slot_id,
                SLOT_FOCUS
                    | SLOT_BODY
                    | SLOT_HELMET
                    | SLOT_AMULET
                    | SLOT_TWO_HAND_SWORD
                    | SLOT_CROSSBOW
                    | SLOT_SCEPTRE
            ) {
                if pts.len() >= 10 {
                    let mut hi_slice: Vec<CompactPoint> = pts[pts.len() / 2..].to_vec();
                    hi_slice.sort_by(|a, b| a.eff_res.total_cmp(&b.eff_res));
                    let half = (hi_slice.len() / 2).max(3);
                    let lo_r: f64 =
                        hi_slice[..half].iter().map(|p| p.eff_res).sum::<f64>() / (half as f64);
                    let hi_r: f64 = hi_slice[hi_slice.len() - half..]
                        .iter()
                        .map(|p| p.eff_res)
                        .sum::<f64>()
                        / (half as f64);
                    let lo_pw: Vec<(f64, f64)> =
                        hi_slice[..half].iter().map(|p| (p.price_div, 1.0)).collect();
                    let hi_pw: Vec<(f64, f64)> = hi_slice[hi_slice.len() - half..]
                        .iter()
                        .map(|p| (p.price_div, 1.0))
                        .collect();
                    let (_, lo_p) = robust_weighted_quantiles(&lo_pw);
                    let (_, hi_p) = robust_weighted_quantiles(&hi_pw);
                    let d_r = (hi_r - lo_r).max(25.0);
                    if lo_p > 0.05 && hi_p > lo_p {
                        let r_slope = ((hi_p / lo_p).ln() / d_r).clamp(0.004, 0.015);
                        stratum_res_slope.insert(*key, r_slope);
                    } else {
                        stratum_res_slope.insert(*key, 0.009);
                    }
                } else {
                    stratum_res_slope.insert(*key, 0.009);
                }
            }
        }

        // Clean 2S base floor from live base query (trimmed floor)
        let clean_base_floor_div = if !base_prices.is_empty() {
            let (q22, _) = robust_weighted_quantiles(&base_prices);
            q22.max(0.05)
        } else {
            0.0
        };

        // Empirical Horror discount ratio (`P(no_horror) / P(horror)`)
        let horror_discount_ratio = match slot_id {
            SLOT_BOOTS => {
                let k_h = StratumKey {
                    sockets: 2,
                    ms_tier: 35,
                    has_horror: true,
                    ..Default::default()
                };
                let k_nh = StratumKey {
                    has_horror: false,
                    ..k_h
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
            }
            SLOT_GLOVES => {
                let k_h = StratumKey {
                    sockets: 2,
                    has_horror: true,
                    ..Default::default()
                };
                let k_nh = StratumKey {
                    has_horror: false,
                    ..k_h
                };
                let (h_lo, h_hi) = if is_hyb_gloves {
                    (65.0, 170.0)
                } else {
                    (140.0, 300.0)
                };
                match (strata.get(&k_h), strata.get(&k_nh)) {
                    (Some(h_pts), Some(nh_pts)) if h_pts.len() >= 4 && nh_pts.len() >= 4 => {
                        let h_mid: Vec<(f64, f64)> = h_pts
                            .iter()
                            .filter(|p| (h_lo..=h_hi).contains(&p.proj_es))
                            .map(|p| (p.price_div, 1.0))
                            .collect();
                        let nh_mid: Vec<(f64, f64)> = nh_pts
                            .iter()
                            .filter(|p| (h_lo..=h_hi).contains(&p.proj_es))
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
                            (nhp / hp).clamp(0.15, 0.62)
                        } else {
                            0.35
                        }
                    }
                    _ => 0.35,
                }
            }
            _ => 1.0,
        };

        // Empirical 1S / 2S discount ratio for Gloves (INT / Hybrid)
        let one_socket_ratio = if slot_id == SLOT_GLOVES {
            let k2 = StratumKey {
                sockets: 2,
                ..Default::default()
            };
            let k1 = StratumKey {
                sockets: 1,
                ..Default::default()
            };
            let (s1_lo, s1_hi) = if is_hyb_gloves {
                (65.0, 150.0)
            } else {
                (120.0, 260.0)
            };
            match (strata.get(&k2), strata.get(&k1)) {
                (Some(p2), Some(p1)) if p2.len() >= 4 && p1.len() >= 4 => {
                    let s2: Vec<(f64, f64)> = p2
                        .iter()
                        .filter(|p| (s1_lo..=s1_hi).contains(&p.proj_es))
                        .map(|p| (p.price_div, 1.0))
                        .collect();
                    let s1: Vec<(f64, f64)> = p1
                        .iter()
                        .filter(|p| (s1_lo..=s1_hi).contains(&p.proj_es))
                        .map(|p| (p.price_div, 1.0))
                        .collect();
                    let (_, v2) = robust_weighted_quantiles(if s2.len() >= 3 { &s2 } else { &[] });
                    let (_, v1) = robust_weighted_quantiles(if s1.len() >= 3 { &s1 } else { &[] });
                    if v2 > 0.2 && v1 > 0.05 {
                        (v1 / v2).clamp(0.20, 0.75)
                    } else {
                        0.45
                    }
                }
                _ => 0.45,
            }
        } else {
            1.0
        };

        let mut clean_base_floor_by_base =
            compute_clean_base_floors_by_base(slot_id, &surface.slot_key, &surface.listings);
        for (bt, v) in &surface.clean_base_floor_by_base {
            if v.is_finite() && *v > 0.0 {
                clean_base_floor_by_base
                    .entry(bt.trim().to_ascii_lowercase())
                    .or_insert(*v);
            }
        }

        Self {
            slot_id,
            surface,
            strata,
            horror_discount_ratio,
            one_socket_ratio,
            clean_base_floor_div,
            clean_base_floor_by_base,
            stratum_es_slope,
            stratum_res_slope,
            stratum_min_es,
        }
    }

    /// Pure in-memory constructor for unit tests (zero disk/network I/O).
    pub fn from_listings(slot_key: &str, listings: Vec<SurfaceListing>) -> Self {
        let slot_id = slot_key_to_id(slot_key);
        let by_base = compute_clean_base_floors_by_base(slot_id, slot_key, &listings);
        let surface = LiveSlotSurface {
            schema_version: LIVE_SURFACE_SCHEMA_VERSION,
            league: "Test".into(),
            slot_key: slot_key.to_string(),
            slot_id,
            fetched_at_utc: String::new(),
            fetched_at_epoch_s: 0,
            chaos_per_div: 22.5,
            ex_per_div: 250.0,
            queries: Vec::new(),
            listings,
            clean_base_floor_by_base: by_base,
        };
        Self::from_surface(surface)
    }

    pub fn surface(&self) -> &LiveSlotSurface {
        &self.surface
    }

    pub fn clean_base_floor_div(&self) -> f64 {
        self.clean_base_floor_div
    }

    pub fn clean_base_floor_for_base(&self, base_type: &str) -> f64 {
        self.clean_base_floor_by_base
            .get(&base_type.trim().to_ascii_lowercase())
            .copied()
            .unwrap_or(self.clean_base_floor_div)
    }

    /// Live clean base floor across any top-tier base (`is_top_tier_base_name`) recorded in
    /// `clean_base_floor_by_base` (generalizes across all armour/weapon classes with zero hardcoded names).
    pub fn top_tier_clean_base_floor(&self) -> f64 {
        let mut best: Option<f64> = None;
        for (bt, &v) in &self.clean_base_floor_by_base {
            if v.is_finite() && v > 0.0 && is_top_tier_base_name(bt) {
                best = Some(best.map_or(v, |cur| cur.min(v)));
            }
        }
        best.unwrap_or(self.clean_base_floor_div)
    }

    /// Live clean base floor for a specific Sceptre implicit-skill tier (`2` = Rattling,
    /// `1` = Omen/Stoic/Clasped, `0` = Off-Meta), derived strictly from matching bases in
    /// `clean_base_floor_by_base` so Rattling bases never leak onto off-meta bases or vice versa.
    pub fn sceptre_clean_base_floor(&self, tier: u8) -> f64 {
        let mut best: Option<f64> = None;
        for (bt, &v) in &self.clean_base_floor_by_base {
            if v.is_finite() && v > 0.0 && sceptre_base_tier_from_name(bt) == tier {
                best = Some(best.map_or(v, |cur| cur.min(v)));
            }
        }
        best.unwrap_or(0.0)
    }

    /// Compute the empirical median price ratio `P(stratum_a) / P(stratum_b)` over overlapping
    /// `proj_es` bins between two populated strata (`n >= 3` each).
    ///
    /// Returns `None` when either stratum has `< 3` points or fewer than 2 overlapping comparable
    /// bins exist — callers should fall back to `None` (`SurfaceWithGbdtFallback`) rather than
    /// inventing arbitrary static cross-stratum multipliers.
    pub(crate) fn empirical_stratum_ratio(
        &self,
        stratum_a: StratumKey,
        stratum_b: StratumKey,
    ) -> Option<f64> {
        let pts_a = self.strata.get(&stratum_a)?;
        let pts_b = self.strata.get(&stratum_b)?;
        if pts_a.len() < 3 || pts_b.len() < 3 {
            return None;
        }
        let a_min = pts_a.first()?.proj_es;
        let a_max = pts_a.last()?.proj_es;
        let b_min = pts_b.first()?.proj_es;
        let b_max = pts_b.last()?.proj_es;
        let span = (a_max - a_min).max(b_max - b_min).max(1.0);
        let bw = (span * 0.20).clamp(15.0, 120.0);
        let overlap_lo = a_min.max(b_min) - bw * 0.5;
        let overlap_hi = a_max.min(b_max) + bw * 0.5;
        if overlap_lo > overlap_hi {
            return None;
        }

        let mut ratios: Vec<f64> = Vec::with_capacity(pts_a.len());
        let mut b_neigh: Vec<f64> = Vec::with_capacity(pts_b.len());
        for pa in pts_a {
            if pa.proj_es < overlap_lo || pa.proj_es > overlap_hi || pa.price_div <= 0.0 {
                continue;
            }
            b_neigh.clear();
            for pb in pts_b {
                if (pb.proj_es - pa.proj_es).abs() <= bw && pb.price_div > 0.0 {
                    b_neigh.push(pb.price_div);
                }
            }
            if b_neigh.is_empty() {
                continue;
            }
            b_neigh.sort_by(|x, y| x.total_cmp(y));
            let mid = b_neigh.len() / 2;
            let ref_med = if b_neigh.len().is_multiple_of(2) {
                0.5 * (b_neigh[mid - 1] + b_neigh[mid])
            } else {
                b_neigh[mid]
            };
            if ref_med > 1e-6 {
                ratios.push(pa.price_div / ref_med);
            }
        }
        if ratios.len() < 2 {
            return None;
        }
        ratios.sort_by(|x, y| x.total_cmp(y));
        let mid = ratios.len() / 2;
        let med_ratio = if ratios.len().is_multiple_of(2) {
            0.5 * (ratios[mid - 1] + ratios[mid])
        } else {
            ratios[mid]
        };
        if med_ratio.is_finite() && med_ratio > 0.0 {
            Some(med_ratio.clamp(0.05, 20.0))
        } else {
            None
        }
    }

    pub fn horror_discount_ratio(&self) -> f64 {
        self.horror_discount_ratio
    }

    /// True if this valuator covers `(meta.slot_id, meta.sockets)` with real live strata.
    pub fn covers_item(&self, meta: &ItemMeta) -> bool {
        if meta.slot_id != self.slot_id || self.strata.is_empty() {
            return false;
        }
        match self.slot_id {
            SLOT_BOOTS => meta.base_ar == 0 && meta.base_ev == 0 && meta.sockets >= 1,
            SLOT_GLOVES => {
                if self.surface.slot_key.eq_ignore_ascii_case("Gloves (STR/INT)") {
                    meta.base_ar > 0 && meta.base_ev == 0 && meta.base_es > 0 && meta.sockets >= 1
                } else if self.surface.slot_key.eq_ignore_ascii_case("Gloves (DEX/INT)") {
                    meta.base_ev > 0 && meta.base_ar == 0 && meta.base_es > 0 && meta.sockets >= 1
                } else {
                    meta.base_ar == 0 && meta.base_ev == 0 && meta.sockets >= 1
                }
            }
            SLOT_HELMET => meta.base_ar == 0 && meta.base_ev == 0,
            SLOT_FOCUS => true,
            SLOT_BODY => meta.base_ar == 0 && meta.base_ev == 0,
            SLOT_AMULET
            | SLOT_TWO_HAND_SWORD
            | SLOT_CROSSBOW
            | SLOT_SCEPTRE
            | SLOT_RING
            | SLOT_BELT
            | SLOT_WAND
            | SLOT_QUARTERSTAFF
            | SLOT_BOW
            | SLOT_QUIVER
            | SLOT_JEWEL => true,
            _ => false,
        }
    }

    /// Summarize all populated strata in this surface for terminal diagnostics.
    pub fn strata_summaries(&self) -> Vec<StratumSummary> {
        let mut keys: Vec<StratumKey> = self.strata.keys().copied().collect();
        keys.sort_by_key(|k| {
            (
                std::cmp::Reverse(k.base_tier),
                std::cmp::Reverse(k.minion_skills),
                std::cmp::Reverse(k.spell_skills),
                std::cmp::Reverse(k.melee_skills),
                std::cmp::Reverse(k.proj_skills),
                std::cmp::Reverse(k.spirit_tier),
                std::cmp::Reverse(k.sockets),
                std::cmp::Reverse(k.ms_tier),
                std::cmp::Reverse(k.has_horror),
                std::cmp::Reverse(k.has_grenade),
            )
        });
        let mut out = Vec::with_capacity(keys.len());
        for k in keys {
            let pts = &self.strata[&k];
            if pts.is_empty() {
                continue;
            }
            let pw: Vec<(f64, f64)> = pts.iter().map(|p| (p.price_div, 1.0)).collect();
            let (q25, med) = robust_weighted_quantiles(&pw);
            let label = match self.slot_id {
                SLOT_BOOTS => {
                    let h_tag = if k.has_horror { "Horror" } else { "NO-Horror" };
                    format!("{}S · {}% MS · {}", k.sockets, k.ms_tier, h_tag)
                }
                SLOT_GLOVES => {
                    let h_tag = if k.has_horror { "Horror" } else { "NO-Horror" };
                    format!("{}S · {}", k.sockets, h_tag)
                }
                SLOT_HELMET => match k.minion_skills {
                    m if m > 0 => format!("{}S · +{m} Minion", k.sockets),
                    _ => format!("{}S · Pure ES (0 Minion)", k.sockets),
                },
                SLOT_FOCUS => match (k.minion_skills, k.spell_skills) {
                    (m, s) if m > 0 && s > 0 => format!("+{m} Minion · +{s} Spell"),
                    (m, 0) if m > 0 => format!("+{m} Minion"),
                    (0, s) if s > 0 => format!("+{s} Spell"),
                    _ => "Pure ES (0 Skill)".into(),
                },
                SLOT_BODY => {
                    let b_tag = if k.base_tier >= 2 { "Top Base" } else { "Mid Base" };
                    let sp_tag = match k.spirit_tier {
                        2 => "55+ Spirit",
                        1 => "45-54 Spirit",
                        _ => "No Spirit",
                    };
                    format!("{}S · {b_tag} · {sp_tag}", k.sockets.max(2))
                }
                SLOT_AMULET => {
                    let mut parts: Vec<String> = Vec::new();
                    if k.minion_skills > 0 {
                        parts.push(format!("+{} Minion", k.minion_skills));
                    }
                    if k.spell_skills > 0 {
                        parts.push(format!("+{} Spell", k.spell_skills));
                    }
                    if k.melee_skills > 0 {
                        parts.push(format!("+{} Melee", k.melee_skills));
                    }
                    if k.proj_skills > 0 {
                        parts.push(format!("+{} Proj", k.proj_skills));
                    }
                    if parts.is_empty() {
                        if k.base_tier >= 1 {
                            "0 Skill (High Rarity + Spirit)".into()
                        } else {
                            "0 Skill (Spirit)".into()
                        }
                    } else {
                        parts.join(" · ")
                    }
                }
                SLOT_TWO_HAND_SWORD => match k.melee_skills {
                    4.. => format!("{}S · +4-5 Melee", k.sockets),
                    3 => format!("{}S · +3 Attack/Melee", k.sockets),
                    _ => format!("{}S · Pure pDPS", k.sockets),
                },
                SLOT_CROSSBOW => {
                    let g_tag = if k.has_grenade { " · Grenade" } else { "" };
                    match k.proj_skills {
                        5.. => format!("{}S · +5 Proj{g_tag}", k.sockets),
                        3..=4 => format!("{}S · +3-4 Proj{g_tag}", k.sockets),
                        _ => format!("{}S · Pure DPS{g_tag}", k.sockets),
                    }
                }
                SLOT_SCEPTRE => {
                    let b_tag = match k.base_tier {
                        SCEPTRE_TIER_RATTLING => "Rattling",
                        SCEPTRE_TIER_META => "Omen/Stoic/Clasped",
                        _ => "Off-Meta",
                    };
                    match k.minion_skills {
                        m if m > 0 => format!("{b_tag} · +{m} Minion · Spirit"),
                        _ => format!("{b_tag} · 0 Minion · Spirit"),
                    }
                }
                SLOT_RING => {
                    let base = match k.base_tier {
                        2 => "Breach Ring",
                        1 => "Mnemonic/Unset Ring",
                        _ => "Standard Ring",
                    };
                    if k.minion_skills > 0 {
                        format!("{base} (Minion)")
                    } else {
                        base.into()
                    }
                }
                SLOT_BELT => {
                    if k.minion_skills > 0 {
                        "Belt (Minion)".into()
                    } else {
                        "Belt (Life + Res)".into()
                    }
                }
                SLOT_WAND => match k.spell_skills {
                    sp if sp > 0 => format!("+{sp} Spell Wand"),
                    _ => "0 Spell Wand".into(),
                },
                SLOT_QUARTERSTAFF => format!("{}S Quarterstaff", k.sockets.max(1)),
                SLOT_BOW => match k.proj_skills {
                    4.. => format!("{}S · +4+ Proj Bow", k.sockets.max(1)),
                    _ => format!("{}S · Pure DPS Bow", k.sockets.max(1)),
                },
                SLOT_QUIVER => match k.proj_skills {
                    p if p > 0 => format!("+{p} Proj Quiver"),
                    _ => "0 Proj Quiver".into(),
                },
                SLOT_JEWEL => match k.base_tier {
                    1 => "Ruby Jewel".into(),
                    2 => "Emerald Jewel".into(),
                    _ => "Sapphire Jewel".into(),
                },
                _ => format!("{}S", k.sockets),
            };
            out.push(StratumSummary {
                label,
                count: pts.len(),
                min_es: pts.first().map(|p| p.proj_es.round() as i32).unwrap_or(0),
                max_es: pts.last().map(|p| p.proj_es.round() as i32).unwrap_or(0),
                q25_div: (q25 * 100.0).round() * 0.01,
                median_div: (med * 100.0).round() * 0.01,
            });
        }
        out
    }

    /// Extract normalized slot-aware stats from a solver `CraftState` + `ItemMeta`.
    #[inline]
    fn extract_state_stats(st: &CraftState, meta: &ItemMeta) -> ExtractedStateStats {
        let has_horror = st.has_horror();
        let flg = st.flags_union();
        let fractured = meta.fractured_item || (flg & FLG_FRAC) != 0;
        let crafted = (flg & FLG_CRAFTED) != 0;
        let desecrated = (flg & (FLG_DESEC | FLG_VEILED)) != 0;
        let fm_veiled = (flg & FLG_FM_VEILED) != 0;

        let mut ms = 0u8;
        let mut minion_skills = 0u8;
        let mut spell_skills = 0u8;
        let mut melee_skills = 0u8;
        let mut proj_skills = 0u8;
        let mut pct_max_es = 0.0f64;
        let mut flat_es = 0.0f64;
        let mut ele_res = 0.0f64;
        let mut chaos_res = 0.0f64;
        let mut int_attr = 0.0f64;
        let mut rarity = 0.0f64;
        let mut cast_speed = 0.0f64;
        let mut atk_speed = 0.0f64;
        let mut es_recharge = 0.0f64;
        let mut crit_score = 0.0f64;
        let mut more_spell_dmg = 0.0f64;
        let mut flat_atk_dmg = 0.0f64;
        let mut bow_proj_dmg = 0.0f64;
        let mut weapon_extra_dmg = 0.0f64;
        let mut spirit = 0.0f64;
        let mut max_life = 0.0f64;
        let mut max_mana = 0.0f64;
        let mut charm_slots = meta.charm_slots as f64;
        let mut has_cbf = false;
        let mut has_cb = false;
        let is_weapon_surface = matches!(
            meta.slot_id,
            SLOT_TWO_HAND_SWORD | SLOT_CROSSBOW | SLOT_BOW | SLOT_QUARTERSTAFF
        );

        for i in 0..(st.len as usize) {
            let m = st.mods[i];
            let f = mod_fam(m);
            let s = mod_side(m);
            let v = mod_val(m) as f64;
            match f {
                FAM_MS => ms = ms.max(mod_val(m).min(60) as u8),
                FAM_MINION => minion_skills = minion_skills.max((mod_val(m).min(5) as u8).max(1)),
                FAM_SPELL_LVL => spell_skills = spell_skills.max((mod_val(m).min(5) as u8).max(1)),
                FAM_MELEE_LVL => melee_skills = melee_skills.max((mod_val(m).min(5) as u8).max(1)),
                FAM_PROJ_LVL => proj_skills = proj_skills.max((mod_val(m).min(5) as u8).max(1)),
                FAM_PCT_ES => pct_max_es += v,
                FAM_FLAT_ES => flat_es += v,
                FAM_GOOD_LIFE => max_life += v,
                FAM_GOOD_MANA => max_mana += v,
                FAM_CHARM_SLOTS => charm_slots += v,
                FAM_GOOD_RES | FAM_GOOD_RES_T1 | FAM_DESEC_RES_T1 | FAM_ALL_RES => ele_res += v,
                FAM_GOOD_CHAOS_RES => chaos_res += v,
                FAM_DESEC_S => {
                    let rv = if v > 0.0 { v } else { 15.0 };
                    ele_res += rv;
                    chaos_res += rv;
                }
                FAM_GOOD_INT => int_attr += if v > 0.0 { v } else { 28.0 },
                FAM_GOOD_SPIRIT => spirit += v,
                FAM_GOOD_RARITY => rarity += v,
                FAM_CAST_SPEED => cast_speed += v,
                FAM_ATK_SPEED => atk_speed += v,
                FAM_ES_RECHARGE => es_recharge += v,
                FAM_CRIT_CHANCE | FAM_CRIT_MULTI => crit_score += v,
                // Prefix `% more Spell Damage` counts on Focus; on Weapons, Extra Ele Damage maps here too.
                FAM_SPELL_DMG if s == 0 || meta.slot_id == SLOT_JEWEL => {
                    more_spell_dmg += v;
                    if is_weapon_surface {
                        weapon_extra_dmg += v;
                    }
                }
                FAM_FLAT_ATK | FAM_FLAT_ELE => flat_atk_dmg += v,
                FAM_BOW_PROJ_DMG => bow_proj_dmg += v,
                FAM_PHYS_PCT if matches!(meta.slot_id, SLOT_QUIVER | SLOT_JEWEL) => {
                    bow_proj_dmg += v;
                }
                FAM_ELDRA_S if mod_val(m) == 1 => ele_res += 12.0,
                FAM_ELDRA_S => has_cbf = true,
                FAM_DESEC_CB => has_cb = true,
                _ => {}
            }
        }
        // Dynamically sum unscaled Minion mod scores for root mods STILL present in `st`
        // (so Annul / Chaos / Essence transitions drop removed Minion mods automatically!).
        let mut minion_score = 0.0f64;
        let mut has_melee_splash = false;
        let st_slice = &st.mods[..(st.len as usize)];
        for &(root_tok, score) in &meta.root_mod_minion_scores {
            if score <= 0.0 || root_tok == 0 {
                continue;
            }
            let r_side = mod_side(root_tok);
            let r_fam = mod_fam(root_tok);
            let r_val = mod_val(root_tok);
            let present = st_slice.iter().any(|&m| {
                m == root_tok
                    || (mod_side(m) == r_side && mod_fam(m) == r_fam && mod_val(m) == r_val)
            });
            if present {
                minion_score += score as f64;
                if meta.has_melee_splash && r_fam == FAM_CRAFTED_CHASE {
                    has_melee_splash = true;
                }
            }
        }
        if meta.has_melee_splash && st.has_crafted_chase() {
            has_melee_splash = true;
            if minion_score < 55.0 {
                minion_score += 55.0;
            }
        }
        let flask_score = if meta.slot_id == SLOT_BELT {
            meta.flask_util_score as f64
        } else {
            0.0
        };

        // Include implicit bonuses on Jewellery / Sceptre / Quiver
        if matches!(
            meta.slot_id,
            SLOT_AMULET | SLOT_RING | SLOT_BELT | SLOT_SCEPTRE | SLOT_QUIVER
        ) {
            spirit += meta.extra_bonus[5].max(0.0);
            max_life += meta.extra_bonus[3].max(0.0);
            max_mana += meta.extra_bonus[4].max(0.0);
            ele_res += meta.extra_bonus[9].max(0.0);
            chaos_res += meta.extra_bonus[10].max(0.0);
            int_attr += meta.extra_bonus[11].max(0.0);
            rarity += meta.extra_bonus[12].max(0.0);
            cast_speed += meta.extra_bonus[7].max(0.0);
            crit_score += meta.extra_bonus[22].max(0.0) + meta.extra_bonus[23].max(0.0);
            pct_max_es += meta.extra_bonus[0].max(0.0);
        }

        let proj_es = match meta.slot_id {
            SLOT_AMULET => spirit,
            SLOT_SCEPTRE => {
                // On Sceptres, FAM_GOOD_SPIRIT stores `#% increased Spirit` (e.g. 60% -> 160+ Spirit
                // on a 100 base Spirit Sceptre, scaled by Q20 quality). Match Trade2 `Spirit: N` header!
                let q_mult = 1.0 + (meta.quality.max(20) as f64) * 0.01;
                let from_pct = 100.0 * q_mult * (1.0 + spirit.max(0.0) * 0.01);
                from_pct.max(meta.actual_es).max(100.0)
            }
            SLOT_TWO_HAND_SWORD | SLOT_QUARTERSTAFF => {
                let (tot_dps, phys_dps, _) = projected_defences(st, meta, false);
                if phys_dps > 0 {
                    phys_dps as f64
                } else {
                    tot_dps as f64
                }
            }
            SLOT_CROSSBOW | SLOT_BOW => {
                let (tot_dps, _, _) = projected_defences(st, meta, false);
                tot_dps as f64
            }
            SLOT_RING => max_life * 0.5 + flat_es * 1.4 + minion_score * 0.9 + rarity * 1.6,
            SLOT_BELT => max_life + flat_es * 1.4 + charm_slots * 40.0 + minion_score * 0.9,
            SLOT_WAND => more_spell_dmg + cast_speed * 2.0 + crit_score * 0.6,
            SLOT_QUIVER => flat_atk_dmg + bow_proj_dmg + max_life * 0.5 + atk_speed * 3.0 + crit_score * 0.8,
            SLOT_JEWEL => {
                pct_max_es * 3.0
                    + more_spell_dmg * 2.0
                    + bow_proj_dmg * 2.0
                    + cast_speed * 6.0
                    + atk_speed * 6.0
                    + crit_score * 2.0
                    + (ms as f64) * 15.0
            }
            _ => projected_es(st, meta, false) as f64,
        };

        let eff_res = match meta.slot_id {
            SLOT_FOCUS => compute_focus_suffix_score(
                minion_skills,
                ele_res,
                chaos_res,
                int_attr,
                es_recharge,
                cast_speed,
                crit_score,
                more_spell_dmg,
            ),
            SLOT_GLOVES => compute_gloves_suffix_score(
                ele_res,
                chaos_res,
                int_attr,
                rarity,
                atk_speed,
                cast_speed,
                crit_score,
                melee_skills,
                flat_atk_dmg,
            ),
            SLOT_HELMET => compute_helmet_suffix_score(
                ele_res,
                chaos_res,
                int_attr,
                rarity,
                es_recharge,
            ),
            SLOT_BODY => compute_body_suffix_score(
                ele_res,
                chaos_res,
                int_attr,
                es_recharge,
                has_cb,
            ),
            SLOT_AMULET => {
                compute_amulet_suffix_score(
                    pct_max_es,
                    ele_res,
                    chaos_res,
                    int_attr,
                    rarity,
                    cast_speed,
                    crit_score,
                    flat_es,
                ) + 0.35 * max_life
                    + 0.15 * max_mana
                    + 0.80 * minion_score
            }
            SLOT_TWO_HAND_SWORD | SLOT_QUARTERSTAFF => compute_two_hand_sword_suffix_score(
                atk_speed,
                crit_score,
                int_attr,
                bow_proj_dmg,
                weapon_extra_dmg,
            ),
            SLOT_CROSSBOW | SLOT_BOW => compute_crossbow_suffix_score(
                atk_speed,
                crit_score,
                int_attr,
                bow_proj_dmg,
                weapon_extra_dmg,
            ),
            SLOT_SCEPTRE => {
                more_spell_dmg
                    + cast_speed * 2.0
                    + atk_speed * 2.0
                    + crit_score * 1.1
                    + int_attr * 0.8
                    + ele_res * 0.5
            }
            SLOT_RING => compute_ring_suffix_score(
                ele_res,
                chaos_res,
                int_attr,
                rarity,
                flat_atk_dmg,
                max_life,
                max_mana,
                cast_speed,
                atk_speed,
                crit_score,
                minion_score,
            ),
            SLOT_BELT => compute_belt_suffix_score(
                ele_res,
                chaos_res,
                int_attr,
                max_life,
                max_mana,
                flask_score,
                minion_score,
            ),
            SLOT_WAND => cast_speed * 2.2 + crit_score * 0.8 + more_spell_dmg * 0.7 + int_attr * 0.7,
            SLOT_QUIVER => atk_speed * 2.5 + crit_score * 1.0 + flat_atk_dmg * 0.8 + bow_proj_dmg * 0.8 + max_life * 0.4 + int_attr * 0.5,
            SLOT_JEWEL => {
                pct_max_es * 2.0
                    + more_spell_dmg
                    + bow_proj_dmg
                    + cast_speed * 4.0
                    + atk_speed * 4.0
                    + crit_score * 1.5
            }
            _ => compute_boots_suffix_score(
                ele_res,
                chaos_res,
                int_attr,
                rarity,
                has_cbf,
                has_cb,
            ),
        };

        let skill_cap = match meta.slot_id {
            SLOT_TWO_HAND_SWORD | SLOT_CROSSBOW | SLOT_WAND | SLOT_BOW => 5,
            SLOT_SCEPTRE => 4,
            SLOT_AMULET => 3,
            _ => 2,
        };
        let has_grenade = meta.slot_id == SLOT_CROSSBOW && bow_proj_dmg >= 45.0;
        ExtractedStateStats {
            proj_es,
            ms_tier: bucket_ms(ms),
            has_horror,
            minion_skills: minion_skills.min(skill_cap),
            spell_skills: spell_skills.min(skill_cap),
            melee_skills: melee_skills.min(skill_cap),
            proj_skills: proj_skills.min(skill_cap),
            spirit_tier: bucket_spirit(spirit),
            has_grenade,
            eff_res,
            rarity,
            chaos_res,
            minion_score,
            has_melee_splash,
            fractured,
            crafted,
            desecrated,
            fm_veiled,
        }
    }

    /// Evaluate `(fast_q25_d, fair_q39_d)` within one populated stratum using local ES+Res kernel
    /// weighting, outlier trimming, and smooth ES-slope / Res interpolation.
    fn eval_in_stratum(&self, key: StratumKey, proj_es: f64, eff_res: f64) -> Option<(f64, f64)> {
        let pts = self.strata.get(&key)?;
        if pts.is_empty() {
            return None;
        }
        let default_anchor = match self.slot_id {
            SLOT_GLOVES => {
                if self.is_hybrid_gloves() {
                    55.0
                } else {
                    90.0
                }
            }
            SLOT_FOCUS => 180.0,
            SLOT_HELMET => 260.0,
            SLOT_BODY => 650.0,
            SLOT_AMULET
            | SLOT_RING
            | SLOT_BELT
            | SLOT_WAND
            | SLOT_QUIVER
            | SLOT_JEWEL => 0.0,
            SLOT_SCEPTRE => 100.0,
            SLOT_TWO_HAND_SWORD => 450.0,
            SLOT_QUARTERSTAFF => 400.0,
            SLOT_CROSSBOW | SLOT_BOW => 350.0,
            _ => 170.0,
        };
        let min_es_anchor = *self.stratum_min_es.get(&key).unwrap_or(&default_anchor);
        // Far below the stratum's observed ES/DPS support (e.g. bricked 600-680 ES 3S Body Armour
        // against an 860+ ES endgame Spirit stratum): return `None` so callers fall through cleanly
        // to GBDT instead of extrapolating a 150d+ endgame stratum down into brick territory.
        // Keep Boots/Gloves on 0.72 since their evaluators return `(f64, f64)` directly (not `Option`).
        let ood_floor_ratio = if matches!(self.slot_id, SLOT_BOOTS | SLOT_GLOVES) {
            0.72
        } else {
            0.85
        };
        if default_anchor >= 100.0
            && min_es_anchor > 100.0
            && proj_es < min_es_anchor * ood_floor_ratio
        {
            return None;
        }
        let query_es = if matches!(self.slot_id, SLOT_RING | SLOT_BELT | SLOT_JEWEL) {
            proj_es
        } else {
            proj_es.max(min_es_anchor)
        };

        // Binary search to locate neighborhood around `query_es` in O(log n)
        let pos = pts.partition_point(|p| p.proj_es < query_es);
        let (half_band, wide_band) = match self.slot_id {
            SLOT_FOCUS => ((query_es * 0.09).max(26.0), (query_es * 0.18).max(52.0)),
            SLOT_HELMET => ((query_es * 0.08).max(32.0), (query_es * 0.16).max(65.0)),
            SLOT_BODY => ((query_es * 0.06).max(50.0), (query_es * 0.14).max(120.0)),
            SLOT_AMULET => (14.0, 28.0),
            SLOT_SCEPTRE => (14.0, 26.0),
            SLOT_TWO_HAND_SWORD | SLOT_CROSSBOW => {
                ((query_es * 0.10).max(55.0), (query_es * 0.22).max(120.0))
            }
            _ => ((query_es * 0.14).max(32.0), (query_es * 0.25).max(65.0)),
        };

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

        let (es_bw, res_bw, res_w_scale) = match self.slot_id {
            SLOT_FOCUS => (22.0, 18.0, 1.45),
            SLOT_HELMET => (26.0, 28.0, 0.95),
            SLOT_BODY => (32.0, 32.0, 0.90),
            SLOT_GLOVES => (
                if self.is_hybrid_gloves() { 22.0 } else { 34.0 },
                44.0,
                0.50,
            ),
            SLOT_AMULET => (10.0, 34.0, 0.75),
            SLOT_SCEPTRE => (12.0, 26.0, 0.85),
            SLOT_TWO_HAND_SWORD | SLOT_CROSSBOW => (55.0, 45.0, 0.55),
            _ => (28.0, 48.0, 0.45),
        };

        // Centered ±32 window around `pos` inside `lo..hi` (prevents ascending-ES truncation bias!)
        let (win_lo, win_hi) = if hi - lo > 64 {
            let rel_pos = pos.clamp(lo, hi);
            let mut w_lo = rel_pos.saturating_sub(32).max(lo);
            let w_hi = (w_lo + 64).min(hi);
            if w_hi - w_lo < 64 {
                w_lo = w_hi.saturating_sub(64).max(lo);
            }
            (w_lo, w_hi)
        } else {
            (lo, hi)
        };
        let slice = &pts[win_lo..win_hi];
        let slice_min_es = slice.first().map(|p| p.proj_es).unwrap_or(query_es);
        let slice_max_es = slice.last().map(|p| p.proj_es).unwrap_or(query_es);
        let mut weighted = [(0.0f64, 0.0f64); 64];
        let mut pts_es = [0.0f64; 64];
        let mut pts_res = [0.0f64; 64];
        let mut wn = 0usize;
        let mut max_w = 0.0f64;
        for p in slice.iter().take(64) {
            let d_es = (p.proj_es - query_es) / es_bw;
            // Economic dominance asymmetry: strictly-worse suffix listings (`p.eff_res < eff_res`)
            // decay tightly via `res_bw` so low-res junk never drags endgame items down, while
            // better-or-equal listings (`p.eff_res >= eff_res`) use a wider ceiling bandwidth so
            // deleting a good mod can NEVER escape a cheaper better-item market ceiling!
            let d_res = if self.slot_id == SLOT_FOCUS && p.eff_res > eff_res {
                (p.eff_res - eff_res) / (res_bw * 1.8)
            } else {
                (p.eff_res - eff_res) / res_bw
            };
            let w = (-0.5 * (d_es * d_es + res_w_scale * d_res * d_res))
                .exp()
                .max(1e-4);
            weighted[wn] = (p.price_div, w);
            pts_es[wn] = p.proj_es;
            pts_res[wn] = p.eff_res;
            if w > max_w {
                max_w = w;
            }
            wn += 1;
        }
        // Enable 5% peak-weight floor across ALL slots so distant low-weight neighbors never skew centroid/quantiles
        let w_floor = max_w * 0.05;
        let mut sum_w = 0.0f64;
        let mut mean_es = 0.0f64;
        let mut mean_res = 0.0f64;
        let mut active = [(0.0f64, 0.0f64); 64];
        let mut an = 0usize;
        for i in 0..wn {
            let w = weighted[i].1;
            if w >= w_floor {
                sum_w += w;
                mean_es += w * pts_es[i];
                mean_res += w * pts_res[i];
                if an < active.len() {
                    active[an] = weighted[i];
                    an += 1;
                }
            }
        }
        if sum_w > 0.0 {
            mean_es /= sum_w;
            mean_res /= sum_w;
        }

        let fair_q = match self.slot_id {
            SLOT_FOCUS => 0.46,
            SLOT_AMULET => 0.42,
            SLOT_BOOTS | SLOT_CROSSBOW | SLOT_TWO_HAND_SWORD | SLOT_BOW | SLOT_QUARTERSTAFF => 0.50,
            _ => 0.42,
        };
        let (mut q_fast, mut q_fair) = if an >= 2 || (self.slot_id == SLOT_AMULET && an >= 1) {
            robust_weighted_quantiles_cfg(&active[..an], false, fair_q)
        } else {
            robust_weighted_quantiles_cfg(&weighted[..wn], true, fair_q)
        };

        // Smooth empirical ES (or Spirit on Amulet) extrapolation when query_es differs from neighbor centroid.
        // Inside the observed slice `[slice_min_es..slice_max_es]`, the Gaussian ES kernel already
        // centers weights on `query_es`, so dampen residual negative centroid drift to avoid
        // double-discounting lower-boundary items (e.g. 184-198 ES Boots when listings start at 184 ES).
        let default_slope = match self.slot_id {
            SLOT_AMULET => 0.028,
            SLOT_SCEPTRE => 0.022,
            SLOT_TWO_HAND_SWORD | SLOT_QUARTERSTAFF => 0.007,
            SLOT_CROSSBOW | SLOT_BOW => 0.008,
            _ => 0.006,
        };
        let slope = *self.stratum_es_slope.get(&key).unwrap_or(&default_slope);
        let (es_delta, es_mult) = if self.slot_id == SLOT_AMULET {
            let d = (query_es - mean_es).clamp(-45.0, 45.0);
            (d, (slope * d).exp().clamp(0.35, 2.50))
        } else if matches!(
            self.slot_id,
            SLOT_TWO_HAND_SWORD | SLOT_CROSSBOW | SLOT_BOW | SLOT_QUARTERSTAFF
        ) {
            let d = (query_es - mean_es).clamp(-180.0, 220.0);
            let inside_slice = query_es >= slice_min_es && query_es <= slice_max_es;
            let eff_slope = if inside_slice && d < 0.0 {
                slope * 0.40
            } else {
                slope
            };
            (d, (eff_slope * d).exp().clamp(0.35, 3.00))
        } else if self.slot_id == SLOT_FOCUS && query_es > slice_max_es + 30.0 {
            // High-ES Focus above truncated/low-ES stratum comps (e.g. 418 ES +1 Spell vs 235 ES comps)
            let d = (query_es - mean_es).clamp(-80.0, 220.0);
            (d, (slope.max(0.007) * d).exp().clamp(0.55, 4.50))
        } else {
            let d = (query_es - mean_es).clamp(-80.0, 90.0);
            let inside_slice = query_es >= slice_min_es && query_es <= slice_max_es;
            let eff_slope = if inside_slice && d < 0.0 {
                slope * 0.35
            } else {
                slope
            };
            (d, (eff_slope * d).exp().clamp(0.55, 1.85))
        };
        let _ = es_delta;

        // Suffix-quality adjustment (Boots/Gloves gentle linear; Focus/Helmet/Body/Amulet/Weapons empirical log-slope!)
        let res_mult = if matches!(
            self.slot_id,
            SLOT_FOCUS
                | SLOT_BODY
                | SLOT_HELMET
                | SLOT_AMULET
                | SLOT_TWO_HAND_SWORD
                | SLOT_CROSSBOW
                | SLOT_SCEPTRE
        ) {
            let r_slope = *self.stratum_res_slope.get(&key).unwrap_or(&0.009);
            let res_delta = (eff_res - mean_res).clamp(-75.0, 85.0);
            (r_slope * res_delta).exp().clamp(0.45, 2.20)
        } else {
            let res_delta = (eff_res - mean_res).clamp(-55.0, 75.0);
            (1.0 + 0.0040 * res_delta).clamp(0.75, 1.35)
        };

        // Smooth sub-min-ES (or sub-min-Spirit on Amulets) decay when item lacks primary prefix
        let low_es_mult = if matches!(self.slot_id, SLOT_RING | SLOT_BELT | SLOT_JEWEL) {
            1.0
        } else if proj_es < min_es_anchor && min_es_anchor > 1.0 {
            if self.slot_id == SLOT_AMULET {
                let has_skill = key.minion_skills > 0
                    || key.spell_skills > 0
                    || key.melee_skills > 0
                    || key.proj_skills > 0;
                if has_skill {
                    (proj_es / min_es_anchor).clamp(0.30, 1.0).powf(1.2)
                } else {
                    (proj_es / min_es_anchor).clamp(0.10, 1.0).powf(2.2)
                }
            } else if matches!(self.slot_id, SLOT_CROSSBOW | SLOT_TWO_HAND_SWORD) {
                let exp = if key.has_grenade || key.proj_skills >= 5 || key.melee_skills >= 4 {
                    1.75
                } else {
                    2.20
                };
                (proj_es / min_es_anchor).clamp(0.25, 1.0).powf(exp)
            } else {
                let exp = if self.slot_id == SLOT_GLOVES { 2.0 } else { 2.5 };
                let pow_decay = (proj_es / min_es_anchor).clamp(0.20, 1.0).powf(exp);
                let slope_decay = (slope.max(default_slope) * (proj_es - min_es_anchor))
                    .exp()
                    .clamp(0.15, 1.0);
                pow_decay.min(slope_decay)
            }
        } else {
            1.0
        };

        let mult = es_mult * res_mult * low_es_mult;
        q_fast *= mult;
        q_fair *= mult;

        Some((round_surface_div(q_fast), round_surface_div(q_fair)))
    }

    fn eval_boots_state(&self, s: ExtractedStateStats, st: &CraftState, meta: &ItemMeta) -> (f64, f64) {
        let socks = meta.sockets.clamp(1, 2);
        let is_clean_base =
            !s.fractured && !s.crafted && !s.desecrated && !s.fm_veiled && meta.ilvl >= 82 && socks >= 2;

        // 1. No Movement Speed (< 25% MS): clean 2S i82+ base retains live base floor; 1S 0% MS is vendor/1c salvage.
        if s.ms_tier == 0 {
            if socks < 2 {
                return (0.01, 0.02);
            }
            if is_clean_base && self.clean_base_floor_div > 0.0 {
                let base_v = self.clean_base_floor_div;
                return (round_surface_div(base_v * 0.85), round_surface_div(base_v));
            }
            let salvage = if s.fractured {
                self.clean_base_floor_div * 0.20
            } else {
                self.clean_base_floor_div * 0.35
            };
            return (round_surface_div(salvage * 0.80), round_surface_div(salvage));
        }

        // 2. Direct stratum lookup for `(sockets, ms_tier, has_horror)`
        let direct_key = StratumKey {
            sockets: socks,
            ms_tier: s.ms_tier,
            has_horror: s.has_horror,
            ..Default::default()
        };
        let (mut q_fast, mut q_fair) = if self.strata.get(&direct_key).is_some_and(|v| v.len() >= 4)
        {
            self.eval_in_stratum(direct_key, s.proj_es, s.eff_res)
                .unwrap_or((0.0, 0.0))
        } else if socks < 2 {
            // 1S pure-ES boots: prefer live 1S non-Horror strata (s1_ms30_es170), falling back to a
            // steep 1S/2S discount (0.08x of 2S non-Horror) if the disk cache predates s1_ms30_es170.
            let s1_key = [s.ms_tier, 30u8, 35, 25]
                .into_iter()
                .map(|mt| StratumKey {
                    sockets: 1,
                    ms_tier: mt,
                    has_horror: false,
                    ..Default::default()
                })
                .find(|k| self.strata.get(k).is_some_and(|v| v.len() >= 2));
            if let Some(fk) = s1_key {
                let (bf, bm) = self
                    .eval_in_stratum(fk, s.proj_es, s.eff_res)
                    .unwrap_or((0.0, 0.0));
                let ms_scale = match (s.ms_tier, fk.ms_tier) {
                    (a, b) if a == b => 1.0,
                    (35, 30) => 1.60,
                    (30, 35) => 0.60,
                    (25, _) => 0.45,
                    _ => 1.0,
                };
                let hor_scale = if s.has_horror { 1.05 } else { 1.0 };
                (bf * ms_scale * hor_scale, bm * ms_scale * hor_scale)
            } else {
                let k2_nh = StratumKey {
                    sockets: 2,
                    ms_tier: s.ms_tier,
                    has_horror: false,
                    ..Default::default()
                };
                let k2_h = StratumKey {
                    sockets: 2,
                    ms_tier: s.ms_tier,
                    has_horror: true,
                    ..Default::default()
                };
                let (bf, bm) = self
                    .eval_in_stratum(k2_nh, s.proj_es, s.eff_res)
                    .or_else(|| {
                        self.eval_in_stratum(k2_h, s.proj_es, s.eff_res)
                            .map(|(f, m)| (f * self.horror_discount_ratio, m * self.horror_discount_ratio))
                    })
                    .unwrap_or((0.0, 0.0));
                // Empirical 1S/2S pure-ES boot market discount (e.g. 2-5c for 1S 30% MS 220+ ES vs 5-10d for 2S).
                (bf * 0.06, bm * 0.06)
            }
        } else if !s.has_horror {
            let horror_key = StratumKey {
                has_horror: true,
                ..direct_key
            };
            let (hf, hm) = self
                .eval_in_stratum(horror_key, s.proj_es, s.eff_res)
                .unwrap_or((0.0, 0.0));
            (
                hf * self.horror_discount_ratio,
                hm * self.horror_discount_ratio,
            )
        } else {
            let fallback_key = [35u8, 30, 25]
                .into_iter()
                .map(|mt| StratumKey {
                    sockets: socks,
                    ms_tier: mt,
                    has_horror: true,
                    ..Default::default()
                })
                .find(|k| self.strata.get(k).is_some_and(|v| !v.is_empty()));
            match fallback_key {
                Some(fk) => self
                    .eval_in_stratum(fk, s.proj_es, s.eff_res)
                    .unwrap_or((0.0, 0.0)),
                None => (0.0, 0.0),
            }
        };

        // 3. Crafted-without-Horror permanent lockout penalty
        if !s.has_horror && s.crafted {
            q_fast *= 0.55;
            q_fair *= 0.55;
        }

        // 4. Cap non-Horror value strictly below Horror value at the same item
        if !s.has_horror {
            let horror_key = StratumKey {
                has_horror: true,
                ..direct_key
            };
            if let Some((_, hm)) = self.eval_in_stratum(horror_key, s.proj_es, s.eff_res) {
                let max_no_horror = hm * (self.horror_discount_ratio + 0.12).min(0.75);
                if q_fair > max_no_horror {
                    let scale = max_no_horror / q_fair.max(1e-6);
                    q_fair = max_no_horror;
                    q_fast *= scale;
                }
            }
        }

        // 4b. Cross-MS-tier dominance: sparse 25%/30% MS strata can never exceed 35% MS at the same ES & Res
        if s.ms_tier < 35 {
            let top_key = StratumKey {
                ms_tier: 35,
                ..direct_key
            };
            let ref_35 = self.eval_in_stratum(top_key, s.proj_es, s.eff_res).or_else(|| {
                if !s.has_horror {
                    self.eval_in_stratum(
                        StratumKey {
                            has_horror: true,
                            ..top_key
                        },
                        s.proj_es,
                        s.eff_res,
                    )
                    .map(|(f, m)| (f * self.horror_discount_ratio, m * self.horror_discount_ratio))
                } else {
                    None
                }
            });
            if let Some((_, m35)) = ref_35 {
                let cap_frac = if s.ms_tier >= 30 { 0.62 } else { 0.40 };
                let max_lower_ms = m35 * cap_frac;
                if q_fair > max_lower_ms {
                    let scale = max_lower_ms / q_fair.max(1e-6);
                    q_fair = max_lower_ms;
                    q_fast *= scale;
                }
            }
        }

        // 4c. Low-ES / 1-socket Horror clamp: Horror scales socketed Iron Runes and does NOT
        // command high-ES pure-ES Horror stratum prices on 0-ES-prefix Life/Mana boots (<150 ES)
        // or 1-socket boots (e.g. Eagle Road 118 ES 30% MS Life/Mana).
        if s.has_horror {
            if s.proj_es < 150.0 {
                let t = ((s.proj_es - 95.0) / 55.0).clamp(0.15, 1.0);
                let atten = t * t;
                q_fast *= atten;
                q_fair *= atten;
            }
            if socks < 2 {
                let nh_key = StratumKey {
                    has_horror: false,
                    ..direct_key
                };
                if let Some((_, nh_fair)) = self.eval_in_stratum(nh_key, s.proj_es, s.eff_res) {
                    let cap = nh_fair * 1.05;
                    if q_fair > cap {
                        let scale = cap / q_fair.max(1e-6);
                        q_fair = cap;
                        q_fast *= scale;
                    }
                }
            }
        }

        // 5. Clean unfractured, uncrafted 2S i82+ base floor
        if is_clean_base && self.clean_base_floor_div > 0.0 {
            let _ = st.is_magic();
            q_fair = q_fair.max(self.clean_base_floor_div);
            q_fast = q_fast.max(self.clean_base_floor_div * 0.85);
        }

        (round_surface_div(q_fast), round_surface_div(q_fair))
    }

    fn eval_gloves_state_opt(&self, s: ExtractedStateStats, meta: &ItemMeta) -> Option<(f64, f64)> {
        let socks = meta.sockets.clamp(1, 2);
        let is_clean_2s_base =
            !s.fractured && !s.crafted && !s.desecrated && !s.fm_veiled && meta.ilvl >= 80 && socks >= 2;

        let direct_key = StratumKey {
            sockets: socks,
            has_horror: s.has_horror,
            ..Default::default()
        };
        let k1_nh = StratumKey {
            sockets: 1,
            has_horror: false,
            ..Default::default()
        };
        let k2_h = StratumKey {
            sockets: 2,
            has_horror: true,
            ..Default::default()
        };
        let k2_nh = StratumKey {
            sockets: 2,
            ..Default::default()
        };

        // 1-Socket Gloves NEVER borrow 2-Socket Horror comps! On 1S Gloves, `Essence of Horror`
        // only buffs a single rune socket (+10% ES) and does not command 2S Horror prices.
        // Also guard against evaluating high-ES / high-suffix 1S gloves (e.g. 237 ES T1 Int + T1 AtkSpd)
        // against a truncated 160-210 ES 10ex junk stratum — scale from 2S non-Horror when covered or
        // return `None` for clean GBDT fallback instead of collapsing to 0.00d!
        if socks == 1 {
            let eval_1s_nh = || -> Option<(f64, f64)> {
                if let Some(pts_1s) = self.strata.get(&k1_nh).filter(|v| v.len() >= 4) {
                    let max_es_1s = pts_1s.last().map(|p| p.proj_es).unwrap_or(0.0);
                    let max_res_1s = pts_1s.iter().map(|p| p.eff_res).fold(0.0f64, f64::max);
                    let ood_1s = s.proj_es > max_es_1s + 20.0
                        || (s.proj_es >= 200.0 && s.eff_res > max_res_1s + 45.0);
                    if !ood_1s {
                        return self.eval_in_stratum(k1_nh, s.proj_es, s.eff_res);
                    }
                    // High-ES / high-suffix 1S glove above truncated 1S comps: check if 2S non-Horror
                    // covers this ES band; otherwise return None (GBDT fallback) rather than 0.00d junk!
                    if let Some(pts_2s) = self.strata.get(&k2_nh).filter(|v| v.len() >= 4) {
                        let max_es_2s = pts_2s.last().map(|p| p.proj_es).unwrap_or(0.0);
                        if s.proj_es <= max_es_2s + 25.0
                            && let Some((f2, m2)) = self.eval_in_stratum(k2_nh, s.proj_es, s.eff_res)
                        {
                            return Some((f2 * self.one_socket_ratio, m2 * self.one_socket_ratio));
                        }
                    }
                    return None;
                }
                if let Some((f2, m2)) = self.eval_in_stratum(k2_nh, s.proj_es, s.eff_res) {
                    Some((f2 * self.one_socket_ratio, m2 * self.one_socket_ratio))
                } else {
                    None
                }
            };

            let (mut q_fast, mut q_fair) = if s.has_horror
                && self.strata.get(&direct_key).is_some_and(|v| v.len() >= 4)
            {
                let (mut hf, mut hm) = self.eval_in_stratum(direct_key, s.proj_es, s.eff_res)?;
                if let Some((_, nh_fair)) = eval_1s_nh() {
                    let cap = nh_fair * 1.05;
                    if hm > cap {
                        let scale = cap / hm.max(1e-6);
                        hm = cap;
                        hf *= scale;
                    }
                }
                (hf, hm)
            } else {
                // Both 1S non-Horror and 1S Horror (when no 1S Horror stratum exists) evaluate strictly
                // on the 1S non-Horror surface at `s.proj_es` (which already includes +10% ES from Horror's 1 socket!).
                eval_1s_nh()?
            };

            if s.has_horror {
                if self.is_hybrid_gloves() {
                    if s.proj_es < 100.0 {
                        let t = ((s.proj_es - 50.0) / 50.0).clamp(0.15, 1.0);
                        let atten = t * t;
                        q_fast *= atten;
                        q_fair *= atten;
                    }
                } else if s.proj_es < 220.0 {
                    let t = ((s.proj_es - 110.0) / 110.0).clamp(0.12, 1.0);
                    let atten = t * t;
                    q_fast *= atten;
                    q_fair *= atten;
                }
            }
            return Some((round_surface_div(q_fast), round_surface_div(q_fair)));
        }

        let (mut q_fast, mut q_fair) = if self.strata.get(&direct_key).is_some_and(|v| v.len() >= 4)
        {
            self.eval_in_stratum(direct_key, s.proj_es, s.eff_res)
                .unwrap_or((0.0, 0.0))
        } else if !s.has_horror {
            let (hf, hm) = self
                .eval_in_stratum(k2_h, s.proj_es, s.eff_res)
                .unwrap_or((0.0, 0.0));
            (
                hf * self.horror_discount_ratio,
                hm * self.horror_discount_ratio,
            )
        } else {
            self.eval_in_stratum(k2_nh, s.proj_es, s.eff_res)
                .unwrap_or((0.0, 0.0))
        };

        // Low-ES Horror clamp on Gloves: pure-INT 2S Horror starts around 220+ ES, while hybrid
        // STR/INT & DEX/INT 2S Horror starts around 100+ ES (so a 108 ES T1 hybrid glove is not crushed).
        if s.has_horror {
            if self.is_hybrid_gloves() {
                if s.proj_es < 100.0 {
                    let t = ((s.proj_es - 50.0) / 50.0).clamp(0.15, 1.0);
                    let atten = t * t;
                    q_fast *= atten;
                    q_fair *= atten;
                }
            } else if s.proj_es < 220.0 {
                let t = ((s.proj_es - 110.0) / 110.0).clamp(0.12, 1.0);
                let atten = t * t;
                q_fast *= atten;
                q_fair *= atten;
            }
        }

        // Crafted-without-Horror permanent lockout penalty on 2S Gloves (blocks Essence of Horror!)
        if !s.has_horror && s.crafted {
            q_fast *= 0.55;
            q_fair *= 0.55;
        }

        // Cap 2S NO-Horror strictly below 2S Horror at the same item so slamming Horror reflects its true premium
        if !s.has_horror
            && let Some((_, hm)) = self.eval_in_stratum(k2_h, s.proj_es, s.eff_res)
        {
            let max_no_horror = hm * (self.horror_discount_ratio + 0.12).min(0.70);
            if q_fair > max_no_horror {
                let scale = max_no_horror / q_fair.max(1e-6);
                q_fair = max_no_horror;
                q_fast *= scale;
            }
        }

        // Clean unfractured, uncrafted 2S i80+ base never drops below clean 2S base floor
        if is_clean_2s_base && self.clean_base_floor_div > 0.0 {
            q_fair = q_fair.max(self.clean_base_floor_div);
            q_fast = q_fast.max(self.clean_base_floor_div * 0.85);
        }

        Some((round_surface_div(q_fast), round_surface_div(q_fair)))
    }

    fn eval_helmet_state_opt(&self, s: ExtractedStateStats, meta: &ItemMeta) -> Option<(f64, f64)> {
        let is_clean_2s_base =
            !s.fractured && !s.crafted && !s.desecrated && !s.fm_veiled && meta.ilvl >= 80 && meta.sockets >= 2;
        let socks = meta.sockets.clamp(1, 2);
        let alt_sk = if socks >= 2 { 1 } else { 2 };
        let m = s.minion_skills.min(2);
        let mk = |sk: u8, min_lvl: u8| StratumKey {
            sockets: sk,
            minion_skills: min_lvl,
            ..Default::default()
        };
        let eval_for_m = |min_lvl: u8| -> Option<(f64, f64)> {
            let direct = mk(socks, min_lvl);
            if self.strata.get(&direct).is_some_and(|v| v.len() >= 3) {
                return self.eval_in_stratum(direct, s.proj_es, s.eff_res);
            }
            // Empirical cross-socket ratio from populated sibling strata (`n >= 3`) when
            // `mk(alt_sk, min_lvl)` is populated; otherwise return `None` (GBDT fallback).
            let alt = mk(alt_sk, min_lvl);
            if self.strata.get(&alt).is_some_and(|v| v.len() >= 3)
                && let Some(ratio) = self
                    .empirical_stratum_ratio(mk(socks, 0), mk(alt_sk, 0))
                    .or_else(|| self.empirical_stratum_ratio(mk(socks, 2), mk(alt_sk, 2)))
                && let Some((f, v)) = self.eval_in_stratum(alt, s.proj_es, s.eff_res)
            {
                return Some((f * ratio, v * ratio));
            }
            None
        };

        let direct_m_populated = self.strata.get(&mk(socks, m)).is_some_and(|v| v.len() >= 3);
        let pair_opt = if m == 0 {
            eval_for_m(0)
        } else if direct_m_populated {
            // Direct `+m` stratum is populated: respect its OOD guard (`None` -> GBDT fallback)
            // instead of bypassing OOD via `eval_for_m(0) * ratio`!
            eval_for_m(m)
        } else {
            // Unpopulated `+1`/`+2` stratum (<3 live comps): use empirical cross-tier ratio from
            // populated strata (`n >= 3`), otherwise return `None` so `SurfaceWithGbdtFallback`
            // delegates cleanly to GBDT — NEVER invent hardcoded ratios!
            eval_for_m(m).or_else(|| {
                let ratio = self
                    .empirical_stratum_ratio(mk(socks, m), mk(socks, 0))
                    .or_else(|| self.empirical_stratum_ratio(mk(alt_sk, m), mk(alt_sk, 0)))?;
                eval_for_m(0).map(|(f, v)| (f * ratio, v * ratio))
            })
        };

        let (mut q_fast, mut q_fair) = match pair_opt {
            Some(pair) => pair,
            None if m == 0 && is_clean_2s_base && self.clean_base_floor_div > 0.0 => (
                self.clean_base_floor_div * 0.85,
                self.clean_base_floor_div,
            ),
            None => return None,
        };

        if is_clean_2s_base && self.clean_base_floor_div > 0.0 {
            q_fair = q_fair.max(self.clean_base_floor_div);
            q_fast = q_fast.max(self.clean_base_floor_div * 0.85);
        }

        Some((round_surface_div(q_fast), round_surface_div(q_fair)))
    }

    fn eval_focus_state_opt(&self, s: ExtractedStateStats) -> Option<(f64, f64)> {
        let mk = |m: u8, sp: u8| StratumKey {
            minion_skills: m,
            spell_skills: sp,
            ..Default::default()
        };
        let direct = mk(s.minion_skills, s.spell_skills);
        // Endgame Pure-ES Foci (e.g. 522 ES 3x-T1 Sacred Focus) sit on a steep cliff above
        // 400..470 ES 1c cheap-end samples; if the cached Pure-ES stratum has no comps within
        // 30 ES of `s.proj_es`, signal None so HybridValuator falls back to GBDT rather than
        // extrapolating 1c vendor-trash comps!
        if s.minion_skills == 0
            && s.spell_skills == 0
            && let Some(pts) = self.strata.get(&direct)
        {
            let max_es = pts.last().map(|p| p.proj_es).unwrap_or(0.0);
            if s.proj_es > max_es + 30.0 {
                return None;
            }
        }
        let res = if self.strata.get(&direct).is_some_and(|v| v.len() >= 4) {
            self.eval_in_stratum(direct, s.proj_es, s.eff_res)
        } else if s.minion_skills >= 2 {
            let ref_k = if self.strata.get(&mk(1, s.spell_skills)).is_some_and(|v| v.len() >= 3) {
                mk(1, s.spell_skills)
            } else {
                mk(1, 0)
            };
            let ratio = self.empirical_stratum_ratio(direct, ref_k)?;
            self.eval_in_stratum(ref_k, s.proj_es, s.eff_res)
                .map(|(f, m)| (f * ratio, m * ratio))
        } else if s.spell_skills >= 2 {
            let ref_k = if self.strata.get(&mk(s.minion_skills, 1)).is_some_and(|v| v.len() >= 3) {
                mk(s.minion_skills, 1)
            } else {
                mk(0, 1)
            };
            let ratio = self.empirical_stratum_ratio(direct, ref_k)?;
            self.eval_in_stratum(ref_k, s.proj_es, s.eff_res)
                .map(|(f, m)| (f * ratio, m * ratio))
        } else if s.minion_skills >= 1 && s.spell_skills >= 1 {
            match (
                self.eval_in_stratum(mk(1, 0), s.proj_es, s.eff_res),
                self.eval_in_stratum(mk(0, 1), s.proj_es, s.eff_res),
            ) {
                (Some(a), Some(b)) => Some((a.0.max(b.0), a.1.max(b.1))),
                (Some(a), None) => Some(a),
                (None, Some(b)) => Some(b),
                (None, None) => None,
            }
        } else if let Some(v) = self.eval_in_stratum(direct, s.proj_es, s.eff_res) {
            Some(v)
        } else {
            self.eval_in_stratum(mk(0, 0), s.proj_es, s.eff_res)
        };

        res.map(|(q_fast, q_fair)| (round_surface_div(q_fast), round_surface_div(q_fair)))
    }

    fn eval_body_state_opt(&self, s: ExtractedStateStats, meta: &ItemMeta) -> Option<(f64, f64)> {
        let socks = meta.sockets.clamp(2, 3);
        let b_tier = body_base_tier_from_meta(meta);
        let alt_bt = if b_tier >= 2 { 1 } else { 2 };
        let alt_sk = if socks >= 3 { 2 } else { 3 };
        let is_clean_3s_base = !s.fractured
            && !s.crafted
            && !s.desecrated
            && !s.fm_veiled
            && meta.ilvl >= 79
            && meta.sockets >= 3
            && meta.actual_quality >= 25
            && b_tier >= 2;
        let mk = |sk: u8, bt: u8, st_tier: u8| StratumKey {
            sockets: sk,
            spirit_tier: st_tier,
            base_tier: bt,
            ..Default::default()
        };
        let eval_for_sp = |st_tier: u8| -> Option<(f64, f64)> {
            let direct = mk(socks, b_tier, st_tier);
            if self.strata.get(&direct).is_some_and(|v| v.len() >= 3) {
                return self.eval_in_stratum(direct, s.proj_es, s.eff_res);
            }
            // Prefer empirical cross-stratum ratios derived from populated sibling strata (`n >= 3`)
            // before falling back to `None` (`SurfaceWithGbdtFallback`) on sparse/unpopulated strata!
            let alt_bt_k = mk(socks, alt_bt, st_tier);
            if self.strata.get(&alt_bt_k).is_some_and(|v| v.len() >= 3)
                && let Some(ratio) = self
                    .empirical_stratum_ratio(mk(alt_sk, b_tier, st_tier), mk(alt_sk, alt_bt, st_tier))
                    .or_else(|| self.empirical_stratum_ratio(mk(alt_sk, b_tier, 0), mk(alt_sk, alt_bt, 0)))
                && let Some((f, m)) = self.eval_in_stratum(alt_bt_k, s.proj_es, s.eff_res)
            {
                return Some((f * ratio, m * ratio));
            }
            let alt_sk_k = mk(alt_sk, b_tier, st_tier);
            if self.strata.get(&alt_sk_k).is_some_and(|v| v.len() >= 3)
                && let Some(ratio) = self
                    .empirical_stratum_ratio(mk(socks, alt_bt, st_tier), mk(alt_sk, alt_bt, st_tier))
                    .or_else(|| self.empirical_stratum_ratio(mk(socks, b_tier, 0), mk(alt_sk, b_tier, 0)))
                && let Some((f, m)) = self.eval_in_stratum(alt_sk_k, s.proj_es, s.eff_res)
            {
                return Some((f * ratio, m * ratio));
            }
            // Sparse (<3 point) stratum with no empirical cross-stratum ratio -> return `None`
            // so `SurfaceWithGbdtFallback` delegates to the trained GBDT rather than inventing static ratios!
            None
        };

        let direct_sp_populated = self
            .strata
            .get(&mk(socks, b_tier, s.spirit_tier))
            .is_some_and(|v| v.len() >= 3);
        let pair_opt = if direct_sp_populated {
            // Direct `(sockets, base_tier, spirit_tier)` stratum is populated: respect its OOD
            // guard (`None` -> GBDT fallback) instead of bypassing OOD into a sibling Spirit tier!
            eval_for_sp(s.spirit_tier)
        } else if s.spirit_tier == 2 {
            eval_for_sp(2).or_else(|| {
                let ratio = self.empirical_stratum_ratio(mk(socks, b_tier, 2), mk(socks, b_tier, 1))
                    .or_else(|| self.empirical_stratum_ratio(mk(socks, b_tier, 2), mk(socks, b_tier, 0)))?;
                eval_for_sp(1)
                    .or_else(|| eval_for_sp(0))
                    .map(|(f, m)| (f * ratio, m * ratio))
            })
        } else if s.spirit_tier == 1 {
            eval_for_sp(1)
                .or_else(|| {
                    let ratio = self.empirical_stratum_ratio(mk(socks, b_tier, 1), mk(socks, b_tier, 2))?;
                    eval_for_sp(2).map(|(f, m)| (f * ratio, m * ratio))
                })
                .or_else(|| eval_for_sp(0))
        } else {
            eval_for_sp(0)
        };

        let mut pair = match pair_opt {
            Some(p) => p,
            None if s.spirit_tier == 0 && is_clean_3s_base && self.clean_base_floor_div > 0.0 => (
                self.clean_base_floor_div * 0.85,
                self.clean_base_floor_div,
            ),
            None => return None,
        };

        if is_clean_3s_base && self.clean_base_floor_div > 0.0 {
            pair.1 = pair.1.max(self.clean_base_floor_div);
            pair.0 = pair.0.max(self.clean_base_floor_div * 0.85);
        }

        Some((round_surface_div(pair.0), round_surface_div(pair.1)))
    }

    fn eval_sceptre_state_opt(&self, s: ExtractedStateStats, meta: &ItemMeta) -> Option<(f64, f64)> {
        let bt = meta.sceptre_base_tier;
        let mk = |t: u8, m: u8| StratumKey {
            minion_skills: m,
            base_tier: t,
            ..Default::default()
        };
        let m = s.minion_skills.min(4);
        // Strictly stay inside the Sceptre's own implicit-skill base tier (`2` = Rattling,
        // `1` = Omen/Stoic/Clasped, `0` = Off-Meta) so 15d+ Rattling Sceptres NEVER blend with
        // 1d non-Rattling comps (and off-meta Sceptres NEVER inherit Rattling prices!).
        // Also guard against evaluating high-Spirit Sceptres (>= 145 Spirit) against a truncated
        // 100-120 Spirit stratum (`max_sp < proj - 30`) -> return None (fallback to GBDT).
        if s.proj_es >= 145.0
            && let Some(pts) = self.strata.get(&mk(bt, m))
        {
            let max_sp = pts.last().map(|p| p.proj_es).unwrap_or(0.0);
            if s.proj_es > max_sp + 30.0 {
                return None;
            }
        }
        self.eval_in_stratum(mk(bt, m), s.proj_es, s.eff_res)
            .or_else(|| {
                if m >= 4 {
                    let ratio = self.empirical_stratum_ratio(mk(bt, 4), mk(bt, 3))?;
                    self.eval_in_stratum(mk(bt, 3), s.proj_es, s.eff_res)
                        .map(|(f, v)| (f * ratio, v * ratio))
                } else if m == 3 {
                    let ratio = self.empirical_stratum_ratio(mk(bt, 3), mk(bt, 4))?;
                    self.eval_in_stratum(mk(bt, 4), s.proj_es, s.eff_res)
                        .map(|(f, v)| (f * ratio, v * ratio))
                } else {
                    self.eval_in_stratum(mk(bt, 0), s.proj_es, s.eff_res)
                }
            })
            .map(|(f, v)| (round_surface_div(f), round_surface_div(v)))
    }

    fn eval_ring_state_opt(&self, s: ExtractedStateStats, meta: &ItemMeta) -> Option<(f64, f64)> {
        let bt = ring_base_tier_from_meta(meta);
        let is_minion = u8::from(s.minion_score >= 30.0);
        let mk = |t: u8, m: u8| StratumKey {
            base_tier: t,
            minion_skills: m,
            ..Default::default()
        };
        // Endgame Rings (50% Catalyst Breach Rings, Triple-T1-Attack Rings, or Double-T1-Rarity +
        // Chaos + Res Rings) sit far above cheap `price: asc` resist-floor samples; if the item
        // carries high Catalyst quality or exceeds the stratum's observed score ceiling, signal
        // None so HybridValuator falls back to the 590+ comp HIGH-confidence Ring GBDT!
        if meta.actual_quality >= 35 {
            return None;
        }
        // Minion Rings (Minion Crit Chance/Dmg, Minion All Ele Res, Minion Max Life) MUST ONLY
        // price against populated Minion Ring strata (`n >= 3`) — NEVER against generic 5c resist rings!
        if is_minion == 1 {
            let m_key = [mk(bt, 1), mk(0, 1)]
                .into_iter()
                .find(|k| self.strata.get(k).is_some_and(|v| v.len() >= 3))?;
            if let Some(pts) = self.strata.get(&m_key) {
                let max_proj = pts.last().map(|p| p.proj_es).unwrap_or(0.0);
                let max_res = pts.iter().map(|p| p.eff_res).fold(0.0f64, f64::max);
                if s.proj_es > max_proj + 70.0 || s.eff_res > max_res + 65.0 {
                    return None;
                }
            }
            return self
                .eval_in_stratum(m_key, s.proj_es, s.eff_res)
                .map(|(f, v)| (round_surface_div(f), round_surface_div(v)));
        }

        let target_key = [mk(bt, 0), mk(0, 0), mk(2, 0)]
            .into_iter()
            .find(|k| self.strata.get(k).is_some_and(|v| !v.is_empty()));
        if let Some(tk) = target_key
            && let Some(pts) = self.strata.get(&tk)
        {
            let max_proj = pts.last().map(|p| p.proj_es).unwrap_or(0.0);
            let max_res = pts
                .iter()
                .map(|p| p.eff_res)
                .fold(0.0f64, f64::max);
            if s.proj_es > max_proj + 35.0 || s.eff_res > max_res + 25.0 {
                return None;
            }
            // High-Rarity + Chaos Res Gold/Rarity Rings cannot price off 0-rarity resist-only strata.
            if (s.rarity >= 28.0 && s.chaos_res >= 12.0) || s.rarity >= 34.0 {
                let hi_rarity_comps = pts
                    .iter()
                    .filter(|p| self.surface.listings[p.listing_idx].rarity >= 22.0)
                    .count();
                if hi_rarity_comps < 3 {
                    return None;
                }
            }
        }
        self.eval_in_stratum(mk(bt, 0), s.proj_es, s.eff_res)
            .or_else(|| self.eval_in_stratum(mk(0, 0), s.proj_es, s.eff_res))
            .or_else(|| {
                let ratio = self.empirical_stratum_ratio(mk(bt, 0), mk(2, 0))?;
                self.eval_in_stratum(mk(2, 0), s.proj_es, s.eff_res)
                    .map(|(f, v)| (f * ratio, v * ratio))
            })
            .map(|(f, v)| (round_surface_div(f), round_surface_div(v)))
    }

    fn eval_belt_state_opt(&self, s: ExtractedStateStats) -> Option<(f64, f64)> {
        let is_minion = u8::from(s.has_melee_splash || s.minion_score >= 25.0);
        let key = StratumKey {
            minion_skills: is_minion,
            ..Default::default()
        };
        let pts = self.strata.get(&key)?;
        // Minion Belts (Melee Splash / Minion Life / Minion AoE / Offering Duration) require a
        // populated Minion Belt stratum (`>= 3` comps); otherwise fall back cleanly to GBDT rather
        // than pricing off Life/Res or clean white bases!
        if is_minion == 1 && pts.len() < 3 {
            return None;
        }
        let max_proj = pts.last().map(|p| p.proj_es).unwrap_or(0.0);
        let max_res = pts.iter().map(|p| p.eff_res).fold(0.0f64, f64::max);
        if s.proj_es > max_proj + 45.0 || s.eff_res > max_res + 35.0 {
            return None;
        }
        self.eval_in_stratum(key, s.proj_es, s.eff_res)
            .map(|(f, v)| (round_surface_div(f), round_surface_div(v)))
    }

    fn eval_wand_state_opt(&self, s: ExtractedStateStats) -> Option<(f64, f64)> {
        let sp = s.spell_skills.min(5);
        let mk = |l: u8| StratumKey {
            spell_skills: l,
            ..Default::default()
        };
        self.eval_in_stratum(mk(sp), s.proj_es, s.eff_res)
            .or_else(|| {
                if sp >= 5 {
                    let ratio = self.empirical_stratum_ratio(mk(5), mk(4))?;
                    self.eval_in_stratum(mk(4), s.proj_es, s.eff_res)
                        .map(|(f, v)| (f * ratio, v * ratio))
                } else if sp == 4 {
                    let ratio = self.empirical_stratum_ratio(mk(4), mk(3))?;
                    self.eval_in_stratum(mk(3), s.proj_es, s.eff_res)
                        .map(|(f, v)| (f * ratio, v * ratio))
                } else {
                    self.eval_in_stratum(mk(0), s.proj_es, s.eff_res)
                }
            })
            .map(|(f, v)| (round_surface_div(f), round_surface_div(v)))
    }

    fn eval_quarterstaff_state_opt(&self, s: ExtractedStateStats, meta: &ItemMeta) -> Option<(f64, f64)> {
        let sk = meta.sockets.clamp(1, 3);
        let mk = |k: u8| StratumKey {
            sockets: k,
            ..Default::default()
        };
        self.eval_in_stratum(mk(sk), s.proj_es, s.eff_res)
            .or_else(|| self.eval_in_stratum(mk(2), s.proj_es, s.eff_res))
            .map(|(f, v)| (round_surface_div(f), round_surface_div(v)))
    }

    fn eval_bow_state_opt(&self, s: ExtractedStateStats, meta: &ItemMeta) -> Option<(f64, f64)> {
        let sk = meta.sockets.clamp(1, 2);
        let pb = if s.proj_skills >= 4 { 4 } else { 0 };
        let mk = |k: u8, p: u8| StratumKey {
            sockets: k,
            proj_skills: p,
            ..Default::default()
        };
        self.eval_in_stratum(mk(sk, pb), s.proj_es, s.eff_res)
            .or_else(|| self.eval_in_stratum(mk(2, pb), s.proj_es, s.eff_res))
            .or_else(|| self.eval_in_stratum(mk(2, 0), s.proj_es, s.eff_res))
            .map(|(f, v)| (round_surface_div(f), round_surface_div(v)))
    }

    fn eval_quiver_state_opt(&self, s: ExtractedStateStats) -> Option<(f64, f64)> {
        let p = s.proj_skills.min(2);
        let mk = |pr: u8| StratumKey {
            proj_skills: pr,
            ..Default::default()
        };
        self.eval_in_stratum(mk(p), s.proj_es, s.eff_res)
            .or_else(|| self.eval_in_stratum(mk(0), s.proj_es, s.eff_res))
            .map(|(f, v)| (round_surface_div(f), round_surface_div(v)))
    }

    fn eval_jewel_state_opt(&self, s: ExtractedStateStats, meta: &ItemMeta) -> Option<(f64, f64)> {
        let bt = jewel_base_tier_from_meta(meta);
        let mk = |t: u8| StratumKey {
            base_tier: t,
            ..Default::default()
        };
        self.eval_in_stratum(mk(bt), s.proj_es, s.eff_res)
            .or_else(|| self.eval_in_stratum(mk(0), s.proj_es, s.eff_res))
            .map(|(f, v)| (round_surface_div(f), round_surface_div(v)))
    }

    fn eval_amulet_state_opt(&self, s: ExtractedStateStats) -> Option<(f64, f64)> {
        let mk = |m: u8, sp: u8, me: u8, pr: u8| StratumKey {
            minion_skills: m,
            spell_skills: sp,
            melee_skills: me,
            proj_skills: pr,
            ..Default::default()
        };
        let mk0_rarity = StratumKey {
            base_tier: 1,
            ..Default::default()
        };
        let direct = mk(s.minion_skills, s.spell_skills, s.melee_skills, s.proj_skills);
        let max_skill = s
            .minion_skills
            .max(s.spell_skills)
            .max(s.melee_skills)
            .max(s.proj_skills);

        let eval_matching_plus3 = || -> Option<(f64, f64)> {
            let mut best: Option<(f64, f64)> = None;
            let candidates = [
                (s.minion_skills >= 3, mk(3, 0, 0, 0)),
                (s.spell_skills >= 3, mk(0, 3, 0, 0)),
                (s.melee_skills >= 3, mk(0, 0, 3, 0)),
                (s.proj_skills >= 3, mk(0, 0, 0, 3)),
            ];
            for (active, k3) in candidates {
                if active
                    && self.strata.get(&k3).is_some_and(|v| v.len() >= 3)
                    && let Some(v) = self.eval_in_stratum(k3, s.proj_es, s.eff_res)
                {
                    best = Some(match best {
                        Some((bf, bm)) if bm >= v.1 => (bf, bm),
                        _ => v,
                    });
                }
            }
            best
        };

        let (mut q_fast, mut q_fair) = if max_skill == 0 && s.rarity >= 30.0 {
            // High-Rarity 0-skill Amulet (e.g. Gold Amulet with Triple Rarity + Spirit + Chaos Res):
            // NEVER price against cheap `a_spirit45` 1-ex junk listings! Require populated
            // High-Rarity 0-skill comps (`n >= 3`), otherwise return `None` -> GBDT fallback.
            let pts = self.strata.get(&mk0_rarity).filter(|v| v.len() >= 3)?;
            let max_res = pts.iter().map(|p| p.eff_res).fold(0.0f64, f64::max);
            if s.eff_res > max_res + 40.0 {
                return None;
            }
            self.eval_in_stratum(mk0_rarity, s.proj_es, s.eff_res)?
        } else if max_skill == 0 {
            let pts = self.strata.get(&mk(0, 0, 0, 0)).filter(|v| v.len() >= 3)?;
            let max_res = pts.iter().map(|p| p.eff_res).fold(0.0f64, f64::max);
            if s.eff_res > max_res + 35.0 {
                return None;
            }
            self.eval_in_stratum(mk(0, 0, 0, 0), s.proj_es, s.eff_res)?
        } else if self.strata.get(&direct).is_some_and(|v| v.len() >= 3) {
            self.eval_in_stratum(direct, s.proj_es, s.eff_res)?
        } else if max_skill >= 3 {
            // Matching populated `+3` stratum only; never invent `2.50x` over 0-skill.
            eval_matching_plus3()?
        } else {
            // Unobserved `+1` or `+2` skill tier (<3 live comps): check empirical ratio if
            // populated, otherwise return `None` so `SurfaceWithGbdtFallback` delegates to GBDT
            // (zero hardcoded `0.35*m3`, `0.15*m3`, `1.35x`, `1.08x` blends!).
            let ratio = self.empirical_stratum_ratio(direct, mk(0, 0, 0, 0))?;
            self.eval_in_stratum(mk(0, 0, 0, 0), s.proj_es, s.eff_res)
                .map(|(f, m)| (f * ratio, m * ratio))?
        };

        // Monotonicity floor: a populated +Skill stratum never drops below the 0-skill floor at
        // the exact same Spirit & suffixes.
        if max_skill >= 1
            && self.strata.get(&mk(0, 0, 0, 0)).is_some_and(|v| v.len() >= 3)
            && let Some((f0, m0)) = self.eval_in_stratum(mk(0, 0, 0, 0), s.proj_es, s.eff_res)
            && q_fair < m0
        {
            q_fair = m0;
            q_fast = q_fast.max(f0);
        }

        Some((round_surface_div(q_fast), round_surface_div(q_fair)))
    }

    fn eval_two_hand_sword_state_opt(
        &self,
        s: ExtractedStateStats,
        meta: &ItemMeta,
    ) -> Option<(f64, f64)> {
        let socks = meta.sockets.clamp(1, 3);
        let sock_key = socks.clamp(2, 3);
        let skill_b = bucket_sword_skill(s.melee_skills);
        let mk = |sk: u8, sk_b: u8| StratumKey {
            sockets: sk,
            melee_skills: sk_b,
            ..Default::default()
        };
        let eval_at_sock = |sk: u8, sb: u8| -> Option<(f64, f64)> {
            let direct = mk(sk, sb);
            if self.strata.get(&direct).is_some_and(|v| v.len() >= 3) {
                return self.eval_in_stratum(direct, s.proj_es, s.eff_res);
            }
            // Empirical cross-skill ratio from populated sibling strata (`n >= 3`) only; never
            // invent static `1.20x/1.65x/0.85x/1.40x/0.65x/0.55x` multipliers.
            let ref_candidates: &[u8] = if sb >= 4 {
                &[3, 0]
            } else if sb == 3 {
                &[4, 0]
            } else {
                &[3, 4]
            };
            for &ref_sb in ref_candidates {
                if let Some(ratio) = self.empirical_stratum_ratio(direct, mk(sk, ref_sb))
                    && let Some((f, m)) = self.eval_in_stratum(mk(sk, ref_sb), s.proj_es, s.eff_res)
                {
                    return Some((f * ratio, m * ratio));
                }
            }
            None
        };

        let (mut q_fast, mut q_fair) = if let Some(v) = eval_at_sock(socks, skill_b) {
            v
        } else {
            // Empirical cross-socket ratio from populated sibling strata (`n >= 3`) only; never
            // invent static `1.35x/0.72x/0.50x` socket multipliers.
            let alt_sk = if socks >= 3 { 2 } else if socks == 2 { 3 } else { 2 };
            let ratio = self
                .empirical_stratum_ratio(mk(socks, skill_b), mk(alt_sk, skill_b))
                .or_else(|| self.empirical_stratum_ratio(mk(socks, 3), mk(alt_sk, 3)))
                .or_else(|| self.empirical_stratum_ratio(mk(socks, 0), mk(alt_sk, 0)))?;
            eval_at_sock(alt_sk, skill_b).map(|(f, m)| (f * ratio, m * ratio))?
        };

        // Monotonicity floor: a populated +3 Attack / +4-5 Melee stratum never drops below 0-skill
        // at the same pDPS & sockets.
        if skill_b >= 3
            && self.strata.get(&mk(sock_key, 0)).is_some_and(|v| v.len() >= 3)
            && let Some((f0, m0)) = self.eval_in_stratum(mk(sock_key, 0), s.proj_es, s.eff_res)
            && q_fair < m0
        {
            q_fair = m0;
            q_fast = q_fast.max(f0);
        }

        // Clean unfractured, uncrafted 2S+ i82+ high-pDPS base floor
        if !s.fractured
            && !s.crafted
            && !s.desecrated
            && !s.fm_veiled
            && meta.ilvl >= 82
            && socks >= 2
            && s.proj_es >= 680.0
            && self.clean_base_floor_div > 0.0
        {
            q_fair = q_fair.max(self.clean_base_floor_div);
            q_fast = q_fast.max(self.clean_base_floor_div * 0.85);
        }

        Some((round_surface_div(q_fast), round_surface_div(q_fair)))
    }

    fn eval_crossbow_state_opt(
        &self,
        s: ExtractedStateStats,
        meta: &ItemMeta,
    ) -> Option<(f64, f64)> {
        let socks = meta.sockets.clamp(1, 2);
        let proj_b = bucket_xbow_proj(s.proj_skills);
        let mk = |sk: u8, pb: u8, gr: bool| StratumKey {
            sockets: sk,
            proj_skills: pb,
            has_grenade: gr,
            ..Default::default()
        };

        let eval_proj = |sk: u8, pb: u8, gr: bool| -> Option<(f64, f64)> {
            let direct = mk(sk, pb, gr);
            if self.strata.get(&direct).is_some_and(|v| v.len() >= 3) {
                return self.eval_in_stratum(direct, s.proj_es, s.eff_res);
            }
            if gr {
                // Grenade suffix weight is already reflected in `s.eff_res` via `stratum_res_slope`;
                // when `has_grenade=true` has <3 comps, evaluate in the same `(sk, pb, false)`
                // stratum with empirical ratio (or `1.0` if unpopulated) — zero invented `1.35x`!
                let base_k = mk(sk, pb, false);
                if self.strata.get(&base_k).is_some_and(|v| v.len() >= 3) {
                    let ratio = self.empirical_stratum_ratio(direct, base_k).unwrap_or(1.0);
                    return self
                        .eval_in_stratum(base_k, s.proj_es, s.eff_res)
                        .map(|(f, m)| (f * ratio, m * ratio));
                }
                None
            } else {
                let gr_k = mk(sk, pb, true);
                let ratio = self.empirical_stratum_ratio(direct, gr_k)?;
                self.eval_in_stratum(gr_k, s.proj_es, s.eff_res)
                    .map(|(f, m)| (f * ratio, m * ratio))
            }
        };

        let eval_at_sock = |sk: u8| -> Option<(f64, f64)> {
            // Exact live comps for `proj_b` (`0`, `3`, `5`) or empirical cross-tier ratio from
            // populated strata (`n >= 3`). Unobserved `+3/+4 Proj` returns `None` (GBDT fallback)
            // — NEVER invent `0.60*m0 + 0.40*m5`, `1.85x`, `1.25x`, or `0.45x`!
            eval_proj(sk, proj_b, s.has_grenade).or_else(|| {
                let ref_pb = if proj_b >= 5 { 0 } else if proj_b == 0 { 5 } else { 0 };
                let ratio = self.empirical_stratum_ratio(
                    mk(sk, proj_b, s.has_grenade),
                    mk(sk, ref_pb, s.has_grenade),
                )?;
                eval_proj(sk, ref_pb, s.has_grenade).map(|(f, m)| (f * ratio, m * ratio))
            })
        };

        let (mut q_fast, mut q_fair) = if let Some(v) = eval_at_sock(socks) {
            v
        } else {
            let alt_sk = if socks >= 2 { 1 } else { 2 };
            let ratio = self
                .empirical_stratum_ratio(mk(socks, proj_b, false), mk(alt_sk, proj_b, false))
                .or_else(|| self.empirical_stratum_ratio(mk(socks, 0, false), mk(alt_sk, 0, false)))?;
            eval_at_sock(alt_sk).map(|(f, m)| (f * ratio, m * ratio))?
        };

        // Monotonicity floor: a populated +5 Proj stratum never drops below 0-Proj at same DPS.
        if proj_b >= 5
            && self.strata.get(&mk(socks.max(2), 0, false)).is_some_and(|v| v.len() >= 3)
            && let Some((f0, m0)) = eval_proj(socks.max(2), 0, false)
            && q_fair < m0
        {
            q_fair = m0;
            q_fast = q_fast.max(f0);
        }

        // Monotonicity floor: Grenade-modded +5 Proj never drops below non-Grenade +5 Proj.
        if s.has_grenade
            && self
                .strata
                .get(&mk(socks.max(2), proj_b, false))
                .is_some_and(|v| v.len() >= 3)
            && let Some((fn_g, mn_g)) =
                self.eval_in_stratum(mk(socks.max(2), proj_b, false), s.proj_es, s.eff_res)
            && q_fair < mn_g
        {
            q_fair = mn_g;
            q_fast = q_fast.max(fn_g);
        }

        Some((round_surface_div(q_fast), round_surface_div(q_fair)))
    }

    /// Return the top `limit` closest live Trade2 listings matching `st`.
    pub fn matching_comps(
        &self,
        st: &CraftState,
        meta: &ItemMeta,
        limit: usize,
    ) -> Vec<SurfaceCompMatch> {
        if limit == 0 || !self.covers_item(meta) {
            return Vec::new();
        }
        let s = Self::extract_state_stats(st, meta);

        let key = match self.slot_id {
            SLOT_BOOTS => {
                let socks = meta.sockets.min(2);
                if s.ms_tier == 0 {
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
                        .map(|l| listing_to_comp_match(l, SLOT_BOOTS))
                        .collect();
                }
                let direct = StratumKey {
                    sockets: socks,
                    ms_tier: s.ms_tier,
                    has_horror: s.has_horror,
                    ..Default::default()
                };
                if self.strata.get(&direct).is_some_and(|v| v.len() >= 2) {
                    direct
                } else {
                    StratumKey {
                        has_horror: true,
                        ..direct
                    }
                }
            }
            SLOT_GLOVES => {
                let socks = meta.sockets.clamp(1, 2);
                let direct = StratumKey {
                    sockets: socks,
                    has_horror: s.has_horror,
                    ..Default::default()
                };
                if socks == 1 {
                    let k1_nh = StratumKey {
                        sockets: 1,
                        has_horror: false,
                        ..Default::default()
                    };
                    let k2_nh = StratumKey {
                        sockets: 2,
                        has_horror: false,
                        ..Default::default()
                    };
                    // 1S Gloves stay on 1S (or 2S non-Horror) comps — NEVER 2S Horror!
                    [direct, k1_nh, k2_nh]
                        .into_iter()
                        .find(|k| self.strata.get(k).is_some_and(|v| v.len() >= 2))
                        .unwrap_or(k1_nh)
                } else if self.strata.get(&direct).is_some_and(|v| v.len() >= 2) {
                    direct
                } else {
                    StratumKey {
                        sockets: 2,
                        has_horror: true,
                        ..Default::default()
                    }
                }
            }
            SLOT_HELMET => {
                let socks = meta.sockets.clamp(1, 2);
                let alt_sk = if socks >= 2 { 1 } else { 2 };
                let mk = |sk: u8, m: u8| StratumKey {
                    sockets: sk,
                    minion_skills: m,
                    ..Default::default()
                };
                let direct = mk(socks, s.minion_skills);
                if self.strata.get(&direct).is_some_and(|v| !v.is_empty()) {
                    direct
                } else if self.strata.get(&mk(alt_sk, s.minion_skills)).is_some_and(|v| !v.is_empty()) {
                    mk(alt_sk, s.minion_skills)
                } else if s.minion_skills >= 2
                    && self.strata.get(&mk(socks, 2)).is_some_and(|v| !v.is_empty())
                {
                    mk(socks, 2)
                } else if self.strata.get(&mk(socks, 0)).is_some_and(|v| !v.is_empty()) {
                    mk(socks, 0)
                } else {
                    mk(alt_sk, 0)
                }
            }
            SLOT_FOCUS => {
                let mk = |m: u8, sp: u8| StratumKey {
                    minion_skills: m,
                    spell_skills: sp,
                    ..Default::default()
                };
                let direct = mk(s.minion_skills, s.spell_skills);
                if self.strata.get(&direct).is_some_and(|v| v.len() >= 2) {
                    direct
                } else if s.minion_skills >= 1 && self.strata.get(&mk(1, 0)).is_some_and(|v| !v.is_empty()) {
                    mk(1, 0)
                } else if s.spell_skills >= 1 && self.strata.get(&mk(0, 1)).is_some_and(|v| !v.is_empty()) {
                    mk(0, 1)
                } else {
                    mk(0, 0)
                }
            }
            SLOT_BODY => {
                let socks = meta.sockets.clamp(2, 3);
                let bt = body_base_tier_from_meta(meta);
                let alt_bt = if bt >= 2 { 1 } else { 2 };
                let mk = |sk: u8, b: u8, sp: u8| StratumKey {
                    sockets: sk,
                    base_tier: b,
                    spirit_tier: sp,
                    ..Default::default()
                };
                [
                    mk(socks, bt, s.spirit_tier),
                    mk(socks, bt, 0),
                    mk(socks, alt_bt, s.spirit_tier),
                    mk(socks, alt_bt, 0),
                    mk(3, 2, 0),
                    mk(2, 2, 0),
                ]
                .into_iter()
                .find(|k| self.strata.get(k).is_some_and(|v| !v.is_empty()))
                .unwrap_or_default()
            }
            SLOT_AMULET => {
                let mk = |m: u8, sp: u8, me: u8, pr: u8, bt: u8| StratumKey {
                    minion_skills: m,
                    spell_skills: sp,
                    melee_skills: me,
                    proj_skills: pr,
                    base_tier: bt,
                    ..Default::default()
                };
                let max_sk = s
                    .minion_skills
                    .max(s.spell_skills)
                    .max(s.melee_skills)
                    .max(s.proj_skills);
                let bt0 = if max_sk == 0 && s.rarity >= 30.0 { 1 } else { 0 };
                let direct = mk(s.minion_skills, s.spell_skills, s.melee_skills, s.proj_skills, bt0);
                if self.strata.get(&direct).is_some_and(|v| !v.is_empty()) {
                    direct
                } else if max_sk == 0 && bt0 == 1 {
                    // Don't show 1-ex `a_spirit45` junk as matching comps for a High-Rarity Amulet
                    return Vec::new();
                } else if s.minion_skills >= 3
                    && self.strata.get(&mk(3, 0, 0, 0, 0)).is_some_and(|v| !v.is_empty())
                {
                    mk(3, 0, 0, 0, 0)
                } else if s.spell_skills >= 3
                    && self.strata.get(&mk(0, 3, 0, 0, 0)).is_some_and(|v| !v.is_empty())
                {
                    mk(0, 3, 0, 0, 0)
                } else if s.melee_skills >= 3
                    && self.strata.get(&mk(0, 0, 3, 0, 0)).is_some_and(|v| !v.is_empty())
                {
                    mk(0, 0, 3, 0, 0)
                } else if s.proj_skills >= 3
                    && self.strata.get(&mk(0, 0, 0, 3, 0)).is_some_and(|v| !v.is_empty())
                {
                    mk(0, 0, 0, 3, 0)
                } else {
                    mk(0, 0, 0, 0, 0)
                }
            }
            SLOT_TWO_HAND_SWORD => {
                let socks = meta.sockets.clamp(2, 3);
                let sb = bucket_sword_skill(s.melee_skills);
                let mk = |sk: u8, b: u8| StratumKey {
                    sockets: sk,
                    melee_skills: b,
                    ..Default::default()
                };
                let direct = mk(socks, sb);
                if self.strata.get(&direct).is_some_and(|v| !v.is_empty()) {
                    direct
                } else if self.strata.get(&mk(2, sb)).is_some_and(|v| !v.is_empty()) {
                    mk(2, sb)
                } else if sb >= 3 && self.strata.get(&mk(2, 3)).is_some_and(|v| !v.is_empty()) {
                    mk(2, 3)
                } else if sb >= 3 && self.strata.get(&mk(2, 4)).is_some_and(|v| !v.is_empty()) {
                    mk(2, 4)
                } else {
                    mk(2, 0)
                }
            }
            SLOT_CROSSBOW => {
                let socks = meta.sockets.clamp(1, 2);
                let pb = bucket_xbow_proj(s.proj_skills);
                let mk = |sk: u8, b: u8, gr: bool| StratumKey {
                    sockets: sk,
                    proj_skills: b,
                    has_grenade: gr,
                    ..Default::default()
                };
                let direct = mk(socks, pb, s.has_grenade);
                if self.strata.get(&direct).is_some_and(|v| !v.is_empty()) {
                    direct
                } else if self.strata.get(&mk(socks, pb, false)).is_some_and(|v| !v.is_empty()) {
                    mk(socks, pb, false)
                } else if self.strata.get(&mk(2, pb, false)).is_some_and(|v| !v.is_empty()) {
                    mk(2, pb, false)
                } else {
                    mk(2, 0, false)
                }
            }
            SLOT_SCEPTRE => {
                let bt = meta.sceptre_base_tier;
                let mk = |t: u8, m: u8| StratumKey {
                    minion_skills: m,
                    base_tier: t,
                    ..Default::default()
                };
                let m = s.minion_skills.min(4);
                [mk(bt, m), mk(bt, 4), mk(bt, 3), mk(bt, 0)]
                    .into_iter()
                    .find(|k| self.strata.get(k).is_some_and(|v| !v.is_empty()))
                    .unwrap_or_else(|| mk(bt, m))
            }
            SLOT_RING => {
                let bt = ring_base_tier_from_meta(meta);
                let is_m = u8::from(s.minion_score >= 30.0);
                let mk = |t: u8, m: u8| StratumKey {
                    base_tier: t,
                    minion_skills: m,
                    ..Default::default()
                };
                if is_m == 1 {
                    match [mk(bt, 1), mk(0, 1)]
                        .into_iter()
                        .find(|k| self.strata.get(k).is_some_and(|v| !v.is_empty()))
                    {
                        Some(k) => k,
                        None => return Vec::new(),
                    }
                } else {
                    [mk(bt, 0), mk(0, 0), mk(2, 0)]
                        .into_iter()
                        .find(|k| self.strata.get(k).is_some_and(|v| !v.is_empty()))
                        .unwrap_or_default()
                }
            }
            SLOT_BELT => {
                let is_m = u8::from(s.has_melee_splash || s.minion_score >= 25.0);
                let k = StratumKey {
                    minion_skills: is_m,
                    ..Default::default()
                };
                if is_m == 1 && !self.strata.get(&k).is_some_and(|v| !v.is_empty()) {
                    return Vec::new();
                }
                k
            }
            SLOT_WAND => {
                let mk = |sp: u8| StratumKey { spell_skills: sp, ..Default::default() };
                [mk(s.spell_skills.min(5)), mk(4), mk(3), mk(0)]
                    .into_iter()
                    .find(|k| self.strata.get(k).is_some_and(|v| !v.is_empty()))
                    .unwrap_or_default()
            }
            SLOT_QUARTERSTAFF => {
                let mk = |sk: u8| StratumKey { sockets: sk, ..Default::default() };
                [mk(meta.sockets.clamp(1, 3)), mk(2), mk(1)]
                    .into_iter()
                    .find(|k| self.strata.get(k).is_some_and(|v| !v.is_empty()))
                    .unwrap_or_default()
            }
            SLOT_BOW => {
                let sk = meta.sockets.clamp(1, 2);
                let pb = if s.proj_skills >= 4 { 4 } else { 0 };
                let mk = |k: u8, p: u8| StratumKey { sockets: k, proj_skills: p, ..Default::default() };
                [mk(sk, pb), mk(2, pb), mk(2, 0)]
                    .into_iter()
                    .find(|k| self.strata.get(k).is_some_and(|v| !v.is_empty()))
                    .unwrap_or_default()
            }
            SLOT_QUIVER => {
                let mk = |p: u8| StratumKey { proj_skills: p, ..Default::default() };
                [mk(s.proj_skills.min(2)), mk(2), mk(1), mk(0)]
                    .into_iter()
                    .find(|k| self.strata.get(k).is_some_and(|v| !v.is_empty()))
                    .unwrap_or_default()
            }
            SLOT_JEWEL => {
                let bt = jewel_base_tier_from_meta(meta);
                let mk = |t: u8| StratumKey { base_tier: t, ..Default::default() };
                [mk(bt), mk(0)]
                    .into_iter()
                    .find(|k| self.strata.get(k).is_some_and(|v| !v.is_empty()))
                    .unwrap_or_default()
            }
            _ => return Vec::new(),
        };

        let Some(pts) = self.strata.get(&key) else {
            return Vec::new();
        };

        let (es_bw, res_bw, res_w) = match self.slot_id {
            SLOT_FOCUS => (26.0, 24.0, 0.90),
            SLOT_HELMET => (28.0, 30.0, 0.65),
            SLOT_AMULET => (10.0, 34.0, 0.60),
            SLOT_SCEPTRE => (12.0, 26.0, 0.80),
            SLOT_TWO_HAND_SWORD | SLOT_CROSSBOW => (55.0, 45.0, 0.50),
            _ => (25.0, 45.0, 0.35),
        };

        // Rank by closeness in (proj_es, eff_res)
        let mut scored: Vec<(f64, &SurfaceListing)> = pts
            .iter()
            .map(|p| {
                let l = &self.surface.listings[p.listing_idx];
                let d_es = (p.proj_es - s.proj_es) / es_bw;
                let d_res = (p.eff_res - s.eff_res) / res_bw;
                let dist = d_es * d_es + res_w * d_res * d_res;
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
            .map(|l| listing_to_comp_match(l, self.slot_id))
            .collect()
    }
}

impl LeafValuator for LiveSurfaceValuator {
    fn eval_state_checked(&self, st: &CraftState, meta: &ItemMeta) -> Option<(f64, f64)> {
        if st.is_chaos_cont() || meta.slot_id != self.slot_id {
            return Some((0.0, 0.0));
        }
        let s = Self::extract_state_stats(st, meta);
        match self.slot_id {
            SLOT_BOOTS => Some(self.eval_boots_state(s, st, meta)),
            SLOT_GLOVES => self.eval_gloves_state_opt(s, meta),
            SLOT_HELMET => self.eval_helmet_state_opt(s, meta),
            SLOT_FOCUS => self.eval_focus_state_opt(s),
            SLOT_BODY => self.eval_body_state_opt(s, meta),
            SLOT_AMULET => self.eval_amulet_state_opt(s),
            SLOT_TWO_HAND_SWORD => self.eval_two_hand_sword_state_opt(s, meta),
            SLOT_CROSSBOW => self.eval_crossbow_state_opt(s, meta),
            SLOT_SCEPTRE => self.eval_sceptre_state_opt(s, meta),
            SLOT_RING => self.eval_ring_state_opt(s, meta),
            SLOT_BELT => self.eval_belt_state_opt(s),
            SLOT_WAND => self.eval_wand_state_opt(s),
            SLOT_QUARTERSTAFF => self.eval_quarterstaff_state_opt(s, meta),
            SLOT_BOW => self.eval_bow_state_opt(s, meta),
            SLOT_QUIVER => self.eval_quiver_state_opt(s),
            SLOT_JEWEL => self.eval_jewel_state_opt(s, meta),
            _ => None,
        }
    }

    fn eval_state(&self, st: &CraftState, meta: &ItemMeta) -> (f64, f64) {
        self.eval_state_checked(st, meta).unwrap_or((0.0, 0.0))
    }

    fn base_floor_d(&self, st: &CraftState, meta: &ItemMeta) -> f64 {
        let socks = meta.sockets.max(meta.actual_sockets);
        let q = meta.actual_quality.max(meta.quality);
        let live_floor = match meta.slot_id {
            SLOT_BODY => {
                // `b_3s_q25_base` queries 3S Q25+ i79+ top-tier pure-ES Body Armour exclusively —
                // NEVER leak that floor onto 2S bases or non-top-tier Mid-ES bases!
                if is_top_tier_base(meta) && socks >= 3 && q >= 25 && meta.ilvl >= 79 {
                    self.top_tier_clean_base_floor()
                } else {
                    0.0
                }
            }
            SLOT_BOOTS => {
                if socks >= 2 && meta.ilvl >= 82 {
                    self.clean_base_floor_div
                } else {
                    0.0
                }
            }
            SLOT_GLOVES | SLOT_HELMET => {
                if socks >= 2 && meta.ilvl >= 80 {
                    self.clean_base_floor_div
                } else {
                    0.0
                }
            }
            SLOT_TWO_HAND_SWORD | SLOT_CROSSBOW | SLOT_BOW | SLOT_QUARTERSTAFF => {
                if socks >= 2 && meta.ilvl >= 81 {
                    self.clean_base_floor_div
                } else {
                    0.0
                }
            }
            SLOT_RING => {
                if meta.is_breach_ring && meta.ilvl >= 82 {
                    self.clean_base_floor_div
                } else {
                    0.0
                }
            }
            SLOT_BELT | SLOT_QUIVER => {
                if meta.ilvl >= 82 {
                    self.clean_base_floor_div
                } else {
                    0.0
                }
            }
            SLOT_WAND => {
                if meta.ilvl >= 81 {
                    self.clean_base_floor_div
                } else {
                    0.0
                }
            }
            SLOT_SCEPTRE => {
                if meta.ilvl >= 78 {
                    self.sceptre_clean_base_floor(meta.sceptre_base_tier)
                } else {
                    0.0
                }
            }
            _ => self.clean_base_floor_div,
        };
        crafting_base_floor_d(st, meta, live_floor)
    }

    fn uses_flags_in_eval(&self) -> bool {
        true
    }

    fn label(&self) -> &str {
        "Live Trade2 Surface"
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use poe2_craft_solver::state::{FAM_HORROR, pack_mod};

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
            has_grenade: false,
            listed_es: proj_es,
            proj_es,
            ele_res: eff_res,
            chaos_res: 0.0,
            int_attr: 0.0,
            rarity: 0.0,
            minion_skills: 0,
            spell_skills: 0,
            melee_skills: 0,
            proj_skills: 0,
            cast_speed: 0.0,
            atk_speed: 0.0,
            es_recharge: 0.0,
            crit_score: 0.0,
            more_spell_dmg: 0.0,
            flat_atk_dmg: 0.0,
            spirit: 0.0,
            quality: 20,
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

    fn make_glove_listing(
        id: &str,
        sockets: u8,
        proj_es: f64,
        has_horror: bool,
        ele_res: f64,
        price_div: f64,
        source_query: &str,
    ) -> SurfaceListing {
        SurfaceListing {
            id: id.into(),
            name: format!("Glove {id}"),
            base_type: "Sirenscale Gloves".into(),
            ilvl: 81,
            sockets,
            ms: 0,
            has_horror,
            has_cbf: false,
            has_chill_imm: false,
            has_cb_imm: false,
            has_grenade: false,
            listed_es: proj_es,
            proj_es,
            ele_res,
            chaos_res: 0.0,
            int_attr: 0.0,
            rarity: 0.0,
            minion_skills: 0,
            spell_skills: 0,
            melee_skills: 0,
            proj_skills: 0,
            cast_speed: 0.0,
            atk_speed: 0.0,
            es_recharge: 0.0,
            crit_score: 0.0,
            more_spell_dmg: 0.0,
            flat_atk_dmg: 0.0,
            spirit: 0.0,
            quality: 20,
            eff_res_score: ele_res,
            fractured: false,
            crafted: has_horror,
            desecrated: false,
            corrupted: false,
            price_amount: price_div,
            price_currency: "divine".into(),
            price_div,
            price_label: format!("{price_div:.1}d"),
            indexed_utc: String::new(),
            key_stats: format!("{proj_es:.0} ES · {sockets}S"),
            source_query: source_query.into(),
        }
    }

    fn make_focus_listing(
        id: &str,
        minion_skills: u8,
        spell_skills: u8,
        proj_es: f64,
        ele_res: f64,
        es_recharge: f64,
        price_div: f64,
    ) -> SurfaceListing {
        let eff = compute_focus_suffix_score(
            minion_skills,
            ele_res,
            0.0,
            0.0,
            es_recharge,
            0.0,
            0.0,
            0.0,
        );
        SurfaceListing {
            id: id.into(),
            name: format!("Focus {id}"),
            base_type: "Sacred Focus".into(),
            ilvl: 82,
            sockets: 1,
            ms: 0,
            has_horror: false,
            has_cbf: false,
            has_chill_imm: false,
            has_cb_imm: false,
            has_grenade: false,
            listed_es: proj_es,
            proj_es,
            ele_res,
            chaos_res: 0.0,
            int_attr: 0.0,
            rarity: 0.0,
            minion_skills,
            spell_skills,
            melee_skills: 0,
            proj_skills: 0,
            cast_speed: 0.0,
            atk_speed: 0.0,
            es_recharge,
            crit_score: 0.0,
            more_spell_dmg: 0.0,
            flat_atk_dmg: 0.0,
            spirit: 0.0,
            quality: 20,
            eff_res_score: eff,
            fractured: false,
            crafted: false,
            desecrated: minion_skills > 0,
            corrupted: false,
            price_amount: price_div,
            price_currency: "divine".into(),
            price_div,
            price_label: format!("{price_div:.1}d"),
            indexed_utc: String::new(),
            key_stats: format!("{proj_es:.0} ES · +{minion_skills}M +{spell_skills}S"),
            source_query: "test_focus".into(),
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

    #[test]
    fn gloves_int_surface_stratifies_2s_1s_horror_and_clean_base_floor() {
        let listings = vec![
            // Clean 2S i80+ base floor (~0.5d)
            make_glove_listing("b1", 2, 88.0, false, 0.0, 0.45, "g2_i80_base_floor"),
            make_glove_listing("b2", 2, 88.0, false, 0.0, 0.50, "g2_i80_base_floor"),
            make_glove_listing("b3", 2, 88.0, false, 0.0, 0.55, "g2_i80_base_floor"),
            make_glove_listing("b4", 2, 88.0, false, 0.0, 0.60, "g2_i80_base_floor"),
            // 2S Horror ES 260..360 -> 25..60d (with snipe + troll outliers)
            make_glove_listing("h_snipe", 2, 310.0, true, 40.0, 1.0, "g2_horror_es240"),
            make_glove_listing("h1", 2, 260.0, true, 40.0, 25.0, "g2_horror_es240"),
            make_glove_listing("h2", 2, 295.0, true, 45.0, 34.0, "g2_horror_es240"),
            make_glove_listing("h3", 2, 315.0, true, 50.0, 40.0, "g2_horror_es240"),
            make_glove_listing("h4", 2, 340.0, true, 50.0, 50.0, "g2_horror_es240"),
            make_glove_listing("h5", 2, 365.0, true, 60.0, 62.0, "g2_horror_es240"),
            make_glove_listing("h_troll", 2, 310.0, true, 40.0, 450.0, "g2_horror_es240"),
            // 2S NO-Horror ES 220..300 -> 4..10d
            make_glove_listing("nh1", 2, 220.0, false, 40.0, 4.0, "g2_nohorror_es160"),
            make_glove_listing("nh2", 2, 255.0, false, 45.0, 6.0, "g2_nohorror_es160"),
            make_glove_listing("nh3", 2, 285.0, false, 50.0, 8.0, "g2_nohorror_es160"),
            make_glove_listing("nh4", 2, 305.0, false, 50.0, 10.0, "g2_nohorror_es160"),
            // 1S NO-Horror ES 200..280 -> 1..3d
            make_glove_listing("s1_1", 1, 200.0, false, 40.0, 1.0, "g1_nohorror_es160"),
            make_glove_listing("s1_2", 1, 230.0, false, 45.0, 1.5, "g1_nohorror_es160"),
            make_glove_listing("s1_3", 1, 260.0, false, 50.0, 2.2, "g1_nohorror_es160"),
            make_glove_listing("s1_4", 1, 285.0, false, 50.0, 3.0, "g1_nohorror_es160"),
        ];
        let val = LiveSurfaceValuator::from_listings("Gloves (INT)", listings);
        let meta_2s = ItemMeta {
            slot_id: SLOT_GLOVES,
            base_es: 54,
            ilvl: 81,
            sockets: 2,
            quality: 20,
            ..ItemMeta::default()
        };
        let meta_1s = ItemMeta {
            sockets: 1,
            ..meta_2s
        };
        let meta_str_gloves = ItemMeta {
            base_ar: 100,
            base_es: 0,
            ..meta_2s
        };
        assert!(val.covers_item(&meta_2s));
        assert!(val.covers_item(&meta_1s));
        assert!(!val.covers_item(&meta_str_gloves), "must not cover non-ES gloves");
        assert!(val.clean_base_floor_div() >= 0.40);

        let st_horror = CraftState::from_slice(&[
            pack_mod(0, FAM_FLAT_ES, 1, 65, 55, 0),
            pack_mod(0, FAM_PCT_ES, 1, 65, 95, 0),
            pack_mod(1, FAM_GOOD_RES_T1, 1, 65, 45, 0),
            pack_mod(1, FAM_HORROR, 1, 1, 60, FLG_CRAFTED),
        ]);
        let st_no_horror = CraftState::from_slice(&[
            pack_mod(0, FAM_FLAT_ES, 1, 65, 55, 0),
            pack_mod(0, FAM_PCT_ES, 1, 65, 95, 0),
            pack_mod(1, FAM_GOOD_RES_T1, 1, 65, 45, 0),
        ]);
        let (_, v_2s_horror) = val.eval_state(&st_horror, &meta_2s);
        let (_, v_2s_no_horror) = val.eval_state(&st_no_horror, &meta_2s);
        let (_, v_1s_no_horror) = val.eval_state(&st_no_horror, &meta_1s);

        // 54 + 55 = 109; Horror 2S: 109 * (1 + 0.95 + 0.56) * 1.20 = 328 ES (~38-52d)
        assert!(
            (32.0..=58.0).contains(&v_2s_horror),
            "2S Horror 328 ES Gloves should price 32-58d (resistant to 1d snipe & 450d troll), got {v_2s_horror}"
        );
        assert!(
            v_2s_horror > v_2s_no_horror * 2.0,
            "2S Horror ({v_2s_horror}d) must strongly exceed 2S NO-Horror ({v_2s_no_horror}d)"
        );
        assert!(
            v_2s_no_horror > v_1s_no_horror,
            "2S NO-Horror ({v_2s_no_horror}d) must exceed 1S NO-Horror ({v_1s_no_horror}d)"
        );
    }

    #[test]
    fn focus_surface_stratifies_minion_spell_noskill_and_prices_eagle_maelstrom_sorrow() {
        let listings = vec![
            // +1 Minion, 220..260 ES -> 3..5d (Maelstrom Pith band)
            make_focus_listing("m_lo1", 1, 0, 225.0, 35.0, 0.0, 3.0),
            make_focus_listing("m_lo2", 1, 0, 240.0, 50.0, 0.0, 3.5),
            make_focus_listing("m_lo3", 1, 0, 245.0, 55.0, 0.0, 4.0),
            make_focus_listing("m_lo4", 1, 0, 255.0, 60.0, 0.0, 5.0),
            // +1 Minion, 405..450 ES low-res (10-18d) vs high-res + ES Recharge (45-68d, Eagle Weaver band)
            make_focus_listing("m_hi_lo1", 1, 0, 420.0, 25.0, 0.0, 10.0),
            make_focus_listing("m_hi_lo2", 1, 0, 430.0, 35.0, 0.0, 12.0),
            make_focus_listing("m_hi_mid1", 1, 0, 420.0, 82.0, 0.0, 30.0),
            make_focus_listing("m_hi_mid2", 1, 0, 425.0, 80.0, 0.0, 32.0),
            make_focus_listing("m_hi_snipe", 1, 0, 420.0, 82.0, 26.0, 2.0), // snipe outlier!
            make_focus_listing("m_hi_g1", 1, 0, 418.0, 80.0, 24.0, 45.0),
            make_focus_listing("m_hi_g2", 1, 0, 425.0, 82.0, 26.0, 49.0),
            make_focus_listing("m_hi_g3", 1, 0, 435.0, 85.0, 25.0, 55.0),
            make_focus_listing("m_hi_g4", 1, 0, 445.0, 87.0, 25.0, 68.0),
            // +2 Spell, 260..360 ES
            make_focus_listing("sp1", 0, 2, 260.0, 40.0, 0.0, 12.0),
            make_focus_listing("sp2", 0, 2, 300.0, 50.0, 0.0, 18.0),
            make_focus_listing("sp3", 0, 2, 340.0, 60.0, 0.0, 26.0),
            make_focus_listing("sp4", 0, 2, 370.0, 70.0, 0.0, 35.0),
            // Pure ES (0 skill), 250..310 ES -> 0.5..1.2d (Sorrow Weaver band)
            make_focus_listing("n1", 0, 0, 250.0, 60.0, 0.0, 0.5),
            make_focus_listing("n2", 0, 0, 268.0, 68.0, 0.0, 0.8),
            make_focus_listing("n3", 0, 0, 275.0, 72.0, 0.0, 1.0),
            make_focus_listing("n4", 0, 0, 295.0, 75.0, 0.0, 1.2),
        ];
        let val = LiveSurfaceValuator::from_listings("Focus", listings);
        let meta_sacred = ItemMeta {
            slot_id: SLOT_FOCUS,
            base_es: 81,
            ilvl: 82,
            sockets: 1,
            quality: 20,
            ..ItemMeta::default()
        };
        let meta_tasalian = ItemMeta {
            base_es: 91,
            ..meta_sacred
        };
        let meta_druidic = ItemMeta {
            base_es: 62,
            ..meta_sacred
        };
        assert!(val.covers_item(&meta_sacred));
        assert!(!val.covers_item(&ItemMeta {
            slot_id: SLOT_BOOTS,
            sockets: 2,
            ..ItemMeta::default()
        }));

        // Eagle Weaver finished (420 ES, +1 Minion, 82% Res, T1 26% ES Recharge) -> ~40-55d
        let st_eagle_fin = CraftState::from_slice(&[
            pack_mod(0, FAM_FLAT_ES, 1, 78, 85, 0),
            pack_mod(0, FAM_PCT_ES, 1, 78, 93, 0),
            pack_mod(0, FAM_MINION, 1, 65, 1, 0),
            pack_mod(1, FAM_GOOD_RES_T1, 1, 75, 45, 0),
            pack_mod(1, FAM_GOOD_RES_T1, 2, 65, 37, 0),
            pack_mod(1, FAM_ES_RECHARGE, 1, 75, 26, 0),
        ]);
        // Eagle Weaver pre-Whittle (dead T5 30% Spell Crit instead of ES Recharge) -> lower than finished!
        let st_eagle_pre = CraftState::from_slice(&[
            pack_mod(0, FAM_FLAT_ES, 1, 78, 85, 0),
            pack_mod(0, FAM_PCT_ES, 1, 78, 93, 0),
            pack_mod(0, FAM_MINION, 1, 65, 1, 0),
            pack_mod(1, FAM_GOOD_RES_T1, 1, 75, 45, 0),
            pack_mod(1, FAM_GOOD_RES_T1, 2, 65, 37, 0),
            pack_mod(1, FAM_CRIT_CHANCE, 5, 11, 30, 0),
        ]);
        // Maelstrom Pith (242 ES, +1 Minion, 31 Fire, 26 Int, 20 Cast) -> ~3-6d
        let st_maelstrom = CraftState::from_slice(&[
            pack_mod(0, FAM_FLAT_ES, 2, 65, 80, 0),
            pack_mod(0, FAM_SPELL_DMG, 2, 65, 18, 0),
            pack_mod(0, FAM_MINION, 1, 65, 1, 0),
            pack_mod(1, FAM_GOOD_RES, 3, 50, 31, 0),
            pack_mod(1, FAM_GOOD_INT, 3, 55, 26, 0),
            pack_mod(1, FAM_CAST_SPEED, 3, 55, 20, 0),
        ]);
        // Sorrow Weaver (270 ES, 0 Skill, 68% Res) -> ~0.5-1.5d
        let st_sorrow = CraftState::from_slice(&[
            pack_mod(0, FAM_FLAT_ES, 4, 40, 49, 0),
            pack_mod(0, FAM_PCT_ES, 2, 65, 85, 0),
            pack_mod(1, FAM_GOOD_RES_T1, 2, 65, 36, 0),
            pack_mod(1, FAM_GOOD_RES, 3, 50, 32, 0),
        ]);

        let (_, v_eagle_fin) = val.eval_state(&st_eagle_fin, &meta_sacred);
        let (_, v_eagle_pre) = val.eval_state(&st_eagle_pre, &meta_sacred);
        let (_, v_maelstrom) = val.eval_state(&st_maelstrom, &meta_tasalian);
        let (_, v_sorrow) = val.eval_state(&st_sorrow, &meta_druidic);

        assert!(
            (40.0..=58.0).contains(&v_eagle_fin),
            "Finished Eagle Weaver should price 40-58d, got {v_eagle_fin}"
        );
        assert!(
            v_eagle_fin > v_eagle_pre + 8.0,
            "T1 26% ES Recharge ({v_eagle_fin}d) must strongly beat dead Spell Crit ({v_eagle_pre}d)"
        );
        assert!(
            (3.0..=6.5).contains(&v_maelstrom),
            "Maelstrom Pith should price 3-6.5d, got {v_maelstrom}"
        );
        assert!(
            (0.4..=1.5).contains(&v_sorrow),
            "Sorrow Weaver should price 0.4-1.5d, got {v_sorrow}"
        );
    }

    #[test]
    fn parses_gloves_horror_56pct_and_focus_minion_es_recharge() {
        let glove_entry = serde_json::json!({
            "id": "g_hor_1",
            "item": {
                "name": "Woe Grip",
                "baseType": "Opulent Gloves",
                "ilvl": 81,
                "sockets": [{"group": 0, "type": "rune"}, {"group": 0, "type": "rune"}],
                "corrupted": false,
                "extended": { "es": 310 },
                "explicitMods": [
                    { "description": "+55 to maximum [EnergyShield|Energy Shield]", "domain": "explicit" },
                    { "description": "95% increased [EnergyShield|Energy Shield]", "domain": "explicit" },
                    { "description": "+38% to [Resistances|Fire Resistance]", "domain": "explicit" },
                    { "description": "60% increased effect of Socketed Augment Items", "domain": "crafted" }
                ]
            },
            "listing": { "indexed": "2026-12-19T06:00:00Z", "price": { "amount": 35.0, "currency": "divine" } }
        });
        let gl = parse_trade2_surface_entry(&glove_entry, 22.5, 250.0, "g2_horror_es240")
            .expect("should parse 2S Horror Opulent Gloves");
        assert_eq!(gl.sockets, 2);
        assert!(gl.has_horror);
        assert_eq!(gl.proj_es, 310.0, "(48+55) * (1+0.95+0.56) * 1.20 = 310");

        let focus_entry = serde_json::json!({
            "id": "f_ew_1",
            "item": {
                "name": "Eagle Weaver",
                "baseType": "Sacred Focus",
                "ilvl": 82,
                "sockets": [],
                "corrupted": false,
                "extended": { "es": 320 },
                "explicitMods": [
                    { "description": "+85 to maximum [EnergyShield|Energy Shield]", "domain": "explicit" },
                    { "description": "93% increased [EnergyShield|Energy Shield]", "domain": "explicit" },
                    { "description": "+1 to Level of all Minion Skills", "domain": "desecrated" },
                    { "description": "+45% to [Resistances|Lightning Resistance]", "domain": "explicit" },
                    { "description": "+37% to [Resistances|Cold Resistance]", "domain": "explicit" },
                    { "description": "26% increased [ESRechargeRate|Energy Shield Recharge Rate]", "domain": "explicit" }
                ]
            },
            "listing": { "indexed": "2026-12-19T06:00:00Z", "price": { "amount": 49.0, "currency": "divine" } }
        });
        let fl = parse_trade2_surface_entry(&focus_entry, 22.5, 250.0, "f_m1_es360")
            .expect("should parse Sacred Focus");
        assert_eq!(fl.minion_skills, 1);
        assert_eq!(fl.es_recharge, 26.0);
        assert_eq!(fl.proj_es, 420.0, "(81+85) * (1+0.93+0.18) * 1.20 = 420");
        assert!(fl.eff_res_score > 110.0, "82 Res + 1.25*26 ES Recharge = 114.5");
    }

    #[test]
    fn test_wave2_d14_cbf_chill_and_chaos_res_boots_valuation() {
        // 1. Verify compute_boots_suffix_score weights: Chaos Res = 1.70x, CBF = +42.0, CB Imm = +32.0
        let base = compute_boots_suffix_score(0.0, 0.0, 0.0, 0.0, false, false);
        let with_cbf = compute_boots_suffix_score(0.0, 0.0, 0.0, 0.0, true, false);
        let with_chaos_t1 = compute_boots_suffix_score(0.0, 25.0, 0.0, 0.0, false, false);
        assert!((with_cbf - base - 42.0).abs() < 1e-6, "CBF must add +42.0 suffix score");
        assert!(
            (with_chaos_t1 - 42.5).abs() < 1e-6,
            "T1 25% Chaos Res at 1.70x must score 42.5 (matching T1 43% Ele Res), got {with_chaos_t1}"
        );

        // 2. Verify Immune to Chill (val=1) scores modest +12.0 while Cannot be Frozen (val=2) triggers full CBF (+42.0)
        let meta = ItemMeta {
            slot_id: SLOT_BOOTS,
            ilvl: 82,
            base_es: 62,
            sockets: 2,
            ..ItemMeta::default()
        };
        let st_cbf = CraftState::empty()
            .with_added(pack_mod(0, FAM_MS, 1, 82, 35, 0))
            .with_added(pack_mod(1, FAM_ELDRA_S, 1, 65, 2, FLG_FRAC));
        let st_chill = CraftState::empty()
            .with_added(pack_mod(0, FAM_MS, 1, 82, 35, 0))
            .with_added(pack_mod(1, FAM_ELDRA_S, 1, 65, 1, FLG_FRAC));
        let s_cbf = LiveSurfaceValuator::extract_state_stats(&st_cbf, &meta);
        let s_chill = LiveSurfaceValuator::extract_state_stats(&st_chill, &meta);
        assert!(
            (s_cbf.eff_res - 42.0).abs() < 1e-6,
            "Cannot be Frozen (val=2) must score 42.0, got {}",
            s_cbf.eff_res
        );
        assert!(
            (s_chill.eff_res - 12.0).abs() < 1e-6,
            "Immune to Chill (val=1) must score 12.0, got {}",
            s_chill.eff_res
        );

        // 3. Synthetic Boots surface: 191 ES + 35% MS + CBF + Horror ("Wrath Road") prices meaningfully higher than no-CBF
        let mk_boot = |id: &str, es: f64, res: f64, cbf: bool, price: f64| {
            let mut l = make_listing(id, es, 35, true, res, price);
            l.base_type = "Elaborate Sandals".into();
            l.has_cbf = cbf;
            l.fractured = cbf;
            l.eff_res_score = compute_boots_suffix_score(res, 0.0, 0.0, 0.0, cbf, false);
            l.source_query = "s2_ms35_horror_es175".into();
            l
        };
        let surface = LiveSlotSurface {
            schema_version: LIVE_SURFACE_SCHEMA_VERSION,
            league: "Conquerors of Wraeclast".into(),
            slot_key: "Boots (INT)".into(),
            slot_id: SLOT_BOOTS,
            fetched_at_utc: "2026-12-19T06:00:00Z".into(),
            fetched_at_epoch_s: 1_776_000_000,
            chaos_per_div: 19.0,
            ex_per_div: 250.0,
            queries: Vec::new(),
            listings: vec![
                mk_boot("b1", 185.0, 35.0, false, 6.0),
                mk_boot("b2", 190.0, 40.0, false, 6.5),
                mk_boot("b3", 195.0, 38.0, false, 7.0),
                mk_boot("b4", 192.0, 35.0, true, 8.5),
                mk_boot("b5", 198.0, 42.0, true, 9.0),
                mk_boot("b6", 205.0, 40.0, true, 9.5),
                mk_boot("b7", 240.0, 45.0, false, 12.0),
                mk_boot("b8", 280.0, 45.0, false, 19.0),
                mk_boot("b9", 320.0, 45.0, true, 35.0),
            ],
            clean_base_floor_by_base: HashMap::new(),
        };
        let val = LiveSurfaceValuator::from_surface(surface);
        let st_wrath_cbf = CraftState::empty()
            .with_added(pack_mod(0, FAM_MS, 1, 82, 35, 0))
            .with_added(pack_mod(0, FAM_PCT_ES, 5, 30, 54, 0))
            .with_added(pack_mod(0, FAM_FLAT_ES, 6, 12, 16, 0))
            .with_added(pack_mod(1, FAM_GOOD_INT, 1, 74, 33, 0))
            .with_added(pack_mod(1, FAM_ELDRA_S, 1, 65, 2, FLG_FRAC))
            .with_added(pack_mod(1, FAM_HORROR, 1, 1, 60, FLG_CRAFTED));
        let st_wrath_no_cbf = st_wrath_cbf.with_replaced(
            4,
            pack_mod(1, poe2_craft_solver::state::FAM_DEAD_S, 4, 20, 0, FLG_FRAC),
        );
        let (_, v_cbf) = val.eval_state(&st_wrath_cbf, &meta);
        let (_, v_plain) = val.eval_state(&st_wrath_no_cbf, &meta);
        assert!(
            v_cbf > v_plain + 0.5,
            "Wrath Road with Cannot be Frozen ({v_cbf:.2}d) must value meaningfully above plain ({v_plain:.2}d)"
        );
        assert!(
            (6.5..=11.0).contains(&v_cbf),
            "Wrath Road CBF boot should price in 6.5-11d band, got {v_cbf:.2}d"
        );
    }

    #[test]
    fn body_armour_int_surface_prices_high_es_and_spirit_accurately() {
        assert!(is_live_surface_supported("Body Armour (INT)"));
        let mk_body = |id: &str, es: f64, spirit: f64, ele_res: f64, es_rech: f64, price: f64| {
            let eff = compute_body_suffix_score(ele_res, 0.0, 0.0, es_rech, false);
            SurfaceListing {
                id: id.into(),
                name: format!("Robe {id}"),
                base_type: "Vile Robe".into(),
                ilvl: 80,
                sockets: 3,
                ms: 0,
                has_horror: false,
                has_cbf: false,
                has_chill_imm: false,
                has_cb_imm: false,
                has_grenade: false,
                listed_es: es,
                proj_es: es,
                ele_res,
                chaos_res: 0.0,
                int_attr: 0.0,
                rarity: 0.0,
                minion_skills: 0,
                spell_skills: 0,
                melee_skills: 0,
                proj_skills: 0,
                cast_speed: 0.0,
                atk_speed: 0.0,
                es_recharge: es_rech,
                crit_score: 0.0,
                more_spell_dmg: 0.0,
                flat_atk_dmg: 0.0,
                spirit,
                quality: 28,
                eff_res_score: eff,
                fractured: true,
                crafted: false,
                desecrated: spirit > 0.0,
                corrupted: false,
                price_amount: price,
                price_currency: "divine".into(),
                price_div: price,
                price_label: format!("{price:.0}d"),
                indexed_utc: String::new(),
                key_stats: format!("{es:.0} ES · +{spirit:.0} Spirit"),
                source_query: if spirit >= 45.0 { "b_spirit45_es800" } else { "b_es1050" }.into(),
            }
        };
        let surface = LiveSlotSurface {
            schema_version: LIVE_SURFACE_SCHEMA_VERSION,
            league: "Conquerors of Wraeclast".into(),
            slot_key: "Body Armour (INT)".into(),
            slot_id: SLOT_BODY,
            fetched_at_utc: "2026-12-19T13:00:00Z".into(),
            fetched_at_epoch_s: 1_776_000_000,
            chaos_per_div: 21.0,
            ex_per_div: 286.0,
            queries: Vec::new(),
            listings: vec![
                // Pure-ES cliff: 1018 ES (~18d) -> 1060 ES (30d) -> 1102 ES (48d) -> 1132 ES (85d)
                mk_body("e1", 980.0, 0.0, 65.0, 0.0, 12.0),
                mk_body("e2", 1020.0, 0.0, 68.0, 0.0, 19.0),
                mk_body("e3", 1060.0, 0.0, 70.0, 0.0, 32.0),
                mk_body("e4", 1102.0, 0.0, 72.0, 0.0, 50.0),
                mk_body("e5", 1122.0, 0.0, 75.0, 0.0, 78.0),
                mk_body("e6", 1135.0, 0.0, 75.0, 0.0, 90.0),
                mk_body("e7", 1158.0, 0.0, 70.0, 0.0, 110.0),
                // Spirit 45-54 stratum: 880 ES + 47-51 Spirit = 70-138d scaling with suffix quality!
                mk_body("s1", 865.0, 48.0, 35.0, 0.0, 62.0),
                mk_body("s2", 875.0, 49.0, 35.0, 0.0, 68.0),
                mk_body("s3", 883.0, 51.0, 72.0, 0.0, 78.0),
                mk_body("s4", 885.0, 48.0, 65.0, 22.0, 92.0),
                mk_body("s5", 897.0, 48.0, 75.0, 23.0, 105.0),
                mk_body("s6", 915.0, 50.0, 105.0, 0.0, 138.0),
            ],
            clean_base_floor_by_base: HashMap::new(),
        };
        let val = LiveSurfaceValuator::from_surface(surface);
        let meta_q28 = ItemMeta {
            slot_id: SLOT_BODY,
            base_es: 171,
            ilvl: 80,
            sockets: 3,
            quality: 28,
            actual_quality: 28,
            actual_sockets: 3,
            actual_rune_es_inc: 60,
            extra_flat_es: -3,
            ..Default::default()
        };
        let st_1018 = CraftState::empty()
            .with_added(pack_mod(0, poe2_craft_solver::state::FAM_HYB_ES_FLAT, 2, 60, 38, FLG_FRAC))
            .with_added(pack_mod(0, FAM_FLAT_ES, 1, 79, 94, 0))
            .with_added(pack_mod(0, FAM_PCT_ES, 4, 54, 79, poe2_craft_solver::state::FLG_DESEC))
            .with_added(pack_mod(1, FAM_GOOD_RES, 2, 71, 36, 0))
            .with_added(pack_mod(1, FAM_GOOD_RES, 3, 60, 32, FLG_CRAFTED));
        let st_1132 = CraftState::empty()
            .with_added(pack_mod(0, poe2_craft_solver::state::FAM_HYB_ES_FLAT, 2, 60, 38, FLG_FRAC))
            .with_added(pack_mod(0, FAM_FLAT_ES, 1, 79, 95, 0))
            .with_added(pack_mod(0, FAM_PCT_ES, 1, 75, 109, 0))
            .with_added(pack_mod(1, FAM_GOOD_RES, 2, 71, 39, 0))
            .with_added(pack_mod(1, FAM_GOOD_RES, 3, 60, 34, FLG_CRAFTED));

        assert!(val.covers_item(&meta_q28), "Body Armour (INT) live surface must cover pure-ES Vile Robe!");
        assert_eq!(projected_es(&st_1018, &meta_q28, false), 1018);
        assert_eq!(projected_es(&st_1132, &meta_q28, false), 1132);
        let (_, v_1018) = val.eval_state(&st_1018, &meta_q28);
        let (_, v_1132) = val.eval_state(&st_1132, &meta_q28);
        assert!(
            v_1132 > v_1018 + 40.0,
            "1132 ES chest ({v_1132:.1}d) must command massive premium over 1018 ES ({v_1018:.1}d)"
        );

        let meta_q26 = ItemMeta {
            slot_id: SLOT_BODY,
            base_es: 171,
            ilvl: 80,
            sockets: 3,
            quality: 26,
            actual_quality: 26,
            actual_sockets: 3,
            actual_rune_es_inc: 60,
            ..Default::default()
        };
        let st_spirit_1suf = CraftState::empty()
            .with_added(pack_mod(0, FAM_FLAT_ES, 1, 79, 91, FLG_FRAC))
            .with_added(pack_mod(0, FAM_PCT_ES, 1, 75, 107, 0))
            .with_added(pack_mod(0, FAM_GOOD_SPIRIT, 4, 54, 47, poe2_craft_solver::state::FLG_DESEC))
            .with_added(pack_mod(1, FAM_GOOD_RES, 2, 71, 37, 0));
        let st_spirit_2suf = st_spirit_1suf
            .with_added(pack_mod(1, FAM_ES_RECHARGE, 2, 66, 23, 0));
        assert_eq!(projected_es(&st_spirit_1suf, &meta_q26, false), 881);
        let (_, v_sp1) = val.eval_state(&st_spirit_1suf, &meta_q26);
        let (_, v_sp2) = val.eval_state(&st_spirit_2suf, &meta_q26);
        assert!(
            v_sp1 >= 55.0 && v_sp2 > v_sp1 + 5.0,
            "881 ES +47 Spirit chest must value high ({v_sp1:.1}d) and reward finished 2nd suffix ({v_sp2:.1}d)"
        );
    }

    #[test]
    fn helmet_int_surface_stratifies_minion_and_pure_es() {
        assert!(is_live_surface_supported("Helmet (INT)"));
        assert!(is_live_surface_supported("helmet (int)"));
        assert!(is_live_surface_supported("helmet_int"));

        // Verify query specs: 6 compact pure-INT queries (2S + 1S), each <= 4 stat filters
        let specs = helmet_int_query_specs();
        assert_eq!(specs.len(), 6);
        for spec in &specs {
            let eq = &spec.body["query"]["filters"]["equipment_filters"]["filters"];
            assert_eq!(eq["ar"]["max"], 0, "pure INT helmet query {} must set ar.max=0", spec.tag);
            assert_eq!(eq["ev"]["max"], 0, "pure INT helmet query {} must set ev.max=0", spec.tag);
            let n_stat_filters: usize = spec.body["query"]["stats"]
                .as_array()
                .map(|groups| {
                    groups
                        .iter()
                        .map(|g| g["filters"].as_array().map_or(0, Vec::len))
                        .sum()
                })
                .unwrap_or(0);
            assert!(
                n_stat_filters <= 4,
                "helmet query {} has {} stat filters (> 4 unauth cap)",
                spec.tag,
                n_stat_filters
            );
        }

        // Verify parse_trade2_surface_entry on a PoE2 1.0 Skycrown Tiara JSON entry
        let helm_entry = serde_json::json!({
            "id": "h_parse_1",
            "item": {
                "name": "Mind Crown",
                "baseType": "Skycrown Tiara",
                "ilvl": 82,
                "sockets": [{"group": 0, "type": "rune"}],
                "corrupted": false,
                "extended": { "es": 410 },
                "explicitMods": [
                    { "description": "+78 to maximum [EnergyShield|Energy Shield]", "domain": "explicit" },
                    { "description": "95% increased [EnergyShield|Energy Shield]", "domain": "explicit" },
                    { "description": "+2 to Level of all Minion Skills", "domain": "explicit" },
                    { "description": "+24% to [Resistances|Chaos Resistance]", "domain": "explicit" },
                    { "description": "17% increased Rarity of Items found", "domain": "explicit" }
                ]
            },
            "listing": { "indexed": "2026-12-19T15:00:00Z", "price": { "amount": 25.0, "currency": "divine" } }
        });
        let parsed_hl = parse_trade2_surface_entry(&helm_entry, 21.0, 286.0, "h_m2_es300")
            .expect("should parse Skycrown Tiara");
        assert_eq!(parsed_hl.minion_skills, 2);
        assert_eq!(parsed_hl.chaos_res, 24.0);
        assert_eq!(parsed_hl.rarity, 17.0);
        // (90 + 78) * (1 + 0.95 + 0.18) * 1.20 = 429.408 -> 429
        assert_eq!(parsed_hl.proj_es, 429.0);
        assert!(parsed_hl.eff_res_score > 70.0, "24*1.80 + 17*1.60 = 70.4");

        let mk_helm = |id: &str,
                       sockets: u8,
                       es: f64,
                       minion: u8,
                       ele_res: f64,
                       chaos_res: f64,
                       rarity: f64,
                       price: f64,
                       src: &str| {
            let eff = compute_helmet_suffix_score(ele_res, chaos_res, 0.0, rarity, 0.0);
            SurfaceListing {
                id: id.into(),
                name: format!("Tiara {id}"),
                base_type: "Skycrown Tiara".into(),
                ilvl: 82,
                sockets,
                ms: 0,
                has_horror: false,
                has_cbf: false,
                has_chill_imm: false,
                has_cb_imm: false,
                has_grenade: false,
                listed_es: es,
                proj_es: es,
                ele_res,
                chaos_res,
                int_attr: 0.0,
                rarity,
                minion_skills: minion,
                spell_skills: 0,
                melee_skills: 0,
                proj_skills: 0,
                cast_speed: 0.0,
                atk_speed: 0.0,
                es_recharge: 0.0,
                crit_score: 0.0,
                more_spell_dmg: 0.0,
                flat_atk_dmg: 0.0,
                spirit: 0.0,
                quality: 20,
                eff_res_score: eff,
                fractured: false,
                crafted: false,
                desecrated: false,
                corrupted: false,
                price_amount: price,
                price_currency: "divine".into(),
                price_div: price,
                price_label: format!("{price:.1}d"),
                indexed_utc: String::new(),
                key_stats: format!("{es:.0} ES · +{minion} Minion"),
                source_query: src.into(),
            }
        };

        let listings = vec![
            // Clean 2S i80+ base floor (~1.5d)
            mk_helm("base1", 2, 145.0, 0, 0.0, 0.0, 0.0, 1.4, "h_2s_i80_base"),
            mk_helm("base2", 2, 145.0, 0, 0.0, 0.0, 0.0, 1.5, "h_2s_i80_base"),
            mk_helm("base3", 2, 145.0, 0, 0.0, 0.0, 0.0, 1.6, "h_2s_i80_base"),
            mk_helm("base4", 2, 145.0, 0, 0.0, 0.0, 0.0, 1.8, "h_2s_i80_base"),
            // +2 Minion stratum: 330 ES (~9d) -> 430 ES (~26d) -> 495 ES (~55d)
            mk_helm("m_snipe", 1, 430.0, 2, 40.0, 22.0, 0.0, 1.0, "h_m2_es300"),
            mk_helm("m1", 1, 330.0, 2, 40.0, 0.0, 0.0, 8.5, "h_m2_es300"),
            mk_helm("m2", 1, 355.0, 2, 42.0, 0.0, 0.0, 11.0, "h_m2_es300"),
            mk_helm("m3", 1, 395.0, 2, 42.0, 18.0, 0.0, 18.0, "h_m2_es300"),
            mk_helm("m4", 1, 425.0, 2, 44.0, 22.0, 0.0, 25.0, "h_m2_es300"),
            mk_helm("m5", 2, 465.0, 2, 44.0, 24.0, 16.0, 42.0, "h_m2_es450"),
            mk_helm("m6", 2, 495.0, 2, 45.0, 25.0, 17.0, 56.0, "h_m2_es450"),
            mk_helm("m_troll", 2, 430.0, 2, 40.0, 22.0, 0.0, 350.0, "h_m2_es450"),
            // Pure ES (0 Minion) stratum: 390 ES (~2d) -> 450 ES (~5d) -> 530 ES (~16d)
            mk_helm("e1", 1, 385.0, 0, 42.0, 0.0, 0.0, 1.8, "h_es380_noskill"),
            mk_helm("e2", 1, 415.0, 0, 44.0, 0.0, 0.0, 2.8, "h_es380_noskill"),
            mk_helm("e3", 1, 450.0, 0, 44.0, 20.0, 0.0, 5.2, "h_es380_noskill"),
            mk_helm("e4", 2, 495.0, 0, 44.0, 22.0, 16.0, 10.5, "h_es500_noskill"),
            mk_helm("e5", 2, 525.0, 0, 45.0, 24.0, 17.0, 16.0, "h_es500_noskill"),
            mk_helm("e6", 2, 560.0, 0, 45.0, 25.0, 18.0, 24.0, "h_es500_noskill"),
        ];

        let val = LiveSurfaceValuator::from_listings("Helmet (INT)", listings);
        assert!(val.clean_base_floor_div() >= 1.3, "clean 2S base floor should load from h_2s_i80_base");

        // Verify strata_summaries lists 2S/1S +2 Minion before Pure ES (0 Minion)
        let summaries = val.strata_summaries();
        assert_eq!(summaries.len(), 4);
        assert_eq!(summaries[0].label, "2S · +2 Minion");
        assert_eq!(summaries[1].label, "1S · +2 Minion");
        assert_eq!(summaries[2].label, "2S · Pure ES (0 Minion)");
        assert_eq!(summaries[3].label, "1S · Pure ES (0 Minion)");

        let meta_int = ItemMeta {
            slot_id: SLOT_HELMET,
            base_es: 90,
            ilvl: 82,
            sockets: 1,
            quality: 20,
            ..ItemMeta::default()
        };
        let meta_int_2s = ItemMeta {
            sockets: 2,
            ..meta_int
        };
        let meta_hybrid = ItemMeta {
            base_ar: 120,
            ..meta_int
        };
        let meta_boots = ItemMeta {
            slot_id: SLOT_BOOTS,
            sockets: 2,
            ..meta_int
        };
        assert!(val.covers_item(&meta_int), "must cover pure-ES 1S Helmet (INT)");
        assert!(val.covers_item(&meta_int_2s), "must cover pure-ES 2S Helmet (INT)");
        assert!(!val.covers_item(&meta_hybrid), "must reject AR/ES hybrid helmet");
        assert!(!val.covers_item(&meta_boots), "must reject non-Helmet slot");

        // Same ~429 ES + 44% Ele Res + 22% Chaos Res: +2 Minion vs Pure ES (0 Minion)
        let st_m2_429 = CraftState::from_slice(&[
            pack_mod(0, FAM_FLAT_ES, 1, 78, 78, 0),
            pack_mod(0, FAM_PCT_ES, 1, 75, 95, 0),
            pack_mod(1, FAM_MINION, 1, 41, 2, 0),
            pack_mod(1, FAM_GOOD_RES_T1, 1, 75, 44, 0),
            pack_mod(1, FAM_GOOD_CHAOS_RES, 1, 75, 22, 0),
        ]);
        let st_pure_429 = CraftState::from_slice(&[
            pack_mod(0, FAM_FLAT_ES, 1, 78, 78, 0),
            pack_mod(0, FAM_PCT_ES, 1, 75, 95, 0),
            pack_mod(1, FAM_GOOD_RES_T1, 1, 75, 44, 0),
            pack_mod(1, FAM_GOOD_CHAOS_RES, 1, 75, 22, 0),
        ]);
        // Higher ES variants for monotonicity checks
        let st_m2_340 = CraftState::from_slice(&[
            pack_mod(0, FAM_FLAT_ES, 3, 55, 50, 0),
            pack_mod(0, FAM_PCT_ES, 3, 54, 84, 0),
            pack_mod(1, FAM_MINION, 1, 41, 2, 0),
            pack_mod(1, FAM_GOOD_RES_T1, 1, 75, 42, 0),
        ]);
        let st_pure_530 = CraftState::from_slice(&[
            pack_mod(0, FAM_FLAT_ES, 1, 78, 86, 0),
            pack_mod(0, FAM_PCT_ES, 1, 75, 115, 0),
            pack_mod(1, FAM_GOOD_RES_T1, 1, 75, 45, 0),
            pack_mod(1, FAM_GOOD_CHAOS_RES, 1, 75, 24, 0),
            pack_mod(1, FAM_GOOD_RARITY, 1, 40, 17, 0),
        ]);

        let (_, v_m2_429) = val.eval_state(&st_m2_429, &meta_int);
        let (_, v_pure_429) = val.eval_state(&st_pure_429, &meta_int);
        let (_, v_m2_340) = val.eval_state(&st_m2_340, &meta_int);
        let (_, v_pure_530) = val.eval_state(&st_pure_530, &meta_int_2s);

        assert!(
            v_m2_429 > v_pure_429 * 3.0,
            "+2 Minion 429 ES ({v_m2_429}d) must strongly exceed Pure ES 429 ES ({v_pure_429}d)"
        );
        assert!(
            v_m2_429 > v_m2_340 + 8.0,
            "+2 Minion ES monotonicity: 429 ES ({v_m2_429}d) > 340 ES ({v_m2_340}d)"
        );
        assert!(
            v_pure_530 > v_pure_429 + 6.0,
            "Pure ES monotonicity: 530 ES ({v_pure_530}d) > 429 ES ({v_pure_429}d)"
        );

        // Clean 2S unfractured base floor respected even with 0 ES mods
        let st_empty = CraftState::empty();
        let (_, v_base) = val.eval_state(&st_empty, &meta_int_2s);
        assert!(
            v_base >= val.clean_base_floor_div() - 0.01,
            "clean 2S i82 Helmet base ({v_base}d) must retain clean 2S base floor ({:.2}d)",
            val.clean_base_floor_div()
        );

        // matching_comps returns stratum-appropriate listings
        let m2_comps = val.matching_comps(&st_m2_429, &meta_int, 3);
        assert!(!m2_comps.is_empty(), "must return +2 Minion comps");
        assert!(
            m2_comps.iter().all(|c| c.minion_skills == 2),
            "all +2 Minion matching_comps must carry minion_skills == 2"
        );
        let pure_comps = val.matching_comps(&st_pure_429, &meta_int, 3);
        assert!(!pure_comps.is_empty(), "must return Pure ES comps");
        assert!(
            pure_comps.iter().all(|c| c.minion_skills == 0),
            "all Pure ES matching_comps must carry minion_skills == 0"
        );
    }

    #[test]
    fn amulet_surface_stratifies_plus3_skills_and_spirit_monotonically() {
        assert!(is_live_surface_supported("Amulet"));
        assert!(is_live_surface_supported("amulet"));
        assert!(is_live_surface_supported("amulets"));

        // 1. Verify query specs: 10 Amulet queries, accessory.amulet, securable, price asc, <= 4 stat filters
        let specs = amulet_query_specs();
        assert_eq!(specs.len(), 10);
        let tags: Vec<&str> = specs.iter().map(|s| s.tag).collect();
        assert_eq!(
            tags,
            vec![
                "a_spell3_spirit",
                "a_spell3",
                "a_melee3_spirit",
                "a_melee3",
                "a_minion3_spirit",
                "a_minion3",
                "a_proj3",
                "a_gold_rarity_spirit",
                "a_rarity_spirit_chaos",
                "a_spirit45",
            ]
        );
        let allowed_ids: HashSet<&str> = [
            "explicit.stat_124131830",
            "fractured.stat_124131830",
            "explicit.stat_9187492",
            "fractured.stat_9187492",
            "explicit.stat_2162097452",
            "fractured.stat_2162097452",
            "explicit.stat_1202301673",
            "fractured.stat_1202301673",
            "explicit.stat_3981240776",
            "desecrated.stat_3981240776",
            "fractured.stat_3981240776",
            "explicit.stat_3917489142",
            "pseudo.pseudo_total_chaos_resistance",
        ]
        .into_iter()
        .collect();
        for spec in &specs {
            assert!(
                (20..=25).contains(&spec.max_fetch),
                "amulet query {} max_fetch={}",
                spec.tag,
                spec.max_fetch
            );
            assert_eq!(spec.body["query"]["status"]["option"], "securable");
            assert_eq!(spec.body["sort"]["price"], "asc");
            assert_eq!(
                spec.body["query"]["filters"]["type_filters"]["filters"]["category"]["option"],
                "accessory.amulet"
            );
            let mut n_stat_filters = 0usize;
            if let Some(groups) = spec.body["query"]["stats"].as_array() {
                for g in groups {
                    if let Some(fs) = g["filters"].as_array() {
                        n_stat_filters += fs.len();
                        for f in fs {
                            let id = f["id"].as_str().unwrap_or("");
                            assert!(
                                allowed_ids.contains(id),
                                "amulet query {} used unverified stat id '{}'",
                                spec.tag,
                                id
                            );
                        }
                    }
                }
            }
            assert!(
                n_stat_filters > 0 && n_stat_filters <= 4,
                "amulet query {} has {} stat filters (must be 1..=4)",
                spec.tag,
                n_stat_filters
            );
        }

        // 2. Verify Trade2 JSON parsing on a Solar Amulet (+15 implicit Spirit + 35 explicit Spirit + +3 Spell + 58% max ES)
        let solar_entry = serde_json::json!({
            "id": "amu_solar_1",
            "item": {
                "name": "Brimstone Locket",
                "baseType": "Solar Amulet",
                "ilvl": 82,
                "corrupted": false,
                "implicitMods": [
                    { "description": "+15 to [Spirit|Spirit]", "domain": "implicit" }
                ],
                "explicitMods": [
                    { "description": "+35 to [Spirit|Spirit]", "domain": "explicit" },
                    { "description": "58% increased maximum [EnergyShield|Energy Shield]", "domain": "explicit" },
                    { "description": "+3 to Level of all Spell Skills", "domain": "fractured", "flags": { "fractured": true } },
                    { "description": "+24% to [Resistances|Chaos Resistance]", "domain": "explicit" },
                    { "description": "18% increased Cast Speed", "domain": "explicit" }
                ]
            },
            "listing": { "indexed": "2026-12-19T16:00:00Z", "price": { "amount": 32.0, "currency": "divine" } }
        });
        let parsed_solar = parse_trade2_surface_entry(&solar_entry, 21.0, 286.0, "a_spell3_spirit")
            .expect("should parse Solar Amulet");
        assert_eq!(parsed_solar.spirit, 50.0, "15 implicit + 35 explicit = 50 Spirit");
        assert_eq!(parsed_solar.proj_es, 50.0, "proj_es carries continuous Spirit axis");
        assert_eq!(parsed_solar.spell_skills, 3);
        assert!(parsed_solar.fractured);
        assert_eq!(parsed_solar.chaos_res, 24.0);
        assert_eq!(parsed_solar.cast_speed, 18.0);
        assert!(
            parsed_solar.eff_res_score > 160.0,
            "58*1.45 + 24*1.75 + 18*2.20 = 165.7, got {}",
            parsed_solar.eff_res_score
        );

        let proj_entry = serde_json::json!({
            "id": "amu_proj_1",
            "item": {
                "name": "Gale Choker",
                "baseType": "Stellar Amulet",
                "ilvl": 80,
                "corrupted": false,
                "implicitMods": ["+7 to all Attributes"],
                "explicitMods": [
                    "+3 to Level of all Projectile Skills",
                    "+48 to Spirit",
                    "+42% to Cold Resistance"
                ]
            },
            "listing": { "indexed": "2026-12-19T16:00:00Z", "price": { "amount": 19.0, "currency": "divine" } }
        });
        let parsed_proj = parse_trade2_surface_entry(&proj_entry, 21.0, 286.0, "a_proj3")
            .expect("should parse +3 Projectile Skills Amulet");
        assert_eq!(parsed_proj.proj_skills, 3);
        assert_eq!(parsed_proj.spirit, 48.0);
        assert_eq!(parsed_proj.proj_es, 48.0);
        assert_eq!(parsed_proj.int_attr, 17.5);
        assert_eq!(parsed_proj.ele_res, 42.0);

        // 3. Build realistic in-memory Amulet surface covering +3 Spell, +3 Melee, +3 Minion, +3 Proj, and 0-skill Spirit
        let mk_amu = |id: &str,
                      minion: u8,
                      spell: u8,
                      melee: u8,
                      proj: u8,
                      spirit: f64,
                      pct_max_es: f64,
                      ele_res: f64,
                      price: f64,
                      src: &str| {
            let eff = compute_amulet_suffix_score(pct_max_es, ele_res, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0);
            SurfaceListing {
                id: id.into(),
                name: format!("Amulet {id}"),
                base_type: if spirit >= 50.0 {
                    "Solar Amulet".into()
                } else {
                    "Amber Amulet".into()
                },
                ilvl: 82,
                sockets: 0,
                ms: 0,
                has_horror: false,
                has_cbf: false,
                has_chill_imm: false,
                has_cb_imm: false,
                has_grenade: false,
                listed_es: 0.0,
                proj_es: spirit,
                ele_res,
                chaos_res: 0.0,
                int_attr: 0.0,
                rarity: 0.0,
                minion_skills: minion,
                spell_skills: spell,
                melee_skills: melee,
                proj_skills: proj,
                cast_speed: 0.0,
                atk_speed: 0.0,
                es_recharge: 0.0,
                crit_score: 0.0,
                more_spell_dmg: 0.0,
                flat_atk_dmg: 0.0,
                spirit,
                quality: 0,
                eff_res_score: eff,
                fractured: false,
                crafted: false,
                desecrated: false,
                corrupted: false,
                price_amount: price,
                price_currency: "divine".into(),
                price_div: price,
                price_label: format!("{price:.1}d"),
                indexed_utc: String::new(),
                key_stats: format!("+{spirit:.0} Spirit · +{spell}Sp +{melee}Me +{minion}Mn +{proj}Pr"),
                source_query: src.into(),
            }
        };

        let listings = vec![
            // +3 Spell (0..12 Spirit -> 5..8d, 38..60 Spirit -> 22..48d + snipe & troll outliers)
            mk_amu("sp_lo1", 0, 3, 0, 0, 0.0, 0.0, 35.0, 5.0, "a_spell3"),
            mk_amu("sp_lo2", 0, 3, 0, 0, 0.0, 30.0, 40.0, 6.2, "a_spell3"),
            mk_amu("sp_lo3", 0, 3, 0, 0, 0.0, 45.0, 40.0, 7.5, "a_spell3"),
            mk_amu("sp_lo4", 0, 3, 0, 0, 12.0, 40.0, 42.0, 9.5, "a_spell3"),
            mk_amu("sp_hi_snipe", 0, 3, 0, 0, 50.0, 50.0, 40.0, 1.0, "a_spell3_spirit"),
            mk_amu("sp_hi1", 0, 3, 0, 0, 38.0, 20.0, 35.0, 18.0, "a_spell3_spirit"),
            mk_amu("sp_hi2", 0, 3, 0, 0, 46.0, 30.0, 40.0, 24.0, "a_spell3_spirit"),
            mk_amu("sp_hi3", 0, 3, 0, 0, 50.0, 35.0, 42.0, 29.0, "a_spell3_spirit"),
            mk_amu("sp_hi4", 0, 3, 0, 0, 54.0, 58.0, 45.0, 40.0, "a_spell3_spirit"),
            mk_amu("sp_hi5", 0, 3, 0, 0, 60.0, 62.0, 45.0, 52.0, "a_spell3_spirit"),
            mk_amu("sp_hi_troll", 0, 3, 0, 0, 50.0, 50.0, 40.0, 400.0, "a_spell3_spirit"),
            // +3 Melee
            mk_amu("me1", 0, 0, 3, 0, 0.0, 0.0, 35.0, 4.0, "a_melee3"),
            mk_amu("me2", 0, 0, 3, 0, 0.0, 30.0, 40.0, 5.2, "a_melee3"),
            mk_amu("me3", 0, 0, 3, 0, 35.0, 30.0, 40.0, 13.0, "a_melee3"),
            mk_amu("me4", 0, 0, 3, 0, 50.0, 40.0, 42.0, 20.0, "a_melee3"),
            // +3 Minion
            mk_amu("mn1", 3, 0, 0, 0, 0.0, 0.0, 35.0, 5.5, "a_minion3"),
            mk_amu("mn2", 3, 0, 0, 0, 0.0, 35.0, 40.0, 7.0, "a_minion3"),
            mk_amu("mn3", 3, 0, 0, 0, 45.0, 40.0, 40.0, 24.0, "a_minion3"),
            mk_amu("mn4", 3, 0, 0, 0, 55.0, 50.0, 45.0, 34.0, "a_minion3"),
            // +3 Proj
            mk_amu("pr1", 0, 0, 0, 3, 0.0, 0.0, 35.0, 4.5, "a_proj3"),
            mk_amu("pr2", 0, 0, 0, 3, 0.0, 35.0, 40.0, 6.0, "a_proj3"),
            mk_amu("pr3", 0, 0, 0, 3, 45.0, 40.0, 40.0, 19.0, "a_proj3"),
            mk_amu("pr4", 0, 0, 0, 3, 55.0, 50.0, 45.0, 27.0, "a_proj3"),
            // 0-Skill Spirit 45..62 (fractured/Spirit bases -> 2.5..6.5d)
            mk_amu("s0_1", 0, 0, 0, 0, 45.0, 0.0, 20.0, 2.5, "a_spirit45"),
            mk_amu("s0_2", 0, 0, 0, 0, 48.0, 0.0, 30.0, 3.2, "a_spirit45"),
            mk_amu("s0_3", 0, 0, 0, 0, 50.0, 0.0, 35.0, 3.8, "a_spirit45"),
            mk_amu("s0_4", 0, 0, 0, 0, 55.0, 30.0, 40.0, 5.0, "a_spirit45"),
            mk_amu("s0_5", 0, 0, 0, 0, 62.0, 45.0, 40.0, 6.5, "a_spirit45"),
        ];

        let val = LiveSurfaceValuator::from_listings("Amulet", listings);

        // covers_item: true for all SLOT_AMULET, false for other slots
        let meta_amu = ItemMeta {
            slot_id: SLOT_AMULET,
            ilvl: 82,
            ..ItemMeta::default()
        };
        let mut meta_solar = meta_amu;
        meta_solar.extra_bonus[5] = 15.0; // Solar Amulet +15 Spirit implicit
        assert!(val.covers_item(&meta_amu), "must cover standard Amulet");
        assert!(val.covers_item(&meta_solar), "must cover Solar Amulet");
        assert!(
            !val.covers_item(&ItemMeta {
                slot_id: SLOT_BOOTS,
                sockets: 2,
                ..ItemMeta::default()
            }),
            "must reject non-Amulet slot"
        );

        // strata_summaries lists all 5 strata cleanly
        let summaries = val.strata_summaries();
        let labels: Vec<&str> = summaries.iter().map(|s| s.label.as_str()).collect();
        assert_eq!(
            labels,
            vec![
                "+3 Minion",
                "+3 Spell",
                "+3 Melee",
                "+3 Proj",
                "0 Skill (Spirit)",
            ]
        );

        // 4. Evaluate states & verify strict monotonicity:
        //    +3 Spell + 50 Spirit > +3 Spell + 0 Spirit > 50 Spirit base > 0 Spirit junk
        let st_spell3_sp50 = CraftState::from_slice(&[
            pack_mod(0, FAM_GOOD_SPIRIT, 2, 75, 35, 0), // + 15 implicit Solar = 50 Spirit!
            pack_mod(0, FAM_PCT_ES, 2, 70, 45, 0),
            pack_mod(1, FAM_SPELL_LVL, 1, 75, 3, FLG_FRAC),
            pack_mod(1, FAM_GOOD_RES_T1, 1, 75, 42, 0),
        ]);
        let st_spell3_sp50_no_es = CraftState::from_slice(&[
            pack_mod(0, FAM_GOOD_SPIRIT, 2, 75, 35, 0),
            pack_mod(1, FAM_SPELL_LVL, 1, 75, 3, FLG_FRAC),
            pack_mod(1, FAM_GOOD_RES_T1, 1, 75, 42, 0),
        ]);
        let st_spell3_sp0 = CraftState::from_slice(&[
            pack_mod(0, FAM_PCT_ES, 2, 70, 45, 0),
            pack_mod(1, FAM_SPELL_LVL, 1, 75, 3, 0),
            pack_mod(1, FAM_GOOD_RES_T1, 1, 75, 42, 0),
        ]);
        let st_spell2_sp0 = CraftState::from_slice(&[
            pack_mod(0, FAM_PCT_ES, 2, 70, 45, 0),
            pack_mod(1, FAM_SPELL_LVL, 2, 55, 2, 0),
            pack_mod(1, FAM_GOOD_RES_T1, 1, 75, 42, 0),
        ]);
        let st_spirit50_base = CraftState::from_slice(&[
            pack_mod(0, FAM_GOOD_SPIRIT, 1, 80, 50, FLG_FRAC),
            pack_mod(1, FAM_GOOD_RES, 3, 50, 32, 0),
        ]);
        let st_junk = CraftState::from_slice(&[
            pack_mod(1, FAM_GOOD_RES, 4, 30, 20, 0),
        ]);

        let (_, v_sp3_50) = val.eval_state(&st_spell3_sp50, &meta_solar);
        let (_, v_sp3_50_no_es) = val.eval_state(&st_spell3_sp50_no_es, &meta_solar);
        let (_, v_sp3_0) = val.eval_state(&st_spell3_sp0, &meta_amu);
        let (_, v_spirit50) = val.eval_state(&st_spirit50_base, &meta_amu);
        let (_, v_junk) = val.eval_state(&st_junk, &meta_amu);

        assert!(
            v_sp3_50 > v_sp3_0 + 15.0,
            "+3 Spell + 50 Spirit ({v_sp3_50:.2}d) must strongly exceed +3 Spell + 0 Spirit ({v_sp3_0:.2}d)"
        );
        assert!(
            v_sp3_50 > v_sp3_50_no_es + 2.0,
            "+3 Spell + 50 Spirit + 45% Max ES ({v_sp3_50:.2}d) must exceed 0% ES ({v_sp3_50_no_es:.2}d)"
        );
        assert!(
            v_sp3_0 > v_spirit50 + 1.5,
            "+3 Spell + 0 Spirit ({v_sp3_0:.2}d) must exceed 50 Spirit 0-skill base ({v_spirit50:.2}d)"
        );
        assert!(
            v_spirit50 > v_junk * 5.0 && v_spirit50 >= 2.5,
            "50 Spirit fractured base ({v_spirit50:.2}d) must strongly exceed 0 Spirit junk ({v_junk:.2}d)"
        );
        assert!(
            val.eval_state_checked(&st_spell2_sp0, &meta_amu).is_none(),
            "unobserved +2 Spell tier (0 live comps) MUST return None (GBDT fallback), never invent 0.35*m3!"
        );

        // Verify +3 Proj, +3 Melee, and +3 Minion also scale monotonically with Spirit
        let st_proj3_0 = CraftState::from_slice(&[
            pack_mod(0, FAM_PCT_ES, 2, 70, 40, 0),
            pack_mod(1, FAM_PROJ_LVL, 1, 75, 3, 0),
            pack_mod(1, FAM_GOOD_RES_T1, 1, 75, 40, 0),
        ]);
        let st_proj3_50 = CraftState::from_slice(&[
            pack_mod(0, FAM_GOOD_SPIRIT, 1, 80, 50, 0),
            pack_mod(0, FAM_PCT_ES, 2, 70, 40, 0),
            pack_mod(1, FAM_PROJ_LVL, 1, 75, 3, 0),
            pack_mod(1, FAM_GOOD_RES_T1, 1, 75, 40, 0),
        ]);
        let st_proj3_50_bare = CraftState::from_slice(&[
            pack_mod(0, FAM_GOOD_SPIRIT, 1, 80, 50, 0),
            pack_mod(1, FAM_PROJ_LVL, 1, 75, 3, 0),
        ]);
        let (_, v_pr0) = val.eval_state(&st_proj3_0, &meta_amu);
        let (_, v_pr50) = val.eval_state(&st_proj3_50, &meta_amu);
        let (_, v_pr50_bare) = val.eval_state(&st_proj3_50_bare, &meta_amu);
        assert!(
            v_pr50 > v_pr0 + 10.0,
            "+3 Proj + 50 Spirit ({v_pr50:.2}d) must exceed +3 Proj + 0 Spirit ({v_pr0:.2}d)"
        );
        assert!(
            v_pr50 > v_pr50_bare + 5.0 && v_pr50_bare > v_pr0,
            "finished +3 Proj + 50 Spirit ({v_pr50:.2}d) > bare +3 Proj + 50 Spirit ({v_pr50_bare:.2}d) > +3 Proj + 0 Spirit ({v_pr0:.2}d)"
        );

        let st_melee3_0 = CraftState::from_slice(&[
            pack_mod(0, FAM_PCT_ES, 2, 70, 35, 0),
            pack_mod(1, FAM_MELEE_LVL, 1, 75, 3, 0),
            pack_mod(1, FAM_GOOD_RES_T1, 1, 75, 40, 0),
        ]);
        let st_melee3_50 = CraftState::from_slice(&[
            pack_mod(0, FAM_GOOD_SPIRIT, 1, 80, 50, 0),
            pack_mod(0, FAM_PCT_ES, 2, 70, 35, 0),
            pack_mod(1, FAM_MELEE_LVL, 1, 75, 3, 0),
            pack_mod(1, FAM_GOOD_RES_T1, 1, 75, 40, 0),
        ]);
        let (_, v_me0) = val.eval_state(&st_melee3_0, &meta_amu);
        let (_, v_me50) = val.eval_state(&st_melee3_50, &meta_amu);
        assert!(
            v_me50 > v_me0 + 8.0,
            "+3 Melee + 50 Spirit ({v_me50:.2}d) must exceed +3 Melee + 0 Spirit ({v_me0:.2}d)"
        );

        let st_minion3_0 = CraftState::from_slice(&[
            pack_mod(0, FAM_PCT_ES, 2, 70, 40, 0),
            pack_mod(1, FAM_MINION, 1, 75, 3, 0),
            pack_mod(1, FAM_GOOD_RES_T1, 1, 75, 40, 0),
        ]);
        let st_minion3_50 = CraftState::from_slice(&[
            pack_mod(0, FAM_GOOD_SPIRIT, 1, 80, 50, 0),
            pack_mod(0, FAM_PCT_ES, 2, 70, 40, 0),
            pack_mod(1, FAM_MINION, 1, 75, 3, 0),
            pack_mod(1, FAM_GOOD_RES_T1, 1, 75, 40, 0),
        ]);
        let (_, v_mn0) = val.eval_state(&st_minion3_0, &meta_amu);
        let (_, v_mn50) = val.eval_state(&st_minion3_50, &meta_amu);
        assert!(
            v_mn50 > v_mn0 + 10.0,
            "+3 Minion + 50 Spirit ({v_mn50:.2}d) must exceed +3 Minion + 0 Spirit ({v_mn0:.2}d)"
        );

        // 5. Verify matching_comps returns stratum-appropriate listings
        let spell_comps = val.matching_comps(&st_spell3_sp50, &meta_solar, 3);
        assert!(!spell_comps.is_empty(), "must return +3 Spell comps");
        assert!(
            spell_comps.iter().all(|c| c.spell_skills == 3),
            "all +3 Spell matching_comps must carry spell_skills == 3"
        );
        assert!(
            spell_comps.iter().any(|c| c.proj_es >= 35.0),
            "closest comps for +3 Spell + 50 Spirit must include high-Spirit comps"
        );
        let spirit_comps = val.matching_comps(&st_spirit50_base, &meta_amu, 3);
        assert!(!spirit_comps.is_empty(), "must return 0-skill Spirit comps");
        assert!(
            spirit_comps
                .iter()
                .all(|c| c.spell_skills == 0 && c.minion_skills == 0 && c.proj_es >= 45.0),
            "all 50 Spirit base comps must be 0-skill with >=45 Spirit"
        );
    }

    #[test]
    fn boots_1s_covered_by_live_surface_and_never_inflates_dusk_spark() {
        let mut listings = vec![
            make_listing("b2_1", 250.0, 30, true, 60.0, 12.0),
            make_listing("b2_2", 260.0, 30, true, 65.0, 14.0),
            make_listing("b2_3", 240.0, 30, true, 55.0, 11.0),
            make_listing("b2_4", 270.0, 30, true, 70.0, 15.0),
            make_listing("b2_nh1", 250.0, 35, false, 60.0, 9.0),
            make_listing("b2_nh2", 260.0, 35, false, 65.0, 10.0),
            make_listing("b2_nh3", 240.0, 35, false, 55.0, 8.0),
            make_listing("b2_nh4", 270.0, 35, false, 70.0, 11.0),
        ];
        // Live 1S 30% MS 220-260 ES boots sit at 2-5c (~0.10-0.22d)
        for (idx, (es, px)) in [(230.0, 0.12), (245.0, 0.16), (255.0, 0.20), (265.0, 0.25)]
            .into_iter()
            .enumerate()
        {
            let mut l = make_listing(&format!("s1_{idx}"), es, 30, false, 65.0, px);
            l.sockets = 1;
            l.source_query = "s1_ms30_es170".into();
            listings.push(l);
        }
        let val = LiveSurfaceValuator::from_listings("Boots (INT)", listings);
        let meta_1s = ItemMeta {
            slot_id: SLOT_BOOTS,
            base_es: 80,
            ilvl: 80,
            sockets: 1,
            quality: 0,
            ..ItemMeta::default()
        };
        assert!(val.covers_item(&meta_1s), "Boots (INT) LiveSurfaceValuator must cover 1S boots instead of GBDT fallback");

        // Dusk Spark as-is (1S, 0% MS, 250 ES proj) -> vendor/1c salvage (<= 0.05d)
        let st_0ms = CraftState::from_slice(&[
            pack_mod(0, FAM_PCT_ES, 1, 65, 95, 0),
            pack_mod(0, FAM_FLAT_ES, 7, 1, 15, 0),
            pack_mod(1, FAM_GOOD_RES, 3, 60, 31, 0),
            pack_mod(1, FAM_GOOD_RES, 2, 71, 40, 0),
        ]);
        let (_, v_0ms) = val.eval_state(&st_0ms, &meta_1s);
        assert!(v_0ms <= 0.05, "1S 0% MS Dusk Spark must stay <= 0.05d, got {v_0ms:.3}d");

        // Dusk Spark even after Eldra CBF + Hysteria 30% MS on 1S -> stays realistic (< 0.45d, NOT 2.36d GBDT hallucination!)
        let st_30ms_cbf = CraftState::from_slice(&[
            pack_mod(0, FAM_PCT_ES, 1, 65, 95, 0),
            pack_mod(0, FAM_MS, 2, 65, 30, FLG_CRAFTED),
            pack_mod(1, FAM_GOOD_RES, 2, 71, 40, 0),
            pack_mod(1, FAM_ELDRA_S, 1, 65, 2, FLG_FRAC),
        ]);
        let (_, v_30ms) = val.eval_state(&st_30ms_cbf, &meta_1s);
        assert!(
            v_30ms < 0.55,
            "1S 30% MS 250 ES CBF boot must stay < 0.55d (not 2.36d GBDT hallucination!), got {v_30ms:.3}d"
        );
    }

    #[test]
    fn two_hand_sword_surface_queries_parsing_covers_and_monotonic_valuation() {
        assert!(is_live_surface_supported("Two-Hand Sword"));
        assert!(is_live_surface_supported("two_hand_sword"));
        assert!(is_live_surface_supported("2h sword"));
        assert_eq!(SUPPORTED_SURFACE_SLOTS.len(), 18);

        // 1. Verify Trade2 query construction: weapon.twosword, securable, price asc, <= 4 verified stat filters
        let specs = two_hand_sword_query_specs();
        assert_eq!(specs.len(), 7);
        let tags: Vec<&str> = specs.iter().map(|s| s.tag).collect();
        assert_eq!(
            tags,
            vec![
                "tws_2s_pdps650_melee4",
                "tws_2s_pdps550_atk3",
                "tws_2s_pdps700_atk3",
                "tws_2s_pdps850",
                "tws_3s_pdps700",
                "tws_2s_pdps550_noskill",
                "tws_2s_pdps700_base",
            ]
        );
        let allowed_ids: HashSet<&str> = [
            "explicit.stat_3035140377",
            "crafted.stat_3035140377",
            "explicit.stat_9187492",
            "fractured.stat_9187492",
        ]
        .into_iter()
        .collect();
        for spec in &specs {
            assert_eq!(spec.body["query"]["status"]["option"], "securable");
            assert_eq!(spec.body["sort"]["price"], "asc");
            assert_eq!(
                spec.body["query"]["filters"]["type_filters"]["filters"]["category"]["option"],
                "weapon.twosword"
            );
            assert_eq!(
                spec.body["query"]["filters"]["type_filters"]["filters"]["rarity"]["option"],
                "nonunique"
            );
            assert!(
                spec.body["query"]["filters"]["equipment_filters"]["filters"]["pdps"]["min"]
                    .as_u64()
                    .is_some_and(|v| v >= 550)
            );
            let mut n_stat_filters = 0usize;
            if let Some(groups) = spec.body["query"]["stats"].as_array() {
                for g in groups {
                    if let Some(fs) = g["filters"].as_array() {
                        n_stat_filters += fs.len();
                        for f in fs {
                            let id = f["id"].as_str().unwrap_or("");
                            assert!(
                                allowed_ids.contains(id),
                                "2H Sword query {} used unverified stat id '{}'",
                                spec.tag,
                                id
                            );
                        }
                    }
                }
            }
            assert!(
                n_stat_filters <= 4,
                "2H Sword query {} exceeded 4 unauth stat filters: {}",
                spec.tag,
                n_stat_filters
            );
        }

        // 2. Verify Trade2 JSON parsing on a 2H Sword with pDPS, 2S, +3 Attack (crafted Battle), and Ready Stance
        let entry = serde_json::json!({
            "id": "tws_1",
            "item": {
                "name": "Brimstone Edge",
                "baseType": "Vicious Greatsword",
                "ilvl": 82,
                "sockets": [{"group": 0, "type": "rune"}, {"group": 0, "type": "rune"}],
                "corrupted": false,
                "extended": { "dps": 765.0, "pdps": 740.0, "subcategories": ["twosword"] },
                "explicitMods": [
                    { "description": "182% increased Physical Damage", "domain": "explicit" },
                    { "description": "22% increased Attack Speed", "domain": "explicit" },
                    { "description": "+3 to Level of all Attack Skills", "domain": "crafted" },
                    { "description": "Attacks from Ready Stance deal 95% increased Damage", "domain": "desecrated" }
                ]
            },
            "listing": { "indexed": "2026-12-21T10:00:00Z", "price": { "amount": 38.0, "currency": "divine" } }
        });
        let parsed = parse_trade2_surface_entry(&entry, 22.5, 250.0, "tws_2s_pdps700_skill")
            .expect("parse 2H Sword entry");
        assert_eq!(parsed.sockets, 2);
        assert_eq!(parsed.proj_es, 740.0);
        assert_eq!(parsed.melee_skills, 3);
        assert!(parsed.has_ready_stance());
        assert!(parsed.eff_res_score >= 120.0);

        // 3. Build offline Two-Hand Sword surface across pDPS 550..900, 2S/3S, and +0/+3/+5 skills
        let mk_sw = |id: &str, socks: u8, pdps: f64, skill: u8, ready: f64, price: f64, q: &str| {
            let eff = compute_two_hand_sword_suffix_score(18.0, 20.0, 0.0, ready, 0.0);
            SurfaceListing {
                id: id.into(),
                name: format!("Sword {id}"),
                base_type: "Vicious Greatsword".into(),
                ilvl: 82,
                sockets: socks,
                ms: 0,
                has_horror: false,
                has_cbf: false,
                has_chill_imm: false,
                has_cb_imm: false,
                has_grenade: false,
                listed_es: pdps,
                proj_es: pdps,
                ele_res: 0.0,
                chaos_res: 0.0,
                int_attr: 0.0,
                rarity: 0.0,
                minion_skills: 0,
                spell_skills: 0,
                melee_skills: skill,
                proj_skills: 0,
                cast_speed: 0.0,
                atk_speed: 18.0,
                es_recharge: 0.0,
                crit_score: 20.0,
                more_spell_dmg: 0.0,
                flat_atk_dmg: ready,
                spirit: 0.0,
                quality: 20,
                eff_res_score: eff,
                fractured: false,
                crafted: skill == 3,
                desecrated: ready > 0.0,
                corrupted: false,
                price_amount: price,
                price_currency: "divine".into(),
                price_div: price,
                price_label: format!("{price:.1}d"),
                indexed_utc: String::new(),
                key_stats: format!("{pdps:.0} pDPS · {socks}S · +{skill} Melee"),
                source_query: q.into(),
            }
        };
        let listings = vec![
            // 2S +3 Attack across 550..850 pDPS
            mk_sw("s1", 2, 560.0, 3, 0.0, 4.0, "tws_2s_pdps550_skill"),
            mk_sw("s2", 2, 600.0, 3, 0.0, 6.0, "tws_2s_pdps550_skill"),
            mk_sw("s3", 2, 700.0, 3, 0.0, 18.0, "tws_2s_pdps700_skill"),
            mk_sw("s4", 2, 740.0, 3, 0.0, 24.0, "tws_2s_pdps700_skill"),
            mk_sw("s5", 2, 820.0, 3, 0.0, 38.0, "tws_2s_pdps850"),
            mk_sw("s6", 2, 870.0, 3, 0.0, 52.0, "tws_2s_pdps850"),
            // 2S +5 Melee
            mk_sw("m1", 2, 700.0, 5, 0.0, 26.0, "tws_2s_pdps700_skill"),
            mk_sw("m2", 2, 730.0, 5, 0.0, 32.0, "tws_2s_pdps700_skill"),
            mk_sw("m3", 2, 760.0, 5, 0.0, 38.0, "tws_2s_pdps700_skill"),
            mk_sw("m4", 2, 810.0, 5, 0.0, 50.0, "tws_2s_pdps850"),
            // 3S +3 Attack
            mk_sw("t1", 3, 710.0, 3, 0.0, 36.0, "tws_3s_pdps700"),
            mk_sw("t2", 3, 740.0, 3, 0.0, 44.0, "tws_3s_pdps700"),
            mk_sw("t3", 3, 780.0, 3, 0.0, 56.0, "tws_3s_pdps700"),
            mk_sw("t4", 3, 820.0, 3, 0.0, 70.0, "tws_3s_pdps700"),
            // 2S 0-Skill
            mk_sw("n1", 2, 580.0, 0, 0.0, 1.5, "tws_2s_pdps550_noskill"),
            mk_sw("n2", 2, 660.0, 0, 0.0, 4.0, "tws_2s_pdps550_noskill"),
            mk_sw("n3", 2, 720.0, 0, 0.0, 9.0, "tws_2s_pdps550_noskill"),
            mk_sw("n4", 2, 760.0, 0, 0.0, 12.0, "tws_2s_pdps550_noskill"),
        ];
        let val = LiveSurfaceValuator::from_listings("Two-Hand Sword", listings);

        let meta_low = ItemMeta {
            slot_id: SLOT_TWO_HAND_SWORD,
            base_es: 580,
            base_ev: 580,
            ilvl: 82,
            sockets: 2,
            quality: 20,
            ..ItemMeta::default()
        };
        let meta_hi = ItemMeta {
            base_es: 760,
            base_ev: 760,
            ..meta_low
        };
        let meta_3s = ItemMeta {
            sockets: 3,
            ..meta_hi
        };
        assert!(val.covers_item(&meta_low));
        assert!(val.covers_item(&meta_3s));

        let st_atk3 = CraftState::from_slice(&[
            pack_mod(1, FAM_MELEE_LVL, 1, 82, 3, FLG_CRAFTED),
            pack_mod(1, FAM_ATK_SPEED, 1, 77, 18, 0),
        ]);
        let st_melee5 = CraftState::from_slice(&[
            pack_mod(1, FAM_MELEE_LVL, 1, 82, 5, 0),
            pack_mod(1, FAM_ATK_SPEED, 1, 77, 18, 0),
        ]);

        let (_, v_580_atk3) = val.eval_state(&st_atk3, &meta_low);
        let (_, v_760_atk3) = val.eval_state(&st_atk3, &meta_hi);
        let (_, v_760_melee5) = val.eval_state(&st_melee5, &meta_hi);
        let (_, v_760_3s) = val.eval_state(&st_atk3, &meta_3s);

        assert!(
            v_760_atk3 > v_580_atk3 + 10.0,
            "760 pDPS +3 Atk ({v_760_atk3}d) must strongly outprice 580 pDPS +3 Atk ({v_580_atk3}d)"
        );
        assert!(
            v_760_melee5 > v_760_atk3,
            "760 pDPS +5 Melee ({v_760_melee5}d) must beat +3 Attack ({v_760_atk3}d)"
        );
        assert!(
            v_760_3s > v_760_atk3 + 10.0,
            "3S 760 pDPS ({v_760_3s}d) must strongly beat 2S 760 pDPS ({v_760_atk3}d)"
        );
        assert!(!val.matching_comps(&st_atk3, &meta_hi, 3).is_empty());
        assert!(!val.strata_summaries().is_empty());
    }

    #[test]
    fn crossbow_surface_queries_parsing_covers_and_monotonic_650_vs_450_dps_proj5() {
        assert!(is_live_surface_supported("Crossbow"));
        assert!(is_live_surface_supported("crossbows"));
        assert!(is_live_surface_supported("xbow"));

        // 1. Verify Trade2 query construction: weapon.crossbow, securable, price asc, <= 4 verified stat filters
        let specs = crossbow_query_specs();
        assert_eq!(specs.len(), 7);
        let tags: Vec<&str> = specs.iter().map(|s| s.tag).collect();
        assert_eq!(
            tags,
            vec![
                "xb_2s_dps450_proj5",
                "xb_2s_dps450_proj5_grenade",
                "xb_2s_dps600_proj5",
                "xb_2s_dps750_proj5",
                "xb_2s_dps600_proj5_desec",
                "xb_2s_dps600_noproj",
                "xb_2s_i81_base",
            ]
        );
        let allowed_ids: HashSet<&str> = [
            "explicit.stat_1202301673",
            "fractured.stat_1202301673",
            "desecrated.stat_538981065",
            "desecrated.stat_2250681686",
        ]
        .into_iter()
        .collect();
        for spec in &specs {
            assert_eq!(spec.body["query"]["status"]["option"], "securable");
            assert_eq!(spec.body["sort"]["price"], "asc");
            assert_eq!(
                spec.body["query"]["filters"]["type_filters"]["filters"]["category"]["option"],
                "weapon.crossbow"
            );
            assert_eq!(
                spec.body["query"]["filters"]["type_filters"]["filters"]["rarity"]["option"],
                "nonunique"
            );
            if spec.tag == "xb_2s_i81_base" {
                assert!(
                    spec.body["query"]["filters"]["misc_filters"]["filters"]["ilvl"]["min"]
                        .as_u64()
                        .is_some_and(|v| v >= 81)
                );
            } else {
                assert!(
                    spec.body["query"]["filters"]["equipment_filters"]["filters"]["dps"]["min"]
                        .as_u64()
                        .is_some_and(|v| v >= 450)
                );
            }
            let mut n_stat_filters = 0usize;
            if let Some(groups) = spec.body["query"]["stats"].as_array() {
                for g in groups {
                    if let Some(fs) = g["filters"].as_array() {
                        n_stat_filters += fs.len();
                        for f in fs {
                            let id = f["id"].as_str().unwrap_or("");
                            assert!(
                                allowed_ids.contains(id),
                                "Crossbow query {} used unverified stat id '{}'",
                                spec.tag,
                                id
                            );
                        }
                    }
                }
            }
            assert!(
                n_stat_filters <= 4,
                "Crossbow query {} exceeded 4 unauth stat filters: {}",
                spec.tag,
                n_stat_filters
            );
        }

        // 2. Verify Trade2 JSON parsing on a Crossbow with 670 DPS, 2S, +5 Proj, and Grenade Cooldown
        let entry = serde_json::json!({
            "id": "xb_1",
            "item": {
                "name": "Honour Core",
                "baseType": "Infernal Crossbow",
                "ilvl": 82,
                "sockets": [{"group": 0, "type": "rune"}, {"group": 0, "type": "rune"}],
                "corrupted": false,
                "extended": { "dps": 672.0, "pdps": 280.0, "subcategories": ["crossbow"] },
                "explicitMods": [
                    { "description": "Adds 117 to 182 Fire Damage", "domain": "explicit" },
                    { "description": "+5 to Level of all Projectile Skills", "domain": "explicit" },
                    { "description": "Grenade Skills have +1 Cooldown Uses", "domain": "desecrated" }
                ]
            },
            "listing": { "indexed": "2026-12-21T10:00:00Z", "price": { "amount": 28.0, "currency": "divine" } }
        });
        let parsed = parse_trade2_surface_entry(&entry, 22.5, 250.0, "xb_2s_dps600_proj5_desec")
            .expect("parse Crossbow entry");
        assert_eq!(parsed.sockets, 2);
        // Un-runed 2S Crossbow (listed 672 DPS, 280 pDPS) normalizes to Q20 + 2x 18% Iron Runes (+36% phys -> ~773 DPS)
        assert_eq!(parsed.listed_es, 672.0);
        assert!(
            parsed.proj_es >= 750.0 && parsed.proj_es <= 785.0,
            "2S un-runed Crossbow should normalize to Q20 + 2x Iron Runes, got {}",
            parsed.proj_es
        );
        assert_eq!(parsed.proj_skills, 5);
        assert!(parsed.has_grenade_mod());
        assert!(parsed.eff_res_score >= 60.0);

        // When 2x 18% Iron Runes are ALREADY socketed, normalization preserves exact 672 DPS without double-counting
        let mut entry_runed = entry.clone();
        entry_runed["item"]["runeMods"] = serde_json::json!([
            "18% increased Physical Damage",
            "18% increased Physical Damage"
        ]);
        let parsed_runed =
            parse_trade2_surface_entry(&entry_runed, 22.5, 250.0, "xb_2s_dps600_proj5_desec")
                .expect("parse runed Crossbow entry");
        assert_eq!(parsed_runed.proj_es, 672.0);

        // 3. Build offline Crossbow surface matching live PoE2 1.0 market cliff:
        //    450-500 DPS +5 Proj (~1-2d) vs 650+ DPS +5 Proj (~15-22d) vs +Grenade (~30-42d)
        let mk_xb = |id: &str, dps: f64, proj: u8, grenade: f64, price: f64, q: &str| {
            let eff = compute_crossbow_suffix_score(0.0, 0.0, 20.0, grenade, 0.0);
            SurfaceListing {
                id: id.into(),
                name: format!("Xbow {id}"),
                base_type: "Infernal Crossbow".into(),
                ilvl: 82,
                sockets: 2,
                ms: 0,
                has_horror: false,
                has_cbf: false,
                has_chill_imm: false,
                has_cb_imm: false,
                has_grenade: grenade > 0.0,
                listed_es: dps,
                proj_es: dps,
                ele_res: 0.0,
                chaos_res: 0.0,
                int_attr: 20.0,
                rarity: 0.0,
                minion_skills: 0,
                spell_skills: 0,
                melee_skills: 0,
                proj_skills: proj,
                cast_speed: 0.0,
                atk_speed: 0.0,
                es_recharge: 0.0,
                crit_score: 0.0,
                more_spell_dmg: 0.0,
                flat_atk_dmg: grenade,
                spirit: 0.0,
                quality: 20,
                eff_res_score: eff,
                fractured: false,
                crafted: false,
                desecrated: grenade > 0.0,
                corrupted: false,
                price_amount: price,
                price_currency: "divine".into(),
                price_div: price,
                price_label: format!("{price:.1}d"),
                indexed_utc: String::new(),
                key_stats: if grenade > 0.0 {
                    format!("{dps:.0} DPS · +{proj} Proj · Grenade")
                } else {
                    format!("{dps:.0} DPS · +{proj} Proj")
                },
                source_query: q.into(),
            }
        };
        let listings = vec![
            // 450..780 DPS +5 Proj (no Grenade)
            mk_xb("x1", 450.0, 5, 0.0, 1.0, "xb_2s_dps450_proj5"),
            mk_xb("x2", 470.0, 5, 0.0, 1.4, "xb_2s_dps450_proj5"),
            mk_xb("x3", 500.0, 5, 0.0, 2.2, "xb_2s_dps450_proj5"),
            mk_xb("x4", 620.0, 5, 0.0, 13.0, "xb_2s_dps600_proj5"),
            mk_xb("x5", 660.0, 5, 0.0, 17.0, "xb_2s_dps600_proj5"),
            mk_xb("x6", 700.0, 5, 0.0, 22.0, "xb_2s_dps600_proj5"),
            mk_xb("x7", 760.0, 5, 0.0, 34.0, "xb_2s_dps750_proj5"),
            mk_xb("x8", 800.0, 5, 0.0, 44.0, "xb_2s_dps750_proj5"),
            // 620..760 DPS +5 Proj + Grenade
            mk_xb("g1", 630.0, 5, 65.0, 26.0, "xb_2s_dps600_proj5_desec"),
            mk_xb("g2", 665.0, 5, 65.0, 32.0, "xb_2s_dps600_proj5_desec"),
            mk_xb("g3", 700.0, 5, 65.0, 38.0, "xb_2s_dps600_proj5_desec"),
            mk_xb("g4", 750.0, 5, 65.0, 48.0, "xb_2s_dps600_proj5_desec"),
            // 0-Proj baseline
            mk_xb("n1", 620.0, 0, 0.0, 2.5, "xb_2s_dps600_noproj"),
            mk_xb("n2", 660.0, 0, 0.0, 4.0, "xb_2s_dps600_noproj"),
            mk_xb("n3", 710.0, 0, 0.0, 6.0, "xb_2s_dps600_noproj"),
            mk_xb("n4", 760.0, 0, 0.0, 9.0, "xb_2s_dps600_noproj"),
        ];
        let val = LiveSurfaceValuator::from_listings("Crossbow", listings);

        let meta_450 = ItemMeta {
            slot_id: SLOT_CROSSBOW,
            base_es: 450,
            base_ev: 220,
            base_ar: 230,
            ilvl: 82,
            sockets: 2,
            quality: 20,
            ..ItemMeta::default()
        };
        let meta_660 = ItemMeta {
            base_es: 660,
            base_ev: 300,
            base_ar: 360,
            ..meta_450
        };
        assert!(val.covers_item(&meta_450));
        assert!(val.covers_item(&meta_660));

        let st_proj5 = CraftState::from_slice(&[
            pack_mod(1, FAM_PROJ_LVL, 1, 81, 5, 0),
            pack_mod(1, FAM_GOOD_INT, 2, 66, 20, 0),
        ]);
        let st_proj5_grenade = CraftState::from_slice(&[
            pack_mod(0, FAM_BOW_PROJ_DMG, 1, 65, 60, 0),
            pack_mod(1, FAM_PROJ_LVL, 1, 81, 5, 0),
            pack_mod(1, FAM_GOOD_INT, 2, 66, 20, 0),
        ]);

        let (_, v_450_p5) = val.eval_state(&st_proj5, &meta_450);
        let (_, v_660_p5) = val.eval_state(&st_proj5, &meta_660);
        let (_, v_660_p5_grenade) = val.eval_state(&st_proj5_grenade, &meta_660);

        assert!(
            v_660_p5 > v_450_p5 + 10.0,
            "660 DPS +5 Proj ({v_660_p5}d) MUST strongly outprice 450 DPS +5 Proj ({v_450_p5}d)"
        );
        assert!(
            v_660_p5_grenade > v_660_p5 + 8.0,
            "660 DPS +5 Proj + Grenade ({v_660_p5_grenade}d) MUST outprice raw 660 DPS +5 Proj ({v_660_p5}d)"
        );
        assert!(!val.matching_comps(&st_proj5, &meta_660, 3).is_empty());
        assert!(!val.strata_summaries().is_empty());
    }

    #[test]
    fn wave2b_mid_warm_429_preserves_unfetched_previous_strata() {
        let prev = LiveSlotSurface {
            schema_version: LIVE_SURFACE_SCHEMA_VERSION,
            league: "Conquerors of Wraeclast".into(),
            slot_key: "Focus".into(),
            slot_id: SLOT_FOCUS,
            fetched_at_utc: "2026-12-21T00:00:00Z".into(),
            fetched_at_epoch_s: 1_700_000_000,
            chaos_per_div: 22.5,
            ex_per_div: 250.0,
            queries: vec![
                SurfaceQueryMeta {
                    tag: "f_m1_es200".into(),
                    total_matches: 100,
                    fetched_count: 1,
                    search_id: "old_m1".into(),
                },
                SurfaceQueryMeta {
                    tag: "f_es240_noskill".into(),
                    total_matches: 200,
                    fetched_count: 1,
                    search_id: "old_noskill".into(),
                },
            ],
            listings: vec![
                SurfaceListing {
                    source_query: "f_m1_es200".into(),
                    ..make_focus_listing("old_m1_1", 1, 0, 260.0, 45.0, 0.0, 4.0)
                },
                SurfaceListing {
                    source_query: "f_es240_noskill".into(),
                    ..make_focus_listing("old_ns_1", 0, 0, 320.0, 60.0, 0.0, 1.5)
                },
            ],
            clean_base_floor_by_base: HashMap::new(),
        };

        // Simulate warming query 1 (`f_m1_es200`) succeeding and query 2 (`f_es240_noskill`) aborting on 429!
        let fresh_listings = vec![SurfaceListing {
            source_query: "f_m1_es200".into(),
            ..make_focus_listing("new_m1_1", 1, 0, 270.0, 50.0, 0.0, 5.0)
        }];
        let fresh_queries = vec![SurfaceQueryMeta {
            tag: "f_m1_es200".into(),
            total_matches: 120,
            fetched_count: 1,
            search_id: "new_m1".into(),
        }];
        let mut completed = HashSet::new();
        completed.insert("f_m1_es200".to_string());

        let (merged_l, merged_q) =
            merge_surface_with_previous(&fresh_listings, &fresh_queries, Some(&prev), &completed);
        let ids: HashSet<&str> = merged_l.iter().map(|l| l.id.as_str()).collect();
        assert!(ids.contains("new_m1_1"), "must keep newly fetched listing");
        assert!(
            ids.contains("old_ns_1"),
            "429 abort MUST preserve un-fetched Pure-ES stratum from previous surface!"
        );
        assert!(
            !ids.contains("old_m1_1"),
            "completed query's stale listing should be replaced by fresh data"
        );
        assert!(
            merged_q.iter().any(|q| q.tag == "f_es240_noskill"),
            "must preserve un-fetched query metadata"
        );
    }

    #[test]
    fn wave2b_multi_window_ggg_rate_limit_parser_respects_60s_and_300s_windows() {
        let mut hdrs: HashMap<&str, &str> = HashMap::new();
        hdrs.insert("x-rate-limit-ip", "5:10:60,15:60:120,30:300:600");
        hdrs.insert("x-rate-limit-ip-state", "1:10:0,14:60:0,5:300:0");
        hdrs.insert("x-rate-limit-account", "12:60:60,25:300:600");
        hdrs.insert("x-rate-limit-account-state", "12:60:0,24:300:0");

        // Account rule at 24/25 on 300s window -> MUST NOT cap at 12s!
        let (ra, pace_ms) = parse_rate_limit_header_pairs(
            Some("ip,account"),
            Some("45"),
            |k| hdrs.get(k).copied(),
        );
        assert_eq!(ra, Some(45));
        assert!(
            pace_ms >= 300_000,
            "24/25 on 300s window must yield full 300s cooldown (no 12s cap), got {pace_ms}ms"
        );

        // 40% headroom reservation at 60% usage (`9/15` on 60s window) -> paces >= 8s
        hdrs.insert("x-rate-limit-ip-state", "1:10:0,9:60:0,5:300:0");
        let (_, pace_60pct) =
            parse_rate_limit_header_pairs(Some("ip"), None, |k| hdrs.get(k).copied());
        assert!(
            pace_60pct >= 6_000,
            "60% usage on 60s window must reserve 40% headroom, got {pace_60pct}ms"
        );
    }

    #[test]
    fn wave2b_body_armour_stratifies_vile_robe_vs_raiment_and_2s_vs_3s() {
        let mk_body = |id: &str, base: &str, socks: u8, es: f64, price: f64| SurfaceListing {
            id: id.into(),
            name: format!("Body {id}"),
            base_type: base.into(),
            ilvl: 82,
            sockets: socks,
            ms: 0,
            has_horror: false,
            has_cbf: false,
            has_chill_imm: false,
            has_cb_imm: false,
            has_grenade: false,
            listed_es: es,
            proj_es: es,
            ele_res: 70.0,
            chaos_res: 18.0,
            int_attr: 0.0,
            rarity: 0.0,
            minion_skills: 0,
            spell_skills: 0,
            melee_skills: 0,
            proj_skills: 0,
            cast_speed: 0.0,
            atk_speed: 0.0,
            es_recharge: 0.0,
            crit_score: 0.0,
            more_spell_dmg: 0.0,
            flat_atk_dmg: 0.0,
            spirit: 0.0,
            quality: 25,
            eff_res_score: 106.0,
            fractured: false,
            crafted: false,
            desecrated: false,
            corrupted: false,
            price_amount: price,
            price_currency: "divine".into(),
            price_div: price,
            price_label: format!("{price:.1}d"),
            indexed_utc: String::new(),
            key_stats: format!("{es:.0} ES · {socks}S"),
            source_query: "b_es920".into(),
        };
        let listings = vec![
            // 3S Vile Robe ~900 ES -> 35-42d
            mk_body("v3_1", "Vile Robe", 3, 880.0, 35.0),
            mk_body("v3_2", "Vile Robe", 3, 900.0, 38.0),
            mk_body("v3_3", "Vile Robe", 3, 920.0, 42.0),
            // 2S Vile Robe ~900 ES -> 12-16d
            mk_body("v2_1", "Vile Robe", 2, 880.0, 12.0),
            mk_body("v2_2", "Vile Robe", 2, 900.0, 14.0),
            mk_body("v2_3", "Vile Robe", 2, 920.0, 16.0),
            // 3S Flowing Raiment ~900 ES -> 6-10d
            mk_body("r3_1", "Flowing Raiment", 3, 880.0, 6.0),
            mk_body("r3_2", "Flowing Raiment", 3, 900.0, 8.0),
            mk_body("r3_3", "Flowing Raiment", 3, 920.0, 10.0),
        ];
        let val = LiveSurfaceValuator::from_listings("Body Armour (INT)", listings);
        let st = CraftState::from_slice(&[
            pack_mod(0, FAM_FLAT_ES, 1, 78, 95, 0),
            pack_mod(0, FAM_PCT_ES, 2, 74, 92, 0),
            pack_mod(1, FAM_GOOD_RES_T1, 2, 65, 38, 0),
            pack_mod(1, FAM_GOOD_RES_T1, 2, 65, 36, 0),
        ]);
        let meta_vile_3s = ItemMeta {
            slot_id: SLOT_BODY,
            base_es: 171,
            ilvl: 82,
            sockets: 3,
            quality: 25,
            actual_quality: 25,
            ..ItemMeta::default()
        };
        let meta_vile_2s = ItemMeta {
            sockets: 2,
            ..meta_vile_3s
        };
        let meta_raiment_3s = ItemMeta {
            base_es: 153,
            ..meta_vile_3s
        };
        let (_, v_vile_3s) = val.eval_state(&st, &meta_vile_3s);
        let (_, v_vile_2s) = val.eval_state(&st, &meta_vile_2s);
        let (_, v_raiment_3s) = val.eval_state(&st, &meta_raiment_3s);
        assert!(
            v_vile_3s > v_raiment_3s * 2.5,
            "3S Vile Robe ({v_vile_3s}d) must not be diluted by Flowing Raiment ({v_raiment_3s}d)"
        );
        assert!(
            v_vile_3s > v_vile_2s * 1.8,
            "3S Vile Robe ({v_vile_3s}d) must strongly exceed 2S Vile Robe ({v_vile_2s}d)"
        );
    }

    #[test]
    fn wave2b_focus_missing_pure_es_stratum_signals_fallback_and_16_slots_supported() {
        // Truncated Focus surface with ONLY +1 Minion listings (0 Pure-ES listings)
        let listings = vec![
            make_focus_listing("m1", 1, 0, 360.0, 50.0, 0.0, 12.0),
            make_focus_listing("m2", 1, 0, 380.0, 55.0, 0.0, 15.0),
            make_focus_listing("m3", 1, 0, 400.0, 60.0, 0.0, 18.0),
        ];
        let val = LiveSurfaceValuator::from_listings("Focus", listings);
        let meta = ItemMeta {
            slot_id: SLOT_FOCUS,
            base_es: 81,
            ilvl: 82,
            sockets: 1,
            quality: 20,
            ..ItemMeta::default()
        };
        let st_pure_es = CraftState::from_slice(&[
            pack_mod(0, FAM_FLAT_ES, 1, 78, 82, 0),
            pack_mod(0, FAM_PCT_ES, 1, 78, 98, 0),
            pack_mod(1, FAM_GOOD_RES_T1, 1, 75, 42, 0),
        ]);
        assert!(
            val.eval_state_checked(&st_pure_es, &meta).is_none(),
            "missing Pure-ES Focus stratum MUST return None from eval_state_checked so engine falls back to GBDT (never 0.00d!)"
        );

        assert_eq!(SUPPORTED_SURFACE_SLOTS.len(), 18);
        for slot in SUPPORTED_SURFACE_SLOTS {
            assert!(
                is_live_surface_supported(slot),
                "expected surface support for {slot}"
            );
        }
        assert!(is_live_surface_supported("Ruby Jewel"));
        assert!(is_live_surface_supported("Emerald Jewel"));
    }

    #[test]
    fn wave3b_focus_pure_es_high_es_above_cheap_ceiling_signals_fallback_and_spec_has_es490() {
        // Focus query specs MUST include an endgame 490+ ES Pure-ES cliff query (not just 240/400 ES)
        let specs = focus_query_specs();
        assert!(
            specs.iter().any(|s| s.tag == "f_es490_noskill"),
            "focus_query_specs must include f_es490_noskill to sample 500+ ES Pure-ES Foci"
        );

        // If a cached Focus surface only has cheap 400..472 ES Pure-ES comps, evaluating a 522 ES
        // 3x-T1 Sacred Focus MUST return None (fallback to GBDT) rather than extrapolating 1c junk!
        let listings = vec![
            make_focus_listing("p1", 0, 0, 415.0, 40.0, 0.0, 0.036),
            make_focus_listing("p2", 0, 0, 435.0, 50.0, 0.0, 0.036),
            make_focus_listing("p3", 0, 0, 455.0, 85.0, 18.0, 0.036),
            make_focus_listing("p4", 0, 0, 472.0, 57.0, 0.0, 0.036),
        ];
        let val = LiveSurfaceValuator::from_listings("Focus", listings);
        let meta = ItemMeta {
            slot_id: SLOT_FOCUS,
            base_es: 81,
            ilvl: 82,
            sockets: 1,
            quality: 20,
            ..ItemMeta::default()
        };
        let st_522 = CraftState::from_slice(&[
            pack_mod(0, FAM_FLAT_ES, 1, 78, 82, 0),
            pack_mod(0, FAM_PCT_ES, 1, 78, 98, 0),
            pack_mod(0, FAM_PCT_ES, 1, 78, 41, 0),
            pack_mod(1, FAM_GOOD_RES_T1, 1, 75, 42, 0),
            pack_mod(1, FAM_CAST_SPEED, 1, 75, 24, 0),
            pack_mod(1, FAM_GOOD_INT, 1, 75, 31, 0),
        ]);
        assert!(
            val.eval_state_checked(&st_522, &meta).is_none(),
            "522 ES Pure-ES Focus above 472 ES cheap-end ceiling MUST signal fallback (None)"
        );

        // Once 490+ ES comps exist (e.g. 520 ES @ 2.0d), Pure-ES Focus evaluates directly from live surface!
        let mut with_high = vec![
            make_focus_listing("p1", 0, 0, 415.0, 40.0, 0.0, 0.036),
            make_focus_listing("p2", 0, 0, 435.0, 50.0, 0.0, 0.036),
            make_focus_listing("p3", 0, 0, 455.0, 85.0, 18.0, 0.036),
            make_focus_listing("p4", 0, 0, 472.0, 57.0, 0.0, 0.036),
            make_focus_listing("p5", 0, 0, 515.0, 80.0, 20.0, 2.0),
            make_focus_listing("p6", 0, 0, 530.0, 90.0, 22.0, 4.0),
        ];
        with_high.push(make_focus_listing("p7", 0, 0, 525.0, 85.0, 20.0, 3.0));
        let val_hi = LiveSurfaceValuator::from_listings("Focus", with_high);
        let (_, fair) = val_hi
            .eval_state_checked(&st_522, &meta)
            .expect("populated 515..530 ES Pure-ES Focus stratum must evaluate live");
        assert!(
            fair >= 1.5,
            "522 ES Pure-ES Focus with populated 515..530 ES comps should value >= 1.5d, got {fair:.2}d"
        );
    }

    #[test]
    fn wave3b_body_armour_vile_floor_never_leaks_to_2s_raiment_and_sparse_2pt_outlier_defers() {
        let mk_body = |id: &str, base: &str, socks: u8, q: u8, es: f64, price: f64, src: &str| SurfaceListing {
            id: id.into(),
            name: format!("Body {id}"),
            base_type: base.into(),
            ilvl: 82,
            sockets: socks,
            ms: 0,
            has_horror: false,
            has_cbf: false,
            has_chill_imm: false,
            has_cb_imm: false,
            has_grenade: false,
            listed_es: es,
            proj_es: es,
            ele_res: 35.0,
            chaos_res: 0.0,
            int_attr: 0.0,
            rarity: 0.0,
            minion_skills: 0,
            spell_skills: 0,
            melee_skills: 0,
            proj_skills: 0,
            cast_speed: 0.0,
            atk_speed: 0.0,
            es_recharge: 0.0,
            crit_score: 0.0,
            more_spell_dmg: 0.0,
            flat_atk_dmg: 0.0,
            spirit: 0.0,
            quality: q,
            eff_res_score: 35.0,
            fractured: false,
            crafted: false,
            desecrated: false,
            corrupted: false,
            price_amount: price,
            price_currency: "divine".into(),
            price_div: price,
            price_label: format!("{price:.1}d"),
            indexed_utc: String::new(),
            key_stats: format!("{es:.0} ES · {socks}S"),
            source_query: src.into(),
        };
        let listings = vec![
            // 3S Vile Robe Q25+ clean base comps -> 20d floor
            mk_body("vb1", "Vile Robe", 3, 26, 280.0, 20.0, "b_3s_q25_base"),
            mk_body("vb2", "Vile Robe", 3, 27, 290.0, 22.0, "b_3s_q25_base"),
            // Populated 3S Vile Robe finished comps -> 55..75d
            mk_body("v3_1", "Vile Robe", 3, 25, 920.0, 55.0, "b_es920"),
            mk_body("v3_2", "Vile Robe", 3, 25, 1000.0, 65.0, "b_es920"),
            mk_body("v3_3", "Vile Robe", 3, 25, 1080.0, 75.0, "b_es1050"),
            // Sparse 2-point 3S Mid-ES stratum with a 100d outlier!
            mk_body("m3_1", "Flowing Raiment", 3, 20, 937.0, 7.0, "b_es920"),
            mk_body("m3_2", "Flowing Raiment", 3, 20, 1169.0, 100.0, "b_es1120"),
        ];
        let val = LiveSurfaceValuator::from_listings("Body Armour (INT)", listings);

        let st_normal = CraftState::empty().with_rarity(poe2_craft_solver::state::RARITY_NORMAL);
        let meta_vile_3s_q26 = ItemMeta {
            slot_id: SLOT_BODY,
            base_es: 171,
            ilvl: 82,
            sockets: 3,
            actual_sockets: 3,
            quality: 26,
            actual_quality: 26,
            ..ItemMeta::default()
        };
        let meta_raiment_2s = ItemMeta {
            slot_id: SLOT_BODY,
            base_es: 143,
            ilvl: 82,
            sockets: 2,
            actual_sockets: 2,
            quality: 20,
            actual_quality: 0,
            ..ItemMeta::default()
        };
        let f_vile = val.base_floor_d(&st_normal, &meta_vile_3s_q26);
        let f_raim = val.base_floor_d(&st_normal, &meta_raiment_2s);
        assert!(
            f_vile >= 18.0,
            "3S Q26 Vile Robe must keep live ~20d base floor, got {f_vile:.2}d"
        );
        assert!(
            f_raim <= 0.50,
            "2S Flowing Raiment MUST NOT inherit 3S Vile Robe 20d floor, got {f_raim:.2}d"
        );

        // 3S Flowing Raiment rare must defer to populated 3S Vile Robe × 0.35 (never 51d from [7d, 100d]!)
        let st_t1 = CraftState::from_slice(&[
            pack_mod(0, FAM_FLAT_ES, 1, 78, 120, 0),
            pack_mod(0, FAM_PCT_ES, 1, 78, 108, 0),
            pack_mod(0, FAM_PCT_ES, 1, 78, 42, 0),
            pack_mod(1, FAM_GOOD_RES_T1, 1, 75, 43, 0),
        ]);
        let meta_raiment_3s = ItemMeta {
            slot_id: SLOT_BODY,
            base_es: 143,
            ilvl: 82,
            sockets: 3,
            actual_sockets: 3,
            quality: 20,
            actual_quality: 20,
            ..ItemMeta::default()
        };
        let (_, v_vile) = val.eval_state(&st_t1, &meta_vile_3s_q26);
        let (_, v_raim) = val.eval_state(&st_t1, &meta_raiment_3s);
        assert!(
            v_raim <= 30.0 && v_vile >= v_raim * 1.5,
            "3S Flowing Raiment ({v_raim:.2}d) must stay <=30d and >=1.5x below 3S Vile Robe ({v_vile:.2}d)"
        );
    }

    #[test]
    fn wave3b_sceptre_uses_real_spirit_and_ally_speed_stat_ids_and_guards_100sp_ceiling() {
        let specs = sceptre_query_specs();
        let body_dump = specs
            .iter()
            .map(|s| s.body.to_string())
            .collect::<Vec<_>>()
            .join("\n");
        assert!(
            body_dump.contains(STAT_PCT_SPIRIT_EXP) && body_dump.contains(STAT_ALLY_ATK_SPEED_EXP),
            "sceptre_query_specs must query #% increased Spirit and Allies Attack Speed (not Jewel minion speed!)"
        );
        assert!(
            !body_dump.contains(STAT_MINION_SPEED_EXP),
            "sceptre_query_specs must NOT use Jewel-only STAT_MINION_SPEED_EXP"
        );

        // Truncated 100-Spirit +4 Minion surface MUST signal fallback (None) on a 60% Spirit +4 Minion Sceptre
        let mk_sc = |id: &str, sp: f64, price: f64| SurfaceListing {
            id: id.into(),
            name: format!("Sceptre {id}"),
            base_type: "Rattling Sceptre".into(),
            ilvl: 82,
            sockets: 1,
            ms: 0,
            has_horror: false,
            has_cbf: false,
            has_chill_imm: false,
            has_cb_imm: false,
            has_grenade: false,
            listed_es: sp,
            proj_es: sp,
            ele_res: 0.0,
            chaos_res: 0.0,
            int_attr: 20.0,
            rarity: 0.0,
            minion_skills: 4,
            spell_skills: 0,
            melee_skills: 0,
            proj_skills: 0,
            cast_speed: 0.0,
            atk_speed: 0.0,
            es_recharge: 0.0,
            crit_score: 0.0,
            more_spell_dmg: 0.0,
            flat_atk_dmg: 0.0,
            spirit: sp,
            quality: 20,
            eff_res_score: 25.0,
            fractured: false,
            crafted: false,
            desecrated: false,
            corrupted: false,
            price_amount: price,
            price_currency: "divine".into(),
            price_div: price,
            price_label: format!("{price:.2}d"),
            indexed_utc: String::new(),
            key_stats: "+4 to Level of all Minion Skills".into(),
            source_query: "sc_m4_all".into(),
        };
        let val_low = LiveSurfaceValuator::from_listings(
            "Sceptre",
            vec![
                mk_sc("s1", 100.0, 0.02),
                mk_sc("s2", 100.0, 0.03),
                mk_sc("s3", 100.0, 0.03),
                mk_sc("s4", 100.0, 0.03),
            ],
        );
        let meta = ItemMeta {
            slot_id: SLOT_SCEPTRE,
            ilvl: 82,
            sockets: 1,
            quality: 20,
            sceptre_base_tier: SCEPTRE_TIER_RATTLING,
            ..ItemMeta::default()
        };
        let st_m4_sp60 = CraftState::from_slice(&[
            pack_mod(0, FAM_MINION, 1, 78, 4, 0),
            pack_mod(0, FAM_GOOD_SPIRIT, 1, 75, 60, 0),
        ]);
        assert!(
            val_low.eval_state_checked(&st_m4_sp60, &meta).is_none(),
            "192-Spirit +4 Minion Sceptre above 100-Spirit ceiling MUST return None (fallback to GBDT)"
        );
    }

    #[test]
    fn wave3b_ring_zero_floor_anchor_prevents_0d_collapse_and_endgame_ring_signals_fallback() {
        let mk_ring = |id: &str, base: &str, life: f64, res: f64, price: f64| SurfaceListing {
            id: id.into(),
            name: format!("Ring {id}"),
            base_type: base.into(),
            ilvl: 82,
            sockets: 0,
            ms: 0,
            has_horror: false,
            has_cbf: false,
            has_chill_imm: false,
            has_cb_imm: false,
            has_grenade: false,
            listed_es: 0.0,
            proj_es: life,
            ele_res: res,
            chaos_res: 0.0,
            int_attr: 0.0,
            rarity: 0.0,
            minion_skills: 0,
            spell_skills: 0,
            melee_skills: 0,
            proj_skills: 0,
            cast_speed: 0.0,
            atk_speed: 0.0,
            es_recharge: 0.0,
            crit_score: 0.0,
            more_spell_dmg: 0.0,
            flat_atk_dmg: 0.0,
            spirit: 0.0,
            quality: 0,
            eff_res_score: res,
            fractured: false,
            crafted: false,
            desecrated: false,
            corrupted: false,
            price_amount: price,
            price_currency: "divine".into(),
            price_div: price,
            price_label: format!("{price:.2}d"),
            indexed_utc: String::new(),
            key_stats: "+40% to Fire Resistance".into(),
            source_query: "rg_res_chaos".into(),
        };
        // Standard Rings with proj_es = 0.0 (no Life/ES) must NOT be crushed to 0.00d by 150.0 Boots ES anchor!
        let val = LiveSurfaceValuator::from_listings(
            "Ring",
            vec![
                mk_ring("r1", "Topaz Ring", 0.0, 120.0, 0.25),
                mk_ring("r2", "Ruby Ring", 0.0, 130.0, 0.30),
                mk_ring("r3", "Sapphire Ring", 0.0, 140.0, 0.35),
                mk_ring("r4", "Prismatic Ring", 0.0, 145.0, 0.40),
            ],
        );
        let meta = ItemMeta {
            slot_id: SLOT_RING,
            ilvl: 82,
            ..ItemMeta::default()
        };
        let st_in_dist = CraftState::from_slice(&[
            pack_mod(1, FAM_GOOD_RES_T1, 1, 75, 42, 0),
            pack_mod(1, FAM_GOOD_RES_T1, 1, 75, 42, 0),
            pack_mod(1, FAM_GOOD_CHAOS_RES, 1, 75, 22, 0),
        ]);
        let (_, fair) = val
            .eval_state_checked(&st_in_dist, &meta)
            .expect("in-distribution 0-Life Resist Ring must evaluate live");
        assert!(
            fair >= 0.20,
            "0-Life Resist Ring must NOT collapse to 0.00d from Boots 150 ES anchor, got {fair:.3}d"
        );

        // 50% Catalyst Breach Ring or high-attack OOD Ring must signal None (fallback to GBDT!)
        let meta_cat50 = ItemMeta {
            slot_id: SLOT_RING,
            ilvl: 82,
            actual_quality: 50,
            quality: 50,
            ..ItemMeta::default()
        };
        assert!(
            val.eval_state_checked(&st_in_dist, &meta_cat50).is_none(),
            "50% Catalyst Breach Ring must signal fallback (None)"
        );
    }

    #[test]
    fn wave4a_is_top_tier_base_is_100pct_data_driven_from_base_items_db() {
        use poe2_craft_solver::{base_items_db, base_tier_ratio_for_meta, is_top_tier_base, is_top_tier_base_name};

        let db = base_items_db();

        // 1. Body Armour (Pure ES): Vile Robe (171) is top-tier (>= 0.92 * 171 = 157.32), Flowing Raiment (153) is NOT.
        assert!(is_top_tier_base_name("Vile Robe"));
        assert!(!is_top_tier_base_name("Flowing Raiment"));
        let meta_vile = ItemMeta { slot_id: SLOT_BODY, base_es: 171, ..ItemMeta::default() };
        let meta_raim = ItemMeta { slot_id: SLOT_BODY, base_es: 153, ..ItemMeta::default() };
        assert!(is_top_tier_base(&meta_vile));
        assert!(!is_top_tier_base(&meta_raim));

        // 2. Focus, Boots, Gloves, Helmet top-tier bases identified purely from base_items_1_0.json
        assert!(is_top_tier_base_name("Tasalian Focus"));
        assert!(is_top_tier_base_name("Sekhema Sandals"));
        assert!(is_top_tier_base_name("Sirenscale Gloves"));
        assert!(is_top_tier_base_name("Ancestral Tiara"));

        // 3. Class-relative percentiles rank mid/upper bases smoothly (no hardcoded thresholds!)
        let r_sacred = db.base_tier_ratio_by_name("Sacred Focus").expect("Sacred Focus");
        let r_leyline = db.base_tier_ratio_by_name("Leyline Focus").expect("Leyline Focus");
        assert!(r_sacred > 0.85 && r_sacred > r_leyline, "Sacred Focus ({r_sacred:.3}) > Leyline ({r_leyline:.3})");

        let r_lux = db.base_tier_ratio_by_name("Luxurious Slippers").expect("Luxurious Slippers");
        let r_bound = db.base_tier_ratio_by_name("Bound Sandals").expect("Bound Sandals");
        assert!(r_lux > 0.85 && r_lux > r_bound, "Luxurious Slippers ({r_lux:.3}) > Bound ({r_bound:.3})");

        let r_opul = db.base_tier_ratio_by_name("Opulent Gloves").expect("Opulent Gloves");
        let r_grim = db.base_tier_ratio_by_name("Grim Gloves").expect("Grim Gloves");
        assert!(r_opul > 0.85 && r_opul > r_grim, "Opulent Gloves ({r_opul:.3}) > Grim ({r_grim:.3})");

        // 4. Meta ratio matches name ratio identically for Focus / Boots / Gloves
        let meta_sek = ItemMeta { slot_id: SLOT_BOOTS, base_es: 83, ..ItemMeta::default() };
        assert!(is_top_tier_base(&meta_sek));
        assert!((base_tier_ratio_for_meta(&meta_sek).unwrap() - 1.0).abs() < 1e-9);
    }

    #[test]
    fn wave4a_empirical_stratum_ratio_tracks_exact_market_ratios_and_signals_none_when_sparse() {
        let mk_scep = |id: &str, m: u8, sp: f64, price: f64| SurfaceListing {
            id: id.into(),
            name: format!("Sceptre {id}"),
            base_type: "Rattling Sceptre".into(),
            ilvl: 82,
            sockets: 0,
            ms: 0,
            has_horror: false,
            has_cbf: false,
            has_chill_imm: false,
            has_cb_imm: false,
            has_grenade: false,
            listed_es: sp,
            proj_es: sp,
            ele_res: 0.0,
            chaos_res: 0.0,
            int_attr: 0.0,
            rarity: 0.0,
            minion_skills: m,
            spell_skills: 0,
            melee_skills: 0,
            proj_skills: 0,
            cast_speed: 0.0,
            atk_speed: 0.0,
            es_recharge: 0.0,
            crit_score: 0.0,
            more_spell_dmg: 0.0,
            flat_atk_dmg: 0.0,
            spirit: sp,
            quality: 20,
            eff_res_score: 40.0,
            fractured: false,
            crafted: false,
            desecrated: false,
            corrupted: false,
            price_amount: price,
            price_currency: "divine".into(),
            price_div: price,
            price_label: format!("{price:.1}d"),
            indexed_utc: String::new(),
            key_stats: format!("+{m} Minion · {sp:.0} Spirit"),
            source_query: "test".into(),
        };

        // Synthetic market where +4 Minion is EXACTLY 3.2x +3 Minion across overlapping Spirit [110..140]
        let val = LiveSurfaceValuator::from_listings(
            "Sceptre",
            vec![
                mk_scep("m4_1", 4, 110.0, 32.0),
                mk_scep("m4_2", 4, 125.0, 48.0),
                mk_scep("m4_3", 4, 140.0, 64.0),
                mk_scep("m3_1", 3, 110.0, 10.0),
                mk_scep("m3_2", 3, 125.0, 15.0),
                mk_scep("m3_3", 3, 140.0, 20.0),
            ],
        );
        let k4 = StratumKey {
            minion_skills: 4,
            base_tier: SCEPTRE_TIER_RATTLING,
            ..Default::default()
        };
        let k3 = StratumKey {
            minion_skills: 3,
            base_tier: SCEPTRE_TIER_RATTLING,
            ..Default::default()
        };
        let ratio_4_over_3 = val
            .empirical_stratum_ratio(k4, k3)
            .expect("populated overlapping strata must yield empirical ratio");
        assert!(
            (ratio_4_over_3 - 3.2).abs() < 0.05,
            "expected empirical +4/+3 ratio ~3.20, got {ratio_4_over_3:.3}"
        );
        let ratio_3_over_4 = val
            .empirical_stratum_ratio(k3, k4)
            .expect("reverse ratio must also exist");
        assert!(
            (ratio_3_over_4 - (1.0 / 3.2)).abs() < 0.02,
            "expected reverse ratio ~0.3125, got {ratio_3_over_4:.4}"
        );

        // Unpopulated +4 stratum (only +3 exists): empirical_stratum_ratio returns None AND
        // eval_state_checked returns None (delegating to GBDT instead of inventing static 2.5x!)
        let val_sparse = LiveSurfaceValuator::from_listings(
            "Sceptre",
            vec![
                mk_scep("m3_1", 3, 110.0, 10.0),
                mk_scep("m3_2", 3, 125.0, 15.0),
                mk_scep("m3_3", 3, 140.0, 20.0),
            ],
        );
        assert!(val_sparse.empirical_stratum_ratio(k4, k3).is_none());
        let st_m4 = CraftState::from_slice(&[pack_mod(0, FAM_MINION, 1, 78, 4, 0)]);
        let meta_scep = ItemMeta {
            slot_id: SLOT_SCEPTRE,
            ilvl: 82,
            sceptre_base_tier: SCEPTRE_TIER_RATTLING,
            ..ItemMeta::default()
        };
        assert!(
            val_sparse.eval_state_checked(&st_m4, &meta_scep).is_none(),
            "unpopulated +4 Minion stratum MUST return None (GBDT fallback), never static 2.5x!"
        );
    }

    #[test]
    fn wave4a_bricked_rare_crossbows_never_pollute_clean_base_floor() {
        let mk_xb = |id: &str, dps: f64, price: f64| SurfaceListing {
            id: id.into(),
            name: format!("Xbow {id}"),
            base_type: "Desolate Crossbow".into(),
            ilvl: 82,
            sockets: 2,
            ms: 0,
            has_horror: false,
            has_cbf: false,
            has_chill_imm: false,
            has_cb_imm: false,
            has_grenade: false,
            listed_es: dps,
            proj_es: dps,
            ele_res: 0.0,
            chaos_res: 0.0,
            int_attr: 0.0,
            rarity: 0.0,
            minion_skills: 0,
            spell_skills: 0,
            melee_skills: 0,
            proj_skills: 0,
            cast_speed: 0.0,
            atk_speed: 0.0,
            es_recharge: 0.0,
            crit_score: 0.0,
            more_spell_dmg: 0.0,
            flat_atk_dmg: 0.0,
            spirit: 0.0,
            quality: 20,
            eff_res_score: 0.0,
            fractured: false,
            crafted: false,
            desecrated: false,
            corrupted: false,
            price_amount: price,
            price_currency: "divine".into(),
            price_div: price,
            price_label: format!("{price:.3}d"),
            indexed_utc: String::new(),
            key_stats: format!("{dps:.0} DPS"),
            source_query: "xb_2s_i81_base".into(),
        };
        // 480-DPS bricked 1ex rares must NOT set clean_base_floor_div to 0.05d!
        let val = LiveSurfaceValuator::from_listings(
            "Crossbow",
            vec![
                mk_xb("r1", 480.0, 0.005),
                mk_xb("r2", 500.0, 0.007),
                mk_xb("r3", 520.0, 0.010),
            ],
        );
        assert_eq!(val.clean_base_floor_div(), 0.0);
        let st_norm = CraftState::empty().with_rarity(poe2_craft_solver::state::RARITY_NORMAL);
        let meta_xb = ItemMeta {
            slot_id: SLOT_CROSSBOW,
            ilvl: 82,
            sockets: 2,
            actual_sockets: 2,
            ..ItemMeta::default()
        };
        assert!(
            val.base_floor_d(&st_norm, &meta_xb) >= 0.20,
            "clean 2S i82 Crossbow base floor must not be crushed to 0.05d by bricked rares"
        );
    }

    #[test]
    fn wave4b_helmet_hysteria_plus1_minion_never_blends_with_plus2_minion() {
        use poe2_craft_solver::{
            CraftSolverEngine, Poe2Db, SolverPrices, TrainRow, train_bank,
        };

        let mk_helm = |id: &str, sk: u8, es: f64, m: u8, res: f64, price: f64, q: &str| {
            SurfaceListing {
                id: id.into(),
                name: format!("Helm {id}"),
                base_type: "Skycrown Tiara".into(),
                ilvl: 82,
                sockets: sk,
                ms: 0,
                has_horror: false,
                has_cbf: false,
                has_chill_imm: false,
                has_cb_imm: false,
                has_grenade: false,
                listed_es: es,
                proj_es: es,
                ele_res: res,
                chaos_res: 0.0,
                int_attr: 25.0,
                rarity: 15.0,
                minion_skills: m,
                spell_skills: 0,
                melee_skills: 0,
                proj_skills: 0,
                cast_speed: 0.0,
                atk_speed: 0.0,
                es_recharge: 0.0,
                crit_score: 0.0,
                more_spell_dmg: 0.0,
                flat_atk_dmg: 0.0,
                spirit: 0.0,
                quality: 20,
                eff_res_score: res,
                fractured: false,
                crafted: false,
                desecrated: false,
                corrupted: false,
                price_amount: price,
                price_currency: "divine".into(),
                price_div: price,
                price_label: format!("{price:.2}d"),
                indexed_utc: String::new(),
                key_stats: format!("{es:.0} ES · +{m} Minion"),
                source_query: q.into(),
            }
        };

        // Live Helmet surface matching real market: cheap 2S 0-Minion (~2c = 0.07d) + expensive
        // 2S +2 Minion (12..25d), and ZERO +1 Minion listings!
        let val = LiveSurfaceValuator::from_listings(
            "Helmet (INT)",
            vec![
                mk_helm("z1", 2, 240.0, 0, 70.0, 0.05, "h_2s_es220_noskill"),
                mk_helm("z2", 2, 255.0, 0, 80.0, 0.06, "h_2s_es220_noskill"),
                mk_helm("z3", 2, 270.0, 0, 85.0, 0.07, "h_2s_es220_noskill"),
                mk_helm("z4", 2, 290.0, 0, 95.0, 0.10, "h_2s_es220_noskill"),
                mk_helm("m2_1", 2, 311.0, 2, 50.0, 12.0, "h_2s_m2_es300"),
                mk_helm("m2_2", 2, 340.0, 2, 55.0, 15.0, "h_2s_m2_es300"),
                mk_helm("m2_3", 2, 400.0, 2, 60.0, 20.0, "h_2s_m2_es300"),
                mk_helm("m2_4", 2, 460.0, 2, 60.0, 25.0, "h_2s_m2_es300"),
            ],
        );
        let meta_2s = ItemMeta {
            slot_id: SLOT_HELMET,
            base_es: 81,
            ilvl: 82,
            sockets: 2,
            actual_sockets: 2,
            quality: 20,
            actual_quality: 20,
            ..ItemMeta::default()
        };
        let st_m1 = CraftState::from_slice(&[
            pack_mod(0, FAM_PCT_ES, 3, 45, 31, FLG_FRAC),
            pack_mod(0, FAM_PCT_ES, 1, 70, 40, 0),
            pack_mod(1, FAM_MINION, 1, 41, 1, FLG_CRAFTED),
            pack_mod(1, FAM_GOOD_RARITY, 1, 40, 18, 0),
        ]);
        // 1. Unobserved +1 Minion MUST return None (NO fake 0.75*m0 + 0.25*m2 blend!).
        assert!(
            val.eval_state_checked(&st_m1, &meta_2s).is_none(),
            "unobserved +1 Minion Helmet MUST return None (GBDT fallback), never blend 0.25 * m2!"
        );

        // 2. Unobserved +2 Minion (when only 0-Minion exists) MUST return None (no static 2.20x!).
        let val_zero_only = LiveSurfaceValuator::from_listings(
            "Helmet (INT)",
            vec![
                mk_helm("z1", 2, 240.0, 0, 70.0, 0.05, "h_2s_es220_noskill"),
                mk_helm("z2", 2, 260.0, 0, 80.0, 0.07, "h_2s_es220_noskill"),
                mk_helm("z3", 2, 290.0, 0, 90.0, 0.10, "h_2s_es220_noskill"),
            ],
        );
        let st_m2 = CraftState::from_slice(&[
            pack_mod(0, FAM_FLAT_ES, 1, 78, 78, 0),
            pack_mod(0, FAM_PCT_ES, 1, 75, 95, 0),
            pack_mod(1, FAM_MINION, 1, 41, 2, 0),
        ]);
        assert!(
            val_zero_only.eval_state_checked(&st_m2, &meta_2s).is_none(),
            "unobserved +2 Minion Helmet MUST return None, never static 2.20x!"
        );

        // 3. Full Expectimax solve on Rapture Horn (with an inflated synthetic GBDT predicting
        //    0.50d for 0-Minion and 2.50d for +1/+2 Minion — reproducing the exact live trap!).
        let mut rows = Vec::new();
        for i in 0..30 {
            let es = 180.0 + (i as f64) * 10.0;
            let mut f0 = vec![0.0; poe2_craft_solver::gbdt::N_BASE_FEATURES];
            f0[0] = es;
            f0[11] = 0.0; // minion_lvl = 0
            f0[24] = 2.0; // sockets
            rows.push(TrainRow {
                slot_id: SLOT_HELMET,
                features: f0.clone(),
                y: 0.45 + (i as f64) * 0.01,
                w: 1.0,
                is_live: true,
            });
            let mut f2 = f0;
            f2[11] = 2.0; // minion_lvl = 2
            rows.push(TrainRow {
                slot_id: SLOT_HELMET,
                features: f2,
                y: 8.0 + (i as f64) * 0.3,
                w: 1.0,
                is_live: true,
            });
        }
        let bank = train_bank(&rows, false).bank;

        let helmet_db_json = r#"{
          "Helmet (INT)": {
            "prefixes": [
              {
                "family": "BaseEnergyShield",
                "tags": ["defences", "energy_shield"],
                "tiers": [
                  {"ilvl": 78, "weight": 1000, "str": "+(72-86) to maximum Energy Shield"},
                  {"ilvl": 55, "weight": 1000, "str": "+(45-55) to maximum Energy Shield"}
                ]
              },
              {
                "family": "EnergyShieldPercent",
                "tags": ["defences", "energy_shield"],
                "tiers": [
                  {"ilvl": 75, "weight": 1000, "str": "(85-100)% increased Energy Shield"},
                  {"ilvl": 50, "weight": 1000, "str": "(55-68)% increased Energy Shield"}
                ]
              },
              {
                "family": "MaximumLife",
                "tags": ["life"],
                "tiers": [
                  {"ilvl": 54, "weight": 1000, "str": "+(80-99) to maximum Life"}
                ]
              }
            ],
            "suffixes": [
              {
                "family": "MinionGemLevel",
                "tags": ["minion", "gem"],
                "tiers": [
                  {"ilvl": 41, "weight": 200, "str": "+2 to Level of all Minion Skills"},
                  {"ilvl": 1, "weight": 300, "str": "+1 to Level of all Minion Skills"}
                ]
              },
              {
                "family": "FireResistance",
                "tags": ["elemental", "fire", "resistance"],
                "tiers": [
                  {"ilvl": 75, "weight": 1000, "str": "+(41-45)% to Fire Resistance"},
                  {"ilvl": 40, "weight": 1000, "str": "+(26-30)% to Fire Resistance"}
                ]
              },
              {
                "family": "Intelligence",
                "tags": ["attribute"],
                "tiers": [
                  {"ilvl": 55, "weight": 1000, "str": "+(25-27) to Intelligence"}
                ]
              },
              {
                "family": "ItemRarity",
                "tags": ["drop"],
                "tiers": [
                  {"ilvl": 40, "weight": 500, "str": "(15-18)% increased Rarity of Items found"}
                ]
              }
            ],
            "perfect_essence": [
              {
                "gen": "Suffix",
                "ilvl": 65,
                "name": "Essence of Hysteria",
                "family": "MinionGemLevel",
                "is_alloy": false,
                "tags": ["minion", "gem"],
                "str": "+1 to Level of all Minion Skills"
              }
            ]
          }
        }"#;
        let pdb = Poe2Db::load_from_str(helmet_db_json).expect("valid synthetic Helmet (INT) poe2db");
        let mut prices = SolverPrices::test_fixture();
        // Match live Essence of Hysteria (~23c / 27.5cpd = 0.84d)
        prices.cpd = 27.5;
        prices
            .prices_chaos
            .insert("Essence of Hysteria".to_string(), 23.0);
        let mut eng = CraftSolverEngine::from_parts(Some(bank), pdb, prices);

        const RAPTURE_HORN: &str = "\
Item Class: Helmets
Rarity: Rare
Rapture Horn
Skycrown Tiara
--------
Quality: +20% (augmented)
Energy Shield: 224 (augmented)
--------
Requires: Level 65, 87 (augmented) Int
--------
Sockets: S S 
--------
Item Level: 82
--------
36% increased Armour, Evasion and Energy Shield (rune)
--------
{ Fractured Prefix Modifier \"Celestial\" (Tier: 3) — Mana, Energy Shield }
31(27-32)% increased Energy Shield
+24(21-26) to maximum Mana
{ Prefix Modifier \"Robust\" (Tier: 5) — Life }
+91(80-99) to maximum Life
{ Prefix Modifier \"Pope's\" (Tier: 1) — Life, Energy Shield }
40(39-42)% increased Energy Shield
+43(42-49) to maximum Life
{ Suffix Modifier \"of the Sage\" (Tier: 4) — Attribute }
+27(25-27) to Intelligence
{ Desecrated Suffix Modifier \"of the Furnace\" (Tier: 4) — Elemental, Fire, Resistance }
+29(26-30)% to Fire Resistance
{ Suffix Modifier \"of Archaeology\" (Tier: 1) }
18(15-18)% increased Rarity of Items found
--------
Fractured Item";

        let rep = eng
            .solve_item_with_valuator(RAPTURE_HORN, 3, &val)
            .expect("solve Rapture Horn");
        let top = rep.ranked_lines.first().expect("ranked_lines non-empty");
        assert_eq!(
            top.kind, "STOP",
            "Rapture Horn #1 MUST be STOP / Vendor for Gold (NEVER Essence of Hysteria!), got {} ({}, gain={:+.2}d)",
            top.kind, top.short_name, top.gain_d
        );
        if let Some(hyst) = rep
            .ranked_lines
            .iter()
            .find(|m| m.short_name.contains("Hysteria") || m.action.contains("Hysteria"))
        {
            assert!(
                hyst.gain_d < -0.10,
                "Essence of Hysteria on Rapture Horn MUST be cleanly negative EV, got gain={:+.2}d",
                hyst.gain_d
            );
        }
    }

    #[test]
    fn wave4b_unobserved_skill_tiers_return_none_across_amulet_crossbow_and_two_hand_sword() {
        let mk_base = |id: &str, base: &str, sk: u8, es: f64, price: f64| SurfaceListing {
            id: id.into(),
            name: format!("Item {id}"),
            base_type: base.into(),
            ilvl: 82,
            sockets: sk,
            ms: 0,
            has_horror: false,
            has_cbf: false,
            has_chill_imm: false,
            has_cb_imm: false,
            has_grenade: false,
            listed_es: es,
            proj_es: es,
            ele_res: 40.0,
            chaos_res: 0.0,
            int_attr: 0.0,
            rarity: 0.0,
            minion_skills: 0,
            spell_skills: 0,
            melee_skills: 0,
            proj_skills: 0,
            cast_speed: 0.0,
            atk_speed: 0.0,
            es_recharge: 0.0,
            crit_score: 0.0,
            more_spell_dmg: 0.0,
            flat_atk_dmg: 0.0,
            spirit: 0.0,
            quality: 20,
            eff_res_score: 40.0,
            fractured: false,
            crafted: false,
            desecrated: false,
            corrupted: false,
            price_amount: price,
            price_currency: "divine".into(),
            price_div: price,
            price_label: format!("{price:.2}d"),
            indexed_utc: String::new(),
            key_stats: String::new(),
            source_query: "test".into(),
        };

        // 1. Amulet: only 0-skill and +3 Spell exist -> +1 Spell, +2 Spell, and +3 Minion MUST return None
        let mut amu_ls = Vec::new();
        for (idx, (sp, p0, p3)) in [(0.0, 0.05, 8.0), (25.0, 0.25, 16.0), (50.0, 2.0, 35.0)]
            .into_iter()
            .enumerate()
        {
            let mut l0 = mk_base(&format!("a0_{idx}"), "Amber Amulet", 0, sp, p0);
            l0.spirit = sp;
            amu_ls.push(l0);
            let mut l3 = mk_base(&format!("a3_{idx}"), "Amber Amulet", 0, sp, p3);
            l3.spirit = sp;
            l3.spell_skills = 3;
            amu_ls.push(l3);
        }
        let val_amu = LiveSurfaceValuator::from_listings("Amulet", amu_ls);
        let meta_amu = ItemMeta { slot_id: SLOT_AMULET, ilvl: 82, ..ItemMeta::default() };
        let st_sp1 = CraftState::from_slice(&[pack_mod(1, FAM_SPELL_LVL, 3, 25, 1, 0)]);
        let st_sp2 = CraftState::from_slice(&[pack_mod(1, FAM_SPELL_LVL, 2, 55, 2, 0)]);
        let st_min3 = CraftState::from_slice(&[pack_mod(1, FAM_MINION, 1, 75, 3, 0)]);
        assert!(val_amu.eval_state_checked(&st_sp1, &meta_amu).is_none());
        assert!(val_amu.eval_state_checked(&st_sp2, &meta_amu).is_none());
        assert!(val_amu.eval_state_checked(&st_min3, &meta_amu).is_none());

        // 2. Crossbow: only 2S 0-Proj and 2S +5 Proj exist -> +3/+4 Proj and 1S MUST return None
        let mut xb_ls = Vec::new();
        for (idx, (dps, p0, p5)) in [(500.0, 0.5, 4.0), (650.0, 3.0, 18.0), (750.0, 8.0, 35.0)]
            .into_iter()
            .enumerate()
        {
            xb_ls.push(mk_base(&format!("x0_{idx}"), "Desolate Crossbow", 2, dps, p0));
            let mut l5 = mk_base(&format!("x5_{idx}"), "Desolate Crossbow", 2, dps, p5);
            l5.proj_skills = 5;
            xb_ls.push(l5);
        }
        let val_xb = LiveSurfaceValuator::from_listings("Crossbow", xb_ls);
        let meta_xb2 = ItemMeta {
            slot_id: SLOT_CROSSBOW,
            base_es: 650,
            base_ev: 300,
            base_ar: 350,
            ilvl: 82,
            sockets: 2,
            quality: 20,
            ..ItemMeta::default()
        };
        let meta_xb1 = ItemMeta { sockets: 1, ..meta_xb2 };
        let st_proj3 = CraftState::from_slice(&[pack_mod(1, FAM_PROJ_LVL, 3, 55, 3, 0)]);
        let st_proj5 = CraftState::from_slice(&[pack_mod(1, FAM_PROJ_LVL, 1, 81, 5, 0)]);
        assert!(
            val_xb.eval_state_checked(&st_proj3, &meta_xb2).is_none(),
            "unobserved +3/+4 Proj Crossbow MUST return None (no 0.60*m0 + 0.40*m5 blend!)"
        );
        assert!(
            val_xb.eval_state_checked(&st_proj5, &meta_xb1).is_none(),
            "unobserved 1S Crossbow MUST return None (no static 0.45x multiplier!)"
        );

        // 3. Two-Hand Sword: only 2S 0-skill and 2S +3 Attack exist -> +5 Melee and 3S/1S MUST return None
        let mut sw_ls = Vec::new();
        for (idx, (pdps, p0, p3)) in [(600.0, 2.0, 6.0), (700.0, 7.0, 18.0), (780.0, 14.0, 32.0)]
            .into_iter()
            .enumerate()
        {
            sw_ls.push(mk_base(&format!("s0_{idx}"), "Vicious Greatsword", 2, pdps, p0));
            let mut l3 = mk_base(&format!("s3_{idx}"), "Vicious Greatsword", 2, pdps, p3);
            l3.melee_skills = 3;
            sw_ls.push(l3);
        }
        let val_sw = LiveSurfaceValuator::from_listings("Two-Hand Sword", sw_ls);
        let meta_sw2 = ItemMeta {
            slot_id: SLOT_TWO_HAND_SWORD,
            base_es: 700,
            base_ev: 700,
            ilvl: 82,
            sockets: 2,
            quality: 20,
            ..ItemMeta::default()
        };
        let meta_sw3 = ItemMeta { sockets: 3, ..meta_sw2 };
        let meta_sw1 = ItemMeta { sockets: 1, ..meta_sw2 };
        let st_m5 = CraftState::from_slice(&[pack_mod(1, FAM_MELEE_LVL, 1, 82, 5, 0)]);
        let st_a3 = CraftState::from_slice(&[pack_mod(1, FAM_MELEE_LVL, 1, 82, 3, FLG_CRAFTED)]);
        assert!(
            val_sw.eval_state_checked(&st_m5, &meta_sw2).is_none(),
            "unobserved +5 Melee 2H Sword MUST return None (no static 1.20x multiplier!)"
        );
        assert!(
            val_sw.eval_state_checked(&st_a3, &meta_sw3).is_none(),
            "unobserved 3S 2H Sword MUST return None (no static 1.35x multiplier!)"
        );
        assert!(
            val_sw.eval_state_checked(&st_a3, &meta_sw1).is_none(),
            "unobserved 1S 2H Sword MUST return None (no static 0.50x multiplier!)"
        );
    }

    #[test]
    fn low_es_left_tail_body_armour_returns_none_instead_of_extrapolating_endgame_stratum() {
        let mk_body = |id: &str, base: &str, socks: u8, es: f64, price: f64, q: u8, src: &str| {
            let mut l = make_listing(id, es, 0, false, 30.0, price);
            l.base_type = base.into();
            l.sockets = socks;
            l.quality = q;
            l.source_query = src.into();
            l
        };
        let listings = vec![
            mk_body("b1", "Enlightened Robe", 3, 940.0, 22.0, 20, "b_es920"),
            mk_body("b2", "Enlightened Robe", 3, 980.0, 34.0, 20, "b_es920"),
            mk_body("b3", "Enlightened Robe", 3, 1020.0, 48.0, 20, "b_es920"),
            mk_body("b4", "Enlightened Robe", 3, 1060.0, 62.0, 20, "b_es1050"),
            mk_body("v1", "Vile Robe", 3, 210.0, 12.0, 26, "b_3s_q25_base"),
            mk_body("v2", "Vile Robe", 3, 215.0, 13.0, 26, "b_3s_q25_base"),
            mk_body("v3", "Vile Robe", 3, 220.0, 14.0, 26, "b_3s_q25_base"),
        ];
        let val = LiveSurfaceValuator::from_listings("Body Armour (INT)", listings);

        // Bricked 450 ES 3S Enlightened Robe (< 0.72 * 940 = 676.8) MUST return None
        let enl_es = lookup_base("Enlightened Robe")
            .map(|b| b.es.round() as i32)
            .unwrap_or(140);
        let meta_enlightened = ItemMeta {
            slot_id: SLOT_BODY,
            base_es: enl_es,
            ilvl: 81,
            sockets: 3,
            actual_sockets: 3,
            quality: 20,
            actual_quality: 20,
            ..ItemMeta::default()
        };
        let st_bricked = CraftState::from_slice(&[
            pack_mod(0, FAM_PCT_ES, 4, 50, 45, 0),
            pack_mod(1, FAM_GOOD_RES, 4, 40, 22, 0),
        ]);
        assert!(
            val.eval_state_checked(&st_bricked, &meta_enlightened).is_none(),
            "bricked 450 ES 3S Enlightened Robe must return None instead of extrapolating 940+ ES stratum"
        );

        // Near-anchor ES (>= 0.72 * 940 = 676.8) still evaluates smoothly via near-anchor decay
        let st_mid = CraftState::from_slice(&[
            pack_mod(0, FAM_FLAT_ES, 1, 78, 125, 0),
            pack_mod(0, FAM_PCT_ES, 1, 75, 115, 0),
        ]);
        assert!(
            projected_es(&st_mid, &meta_enlightened, false) as f64 >= 680.0,
            "test fixture st_mid should project >= 680 ES"
        );
        assert!(
            val.eval_state_checked(&st_mid, &meta_enlightened).is_some(),
            "in-band near-anchor 3S Enlightened Robe must still evaluate on surface"
        );

        // Clean 3S Q25+ Vile Robe base retains live clean_base_floor_div even with 0 ES mods
        let meta_vile_clean = ItemMeta {
            slot_id: SLOT_BODY,
            base_es: 196,
            ilvl: 82,
            sockets: 3,
            actual_sockets: 3,
            quality: 26,
            actual_quality: 26,
            ..ItemMeta::default()
        };
        let v_clean = val
            .eval_state_checked(&CraftState::empty(), &meta_vile_clean)
            .expect("clean 3S Q26 Vile Robe must retain base floor");
        assert!(
            v_clean.1 >= val.clean_base_floor_div() - 0.01,
            "clean 3S Q26 Vile Robe ({}) must retain clean_base_floor_div ({})",
            v_clean.1,
            val.clean_base_floor_div()
        );
    }

    #[test]
    fn body_armour_3s_mid_tier_queries_and_bugs_2_4_5_6_regressions() {
        use poe2_craft_solver::solver::SolverPrices;
        use poe2_craft_solver::{CraftSolverEngine, Poe2Db};

        // 1. Bug #6: body_armour_int_query_specs MUST include explicit 3S mid-tier finished queries
        //    (`b_3s_es800` and `b_3s_spirit45_es650`) with rarity=rare, sockets>=3, corrupted=false.
        let specs = body_armour_int_query_specs();
        let q_es800 = specs
            .iter()
            .find(|s| s.tag == "b_3s_es800")
            .expect("Body Armour (INT) specs must include b_3s_es800");
        assert_eq!(
            q_es800.body["query"]["filters"]["type_filters"]["filters"]["rarity"]["option"],
            "rare"
        );
        assert_eq!(
            q_es800.body["query"]["filters"]["equipment_filters"]["filters"]["rune_sockets"]["min"],
            3
        );
        assert_eq!(
            q_es800.body["query"]["filters"]["equipment_filters"]["filters"]["es"]["min"],
            800
        );
        assert_eq!(
            q_es800.body["query"]["filters"]["misc_filters"]["filters"]["corrupted"]["option"],
            "false"
        );

        let q_sp650 = specs
            .iter()
            .find(|s| s.tag == "b_3s_spirit45_es650")
            .expect("Body Armour (INT) specs must include b_3s_spirit45_es650");
        assert_eq!(
            q_sp650.body["query"]["filters"]["type_filters"]["filters"]["rarity"]["option"],
            "rare"
        );
        assert_eq!(
            q_sp650.body["query"]["filters"]["equipment_filters"]["filters"]["rune_sockets"]["min"],
            3
        );
        assert_eq!(
            q_sp650.body["query"]["filters"]["equipment_filters"]["filters"]["es"]["min"],
            650
        );
        assert_eq!(
            q_sp650.body["query"]["filters"]["misc_filters"]["filters"]["corrupted"]["option"],
            "false"
        );

        // Build realistic offline 3S Vile Robe Live Surface reflecting live Trade2 tiers:
        // - Clean unfractured 3S Q25+ Vile Robe base floor: 18d
        // - Mid-tier 3S 800-860 ES (0 Spirit): 3-8d (fractured/finished)
        // - Mid-tier 3S 650-780 ES + 45+ Spirit: 10-20d
        // - Endgame 3S 860+ ES + 45+ Spirit: 90-165d
        // - Endgame 3S 1050+ ES (0 Spirit): 55-75d
        let mk_body = |id: &str, es: f64, sp: f64, res: f64, price: f64, q: u8, frac: bool, src: &str| {
            let mut l = make_listing(id, es, 0, false, res, price);
            l.base_type = "Vile Robe".into();
            l.sockets = 3;
            l.quality = q;
            l.spirit = sp;
            l.fractured = frac;
            l.source_query = src.into();
            l
        };
        let listings = vec![
            mk_body("base1", 210.0, 0.0, 0.0, 18.0, 25, false, "b_3s_q25_base"),
            mk_body("base2", 215.0, 0.0, 0.0, 18.0, 26, false, "b_3s_q25_base"),
            mk_body("base3", 220.0, 0.0, 0.0, 19.0, 26, false, "b_3s_q25_base"),
            mk_body("base4", 225.0, 0.0, 0.0, 20.0, 27, false, "b_3s_q25_base"),
            mk_body("m0_1", 810.0, 0.0, 40.0, 3.0, 20, true, "b_3s_es800"),
            mk_body("m0_2", 830.0, 0.0, 45.0, 4.5, 22, true, "b_3s_es800"),
            mk_body("m0_3", 845.0, 0.0, 50.0, 6.0, 25, true, "b_3s_es800"),
            mk_body("m0_4", 865.0, 0.0, 55.0, 8.0, 25, true, "b_3s_es800"),
            mk_body("e0_1", 1050.0, 0.0, 60.0, 55.0, 25, true, "b_es1050"),
            mk_body("e0_2", 1065.0, 0.0, 65.0, 62.0, 25, true, "b_es1050"),
            mk_body("e0_3", 1080.0, 0.0, 70.0, 72.0, 26, true, "b_es1050"),
            mk_body("sp1_1", 670.0, 46.0, 45.0, 10.0, 22, true, "b_3s_spirit45_es650"),
            mk_body("sp1_2", 710.0, 48.0, 50.0, 14.0, 24, true, "b_3s_spirit45_es650"),
            mk_body("sp1_3", 745.0, 46.0, 55.0, 16.0, 25, true, "b_3s_spirit45_es650"),
            mk_body("sp1_4", 780.0, 50.0, 60.0, 22.0, 25, true, "b_3s_spirit45_es650"),
            mk_body("sp1_5", 870.0, 50.0, 65.0, 95.0, 25, true, "b_spirit45_es860"),
            mk_body("sp1_6", 880.0, 52.0, 70.0, 110.0, 25, true, "b_spirit45_es860"),
            mk_body("sp2_1", 730.0, 58.0, 50.0, 24.0, 25, true, "b_3s_spirit45_es650"),
            mk_body("sp2_2", 865.0, 60.0, 60.0, 150.0, 25, true, "b_spirit45_es860"),
            mk_body("sp2_3", 885.0, 59.0, 65.0, 160.0, 25, true, "b_spirit45_es860"),
            mk_body("sp2_4", 900.0, 60.0, 70.0, 170.0, 26, true, "b_spirit45_es860"),
        ];
        let val = LiveSurfaceValuator::from_listings("Body Armour (INT)", listings);

        // Verify Bug #6 realistic mid-tier pricing on 3S fractured robes
        let meta_3s_frac = ItemMeta {
            slot_id: SLOT_BODY,
            base_es: 171,
            ilvl: 80,
            sockets: 3,
            actual_sockets: 3,
            quality: 25,
            actual_quality: 25,
            actual_rune_es_inc: 54,
            fractured_item: true,
            ..ItemMeta::default()
        };
        let st_835 = CraftState::from_slice(&[
            pack_mod(0, FAM_FLAT_ES, 1, 79, 93, 0),
            pack_mod(0, FAM_PCT_ES, 2, 65, 99, FLG_DESEC),
            pack_mod(1, FAM_GOOD_RES, 3, 60, 31, FLG_FRAC),
        ]);
        let (_, v_835) = val.eval_state(&st_835, &meta_3s_frac);
        assert!(
            v_835 <= 12.0,
            "3S fractured 835 ES robe must anchor on mid-tier b_3s_es800 comps (<=12d), got {v_835:.2}d"
        );
        let st_743_sp46 = CraftState::from_slice(&[
            pack_mod(0, FAM_FLAT_ES, 2, 70, 82, FLG_FRAC),
            pack_mod(0, FAM_PCT_ES, 3, 55, 82, 0),
            pack_mod(0, FAM_GOOD_SPIRIT, 5, 45, 46, 0),
            pack_mod(1, FAM_GOOD_RES, 2, 71, 40, 0),
        ]);
        let (_, v_743_sp) = val.eval_state(&st_743_sp46, &meta_3s_frac);
        assert!(
            v_743_sp <= 24.0,
            "3S fractured ~743 ES +46 Spirit robe must anchor on mid-tier b_3s_spirit45_es650 (<=24d), got {v_743_sp:.2}d"
        );

        let synth_db = Poe2Db::load_from_str(
            r#"{
              "_meta": {"version": "body-regressions"},
              "Body Armour (INT)": {
                "prefix": [
                  {"family": "IncreasedLife", "tiers": [
                    {"ilvl": 80, "weight": 2000, "weight_known": true, "str": "+(225—250) to maximum Life", "name": "Vigorous"},
                    {"ilvl": 54, "weight": 4000, "weight_known": true, "str": "+(100—119) to maximum Life", "name": "Stalwart"}
                  ]},
                  {"family": "BaseLocalDefences", "tiers": [
                    {"ilvl": 79, "weight": 1000, "weight_known": true, "str": "+(91—96) to maximum Energy Shield", "name": "Unfaltering"},
                    {"ilvl": 54, "weight": 2000, "weight_known": true, "str": "+(61—73) to maximum Energy Shield", "name": "Dazzling"},
                    {"ilvl": 25, "weight": 2000, "weight_known": true, "str": "+(48—60) to maximum Energy Shield", "name": "Glowing"}
                  ]},
                  {"family": "DefencesPercent", "tiers": [
                    {"ilvl": 75, "weight": 1000, "weight_known": true, "str": "(101—110)% increased Energy Shield", "name": "Unassailable"},
                    {"ilvl": 54, "weight": 2000, "weight_known": true, "str": "(68—79)% increased Energy Shield", "name": "Resolute"}
                  ]},
                  {"family": "BaseLocalDefencesAndLife", "tiers": [
                    {"ilvl": 78, "weight": 1000, "weight_known": true, "str": "(39—42)% increased Energy Shield+(42—49) to maximum Life", "name": "Seraphim's"},
                    {"ilvl": 60, "weight": 1000, "weight_known": true, "str": "(33—38)% increased Energy Shield+(33—41) to maximum Life", "name": "Cherub's"},
                    {"ilvl": 40, "weight": 2000, "weight_known": true, "str": "(21—26)% increased Energy Shield+(20—25) to maximum Life", "name": "Acolyte's"}
                  ]},
                  {"family": "BaseSpirit", "tiers": [
                    {"ilvl": 78, "weight": 500, "weight_known": true, "str": "+(57—61) to Spirit", "name": "Empress'"},
                    {"ilvl": 54, "weight": 1000, "weight_known": true, "str": "+(51—53) to Spirit", "name": "Countess'"},
                    {"ilvl": 35, "weight": 1000, "weight_known": true, "str": "+(43—46) to Spirit", "name": "Noble's"}
                  ]},
                  {"family": "Thorns", "tiers": [
                    {"ilvl": 35, "weight": 4000, "weight_known": true, "str": "20 to 30 Physical Thorns damage", "name": "Spiny"}
                  ]}
                ],
                "suffix": [
                  {"family": "FireResistance", "tiers": [{"ilvl": 60, "weight": 1000, "weight_known": true, "str": "+(36—40)% to Fire Resistance", "name": "of the Furnace"}]},
                  {"family": "ColdResistance", "tiers": [{"ilvl": 22, "weight": 2000, "weight_known": true, "str": "+(21—25)% to Cold Resistance", "name": "of the Yeti"}]},
                  {"family": "Intelligence", "tiers": [{"ilvl": 40, "weight": 2000, "weight_known": true, "str": "+(21—24) to Intelligence", "name": "of the Philosopher"}]},
                  {"family": "StunThreshold", "tiers": [{"ilvl": 15, "weight": 4000, "weight_known": true, "str": "+(30—49) to Stun Threshold", "name": "of the Oyster"}]},
                  {"family": "AttributeRequirements", "tiers": [{"ilvl": 20, "weight": 4000, "weight_known": true, "str": "30% reduced Attribute Requirements", "name": "of Ease"}]}
                ],
                "desecrated_prefix": [
                  {"ilvl": 65, "weight": 1000, "weight_known": true, "family": "DesecLife", "str": "+(30—40) to maximum Life", "lord": ""}
                ],
                "perfect_essence": [
                  {"gen": "prefix", "ilvl": 72, "name": "Perfect Essence of Ruin", "family": "PhysicalDamageTakenAsChaos", "str": "(10—15)% of Physical Damage from Hits taken as Chaos Damage"}
                ]
              }
            }"#,
        )
        .expect("parse body regression db");

        let prices = SolverPrices::from_iter(
            28.0,
            300.0,
            [
                ("Chaos Orb", 1.0),
                ("Orb of Annulment", 10.0),
                ("Incurable Hide", 11.0),
                ("Undying Hide", 160.0),
                ("Preserved Rib", 12.0),
                ("Ancient Rib", 70.0),
                ("Omen of Sinistral Necromancy", 1.0),
                ("Omen of Dextral Necromancy", 1.0),
                ("Omen of Abyssal Echoes", 48.0),
                ("Omen of Light", 320.0),
                ("Perfect Essence of Ruin", 1.0),
                ("Greater Exalted Orb", 1.0),
                ("Armourer's Scrap", 0.2),
                ("Greater Iron Rune", 1.0),
            ],
        );
        let mut engine = CraftSolverEngine::from_parts(None, synth_db, prices);

        // 2. Bug #2: Unfractured 3S Q25% Vile Robe with bricked [Desec] mod retains clean base floor
        //    minus tiny Chaos scrub cost, and Chaos Orb strictly beats Incurable Hide (NEVER fracturing!).
        let desec_vile = "\
Item Class: Body Armours
Rarity: Rare
Test Desec Robe
Vile Robe
--------
Quality: +25% (augmented)
Energy Shield: 400 (augmented)
--------
Sockets: S S S
--------
Item Level: 80
--------
{ Prefix Modifier \"Seraphim's\" (Tier: 1) }
41(39-42)% increased Energy Shield
+49(42-49) to maximum Life
{ Prefix Modifier \"Countess'\" (Tier: 3) }
+51(51-53) to Spirit
{ Desecrated Prefix Modifier \"Glowing\" (Tier: 5) }
+56(48-60) to maximum Energy Shield (desecrated)
{ Suffix Modifier \"of the Oyster\" (Tier: 1) }
+266(254-304) to Stun Threshold
{ Suffix Modifier \"of Ease\" (Tier: 2) }
30% reduced Attribute Requirements
{ Suffix Modifier \"of the Yeti\" (Tier: 5) }
+25(21-25)% to Cold Resistance";

        let rep_b2 = engine
            .solve_item_with_valuator(desec_vile, 3, &val)
            .expect("solve bug 2 desec vile");
        assert!(
            rep_b2.current_value_d >= 17.5,
            "Unfractured [Desec] 3S Q25% Vile Robe Sell must stay near clean base floor (>=17.5d), got {:.2}d",
            rep_b2.current_value_d
        );
        let chaos_b2 = rep_b2
            .ranked_lines
            .iter()
            .find(|m| m.kind == "CHAOS_1C")
            .expect("Chaos Orb (1c) must be offered on unfractured bricked [Desec] Vile Robe");
        let hide_b2 = rep_b2
            .ranked_lines
            .iter()
            .find(|m| m.kind == "HIDE_35")
            .expect("HIDE_35 present");
        assert!(
            chaos_b2.ev_d > hide_b2.ev_d,
            "Chaos Orb ({:.2}d) must strictly beat Incurable Hide ({:.2}d) on unfractured bricked [Desec] base",
            chaos_b2.ev_d,
            hide_b2.ev_d
        );
        assert_ne!(
            rep_b2.ranked_lines[0].kind, "HIDE_35",
            "Solver must NEVER recommend fracturing a bricked unfractured [Desec] base with Incurable Hide"
        );

        // 3. Bug #4: Unfractured 3S Vile Robe with Veiled Desecrated Prefix -> FREE Unveil (No Echo)
        //    MUST strictly beat Sell As-Is (NEVER recommend selling an unrevealed veiled item!).
        let veiled_vile = "\
Item Class: Body Armours
Rarity: Rare
Test Veiled Robe
Vile Robe
--------
Quality: +25% (augmented)
Energy Shield: 331 (augmented)
--------
Sockets: S S S
--------
Item Level: 80
--------
{ Prefix Modifier \"Glowing\" (Tier: 9) }
+28(25-30) to maximum Energy Shield
{ Prefix Modifier \"Cherub's\" (Tier: 2) }
33(33-38)% increased Energy Shield
+33(33-41) to maximum Life
{ Desecrated Prefix Modifier }
Desecrated Prefix
{ Suffix Modifier \"of Ease\" (Tier: 1) }
35% reduced Attribute Requirements
{ Suffix Modifier \"of the Oyster\" (Tier: 4) }
+40(30-49) to Stun Threshold
{ Suffix Modifier \"of the Philosopher\" (Tier: 5) }
+19(17-20) to Intelligence";

        let rep_b4 = engine
            .solve_item_with_valuator(veiled_vile, 3, &val)
            .expect("solve bug 4 veiled vile");
        assert_eq!(
            rep_b4.ranked_lines[0].kind, "UNVEIL_NO_ECHO",
            "Free Unveil (No Echo) MUST be #1 on Veiled unfractured Vile Robe, got: {} ({:.2}d)",
            rep_b4.ranked_lines[0].kind,
            rep_b4.ranked_lines[0].ev_d
        );

        // 4. Bug #5: Unfractured low-ES 3S Q25% Vile Robe (T7 Life + T5 Spirit + T4 Hybrid + lone T2 Fire Res):
        //    (a) Sell >= 17.5d (clean base floor, NOT 3.82d!),
        //    (b) 2x Incurable Hide EV is realistic (<= 22d, NOT 37.86d!),
        //    (c) #1 is Chaos Orb (CHAOS_1C), NOT HIDE_2X_P!
        let low_es_vile = "\
Item Class: Body Armours
Rarity: Rare
Test LowES Robe
Vile Robe
--------
Quality: +25% (augmented)
Energy Shield: 267 (augmented)
--------
Sockets: S S S
--------
Item Level: 80
--------
{ Prefix Modifier \"Stalwart\" (Tier: 7) }
+114(100-119) to maximum Life
{ Prefix Modifier \"Noble's\" (Tier: 5) }
+46(43-46) to Spirit
{ Prefix Modifier \"Acolyte's\" (Tier: 4) }
25(21-26)% increased Energy Shield
+22(20-25) to maximum Life
{ Suffix Modifier \"of the Oyster\" (Tier: 8) }
+39(30-49) to Stun Threshold
{ Suffix Modifier \"of the Philosopher\" (Tier: 4) }
+23(21-24) to Intelligence
{ Suffix Modifier \"of the Furnace\" (Tier: 2) }
+40(36-40)% to Fire Resistance";

        let rep_b5 = engine
            .solve_item_with_valuator(low_es_vile, 3, &val)
            .expect("solve bug 5 low-ES vile");
        assert!(
            rep_b5.current_value_d >= 17.5,
            "Clean unfractured 3S Q25% Vile Robe Sell must stay at base floor (>=17.5d), got {:.2}d",
            rep_b5.current_value_d
        );
        if let Some(h2) = rep_b5.ranked_lines.iter().find(|m| m.kind == "HIDE_2X_P") {
            assert!(
                h2.ev_d <= 22.0,
                "2x Hide EV on bricked 3S Vile Robe must be realistic (<=22d, not 37.86d!), got {:.2}d",
                h2.ev_d
            );
        }
        assert_eq!(
            rep_b5.ranked_lines[0].kind, "CHAOS_1C",
            "Chaos Orb (1c) MUST be #1 on bricked unfractured 3S Q25% Vile Robe, got: {} ({:.2}d)",
            rep_b5.ranked_lines[0].kind,
            rep_b5.ranked_lines[0].ev_d
        );
    }

    #[test]
    fn sceptre_base_type_stratification_isolates_rattling_from_meta_and_offmeta_comps() {
        use poe2_craft_solver::SCEPTRE_TIER_OFFMETA;
        // 1. Query specs MUST include explicit Rattling Sceptre queries + high-Spirit query,
        //    all obeying the <= 4 unauthenticated stat-filter cap and nonunique rarity gate.
        let specs = sceptre_query_specs();
        let tags: Vec<&str> = specs.iter().map(|s| s.tag).collect();
        for req in [
            "sc_rattling_m4_ally_spd",
            "sc_rattling_m4_sp45",
            "sc_rattling_m4_all",
            "sc_rattling_i78_base",
            "sc_m4_sp55",
        ] {
            assert!(
                tags.contains(&req),
                "sceptre_query_specs must include '{req}', got: {tags:?}"
            );
        }
        for spec in &specs {
            let q = &spec.body["query"];
            let rarity = q["filters"]["type_filters"]["filters"]["rarity"]["option"]
                .as_str()
                .unwrap_or("");
            assert_eq!(
                rarity, "nonunique",
                "sceptre query '{}' must enforce nonunique rarity",
                spec.tag
            );
            if spec.tag.starts_with("sc_rattling_") {
                assert_eq!(
                    q["type"].as_str(),
                    Some("Rattling Sceptre"),
                    "query '{}' must filter type == 'Rattling Sceptre'",
                    spec.tag
                );
            }
            let total_filters: usize = q["stats"]
                .as_array()
                .map(|groups| {
                    groups
                        .iter()
                        .map(|g| g["filters"].as_array().map_or(0, Vec::len))
                        .sum()
                })
                .unwrap_or(0);
            assert!(
                total_filters <= 4,
                "sceptre query '{}' has {total_filters} stat filters (> 4 unauth cap!)",
                spec.tag
            );
        }

        // 2. Base-tier classifier handles prefixes and all 3 Sceptre tiers deterministically.
        assert_eq!(sceptre_base_tier_from_name("Rattling Sceptre"), SCEPTRE_TIER_RATTLING);
        assert_eq!(
            sceptre_base_tier_from_name("Exceptional Rattling Sceptre"),
            SCEPTRE_TIER_RATTLING
        );
        assert_eq!(sceptre_base_tier_from_name("Omen Sceptre"), SCEPTRE_TIER_META);
        assert_eq!(sceptre_base_tier_from_name("Stoic Sceptre"), SCEPTRE_TIER_META);
        assert_eq!(sceptre_base_tier_from_name("Clasped Sceptre"), SCEPTRE_TIER_META);
        assert_eq!(sceptre_base_tier_from_name("Chronal Sceptre"), SCEPTRE_TIER_OFFMETA);
        assert_eq!(sceptre_base_tier_from_name("Wrath Sceptre"), SCEPTRE_TIER_OFFMETA);
        assert_eq!(sceptre_base_tier_from_name("Shrine Sceptre"), SCEPTRE_TIER_OFFMETA);

        // 3. Synthetic mixed surface: 18d-24d Rattling + 2.0d-2.8d Omen/Stoic/Clasped + 0.8d-1.2d Chronal/Wrath,
        //    plus a clean Rattling base floor at 0.80d and Chronal base at 0.02d.
        let mk_sc = |id: &str, base: &str, m: u8, sp: f64, price: f64, src: &str| SurfaceListing {
            id: id.into(),
            name: format!("{base} {id}"),
            base_type: base.into(),
            ilvl: 82,
            sockets: 0,
            ms: 0,
            has_horror: false,
            has_cbf: false,
            has_chill_imm: false,
            has_cb_imm: false,
            has_grenade: false,
            listed_es: sp,
            proj_es: sp,
            ele_res: 0.0,
            chaos_res: 0.0,
            int_attr: 25.0,
            rarity: 0.0,
            minion_skills: m,
            spell_skills: 0,
            melee_skills: 0,
            proj_skills: 0,
            cast_speed: 0.0,
            atk_speed: 0.0,
            es_recharge: 0.0,
            crit_score: 0.0,
            more_spell_dmg: 0.0,
            flat_atk_dmg: 0.0,
            spirit: sp,
            quality: 20,
            eff_res_score: 20.0,
            fractured: false,
            crafted: false,
            desecrated: false,
            corrupted: false,
            price_amount: price,
            price_currency: "divine".into(),
            price_div: price,
            price_label: format!("{price:.2}d"),
            indexed_utc: String::new(),
            key_stats: format!("+{m} Minion · {sp:.0} Spirit"),
            source_query: src.into(),
        };

        let mixed_listings = vec![
            // Rattling +4 Minion ~178 Spirit (18d - 24d)
            mk_sc("r1", "Rattling Sceptre", 4, 174.0, 18.0, "sc_rattling_m4_sp45"),
            mk_sc("r2", "Rattling Sceptre", 4, 178.0, 20.0, "sc_rattling_m4_sp45"),
            mk_sc("r3", "Rattling Sceptre", 4, 180.0, 22.0, "sc_rattling_m4_sp45"),
            mk_sc("r4", "Rattling Sceptre", 4, 184.0, 24.0, "sc_rattling_m4_sp45"),
            // Rattling clean i82 bases (0.80d)
            mk_sc("rb1", "Rattling Sceptre", 0, 120.0, 0.75, "sc_rattling_i78_base"),
            mk_sc("rb2", "Rattling Sceptre", 0, 120.0, 0.80, "sc_rattling_i78_base"),
            mk_sc("rb3", "Rattling Sceptre", 0, 120.0, 0.85, "sc_rattling_i78_base"),
            // Omen/Stoic/Clasped +4 Minion ~178 Spirit (2.0d - 2.8d)
            mk_sc("m1", "Omen Sceptre", 4, 174.0, 2.0, "sc_m4_spirit"),
            mk_sc("m2", "Stoic Sceptre", 4, 178.0, 2.2, "sc_m4_spirit"),
            mk_sc("m3", "Clasped Sceptre", 4, 180.0, 2.5, "sc_m4_spirit"),
            mk_sc("m4", "Omen Sceptre", 4, 184.0, 2.8, "sc_m4_spirit"),
            // Off-Meta Chronal/Wrath/Shrine +4 Minion ~178 Spirit (0.8d - 1.2d)
            mk_sc("o1", "Chronal Sceptre", 4, 174.0, 0.8, "sc_m4_spirit"),
            mk_sc("o2", "Wrath Sceptre", 4, 178.0, 1.0, "sc_m4_spirit"),
            mk_sc("o3", "Shrine Sceptre", 4, 180.0, 1.1, "sc_m4_spirit"),
            mk_sc("o4", "Chronal Sceptre", 4, 184.0, 1.2, "sc_m4_spirit"),
            // Off-Meta cheap base (0.02d)
            mk_sc("ob1", "Chronal Sceptre", 0, 120.0, 0.02, "sc_i78_base"),
            mk_sc("ob2", "Chronal Sceptre", 0, 120.0, 0.02, "sc_i78_base"),
        ];
        let val = LiveSurfaceValuator::from_listings("Sceptre", mixed_listings);

        let st_m4_sp48 = CraftState::from_slice(&[
            pack_mod(0, FAM_MINION, 1, 78, 4, 0),
            pack_mod(0, FAM_GOOD_SPIRIT, 2, 70, 48, 0),
            pack_mod(1, FAM_GOOD_INT, 3, 60, 25, 0),
        ]);
        let meta_rattling = ItemMeta {
            slot_id: SLOT_SCEPTRE,
            ilvl: 82,
            quality: 20,
            sceptre_base_tier: SCEPTRE_TIER_RATTLING,
            ..ItemMeta::default()
        };
        let meta_omen = ItemMeta {
            sceptre_base_tier: SCEPTRE_TIER_META,
            ..meta_rattling
        };
        let meta_chronal = ItemMeta {
            sceptre_base_tier: SCEPTRE_TIER_OFFMETA,
            ..meta_rattling
        };

        let (_, fair_rattling) = val
            .eval_state_checked(&st_m4_sp48, &meta_rattling)
            .expect("Rattling Sceptre must evaluate off Rattling comps");
        let (_, fair_omen) = val
            .eval_state_checked(&st_m4_sp48, &meta_omen)
            .expect("Omen Sceptre must evaluate off Omen/Stoic/Clasped comps");
        let (_, fair_chronal) = val
            .eval_state_checked(&st_m4_sp48, &meta_chronal)
            .expect("Chronal Sceptre must evaluate off off-meta comps");

        assert!(
            fair_rattling >= 15.0,
            "Rattling Sceptre (+4 Minion + 48% Spirit) MUST price >= 15d off Rattling comps, got {fair_rattling:.2}d"
        );
        assert!(
            (1.5..=4.0).contains(&fair_omen),
            "Omen Sceptre MUST price in 1.5..=4.0d off Omen/Stoic/Clasped comps, got {fair_omen:.2}d"
        );
        assert!(
            (0.5..=1.6).contains(&fair_chronal),
            "Chronal Sceptre MUST price in 0.5..=1.6d off off-meta comps, got {fair_chronal:.2}d"
        );

        // Matching comps stay strictly within the item's own Sceptre base tier!
        let r_comps = val.matching_comps(&st_m4_sp48, &meta_rattling, 4);
        assert!(!r_comps.is_empty());
        assert!(
            r_comps.iter().all(|c| c.base_type == "Rattling Sceptre"),
            "Rattling matching_comps must NEVER include non-Rattling bases: {r_comps:?}"
        );
        let c_comps = val.matching_comps(&st_m4_sp48, &meta_chronal, 4);
        assert!(!c_comps.is_empty());
        assert!(
            c_comps.iter().all(|c| c.base_type != "Rattling Sceptre"),
            "Chronal matching_comps must NEVER include Rattling bases: {c_comps:?}"
        );

        // Clean base floor isolation: Rattling retains ~0.75d, Chronal stays ~0.02d (no cross-tier leak!)
        let empty_rare = CraftState::from_slice(&[]);
        let floor_r = val.base_floor_d(&empty_rare, &meta_rattling);
        let floor_c = val.base_floor_d(&empty_rare, &meta_chronal);
        assert!(
            floor_r >= 0.70,
            "clean Rattling Sceptre base floor must be >= 0.70d, got {floor_r:.3}d"
        );
        assert!(
            floor_c <= 0.10,
            "Chronal Sceptre must NOT inherit Rattling base floor, got {floor_c:.3}d"
        );

        // 4. Zero-Rattling surface MUST return None for Rattling (GBDT fallback), never 1d Chronal comps!
        let non_rattling_only = LiveSurfaceValuator::from_listings(
            "Sceptre",
            vec![
                mk_sc("o1", "Chronal Sceptre", 4, 174.0, 0.8, "sc_m4_spirit"),
                mk_sc("o2", "Wrath Sceptre", 4, 178.0, 1.0, "sc_m4_spirit"),
                mk_sc("m1", "Omen Sceptre", 4, 178.0, 2.0, "sc_m4_spirit"),
                mk_sc("m2", "Stoic Sceptre", 4, 180.0, 2.2, "sc_m4_spirit"),
            ],
        );
        assert!(
            non_rattling_only
                .eval_state_checked(&st_m4_sp48, &meta_rattling)
                .is_none(),
            "Rattling Sceptre MUST return None (GBDT fallback) when surface has zero Rattling comps!"
        );
        assert!(
            non_rattling_only
                .matching_comps(&st_m4_sp48, &meta_rattling, 4)
                .is_empty(),
            "Rattling matching_comps MUST be empty when surface has zero Rattling comps!"
        );

        // 5. End-to-end parse_poe2_item -> state_from_parsed sets exact sceptre_base_tier.
        let pdb = poe2_craft_solver::Poe2Db::empty();
        for (bt, expected_tier) in [
            ("Rattling Sceptre", SCEPTRE_TIER_RATTLING),
            ("Omen Sceptre", SCEPTRE_TIER_META),
            ("Chronal Sceptre", SCEPTRE_TIER_OFFMETA),
        ] {
            let txt = format!(
                "Item Class: Sceptres\nRarity: Rare\nTest Sceptre\n{bt}\n--------\nSpirit: 178 (augmented)\nQuality: +20% (augmented)\n--------\nItem Level: 82\n--------\n+4 to Level of all Minion Skills\n48% increased Spirit\n+25 to Intelligence"
            );
            let parsed = poe2_craft_solver::parse_poe2_item(&txt, &pdb).expect("parse sceptre");
            let (_, parsed_meta) = poe2_craft_solver::state_from_parsed(&parsed);
            assert_eq!(
                parsed_meta.sceptre_base_tier, expected_tier,
                "{bt} must parse with sceptre_base_tier={expected_tier}"
            );
        }
    }

    #[test]
    fn gloves_1s_never_borrows_2s_horror_and_high_es_1s_never_collapses_to_zero() {
        // 1. gloves_int_query_specs MUST include g1_nohorror_es220 for high-ES 1S gloves
        let specs = gloves_int_query_specs();
        assert!(
            specs.iter().any(|s| s.tag == "g1_nohorror_es220"),
            "gloves_int_query_specs must include g1_nohorror_es220 for finished 1S gloves"
        );

        let mk_g = |id: &str, socks: u8, horror: bool, es: f64, res: f64, price: f64| SurfaceListing {
            id: id.into(),
            name: format!("Gloves {id}"),
            base_type: "Sirenscale Gloves".into(),
            ilvl: 81,
            sockets: socks,
            ms: 0,
            has_horror: horror,
            has_cbf: false,
            has_chill_imm: false,
            has_cb_imm: false,
            has_grenade: false,
            listed_es: es,
            proj_es: es,
            ele_res: res,
            chaos_res: 0.0,
            int_attr: 0.0,
            rarity: 0.0,
            minion_skills: 0,
            spell_skills: 0,
            melee_skills: 0,
            proj_skills: 0,
            cast_speed: 0.0,
            atk_speed: 0.0,
            es_recharge: 0.0,
            crit_score: 0.0,
            more_spell_dmg: 0.0,
            flat_atk_dmg: 0.0,
            spirit: 0.0,
            quality: 20,
            eff_res_score: res,
            fractured: false,
            crafted: horror,
            desecrated: false,
            corrupted: false,
            price_amount: price,
            price_currency: "divine".into(),
            price_div: price,
            price_label: format!("{price:.2}d"),
            indexed_utc: String::new(),
            key_stats: format!("{socks}S {es:.0} ES"),
            source_query: "test".into(),
        };

        // Reproduce the exact stale Gale Grip surface:
        // - 2S Horror at 240-260 ES = 25d-32d
        // - 2S non-Horror at 220-260 ES = 6d-9d
        // - 1S non-Horror truncated at 165-205 ES = 0.03d-0.06d junk (zero 220+ ES 1S comps!)
        let val_trunc = LiveSurfaceValuator::from_listings(
            "Gloves (INT)",
            vec![
                mk_g("h1", 2, true, 235.0, 60.0, 24.0),
                mk_g("h2", 2, true, 245.0, 65.0, 27.0),
                mk_g("h3", 2, true, 255.0, 70.0, 30.0),
                mk_g("h4", 2, true, 265.0, 75.0, 34.0),
                mk_g("n2_1", 2, false, 220.0, 60.0, 5.5),
                mk_g("n2_2", 2, false, 235.0, 75.0, 6.5),
                mk_g("n2_3", 2, false, 245.0, 85.0, 7.5),
                mk_g("n2_4", 2, false, 260.0, 95.0, 9.0),
                mk_g("n1_1", 1, false, 165.0, 10.0, 0.03),
                mk_g("n1_2", 1, false, 180.0, 20.0, 0.03),
                mk_g("n1_3", 1, false, 195.0, 30.0, 0.04),
                mk_g("n1_4", 1, false, 205.0, 40.0, 0.06),
            ],
        );

        // Gale Grip: i81 1S Sirenscale Gloves, 237 ES proj, T2 86% ES + T2 +43 Flat | T1 Int + T2 Cold + T1 AtkSpd
        let meta_1s = ItemMeta {
            slot_id: SLOT_GLOVES,
            base_es: 57,
            ilvl: 81,
            sockets: 1,
            actual_sockets: 1,
            quality: 20,
            actual_quality: 20,
            ..ItemMeta::default()
        };
        let st_gale = CraftState::from_slice(&[
            pack_mod(0, FAM_PCT_ES, 2, 75, 86, 0),
            pack_mod(0, FAM_FLAT_ES, 2, 75, 43, 0),
            pack_mod(1, FAM_GOOD_INT, 1, 80, 32, FLG_FRAC),
            pack_mod(1, FAM_GOOD_RES, 2, 75, 39, 0),
            pack_mod(1, FAM_ATK_SPEED, 1, 75, 14, 0),
        ]);
        let st_gale_horror = CraftState::from_slice(&[
            pack_mod(0, FAM_PCT_ES, 2, 75, 86, 0),
            pack_mod(0, FAM_FLAT_ES, 2, 75, 43, 0),
            pack_mod(1, FAM_GOOD_INT, 1, 80, 32, FLG_FRAC),
            pack_mod(1, FAM_HORROR, 1, 1, 60, FLG_CRAFTED),
            pack_mod(1, FAM_ATK_SPEED, 1, 75, 14, 0),
        ]);

        let (_, fair_1s) = val_trunc
            .eval_state_checked(&st_gale, &meta_1s)
            .expect("high-ES 1S glove covered by 2S non-Horror scales cleanly via one_socket_ratio");
        let (_, fair_1s_horror) = val_trunc
            .eval_state_checked(&st_gale_horror, &meta_1s)
            .expect("1S Horror evaluates off 1S/2S non-Horror, never 2S Horror");

        assert!(
            fair_1s >= 1.5,
            "237 ES T1 Int + T1 AtkSpd + T2 Res 1S Gloves must NOT collapse to 0.00d, got {fair_1s:.2}d"
        );
        assert!(
            fair_1s_horror <= fair_1s * 1.30 && fair_1s_horror < 6.0,
            "1S Horror ({fair_1s_horror:.2}d) must NEVER borrow 25d+ 2S Horror comps (1S non-Horror = {fair_1s:.2}d)!"
        );

        // Matching comps on 1S Horror must NEVER show 2S Horror comps!
        let comps_1s_h = val_trunc.matching_comps(&st_gale_horror, &meta_1s, 4);
        assert!(
            comps_1s_h.iter().all(|c| !(c.sockets >= 2 && c.has_horror)),
            "1S Horror matching_comps must NEVER return 2S Horror comps: {comps_1s_h:?}"
        );

        // When 2S non-Horror is also absent (only 1S truncated junk + 2S Horror), 237 ES 1S MUST return None (GBDT fallback)!
        let val_only_2s_h = LiveSurfaceValuator::from_listings(
            "Gloves (INT)",
            vec![
                mk_g("h1", 2, true, 235.0, 60.0, 24.0),
                mk_g("h2", 2, true, 245.0, 65.0, 27.0),
                mk_g("h3", 2, true, 255.0, 70.0, 30.0),
                mk_g("h4", 2, true, 265.0, 75.0, 34.0),
                mk_g("n1_1", 1, false, 165.0, 10.0, 0.03),
                mk_g("n1_2", 1, false, 180.0, 20.0, 0.03),
                mk_g("n1_3", 1, false, 195.0, 30.0, 0.04),
                mk_g("n1_4", 1, false, 205.0, 40.0, 0.06),
            ],
        );
        assert!(
            val_only_2s_h.eval_state_checked(&st_gale, &meta_1s).is_none(),
            "237 ES 1S glove above truncated 205 ES 1S stratum with no 2S non-Horror MUST return None (GBDT fallback)"
        );
        assert!(
            val_only_2s_h.eval_state_checked(&st_gale_horror, &meta_1s).is_none(),
            "1S Horror glove with no 2S non-Horror MUST return None (never borrow 25d+ 2S Horror!)"
        );
    }

    #[test]
    fn dread_caress_greater_exalt_suffix_prep_dominates_dextral_crystallisation_horror() {
        // Dread Caress: i82 2S Vaal Gloves, P2/3 (T1 94% ES, T4 +91 Life, P3 OPEN) |
        // S2/3 ([F,T2] +28 Int, T1 18% Rarity, S3 OPEN).
        // `Omen of Dextral Exaltation + Greater Exalt` fills S3 -> `0-Omen Essence of Horror` ->
        // `0-Omen Preserved Rib -> Unveil` into P3: saves BOTH Dextral Crystallisation AND Sinistral
        // Necromancy (~0.60d saved) AND preserves T1 18% Rarity 50% of the time (strictly dominating
        // `Dextral Crystallisation + Essence of Horror`!).
        let mk_g = |id: &str, socks: u8, horror: bool, es: f64, res: f64, price: f64| SurfaceListing {
            id: id.into(),
            name: format!("Gloves {id}"),
            base_type: "Vaal Gloves".into(),
            ilvl: 82,
            sockets: socks,
            ms: 0,
            has_horror: horror,
            has_cbf: false,
            has_chill_imm: false,
            has_cb_imm: false,
            has_grenade: false,
            listed_es: es,
            proj_es: es,
            ele_res: res,
            chaos_res: 0.0,
            int_attr: 0.0,
            rarity: 0.0,
            minion_skills: 0,
            spell_skills: 0,
            melee_skills: 0,
            proj_skills: 0,
            cast_speed: 0.0,
            atk_speed: 0.0,
            es_recharge: 0.0,
            crit_score: 0.0,
            more_spell_dmg: 0.0,
            flat_atk_dmg: 0.0,
            spirit: 0.0,
            quality: 20,
            eff_res_score: res,
            fractured: false,
            crafted: horror,
            desecrated: false,
            corrupted: false,
            price_amount: price,
            price_currency: "divine".into(),
            price_div: price,
            price_label: format!("{price:.2}d"),
            indexed_utc: String::new(),
            key_stats: format!("{socks}S {es:.0} ES"),
            source_query: "test".into(),
        };
        let val = LiveSurfaceValuator::from_listings(
            "Gloves (INT)",
            vec![
                // 2S Horror Gloves across 160..300 ES (rising sharply with ES + suffix score)
                mk_g("h1", 2, true, 165.0, 20.0, 6.0),
                mk_g("h2", 2, true, 175.0, 65.0, 9.0),
                mk_g("h3", 2, true, 210.0, 25.0, 12.0),
                mk_g("h4", 2, true, 225.0, 65.0, 16.0),
                mk_g("h5", 2, true, 255.0, 30.0, 20.0),
                mk_g("h6", 2, true, 265.0, 75.0, 26.0),
                mk_g("h7", 2, true, 290.0, 75.0, 32.0),
                // 2S non-Horror Gloves
                mk_g("n1", 2, false, 165.0, 45.0, 3.0),
                mk_g("n2", 2, false, 195.0, 60.0, 4.5),
                mk_g("n3", 2, false, 230.0, 65.0, 7.0),
                mk_g("n4", 2, false, 265.0, 75.0, 10.0),
            ],
        );

        let poe2db = poe2_craft_solver::Poe2Db::load_from_str(
            r#"{
              "_meta": {"version": "dread-caress-regression"},
              "Gloves (INT)": {
                "prefix": [
                  {"family": "DefencesPercent", "tiers": [
                    {"ilvl": 75, "weight": 1000, "weight_known": true, "str": "(92—100)% increased Energy Shield", "name": "Seraphim's"},
                    {"ilvl": 54, "weight": 2000, "weight_known": true, "str": "(68—79)% increased Energy Shield", "name": "Resolute"}
                  ]},
                  {"family": "BaseLocalDefences", "tiers": [
                    {"ilvl": 79, "weight": 1000, "weight_known": true, "str": "+(45—51) to maximum Energy Shield", "name": "Unfaltering"},
                    {"ilvl": 54, "weight": 2000, "weight_known": true, "str": "+(31—39) to maximum Energy Shield", "name": "Dazzling"}
                  ]},
                  {"family": "IncreasedLife", "tiers": [
                    {"ilvl": 54, "weight": 2000, "weight_known": true, "str": "+(80—99) to maximum Life", "name": "Vigorous"}
                  ]},
                  {"family": "IncreasedMana", "tiers": [
                    {"ilvl": 35, "weight": 3000, "weight_known": true, "str": "+(60—79) to maximum Mana", "name": "Cobalt"}
                  ]}
                ],
                "suffix": [
                  {"family": "Intelligence", "tiers": [
                    {"ilvl": 70, "weight": 1000, "weight_known": true, "str": "+(27—30) to Intelligence", "name": "of the Genius"}
                  ]},
                  {"family": "ItemFoundRarity", "tiers": [
                    {"ilvl": 40, "weight": 1000, "weight_known": true, "str": "(15—18)% increased Rarity of Items found", "name": "of Excavation"}
                  ]},
                  {"family": "FireResistance", "tiers": [
                    {"ilvl": 60, "weight": 1000, "weight_known": true, "str": "+(36—40)% to Fire Resistance", "name": "of the Furnace"}
                  ]},
                  {"family": "ColdResistance", "tiers": [
                    {"ilvl": 60, "weight": 1000, "weight_known": true, "str": "+(36—40)% to Cold Resistance", "name": "of the Yeti"}
                  ]},
                  {"family": "StunThreshold", "tiers": [
                    {"ilvl": 35, "weight": 4000, "weight_known": true, "str": "+(30—49) to Stun Threshold", "name": "of the Oyster"}
                  ]},
                  {"family": "LifeRegen", "tiers": [
                    {"ilvl": 35, "weight": 4000, "weight_known": true, "str": "Regenerate (8—12) Life per second", "name": "of the Hydra"}
                  ]}
                ],
                "desecrated_prefix": [
                  {"ilvl": 65, "weight": 1000, "weight_known": true, "family": "DesecFlatES", "str": "+(42—48) to maximum Energy Shield", "lord": ""},
                  {"ilvl": 65, "weight": 1000, "weight_known": true, "family": "DesecHybES", "str": "(38—44)% increased Energy Shield+(20—24) to maximum Life", "lord": ""},
                  {"ilvl": 65, "weight": 1000, "weight_known": true, "family": "DesecMana", "str": "+(50—65) to maximum Mana", "lord": ""}
                ],
                "perfect_essence": [
                  {"gen": "suffix", "ilvl": 1, "name": "Essence of Horror", "family": "SocketedAugmentEffect", "str": "60% increased effect of Socketed Augments"}
                ]
              }
            }"#,
        )
        .expect("parse dread caress db");
        let pr = poe2_craft_solver::SolverPrices {
            cpd: 27.5,
            ex_per_div: 300.0,
            ..Default::default()
        }
        .with_price("Essence of Horror", 17.3)
            .with_price("Omen of Dextral Crystallisation", 5.2)
            .with_price("Omen of Sinistral Necromancy", 11.3)
            .with_price("Omen of Dextral Exaltation", 1.2)
            .with_price("Greater Exalted Orb", 0.3)
            .with_price("Preserved Rib", 0.7)
            .with_price("Omen of Abyssal Echoes", 14.0);
        let mut engine = poe2_craft_solver::CraftSolverEngine::from_parts(None, poe2db, pr);

        let dread_caress = "\
Item Class: Gloves
Rarity: Rare
Dread Caress
Vaal Gloves
--------
Quality: +20% (augmented)
Energy Shield: 120 (augmented)
--------
Sockets: S S
--------
Item Level: 82
--------
{ Prefix Modifier \"Seraphim's\" (Tier: 1) }
94(92-100)% increased Energy Shield
{ Prefix Modifier \"Vigorous\" (Tier: 4) }
+91(80-99) to maximum Life
{ Suffix Modifier \"of the Genius\" (Tier: 2) }
+28(27-30) to Intelligence (fractured)
{ Suffix Modifier \"of Excavation\" (Tier: 1) }
18(15-18)% increased Rarity of Items found
--------
Fractured Item";

        let rep = engine
            .solve_item_with_valuator(dread_caress, 3, &val)
            .expect("solve Dread Caress");

        let exalt_s = rep
            .ranked_lines
            .iter()
            .find(|m| m.kind == "EXALT_S" && m.action.contains("Greater Exalt"))
            .expect("Greater Exalt [+SUFFIX] must be ranked on Dread Caress");
        let horror = rep
            .ranked_lines
            .iter()
            .find(|m| m.kind == "ESSENCE_RARE" && m.action.contains("Horror"))
            .expect("Dextral Crystallisation + Horror must be ranked on Dread Caress");

        assert!(
            exalt_s.ev_d > horror.ev_d + 0.30,
            "Greater Exalt [+SUFFIX] ({:.2}d) MUST strictly dominate Dextral Crystallisation + Horror ({:.2}d) on Dread Caress (saves ~0.60d omens + 50% keeps T1 Rarity!)",
            exalt_s.ev_d,
            horror.ev_d
        );
        assert_eq!(
            rep.ranked_lines[0].kind, "EXALT_S",
            "#1 move on Dread Caress MUST be Greater Exalt [+SUFFIX], got: {} ({:.2}d)",
            rep.ranked_lines[0].action,
            rep.ranked_lines[0].ev_d
        );
    }

    #[test]
    fn jewellery_and_belt_minion_rarity_modeling_and_ood_fallback_never_crush_to_zero() {
        let count_stat_filters = |body: &serde_json::Value| -> usize {
            body["query"]["stats"]
                .as_array()
                .map(|groups| {
                    groups
                        .iter()
                        .map(|g| g["filters"].as_array().map_or(0, |f| f.len()))
                        .sum()
                })
                .unwrap_or(0)
        };

        // 1. All Amulet, Belt, Ring query specs obey <= 4 unauth stat filter cap and include
        //    High-Rarity Amulet, Minion Belt, and Minion Crit / Gold Rarity Ring lanes.
        for spec in amulet_query_specs()
            .iter()
            .chain(belt_query_specs().iter())
            .chain(ring_query_specs().iter())
        {
            let n = count_stat_filters(&spec.body);
            assert!(
                n <= 4,
                "Query '{}' exceeds GGG unauth 4-filter cap (got {n})",
                spec.tag
            );
        }
        assert!(amulet_query_specs().iter().any(|s| s.tag == "a_gold_rarity_spirit"));
        assert!(belt_query_specs().iter().any(|s| s.tag == "bl_minion_splash"));
        assert!(belt_query_specs().iter().any(|s| s.tag == "bl_minion_life_aoe"));
        assert!(ring_query_specs().iter().any(|s| s.tag == "rg_minion_crit"));
        assert!(ring_query_specs().iter().any(|s| s.tag == "rg_minion_crit_res"));
        assert!(ring_query_specs().iter().any(|s| s.tag == "rg_gold_rarity_chaos"));

        // 2. Trade2 listing parser extracts Melee Splash (WITHOUT false has_horror!), Minion Life/AoE/Offering,
        //    Minion Crit Chance/Dmg, Minion All Ele Res, and Gold Amulet implicit + explicit Rarity.
        let minion_belt_json = serde_json::json!({
            "id": "mb1",
            "item": {
                "name": "Anarchy Lock",
                "baseType": "Wide Belt",
                "ilvl": 80,
                "corrupted": false,
                "implicitMods": ["28% increased Flask Charges gained", "Has 2 Charm Slots"],
                "explicitMods": [
                    "Minions have 24% increased maximum Life",
                    "Offering Skills have 40% increased Duration",
                    "Minions have 19% increased Area of Effect"
                ],
                "craftedMods": ["Minions' Strikes have Melee Splash"]
            },
            "listing": { "indexed": "2026-12-22T00:00:00Z", "price": { "amount": 2.0, "currency": "divine" } }
        });
        let sl_belt = parse_trade2_surface_entry(&minion_belt_json, 28.0, 250.0, "bl_minion_splash")
            .expect("parse minion belt");
        assert!(!sl_belt.has_horror, "Melee Splash Belt MUST NOT set has_horror");
        assert!(sl_belt.has_minion_belt_mod(), "Minion Belt must enter Minion Belt stratum");
        assert!(sl_belt.more_spell_dmg >= 120.0, "full Minion score extracted, got {}", sl_belt.more_spell_dmg);
        assert!(sl_belt.proj_es >= 150.0, "proj_es includes Charm Slots + Minion score, got {}", sl_belt.proj_es);

        let minion_ring_json = serde_json::json!({
            "id": "mr1",
            "item": {
                "name": "Miracle Gyre",
                "baseType": "Prismatic Ring",
                "ilvl": 79,
                "corrupted": false,
                "implicitMods": ["+10% to all Elemental Resistances"],
                "explicitMods": [
                    "+131 to maximum Mana",
                    "+58 to maximum Life",
                    "Adds 16 to 25 Cold damage to Attacks",
                    "Minions have 34% increased Critical Hit Chance",
                    "Minions have 21% increased Critical Damage Bonus"
                ],
                "desecratedMods": ["+13% to Cold and Chaos Resistances"]
            },
            "listing": { "indexed": "2026-12-22T00:00:00Z", "price": { "amount": 5.0, "currency": "divine" } }
        });
        let sl_ring = parse_trade2_surface_entry(&minion_ring_json, 28.0, 250.0, "rg_minion_crit")
            .expect("parse minion ring");
        assert!(sl_ring.has_minion_ring_mod(), "Minion Crit Ring must enter Minion Ring stratum");
        assert!(sl_ring.more_spell_dmg >= 120.0, "Minion Crit score extracted, got {}", sl_ring.more_spell_dmg);

        let gold_amu_json = serde_json::json!({
            "id": "ga1",
            "item": {
                "name": "Phoenix Medallion",
                "baseType": "Gold Amulet",
                "ilvl": 80,
                "corrupted": false,
                "implicitMods": ["13% increased Rarity of Items found"],
                "explicitMods": [
                    "18% increased Rarity of Items found",
                    "+42 to Spirit",
                    "+38% to Fire Resistance",
                    "11% increased Rarity of Items found",
                    "+20% to Chaos Resistance"
                ]
            },
            "listing": { "indexed": "2026-12-22T00:00:00Z", "price": { "amount": 4.0, "currency": "divine" } }
        });
        let sl_amu = parse_trade2_surface_entry(&gold_amu_json, 28.0, 250.0, "a_gold_rarity_spirit")
            .expect("parse gold rarity amulet");
        assert_eq!(sl_amu.rarity, 42.0, "Gold Amulet implicit + P + S = 42% Rarity");
        assert_eq!(sl_amu.spirit, 42.0);
        assert_eq!(sl_amu.chaos_res, 20.0);

        // 3. Stale pre-warm surface (ONLY 1-ex spirit45 / bl_i82_base / cheap resist rings) MUST
        //    return `None` (clean GBDT fallback) instead of crushing our 4 real items to 0.00d / 0.17d!
        let pdb = poe2_craft_solver::Poe2Db::default();
        let phoenix_txt = concat!(
            "Item Class: Amulets\nRarity: Rare\nPhoenix Medallion\nGold Amulet\n--------\n",
            "Item Level: 80\n--------\n",
            "{ Implicit Modifier }\n13(12-20)% increased Rarity of Items found\n--------\n",
            "{ Prefix Modifier \"Hoarder's\" (Tier: 1) }\n18(16-19)% increased Rarity of Items found\n",
            "{ Prefix Modifier \"Girded\" (Tier: 2) }\n39(39-44)% increased Armour\n",
            "{ Prefix Modifier \"Viscountess'\" (Tier: 3) }\n+42(38-42) to Spirit\n",
            "{ Suffix Modifier \"of Magma\" (Tier: 2) }\n+38(36-40)% to Fire Resistance\n",
            "{ Suffix Modifier \"of Raiding\" (Tier: 2) }\n11(11-14)% increased Rarity of Items found\n",
            "{ Suffix Modifier \"of Exile\" (Tier: 2) }\n+20(20-23)% to Chaos Resistance\n",
        );
        let anarchy_txt = concat!(
            "Item Class: Belts\nRarity: Rare\nAnarchy Lock\nWide Belt\n--------\n",
            "Item Level: 80\n--------\n",
            "{ Implicit Modifier }\n28(20-30)% increased Flask Charges gained\n",
            "{ Implicit Modifier — Charm }\nHas 2(1-2) Charm Slots\n--------\n",
            "{ Prefix Modifier \"Renewing\" (Tier: 4) }\n22(17-22)% increased Flask Life Recovery rate\n",
            "{ Prefix Modifier \"Cerulean\" (Tier: 5) }\n+63(55-64) to maximum Mana\n",
            "{ Prefix Modifier \"Bolstering\" (Tier: 1) }\nMinions have 24(23-26)% increased maximum Life\n",
            "{ Suffix Modifier \"of Ceremony\" (Tier: 1) }\nOffering Skills have 40(36-45)% increased Duration\n",
            "{ Suffix Modifier \"of Storming\" (Tier: 1) }\nMinions have 19(17-20)% increased Area of Effect\n",
            "{ Crafted Suffix Modifier \"of Ravaging\" (Tier: 1) }\nMinions' Strikes have Melee Splash — Unscalable Value\n",
        );
        let miracle_txt = concat!(
            "Item Class: Rings\nRarity: Rare\nMiracle Gyre\nPrismatic Ring\n--------\n",
            "Quality (Minion Modifiers): +20% (augmented)\n--------\nItem Level: 79\n--------\n",
            "{ Implicit Modifier }\n+10(7-10)% to all Elemental Resistances\n--------\n",
            "{ Prefix Modifier \"Mazarine\" (Tier: 3) }\n+131(125-149) to maximum Mana\n",
            "{ Prefix Modifier \"Stalwart\" (Tier: 5) }\n+58(40-59) to maximum Life\n",
            "{ Prefix Modifier \"Polar\" (Tier: 2) }\nAdds 16(16-20) to 25(25-31) Cold damage to Attacks\n",
            "{ Suffix Modifier \"of Puncturing\" (Tier: 1) }\nMinions have 34(29-36)% increased Critical Hit Chance\n",
            "{ Suffix Modifier \"of Devastation\" (Tier: 1) }\nMinions have 21(21-25)% increased Critical Damage Bonus\n",
            "{ Desecrated Suffix Modifier \"of Kurgal\" (Tier: 1) }\n+13(13-17)% to Cold and Chaos Resistances\n",
        );
        let loath_txt = concat!(
            "Item Class: Rings\nRarity: Rare\nLoath Turn\nGold Ring\n--------\n",
            "Quality (Minion Modifiers): +18% (augmented)\n--------\nItem Level: 78\n--------\n",
            "{ Implicit Modifier }\n12(6-15)% increased Rarity of Items found\n--------\n",
            "{ Prefix Modifier \"Hoarder's\" (Tier: 1) }\n18(16-19)% increased Rarity of Items found\n",
            "{ Prefix Modifier \"Tempered\" (Tier: 2) }\nAdds 15(10-15) to 19(18-26) Physical Damage to Attacks\n",
            "{ Prefix Modifier \"Chalybeous\" (Tier: 4) }\n+107(105-124) to maximum Mana\n",
            "{ Suffix Modifier \"of Adaptation\" (Tier: 1) }\nMinions have +25(23-25)% to all Elemental Resistances\n",
            "{ Suffix Modifier \"of Devastation\" (Tier: 1) }\nMinions have 25(21-25)% increased Critical Damage Bonus\n",
            "{ Desecrated Suffix Modifier \"of Ulaman\" (Tier: 1) }\n+17(13-17)% to Lightning and Chaos Resistances\n",
        );

        let (st_ph, meta_ph) =
            poe2_craft_solver::state_from_parsed(&poe2_craft_solver::parse_poe2_item(phoenix_txt, &pdb).unwrap());
        let (st_an, meta_an) =
            poe2_craft_solver::state_from_parsed(&poe2_craft_solver::parse_poe2_item(anarchy_txt, &pdb).unwrap());
        let (st_mi, meta_mi) =
            poe2_craft_solver::state_from_parsed(&poe2_craft_solver::parse_poe2_item(miracle_txt, &pdb).unwrap());
        let (st_lo, meta_lo) =
            poe2_craft_solver::state_from_parsed(&poe2_craft_solver::parse_poe2_item(loath_txt, &pdb).unwrap());

        let stale_amu = LiveSurfaceValuator::from_listings(
            "Amulet",
            (0..5)
                .map(|i| SurfaceListing {
                    id: format!("sp{i}"),
                    name: "Junk Spirit".into(),
                    base_type: "Solar Amulet".into(),
                    ilvl: 80,
                    sockets: 0,
                    ms: 0,
                    has_horror: false,
                    has_cbf: false,
                    has_chill_imm: false,
                    has_cb_imm: false,
                    has_grenade: false,
                    listed_es: 0.0,
                    proj_es: 45.0,
                    ele_res: 20.0,
                    chaos_res: 0.0,
                    int_attr: 0.0,
                    rarity: 0.0,
                    minion_skills: 0,
                    spell_skills: 0,
                    melee_skills: 0,
                    proj_skills: 0,
                    cast_speed: 0.0,
                    atk_speed: 0.0,
                    es_recharge: 0.0,
                    crit_score: 0.0,
                    more_spell_dmg: 0.0,
                    flat_atk_dmg: 0.0,
                    spirit: 45.0,
                    quality: 0,
                    eff_res_score: 20.0,
                    fractured: false,
                    crafted: false,
                    desecrated: false,
                    corrupted: false,
                    price_amount: 1.0,
                    price_currency: "exalted".into(),
                    price_div: 0.003,
                    price_label: "1ex".into(),
                    indexed_utc: String::new(),
                    key_stats: "+45 Spirit".into(),
                    source_query: "a_spirit45".into(),
                })
                .collect(),
        );
        assert_eq!(
            stale_amu.eval_state_checked(&st_ph, &meta_ph),
            None,
            "Phoenix Medallion (42% Rarity + 42 Spirit) must return None on stale 1-ex spirit45 surface (never 0.00d!)"
        );

        let stale_belt = LiveSurfaceValuator::from_listings(
            "Belt",
            (0..5)
                .map(|i| SurfaceListing {
                    id: format!("bl{i}"),
                    name: "White Base".into(),
                    base_type: "Wide Belt".into(),
                    ilvl: 82,
                    sockets: 0,
                    ms: 0,
                    has_horror: false,
                    has_cbf: false,
                    has_chill_imm: false,
                    has_cb_imm: false,
                    has_grenade: false,
                    listed_es: 0.0,
                    proj_es: 80.0,
                    ele_res: 0.0,
                    chaos_res: 0.0,
                    int_attr: 0.0,
                    rarity: 0.0,
                    minion_skills: 0,
                    spell_skills: 0,
                    melee_skills: 0,
                    proj_skills: 0,
                    cast_speed: 0.0,
                    atk_speed: 0.0,
                    es_recharge: 0.0,
                    crit_score: 0.0,
                    more_spell_dmg: 0.0,
                    flat_atk_dmg: 0.0,
                    spirit: 0.0,
                    quality: 0,
                    eff_res_score: 0.0,
                    fractured: false,
                    crafted: false,
                    desecrated: false,
                    corrupted: false,
                    price_amount: 1.0,
                    price_currency: "exalted".into(),
                    price_div: 0.003,
                    price_label: "1ex".into(),
                    indexed_utc: String::new(),
                    key_stats: "Wide Belt".into(),
                    source_query: "bl_i82_base".into(),
                })
                .collect(),
        );
        assert_eq!(
            stale_belt.eval_state_checked(&st_an, &meta_an),
            None,
            "Anarchy Lock (Minion Belt) must return None on stale non-minion belt surface (never 0.00d!)"
        );

        let stale_ring = LiveSurfaceValuator::from_listings(
            "Ring",
            (0..5)
                .map(|i| SurfaceListing {
                    id: format!("rg{i}"),
                    name: "Res Ring".into(),
                    base_type: "Gold Ring".into(),
                    ilvl: 79,
                    sockets: 0,
                    ms: 0,
                    has_horror: false,
                    has_cbf: false,
                    has_chill_imm: false,
                    has_cb_imm: false,
                    has_grenade: false,
                    listed_es: 0.0,
                    proj_es: 50.0,
                    ele_res: 90.0,
                    chaos_res: 18.0,
                    int_attr: 0.0,
                    rarity: 0.0,
                    minion_skills: 0,
                    spell_skills: 0,
                    melee_skills: 0,
                    proj_skills: 0,
                    cast_speed: 0.0,
                    atk_speed: 0.0,
                    es_recharge: 0.0,
                    crit_score: 0.0,
                    more_spell_dmg: 0.0,
                    flat_atk_dmg: 0.0,
                    spirit: 0.0,
                    quality: 0,
                    eff_res_score: 123.0,
                    fractured: false,
                    crafted: false,
                    desecrated: false,
                    corrupted: false,
                    price_amount: 10.0,
                    price_currency: "chaos".into(),
                    price_div: 0.35,
                    price_label: "10c".into(),
                    indexed_utc: String::new(),
                    key_stats: "+90% Ele Res +18% Chaos".into(),
                    source_query: "rg_res_chaos".into(),
                })
                .collect(),
        );
        assert_eq!(
            stale_ring.eval_state_checked(&st_mi, &meta_mi),
            None,
            "Miracle Gyre (Minion Crit Ring) must return None on stale non-minion ring surface (never 0.17d!)"
        );
        assert_eq!(
            stale_ring.eval_state_checked(&st_lo, &meta_lo),
            None,
            "Loath Turn (Minion Res+Crit Gold Ring) must return None on stale non-minion ring surface (never 0.23d!)"
        );

        // 4. Once warmed with the new archetype queries, each slot prices accurately off live comps!
        let warm_amu = LiveSurfaceValuator::from_listings(
            "Amulet",
            (0..4)
                .map(|i| {
                    let mut l = sl_amu.clone();
                    l.id = format!("ga{i}");
                    l.price_div = 3.0 + (i as f64) * 0.5;
                    l
                })
                .collect(),
        );
        let (_, ph_fair) = warm_amu
            .eval_state_checked(&st_ph, &meta_ph)
            .expect("Phoenix Medallion prices cleanly on warmed Gold Rarity+Spirit surface");
        assert!(ph_fair >= 2.5, "Phoenix Medallion fair={ph_fair}d");

        let warm_belt = LiveSurfaceValuator::from_listings(
            "Belt",
            (0..4)
                .map(|i| {
                    let mut l = sl_belt.clone();
                    l.id = format!("mb{i}");
                    l.price_div = 1.5 + (i as f64) * 0.3;
                    l
                })
                .collect(),
        );
        let (_, an_fair) = warm_belt
            .eval_state_checked(&st_an, &meta_an)
            .expect("Anarchy Lock prices cleanly on warmed Minion Belt surface");
        assert!(an_fair >= 1.2, "Anarchy Lock fair={an_fair}d");

        let warm_ring = LiveSurfaceValuator::from_listings(
            "Ring",
            (0..4)
                .map(|i| {
                    let mut l = sl_ring.clone();
                    l.id = format!("mr{i}");
                    l.price_div = 4.0 + (i as f64) * 0.5;
                    l
                })
                .collect(),
        );
        let (_, mi_fair) = warm_ring
            .eval_state_checked(&st_mi, &meta_mi)
            .expect("Miracle Gyre prices cleanly on warmed Minion Crit Ring surface");
        assert!(mi_fair >= 3.0, "Miracle Gyre fair={mi_fair}d");
    }

    #[test]
    fn gloves_hybrid_surfaces_supported_and_generate_exact_equipment_filters() {
        assert_eq!(SUPPORTED_SURFACE_SLOTS.len(), 18);
        for alias in [
            "Gloves (STR/INT)",
            "gloves_str_int",
            "Gloves (DEX/INT)",
            "gloves_dex_int",
        ] {
            assert!(
                is_live_surface_supported(alias),
                "expected live surface support for {alias}"
            );
        }
        assert!(SUPPORTED_SURFACE_SLOTS.contains(&"Gloves (STR/INT)"));
        assert!(SUPPORTED_SURFACE_SLOTS.contains(&"Gloves (DEX/INT)"));

        let str_specs = gloves_hybrid_query_specs("str_int");
        assert_eq!(str_specs.len(), 5);
        for spec in &str_specs {
            let q = &spec.body["query"];
            assert_eq!(q["status"]["option"], "securable");
            assert_eq!(
                q["filters"]["type_filters"]["filters"]["category"]["option"],
                "armour.gloves"
            );
            assert_eq!(
                q["filters"]["type_filters"]["filters"]["rarity"]["option"],
                "nonunique"
            );
            assert_eq!(
                q["filters"]["misc_filters"]["filters"]["corrupted"]["option"],
                "false"
            );
            let eq = &q["filters"]["equipment_filters"]["filters"];
            assert_eq!(
                eq["ar"]["min"], 1,
                "Gloves (STR/INT) query {} must require ar.min=1 so pure-INT Vaal Gloves never pollute it",
                spec.tag
            );
            assert_eq!(
                eq["ev"]["max"], 0,
                "Gloves (STR/INT) query {} must require ev.max=0",
                spec.tag
            );
            let stat_count: usize = q["stats"]
                .as_array()
                .unwrap()
                .iter()
                .map(|g| g["filters"].as_array().map(|a| a.len()).unwrap_or(0))
                .sum();
            assert!(
                stat_count <= 4,
                "query {} exceeded 4 stat filters ({stat_count})",
                spec.tag
            );
        }

        let dex_specs = gloves_hybrid_query_specs("dex_int");
        assert_eq!(dex_specs.len(), 5);
        for spec in &dex_specs {
            let eq = &spec.body["query"]["filters"]["equipment_filters"]["filters"];
            assert_eq!(
                eq["ev"]["min"], 1,
                "Gloves (DEX/INT) query {} must require ev.min=1 so pure-INT Vaal Gloves never pollute it",
                spec.tag
            );
            assert_eq!(
                eq["ar"]["max"], 0,
                "Gloves (DEX/INT) query {} must require ar.max=0",
                spec.tag
            );
        }
    }

    #[test]
    fn gloves_str_int_108_es_horror_not_crushed_by_pure_int_clamp() {
        let mk_hyb = |id: &str, socks: u8, horror: bool, es: f64, res: f64, price: f64| SurfaceListing {
            id: id.into(),
            name: format!("Hybrid Gloves {id}"),
            base_type: "Gleaming Cuffs".into(),
            ilvl: 81,
            sockets: socks,
            ms: 0,
            has_horror: horror,
            has_cbf: false,
            has_chill_imm: false,
            has_cb_imm: false,
            has_grenade: false,
            listed_es: es,
            proj_es: es,
            ele_res: res,
            chaos_res: 0.0,
            int_attr: 0.0,
            rarity: 0.0,
            minion_skills: 0,
            spell_skills: 0,
            melee_skills: 0,
            proj_skills: 0,
            cast_speed: 0.0,
            atk_speed: 0.0,
            es_recharge: 0.0,
            crit_score: 0.0,
            more_spell_dmg: 0.0,
            flat_atk_dmg: 0.0,
            spirit: 0.0,
            quality: 20,
            eff_res_score: res,
            fractured: false,
            crafted: horror,
            desecrated: false,
            corrupted: false,
            price_amount: price,
            price_currency: "divine".into(),
            price_div: price,
            price_label: format!("{price:.2}d"),
            indexed_utc: String::new(),
            key_stats: format!("{socks}S {es:.0} ES"),
            source_query: if es < 60.0 {
                "g2_hyb_i80_base_floor".into()
            } else {
                "g2_hyb_horror_es70".into()
            },
        };

        let val = LiveSurfaceValuator::from_listings(
            "Gloves (STR/INT)",
            vec![
                mk_hyb("h1", 2, true, 90.0, 50.0, 14.0),
                mk_hyb("h2", 2, true, 102.0, 60.0, 18.0),
                mk_hyb("h3", 2, true, 110.0, 65.0, 22.0),
                mk_hyb("h4", 2, true, 125.0, 75.0, 28.0),
                mk_hyb("h5", 2, true, 140.0, 80.0, 35.0),
                mk_hyb("n2_1", 2, false, 88.0, 50.0, 4.0),
                mk_hyb("n2_2", 2, false, 100.0, 60.0, 5.5),
                mk_hyb("n2_3", 2, false, 112.0, 70.0, 7.0),
                mk_hyb("n2_4", 2, false, 126.0, 75.0, 9.0),
                mk_hyb("b1", 2, false, 40.0, 0.0, 0.5),
                mk_hyb("b2", 2, false, 45.0, 0.0, 0.6),
            ],
        );

        // Gleaming Cuffs (STR/INT): base_ar > 0, base_ev == 0, base_es = 24, 2S Q20 -> ~108 ES proj with Horror
        let meta_gleaming = ItemMeta {
            slot_id: SLOT_GLOVES,
            base_ar: 62,
            base_ev: 0,
            base_es: 24,
            ilvl: 81,
            sockets: 2,
            actual_sockets: 2,
            quality: 20,
            actual_quality: 20,
            ..ItemMeta::default()
        };
        let meta_pure_int = ItemMeta {
            slot_id: SLOT_GLOVES,
            base_ar: 0,
            base_ev: 0,
            base_es: 57,
            ilvl: 81,
            sockets: 2,
            ..ItemMeta::default()
        };
        let meta_dex_int = ItemMeta {
            slot_id: SLOT_GLOVES,
            base_ar: 0,
            base_ev: 62,
            base_es: 24,
            ilvl: 81,
            sockets: 2,
            ..ItemMeta::default()
        };
        assert!(val.covers_item(&meta_gleaming));
        assert!(!val.covers_item(&meta_pure_int));
        assert!(!val.covers_item(&meta_dex_int));

        // 2S Horror Gleaming Cuffs (~108 ES projected: (24 + 14) * 1.2 * (1 + 0.80 + 0.56) = 107.6 ES)
        let st_108 = CraftState::from_slice(&[
            pack_mod(0, FAM_PCT_ES, 1, 75, 80, 0),
            pack_mod(0, FAM_FLAT_ES, 1, 75, 14, 0),
            pack_mod(1, FAM_HORROR, 1, 1, 60, FLG_CRAFTED),
            pack_mod(1, FAM_GOOD_RES_T1, 1, 75, 42, 0),
            pack_mod(1, FAM_GOOD_INT, 2, 75, 25, 0),
        ]);
        let s_stats = LiveSurfaceValuator::extract_state_stats(&st_108, &meta_gleaming);
        assert!(s_stats.has_horror, "st_108 must have Horror flag set");
        assert!(
            (104.0..=114.0).contains(&s_stats.proj_es),
            "expected ~108 proj_es on Gleaming Cuffs, got {:.1}",
            s_stats.proj_es
        );

        let (fast_d, fair_d) = val
            .eval_state_checked(&st_108, &meta_gleaming)
            .expect("108 ES Gleaming Cuffs evaluates cleanly on Gloves (STR/INT) surface");
        assert!(
            (16.0..=28.0).contains(&fair_d),
            "108 ES 2S Horror Gleaming Cuffs must NOT be crushed by pure-INT <220 ES clamp (expected ~18-24d, got fast={fast_d:.2}d fair={fair_d:.2}d)"
        );
    }

    #[test]
    fn minion_ring_miracle_gyre_never_prefers_swift_alloy_over_sell_as_is() {
        let pdb = poe2_craft_solver::Poe2Db::load_from_str(
            r#"{
              "Ring": {
                "prefix": [
                  {
                    "family": "IncreasedMana",
                    "tags": ["mana"],
                    "tiers": [
                      {"ilvl": 68, "weight": 1000, "str": "+(125-149) to maximum Mana"}
                    ]
                  },
                  {
                    "family": "IncreasedLife",
                    "tags": ["life"],
                    "tiers": [
                      {"ilvl": 44, "weight": 1000, "str": "+(40-59) to maximum Life"}
                    ]
                  },
                  {
                    "family": "AddedColdDamage",
                    "tags": ["damage", "elemental", "cold", "attack"],
                    "tiers": [
                      {"ilvl": 68, "weight": 1000, "str": "Adds (16-20) to (25-31) Cold damage to Attacks"}
                    ]
                  }
                ],
                "suffix": [
                  {
                    "family": "MinionCriticalStrikeChance",
                    "tags": ["minion", "critical"],
                    "tiers": [
                      {"ilvl": 70, "weight": 600, "str": "Minions have (29-36)% increased Critical Hit Chance"}
                    ]
                  },
                  {
                    "family": "MinionCriticalStrikeMultiplier",
                    "tags": ["minion", "critical"],
                    "tiers": [
                      {"ilvl": 70, "weight": 600, "str": "Minions have (18-22)% increased Critical Damage Bonus"}
                    ]
                  },
                  {
                    "family": "ColdAndChaosResistance",
                    "tags": ["elemental", "cold", "chaos", "resistance"],
                    "tiers": [
                      {"ilvl": 65, "weight": 500, "str": "+(12-15)% to Cold and Chaos Resistances"}
                    ]
                  },
                  {
                    "family": "IncreasedAttackSpeed",
                    "tags": ["attack", "speed"],
                    "tiers": [
                      {"ilvl": 60, "weight": 800, "str": "(7-9)% increased Attack Speed"}
                    ]
                  }
                ],
                "perfect_essence": [
                  {
                    "gen": "Suffix",
                    "ilvl": 65,
                    "name": "Swift Alloy",
                    "family": "IncreasedAttackSpeed",
                    "is_alloy": true,
                    "tags": ["attack", "speed"],
                    "str": "(7-9)% increased Attack Speed"
                  }
                ]
              }
            }"#,
        )
        .expect("valid synthetic Ring poe2db");

        let mk_minion_ring = |id: &str, m_crit_c: u32, m_crit_d: u32, res_line: &str, price: f64| {
            let mut explicit = vec![
                "+110 to maximum Mana".to_string(),
                "+50 to maximum Life".to_string(),
                format!("Minions have {m_crit_c}% increased Critical Hit Chance"),
            ];
            if m_crit_d > 0 {
                explicit.push(format!("Minions have {m_crit_d}% increased Critical Damage Bonus"));
            }
            if !res_line.is_empty() {
                explicit.push(res_line.to_string());
            }
            let j = serde_json::json!({
                "id": id,
                "item": {
                    "name": format!("Minion Ring {id}"),
                    "baseType": "Prismatic Ring",
                    "ilvl": 79,
                    "corrupted": false,
                    "implicitMods": ["+10% to all Elemental Resistances"],
                    "explicitMods": explicit
                },
                "listing": { "indexed": "2026-12-23T00:00:00Z", "price": { "amount": price, "currency": "divine" } }
            });
            parse_trade2_surface_entry(&j, 28.0, 250.0, "rg_minion_crit").expect("parse comp")
        };

        let listings = vec![
            mk_minion_ring("mc1", 28, 0, "+12% to Cold Resistance", 1.2),
            mk_minion_ring("mc2", 30, 14, "+15% to Fire Resistance", 2.8),
            mk_minion_ring("mc3", 32, 18, "+12% to Chaos Resistance", 4.5),
            mk_minion_ring("mc4", 34, 20, "+14% to Cold and Chaos Resistances", 6.5),
            mk_minion_ring("mc5", 35, 21, "+15% to Cold and Chaos Resistances", 8.0),
        ];
        let valuator = LiveSurfaceValuator::from_listings("Ring", listings);

        // Verify compute_ring_suffix_score does NOT reward player atk_speed or flat_atk_dmg on Minion Rings
        let s_with_atk = compute_ring_suffix_score(
            40.0, 13.0, 0.0, 0.0, 25.0, 58.0, 131.0, 0.0, 8.0, 0.0, 130.0,
        );
        let s_no_atk = compute_ring_suffix_score(
            40.0, 13.0, 0.0, 0.0, 0.0, 58.0, 131.0, 0.0, 0.0, 0.0, 130.0,
        );
        assert!(
            (s_with_atk - s_no_atk).abs() < 1e-9,
            "Minion Ring suffix score must ignore player atk_speed/flat_atk_dmg (with={s_with_atk}, without={s_no_atk})"
        );

        let miracle_gyre = concat!(
            "Item Class: Rings\n",
            "Rarity: Rare\n",
            "Miracle Gyre\n",
            "Prismatic Ring\n",
            "--------\n",
            "Quality (Minion Modifiers): +20% (augmented)\n",
            "--------\n",
            "Item Level: 79\n",
            "--------\n",
            "{ Implicit Modifier }\n",
            "+10(7-10)% to all Elemental Resistances\n",
            "--------\n",
            "{ Prefix Modifier \"Mazarine\" (Tier: 3) }\n",
            "+131(125-149) to maximum Mana\n",
            "{ Prefix Modifier \"Stalwart\" (Tier: 5) }\n",
            "+58(40-59) to maximum Life\n",
            "{ Prefix Modifier \"Polar\" (Tier: 2) }\n",
            "Adds 16(16-20) to 25(25-31) Cold damage to Attacks\n",
            "{ Suffix Modifier \"of Puncturing\" (Tier: 1) }\n",
            "Minions have 34(29-36)% increased Critical Hit Chance\n",
            "{ Suffix Modifier \"of Destruction\" (Tier: 1) }\n",
            "Minions have 21(18-22)% increased Critical Damage Bonus\n",
            "{ Desecrated Suffix Modifier \"of Ulaman\" (Tier: 1) }\n",
            "+13(12-15)% to Cold and Chaos Resistances\n",
        );

        // Verify Miracle Gyre stays anchored on the Minion Ring surface (not OOD/None)
        let parsed = poe2_craft_solver::parse_poe2_item(miracle_gyre, &pdb)
            .expect("parse Miracle Gyre");
        let (st, meta) = poe2_craft_solver::state_from_parsed(&parsed);
        let anchored = valuator.eval_state_checked(&st, &meta);
        assert!(
            anchored.is_some(),
            "Double-T1 Minion Crit Ring Miracle Gyre must stay anchored on Minion Ring surface (widened OOD guard)"
        );

        // Solve Miracle Gyre: Swift Alloy must NEVER beat Sell As-Is!
        let prices = poe2_craft_solver::SolverPrices::test_fixture()
            .with_price("Swift Alloy", 1.0);
        let mut engine = poe2_craft_solver::CraftSolverEngine::from_parts(None, pdb, prices);
        let report = engine
            .solve_item_with_valuator(miracle_gyre, 2, &valuator)
            .expect("solve Miracle Gyre");

        if let Some(swift_mv) = report
            .ranked_lines
            .iter()
            .find(|m| m.action.contains("Swift Alloy") || m.short_name.contains("Swift Alloy"))
        {
            assert!(
                swift_mv.ev_d <= report.current_value_d + 1e-6,
                "Swift Alloy (ev={:.2}d, gain={:+.2}d) must NEVER beat Sell As-Is ({:.2}d) on Miracle Gyre!",
                swift_mv.ev_d,
                swift_mv.gain_d,
                report.current_value_d
            );
        }
        let top = report.ranked_lines.first().expect("must have #1 move");
        assert!(
            !top.action.contains("Swift Alloy") && !top.short_name.contains("Swift Alloy"),
            "#1 move on Miracle Gyre must NEVER be Swift Alloy, got: {} (ev={:.2}d vs as-is={:.2}d)",
            top.action,
            top.ev_d,
            report.current_value_d
        );
    }

    #[test]
    fn hybrid_gloves_parser_accepts_ar_es_and_ev_es_while_pure_int_still_rejects() {
        let str_int_glove = serde_json::json!({
            "id": "hg1",
            "item": {
                "name": "Kraken Palm",
                "baseType": "Gleaming Cuffs",
                "ilvl": 82,
                "corrupted": false,
                "sockets": [{}, {}],
                "properties": [{ "name": "Quality", "values": [["+20%", 1]] }],
                "extended": { "ar": 195, "ev": 0, "es": 108 },
                "explicitMods": [
                    "82% increased Armour and Energy Shield",
                    "+14 to maximum Energy Shield",
                    "+41% to Fire Resistance"
                ],
                "craftedMods": ["100% increased effect of Socketed Augmentations"]
            },
            "listing": { "indexed": "2026-12-23T00:00:00Z", "price": { "amount": 18.0, "currency": "divine" } }
        });
        let dex_int_glove = serde_json::json!({
            "id": "hg2",
            "item": {
                "name": "Wraith Grasp",
                "baseType": "Sombre Gloves",
                "ilvl": 81,
                "corrupted": false,
                "sockets": [{}],
                "properties": [{ "name": "Quality", "values": [["+20%", 1]] }],
                "extended": { "ar": 0, "ev": 180, "es": 92 },
                "explicitMods": [
                    "78% increased Evasion and Energy Shield",
                    "+35% to Cold Resistance"
                ]
            },
            "listing": { "indexed": "2026-12-23T00:00:00Z", "price": { "amount": 3.0, "currency": "divine" } }
        });

        let parsed_str = parse_trade2_surface_entry(&str_int_glove, 28.0, 250.0, "g2_hyb_horror_es70")
            .expect("g2_hyb_horror_es70 must accept STR/INT hybrid gloves with ar > 0");
        assert!(parsed_str.has_horror);
        assert_eq!(parsed_str.sockets, 2);
        assert!(
            (105.0..=125.0).contains(&parsed_str.proj_es),
            "expected ~108-114 proj_es on Gleaming Cuffs with 82% AR/ES + 14 flat ES + 2S Horror, got {}",
            parsed_str.proj_es
        );

        let parsed_dex = parse_trade2_surface_entry(&dex_int_glove, 28.0, 250.0, "g1_hyb_nohorror_es80")
            .expect("g1_hyb_nohorror_es80 must accept DEX/INT hybrid gloves with ev > 0");
        assert!(
            (30.0..=45.0).contains(&parsed_dex.proj_es),
            "expected ~35 proj_es on Sombre Gloves (base 15 ES) with 78% EV/ES + 1S Q20, got {}",
            parsed_dex.proj_es
        );
        assert!(
            parse_trade2_surface_entry(&str_int_glove, 28.0, 250.0, "g2_horror_es140").is_none(),
            "Pure-INT g2_horror_es140 must still reject STR/INT hybrid gloves with ar > 0"
        );
        assert!(
            parse_trade2_surface_entry(&dex_int_glove, 28.0, 250.0, "g1_nohorror_es160").is_none(),
            "Pure-INT g1_nohorror_es160 must still reject DEX/INT hybrid gloves with ev > 0"
        );
    }
}
