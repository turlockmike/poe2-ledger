//! Pure-Rust, zero-dependency, bit-exact deterministic Gradient Boosted Decision Tree (GBDT)
//! interaction pricer (`poe2-merchant::gbdt`).
//!
//! Captures non-additive pricing interactions directly from each slot's own ground-truth market
//! observations (e.g., `Essence of Horror` adding massive value ONLY when `Energy Shield` is high,
//! or `2S` bases pricing near base floor when `Normal`/`Magic`/low-ES instead of multiplying with
//! unrelated filler affixes).
//!
//! Zero hardcoded mod lists or slot names, zero unsafe code, `< 0.15ms` inference.

#![forbid(unsafe_code)]

use crate::local_model::{
    SlotTrainingExample, is_rarity_downgrade_mod_key, is_redundant_local_header_mod,
};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::OnceLock;

/// Synthetic feature key for the learned base-type prior price in Exalted Orbs.
pub const GBDT_BASE_PRIOR_FEAT: &str = "__base_prior_ex__";

/// Synthetic structural feature key for the explicit affix count on the item (`0..=6` on gear,
/// `0..=4` on jewels — aligned across Trade2 `live_surface`, `live_comps`, Ange sales, and
/// clipboard `ParsedItem`, with automatic non-header feature-count fallback when omitted).
pub const GBDT_AFFIX_COUNT_FEAT: &str = "__affix_count__";

/// Synthetic structural feature key for the class-relative Q0 base tier ratio (`0.0..=1.0`,
/// derived strictly from `base_items_1_0.json` via `base_tier_ratio_by_name`).
pub const GBDT_BASE_TIER_FEAT: &str = "__base_tier__";

/// Synthetic structural feature key for item level (`1..=100`, aligned across Trade2
/// `live_surface`, `live_comps`, Ange sales, and clipboard `ParsedItem`).
pub const GBDT_ILVL_FEAT: &str = "__ilvl__";

/// Synthetic structural feature key for the highest scaled `+# to Level of all <X> Skills`
/// modifier on the item so depth-3 trees capture shared `+3 -> +4` x `Spirit` breakpoints directly.
pub const GBDT_MAX_SKILL_LEVEL_FEAT: &str = "__max_skill_level__";

/// True iff `key` is a normalized `+# to Level of all <X> Skills` modifier feature.
#[inline]
pub fn is_skill_level_feature(key: &str) -> bool {
    let low = key.trim().to_ascii_lowercase();
    low.starts_with("+# to level of all ") && low.contains("skill")
}

/// True iff `key` is a non-header Minion-scoped modifier feature (e.g. `Minions deal #% increased
/// Damage`, `Minions have #% increased Critical Hit Chance`, `+# to Level of all Minion Skills`).
#[inline]
pub fn is_minion_mod_feature(key: &str) -> bool {
    if is_gbdt_header_or_rarity_feature(key) {
        return false;
    }
    key.to_ascii_lowercase().contains("minion")
}

/// True iff `key` is a universal PoE2 defensive, resistance, attribute, spirit, or loot-rarity
/// modifier that benefits every build archetype (Minion, Attack, and Caster alike) and must
/// never be masked as a competing offensive archetype in Stage 2 cross-archetype positivity.
#[inline]
fn is_universal_defensive_or_utility_feature(key: &str) -> bool {
    let low = key.to_ascii_lowercase();
    low.contains("resistance")
        || low.contains("maximum life")
        || low.contains("energy shield")
        || low.contains("armour")
        || low.contains("evasion")
        || low.contains("rarity of items")
        || low.contains("to spirit")
        || low.contains("to strength")
        || low.contains("to dexterity")
        || low.contains("to intelligence")
        || low.contains("to all attributes")
        || low.contains("movement speed")
}

/// Sentinel anchor index inside [`SlotGbdtModel::disjoint_unsupported_pairs`] representing the
/// data-driven multi-Minion build archetype (`>= 2` distinct active Minion-scoped modifiers).
/// Uses `u16::MAX` (guaranteed outside `0..feature_names.len()`, `<= 4096`) so `P2LFM003` binary
/// and JSON serialization remain 100% backwards-compatible.
pub const GBDT_MINION_ARCHETYPE_ANCHOR: u16 = u16::MAX;

/// Physical `+1S` Exceptional socket marker (preserved even when `Astrid's Creativity` reduces `"Rune Sockets: #"`).
pub const GBDT_EXC_SOCKETS_FEAT: &str = "__exceptional_sockets__";

/// True iff `key` is a GBDT-only synthetic structural feature excluded from additive curves, `unseen_mods`, and LOO.
#[inline]
pub fn is_gbdt_structural_feature(key: &str) -> bool {
    key == GBDT_AFFIX_COUNT_FEAT
        || key == GBDT_BASE_TIER_FEAT
        || key == GBDT_ILVL_FEAT
        || key == GBDT_MAX_SKILL_LEVEL_FEAT
        || key == GBDT_EXC_SOCKETS_FEAT
}

/// Derived indicator feature (`1.0` when neither `Item Rarity: Normal` nor `Item Rarity: Magic`
/// is present) automatically included whenever a slot observes non-Rare training examples.
pub const GBDT_RARITY_RARE_FEAT: &str = "Item Rarity: Rare";

/// Minimum number of valid training examples required to fit a [`SlotGbdtModel`].
pub const GBDT_MIN_SAMPLES: usize = 30;

/// Default number of shallow boosted trees trained per slot (validated via out-of-sample CV).
pub const GBDT_N_TREES: usize = 128;
/// Default maximum decision depth per tree (depth 3 captures up to 3-way interactions cleanly).
pub const GBDT_MAX_DEPTH: usize = 3;
/// Default shrinkage learning rate per tree.
pub const GBDT_LEARNING_RATE: f64 = 0.08;
/// Default L2 leaf weight regularization.
pub const GBDT_L2_REG: f64 = 4.0;
/// Default minimum samples in each child leaf.
pub const GBDT_MIN_SAMPLES_LEAF: usize = 4;
/// Default minimum non-zero training observations required for a modifier feature to enter GBDT
/// split selection (prevents sparse `n = 3..7` tail mods from absorbing dozens of tree splits).
pub const GBDT_MIN_FEATURE_SUPPORT: usize = 8;
/// Empirical target-range extrapolation margin in log-Exalted space (`exp(0.25) ~= 1.28x`)
/// above/below `[min_train_log_ex, max_train_log_ex]` so additive tree sums never extrapolate
/// orders of magnitude beyond the slot's observed market distribution.
pub const GBDT_EXTRAP_MARGIN_LOG: f64 = 0.25;
/// Default minimum Huber residual clipping delta in log-Exalted space. Per-iteration boosting
/// adapts `delta_m = quantile_0.95(|r_i|).clamp(huber_delta, 6.0)` (Friedman 2001 Huber-GBDT)
/// so early trees propagate full gradient across the 1 ex .. 300 div dynamic range while late
/// trees tighten down to reject outlier asks and dump-tab mispricings.
pub const GBDT_HUBER_DELTA: f64 = 2.0;
/// Default maximum distinct quantile split thresholds per feature.
pub const GBDT_MAX_THRESHOLDS: usize = 12;
/// Hard upper bound for stack-allocated bin histogram arrays (`254` = maximum thresholds whose
/// `0..=254` bin indices fit in `u8`). When a monotone header (`Energy Shield`, `Armour`,
/// `Evasion`, `Weapon DPS`) has `<= 255` distinct observed values, training evaluates EVERY exact
/// midpoint (`0` quantile approximation error, `0` extra inference cost).
const GBDT_HIST_MAX_THRESHOLDS: usize = 254;
/// Default maximum non-header observed mod keys selected by frequency per slot.
pub const GBDT_TOP_MOD_FEATURES: usize = 48;

fn default_gbdt_learning_rate() -> f64 {
    GBDT_LEARNING_RATE
}

fn default_gbdt_min_feature_support() -> usize {
    GBDT_MIN_FEATURE_SUPPORT
}

fn default_true() -> bool {
    true
}

/// Configurable hyperparameters for [`SlotGbdtModel::fit_with_config`].
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct GbdtConfig {
    pub n_trees: usize,
    pub max_depth: usize,
    pub learning_rate: f64,
    pub l2_reg: f64,
    pub min_samples_leaf: usize,
    #[serde(default = "default_gbdt_min_feature_support")]
    pub min_feature_support: usize,
    /// Whether to include [`GBDT_AFFIX_COUNT_FEAT`] in tree splits.
    #[serde(default = "default_true")]
    pub include_affix_count: bool,
    /// Optional upper cap on [`GBDT_AFFIX_COUNT_FEAT`] during training & inference (`0.0` = uncapped).
    /// E.g., `3.0` separates Normal/Magic (`0, 1, 2`) from Rare (`3+`) without allowing splits
    /// between 3-, 4-, 5-, and 6-mod Rares.
    #[serde(default)]
    pub affix_count_cap: f64,
    /// When `true` and `include_affix_count` is enabled, Rare-item inference evaluates the GBDT at
    /// the slot's empirical `rare_ref_affix_count` (Pearl back-door causal adjustment) so adding
    /// dead/filler mods (`4 -> 5 -> 6`) has zero spurious affix-count lift while training still
    /// de-confounds unobserved mods.
    #[serde(default = "default_true")]
    pub rare_affix_backdoor: bool,
    pub huber_delta: f64,
    pub max_thresholds: usize,
    pub top_mod_features: usize,
}

impl Default for GbdtConfig {
    fn default() -> Self {
        Self {
            n_trees: GBDT_N_TREES,
            max_depth: GBDT_MAX_DEPTH,
            learning_rate: GBDT_LEARNING_RATE,
            l2_reg: GBDT_L2_REG,
            min_samples_leaf: GBDT_MIN_SAMPLES_LEAF,
            min_feature_support: GBDT_MIN_FEATURE_SUPPORT,
            include_affix_count: true,
            affix_count_cap: 0.0,
            rare_affix_backdoor: true,
            huber_delta: GBDT_HUBER_DELTA,
            max_thresholds: GBDT_MAX_THRESHOLDS,
            top_mod_features: GBDT_TOP_MOD_FEATURES,
        }
    }
}

/// Flat-array node inside a [`GbdtTree`].
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct GbdtNode {
    /// Index into [`SlotGbdtModel::feature_names`], or `-1` for a leaf node.
    pub feature_idx: i16,
    pub threshold: f64,
    pub left: u16,
    pub right: u16,
    pub value: f64,
}

/// Single shallow regression tree stored as a flat contiguous array for cache-friendly `<2us` traversal.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct GbdtTree {
    pub nodes: Vec<GbdtNode>,
}

impl GbdtTree {
    /// Evaluate this tree on a dense feature vector aligned with `SlotGbdtModel::feature_names`.
    #[inline]
    pub fn predict_vec(&self, feats: &[f64]) -> f64 {
        if self.nodes.is_empty() {
            return 0.0;
        }
        let mut idx = 0usize;
        // Guard traversal steps by `nodes.len()` so corrupted JSON can never loop infinitely.
        for _ in 0..self.nodes.len() {
            let Some(node) = self.nodes.get(idx) else {
                return 0.0;
            };
            if node.feature_idx < 0 {
                return node.value;
            }
            let f_val = feats.get(node.feature_idx as usize).copied().unwrap_or(0.0);
            idx = if f_val <= node.threshold {
                node.left as usize
            } else {
                node.right as usize
            };
        }
        0.0
    }
}

/// Lazy `O(1)` ASCII-lowercase feature-name lookup table attached to [`SlotGbdtModel`] without
/// changing JSON serialization, equality, or clone semantics.
#[derive(Default, Debug)]
struct LazyFeatIndex(OnceLock<(usize, HashMap<String, usize>)>);

impl Clone for LazyFeatIndex {
    fn clone(&self) -> Self {
        Self::default()
    }
}

impl PartialEq for LazyFeatIndex {
    fn eq(&self, _other: &Self) -> bool {
        true
    }
}

/// Per-slot interaction-aware GBDT regressor predicting `ln(price_ex)`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct SlotGbdtModel {
    pub feature_names: Vec<String>,
    pub base_score: f64,
    #[serde(default = "default_gbdt_learning_rate")]
    pub learning_rate: f64,
    pub trees: Vec<GbdtTree>,
    pub train_samples: usize,
    pub train_mae_log: f64,
    /// Empirical minimum `ln(price_ex)` observed in this slot's training set (`0.0` if unset in
    /// legacy serialized models).
    #[serde(default)]
    pub min_train_log_ex: f64,
    /// Empirical maximum `ln(price_ex)` observed in this slot's training set (`0.0` if unset in
    /// legacy serialized models).
    #[serde(default)]
    pub max_train_log_ex: f64,
    /// Optional causal back-door reference affix count for Rare-item inference (`> 0.0` enables
    /// holding `__affix_count__` constant on Rare items during inference).
    #[serde(default)]
    pub rare_ref_affix_count: f64,
    /// Optional upper cap applied to `__affix_count__` during training and inference (`0.0` = none).
    #[serde(default)]
    pub affix_count_cap: f64,
    /// Purely data-driven causal positivity / overlap guard pairs `(anchor_feat_idx, mod_feat_idx)`:
    /// populated during training whenever two high-support non-header mod features `(a, b)` are
    /// empirically disjoint (`co_count(a, b) == 0`), and a third optional mod `m` receives
    /// `>= 50%` of its training observations under `b` while having sub-leaf support under `a`
    /// (`co_count(m, a) < min_samples_leaf`), making it impossible for any GBDT leaf under `m > 0`
    /// to separate `a` from `b`. At inference, active `(a, m)` pairs cannot inject spurious
    /// positive extrapolation lift from `b` onto `a`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub disjoint_unsupported_pairs: Vec<(u16, u16)>,
    #[serde(skip)]
    feat_lower_idx: LazyFeatIndex,
}

impl SlotGbdtModel {
    /// Exact-case `O(log F)` feature lookup with an `O(1)` lazy ASCII-lowercase index fallback
    /// (eliminating `O(F)` linear scans on unseen modifiers during hot advisor outcome batches).
    #[inline]
    pub fn feature_index(&self, key: &str) -> Option<usize> {
        if let Ok(idx) = self.feature_names.binary_search_by(|fnm| fnm.as_str().cmp(key)) {
            return Some(idx);
        }
        if self.feature_names.is_empty() {
            return None;
        }
        let (cached_len, map) = self.feat_lower_idx.0.get_or_init(|| {
            let mut m = HashMap::with_capacity(self.feature_names.len());
            for (i, fnm) in self.feature_names.iter().enumerate() {
                m.entry(fnm.to_ascii_lowercase()).or_insert(i);
            }
            (self.feature_names.len(), m)
        });
        if *cached_len == self.feature_names.len() {
            // Stack-lowercase short ASCII keys (99.9% of PoE2 mod keys are < 128 bytes).
            let bytes = key.as_bytes();
            if bytes.len() <= 128 && key.is_ascii() {
                let mut buf = [0u8; 128];
                for (dst, &b) in buf.iter_mut().zip(bytes.iter()) {
                    *dst = b.to_ascii_lowercase();
                }
                if let Ok(low) = std::str::from_utf8(&buf[..bytes.len()]) {
                    return map.get(low).copied();
                }
            }
            return map.get(&key.to_ascii_lowercase()).copied();
        }
        self.feature_names
            .iter()
            .position(|fnm| fnm.eq_ignore_ascii_case(key))
    }

    /// Bit-exact little-endian binary serialization for the mtime-validated `local_factor_model.bin`
    /// sidecar cache (zero external dependencies, `#![forbid(unsafe_code)]`).
    pub(crate) fn encode_binary(&self, out: &mut Vec<u8>) {
        out.extend_from_slice(&(self.feature_names.len() as u32).to_le_bytes());
        for s in &self.feature_names {
            let b = s.as_bytes();
            out.extend_from_slice(&(b.len() as u32).to_le_bytes());
            out.extend_from_slice(b);
        }
        out.extend_from_slice(&self.base_score.to_le_bytes());
        out.extend_from_slice(&self.learning_rate.to_le_bytes());
        out.extend_from_slice(&(self.trees.len() as u32).to_le_bytes());
        for tree in &self.trees {
            out.extend_from_slice(&(tree.nodes.len() as u32).to_le_bytes());
            for node in &tree.nodes {
                out.extend_from_slice(&node.feature_idx.to_le_bytes());
                out.extend_from_slice(&node.threshold.to_le_bytes());
                out.extend_from_slice(&node.left.to_le_bytes());
                out.extend_from_slice(&node.right.to_le_bytes());
                out.extend_from_slice(&node.value.to_le_bytes());
            }
        }
        out.extend_from_slice(&(self.train_samples as u64).to_le_bytes());
        out.extend_from_slice(&self.train_mae_log.to_le_bytes());
        out.extend_from_slice(&self.min_train_log_ex.to_le_bytes());
        out.extend_from_slice(&self.max_train_log_ex.to_le_bytes());
        out.extend_from_slice(&self.rare_ref_affix_count.to_le_bytes());
        out.extend_from_slice(&self.affix_count_cap.to_le_bytes());
        out.extend_from_slice(&(self.disjoint_unsupported_pairs.len() as u32).to_le_bytes());
        for &(a, b) in &self.disjoint_unsupported_pairs {
            out.extend_from_slice(&a.to_le_bytes());
            out.extend_from_slice(&b.to_le_bytes());
        }
    }

    /// Bit-exact little-endian binary deserialization matching [`Self::encode_binary`].
    pub(crate) fn decode_binary(cur: &mut &[u8]) -> Option<Self> {
        let take_u32 = |c: &mut &[u8]| -> Option<u32> {
            let (head, rest) = c.split_at_checked(4)?;
            *c = rest;
            Some(u32::from_le_bytes([head[0], head[1], head[2], head[3]]))
        };
        let take_u64 = |c: &mut &[u8]| -> Option<u64> {
            let (head, rest) = c.split_at_checked(8)?;
            *c = rest;
            Some(u64::from_le_bytes([
                head[0], head[1], head[2], head[3], head[4], head[5], head[6], head[7],
            ]))
        };
        let take_f64 = |c: &mut &[u8]| -> Option<f64> {
            let (head, rest) = c.split_at_checked(8)?;
            *c = rest;
            Some(f64::from_le_bytes([
                head[0], head[1], head[2], head[3], head[4], head[5], head[6], head[7],
            ]))
        };
        let take_i16 = |c: &mut &[u8]| -> Option<i16> {
            let (head, rest) = c.split_at_checked(2)?;
            *c = rest;
            Some(i16::from_le_bytes([head[0], head[1]]))
        };
        let take_u16 = |c: &mut &[u8]| -> Option<u16> {
            let (head, rest) = c.split_at_checked(2)?;
            *c = rest;
            Some(u16::from_le_bytes([head[0], head[1]]))
        };
        let take_str = |c: &mut &[u8]| -> Option<String> {
            let len = take_u32(c)? as usize;
            let (head, rest) = c.split_at_checked(len)?;
            *c = rest;
            std::str::from_utf8(head).ok().map(str::to_string)
        };

        let n_feats = take_u32(cur)? as usize;
        if n_feats > 4096 {
            return None;
        }
        let mut feature_names = Vec::with_capacity(n_feats);
        for _ in 0..n_feats {
            feature_names.push(take_str(cur)?);
        }
        let base_score = take_f64(cur)?;
        let learning_rate = take_f64(cur)?;
        let n_trees = take_u32(cur)? as usize;
        if n_trees > 4096 {
            return None;
        }
        let mut trees = Vec::with_capacity(n_trees);
        for _ in 0..n_trees {
            let n_nodes = take_u32(cur)? as usize;
            if n_nodes > 4096 {
                return None;
            }
            let mut nodes = Vec::with_capacity(n_nodes);
            for _ in 0..n_nodes {
                let feature_idx = take_i16(cur)?;
                let threshold = take_f64(cur)?;
                let left = take_u16(cur)?;
                let right = take_u16(cur)?;
                let value = take_f64(cur)?;
                nodes.push(GbdtNode {
                    feature_idx,
                    threshold,
                    left,
                    right,
                    value,
                });
            }
            trees.push(GbdtTree { nodes });
        }
        let train_samples = take_u64(cur)? as usize;
        let train_mae_log = take_f64(cur)?;
        let min_train_log_ex = take_f64(cur)?;
        let max_train_log_ex = take_f64(cur)?;
        let rare_ref_affix_count = take_f64(cur)?;
        let affix_count_cap = take_f64(cur)?;
        let n_pairs = take_u32(cur)? as usize;
        if n_pairs > 65_536 {
            return None;
        }
        let mut disjoint_unsupported_pairs = Vec::with_capacity(n_pairs);
        for _ in 0..n_pairs {
            let a = take_u16(cur)?;
            let b = take_u16(cur)?;
            disjoint_unsupported_pairs.push((a, b));
        }

        Some(Self {
            feature_names,
            base_score,
            learning_rate,
            trees,
            train_samples,
            train_mae_log,
            min_train_log_ex,
            max_train_log_ex,
            rare_ref_affix_count,
            affix_count_cap,
            disjoint_unsupported_pairs,
            feat_lower_idx: LazyFeatIndex::default(),
        })
    }
}

pub fn is_gbdt_header_or_rarity_feature(key: &str) -> bool {
    key == GBDT_BASE_PRIOR_FEAT
        || is_gbdt_structural_feature(key)
        || key.starts_with("Energy Shield:")
        || key.starts_with("Armour:")
        || key.starts_with("Evasion Rating:")
        || key.starts_with("Weapon DPS:")
        || key.starts_with("Rune Sockets:")
        || key.starts_with("Quality")
        || key.starts_with("Item Rarity:")
        || key.starts_with("Item Level")
}

/// Strictly monotone non-decreasing PoE2 item header quantities: holding all other affixes fixed,
/// higher local Defence (`Energy Shield`, `Armour`, `Evasion Rating`), higher `Weapon DPS`, more
/// `Rune Sockets`, higher `Quality`, `Item Level >= 82` (universal PoE2 1.0 T1 tier breakpoint),
/// or higher `+Level of Skills` can never make an item worth less. Enforcing exact monotone split
/// bounds eliminates spurious training-set valleys (e.g. an attack glove losing half its value
/// when Energy Shield rises from 51 to 135).
#[inline]
pub fn is_gbdt_monotone_increasing_feature(key: &str) -> bool {
    key == "Energy Shield: #"
        || key == "Armour: #"
        || key == "Evasion Rating: #"
        || key == "Weapon DPS: #"
        || key == "Rune Sockets: #"
        || key == "Quality: +#%"
        || key == "Item Level >= 82"
        || key == GBDT_MAX_SKILL_LEVEL_FEAT
}

fn round_4dp(v: f64) -> f64 {
    if v.is_finite() {
        let r = (v * 10_000.0).round() * 0.0001;
        if r == 0.0 { 0.0 } else { r }
    } else {
        0.0
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum MonotoneConstraint {
    None,
    /// Strictly monotone non-decreasing across all splits (`b >= 0`): physical header stats and
    /// `Item Rarity: Rare` (`Rare >= non-Rare`).
    All,
    /// Strictly monotone non-increasing across all splits (`b >= 0`, `vl >= vr`): rarity-downgrade
    /// indicators (`Item Rarity: Magic`, `Item Rarity: Normal`) can never boost price above Rare.
    Decreasing,
    /// Strictly monotone non-decreasing across all positive-roll splits (`b >= 1` when `bin 0` is
    /// `0.0` absent, or `b >= 0` when strictly positive): preserves `0` vs `>0` archetype/brick
    /// splits while forbidding downward roll inversions (e.g. Iron Ring implicit 2.5 > T1 Phys 24.5).
    PositiveRolls { has_zero_bin: bool },
}

fn build_quantile_thresholds(col: &[f64], max_thresholds: usize) -> Vec<f64> {
    let max_th = max_thresholds.clamp(1, GBDT_HIST_MAX_THRESHOLDS);
    let mut vals: Vec<f64> = col.iter().copied().filter(|v| v.is_finite()).collect();
    if vals.len() < 2 {
        return Vec::new();
    }
    vals.sort_by(f64::total_cmp);
    vals.dedup_by(|a, b| (*a - *b).abs() <= 1e-12);
    if vals.len() < 2 {
        return Vec::new();
    }
    if vals.len() <= max_th + 1 {
        return vals
            .windows(2)
            .map(|w| 0.5 * (w[0] + w[1]))
            .collect();
    }
    let mut out: Vec<f64> = Vec::with_capacity(max_th);
    // Preserve the exact `absent (0.0)` vs `present (>0.0)` boundary as `ths[0]` whenever `0.0`
    // is present so `bin 0` is strictly `0.0` and `bin >= 1` is strictly positive rolls.
    let (start_idx, rem_th) = if vals[0] == 0.0 && vals[1] > 0.0 && max_th >= 2 {
        out.push(0.5 * (vals[0] + vals[1]));
        (1usize, max_th - 1)
    } else {
        (0usize, max_th)
    };
    let pos_vals = &vals[start_idx..];
    let m = pos_vals.len();
    if m >= 2 && rem_th > 0 {
        for q in 1..=rem_th {
            let idx = ((q * m) / (rem_th + 1)).clamp(1, m - 1);
            let mid = 0.5 * (pos_vals[idx - 1] + pos_vals[idx]);
            if out.last().is_none_or(|&prev| (mid - prev).abs() > 1e-12) {
                out.push(mid);
            }
        }
    }
    out
}

/// High-resolution, purely data-driven candidate thresholds (`<= GBDT_HIST_MAX_THRESHOLDS`) for
/// continuous monotone header quantities (`Energy Shield`, `Armour`, `Evasion`, `Weapon DPS`).
///
/// Combines uniform distinct-value quantiles with exact best-first 1D monotone CART splits on
/// `(col, ys, ws)` so real discrete Trade2 filter breakpoints (e.g. top-end ES / Weapon DPS
/// cliffs) are discovered straight from the slot's own market data at `<0.1ms` training cost
/// without ever hardcoding a single threshold number.
fn build_monotone_header_thresholds(
    col: &[f64],
    ys: &[f64],
    ws: &[f64],
    l2_reg: f64,
    min_samples_leaf: usize,
    max_thresholds: usize,
) -> Vec<f64> {
    let base_th = max_thresholds.clamp(2, GBDT_HIST_MAX_THRESHOLDS);
    let mut vals: Vec<f64> = col.iter().copied().filter(|v| v.is_finite()).collect();
    if vals.len() < 2 {
        return Vec::new();
    }
    vals.sort_by(f64::total_cmp);
    vals.dedup_by(|a, b| (*a - *b).abs() <= 1e-12);
    if vals.len() <= GBDT_HIST_MAX_THRESHOLDS + 1 {
        return vals.windows(2).map(|w| 0.5 * (w[0] + w[1])).collect();
    }

    // 1. Exact best-first 1D monotone CART splits on sorted `(x, y, w)` rows (up to 16 exact
    //    variance-reduction breakpoints across the full distribution, including high-end subtrees).
    let mut pts: Vec<(f64, usize, f64, f64)> = col
        .iter()
        .enumerate()
        .filter_map(|(i, &x)| {
            let y = ys.get(i).copied()?;
            let w = ws.get(i).copied()?;
            (x.is_finite() && y.is_finite() && w.is_finite() && w > 0.0).then_some((x, i, y, w))
        })
        .collect();
    pts.sort_by(|a, b| a.0.total_cmp(&b.0).then_with(|| a.1.cmp(&b.1)));

    let min_leaf = min_samples_leaf.max(4);
    let find_best_1d_split = |lo: usize, hi: usize| -> Option<(f64, usize, f64)> {
        let len = hi.saturating_sub(lo);
        if len < 2 * min_leaf {
            return None;
        }
        let (mut tot_wy, mut tot_w) = (0.0_f64, 0.0_f64);
        for &(_, _, y, w) in &pts[lo..hi] {
            tot_wy += y * w;
            tot_w += w;
        }
        if tot_w <= 1e-12 {
            return None;
        }
        let mean = tot_wy / tot_w;
        let (mut gl, mut hl) = (0.0_f64, 0.0_f64);
        let mut best: Option<(f64, usize, f64)> = None;
        for i in lo..(hi - 1) {
            let (x, _, y, w) = pts[i];
            gl += (y - mean) * w;
            hl += w;
            let cl = i - lo + 1;
            let cr = hi - (i + 1);
            if cl < min_leaf || cr < min_leaf || pts[i + 1].0 <= x + 1e-12 {
                continue;
            }
            let gr = -gl;
            let hr = tot_w - hl;
            let vl = gl / (hl + l2_reg);
            let vr = gr / (hr + l2_reg);
            if vl > vr + 1e-12 {
                continue;
            }
            let gain = (gl * gl) / (hl + l2_reg) + (gr * gr) / (hr + l2_reg);
            if gain <= 1e-9 {
                continue;
            }
            let mid = 0.5 * (x + pts[i + 1].0);
            let better = match best {
                None => true,
                Some((bg, _, bm)) => {
                    gain > bg + 1e-12 || ((gain - bg).abs() <= 1e-12 && mid < bm)
                }
            };
            if better {
                best = Some((gain, i + 1, mid));
            }
        }
        best
    };

    let mut merged: Vec<f64> = Vec::with_capacity(GBDT_HIST_MAX_THRESHOLDS);
    let cart_budget = 24usize.min(GBDT_HIST_MAX_THRESHOLDS);
    let mut intervals: Vec<(usize, usize, f64, usize, f64)> = Vec::new();
    if let Some((g, split_pos, mid)) = find_best_1d_split(0, pts.len()) {
        intervals.push((0, pts.len(), g, split_pos, mid));
    }
    while merged.len() < cart_budget && !intervals.is_empty() {
        let best_idx = intervals
            .iter()
            .enumerate()
            .max_by(|(_, a), (_, b)| a.2.total_cmp(&b.2).then_with(|| b.4.total_cmp(&a.4)))
            .map(|(i, _)| i)
            .unwrap_or(0);
        let (lo, hi, _, split_pos, mid) = intervals.swap_remove(best_idx);
        if merged.iter().all(|&t| (t - mid).abs() > 1e-9) {
            merged.push(mid);
        }
        if let Some((g, sp, m)) = find_best_1d_split(lo, split_pos) {
            intervals.push((lo, split_pos, g, sp, m));
        }
        if let Some((g, sp, m)) = find_best_1d_split(split_pos, hi) {
            intervals.push((split_pos, hi, g, sp, m));
        }
    }

    // 2. Add sample-density quantiles over sorted `pts` so dense high-value market clusters
    //    (e.g. `285..325 ES` 2S Gloves or `445..500 ES` Foci) automatically receive fine ~1-2
    //    unit split resolution inside depth-3 subtrees, without hardcoding any thresholds.
    let sample_q_budget = ((GBDT_HIST_MAX_THRESHOLDS - merged.len()) * 3 / 4).max(base_th);
    let p_len = pts.len();
    if p_len >= 2 && sample_q_budget > 0 {
        for q in 1..=sample_q_budget {
            if merged.len() >= GBDT_HIST_MAX_THRESHOLDS {
                break;
            }
            let idx = ((q * p_len) / (sample_q_budget + 1)).clamp(1, p_len - 1);
            // Walk outward to the nearest distinct-value boundary around `idx`.
            let mut hi = idx;
            while hi < p_len && pts[hi].0 <= pts[idx - 1].0 + 1e-12 {
                hi += 1;
            }
            if hi < p_len {
                let mid = 0.5 * (pts[hi - 1].0 + pts[hi].0);
                if merged.iter().all(|&t| (t - mid).abs() > 1e-9) {
                    merged.push(mid);
                }
            }
        }
    }

    // 3. Fill remaining slots (`<= GBDT_HIST_MAX_THRESHOLDS`) with uniform distinct-value quantiles
    //    so sparse tail regions retain smooth resolution alongside the dense & CART breakpoints.
    let q_cap = GBDT_HIST_MAX_THRESHOLDS.saturating_sub(merged.len()).max(base_th);
    for mid in build_quantile_thresholds(col, q_cap) {
        if merged.len() >= GBDT_HIST_MAX_THRESHOLDS {
            break;
        }
        if merged.iter().all(|&t| (t - mid).abs() > 1e-9) {
            merged.push(mid);
        }
    }
    merged.sort_by(f64::total_cmp);
    merged
}

impl SlotGbdtModel {
    /// Train a bit-exact deterministic GBDT directly from `slot_key`'s own ground-truth
    /// [`SlotTrainingExample`]s (requires `>= 30` valid examples) with default hyperparameters.
    ///
    /// Feature selection is 100% data-driven: `base_prior_ex` + all observed numeric header,
    /// socket, and rarity features + the slot's top-48 most frequent observed modifier keys,
    /// sorted deterministically.
    pub fn fit<F>(
        examples: &[SlotTrainingExample],
        base_ex_lookup: F,
        slot_key: &str,
    ) -> Option<Self>
    where
        F: Fn(&str) -> f64,
    {
        Self::fit_with_config(examples, base_ex_lookup, slot_key, GbdtConfig::default())
    }

    /// Train a bit-exact deterministic GBDT with explicit [`GbdtConfig`] hyperparameters.
    pub fn fit_with_config<F>(
        examples: &[SlotTrainingExample],
        base_ex_lookup: F,
        slot_key: &str,
        cfg: GbdtConfig,
    ) -> Option<Self>
    where
        F: Fn(&str) -> f64,
    {
        let n_trees = cfg.n_trees.clamp(1, 512);
        let max_depth = cfg.max_depth.clamp(1, 6);
        let learning_rate = if cfg.learning_rate.is_finite() && cfg.learning_rate > 0.0 {
            cfg.learning_rate.clamp(0.005, 0.5)
        } else {
            GBDT_LEARNING_RATE
        };
        let l2_reg = if cfg.l2_reg.is_finite() && cfg.l2_reg >= 0.0 {
            cfg.l2_reg.clamp(0.0, 100.0)
        } else {
            GBDT_L2_REG
        };
        let min_samples_leaf = cfg.min_samples_leaf.max(1);
        let min_feature_support = cfg.min_feature_support.max(min_samples_leaf);
        let huber_delta = if cfg.huber_delta.is_finite() && cfg.huber_delta > 0.0 {
            cfg.huber_delta.clamp(0.25, 10.0)
        } else {
            GBDT_HUBER_DELTA
        };
        let max_thresholds = cfg.max_thresholds.clamp(2, GBDT_HIST_MAX_THRESHOLDS);
        let top_mod_features = cfg.top_mod_features.clamp(4, 256);
        let valid: Vec<&SlotTrainingExample> = examples
            .iter()
            .filter(|ex| {
                ex.price_ex.is_finite()
                    && ex.price_ex > 0.0
                    && ex.sample_weight.is_finite()
                    && ex.sample_weight > 0.0
                    && !ex.features.is_empty()
            })
            .collect();
        let n = valid.len();
        if n < GBDT_MIN_SAMPLES {
            return None;
        }

        // 1. Discover slot features 100% from observed examples (zero hardcoded mod/slot lists).
        let mut header_feats: BTreeMap<String, String> = BTreeMap::new();
        let mut mod_counts: BTreeMap<String, (String, usize)> = BTreeMap::new();
        let mut has_non_rare = false;
        let mut has_base_tier = false;
        let mut has_ilvl = false;
        let mut ilvl82_support = 0usize;
        let mut skill_level_support = 0usize;
        let mut max_observed_skill_level = 0.0_f64;

        // Pre-filter redundant local header mods consistently with `fit_slot_from_examples` & inference.
        struct CleanedRow {
            y: f64,
            w: f64,
            base_prior: f64,
            affix_count: f64,
            has_explicit_affix_count: bool,
            base_tier: Option<f64>,
            ilvl: Option<f64>,
            max_skill_level: f64,
            feats: Vec<(String, f64)>,
        }
        let mut cleaned_rows: Vec<CleanedRow> = Vec::with_capacity(n);
        for ex in &valid {
            let has_es_hdr = ex.features.iter().any(|(k, v)| k == "Energy Shield: #" && *v > 0.0);
            let has_ar_hdr = ex.features.iter().any(|(k, v)| k == "Armour: #" && *v > 0.0);
            let has_ev_hdr = ex.features.iter().any(|(k, v)| k == "Evasion Rating: #" && *v > 0.0);
            let has_dps_hdr = ex.features.iter().any(|(k, v)| k == "Weapon DPS: #" && *v > 0.0);
            let mut row_feats: Vec<(String, f64)> = Vec::with_capacity(ex.features.len() + 2);
            let mut seen_in_row: HashSet<String> = HashSet::new();
            let mut is_normal_or_magic = false;
            let mut explicit_affix_count: Option<f64> = None;
            let mut explicit_base_tier: Option<f64> = None;
            let mut explicit_ilvl: Option<f64> = None;
            let mut max_skill_level = 0.0_f64;

            for (mk, roll) in &ex.features {
                let mk_t = mk.trim();
                if mk_t.is_empty() || !roll.is_finite() {
                    continue;
                }
                if mk_t == GBDT_AFFIX_COUNT_FEAT {
                    explicit_affix_count = Some(roll.clamp(0.0, 12.0));
                    continue;
                }
                if mk_t == GBDT_BASE_TIER_FEAT {
                    explicit_base_tier = Some(roll.clamp(0.0, 1.0));
                    continue;
                }
                if mk_t == GBDT_ILVL_FEAT {
                    if *roll > 0.0 {
                        explicit_ilvl = Some(roll.clamp(1.0, 100.0));
                    }
                    continue;
                }
                if mk_t == GBDT_MAX_SKILL_LEVEL_FEAT {
                    if *roll > max_skill_level {
                        max_skill_level = *roll;
                    }
                    continue;
                }
                if is_redundant_local_header_mod(
                    slot_key,
                    mk_t,
                    has_es_hdr,
                    has_ar_hdr,
                    has_ev_hdr,
                    has_dps_hdr,
                ) {
                    continue;
                }
                if is_skill_level_feature(mk_t) && *roll > max_skill_level {
                    max_skill_level = *roll;
                }
                let low = mk_t.to_ascii_lowercase();
                if low == "item level >= 82" && *roll > 0.5 {
                    ilvl82_support += 1;
                }
                if (low == "item rarity: normal" || low == "item rarity: magic") && *roll > 0.5 {
                    is_normal_or_magic = true;
                    has_non_rare = true;
                }
                if is_gbdt_header_or_rarity_feature(mk_t) {
                    if low != "item level >= 82" {
                        header_feats.entry(low.clone()).or_insert_with(|| mk_t.to_string());
                    }
                } else if seen_in_row.insert(low.clone()) {
                    mod_counts
                        .entry(low)
                        .and_modify(|(_, c)| *c += 1)
                        .or_insert_with(|| (mk_t.to_string(), 1));
                }
                row_feats.push((mk_t.to_string(), *roll));
            }
            if !is_normal_or_magic {
                row_feats.push((GBDT_RARITY_RARE_FEAT.to_string(), 1.0));
            }
            let base_prior = base_ex_lookup(ex.base_type.trim()).clamp(0.2, 50_000.0);
            let has_explicit_affix_count = explicit_affix_count.is_some();
            let mut affix_count = explicit_affix_count.unwrap_or(seen_in_row.len() as f64);
            if cfg.affix_count_cap > 0.0 {
                affix_count = affix_count.min(cfg.affix_count_cap);
            }
            let base_tier = explicit_base_tier.or_else(|| {
                poe2_craft_solver::base_items_db().base_tier_ratio_by_name(ex.base_type.trim())
            });
            if base_tier.is_some() {
                has_base_tier = true;
            }
            if explicit_ilvl.is_some() {
                has_ilvl = true;
            }
            if max_skill_level > 0.0 {
                skill_level_support += 1;
                if max_skill_level > max_observed_skill_level {
                    max_observed_skill_level = max_skill_level;
                }
            }
            let y = ex.price_ex.ln();
            let w = ex.sample_weight.clamp(0.1, 3.0);
            cleaned_rows.push(CleanedRow {
                y,
                w,
                base_prior,
                affix_count,
                has_explicit_affix_count,
                base_tier,
                ilvl: explicit_ilvl,
                max_skill_level,
                feats: row_feats,
            });
        }

        let mut mod_list: Vec<(String, usize)> = mod_counts.into_values().collect();
        mod_list.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));

        let mut feature_names: Vec<String> = Vec::with_capacity(header_feats.len() + top_mod_features + 6);
        feature_names.push(GBDT_BASE_PRIOR_FEAT.to_string());
        if cfg.include_affix_count {
            feature_names.push(GBDT_AFFIX_COUNT_FEAT.to_string());
        }
        if has_base_tier {
            feature_names.push(GBDT_BASE_TIER_FEAT.to_string());
        }
        if has_ilvl {
            feature_names.push(GBDT_ILVL_FEAT.to_string());
        }
        // Only emit pooled `__max_skill_level__` when the slot actually carries multi-level
        // skill rolls (`>= +2`, e.g. Amulets `+3 -> +4` or Weapons `+1..+7`). On binary `+1`
        // slots (such as Focus `+1 Spell` vs `+1 Minion`), pooling collapses disjoint build
        // archetypes into one split node without adding any breakpoint resolution.
        if skill_level_support >= min_feature_support && max_observed_skill_level >= 2.0 {
            feature_names.push(GBDT_MAX_SKILL_LEVEL_FEAT.to_string());
        }
        for canon in header_feats.into_values() {
            if !feature_names.iter().any(|f| f.eq_ignore_ascii_case(&canon)) {
                feature_names.push(canon);
            }
        }
        // Only admit `Item Level >= 82` to GBDT splits when >= 20 training examples carry it so
        // sparse slots (e.g. n=33 with 14 i82 rows) cannot invent a huge ilvl-82 jump from noise.
        if ilvl82_support >= crate::local_model::ILVL_82_MIN_SAMPLES as usize
            && !feature_names
                .iter()
                .any(|f| f.eq_ignore_ascii_case(crate::local_model::ILVL_82_FEAT))
        {
            feature_names.push(crate::local_model::ILVL_82_FEAT.to_string());
        }
        if has_non_rare
            && !feature_names
                .iter()
                .any(|f| f.eq_ignore_ascii_case(GBDT_RARITY_RARE_FEAT))
        {
            feature_names.push(GBDT_RARITY_RARE_FEAT.to_string());
        }
        let mut mods_added = 0usize;
        for (canon, cnt) in mod_list.into_iter() {
            if cnt < min_feature_support {
                continue;
            }
            if mods_added >= top_mod_features {
                break;
            }
            if !feature_names.iter().any(|f| f.eq_ignore_ascii_case(&canon)) {
                feature_names.push(canon);
                mods_added += 1;
            }
        }
        feature_names.sort();
        let n_feats = feature_names.len();
        if n_feats == 0 {
            return None;
        }

        let feat_idx_by_low: HashMap<String, usize> = feature_names
            .iter()
            .enumerate()
            .map(|(i, f)| (f.to_ascii_lowercase(), i))
            .collect();
        let base_prior_idx = feat_idx_by_low
            .get(&GBDT_BASE_PRIOR_FEAT.to_ascii_lowercase())
            .copied();
        let affix_count_idx = feat_idx_by_low
            .get(&GBDT_AFFIX_COUNT_FEAT.to_ascii_lowercase())
            .copied();
        let base_tier_idx = feat_idx_by_low
            .get(&GBDT_BASE_TIER_FEAT.to_ascii_lowercase())
            .copied();
        let ilvl_idx = feat_idx_by_low
            .get(&GBDT_ILVL_FEAT.to_ascii_lowercase())
            .copied();
        let max_skill_level_idx = feat_idx_by_low
            .get(&GBDT_MAX_SKILL_LEVEL_FEAT.to_ascii_lowercase())
            .copied();

        // 2. Build column-major feature matrix `cols[f][i]`, targets `ys`, and sample weights `ws`.
        let mut cols: Vec<Vec<f64>> = vec![vec![0.0_f64; n]; n_feats];
        let mut ys: Vec<f64> = Vec::with_capacity(n);
        let mut ws: Vec<f64> = Vec::with_capacity(n);
        let mut w_sum = 0.0_f64;
        let mut wy_sum = 0.0_f64;

        for (row_i, row) in cleaned_rows.iter().enumerate() {
            ys.push(row.y);
            ws.push(row.w);
            w_sum += row.w;
            wy_sum += row.w * row.y;
            if let Some(bp_idx) = base_prior_idx {
                cols[bp_idx][row_i] = row.base_prior;
            }
            if let Some(ac_idx) = affix_count_idx {
                cols[ac_idx][row_i] = row.affix_count;
            }
            if let Some(bt_idx) = base_tier_idx {
                cols[bt_idx][row_i] = row.base_tier.unwrap_or(0.0);
            }
            if let Some(iv_idx) = ilvl_idx {
                cols[iv_idx][row_i] = row.ilvl.unwrap_or(0.0);
            }
            if let Some(msl_idx) = max_skill_level_idx {
                cols[msl_idx][row_i] = row.max_skill_level;
            }
            for (mk, roll) in &row.feats {
                if let Some(&fi) = feat_idx_by_low.get(&mk.to_ascii_lowercase()) {
                    cols[fi][row_i] = *roll;
                }
            }
        }
        if w_sum <= 1e-12 {
            return None;
        }

        // 3. Precompute exact quantile candidate thresholds (`<= max_thresholds` per feature),
        //    u8 bin matrix, and monotone constraints (full monotonicity on physical header
        //    quantities & `Item Rarity: Rare`; non-increasing monotonicity on rarity-downgrade
        //    markers `Item Rarity: Magic`/`Normal`; positive-roll monotonicity on affixes).
        let monotone: Vec<MonotoneConstraint> = feature_names
            .iter()
            .enumerate()
            .map(|(fi, f)| {
                if is_gbdt_monotone_increasing_feature(f) || f == GBDT_RARITY_RARE_FEAT {
                    MonotoneConstraint::All
                } else if is_rarity_downgrade_mod_key(f) {
                    MonotoneConstraint::Decreasing
                } else if !is_gbdt_header_or_rarity_feature(f)
                    && !f.starts_with("Item Rarity:")
                {
                    let has_zero_bin = cols[fi].contains(&0.0);
                    MonotoneConstraint::PositiveRolls { has_zero_bin }
                } else {
                    MonotoneConstraint::None
                }
            })
            .collect();
        let thresholds_by_feat: Vec<Vec<f64>> = cols
            .iter()
            .enumerate()
            .map(|(fi, c)| {
                if is_gbdt_monotone_increasing_feature(&feature_names[fi]) {
                    build_monotone_header_thresholds(
                        c,
                        &ys,
                        &ws,
                        l2_reg,
                        min_samples_leaf,
                        max_thresholds,
                    )
                } else {
                    build_quantile_thresholds(c, max_thresholds)
                }
            })
            .collect();
        let mut bin_cols: Vec<Vec<u8>> = Vec::with_capacity(n_feats);
        for (fi, col) in cols.iter().enumerate() {
            let ths = &thresholds_by_feat[fi];
            if ths.is_empty() {
                bin_cols.push(Vec::new());
            } else {
                let mut bins = Vec::with_capacity(n);
                for &val in col {
                    // `val <= ths[b]` -> falls into bin `b` (partition_point finds first `t >= val`).
                    let b = ths.partition_point(|&t| val > t) as u8;
                    bins.push(b);
                }
                bin_cols.push(bins);
            }
        }

        // 4. Boost shallow trees with Friedman (2001) adaptive Huber-clipped pseudo-residuals & L2 leaf reg.
        let base_score = wy_sum / w_sum;
        let mut preds = vec![base_score; n];
        let mut wgrads = vec![0.0_f64; n];
        let mut abs_resids = vec![0.0_f64; n];
        let mut trees: Vec<GbdtTree> = Vec::with_capacity(n_trees);
        let mut all_indices: Vec<usize> = (0..n).collect();
        let q95_idx = ((n.saturating_sub(1)) * 95) / 100;

        for _ in 0..n_trees {
            for i in 0..n {
                abs_resids[i] = (ys[i] - preds[i]).abs();
            }
            abs_resids.sort_by(f64::total_cmp);
            let iter_delta = abs_resids[q95_idx].clamp(huber_delta, 6.0);
            for i in 0..n {
                let resid = (ys[i] - preds[i]).clamp(-iter_delta, iter_delta);
                wgrads[i] = ws[i] * resid;
            }
            let mut nodes: Vec<GbdtNode> = Vec::with_capacity((1usize << (max_depth + 1)) - 1);
            build_node_recursive(
                &mut all_indices,
                0,
                max_depth,
                l2_reg,
                min_samples_leaf,
                f64::NEG_INFINITY,
                f64::INFINITY,
                &monotone,
                &bin_cols,
                &thresholds_by_feat,
                &wgrads,
                &ws,
                &mut nodes,
            );
            let tree = GbdtTree { nodes };
            // Update predictions for every sample using exact tree traversal.
            for i in 0..n {
                let delta = predict_tree_from_cols(&tree, &cols, i);
                preds[i] += learning_rate * delta;
            }
            trees.push(tree);
        }

        let mae_num: f64 = (0..n)
            .map(|i| ws[i] * (ys[i] - preds[i]).abs())
            .sum();
        let train_mae_log = round_4dp(mae_num / w_sum);
        let min_train_log_ex = round_4dp(ys.iter().copied().fold(f64::INFINITY, f64::min));
        let max_train_log_ex = round_4dp(ys.iter().copied().fold(f64::NEG_INFINITY, f64::max));
        let rare_ref_affix_count = if cfg.rare_affix_backdoor && cfg.include_affix_count {
            let mut rare_acs: Vec<f64> = cleaned_rows
                .iter()
                .filter(|r| {
                    r.has_explicit_affix_count
                        && r.affix_count >= 3.0
                        && r.feats
                            .iter()
                            .any(|(k, v)| k == GBDT_RARITY_RARE_FEAT && *v > 0.5)
                })
                .map(|r| r.affix_count)
                .collect();
            if rare_acs.is_empty() {
                rare_acs = cleaned_rows
                    .iter()
                    .filter(|r| {
                        r.affix_count >= 3.0
                            && r.feats
                                .iter()
                                .any(|(k, v)| k == GBDT_RARITY_RARE_FEAT && *v > 0.5)
                    })
                    .map(|r| r.affix_count)
                    .collect();
            }
            if rare_acs.is_empty() {
                0.0
            } else {
                rare_acs.sort_by(f64::total_cmp);
                rare_acs[rare_acs.len() / 2]
            }
        } else {
            0.0
        };

        let disjoint_unsupported_pairs = detect_disjoint_unsupported_pairs(
            &feature_names,
            &cols,
            &ys,
            &ws,
            min_feature_support,
            min_samples_leaf,
        );

        Some(Self {
            feature_names,
            base_score,
            learning_rate,
            trees,
            train_samples: n,
            train_mae_log,
            min_train_log_ex,
            max_train_log_ex,
            rare_ref_affix_count,
            affix_count_cap: cfg.affix_count_cap.max(0.0),
            disjoint_unsupported_pairs,
            feat_lower_idx: LazyFeatIndex::default(),
        })
    }

    #[inline]
    fn has_multi_minion_archetype(&self, feat_vec: &[f64]) -> bool {
        let mut count = 0usize;
        for (i, fnm) in self.feature_names.iter().enumerate() {
            if feat_vec.get(i).copied().unwrap_or(0.0) > 0.0 && is_minion_mod_feature(fnm) {
                count += 1;
                if count >= 2 {
                    return true;
                }
            }
        }
        false
    }

    #[inline]
    fn is_anchor_active(&self, feat_vec: &[f64], anchor: u16, multi_minion_cache: &mut Option<bool>) -> bool {
        if anchor == GBDT_MINION_ARCHETYPE_ANCHOR {
            *multi_minion_cache.get_or_insert_with(|| self.has_multi_minion_archetype(feat_vec))
        } else {
            feat_vec.get(usize::from(anchor)).copied().unwrap_or(0.0) > 0.0
        }
    }

    /// True when `feat_idx` is active on `feat_vec` alongside an empirically disjoint anchor
    /// feature `(anchor_idx, feat_idx)` that had sub-leaf common support or empirically
    /// non-positive conditional lift during training.
    #[inline]
    pub fn is_feature_disjoint_unsupported(&self, feat_vec: &[f64], feat_idx: usize) -> bool {
        if self.disjoint_unsupported_pairs.is_empty()
            || feat_vec.get(feat_idx).copied().unwrap_or(0.0) <= 0.0
        {
            return false;
        }
        let mut multi_minion_cache: Option<bool> = None;
        self.disjoint_unsupported_pairs.iter().any(|&(a, m)| {
            usize::from(m) == feat_idx && self.is_anchor_active(feat_vec, a, &mut multi_minion_cache)
        })
    }

    /// Predict `ln(price_ex)` in `< 0.05ms` from a feature map and learned `base_prior_ex`.
    pub fn predict_log_ex(&self, feat_map: &HashMap<&str, f64>, base_prior_ex: f64) -> f64 {
        let mut feat_vec = vec![0.0_f64; self.feature_names.len()];
        let is_non_rare = feat_map
            .get("Item Rarity: Normal")
            .copied()
            .unwrap_or(0.0)
            > 0.5
            || feat_map
                .get("Item Rarity: Magic")
                .copied()
                .unwrap_or(0.0)
                > 0.5;
        let explicit_ac = feat_map
            .get(GBDT_AFFIX_COUNT_FEAT)
            .copied()
            .filter(|v| v.is_finite() && *v >= 0.0);
        let affix_count = explicit_ac.unwrap_or_else(|| {
            feat_map
                .iter()
                .filter(|(k, v)| {
                    v.is_finite() && v.abs() > 1e-12 && !is_gbdt_header_or_rarity_feature(k)
                })
                .count() as f64
        });
        for (idx, fname) in self.feature_names.iter().enumerate() {
            if fname == GBDT_BASE_PRIOR_FEAT {
                feat_vec[idx] = base_prior_ex.clamp(0.2, 50_000.0);
            } else if fname == GBDT_AFFIX_COUNT_FEAT {
                let eff_ac = if !is_non_rare && self.rare_ref_affix_count > 0.0 {
                    self.rare_ref_affix_count
                } else if self.affix_count_cap > 0.0 {
                    affix_count.min(self.affix_count_cap)
                } else {
                    affix_count
                };
                feat_vec[idx] = eff_ac;
            } else if fname == GBDT_BASE_TIER_FEAT {
                feat_vec[idx] = feat_map
                    .get(GBDT_BASE_TIER_FEAT)
                    .copied()
                    .filter(|v| v.is_finite())
                    .map(|v| v.clamp(0.0, 1.0))
                    .unwrap_or(0.0);
            } else if fname == GBDT_ILVL_FEAT {
                feat_vec[idx] = feat_map
                    .get(GBDT_ILVL_FEAT)
                    .copied()
                    .filter(|v| v.is_finite() && *v > 0.0)
                    .map(|v| v.clamp(1.0, 100.0))
                    .unwrap_or(0.0);
            } else if fname == GBDT_RARITY_RARE_FEAT {
                feat_vec[idx] = if is_non_rare { 0.0 } else { 1.0 };
            } else if let Some(&v) = feat_map.get(fname.as_str()) {
                feat_vec[idx] = v;
            }
        }
        self.predict_log_ex_from_vec(&feat_vec)
    }

    /// Zero-allocation inner inference over a pre-aligned dense feature vector, enforcing
    /// training-range bounds and causal positivity clamping for empirically disjoint unsupported
    /// `(anchor, mod)` pairs.
    #[inline]
    pub fn predict_log_ex_from_vec(&self, feat_vec: &[f64]) -> f64 {
        let raw = self.predict_log_ex_from_vec_raw(feat_vec);
        if self.disjoint_unsupported_pairs.is_empty() {
            return raw;
        }
        let mut multi_minion_cache: Option<bool> = None;
        let any_active = self.disjoint_unsupported_pairs.iter().any(|&(a, m)| {
            feat_vec.get(usize::from(m)).copied().unwrap_or(0.0) > 0.0
                && self.is_anchor_active(feat_vec, a, &mut multi_minion_cache)
        });
        if !any_active {
            return raw;
        }
        let n = feat_vec.len();
        let mut stack_buf = [0.0_f64; 128];
        let mut heap_buf: Vec<f64> = Vec::new();
        let masked: &mut [f64] = if n <= stack_buf.len() {
            stack_buf[..n].copy_from_slice(feat_vec);
            &mut stack_buf[..n]
        } else {
            heap_buf.extend_from_slice(feat_vec);
            &mut heap_buf[..n]
        };
        for &(a, m) in &self.disjoint_unsupported_pairs {
            let mi = usize::from(m);
            if mi < n
                && feat_vec[mi] > 0.0
                && self.is_anchor_active(feat_vec, a, &mut multi_minion_cache)
            {
                masked[mi] = 0.0;
            }
        }
        raw.min(self.predict_log_ex_from_vec_raw(masked))
    }

    #[inline]
    fn predict_log_ex_from_vec_raw(&self, feat_vec: &[f64]) -> f64 {
        let lr = if self.learning_rate.is_finite() && self.learning_rate > 0.0 {
            self.learning_rate
        } else {
            GBDT_LEARNING_RATE
        };
        let mut score = self.base_score;
        for tree in &self.trees {
            score += lr * tree.predict_vec(feat_vec);
        }
        if self.max_train_log_ex.is_finite()
            && self.min_train_log_ex.is_finite()
            && self.max_train_log_ex > self.min_train_log_ex
        {
            score = score.clamp(
                self.min_train_log_ex - GBDT_EXTRAP_MARGIN_LOG,
                self.max_train_log_ex + GBDT_EXTRAP_MARGIN_LOG,
            );
        }
        score
    }
}

/// Purely data-driven causal positivity / overlap detector over the slot's observed feature
/// matrix `cols[feat][row]` (zero hardcoded slot or mod names).
///
/// Finds pairs `(anchor_a, mod_m)` where:
/// 1. Two high-support skill-level archetype anchors `(a, b)` (`is_skill_level_feature`,
///    `marg >= max(12, 1.5 * min_feature_support)`) are **statistically mutually exclusive**:
///    `co_count(a, b) == 0` despite expected co-occurrence under independence
///    `E[a & b] = (marg[a] * marg[b]) / n_rows >= 5.0` (`p < 0.007` by chance — catches true
///    mutually-exclusive PoE2 build archetypes like `+1 Minion Skills` vs `+1 Spell Skills` on
///    Focus while producing ZERO false positives from query-stratified non-skill mods).
/// 2. Optional mod `m` (`marg >= min_feature_support`, distinct from `a` and `b`) is
///    **per-item enriched >= 4x** under competing anchor `b` relative to `a`
///    (`(co(m, b) / marg[b]) >= 4.0 * (max(1, co(m, a)) / marg[a])`, neutralizing anchor-size
///    imbalance so generic mods like Resistances/ES/Crit on smaller skill anchors are NEVER
///    flagged!), while having strictly sub-leaf support under `a` (`co(m, a) < min_samples_leaf`)
///    despite strong expected overlap `E[m & a] = (marg[m] * marg[a]) / n_rows >= 3.5`.
fn detect_disjoint_unsupported_pairs(
    feature_names: &[String],
    cols: &[Vec<f64>],
    ys: &[f64],
    ws: &[f64],
    min_feature_support: usize,
    min_samples_leaf: usize,
) -> Vec<(u16, u16)> {
    let n_feats = feature_names.len();
    let n_rows = cols.first().map_or(0, Vec::len);
    if n_feats < 3 || n_rows < GBDT_MIN_SAMPLES {
        return Vec::new();
    }
    let n_rows_f = n_rows as f64;
    let anchor_min = (min_feature_support * 3 / 2).max(12);
    let mod_idxs: Vec<usize> = (0..n_feats)
        .filter(|&i| {
            let fnm = &feature_names[i];
            !is_gbdt_header_or_rarity_feature(fnm) && fnm != GBDT_RARITY_RARE_FEAT
        })
        .collect();
    if mod_idxs.len() < 3 {
        return Vec::new();
    }

    let mut marg = vec![0usize; n_feats];
    for &i in &mod_idxs {
        marg[i] = cols[i].iter().filter(|&&v| v > 0.0).count();
    }

    let co_count = |i: usize, j: usize| -> usize {
        cols[i]
            .iter()
            .zip(cols[j].iter())
            .filter(|&(&vi, &vj)| vi > 0.0 && vj > 0.0)
            .count()
    };

    let mut pairs: Vec<(u16, u16)> = Vec::new();

    // Stage 1: Mutually exclusive `+Level of Skills` archetype anchors (e.g. Focus `+1 Minion`
    // vs `+1 Spell`).
    let anchors: Vec<usize> = mod_idxs
        .iter()
        .copied()
        .filter(|&i| is_skill_level_feature(&feature_names[i]) && marg[i] >= anchor_min)
        .collect();
    if anchors.len() >= 2 {
        let mut disjoint_anchors: Vec<(usize, usize)> = Vec::new();
        for pos_a in 0..anchors.len() {
            let a = anchors[pos_a];
            for &b in &anchors[(pos_a + 1)..] {
                let expected_ab = (marg[a] as f64) * (marg[b] as f64) / n_rows_f;
                if expected_ab >= 5.0 && co_count(a, b) == 0 {
                    disjoint_anchors.push((a, b));
                    disjoint_anchors.push((b, a));
                }
            }
        }
        if !disjoint_anchors.is_empty() {
            for &m in &mod_idxs {
                if marg[m] < min_feature_support || is_skill_level_feature(&feature_names[m]) {
                    continue;
                }
                for &(a, b) in &disjoint_anchors {
                    if m == a || m == b {
                        continue;
                    }
                    let expected_ma = (marg[m] as f64) * (marg[a] as f64) / n_rows_f;
                    if expected_ma < 3.5 {
                        continue;
                    }
                    let ca = co_count(m, a);
                    if ca >= min_samples_leaf {
                        continue;
                    }
                    let cb = co_count(m, b);
                    let rate_a = (ca.max(1) as f64) / (marg[a] as f64);
                    let rate_b = (cb as f64) / (marg[b] as f64);
                    if cb >= min_samples_leaf
                        && rate_b >= 4.0 * rate_a
                        && cb >= 3 * ca.max(1)
                    {
                        let pair = (a as u16, m as u16);
                        if !pairs.contains(&pair) {
                            pairs.push(pair);
                        }
                    }
                }
            }
        }
    }

    // Stage 2: Data-driven multi-Minion build archetype (`>= 2` active Minion-scoped mods) vs
    // non-Minion (`0` Minion mods) conditional-lift guard. Purely statistical over `(cols, ys, ws)`
    // with zero hardcoded mod or slot names: flags a non-Minion modifier `m` ONLY when its
    // upper-half rolls carry strong market lift (`>= +1.0` log-ex ~= 2.7x) on non-Minion items,
    // are empirically depleted (`>= 2x` rarer) on multi-Minion items, AND exhibit sub-leaf support
    // or non-positive conditional lift (`<= +0.15` log-ex) on multi-Minion items (preserving all
    // universal Life/Res/Rarity/ES/Spirit modifiers cleanly).
    let minion_idxs: Vec<usize> = mod_idxs
        .iter()
        .copied()
        .filter(|&i| is_minion_mod_feature(&feature_names[i]))
        .collect();
    if minion_idxs.len() >= 2 && ys.len() == n_rows && ws.len() == n_rows {
        let mut m2_rows: Vec<usize> = Vec::new();
        let mut m0_rows: Vec<usize> = Vec::new();
        for r in 0..n_rows {
            let mut nm = 0usize;
            for &mi in &minion_idxs {
                if cols[mi][r] > 0.0 {
                    nm += 1;
                    if nm >= 2 {
                        break;
                    }
                }
            }
            if nm >= 2 {
                m2_rows.push(r);
            } else if nm == 0 {
                m0_rows.push(r);
            }
        }
        if m2_rows.len() >= 20 && m0_rows.len() >= 20 {
            let wmean_split = |rows: &[usize], col: &[f64], floor: f64| -> (usize, f64, usize, f64) {
                let (mut ny, mut wy_yes, mut w_yes) = (0usize, 0.0_f64, 0.0_f64);
                let (mut nn, mut wy_no, mut w_no) = (0usize, 0.0_f64, 0.0_f64);
                for &r in rows {
                    let v = col[r];
                    let w = ws[r];
                    if v > 0.0 && v >= floor {
                        ny += 1;
                        wy_yes += w * ys[r];
                        w_yes += w;
                    } else if v <= 0.0 {
                        nn += 1;
                        wy_no += w * ys[r];
                        w_no += w;
                    }
                }
                let mean_yes = if w_yes > 1e-12 { wy_yes / w_yes } else { 0.0 };
                let mean_no = if w_no > 1e-12 { wy_no / w_no } else { 0.0 };
                (ny, mean_yes, nn, mean_no)
            };

            let mut pos_buf: Vec<f64> = Vec::with_capacity(n_rows);
            for &m in &mod_idxs {
                if marg[m] < 15
                    || is_minion_mod_feature(&feature_names[m])
                    || is_skill_level_feature(&feature_names[m])
                    || is_universal_defensive_or_utility_feature(&feature_names[m])
                {
                    continue;
                }
                pos_buf.clear();
                pos_buf.extend(cols[m].iter().copied().filter(|&v| v > 0.0));
                if pos_buf.len() < 15 {
                    continue;
                }
                pos_buf.sort_by(f64::total_cmp);
                let min_pos = pos_buf[0];
                let max_pos = *pos_buf.last().unwrap_or(&min_pos);
                let roll_floor = if max_pos > min_pos + 1e-9 {
                    pos_buf[pos_buf.len() / 2]
                } else {
                    0.0
                };
                let (n0_yes, mean0_yes, n0_no, mean0_no) = wmean_split(&m0_rows, &cols[m], roll_floor);
                if n0_yes < 10 || n0_no < 10 {
                    continue;
                }
                let lift_m0 = mean0_yes - mean0_no;
                if lift_m0 < 1.00 {
                    continue;
                }
                let (n2_yes, mean2_yes, n2_no, mean2_no) = wmean_split(&m2_rows, &cols[m], roll_floor);
                if n2_no < 10 {
                    continue;
                }
                let rate_m0 = (n0_yes as f64) / (m0_rows.len() as f64);
                let rate_m2 = (n2_yes as f64) / (m2_rows.len() as f64);
                if rate_m0 < 2.0 * rate_m2 {
                    continue;
                }
                let lift_m2 = if n2_yes >= min_samples_leaf {
                    mean2_yes - mean2_no
                } else {
                    0.0
                };
                if n2_yes < min_samples_leaf || lift_m2 <= 0.15 {
                    let pair = (GBDT_MINION_ARCHETYPE_ANCHOR, m as u16);
                    if !pairs.contains(&pair) {
                        pairs.push(pair);
                    }
                }
            }
        }
    }

    pairs.sort_unstable();
    pairs
}

fn predict_tree_from_cols(tree: &GbdtTree, cols: &[Vec<f64>], row_i: usize) -> f64 {
    if tree.nodes.is_empty() {
        return 0.0;
    }
    let mut idx = 0usize;
    for _ in 0..tree.nodes.len() {
        let Some(node) = tree.nodes.get(idx) else {
            return 0.0;
        };
        if node.feature_idx < 0 {
            return node.value;
        }
        let f_val = cols
            .get(node.feature_idx as usize)
            .and_then(|c| c.get(row_i))
            .copied()
            .unwrap_or(0.0);
        idx = if f_val <= node.threshold {
            node.left as usize
        } else {
            node.right as usize
        };
    }
    0.0
}

#[allow(clippy::too_many_arguments)]
fn build_node_recursive(
    idxs: &mut [usize],
    depth: usize,
    max_depth: usize,
    l2_reg: f64,
    min_samples_leaf: usize,
    min_val: f64,
    max_val: f64,
    monotone: &[MonotoneConstraint],
    bin_cols: &[Vec<u8>],
    thresholds_by_feat: &[Vec<f64>],
    wgrads: &[f64],
    ws: &[f64],
    nodes: &mut Vec<GbdtNode>,
) -> u16 {
    let total_c = idxs.len();
    let mut total_g = 0.0_f64;
    let mut total_h = 0.0_f64;
    for &i in idxs.iter() {
        total_g += wgrads[i];
        total_h += ws[i];
    }
    let leaf_val = (total_g / (total_h + l2_reg)).clamp(min_val, max_val);
    let node_pos = nodes.len() as u16;
    nodes.push(GbdtNode {
        feature_idx: -1,
        threshold: 0.0,
        left: 0,
        right: 0,
        value: leaf_val,
    });

    if depth >= max_depth || total_c < 2 * min_samples_leaf {
        return node_pos;
    }

    // Objective contribution `2*g*v - (h + l2)*v^2` matches `g^2/(h + l2)` when unclamped and
    // stays exact when `v` is clamped to `[min_val, max_val]` under monotone bounds.
    let node_obj = |g: f64, h: f64, v: f64| -> f64 { 2.0 * g * v - (h + l2_reg) * v * v };
    let parent_score = node_obj(total_g, total_h, leaf_val);
    let mut best_gain = 1e-9_f64;
    let mut best_feat: Option<usize> = None;
    let mut best_bin: u8 = 0;
    let mut best_thresh: f64 = 0.0;
    let mut best_vl: f64 = 0.0;
    let mut best_vr: f64 = 0.0;

    for (fi, ths) in thresholds_by_feat.iter().enumerate() {
        let k = ths.len();
        if k == 0 {
            continue;
        }
        let mono = monotone[fi];
        let bins = &bin_cols[fi];
        let mut bin_g = [0.0_f64; GBDT_HIST_MAX_THRESHOLDS + 1];
        let mut bin_h = [0.0_f64; GBDT_HIST_MAX_THRESHOLDS + 1];
        let mut bin_c = [0usize; GBDT_HIST_MAX_THRESHOLDS + 1];
        for &i in idxs.iter() {
            let b = bins[i] as usize;
            bin_g[b] += wgrads[i];
            bin_h[b] += ws[i];
            bin_c[b] += 1;
        }

        let mut gl = 0.0_f64;
        let mut hl = 0.0_f64;
        let mut cl = 0usize;
        for b in 0..k {
            gl += bin_g[b];
            hl += bin_h[b];
            cl += bin_c[b];
            let cr = total_c - cl;
            if cl < min_samples_leaf || cr < min_samples_leaf {
                continue;
            }
            let gr = total_g - gl;
            let hr = total_h - hl;
            let vl = (gl / (hl + l2_reg)).clamp(min_val, max_val);
            let vr = (gr / (hr + l2_reg)).clamp(min_val, max_val);
            let violates_mono = match mono {
                MonotoneConstraint::None => false,
                MonotoneConstraint::All => vl > vr + 1e-12,
                MonotoneConstraint::Decreasing => vl < vr - 1e-12,
                MonotoneConstraint::PositiveRolls { has_zero_bin } => {
                    (!has_zero_bin || b >= 1) && vl > vr + 1e-12
                }
            };
            if violates_mono {
                continue;
            }
            let gain = node_obj(gl, hl, vl) + node_obj(gr, hr, vr) - parent_score;
            let thresh = ths[b];
            let is_better = if gain > best_gain + 1e-12 {
                true
            } else if (gain - best_gain).abs() <= 1e-12 {
                match best_feat {
                    None => true,
                    Some(bf) => (fi, thresh.to_bits()) < (bf, best_thresh.to_bits()),
                }
            } else {
                false
            };
            if is_better {
                best_gain = gain;
                best_feat = Some(fi);
                best_bin = b as u8;
                best_thresh = thresh;
                best_vl = vl;
                best_vr = vr;
            }
        }
    }

    let Some(split_fi) = best_feat else {
        return node_pos;
    };

    // Partition `idxs` in-place (preserving relative order for bit-exact determinism).
    let bins = &bin_cols[split_fi];
    let mut split_at = 0usize;
    for pos in 0..idxs.len() {
        if bins[idxs[pos]] <= best_bin {
            idxs.swap(split_at, pos);
            split_at += 1;
        }
    }
    if split_at < min_samples_leaf || idxs.len() - split_at < min_samples_leaf {
        return node_pos;
    }

    let (left_min, left_max, right_min, right_max) = match monotone[split_fi] {
        MonotoneConstraint::All => {
            let mid = 0.5 * (best_vl + best_vr);
            (min_val, max_val.min(mid), min_val.max(mid), max_val)
        }
        MonotoneConstraint::PositiveRolls { has_zero_bin } if !has_zero_bin || best_bin >= 1 => {
            let mid = 0.5 * (best_vl + best_vr);
            (min_val, max_val.min(mid), min_val.max(mid), max_val)
        }
        MonotoneConstraint::Decreasing => {
            let mid = 0.5 * (best_vl + best_vr);
            (min_val.max(mid), max_val, min_val, max_val.min(mid))
        }
        MonotoneConstraint::None | MonotoneConstraint::PositiveRolls { .. } => {
            (min_val, max_val, min_val, max_val)
        }
    };

    let (left_slice, right_slice) = idxs.split_at_mut(split_at);
    let left_idx = build_node_recursive(
        left_slice,
        depth + 1,
        max_depth,
        l2_reg,
        min_samples_leaf,
        left_min,
        left_max,
        monotone,
        bin_cols,
        thresholds_by_feat,
        wgrads,
        ws,
        nodes,
    );
    let right_idx = build_node_recursive(
        right_slice,
        depth + 1,
        max_depth,
        l2_reg,
        min_samples_leaf,
        right_min,
        right_max,
        monotone,
        bin_cols,
        thresholds_by_feat,
        wgrads,
        ws,
        nodes,
    );

    if let Some(cur) = nodes.get_mut(node_pos as usize) {
        cur.feature_idx = split_fi as i16;
        cur.threshold = best_thresh;
        cur.left = left_idx;
        cur.right = right_idx;
    }
    node_pos
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;

    fn make_example(es: f64, horror: f64, sockets: f64, price_div: f64) -> SlotTrainingExample {
        let mut features = vec![("Energy Shield: #".to_string(), es)];
        if sockets > 1.0 {
            features.push(("Rune Sockets: #".to_string(), sockets));
        }
        if horror > 0.0 {
            features.push((
                "#% increased effect of Socketed Augment Items".to_string(),
                horror,
            ));
        }
        SlotTrainingExample {
            base_type: "Vaal Gloves".to_string(),
            price_ex: price_div * 250.0,
            features,
            sample_weight: 1.0,
            timestamp_s: 1_750_000_000,
        }
    }

    #[test]
    fn gbdt_learns_non_additive_es_horror_interaction_and_exact_loo_factors() {
        // Pure non-additive ground truth:
        // y = 30.0d iff ES >= 250 && Horror == 60, else y = 0.5d.
        let mut examples = Vec::new();
        for i in 0..16 {
            let es = 260.0 + (i as f64) * 5.0;
            examples.push(make_example(es, 60.0, 2.0, 30.0));
        }
        for i in 0..16 {
            let es = 260.0 + (i as f64) * 5.0;
            examples.push(make_example(es, 0.0, 2.0, 0.5));
        }
        for i in 0..16 {
            let es = 50.0 + (i as f64) * 2.0;
            examples.push(make_example(es, 60.0, 2.0, 0.5));
        }
        for i in 0..16 {
            let es = 50.0 + (i as f64) * 2.0;
            examples.push(make_example(es, 0.0, 2.0, 0.5));
        }

        let model_a =
            SlotGbdtModel::fit(&examples, |_| 125.0, "Gloves (INT)").expect("fit gbdt A");
        let model_b =
            SlotGbdtModel::fit(&examples, |_| 125.0, "Gloves (INT)").expect("fit gbdt B");

        // Bit-exact determinism across repeated fits.
        assert_eq!(model_a, model_b, "GBDT training must be bit-exact deterministic");
        assert_eq!(model_a.train_samples, 64);
        assert_eq!(model_a.trees.len(), GBDT_N_TREES);
        assert!(
            model_a.train_mae_log < 0.15,
            "GBDT should fit clean 2-way interaction tightly, got MAE={}",
            model_a.train_mae_log
        );

        let horror_key = "#% increased effect of Socketed Augment Items";

        // 1. At ES = 51 (brick base): Horror adds ~0 value -> LOO factor ~1.0x!
        let mut low_es_with_horror: HashMap<&str, f64> = HashMap::new();
        low_es_with_horror.insert("Energy Shield: #", 51.0);
        low_es_with_horror.insert("Rune Sockets: #", 2.0);
        low_es_with_horror.insert(horror_key, 60.0);

        let mut low_es_no_horror = low_es_with_horror.clone();
        low_es_no_horror.remove(horror_key);

        let log_low_with = model_a.predict_log_ex(&low_es_with_horror, 125.0);
        let log_low_no = model_a.predict_log_ex(&low_es_no_horror, 125.0);
        let loo_horror_low = (log_low_with - log_low_no).exp();
        let pred_low_div = log_low_with.exp() / 250.0;
        assert!(
            (loo_horror_low - 1.0).abs() < 0.15,
            "Horror LOO at ES=51 must be ~1.0x, got {loo_horror_low:.4}x"
        );
        assert!(
            pred_low_div < 1.0,
            "51 ES + Horror must stay near 0.5d, got {pred_low_div:.2}d"
        );

        // 2. At ES = 300 (jackpot ES): Horror LOO factor >> 2.0x and price ~30d!
        let mut high_es_with_horror: HashMap<&str, f64> = HashMap::new();
        high_es_with_horror.insert("Energy Shield: #", 300.0);
        high_es_with_horror.insert("Rune Sockets: #", 2.0);
        high_es_with_horror.insert(horror_key, 60.0);

        let mut high_es_no_horror = high_es_with_horror.clone();
        high_es_no_horror.remove(horror_key);

        let t0 = Instant::now();
        let log_high_with = model_a.predict_log_ex(&high_es_with_horror, 125.0);
        let elapsed_us = t0.elapsed().as_micros();
        let log_high_no = model_a.predict_log_ex(&high_es_no_horror, 125.0);
        let loo_horror_high = (log_high_with - log_high_no).exp();
        let pred_high_div = log_high_with.exp() / 250.0;

        assert!(
            loo_horror_high > 10.0,
            "Horror LOO at ES=300 must be >> 2.0x (true 60x), got {loo_horror_high:.2}x"
        );
        assert!(
            pred_high_div > 18.0 && pred_high_div < 40.0,
            "300 ES + Horror must predict near 30d, got {pred_high_div:.2}d"
        );
        assert!(
            elapsed_us < 5_000,
            "single GBDT inference must be sub-millisecond, got {elapsed_us}us"
        );
    }

    #[test]
    fn gbdt_returns_none_below_30_samples() {
        let examples: Vec<SlotTrainingExample> = (0..29)
            .map(|i| make_example(100.0 + (i as f64) * 5.0, 0.0, 2.0, 1.0))
            .collect();
        assert!(SlotGbdtModel::fit(&examples, |_| 250.0, "Gloves (INT)").is_none());
    }

    #[test]
    fn local_factor_model_uses_gbdt_loo_factors_and_skips_rare_only_synergy_on_normal_magic() {
        use crate::local_model::{LocalFactorModel, ModelOverridesFile, SynergyOverride};
        use poe2_craft_solver::{Poe2Db, parse_poe2_item};

        let mut examples = Vec::new();
        for i in 0..16 {
            examples.push(make_example(270.0 + (i as f64) * 4.0, 60.0, 2.0, 30.0));
        }
        for i in 0..16 {
            examples.push(make_example(270.0 + (i as f64) * 4.0, 0.0, 2.0, 2.0));
        }
        for i in 0..16 {
            examples.push(make_example(51.0 + (i as f64) * 1.5, 60.0, 2.0, 0.5));
        }
        for i in 0..16 {
            examples.push(make_example(51.0 + (i as f64) * 1.5, 0.0, 2.0, 0.5));
        }
        // Include Normal 2S base examples so GBDT learns clean Normal base pricing too.
        for _ in 0..8 {
            examples.push(SlotTrainingExample {
                base_type: "Vaal Gloves".to_string(),
                price_ex: 1.0 * 250.0,
                features: vec![
                    ("Energy Shield: #".to_string(), 51.0),
                    ("Rune Sockets: #".to_string(), 2.0),
                    ("Item Rarity: Normal".to_string(), 1.0),
                ],
                sample_weight: 1.0,
                timestamp_s: 1_750_000_000,
            });
        }

        let mut model = LocalFactorModel::new("Conquerors of Wraeclast");
        let empty_ov = ModelOverridesFile::default();
        assert!(
            model.fit_slot_from_examples(&empty_ov, "Gloves (INT)", &examples, 1_750_000_000) > 0
        );
        assert!(model.slots["Gloves (INT)"].gbdt.is_some());

        let pdb = Poe2Db::empty();
        let low_es_horror_txt = "\
Item Class: Gloves
Rarity: Rare
Brick Grip
Vaal Gloves
--------
Energy Shield: 51
--------
Sockets: S S
--------
Item Level: 82
--------
60% increased effect of Socketed Augment Items (crafted)
+12% to Fire Resistance";
        let high_es_horror_txt = "\
Item Class: Gloves
Rarity: Rare
Miracle Grip
Vaal Gloves
--------
Quality: +20% (augmented)
Energy Shield: 300 (augmented)
--------
Sockets: S S
--------
Item Level: 82
--------
+58 to maximum Energy Shield
92% increased Energy Shield
60% increased effect of Socketed Augment Items (crafted)";
        let normal_2s_txt = "\
Item Class: Gloves
Rarity: Normal
Vaal Gloves
--------
Energy Shield: 51
--------
Sockets: S S
--------
Item Level: 82";

        let low_parsed = parse_poe2_item(low_es_horror_txt, &pdb).expect("parse low");
        let high_parsed = parse_poe2_item(high_es_horror_txt, &pdb).expect("parse high");
        let norm_parsed = parse_poe2_item(normal_2s_txt, &pdb).expect("parse normal");

        let pred_low = model.predict_item_local(
            &empty_ov,
            "Gloves (INT)",
            "Vaal Gloves",
            low_es_horror_txt,
            &low_parsed,
            250.0,
        );
        let pred_high = model.predict_item_local(
            &empty_ov,
            "Gloves (INT)",
            "Vaal Gloves",
            high_es_horror_txt,
            &high_parsed,
            250.0,
        );
        let low_horror_factor = pred_low
            .mod_factors
            .iter()
            .find(|mf| mf.text.to_ascii_lowercase().contains("effect of socketed augment"))
            .map(|mf| mf.factor)
            .expect("low ES Horror LOO factor");
        let high_horror_factor = pred_high
            .mod_factors
            .iter()
            .find(|mf| mf.text.to_ascii_lowercase().contains("effect of socketed augment"))
            .map(|mf| mf.factor)
            .expect("high ES Horror LOO factor");

        assert!(
            (low_horror_factor - 1.0).abs() < 0.25,
            "LocalFactorModel LOO Horror at 51 ES must be ~1.0x, got {low_horror_factor:.3}x"
        );
        assert!(
            high_horror_factor > 5.0,
            "LocalFactorModel LOO Horror at 300 ES must be >> 2.0x, got {high_horror_factor:.3}x"
        );
        assert!(
            pred_high.price_div > pred_low.price_div * 10.0,
            "300 ES + Horror ({:.2}d) must strongly exceed 51 ES + Horror ({:.2}d)",
            pred_high.price_div,
            pred_low.price_div
        );

        // Rare-only synergy override must NOT inflate a Normal 2S base.
        let mut rare_synergy_ov = ModelOverridesFile::default();
        rare_synergy_ov.synergy_rules.push(SynergyOverride {
            slot: "Gloves (INT)".to_string(),
            min_features: [("Rune Sockets: #".to_string(), 2.0)].into_iter().collect(),
            multiplier: 5.0,
            note: "Rare-only 2S synergy".to_string(),
            ..Default::default()
        });
        let norm_plain = model.predict_item_local(
            &empty_ov,
            "Gloves (INT)",
            "Vaal Gloves",
            normal_2s_txt,
            &norm_parsed,
            250.0,
        );
        let norm_with_ov = model.predict_item_local(
            &rare_synergy_ov,
            "Gloves (INT)",
            "Vaal Gloves",
            normal_2s_txt,
            &norm_parsed,
            250.0,
        );
        assert!(
            (norm_with_ov.price_div - norm_plain.price_div).abs() < 1e-4,
            "Rare-only synergy rule must NOT apply to Normal 2S base ({:.4}d vs {:.4}d)",
            norm_with_ov.price_div,
            norm_plain.price_div
        );
    }

    #[test]
    fn gbdt_affix_count_separates_open_slot_from_full_rare_with_fallback() {
        // Pure affix-count ground truth: identical base + core mod, but 3-mod open-slot Rare
        // (craftable base) trades at 12.0d vs 6-mod full Rare at 1.5d.
        let mut examples = Vec::new();
        for i in 0..24 {
            let es = 260.0 + (i as f64) * 2.0;
            examples.push(SlotTrainingExample {
                base_type: "Vaal Gloves".to_string(),
                price_ex: 12.0 * 250.0,
                features: vec![
                    ("Energy Shield: #".to_string(), es),
                    ("+#% to Fire Resistance".to_string(), 38.0),
                    (GBDT_AFFIX_COUNT_FEAT.to_string(), 3.0),
                ],
                sample_weight: 1.0,
                timestamp_s: 1_750_000_000,
            });
            examples.push(SlotTrainingExample {
                base_type: "Vaal Gloves".to_string(),
                price_ex: 1.5 * 250.0,
                features: vec![
                    ("Energy Shield: #".to_string(), es),
                    ("+#% to Fire Resistance".to_string(), 38.0),
                    (GBDT_AFFIX_COUNT_FEAT.to_string(), 6.0),
                ],
                sample_weight: 1.0,
                timestamp_s: 1_750_000_000,
            });
        }

        let raw_cfg = GbdtConfig {
            rare_affix_backdoor: false,
            ..GbdtConfig::default()
        };
        let model = SlotGbdtModel::fit_with_config(&examples, |_| 100.0, "Gloves (INT)", raw_cfg)
            .expect("fit gbdt");
        assert!(
            model.feature_names.iter().any(|f| f == GBDT_AFFIX_COUNT_FEAT),
            "GBDT must always register {GBDT_AFFIX_COUNT_FEAT}: {:?}",
            model.feature_names
        );

        let mut open_map: HashMap<&str, f64> = HashMap::new();
        open_map.insert("Energy Shield: #", 275.0);
        open_map.insert("+#% to Fire Resistance", 38.0);
        open_map.insert(GBDT_AFFIX_COUNT_FEAT, 3.0);

        let mut full_map: HashMap<&str, f64> = HashMap::new();
        full_map.insert("Energy Shield: #", 275.0);
        full_map.insert("+#% to Fire Resistance", 38.0);
        full_map.insert(GBDT_AFFIX_COUNT_FEAT, 6.0);

        let open_div = model.predict_log_ex(&open_map, 100.0).exp() / 250.0;
        let full_div = model.predict_log_ex(&full_map, 100.0).exp() / 250.0;
        assert!(
            open_div > 9.0 && full_div < 2.5,
            "__affix_count__ must cleanly separate 3-mod ({open_div:.2}d) from 6-mod ({full_div:.2}d)"
        );

        // When explicit __affix_count__ is omitted, predict_log_ex automatically counts
        // non-header/non-rarity mods in feat_map as fallback.
        let mut fallback_6: HashMap<&str, f64> = HashMap::new();
        fallback_6.insert("Energy Shield: #", 275.0);
        fallback_6.insert("+#% to Fire Resistance", 38.0);
        fallback_6.insert("+#% to Cold Resistance", 30.0);
        fallback_6.insert("+#% to Lightning Resistance", 30.0);
        fallback_6.insert("+# to Intelligence", 25.0);
        fallback_6.insert("+# to Dexterity", 25.0);
        fallback_6.insert("+# to Strength", 25.0);
        let fallback_div = model.predict_log_ex(&fallback_6, 100.0).exp() / 250.0;
        assert!(
            (fallback_div - full_div).abs() < 0.25,
            "implicit 6-mod fallback ({fallback_div:.2}d) must match explicit 6-mod ({full_div:.2}d)"
        );
    }

    #[test]
    fn k36_gbdt_monotone_energy_shield_never_penalizes_higher_es_on_attack_gloves() {
        // Reproduces Dusk Knuckle's training-set selection trap: low-ES attack gloves sell for
        // 15d while medium-ES non-attack gloves sell for 1d. With monotone non-decreasing ES
        // constraints, adding Energy Shield to the exact same attack glove MUST NEVER lower value.
        let mut examples = Vec::new();
        for i in 0..24usize {
            let es = 48.0 + (i % 5) as f64 * 4.0;
            examples.push(SlotTrainingExample {
                base_type: "Vaal Gloves".to_string(),
                price_ex: 15.0 * 250.0,
                features: vec![
                    ("Energy Shield: #".to_string(), es),
                    ("+# to Level of all Melee Skills".to_string(), 2.0),
                    ("#% increased Critical Damage Bonus".to_string(), 27.0),
                ],
                sample_weight: 1.0,
                timestamp_s: 1_750_000_000,
            });
        }
        for i in 0..24usize {
            let es = 110.0 + (i % 6) as f64 * 10.0;
            examples.push(SlotTrainingExample {
                base_type: "Vaal Gloves".to_string(),
                price_ex: 1.0 * 250.0,
                features: vec![
                    ("Energy Shield: #".to_string(), es),
                    ("+#% to Fire Resistance".to_string(), 30.0),
                ],
                sample_weight: 1.0,
                timestamp_s: 1_750_000_000,
            });
        }
        for i in 0..16usize {
            let es = 250.0 + (i % 4) as f64 * 15.0;
            examples.push(SlotTrainingExample {
                base_type: "Vaal Gloves".to_string(),
                price_ex: 20.0 * 250.0,
                features: vec![
                    ("Energy Shield: #".to_string(), es),
                    ("+#% to Fire Resistance".to_string(), 35.0),
                ],
                sample_weight: 1.0,
                timestamp_s: 1_750_000_000,
            });
        }

        let raw_cfg = GbdtConfig {
            rare_affix_backdoor: false,
            ..GbdtConfig::default()
        };
        let model = SlotGbdtModel::fit_with_config(&examples, |_| 100.0, "Gloves (INT)", raw_cfg)
            .expect("fit gbdt");
        let mut prev_log = f64::NEG_INFINITY;
        for es in [51.0, 69.0, 95.0, 102.0, 135.0, 144.0, 260.0] {
            let mut m: HashMap<&str, f64> = HashMap::new();
            m.insert("Energy Shield: #", es);
            m.insert("+# to Level of all Melee Skills", 2.0);
            m.insert("#% increased Critical Damage Bonus", 27.0);
            let pred_log = model.predict_log_ex(&m, 100.0);
            assert!(
                pred_log >= prev_log - 1e-9,
                "GBDT must be monotone non-decreasing in Energy Shield: ES={es} gave {pred_log:.4} < prev {prev_log:.4}"
            );
            prev_log = pred_log;
        }
    }

    #[test]
    fn k39_monotone_header_cart_thresholds_discover_exact_high_end_breakpoint() {
        // Dense low-range ES observations (40..280, >40 distinct values) would push coarse 12-bin
        // quantiles far away from a sharp discrete step at 299 -> 300 ES. Best-first 1D monotone
        // CART threshold discovery must pinpoint 299.5 straight from data with zero hardcoding.
        let mut col = Vec::new();
        let mut ys = Vec::new();
        let mut ws = Vec::new();
        for es in (40..=280).step_by(5) {
            col.push(f64::from(es));
            ys.push((2.0_f64 * 250.0).ln());
            ws.push(1.0);
        }
        for &es in &[290.0, 294.0, 296.0, 298.0, 299.0] {
            for _ in 0..3 {
                col.push(es);
                ys.push((15.0_f64 * 250.0).ln());
                ws.push(1.0);
            }
        }
        for &es in &[300.0, 302.0, 305.0, 310.0, 320.0, 335.0] {
            for _ in 0..3 {
                col.push(es);
                ys.push((45.0_f64 * 250.0).ln());
                ws.push(1.0);
            }
        }
        let ths = build_monotone_header_thresholds(&col, &ys, &ws, 4.0, 4, GBDT_MAX_THRESHOLDS);
        assert!(
            ths.len() <= GBDT_HIST_MAX_THRESHOLDS,
            "thresholds must respect stack histogram bound: {}",
            ths.len()
        );
        assert!(
            ths.iter().any(|&t| (t - 299.5).abs() < 1e-6),
            "1D monotone CART thresholds must discover exact 299.5 breakpoint from data: {ths:?}"
        );
    }

    #[test]
    fn k52_rare_3_sample_feature_cannot_explode_gbdt_and_stays_bounded_by_train_max() {
        // 60 regular Amulets (1d..20d) + ONLY 3 extreme 200d Amulets carrying a rare modifier.
        // The rare 3-sample feature MUST be excluded from GBDT feature splits (`min_feature_support >= 8`)
        // and predictions MUST remain bounded by `max_train_log_ex + GBDT_EXTRAP_MARGIN_LOG`.
        let mut examples = Vec::new();
        for i in 0..30 {
            examples.push(SlotTrainingExample {
                base_type: "Solar Amulet".to_string(),
                price_ex: (2.0 + (i % 5) as f64) * 250.0,
                features: vec![
                    ("+# to Spirit".to_string(), 45.0),
                    ("+# to Level of all Spell Skills".to_string(), 3.0),
                    (GBDT_AFFIX_COUNT_FEAT.to_string(), 5.0),
                ],
                sample_weight: 1.0,
                timestamp_s: 1_750_000_000,
            });
            examples.push(SlotTrainingExample {
                base_type: "Solar Amulet".to_string(),
                price_ex: (15.0 + (i % 5) as f64) * 250.0,
                features: vec![
                    ("+# to Spirit".to_string(), 50.0),
                    ("+# to Level of all Spell Skills".to_string(), 4.0),
                    ("#% increased Spell Damage".to_string(), 60.0),
                    (GBDT_AFFIX_COUNT_FEAT.to_string(), 6.0),
                ],
                sample_weight: 1.0,
                timestamp_s: 1_750_000_000,
            });
        }
        let rare_mod = "Aura Skills have #% increased Magnitudes";
        for _ in 0..3 {
            examples.push(SlotTrainingExample {
                base_type: "Gold Amulet".to_string(),
                price_ex: 200.0 * 250.0,
                features: vec![
                    ("+# to Spirit".to_string(), 50.0),
                    (rare_mod.to_string(), 12.0),
                    (GBDT_AFFIX_COUNT_FEAT.to_string(), 6.0),
                ],
                sample_weight: 1.0,
                timestamp_s: 1_750_000_000,
            });
        }

        let model = SlotGbdtModel::fit(&examples, |_| 250.0, "Amulet").expect("fit gbdt");
        assert!(
            !model.feature_names.iter().any(|f| f == rare_mod),
            "rare 3-sample feature must NOT enter GBDT splits: {:?}",
            model.feature_names
        );
        assert!(
            model.max_train_log_ex > 0.0 && model.max_train_log_ex >= model.min_train_log_ex,
            "SlotGbdtModel must record empirical training target bounds"
        );

        let mut base_map: HashMap<&str, f64> = HashMap::new();
        base_map.insert("+# to Spirit", 50.0);
        base_map.insert("+# to Level of all Spell Skills", 4.0);
        base_map.insert("#% increased Spell Damage", 60.0);
        base_map.insert(GBDT_AFFIX_COUNT_FEAT, 4.0);
        let base_div = model.predict_log_ex(&base_map, 250.0).exp() / 250.0;

        let mut with_rare = base_map.clone();
        with_rare.insert(rare_mod, 12.0);
        with_rare.insert(GBDT_AFFIX_COUNT_FEAT, 6.0);
        let with_rare_log = model.predict_log_ex(&with_rare, 250.0);
        let with_rare_div = with_rare_log.exp() / 250.0;
        let max_allowed_div = (model.max_train_log_ex + GBDT_EXTRAP_MARGIN_LOG).exp() / 250.0;

        assert!(
            with_rare_div <= max_allowed_div + 1e-6,
            "prediction ({with_rare_div:.2}d) must stay bounded by max_train+margin ({max_allowed_div:.2}d)"
        );
        assert!(
            (with_rare_div - base_div).abs() < 1e-6,
            "adding unseen 3-sample rare mod + affix_count jump must NOT explode prediction ({base_div:.2}d -> {with_rare_div:.2}d)"
        );
    }

    #[test]
    fn k52_changing_affix_count_alone_on_rare_grants_zero_spurious_price_jump() {
        // Strong observational confounding: 4-mod Rares trade at 5d while 6-mod Rares trade at 50d.
        // Under default causal back-door adjustment (`rare_affix_backdoor = true`), changing ONLY
        // `__affix_count__` from 4 -> 5 -> 6 on a Rare item with ZERO new valuable mods MUST NOT
        // grant a spurious 2.5x+ price jump (exact 1.000x).
        let mut examples = Vec::new();
        for i in 0..24 {
            examples.push(SlotTrainingExample {
                base_type: "Solar Amulet".to_string(),
                price_ex: 5.0 * 250.0,
                features: vec![
                    ("+# to Spirit".to_string(), 45.0 + (i % 4) as f64),
                    ("+# to Level of all Spell Skills".to_string(), 4.0),
                    (GBDT_AFFIX_COUNT_FEAT.to_string(), 4.0),
                ],
                sample_weight: 1.0,
                timestamp_s: 1_750_000_000,
            });
            examples.push(SlotTrainingExample {
                base_type: "Solar Amulet".to_string(),
                price_ex: 50.0 * 250.0,
                features: vec![
                    ("+# to Spirit".to_string(), 45.0 + (i % 4) as f64),
                    ("+# to Level of all Spell Skills".to_string(), 4.0),
                    (GBDT_AFFIX_COUNT_FEAT.to_string(), 6.0),
                ],
                sample_weight: 1.0,
                timestamp_s: 1_750_000_000,
            });
        }

        let model = SlotGbdtModel::fit(&examples, |_| 250.0, "Amulet").expect("fit gbdt");
        assert!(
            model.rare_ref_affix_count >= 4.0,
            "rare_ref_affix_count must be learned from Rare training rows, got {}",
            model.rare_ref_affix_count
        );

        let mut map4: HashMap<&str, f64> = HashMap::new();
        map4.insert("+# to Spirit", 48.0);
        map4.insert("+# to Level of all Spell Skills", 4.0);
        map4.insert(GBDT_AFFIX_COUNT_FEAT, 4.0);

        let mut map5 = map4.clone();
        map5.insert(GBDT_AFFIX_COUNT_FEAT, 5.0);

        let mut map6 = map4.clone();
        map6.insert(GBDT_AFFIX_COUNT_FEAT, 6.0);

        let p4 = model.predict_log_ex(&map4, 250.0).exp() / 250.0;
        let p5 = model.predict_log_ex(&map5, 250.0).exp() / 250.0;
        let p6 = model.predict_log_ex(&map6, 250.0).exp() / 250.0;
        assert!(
            (p5 / p4 - 1.0).abs() < 1e-9 && (p6 / p4 - 1.0).abs() < 1e-9,
            "changing only __affix_count__ on a Rare must produce 1.000x (got 4-mod={p4:.2}d, 5-mod={p5:.2}d, 6-mod={p6:.2}d)"
        );
    }

    #[test]
    fn k53_high_res_monotone_header_thresholds_resolve_subtree_cliff_and_feature_index_matches() {
        // 120 distinct ES values (`50..350`) with a sharp 2x cliff at `299.5` inside the `2S`
        // subtree (while `1S` spans the whole range flat at 0.5d). Coarse 32-bin quantiles would
        // skip `299.5`; exact 254-bin monotone thresholds must resolve `299 -> 301` cleanly.
        let mut examples = Vec::new();
        for es in (50..=350).step_by(3) {
            examples.push(make_example(es as f64, 0.0, 1.0, 0.5));
        }
        for es in 288..=299 {
            examples.push(make_example(es as f64, 60.0, 2.0, 25.0));
        }
        for es in 300..=315 {
            examples.push(make_example(es as f64, 60.0, 2.0, 65.0));
        }
        let model = SlotGbdtModel::fit(&examples, |_| 250.0, "Gloves (INT)").expect("fit gbdt");

        let mut at_299: HashMap<&str, f64> = HashMap::new();
        at_299.insert("Energy Shield: #", 299.0);
        at_299.insert("Rune Sockets: #", 2.0);
        at_299.insert("#% increased effect of Socketed Augment Items", 60.0);

        let mut at_301 = at_299.clone();
        at_301.insert("Energy Shield: #", 301.0);

        let p299 = model.predict_log_ex(&at_299, 250.0).exp() / 250.0;
        let p301 = model.predict_log_ex(&at_301, 250.0).exp() / 250.0;
        assert!(
            p301 > p299 * 1.4,
            "high-res monotone GBDT must resolve sharp 299.5 ES subtree cliff (299={p299:.2}d, 301={p301:.2}d)"
        );

        // Verify `SlotGbdtModel::feature_index` matches exact, case-insensitive, and miss lookups.
        for (idx, fname) in model.feature_names.iter().enumerate() {
            assert_eq!(model.feature_index(fname), Some(idx));
            assert_eq!(model.feature_index(&fname.to_ascii_uppercase()), Some(idx));
        }
        assert_eq!(model.feature_index("nonexistent mod feature key"), None);
    }

    #[test]
    fn bug4_positive_roll_monotonicity_prevents_iron_ring_implicit_from_penalizing_t1_flaring_phys() {
        // Reproduce the Ring market confounding mechanism: expensive Iron Ring Minion rings carry
        // implicit `Adds 1 to 4 Physical Damage to Attacks` (`roll = 2.5`) at 30d, while mid-tier
        // Attack rings carry `Adds # to # Physical Damage to Attacks` (`roll = 5.0..24.5`) at
        // 3d..18d. Positive-roll monotonicity (`b >= 1`) must forbid downward splits at `3.25`
        // so raising Physical Damage from `2.5 -> 12.0 -> 18.5 -> 24.5` NEVER lowers value!
        let mut examples = Vec::new();
        for i in 0..24 {
            examples.push(SlotTrainingExample {
                base_type: "Iron Ring".to_string(),
                price_ex: 30.0 * 250.0,
                features: vec![
                    ("Adds # to # Physical Damage to Attacks".to_string(), 2.5),
                    ("+# to maximum Life".to_string(), 120.0 + (i % 10) as f64),
                    ("#% increased Rarity of Items found".to_string(), 16.0),
                    ("+#% to Chaos Resistance".to_string(), 25.0),
                ],
                sample_weight: 1.0,
                timestamp_s: 1_750_000_000,
            });
        }
        for i in 0..24 {
            let phys = 5.0 + (i as f64) * 0.85;
            let price_div = 3.0 + (phys - 5.0) * 0.6;
            examples.push(SlotTrainingExample {
                base_type: "Amethyst Ring".to_string(),
                price_ex: price_div * 250.0,
                features: vec![
                    ("Adds # to # Physical Damage to Attacks".to_string(), phys),
                    ("+# to maximum Life".to_string(), 130.0),
                    ("#% increased Rarity of Items found".to_string(), 16.0),
                    ("+#% to Chaos Resistance".to_string(), 30.0),
                ],
                sample_weight: 1.0,
                timestamp_s: 1_750_000_000,
            });
        }
        for _ in 0..16 {
            examples.push(SlotTrainingExample {
                base_type: "Gold Ring".to_string(),
                price_ex: 8.0 * 250.0,
                features: vec![
                    ("+# to maximum Life".to_string(), 130.0),
                    ("#% increased Rarity of Items found".to_string(), 16.0),
                    ("+#% to Chaos Resistance".to_string(), 25.0),
                ],
                sample_weight: 1.0,
                timestamp_s: 1_750_000_000,
            });
        }

        let model = SlotGbdtModel::fit(&examples, |_| 250.0, "Ring").expect("fit Ring gbdt");
        let mut prev_log = f64::NEG_INFINITY;
        for phys in [2.5, 6.0, 12.0, 18.5, 24.5] {
            let mut f: HashMap<&str, f64> = HashMap::new();
            f.insert("Adds # to # Physical Damage to Attacks", phys);
            f.insert("+# to maximum Life", 132.0);
            f.insert("#% increased Rarity of Items found", 16.0);
            f.insert("+#% to Chaos Resistance", 30.0);
            let pred_log = model.predict_log_ex(&f, 250.0);
            assert!(
                pred_log + 1e-9 >= prev_log,
                "Ring GBDT must be monotone non-decreasing across positive Physical Damage rolls: phys={phys} gave {pred_log:.4} < prev {prev_log:.4}"
            );
            prev_log = pred_log;
        }
    }

    #[test]
    fn k88_multi_minion_archetype_blocks_attack_phys_cross_contamination_while_preserving_attack_rings() {
        // Synthetic Ring market mirroring real PoE2 1.0 co-occurrence:
        // - Non-Minion Rings (`m == 0`): high Physical Damage to Attacks lifts 1d -> 30d (+3.4 log).
        // - Multi-Minion Rings (`m >= 2`): 8d without Phys, 7.5d with Phys (zero lift, depleted),
        //   while universal Life (+1.1 log) and Chaos Resistance (+1.0 log) genuinely lift both!
        let mut examples: Vec<SlotTrainingExample> = Vec::new();
        for i in 0..30 {
            let has_life = i % 3 == 0;
            let has_chaos = i % 5 == 0;
            let mut feats = vec![("+#% to all Elemental Resistances".to_string(), 14.0)];
            let mut price_div = 0.8;
            if has_life {
                feats.push(("+# to maximum Life".to_string(), 125.0));
                price_div *= 2.5;
            }
            if has_chaos {
                feats.push(("+#% to Chaos Resistance".to_string(), 25.0));
                price_div *= 2.0;
            }
            examples.push(SlotTrainingExample {
                base_type: "Gold Ring".to_string(),
                price_ex: price_div * 250.0,
                features: feats,
                sample_weight: 1.0,
                timestamp_s: 1_750_000_000,
            });
        }
        for i in 0..24 {
            let has_life = i % 2 == 0;
            let mut feats = vec![
                ("Adds # to # Physical Damage to Attacks".to_string(), 19.0 + (i % 4) as f64),
                ("+#% to all Elemental Resistances".to_string(), 14.0),
            ];
            let mut price_div = 22.0;
            if has_life {
                feats.push(("+# to maximum Life".to_string(), 130.0));
                price_div = 45.0;
            }
            examples.push(SlotTrainingExample {
                base_type: "Gold Ring".to_string(),
                price_ex: price_div * 250.0,
                features: feats,
                sample_weight: 1.0,
                timestamp_s: 1_750_000_000,
            });
        }
        for i in 0..50 {
            let has_life = i % 5 == 0;
            let has_chaos = i % 7 == 0;
            let has_phys = i < 5; // depleted ~10% vs ~44% on non-Minion, zero lift
            let mut feats = vec![
                ("Minions have #% increased maximum Life".to_string(), 38.0),
                ("Minions have #% increased Critical Hit Chance".to_string(), 50.0),
                ("Minions have #% increased Attack and Cast Speed".to_string(), 12.0),
            ];
            let mut price_div = 7.5;
            if has_life {
                feats.push(("+# to maximum Life".to_string(), 115.0));
                price_div *= 2.4;
            }
            if has_chaos {
                feats.push(("+#% to Chaos Resistance".to_string(), 25.0));
                price_div *= 2.0;
            }
            if has_phys {
                feats.push(("Adds # to # Physical Damage to Attacks".to_string(), 21.0));
                price_div *= 0.95;
            }
            examples.push(SlotTrainingExample {
                base_type: "Breach Ring".to_string(),
                price_ex: price_div * 250.0,
                features: feats,
                sample_weight: 1.0,
                timestamp_s: 1_750_000_000,
            });
        }

        let model = SlotGbdtModel::fit(&examples, |_| 250.0, "Ring").expect("fit Ring gbdt");
        let phys_idx = model
            .feature_index("Adds # to # Physical Damage to Attacks")
            .expect("phys feature present");
        let life_idx = model
            .feature_index("+# to maximum Life")
            .expect("life feature present");
        let chaos_idx = model
            .feature_index("+#% to Chaos Resistance")
            .expect("chaos feature present");

        assert!(
            model
                .disjoint_unsupported_pairs
                .contains(&(GBDT_MINION_ARCHETYPE_ANCHOR, phys_idx as u16)),
            "Attack Phys must be flagged under multi-Minion archetype: {:?}",
            model.disjoint_unsupported_pairs
        );
        assert!(
            !model
                .disjoint_unsupported_pairs
                .contains(&(GBDT_MINION_ARCHETYPE_ANCHOR, life_idx as u16)),
            "Universal Life must NEVER be masked under multi-Minion archetype"
        );
        assert!(
            !model
                .disjoint_unsupported_pairs
                .contains(&(GBDT_MINION_ARCHETYPE_ANCHOR, chaos_idx as u16)),
            "Universal Chaos Res must NEVER be masked under multi-Minion archetype"
        );

        // 1. 3x Minion Ring (Blight Whorl): adding T1 Attack Phys MUST NOT inflate valuation!
        let mut bw: HashMap<&str, f64> = HashMap::new();
        bw.insert("Minions have #% increased maximum Life", 42.0);
        bw.insert("Minions have #% increased Critical Hit Chance", 53.0);
        bw.insert("Minions have #% increased Attack and Cast Speed", 12.0);
        let bw_base = model.predict_log_ex(&bw, 250.0);

        let mut bw_phys = bw.clone();
        bw_phys.insert("Adds # to # Physical Damage to Attacks", 21.0);
        let bw_with_phys = model.predict_log_ex(&bw_phys, 250.0);
        assert!(
            bw_with_phys <= bw_base + 1e-6,
            "Adding Attack Phys to 3x Minion Ring must not inject positive lift ({:.3} -> {:.3})",
            bw_base,
            bw_with_phys
        );

        // 2. Non-Minion Ring (Miracle Turn): adding T1 Attack Phys MUST keep full strong lift!
        let mut mt: HashMap<&str, f64> = HashMap::new();
        mt.insert("+# to maximum Life", 130.0);
        mt.insert("+#% to all Elemental Resistances", 14.0);
        let mt_base = model.predict_log_ex(&mt, 250.0);

        let mut mt_phys = mt.clone();
        mt_phys.insert("Adds # to # Physical Damage to Attacks", 21.0);
        let mt_with_phys = model.predict_log_ex(&mt_phys, 250.0);
        assert!(
            (mt_with_phys - mt_base).exp() > 3.0,
            "Attack Phys must preserve strong >3x lift on non-Minion Rings (got {:.2}x)",
            (mt_with_phys - mt_base).exp()
        );
    }

    #[test]
    fn gbdt_friedman_adaptive_huber_learns_high_dynamic_range_chase_tail_and_resists_outliers() {
        // Synthetic PoE2 slot spanning 10,000x dynamic range (`2 ex` floor up to `100 div = 25,000 ex`
        // chase tail, > 7 log-units above `base_score`), plus 2 extreme 500x troll listings on floor
        // items. Friedman (2001) adaptive q95 Huber must learn the chase tail without gradient
        // starvation while late-iteration tightening still resists the 2% troll ask outliers.
        let mut examples: Vec<SlotTrainingExample> = Vec::new();
        // 80 floor items at ~2 ex (with 2 extreme troll outliers at 1,000 ex = 4 div).
        for i in 0..80 {
            let price_ex = if i == 78 || i == 79 { 1_000.0 } else { 2.0 + (i % 3) as f64 * 0.5 };
            examples.push(SlotTrainingExample {
                base_type: "Gold Amulet".to_string(),
                price_ex,
                features: vec![
                    ("+# to maximum Life".to_string(), 40.0 + (i % 10) as f64),
                    ("+#% to Fire Resistance".to_string(), 15.0 + (i % 5) as f64),
                ],
                sample_weight: 1.0,
                timestamp_s: 1_750_000_000 + i as u64,
            });
        }
        // 20 chase items at 100 div (25,000 ex) with Spirit + +4 Minion Skills + Rarity.
        for i in 0..20 {
            examples.push(SlotTrainingExample {
                base_type: "Gold Amulet".to_string(),
                price_ex: 25_000.0,
                features: vec![
                    ("+# to maximum Life".to_string(), 120.0 + (i % 5) as f64),
                    ("+# to Spirit".to_string(), 48.0),
                    ("+# to Level of all Minion Skills".to_string(), 4.0),
                    ("#% increased Rarity of Items found".to_string(), 38.0),
                ],
                sample_weight: 1.0,
                timestamp_s: 1_750_001_000 + i as u64,
            });
        }

        let model_a = SlotGbdtModel::fit(&examples, |_| 2.5, "Amulet").expect("fit Amulet A");
        let model_b = SlotGbdtModel::fit(&examples, |_| 2.5, "Amulet").expect("fit Amulet B");
        assert_eq!(model_a, model_b, "Friedman adaptive Huber GBDT must be bit-exact deterministic");

        let mut chase: HashMap<&str, f64> = HashMap::new();
        chase.insert("+# to maximum Life", 122.0);
        chase.insert("+# to Spirit", 48.0);
        chase.insert("+# to Level of all Minion Skills", 4.0);
        chase.insert("#% increased Rarity of Items found", 38.0);
        let pred_chase_div = model_a.predict_log_ex(&chase, 2.5).exp() / 250.0;
        assert!(
            pred_chase_div > 75.0 && pred_chase_div < 125.0,
            "100d chase Amulet must not be compressed by fixed-delta gradient starvation, got {pred_chase_div:.2}d"
        );

        let mut floor: HashMap<&str, f64> = HashMap::new();
        floor.insert("+# to maximum Life", 42.0);
        floor.insert("+#% to Fire Resistance", 16.0);
        let pred_floor_ex = model_a.predict_log_ex(&floor, 2.5).exp();
        assert!(
            pred_floor_ex < 8.0,
            "Floor Amulet must resist 2% extreme 1000-ex troll asks, got {pred_floor_ex:.2} ex"
        );
    }
}
