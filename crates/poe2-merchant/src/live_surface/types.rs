//! Core data types, constants, timestamps, age-decay weighting, and currency formatting
//! for Live Trade2 Slot Surfaces (`live_surface_<slot>.json`).

#![forbid(unsafe_code)]

use crate::live_surface::queries::active_spec_tags;
use chrono::DateTime;
use poe2_craft_solver::state::{SLOT_GLOVES, SLOT_SWORD};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::time::{SystemTime, UNIX_EPOCH};

/// Current schema version for `live_surface_<slot>.json`.
pub const LIVE_SURFACE_SCHEMA_VERSION: u32 = 1;

/// Default disk-cache TTL in seconds (4 hours) to avoid unnecessary GGG API churn.
pub const LIVE_SURFACE_TTL_SECS: u64 = 14_400;

/// Explicit staleness warning & resumable-tag freshness window in seconds (6 hours).
pub const LIVE_SURFACE_STALE_WARN_SECS: u64 = 21_600;

pub(crate) const SURFACE_USER_AGENT: &str = "poe2-crafting-bench/2.0 (live-surface)";

/// Canonical slot ID alias for `Two-Hand Sword` Live Trade2 Surfaces (`SLOT_SWORD`).
pub const SLOT_TWO_HAND_SWORD: u8 = SLOT_SWORD;

/// Backwards-compatible alias for [`SurfaceListing`].
pub type SurfaceEntry = SurfaceListing;

#[inline]
pub(crate) fn is_str_gloves_slot(slot_id: u8, slot_key: &str) -> bool {
    slot_id == SLOT_GLOVES
        && (slot_key.eq_ignore_ascii_case("Gloves (STR)")
            || slot_key.eq_ignore_ascii_case("Gloves (STR/DEX)"))
}

#[inline]
pub(crate) fn is_hybrid_gloves_slot(slot_id: u8, slot_key: &str) -> bool {
    slot_id == SLOT_GLOVES
        && (slot_key.eq_ignore_ascii_case("Gloves (STR/INT)")
            || slot_key.eq_ignore_ascii_case("Gloves (DEX/INT)"))
}

/// One parsed Trade2 listing normalized onto the `Q20 + sockets × Greater Iron` scale.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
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
    /// Parsed RFC3339 / ISO-8601 UTC epoch seconds of `listing.indexed` for age-decay weighting.
    #[serde(default)]
    pub indexed_utc_secs: Option<i64>,
    pub key_stats: String,
    #[serde(default)]
    pub source_query: String,
    /// True when the item carries `+20% to Maximum Quality` (`Essence of the Breach`) or `Maximum Quality is 40%`.
    #[serde(default)]
    pub has_max_quality_20: bool,
    /// True when the item's quality header is `Quality (Minion Modifiers)`.
    #[serde(default)]
    pub quality_is_minion: bool,
    /// `(5-10)% increased Reservation Efficiency of Skills` (`Bloodvial of Rithva` on Rings/Amulets).
    #[serde(default)]
    pub rithva_reseff: f64,
    /// Unscaled Minion modifier score (Minion Crit Chance/Dmg, Minion Damage, Minion Res/Life/AoE, Splash).
    #[serde(default)]
    pub minion_score: f64,
    /// Parsed `Minions have X% increased Critical Hit Chance` (Ring/Belt/Amulet Minion differentiation).
    #[serde(default)]
    pub minion_crit_chance: f64,
    /// Parsed `Minions have X% increased Critical Damage Bonus` (Ring/Belt/Amulet Minion differentiation).
    #[serde(default)]
    pub minion_crit_damage: f64,
    /// Parsed `Minions deal X% increased Damage` / `X% increased Minion Damage`.
    #[serde(default)]
    pub minion_dmg: f64,
    /// Parsed `Minions have X% increased Attack and Cast Speed` (Ring/Amulet/Jewel Minion differentiation).
    #[serde(default)]
    pub minion_speed: f64,
    /// Parsed `Minions have X% increased maximum Life` (Ring/Belt/Amulet Minion differentiation).
    #[serde(default)]
    pub minion_life: f64,
    /// Parsed flat Maximum Life (explicit + implicit) for Rings, Belts, and STR Gloves.
    #[serde(default)]
    pub max_life: f64,
    /// Parsed flat Maximum Energy Shield (explicit + implicit) for Rings/Belts/Armour.
    #[serde(default)]
    pub flat_es: f64,
    /// Parsed Charm Slots (explicit + implicit) for Belts.
    #[serde(default)]
    pub charm_slots: u8,
    /// True when a Belt carries a Sevira Bloodmark (`RingBonuses` / `Mage's Legacy` / `Purity of ...`).
    #[serde(default)]
    pub has_sevira: bool,
    /// Parsed listed Armour (`extended.ar`) for `Gloves (STR)` / hybrid armour pieces.
    #[serde(default)]
    pub listed_ar: f64,
    /// True when Gloves carry `Critical Strikes have Culling Strike` (`Bloodvial of Eldra`).
    #[serde(default)]
    pub has_eldra_cull: bool,
    /// True when a Focus carries a PoE2 1.0.1 `Bloodvial of Eldra` fractured suffix
    /// (`20–30% CDR`, `75–100% reduced Critical Damage Bonus`, or `+1 Summoned Totems`).
    #[serde(default)]
    pub has_eldra_focus: bool,
    /// Parsed Spell Critical Hit Chance (distinct from Spell Critical Damage Bonus on Focus).
    #[serde(default)]
    pub spell_crit_chance: f64,
    /// Parsed Critical Spell Damage Bonus (distinct from Spell Critical Hit Chance on Focus).
    #[serde(default)]
    pub spell_crit_damage: f64,
    /// Parsed `#% increased Projectile Speed` (Quivers).
    #[serde(default)]
    pub proj_speed: f64,
    /// Parsed `#% increased Damage with Bow Skills` / `Damage with Bows` (Quivers).
    #[serde(default)]
    pub bow_dmg: f64,
    /// Parsed `#% increased Critical Damage Bonus` for Attacks (Quivers).
    #[serde(default)]
    pub crit_multi: f64,
    /// True when a Quiver carries Ulaman's Desecrated Prefix
    /// (`Increases and Reductions to Projectile Speed also apply to Damage with Bows`).
    #[serde(default)]
    pub has_ulaman_proj_to_bow: bool,
    /// Total explicit + crafted + desecrated + fractured affix count when known (`0` = unknown).
    #[serde(default)]
    pub affix_count: u8,
    /// Parsed listed Evasion Rating (`extended.ev`) for hybrid/EV armour pieces.
    #[serde(default)]
    pub listed_ev: f64,
    /// Parsed listed total weapon DPS (`extended.dps`).
    #[serde(default)]
    pub listed_dps: f64,
    /// Parsed listed physical weapon DPS (`extended.pdps`).
    #[serde(default)]
    pub listed_pdps: f64,
    /// Parsed listed elemental weapon DPS (`extended.edps` or `(dps - pdps).max(0.0)`).
    #[serde(default)]
    pub listed_edps: f64,
    /// Parsed `#% increased maximum Energy Shield` (Amulet / Jewel / etc.).
    #[serde(default)]
    pub pct_max_es: f64,
    /// Parsed `#% increased Global Armour, Evasion and Energy Shield` / `Global Defences` (Amulet).
    #[serde(default)]
    pub global_def: f64,
    /// Parsed flat/weighted Maximum Mana (Ring / Amulet / Belt / etc.).
    #[serde(default)]
    pub max_mana: f64,
    /// Parsed Strength attribute (explicit + implicit; All Attributes adds 1x).
    #[serde(default)]
    pub str_attr: f64,
    /// Parsed Dexterity attribute (explicit + implicit; All Attributes adds 1x).
    #[serde(default)]
    pub dex_attr: f64,
    /// Exact `f64` local weapon `+#% to Critical Hit Chance` (never truncated to `u16`).
    #[serde(default)]
    pub base_crit_chance: f64,
    /// Parsed `#% increased Spell Damage` (Wand / Amulet / Focus / Jewel, incl. 1.0.1 Amulet tiers).
    #[serde(default)]
    pub spell_dmg_inc: f64,
    /// Parsed `#% increased Fire/Cold/Lightning/Chaos Damage` (Ring / Wand / etc., incl. 1.0.1 Ring tiers).
    #[serde(default)]
    pub ele_dmg_inc: f64,
    /// Parsed `Gain #% of Damage as Extra Fire/Cold/Lightning/Chaos Damage`.
    #[serde(default)]
    pub extra_ele_dmg: f64,
    /// Parsed `Surpassing Chance to fire an Additional Projectile` / additional projectile chance (Bow / Quiver).
    #[serde(default)]
    pub add_proj_chance: f64,
    /// Parsed `#% increased Cooldown Recovery Rate` (Focus Eldra / Boots / Belt).
    #[serde(default)]
    pub cooldown_recovery: f64,
    /// Parsed `+# to Level of all Skills` (Amulet chase mod).
    #[serde(default)]
    pub all_skills: u8,
    /// True when Body Armour carries `Gain #% of maximum Life as Extra maximum Energy Shield` (Eldra).
    #[serde(default)]
    pub has_life_as_es: bool,
    /// True when Belt carries `Minions' Strikes have Melee Splash`.
    #[serde(default)]
    pub has_melee_splash: bool,
    /// True when Focus carries Eldra `+# to maximum number of Summoned Totems` (excluding `which cast` / `which use`).
    #[serde(default)]
    pub has_eldra_totem: bool,
    /// Parsed `Allies in your Presence deal #% increased Damage` (Sceptre).
    #[serde(default)]
    pub ally_dmg: f64,
    /// Parsed `Allies in your Presence have #% increased Attack/Cast Speed` (Sceptre).
    #[serde(default)]
    pub ally_speed: f64,
    /// Parsed `Allies in your Presence have #% increased Critical Hit Chance / Critical Damage Bonus` (Sceptre).
    #[serde(default)]
    pub ally_crit: f64,
    /// Parsed `#% additional Physical Damage Reduction` (Tower Shield / Chest).
    #[serde(default)]
    pub shield_pdr: f64,
    /// Parsed `#% increased Block chance` (plus Desecrated `+#% to maximum Block chance * 10`) on Shields.
    #[serde(default)]
    pub shield_block: f64,
    /// Parsed `+#% of Armour also applies to Elemental/Chaos Damage` on Shields.
    #[serde(default)]
    pub armour_to_ele: f64,
    /// True when a Shield carries a PoE2 1.0.1 `Bloodvial of Eldra` fractured suffix
    /// (`+1 Summoned Totems`, `20–30% CDR`, `+2–4% Max Block`, or `75–100% Reduced Crit Bonus`).
    #[serde(default)]
    pub has_eldra_shield: bool,
}

impl SurfaceListing {
    /// Effective UTC timestamp in seconds, falling back to parsing `indexed_utc` on legacy JSON.
    #[inline]
    pub fn effective_indexed_utc_secs(&self) -> Option<i64> {
        self.indexed_utc_secs
            .or_else(|| parse_iso8601_utc_secs(&self.indexed_utc))
    }

    /// Effective Minion score (harmonizing new `minion_score` and legacy `more_spell_dmg` cache fields).
    #[inline]
    pub fn effective_minion_score(&self) -> f64 {
        self.minion_score.max(self.more_spell_dmg)
    }

    /// Effective `Minions have X% increased Critical Hit Chance`, falling back to `key_stats` on legacy caches.
    #[inline]
    pub fn effective_minion_crit_chance(&self) -> f64 {
        if self.minion_crit_chance > 0.0 {
            return self.minion_crit_chance;
        }
        extract_key_stats_minion_num(&self.key_stats, "minions have ", "critical hit")
            .or_else(|| {
                extract_key_stats_minion_num(&self.key_stats, "minions have ", "critical strike")
            })
            .unwrap_or(0.0)
    }

    /// Effective `Minions have X% increased Critical Damage Bonus`, falling back to `key_stats` on legacy caches.
    #[inline]
    pub fn effective_minion_crit_damage(&self) -> f64 {
        if self.minion_crit_damage > 0.0 {
            return self.minion_crit_damage;
        }
        extract_key_stats_minion_num(&self.key_stats, "minions have ", "critical damage")
            .unwrap_or(0.0)
    }

    /// Effective `Minions deal X% increased Damage`, falling back to `key_stats` on legacy caches.
    #[inline]
    pub fn effective_minion_dmg(&self) -> f64 {
        if self.minion_dmg > 0.0 {
            return self.minion_dmg;
        }
        let low = self.key_stats.to_ascii_lowercase();
        if low.contains("if you") || low.contains("recently") {
            return 0.0;
        }
        extract_key_stats_minion_num(&self.key_stats, "minions deal ", "increased damage")
            .unwrap_or(0.0)
    }

    /// Effective `Minions have X% increased Attack and Cast Speed`, falling back to `key_stats` on legacy caches.
    #[inline]
    pub fn effective_minion_speed(&self) -> f64 {
        if self.minion_speed > 0.0 {
            return self.minion_speed;
        }
        extract_key_stats_minion_num(&self.key_stats, "minions have ", "attack and cast speed")
            .unwrap_or(0.0)
    }

    /// Effective `Minions have X% increased maximum Life`, falling back to `key_stats` on legacy caches.
    #[inline]
    pub fn effective_minion_life(&self) -> f64 {
        if self.minion_life > 0.0 {
            return self.minion_life;
        }
        extract_key_stats_minion_num(&self.key_stats, "minions have ", "maximum life")
            .unwrap_or(0.0)
    }

    /// Count of distinct Minion modifier lines on this Ring/Belt/Amulet listing (`0..=6`).
    #[inline]
    pub fn minion_mod_count(&self) -> u8 {
        let mut cnt = 0u8;
        if self.effective_minion_dmg() > 0.0 {
            cnt += 1;
        }
        if self.effective_minion_speed() > 0.0 {
            cnt += 1;
        }
        if self.effective_minion_crit_chance() > 0.0 {
            cnt += 1;
        }
        if self.effective_minion_crit_damage() > 0.0 {
            cnt += 1;
        }
        if self.effective_minion_life() > 0.0 {
            cnt += 1;
        }
        let low = self.key_stats.to_ascii_lowercase();
        if low.contains("minions have +") && low.contains("all elemental res") {
            cnt += 1;
        }
        cnt
    }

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
            || self.minion_score >= 25.0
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
            || self.minion_score >= 25.0
            || self.more_spell_dmg >= 30.0
            || self.minion_speed > 0.0
            || self.minion_life > 0.0
            || self.minion_dmg > 0.0
            || self.minion_crit_chance > 0.0
            || self.minion_crit_damage > 0.0
            || self.quality_is_minion
            || self.source_query.starts_with("rg_minion_")
            || low.contains("minion")
    }

    /// True if this Ring listing carries `Bloodvial of Rithva` (`Reservation Efficiency of Skills`).
    #[inline]
    pub fn has_rithva_mod(&self) -> bool {
        self.rithva_reseff > 0.0
            || self.source_query == "rg_rithva_reseff"
            || self
                .key_stats
                .to_ascii_lowercase()
                .contains("reservation efficiency of skills")
    }

    /// True if this Belt listing carries a Sevira Bloodmark (`RingBonuses` / `Mage's Legacy` / `Purity`).
    #[inline]
    pub fn has_sevira_belt_mod(&self) -> bool {
        if self.has_sevira || self.source_query == "bl_sevira_ring" {
            return true;
        }
        let low = self.key_stats.to_ascii_lowercase();
        low.contains("bonuses gained from left equipped ring")
            || low.contains("bonuses gained from right equipped ring")
            || low.contains("mage's legacy")
            || low.contains("purity of ")
    }

    /// True if this Quiver listing carries Ulaman's Desecrated Prefix
    /// (`Increases and Reductions to Projectile Speed also apply to Damage with Bows`).
    #[inline]
    pub fn has_ulaman_quiver_mod(&self) -> bool {
        self.has_ulaman_proj_to_bow
            || self.source_query == "qv_ulaman_bow"
            || self
                .key_stats
                .to_ascii_lowercase()
                .contains("projectile speed also apply to damage with bows")
    }
}

/// Summary metadata for one Trade2 query executed while warming a slot surface.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct SurfaceQueryMeta {
    pub tag: String,
    pub total_matches: u64,
    pub fetched_count: usize,
    #[serde(default)]
    pub search_id: String,
    /// Per-query fetch timestamp (epoch seconds) enabling per-tag resumable warming.
    #[serde(default)]
    pub fetched_at_epoch_s: u64,
}

/// On-disk `live_surface_<slot>.json` payload (4-hour TTL, atomic write).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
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
    /// True when every active query spec for `slot_key` succeeded with `fetched_count > 0`.
    #[serde(default)]
    pub complete: bool,
    /// Number of active query specs for `slot_key` still missing or `0`-fetched.
    #[serde(default)]
    pub missing_tags_count: usize,
}

impl LiveSlotSurface {
    /// Return every active spec tag for this slot that is missing or `0`-fetched in `self.queries`.
    pub fn missing_spec_tags(&self) -> Vec<&'static str> {
        let Some(active) = active_spec_tags(&self.slot_key) else {
            return Vec::new();
        };
        active
            .into_iter()
            .filter(|tag| {
                !self
                    .queries
                    .iter()
                    .any(|q| q.tag == *tag && q.fetched_count > 0)
            })
            .collect()
    }

    /// Recompute `(complete, missing_tags_count)` directly against `active_spec_tags(&self.slot_key)`.
    pub fn compute_completeness(&self) -> (bool, usize) {
        let missing = self.missing_spec_tags().len();
        (missing == 0, missing)
    }

    /// True if all active query specs for `self.slot_key` have `fetched_count > 0`.
    ///
    /// A partially failed warm (e.g. `2/7` tags due to a 429) returns `false` so
    /// [`crate::live_surface::load_fresh_live_surface`] NEVER mistakes a partial file for a fresh,
    /// complete surface!
    pub fn is_complete(&self) -> bool {
        self.compute_completeness().0
    }

    /// Refresh the persisted `complete` and `missing_tags_count` metadata fields in-place.
    pub fn refresh_completeness(&mut self) {
        let (complete, missing) = self.compute_completeness();
        self.complete = complete;
        self.missing_tags_count = missing;
    }
}

/// Valuation estimate returned by a live surface query (`fast` sell vs `fair` list in Divines).
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct SurfaceEstimate {
    pub fast_div: f64,
    pub fair_div: f64,
}

/// Summary report for a resumable `warm_slot_surface` run.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct WarmReport {
    pub slot_key: String,
    pub total_specs: usize,
    pub skipped_tags: usize,
    pub fetched_tags: usize,
    pub missing_tags: usize,
    pub complete: bool,
    pub total_listings: usize,
}

/// One matching live Trade2 comp returned by [`crate::live_surface::LiveSurfaceValuator::matching_comps`].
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

/// Summary stats for one `(sockets, ms_tier, has_horror, ...)` stratum in a warmed surface.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct StratumSummary {
    pub label: String,
    pub count: usize,
    pub min_es: i32,
    pub max_es: i32,
    pub q25_div: f64,
    pub median_div: f64,
}

pub(crate) fn default_schema_version() -> u32 {
    LIVE_SURFACE_SCHEMA_VERSION
}

pub(crate) fn now_epoch_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

pub(crate) fn now_epoch_millis() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// Parse a Trade2 `listing.indexed` ISO-8601 / RFC3339 UTC timestamp string into Unix epoch seconds.
pub fn parse_iso8601_utc_secs(s: &str) -> Option<i64> {
    let trimmed = s.trim();
    if trimmed.is_empty() {
        return None;
    }
    DateTime::parse_from_rfc3339(trimmed)
        .ok()
        .map(|dt| dt.timestamp())
}

/// Listing age-decay weight reducing survivorship bias from stale overpriced listings:
/// - `<= 24h` -> `1.0`
/// - `24–72h` -> `0.75`
/// - `> 72h`  -> `0.50`
/// - Missing timestamp -> `0.85`
#[inline]
pub fn listing_age_weight(indexed_utc_secs: Option<i64>, ref_epoch_s: i64) -> f64 {
    let Some(ts) = indexed_utc_secs else {
        return 0.85;
    };
    if ref_epoch_s <= 0 {
        return 0.85;
    }
    let age_s = ref_epoch_s.saturating_sub(ts).max(0);
    if age_s <= 86_400 {
        1.0
    } else if age_s <= 259_200 {
        0.75
    } else {
        0.50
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

pub(crate) fn convert_price_to_div(amount: f64, currency: &str, cpd: f64, epd: f64) -> f64 {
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

/// Extract the leading number inside a `key_stats` segment matching both `prefix` and `suffix`
/// (case-insensitive ASCII scan, zero regex overhead) for legacy cached surfaces that predate
/// explicit `minion_crit_chance` / `minion_crit_damage` / `minion_dmg` JSON fields.
pub(crate) fn extract_key_stats_minion_num(
    key_stats: &str,
    prefix: &str,
    suffix: &str,
) -> Option<f64> {
    if key_stats.is_empty() {
        return None;
    }
    let low = key_stats.to_ascii_lowercase();
    for seg in low.split('·') {
        let s = seg.trim();
        if let Some(pos) = s.find(prefix) {
            let after = &s[pos + prefix.len()..];
            if after.contains(suffix) {
                let bytes = after.as_bytes();
                let mut i = 0usize;
                while i < bytes.len() && !bytes[i].is_ascii_digit() {
                    i += 1;
                }
                let start = i;
                while i < bytes.len() && (bytes[i].is_ascii_digit() || bytes[i] == b'.') {
                    i += 1;
                }
                if i > start
                    && let Ok(v) = after[start..i].parse::<f64>()
                {
                    return Some(v);
                }
            }
        }
    }
    None
}
