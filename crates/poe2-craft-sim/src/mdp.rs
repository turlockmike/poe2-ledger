//! Pure-Rust exact target-spec Bellman MDP crafting optimizer (`poe2-craft-sim`).
//!
//! Solves a finite-state single-craft target specification as an exact Stochastic Shortest Path
//! Markov Decision Process using **Howard Policy Iteration + iterative Tarjan SCC decomposition +
//! dense Gaussian elimination** ([`crate::markov::solve_linear_system`]), verified by an exact
//! post-solve Bellman optimality residual and deterministic seeded Monte Carlo rollouts.
//!
//! Every modifier pool, family exclusion (`shares_group`), currency legality gate, Well of Souls
//! reveal (`Draw::well`), Abyssal Lord Omen rule, Catalyst weight multiplier, Essence `Crafted`
//! 1/1 cap, and `Fracturing Orb` `>= 4` non-desecrated gate is derived strictly from
//! [`poe2_craft_solver::Poe2Db`] and [`poe2_craft_solver::SolverPrices`] with zero hardcoded
//! fallback prices or per-slot mod shortcuts.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque};
use std::fmt;
use std::rc::Rc;

use poe2_craft_solver::estimates::{
    BONE_PREFIX_CHANCE, BONE_SIDE, CATALYST_BASE_QUALITY, CATALYST_GAIN, CATALYST_WEIGHT,
    Estimate, HIDDEN_ORDINARY_WEIGHTS, HIDDEN_WEIGHT, SIDE_BY_WEIGHT, SIDE_SPLIT,
    catalyst_weight_multiplier, expected_catalysts_for_quality,
};
use poe2_craft_solver::orbs::ABYSSAL_LORD_OMENS;
use poe2_craft_solver::poe2db::{EssenceMod, Poe2Db, PooledTier, normalize_mod_template};
use poe2_craft_solver::solver::{CATALYST_SPECS, SolverPrices};
use poe2_craft_solver::state::{
    CAT_ARMOUR, CAT_JEWEL, CAT_JEWELLERY, CAT_QUIVER, CAT_WEAPON, RARITY_MAGIC, RARITY_NORMAL,
    RARITY_RARE, SLOT_AMULET, SLOT_RING, slot_category, slot_key_to_id, slot_max_ps,
};
use poe2_craft_solver::{Draw, DrawMod, WELL_CHOICES, shares_group, with_rerolls};
use serde::{Deserialize, Serialize};

use crate::funnel::percentile_sorted;
use crate::markov::solve_linear_system;
use crate::odds::{AffixSide, CurrencyGrade, resolve_slot_key, resolve_target_alias_families};
use crate::rng::SimRng;

/// Default number of deterministic Monte Carlo rollouts run against the optimal policy.
pub const DEFAULT_MDP_ROLLOUTS: usize = 10_000;
/// Default deterministic PRNG seed for policy rollouts.
pub const DEFAULT_MDP_SEED: u64 = 42;
/// Maximum number of simultaneous target modifiers supported in the bitmask state space.
pub const MAX_MDP_TARGETS: usize = 6;
/// Safety step cap per Monte Carlo rollout.
pub const MAX_ROLLOUT_STEPS: usize = 2_000;
/// Maximum Howard policy-iteration sweeps before halting.
pub const MAX_POLICY_ITERS: usize = 64;

/// Default reachable state-space cap if `MdpSpec::max_states` is not overridden.
const DEFAULT_MAX_STATES: usize = 25_000;
/// Tolerance for policy improvement tie-breaking (prevents cycling on floating-point noise).
const POLICY_IMPROVE_TOL: f64 = 1e-11;
/// Tolerance for singular diagonal checks in singleton SCC solves.
const SINGLETON_DENOM_TOL: f64 = 1e-12;
/// Craft-vs-Buy toss-up band (`±5%`).
const TOSSUP_BAND_PCT: f64 = 5.0;
/// Default batch size used for batch profitability statistics in [`CraftVsBuySummary`].
pub const DEFAULT_PROFIT_BATCH_SIZE: usize = 10;
/// Number of deterministic bootstrap batch draws used to estimate `batch_prob_profitable`.
const BATCH_PROFIT_BOOTSTRAP_DRAWS: usize = 10_000;

/// Desecration state tag inside [`MdpState::desec_state`].
pub const DESEC_NONE: u8 = 0;
/// Desecrated non-target Prefix (legacy `1` is normalized to [`DESEC_JUNK_S`] when `junk_p == 0 && junk_s > 0`).
pub const DESEC_JUNK: u8 = 1;
pub const DESEC_HIT: u8 = 2;
/// Desecrated non-target Suffix.
pub const DESEC_JUNK_S: u8 = 3;

/// Fracture state tag inside [`MdpState::fractured`].
pub const FRAC_NONE: u8 = 0;
pub const FRAC_JUNK_P: u8 = 1;
pub const FRAC_JUNK_S: u8 = 2;
pub const FRAC_HIT: u8 = 3;
/// 2 fractured non-target Prefixes (unlocks 2-Fractured Prefix Essence Cycle).
pub const FRAC_2P_JUNK: u8 = 4;
/// 2 fractured non-target Suffixes (unlocks 2-Fractured Suffix Essence Cycle).
pub const FRAC_2S_JUNK: u8 = 5;
/// Fractured solely by `Essence of the Breach` (`{ Fractured, Crafted }`), blocking
/// `Fracturing Orb` while protecting only the Breach target modifier(s).
pub const FRAC_BREACH_ONLY: u8 = 6;

/// Errors returned when validating or solving an [`MdpSpec`].
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum MdpError {
    EmptyTargets,
    TooManyTargets { count: usize, max: usize },
    UnknownSlot(String),
    InvalidTarget { index: usize, reason: String },
    InvalidParameter { name: String, reason: String },
    TooManyTargetSlots { side: String, count: u8, max: u8 },
    StateSpaceExceeded { count: usize, max: usize },
    UnreachableGoal { reason: String },
    LinearSolveFailed(String),
}

impl fmt::Display for MdpError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::EmptyTargets => write!(f, "MDP target specification must define at least one target modifier"),
            Self::TooManyTargets { count, max } => {
                write!(f, "MDP supports at most {max} target modifiers, got {count}")
            }
            Self::UnknownSlot(msg) => write!(f, "{msg}"),
            Self::InvalidTarget { index, reason } => {
                write!(f, "invalid target #{index}: {reason}")
            }
            Self::InvalidParameter { name, reason } => {
                write!(f, "invalid parameter '{name}': {reason}")
            }
            Self::TooManyTargetSlots { side, count, max } => {
                write!(f, "requested {count} {side} targets, but slot supports at most {max}")
            }
            Self::StateSpaceExceeded { count, max } => {
                write!(f, "reachable MDP state space exceeded limit ({count} > {max})")
            }
            Self::UnreachableGoal { reason } => {
                write!(f, "goal state is unreachable from start state: {reason}")
            }
            Self::LinearSolveFailed(msg) => write!(f, "linear solve failed: {msg}"),
        }
    }
}

impl std::error::Error for MdpError {}

/// Starting rarity of the crafting base.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StartRarity {
    Normal,
    #[default]
    Magic,
    Rare,
}

impl StartRarity {
    #[inline]
    pub const fn as_u8(self) -> u8 {
        match self {
            Self::Normal => RARITY_NORMAL,
            Self::Magic => RARITY_MAGIC,
            Self::Rare => RARITY_RARE,
        }
    }
}

fn default_true() -> bool {
    true
}

fn default_ilvl() -> u8 {
    82
}

fn default_rollouts() -> usize {
    DEFAULT_MDP_ROLLOUTS
}

fn default_seed() -> u64 {
    DEFAULT_MDP_SEED
}

/// One target modifier requirement in an [`MdpSpec`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TargetModSpec {
    /// Human-readable display label (e.g. `"T1 Movement Speed"`).
    pub label: String,
    /// Affix side (`AffixSide::Prefix` or `AffixSide::Suffix`; `Both` is rejected).
    pub side: AffixSide,
    /// Accepted `poe2db_1_0.json` family names (case-insensitive, alias-expanded).
    pub families: Vec<String>,
    /// Maximum PoE2 tier rank (`Some(1)` = T1 only, `Some(2)` = T1–T2, `None`/`Some(0)` = any).
    #[serde(default, alias = "min_tier")]
    pub max_tier: Option<u8>,
    /// Whether Abyssal Desecration (Well of Souls) may satisfy this target.
    #[serde(default = "default_true")]
    pub allow_desecrated: bool,
    /// Whether Essences / Alloys may satisfy this target.
    #[serde(default = "default_true")]
    pub allow_essence: bool,
}

/// Base cost and brick-recovery economics (3-to-1 Reforging Bench + off-meta resale bailout).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct RecoveryConfig {
    /// Upfront cost of one crafting base in Divine Orbs.
    #[serde(default)]
    pub base_cost_div: f64,
    /// Enable PoE2 3-to-1 Reforging Bench recycling (effective replacement base cost `2/3`).
    #[serde(default)]
    pub recycle_3_to_1: bool,
    /// Corrupted bases/bricks cannot be placed into the Reforging Bench.
    #[serde(default)]
    pub corrupted: bool,
    /// Optional per-brick Reforging Bench friction/fee in Divine Orbs.
    #[serde(default)]
    pub reforge_fee_div: f64,
    /// Flat off-meta resale bailout value in Divine Orbs when restarting any brick.
    #[serde(default)]
    pub bailout_value_div: f64,
    /// Partial-hit resale values in Divine Orbs keyed by hit count (`1..=6`).
    #[serde(default)]
    pub partial_hit_resale_div: BTreeMap<u8, f64>,
}

impl RecoveryConfig {
    /// Partial-hit trade resale value in Divine Orbs for `hit_count` matched target mods.
    pub fn resale_for_hits(&self, hit_count: u8) -> f64 {
        self.partial_hit_resale_div
            .get(&hit_count)
            .copied()
            .filter(|v| v.is_finite() && *v > 0.0)
            .unwrap_or(0.0)
    }
}

/// Complete single-craft target specification solved by [`solve_mdp`].
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct MdpSpec {
    #[serde(default)]
    pub name: String,
    /// Canonical `poe2db_1_0.json` slot key (e.g. `"Ring"`, `"Boots (INT)"`, `"Amulet"`).
    pub slot_key: String,
    #[serde(default = "default_ilvl")]
    pub ilvl: u8,
    #[serde(default)]
    pub start_rarity: StartRarity,
    /// 0-based indices into `targets` already present on the purchased starting base.
    #[serde(default)]
    pub start_hits: Vec<usize>,
    #[serde(default)]
    pub start_junk_p: u8,
    #[serde(default)]
    pub start_junk_s: u8,
    /// Starting Desecration state (`0` = none, `1` = desecrated junk prefix, `2` = desecrated hit, `3` = desecrated junk suffix).
    #[serde(default)]
    pub start_desec_state: u8,
    /// Starting Fracture state (`0` = none, `1` = junk prefix, `2` = junk suffix, `3` = hit, `4` = 2 fractured prefixes, `5` = 2 fractured suffixes).
    #[serde(default)]
    pub start_fractured: u8,
    /// Whether the starting base already holds a `{ Crafted }` Essence/Alloy modifier (1/1 cap).
    #[serde(default)]
    pub start_crafted_used: bool,
    pub targets: Vec<TargetModSpec>,
    #[serde(default)]
    pub recovery: RecoveryConfig,
    /// Optional finished-item market purchase price in Divine Orbs for Craft-vs-Buy comparison.
    #[serde(default, alias = "buy_price_div")]
    pub market_price_div: Option<f64>,
    #[serde(default = "default_true")]
    pub allow_catalysts: bool,
    #[serde(default = "default_true")]
    pub allow_desecrate: bool,
    #[serde(default = "default_true")]
    pub allow_lord_omens: bool,
    #[serde(default = "default_true")]
    pub allow_annul: bool,
    #[serde(default = "default_true")]
    pub allow_chaos: bool,
    #[serde(default = "default_true")]
    pub allow_omen_of_light: bool,
    #[serde(default = "default_true")]
    pub allow_essences: bool,
    /// Opt-in `Fracturing Orb` (`>= 4` non-desecrated explicit modifiers required).
    #[serde(default)]
    pub allow_fracture: bool,
    /// When `true` and both sides are open, weight Prefix vs Suffix 50/50 instead of by weight.
    #[serde(default)]
    pub side_split: bool,
    #[serde(default = "default_rollouts")]
    pub rollouts: usize,
    #[serde(default = "default_seed")]
    pub seed: u64,
    /// Optional maximum reachable state count guard.
    #[serde(default)]
    pub max_states: Option<usize>,
    /// Optional explicit Prefix cap override (`0` = use `slot_max_ps(slot_id)`; e.g. `2` for `-1 Prefix Modifier allowed`).
    #[serde(default)]
    pub max_p_override: u8,
    /// Optional explicit Suffix cap override (`0` = use `slot_max_ps(slot_id)`; e.g. `2` for `-1 Suffix Modifier allowed`).
    #[serde(default)]
    pub max_s_override: u8,
}

/// Abstract finite MDP crafting state.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct MdpState {
    /// `0` = Normal, `1` = Magic, `2` = Rare.
    pub rarity: u8,
    /// Bitmask over `0..targets.len()` indicating which target modifiers are present.
    pub hit_mask: u8,
    /// Count of non-target prefixes on the item.
    pub junk_p: u8,
    /// Count of non-target suffixes on the item.
    pub junk_s: u8,
    /// `0` = no desecrated mod, `1` = desecrated junk prefix, `2` = desecrated target mod, `3` = desecrated junk suffix.
    pub desec_state: u8,
    /// `0` = unfractured, `1` = fractured junk prefix, `2` = fractured junk suffix, `3` = fractured target mod,
    /// `4` = 2 fractured junk prefixes, `5` = 2 fractured junk suffixes.
    pub fractured: u8,
    /// `true` once a `{ Crafted }` Essence/Alloy modifier consumes the 1/1 Crafted cap.
    pub crafted_used: bool,
    /// `true` when the `{ Crafted }` modifier is specifically the lone unfractured scrubber junk mod
    /// on a 2-Fractured same-side item (so full-side Desecration / Annul deterministically clears `crafted_used`).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub crafted_junk: bool,
}

/// Craft-vs-Buy economic recommendation band (`< -5%` Craft, `±5%` TossUp, `> +5%` Buy).
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CraftVsBuyVerdict {
    Craft,
    TossUp,
    Buy,
}

impl CraftVsBuyVerdict {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Craft => "CRAFT",
            Self::TossUp => "TOSS-UP",
            Self::Buy => "BUY",
        }
    }

    pub const fn profit_label(self) -> &'static str {
        match self {
            Self::Craft => "PROFITABLE (CRAFT)",
            Self::TossUp => "BREAK-EVEN (TOSS-UP)",
            Self::Buy => "NOT PROFITABLE (BUY)",
        }
    }
}

/// Craft-vs-Buy comparison against a known market listing price.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CraftVsBuySummary {
    pub market_price_div: f64,
    pub expected_craft_cost_div: f64,
    /// Positive when crafting is cheaper than buying (`market_price_div - expected_craft_cost_div`).
    pub savings_div: f64,
    /// Return on investment percentage (`savings_div / expected_craft_cost_div * 100`).
    #[serde(default)]
    pub roi_pct: f64,
    /// Percentage delta of craft cost relative to market price (`(craft - market) / market * 100`).
    pub delta_pct: f64,
    /// Fraction of Monte Carlo craft rollouts that finished strictly cheaper than `market_price_div` (`P(profit > 0)`).
    pub prob_cheaper_than_buy: f64,
    /// Batch size used for `batch_expected_profit_div` and `batch_prob_profitable` (default: 10).
    #[serde(default)]
    pub batch_size: usize,
    /// Expected profit across a `batch_size`-craft batch (`batch_size * savings_div`).
    #[serde(default)]
    pub batch_expected_profit_div: f64,
    /// Probability that a `batch_size`-craft batch finishes net-profitable (`sum(costs) < batch_size * market_price_div`).
    #[serde(default)]
    pub batch_prob_profitable: f64,
    pub verdict: CraftVsBuyVerdict,
}

/// One optimal decision row for a reachable non-goal state.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct MdpPolicyRow {
    pub state: MdpState,
    pub state_label: String,
    pub action: String,
    pub step_cost_div: f64,
    pub p_progress: f64,
    pub expected_remaining_div: f64,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub estimates: Vec<String>,
}

/// Complete exact Bellman MDP solution + Monte Carlo risk distribution.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct MdpSolution {
    pub name: String,
    pub slot_key: String,
    pub ilvl: u8,
    pub base_cost_div: f64,
    pub effective_restart_cost_div: f64,
    pub effective_bailout_div: f64,
    pub recycle_3_to_1: bool,
    pub corrupted: bool,
    pub start_state: MdpState,
    pub goal_mask: u8,
    pub expected_remaining_div: f64,
    pub expected_cost_div: f64,
    pub bellman_residual: f64,
    pub policy_iterations: usize,
    pub states_explored: usize,
    pub reachable_policy_states: usize,
    pub rollouts: usize,
    pub rollouts_completed: usize,
    pub seed: u64,
    pub mc_mean_div: f64,
    pub mc_std_div: f64,
    pub mc_p10_div: f64,
    pub mc_p50_div: f64,
    pub mc_p90_div: f64,
    pub mc_p95_div: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub craft_vs_buy: Option<CraftVsBuySummary>,
    pub policy: Vec<MdpPolicyRow>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub estimates: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub missing_prices: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub warnings: Vec<String>,
}

// =========================================================================
// Pure Recovery Helpers (Exact Port of poe2-craftsim/model.py)
// =========================================================================

/// Effective replacement base cost with PoE2 3-to-1 Reforging Bench recycling.
///
/// Uncorrupted bricked bases recycled 3-for-1 reduce amortized replacement cost to
/// `base_cost_div * (2/3) + reforge_fee_div`. Disabled when `!recycle_3_to_1 || corrupted`.
pub fn effective_restart_cost_with_3_to_1(
    base_cost_div: f64,
    recycle_3_to_1: bool,
    corrupted: bool,
    reforge_fee_div: f64,
) -> f64 {
    let cost = if base_cost_div.is_finite() && base_cost_div > 0.0 {
        base_cost_div
    } else {
        0.0
    };
    let fee = if reforge_fee_div.is_finite() && reforge_fee_div > 0.0 {
        reforge_fee_div
    } else {
        0.0
    };
    if !recycle_3_to_1 || corrupted {
        cost
    } else {
        cost * (2.0 / 3.0) + fee
    }
}

/// Per-brick salvage credit recovered from 3-to-1 Reforging Bench recycling:
/// `(base_cost_div / 3.0 - reforge_fee_div).max(0.0)` when uncorrupted & enabled, else `0.0`.
pub fn recycle_3_to_1_salvage_value(
    base_cost_div: f64,
    recycle_3_to_1: bool,
    corrupted: bool,
    reforge_fee_div: f64,
) -> f64 {
    let cost = if base_cost_div.is_finite() && base_cost_div > 0.0 {
        base_cost_div
    } else {
        0.0
    };
    let fee = if reforge_fee_div.is_finite() && reforge_fee_div > 0.0 {
        reforge_fee_div
    } else {
        0.0
    };
    if !recycle_3_to_1 || corrupted {
        0.0
    } else {
        (cost / 3.0 - fee).max(0.0)
    }
}

/// Optimal recovery value realized from an abandoned or bricked craft:
/// `max(max(bailout_value_div, partial_hit_resale_div), salvage)` (since an item can either be
/// sold on trade OR fed into the Reforging Bench, never both).
pub fn effective_bailout_value(
    base_cost_div: f64,
    bailout_value_div: f64,
    recycle_3_to_1: bool,
    corrupted: bool,
    reforge_fee_div: f64,
    partial_hit_resale_div: f64,
) -> f64 {
    let bv = if bailout_value_div.is_finite() && bailout_value_div > 0.0 {
        bailout_value_div
    } else {
        0.0
    };
    let phr = if partial_hit_resale_div.is_finite() && partial_hit_resale_div > 0.0 {
        partial_hit_resale_div
    } else {
        0.0
    };
    let resale = bv.max(phr);
    let salvage =
        recycle_3_to_1_salvage_value(base_cost_div, recycle_3_to_1, corrupted, reforge_fee_div);
    resale.max(salvage)
}

// =========================================================================
// Internal Compiled Problem & Data-Driven Action Builder
// =========================================================================

#[derive(Clone, Debug)]
struct CompiledTarget {
    label: String,
    side: AffixSide,
    /// Canonical lowercase families (after alias expansion) accepted by this target.
    families_lower: Vec<String>,
    /// Original / expanded family strings used to seed representative blocked sets.
    families_canonical: Vec<String>,
    /// Normalized stat templates (`normalize_mod_template(&tier.text)`) present in the slot's
    /// core pool for this target. When non-empty, `desecrated_only` tiers sharing the same GGG
    /// family name (e.g. `IncreaseSocketedGemLevel`: `+1 Minion Skills` vs `+1 Spell Skills` on
    /// Focus) only satisfy this target if their normalized stat template matches a core template.
    core_templates: HashSet<String>,
    max_tier: Option<u8>,
    allow_desecrated: bool,
    allow_essence: bool,
}

impl CompiledTarget {
    fn matches_family(&self, family: &str) -> bool {
        let low = family.trim().to_ascii_lowercase();
        self.families_lower.iter().any(|f| f == &low)
    }

    fn matches_tier(&self, tier: &PooledTier) -> bool {
        if let Some(limit) = self.max_tier
            && tier.tier > 0
            && tier.tier > limit
        {
            return false;
        }
        if !self.matches_family(&tier.family) {
            return false;
        }
        if tier.desecrated_only && !self.core_templates.is_empty() {
            let tmpl = normalize_mod_template(&tier.text);
            if !self.core_templates.contains(&tmpl) {
                return false;
            }
        }
        true
    }
}

#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
enum AddOutcome {
    Hit(usize),
    JunkPrefix,
    JunkSuffix,
}

#[derive(Clone, Debug)]
struct AddDist {
    outcomes: Vec<(AddOutcome, f64)>,
    estimates: Vec<&'static Estimate>,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
struct AddMemoKey {
    rarity: u8,
    hit_mask: u8,
    junk_p: u8,
    junk_s: u8,
    /// `0` = Both, `1` = Prefix, `2` = Suffix
    side_code: u8,
    min_ilvl: u8,
    cat_tag_bit: u16,
}

#[derive(Clone, Debug)]
struct RawAction {
    name: String,
    cost_div: f64,
    is_restart: bool,
    transitions: Vec<(MdpState, f64)>,
    estimates: Vec<&'static Estimate>,
}

#[derive(Clone, Debug)]
pub(crate) struct IndexedAction {
    name: String,
    cost_div: f64,
    is_restart: bool,
    transitions: Vec<(usize, f64)>,
    estimates: Vec<&'static Estimate>,
}

fn price_div_strict(
    prices: &SolverPrices,
    name: &str,
    missing: &mut BTreeSet<String>,
) -> Option<f64> {
    if name.eq_ignore_ascii_case("Exalted Orb") {
        if let Some(p) = prices.price_div(name) {
            return Some(p);
        }
        return Some(1.0 / prices.effective_epd());
    }
    if let Some(p) = prices.price_div(name) {
        Some(p)
    } else {
        missing.insert(name.to_string());
        None
    }
}

fn sum_prices_div_strict(
    prices: &SolverPrices,
    names: &[&str],
    missing: &mut BTreeSet<String>,
) -> Option<f64> {
    let mut total = 0.0_f64;
    let mut all_ok = true;
    for &nm in names {
        if let Some(p) = price_div_strict(prices, nm, missing) {
            total += p;
        } else {
            all_ok = false;
        }
    }
    all_ok.then_some(total)
}

fn merge_state_transitions(raw: Vec<(MdpState, f64)>) -> Vec<(MdpState, f64)> {
    let mut acc: BTreeMap<MdpState, f64> = BTreeMap::new();
    for (st, p) in raw {
        if p.is_finite() && p > 1e-15 {
            *acc.entry(st).or_insert(0.0) += p;
        }
    }
    let sum: f64 = acc.values().sum();
    if sum <= 0.0 {
        return Vec::new();
    }
    acc.into_iter()
        .map(|(st, p)| {
            let norm = if (sum - 1.0).abs() > 1e-14 && (sum - 1.0).abs() < 1e-6 {
                p / sum
            } else {
                p
            };
            (st, norm)
        })
        .collect()
}

fn dedup_estimates(ests: &[&'static Estimate]) -> Vec<&'static Estimate> {
    let mut out: Vec<&'static Estimate> = Vec::new();
    for &e in ests {
        if !out.iter().any(|existing| existing.name == e.name) {
            out.push(e);
        }
    }
    out
}

fn side_to_str(side: AffixSide) -> &'static str {
    match side {
        AffixSide::Prefix => "prefix",
        AffixSide::Suffix => "suffix",
        AffixSide::Both => "both",
    }
}

type CachedAlchemyTransitions = (Vec<(MdpState, f64)>, Vec<&'static Estimate>);

/// Memo key for Well of Souls reveal evaluations: `(hit_mask, junk_p, junk_s, side_bit,
/// bone_min_ilvl, lord_idx)` where `lord_idx == 0` is plain Desecration and `1..=3` index
/// `ABYSSAL_LORD_OMENS`.
type WellMemoKey = (u8, u8, u8, u8, u8, u8);

#[derive(Clone)]
struct CachedWellEval {
    lord_has_target: bool,
    ordinary_choices: usize,
    p_any_0: f64,
    shares: Vec<(usize, f64)>,
    share_sum: f64,
    estimates: Vec<&'static Estimate>,
}

struct FastOrdTier {
    weight: u32,
    catalyst_mask: u16,
    weight_known: bool,
    target_bits: u8,
}

struct FastOrdFamily {
    fam_id: usize,
    family: String,
    tiers: Vec<FastOrdTier>,
}

struct FastOrdPool {
    families: Vec<FastOrdFamily>,
    has_unknown: bool,
}

struct FastDesecTier {
    fam_id: usize,
    family: String,
    weight: u32,
    weight_known: bool,
    target_bits: u8,
}

struct FastDesecPool {
    tiers: Vec<FastDesecTier>,
    has_unknown: bool,
}

struct PrecompEssence {
    name: String,
    side: AffixSide,
    fam_id: usize,
    target_bits: u8,
    is_breach: bool,
}

fn median_positive_weight(known: impl Iterator<Item = u32>) -> Option<u32> {
    let mut vals: Vec<u32> = known.filter(|&w| w > 0).collect();
    vals.sort_unstable();
    vals.get(vals.len() / 2).copied()
}

struct CraftMdpBuilder<'a> {
    db: &'a Poe2Db,
    prices: &'a SolverPrices,
    spec: &'a MdpSpec,
    slot_key: String,
    slot_id: u8,
    slot_cat: u8,
    max_p: u8,
    max_s: u8,
    targets: Vec<CompiledTarget>,
    goal_mask: u8,
    start: MdpState,
    /// Deterministic candidate junk families (non-target) ordered by descending weight, then name.
    junk_candidates_p: Vec<String>,
    junk_candidates_s: Vec<String>,
    /// Precomputed catalyst tag bitmask per target index (derived purely from `Poe2Db` tags).
    target_cat_masks: Vec<u16>,
    /// Bitmask of targets exclusively produced by `Essence of the Breach` (`{ Fractured, Crafted }`),
    /// derived strictly from `slot_db`: once present, these hits are always fractured and hold `{ Crafted }`.
    breach_target_mask: u8,
    /// Interned family strings across pools, targets, and essences for O(1) blocked checks.
    fam_names: Vec<String>,
    fam_to_id: HashMap<String, usize>,
    /// Memoized per-family blocked bitvec keyed by `(hit_mask, junk_p, junk_s)`.
    blocked_fam_memo: HashMap<(u8, u8, u8), Rc<Vec<bool>>>,
    /// Lazily precomputed unfiltered ordinary pools keyed by `(side_bit, min_ilvl)`.
    ord_pool_cache: HashMap<(u8, u8), Rc<FastOrdPool>>,
    /// Lazily precomputed unfiltered desecrated-only pools keyed by `(side_bit, lord_idx)`.
    desec_pool_cache: HashMap<(u8, u8), Rc<FastDesecPool>>,
    /// Precomputed Magic-to-Rare essences (`slot_db.essence`) with resolved target bitmasks.
    magic_essences: Vec<PrecompEssence>,
    /// Precomputed Rare-to-Rare essences/alloys (`slot_db.perfect_essence`) with resolved target bitmasks.
    rare_essences: Vec<PrecompEssence>,
    /// Memoized add distributions keyed by `(rarity, hit_mask, junk_p, junk_s, side, min_ilvl, cat_tag_bit)`.
    add_memo: HashMap<AddMemoKey, AddDist>,
    /// Memoized Orb of Alchemy 2P+2S distributions keyed by post-wipe base `MdpState`.
    alchemy_memo: HashMap<MdpState, CachedAlchemyTransitions>,
    /// Memoized Well of Souls reveal evaluations keyed by `(hit_mask, junk_p, junk_s, side, min_ilvl, lord_idx)`.
    well_memo: HashMap<WellMemoKey, CachedWellEval>,
    /// All unpriced currencies skipped during action generation.
    missing_prices: BTreeSet<String>,
}

impl<'a> CraftMdpBuilder<'a> {
    fn new(
        db: &'a Poe2Db,
        spec: &'a MdpSpec,
        prices: &'a SolverPrices,
        extra_slot_keys: &[String],
    ) -> Result<Self, MdpError> {
        validate_spec_scalars(spec)?;

        let slot_key =
            crate::odds::resolve_slot_key_with_candidates(db, &spec.slot_key, extra_slot_keys)
                .map_err(MdpError::UnknownSlot)?;
        let slot_id = slot_key_to_id(&slot_key);
        let slot_cat = slot_category(slot_id);
        let (def_max_p, def_max_s) = slot_max_ps(slot_id);
        let max_p = if spec.max_p_override > 0 {
            spec.max_p_override.max(1)
        } else {
            def_max_p
        };
        let max_s = if spec.max_s_override > 0 {
            spec.max_s_override.max(1)
        } else {
            def_max_s
        };

        if spec.targets.is_empty() {
            return Err(MdpError::EmptyTargets);
        }
        if spec.targets.len() > MAX_MDP_TARGETS {
            return Err(MdpError::TooManyTargets {
                count: spec.targets.len(),
                max: MAX_MDP_TARGETS,
            });
        }

        let mut targets = Vec::with_capacity(spec.targets.len());
        let mut p_targets = 0u8;
        let mut s_targets = 0u8;

        for (idx, t) in spec.targets.iter().enumerate() {
            if t.side == AffixSide::Both {
                return Err(MdpError::InvalidTarget {
                    index: idx,
                    reason: "target side must be 'prefix' or 'suffix', not 'both'".to_string(),
                });
            }
            if t.max_tier == Some(0) {
                return Err(MdpError::InvalidTarget {
                    index: idx,
                    reason: "max_tier must be >= 1 when specified".to_string(),
                });
            }
            let mut families_lower = Vec::new();
            let mut families_canonical = Vec::new();
            for raw in &t.families {
                let trimmed = raw.trim();
                if trimmed.is_empty() {
                    continue;
                }
                let expanded = resolve_target_alias_families(trimmed);
                if !expanded.is_empty() {
                    for &ef in expanded {
                        let low = ef.to_ascii_lowercase();
                        if !families_lower.contains(&low) {
                            families_lower.push(low);
                            families_canonical.push(ef.to_string());
                        }
                    }
                } else {
                    let low = trimmed.to_ascii_lowercase();
                    if !families_lower.contains(&low) {
                        families_lower.push(low);
                        families_canonical.push(trimmed.to_string());
                    }
                }
            }
            if families_lower.is_empty() {
                return Err(MdpError::InvalidTarget {
                    index: idx,
                    reason: "target must specify at least one non-empty family".to_string(),
                });
            }
            if t.side == AffixSide::Prefix {
                p_targets += 1;
            } else {
                s_targets += 1;
            }
            targets.push(CompiledTarget {
                label: if t.label.trim().is_empty() {
                    families_canonical.join("|")
                } else {
                    t.label.trim().to_string()
                },
                side: t.side,
                families_lower,
                families_canonical,
                core_templates: HashSet::new(),
                max_tier: t.max_tier.filter(|&v| v > 0),
                allow_desecrated: t.allow_desecrated,
                allow_essence: t.allow_essence,
            });
        }

        if p_targets > max_p {
            return Err(MdpError::TooManyTargetSlots {
                side: "prefix".to_string(),
                count: p_targets,
                max: max_p,
            });
        }
        if s_targets > max_s {
            return Err(MdpError::TooManyTargetSlots {
                side: "suffix".to_string(),
                count: s_targets,
                max: max_s,
            });
        }

        let mut start_hit_mask = 0u8;
        for &idx in &spec.start_hits {
            if idx >= targets.len() {
                return Err(MdpError::InvalidParameter {
                    name: "start_hits".to_string(),
                    reason: format!("index {idx} out of bounds for {} targets", targets.len()),
                });
            }
            start_hit_mask |= 1u8 << idx;
        }
        let (start_hp, start_hs) = hit_counts_for(&targets, start_hit_mask);
        let (cap_p, cap_s) = match spec.start_rarity {
            StartRarity::Normal => (0u8, 0u8),
            StartRarity::Magic => (1u8.min(max_p), 1u8.min(max_s)),
            StartRarity::Rare => (max_p, max_s),
        };
        if start_hp + spec.start_junk_p > cap_p {
            return Err(MdpError::InvalidParameter {
                name: "start_junk_p".to_string(),
                reason: format!(
                    "starting prefixes ({start_hp} hits + {} junk) exceed cap {cap_p}",
                    spec.start_junk_p
                ),
            });
        }
        if start_hs + spec.start_junk_s > cap_s {
            return Err(MdpError::InvalidParameter {
                name: "start_junk_s".to_string(),
                reason: format!(
                    "starting suffixes ({start_hs} hits + {} junk) exceed cap {cap_s}",
                    spec.start_junk_s
                ),
            });
        }
        if spec.start_rarity == StartRarity::Normal {
            if spec.start_desec_state != DESEC_NONE {
                return Err(MdpError::InvalidParameter {
                    name: "start_desec_state".to_string(),
                    reason: "Normal (white) starting base cannot have a desecrated modifier"
                        .to_string(),
                });
            }
            if spec.start_fractured != FRAC_NONE {
                return Err(MdpError::InvalidParameter {
                    name: "start_fractured".to_string(),
                    reason: "Normal (white) starting base cannot have a fractured modifier"
                        .to_string(),
                });
            }
            if spec.start_crafted_used {
                return Err(MdpError::InvalidParameter {
                    name: "start_crafted_used".to_string(),
                    reason: "Normal (white) starting base cannot have a crafted modifier"
                        .to_string(),
                });
            }
        }
        if spec.start_desec_state > DESEC_JUNK_S {
            return Err(MdpError::InvalidParameter {
                name: "start_desec_state".to_string(),
                reason: "must be 0 (none), 1 (junk prefix), 2 (hit), or 3 (junk suffix)".to_string(),
            });
        }
        if spec.start_fractured > FRAC_BREACH_ONLY {
            return Err(MdpError::InvalidParameter {
                name: "start_fractured".to_string(),
                reason: "must be 0 (none), 1 (junk prefix), 2 (junk suffix), 3 (hit), 4 (2 fractured prefixes), 5 (2 fractured suffixes), or 6 (breach only)".to_string(),
            });
        }
        if spec.start_fractured == FRAC_BREACH_ONLY && spec.start_rarity != StartRarity::Rare {
            return Err(MdpError::InvalidParameter {
                name: "start_fractured".to_string(),
                reason: "start_fractured=6 (breach only) requires start_rarity=rare".to_string(),
            });
        }
        if spec.start_fractured == FRAC_2P_JUNK {
            if spec.start_rarity != StartRarity::Rare {
                return Err(MdpError::InvalidParameter {
                    name: "start_fractured".to_string(),
                    reason: "start_fractured=4 (2 fractured prefixes) requires start_rarity=rare".to_string(),
                });
            }
            if spec.start_junk_p < 2 {
                return Err(MdpError::InvalidParameter {
                    name: "start_junk_p".to_string(),
                    reason: "start_fractured=4 (2 fractured prefixes) requires start_junk_p >= 2".to_string(),
                });
            }
            let avail_p = max_p.saturating_sub(2);
            if p_targets > avail_p {
                return Err(MdpError::TooManyTargetSlots {
                    side: "prefix (with 2 fractured prefixes)".to_string(),
                    count: p_targets,
                    max: avail_p,
                });
            }
        }
        if spec.start_fractured == FRAC_2S_JUNK {
            if spec.start_rarity != StartRarity::Rare {
                return Err(MdpError::InvalidParameter {
                    name: "start_fractured".to_string(),
                    reason: "start_fractured=5 (2 fractured suffixes) requires start_rarity=rare".to_string(),
                });
            }
            if spec.start_junk_s < 2 {
                return Err(MdpError::InvalidParameter {
                    name: "start_junk_s".to_string(),
                    reason: "start_fractured=5 (2 fractured suffixes) requires start_junk_s >= 2".to_string(),
                });
            }
            let avail_s = max_s.saturating_sub(2);
            if s_targets > avail_s {
                return Err(MdpError::TooManyTargetSlots {
                    side: "suffix (with 2 fractured suffixes)".to_string(),
                    count: s_targets,
                    max: avail_s,
                });
            }
        }
        let norm_start_desec = if spec.start_desec_state == DESEC_JUNK
            && spec.start_junk_p == 0
            && spec.start_junk_s > 0
        {
            DESEC_JUNK_S
        } else {
            spec.start_desec_state
        };
        if norm_start_desec == DESEC_JUNK && spec.start_junk_p == 0 {
            return Err(MdpError::InvalidParameter {
                name: "start_desec_state".to_string(),
                reason: "desec_state=1 (junk) requires at least 1 starting junk mod".to_string(),
            });
        }
        if norm_start_desec == DESEC_JUNK_S && spec.start_junk_s == 0 {
            return Err(MdpError::InvalidParameter {
                name: "start_desec_state".to_string(),
                reason: "desec_state=3 (junk suffix) requires at least 1 starting suffix junk mod".to_string(),
            });
        }
        if norm_start_desec == DESEC_HIT && start_hit_mask == 0 {
            return Err(MdpError::InvalidParameter {
                name: "start_desec_state".to_string(),
                reason: "desec_state=2 (hit) requires at least 1 starting hit mod".to_string(),
            });
        }

        let all_target_fams: Vec<String> = targets
            .iter()
            .flat_map(|t| t.families_canonical.iter().cloned())
            .collect();
        let empty = HashSet::new();
        let (p_pool, _) = db.build_mod_pool(&slot_key, "prefix", 0, spec.ilvl, &empty);
        let (s_pool, _) = db.build_mod_pool(&slot_key, "suffix", 0, spec.ilvl, &empty);

        // Populate `core_templates` for each target from the slot's core pool so Desecrated-only
        // modifiers sharing a generic GGG family name (`IncreaseSocketedGemLevel`) but rolling a
        // DIFFERENT stat (`+1 Minion Skills` vs `+1 Spell Skills`) never falsely satisfy a core
        // target, while identical-stat Desecrated mods and Desecrated-only families remain allowed.
        for t in &mut targets {
            let pool = if t.side == AffixSide::Prefix {
                &p_pool
            } else {
                &s_pool
            };
            for tier in pool {
                if !tier.desecrated_only && t.matches_tier(tier) {
                    let tmpl = normalize_mod_template(&tier.text);
                    if !tmpl.is_empty() {
                        t.core_templates.insert(tmpl);
                    }
                }
            }
        }

        // Identify targets exclusively produced by `Essence of the Breach` (`{ Fractured, Crafted }`)
        // purely from `slot_db` (zero hardcoding): once present, these hits are always fractured and
        // hold the `{ Crafted }` tag, even when stacked alongside an existing fracture.
        let mut breach_target_mask = 0u8;
        if let Some(slot_db) = db.slot_db(&slot_key) {
            let p_desec = db.desecrated_only_pool(&slot_key, "prefix", None, spec.ilvl, &empty);
            let s_desec = db.desecrated_only_pool(&slot_key, "suffix", None, spec.ilvl, &empty);
            for (i, t) in targets.iter().enumerate() {
                if !t.allow_essence {
                    continue;
                }
                let matches_breach = slot_db.perfect_essence.iter().any(|ess| {
                    ess.name.eq_ignore_ascii_case("Essence of the Breach")
                        && essence_matches_target_in(db, &slot_key, ess, t)
                });
                if !matches_breach {
                    continue;
                }
                let pool = if t.side == AffixSide::Prefix {
                    &p_pool
                } else {
                    &s_pool
                };
                let dpool = if t.side == AffixSide::Prefix {
                    &p_desec
                } else {
                    &s_desec
                };
                let has_other_source = pool.iter().any(|tier| t.matches_tier(tier))
                    || dpool.iter().any(|tier| t.matches_tier(tier))
                    || slot_db
                        .essence
                        .iter()
                        .any(|ess| essence_matches_target_in(db, &slot_key, ess, t))
                    || slot_db.perfect_essence.iter().any(|ess| {
                        !ess.name.eq_ignore_ascii_case("Essence of the Breach")
                            && essence_matches_target_in(db, &slot_key, ess, t)
                    });
                if !has_other_source {
                    breach_target_mask |= 1u8 << i;
                }
            }
        }

        if spec.start_fractured == FRAC_BREACH_ONLY && (start_hit_mask & breach_target_mask) == 0 {
            return Err(MdpError::InvalidParameter {
                name: "start_fractured".to_string(),
                reason: "start_fractured=6 (breach only) requires a starting Breach-only target hit"
                    .to_string(),
            });
        }

        let mut start_fractured = spec.start_fractured;
        let mut start_crafted_used = spec.start_crafted_used;
        if (start_hit_mask & breach_target_mask) != 0 {
            start_crafted_used = true;
            if start_fractured == FRAC_NONE
                || (start_fractured == FRAC_HIT && (start_hit_mask & !breach_target_mask) == 0)
            {
                start_fractured = FRAC_BREACH_ONLY;
            }
        }

        let start = MdpState {
            rarity: spec.start_rarity.as_u8(),
            hit_mask: start_hit_mask,
            junk_p: spec.start_junk_p,
            junk_s: spec.start_junk_s,
            desec_state: norm_start_desec,
            fractured: start_fractured,
            crafted_used: start_crafted_used,
            crafted_junk: false,
        };

        let junk_candidates_p = ordered_junk_families(&p_pool, &all_target_fams);
        let junk_candidates_s = ordered_junk_families(&s_pool, &all_target_fams);

        let target_cat_masks: Vec<u16> = targets
            .iter()
            .map(|t| {
                let pool = if t.side == AffixSide::Prefix {
                    &p_pool
                } else {
                    &s_pool
                };
                let mut mask = 0u16;
                for tier in pool {
                    if t.matches_tier(tier) {
                        mask |= tier.catalyst_mask;
                    }
                }
                mask
            })
            .collect();

        let goal_mask = (1u8 << targets.len()) - 1;

        let mut fam_names: Vec<String> = Vec::with_capacity(64);
        let mut fam_to_id: HashMap<String, usize> = HashMap::with_capacity(64);
        let mut intern_fam = |fam: &str| -> usize {
            if let Some(&id) = fam_to_id.get(fam) {
                return id;
            }
            let id = fam_names.len();
            fam_names.push(fam.to_string());
            fam_to_id.insert(fam.to_string(), id);
            id
        };

        if let Some(slot_db) = db.slot_db(&slot_key) {
            for f in &slot_db.prefix {
                intern_fam(&f.family);
            }
            for f in &slot_db.suffix {
                intern_fam(&f.family);
            }
            for d in &slot_db.desecrated_prefix {
                intern_fam(&d.family);
            }
            for d in &slot_db.desecrated_suffix {
                intern_fam(&d.family);
            }
            for e in slot_db.essence.iter().chain(slot_db.perfect_essence.iter()) {
                intern_fam(&e.family);
            }
        }
        for t in &targets {
            for fc in &t.families_canonical {
                intern_fam(fc);
            }
        }

        let mut precomp_essences = |src: &[EssenceMod]| -> Vec<PrecompEssence> {
            let mut out = Vec::new();
            for ess in src {
                if ess.name.trim().is_empty()
                    || ess.name.eq_ignore_ascii_case("Essence of the Abyss")
                {
                    continue;
                }
                let ess_side = if ess.side.eq_ignore_ascii_case("prefix") {
                    AffixSide::Prefix
                } else if ess.side.eq_ignore_ascii_case("suffix") {
                    AffixSide::Suffix
                } else {
                    continue;
                };
                let mut target_bits = 0u8;
                for (i, t) in targets.iter().enumerate() {
                    if essence_matches_target_in(db, &slot_key, ess, t) {
                        target_bits |= 1u8 << i;
                    }
                }
                let fam_id = intern_fam(&ess.family);
                out.push(PrecompEssence {
                    name: ess.name.clone(),
                    side: ess_side,
                    fam_id,
                    target_bits,
                    is_breach: ess.name.eq_ignore_ascii_case("Essence of the Breach"),
                });
            }
            out
        };
        let (magic_essences, rare_essences) = if let Some(slot_db) = db.slot_db(&slot_key) {
            (
                precomp_essences(&slot_db.essence),
                precomp_essences(&slot_db.perfect_essence),
            )
        } else {
            (Vec::new(), Vec::new())
        };

        let mut builder = Self {
            db,
            prices,
            spec,
            slot_key,
            slot_id,
            slot_cat,
            max_p,
            max_s,
            targets,
            goal_mask,
            start,
            junk_candidates_p,
            junk_candidates_s,
            target_cat_masks,
            breach_target_mask,
            fam_names,
            fam_to_id,
            blocked_fam_memo: HashMap::new(),
            ord_pool_cache: HashMap::new(),
            desec_pool_cache: HashMap::new(),
            magic_essences,
            rare_essences,
            add_memo: HashMap::new(),
            alchemy_memo: HashMap::new(),
            well_memo: HashMap::new(),
            missing_prices: BTreeSet::new(),
        };
        // Seed `min_ilvl = 0` pools from the already-built `p_pool` / `s_pool` (0 redundant DB calls!).
        let p0_fast = builder.compile_ord_pool(AffixSide::Prefix, p_pool);
        let s0_fast = builder.compile_ord_pool(AffixSide::Suffix, s_pool);
        builder.ord_pool_cache.insert((0, 0), Rc::new(p0_fast));
        builder.ord_pool_cache.insert((1, 0), Rc::new(s0_fast));
        Ok(builder)
    }

    fn intern_fam(&mut self, fam: &str) -> usize {
        if let Some(&id) = self.fam_to_id.get(fam) {
            return id;
        }
        let id = self.fam_names.len();
        self.fam_names.push(fam.to_string());
        self.fam_to_id.insert(fam.to_string(), id);
        self.blocked_fam_memo.clear();
        id
    }

    fn blocked_fam_mask(&mut self, hit_mask: u8, junk_p: u8, junk_s: u8) -> Rc<Vec<bool>> {
        let key = (hit_mask, junk_p, junk_s);
        if let Some(hit) = self.blocked_fam_memo.get(&key) {
            return Rc::clone(hit);
        }
        let blocked = self.blocked_families(hit_mask, junk_p, junk_s);
        let mask: Vec<bool> = self
            .fam_names
            .iter()
            .map(|fam| blocked.iter().any(|b| shares_group(b, fam)))
            .collect();
        let rc = Rc::new(mask);
        self.blocked_fam_memo.insert(key, Rc::clone(&rc));
        rc
    }

    fn compile_ord_pool(&mut self, side: AffixSide, tiers: Vec<PooledTier>) -> FastOrdPool {
        let mut families: Vec<FastOrdFamily> = Vec::new();
        let mut has_unknown = false;
        for t in tiers {
            if !t.weight_known {
                has_unknown = true;
            }
            let fam_id = self.intern_fam(&t.family);
            let mut target_bits = 0u8;
            for (i, tgt) in self.targets.iter().enumerate() {
                if tgt.side == side && tgt.matches_tier(&t) {
                    target_bits |= 1u8 << i;
                }
            }
            let fast_t = FastOrdTier {
                weight: t.weight,
                catalyst_mask: t.catalyst_mask,
                weight_known: t.weight_known,
                target_bits,
            };
            if let Some(last) = families.last_mut()
                && last.fam_id == fam_id
            {
                last.tiers.push(fast_t);
            } else {
                families.push(FastOrdFamily {
                    fam_id,
                    family: t.family,
                    tiers: vec![fast_t],
                });
            }
        }
        FastOrdPool {
            families,
            has_unknown,
        }
    }

    fn get_ord_pool(&mut self, side: AffixSide, min_ilvl: u8) -> Rc<FastOrdPool> {
        let side_bit = u8::from(side == AffixSide::Suffix);
        let key = (side_bit, min_ilvl);
        if let Some(hit) = self.ord_pool_cache.get(&key) {
            return Rc::clone(hit);
        }
        let empty = HashSet::new();
        let (tiers, _) = self.db.build_mod_pool(
            &self.slot_key,
            side_to_str(side),
            min_ilvl,
            self.spec.ilvl,
            &empty,
        );
        let compiled = Rc::new(self.compile_ord_pool(side, tiers));
        self.ord_pool_cache.insert(key, Rc::clone(&compiled));
        compiled
    }

    fn get_desec_pool(&mut self, side: AffixSide, lord_idx: u8) -> Rc<FastDesecPool> {
        let side_bit = u8::from(side == AffixSide::Suffix);
        let key = (side_bit, lord_idx);
        if let Some(hit) = self.desec_pool_cache.get(&key) {
            return Rc::clone(hit);
        }
        let lord_name_opt = if lord_idx > 0 {
            ABYSSAL_LORD_OMENS.get((lord_idx - 1) as usize).map(|&(_, n)| n)
        } else {
            None
        };
        let empty = HashSet::new();
        let raw = self.db.desecrated_only_pool(
            &self.slot_key,
            side_to_str(side),
            lord_name_opt,
            self.spec.ilvl,
            &empty,
        );
        let mut tiers = Vec::with_capacity(raw.len());
        let mut has_unknown = false;
        for t in raw {
            if !t.weight_known {
                has_unknown = true;
            }
            let fam_id = self.intern_fam(&t.family);
            let mut target_bits = 0u8;
            for (i, tgt) in self.targets.iter().enumerate() {
                if tgt.side == side && tgt.matches_tier(&t) {
                    target_bits |= 1u8 << i;
                }
            }
            tiers.push(FastDesecTier {
                fam_id,
                family: t.family,
                weight: t.weight,
                weight_known: t.weight_known,
                target_bits,
            });
        }
        let compiled = Rc::new(FastDesecPool { tiers, has_unknown });
        self.desec_pool_cache.insert(key, Rc::clone(&compiled));
        compiled
    }

    fn hit_counts(&self, hit_mask: u8) -> (u8, u8) {
        hit_counts_for(&self.targets, hit_mask)
    }

    fn open_slots_rare(&self, st: MdpState) -> (u8, u8) {
        let (hp, hs) = self.hit_counts(st.hit_mask);
        (
            self.max_p.saturating_sub(hp + st.junk_p),
            self.max_s.saturating_sub(hs + st.junk_s),
        )
    }

    fn describe_state(&self, st: MdpState) -> String {
        let rarity_lbl = match st.rarity {
            RARITY_NORMAL => "Normal",
            RARITY_MAGIC => "Magic",
            _ => "Rare",
        };
        let mut hits = Vec::new();
        for (i, t) in self.targets.iter().enumerate() {
            if st.hit_mask & (1u8 << i) != 0 {
                hits.push(t.label.as_str());
            }
        }
        let hits_lbl = if hits.is_empty() {
            "0 hits".to_string()
        } else {
            hits.join(" + ")
        };
        let junk_lbl = if st.junk_p == 0 && st.junk_s == 0 {
            "clean".to_string()
        } else {
            format!("junk {}P/{}S", st.junk_p, st.junk_s)
        };
        let mut tags = String::new();
        match st.desec_state {
            DESEC_JUNK => tags.push_str(" [desec:junkP]"),
            DESEC_JUNK_S => tags.push_str(" [desec:junkS]"),
            DESEC_HIT => tags.push_str(" [desec:hit]"),
            _ => {}
        }
        match st.fractured {
            FRAC_JUNK_P => tags.push_str(" [frac:junkP]"),
            FRAC_JUNK_S => tags.push_str(" [frac:junkS]"),
            FRAC_HIT => tags.push_str(" [frac:hit]"),
            FRAC_2P_JUNK => tags.push_str(" [frac:2P]"),
            FRAC_2S_JUNK => tags.push_str(" [frac:2S]"),
            FRAC_BREACH_ONLY => tags.push_str(" [frac:breach]"),
            _ => {}
        }
        if st.crafted_used {
            tags.push_str(" [crafted]");
        }
        format!("{rarity_lbl} | {hits_lbl} | {junk_lbl}{tags}")
    }

    /// Deterministically build the representative set of blocked mod families for `(hit_mask, jp, js)`.
    fn blocked_families(&self, hit_mask: u8, junk_p: u8, junk_s: u8) -> HashSet<String> {
        fn push_if_disjoint(blocked_list: &mut Vec<String>, fam: &str) -> bool {
            if blocked_list.iter().any(|b| shares_group(b, fam)) {
                false
            } else {
                blocked_list.push(fam.to_string());
                true
            }
        }

        let mut blocked_list: Vec<String> = Vec::new();

        // 1. Representative family for each hit target (choosing distinct non-conflicting family
        //    when multiple targets share an OR-family list such as 2 Elemental Resistances).
        for (i, t) in self.targets.iter().enumerate() {
            if hit_mask & (1u8 << i) == 0 {
                continue;
            }
            let mut picked = false;
            for cand in &t.families_canonical {
                if push_if_disjoint(&mut blocked_list, cand) {
                    picked = true;
                    break;
                }
            }
            if !picked && let Some(first) = t.families_canonical.first() {
                blocked_list.push(first.clone());
            }
        }

        // 2. Deterministic representative non-target junk families on each side.
        for (candidates, count) in [
            (&self.junk_candidates_p, junk_p),
            (&self.junk_candidates_s, junk_s),
        ] {
            let mut added = 0u8;
            for fam in candidates {
                if added >= count {
                    break;
                }
                if push_if_disjoint(&mut blocked_list, fam) {
                    added += 1;
                }
            }
        }

        blocked_list.into_iter().collect()
    }

    fn restart_action(&self, st: MdpState) -> RawAction {
        let rec = &self.spec.recovery;
        let hits = st.hit_mask.count_ones() as u8;
        // PoE2 1.0 Reforging Bench 3-to-1 preserves item rarity (3 Normal -> 1 Normal,
        // 3 Magic -> 1 Magic, 3 Rare -> 1 Rare — never Rare -> Normal). Only apply 3-to-1
        // recycling when the brick's rarity matches `self.start.rarity`.
        let can_recycle_3to1 =
            rec.recycle_3_to_1 && !rec.corrupted && st.rarity == self.start.rarity;
        let resale_here = rec.resale_for_hits(hits);
        let resale = rec.bailout_value_div.max(resale_here);
        let recovered = effective_bailout_value(
            rec.base_cost_div,
            rec.bailout_value_div,
            can_recycle_3to1,
            rec.corrupted,
            rec.reforge_fee_div,
            resale_here,
        );
        let cost = if resale <= 0.0 {
            effective_restart_cost_with_3_to_1(
                rec.base_cost_div,
                can_recycle_3to1,
                rec.corrupted,
                rec.reforge_fee_div,
            )
        } else {
            rec.base_cost_div - recovered
        };
        let label = if recovered <= 0.0 {
            "Restart (buy new base)"
        } else if resale > 0.0 && resale >= recovered - 1e-12 {
            "Restart (sell partial-hit bailout)"
        } else {
            "Restart (3-to-1 reforge base)"
        };
        RawAction {
            name: label.to_string(),
            cost_div: cost,
            is_restart: true,
            transitions: vec![(self.start, 1.0)],
            estimates: Vec::new(),
        }
    }

    fn typical_restart_cost(&self) -> f64 {
        let rec = &self.spec.recovery;
        if rec.bailout_value_div <= 0.0 {
            effective_restart_cost_with_3_to_1(
                rec.base_cost_div,
                rec.recycle_3_to_1,
                rec.corrupted,
                rec.reforge_fee_div,
            )
        } else {
            let recovered = effective_bailout_value(
                rec.base_cost_div,
                rec.bailout_value_div,
                rec.recycle_3_to_1,
                rec.corrupted,
                rec.reforge_fee_div,
                0.0,
            );
            (rec.base_cost_div - recovered).max(0.0)
        }
    }

    /// Compute (and memoize) the exact probability distribution for adding 1 ordinary mod.
    #[allow(clippy::too_many_arguments)]
    fn add_distribution(
        &mut self,
        new_rarity: u8,
        hit_mask: u8,
        junk_p: u8,
        junk_s: u8,
        side: AffixSide,
        min_ilvl: u8,
        cat_tag_bit: u16,
    ) -> AddDist {
        let side_code = match side {
            AffixSide::Both => 0,
            AffixSide::Prefix => 1,
            AffixSide::Suffix => 2,
        };
        let key = AddMemoKey {
            rarity: new_rarity,
            hit_mask,
            junk_p,
            junk_s,
            side_code,
            min_ilvl,
            cat_tag_bit,
        };
        if let Some(cached) = self.add_memo.get(&key) {
            return cached.clone();
        }

        let (hp, hs) = self.hit_counts(hit_mask);
        let (cap_p, cap_s) = if new_rarity == RARITY_MAGIC {
            (1u8.min(self.max_p), 1u8.min(self.max_s))
        } else {
            (self.max_p, self.max_s)
        };
        let open_p = cap_p.saturating_sub(hp + junk_p);
        let open_s = cap_s.saturating_sub(hs + junk_s);

        let want_p = matches!(side, AffixSide::Prefix | AffixSide::Both) && open_p > 0;
        let want_s = matches!(side, AffixSide::Suffix | AffixSide::Both) && open_s > 0;

        let p_pool_opt = want_p.then(|| self.get_ord_pool(AffixSide::Prefix, min_ilvl));
        let s_pool_opt = want_s.then(|| self.get_ord_pool(AffixSide::Suffix, min_ilvl));
        let blocked_mask = self.blocked_fam_mask(hit_mask, junk_p, junk_s);

        let cat_mult = if cat_tag_bit != 0 {
            catalyst_weight_multiplier(CATALYST_BASE_QUALITY)
        } else {
            1.0
        };

        let compute_side_prior = |pool: &FastOrdPool| -> u32 {
            if !pool.has_unknown {
                return 0;
            }
            median_positive_weight(
                pool.families
                    .iter()
                    .filter(|f| !blocked_mask[f.fam_id])
                    .flat_map(|f| f.tiers.iter())
                    .filter(|t| t.weight_known)
                    .map(|t| t.weight),
            )
            .unwrap_or(1000)
        };
        let p_prior = p_pool_opt.as_deref().map_or(0, compute_side_prior);
        let s_prior = s_pool_opt.as_deref().map_or(0, compute_side_prior);

        let side_weight_and_unk = |pool_opt: Option<&FastOrdPool>, prior: u32| -> (f64, usize) {
            let Some(pool) = pool_opt else {
                return (0.0, 0);
            };
            let mut sum = 0.0_f64;
            let mut unk = 0usize;
            for fam in &pool.families {
                if blocked_mask[fam.fam_id] {
                    continue;
                }
                for t in &fam.tiers {
                    let raw_w = if t.weight_known {
                        t.weight
                    } else {
                        unk += 1;
                        prior
                    };
                    let base = f64::from(raw_w);
                    sum += if cat_tag_bit != 0 && (t.catalyst_mask & cat_tag_bit) != 0 {
                        base * cat_mult
                    } else {
                        base
                    };
                }
            }
            (sum, unk)
        };

        let (wp, unk_p) = side_weight_and_unk(p_pool_opt.as_deref(), p_prior);
        let (ws, unk_s) = side_weight_and_unk(s_pool_opt.as_deref(), s_prior);

        let mut estimates: Vec<&'static Estimate> = Vec::new();
        if wp > 0.0 && ws > 0.0 {
            estimates.push(if self.spec.side_split {
                &SIDE_SPLIT
            } else {
                &SIDE_BY_WEIGHT
            });
        }
        if unk_p + unk_s > 0 {
            estimates.push(&HIDDEN_ORDINARY_WEIGHTS);
        }
        if cat_tag_bit != 0 {
            estimates.push(&CATALYST_WEIGHT);
            estimates.push(&CATALYST_GAIN);
        }

        let mut hit_probs = [0.0_f64; MAX_MDP_TARGETS];
        let mut jp_prob = 0.0_f64;
        let mut js_prob = 0.0_f64;
        let both_active = wp > 0.0 && ws > 0.0;
        let total_w = wp + ws;
        let unfilled_mask = !hit_mask;

        for (side_kind, pool_opt, side_w, prior) in [
            (AffixSide::Prefix, p_pool_opt.as_deref(), wp, p_prior),
            (AffixSide::Suffix, s_pool_opt.as_deref(), ws, s_prior),
        ] {
            let Some(pool) = pool_opt else {
                continue;
            };
            if side_w <= 0.0 {
                continue;
            }
            let side_scale = if both_active {
                if self.spec.side_split {
                    0.5 / side_w
                } else {
                    1.0 / total_w
                }
            } else {
                1.0 / side_w
            };
            for fam in &pool.families {
                if blocked_mask[fam.fam_id] {
                    continue;
                }
                for t in &fam.tiers {
                    let raw_w = if t.weight_known { t.weight } else { prior };
                    if raw_w == 0 {
                        continue;
                    }
                    let base = f64::from(raw_w);
                    let w = if cat_tag_bit != 0 && (t.catalyst_mask & cat_tag_bit) != 0 {
                        base * cat_mult
                    } else {
                        base
                    };
                    let p = w * side_scale;
                    let avail = t.target_bits & unfilled_mask;
                    if avail != 0 {
                        hit_probs[avail.trailing_zeros() as usize] += p;
                    } else if side_kind == AffixSide::Prefix {
                        jp_prob += p;
                    } else {
                        js_prob += p;
                    }
                }
            }
        }

        let mut outcomes: Vec<(AddOutcome, f64)> = Vec::with_capacity(self.targets.len() + 2);
        for (i, &p) in hit_probs.iter().take(self.targets.len()).enumerate() {
            if p.is_finite() && p > 1e-15 {
                outcomes.push((AddOutcome::Hit(i), p));
            }
        }
        if jp_prob.is_finite() && jp_prob > 1e-15 {
            outcomes.push((AddOutcome::JunkPrefix, jp_prob));
        }
        if js_prob.is_finite() && js_prob > 1e-15 {
            outcomes.push((AddOutcome::JunkSuffix, js_prob));
        }

        let dist = AddDist {
            outcomes,
            estimates,
        };
        self.add_memo.insert(key, dist.clone());
        dist
    }

    fn add_dist_to_action(
        &self,
        name: String,
        cost_div: f64,
        dist: AddDist,
        st: MdpState,
        new_rarity: u8,
    ) -> Option<RawAction> {
        if dist.outcomes.is_empty() {
            return None;
        }
        let mut raw = Vec::with_capacity(dist.outcomes.len());
        for (out, p) in dist.outcomes {
            let nxt = match out {
                AddOutcome::Hit(i) => MdpState {
                    rarity: new_rarity,
                    hit_mask: st.hit_mask | (1u8 << i),
                    ..st
                },
                AddOutcome::JunkPrefix => MdpState {
                    rarity: new_rarity,
                    junk_p: st.junk_p + 1,
                    ..st
                },
                AddOutcome::JunkSuffix => MdpState {
                    rarity: new_rarity,
                    junk_s: st.junk_s + 1,
                    ..st
                },
            };
            raw.push((nxt, p));
        }
        let transitions = merge_state_transitions(raw);
        if transitions.is_empty() {
            return None;
        }
        Some(RawAction {
            name,
            cost_div,
            is_restart: false,
            transitions,
            estimates: dedup_estimates(&dist.estimates),
        })
    }

    fn has_missing_on(&self, hit_mask: u8, side: AffixSide) -> bool {
        self.targets
            .iter()
            .enumerate()
            .any(|(i, t)| (hit_mask & (1u8 << i)) == 0 && t.side == side)
    }

    fn actions_for(&mut self, st: MdpState) -> Vec<RawAction> {
        if st.hit_mask == self.goal_mask {
            return Vec::new();
        }
        let mut acts = Vec::new();
        if st != self.start {
            acts.push(self.restart_action(st));
        }
        if st.rarity == RARITY_NORMAL {
            self.push_transmute_actions(st, &mut acts);
            self.push_alchemy_actions(st, &mut acts);
        } else if st.rarity == RARITY_MAGIC {
            self.push_augment_actions(st, &mut acts);
            self.push_regal_actions(st, &mut acts);
            self.push_magic_essence_actions(st, &mut acts);
            self.push_annul_actions(st, &mut acts);
            self.push_alchemy_actions(st, &mut acts);
        } else {
            self.push_exalt_actions(st, &mut acts);
            self.push_rare_essence_actions(st, &mut acts);
            self.push_desecrate_actions(st, &mut acts);
            self.push_omen_of_light_actions(st, &mut acts);
            self.push_annul_actions(st, &mut acts);
            self.push_chaos_actions(st, &mut acts);
            self.push_fracture_actions(st, &mut acts);
        }
        acts
    }

    fn push_transmute_actions(&mut self, st: MdpState, out: &mut Vec<RawAction>) {
        let (hp, hs) = self.hit_counts(st.hit_mask);
        if hp + hs + st.junk_p + st.junk_s > 0 {
            return;
        }
        for (orb, min_ilvl) in [
            ("Orb of Transmutation", 0u8),
            ("Greater Orb of Transmutation", 44u8),
            ("Perfect Orb of Transmutation", 70u8),
        ] {
            let Some(cost) = price_div_strict(self.prices, orb, &mut self.missing_prices) else {
                continue;
            };
            let dist = self.add_distribution(
                RARITY_MAGIC,
                st.hit_mask,
                st.junk_p,
                st.junk_s,
                AffixSide::Both,
                min_ilvl,
                0,
            );
            if let Some(act) =
                self.add_dist_to_action(orb.to_string(), cost, dist, st, RARITY_MAGIC)
            {
                out.push(act);
            }
        }
    }

    /// Patch 0.5/1.0 `Orb of Alchemy`: upgrades a Normal or Magic item into a 4-mod Rare
    /// (`2P + 2S`, clamped to slot caps), wiping unfractured mods while keeping any fractured mod.
    fn push_alchemy_actions(&mut self, st: MdpState, out: &mut Vec<RawAction>) {
        let Some(cost) =
            price_div_strict(self.prices, "Orb of Alchemy", &mut self.missing_prices)
        else {
            return;
        };

        let base_st = match st.fractured {
            FRAC_JUNK_P => MdpState {
                rarity: RARITY_RARE,
                hit_mask: 0,
                junk_p: 1,
                junk_s: 0,
                desec_state: DESEC_NONE,
                fractured: FRAC_JUNK_P,
                crafted_used: false,
                crafted_junk: false,
            },
            FRAC_JUNK_S => MdpState {
                rarity: RARITY_RARE,
                hit_mask: 0,
                junk_p: 0,
                junk_s: 1,
                desec_state: DESEC_NONE,
                fractured: FRAC_JUNK_S,
                crafted_used: false,
                crafted_junk: false,
            },
            FRAC_HIT => {
                let frac_mask = (0..self.targets.len())
                    .find(|&i| (st.hit_mask & (1u8 << i)) != 0)
                    .map_or(0u8, |i| 1u8 << i);
                MdpState {
                    rarity: RARITY_RARE,
                    hit_mask: frac_mask,
                    junk_p: 0,
                    junk_s: 0,
                    desec_state: DESEC_NONE,
                    fractured: if frac_mask != 0 { FRAC_HIT } else { FRAC_NONE },
                    crafted_used: false,
                    crafted_junk: false,
                }
            }
            _ => MdpState {
                rarity: RARITY_RARE,
                hit_mask: 0,
                junk_p: 0,
                junk_s: 0,
                desec_state: DESEC_NONE,
                fractured: FRAC_NONE,
                crafted_used: false,
                crafted_junk: false,
            },
        };

        if let Some((transitions, estimates)) = self.alchemy_memo.get(&base_st) {
            if !transitions.is_empty() {
                out.push(RawAction {
                    name: "Orb of Alchemy".to_string(),
                    cost_div: cost,
                    is_restart: false,
                    transitions: transitions.clone(),
                    estimates: estimates.clone(),
                });
            }
            return;
        }

        let (base_hp, base_hs) = self.hit_counts(base_st.hit_mask);
        let target_p = 2u8.min(self.max_p);
        let target_s = 2u8.min(self.max_s);
        let draws_p = target_p.saturating_sub(base_hp + base_st.junk_p);
        let draws_s = target_s.saturating_sub(base_hs + base_st.junk_s);

        let mut cur: BTreeMap<MdpState, f64> = BTreeMap::new();
        cur.insert(base_st, 1.0);
        let mut ests: Vec<&'static Estimate> = Vec::new();

        for (side, count) in [(AffixSide::Prefix, draws_p), (AffixSide::Suffix, draws_s)] {
            for _ in 0..count {
                let mut next_map: BTreeMap<MdpState, f64> = BTreeMap::new();
                for (cur_st, p_cur) in cur {
                    if p_cur <= 1e-15 {
                        continue;
                    }
                    let dist = self.add_distribution(
                        RARITY_RARE,
                        cur_st.hit_mask,
                        cur_st.junk_p,
                        cur_st.junk_s,
                        side,
                        0,
                        0,
                    );
                    if dist.outcomes.is_empty() {
                        *next_map.entry(cur_st).or_insert(0.0) += p_cur;
                        continue;
                    }
                    ests.extend(dist.estimates.iter().copied());
                    for (out_kind, p_add) in dist.outcomes {
                        let nxt = match out_kind {
                            AddOutcome::Hit(i) => MdpState {
                                hit_mask: cur_st.hit_mask | (1u8 << i),
                                ..cur_st
                            },
                            AddOutcome::JunkPrefix => MdpState {
                                junk_p: cur_st.junk_p + 1,
                                ..cur_st
                            },
                            AddOutcome::JunkSuffix => MdpState {
                                junk_s: cur_st.junk_s + 1,
                                ..cur_st
                            },
                        };
                        *next_map.entry(nxt).or_insert(0.0) += p_cur * p_add;
                    }
                }
                cur = next_map;
            }
        }

        let transitions = merge_state_transitions(cur.into_iter().collect());
        let estimates = dedup_estimates(&ests);
        self.alchemy_memo
            .insert(base_st, (transitions.clone(), estimates.clone()));
        if !transitions.is_empty() {
            out.push(RawAction {
                name: "Orb of Alchemy".to_string(),
                cost_div: cost,
                is_restart: false,
                transitions,
                estimates,
            });
        }
    }

    fn push_augment_actions(&mut self, st: MdpState, out: &mut Vec<RawAction>) {
        let (hp, hs) = self.hit_counts(st.hit_mask);
        if hp + hs + st.junk_p + st.junk_s >= 2 {
            return;
        }
        for (orb, min_ilvl) in [
            ("Orb of Augmentation", 0u8),
            ("Greater Orb of Augmentation", 44u8),
            ("Perfect Orb of Augmentation", 70u8),
        ] {
            let Some(cost) = price_div_strict(self.prices, orb, &mut self.missing_prices) else {
                continue;
            };
            let dist = self.add_distribution(
                RARITY_MAGIC,
                st.hit_mask,
                st.junk_p,
                st.junk_s,
                AffixSide::Both,
                min_ilvl,
                0,
            );
            if let Some(act) =
                self.add_dist_to_action(orb.to_string(), cost, dist, st, RARITY_MAGIC)
            {
                out.push(act);
            }
        }
    }

    fn push_regal_actions(&mut self, st: MdpState, out: &mut Vec<RawAction>) {
        let (open_p, open_s) = self.open_slots_rare(st);
        if open_p == 0 && open_s == 0 {
            return;
        }
        let mut side_opts: Vec<(AffixSide, Option<&'static str>, &'static str)> =
            vec![(AffixSide::Both, None, "")];
        if open_p > 0 && open_s > 0 {
            if self.has_missing_on(st.hit_mask, AffixSide::Prefix) {
                side_opts.push((
                    AffixSide::Prefix,
                    Some("Omen of Sinistral Coronation"),
                    " + Sinistral Coronation",
                ));
            }
            if self.has_missing_on(st.hit_mask, AffixSide::Suffix) {
                side_opts.push((
                    AffixSide::Suffix,
                    Some("Omen of Dextral Coronation"),
                    " + Dextral Coronation",
                ));
            }
        }

        for (orb, min_ilvl) in [
            ("Regal Orb", 0u8),
            ("Greater Regal Orb", 35u8),
            ("Perfect Regal Orb", 50u8),
        ] {
            for &(side, omen_opt, lbl_suffix) in &side_opts {
                let cost = match omen_opt {
                    Some(omen) => sum_prices_div_strict(
                        self.prices,
                        &[orb, omen],
                        &mut self.missing_prices,
                    ),
                    None => price_div_strict(self.prices, orb, &mut self.missing_prices),
                };
                let Some(cost) = cost else { continue };
                let dist = self.add_distribution(
                    RARITY_RARE,
                    st.hit_mask,
                    st.junk_p,
                    st.junk_s,
                    side,
                    min_ilvl,
                    0,
                );
                if let Some(act) = self.add_dist_to_action(
                    format!("{orb}{lbl_suffix}"),
                    cost,
                    dist,
                    st,
                    RARITY_RARE,
                ) {
                    out.push(act);
                }
            }
        }
    }

    fn push_magic_essence_actions(&mut self, st: MdpState, out: &mut Vec<RawAction>) {
        if !self.spec.allow_essences || st.crafted_used || self.magic_essences.is_empty() {
            return;
        }
        let (open_p, open_s) = self.open_slots_rare(st);
        let blocked_mask = self.blocked_fam_mask(st.hit_mask, st.junk_p, st.junk_s);
        let unfilled_mask = !st.hit_mask;

        for idx in 0..self.magic_essences.len() {
            let ess_side = self.magic_essences[idx].side;
            if (ess_side == AffixSide::Prefix && open_p == 0)
                || (ess_side == AffixSide::Suffix && open_s == 0)
            {
                continue;
            }
            let avail = self.magic_essences[idx].target_bits & unfilled_mask;
            if avail == 0 || blocked_mask[self.magic_essences[idx].fam_id] {
                continue;
            }
            let target_idx = avail.trailing_zeros() as usize;
            let ess_name = self.magic_essences[idx].name.clone();
            let Some(cost) = price_div_strict(self.prices, &ess_name, &mut self.missing_prices)
            else {
                continue;
            };
            let nxt = MdpState {
                rarity: RARITY_RARE,
                hit_mask: st.hit_mask | (1u8 << target_idx),
                crafted_used: true,
                ..st
            };
            out.push(RawAction {
                name: ess_name,
                cost_div: cost,
                is_restart: false,
                transitions: vec![(nxt, 1.0)],
                estimates: Vec::new(),
            });
        }
    }

    fn push_exalt_actions(&mut self, st: MdpState, out: &mut Vec<RawAction>) {
        let (open_p, open_s) = self.open_slots_rare(st);
        if open_p == 0 && open_s == 0 {
            return;
        }
        let mut side_opts: Vec<(AffixSide, Option<&'static str>, &'static str)> =
            vec![(AffixSide::Both, None, "")];
        if open_p > 0 && open_s > 0 {
            if self.has_missing_on(st.hit_mask, AffixSide::Prefix) {
                side_opts.push((
                    AffixSide::Prefix,
                    Some("Omen of Sinistral Exaltation"),
                    " + Sinistral",
                ));
            }
            if self.has_missing_on(st.hit_mask, AffixSide::Suffix) {
                side_opts.push((
                    AffixSide::Suffix,
                    Some("Omen of Dextral Exaltation"),
                    " + Dextral",
                ));
            }
        }

        // Catalysing Exaltation is legal strictly on Ring & Amulet in PoE2 1.0.
        let slot_allows_catalysts =
            self.spec.allow_catalysts && matches!(self.slot_id, SLOT_RING | SLOT_AMULET);
        let mut useful_cat_mask = 0u16;
        if slot_allows_catalysts {
            for (i, &mask) in self.target_cat_masks.iter().enumerate() {
                if (st.hit_mask & (1u8 << i)) == 0 {
                    useful_cat_mask |= mask;
                }
            }
        }
        let cat_count = expected_catalysts_for_quality(CATALYST_BASE_QUALITY, self.spec.ilvl);

        for (orb, min_ilvl) in [
            ("Exalted Orb", 0u8),
            ("Greater Exalted Orb", 35u8),
            ("Perfect Exalted Orb", 50u8),
        ] {
            for &(side, omen_opt, lbl_suffix) in &side_opts {
                let base_cost = match omen_opt {
                    Some(omen) => sum_prices_div_strict(
                        self.prices,
                        &[orb, omen],
                        &mut self.missing_prices,
                    ),
                    None => price_div_strict(self.prices, orb, &mut self.missing_prices),
                };
                let Some(base_cost) = base_cost else { continue };

                let dist = self.add_distribution(
                    RARITY_RARE,
                    st.hit_mask,
                    st.junk_p,
                    st.junk_s,
                    side,
                    min_ilvl,
                    0,
                );
                if let Some(act) = self.add_dist_to_action(
                    format!("{orb}{lbl_suffix}"),
                    base_cost,
                    dist,
                    st,
                    RARITY_RARE,
                ) {
                    out.push(act);
                }

                if useful_cat_mask != 0 {
                    let Some(cat_omen_cost) = price_div_strict(
                        self.prices,
                        "Omen of Catalysing Exaltation",
                        &mut self.missing_prices,
                    ) else {
                        continue;
                    };
                    for &(tag_bit, cat_name) in CATALYST_SPECS {
                        if (useful_cat_mask & tag_bit) == 0 {
                            continue;
                        }
                        let Some(cat_unit) =
                            price_div_strict(self.prices, cat_name, &mut self.missing_prices)
                        else {
                            continue;
                        };
                        let total_cost =
                            base_cost + cat_omen_cost + f64::from(cat_count) * cat_unit;
                        let cdist = self.add_distribution(
                            RARITY_RARE,
                            st.hit_mask,
                            st.junk_p,
                            st.junk_s,
                            side,
                            min_ilvl,
                            tag_bit,
                        );
                        if let Some(act) = self.add_dist_to_action(
                            format!("{cat_name} ({cat_count}x) + Catalysing + {orb}{lbl_suffix}"),
                            total_cost,
                            cdist,
                            st,
                            RARITY_RARE,
                        ) {
                            out.push(act);
                        }
                    }
                }
            }
        }
    }

    /// Return removable unfractured `(prefix_hits, suffix_hits, junk_p, junk_s)` respecting `st.fractured`.
    fn removable_counts(&self, st: MdpState) -> (Vec<usize>, Vec<usize>, u8, u8) {
        let mut p_hits = Vec::new();
        let mut s_hits = Vec::new();
        for (i, t) in self.targets.iter().enumerate() {
            if (st.hit_mask & (1u8 << i)) != 0 {
                // Breach-only target hits (`Essence of the Breach`) are always `{ Fractured, Crafted }`
                // and immune to removal even when stacked alongside another fracture.
                if (self.breach_target_mask & (1u8 << i)) != 0 {
                    continue;
                }
                if t.side == AffixSide::Prefix {
                    p_hits.push(i);
                } else {
                    s_hits.push(i);
                }
            }
        }
        // Protect 1 non-Breach hit mod if `st.fractured == FRAC_HIT` (deterministic lowest-index hit).
        if st.fractured == FRAC_HIT {
            if !p_hits.is_empty() && (s_hits.is_empty() || p_hits[0] < s_hits[0]) {
                p_hits.remove(0);
            } else if !s_hits.is_empty() {
                s_hits.remove(0);
            }
        }
        let mut rem_jp = st.junk_p;
        let mut rem_js = st.junk_s;
        match st.fractured {
            FRAC_JUNK_P => rem_jp = rem_jp.saturating_sub(1),
            FRAC_JUNK_S => rem_js = rem_js.saturating_sub(1),
            FRAC_2P_JUNK => rem_jp = rem_jp.saturating_sub(2),
            FRAC_2S_JUNK => rem_js = rem_js.saturating_sub(2),
            _ => {}
        }
        (p_hits, s_hits, rem_jp, rem_js)
    }

    /// Build transition outcomes for removing 1 uniform random unfractured mod matching `remove_side`,
    /// then optionally applying `transform` (e.g., adding an essence hit and setting `crafted_used`).
    fn removal_transitions(
        &self,
        st: MdpState,
        remove_side: AffixSide,
        transform: impl Fn(MdpState) -> MdpState,
    ) -> Vec<(MdpState, f64)> {
        let (p_hits, s_hits, rem_jp, rem_js) = self.removable_counts(st);
        let inc_p = matches!(remove_side, AffixSide::Prefix | AffixSide::Both);
        let inc_s = matches!(remove_side, AffixSide::Suffix | AffixSide::Both);

        let jp_cand = if inc_p { rem_jp } else { 0 };
        let js_cand = if inc_s { rem_js } else { 0 };
        let ph_cand: &[usize] = if inc_p { &p_hits } else { &[] };
        let sh_cand: &[usize] = if inc_s { &s_hits } else { &[] };

        let total_rem = usize::from(jp_cand) + usize::from(js_cand) + ph_cand.len() + sh_cand.len();
        if total_rem == 0 {
            return Vec::new();
        }
        let inv_n = 1.0 / (total_rem as f64);
        let total_hits = st.hit_mask.count_ones() as u8;
        let unfrac_hits = (p_hits.len() + s_hits.len()) as u8;
        let generic_junk_crafted = st.crafted_used && !st.crafted_junk && total_hits == 0;
        let p_scrubber_crafted = st.crafted_junk && st.fractured == FRAC_2P_JUNK;
        let s_scrubber_crafted = st.crafted_junk && st.fractured == FRAC_2S_JUNK;
        let general_crafted_junk = st.crafted_junk && !p_scrubber_crafted && !s_scrubber_crafted;
        let rem_junk_total = rem_jp.saturating_add(rem_js);
        let mut raw: Vec<(MdpState, f64)> = Vec::new();

        // Removing a prefix junk mod
        if jp_cand > 0 {
            let p_branch = f64::from(jp_cand) * inv_n;
            push_removal_tag_branches(
                MdpState {
                    junk_p: st.junk_p - 1,
                    ..st
                },
                p_branch,
                if p_scrubber_crafted {
                    rem_jp
                } else if general_crafted_junk {
                    rem_junk_total
                } else {
                    st.junk_p
                },
                rem_jp,
                st.desec_state == DESEC_JUNK,
                p_scrubber_crafted || general_crafted_junk || generic_junk_crafted,
                &transform,
                &mut raw,
            );
        }

        // Removing a suffix junk mod
        if js_cand > 0 {
            let p_branch = f64::from(js_cand) * inv_n;
            push_removal_tag_branches(
                MdpState {
                    junk_s: st.junk_s - 1,
                    ..st
                },
                p_branch,
                if s_scrubber_crafted {
                    rem_js
                } else if general_crafted_junk {
                    rem_junk_total
                } else {
                    st.junk_s
                },
                rem_js,
                st.desec_state == DESEC_JUNK_S,
                s_scrubber_crafted || general_crafted_junk || generic_junk_crafted,
                &transform,
                &mut raw,
            );
        }

        // Removing a target hit mod
        for &hi in ph_cand.iter().chain(sh_cand.iter()) {
            let new_mask = st.hit_mask & !(1u8 << hi);
            push_removal_tag_branches(
                MdpState {
                    hit_mask: new_mask,
                    ..st
                },
                inv_n,
                total_hits,
                unfrac_hits,
                st.desec_state == DESEC_HIT,
                st.crafted_used
                    && !st.crafted_junk
                    && (st.hit_mask & self.breach_target_mask) == 0,
                &transform,
                &mut raw,
            );
        }

        merge_state_transitions(raw)
    }

    fn push_rare_essence_actions(&mut self, st: MdpState, out: &mut Vec<RawAction>) {
        if !self.spec.allow_essences || st.crafted_used || self.rare_essences.is_empty() {
            return;
        }
        let (open_p, open_s) = self.open_slots_rare(st);
        let (p_hits, s_hits, rem_jp, rem_js) = self.removable_counts(st);
        let unfrac_p = p_hits.len() + usize::from(rem_jp);
        let unfrac_s = s_hits.len() + usize::from(rem_js);
        if unfrac_p + unfrac_s == 0 {
            return;
        }

        let blocked_mask = self.blocked_fam_mask(st.hit_mask, st.junk_p, st.junk_s);
        let unfilled_mask = !st.hit_mask;

        for idx in 0..self.rare_essences.len() {
            let avail = self.rare_essences[idx].target_bits & unfilled_mask;
            if avail == 0 || blocked_mask[self.rare_essences[idx].fam_id] {
                continue;
            }
            let is_breach = self.rare_essences[idx].is_breach;
            // Live-verified PoE2 1.0 rule: `Essence of the Breach` adds `{ Fractured, Crafted }`
            // and is STRICTLY BLOCKED on already-fractured items (`st.fractured != FRAC_NONE`).
            if is_breach && st.fractured != FRAC_NONE {
                continue;
            }
            let target_idx = avail.trailing_zeros() as usize;
            let ess_side = self.rare_essences[idx].side;
            let ess_name = self.rare_essences[idx].name.clone();

            let open_on_ess = if ess_side == AffixSide::Prefix {
                open_p
            } else {
                open_s
            };
            let unfrac_on_ess = if ess_side == AffixSide::Prefix {
                unfrac_p
            } else {
                unfrac_s
            };
            let unfrac_on_opp = if ess_side == AffixSide::Prefix {
                unfrac_s
            } else {
                unfrac_p
            };

            let apply_essence = |mut after_remove: MdpState| -> MdpState {
                after_remove.hit_mask |= 1u8 << target_idx;
                after_remove.crafted_used = true;
                if is_breach && after_remove.fractured == FRAC_NONE {
                    after_remove.fractured = if (self.breach_target_mask & (1u8 << target_idx)) != 0
                    {
                        FRAC_BREACH_ONLY
                    } else {
                        FRAC_HIT
                    };
                }
                after_remove
            };

            // 1. Bare Perfect Essence (no Crystallisation omen):
            //    When `ess_side` is full (`open_on_ess == 0`), PoE2 1.0 deterministically removes
            //    from `ess_side` without needing a Crystallisation Omen!
            //    When `open_on_ess > 0`, removes uniformly from all unfractured mods.
            let bare_remove_side = if open_on_ess == 0 {
                ess_side
            } else {
                AffixSide::Both
            };
            if (open_on_ess > 0 || unfrac_on_ess > 0)
                && let Some(cost) =
                    price_div_strict(self.prices, &ess_name, &mut self.missing_prices)
            {
                let transitions =
                    self.removal_transitions(st, bare_remove_side, apply_essence);
                if !transitions.is_empty() {
                    out.push(RawAction {
                        name: ess_name.clone(),
                        cost_div: cost,
                        is_restart: false,
                        transitions,
                        estimates: Vec::new(),
                    });
                }
            }

            // 2. Directional Crystallisation Omens (only useful when `open_on_ess > 0` AND BOTH sides
            //    have unfractured mods; if `open_on_ess == 0`, bare already forces `ess_side`!).
            if open_on_ess > 0 && unfrac_on_ess > 0 && unfrac_on_opp > 0 {
                for (rem_side, omen_name, lbl) in [
                    (
                        AffixSide::Prefix,
                        "Omen of Sinistral Crystallisation",
                        "Sinistral Crystallisation",
                    ),
                    (
                        AffixSide::Suffix,
                        "Omen of Dextral Crystallisation",
                        "Dextral Crystallisation",
                    ),
                ] {
                    let Some(cost) = sum_prices_div_strict(
                        self.prices,
                        &[&ess_name, omen_name],
                        &mut self.missing_prices,
                    ) else {
                        continue;
                    };
                    let transitions = self.removal_transitions(st, rem_side, apply_essence);
                    if !transitions.is_empty() {
                        out.push(RawAction {
                            name: format!("{lbl} + {ess_name}"),
                            cost_div: cost,
                            is_restart: false,
                            transitions,
                            estimates: Vec::new(),
                        });
                    }
                }
            }
        }

        // Double Fracture Essence Cycle Scrubber (pure PoE2 1.0 rule):
        // When a Rare side is FULL (`3/3`) with 2 fractured junk mods + 1 unfractured Desecrated
        // junk mod (`DESEC_JUNK` on `FRAC_2P_JUNK`, or `DESEC_JUNK_S` on `FRAC_2S_JUNK`) and
        // `!crafted_used`, applying the cheapest priced non-colliding same-side Perfect Essence or
        // Verisium Alloy (excluding Breach/Abyss) needs 0 Crystallisation Omen and 100%
        // deterministically replaces `DESEC_JUNK -> { Crafted } junk` (`desec_state = DESEC_NONE`,
        // `crafted_used = true`, `crafted_junk = true`), enabling free full-side Desecration
        // cycling without `Omen of Light`!
        let scrubber_side_opt = if st.fractured == FRAC_2P_JUNK
            && self.max_p >= 3
            && open_p == 0
            && rem_jp == 1
            && p_hits.is_empty()
            && st.desec_state == DESEC_JUNK
        {
            Some(AffixSide::Prefix)
        } else if st.fractured == FRAC_2S_JUNK
            && self.max_s >= 3
            && open_s == 0
            && rem_js == 1
            && s_hits.is_empty()
            && st.desec_state == DESEC_JUNK_S
        {
            Some(AffixSide::Suffix)
        } else {
            None
        };
        if let Some(frac_side) = scrubber_side_opt {
            // Check collisions strictly against the kept mods (the 2 fractured junk mods + opposite
            // side), since the 3rd unfractured Desecrated junk mod is being removed.
            let kept_jp = if frac_side == AffixSide::Prefix {
                st.junk_p.saturating_sub(1)
            } else {
                st.junk_p
            };
            let kept_js = if frac_side == AffixSide::Suffix {
                st.junk_s.saturating_sub(1)
            } else {
                st.junk_s
            };
            let blocked_kept = self.blocked_fam_mask(st.hit_mask, kept_jp, kept_js);
            let mut best_scrubber: Option<(String, f64)> = None;
            let mut any_unpriced_candidate: Option<String> = None;

            for ess in &self.rare_essences {
                if ess.is_breach || ess.side != frac_side || blocked_kept[ess.fam_id] {
                    continue;
                }
                // Skip target-matching essences (already handled by the target loop above).
                if (ess.target_bits & unfilled_mask) != 0 {
                    continue;
                }
                let Some(cost) = self.prices.price_div(&ess.name) else {
                    if any_unpriced_candidate.is_none() {
                        any_unpriced_candidate = Some(ess.name.clone());
                    }
                    continue;
                };
                let better = match &best_scrubber {
                    None => true,
                    Some((prev_nm, prev_c)) => {
                        cost < *prev_c - 1e-12
                            || ((cost - *prev_c).abs() <= 1e-12 && ess.name < *prev_nm)
                    }
                };
                if better {
                    best_scrubber = Some((ess.name.clone(), cost));
                }
            }

            if let Some((scrubber_name, scrubber_cost)) = best_scrubber {
                let nxt = MdpState {
                    desec_state: DESEC_NONE,
                    crafted_used: true,
                    crafted_junk: true,
                    ..st
                };
                out.push(RawAction {
                    name: format!("{scrubber_name} (scrub desec)"),
                    cost_div: scrubber_cost,
                    is_restart: false,
                    transitions: vec![(nxt, 1.0)],
                    estimates: Vec::new(),
                });
            } else if let Some(missing_nm) = any_unpriced_candidate {
                self.missing_prices.insert(missing_nm);
            }
        }
    }

    fn slot_bones(&self) -> (&'static str, Option<&'static str>) {
        match self.slot_cat {
            CAT_JEWEL => ("Preserved Cranium", None),
            CAT_ARMOUR => ("Preserved Rib", Some("Ancient Rib")),
            CAT_JEWELLERY => ("Preserved Collarbone", Some("Ancient Collarbone")),
            _ => ("Preserved Jawbone", Some("Ancient Jawbone")),
        }
    }

    fn push_desecrate_actions(&mut self, st: MdpState, out: &mut Vec<RawAction>) {
        if !self.spec.allow_desecrate || st.desec_state != DESEC_NONE {
            return;
        }
        let (open_p, open_s) = self.open_slots_rare(st);
        let (p_hits, s_hits, rem_jp, rem_js) = self.removable_counts(st);
        let unfrac_p = p_hits.len() + usize::from(rem_jp);
        let unfrac_s = s_hits.len() + usize::from(rem_js);
        // PoE2 1.0 rule: `Omen of Sinistral / Dextral Necromancy` on a full side (`open == 0`)
        // works cleanly on unfractured, 1-fractured, and 2-fractured items even when the opposite
        // side has `< 3` mods (e.g. `3P/2S` or `3P/0S`), removing 1 uniform random unfractured
        // modifier on the target side (`1 / unfrac_on_side`, never removing a fractured mod) and
        // adding a veiled Desecrated modifier on that side.
        // Require `rem_jp >= 1` / `rem_js >= 1` (at least 1 removable junk mod on the full side)
        // so replacement can strictly make progress toward unfilled targets on that side.
        let can_full_replace_p = open_p == 0 && unfrac_p >= 1 && rem_jp >= 1;
        let can_full_replace_s = open_s == 0 && unfrac_s >= 1 && rem_js >= 1;
        if open_p == 0 && open_s == 0 && !can_full_replace_p && !can_full_replace_s {
            return;
        }

        let (pres_bone, anc_bone_opt) = self.slot_bones();
        let mut bone_opts: Vec<(&'static str, u8)> = vec![(pres_bone, 0)];
        if let Some(anc) = anc_bone_opt
            && self.spec.ilvl >= CurrencyGrade::AncientBone.min_ilvl()
        {
            bone_opts.push((anc, CurrencyGrade::AncientBone.min_ilvl()));
        }

        let allow_lords_slot = self.spec.allow_lord_omens
            && matches!(self.slot_cat, CAT_WEAPON | CAT_QUIVER | CAT_JEWELLERY);

        let full_rem_p = if can_full_replace_p {
            self.removal_transitions(st, AffixSide::Prefix, |s| s)
        } else {
            Vec::new()
        };
        let full_rem_s = if can_full_replace_s {
            self.removal_transitions(st, AffixSide::Suffix, |s| s)
        } else {
            Vec::new()
        };

        for (bone_name, bone_min_ilvl) in bone_opts {
            // 1. Directional / single-open-side Desecration AND Full-Side Replacement Desecration
            //    (`Sinistral/Dextral Necromancy + Bone` replaces 1 uniform random unfractured mod
            //    on a full `3/3` side — deterministic on 2-Fractured sides, `1/K` on unfractured &
            //    1-fractured sides, never removing fractured mods).
            for (side, open_here, opp_open, is_full_replace, full_rem, side_omen, side_word) in [
                (
                    AffixSide::Prefix,
                    open_p,
                    open_s,
                    can_full_replace_p,
                    &full_rem_p,
                    "Omen of Sinistral Necromancy",
                    "Sinistral",
                ),
                (
                    AffixSide::Suffix,
                    open_s,
                    open_p,
                    can_full_replace_s,
                    &full_rem_s,
                    "Omen of Dextral Necromancy",
                    "Dextral",
                ),
            ] {
                if open_here == 0 && !is_full_replace {
                    continue;
                }
                if is_full_replace && full_rem.is_empty() {
                    continue;
                }
                let wanted: Vec<usize> = self
                    .targets
                    .iter()
                    .enumerate()
                    .filter(|&(i, t)| {
                        (st.hit_mask & (1u8 << i)) == 0 && t.side == side && t.allow_desecrated
                    })
                    .map(|(i, _)| i)
                    .collect();
                if wanted.is_empty() {
                    continue;
                }

                let side_str = side_to_str(side);
                // Base cost for bone (+ side Necromancy omen when opposite side is open OR when
                // targeting a full side to replace 1 random unfractured mod on that side).
                let need_necro_omen = opp_open > 0 || is_full_replace;
                let nec_suffix = if is_full_replace {
                    format!(" + {side_word} Necro (replace)")
                } else if opp_open > 0 {
                    format!(" + {side_word} Necro")
                } else {
                    String::new()
                };
                let bone_side_cost = if need_necro_omen {
                    sum_prices_div_strict(
                        self.prices,
                        &[bone_name, side_omen],
                        &mut self.missing_prices,
                    )
                } else {
                    price_div_strict(self.prices, bone_name, &mut self.missing_prices)
                };

                if is_full_replace {
                    if let Some(base_cost) = bone_side_cost {
                        let (branches, _, _) = self.eval_full_side_well_branches(
                            full_rem,
                            side,
                            bone_min_ilvl,
                            0,
                        );
                        self.push_full_side_well_reveal_actions(
                            &branches,
                            side,
                            base_cost,
                            &format!("{bone_name} ({side_str}){nec_suffix}"),
                            out,
                        );
                    }

                    if allow_lords_slot {
                        for (li, &(lord_omen, _lord_name)) in ABYSSAL_LORD_OMENS.iter().enumerate() {
                            let (branches, any_lord_target, any_ordinary_choices) =
                                self.eval_full_side_well_branches(
                                    full_rem,
                                    side,
                                    bone_min_ilvl,
                                    (li + 1) as u8,
                                );
                            if !any_lord_target {
                                continue;
                            }
                            if bone_min_ilvl > 0 && !any_ordinary_choices {
                                continue;
                            }
                            let lord_cost = sum_prices_div_strict(
                                self.prices,
                                &[bone_name, side_omen, lord_omen],
                                &mut self.missing_prices,
                            );
                            let Some(total_cost) = lord_cost else { continue };
                            self.push_full_side_well_reveal_actions(
                                &branches,
                                side,
                                total_cost,
                                &format!("{bone_name} ({side_str}){nec_suffix} + {lord_omen}"),
                                out,
                            );
                        }
                    }
                } else {
                    if let Some(base_cost) = bone_side_cost {
                        let cached = self.eval_well_cached(
                            st.hit_mask,
                            st.junk_p,
                            st.junk_s,
                            side,
                            bone_min_ilvl,
                            0,
                            &wanted,
                        );
                        self.push_well_reveal_actions_from_cached(
                            st,
                            side,
                            &cached,
                            base_cost,
                            &format!("{bone_name} ({side_str}){nec_suffix}"),
                            out,
                        );
                    }

                    // Abyssal Lord Omens (strictly Weapon / Quiver / Jewellery ONLY, when the Lord's
                    // Desecrated-only pool contains a wanted target on this side!).
                    if allow_lords_slot {
                        for (li, &(lord_omen, _lord_name)) in ABYSSAL_LORD_OMENS.iter().enumerate() {
                            let cached = self.eval_well_cached(
                                st.hit_mask,
                                st.junk_p,
                                st.junk_s,
                                side,
                                bone_min_ilvl,
                                (li + 1) as u8,
                                &wanted,
                            );
                            if !cached.lord_has_target {
                                continue;
                            }
                            // Skip Ancient bone with Lord Omen if Lord fills all 3 choices (`ordinary_choices == 0`).
                            if bone_min_ilvl > 0 && cached.ordinary_choices == 0 {
                                continue;
                            }

                            let lord_cost = if need_necro_omen {
                                sum_prices_div_strict(
                                    self.prices,
                                    &[bone_name, side_omen, lord_omen],
                                    &mut self.missing_prices,
                                )
                            } else {
                                sum_prices_div_strict(
                                    self.prices,
                                    &[bone_name, lord_omen],
                                    &mut self.missing_prices,
                                )
                            };
                            let Some(total_cost) = lord_cost else { continue };
                            self.push_well_reveal_actions_from_cached(
                                st,
                                side,
                                &cached,
                                total_cost,
                                &format!("{bone_name} ({side_str}){nec_suffix} + {lord_omen}"),
                                out,
                            );
                        }
                    }
                }
            }

            // 2. Bare bone without Necromancy omen when BOTH sides are open (50/50 side split,
            //    `BONE_PREFIX_CHANCE`). Lets the optimizer skip expensive Necromancy omens when cheaper.
            if open_p > 0 && open_s > 0 {
                let wanted_p: Vec<usize> = self
                    .targets
                    .iter()
                    .enumerate()
                    .filter(|&(i, t)| {
                        (st.hit_mask & (1u8 << i)) == 0
                            && t.side == AffixSide::Prefix
                            && t.allow_desecrated
                    })
                    .map(|(i, _)| i)
                    .collect();
                let wanted_s: Vec<usize> = self
                    .targets
                    .iter()
                    .enumerate()
                    .filter(|&(i, t)| {
                        (st.hit_mask & (1u8 << i)) == 0
                            && t.side == AffixSide::Suffix
                            && t.allow_desecrated
                    })
                    .map(|(i, _)| i)
                    .collect();
                if (!wanted_p.is_empty() || !wanted_s.is_empty())
                    && let Some(bone_cost) =
                        price_div_strict(self.prices, bone_name, &mut self.missing_prices)
                {
                    self.push_bare_both_side_desec_actions(
                        st,
                        bone_name,
                        bone_min_ilvl,
                        bone_cost,
                        &wanted_p,
                        &wanted_s,
                        out,
                    );
                }
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn eval_well_cached(
        &mut self,
        hit_mask: u8,
        junk_p: u8,
        junk_s: u8,
        side: AffixSide,
        bone_min_ilvl: u8,
        lord_idx: u8,
        wanted: &[usize],
    ) -> CachedWellEval {
        let side_bit = u8::from(side == AffixSide::Suffix);
        let key: WellMemoKey = (hit_mask, junk_p, junk_s, side_bit, bone_min_ilvl, lord_idx);
        if let Some(hit) = self.well_memo.get(&key) {
            return hit.clone();
        }

        let empty_res = CachedWellEval {
            lord_has_target: false,
            ordinary_choices: 0,
            p_any_0: 0.0,
            shares: Vec::new(),
            share_sum: 0.0,
            estimates: Vec::new(),
        };
        if wanted.is_empty() {
            self.well_memo.insert(key, empty_res.clone());
            return empty_res;
        }

        let is_lord = lord_idx > 0;
        let mut wanted_mask = 0u8;
        for &ti in wanted {
            wanted_mask |= 1u8 << ti;
        }

        let desec_pool = self.get_desec_pool(side, lord_idx);
        let ord_pool = self.get_ord_pool(side, bone_min_ilvl);
        let blocked_mask = self.blocked_fam_mask(hit_mask, junk_p, junk_s);

        let lord_has_target = if is_lord {
            desec_pool
                .tiers
                .iter()
                .any(|t| !blocked_mask[t.fam_id] && (t.target_bits & wanted_mask) != 0)
        } else {
            false
        };
        if is_lord && !lord_has_target {
            self.well_memo.insert(key, empty_res.clone());
            return empty_res;
        }

        let ord_prior = if ord_pool.has_unknown {
            median_positive_weight(
                ord_pool
                    .families
                    .iter()
                    .filter(|f| !blocked_mask[f.fam_id])
                    .flat_map(|f| f.tiers.iter())
                    .filter(|t| t.weight_known)
                    .map(|t| t.weight),
            )
            .unwrap_or(1000)
        } else {
            0
        };
        let desec_prior = if desec_pool.has_unknown {
            median_positive_weight(
                desec_pool
                    .tiers
                    .iter()
                    .filter(|t| !blocked_mask[t.fam_id] && t.weight_known)
                    .map(|t| t.weight),
            )
            .unwrap_or(HIDDEN_WEIGHT)
        } else {
            0
        };

        let mut mods: Vec<DrawMod> = Vec::with_capacity(64);
        let mut tier_target_bits: Vec<u8> = Vec::with_capacity(64);
        for fam in &ord_pool.families {
            if blocked_mask[fam.fam_id] {
                continue;
            }
            for t in &fam.tiers {
                let w = if t.weight_known { t.weight } else { ord_prior };
                mods.push(DrawMod {
                    groups: fam.family.clone(),
                    weight: f64::from(w),
                    weight_known: t.weight_known,
                    desecrated_only: false,
                });
                tier_target_bits.push(t.target_bits);
            }
        }
        for t in &desec_pool.tiers {
            if blocked_mask[t.fam_id] {
                continue;
            }
            let w = if t.weight_known { t.weight } else { desec_prior };
            mods.push(DrawMod {
                groups: t.family.clone(),
                weight: f64::from(w),
                weight_known: t.weight_known,
                desecrated_only: true,
            });
            tier_target_bits.push(t.target_bits);
        }
        if mods.is_empty() {
            self.well_memo.insert(key, empty_res.clone());
            return empty_res;
        }

        let well = Draw::well(&mods, is_lord, WELL_CHOICES);
        let ordinary_choices = well.ordinary_choices();
        let p_any_0 = well.hit_prob(|idx| (tier_target_bits[idx] & wanted_mask) != 0);
        let mut shares: Vec<(usize, f64)> = Vec::with_capacity(wanted.len());
        let mut share_sum = 0.0_f64;
        if p_any_0 > 0.0 {
            for &ti in wanted {
                let bit = 1u8 << ti;
                let w = well.hit_prob(|idx| (tier_target_bits[idx] & bit) != 0);
                if w > 0.0 {
                    shares.push((ti, w));
                    share_sum += w;
                }
            }
        }
        let res = CachedWellEval {
            lord_has_target,
            ordinary_choices,
            p_any_0,
            shares,
            share_sum,
            estimates: dedup_estimates(well.estimates()),
        };
        self.well_memo.insert(key, res.clone());
        res
    }

    fn eval_full_side_well_branches(
        &mut self,
        after_remove: &[(MdpState, f64)],
        side: AffixSide,
        bone_min_ilvl: u8,
        lord_idx: u8,
    ) -> (Vec<(MdpState, f64, CachedWellEval)>, bool, bool) {
        let mut branches: Vec<(MdpState, f64, CachedWellEval)> =
            Vec::with_capacity(after_remove.len());
        let mut any_lord_target = false;
        let mut any_ordinary_choices = false;
        for &(rem_st, p_rem) in after_remove {
            if p_rem <= 0.0 {
                continue;
            }
            let wanted_rem: Vec<usize> = self
                .targets
                .iter()
                .enumerate()
                .filter(|&(i, t)| {
                    (rem_st.hit_mask & (1u8 << i)) == 0 && t.side == side && t.allow_desecrated
                })
                .map(|(i, _)| i)
                .collect();
            let cached = self.eval_well_cached(
                rem_st.hit_mask,
                rem_st.junk_p,
                rem_st.junk_s,
                side,
                bone_min_ilvl,
                lord_idx,
                &wanted_rem,
            );
            if cached.lord_has_target {
                any_lord_target = true;
            }
            if cached.ordinary_choices > 0 {
                any_ordinary_choices = true;
            }
            branches.push((rem_st, p_rem, cached));
        }
        (branches, any_lord_target, any_ordinary_choices)
    }

    #[allow(clippy::too_many_arguments)]
    fn push_full_side_well_reveal_actions(
        &mut self,
        branches: &[(MdpState, f64, CachedWellEval)],
        side: AffixSide,
        base_cost: f64,
        label: &str,
        out: &mut Vec<RawAction>,
    ) {
        let any_hit_possible = branches
            .iter()
            .any(|(_, _, c)| c.p_any_0 > 0.0 && c.share_sum > 0.0);
        if !any_hit_possible {
            return;
        }
        let all_certain_hit = branches.iter().all(|(_, _, c)| c.p_any_0 >= 1.0 - 1e-12);
        let mut ests: Vec<&'static Estimate> = Vec::new();
        for (_, _, c) in branches {
            ests.extend(c.estimates.iter().copied());
        }
        let ests = dedup_estimates(&ests);

        for echoes in [0u8, 1u8] {
            if echoes > 0 && all_certain_hit {
                continue;
            }
            let cost = if echoes > 0 {
                let Some(echo_cost) = price_div_strict(
                    self.prices,
                    "Omen of Abyssal Echoes",
                    &mut self.missing_prices,
                ) else {
                    continue;
                };
                base_cost + echo_cost
            } else {
                base_cost
            };
            let mut raw: Vec<(MdpState, f64)> = Vec::new();
            for (rem_st, p_rem, cached) in branches {
                let p_hit = with_rerolls(cached.p_any_0, echoes);
                if p_hit > 0.0 && cached.share_sum > 0.0 {
                    for &(ti, w) in &cached.shares {
                        let hit_state = MdpState {
                            hit_mask: rem_st.hit_mask | (1u8 << ti),
                            desec_state: DESEC_HIT,
                            ..*rem_st
                        };
                        raw.push((hit_state, p_rem * p_hit * (w / cached.share_sum)));
                    }
                }
                if p_hit < 1.0 - 1e-12 {
                    let miss_state = MdpState {
                        junk_p: rem_st.junk_p + u8::from(side == AffixSide::Prefix),
                        junk_s: rem_st.junk_s + u8::from(side == AffixSide::Suffix),
                        desec_state: if side == AffixSide::Prefix {
                            DESEC_JUNK
                        } else {
                            DESEC_JUNK_S
                        },
                        ..*rem_st
                    };
                    raw.push((miss_state, p_rem * (1.0 - p_hit).max(0.0)));
                }
            }
            let transitions = merge_state_transitions(raw);
            if !transitions.is_empty() {
                out.push(RawAction {
                    name: if echoes > 0 {
                        format!("{label} + Echoes")
                    } else {
                        label.to_string()
                    },
                    cost_div: cost,
                    is_restart: false,
                    transitions,
                    estimates: ests.clone(),
                });
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn push_well_reveal_actions_from_cached(
        &mut self,
        st: MdpState,
        side: AffixSide,
        cached: &CachedWellEval,
        base_cost: f64,
        label: &str,
        out: &mut Vec<RawAction>,
    ) {
        if cached.p_any_0 <= 0.0 || cached.share_sum <= 0.0 {
            return;
        }

        let miss_state = MdpState {
            junk_p: st.junk_p + u8::from(side == AffixSide::Prefix),
            junk_s: st.junk_s + u8::from(side == AffixSide::Suffix),
            desec_state: if side == AffixSide::Prefix {
                DESEC_JUNK
            } else {
                DESEC_JUNK_S
            },
            ..st
        };

        for echoes in [0u8, 1u8] {
            if echoes > 0 && cached.p_any_0 >= 1.0 - 1e-12 {
                continue;
            }
            let cost = if echoes > 0 {
                let Some(echo_cost) = price_div_strict(
                    self.prices,
                    "Omen of Abyssal Echoes",
                    &mut self.missing_prices,
                ) else {
                    continue;
                };
                base_cost + echo_cost
            } else {
                base_cost
            };
            let p_hit = with_rerolls(cached.p_any_0, echoes);
            let mut raw = Vec::with_capacity(cached.shares.len() + 1);
            for &(ti, w) in &cached.shares {
                let hit_state = MdpState {
                    hit_mask: st.hit_mask | (1u8 << ti),
                    desec_state: DESEC_HIT,
                    ..st
                };
                raw.push((hit_state, p_hit * (w / cached.share_sum)));
            }
            if p_hit < 1.0 - 1e-12 {
                raw.push((miss_state, (1.0 - p_hit).max(0.0)));
            }
            let transitions = merge_state_transitions(raw);
            if !transitions.is_empty() {
                out.push(RawAction {
                    name: if echoes > 0 {
                        format!("{label} + Echoes")
                    } else {
                        label.to_string()
                    },
                    cost_div: cost,
                    is_restart: false,
                    transitions,
                    estimates: cached.estimates.clone(),
                });
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn push_bare_both_side_desec_actions(
        &mut self,
        st: MdpState,
        bone_name: &str,
        bone_min_ilvl: u8,
        bone_cost: f64,
        wanted_p: &[usize],
        wanted_s: &[usize],
        out: &mut Vec<RawAction>,
    ) {
        let eval_p = self.eval_well_cached(
            st.hit_mask,
            st.junk_p,
            st.junk_s,
            AffixSide::Prefix,
            bone_min_ilvl,
            0,
            wanted_p,
        );
        let eval_s = self.eval_well_cached(
            st.hit_mask,
            st.junk_p,
            st.junk_s,
            AffixSide::Suffix,
            bone_min_ilvl,
            0,
            wanted_s,
        );
        let (p0_p, shares_p, ssum_p, est_p) = (eval_p.p_any_0, eval_p.shares, eval_p.share_sum, eval_p.estimates);
        let (p0_s, shares_s, ssum_s, est_s) = (eval_s.p_any_0, eval_s.shares, eval_s.share_sum, eval_s.estimates);
        if p0_p <= 0.0 && p0_s <= 0.0 {
            return;
        }

        let mut ests = vec![&BONE_SIDE];
        ests.extend(est_p);
        ests.extend(est_s);
        let ests = dedup_estimates(&ests);

        let miss_p = MdpState {
            junk_p: st.junk_p + 1,
            desec_state: DESEC_JUNK,
            ..st
        };
        let miss_s = MdpState {
            junk_s: st.junk_s + 1,
            desec_state: DESEC_JUNK_S,
            ..st
        };

        for echoes in [0u8, 1u8] {
            let cost = if echoes > 0 {
                let Some(ec) = price_div_strict(
                    self.prices,
                    "Omen of Abyssal Echoes",
                    &mut self.missing_prices,
                ) else {
                    continue;
                };
                bone_cost + ec
            } else {
                bone_cost
            };
            let mut raw = Vec::new();
            for (side_prob, p0, shares, ssum, miss_st) in [
                (BONE_PREFIX_CHANCE, p0_p, &shares_p, ssum_p, miss_p),
                (1.0 - BONE_PREFIX_CHANCE, p0_s, &shares_s, ssum_s, miss_s),
            ] {
                let p_hit = with_rerolls(p0, echoes);
                if p_hit > 0.0 && ssum > 0.0 {
                    for &(ti, w) in shares {
                        let hit_st = MdpState {
                            hit_mask: st.hit_mask | (1u8 << ti),
                            desec_state: DESEC_HIT,
                            ..st
                        };
                        raw.push((hit_st, side_prob * p_hit * (w / ssum)));
                    }
                }
                if p_hit < 1.0 - 1e-12 {
                    raw.push((miss_st, side_prob * (1.0 - p_hit).max(0.0)));
                }
            }
            let transitions = merge_state_transitions(raw);
            if !transitions.is_empty() {
                out.push(RawAction {
                    name: if echoes > 0 {
                        format!("{bone_name} (50/50) + Echoes")
                    } else {
                        format!("{bone_name} (50/50)")
                    },
                    cost_div: cost,
                    is_restart: false,
                    transitions,
                    estimates: ests.clone(),
                });
            }
        }
    }

    fn push_omen_of_light_actions(&mut self, st: MdpState, out: &mut Vec<RawAction>) {
        if !self.spec.allow_omen_of_light
            || !matches!(st.desec_state, DESEC_JUNK | DESEC_JUNK_S)
        {
            return;
        }
        let (_, _, rem_jp, rem_js) = self.removable_counts(st);
        let on_prefix = match st.desec_state {
            DESEC_JUNK => {
                if rem_jp == 0 {
                    return;
                }
                true
            }
            DESEC_JUNK_S => {
                if rem_js == 0 {
                    return;
                }
                false
            }
            _ => return,
        };
        let Some(cost) = sum_prices_div_strict(
            self.prices,
            &["Omen of Light", "Orb of Annulment"],
            &mut self.missing_prices,
        ) else {
            return;
        };
        let nxt = MdpState {
            junk_p: st.junk_p - u8::from(on_prefix),
            junk_s: st.junk_s - u8::from(!on_prefix),
            desec_state: DESEC_NONE,
            ..st
        };
        out.push(RawAction {
            name: "Omen of Light + Annul".to_string(),
            cost_div: cost,
            is_restart: false,
            transitions: vec![(nxt, 1.0)],
            estimates: Vec::new(),
        });
    }

    fn push_annul_actions(&mut self, st: MdpState, out: &mut Vec<RawAction>) {
        if !self.spec.allow_annul || (st.junk_p + st.junk_s) == 0 {
            return;
        }
        let (p_hits, s_hits, rem_jp, rem_js) = self.removable_counts(st);
        let unfrac_p = p_hits.len() + usize::from(rem_jp);
        let unfrac_s = s_hits.len() + usize::from(rem_js);
        if rem_jp == 0 && rem_js == 0 {
            return;
        }

        // Plain Orb of Annulment
        if let Some(cost) =
            price_div_strict(self.prices, "Orb of Annulment", &mut self.missing_prices)
        {
            let transitions = self.removal_transitions(st, AffixSide::Both, |s| s);
            if !transitions.is_empty() {
                out.push(RawAction {
                    name: "Orb of Annulment".to_string(),
                    cost_div: cost,
                    is_restart: false,
                    transitions,
                    estimates: Vec::new(),
                });
            }
        }

        // Omen of Sinistral Annulment (protects Suffixes when removing Prefix junk)
        if rem_jp > 0
            && unfrac_s > 0
            && let Some(cost) = sum_prices_div_strict(
                self.prices,
                &["Omen of Sinistral Annulment", "Orb of Annulment"],
                &mut self.missing_prices,
            )
        {
            let transitions = self.removal_transitions(st, AffixSide::Prefix, |s| s);
            if !transitions.is_empty() {
                out.push(RawAction {
                    name: "Sinistral Annulment + Annul".to_string(),
                    cost_div: cost,
                    is_restart: false,
                    transitions,
                    estimates: Vec::new(),
                });
            }
        }

        // Omen of Dextral Annulment (protects Prefixes when removing Suffix junk)
        if rem_js > 0
            && unfrac_p > 0
            && let Some(cost) = sum_prices_div_strict(
                self.prices,
                &["Omen of Dextral Annulment", "Orb of Annulment"],
                &mut self.missing_prices,
            )
        {
            let transitions = self.removal_transitions(st, AffixSide::Suffix, |s| s);
            if !transitions.is_empty() {
                out.push(RawAction {
                    name: "Dextral Annulment + Annul".to_string(),
                    cost_div: cost,
                    is_restart: false,
                    transitions,
                    estimates: Vec::new(),
                });
            }
        }
    }

    /// PoE2 1.0 `Chaos Orb` (`min_ilvl = 0`), `Greater Chaos Orb` (`min_ilvl = 35`), and
    /// `Perfect Chaos Orb` (`min_ilvl = 50`): removes 1 random unfractured modifier uniformly,
    /// then augments a new modifier onto any open side (same side if opposite is full, or
    /// combined open pool with Family Retention).
    fn push_chaos_actions(&mut self, st: MdpState, out: &mut Vec<RawAction>) {
        if !self.spec.allow_chaos {
            return;
        }
        let (_, _, rem_jp, rem_js) = self.removable_counts(st);
        if rem_jp == 0 && rem_js == 0 {
            return;
        }

        let after_remove = self.removal_transitions(st, AffixSide::Both, |s| s);
        if after_remove.is_empty() {
            return;
        }

        for (orb, min_ilvl) in [
            ("Chaos Orb", 0u8),
            ("Greater Chaos Orb", 35u8),
            ("Perfect Chaos Orb", 50u8),
        ] {
            let Some(cost) = price_div_strict(self.prices, orb, &mut self.missing_prices) else {
                continue;
            };
            let mut raw: Vec<(MdpState, f64)> = Vec::new();
            let mut ests: Vec<&'static Estimate> = Vec::new();
            for &(rem_st, p_rem) in &after_remove {
                let dist = self.add_distribution(
                    RARITY_RARE,
                    rem_st.hit_mask,
                    rem_st.junk_p,
                    rem_st.junk_s,
                    AffixSide::Both,
                    min_ilvl,
                    0,
                );
                if dist.outcomes.is_empty() {
                    raw.push((rem_st, p_rem));
                    continue;
                }
                ests.extend(dist.estimates.iter().copied());
                for (out_kind, p_add) in dist.outcomes {
                    let nxt = match out_kind {
                        AddOutcome::Hit(i) => MdpState {
                            hit_mask: rem_st.hit_mask | (1u8 << i),
                            ..rem_st
                        },
                        AddOutcome::JunkPrefix => MdpState {
                            junk_p: rem_st.junk_p + 1,
                            ..rem_st
                        },
                        AddOutcome::JunkSuffix => MdpState {
                            junk_s: rem_st.junk_s + 1,
                            ..rem_st
                        },
                    };
                    raw.push((nxt, p_rem * p_add));
                }
            }
            let transitions = merge_state_transitions(raw);
            if !transitions.is_empty() {
                out.push(RawAction {
                    name: orb.to_string(),
                    cost_div: cost,
                    is_restart: false,
                    transitions,
                    estimates: dedup_estimates(&ests),
                });
            }
        }
    }

    fn push_fracture_actions(&mut self, st: MdpState, out: &mut Vec<RawAction>) {
        if !self.spec.allow_fracture || st.fractured != FRAC_NONE || st.hit_mask == 0 {
            return;
        }
        let (hp, hs) = self.hit_counts(st.hit_mask);
        let total_mods = hp + hs + st.junk_p + st.junk_s;
        // PoE2 1.0 rule: Fracturing Orb requires >= 4 fracturable (non-desecrated) explicit mods.
        let desec_count = u8::from(st.desec_state != DESEC_NONE);
        let fracturable_mods = total_mods.saturating_sub(desec_count);
        if fracturable_mods < 4 {
            return;
        }
        let fracturable_hits = (hp + hs).saturating_sub(u8::from(st.desec_state == DESEC_HIT));
        if fracturable_hits == 0 {
            return;
        }
        let Some(cost) =
            price_div_strict(self.prices, "Fracturing Orb", &mut self.missing_prices)
        else {
            return;
        };

        let total_f = f64::from(fracturable_mods);
        let p_hit = f64::from(fracturable_hits) / total_f;
        let mut raw = vec![(
            MdpState {
                fractured: FRAC_HIT,
                ..st
            },
            p_hit,
        )];
        let fracturable_junk = fracturable_mods.saturating_sub(fracturable_hits);
        if fracturable_junk > 0 {
            let total_junk = st.junk_p + st.junk_s;
            let p_junk_total = f64::from(fracturable_junk) / total_f;
            if total_junk > 0 {
                let p_jp = p_junk_total * (f64::from(st.junk_p) / f64::from(total_junk));
                let p_js = p_junk_total * (f64::from(st.junk_s) / f64::from(total_junk));
                if p_jp > 0.0 {
                    raw.push((
                        MdpState {
                            fractured: FRAC_JUNK_P,
                            ..st
                        },
                        p_jp,
                    ));
                }
                if p_js > 0.0 {
                    raw.push((
                        MdpState {
                            fractured: FRAC_JUNK_S,
                            ..st
                        },
                        p_js,
                    ));
                }
            }
        }
        let transitions = merge_state_transitions(raw);
        if !transitions.is_empty() {
            out.push(RawAction {
                name: "Fracturing Orb".to_string(),
                cost_div: cost,
                is_restart: false,
                transitions,
                estimates: Vec::new(),
            });
        }
    }
}

fn essence_matches_target_in(
    db: &Poe2Db,
    slot_key: &str,
    ess: &EssenceMod,
    target: &CompiledTarget,
) -> bool {
    if !target.allow_essence {
        return false;
    }
    let ess_side = if ess.side.eq_ignore_ascii_case("prefix") {
        AffixSide::Prefix
    } else if ess.side.eq_ignore_ascii_case("suffix") {
        AffixSide::Suffix
    } else {
        return false;
    };
    if target.side != ess_side || !target.matches_family(&ess.family) {
        return false;
    }
    if let Some(limit) = target.max_tier {
        let side_s = side_to_str(ess_side);
        let (_, _, resolved_tier) =
            db.lookup_mod_meta_with_tier(slot_key, side_s, "", &ess.text, false);
        if resolved_tier > 0 {
            return resolved_tier <= limit;
        }
        if let Some(slot_db) = db.slot_db(slot_key)
            && !slot_db.tierless_mod_meets_core_max_tier(
                side_s,
                &ess.family,
                &ess.text,
                ess.ilvl,
                limit,
            )
        {
            return false;
        }
    }
    true
}

#[allow(clippy::too_many_arguments)]
fn push_removal_tag_branches(
    base_after_remove: MdpState,
    branch_prob: f64,
    group_total_before: u8,
    group_unfrac_before: u8,
    group_has_desec: bool,
    group_has_crafted: bool,
    transform: &impl Fn(MdpState) -> MdpState,
    raw: &mut Vec<(MdpState, f64)>,
) {
    if branch_prob <= 0.0 || group_unfrac_before == 0 {
        return;
    }
    let m_u = f64::from(group_unfrac_before);
    let m_tot = f64::from(group_total_before.max(group_unfrac_before));

    match (group_has_desec, group_has_crafted) {
        (false, false) => {
            raw.push((transform(base_after_remove), branch_prob));
        }
        (true, false) => {
            let p_clear = 1.0 / m_u;
            raw.push((
                transform(MdpState {
                    desec_state: DESEC_NONE,
                    ..base_after_remove
                }),
                branch_prob * p_clear,
            ));
            if group_unfrac_before > 1 {
                raw.push((transform(base_after_remove), branch_prob * (1.0 - p_clear)));
            }
        }
        (false, true) => {
            let p_clear = 1.0 / m_tot;
            raw.push((
                transform(MdpState {
                    crafted_used: false,
                    crafted_junk: false,
                    ..base_after_remove
                }),
                branch_prob * p_clear,
            ));
            if p_clear < 1.0 - 1e-12 {
                raw.push((transform(base_after_remove), branch_prob * (1.0 - p_clear)));
            }
        }
        (true, true) => {
            if group_total_before <= 1 {
                raw.push((
                    transform(MdpState {
                        desec_state: DESEC_NONE,
                        crafted_used: false,
                        crafted_junk: false,
                        ..base_after_remove
                    }),
                    branch_prob,
                ));
            } else {
                let p_desec = 1.0 / m_u;
                let p_crafted = ((m_u - 1.0) / m_u) * (1.0 / (m_tot - 1.0));
                let p_neither = (1.0 - p_desec - p_crafted).max(0.0);
                raw.push((
                    transform(MdpState {
                        desec_state: DESEC_NONE,
                        ..base_after_remove
                    }),
                    branch_prob * p_desec,
                ));
                if p_crafted > 1e-15 {
                    raw.push((
                        transform(MdpState {
                            crafted_used: false,
                            crafted_junk: false,
                            ..base_after_remove
                        }),
                        branch_prob * p_crafted,
                    ));
                }
                if p_neither > 1e-15 {
                    raw.push((transform(base_after_remove), branch_prob * p_neither));
                }
            }
        }
    }
}

fn validate_spec_scalars(spec: &MdpSpec) -> Result<(), MdpError> {
    let check_non_neg = |name: &str, v: f64| -> Result<(), MdpError> {
        if !v.is_finite() || v < 0.0 {
            Err(MdpError::InvalidParameter {
                name: name.to_string(),
                reason: format!("must be finite and >= 0.0, got {v}"),
            })
        } else {
            Ok(())
        }
    };
    if spec.ilvl == 0 || spec.ilvl > 100 {
        return Err(MdpError::InvalidParameter {
            name: "ilvl".to_string(),
            reason: format!("must be in 1..=100, got {}", spec.ilvl),
        });
    }
    if spec.max_p_override > 6 {
        return Err(MdpError::InvalidParameter {
            name: "max_p_override".to_string(),
            reason: format!("must be 0 (slot default) or in 1..=6, got {}", spec.max_p_override),
        });
    }
    if spec.max_s_override > 6 {
        return Err(MdpError::InvalidParameter {
            name: "max_s_override".to_string(),
            reason: format!("must be 0 (slot default) or in 1..=6, got {}", spec.max_s_override),
        });
    }
    check_non_neg("recovery.base_cost_div", spec.recovery.base_cost_div)?;
    check_non_neg("recovery.reforge_fee_div", spec.recovery.reforge_fee_div)?;
    check_non_neg("recovery.bailout_value_div", spec.recovery.bailout_value_div)?;
    for (&hits, &val) in &spec.recovery.partial_hit_resale_div {
        check_non_neg(&format!("recovery.partial_hit_resale_div[{hits}]"), val)?;
    }
    if let Some(mp) = spec.market_price_div
        && (!mp.is_finite() || mp <= 0.0)
    {
        return Err(MdpError::InvalidParameter {
            name: "market_price_div".to_string(),
            reason: format!("must be finite and > 0.0, got {mp}"),
        });
    }
    Ok(())
}

fn hit_counts_for(targets: &[CompiledTarget], hit_mask: u8) -> (u8, u8) {
    let mut hp = 0u8;
    let mut hs = 0u8;
    for (i, t) in targets.iter().enumerate() {
        if (hit_mask & (1u8 << i)) != 0 {
            if t.side == AffixSide::Prefix {
                hp += 1;
            } else {
                hs += 1;
            }
        }
    }
    (hp, hs)
}

fn ordered_junk_families(pool: &[PooledTier], all_target_fams: &[String]) -> Vec<String> {
    let mut weight_by_fam: BTreeMap<String, u64> = BTreeMap::new();
    for t in pool {
        if all_target_fams.iter().any(|tf| shares_group(tf, &t.family)) {
            continue;
        }
        *weight_by_fam.entry(t.family.clone()).or_insert(0) += u64::from(t.weight);
    }
    let mut items: Vec<(String, u64)> = weight_by_fam.into_iter().collect();
    items.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    items.into_iter().map(|(f, _)| f).collect()
}

// =========================================================================
// Exact Bellman Solver: Howard Policy Iteration + Iterative Tarjan SCC
// =========================================================================

#[derive(Clone, Debug)]
pub(crate) struct PolicySolveResult {
    pub values: Vec<f64>,
    pub policy: Vec<Option<usize>>,
    pub active: Vec<bool>,
    pub bellman_residual: f64,
    pub iterations: usize,
    pub converged: bool,
}

#[inline]
fn q_value(act: &IndexedAction, values: &[f64]) -> f64 {
    let mut total = act.cost_div;
    for &(nxt, p) in &act.transitions {
        total += p * values[nxt];
    }
    total
}

/// Iterative Tarjan Strongly Connected Components over `adj[0..n]`.
/// Returns SCCs in reverse topological order (sink SCCs first).
fn tarjan_scc_iterative(n: usize, active: &[bool], adj: &[Vec<usize>]) -> Vec<Vec<usize>> {
    let mut index_counter = 0usize;
    let mut index = vec![None::<usize>; n];
    let mut lowlink = vec![0usize; n];
    let mut on_stack = vec![false; n];
    let mut tarjan_stack: Vec<usize> = Vec::new();
    let mut call_stack: Vec<(usize, usize)> = Vec::new();
    let mut sccs: Vec<Vec<usize>> = Vec::new();

    for start in 0..n {
        if !active[start] || index[start].is_some() {
            continue;
        }
        index[start] = Some(index_counter);
        lowlink[start] = index_counter;
        index_counter += 1;
        tarjan_stack.push(start);
        on_stack[start] = true;
        call_stack.push((start, 0));

        while let Some((v, next_edge)) = call_stack.last_mut() {
            let v_node = *v;
            if *next_edge < adj[v_node].len() {
                let w = adj[v_node][*next_edge];
                *next_edge += 1;
                if !active[w] {
                    continue;
                }
                if index[w].is_none() {
                    index[w] = Some(index_counter);
                    lowlink[w] = index_counter;
                    index_counter += 1;
                    tarjan_stack.push(w);
                    on_stack[w] = true;
                    call_stack.push((w, 0));
                } else if on_stack[w]
                    && let Some(wi) = index[w]
                    && wi < lowlink[v_node]
                {
                    lowlink[v_node] = wi;
                }
            } else {
                call_stack.pop();
                if let Some(&(parent, _)) = call_stack.last()
                    && lowlink[v_node] < lowlink[parent]
                {
                    lowlink[parent] = lowlink[v_node];
                }
                if Some(lowlink[v_node]) == index[v_node] {
                    let mut comp = Vec::new();
                    while let Some(w) = tarjan_stack.pop() {
                        on_stack[w] = false;
                        comp.push(w);
                        if w == v_node {
                            break;
                        }
                    }
                    sccs.push(comp);
                }
            }
        }
    }

    sccs
}

/// Evaluate a fixed policy `pi` exactly by Tarjan SCC decomposition + `solve_linear_system`.
fn evaluate_policy_exact(
    n: usize,
    is_goal: &[bool],
    active: &[bool],
    actions: &[Vec<IndexedAction>],
    policy: &[Option<usize>],
) -> Result<Vec<f64>, MdpError> {
    let mut adj: Vec<Vec<usize>> = vec![Vec::new(); n];
    let mut eval_node = vec![false; n];
    for u in 0..n {
        if !active[u] || is_goal[u] {
            continue;
        }
        let Some(ai) = policy[u] else {
            return Err(MdpError::LinearSolveFailed(format!(
                "missing policy action for active state {u}"
            )));
        };
        eval_node[u] = true;
        for &(v, p) in &actions[u][ai].transitions {
            if p > 0.0 && !is_goal[v] {
                adj[u].push(v);
            }
        }
    }

    let sccs = tarjan_scc_iterative(n, &eval_node, &adj);
    let mut values = vec![0.0_f64; n];
    let mut local_idx = vec![usize::MAX; n];

    for comp in &sccs {
        if comp.len() == 1 {
            let u = comp[0];
            let Some(ai) = policy[u] else {
                return Err(MdpError::LinearSolveFailed(format!(
                    "missing policy action for singleton state {u}"
                )));
            };
            let act = &actions[u][ai];
            let mut p_self = 0.0_f64;
            let mut rhs = act.cost_div;
            for &(v, p) in &act.transitions {
                if v == u {
                    p_self += p;
                } else {
                    rhs += p * values[v];
                }
            }
            let denom = 1.0 - p_self;
            if !denom.is_finite() || denom.abs() < SINGLETON_DENOM_TOL {
                return Err(MdpError::LinearSolveFailed(format!(
                    "improper self-loop at state {u} (1 - p_self = {denom})"
                )));
            }
            values[u] = rhs / denom;
            continue;
        }

        let k = comp.len();
        for (idx, &u) in comp.iter().enumerate() {
            local_idx[u] = idx;
        }

        if k > 24 {
            // Exact sparse elimination for large SCCs (e.g. 500-800 states coupled solely via
            // Restart -> state 0): eliminates degree-0/1/low-fill rows in O(k) and solves only
            // the tiny dense core (typically 1..=15 states), preserving exact 1e-13 accuracy.
            let mut sparse_rows: Vec<(f64, Vec<(usize, f64)>)> = Vec::with_capacity(k);
            let mut err_msg: Option<String> = None;
            for (i, &u) in comp.iter().enumerate() {
                let Some(ai) = policy[u] else {
                    err_msg = Some(format!("missing policy action for SCC state {u}"));
                    break;
                };
                let act = &actions[u][ai];
                let mut rhs_i = act.cost_div;
                let mut p_self = 0.0_f64;
                let mut edges: Vec<(usize, f64)> = Vec::with_capacity(act.transitions.len());
                for &(v, p) in &act.transitions {
                    let lv = local_idx[v];
                    if lv == i {
                        p_self += p;
                    } else if lv != usize::MAX {
                        if let Some(entry) = edges.iter_mut().find(|(c, _)| *c == lv) {
                            entry.1 += p;
                        } else if p != 0.0 {
                            edges.push((lv, p));
                        }
                    } else {
                        rhs_i += p * values[v];
                    }
                }
                let denom = 1.0 - p_self;
                if !denom.is_finite() || denom.abs() < SINGLETON_DENOM_TOL {
                    err_msg = Some(format!("singular SCC diagonal at state {u}"));
                    break;
                }
                let inv = 1.0 / denom;
                rhs_i *= inv;
                for (_, w) in &mut edges {
                    *w *= inv;
                }
                sparse_rows.push((rhs_i, edges));
            }
            for &u in comp {
                local_idx[u] = usize::MAX;
            }
            if let Some(msg) = err_msg {
                return Err(MdpError::LinearSolveFailed(msg));
            }
            let sol = solve_sparse_scc_exact(sparse_rows)?;
            for (i, &u) in comp.iter().enumerate() {
                values[u] = sol[i];
            }
            continue;
        }

        let mut mat = vec![vec![0.0_f64; k]; k];
        let mut rhs = vec![0.0_f64; k];
        for (i, &u) in comp.iter().enumerate() {
            mat[i][i] = 1.0;
            let Some(ai) = policy[u] else {
                for &node in comp {
                    local_idx[node] = usize::MAX;
                }
                return Err(MdpError::LinearSolveFailed(format!(
                    "missing policy action for SCC state {u}"
                )));
            };
            let act = &actions[u][ai];
            rhs[i] = act.cost_div;
            for &(v, p) in &act.transitions {
                let lv = local_idx[v];
                if lv != usize::MAX {
                    mat[i][lv] -= p;
                } else {
                    rhs[i] += p * values[v];
                }
            }
        }

        for &u in comp {
            local_idx[u] = usize::MAX;
        }

        let sol = solve_linear_system(&mat, &rhs)
            .map_err(|e| MdpError::LinearSolveFailed(e.to_string()))?;
        for (i, &u) in comp.iter().enumerate() {
            values[u] = sol[i];
        }
    }

    Ok(values)
}

type SparseRow = (f64, Vec<(usize, f64)>);
type SparseElimEntry = (usize, f64, Vec<(usize, f64)>);

/// Exact sparse linear solver for an SCC system `v_i = rhs_i + sum_{(j, w) in edges_i} w * v_j`:
/// greedily eliminates degree-0, degree-1, and low-fill variables without increasing fill-in,
/// solves the tiny remaining core with dense partial-pivoting `solve_linear_system`, and
/// back-substitutes in reverse order.
fn solve_sparse_scc_exact(mut rows: Vec<SparseRow>) -> Result<Vec<f64>, MdpError> {
    let k = rows.len();
    let mut rev: Vec<Vec<usize>> = vec![Vec::new(); k];
    for (i, (_, edges)) in rows.iter().enumerate() {
        for &(j, _) in edges {
            rev[j].push(i);
        }
    }

    let mut eliminated = vec![false; k];
    let mut elim_stack: Vec<SparseElimEntry> = Vec::with_capacity(k);
    let mut queue: VecDeque<usize> = VecDeque::new();
    let mut in_queue = vec![false; k];

    for (i, (_, edges)) in rows.iter().enumerate() {
        if edges.len() <= 1 {
            queue.push_back(i);
            in_queue[i] = true;
        }
    }

    let mut remaining = k;
    let try_eliminate = |u: usize,
                         rows: &mut [SparseRow],
                         rev: &mut [Vec<usize>],
                         eliminated: &mut [bool],
                         elim_stack: &mut Vec<SparseElimEntry>,
                         queue: &mut VecDeque<usize>,
                         in_queue: &mut [bool]|
     -> Result<bool, MdpError> {
        if eliminated[u] {
            return Ok(false);
        }
        let u_rhs = rows[u].0;
        let u_edges = std::mem::take(&mut rows[u].1);
        eliminated[u] = true;

        let parents = std::mem::take(&mut rev[u]);
        for p in parents {
            if eliminated[p] || p == u {
                continue;
            }
            let Some(pos) = rows[p].1.iter().position(|&(c, _)| c == u) else {
                continue;
            };
            let coef = rows[p].1.swap_remove(pos).1;
            if coef.abs() <= 1e-18 {
                if rows[p].1.len() <= 1 && !in_queue[p] {
                    queue.push_back(p);
                    in_queue[p] = true;
                }
                continue;
            }
            rows[p].0 += coef * u_rhs;
            let mut self_loop = 0.0_f64;
            for &(target, w) in &u_edges {
                let prod = coef * w;
                if target == p {
                    self_loop += prod;
                } else if let Some(existing) = rows[p].1.iter_mut().find(|(c, _)| *c == target) {
                    existing.1 += prod;
                } else {
                    rows[p].1.push((target, prod));
                    rev[target].push(p);
                }
            }
            rows[p].1.retain(|&(_, w)| w.abs() > 1e-18);
            if self_loop.abs() > 1e-18 {
                let denom = 1.0 - self_loop;
                if !denom.is_finite() || denom.abs() < SINGLETON_DENOM_TOL {
                    return Err(MdpError::LinearSolveFailed(format!(
                        "singular self-loop during sparse SCC elimination at local row {p}"
                    )));
                }
                let inv = 1.0 / denom;
                rows[p].0 *= inv;
                for (_, w) in &mut rows[p].1 {
                    *w *= inv;
                }
            }
            if rows[p].1.len() <= 1 && !in_queue[p] {
                queue.push_back(p);
                in_queue[p] = true;
            }
        }
        elim_stack.push((u, u_rhs, u_edges));
        Ok(true)
    };

    // Phase 1: zero-fill elimination of all degree <= 1 rows (eliminates Restart & DAG chains).
    while let Some(u) = queue.pop_front() {
        in_queue[u] = false;
        if eliminated[u] || rows[u].1.len() > 1 || remaining <= 1 {
            continue;
        }
        if try_eliminate(
            u,
            &mut rows,
            &mut rev,
            &mut eliminated,
            &mut elim_stack,
            &mut queue,
            &mut in_queue,
        )? {
            remaining -= 1;
        }
    }

    // Phase 2: Markowitz low-fill elimination (rows with <= 2 outgoing edges or <= 2 parents)
    // until the remaining core is tiny (`<= 24` rows) or no low-fill pivot exists.
    while remaining > 24 {
        let mut best_u: Option<(usize, usize)> = None;
        for u in 0..k {
            if eliminated[u] {
                continue;
            }
            let out_d = rows[u].1.len();
            if out_d <= 1 {
                best_u = Some((u, 0));
                break;
            }
            let in_d = rev[u].iter().filter(|&&p| !eliminated[p] && p != u).count();
            if out_d <= 2 || in_d <= 2 {
                let score = out_d.saturating_mul(in_d);
                if score <= 8 && best_u.is_none_or(|(_, bs)| score < bs) {
                    best_u = Some((u, score));
                }
            }
        }
        let Some((u, _)) = best_u else {
            break;
        };
        if try_eliminate(
            u,
            &mut rows,
            &mut rev,
            &mut eliminated,
            &mut elim_stack,
            &mut queue,
            &mut in_queue,
        )? {
            remaining -= 1;
        }
        while let Some(q_u) = queue.pop_front() {
            in_queue[q_u] = false;
            if eliminated[q_u] || rows[q_u].1.len() > 1 || remaining <= 1 {
                continue;
            }
            if try_eliminate(
                q_u,
                &mut rows,
                &mut rev,
                &mut eliminated,
                &mut elim_stack,
                &mut queue,
                &mut in_queue,
            )? {
                remaining -= 1;
            }
        }
    }

    // Phase 3: solve the tiny remaining core with exact dense partial-pivoting Gaussian elimination.
    let core_nodes: Vec<usize> = (0..k).filter(|&i| !eliminated[i]).collect();
    let kc = core_nodes.len();
    let mut core_pos = vec![usize::MAX; k];
    for (ci, &u) in core_nodes.iter().enumerate() {
        core_pos[u] = ci;
    }

    let mut mat = vec![vec![0.0_f64; kc]; kc];
    let mut rhs = vec![0.0_f64; kc];
    for (ci, &u) in core_nodes.iter().enumerate() {
        mat[ci][ci] = 1.0;
        rhs[ci] = rows[u].0;
        for &(j, w) in &rows[u].1 {
            let cj = core_pos[j];
            if cj != usize::MAX {
                mat[ci][cj] -= w;
            }
        }
    }

    let core_sol = solve_linear_system(&mat, &rhs)
        .map_err(|e| MdpError::LinearSolveFailed(e.to_string()))?;

    let mut sol = vec![0.0_f64; k];
    for (ci, &u) in core_nodes.iter().enumerate() {
        sol[u] = core_sol[ci];
    }

    // Phase 4: exact reverse back-substitution.
    for (u, u_rhs, u_edges) in elim_stack.into_iter().rev() {
        let mut v = u_rhs;
        for (j, w) in u_edges {
            v += w * sol[j];
        }
        sol[u] = v;
    }
    Ok(sol)
}

/// Verify via reverse BFS that every active state reaches a goal under fixed policy `policy`.
fn is_policy_proper(
    n: usize,
    is_goal: &[bool],
    active: &[bool],
    actions: &[Vec<IndexedAction>],
    policy: &[Option<usize>],
) -> bool {
    let mut rev: Vec<Vec<usize>> = vec![Vec::new(); n];
    let mut reached = vec![false; n];
    let mut q = VecDeque::new();
    for u in 0..n {
        if !active[u] {
            continue;
        }
        if is_goal[u] {
            reached[u] = true;
            q.push_back(u);
            continue;
        }
        let Some(ai) = policy[u] else {
            return false;
        };
        for &(v, p) in &actions[u][ai].transitions {
            if p > 0.0 && active[v] {
                rev[v].push(u);
            }
        }
    }
    while let Some(v) = q.pop_front() {
        for &u in &rev[v] {
            if !reached[u] {
                reached[u] = true;
                q.push_back(u);
            }
        }
    }
    (0..n).all(|u| !active[u] || reached[u])
}

type ProperPolicyInit = (Vec<bool>, Vec<Vec<IndexedAction>>, Vec<Option<usize>>);

/// Prune dead-end states/actions and construct a guaranteed-proper initial policy via reverse BFS.
fn init_proper_policy(
    n: usize,
    start_idx: usize,
    is_goal: &[bool],
    raw_actions: &[Vec<IndexedAction>],
) -> Result<ProperPolicyInit, MdpError> {
    let mut active = vec![true; n];
    let mut actions = raw_actions.to_vec();

    // Fixed-point pruning: keep only states that can reach a goal AND actions whose every outcome
    // stays inside the active set.
    loop {
        let mut changed = false;

        // 1. Reverse BFS from goals over currently active states/actions.
        let mut rev: Vec<Vec<usize>> = vec![Vec::new(); n];
        let mut can_reach = vec![false; n];
        let mut q = VecDeque::new();
        for u in 0..n {
            if !active[u] {
                continue;
            }
            if is_goal[u] {
                can_reach[u] = true;
                q.push_back(u);
            } else {
                for act in &actions[u] {
                    for &(v, p) in &act.transitions {
                        if p > 0.0 && active[v] {
                            rev[v].push(u);
                        }
                    }
                }
            }
        }
        while let Some(v) = q.pop_front() {
            for &u in &rev[v] {
                if active[u] && !can_reach[u] {
                    can_reach[u] = true;
                    q.push_back(u);
                }
            }
        }
        for u in 0..n {
            if active[u] && !can_reach[u] {
                active[u] = false;
                actions[u].clear();
                changed = true;
            }
        }

        // 2. Drop actions with any outcome outside `active`, and drop non-goal states with 0 actions.
        for u in 0..n {
            if !active[u] || is_goal[u] {
                continue;
            }
            let before = actions[u].len();
            actions[u].retain(|act| {
                !act.transitions.is_empty()
                    && act.transitions.iter().all(|&(v, p)| p <= 0.0 || active[v])
            });
            if actions[u].len() != before {
                changed = true;
            }
            if actions[u].is_empty() {
                active[u] = false;
                changed = true;
            }
        }

        if !changed {
            break;
        }
    }

    if !active[start_idx] {
        return Err(MdpError::UnreachableGoal {
            reason: "no legal sequence of priced actions reaches all target modifiers".to_string(),
        });
    }

    // Reverse BFS from goals over surviving actions to assign a guaranteed-proper initial policy.
    let mut rev: Vec<Vec<(usize, usize)>> = vec![Vec::new(); n];
    let mut visited = vec![false; n];
    let mut policy = vec![None::<usize>; n];
    let mut q = VecDeque::new();

    for u in 0..n {
        if !active[u] {
            continue;
        }
        if is_goal[u] {
            visited[u] = true;
            q.push_back(u);
        } else {
            for (ai, act) in actions[u].iter().enumerate() {
                for &(v, p) in &act.transitions {
                    if p > 0.0 && active[v] {
                        rev[v].push((u, ai));
                    }
                }
            }
        }
    }
    while let Some(v) = q.pop_front() {
        for &(u, ai) in &rev[v] {
            if active[u] && !visited[u] {
                visited[u] = true;
                policy[u] = Some(ai);
                q.push_back(u);
            }
        }
    }

    if !visited[start_idx] {
        return Err(MdpError::UnreachableGoal {
            reason: "start state has no proper policy to goal".to_string(),
        });
    }

    Ok((active, actions, policy))
}

/// Run exact Howard Policy Iteration with iterative Tarjan SCC evaluation.
pub(crate) fn solve_policy_iteration(
    n: usize,
    start_idx: usize,
    is_goal: &[bool],
    raw_actions: &[Vec<IndexedAction>],
) -> Result<(PolicySolveResult, Vec<Vec<IndexedAction>>), MdpError> {
    if is_goal[start_idx] {
        return Ok((
            PolicySolveResult {
                values: vec![0.0; n],
                policy: vec![None; n],
                active: (0..n).map(|i| i == start_idx).collect(),
                bellman_residual: 0.0,
                iterations: 0,
                converged: true,
            },
            raw_actions.to_vec(),
        ));
    }

    let (active, actions, mut policy) = init_proper_policy(n, start_idx, is_goal, raw_actions)?;

    let mut values = vec![0.0_f64; n];
    let mut converged = false;
    let mut iterations = 0usize;

    for iter in 1..=MAX_POLICY_ITERS {
        iterations = iter;
        values = evaluate_policy_exact(n, is_goal, &active, &actions, &policy)?;

        let mut improved = false;
        for u in 0..n {
            if !active[u] || is_goal[u] {
                continue;
            }
            let Some(cur_ai) = policy[u] else { continue };
            let q_cur = q_value(&actions[u][cur_ai], &values);
            let mut best_ai = cur_ai;
            let mut q_best = q_cur;
            for (ai, act) in actions[u].iter().enumerate() {
                let q = q_value(act, &values);
                if q < q_best - POLICY_IMPROVE_TOL {
                    q_best = q;
                    best_ai = ai;
                }
            }
            if best_ai != cur_ai {
                policy[u] = Some(best_ai);
                improved = true;
            }
        }

        if !improved {
            converged = true;
            break;
        }
    }

    // Final exact evaluation & Bellman optimality residual verification.
    if !converged {
        values = evaluate_policy_exact(n, is_goal, &active, &actions, &policy)?;
    }
    let mut bellman_residual = 0.0_f64;
    for u in 0..n {
        if !active[u] || is_goal[u] {
            continue;
        }
        let mut best_q = f64::INFINITY;
        for act in &actions[u] {
            let q = q_value(act, &values);
            if q < best_q {
                best_q = q;
            }
        }
        let diff = (values[u] - best_q).abs();
        if diff > bellman_residual {
            bellman_residual = diff;
        }
    }

    Ok((
        PolicySolveResult {
            values,
            policy,
            active,
            bellman_residual,
            iterations,
            converged,
        },
        actions,
    ))
}

fn clamp_negative_restarts(actions: &[Vec<IndexedAction>]) -> Vec<Vec<IndexedAction>> {
    actions
        .iter()
        .map(|row| {
            row.iter()
                .map(|a| {
                    let mut cloned = a.clone();
                    if cloned.is_restart && cloned.cost_div < 0.0 {
                        cloned.cost_div = 0.0;
                    }
                    cloned
                })
                .collect()
        })
        .collect()
}

// =========================================================================
// Public Entry Points
// =========================================================================

/// Solve a target-spec crafting MDP against `db` and `prices`.
pub fn solve_mdp(
    db: &Poe2Db,
    spec: &MdpSpec,
    prices: &SolverPrices,
) -> Result<MdpSolution, MdpError> {
    solve_mdp_with_slots(db, spec, prices, &[])
}

/// Solve a target-spec crafting MDP and also return the optimal [`MdpPolicyRow`] for EVERY
/// explored reachable non-goal [`MdpState`] (including off-policy states such as bricked Rares
/// reached via Alchemy or trade purchases), enabling `<0.1ms` O(1) live state lookups.
pub fn solve_mdp_with_full_policy(
    db: &Poe2Db,
    spec: &MdpSpec,
    prices: &SolverPrices,
) -> Result<(MdpSolution, HashMap<MdpState, MdpPolicyRow>), MdpError> {
    solve_mdp_inner(db, spec, prices, &[], true, None)
}

/// Like [`solve_mdp_with_full_policy`], optionally seeding an additional valid [`MdpState`]
/// (e.g. a mid-craft Rare holding a non-target `{ Crafted }` junk mod) into the BFS graph while
/// keeping `builder.start` as the Restart target (`states[0]`).
pub fn solve_mdp_with_full_policy_and_seed(
    db: &Poe2Db,
    spec: &MdpSpec,
    prices: &SolverPrices,
    extra_seed: Option<MdpState>,
) -> Result<(MdpSolution, HashMap<MdpState, MdpPolicyRow>), MdpError> {
    solve_mdp_inner(db, spec, prices, &[], true, extra_seed)
}

/// Solve a target-spec crafting MDP against `db` and `prices`, accepting optional extra slot keys
/// discovered from a custom `poe2db_1_0.json`.
pub fn solve_mdp_with_slots(
    db: &Poe2Db,
    spec: &MdpSpec,
    prices: &SolverPrices,
    extra_slot_keys: &[String],
) -> Result<MdpSolution, MdpError> {
    let (sol, _) = solve_mdp_inner(db, spec, prices, extra_slot_keys, false, None)?;
    Ok(sol)
}

fn solve_mdp_inner(
    db: &Poe2Db,
    spec: &MdpSpec,
    prices: &SolverPrices,
    extra_slot_keys: &[String],
    include_full_policy: bool,
    extra_seed: Option<MdpState>,
) -> Result<(MdpSolution, HashMap<MdpState, MdpPolicyRow>), MdpError> {
    let mut builder = CraftMdpBuilder::new(db, spec, prices, extra_slot_keys)?;
    let max_states = spec.max_states.unwrap_or(DEFAULT_MAX_STATES).max(1);

    // 1. Forward BFS from `start` (and optional valid `extra_seed`) to discover all reachable
    //    states and build transitions.
    let mut states: Vec<MdpState> = Vec::new();
    let mut state_to_idx: HashMap<MdpState, usize> = HashMap::new();
    let mut raw_actions_by_state: Vec<Vec<RawAction>> = Vec::new();
    let mut queue: VecDeque<usize> = VecDeque::new();

    state_to_idx.insert(builder.start, 0);
    states.push(builder.start);
    raw_actions_by_state.push(Vec::new());
    queue.push_back(0);
    if let Some(seed) = extra_seed
        && seed != builder.start
        && (seed.hit_mask & !builder.goal_mask) == 0
    {
        let (hp, hs) = builder.hit_counts(seed.hit_mask);
        let (cap_p, cap_s) = match seed.rarity {
            RARITY_NORMAL => (0u8, 0u8),
            RARITY_MAGIC => (1u8.min(builder.max_p), 1u8.min(builder.max_s)),
            _ => (builder.max_p, builder.max_s),
        };
        if hp + seed.junk_p <= cap_p && hs + seed.junk_s <= cap_s {
            state_to_idx.insert(seed, 1);
            states.push(seed);
            raw_actions_by_state.push(Vec::new());
            queue.push_back(1);
        }
    }

    while let Some(u) = queue.pop_front() {
        let st = states[u];
        let acts = builder.actions_for(st);
        for act in &acts {
            for &(nxt, p) in &act.transitions {
                if p <= 0.0 {
                    continue;
                }
                if let std::collections::hash_map::Entry::Vacant(entry) = state_to_idx.entry(nxt) {
                    let next_idx = states.len();
                    if next_idx + 1 > max_states {
                        return Err(MdpError::StateSpaceExceeded {
                            count: next_idx + 1,
                            max: max_states,
                        });
                    }
                    entry.insert(next_idx);
                    states.push(nxt);
                    raw_actions_by_state.push(Vec::new());
                    queue.push_back(next_idx);
                }
            }
        }
        raw_actions_by_state[u] = acts;
    }

    let n = states.len();
    let is_goal: Vec<bool> = states
        .iter()
        .map(|s| s.hit_mask == builder.goal_mask)
        .collect();
    let indexed_actions: Vec<Vec<IndexedAction>> = raw_actions_by_state
        .into_iter()
        .map(|acts| {
            acts.into_iter()
                .map(|a| IndexedAction {
                    name: a.name,
                    cost_div: a.cost_div,
                    is_restart: a.is_restart,
                    transitions: a
                        .transitions
                        .into_iter()
                        .filter_map(|(st, p)| state_to_idx.get(&st).copied().map(|idx| (idx, p)))
                        .collect(),
                    estimates: a.estimates,
                })
                .collect()
        })
        .collect();

    // 2. Exact Howard Policy Iteration + negative-restart profit-cycle guard.
    let has_negative_restart = indexed_actions
        .iter()
        .flatten()
        .any(|a| a.is_restart && a.cost_div < 0.0);

    let mut warnings: Vec<String> = Vec::new();
    let (solved, final_actions) = match solve_policy_iteration(n, 0, &is_goal, &indexed_actions) {
        Ok((res, acts)) => {
            let min_v = res
                .values
                .iter()
                .enumerate()
                .filter(|&(i, _)| res.active[i])
                .map(|(_, &v)| v)
                .fold(f64::INFINITY, f64::min);
            let proper = is_policy_proper(n, &is_goal, &res.active, &acts, &res.policy);
            if has_negative_restart
                && (!res.converged
                    || !proper
                    || !min_v.is_finite()
                    || min_v < -1e-6
                    || (spec.recovery.base_cost_div + res.values[0]) < 0.0)
            {
                warnings.push(
                    "Bailout/partial-hit resale exceeded base cost, creating a negative-cost restart profit cycle; clamped restart costs to >= 0.0d and re-solved."
                        .to_string(),
                );
                let clamped = clamp_negative_restarts(&indexed_actions);
                solve_policy_iteration(n, 0, &is_goal, &clamped)?
            } else {
                (res, acts)
            }
        }
        Err(err) if has_negative_restart => {
            warnings.push(format!(
                "Negative-cost restart profit cycle encountered ({err}); clamped restart costs to >= 0.0d and re-solved."
            ));
            let clamped = clamp_negative_restarts(&indexed_actions);
            solve_policy_iteration(n, 0, &is_goal, &clamped)?
        }
        Err(err) => return Err(err),
    };

    let expected_remaining_div = solved.values[0];
    let expected_cost_div = spec.recovery.base_cost_div + expected_remaining_div;

    // 3. Extract reachable policy rows in BFS order from `start`.
    let mut policy_rows: Vec<MdpPolicyRow> = Vec::new();
    let mut all_estimates: Vec<&'static Estimate> = Vec::new();
    let mut seen = vec![false; n];
    let mut bfs = VecDeque::new();
    seen[0] = true;
    bfs.push_back(0usize);

    while let Some(u) = bfs.pop_front() {
        if is_goal[u] {
            continue;
        }
        let Some(ai) = solved.policy[u] else {
            continue;
        };
        let act = &final_actions[u][ai];
        let cur_hits = states[u].hit_mask.count_ones();
        let p_progress_raw: f64 = act
            .transitions
            .iter()
            .filter(|&&(v, _)| states[v].hit_mask.count_ones() > cur_hits)
            .map(|&(_, p)| p)
            .sum();
        let p_progress = if p_progress_raw <= 0.0 {
            0.0
        } else {
            p_progress_raw
        };
        for &(v, p) in &act.transitions {
            if p > 1e-12 && !seen[v] {
                seen[v] = true;
                bfs.push_back(v);
            }
        }
        let row_estimates = poe2_craft_solver::estimates::labels(act.estimates.iter().copied());
        all_estimates.extend(act.estimates.iter().copied());
        policy_rows.push(MdpPolicyRow {
            state: states[u],
            state_label: builder.describe_state(states[u]),
            action: act.name.clone(),
            step_cost_div: act.cost_div,
            p_progress,
            expected_remaining_div: solved.values[u],
            estimates: row_estimates,
        });
    }

    // 4. Deterministic Monte Carlo rollouts under optimal policy.
    let mut samples: Vec<f64> = Vec::with_capacity(spec.rollouts);
    if spec.rollouts > 0 {
        let mut rng = SimRng::new(spec.seed);
        for _ in 0..spec.rollouts {
            let mut cur = 0usize;
            let mut spent = spec.recovery.base_cost_div;
            let mut steps = 0usize;
            while !is_goal[cur] && steps < MAX_ROLLOUT_STEPS {
                let Some(ai) = solved.policy[cur] else {
                    break;
                };
                let act = &final_actions[cur][ai];
                spent += act.cost_div;
                let r = rng.next_f64();
                let mut acc = 0.0_f64;
                let mut chosen = act.transitions.last().map_or(cur, |&(v, _)| v);
                for &(v, p) in &act.transitions {
                    acc += p;
                    if r < acc {
                        chosen = v;
                        break;
                    }
                }
                cur = chosen;
                steps += 1;
            }
            if is_goal[cur] {
                samples.push(spent);
            }
        }
    }

    let rollouts_completed = samples.len();
    let (mc_mean_div, mc_std_div, mc_p10_div, mc_p50_div, mc_p90_div, mc_p95_div) =
        if !samples.is_empty() {
            let n_f = samples.len() as f64;
            let mean = samples.iter().sum::<f64>() / n_f;
            let var = samples
                .iter()
                .map(|&x| {
                    let d = x - mean;
                    d * d
                })
                .sum::<f64>()
                / n_f;
            samples.sort_by(|a, b| a.total_cmp(b));
            (
                mean,
                var.max(0.0).sqrt(),
                percentile_sorted(&samples, 10.0),
                percentile_sorted(&samples, 50.0),
                percentile_sorted(&samples, 90.0),
                percentile_sorted(&samples, 95.0),
            )
        } else {
            (
                expected_cost_div,
                0.0,
                expected_cost_div,
                expected_cost_div,
                expected_cost_div,
                expected_cost_div,
            )
        };

    // 5. Craft-vs-Buy comparison (including ROI and 10-craft batch profitability).
    let craft_vs_buy = spec.market_price_div.map(|buy| {
        let savings_div = buy - expected_cost_div;
        let roi_pct = if expected_cost_div > 1e-12 {
            (savings_div / expected_cost_div) * 100.0
        } else {
            0.0
        };
        let delta_pct = ((expected_cost_div - buy) / buy) * 100.0;
        let prob_cheaper_than_buy = if !samples.is_empty() {
            let cheaper = samples.iter().filter(|&&c| c < buy).count();
            (cheaper as f64) / (samples.len() as f64)
        } else if expected_cost_div < buy {
            1.0
        } else {
            0.0
        };
        let batch_size = DEFAULT_PROFIT_BATCH_SIZE;
        let batch_expected_profit_div = (batch_size as f64) * savings_div;
        let batch_prob_profitable = if !samples.is_empty() {
            let batch_budget = (batch_size as f64) * buy;
            let mut batch_rng = SimRng::new(spec.seed ^ 0xBADC_0FFE_E000_0010);
            let mut profitable_batches = 0usize;
            for _ in 0..BATCH_PROFIT_BOOTSTRAP_DRAWS {
                let mut total_cost = 0.0_f64;
                for _ in 0..batch_size {
                    let idx = batch_rng.next_usize(samples.len());
                    total_cost += samples[idx];
                }
                if total_cost < batch_budget {
                    profitable_batches += 1;
                }
            }
            (profitable_batches as f64) / (BATCH_PROFIT_BOOTSTRAP_DRAWS as f64)
        } else if savings_div > 0.0 {
            1.0
        } else {
            0.0
        };
        let verdict = if delta_pct < -TOSSUP_BAND_PCT {
            CraftVsBuyVerdict::Craft
        } else if delta_pct > TOSSUP_BAND_PCT {
            CraftVsBuyVerdict::Buy
        } else {
            CraftVsBuyVerdict::TossUp
        };
        CraftVsBuySummary {
            market_price_div: buy,
            expected_craft_cost_div: expected_cost_div,
            savings_div,
            roi_pct,
            delta_pct,
            prob_cheaper_than_buy,
            batch_size,
            batch_expected_profit_div,
            batch_prob_profitable,
            verdict,
        }
    });

    let effective_bailout_div = effective_bailout_value(
        spec.recovery.base_cost_div,
        spec.recovery.bailout_value_div,
        spec.recovery.recycle_3_to_1,
        spec.recovery.corrupted,
        spec.recovery.reforge_fee_div,
        0.0,
    );

    let name = if spec.name.trim().is_empty() {
        let t_lbls: Vec<&str> = builder.targets.iter().map(|t| t.label.as_str()).collect();
        format!("{} ({})", builder.slot_key, t_lbls.join(" + "))
    } else {
        spec.name.trim().to_string()
    };

    let mut full_policy: HashMap<MdpState, MdpPolicyRow> = HashMap::new();
    if include_full_policy {
        full_policy.reserve(n);
        for u in 0..n {
            if is_goal[u] || !solved.active[u] {
                continue;
            }
            let Some(ai) = solved.policy[u] else {
                continue;
            };
            let act = &final_actions[u][ai];
            let cur_hits = states[u].hit_mask.count_ones();
            let p_progress: f64 = act
                .transitions
                .iter()
                .filter(|&&(v, _)| states[v].hit_mask.count_ones() > cur_hits)
                .map(|&(_, p)| p)
                .sum();
            let row_estimates = poe2_craft_solver::estimates::labels(act.estimates.iter().copied());
            full_policy.insert(
                states[u],
                MdpPolicyRow {
                    state: states[u],
                    state_label: builder.describe_state(states[u]),
                    action: act.name.clone(),
                    step_cost_div: act.cost_div,
                    p_progress: p_progress.max(0.0),
                    expected_remaining_div: solved.values[u],
                    estimates: row_estimates,
                },
            );
        }
    }

    Ok((
        MdpSolution {
            name,
            slot_key: builder.slot_key.clone(),
            ilvl: spec.ilvl,
            base_cost_div: spec.recovery.base_cost_div,
            effective_restart_cost_div: builder.typical_restart_cost(),
            effective_bailout_div,
            recycle_3_to_1: spec.recovery.recycle_3_to_1,
            corrupted: spec.recovery.corrupted,
            start_state: builder.start,
            goal_mask: builder.goal_mask,
            expected_remaining_div,
            expected_cost_div,
            bellman_residual: solved.bellman_residual,
            policy_iterations: solved.iterations,
            states_explored: n,
            reachable_policy_states: policy_rows.len(),
            rollouts: spec.rollouts,
            rollouts_completed,
            seed: spec.seed,
            mc_mean_div,
            mc_std_div,
            mc_p10_div,
            mc_p50_div,
            mc_p90_div,
            mc_p95_div,
            craft_vs_buy,
            policy: policy_rows,
            estimates: poe2_craft_solver::estimates::labels(all_estimates),
            missing_prices: builder.missing_prices.into_iter().collect(),
            warnings,
        },
        full_policy,
    ))
}

/// Convenience helper: resolve canonical slot key through `odds::resolve_slot_key`.
pub fn resolve_mdp_slot_key(db: &Poe2Db, raw_slot: &str) -> Result<String, MdpError> {
    resolve_slot_key(db, raw_slot).map_err(MdpError::UnknownSlot)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::markov::{MarkovChain, MarkovTransition};

    #[test]
    fn recovery_helpers_match_exact_poe2_formulas() {
        // 3-to-1 disabled -> full base cost, zero salvage
        assert!((effective_restart_cost_with_3_to_1(9.0, false, false, 0.0) - 9.0).abs() < 1e-12);
        assert!((recycle_3_to_1_salvage_value(9.0, false, false, 0.0) - 0.0).abs() < 1e-12);

        // 3-to-1 enabled, uncorrupted -> 2/3 base cost + fee; salvage = 1/3 base - fee
        assert!((effective_restart_cost_with_3_to_1(9.0, true, false, 0.0) - 6.0).abs() < 1e-12);
        assert!((effective_restart_cost_with_3_to_1(9.0, true, false, 0.25) - 6.25).abs() < 1e-12);
        assert!((recycle_3_to_1_salvage_value(9.0, true, false, 0.25) - 2.75).abs() < 1e-12);

        // Corrupted disables 3-to-1 Reforging Bench
        assert!((effective_restart_cost_with_3_to_1(9.0, true, true, 0.0) - 9.0).abs() < 1e-12);
        assert!((recycle_3_to_1_salvage_value(9.0, true, true, 0.0) - 0.0).abs() < 1e-12);

        // Effective bailout takes max(resale, salvage)
        assert!((effective_bailout_value(9.0, 2.0, true, false, 0.0, 1.5) - 3.0).abs() < 1e-12);
        assert!((effective_bailout_value(9.0, 2.0, true, false, 0.0, 4.5) - 4.5).abs() < 1e-12);
        assert!((effective_bailout_value(9.0, 2.0, true, true, 0.0, 1.5) - 2.0).abs() < 1e-12);
    }

    #[test]
    fn restart_3_to_1_preserves_rarity_never_reforges_rare_into_normal() {
        let db = Poe2Db::load_from_str(
            r#"{
              "Ring": {
                "prefix": [
                  {"family":"TargetP","tags":[],"tiers":[{"ilvl":70,"weight":500,"str":"+(80—90) to maximum Life","name":"Athlete's"}]},
                  {"family":"JunkP","tags":[],"tiers":[{"ilvl":1,"weight":1500,"str":"+(10—20) to maximum Mana","name":"Lapis"}]}
                ],
                "suffix": [
                  {"family":"JunkS","tags":[],"tiers":[{"ilvl":1,"weight":1500,"str":"+(10—15)% to Fire Resistance","name":"of the Whelpling"}]}
                ],
                "desecrated_prefix": [],
                "desecrated_suffix": [],
                "essence": [],
                "perfect_essence": []
              }
            }"#,
        )
        .expect("parse ring db");
        let prices = SolverPrices::test_fixture();
        let mk_spec = |start_rarity: StartRarity| MdpSpec {
            name: "rarity_3to1_check".into(),
            slot_key: "Ring".into(),
            ilvl: 82,
            start_rarity,
            start_hits: Vec::new(),
            start_junk_p: if start_rarity == StartRarity::Rare { 2 } else { 0 },
            start_junk_s: if start_rarity == StartRarity::Rare { 2 } else { 0 },
            start_desec_state: DESEC_NONE,
            start_fractured: FRAC_NONE,
            start_crafted_used: false,
            targets: vec![TargetModSpec {
                label: "TargetP".into(),
                side: AffixSide::Prefix,
                families: vec!["TargetP".into()],
                max_tier: Some(1),
                allow_desecrated: false,
                allow_essence: false,
            }],
            recovery: RecoveryConfig {
                base_cost_div: 3.0,
                recycle_3_to_1: true,
                corrupted: false,
                reforge_fee_div: 0.0,
                bailout_value_div: 0.0,
                partial_hit_resale_div: BTreeMap::new(),
            },
            market_price_div: None,
            allow_catalysts: false,
            allow_desecrate: false,
            allow_lord_omens: false,
            allow_annul: false,
            allow_chaos: false,
            allow_omen_of_light: false,
            allow_essences: false,
            allow_fracture: false,
            side_split: false,
            rollouts: 0,
            seed: 42,
            max_states: Some(1000),
            max_p_override: 0,
            max_s_override: 0,
        };

        let rare_brick = MdpState {
            rarity: RARITY_RARE,
            hit_mask: 0,
            junk_p: 3,
            junk_s: 3,
            desec_state: DESEC_NONE,
            fractured: FRAC_NONE,
            crafted_used: false,
            crafted_junk: false,
        };

        // StartRarity::Normal -> Rare brick CANNOT 3-to-1 reforge into a Normal base (3 Rare -> 1 Rare).
        let spec_norm = mk_spec(StartRarity::Normal);
        let b_norm = CraftMdpBuilder::new(&db, &spec_norm, &prices, &[]).expect("norm builder");
        let act_norm = b_norm.restart_action(rare_brick);
        assert_eq!(act_norm.name, "Restart (buy new base)");
        assert!((act_norm.cost_div - 3.0).abs() < 1e-12);

        // StartRarity::Rare -> Rare brick CAN 3-to-1 reforge into a fresh Rare (2/3 base cost = 2.0d).
        let spec_rare = mk_spec(StartRarity::Rare);
        let b_rare = CraftMdpBuilder::new(&db, &spec_rare, &prices, &[]).expect("rare builder");
        let act_rare = b_rare.restart_action(rare_brick);
        assert_eq!(act_rare.name, "Restart (3-to-1 reforge base)");
        assert!((act_rare.cost_div - 2.0).abs() < 1e-12);
    }

    #[test]
    fn tarjan_scc_multi_node_cycle_matches_markov_chain_to_1e_10() {
        // 3 transient states in a single multi-node SCC (0 <-> 1 <-> 2 -> goal 3):
        //   0 (cost 1.5): 0.6 -> 1, 0.4 -> 2
        //   1 (cost 2.0): 0.5 -> 2, 0.3 -> 0, 0.2 -> 3 (goal)
        //   2 (cost 0.8): 0.7 -> 0, 0.2 -> 1, 0.1 -> 3 (goal)
        let is_goal = vec![false, false, false, true];
        let actions = vec![
            vec![IndexedAction {
                name: "A0".into(),
                cost_div: 1.5,
                is_restart: false,
                transitions: vec![(1, 0.6), (2, 0.4)],
                estimates: Vec::new(),
            }],
            vec![IndexedAction {
                name: "A1".into(),
                cost_div: 2.0,
                is_restart: false,
                transitions: vec![(2, 0.5), (0, 0.3), (3, 0.2)],
                estimates: Vec::new(),
            }],
            vec![IndexedAction {
                name: "A2".into(),
                cost_div: 0.8,
                is_restart: false,
                transitions: vec![(0, 0.7), (1, 0.2), (3, 0.1)],
                estimates: Vec::new(),
            }],
            vec![],
        ];

        let (solved, _) = solve_policy_iteration(4, 0, &is_goal, &actions).expect("SCC solve");
        assert!(solved.converged);
        assert!(solved.bellman_residual < 1e-12);

        let chain = MarkovChain::new("SCC Parity", "S0", 0.0)
            .add_transient(
                "S0",
                "A0",
                1.5,
                vec![
                    MarkovTransition::new("S1", 0.6),
                    MarkovTransition::new("S2", 0.4),
                ],
                None,
            )
            .add_transient(
                "S1",
                "A1",
                2.0,
                vec![
                    MarkovTransition::new("S2", 0.5),
                    MarkovTransition::new("S0", 0.3),
                    MarkovTransition::new("GOAL", 0.2),
                ],
                None,
            )
            .add_transient(
                "S2",
                "A2",
                0.8,
                vec![
                    MarkovTransition::new("S0", 0.7),
                    MarkovTransition::new("S1", 0.2),
                    MarkovTransition::new("GOAL", 0.1),
                ],
                None,
            )
            .add_absorbing("GOAL", 0.0);
        let mk = chain.solve().expect("MarkovChain solve");

        assert!(
            (solved.values[0] - mk.expected_currency_cost).abs() < 1e-10,
            "MDP V[0]={} vs Markov E[cost]={}",
            solved.values[0],
            mk.expected_currency_cost
        );
    }

    #[test]
    fn k09_breach_essence_blocked_on_already_fractured_and_works_on_unfractured() {
        let amulet_db = Poe2Db::load_from_str(
            r#"{
              "Amulet": {
                "prefix": [
                  {"family": "BaseSpirit", "tags": ["spirit"], "tiers": [
                    {"ilvl": 75, "weight": 300, "weight_known": true, "str": "+(47—50) to Spirit", "name": "Spirit's"},
                    {"ilvl": 65, "weight": 400, "weight_known": true, "str": "+(43—46) to Spirit", "name": "Ghostly"}
                  ]},
                  {"family": "IncreasedLife", "tags": ["life"], "tiers": [
                    {"ilvl": 75, "weight": 1000, "weight_known": true, "str": "+(80—90) to maximum Life", "name": "Athlete's"}
                  ]},
                  {"family": "IncreasedMana", "tags": ["mana"], "tiers": [
                    {"ilvl": 50, "weight": 1000, "weight_known": true, "str": "+(50—65) to maximum Mana", "name": "Sapphire"}
                  ]},
                  {"family": "Accuracy", "tags": ["attack"], "tiers": [
                    {"ilvl": 40, "weight": 1000, "weight_known": true, "str": "+(60—80) to Accuracy Rating", "name": "Sharp"}
                  ]},
                  {"family": "EnergyShield", "tags": ["defences"], "tiers": [
                    {"ilvl": 72, "weight": 1000, "weight_known": true, "str": "+(40—49) to maximum Energy Shield", "name": "Blazing"}
                  ]}
                ],
                "suffix": [
                  {"family": "IncreaseSocketedGemLevel", "tags": ["caster", "gem"], "tiers": [
                    {"ilvl": 75, "weight": 150, "weight_known": true, "str": "+3 to Level of all Spell Skills", "name": "of the Archmage"}
                  ]},
                  {"family": "FireResistance", "tags": ["fire", "resistance"], "tiers": [
                    {"ilvl": 72, "weight": 1000, "weight_known": true, "str": "+(36—40)% to Fire Resistance", "name": "of the Magma"}
                  ]},
                  {"family": "ColdResistance", "tags": ["cold", "resistance"], "tiers": [
                    {"ilvl": 72, "weight": 1000, "weight_known": true, "str": "+(36—40)% to Cold Resistance", "name": "of the Polar"}
                  ]},
                  {"family": "Intelligence", "tags": ["attribute"], "tiers": [
                    {"ilvl": 70, "weight": 1000, "weight_known": true, "str": "+(25—30) to Intelligence", "name": "of the Genius"}
                  ]}
                ],
                "desecrated_prefix": [],
                "desecrated_suffix": [],
                "perfect_essence": [
                  {"gen": "prefix", "ilvl": 72, "name": "Essence of the Breach", "family": "LocalMaximumQuality", "is_alloy": false, "str": "+20% to Maximum Quality"}
                ]
              }
            }"#,
        )
        .expect("valid Amulet db");

        let mut pr = SolverPrices::test_fixture();
        pr.insert("Essence of the Breach", 25.0);
        pr.insert("Omen of Dextral Crystallisation", 25.0);
        pr.insert("Omen of Sinistral Crystallisation", 25.0);

        // 1. Live-verified PoE2 1.0: `Essence of the Breach` is STRICTLY BLOCKED on already-fractured
        //    items (`FRAC_HIT` -> `LocalMaximumQuality` is unreachable without starting with it).
        let spec_frac = MdpSpec {
            name: "Fractured +3 Spell + T2 Spirit + Breach Amulet (blocked)".into(),
            slot_key: "Amulet".into(),
            ilvl: 80,
            start_rarity: StartRarity::Rare,
            start_hits: vec![0],
            start_junk_p: 1,
            start_junk_s: 1,
            start_desec_state: DESEC_NONE,
            start_fractured: FRAC_HIT,
            start_crafted_used: false,
            targets: vec![
                TargetModSpec {
                    label: "+3 Spell".into(),
                    side: AffixSide::Suffix,
                    families: vec!["IncreaseSocketedGemLevel".into()],
                    max_tier: Some(1),
                    allow_desecrated: true,
                    allow_essence: true,
                },
                TargetModSpec {
                    label: "T2 Spirit".into(),
                    side: AffixSide::Prefix,
                    families: vec!["BaseSpirit".into()],
                    max_tier: Some(2),
                    allow_desecrated: true,
                    allow_essence: true,
                },
                TargetModSpec {
                    label: "+20% Max Quality".into(),
                    side: AffixSide::Prefix,
                    families: vec!["LocalMaximumQuality".into()],
                    max_tier: None,
                    allow_desecrated: true,
                    allow_essence: true,
                },
            ],
            recovery: RecoveryConfig {
                base_cost_div: 5.0,
                ..RecoveryConfig::default()
            },
            market_price_div: Some(50.0),
            allow_catalysts: true,
            allow_desecrate: true,
            allow_lord_omens: true,
            allow_annul: true,
            allow_chaos: true,
            allow_omen_of_light: true,
            allow_essences: true,
            allow_fracture: false,
            side_split: false,
            rollouts: 0,
            seed: 42,
            max_states: None,
            max_p_override: 0,
            max_s_override: 0,
        };

        assert!(
            matches!(solve_mdp(&amulet_db, &spec_frac, &pr), Err(MdpError::UnreachableGoal { .. })),
            "Essence of the Breach must be blocked on already-fractured FRAC_HIT items"
        );

        // 2. 2-Fractured Suffix Amulet (`FRAC_2S_JUNK`) targeting `LocalMaximumQuality`: also blocked!
        let mut spec_2s = spec_frac.clone();
        spec_2s.name = "2-Frac Suffix + Breach Amulet (blocked)".into();
        spec_2s.start_hits = vec![];
        spec_2s.start_junk_p = 1;
        spec_2s.start_junk_s = 2;
        spec_2s.start_fractured = FRAC_2S_JUNK;
        spec_2s.targets = vec![
            TargetModSpec {
                label: "T2 Spirit".into(),
                side: AffixSide::Prefix,
                families: vec!["BaseSpirit".into()],
                max_tier: Some(2),
                allow_desecrated: true,
                allow_essence: true,
            },
            TargetModSpec {
                label: "+20% Max Quality".into(),
                side: AffixSide::Prefix,
                families: vec!["LocalMaximumQuality".into()],
                max_tier: None,
                allow_desecrated: true,
                allow_essence: true,
            },
        ];
        assert!(
            matches!(solve_mdp(&amulet_db, &spec_2s, &pr), Err(MdpError::UnreachableGoal { .. })),
            "Essence of the Breach must be blocked on already-fractured FRAC_2S_JUNK items"
        );

        // 3. Unfractured start (`FRAC_NONE`) with `allow_fracture = true`: solves cleanly via
        //    `Essence of the Breach` -> `FRAC_BREACH_ONLY`, blocks subsequent `Fracturing Orb`,
        //    and converges with Bellman residual < 1e-10!
        let mut spec_unfrac = spec_frac;
        spec_unfrac.name = "Unfractured + Breach Amulet".into();
        spec_unfrac.start_hits = vec![];
        spec_unfrac.start_junk_p = 1;
        spec_unfrac.start_junk_s = 1;
        spec_unfrac.start_fractured = FRAC_NONE;
        spec_unfrac.allow_fracture = true;
        let sol_unfrac = solve_mdp(&amulet_db, &spec_unfrac, &pr)
            .expect("Unfractured Amulet + Breach must solve cleanly");
        assert!(sol_unfrac.bellman_residual < 1e-10);
        assert!(
            sol_unfrac
                .policy
                .iter()
                .any(|r| r.action.contains("Essence of the Breach")),
            "Unfractured Amulet must reach goal via Essence of the Breach: {:?}",
            sol_unfrac.policy
        );
        assert!(
            sol_unfrac
                .policy
                .iter()
                .all(|r| !(r.state.fractured == FRAC_BREACH_ONLY && r.action == "Fracturing Orb")),
            "Fracturing Orb must never be emitted after Essence of the Breach"
        );
    }

    #[test]
    fn k18_full_side_sinistral_dextral_necromancy_exact_odds_unfractured_and_1frac() {
        let db = Poe2Db::load_from_str(
            r#"{
              "Gloves (INT)": {
                "prefix": [
                  {"family": "LocalEnergyShield", "tags": ["defences"], "tiers": [
                    {"ilvl": 78, "weight": 250, "weight_known": true, "str": "+(50—60) to maximum Energy Shield", "name": "Resplendent"}
                  ]},
                  {"family": "LocalIncreasedEnergyShieldPercent", "tags": ["defences"], "tiers": [
                    {"ilvl": 78, "weight": 250, "weight_known": true, "str": "(80—95)% increased Energy Shield", "name": "Unfaltering"}
                  ]},
                  {"family": "IncreasedLife", "tags": ["life"], "tiers": [
                    {"ilvl": 72, "weight": 1000, "weight_known": true, "str": "+(70—79) to maximum Life", "name": "Athlete's"}
                  ]},
                  {"family": "IncreasedMana", "tags": ["mana"], "tiers": [
                    {"ilvl": 65, "weight": 1000, "weight_known": true, "str": "+(55—65) to maximum Mana", "name": "Sapphire"}
                  ]},
                  {"family": "AddedPhysicalDamage", "tags": ["attack"], "tiers": [
                    {"ilvl": 40, "weight": 1000, "weight_known": true, "str": "Adds (4—6) to (8—10) Physical Damage to Attacks", "name": "Vicious"}
                  ]}
                ],
                "suffix": [
                  {"family": "FireResistance", "tags": ["fire", "resistance"], "tiers": [
                    {"ilvl": 72, "weight": 1000, "weight_known": true, "str": "+(36—40)% to Fire Resistance", "name": "of the Magma"}
                  ]},
                  {"family": "ColdResistance", "tags": ["cold", "resistance"], "tiers": [
                    {"ilvl": 72, "weight": 1000, "weight_known": true, "str": "+(36—40)% to Cold Resistance", "name": "of the Polar"}
                  ]},
                  {"family": "LightningResistance", "tags": ["lightning", "resistance"], "tiers": [
                    {"ilvl": 72, "weight": 1000, "weight_known": true, "str": "+(36—40)% to Lightning Resistance", "name": "of the Tempest"}
                  ]},
                  {"family": "Intelligence", "tags": ["attribute"], "tiers": [
                    {"ilvl": 70, "weight": 1000, "weight_known": true, "str": "+(25—30) to Intelligence", "name": "of the Genius"}
                  ]}
                ],
                "desecrated_prefix": [],
                "desecrated_suffix": [],
                "essence": [],
                "perfect_essence": []
              }
            }"#,
        )
        .expect("valid gloves db");

        let mut pr = SolverPrices::test_fixture();
        pr.insert("Preserved Rib", 0.05);
        pr.insert("Omen of Sinistral Necromancy", 0.50);
        pr.insert("Omen of Dextral Necromancy", 0.50);
        pr.insert("Omen of Abyssal Echoes", 0.40);

        let base_spec = MdpSpec {
            name: "k18 full-side necromancy test".into(),
            slot_key: "Gloves (INT)".into(),
            ilvl: 82,
            start_rarity: StartRarity::Rare,
            start_hits: vec![0],
            start_junk_p: 2,
            start_junk_s: 2,
            start_desec_state: DESEC_NONE,
            start_fractured: FRAC_NONE,
            start_crafted_used: false,
            targets: vec![
                TargetModSpec {
                    label: "T1 Flat ES".into(),
                    side: AffixSide::Prefix,
                    families: vec!["LocalEnergyShield".into()],
                    max_tier: Some(1),
                    allow_desecrated: true,
                    allow_essence: true,
                },
                TargetModSpec {
                    label: "T1 %ES".into(),
                    side: AffixSide::Prefix,
                    families: vec!["LocalIncreasedEnergyShieldPercent".into()],
                    max_tier: Some(1),
                    allow_desecrated: true,
                    allow_essence: true,
                },
                TargetModSpec {
                    label: "T1 Fire Res".into(),
                    side: AffixSide::Suffix,
                    families: vec!["FireResistance".into()],
                    max_tier: Some(1),
                    allow_desecrated: true,
                    allow_essence: true,
                },
            ],
            recovery: RecoveryConfig {
                base_cost_div: 1.0,
                ..RecoveryConfig::default()
            },
            market_price_div: Some(25.0),
            allow_catalysts: false,
            allow_desecrate: true,
            allow_lord_omens: false,
            allow_annul: true,
            allow_chaos: true,
            allow_omen_of_light: true,
            allow_essences: false,
            allow_fracture: false,
            side_split: false,
            rollouts: 0,
            seed: 42,
            max_states: None,
            max_p_override: 0,
            max_s_override: 0,
        };

        // 1. Unfractured 3P/2S (1 prefix hit + 2 prefix junk, 2 suffix junk -> open_p=0, open_s=1):
        //    Sinistral Necro (replace) MUST be emitted even though opposite side has < 3 mods!
        let mut builder_u = CraftMdpBuilder::new(&db, &base_spec, &pr, &[]).expect("builder");
        let st_unfrac = MdpState {
            rarity: RARITY_RARE,
            hit_mask: 0b001, // bit 0 = T1 Flat ES
            junk_p: 2,
            junk_s: 2,
            desec_state: DESEC_NONE,
            fractured: FRAC_NONE,
            crafted_used: false,
            crafted_junk: false,
        };
        let mut acts_u = Vec::new();
        builder_u.push_desecrate_actions(st_unfrac, &mut acts_u);
        let sin_u = acts_u
            .iter()
            .find(|a| a.name == "Preserved Rib (prefix) + Sinistral Necro (replace)")
            .expect("unfractured 3P/2S must emit Sinistral Necro (replace)");
        // Exact sum of probabilities == 1.0
        let sum_u: f64 = sin_u.transitions.iter().map(|&(_, p)| p).sum();
        assert!((sum_u - 1.0).abs() < 1e-12, "sum={sum_u}");
        // Exact 2/3 branch keeps bit 0 intact (removes 1 of 2 junk prefixes), 1/3 branch removes bit 0
        // (and could re-roll bit 0, so P(bit 0 lost & desec miss -> hit_mask=0, junk_p=3) +
        //  P(bit 0 lost & re-hit target 1 -> hit_mask=0b010) + P(bit 0 lost & re-hit target 0)):
        // Check exact conditional removal distribution directly:
        let rem_u = builder_u.removal_transitions(st_unfrac, AffixSide::Prefix, |s| s);
        let p_rem_junk: f64 = rem_u
            .iter()
            .filter(|&&(s, _)| s.hit_mask == 0b001 && s.junk_p == 1)
            .map(|&(_, p)| p)
            .sum();
        let p_rem_hit0: f64 = rem_u
            .iter()
            .filter(|&&(s, _)| s.hit_mask == 0b000 && s.junk_p == 2)
            .map(|&(_, p)| p)
            .sum();
        assert!(
            (p_rem_junk - 2.0 / 3.0).abs() < 1e-12 && (p_rem_hit0 - 1.0 / 3.0).abs() < 1e-12,
            "unfractured 3P/2S must have exact 2/3 junk vs 1/3 hit removal: {rem_u:?}"
        );
        // Every post-reveal state must have desec_state != DESEC_NONE and total prefixes == 3.
        for &(nxt, p) in &sin_u.transitions {
            assert!(p > 0.0);
            assert_ne!(nxt.desec_state, DESEC_NONE);
            let (hp, _) = builder_u.hit_counts(nxt.hit_mask);
            assert_eq!(hp + nxt.junk_p, 3, "prefix side must stay 3/3: {nxt:?}");
        }
        // Must NOT emit full-side Necromancy when an existing desecrated mod is already present.
        let mut acts_desec = Vec::new();
        builder_u.push_desecrate_actions(
            MdpState {
                desec_state: DESEC_JUNK,
                ..st_unfrac
            },
            &mut acts_desec,
        );
        assert!(
            acts_desec.is_empty(),
            "existing desecrated mod must block all desecrate actions"
        );

        // 2. 1-Fractured 3P/2S (`FRAC_HIT`, bit 0 fractured + 2 unfractured junk prefixes):
        //    Sinistral Necro (replace) MUST NEVER remove fractured bit 0 (100% removes junk)!
        let mut spec_1f = base_spec.clone();
        spec_1f.start_fractured = FRAC_HIT;
        let mut builder_1f = CraftMdpBuilder::new(&db, &spec_1f, &pr, &[]).expect("builder 1f");
        let st_1f_1hit = MdpState {
            rarity: RARITY_RARE,
            hit_mask: 0b001, // bit 0 fractured!
            junk_p: 2,
            junk_s: 2,
            desec_state: DESEC_NONE,
            fractured: FRAC_HIT,
            crafted_used: false,
            crafted_junk: false,
        };
        let mut acts_1f = Vec::new();
        builder_1f.push_desecrate_actions(st_1f_1hit, &mut acts_1f);
        let sin_1f = acts_1f
            .iter()
            .find(|a| a.name == "Preserved Rib (prefix) + Sinistral Necro (replace)")
            .expect("1-fractured 3P/2S must emit Sinistral Necro (replace)");
        let sum_1f: f64 = sin_1f.transitions.iter().map(|&(_, p)| p).sum();
        assert!((sum_1f - 1.0).abs() < 1e-12, "sum_1f={sum_1f}");
        for &(nxt, _) in &sin_1f.transitions {
            assert_ne!(
                nxt.hit_mask & 0b001,
                0,
                "fractured bit 0 MUST NEVER be removed by Sinistral Necro (replace): {nxt:?}"
            );
        }

        // 3. 1-Fractured 3P/2S with 2 prefix hits (bit 0 fractured, bit 1 unfractured) + 1 junk
        //    prefix (and a 3rd unfilled prefix target): exact 1/2 odds between unfractured bit 1
        //    and the 1 junk prefix, and 0% risk to fractured bit 0!
        let mut spec_3p = spec_1f.clone();
        spec_3p.targets[2] = TargetModSpec {
            label: "T1 Life".into(),
            side: AffixSide::Prefix,
            families: vec!["IncreasedLife".into()],
            max_tier: Some(1),
            allow_desecrated: true,
            allow_essence: true,
        };
        let mut builder_3p = CraftMdpBuilder::new(&db, &spec_3p, &pr, &[]).expect("builder 3p");
        let st_1f_2hit = MdpState {
            rarity: RARITY_RARE,
            hit_mask: 0b011, // bit 0 fractured, bit 1 unfractured
            junk_p: 1,
            junk_s: 2,
            desec_state: DESEC_NONE,
            fractured: FRAC_HIT,
            crafted_used: false,
            crafted_junk: false,
        };
        let rem_1f_2hit = builder_3p.removal_transitions(st_1f_2hit, AffixSide::Prefix, |s| s);
        let p_drop_junk: f64 = rem_1f_2hit
            .iter()
            .filter(|&&(s, _)| s.hit_mask == 0b011 && s.junk_p == 0)
            .map(|&(_, p)| p)
            .sum();
        let p_drop_hit1: f64 = rem_1f_2hit
            .iter()
            .filter(|&&(s, _)| s.hit_mask == 0b001 && s.junk_p == 1)
            .map(|&(_, p)| p)
            .sum();
        assert!(
            (p_drop_junk - 0.5).abs() < 1e-12 && (p_drop_hit1 - 0.5).abs() < 1e-12,
            "1-frac 3P/2S with 2 unfractured prefixes must have exact 1/2 removal odds: {rem_1f_2hit:?}"
        );
        let mut acts_3p = Vec::new();
        builder_3p.push_desecrate_actions(st_1f_2hit, &mut acts_3p);
        let sin_3p = acts_3p
            .iter()
            .find(|a| a.name == "Preserved Rib (prefix) + Sinistral Necro (replace)")
            .expect("1-frac 3P/2S with 2 hits + 1 junk must emit Sinistral Necro (replace)");
        for &(nxt, _) in &sin_3p.transitions {
            assert_ne!(
                nxt.hit_mask & 0b001,
                0,
                "fractured bit 0 MUST NEVER be removed: {nxt:?}"
            );
        }

        // 4. Full MDP solve with full-side Necromancy enabled converges with residual < 1e-10.
        let sol = solve_mdp(&db, &spec_1f, &pr).expect("1-frac MDP with full-side necro solves");
        assert!(sol.bellman_residual < 1e-10, "residual={}", sol.bellman_residual);
    }

    #[test]
    fn mdp_respects_max_p_override_2_on_2p3s_rare_and_never_recommends_exalt() {
        let db = Poe2Db::load_from_str(
            r#"{
              "Amulet": {
                "prefix": [
                  {"family": "BaseSpirit", "tags": ["spirit"], "tiers": [
                    {"ilvl": 75, "weight": 300, "weight_known": true, "str": "+(47—50) to Spirit", "name": "Spirit's"},
                    {"ilvl": 65, "weight": 400, "weight_known": true, "str": "+(43—46) to Spirit", "name": "Ghostly"}
                  ]},
                  {"family": "IncreasedLife", "tags": ["life"], "tiers": [
                    {"ilvl": 75, "weight": 1000, "weight_known": true, "str": "+(80—90) to maximum Life", "name": "Athlete's"}
                  ]},
                  {"family": "EnergyShield", "tags": ["defences"], "tiers": [
                    {"ilvl": 72, "weight": 1000, "weight_known": true, "str": "+(40—49) to maximum Energy Shield", "name": "Blazing"}
                  ]},
                  {"family": "IncreasedArmourPercent", "tags": ["defences"], "tiers": [
                    {"ilvl": 60, "weight": 1000, "weight_known": true, "str": "(27—32)% increased Armour", "name": "Buttressed"}
                  ]}
                ],
                "suffix": [
                  {"family": "IncreaseSocketedGemLevel", "tags": ["attack", "gem"], "tiers": [
                    {"ilvl": 75, "weight": 150, "weight_known": true, "str": "+3 to Level of all Melee Skills", "name": "of the Warlord"}
                  ]},
                  {"family": "FireResistance", "tags": ["fire", "resistance"], "tiers": [
                    {"ilvl": 72, "weight": 1000, "weight_known": true, "str": "+(36—40)% to Fire Resistance", "name": "of Magma"}
                  ]},
                  {"family": "Dexterity", "tags": ["attribute"], "tiers": [
                    {"ilvl": 60, "weight": 1000, "weight_known": true, "str": "+(21—24) to Dexterity", "name": "of the Panther"}
                  ]},
                  {"family": "Intelligence", "tags": ["attribute"], "tiers": [
                    {"ilvl": 70, "weight": 1000, "weight_known": true, "str": "+(28—30) to Intelligence", "name": "of the Savant"}
                  ]}
                ],
                "desecrated_prefix": [],
                "desecrated_suffix": [],
                "essence": [],
                "perfect_essence": [
                  {"gen": "prefix", "ilvl": 72, "name": "Essence of the Breach", "family": "LocalMaximumQuality", "is_alloy": false, "str": "+20% to Maximum Quality"}
                ]
              }
            }"#,
        )
        .expect("valid Amulet db");

        let mut pr = SolverPrices::test_fixture();
        pr.insert("Exalted Orb", 0.005);
        pr.insert("Greater Exalted Orb", 0.017);
        pr.insert("Perfect Exalted Orb", 0.25);
        pr.insert("Chaos Orb", 0.05);
        pr.insert("Greater Chaos Orb", 0.20);
        pr.insert("Orb of Annulment", 0.15);
        pr.insert("Essence of the Breach", 0.15);
        pr.insert("Omen of Sinistral Crystallisation", 0.15);
        pr.insert("Omen of Dextral Crystallisation", 0.35);

        // 1. 2P/3S Rare Amulet with `max_p_override = 2` (Lament Amulet `-1 Prefix Modifier allowed`):
        //    `2P/3S` is FULL (0 open P, 0 open S) -> ZERO Exalt actions may be generated or chosen!
        let spec_2p = MdpSpec {
            name: "Lament Amulet 2P/3S".into(),
            slot_key: "Amulet".into(),
            ilvl: 81,
            start_rarity: StartRarity::Normal,
            start_hits: Vec::new(),
            start_junk_p: 0,
            start_junk_s: 0,
            start_desec_state: DESEC_NONE,
            start_fractured: FRAC_NONE,
            start_crafted_used: false,
            targets: vec![
                TargetModSpec {
                    label: "Breach".into(),
                    side: AffixSide::Prefix,
                    families: vec!["LocalMaximumQuality".into()],
                    max_tier: None,
                    allow_desecrated: true,
                    allow_essence: true,
                },
                TargetModSpec {
                    label: "T2 Spirit".into(),
                    side: AffixSide::Prefix,
                    families: vec!["BaseSpirit".into()],
                    max_tier: Some(2),
                    allow_desecrated: true,
                    allow_essence: true,
                },
                TargetModSpec {
                    label: "+3 Melee".into(),
                    side: AffixSide::Suffix,
                    families: vec!["IncreaseSocketedGemLevel".into()],
                    max_tier: Some(1),
                    allow_desecrated: true,
                    allow_essence: true,
                },
            ],
            recovery: RecoveryConfig {
                base_cost_div: 0.25,
                recycle_3_to_1: true,
                ..RecoveryConfig::default()
            },
            market_price_div: Some(15.0),
            allow_catalysts: false,
            allow_desecrate: true,
            allow_lord_omens: false,
            allow_annul: true,
            allow_chaos: true,
            allow_omen_of_light: true,
            allow_essences: true,
            allow_fracture: false,
            side_split: false,
            rollouts: 0,
            seed: 42,
            max_states: Some(12_000),
            max_p_override: 2,
            max_s_override: 0,
        };

        let st_2p3s = MdpState {
            rarity: RARITY_RARE,
            hit_mask: 0,
            junk_p: 2,
            junk_s: 3,
            desec_state: DESEC_NONE,
            fractured: FRAC_NONE,
            crafted_used: false,
            crafted_junk: false,
        };
        let mut builder = CraftMdpBuilder::new(&db, &spec_2p, &pr, &[]).expect("2P builder");
        assert_eq!((builder.max_p, builder.max_s), (2, 3));
        assert_eq!(builder.open_slots_rare(st_2p3s), (0, 0));

        let acts_2p3s = builder.actions_for(st_2p3s);
        assert!(
            acts_2p3s
                .iter()
                .all(|a| !a.name.to_ascii_lowercase().contains("exalt")),
            "2P/3S Rare with max_p_override=2 must NEVER emit any Exalt action, got: {:?}",
            acts_2p3s.iter().map(|a| &a.name).collect::<Vec<_>>()
        );

        let (sol, full_policy) =
            solve_mdp_with_full_policy_and_seed(&db, &spec_2p, &pr, Some(st_2p3s))
                .expect("2P/3S Lament Amulet MDP solves");
        assert!(sol.bellman_residual < 1e-10);
        let row_2p3s = full_policy
            .get(&st_2p3s)
            .expect("full_policy must contain seeded 2P/3S state");
        assert!(
            !row_2p3s.action.to_ascii_lowercase().contains("exalt"),
            "2P/3S Rare with max_p_override=2 must NEVER recommend Exalt, got: {}",
            row_2p3s.action
        );
        // No reachable state in the entire policy may ever exceed 2 prefixes!
        for st in full_policy.keys() {
            let (hp, _) = builder.hit_counts(st.hit_mask);
            assert!(
                hp + st.junk_p <= 2,
                "state exceeded max_p_override=2: {st:?} (hp={hp})"
            );
        }

        // 2. 1P/3S Rare with max_p_override=2 HAS 1 open Prefix -> Exalt IS legal and lands on 2P/3S only.
        let st_1p3s = MdpState {
            junk_p: 1,
            ..st_2p3s
        };
        assert_eq!(builder.open_slots_rare(st_1p3s), (1, 0));
        let acts_1p3s = builder.actions_for(st_1p3s);
        let exalt_1p3s = acts_1p3s
            .iter()
            .find(|a| a.name == "Greater Exalted Orb")
            .expect("1P/3S Rare with max_p_override=2 must allow Greater Exalted Orb on P2");
        for &(nxt, _) in &exalt_1p3s.transitions {
            let (hp, hs) = builder.hit_counts(nxt.hit_mask);
            assert_eq!(hp + nxt.junk_p, 2, "Exalt from 1P/3S must produce 2P/3S: {nxt:?}");
            assert_eq!(hs + nxt.junk_s, 3);
        }

        // 3. Impossible 3-Prefix target spec on a max_p_override=2 Amulet returns TooManyTargetSlots.
        let mut spec_3p_impossible = spec_2p.clone();
        spec_3p_impossible.targets[2] = TargetModSpec {
            label: "T1 Life".into(),
            side: AffixSide::Prefix,
            families: vec!["IncreasedLife".into()],
            max_tier: Some(1),
            allow_desecrated: true,
            allow_essence: true,
        };
        assert!(
            matches!(
                solve_mdp(&db, &spec_3p_impossible, &pr),
                Err(MdpError::TooManyTargetSlots {
                    side,
                    count: 3,
                    max: 2,
                }) if side == "prefix"
            ),
            "3 Prefix targets on max_p_override=2 must error with TooManyTargetSlots"
        );
    }

    #[test]
    fn lesser_and_greater_essence_of_enhancement_do_not_satisfy_t1_defences_percent_target() {
        let json = r#"{
            "Focus": {
                "prefix": [
                    {
                        "family": "DefencesPercent",
                        "tags": ["defences", "energy_shield"],
                        "tiers": [
                            {"ilvl": 65, "weight": 600, "str": "(92—100)% increased Energy Shield", "name": "Unassailable"},
                            {"ilvl": 60, "weight": 1000, "str": "(80—91)% increased Energy Shield", "name": "Indomitable"},
                            {"ilvl": 54, "weight": 1000, "str": "(68—79)% increased Energy Shield", "name": "Dauntless"},
                            {"ilvl": 46, "weight": 1000, "str": "(56—67)% increased Energy Shield", "name": "Fearless"},
                            {"ilvl": 16, "weight": 1000, "str": "(27—42)% increased Energy Shield", "name": "Strong-Willed"}
                        ]
                    },
                    {
                        "family": "IncreasedMana",
                        "tags": ["mana"],
                        "tiers": [
                            {"ilvl": 70, "weight": 1000, "str": "+(150—164) to maximum Mana", "name": "Blue"}
                        ]
                    }
                ],
                "suffix": [
                    {
                        "family": "Intelligence",
                        "tags": ["attribute"],
                        "tiers": [
                            {"ilvl": 66, "weight": 1000, "str": "+(28—33) to Intelligence", "name": "of the Genius"}
                        ]
                    }
                ],
                "essence": [
                    {"gen": "prefix", "ilvl": 16, "name": "Lesser Essence of Enhancement", "family": "DefencesPercent", "str": "(27—42)% increased Armour, Evasion and Energy Shield"},
                    {"gen": "prefix", "ilvl": 46, "name": "Essence of Enhancement", "family": "DefencesPercent", "str": "(56—67)% increased Armour, Evasion and Energy Shield"},
                    {"gen": "prefix", "ilvl": 54, "name": "Greater Essence of Enhancement", "family": "DefencesPercent", "str": "(68—79)% increased Armour, Evasion and Energy Shield"}
                ]
            },
            "Gloves (INT)": {
                "prefix": [
                    {
                        "family": "DefencesPercent",
                        "tags": ["defences", "energy_shield"],
                        "tiers": [
                            {"ilvl": 65, "weight": 600, "str": "(92—100)% increased Energy Shield", "name": "Unassailable"}
                        ]
                    }
                ],
                "suffix": [
                    {
                        "family": "ChaosResistance",
                        "tags": ["chaos", "resistance"],
                        "tiers": [
                            {"ilvl": 75, "weight": 400, "str": "+(23—25)% to Chaos Resistance", "name": "of Expulsion"}
                        ]
                    }
                ],
                "essence": [
                    {"gen": "prefix", "ilvl": 16, "name": "Lesser Essence of Enhancement", "family": "DefencesPercent", "str": "(27—42)% increased Armour, Evasion and Energy Shield"},
                    {"gen": "prefix", "ilvl": 54, "name": "Greater Essence of Enhancement", "family": "DefencesPercent", "str": "(68—79)% increased Armour, Evasion and Energy Shield"}
                ],
                "perfect_essence": [
                    {"gen": "suffix", "ilvl": 1, "name": "Essence of Horror", "family": "SoulCore", "str": "60% increased effect of Socketed Augment Items"}
                ]
            },
            "Ring": {
                "prefix": [
                    {
                        "family": "IncreasedLife",
                        "tags": ["life"],
                        "tiers": [
                            {"ilvl": 75, "weight": 600, "str": "+(80—89) to maximum Life", "name": "Athlete's"}
                        ]
                    }
                ],
                "suffix": [
                    {
                        "family": "ChaosResistance",
                        "tags": ["chaos", "resistance"],
                        "tiers": [
                            {"ilvl": 75, "weight": 400, "str": "+(23—25)% to Chaos Resistance", "name": "of Expulsion"}
                        ]
                    }
                ],
                "perfect_essence": [
                    {"gen": "prefix", "ilvl": 72, "name": "Essence of the Breach", "family": "LocalMaximumQuality", "str": "+20% to Maximum Quality"}
                ]
            }
        }"#;
        let db = Poe2Db::load_from_str(json).expect("load db");
        let focus_db = db.slot_db("Focus").unwrap();
        let lesser_enh = &focus_db.essence[0];
        let normal_enh = &focus_db.essence[1];
        let greater_enh = &focus_db.essence[2];

        let mk_target = |side: AffixSide, fam: &str, max_tier: Option<u8>| CompiledTarget {
            label: fam.to_string(),
            side,
            families_lower: vec![fam.to_ascii_lowercase()],
            families_canonical: vec![fam.to_string()],
            core_templates: HashSet::new(),
            max_tier,
            allow_desecrated: true,
            allow_essence: true,
        };

        let t1_def = mk_target(AffixSide::Prefix, "DefencesPercent", Some(1));
        let t2_def = mk_target(AffixSide::Prefix, "DefencesPercent", Some(2));
        let t3_def = mk_target(AffixSide::Prefix, "DefencesPercent", Some(3));
        let any_def = mk_target(AffixSide::Prefix, "DefencesPercent", None);

        assert!(
            !essence_matches_target_in(&db, "Focus", lesser_enh, &t1_def),
            "Lesser Essence of Enhancement (27-42%) must NOT satisfy T1 DefencesPercent (92-100%)"
        );
        assert!(
            !essence_matches_target_in(&db, "Focus", normal_enh, &t1_def),
            "Normal Essence of Enhancement (56-67%) must NOT satisfy T1 DefencesPercent"
        );
        assert!(
            !essence_matches_target_in(&db, "Focus", greater_enh, &t1_def),
            "Greater Essence of Enhancement (68-79%) must NOT satisfy T1 DefencesPercent"
        );
        assert!(
            !essence_matches_target_in(&db, "Focus", greater_enh, &t2_def),
            "Greater Essence of Enhancement (68-79%) must NOT satisfy T2 DefencesPercent (80-91%)"
        );
        assert!(
            essence_matches_target_in(&db, "Focus", greater_enh, &t3_def),
            "Greater Essence of Enhancement (68-79%) SHOULD satisfy T3 DefencesPercent (68-79%)"
        );
        assert!(
            !essence_matches_target_in(&db, "Focus", lesser_enh, &t3_def),
            "Lesser Essence of Enhancement (27-42%) must NOT satisfy T3 DefencesPercent (68-79%)"
        );
        assert!(
            essence_matches_target_in(&db, "Focus", lesser_enh, &any_def),
            "Untiered (max_tier=None) DefencesPercent target still accepts Lesser Enhancement"
        );

        // Essence-exclusive families with NO core tiers in slot_db MUST still pass with max_tier=Some(1).
        let gloves_db = db.slot_db("Gloves (INT)").unwrap();
        let horror = &gloves_db.perfect_essence[0];
        let t1_horror = mk_target(AffixSide::Suffix, "SoulCore", Some(1));
        assert!(
            essence_matches_target_in(&db, "Gloves (INT)", horror, &t1_horror),
            "Essence of Horror (SoulCore) must remain eligible even with max_tier=Some(1)"
        );
        assert!(
            !essence_matches_target_in(&db, "Gloves (INT)", &gloves_db.essence[0], &t1_def),
            "Gloves Lesser Essence of Enhancement must NOT satisfy T1 DefencesPercent"
        );

        let ring_db = db.slot_db("Ring").unwrap();
        let breach = &ring_db.perfect_essence[0];
        let t1_breach = mk_target(AffixSide::Prefix, "LocalMaximumQuality", Some(1));
        assert!(
            essence_matches_target_in(&db, "Ring", breach, &t1_breach),
            "Essence of the Breach (LocalMaximumQuality) must remain eligible with max_tier=Some(1)"
        );

        // End-to-end MDP sanity check: solving for Focus T1 DefencesPercent must NOT pick Enhancement.
        let mut pr = SolverPrices::empty(20.0, 200.0);
        pr.insert("Orb of Transmutation", 0.01);
        pr.insert("Greater Orb of Transmutation", 0.05);
        pr.insert("Perfect Orb of Transmutation", 0.5);
        pr.insert("Orb of Augmentation", 0.01);
        pr.insert("Greater Orb of Augmentation", 0.05);
        pr.insert("Perfect Orb of Augmentation", 0.5);
        pr.insert("Regal Orb", 0.05);
        pr.insert("Greater Regal Orb", 0.2);
        pr.insert("Perfect Regal Orb", 1.0);
        pr.insert("Lesser Essence of Enhancement", 0.01);
        pr.insert("Essence of Enhancement", 0.02);
        pr.insert("Greater Essence of Enhancement", 0.05);
        pr.insert("Orb of Annulment", 2.0);
        pr.insert("Chaos Orb", 1.0);
        let spec = MdpSpec {
            name: "Focus T1 ES%".into(),
            slot_key: "Focus".into(),
            ilvl: 82,
            start_rarity: StartRarity::Normal,
            start_hits: Vec::new(),
            start_junk_p: 0,
            start_junk_s: 0,
            start_desec_state: DESEC_NONE,
            start_fractured: FRAC_NONE,
            start_crafted_used: false,
            targets: vec![TargetModSpec {
                label: "T1 %ES".into(),
                side: AffixSide::Prefix,
                families: vec!["DefencesPercent".into()],
                max_tier: Some(1),
                allow_desecrated: false,
                allow_essence: true,
            }],
            recovery: RecoveryConfig {
                base_cost_div: 0.10,
                recycle_3_to_1: false,
                corrupted: false,
                reforge_fee_div: 0.0,
                bailout_value_div: 0.0,
                partial_hit_resale_div: Default::default(),
            },
            market_price_div: Some(5.0),
            allow_catalysts: false,
            allow_desecrate: false,
            allow_lord_omens: false,
            allow_annul: true,
            allow_chaos: true,
            allow_omen_of_light: false,
            allow_essences: true,
            allow_fracture: false,
            side_split: false,
            rollouts: 0,
            seed: 1,
            max_states: Some(4_000),
            max_p_override: 0,
            max_s_override: 0,
        };
        let (_sol, policy) = solve_mdp_with_full_policy(&db, &spec, &pr).expect("solve Focus T1");
        for row in policy.values() {
            assert!(
                !row.action.contains("Essence of Enhancement"),
                "Focus T1 DefencesPercent MDP must NEVER select Essence of Enhancement, got: {}",
                row.action
            );
        }
    }

    #[test]
    fn desecrated_mod_with_different_stat_template_does_not_satisfy_core_family_target() {
        // Real PoE2 1.0 Focus fixture:
        // - Core prefix `IncreaseSocketedGemLevel` = `+1 to Level of all Spell Skills`
        // - Desecrated prefix `IncreaseSocketedGemLevel` = `+1 to Level of all Minion Skills`
        // - Core prefix `DefencesPercent` = `(74-100)% increased Energy Shield`
        // - Desecrated prefix `DefencesPercent` = `(85-100)% increased Energy Shield` (SAME stat!)
        // - Desecrated-only prefix `DesecratedFocusExclusive` (no core tiers -> allowed!)
        let db_with_desec_minion = Poe2Db::load_from_str(
            r#"{
              "Focus": {
                "prefix": [
                  {"family": "IncreaseSocketedGemLevel", "tiers": [
                    {"ilvl": 5, "weight": 500, "str": "+1 to Level of all Spell Skills", "name": "Mage's"}
                  ]},
                  {"family": "DefencesPercent", "tiers": [
                    {"ilvl": 74, "weight": 1000, "str": "(92—100)% increased Energy Shield", "name": "Unfaltering"}
                  ]},
                  {"family": "IncreasedMana", "tiers": [
                    {"ilvl": 1, "weight": 4000, "str": "+(20—40) to maximum Mana", "name": "Beryl"}
                  ]},
                  {"family": "IncreasedLife", "tiers": [
                    {"ilvl": 1, "weight": 4000, "str": "+(20—40) to maximum Life", "name": "Hale"}
                  ]}
                ],
                "suffix": [
                  {"family": "ColdResistance", "tiers": [
                    {"ilvl": 1, "weight": 3000, "str": "+(10—20)% to Cold Resistance", "name": "of the Inuit"}
                  ]},
                  {"family": "FireResistance", "tiers": [
                    {"ilvl": 1, "weight": 3000, "str": "+(10—20)% to Fire Resistance", "name": "of the Whelpling"}
                  ]}
                ],
                "desecrated_prefix": [
                  {"family": "IncreaseSocketedGemLevel", "ilvl": 65, "weight": 0, "weight_known": false, "str": "+1 to Level of all Minion Skills", "lord": ""},
                  {"family": "DefencesPercent", "ilvl": 65, "weight": 0, "weight_known": false, "str": "(85—100)% increased Energy Shield", "lord": ""},
                  {"family": "DesecratedFocusExclusive", "ilvl": 65, "weight": 0, "weight_known": false, "str": "(15—20)% increased Chaos Damage", "lord": ""}
                ],
                "desecrated_suffix": [],
                "essence": [],
                "perfect_essence": []
              }
            }"#,
        )
        .expect("load db with desecrated minion");

        let db_without_desec_minion = Poe2Db::load_from_str(
            r#"{
              "Focus": {
                "prefix": [
                  {"family": "IncreaseSocketedGemLevel", "tiers": [
                    {"ilvl": 5, "weight": 500, "str": "+1 to Level of all Spell Skills", "name": "Mage's"}
                  ]},
                  {"family": "DefencesPercent", "tiers": [
                    {"ilvl": 74, "weight": 1000, "str": "(92—100)% increased Energy Shield", "name": "Unfaltering"}
                  ]},
                  {"family": "IncreasedMana", "tiers": [
                    {"ilvl": 1, "weight": 4000, "str": "+(20—40) to maximum Mana", "name": "Beryl"}
                  ]},
                  {"family": "IncreasedLife", "tiers": [
                    {"ilvl": 1, "weight": 4000, "str": "+(20—40) to maximum Life", "name": "Hale"}
                  ]}
                ],
                "suffix": [
                  {"family": "ColdResistance", "tiers": [
                    {"ilvl": 1, "weight": 3000, "str": "+(10—20)% to Cold Resistance", "name": "of the Inuit"}
                  ]},
                  {"family": "FireResistance", "tiers": [
                    {"ilvl": 1, "weight": 3000, "str": "+(10—20)% to Fire Resistance", "name": "of the Whelpling"}
                  ]}
                ],
                "desecrated_prefix": [
                  {"family": "DefencesPercent", "ilvl": 65, "weight": 0, "weight_known": false, "str": "(85—100)% increased Energy Shield", "lord": ""},
                  {"family": "DesecratedFocusExclusive", "ilvl": 65, "weight": 0, "weight_known": false, "str": "(15—20)% increased Chaos Damage", "lord": ""}
                ],
                "desecrated_suffix": [],
                "essence": [],
                "perfect_essence": []
              }
            }"#,
        )
        .expect("load db without desecrated minion");

        let pr = SolverPrices::test_fixture();
        let make_spec = |fam: &str| MdpSpec {
            name: format!("Focus {fam}"),
            slot_key: "Focus".into(),
            ilvl: 82,
            start_rarity: StartRarity::Rare,
            start_hits: Vec::new(),
            start_junk_p: 2,
            start_junk_s: 2,
            start_desec_state: DESEC_NONE,
            start_fractured: FRAC_NONE,
            start_crafted_used: false,
            targets: vec![TargetModSpec {
                label: fam.into(),
                side: AffixSide::Prefix,
                families: vec![fam.into()],
                max_tier: None,
                allow_desecrated: true,
                allow_essence: false,
            }],
            recovery: RecoveryConfig {
                base_cost_div: 2.0,
                recycle_3_to_1: false,
                corrupted: false,
                reforge_fee_div: 0.0,
                bailout_value_div: 0.0,
                partial_hit_resale_div: Default::default(),
            },
            market_price_div: None,
            allow_catalysts: false,
            allow_desecrate: true,
            allow_lord_omens: false,
            allow_annul: false,
            allow_chaos: true,
            allow_omen_of_light: true,
            allow_essences: false,
            allow_fracture: false,
            side_split: false,
            rollouts: 0,
            seed: 1,
            max_states: Some(4_000),
            max_p_override: 0,
            max_s_override: 0,
        };

        // 1. Focus `+1 Spell Skills` (`IncreaseSocketedGemLevel`): Desecrated `+1 Minion Skills`
        //    MUST NOT match `CompiledTarget::matches_tier`!
        let spell_spec = make_spec("IncreaseSocketedGemLevel");
        let mut builder = CraftMdpBuilder::new(&db_with_desec_minion, &spell_spec, &pr, &[])
            .expect("build spell mdp");
        let desec_pool = builder.get_desec_pool(AffixSide::Prefix, 0);
        assert!(
            desec_pool
                .tiers
                .iter()
                .filter(|t| t.family == "IncreaseSocketedGemLevel")
                .all(|t| t.target_bits == 0),
            "Desecrated `+1 Minion Skills` must NOT satisfy core `+1 Spell Skills` target!"
        );

        // Removing `+1 Minion Skills` from desecrated_prefix must NOT make `+1 Spell Skills` more
        // expensive (in fact, having a non-target desecrated mod slightly dilutes Well odds, so
        // `sol_with.expected_cost_div >= sol_without.expected_cost_div - 1e-6`, never artificially cheaper!).
        let sol_with = solve_mdp(&db_with_desec_minion, &spell_spec, &pr).expect("solve with");
        let sol_without =
            solve_mdp(&db_without_desec_minion, &spell_spec, &pr).expect("solve without");
        assert!(
            sol_with.expected_cost_div >= sol_without.expected_cost_div - 1e-6,
            "Desecrated `+1 Minion Skills` must NEVER make `+1 Spell Skills` artificially cheaper ({:.4}d vs {:.4}d)",
            sol_with.expected_cost_div,
            sol_without.expected_cost_div
        );

        // 2. Identical stat template Desecrated mod (`DefencesPercent` -> `#% increased energy shield`)
        //    MUST STILL satisfy the core `DefencesPercent` target!
        let es_spec = make_spec("DefencesPercent");
        let mut es_builder =
            CraftMdpBuilder::new(&db_with_desec_minion, &es_spec, &pr, &[]).expect("build es mdp");
        let es_desec = es_builder.get_desec_pool(AffixSide::Prefix, 0);
        assert!(
            es_desec
                .tiers
                .iter()
                .any(|t| t.family == "DefencesPercent" && t.target_bits == 1),
            "Desecrated `#% increased Energy Shield` (same stat template) MUST still satisfy DefencesPercent target!"
        );

        // 3. Desecrated-only target family (`core_templates.is_empty()`) MUST STILL be allowed!
        let excl_spec = make_spec("DesecratedFocusExclusive");
        let mut excl_builder = CraftMdpBuilder::new(&db_with_desec_minion, &excl_spec, &pr, &[])
            .expect("build exclusive desec mdp");
        let excl_desec = excl_builder.get_desec_pool(AffixSide::Prefix, 0);
        assert!(
            excl_desec
                .tiers
                .iter()
                .any(|t| t.family == "DesecratedFocusExclusive" && t.target_bits == 1),
            "Desecrated-only family (`core_templates.is_empty()`) must remain allowed!"
        );
    }
}
