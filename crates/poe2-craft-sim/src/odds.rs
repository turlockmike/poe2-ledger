//! Exact single-step PoE2 1.0 crafting probability, confidence-interval tries,
//! mod-blocking impact, and currency cost analyzer.
//!
//! Shares [`poe2_craft_solver::Poe2Db`] and [`poe2_craft_solver::SolverPrices`]
//! so PoE2 1.0 crafting rules (including Minimum Modifier Level family retention,
//! Omen of Greater Exaltation 2-draw without replacement, Well-of-Souls 3-choice
//! Desecration + Abyssal Echoes, Forgemark, Bloodvial, and Essences — and NO
//! Recombinator) stay unified in one Rust codebase.

use std::collections::{BTreeMap, HashMap, HashSet};

use poe2_craft_solver::poe2db::{Poe2Db, PooledTier};
use poe2_craft_solver::solver::SolverPrices;
use poe2_craft_solver::state::{
    CAT_ARMOUR, CAT_JEWEL, CAT_JEWELLERY, SLOT_BELT, SLOT_FOCUS, SLOT_JEWEL, SLOT_SHIELD,
    slot_category, slot_key_to_id, slot_max_ps,
};
use serde::{Deserialize, Serialize};

/// Affix side selector for exact odds evaluation.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AffixSide {
    Prefix,
    Suffix,
    #[default]
    Both,
}

impl AffixSide {
    /// Canonical lowercase label matching `poe2db` conventions.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Prefix => "prefix",
            Self::Suffix => "suffix",
            Self::Both => "both",
        }
    }
}

/// Maximum item level for PoE2 1.0 Base Forgemarks (`Scarlet Hide` / `Vermilion Gold` / `Crimson Iron`).
pub const FORGEMARK_BASE_MAX_ILVL: u8 = 64;

/// Maximum item level for PoE2 1.0 Upgrading Forgemarks (`Sanguar Thread` / `Sanguar Oil` / `Sanguar Resin`).
pub const FORGEMARK_UPGRADE_MAX_ILVL: u8 = 35;

/// PoE2 1.0 Minimum Modifier Level currency grade.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CurrencyGrade {
    /// Standard currency (`min_ilvl = 0`).
    #[default]
    Normal,
    /// Greater Exalt / Chaos / Regal / i35 Forgemark (`min_ilvl = 35`).
    Greater,
    /// Perfect Exalt / Chaos / Regal / i50 Forgemark (`min_ilvl = 50`).
    Perfect,
    /// Ancient Abyssal Bone (`min_ilvl = 40`).
    AncientBone,
    /// Base Forgemark (`Scarlet Hide` / `Vermilion Gold` / `Crimson Iron`, `min_ilvl = 1`, `ilvl <= 64`).
    ForgemarkBase,
    /// Upgrading Forgemark (`Sanguar Thread` / `Sanguar Oil` / `Sanguar Resin`, `ilvl <= 35`).
    ForgemarkUpgrade,
    /// Explicit custom minimum modifier level floor.
    Custom(u8),
}

impl CurrencyGrade {
    /// PoE2 1.0 Minimum Modifier Level floor for this currency grade.
    pub const fn min_ilvl(self) -> u8 {
        match self {
            Self::Normal => 0,
            Self::ForgemarkBase | Self::ForgemarkUpgrade => 1,
            Self::Greater => 35,
            Self::AncientBone => 40,
            Self::Perfect => 50,
            Self::Custom(lvl) => lvl,
        }
    }

    /// Maximum item level cap when used with [`CraftMechanic::Forgemark`]:
    /// - Base Forgemarks (`Scarlet Hide` / `Vermilion Gold` / `Crimson Iron`): `Some(64)`
    /// - Upgrading Forgemarks (`Sanguar Thread` / `Sanguar Oil` / `Sanguar Resin`): `Some(35)`
    /// - Greater (`i35+`) / Perfect (`i50+`) Forgemarks: `None` (no upper `ilvl` cap)
    pub const fn forgemark_max_ilvl(self) -> Option<u8> {
        match self {
            Self::ForgemarkUpgrade => Some(FORGEMARK_UPGRADE_MAX_ILVL),
            Self::ForgemarkBase | Self::Normal => Some(FORGEMARK_BASE_MAX_ILVL),
            Self::Custom(lvl) if lvl < 35 => Some(FORGEMARK_BASE_MAX_ILVL),
            Self::Greater | Self::AncientBone | Self::Perfect | Self::Custom(_) => None,
        }
    }
}

/// PoE2 1.0 crafting mechanic evaluated for single-step odds (no Recombinator).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum CraftMechanic {
    /// Exalted Orb (Normal / Greater / Perfect), optionally paired with `Omen of Greater Exaltation`
    /// for exact 2-draw without-family-replacement odds.
    Exalt {
        #[serde(default)]
        grade: CurrencyGrade,
        #[serde(default)]
        greater_exalt_omen: bool,
    },
    /// Abyssal Bone + Well-of-Souls multi-choice Desecration (default 3 distinct families without
    /// replacement) plus optional `Omen of Abyssal Echoes` rerolls.
    Desecrate {
        #[serde(default)]
        ancient_bone: bool,
        #[serde(default)]
        echoes: u8,
        #[serde(default = "default_desecrate_choices")]
        choices: u8,
    },
    /// PoE2 1.0 Forgemark (`Scarlet/Incurable/Undying Hide`, `Vermilion/Auric/Eternal Gold`,
    /// `Crimson/Sanguine/Sovereign Iron`): removes a non-fractured mod (unblocking its family) and
    /// reveals a fractured mod on that side with `grade.min_ilvl()`.
    Forgemark {
        #[serde(default = "default_forgemark_grade")]
        grade: CurrencyGrade,
    },
    /// PoE2 1.0 deterministic Essence / Alloy craft guaranteeing `guaranteed_family`.
    Essence { guaranteed_family: String },
    /// PoE2 1.0 Bloodvial (`Eldra` / `Rithva` / `Sevira` / `Komaki`): equal-weight Fractured
    /// Bloodmark suffix pool gated by item level (`ilvl >= 65` across all Bloodvials, including Sevira).
    Bloodvial {
        total_candidates: usize,
        matching_candidates: usize,
        #[serde(default = "default_bloodvial_min_ilvl")]
        min_item_ilvl: u8,
        #[serde(default)]
        sevira: bool,
    },
}

fn default_desecrate_choices() -> u8 {
    3
}

fn default_forgemark_grade() -> CurrencyGrade {
    CurrencyGrade::Greater
}

fn default_bloodvial_min_ilvl() -> u8 {
    65
}

impl Default for CraftMechanic {
    fn default() -> Self {
        Self::Exalt {
            grade: CurrencyGrade::Normal,
            greater_exalt_omen: false,
        }
    }
}

/// Closed-form geometric confidence-interval attempt counts.
#[derive(Copy, Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ConfidenceTries {
    pub expected_attempts: Option<f64>,
    pub ci_63: Option<u64>,
    pub ci_80: Option<u64>,
    pub ci_90: Option<u64>,
}

/// Request parameters for exact single-step crafting odds calculation.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct OddsRequest {
    /// Canonical `poe2db_1_0.json` slot key (e.g. `"Boots (INT)"`, `"Ring"`, `"Helmet (INT)"`).
    pub slot_key: String,
    /// Item level of the crafting base.
    pub ilvl: u8,
    /// Affix side to evaluate (`Prefix`, `Suffix`, or `Both`).
    #[serde(default)]
    pub side: AffixSide,
    /// Target mod family / group names (case-insensitive exact match against `PooledTier.family`).
    #[serde(default)]
    pub target_families: Vec<String>,
    /// Optional case-insensitive substring matchers against mod text or mod name.
    #[serde(default)]
    pub target_text_contains: Vec<String>,
    /// Maximum PoE2 tier rank that counts as a hit (`1` = T1 only, `2` = T1–T2, `None`/`Some(0)` = any tier).
    /// Also accepts `"min_tier"` in JSON as an alias for minimum acceptable tier quality.
    #[serde(default, alias = "min_tier")]
    pub max_tier: Option<u8>,
    /// Mod family/group names blocked on the item (existing mods or explicit blocks).
    #[serde(default)]
    pub blocked_groups: Vec<String>,
    /// PoE2 1.0 crafting mechanic to evaluate.
    #[serde(default)]
    pub mechanic: CraftMechanic,
    /// Number of open prefix slots (defaults to the slot's maximum prefix cap: 3, or 2 for jewels).
    #[serde(default)]
    pub open_prefixes: Option<u8>,
    /// Number of open suffix slots (defaults to the slot's maximum suffix cap: 3, or 2 for jewels).
    #[serde(default)]
    pub open_suffixes: Option<u8>,
    /// When `true` and `side == AffixSide::Both` with both sides open, weight Prefix vs Suffix 50/50.
    #[serde(default)]
    pub side_split: bool,
    /// Optional per-attempt cost in Divine Orbs. If omitted in [`compute_odds_with_prices`],
    /// estimated automatically from [`SolverPrices`].
    #[serde(default)]
    pub attempt_cost_div: Option<f64>,
}

impl OddsRequest {
    /// Convenience constructor for a standard single-draw Exalt odds query.
    pub fn exalt(
        slot_key: impl Into<String>,
        ilvl: u8,
        side: AffixSide,
        target_families: Vec<String>,
    ) -> Self {
        Self {
            slot_key: slot_key.into(),
            ilvl,
            side,
            target_families,
            target_text_contains: Vec::new(),
            max_tier: None,
            blocked_groups: Vec::new(),
            mechanic: CraftMechanic::default(),
            open_prefixes: None,
            open_suffixes: None,
            side_split: false,
            attempt_cost_div: None,
        }
    }
}

/// One matched modifier tier contributing to `hit_prob`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct MatchedMod {
    pub side: String,
    pub family: String,
    pub tier: u8,
    pub ilvl: u8,
    pub weight: f64,
    pub prob: f64,
    pub name: String,
    pub text: String,
}

/// Exact comparison between unblocked and mod-blocked pool weights and hit probability.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct BlockImpact {
    pub blocked_groups: Vec<String>,
    pub unblocked_weight: f64,
    pub blocked_weight: f64,
    pub weight_removed: f64,
    pub unblocked_prob: f64,
    pub blocked_prob: f64,
    pub gain_pct: f64,
}

/// Complete exact single-step crafting odds report (JSON-serializable for CLI & GPUI).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct OddsReport {
    pub slot_key: String,
    pub ilvl: u8,
    pub side: AffixSide,
    pub mechanic: CraftMechanic,
    pub hit_prob: f64,
    pub draw1_prob: f64,
    pub draw2_conditional_prob: Option<f64>,
    pub expected_attempts: Option<f64>,
    pub ci_63: Option<u64>,
    pub ci_80: Option<u64>,
    pub ci_90: Option<u64>,
    pub attempt_cost_div: f64,
    pub expected_cost_div: Option<f64>,
    pub ci_63_cost_div: Option<f64>,
    pub ci_80_cost_div: Option<f64>,
    pub ci_90_cost_div: Option<f64>,
    pub target_weight: f64,
    pub total_weight: f64,
    pub unknown_weights: usize,
    pub matched_mods: Vec<MatchedMod>,
    pub block_impact: Option<BlockImpact>,
    /// Top closest / highest-weight modifier families on this slot+side when `target_weight == 0`.
    #[serde(default)]
    pub suggestions: Vec<String>,
    /// Required currency names whose prices were absent from `SolverPrices` during cost estimation.
    /// When non-empty, `expected_cost_div` and `ci_*_cost_div` are omitted (`None`) rather than
    /// reporting an artificially free `0.0d` attempt cost.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub missing_price_currencies: Vec<String>,
    /// Non-fatal diagnostic warnings (e.g. missing currency prices).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub warnings: Vec<String>,
}

/// Minimum attempts `n` such that `1 - (1 - prob)^n >= confidence`.
pub fn tries_for_confidence(prob: f64, confidence: f64) -> Option<u64> {
    if !prob.is_finite() || prob <= 0.0 || !confidence.is_finite() {
        return None;
    }
    if prob >= 1.0 {
        return Some(1);
    }
    if confidence <= 0.0 {
        return Some(1);
    }
    if confidence >= 1.0 {
        return None;
    }
    let log_miss = (-prob).ln_1p();
    if !log_miss.is_finite() || log_miss >= 0.0 {
        return None;
    }
    let raw = ((1.0 - confidence).ln() / log_miss - 1e-12).ceil();
    if !raw.is_finite() || raw < 1.0 {
        Some(1)
    } else if raw >= (u64::MAX as f64) {
        Some(u64::MAX)
    } else {
        Some(raw as u64)
    }
}

/// Closed-form geometric expected tries and 63% / 80% / 90% confidence attempt counts.
pub fn confidence_tries(prob: f64) -> ConfidenceTries {
    if !prob.is_finite() || prob <= 0.0 {
        return ConfidenceTries::default();
    }
    if prob >= 1.0 {
        return ConfidenceTries {
            expected_attempts: Some(1.0),
            ci_63: Some(1),
            ci_80: Some(1),
            ci_90: Some(1),
        };
    }
    ConfidenceTries {
        expected_attempts: Some(1.0 / prob),
        ci_63: tries_for_confidence(prob, 0.63),
        ci_80: tries_for_confidence(prob, 0.80),
        ci_90: tries_for_confidence(prob, 0.90),
    }
}

/// Exact 2-draw hit probability identity `1 - (1 - p1) * (1 - p2)` for sequential draws.
///
/// For `Omen of Greater Exaltation`, `p1` is the draw-1 hit probability and `p2` is the
/// conditional draw-2 hit probability given draw 1 missed (accounting for family exclusion
/// and prefix/suffix slot saturation).
#[inline]
pub fn two_draw_hit_prob(p1: f64, p2: f64) -> f64 {
    let a = if p1.is_finite() {
        p1.clamp(0.0, 1.0)
    } else {
        0.0
    };
    let b = if p2.is_finite() {
        p2.clamp(0.0, 1.0)
    } else {
        0.0
    };
    (1.0 - (1.0 - a) * (1.0 - b)).clamp(0.0, 1.0)
}

/// Resolve the canonical PoE2 1.0 Essence/Alloy currency name dynamically from
/// `db.slot_db(slot_key).{perfect_essence, essence}` for a target `guaranteed_family` or name.
pub fn resolve_essence_currency_name(
    db: &Poe2Db,
    slot_key: &str,
    guaranteed_family: &str,
) -> Option<String> {
    let slot_db = db.slot_db(slot_key)?;
    let q = guaranteed_family.trim();
    if q.is_empty() {
        return None;
    }
    let q_low = q.to_ascii_lowercase();
    let alias_fams = resolve_target_alias_families(q);
    for e in slot_db.perfect_essence.iter().chain(slot_db.essence.iter()) {
        if (e.name.eq_ignore_ascii_case(q) || e.family.eq_ignore_ascii_case(q))
            && !e.name.is_empty()
        {
            return Some(e.name.clone());
        }
    }
    for e in slot_db.perfect_essence.iter().chain(slot_db.essence.iter()) {
        if !e.name.is_empty()
            && (alias_fams.iter().any(|af| e.family.eq_ignore_ascii_case(af))
                || e.name.to_ascii_lowercase().contains(&q_low)
                || e.family.to_ascii_lowercase().contains(&q_low))
        {
            return Some(e.name.clone());
        }
    }
    None
}

/// Estimate per-attempt cost in Divine Orbs from canonical [`SolverPrices`].
/// Returns `None` if any required currency price is missing from `prices` (never silent `0.0`).
pub fn estimate_attempt_cost_div(
    mechanic: &CraftMechanic,
    slot_key: &str,
    side: AffixSide,
    prices: &SolverPrices,
) -> Option<f64> {
    estimate_attempt_cost_div_with_db(None, mechanic, slot_key, side, prices)
}

/// Estimate per-attempt cost in Divine Orbs using `db` (`poe2db_1_0.json`) for dynamic
/// Essence/Alloy currency resolution and strict `SolverPrices` lookups.
/// Returns `None` if any required currency price is missing (never silent `0.0`).
pub fn estimate_attempt_cost_div_with_db(
    db: Option<&Poe2Db>,
    mechanic: &CraftMechanic,
    slot_key: &str,
    side: AffixSide,
    prices: &SolverPrices,
) -> Option<f64> {
    try_estimate_attempt_cost_div_with_db(db, mechanic, slot_key, side, prices).ok()
}

/// Strict per-attempt cost estimator returning `Ok(cost_div)` when every required currency is
/// priced in `prices`, or `Err(missing_currencies)` listing every unpriced currency name instead
/// of silently falling back to `0.0`.
pub fn try_estimate_attempt_cost_div_with_db(
    db: Option<&Poe2Db>,
    mechanic: &CraftMechanic,
    slot_key: &str,
    side: AffixSide,
    prices: &SolverPrices,
) -> Result<f64, Vec<String>> {
    let cpd = prices.effective_cpd();
    let ex_chaos = cpd / prices.effective_epd();
    let slot_id = slot_key_to_id(slot_key);
    let cat = slot_category(slot_id);
    let mut missing: Vec<String> = Vec::new();

    fn require_price(prices: &SolverPrices, missing: &mut Vec<String>, name: &str) -> f64 {
        match prices.price_chaos(name) {
            Some(c) if c.is_finite() && c > 0.0 => c,
            _ => {
                if !missing.iter().any(|m| m == name) {
                    missing.push(name.to_string());
                }
                0.0
            }
        }
    }
    fn require_any_price(prices: &SolverPrices, missing: &mut Vec<String>, names: &[&str]) -> f64 {
        match prices.price_chaos_any(names) {
            Some(c) if c.is_finite() && c > 0.0 => c,
            _ => {
                let label = names.join(" / ");
                if !missing.iter().any(|m| m == &label) {
                    missing.push(label);
                }
                0.0
            }
        }
    }

    let chaos_cost = match mechanic {
        CraftMechanic::Exalt {
            grade,
            greater_exalt_omen,
        } => {
            let orb = match grade {
                CurrencyGrade::Normal
                | CurrencyGrade::ForgemarkBase
                | CurrencyGrade::ForgemarkUpgrade => ex_chaos,
                CurrencyGrade::Greater | CurrencyGrade::AncientBone => {
                    require_price(prices, &mut missing, "Greater Exalted Orb")
                }
                CurrencyGrade::Perfect => {
                    require_price(prices, &mut missing, "Perfect Exalted Orb")
                }
                CurrencyGrade::Custom(lvl) if *lvl >= 50 => {
                    require_price(prices, &mut missing, "Perfect Exalted Orb")
                }
                CurrencyGrade::Custom(lvl) if *lvl >= 35 => {
                    require_price(prices, &mut missing, "Greater Exalted Orb")
                }
                CurrencyGrade::Custom(_) => ex_chaos,
            };
            let side_omen = match side {
                AffixSide::Prefix => {
                    require_price(prices, &mut missing, "Omen of Sinistral Exaltation")
                }
                AffixSide::Suffix => {
                    require_price(prices, &mut missing, "Omen of Dextral Exaltation")
                }
                AffixSide::Both => 0.0,
            };
            let greater_omen = if *greater_exalt_omen {
                require_price(prices, &mut missing, "Omen of Greater Exaltation")
            } else {
                0.0
            };
            orb + side_omen + greater_omen
        }
        CraftMechanic::Desecrate {
            ancient_bone,
            echoes,
            ..
        } => {
            let bone = if cat == CAT_JEWEL {
                require_price(prices, &mut missing, "Preserved Cranium")
            } else {
                let (pres_nm, anc_nm) = match cat {
                    CAT_ARMOUR => ("Preserved Rib", "Ancient Rib"),
                    CAT_JEWELLERY => ("Preserved Collarbone", "Ancient Collarbone"),
                    _ => ("Preserved Jawbone", "Ancient Jawbone"),
                };
                if *ancient_bone {
                    require_price(prices, &mut missing, anc_nm)
                } else {
                    require_price(prices, &mut missing, pres_nm)
                }
            };
            let side_omen = match side {
                AffixSide::Prefix => {
                    require_price(prices, &mut missing, "Omen of Sinistral Necromancy")
                }
                AffixSide::Suffix => {
                    require_price(prices, &mut missing, "Omen of Dextral Necromancy")
                }
                AffixSide::Both => 0.0,
            };
            let echoes_cost = if *echoes > 0 {
                (*echoes as f64) * require_price(prices, &mut missing, "Omen of Abyssal Echoes")
            } else {
                0.0
            };
            bone + side_omen + echoes_cost
        }
        CraftMechanic::Forgemark { grade } => {
            if cat == CAT_JEWEL {
                require_price(prices, &mut missing, "Raw Bloodstone")
            } else if *grade == CurrencyGrade::ForgemarkUpgrade {
                if slot_id == SLOT_BELT || cat == CAT_ARMOUR {
                    require_any_price(prices, &mut missing, &["Sanguar Thread", "Crimson Leather"])
                } else if cat == CAT_JEWELLERY {
                    require_any_price(prices, &mut missing, &["Sanguar Oil", "Crimson Silver"])
                } else {
                    require_any_price(prices, &mut missing, &["Sanguar Resin", "Crimson Copper"])
                }
            } else {
                let min_lvl = grade.min_ilvl();
                if slot_id == SLOT_BELT || cat == CAT_ARMOUR {
                    if min_lvl >= 50 {
                        require_price(prices, &mut missing, "Undying Hide")
                    } else if min_lvl >= 35 {
                        require_price(prices, &mut missing, "Incurable Hide")
                    } else {
                        require_price(prices, &mut missing, "Scarlet Hide")
                    }
                } else if cat == CAT_JEWELLERY {
                    if min_lvl >= 50 {
                        require_price(prices, &mut missing, "Eternal Gold")
                    } else if min_lvl >= 35 {
                        require_price(prices, &mut missing, "Auric Gold")
                    } else {
                        require_price(prices, &mut missing, "Vermilion Gold")
                    }
                } else if min_lvl >= 50 {
                    require_price(prices, &mut missing, "Sovereign Iron")
                } else if min_lvl >= 35 {
                    require_price(prices, &mut missing, "Sanguine Iron")
                } else {
                    require_price(prices, &mut missing, "Crimson Iron")
                }
            }
        }
        CraftMechanic::Essence { guaranteed_family } => {
            if let Some(direct) = prices.price_chaos(guaranteed_family) {
                direct
            } else if let Some(db) = db
                && let Some(slot_db) = db.slot_db(slot_key)
            {
                let q = guaranteed_family.trim();
                let alias_fams = resolve_target_alias_families(q);
                let mut priced_exact: Option<f64> = None;
                for e in slot_db.perfect_essence.iter().chain(slot_db.essence.iter()) {
                    if (e.name.eq_ignore_ascii_case(q) || e.family.eq_ignore_ascii_case(q))
                        && let Some(p) = prices.price_chaos(&e.name)
                    {
                        priced_exact = Some(priced_exact.map_or(p, |cur| cur.min(p)));
                    }
                }
                if let Some(p) = priced_exact {
                    p
                } else if let Some(resolved_nm) = resolve_essence_currency_name(db, slot_key, q) {
                    if let Some(p) = prices.price_chaos(&resolved_nm) {
                        p
                    } else {
                        missing.push(resolved_nm);
                        0.0
                    }
                } else {
                    let mut best_alias: Option<f64> = None;
                    for e in slot_db.perfect_essence.iter().chain(slot_db.essence.iter()) {
                        if alias_fams.iter().any(|af| e.family.eq_ignore_ascii_case(af))
                            && let Some(p) = prices.price_chaos(&e.name)
                        {
                            best_alias = Some(best_alias.map_or(p, |cur| cur.min(p)));
                        }
                    }
                    if let Some(p) = best_alias {
                        p
                    } else {
                        let label = if q.is_empty() {
                            "Essence".to_string()
                        } else {
                            q.to_string()
                        };
                        missing.push(label);
                        0.0
                    }
                }
            } else {
                let q = guaranteed_family.trim();
                let label = if q.is_empty() {
                    "Essence".to_string()
                } else {
                    q.to_string()
                };
                missing.push(label);
                0.0
            }
        }
        CraftMechanic::Bloodvial { sevira, .. } => {
            if *sevira || slot_id == SLOT_BELT {
                require_price(prices, &mut missing, "Bloodvial of Sevira")
            } else {
                match cat {
                    CAT_ARMOUR => require_price(prices, &mut missing, "Bloodvial of Eldra"),
                    CAT_JEWELLERY => require_price(prices, &mut missing, "Bloodvial of Rithva"),
                    _ => require_price(prices, &mut missing, "Bloodvial of Komaki"),
                }
            }
        }
    };

    if !missing.is_empty() {
        return Err(missing);
    }

    Ok((chaos_cost / cpd).max(0.0))
}

/// Canonical `poe2db_1_0.json` slot keys across all 55 equipable PoE2 1.0.1 item slots.
pub const KNOWN_POE2DB_SLOTS: &[&str] = &[
    "Amulet",
    "Belt",
    "Body Armour (DEX)",
    "Body Armour (DEX/INT)",
    "Body Armour (INT)",
    "Body Armour (STR)",
    "Body Armour (STR/DEX)",
    "Body Armour (STR/DEX/INT)",
    "Body Armour (STR/INT)",
    "Boots (DEX)",
    "Boots (DEX/INT)",
    "Boots (INT)",
    "Boots (STR)",
    "Boots (STR/DEX)",
    "Boots (STR/INT)",
    "Bow",
    "Buckler",
    "Claw",
    "Crest Shield",
    "Crossbow",
    "Dagger",
    "Emerald Jewel",
    "Flail",
    "Focus",
    "Gloves (DEX)",
    "Gloves (DEX/INT)",
    "Gloves (INT)",
    "Gloves (STR)",
    "Gloves (STR/DEX)",
    "Gloves (STR/INT)",
    "Helmet (DEX)",
    "Helmet (DEX/INT)",
    "Helmet (INT)",
    "Helmet (STR)",
    "Helmet (STR/DEX)",
    "Helmet (STR/INT)",
    "One-Hand Axe",
    "One-Hand Mace",
    "One-Hand Sword",
    "Quarterstaff",
    "Quiver",
    "Ring",
    "Ruby Jewel",
    "Sapphire Jewel",
    "Sceptre",
    "Spear",
    "Staff",
    "Talisman",
    "Targe",
    "Tower Shield",
    "Trap",
    "Two-Hand Axe",
    "Two-Hand Mace",
    "Two-Hand Sword",
    "Wand",
];

/// Return sorted canonical slot keys known to be loaded in `db`.
pub fn loaded_slot_keys(db: &Poe2Db) -> Vec<String> {
    KNOWN_POE2DB_SLOTS
        .iter()
        .filter(|&&slot| db.slot_db(slot).is_some())
        .map(|&slot| slot.to_string())
        .collect()
}

fn normalize_slot_words(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut prev_space = true;
    for ch in s.chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
            prev_space = false;
        } else if !prev_space {
            out.push(' ');
            prev_space = true;
        }
    }
    if out.ends_with(' ') {
        out.pop();
    }
    out
}

fn compact_slot_alnum(s: &str) -> String {
    s.chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .map(|c| c.to_ascii_lowercase())
        .collect()
}

fn score_slot_similarity(candidate: &str, query: &str) -> (u32, usize) {
    let cand_norm = normalize_slot_words(candidate);
    let q_norm = normalize_slot_words(query);
    let dist = levenshtein_distance(&cand_norm, &q_norm);
    if q_norm.is_empty() {
        return (0, dist);
    }

    let mut score = 0u32;
    let cand_compact = compact_slot_alnum(candidate);
    let q_compact = compact_slot_alnum(query);
    if !q_compact.is_empty() && cand_compact == q_compact {
        score += 1000;
    }
    if cand_norm.contains(&q_norm) || q_norm.contains(&cand_norm) {
        score += 300;
    }

    let cand_tokens: Vec<&str> = cand_norm.split_whitespace().collect();
    for qt in q_norm.split_whitespace() {
        if qt.len() < 2 {
            continue;
        }
        let mut best_tok = 0u32;
        for &ct in &cand_tokens {
            if ct == qt {
                best_tok = best_tok.max(120);
            } else if ct.contains(qt) || qt.contains(ct) {
                best_tok = best_tok.max(60);
            } else if qt.len() >= 3 && ct.len() >= 3 {
                let td = levenshtein_distance(ct, qt);
                if td <= 2 {
                    best_tok = best_tok.max(((3 - td) as u32) * 35);
                }
            }
        }
        score += best_tok;
    }

    score += 200u32.saturating_sub((dist as u32).saturating_mul(15));

    let prefix_len = cand_norm
        .bytes()
        .zip(q_norm.bytes())
        .take_while(|(a, b)| a == b)
        .count();
    score += (prefix_len.min(12) as u32) * 5;

    (score, dist)
}

/// Rank up to `limit` closest valid slot keys for an unknown `--slot` input.
pub fn suggest_slot_keys(valid_slots: &[String], query: &str, limit: usize) -> Vec<String> {
    if limit == 0 || valid_slots.is_empty() {
        return Vec::new();
    }
    let mut scored: Vec<(u32, usize, &str)> = valid_slots
        .iter()
        .map(|slot| {
            let (sim, dist) = score_slot_similarity(slot, query);
            (sim, dist, slot.as_str())
        })
        .collect();
    scored.sort_by(|a, b| {
        b.0.cmp(&a.0)
            .then_with(|| a.1.cmp(&b.1))
            .then_with(|| a.2.cmp(b.2))
    });
    scored
        .into_iter()
        .take(limit)
        .map(|(_, _, slot)| slot.to_string())
        .collect()
}

/// Resolve `raw_slot` case-insensitively against slots loaded in `db` (plus optional extra keys
/// discovered from a custom `poe2db_1_0.json`). Returns the canonical slot key or a descriptive
/// error listing the closest valid slot keys.
pub fn resolve_slot_key_with_candidates(
    db: &Poe2Db,
    raw_slot: &str,
    extra_slot_keys: &[String],
) -> Result<String, String> {
    let trimmed = raw_slot.trim();
    if !trimmed.is_empty() && db.slot_db(trimmed).is_some() {
        return Ok(trimmed.to_string());
    }

    let mut valid_slots = loaded_slot_keys(db);
    for extra in extra_slot_keys {
        if db.slot_db(extra).is_some() && !valid_slots.iter().any(|s| s == extra) {
            valid_slots.push(extra.clone());
        }
    }
    valid_slots.sort();

    if !trimmed.is_empty()
        && let Some(canonical) = valid_slots.iter().find(|s| s.eq_ignore_ascii_case(trimmed))
    {
        return Ok(canonical.clone());
    }

    let suggestions = suggest_slot_keys(&valid_slots, trimmed, 5);
    if suggestions.is_empty() {
        Err(format!(
            "Unknown slot '{trimmed}'. Loaded Poe2Db contains no slots."
        ))
    } else {
        Err(format!(
            "Unknown slot '{trimmed}'. Closest valid slots: {}",
            suggestions.join(", ")
        ))
    }
}

/// Resolve `raw_slot` case-insensitively against slots loaded in `db`.
pub fn resolve_slot_key(db: &Poe2Db, raw_slot: &str) -> Result<String, String> {
    resolve_slot_key_with_candidates(db, raw_slot, &[])
}

/// Validate an optional per-attempt cost in Divine Orbs (`>= 0.0` and finite).
pub fn validate_cost_div(cost_div: Option<f64>) -> Result<(), String> {
    if let Some(cost) = cost_div
        && (!cost.is_finite() || cost < 0.0)
    {
        return Err(format!(
            "Invalid --cost-div value ({cost}): must be a finite, non-negative number (>= 0.0)."
        ));
    }
    Ok(())
}

/// Validate an optional maximum tier rank (`>= 1` when specified).
pub fn validate_max_tier(max_tier: Option<u8>) -> Result<(), String> {
    if max_tier == Some(0) {
        return Err(
            "Invalid --max-tier value (0): must be >= 1 (e.g. 1 for T1 only, 2 for T1-T2)."
                .to_string(),
        );
    }
    Ok(())
}

/// True iff a PoE2 1.0.1 Bloodvial is legal on `slot_key`, derived from
/// `db.slot_db(slot_key).bloodmark` (and `conquerors_vampire_mod` tag when `sevira == true`),
/// plus PoE2 1.0.1's `Bloodvial of Eldra` unlock on `Focus`, `Shield` (`Tower Shield` /
/// `Crest Shield` / `Targe`), and `Buckler` even before `poe2db_1_0.json` is re-synced.
pub fn bloodvial_slot_legal(db: &Poe2Db, slot_key: &str, sevira: bool) -> bool {
    let Some(slot_db) = db.slot_db(slot_key) else {
        return true;
    };
    if sevira {
        return slot_db.bloodmark.iter().any(|bm| {
            bm.tags
                .iter()
                .any(|t| t.eq_ignore_ascii_case("conquerors_vampire_mod"))
        });
    }
    if !slot_db.bloodmark.is_empty() {
        return true;
    }
    matches!(slot_key_to_id(slot_key), SLOT_FOCUS | SLOT_SHIELD)
}

/// Validate an [`OddsRequest`] against `db` (plus optional extra loaded slot keys),
/// returning the canonical slot key on success or a descriptive validation error.
pub fn validate_odds_request_with_slots(
    db: &Poe2Db,
    req: &OddsRequest,
    extra_slot_keys: &[String],
) -> Result<String, String> {
    validate_cost_div(req.attempt_cost_div)?;
    validate_max_tier(req.max_tier)?;

    let canonical_slot = resolve_slot_key_with_candidates(db, &req.slot_key, extra_slot_keys)?;
    let slot_id = slot_key_to_id(&canonical_slot);

    match &req.mechanic {
        CraftMechanic::Desecrate { choices: 0, .. } => {
            return Err("Invalid --choices value (0): must be >= 1 for Desecrate.".to_string());
        }
        CraftMechanic::Desecrate { ancient_bone: true, .. }
            if req.ilvl < CurrencyGrade::AncientBone.min_ilvl() =>
        {
            return Err(format!(
                "Invalid ilvl ({}): Ancient bones need ilvl >= {}.",
                req.ilvl,
                CurrencyGrade::AncientBone.min_ilvl()
            ));
        }
        CraftMechanic::Forgemark { grade } => {
            if slot_id == SLOT_JEWEL && *grade == CurrencyGrade::ForgemarkUpgrade {
                return Err(
                    "Upgrading Forgemarks (Sanguar Thread / Oil / Resin) are illegal on Jewels."
                        .to_string(),
                );
            }
            if slot_id != SLOT_JEWEL
                && let Some(max_ilvl) = grade.forgemark_max_ilvl()
                && req.ilvl > max_ilvl
            {
                let label = if *grade == CurrencyGrade::ForgemarkUpgrade {
                    "Upgrading Forgemarks (Sanguar Thread / Oil / Resin)"
                } else {
                    "Base Forgemarks (Scarlet Hide / Vermilion Gold / Crimson Iron)"
                };
                return Err(format!(
                    "Invalid ilvl ({}): {label} are capped at ilvl <= {max_ilvl}.",
                    req.ilvl
                ));
            }
        }
        CraftMechanic::Bloodvial {
            total_candidates: 0,
            ..
        } => {
            return Err("Invalid --bloodvial-total value (0): must be >= 1.".to_string());
        }
        CraftMechanic::Bloodvial {
            total_candidates,
            matching_candidates,
            ..
        } if matching_candidates > total_candidates => {
            return Err(format!(
                "Invalid Bloodvial counts: --bloodvial-hits ({matching_candidates}) cannot exceed --bloodvial-total ({total_candidates})."
            ));
        }
        CraftMechanic::Bloodvial { sevira, .. }
            if !bloodvial_slot_legal(db, &canonical_slot, *sevira) =>
        {
            if *sevira {
                return Err(format!(
                    "Bloodvial of Sevira is only legal on Belts and Amulets (not '{canonical_slot}')."
                ));
            }
            return Err(format!(
                "Bloodvials are not legal on '{canonical_slot}' in PoE2 1.0."
            ));
        }
        _ => {}
    }

    Ok(canonical_slot)
}

/// Validate an [`OddsRequest`] against `db`, returning the canonical slot key on success.
pub fn validate_odds_request(db: &Poe2Db, req: &OddsRequest) -> Result<String, String> {
    validate_odds_request_with_slots(db, req, &[])
}

/// Map common human-friendly shorthand aliases (case-insensitive, spaces/hyphens normalized
/// to underscores) onto canonical `poe2db_1_0.json` modifier family names.
pub fn resolve_target_alias(raw: &str) -> Option<&'static str> {
    let norm = raw.trim().to_ascii_lowercase().replace([' ', '-'], "_");
    match norm.as_str() {
        "es%" | "%es" | "increased_es" => Some("LocalIncreasedEnergyShieldPercent"),
        "flat_es" => Some("LocalEnergyShield"),
        "ms" | "movespeed" | "movement_speed" => Some("MovementVelocity"),
        "life" | "max_life" => Some("IncreasedLife"),
        "mana" | "max_mana" => Some("IncreasedMana"),
        "spirit" => Some("BaseSpirit"),
        "rarity" => Some("ItemFoundRarity"),
        "cast_speed" | "cs" => Some("CastSpeed"),
        "attack_speed" | "as" => Some("AttackSpeed"),
        "crit" => Some("CriticalStrikeChance"),
        "phys%" | "%phys" => Some("LocalPhysicalDamagePercent"),
        "flat_phys" => Some("LocalAddedPhysicalDamage"),
        "chaos_res" => Some("ChaosResistance"),
        _ => None,
    }
}

/// Expand a shorthand alias (or legacy canonical name) into ALL equivalent `poe2db_1_0.json`
/// modifier family names (including real 1.0 names like `DefencesPercent`, `BaseLocalDefences`,
/// `ItemFoundRarityIncrease`, `ItemFoundRarityIncreasePrefix`, `PhysicalDamage`,
/// `IncreasedCastSpeed`, `IncreasedAttackSpeed`, `CriticalStrikeChanceIncrease`,
/// `SpellCriticalStrikeChanceIncrease`).
pub fn resolve_target_alias_families(raw: &str) -> &'static [&'static str] {
    let norm = raw.trim().to_ascii_lowercase().replace([' ', '-'], "_");
    match norm.as_str() {
        "es%" | "%es" | "pct_es" | "pctes" | "increased_es" | "localincreasedenergyshieldpercent" | "defencespercent" => {
            &["LocalIncreasedEnergyShieldPercent", "DefencesPercent"]
        }
        "flat_es" | "flates" | "localenergyshield" | "baselocaldefences" => {
            &["LocalEnergyShield", "BaseLocalDefences"]
        }
        "ms" | "movespeed" | "movement_speed" => &["MovementVelocity"],
        "life" | "max_life" => &["IncreasedLife"],
        "mana" | "max_mana" => &["IncreasedMana"],
        "spirit" => &["BaseSpirit"],
        "rarity" | "itemfoundrarity" => &[
            "ItemFoundRarity",
            "ItemFoundRarityIncrease",
            "ItemFoundRarityIncreasePrefix",
        ],
        "cast_speed" | "cs" | "castspeed" => &["CastSpeed", "IncreasedCastSpeed"],
        "attack_speed" | "as" | "attackspeed" => &["AttackSpeed", "IncreasedAttackSpeed"],
        "crit" | "spell_crit" | "spellcrit" | "criticalstrikechance" => &[
            "CriticalStrikeChance",
            "CriticalStrikeChanceIncrease",
            "SpellCriticalStrikeChanceIncrease",
        ],
        "phys%" | "%phys" => &["LocalPhysicalDamagePercent"],
        "flat_phys" | "localaddedphysicaldamage" => {
            &["LocalAddedPhysicalDamage", "PhysicalDamage"]
        }
        "chaos_res" => &["ChaosResistance"],
        _ => &[],
    }
}

fn known_slot_families_lower(db: &Poe2Db, slot_key: &str) -> HashSet<String> {
    let empty = HashSet::new();
    let mut known = HashSet::new();
    for side in ["prefix", "suffix"] {
        let (tiers, _) = db.build_mod_pool(slot_key, side, 0, 100, &empty);
        for t in tiers {
            known.insert(t.family.to_ascii_lowercase());
        }
    }
    if let Some(slot_db) = db.slot_db(slot_key) {
        for d in slot_db
            .desecrated_prefix
            .iter()
            .chain(slot_db.desecrated_suffix.iter())
        {
            if !d.family.is_empty() {
                known.insert(d.family.to_ascii_lowercase());
            }
        }
    }
    known
}

#[derive(Clone, Debug)]
pub(crate) struct TargetMatcher {
    exact_families_lower: HashSet<String>,
    substrings_lower: Vec<String>,
    max_tier: Option<u8>,
}

impl TargetMatcher {
    pub(crate) fn for_slot(
        db: &Poe2Db,
        slot_key: &str,
        target_families: &[String],
        target_text_contains: &[String],
        max_tier: Option<u8>,
    ) -> Self {
        let known = known_slot_families_lower(db, slot_key);
        let mut exact_families_lower = HashSet::new();
        let mut substrings_lower = Vec::new();

        for raw in target_families {
            let trimmed = raw.trim();
            if trimmed.is_empty() {
                continue;
            }
            let expanded = resolve_target_alias_families(trimmed);
            if !expanded.is_empty() {
                for &fam in expanded {
                    exact_families_lower.insert(fam.to_ascii_lowercase());
                }
                continue;
            }
            let low = trimmed.to_ascii_lowercase();
            if known.is_empty() || known.contains(&low) {
                exact_families_lower.insert(low);
            } else {
                substrings_lower.push(low);
            }
        }

        for raw in target_text_contains {
            let trimmed = raw.trim();
            if trimmed.is_empty() {
                continue;
            }
            let expanded = resolve_target_alias_families(trimmed);
            if !expanded.is_empty() {
                for &fam in expanded {
                    exact_families_lower.insert(fam.to_ascii_lowercase());
                }
                continue;
            }
            let low = trimmed.to_ascii_lowercase();
            if known.contains(&low) {
                exact_families_lower.insert(low);
            } else {
                substrings_lower.push(low);
            }
        }

        let norm_max_tier = max_tier.filter(|&t| t > 0);
        Self {
            exact_families_lower,
            substrings_lower,
            max_tier: norm_max_tier,
        }
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.exact_families_lower.is_empty() && self.substrings_lower.is_empty()
    }

    pub(crate) fn matches_tier(&self, tier: &PooledTier) -> bool {
        if self.is_empty() {
            return false;
        }
        if let Some(limit) = self.max_tier
            && tier.tier > 0
            && tier.tier > limit
        {
            return false;
        }
        let fam_low = tier.family.to_ascii_lowercase();
        if self.exact_families_lower.contains(&fam_low) {
            return true;
        }
        if !self.substrings_lower.is_empty() {
            let text_low = tier.text.to_ascii_lowercase();
            let name_low = tier.name.to_ascii_lowercase();
            if self.substrings_lower.iter().any(|needle| {
                fam_low.contains(needle) || text_low.contains(needle) || name_low.contains(needle)
            }) {
                return true;
            }
        }
        false
    }

    pub(crate) fn matches_family_name(&self, family: &str) -> bool {
        if self.is_empty() {
            return false;
        }
        let expanded = resolve_target_alias_families(family);
        if !expanded.is_empty() {
            for &fam in expanded {
                if self.exact_families_lower.contains(&fam.to_ascii_lowercase()) {
                    return true;
                }
            }
        }
        let canonical = resolve_target_alias(family).unwrap_or(family);
        let low = canonical.trim().to_ascii_lowercase();
        if self.exact_families_lower.contains(&low) {
            return true;
        }
        self.substrings_lower.iter().any(|needle| low.contains(needle))
    }
}

fn levenshtein_distance(a: &str, b: &str) -> usize {
    let a_bytes = a.as_bytes();
    let b_bytes = b.as_bytes();
    if a_bytes.is_empty() {
        return b_bytes.len();
    }
    if b_bytes.is_empty() {
        return a_bytes.len();
    }
    let mut prev: Vec<usize> = (0..=b_bytes.len()).collect();
    let mut curr = vec![0usize; b_bytes.len() + 1];
    for (i, &ac) in a_bytes.iter().enumerate() {
        curr[0] = i + 1;
        for (j, &bc) in b_bytes.iter().enumerate() {
            let cost = usize::from(ac != bc);
            curr[j + 1] = (prev[j + 1] + 1)
                .min(curr[j] + 1)
                .min(prev[j] + cost);
        }
        std::mem::swap(&mut prev, &mut curr);
    }
    prev[b_bytes.len()]
}

fn score_suggestion(fam_low: &str, text_low: &str, queries: &[String]) -> u32 {
    let mut best = 0u32;
    for q in queries {
        if q.is_empty() {
            continue;
        }
        let mut s = 0u32;
        if fam_low.contains(q) || q.contains(fam_low) {
            s += 100;
        }
        if q.len() >= 3 {
            let dist = levenshtein_distance(fam_low, q);
            if dist <= 3 {
                s += ((4 - dist) as u32) * 30;
            }
        }
        let prefix_len = fam_low
            .bytes()
            .zip(q.bytes())
            .take_while(|(a, b)| a == b)
            .count();
        if prefix_len >= 3 {
            s += (prefix_len.min(12) as u32) * 5;
        }
        for tok in q.split(|c: char| !c.is_ascii_alphanumeric()) {
            if tok.len() < 3 {
                continue;
            }
            if fam_low.contains(tok) {
                s += 40;
            } else if text_low.contains(tok) {
                s += 20;
            }
        }
        if s > best {
            best = s;
        }
    }
    best
}

/// Rank up to `limit` closest / highest-weight modifier families on the given slot+side pool.
pub(crate) fn suggest_target_families(
    pool: &SidePool,
    raw_queries: &[String],
    limit: usize,
) -> Vec<String> {
    if limit == 0 {
        return Vec::new();
    }
    let mut by_family: BTreeMap<String, (f64, String)> = BTreeMap::new();
    for tiers in [&pool.prefix, &pool.suffix] {
        for t in tiers {
            let w = t.weight as f64;
            if w <= 0.0 {
                continue;
            }
            let entry = by_family
                .entry(t.family.clone())
                .or_insert_with(|| (0.0, t.text.to_ascii_lowercase()));
            entry.0 += w;
        }
    }
    if by_family.is_empty() {
        return Vec::new();
    }

    let mut queries = Vec::with_capacity(raw_queries.len() * 2);
    for raw in raw_queries {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            continue;
        }
        queries.push(trimmed.to_ascii_lowercase());
        if let Some(canonical) = resolve_target_alias(trimmed) {
            queries.push(canonical.to_ascii_lowercase());
        }
    }

    let mut scored: Vec<(u32, f64, String)> = by_family
        .into_iter()
        .map(|(fam, (weight, text_low))| {
            let fam_low = fam.to_ascii_lowercase();
            let sim = score_suggestion(&fam_low, &text_low, &queries);
            (sim, weight, fam)
        })
        .collect();

    scored.sort_by(|a, b| {
        b.0.cmp(&a.0)
            .then_with(|| b.1.total_cmp(&a.1))
            .then_with(|| a.2.cmp(&b.2))
    });

    scored.into_iter().take(limit).map(|(_, _, f)| f).collect()
}

/// Resolve user-supplied `blocked_groups` case-insensitively (and via friendly aliases)
/// to canonical `Poe2Db` family keys.
pub(crate) fn resolve_blocked_set(
    db: &Poe2Db,
    slot_key: &str,
    ilvl: u8,
    blocked_groups: &[String],
) -> HashSet<String> {
    let mut exact: HashSet<String> = HashSet::new();
    let mut lower: HashSet<String> = HashSet::new();
    for g in blocked_groups {
        let trimmed = g.trim();
        if !trimmed.is_empty() {
            let expanded = resolve_target_alias_families(trimmed);
            if !expanded.is_empty() {
                for &fam in expanded {
                    exact.insert(fam.to_string());
                    lower.insert(fam.to_ascii_lowercase());
                }
            } else {
                let resolved = resolve_target_alias(trimmed).unwrap_or(trimmed);
                exact.insert(resolved.to_string());
                lower.insert(resolved.to_ascii_lowercase());
            }
        }
    }
    if lower.is_empty() {
        return exact;
    }
    let empty = HashSet::new();
    for side in ["prefix", "suffix"] {
        let (tiers, _) = db.build_mod_pool(slot_key, side, 0, ilvl, &empty);
        for t in tiers {
            if lower.contains(&t.family.to_ascii_lowercase()) {
                exact.insert(t.family);
            }
        }
    }
    if let Some(slot_db) = db.slot_db(slot_key) {
        for d in slot_db
            .desecrated_prefix
            .iter()
            .chain(slot_db.desecrated_suffix.iter())
        {
            if !d.family.is_empty() && lower.contains(&d.family.to_ascii_lowercase()) {
                exact.insert(d.family.clone());
            }
        }
    }
    exact
}

#[derive(Clone, Debug)]
pub(crate) struct SidePool {
    pub prefix: Vec<PooledTier>,
    pub suffix: Vec<PooledTier>,
    pub unknown_weights: usize,
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn fetch_side_pools(
    db: &Poe2Db,
    slot_key: &str,
    side: AffixSide,
    min_ilvl: u8,
    max_ilvl: u8,
    open_p: u8,
    open_s: u8,
    blocked: &HashSet<String>,
) -> SidePool {
    let (prefix, unk_p) = if matches!(side, AffixSide::Prefix | AffixSide::Both) && open_p > 0 {
        db.build_mod_pool(slot_key, "prefix", min_ilvl, max_ilvl, blocked)
    } else {
        (Vec::new(), 0)
    };
    let (suffix, unk_s) = if matches!(side, AffixSide::Suffix | AffixSide::Both) && open_s > 0 {
        db.build_mod_pool(slot_key, "suffix", min_ilvl, max_ilvl, blocked)
    } else {
        (Vec::new(), 0)
    };
    SidePool {
        prefix,
        suffix,
        unknown_weights: unk_p + unk_s,
    }
}

#[derive(Clone, Debug)]
pub(crate) struct EvaluatedPool {
    pub hit_prob: f64,
    pub draw1_prob: f64,
    pub draw2_conditional_prob: Option<f64>,
    pub target_weight: f64,
    pub total_weight: f64,
    pub unknown_weights: usize,
    pub matched_mods: Vec<MatchedMod>,
}

impl EvaluatedPool {
    /// The result of an action the game does not allow.
    const fn illegal() -> Self {
        Self {
            hit_prob: 0.0,
            draw1_prob: 0.0,
            draw2_conditional_prob: None,
            target_weight: 0.0,
            total_weight: 0.0,
            unknown_weights: 0,
            matched_mods: Vec::new(),
        }
    }
}

/// Evaluate exact single-draw or 2-draw (`Omen of Greater Exaltation`) Exalt odds on a [`SidePool`].
pub(crate) fn eval_exalt_pool(
    pool: &SidePool,
    matcher: &TargetMatcher,
    side: AffixSide,
    open_p: u8,
    open_s: u8,
    side_split: bool,
    greater_exalt_omen: bool,
) -> EvaluatedPool {
    let op = if matches!(side, AffixSide::Prefix | AffixSide::Both) {
        open_p
    } else {
        0
    };
    let os = if matches!(side, AffixSide::Suffix | AffixSide::Both) {
        open_s
    } else {
        0
    };

    let mut fam_tot_p: BTreeMap<String, f64> = BTreeMap::new();
    let mut fam_hit_p: HashMap<String, f64> = HashMap::new();
    let mut fam_tot_s: BTreeMap<String, f64> = BTreeMap::new();
    let mut fam_hit_s: HashMap<String, f64> = HashMap::new();

    let mut wp = 0.0_f64;
    let mut hp = 0.0_f64;
    let mut ws = 0.0_f64;
    let mut hs = 0.0_f64;

    if op > 0 {
        for t in &pool.prefix {
            let w = t.weight as f64;
            if w <= 0.0 {
                continue;
            }
            wp += w;
            *fam_tot_p.entry(t.family.clone()).or_insert(0.0) += w;
            if matcher.matches_tier(t) {
                hp += w;
                *fam_hit_p.entry(t.family.clone()).or_insert(0.0) += w;
            }
        }
    }
    if os > 0 {
        for t in &pool.suffix {
            let w = t.weight as f64;
            if w <= 0.0 {
                continue;
            }
            ws += w;
            *fam_tot_s.entry(t.family.clone()).or_insert(0.0) += w;
            if matcher.matches_tier(t) {
                hs += w;
                *fam_hit_s.entry(t.family.clone()).or_insert(0.0) += w;
            }
        }
    }

    let total_weight = wp + ws;
    let target_weight = hp + hs;
    if total_weight <= 0.0 || (op + os) == 0 {
        return EvaluatedPool {
            hit_prob: 0.0,
            draw1_prob: 0.0,
            draw2_conditional_prob: None,
            target_weight: 0.0,
            total_weight: 0.0,
            unknown_weights: pool.unknown_weights,
            matched_mods: Vec::new(),
        };
    }

    let use_split_1 = side_split
        && side == AffixSide::Both
        && op > 0
        && os > 0
        && wp > 0.0
        && ws > 0.0;

    let draw1_prob = if use_split_1 {
        0.5 * (hp / wp) + 0.5 * (hs / ws)
    } else {
        target_weight / total_weight
    }
    .clamp(0.0, 1.0);

    let mut matched_mods: Vec<MatchedMod> = Vec::new();
    if op > 0 {
        for t in &pool.prefix {
            let w = t.weight as f64;
            if w > 0.0 && matcher.matches_tier(t) {
                let prob = if use_split_1 {
                    0.5 * (w / wp)
                } else {
                    w / total_weight
                };
                matched_mods.push(MatchedMod {
                    side: "prefix".to_string(),
                    family: t.family.clone(),
                    tier: t.tier,
                    ilvl: t.ilvl,
                    weight: w,
                    prob,
                    name: t.name.clone(),
                    text: t.text.clone(),
                });
            }
        }
    }
    if os > 0 {
        for t in &pool.suffix {
            let w = t.weight as f64;
            if w > 0.0 && matcher.matches_tier(t) {
                let prob = if use_split_1 {
                    0.5 * (w / ws)
                } else {
                    w / total_weight
                };
                matched_mods.push(MatchedMod {
                    side: "suffix".to_string(),
                    family: t.family.clone(),
                    tier: t.tier,
                    ilvl: t.ilvl,
                    weight: w,
                    prob,
                    name: t.name.clone(),
                    text: t.text.clone(),
                });
            }
        }
    }
    matched_mods.sort_by(|a, b| {
        b.prob
            .total_cmp(&a.prob)
            .then_with(|| a.family.cmp(&b.family))
            .then_with(|| a.tier.cmp(&b.tier))
            .then_with(|| a.text.cmp(&b.text))
    });

    if !greater_exalt_omen || (op + os) < 2 {
        return EvaluatedPool {
            hit_prob: draw1_prob,
            draw1_prob,
            draw2_conditional_prob: None,
            target_weight,
            total_weight,
            unknown_weights: pool.unknown_weights,
            matched_mods,
        };
    }

    // Exact 2-draw without family replacement (Omen of Greater Exaltation):
    // P(hit in 2 draws) = P(hit1) + sum_{f in miss} P(miss1 = f) * P(hit2 | miss1 = f)
    // which equals 1 - (1 - p1) * (1 - p2_cond).
    let mut p_hit2_joint = 0.0_f64;

    for (is_prefix, fam_tot, fam_hit, side_w) in [
        (true, &fam_tot_p, &fam_hit_p, wp),
        (false, &fam_tot_s, &fam_hit_s, ws),
    ] {
        if side_w <= 0.0 {
            continue;
        }
        for (fam_name, &f_tot) in fam_tot {
            let f_hit = fam_hit.get(fam_name).copied().unwrap_or(0.0);
            let f_miss = f_tot - f_hit;
            if f_miss <= 0.0 {
                continue;
            }
            let p_miss1 = if use_split_1 {
                0.5 * (f_miss / side_w)
            } else {
                f_miss / total_weight
            };

            let rem_op = op.saturating_sub(u8::from(is_prefix));
            let rem_os = os.saturating_sub(u8::from(!is_prefix));

            let rem_wp = if rem_op > 0 {
                (wp - fam_tot_p.get(fam_name).copied().unwrap_or(0.0)).max(0.0)
            } else {
                0.0
            };
            let rem_ws = if rem_os > 0 {
                (ws - fam_tot_s.get(fam_name).copied().unwrap_or(0.0)).max(0.0)
            } else {
                0.0
            };
            let rem_hp = if rem_op > 0 {
                (hp - fam_hit_p.get(fam_name).copied().unwrap_or(0.0)).max(0.0)
            } else {
                0.0
            };
            let rem_hs = if rem_os > 0 {
                (hs - fam_hit_s.get(fam_name).copied().unwrap_or(0.0)).max(0.0)
            } else {
                0.0
            };

            let p_hit2 = if side_split
                && side == AffixSide::Both
                && rem_op > 0
                && rem_os > 0
                && rem_wp > 0.0
                && rem_ws > 0.0
            {
                0.5 * (rem_hp / rem_wp) + 0.5 * (rem_hs / rem_ws)
            } else if rem_wp + rem_ws > 0.0 {
                (rem_hp + rem_hs) / (rem_wp + rem_ws)
            } else {
                0.0
            };

            p_hit2_joint += p_miss1 * p_hit2;
        }
    }

    let p_miss1_total = (1.0 - draw1_prob).max(0.0);
    let draw2_cond = if p_miss1_total > 1e-15 {
        (p_hit2_joint / p_miss1_total).clamp(0.0, 1.0)
    } else {
        0.0
    };
    let hit_prob = two_draw_hit_prob(draw1_prob, draw2_cond);

    EvaluatedPool {
        hit_prob,
        draw1_prob,
        draw2_conditional_prob: Some(draw2_cond),
        target_weight,
        total_weight,
        unknown_weights: pool.unknown_weights,
        matched_mods,
    }
}

/// Exact probability of seeing >= 1 target hit across `choices` distinct-family weighted draws
/// without replacement (Well-of-Souls Desecration), plus `echoes` full Abyssal Echoes rerolls.
pub fn exact_desecrate_hit_prob(
    family_totals: &[f64],
    family_hits: &[f64],
    choices: u8,
    echoes: u8,
) -> f64 {
    let n = family_totals.len().min(family_hits.len());
    if n == 0 || choices == 0 {
        return 0.0;
    }

    let mut tot_w: Vec<f64> = Vec::with_capacity(n);
    let mut miss_w: Vec<f64> = Vec::with_capacity(n);
    let mut total_w = 0.0_f64;
    let mut total_hit = 0.0_f64;

    for i in 0..n {
        let tw = family_totals[i];
        let hw = family_hits[i].clamp(0.0, tw.max(0.0));
        if tw.is_finite() && tw > 0.0 {
            tot_w.push(tw);
            miss_w.push((tw - hw).max(0.0));
            total_w += tw;
            total_hit += hw;
        }
    }

    if total_w <= 0.0 || total_hit <= 0.0 {
        return 0.0;
    }

    let m = tot_w.len();
    let draws = (choices as usize).min(m);
    let sum_miss_all: f64 = miss_w.iter().sum();

    let p_miss = match draws {
        0 => 1.0,
        1 => sum_miss_all / total_w,
        2 => {
            let mut acc = 0.0_f64;
            for i in 0..m {
                if miss_w[i] <= 0.0 {
                    continue;
                }
                let rem1 = total_w - tot_w[i];
                if rem1 <= 0.0 {
                    continue;
                }
                let p1 = miss_w[i] / total_w;
                let sum_j = (sum_miss_all - miss_w[i]).max(0.0);
                acc += p1 * (sum_j / rem1);
            }
            acc
        }
        3 => {
            let mut acc = 0.0_f64;
            for i in 0..m {
                if miss_w[i] <= 0.0 {
                    continue;
                }
                let rem1 = total_w - tot_w[i];
                if rem1 <= 0.0 {
                    continue;
                }
                let p1 = miss_w[i] / total_w;
                for j in 0..m {
                    if j == i || miss_w[j] <= 0.0 {
                        continue;
                    }
                    let rem2 = rem1 - tot_w[j];
                    if rem2 <= 0.0 {
                        continue;
                    }
                    let p2 = miss_w[j] / rem1;
                    let sum_k = (sum_miss_all - miss_w[i] - miss_w[j]).max(0.0);
                    if sum_k > 0.0 {
                        acc += p1 * p2 * (sum_k / rem2);
                    }
                }
            }
            acc
        }
        k => {
            fn dfs_miss(
                depth: usize,
                k: usize,
                tot_w: &[f64],
                miss_w: &[f64],
                used: &mut [bool],
                rem_total: f64,
            ) -> f64 {
                if rem_total <= 0.0 {
                    return 0.0;
                }
                if depth + 1 == k {
                    let mut sum_m = 0.0;
                    for i in 0..tot_w.len() {
                        if !used[i] {
                            sum_m += miss_w[i];
                        }
                    }
                    return sum_m / rem_total;
                }
                let mut acc = 0.0;
                for i in 0..tot_w.len() {
                    if used[i] || miss_w[i] <= 0.0 {
                        continue;
                    }
                    let p = miss_w[i] / rem_total;
                    used[i] = true;
                    acc += p * dfs_miss(depth + 1, k, tot_w, miss_w, used, rem_total - tot_w[i]);
                    used[i] = false;
                }
                acc
            }
            let mut used = vec![false; m];
            dfs_miss(0, k.min(6), &tot_w, &miss_w, &mut used, total_w)
        }
    };

    let p_hit_one = (1.0 - p_miss).clamp(0.0, 1.0);
    if p_hit_one < 1e-12 {
        return 0.0;
    }
    let p_final = 1.0 - (1.0 - p_hit_one).powi(1 + i32::from(echoes));
    if p_final < 1e-12 {
        0.0
    } else {
        p_final.clamp(0.0, 1.0)
    }
}

fn eval_desecrate_pool(
    pool: &SidePool,
    matcher: &TargetMatcher,
    choices: u8,
    echoes: u8,
) -> EvaluatedPool {
    let mut fam_tot: BTreeMap<(String, String), f64> = BTreeMap::new();
    let mut fam_hit: HashMap<(String, String), f64> = HashMap::new();
    let mut total_weight = 0.0_f64;
    let mut target_weight = 0.0_f64;

    for (side_lbl, tiers) in [("prefix", &pool.prefix), ("suffix", &pool.suffix)] {
        for t in tiers {
            let w = t.weight as f64;
            if w <= 0.0 {
                continue;
            }
            total_weight += w;
            let key = (side_lbl.to_string(), t.family.clone());
            *fam_tot.entry(key.clone()).or_insert(0.0) += w;
            if matcher.matches_tier(t) {
                target_weight += w;
                *fam_hit.entry(key).or_insert(0.0) += w;
            }
        }
    }

    if total_weight <= 0.0 {
        return EvaluatedPool {
            hit_prob: 0.0,
            draw1_prob: 0.0,
            draw2_conditional_prob: None,
            target_weight: 0.0,
            total_weight: 0.0,
            unknown_weights: pool.unknown_weights,
            matched_mods: Vec::new(),
        };
    }

    let mut totals = Vec::with_capacity(fam_tot.len());
    let mut hits = Vec::with_capacity(fam_tot.len());
    for (k, tw) in &fam_tot {
        totals.push(*tw);
        hits.push(fam_hit.get(k).copied().unwrap_or(0.0));
    }

    let draw1_prob = (target_weight / total_weight).clamp(0.0, 1.0);
    let hit_prob = exact_desecrate_hit_prob(&totals, &hits, choices, echoes);

    let mut matched_mods = Vec::new();
    for (side_lbl, tiers) in [("prefix", &pool.prefix), ("suffix", &pool.suffix)] {
        for t in tiers {
            let w = t.weight as f64;
            if w > 0.0 && matcher.matches_tier(t) {
                matched_mods.push(MatchedMod {
                    side: side_lbl.to_string(),
                    family: t.family.clone(),
                    tier: t.tier,
                    ilvl: t.ilvl,
                    weight: w,
                    prob: w / total_weight,
                    name: t.name.clone(),
                    text: t.text.clone(),
                });
            }
        }
    }
    matched_mods.sort_by(|a, b| {
        b.prob
            .total_cmp(&a.prob)
            .then_with(|| a.family.cmp(&b.family))
            .then_with(|| a.tier.cmp(&b.tier))
            .then_with(|| a.text.cmp(&b.text))
    });

    EvaluatedPool {
        hit_prob,
        draw1_prob,
        draw2_conditional_prob: None,
        target_weight,
        total_weight,
        unknown_weights: pool.unknown_weights,
        matched_mods,
    }
}

/// Append `poe2db_1_0.json` desecrated-exclusive `desecrated_prefix` / `desecrated_suffix`
/// pools onto a [`SidePool`] for `CraftMechanic::Desecrate` (33.3% share matching `solver.rs`).
#[allow(clippy::too_many_arguments)]
fn append_desecrated_pool_entries(
    db: &Poe2Db,
    slot_key: &str,
    side: AffixSide,
    min_ilvl: u8,
    max_ilvl: u8,
    open_p: u8,
    open_s: u8,
    blocked: &HashSet<String>,
    pool: &mut SidePool,
) {
    let Some(slot_db) = db.slot_db(slot_key) else {
        return;
    };
    let append_side = |src: &[poe2_craft_solver::DesecratedMod], dst: &mut Vec<PooledTier>| {
        let eligible: Vec<&poe2_craft_solver::DesecratedMod> = src
            .iter()
            .filter(|d| {
                let mi = if d.ilvl > 0 { d.ilvl } else { 65 };
                mi <= max_ilvl
                    && (min_ilvl == 0 || mi >= min_ilvl || mi == 1)
                    && (d.family.is_empty() || !blocked.contains(&d.family))
            })
            .collect();
        if eligible.is_empty() {
            return;
        }
        let reg_tot: f64 = dst.iter().map(|t| t.weight as f64).sum();
        let raw_tot: f64 = eligible.iter().map(|d| d.weight.max(1) as f64).sum();
        // Real datamined `poe2db_1_0.json` pools ALREADY store exact relative weights
        // (`raw_tot >= 100.0`), so use them verbatim (`scale = 1.0`, matching `solver.rs`).
        // Only apply the synthetic-pool fallback share when `raw_tot < 100.0`.
        let scale = if raw_tot >= 100.0 {
            1.0
        } else if reg_tot > 0.0 && raw_tot > 0.0 {
            (0.50 * reg_tot) / raw_tot
        } else {
            1000.0
        };
        for d in eligible {
            let mi = if d.ilvl > 0 { d.ilvl } else { 65 };
            let fam = if d.family.is_empty() || d.family.eq_ignore_ascii_case("AbyssJewelMod") {
                format!("Desecrated:{}", d.text.trim())
            } else {
                d.family.clone()
            };
            let w = ((d.weight.max(1) as f64) * scale).round().max(1.0) as u32;
            dst.push(PooledTier {
                family: fam,
                tier: 1,
                ilvl: mi,
                weight: w,
                text: d.text.clone(),
                name: if d.lord.is_empty() {
                    "Desecrated".to_string()
                } else {
                    d.lord.clone()
                },
                catalyst_mask: 0,
            });
        }
    };
    if matches!(side, AffixSide::Prefix | AffixSide::Both) && open_p > 0 {
        append_side(&slot_db.desecrated_prefix, &mut pool.prefix);
    }
    if matches!(side, AffixSide::Suffix | AffixSide::Both) && open_s > 0 {
        append_side(&slot_db.desecrated_suffix, &mut pool.suffix);
    }
}

fn evaluate_mechanic(
    db: &Poe2Db,
    req: &OddsRequest,
    matcher: &TargetMatcher,
    blocked: &HashSet<String>,
) -> EvaluatedPool {
    let slot_id = slot_key_to_id(&req.slot_key);
    let (cap_p, cap_s) = slot_max_ps(slot_id);
    let open_p = req.open_prefixes.unwrap_or(cap_p);
    let open_s = req.open_suffixes.unwrap_or(cap_s);

    match &req.mechanic {
        CraftMechanic::Exalt {
            grade,
            greater_exalt_omen,
        } => {
            let pool = fetch_side_pools(
                db,
                &req.slot_key,
                req.side,
                grade.min_ilvl(),
                req.ilvl,
                open_p,
                open_s,
                blocked,
            );
            eval_exalt_pool(
                &pool,
                matcher,
                req.side,
                open_p,
                open_s,
                req.side_split,
                *greater_exalt_omen,
            )
        }
        CraftMechanic::Desecrate {
            ancient_bone,
            echoes,
            choices,
        } => {
            let min_ilvl = if *ancient_bone {
                CurrencyGrade::AncientBone.min_ilvl()
            } else {
                0
            };
            if req.ilvl < min_ilvl {
                return EvaluatedPool::illegal();
            }
            let mut pool = fetch_side_pools(
                db,
                &req.slot_key,
                req.side,
                min_ilvl,
                req.ilvl,
                open_p,
                open_s,
                blocked,
            );
            append_desecrated_pool_entries(
                db,
                &req.slot_key,
                req.side,
                min_ilvl,
                req.ilvl,
                open_p,
                open_s,
                blocked,
                &mut pool,
            );
            eval_desecrate_pool(&pool, matcher, *choices, *echoes)
        }
        CraftMechanic::Forgemark { grade } => {
            if (slot_id == SLOT_JEWEL && *grade == CurrencyGrade::ForgemarkUpgrade)
                || (slot_id != SLOT_JEWEL
                    && grade
                        .forgemark_max_ilvl()
                        .is_some_and(|max_ilvl| req.ilvl > max_ilvl))
            {
                return EvaluatedPool::illegal();
            }
            // PoE2 1.0 Forgemark replaces one non-fractured mod on the target side and
            // rolls a Fractured replacement with `grade.min_ilvl()`.
            let pool = fetch_side_pools(
                db,
                &req.slot_key,
                req.side,
                grade.min_ilvl(),
                req.ilvl,
                open_p.max(1),
                open_s.max(1),
                blocked,
            );
            eval_exalt_pool(
                &pool,
                matcher,
                req.side,
                open_p.max(1),
                open_s.max(1),
                req.side_split,
                false,
            )
        }
        CraftMechanic::Essence { guaranteed_family } => {
            let is_blocked = blocked
                .iter()
                .any(|b| b.eq_ignore_ascii_case(guaranteed_family));
            let hit = !is_blocked && matcher.matches_family_name(guaranteed_family);
            let p = if hit { 1.0 } else { 0.0 };
            let matched_mods = if hit {
                vec![MatchedMod {
                    side: req.side.as_str().to_string(),
                    family: guaranteed_family.clone(),
                    tier: 0,
                    ilvl: req.ilvl,
                    weight: 1.0,
                    prob: 1.0,
                    name: "Essence".to_string(),
                    text: format!("Guaranteed {guaranteed_family}"),
                }]
            } else {
                Vec::new()
            };
            EvaluatedPool {
                hit_prob: p,
                draw1_prob: p,
                draw2_conditional_prob: None,
                target_weight: if hit { 1.0 } else { 0.0 },
                total_weight: 1.0,
                unknown_weights: 0,
                matched_mods,
            }
        }
        CraftMechanic::Bloodvial {
            total_candidates,
            matching_candidates,
            min_item_ilvl,
            sevira,
        } => {
            if !bloodvial_slot_legal(db, &req.slot_key, *sevira)
                || req.ilvl < *min_item_ilvl
                || *total_candidates == 0
                || *matching_candidates == 0
            {
                return EvaluatedPool {
                    hit_prob: 0.0,
                    draw1_prob: 0.0,
                    draw2_conditional_prob: None,
                    target_weight: 0.0,
                    total_weight: *total_candidates as f64,
                    unknown_weights: 0,
                    matched_mods: Vec::new(),
                };
            }
            let hits = (*matching_candidates).min(*total_candidates) as f64;
            let tot = *total_candidates as f64;
            let p = (hits / tot).clamp(0.0, 1.0);
            EvaluatedPool {
                hit_prob: p,
                draw1_prob: p,
                draw2_conditional_prob: None,
                target_weight: hits,
                total_weight: tot,
                unknown_weights: 0,
                matched_mods: Vec::new(),
            }
        }
    }
}

/// Compute exact single-step crafting odds using `req.attempt_cost_div.unwrap_or(0.0)`.
pub fn compute_odds(db: &Poe2Db, req: &OddsRequest) -> OddsReport {
    compute_odds_inner(db, req, Some(req.attempt_cost_div.unwrap_or(0.0).max(0.0)), Vec::new())
}

/// Validate `req` against `db` and compute exact single-step crafting odds.
pub fn try_compute_odds(db: &Poe2Db, req: &OddsRequest) -> Result<OddsReport, String> {
    let canonical_slot = validate_odds_request(db, req)?;
    if canonical_slot == req.slot_key {
        Ok(compute_odds(db, req))
    } else {
        let mut resolved = req.clone();
        resolved.slot_key = canonical_slot;
        Ok(compute_odds(db, &resolved))
    }
}

/// Compute exact single-step crafting odds, deriving attempt cost in Divines from `prices`
/// whenever `req.attempt_cost_div` is `None`. When any required currency price is missing,
/// `expected_cost_div` and `ci_*_cost_div` are omitted (`None`) and `missing_price_currencies` /
/// `warnings` record the missing names instead of silently reporting `0.0d`.
pub fn compute_odds_with_prices(
    db: &Poe2Db,
    req: &OddsRequest,
    prices: &SolverPrices,
) -> OddsReport {
    match req.attempt_cost_div {
        Some(explicit) => compute_odds_inner(db, req, Some(explicit.max(0.0)), Vec::new()),
        None => match try_estimate_attempt_cost_div_with_db(
            Some(db),
            &req.mechanic,
            &req.slot_key,
            req.side,
            prices,
        ) {
            Ok(cost_div) => compute_odds_inner(db, req, Some(cost_div.max(0.0)), Vec::new()),
            Err(missing) => compute_odds_inner(db, req, None, missing),
        },
    }
}

/// Validate `req` against `db` and compute exact single-step crafting odds using `prices`
/// whenever `req.attempt_cost_div` is `None`. Fails with a clear error when required currency
/// prices are missing from `prices` instead of silently treating attempts as free (`0.0d`).
pub fn try_compute_odds_with_prices(
    db: &Poe2Db,
    req: &OddsRequest,
    prices: &SolverPrices,
) -> Result<OddsReport, String> {
    let canonical_slot = validate_odds_request(db, req)?;
    let resolved = if canonical_slot == req.slot_key {
        req.clone()
    } else {
        let mut r = req.clone();
        r.slot_key = canonical_slot;
        r
    };
    if resolved.attempt_cost_div.is_none()
        && let Err(missing) = try_estimate_attempt_cost_div_with_db(
            Some(db),
            &resolved.mechanic,
            &resolved.slot_key,
            resolved.side,
            prices,
        )
    {
        return Err(format!(
            "Missing currency price(s) in SolverPrices: {} — pass --cost-div or refresh poe.ninja prices",
            missing.join(", ")
        ));
    }
    Ok(compute_odds_with_prices(db, &resolved, prices))
}

fn compute_odds_inner(
    db: &Poe2Db,
    req: &OddsRequest,
    attempt_cost_div: Option<f64>,
    missing_price_currencies: Vec<String>,
) -> OddsReport {
    let matcher = TargetMatcher::for_slot(
        db,
        &req.slot_key,
        &req.target_families,
        &req.target_text_contains,
        req.max_tier,
    );
    let blocked = resolve_blocked_set(db, &req.slot_key, req.ilvl, &req.blocked_groups);
    let eval = evaluate_mechanic(db, req, &matcher, &blocked);

    let suggestions = if eval.target_weight <= 0.0 {
        let slot_id = slot_key_to_id(&req.slot_key);
        let (cap_p, cap_s) = slot_max_ps(slot_id);
        let empty = HashSet::new();
        let sug_pool = fetch_side_pools(
            db,
            &req.slot_key,
            req.side,
            0,
            req.ilvl,
            cap_p,
            cap_s,
            &empty,
        );
        let mut queries =
            Vec::with_capacity(req.target_families.len() + req.target_text_contains.len());
        queries.extend(req.target_families.iter().cloned());
        queries.extend(req.target_text_contains.iter().cloned());
        suggest_target_families(&sug_pool, &queries, 5)
    } else {
        Vec::new()
    };

    let block_impact = if !blocked.is_empty() {
        let empty = HashSet::new();
        let unblocked = evaluate_mechanic(db, req, &matcher, &empty);
        let weight_removed = (unblocked.total_weight - eval.total_weight).max(0.0);
        let gain_pct = if unblocked.hit_prob > 0.0 {
            (eval.hit_prob - unblocked.hit_prob) / unblocked.hit_prob * 100.0
        } else {
            0.0
        };
        let mut sorted_blocked: Vec<String> = blocked.into_iter().collect();
        sorted_blocked.sort();
        Some(BlockImpact {
            blocked_groups: sorted_blocked,
            unblocked_weight: unblocked.total_weight,
            blocked_weight: eval.total_weight,
            weight_removed,
            unblocked_prob: unblocked.hit_prob,
            blocked_prob: eval.hit_prob,
            gain_pct,
        })
    } else {
        None
    };

    let ci = confidence_tries(eval.hit_prob);
    let known_cost = attempt_cost_div.filter(|c| c.is_finite() && *c >= 0.0);
    let warnings = if !missing_price_currencies.is_empty() {
        vec![format!(
            "Missing currency price(s) in SolverPrices: {} — attempt cost unavailable (not zero)",
            missing_price_currencies.join(", ")
        )]
    } else {
        Vec::new()
    };

    OddsReport {
        slot_key: req.slot_key.clone(),
        ilvl: req.ilvl,
        side: req.side,
        mechanic: req.mechanic.clone(),
        hit_prob: eval.hit_prob,
        draw1_prob: eval.draw1_prob,
        draw2_conditional_prob: eval.draw2_conditional_prob,
        expected_attempts: ci.expected_attempts,
        ci_63: ci.ci_63,
        ci_80: ci.ci_80,
        ci_90: ci.ci_90,
        attempt_cost_div: known_cost.unwrap_or(0.0),
        expected_cost_div: known_cost.and_then(|cost| ci.expected_attempts.map(|n| n * cost)),
        ci_63_cost_div: known_cost.and_then(|cost| ci.ci_63.map(|n| (n as f64) * cost)),
        ci_80_cost_div: known_cost.and_then(|cost| ci.ci_80.map(|n| (n as f64) * cost)),
        ci_90_cost_div: known_cost.and_then(|cost| ci.ci_90.map(|n| (n as f64) * cost)),
        target_weight: eval.target_weight,
        total_weight: eval.total_weight,
        unknown_weights: eval.unknown_weights,
        matched_mods: eval.matched_mods,
        block_impact,
        suggestions,
        missing_price_currencies,
        warnings,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn alias_test_db() -> Poe2Db {
        let json = r#"{
            "Boots (INT)": {
                "prefix": [
                    {
                        "family": "LocalIncreasedEnergyShieldPercent",
                        "tags": ["defences"],
                        "tiers": [
                            {"ilvl": 74, "weight": 1000, "weight_known": true, "str": "(80-100)% increased Energy Shield", "name": "Unassailable"}
                        ]
                    },
                    {
                        "family": "LocalEnergyShield",
                        "tags": ["defences"],
                        "tiers": [
                            {"ilvl": 72, "weight": 1000, "weight_known": true, "str": "+(45-54) to maximum Energy Shield", "name": "Dazzling"}
                        ]
                    },
                    {
                        "family": "MovementVelocity",
                        "tags": ["speed"],
                        "tiers": [
                            {"ilvl": 82, "weight": 1000, "weight_known": true, "str": "35% increased Movement Speed", "name": "Hellion's"}
                        ]
                    },
                    {
                        "family": "IncreasedLife",
                        "tags": ["life"],
                        "tiers": [
                            {"ilvl": 60, "weight": 2500, "weight_known": true, "str": "+(60-79) to maximum Life", "name": "Virile"}
                        ]
                    },
                    {
                        "family": "IncreasedMana",
                        "tags": ["mana"],
                        "tiers": [
                            {"ilvl": 60, "weight": 3000, "weight_known": true, "str": "+(50-69) to maximum Mana", "name": "Sapphire"}
                        ]
                    },
                    {
                        "family": "ItemFoundRarity",
                        "tags": ["drop"],
                        "tiers": [
                            {"ilvl": 65, "weight": 800, "weight_known": true, "str": "(20-25)% increased Rarity of Items found", "name": "Hoarder's"}
                        ]
                    }
                ],
                "suffix": [
                    {
                        "family": "ChaosResistance",
                        "tags": ["chaos", "resistance"],
                        "tiers": [
                            {"ilvl": 78, "weight": 500, "weight_known": true, "str": "+(23-27)% to Chaos Resistance", "name": "of Bameth"}
                        ]
                    },
                    {
                        "family": "CastSpeed",
                        "tags": ["caster", "speed"],
                        "tiers": [
                            {"ilvl": 70, "weight": 1000, "weight_known": true, "str": "(14-16)% increased Cast Speed", "name": "of Expertise"}
                        ]
                    },
                    {
                        "family": "AttackSpeed",
                        "tags": ["attack", "speed"],
                        "tiers": [
                            {"ilvl": 70, "weight": 1200, "weight_known": true, "str": "(14-16)% increased Attack Speed", "name": "of Celebration"}
                        ]
                    },
                    {
                        "family": "CriticalStrikeChance",
                        "tags": ["critical"],
                        "tiers": [
                            {"ilvl": 70, "weight": 900, "weight_known": true, "str": "(25-30)% increased Critical Hit Chance", "name": "of Precision"}
                        ]
                    }
                ]
            }
        }"#;
        Poe2Db::load_from_str(json).expect("load alias test db")
    }

    #[test]
    fn resolves_all_friendly_target_aliases() {
        let cases = [
            ("es%", "LocalIncreasedEnergyShieldPercent"),
            ("%es", "LocalIncreasedEnergyShieldPercent"),
            ("increased_es", "LocalIncreasedEnergyShieldPercent"),
            ("Increased ES", "LocalIncreasedEnergyShieldPercent"),
            ("flat_es", "LocalEnergyShield"),
            ("ms", "MovementVelocity"),
            ("movespeed", "MovementVelocity"),
            ("movement_speed", "MovementVelocity"),
            ("life", "IncreasedLife"),
            ("max_life", "IncreasedLife"),
            ("mana", "IncreasedMana"),
            ("max_mana", "IncreasedMana"),
            ("spirit", "BaseSpirit"),
            ("rarity", "ItemFoundRarity"),
            ("cast_speed", "CastSpeed"),
            ("cs", "CastSpeed"),
            ("attack_speed", "AttackSpeed"),
            ("as", "AttackSpeed"),
            ("crit", "CriticalStrikeChance"),
            ("phys%", "LocalPhysicalDamagePercent"),
            ("%phys", "LocalPhysicalDamagePercent"),
            ("flat_phys", "LocalAddedPhysicalDamage"),
            ("chaos_res", "ChaosResistance"),
        ];
        for (alias, expected) in cases {
            assert_eq!(
                resolve_target_alias(alias),
                Some(expected),
                "alias {alias} should map to {expected}"
            );
        }
        assert_eq!(resolve_target_alias("NonExistentAlias"), None);
    }

    #[test]
    fn target_matcher_supports_aliases_exact_and_family_or_text_substrings() {
        let db = alias_test_db();

        // Friendly alias es% matches ONLY LocalIncreasedEnergyShieldPercent (not flat LocalEnergyShield)
        let req_es = OddsRequest::exalt("Boots (INT)", 82, AffixSide::Prefix, vec!["es%".into()]);
        let rep_es = compute_odds(&db, &req_es);
        assert_eq!(rep_es.matched_mods.len(), 1);
        assert_eq!(
            rep_es.matched_mods[0].family,
            "LocalIncreasedEnergyShieldPercent"
        );
        assert!(rep_es.suggestions.is_empty());

        // Friendly alias flat_es matches ONLY LocalEnergyShield
        let req_flat =
            OddsRequest::exalt("Boots (INT)", 82, AffixSide::Prefix, vec!["flat_es".into()]);
        let rep_flat = compute_odds(&db, &req_flat);
        assert_eq!(rep_flat.matched_mods.len(), 1);
        assert_eq!(rep_flat.matched_mods[0].family, "LocalEnergyShield");

        // Case-insensitive exact family match
        let req_exact = OddsRequest::exalt(
            "Boots (INT)",
            82,
            AffixSide::Suffix,
            vec!["chaosresistance".into()],
        );
        let rep_exact = compute_odds(&db, &req_exact);
        assert_eq!(rep_exact.matched_mods.len(), 1);
        assert_eq!(rep_exact.matched_mods[0].family, "ChaosResistance");

        // Case-insensitive substring on family name ("velocity" -> MovementVelocity)
        let req_fam_sub =
            OddsRequest::exalt("Boots (INT)", 82, AffixSide::Prefix, vec!["velocity".into()]);
        let rep_fam_sub = compute_odds(&db, &req_fam_sub);
        assert_eq!(rep_fam_sub.matched_mods.len(), 1);
        assert_eq!(rep_fam_sub.matched_mods[0].family, "MovementVelocity");

        // Case-insensitive substring on mod text ("rarity of items" -> ItemFoundRarity)
        let req_txt_sub = OddsRequest::exalt(
            "Boots (INT)",
            82,
            AffixSide::Prefix,
            vec!["rarity of items".into()],
        );
        let rep_txt_sub = compute_odds(&db, &req_txt_sub);
        assert_eq!(rep_txt_sub.matched_mods.len(), 1);
        assert_eq!(rep_txt_sub.matched_mods[0].family, "ItemFoundRarity");
    }

    #[test]
    fn zero_weight_miss_populates_closest_and_highest_weight_suggestions() {
        let db = alias_test_db();

        // Typo query -> closest family ranked first
        let req_typo = OddsRequest::exalt(
            "Boots (INT)",
            82,
            AffixSide::Prefix,
            vec!["MovmentVelocity".into()],
        );
        let rep_typo = compute_odds(&db, &req_typo);
        assert_eq!(rep_typo.target_weight, 0.0);
        assert_eq!(rep_typo.suggestions.len(), 5);
        assert_eq!(rep_typo.suggestions[0], "MovementVelocity");

        // Unrelated query -> top 5 highest-weight families on Boots (INT) prefix
        let req_miss = OddsRequest::exalt(
            "Boots (INT)",
            82,
            AffixSide::Prefix,
            vec!["zzzzzz_nothing".into()],
        );
        let rep_miss = compute_odds(&db, &req_miss);
        assert_eq!(rep_miss.target_weight, 0.0);
        assert_eq!(rep_miss.suggestions.len(), 5);
        // Highest weights on prefix are IncreasedMana (3000) then IncreasedLife (2500)
        assert_eq!(rep_miss.suggestions[0], "IncreasedMana");
        assert_eq!(rep_miss.suggestions[1], "IncreasedLife");

        // Non-breaking serde deserialization without `suggestions`
        let mut val = serde_json::to_value(&rep_miss).unwrap();
        val.as_object_mut().unwrap().remove("suggestions");
        let parsed: OddsReport = serde_json::from_value(val).expect("legacy json without suggestions");
        assert!(parsed.suggestions.is_empty());
    }

    #[test]
    fn validate_odds_request_rejects_invalid_cost_slot_tier_choices_and_bloodvial() {
        let json = r#"{
            "Boots (INT)": { "prefix": [], "suffix": [] },
            "Two-Hand Sword": { "prefix": [], "suffix": [] },
            "One-Hand Sword": { "prefix": [], "suffix": [] },
            "Ring": { "prefix": [], "suffix": [] }
        }"#;
        let db = Poe2Db::load_from_str(json).expect("load validation db");

        // P1-4: negative, NaN, and infinite attempt_cost_div rejected
        for bad_cost in [-5.0, -0.001, f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
            let mut req = OddsRequest::exalt("Ring", 82, AffixSide::Both, vec!["life".into()]);
            req.attempt_cost_div = Some(bad_cost);
            let err = try_compute_odds(&db, &req).expect_err("bad cost_div must fail");
            assert!(err.contains("--cost-div"), "unexpected err: {err}");
        }
        // Zero and positive cost_div accepted
        let mut req_zero_cost = OddsRequest::exalt("Ring", 82, AffixSide::Both, vec!["life".into()]);
        req_zero_cost.attempt_cost_div = Some(0.0);
        assert!(try_compute_odds(&db, &req_zero_cost).is_ok());

        // P2-1: unknown slot rejected with closest suggestion; case-insensitive slot canonicalized
        let req_typo =
            OddsRequest::exalt("Two Hand Sword", 82, AffixSide::Prefix, vec!["phys%".into()]);
        let err_typo = try_compute_odds(&db, &req_typo).expect_err("typo slot must fail");
        assert!(err_typo.contains("Unknown slot 'Two Hand Sword'"), "err: {err_typo}");
        assert!(err_typo.contains("Two-Hand Sword"), "expected suggestion in: {err_typo}");

        let req_ci = OddsRequest::exalt("boots (int)", 82, AffixSide::Prefix, vec!["ms".into()]);
        let rep_ci = try_compute_odds(&db, &req_ci).expect("case-insensitive slot resolves");
        assert_eq!(rep_ci.slot_key, "Boots (INT)");

        // P2-2: max_tier == Some(0) rejected
        let mut req_tier0 = OddsRequest::exalt("Ring", 82, AffixSide::Prefix, vec!["life".into()]);
        req_tier0.max_tier = Some(0);
        let err_tier0 = try_compute_odds(&db, &req_tier0).expect_err("max_tier 0 must fail");
        assert!(err_tier0.contains("--max-tier"), "err: {err_tier0}");

        // P2-3: Desecrate choices == 0 rejected
        let mut req_ch0 = OddsRequest::exalt("Ring", 82, AffixSide::Prefix, vec!["life".into()]);
        req_ch0.mechanic = CraftMechanic::Desecrate {
            ancient_bone: false,
            echoes: 0,
            choices: 0,
        };
        let err_ch0 = try_compute_odds(&db, &req_ch0).expect_err("choices 0 must fail");
        assert!(err_ch0.contains("--choices"), "err: {err_ch0}");

        // P2-3: Bloodvial total == 0 rejected
        let mut req_bv0 = OddsRequest::exalt("Ring", 82, AffixSide::Suffix, vec!["life".into()]);
        req_bv0.mechanic = CraftMechanic::Bloodvial {
            total_candidates: 0,
            matching_candidates: 0,
            min_item_ilvl: 65,
            sevira: false,
        };
        let err_bv0 = try_compute_odds(&db, &req_bv0).expect_err("bloodvial total 0 must fail");
        assert!(err_bv0.contains("--bloodvial-total"), "err: {err_bv0}");

        // P2-3: Bloodvial hits > total rejected
        let mut req_bv_gt = OddsRequest::exalt("Ring", 82, AffixSide::Suffix, vec!["life".into()]);
        req_bv_gt.mechanic = CraftMechanic::Bloodvial {
            total_candidates: 3,
            matching_candidates: 10,
            min_item_ilvl: 65,
            sevira: false,
        };
        let err_bv_gt =
            try_compute_odds(&db, &req_bv_gt).expect_err("bloodvial hits > total must fail");
        assert!(err_bv_gt.contains("--bloodvial-hits"), "err: {err_bv_gt}");
    }

    #[test]
    fn forgemark_base_vs_upgrade_name_mapping_and_ilvl_caps() {
        let prices = SolverPrices::from_iter(
            20.0,
            200.0,
            [
                ("Scarlet Hide", 4.0),
                ("Vermilion Gold", 8.0),
                ("Crimson Iron", 6.0),
                ("Sanguar Thread", 40.0),
                ("Sanguar Oil", 60.0),
                ("Sanguar Resin", 50.0),
                ("Incurable Hide", 12.0),
                ("Auric Gold", 16.0),
                ("Sanguine Iron", 14.0),
                ("Undying Hide", 24.0),
                ("Eternal Gold", 30.0),
                ("Sovereign Iron", 28.0),
            ],
        );

        // 1. Base Forgemarks (`ForgemarkBase`) MUST price as Scarlet Hide / Vermilion Gold / Crimson Iron (NEVER Sanguar!)
        let base_fm = CraftMechanic::Forgemark {
            grade: CurrencyGrade::ForgemarkBase,
        };
        assert!(
            (estimate_attempt_cost_div(&base_fm, "Boots (INT)", AffixSide::Prefix, &prices)
                .expect("Scarlet Hide priced")
                - 4.0 / 20.0)
                .abs()
                < 1e-9,
            "Armour Base Forgemark must use Scarlet Hide (4c = 0.20d)"
        );
        assert!(
            (estimate_attempt_cost_div(&base_fm, "Amulet", AffixSide::Suffix, &prices)
                .expect("Vermilion Gold priced")
                - 8.0 / 20.0)
                .abs()
                < 1e-9,
            "Jewellery Base Forgemark must use Vermilion Gold (8c = 0.40d)"
        );
        assert!(
            (estimate_attempt_cost_div(&base_fm, "Two-Hand Sword", AffixSide::Prefix, &prices)
                .expect("Crimson Iron priced")
                - 6.0 / 20.0)
                .abs()
                < 1e-9,
            "Weapon Base Forgemark must use Crimson Iron (6c = 0.30d)"
        );

        // 2. Upgrading Forgemarks (`ForgemarkUpgrade`) MUST price as Sanguar Thread / Oil / Resin
        let upg_fm = CraftMechanic::Forgemark {
            grade: CurrencyGrade::ForgemarkUpgrade,
        };
        assert!(
            (estimate_attempt_cost_div(&upg_fm, "Boots (INT)", AffixSide::Prefix, &prices)
                .expect("Sanguar Thread priced")
                - 40.0 / 20.0)
                .abs()
                < 1e-9
        );
        assert!(
            (estimate_attempt_cost_div(&upg_fm, "Ring", AffixSide::Suffix, &prices)
                .expect("Sanguar Oil priced")
                - 60.0 / 20.0)
                .abs()
                < 1e-9
        );
        assert!(
            (estimate_attempt_cost_div(&upg_fm, "Crossbow", AffixSide::Prefix, &prices)
                .expect("Sanguar Resin priced")
                - 50.0 / 20.0)
                .abs()
                < 1e-9
        );

        // 3. Enforce exact PoE2 1.0 ilvl caps:
        //    - Base Forgemarks: legal <= 64, blocked >= 65
        //    - Upgrading Forgemarks (Sanguar): legal <= 35, blocked >= 36
        //    - Greater (i35+) & Perfect (i50+): legal at ilvl 82
        let json = r#"{
            "Boots (INT)": {
                "prefix": [
                    {
                        "family": "IncreasedLife",
                        "tags": ["life"],
                        "tiers": [
                            {"ilvl": 1, "weight": 1000, "weight_known": true, "str": "+(10-19) to maximum Life", "name": "Hale"},
                            {"ilvl": 60, "weight": 1000, "weight_known": true, "str": "+(60-79) to maximum Life", "name": "Virile"}
                        ]
                    },
                    {
                        "family": "IncreasedMana",
                        "tags": ["mana"],
                        "tiers": [
                            {"ilvl": 1, "weight": 1000, "weight_known": true, "str": "+(10-19) to maximum Mana", "name": "Beryl"}
                        ]
                    }
                ],
                "suffix": []
            }
        }"#;
        let db = Poe2Db::load_from_str(json).expect("load forgemark cap db");

        // Base Forgemark at ilvl 64 -> legal (hit_prob > 0)
        let mut req_b64 = OddsRequest::exalt("Boots (INT)", 64, AffixSide::Prefix, vec!["life".into()]);
        req_b64.mechanic = base_fm.clone();
        let rep_b64 = try_compute_odds(&db, &req_b64).expect("Base Forgemark legal at ilvl 64");
        assert!(rep_b64.hit_prob > 0.0);

        // Base Forgemark at ilvl 65 -> rejected by validation AND zeroed by compute_odds
        let mut req_b65 = req_b64.clone();
        req_b65.ilvl = 65;
        let err_b65 = try_compute_odds(&db, &req_b65).expect_err("Base Forgemark blocked at ilvl 65");
        assert!(err_b65.contains("64") && err_b65.contains("Scarlet Hide"), "err: {err_b65}");
        assert_eq!(compute_odds(&db, &req_b65).hit_prob, 0.0);

        // Upgrading Forgemark (Sanguar) at ilvl 35 -> legal
        let mut req_u35 = OddsRequest::exalt("Boots (INT)", 35, AffixSide::Prefix, vec!["life".into()]);
        req_u35.mechanic = upg_fm.clone();
        let rep_u35 = try_compute_odds(&db, &req_u35).expect("Sanguar legal at ilvl 35");
        assert!(rep_u35.hit_prob > 0.0);

        // Upgrading Forgemark (Sanguar) at ilvl 36 -> rejected by validation AND zeroed by compute_odds
        let mut req_u36 = req_u35.clone();
        req_u36.ilvl = 36;
        let err_u36 = try_compute_odds(&db, &req_u36).expect_err("Sanguar blocked at ilvl 36");
        assert!(err_u36.contains("35") && err_u36.contains("Sanguar"), "err: {err_u36}");
        assert_eq!(compute_odds(&db, &req_u36).hit_prob, 0.0);

        // Greater (i35+) & Perfect (i50+) Forgemarks remain uncapped at ilvl 82
        for grade in [CurrencyGrade::Greater, CurrencyGrade::Perfect] {
            let mut req_hi = OddsRequest::exalt("Boots (INT)", 82, AffixSide::Prefix, vec!["life".into()]);
            req_hi.mechanic = CraftMechanic::Forgemark { grade };
            let rep_hi = try_compute_odds(&db, &req_hi).expect("Greater/Perfect legal at ilvl 82");
            assert!(rep_hi.hit_prob > 0.0);
        }
    }

    #[test]
    fn wave4a_odds_zero_hardcode_desec_scale_ancient_bone_bloodvial_and_dynamic_essence() {
        // 1. Exact desec_scale = 1.0 when real datamined weights (raw_tot >= 100) are loaded!
        //    Regular prefix total = 4000, desecrated prefix raw weight = 250 (>= 100) ->
        //    total_weight MUST be 4250 (exact scale=1.0), NOT 4000 + 2000 = 6000 (old 33.3% hack)!
        let json = r#"{
            "Boots (INT)": {
                "prefix": [
                    {"family": "IncreasedLife", "tiers": [{"ilvl": 60, "weight": 2000, "weight_known": true, "str": "+(60-79) to maximum Life", "name": "Virile"}]},
                    {"family": "IncreasedMana", "tiers": [{"ilvl": 60, "weight": 2000, "weight_known": true, "str": "+(60-79) to maximum Mana", "name": "Cobalt"}]}
                ],
                "suffix": [],
                "desecrated_prefix": [
                    {"ilvl": 65, "weight": 250, "weight_known": true, "family": "DesecSpecial", "str": "+10% increased Coolness"}
                ],
                "bloodmark": [
                    {"gen": "suffix", "ilvl": 65, "weight": 1000, "weight_known": true, "family": "EldraCBF", "tags": ["conquerors_karui_mod"], "str": "Cannot be Frozen"}
                ],
                "essence": [
                    {"gen": "suffix", "ilvl": 40, "name": "Greater Essence of Opulence", "family": "ItemFoundRarityIncrease", "str": "(15-18)% increased Rarity of Items found"}
                ],
                "perfect_essence": [
                    {"gen": "suffix", "ilvl": 65, "name": "Perfect Essence of Electricity", "family": "LightningResistance", "str": "+(36-40)% to Lightning Resistance"}
                ]
            },
            "Belt": {
                "prefix": [],
                "suffix": [],
                "bloodmark": [
                    {"gen": "suffix", "ilvl": 65, "weight": 1000, "weight_known": true, "family": "CharmSlot", "tags": ["conquerors_vampire_mod"], "str": "+1 Charm Slots"}
                ]
            },
            "Focus": {
                "prefix": [],
                "suffix": [],
                "bloodmark": []
            }
        }"#;
        let db = Poe2Db::load_from_str(json).expect("load wave4a db");

        let mut req_desec = OddsRequest::exalt(
            "Boots (INT)",
            82,
            AffixSide::Prefix,
            vec!["DesecSpecial".into()],
        );
        req_desec.mechanic = CraftMechanic::Desecrate {
            ancient_bone: false,
            echoes: 0,
            choices: 3,
        };
        let rep_desec = compute_odds(&db, &req_desec);
        assert!(
            (rep_desec.target_weight - 250.0).abs() < 1e-6,
            "raw_tot >= 100 must keep exact target weight 250 (scale=1.0), got {}",
            rep_desec.target_weight
        );
        assert!(
            (rep_desec.total_weight - 4250.0).abs() < 1e-6,
            "raw_tot >= 100 must keep exact total weight 4250 (not 6000 from 33.3% hack!), got {}",
            rep_desec.total_weight
        );

        // 2. Ancient Bone returns None cleanly when absent from SolverPrices (NO fake * 4.0 or silent 0.0!)
        let pr_only_pres = SolverPrices::from_iter(20.0, 200.0, [("Preserved Rib", 5.0)]);
        let anc_mech = CraftMechanic::Desecrate {
            ancient_bone: true,
            echoes: 0,
            choices: 3,
        };
        assert_eq!(
            estimate_attempt_cost_div_with_db(
                Some(&db),
                &anc_mech,
                "Boots (INT)",
                AffixSide::Both,
                &pr_only_pres
            ),
            None,
            "missing Ancient Rib price must return None (never fake 4x Preserved Rib or silent 0.0!)"
        );

        // 3. Bloodvial slot legality derives from db.slot_db(slot).bloodmark + conquerors_vampire_mod,
        //    plus PoE2 1.0.1's Bloodvial of Eldra unlock on Focus/Shield/Buckler (sevira still blocked!).
        assert!(bloodvial_slot_legal(&db, "Boots (INT)", false));
        assert!(!bloodvial_slot_legal(&db, "Boots (INT)", true));
        assert!(bloodvial_slot_legal(&db, "Belt", false));
        assert!(bloodvial_slot_legal(&db, "Belt", true));
        assert!(bloodvial_slot_legal(&db, "Focus", false));
        assert!(!bloodvial_slot_legal(&db, "Focus", true));

        // 4. Dynamic Essence resolution from poe2db slot tables (NO hardcoded Greater Essence of Haste fallback!)
        assert_eq!(
            resolve_essence_currency_name(&db, "Boots (INT)", "ItemFoundRarityIncrease").as_deref(),
            Some("Greater Essence of Opulence")
        );
        assert_eq!(
            resolve_essence_currency_name(&db, "Boots (INT)", "LightningResistance").as_deref(),
            Some("Perfect Essence of Electricity")
        );
        assert_eq!(
            resolve_essence_currency_name(&db, "Boots (INT)", "NonexistentFamily"),
            None
        );

        let pr_ess = SolverPrices::from_iter(
            20.0,
            200.0,
            [
                ("Greater Essence of Opulence", 12.0),
                ("Perfect Essence of Electricity", 34.0),
                ("Greater Essence of Haste", 99.0),
            ],
        );
        let opul_cost = estimate_attempt_cost_div_with_db(
            Some(&db),
            &CraftMechanic::Essence {
                guaranteed_family: "ItemFoundRarityIncrease".into(),
            },
            "Boots (INT)",
            AffixSide::Suffix,
            &pr_ess,
        )
        .expect("Opulence priced");
        assert!((opul_cost - 12.0 / 20.0).abs() < 1e-9);
        let elec_cost = estimate_attempt_cost_div_with_db(
            Some(&db),
            &CraftMechanic::Essence {
                guaranteed_family: "LightningResistance".into(),
            },
            "Boots (INT)",
            AffixSide::Suffix,
            &pr_ess,
        )
        .expect("Electricity priced");
        assert!((elec_cost - 34.0 / 20.0).abs() < 1e-9);
        let unknown_cost = estimate_attempt_cost_div_with_db(
            Some(&db),
            &CraftMechanic::Essence {
                guaranteed_family: "NonexistentFamily".into(),
            },
            "Boots (INT)",
            AffixSide::Suffix,
            &pr_ess,
        );
        assert_eq!(
            unknown_cost, None,
            "unknown Essence family must return None, NEVER silently price as 0.0 or Greater Essence of Haste!"
        );

        // 5. All-54-slot property test when real poe2db_1_0.json is present via POE2DB_PATH or local data/
        let manifest_dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        let poe2db_path = std::env::var("POE2DB_PATH")
            .ok()
            .map(std::path::PathBuf::from)
            .filter(|p| p.is_file())
            .or_else(|| {
                let p = manifest_dir.join("../../data/poe2db_1_0.json");
                p.is_file().then_some(p)
            });
        if let Some(path) = poe2db_path {
            let live_db = Poe2Db::load_from_file(&path).expect("load real poe2db_1_0.json");
            let slots = loaded_slot_keys(&live_db);
            assert_eq!(slots.len(), 54, "expected all 54 PoE2 1.0 slots");
            for slot in &slots {
                let sdb = live_db.slot_db(slot).expect("slot present");
                // Property A: bloodvial_slot_legal agrees with poe2db bloodmark + 1.0.1 Eldra Focus/Shield/Buckler unlock
                let expected_any = !sdb.bloodmark.is_empty()
                    || matches!(slot_key_to_id(slot), SLOT_FOCUS | SLOT_SHIELD);
                let expected_sevira = sdb.bloodmark.iter().any(|bm| {
                    bm.tags
                        .iter()
                        .any(|t| t.eq_ignore_ascii_case("conquerors_vampire_mod"))
                });
                assert_eq!(
                    bloodvial_slot_legal(&live_db, slot, false),
                    expected_any,
                    "bloodvial_slot_legal({slot}, false) must match poe2db bloodmark table + 1.0.1 Eldra unlock"
                );
                assert_eq!(
                    bloodvial_slot_legal(&live_db, slot, true),
                    expected_sevira,
                    "bloodvial_slot_legal({slot}, true) must match conquerors_vampire_mod tag"
                );

                // Property B: desec_scale == 1.0 on every slot with datamined desecrated weights (raw_tot >= 100)
                let raw_p_tot: u32 = sdb
                    .desecrated_prefix
                    .iter()
                    .filter(|d| (if d.ilvl > 0 { d.ilvl } else { 65 }) <= 82)
                    .map(|d| d.weight.max(1))
                    .sum();
                if raw_p_tot >= 100 {
                    let blocked = HashSet::new();
                    let mut pool = fetch_side_pools(&live_db, slot, AffixSide::Prefix, 0, 82, 3, 3, &blocked);
                    let reg_before: u32 = pool.prefix.iter().map(|t| t.weight).sum();
                    append_desecrated_pool_entries(&live_db, slot, AffixSide::Prefix, 0, 82, 3, 3, &blocked, &mut pool);
                    let after: u32 = pool.prefix.iter().map(|t| t.weight).sum();
                    assert_eq!(
                        after - reg_before,
                        raw_p_tot,
                        "{slot}: desecrated_prefix weights must be exact scale=1.0 ({raw_p_tot}), got {}",
                        after - reg_before
                    );
                }

                // Property C: every named essence in slot_db resolves dynamically to a real currency name
                if let Some(first_e) = sdb.perfect_essence.iter().chain(sdb.essence.iter()).find(|e| !e.family.is_empty() && !e.name.is_empty()) {
                    assert!(
                        resolve_essence_currency_name(&live_db, slot, &first_e.family).is_some(),
                        "{slot}: dynamic essence resolution failed for family '{}'",
                        first_e.family
                    );
                }
            }
        }
    }

    #[test]
    fn missing_currency_prices_return_none_and_omit_cost_instead_of_zero() {
        let db = alias_test_db();
        let empty_prices = SolverPrices::empty(25.0, 250.0);

        // 1. Missing Greater Exalted Orb + Sinistral Exaltation returns Err with exact names (never 0.0!)
        let mech_exalt = CraftMechanic::Exalt {
            grade: CurrencyGrade::Greater,
            greater_exalt_omen: true,
        };
        assert_eq!(
            estimate_attempt_cost_div(&mech_exalt, "Boots (INT)", AffixSide::Prefix, &empty_prices),
            None
        );
        let missing = try_estimate_attempt_cost_div_with_db(
            Some(&db),
            &mech_exalt,
            "Boots (INT)",
            AffixSide::Prefix,
            &empty_prices,
        )
        .expect_err("missing currency prices must fail");
        assert!(missing.iter().any(|m| m == "Greater Exalted Orb"));
        assert!(missing.iter().any(|m| m == "Omen of Sinistral Exaltation"));
        assert!(missing.iter().any(|m| m == "Omen of Greater Exaltation"));

        // 2. Partial pricing (orb present, side omen missing) STILL returns None (never treats omen as free!)
        let partial_prices = SolverPrices::from_iter(25.0, 250.0, [("Greater Exalted Orb", 5.0)]);
        assert_eq!(
            estimate_attempt_cost_div(&mech_exalt, "Boots (INT)", AffixSide::Prefix, &partial_prices),
            None
        );
        // Same orb with AffixSide::Both and greater_exalt_omen=false needs only Greater Exalted Orb -> Ok!
        let simple_exalt = CraftMechanic::Exalt {
            grade: CurrencyGrade::Greater,
            greater_exalt_omen: false,
        };
        assert!(
            (estimate_attempt_cost_div(&simple_exalt, "Boots (INT)", AffixSide::Both, &partial_prices)
                .expect("orb priced")
                - 5.0 / 25.0)
                .abs()
                < 1e-9
        );

        // 3. compute_odds_with_prices omits expected_cost_div & ci_*_cost_div and populates warnings
        let mut req = OddsRequest::exalt("Boots (INT)", 82, AffixSide::Prefix, vec!["ms".into()]);
        req.mechanic = mech_exalt;
        let rep = compute_odds_with_prices(&db, &req, &empty_prices);
        assert!(rep.hit_prob > 0.0);
        assert!(rep.expected_attempts.is_some());
        assert_eq!(rep.expected_cost_div, None);
        assert_eq!(rep.ci_63_cost_div, None);
        assert_eq!(rep.ci_80_cost_div, None);
        assert_eq!(rep.ci_90_cost_div, None);
        assert!(!rep.missing_price_currencies.is_empty());
        assert!(
            rep.warnings
                .iter()
                .any(|w| w.contains("Missing currency price") && w.contains("not zero")),
            "expected missing price warning, got {:?}",
            rep.warnings
        );

        // 4. try_compute_odds_with_prices rejects missing currency prices cleanly
        let err = try_compute_odds_with_prices(&db, &req, &empty_prices)
            .expect_err("try_compute_odds_with_prices must reject missing currency prices");
        assert!(err.contains("Greater Exalted Orb"), "unexpected err: {err}");

        // 5. Explicit req.attempt_cost_div bypasses price lookup cleanly
        req.attempt_cost_div = Some(1.25);
        let rep_explicit = try_compute_odds_with_prices(&db, &req, &empty_prices)
            .expect("explicit cost_div succeeds even with empty prices");
        assert!((rep_explicit.attempt_cost_div - 1.25).abs() < 1e-9);
        assert!(rep_explicit.expected_cost_div.is_some());
        assert!(rep_explicit.missing_price_currencies.is_empty());
    }
}
