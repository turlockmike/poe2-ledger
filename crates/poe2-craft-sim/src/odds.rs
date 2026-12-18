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
    CAT_ARMOUR, CAT_JEWELLERY, slot_category, slot_key_to_id, slot_max_ps,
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
    /// Base Forgemark (`Scarlet Hide` / `Vermilion Gold` / `Crimson Iron`, `min_ilvl = 1`).
    ForgemarkBase,
    /// Explicit custom minimum modifier level floor.
    Custom(u8),
}

impl CurrencyGrade {
    /// PoE2 1.0 Minimum Modifier Level floor for this currency grade.
    pub const fn min_ilvl(self) -> u8 {
        match self {
            Self::Normal => 0,
            Self::ForgemarkBase => 1,
            Self::Greater => 35,
            Self::AncientBone => 40,
            Self::Perfect => 50,
            Self::Custom(lvl) => lvl,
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
    /// Bloodmark suffix pool gated by item level (`65` standard, `75` for Sevira).
    Bloodvial {
        total_candidates: usize,
        matching_candidates: usize,
        #[serde(default = "default_bloodvial_min_ilvl")]
        min_item_ilvl: u8,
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

/// Estimate per-attempt cost in Divine Orbs from canonical [`SolverPrices`].
pub fn estimate_attempt_cost_div(
    mechanic: &CraftMechanic,
    slot_key: &str,
    side: AffixSide,
    prices: &SolverPrices,
) -> f64 {
    let cpd = if prices.cpd.is_finite() && prices.cpd > 0.0 {
        prices.cpd
    } else {
        1.0
    };
    let ex_chaos = cpd / prices.ex_per_div.max(1.0);
    let slot_id = slot_key_to_id(slot_key);
    let cat = slot_category(slot_id);

    let chaos_cost = match mechanic {
        CraftMechanic::Exalt {
            grade,
            greater_exalt_omen,
        } => {
            let orb = match grade {
                CurrencyGrade::Normal | CurrencyGrade::ForgemarkBase => ex_chaos,
                CurrencyGrade::Greater | CurrencyGrade::AncientBone => prices.greater_exalt,
                CurrencyGrade::Perfect => prices.perfect_exalt,
                CurrencyGrade::Custom(lvl) if *lvl >= 50 => prices.perfect_exalt,
                CurrencyGrade::Custom(lvl) if *lvl >= 35 => prices.greater_exalt,
                CurrencyGrade::Custom(_) => ex_chaos,
            };
            let side_omen = match side {
                AffixSide::Prefix => prices.sinistral_exalt,
                AffixSide::Suffix => prices.dextral_exalt,
                AffixSide::Both => 0.0,
            };
            let greater_omen = if *greater_exalt_omen {
                prices.greater_exalt_omen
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
            let base_bone = match cat {
                CAT_ARMOUR => prices.rib,
                CAT_JEWELLERY => prices.collarbone,
                _ => prices.jawbone,
            };
            let bone = if *ancient_bone {
                base_bone * 4.0
            } else {
                base_bone
            };
            let side_omen = match side {
                AffixSide::Prefix => prices.sinistral_necro,
                AffixSide::Suffix => prices.dextral_necro,
                AffixSide::Both => 0.0,
            };
            bone + side_omen + (*echoes as f64) * prices.echoes
        }
        CraftMechanic::Forgemark { grade } => {
            let min_lvl = grade.min_ilvl();
            match cat {
                CAT_ARMOUR => {
                    if min_lvl >= 50 {
                        prices.hide_50
                    } else if min_lvl >= 35 {
                        prices.hide_35
                    } else {
                        prices.crimson_leather
                    }
                }
                CAT_JEWELLERY => {
                    if min_lvl >= 50 {
                        prices.eternal_gold
                    } else if min_lvl >= 35 {
                        prices.auric_gold
                    } else {
                        prices.crimson_silver
                    }
                }
                _ => {
                    if min_lvl >= 50 {
                        prices.sovereign_iron
                    } else if min_lvl >= 35 {
                        prices.sanguine_iron
                    } else {
                        prices.crimson_copper
                    }
                }
            }
        }
        CraftMechanic::Essence { guaranteed_family } => {
            let low = guaranteed_family.to_ascii_lowercase();
            if low.contains("horror") {
                prices.horror
            } else if low.contains("battle") {
                prices.pe_battle
            } else if low.contains("sorcery") {
                prices.pe_sorcery
            } else {
                prices.g_ess_haste
            }
        }
        CraftMechanic::Bloodvial { min_item_ilvl, .. } => {
            if *min_item_ilvl >= 75 {
                prices.sevira
            } else {
                match cat {
                    CAT_ARMOUR => prices.eldra,
                    CAT_JEWELLERY => prices.komaki,
                    _ => prices.rithva,
                }
            }
        }
    };

    (chaos_cost / cpd).max(0.0)
}

#[derive(Clone, Debug)]
pub(crate) struct TargetMatcher {
    families_lower: HashSet<String>,
    text_substrings_lower: Vec<String>,
    max_tier: Option<u8>,
}

impl TargetMatcher {
    pub(crate) fn new(
        target_families: &[String],
        target_text_contains: &[String],
        max_tier: Option<u8>,
    ) -> Self {
        let families_lower = target_families
            .iter()
            .map(|s| s.trim().to_ascii_lowercase())
            .filter(|s| !s.is_empty())
            .collect();
        let text_substrings_lower = target_text_contains
            .iter()
            .map(|s| s.trim().to_ascii_lowercase())
            .filter(|s| !s.is_empty())
            .collect();
        let norm_max_tier = max_tier.filter(|&t| t > 0);
        Self {
            families_lower,
            text_substrings_lower,
            max_tier: norm_max_tier,
        }
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.families_lower.is_empty() && self.text_substrings_lower.is_empty()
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
        if self.families_lower.contains(&fam_low) {
            return true;
        }
        if !self.text_substrings_lower.is_empty() {
            let text_low = tier.text.to_ascii_lowercase();
            let name_low = tier.name.to_ascii_lowercase();
            if self
                .text_substrings_lower
                .iter()
                .any(|needle| text_low.contains(needle) || name_low.contains(needle))
            {
                return true;
            }
        }
        false
    }

    pub(crate) fn matches_family_name(&self, family: &str) -> bool {
        if self.is_empty() {
            return false;
        }
        let low = family.trim().to_ascii_lowercase();
        if self.families_lower.contains(&low) {
            return true;
        }
        self.text_substrings_lower
            .iter()
            .any(|needle| low.contains(needle))
    }
}

/// Resolve user-supplied `blocked_groups` case-insensitively to canonical `Poe2Db` family keys.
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
            exact.insert(trimmed.to_string());
            lower.insert(trimmed.to_ascii_lowercase());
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
    let hit_prob = exact_desecrate_hit_prob(&totals, &hits, choices.max(1), echoes);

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
            let pool = fetch_side_pools(
                db,
                &req.slot_key,
                req.side,
                min_ilvl,
                req.ilvl,
                open_p,
                open_s,
                blocked,
            );
            eval_desecrate_pool(&pool, matcher, *choices, *echoes)
        }
        CraftMechanic::Forgemark { grade } => {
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
        } => {
            if req.ilvl < *min_item_ilvl || *total_candidates == 0 || *matching_candidates == 0 {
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
    compute_odds_inner(db, req, req.attempt_cost_div.unwrap_or(0.0).max(0.0))
}

/// Compute exact single-step crafting odds, deriving attempt cost in Divines from `prices`
/// whenever `req.attempt_cost_div` is `None`.
pub fn compute_odds_with_prices(
    db: &Poe2Db,
    req: &OddsRequest,
    prices: &SolverPrices,
) -> OddsReport {
    let cost_div = req
        .attempt_cost_div
        .unwrap_or_else(|| estimate_attempt_cost_div(&req.mechanic, &req.slot_key, req.side, prices))
        .max(0.0);
    compute_odds_inner(db, req, cost_div)
}

fn compute_odds_inner(db: &Poe2Db, req: &OddsRequest, attempt_cost_div: f64) -> OddsReport {
    let matcher = TargetMatcher::new(
        &req.target_families,
        &req.target_text_contains,
        req.max_tier,
    );
    let blocked = resolve_blocked_set(db, &req.slot_key, req.ilvl, &req.blocked_groups);
    let eval = evaluate_mechanic(db, req, &matcher, &blocked);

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
    let cost = if attempt_cost_div.is_finite() && attempt_cost_div >= 0.0 {
        attempt_cost_div
    } else {
        0.0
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
        attempt_cost_div: cost,
        expected_cost_div: ci.expected_attempts.map(|n| n * cost),
        ci_63_cost_div: ci.ci_63.map(|n| (n as f64) * cost),
        ci_80_cost_div: ci.ci_80.map(|n| (n as f64) * cost),
        ci_90_cost_div: ci.ci_90.map(|n| (n as f64) * cost),
        target_weight: eval.target_weight,
        total_weight: eval.total_weight,
        unknown_weights: eval.unknown_weights,
        matched_mods: eval.matched_mods,
        block_impact,
    }
}
