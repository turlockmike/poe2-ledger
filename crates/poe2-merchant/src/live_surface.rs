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
    CraftState, FAM_ATK_SPEED, FAM_BOW_PROJ_DMG, FAM_CAST_SPEED, FAM_CRIT_CHANCE, FAM_CRIT_MULTI,
    FAM_DESEC_CB, FAM_DESEC_RES_T1, FAM_DESEC_S, FAM_ELDRA_S, FAM_ES_RECHARGE, FAM_FLAT_ATK,
    FAM_FLAT_ELE, FAM_FLAT_ES, FAM_GOOD_CHAOS_RES, FAM_GOOD_INT, FAM_GOOD_RARITY, FAM_GOOD_RES,
    FAM_GOOD_RES_T1, FAM_GOOD_SPIRIT, FAM_MELEE_LVL, FAM_MINION, FAM_MS, FAM_PCT_ES, FAM_PROJ_LVL,
    FAM_SPELL_DMG, FAM_SPELL_LVL, FLG_CRAFTED, FLG_FRAC, ItemMeta, LeafValuator, SLOT_AMULET,
    SLOT_BODY, SLOT_BOOTS, SLOT_CROSSBOW, SLOT_FOCUS, SLOT_GLOVES, SLOT_HELMET, SLOT_SWORD,
    mod_fam, mod_side, mod_val, projected_defences, projected_es, slot_key_to_id,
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

/// Canonical slot ID alias for `Two-Hand Sword` Live Trade2 Surfaces (`SLOT_SWORD`).
pub const SLOT_TWO_HAND_SWORD: u8 = SLOT_SWORD;

/// All 8 canonical PoE2 1.0 slots with configured Live Trade2 Slot Surfaces.
pub const SUPPORTED_SURFACE_SLOTS: &[&str] = &[
    "Boots (INT)",
    "Gloves (INT)",
    "Helmet (INT)",
    "Focus",
    "Body Armour (INT)",
    "Amulet",
    "Two-Hand Sword",
    "Crossbow",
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

/// Canonicalize a supported Live Trade2 Slot Surface slot key, returning `(canonical_key, slot_id)`.
fn resolve_supported_surface_slot(slot_key: &str) -> Option<(&'static str, u8)> {
    match slot_key.trim().to_ascii_lowercase().as_str() {
        "boots (int)" | "boots_int" => Some(("Boots (INT)", SLOT_BOOTS)),
        "gloves (int)" | "gloves_int" => Some(("Gloves (INT)", SLOT_GLOVES)),
        "helmet (int)" | "helmet_int" => Some(("Helmet (INT)", SLOT_HELMET)),
        "focus" | "foci" => Some(("Focus", SLOT_FOCUS)),
        "body armour (int)" | "body_armour_int" | "body" => Some(("Body Armour (INT)", SLOT_BODY)),
        "amulet" | "amulets" => Some(("Amulet", SLOT_AMULET)),
        "two-hand sword" | "two_hand_sword" | "two hand sword" | "two-hand swords"
        | "twohand_sword" | "2h sword" => Some(("Two-Hand Sword", SLOT_TWO_HAND_SWORD)),
        "crossbow" | "crossbows" | "xbow" => Some(("Crossbow", SLOT_CROSSBOW)),
        _ => None,
    }
}

/// True if `slot_key` has a configured Live Trade2 Slot Surface profile
/// (`"Boots (INT)"`, `"Gloves (INT)"`, `"Helmet (INT)"`, `"Focus"`, `"Body Armour (INT)"`,
/// `"Amulet"`, `"Two-Hand Sword"`, `"Crossbow"`).
pub fn is_live_surface_supported(slot_key: &str) -> bool {
    resolve_supported_surface_slot(slot_key).is_some()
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
            || self.flat_atk_dmg >= 45.0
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

/// Declarative Trade2 query builder replacing four 100-line per-slot JSON closures.
struct SurfaceQueryBuilder {
    category: &'static str,
    pure_int: bool,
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
            pure_int: false,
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

    fn pure_int(mut self) -> Self { self.pure_int = true; self }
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
        if self.pure_int {
            equip_f.insert("ar".into(), serde_json::json!({ "max": 0 }));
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
            serde_json::json!({ "filters": { "category": { "option": self.category }, "rarity": { "option": "nonunique" } } }),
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

        SurfaceQuerySpec {
            tag,
            max_fetch,
            body: serde_json::json!({
                "query": {
                    "status": { "option": "securable" },
                    "stats": stat_groups,
                    "filters": serde_json::Value::Object(filters_obj)
                },
                "sort": { "price": "asc" }
            }),
        }
    }
}

fn boots_int_query_specs() -> Vec<SurfaceQuerySpec> {
    let b = || SurfaceQueryBuilder::new("armour.boots").sockets(2, None);
    vec![
        b().min_es(175).stat_range(STAT_MOVEMENT_SPEED, Some(35), None).horror(Some(true)).build("s2_ms35_horror_es175", 30),
        b().min_es(275).stat_range(STAT_MOVEMENT_SPEED, Some(35), None).horror(Some(true)).build("s2_ms35_horror_es275", 30),
        b().min_es(190).stat_range(STAT_MOVEMENT_SPEED, Some(35), None).horror(Some(false)).build("s2_ms35_nohorror_es190", 20),
        b().min_es(170).stat_range(STAT_MOVEMENT_SPEED, Some(30), Some(34)).horror(Some(true)).build("s2_ms30_horror_es170", 20),
        b().min_es(170).stat_range(STAT_MOVEMENT_SPEED, Some(25), Some(29)).horror(Some(true)).build("s2_ms25_horror_es170", 20),
        b().pure_int().min_es(55).min_ilvl(82).unfractured().build("s2_i82_base_floor", 20),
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
        g().sockets(2, None).min_es(40).min_ilvl(80).unfractured().build("g2_i80_base_floor", 20),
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
        f().min_es(200).stat_range(STAT_SPELL_LVL_EXP, Some(2), None).build("f_s2_es200", 20),
        f().min_es(200).stat_range(STAT_SPELL_LVL_EXP, Some(1), Some(1)).build("f_s1_es200", 20),
        f().min_es(240).group(noskill()).build("f_es240_noskill", 20),
        f().min_es(400).group(noskill()).build("f_es400_noskill", 20),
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
        b().min_es(800).group(spirit(45)).build("b_spirit45_es800", 20),
        b().min_es(860).group(spirit(45)).build("b_spirit45_es860", 20),
        b().min_es(185).sockets(3, None).min_quality(25).min_ilvl(79).build("b_3s_q25_base", 20),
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
        a().group(spirit_all(45)).build("a_spirit45", 20),
    ]
}

fn two_hand_sword_query_specs() -> Vec<SurfaceQuerySpec> {
    let sw = || SurfaceQueryBuilder::new("weapon.twosword");
    // 4 stat filters (strictly <= GGG unauth cap): +3 Attack (exp/crafted Battle) OR +4-5 Melee (exp/frac)
    let skill_2h = || {
        serde_json::json!({
            "type": "count", "value": { "min": 1 },
            "filters": [
                { "id": STAT_ATTACK_LVL_EXP, "value": { "min": 3 } },
                { "id": STAT_ATTACK_LVL_CRAFT, "value": { "min": 3 } },
                { "id": STAT_MELEE_LVL_EXP, "value": { "min": 4 } },
                { "id": STAT_MELEE_LVL_FRAC, "value": { "min": 4 } }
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
            .min_pdps(550)
            .group(skill_2h())
            .build("tws_2s_pdps550_skill", 25),
        sw().sockets(2, Some(2))
            .min_pdps(700)
            .group(skill_2h())
            .build("tws_2s_pdps700_skill", 25),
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
            .min_dps(450)
            .min_ilvl(81)
            .unfractured()
            .build("xb_2s_i81_base", 20),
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
        if rem_ms > 15_000 {
            bail!("HTTP 429 cooldown ({}s remaining)", rem_ms.div_ceil(1000));
        }
        std::thread::sleep(Duration::from_millis(rem_ms));
    } else if rl.next_allowed_epoch_ms > now_ms {
        let wait_ms = (rl.next_allowed_epoch_ms - now_ms).min(12_000);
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
    // Keep pure ES items for pure-ES surfaces (skip hybrid AR/ES or EV/ES bases)
    let is_pure_es_query = source_query.starts_with("s2_")
        || source_query.starts_with("g1_")
        || source_query.starts_with("g2_")
        || source_query.starts_with("h_")
        || source_query.starts_with("f_")
        || source_query.starts_with("b_");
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
    let is_2h_sword = source_query.starts_with("tws_")
        || subcat_low == "twosword"
        || bt_low.contains("greatsword")
        || bt_low.contains("claymore")
        || bt_low.contains("flamberge")
        || bt_low.contains("zweihander")
        || bt_low.contains("broadblade")
        || bt_low.contains("two-hand sword")
        || bt_low.contains("two hand sword");

    // Collect explicit / desecrated / fractured / crafted mod lines (EXCLUDING runeMods so
    // socketed Resistance Runes do not inflate eff_res_score or distort projected ES!).
    // Note: GGG PoE2 1.0 Trade2 returns mod entries as either strings OR `{ "description": "..." }` objects.
    let mut flat_es = 0i32;
    let mut inc_es = 0i32;
    let mut pct_max_es = 0.0f64;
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
                    if is_crossbow {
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
                if (is_2h_sword || is_crossbow)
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
                if low.contains("increased energy shield")
                    && !low.contains("recharge")
                    && !low.contains("minion")
                    && !low.contains("maximum")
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

    // Amulet implicits (e.g. Solar Amulet +10..15 Spirit, Gold Amulet Rarity, Attribute/Res bases)
    if is_amulet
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
                if low.contains("to spirit")
                    && !low.contains("reservation")
                    && !low.contains("minion")
                {
                    spirit += v;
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
                }
            }
        }
    }

    // Exact Q20 + sockets * Greater Iron Rune ES projection:
    // - 2S Boots/Gloves: +28% per socket w/ Horror (+56% total) vs +18% per socket w/o Horror (+36% total)
    // - Focus / Gloves / Helmet: uncorrupted 0S items project 1 Artificer socket (+18% Greater Iron)
    let eff_sockets = if is_focus || is_gloves || is_helmet {
        sockets.max(1)
    } else {
        sockets
    };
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
    let per_rune = if has_horror && !is_focus { 28 } else { 18 };
    let rune_inc = ((eff_sockets as i32) * per_rune).max(obs_rune_es);
    let q_mult = 1.0 + (quality.max(20) as f64) * 0.01;
    let (listed_stat_out, proj_es) = if is_2h_sword {
        let pdps_v = if listed_pdps > 0.0 {
            listed_pdps
        } else {
            listed_dps
        };
        (pdps_v.round(), pdps_v.round())
    } else if is_crossbow {
        let dps_v = if listed_dps > 0.0 {
            listed_dps
        } else {
            listed_pdps
        };
        (dps_v.round(), dps_v.round())
    } else if is_amulet {
        (listed_es.round(), spirit.round())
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

    let eff_res_score = if is_2h_sword {
        compute_two_hand_sword_suffix_score(
            atk_speed,
            crit_score,
            int_attr,
            flat_atk_dmg,
            more_spell_dmg,
        )
    } else if is_crossbow {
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
        )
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
        // Spell Crit & Mana Cost Efficiency add zero value for Minion builds.
        ele_res
            + 1.70 * chaos_res
            + 0.9 * int_attr
            + 1.25 * es_recharge
            + 0.40 * cast_speed
            + 0.35 * more_spell_dmg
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
        + 1.65 * rarity
        + 2.20 * cast_speed
        + 0.85 * crit_score
        + 0.75 * flat_es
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
            "Live Trade2 surface warming is not yet configured for slot '{slot_key}' (currently supported: Boots (INT), Gloves (INT), Helmet (INT), Focus, Body Armour (INT), Amulet, Two-Hand Sword, Crossbow)"
        );
    };
    let specs = match slot_id {
        SLOT_BOOTS => boots_int_query_specs(),
        SLOT_GLOVES => gloves_int_query_specs(),
        SLOT_HELMET => helmet_int_query_specs(),
        SLOT_FOCUS => focus_query_specs(),
        SLOT_BODY => body_armour_int_query_specs(),
        SLOT_AMULET => amulet_query_specs(),
        SLOT_TWO_HAND_SWORD => two_hand_sword_query_specs(),
        SLOT_CROSSBOW => crossbow_query_specs(),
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

        // Partial-save after each productive query so a subsequent 429 or interruption never loses fresh data!
        if fetched_here > 0 && !listings.is_empty() {
            let partial = LiveSlotSurface {
                schema_version: LIVE_SURFACE_SCHEMA_VERSION,
                league: eff_league.to_string(),
                slot_key: canon_key.to_string(),
                slot_id,
                fetched_at_utc: Utc::now().format("%Y-%m-%dT%H:%M:%SZ").to_string(),
                fetched_at_epoch_s: now_epoch_secs(),
                chaos_per_div,
                ex_per_div,
                queries: queries_meta.clone(),
                listings: listings.clone(),
            };
            let _ = save_live_surface_atomic(&surf_path, &partial);
        }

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
            let keep = match slot_id {
                SLOT_BOOTS => old.ms > 0 || old.source_query == "s2_i82_base_floor",
                SLOT_GLOVES => old.proj_es >= 50.0 || old.source_query == "g2_i80_base_floor",
                SLOT_HELMET => old.proj_es >= 150.0 || old.source_query == "h_2s_i80_base",
                SLOT_FOCUS => old.proj_es >= 100.0,
                _ => true,
            };
            if keep && seen_ids.insert(old.id.clone()) {
                listings.push(old);
            }
        }
    }

    if listings.is_empty() {
        if let Some(stale) = load_live_surface(&surf_path) {
            return Ok(stale);
        }
        bail!("Live Trade2 surface warming returned 0 listings for {canon_key}");
    }

    let surface = LiveSlotSurface {
        schema_version: LIVE_SURFACE_SCHEMA_VERSION,
        league: eff_league.to_string(),
        slot_key: canon_key.to_string(),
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

#[derive(Copy, Clone, Eq, PartialEq, Hash, Debug, Default)]
struct StratumKey {
    sockets: u8,
    ms_tier: u8,
    has_horror: bool,
    minion_skills: u8,
    spell_skills: u8,
    melee_skills: u8,
    proj_skills: u8,
    spirit_tier: u8,
    has_grenade: bool,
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
    fractured: bool,
    crafted: bool,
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

    // 1. Protect against lone 1d snipe / price-fixer outlier dragging a 10–15d stratum down!
    let mut start = 0usize;
    if n >= 4 && slice[0].0 < slice[1].0 * 0.55 {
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
    /// Build a fast valuator from a warmed [`LiveSlotSurface`].
    pub fn from_surface(surface: LiveSlotSurface) -> Self {
        let slot_id = surface.slot_id;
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
                    if !l.fractured
                        && !l.crafted
                        && !l.has_horror
                        && l.ilvl >= 80
                        && l.sockets >= 2
                        && (l.source_query == "g2_i80_base_floor" || l.proj_es < 115.0)
                    {
                        base_prices.push((l.price_div, 1.0));
                    }
                    if l.proj_es >= 55.0 {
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
                        && l.base_type.eq_ignore_ascii_case("vile robe")
                        && (l.source_query == "b_3s_q25_base" || l.proj_es < 300.0)
                    {
                        base_prices.push((l.price_div, 1.0));
                    }
                    if l.proj_es >= 500.0 {
                        let key = StratumKey {
                            spirit_tier: bucket_spirit(l.spirit),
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
                    let key = StratumKey {
                        minion_skills: l.minion_skills.min(3),
                        spell_skills: l.spell_skills.min(3),
                        melee_skills: l.melee_skills.min(3),
                        proj_skills: l.proj_skills.min(3),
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
                        && (l.source_query == "tws_2s_pdps700_base" || l.melee_skills < 3)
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
                    if !l.fractured
                        && !l.crafted
                        && l.ilvl >= 81
                        && l.sockets >= 2
                        && (l.source_query == "xb_2s_i81_base" || l.proj_skills < 5)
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
                    SLOT_GLOVES => 75.0,
                    SLOT_FOCUS => 160.0,
                    SLOT_HELMET => 220.0,
                    SLOT_BODY => 750.0,
                    SLOT_AMULET => 0.0,
                    SLOT_TWO_HAND_SWORD => 450.0,
                    SLOT_CROSSBOW => 350.0,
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
                match (strata.get(&k_h), strata.get(&k_nh)) {
                    (Some(h_pts), Some(nh_pts)) if h_pts.len() >= 4 && nh_pts.len() >= 4 => {
                        let h_mid: Vec<(f64, f64)> = h_pts
                            .iter()
                            .filter(|p| (140.0..=300.0).contains(&p.proj_es))
                            .map(|p| (p.price_div, 1.0))
                            .collect();
                        let nh_mid: Vec<(f64, f64)> = nh_pts
                            .iter()
                            .filter(|p| (140.0..=300.0).contains(&p.proj_es))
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

        // Empirical 1S / 2S discount ratio for Gloves (INT)
        let one_socket_ratio = if slot_id == SLOT_GLOVES {
            let k2 = StratumKey {
                sockets: 2,
                ..Default::default()
            };
            let k1 = StratumKey {
                sockets: 1,
                ..Default::default()
            };
            match (strata.get(&k2), strata.get(&k1)) {
                (Some(p2), Some(p1)) if p2.len() >= 4 && p1.len() >= 4 => {
                    let s2: Vec<(f64, f64)> = p2
                        .iter()
                        .filter(|p| (120.0..=260.0).contains(&p.proj_es))
                        .map(|p| (p.price_div, 1.0))
                        .collect();
                    let s1: Vec<(f64, f64)> = p1
                        .iter()
                        .filter(|p| (120.0..=260.0).contains(&p.proj_es))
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

        Self {
            slot_id,
            surface,
            strata,
            horror_discount_ratio,
            one_socket_ratio,
            clean_base_floor_div,
            stratum_es_slope,
            stratum_res_slope,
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
        if meta.slot_id != self.slot_id || self.strata.is_empty() {
            return false;
        }
        match self.slot_id {
            SLOT_BOOTS => meta.base_ar == 0 && meta.base_ev == 0 && meta.sockets >= 1,
            SLOT_GLOVES => meta.base_ar == 0 && meta.base_ev == 0 && meta.sockets >= 1,
            SLOT_HELMET => meta.base_ar == 0 && meta.base_ev == 0,
            SLOT_FOCUS => true,
            SLOT_BODY => meta.base_ar == 0 && meta.base_ev == 0,
            SLOT_AMULET => true,
            SLOT_TWO_HAND_SWORD => true,
            SLOT_CROSSBOW => true,
            _ => false,
        }
    }

    /// Summarize all populated strata in this surface for terminal diagnostics.
    pub fn strata_summaries(&self) -> Vec<StratumSummary> {
        let mut keys: Vec<StratumKey> = self.strata.keys().copied().collect();
        keys.sort_by_key(|k| {
            (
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
                SLOT_BODY => match k.spirit_tier {
                    2 => "Pure ES · 55+ Spirit".into(),
                    1 => "Pure ES · 45-54 Spirit".into(),
                    _ => "Pure ES (No Spirit)".into(),
                },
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
                        "0 Skill (Spirit)".into()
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
        let mut has_cbf = false;
        let mut has_cb = false;
        let is_weapon_surface = matches!(meta.slot_id, SLOT_TWO_HAND_SWORD | SLOT_CROSSBOW);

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
                FAM_GOOD_RES | FAM_GOOD_RES_T1 | FAM_DESEC_RES_T1 => ele_res += v,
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
                FAM_SPELL_DMG if s == 0 => {
                    more_spell_dmg += v;
                    if is_weapon_surface {
                        weapon_extra_dmg += v;
                    }
                }
                FAM_FLAT_ATK | FAM_FLAT_ELE => flat_atk_dmg += v,
                FAM_BOW_PROJ_DMG => bow_proj_dmg += v,
                FAM_ELDRA_S if mod_val(m) == 1 => ele_res += 12.0,
                FAM_ELDRA_S => has_cbf = true,
                FAM_DESEC_CB => has_cb = true,
                _ => {}
            }
        }

        // On Amulets, include implicit bonuses (e.g. Solar Amulet +10..15 Spirit, Gold Amulet Rarity)
        if meta.slot_id == SLOT_AMULET {
            spirit += meta.extra_bonus[5].max(0.0);
            ele_res += meta.extra_bonus[9].max(0.0);
            chaos_res += meta.extra_bonus[10].max(0.0);
            int_attr += meta.extra_bonus[11].max(0.0);
            rarity += meta.extra_bonus[12].max(0.0);
            cast_speed += meta.extra_bonus[7].max(0.0);
            crit_score += meta.extra_bonus[22].max(0.0) + meta.extra_bonus[23].max(0.0);
            pct_max_es += meta.extra_bonus[0].max(0.0);
        }

        let proj_es = if meta.slot_id == SLOT_AMULET {
            spirit
        } else if meta.slot_id == SLOT_TWO_HAND_SWORD {
            let (tot_dps, phys_dps, _) = projected_defences(st, meta, false);
            if phys_dps > 0 {
                phys_dps as f64
            } else {
                tot_dps as f64
            }
        } else if meta.slot_id == SLOT_CROSSBOW {
            let (tot_dps, _, _) = projected_defences(st, meta, false);
            tot_dps as f64
        } else {
            projected_es(st, meta, false) as f64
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
            SLOT_AMULET => compute_amulet_suffix_score(
                pct_max_es,
                ele_res,
                chaos_res,
                int_attr,
                rarity,
                cast_speed,
                crit_score,
                flat_es,
            ),
            SLOT_TWO_HAND_SWORD => compute_two_hand_sword_suffix_score(
                atk_speed,
                crit_score,
                int_attr,
                bow_proj_dmg,
                weapon_extra_dmg,
            ),
            SLOT_CROSSBOW => compute_crossbow_suffix_score(
                atk_speed,
                crit_score,
                int_attr,
                bow_proj_dmg,
                weapon_extra_dmg,
            ),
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
            SLOT_TWO_HAND_SWORD | SLOT_CROSSBOW => 5,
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
            fractured,
            crafted,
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
            SLOT_GLOVES => 90.0,
            SLOT_FOCUS => 180.0,
            SLOT_HELMET => 260.0,
            SLOT_BODY => 800.0,
            SLOT_AMULET => 0.0,
            SLOT_TWO_HAND_SWORD => 450.0,
            SLOT_CROSSBOW => 350.0,
            _ => 170.0,
        };
        let min_es_anchor = *self.stratum_min_es.get(&key).unwrap_or(&default_anchor);
        let query_es = proj_es.max(min_es_anchor);

        // Binary search to locate neighborhood around `query_es` in O(log n)
        let pos = pts.partition_point(|p| p.proj_es < query_es);
        let (half_band, wide_band) = match self.slot_id {
            SLOT_FOCUS => ((query_es * 0.09).max(26.0), (query_es * 0.18).max(52.0)),
            SLOT_HELMET => ((query_es * 0.08).max(32.0), (query_es * 0.16).max(65.0)),
            SLOT_BODY => ((query_es * 0.06).max(50.0), (query_es * 0.14).max(120.0)),
            SLOT_AMULET => (14.0, 28.0),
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
            SLOT_GLOVES => (34.0, 44.0, 0.50),
            SLOT_AMULET => (10.0, 34.0, 0.75),
            SLOT_TWO_HAND_SWORD | SLOT_CROSSBOW => (55.0, 45.0, 0.55),
            _ => (28.0, 48.0, 0.45),
        };

        let slice = &pts[lo..hi];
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
        let w_floor = if matches!(self.slot_id, SLOT_FOCUS | SLOT_AMULET) {
            max_w * 0.05
        } else {
            0.0
        };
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

        let (mut q_fast, mut q_fair) = if self.slot_id == SLOT_FOCUS {
            robust_weighted_quantiles_cfg(&weighted[..wn], true, 0.46)
        } else if self.slot_id == SLOT_AMULET && an >= 1 {
            robust_weighted_quantiles_cfg(&active[..an], false, 0.42)
        } else if matches!(self.slot_id, SLOT_BOOTS | SLOT_CROSSBOW | SLOT_TWO_HAND_SWORD) {
            robust_weighted_quantiles_cfg(&weighted[..wn], false, 0.50)
        } else {
            robust_weighted_quantiles(&weighted[..wn])
        };

        // Smooth empirical ES (or Spirit on Amulet) extrapolation when query_es differs from neighbor centroid.
        // Inside the observed slice `[slice_min_es..slice_max_es]`, the Gaussian ES kernel already
        // centers weights on `query_es`, so dampen residual negative centroid drift to avoid
        // double-discounting lower-boundary items (e.g. 184-198 ES Boots when listings start at 184 ES).
        let default_slope = match self.slot_id {
            SLOT_AMULET => 0.028,
            SLOT_TWO_HAND_SWORD => 0.007,
            SLOT_CROSSBOW => 0.008,
            _ => 0.006,
        };
        let slope = *self.stratum_es_slope.get(&key).unwrap_or(&default_slope);
        let (es_delta, es_mult) = if self.slot_id == SLOT_AMULET {
            let d = (query_es - mean_es).clamp(-45.0, 45.0);
            (d, (slope * d).exp().clamp(0.35, 2.50))
        } else if matches!(self.slot_id, SLOT_TWO_HAND_SWORD | SLOT_CROSSBOW) {
            let d = (query_es - mean_es).clamp(-180.0, 220.0);
            let inside_slice = query_es >= slice_min_es && query_es <= slice_max_es;
            let eff_slope = if inside_slice && d < 0.0 {
                slope * 0.40
            } else {
                slope
            };
            (d, (eff_slope * d).exp().clamp(0.35, 3.00))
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
        ) {
            let r_slope = *self.stratum_res_slope.get(&key).unwrap_or(&0.009);
            let res_delta = (eff_res - mean_res).clamp(-75.0, 85.0);
            (r_slope * res_delta).exp().clamp(0.45, 2.20)
        } else {
            let res_delta = (eff_res - mean_res).clamp(-55.0, 75.0);
            (1.0 + 0.0040 * res_delta).clamp(0.75, 1.35)
        };

        // Smooth sub-min-ES (or sub-min-Spirit on Amulets) decay when item lacks primary prefix
        let low_es_mult = if proj_es < min_es_anchor && min_es_anchor > 1.0 {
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
                (proj_es / min_es_anchor).clamp(0.20, 1.0).powf(exp)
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
        let is_clean_base = !s.fractured && !s.crafted && meta.ilvl >= 82 && socks >= 2;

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

    fn eval_gloves_state(&self, s: ExtractedStateStats, meta: &ItemMeta) -> (f64, f64) {
        let socks = meta.sockets.clamp(1, 2);
        let is_clean_2s_base = !s.fractured && !s.crafted && meta.ilvl >= 80 && socks >= 2;

        let direct_key = StratumKey {
            sockets: socks,
            has_horror: s.has_horror,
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

        let (mut q_fast, mut q_fair) = if self.strata.get(&direct_key).is_some_and(|v| v.len() >= 4)
        {
            self.eval_in_stratum(direct_key, s.proj_es, s.eff_res)
                .unwrap_or((0.0, 0.0))
        } else if socks == 2 && !s.has_horror {
            let (hf, hm) = self
                .eval_in_stratum(k2_h, s.proj_es, s.eff_res)
                .unwrap_or((0.0, 0.0));
            (
                hf * self.horror_discount_ratio,
                hm * self.horror_discount_ratio,
            )
        } else if socks == 1 && s.has_horror {
            let (hf, hm) = self
                .eval_in_stratum(k2_h, s.proj_es, s.eff_res)
                .unwrap_or((0.0, 0.0));
            (hf * self.one_socket_ratio, hm * self.one_socket_ratio)
        } else if socks == 1 {
            if let Some((f2, m2)) = self.eval_in_stratum(k2_nh, s.proj_es, s.eff_res) {
                (f2 * self.one_socket_ratio, m2 * self.one_socket_ratio)
            } else {
                let (hf, hm) = self
                    .eval_in_stratum(k2_h, s.proj_es, s.eff_res)
                    .unwrap_or((0.0, 0.0));
                let r = self.horror_discount_ratio * self.one_socket_ratio;
                (hf * r, hm * r)
            }
        } else {
            self.eval_in_stratum(k2_nh, s.proj_es, s.eff_res)
                .unwrap_or((0.0, 0.0))
        };

        // Low-ES Horror clamp on Gloves: the warmed 2S Horror stratum starts around 220+ ES,
        // so low-ES (<220 ES) Horror gloves must not extrapolate onto 250-350 ES Horror comps.
        if s.has_horror && s.proj_es < 220.0 {
            let t = ((s.proj_es - 110.0) / 110.0).clamp(0.12, 1.0);
            let atten = t * t;
            q_fast *= atten;
            q_fair *= atten;
        }

        // Crafted-without-Horror permanent lockout penalty on 2S Gloves (blocks Essence of Horror!)
        if socks >= 2 && !s.has_horror && s.crafted {
            q_fast *= 0.55;
            q_fair *= 0.55;
        }

        // Cap 2S NO-Horror strictly below 2S Horror at the same item so slamming Horror reflects its true premium
        if socks >= 2
            && !s.has_horror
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

        (round_surface_div(q_fast), round_surface_div(q_fair))
    }

    fn eval_helmet_state(&self, s: ExtractedStateStats, meta: &ItemMeta) -> (f64, f64) {
        let is_clean_2s_base = !s.fractured && !s.crafted && meta.ilvl >= 80 && meta.sockets >= 2;
        let socks = meta.sockets.clamp(1, 2);
        let mk = |sk: u8, m: u8| StratumKey {
            sockets: sk,
            minion_skills: m,
            ..Default::default()
        };
        let eval_for_m = |m: u8| -> Option<(f64, f64)> {
            let direct = mk(socks, m);
            if self.strata.get(&direct).is_some_and(|v| v.len() >= 3) {
                self.eval_in_stratum(direct, s.proj_es, s.eff_res)
            } else {
                let alt_sk = if socks >= 2 { 1 } else { 2 };
                self.eval_in_stratum(direct, s.proj_es, s.eff_res)
                    .or_else(|| self.eval_in_stratum(mk(alt_sk, m), s.proj_es, s.eff_res))
            }
        };
        let (mut q_fast, mut q_fair) = if s.minion_skills >= 2 {
            eval_for_m(2)
                .or_else(|| eval_for_m(0).map(|(f, m)| (f * 2.20, m * 2.20)))
                .unwrap_or((0.0, 0.0))
        } else if s.minion_skills == 1 {
            match (eval_for_m(0), eval_for_m(2)) {
                (Some((f0, m0)), Some((f2, m2))) => (
                    (0.75 * f0 + 0.25 * f2).max(f0 * 1.15),
                    (0.75 * m0 + 0.25 * m2).max(m0 * 1.15),
                ),
                (Some((f0, m0)), None) => (f0 * 1.20, m0 * 1.20),
                (None, Some((f2, m2))) => (f2 * 0.35, m2 * 0.35),
                (None, None) => (0.0, 0.0),
            }
        } else {
            eval_for_m(0).unwrap_or((0.0, 0.0))
        };

        if is_clean_2s_base && self.clean_base_floor_div > 0.0 {
            q_fair = q_fair.max(self.clean_base_floor_div);
            q_fast = q_fast.max(self.clean_base_floor_div * 0.85);
        }

        (round_surface_div(q_fast), round_surface_div(q_fair))
    }

    fn eval_focus_state(&self, s: ExtractedStateStats) -> (f64, f64) {
        let mk = |m: u8, sp: u8| StratumKey {
            minion_skills: m,
            spell_skills: sp,
            ..Default::default()
        };
        let direct = mk(s.minion_skills, s.spell_skills);
        let (q_fast, q_fair) = if self.strata.get(&direct).is_some_and(|v| v.len() >= 4) {
            self.eval_in_stratum(direct, s.proj_es, s.eff_res)
                .unwrap_or((0.0, 0.0))
        } else if s.minion_skills >= 2 {
            let (f, m) = self
                .eval_in_stratum(mk(1, s.spell_skills), s.proj_es, s.eff_res)
                .or_else(|| self.eval_in_stratum(mk(1, 0), s.proj_es, s.eff_res))
                .unwrap_or((0.0, 0.0));
            (f * 1.85, m * 1.85)
        } else if s.spell_skills >= 2 {
            let (f, m) = self
                .eval_in_stratum(mk(s.minion_skills, 1), s.proj_es, s.eff_res)
                .or_else(|| self.eval_in_stratum(mk(0, 1), s.proj_es, s.eff_res))
                .unwrap_or((0.0, 0.0));
            (f * 1.80, m * 1.80)
        } else if s.minion_skills >= 1 && s.spell_skills >= 1 {
            let a = self
                .eval_in_stratum(mk(1, 0), s.proj_es, s.eff_res)
                .unwrap_or((0.0, 0.0));
            let b = self
                .eval_in_stratum(mk(0, 1), s.proj_es, s.eff_res)
                .unwrap_or((0.0, 0.0));
            (a.0.max(b.0) * 1.10, a.1.max(b.1) * 1.10)
        } else if let Some(res) = self.eval_in_stratum(direct, s.proj_es, s.eff_res) {
            res
        } else {
            self.eval_in_stratum(mk(0, 0), s.proj_es, s.eff_res)
                .unwrap_or((0.0, 0.0))
        };

        (round_surface_div(q_fast), round_surface_div(q_fair))
    }

    fn eval_body_state(&self, s: ExtractedStateStats, meta: &ItemMeta) -> (f64, f64) {
        let is_clean_3s_base = !s.fractured
            && !s.crafted
            && meta.ilvl >= 79
            && meta.sockets >= 3
            && meta.actual_quality >= 25;
        let mk = |st_tier: u8| StratumKey {
            spirit_tier: st_tier,
            ..Default::default()
        };
        let direct = mk(s.spirit_tier);
        let (mut q_fast, mut q_fair) = if self.strata.get(&direct).is_some_and(|v| v.len() >= 3) {
            self.eval_in_stratum(direct, s.proj_es, s.eff_res)
                .unwrap_or((0.0, 0.0))
        } else if s.spirit_tier == 2 {
            // Fall back to 45-54 Spirit stratum with T1/T2 Spirit premium if 55+ stratum is sparse
            let (f, m) = self
                .eval_in_stratum(mk(1), s.proj_es, s.eff_res)
                .or_else(|| self.eval_in_stratum(mk(0), s.proj_es, s.eff_res))
                .unwrap_or((0.0, 0.0));
            (f * 1.45, m * 1.45)
        } else if s.spirit_tier == 1 {
            self.eval_in_stratum(mk(2), s.proj_es, s.eff_res)
                .map(|(f, m)| (f * 0.68, m * 0.68))
                .or_else(|| self.eval_in_stratum(mk(0), s.proj_es, s.eff_res))
                .unwrap_or((0.0, 0.0))
        } else {
            self.eval_in_stratum(mk(0), s.proj_es, s.eff_res)
                .unwrap_or((0.0, 0.0))
        };

        if is_clean_3s_base && self.clean_base_floor_div > 0.0 {
            q_fair = q_fair.max(self.clean_base_floor_div);
            q_fast = q_fast.max(self.clean_base_floor_div * 0.85);
        }

        (round_surface_div(q_fast), round_surface_div(q_fair))
    }

    fn eval_amulet_state(&self, s: ExtractedStateStats) -> (f64, f64) {
        let mk = |m: u8, sp: u8, me: u8, pr: u8| StratumKey {
            minion_skills: m,
            spell_skills: sp,
            melee_skills: me,
            proj_skills: pr,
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
                (s.minion_skills > 0, mk(3, 0, 0, 0)),
                (s.spell_skills > 0, mk(0, 3, 0, 0)),
                (s.melee_skills > 0, mk(0, 0, 3, 0)),
                (s.proj_skills > 0, mk(0, 0, 0, 3)),
            ];
            for (active, k3) in candidates {
                if active && let Some(v) = self.eval_in_stratum(k3, s.proj_es, s.eff_res) {
                    best = Some(match best {
                        Some((bf, bm)) if bm >= v.1 => (bf, bm),
                        _ => v,
                    });
                }
            }
            best
        };

        let (mut q_fast, mut q_fair) = if self.strata.get(&direct).is_some_and(|v| v.len() >= 3) {
            self.eval_in_stratum(direct, s.proj_es, s.eff_res)
                .unwrap_or((0.0, 0.0))
        } else if max_skill >= 3 {
            self.eval_in_stratum(direct, s.proj_es, s.eff_res)
                .or_else(eval_matching_plus3)
                .or_else(|| {
                    self.eval_in_stratum(mk(0, 0, 0, 0), s.proj_es, s.eff_res)
                        .map(|(f, m)| (f * 2.50, m * 2.50))
                })
                .unwrap_or((0.0, 0.0))
        } else if max_skill == 2 {
            let p3 = eval_matching_plus3();
            let p0 = self.eval_in_stratum(mk(0, 0, 0, 0), s.proj_es, s.eff_res);
            match (p3, p0) {
                (Some((f3, m3)), Some((f0, m0))) => (
                    (f3 * 0.35).max(f0 * 1.15).min(f3 * 0.65),
                    (m3 * 0.35).max(m0 * 1.15).min(m3 * 0.65),
                ),
                (Some((f3, m3)), None) => (f3 * 0.35, m3 * 0.35),
                (None, Some((f0, m0))) => (f0 * 1.35, m0 * 1.35),
                (None, None) => (0.0, 0.0),
            }
        } else if max_skill == 1 {
            let p3 = eval_matching_plus3();
            let p0 = self.eval_in_stratum(mk(0, 0, 0, 0), s.proj_es, s.eff_res);
            match (p3, p0) {
                (Some((f3, m3)), Some((f0, m0))) => (
                    (f3 * 0.15).max(f0 * 1.05).min(f3 * 0.35),
                    (m3 * 0.15).max(m0 * 1.05).min(m3 * 0.35),
                ),
                (Some((f3, m3)), None) => (f3 * 0.15, m3 * 0.15),
                (None, Some((f0, m0))) => (f0 * 1.08, m0 * 1.08),
                (None, None) => (0.0, 0.0),
            }
        } else if let Some(v0) = self.eval_in_stratum(mk(0, 0, 0, 0), s.proj_es, s.eff_res) {
            v0
        } else {
            let fallback = [mk(0, 3, 0, 0), mk(0, 0, 3, 0), mk(3, 0, 0, 0), mk(0, 0, 0, 3)]
                .into_iter()
                .filter_map(|k| self.eval_in_stratum(k, s.proj_es, s.eff_res))
                .min_by(|a, b| a.1.total_cmp(&b.1));
            match fallback {
                Some((f, m)) => {
                    let sp_frac = (s.proj_es / 50.0).clamp(0.05, 1.0);
                    (f * 0.25 * sp_frac, m * 0.25 * sp_frac)
                }
                None => (0.0, 0.0),
            }
        };

        // Monotonicity floor: +Skill + Spirit never drops below 0-skill Spirit-only floor
        if max_skill >= 1
            && let Some((f0, m0)) = self.eval_in_stratum(mk(0, 0, 0, 0), s.proj_es, s.eff_res)
        {
            let floor_mult = match max_skill {
                3 => 1.20,
                2 => 1.08,
                _ => 1.02,
            };
            if q_fair < m0 * floor_mult {
                q_fair = m0 * floor_mult;
                q_fast = q_fast.max(f0 * floor_mult);
            }
        }

        // Cap +2 strictly below matching +3 even when sparse +2 listings exist
        if max_skill == 2
            && let Some((f3, m3)) = eval_matching_plus3()
            && q_fair > m3 * 0.65
        {
            let scale = (m3 * 0.65) / q_fair.max(1e-6);
            q_fair = m3 * 0.65;
            q_fast = (q_fast * scale).min(f3 * 0.65);
        }

        (round_surface_div(q_fast), round_surface_div(q_fair))
    }

    fn eval_two_hand_sword_state(&self, s: ExtractedStateStats, meta: &ItemMeta) -> (f64, f64) {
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
            if sb >= 4 {
                self.eval_in_stratum(direct, s.proj_es, s.eff_res)
                    .or_else(|| {
                        self.eval_in_stratum(mk(sk, 3), s.proj_es, s.eff_res)
                            .map(|(f, m)| (f * 1.20, m * 1.20))
                    })
                    .or_else(|| {
                        self.eval_in_stratum(mk(sk, 0), s.proj_es, s.eff_res)
                            .map(|(f, m)| (f * 1.65, m * 1.65))
                    })
            } else if sb == 3 {
                self.eval_in_stratum(direct, s.proj_es, s.eff_res)
                    .or_else(|| {
                        self.eval_in_stratum(mk(sk, 4), s.proj_es, s.eff_res)
                            .map(|(f, m)| (f * 0.85, m * 0.85))
                    })
                    .or_else(|| {
                        self.eval_in_stratum(mk(sk, 0), s.proj_es, s.eff_res)
                            .map(|(f, m)| (f * 1.40, m * 1.40))
                    })
            } else {
                self.eval_in_stratum(direct, s.proj_es, s.eff_res)
                    .or_else(|| {
                        self.eval_in_stratum(mk(sk, 3), s.proj_es, s.eff_res)
                            .map(|(f, m)| (f * 0.65, m * 0.65))
                    })
                    .or_else(|| {
                        self.eval_in_stratum(mk(sk, 4), s.proj_es, s.eff_res)
                            .map(|(f, m)| (f * 0.55, m * 0.55))
                    })
            }
        };

        let (mut q_fast, mut q_fair) = if socks >= 3 {
            eval_at_sock(3, skill_b)
                .or_else(|| eval_at_sock(2, skill_b).map(|(f, m)| (f * 1.35, m * 1.35)))
                .unwrap_or((0.0, 0.0))
        } else if socks == 2 {
            eval_at_sock(2, skill_b)
                .or_else(|| eval_at_sock(3, skill_b).map(|(f, m)| (f * 0.72, m * 0.72)))
                .unwrap_or((0.0, 0.0))
        } else {
            eval_at_sock(2, skill_b)
                .map(|(f, m)| (f * 0.50, m * 0.50))
                .unwrap_or((0.0, 0.0))
        };

        // Monotonicity floor: +3 Attack / +4-5 Melee never drops below 0-skill at same pDPS & sockets
        if skill_b >= 3
            && let Some((f0, m0)) = self.eval_in_stratum(mk(sock_key, 0), s.proj_es, s.eff_res)
        {
            let floor_mult = if skill_b >= 4 { 1.15 } else { 1.05 };
            if q_fair < m0 * floor_mult {
                q_fair = m0 * floor_mult;
                q_fast = q_fast.max(f0 * floor_mult);
            }
        }

        // Clean unfractured, uncrafted 2S+ i82+ high-pDPS base floor
        if !s.fractured
            && !s.crafted
            && meta.ilvl >= 82
            && socks >= 2
            && s.proj_es >= 680.0
            && self.clean_base_floor_div > 0.0
        {
            q_fair = q_fair.max(self.clean_base_floor_div);
            q_fast = q_fast.max(self.clean_base_floor_div * 0.85);
        }

        (round_surface_div(q_fast), round_surface_div(q_fair))
    }

    fn eval_crossbow_state(&self, s: ExtractedStateStats, meta: &ItemMeta) -> (f64, f64) {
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
                self.eval_in_stratum(direct, s.proj_es, s.eff_res).or_else(|| {
                    self.eval_in_stratum(mk(sk, pb, false), s.proj_es, s.eff_res)
                        .map(|(f, m)| {
                            let mult = if pb >= 5 && s.proj_es >= 550.0 { 1.35 } else { 1.15 };
                            (f * mult, m * mult)
                        })
                })
            } else {
                self.eval_in_stratum(direct, s.proj_es, s.eff_res).or_else(|| {
                    self.eval_in_stratum(mk(sk, pb, true), s.proj_es, s.eff_res)
                        .map(|(f, m)| (f * 0.72, m * 0.72))
                })
            }
        };

        let eval_at_sock = |sk: u8| -> Option<(f64, f64)> {
            if proj_b >= 5 {
                eval_proj(sk, 5, s.has_grenade).or_else(|| {
                    eval_proj(sk, 0, s.has_grenade).map(|(f, m)| (f * 1.85, m * 1.85))
                })
            } else if proj_b >= 3 {
                match (eval_proj(sk, 0, s.has_grenade), eval_proj(sk, 5, s.has_grenade)) {
                    (Some((f0, m0)), Some((f5, m5))) => Some((
                        (0.60 * f0 + 0.40 * f5).min(f5 * 0.70),
                        (0.60 * m0 + 0.40 * m5).min(m5 * 0.70),
                    )),
                    (Some((f0, m0)), None) => Some((f0 * 1.25, m0 * 1.25)),
                    (None, Some((f5, m5))) => Some((f5 * 0.45, m5 * 0.45)),
                    (None, None) => None,
                }
            } else {
                eval_proj(sk, 0, s.has_grenade).or_else(|| {
                    eval_proj(sk, 5, false).map(|(f, m)| (f * 0.45, m * 0.45))
                })
            }
        };

        let (mut q_fast, mut q_fair) = if socks >= 2 {
            eval_at_sock(2).or_else(|| eval_at_sock(1)).unwrap_or((0.0, 0.0))
        } else {
            eval_at_sock(1)
                .or_else(|| eval_at_sock(2).map(|(f, m)| (f * 0.45, m * 0.45)))
                .unwrap_or((0.0, 0.0))
        };

        // Monotonicity floor: +5 Proj never drops below 0-Proj at same DPS & sockets
        if proj_b >= 5
            && let Some((f0, m0)) = eval_proj(socks.max(2), 0, false)
            && q_fair < m0 * 1.15
        {
            q_fair = m0 * 1.15;
            q_fast = q_fast.max(f0 * 1.15);
        }

        // Monotonicity floor: Grenade-modded +5 Proj Crossbow never drops below non-Grenade +5 Proj
        if s.has_grenade
            && let Some((fn_g, mn_g)) = self.eval_in_stratum(mk(socks.max(2), proj_b, false), s.proj_es, s.eff_res)
            && q_fair < mn_g * 1.05
        {
            q_fair = mn_g * 1.05;
            q_fast = q_fast.max(fn_g * 1.05);
        }

        (round_surface_div(q_fast), round_surface_div(q_fair))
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
                if self.strata.get(&direct).is_some_and(|v| v.len() >= 2) {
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
                } else if s.minion_skills >= 1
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
                let direct = StratumKey {
                    spirit_tier: s.spirit_tier,
                    ..Default::default()
                };
                if self.strata.get(&direct).is_some_and(|v| !v.is_empty()) {
                    direct
                } else {
                    StratumKey::default()
                }
            }
            SLOT_AMULET => {
                let mk = |m: u8, sp: u8, me: u8, pr: u8| StratumKey {
                    minion_skills: m,
                    spell_skills: sp,
                    melee_skills: me,
                    proj_skills: pr,
                    ..Default::default()
                };
                let direct = mk(s.minion_skills, s.spell_skills, s.melee_skills, s.proj_skills);
                if self.strata.get(&direct).is_some_and(|v| !v.is_empty()) {
                    direct
                } else if s.minion_skills > 0
                    && self.strata.get(&mk(3, 0, 0, 0)).is_some_and(|v| !v.is_empty())
                {
                    mk(3, 0, 0, 0)
                } else if s.spell_skills > 0
                    && self.strata.get(&mk(0, 3, 0, 0)).is_some_and(|v| !v.is_empty())
                {
                    mk(0, 3, 0, 0)
                } else if s.melee_skills > 0
                    && self.strata.get(&mk(0, 0, 3, 0)).is_some_and(|v| !v.is_empty())
                {
                    mk(0, 0, 3, 0)
                } else if s.proj_skills > 0
                    && self.strata.get(&mk(0, 0, 0, 3)).is_some_and(|v| !v.is_empty())
                {
                    mk(0, 0, 0, 3)
                } else {
                    mk(0, 0, 0, 0)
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
            _ => return Vec::new(),
        };

        let Some(pts) = self.strata.get(&key) else {
            return Vec::new();
        };

        let (es_bw, res_bw, res_w) = match self.slot_id {
            SLOT_FOCUS => (26.0, 24.0, 0.90),
            SLOT_HELMET => (28.0, 30.0, 0.65),
            SLOT_AMULET => (10.0, 34.0, 0.60),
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
    fn eval_state(&self, st: &CraftState, meta: &ItemMeta) -> (f64, f64) {
        if st.is_chaos_cont() || meta.slot_id != self.slot_id {
            return (0.0, 0.0);
        }
        let s = Self::extract_state_stats(st, meta);
        match self.slot_id {
            SLOT_BOOTS => self.eval_boots_state(s, st, meta),
            SLOT_GLOVES => self.eval_gloves_state(s, meta),
            SLOT_HELMET => self.eval_helmet_state(s, meta),
            SLOT_FOCUS => self.eval_focus_state(s),
            SLOT_BODY => self.eval_body_state(s, meta),
            SLOT_AMULET => self.eval_amulet_state(s),
            SLOT_TWO_HAND_SWORD => self.eval_two_hand_sword_state(s, meta),
            SLOT_CROSSBOW => self.eval_crossbow_state(s, meta),
            _ => (0.0, 0.0),
        }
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

        // 1. Verify query specs: 8 Amulet queries, accessory.amulet, securable, price asc, <= 4 stat filters
        let specs = amulet_query_specs();
        assert_eq!(specs.len(), 8);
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
        let (_, v_sp2_0) = val.eval_state(&st_spell2_sp0, &meta_amu);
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
            v_sp2_0 > v_junk && v_sp2_0 < v_sp3_0 * 0.66,
            "sparse +2 Spell ({v_sp2_0:.2}d) must fall cleanly below +3 Spell ({v_sp3_0:.2}d) and above junk ({v_junk:.2}d)"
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
        assert_eq!(SUPPORTED_SURFACE_SLOTS.len(), 8);

        // 1. Verify Trade2 query construction: weapon.twosword, securable, price asc, <= 4 verified stat filters
        let specs = two_hand_sword_query_specs();
        assert_eq!(specs.len(), 6);
        let tags: Vec<&str> = specs.iter().map(|s| s.tag).collect();
        assert_eq!(
            tags,
            vec![
                "tws_2s_pdps550_skill",
                "tws_2s_pdps700_skill",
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
            assert!(
                spec.body["query"]["filters"]["equipment_filters"]["filters"]["dps"]["min"]
                    .as_u64()
                    .is_some_and(|v| v >= 450)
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
        assert_eq!(parsed.proj_es, 672.0);
        assert_eq!(parsed.proj_skills, 5);
        assert!(parsed.has_grenade_mod());
        assert!(parsed.eff_res_score >= 60.0);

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
}
