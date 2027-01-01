//! Systematic, Self-Learning, Agent-Editable Local Factor Model (`local_factor_model.json` +
//! `model_overrides.json` + `model_observations.jsonl`).
//!
//! Predicts PoE2 item valuations in `< 0.2ms` with zero network/subprocess calls by learning
//! time-decayed multiplicative mod-roll curves (`48h` half-life) from BOTH `poe2price -m`
//! (`observe_poe2price`) and live Trade2 comparables (`observe_live_comps`), while honoring
//! explicit human/agent overrides in `model_overrides.json` (which online learning NEVER
//! overwrites!).
//!
//! Zero personal paths, zero UI/OS coupling, `#![forbid(unsafe_code)]`.

#![forbid(unsafe_code)]

pub mod comp;
pub mod comp_policy;
pub use comp::{CompBracketSummary, CompPrototype, is_exceptional_socket_tier};
pub use comp_policy::{CompQueryContext, adaptive_comp_blend_weight, exc_proto_fresh_weight};
use comp::LazyCompIndex;

use crate::ange::{AngeSale, load_ange_sales_cache};
use crate::gbdt::{
    GBDT_AFFIX_COUNT_FEAT, GBDT_BASE_PRIOR_FEAT, GBDT_BASE_TIER_FEAT, GBDT_EXC_SOCKETS_FEAT,
    GBDT_ILVL_FEAT, GBDT_MAX_SKILL_LEVEL_FEAT, GBDT_MIN_SAMPLES, GBDT_RARITY_RARE_FEAT, GbdtConfig,
    SlotGbdtModel, is_gbdt_header_or_rarity_feature, is_gbdt_structural_feature,
    is_skill_level_feature,
};
use crate::history::CraftHistoryRecord;
use crate::live_comps::{IngestedLiveCompRecord, PriceReliability, strip_poe2_markup};
use crate::paths::{
    CRAFT_STASH_SHEET_FILENAME, RATE_HISTORY_FILENAME, REPRICE_SHEET_FILENAME, ange_sales_path,
    craft_history_path, league_slug, live_comps_ingested_path, local_factor_model_path,
    model_observations_path, model_overrides_path,
};
use crate::poe2price::{
    POE2PRICE_SCHEMA_VERSION, Poe2PriceEstimate, Poe2PriceModFactor,
    normalize_ctrl_alt_c_for_poe2price,
};
use crate::sheet::atomic_write_bytes;
use anyhow::{Context, Result};
use chrono::{DateTime, Utc};
use poe2_craft_solver::{
    ParsedItem, Poe2Db, base_items_db, extract_canonical_base, lookup_base, parse_poe2_item,
    resolve_slot_key,
};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

/// Default maximum blend weight given to [`SlotGbdtModel`] in hybrid inference (`1.0 - alpha`
/// preserves smooth monotone `ModFactorCurve` roll sensitivity for secondary/unsplit affixes
/// while keeping low-ES Horror brick suppression intact).
pub const LOCAL_MODEL_GBDT_ALPHA_MAX: f64 = 0.85;

/// Default Comp-Bracketing blend weight inside Hybrid inference (`(1 - w_comp) * (GBDT+Add) +
/// w_comp * CompBracket`), calibrated strictly on decontaminated time-causal CV (`k86`: balanced
/// `50/50` parametric/non-parametric blend minimizes `WF_Ange VW_MAE` and improves `VW-Clearing-MAE`,
/// `WF >=5d` MdAPE & `Big>2.5x`, `Std >=5d` MdAPE & `Within+-35%`, `Fresh <=24h`, and `Combined Clearing`).
pub const LOCAL_MODEL_COMP_BRACKET_WEIGHT: f64 = 0.50;

/// Default dominance-gap slope `lambda` in `ln P_clear(c) + lambda * s * tanh((f(x) - f(c)) / s)`.
pub const LOCAL_MODEL_COMP_BRACKET_LAMBDA: f64 = 1.00;

/// Default smooth dominance saturation scale `s` (`M5b`: `s * tanh(delta / s)`).
/// `2.50` (`exp(2.5) ~= 12.2x`) prevents premature upper-tail compression on `>=5d` items once
/// GBDT uses Friedman adaptive Huber while staying smoothly bounded against extrapolation.
pub const LOCAL_MODEL_COMP_BRACKET_TANH_SCALE: f64 = 2.50;

/// Default density-gated (`n_eligible >= 30`) asymmetric floor/ceiling bracket clamping (`E3a`).
pub const LOCAL_MODEL_COMP_BRACKET_DENSITY_CLAMP: bool = true;

/// Number of nearest training-fold market comps retained for offline Comp-Bracketing (`K = 10..12`).
pub const LOCAL_MODEL_COMP_BRACKET_K: usize = 12;

/// Recency weighting policy for offline Comp-Bracketing neighbors (`k83`).
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub enum CompRecencyMode {
    /// Fixed exponential half-life in days (`0.5^(age_days / hl_days)`).
    FixedDays(f64),
    /// Adaptive drift-triggered half-life `hl_eff = (7.0 * exp(-2.0 * slot_drift_abs)).clamp(1.5, 7.0)` (`M4b`).
    AdaptiveDrift,
    /// Legacy training `sample_weight` weighting only.
    LegacySampleWeight,
}

/// Hyperparameter configuration for upgraded offline Comp-Bracketing (`k83`).
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct CompBracketConfig {
    pub w_comp: f64,
    pub lambda: f64,
    pub recency: CompRecencyMode,
    /// Smooth `s * tanh(delta / s)` dominance saturation scale (`<= 0.0` uses legacy hard clamp `[-2.5, 2.5]`).
    pub tanh_scale: f64,
    /// Density-gated (`n_eligible >= 30`) asymmetric floor/ceiling bracket clamping (`E3a`).
    pub density_clamp: bool,
}

impl Default for CompBracketConfig {
    fn default() -> Self {
        Self {
            w_comp: LOCAL_MODEL_COMP_BRACKET_WEIGHT,
            lambda: LOCAL_MODEL_COMP_BRACKET_LAMBDA,
            recency: CompRecencyMode::AdaptiveDrift,
            tanh_scale: LOCAL_MODEL_COMP_BRACKET_TANH_SCALE,
            density_clamp: LOCAL_MODEL_COMP_BRACKET_DENSITY_CLAMP,
        }
    }
}

/// One historical `(epoch_s, chaos_per_div, ex_per_div)` currency exchange snapshot (`M3`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct HistoricalRateSnapshot {
    pub epoch_s: u64,
    pub cpd: f64,
    pub epd: f64,
}

/// Observation-time currency exchange rate table loaded from `<league_dir>/rate_history.json`
/// (plus `<league_dir>/archive/market_history/currency_rates_history.jsonl` if present),
/// preventing Chaos/Exalt currency drift from distorting historical Trade2 comps and Ange sales.
#[derive(Clone, Debug, PartialEq)]
pub struct HistoricalRateTable {
    snapshots: Vec<HistoricalRateSnapshot>,
    fallback_cpd: f64,
    fallback_epd: f64,
}

impl HistoricalRateTable {
    /// Construct a rate table directly from in-memory snapshots (useful for deterministic tests).
    pub fn from_snapshots(
        mut snapshots: Vec<HistoricalRateSnapshot>,
        fallback_cpd: f64,
        fallback_epd: f64,
    ) -> Self {
        let fb_cpd = if fallback_cpd.is_finite() && fallback_cpd > 0.0 {
            fallback_cpd
        } else {
            25.0
        };
        let fb_epd = effective_epd(fallback_epd);
        snapshots.retain(|s| {
            s.epoch_s > 0
                && s.cpd.is_finite()
                && s.cpd > 0.0
                && s.epd.is_finite()
                && s.epd > 0.0
        });
        snapshots.sort_by_key(|s| s.epoch_s);
        let mut deduped: Vec<HistoricalRateSnapshot> = Vec::with_capacity(snapshots.len());
        for snap in snapshots {
            if let Some(last) = deduped.last_mut()
                && last.epoch_s == snap.epoch_s
            {
                *last = snap;
            } else {
                deduped.push(snap);
            }
        }
        Self {
            snapshots: deduped,
            fallback_cpd: fb_cpd,
            fallback_epd: fb_epd,
        }
    }

    /// Load historical exchange-rate snapshots from `<league_dir>/rate_history.json` and
    /// `<league_dir>/archive/market_history/currency_rates_history.jsonl` (gracefully falling
    /// back to `(fallback_cpd, fallback_epd)` if neither file exists).
    pub fn load(league_dir: &Path, fallback_cpd: f64, fallback_epd: f64) -> Self {
        #[derive(Deserialize)]
        struct RateHistoryFile {
            #[serde(default)]
            snapshots: Vec<RateHistoryRow>,
        }
        #[derive(Deserialize)]
        struct RateHistoryRow {
            #[serde(default)]
            epoch_s: u64,
            #[serde(default)]
            cpd: f64,
            #[serde(default)]
            epd: f64,
            #[serde(default)]
            chaos_per_div: f64,
            #[serde(default)]
            ex_per_div: f64,
        }
        #[derive(Deserialize)]
        struct ArchiveRateLine {
            #[serde(default)]
            epoch_s: u64,
            #[serde(default)]
            timestamp_utc: String,
            #[serde(default)]
            chaos_per_div: f64,
            #[serde(default)]
            ex_per_div: f64,
            #[serde(default)]
            cpd: f64,
            #[serde(default)]
            epd: f64,
        }

        let mut snaps: Vec<HistoricalRateSnapshot> = Vec::new();
        let rate_path = league_dir.join(RATE_HISTORY_FILENAME);
        if let Ok(raw) = fs::read_to_string(&rate_path)
            && let Ok(parsed) = serde_json::from_str::<RateHistoryFile>(&raw)
        {
            for row in parsed.snapshots {
                let cpd = if row.cpd.is_finite() && row.cpd > 0.0 {
                    row.cpd
                } else {
                    row.chaos_per_div
                };
                let epd = if row.epd.is_finite() && row.epd > 0.0 {
                    row.epd
                } else {
                    row.ex_per_div
                };
                if row.epoch_s > 0 && cpd.is_finite() && cpd > 0.0 && epd.is_finite() && epd > 0.0
                {
                    snaps.push(HistoricalRateSnapshot {
                        epoch_s: row.epoch_s,
                        cpd,
                        epd,
                    });
                }
            }
        }

        let archive_path = league_dir
            .join("archive")
            .join("market_history")
            .join("currency_rates_history.jsonl");
        if let Ok(raw) = fs::read_to_string(&archive_path) {
            for line in raw.lines().filter(|l| !l.trim().is_empty()) {
                if let Ok(row) = serde_json::from_str::<ArchiveRateLine>(line) {
                    let epoch_s = if row.epoch_s > 0 {
                        row.epoch_s
                    } else {
                        parse_utc_to_epoch(&row.timestamp_utc, 0)
                    };
                    let cpd = if row.chaos_per_div.is_finite() && row.chaos_per_div > 0.0 {
                        row.chaos_per_div
                    } else {
                        row.cpd
                    };
                    let epd = if row.ex_per_div.is_finite() && row.ex_per_div > 0.0 {
                        row.ex_per_div
                    } else {
                        row.epd
                    };
                    if epoch_s > 0 && cpd.is_finite() && cpd > 0.0 && epd.is_finite() && epd > 0.0 {
                        snaps.push(HistoricalRateSnapshot { epoch_s, cpd, epd });
                    }
                }
            }
        }

        Self::from_snapshots(snaps, fallback_cpd, fallback_epd)
    }

    /// Number of loaded chronological rate snapshots.
    pub fn len(&self) -> usize {
        self.snapshots.len()
    }

    /// True when no historical snapshots were loaded (always uses fallback rates).
    pub fn is_empty(&self) -> bool {
        self.snapshots.is_empty()
    }

    /// Look up the nearest observation-time `(chaos_per_div, ex_per_div)` for `ts_epoch_s`.
    pub fn lookup(&self, ts_epoch_s: u64) -> (f64, f64) {
        if self.snapshots.is_empty() || ts_epoch_s == 0 {
            return (self.fallback_cpd, self.fallback_epd);
        }
        let idx = self.snapshots.partition_point(|s| s.epoch_s <= ts_epoch_s);
        let chosen = if idx == 0 {
            &self.snapshots[0]
        } else if idx >= self.snapshots.len() {
            &self.snapshots[self.snapshots.len() - 1]
        } else {
            let prev = &self.snapshots[idx - 1];
            let next = &self.snapshots[idx];
            if ts_epoch_s.saturating_sub(prev.epoch_s) <= next.epoch_s.saturating_sub(ts_epoch_s) {
                prev
            } else {
                next
            }
        };
        (chosen.cpd, chosen.epd)
    }

    /// Convert `(amount, currency)` at `ts_epoch_s` into Divine Orbs using observation-time rates.
    pub fn convert_to_div(&self, amount: f64, currency: &str, ts_epoch_s: u64) -> Option<f64> {
        if !amount.is_finite() || amount <= 0.0 {
            return None;
        }
        let (obs_cpd, obs_epd) = self.lookup(ts_epoch_s);
        match currency.trim().to_ascii_lowercase().as_str() {
            "divine" | "div" | "d" => Some(amount),
            "chaos" | "c" => Some(amount / obs_cpd),
            "exalted" | "ex" | "exa" => Some(amount / obs_epd),
            _ => None,
        }
    }

    /// Convert `(amount, currency)` at `ts_epoch_s` into normalized Exalted Orbs expressed in
    /// `target_epd` (preserving Divine as the time-invariant numeraire across exchange-rate shifts).
    pub fn convert_to_ex(
        &self,
        amount: f64,
        currency: &str,
        ts_epoch_s: u64,
        target_epd: f64,
    ) -> Option<f64> {
        self.convert_to_div(amount, currency, ts_epoch_s)
            .map(|d| d * effective_epd(target_epd))
    }

    /// Convert `(amount, currency)` at `ts_epoch_s` into normalized Exalted Orbs while rejecting
    /// sub-1-Exalt dust listings (`price_div < 1.0 / obs_epd`) and non-main dust currencies
    /// (`transmute`/`aug`/`regal`/`alch`/`chance`/`wisdom`) identically across train and eval (`k85`).
    pub fn convert_listing_to_ex_filtered(
        &self,
        amount: f64,
        currency: &str,
        ts_epoch_s: u64,
        target_epd: f64,
    ) -> Option<f64> {
        let price_div = self.convert_to_div(amount, currency, ts_epoch_s)?;
        let (_, obs_epd) = self.lookup(ts_epoch_s);
        if is_sub_exalt_dust_div(price_div, obs_epd) {
            return None;
        }
        Some(price_div * effective_epd(target_epd))
    }
}

/// Minimum valid market listing floor in Exalted Orbs at observation time (`>= 1.0 Exalt`).
/// Sub-1-Exalt dust listings (`1 transmute`, `1 aug`, `1 regal`, `1 alch`, `1 chance`, `1 wisdom`,
/// or fractional `< 1 ex` prices) are non-clearing noise that distort log-price residuals (`k85`).
const MIN_LISTING_PRICE_OBS_EX: f64 = 1.0;

/// True when a listing's Divine price at observation-time `obs_epd` is strictly below `1.0 Exalt`
/// (or non-positive / non-finite).
fn is_sub_exalt_dust_div(price_div: f64, obs_epd: f64) -> bool {
    let epd = effective_epd(obs_epd);
    !price_div.is_finite()
        || price_div <= 0.0
        || price_div * epd + 1e-9 < MIN_LISTING_PRICE_OBS_EX
}

/// Current schema version for `local_factor_model.json` and `model_overrides.json`.
pub const LOCAL_MODEL_SCHEMA_VERSION: u32 = 1;

/// Exponential time-decay half-life in seconds (`48h` = `172_800s`).
pub const LOCAL_MODEL_HALF_LIFE_SECS: f64 = 172_800.0;

/// Minimum confidence (`0..=100`) required for Stage A to serve `V3PriceSource::LocalModel`
/// directly without invoking `poe2price -m`.
pub const LOCAL_MODEL_HIGH_CONF_THRESHOLD: u32 = 75;

/// Maximum predicted Divine price for the `< 2ms` Stage A local fast path (`>= 5.0d` chase
/// items always cross-check against `poe2price -m` backup).
pub const LOCAL_MODEL_FAST_CAP_DIV: f64 = 5.0;

/// Minimum confidence (`0..=100`) required for Stage C craft-advisor synthesized outcomes to
/// evaluate locally without invoking `poe2price -m`.
pub const LOCAL_MODEL_OUTCOME_CONF_THRESHOLD: u32 = 70;

/// Canonical fallback key inside [`SlotFactorModel::base_ex_by_type`].
pub const DEFAULT_BASE_TYPE_KEY: &str = "__default__";

const MIN_LOG_MULT: f64 = -3.0; // ~0.05x
const MAX_LOG_MULT: f64 = 6.2; // ~492.7x
const MIN_BASE_EX: f64 = 0.2;
const MAX_BASE_EX: f64 = 50_000.0;
const MAX_STAT_WEIGHT: f64 = 40.0;

/// Canonical feature name, minimum sample support, and upper log-multiplier bound for the
/// `Item Level >= 82` breakpoint feature so sparse slots cannot invent a 4x-5x ilvl-82 jump
/// from a handful of expensive items (Bug 18).
pub(crate) const ILVL_82_FEAT: &str = "Item Level >= 82";
pub(crate) const ILVL_82_MIN_SAMPLES: u64 = 20;
pub(crate) const ILVL_82_MAX_LOG_MULT: f64 = 0.70; // <= ~2.01x

/// Minimum market-prototype depth required before a slot clears the 50% confidence gate (Bug 18).
const SPARSE_MARKET_SLOT_MIN_PROTOS: usize = 50;

/// Minimum `+1S` Exceptional-socket prototype count required before an Exceptional-socket query
/// clears the 50% confidence gate (Red Critic Iter 7 Critical #4).
const SPARSE_EXC_SOCKET_MIN_PROTOS: usize = 20;

/// Minimum unmatched positive-value affix `log_mult` sum on a candidate comp prototype (absent
/// from the query item) above which the comp is strictly stronger and MUST classify as `Ceil`
/// rather than `Floor` or `Near` (Bug 19A: `exp(0.65) ~= 1.92x` of unpaid mod value).
const COMP_EXTRA_POS_LIFT_CEIL_THRESH: f32 = 0.65;

fn default_schema_version() -> u32 {
    LOCAL_MODEL_SCHEMA_VERSION
}

fn effective_epd(ex_per_div: f64) -> f64 {
    if ex_per_div.is_finite() && ex_per_div > 0.0 {
        ex_per_div
    } else {
        250.0
    }
}

fn round_4dp(v: f64) -> f64 {
    if v.is_finite() {
        (v * 10_000.0).round() * 0.0001
    } else {
        0.0
    }
}

fn now_epoch_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn now_utc_string() -> String {
    Utc::now().format("%Y-%m-%dT%H:%M:%SZ").to_string()
}

fn decay_factor(last_seen_s: u64, now_s: u64) -> f64 {
    if last_seen_s == 0 || now_s <= last_seen_s {
        return 1.0;
    }
    let age_s = (now_s - last_seen_s) as f64;
    0.5_f64.powf(age_s / LOCAL_MODEL_HALF_LIFE_SECS)
}

/// Time-decayed EWMA statistic (`48h` half-life), storing human-readable `value` (e.g. Exalted Orbs).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct DecayedStat {
    #[serde(default)]
    pub value: f64,
    #[serde(default)]
    pub weight: f64,
    #[serde(default)]
    pub samples: u64,
    #[serde(default)]
    pub last_seen_epoch_s: u64,
}

impl DecayedStat {
    /// Update a strictly-positive price statistic in log-space with 48h exponential decay.
    pub fn observe_positive_log_ewma(&mut self, obs_val: f64, obs_weight: f64, now_s: u64) {
        if !obs_val.is_finite() || obs_val <= 0.0 || !obs_weight.is_finite() || obs_weight <= 0.0 {
            return;
        }
        let clamped_obs = obs_val.clamp(MIN_BASE_EX, MAX_BASE_EX);
        if self.samples == 0 || !self.value.is_finite() || self.value <= 0.0 {
            self.value = round_4dp(clamped_obs);
            self.weight = obs_weight.min(MAX_STAT_WEIGHT);
            self.samples = 1;
            self.last_seen_epoch_s = now_s;
            return;
        }
        let decay = decay_factor(self.last_seen_epoch_s, now_s);
        let eff_w = (self.weight * decay).max(0.0);
        let new_w = eff_w + obs_weight;
        let log_val = if new_w > 1e-9 {
            (self.value.ln() * eff_w + clamped_obs.ln() * obs_weight) / new_w
        } else {
            clamped_obs.ln()
        };
        self.value = round_4dp(log_val.exp().clamp(MIN_BASE_EX, MAX_BASE_EX));
        self.weight = round_4dp(new_w.min(MAX_STAT_WEIGHT));
        self.samples = self.samples.saturating_add(1);
        self.last_seen_epoch_s = now_s.max(self.last_seen_epoch_s);
    }

    /// Apply a bounded multiplicative log-space shift (`value *= exp(delta_log)`), decaying old
    /// weight by the 48h half-life first so live-comp updates never defeat exponential time decay.
    pub fn apply_log_step(&mut self, delta_log: f64, now_s: u64) {
        if !delta_log.is_finite() || !self.value.is_finite() || self.value <= 0.0 {
            return;
        }
        let decay = decay_factor(self.last_seen_epoch_s, now_s);
        self.weight = round_4dp((self.weight * decay).clamp(0.5, MAX_STAT_WEIGHT));
        let shifted = (self.value.ln() + delta_log)
            .exp()
            .clamp(MIN_BASE_EX, MAX_BASE_EX);
        self.value = round_4dp(shifted);
        self.samples = self.samples.saturating_add(1);
        self.last_seen_epoch_s = now_s.max(self.last_seen_epoch_s);
    }
}

/// One quantized roll bucket on a modifier's multiplicative curve.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ModRollKnot {
    pub roll: f64,
    pub log_mult: f64,
    pub weight: f64,
    pub samples: u64,
    pub last_seen_epoch_s: u64,
}

impl ModRollKnot {
    fn observe(&mut self, obs_log_mult: f64, obs_weight: f64, now_s: u64) {
        if !obs_log_mult.is_finite() || !obs_weight.is_finite() || obs_weight <= 0.0 {
            return;
        }
        let clamped_log = obs_log_mult.clamp(MIN_LOG_MULT, MAX_LOG_MULT);
        if self.samples == 0 {
            self.log_mult = round_4dp(clamped_log);
            self.weight = round_4dp(obs_weight.min(MAX_STAT_WEIGHT));
            self.samples = 1;
            self.last_seen_epoch_s = now_s;
            return;
        }
        let decay = decay_factor(self.last_seen_epoch_s, now_s);
        let eff_w = (self.weight * decay).max(0.0);
        let new_w = eff_w + obs_weight;
        let next_log = if new_w > 1e-9 {
            (self.log_mult * eff_w + clamped_log * obs_weight) / new_w
        } else {
            clamped_log
        };
        self.log_mult = round_4dp(next_log.clamp(MIN_LOG_MULT, MAX_LOG_MULT));
        self.weight = round_4dp(new_w.min(MAX_STAT_WEIGHT));
        self.samples = self.samples.saturating_add(1);
        self.last_seen_epoch_s = now_s.max(self.last_seen_epoch_s);
    }
}

/// Piecewise-linear roll-dependent log-multiplier curve for one normalized modifier key.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ModFactorCurve {
    #[serde(default)]
    pub knots: Vec<ModRollKnot>,
    #[serde(default)]
    pub total_samples: u64,
    #[serde(default)]
    pub last_seen_epoch_s: u64,
}

impl ModFactorCurve {
    /// Update the quantized roll bucket for `roll` with a time-decayed EWMA of `log_mult`.
    pub fn observe(&mut self, roll: f64, log_mult: f64, obs_weight: f64, now_s: u64) {
        if !roll.is_finite() || !log_mult.is_finite() || !obs_weight.is_finite() || obs_weight <= 0.0
        {
            return;
        }
        let q_roll = quantize_roll(roll);
        if let Some(knot) = self
            .knots
            .iter_mut()
            .find(|k| (k.roll - q_roll).abs() < 1e-6)
        {
            knot.observe(log_mult, obs_weight, now_s);
        } else {
            let mut knot = ModRollKnot {
                roll: q_roll,
                log_mult: 0.0,
                weight: 0.0,
                samples: 0,
                last_seen_epoch_s: 0,
            };
            knot.observe(log_mult, obs_weight, now_s);
            self.knots.push(knot);
            self.knots.sort_by(|a, b| a.roll.total_cmp(&b.roll));
        }
        self.total_samples = self.total_samples.saturating_add(1);
        self.last_seen_epoch_s = now_s.max(self.last_seen_epoch_s);
    }

    /// Evaluate `(log_mult, roll_freshness_factor)` at `roll` via piecewise-linear interpolation
    /// between adjacent knots and gentle clamped extrapolation at the ends.
    pub fn eval(&self, roll: f64) -> Option<(f64, f64)> {
        if self.knots.is_empty() || !roll.is_finite() {
            return None;
        }
        if self.knots.len() == 1 {
            let k = &self.knots[0];
            let denom = k.roll.abs().max(5.0);
            let rel_dist = ((roll - k.roll).abs() / denom).clamp(0.0, 2.0);
            let freshness = (1.0 - 0.12 * rel_dist).clamp(0.78, 1.0);
            let log_m = if k.roll > 0.0 && k.log_mult > 0.0 && roll >= 0.0 && roll < k.roll {
                let ratio = (roll / k.roll).clamp(0.0, 1.0);
                k.log_mult * ratio * ratio
            } else {
                k.log_mult
            };
            return Some((log_m.clamp(MIN_LOG_MULT, MAX_LOG_MULT), freshness));
        }

        let first = &self.knots[0];
        let last = &self.knots[self.knots.len() - 1];

        if roll <= first.roll {
            let next = &self.knots[1];
            let dx = (next.roll - first.roll).max(1e-6);
            let slope = (next.log_mult - first.log_mult) / dx;
            let extrap = (0.35 * slope * (roll - first.roll)).clamp(-0.35, 0.35);
            let tangent_log_m = first.log_mult + extrap;
            let log_m =
                if first.roll > 0.0 && first.log_mult > 0.0 && roll >= 0.0 && roll < first.roll {
                    // Anchor positive quantitative curves at the physical zero-roll origin `(0, 0)`
                    // with convex (quadratic) decay so low-tier rolls below the lowest observed
                    // knot (e.g. T8 +7% Resistance when training knots start at +14%..+20%) never
                    // inherit a flat mid-tier or PAVA-plateau multiplier.
                    let ratio = (roll / first.roll).clamp(0.0, 1.0);
                    let origin_log_m = first.log_mult * ratio * ratio;
                    tangent_log_m.max(0.0).min(origin_log_m)
                } else {
                    tangent_log_m
                }
                .clamp(MIN_LOG_MULT, MAX_LOG_MULT);
            let denom = first.roll.abs().max(5.0);
            let rel_dist = ((first.roll - roll) / denom).clamp(0.0, 2.0);
            let freshness = (1.0 - 0.10 * rel_dist).clamp(0.80, 1.0);
            return Some((log_m, freshness));
        }

        if roll >= last.roll {
            let prev = &self.knots[self.knots.len() - 2];
            let dx = (last.roll - prev.roll).max(1e-6);
            let slope = (last.log_mult - prev.log_mult) / dx;
            let extrap = (0.35 * slope * (roll - last.roll)).clamp(-0.35, 0.35);
            let log_m = (last.log_mult + extrap).clamp(MIN_LOG_MULT, MAX_LOG_MULT);
            let denom = last.roll.abs().max(5.0);
            let rel_dist = ((roll - last.roll) / denom).clamp(0.0, 2.0);
            let freshness = (1.0 - 0.10 * rel_dist).clamp(0.80, 1.0);
            return Some((log_m, freshness));
        }

        for pair in self.knots.windows(2) {
            let (k0, k1) = (&pair[0], &pair[1]);
            if roll >= k0.roll && roll <= k1.roll {
                let dx = k1.roll - k0.roll;
                let t = if dx.abs() > 1e-9 {
                    ((roll - k0.roll) / dx).clamp(0.0, 1.0)
                } else {
                    0.0
                };
                let log_m = (k0.log_mult + t * (k1.log_mult - k0.log_mult))
                    .clamp(MIN_LOG_MULT, MAX_LOG_MULT);
                return Some((log_m, 1.0));
            }
        }

        Some((last.log_mult.clamp(MIN_LOG_MULT, MAX_LOG_MULT), 0.9))
    }

    /// Shift the nearest knot to `roll` by bounded `delta_log` (used by live Trade2 comp updates).
    fn apply_nearest_log_step(&mut self, roll: f64, delta_log: f64, now_s: u64) {
        if self.knots.is_empty() || !roll.is_finite() || !delta_log.is_finite() {
            return;
        }
        let mut best_idx = 0usize;
        let mut best_dist = f64::INFINITY;
        for (idx, k) in self.knots.iter().enumerate() {
            let d = (k.roll - roll).abs();
            if d < best_dist {
                best_dist = d;
                best_idx = idx;
            }
        }
        let step = delta_log.clamp(-0.30, 0.30);
        let knot = &mut self.knots[best_idx];
        let decay = decay_factor(knot.last_seen_epoch_s, now_s);
        knot.weight = round_4dp((knot.weight * decay).clamp(0.5, MAX_STAT_WEIGHT));
        knot.log_mult = round_4dp((knot.log_mult + step).clamp(MIN_LOG_MULT, MAX_LOG_MULT));
        knot.samples = knot.samples.saturating_add(1);
        knot.last_seen_epoch_s = now_s.max(knot.last_seen_epoch_s);
        self.total_samples = self.total_samples.saturating_add(1);
        self.last_seen_epoch_s = now_s.max(self.last_seen_epoch_s);
    }
}

/// Data-driven profitable crafting archetype discovered purely from a slot's top-quartile
/// market listings and `poe2db_1_0.json` modifier families (zero hardcoded slot/family lists).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct LearnedCraftArchetype {
    /// Minimum rune sockets required (`2` for exceptional 2S+ markets vs `0` for normal).
    #[serde(default)]
    pub min_sockets: u8,
    /// 2–3 target `(side, poe2db_family, max_tier)` tuples (`max_tier == 0` = any tier).
    #[serde(default)]
    pub target_families: Vec<(String, String, u8)>,
    /// Median price of matching top-quartile listings in Divine Orbs.
    #[serde(default)]
    pub market_price_div: f64,
    /// Median price of clean/low-value crafting bases with `>= min_sockets` in Divine Orbs.
    #[serde(default)]
    pub base_cost_div: f64,
    /// Number of top-quartile listings supporting this archetype.
    #[serde(default)]
    pub support: usize,
}

/// Lazy `O(1)` case-insensitive mod-key lookup index (`lowercase -> exact BTreeMap key`) with
/// automatic length-signature guard against direct `pub` field mutations in tests.
#[derive(Default)]
struct LazySlotIndex(OnceLock<(usize, HashMap<String, String>)>);

impl Clone for LazySlotIndex {
    fn clone(&self) -> Self {
        Self(OnceLock::new())
    }
}

impl PartialEq for LazySlotIndex {
    fn eq(&self, _other: &Self) -> bool {
        true
    }
}

impl std::fmt::Debug for LazySlotIndex {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("LazySlotIndex(..)")
    }
}

/// Lazy `O(1)` cross-slot inverted index (`mod_key.to_ascii_lowercase() -> Vec<(slot_key, exact_key)>`)
/// for curves with `total_samples >= 4`, turning `cross_slot_median_log_mult` misses from
/// `O(N_slots * M_mods)` linear scans into a single `~15ns` hash lookup.
type CrossSlotModMap = HashMap<String, Vec<(String, String)>>;

#[derive(Default)]
struct LazyCrossSlotIndex(OnceLock<(usize, usize, CrossSlotModMap)>);

impl Clone for LazyCrossSlotIndex {
    fn clone(&self) -> Self {
        Self(OnceLock::new())
    }
}

impl PartialEq for LazyCrossSlotIndex {
    fn eq(&self, _other: &Self) -> bool {
        true
    }
}

impl std::fmt::Debug for LazyCrossSlotIndex {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("LazyCrossSlotIndex(..)")
    }
}

/// Stack-allocated ASCII lowercase helper avoiding heap allocation on the `<= 160` byte hot path.
#[inline]
fn with_ascii_lower<R>(s: &str, f: impl FnOnce(&str) -> R) -> R {
    let bytes = s.as_bytes();
    if bytes.len() <= 160 && bytes.is_ascii() {
        let mut buf = [0u8; 160];
        for (dst, &src) in buf.iter_mut().zip(bytes.iter()) {
            *dst = src.to_ascii_lowercase();
        }
        let lower = std::str::from_utf8(&buf[..bytes.len()]).unwrap_or("");
        f(lower)
    } else {
        let owned = s.to_ascii_lowercase();
        f(&owned)
    }
}

/// Learned base-intercept, modifier factor curves, optional interaction-aware GBDT regressor,
/// discovered profitable craft archetypes, and training-fold Comp-Bracketing prototypes for a
/// single PoE2 item slot.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct SlotFactorModel {
    #[serde(default)]
    pub base_ex_by_type: BTreeMap<String, DecayedStat>,
    #[serde(default)]
    pub mods: BTreeMap<String, ModFactorCurve>,
    #[serde(default)]
    pub rolling_abs_log_err: f64,
    #[serde(default)]
    pub eval_count: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gbdt: Option<SlotGbdtModel>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub archetypes: Vec<LearnedCraftArchetype>,
    /// Empirical training-fold log-Exalted price quantiles `(p50, p75, p85, p95)` used for
    /// zero-hardcoding, data-driven upper-tail liquidity calibration and explainability.
    #[serde(default)]
    pub train_log_p50: f64,
    #[serde(default)]
    pub train_log_p75: f64,
    #[serde(default)]
    pub train_log_p85: f64,
    #[serde(default)]
    pub train_log_p95: f64,
    /// Per-slot deduplicated base-type table indexed by [`CompPrototype::base_type_id`].
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub comp_base_types: Vec<String>,
    /// Per-slot deduplicated normalized feature vocabulary indexed by [`CompPrototype::val_feats`].
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub comp_feature_vocab: Vec<String>,
    /// Compact training-fold market comp prototypes (strictly 0% test/Ange leakage).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub comp_prototypes: Vec<CompPrototype>,
    /// Causally measured training-fold regime drift (`|mean_resid(<=48h) - mean_resid(>48h)|`)
    /// powering adaptive drift-triggered comp recency half-life (`M4b`).
    #[serde(default)]
    pub slot_drift_abs: f32,
    #[serde(skip)]
    mod_lower_idx: LazySlotIndex,
    #[serde(skip)]
    comp_idx: LazyCompIndex,
}

impl SlotFactorModel {
    /// Exact-case fast-path (`O(log n)`) modifier curve lookup, falling back to an `O(1)` lazy
    /// ASCII-lowercase index so ALL-CAPS WinRT OCR unveil lines (e.g. `"+# TO DEXTERITY"`) and
    /// misses never linearly scan `self.mods`.
    pub fn get_mod_curve(&self, mod_key: &str) -> Option<(&str, &ModFactorCurve)> {
        if let Some((k, v)) = self.mods.get_key_value(mod_key) {
            return Some((k.as_str(), v));
        }
        if self.mods.is_empty() {
            return None;
        }
        let (cached_len, map) = self.mod_lower_idx.0.get_or_init(|| {
            let mut m = HashMap::with_capacity(self.mods.len());
            for k in self.mods.keys() {
                m.entry(k.to_ascii_lowercase()).or_insert_with(|| k.clone());
            }
            (self.mods.len(), m)
        });
        if *cached_len == self.mods.len() {
            let canon = with_ascii_lower(mod_key, |low| map.get(low));
            return canon.and_then(|ck| self.mods.get_key_value(ck.as_str()).map(|(k, v)| (k.as_str(), v)));
        }
        self.mods
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(mod_key))
            .map(|(k, v)| (k.as_str(), v))
    }

    fn get_mod_curve_mut(&mut self, mod_key: &str) -> Option<&mut ModFactorCurve> {
        if self.mods.contains_key(mod_key) {
            return self.mods.get_mut(mod_key);
        }
        let matched = self
            .mods
            .keys()
            .find(|k| k.eq_ignore_ascii_case(mod_key))
            .cloned()?;
        self.mods.get_mut(&matched)
    }

    fn get_or_insert_mod_curve_mut(&mut self, mod_key: &str) -> &mut ModFactorCurve {
        if self.mods.contains_key(mod_key) {
            return self.mods.entry(mod_key.to_string()).or_default();
        }
        if let Some(existing) = self
            .mods
            .keys()
            .find(|k| k.eq_ignore_ascii_case(mod_key))
            .cloned()
        {
            return self.mods.entry(existing).or_default();
        }
        self.mod_lower_idx = LazySlotIndex::default();
        self.mods.entry(mod_key.to_string()).or_default()
    }

    fn record_eval_error(&mut self, abs_log_err: f64) {
        if !abs_log_err.is_finite() || abs_log_err < 0.0 {
            return;
        }
        let clamped = abs_log_err.min(2.5);
        if self.eval_count == 0 {
            self.rolling_abs_log_err = round_4dp(clamped);
        } else {
            self.rolling_abs_log_err =
                round_4dp(0.15 * clamped + 0.85 * self.rolling_abs_log_err);
        }
        self.eval_count = self.eval_count.saturating_add(1);
    }
}

/// Root per-league self-learning local factor model (`local_factor_model.json`).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct LocalFactorModel {
    #[serde(default = "default_schema_version")]
    pub schema_version: u32,
    #[serde(default)]
    pub league: String,
    #[serde(default)]
    pub updated_at_utc: String,
    #[serde(default)]
    pub total_poe2price_obs: u64,
    #[serde(default)]
    pub total_live_comp_obs: u64,
    /// Empirically estimated within-query Trade2 ask-price staleness slope
    /// `d(ln price_ex) / d(ln(1 + unsold_age_days))` learned from training queries.
    #[serde(default)]
    pub ask_staleness_slope: f64,
    #[serde(default)]
    pub slots: BTreeMap<String, SlotFactorModel>,
    #[serde(skip)]
    cross_slot_idx: LazyCrossSlotIndex,
}

/// Explicit multi-mod / numeric-threshold synergy multiplier rule inside `model_overrides.json`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct SynergyOverride {
    pub slot: String,
    #[serde(default)]
    pub required_mods: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base_type_contains: Option<String>,
    /// Minimum numeric feature roll thresholds (e.g. `{"Energy Shield: #": 1000.0, "+#% to Chaos Resistance": 20.0}`).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub min_features: BTreeMap<String, f64>,
    /// Maximum numeric feature roll thresholds (absent feature counts as `0.0`).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub max_features: BTreeMap<String, f64>,
    pub multiplier: f64,
    #[serde(default)]
    pub note: String,
}

/// Human/agent-editable overrides file (`model_overrides.json`).
///
/// **INVARIANT:** Online updates (`observe_poe2price` / `observe_live_comps`) NEVER modify or
/// overwrite `model_overrides.json`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ModelOverridesFile {
    #[serde(default = "default_schema_version")]
    pub schema_version: u32,
    #[serde(default)]
    pub slot_base_mult: BTreeMap<String, BTreeMap<String, f64>>,
    #[serde(default)]
    pub mod_mult_overrides: BTreeMap<String, BTreeMap<String, f64>>,
    #[serde(default)]
    pub synergy_rules: Vec<SynergyOverride>,
}

impl Default for ModelOverridesFile {
    fn default() -> Self {
        Self {
            schema_version: LOCAL_MODEL_SCHEMA_VERSION,
            slot_base_mult: BTreeMap::new(),
            mod_mult_overrides: BTreeMap::new(),
            synergy_rules: Vec::new(),
        }
    }
}

impl ModelOverridesFile {
    /// Total number of configured override entries across base mults, mod mults, and synergy rules.
    pub fn total_overrides(&self) -> usize {
        let base_n: usize = self.slot_base_mult.values().map(BTreeMap::len).sum();
        let mod_n: usize = self.mod_mult_overrides.values().map(BTreeMap::len).sum();
        base_n + mod_n + self.synergy_rules.len()
    }
}

/// One append-only local-vs-teacher observation line stored in `model_observations.jsonl`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ModelObservationRecord {
    pub timestamp_utc: String,
    pub item_hash: String,
    pub slot_key: String,
    pub base_type: String,
    pub item_name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub local_pred_ex: Option<f64>,
    #[serde(default)]
    pub local_conf: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub poe2price_ex: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub live_comps_fair_ex: Option<f64>,
    #[serde(default)]
    pub live_comps_count: usize,
    #[serde(default)]
    pub mod_keys: Vec<String>,
}

fn default_liquidity_factor() -> f64 {
    1.0
}

/// Prediction returned in `< 0.5ms` by [`LocalFactorModel::predict_item_local`].
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct LocalModelPrediction {
    pub price_ex: f64,
    pub price_div: f64,
    pub low_div: f64,
    pub high_div: f64,
    pub confidence: u32,
    pub mod_factors: Vec<Poe2PriceModFactor>,
    pub unseen_mods: Vec<String>,
    /// Data-driven liquidity / sell-through multiplier in `(0.0, 1.0]` applied to raw asking-price
    /// estimates (`1.0` = liquid slot bulk; `< 1.0` = thin upper-tail survivor-bias discount).
    #[serde(default = "default_liquidity_factor")]
    pub liquidity_factor: f64,
    /// Human-readable explanation of any liquidity adjustment for Outcome #5 explainability.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub liquidity_note: Option<String>,
    /// Explainable offline Comp-Bracketing summary (`Floor` / `Near` / `Ceiling`) when the slot
    /// carries training-fold market prototypes (`k81`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub comp_bracket: Option<CompBracketSummary>,
}

impl Default for LocalModelPrediction {
    fn default() -> Self {
        Self {
            price_ex: 0.0,
            price_div: 0.0,
            low_div: 0.0,
            high_div: 0.0,
            confidence: 0,
            mod_factors: Vec::new(),
            unseen_mods: Vec::new(),
            liquidity_factor: 1.0,
            liquidity_note: None,
            comp_bracket: None,
        }
    }
}

impl LocalModelPrediction {
    /// Convert this local prediction into a [`Poe2PriceEstimate`] so downstream `mod_factors`
    /// algebra (`RemoveModFactor` / `RelativeToAnchor`) and `F9` live comps work identically.
    pub fn to_poe2price_estimate(
        &self,
        league: &str,
        item_hash: &str,
        item_name: &str,
        ex_per_div: f64,
    ) -> Poe2PriceEstimate {
        let epd = effective_epd(ex_per_div);
        Poe2PriceEstimate {
            schema_version: POE2PRICE_SCHEMA_VERSION,
            league: league.trim().to_string(),
            item_hash: item_hash.trim().to_string(),
            item_name: item_name.trim().to_string(),
            price_ex: round_4dp(self.price_ex),
            low_ex: round_4dp(self.low_div * epd),
            high_ex: round_4dp(self.high_div * epd),
            price_div: round_4dp(self.price_div),
            low_div: round_4dp(self.low_div),
            high_div: round_4dp(self.high_div),
            confidence: self.confidence,
            mod_factors: self.mod_factors.clone(),
            unseen_mods: self.unseen_mods.clone(),
            fetched_at_utc: now_utc_string(),
            fetched_at_epoch_s: now_epoch_secs(),
            from_cache: true,
        }
    }
}

/// Summary returned by [`seed_local_model_from_caches`].
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LocalModelSeedSummary {
    pub poe2price_seeded: usize,
    pub live_comps_seeded: usize,
    #[serde(default)]
    pub live_surface_seeded: usize,
    #[serde(default)]
    pub ange_sales_seeded: usize,
    pub slots_learned: usize,
    pub mod_curves: usize,
}

/// One ground-truth market observation (live Trade2 listing or completed Ange sale)
/// used to fit a slot's native log-linear factor model with zero third-party ML dependency.
#[derive(Clone, Debug)]
pub struct SlotTrainingExample {
    pub base_type: String,
    pub price_ex: f64,
    pub features: Vec<(String, f64)>,
    pub sample_weight: f64,
    pub timestamp_s: u64,
}

/// Quantize a numeric roll into clean, compact buckets:
/// - integers for `|roll| <= 15`
/// - step `5` for `16..=100`
/// - step `25` for `101..=500`
/// - step `50` for `> 500`
pub fn quantize_roll(roll: f64) -> f64 {
    if !roll.is_finite() {
        return 0.0;
    }
    let a = roll.abs();
    let sign = if roll < 0.0 { -1.0 } else { 1.0 };
    let q = if a <= 15.0 {
        a.round()
    } else if a <= 100.0 {
        (a / 5.0).round() * 5.0
    } else if a <= 500.0 {
        (a / 25.0).round() * 25.0
    } else {
        (a / 50.0).round() * 50.0
    };
    sign * q
}

fn strip_trailing_clipboard_tags(raw: &str) -> String {
    let mut cur = raw.trim().to_string();
    loop {
        let low = cur.to_ascii_lowercase();
        let mut cut: Option<usize> = None;
        for suffix in [
            "(augmented)",
            "(implicit)",
            "(imp)",
            "(enchant)",
            "(fractured)",
            "(frac)",
            "(desecrated)",
            "(desec)",
            "(crafted)",
            "(craft)",
            "(rune)",
            "(unmet)",
            "— unscalable value",
            "– unscalable value",
            "- unscalable value",
            "(unscalable value)",
        ] {
            if low.ends_with(suffix) {
                cut = Some(cur.len().saturating_sub(suffix.len()));
                break;
            }
        }
        if let Some(pos) = cut {
            cur.truncate(pos);
            cur = cur.trim_end().to_string();
        } else {
            break;
        }
    }
    cur
}

fn is_inline_roll_range(inner: &str) -> bool {
    inner.chars().any(|c| c.is_ascii_digit())
        && inner
            .chars()
            .all(|c| c.is_ascii_digit() || matches!(c, '.' | '-' | '–' | '—' | '+' | ' '))
}

fn strip_inline_roll_ranges(s: &str) -> String {
    let bytes = s.as_bytes();
    let n = bytes.len();
    let mut out = String::with_capacity(n);
    let mut i = 0usize;
    while i < n {
        if bytes[i] == b'('
            && i > 0
            && (bytes[i - 1].is_ascii_digit() || bytes[i - 1] == b'%')
            && let Some(rel_end) = s[i + 1..].find(')')
        {
            let inner = &s[i + 1..i + 1 + rel_end];
            if is_inline_roll_range(inner) {
                i += rel_end + 2;
                continue;
            }
        }
        if let Some(ch) = s[i..].chars().next() {
            out.push(ch);
            i += ch.len_utf8();
        } else {
            break;
        }
    }
    out
}

/// Normalize a PoE2 modifier or header stat string into `(mod_key, primary_roll)`:
/// - Strips clipboard tags `(augmented)`, `(implicit)`, `(desecrated)`, `(crafted)`, `(fractured)`,
///   `(rune)`, `(enchant)`, inline `(lo-hi)` roll ranges, and `[Tag|Label]` markup.
/// - Replaces numeric tokens with `#`.
/// - Extracts the numeric roll (or arithmetic mean of `lo to hi` / `lo-hi` pairs; `1.0` for
///   numberless boolean/presence mods).
///
/// Examples:
/// - `"+45 to Spirit"` -> `("+# to Spirit", 45.0)`
/// - `"Energy Shield: 326 (augmented)"` -> `("Energy Shield: #", 326.0)`
/// - `"Minions have 56% increased Critical Hit Chance"` -> `("Minions have #% increased Critical Hit Chance", 56.0)`
/// - `"Adds 14 to 28 Physical Damage to Attacks"` -> `("Adds # to # Physical Damage to Attacks", 21.0)`
pub fn normalize_mod_key_and_roll(raw: &str) -> (String, f64) {
    let no_markup = strip_poe2_markup(raw);
    let no_tags = strip_trailing_clipboard_tags(&no_markup);
    let cleaned = strip_inline_roll_ranges(&no_tags);

    let bytes = cleaned.as_bytes();
    let n = bytes.len();
    let mut key = String::with_capacity(n);
    let mut nums: Vec<f64> = Vec::new();
    let mut i = 0usize;
    let mut last_was_space = false;

    while i < n {
        if bytes[i].is_ascii_digit() {
            let start = i;
            let mut has_dot = false;
            while i < n {
                if bytes[i].is_ascii_digit() {
                    i += 1;
                } else if bytes[i] == b'.'
                    && !has_dot
                    && i + 1 < n
                    && bytes[i + 1].is_ascii_digit()
                {
                    has_dot = true;
                    i += 1;
                } else {
                    break;
                }
            }
            if let Ok(v) = cleaned[start..i].parse::<f64>()
                && v.is_finite()
            {
                nums.push(v);
            }
            key.push('#');
            last_was_space = false;
        } else if let Some(ch) = cleaned[i..].chars().next() {
            i += ch.len_utf8();
            if ch.is_whitespace() {
                if !last_was_space && !key.is_empty() {
                    key.push(' ');
                    last_was_space = true;
                }
            } else {
                key.push(ch);
                last_was_space = false;
            }
        } else {
            break;
        }
    }

    let (trimmed_key, forced_singular_roll) = match key.trim() {
        "Has # Charm Slot" => ("Has # Charm Slots".to_string(), None),
        "Ritual Altars in Map allow rerolling Favours an additional time" => (
            "Ritual Altars in Map allow rerolling Favours # additional times".to_string(),
            Some(1.0),
        ),
        "Unstable Breaches in Map spawn an additional Rare Monster when Stabilised" => (
            "Unstable Breaches in Map spawn # additional Rare Monsters when Stabilised".to_string(),
            Some(1.0),
        ),
        "Map contains an additional Azmeri Spirit" => (
            "Map contains # additional Azmeri Spirits".to_string(),
            Some(1.0),
        ),
        "Map contains an additional Essence" => (
            "Map contains # additional Essences".to_string(),
            Some(1.0),
        ),
        "Map contains an additional Shrine" => (
            "Map contains # additional Shrines".to_string(),
            Some(1.0),
        ),
        "Map contains an additional Strongbox" => (
            "Map contains # additional Strongboxes".to_string(),
            Some(1.0),
        ),
        "Expeditions contain an Additional Verisium Sentry in Map" => (
            "Expeditions contain # Additional Verisium Sentries in Map".to_string(),
            Some(1.0),
        ),
        "Expeditions contain a buried Strongbox in Map" => (
            "Expeditions contain # buried Strongboxes in Map".to_string(),
            Some(1.0),
        ),
        "Expeditions contain a Vaal Relic in Map" => (
            "Expeditions contain # Vaal Relics in Map".to_string(),
            Some(1.0),
        ),
        "The first unearthed Runic Monster will be a Rare Monster in Map" => (
            "The first # unearthed Runic Monsters will be Rare Monsters in Map".to_string(),
            Some(1.0),
        ),
        other => (other.to_string(), None),
    };
    let roll = if let Some(sr) = forced_singular_roll {
        sr
    } else {
        match nums.len() {
            0 => 1.0,
            1 => nums[0],
            2 => (nums[0] + nums[1]) * 0.5,
            _ => nums.iter().sum::<f64>() / (nums.len() as f64),
        }
    };
    (trimmed_key, roll)
}

fn normalize_poe2price_factor_text(raw: &str) -> (String, f64) {
    if !raw.contains(';') {
        return normalize_mod_key_and_roll(raw);
    }
    let parts: Vec<(String, f64)> = raw
        .split(';')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(normalize_mod_key_and_roll)
        .filter(|(k, _)| !k.is_empty())
        .collect();
    let Some((first_key, first_roll)) = parts.first() else {
        return normalize_mod_key_and_roll(raw);
    };
    if parts.iter().all(|(k, _)| k.eq_ignore_ascii_case(first_key)) {
        // poe2price frequently emits duplicate pairs like "+44 to Spirit; +44 to Spirit" (same
        // single mod matched twice) OR additive hybrid+explicit pairs like "39% increased Energy
        // Shield; 91% increased Energy Shield" (sum = 130%, matching extract_model_features).
        let roll = if parts.len() == 2 && (parts[0].1 - parts[1].1).abs() < 1e-6 {
            *first_roll
        } else {
            parts.iter().map(|(_, r)| *r).sum()
        };
        return (first_key.clone(), roll);
    }
    normalize_mod_key_and_roll(raw)
}

/// True when a modifier line is an unrevealed veil / Forgemark / Bloodmark placeholder
/// (e.g. `"Greater Forgemark — Unscalable Value"`, `"Perfect Forgemark"`, `"Bloodmarked by Eldra"`,
/// `"Desecrated Prefix"`, `"Veiled Suffix"`). Unrevealed placeholders are NOT real rolled affixes
/// and must NEVER be emitted as valuation features or counted in `__affix_count__`.
pub fn is_unrevealed_placeholder_mod(text: &str) -> bool {
    let low = text.trim().to_ascii_lowercase();
    if low.is_empty() {
        return false;
    }
    low.starts_with("desecrated ")
        || low.contains("forgemark")
        || low.contains("bloodmark")
        || low.contains("unrevealed")
        || low.starts_with("veiled ")
        || low == "veiled"
}

fn is_pseudo_or_template_factor(text: &str) -> bool {
    let t = text.trim();
    if t.is_empty() || is_unrevealed_placeholder_mod(t) {
        return true;
    }
    let low = t.to_ascii_lowercase();
    if low.starts_with("pseudo_") || (low.starts_with("__") && low.ends_with("__")) {
        return true;
    }
    // Raw template lines emitted by poe2price (e.g. "# to maximum Energy Shield (Local)") have `#`
    // and no actual rolled digits.
    if t.contains('#') && !t.chars().any(|c| c.is_ascii_digit()) {
        return true;
    }
    false
}

fn is_high_leverage_mod_key(mod_key: &str) -> bool {
    let low = mod_key.to_ascii_lowercase();
    low.contains("level of all ")
        || (low.contains("to spirit") && !low.contains("increased"))
        || low.contains("increased movement speed")
        || low.contains("effect of socketed augment")
        || low.contains("to maximum quality")
        || low.contains("more spell damage")
        || low.contains("minions have")
        || low.contains("minions deal")
        || low.contains("rarity of items found")
        || low.contains("chaos resistance")
        || low.contains("critical hit chance")
        || low.contains("critical damage bonus")
}

fn is_specific_spell_skill_level_key(mod_key: &str) -> bool {
    let low = mod_key.to_ascii_lowercase();
    low.starts_with("+# to level of all ")
        && low.ends_with(" spell skills")
        && low != "+# to level of all spell skills"
}

fn parse_live_surface_dps_token(token: &str) -> Option<f64> {
    let t = token.trim();
    let bytes = t.as_bytes();
    let mut i = 0usize;
    let mut has_dot = false;
    while i < bytes.len() {
        if bytes[i].is_ascii_digit() {
            i += 1;
        } else if bytes[i] == b'.' && !has_dot && i + 1 < bytes.len() && bytes[i + 1].is_ascii_digit()
        {
            has_dot = true;
            i += 1;
        } else {
            break;
        }
    }
    if i == 0 {
        return None;
    }
    let rest = t[i..].trim_start();
    if rest.get(..3).is_some_and(|p| p.eq_ignore_ascii_case("dps")) {
        let after = rest.as_bytes().get(3).copied();
        if after.is_none() || after == Some(b' ') || after == Some(b'(') {
            return t[..i].parse::<f64>().ok().filter(|v| v.is_finite() && *v > 0.0);
        }
    }
    None
}

/// PoE2 1.0 normal maximum rune sockets for a slot (`2` on Body Armour & 2H Weapons, `1` on
/// 1H Weapons / Helmets / Gloves / Boots / Focus / Shields / Bucklers, `0` on Jewellery / Quivers /
/// Jewels). Delegates to [`poe2_craft_solver::normal_max_sockets`] as the single source of truth.
fn normal_max_sockets(slot_key: &str) -> u8 {
    poe2_craft_solver::normal_max_sockets(slot_key)
}

/// Extract the exact normalized `(mod_key, roll)` feature set for a PoE2 item, combining
/// defence/weapon-DPS/quality/exceptional-socket/rarity header features (`Energy Shield: #`,
/// `Armour: #`, `Evasion Rating: #`, `Weapon DPS: #`, `Quality: +#%`, `Rune Sockets: #` when
/// above normal max sockets) and every explicit/implicit/desecrated/crafted/rune modifier line.
pub fn extract_model_features(item_text: &str, parsed: &ParsedItem) -> Vec<(String, f64)> {
    let norm_text = normalize_ctrl_alt_c_for_poe2price(item_text);
    extract_model_features_from_norm(&norm_text, parsed)
}

fn extract_model_features_from_norm(norm_text: &str, parsed: &ParsedItem) -> Vec<(String, f64)> {
    let mut out: Vec<(String, f64)> = Vec::with_capacity(parsed.mods.len() + 10);

    // `out` typically holds `<= 16` items, so a zero-allocation `eq_ignore_ascii_case` linear scan
    // is substantially faster than allocating a `HashMap<String, usize>` + 14 lowercased `String`s
    // on every synthesized outcome prediction.
    let mut push_feat = |key: String, roll: f64| {
        if key.is_empty() || !roll.is_finite() {
            return;
        }
        if let Some(existing) = out.iter_mut().find(|(k, _)| k.eq_ignore_ascii_case(&key)) {
            // If the exact same normalized feature appears twice (e.g. hybrid, implicit+explicit,
            // or an ALL-CAPS OCR unveil option matching an existing mod), accumulate rolls cleanly.
            existing.1 += roll;
        } else {
            out.push((key, roll));
        }
    };

    // 1. Header features (defences, weapon DPS, Sceptre header Spirit, quality, sockets, non-Rare rarity)
    if parsed.energy_shield > 0 {
        push_feat("Energy Shield: #".to_string(), parsed.energy_shield as f64);
    }
    if parsed.armour > 0 {
        push_feat("Armour: #".to_string(), parsed.armour as f64);
    }
    if parsed.evasion > 0 {
        push_feat("Evasion Rating: #".to_string(), parsed.evasion as f64);
    }
    if parsed.total_dps.is_finite() && parsed.total_dps > 0.0 {
        push_feat("Weapon DPS: #".to_string(), parsed.total_dps.round());
    }
    let mut header_spirit = 0.0_f64;
    for line in norm_text.lines().take(24) {
        let t = line.trim();
        if let Some(rest) = t.strip_prefix("Spirit:") {
            let (_, sr) = normalize_mod_key_and_roll(rest.trim());
            if sr.is_finite() && sr > 0.0 {
                header_spirit = sr;
                break;
            }
        }
    }
    if header_spirit > 0.0 {
        push_feat("+# to Spirit".to_string(), header_spirit);
    }
    let has_defence_header =
        parsed.energy_shield > 0 || parsed.armour > 0 || parsed.evasion > 0;
    let has_weapon_dps_header = parsed.total_dps.is_finite() && parsed.total_dps > 0.0;
    if parsed.quality > 0
        && ((!has_defence_header && !has_weapon_dps_header) || parsed.quality > 20)
    {
        // Unify all Quality headers (`Quality: +20%`, `Quality (Minion Modifiers): +60%`,
        // `Quality (Caster Modifiers): +34%`) onto `"Quality: +#%"` so clipboard items match
        // `live_surface_*.json` 1-to-1; the catalyst family itself is already reflected in the
        // scaled modifier rolls.
        push_feat("Quality: +#%".to_string(), parsed.quality as f64);
    }
    let (exc_socks_opt, eff_socks_opt) = comp_policy::resolve_item_socket_features(parsed);
    if let Some(v) = exc_socks_opt {
        push_feat(GBDT_EXC_SOCKETS_FEAT.to_string(), v);
    }
    if let Some(v) = eff_socks_opt {
        push_feat("Rune Sockets: #".to_string(), v);
    }
    if parsed.rarity.eq_ignore_ascii_case("normal") {
        push_feat("Item Rarity: Normal".to_string(), 1.0);
    } else if parsed.rarity.eq_ignore_ascii_case("magic") {
        push_feat("Item Rarity: Magic".to_string(), 1.0);
    }
    if parsed.ilvl >= 82 {
        push_feat("Item Level >= 82".to_string(), 1.0);
    }
    let uses_rem = parsed.uses_remaining.or_else(|| {
        parsed
            .implicits
            .iter()
            .find_map(|imp| poe2_craft_solver::extract_uses_remaining(imp))
    });
    if let Some(u) = uses_rem {
        push_feat("Uses Remaining: #".to_string(), f64::from(u));
    }

    // 2. Implicit, rune, and explicit/desecrated/crafted/fractured modifiers
    let is_tablet_item = poe2_craft_solver::is_tablet_slot_key(&parsed.slot_key);
    let mut max_specific_spell_level = 0.0_f64;
    for imp in &parsed.implicits {
        let trimmed = imp.trim();
        if trimmed.is_empty() {
            continue;
        }
        for sub in trimmed.split(" + ").flat_map(str::lines) {
            let part = sub.trim();
            if part.is_empty() {
                continue;
            }
            if is_tablet_item {
                let p_low = part.to_ascii_lowercase();
                if p_low.contains("uses remaining")
                    || p_low.contains("use remaining")
                    || (p_low.starts_with("adds ") && p_low.ends_with(" to a map"))
                    || p_low == "empowers the map boss of a map"
                {
                    continue;
                }
            }
            let (k, r) = normalize_mod_key_and_roll(part);
            if is_specific_spell_skill_level_key(&k) && r > max_specific_spell_level {
                max_specific_spell_level = r;
            }
            // Sceptre header `Spirit: <N>` already reflects local flat + %Spirit; skip duplicate local
            // `+# to Spirit` and `#% increased Spirit` so total Spirit is never double-counted.
            if header_spirit > 0.0
                && (k.eq_ignore_ascii_case("+# to Spirit")
                    || k.eq_ignore_ascii_case("#% increased Spirit"))
            {
                continue;
            }
            push_feat(k, r);
        }
    }
    for rune in &parsed.runes {
        let trimmed = rune.trim();
        let low = trimmed.to_ascii_lowercase();
        if trimmed.is_empty() || low.starts_with("bonded:") {
            continue;
        }
        // Pure local defence Iron Runes (Armour) and local Phys Iron Runes (Weapons) are already
        // reflected in header ES/AR/EV or Weapon DPS; skip them so Q20 + Iron Runes is never
        // double-counted.
        if has_defence_header && low.contains("increased armour, evasion and energy shield") {
            continue;
        }
        if has_weapon_dps_header && low.contains("increased physical damage") {
            continue;
        }
        // `Astrid's Creativity` consumes 1 socket (captured via `eff_sockets` above) and its value
        // comes strictly from the 2nd Crafted modifier it enables, not as a standalone rune mod.
        if low.contains("additional crafted modifier") {
            continue;
        }
        let (k, r) = normalize_mod_key_and_roll(trimmed);
        push_feat(k, r);
    }
    for m in &parsed.mods {
        let trimmed = m.text.trim();
        if trimmed.is_empty() || is_unrevealed_placeholder_mod(trimmed) {
            continue;
        }
        let eff_q = m.effective_quality_pct();
        // Split 2-line hybrid modifiers joined with `" + "` (by `poe2-craft-solver::parser`) or
        // `\n` (from F8 Well of Souls / Reforging Bench OCR) so each component stat line matches
        // single-line Trade2 training keys (`ModFactorCurve` & `SlotGbdtModel`), while keeping
        // `explicit_affix_count` counted per `ParsedMod` below.
        for sub in trimmed.split(" + ").flat_map(str::lines) {
            let part = sub.trim();
            if part.is_empty() || is_unrevealed_placeholder_mod(part) {
                continue;
            }
            // Apply exact PoE2 catalyst scaling BEFORE numeric extraction when `parsed.mods` holds
            // unscaled `Ctrl+Alt+C` base roll values (`— N% Increased` / `— N% Decreased`), so
            // integers use exact `(vi * (100 + q)) / 100`, decimals scale proportionally, and
            // `Adds X to Y` scales each endpoint before averaging (zero double-scaling on plain Ctrl+C).
            let (k, r) = if eff_q != 0 {
                let scaled = poe2_craft_solver::scale_mod_text_by_quality_pct(part, eff_q);
                normalize_mod_key_and_roll(&scaled)
            } else {
                normalize_mod_key_and_roll(part)
            };
            if is_specific_spell_skill_level_key(&k) && r > max_specific_spell_level {
                max_specific_spell_level = r;
            }
            // Sceptre header `Spirit: <N>` already reflects local flat + %Spirit; skip duplicate local
            // `+# to Spirit` and `#% increased Spirit` so total Spirit is never double-counted.
            if header_spirit > 0.0
                && (k.eq_ignore_ascii_case("+# to Spirit")
                    || k.eq_ignore_ascii_case("#% increased Spirit"))
            {
                continue;
            }
            push_feat(k, r);
        }
    }

    // Unify element/phys/chaos-specific Spell Skill Level mods onto the shared
    // `+# to Level of all Spell Skills` curve (taking max roll, never summing) so live
    // clipboard Wands/Staves match `live_surface_wand.json` 1-to-1.
    if max_specific_spell_level > 0.0 {
        let unified_key = "+# to Level of all Spell Skills";
        if let Some(existing) = out
            .iter_mut()
            .find(|(k, _)| k.eq_ignore_ascii_case(unified_key))
        {
            if max_specific_spell_level > existing.1 {
                existing.1 = max_specific_spell_level;
            }
        } else {
            out.push((unified_key.to_string(), max_specific_spell_level));
        }
    }

    if !out.is_empty() {
        let explicit_affix_count = parsed
            .mods
            .iter()
            .filter(|m| {
                let trimmed = m.text.trim();
                !trimmed.is_empty() && !is_unrevealed_placeholder_mod(trimmed)
            })
            .count() as f64;
        out.push((GBDT_AFFIX_COUNT_FEAT.to_string(), explicit_affix_count));
        if let Some(ratio) = base_items_db().base_tier_ratio_by_name(&parsed.base_type) {
            out.push((GBDT_BASE_TIER_FEAT.to_string(), ratio));
        }
        if parsed.ilvl > 0 {
            out.push((GBDT_ILVL_FEAT.to_string(), f64::from(parsed.ilvl)));
        }
    }

    out
}

fn lookup_slot_base_override(
    overrides: &ModelOverridesFile,
    slot_key: &str,
    base_type: &str,
) -> f64 {
    let Some(slot_map) = overrides.slot_base_mult.get(slot_key) else {
        return 1.0;
    };
    let raw = slot_map
        .get(base_type)
        .or_else(|| {
            slot_map
                .iter()
                .find(|(k, _)| k.eq_ignore_ascii_case(base_type))
                .map(|(_, v)| v)
        })
        .or_else(|| slot_map.get(DEFAULT_BASE_TYPE_KEY))
        .or_else(|| slot_map.get("*"))
        .copied()
        .unwrap_or(1.0);
    if raw.is_finite() && raw > 0.01 && raw < 1_000.0 {
        raw
    } else {
        1.0
    }
}

fn lookup_mod_override(
    overrides: &ModelOverridesFile,
    slot_key: &str,
    mod_key: &str,
) -> Option<f64> {
    let slot_map = overrides.mod_mult_overrides.get(slot_key)?;
    let raw = slot_map
        .get(mod_key)
        .or_else(|| {
            slot_map
                .iter()
                .find(|(k, _)| k.eq_ignore_ascii_case(mod_key))
                .map(|(_, v)| v)
        })
        .copied()?;
    if raw.is_finite() && raw > 0.01 && raw < 1_000.0 {
        Some(raw)
    } else {
        None
    }
}

fn evaluate_synergy_overrides(
    overrides: &ModelOverridesFile,
    slot_key: &str,
    base_type: &str,
    item_text: &str,
    features: &[(String, f64)],
) -> f64 {
    if overrides.synergy_rules.is_empty() {
        return 1.0;
    }
    let mut mult = 1.0_f64;
    let base_low = base_type.to_ascii_lowercase();
    let text_low = item_text.to_ascii_lowercase();
    let is_normal_or_magic = features.iter().any(|(k, v)| {
        (k.eq_ignore_ascii_case("Item Rarity: Normal")
            || k.eq_ignore_ascii_case("Item Rarity: Magic"))
            && *v > 0.5
    });
    for rule in &overrides.synergy_rules {
        if !rule.slot.eq_ignore_ascii_case(slot_key) && rule.slot != "*" {
            continue;
        }
        if !rule.multiplier.is_finite() || rule.multiplier <= 0.01 || rule.multiplier >= 1_000.0 {
            continue;
        }
        // Never apply Rare-only synergy overrides to Normal or Magic bases unless the rule
        // explicitly targets `Item Rarity: Normal` / `Item Rarity: Magic`.
        if is_normal_or_magic {
            let targets_non_rare = rule.min_features.keys().any(|k| {
                k.eq_ignore_ascii_case("Item Rarity: Normal")
                    || k.eq_ignore_ascii_case("Item Rarity: Magic")
            }) || rule.required_mods.iter().any(|m| {
                let ml = m.to_ascii_lowercase();
                ml.contains("item rarity: normal") || ml.contains("item rarity: magic")
            });
            if !targets_non_rare {
                continue;
            }
        }
        if let Some(ref base_sub) = rule.base_type_contains {
            let sub_low = base_sub.trim().to_ascii_lowercase();
            if !sub_low.is_empty() && !base_low.contains(&sub_low) {
                continue;
            }
        }
        if rule.required_mods.is_empty()
            && rule.min_features.is_empty()
            && rule.max_features.is_empty()
        {
            continue;
        }
        let mods_match = rule.required_mods.iter().all(|req| {
            let needle = req.trim().to_ascii_lowercase();
            if needle.is_empty() {
                return false;
            }
            text_low.contains(&needle)
                || features
                    .iter()
                    .any(|(fk, _)| fk.to_ascii_lowercase().contains(&needle))
        });
        if !mods_match {
            continue;
        }
        let mins_match = rule.min_features.iter().all(|(fk, &min_v)| {
            let fk_low = fk.trim().to_ascii_lowercase();
            features.iter().any(|(k, v)| {
                k.to_ascii_lowercase() == fk_low && v.is_finite() && *v >= min_v
            })
        });
        if !mins_match {
            continue;
        }
        let maxs_match = rule.max_features.iter().all(|(fk, &max_v)| {
            let fk_low = fk.trim().to_ascii_lowercase();
            let val = features
                .iter()
                .find(|(k, _)| k.to_ascii_lowercase() == fk_low)
                .map_or(0.0, |(_, v)| *v);
            val.is_finite() && val <= max_v
        });
        if maxs_match {
            mult *= rule.multiplier;
        }
    }
    mult.clamp(0.05, 500.0)
}

#[derive(Clone, Copy, Debug)]
enum PredictBlendMode {
    AdditiveOnly,
    GbdtOnly,
    CompBracketOnly {
        alpha_max: f64,
        comp_cfg: CompBracketConfig,
        max_observed_ts: Option<u64>,
    },
    HybridBaseOnly(f64),
    Hybrid {
        alpha_max: f64,
        comp_cfg: CompBracketConfig,
        max_observed_ts: Option<u64>,
    },
}

impl PredictBlendMode {
    fn default_hybrid() -> Self {
        Self::Hybrid {
            alpha_max: LOCAL_MODEL_GBDT_ALPHA_MAX,
            comp_cfg: CompBracketConfig::default(),
            max_observed_ts: None,
        }
    }
}

impl LocalFactorModel {
    /// Construct an empty per-league local factor model.
    pub fn new(league: impl Into<String>) -> Self {
        Self {
            schema_version: LOCAL_MODEL_SCHEMA_VERSION,
            league: league.into(),
            updated_at_utc: now_utc_string(),
            total_poe2price_obs: 0,
            total_live_comp_obs: 0,
            ask_staleness_slope: 0.0,
            slots: BTreeMap::new(),
            cross_slot_idx: LazyCrossSlotIndex::default(),
        }
    }

    fn invalidate_cross_slot_index(&mut self) {
        self.cross_slot_idx = LazyCrossSlotIndex::default();
    }

    /// Total number of learned modifier curves across all slots.
    pub fn total_mod_curves(&self) -> usize {
        self.slots.values().map(|s| s.mods.len()).sum()
    }

    /// Age of `self.updated_at_utc` in hours, or `None` if unset/unparseable.
    pub fn model_age_hours(&self) -> Option<f64> {
        let s = self.updated_at_utc.trim();
        if s.is_empty() {
            return None;
        }
        let parsed = DateTime::parse_from_rfc3339(s).ok()?;
        let age_secs = (Utc::now().timestamp() - parsed.timestamp()).max(0) as f64;
        Some(age_secs / 3600.0)
    }

    /// True when the model's `updated_at_utc` timestamp is older than 24 hours.
    pub fn is_stale(&self) -> bool {
        self.model_age_hours().is_some_and(|h| h > 24.0)
    }

    /// Cross-slot empirical-Bayes geometric median log-multiplier for a non-header affix `mod_key`
    /// evaluated at `roll`, damped slightly (`0.70x` in log-space) so slot-specific curves win.
    ///
    /// Isolates distinct game-category classes (`CAT_JEWEL` vs `CAT_TABLET` vs regular equipment)
    /// so Jewel-only scaling curves (e.g. `Sapphire Jewel` Curse Activation) never leak onto
    /// equipment slots like `Focus`, and vice versa.
    fn cross_slot_median_log_mult(&self, exclude_slot: &str, mod_key: &str, roll: f64) -> Option<f64> {
        if self.slots.len() <= 1 {
            return None;
        }
        let slot_is_jewel = |sk: &str| {
            poe2_craft_solver::state::slot_category(poe2_craft_solver::state::slot_key_to_id(sk))
                == poe2_craft_solver::CAT_JEWEL
        };
        let target_is_jewel = slot_is_jewel(exclude_slot);
        let target_is_tablet = poe2_craft_solver::state::is_tablet_slot_key(exclude_slot);
        let total_curves: usize = self.slots.values().map(|s| s.mods.len()).sum();
        let (cached_slots, cached_curves, inv_idx) = self.cross_slot_idx.0.get_or_init(|| {
            let mut idx: HashMap<String, Vec<(String, String)>> = HashMap::new();
            for (sk, slot) in &self.slots {
                for (mk, curve) in &slot.mods {
                    if curve.total_samples >= 4 {
                        idx.entry(mk.to_ascii_lowercase())
                            .or_default()
                            .push((sk.clone(), mk.clone()));
                    }
                }
            }
            (self.slots.len(), total_curves, idx)
        });

        let mut cross_logs: Vec<f64> = Vec::new();
        if *cached_slots == self.slots.len() && *cached_curves == total_curves {
            let entries = with_ascii_lower(mod_key, |low| inv_idx.get(low))?;
            for (sk, mk) in entries {
                if sk.eq_ignore_ascii_case(exclude_slot)
                    || slot_is_jewel(sk) != target_is_jewel
                    || poe2_craft_solver::state::is_tablet_slot_key(sk) != target_is_tablet
                {
                    continue;
                }
                if let Some(slot) = self.slots.get(sk.as_str())
                    && let Some(curve) = slot.mods.get(mk.as_str())
                    && curve.total_samples >= 4
                    && let Some((raw_log_m, _)) = curve.eval(roll)
                {
                    let log_m = if is_rarity_downgrade_mod_key(mod_key) {
                        raw_log_m.min(0.0)
                    } else {
                        raw_log_m
                    };
                    cross_logs.push(log_m);
                }
            }
        } else {
            for (sk, slot) in &self.slots {
                if sk.eq_ignore_ascii_case(exclude_slot)
                    || slot_is_jewel(sk) != target_is_jewel
                    || poe2_craft_solver::state::is_tablet_slot_key(sk) != target_is_tablet
                {
                    continue;
                }
                if let Some((_, curve)) = slot.get_mod_curve(mod_key)
                    && curve.total_samples >= 4
                    && let Some((raw_log_m, _)) = curve.eval(roll)
                {
                    let log_m = if is_rarity_downgrade_mod_key(mod_key) {
                        raw_log_m.min(0.0)
                    } else {
                        raw_log_m
                    };
                    cross_logs.push(log_m);
                }
            }
        }
        if cross_logs.is_empty() {
            return None;
        }
        cross_logs.sort_by(|a, b| a.total_cmp(b));
        let med_log = cross_logs[cross_logs.len() / 2];
        let clamped_med = if is_rarity_downgrade_mod_key(mod_key) {
            (med_log * 0.70).clamp(MIN_LOG_MULT, 0.0)
        } else {
            (med_log * 0.70).clamp(MIN_LOG_MULT, MAX_LOG_MULT)
        };
        Some(clamped_med)
    }

    /// Look up the learned (or explicitly overridden) multiplicative value factor for a single
    /// `(slot_key, mod_key, roll)` in `<0.005ms`:
    /// 1. Explicit `model_overrides.json` entry for `(slot_key, mod_key)` (highest precedence).
    /// 2. Learned `SlotFactorModel` curve for `(slot_key, mod_key)` evaluated at `roll`, blended
    ///    with the cross-slot geometric median via Empirical Bayes when `total_samples < 4`.
    /// 3. Cross-slot geometric median curve for `mod_key` (lightly damped toward `1.0`) when
    ///    `slot_key` has not yet observed `mod_key` directly.
    ///
    /// Returns `None` when neither overrides nor any learned slot has seen `mod_key` yet.
    pub fn lookup_learned_mod_mult(
        &self,
        overrides: &ModelOverridesFile,
        slot_key: &str,
        mod_key: &str,
        roll: f64,
    ) -> Option<f64> {
        if let Some(ov) = lookup_mod_override(overrides, slot_key, mod_key) {
            return Some(ov);
        }
        if let Some(slot) = self.slots.get(slot_key)
            && let Some((_, curve)) = slot.get_mod_curve(mod_key)
            && let Some((raw_log_m, _)) = curve.eval(roll)
        {
            let is_rarity_down = is_rarity_downgrade_mod_key(mod_key);
            let log_m = if is_rarity_down {
                raw_log_m.min(0.0)
            } else {
                raw_log_m
            };
            let upper = if is_rarity_down { 0.0 } else { MAX_LOG_MULT };
            if curve.total_samples < 10 {
                let prior_opt = self.cross_slot_median_log_mult(slot_key, mod_key, roll);
                if let Some(prior_log) = prior_opt {
                    let n = curve.total_samples as f64;
                    let w = n / (n + 6.0);
                    let blended = (w * log_m + (1.0 - w) * prior_log).clamp(MIN_LOG_MULT, upper);
                    return Some(blended.exp().clamp(0.05, 500.0));
                } else if slot.gbdt.is_some() && !is_gbdt_header_or_rarity_feature(mod_key) {
                    // Empirical-Bayes zero-prior shrinkage on seeded slots: prevents a noisy
                    // n=2..3 slot-only outlier from outranking well-observed curves.
                    let n = curve.total_samples as f64;
                    let w = n / (n + 6.0);
                    let shrunk = (w * log_m).clamp(MIN_LOG_MULT, upper);
                    return Some(shrunk.exp().clamp(0.05, 500.0));
                }
            }
            return Some(log_m.exp().clamp(0.05, 500.0));
        }
        // Cross-slot learned fallback (purely data-driven from other slots' observed curves)
        self.cross_slot_median_log_mult(slot_key, mod_key, roll)
            .map(f64::exp)
    }

    /// Find the best-populated peer slot in the same game-rules `slot_category` when `slot_key`
    /// has no dedicated trained model yet (e.g. an unseeded weapon/armour class on patch day).
    /// Prefers peers matching `is_attack_weapon_slot` and `is_es_defence_slot`, with highest
    /// observed training depth.
    fn find_category_peer_slot(&self, slot_key: &str) -> Option<&str> {
        use poe2_craft_solver::state::{CANONICAL_SLOT_KEYS, slot_category, slot_key_to_id};
        // Never map non-equipment items (e.g. Tablets, Waystones, Flasks, Charms) onto an
        // Armour/Weapon peer via `slot_key_to_id`'s fallback.
        if !CANONICAL_SLOT_KEYS
            .iter()
            .any(|k| k.eq_ignore_ascii_case(slot_key))
        {
            return None;
        }
        let target_cat = slot_category(slot_key_to_id(slot_key));
        // Distinct Tablet kinds have completely separate mod pools and floor economics; never
        // borrow another Tablet kind as a peer fallback.
        if target_cat == poe2_craft_solver::CAT_TABLET {
            return None;
        }
        let want_atk = is_attack_weapon_slot(slot_key);
        let want_es = is_es_defence_slot(slot_key);
        self.slots
            .iter()
            .filter(|(sk, s)| {
                !s.mods.is_empty()
                    && s.base_ex_by_type.contains_key(DEFAULT_BASE_TYPE_KEY)
                    && slot_category(slot_key_to_id(sk)) == target_cat
                    && is_attack_weapon_slot(sk) == want_atk
                    && is_es_defence_slot(sk) == want_es
            })
            .max_by_key(|(sk, s)| {
                // Slightly prefer ranged peers for ranged weapons (Bow <-> Crossbow) via shared
                // projectile-skill curve presence, otherwise highest sample depth.
                let shared_proj = if slot_key == "Bow"
                    && s.mods.contains_key("+# to Level of all Projectile Skills")
                {
                    1_000_000u64
                } else {
                    0
                };
                shared_proj + s.eval_count + (s.mods.len() as u64) * 5 + u64::from(sk.as_str() == slot_key)
            })
            .map(|(sk, _)| sk.as_str())
    }

    /// Predict item price, range, honest confidence (`0..=95`), and per-mod factor breakdown
    /// in `< 0.2ms` with zero I/O or network calls.
    pub fn predict_item_local(
        &self,
        overrides: &ModelOverridesFile,
        slot_key: &str,
        base_type: &str,
        item_text: &str,
        parsed: &ParsedItem,
        ex_per_div: f64,
    ) -> LocalModelPrediction {
        let norm_text = normalize_ctrl_alt_c_for_poe2price(item_text);
        let features = extract_model_features_from_norm(&norm_text, parsed);
        self.predict_from_features_inner(
            overrides,
            slot_key,
            base_type,
            &norm_text,
            &features,
            ex_per_div,
            PredictBlendMode::default_hybrid(),
            false,
            true,
        )
    }

    /// Fast scalar prediction computing the **bit-exact identical** `price_ex` / `price_div` /
    /// `low_div` / `high_div` / `confidence` as [`Self::predict_item_local`] while skipping the
    /// counterfactual Leave-One-Out (LOO) `mod_factors` loop and string formatting.
    pub fn predict_item_local_fast(
        &self,
        overrides: &ModelOverridesFile,
        slot_key: &str,
        base_type: &str,
        item_text: &str,
        parsed: &ParsedItem,
        ex_per_div: f64,
    ) -> LocalModelPrediction {
        let norm_text = normalize_ctrl_alt_c_for_poe2price(item_text);
        let features = extract_model_features_from_norm(&norm_text, parsed);
        self.predict_from_features_inner(
            overrides,
            slot_key,
            base_type,
            &norm_text,
            &features,
            ex_per_div,
            PredictBlendMode::default_hybrid(),
            true,
            false,
        )
    }

    /// Fast prediction identical to [`Self::predict_item_local_fast`] (skipping LOO `mod_factors`),
    /// additionally surfacing `comp_bracket` (`Floor`/`Near`/`Ceiling` support counts and bounds)
    /// for MDP target grounding.
    pub fn predict_item_local_fast_with_bracket(
        &self,
        overrides: &ModelOverridesFile,
        slot_key: &str,
        base_type: &str,
        item_text: &str,
        parsed: &ParsedItem,
        ex_per_div: f64,
    ) -> LocalModelPrediction {
        let norm_text = normalize_ctrl_alt_c_for_poe2price(item_text);
        let features = extract_model_features_from_norm(&norm_text, parsed);
        self.predict_from_features_inner(
            overrides,
            slot_key,
            base_type,
            &norm_text,
            &features,
            ex_per_div,
            PredictBlendMode::default_hybrid(),
            true,
            true,
        )
    }

    /// Fast scalar Divine price prediction (`bit-exact` identical to
    /// `predict_item_local(...).price_div`), skipping LOO `mod_factors` computation and string
    /// allocations for hot Craft Advisor outcome batches and MDP terminal grounding.
    pub fn predict_item_local_scalar(
        &self,
        overrides: &ModelOverridesFile,
        slot_key: &str,
        base_type: &str,
        item_text: &str,
        parsed: &ParsedItem,
        ex_per_div: f64,
    ) -> f64 {
        self.predict_item_local_fast(overrides, slot_key, base_type, item_text, parsed, ex_per_div)
            .price_div
    }

    /// Normalize clipboard text and extract `(norm_text, features)` once so callers scoring many
    /// 1-mod perturbations (e.g. Abyssal Lord pools) can call [`Self::predict_from_features_scalar`]
    /// directly without re-normalizing the item text on every candidate.
    pub fn extract_features_for_item<'a>(
        item_text: &'a str,
        parsed: &ParsedItem,
    ) -> (std::borrow::Cow<'a, str>, Vec<(String, f64)>) {
        let norm_text = normalize_ctrl_alt_c_for_poe2price(item_text);
        let features = extract_model_features_from_norm(&norm_text, parsed);
        (norm_text, features)
    }

    /// Fast scalar Divine price prediction directly from pre-extracted `(match_text, features)`.
    #[allow(clippy::too_many_arguments)]
    pub fn predict_from_features_scalar(
        &self,
        overrides: &ModelOverridesFile,
        slot_key: &str,
        base_type: &str,
        match_text: &str,
        features: &[(String, f64)],
        ex_per_div: f64,
    ) -> f64 {
        self.predict_from_features_inner(
            overrides,
            slot_key,
            base_type,
            match_text,
            features,
            ex_per_div,
            PredictBlendMode::default_hybrid(),
            true,
            false,
        )
        .price_div
    }

    fn predict_from_features(
        &self,
        overrides: &ModelOverridesFile,
        slot_key: &str,
        base_type: &str,
        match_text: &str,
        features: &[(String, f64)],
        ex_per_div: f64,
    ) -> LocalModelPrediction {
        self.predict_from_features_inner(
            overrides,
            slot_key,
            base_type,
            match_text,
            features,
            ex_per_div,
            PredictBlendMode::default_hybrid(),
            false,
            true,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn predict_from_features_with_mode(
        &self,
        overrides: &ModelOverridesFile,
        slot_key: &str,
        base_type: &str,
        match_text: &str,
        features: &[(String, f64)],
        ex_per_div: f64,
        blend_mode: PredictBlendMode,
    ) -> LocalModelPrediction {
        self.predict_from_features_inner(
            overrides,
            slot_key,
            base_type,
            match_text,
            features,
            ex_per_div,
            blend_mode,
            false,
            true,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn predict_from_features_inner(
        &self,
        overrides: &ModelOverridesFile,
        slot_key: &str,
        base_type: &str,
        match_text: &str,
        features: &[(String, f64)],
        ex_per_div: f64,
        blend_mode: PredictBlendMode,
        skip_mod_factors: bool,
        include_comp_bracket: bool,
    ) -> LocalModelPrediction {
        let (effective_slot_key, is_peer_fallback) = if self.slots.contains_key(slot_key) {
            (slot_key, false)
        } else if let Some(peer) = self.find_category_peer_slot(slot_key) {
            (peer, true)
        } else {
            return LocalModelPrediction {
                unseen_mods: if skip_mod_factors {
                    Vec::new()
                } else {
                    features
                        .iter()
                        .filter(|(k, _)| !is_gbdt_structural_feature(k))
                        .map(|(k, _)| k.clone())
                        .collect()
                },
                ..Default::default()
            };
        };
        let Some(slot) = self.slots.get(effective_slot_key) else {
            return LocalModelPrediction {
                unseen_mods: if skip_mod_factors {
                    Vec::new()
                } else {
                    features
                        .iter()
                        .filter(|(k, _)| !is_gbdt_structural_feature(k))
                        .map(|(k, _)| k.clone())
                        .collect()
                },
                ..Default::default()
            };
        };

        let base_stat = if is_peer_fallback {
            slot.base_ex_by_type
                .get(DEFAULT_BASE_TYPE_KEY)
                .filter(|s| s.value.is_finite() && s.value > 0.0)
        } else {
            slot.base_ex_by_type
                .get(base_type)
                .filter(|s| s.value.is_finite() && s.value > 0.0)
                .or_else(|| {
                    slot.base_ex_by_type
                        .get(DEFAULT_BASE_TYPE_KEY)
                        .filter(|s| s.value.is_finite() && s.value > 0.0)
                })
        };

        let Some(base_stat) = base_stat else {
            return LocalModelPrediction {
                unseen_mods: if skip_mod_factors {
                    Vec::new()
                } else {
                    features
                        .iter()
                        .filter(|(k, _)| !is_gbdt_structural_feature(k))
                        .map(|(k, _)| k.clone())
                        .collect()
                },
                ..Default::default()
            };
        };

        let base_override_mult = if is_peer_fallback {
            1.0
        } else {
            lookup_slot_base_override(overrides, slot_key, base_type)
        };
        let base_ex = (base_stat.value * base_override_mult).clamp(MIN_BASE_EX, MAX_BASE_EX);
        let base_samples = base_stat.samples;

        let mut total_log_mult = 0.0_f64;
        let mut mod_factors: Vec<Poe2PriceModFactor> = if skip_mod_factors {
            Vec::new()
        } else {
            Vec::with_capacity(features.len())
        };
        let mut unseen_mods: Vec<String> = Vec::new();
        let mut seen_weight_num = 0.0_f64;
        let mut total_weight_den = 0.0_f64;
        let mut sample_sum = 0.0_f64;
        let mut seen_count = 0usize;
        let mut freshness_sum = 0.0_f64;

        // Track per-feature additive state so GBDT counterfactual LOO blends cleanly with overrides.
        struct FeatAddInfo<'a> {
            mod_key: &'a str,
            roll: f64,
            feat_weight: f64,
            add_log: f64,
            is_override: bool,
            override_mult: f64,
            is_redundant_hdr: bool,
            had_curve: bool,
            factor_idx: Option<usize>,
        }
        let mut feat_infos: Vec<FeatAddInfo<'_>> = Vec::with_capacity(features.len());

        let has_es_hdr = features.iter().any(|(k, v)| k == "Energy Shield: #" && *v > 0.0);
        let has_ar_hdr = features.iter().any(|(k, v)| k == "Armour: #" && *v > 0.0);
        let has_ev_hdr = features.iter().any(|(k, v)| k == "Evasion Rating: #" && *v > 0.0);
        let has_dps_hdr = features.iter().any(|(k, v)| k == "Weapon DPS: #" && *v > 0.0);

        let mut explicit_affix_count_opt: Option<f64> = None;
        let mut explicit_base_tier_opt: Option<f64> = None;
        let mut explicit_ilvl_opt: Option<f64> = None;
        let norm_max_socks_f = f64::from(normal_max_sockets(slot_key));
        let q_comp_ctx = comp_policy::extract_query_comp_context(features, norm_max_socks_f);
        for (mod_key, roll) in features {
            if mod_key == GBDT_EXC_SOCKETS_FEAT
                || (mod_key.eq_ignore_ascii_case("Rune Sockets: #") && *roll <= norm_max_socks_f)
            {
                continue;
            }
            if mod_key == GBDT_AFFIX_COUNT_FEAT {
                if roll.is_finite() && *roll >= 0.0 {
                    explicit_affix_count_opt = Some(roll.clamp(0.0, 12.0));
                }
                continue;
            }
            if mod_key == GBDT_BASE_TIER_FEAT {
                if roll.is_finite() {
                    explicit_base_tier_opt = Some(roll.clamp(0.0, 1.0));
                }
                continue;
            }
            if mod_key == GBDT_ILVL_FEAT {
                if roll.is_finite() && *roll > 0.0 {
                    explicit_ilvl_opt = Some(roll.clamp(1.0, 100.0));
                }
                continue;
            }
            let is_header = mod_key.starts_with("Quality")
                || mod_key.starts_with("Rune Sockets:")
                || mod_key.starts_with("Energy Shield:")
                || mod_key.starts_with("Armour:")
                || mod_key.starts_with("Evasion Rating:")
                || mod_key.starts_with("Weapon DPS:")
                || mod_key.starts_with("Item Rarity:")
                || mod_key.starts_with("Item Level");
            let is_redundant_hdr = is_redundant_local_header_mod(
                slot_key,
                mod_key,
                has_es_hdr,
                has_ar_hdr,
                has_ev_hdr,
                has_dps_hdr,
            );
            let feat_weight = if is_high_leverage_mod_key(mod_key) {
                2.5
            } else if is_header {
                0.65
            } else {
                1.0
            };

            if let Some(ov_mult) = lookup_mod_override(overrides, slot_key, mod_key) {
                let ov_log = ov_mult.ln();
                total_log_mult += ov_log;
                let factor_idx = if skip_mod_factors {
                    None
                } else {
                    let f_idx = mod_factors.len();
                    mod_factors.push(Poe2PriceModFactor {
                        factor: round_4dp(ov_mult),
                        text: render_mod_with_roll(mod_key, *roll),
                    });
                    Some(f_idx)
                };
                feat_infos.push(FeatAddInfo {
                    mod_key,
                    roll: *roll,
                    feat_weight,
                    add_log: ov_log,
                    is_override: true,
                    override_mult: ov_mult,
                    is_redundant_hdr,
                    had_curve: true,
                    factor_idx,
                });
                seen_weight_num += feat_weight;
                total_weight_den += feat_weight;
                sample_sum += 10.0; // Explicit human/agent override counts as full depth
                freshness_sum += 1.0;
                seen_count += 1;
                continue;
            }

            let is_confounded_catalyst_meta = is_catalyst_quality_slot(slot_key)
                && (mod_key.eq_ignore_ascii_case("+#% to Maximum Quality")
                    || mod_key.starts_with("Quality"));
            let is_ilvl82_feat = mod_key.eq_ignore_ascii_case(ILVL_82_FEAT);
            let min_curve_samples = if is_ilvl82_feat {
                ILVL_82_MIN_SAMPLES
            } else {
                2
            };
            if !is_confounded_catalyst_meta
                && let Some((canon_key, curve)) = slot.get_mod_curve(mod_key)
                && curve.total_samples >= min_curve_samples
                && let Some((raw_log_m_unclamped, freshness)) = curve.eval(*roll)
            {
                let is_rarity_down = is_rarity_downgrade_mod_key(mod_key)
                    || is_rarity_downgrade_mod_key(canon_key);
                let raw_log_m = if is_rarity_down {
                    raw_log_m_unclamped.min(0.0)
                } else if is_ilvl82_feat {
                    raw_log_m_unclamped.clamp(0.0, ILVL_82_MAX_LOG_MULT)
                } else {
                    raw_log_m_unclamped
                };
                // Empirical-Bayes hierarchical pooling: when a non-header affix has sparse
                // local observations (`total_samples < 10`), shrink smoothly toward the cross-slot
                // median curve across all learned slots so under-sampled chase mods (e.g. T1 Chaos
                // Res on Boots with n=4) don't collapse to 1.00x, while ultra-sparse (<4) knots
                // with no cross-slot prior always shrink toward 0.0 (even on sparse non-GBDT slots)
                // so a 2-sample outlier mod can never explode to 5x-7x.
                let log_m = if !is_header && curve.total_samples < 10 {
                    if let Some(prior_log) =
                        self.cross_slot_median_log_mult(effective_slot_key, canon_key, *roll)
                    {
                        let n = curve.total_samples as f64;
                        let w = n / (n + 6.0);
                        (w * raw_log_m + (1.0 - w) * prior_log).clamp(MIN_LOG_MULT, MAX_LOG_MULT)
                    } else if slot.gbdt.is_some()
                        || (!slot.comp_prototypes.is_empty() && curve.total_samples < 4)
                    {
                        let n = curve.total_samples as f64;
                        let k = if slot.gbdt.is_some() { 6.0 } else { 4.0 };
                        let w = n / (n + k);
                        (w * raw_log_m).clamp(MIN_LOG_MULT, MAX_LOG_MULT)
                    } else {
                        raw_log_m
                    }
                } else {
                    raw_log_m
                };
                let log_m = if is_rarity_down { log_m.min(0.0) } else { log_m };
                total_log_mult += log_m;
                let factor_idx = if skip_mod_factors {
                    None
                } else {
                    let mult = log_m.exp();
                    let f_idx = mod_factors.len();
                    mod_factors.push(Poe2PriceModFactor {
                        factor: round_4dp(mult),
                        text: render_mod_with_roll(canon_key, *roll),
                    });
                    Some(f_idx)
                };
                feat_infos.push(FeatAddInfo {
                    mod_key,
                    roll: *roll,
                    feat_weight,
                    add_log: log_m,
                    is_override: false,
                    override_mult: 1.0,
                    is_redundant_hdr,
                    had_curve: true,
                    factor_idx,
                });
                seen_weight_num += feat_weight;
                total_weight_den += feat_weight;
                sample_sum += curve.total_samples as f64;
                freshness_sum += freshness;
                seen_count += 1;
            } else if !is_redundant_hdr {
                feat_infos.push(FeatAddInfo {
                    mod_key,
                    roll: *roll,
                    feat_weight,
                    add_log: 0.0,
                    is_override: false,
                    override_mult: 1.0,
                    is_redundant_hdr,
                    had_curve: false,
                    factor_idx: None,
                });
                // Neutral header features (Quality / Rune Sockets) are omitted by poe2price when
                // ~1.0x, so only penalize core affixes, defence/DPS headers, and unseen non-Rare
                // item rarities (Normal/Magic bases lack Rare-trained floor coverage).
                if !is_header
                    || mod_key.starts_with("Energy Shield:")
                    || mod_key.starts_with("Armour:")
                    || mod_key.starts_with("Evasion Rating:")
                    || mod_key.starts_with("Weapon DPS:")
                    || mod_key.starts_with("Item Rarity:")
                {
                    total_weight_den += feat_weight;
                    if !skip_mod_factors {
                        unseen_mods.push(mod_key.clone());
                    }
                }
            }
        }

        let additive_log_ex = base_ex.ln() + total_log_mult.clamp(-6.0, 12.0);
        let synergy_mult =
            evaluate_synergy_overrides(overrides, slot_key, base_type, match_text, features);

        let mut blended_log_ex = additive_log_ex;
        let mut unsupported_feat_flags: Vec<bool> = Vec::new();
        if !matches!(blend_mode, PredictBlendMode::AdditiveOnly)
            && !is_peer_fallback
            && let Some(ref gbdt) = slot.gbdt
            && gbdt.train_samples >= GBDT_MIN_SAMPLES
            && !gbdt.trees.is_empty()
        {
            // Keep a smooth monotone `ModFactorCurve` residual alongside the interaction-aware
            // GBDT in Hybrid mode so secondary/unsplit affixes (e.g. Well of Souls unveil choices
            // or mods outside the top-N GBDT split features) preserve continuous roll sensitivity.
            let alpha = match blend_mode {
                PredictBlendMode::AdditiveOnly => 0.0,
                PredictBlendMode::GbdtOnly => 1.0,
                PredictBlendMode::HybridBaseOnly(alpha_max)
                | PredictBlendMode::CompBracketOnly { alpha_max, .. }
                | PredictBlendMode::Hybrid { alpha_max, .. } => {
                    (((gbdt.train_samples as f64) - 30.0) / 20.0)
                        .clamp(0.0, alpha_max.clamp(0.0, 1.0))
                }
            };
            let base_prior_raw = base_stat.value.clamp(MIN_BASE_EX, MAX_BASE_EX);
            let n_gbdt_feats = gbdt.feature_names.len();
            let mut feat_stack = [0.0_f64; 128];
            let mut feat_heap: Vec<f64> = if n_gbdt_feats > feat_stack.len() {
                vec![0.0_f64; n_gbdt_feats]
            } else {
                Vec::new()
            };
            let feat_vec: &mut [f64] = if n_gbdt_feats <= feat_stack.len() {
                &mut feat_stack[..n_gbdt_feats]
            } else {
                &mut feat_heap
            };
            let mut mapped_idxs: Vec<Option<usize>> = Vec::with_capacity(feat_infos.len());
            let mut is_non_rare = false;
            let need_affix_set = explicit_affix_count_opt.is_none();
            let mut seen_affixes: HashSet<String> = HashSet::new();

            let mut max_skill_level = 0.0_f64;
            for info in &feat_infos {
                if info.is_redundant_hdr {
                    mapped_idxs.push(None);
                    continue;
                }
                if (info.mod_key.eq_ignore_ascii_case("Item Rarity: Normal")
                    || info.mod_key.eq_ignore_ascii_case("Item Rarity: Magic"))
                    && info.roll > 0.5
                {
                    is_non_rare = true;
                }
                if is_skill_level_feature(info.mod_key) && info.roll > max_skill_level {
                    max_skill_level = info.roll;
                }
                if need_affix_set && !is_gbdt_header_or_rarity_feature(info.mod_key) {
                    seen_affixes.insert(info.mod_key.to_ascii_lowercase());
                }
                let matched_idx = gbdt.feature_index(info.mod_key);
                if let Some(fi) = matched_idx {
                    // Bug 18 inference guard for pre-reseed serialized GBDT models: never activate
                    // `Item Level >= 82` splits when the slot has < 20 i82 observations.
                    let block_sparse_ilvl82 = info.mod_key.eq_ignore_ascii_case(ILVL_82_FEAT)
                        && slot
                            .get_mod_curve(ILVL_82_FEAT)
                            .is_none_or(|(_, c)| c.total_samples < ILVL_82_MIN_SAMPLES);
                    if !block_sparse_ilvl82 {
                        feat_vec[fi] = info.roll;
                    }
                }
                mapped_idxs.push(matched_idx);
            }
            let affix_count = explicit_affix_count_opt.unwrap_or(seen_affixes.len() as f64);
            let base_tier = explicit_base_tier_opt
                .or_else(|| base_items_db().base_tier_ratio_by_name(base_type))
                .unwrap_or(0.0);
            let mut affix_count_idx: Option<usize> = None;
            let mut max_skill_idx: Option<usize> = None;
            for (fi, fname) in gbdt.feature_names.iter().enumerate() {
                if fname == GBDT_BASE_PRIOR_FEAT {
                    feat_vec[fi] = base_prior_raw;
                } else if fname == GBDT_AFFIX_COUNT_FEAT {
                    let eff_ac = if !is_non_rare && gbdt.rare_ref_affix_count > 0.0 {
                        gbdt.rare_ref_affix_count
                    } else if gbdt.affix_count_cap > 0.0 {
                        affix_count.min(gbdt.affix_count_cap)
                    } else {
                        affix_count
                    };
                    feat_vec[fi] = eff_ac;
                    affix_count_idx = Some(fi);
                } else if fname == GBDT_BASE_TIER_FEAT {
                    feat_vec[fi] = base_tier;
                } else if fname == GBDT_ILVL_FEAT {
                    feat_vec[fi] = explicit_ilvl_opt.unwrap_or(0.0);
                } else if fname == GBDT_MAX_SKILL_LEVEL_FEAT {
                    feat_vec[fi] = max_skill_level;
                    max_skill_idx = Some(fi);
                } else if fname == GBDT_RARITY_RARE_FEAT {
                    feat_vec[fi] = if is_non_rare { 0.0 } else { 1.0 };
                }
            }

            let min_log = MIN_BASE_EX.ln();
            let max_log = 2_000_000.0_f64.ln();
            let mut raw_gbdt_log = gbdt
                .predict_log_ex_from_vec(feat_vec)
                .clamp(min_log, max_log);
            if is_non_rare {
                raw_gbdt_log = comp_policy::apply_non_rare_gbdt_guards(
                    gbdt,
                    feat_vec,
                    affix_count_idx,
                    raw_gbdt_log,
                    (min_log, max_log),
                );
            }

            let remaining_max_skill = |skip_info_idx: usize| -> f64 {
                let mut best = 0.0_f64;
                for (j, other) in feat_infos.iter().enumerate() {
                    if j != skip_info_idx
                        && !other.is_redundant_hdr
                        && is_skill_level_feature(other.mod_key)
                        && other.roll > best
                    {
                        best = other.roll;
                    }
                }
                best
            };

            // Compose explicit `model_overrides.json` multipliers cleanly on top of GBDT.
            let mut ov_delta_log = base_override_mult.ln();
            for (info_idx, (info, &mapped_opt)) in
                feat_infos.iter().zip(mapped_idxs.iter()).enumerate()
            {
                if !info.is_override {
                    continue;
                }
                if let Some(fi) = mapped_opt {
                    let saved = feat_vec[fi];
                    feat_vec[fi] = 0.0;
                    let saved_msl = max_skill_idx.map(|i| feat_vec[i]).unwrap_or(0.0);
                    let touched_msl =
                        max_skill_idx.is_some() && is_skill_level_feature(info.mod_key);
                    if touched_msl && let Some(msl_i) = max_skill_idx {
                        feat_vec[msl_i] = remaining_max_skill(info_idx);
                    }
                    let without_log = gbdt
                        .predict_log_ex_from_vec(feat_vec)
                        .clamp(min_log, max_log);
                    feat_vec[fi] = saved;
                    if touched_msl && let Some(msl_i) = max_skill_idx {
                        feat_vec[msl_i] = saved_msl;
                    }
                    let gbdt_loo = (raw_gbdt_log - without_log).clamp(MIN_LOG_MULT, MAX_LOG_MULT);
                    ov_delta_log += info.override_mult.ln() - gbdt_loo;
                } else {
                    ov_delta_log += info.override_mult.ln();
                }
            }
            let gbdt_adj_log = (raw_gbdt_log + ov_delta_log).clamp(min_log, max_log);
            // Causal positivity alignment for the additive residual component: if a non-override
            // modifier is flagged by the slot's empirically disjoint unsupported `(anchor, mod)`
            // pairs, do not let its marginal additive curve inject confounded positive lift onto
            // the disjoint anchor either.
            let mut unsupported_add_pos_log = 0.0_f64;
            if !gbdt.disjoint_unsupported_pairs.is_empty() {
                unsupported_feat_flags.resize(feat_infos.len(), false);
                for (info_idx, (info, &mapped_opt)) in
                    feat_infos.iter().zip(mapped_idxs.iter()).enumerate()
                {
                    if !info.is_override
                        && info.add_log > 0.0
                        && let Some(fi) = mapped_opt
                        && gbdt.is_feature_disjoint_unsupported(feat_vec, fi)
                    {
                        unsupported_add_pos_log += info.add_log;
                        unsupported_feat_flags[info_idx] = true;
                    }
                }
            }
            let eff_additive_log_ex = (additive_log_ex - unsupported_add_pos_log).clamp(min_log, max_log);
            blended_log_ex = alpha * gbdt_adj_log + (1.0 - alpha) * eff_additive_log_ex;

            // Counterfactual Leave-One-Out (LOO) `mod_factors`: replace additive factors with
            // exact interaction-aware marginal lift `GBDT(x) - GBDT(x \ m_k)` blended by `alpha`
            // using zero-allocation dense vector mutation. When `skip_mod_factors` is set, skip
            // all LOO tree traversals and string formatting while keeping confidence counters exact!
            if alpha > 1e-6 {
                if skip_mod_factors {
                    for (info, &mapped_opt) in feat_infos.iter().zip(mapped_idxs.iter()) {
                        if info.is_override || info.had_curve {
                            continue;
                        }
                        let Some(fi) = mapped_opt else {
                            continue;
                        };
                        let canon_fn = &gbdt.feature_names[fi];
                        if canon_fn == GBDT_BASE_PRIOR_FEAT
                            || is_gbdt_structural_feature(canon_fn)
                            || canon_fn == GBDT_RARITY_RARE_FEAT
                        {
                            continue;
                        }
                        seen_weight_num += info.feat_weight;
                        sample_sum += (gbdt.train_samples.min(20)) as f64;
                        freshness_sum += 1.0;
                        seen_count += 1;
                    }
                } else {
                    for (info_idx, (info, &mapped_opt)) in
                        feat_infos.iter().zip(mapped_idxs.iter()).enumerate()
                    {
                        if info.is_override {
                            continue;
                        }
                        let Some(fi) = mapped_opt else {
                            if let Some(f_idx) = info.factor_idx {
                                let eff_log = ((1.0 - alpha) * info.add_log)
                                    .clamp(MIN_LOG_MULT, MAX_LOG_MULT);
                                mod_factors[f_idx].factor = round_4dp(eff_log.exp());
                            }
                            continue;
                        };
                        let canon_fn = &gbdt.feature_names[fi];
                        if canon_fn == GBDT_BASE_PRIOR_FEAT
                            || is_gbdt_structural_feature(canon_fn)
                            || canon_fn == GBDT_RARITY_RARE_FEAT
                        {
                            continue;
                        }
                        let saved = feat_vec[fi];
                        feat_vec[fi] = 0.0;
                        let dec_affix = !is_gbdt_header_or_rarity_feature(canon_fn)
                            && saved.abs() > 1e-12
                            && (is_non_rare || gbdt.rare_ref_affix_count <= 0.0);
                        let saved_ac = affix_count_idx.map(|i| feat_vec[i]).unwrap_or(0.0);
                        if dec_affix && let Some(ac_i) = affix_count_idx {
                            let next_ac = (affix_count - 1.0).max(0.0);
                            feat_vec[ac_i] = if gbdt.affix_count_cap > 0.0 {
                                next_ac.min(gbdt.affix_count_cap)
                            } else {
                                next_ac
                            };
                        }
                        let saved_msl = max_skill_idx.map(|i| feat_vec[i]).unwrap_or(0.0);
                        let touched_msl =
                            max_skill_idx.is_some() && is_skill_level_feature(canon_fn);
                        if touched_msl && let Some(msl_i) = max_skill_idx {
                            feat_vec[msl_i] = remaining_max_skill(info_idx);
                        }
                        let mut without_log = gbdt
                            .predict_log_ex_from_vec(feat_vec)
                            .clamp(min_log, max_log);
                        if is_non_rare {
                            without_log = comp_policy::apply_non_rare_gbdt_guards(
                                gbdt,
                                feat_vec,
                                affix_count_idx,
                                without_log,
                                (min_log, max_log),
                            );
                        }
                        feat_vec[fi] = saved;
                        if dec_affix && let Some(ac_i) = affix_count_idx {
                            feat_vec[ac_i] = saved_ac;
                        }
                        if touched_msl && let Some(msl_i) = max_skill_idx {
                            feat_vec[msl_i] = saved_msl;
                        }
                        let loo_log =
                            (raw_gbdt_log - without_log).clamp(MIN_LOG_MULT, MAX_LOG_MULT);
                        let eff_add_log = if gbdt.is_feature_disjoint_unsupported(feat_vec, fi) {
                            info.add_log.min(0.0)
                        } else {
                            info.add_log
                        };
                        let eff_log = (alpha * loo_log + (1.0 - alpha) * eff_add_log)
                            .clamp(MIN_LOG_MULT, MAX_LOG_MULT);
                        if let Some(f_idx) = info.factor_idx {
                            mod_factors[f_idx].factor = round_4dp(eff_log.exp());
                        } else {
                            mod_factors.push(Poe2PriceModFactor {
                                factor: round_4dp(eff_log.exp()),
                                text: render_mod_with_roll(canon_fn, info.roll),
                            });
                            unseen_mods.retain(|u| !u.eq_ignore_ascii_case(info.mod_key));
                            seen_weight_num += info.feat_weight;
                            sample_sum += (gbdt.train_samples.min(20)) as f64;
                            freshness_sum += 1.0;
                            seen_count += 1;
                        }
                    }
                }
            }
        }

        // Offline Comp-Bracketing & Item-vs-Comp dominance (`k81`/`k83`): compute local-residual
        // bracket against training-fold real market comps and optionally blend into `Hybrid`.
        let mut comp_bracket: Option<CompBracketSummary> = None;
        let comp_max_obs_ts = match blend_mode {
            PredictBlendMode::CompBracketOnly { max_observed_ts, .. }
            | PredictBlendMode::Hybrid { max_observed_ts, .. } => max_observed_ts,
            _ => None,
        };
        let final_log_ex = match blend_mode {
            PredictBlendMode::CompBracketOnly { comp_cfg, max_observed_ts, .. } if !is_peer_fallback => {
                let q_feats_lm: Vec<(&str, f64)> = feat_infos.iter().enumerate()
                    .filter(|&(idx, info)| !info.is_redundant_hdr && info.add_log.abs() >= 0.05 && !unsupported_feat_flags.get(idx).copied().unwrap_or(false))
                    .map(|(_, info)| (info.mod_key, info.add_log))
                    .collect();
                if let Some((ln_p_comp, summary)) = slot.predict_comp_bracket_with_context(
                    base_type, blended_log_ex, &q_feats_lm, ex_per_div, (comp_cfg, max_observed_ts), q_comp_ctx,
                ) {
                    comp_bracket = Some(summary);
                    ln_p_comp
                } else {
                    blended_log_ex
                }
            }
            PredictBlendMode::Hybrid { comp_cfg, max_observed_ts, .. } if !is_peer_fallback => {
                let eff_w = if slot.comp_prototypes.len() >= GBDT_MIN_SAMPLES { comp_cfg.w_comp.clamp(0.0, 1.0) } else { 0.0 };
                if eff_w > 0.0 || include_comp_bracket {
                    let q_feats_lm: Vec<(&str, f64)> = feat_infos.iter().enumerate()
                        .filter(|&(idx, info)| !info.is_redundant_hdr && info.add_log.abs() >= 0.05 && !unsupported_feat_flags.get(idx).copied().unwrap_or(false))
                        .map(|(_, info)| (info.mod_key, info.add_log))
                        .collect();
                    if let Some((ln_p_comp, summary)) = slot.predict_comp_bracket_with_context(
                        base_type, blended_log_ex, &q_feats_lm, ex_per_div, (comp_cfg, max_observed_ts), q_comp_ctx,
                    ) {
                        let out_ln = comp_policy::blend_hybrid_with_comp_bracket(eff_w, blended_log_ex, ln_p_comp, &summary, q_comp_ctx, ex_per_div);
                        if include_comp_bracket {
                            comp_bracket = Some(summary);
                        }
                        out_ln
                    } else {
                        blended_log_ex
                    }
                } else {
                    blended_log_ex
                }
            }
            _ => blended_log_ex,
        };

        let raw_price_ex = (final_log_ex.exp() * synergy_mult).clamp(0.1, 2_000_000.0);
        // Surface an informational upper-tail market thinness note above the slot's empirical
        // training 85th percentile (`train_log_p85`) WITHOUT applying an artificial price haircut:
        // decontaminated time-causal CV (`k84`) proved that compressing above `train_log_p85`
        // systematically under-priced `>= 5d` realized sales and worsened both `VW-Clearing-MAE`
        // and Walk-Forward `>= 5d` MdAPE.
        let liquidity_factor = 1.0_f64;
        let liquidity_note = if !skip_mod_factors
            && !is_peer_fallback
            && slot.train_log_p85 > 0.0
            && slot.train_log_p95 > slot.train_log_p85 + 0.10
            && raw_price_ex.ln() > slot.train_log_p85
        {
            let tail_label = if raw_price_ex.ln() >= slot.train_log_p95 {
                "above slot p95"
            } else {
                "above slot p85"
            };
            Some(format!("Thin upper-tail market ({tail_label})"))
        } else {
            None
        };
        let cal_price_ex = raw_price_ex;
        let epd = effective_epd(ex_per_div);
        let price_div = round_4dp(cal_price_ex / epd);

        let sigma = if slot.eval_count >= 3 {
            slot.rolling_abs_log_err.clamp(0.18, 0.85)
        } else {
            0.35
        };
        let low_div = round_4dp(price_div * (-sigma).exp());
        let high_div = round_4dp(price_div * sigma.exp());

        let coverage = if total_weight_den > 1e-9 {
            (seen_weight_num / total_weight_den).clamp(0.0, 1.0)
        } else {
            1.0
        };
        let avg_mod_samples = if seen_count > 0 {
            sample_sum / (seen_count as f64)
        } else {
            0.0
        };
        let depth = (avg_mod_samples / 5.0).clamp(0.0, 1.0);
        let avg_freshness = if seen_count > 0 {
            (freshness_sum / (seen_count as f64)).clamp(0.75, 1.0)
        } else {
            0.75
        };
        let model_freshness = match self.model_age_hours() {
            Some(h) if h > 24.0 => (1.0 - ((h - 24.0) / 144.0) * 0.40).clamp(0.55, 1.0),
            _ => 1.0,
        };

        let gbdt_samples = slot
            .gbdt
            .as_ref()
            .filter(|g| g.train_samples >= GBDT_MIN_SAMPLES && !g.trees.is_empty())
            .map_or(0, |g| g.train_samples);
        let has_gbdt = gbdt_samples >= GBDT_MIN_SAMPLES;
        let market_slot_samples = slot.comp_prototypes.len().max(gbdt_samples);
        let default_slot_samples = slot
            .base_ex_by_type
            .get(DEFAULT_BASE_TYPE_KEY)
            .map_or(0, |s| s.samples as usize)
            .max(base_samples as usize)
            .max(market_slot_samples);

        // Smooth exponential accuracy calibration from slot residual log-error (replaces the old
        // linear `(1.0 - err).clamp(0.25, 1.0)` floor that flattened every GBDT slot to 25%).
        let accuracy = if slot.eval_count < 3 {
            0.75
        } else {
            (-0.45 * slot.rolling_abs_log_err.clamp(0.0, 2.0))
                .exp()
                .clamp(0.35, 1.0)
        };

        // Data-driven slot sample depth & GBDT presence (Bug 18):
        // - Well-supported GBDT slots (`n >= 50`) scale smoothly with ln(n) from 0.78 to 1.00.
        // - Small pure online-consistent slots (`eval_count >= 3`, tight `err <= 0.25`, no market
        //   prototype table) earn full support (0.96).
        // - Sparse market-fitted slots (`0 < n < 50`, e.g. `Helmet (STR)` n=33) scale smoothly
        //   without a cliff at n=30 and stay honestly below the 50% confidence gate (`[LOW_CONF]`)
        //   until >= 50 real market comps are collected.
        let slot_support = if has_gbdt && market_slot_samples >= SPARSE_MARKET_SLOT_MIN_PROTOS {
            let log_scale = (((market_slot_samples as f64)
                / (SPARSE_MARKET_SLOT_MIN_PROTOS as f64))
                .ln()
                / (1500.0_f64 / (SPARSE_MARKET_SLOT_MIN_PROTOS as f64)).ln())
            .clamp(0.0, 1.0);
            0.78 + 0.22 * log_scale
        } else if slot.eval_count >= 3
            && slot.rolling_abs_log_err <= 0.25
            && market_slot_samples == 0
        {
            0.96
        } else if market_slot_samples > 0 {
            if market_slot_samples <= GBDT_MIN_SAMPLES {
                0.42 + 0.22
                    * ((market_slot_samples as f64) / (GBDT_MIN_SAMPLES as f64)).clamp(0.0, 1.0)
            } else {
                let frac = ((market_slot_samples - GBDT_MIN_SAMPLES) as f64)
                    / ((SPARSE_MARKET_SLOT_MIN_PROTOS - GBDT_MIN_SAMPLES) as f64);
                0.64 + 0.06 * frac.clamp(0.0, 1.0)
            }
        } else {
            0.42 + 0.22
                * ((default_slot_samples as f64) / (GBDT_MIN_SAMPLES as f64)).clamp(0.0, 1.0)
        };

        let base_support = if has_gbdt && base_samples < 3 { 0.88 } else { 1.0 };

        let mut conf = (100.0
            * coverage
            * (0.45 + 0.55 * depth)
            * accuracy
            * slot_support
            * base_support
            * avg_freshness
            * model_freshness)
            .round() as u32;
        conf = conf.min(95);
        if market_slot_samples > 0 && market_slot_samples < SPARSE_MARKET_SLOT_MIN_PROTOS {
            let sparse_cap = (40.0
                + 9.0
                    * ((market_slot_samples as f64)
                        / (SPARSE_MARKET_SLOT_MIN_PROTOS as f64)))
                .floor() as u32;
            conf = conf.min(sparse_cap.min(49));
        }
        // Per-socket-tier (`+1S` Exceptional) recency-weighted support gating (Fix 9B).
        conf = comp_policy::apply_exc_socket_confidence_cap(
            conf,
            slot,
            q_comp_ctx.is_exc_sockets.unwrap_or(false),
            comp_max_obs_ts,
            comp_policy::parse_model_updated_epoch_s(&self.updated_at_utc),
        );
        if default_slot_samples < 3 {
            conf = conf.min(40);
        }
        if is_peer_fallback {
            conf = conf.min(35);
        }

        // Sort mod_factors by descending impact for clean UI/HUD display
        if !skip_mod_factors {
            mod_factors.sort_by(|a, b| b.factor.total_cmp(&a.factor));
        }

        LocalModelPrediction {
            price_ex: round_4dp(cal_price_ex),
            price_div,
            low_div,
            high_div,
            confidence: conf,
            mod_factors,
            unseen_mods,
            liquidity_factor,
            liquidity_note,
            comp_bracket,
        }
    }

    /// Online teacher update from a `poe2price -m` estimate.
    ///
    /// 1. Evaluates any prior local estimate for this item to update `slot.rolling_abs_log_err`.
    /// 2. Updates quantized roll knots (`ModFactorCurve`) for each valid mod factor using 48h
    ///    time-decayed EWMA (multiplying duplicate mod keys within the same estimate cleanly).
    /// 3. Computes `implied_base = (est.price_ex / prod_factors).clamp(0.2, 50_000.0)` and updates
    ///    both `base_ex_by_type[base_type]` and `base_ex_by_type["__default__"]`.
    ///
    /// **INVARIANT:** Never modifies `model_overrides.json`.
    pub fn observe_poe2price(
        &mut self,
        slot_key: &str,
        base_type: &str,
        est: &Poe2PriceEstimate,
        now_s: u64,
    ) {
        self.invalidate_cross_slot_index();
        let slot_trim = slot_key.trim();
        let base_trim = base_type.trim();
        if slot_trim.is_empty() || !est.price_ex.is_finite() || est.price_ex <= 0.0 {
            return;
        }

        // Group duplicate mod_keys emitted by poe2price within one item by multiplying their factors.
        let mut grouped: BTreeMap<String, (f64, f64)> = BTreeMap::new();
        for mf in &est.mod_factors {
            if !mf.factor.is_finite() || mf.factor <= 0.05 || mf.factor >= 500.0 {
                continue;
            }
            if is_pseudo_or_template_factor(&mf.text) {
                continue;
            }
            let (mod_key, roll) = normalize_poe2price_factor_text(&mf.text);
            if mod_key.is_empty() {
                continue;
            }
            grouped
                .entry(mod_key)
                .and_modify(|(r, f)| {
                    *r = (*r).max(roll);
                    *f = (*f * mf.factor).clamp(0.05, 500.0);
                })
                .or_insert((roll, mf.factor));
        }

        // 1. Evaluate prior local prediction BEFORE updating weights to track honest rolling error
        //    Only record accuracy once the model has non-trivial familiarity (conf >= 35) so
        //    brand-new unseen mod combos don't poison the slot's accuracy score.
        let prior_features: Vec<(String, f64)> =
            grouped.iter().map(|(k, (r, _))| (k.clone(), *r)).collect();
        let prior_pred = self.predict_from_features(
            &ModelOverridesFile::default(),
            slot_trim,
            base_trim,
            "",
            &prior_features,
            250.0,
        );
        if prior_pred.price_ex > 0.0
            && (prior_pred.confidence >= 35
                || (prior_pred.unseen_mods.is_empty() && !prior_features.is_empty()))
        {
            let abs_log_err = (est.price_ex / prior_pred.price_ex).ln().abs();
            if let Some(slot) = self.slots.get_mut(slot_trim) {
                slot.record_eval_error(abs_log_err);
            }
        }

        let slot = self.slots.entry(slot_trim.to_string()).or_default();

        // 2. Double-count-normalized LOO decomposition:
        //    `poe2price -m` reports leave-one-out marginal ratios `price(item) / price(item \ m)`.
        //    On synergistic multi-mod items, multiplying raw LOO ratios double-counts shared
        //    synergy (e.g. prod = 26,000x on a 264 ex item), collapsing `implied_base` to 0.01 ex.
        //    When positive LOO log-factors exceed the actual lift above `base_prior`, scale positive
        //    log-factors proportionally so `base * prod(adj_factors) == est.price_ex` while keeping
        //    every mod's relative importance intact.
        let base_prior = slot
            .base_ex_by_type
            .get(base_trim)
            .or_else(|| slot.base_ex_by_type.get(DEFAULT_BASE_TYPE_KEY))
            .map(|s| s.value)
            .filter(|v| v.is_finite() && *v >= 1.0)
            .unwrap_or(5.0);
        let mut pos_log_sum = 0.0_f64;
        let mut neg_log_sum = 0.0_f64;
        for (_, factor) in grouped.values() {
            let lm = factor.ln().clamp(MIN_LOG_MULT, MAX_LOG_MULT);
            if lm > 0.0 {
                pos_log_sum += lm;
            } else {
                neg_log_sum += lm;
            }
        }
        let needed_pos_lift = (est.price_ex.ln() - base_prior.ln() - neg_log_sum).max(0.5);
        let pos_scale = if pos_log_sum > needed_pos_lift && pos_log_sum > 1e-6 {
            (needed_pos_lift / pos_log_sum).clamp(0.25, 1.0)
        } else {
            1.0
        };

        // 3. Update each mod's quantized roll knot with 48h time-decayed EWMA
        let mut prod_factors = 1.0_f64;
        for (mod_key, (roll, factor)) in &grouped {
            let raw_log = factor.ln().clamp(MIN_LOG_MULT, MAX_LOG_MULT);
            let mut adj_log = if raw_log > 0.0 {
                (raw_log * pos_scale).clamp(MIN_LOG_MULT, MAX_LOG_MULT)
            } else {
                raw_log
            };
            if is_rarity_downgrade_mod_key(mod_key) {
                adj_log = adj_log.min(0.0);
            }
            slot.get_or_insert_mod_curve_mut(mod_key)
                .observe(*roll, adj_log, 1.0, now_s);
            prod_factors *= adj_log.exp();
        }

        // 4. Update implied base intercept for both specific base_type and "__default__"
        let implied_base = (est.price_ex / prod_factors.max(1e-4)).clamp(1.0, 2_500.0);
        if !base_trim.is_empty() {
            slot.base_ex_by_type
                .entry(base_trim.to_string())
                .or_default()
                .observe_positive_log_ewma(implied_base, 1.0, now_s);
        }
        slot.base_ex_by_type
            .entry(DEFAULT_BASE_TYPE_KEY.to_string())
            .or_default()
            .observe_positive_log_ewma(implied_base, 0.5, now_s);

        self.total_poe2price_obs = self.total_poe2price_obs.saturating_add(1);
        self.updated_at_utc = now_utc_string();
    }

    /// Gently teach neutral (`1.0x`, `log_mult = 0.0`, low weight `0.25`) knots for non-chase
    /// explicit mods present on an item that `poe2price -m` evaluated with high confidence (`>= 40`)
    /// without emitting a non-1.0 factor, preventing neutral filler mods from staying permanently
    /// unseen.
    pub fn observe_neutral_item_features(
        &mut self,
        slot_key: &str,
        item_text: &str,
        parsed: &ParsedItem,
        est: &Poe2PriceEstimate,
        now_s: u64,
    ) {
        if est.confidence < 40 {
            return;
        }
        self.invalidate_cross_slot_index();
        let Some(slot) = self.slots.get_mut(slot_key.trim()) else {
            return;
        };
        let emitted: HashSet<String> = est
            .mod_factors
            .iter()
            .filter(|mf| !is_pseudo_or_template_factor(&mf.text))
            .map(|mf| normalize_mod_key_and_roll(&mf.text).0.to_ascii_lowercase())
            .collect();
        for (mod_key, roll) in extract_model_features(item_text, parsed) {
            if is_gbdt_structural_feature(&mod_key)
                || emitted.contains(&mod_key.to_ascii_lowercase())
            {
                continue;
            }
            // Never dilute chase skill/spirit/ms mods with neutral priors
            if mod_key.to_ascii_lowercase().contains("level of all ") {
                continue;
            }
            slot.get_or_insert_mod_curve_mut(&mod_key)
                .observe(roll, 0.0, 0.25, now_s);
        }
    }

    /// Online teacher update from live Trade2 comparables (`F9` / Merchant / Craft Stash).
    ///
    /// Only updates when `comp_count >= 4 && reliability != PriceReliability::Low && live_fair_ex > 0`.
    /// Applies a bounded online gradient step (`lr = 0.22`) distributing `40%` of the log residual
    /// to `base_ex_by_type[base_type]` and `60%` across the item's known non-overridden mod knots.
    ///
    /// **INVARIANT:** `overrides` is immutable (`&ModelOverridesFile`) — live comp updates NEVER
    /// modify or overwrite `model_overrides.json`.
    #[allow(clippy::too_many_arguments)]
    pub fn observe_live_comps(
        &mut self,
        overrides: &ModelOverridesFile,
        slot_key: &str,
        base_type: &str,
        item_text: &str,
        parsed: &ParsedItem,
        live_fair_ex: f64,
        reliability: PriceReliability,
        comp_count: usize,
        now_s: u64,
    ) -> bool {
        self.invalidate_cross_slot_index();
        let slot_trim = slot_key.trim();
        let base_trim = base_type.trim();
        if slot_trim.is_empty()
            || comp_count < 4
            || reliability == PriceReliability::Low
            || !live_fair_ex.is_finite()
            || live_fair_ex <= 0.0
        {
            return false;
        }

        // Never bootstrap a brand-new 0-curve slot from finished endgame live comps (that would
        // dump multi-Divine crafted value straight into `base_ex`!). Wait until `poe2price -m` has
        // taught at least one mod curve for this slot.
        let has_learned_curves = self
            .slots
            .get(slot_trim)
            .is_some_and(|s| !s.mods.is_empty());
        if !has_learned_curves {
            return false;
        }

        let pred = self.predict_item_local(overrides, slot_trim, base_trim, item_text, parsed, 250.0);
        if pred.price_ex <= 0.0 {
            return false;
        }

        // Skip live-comp gradient steps when this item carries an unseen high-leverage chase mod
        // (e.g. +3 Minion Skills / 35% MS / +50 Spirit) so its value isn't misattributed to base_ex.
        let has_unseen_chase = pred
            .unseen_mods
            .iter()
            .any(|k| is_high_leverage_mod_key(k));
        if has_unseen_chase {
            return false;
        }

        let features = extract_model_features(item_text, parsed);
        let Some(slot) = self.slots.get_mut(slot_trim) else {
            return false;
        };

        // Collect known non-overridden mod curves present on this item
        let tunable: Vec<(String, f64)> = features
            .into_iter()
            .filter(|(k, _)| {
                lookup_mod_override(overrides, slot_trim, k).is_none()
                    && slot
                        .get_mod_curve(k)
                        .is_some_and(|(_, c)| !c.knots.is_empty())
            })
            .collect();
        if tunable.is_empty() {
            return false;
        }

        if pred.confidence >= 40 {
            let abs_log_err = (live_fair_ex / pred.price_ex).ln().abs();
            slot.record_eval_error(abs_log_err);
        }

        let delta = (live_fair_ex / pred.price_ex).ln().clamp(-1.2, 1.2);
        let lr = 0.22_f64;

        let base_step = 0.35 * lr * delta;
        if !base_trim.is_empty() {
            if let Some(st) = slot.base_ex_by_type.get_mut(base_trim) {
                st.apply_log_step(base_step, now_s);
            } else if let Some(def_val) = slot
                .base_ex_by_type
                .get(DEFAULT_BASE_TYPE_KEY)
                .map(|s| s.value)
                .filter(|v| v.is_finite() && *v > 0.0)
            {
                let mut seeded = DecayedStat {
                    value: def_val,
                    weight: 1.0,
                    samples: 1,
                    last_seen_epoch_s: now_s,
                };
                seeded.apply_log_step(base_step, now_s);
                slot.base_ex_by_type.insert(base_trim.to_string(), seeded);
            }
        }
        if let Some(def_st) = slot.base_ex_by_type.get_mut(DEFAULT_BASE_TYPE_KEY) {
            def_st.apply_log_step(base_step * 0.5, now_s);
        }

        let per_mod_step = (0.65 * lr * delta) / (tunable.len() as f64);
        for (mod_key, roll) in tunable {
            if let Some(curve) = slot.get_mod_curve_mut(&mod_key) {
                curve.apply_nearest_log_step(roll, per_mod_step, now_s);
                if is_rarity_downgrade_mod_key(&mod_key) {
                    for k in &mut curve.knots {
                        if k.log_mult > 0.0 {
                            k.log_mult = 0.0;
                        }
                    }
                }
            }
        }

        self.total_live_comp_obs = self.total_live_comp_obs.saturating_add(1);
        self.updated_at_utc = now_utc_string();
        true
    }

    /// Fit or refine a slot's `base_ex_by_type` and `ModFactorCurve` roll knots purely from
    /// ground-truth market observations (Trade2 live-surface listings, ingested Trade2 comps,
    /// and completed Ange sales) using deterministic L2-regularized log-linear regression.
    ///
    /// Zero third-party `poe2price` dependency — works for every PoE2 slot and calibrates
    /// `rolling_abs_log_err` directly from observed prediction residuals.
    pub fn fit_slot_from_examples(
        &mut self,
        overrides: &ModelOverridesFile,
        slot_key: &str,
        examples: &[SlotTrainingExample],
        now_s: u64,
    ) -> usize {
        self.fit_slot_from_examples_with_gbdt_config(
            overrides,
            slot_key,
            examples,
            now_s,
            GbdtConfig::default(),
        )
    }

    /// Fit or refine a slot's `base_ex_by_type`, `ModFactorCurve`, and optional [`SlotGbdtModel`]
    /// using an explicit [`GbdtConfig`] (used by out-of-sample CV & controlled ablations).
    pub fn fit_slot_from_examples_with_gbdt_config(
        &mut self,
        overrides: &ModelOverridesFile,
        slot_key: &str,
        examples: &[SlotTrainingExample],
        now_s: u64,
        gbdt_cfg: GbdtConfig,
    ) -> usize {
        self.invalidate_cross_slot_index();
        let slot_trim = slot_key.trim();
        if slot_trim.is_empty() || examples.len() < 6 {
            return 0;
        }

        let max_ts = examples
            .iter()
            .filter(|ex| {
                ex.price_ex.is_finite()
                    && ex.price_ex > 0.0
                    && ex.sample_weight.is_finite()
                    && ex.sample_weight > 0.0
                    && !ex.features.is_empty()
            })
            .map(|ex| ex.timestamp_s)
            .max()
            .unwrap_or(0);
        let weighted_owned: Vec<SlotTrainingExample> = examples
            .iter()
            .filter(|ex| {
                ex.price_ex.is_finite()
                    && ex.price_ex > 0.0
                    && ex.sample_weight.is_finite()
                    && ex.sample_weight > 0.0
                    && !ex.features.is_empty()
            })
            .map(|ex| {
                let mut cloned = ex.clone();
                if max_ts > 0 && ex.timestamp_s > 0 && max_ts > ex.timestamp_s {
                    let age_days = (max_ts - ex.timestamp_s) as f64 / 86_400.0;
                    let decay = 0.5_f64.powf(age_days / 7.0).clamp(0.35, 1.0);
                    cloned.sample_weight = (cloned.sample_weight * decay).max(0.1);
                }
                cloned
            })
            .collect();
        let valid: Vec<&SlotTrainingExample> = weighted_owned.iter().collect();
        if valid.len() < 6 {
            return 0;
        }

        // 1. Initialize per-base-type log-intercepts around each base's lower-decile market price
        //    so joint non-negative isotonic regression lets positive modifier curves carry their
        //    true marginal lift instead of soaking up required stats into `base_ex`.
        let mut all_prices: Vec<f64> = valid.iter().map(|ex| ex.price_ex).collect();
        all_prices.sort_by(f64::total_cmp);
        let raw_p10 = all_prices[(all_prices.len() * 10) / 100];
        // Reject tiny high-price-only samples (e.g. 6 chase Bows at 20-300d with zero floor
        // listings) so they never write a 6,000+ ex blank base intercept; they cleanly fall back
        // to their full-surface same-category peer until real floor coverage exists.
        if valid.len() < 12 && raw_p10 > 1_500.0 {
            return 0;
        }
        let slot_p10 = raw_p10.clamp(1.0, 2_500.0);

        let mut prices_by_bt: BTreeMap<String, Vec<f64>> = BTreeMap::new();
        for ex in &valid {
            let bt = ex.base_type.trim();
            if !bt.is_empty() {
                prices_by_bt.entry(bt.to_string()).or_default().push(ex.price_ex);
            }
        }
        let mut log_base_map: BTreeMap<String, (f64, u64)> = BTreeMap::new();
        log_base_map.insert(
            DEFAULT_BASE_TYPE_KEY.to_string(),
            (slot_p10.ln(), valid.len() as u64),
        );
        for (bt, vals) in prices_by_bt {
            // Initialize every base type at `slot_p10` so bimodal chase-only bases (e.g. a base
            // appearing only in divine-tier listings with 0 floor rows) never start inflated and
            // steal marginal lift from modifier/DPS/ES curves; genuinely stronger bases still
            // separate cleanly during the 96-epoch joint fit.
            if vals.len() >= 3 {
                log_base_map.insert(bt, (slot_p10.ln(), vals.len() as u64));
            }
        }

        // 2. Count feature-bucket support deterministically (`BTreeMap` -> bit-exact order).
        type BucketKey = (String, i64);
        let mut bucket_support: BTreeMap<BucketKey, (f64, u64, f64, u64)> = BTreeMap::new();
        let mut mod_doc_count: BTreeMap<String, usize> = BTreeMap::new();
        let mut canon_by_low: HashMap<String, String> = HashMap::new();
        let mut ex_buckets: Vec<Vec<BucketKey>> = Vec::with_capacity(valid.len());
        for ex in &valid {
            let has_es_hdr = ex.features.iter().any(|(k, v)| k == "Energy Shield: #" && *v > 0.0);
            let has_ar_hdr = ex.features.iter().any(|(k, v)| k == "Armour: #" && *v > 0.0);
            let has_ev_hdr = ex.features.iter().any(|(k, v)| k == "Evasion Rating: #" && *v > 0.0);
            let has_dps_hdr = ex.features.iter().any(|(k, v)| k == "Weapon DPS: #" && *v > 0.0);
            let mut bks: Vec<BucketKey> = Vec::with_capacity(ex.features.len());
            let mut seen_mods_in_ex: HashSet<String> = HashSet::new();
            for (mk, roll) in &ex.features {
                if mk.trim().is_empty() || is_gbdt_structural_feature(mk) || !roll.is_finite() {
                    continue;
                }
                if is_redundant_local_header_mod(
                    slot_trim,
                    mk,
                    has_es_hdr,
                    has_ar_hdr,
                    has_ev_hdr,
                    has_dps_hdr,
                ) {
                    continue;
                }
                let mk_low = mk.to_ascii_lowercase();
                let canon_mk = canon_by_low
                    .entry(mk_low.clone())
                    .or_insert_with(|| mk.clone())
                    .clone();
                if seen_mods_in_ex.insert(mk_low) {
                    *mod_doc_count.entry(canon_mk.clone()).or_insert(0) += 1;
                }
                let q = quantize_roll(*roll);
                let qi = (q * 10.0).round() as i64;
                let bk = (canon_mk, qi);
                let entry = bucket_support.entry(bk.clone()).or_insert((0.0, 0, q, 0));
                entry.0 += ex.sample_weight;
                entry.1 = entry.1.saturating_add(1);
                entry.3 = entry.3.max(if ex.timestamp_s > 0 { ex.timestamp_s } else { now_s });
                bks.push(bk);
            }
            ex_buckets.push(bks);
        }

        // Keep only buckets observed >= 2 distinct times so a single 6-mod outlier item can never
        // create an unidentifiable 1-sample modifier knot. Require >= 20 samples for the binary
        // `Item Level >= 82` feature so sparse slots cannot invent a 4x-5x ilvl-82 jump (Bug 18).
        let mut log_w: BTreeMap<BucketKey, f64> = BTreeMap::new();
        for (bk, &(_, cnt, _, _)) in &bucket_support {
            let min_cnt = if bk.0.eq_ignore_ascii_case(ILVL_82_FEAT) {
                ILVL_82_MIN_SAMPLES
            } else {
                2
            };
            if cnt >= min_cnt && lookup_mod_override(overrides, slot_trim, &bk.0).is_none() {
                log_w.insert(bk.clone(), 0.0);
            }
        }
        if log_w.is_empty() {
            return 0;
        }

        // Pre-index sorted roll buckets per mod_key for adjacent-knot spline smoothness and
        // non-negative monotone (PAVA) projection.
        let mut knots_by_mod: BTreeMap<String, Vec<BucketKey>> = BTreeMap::new();
        for bk in log_w.keys() {
            knots_by_mod.entry(bk.0.clone()).or_default().push(bk.clone());
        }
        for v in knots_by_mod.values_mut() {
            v.sort_by_key(|bk| bk.1);
        }

        // 3. Deterministic 96-epoch joint L2-regularized isotonic (non-negative monotone PAVA)
        //    spline regression: fits `log_base[base_type]` + `log_w[(mod_key, roll_bucket)]`
        //    simultaneously with Huber residual clipping, adjacent-knot smoothness, and exact
        //    Euclidean projection onto `0 <= w_0 <= w_1 <= ... <= w_{k-1}` for positive stats.
        //    Lighter L2 (0.992), wider Huber clip (2.5), and 96 epochs prevent severe bimodal
        //    under-fitting on slots mixing 1-ex floor listings with divine-tier endgame gear.
        const EPOCHS: usize = 96;
        let min_log_base = 2.0_f64.ln();
        let max_log_base = 25_000.0_f64.ln();
        let mut epoch_abs_errs: Vec<f64> = Vec::with_capacity(valid.len());
        let q95_add_idx = ((valid.len().saturating_sub(1)) * 95) / 100;
        let mut add_huber_delta = 5.0_f64;
        for epoch in 0..EPOCHS {
            let lr = 0.12 / (1.0 + 0.04 * (epoch as f64));
            epoch_abs_errs.clear();
            for (ex, bks) in valid.iter().zip(&ex_buckets) {
                let bt_key = if log_base_map.contains_key(ex.base_type.trim()) {
                    ex.base_type.trim()
                } else {
                    DEFAULT_BASE_TYPE_KEY
                };
                let base_log = log_base_map
                    .get(bt_key)
                    .map_or(slot_p10.ln(), |x| x.0);

                let mut active: Vec<&BucketKey> = Vec::new();
                let mut log_pred = base_log;
                for bk in bks {
                    if let Some(ov_mult) = lookup_mod_override(overrides, slot_trim, &bk.0) {
                        log_pred += ov_mult.ln();
                    } else if let Some(&w) = log_w.get(bk) {
                        log_pred += w;
                        active.push(bk);
                    }
                }
                let syn_m = evaluate_synergy_overrides(
                    overrides,
                    slot_trim,
                    ex.base_type.trim(),
                    "",
                    &ex.features,
                );
                log_pred += syn_m.ln();

                // Adaptive Huber-clamped log residual (Friedman q95, floored at 2.5, capped at 6.0)
                let raw_err = ex.price_ex.ln() - log_pred;
                epoch_abs_errs.push(raw_err.abs());
                let err = raw_err.clamp(-add_huber_delta, add_huber_delta);
                let w_ex = ex.sample_weight.min(3.0);
                let denom = (active.len() as f64) + 2.0;

                // Update base intercept jointly (so dead/common mods stay near log(1.0) = 0.0!)
                if let Some(b_entry) = log_base_map.get_mut(bt_key) {
                    b_entry.0 = (b_entry.0 + (lr * 0.65 * w_ex * err) / denom)
                        .clamp(min_log_base, max_log_base);
                }
                if bt_key != DEFAULT_BASE_TYPE_KEY
                    && let Some(def_entry) = log_base_map.get_mut(DEFAULT_BASE_TYPE_KEY)
                {
                    def_entry.0 = (def_entry.0 + (lr * 0.18 * w_ex * err) / denom)
                        .clamp(min_log_base, max_log_base);
                }

                let step = (lr * w_ex * err) / denom;
                for bk in active {
                    if let Some(w) = log_w.get_mut(bk) {
                        *w = (*w + step).clamp(MIN_LOG_MULT, MAX_LOG_MULT);
                    }
                }
            }
            if !epoch_abs_errs.is_empty() {
                epoch_abs_errs.sort_by(f64::total_cmp);
                add_huber_delta = epoch_abs_errs[q95_add_idx].clamp(2.5, 6.0);
            }

            // Support-aware Ridge L2 shrinkage on mod log-weights toward 0.0 (neutral 1.0x):
            // quadratic sample-count penalty (`0.04 / cnt^2`) prevents sparse 2-3 sample outlier
            // knots from exploding to 5x-7x while leaving well-supported (`cnt >= 5`) mods intact.
            for (bk, w) in log_w.iter_mut() {
                let cnt = bucket_support.get(bk).map_or(2, |s| s.1);
                let is_hdr = bk.0.starts_with("Quality")
                    || bk.0.starts_with("Rune Sockets:")
                    || bk.0.starts_with("Energy Shield:")
                    || bk.0.starts_with("Armour:")
                    || bk.0.starts_with("Evasion Rating:")
                    || bk.0.starts_with("Weapon DPS:")
                    || bk.0.starts_with("Item Rarity:")
                    || bk.0.starts_with("Item Level");
                let decay = if is_hdr {
                    0.992
                } else {
                    let c = cnt.max(2) as f64;
                    (0.992 - 0.04 / (c * c)).clamp(0.95, 0.992)
                };
                *w *= decay;
            }

            // Empirical-Bayes shrinkage on per-base intercepts toward __default__ so small-sample
            // high-tier query bases never swallow modifier multipliers.
            let def_log = log_base_map
                .get(DEFAULT_BASE_TYPE_KEY)
                .map_or(slot_p10.ln(), |x| x.0);
            for (bt, (b_log, cnt)) in log_base_map.iter_mut() {
                if bt == DEFAULT_BASE_TYPE_KEY {
                    continue;
                }
                let shrink = 1.0 - 0.035 / (1.0 + 0.15 * (*cnt as f64));
                *b_log = (def_log + shrink * (*b_log - def_log)).clamp(min_log_base, max_log_base);
            }

            // Adjacent-knot fused-ridge smoothness + gauge-invariant weighted PAVA monotonicity:
            // 1. Project every positive feature onto `v_0 <= v_1 <= ... <= v_{k-1}` via weighted PAVA.
            // 2. If the lowest knot `v_0 < 0`:
            //    - For common/universal slot features (`freq >= 0.35`, e.g. Energy Shield, Weapon DPS,
            //      Movement Speed, Spirit), shift the entire curve UP by `-v_0` and transfer `-v_0 * freq`
            //      into `log_base` (exact gauge-invariant re-centering: preserves every prediction while
            //      preventing bottom-half flattening and eliminating negative-baseline artifacts!).
            //    - For sparse optional mods (`freq < 0.35`), clamp `v_i >= 0.0` so dead/confounded mods
            //      never acquire `< 1.0x` penalties.
            let n_valid_f = valid.len() as f64;
            for (mod_key, bks) in &knots_by_mod {
                if bks.len() >= 2 {
                    let cur: Vec<f64> = bks.iter().map(|bk| log_w[bk]).collect();
                    for i in 0..bks.len() {
                        let target = if i == 0 {
                            cur[1]
                        } else if i + 1 == bks.len() {
                            cur[i - 1]
                        } else {
                            0.5 * (cur[i - 1] + cur[i + 1])
                        };
                        if let Some(w) = log_w.get_mut(&bks[i]) {
                            *w = (0.92 * cur[i] + 0.08 * target).clamp(MIN_LOG_MULT, MAX_LOG_MULT);
                        }
                    }
                }
                if is_nonnegative_monotone_feature(mod_key) {
                    let mut vals: Vec<f64> = bks.iter().map(|bk| log_w[bk]).collect();
                    let wts: Vec<f64> = bks
                        .iter()
                        .map(|bk| bucket_support.get(bk).map_or(1.0, |s| s.0.max(1.0)))
                        .collect();
                    project_monotone(&mut vals, &wts);
                    let freq = (mod_doc_count.get(mod_key).copied().unwrap_or(0) as f64) / n_valid_f;
                    if let Some(&min_v) = vals.first()
                        && min_v < 0.0
                    {
                        if bks.len() >= 2 && freq >= 0.35 {
                            let shift = -min_v;
                            for v in &mut vals {
                                *v += shift;
                            }
                            let base_delta = shift * freq;
                            for (b_log, _) in log_base_map.values_mut() {
                                *b_log = (*b_log - base_delta).clamp(min_log_base, max_log_base);
                            }
                        } else {
                            for v in &mut vals {
                                *v = v.max(0.0);
                            }
                        }
                    }
                    let upper = if mod_key.eq_ignore_ascii_case(ILVL_82_FEAT) {
                        ILVL_82_MAX_LOG_MULT
                    } else {
                        MAX_LOG_MULT
                    };
                    for (bk, v) in bks.iter().zip(vals) {
                        if let Some(w) = log_w.get_mut(bk) {
                            *w = v.clamp(0.0, upper);
                        }
                    }
                } else if is_rarity_downgrade_mod_key(mod_key) {
                    for bk in bks {
                        if let Some(w) = log_w.get_mut(bk) {
                            *w = w.clamp(MIN_LOG_MULT, 0.0);
                        }
                    }
                }
            }
        }

        // 4. Write freshly fitted bases and mod curves (in LOG-SPACE!) into `SlotFactorModel`.
        //    When we have >= 8 ground-truth market examples, replace any stale prior curves cleanly
        //    so old third-party estimates cannot pollute real Trade2 / Ange fits.
        let slot = self.slots.entry(slot_trim.to_string()).or_default();
        if valid.len() >= 8 {
            slot.base_ex_by_type.clear();
            slot.mods.clear();
            slot.eval_count = 0;
            slot.rolling_abs_log_err = 0.0;
            slot.gbdt = None;
            slot.comp_base_types.clear();
            slot.comp_feature_vocab.clear();
            slot.comp_prototypes.clear();
            slot.slot_drift_abs = 0.0;
            slot.comp_idx = LazyCompIndex::default();
        }
        // Record empirical training-fold log-Exalted price quantiles for data-driven upper-tail
        // liquidity calibration (computed strictly from this slot's training examples).
        if all_prices.len() >= GBDT_MIN_SAMPLES {
            let n_p = all_prices.len();
            let q_log = |num: usize, den: usize| -> f64 {
                let idx = ((n_p.saturating_sub(1)) * num) / den;
                all_prices[idx].max(0.1).ln()
            };
            slot.train_log_p50 = round_4dp(q_log(50, 100));
            slot.train_log_p75 = round_4dp(q_log(75, 100));
            slot.train_log_p85 = round_4dp(q_log(85, 100));
            slot.train_log_p95 = round_4dp(q_log(95, 100));
        } else {
            slot.train_log_p50 = 0.0;
            slot.train_log_p75 = 0.0;
            slot.train_log_p85 = 0.0;
            slot.train_log_p95 = 0.0;
        }
        for (bt, (b_log, cnt)) in &log_base_map {
            let b_ex = b_log.exp().clamp(MIN_BASE_EX, MAX_BASE_EX);
            let entry = slot.base_ex_by_type.entry(bt.clone()).or_insert(DecayedStat {
                value: b_ex,
                weight: 0.0,
                samples: 0,
                last_seen_epoch_s: now_s,
            });
            if entry.samples == 0 {
                entry.value = round_4dp(b_ex);
                entry.weight = (*cnt as f64).min(25.0);
                entry.samples = *cnt;
                entry.last_seen_epoch_s = now_s;
            } else {
                entry.value = round_4dp((0.35 * entry.value + 0.65 * b_ex).clamp(MIN_BASE_EX, MAX_BASE_EX));
                entry.samples = entry.samples.saturating_add(*cnt);
                entry.last_seen_epoch_s = entry.last_seen_epoch_s.max(now_s);
            }
        }

        let mut knots_written = 0usize;
        for (bk, &lw) in &log_w {
            let Some(&(tot_w, cnt, q_roll, ts)) = bucket_support.get(bk) else {
                continue;
            };
            // IMPORTANT: `ModFactorCurve::observe` takes `log_mult` in LOG-SPACE (NOT `lw.exp()`!).
            let curve = slot.mods.entry(bk.0.clone()).or_default();
            let obs_w = tot_w.clamp(1.0, 18.0);
            let upper = if is_rarity_downgrade_mod_key(&bk.0) {
                0.0
            } else if bk.0.eq_ignore_ascii_case(ILVL_82_FEAT) {
                ILVL_82_MAX_LOG_MULT
            } else {
                MAX_LOG_MULT
            };
            let lower = if bk.0.eq_ignore_ascii_case(ILVL_82_FEAT) {
                0.0
            } else {
                MIN_LOG_MULT
            };
            curve.observe(q_roll, lw.clamp(lower, upper), obs_w, ts);
            if let Some(k) = curve.knots.iter_mut().find(|k| (k.roll - q_roll).abs() < 1e-6) {
                k.samples = cnt;
            }
            if curve.total_samples < cnt {
                curve.total_samples = cnt;
            }
            knots_written += 1;
        }

        // 4b. Fit pure-Rust interaction-aware GBDT regressor when >= 30 valid examples exist
        //     for this slot (0 hardcoded mod lists/slot names; blends smoothly via alpha).
        if valid.len() >= GBDT_MIN_SAMPLES {
            let base_lookup_map = slot.base_ex_by_type.clone();
            slot.gbdt = SlotGbdtModel::fit_with_config(
                &weighted_owned,
                |bt| {
                    base_lookup_map
                        .get(bt)
                        .or_else(|| base_lookup_map.get(DEFAULT_BASE_TYPE_KEY))
                        .map_or(slot_p10, |s| s.value)
                },
                slot_trim,
                gbdt_cfg,
            );
        }

        let has_gbdt = slot.gbdt.is_some();

        // 4c. Build compact training-fold Comp-Bracketing prototypes (`k81`) using ONLY this
        //     training fold's fitted base model (`HybridBaseOnly`, zero test/Ange leakage!).
        let mut comp_base_types: Vec<String> = Vec::new();
        let mut base_id_map: HashMap<String, u16> = HashMap::new();
        let mut comp_feature_vocab: Vec<String> = Vec::new();
        let mut feat_id_map: HashMap<String, u16> = HashMap::new();
        let mut comp_prototypes: Vec<CompPrototype> = Vec::with_capacity(valid.len());
        let neutral_ov = ModelOverridesFile::default();
        for ex in &valid {
            // Compute the training-fold base model prediction `f_hat(c)` BEFORE upper-tail
            // liquidity compression by evaluating `HybridBaseOnly` and inverting any tail factor.
            let base_pred = self.predict_from_features_inner(
                &neutral_ov,
                slot_trim,
                ex.base_type.trim(),
                "",
                &ex.features,
                300.0,
                PredictBlendMode::HybridBaseOnly(LOCAL_MODEL_GBDT_ALPHA_MAX),
                true,
                false,
            );
            if !base_pred.price_ex.is_finite() || base_pred.price_ex <= 0.0 {
                continue;
            }
            let raw_base_ex = if base_pred.liquidity_factor > 0.0 && base_pred.liquidity_factor < 1.0 {
                (base_pred.price_ex / base_pred.liquidity_factor).max(0.1)
            } else {
                base_pred.price_ex
            };
            let model_ln_ex = raw_base_ex.ln() as f32;

            let bt_trim = ex.base_type.trim();
            let bt_low = bt_trim.to_ascii_lowercase();
            let base_type_id = if let Some(&id) = base_id_map.get(&bt_low) {
                id
            } else if let Ok(id) = u16::try_from(comp_base_types.len()) {
                comp_base_types.push(bt_trim.to_string());
                base_id_map.insert(bt_low, id);
                id
            } else {
                0
            };

            let (val_feats, total_score) = comp_policy::build_comp_prototype_val_feats(
                self.slots.get(slot_trim),
                slot_trim,
                &ex.features,
                &mut comp_feature_vocab,
                &mut feat_id_map,
            );
            comp_prototypes.push(CompPrototype {
                base_type_id,
                ln_clear_ex: ex.price_ex.max(0.1).ln() as f32,
                model_ln_ex,
                total_score,
                sample_weight: ex.sample_weight.clamp(0.1, 3.0) as f32,
                observed_epoch_s: ex.timestamp_s,
                val_feats,
            });
        }
        // Causally measure training-fold regime drift (`<=48h` vs `>48h` mean residual) for
        // adaptive drift-triggered comp recency half-life (`M4b`).
        let mut recent_resid_sum = 0.0_f64;
        let mut recent_resid_n = 0usize;
        let mut older_resid_sum = 0.0_f64;
        let mut older_resid_n = 0usize;
        if max_ts > 0 {
            for proto in &comp_prototypes {
                if proto.observed_epoch_s == 0 {
                    continue;
                }
                let resid = (f64::from(proto.ln_clear_ex) - f64::from(proto.model_ln_ex))
                    .clamp(-2.5, 2.5);
                if max_ts.saturating_sub(proto.observed_epoch_s) <= 48 * 3600 {
                    recent_resid_sum += resid;
                    recent_resid_n += 1;
                } else {
                    older_resid_sum += resid;
                    older_resid_n += 1;
                }
            }
        }
        let slot_drift_abs = if recent_resid_n >= 5 && older_resid_n >= 5 {
            ((recent_resid_sum / (recent_resid_n as f64))
                - (older_resid_sum / (older_resid_n as f64)))
            .abs()
            .clamp(0.0, 2.0) as f32
        } else {
            0.0_f32
        };
        if let Some(slot) = self.slots.get_mut(slot_trim) {
            slot.comp_base_types = comp_base_types;
            slot.comp_feature_vocab = comp_feature_vocab;
            slot.comp_prototypes = comp_prototypes;
            slot.slot_drift_abs = slot_drift_abs;
            slot.comp_idx = LazyCompIndex::default();
        }

        // 5. Measure calibrated residual error across all valid examples using the ACTUAL fitted
        //    Hybrid (GBDT + additive + comp-bracket) model rather than raw additive curves alone,
        //    with a gentle finite-sample degrees-of-freedom adjustment so small GBDT slots stay
        //    honestly calibrated.
        let mut abs_err_sum = 0.0_f64;
        let mut err_n = 0usize;
        for ex in &valid {
            let pred = self.predict_from_features_inner(
                overrides,
                slot_trim,
                ex.base_type.trim(),
                "",
                &ex.features,
                300.0,
                PredictBlendMode::HybridBaseOnly(LOCAL_MODEL_GBDT_ALPHA_MAX),
                true,
                false,
            );
            if pred.price_ex.is_finite() && pred.price_ex > 0.0 {
                abs_err_sum += (ex.price_ex.ln() - pred.price_ex.ln()).abs().min(2.5);
                err_n += 1;
            }
        }
        if err_n >= 4
            && let Some(slot) = self.slots.get_mut(slot_trim)
        {
            let dof_mult = if has_gbdt {
                1.0 + (24.0 / (err_n as f64 + 24.0)) * 0.45
            } else {
                1.0
            };
            let mean_err = ((abs_err_sum / (err_n as f64)) * dof_mult).clamp(0.16, 1.50);
            if slot.eval_count < 3 {
                slot.rolling_abs_log_err = round_4dp(mean_err);
                slot.eval_count = err_n as u64;
            } else {
                slot.rolling_abs_log_err =
                    round_4dp(0.35 * slot.rolling_abs_log_err + 0.65 * mean_err);
                slot.eval_count = slot.eval_count.saturating_add(err_n.min(50) as u64);
            }
        }

        self.total_live_comp_obs = self.total_live_comp_obs.saturating_add(valid.len() as u64);
        self.updated_at_utc = now_utc_string();
        knots_written
    }
}

fn render_mod_with_roll(mod_key: &str, roll: f64) -> String {
    if !mod_key.contains('#') {
        return mod_key.to_string();
    }
    let roll_str = if (roll - roll.round()).abs() < 1e-4 {
        format!("{}", roll.round() as i64)
    } else {
        format!("{roll:.1}")
    };
    mod_key.replacen('#', &roll_str, 1)
}

// ---------------------------------------------------------------------------
// Disk Persistence + Mtime/Size-Validated In-Memory Cache (<0.05ms hot reads)
// ---------------------------------------------------------------------------

#[derive(Clone)]
struct CachedFile<T> {
    modified: Option<SystemTime>,
    len: u64,
    value: T,
}

static MODEL_CACHE: OnceLock<Mutex<HashMap<PathBuf, CachedFile<Arc<LocalFactorModel>>>>> =
    OnceLock::new();
static OVERRIDES_CACHE: OnceLock<Mutex<HashMap<PathBuf, CachedFile<Arc<ModelOverridesFile>>>>> =
    OnceLock::new();
static MODEL_UPDATE_LOCK: OnceLock<Mutex<()>> = OnceLock::new();

fn file_sig(path: &Path) -> Option<(Option<SystemTime>, u64)> {
    let meta = fs::metadata(path).ok()?;
    Some((meta.modified().ok(), meta.len()))
}

fn quarantine_corrupt_file(path: &Path, reason: &str) {
    let ts = now_epoch_secs();
    let stem = path
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| "file".to_string());
    let ext = path
        .extension()
        .map(|s| format!(".{}", s.to_string_lossy()))
        .unwrap_or_default();
    let backup = path.with_file_name(format!("{stem}.corrupt-{ts}{ext}"));
    let _ = fs::rename(path, &backup);
    eprintln!(
        "[poe2-merchant] warning: quarantined corrupt model file {} -> {} ({reason})",
        path.display(),
        backup.display()
    );
}

const LOCAL_MODEL_BIN_MAGIC: &[u8; 8] = b"P2LFM003";

fn system_time_parts(t: Option<SystemTime>) -> (u64, u32) {
    t.and_then(|st| st.duration_since(UNIX_EPOCH).ok())
        .map_or((0, 0), |d| (d.as_secs(), d.subsec_nanos()))
}

fn local_model_bin_path(json_path: &Path) -> PathBuf {
    json_path.with_extension("bin")
}

fn encode_local_model_bin(
    model: &LocalFactorModel,
    src_mtime: Option<SystemTime>,
    src_len: u64,
) -> Vec<u8> {
    let mut out = Vec::with_capacity(2 * 1024 * 1024);
    let push_str = |buf: &mut Vec<u8>, s: &str| {
        let b = s.as_bytes();
        buf.extend_from_slice(&(b.len() as u32).to_le_bytes());
        buf.extend_from_slice(b);
    };
    let (m_secs, m_nanos) = system_time_parts(src_mtime);
    out.extend_from_slice(LOCAL_MODEL_BIN_MAGIC);
    out.extend_from_slice(&m_secs.to_le_bytes());
    out.extend_from_slice(&m_nanos.to_le_bytes());
    out.extend_from_slice(&src_len.to_le_bytes());

    out.extend_from_slice(&model.schema_version.to_le_bytes());
    push_str(&mut out, &model.league);
    push_str(&mut out, &model.updated_at_utc);
    out.extend_from_slice(&model.total_poe2price_obs.to_le_bytes());
    out.extend_from_slice(&model.total_live_comp_obs.to_le_bytes());
    out.extend_from_slice(&model.ask_staleness_slope.to_le_bytes());

    out.extend_from_slice(&(model.slots.len() as u32).to_le_bytes());
    for (slot_key, slot) in &model.slots {
        push_str(&mut out, slot_key);
        out.extend_from_slice(&(slot.base_ex_by_type.len() as u32).to_le_bytes());
        for (bt, st) in &slot.base_ex_by_type {
            push_str(&mut out, bt);
            out.extend_from_slice(&st.value.to_le_bytes());
            out.extend_from_slice(&st.weight.to_le_bytes());
            out.extend_from_slice(&st.samples.to_le_bytes());
            out.extend_from_slice(&st.last_seen_epoch_s.to_le_bytes());
        }
        out.extend_from_slice(&(slot.mods.len() as u32).to_le_bytes());
        for (mk, curve) in &slot.mods {
            push_str(&mut out, mk);
            out.extend_from_slice(&(curve.knots.len() as u32).to_le_bytes());
            for k in &curve.knots {
                out.extend_from_slice(&k.roll.to_le_bytes());
                out.extend_from_slice(&k.log_mult.to_le_bytes());
                out.extend_from_slice(&k.weight.to_le_bytes());
                out.extend_from_slice(&k.samples.to_le_bytes());
                out.extend_from_slice(&k.last_seen_epoch_s.to_le_bytes());
            }
            out.extend_from_slice(&curve.total_samples.to_le_bytes());
            out.extend_from_slice(&curve.last_seen_epoch_s.to_le_bytes());
        }
        out.extend_from_slice(&slot.rolling_abs_log_err.to_le_bytes());
        out.extend_from_slice(&slot.eval_count.to_le_bytes());
        match &slot.gbdt {
            Some(g) => {
                out.push(1);
                g.encode_binary(&mut out);
            }
            None => out.push(0),
        }
        out.extend_from_slice(&(slot.archetypes.len() as u32).to_le_bytes());
        for arch in &slot.archetypes {
            out.push(arch.min_sockets);
            out.extend_from_slice(&(arch.target_families.len() as u32).to_le_bytes());
            for (side, fam, mt) in &arch.target_families {
                push_str(&mut out, side);
                push_str(&mut out, fam);
                out.push(*mt);
            }
            out.extend_from_slice(&arch.market_price_div.to_le_bytes());
            out.extend_from_slice(&arch.base_cost_div.to_le_bytes());
            out.extend_from_slice(&(arch.support as u64).to_le_bytes());
        }
        out.extend_from_slice(&slot.train_log_p50.to_le_bytes());
        out.extend_from_slice(&slot.train_log_p75.to_le_bytes());
        out.extend_from_slice(&slot.train_log_p85.to_le_bytes());
        out.extend_from_slice(&slot.train_log_p95.to_le_bytes());
        out.extend_from_slice(&(slot.comp_base_types.len() as u32).to_le_bytes());
        for bt in &slot.comp_base_types {
            push_str(&mut out, bt);
        }
        out.extend_from_slice(&(slot.comp_feature_vocab.len() as u32).to_le_bytes());
        for fk in &slot.comp_feature_vocab {
            push_str(&mut out, fk);
        }
        out.extend_from_slice(&slot.slot_drift_abs.to_le_bytes());
        out.extend_from_slice(&(slot.comp_prototypes.len() as u32).to_le_bytes());
        for proto in &slot.comp_prototypes {
            out.extend_from_slice(&proto.base_type_id.to_le_bytes());
            out.extend_from_slice(&proto.ln_clear_ex.to_le_bytes());
            out.extend_from_slice(&proto.model_ln_ex.to_le_bytes());
            out.extend_from_slice(&proto.total_score.to_le_bytes());
            out.extend_from_slice(&proto.sample_weight.to_le_bytes());
            out.extend_from_slice(&proto.observed_epoch_s.to_le_bytes());
            out.extend_from_slice(&(proto.val_feats.len() as u16).to_le_bytes());
            for &(fid, lm) in &proto.val_feats {
                out.extend_from_slice(&fid.to_le_bytes());
                out.extend_from_slice(&lm.to_le_bytes());
            }
        }
    }
    out
}

fn decode_local_model_bin(
    raw: &[u8],
    expected_mtime: Option<SystemTime>,
    expected_len: u64,
) -> Option<LocalFactorModel> {
    let mut cur = raw;
    let (magic, rest) = cur.split_at_checked(8)?;
    if magic != LOCAL_MODEL_BIN_MAGIC {
        return None;
    }
    cur = rest;
    let take_u8 = |c: &mut &[u8]| -> Option<u8> {
        let (head, rest) = c.split_at_checked(1)?;
        *c = rest;
        Some(head[0])
    };
    let take_u16 = |c: &mut &[u8]| -> Option<u16> {
        let (head, rest) = c.split_at_checked(2)?;
        *c = rest;
        Some(u16::from_le_bytes([head[0], head[1]]))
    };
    let take_u32 = |c: &mut &[u8]| -> Option<u32> {
        let (head, rest) = c.split_at_checked(4)?;
        *c = rest;
        Some(u32::from_le_bytes([head[0], head[1], head[2], head[3]]))
    };
    let take_f32 = |c: &mut &[u8]| -> Option<f32> {
        let (head, rest) = c.split_at_checked(4)?;
        *c = rest;
        Some(f32::from_le_bytes([head[0], head[1], head[2], head[3]]))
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
    let take_str = |c: &mut &[u8]| -> Option<String> {
        let len = take_u32(c)? as usize;
        let (head, rest) = c.split_at_checked(len)?;
        *c = rest;
        std::str::from_utf8(head).ok().map(str::to_string)
    };

    let (exp_secs, exp_nanos) = system_time_parts(expected_mtime);
    let m_secs = take_u64(&mut cur)?;
    let m_nanos = take_u32(&mut cur)?;
    let src_len = take_u64(&mut cur)?;
    if m_secs != exp_secs || m_nanos != exp_nanos || src_len != expected_len {
        return None;
    }

    let schema_version = take_u32(&mut cur)?;
    let league = take_str(&mut cur)?;
    let updated_at_utc = take_str(&mut cur)?;
    let total_poe2price_obs = take_u64(&mut cur)?;
    let total_live_comp_obs = take_u64(&mut cur)?;
    let ask_staleness_slope = take_f64(&mut cur)?;

    let n_slots = take_u32(&mut cur)? as usize;
    if n_slots > 512 {
        return None;
    }
    let mut slots = BTreeMap::new();
    for _ in 0..n_slots {
        let slot_key = take_str(&mut cur)?;
        let n_bases = take_u32(&mut cur)? as usize;
        if n_bases > 4096 {
            return None;
        }
        let mut base_ex_by_type = BTreeMap::new();
        for _ in 0..n_bases {
            let bt = take_str(&mut cur)?;
            let value = take_f64(&mut cur)?;
            let weight = take_f64(&mut cur)?;
            let samples = take_u64(&mut cur)?;
            let last_seen_epoch_s = take_u64(&mut cur)?;
            base_ex_by_type.insert(
                bt,
                DecayedStat {
                    value,
                    weight,
                    samples,
                    last_seen_epoch_s,
                },
            );
        }
        let n_mods = take_u32(&mut cur)? as usize;
        if n_mods > 4096 {
            return None;
        }
        let mut mods = BTreeMap::new();
        for _ in 0..n_mods {
            let mk = take_str(&mut cur)?;
            let n_knots = take_u32(&mut cur)? as usize;
            if n_knots > 1024 {
                return None;
            }
            let mut knots = Vec::with_capacity(n_knots);
            for _ in 0..n_knots {
                let roll = take_f64(&mut cur)?;
                let log_mult = take_f64(&mut cur)?;
                let weight = take_f64(&mut cur)?;
                let samples = take_u64(&mut cur)?;
                let last_seen_epoch_s = take_u64(&mut cur)?;
                knots.push(ModRollKnot {
                    roll,
                    log_mult,
                    weight,
                    samples,
                    last_seen_epoch_s,
                });
            }
            let total_samples = take_u64(&mut cur)?;
            let last_seen_epoch_s = take_u64(&mut cur)?;
            mods.insert(
                mk,
                ModFactorCurve {
                    knots,
                    total_samples,
                    last_seen_epoch_s,
                },
            );
        }
        let rolling_abs_log_err = take_f64(&mut cur)?;
        let eval_count = take_u64(&mut cur)?;
        let gbdt = match take_u8(&mut cur)? {
            0 => None,
            1 => Some(SlotGbdtModel::decode_binary(&mut cur)?),
            _ => return None,
        };
        let n_arch = take_u32(&mut cur)? as usize;
        if n_arch > 1024 {
            return None;
        }
        let mut archetypes = Vec::with_capacity(n_arch);
        for _ in 0..n_arch {
            let min_sockets = take_u8(&mut cur)?;
            let n_fams = take_u32(&mut cur)? as usize;
            if n_fams > 32 {
                return None;
            }
            let mut target_families = Vec::with_capacity(n_fams);
            for _ in 0..n_fams {
                let side = take_str(&mut cur)?;
                let fam = take_str(&mut cur)?;
                let mt = take_u8(&mut cur)?;
                target_families.push((side, fam, mt));
            }
            let market_price_div = take_f64(&mut cur)?;
            let base_cost_div = take_f64(&mut cur)?;
            let support = take_u64(&mut cur)? as usize;
            archetypes.push(LearnedCraftArchetype {
                min_sockets,
                target_families,
                market_price_div,
                base_cost_div,
                support,
            });
        }
        let train_log_p50 = take_f64(&mut cur)?;
        let train_log_p75 = take_f64(&mut cur)?;
        let train_log_p85 = take_f64(&mut cur)?;
        let train_log_p95 = take_f64(&mut cur)?;
        let n_comp_bases = take_u32(&mut cur)? as usize;
        if n_comp_bases > 4096 {
            return None;
        }
        let mut comp_base_types = Vec::with_capacity(n_comp_bases);
        for _ in 0..n_comp_bases {
            comp_base_types.push(take_str(&mut cur)?);
        }
        let n_comp_vocab = take_u32(&mut cur)? as usize;
        if n_comp_vocab > 8192 {
            return None;
        }
        let mut comp_feature_vocab = Vec::with_capacity(n_comp_vocab);
        for _ in 0..n_comp_vocab {
            comp_feature_vocab.push(take_str(&mut cur)?);
        }
        let slot_drift_abs = take_f32(&mut cur)?;
        let n_comp_protos = take_u32(&mut cur)? as usize;
        if n_comp_protos > 50_000 {
            return None;
        }
        let mut comp_prototypes = Vec::with_capacity(n_comp_protos);
        for _ in 0..n_comp_protos {
            let base_type_id = take_u16(&mut cur)?;
            let ln_clear_ex = take_f32(&mut cur)?;
            let model_ln_ex = take_f32(&mut cur)?;
            let total_score = take_f32(&mut cur)?;
            let sample_weight = take_f32(&mut cur)?;
            let observed_epoch_s = take_u64(&mut cur)?;
            let n_vf = take_u16(&mut cur)? as usize;
            if n_vf > 128 {
                return None;
            }
            let mut val_feats = Vec::with_capacity(n_vf);
            for _ in 0..n_vf {
                let fid = take_u16(&mut cur)?;
                let lm = take_f32(&mut cur)?;
                val_feats.push((fid, lm));
            }
            comp_prototypes.push(CompPrototype {
                base_type_id,
                ln_clear_ex,
                model_ln_ex,
                total_score,
                sample_weight,
                observed_epoch_s,
                val_feats,
            });
        }
        slots.insert(
            slot_key,
            SlotFactorModel {
                base_ex_by_type,
                mods,
                rolling_abs_log_err,
                eval_count,
                gbdt,
                archetypes,
                train_log_p50,
                train_log_p75,
                train_log_p85,
                train_log_p95,
                comp_base_types,
                comp_feature_vocab,
                comp_prototypes,
                slot_drift_abs,
                mod_lower_idx: LazySlotIndex::default(),
                comp_idx: LazyCompIndex::default(),
            },
        );
    }
    if !cur.is_empty() {
        return None;
    }
    Some(LocalFactorModel {
        schema_version,
        league,
        updated_at_utc,
        total_poe2price_obs,
        total_live_comp_obs,
        ask_staleness_slope,
        slots,
        cross_slot_idx: LazyCrossSlotIndex::default(),
    })
}

/// Strictly load `local_factor_model.json` from disk: returns `Ok(empty)` ONLY on `NotFound`;
/// returns `Err` on parse or I/O failure so callers never silently overwrite a valid file on
/// transient read errors. Uses a transparent mtime+size-validated `local_factor_model.bin`
/// sidecar cache for ~10x faster cold CLI/GUI startups while keeping JSON as the canonical source.
pub fn load_local_factor_model_strict(league_dir: &Path, league: &str) -> Result<LocalFactorModel> {
    let path = local_factor_model_path(league_dir);
    let sig = file_sig(&path);
    if let Some((mtime, len)) = sig
        && len >= 16_384
    {
        let bin_path = local_model_bin_path(&path);
        if let Ok(bin_bytes) = fs::read(&bin_path)
            && let Some(mut m) = decode_local_model_bin(&bin_bytes, mtime, len)
        {
            if m.league.trim().is_empty() {
                m.league = league.trim().to_string();
            }
            return Ok(m);
        }
    }
    let raw = match fs::read(&path) {
        Ok(r) => r,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return Ok(LocalFactorModel::new(league));
        }
        Err(e) => {
            return Err(anyhow::Error::new(e))
                .with_context(|| format!("read {}", path.display()));
        }
    };
    let mut m: LocalFactorModel = serde_json::from_slice(&raw)
        .with_context(|| format!("parse {}", path.display()))?;
    if let Some((mtime, len)) = sig
        && len >= 16_384
    {
        let bin_path = local_model_bin_path(&path);
        let bin_bytes = encode_local_model_bin(&m, mtime, len);
        let _ = atomic_write_bytes(&bin_path, &bin_bytes);
    }
    if m.league.trim().is_empty() {
        m.league = league.trim().to_string();
    }
    Ok(m)
}

/// Load `local_factor_model.json` directly from disk; quarantines corrupt JSON rather than
/// silently destroying it.
pub fn load_local_factor_model(league_dir: &Path, league: &str) -> LocalFactorModel {
    let path = local_factor_model_path(league_dir);
    match load_local_factor_model_strict(league_dir, league) {
        Ok(m) => m,
        Err(e) => {
            if path.is_file() {
                quarantine_corrupt_file(&path, &format!("{e:#}"));
            }
            LocalFactorModel::new(league)
        }
    }
}

/// Load `local_factor_model.json` via an mtime/size-validated `Arc` cache (`< 0.001ms` zero-copy
/// hit, instant reload whenever the file changes on disk).
pub fn load_local_factor_model_cached_arc(
    league_dir: &Path,
    league: &str,
) -> Arc<LocalFactorModel> {
    let path = local_factor_model_path(league_dir);
    let sig = file_sig(&path);
    let cache_mutex = MODEL_CACHE.get_or_init(|| Mutex::new(HashMap::new()));

    if let Some((mtime, len)) = sig
        && let Ok(guard) = cache_mutex.lock()
        && let Some(entry) = guard.get(&path)
        && entry.modified == mtime
        && entry.len == len
    {
        return Arc::clone(&entry.value);
    }

    let model = Arc::new(load_local_factor_model(league_dir, league));
    if let Some((mtime, len)) = sig
        && let Ok(mut guard) = cache_mutex.lock()
    {
        guard.insert(
            path,
            CachedFile {
                modified: mtime,
                len,
                value: Arc::clone(&model),
            },
        );
    }
    model
}

/// Load `local_factor_model.json` via an mtime/size-validated in-memory cache (`< 0.05ms` hit,
/// instant reload whenever the file changes on disk).
pub fn load_local_factor_model_cached(league_dir: &Path, league: &str) -> LocalFactorModel {
    (*load_local_factor_model_cached_arc(league_dir, league)).clone()
}

/// Serialized read-modify-write update of `local_factor_model.json` under an in-process mutex +
/// cross-process `.lock` file so parallel Stage B/C threads and GUI/CLI processes never clobber
/// each other's learned updates.
pub fn update_local_factor_model_locked<F>(
    league_dir: &Path,
    league: &str,
    mut update: F,
) -> Result<bool>
where
    F: FnMut(&mut LocalFactorModel) -> bool,
{
    let _in_proc = MODEL_UPDATE_LOCK
        .get_or_init(|| Mutex::new(()))
        .lock()
        .unwrap_or_else(|p| p.into_inner());

    let lock_path = local_factor_model_path(league_dir).with_extension("lock");
    if let Some(parent) = lock_path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    let mut lock_acquired = false;
    for attempt in 0..8u64 {
        match OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&lock_path)
        {
            Ok(_) => {
                lock_acquired = true;
                break;
            }
            Err(_) => {
                // Reclaim stale lock older than 10s
                if let Ok(meta) = fs::metadata(&lock_path)
                    && let Ok(mod_t) = meta.modified()
                    && mod_t.elapsed().is_ok_and(|d| d.as_secs() >= 10)
                {
                    let _ = fs::remove_file(&lock_path);
                    continue;
                }
                if attempt < 7 {
                    std::thread::sleep(std::time::Duration::from_millis(8 + attempt * 5));
                }
            }
        }
    }

    struct LockGuard<'a>(&'a Path, bool);
    impl Drop for LockGuard<'_> {
        fn drop(&mut self) {
            if self.1 {
                let _ = fs::remove_file(self.0);
            }
        }
    }
    let _file_guard = LockGuard(&lock_path, lock_acquired);

    let mut model = load_local_factor_model(league_dir, league);
    let dirty = update(&mut model);
    if dirty {
        save_local_factor_model_atomic(league_dir, &model)?;
    }
    Ok(dirty)
}

/// Atomically persist `local_factor_model.json` and refresh the in-memory cache.
/// NEVER touches `model_overrides.json`.
pub fn save_local_factor_model_atomic(
    league_dir: &Path,
    model: &LocalFactorModel,
) -> Result<()> {
    let path = local_factor_model_path(league_dir);
    let bytes = serde_json::to_vec_pretty(model).context("serialize local_factor_model.json")?;
    atomic_write_bytes(&path, &bytes)?;
    if let Some((mtime, len)) = file_sig(&path) {
        if len >= 16_384 {
            let bin_path = local_model_bin_path(&path);
            let bin_bytes = encode_local_model_bin(model, mtime, len);
            let _ = atomic_write_bytes(&bin_path, &bin_bytes);
        }
        if let Ok(mut guard) = MODEL_CACHE
            .get_or_init(|| Mutex::new(HashMap::new()))
            .lock()
        {
            guard.insert(
                path,
                CachedFile {
                    modified: mtime,
                    len,
                    value: Arc::new(model.clone()),
                },
            );
        }
    }
    Ok(())
}

/// Strictly load `model_overrides.json`: returns `Ok(default)` ONLY when the file does not exist;
/// returns `Err` on parse/syntax errors so CLI edits (`pcb model override`) NEVER silently wipe a
/// user's hand-tuned overrides after a JSON typo!
pub fn load_model_overrides_strict(league_dir: &Path) -> Result<ModelOverridesFile> {
    let path = model_overrides_path(league_dir);
    let raw = match fs::read_to_string(&path) {
        Ok(r) => r,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return Ok(ModelOverridesFile::default());
        }
        Err(e) => {
            return Err(anyhow::Error::new(e))
                .with_context(|| format!("read {}", path.display()));
        }
    };
    serde_json::from_str::<ModelOverridesFile>(&raw)
        .with_context(|| format!("invalid JSON in {} — fix syntax before saving", path.display()))
}

/// Load `model_overrides.json` for read-only inference (logs warning on syntax error without
/// touching the file on disk).
pub fn load_model_overrides(league_dir: &Path) -> ModelOverridesFile {
    match load_model_overrides_strict(league_dir) {
        Ok(ov) => ov,
        Err(e) => {
            eprintln!(
                "[poe2-merchant] warning: failed to load model_overrides.json ({e}); using empty overrides for read-only inference"
            );
            ModelOverridesFile::default()
        }
    }
}

/// Load `model_overrides.json` via an mtime/size-validated `Arc` cache (`< 0.001ms` zero-copy
/// hit, instant hot-reload whenever a human or agent edits `model_overrides.json`).
pub fn load_model_overrides_cached_arc(league_dir: &Path) -> Arc<ModelOverridesFile> {
    let path = model_overrides_path(league_dir);
    let sig = file_sig(&path);
    let cache_mutex = OVERRIDES_CACHE.get_or_init(|| Mutex::new(HashMap::new()));

    if let Some((mtime, len)) = sig
        && let Ok(guard) = cache_mutex.lock()
        && let Some(entry) = guard.get(&path)
        && entry.modified == mtime
        && entry.len == len
    {
        return Arc::clone(&entry.value);
    }

    let overrides = Arc::new(load_model_overrides(league_dir));
    if let Some((mtime, len)) = sig
        && let Ok(mut guard) = OVERRIDES_CACHE
            .get_or_init(|| Mutex::new(HashMap::new()))
            .lock()
    {
        guard.insert(
            path,
            CachedFile {
                modified: mtime,
                len,
                value: Arc::clone(&overrides),
            },
        );
    }
    overrides
}

/// Load `model_overrides.json` via an mtime/size-validated in-memory cache (`< 0.05ms` hit,
/// instant hot-reload whenever a human or agent edits `model_overrides.json`).
pub fn load_model_overrides_cached(league_dir: &Path) -> ModelOverridesFile {
    (*load_model_overrides_cached_arc(league_dir)).clone()
}

/// Atomically persist human/agent-authored `model_overrides.json` (used ONLY by explicit
/// `pcb model override` CLI edits, NEVER by automated online model updates).
pub fn save_model_overrides_atomic(
    league_dir: &Path,
    overrides: &ModelOverridesFile,
) -> Result<()> {
    let path = model_overrides_path(league_dir);
    let bytes = serde_json::to_vec_pretty(overrides).context("serialize model_overrides.json")?;
    atomic_write_bytes(&path, &bytes)?;
    if let Some((mtime, len)) = file_sig(&path)
        && let Ok(mut guard) = OVERRIDES_CACHE
            .get_or_init(|| Mutex::new(HashMap::new()))
            .lock()
    {
        guard.insert(
            path,
            CachedFile {
                modified: mtime,
                len,
                value: Arc::new(overrides.clone()),
            },
        );
    }
    Ok(())
}

/// Append one [`ModelObservationRecord`] to `<league_dir>/model_observations.jsonl`.
pub fn append_model_observation(
    league_dir: &Path,
    record: &ModelObservationRecord,
) -> Result<()> {
    let path = model_observations_path(league_dir);
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    let line = serde_json::to_string(record).context("serialize ModelObservationRecord")?;
    let mut f = OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
        .with_context(|| format!("open {}", path.display()))?;
    writeln!(f, "{line}").with_context(|| format!("append {}", path.display()))?;
    Ok(())
}

/// Read all valid [`ModelObservationRecord`] lines from `<league_dir>/model_observations.jsonl`.
pub fn read_model_observations(league_dir: &Path) -> Vec<ModelObservationRecord> {
    let path = model_observations_path(league_dir);
    let Ok(raw) = fs::read_to_string(&path) else {
        return Vec::new();
    };
    raw.lines()
        .filter(|l| !l.trim().is_empty())
        .filter_map(|l| serde_json::from_str::<ModelObservationRecord>(l).ok())
        .collect()
}

// ---------------------------------------------------------------------------
// Zero-API Seeding from Existing League Caches & JSONL Logs
// ---------------------------------------------------------------------------

fn parse_utc_to_epoch(ts: &str, fallback: u64) -> u64 {
    DateTime::parse_from_rfc3339(ts.trim())
        .ok()
        .map(|dt| dt.timestamp().max(0) as u64)
        .unwrap_or(fallback)
}

#[cfg(test)]
fn currency_to_ex_with_cpd(
    amount: f64,
    currency: &str,
    ex_per_div: f64,
    chaos_per_div: f64,
) -> Option<f64> {
    if !amount.is_finite() || amount <= 0.0 {
        return None;
    }
    let epd = effective_epd(ex_per_div);
    let cpd = if chaos_per_div.is_finite() && chaos_per_div > 0.0 {
        chaos_per_div
    } else {
        25.0
    };
    let low = currency.trim().to_ascii_lowercase();
    match low.as_str() {
        "exalted" | "ex" | "exa" => Some(amount),
        "divine" | "div" | "d" => Some(amount * epd),
        "chaos" | "c" => Some(amount * (epd / cpd)),
        _ => None,
    }
}

#[cfg(test)]
fn currency_to_ex(amount: f64, currency: &str, ex_per_div: f64) -> Option<f64> {
    currency_to_ex_with_cpd(amount, currency, ex_per_div, 25.0)
}

fn parsed_item_from_trade2_json(item: &serde_json::Value, slot_key: &str) -> Option<(String, ParsedItem)> {
    let base_type = item
        .get("baseType")
        .or_else(|| item.get("typeLine"))
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())?;
    let canonical = poe2_craft_solver::canonical_tablet_kind(base_type)
        .or_else(|| extract_canonical_base(base_type))
        .unwrap_or(base_type);

    // Skip Uniques (frameType == 3) and map rarity accurately (0=Normal, 1=Magic, 2/13=Rare)
    let rarity = match item.get("frameType").and_then(|v| v.as_u64()) {
        Some(3) => return None,
        Some(0) => "Normal",
        Some(1) => "Magic",
        _ => "Rare",
    };

    // Resolve the item's true slot from its canonical base instead of trusting query metadata
    // (mixed weapon queries can store Quarterstaves/Crossbows/Traps under another slot_key).
    let resolved_slot = if let Some(tab) = poe2_craft_solver::canonical_tablet_kind(canonical) {
        tab.to_string()
    } else if let Some(b) = lookup_base(canonical) {
        resolve_slot_key(
            &b.item_class,
            canonical,
            b.ar.round() as i32,
            b.ev.round() as i32,
            b.es.round() as i32,
        )
    } else {
        slot_key.to_string()
    };

    let mut parsed = ParsedItem {
        slot_key: resolved_slot,
        base_type: canonical.to_string(),
        rarity: rarity.to_string(),
        ilvl: item.get("ilvl").and_then(|v| v.as_u64()).unwrap_or(82) as u8,
        corrupted: item
            .get("corrupted")
            .and_then(|v| v.as_bool())
            .unwrap_or(false),
        ..Default::default()
    };

    if let Some(ext) = item.get("extended") {
        if let Some(es) = ext.get("es").and_then(|v| v.as_f64()) {
            parsed.energy_shield = es.round() as i32;
        }
        if let Some(ev) = ext.get("ev").and_then(|v| v.as_f64()) {
            parsed.evasion = ev.round() as i32;
        }
        if let Some(ar) = ext.get("ar").and_then(|v| v.as_f64()) {
            parsed.armour = ar.round() as i32;
        }
        if let Some(dps) = ext.get("dps").and_then(|v| v.as_f64()) {
            parsed.total_dps = dps;
        }
    }

    if let Some(socks) = item.get("sockets").and_then(|v| v.as_array()) {
        parsed.sockets = socks.len() as u8;
    }

    let mut lines: Vec<String> = vec![
        format!("Rarity: {rarity}"),
        canonical.to_string(),
        "--------".to_string(),
    ];

    if let Some(props) = item.get("properties").and_then(|v| v.as_array()) {
        for prop in props {
            let pname_raw = prop.get("name").and_then(|v| v.as_str()).unwrap_or("");
            let pname_clean = strip_poe2_markup(pname_raw);
            let pname = pname_clean.trim();
            let val_str = prop
                .get("values")
                .and_then(|v| v.as_array())
                .and_then(|arr| arr.first())
                .and_then(|pair| pair.as_array())
                .and_then(|pair| pair.first())
                .and_then(|s| s.as_str())
                .unwrap_or("")
                .trim();
            if val_str.is_empty() {
                continue;
            }
            if pname.starts_with("Quality") {
                let (_, qv) = normalize_mod_key_and_roll(val_str);
                if qv.is_finite() && qv > 0.0 {
                    parsed.quality = qv.round().clamp(0.0, 100.0) as u8;
                }
            } else if pname.eq_ignore_ascii_case("Spirit") {
                let (_, sv) = normalize_mod_key_and_roll(val_str);
                if sv.is_finite() && sv > 0.0 {
                    lines.push(format!("Spirit: {} (augmented)", sv.round() as i32));
                }
            } else if pname.eq_ignore_ascii_case("Energy Shield") && parsed.energy_shield == 0 {
                let (_, v) = normalize_mod_key_and_roll(val_str);
                if v.is_finite() && v > 0.0 {
                    parsed.energy_shield = v.round() as i32;
                }
            } else if pname.eq_ignore_ascii_case("Armour") && parsed.armour == 0 {
                let (_, v) = normalize_mod_key_and_roll(val_str);
                if v.is_finite() && v > 0.0 {
                    parsed.armour = v.round() as i32;
                }
            } else if pname.eq_ignore_ascii_case("Evasion Rating") && parsed.evasion == 0 {
                let (_, v) = normalize_mod_key_and_roll(val_str);
                if v.is_finite() && v > 0.0 {
                    parsed.evasion = v.round() as i32;
                }
            }
        }
    }

    for (field, is_imp, is_rune, is_des, is_craft, is_frac) in [
        ("implicitMods", true, false, false, false, false),
        ("runeMods", false, true, false, false, false),
        ("explicitMods", false, false, false, false, false),
        ("desecratedMods", false, false, true, false, false),
        ("craftedMods", false, false, false, true, false),
        ("fracturedMods", false, false, false, false, true),
    ] {
        if let Some(arr) = item.get(field).and_then(|v| v.as_array()) {
            for mv in arr {
                let raw_opt = mv
                    .as_str()
                    .or_else(|| mv.get("description").and_then(|d| d.as_str()));
                let Some(raw) = raw_opt else {
                    continue;
                };
                if is_imp {
                    for seg in strip_poe2_markup(raw).lines() {
                        let st = seg.trim();
                        if st.is_empty() {
                            continue;
                        }
                        if let Some(u) = poe2_craft_solver::extract_uses_remaining(st) {
                            parsed.uses_remaining = Some(u);
                        }
                        parsed.implicits.push(st.to_string());
                        lines.push(st.to_string());
                    }
                    continue;
                }
                let clean = strip_poe2_markup(raw).replace('\n', " / ");
                let clean_t = clean.trim();
                if clean_t.is_empty() {
                    continue;
                }
                lines.push(clean_t.to_string());
                if is_rune {
                    parsed.runes.push(clean_t.to_string());
                } else {
                    parsed.mods.push(poe2_craft_solver::ParsedMod {
                        text: clean_t.to_string(),
                        desecrated: is_des,
                        crafted: is_craft,
                        fractured: is_frac,
                        ..Default::default()
                    });
                }
            }
        }
    }

    parsed.fractured_item = item.get("fractured").and_then(serde_json::Value::as_bool).unwrap_or(false)
        || parsed.mods.iter().any(|m| m.fractured);
    if parsed.rarity.eq_ignore_ascii_case("Rare")
        && parsed.mods.is_empty()
        && parsed.implicits.is_empty()
        && parsed.sockets <= normal_max_sockets(&parsed.slot_key)
    {
        return None;
    }
    Some((lines.join("\n"), parsed))
}

fn is_defence_header_slot(slot_key: &str) -> bool {
    let low = slot_key.to_ascii_lowercase();
    low.starts_with("body armour")
        || low.starts_with("helmet")
        || low.starts_with("gloves")
        || low.starts_with("boots")
        || low == "focus"
        || low.contains("shield")
        || low.contains("buckler")
}

/// True for non-Rare rarity downgrade markers (`Item Rarity: Magic`, `Item Rarity: Normal`).
/// Holding all other features (sockets, base type, ilvl, modifiers) fixed, being Magic or Normal
/// can never confer a positive price multiplier over an equivalent Rare item (`log_mult <= 0.0`).
#[inline]
pub(crate) fn is_rarity_downgrade_mod_key(k: &str) -> bool {
    k.eq_ignore_ascii_case("Item Rarity: Magic") || k.eq_ignore_ascii_case("Item Rarity: Normal")
}

/// True for positive item modifiers and numeric headers whose marginal value is mathematically
/// non-negative (`log_mult >= 0`) and monotonically non-decreasing with roll value.
/// Only explicit non-Rare base rarity markers (`Item Rarity: Normal/Magic`) can price below `1.0x`.
fn is_nonnegative_monotone_feature(mod_key: &str) -> bool {
    !mod_key.starts_with("Item Rarity:")
}

/// Exact weighted Pool Adjacent Violators Algorithm (PAVA): Euclidean projection onto the
/// monotone non-decreasing cone `v_0 <= v_1 <= ... <= v_{k-1}`.
fn project_monotone(vals: &mut [f64], weights: &[f64]) {
    if vals.is_empty() {
        return;
    }
    // Stack of pooled blocks: (start_idx, end_idx_exclusive, weighted_sum, total_weight)
    let mut blocks: Vec<(usize, usize, f64, f64)> = Vec::with_capacity(vals.len());
    for i in 0..vals.len() {
        let w = weights.get(i).copied().unwrap_or(1.0).max(1e-6);
        let v = if vals[i].is_finite() { vals[i] } else { 0.0 };
        blocks.push((i, i + 1, v * w, w));
        while blocks.len() >= 2 {
            let n = blocks.len();
            let prev_mean = blocks[n - 2].2 / blocks[n - 2].3;
            let curr_mean = blocks[n - 1].2 / blocks[n - 1].3;
            if prev_mean <= curr_mean {
                break;
            }
            let Some(curr) = blocks.pop() else {
                break;
            };
            if let Some(prev) = blocks.last_mut() {
                prev.1 = curr.1;
                prev.2 += curr.2;
                prev.3 += curr.3;
            }
        }
    }
    for (start, end, sum_wv, sum_w) in blocks {
        let mean = sum_wv / sum_w;
        for v in &mut vals[start..end] {
            *v = mean;
        }
    }
}

#[inline]
fn is_catalyst_quality_slot(slot_key: &str) -> bool {
    slot_key.eq_ignore_ascii_case("Ring")
        || slot_key.eq_ignore_ascii_case("Amulet")
        || slot_key.eq_ignore_ascii_case("Sapphire Jewel")
        || slot_key.eq_ignore_ascii_case("Ruby Jewel")
        || slot_key.eq_ignore_ascii_case("Emerald Jewel")
}

pub(crate) fn is_redundant_local_header_mod(
    slot_key: &str,
    mod_key: &str,
    has_es: bool,
    has_ar: bool,
    has_ev: bool,
    has_dps: bool,
) -> bool {
    let low = mod_key.to_ascii_lowercase();
    let is_quality_hdr =
        low == "quality: +#%" || (low.starts_with("quality (") && low.ends_with("): +#%"));
    // On Rings, Amulets, and Jewels (Refined Catalysts), Catalyst `Quality (<Kind>): +<N>%` and
    // Jewellery `+#% to Maximum Quality` (whether `Breach Ring` implicit or `Essence of the Breach`
    // explicit/crafted) carry ZERO standalone combat stat: 100% of their PoE2 mechanical effect is
    // already reflected in the catalyst-scaled modifier rolls (`+3 -> +4` Skills, `Q40%/Q60%`
    // scaled Life/Res/Minion/Attack rolls) plus `BaseType: Breach Ring` in base intercepts/comps.
    // Excluding these confounded metadata keys from training and inference prevents Breach Ring /
    // endgame treatment-selection bias from hallucinating multi-divine lift on unscaled items.
    if is_quality_hdr && is_catalyst_quality_slot(slot_key) {
        return true;
    }
    if (slot_key.eq_ignore_ascii_case("Amulet") || slot_key.eq_ignore_ascii_case("Ring"))
        && low == "+#% to maximum quality"
    {
        return true;
    }
    if has_dps && is_attack_weapon_slot(slot_key) {
        if low == "#% increased physical damage" {
            return true;
        }
        // Local weapon flat damage (`Adds # to # Physical/Fire/Cold/Lightning/Chaos Damage`
        // without `to attacks` or `to spells`) is already baked into header `Weapon DPS: #`.
        if low.starts_with("adds # to # ")
            && low.ends_with(" damage")
            && !low.contains("to attacks")
            && !low.contains("to spells")
            && !low.contains("minions")
        {
            return true;
        }
    }
    if !is_defence_header_slot(slot_key) {
        return false;
    }
    if low.contains("minions") || low.contains("recharge") || low.contains("delay") {
        return false;
    }
    if has_es
        && (low == "+# to maximum energy shield"
            || low == "#% increased energy shield"
            || low.contains("increased armour, evasion and energy shield")
            || low.contains("increased armour and energy shield")
            || low.contains("increased evasion and energy shield"))
    {
        return true;
    }
    if has_ar
        && (low == "+# to armour"
            || low == "#% increased armour"
            || low.contains("increased armour and evasion"))
    {
        return true;
    }
    if has_ev && (low == "+# to evasion rating" || low == "#% increased evasion rating") {
        return true;
    }
    false
}

/// Project finished Q20 + Greater Iron Rune defence totals for a completed Ange sale
/// purely from `base_items_1_0.json` + its modifier lines so Ange sales live in the exact same
/// feature space (`Energy Shield: #`, `Armour: #`, `Evasion Rating: #`) as live Trade2 listings.
fn project_ange_sale_defences(
    base_type: &str,
    mods: &[String],
    known_sockets: u8,
    known_quality: u8,
) -> (i32, i32, i32, u8) {
    let Some(b) = lookup_base(base_type) else {
        return (0, 0, 0, 0);
    };
    let mut flat_es = 0.0_f64;
    let mut pct_es = 0.0_f64;
    let mut flat_ar = 0.0_f64;
    let mut pct_ar = 0.0_f64;
    let mut flat_ev = 0.0_f64;
    let mut pct_ev = 0.0_f64;
    let mut has_horror = false;
    for raw_m in mods {
        for m in raw_m.split(" + ").flat_map(str::lines) {
            let m = m.trim();
            if m.is_empty() {
                continue;
            }
            let low = m.to_ascii_lowercase();
            let (_, roll) = normalize_mod_key_and_roll(m);
            if !roll.is_finite() || roll <= 0.0 {
                continue;
            }
            if low.contains("effect of socketed augment") || low.contains("effect of socketed items") {
                has_horror = true;
            } else if low.contains("to maximum energy shield") && !low.contains("minions") {
                flat_es += roll;
            } else if low.contains("to armour") && !low.contains("minions") {
                flat_ar += roll;
            } else if low.contains("to evasion rating") && !low.contains("minions") {
                flat_ev += roll;
            } else if low.contains("% increased armour, evasion and energy shield") {
                pct_ar += roll;
                pct_ev += roll;
                pct_es += roll;
            } else if low.contains("% increased armour and energy shield") {
                pct_ar += roll;
                pct_es += roll;
            } else if low.contains("% increased armour and evasion") {
                pct_ar += roll;
                pct_ev += roll;
            } else if low.contains("% increased evasion and energy shield") {
                pct_ev += roll;
                pct_es += roll;
            } else if low.contains("% increased energy shield") && !low.contains("recharge") {
                pct_es += roll;
            } else if low.contains("% increased armour") {
                pct_ar += roll;
            } else if low.contains("% increased evasion") {
                pct_ev += roll;
            }
        }
    }
    let cls = b.item_class.to_ascii_lowercase();
    let default_sockets: u8 = if cls.contains("body armour")
        || (has_horror
            && (cls.contains("gloves") || cls.contains("boots") || cls.contains("helmet")))
    {
        2
    } else {
        1
    };
    let eff_sockets = if known_sockets > 0 {
        known_sockets
    } else {
        default_sockets
    };
    let iron_pct = if has_horror {
        (eff_sockets as f64) * 18.0 * 1.6
    } else {
        (eff_sockets as f64) * 18.0
    };
    let qual_mult = if known_quality > 0 {
        1.0 + f64::from(known_quality) * 0.01
    } else {
        1.20
    };
    let calc = |base: f64, flat: f64, pct: f64| -> i32 {
        if base <= 0.0 {
            0
        } else {
            ((base + flat) * (1.0 + (pct + iron_pct) * 0.01) * qual_mult).round() as i32
        }
    };
    (
        calc(b.es, flat_es, pct_es),
        calc(b.ar, flat_ar, pct_ar),
        calc(b.ev, flat_ev, pct_ev),
        eff_sockets,
    )
}

/// Project finished Q20 + normal-max Greater Iron Runes total weapon DPS for a completed attack
/// weapon Ange sale purely from `base_items_1_0.json` (`phys_min`, `phys_max`, `aps`) and its
/// local weapon modifiers so weapon Ange sales live in the exact same `Weapon DPS: #` feature
/// space as live Trade2 listings.
fn project_ange_sale_weapon_dps(
    base_type: &str,
    slot_key: &str,
    mods: &[String],
    known_quality: u8,
) -> f64 {
    let Some(b) = lookup_base(base_type) else {
        return 0.0;
    };
    if b.aps <= 0.0 || b.phys_max <= 0.0 {
        return 0.0;
    }
    let mut flat_phys_avg = 0.0_f64;
    let mut flat_ele_avg = 0.0_f64;
    let mut pct_phys = 0.0_f64;
    let mut pct_as = 0.0_f64;
    let mut has_horror = false;

    for raw_m in mods {
        for sub in raw_m.split(" + ").flat_map(str::lines) {
            let m = sub.trim();
            if m.is_empty() {
                continue;
            }
            let low = m.to_ascii_lowercase();
            let (mk, roll) = normalize_mod_key_and_roll(m);
            if !roll.is_finite() || roll <= 0.0 {
                continue;
            }
            let mk_low = mk.to_ascii_lowercase();
            if low.contains("effect of socketed augment") || low.contains("effect of socketed items") {
                has_horror = true;
            } else if mk_low == "#% increased physical damage" {
                pct_phys += roll;
            } else if mk_low == "#% increased attack speed" {
                pct_as += roll;
            } else if mk_low.starts_with("adds # to # ")
                && mk_low.ends_with(" damage")
                && !mk_low.contains("to attacks")
                && !mk_low.contains("to spells")
                && !mk_low.contains("minions")
            {
                if mk_low.contains("physical damage") {
                    flat_phys_avg += roll;
                } else {
                    flat_ele_avg += roll;
                }
            }
        }
    }

    let eff_socks = f64::from(normal_max_sockets(slot_key).max(1));
    let iron_pct = eff_socks * 18.0 * if has_horror { 1.6 } else { 1.0 };
    let base_phys_avg = 0.5 * (b.phys_min + b.phys_max);
    let qual_mult = if known_quality > 0 {
        1.0 + f64::from(known_quality) * 0.01
    } else {
        1.20
    };
    let phys_avg =
        (base_phys_avg + flat_phys_avg) * (1.0 + (pct_phys + iron_pct) * 0.01) * qual_mult;
    let aps = b.aps * (1.0 + pct_as * 0.01);
    ((phys_avg + flat_ele_avg) * aps).round()
}

/// Extract the maximum possible unscaled roll from a `poe2db_1_0.json` template string
/// (taking the upper bound of every `(lo—hi)` / `(lo-hi)` range, and averaging across multiple
/// ranges like `Adds (10-15) to (20-30)` to match [`normalize_mod_key_and_roll`]).
fn extract_mod_template_max_roll(text: &str) -> f64 {
    let cleaned = strip_poe2_markup(text);
    let bytes = cleaned.as_bytes();
    let n = bytes.len();
    let mut max_vals: Vec<f64> = Vec::new();
    let mut i = 0usize;
    while i < n {
        if bytes[i] == b'('
            && let Some(rel_end) = cleaned[i + 1..].find(')')
        {
            let inner = &cleaned[i + 1..i + 1 + rel_end];
            let mut hi = 0.0_f64;
            let mut found = false;
            let mut cur = String::new();
            for ch in inner.chars() {
                if ch.is_ascii_digit() || ch == '.' {
                    cur.push(ch);
                } else if !cur.is_empty() {
                    if let Ok(v) = cur.parse::<f64>()
                        && v.is_finite()
                    {
                        if !found || v > hi {
                            hi = v;
                        }
                        found = true;
                    }
                    cur.clear();
                }
            }
            if !cur.is_empty()
                && let Ok(v) = cur.parse::<f64>()
                && v.is_finite()
            {
                if !found || v > hi {
                    hi = v;
                }
                found = true;
            }
            if found {
                max_vals.push(hi);
            }
            i += rel_end + 2;
        } else if bytes[i].is_ascii_digit() {
            let start = i;
            let mut has_dot = false;
            while i < n {
                if bytes[i].is_ascii_digit() {
                    i += 1;
                } else if bytes[i] == b'.'
                    && !has_dot
                    && i + 1 < n
                    && bytes[i + 1].is_ascii_digit()
                {
                    has_dot = true;
                    i += 1;
                } else {
                    break;
                }
            }
            if let Ok(v) = cleaned[start..i].parse::<f64>()
                && v.is_finite()
            {
                max_vals.push(v);
            }
        } else {
            i += 1;
        }
    }
    if max_vals.is_empty() {
        0.0
    } else {
        max_vals.iter().sum::<f64>() / (max_vals.len() as f64)
    }
}

/// Infer provable Breach Catalyst quality (`20%` / `40%` / `60%`) for Jewellery Ange sales purely
/// from `poe2db_1_0.json` unscaled T1 maximum rolls (zero hardcoding): if any explicit modifier
/// strictly exceeds its maximum possible unscaled roll in `slot_db`, its required catalyst quality
/// is mathematically `ceil((roll / unscaled_max - 1) * 100)`, snapped to PoE2's 20% catalyst
/// tier cap (`20% + sum(+#% to Maximum Quality)`).
fn infer_ange_sale_catalyst_quality(
    slot_key: &str,
    mods: &[String],
    max_quality_bonus: f64,
    pdb: &Poe2Db,
) -> f64 {
    if slot_key != "Ring" && slot_key != "Amulet" {
        return 0.0;
    }
    let Some(slot_db) = pdb.slot_db(slot_key) else {
        return 0.0;
    };

    let mut p_max_by_norm: HashMap<String, f64> = HashMap::new();
    let mut s_max_by_norm: HashMap<String, f64> = HashMap::new();
    let mut other_max_by_norm: HashMap<String, f64> = HashMap::new();

    let record_max = |map: &mut HashMap<String, f64>, text: &str| {
        let norm = poe2_craft_solver::poe2db::normalize_mod_template(text);
        let val = extract_mod_template_max_roll(text);
        if !norm.is_empty() && val.is_finite() && val > 0.0 {
            map.entry(norm)
                .and_modify(|prev| {
                    if val > *prev {
                        *prev = val;
                    }
                })
                .or_insert(val);
        }
    };

    for fam in &slot_db.prefix {
        for tier in &fam.tiers {
            record_max(&mut p_max_by_norm, &tier.text);
        }
    }
    for fam in &slot_db.suffix {
        for tier in &fam.tiers {
            record_max(&mut s_max_by_norm, &tier.text);
        }
    }
    for d in &slot_db.desecrated_prefix {
        record_max(&mut p_max_by_norm, &d.text);
    }
    for d in &slot_db.desecrated_suffix {
        record_max(&mut s_max_by_norm, &d.text);
    }
    for b in &slot_db.bloodmark {
        record_max(&mut other_max_by_norm, &b.text);
    }
    for e in slot_db.essence.iter().chain(slot_db.perfect_essence.iter()) {
        if e.side.eq_ignore_ascii_case("prefix") {
            record_max(&mut p_max_by_norm, &e.text);
        } else if e.side.eq_ignore_ascii_case("suffix") {
            record_max(&mut s_max_by_norm, &e.text);
        } else {
            record_max(&mut other_max_by_norm, &e.text);
        }
    }
    for br in &slot_db.breach {
        record_max(&mut other_max_by_norm, &br.text);
    }

    let mut min_req_q = 0.0_f64;
    for raw in mods {
        let low = raw.trim().to_ascii_lowercase();
        if low.ends_with("(imp)") || low.ends_with("(implicit)") {
            continue;
        }
        let (mk, roll) = normalize_mod_key_and_roll(raw);
        if !roll.is_finite() || roll <= 0.0 || mk.eq_ignore_ascii_case("+#% to Maximum Quality") {
            continue;
        }
        let norm = poe2_craft_solver::poe2db::normalize_mod_template(&render_mod_with_roll(&mk, roll));
        let p_max = p_max_by_norm.get(&norm).copied().unwrap_or(0.0);
        let s_max = s_max_by_norm.get(&norm).copied().unwrap_or(0.0);
        let o_max = other_max_by_norm.get(&norm).copied().unwrap_or(0.0);
        // If a template exists on BOTH prefix and suffix (e.g. Rarity on Ring/Amulet), sum
        // `p_max + s_max` because GGG combines explicit prefix+suffix rolls onto one line.
        let unscaled_max = if p_max > 0.0 && s_max > 0.0 {
            (p_max + s_max).max(o_max)
        } else {
            p_max.max(s_max).max(o_max)
        };
        if unscaled_max > 0.0 && roll > unscaled_max + 1e-6 {
            let req = ((roll / unscaled_max - 1.0) * 100.0).ceil();
            if req > min_req_q {
                min_req_q = req;
            }
        }
    }

    if min_req_q <= 0.0 {
        return 0.0;
    }
    let cap_q = (20.0 + max_quality_bonus.max(0.0)).clamp(20.0, 60.0);
    let snapped: f64 = if min_req_q <= 20.0 {
        20.0
    } else if min_req_q <= 40.0 {
        40.0
    } else {
        60.0
    };
    snapped.min(cap_q)
}

fn is_es_defence_slot(slot_key: &str) -> bool {
    is_defence_header_slot(slot_key) && (slot_key == "Focus" || slot_key.contains("INT"))
}

fn is_attack_weapon_slot(slot_key: &str) -> bool {
    matches!(
        slot_key,
        "Crossbow"
            | "Quarterstaff"
            | "Two-Hand Sword"
            | "Bow"
            | "Staff"
            | "One-Hand Sword"
            | "Spear"
            | "One-Hand Mace"
            | "Two-Hand Mace"
            | "One-Hand Axe"
            | "Two-Hand Axe"
            | "Dagger"
            | "Claw"
            | "Flail"
            | "Talisman"
    )
}

fn parse_live_surface_def_token(token: &str) -> Option<(&'static str, f64)> {
    let t = token.trim();
    let (num_str, tag) = t.split_once(' ')?;
    let val = num_str.parse::<f64>().ok().filter(|v| v.is_finite() && *v > 0.0)?;
    match tag.trim() {
        "AR" => Some(("Armour: #", val)),
        "EV" => Some(("Evasion Rating: #", val)),
        "ES" => Some(("Energy Shield: #", val)),
        _ => None,
    }
}

fn extract_features_from_live_surface_row(
    row: &serde_json::Value,
    slot_key: &str,
) -> Vec<(String, f64)> {
    let mut feats: Vec<(String, f64)> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    let is_def_slot = is_defence_header_slot(slot_key);
    let is_es_slot = is_es_defence_slot(slot_key);
    let is_atk_weapon = is_attack_weapon_slot(slot_key);
    let base_type = row
        .get("base_type")
        .and_then(serde_json::Value::as_str)
        .unwrap_or("")
        .trim();

    let mut push = |k: &str, v: f64| {
        if !k.is_empty() && v.is_finite() && v > 0.0 && seen.insert(k.to_string()) {
            feats.push((k.to_string(), v));
        }
    };

    // Only emit `Energy Shield: #` on ES / hybrid-ES defence slots; `live_surface_*.json`
    // reuses `proj_es`/`listed_es` for Armour, DPS, Spirit, or synthetic ranking scores elsewhere.
    let proj_es = row.get("proj_es").and_then(serde_json::Value::as_f64).unwrap_or(0.0);
    let listed_es = row.get("listed_es").and_then(serde_json::Value::as_f64).unwrap_or(0.0);
    if is_es_slot {
        let es = if proj_es > 0.0 { proj_es } else { listed_es };
        push("Energy Shield: #", es);
    }

    if is_def_slot {
        let mut ar = row.get("listed_ar").and_then(serde_json::Value::as_f64).unwrap_or(0.0);
        let mut ev = row.get("listed_ev").and_then(serde_json::Value::as_f64).unwrap_or(0.0);
        // `live_surface_*.json` stores primary defence in `proj_es`/`listed_es` for pure-Armour
        // (`Tower Shield`, `(STR)`) and pure-Evasion (`Buckler`, `(DEX)`) slots when `listed_ar` /
        // `listed_ev` are omitted.
        if !is_es_slot && ar <= 0.0 && ev <= 0.0 {
            let primary = if proj_es > 0.0 { proj_es } else { listed_es };
            if primary > 0.0 {
                if slot_key.contains("DEX") && !slot_key.contains("STR") || slot_key == "Buckler" {
                    ev = primary;
                } else if slot_key.contains("STR") || slot_key == "Tower Shield" {
                    ar = primary;
                }
            }
        }
        push("Armour: #", ar);
        push("Evasion Rating: #", ev);
    }

    if is_atk_weapon {
        let listed_dps = row
            .get("listed_dps")
            .and_then(serde_json::Value::as_f64)
            .unwrap_or(0.0);
        let dps = if listed_dps > 0.0 {
            listed_dps
        } else if listed_es > 0.0 {
            listed_es
        } else {
            proj_es
        };
        if dps > 0.0 {
            push("Weapon DPS: #", dps.round());
        }
    }

    let sockets = row.get("sockets").and_then(serde_json::Value::as_u64).unwrap_or(0);
    if sockets > u64::from(normal_max_sockets(slot_key)) {
        push("Rune Sockets: #", sockets as f64);
    }

    if let Some(rarity) = row
        .get("item_rarity")
        .and_then(serde_json::Value::as_str)
        .or_else(|| row.get("rarity").and_then(serde_json::Value::as_str))
    {
        if rarity.eq_ignore_ascii_case("normal") {
            push("Item Rarity: Normal", 1.0);
        } else if rarity.eq_ignore_ascii_case("magic") {
            push("Item Rarity: Magic", 1.0);
        }
    }
    if row.get("ilvl").and_then(serde_json::Value::as_f64).is_some_and(|v| v.is_finite() && v >= 82.0) { push("Item Level >= 82", 1.0); }

    let q = row.get("quality").and_then(serde_json::Value::as_u64).unwrap_or(0);
    if q > 0 && ((!is_def_slot && !is_atk_weapon) || q > 20) {
        push("Quality: +#%", q as f64);
    }

    if row.get("has_horror").and_then(serde_json::Value::as_bool).unwrap_or(false) {
        push("#% increased effect of Socketed Augment Items", 60.0);
    }
    if row.get("has_cb_imm").and_then(serde_json::Value::as_bool).unwrap_or(false) {
        push("Corrupted Blood cannot be inflicted on you", 1.0);
    }
    if row.get("has_life_as_es").and_then(serde_json::Value::as_bool).unwrap_or(false) {
        push("Gain #% of maximum Life as Extra maximum Energy Shield", 7.0);
    }
    let has_mq20 = row
        .get("has_max_quality_20")
        .and_then(serde_json::Value::as_bool)
        .unwrap_or(false);
    let is_breach_ring = base_type.eq_ignore_ascii_case("Breach Ring");
    if has_mq20 && is_breach_ring {
        push("+#% to Maximum Quality", 40.0);
    } else if has_mq20 || is_breach_ring {
        push("+#% to Maximum Quality", 20.0);
    }
    if row.get("has_cbf").and_then(serde_json::Value::as_bool).unwrap_or(false) {
        push("Cannot be Frozen", 1.0);
    }
    if row.get("has_chill_imm").and_then(serde_json::Value::as_bool).unwrap_or(false) {
        push("Cannot be Chilled", 1.0);
    }
    if row.get("has_grenade").and_then(serde_json::Value::as_bool).unwrap_or(false) {
        push("Grenade Skills have +# Cooldown Use", 1.0);
    }
    if row.get("has_melee_splash").and_then(serde_json::Value::as_bool).unwrap_or(false) {
        push("Minions' Strikes have Melee Splash", 1.0);
    }
    if row.get("has_eldra_totem").and_then(serde_json::Value::as_bool).unwrap_or(false) {
        push("+# to maximum number of Summoned Totems which cast Spells", 1.0);
    }

    // Note: `int_attr` in `live_surface_*.json` stores max(INT, STR, DEX) rather than INT alone;
    // leave INT to exact `key_stats` lines so Dex/Str rolls never pollute the Intelligence curve.
    for (field, mk) in [
        ("spirit", "+# to Spirit"),
        ("chaos_res", "+#% to Chaos Resistance"),
        ("str_attr", "+# to Strength"),
        ("dex_attr", "+# to Dexterity"),
        ("max_life", "+# to maximum Life"),
        ("max_mana", "+# to maximum Mana"),
        ("ms", "#% increased Movement Speed"),
        ("es_recharge", "#% increased Energy Shield Recharge Rate"),
        ("rarity", "#% increased Rarity of Items found"),
        ("minion_skills", "+# to Level of all Minion Skills"),
        ("melee_skills", "+# to Level of all Melee Skills"),
        ("spell_skills", "+# to Level of all Spell Skills"),
        ("proj_skills", "+# to Level of all Projectile Skills"),
        ("atk_speed", "#% increased Attack Speed"),
        ("cast_speed", "#% increased Cast Speed"),
        ("minion_crit_chance", "Minions have #% increased Critical Hit Chance"),
        ("minion_crit_damage", "Minions have #% increased Critical Damage Bonus"),
        ("minion_dmg", "Minions deal #% increased Damage"),
        ("minion_speed", "Minions have #% increased Attack and Cast Speed"),
        ("minion_life", "Minions have #% increased maximum Life"),
        ("pct_max_es", "#% increased maximum Energy Shield"),
        ("spell_dmg_inc", "#% increased Spell Damage"),
        ("spell_crit_chance", "#% increased Critical Hit Chance for Spells"),
        ("spell_crit_damage", "#% increased Critical Spell Damage Bonus"),
        ("ally_dmg", "Allies in your Presence deal #% increased Damage"),
        ("ally_speed", "Allies in your Presence have #% increased Attack and Cast Speed"),
        ("ally_crit", "Allies in your Presence have #% increased Critical Hit Chance"),
        ("armour_to_ele", "+#% of Armour also applies to Elemental Damage"),
        ("shield_pdr", "#% additional Physical Damage Reduction"),
        ("shield_block", "#% increased Block chance"),
        ("proj_speed", "#% increased Projectile Speed"),
        ("bow_dmg", "#% increased Damage with Bow Skills"),
        ("rithva_reseff", "#% increased Reservation Efficiency of Skills"),
        ("charm_slots", "Has # Charm Slots"),
        ("cooldown_recovery", "#% increased Cooldown Recovery Rate"),
        ("global_def", "#% increased Global Defences"),
        ("all_skills", "+# to Level of all Skills"),
    ] {
        // Sceptre `live_surface` mirrors `ally_speed` into `atk_speed` (Sceptres cannot roll local
        // Attack Speed), and Ring `live_surface` stores Unset Ring socket counts in `minion_skills`
        // (Rings cannot roll `+Level of all Minion Skills`). Skip both duplicates cleanly.
        if (slot_key == "Sceptre" && field == "atk_speed")
            || (slot_key == "Ring" && field == "minion_skills")
        {
            continue;
        }
        push(mk, row.get(field).and_then(serde_json::Value::as_f64).unwrap_or(0.0));
    }
    if slot_key == "Focus" || slot_key == "Wand" {
        push(
            "#% more Spell Damage",
            row.get("more_spell_dmg")
                .and_then(serde_json::Value::as_f64)
                .unwrap_or(0.0),
        );
    }

    // Parse verbatim `key_stats` whether stored as a `" · "`-separated string OR an array
    // BEFORE falling back to aggregate `ele_res`, so rows with verbatim resistance lines never
    // receive phantom double-counted Fire/Cold Resistance features.
    // Skip truncated lines ending in `...`/`…` and unrevealed Forgemark/Bloodmark/Desecrated
    // placeholders so broken or placeholder keys never enter the model.
    // Snapshot keys already populated from structured numeric fields (`rarity`, `chaos_res`,
    // `max_life`, etc., which are pre-summed by the surface scraper) so `key_stats` does NOT
    // double-count them, while repeated verbatim `key_stats` lines NOT in structured fields (e.g.
    // `Iron Ring` implicit `Adds 1 to 4 Physical Damage to Attacks` + explicit `Adds 15 to 27
    // Physical Damage to Attacks`) accumulate identically to `extract_model_features_from_norm`.
    let structured_seen: HashSet<String> = seen.iter().map(|k| k.to_ascii_lowercase()).collect();
    let mut skipped_placeholders = 0usize;
    let mut parsed_verbatim_ele_res = false;
    let mut parse_key_stat = |s: &str| {
        let t = s.trim();
        if t.is_empty() || t.contains("...") || t.contains('…') {
            return;
        }
        if is_unrevealed_placeholder_mod(t) {
            skipped_placeholders += 1;
            return;
        }
        if let Some(dps) = parse_live_surface_dps_token(t) {
            if seen.insert("Weapon DPS: #".to_string()) {
                feats.push(("Weapon DPS: #".to_string(), dps.round()));
            }
            return;
        }
        if let Some((def_k, def_v)) = parse_live_surface_def_token(t)
            && is_def_slot
            && (def_k != "Energy Shield: #" || is_es_slot)
        {
            if seen.insert(def_k.to_string()) {
                feats.push((def_k.to_string(), def_v));
            }
            return;
        }
        if (t.starts_with('i') && t[1..].chars().all(|c| c.is_ascii_digit()))
            || (t.ends_with('S') && t[..t.len() - 1].chars().all(|c| c.is_ascii_digit()))
            || t.starts_with("Q+")
            || t.starts_with("ES ")
            || t.starts_with("AR ")
            || t.starts_with("EV ")
            || t.len() < 8
        {
            return;
        }
        let (mk, roll) = normalize_mod_key_and_roll(t);
        if slot_key == "Sceptre" && seen.contains("+# to Spirit") && mk == "#% increased Spirit" {
            return;
        }
        if !mk.is_empty() && roll.is_finite() && roll > 0.0 {
            let mk_low = mk.to_ascii_lowercase();
            if structured_seen.contains(&mk_low) {
                return;
            }
            if mk_low.starts_with("+#% to ")
                && (mk_low.ends_with(" resistance") || mk_low.ends_with(" resistances"))
                && mk_low != "+#% to chaos resistance"
            {
                parsed_verbatim_ele_res = true;
            }
            if is_specific_spell_skill_level_key(&mk)
                && seen.insert("+# to Level of all Spell Skills".to_string())
            {
                feats.push(("+# to Level of all Spell Skills".to_string(), roll));
            }
            if let Some(existing) = feats.iter_mut().find(|(k, _)| k.eq_ignore_ascii_case(&mk)) {
                existing.1 += roll;
            } else {
                seen.insert(mk.clone());
                feats.push((mk, roll));
            }
        }
    };
    if let Some(ks_arr) = row.get("key_stats").and_then(serde_json::Value::as_array) {
        for item in ks_arr {
            if let Some(s) = item.as_str() {
                parse_key_stat(s);
            }
        }
    } else if let Some(ks_str) = row.get("key_stats").and_then(serde_json::Value::as_str) {
        for part in ks_str.split('·') {
            parse_key_stat(part);
        }
    }

    // Fallback: emit elemental resistance feature from aggregate `ele_res` ONLY when `key_stats`
    // did not already provide verbatim elemental resistance lines (avoids phantom double-counting).
    if !parsed_verbatim_ele_res {
        let ele_res = row
            .get("ele_res")
            .and_then(serde_json::Value::as_f64)
            .unwrap_or(0.0);
        if ele_res >= 15.0 {
            let single_res = if ele_res > 45.0 {
                (ele_res * 0.5).min(45.0)
            } else {
                ele_res
            };
            if seen.insert("+#% to Fire Resistance".to_string()) {
                feats.push(("+#% to Fire Resistance".to_string(), single_res));
            }
            if ele_res >= 55.0 && seen.insert("+#% to Cold Resistance".to_string()) {
                feats.push((
                    "+#% to Cold Resistance".to_string(),
                    (ele_res - single_res).min(45.0),
                ));
            }
        }
    }

    if !feats.is_empty()
        && let Some(ac) = row.get("affix_count").and_then(serde_json::Value::as_f64)
        && ac.is_finite()
        && ac >= 0.0
        && seen.insert(GBDT_AFFIX_COUNT_FEAT.to_string())
    {
        let eff_ac = (ac - skipped_placeholders as f64).clamp(0.0, 12.0);
        feats.push((GBDT_AFFIX_COUNT_FEAT.to_string(), eff_ac));
    }
    if !feats.is_empty()
        && let Some(ratio) = base_items_db().base_tier_ratio_by_name(base_type)
        && seen.insert(GBDT_BASE_TIER_FEAT.to_string())
    {
        feats.push((GBDT_BASE_TIER_FEAT.to_string(), ratio));
    }
    if !feats.is_empty()
        && let Some(ilvl) = row.get("ilvl").and_then(serde_json::Value::as_f64)
        && ilvl.is_finite()
        && ilvl > 0.0
        && seen.insert(GBDT_ILVL_FEAT.to_string())
    {
        feats.push((GBDT_ILVL_FEAT.to_string(), ilvl.clamp(1.0, 100.0)));
    }

    feats
}

fn median_sorted(sorted: &[f64]) -> f64 {
    if sorted.is_empty() {
        return 0.0;
    }
    let mid = sorted.len() / 2;
    if sorted.len() % 2 == 1 {
        sorted[mid]
    } else {
        0.5 * (sorted[mid - 1] + sorted[mid])
    }
}

/// Extract the highest-tier rolled max value for a prefix family in `slot_db.prefix` whose
/// template matches `expected_norm_text` (pure `poe2db_1_0.json` introspection, zero hardcoding).
fn find_local_def_prefix_family(
    slot_db: &poe2_craft_solver::poe2db::SlotModDb,
    expected_norm_text: &str,
) -> Option<(String, f64)> {
    let mut best: Option<(String, u8, f64)> = None;
    for fam in &slot_db.prefix {
        for tier in &fam.tiers {
            let norm = poe2_craft_solver::poe2db::normalize_mod_template(&tier.text);
            if norm != expected_norm_text {
                continue;
            }
            let max_roll = poe2_craft_solver::poe2db::extract_mod_rolled_value(&tier.text);
            let is_better = best
                .as_ref()
                .is_none_or(|(_, bi, br)| tier.ilvl > *bi || (tier.ilvl == *bi && max_roll > *br));
            if is_better {
                best = Some((fam.family.clone(), tier.ilvl, max_roll));
            }
        }
    }
    best.map(|(f, _, r)| (f, r))
}

fn family_is_essence_only(
    slot_db: &poe2_craft_solver::poe2db::SlotModDb,
    side: &str,
    family: &str,
) -> bool {
    let in_ordinary_or_desec = if side == "prefix" {
        slot_db
            .prefix
            .iter()
            .any(|f| f.family.eq_ignore_ascii_case(family))
            || slot_db
                .desecrated_prefix
                .iter()
                .any(|d| d.family.eq_ignore_ascii_case(family))
    } else {
        slot_db
            .suffix
            .iter()
            .any(|f| f.family.eq_ignore_ascii_case(family))
            || slot_db
                .desecrated_suffix
                .iter()
                .any(|d| d.family.eq_ignore_ascii_case(family))
    };
    if in_ordinary_or_desec {
        return false;
    }
    slot_db
        .perfect_essence
        .iter()
        .chain(slot_db.essence.iter())
        .any(|e| {
            !e.name.trim().is_empty()
                && !e.name.eq_ignore_ascii_case("Essence of the Abyss")
                && e.side.eq_ignore_ascii_case(side)
                && e.family.eq_ignore_ascii_case(family)
        })
}

fn family_is_desecrated_only(
    slot_db: &poe2_craft_solver::poe2db::SlotModDb,
    side: &str,
    family: &str,
) -> bool {
    let in_core = if side == "prefix" {
        slot_db
            .prefix
            .iter()
            .any(|f| f.family.eq_ignore_ascii_case(family))
    } else {
        slot_db
            .suffix
            .iter()
            .any(|f| f.family.eq_ignore_ascii_case(family))
    };
    if in_core {
        return false;
    }
    let in_ess = slot_db
        .perfect_essence
        .iter()
        .chain(slot_db.essence.iter())
        .any(|e| {
            !e.name.trim().is_empty()
                && !e.name.eq_ignore_ascii_case("Essence of the Abyss")
                && e.side.eq_ignore_ascii_case(side)
                && e.family.eq_ignore_ascii_case(family)
        });
    if in_ess {
        return false;
    }
    if side == "prefix" {
        slot_db
            .desecrated_prefix
            .iter()
            .any(|d| d.family.eq_ignore_ascii_case(family))
    } else {
        slot_db
            .desecrated_suffix
            .iter()
            .any(|d| d.family.eq_ignore_ascii_case(family))
    }
}

fn family_is_mdp_obtainable(
    slot_db: &poe2_craft_solver::poe2db::SlotModDb,
    side: &str,
    family: &str,
) -> bool {
    let in_primary = if side == "prefix" {
        slot_db
            .prefix
            .iter()
            .any(|f| f.family.eq_ignore_ascii_case(family))
            || slot_db
                .desecrated_prefix
                .iter()
                .any(|d| d.family.eq_ignore_ascii_case(family))
    } else {
        slot_db
            .suffix
            .iter()
            .any(|f| f.family.eq_ignore_ascii_case(family))
            || slot_db
                .desecrated_suffix
                .iter()
                .any(|d| d.family.eq_ignore_ascii_case(family))
    };
    if in_primary {
        return true;
    }
    slot_db
        .perfect_essence
        .iter()
        .chain(slot_db.essence.iter())
        .any(|e| {
            !e.name.trim().is_empty()
                && !e.name.eq_ignore_ascii_case("Essence of the Abyss")
                && e.side.eq_ignore_ascii_case(side)
                && e.family.eq_ignore_ascii_case(family)
        })
}

#[derive(Clone)]
struct DualSideTemplateSpec {
    p_family: String,
    p_is_core: bool,
    p_max_roll: f64,
    s_family: String,
    s_is_core: bool,
    s_max_roll: f64,
}

/// Build an `O(1)` lookup map of normalized mod templates that exist on BOTH prefix and suffix
/// MDP-obtainable pools in `slot_db` (e.g., `#% increased rarity of items found` on Rings,
/// Amulets, and Helmets). Derived purely from `poe2db_1_0.json` with zero hardcoding.
fn build_dual_side_template_map(
    slot_db: &poe2_craft_solver::poe2db::SlotModDb,
) -> HashMap<String, DualSideTemplateSpec> {
    let mut p_map: HashMap<String, (String, bool, f64)> = HashMap::new();
    let mut s_map: HashMap<String, (String, bool, f64)> = HashMap::new();

    let insert_entry = |map: &mut HashMap<String, (String, bool, f64)>,
                        text: &str,
                        family: &str,
                        is_core: bool| {
        if family.trim().is_empty() {
            return;
        }
        let norm = poe2_craft_solver::poe2db::normalize_mod_template(text);
        if norm.is_empty() {
            return;
        }
        let max_roll = poe2_craft_solver::poe2db::extract_mod_rolled_value(text);
        map.entry(norm)
            .and_modify(|prev| {
                if (is_core && !prev.1) || (is_core == prev.1 && max_roll > prev.2) {
                    *prev = (family.to_string(), is_core, max_roll);
                }
            })
            .or_insert_with(|| (family.to_string(), is_core, max_roll));
    };

    for fam in &slot_db.prefix {
        for tier in &fam.tiers {
            insert_entry(&mut p_map, &tier.text, &fam.family, true);
        }
    }
    for fam in &slot_db.suffix {
        for tier in &fam.tiers {
            insert_entry(&mut s_map, &tier.text, &fam.family, true);
        }
    }
    for d in &slot_db.desecrated_prefix {
        insert_entry(&mut p_map, &d.text, &d.family, false);
    }
    for d in &slot_db.desecrated_suffix {
        insert_entry(&mut s_map, &d.text, &d.family, false);
    }
    for e in slot_db.perfect_essence.iter().chain(slot_db.essence.iter()) {
        if e.name.trim().is_empty() || e.name.eq_ignore_ascii_case("Essence of the Abyss") {
            continue;
        }
        if e.side.eq_ignore_ascii_case("prefix") {
            insert_entry(&mut p_map, &e.text, &e.family, false);
        } else if e.side.eq_ignore_ascii_case("suffix") {
            insert_entry(&mut s_map, &e.text, &e.family, false);
        }
    }

    let mut dual: HashMap<String, DualSideTemplateSpec> = HashMap::new();
    for (norm, (p_family, p_is_core, p_max_roll)) in p_map {
        if let Some((s_family, s_is_core, s_max_roll)) = s_map.get(&norm) {
            dual.insert(
                norm,
                DualSideTemplateSpec {
                    p_family,
                    p_is_core,
                    p_max_roll,
                    s_family: s_family.clone(),
                    s_is_core: *s_is_core,
                    s_max_roll: *s_max_roll,
                },
            );
        }
    }
    dual
}

/// Build the set of normalized mod templates that exist ONLY in `slot_db.breach` (drop-only
/// Breach / Otherworldly modifier pools that cannot be crafted by any currency in `solve_mdp`)
/// and NOT in any MDP-obtainable pool (`prefix`, `suffix`, `desecrated_*`, `essence`,
/// `perfect_essence`). Purely derived from `poe2db_1_0.json` with zero hardcoding.
fn build_breach_only_template_set(
    slot_db: &poe2_craft_solver::poe2db::SlotModDb,
) -> HashSet<String> {
    if slot_db.breach.is_empty() {
        return HashSet::new();
    }
    let mut mdp_norms: HashSet<String> = HashSet::new();
    for fam in slot_db.prefix.iter().chain(slot_db.suffix.iter()) {
        for tier in &fam.tiers {
            let norm = poe2_craft_solver::poe2db::normalize_mod_template(&tier.text);
            if !norm.is_empty() {
                mdp_norms.insert(norm);
            }
        }
    }
    for d in slot_db
        .desecrated_prefix
        .iter()
        .chain(slot_db.desecrated_suffix.iter())
    {
        let norm = poe2_craft_solver::poe2db::normalize_mod_template(&d.text);
        if !norm.is_empty() {
            mdp_norms.insert(norm);
        }
    }
    for e in slot_db.perfect_essence.iter().chain(slot_db.essence.iter()) {
        if e.name.trim().is_empty() || e.name.eq_ignore_ascii_case("Essence of the Abyss") {
            continue;
        }
        let norm = poe2_craft_solver::poe2db::normalize_mod_template(&e.text);
        if !norm.is_empty() {
            mdp_norms.insert(norm);
        }
    }
    let mut out: HashSet<String> = HashSet::new();
    for br in &slot_db.breach {
        let norm = poe2_craft_solver::poe2db::normalize_mod_template(&br.text);
        if !norm.is_empty() && !mdp_norms.contains(&norm) {
            out.insert(norm);
        }
    }
    out
}

fn target_set_is_mdp_compatible(
    slot_db: &poe2_craft_solver::poe2db::SlotModDb,
    max_p: u8,
    max_s: u8,
    targets: &[(&str, &str)],
) -> bool {
    if targets.len() < 2 || targets.len() > 3 {
        return false;
    }
    let mut p_cnt = 0u8;
    let mut s_cnt = 0u8;
    let mut ess_only_cnt = 0u8;
    let mut desec_only_cnt = 0u8;
    for (idx, &(side, fam)) in targets.iter().enumerate() {
        if !family_is_mdp_obtainable(slot_db, side, fam) {
            return false;
        }
        if side == "prefix" {
            p_cnt = p_cnt.saturating_add(1);
            if p_cnt > max_p {
                return false;
            }
        } else if side == "suffix" {
            s_cnt = s_cnt.saturating_add(1);
            if s_cnt > max_s {
                return false;
            }
        } else {
            return false;
        }
        if family_is_essence_only(slot_db, side, fam) {
            ess_only_cnt = ess_only_cnt.saturating_add(1);
            if ess_only_cnt > 1 {
                return false;
            }
        }
        if family_is_desecrated_only(slot_db, side, fam) {
            desec_only_cnt = desec_only_cnt.saturating_add(1);
            if desec_only_cnt > 1 {
                return false;
            }
        }
        for &(_, other_fam) in &targets[..idx] {
            if poe2_craft_solver::shares_group(other_fam, fam) {
                return false;
            }
        }
    }
    true
}

fn archetype_targets_overlap_within_bucket(
    a: &[(String, String, u8)],
    b: &[(String, String, u8)],
) -> bool {
    let overlap = a
        .iter()
        .filter(|(sa, fa, _)| {
            b.iter()
                .any(|(sb, fb, _)| sa == sb && fa.eq_ignore_ascii_case(fb))
        })
        .count();
    let min_len = a.len().min(b.len());
    overlap >= 2 || (min_len > 0 && overlap == min_len)
}

/// Automatically discover up to 3 data-driven profitable crafting archetypes for `slot_key`
/// purely from its observed market examples and `poe2db_1_0.json` modifier pools (zero hardcoded
/// slot names or modifier family names).
///
/// 1. Splits exceptional `+1` socket submarkets (`min_sockets = normal_max + 1`) when `>= 10`
///    high-value (`price_div >= p75 && price_div >= 8.0`) exceptional listings exist.
/// 2. Preserves the dominant-enrichment path for homogeneous single-meta buckets.
/// 3. For heterogeneous multi-build slots (where global `top_freq >= 0.35` finds `< 2` families,
///    or the dominant archetype covers `< 35%` of `top_q`), runs Apriori-pruned frequent-pair
///    and frequent-triple co-occurrence mining over MDP-obtainable families, scoring each
///    non-conflicting itemset by unbiased `sub`-bucket median value and support.
pub fn discover_slot_archetypes(
    slot_key: &str,
    examples: &[SlotTrainingExample],
    ex_per_div: f64,
    pdb: &Poe2Db,
) -> Vec<LearnedCraftArchetype> {
    discover_slot_archetypes_with_slot_model(slot_key, examples, ex_per_div, pdb, None)
}

/// Same as [`discover_slot_archetypes`], additionally using the slot's learned `mods` curves when
/// available to discount each comp's price by unpaid positive-value affixes outside the
/// archetype's `target_families` (`adj_price = price / exp(extra_pos_log_lift).clamp(1.0, 12.0)`),
/// eliminating omitted-variable bias on 2- and 3-mod MDP targets (Bug 19B).
pub fn discover_slot_archetypes_with_slot_model(
    slot_key: &str,
    examples: &[SlotTrainingExample],
    ex_per_div: f64,
    pdb: &Poe2Db,
    slot_model: Option<&SlotFactorModel>,
) -> Vec<LearnedCraftArchetype> {
    let slot_trim = slot_key.trim();
    if slot_trim.is_empty() || examples.len() < GBDT_MIN_SAMPLES {
        return Vec::new();
    }
    let Some(slot_db) = pdb.slot_db(slot_trim) else {
        return Vec::new();
    };
    let epd = effective_epd(ex_per_div);
    let slot_id = poe2_craft_solver::state::slot_key_to_id(slot_trim);
    let (max_p, max_s) = poe2_craft_solver::state::slot_max_ps(slot_id);
    let norm_max_sock = normal_max_sockets(slot_trim);
    let dual_side_map = build_dual_side_template_map(slot_db);
    let breach_only_templates = build_breach_only_template_set(slot_db);

    let flat_es_fam = find_local_def_prefix_family(slot_db, "+# to maximum energy shield");
    let pct_es_fam = find_local_def_prefix_family(slot_db, "#% increased energy shield");
    let flat_ar_fam = find_local_def_prefix_family(slot_db, "+# to armour");
    let pct_ar_fam = find_local_def_prefix_family(slot_db, "#% increased armour");
    let flat_ev_fam = find_local_def_prefix_family(slot_db, "+# to evasion rating");
    let pct_ev_fam = find_local_def_prefix_family(slot_db, "#% increased evasion rating");

    struct ParsedEx {
        price_div: f64,
        sockets: u8,
        is_clean_base: bool,
        /// `(side, family) -> best_tier` (`0` = untiered / essence / desecrated).
        families: BTreeMap<(String, String), u8>,
        /// Learned positive `log_mult` per non-header affix paired with its resolved `(side, family)`
        /// tag(s) (empty when unmapped/non-MDP) for unpaid extra-mod price discounting (Bug 19B).
        affix_pos_lifts: Vec<(Vec<(String, String)>, f64)>,
    }

    let target_attributable_price_div =
        |ex: &ParsedEx, targets: &[(String, String, u8)]| -> f64 {
            if ex.affix_pos_lifts.is_empty() {
                return ex.price_div;
            }
            let mut extra_pos_log_lift = 0.0_f64;
            for (mapped_fams, pos_lm) in &ex.affix_pos_lifts {
                if *pos_lm <= 0.0 {
                    continue;
                }
                if mapped_fams.is_empty() {
                    extra_pos_log_lift += *pos_lm;
                } else {
                    let matched = mapped_fams
                        .iter()
                        .filter(|(ms, mf)| {
                            targets.iter().any(|(ts, tf, _)| {
                                ts.eq_ignore_ascii_case(ms)
                                    && (tf.eq_ignore_ascii_case(mf)
                                        || poe2_craft_solver::shares_group(tf, mf))
                            })
                        })
                        .count();
                    if matched == 0 {
                        extra_pos_log_lift += *pos_lm;
                    } else if matched < mapped_fams.len() {
                        let unpaid_frac = ((mapped_fams.len() - matched) as f64)
                            / (mapped_fams.len() as f64);
                        extra_pos_log_lift += *pos_lm * unpaid_frac;
                    }
                }
            }
            let discount = extra_pos_log_lift.exp().clamp(1.0, 12.0);
            ex.price_div / discount
        };

    let mut parsed_exs: Vec<ParsedEx> = Vec::with_capacity(examples.len());
    for ex in examples {
        if !ex.price_ex.is_finite() || ex.price_ex <= 0.0 {
            continue;
        }
        let price_div = ex.price_ex / epd;
        if !price_div.is_finite() || price_div <= 0.0 || price_div > 2_000.0 {
            continue;
        }
        let sockets = ex
            .features
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case("Rune Sockets: #"))
            .map_or(0u8, |(_, v)| v.round().clamp(0.0, 6.0) as u8);
        let is_clean_base = ex.features.iter().any(|(k, v)| {
            (k == "Item Rarity: Normal" || k == "Item Rarity: Magic") && *v > 0.5
        });

        let mut families: BTreeMap<(String, String), u8> = BTreeMap::new();
        let mut affix_pos_lifts: Vec<(Vec<(String, String)>, f64)> = Vec::new();
        let insert_fam = |fams: &mut BTreeMap<(String, String), u8>, side: &str, fam: String, tier: u8| {
            if fam.is_empty() || !family_is_mdp_obtainable(slot_db, side, &fam) {
                return;
            }
            let key = (side.to_string(), fam);
            fams
                .entry(key)
                .and_modify(|prev| {
                    if *prev == 0 || (tier > 0 && tier < *prev) {
                        *prev = tier;
                    }
                })
                .or_insert(tier);
        };

        let mut obs_es = 0.0_f64;
        let mut obs_ar = 0.0_f64;
        let mut obs_ev = 0.0_f64;
        let mut has_aug_boost = false;
        let mut has_breach_only_mod = false;

        for (mk, roll) in &ex.features {
            if mk == "Energy Shield: #" {
                obs_es = *roll;
                continue;
            }
            if mk == "Armour: #" {
                obs_ar = *roll;
                continue;
            }
            if mk == "Evasion Rating: #" {
                obs_ev = *roll;
                continue;
            }
            if mk.starts_with("Weapon DPS:")
                || mk.starts_with("Quality")
                || mk.starts_with("Rune Sockets:")
                || mk.starts_with("Item Rarity:")
                || mk.starts_with("Item Level")
                || is_gbdt_structural_feature(mk)
            {
                continue;
            }
            if mk.to_ascii_lowercase().contains("effect of socketed augment") {
                has_aug_boost = true;
            }
            let pos_lm = slot_model
                .and_then(|sm| sm.get_mod_curve(mk))
                .filter(|(_, curve)| curve.total_samples >= 2)
                .and_then(|(_, curve)| curve.eval(*roll))
                .map_or(0.0, |(lm, _)| lm.max(0.0));
            let rendered = render_mod_with_roll(mk, *roll);
            if !breach_only_templates.is_empty() {
                let norm = poe2_craft_solver::poe2db::normalize_mod_template(&rendered);
                if breach_only_templates.contains(&norm) {
                    // Drop-only Breach/Otherworldly modifier (uncraftable in `solve_mdp`):
                    // exclude listing from MDP archetype pricing so drop-only jackpot prices
                    // never inflate ordinary craftable target medians.
                    has_breach_only_mod = true;
                    continue;
                }
            }
            let mut mapped_fams: Vec<(String, String)> = Vec::new();
            if let Some((side, fam, _ilvl, tier)) =
                pdb.infer_mod_side_and_meta(slot_trim, &rendered, false, false)
            {
                let eff_tier = if family_is_essence_only(slot_db, side, &fam)
                    || family_is_desecrated_only(slot_db, side, &fam)
                {
                    0
                } else {
                    tier
                };
                mapped_fams.push((side.to_string(), fam.clone()));
                insert_fam(&mut families, side, fam, eff_tier);
            } else if *roll > 0.0 && !dual_side_map.is_empty() {
                let norm = poe2_craft_solver::poe2db::normalize_mod_template(&rendered);
                if let Some(ds) = dual_side_map.get(&norm) {
                    let single_cap = ds.p_max_roll.max(ds.s_max_roll);
                    let dual_cap = ds.p_max_roll + ds.s_max_roll;
                    if *roll > single_cap + 0.5 && *roll <= dual_cap + 0.5 {
                        // Summed dual-side roll (e.g. Ring Prefix + Suffix Rarity): both sides present.
                        let half_rendered = render_mod_with_roll(mk, *roll * 0.5);
                        let p_tier = if ds.p_is_core {
                            pdb.lookup_mod_meta_with_tier(
                                slot_trim,
                                "prefix",
                                "",
                                &half_rendered,
                                false,
                            )
                            .2
                        } else {
                            0
                        };
                        let s_tier = if ds.s_is_core {
                            pdb.lookup_mod_meta_with_tier(
                                slot_trim,
                                "suffix",
                                "",
                                &half_rendered,
                                false,
                            )
                            .2
                        } else {
                            0
                        };
                        mapped_fams.push(("prefix".to_string(), ds.p_family.clone()));
                        mapped_fams.push(("suffix".to_string(), ds.s_family.clone()));
                        insert_fam(&mut families, "prefix", ds.p_family.clone(), p_tier);
                        insert_fam(&mut families, "suffix", ds.s_family.clone(), s_tier);
                    } else if *roll <= single_cap + 0.5 {
                        let pick_prefix = if ds.p_is_core != ds.s_is_core {
                            ds.p_is_core
                        } else {
                            ds.p_max_roll >= ds.s_max_roll
                        };
                        let (side, fam, is_core) = if pick_prefix {
                            ("prefix", ds.p_family.clone(), ds.p_is_core)
                        } else {
                            ("suffix", ds.s_family.clone(), ds.s_is_core)
                        };
                        let eff_tier = if is_core {
                            pdb.lookup_mod_meta_with_tier(slot_trim, side, "", &rendered, false).2
                        } else {
                            0
                        };
                        mapped_fams.push((side.to_string(), fam.clone()));
                        insert_fam(&mut families, side, fam, eff_tier);
                    }
                }
            }
            if pos_lm > 0.0 {
                affix_pos_lifts.push((mapped_fams, pos_lm));
            }
        }

        // For summary-header listings (e.g. `live_surface_*.json`) that store aggregate defence
        // headers instead of individual local defence prefix lines, infer required local defence
        // prefix families purely from `base_items_1_0.json` + `slot_db.prefix` max rolls.
        if let Some(base) = lookup_base(ex.base_type.trim()) {
            let eff_socks = f64::from(sockets.max(norm_max_sock));
            let iron_pct = eff_socks * 18.0 * if has_aug_boost { 1.6 } else { 1.0 };
            for (obs_val, base_val, flat_opt, pct_opt) in [
                (obs_es, base.es, &flat_es_fam, &pct_es_fam),
                (obs_ar, base.ar, &flat_ar_fam, &pct_ar_fam),
                (obs_ev, base.ev, &flat_ev_fam, &pct_ev_fam),
            ] {
                if obs_val <= 0.0 || base_val <= 0.0 {
                    continue;
                }
                let (Some((f_fam, f_max)), Some((p_fam, p_max))) = (flat_opt, pct_opt) else {
                    continue;
                };
                let already_has_def = families
                    .keys()
                    .any(|(s, f)| s == "prefix" && (f == f_fam || f == p_fam));
                if already_has_def {
                    continue;
                }
                let flat_only = (base_val + *f_max) * (1.0 + iron_pct * 0.01) * 1.20;
                let pct_only = base_val * (1.0 + (*p_max + iron_pct) * 0.01) * 1.20;
                let both_t1 = (base_val + *f_max) * (1.0 + (*p_max + iron_pct) * 0.01) * 1.20;
                let one_mod_max = flat_only.max(pct_only);
                if obs_val > one_mod_max * 1.05 {
                    let inferred_tier = if obs_val >= both_t1 * 0.85 { 1u8 } else { 2u8 };
                    insert_fam(&mut families, "prefix", f_fam.clone(), inferred_tier);
                    insert_fam(&mut families, "prefix", p_fam.clone(), inferred_tier);
                }
            }
        }

        if has_breach_only_mod {
            continue;
        }

        parsed_exs.push(ParsedEx {
            price_div,
            sockets,
            is_clean_base,
            families,
            affix_pos_lifts,
        });
    }

    if parsed_exs.len() < GBDT_MIN_SAMPLES {
        return Vec::new();
    }

    let mut all_prices: Vec<f64> = parsed_exs.iter().map(|e| e.price_div).collect();
    all_prices.sort_by(f64::total_cmp);
    let global_p75 = all_prices[(all_prices.len() * 3) / 4];

    const MIN_ARCHETYPE_SUPPORT: usize = 10;

    let build_for_bucket =
        |min_sockets: u8,
         max_sockets_inclusive: Option<u8>,
         min_top_support: usize,
         max_emit: usize|
         -> Vec<LearnedCraftArchetype> {
            let eff_max_sock = if min_sockets == 0 && norm_max_sock > 0 {
                Some(max_sockets_inclusive.map_or(norm_max_sock, |mx| mx.min(norm_max_sock)))
            } else {
                max_sockets_inclusive
            };
            let sub: Vec<&ParsedEx> = parsed_exs
                .iter()
                .filter(|e| {
                    e.sockets >= min_sockets
                        && eff_max_sock.is_none_or(|mx| e.sockets <= mx)
                })
                .collect();
            if sub.len() < 12 || max_emit == 0 {
                return Vec::new();
            }
            let mut sub_prices: Vec<f64> = sub.iter().map(|e| e.price_div).collect();
            sub_prices.sort_by(f64::total_cmp);
            let sub_p25 = sub_prices[sub_prices.len() / 4];
            let sub_p50 = median_sorted(&sub_prices);
            let sub_p75 = sub_prices[(sub_prices.len() * 3) / 4];

            let mut clean_prices: Vec<f64> = sub
                .iter()
                .filter(|e| e.is_clean_base)
                .map(|e| e.price_div)
                .collect();
            let base_cost_div = if clean_prices.len() >= 3 {
                clean_prices.sort_by(f64::total_cmp);
                median_sorted(&clean_prices).max(0.05)
            } else {
                sub_p25.max(0.05)
            };

            let strict_thresh = sub_p75.min(global_p75).max(8.0);
            let mut top_q: Vec<&ParsedEx> = sub
                .iter()
                .copied()
                .filter(|e| e.price_div >= strict_thresh)
                .collect();
            // For normal-socket slots whose high-value quartile sits below 8d (e.g. Jewels at
            // 5d vs 0.05d base), relax the floor adaptively while still requiring >= 2d & 4x base.
            if top_q.len() < min_top_support && min_sockets == 0 {
                let relaxed_thresh = sub_p75.max(base_cost_div * 4.0).max(2.0);
                if relaxed_thresh < strict_thresh {
                    top_q = sub
                        .iter()
                        .copied()
                        .filter(|e| e.price_div >= relaxed_thresh)
                        .collect();
                }
            }
            if top_q.len() < min_top_support {
                return Vec::new();
            }

            let bot_half: Vec<&ParsedEx> = sub
                .iter()
                .copied()
                .filter(|e| e.price_div <= sub_p50)
                .collect();

            let top_n = top_q.len() as f64;
            let bot_n = (bot_half.len().max(1)) as f64;
            let mut top_counts: BTreeMap<(String, String), (usize, Vec<u8>)> = BTreeMap::new();
            for ex in &top_q {
                for (k, &tier) in &ex.families {
                    let entry = top_counts.entry(k.clone()).or_insert_with(|| (0, Vec::new()));
                    entry.0 += 1;
                    if tier > 0 {
                        entry.1.push(tier);
                    }
                }
            }
            let mut bot_counts: BTreeMap<(String, String), usize> = BTreeMap::new();
            for ex in &bot_half {
                for k in ex.families.keys() {
                    *bot_counts.entry(k.clone()).or_insert(0) += 1;
                }
            }

            // Path A: Dominant-enrichment archetype (exact path for homogeneous single-meta slots).
            let mut ranked: Vec<(f64, usize, String, String, u8)> = Vec::new();
            for ((side, fam), (cnt, tiers)) in &top_counts {
                let top_freq = (*cnt as f64) / top_n;
                if top_freq < 0.35 {
                    continue;
                }
                let bot_freq =
                    (bot_counts.get(&(side.clone(), fam.clone())).copied().unwrap_or(0) as f64)
                        / bot_n;
                if top_freq < 0.65 && top_freq <= bot_freq * 1.20 {
                    continue;
                }
                let enrichment = (top_freq + 0.05) / (bot_freq + 0.05);
                let score = top_freq * enrichment.ln_1p();
                let max_tier = if family_is_essence_only(slot_db, side, fam)
                    || family_is_desecrated_only(slot_db, side, fam)
                    || tiers.is_empty()
                {
                    0u8
                } else {
                    let mut sorted_t = tiers.clone();
                    sorted_t.sort_unstable();
                    sorted_t[sorted_t.len() / 2].clamp(1, 2)
                };
                ranked.push((score, *cnt, side.clone(), fam.clone(), max_tier));
            }

            ranked.sort_by(|a, b| {
                b.0.total_cmp(&a.0)
                    .then_with(|| b.1.cmp(&a.1))
                    .then_with(|| a.2.cmp(&b.2))
                    .then_with(|| a.3.cmp(&b.3))
            });

            let mut selected: Vec<(String, String, u8)> = Vec::new();
            let mut p_cnt = 0u8;
            let mut s_cnt = 0u8;
            let mut ess_only_cnt = 0u8;
            let mut desec_only_cnt = 0u8;
            for (_, _, side, fam, max_tier) in ranked {
                if selected.len() >= 3 {
                    break;
                }
                if side == "prefix" && p_cnt >= max_p {
                    continue;
                }
                if side == "suffix" && s_cnt >= max_s {
                    continue;
                }
                let is_ess = family_is_essence_only(slot_db, &side, &fam);
                if is_ess && ess_only_cnt >= 1 {
                    continue;
                }
                let is_desec = family_is_desecrated_only(slot_db, &side, &fam);
                if is_desec && desec_only_cnt >= 1 {
                    continue;
                }
                if selected
                    .iter()
                    .any(|(_, sf, _)| poe2_craft_solver::shares_group(sf, &fam))
                {
                    continue;
                }
                if side == "prefix" {
                    p_cnt += 1;
                } else {
                    s_cnt += 1;
                }
                if is_ess {
                    ess_only_cnt += 1;
                }
                if is_desec {
                    desec_only_cnt += 1;
                }
                selected.push((side, fam, max_tier));
            }

            let mut bucket_out: Vec<LearnedCraftArchetype> = Vec::new();
            let mut dominant_top_coverage = 0.0_f64;

            if selected.len() >= 2 {
                let matching_a: Vec<&ParsedEx> = sub
                    .iter()
                    .copied()
                    .filter(|e| {
                        selected.iter().all(|(s, f, mt)| {
                            e.families
                                .get(&(s.clone(), f.clone()))
                                .is_some_and(|&t| *mt == 0 || t == 0 || t <= *mt)
                        })
                    })
                    .collect();
                let mut exact_prices: Vec<f64> = matching_a
                    .iter()
                    .map(|e| target_attributable_price_div(e, &selected))
                    .collect();
                if exact_prices.len() >= MIN_ARCHETYPE_SUPPORT {
                    let support = exact_prices.len();
                    exact_prices.sort_by(f64::total_cmp);
                    let market_price_div = round_4dp(median_sorted(&exact_prices));
                    let base_rounded = round_4dp(base_cost_div);
                    let mut fam_counts: Vec<usize> =
                        matching_a.iter().map(|e| e.families.len()).collect();
                    fam_counts.sort_unstable();
                    let med_fams = fam_counts[fam_counts.len() / 2];
                    let omitted_mod_bias_2mod =
                        selected.len() < 3 && med_fams >= 4 && market_price_div > 5.0;

                    if market_price_div > base_rounded * 2.0 && !omitted_mod_bias_2mod {
                        let top_hits = top_q
                            .iter()
                            .filter(|e| {
                                selected
                                    .iter()
                                    .all(|(s, f, _)| e.families.contains_key(&(s.clone(), f.clone())))
                            })
                            .count();
                        dominant_top_coverage = (top_hits as f64) / top_n;
                        bucket_out.push(LearnedCraftArchetype {
                            min_sockets,
                            target_families: selected,
                            market_price_div,
                            base_cost_div: base_rounded,
                            support,
                        });
                    }
                }
            }

            // Path B: Pure Apriori-pruned frequent-pair / frequent-triple co-occurrence mining
            // when the bucket is heterogeneous (Path A found no archetype, OR on normal-socket
            // buckets Path A's dominant archetype covers < 35% of `top_q`).
            let need_mining = bucket_out.is_empty()
                || (min_sockets == 0 && dominant_top_coverage < 0.35 && bucket_out.len() < max_emit);
            if !need_mining {
                return bucket_out;
            }

            let min_cand_sup = MIN_ARCHETYPE_SUPPORT.max((top_n * 0.08).ceil() as usize);
            let min_set_sup = MIN_ARCHETYPE_SUPPORT.max((top_n * 0.05).ceil() as usize);

            let mut cands: Vec<((String, String), usize, f64, f64)> = top_counts
                .iter()
                .filter_map(|((side, fam), (cnt, _))| {
                    if *cnt < min_cand_sup {
                        return None;
                    }
                    let tf = (*cnt as f64) / top_n;
                    let bf = (bot_counts
                        .get(&(side.clone(), fam.clone()))
                        .copied()
                        .unwrap_or(0) as f64)
                        / bot_n;
                    Some(((side.clone(), fam.clone()), *cnt, tf, bf))
                })
                .collect();

            cands.sort_by(|a, b| {
                b.1.cmp(&a.1)
                    .then_with(|| {
                        let ea = (a.2 + 0.05) / (a.3 + 0.05);
                        let eb = (b.2 + 0.05) / (b.3 + 0.05);
                        eb.total_cmp(&ea)
                    })
                    .then_with(|| a.0.cmp(&b.0))
            });
            cands.truncate(20);

            if cands.len() < 2 {
                return bucket_out;
            }

            let base_rounded = round_4dp(base_cost_div);
            let eval_itemset = |indices: &[usize]| -> Option<(f64, LearnedCraftArchetype)> {
                let mut pairs_ref: Vec<(&str, &str)> = Vec::with_capacity(indices.len());
                let mut any_enriched = false;
                for &idx in indices {
                    let ((side, fam), _, tf, bf) = &cands[idx];
                    pairs_ref.push((side.as_str(), fam.as_str()));
                    if *tf > *bf || *tf >= 0.35 {
                        any_enriched = true;
                    }
                }
                if !any_enriched || !target_set_is_mdp_compatible(slot_db, max_p, max_s, &pairs_ref) {
                    return None;
                }

                let mut top_hits: Vec<&ParsedEx> = Vec::new();
                for ex in &top_q {
                    if indices.iter().all(|&i| ex.families.contains_key(&cands[i].0)) {
                        top_hits.push(*ex);
                    }
                }
                if top_hits.len() < min_set_sup {
                    return None;
                }

                let bot_hits = bot_half
                    .iter()
                    .filter(|ex| indices.iter().all(|&i| ex.families.contains_key(&cands[i].0)))
                    .count();
                let set_top_freq = (top_hits.len() as f64) / top_n;
                let set_bot_freq = (bot_hits as f64) / bot_n;
                if set_top_freq < 0.50 && set_top_freq <= set_bot_freq * 1.25 {
                    return None;
                }

                let mut targets: Vec<(String, String, u8)> = Vec::with_capacity(indices.len());
                let mut observed_tiers: Vec<u8> = Vec::with_capacity(indices.len());
                for &idx in indices {
                    let (side, fam) = &cands[idx].0;
                    let obs_med_tier = if family_is_essence_only(slot_db, side, fam)
                        || family_is_desecrated_only(slot_db, side, fam)
                    {
                        0u8
                    } else {
                        let mut tiers: Vec<u8> = top_hits
                            .iter()
                            .filter_map(|ex| ex.families.get(&cands[idx].0).copied())
                            .filter(|&t| t > 0)
                            .collect();
                        if tiers.is_empty() {
                            0u8
                        } else {
                            tiers.sort_unstable();
                            tiers[tiers.len() / 2]
                        }
                    };
                    observed_tiers.push(obs_med_tier);
                    let max_tier = if obs_med_tier == 0 {
                        0u8
                    } else {
                        obs_med_tier.clamp(1, 2)
                    };
                    targets.push((side.clone(), fam.clone(), max_tier));
                }

                // Unbiased median across ALL listings in `sub` matching every target family at or
                // better than its target tier. If clamping to T1..=T2 excludes the observed cluster
                // (e.g. T3 Attack Speed on 2H Weapons), allow up to observed median tier (capped at T3).
                let collect_exact = |tgs: &[(String, String, u8)]| -> (Vec<f64>, Vec<usize>) {
                    let mut prices = Vec::new();
                    let mut fam_cnts = Vec::new();
                    for ex in sub.iter().copied() {
                        if tgs.iter().all(|(s, f, mt)| {
                            ex.families
                                .get(&(s.clone(), f.clone()))
                                .is_some_and(|&t| *mt == 0 || t == 0 || t <= *mt)
                        }) {
                            prices.push(target_attributable_price_div(ex, tgs));
                            fam_cnts.push(ex.families.len());
                        }
                    }
                    (prices, fam_cnts)
                };
                let (mut exact_prices, mut fam_cnts) = collect_exact(&targets);
                if exact_prices.len() < MIN_ARCHETYPE_SUPPORT && observed_tiers.iter().any(|&t| t >= 3) {
                    for (t_entry, &obs_t) in targets.iter_mut().zip(observed_tiers.iter()) {
                        if obs_t >= 3 {
                            t_entry.2 = obs_t.clamp(1, 3);
                        }
                    }
                    let (p2, f2) = collect_exact(&targets);
                    exact_prices = p2;
                    fam_cnts = f2;
                }
                if exact_prices.len() < MIN_ARCHETYPE_SUPPORT {
                    return None;
                }
                exact_prices.sort_by(f64::total_cmp);
                let market_price_div = round_4dp(median_sorted(&exact_prices));
                if market_price_div <= base_rounded * 2.0 {
                    return None;
                }
                if market_price_div <= sub_p50 * 1.25 && market_price_div < sub_p75 * 0.75 {
                    return None;
                }
                fam_cnts.sort_unstable();
                let med_fams = fam_cnts[fam_cnts.len() / 2];
                if targets.len() < 3 && med_fams >= 4 {
                    return None;
                }

                let support = exact_prices.len();
                let score = (support as f64).ln_1p()
                    * (market_price_div / base_rounded.max(0.1)).ln_1p();
                Some((
                    score,
                    LearnedCraftArchetype {
                        min_sockets,
                        target_families: targets,
                        market_price_div,
                        base_cost_div: base_rounded,
                        support,
                    },
                ))
            };

            // Apriori pass 1: frequent 2-family pairs in `top_q`.
            let n_cands = cands.len();
            let mut frequent_pair = vec![false; n_cands * n_cands];
            let mut mined: Vec<(f64, LearnedCraftArchetype)> = Vec::new();
            for i in 0..n_cands {
                for j in (i + 1)..n_cands {
                    let pair_top_cnt = top_q
                        .iter()
                        .filter(|ex| {
                            ex.families.contains_key(&cands[i].0)
                                && ex.families.contains_key(&cands[j].0)
                        })
                        .count();
                    if pair_top_cnt < min_set_sup {
                        continue;
                    }
                    frequent_pair[i * n_cands + j] = true;
                    if let Some(item) = eval_itemset(&[i, j]) {
                        mined.push(item);
                    }
                }
            }

            // Apriori pass 2: frequent 3-family triples whose 3 pairs all passed `min_set_sup`.
            for i in 0..n_cands {
                for j in (i + 1)..n_cands {
                    if !frequent_pair[i * n_cands + j] {
                        continue;
                    }
                    for k in (j + 1)..n_cands {
                        if !frequent_pair[i * n_cands + k] || !frequent_pair[j * n_cands + k] {
                            continue;
                        }
                        if let Some(item) = eval_itemset(&[i, j, k]) {
                            mined.push(item);
                        }
                    }
                }
            }

            mined.sort_by(|a, b| {
                b.0.total_cmp(&a.0)
                    .then_with(|| b.1.support.cmp(&a.1.support))
                    .then_with(|| b.1.market_price_div.total_cmp(&a.1.market_price_div))
                    .then_with(|| a.1.target_families.cmp(&b.1.target_families))
            });

            let dominant_price_floor = bucket_out
                .first()
                .map_or(0.0, |d| d.market_price_div * 0.25);

            for (_, arch) in mined {
                if bucket_out.len() >= max_emit {
                    break;
                }
                if dominant_price_floor > 0.0 && arch.market_price_div < dominant_price_floor {
                    continue;
                }
                let overlaps = bucket_out.iter().any(|existing| {
                    archetype_targets_overlap_within_bucket(
                        &existing.target_families,
                        &arch.target_families,
                    )
                });
                if overlaps {
                    continue;
                }
                // Reject redundant pair recombinations whose families are ALREADY all covered
                // across previously emitted archetypes in this bucket (forces genuine cluster
                // diversity instead of emitting all 3 pairs `{A,B}, {A,C}, {B,C}` of 3 mods).
                if !bucket_out.is_empty() {
                    let introduces_new_family = arch.target_families.iter().any(|(sa, fa, _)| {
                        !bucket_out.iter().any(|existing| {
                            existing
                                .target_families
                                .iter()
                                .any(|(sb, fb, _)| sa == sb && fa.eq_ignore_ascii_case(fb))
                        })
                    });
                    if !introduces_new_family {
                        continue;
                    }
                }
                bucket_out.push(arch);
            }

            bucket_out
        };

    let same_target_set = |a: &[(String, String, u8)], b: &[(String, String, u8)]| -> bool {
        a.len() == b.len()
            && a.iter().all(|(sa, fa, _)| {
                b.iter()
                    .any(|(sb, fb, _)| sa == sb && fa.eq_ignore_ascii_case(fb))
            })
    };

    const MAX_SLOT_ARCHETYPES: usize = 3;
    let mut out: Vec<LearnedCraftArchetype> = Vec::new();
    if norm_max_sock > 0 {
        let ex_sock = norm_max_sock.saturating_add(1);
        for arch in build_for_bucket(ex_sock, None, 10, 2) {
            if out.len() < MAX_SLOT_ARCHETYPES {
                out.push(arch);
            }
        }
    }
    let remaining = MAX_SLOT_ARCHETYPES.saturating_sub(out.len());
    if remaining > 0 {
        // Isolate normal-socket archetype discovery from Exceptional (+1 socket) items so
        // 2S/3S chase clusters (e.g. 2S Horror Boots) never contaminate `min_sockets = 0`!
        let normal_max = (norm_max_sock > 0).then_some(norm_max_sock);
        for std_arch in build_for_bucket(0, normal_max, MIN_ARCHETYPE_SUPPORT, remaining) {
            if out.len() >= MAX_SLOT_ARCHETYPES {
                break;
            }
            let duplicate_targets = out.iter().any(|a| {
                same_target_set(&a.target_families, &std_arch.target_families)
                    || (a.min_sockets == std_arch.min_sockets
                        && archetype_targets_overlap_within_bucket(
                            &a.target_families,
                            &std_arch.target_families,
                        ))
            });
            if !duplicate_targets {
                out.push(std_arch);
            }
        }
    }
    out
}

/// Aggregated out-of-sample error metrics for one pricing model variant.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ModelVariantMetrics {
    pub samples: usize,
    /// Mean absolute log error: `mean(|ln(pred_ex) - ln(actual_ex)|)`.
    pub mae_log: f64,
    /// Value-weighted mean absolute log error using `w = ln(1 + actual_div)`.
    #[serde(default)]
    pub vw_mae_log: f64,
    /// Median absolute percentage error: `median(|pred_ex - actual_ex| / actual_ex) * 100`.
    pub mdape_pct: f64,
    /// Percentage of predictions within 50% relative error (`|pred_ex - actual_ex| / actual_ex <= 0.50`).
    pub within_50_pct: f64,
    /// Mean signed log error (`mean(ln(pred_ex) - ln(actual_ex))`; positive = overpredicts).
    pub bias_log: f64,
}

/// Mike's plain-English `>= 5d` real-sale headline scoreboard (`k83`).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct HighValueScoreboard {
    pub samples: usize,
    pub min_div: f64,
    /// Typical % Error: `median(|pred - actual| / actual) * 100`.
    pub mdape_pct: f64,
    /// Hit Rate: percentage of sales within `±35%` (`|pred - actual| / actual <= 0.35`).
    pub within_35_pct: f64,
    /// Big Misses: count of sales more than `2.5x` off (`|ln(pred / actual)| > ln(2.5)`).
    pub big_misses_count: usize,
    /// Mean signed log error (`mean(ln(pred) - ln(actual))`).
    pub bias_log: f64,
    /// Mean absolute log error (`mean(|ln(pred) - ln(actual)|)`).
    pub mae_log: f64,
}

/// Head-to-head out-of-sample metrics comparing all 5 pricing variants on an identical held-out split.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct CvVariantScoreboard {
    pub slot_median: ModelVariantMetrics,
    pub additive_only: ModelVariantMetrics,
    pub gbdt_only: ModelVariantMetrics,
    #[serde(default)]
    pub comp_bracket: ModelVariantMetrics,
    pub hybrid: ModelVariantMetrics,
}

/// Per-slot out-of-sample CV metrics (used for both chronological 70/30 time-split and Ange sales).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct SlotCvMetrics {
    pub slot_key: String,
    pub train_samples: usize,
    pub test_samples: usize,
    pub has_gbdt: bool,
    pub variants: CvVariantScoreboard,
}

/// Per-item diagnostic residual for a held-out Ange confirmed sale.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct AngeCvResidual {
    pub time_utc: String,
    pub slot_key: String,
    pub rarity: String,
    pub item_name: String,
    pub base_type: String,
    pub actual_div: f64,
    pub slot_median_div: f64,
    pub additive_div: f64,
    pub gbdt_div: f64,
    pub hybrid_div: f64,
    pub hybrid_abs_log_err: f64,
    pub hybrid_ape_pct: f64,
}

/// Complete reproducible out-of-sample CV benchmark report returned by [`evaluate_local_model_cv`].
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct LocalModelCvReport {
    pub league: String,
    pub ex_per_div: f64,
    pub elapsed_ms: u64,
    pub live_surface_rows: usize,
    pub live_comps_rows: usize,
    /// Rows purged in `load_market_sources` from the user's own Trade2 shop/stash (`Hard Invariant #3`).
    #[serde(default)]
    pub purged_own_account_rows: usize,
    /// Additional market rows purged from Held-Out Ange training/comp pools via Ange ID,
    /// exact `(item_name, base_type)`, or `>= 75%` mod-key+roll Jaccard fingerprint match.
    #[serde(default)]
    pub purged_ange_overlap_rows: usize,
    /// Number of historical `(epoch_s, cpd, epd)` exchange-rate snapshots loaded (`M3`).
    #[serde(default)]
    pub rate_snapshots_loaded: usize,
    pub time_split_slots: Vec<SlotCvMetrics>,
    pub time_split_overall: CvVariantScoreboard,
    pub ange_evaluated: usize,
    pub ange_skipped_unmodeled: usize,
    pub ange_overall: CvVariantScoreboard,
    pub ange_by_slot: Vec<SlotCvMetrics>,
    pub ange_worst_residuals: Vec<AngeCvResidual>,
    /// Strict Time-Causal Walk-Forward Held-Out Ange (`observed_epoch_s <= sale_epoch_s` for
    /// BOTH training folds and comp prototypes, 0% future leakage!).
    #[serde(default)]
    pub ange_wf_evaluated: usize,
    #[serde(default)]
    pub ange_wf_skipped_insufficient_history: usize,
    #[serde(default)]
    pub ange_wf_overall: CvVariantScoreboard,
    /// Mike's plain-English `>= 5d` headline scoreboard on Standard Decontaminated Held-Out Ange (Hybrid).
    #[serde(default)]
    pub ange_5d_headline: HighValueScoreboard,
    /// Mike's plain-English `>= 5d` headline scoreboard on Strict Time-Causal Walk-Forward Ange (Hybrid).
    #[serde(default)]
    pub ange_wf_5d_headline: HighValueScoreboard,
    /// Primary value-weighted clearing score:
    /// `0.60 * VW_MAE_log(Walk-Forward Held-Out Ange, w=ln(1+P)) + 0.40 * VW_MAE_log(Fresh <=24h Comps, w=ln(1+P))`.
    #[serde(default)]
    pub vw_clearing_mae: f64,
    /// `(C)` Fresh clearing comps (`<= 24h` known unsold age) from the newest 30% test split.
    #[serde(default)]
    pub fresh_time_split_slots: Vec<SlotCvMetrics>,
    #[serde(default)]
    pub fresh_time_split_overall: CvVariantScoreboard,
    #[serde(default)]
    pub fresh_test_skipped_stale_or_unknown: usize,
    /// Pooled out-of-sample clearing accuracy combining `<= 24h` fresh test comps + held-out Ange sales.
    #[serde(default)]
    pub clearing_combined_overall: CvVariantScoreboard,
}

/// Maximum unsold listing age (in hours) counted as a fresh clearing comp in `(C)` CV evaluation
/// and receiving zero staleness deflation (`1.0x`) in [`stale_ask_clearing_factor`].
pub const FRESH_CLEARING_MAX_AGE_HOURS: f64 = 24.0;

/// Minimum realized Divine sale value for Mike's plain-English `5d+` real-sale headline scoreboard.
pub const HIGH_VALUE_HEADLINE_MIN_DIV: f64 = 5.0;

struct AngeEvalExample {
    sale_id: String,
    time_utc: String,
    item_name: String,
    slot_key: String,
    rarity: String,
    price_div: f64,
    example: SlotTrainingExample,
}

type SparseHistEntry = (String, String, String, ParsedItem, f64, usize, u64);

#[derive(Clone, Debug, Default)]
struct MarketListingMeta {
    unsold_age_hours: f64,
    has_known_unsold_age: bool,
    query_group: String,
    listing_id: String,
    item_id: String,
    item_name: String,
}

#[derive(Clone, Debug)]
struct MarketExampleWithMeta {
    example: SlotTrainingExample,
    meta: MarketListingMeta,
}

/// Estimate the empirical within-query Trade2 ask-price staleness slope
/// `beta_stale = d(ln price_ex) / d(ln(1 + unsold_age_days))` via demeaned fixed-effects OLS
/// across training queries having `>= 4` listings with observed unsold duration.
///
/// Pure data-driven estimation (zero hardcoded constants, zero leakage when called strictly on
/// training folds): returns `0.0` when fewer than 5 informative query groups exist.
pub fn estimate_within_query_staleness_slope<'a, I>(rows: I) -> f64
where
    I: IntoIterator<Item = (f64, f64, &'a str)>,
{
    let mut groups: BTreeMap<&'a str, Vec<(f64, f64)>> = BTreeMap::new();
    for (price_ex, unsold_hours, qg) in rows {
        if qg.is_empty()
            || !price_ex.is_finite()
            || price_ex <= 0.0
            || !unsold_hours.is_finite()
            || unsold_hours < 0.0
        {
            continue;
        }
        let x = (1.0 + unsold_hours / 24.0).ln();
        let y = price_ex.ln();
        groups.entry(qg).or_default().push((x, y));
    }

    let mut num = 0.0_f64;
    let mut den = 0.0_f64;
    let mut valid_groups = 0usize;
    for obs in groups.values() {
        if obs.len() < 4 {
            continue;
        }
        let n = obs.len() as f64;
        let mx = obs.iter().map(|(x, _)| *x).sum::<f64>() / n;
        let my = obs.iter().map(|(_, y)| *y).sum::<f64>() / n;
        let sxx: f64 = obs.iter().map(|(x, _)| (*x - mx) * (*x - mx)).sum();
        if sxx <= 1e-6 {
            continue;
        }
        let sxy: f64 = obs.iter().map(|(x, y)| (*x - mx) * (*y - my)).sum();
        num += sxy;
        den += sxx;
        valid_groups += 1;
    }
    if valid_groups < 5 || den <= 1e-6 {
        return 0.0;
    }
    round_4dp((num / den).clamp(0.0, 0.25))
}

/// Convert an unsold Trade2 asking price into its fresh clearing-equivalent price using the
/// empirically estimated within-query staleness slope `beta_stale`. Fresh listings (`<= 24h`
/// unsold) receive `1.0` (zero haircut); listings sitting unsold beyond `24h` are deflated
/// smoothly by `exp(-beta_stale * ln(1 + (unsold_age_hours - 24) / 24))`.
pub fn stale_ask_clearing_factor(unsold_age_hours: f64, beta_stale: f64) -> f64 {
    if !unsold_age_hours.is_finite()
        || unsold_age_hours <= FRESH_CLEARING_MAX_AGE_HOURS
        || !beta_stale.is_finite()
        || beta_stale <= 0.0
    {
        return 1.0;
    }
    let stale_days = (unsold_age_hours - FRESH_CLEARING_MAX_AGE_HOURS) / 24.0;
    let log_adj = -beta_stale.clamp(0.0, 0.25) * (1.0 + stale_days).ln();
    log_adj.exp().clamp(0.65, 1.0)
}

struct LoadedMarketSources {
    detected_league: String,
    non_ange_by_slot: BTreeMap<String, Vec<MarketExampleWithMeta>>,
    ange_sales: Vec<AngeEvalExample>,
    live_surface_rows: usize,
    live_comps_rows: usize,
    purged_own_account_rows: usize,
    rate_snapshots_loaded: usize,
    sparse_hist_items: Vec<SparseHistEntry>,
    grouped_ingested: BTreeMap<String, Vec<(f64, u64, IngestedLiveCompRecord)>>,
}

/// Dynamically detect the local user's own PoE account name(s) and own listed Trade2 item IDs
/// purely from per-league local cache/sheet files (`reprice_sheet.json`, `craft_stash_sheet.json`,
/// `merchant_item_cache.json`, `craft_stash_item_cache.json`, and optional seller fields in
/// `ange_sales.json`). Zero hardcoded account names or personal strings!
fn detect_own_accounts_and_ids(league_dir: &Path) -> (HashSet<String>, HashSet<String>) {
    let mut own_accounts: HashSet<String> = HashSet::new();
    let mut own_item_ids: HashSet<String> = HashSet::new();

    for sheet_name in [REPRICE_SHEET_FILENAME, CRAFT_STASH_SHEET_FILENAME] {
        let p = league_dir.join(sheet_name);
        let Ok(raw) = fs::read_to_string(&p) else {
            continue;
        };
        let Ok(val) = serde_json::from_str::<serde_json::Value>(&raw) else {
            continue;
        };
        if let Some(acc) = val.get("account").and_then(serde_json::Value::as_str) {
            let trimmed = acc.trim().to_ascii_lowercase();
            if !trimmed.is_empty() {
                own_accounts.insert(trimmed);
            }
        }
        if let Some(items) = val.get("items").and_then(serde_json::Value::as_array) {
            for item in items {
                if let Some(id) = item.get("id").and_then(serde_json::Value::as_str) {
                    let trimmed = id.trim().to_ascii_lowercase();
                    if !trimmed.is_empty() {
                        own_item_ids.insert(trimmed);
                    }
                }
            }
        }
    }

    for cache_name in ["merchant_item_cache.json", "craft_stash_item_cache.json"] {
        let p = league_dir.join(cache_name);
        let Ok(raw) = fs::read_to_string(&p) else {
            continue;
        };
        let Ok(val) = serde_json::from_str::<serde_json::Value>(&raw) else {
            continue;
        };
        if let Some(acc) = val.get("account").and_then(serde_json::Value::as_str) {
            let trimmed = acc.trim().to_ascii_lowercase();
            if !trimmed.is_empty() {
                own_accounts.insert(trimmed);
            }
        }
        if let Some(entries) = val.get("entries").and_then(serde_json::Value::as_object) {
            for (k, entry) in entries {
                let k_low = k.trim().to_ascii_lowercase();
                if !k_low.is_empty() {
                    own_item_ids.insert(k_low);
                }
                if let Some(id) = entry.get("id").and_then(serde_json::Value::as_str) {
                    let trimmed = id.trim().to_ascii_lowercase();
                    if !trimmed.is_empty() {
                        own_item_ids.insert(trimmed);
                    }
                }
            }
        }
    }

    let sales_p = ange_sales_path(league_dir);
    if let Ok(raw) = fs::read_to_string(&sales_p)
        && let Ok(val) = serde_json::from_str::<serde_json::Value>(&raw)
    {
        for field in ["account", "seller"] {
            if let Some(acc) = val.get(field).and_then(serde_json::Value::as_str) {
                let trimmed = acc.trim().to_ascii_lowercase();
                if !trimmed.is_empty() {
                    own_accounts.insert(trimmed);
                }
            }
        }
        if let Some(sales) = val.get("sales").and_then(serde_json::Value::as_array) {
            for s in sales {
                for field in ["seller", "account"] {
                    if let Some(acc) = s.get(field).and_then(serde_json::Value::as_str) {
                        let trimmed = acc.trim().to_ascii_lowercase();
                        if !trimmed.is_empty() {
                            own_accounts.insert(trimmed);
                        }
                    }
                }
            }
        }
    }

    (own_accounts, own_item_ids)
}

/// Build a canonical `(normalized_mod_key_lower, quantized_roll_x10)` fingerprint for exact
/// self-listing overlap detection (`>= 75%` Jaccard guard in Held-Out Ange evaluation).
fn mod_roll_fingerprint(features: &[(String, f64)]) -> HashSet<(String, i64)> {
    let mut explicit_fp: HashSet<(String, i64)> = HashSet::new();
    let mut all_fp: HashSet<(String, i64)> = HashSet::new();
    for (mk, roll) in features {
        if mk.trim().is_empty() || is_gbdt_structural_feature(mk) || !roll.is_finite() {
            continue;
        }
        let mk_low = mk.trim().to_ascii_lowercase();
        let q = (quantize_roll(*roll) * 10.0).round() as i64;
        all_fp.insert((mk_low.clone(), q));
        if !is_gbdt_header_or_rarity_feature(mk) {
            explicit_fp.insert((mk_low, q));
        }
    }
    if explicit_fp.len() >= 2 {
        explicit_fp
    } else {
        all_fp
    }
}

fn mod_fingerprint_jaccard(a: &HashSet<(String, i64)>, b: &HashSet<(String, i64)>) -> f64 {
    if a.len() < 2 || b.len() < 2 {
        return 0.0;
    }
    let inter = a.iter().filter(|k| b.contains(*k)).count();
    if inter == 0 {
        return 0.0;
    }
    let union = a.len() + b.len() - inter;
    if union == 0 {
        0.0
    } else {
        (inter as f64) / (union as f64)
    }
}

fn is_own_shop_query_marker(query_hash: &str) -> bool {
    let low = query_hash.trim().to_ascii_lowercase();
    low.starts_with("own_shop")
        || low.starts_with("self_listing")
        || low.starts_with("craft_stash")
        || low.starts_with("merchant_tab")
}

#[cfg(test)]
fn extract_ange_sale_example(
    sale: &AngeSale,
    epd: f64,
    pdb: &Poe2Db,
    now_s: u64,
    include_magic: bool,
) -> Option<AngeEvalExample> {
    let fallback = HistoricalRateTable::from_snapshots(Vec::new(), 25.0, epd);
    extract_ange_sale_example_with_rates(sale, epd, &fallback, pdb, now_s, include_magic)
}

fn extract_ange_sale_example_with_rates(
    sale: &AngeSale,
    epd: f64,
    rate_table: &HistoricalRateTable,
    pdb: &Poe2Db,
    now_s: u64,
    include_magic: bool,
) -> Option<AngeEvalExample> {
    let ts = parse_utc_to_epoch(&sale.time_utc, now_s);
    // Normalize Chaos/Exalted Ange sales at exact sale-time `(cpd, epd)` (`M3`) so historical
    // currency drift does not inflate older Chaos sales; fall back to `sale.price_div` when
    // `price_amount` / `price_currency` is omitted (e.g. minimal unit-test fixtures).
    let effective_price_div = if sale.price_amount.is_finite()
        && sale.price_amount > 0.0
        && !sale.price_currency.trim().is_empty()
    {
        rate_table
            .convert_to_div(sale.price_amount, &sale.price_currency, ts)
            .unwrap_or(sale.price_div)
    } else {
        sale.price_div
    };
    if !effective_price_div.is_finite()
        || effective_price_div <= 0.02
        || effective_price_div > 1_000.0
        || sale.mods.is_empty()
        || sale.corrupted
        || sale.rarity.eq_ignore_ascii_case("Unique")
        || sale.rarity.eq_ignore_ascii_case("Normal")
    {
        return None;
    }
    let is_magic = sale.rarity.eq_ignore_ascii_case("Magic");
    if is_magic && !include_magic {
        return None;
    }
    let base_type = sale.base_type.trim();
    let slot_key = if let Some(b) = lookup_base(base_type) {
        resolve_slot_key(
            &b.item_class,
            base_type,
            b.ar.round() as i32,
            b.ev.round() as i32,
            b.es.round() as i32,
        )
    } else if !sale.slot_label.trim().is_empty() && sale.slot_label != "Other" {
        sale.slot_label.trim().to_string()
    } else {
        return None;
    };

    let mut features: Vec<(String, f64)> = Vec::with_capacity(sale.mods.len() + 5);
    let mut feat_idx: HashMap<String, usize> = HashMap::new();
    let mut push_sale_feat = |k: String, r: f64| {
        if k.is_empty() || !r.is_finite() {
            return;
        }
        if let Some(&idx) = feat_idx.get(&k) {
            features[idx].1 += r;
        } else {
            feat_idx.insert(k.clone(), features.len());
            features.push((k, r));
        }
    };
    if is_magic { push_sale_feat("Item Rarity: Magic".to_string(), 1.0); }
    let (proj_es, proj_ar, proj_ev, est_socks) =
        project_ange_sale_defences(base_type, &sale.mods, sale.sockets, sale.quality);
    let is_def_slot = is_defence_header_slot(&slot_key);
    let is_atk_weapon = is_attack_weapon_slot(&slot_key);
    if is_def_slot {
        let eff_es = (sale.energy_shield.min(i32::MAX as u32) as i32).max(proj_es);
        let eff_ar = (sale.armour.min(i32::MAX as u32) as i32).max(proj_ar);
        let eff_ev = (sale.evasion.min(i32::MAX as u32) as i32).max(proj_ev);
        if is_es_defence_slot(&slot_key) && eff_es > 0 {
            push_sale_feat("Energy Shield: #".to_string(), eff_es as f64);
        }
        if eff_ar > 0 {
            push_sale_feat("Armour: #".to_string(), eff_ar as f64);
        }
        if eff_ev > 0 {
            push_sale_feat("Evasion Rating: #".to_string(), eff_ev as f64);
        }
    }
    let norm_max_socks = normal_max_sockets(&slot_key);
    if sale.sockets > 0 {
        if sale.sockets > norm_max_socks {
            push_sale_feat("Rune Sockets: #".to_string(), f64::from(sale.sockets));
        }
    } else if is_def_slot && est_socks > norm_max_socks {
        push_sale_feat("Rune Sockets: #".to_string(), f64::from(est_socks));
    }
    if is_atk_weapon {
        let dps = if sale.weapon_dps.is_finite() && sale.weapon_dps > 0.0 {
            sale.weapon_dps.round()
        } else {
            project_ange_sale_weapon_dps(base_type, &slot_key, &sale.mods, sale.quality)
        };
        if dps > 0.0 {
            push_sale_feat("Weapon DPS: #".to_string(), dps);
        }
    }
    let is_sceptre = slot_key == "Sceptre";
    if is_sceptre {
        let mut pct_spirit = 0.0_f64;
        for raw_m in &sale.mods {
            for m in raw_m.split(" + ").flat_map(str::lines) {
                if m.to_ascii_lowercase().contains("% increased spirit") {
                    pct_spirit += normalize_mod_key_and_roll(m).1;
                }
            }
        }
        push_sale_feat(
            "+# to Spirit".to_string(),
            (100.0 * (1.0 + pct_spirit * 0.01)).round(),
        );
    }
    let mut max_spec_spell = 0.0_f64;
    for raw_m in &sale.mods {
        if is_unrevealed_placeholder_mod(raw_m) {
            continue;
        }
        for sub in raw_m.split(" + ").flat_map(str::lines) {
            let m = sub.trim();
            if m.is_empty() || is_unrevealed_placeholder_mod(m) {
                continue;
            }
            let (mk, roll) = normalize_mod_key_and_roll(m);
            if mk.is_empty() || !roll.is_finite() {
                continue;
            }
            if is_sceptre
                && (mk.eq_ignore_ascii_case("+# to Spirit")
                    || mk.eq_ignore_ascii_case("#% increased Spirit"))
            {
                continue;
            }
            if is_specific_spell_skill_level_key(&mk) && roll > max_spec_spell {
                max_spec_spell = roll;
            }
            push_sale_feat(mk, roll);
        }
    }
    if max_spec_spell > 0.0 {
        let uk = "+# to Level of all Spell Skills";
        if let Some(&idx) = feat_idx.get(uk) {
            if max_spec_spell > features[idx].1 {
                features[idx].1 = max_spec_spell;
            }
        } else {
            features.push((uk.to_string(), max_spec_spell));
        }
    }
    if sale.quality > 0 {
        if (!is_def_slot && !is_atk_weapon) || sale.quality > 20 {
            let real_q = f64::from(sale.quality);
            if let Some(&idx) = feat_idx.get("Quality: +#%") {
                features[idx].1 = real_q;
            } else {
                feat_idx.insert("Quality: +#%".to_string(), features.len());
                features.push(("Quality: +#%".to_string(), real_q));
            }
        }
    } else {
        let max_qual_bonus = feat_idx
            .get("+#% to Maximum Quality")
            .and_then(|&idx| features.get(idx))
            .map_or(0.0, |(_, v)| *v);
        let inferred_q = infer_ange_sale_catalyst_quality(&slot_key, &sale.mods, max_qual_bonus, pdb);
        if inferred_q > 0.0 {
            if let Some(&idx) = feat_idx.get("Quality: +#%") {
                if inferred_q > features[idx].1 {
                    features[idx].1 = inferred_q;
                }
            } else {
                feat_idx.insert("Quality: +#%".to_string(), features.len());
                features.push(("Quality: +#%".to_string(), inferred_q));
            }
        }
    }
    if features.is_empty() {
        return None;
    }
    let exp_affix_count = sale
        .mods
        .iter()
        .filter(|m| {
            let low = m.trim().to_ascii_lowercase();
            !low.is_empty()
                && !is_unrevealed_placeholder_mod(&low)
                && !low.ends_with("(imp)")
                && !low.ends_with("(implicit)")
                && !low.ends_with("(rune)")
        })
        .count() as f64;
    features.push((GBDT_AFFIX_COUNT_FEAT.to_string(), exp_affix_count));
    if let Some(ratio) = base_items_db().base_tier_ratio_by_name(base_type) {
        features.push((GBDT_BASE_TIER_FEAT.to_string(), ratio));
    }
    if sale.ilvl >= 82 {
        features.push(("Item Level >= 82".to_string(), 1.0));
    }
    if sale.ilvl > 0 {
        features.push((GBDT_ILVL_FEAT.to_string(), f64::from(sale.ilvl)));
    }
    Some(AngeEvalExample {
        sale_id: sale.id.trim().to_string(),
        time_utc: sale.time_utc.clone(),
        item_name: sale.item_name.trim().to_string(),
        slot_key,
        rarity: if sale.rarity.trim().is_empty() {
            "Rare".to_string()
        } else {
            sale.rarity.trim().to_string()
        },
        price_div: effective_price_div,
        example: SlotTrainingExample {
            base_type: base_type.to_string(),
            price_ex: effective_price_div * epd,
            features,
            sample_weight: 2.5,
            timestamp_s: ts,
        },
    })
}

fn load_market_sources(
    league_dir: &Path,
    league_filter: Option<&str>,
    ex_per_div: f64,
    pdb: &Poe2Db,
    now_s: u64,
) -> LoadedMarketSources {
    let epd = effective_epd(ex_per_div);
    let target_slug = league_filter.map(league_slug);
    let mut detected_league = league_filter.unwrap_or("").trim().to_string();
    let mut non_ange_by_slot: BTreeMap<String, Vec<MarketExampleWithMeta>> = BTreeMap::new();
    let (own_accounts, own_item_ids) = detect_own_accounts_and_ids(league_dir);
    let mut purged_own_account_rows = 0usize;

    // 1. Pre-scan craft_history.jsonl
    let mut history_records: Vec<CraftHistoryRecord> = Vec::new();
    let hist_path = craft_history_path(league_dir);
    if let Ok(raw) = fs::read_to_string(&hist_path) {
        for line in raw.lines().filter(|l| !l.trim().is_empty()) {
            if let Ok(rec) = serde_json::from_str::<CraftHistoryRecord>(line) {
                if detected_league.is_empty() && !rec.league.trim().is_empty() {
                    detected_league = rec.league.trim().to_string();
                }
                history_records.push(rec);
            }
        }
    }

    // 2. Peek `ange_sales.json` for fallback `chaos_per_div` and load `HistoricalRateTable`
    //    (`rate_history.json` + `archive/market_history/currency_rates_history.jsonl`) so BOTH
    //    Ange sales and Trade2 comps normalize Chaos/Exalt prices at observation time (`M3`).
    let mut ange_sales: Vec<AngeEvalExample> = Vec::new();
    let mut live_chaos_per_div = 25.0_f64;
    let sales_path = ange_sales_path(league_dir);
    let ange_snap = load_ange_sales_cache(&sales_path);
    if let Some(ref snap) = ange_snap {
        let league_ok = snap.league.trim().is_empty()
            || target_slug
                .as_deref()
                .is_none_or(|slug| league_slug(&snap.league) == slug);
        if league_ok && snap.chaos_per_div.is_finite() && snap.chaos_per_div > 0.0 {
            live_chaos_per_div = snap.chaos_per_div;
        }
    }
    let rate_table = HistoricalRateTable::load(league_dir, live_chaos_per_div, epd);
    let rate_snapshots_loaded = rate_table.len();

    if let Some(snap) = ange_snap {
        let league_ok = snap.league.trim().is_empty()
            || target_slug
                .as_deref()
                .is_none_or(|slug| league_slug(&snap.league) == slug);
        if league_ok {
            if detected_league.is_empty() && !snap.league.trim().is_empty() {
                detected_league = snap.league.trim().to_string();
            }
            for sale in &snap.sales {
                if let Some(ae) =
                    extract_ange_sale_example_with_rates(sale, epd, &rate_table, pdb, now_s, true)
                {
                    ange_sales.push(ae);
                }
            }
        }
    }

    // 3. Collect individual listings + grouped medians from `live_comps_ingested.jsonl` FIRST,
    //    purging any self-listings from the user's own account/stash (`Hard Invariant #3`) and
    //    converting Chaos/Exalted asking prices at exact observation time (`M3`).
    let mut seen_listing_ids: HashSet<String> = HashSet::new();
    let mut live_comps_rows = 0usize;
    let mut grouped_ingested: BTreeMap<String, Vec<(f64, u64, IngestedLiveCompRecord)>> =
        BTreeMap::new();
    let ingested_path = live_comps_ingested_path(league_dir);
    if let Ok(raw) = fs::read_to_string(&ingested_path) {
        for line in raw.lines().filter(|l| !l.trim().is_empty()) {
            let Ok(rec) = serde_json::from_str::<IngestedLiveCompRecord>(line) else {
                continue;
            };
            if !rec.league.trim().is_empty()
                && let Some(ref ts_slug) = target_slug
                && league_slug(&rec.league) != *ts_slug
            {
                continue;
            }
            let seller_acc = rec
                .listing
                .get("account")
                .and_then(|a| a.get("name"))
                .and_then(serde_json::Value::as_str)
                .map(|s| s.trim().to_ascii_lowercase())
                .unwrap_or_default();
            let lid_trim = rec.id.trim();
            let lid_low = lid_trim.to_ascii_lowercase();
            let item_id_trim = rec
                .item
                .get("id")
                .and_then(serde_json::Value::as_str)
                .map(str::trim)
                .unwrap_or("");
            let item_id_low = item_id_trim.to_ascii_lowercase();
            if (!seller_acc.is_empty() && own_accounts.contains(&seller_acc))
                || (!lid_low.is_empty() && own_item_ids.contains(&lid_low))
                || (!item_id_low.is_empty() && own_item_ids.contains(&item_id_low))
                || is_own_shop_query_marker(&rec.query_hash)
            {
                purged_own_account_rows += 1;
                continue;
            }

            let ingested_ts = parse_utc_to_epoch(&rec.ingested_at_utc, now_s);
            let indexed_opt = rec
                .listing
                .get("indexed")
                .and_then(serde_json::Value::as_str)
                .map(|s| parse_utc_to_epoch(s, 0))
                .filter(|&t| t > 0);
            let ts = indexed_opt.unwrap_or(ingested_ts);

            let Some(price_ex) = rate_table.convert_listing_to_ex_filtered(
                rec.price_amount,
                &rec.price_currency,
                ts,
                epd,
            ) else {
                continue;
            };
            if price_ex > 1_000.0 * epd {
                continue;
            }
            let unsold_age_hours = indexed_opt
                .map_or(0.0, |idx_ts| (ingested_ts.saturating_sub(idx_ts) as f64) / 3600.0);
            let query_group = if rec.query_hash.trim().is_empty() {
                String::new()
            } else {
                format!("lc:{}", rec.query_hash.trim())
            };
            let item_name = rec
                .item
                .get("name")
                .and_then(serde_json::Value::as_str)
                .map(|s| strip_poe2_markup(s).trim().to_string())
                .unwrap_or_default();
            let dup_id = !lid_trim.is_empty() && seen_listing_ids.contains(lid_trim);
            if !dup_id
                && let Some((synth_text, parsed)) =
                    parsed_item_from_trade2_json(&rec.item, &rec.slot_key)
                && !parsed.corrupted
                && !parsed.rarity.eq_ignore_ascii_case("Unique")
            {
                let features = extract_model_features(&synth_text, &parsed);
                if !features.is_empty() {
                    if !lid_trim.is_empty() {
                        seen_listing_ids.insert(lid_trim.to_string());
                    }
                    non_ange_by_slot
                        .entry(parsed.slot_key.clone())
                        .or_default()
                        .push(MarketExampleWithMeta {
                            example: SlotTrainingExample {
                                base_type: parsed.base_type.clone(),
                                price_ex,
                                features,
                                sample_weight: 1.25,
                                timestamp_s: ts,
                            },
                            meta: MarketListingMeta {
                                unsold_age_hours,
                                has_known_unsold_age: indexed_opt.is_some(),
                                query_group,
                                listing_id: lid_trim.to_string(),
                                item_id: item_id_trim.to_string(),
                                item_name,
                            },
                        });
                    live_comps_rows += 1;
                }
            }
            grouped_ingested
                .entry(rec.query_hash.clone())
                .or_default()
                .push((price_ex, ts, rec));
        }
    }

    // 4. Collect real Trade2 market listings from all `live_surface_*.json` files in `league_dir`,
    //    skipping own-account/own-item rows and any listing `id` already ingested at full fidelity
    //    from `live_comps_ingested.jsonl`, and applying observation-time rate normalization (`M3`).
    let mut live_surface_rows = 0usize;
    if let Ok(entries) = fs::read_dir(league_dir) {
        let mut surface_paths: Vec<PathBuf> = entries
            .flatten()
            .map(|e| e.path())
            .filter(|p| {
                p.file_name()
                    .and_then(|n| n.to_str())
                    .is_some_and(|n| n.starts_with("live_surface_") && n.ends_with(".json"))
            })
            .collect();
        surface_paths.sort();

        for sp in surface_paths {
            let Ok(raw) = fs::read_to_string(&sp) else {
                continue;
            };
            let Ok(val) = serde_json::from_str::<serde_json::Value>(&raw) else {
                continue;
            };
            let surface_league = val
                .get("league")
                .and_then(serde_json::Value::as_str)
                .unwrap_or("");
            if !surface_league.trim().is_empty() {
                if let Some(ref ts_slug) = target_slug
                    && league_slug(surface_league) != *ts_slug
                {
                    continue;
                }
                if detected_league.is_empty() {
                    detected_league = surface_league.trim().to_string();
                }
            }
            let slot_key = val
                .get("slot_key")
                .and_then(serde_json::Value::as_str)
                .unwrap_or("")
                .trim()
                .to_string();
            if slot_key.is_empty() {
                continue;
            }
            let file_ts = val
                .get("fetched_at_epoch_s")
                .and_then(serde_json::Value::as_u64)
                .filter(|&t| t > 0)
                .unwrap_or(now_s);
            let Some(listings) = val.get("listings").and_then(serde_json::Value::as_array) else {
                continue;
            };
            for row in listings {
                let lid = row
                    .get("id")
                    .and_then(serde_json::Value::as_str)
                    .map(str::trim)
                    .unwrap_or("");
                let lid_low = lid.to_ascii_lowercase();
                let row_acc = row
                    .get("account")
                    .and_then(serde_json::Value::as_str)
                    .map(|s| s.trim().to_ascii_lowercase())
                    .unwrap_or_default();
                if (!lid_low.is_empty() && own_item_ids.contains(&lid_low))
                    || (!row_acc.is_empty() && own_accounts.contains(&row_acc))
                {
                    purged_own_account_rows += 1;
                    continue;
                }
                if !lid.is_empty() && seen_listing_ids.contains(lid) {
                    continue;
                }
                if row
                    .get("corrupted")
                    .and_then(serde_json::Value::as_bool)
                    .unwrap_or(false)
                {
                    continue;
                }
                let indexed_opt = row
                    .get("indexed_utc_secs")
                    .and_then(serde_json::Value::as_u64)
                    .filter(|&t| t > 0)
                    .or_else(|| {
                        row.get("indexed_utc")
                            .and_then(serde_json::Value::as_str)
                            .map(|s| parse_utc_to_epoch(s, 0))
                            .filter(|&t| t > 0)
                    });
                let ts = indexed_opt.unwrap_or(file_ts);

                let raw_amt = row
                    .get("price_amount")
                    .and_then(serde_json::Value::as_f64)
                    .unwrap_or(0.0);
                let raw_cur = row
                    .get("price_currency")
                    .and_then(serde_json::Value::as_str)
                    .unwrap_or("");
                let price_ex = if raw_amt.is_finite() && raw_amt > 0.0 && !raw_cur.trim().is_empty()
                {
                    // Reject non-main dust currencies (`regal`/`alch`/`aug`/`transmute`/`chance`/
                    // `wisdom`) and sub-1-Exalt listings outright — NEVER fall back to `price_div`
                    // when an explicit currency string failed validation (`k85`).
                    let Some(ex_v) =
                        rate_table.convert_listing_to_ex_filtered(raw_amt, raw_cur, ts, epd)
                    else {
                        continue;
                    };
                    ex_v
                } else {
                    let pd = row
                        .get("price_div")
                        .and_then(serde_json::Value::as_f64)
                        .unwrap_or(0.0);
                    let (_, obs_epd) = rate_table.lookup(ts);
                    if is_sub_exalt_dust_div(pd, obs_epd) {
                        continue;
                    }
                    pd * epd
                };
                if !price_ex.is_finite() || price_ex <= 0.0 || price_ex > 1_000.0 * epd {
                    continue;
                }
                let base_type = row
                    .get("base_type")
                    .and_then(serde_json::Value::as_str)
                    .unwrap_or("")
                    .trim()
                    .to_string();
                let item_name = row
                    .get("name")
                    .and_then(serde_json::Value::as_str)
                    .map(|s| strip_poe2_markup(s).trim().to_string())
                    .unwrap_or_default();
                let features = extract_features_from_live_surface_row(row, &slot_key);
                if features.is_empty() {
                    continue;
                }
                if !lid.is_empty() {
                    seen_listing_ids.insert(lid.to_string());
                }
                let unsold_age_hours = indexed_opt
                    .map_or(0.0, |idx_ts| (file_ts.saturating_sub(idx_ts) as f64) / 3600.0);
                let source_q = row
                    .get("source_query")
                    .and_then(serde_json::Value::as_str)
                    .unwrap_or("")
                    .trim();
                let query_group = if source_q.is_empty() {
                    String::new()
                } else {
                    format!("sf:{slot_key}:{source_q}")
                };
                non_ange_by_slot
                    .entry(slot_key.clone())
                    .or_default()
                    .push(MarketExampleWithMeta {
                        example: SlotTrainingExample {
                            base_type,
                            price_ex,
                            features,
                            sample_weight: 1.0,
                            timestamp_s: ts,
                        },
                        meta: MarketListingMeta {
                            unsold_age_hours,
                            has_known_unsold_age: indexed_opt.is_some(),
                            query_group,
                            listing_id: lid.to_string(),
                            item_id: lid.to_string(),
                            item_name,
                        },
                    });
                live_surface_rows += 1;
            }
        }
    }

    // 4b. Collect craft_history.jsonl records backed by >= 4 live Trade2 comps
    let mut seen_hist_hashes: HashSet<String> = HashSet::new();
    let mut sparse_hist_items: Vec<SparseHistEntry> = Vec::new();
    for rec in &history_records {
        if rec.rarity.eq_ignore_ascii_case("Unique")
            || rec.live_comps_count < 4
            || rec.raw_text.trim().is_empty()
        {
            continue;
        }
        let Some(live_div) = rec
            .live_comps_median_div
            .filter(|v| v.is_finite() && *v > 0.0 && *v <= 1_000.0)
        else {
            continue;
        };
        if !rec.hash.is_empty() && !seen_hist_hashes.insert(rec.hash.clone()) {
            continue;
        }
        if let Ok(parsed) = parse_poe2_item(&rec.raw_text, pdb) {
            if parsed.corrupted || parsed.rarity.eq_ignore_ascii_case("Unique") {
                continue;
            }
            let ts = parse_utc_to_epoch(&rec.timestamp_utc, now_s);
            let (_, obs_epd) = rate_table.lookup(ts);
            if is_sub_exalt_dust_div(live_div, obs_epd) {
                continue;
            }
            let fair_ex = live_div * epd;
            let features = extract_model_features(&rec.raw_text, &parsed);
            if !features.is_empty() {
                non_ange_by_slot
                    .entry(parsed.slot_key.clone())
                    .or_default()
                    .push(MarketExampleWithMeta {
                        example: SlotTrainingExample {
                            base_type: parsed.base_type.clone(),
                            price_ex: fair_ex,
                            features,
                            sample_weight: 1.5,
                            timestamp_s: ts,
                        },
                        meta: MarketListingMeta::default(),
                    });
                live_comps_rows += 1;
            }
            sparse_hist_items.push((
                parsed.slot_key.clone(),
                parsed.base_type.clone(),
                rec.raw_text.clone(),
                parsed,
                fair_ex,
                rec.live_comps_count,
                ts,
            ));
        }
    }

    if detected_league.is_empty() {
        detected_league = league_dir
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| "Unknown".to_string());
    }

    LoadedMarketSources {
        detected_league,
        non_ange_by_slot,
        ange_sales,
        live_surface_rows,
        live_comps_rows,
        purged_own_account_rows,
        rate_snapshots_loaded,
        sparse_hist_items,
        grouped_ingested,
    }
}

#[derive(Default)]
struct VariantAccumulator {
    abs_log_errs: Vec<f64>,
    signed_log_errs: Vec<f64>,
    apes: Vec<f64>,
    within_50_hits: usize,
    vw_abs_err_sum: f64,
    vw_weight_sum: f64,
}

impl VariantAccumulator {
    fn push(&mut self, pred_ex: f64, actual_ex: f64, epd: f64) {
        if !pred_ex.is_finite() || pred_ex <= 0.0 || !actual_ex.is_finite() || actual_ex <= 0.0 {
            return;
        }
        let log_err = pred_ex.ln() - actual_ex.ln();
        let abs_log = log_err.abs();
        let ape = (pred_ex - actual_ex).abs() / actual_ex;
        let actual_div = (actual_ex / effective_epd(epd)).max(0.0);
        let vw = (1.0 + actual_div).ln().max(1e-6);
        self.abs_log_errs.push(abs_log);
        self.signed_log_errs.push(log_err);
        self.apes.push(ape);
        if ape <= 0.50 + 1e-12 {
            self.within_50_hits += 1;
        }
        self.vw_abs_err_sum += vw * abs_log;
        self.vw_weight_sum += vw;
    }

    fn finish(&self) -> ModelVariantMetrics {
        let n = self.abs_log_errs.len();
        if n == 0 {
            return ModelVariantMetrics::default();
        }
        let nf = n as f64;
        let mae_log = self.abs_log_errs.iter().sum::<f64>() / nf;
        let vw_mae_log = if self.vw_weight_sum > 1e-12 {
            self.vw_abs_err_sum / self.vw_weight_sum
        } else {
            mae_log
        };
        let bias_log = self.signed_log_errs.iter().sum::<f64>() / nf;
        let mut sorted_apes = self.apes.clone();
        sorted_apes.sort_by(f64::total_cmp);
        let mdape_pct = median_sorted(&sorted_apes) * 100.0;
        let within_50_pct = ((self.within_50_hits as f64) / nf) * 100.0;
        ModelVariantMetrics {
            samples: n,
            mae_log: round_4dp(mae_log),
            vw_mae_log: round_4dp(vw_mae_log),
            mdape_pct: (mdape_pct * 100.0).round() * 0.01,
            within_50_pct: (within_50_pct * 100.0).round() * 0.01,
            bias_log: round_4dp(bias_log),
        }
    }
}

#[derive(Default)]
struct HighValueAccumulator {
    abs_log_errs: Vec<f64>,
    signed_log_errs: Vec<f64>,
    apes: Vec<f64>,
    within_35_hits: usize,
    big_misses: usize,
}

impl HighValueAccumulator {
    fn push(&mut self, pred_ex: f64, actual_ex: f64, actual_div: f64, min_div: f64) {
        if !pred_ex.is_finite()
            || pred_ex <= 0.0
            || !actual_ex.is_finite()
            || actual_ex <= 0.0
            || !actual_div.is_finite()
            || actual_div + 1e-9 < min_div
        {
            return;
        }
        let log_err = pred_ex.ln() - actual_ex.ln();
        let abs_log = log_err.abs();
        let ape = (pred_ex - actual_ex).abs() / actual_ex;
        self.abs_log_errs.push(abs_log);
        self.signed_log_errs.push(log_err);
        self.apes.push(ape);
        if ape <= 0.35 + 1e-12 {
            self.within_35_hits += 1;
        }
        if abs_log > 2.5_f64.ln() + 1e-12 {
            self.big_misses += 1;
        }
    }

    fn finish(&self, min_div: f64) -> HighValueScoreboard {
        let n = self.abs_log_errs.len();
        if n == 0 {
            return HighValueScoreboard {
                min_div,
                ..Default::default()
            };
        }
        let nf = n as f64;
        let mae_log = self.abs_log_errs.iter().sum::<f64>() / nf;
        let bias_log = self.signed_log_errs.iter().sum::<f64>() / nf;
        let mut sorted_apes = self.apes.clone();
        sorted_apes.sort_by(f64::total_cmp);
        let mdape_pct = median_sorted(&sorted_apes) * 100.0;
        let within_35_pct = ((self.within_35_hits as f64) / nf) * 100.0;
        HighValueScoreboard {
            samples: n,
            min_div,
            mdape_pct: (mdape_pct * 100.0).round() * 0.01,
            within_35_pct: (within_35_pct * 100.0).round() * 0.01,
            big_misses_count: self.big_misses,
            bias_log: round_4dp(bias_log),
            mae_log: round_4dp(mae_log),
        }
    }
}

#[derive(Default)]
struct ScoreboardAccumulator {
    slot_median: VariantAccumulator,
    additive_only: VariantAccumulator,
    gbdt_only: VariantAccumulator,
    comp_bracket: VariantAccumulator,
    hybrid: VariantAccumulator,
}

impl ScoreboardAccumulator {
    #[allow(clippy::too_many_arguments)]
    fn push(
        &mut self,
        actual_ex: f64,
        med_ex: f64,
        add_ex: f64,
        gbdt_ex: f64,
        comp_ex: f64,
        hyb_ex: f64,
        epd: f64,
    ) {
        self.slot_median.push(med_ex, actual_ex, epd);
        self.additive_only.push(add_ex, actual_ex, epd);
        self.gbdt_only.push(gbdt_ex, actual_ex, epd);
        self.comp_bracket.push(comp_ex, actual_ex, epd);
        self.hybrid.push(hyb_ex, actual_ex, epd);
    }

    fn finish(&self) -> CvVariantScoreboard {
        CvVariantScoreboard {
            slot_median: self.slot_median.finish(),
            additive_only: self.additive_only.finish(),
            gbdt_only: self.gbdt_only.finish(),
            comp_bracket: self.comp_bracket.finish(),
            hybrid: self.hybrid.finish(),
        }
    }
}

fn median_price_ex(examples: &[SlotTrainingExample]) -> f64 {
    let mut prices: Vec<f64> = examples
        .iter()
        .map(|ex| ex.price_ex)
        .filter(|v| v.is_finite() && *v > 0.0)
        .collect();
    if prices.is_empty() {
        return 0.0;
    }
    prices.sort_by(f64::total_cmp);
    median_sorted(&prices)
}

fn cmp_chronological_example(a: &SlotTrainingExample, b: &SlotTrainingExample) -> std::cmp::Ordering {
    a.timestamp_s
        .cmp(&b.timestamp_s)
        .then_with(|| a.base_type.cmp(&b.base_type))
        .then_with(|| a.price_ex.total_cmp(&b.price_ex))
        .then_with(|| a.features.len().cmp(&b.features.len()))
        .then_with(|| {
            let fa = a.features.first().map(|(k, v)| (k.as_str(), v.to_bits()));
            let fb = b.features.first().map(|(k, v)| (k.as_str(), v.to_bits()));
            fa.cmp(&fb)
        })
}

/// Run a permanent, reproducible, read-only **out-of-sample CV benchmark** comparing:
/// 1. `slot_median` (naive constant training median)
/// 2. `additive_only` (log-linear `ModFactorCurve`, `alpha = 0`)
/// 3. `gbdt_only` (`SlotGbdtModel`, `alpha = 1.0`)
/// 4. `hybrid` (`LocalFactorModel` blend with `alpha_max = 0.85`)
///
/// Evaluates on BOTH:
/// - **(A) Chronological 70/30 time-split per slot** (sorted by `(timestamp_s, base_type, price_ex)`
///   — oldest 70% train -> newest 30% held-out test, zero leakage across slots).
/// - **(B) 100% Held-out Ange confirmed sales** (trained ONLY on `live_surface` + `live_comps`
///   with ZERO Ange sales in train -> evaluated on every confirmed Rare/Magic Ange sale).
///
/// Strictly read-only: NEVER writes or mutates any file in `league_dir`.
pub fn evaluate_local_model_cv(
    league_dir: &Path,
    ex_per_div: f64,
    pdb: &Poe2Db,
    overrides: &ModelOverridesFile,
) -> Result<LocalModelCvReport> {
    evaluate_local_model_cv_with_config(
        league_dir,
        ex_per_div,
        pdb,
        overrides,
        GbdtConfig::default(),
        LOCAL_MODEL_GBDT_ALPHA_MAX,
    )
}

/// Like [`evaluate_local_model_cv`], with explicit [`GbdtConfig`] and `hybrid_alpha_max` for
/// controlled one-change-at-a-time hyperparameter ablations.
pub fn evaluate_local_model_cv_with_config(
    league_dir: &Path,
    ex_per_div: f64,
    pdb: &Poe2Db,
    overrides: &ModelOverridesFile,
    gbdt_cfg: GbdtConfig,
    hybrid_alpha_max: f64,
) -> Result<LocalModelCvReport> {
    evaluate_local_model_cv_with_comp_config(
        league_dir,
        ex_per_div,
        pdb,
        overrides,
        gbdt_cfg,
        hybrid_alpha_max,
        LOCAL_MODEL_COMP_BRACKET_WEIGHT,
        LOCAL_MODEL_COMP_BRACKET_LAMBDA,
    )
}

/// Like [`evaluate_local_model_cv_with_config`], with explicit Comp-Bracketing blend weight
/// `w_comp` and dominance slope `lambda` for strictly zero-leakage empirical A/B sweeps.
#[allow(clippy::too_many_arguments)]
pub fn evaluate_local_model_cv_with_comp_config(
    league_dir: &Path,
    ex_per_div: f64,
    pdb: &Poe2Db,
    overrides: &ModelOverridesFile,
    gbdt_cfg: GbdtConfig,
    hybrid_alpha_max: f64,
    comp_weight: f64,
    comp_lambda: f64,
) -> Result<LocalModelCvReport> {
    let comp_cfg = CompBracketConfig {
        w_comp: comp_weight,
        lambda: comp_lambda,
        ..CompBracketConfig::default()
    };
    evaluate_local_model_cv_with_full_config(
        league_dir,
        ex_per_div,
        pdb,
        overrides,
        gbdt_cfg,
        hybrid_alpha_max,
        comp_cfg,
    )
}

/// Like [`evaluate_local_model_cv_with_comp_config`], with a complete [`CompBracketConfig`]
/// (recency mode, smooth `tanh` dominance scale, and density-gated bracket clamping) for
/// controlled A/B sweeps on decontaminated, observation-time-rate-corrected, time-causal CV.
#[allow(clippy::too_many_arguments)]
pub fn evaluate_local_model_cv_with_full_config(
    league_dir: &Path,
    ex_per_div: f64,
    pdb: &Poe2Db,
    overrides: &ModelOverridesFile,
    gbdt_cfg: GbdtConfig,
    hybrid_alpha_max: f64,
    comp_cfg: CompBracketConfig,
) -> Result<LocalModelCvReport> {
    let t0 = Instant::now();
    let epd = effective_epd(ex_per_div);
    let now_s = now_epoch_secs();
    let sources = load_market_sources(league_dir, None, epd, pdb, now_s);
    let neutral_overrides = ModelOverridesFile::default();

    // -----------------------------------------------------------------------
    // (A) Chronological 70/30 time-split per slot (zero test leakage!)
    // (C) Fresh clearing comps slice (`<= 24h` known unsold age) on the SAME newest 30% test split
    // -----------------------------------------------------------------------
    struct SplitSlotData {
        slot_key: String,
        train_n: usize,
        train_median_ex: f64,
        test: Vec<MarketExampleWithMeta>,
    }

    let mut time_split_model = LocalFactorModel::new(&sources.detected_league);
    let mut split_slots: Vec<SplitSlotData> = Vec::new();

    // First split every slot chronologically 70/30 so the ask-staleness slope is estimated
    // STRICTLY from the oldest-70% training folds (zero test leakage!).
    let mut raw_splits: Vec<(String, Vec<MarketExampleWithMeta>, Vec<MarketExampleWithMeta>)> =
        Vec::new();
    for (slot_key, raw_examples) in &sources.non_ange_by_slot {
        let mut valid: Vec<MarketExampleWithMeta> = raw_examples
            .iter()
            .filter(|em| {
                let ex = &em.example;
                ex.price_ex.is_finite()
                    && ex.price_ex > 0.0
                    && ex.sample_weight.is_finite()
                    && ex.sample_weight > 0.0
                    && !ex.features.is_empty()
            })
            .cloned()
            .collect();
        if valid.len() < 10 {
            continue;
        }
        valid.sort_by(|a, b| cmp_chronological_example(&a.example, &b.example));
        let split_idx = (valid.len() * 70) / 100;
        if split_idx < 6 || valid.len() - split_idx < 3 {
            continue;
        }
        let test: Vec<MarketExampleWithMeta> = valid.split_off(split_idx);
        raw_splits.push((slot_key.clone(), valid, test));
    }

    let split_beta_stale = estimate_within_query_staleness_slope(
        raw_splits
            .iter()
            .flat_map(|(_, train, _)| train.iter())
            .map(|em| {
                (
                    em.example.price_ex,
                    em.meta.unsold_age_hours,
                    em.meta.query_group.as_str(),
                )
            }),
    );

    // Record empirical staleness slope as market telemetry without double-deflating training prices
    // (`fit_slot_from_examples` 7-day recency decay + `AdaptiveDrift` Comp-Bracketing already
    // downweight stale listings; extra price deflation degraded both VW-Clearing-MAE and WF >=5d).
    time_split_model.ask_staleness_slope = split_beta_stale;
    for (slot_key, train_meta, test) in raw_splits {
        let train: Vec<SlotTrainingExample> = train_meta
            .into_iter()
            .map(|em| em.example)
            .collect();
        let train_median_ex = median_price_ex(&train);
        if train_median_ex <= 0.0 {
            continue;
        }
        if time_split_model.fit_slot_from_examples_with_gbdt_config(
            &neutral_overrides,
            &slot_key,
            &train,
            now_s,
            gbdt_cfg,
        ) == 0
        {
            continue;
        }
        split_slots.push(SplitSlotData {
            slot_key,
            train_n: train.len(),
            train_median_ex,
            test,
        });
    }

    let mut time_split_overall_acc = ScoreboardAccumulator::default();
    let mut time_split_slots: Vec<SlotCvMetrics> = Vec::with_capacity(split_slots.len());
    let mut fresh_time_split_overall_acc = ScoreboardAccumulator::default();
    let mut fresh_time_split_slots: Vec<SlotCvMetrics> = Vec::with_capacity(split_slots.len());
    let mut fresh_test_skipped_stale_or_unknown = 0usize;
    let mut clearing_combined_acc = ScoreboardAccumulator::default();

    for s in &split_slots {
        let has_gbdt = time_split_model
            .slots
            .get(&s.slot_key)
            .and_then(|sm| sm.gbdt.as_ref())
            .is_some_and(|g| g.train_samples >= GBDT_MIN_SAMPLES && !g.trees.is_empty());
        let mut slot_acc = ScoreboardAccumulator::default();
        let mut fresh_slot_acc = ScoreboardAccumulator::default();
        let mut fresh_slot_n = 0usize;

        for em in &s.test {
            let ex = &em.example;
            let test_cap = if ex.timestamp_s > 0 {
                Some(ex.timestamp_s)
            } else {
                None
            };
            let add_pred = time_split_model.predict_from_features_with_mode(
                overrides,
                &s.slot_key,
                &ex.base_type,
                "",
                &ex.features,
                epd,
                PredictBlendMode::AdditiveOnly,
            );
            let gbdt_pred = time_split_model.predict_from_features_with_mode(
                overrides,
                &s.slot_key,
                &ex.base_type,
                "",
                &ex.features,
                epd,
                PredictBlendMode::GbdtOnly,
            );
            let comp_pred = time_split_model.predict_from_features_with_mode(
                overrides,
                &s.slot_key,
                &ex.base_type,
                "",
                &ex.features,
                epd,
                PredictBlendMode::CompBracketOnly {
                    alpha_max: hybrid_alpha_max,
                    comp_cfg,
                    max_observed_ts: test_cap,
                },
            );
            let hyb_pred = time_split_model.predict_from_features_with_mode(
                overrides,
                &s.slot_key,
                &ex.base_type,
                "",
                &ex.features,
                epd,
                PredictBlendMode::Hybrid {
                    alpha_max: hybrid_alpha_max,
                    comp_cfg,
                    max_observed_ts: test_cap,
                },
            );
            slot_acc.push(
                ex.price_ex,
                s.train_median_ex,
                add_pred.price_ex,
                gbdt_pred.price_ex,
                comp_pred.price_ex,
                hyb_pred.price_ex,
                epd,
            );
            time_split_overall_acc.push(
                ex.price_ex,
                s.train_median_ex,
                add_pred.price_ex,
                gbdt_pred.price_ex,
                comp_pred.price_ex,
                hyb_pred.price_ex,
                epd,
            );

            let is_fresh_clearing = em.meta.has_known_unsold_age
                && em.meta.unsold_age_hours.is_finite()
                && em.meta.unsold_age_hours >= 0.0
                && em.meta.unsold_age_hours <= FRESH_CLEARING_MAX_AGE_HOURS;
            if is_fresh_clearing {
                fresh_slot_acc.push(
                    ex.price_ex,
                    s.train_median_ex,
                    add_pred.price_ex,
                    gbdt_pred.price_ex,
                    comp_pred.price_ex,
                    hyb_pred.price_ex,
                    epd,
                );
                fresh_time_split_overall_acc.push(
                    ex.price_ex,
                    s.train_median_ex,
                    add_pred.price_ex,
                    gbdt_pred.price_ex,
                    comp_pred.price_ex,
                    hyb_pred.price_ex,
                    epd,
                );
                clearing_combined_acc.push(
                    ex.price_ex,
                    s.train_median_ex,
                    add_pred.price_ex,
                    gbdt_pred.price_ex,
                    comp_pred.price_ex,
                    hyb_pred.price_ex,
                    epd,
                );
                fresh_slot_n += 1;
            } else {
                fresh_test_skipped_stale_or_unknown += 1;
            }
        }

        time_split_slots.push(SlotCvMetrics {
            slot_key: s.slot_key.clone(),
            train_samples: s.train_n,
            test_samples: s.test.len(),
            has_gbdt,
            variants: slot_acc.finish(),
        });
        if fresh_slot_n > 0 {
            fresh_time_split_slots.push(SlotCvMetrics {
                slot_key: s.slot_key.clone(),
                train_samples: s.train_n,
                test_samples: fresh_slot_n,
                has_gbdt,
                variants: fresh_slot_acc.finish(),
            });
        }
    }

    // -----------------------------------------------------------------------
    // Decontaminate the market training/comp pool against Held-Out Ange sales
    // (Hard Invariant #3): strictly exclude ANY listing matching:
    //  1) any Held-Out Ange sale's `id` (`listing_id` or `item_id`), OR
    //  2) any Held-Out Ange sale's exact non-empty Rare `(item_name, base_type)`, OR
    //  3) `>= 75%` exact mod-key+roll Jaccard overlap with a Held-Out Ange sale in the same slot.
    // -----------------------------------------------------------------------
    let mut ange_ids: HashSet<String> = HashSet::new();
    let mut ange_name_base: HashSet<(String, String)> = HashSet::new();
    let mut ange_fps_by_slot: HashMap<String, Vec<HashSet<(String, i64)>>> = HashMap::new();
    for ae in &sources.ange_sales {
        let sid = ae.sale_id.trim().to_ascii_lowercase();
        if !sid.is_empty() {
            ange_ids.insert(sid);
        }
        let nm = ae.item_name.trim().to_ascii_lowercase();
        let bt = ae.example.base_type.trim().to_ascii_lowercase();
        if !nm.is_empty() && !bt.is_empty() && !ae.rarity.eq_ignore_ascii_case("Magic") {
            ange_name_base.insert((nm, bt));
        }
        let fp = mod_roll_fingerprint(&ae.example.features);
        if fp.len() >= 2 {
            ange_fps_by_slot.entry(ae.slot_key.clone()).or_default().push(fp);
        }
    }

    let mut purged_ange_overlap_rows = 0usize;
    let mut decontam_by_slot: BTreeMap<String, Vec<MarketExampleWithMeta>> = BTreeMap::new();
    for (slot_key, raw_examples) in &sources.non_ange_by_slot {
        let slot_ange_fps = ange_fps_by_slot.get(slot_key);
        let mut kept: Vec<MarketExampleWithMeta> = Vec::with_capacity(raw_examples.len());
        for em in raw_examples {
            let lid_low = em.meta.listing_id.trim().to_ascii_lowercase();
            let iid_low = em.meta.item_id.trim().to_ascii_lowercase();
            let id_hit = (!lid_low.is_empty() && ange_ids.contains(&lid_low))
                || (!iid_low.is_empty() && ange_ids.contains(&iid_low));
            let nm_low = em.meta.item_name.trim().to_ascii_lowercase();
            let bt_low = em.example.base_type.trim().to_ascii_lowercase();
            let nb_hit = !nm_low.is_empty()
                && !bt_low.is_empty()
                && ange_name_base.contains(&(nm_low, bt_low));
            let fp_hit = if id_hit || nb_hit {
                false
            } else if let Some(fps) = slot_ange_fps {
                let l_fp = mod_roll_fingerprint(&em.example.features);
                l_fp.len() >= 2
                    && fps
                        .iter()
                        .any(|a_fp| mod_fingerprint_jaccard(&l_fp, a_fp) >= 0.75 - 1e-12)
            } else {
                false
            };
            if id_hit || nb_hit || fp_hit {
                purged_ange_overlap_rows += 1;
                continue;
            }
            kept.push(em.clone());
        }
        if !kept.is_empty() {
            kept.sort_by(|a, b| cmp_chronological_example(&a.example, &b.example));
            decontam_by_slot.insert(slot_key.clone(), kept);
        }
    }

    // -----------------------------------------------------------------------
    // (B) Standard Decontaminated Held-Out Ange Confirmed Sales (ZERO Ange in train!)
    // -----------------------------------------------------------------------
    let mut ange_train_model = LocalFactorModel::new(&sources.detected_league);
    let mut train_count_by_slot: BTreeMap<String, usize> = BTreeMap::new();
    let mut train_median_by_slot: BTreeMap<String, f64> = BTreeMap::new();

    let full_beta_stale = estimate_within_query_staleness_slope(
        decontam_by_slot
            .values()
            .flat_map(|v| v.iter())
            .map(|em| {
                (
                    em.example.price_ex,
                    em.meta.unsold_age_hours,
                    em.meta.query_group.as_str(),
                )
            }),
    );

    ange_train_model.ask_staleness_slope = full_beta_stale;
    for (slot_key, raw_examples) in &decontam_by_slot {
        let examples: Vec<SlotTrainingExample> = raw_examples
            .iter()
            .map(|em| em.example.clone())
            .collect();
        let med = median_price_ex(&examples);
        if med > 0.0
            && ange_train_model.fit_slot_from_examples_with_gbdt_config(
                &neutral_overrides,
                slot_key,
                &examples,
                now_s,
                gbdt_cfg,
            ) > 0
        {
            train_count_by_slot.insert(slot_key.clone(), examples.len());
            train_median_by_slot.insert(slot_key.clone(), med);
        }
    }

    let mut ange_overall_acc = ScoreboardAccumulator::default();
    let mut ange_5d_acc = HighValueAccumulator::default();
    let mut ange_slot_accs: BTreeMap<String, (usize, bool, ScoreboardAccumulator)> =
        BTreeMap::new();
    let mut ange_residuals: Vec<AngeCvResidual> = Vec::new();
    let mut ange_evaluated = 0usize;
    let mut ange_skipped_unmodeled = 0usize;

    for ae in &sources.ange_sales {
        let eff_slot = if ange_train_model.slots.contains_key(&ae.slot_key) {
            ae.slot_key.as_str()
        } else if let Some(peer) = ange_train_model.find_category_peer_slot(&ae.slot_key) {
            peer
        } else {
            ange_skipped_unmodeled += 1;
            continue;
        };
        let Some(&med_ex) = train_median_by_slot.get(eff_slot) else {
            ange_skipped_unmodeled += 1;
            continue;
        };

        let add_pred = ange_train_model.predict_from_features_with_mode(
            overrides,
            &ae.slot_key,
            &ae.example.base_type,
            "",
            &ae.example.features,
            epd,
            PredictBlendMode::AdditiveOnly,
        );
        let gbdt_pred = ange_train_model.predict_from_features_with_mode(
            overrides,
            &ae.slot_key,
            &ae.example.base_type,
            "",
            &ae.example.features,
            epd,
            PredictBlendMode::GbdtOnly,
        );
        let comp_pred = ange_train_model.predict_from_features_with_mode(
            overrides,
            &ae.slot_key,
            &ae.example.base_type,
            "",
            &ae.example.features,
            epd,
            PredictBlendMode::CompBracketOnly {
                alpha_max: hybrid_alpha_max,
                comp_cfg,
                max_observed_ts: None,
            },
        );
        let hyb_pred = ange_train_model.predict_from_features_with_mode(
            overrides,
            &ae.slot_key,
            &ae.example.base_type,
            "",
            &ae.example.features,
            epd,
            PredictBlendMode::Hybrid {
                alpha_max: hybrid_alpha_max,
                comp_cfg,
                max_observed_ts: None,
            },
        );
        if hyb_pred.price_ex <= 0.0 || !hyb_pred.price_ex.is_finite() {
            ange_skipped_unmodeled += 1;
            continue;
        }

        let actual_ex = ae.example.price_ex;
        ange_overall_acc.push(
            actual_ex,
            med_ex,
            add_pred.price_ex,
            gbdt_pred.price_ex,
            comp_pred.price_ex,
            hyb_pred.price_ex,
            epd,
        );
        ange_5d_acc.push(
            hyb_pred.price_ex,
            actual_ex,
            ae.price_div,
            HIGH_VALUE_HEADLINE_MIN_DIV,
        );
        clearing_combined_acc.push(
            actual_ex,
            med_ex,
            add_pred.price_ex,
            gbdt_pred.price_ex,
            comp_pred.price_ex,
            hyb_pred.price_ex,
            epd,
        );
        let train_n = train_count_by_slot.get(eff_slot).copied().unwrap_or(0);
        let has_gbdt = eff_slot == ae.slot_key
            && ange_train_model
                .slots
                .get(eff_slot)
                .and_then(|sm| sm.gbdt.as_ref())
                .is_some_and(|g| g.train_samples >= GBDT_MIN_SAMPLES && !g.trees.is_empty());
        ange_slot_accs
            .entry(ae.slot_key.clone())
            .or_insert_with(|| (train_n, has_gbdt, ScoreboardAccumulator::default()))
            .2
            .push(
                actual_ex,
                med_ex,
                add_pred.price_ex,
                gbdt_pred.price_ex,
                comp_pred.price_ex,
                hyb_pred.price_ex,
                epd,
            );

        let hyb_abs_log_err = (hyb_pred.price_ex.ln() - actual_ex.ln()).abs();
        let hyb_ape_pct = ((hyb_pred.price_ex - actual_ex).abs() / actual_ex) * 100.0;
        ange_residuals.push(AngeCvResidual {
            time_utc: ae.time_utc.clone(),
            slot_key: ae.slot_key.clone(),
            rarity: ae.rarity.clone(),
            item_name: ae.item_name.clone(),
            base_type: ae.example.base_type.clone(),
            actual_div: round_4dp(ae.price_div),
            slot_median_div: round_4dp(med_ex / epd),
            additive_div: round_4dp(add_pred.price_ex / epd),
            gbdt_div: round_4dp(gbdt_pred.price_ex / epd),
            hybrid_div: round_4dp(hyb_pred.price_ex / epd),
            hybrid_abs_log_err: round_4dp(hyb_abs_log_err),
            hybrid_ape_pct: (hyb_ape_pct * 10.0).round() * 0.1,
        });
        ange_evaluated += 1;
    }

    // -----------------------------------------------------------------------
    // (B-WF) Strict Time-Causal Walk-Forward Held-Out Ange:
    // Every sale at timestamp `t` is predicted by a slot model trained AND bracketed STRICTLY
    // on decontaminated market comps with `observed_epoch_s <= t` (0% future leakage!).
    // -----------------------------------------------------------------------
    let mut wf_ange_order: Vec<usize> = (0..sources.ange_sales.len()).collect();
    wf_ange_order.sort_by(|&a, &b| {
        let sa = &sources.ange_sales[a];
        let sb = &sources.ange_sales[b];
        sa.example
            .timestamp_s
            .cmp(&sb.example.timestamp_s)
            .then_with(|| sa.slot_key.cmp(&sb.slot_key))
            .then_with(|| sa.item_name.cmp(&sb.item_name))
    });

    let mut wf_slot_cache: HashMap<String, (usize, LocalFactorModel, f64)> = HashMap::new();
    let mut ange_wf_overall_acc = ScoreboardAccumulator::default();
    let mut ange_wf_5d_acc = HighValueAccumulator::default();
    let mut ange_wf_evaluated = 0usize;
    let mut ange_wf_skipped_insufficient_history = 0usize;

    for idx in wf_ange_order {
        let ae = &sources.ange_sales[idx];
        let sale_ts = ae.example.timestamp_s;
        if sale_ts == 0 {
            ange_wf_skipped_insufficient_history += 1;
            continue;
        }
        let Some(slot_rows) = decontam_by_slot.get(&ae.slot_key) else {
            ange_wf_skipped_insufficient_history += 1;
            continue;
        };
        let prefix_len = slot_rows.partition_point(|em| em.example.timestamp_s <= sale_ts);
        if prefix_len < 6 {
            ange_wf_skipped_insufficient_history += 1;
            continue;
        }

        let need_fit = wf_slot_cache
            .get(&ae.slot_key)
            .is_none_or(|(cached_len, _, _)| *cached_len != prefix_len);
        if need_fit {
            let wf_beta_stale = estimate_within_query_staleness_slope(
                decontam_by_slot.values().flat_map(|rows| {
                    let k = rows.partition_point(|em| em.example.timestamp_s <= sale_ts);
                    rows[..k].iter().map(|em| {
                        (
                            em.example.price_ex,
                            em.meta.unsold_age_hours,
                            em.meta.query_group.as_str(),
                        )
                    })
                }),
            );
            let train: Vec<SlotTrainingExample> = slot_rows[..prefix_len]
                .iter()
                .map(|em| em.example.clone())
                .collect();
            let med = median_price_ex(&train);
            let mut wf_model = LocalFactorModel::new(&sources.detected_league);
            wf_model.ask_staleness_slope = wf_beta_stale;
            let fitted = if med > 0.0 {
                wf_model.fit_slot_from_examples_with_gbdt_config(
                    &neutral_overrides,
                    &ae.slot_key,
                    &train,
                    sale_ts,
                    gbdt_cfg,
                )
            } else {
                0
            };
            if fitted > 0 {
                wf_slot_cache.insert(ae.slot_key.clone(), (prefix_len, wf_model, med));
            } else {
                ange_wf_skipped_insufficient_history += 1;
                continue;
            }
        }

        let Some((_, wf_model, wf_med_ex)) = wf_slot_cache.get(&ae.slot_key) else {
            ange_wf_skipped_insufficient_history += 1;
            continue;
        };
        let add_pred = wf_model.predict_from_features_with_mode(
            overrides,
            &ae.slot_key,
            &ae.example.base_type,
            "",
            &ae.example.features,
            epd,
            PredictBlendMode::AdditiveOnly,
        );
        let gbdt_pred = wf_model.predict_from_features_with_mode(
            overrides,
            &ae.slot_key,
            &ae.example.base_type,
            "",
            &ae.example.features,
            epd,
            PredictBlendMode::GbdtOnly,
        );
        let comp_pred = wf_model.predict_from_features_with_mode(
            overrides,
            &ae.slot_key,
            &ae.example.base_type,
            "",
            &ae.example.features,
            epd,
            PredictBlendMode::CompBracketOnly {
                alpha_max: hybrid_alpha_max,
                comp_cfg,
                max_observed_ts: Some(sale_ts),
            },
        );
        let hyb_pred = wf_model.predict_from_features_with_mode(
            overrides,
            &ae.slot_key,
            &ae.example.base_type,
            "",
            &ae.example.features,
            epd,
            PredictBlendMode::Hybrid {
                alpha_max: hybrid_alpha_max,
                comp_cfg,
                max_observed_ts: Some(sale_ts),
            },
        );
        if hyb_pred.price_ex <= 0.0 || !hyb_pred.price_ex.is_finite() {
            ange_wf_skipped_insufficient_history += 1;
            continue;
        }
        let actual_ex = ae.example.price_ex;
        ange_wf_overall_acc.push(
            actual_ex,
            *wf_med_ex,
            add_pred.price_ex,
            gbdt_pred.price_ex,
            comp_pred.price_ex,
            hyb_pred.price_ex,
            epd,
        );
        ange_wf_5d_acc.push(
            hyb_pred.price_ex,
            actual_ex,
            ae.price_div,
            HIGH_VALUE_HEADLINE_MIN_DIV,
        );
        ange_wf_evaluated += 1;
    }

    let ange_by_slot: Vec<SlotCvMetrics> = ange_slot_accs
        .into_iter()
        .map(|(slot_key, (train_samples, has_gbdt, acc))| {
            let variants = acc.finish();
            let test_samples = variants.hybrid.samples;
            SlotCvMetrics {
                slot_key,
                train_samples,
                test_samples,
                has_gbdt,
                variants,
            }
        })
        .collect();

    ange_residuals.sort_by(|a, b| {
        b.hybrid_abs_log_err
            .total_cmp(&a.hybrid_abs_log_err)
            .then_with(|| b.actual_div.total_cmp(&a.actual_div))
            .then_with(|| a.base_type.cmp(&b.base_type))
    });
    ange_residuals.truncate(25);

    let time_split_overall = time_split_overall_acc.finish();
    let ange_overall = ange_overall_acc.finish();
    let ange_wf_overall = ange_wf_overall_acc.finish();
    let fresh_time_split_overall = fresh_time_split_overall_acc.finish();
    let clearing_combined_overall = clearing_combined_acc.finish();
    let ange_5d_headline = ange_5d_acc.finish(HIGH_VALUE_HEADLINE_MIN_DIV);
    let ange_wf_5d_headline = ange_wf_5d_acc.finish(HIGH_VALUE_HEADLINE_MIN_DIV);

    let vw_clearing_mae = if ange_wf_overall.hybrid.samples > 0
        && fresh_time_split_overall.hybrid.samples > 0
    {
        round_4dp(
            0.60 * ange_wf_overall.hybrid.vw_mae_log
                + 0.40 * fresh_time_split_overall.hybrid.vw_mae_log,
        )
    } else if ange_wf_overall.hybrid.samples > 0 {
        ange_wf_overall.hybrid.vw_mae_log
    } else if fresh_time_split_overall.hybrid.samples > 0 {
        fresh_time_split_overall.hybrid.vw_mae_log
    } else {
        ange_overall.hybrid.vw_mae_log
    };

    Ok(LocalModelCvReport {
        league: sources.detected_league,
        ex_per_div: round_4dp(epd),
        elapsed_ms: t0.elapsed().as_millis() as u64,
        live_surface_rows: sources.live_surface_rows,
        live_comps_rows: sources.live_comps_rows,
        purged_own_account_rows: sources.purged_own_account_rows,
        purged_ange_overlap_rows,
        rate_snapshots_loaded: sources.rate_snapshots_loaded,
        time_split_slots,
        time_split_overall,
        ange_evaluated,
        ange_skipped_unmodeled,
        ange_overall,
        ange_by_slot,
        ange_worst_residuals: ange_residuals,
        ange_wf_evaluated,
        ange_wf_skipped_insufficient_history,
        ange_wf_overall,
        ange_5d_headline,
        ange_wf_5d_headline,
        vw_clearing_mae,
        fresh_time_split_slots,
        fresh_time_split_overall,
        fresh_test_skipped_stale_or_unknown,
        clearing_combined_overall,
    })
}

/// Seed `local_factor_model.json` cleanly with **zero API/network calls** from all local
/// ground-truth market sources:
/// 1. `live_surface_*.json` (all 21+ PoE2 slots' live Trade2 market listings)
/// 2. `ange_sales.json` (real completed sales at `2.5×` sample weight)
/// 3. `live_comps_ingested.jsonl` (individual Trade2 comparables + grouped query medians)
/// 4. `craft_history.jsonl` (records backed by `>= 4` live Trade2 comps)
/// 5. `poe2price_cache.json` (optional supplement if present — never required!)
///
/// Never touches `model_overrides.json`.
pub fn seed_local_model_from_caches(
    league_dir: &Path,
    league: &str,
    ex_per_div: f64,
    pdb: &Poe2Db,
) -> Result<LocalModelSeedSummary> {
    let epd = effective_epd(ex_per_div);
    let now_s = now_epoch_secs();
    let overrides = load_model_overrides(league_dir);
    let mut model = LocalFactorModel::new(league);
    let sources = load_market_sources(league_dir, Some(league), epd, pdb, now_s);
    let poe2price_seeded = 0usize;
    let live_surface_seeded = sources.live_surface_rows;
    let mut live_comps_seeded = sources.live_comps_rows;
    let full_beta_stale = estimate_within_query_staleness_slope(
        sources
            .non_ange_by_slot
            .values()
            .flat_map(|v| v.iter())
            .map(|em| {
                (
                    em.example.price_ex,
                    em.meta.unsold_age_hours,
                    em.meta.query_group.as_str(),
                )
            }),
    );
    model.ask_staleness_slope = full_beta_stale;
    let mut examples_by_slot: BTreeMap<String, Vec<SlotTrainingExample>> = sources
        .non_ange_by_slot
        .into_iter()
        .map(|(sk, vec_em)| {
            let exs = vec_em.into_iter().map(|em| em.example).collect();
            (sk, exs)
        })
        .collect();

    // Merge confirmed Rare Ange sales (weighted 2.5x — cleared ground truth) into training sets.
    let mut ange_sales_seeded = 0usize;
    for ae in sources.ange_sales {
        if ae.rarity.eq_ignore_ascii_case("Magic") {
            continue;
        }
        examples_by_slot
            .entry(ae.slot_key)
            .or_default()
            .push(ae.example);
        ange_sales_seeded += 1;
    }

    // 5. Fit every slot with >= 6 ground-truth market examples via native joint regularized spline
    //    regression against neutral empty overrides so `local_factor_model.json` stays a clean,
    //    orthogonal base model and `model_overrides.json` composes predictably on top at inference.
    let neutral_overrides = ModelOverridesFile::default();
    let mut natively_fitted_slots: HashSet<String> = HashSet::new();
    for (slot_key, examples) in &examples_by_slot {
        if model.fit_slot_from_examples(&neutral_overrides, slot_key, examples, now_s) > 0
            && examples.len() >= 8
        {
            natively_fitted_slots.insert(slot_key.clone());
        }
        if examples.len() >= GBDT_MIN_SAMPLES
            && let Some(slot) = model.slots.get_mut(slot_key)
        {
            let archs =
                discover_slot_archetypes_with_slot_model(slot_key, examples, epd, pdb, Some(slot));
            slot.archetypes = archs;
        }
    }

    // 6. For sparse slots (< 8 ground-truth examples), refine prior curves with craft_history &
    //    grouped live-comp medians so low-volume slots still benefit from live comps.
    for (sk, bt, raw_text, parsed, fair_ex, comps_n, ts) in sources.sparse_hist_items {
        if natively_fitted_slots.contains(&sk) {
            continue;
        }
        let _ = model.observe_live_comps(
            &overrides,
            &sk,
            &bt,
            &raw_text,
            &parsed,
            fair_ex,
            PriceReliability::Moderate,
            comps_n,
            ts,
        );
    }

    // 7. Refine sparse slots with grouped live_comps_ingested query medians (>= 4 valid listings)
    for (_qh, mut group) in sources.grouped_ingested {
        if group.len() < 4 {
            continue;
        }
        group.sort_by(|a, b| a.0.total_cmp(&b.0));
        let n = group.len();
        let q25 = group[n / 4].0;
        let med = group[n / 2].0;
        let fair_ex = 0.60 * q25 + 0.40 * med;
        let (_, ts, ref rep) = group[n / 2];
        if let Some((synth_text, parsed)) = parsed_item_from_trade2_json(&rep.item, &rep.slot_key)
            && !natively_fitted_slots.contains(&parsed.slot_key)
            && model.observe_live_comps(
                &overrides,
                &parsed.slot_key,
                &parsed.base_type,
                &synth_text,
                &parsed,
                fair_ex,
                PriceReliability::Moderate,
                n,
                ts,
            )
        {
            live_comps_seeded += 1;
        }
    }

    save_local_factor_model_atomic(league_dir, &model)?;

    Ok(LocalModelSeedSummary {
        poe2price_seeded,
        live_comps_seeded,
        live_surface_seeded,
        ange_sales_seeded,
        slots_learned: model.slots.len(),
        mod_curves: model.total_mod_curves(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::paths::{ANGE_SALES_FILENAME, LIVE_COMPS_INGESTED_FILENAME};
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::Instant;

    static TMP_SEQ: AtomicU64 = AtomicU64::new(0);

    struct TestDir(PathBuf);
    impl TestDir {
        fn new(label: &str) -> Self {
            let n = TMP_SEQ.fetch_add(1, Ordering::Relaxed);
            let p = std::env::temp_dir().join(format!(
                "poe2-local-model-{label}-{}-{n}",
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

    const SAMPLE_FOCUS_TEXT: &str = "\
Item Class: Foci
Rarity: Rare
Rapture Emblem
Sacred Focus
--------
Quality: +20% (augmented)
Energy Shield: 326 (augmented)
--------
Item Level: 82
--------
+1 to Level of all Minion Skills (desecrated)
+27% to Chaos Resistance
+36% to Cold Resistance
96% increased Energy Shield
";

    fn sample_focus_parsed() -> ParsedItem {
        let pdb = Poe2Db::default();
        parse_poe2_item(SAMPLE_FOCUS_TEXT, &pdb).expect("parse sample focus")
    }

    #[test]
    fn normalize_mod_key_and_roll_handles_es_spirit_minion_crit_skills_quality_and_ranges() {
        assert_eq!(
            normalize_mod_key_and_roll("+45 to Spirit"),
            ("+# to Spirit".to_string(), 45.0)
        );
        assert_eq!(
            normalize_mod_key_and_roll("Energy Shield: 326 (augmented)"),
            ("Energy Shield: #".to_string(), 326.0)
        );
        assert_eq!(
            normalize_mod_key_and_roll("Minions have 56% increased Critical Hit Chance"),
            (
                "Minions have #% increased Critical Hit Chance".to_string(),
                56.0
            )
        );
        assert_eq!(
            normalize_mod_key_and_roll("+4 to Level of all Minion Skills (desecrated)"),
            ("+# to Level of all Minion Skills".to_string(), 4.0)
        );
        assert_eq!(
            normalize_mod_key_and_roll("Quality (Minion Modifiers): +34% (augmented)"),
            ("Quality (Minion Modifiers): +#%".to_string(), 34.0)
        );
        assert_eq!(
            normalize_mod_key_and_roll("Adds 14 to 28 Physical Damage to Attacks"),
            ("Adds # to # Physical Damage to Attacks".to_string(), 21.0)
        );
        assert_eq!(
            normalize_mod_key_and_roll("+45(43-46) to Spirit — Unscalable Value"),
            ("+# to Spirit".to_string(), 45.0)
        );
    }

    #[test]
    fn online_poe2price_learning_converges_fast_respects_48h_decay_and_grows_confidence() {
        let parsed = sample_focus_parsed();
        let overrides = ModelOverridesFile::default();
        let mut model = LocalFactorModel::new("Conquerors of Wraeclast");

        // True synthetic factor model: base = 20 ex, +1 Minion = 6.0x, +27% Chaos = 2.0x,
        // +36% Cold = 1.2x, 96% ES = 1.25x, ES 326 = 1.15x, Quality 20 = 1.0x
        // Product = 20 * 6 * 2 * 1.2 * 1.25 * 1.15 = 414.0 ex
        let make_est = |price_ex: f64, minion_f: f64| Poe2PriceEstimate {
            price_ex,
            price_div: price_ex / 250.0,
            confidence: 80,
            mod_factors: vec![
                Poe2PriceModFactor {
                    factor: minion_f,
                    text: "+1 to Level of all Minion Skills".into(),
                },
                Poe2PriceModFactor {
                    factor: 2.0,
                    text: "+27% to Chaos Resistance".into(),
                },
                Poe2PriceModFactor {
                    factor: 1.2,
                    text: "+36% to Cold Resistance".into(),
                },
                Poe2PriceModFactor {
                    factor: 1.25,
                    text: "96% increased Energy Shield".into(),
                },
                Poe2PriceModFactor {
                    factor: 1.15,
                    text: "Energy Shield: 326".into(),
                },
                Poe2PriceModFactor {
                    factor: 1.0,
                    text: "Quality: +20%".into(),
                },
            ],
            ..Default::default()
        };

        let t0 = 1_750_000_000u64;
        // 1 observation -> confidence must stay <= 40 (base_samples < 3, curve total_samples < 2)
        model.observe_poe2price("Focus", "Sacred Focus", &make_est(414.0, 6.0), t0);
        let p1 = model.predict_item_local(
            &overrides,
            "Focus",
            "Sacred Focus",
            SAMPLE_FOCUS_TEXT,
            &parsed,
            250.0,
        );
        assert!(p1.confidence <= 40, "1 obs must have low conf, got {}", p1.confidence);

        // Feed 6 more consistent observations -> confidence rises >= 75 and prediction converges
        for i in 1..=6u64 {
            model.observe_poe2price("Focus", "Sacred Focus", &make_est(414.0, 6.0), t0 + i * 60);
        }
        let start = Instant::now();
        let p_learned = model.predict_item_local(
            &overrides,
            "Focus",
            "Sacred Focus",
            SAMPLE_FOCUS_TEXT,
            &parsed,
            250.0,
        );
        let elapsed_us = start.elapsed().as_micros();
        assert!(
            elapsed_us < 10_000,
            "predict_item_local must run in sub-millisecond (got {elapsed_us}us)"
        );
        assert!(
            p_learned.confidence >= LOCAL_MODEL_HIGH_CONF_THRESHOLD,
            "expected high confidence >= 75, got {}",
            p_learned.confidence
        );
        assert!(
            (p_learned.price_ex - 414.0).abs() < 15.0,
            "expected price_ex ~414.0, got {}",
            p_learned.price_ex
        );
        assert!(p_learned.unseen_mods.is_empty());

        // Test 48h time-decay: after 4 * 48h (192h), old weight decays by (0.5)^4 = 1/16,
        // so new regime observations at double the minion multiplier shift the curve rapidly.
        let t_later = t0 + (4 * 172_800);
        for i in 0..3u64 {
            model.observe_poe2price("Focus", "Sacred Focus", &make_est(828.0, 12.0), t_later + i * 60);
        }
        let p_decayed = model.predict_item_local(
            &overrides,
            "Focus",
            "Sacred Focus",
            SAMPLE_FOCUS_TEXT,
            &parsed,
            250.0,
        );
        assert!(
            p_decayed.price_ex > 600.0,
            "48h decay should let new regime shift prediction cleanly toward 828 ex, got {}",
            p_decayed.price_ex
        );
    }

    #[test]
    fn observe_live_comps_shifts_toward_ground_truth_without_modifying_overrides() {
        let dir = TestDir::new("live-comps-shift");
        let parsed = sample_focus_parsed();
        let mut overrides = ModelOverridesFile::default();
        overrides
            .mod_mult_overrides
            .entry("Focus".into())
            .or_default()
            .insert("+# to Level of all Minion Skills".into(), 6.0);
        save_model_overrides_atomic(&dir.0, &overrides).unwrap();
        let raw_ov_before = fs::read_to_string(model_overrides_path(&dir.0)).unwrap();

        let mut model = LocalFactorModel::new("Conquerors of Wraeclast");
        let t0 = 1_750_000_000u64;
        let est = Poe2PriceEstimate {
            price_ex: 400.0,
            price_div: 1.6,
            confidence: 80,
            mod_factors: vec![
                Poe2PriceModFactor {
                    factor: 6.0,
                    text: "+1 to Level of all Minion Skills".into(),
                },
                Poe2PriceModFactor {
                    factor: 2.0,
                    text: "+27% to Chaos Resistance".into(),
                },
                Poe2PriceModFactor {
                    factor: 1.2,
                    text: "+36% to Cold Resistance".into(),
                },
                Poe2PriceModFactor {
                    factor: 1.2,
                    text: "96% increased Energy Shield".into(),
                },
                Poe2PriceModFactor {
                    factor: 1.1,
                    text: "Energy Shield: 326".into(),
                },
            ],
            ..Default::default()
        };
        for i in 0..5u64 {
            model.observe_poe2price("Focus", "Sacred Focus", &est, t0 + i * 30);
        }

        let before = model.predict_item_local(
            &overrides,
            "Focus",
            "Sacred Focus",
            SAMPLE_FOCUS_TEXT,
            &parsed,
            250.0,
        );

        // Low reliability or <4 comps must be ignored
        assert!(!model.observe_live_comps(
            &overrides,
            "Focus",
            "Sacred Focus",
            SAMPLE_FOCUS_TEXT,
            &parsed,
            1200.0,
            PriceReliability::High,
            3,
            t0 + 500
        ));
        assert!(!model.observe_live_comps(
            &overrides,
            "Focus",
            "Sacred Focus",
            SAMPLE_FOCUS_TEXT,
            &parsed,
            1200.0,
            PriceReliability::Low,
            10,
            t0 + 500
        ));

        // 4 rounds of high-reliability live comps at 1000 ex must pull prediction strongly upward
        for i in 0..4u64 {
            assert!(model.observe_live_comps(
                &overrides,
                "Focus",
                "Sacred Focus",
                SAMPLE_FOCUS_TEXT,
                &parsed,
                1000.0,
                PriceReliability::High,
                8,
                t0 + 600 + i * 60
            ));
        }
        save_local_factor_model_atomic(&dir.0, &model).unwrap();

        let after = model.predict_item_local(
            &overrides,
            "Focus",
            "Sacred Focus",
            SAMPLE_FOCUS_TEXT,
            &parsed,
            250.0,
        );
        assert!(
            after.price_ex > before.price_ex * 1.35 && after.price_ex <= 1050.0,
            "expected live comps to shift prediction from {} toward 1000, got {}",
            before.price_ex,
            after.price_ex
        );
        assert_eq!(model.total_live_comp_obs, 4);

        // INVARIANT: model_overrides.json is byte-for-byte untouched!
        let raw_ov_after = fs::read_to_string(model_overrides_path(&dir.0)).unwrap();
        assert_eq!(raw_ov_before, raw_ov_after);
    }

    #[test]
    fn model_overrides_take_precedence_and_survive_online_updates() {
        let parsed = sample_focus_parsed();
        let mut model = LocalFactorModel::new("Conquerors of Wraeclast");
        let t0 = 1_750_000_000u64;
        let est = Poe2PriceEstimate {
            price_ex: 200.0,
            price_div: 0.8,
            confidence: 80,
            mod_factors: vec![
                Poe2PriceModFactor {
                    factor: 2.0,
                    text: "+1 to Level of all Minion Skills".into(),
                },
                Poe2PriceModFactor {
                    factor: 1.5,
                    text: "+27% to Chaos Resistance".into(),
                },
                Poe2PriceModFactor {
                    factor: 1.1,
                    text: "+36% to Cold Resistance".into(),
                },
                Poe2PriceModFactor {
                    factor: 1.1,
                    text: "96% increased Energy Shield".into(),
                },
                Poe2PriceModFactor {
                    factor: 1.0,
                    text: "Energy Shield: 326".into(),
                },
            ],
            ..Default::default()
        };
        for i in 0..5u64 {
            model.observe_poe2price("Focus", "Sacred Focus", &est, t0 + i * 30);
        }

        let baseline = model.predict_item_local(
            &ModelOverridesFile::default(),
            "Focus",
            "Sacred Focus",
            SAMPLE_FOCUS_TEXT,
            &parsed,
            250.0,
        );

        let mut ov = ModelOverridesFile::default();
        ov.slot_base_mult
            .entry("Focus".into())
            .or_default()
            .insert("Sacred Focus".into(), 2.0);
        ov.mod_mult_overrides
            .entry("Focus".into())
            .or_default()
            .insert("+# to Level of all Minion Skills".into(), 6.0); // 3x the learned 2.0x
        ov.synergy_rules.push(SynergyOverride {
            slot: "Focus".into(),
            required_mods: vec!["minion skills".into(), "chaos resistance".into()],
            base_type_contains: Some("Sacred".into()),
            multiplier: 1.5,
            note: "Sacred Minion+Chaos synergy".into(),
            ..Default::default()
        });

        let overridden = model.predict_item_local(
            &ov,
            "Focus",
            "Sacred Focus",
            SAMPLE_FOCUS_TEXT,
            &parsed,
            250.0,
        );
        // Expected ratio: 2.0 (base) * 3.0 (mod 6/2) * 1.5 (synergy) = 9.0x
        let ratio = overridden.price_ex / baseline.price_ex;
        assert!(
            (ratio - 9.0).abs() < 0.25,
            "expected ~9.0x combined override ratio, got {ratio:.3} ({} vs {})",
            overridden.price_ex,
            baseline.price_ex
        );

        // Further poe2price & live-comp updates leave overrides completely intact
        model.observe_poe2price("Focus", "Sacred Focus", &est, t0 + 500);
        model.observe_live_comps(
            &ov,
            "Focus",
            "Sacred Focus",
            SAMPLE_FOCUS_TEXT,
            &parsed,
            900.0,
            PriceReliability::High,
            10,
            t0 + 600,
        );
        assert_eq!(ov.mod_mult_overrides["Focus"]["+# to Level of all Minion Skills"], 6.0);
        assert_eq!(ov.slot_base_mult["Focus"]["Sacred Focus"], 2.0);
        assert_eq!(ov.synergy_rules.len(), 1);
    }

    #[test]
    fn seed_local_model_from_caches_ingests_history_and_surface_zero_poe2price() {
        let dir = TestDir::new("seed-caches");
        let league = "Conquerors of Wraeclast";

        // Populate live_surface_focus.json with 6 Focus entries + 1 craft_history.jsonl live-comp entry
        let surface = serde_json::json!({
            "schema_version": 1,
            "league": league,
            "slot_key": "Focus",
            "fetched_at_epoch_s": now_epoch_secs(),
            "listings": [
                { "base_type": "Sacred Focus", "proj_es": 260.0, "price_div": 0.5, "corrupted": false },
                { "base_type": "Sacred Focus", "proj_es": 280.0, "price_div": 0.6, "corrupted": false },
                { "base_type": "Sacred Focus", "proj_es": 320.0, "minion_skills": 1, "price_div": 3.0, "corrupted": false },
                { "base_type": "Sacred Focus", "proj_es": 350.0, "minion_skills": 1, "chaos_res": 25.0, "price_div": 6.0, "corrupted": false },
                { "base_type": "Sacred Focus", "proj_es": 380.0, "minion_skills": 1, "chaos_res": 26.0, "price_div": 8.0, "corrupted": false },
                { "base_type": "Sacred Focus", "proj_es": 410.0, "minion_skills": 1, "chaos_res": 27.0, "price_div": 10.0, "corrupted": false }
            ]
        });
        fs::write(
            dir.0.join("live_surface_focus.json"),
            serde_json::to_vec_pretty(&surface).unwrap(),
        )
        .unwrap();

        // Populate craft_history.jsonl with 1 record with >= 4 live comps
        let hist = CraftHistoryRecord {
            schema_version: 2,
            timestamp_utc: "2026-12-26T20:00:00Z".into(),
            league: league.into(),
            hash: "cafebabe00000001".into(),
            item_name: "Rapture Emblem".into(),
            base_type: "Sacred Focus".into(),
            slot_key: "Focus".into(),
            rarity: "Rare".into(),
            sell_div: 2.4,
            live_comps_count: 6,
            live_comps_median_div: Some(2.5),
            raw_text: SAMPLE_FOCUS_TEXT.into(),
            ..Default::default()
        };
        fs::write(
            craft_history_path(&dir.0),
            format!("{}\n", serde_json::to_string(&hist).unwrap()),
        )
        .unwrap();

        let pdb = Poe2Db::default();
        let summary = seed_local_model_from_caches(&dir.0, league, 250.0, &pdb).unwrap();
        assert_eq!(summary.poe2price_seeded, 0);
        assert_eq!(summary.live_surface_seeded, 6);
        assert_eq!(summary.live_comps_seeded, 1);
        assert_eq!(summary.slots_learned, 1);
        assert!(summary.mod_curves >= 2);
        assert!(local_factor_model_path(&dir.0).is_file());
    }

    #[test]
    fn semicolon_dedup_loo_scaling_and_zero_curve_live_comp_guard() {
        // 1. Semicolon duplicate vs additive hybrid normalization
        assert_eq!(
            normalize_poe2price_factor_text("+44 to Spirit; +44 to Spirit"),
            ("+# to Spirit".to_string(), 44.0)
        );
        assert_eq!(
            normalize_poe2price_factor_text("39% increased Energy Shield; 91% increased Energy Shield"),
            ("#% increased Energy Shield".to_string(), 130.0)
        );

        // 2. LOO double-counting normalization (e.g. prod=26,000x on a 264 ex item) must keep
        //    base_ex sane (>= 2 ex) and reproduce the item price accurately instead of exploding.
        let mut model = LocalFactorModel::new("Conquerors of Wraeclast");
        let t0 = 1_750_000_000u64;
        let boots_est = Poe2PriceEstimate {
            price_ex: 263.9,
            price_div: 0.71,
            confidence: 80,
            mod_factors: vec![
                Poe2PriceModFactor {
                    factor: 74.21,
                    text: "+25% to Chaos Resistance".into(),
                },
                Poe2PriceModFactor {
                    factor: 17.28,
                    text: "30% increased Movement Speed".into(),
                },
                Poe2PriceModFactor {
                    factor: 7.33,
                    text: "+137 to maximum Life".into(),
                },
                Poe2PriceModFactor {
                    factor: 3.13,
                    text: "Armour: 268".into(),
                },
                Poe2PriceModFactor {
                    factor: 0.89,
                    text: "+256 to Stun Threshold".into(),
                },
            ],
            ..Default::default()
        };
        for i in 0..4u64 {
            model.observe_poe2price("Boots (STR)", "Vaal Greaves", &boots_est, t0 + i * 60);
        }
        let slot = &model.slots["Boots (STR)"];
        let base_ex = slot.base_ex_by_type["Vaal Greaves"].value;
        assert!(
            (2.0..=20.0).contains(&base_ex),
            "LOO normalization must prevent base_ex collapse, got {base_ex}"
        );
        let boots_feats = vec![
            ("+#% to Chaos Resistance".to_string(), 25.0),
            ("#% increased Movement Speed".to_string(), 30.0),
            ("+# to maximum Life".to_string(), 137.0),
            ("Armour: #".to_string(), 268.0),
            ("+# to Stun Threshold".to_string(), 256.0),
        ];
        let pred = model.predict_from_features(
            &ModelOverridesFile::default(),
            "Boots (STR)",
            "Vaal Greaves",
            "",
            &boots_feats,
            250.0,
        );
        assert!(
            (pred.price_ex - 263.9).abs() < 40.0,
            "normalized LOO prediction must match ~264 ex, got {}",
            pred.price_ex
        );

        // 3. Zero-curve slot must ignore live comps (preventing 50d crafted items from poisoning base_ex)
        let parsed = sample_focus_parsed();
        assert!(!model.observe_live_comps(
            &ModelOverridesFile::default(),
            "Body Armour (INT)",
            "Vile Robe",
            SAMPLE_FOCUS_TEXT,
            &parsed,
            12_500.0,
            PriceReliability::High,
            10,
            t0 + 500
        ));
        assert!(!model.slots.contains_key("Body Armour (INT)"));
    }

    #[test]
    fn fit_slot_from_examples_trains_body_armour_and_predicts_without_poe2price() {
        let now_s = now_epoch_secs();
        let mut model = LocalFactorModel::new("Conquerors of Wraeclast");
        let ov = ModelOverridesFile::default();

        // Synthetic ground-truth Trade2 + Ange observations for Body Armour (INT)
        let mut examples = Vec::new();
        for es in [450.0, 500.0, 520.0, 550.0] {
            examples.push(SlotTrainingExample {
                base_type: "Vile Robe".into(),
                price_ex: 600.0, // ~2d
                features: vec![
                    ("Energy Shield: #".into(), es),
                    ("Rune Sockets: #".into(), 2.0),
                ],
                sample_weight: 1.0,
                timestamp_s: now_s,
            });
        }
        for es in [900.0, 920.0, 950.0] {
            examples.push(SlotTrainingExample {
                base_type: "Vile Robe".into(),
                price_ex: 1_500.0, // ~5d
                features: vec![
                    ("Energy Shield: #".into(), es),
                    ("Rune Sockets: #".into(), 2.0),
                ],
                sample_weight: 1.0,
                timestamp_s: now_s,
            });
        }
        for (es, chaos, price_div) in [
            (1050.0, 25.0, 55.0),
            (1065.0, 26.0, 75.0),
            (1090.0, 23.0, 68.0),
            (1100.0, 25.0, 95.0),
        ] {
            examples.push(SlotTrainingExample {
                base_type: "Vile Robe".into(),
                price_ex: price_div * 300.0,
                features: vec![
                    ("Energy Shield: #".into(), es),
                    ("Rune Sockets: #".into(), 3.0),
                    ("+#% to Chaos Resistance".into(), chaos),
                    ("+# to Intelligence".into(), 28.0),
                ],
                sample_weight: 2.5,
                timestamp_s: now_s,
            });
        }

        let knots = model.fit_slot_from_examples(&ov, "Body Armour (INT)", &examples, now_s);
        assert!(knots >= 4, "expected learned curves, got {knots}");
        assert!(model.slots.contains_key("Body Armour (INT)"));

        let low_pred = model.predict_from_features(
            &ov,
            "Body Armour (INT)",
            "Vile Robe",
            "",
            &[
                ("Energy Shield: #".into(), 500.0),
                ("Rune Sockets: #".into(), 2.0),
            ],
            300.0,
        );
        let high_pred = model.predict_from_features(
            &ov,
            "Body Armour (INT)",
            "Vile Robe",
            "",
            &[
                ("Energy Shield: #".into(), 1050.0),
                ("Rune Sockets: #".into(), 3.0),
                ("+#% to Chaos Resistance".into(), 26.0),
                ("+# to Intelligence".into(), 27.0),
            ],
            300.0,
        );
        assert!(
            high_pred.price_div > low_pred.price_div * 5.0,
            "1050 ES 3S Chaos+Int Vile Robe ({:.2}d) must price far above 500 ES junk ({:.2}d)",
            high_pred.price_div,
            low_pred.price_div
        );
        assert!(
            high_pred.confidence >= 40,
            "bootstrapped Body Armour confidence should be calibrated >= 40, got {}",
            high_pred.confidence
        );
    }

    #[test]
    fn seed_local_model_from_caches_ingests_live_surface_and_ange_sales_without_poe2price() {
        let dir = std::env::temp_dir().join(format!(
            "poe2-local-seed-native-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();

        let surface_json = serde_json::json!({
            "schema_version": 1,
            "league": "Conquerors of Wraeclast",
            "slot_key": "Body Armour (INT)",
            "fetched_at_epoch_s": now_epoch_secs(),
            "listings": [
                { "base_type": "Vile Robe", "sockets": 2, "proj_es": 550.0, "price_div": 1.0, "corrupted": false },
                { "base_type": "Vile Robe", "sockets": 2, "proj_es": 600.0, "price_div": 1.5, "corrupted": false },
                { "base_type": "Vile Robe", "sockets": 2, "proj_es": 900.0, "price_div": 3.0, "corrupted": false },
                { "base_type": "Vile Robe", "sockets": 3, "proj_es": 1050.0, "price_div": 32.0, "chaos_res": 24.0, "corrupted": false },
                { "base_type": "Vile Robe", "sockets": 3, "proj_es": 1080.0, "price_div": 45.0, "chaos_res": 25.0, "int_attr": 28.0, "corrupted": false },
                { "base_type": "Vile Robe", "sockets": 3, "proj_es": 1100.0, "price_div": 60.0, "chaos_res": 26.0, "int_attr": 30.0, "corrupted": false }
            ]
        });
        fs::write(
            dir.join("live_surface_body_armour_int.json"),
            serde_json::to_string(&surface_json).unwrap(),
        )
        .unwrap();

        let ange_json = serde_json::json!({
            "schema_version": 1,
            "fetched_at_utc": "2026-12-27T00:00:00Z",
            "fetched_at_epoch_s": now_epoch_secs(),
            "league": "Conquerors of Wraeclast",
            "chaos_per_div": 25.0,
            "ex_per_div": 300.0,
            "sales": [
                {
                    "id": "s1",
                    "time_utc": "2026-12-26T12:00:00Z",
                    "item_name": "Dire Wrap",
                    "base_type": "Vile Robe",
                    "slot_label": "Body Armour",
                    "ilvl": 81,
                    "price_amount": 130.0,
                    "price_currency": "divine",
                    "price_label": "130d",
                    "price_div": 130.0,
                    "mods": ["+59 to Spirit", "+25% to Chaos Resistance", "+30 to Intelligence"]
                }
            ]
        });
        fs::write(
            dir.join("ange_sales.json"),
            serde_json::to_string(&ange_json).unwrap(),
        )
        .unwrap();

        let pdb = Poe2Db::default();
        let summary = seed_local_model_from_caches(&dir, "Conquerors of Wraeclast", 300.0, &pdb)
            .expect("seed from live_surface + ange_sales");
        assert_eq!(summary.poe2price_seeded, 0);
        assert_eq!(summary.live_surface_seeded, 6);
        assert_eq!(summary.ange_sales_seeded, 1);
        assert!(summary.slots_learned >= 1);
        assert!(summary.mod_curves >= 3);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn fit_slot_prevents_double_exp_on_dead_mods_and_evaluates_numeric_synergy_thresholds() {
        let now_s = now_epoch_secs();
        let mut model = LocalFactorModel::new("Conquerors of Wraeclast");
        let ov = ModelOverridesFile::default();

        // 10 items at ~5d with a neutral dead mod ("+# to Stun Threshold") vs 6 items at ~50d with Spirit
        let mut examples = Vec::new();
        for i in 0..10 {
            let mut feats = vec![("Energy Shield: #".into(), 600.0)];
            if i % 2 == 0 {
                feats.push(("+# to Stun Threshold".into(), 250.0));
            }
            examples.push(SlotTrainingExample {
                base_type: "Vile Robe".into(),
                price_ex: 1_500.0,
                features: feats,
                sample_weight: 1.0,
                timestamp_s: now_s,
            });
        }
        for _ in 0..6 {
            examples.push(SlotTrainingExample {
                base_type: "Vile Robe".into(),
                price_ex: 15_000.0,
                features: vec![
                    ("Energy Shield: #".into(), 900.0),
                    ("+# to Spirit".into(), 58.0),
                ],
                sample_weight: 1.0,
                timestamp_s: now_s,
            });
        }
        model.fit_slot_from_examples(&ov, "Body Armour (INT)", &examples, now_s);

        // Regression guard against exp(exp(lw)): dead Stun Threshold must stay ~1.0x (NOT ~2.72x!)
        let stun_mult = model
            .lookup_learned_mod_mult(&ov, "Body Armour (INT)", "+# to Stun Threshold", 250.0)
            .unwrap_or(1.0);
        assert!(
            (0.70..=1.35).contains(&stun_mult),
            "dead filler mod must stay near 1.0x (never exp(1)=2.72x!), got {stun_mult:.3}"
        );

        // Numeric min_features synergy threshold test
        let mut ov_syn = ModelOverridesFile::default();
        let mut mins = BTreeMap::new();
        mins.insert("Energy Shield: #".to_string(), 850.0);
        mins.insert("+# to Spirit".to_string(), 50.0);
        ov_syn.synergy_rules.push(SynergyOverride {
            slot: "Body Armour (INT)".into(),
            min_features: mins,
            multiplier: 2.0,
            note: "High ES + High Spirit cliff".into(),
            ..Default::default()
        });

        let below = model.predict_from_features(
            &ov_syn,
            "Body Armour (INT)",
            "Vile Robe",
            "",
            &[
                ("Energy Shield: #".into(), 600.0),
                ("+# to Spirit".into(), 58.0),
            ],
            300.0,
        );
        let base_below = model.predict_from_features(
            &ov,
            "Body Armour (INT)",
            "Vile Robe",
            "",
            &[
                ("Energy Shield: #".into(), 600.0),
                ("+# to Spirit".into(), 58.0),
            ],
            300.0,
        );
        assert!(
            (below.price_div - base_below.price_div).abs() < 0.05,
            "synergy must NOT trigger below min_features threshold"
        );

        let above = model.predict_from_features(
            &ov_syn,
            "Body Armour (INT)",
            "Vile Robe",
            "",
            &[
                ("Energy Shield: #".into(), 900.0),
                ("+# to Spirit".into(), 58.0),
            ],
            300.0,
        );
        let base_above = model.predict_from_features(
            &ov,
            "Body Armour (INT)",
            "Vile Robe",
            "",
            &[
                ("Energy Shield: #".into(), 900.0),
                ("+# to Spirit".into(), 58.0),
            ],
            300.0,
        );
        assert!(
            ((above.price_div / base_above.price_div) - 2.0).abs() < 0.05,
            "synergy must apply 2.0x when all min_features meet threshold"
        );
    }

    #[test]
    fn extract_model_features_emits_weapon_dps_unified_spell_skills_and_rarity() {
        let pdb = Poe2Db::default();
        let wand_text = "\
Item Class: Wands
Rarity: Rare
Blight Spire
Attuned Wand
--------
Item Level: 82
--------
+5 to Level of all Physical Spell Skills
26% increased Cast Speed
17% more Spell Damage";
        let wand_parsed = parse_poe2_item(wand_text, &pdb).expect("parse wand");
        let wand_feats = extract_model_features(wand_text, &wand_parsed);
        assert!(
            wand_feats
                .iter()
                .any(|(k, v)| k == "+# to Level of all Spell Skills" && (*v - 5.0).abs() < 1e-6),
            "Wand specific spell skill mod must also emit unified Spell Skills feature: {wand_feats:?}"
        );

        let xbow_text = "\
Item Class: Crossbows
Rarity: Rare
Doom Repeater
Siege Crossbow
--------
Physical Damage: 200-400 (augmented)
Elemental Damage: 50-150 (augmented)
Attacks per Second: 2.00 (augmented)
--------
Item Level: 82
--------
+5 to Level of all Projectile Skills";
        let xbow_parsed = parse_poe2_item(xbow_text, &pdb).expect("parse crossbow");
        let xbow_feats = extract_model_features(xbow_text, &xbow_parsed);
        assert!(
            xbow_feats
                .iter()
                .any(|(k, v)| k == "Weapon DPS: #" && (*v - 800.0).abs() < 1.0),
            "Weapon clipboard must emit Weapon DPS: # header feature: {xbow_feats:?}"
        );

        let magic_text = "\
Item Class: Rings
Rarity: Magic
Amethyst Ring of the Bear
--------
Item Level: 82
--------
+11% to Chaos Resistance (implicit)
--------
+15 to Strength";
        let magic_parsed = parse_poe2_item(magic_text, &pdb).expect("parse magic ring");
        let magic_feats = extract_model_features(magic_text, &magic_parsed);
        assert!(
            magic_feats
                .iter()
                .any(|(k, v)| k == "Item Rarity: Magic" && (*v - 1.0).abs() < 1e-6),
            "Magic item must emit Item Rarity: Magic feature: {magic_feats:?}"
        );

        // Live surface DPS token parser parity
        assert_eq!(parse_live_surface_dps_token("454 DPS (326 pDPS)"), Some(454.0));
        assert_eq!(parse_live_surface_dps_token("610 DPS"), Some(610.0));
        assert_eq!(parse_live_surface_dps_token("i82"), None);
        // Non-English text straight after the number must not split a character (used to panic).
        assert_eq!(parse_live_surface_dps_token("12 aéé text"), None);
        assert_eq!(parse_live_surface_dps_token("12–€"), None);
        assert_eq!(parse_live_surface_dps_token("5 d€"), None);

        // Sceptre header Spirit: <N> parity (never double-counted with explicit +Spirit)
        let sceptre_text = "\
Item Class: Sceptres
Rarity: Rare
Blight Rod
Rattling Sceptre
--------
Spirit: 163 (augmented)
--------
Item Level: 82
--------
+4 to Level of all Minion Skills
63% increased Spirit";
        let sceptre_parsed = parse_poe2_item(sceptre_text, &pdb).expect("parse sceptre");
        let sceptre_feats = extract_model_features(sceptre_text, &sceptre_parsed);
        assert!(
            sceptre_feats
                .iter()
                .any(|(k, v)| k == "+# to Spirit" && (*v - 163.0).abs() < 1e-6),
            "Sceptre header Spirit: 163 must emit +163 to Spirit feature: {sceptre_feats:?}"
        );
        assert!(
            !sceptre_feats.iter().any(|(k, _)| k == "#% increased Spirit"),
            "Sceptre header Spirit already includes local %Spirit (no double-count): {sceptre_feats:?}"
        );
    }

    #[test]
    fn surface_feature_isolation_trade2_slot_resolution_ange_unique_skip_and_base_eb() {
        // 1. Non-ES slots must NEVER emit fake ES; attack weapons emit Weapon DPS; truncated keys dropped;
        //    Breach Ring keeps 40% Max Quality parity; Gloves (STR/INT) recovers AR token.
        let ring_row = serde_json::json!({
            "base_type": "Breach Ring",
            "proj_es": 188.0,
            "has_max_quality_20": true,
            "int_attr": 16.0,
            "more_spell_dmg": 209.0,
            "key_stats": "i80 · Minions deal 26% increased Damage · Minions have 10% increased Attack and Cas..."
        });
        let rf = extract_features_from_live_surface_row(&ring_row, "Ring");
        assert!(!rf.iter().any(|(k, _)| k.contains("Energy Shield")), "Ring leaked ES: {rf:?}");
        assert!(!rf.iter().any(|(k, _)| k.contains("more Spell Damage")), "Ring leaked minion_score: {rf:?}");
        assert!(!rf.iter().any(|(k, _)| k.contains("Intelligence")), "Ring leaked max-attr as INT: {rf:?}");
        assert!(!rf.iter().any(|(k, _)| k.contains("...")), "Truncated key leaked: {rf:?}");
        assert!(rf.iter().any(|(k, v)| k == "+#% to Maximum Quality" && (*v - 40.0).abs() < 1e-6), "Breach Ring Q60 parity: {rf:?}");

        let shield_row = serde_json::json!({
            "base_type": "Vaal Tower Shield",
            "proj_es": 941.0,
            "listed_es": 862.0,
            "listed_ar": 862.0,
            "armour_to_ele": 43.0
        });
        let sf = extract_features_from_live_surface_row(&shield_row, "Tower Shield");
        assert!(!sf.iter().any(|(k, _)| k.contains("Energy Shield")), "Tower Shield leaked ES: {sf:?}");
        assert!(sf.iter().any(|(k, v)| k == "Armour: #" && (*v - 862.0).abs() < 1e-6));
        assert!(sf.iter().any(|(k, v)| k == "+#% of Armour also applies to Elemental Damage" && (*v - 43.0).abs() < 1e-6));

        let qs_row = serde_json::json!({
            "base_type": "Dreaming Quarterstaff",
            "proj_es": 648.0,
            "listed_es": 648.0
        });
        let qf = extract_features_from_live_surface_row(&qs_row, "Quarterstaff");
        assert!(!qf.iter().any(|(k, _)| k.contains("Energy Shield")), "Quarterstaff leaked ES: {qf:?}");
        assert!(qf.iter().any(|(k, v)| k == "Weapon DPS: #" && (*v - 648.0).abs() < 1e-6));

        let si_gloves_row = serde_json::json!({
            "base_type": "Adherent Cuffs",
            "proj_es": 120.0,
            "listed_es": 90.0,
            "key_stats": "90 ES · 306 AR · i81 · +30% to Fire Resistance"
        });
        let sif = extract_features_from_live_surface_row(&si_gloves_row, "Gloves (STR/INT)");
        assert!(sif.iter().any(|(k, v)| k == "Energy Shield: #" && (*v - 120.0).abs() < 1e-6));
        assert!(sif.iter().any(|(k, v)| k == "Armour: #" && (*v - 306.0).abs() < 1e-6));

        // 2. Trade2 JSON resolves true slot key instead of trusting polluted query slot metadata.
        let mis_item = serde_json::json!({
            "baseType": "Dreaming Quarterstaff",
            "frameType": 2,
            "ilvl": 82,
            "explicitMods": ["+3 to Level of all Attack Skills"]
        });
        let (_, parsed_qs) = parsed_item_from_trade2_json(&mis_item, "Two-Hand Sword").expect("parse");
        assert_eq!(parsed_qs.slot_key, "Quarterstaff");

        let magic_ring = serde_json::json!({
            "baseType": "Amethyst Ring",
            "frameType": 1,
            "ilvl": 80,
            "explicitMods": ["+20 to Strength"]
        });
        let (_, parsed_m) = parsed_item_from_trade2_json(&magic_ring, "Ring").expect("parse");
        assert_eq!(parsed_m.rarity, "Magic");

        // 3. Unique Ange sales must be skipped during offline seeding.
        let dir = TestDir::new("ange-unique-skip");
        let ange = serde_json::json!({
            "schema_version": 1,
            "fetched_at_utc": "2026-12-27T00:00:00Z",
            "fetched_at_epoch_s": now_epoch_secs(),
            "league": "Conquerors of Wraeclast",
            "chaos_per_div": 25.0,
            "ex_per_div": 350.0,
            "sales": [
                {
                    "id": "u1", "time_utc": "2026-12-27T00:00:00Z",
                    "item_name": "Ventor's Gamble", "base_type": "Gold Ring",
                    "slot_label": "Ring", "ilvl": 80, "rarity": "Unique",
                    "price_amount": 1.0, "price_currency": "chaos", "price_label": "1c", "price_div": 0.04,
                    "mods": ["+9 to Spirit", "25% increased Rarity of Items found"]
                },
                {
                    "id": "r1", "time_utc": "2026-12-27T00:00:00Z",
                    "item_name": "Pain Grasp", "base_type": "Amethyst Ring",
                    "slot_label": "Ring", "ilvl": 81, "rarity": "Rare",
                    "price_amount": 40.0, "price_currency": "divine", "price_label": "40d", "price_div": 40.0,
                    "mods": ["Minions deal 33% increased Damage"]
                }
            ]
        });
        fs::write(dir.0.join("ange_sales.json"), serde_json::to_string(&ange).unwrap()).unwrap();
        let summary = seed_local_model_from_caches(&dir.0, "Conquerors of Wraeclast", 350.0, &Poe2Db::default()).unwrap();
        assert_eq!(summary.ange_sales_seeded, 1, "Unique Ange sale must be excluded");

        // 4. Small-sample high-price base type (e.g. 3 chase Wands) must shrink toward __default__
        //    so modifier curves absorb the +5 Spell Skills premium instead of base_ex.
        let now_s = now_epoch_secs();
        let mut model = LocalFactorModel::new("Conquerors of Wraeclast");
        let mut exs = Vec::new();
        for _ in 0..12 {
            exs.push(SlotTrainingExample {
                base_type: "Attuned Wand".into(),
                price_ex: 10.0,
                features: vec![("+# to Level of all Spell Skills".into(), 4.0)],
                sample_weight: 1.0,
                timestamp_s: now_s,
            });
        }
        for _ in 0..3 {
            exs.push(SlotTrainingExample {
                base_type: "Frigid Wand".into(),
                price_ex: 10_000.0,
                features: vec![("+# to Level of all Spell Skills".into(), 5.0)],
                sample_weight: 1.0,
                timestamp_s: now_s,
            });
        }
        model.fit_slot_from_examples(&ModelOverridesFile::default(), "Wand", &exs, now_s);
        let wand_slot = &model.slots["Wand"];
        let frigid = wand_slot.base_ex_by_type["Frigid Wand"].value;
        assert!(frigid < 500.0, "Small-sample chase base intercept must stay shrunk, got {frigid}");
    }

    #[test]
    fn pava_isotonic_regression_prevents_inversions_and_negative_positive_mod_penalties() {
        let now_s = now_epoch_secs();
        let mut model = LocalFactorModel::new("Conquerors of Wraeclast");
        let ov = ModelOverridesFile::default();

        // Simulate confounded Boots dataset where every boot has MS (25/30/35) and high-ES 30%
        // boots briefly appear cheaper than some 25% boots. Isotonic non-negative regression MUST
        // guarantee 1.0 <= mult(25%) <= mult(30%) <= mult(35%) and mult(35%) > 1.5x.
        let mut examples = Vec::new();
        for _ in 0..8 {
            examples.push(SlotTrainingExample {
                base_type: "Sekhema Sandals".into(),
                price_ex: 300.0,
                features: vec![("#% increased Movement Speed".into(), 25.0)],
                sample_weight: 1.0,
                timestamp_s: now_s,
            });
            examples.push(SlotTrainingExample {
                base_type: "Sekhema Sandals".into(),
                price_ex: 260.0,
                features: vec![("#% increased Movement Speed".into(), 30.0)],
                sample_weight: 1.0,
                timestamp_s: now_s,
            });
            examples.push(SlotTrainingExample {
                base_type: "Sekhema Sandals".into(),
                price_ex: 3_000.0,
                features: vec![("#% increased Movement Speed".into(), 35.0)],
                sample_weight: 1.0,
                timestamp_s: now_s,
            });
        }
        assert!(model.fit_slot_from_examples(&ov, "Boots (INT)", &examples, now_s) > 0);
        let m25 = model.lookup_learned_mod_mult(&ov, "Boots (INT)", "#% increased Movement Speed", 25.0).unwrap();
        let m30 = model.lookup_learned_mod_mult(&ov, "Boots (INT)", "#% increased Movement Speed", 30.0).unwrap();
        let m35 = model.lookup_learned_mod_mult(&ov, "Boots (INT)", "#% increased Movement Speed", 35.0).unwrap();
        assert!(m25 >= 1.0 - 1e-6, "m25 must be >= 1.0, got {m25}");
        assert!(m30 >= m25 - 1e-6, "m30 ({m30}) must be >= m25 ({m25})");
        assert!(m35 >= m30 - 1e-6, "m35 ({m35}) must be >= m30 ({m30})");
        assert!(m35 > 1.5, "35% MS chase boot roll must carry strong lift > 1.5x, got {m35}");
    }

    #[test]
    fn catalyst_quality_unification_weapon_redundancy_surface_guards_and_bow_peer_fallback() {
        let pdb = Poe2Db::default();
        // 1. Catalyzed Ring unifies `Quality (Minion Modifiers): +60%` -> `Quality: +#%`.
        let ring = "\
Item Class: Rings
Rarity: Rare
Test Band
Breach Ring
--------
Quality (Minion Modifiers): +60% (augmented)
--------
Item Level: 82
--------
Minions deal 32% increased Damage";
        let rp = parse_poe2_item(ring, &pdb).expect("parse ring");
        let rf = extract_model_features(ring, &rp);
        assert!(
            rf.iter().any(|(k, v)| k == "Quality: +#%" && (*v - 60.0).abs() < 1e-6),
            "Catalyzed quality must unify to Quality: +#%, got {rf:?}"
        );

        // 2. Tower Shield recovers Armour from proj_es when listed_ar is absent; Sceptre drops
        //    duplicate atk_speed; Ring drops bogus minion_skills.
        let ts_row = serde_json::json!({
            "base_type": "Vaal Tower Shield",
            "proj_es": 1464.0,
            "listed_es": 1464.0
        });
        let tsf = extract_features_from_live_surface_row(&ts_row, "Tower Shield");
        assert!(tsf.iter().any(|(k, v)| k == "Armour: #" && (*v - 1464.0).abs() < 1e-6), "got {tsf:?}");

        let scep_row = serde_json::json!({
            "base_type": "Rattling Sceptre",
            "atk_speed": 20.0,
            "ally_speed": 20.0
        });
        let scf = extract_features_from_live_surface_row(&scep_row, "Sceptre");
        assert!(!scf.iter().any(|(k, _)| k == "#% increased Attack Speed"), "got {scf:?}");
        assert!(scf.iter().any(|(k, _)| k == "Allies in your Presence have #% increased Attack and Cast Speed"));

        let ring_row = serde_json::json!({
            "base_type": "Unset Ring",
            "minion_skills": 1,
            "rarity": 18.0
        });
        let rsf = extract_features_from_live_surface_row(&ring_row, "Ring");
        assert!(!rsf.iter().any(|(k, _)| k == "+# to Level of all Minion Skills"), "got {rsf:?}");

        // 3. Unseeded Bow slot degrades cleanly to Crossbow peer with honest low confidence <= 35.
        let now_s = now_epoch_secs();
        let mut model = LocalFactorModel::new("Test");
        let ov = ModelOverridesFile::default();
        let xbow_exs: Vec<_> = (0..12)
            .map(|i| SlotTrainingExample {
                base_type: "Siege Crossbow".into(),
                price_ex: 100.0 + f64::from(i) * 400.0,
                features: vec![
                    ("Weapon DPS: #".into(), 300.0 + f64::from(i) * 50.0),
                    ("+# to Level of all Projectile Skills".into(), if i >= 6 { 4.0 } else { 2.0 }),
                ],
                sample_weight: 1.0,
                timestamp_s: now_s,
            })
            .collect();
        assert!(model.fit_slot_from_examples(&ov, "Crossbow", &xbow_exs, now_s) > 0);
        let bow_pred = model.predict_from_features(
            &ov,
            "Bow",
            "Gemini Bow",
            "",
            &[
                ("Weapon DPS: #".into(), 750.0),
                ("+# to Level of all Projectile Skills".into(), 4.0),
            ],
            300.0,
        );
        assert!(bow_pred.price_div > 0.5, "Unseeded Bow should price via peer Crossbow, got {}", bow_pred.price_div);
        assert!(bow_pred.confidence <= 35, "Peer fallback confidence must be capped <= 35, got {}", bow_pred.confidence);

        // 4. Tiny divine-only sample (6 chase Bows at 20-300d, zero floor listings) must be
        //    rejected by `fit_slot_from_examples` so it never writes a 6,000+ ex blank base!
        let tiny_divine_bows: Vec<_> = (0..6)
            .map(|i| SlotTrainingExample {
                base_type: "Gemini Bow".into(),
                price_ex: 6_000.0 + f64::from(i) * 2_000.0,
                features: vec![("Weapon DPS: #".into(), 700.0 + f64::from(i) * 25.0)],
                sample_weight: 1.0,
                timestamp_s: now_s,
            })
            .collect();
        assert_eq!(
            model.fit_slot_from_examples(&ov, "Bow", &tiny_divine_bows, now_s),
            0,
            "6 divine-only high-price Bows must NOT poison Bow default_base"
        );
        assert!(!model.slots.contains_key("Bow"));
    }

    #[test]
    fn astrids_creativity_reduces_effective_rune_sockets_feature() {
        let pdb = poe2_craft_solver::Poe2Db::empty();
        let plain_2s = "\
Item Class: Gloves
Rarity: Rare
Test Grip
Vaal Gloves
--------
Energy Shield: 260 (augmented)
--------
Sockets: S S
--------
Item Level: 82
--------
95% increased Energy Shield
";
        let astrid_2s = "\
Item Class: Gloves
Rarity: Rare
Test Grip
Vaal Gloves
--------
Energy Shield: 260 (augmented)
--------
Sockets: S S
--------
Item Level: 82
--------
Can have 1 additional Crafted Modifier (rune)
--------
95% increased Energy Shield
";
        let p_plain = poe2_craft_solver::parse_poe2_item(plain_2s, &pdb).expect("parse plain");
        let p_astrid = poe2_craft_solver::parse_poe2_item(astrid_2s, &pdb).expect("parse astrid");
        let f_plain = extract_model_features(plain_2s, &p_plain);
        let f_astrid = extract_model_features(astrid_2s, &p_astrid);

        assert!(
            f_plain.iter().any(|(k, v)| k == "Rune Sockets: #" && (*v - 2.0).abs() < 1e-6),
            "plain 2S gloves must carry Rune Sockets: # = 2.0, got {f_plain:?}"
        );
        assert!(
            !f_astrid.iter().any(|(k, _)| k == "Rune Sockets: #"),
            "2S gloves with Astrid's Creativity only have 1 effective augment socket (not exceptional): {f_astrid:?}"
        );
        assert!(
            !f_astrid
                .iter()
                .any(|(k, _)| k.to_ascii_lowercase().contains("additional crafted modifier")),
            "Astrid's rune text must not be emitted as an unseen standalone feature: {f_astrid:?}"
        );
    }

    #[test]
    fn bimodal_slot_fit_converges_without_inflating_chase_only_base_intercept() {
        let now_s = now_epoch_secs();
        let mut model = LocalFactorModel::new("Conquerors of Wraeclast");
        let ov = ModelOverridesFile::default();

        // 10 floor listings on base A (1 ex, 200 DPS) + 6 chase listings on base B (20,000 ex, 800 DPS).
        // Earlier 48-epoch / L2=0.974 / bt_p10 init inflated base B's blank intercept and severely
        // under-predicted the high-DPS chase tier.
        let mut examples = Vec::new();
        for _ in 0..10 {
            examples.push(SlotTrainingExample {
                base_type: "Floor Bow".into(),
                price_ex: 1.0,
                features: vec![("Weapon DPS: #".into(), 200.0)],
                sample_weight: 1.0,
                timestamp_s: now_s,
            });
        }
        for _ in 0..6 {
            examples.push(SlotTrainingExample {
                base_type: "Chase Bow".into(),
                price_ex: 20_000.0,
                features: vec![("Weapon DPS: #".into(), 800.0)],
                sample_weight: 1.0,
                timestamp_s: now_s,
            });
        }
        assert!(model.fit_slot_from_examples(&ov, "Bow", &examples, now_s) > 0);
        let chase_base = model.slots["Bow"].base_ex_by_type["Chase Bow"].value;
        assert!(
            chase_base < 500.0,
            "Chase-only base intercept must not swallow Weapon DPS premium, got {chase_base}"
        );
        let floor_pred = model.predict_from_features(
            &ov,
            "Bow",
            "Chase Bow",
            "",
            &[("Weapon DPS: #".into(), 200.0)],
            350.0,
        );
        let chase_pred = model.predict_from_features(
            &ov,
            "Bow",
            "Chase Bow",
            "",
            &[("Weapon DPS: #".into(), 800.0)],
            350.0,
        );
        assert!(
            floor_pred.price_div < 2.0,
            "Low-DPS item on Chase Bow base must stay cheap, got {}d",
            floor_pred.price_div
        );
        assert!(
            chase_pred.price_div > 4.0,
            "High-DPS chase tier must converge upward strongly (got {}d)",
            chase_pred.price_div
        );
        assert!(
            chase_pred.price_div / floor_pred.price_div.max(1e-6) > 2.5,
            "DPS curve must separate chase tier ({}d) from low-DPS floor ({}d) even under Laplacian smoothing",
            chase_pred.price_div,
            floor_pred.price_div
        );
    }

    #[test]
    fn seed_step7_skips_natively_fitted_slot_when_record_slot_key_is_unknown() {
        let dir = TestDir::new("step7-unknown-skip");
        let now_s = now_epoch_secs();
        // Put 10 floor items + 4 grouped "Unknown" slot_key listings pointing at the same Ring slot.
        // Step 7 must resolve `parsed.slot_key == "Ring"` before checking `natively_fitted_slots`.
        let mut lines = Vec::new();
        for i in 0..10 {
            let rec = serde_json::json!({
                "ingested_at_utc": "2026-12-28T00:00:00Z",
                "league": "Conquerors of Wraeclast",
                "slot_key": "Ring",
                "query_hash": format!("q_known_{i}"),
                "price_amount": 1.0,
                "price_currency": "exalted",
                "item": {
                    "baseType": "Amethyst Ring",
                    "frameType": 2,
                    "ilvl": 80,
                    "explicitMods": ["+20 to Strength", "+20% to Fire Resistance"]
                }
            });
            lines.push(serde_json::to_string(&rec).unwrap());
        }
        for _ in 0..4 {
            let rec = serde_json::json!({
                "ingested_at_utc": "2026-12-28T00:00:00Z",
                "league": "Conquerors of Wraeclast",
                "slot_key": "Unknown",
                "query_hash": "q_unknown_group",
                "price_amount": 500.0,
                "price_currency": "divine",
                "item": {
                    "baseType": "Amethyst Ring",
                    "frameType": 2,
                    "ilvl": 80,
                    "explicitMods": ["+20 to Strength", "+20% to Fire Resistance"]
                }
            });
            lines.push(serde_json::to_string(&rec).unwrap());
        }
        fs::write(dir.0.join("live_comps_ingested.jsonl"), lines.join("\n")).unwrap();
        let summary = seed_local_model_from_caches(
            &dir.0,
            "Conquerors of Wraeclast",
            350.0,
            &Poe2Db::default(),
        )
        .unwrap();
        assert_eq!(
            summary.live_comps_seeded, 0,
            "Unknown slot_key group resolving to already-fitted Ring must not run step-7 online update"
        );
        let _ = now_s;
    }

    #[test]
    fn case_insensitive_mod_and_override_matching_preserves_disk_compatibility() {
        let now_s = now_epoch_secs();
        let mut model = LocalFactorModel::new("Conquerors of Wraeclast");
        let slot = model.slots.entry("Gloves (INT)".into()).or_default();
        slot.base_ex_by_type.insert(
            DEFAULT_BASE_TYPE_KEY.into(),
            DecayedStat {
                value: 20.0,
                weight: 10.0,
                samples: 50,
                last_seen_epoch_s: now_s,
            },
        );
        let mk_curve = |pts: &[(f64, f64)]| ModFactorCurve {
            knots: pts
                .iter()
                .map(|&(roll, log_mult)| ModRollKnot {
                    roll,
                    log_mult,
                    weight: 12.0,
                    samples: 5,
                    last_seen_epoch_s: now_s,
                })
                .collect(),
            total_samples: 30,
            last_seen_epoch_s: now_s,
        };
        slot.mods.insert(
            "+# to Dexterity".into(),
            mk_curve(&[(15.0, 0.05), (30.0, 0.0936), (35.0, 0.1441)]),
        );
        slot.mods.insert(
            "+#% to Lightning Resistance".into(),
            mk_curve(&[(14.0, 0.3301), (20.0, 0.3602), (35.0, 0.6912)]),
        );
        slot.mods.insert(
            "Energy Shield: #".into(),
            mk_curve(&[(200.0, 1.0), (300.0, 2.0), (400.0, 2.75)]),
        );

        let mut ov = ModelOverridesFile::default();
        ov.mod_mult_overrides
            .entry("Gloves (INT)".into())
            .or_default()
            .insert("+# to Intelligence".into(), 1.45);

        let pdb = Poe2Db::empty();
        let normal_item = "\
Item Class: Gloves
Rarity: Rare
Test Grip
Vaal Gloves
--------
Quality: +20% (augmented)
Energy Shield: 310 (augmented)
--------
Item Level: 82
--------
+36 to Dexterity
+28 to Intelligence
+32% to Lightning Resistance";

        let all_caps_item = "\
Item Class: Gloves
Rarity: Rare
Test Grip
Vaal Gloves
--------
Quality: +20% (augmented)
Energy Shield: 310 (augmented)
--------
Item Level: 82
--------
+36 TO DEXTERITY
+28 TO INTELLIGENCE
+32% TO LIGHTNING RESISTANCE";

        let p_norm = parse_poe2_item(normal_item, &pdb).expect("parse normal");
        let p_caps = parse_poe2_item(all_caps_item, &pdb).expect("parse all-caps");

        let pred_norm = model.predict_item_local(
            &ov,
            "Gloves (INT)",
            "Vaal Gloves",
            normal_item,
            &p_norm,
            300.0,
        );
        let pred_caps = model.predict_item_local(
            &ov,
            "Gloves (INT)",
            "Vaal Gloves",
            all_caps_item,
            &p_caps,
            300.0,
        );

        assert!(
            pred_caps.unseen_mods.is_empty(),
            "ALL-CAPS mods must match stored mixed-case curves/overrides: unseen={:?}",
            pred_caps.unseen_mods
        );
        assert_eq!(pred_norm.price_ex, pred_caps.price_ex);
        assert_eq!(pred_norm.price_div, pred_caps.price_div);
        assert_eq!(pred_norm.confidence, pred_caps.confidence);
        assert_eq!(
            model.lookup_learned_mod_mult(&ov, "Gloves (INT)", "+# TO DEXTERITY", 36.0),
            model.lookup_learned_mod_mult(&ov, "Gloves (INT)", "+# to Dexterity", 36.0)
        );
        assert_eq!(
            model.lookup_learned_mod_mult(&ov, "Gloves (INT)", "+# TO INTELLIGENCE", 28.0),
            Some(1.45)
        );

        // Duplicate mixed-case + ALL-CAPS mod lines accumulate into one feature cleanly.
        let dup_item = "\
Item Class: Gloves
Rarity: Rare
Test Grip
Vaal Gloves
--------
Item Level: 82
--------
+20 to Dexterity
+16 TO DEXTERITY";
        let p_dup = parse_poe2_item(dup_item, &pdb).expect("parse dup");
        let feats_dup = extract_model_features(dup_item, &p_dup);
        let dex_feats: Vec<_> = feats_dup
            .iter()
            .filter(|(k, _)| k.eq_ignore_ascii_case("+# to Dexterity"))
            .collect();
        assert_eq!(dex_feats.len(), 1, "mixed-case duplicates must merge: {feats_dup:?}");
        assert!((dex_feats[0].1 - 36.0).abs() < 1e-6);
    }

    #[test]
    fn mod_factor_curve_low_roll_decays_to_origin_without_flattening_in_range_knots() {
        let now_s = now_epoch_secs();
        let mk_knot = |roll: f64, log_mult: f64| ModRollKnot {
            roll,
            log_mult,
            weight: 12.0,
            samples: 5,
            last_seen_epoch_s: now_s,
        };

        // Gloves (INT) Lightning Res curve starting at 14% (0.3301) vs T1 Dex at 35 (0.1441)
        let light_res = ModFactorCurve {
            knots: vec![
                mk_knot(14.0, 0.3301),
                mk_knot(20.0, 0.3602),
                mk_knot(35.0, 0.6912),
            ],
            total_samples: 30,
            last_seen_epoch_s: now_s,
        };
        let dex = ModFactorCurve {
            knots: vec![
                mk_knot(12.0, 0.0498),
                mk_knot(30.0, 0.0936),
                mk_knot(35.0, 0.1441),
            ],
            total_samples: 41,
            last_seen_epoch_s: now_s,
        };

        // In-range knots remain exact
        let (at_14, _) = light_res.eval(14.0).unwrap();
        assert!((at_14 - 0.3301).abs() < 1e-9);
        let (at_35, _) = light_res.eval(35.0).unwrap();
        assert!((at_35 - 0.6912).abs() < 1e-9);

        // Zero roll anchors at log_mult == 0.0 (1.0x)
        let (at_0, _) = light_res.eval(0.0).unwrap();
        assert!(at_0.abs() < 1e-9, "zero roll must anchor at 0.0, got {at_0}");

        // T8 +7% Lightning Res decays quadratically (0.3301 * 0.25 = 0.0825) below T1 +36 Dex (0.1476)
        let (res_7, _) = light_res.eval(7.0).unwrap();
        let (dex_36, _) = dex.eval(36.0).unwrap();
        assert!(
            res_7 < dex_36,
            "T8 +7% Lightning Res ({res_7:.4}) must price below T1 +36 Dex ({dex_36:.4})"
        );
        assert!(res_7 > 0.0 && res_7 < 0.10, "expected ~0.0825, got {res_7:.4}");

        // Flat PAVA plateau below first knot (e.g. Ring LightRes [20:0.2837, 25:0.2837]) also decays
        let plateau = ModFactorCurve {
            knots: vec![mk_knot(20.0, 0.2837), mk_knot(25.0, 0.2837)],
            total_samples: 54,
            last_seen_epoch_s: now_s,
        };
        let (plat_7, _) = plateau.eval(7.0).unwrap();
        assert!(
            plat_7 < 0.05,
            "flat PAVA plateau must decay cleanly at roll=7 (got {plat_7:.4})"
        );

        // Single-knot curve scales down for low rolls while keeping boolean (roll=1, k=1) unchanged
        let single_quant = ModFactorCurve {
            knots: vec![mk_knot(20.0, 0.60)],
            total_samples: 8,
            last_seen_epoch_s: now_s,
        };
        assert!(single_quant.eval(5.0).unwrap().0 < 0.05);
        assert!((single_quant.eval(20.0).unwrap().0 - 0.60).abs() < 1e-9);

        let single_bool = ModFactorCurve {
            knots: vec![mk_knot(1.0, 0.85)],
            total_samples: 10,
            last_seen_epoch_s: now_s,
        };
        assert!((single_bool.eval(1.0).unwrap().0 - 0.85).abs() < 1e-9);
    }

    #[test]
    fn gbdt_hybrid_blend_preserves_well_of_souls_secondary_suffix_ranking() {
        let now_s = now_epoch_secs();
        let mk_knot = |roll: f64, log_mult: f64| ModRollKnot {
            roll,
            log_mult,
            weight: 12.0,
            samples: 12,
            last_seen_epoch_s: now_s,
        };
        // Fit a shallow GBDT dominated purely by ES + Sockets (`n = 60` -> full alpha cap),
        // so Dexterity & Lightning Resistance are never split by the GBDT trees.
        let mut examples = Vec::new();
        for i in 0..60 {
            let high = i % 2 == 0;
            let es = if high { 330.0 } else { 55.0 };
            let price_ex = if high { 15_000.0 } else { 200.0 };
            examples.push(SlotTrainingExample {
                base_type: "Vaal Gloves".into(),
                price_ex,
                features: vec![
                    ("Rune Sockets: #".into(), 2.0),
                    ("Energy Shield: #".into(), es),
                ],
                sample_weight: 1.0,
                timestamp_s: now_s,
            });
        }
        let mut model = LocalFactorModel::default();
        let ov = ModelOverridesFile::default();
        model.fit_slot_from_examples(&ov, "Gloves (INT)", &examples, now_s);

        // Attach learned secondary suffix curves (simulating real slot curves not split in GBDT).
        let slot = model.slots.get_mut("Gloves (INT)").unwrap();
        assert!(slot.gbdt.is_some());
        slot.mods.insert(
            "+# to Dexterity".into(),
            ModFactorCurve {
                knots: vec![
                    mk_knot(12.0, 0.05),
                    mk_knot(30.0, 0.14),
                    mk_knot(36.0, 0.22),
                ],
                total_samples: 35,
                last_seen_epoch_s: now_s,
            },
        );
        slot.mods.insert(
            "+#% to Lightning Resistance".into(),
            ModFactorCurve {
                knots: vec![mk_knot(14.0, 0.28), mk_knot(35.0, 0.60)],
                total_samples: 30,
                last_seen_epoch_s: now_s,
            },
        );

        let base_feats = vec![
            ("Rune Sockets: #".to_string(), 2.0),
            ("Energy Shield: #".to_string(), 330.0),
        ];
        let mut dex_feats = base_feats.clone();
        dex_feats.push(("+# TO DEXTERITY".to_string(), 36.0));
        let mut res_feats = base_feats.clone();
        res_feats.push(("+#% TO LIGHTNING RESISTANCE".to_string(), 7.0));

        let p_base = model
            .predict_from_features(&ov, "Gloves (INT)", "Vaal Gloves", "", &base_feats, 350.0)
            .price_div;
        let p_dex = model
            .predict_from_features(&ov, "Gloves (INT)", "Vaal Gloves", "", &dex_feats, 350.0)
            .price_div;
        let p_res = model
            .predict_from_features(&ov, "Gloves (INT)", "Vaal Gloves", "", &res_feats, 350.0)
            .price_div;

        assert!(
            p_dex > p_base,
            "T1 +36 TO DEXTERITY ({p_dex:.3}d) must lift above base ({p_base:.3}d) even when GBDT is active"
        );
        assert!(
            p_dex > p_res,
            "T1 +36 TO DEXTERITY ({p_dex:.3}d) must strictly outrank T8 +7% LIGHTNING RES ({p_res:.3}d)"
        );
    }

    #[test]
    fn discover_slot_archetypes_mines_multi_cluster_heterogeneous_ring_and_solves_mdp() {
        let pdb_json = r#"{
            "Ring": {
                "prefix": [
                    {"family": "IncreasedLife", "tags": ["life"], "tiers": [
                        {"ilvl": 54, "weight": 1000, "weight_known": true, "str": "+(120—139) to maximum Life", "name": "Virile"},
                        {"ilvl": 44, "weight": 1000, "weight_known": true, "str": "+(100—119) to maximum Life", "name": "Athlete's"}
                    ]},
                    {"family": "ItemFoundRarityIncreasePrefix", "tags": ["drop"], "tiers": [
                        {"ilvl": 47, "weight": 1000, "weight_known": true, "str": "(16—19)% increased Rarity of Items found", "name": "Hoarder's"},
                        {"ilvl": 31, "weight": 1000, "weight_known": true, "str": "(13—15)% increased Rarity of Items found", "name": "Collector's"}
                    ]},
                    {"family": "PhysicalDamage", "tags": ["physical", "attack"], "tiers": [
                        {"ilvl": 65, "weight": 1000, "weight_known": true, "str": "Adds (12—19) to (22—32) Physical Damage to Attacks", "name": "Flaring"}
                    ]},
                    {"family": "IncreasedMana", "tags": ["mana"], "tiers": [
                        {"ilvl": 60, "weight": 1000, "weight_known": true, "str": "+(165—179) to maximum Mana", "name": "Zaffre"}
                    ]},
                    {"family": "IncreasedAccuracy", "tags": ["attack"], "tiers": [
                        {"ilvl": 60, "weight": 1000, "weight_known": true, "str": "+(347—450) to Accuracy Rating", "name": "of the Deadeye"}
                    ]}
                ],
                "suffix": [
                    {"family": "ChaosResistance", "tags": ["chaos", "resistance"], "tiers": [
                        {"ilvl": 75, "weight": 1000, "weight_known": true, "str": "+(24—27)% to Chaos Resistance", "name": "of Bameth"},
                        {"ilvl": 60, "weight": 1000, "weight_known": true, "str": "+(20—23)% to Chaos Resistance", "name": "of Exile"}
                    ]},
                    {"family": "ItemFoundRarityIncrease", "tags": ["drop"], "tiers": [
                        {"ilvl": 40, "weight": 1000, "weight_known": true, "str": "(15—18)% increased Rarity of Items found", "name": "of Archaeology"}
                    ]},
                    {"family": "IncreasedCastSpeed", "tags": ["caster", "speed"], "tiers": [
                        {"ilvl": 60, "weight": 1000, "weight_known": true, "str": "(19—20)% increased Cast Speed", "name": "of Expertise"}
                    ]},
                    {"family": "FireResistance", "tags": ["fire", "resistance"], "tiers": [
                        {"ilvl": 75, "weight": 1000, "weight_known": true, "str": "+(41—45)% to Fire Resistance", "name": "of Tzteosh"}
                    ]},
                    {"family": "Strength", "tags": ["attribute"], "tiers": [
                        {"ilvl": 74, "weight": 1000, "weight_known": true, "str": "+(31—33) to Strength", "name": "of the Titan"}
                    ]}
                ],
                "desecrated_prefix": [],
                "desecrated_suffix": [],
                "essence": [],
                "perfect_essence": [],
                "bloodmark": [],
                "breach": [
                    {"pool": "breach_minion", "gen": "suffix", "ilvl": 81, "str": "Minions have (45—52)% increased Critical Hit Chance"}
                ]
            }
        }"#;
        let pdb = Poe2Db::load_from_str(pdb_json).expect("parse synthetic Ring poe2db");
        let epd = 300.0;
        let now_s = 1_750_000_000;
        let mut examples: Vec<SlotTrainingExample> = Vec::new();

        // 70 cheap 0.15d floor rings (Mana + Fire Res / Strength / Accuracy).
        for i in 0..70 {
            examples.push(SlotTrainingExample {
                base_type: "Gold Ring".into(),
                price_ex: 0.15 * epd,
                features: vec![
                    ("+# to maximum Mana".into(), 170.0),
                    (
                        if i % 2 == 0 {
                            "+#% to Fire Resistance".into()
                        } else {
                            "+# to Strength".into()
                        },
                        if i % 2 == 0 { 42.0 } else { 32.0 },
                    ),
                ],
                sample_weight: 1.0,
                timestamp_s: now_s,
            });
        }
        // 10 clean white/magic bases at 0.10d.
        for _ in 0..10 {
            examples.push(SlotTrainingExample {
                base_type: "Amethyst Ring".into(),
                price_ex: 0.10 * epd,
                features: vec![("Item Rarity: Normal".into(), 1.0)],
                sample_weight: 1.0,
                timestamp_s: now_s,
            });
        }
        // Cluster A (11 listings at 24d = 27.5% of top_q < 35%): T1 Life + Summed Dual-Side Rarity (35%) + Chaos Res.
        for _ in 0..11 {
            examples.push(SlotTrainingExample {
                base_type: "Gold Ring".into(),
                price_ex: 24.0 * epd,
                features: vec![
                    ("+# to maximum Life".into(), 132.0),
                    ("#% increased Rarity of Items found".into(), 35.0),
                    ("+#% to Chaos Resistance".into(), 26.0),
                ],
                sample_weight: 1.0,
                timestamp_s: now_s,
            });
        }
        // Cluster B (11 listings at 18d = 27.5% of top_q < 35%): Flat Phys + Cast Speed.
        for _ in 0..11 {
            examples.push(SlotTrainingExample {
                base_type: "Amethyst Ring".into(),
                price_ex: 18.0 * epd,
                features: vec![
                    ("Adds # to # Physical Damage to Attacks".into(), 16.0),
                    ("#% increased Cast Speed".into(), 20.0),
                ],
                sample_weight: 1.0,
                timestamp_s: now_s,
            });
        }
        // 18 other expensive filler listings (Accuracy + Strength at 14d) so neither Cluster A nor B reaches 35% of top_q!
        for _ in 0..18 {
            examples.push(SlotTrainingExample {
                base_type: "Gold Ring".into(),
                price_ex: 14.0 * epd,
                features: vec![
                    ("+# to Accuracy Rating".into(), 410.0),
                    ("+# to Strength".into(), 32.0),
                ],
                sample_weight: 1.0,
                timestamp_s: now_s,
            });
        }
        // 20 drop-only Breach Minion rings at 60d carrying Mana + Fire Res: MUST be excluded so
        // drop-only Breach jackpots never inflate Mana + Fire Res!
        for _ in 0..20 {
            examples.push(SlotTrainingExample {
                base_type: "Breach Ring".into(),
                price_ex: 60.0 * epd,
                features: vec![
                    ("Minions have #% increased Critical Hit Chance".into(), 48.0),
                    ("+# to maximum Mana".into(), 172.0),
                    ("+#% to Fire Resistance".into(), 43.0),
                ],
                sample_weight: 1.0,
                timestamp_s: now_s,
            });
        }

        let archetypes = discover_slot_archetypes("Ring", &examples, epd, &pdb);
        assert!(
            archetypes.len() >= 2 && archetypes.len() <= 3,
            "heterogeneous multi-cluster Ring must discover 2..=3 archetypes, got: {archetypes:?}"
        );

        let has_cluster_a = archetypes.iter().any(|a| {
            let has_life = a.target_families.iter().any(|(_, f, _)| f == "IncreasedLife");
            let has_rar_or_chaos = a.target_families.iter().any(|(_, f, _)| {
                f == "ChaosResistance"
                    || f == "ItemFoundRarityIncreasePrefix"
                    || f == "ItemFoundRarityIncrease"
            });
            has_life && has_rar_or_chaos && (a.market_price_div - 24.0).abs() < 1.0
        });
        assert!(
            has_cluster_a,
            "Cluster A (Life + Dual-Side Rarity / ChaosRes at ~24d) must be discovered: {archetypes:?}"
        );

        let has_cluster_b = archetypes.iter().any(|a| {
            a.target_families.iter().any(|(_, f, _)| f == "PhysicalDamage")
                && a.target_families
                    .iter()
                    .any(|(_, f, _)| f == "IncreasedCastSpeed")
                && (a.market_price_div - 18.0).abs() < 1.0
        });
        assert!(
            has_cluster_b,
            "Cluster B (PhysicalDamage + IncreasedCastSpeed at ~18d) must be discovered: {archetypes:?}"
        );

        let inflated_breach_mana = archetypes.iter().any(|a| {
            a.target_families.iter().any(|(_, f, _)| f == "IncreasedMana")
                && a.market_price_div > 5.0
        });
        assert!(
            !inflated_breach_mana,
            "drop-only Breach Minion listings must NOT inflate IncreasedMana archetype prices: {archetypes:?}"
        );

        // Verify EVERY discovered archetype solves cleanly in `solve_mdp_with_full_policy`.
        let mut prices = poe2_craft_solver::SolverPrices::test_fixture();
        prices.insert("Orb of Transmutation", 0.02);
        prices.insert("Orb of Augmentation", 0.02);
        prices.insert("Regal Orb", 0.06);
        prices.insert("Exalted Orb", 0.08);
        prices.insert("Orb of Alchemy", 0.10);
        prices.insert("Chaos Orb", 1.0);
        prices.insert("Orb of Annulment", 1.2);

        for arch in &archetypes {
            let targets: Vec<poe2_craft_sim::TargetModSpec> = arch
                .target_families
                .iter()
                .map(|(side, fam, mt)| poe2_craft_sim::TargetModSpec {
                    label: fam.clone(),
                    side: if side == "prefix" {
                        poe2_craft_sim::AffixSide::Prefix
                    } else {
                        poe2_craft_sim::AffixSide::Suffix
                    },
                    families: vec![fam.clone()],
                    max_tier: (*mt > 0).then_some(*mt),
                    allow_desecrated: true,
                    allow_essence: true,
                })
                .collect();
            let spec = poe2_craft_sim::MdpSpec {
                name: "test ring".into(),
                slot_key: "Ring".into(),
                ilvl: 82,
                start_rarity: poe2_craft_sim::StartRarity::Normal,
                start_hits: Vec::new(),
                start_junk_p: 0,
                start_junk_s: 0,
                start_desec_state: poe2_craft_sim::DESEC_NONE,
                start_fractured: poe2_craft_sim::FRAC_NONE,
                start_crafted_used: false,
                targets,
                recovery: poe2_craft_sim::RecoveryConfig {
                    base_cost_div: arch.base_cost_div.max(0.05),
                    recycle_3_to_1: true,
                    corrupted: false,
                    reforge_fee_div: 0.0,
                    bailout_value_div: 0.0,
                    partial_hit_resale_div: Default::default(),
                },
                market_price_div: Some(arch.market_price_div),
                allow_catalysts: true,
                allow_desecrate: false,
                allow_lord_omens: false,
                allow_annul: true,
                allow_chaos: true,
                allow_omen_of_light: false,
                allow_essences: false,
                allow_fracture: false,
                side_split: false,
                rollouts: 0,
                seed: 42,
                max_states: Some(12_000),
                max_p_override: 0,
                max_s_override: 0,
            };
            let (sol, _) = poe2_craft_sim::solve_mdp_with_full_policy(&pdb, &spec, &prices)
                .unwrap_or_else(|e| {
                    panic!("discovered archetype {arch:?} failed solve_mdp_with_full_policy: {e}")
                });
            assert!(
                sol.expected_cost_div.is_finite() && sol.expected_cost_div > 0.0,
                "expected finite positive MDP cost for {arch:?}, got {}",
                sol.expected_cost_div
            );
        }
    }

    #[test]
    fn discover_slot_archetypes_unlocks_low_ceiling_jewel_submarket_and_solves_mdp() {
        let pdb_json = r#"{
            "Ruby Jewel": {
                "prefix": [
                    {"family": "IncreasedPhysicalDamageReductionRatingPercent", "tags": ["defences"], "tiers": [
                        {"ilvl": 1, "weight": 1000, "weight_known": true, "str": "(12—18)% increased Armour", "name": "Armoured"}
                    ]},
                    {"family": "PresenceRadius", "tags": ["aura"], "tiers": [
                        {"ilvl": 1, "weight": 1000, "weight_known": true, "str": "(16—24)% increased Presence Area of Effect", "name": "Iconic"}
                    ]},
                    {"family": "MinionLife", "tags": ["minion"], "tiers": [
                        {"ilvl": 1, "weight": 1000, "weight_known": true, "str": "Minions have (8—12)% increased maximum Life", "name": "Shepherd's"}
                    ]}
                ],
                "suffix": [
                    {"family": "CriticalStrikeMultiplier", "tags": ["critical"], "tiers": [
                        {"ilvl": 1, "weight": 1000, "weight_known": true, "str": "(12—18)% increased Critical Damage Bonus", "name": "of Potency"}
                    ]},
                    {"family": "LifeRegenerationRate", "tags": ["life"], "tiers": [
                        {"ilvl": 1, "weight": 1000, "weight_known": true, "str": "(6—9)% increased Life Regeneration rate", "name": "of Regeneration"}
                    ]}
                ],
                "desecrated_prefix": [],
                "desecrated_suffix": [],
                "essence": [],
                "perfect_essence": [],
                "bloodmark": [],
                "breach": []
            }
        }"#;
        let pdb = Poe2Db::load_from_str(pdb_json).expect("parse synthetic Ruby Jewel poe2db");
        let epd = 300.0;
        let now_s = 1_750_000_000;
        let mut examples: Vec<SlotTrainingExample> = Vec::new();

        // 28 floor 0.01d jewels + 12 high-ROI 5.0d jewels (all < 8.0d!).
        for _ in 0..28 {
            examples.push(SlotTrainingExample {
                base_type: "Ruby".into(),
                price_ex: 0.01 * epd,
                features: vec![
                    ("Minions have #% increased maximum Life".into(), 10.0),
                    ("#% increased Life Regeneration rate".into(), 7.0),
                ],
                sample_weight: 1.0,
                timestamp_s: now_s,
            });
        }
        for _ in 0..12 {
            examples.push(SlotTrainingExample {
                base_type: "Ruby".into(),
                price_ex: 5.0 * epd,
                features: vec![
                    ("#% increased Armour".into(), 16.0),
                    ("#% increased Presence Area of Effect".into(), 22.0),
                ],
                sample_weight: 1.0,
                timestamp_s: now_s,
            });
        }

        let archetypes = discover_slot_archetypes("Ruby Jewel", &examples, epd, &pdb);
        assert!(
            !archetypes.is_empty(),
            "5d Ruby Jewel cluster (100x base cost) must not be blocked by rigid 8d floor"
        );
        assert!(
            archetypes[0]
                .target_families
                .iter()
                .any(|(_, f, _)| f == "IncreasedPhysicalDamageReductionRatingPercent")
                && archetypes[0]
                    .target_families
                    .iter()
                    .any(|(_, f, _)| f == "PresenceRadius"),
            "expected Armour + PresenceRadius jewel archetype, got: {:?}",
            archetypes[0]
        );
        assert!(
            (archetypes[0].market_price_div - 5.0).abs() < 0.1,
            "expected 5.0d unbiased median, got {}",
            archetypes[0].market_price_div
        );

        let mut prices = poe2_craft_solver::SolverPrices::test_fixture();
        prices.insert("Orb of Transmutation", 0.02);
        prices.insert("Orb of Augmentation", 0.02);
        prices.insert("Regal Orb", 0.06);
        prices.insert("Exalted Orb", 0.08);
        prices.insert("Orb of Alchemy", 0.10);
        prices.insert("Chaos Orb", 1.0);
        prices.insert("Orb of Annulment", 1.2);
        let targets: Vec<poe2_craft_sim::TargetModSpec> = archetypes[0]
            .target_families
            .iter()
            .map(|(side, fam, mt)| poe2_craft_sim::TargetModSpec {
                label: fam.clone(),
                side: if side == "prefix" {
                    poe2_craft_sim::AffixSide::Prefix
                } else {
                    poe2_craft_sim::AffixSide::Suffix
                },
                families: vec![fam.clone()],
                max_tier: (*mt > 0).then_some(*mt),
                allow_desecrated: false,
                allow_essence: false,
            })
            .collect();
        let spec = poe2_craft_sim::MdpSpec {
            name: "test ruby jewel".into(),
            slot_key: "Ruby Jewel".into(),
            ilvl: 82,
            start_rarity: poe2_craft_sim::StartRarity::Normal,
            start_hits: Vec::new(),
            start_junk_p: 0,
            start_junk_s: 0,
            start_desec_state: poe2_craft_sim::DESEC_NONE,
            start_fractured: poe2_craft_sim::FRAC_NONE,
            start_crafted_used: false,
            targets,
            recovery: poe2_craft_sim::RecoveryConfig {
                base_cost_div: archetypes[0].base_cost_div.max(0.05),
                recycle_3_to_1: true,
                corrupted: false,
                reforge_fee_div: 0.0,
                bailout_value_div: 0.0,
                partial_hit_resale_div: Default::default(),
            },
            market_price_div: Some(archetypes[0].market_price_div),
            allow_catalysts: false,
            allow_desecrate: false,
            allow_lord_omens: false,
            allow_annul: true,
            allow_chaos: true,
            allow_omen_of_light: false,
            allow_essences: false,
            allow_fracture: false,
            side_split: false,
            rollouts: 0,
            seed: 42,
            max_states: Some(12_000),
            max_p_override: 0,
            max_s_override: 0,
        };
        let (sol, _) = poe2_craft_sim::solve_mdp_with_full_policy(&pdb, &spec, &prices)
            .expect("discovered Ruby Jewel archetype must solve cleanly via MDP");
        assert!(sol.expected_cost_div.is_finite() && sol.expected_cost_div > 0.0);
    }

    #[test]
    fn normalize_strips_ange_short_tags_and_peer_slot_rejects_non_equipment() {
        assert_eq!(
            normalize_mod_key_and_roll("+20% to Maximum Quality (imp)"),
            ("+#% to Maximum Quality".to_string(), 20.0)
        );
        assert_eq!(
            normalize_mod_key_and_roll("14% increased Rarity of Items found (imp)"),
            ("#% increased Rarity of Items found".to_string(), 14.0)
        );
        assert_eq!(
            normalize_mod_key_and_roll("+27% to Chaos Resistance (frac)"),
            ("+#% to Chaos Resistance".to_string(), 27.0)
        );
        assert_eq!(
            normalize_mod_key_and_roll("+1 to Level of all Minion Skills (desec)"),
            ("+# to Level of all Minion Skills".to_string(), 1.0)
        );
        assert_eq!(
            normalize_mod_key_and_roll("60% increased effect of Socketed Augment Items (craft)"),
            (
                "#% increased effect of Socketed Augment Items".to_string(),
                60.0
            )
        );

        // Non-equipment slots (Tablet, Waystone, Other) must NEVER map onto an Armour peer slot.
        let mut model = LocalFactorModel::new("Conquerors of Wraeclast");
        let mut gloves_slot = SlotFactorModel::default();
        gloves_slot.base_ex_by_type.insert(
            DEFAULT_BASE_TYPE_KEY.to_string(),
            DecayedStat {
                value: 25.0,
                weight: 10.0,
                samples: 20,
                last_seen_epoch_s: 1_750_000_000,
            },
        );
        gloves_slot
            .mods
            .entry("+# to maximum Life".to_string())
            .or_default()
            .observe(80.0, 0.5, 5.0, 1_750_000_000);
        model.slots.insert("Gloves (STR)".to_string(), gloves_slot);

        assert!(model.find_category_peer_slot("Tablet").is_none());
        assert!(model.find_category_peer_slot("Waystone").is_none());
        assert!(model.find_category_peer_slot("Other").is_none());
        assert_eq!(
            model.find_category_peer_slot("Boots (STR)"),
            Some("Gloves (STR)")
        );
    }

    #[test]
    fn ange_weapon_dps_projection_and_catalyst_quality_inference_are_data_driven() {
        // 1. Attack weapon DPS projection from base_items_1_0.json + local mods
        let qstaff_mods = vec![
            "Adds 84 to 137 Fire Damage".to_string(),
            "169% increased Physical Damage".to_string(),
            "Adds 15 to 232 Lightning Damage".to_string(),
            "5% increased Attack Speed".to_string(),
        ];
        let proj_dps = project_ange_sale_weapon_dps(
            "Skullcrusher Quarterstaff",
            "Quarterstaff",
            &qstaff_mods,
            20,
        );
        assert!(
            proj_dps > 650.0 && proj_dps < 800.0,
            "expected ~728 projected DPS for Q20 + 2x Iron Rune Skullcrusher Quarterstaff, got {proj_dps}"
        );

        // 2. Catalyst quality inference purely from poe2db unscaled T1 max rolls
        let pdb = Poe2Db::load_from_str(
            r#"{
                "Ring": {
                    "prefix": [
                        { "family": "MinionDamage", "tiers": [{ "ilvl": 75, "weight": 500, "str": "Minions deal (19-23)% increased Damage" }] },
                        { "family": "RarityP", "tiers": [{ "ilvl": 47, "weight": 500, "str": "(16-19)% increased Rarity of Items found" }] }
                    ],
                    "suffix": [
                        { "family": "MinionCrit", "tiers": [{ "ilvl": 75, "weight": 500, "str": "Minions have (30-35)% increased Critical Hit Chance" }] },
                        { "family": "RarityS", "tiers": [{ "ilvl": 40, "weight": 500, "str": "(15-18)% increased Rarity of Items found" }] }
                    ]
                }
            }"#,
        )
        .expect("parse mini poe2db");

        // Uncatalyzed explicit rolls (within T1 cap; dual-side Rarity 34% <= 19+18=37%) -> 0.0
        let uncatted = vec![
            "Minions deal 22% increased Damage".to_string(),
            "34% increased Rarity of Items found".to_string(),
        ];
        assert_eq!(infer_ange_sale_catalyst_quality("Ring", &uncatted, 20.0, &pdb), 0.0);

        // 40% catalyzed (+20% Max Quality, 33% > 23% * 1.20) -> 40.0
        let catted_40 = vec![
            "+20% to Maximum Quality".to_string(),
            "Minions deal 33% increased Damage".to_string(),
        ];
        assert_eq!(infer_ange_sale_catalyst_quality("Ring", &catted_40, 20.0, &pdb), 40.0);

        // 60% catalyzed Breach Ring (+40% Max Quality, 54% > 35% * 1.40) -> 60.0
        let catted_60 = vec![
            "+20% to Maximum Quality".to_string(),
            "+20% to Maximum Quality (imp)".to_string(),
            "Minions have 54% increased Critical Hit Chance".to_string(),
        ];
        assert_eq!(infer_ange_sale_catalyst_quality("Ring", &catted_60, 40.0, &pdb), 60.0);
    }

    #[test]
    fn evaluate_local_model_cv_chronological_zero_leakage_and_interaction_win() {
        let dir = TestDir::new("cv-bench");
        let epd = 250.0_f64;
        let pdb = Poe2Db::empty();
        let overrides = ModelOverridesFile::default();

        // Build 120 chronological Gloves (INT) listings with a pure non-additive interaction:
        //   ES >= 260 && Horror == 60 -> 30.0d
        //   all other combinations    -> 0.5d
        // Shuffled in JSON file order so the test proves chronological sorting by
        // `(timestamp_s, base_type, price_ex)` rather than file order!
        let mut listings = Vec::new();
        for i in 0..120u64 {
            let group = i % 4;
            let jitter = ((i / 4) % 10) as f64;
            let (es, has_horror, price_div) = match group {
                0 => (265.0 + jitter * 4.0, true, 30.0),
                1 => (265.0 + jitter * 4.0, false, 0.5),
                2 => (52.0 + jitter * 1.5, true, 0.5),
                _ => (52.0 + jitter * 1.5, false, 0.5),
            };
            // Reverse index in JSON so raw file order is anti-chronological
            let ts = 1_750_000_000u64 + (120 - i) * 300;
            listings.push(serde_json::json!({
                "base_type": "Vaal Gloves",
                "sockets": 2,
                "proj_es": es,
                "listed_es": es,
                "has_horror": has_horror,
                "price_div": price_div,
                "corrupted": false,
                "indexed_utc_secs": ts,
            }));
        }
        let surface_json = serde_json::json!({
            "league": "Test League",
            "slot_key": "Gloves (INT)",
            "fetched_at_epoch_s": 1_750_050_000u64,
            "listings": listings,
        });
        fs::write(
            dir.0.join("live_surface_gloves_int.json"),
            serde_json::to_vec_pretty(&surface_json).unwrap(),
        )
        .unwrap();

        // Run CV BEFORE adding ange_sales.json
        let rep_no_ange = evaluate_local_model_cv(&dir.0, epd, &pdb, &overrides).unwrap();
        assert_eq!(rep_no_ange.time_split_slots.len(), 1);
        let ts_slot = &rep_no_ange.time_split_slots[0];
        assert_eq!(ts_slot.slot_key, "Gloves (INT)");
        assert_eq!(ts_slot.train_samples, 84); // 70% of 120
        assert_eq!(ts_slot.test_samples, 36); // 30% of 120
        assert!(ts_slot.has_gbdt);

        // GBDT and hybrid MUST crush both slot_median and additive_only on pure 2-way interactions
        assert!(
            rep_no_ange.time_split_overall.gbdt_only.mae_log
                < rep_no_ange.time_split_overall.additive_only.mae_log * 0.35,
            "GBDT must crush additive on 2-way ES*Horror interaction: gbdt={} vs add={}",
            rep_no_ange.time_split_overall.gbdt_only.mae_log,
            rep_no_ange.time_split_overall.additive_only.mae_log,
        );
        assert!(
            rep_no_ange.time_split_overall.hybrid.mae_log
                < rep_no_ange.time_split_overall.additive_only.mae_log,
            "hybrid must beat additive_only on interaction data"
        );
        assert!(
            rep_no_ange.time_split_overall.hybrid.mae_log
                < rep_no_ange.time_split_overall.slot_median.mae_log,
            "hybrid must beat slot_median on interaction data"
        );

        // Now add held-out Ange sales including:
        // - 2 Rare interaction test sales (1 jackpot 30d, 1 brick 0.5d)
        // - 1 unmodeled Waystone sale (must be counted in ange_skipped_unmodeled, NOT priced as Armour)
        let ange_snap = crate::ange::AngeSalesSnapshot {
            schema_version: 1,
            fetched_at_utc: "2026-12-29T00:00:00Z".into(),
            fetched_at_epoch_s: 1_750_060_000,
            league: "Test League".into(),
            chaos_per_div: 20.0,
            ex_per_div: epd,
            sales: vec![
                AngeSale {
                    id: "sale-jackpot".into(),
                    time_utc: "2026-12-29T00:01:00Z".into(),
                    item_name: "Miracle Grip".into(),
                    base_type: "Vaal Gloves".into(),
                    slot_label: "Gloves".into(),
                    ilvl: 82,
                    rarity: "Rare".into(),
                    price_amount: 30.0,
                    price_currency: "divine".into(),
                    price_label: "30d".into(),
                    price_div: 30.0,
                    mods: vec![
                        "+58 to maximum Energy Shield".into(),
                        "92% increased Energy Shield".into(),
                        "60% increased effect of Socketed Augment Items (craft)".into(),
                    ],
                    ..Default::default()
                },
                AngeSale {
                    id: "sale-brick".into(),
                    time_utc: "2026-12-29T00:02:00Z".into(),
                    item_name: "Brick Grip".into(),
                    base_type: "Vaal Gloves".into(),
                    slot_label: "Gloves".into(),
                    ilvl: 82,
                    rarity: "Rare".into(),
                    price_amount: 0.5,
                    price_currency: "divine".into(),
                    price_label: "0.5d".into(),
                    price_div: 0.5,
                    mods: vec![
                        "+12% to Fire Resistance".into(),
                        "60% increased effect of Socketed Augment Items (craft)".into(),
                    ],
                    ..Default::default()
                },
                AngeSale {
                    id: "sale-waystone".into(),
                    time_utc: "2026-12-29T00:03:00Z".into(),
                    item_name: "Dread Passage".into(),
                    base_type: "Waystone (Tier 15)".into(),
                    slot_label: "Waystone".into(),
                    ilvl: 80,
                    rarity: "Rare".into(),
                    price_amount: 10.0,
                    price_currency: "divine".into(),
                    price_label: "10d".into(),
                    price_div: 10.0,
                    mods: vec!["10% increased Rarity of Items found in Map".into()],
                    ..Default::default()
                },
            ],
        };
        fs::write(
            ange_sales_path(&dir.0),
            serde_json::to_vec_pretty(&ange_snap).unwrap(),
        )
        .unwrap();

        let rep_a = evaluate_local_model_cv(&dir.0, epd, &pdb, &overrides).unwrap();
        let rep_b = evaluate_local_model_cv(&dir.0, epd, &pdb, &overrides).unwrap();

        // 1. Bit-exact determinism across runs (ignoring elapsed_ms wall clock)
        assert_eq!(rep_a.time_split_overall, rep_b.time_split_overall);
        assert_eq!(rep_a.time_split_slots, rep_b.time_split_slots);
        assert_eq!(rep_a.ange_overall, rep_b.ange_overall);
        assert_eq!(rep_a.ange_worst_residuals, rep_b.ange_worst_residuals);

        // 2. Zero train/test leakage: time_split metrics must be bit-identical with vs without Ange file
        assert_eq!(rep_a.time_split_overall, rep_no_ange.time_split_overall);

        // 3. Unmodeled Tablet skipped cleanly; both Gloves sales evaluated with GBDT/hybrid winning
        assert_eq!(rep_a.ange_evaluated, 2);
        assert_eq!(rep_a.ange_skipped_unmodeled, 1);
        assert!(
            rep_a.ange_overall.gbdt_only.mae_log < rep_a.ange_overall.additive_only.mae_log,
            "held-out Ange GBDT ({}) must beat additive ({})",
            rep_a.ange_overall.gbdt_only.mae_log,
            rep_a.ange_overall.additive_only.mae_log,
        );
        assert!(
            rep_a.ange_overall.hybrid.mae_log < rep_a.ange_overall.slot_median.mae_log,
            "held-out Ange hybrid ({}) must beat slot_median ({})",
            rep_a.ange_overall.hybrid.mae_log,
            rep_a.ange_overall.slot_median.mae_log,
        );

        // 4. Strictly read-only: evaluate_local_model_cv must NOT create local_factor_model.json
        assert!(!local_factor_model_path(&dir.0).exists());
    }

    #[test]
    fn extract_ange_sale_example_uses_real_sockets_quality_defences_dps_and_preserves_legacy_fallback() {
        let epd = 300.0;
        let now_s = 1_798_500_000u64;
        let empty_pdb = Poe2Db::empty();

        // 1. Enriched 2S Magic Ancestral Tiara (sockets=2, energy_shield=220)
        let tiara_sale = AngeSale {
            id: "tiara-2s".into(),
            time_utc: "2026-12-28T15:00:00Z".into(),
            base_type: "Ancestral Tiara".into(),
            slot_label: "Helmet".into(),
            ilvl: 82,
            rarity: "Magic".into(),
            sockets: 2,
            energy_shield: 220,
            price_amount: 15.0,
            price_currency: "divine".into(),
            price_label: "15d".into(),
            price_div: 15.0,
            mods: vec!["+41% to Fire Resistance".into()],
            ..Default::default()
        };
        let tiara_ex = extract_ange_sale_example(&tiara_sale, epd, &empty_pdb, now_s, true)
            .expect("2S Magic tiara must extract");
        assert_eq!(tiara_ex.slot_key, "Helmet (INT)");
        assert!(
            tiara_ex
                .example
                .features
                .iter()
                .any(|(k, v)| k == "Rune Sockets: #" && (*v - 2.0).abs() < 1e-6),
            "must emit real Rune Sockets: # = 2.0, got {:?}",
            tiara_ex.example.features
        );
        assert!(
            tiara_ex
                .example
                .features
                .iter()
                .any(|(k, v)| k == "Energy Shield: #" && (*v - 220.0).abs() < 1e-6),
            "must emit real Energy Shield: # = 220.0, got {:?}",
            tiara_ex.example.features
        );
        assert!(
            tiara_ex
                .example
                .features
                .iter()
                .any(|(k, v)| k == "Item Rarity: Magic" && (*v - 1.0).abs() < 1e-6),
        );

        // 2. Enriched Q40% catalyzed Breach Ring emits Quality: +#% = 40.0 directly without Poe2Db inference
        let ring_sale = AngeSale {
            id: "ring-q40".into(),
            time_utc: "2026-12-28T14:00:00Z".into(),
            item_name: "Torment Turn".into(),
            base_type: "Breach Ring".into(),
            slot_label: "Ring".into(),
            ilvl: 81,
            rarity: "Rare".into(),
            quality: 40,
            price_amount: 25.0,
            price_currency: "divine".into(),
            price_label: "25d".into(),
            price_div: 25.0,
            mods: vec![
                "+20% to Maximum Quality (craft)".into(),
                "Minions deal 30% increased Damage".into(),
            ],
            ..Default::default()
        };
        let ring_ex = extract_ange_sale_example(&ring_sale, epd, &empty_pdb, now_s, true)
            .expect("Q40 Breach Ring must extract");
        assert!(
            ring_ex
                .example
                .features
                .iter()
                .any(|(k, v)| k == "Quality: +#%" && (*v - 40.0).abs() < 1e-6),
            "must emit real Quality: +#% = 40.0 directly, got {:?}",
            ring_ex.example.features
        );

        // 3. Enriched 3S Quarterstaff uses real extended weapon_dps=650.0 and Rune Sockets=3.0,
        //    and omits redundant Q20 on attack weapons while emitting exceptional Q26.
        let qs_sale = AngeSale {
            id: "qs-650".into(),
            time_utc: "2026-12-28T13:00:00Z".into(),
            item_name: "Doom Spire".into(),
            base_type: "Skullcrusher Quarterstaff".into(),
            slot_label: "Quarterstaff".into(),
            ilvl: 82,
            rarity: "Rare".into(),
            sockets: 3,
            quality: 20,
            weapon_dps: 650.0,
            price_amount: 18.0,
            price_currency: "divine".into(),
            price_label: "18d".into(),
            price_div: 18.0,
            mods: vec![
                "165% increased Physical Damage".into(),
                "14% increased Attack Speed".into(),
            ],
            ..Default::default()
        };
        let qs_ex = extract_ange_sale_example(&qs_sale, epd, &empty_pdb, now_s, true)
            .expect("enriched Quarterstaff must extract");
        assert!(
            qs_ex
                .example
                .features
                .iter()
                .any(|(k, v)| k == "Weapon DPS: #" && (*v - 650.0).abs() < 1e-6),
            "must emit real Weapon DPS: # = 650.0 directly, got {:?}",
            qs_ex.example.features
        );
        assert!(
            qs_ex
                .example
                .features
                .iter()
                .any(|(k, v)| k == "Rune Sockets: #" && (*v - 3.0).abs() < 1e-6),
            "must emit real Rune Sockets: # = 3.0 for 3S 2H weapon, got {:?}",
            qs_ex.example.features
        );
        assert!(
            !qs_ex.example.features.iter().any(|(k, _)| k == "Quality: +#%"),
            "standard Q20 on attack weapon must not emit redundant Quality: +#%"
        );

        let mut qs_q26 = qs_sale.clone();
        qs_q26.quality = 26;
        let qs_q26_ex = extract_ange_sale_example(&qs_q26, epd, &empty_pdb, now_s, true)
            .expect("Q26 Quarterstaff must extract");
        assert!(
            qs_q26_ex
                .example
                .features
                .iter()
                .any(|(k, v)| k == "Quality: +#%" && (*v - 26.0).abs() < 1e-6),
            "exceptional Q26 on weapon must emit Quality: +#% = 26.0"
        );

        // 4. Corrupted Ange sales are excluded cleanly (matching live_surface_*.json)
        let mut corrupt_sale = qs_sale;
        corrupt_sale.corrupted = true;
        assert!(
            extract_ange_sale_example(&corrupt_sale, epd, &empty_pdb, now_s, true).is_none(),
            "corrupted Ange sale must be skipped"
        );

        // 5. Legacy 0-field JSON AngeSale still projects ES, 2S Horror sockets, Weapon DPS, and T1-cap Quality
        let legacy_ring: AngeSale = serde_json::from_str(
            r#"{
                "id": "legacy-ring",
                "time_utc": "2026-12-20T10:00:00Z",
                "item_name": "Legacy Loop",
                "base_type": "Amethyst Ring",
                "slot_label": "Ring",
                "ilvl": 81,
                "rarity": "Rare",
                "price_amount": 12.0,
                "price_currency": "divine",
                "price_label": "12d",
                "price_div": 12.0,
                "mods": ["+20% to Maximum Quality", "Minions deal 33% increased Damage"]
            }"#,
        )
        .expect("deserialize legacy ring sale");
        let mini_pdb = Poe2Db::load_from_str(
            r#"{
                "Ring": {
                    "prefix": [
                        { "family": "MinionDamage", "tiers": [{ "ilvl": 75, "weight": 500, "str": "Minions deal (19-23)% increased Damage" }] }
                    ],
                    "suffix": []
                }
            }"#,
        )
        .expect("parse mini poe2db");
        let legacy_ring_ex = extract_ange_sale_example(&legacy_ring, epd, &mini_pdb, now_s, true)
            .expect("legacy ring must extract");
        assert!(
            legacy_ring_ex
                .example
                .features
                .iter()
                .any(|(k, v)| k == "Quality: +#%" && (*v - 40.0).abs() < 1e-6),
            "legacy 0-quality ring must still infer Q40 from poe2db T1 caps, got {:?}",
            legacy_ring_ex.example.features
        );

        let legacy_qs: AngeSale = serde_json::from_str(
            r#"{
                "id": "legacy-qs",
                "time_utc": "2026-12-20T10:00:00Z",
                "item_name": "Legacy Staff",
                "base_type": "Skullcrusher Quarterstaff",
                "slot_label": "Quarterstaff",
                "ilvl": 82,
                "rarity": "Rare",
                "price_amount": 10.0,
                "price_currency": "divine",
                "price_label": "10d",
                "price_div": 10.0,
                "mods": [
                    "Adds 84 to 137 Fire Damage",
                    "169% increased Physical Damage",
                    "Adds 15 to 232 Lightning Damage",
                    "5% increased Attack Speed"
                ]
            }"#,
        )
        .expect("deserialize legacy qs sale");
        let legacy_qs_ex = extract_ange_sale_example(&legacy_qs, epd, &empty_pdb, now_s, true)
            .expect("legacy qs must extract");
        assert!(
            legacy_qs_ex
                .example
                .features
                .iter()
                .any(|(k, v)| k == "Weapon DPS: #" && *v > 650.0 && *v < 800.0),
            "legacy 0-dps weapon must still project DPS from base_items_1_0.json, got {:?}",
            legacy_qs_ex.example.features
        );
    }

    #[test]
    fn aligned_affix_count_emitted_across_sources_and_excluded_from_additive_curves() {
        let pdb = Poe2Db::empty();
        let now_s = 1_750_000_000u64;
        let epd = 300.0;

        // 1. Clipboard item with implicit + rune + 3 revealed mods + 1 veiled placeholder -> count = 3.
        let txt = "\
Item Class: Gloves
Rarity: Rare
Test Grip
Vaal Gloves
--------
Energy Shield: 240 (augmented)
--------
Sockets: S S
--------
Item Level: 82
--------
36% increased Armour, Evasion and Energy Shield (rune)
--------
+52 to maximum Energy Shield
85% increased Energy Shield
+35% to Fire Resistance
Desecrated Suffix";
        let parsed = parse_poe2_item(txt, &pdb).expect("parse item");
        let clip_feats = extract_model_features(txt, &parsed);
        let clip_ac = clip_feats
            .iter()
            .find(|(k, _)| k == GBDT_AFFIX_COUNT_FEAT)
            .map(|(_, v)| *v);
        assert_eq!(clip_ac, Some(3.0), "clipboard __affix_count__ must exclude runes & veiled placeholders: {clip_feats:?}");

        // 2. live_surface row with explicit `affix_count: 6` preserves exact 6 even when key_stats has only 2 lines.
        let surf_row = serde_json::json!({
            "base_type": "Vaal Gloves",
            "proj_es": 260.0,
            "sockets": 2,
            "affix_count": 6,
            "key_stats": ["+35% to Fire Resistance", "+28 to Intelligence"],
        });
        let surf_feats = extract_features_from_live_surface_row(&surf_row, "Gloves (INT)");
        let surf_ac = surf_feats
            .iter()
            .find(|(k, _)| k == GBDT_AFFIX_COUNT_FEAT)
            .map(|(_, v)| *v);
        assert_eq!(surf_ac, Some(6.0), "live_surface must preserve real affix_count: {surf_feats:?}");

        // 3. Ange sale excludes (implicit)/(rune)/desecrated placeholders from __affix_count__.
        let sale = AngeSale {
            id: "ac-1".into(),
            time_utc: "2026-12-28T10:00:00Z".into(),
            item_name: "Test Ring".into(),
            base_type: "Amethyst Ring".into(),
            slot_label: "Ring".into(),
            ilvl: 82,
            rarity: "Rare".into(),
            price_amount: 4.0,
            price_currency: "divine".into(),
            price_label: "4d".into(),
            price_div: 4.0,
            mods: vec![
                "+13% to Chaos Resistance (implicit)".into(),
                "+88 to maximum Life".into(),
                "+35% to Fire Resistance".into(),
                "+34% to Cold Resistance".into(),
                "+22% to Chaos Resistance".into(),
            ],
            ..Default::default()
        };
        let ange_ex = extract_ange_sale_example(&sale, epd, &pdb, now_s, true).expect("ange ex");
        let ange_ac = ange_ex
            .example
            .features
            .iter()
            .find(|(k, _)| k == GBDT_AFFIX_COUNT_FEAT)
            .map(|(_, v)| *v);
        assert_eq!(ange_ac, Some(4.0), "ange __affix_count__ must exclude implicits: {:?}", ange_ex.example.features);

        // 4. Fitting a slot never creates an additive ModFactorCurve or unseen_mods entry for __affix_count__.
        let mut examples = Vec::new();
        for i in 0..36 {
            examples.push(SlotTrainingExample {
                base_type: "Vaal Gloves".into(),
                price_ex: if i % 2 == 0 { 10.0 * epd } else { 1.0 * epd },
                features: vec![
                    ("Energy Shield: #".into(), if i % 2 == 0 { 280.0 } else { 80.0 }),
                    ("+#% to Fire Resistance".into(), 35.0),
                    (GBDT_AFFIX_COUNT_FEAT.into(), if i % 2 == 0 { 4.0 } else { 6.0 }),
                ],
                sample_weight: 1.0,
                timestamp_s: now_s,
            });
        }
        let mut model = LocalFactorModel::new("Conquerors of Wraeclast");
        let ov = ModelOverridesFile::default();
        assert!(model.fit_slot_from_examples(&ov, "Gloves (INT)", &examples, now_s) > 0);
        let slot = &model.slots["Gloves (INT)"];
        assert!(
            !slot.mods.contains_key(GBDT_AFFIX_COUNT_FEAT),
            "__affix_count__ must never enter additive ModFactorCurve map"
        );
        assert!(
            slot.gbdt
                .as_ref()
                .is_some_and(|g| g.feature_names.iter().any(|f| f == GBDT_AFFIX_COUNT_FEAT)),
            "GBDT must include __affix_count__"
        );
        let pred = model.predict_item_local(&ov, "Gloves (INT)", "Vaal Gloves", txt, &parsed, epd);
        assert!(
            !pred.unseen_mods.iter().any(|u| u == GBDT_AFFIX_COUNT_FEAT),
            "__affix_count__ must never appear in unseen_mods: {:?}",
            pred.unseen_mods
        );
        assert!(
            !pred.mod_factors.iter().any(|mf| mf.text.contains(GBDT_AFFIX_COUNT_FEAT)),
            "__affix_count__ must never appear in mod_factors: {:?}",
            pred.mod_factors
        );
        // Unmodeled slot early return must also exclude __affix_count__ from unseen_mods.
        let unmodeled = model.predict_item_local(&ov, "Quiver", "Primed Quiver", txt, &parsed, epd);
        assert!(
            !unmodeled.unseen_mods.iter().any(|u| u == GBDT_AFFIX_COUNT_FEAT),
            "unmodeled slot must exclude __affix_count__ from unseen_mods"
        );
    }

    #[test]
    fn k15b_aligned_base_tier_and_ilvl_emitted_across_sources_and_excluded_from_additive_curves() {
        let pdb = Poe2Db::empty();
        let now_s = 1_750_000_000u64;
        let epd = 300.0;

        let expected_ancestral_ratio = base_items_db()
            .base_tier_ratio_by_name("Ancestral Tiara")
            .expect("Ancestral Tiara must have base tier ratio");
        let expected_sorcerous_ratio = base_items_db()
            .base_tier_ratio_by_name("Sorcerous Tiara")
            .expect("Sorcerous Tiara must have base tier ratio");
        assert!(
            expected_ancestral_ratio >= 0.99
                && expected_sorcerous_ratio > 0.5
                && expected_sorcerous_ratio < expected_ancestral_ratio,
            "expected Ancestral ({expected_ancestral_ratio}) >= 0.99 > Sorcerous ({expected_sorcerous_ratio}) > 0.5"
        );

        // 1. Clipboard item emits __base_tier__ and __ilvl__
        let txt = "\
Item Class: Helmets
Rarity: Rare
Spirit Crown
Ancestral Tiara
--------
Energy Shield: 240 (augmented)
--------
Item Level: 82
--------
+55 to maximum Energy Shield
85% increased Energy Shield
+38% to Fire Resistance";
        let parsed = parse_poe2_item(txt, &pdb).expect("parse helmet");
        let clip_feats = extract_model_features(txt, &parsed);
        let clip_bt = clip_feats
            .iter()
            .find(|(k, _)| k == GBDT_BASE_TIER_FEAT)
            .map(|(_, v)| *v);
        let clip_ilvl = clip_feats
            .iter()
            .find(|(k, _)| k == GBDT_ILVL_FEAT)
            .map(|(_, v)| *v);
        assert_eq!(clip_bt, Some(expected_ancestral_ratio));
        assert_eq!(clip_ilvl, Some(82.0));

        // 2. live_surface row emits matching __base_tier__ and __ilvl__
        let surf_row = serde_json::json!({
            "base_type": "Sorcerous Tiara",
            "ilvl": 79,
            "proj_es": 160.0,
            "affix_count": 4,
            "key_stats": ["+38% to Fire Resistance"],
        });
        let surf_feats = extract_features_from_live_surface_row(&surf_row, "Helmet (INT)");
        assert_eq!(
            surf_feats.iter().find(|(k, _)| k == GBDT_BASE_TIER_FEAT).map(|(_, v)| *v),
            Some(expected_sorcerous_ratio)
        );
        assert_eq!(
            surf_feats.iter().find(|(k, _)| k == GBDT_ILVL_FEAT).map(|(_, v)| *v),
            Some(79.0)
        );

        // 3. Ange sale emits matching __base_tier__ and __ilvl__
        let sale = AngeSale {
            id: "bt-ilvl-1".into(),
            time_utc: "2026-12-28T10:00:00Z".into(),
            item_name: "Spirit Crown".into(),
            base_type: "Ancestral Tiara".into(),
            slot_label: "Helmet".into(),
            ilvl: 82,
            rarity: "Rare".into(),
            energy_shield: 240,
            price_amount: 10.0,
            price_currency: "divine".into(),
            price_label: "10d".into(),
            price_div: 10.0,
            mods: vec!["+55 to maximum Energy Shield".into(), "+38% to Fire Resistance".into()],
            ..Default::default()
        };
        let ange_ex = extract_ange_sale_example(&sale, epd, &pdb, now_s, true).expect("ange ex");
        assert_eq!(
            ange_ex.example.features.iter().find(|(k, _)| k == GBDT_BASE_TIER_FEAT).map(|(_, v)| *v),
            Some(expected_ancestral_ratio)
        );
        assert_eq!(
            ange_ex.example.features.iter().find(|(k, _)| k == GBDT_ILVL_FEAT).map(|(_, v)| *v),
            Some(82.0)
        );

        // 4. Fitting a slot registers both in GBDT while strictly excluding both from additive curves,
        //    unseen_mods, and mod_factors LOO.
        let mut examples = Vec::new();
        for i in 0..36 {
            let top = i % 2 == 0;
            examples.push(SlotTrainingExample {
                base_type: if top { "Ancestral Tiara".into() } else { "Sorcerous Tiara".into() },
                price_ex: if top { 12.0 * epd } else { 1.0 * epd },
                features: vec![
                    ("Energy Shield: #".into(), if top { 260.0 } else { 140.0 }),
                    ("+#% to Fire Resistance".into(), 38.0),
                    (GBDT_AFFIX_COUNT_FEAT.into(), 4.0),
                    (GBDT_BASE_TIER_FEAT.into(), if top { expected_ancestral_ratio } else { expected_sorcerous_ratio }),
                    (GBDT_ILVL_FEAT.into(), if top { 82.0 } else { 75.0 }),
                ],
                sample_weight: 1.0,
                timestamp_s: now_s,
            });
        }
        let mut model = LocalFactorModel::new("Conquerors of Wraeclast");
        let ov = ModelOverridesFile::default();
        assert!(model.fit_slot_from_examples(&ov, "Helmet (INT)", &examples, now_s) > 0);
        let slot = &model.slots["Helmet (INT)"];
        for feat in [GBDT_BASE_TIER_FEAT, GBDT_ILVL_FEAT] {
            assert!(
                !slot.mods.contains_key(feat),
                "{feat} must never enter additive ModFactorCurve map"
            );
            assert!(
                slot.gbdt
                    .as_ref()
                    .is_some_and(|g| g.feature_names.iter().any(|f| f == feat)),
                "GBDT must register {feat}"
            );
        }
        let pred = model.predict_item_local(&ov, "Helmet (INT)", "Ancestral Tiara", txt, &parsed, epd);
        let unmodeled = model.predict_item_local(&ov, "Quiver", "Primed Quiver", txt, &parsed, epd);
        for feat in [GBDT_BASE_TIER_FEAT, GBDT_ILVL_FEAT] {
            assert!(!pred.unseen_mods.iter().any(|u| u == feat), "{feat} must not appear in unseen_mods");
            assert!(!pred.mod_factors.iter().any(|mf| mf.text.contains(feat)), "{feat} must not appear in mod_factors");
            assert!(!unmodeled.unseen_mods.iter().any(|u| u == feat), "{feat} must not appear in unmodeled unseen_mods");
        }
    }

    #[test]
    fn k13_predict_item_local_scalar_is_bit_exact_and_faster_than_full_loo() {
        let epd = 250.0;
        let now_s = 1_750_000_000u64;
        let mut model = LocalFactorModel::new("Conquerors of Wraeclast");
        let empty_ov = ModelOverridesFile::default();

        // 1. GBDT + hybrid slot (`>= 60` examples -> trains SlotGbdtModel AND additive curves)
        let mut gbdt_examples = Vec::new();
        for i in 0..80 {
            let es = 120.0 + (i as f64) * 3.0;
            let flat = 30.0 + (i % 30) as f64;
            let pct = 50.0 + (i % 45) as f64;
            let fire = 20.0 + (i % 25) as f64;
            let cold = 18.0 + (i % 24) as f64;
            let intel = 15.0 + (i % 18) as f64;
            let socks = if i % 3 == 0 { 2.0 } else { 1.0 };
            let price_div = (0.2 + (es / 180.0).powi(3) * socks * (1.0 + fire / 100.0)).max(0.05);
            gbdt_examples.push(SlotTrainingExample {
                base_type: "Vaal Gloves".into(),
                price_ex: price_div * epd,
                features: vec![
                    ("Energy Shield: #".into(), es),
                    ("Rune Sockets: #".into(), socks),
                    ("+# to maximum Energy Shield".into(), flat),
                    ("#% increased Energy Shield".into(), pct),
                    ("+#% to Fire Resistance".into(), fire),
                    ("+#% to Cold Resistance".into(), cold),
                    ("+# to Intelligence".into(), intel),
                    (GBDT_AFFIX_COUNT_FEAT.into(), 5.0),
                ],
                sample_weight: 1.0,
                timestamp_s: now_s,
            });
        }
        assert!(model.fit_slot_from_examples(&empty_ov, "Gloves (INT)", &gbdt_examples, now_s) > 0);
        assert!(model.slots["Gloves (INT)"].gbdt.is_some(), "Gloves (INT) must train GBDT");

        // 2. Additive-only slot (`< 60` examples -> pure additive path, no GBDT)
        let mut add_examples = Vec::new();
        for i in 0..20 {
            add_examples.push(SlotTrainingExample {
                base_type: "Gold Ring".into(),
                price_ex: (0.4 + (i as f64) * 0.25) * epd,
                features: vec![
                    ("+# to maximum Life".into(), 40.0 + (i as f64) * 2.0),
                    ("+#% to Fire Resistance".into(), 20.0 + (i as f64)),
                    ("#% increased Rarity of Items found".into(), 10.0 + (i as f64) * 0.5),
                ],
                sample_weight: 1.0,
                timestamp_s: now_s,
            });
        }
        assert!(model.fit_slot_from_examples(&empty_ov, "Ring", &add_examples, now_s) > 0);
        assert!(model.slots["Ring"].gbdt.is_none(), "Ring (<60 examples) must use additive-only path");

        // 3. Overrides with base multiplier, mod multiplier, AND synergy rule
        let mut custom_ov = ModelOverridesFile::default();
        custom_ov
            .slot_base_mult
            .entry("Gloves (INT)".into())
            .or_default()
            .insert("Vaal Gloves".into(), 1.35);
        custom_ov
            .mod_mult_overrides
            .entry("Gloves (INT)".into())
            .or_default()
            .insert("+#% to Fire Resistance".into(), 1.22);
        let mut min_feats = BTreeMap::new();
        min_feats.insert("Energy Shield: #".into(), 200.0);
        min_feats.insert("Rune Sockets: #".into(), 2.0);
        custom_ov.synergy_rules.push(SynergyOverride {
            slot: "Gloves (INT)".into(),
            required_mods: vec!["+#% to Fire Resistance".into()],
            base_type_contains: Some("Vaal".into()),
            min_features: min_feats,
            max_features: BTreeMap::new(),
            multiplier: 1.40,
            note: "test synergy".into(),
        });

        let gloves_txt = "\
Item Class: Gloves
Rarity: Rare
Miracle Grip
Vaal Gloves
--------
Energy Shield: 265 (augmented)
--------
Sockets: S S
--------
Item Level: 82
--------
+52 to maximum Energy Shield
84% increased Energy Shield
+38% to Fire Resistance
+34% to Cold Resistance
+26 to Intelligence";
        let gloves_parsed =
            poe2_craft_solver::parse_poe2_item(gloves_txt, &Poe2Db::default()).expect("parse gloves");

        let ring_txt = "\
Item Class: Rings
Rarity: Rare
Sol Band
Gold Ring
--------
Item Level: 80
--------
+68 to maximum Life
+32% to Fire Resistance
16% increased Rarity of Items found";
        let ring_parsed =
            poe2_craft_solver::parse_poe2_item(ring_txt, &Poe2Db::default()).expect("parse ring");

        let cases: &[(&str, &ModelOverridesFile, &str, &str, &str, &ParsedItem)] = &[
            ("gbdt_plain", &empty_ov, "Gloves (INT)", "Vaal Gloves", gloves_txt, &gloves_parsed),
            ("gbdt_overrides", &custom_ov, "Gloves (INT)", "Vaal Gloves", gloves_txt, &gloves_parsed),
            ("additive_only", &empty_ov, "Ring", "Gold Ring", ring_txt, &ring_parsed),
            ("unmodeled_slot", &empty_ov, "Quiver", "Primed Quiver", ring_txt, &ring_parsed),
        ];

        for &(label, ov, slot, base, txt, parsed) in cases {
            let full = model.predict_item_local(ov, slot, base, txt, parsed, epd);
            let fast = model.predict_item_local_fast(ov, slot, base, txt, parsed, epd);
            let scalar = model.predict_item_local_scalar(ov, slot, base, txt, parsed, epd);

            assert_eq!(
                fast.price_div.to_bits(),
                full.price_div.to_bits(),
                "{label}: fast.price_div must be bit-exact to full.price_div"
            );
            assert_eq!(
                scalar.to_bits(),
                full.price_div.to_bits(),
                "{label}: scalar must be bit-exact to full.price_div"
            );
            assert_eq!(
                fast.price_ex.to_bits(),
                full.price_ex.to_bits(),
                "{label}: fast.price_ex must be bit-exact to full.price_ex"
            );
            assert_eq!(
                fast.low_div.to_bits(),
                full.low_div.to_bits(),
                "{label}: fast.low_div must be bit-exact"
            );
            assert_eq!(
                fast.high_div.to_bits(),
                full.high_div.to_bits(),
                "{label}: fast.high_div must be bit-exact"
            );
            assert_eq!(fast.confidence, full.confidence, "{label}: confidence must match");
            assert!(fast.mod_factors.is_empty(), "{label}: fast path must skip mod_factors");
        }

        // Latency sanity assertion: scalar path skips N_features LOO GBDT passes and must stay
        // sub-millisecond and at least as fast as full LOO `predict_item_local` (take min across
        // 5 short trials so parallel `cargo test` OS scheduling spikes never cause flakes).
        let iters = 300u32;
        let mut best_full_ns = u128::MAX;
        let mut best_scalar_ns = u128::MAX;
        for _ in 0..5 {
            let t_full = std::time::Instant::now();
            let mut sink_full = 0.0_f64;
            for _ in 0..iters {
                sink_full += model
                    .predict_item_local(
                        &custom_ov,
                        "Gloves (INT)",
                        "Vaal Gloves",
                        gloves_txt,
                        &gloves_parsed,
                        epd,
                    )
                    .price_div;
            }
            best_full_ns = best_full_ns.min(t_full.elapsed().as_nanos());

            let t_scalar = std::time::Instant::now();
            let mut sink_scalar = 0.0_f64;
            for _ in 0..iters {
                sink_scalar += model.predict_item_local_scalar(
                    &custom_ov,
                    "Gloves (INT)",
                    "Vaal Gloves",
                    gloves_txt,
                    &gloves_parsed,
                    epd,
                );
            }
            best_scalar_ns = best_scalar_ns.min(t_scalar.elapsed().as_nanos());
            assert_eq!(sink_scalar.to_bits(), sink_full.to_bits());
        }
        let avg_scalar_us = (best_scalar_ns as f64) / (f64::from(iters) * 1000.0);
        assert!(
            avg_scalar_us < 500.0,
            "predict_item_local_scalar avg {avg_scalar_us:.1}us exceeded 500us budget"
        );
        assert!(
            best_scalar_ns < best_full_ns,
            "predict_item_local_scalar ({best_scalar_ns}ns) must be faster than full LOO predict_item_local ({best_full_ns}ns)"
        );
    }

    #[test]
    fn trade2_bracketed_properties_and_live_cpd_and_corrupted_filtering() {
        // 1. Bracketed Trade2 properties (`[Quality]`, `[Spirit]`, `[EnergyShield|Energy Shield]`)
        let sceptre_json = serde_json::json!({
            "baseType": "Rattling Sceptre",
            "frameType": 2,
            "ilvl": 82,
            "properties": [
                {"name": "[Quality]", "values": [["+20%", 1]]},
                {"name": "[Spirit]", "values": [["168", 1]]}
            ],
            "explicitMods": ["+4 to Level of all Minion Skills"]
        });
        let (stxt, sparsed) =
            parsed_item_from_trade2_json(&sceptre_json, "Sceptre").expect("parse sceptre");
        assert_eq!(sparsed.quality, 20);
        assert!(
            stxt.contains("Spirit: 168 (augmented)"),
            "expected stripped [Spirit] header, got: {stxt}"
        );
        let sfeats = extract_model_features(&stxt, &sparsed);
        assert!(
            sfeats
                .iter()
                .any(|(k, v)| k == "+# to Spirit" && (*v - 168.0).abs() < 1e-6),
            "expected +168 Spirit feature, got {sfeats:?}"
        );

        let robe_json = serde_json::json!({
            "baseType": "Vile Robe",
            "frameType": 2,
            "ilvl": 82,
            "properties": [
                {"name": "[Quality]", "values": [["+28%", 1]]},
                {"name": "[EnergyShield|Energy Shield]", "values": [["950", 1]]}
            ],
            "explicitMods": ["90% increased Energy Shield"]
        });
        let (rtxt, rparsed) =
            parsed_item_from_trade2_json(&robe_json, "Body Armour (INT)").expect("parse robe");
        assert_eq!(rparsed.quality, 28);
        assert_eq!(rparsed.energy_shield, 950);
        let rfeats = extract_model_features(&rtxt, &rparsed);
        assert!(
            rfeats
                .iter()
                .any(|(k, v)| k == "Quality: +#%" && (*v - 28.0).abs() < 1e-6),
            "expected Quality: +#% = 28.0, got {rfeats:?}"
        );

        // 2. Live chaos_per_div conversion vs legacy 25.0 fallback
        let ex_live = currency_to_ex_with_cpd(10.0, "chaos", 360.0, 18.0).unwrap();
        assert!((ex_live - 200.0).abs() < 1e-6, "expected 200 ex, got {ex_live}");
        let ex_fb = currency_to_ex(10.0, "chaos", 360.0).unwrap();
        assert!((ex_fb - 144.0).abs() < 1e-6, "expected 144 ex fallback, got {ex_fb}");

        // 3. load_market_sources filters corrupted & >1000d troll rows from live_comps_ingested
        //    and applies ange_sales.json chaos_per_div cleanly.
        let dir = TestDir::new("lc-filter-cpd");
        let ange = serde_json::json!({
            "schema_version": 1,
            "fetched_at_utc": "2026-12-29T00:00:00Z",
            "fetched_at_epoch_s": now_epoch_secs(),
            "league": "Conquerors of Wraeclast",
            "chaos_per_div": 18.0,
            "ex_per_div": 360.0,
            "sales": []
        });
        fs::write(dir.0.join("ange_sales.json"), serde_json::to_string(&ange).unwrap()).unwrap();
        let rows = [
            serde_json::json!({
                "schema_version": 1,
                "id": "t1",
                "ingested_at_utc": "2026-12-29T00:00:00Z",
                "league": "Conquerors of Wraeclast",
                "slot_key": "Ring",
                "query_hash": "q1",
                "price_amount": 1.0,
                "price_currency": "chaos",
                "listing": {},
                "item": {"baseType": "Amethyst Ring", "frameType": 2, "ilvl": 80, "explicitMods": ["+20 to Strength"]}
            }),
            serde_json::json!({
                "schema_version": 1,
                "id": "t2",
                "ingested_at_utc": "2026-12-29T00:00:00Z",
                "league": "Conquerors of Wraeclast",
                "slot_key": "Ring",
                "query_hash": "q2",
                "price_amount": 5.0,
                "price_currency": "divine",
                "listing": {},
                "item": {"baseType": "Amethyst Ring", "frameType": 2, "ilvl": 80, "corrupted": true, "explicitMods": ["+20 to Strength"]}
            }),
            serde_json::json!({
                "schema_version": 1,
                "id": "t3",
                "ingested_at_utc": "2026-12-29T00:00:00Z",
                "league": "Conquerors of Wraeclast",
                "slot_key": "Ring",
                "query_hash": "q3",
                "price_amount": 5000.0,
                "price_currency": "divine",
                "listing": {},
                "item": {"baseType": "Amethyst Ring", "frameType": 2, "ilvl": 80, "explicitMods": ["+20 to Strength"]}
            }),
        ];
        fs::write(
            dir.0.join("live_comps_ingested.jsonl"),
            rows.iter().map(|v| serde_json::to_string(v).unwrap()).collect::<Vec<_>>().join("\n"),
        )
        .unwrap();
        let src = load_market_sources(&dir.0, Some("Conquerors of Wraeclast"), 360.0, &Poe2Db::default(), now_epoch_secs());
        let ring_exs = &src.non_ange_by_slot["Ring"];
        assert_eq!(ring_exs.len(), 1, "corrupted and >1000d rows must be skipped");
        assert!(
            (ring_exs[0].example.price_ex - 20.0).abs() < 1e-6,
            "1c at cpd=18, epd=360 must equal 20 ex, got {}",
            ring_exs[0].example.price_ex
        );
    }

    #[test]
    fn extract_model_features_splits_plus_joined_and_all_caps_hybrid_mods_and_preserves_affix_count() {
        let pdb = Poe2Db::empty();
        // Real Ctrl+Alt+C rare with a 2-line hybrid Prefix (`41% increased Energy Shield` + `+45 to maximum Life`)
        let ctrl_alt_c_item = "\
Item Class: Gloves
Rarity: Rare
Grim Clutches
Sirenscale Gloves
--------
Quality: +20% (augmented)
Energy Shield: 240 (augmented)
--------
Item Level: 82
--------
{ Prefix Modifier \"Unassailable\" (Tier: 1) }
+52(48-55) to maximum Energy Shield
{ Prefix Modifier \"Exalted\" (Tier: 2) }
41(38-44)% increased Energy Shield
+45(42-48) to maximum Life
{ Suffix Modifier \"of the Kiln\" (Tier: 1) }
+42(40-45)% to Fire Resistance";

        let parsed = parse_poe2_item(ctrl_alt_c_item, &pdb).expect("parse Ctrl+Alt+C hybrid");
        assert_eq!(parsed.mods.len(), 3, "hybrid mod must stay 1 ParsedMod");
        assert!(
            parsed.mods[1].text.contains(" + "),
            "parser joins 2-line hybrid with ' + ': {}",
            parsed.mods[1].text
        );

        let feats = extract_model_features(ctrl_alt_c_item, &parsed);
        let find_feat = |needle: &str| -> Option<f64> {
            feats
                .iter()
                .find(|(k, _)| k.eq_ignore_ascii_case(needle))
                .map(|(_, v)| *v)
        };
        assert_eq!(
            find_feat("#% increased Energy Shield"),
            Some(41.0),
            "must extract first hybrid component: {feats:?}"
        );
        assert_eq!(
            find_feat("+# to maximum Life"),
            Some(45.0),
            "must extract second hybrid component: {feats:?}"
        );
        assert!(
            !feats.iter().any(|(k, _)| k.contains(" + ")),
            "must never emit unseen compound ' + ' feature key: {feats:?}"
        );
        assert_eq!(
            find_feat(GBDT_AFFIX_COUNT_FEAT),
            Some(3.0),
            "explicit_affix_count must count per ParsedMod (3), NOT per sub-line (4): {feats:?}"
        );

        // Also test ALL-CAPS 2-line hybrid (as produced by WinRT F8 OCR)
        let mut parsed_caps = parsed.clone();
        parsed_caps.mods[1].text = "41% INCREASED ENERGY SHIELD + +45 TO MAXIMUM LIFE".to_string();
        let feats_caps = extract_model_features(ctrl_alt_c_item, &parsed_caps);
        assert!(
            feats_caps
                .iter()
                .any(|(k, v)| k.eq_ignore_ascii_case("#% increased Energy Shield") && (*v - 41.0).abs() < 1e-6),
            "ALL-CAPS hybrid must split ES component: {feats_caps:?}"
        );
        assert!(
            feats_caps
                .iter()
                .any(|(k, v)| k.eq_ignore_ascii_case("+# to maximum Life") && (*v - 45.0).abs() < 1e-6),
            "ALL-CAPS hybrid must split Life component: {feats_caps:?}"
        );

        // Train a real SlotFactorModel (ModFactorCurve + GBDT) on single-line Trade2 features and
        // verify BOTH Ctrl+Alt+C hybrid and ALL-CAPS hybrid price identically & match Life cleanly
        // while skipping redundant `#% increased Energy Shield` on ES header!
        let now_s = now_epoch_secs();
        let mut model = LocalFactorModel::new("Conquerors of Wraeclast");
        let mut examples: Vec<SlotTrainingExample> = Vec::new();
        for i in 0..48usize {
            let es = 180.0 + (i % 6) as f64 * 20.0;
            let has_life = i % 2 == 0;
            let life = if has_life { 45.0 + (i % 3) as f64 * 10.0 } else { 0.0 };
            let fire = 35.0 + (i % 4) as f64 * 3.0;
            let mut ex_feats = vec![
                ("Energy Shield: #".to_string(), es),
                ("+#% to Fire Resistance".to_string(), fire),
                (GBDT_AFFIX_COUNT_FEAT.to_string(), 3.0),
            ];
            if has_life {
                ex_feats.push(("+# to maximum Life".to_string(), life));
            }
            let price_ex = 120.0 * (es / 200.0).powf(1.5) * if has_life { 2.4 } else { 1.0 };
            examples.push(SlotTrainingExample {
                base_type: "Sirenscale Gloves".to_string(),
                price_ex,
                timestamp_s: now_s.saturating_sub(60),
                features: ex_feats,
                sample_weight: 1.0,
            });
        }
        let overrides = ModelOverridesFile::default();
        model.fit_slot_from_examples(&overrides, "Gloves (INT)", &examples, now_s);

        // Single-line baseline with exact same stats (no hybrid)
        let mut parsed_no_life = parsed.clone();
        parsed_no_life.mods[1].text = "41% increased Energy Shield".to_string();

        let pred_hybrid = model.predict_item_local(
            &overrides,
            &parsed.slot_key,
            &parsed.base_type,
            ctrl_alt_c_item,
            &parsed,
            250.0,
        );
        let pred_caps = model.predict_item_local(
            &overrides,
            &parsed_caps.slot_key,
            &parsed_caps.base_type,
            ctrl_alt_c_item,
            &parsed_caps,
            250.0,
        );
        let pred_no_life = model.predict_item_local(
            &overrides,
            &parsed_no_life.slot_key,
            &parsed_no_life.base_type,
            ctrl_alt_c_item,
            &parsed_no_life,
            250.0,
        );

        assert!(
            pred_hybrid.price_div > pred_no_life.price_div * 1.4,
            "hybrid Life component must lift price over ES-only: hybrid={:.3}d vs no_life={:.3}d, unseen={:?}",
            pred_hybrid.price_div,
            pred_no_life.price_div,
            pred_hybrid.unseen_mods
        );
        assert!(
            (pred_hybrid.price_div - pred_caps.price_div).abs() < 1e-6,
            "ALL-CAPS hybrid must score identically to mixed-case hybrid: {:.4}d vs {:.4}d",
            pred_hybrid.price_div,
            pred_caps.price_div
        );
        assert!(
            pred_hybrid.unseen_mods.is_empty(),
            "redundant ES% skipped & Life matched -> zero unseen mods, got: {:?}",
            pred_hybrid.unseen_mods
        );
    }

    #[test]
    fn k33_ctrl_alt_c_catalyst_scaled_mod_values_rift_eye_and_chimeric_knuckle() {
        let pdb = Poe2Db::empty();
        // Exact live Ctrl+Alt+C texts from Rift Eye (Q40% vs Q60%) and Chimeric Knuckle (Q40% vs Q60%)
        let rift_eye_q40 = "\
Item Class: Rings
Rarity: Rare
Rift Eye
Breach Ring
--------
Quality (Minion Modifiers): +40% (augmented)
--------
Requires: Level 64
--------
Item Level: 80
--------
{ Implicit Modifier }
+20% to Maximum Quality
--------
{ Prefix Modifier \"Annealed\" (Tier: 4) — Damage, Physical, Attack }
Adds 9(6-10) to 16(12-17) Physical Damage to Attacks
{ Prefix Modifier \"Smiting\" (Tier: 1) — Damage, Elemental, Lightning }
38(35-40)% increased Lightning Damage
{ Prefix Modifier \"Conspirator's\" (Tier: 1) — Damage, Minion — 40% Increased }
Minions deal 21(19-21)% increased Damage
{ Suffix Modifier \"of Puncturing\" (Tier: 1) — Minion, Critical — 40% Increased }
Minions have 36(29-36)% increased Critical Hit Chance
{ Suffix Modifier \"of Control\" (Tier: 1) — Attack, Caster, Speed, Minion — 40% Increased }
Minions have 10(9-10)% increased Attack and Cast Speed
{ Suffix Modifier \"of the Remora\" (Tier: 1) — Life, Physical, Attack }
Leech 7.59(7-7.9)% of Physical Attack Damage as Life";

        let rift_eye_q60 = "\
Item Class: Rings
Rarity: Rare
Rift Eye
Breach Ring
--------
Quality (Minion Modifiers): +60% (augmented)
--------
Requires: Level 64
--------
Item Level: 80
--------
{ Implicit Modifier }
+20% to Maximum Quality
--------
{ Fractured Crafted Prefix Modifier \"Breachlord's\" (Tier: 1) }
+20% to Maximum Quality — Unscalable Value
{ Prefix Modifier \"Annealed\" (Tier: 4) — Damage, Physical, Attack }
Adds 9(6-10) to 16(12-17) Physical Damage to Attacks
{ Prefix Modifier \"Conspirator's\" (Tier: 1) — Damage, Minion — 60% Increased }
Minions deal 21(19-21)% increased Damage
{ Suffix Modifier \"of Puncturing\" (Tier: 1) — Minion, Critical — 60% Increased }
Minions have 36(29-36)% increased Critical Hit Chance
{ Suffix Modifier \"of Control\" (Tier: 1) — Attack, Caster, Speed, Minion — 60% Increased }
Minions have 10(9-10)% increased Attack and Cast Speed
{ Suffix Modifier \"of the Remora\" (Tier: 1) — Life, Physical, Attack }
Leech 7.59(7-7.9)% of Physical Attack Damage as Life
--------
Fractured Item";

        let chimeric_q40 = "\
Item Class: Rings
Rarity: Rare
Chimeric Knuckle
Breach Ring
--------
Quality (Minion Modifiers): +40% (augmented)
--------
Item Level: 81
--------
{ Implicit Modifier }
+20% to Maximum Quality
--------
{ Prefix Modifier \"Conspirator's\" (Tier: 1) — Damage, Minion — 40% Increased }
Minions deal 21(19-21)% increased Damage
{ Suffix Modifier \"of Management\" (Tier: 1) — Attack, Caster, Speed, Minion — 40% Increased }
Minions have 8(7-8)% increased Attack and Cast Speed
{ Suffix Modifier \"of Devastation\" (Tier: 1) — Damage, Minion, Critical — 40% Increased }
Minions have 25(21-25)% increased Critical Damage Bonus";

        let chimeric_q60 = chimeric_q40
            .replace("+40% (augmented)", "+60% (augmented)")
            .replace("40% Increased", "60% Increased");

        // Plain Ctrl+C / Trade2 already-scaled version of Rift Eye Q60% (must NEVER double-scale!)
        let rift_eye_q60_plain = "\
Item Class: Rings
Rarity: Rare
Rift Eye
Breach Ring
--------
Quality (Minion Modifiers): +60% (augmented)
--------
Item Level: 80
--------
+20% to Maximum Quality (implicit)
--------
+20% to Maximum Quality (fractured) (crafted)
Adds 9 to 16 Physical Damage to Attacks
Minions deal 33% increased Damage
Minions have 57% increased Critical Hit Chance
Minions have 16% increased Attack and Cast Speed
Leech 7.59% of Physical Attack Damage as Life
--------
Fractured Item";

        let find = |feats: &[(String, f64)], key: &str| -> f64 {
            feats
                .iter()
                .find(|(k, _)| k.eq_ignore_ascii_case(key))
                .map(|(_, v)| *v)
                .unwrap_or_else(|| panic!("missing feature '{key}' in {feats:?}"))
        };

        let p_re40 = parse_poe2_item(rift_eye_q40, &pdb).unwrap();
        let f_re40 = extract_model_features(rift_eye_q40, &p_re40);
        assert_eq!(find(&f_re40, "Minions deal #% increased Damage"), 29.0);
        assert_eq!(find(&f_re40, "Minions have #% increased Critical Hit Chance"), 50.0);
        assert_eq!(find(&f_re40, "Minions have #% increased Attack and Cast Speed"), 14.0);

        let p_re60 = parse_poe2_item(rift_eye_q60, &pdb).unwrap();
        let f_re60 = extract_model_features(rift_eye_q60, &p_re60);
        assert_eq!(find(&f_re60, "Minions deal #% increased Damage"), 33.0);
        assert_eq!(find(&f_re60, "Minions have #% increased Critical Hit Chance"), 57.0);
        assert_eq!(find(&f_re60, "Minions have #% increased Attack and Cast Speed"), 16.0);

        // Plain Ctrl+C / Trade2 must match Ctrl+Alt+C identically with ZERO double-scaling.
        let p_re60_plain = parse_poe2_item(rift_eye_q60_plain, &pdb).unwrap();
        let f_re60_plain = extract_model_features(rift_eye_q60_plain, &p_re60_plain);
        assert_eq!(find(&f_re60_plain, "Minions deal #% increased Damage"), 33.0);
        assert_eq!(find(&f_re60_plain, "Minions have #% increased Critical Hit Chance"), 57.0);
        assert_eq!(find(&f_re60_plain, "Minions have #% increased Attack and Cast Speed"), 16.0);

        let p_ck40 = parse_poe2_item(chimeric_q40, &pdb).unwrap();
        let f_ck40 = extract_model_features(chimeric_q40, &p_ck40);
        assert_eq!(find(&f_ck40, "Minions deal #% increased Damage"), 29.0);
        assert_eq!(find(&f_ck40, "Minions have #% increased Attack and Cast Speed"), 11.0);
        assert_eq!(find(&f_ck40, "Minions have #% increased Critical Damage Bonus"), 35.0);

        let p_ck60 = parse_poe2_item(&chimeric_q60, &pdb).unwrap();
        let f_ck60 = extract_model_features(&chimeric_q60, &p_ck60);
        assert_eq!(find(&f_ck60, "Minions deal #% increased Damage"), 33.0);
        assert_eq!(find(&f_ck60, "Minions have #% increased Attack and Cast Speed"), 12.0);
        assert_eq!(find(&f_ck60, "Minions have #% increased Critical Damage Bonus"), 40.0);

        // Decimal stats scale proportionally (not floored to integer) & IEEE-754 20 * 1.15 == 23
        // & `Adds 5 to 11` at 20% scales each endpoint (6 to 13 -> 9.5, not 9.0)!
        let edge_item = "\
Item Class: Rings
Rarity: Rare
Edge Loop
Gold Ring
--------
Item Level: 80
--------
{ Prefix Modifier \"\" (Tier: 1) — Life — 40% Increased }
Regenerate 7.5(6.5-8.0) Life per second
{ Prefix Modifier \"\" (Tier: 1) — Physical, Attack — 20% Increased }
Adds 5(4-6) to 11(10-12) Physical Damage to Attacks
{ Suffix Modifier \"\" (Tier: 1) — Fire, Resistance — 15% Increased }
+20(18-22)% to Fire Resistance";
        let p_edge = parse_poe2_item(edge_item, &pdb).unwrap();
        let f_edge = extract_model_features(edge_item, &p_edge);
        assert!((find(&f_edge, "Regenerate # Life per second") - 10.5).abs() < 1e-6);
        assert!((find(&f_edge, "Adds # to # Physical Damage to Attacks") - 9.5).abs() < 1e-6);
        assert_eq!(find(&f_edge, "+#% to Fire Resistance"), 23.0);

        // Synth upgrading Ctrl+Alt+C Q40% -> Q60% scales from base (21 -> 33), NEVER double-scaling (29 -> 46)!
        let synth_q60 = crate::craft_advisor::synth::set_catalyst_quality_with_db(
            rift_eye_q40,
            &p_re40,
            60,
            "Minion Modifiers",
            None,
        );
        assert!(
            synth_q60.contains("Minions deal 33% increased Damage")
                && synth_q60.contains("Minions have 57% increased Critical Hit Chance")
                && synth_q60.contains("Minions have 16% increased Attack and Cast Speed"),
            "synth Q40->Q60 from Ctrl+Alt+C must scale from base rolls without double-scaling:\n{synth_q60}"
        );
    }

    #[test]
    fn k36_unrevealed_forgemark_and_bloodmark_placeholders_excluded_from_features_and_affix_count() {
        let pdb = Poe2Db::empty();
        // Exact Dusk Knuckle progression (line 965 -> 966 -> 967 -> 968) + Loath Guardian (line 931)
        let dusk_968 = "\
Item Class: Gloves
Rarity: Rare
Dusk Knuckle
Vaal Gloves
--------
Energy Shield: 51
--------
Requires: Level 75, 90 (augmented) Int
--------
Item Level: 81
--------
{ Prefix Modifier \"Arcing\" (Tier: 4) — Damage, Elemental, Lightning, Attack }
Adds 2(1-2) to 34(33-40) Lightning damage to Attacks
{ Prefix Modifier \"\" (Tier: 1) }
Greater Forgemark — Unscalable Value
{ Prefix Modifier \"Scorching\" (Tier: 4) — Damage, Elemental, Fire, Attack }
Adds 15(11-16) to 26(21-26) Fire damage to Attacks
{ Suffix Modifier \"of Dueling\" (Tier: 1) — Attack }
+2 to Level of all Melee Skills
{ Suffix Modifier \"\" (Tier: 1) }
Greater Forgemark — Unscalable Value
{ Crafted Suffix Modifier \"of Fury\" (Tier: 1) — Damage, Critical }
27(25-29)% increased Critical Damage Bonus";

        let loath_931 = "\
Item Class: Body Armours
Rarity: Rare
Loath Guardian
Vile Robe
--------
Quality: +20% (augmented)
Energy Shield: 793 (augmented)
--------
Sockets: S S S
--------
Item Level: 81
--------
54% increased Armour, Evasion and Energy Shield (rune)
--------
{ Prefix Modifier \"Unfaltering\" (Tier: 1) — Energy Shield }
102(101-110)% increased Energy Shield
{ Desecrated Prefix Modifier \"Incandescent\" (Tier: 2) — Energy Shield }
+87(81-90) to maximum Energy Shield
{ Prefix Modifier \"\" (Tier: 1) }
Greater Forgemark — Unscalable Value
{ Suffix Modifier \"of Suffusion\" (Tier: 1) — Energy Shield }
26(24-27)% increased Energy Shield Recharge Rate
{ Suffix Modifier \"of the Virtuoso\" (Tier: 1) — Attribute }
+31(31-33) to Intelligence
{ Suffix Modifier \"\" (Tier: 1) }
Greater Forgemark — Unscalable Value";

        for (label, txt, expected_real_affixes) in [
            ("Dusk Knuckle 968", dusk_968, 4.0),
            ("Loath Guardian 931", loath_931, 4.0),
        ] {
            let parsed = parse_poe2_item(txt, &pdb).unwrap();
            let feats = extract_model_features(txt, &parsed);
            assert!(
                !feats
                    .iter()
                    .any(|(k, _)| k.to_ascii_lowercase().contains("forgemark")),
                "{label}: Greater Forgemark placeholder must NEVER be emitted as a feature: {feats:?}"
            );
            let ac = feats
                .iter()
                .find(|(k, _)| k == GBDT_AFFIX_COUNT_FEAT)
                .map(|(_, v)| *v)
                .unwrap_or(-1.0);
            assert_eq!(
                ac, expected_real_affixes,
                "{label}: __affix_count__ must exclude unrevealed Forgemark placeholders (got {ac})"
            );
        }

        // Live-surface training row with `Greater Forgemark` / `Bloodmarked by Eldra` must also drop
        // placeholders and deduct them from `affix_count`.
        let surface_row = serde_json::json!({
            "base_type": "Vile Robe",
            "proj_es": 793,
            "sockets": 3,
            "ilvl": 81,
            "affix_count": 6,
            "key_stats": [
                "+31 to Intelligence",
                "Greater Forgemark — Unscalable Value",
                "Bloodmarked by Eldra"
            ]
        });
        let s_feats = extract_features_from_live_surface_row(&surface_row, "Body Armour (INT)");
        assert!(
            !s_feats.iter().any(|(k, _)| {
                let low = k.to_ascii_lowercase();
                low.contains("forgemark") || low.contains("bloodmark")
            }),
            "live_surface ingestion must exclude Forgemark/Bloodmark placeholders: {s_feats:?}"
        );
        let s_ac = s_feats
            .iter()
            .find(|(k, _)| k == GBDT_AFFIX_COUNT_FEAT)
            .map(|(_, v)| *v)
            .unwrap_or(-1.0);
        assert_eq!(s_ac, 4.0, "live_surface affix_count must deduct 2 skipped placeholders");
    }

    #[test]
    fn k52_local_model_affix_count_and_rare_feature_guard_and_k44_over_quality_features() {
        let pdb = Poe2Db::empty();
        let now_s = 1_750_000_000u64;
        let epd = 250.0;

        // 1. k52: 4-mod vs 6-mod confounded Amulet training data + 3-sample rare feature
        let mut examples = Vec::new();
        for i in 0..24 {
            examples.push(SlotTrainingExample {
                base_type: "Solar Amulet".to_string(),
                price_ex: 8.0 * epd,
                features: vec![
                    ("+# to Spirit".to_string(), 45.0 + (i % 4) as f64),
                    ("+# to Level of all Spell Skills".to_string(), 4.0),
                    (GBDT_AFFIX_COUNT_FEAT.to_string(), 4.0),
                ],
                sample_weight: 1.0,
                timestamp_s: now_s,
            });
            examples.push(SlotTrainingExample {
                base_type: "Solar Amulet".to_string(),
                price_ex: 80.0 * epd,
                features: vec![
                    ("+# to Spirit".to_string(), 45.0 + (i % 4) as f64),
                    ("+# to Level of all Spell Skills".to_string(), 4.0),
                    (GBDT_AFFIX_COUNT_FEAT.to_string(), 6.0),
                ],
                sample_weight: 1.0,
                timestamp_s: now_s,
            });
        }
        for _ in 0..3 {
            examples.push(SlotTrainingExample {
                base_type: "Gold Amulet".to_string(),
                price_ex: 200.0 * epd,
                features: vec![
                    ("+# to Spirit".to_string(), 50.0),
                    ("Aura Skills have #% increased Magnitudes".to_string(), 12.0),
                    (GBDT_AFFIX_COUNT_FEAT.to_string(), 6.0),
                ],
                sample_weight: 1.0,
                timestamp_s: now_s,
            });
        }

        let mut model = LocalFactorModel::new("Conquerors of Wraeclast");
        let ov = ModelOverridesFile::default();
        model.fit_slot_from_examples(&ov, "Amulet", &examples, now_s);

        let base_4 = "\
Item Class: Amulets
Rarity: Rare
Brimstone Charm
Solar Amulet
--------
Item Level: 82
--------
+15 to Spirit (implicit)
--------
{ Prefix Modifier }
+48 to Spirit
{ Prefix Modifier }
+20% to Maximum Quality
{ Suffix Modifier }
+4 to Level of all Spell Skills
{ Suffix Modifier }
63% increased Spell Damage";
        let with_filler_6 = format!(
            "{base_4}\n{{ Prefix Modifier }}\n+158 to Evasion Rating\n{{ Suffix Modifier }}\n15.6 Life Regeneration per second"
        );
        let with_rare_aura = format!(
            "{base_4}\n{{ Desecrated Suffix Modifier }}\nAura Skills have 12% increased Magnitudes (desecrated)"
        );

        let p4 = parse_poe2_item(base_4, &pdb).expect("parse 4");
        let p6 = parse_poe2_item(&with_filler_6, &pdb).expect("parse 6");
        let pa = parse_poe2_item(&with_rare_aura, &pdb).expect("parse aura");

        let v4 = model.predict_item_local_scalar(&ov, "Amulet", "Solar Amulet", base_4, &p4, epd);
        let v6 = model.predict_item_local_scalar(&ov, "Amulet", "Solar Amulet", &with_filler_6, &p6, epd);
        let va = model.predict_item_local_scalar(&ov, "Amulet", "Solar Amulet", &with_rare_aura, &pa, epd);

        assert!(
            v6 / v4.max(1e-6) < 1.25,
            "adding 2 unseen filler mods (4 -> 6) must NOT cause a spurious 2.5x+ jump (v4={v4:.2}d, v6={v6:.2}d)"
        );
        assert!(
            va <= 260.0,
            "adding rare 3-sample feature must NOT explode 10x above max_train 200d (got {va:.2}d)"
        );

        // 2. k44: 26% over-quality Armour & Weapon (Vaal Armourer's / Blacksmith's Infuser) preserve `Quality: +#% = 26.0`
        let q26_armour = "\
Item Class: Body Armours
Rarity: Rare
Vaal Shroud
Vile Robe
--------
Quality: +26% (augmented)
Energy Shield: 820 (augmented)
--------
Sockets: S S
--------
Item Level: 82
--------
+110 to maximum Energy Shield
105% increased Energy Shield";
        let q26_weapon = "\
Item Class: Two Hand Swords
Rarity: Rare
Vaal Edge
Broad Greatsword
--------
Quality: +26% (augmented)
Physical Damage: 350-580 (augmented)
Attacks per Second: 1.45 (augmented)
--------
Sockets: S S
--------
Item Level: 82
--------
165% increased Physical Damage
Adds 38 to 65 Physical Damage";
        let pa_q26 = parse_poe2_item(q26_armour, &pdb).expect("parse q26 armour");
        let pw_q26 = parse_poe2_item(q26_weapon, &pdb).expect("parse q26 weapon");
        assert_eq!(pa_q26.quality, 26);
        assert_eq!(pw_q26.quality, 26);
        let fa_q26 = extract_model_features(q26_armour, &pa_q26);
        let fw_q26 = extract_model_features(q26_weapon, &pw_q26);
        assert!(
            fa_q26.iter().any(|(k, v)| k == "Quality: +#%" && (*v - 26.0).abs() < 1e-6),
            "Q26% Armour must emit unclipped Quality: +#% = 26.0: {fa_q26:?}"
        );
        assert!(
            fw_q26.iter().any(|(k, v)| k == "Quality: +#%" && (*v - 26.0).abs() < 1e-6),
            "Q26% Martial Weapon must emit unclipped Quality: +#% = 26.0: {fw_q26:?}"
        );
    }

    #[test]
    fn ml_tuner_ange_hybrid_defences_jewel_catalyst_quality_and_recency_decay() {
        // 1. Hybrid % defence mods & real over-quality on Ange defence/weapon projections
        let ar_es_mods = vec![
            "+83 to Armour".to_string(),
            "+23 to maximum Energy Shield".to_string(),
            "60% increased Armour and Energy Shield".to_string(),
        ];
        let ar_es_base_only = vec![
            "+83 to Armour".to_string(),
            "+23 to maximum Energy Shield".to_string(),
        ];
        let (es_h, ar_h, _, _) =
            project_ange_sale_defences("Gleaming Cuffs", &ar_es_mods, 2, 20);
        let (es_0, ar_0, _, _) =
            project_ange_sale_defences("Gleaming Cuffs", &ar_es_base_only, 2, 20);
        assert!(
            es_h > es_0 && ar_h > ar_0,
            "hybrid '% increased Armour and Energy Shield' must lift BOTH AR ({ar_h} > {ar_0}) and ES ({es_h} > {es_0})"
        );
        let (es_q25, _, _, _) =
            project_ange_sale_defences("Vile Robe", &["+82 to maximum Energy Shield".to_string(), "75% increased Energy Shield".to_string()], 3, 25);
        let (es_q20, _, _, _) =
            project_ange_sale_defences("Vile Robe", &["+82 to maximum Energy Shield".to_string(), "75% increased Energy Shield".to_string()], 3, 20);
        assert!(
            es_q25 > es_q20,
            "Q25% Ange armour must project higher ES than Q20% ({es_q25} > {es_q20})"
        );
        let qstaff_mods = vec![
            "169% increased Physical Damage".to_string(),
            "5% increased Attack Speed".to_string(),
        ];
        let dps_q26 = project_ange_sale_weapon_dps("Skullcrusher Quarterstaff", "Quarterstaff", &qstaff_mods, 26);
        let dps_q20 = project_ange_sale_weapon_dps("Skullcrusher Quarterstaff", "Quarterstaff", &qstaff_mods, 20);
        assert!(
            dps_q26 > dps_q20,
            "Q26% Ange weapon must project higher DPS than Q20% ({dps_q26} > {dps_q20})"
        );

        // 2. Refined Catalyst `Quality: +#%` on Jewels is redundant with scaled Jewel rolls,
        //    whereas Q25% Vaal Infuser quality on Body Armour remains preserved.
        for jslot in ["Sapphire Jewel", "Ruby Jewel", "Emerald Jewel"] {
            assert!(
                is_redundant_local_header_mod(jslot, "Quality: +#%", false, false, false, false),
                "{jslot} Quality: +#% must be treated as redundant catalyst metadata"
            );
            assert!(
                is_redundant_local_header_mod(jslot, "Quality (Caster Modifiers): +#%", false, false, false, false),
                "{jslot} typed Quality header must be treated as redundant catalyst metadata"
            );
        }
        assert!(
            !is_redundant_local_header_mod("Body Armour (INT)", "Quality: +#%", true, false, false, false),
            "Body Armour over-quality header must stay active (separates Q25-30% Vaal Infused bases)"
        );

        // 3. Zero-leakage 7-day exponential recency decay anchored to training-slice max_ts:
        //    fresh listings (ts = t_now) must outweigh 14-day-old listings (ts = t_now - 14d).
        let t_now: u64 = 1_800_000_000;
        let t_old: u64 = t_now - 14 * 86_400;
        let mut exs = Vec::new();
        for _ in 0..8 {
            exs.push(SlotTrainingExample {
                base_type: "Sapphire".to_string(),
                price_ex: 100.0,
                features: vec![("Minions deal #% increased Damage".to_string(), 15.0)],
                sample_weight: 1.0,
                timestamp_s: t_old,
            });
            exs.push(SlotTrainingExample {
                base_type: "Sapphire".to_string(),
                price_ex: 1000.0,
                features: vec![("Minions deal #% increased Damage".to_string(), 15.0)],
                sample_weight: 1.0,
                timestamp_s: t_now,
            });
        }
        let mut m = LocalFactorModel::new("TestLeague");
        let ov = ModelOverridesFile::default();
        assert!(m.fit_slot_from_examples(&ov, "Sapphire Jewel", &exs, t_now) > 0);
        let pred = m.predict_from_features_with_mode(
            &ov,
            "Sapphire Jewel",
            "Sapphire",
            "",
            &[("Minions deal #% increased Damage".to_string(), 15.0)],
            370.0,
            PredictBlendMode::AdditiveOnly,
        );
        // Geometric midpoint of 100 and 1000 is ~316.2; recency weighting must pull prediction strictly above it.
        assert!(
            pred.price_ex > 360.0,
            "recency-weighted fit must track fresher 1000ex regime above unweighted 316ex midpoint (got {:.1}ex)",
            pred.price_ex
        );
    }

    #[test]
    fn k67_staleness_slope_clearing_factor_and_upper_tail_liquidity_zero_leakage() {
        // 1. Within-query fixed-effects OLS recovers positive staleness slope from stale vs fresh asks
        let mut rows: Vec<(f64, f64, &str)> = Vec::new();
        for q in ["q1", "q2", "q3", "q4", "q5", "q6"] {
            let base = match q {
                "q1" => 100.0,
                "q2" => 250.0,
                "q3" => 500.0,
                "q4" => 1000.0,
                "q5" => 2000.0,
                _ => 4000.0,
            };
            // Fresh (2h, 12h) vs stale (72h, 168h) listings with +12% * ln(1 + days) ask inflation
            for &age_h in &[2.0_f64, 12.0, 72.0, 168.0] {
                let p = base * (0.12_f64 * (1.0 + age_h / 24.0).ln()).exp();
                rows.push((p, age_h, q));
            }
        }
        let beta = estimate_within_query_staleness_slope(rows.iter().copied());
        assert!(
            (beta - 0.12).abs() < 0.005,
            "expected recovered within-query slope ~0.12, got {beta}"
        );
        // Sparse (< 5 groups) returns 0.0 safely (no hallucinated slope)
        assert_eq!(estimate_within_query_staleness_slope(rows[..12].iter().copied()), 0.0);

        // Fresh listings (<= 24h) get zero haircut; older listings decay monotonically
        assert!((stale_ask_clearing_factor(12.0, beta) - 1.0).abs() < 1e-9);
        assert!((stale_ask_clearing_factor(24.0, beta) - 1.0).abs() < 1e-9);
        let f_72 = stale_ask_clearing_factor(72.0, beta);
        let f_168 = stale_ask_clearing_factor(168.0, beta);
        assert!(f_72 < 1.0 && f_168 < f_72 && f_168 >= 0.65, "f_72={f_72}, f_168={f_168}");

        // 2. Training-fold upper-tail liquidity compression is strictly monotone & explainable
        let t_now: u64 = 1_800_000_000;
        let mut exs = Vec::new();
        for i in 0..40usize {
            let es = 100.0 + (i as f64) * 10.0;
            let price_ex = 20.0 * (1.0 + 0.008 * (es - 100.0)).powf(3.2);
            exs.push(SlotTrainingExample {
                base_type: "Sacred Focus".to_string(),
                price_ex,
                features: vec![("Energy Shield: #".to_string(), es)],
                sample_weight: 1.0,
                timestamp_s: t_now,
            });
        }
        let mut model = LocalFactorModel::new("TestLeague");
        let ov = ModelOverridesFile::default();
        assert!(model.fit_slot_from_examples(&ov, "Focus", &exs, t_now) > 0);
        let slot = &model.slots["Focus"];
        assert!(
            slot.train_log_p50 < slot.train_log_p75
                && slot.train_log_p75 < slot.train_log_p85
                && slot.train_log_p85 < slot.train_log_p95,
            "training quantiles must be strictly ordered: p50={} p75={} p85={} p95={}",
            slot.train_log_p50,
            slot.train_log_p75,
            slot.train_log_p85,
            slot.train_log_p95
        );

        let pred_bulk = model.predict_from_features(
            &ov,
            "Focus",
            "Sacred Focus",
            "",
            &[("Energy Shield: #".to_string(), 220.0)],
            250.0,
        );
        assert!(
            (pred_bulk.liquidity_factor - 1.0).abs() < 1e-6 && pred_bulk.liquidity_note.is_none(),
            "liquid bulk must not be discounted: factor={} note={:?}",
            pred_bulk.liquidity_factor,
            pred_bulk.liquidity_note
        );

        let pred_hi1 = model.predict_from_features(
            &ov,
            "Focus",
            "Sacred Focus",
            "",
            &[("Energy Shield: #".to_string(), 470.0)],
            250.0,
        );
        let pred_hi2 = model.predict_from_features(
            &ov,
            "Focus",
            "Sacred Focus",
            "",
            &[("Energy Shield: #".to_string(), 550.0)],
            250.0,
        );
        assert!(
            (pred_hi1.liquidity_factor - 1.0).abs() < 1e-6
                && (pred_hi2.liquidity_factor - 1.0).abs() < 1e-6,
            "k84: upper-tail predictions must not double-penalize fair price: hi1={} hi2={}",
            pred_hi1.liquidity_factor,
            pred_hi2.liquidity_factor
        );
        assert!(
            pred_hi2.price_ex > pred_hi1.price_ex,
            "upper-tail predictions must remain strictly monotone: {} > {}",
            pred_hi2.price_ex,
            pred_hi1.price_ex
        );
        assert!(
            pred_hi2
                .liquidity_note
                .as_deref()
                .is_some_and(|n| n.contains("upper-tail")),
            "expected informational upper-tail liquidity_note, got {:?}",
            pred_hi2.liquidity_note
        );

        // 3. Zero-leakage check in chronological 70/30 CV: mutating held-out Ange or newest-30%
        //    test prices must NEVER change the trained model's predictions on unchanged items.
        let dir_a = TestDir::new("k67-leak-a");
        let dir_b = TestDir::new("k67-leak-b");
        let write_fixture = |dir: &Path, ange_price_div: f64| {
            let mut listings = Vec::new();
            for q in 0..6u64 {
                for j in 0..6u64 {
                    let idx_ts = t_now - (40 - q * 5 - j) * 3600;
                    let es = 180 + (j * 25) as i32;
                    let price_div = 1.0 + (j as f64) * 1.5;
                    listings.push(serde_json::json!({
                        "id": format!("sf-{q}-{j}"),
                        "base_type": "Sacred Focus",
                        "ilvl": 82,
                        "proj_es": es,
                        "listed_es": es,
                        "ele_res": 35,
                        "price_div": price_div,
                        "indexed_utc_secs": idx_ts,
                        "source_query": format!("tag_{q}"),
                        "corrupted": false
                    }));
                }
            }
            fs::write(
                dir.join("live_surface_focus.json"),
                serde_json::to_string(&serde_json::json!({
                    "schema_version": 1,
                    "league": "TestLeague",
                    "slot_key": "Focus",
                    "fetched_at_epoch_s": t_now,
                    "listings": listings
                }))
                .unwrap(),
            )
            .unwrap();
            fs::write(
                dir.join("ange_sales.json"),
                serde_json::to_string(&serde_json::json!({
                    "schema_version": 1,
                    "fetched_at_utc": "2026-12-28T13:00:00Z",
                    "fetched_at_epoch_s": t_now,
                    "league": "TestLeague",
                    "chaos_per_div": 20.0,
                    "ex_per_div": 250.0,
                    "sales": [{
                        "id": "ange-1",
                        "time_utc": "2026-12-28T12:00:00Z",
                        "item_name": "Held Out Focus",
                        "base_type": "Sacred Focus",
                        "slot_label": "Focus",
                        "ilvl": 82,
                        "rarity": "Rare",
                        "price_amount": ange_price_div,
                        "price_currency": "divine",
                        "price_label": format!("{ange_price_div:.0}d"),
                        "price_div": ange_price_div,
                        "mods": ["+80 to maximum Energy Shield", "85% increased Energy Shield", "+35% to Cold Resistance"]
                    }]
                }))
                .unwrap(),
            )
            .unwrap();
        };
        write_fixture(&dir_a.0, 2.0);
        write_fixture(&dir_b.0, 95.0);
        let pdb = Poe2Db::default();
        let rep_a = evaluate_local_model_cv(&dir_a.0, 250.0, &pdb, &ov).unwrap();
        let rep_b = evaluate_local_model_cv(&dir_b.0, 250.0, &pdb, &ov).unwrap();
        assert_eq!(rep_a.ange_worst_residuals.len(), 1);
        assert_eq!(rep_b.ange_worst_residuals.len(), 1);
        assert!(
            (rep_a.ange_worst_residuals[0].hybrid_div - rep_b.ange_worst_residuals[0].hybrid_div).abs()
                < 1e-6,
            "held-out Ange target price must NEVER leak into predictions: {} vs {}",
            rep_a.ange_worst_residuals[0].hybrid_div,
            rep_b.ange_worst_residuals[0].hybrid_div
        );
    }

    #[test]
    fn k71_fresh_clearing_cv_slice_filters_stale_and_unknown_age_without_leakage() {
        let dir = TestDir::new("k71-fresh-cv");
        let epd = 250.0_f64;
        let pdb = Poe2Db::empty();
        let overrides = ModelOverridesFile::default();
        let fetched_s = 1_750_500_000u64;

        // Build 40 chronological listings on `Gloves (INT)`:
        // - Oldest 28 (70% train): timestamps `fetched_s - 200h .. fetched_s - 100h`
        // - Newest 12 (30% test):
        //     * 4 stale listings with known age `48h..72h` (> 24h -> excluded from (C))
        //     * 6 fresh listings with known age `2h..22h` (<= 24h -> INCLUDED in (C))
        //     * 2 unknown-age listings missing `indexed_utc_secs` (timestamp defaults to `fetched_s`
        //       so they sort into the newest 30% test fold, but MUST be excluded from (C)!)
        let mut listings = Vec::new();
        for i in 0..28u64 {
            let high = i % 2 == 0;
            listings.push(serde_json::json!({
                "base_type": "Vaal Gloves",
                "sockets": 2,
                "proj_es": if high { 280.0 } else { 80.0 },
                "has_horror": high,
                "price_div": if high { 20.0 } else { 1.0 },
                "corrupted": false,
                "indexed_utc_secs": fetched_s - (200 - i * 3) * 3600,
                "source_query": "q_train",
            }));
        }
        // 4 stale test listings (72h, 60h, 48h, 36h old)
        for j in 0..4u64 {
            let high = j % 2 == 0;
            listings.push(serde_json::json!({
                "base_type": "Vaal Gloves",
                "sockets": 2,
                "proj_es": if high { 280.0 } else { 80.0 },
                "has_horror": high,
                "price_div": if high { 30.0 } else { 2.0 },
                "corrupted": false,
                "indexed_utc_secs": fetched_s - (72 - j * 12) * 3600,
                "source_query": "q_stale",
            }));
        }
        // 6 fresh test listings (22h, 18h, 14h, 10h, 6h, 2h old)
        for j in 0..6u64 {
            let high = j % 2 == 0;
            listings.push(serde_json::json!({
                "base_type": "Vaal Gloves",
                "sockets": 2,
                "proj_es": if high { 280.0 } else { 80.0 },
                "has_horror": high,
                "price_div": if high { 20.0 } else { 1.0 },
                "corrupted": false,
                "indexed_utc_secs": fetched_s - (22 - j * 4) * 3600,
                "source_query": "q_fresh",
            }));
        }
        // 2 unknown-age test listings (no `indexed_utc_secs` -> ts == fetched_s, newest in test fold)
        for j in 0..2u64 {
            let high = j % 2 == 0;
            listings.push(serde_json::json!({
                "base_type": "Vaal Gloves",
                "sockets": 2,
                "proj_es": if high { 280.0 } else { 80.0 },
                "has_horror": high,
                "price_div": if high { 25.0 } else { 1.5 },
                "corrupted": false,
                "source_query": "q_unknown",
            }));
        }

        fs::write(
            dir.0.join("live_surface_gloves_int.json"),
            serde_json::to_vec_pretty(&serde_json::json!({
                "league": "Test League",
                "slot_key": "Gloves (INT)",
                "fetched_at_epoch_s": fetched_s,
                "listings": listings,
            }))
            .unwrap(),
        )
        .unwrap();

        let rep_no_ange = evaluate_local_model_cv(&dir.0, epd, &pdb, &overrides).unwrap();
        assert_eq!(rep_no_ange.time_split_overall.hybrid.samples, 12);
        assert_eq!(
            rep_no_ange.fresh_time_split_overall.hybrid.samples, 6,
            "only the 6 known-age <=24h listings should enter (C)"
        );
        assert_eq!(
            rep_no_ange.fresh_test_skipped_stale_or_unknown, 6,
            "4 stale (>24h) + 2 unknown-age test rows must be skipped from (C)"
        );
        assert_eq!(rep_no_ange.fresh_time_split_slots.len(), 1);
        assert_eq!(rep_no_ange.fresh_time_split_slots[0].train_samples, 28);
        assert_eq!(rep_no_ange.fresh_time_split_slots[0].test_samples, 6);
        assert_eq!(rep_no_ange.clearing_combined_overall.hybrid.samples, 6);
        // Fresh test listings match training clearing prices while stale listings were inflated,
        // so (C) Fresh MAE must beat (A) All-Test MAE.
        assert!(
            rep_no_ange.fresh_time_split_overall.hybrid.mae_log
                < rep_no_ange.time_split_overall.hybrid.mae_log,
            "fresh <=24h MAE ({}) should beat stale-contaminated all-test MAE ({})",
            rep_no_ange.fresh_time_split_overall.hybrid.mae_log,
            rep_no_ange.time_split_overall.hybrid.mae_log,
        );

        // Add 2 held-out Ange sales and verify zero leakage into (A)/(C) plus exact pooling in Combined
        let ange_snap = crate::ange::AngeSalesSnapshot {
            schema_version: 1,
            fetched_at_utc: "2026-12-30T00:00:00Z".into(),
            fetched_at_epoch_s: fetched_s + 600,
            league: "Test League".into(),
            chaos_per_div: 20.0,
            ex_per_div: epd,
            sales: vec![
                AngeSale {
                    id: "k71-ange-1".into(),
                    time_utc: "2026-12-30T00:01:00Z".into(),
                    item_name: "Clearing Grip".into(),
                    base_type: "Vaal Gloves".into(),
                    slot_label: "Gloves".into(),
                    ilvl: 82,
                    rarity: "Rare".into(),
                    sockets: 2,
                    quality: 20,
                    energy_shield: 280,
                    price_amount: 20.0,
                    price_currency: "divine".into(),
                    price_label: "20d".into(),
                    price_div: 20.0,
                    mods: vec![
                        "+55 to maximum Energy Shield".into(),
                        "60% increased effect of Socketed Augment Items (craft)".into(),
                    ],
                    ..Default::default()
                },
                AngeSale {
                    id: "k71-ange-2".into(),
                    time_utc: "2026-12-30T00:02:00Z".into(),
                    item_name: "Budget Grip".into(),
                    base_type: "Vaal Gloves".into(),
                    slot_label: "Gloves".into(),
                    ilvl: 82,
                    rarity: "Rare".into(),
                    sockets: 1,
                    quality: 20,
                    energy_shield: 80,
                    price_amount: 1.0,
                    price_currency: "divine".into(),
                    price_label: "1d".into(),
                    price_div: 1.0,
                    mods: vec!["+25% to Fire Resistance".into()],
                    ..Default::default()
                },
            ],
        };
        fs::write(
            ange_sales_path(&dir.0),
            serde_json::to_vec_pretty(&ange_snap).unwrap(),
        )
        .unwrap();

        let rep_with_ange = evaluate_local_model_cv(&dir.0, epd, &pdb, &overrides).unwrap();
        assert_eq!(rep_with_ange.time_split_overall, rep_no_ange.time_split_overall);
        assert_eq!(
            rep_with_ange.fresh_time_split_overall,
            rep_no_ange.fresh_time_split_overall,
            "adding Ange sales must never leak into chronological (C) Fresh CV"
        );
        assert_eq!(rep_with_ange.ange_evaluated, 2);
        assert_eq!(
            rep_with_ange.clearing_combined_overall.hybrid.samples,
            rep_with_ange.fresh_time_split_overall.hybrid.samples + rep_with_ange.ange_evaluated
        );
    }

    #[test]
    fn k73_live_surface_ele_res_no_double_count_item_rarity_and_charm_slot_unification() {
        // 1. Verbatim Cold+Lightning resistances in `key_stats` must NOT trigger phantom Fire Res
        //    from aggregate `ele_res`, `item_rarity: "Magic"` must be parsed even when numeric
        //    `rarity: 0.0` is present, and `Has 1 Charm Slot` unifies onto `Has # Charm Slots`.
        let row = serde_json::json!({
            "base_type": "Fine Belt",
            "item_rarity": "Magic",
            "rarity": 0.0,
            "ilvl": 78,
            "affix_count": 2,
            "ele_res": 45.0,
            "key_stats": "i78 · +32% to Cold Resistance · +13% to Lightning Resistance · Has 1 Charm Slot"
        });
        let feats = extract_features_from_live_surface_row(&row, "Belt");
        assert!(
            !feats.iter().any(|(k, _)| k == "+#% to Fire Resistance"),
            "verbatim Cold+Lightning res in key_stats must not emit phantom Fire Res: {feats:?}"
        );
        assert!(feats.iter().any(|(k, v)| k == "+#% to Cold Resistance" && (*v - 32.0).abs() < 1e-6));
        assert!(feats.iter().any(|(k, v)| k == "+#% to Lightning Resistance" && (*v - 13.0).abs() < 1e-6));
        assert!(feats.iter().any(|(k, v)| k == "Item Rarity: Magic" && (*v - 1.0).abs() < 1e-6));
        assert!(
            feats.iter().any(|(k, v)| k == "Has # Charm Slots" && (*v - 1.0).abs() < 1e-6),
            "singular Has 1 Charm Slot must unify onto Has # Charm Slots: {feats:?}"
        );
        assert_eq!(
            normalize_mod_key_and_roll("Has 1 Charm Slot"),
            ("Has # Charm Slots".to_string(), 1.0)
        );
        assert_eq!(
            normalize_mod_key_and_roll("Has 2 Charm Slots"),
            ("Has # Charm Slots".to_string(), 2.0)
        );

        // 2. Aggregate `ele_res` fallback still applies when `key_stats` has no verbatim res lines
        //    (and non-res lines like `#% increased Explicit Resistance Modifier magnitudes` do NOT
        //    suppress the fallback).
        let fallback_row = serde_json::json!({
            "base_type": "Mail Belt",
            "ilvl": 80,
            "ele_res": 70.0,
            "key_stats": "i80 · 25% increased Explicit Resistance Modifier magnitudes · +95 to maximum Life"
        });
        let fb_feats = extract_features_from_live_surface_row(&fallback_row, "Belt");
        assert!(
            fb_feats.iter().any(|(k, v)| k == "+#% to Fire Resistance" && (*v - 35.0).abs() < 1e-6),
            "aggregate ele_res fallback must fire when key_stats has no verbatim res lines: {fb_feats:?}"
        );
        assert!(
            fb_feats.iter().any(|(k, v)| k == "+#% to Cold Resistance" && (*v - 35.0).abs() < 1e-6),
            "aggregate ele_res >= 55 fallback must emit Cold Res split: {fb_feats:?}"
        );
    }

    #[test]
    fn k73_load_market_sources_deduplicates_overlapping_trade2_listing_ids() {
        let dir = TestDir::new("k73-dedup-ids");
        let pdb = Poe2Db::default();
        let epd = 300.0;
        let now_s = 1_798_632_300u64;

        let ingested = serde_json::json!({
            "schema_version": 1,
            "ingested_at_utc": "2026-12-30T12:00:00Z",
            "league": "Conquerors of Wraeclast",
            "slot_key": "Belt",
            "query_hash": "surface_refresh_belt",
            "id": "dup_listing_001",
            "price_amount": 1.0,
            "price_currency": "divine",
            "item": {
                "baseType": "Fine Belt",
                "frameType": 2,
                "ilvl": 80,
                "implicitMods": [{"description": "Has 2 [Charm] Slots"}],
                "explicitMods": [
                    {"description": "+110 to maximum Life"},
                    {"description": "+35% to Cold Resistance"}
                ]
            },
            "listing": {
                "indexed": "2026-12-30T11:00:00Z"
            }
        });
        fs::write(
            live_comps_ingested_path(&dir.0),
            format!("{}\n{}\n", ingested, ingested),
        )
        .unwrap();

        let surface = serde_json::json!({
            "league": "Conquerors of Wraeclast",
            "slot_key": "Belt",
            "fetched_at_epoch_s": now_s,
            "listings": [
                {
                    "id": "dup_listing_001",
                    "base_type": "Fine Belt",
                    "item_rarity": "Rare",
                    "ilvl": 80,
                    "price_div": 1.0,
                    "indexed_utc_secs": now_s - 3600,
                    "key_stats": "i80 · +110 to maximum Life · +35% to Cold Resistance · Has 2 Charm Slots",
                    "source_query": "bl_life_res"
                },
                {
                    "id": "unique_surface_002",
                    "base_type": "Double Belt",
                    "item_rarity": "Rare",
                    "ilvl": 81,
                    "price_div": 0.5,
                    "indexed_utc_secs": now_s - 7200,
                    "key_stats": "i81 · +90 to maximum Life · +30% to Fire Resistance · Has 1 Charm Slot",
                    "source_query": "bl_life_res"
                }
            ]
        });
        fs::write(
            dir.0.join("live_surface_belt.json"),
            serde_json::to_vec_pretty(&surface).unwrap(),
        )
        .unwrap();

        let sources = load_market_sources(&dir.0, None, epd, &pdb, now_s);
        assert_eq!(sources.live_comps_rows, 1, "duplicate ingested id must collapse to 1");
        assert_eq!(sources.live_surface_rows, 1, "overlapping surface id must be skipped");
        let belts = sources.non_ange_by_slot.get("Belt").unwrap();
        assert_eq!(belts.len(), 2, "must have exactly 1 ingested + 1 unique surface Belt");
    }

    #[test]
    fn local_model_binary_sidecar_roundtrip_is_bit_exact_and_validates_mtime_len() {
        let mut model = LocalFactorModel::new("Conquerors of Wraeclast");
        model.updated_at_utc = "2026-12-30T12:00:00Z".to_string();
        model.total_poe2price_obs = 12;
        model.total_live_comp_obs = 345;
        model.ask_staleness_slope = 0.0425;

        let mut slot = SlotFactorModel::default();
        slot.base_ex_by_type.insert(
            DEFAULT_BASE_TYPE_KEY.to_string(),
            DecayedStat {
                value: 2.5,
                weight: 10.0,
                samples: 40,
                last_seen_epoch_s: 1_798_600_000,
            },
        );
        let mut curve = ModFactorCurve::default();
        curve.observe(100.0, 0.75, 2.0, 1_798_600_000);
        curve.observe(125.0, 1.15, 3.0, 1_798_600_100);
        slot.mods.insert("+# to maximum Life".to_string(), curve);
        slot.rolling_abs_log_err = 0.42;
        slot.eval_count = 88;
        slot.train_log_p50 = 3.2;
        slot.train_log_p75 = 4.5;
        slot.train_log_p85 = 5.1;
        slot.train_log_p95 = 6.4;
        slot.archetypes.push(LearnedCraftArchetype {
            min_sockets: 2,
            target_families: vec![("prefix".into(), "EnergyShield".into(), 1)],
            market_price_div: 18.0,
            base_cost_div: 1.2,
            support: 14,
        });
        let mut gbdt = SlotGbdtModel::default();
        gbdt.feature_names = vec!["+# to maximum Life".into(), "__ilvl__".into()];
        gbdt.base_score = 4.1;
        gbdt.learning_rate = 0.08;
        gbdt.trees = vec![crate::gbdt::GbdtTree {
            nodes: vec![
                crate::gbdt::GbdtNode {
                    feature_idx: 0,
                    threshold: 105.5,
                    left: 1,
                    right: 2,
                    value: 0.0,
                },
                crate::gbdt::GbdtNode {
                    feature_idx: -1,
                    threshold: 0.0,
                    left: 0,
                    right: 0,
                    value: -0.25,
                },
                crate::gbdt::GbdtNode {
                    feature_idx: -1,
                    threshold: 0.0,
                    left: 0,
                    right: 0,
                    value: 0.45,
                },
            ],
        }];
        gbdt.train_samples = 120;
        gbdt.train_mae_log = 0.35;
        gbdt.min_train_log_ex = 0.0;
        gbdt.max_train_log_ex = 8.5;
        gbdt.rare_ref_affix_count = 6.0;
        gbdt.affix_count_cap = 0.0;
        gbdt.disjoint_unsupported_pairs = vec![(0, 1)];
        slot.gbdt = Some(gbdt);
        model.slots.insert("Belt".to_string(), slot);

        let mtime = Some(UNIX_EPOCH + std::time::Duration::new(1_798_600_000, 123_456_789));
        let len = 98_765u64;
        let bin = encode_local_model_bin(&model, mtime, len);
        let decoded = decode_local_model_bin(&bin, mtime, len).expect("valid sidecar decodes");
        assert_eq!(decoded, model, "binary sidecar roundtrip must be 100% bit-exact");

        // Mismatched length, mtime, or truncated payload must cleanly return None (JSON fallback).
        assert!(decode_local_model_bin(&bin, mtime, len + 1).is_none());
        assert!(
            decode_local_model_bin(
                &bin,
                Some(UNIX_EPOCH + std::time::Duration::new(1_798_600_001, 0)),
                len
            )
            .is_none()
        );
        assert!(decode_local_model_bin(&bin[..bin.len() - 4], mtime, len).is_none());
    }

    #[test]
    fn k76_extract_surface_features_maps_exact_unmapped_poe2_mod_fields() {
        let belt_row = serde_json::json!({
            "base_type": "Long Belt",
            "ilvl": 80,
            "charm_slots": 2,
            "has_melee_splash": true,
            "key_stats": "i80 · +40% to Cold Resistance"
        });
        let belt_feats = extract_features_from_live_surface_row(&belt_row, "Belt");
        assert!(
            belt_feats
                .iter()
                .any(|(k, v)| k == "Has # Charm Slots" && (*v - 2.0).abs() < 1e-6),
            "Belt charm_slots must map to Has # Charm Slots, got {belt_feats:?}"
        );
        assert!(
            belt_feats
                .iter()
                .any(|(k, v)| k == "Minions' Strikes have Melee Splash" && (*v - 1.0).abs() < 1e-6),
            "Belt has_melee_splash must map cleanly, got {belt_feats:?}"
        );

        let focus_row = serde_json::json!({
            "base_type": "Leyline Focus",
            "ilvl": 81,
            "listed_es": 353,
            "cooldown_recovery": 20.0,
            "has_eldra_totem": true,
            "key_stats": "353 ES · i81 · +1 to Level of all Spell Skills"
        });
        let focus_feats = extract_features_from_live_surface_row(&focus_row, "Focus");
        assert!(
            focus_feats
                .iter()
                .any(|(k, v)| k == "#% increased Cooldown Recovery Rate" && (*v - 20.0).abs() < 1e-6),
            "Focus cooldown_recovery must map cleanly, got {focus_feats:?}"
        );
        assert!(
            focus_feats.iter().any(|(k, v)| {
                k == "+# to maximum number of Summoned Totems which cast Spells"
                    && (*v - 1.0).abs() < 1e-6
            }),
            "Focus has_eldra_totem must map cleanly, got {focus_feats:?}"
        );

        let amu_row = serde_json::json!({
            "base_type": "Azure Amulet",
            "ilvl": 82,
            "global_def": 24.0,
            "all_skills": 1.0,
            "key_stats": "i82 · +44 to Spirit"
        });
        let amu_feats = extract_features_from_live_surface_row(&amu_row, "Amulet");
        assert!(
            amu_feats
                .iter()
                .any(|(k, v)| k == "#% increased Global Defences" && (*v - 24.0).abs() < 1e-6),
            "Amulet global_def must map cleanly, got {amu_feats:?}"
        );
        assert!(
            amu_feats
                .iter()
                .any(|(k, v)| k == "+# to Level of all Skills" && (*v - 1.0).abs() < 1e-6),
            "Amulet all_skills must map cleanly, got {amu_feats:?}"
        );
    }

    #[test]
    fn k81_comp_bracket_dominance_adjusts_floor_ceiling_and_roundtrips_binary() {
        let mut model = LocalFactorModel::new("Conquerors of Wraeclast");
        let ov = ModelOverridesFile::default();
        let now_s = 1_750_100_000u64;

        // Synthetic Focus training fold:
        // - 8 weak floor comps (~100ex, ES 220, no +Spell)
        // - 8 strong ceiling comps (~2500ex, ES 400, +1 Spell, 20% CDR)
        let mut examples: Vec<SlotTrainingExample> = Vec::new();
        for i in 0..8 {
            examples.push(SlotTrainingExample {
                base_type: "Leyline Focus".into(),
                price_ex: 90.0 + (i as f64) * 4.0,
                features: vec![
                    ("Energy Shield: #".into(), 210.0 + (i as f64) * 3.0),
                    ("+#% to Cold Resistance".into(), 30.0),
                    (GBDT_AFFIX_COUNT_FEAT.into(), 4.0),
                ],
                sample_weight: 1.0,
                timestamp_s: now_s - 3600,
            });
            examples.push(SlotTrainingExample {
                base_type: "Leyline Focus".into(),
                price_ex: 2400.0 + (i as f64) * 80.0,
                features: vec![
                    ("Energy Shield: #".into(), 390.0 + (i as f64) * 4.0),
                    ("+# to Level of all Spell Skills".into(), 1.0),
                    ("#% increased Cooldown Recovery Rate".into(), 20.0),
                    ("+#% to Cold Resistance".into(), 35.0),
                    (GBDT_AFFIX_COUNT_FEAT.into(), 6.0),
                ],
                sample_weight: 1.0,
                timestamp_s: now_s - 1800,
            });
        }

        let written = model.fit_slot_from_examples(&ov, "Focus", &examples, now_s);
        assert!(written > 0);
        let slot = model.slots.get("Focus").expect("Focus slot trained");
        assert_eq!(slot.comp_prototypes.len(), 16);
        assert!(!slot.comp_feature_vocab.is_empty());
        assert!(!slot.comp_base_types.is_empty());

        // 1. Query strictly weaker than ceiling comps (same +1 Spell + high ES, no CDR -> lower f_hat):
        //    dominance adjustment must discount below ceiling prices.
        let ceil_proto_ln = slot
            .comp_prototypes
            .iter()
            .filter(|p| p.ln_clear_ex > 7.0)
            .map(|p| f64::from(p.model_ln_ex))
            .sum::<f64>()
            / 8.0;
        let q_weaker_ln = ceil_proto_ln - 0.90;
        let q_feats_ceil = vec![
            ("Energy Shield: #", 1.8),
            ("+# to Level of all Spell Skills", 1.5),
            ("#% increased Cooldown Recovery Rate", 0.5),
        ];
        let (ln_below_ceil, sum_ceil) = slot
            .predict_comp_bracket("Leyline Focus", q_weaker_ln, &q_feats_ceil, 250.0, 1.0)
            .expect("comp bracket for below-ceiling query");
        assert!(
            sum_ceil.n_ceiling > 0,
            "stronger neighbors must classify as ceiling: {sum_ceil:?}"
        );
        let ceil_min = sum_ceil.ceiling_min_div.expect("ceiling_min_div present");
        assert!(
            sum_ceil.bracket_div < ceil_min,
            "dominance adjustment must discount below ceiling ({} < {})",
            sum_ceil.bracket_div,
            ceil_min
        );
        assert!(ln_below_ceil.is_finite());

        // 2. Query strictly stronger than floor comps (higher f_hat than floor):
        //    dominance adjustment must mark up above floor prices.
        let floor_proto_ln = slot
            .comp_prototypes
            .iter()
            .filter(|p| p.ln_clear_ex < 5.5)
            .map(|p| f64::from(p.model_ln_ex))
            .sum::<f64>()
            / 8.0;
        let q_stronger_ln = floor_proto_ln + 0.90;
        let q_feats_floor = vec![("Energy Shield: #", 0.2), ("+#% to Cold Resistance", 0.1)];
        let (_, sum_floor) = slot
            .predict_comp_bracket_with_context("Leyline Focus", q_stronger_ln, &q_feats_floor, 250.0, (CompBracketConfig::default(), None), CompQueryContext { explicit_affix_count: Some(4), ..Default::default() })
            .expect("comp bracket for above-floor query");
        assert!(
            sum_floor.n_floor > 0,
            "weaker neighbors must classify as floor: {sum_floor:?}"
        );
        let floor_max = sum_floor.floor_max_div.expect("floor_max_div present");
        assert!(
            sum_floor.bracket_div > floor_max,
            "dominance adjustment must mark up above floor ({} > {})",
            sum_floor.bracket_div,
            floor_max
        );

        // 3. Bit-exact binary sidecar roundtrip (`P2LFM003`)
        let mtime = Some(UNIX_EPOCH + std::time::Duration::from_secs(1_750_100_000));
        let encoded = encode_local_model_bin(&model, mtime, 42_000);
        assert_eq!(&encoded[..8], LOCAL_MODEL_BIN_MAGIC);
        assert_eq!(&encoded[..8], b"P2LFM003");
        let decoded =
            decode_local_model_bin(&encoded, mtime, 42_000).expect("decode P2LFM003 binary");
        assert_eq!(decoded, model, "P2LFM003 binary roundtrip must be bit-exact");
    }

    #[test]
    fn k80_self_listing_own_account_and_ange_fingerprint_decontamination() {
        let dir = TestDir::new("k80-decontam");
        let epd = 300.0_f64;
        let pdb = Poe2Db::empty();
        let ov = ModelOverridesFile::default();
        let t0 = 1_750_100_000u64;

        // Dynamically declare synthetic own account via `reprice_sheet.json` (zero hardcoding!).
        fs::write(
            dir.0.join(REPRICE_SHEET_FILENAME),
            serde_json::to_vec(&serde_json::json!({
                "schema_version": 1,
                "account": "SyntheticOwner#9999",
                "items": [{ "id": "own-sheet-item-1" }]
            }))
            .unwrap(),
        )
        .unwrap();

        // Write `live_comps_ingested.jsonl` with:
        //  - 1 own-account listing (`SyntheticOwner#9999`, should be purged in `load_market_sources`)
        //  - 1 other-account listing with exact Ange sale ID (`ange-sale-id-1`, purged in Ange CV)
        //  - 1 other-account listing with exact Rare `(name, base)` match (`Gale Hold`, purged in Ange CV)
        //  - 1 other-account listing with >=75% mod-key+roll Jaccard fingerprint match (purged in Ange CV)
        //  - 12 clean third-party Focus listings (kept!)
        let make_ingested = |id: &str, acc: &str, name: &str, price_div: f64, mods: &[&str], ts_str: &str| {
            serde_json::json!({
                "schema_version": 1,
                "ingested_at_utc": ts_str,
                "league": "TestLeague",
                "slot_key": "Focus",
                "query_hash": "q_focus_test",
                "id": id,
                "price_amount": price_div,
                "price_currency": "divine",
                "item": {
                    "id": id,
                    "baseType": "Sacred Focus",
                    "name": name,
                    "frameType": 2,
                    "ilvl": 82,
                    "properties": [{"name": "Energy Shield", "values": [["310", 1]]}],
                    "explicitMods": mods,
                },
                "listing": {
                    "account": { "name": acc },
                    "indexed": ts_str,
                }
            })
        };
        let mut lines: Vec<String> = vec![
            make_ingested(
                "own-acc-listing",
                "SyntheticOwner#9999",
                "Own Unsold Trap",
                80.0,
                &[
                    "+80 to maximum Energy Shield",
                    "90% increased Energy Shield",
                    "+25% to Chaos Resistance",
                ],
                "2025-06-15T10:00:00Z",
            )
            .to_string(),
            make_ingested(
                "ange-sale-id-1",
                "ThirdParty#1001",
                "Renamed Before Sale",
                60.0,
                &["+70 to maximum Energy Shield", "+30% to Fire Resistance"],
                "2025-06-15T10:05:00Z",
            )
            .to_string(),
            make_ingested(
                "other-id-name-match",
                "ThirdParty#1002",
                "Gale Hold",
                75.0,
                &["+50 to maximum Energy Shield", "+22% to Cold Resistance"],
                "2025-06-15T10:10:00Z",
            )
            .to_string(),
            // Exact mod-key+roll fingerprint match (4/4 = 100% >= 75%) under different name & ID:
            make_ingested(
                "other-id-fp-match",
                "ThirdParty#1003",
                "Totally Different Name",
                90.0,
                &[
                    "+85 to maximum Energy Shield",
                    "95% increased Energy Shield",
                    "+25% to Chaos Resistance",
                    "+35% to Cold Resistance",
                ],
                "2025-06-15T10:15:00Z",
            )
            .to_string(),
        ];
        for i in 0..12u64 {
            let es = 220 + (i as i32) * 15;
            lines.push(
                make_ingested(
                    &format!("clean-focus-{i}"),
                    &format!("CleanSeller#{i}"),
                    &format!("Clean Focus {i}"),
                    1.0 + (i as f64) * 0.5,
                    &[
                        &format!("+{} to maximum Energy Shield", 40 + i * 5),
                        &format!("+{}% to Lightning Resistance", 20 + i * 2),
                    ],
                    &format!("2025-06-15T11:{:02}:00Z", i * 3),
                )
                .to_string(),
            );
            let _ = es;
        }
        fs::write(dir.0.join(LIVE_COMPS_INGESTED_FILENAME), lines.join("\n")).unwrap();

        // Write `ange_sales.json` with the 1 Held-Out Ange sale `Gale Hold` (`id = ange-sale-id-1`).
        fs::write(
            dir.0.join(ANGE_SALES_FILENAME),
            serde_json::to_vec(&serde_json::json!({
                "schema_version": 1,
                "fetched_at_utc": "2025-06-16T00:00:00Z",
                "fetched_at_epoch_s": t0,
                "league": "TestLeague",
                "chaos_per_div": 20.0,
                "ex_per_div": epd,
                "sales": [{
                    "id": "ange-sale-id-1",
                    "time_utc": "2025-06-15T18:00:00Z",
                    "item_name": "Gale Hold",
                    "base_type": "Sacred Focus",
                    "slot_label": "Focus",
                    "ilvl": 82,
                    "rarity": "Rare",
                    "energy_shield": 310,
                    "price_amount": 8.0,
                    "price_currency": "divine",
                    "price_label": "8d",
                    "price_div": 8.0,
                    "mods": [
                        "+85 to maximum Energy Shield",
                        "95% increased Energy Shield",
                        "+25% to Chaos Resistance",
                        "+35% to Cold Resistance"
                    ]
                }]
            }))
            .unwrap(),
        )
        .unwrap();

        let report = evaluate_local_model_cv(&dir.0, epd, &pdb, &ov).unwrap();
        assert_eq!(
            report.purged_own_account_rows, 1,
            "own-account listing must be purged in load_market_sources"
        );
        assert_eq!(
            report.purged_ange_overlap_rows, 3,
            "ID match + (name,base) match + >=75% mod-fingerprint match must all be purged from Ange train/comp pool"
        );
        assert_eq!(report.live_comps_rows, 15);
        assert_eq!(report.ange_evaluated, 1);
        assert_eq!(
            report.ange_by_slot[0].train_samples, 12,
            "only the 12 clean third-party listings should remain in Held-Out Ange training"
        );
    }

    #[test]
    fn m3_historical_rate_table_observation_time_chaos_and_exalt_conversion() {
        let dir = TestDir::new("m3-rates");
        let t_old = 1_750_000_000u64; // Dec 25: 25 c/div, 350 ex/div
        let t_new = 1_750_300_000u64; // Dec 30: 13.5 c/div, 350 ex/div
        fs::write(
            dir.0.join(RATE_HISTORY_FILENAME),
            serde_json::to_vec(&serde_json::json!({
                "snapshots": [
                    { "epoch_s": t_old, "cpd": 25.0, "epd": 350.0 },
                    { "epoch_s": t_new, "cpd": 13.5, "epd": 350.0 }
                ]
            }))
            .unwrap(),
        )
        .unwrap();

        let table = HistoricalRateTable::load(&dir.0, 13.5, 350.0);
        assert_eq!(table.len(), 2);
        // Nearest snapshot lookup:
        assert_eq!(table.lookup(t_old - 10_000), (25.0, 350.0));
        assert_eq!(table.lookup(t_old + 5_000), (25.0, 350.0));
        assert_eq!(table.lookup(t_new - 5_000), (13.5, 350.0));
        assert_eq!(table.lookup(t_new + 10_000), (13.5, 350.0));

        // 25 Chaos at t_old (cpd=25) == 1.00 div == 350 ex (NOT 25/13.5 = 1.85 div!).
        let old_div = table.convert_to_div(25.0, "chaos", t_old + 100).unwrap();
        assert!((old_div - 1.0).abs() < 1e-6, "got {old_div}");
        let old_ex = table.convert_to_ex(25.0, "chaos", t_old + 100, 350.0).unwrap();
        assert!((old_ex - 350.0).abs() < 1e-6, "got {old_ex}");

        // 27 Chaos at t_new (cpd=13.5) == 2.00 div == 700 ex.
        let new_div = table.convert_to_div(27.0, "chaos", t_new + 100).unwrap();
        assert!((new_div - 2.0).abs() < 1e-6, "got {new_div}");

        // Missing rate_history.json falls back cleanly without erroring.
        let empty_dir = TestDir::new("m3-rates-empty");
        let fallback = HistoricalRateTable::load(&empty_dir.0, 20.0, 320.0);
        assert!(fallback.is_empty());
        assert_eq!(fallback.lookup(t_old), (20.0, 320.0));
        assert!((fallback.convert_to_div(40.0, "chaos", t_old).unwrap() - 2.0).abs() < 1e-6);
    }

    #[test]
    fn k83_c1c_top3_driver_distance_tanh_dominance_adaptive_recency_and_p2lfm003_roundtrip() {
        // 1. Verify C1c Top-3 driver distance + 0.10x soft tail + adaptive M4b recency + M5b tanh
        //    + E3a density-gated clamp on a controlled SlotFactorModel with >=30 prototypes.
        let base_ts = 1_750_500_000u64;
        let mut slot = SlotFactorModel {
            comp_base_types: vec!["Sacred Focus".into()],
            comp_feature_vocab: vec![
                "Energy Shield: #".into(),                        // 0: primary defence (2.56x)
                "+# to Level of all Minion Skills".into(),        // 1: top driver #1 (1.0x)
                "+#% to Chaos Resistance".into(),                 // 2: top driver #2 (1.0x)
                "#% increased Cast Speed".into(),                 // 3: top driver #3 (1.0x)
                "+# to Accuracy Rating".into(),                   // 4: soft tail (0.10x)
                "+# to Light Radius".into(),                      // 5: soft tail (0.10x)
                "Regenerate # Life per second".into(),            // 6: soft tail (0.10x)
            ],
            slot_drift_abs: 0.65, // high drift -> hl_eff = 7 * exp(-1.3) = 1.91d
            ..Default::default()
        };

        // Add 6 old comps (12 days old, cheaper @ 100ex) and 6 fresh comps (1h old, repriced @ 500ex)
        // with identical core features so both regimes sit inside `top_k` (k_max <= 12) and
        // adaptive M4b recency must weight the fresh regime heavily over the stale regime.
        // Also add 20 distant decoy comps so total `n_eligible >= 30` (density-gated clamp active).
        for i in 0..6u64 {
            slot.comp_prototypes.push(CompPrototype {
                base_type_id: 0,
                ln_clear_ex: 100.0_f64.ln() as f32,
                model_ln_ex: 220.0_f64.ln() as f32,
                total_score: 3.0,
                sample_weight: 1.0,
                observed_epoch_s: base_ts - 12 * 86_400 + i * 60,
                val_feats: vec![(0, 1.2), (1, 1.5), (2, 0.8), (3, 0.6)],
            });
            slot.comp_prototypes.push(CompPrototype {
                base_type_id: 0,
                ln_clear_ex: 500.0_f64.ln() as f32,
                model_ln_ex: 220.0_f64.ln() as f32,
                total_score: 3.0,
                sample_weight: 1.0,
                observed_epoch_s: base_ts - 3600 + i * 60,
                val_feats: vec![(0, 1.2), (1, 1.5), (2, 0.8), (3, 0.6), (4, 0.2), (5, 0.2), (6, 0.2)],
            });
        }
        for i in 0..20u64 {
            slot.comp_prototypes.push(CompPrototype {
                base_type_id: 0,
                ln_clear_ex: 20.0_f64.ln() as f32,
                model_ln_ex: 20.0_f64.ln() as f32,
                total_score: 0.2,
                sample_weight: 1.0,
                observed_epoch_s: base_ts - 2 * 86_400 + i * 60,
                val_feats: vec![(4, 0.2)],
            });
        }
        let q_feats = vec![
            ("Energy Shield: #", 1.2),
            ("+# to Level of all Minion Skills", 1.5),
            ("+#% to Chaos Resistance", 0.8),
            ("#% increased Cast Speed", 0.6),
        ];
        let cfg_adapt = CompBracketConfig {
            w_comp: 0.50,
            lambda: 1.00,
            recency: CompRecencyMode::AdaptiveDrift,
            tanh_scale: 1.50,
            density_clamp: true,
        };
        let cfg_legacy = CompBracketConfig {
            recency: CompRecencyMode::LegacySampleWeight,
            tanh_scale: 0.0,
            density_clamp: false,
            ..cfg_adapt
        };
        let (ln_adapt, _) = slot
            .predict_comp_bracket_with_config(
                "Sacred Focus",
                220.0_f64.ln(),
                &q_feats,
                250.0,
                cfg_adapt,
                Some(base_ts),
            )
            .expect("adaptive bracket");
        let (ln_legacy, _) = slot
            .predict_comp_bracket_with_config(
                "Sacred Focus",
                220.0_f64.ln(),
                &q_feats,
                250.0,
                cfg_legacy,
                Some(base_ts),
            )
            .expect("legacy bracket");
        assert!(
            ln_adapt > ln_legacy + 0.15,
            "adaptive M4b recency must track the fresh 500ex regime faster than legacy flat weight: adapt={ln_adapt:.3} vs legacy={ln_legacy:.3}"
        );

        // 2. Smooth M5b tanh dominance on a 4-mod item must stay bounded below hard +-2.5 clamp (+3.0).
        let q_feats_4mod = [q_feats.as_slice(), &[("+# to Accuracy Rating", 0.2)]].concat();
        let cfg_tanh = CompBracketConfig {
            recency: CompRecencyMode::FixedDays(4.0),
            tanh_scale: 1.50,
            density_clamp: false,
            ..cfg_adapt
        };
        let cfg_hard = CompBracketConfig { tanh_scale: 0.0, ..cfg_tanh };
        let (ln_tanh, _) = slot
            .predict_comp_bracket_with_config(
                "Sacred Focus",
                220.0_f64.ln() + 3.0,
                &q_feats_4mod,
                250.0,
                cfg_tanh,
                Some(base_ts),
            )
            .expect("tanh bracket");
        let (ln_hard, _) = slot
            .predict_comp_bracket_with_config(
                "Sacred Focus",
                220.0_f64.ln() + 3.0,
                &q_feats_4mod,
                250.0,
                cfg_hard,
                Some(base_ts),
            )
            .expect("hard clamp bracket");
        assert!(
            ln_tanh < ln_hard - 0.50,
            "smooth tanh(delta/1.5) must saturate smoothly below hard +-2.5 clamp: tanh={ln_tanh:.3} vs hard={ln_hard:.3}"
        );

        // 3. Bit-exact P2LFM003 binary roundtrip preserves `slot_drift_abs` and `observed_epoch_s`.
        let mut model = LocalFactorModel::new("TestLeague");
        model.slots.insert("Focus".into(), slot);
        let mtime = Some(UNIX_EPOCH + std::time::Duration::from_secs(base_ts));
        let encoded = encode_local_model_bin(&model, mtime, 99_999);
        assert_eq!(&encoded[..8], b"P2LFM003");
        let decoded = decode_local_model_bin(&encoded, mtime, 99_999).expect("decode P2LFM003");
        assert_eq!(decoded, model);
        assert!((decoded.slots["Focus"].slot_drift_abs - 0.65).abs() < 1e-6);
        assert_eq!(
            decoded.slots["Focus"].comp_prototypes[0].observed_epoch_s,
            base_ts - 12 * 86_400
        );
    }

    #[test]
    fn k83_headline_5d_scoreboard_and_strict_time_causal_walk_forward_filter() {
        let dir_a = TestDir::new("k83-wf-a");
        let dir_b = TestDir::new("k83-wf-b");
        let epd = 250.0_f64;
        let pdb = Poe2Db::empty();
        let ov = ModelOverridesFile::default();
        // Sale occurs at 2025-06-15T12:00:00Z (`1749988800`).
        let sale_ts = parse_utc_to_epoch("2025-06-15T12:00:00Z", 0);

        let write_wf_fixture = |dir: &Path, future_price_div: f64| {
            let mut listings = Vec::new();
            // 16 PAST listings (`<= sale_ts - 3600`), priced cleanly around 5..12d
            for i in 0..16u64 {
                listings.push(serde_json::json!({
                    "id": format!("past-{i}"),
                    "base_type": "Sacred Focus",
                    "ilvl": 82,
                    "proj_es": 220 + (i as i32) * 10,
                    "listed_es": 220 + (i as i32) * 10,
                    "ele_res": 32,
                    "price_div": 4.0 + (i as f64) * 0.6,
                    "indexed_utc_secs": sale_ts - (18 - i) * 3600,
                    "source_query": "q_past",
                    "corrupted": false
                }));
            }
            // 16 FUTURE listings (`>= sale_ts + 3600`) whose price mutates wildly between dir_a and dir_b!
            for i in 0..16u64 {
                listings.push(serde_json::json!({
                    "id": format!("future-{i}"),
                    "base_type": "Sacred Focus",
                    "ilvl": 82,
                    "proj_es": 220 + (i as i32) * 10,
                    "listed_es": 220 + (i as i32) * 10,
                    "ele_res": 32,
                    "price_div": future_price_div,
                    "indexed_utc_secs": sale_ts + (i + 1) * 3600,
                    "source_query": "q_future",
                    "corrupted": false
                }));
            }
            fs::write(
                dir.join("live_surface_focus.json"),
                serde_json::to_vec(&serde_json::json!({
                    "schema_version": 1,
                    "league": "TestLeague",
                    "slot_key": "Focus",
                    "fetched_at_epoch_s": sale_ts + 20 * 3600,
                    "listings": listings
                }))
                .unwrap(),
            )
            .unwrap();
            fs::write(
                dir.join(ANGE_SALES_FILENAME),
                serde_json::to_vec(&serde_json::json!({
                    "schema_version": 1,
                    "fetched_at_utc": "2025-06-16T12:00:00Z",
                    "fetched_at_epoch_s": sale_ts + 24 * 3600,
                    "league": "TestLeague",
                    "chaos_per_div": 20.0,
                    "ex_per_div": epd,
                    "sales": [
                        {
                            "id": "wf-sale-5d",
                            "time_utc": "2025-06-15T12:00:00Z",
                            "item_name": "Causal Focus",
                            "base_type": "Sacred Focus",
                            "slot_label": "Focus",
                            "ilvl": 82,
                            "rarity": "Rare",
                            "energy_shield": 300,
                            "price_amount": 8.0,
                            "price_currency": "divine",
                            "price_label": "8d",
                            "price_div": 8.0,
                            "mods": ["+80 to maximum Energy Shield", "90% increased Energy Shield", "+32% to Cold Resistance"]
                        },
                        {
                            "id": "wf-sale-1d",
                            "time_utc": "2025-06-15T12:05:00Z",
                            "item_name": "Cheap Focus",
                            "base_type": "Sacred Focus",
                            "slot_label": "Focus",
                            "ilvl": 82,
                            "rarity": "Rare",
                            "energy_shield": 230,
                            "price_amount": 1.0,
                            "price_currency": "divine",
                            "price_label": "1d",
                            "price_div": 1.0,
                            "mods": ["+50 to maximum Energy Shield", "+20% to Fire Resistance"]
                        }
                    ]
                }))
                .unwrap(),
            )
            .unwrap();
        };

        write_wf_fixture(&dir_a.0, 2.0);
        write_wf_fixture(&dir_b.0, 250.0);

        let rep_a = evaluate_local_model_cv(&dir_a.0, epd, &pdb, &ov).unwrap();
        let rep_b = evaluate_local_model_cv(&dir_b.0, epd, &pdb, &ov).unwrap();

        // Walk-Forward evaluated both sales, while >=5d headline includes ONLY the 8d sale (N=1)!
        assert_eq!(rep_a.ange_wf_evaluated, 2);
        assert_eq!(rep_a.ange_wf_5d_headline.samples, 1);
        assert_eq!(rep_a.ange_5d_headline.samples, 1);

        // STRICT TIME-CAUSALITY PROOF: mutating future listings from 2d -> 250d must produce
        // BIT-EXACT identical Walk-Forward metrics!
        assert_eq!(
            rep_a.ange_wf_overall, rep_b.ange_wf_overall,
            "future listings (> sale_ts) must NEVER leak into Strict Walk-Forward predictions"
        );
        assert_eq!(
            rep_a.ange_wf_5d_headline, rep_b.ange_wf_5d_headline,
            "future listings (> sale_ts) must NEVER affect Walk-Forward >=5d headline scoreboard"
        );
        // Meanwhile Standard (non-causal) Ange evaluation DOES see the future listings (confirming the test actually perturbs future data!)
        assert_ne!(
            rep_a.ange_overall.hybrid.bias_log,
            rep_b.ange_overall.hybrid.bias_log,
            "sanity check: Standard Held-Out Ange sees future listings while Walk-Forward strictly excludes them"
        );
    }

    #[test]
    fn k84_ring_max_quality_and_sparse_knot_shrinkage_prevent_hallucinated_lift() {
        let now_s = 1_800_000_000u64;
        let ov = ModelOverridesFile::default();

        // 1. Bug 2A: Ring `+#% to Maximum Quality` is redundant catalyst-ceiling metadata.
        //    Training with expensive Breach Rings carrying `+20% to Maximum Quality` implicit
        //    must NOT inject a phantom multiplier onto a non-Breach Pearl Ring that stamps
        //    `+20% to Maximum Quality` without scaling its other rolls.
        assert!(
            is_redundant_local_header_mod("Ring", "+#% to Maximum Quality", false, false, false, false),
            "Ring +#% to Maximum Quality must be treated as redundant catalyst-ceiling metadata"
        );
        let mut ring_exs = Vec::new();
        for i in 0..20 {
            ring_exs.push(SlotTrainingExample {
                base_type: "Pearl Ring".into(),
                price_ex: 100.0 + (i as f64) * 4.0,
                features: vec![
                    ("+# to maximum Life".into(), 90.0),
                    ("+#% to Fire Resistance".into(), 38.0),
                ],
                sample_weight: 1.0,
                timestamp_s: now_s,
            });
            ring_exs.push(SlotTrainingExample {
                base_type: "Breach Ring".into(),
                price_ex: 3_000.0 + (i as f64) * 80.0,
                features: vec![
                    ("+#% to Maximum Quality".into(), 20.0),
                    ("+# to maximum Life".into(), 125.0),
                    ("+#% to Fire Resistance".into(), 45.0),
                ],
                sample_weight: 1.0,
                timestamp_s: now_s,
            });
        }
        let mut ring_m = LocalFactorModel::new("TestLeague");
        assert!(ring_m.fit_slot_from_examples(&ov, "Ring", &ring_exs, now_s) > 0);
        assert!(
            !ring_m.slots["Ring"].mods.contains_key("+#% to Maximum Quality"),
            "Ring model must not fit a confounded +#% to Maximum Quality curve"
        );
        let pearl_plain = ring_m.predict_from_features(
            &ov,
            "Ring",
            "Pearl Ring",
            "",
            &[
                ("+# to maximum Life".into(), 90.0),
                ("+#% to Fire Resistance".into(), 38.0),
            ],
            300.0,
        );
        let pearl_breach_unscaled = ring_m.predict_from_features(
            &ov,
            "Ring",
            "Pearl Ring",
            "",
            &[
                ("+#% to Maximum Quality".into(), 20.0),
                ("+# to maximum Life".into(), 90.0),
                ("+#% to Fire Resistance".into(), 38.0),
            ],
            300.0,
        );
        assert!(
            (pearl_breach_unscaled.price_ex - pearl_plain.price_ex).abs() < 1e-6,
            "unscaled +20% Max Quality on Pearl Ring must NOT hallucinate Breach Ring selection lift: plain={} breach={}",
            pearl_plain.price_ex,
            pearl_breach_unscaled.price_ex
        );

        // 2. Bug 2B: A 1-sample outlier mod (even with weight >= 2.0) must NOT create a knot,
        //    and a 2-sample outlier mod on a sparse slot must be strongly shrunk (never ~7x).
        let mut staff_exs = Vec::new();
        for i in 0..18 {
            staff_exs.push(SlotTrainingExample {
                base_type: "Reaping Staff".into(),
                price_ex: 120.0 + (i as f64) * 5.0,
                features: vec![
                    ("+# to Level of all Spell Skills".into(), 4.0),
                    ("#% increased Cast Speed".into(), 35.0),
                ],
                sample_weight: 1.0,
                timestamp_s: now_s,
            });
        }
        // Single high-weight outlier with a 1-sample mod
        staff_exs.push(SlotTrainingExample {
            base_type: "Gelid Staff".into(),
            price_ex: 15_000.0,
            features: vec![
                ("+# to Level of all Spell Skills".into(), 5.0),
                ("#% increased Cast Speed".into(), 42.0),
                ("#% increased Light Radius".into(), 15.0),
            ],
            sample_weight: 2.5,
            timestamp_s: now_s,
        });
        // Two expensive outliers sharing a 2-sample filler mod (`#% increased Freeze Buildup`)
        for _ in 0..2 {
            staff_exs.push(SlotTrainingExample {
                base_type: "Gelid Staff".into(),
                price_ex: 12_000.0,
                features: vec![
                    ("+# to Level of all Spell Skills".into(), 5.0),
                    ("#% increased Cast Speed".into(), 42.0),
                    ("#% increased Freeze Buildup".into(), 75.0),
                ],
                sample_weight: 1.25,
                timestamp_s: now_s,
            });
        }
        let mut staff_m = LocalFactorModel::new("TestLeague");
        assert!(staff_m.fit_slot_from_examples(&ov, "Staff", &staff_exs, now_s) > 0);
        let staff_slot = &staff_m.slots["Staff"];
        assert!(
            !staff_slot.mods.contains_key("#% increased Light Radius"),
            "1-sample outlier mod (even with weight=2.5) must never create a knot"
        );
        let base_staff = staff_m.predict_from_features(
            &ov,
            "Staff",
            "Reaping Staff",
            "",
            &[
                ("+# to Level of all Spell Skills".into(), 4.0),
                ("#% increased Cast Speed".into(), 35.0),
            ],
            300.0,
        );
        let with_freeze = staff_m.predict_from_features(
            &ov,
            "Staff",
            "Reaping Staff",
            "",
            &[
                ("+# to Level of all Spell Skills".into(), 4.0),
                ("#% increased Cast Speed".into(), 35.0),
                ("#% increased Freeze Buildup".into(), 75.0),
            ],
            300.0,
        );
        let ratio = with_freeze.price_ex / base_staff.price_ex.max(1e-6);
        assert!(
            ratio < 2.0,
            "2-sample sparse outlier mod must be strongly shrunk (never ~7x explosion), got {ratio:.2}x (base={}, freeze={})",
            base_staff.price_ex,
            with_freeze.price_ex
        );
    }

    #[test]
    fn bug4_live_surface_accumulates_duplicate_key_stats_without_double_counting_structured() {
        let row = serde_json::json!({
            "base_type": "Iron Ring",
            "item_rarity": "Rare",
            "ilvl": 82,
            "affix_count": 6,
            "rarity": 31.0,
            "chaos_res": 36.0,
            "max_life": 132.0,
            "key_stats": "i82 · Adds 1 to 4 Physical Damage to Attacks · Adds 15 to 27 Physical Damage to Attacks · 14% increased Rarity of Items found · 17% increased Rarity of Items found · +9% to Chaos Resistance · +27% to Chaos Resistance"
        });
        let feats = extract_features_from_live_surface_row(&row, "Ring");
        let find = |needle: &str| {
            feats
                .iter()
                .find(|(k, _)| k.eq_ignore_ascii_case(needle))
                .map_or(0.0, |(_, v)| *v)
        };
        assert!(
            (find("Adds # to # Physical Damage to Attacks") - 23.5).abs() < 1e-6,
            "Iron Ring implicit (2.5) + explicit (21.0) Phys must accumulate to 23.5, got {:?}",
            feats
        );
        assert!(
            (find("#% increased Rarity of Items found") - 31.0).abs() < 1e-6,
            "Structured pre-summed rarity (31.0) must NOT be double-counted by key_stats, got {:?}",
            feats
        );
        assert!(
            (find("+#% to Chaos Resistance") - 36.0).abs() < 1e-6,
            "Structured pre-summed chaos_res (36.0) must NOT be double-counted by key_stats, got {:?}",
            feats
        );
    }

    #[test]
    fn k85_load_market_sources_filters_sub_1_exalt_and_dust_currency_listings() {
        let dir = TestDir::new("k85-dust-filter");
        let ts = 1_798_600_000u64;
        let epd = 350.0;

        // 1) `live_surface_sceptre.json`: includes dust currencies (`regal`, `transmute`, `alch`,
        //    `aug`, `chance`) that previously slipped through the `price_div * epd` fallback, plus
        //    a fractional `< 1 ex` listing and a raw `price_div` below `1 / epd`, alongside 2 valid
        //    listings (`1 ex` and `1 divine`).
        let sf = serde_json::json!({
            "league": "Conquerors of Wraeclast",
            "slot_key": "Sceptre",
            "fetched_at_epoch_s": ts + 3600,
            "listings": [
                {
                    "id": "dust-regal",
                    "base_type": "Rattling Sceptre",
                    "item_rarity": "Rare",
                    "ilvl": 80,
                    "price_amount": 1.0,
                    "price_currency": "regal",
                    "price_div": 0.003,
                    "indexed_utc_secs": ts,
                    "key_stats": "i80 · Allies in your Presence deal 70% increased Damage"
                },
                {
                    "id": "dust-transmute",
                    "base_type": "Rattling Sceptre",
                    "item_rarity": "Rare",
                    "ilvl": 80,
                    "price_amount": 1.0,
                    "price_currency": "transmute",
                    "price_div": 0.003,
                    "indexed_utc_secs": ts,
                    "key_stats": "i80 · Allies in your Presence deal 70% increased Damage"
                },
                {
                    "id": "dust-half-ex",
                    "base_type": "Rattling Sceptre",
                    "item_rarity": "Rare",
                    "ilvl": 80,
                    "price_amount": 0.5,
                    "price_currency": "exalted",
                    "price_div": 0.0014,
                    "indexed_utc_secs": ts,
                    "key_stats": "i80 · Allies in your Presence deal 70% increased Damage"
                },
                {
                    "id": "dust-raw-div",
                    "base_type": "Rattling Sceptre",
                    "item_rarity": "Rare",
                    "ilvl": 80,
                    "price_div": 0.001,
                    "indexed_utc_secs": ts,
                    "key_stats": "i80 · Allies in your Presence deal 70% increased Damage"
                },
                {
                    "id": "valid-1ex",
                    "base_type": "Rattling Sceptre",
                    "item_rarity": "Rare",
                    "ilvl": 80,
                    "price_amount": 1.0,
                    "price_currency": "exalted",
                    "price_div": 0.0029,
                    "indexed_utc_secs": ts,
                    "key_stats": "i80 · Allies in your Presence deal 70% increased Damage"
                },
                {
                    "id": "valid-1div",
                    "base_type": "Rattling Sceptre",
                    "item_rarity": "Rare",
                    "ilvl": 82,
                    "price_amount": 1.0,
                    "price_currency": "divine",
                    "price_div": 1.0,
                    "indexed_utc_secs": ts,
                    "key_stats": "i82 · +4 to Level of all Minion Skills"
                }
            ]
        });
        fs::write(
            dir.0.join("live_surface_sceptre.json"),
            serde_json::to_string_pretty(&sf).unwrap(),
        )
        .unwrap();

        // 2) `live_comps_ingested.jsonl`: 1 transmute, 1 regal, 0.5 ex dust rows + 1 valid 1c row.
        let mk_ingested = |id: &str, amt: f64, cur: &str| {
            serde_json::json!({
                "schema_version": 1,
                "id": id,
                "league": "Conquerors of Wraeclast",
                "slot_key": "Sceptre",
                "query_hash": "test_sceptre_dust",
                "ingested_at_utc": "2026-12-30T12:00:00Z",
                "price_amount": amt,
                "price_currency": cur,
                "listing": { "indexed": "2026-12-30T11:00:00Z" },
                "item": {
                    "id": id,
                    "frameType": 2,
                    "baseType": "Rattling Sceptre",
                    "ilvl": 82,
                    "explicitMods": ["Allies in your Presence deal 75% increased Damage"]
                }
            })
            .to_string()
        };
        let ingested_lines = [
            mk_ingested("lc-dust-transmute", 1.0, "transmute"),
            mk_ingested("lc-dust-regal", 1.0, "regal"),
            mk_ingested("lc-dust-half-ex", 0.5, "exalted"),
            mk_ingested("lc-valid-1c", 1.0, "chaos"),
        ];
        fs::write(
            live_comps_ingested_path(&dir.0),
            ingested_lines.join("\n"),
        )
        .unwrap();

        let pdb = Poe2Db::default();
        let sources = load_market_sources(&dir.0, None, epd, &pdb, ts + 3600);
        let sceptres = sources
            .non_ange_by_slot
            .get("Sceptre")
            .expect("valid Sceptre rows retained");
        let ids: Vec<&str> = sceptres
            .iter()
            .map(|r| r.meta.listing_id.as_str())
            .collect();
        assert_eq!(
            ids.len(),
            3,
            "exactly the 3 valid (>= 1 ex) rows should survive dust filtering, got {ids:?}"
        );
        assert!(ids.contains(&"lc-valid-1c"));
        assert!(ids.contains(&"valid-1ex"));
        assert!(ids.contains(&"valid-1div"));
        assert!(!ids.contains(&"dust-regal"));
        assert!(!ids.contains(&"dust-transmute"));
        assert!(!ids.contains(&"dust-half-ex"));
        assert!(!ids.contains(&"dust-raw-div"));
        assert!(!ids.contains(&"lc-dust-transmute"));
        assert!(!ids.contains(&"lc-dust-regal"));
        assert!(!ids.contains(&"lc-dust-half-ex"));
    }

    #[test]
    fn comp_bracket_tanh_scale_2_5_and_adaptive_additive_huber_preserve_chase_tail() {
        assert!((LOCAL_MODEL_COMP_BRACKET_TANH_SCALE - 2.50).abs() < 1e-12);
        assert!((CompBracketConfig::default().tanh_scale - 2.50).abs() < 1e-12);

        let mut examples: Vec<SlotTrainingExample> = Vec::new();
        for i in 0..40 {
            examples.push(SlotTrainingExample {
                base_type: "Gold Amulet".to_string(),
                price_ex: 3.0 + (i % 3) as f64,
                features: vec![
                    ("+# to maximum Life".to_string(), 45.0),
                    ("+#% to Cold Resistance".to_string(), 18.0),
                ],
                sample_weight: 1.0,
                timestamp_s: 1_750_000_000 + i as u64,
            });
        }
        for i in 0..15 {
            examples.push(SlotTrainingExample {
                base_type: "Gold Amulet".to_string(),
                price_ex: 15_000.0, // 60 div at 250 ex/div
                features: vec![
                    ("+# to maximum Life".to_string(), 120.0),
                    ("+# to Spirit".to_string(), 48.0),
                    ("+# to Level of all Minion Skills".to_string(), 4.0),
                ],
                sample_weight: 1.0,
                timestamp_s: 1_750_001_000 + i as u64,
            });
        }

        let ov = ModelOverridesFile::default();
        let mut model = LocalFactorModel::new("Conquerors of Wraeclast");
        let knots = model.fit_slot_from_examples(&ov, "Amulet", &examples, 1_750_002_000);
        assert!(knots > 0);

        let chase_feats = vec![
            ("+# to maximum Life".to_string(), 120.0),
            ("+# to Spirit".to_string(), 48.0),
            ("+# to Level of all Minion Skills".to_string(), 4.0),
        ];
        let pred = model.predict_from_features_with_mode(
            &ov,
            "Amulet",
            "Gold Amulet",
            "",
            &chase_feats,
            250.0,
            PredictBlendMode::default_hybrid(),
        );
        let pred_div = pred.price_ex / 250.0;
        assert!(
            pred_div > 40.0 && pred_div < 85.0,
            "Hybrid pricer with adaptive Huber + tanh_scale=2.50 must accurately price 60d chase tail, got {pred_div:.2}d"
        );
    }

    #[test]
    fn p0_1_cross_slot_median_isolates_jewels_from_equipment_slots() {
        let mut model = LocalFactorModel::new("Conquerors of Wraeclast");
        let ov = ModelOverridesFile::default();
        let mk_curse = "#% faster Curse Activation";
        let mk_cast = "#% increased Cast Speed";

        let make_curve = |log_m: f64| ModFactorCurve {
            knots: vec![ModRollKnot {
                roll: 15.0,
                log_mult: log_m,
                weight: 5.0,
                samples: 5,
                last_seen_epoch_s: 1_750_000_000,
            }],
            total_samples: 5,
            last_seen_epoch_s: 1_750_000_000,
        };

        // Sapphire Jewel has a huge 7.18x (`log_mult = 1.9711`) Curse Activation curve
        let mut sapphire = SlotFactorModel::default();
        sapphire
            .mods
            .insert(mk_curse.to_string(), make_curve(1.9711));
        model.slots.insert("Sapphire Jewel".to_string(), sapphire);

        // Wand (equipment) has a 1.60x (`log_mult = 0.47`) Cast Speed curve
        let mut wand = SlotFactorModel::default();
        wand.mods.insert(mk_cast.to_string(), make_curve(0.47));
        model.slots.insert("Wand".to_string(), wand);

        // Focus (equipment) has neither curve yet
        model
            .slots
            .insert("Focus".to_string(), SlotFactorModel::default());
        // Ruby Jewel has neither curve yet
        model
            .slots
            .insert("Ruby Jewel".to_string(), SlotFactorModel::default());

        // 1. Jewel -> Equipment leakage MUST be blocked (Focus must NOT inherit Sapphire Jewel's 7.18x!)
        assert_eq!(
            model.lookup_learned_mod_mult(&ov, "Focus", mk_curse, 15.0),
            None,
            "Sapphire Jewel curve must NEVER leak onto Focus via cross-slot fallback"
        );
        // 2. Equipment -> Jewel leakage MUST also be blocked
        assert_eq!(
            model.lookup_learned_mod_mult(&ov, "Ruby Jewel", mk_cast, 15.0),
            None,
            "Equipment curve (Wand) must NEVER leak onto Ruby Jewel"
        );
        // 3. Same-class cross-slot fallback STILL works: Jewel -> Jewel and Equipment -> Equipment!
        assert!(
            model
                .lookup_learned_mod_mult(&ov, "Ruby Jewel", mk_curse, 15.0)
                .is_some_and(|m| m > 2.5),
            "Ruby Jewel should still inherit same-class Sapphire Jewel prior"
        );
        assert!(
            model
                .lookup_learned_mod_mult(&ov, "Focus", mk_cast, 15.0)
                .is_some_and(|m| m > 1.2),
            "Focus should still inherit same-class equipment (Wand) prior"
        );
    }

    #[test]
    fn item_rarity_magic_and_normal_never_receive_positive_log_mult() {
        let now_s = 1_780_000_000u64;
        let epd = 250.0_f64;
        let ov = ModelOverridesFile::default();

        // 1. Fitting layer: confound expensive 2S Magic/Normal bases (20d) with cheap 1S Rares (0.1d).
        //    Neither additive ModFactorCurve nor GBDT may learn a positive multiplier for
        //    `Item Rarity: Magic` or `Item Rarity: Normal`!
        let mut examples: Vec<SlotTrainingExample> = Vec::new();
        for _ in 0..24 {
            examples.push(SlotTrainingExample {
                base_type: "Ancestral Tiara".into(),
                price_ex: 0.10 * epd,
                features: vec![
                    ("Rune Sockets: #".into(), 1.0),
                    ("+# to Accuracy Rating".into(), 200.0),
                    ("+# to maximum Life".into(), 45.0),
                ],
                sample_weight: 1.0,
                timestamp_s: now_s,
            });
        }
        for _ in 0..14 {
            examples.push(SlotTrainingExample {
                base_type: "Ancestral Tiara".into(),
                price_ex: 18.0 * epd,
                features: vec![
                    ("Item Rarity: Magic".into(), 1.0),
                    ("Rune Sockets: #".into(), 2.0),
                    ("+# to Accuracy Rating".into(), 200.0),
                ],
                sample_weight: 1.0,
                timestamp_s: now_s,
            });
        }
        for _ in 0..14 {
            examples.push(SlotTrainingExample {
                base_type: "Ancestral Tiara".into(),
                price_ex: 15.0 * epd,
                features: vec![
                    ("Item Rarity: Normal".into(), 1.0),
                    ("Rune Sockets: #".into(), 2.0),
                ],
                sample_weight: 1.0,
                timestamp_s: now_s,
            });
        }

        let mut model = LocalFactorModel::default();
        let written = model.fit_slot_from_examples(&ov, "Helmet (INT)", &examples, now_s);
        assert!(written > 0, "expected fitted knots");
        let slot = model.slots.get("Helmet (INT)").expect("fitted helmet slot");
        for rk in ["Item Rarity: Magic", "Item Rarity: Normal"] {
            if let Some((_, curve)) = slot.get_mod_curve(rk) {
                for knot in &curve.knots {
                    assert!(
                        knot.log_mult <= 1e-12,
                        "fitted `{rk}` must never store positive log_mult, got {}",
                        knot.log_mult
                    );
                }
            }
        }
        let rare_feats = vec![
            ("Rune Sockets: #".to_string(), 1.0),
            ("+# to Accuracy Rating".to_string(), 200.0),
        ];
        let magic_feats = vec![
            ("Item Rarity: Magic".to_string(), 1.0),
            ("Rune Sockets: #".to_string(), 1.0),
            ("+# to Accuracy Rating".to_string(), 200.0),
        ];
        let normal_feats = vec![
            ("Item Rarity: Normal".to_string(), 1.0),
            ("Rune Sockets: #".to_string(), 1.0),
            ("+# to Accuracy Rating".to_string(), 200.0),
        ];
        let p_rare = model.predict_from_features_scalar(
            &ov,
            "Helmet (INT)",
            "Ancestral Tiara",
            "",
            &rare_feats,
            epd,
        );
        let p_magic = model.predict_from_features_scalar(
            &ov,
            "Helmet (INT)",
            "Ancestral Tiara",
            "",
            &magic_feats,
            epd,
        );
        let p_normal = model.predict_from_features_scalar(
            &ov,
            "Helmet (INT)",
            "Ancestral Tiara",
            "",
            &normal_feats,
            epd,
        );
        assert!(
            p_magic <= p_rare + 1e-6,
            "Magic brick ({p_magic:.4}d) must never exceed identical Rare ({p_rare:.4}d)"
        );
        assert!(
            p_normal <= p_rare + 1e-6,
            "Normal base ({p_normal:.4}d) must never exceed identical Rare ({p_rare:.4}d)"
        );

        // 2. Online observation layer: observe_poe2price must clamp positive rarity-downgrade factors.
        let mut obs_model = LocalFactorModel::default();
        obs_model.observe_poe2price(
            "Body Armour (INT)",
            "Vile Robe",
            &Poe2PriceEstimate {
                price_ex: 500.0,
                price_div: 2.0,
                confidence: 80,
                mod_factors: vec![
                    Poe2PriceModFactor {
                        factor: 20.16,
                        text: "Item Rarity: Magic".into(),
                    },
                    Poe2PriceModFactor {
                        factor: 6.07,
                        text: "Item Rarity: Normal".into(),
                    },
                ],
                ..Default::default()
            },
            now_s,
        );
        let ba_slot = obs_model.slots.get("Body Armour (INT)").unwrap();
        for rk in ["Item Rarity: Magic", "Item Rarity: Normal"] {
            let (_, c) = ba_slot.get_mod_curve(rk).expect("observed rarity curve");
            assert!(
                c.knots.iter().all(|k| k.log_mult <= 1e-12),
                "observe_poe2price must clamp `{rk}` log_mult <= 0, got {:?}",
                c.knots
            );
        }

        // 3. Pre-reseed serialized inference layer: even if an existing local_factor_model.json
        //    already contains poisoned `log_mult = +3.004` (20.16x) and a poisoned GBDT tree giving
        //    `+2.5` to Magic, inference MUST immediately clamp it to <= 1.0x!
        let mut poisoned = LocalFactorModel::default();
        let mut pslot = SlotFactorModel::default();
        pslot.base_ex_by_type.insert(
            DEFAULT_BASE_TYPE_KEY.to_string(),
            DecayedStat {
                value: 10.0,
                weight: 10.0,
                samples: 20,
                last_seen_epoch_s: now_s,
            },
        );
        let poisoned_curve = |lm: f64| ModFactorCurve {
            knots: vec![ModRollKnot {
                roll: 1.0,
                log_mult: lm,
                weight: 10.0,
                samples: 10,
                last_seen_epoch_s: now_s,
            }],
            total_samples: 10,
            last_seen_epoch_s: now_s,
        };
        pslot
            .mods
            .insert("Item Rarity: Magic".into(), poisoned_curve(3.004));
        pslot
            .mods
            .insert("Item Rarity: Normal".into(), poisoned_curve(1.803));
        let mut poisoned_gbdt = SlotGbdtModel::default();
        poisoned_gbdt.feature_names =
            vec!["Item Rarity: Magic".into(), GBDT_RARITY_RARE_FEAT.into()];
        poisoned_gbdt.base_score = 10.0_f64.ln();
        poisoned_gbdt.learning_rate = 1.0;
        poisoned_gbdt.trees = vec![crate::gbdt::GbdtTree {
            nodes: vec![
                crate::gbdt::GbdtNode {
                    feature_idx: 0,
                    threshold: 0.5,
                    left: 1,
                    right: 2,
                    value: 0.0,
                },
                crate::gbdt::GbdtNode {
                    feature_idx: -1,
                    threshold: 0.0,
                    left: 0,
                    right: 0,
                    value: 0.0,
                },
                crate::gbdt::GbdtNode {
                    feature_idx: -1,
                    threshold: 0.0,
                    left: 0,
                    right: 0,
                    value: 2.5,
                },
            ],
        }];
        poisoned_gbdt.train_samples = 60;
        poisoned_gbdt.train_mae_log = 0.2;
        poisoned_gbdt.min_train_log_ex = 1.0;
        poisoned_gbdt.max_train_log_ex = 10.0;
        pslot.gbdt = Some(poisoned_gbdt);
        poisoned.slots.insert("Focus".into(), pslot);

        let mult_mag = poisoned
            .lookup_learned_mod_mult(&ov, "Focus", "Item Rarity: Magic", 1.0)
            .expect("magic lookup");
        let mult_norm = poisoned
            .lookup_learned_mod_mult(&ov, "Focus", "Item Rarity: Normal", 1.0)
            .expect("normal lookup");
        assert!(mult_mag <= 1.0 + 1e-9, "poisoned Magic mult must clamp <= 1.0, got {mult_mag}");
        assert!(mult_norm <= 1.0 + 1e-9, "poisoned Normal mult must clamp <= 1.0, got {mult_norm}");

        let p_poison_rare = poisoned.predict_from_features_scalar(
            &ov,
            "Focus",
            "Leyline Focus",
            "",
            &[],
            epd,
        );
        let p_poison_magic = poisoned.predict_from_features_scalar(
            &ov,
            "Focus",
            "Leyline Focus",
            "",
            &[("Item Rarity: Magic".into(), 1.0)],
            epd,
        );
        let p_poison_normal = poisoned.predict_from_features_scalar(
            &ov,
            "Focus",
            "Leyline Focus",
            "",
            &[("Item Rarity: Normal".into(), 1.0)],
            epd,
        );
        assert!(
            p_poison_magic <= p_poison_rare + 1e-6,
            "pre-reseed poisoned Magic ({p_poison_magic:.4}d) must never exceed Rare ({p_poison_rare:.4}d)"
        );
        assert!(
            p_poison_normal <= p_poison_rare + 1e-6,
            "pre-reseed poisoned Normal ({p_poison_normal:.4}d) must never exceed Rare ({p_poison_rare:.4}d)"
        );
    }

    #[test]
    fn bug15b_local_model_extracts_ilvl_82_breakpoint_feature() {
        let pdb = Poe2Db::default();
        let tiara_i82 = "\
Item Class: Helmets
Rarity: Normal
Exceptional Ancestral Tiara
--------
Energy Shield: 97
--------
Sockets: S S
--------
Item Level: 82";
        let tiara_i81 = tiara_i82.replace("Item Level: 82", "Item Level: 81");
        let p82 = parse_poe2_item(tiara_i82, &pdb).expect("parse i82 tiara");
        let p81 = parse_poe2_item(&tiara_i81, &pdb).expect("parse i81 tiara");
        let f82 = extract_model_features(tiara_i82, &p82);
        let f81 = extract_model_features(&tiara_i81, &p81);

        assert!(
            f82.iter().any(|(k, v)| k == "Item Level >= 82" && (*v - 1.0).abs() < 1e-9),
            "Bug 15B: i82 item must emit `Item Level >= 82 = 1.0`, got {f82:?}"
        );
        assert!(
            !f81.iter().any(|(k, _)| k == "Item Level >= 82"),
            "Bug 15B: i81 item must NOT emit `Item Level >= 82`, got {f81:?}"
        );

        // Verify live_surface JSON extraction also emits `Item Level >= 82` strictly for ilvl >= 82.
        let row82 = serde_json::json!({
            "base_type": "Ancestral Tiara",
            "item_rarity": "Normal",
            "sockets": 2,
            "ilvl": 82,
            "energy_shield": 97
        });
        let row81 = serde_json::json!({
            "base_type": "Ancestral Tiara",
            "item_rarity": "Normal",
            "sockets": 2,
            "ilvl": 81,
            "energy_shield": 97
        });
        let sf82 = extract_features_from_live_surface_row(&row82, "Helmet (INT)");
        let sf81 = extract_features_from_live_surface_row(&row81, "Helmet (INT)");
        assert!(
            sf82.iter().any(|(k, v)| k == "Item Level >= 82" && (*v - 1.0).abs() < 1e-9),
            "Bug 15B: live_surface i82 row must emit `Item Level >= 82`, got {sf82:?}"
        );
        assert!(
            !sf81.iter().any(|(k, _)| k == "Item Level >= 82"),
            "Bug 15B: live_surface i81 row must NOT emit `Item Level >= 82`, got {sf81:?}"
        );

        // Verify training builds both GBDT feature AND CompPrototype vocab feature for `Item Level >= 82`,
        // keeping `i81` priced strictly below `i82` when market data has a 45d i82 vs 9d i81 gap!
        let epd = 250.0;
        let now_s = 1_750_000_000;
        let mut examples: Vec<SlotTrainingExample> = Vec::new();
        for _ in 0..20 {
            examples.push(SlotTrainingExample {
                base_type: "Ancestral Tiara".into(),
                price_ex: 45.0 * epd,
                features: sf82.clone(),
                sample_weight: 1.0,
                timestamp_s: now_s,
            });
            examples.push(SlotTrainingExample {
                base_type: "Ancestral Tiara".into(),
                price_ex: 9.0 * epd,
                features: sf81.clone(),
                sample_weight: 1.0,
                timestamp_s: now_s,
            });
        }
        let mut model = LocalFactorModel::new("Test");
        let ov = ModelOverridesFile::default();
        assert!(model.fit_slot_from_examples(&ov, "Helmet (INT)", &examples, now_s) > 0);
        let slot = model.slots.get("Helmet (INT)").expect("Helmet slot fitted");
        assert!(
            slot.comp_feature_vocab
                .iter()
                .any(|f| f == "Item Level >= 82"),
            "Bug 15B: `Item Level >= 82` must enter comp_feature_vocab, got {:?}",
            slot.comp_feature_vocab
        );
        let pred_82 = model.predict_item_local_scalar(&ov, "Helmet (INT)", "Ancestral Tiara", tiara_i82, &p82, epd);
        let pred_81 = model.predict_item_local_scalar(&ov, "Helmet (INT)", "Ancestral Tiara", &tiara_i81, &p81, epd);
        assert!(
            pred_82 > pred_81 * 2.0,
            "Bug 15B: i82 Ancestral Tiara ({pred_82:.2}d) must price sharply above i81 ({pred_81:.2}d)"
        );
    }

    #[test]
    fn bug16a_archetype_discovery_requires_min_support_10_and_excludes_exceptional_sockets_from_0s_archetypes() {
        let pdb = Poe2Db::load_from_str(
            r#"{
              "Gloves (STR)": {
                "prefix": [
                  {"family":"LocalArmour","tags":["defences"],"tiers":[
                    {"ilvl":78,"weight":300,"str":"+(65—75) to Armour","name":"Lacquered"}
                  ]},
                  {"family":"IncreasedLife","tags":["life"],"tiers":[
                    {"ilvl":72,"weight":500,"str":"+(85—95) to maximum Life","name":"Athlete's"}
                  ]},
                  {"family":"AddedPhysicalDamage","tags":["attack"],"tiers":[
                    {"ilvl":65,"weight":500,"str":"Adds (10—14) to (18—22) Physical Damage to Attacks","name":"Flaring"}
                  ]}
                ],
                "suffix": [
                  {"family":"AttackSpeed","tags":["attack","speed"],"tiers":[
                    {"ilvl":60,"weight":500,"str":"(16—18)% increased Attack Speed","name":"of Skill"}
                  ]},
                  {"family":"FireResistance","tags":["fire","resistance"],"tiers":[
                    {"ilvl":60,"weight":1000,"str":"+(36—40)% to Fire Resistance","name":"of the Magma"}
                  ]}
                ],
                "perfect_essence": [
                  {"gen":"suffix","ilvl":1,"name":"Essence of Horror","family":"SoulCore","is_alloy":false,"str":"60% increased effect of Socketed Augment Items"}
                ]
              }
            }"#,
        )
        .expect("parse Gloves (STR) pdb");

        let epd = 250.0;
        let now_s = 1_750_000_000;
        let mut examples: Vec<SlotTrainingExample> = Vec::new();

        // 30 cheap 0S/1S Massive Mitts (0.3d)
        for _ in 0..30 {
            examples.push(SlotTrainingExample {
                base_type: "Massive Mitts".into(),
                price_ex: 0.30 * epd,
                features: vec![
                    ("Armour: #".into(), 90.0),
                    ("+#% to Fire Resistance".into(), 38.0),
                ],
                sample_weight: 1.0,
                timestamp_s: now_s,
            });
        }
        // Only 8 sparse 0S mirror-outlier listings at 125d (`support = 8 < 10`): MUST NOT emit!
        for _ in 0..8 {
            examples.push(SlotTrainingExample {
                base_type: "Massive Mitts".into(),
                price_ex: 125.0 * epd,
                features: vec![
                    ("Armour: #".into(), 280.0),
                    ("+# to maximum Life".into(), 90.0),
                    ("Adds # to # Physical Damage to Attacks".into(), 14.0),
                    ("#% increased Attack Speed".into(), 18.0),
                ],
                sample_weight: 1.0,
                timestamp_s: now_s,
            });
        }
        // 10 clean 2S Normal Massive Mitts bases (1.0d) so the 2S bucket has a realistic base floor.
        for _ in 0..10 {
            examples.push(SlotTrainingExample {
                base_type: "Massive Mitts".into(),
                price_ex: 1.0 * epd,
                features: vec![
                    ("Armour: #".into(), 145.0),
                    ("Rune Sockets: #".into(), 2.0),
                    ("Item Rarity: Normal".into(), 1.0),
                ],
                sample_weight: 1.0,
                timestamp_s: now_s,
            });
        }
        // 16 expensive 2S Exceptional gloves at 50d: MUST stay isolated to `min_sockets = 2`
        // and NEVER contaminate `min_sockets = 0`!
        for _ in 0..16 {
            examples.push(SlotTrainingExample {
                base_type: "Massive Mitts".into(),
                price_ex: 50.0 * epd,
                features: vec![
                    ("Armour: #".into(), 300.0),
                    ("Rune Sockets: #".into(), 2.0),
                    ("+# to maximum Life".into(), 90.0),
                    ("#% increased Attack Speed".into(), 18.0),
                    ("#% increased effect of Socketed Augment Items".into(), 60.0),
                ],
                sample_weight: 1.0,
                timestamp_s: now_s,
            });
        }

        let archs = discover_slot_archetypes("Gloves (STR)", &examples, epd, &pdb);
        for a in &archs {
            assert!(
                a.support >= 10,
                "Bug 16A: discovered archetype must have support >= 10, got {a:?}"
            );
        }
        assert!(
            !archs.iter().any(|a| a.min_sockets == 0),
            "Bug 16A: 0S bucket with only n=8 outliers + 16 2S Exceptional items must NOT emit any 0S archetype, got {archs:?}"
        );
        assert!(
            archs.iter().any(|a| a.min_sockets == 2 && a.support >= 10),
            "Bug 16A: legitimate n=16 2S archetype must still be discovered: {archs:?}"
        );
    }

    #[test]
    fn bug18_ilvl82_feature_regularized_on_sparse_slots_and_clamped_to_2x() {
        let pdb = Poe2Db::default();
        let epd = 250.0;
        let now_s = now_epoch_secs();
        let ov = ModelOverridesFile::default();

        let helm_i82 = "\
Item Class: Helmets
Rarity: Rare
Grim Crown
Imperial Greathelm
--------
Armour: 420 (augmented)
--------
Item Level: 82
--------
+85 to maximum Life
+38% to Fire Resistance";
        let helm_i81 = helm_i82.replace("Item Level: 82", "Item Level: 81");
        let p82 = parse_poe2_item(helm_i82, &pdb).expect("parse i82 greathelm");
        let p81 = parse_poe2_item(&helm_i81, &pdb).expect("parse i81 greathelm");

        // 1. Sparse slot (`n = 33`, only `14` i82+ high-priced samples — exact Helmet (STR) bug):
        //    - `Item Level >= 82` must NOT be fitted (requires >= 20 samples).
        //    - GBDT must NOT split on `Item Level >= 82`.
        //    - Confidence must stay strictly < 50% (`[LOW_CONF]`) since n_protos = 33 < 50.
        let mut sparse_examples: Vec<SlotTrainingExample> = Vec::new();
        for i in 0..19usize {
            sparse_examples.push(SlotTrainingExample {
                base_type: "Imperial Greathelm".into(),
                price_ex: (0.5 + (i % 3) as f64 * 0.2) * epd,
                features: vec![
                    ("Armour: #".into(), 380.0 + (i % 4) as f64 * 20.0),
                    ("+# to maximum Life".into(), 80.0),
                    ("+#% to Fire Resistance".into(), 35.0),
                ],
                sample_weight: 1.0,
                timestamp_s: now_s,
            });
        }
        for i in 0..14usize {
            sparse_examples.push(SlotTrainingExample {
                base_type: "Imperial Greathelm".into(),
                price_ex: (25.0 + (i % 3) as f64 * 5.0) * epd,
                features: vec![
                    ("Armour: #".into(), 420.0 + (i % 4) as f64 * 20.0),
                    ("+# to maximum Life".into(), 85.0),
                    ("+#% to Fire Resistance".into(), 38.0),
                    ("Item Level >= 82".into(), 1.0),
                ],
                sample_weight: 1.0,
                timestamp_s: now_s,
            });
        }
        assert_eq!(sparse_examples.len(), 33);

        let mut sparse_model = LocalFactorModel::new("Test");
        assert!(sparse_model.fit_slot_from_examples(&ov, "Helmet (STR)", &sparse_examples, now_s) > 0);
        let sparse_slot = sparse_model.slots.get("Helmet (STR)").expect("Helmet (STR) fitted");
        assert!(
            !sparse_slot.mods.contains_key("Item Level >= 82"),
            "Bug 18: sparse slot with only 14 i82 samples must NOT fit `Item Level >= 82` curve"
        );
        if let Some(ref gbdt) = sparse_slot.gbdt {
            assert!(
                !gbdt.feature_names.iter().any(|f| f == "Item Level >= 82"),
                "Bug 18: GBDT must NOT admit `Item Level >= 82` with only 14 samples: {:?}",
                gbdt.feature_names
            );
        }
        let pred_s82 = sparse_model.predict_item_local(
            &ov,
            "Helmet (STR)",
            "Imperial Greathelm",
            helm_i82,
            &p82,
            epd,
        );
        let pred_s81 = sparse_model.predict_item_local(
            &ov,
            "Helmet (STR)",
            "Imperial Greathelm",
            &helm_i81,
            &p81,
            epd,
        );
        assert!(
            pred_s82.confidence < 50,
            "Bug 18: sparse slot (n_protos=33 < 50) must stay below 50% confidence gate, got {}%",
            pred_s82.confidence
        );
        assert!(
            pred_s82.price_div <= pred_s81.price_div * 1.25 + 1e-4,
            "Bug 18: sparse 14-sample i82 slot must NOT invent a 4.8x jump (i82={:.2}d vs i81={:.2}d)",
            pred_s82.price_div,
            pred_s81.price_div
        );

        // 2. Pre-reseed poisoned slot (14 samples, log_mult=1.5702 = 4.81x): inference guard must
        //    ignore `samples < 20` and clamp any `samples >= 20` curve to `[0.0, 0.70]` (<= ~2.01x).
        let mut poisoned_model = sparse_model.clone();
        let ps = poisoned_model.slots.get_mut("Helmet (STR)").unwrap();
        ps.mods.insert(
            "Item Level >= 82".to_string(),
            ModFactorCurve {
                knots: vec![ModRollKnot {
                    roll: 1.0,
                    log_mult: 1.5702,
                    weight: 14.0,
                    samples: 14,
                    last_seen_epoch_s: now_s,
                }],
                total_samples: 14,
                last_seen_epoch_s: now_s,
            },
        );
        let p_pois82 = poisoned_model.predict_item_local(
            &ov,
            "Helmet (STR)",
            "Imperial Greathelm",
            helm_i82,
            &p82,
            epd,
        );
        let p_pois81 = poisoned_model.predict_item_local(
            &ov,
            "Helmet (STR)",
            "Imperial Greathelm",
            &helm_i81,
            &p81,
            epd,
        );
        assert!(
            (p_pois82.price_div - p_pois81.price_div).abs() <= p_pois81.price_div * 0.25 + 1e-4,
            "Bug 18 inference guard: pre-reseed 14-sample `Item Level >= 82` (log_mult=1.57) must be ignored (i82={:.2}d vs i81={:.2}d)",
            p_pois82.price_div,
            p_pois81.price_div
        );

        // 3. Well-supported slot (`n = 60`, 30 i82 at 50d vs 30 i81 at 1d):
        //    - `Item Level >= 82` IS learned (`total_samples >= 20`),
        //    - Its additive `log_mult` is strictly clamped to `[0.0, 0.70]` (<= ~2.01x),
        //    - Confidence clears >= 50% once `n_protos = 60 >= 50`.
        let mut dense_examples: Vec<SlotTrainingExample> = Vec::new();
        for i in 0..30usize {
            dense_examples.push(SlotTrainingExample {
                base_type: "Imperial Greathelm".into(),
                price_ex: 1.0 * epd,
                features: vec![
                    ("Armour: #".into(), 420.0 + (i % 3) as f64 * 10.0),
                    ("+# to maximum Life".into(), 85.0),
                    ("+#% to Fire Resistance".into(), 38.0),
                ],
                sample_weight: 1.0,
                timestamp_s: now_s,
            });
            dense_examples.push(SlotTrainingExample {
                base_type: "Imperial Greathelm".into(),
                price_ex: 50.0 * epd,
                features: vec![
                    ("Armour: #".into(), 420.0 + (i % 3) as f64 * 10.0),
                    ("+# to maximum Life".into(), 85.0),
                    ("+#% to Fire Resistance".into(), 38.0),
                    ("Item Level >= 82".into(), 1.0),
                ],
                sample_weight: 1.0,
                timestamp_s: now_s,
            });
        }
        let mut dense_model = LocalFactorModel::new("Test");
        assert!(dense_model.fit_slot_from_examples(&ov, "Helmet (STR)", &dense_examples, now_s) > 0);
        let dense_slot = dense_model.slots.get("Helmet (STR)").unwrap();
        let ilvl_curve = dense_slot
            .mods
            .get("Item Level >= 82")
            .expect("dense slot (30 i82 samples >= 20) must fit `Item Level >= 82`");
        assert!(ilvl_curve.total_samples >= 20);
        for knot in &ilvl_curve.knots {
            assert!(
                knot.log_mult >= -1e-6 && knot.log_mult <= ILVL_82_MAX_LOG_MULT + 1e-4,
                "Bug 18: `Item Level >= 82` log_mult must be clamped to [0.0, 0.70], got {}",
                knot.log_mult
            );
        }
        let pred_d82 = dense_model.predict_item_local(
            &ov,
            "Helmet (STR)",
            "Imperial Greathelm",
            helm_i82,
            &p82,
            epd,
        );
        assert!(
            pred_d82.confidence >= 50,
            "Bug 18: well-supported slot (n_protos=60 >= 50) must clear 50% confidence gate, got {}%",
            pred_d82.confidence
        );
    }

    #[test]
    fn bug19a_comp_bracket_classifies_multi_extra_valuable_mod_comp_as_ceil_not_floor_or_near() {
        let now_s = 1_800_000_000u64;
        let epd = 250.0_f64;

        let mut slot = SlotFactorModel {
            comp_base_types: vec!["Blacksteel Gauntlets".to_string()],
            comp_feature_vocab: vec![
                "Rune Sockets: #".to_string(),
                "+# to Level of all Melee Skills".to_string(),
                "#% increased Attack Speed".to_string(),
                "#% increased effect of Socketed Augment Items".to_string(),
                "Adds # to # Physical Damage to Attacks".to_string(),
                "Adds # to # Lightning Damage to Attacks".to_string(),
                "Adds # to # Cold Damage to Attacks".to_string(),
            ],
            ..Default::default()
        };

        // 10 finished 6-mod mirror comps (89d..500d) with +2 Melee + 15% AS + Horror + 3x Flat Dmg.
        // Even if `model_ln_ex` is equal to or below `q_model_ln_ex` (so naive `delta >= 0`),
        // these comps carry +3.1 log_mult of unpaid positive affixes absent from a 2-mod query!
        for (i, &div) in [89.0, 110.0, 130.0, 160.0, 190.0, 220.0, 230.0, 300.0, 400.0, 500.0]
            .iter()
            .enumerate()
        {
            slot.comp_prototypes.push(CompPrototype {
                base_type_id: 0,
                ln_clear_ex: (div * epd).ln() as f32,
                model_ln_ex: (180.0 * epd).ln() as f32,
                total_score: 5.5,
                sample_weight: 1.0,
                observed_epoch_s: now_s - (i as u64) * 60,
                val_feats: vec![
                    (0, 0.8),  // Rune Sockets: # (header - excluded from extra_pos_log_lift)
                    (1, 1.0),  // +2 Melee
                    (2, 0.7),  // 15% AS
                    (3, 1.2),  // Horror (unpaid on 2-mod!)
                    (4, 0.8),  // T1 Flat Phys (unpaid on 2-mod!)
                    (5, 0.6),  // T1 Flat Light (unpaid on 2-mod!)
                    (6, 0.5),  // T1 Flat Cold (unpaid on 2-mod!)
                ],
            });
        }

        // Query: 2-mod Rare Blacksteel Gauntlets (+2 Melee + 15% AS ONLY, ZERO prefixes, ZERO Horror)
        let q_2mod = vec![
            ("Rune Sockets: #", 0.8),
            ("+# to Level of all Melee Skills", 1.0),
            ("#% increased Attack Speed", 0.7),
        ];
        // Deliberately pass a high `q_model_ln_ex` (200d) so naive `delta = ln(200) - ln(180) > 0`
        // would have classified 6-mod mirror comps as Floor/Near!
        let (ln_2mod, sum_2mod) = slot
            .predict_comp_bracket_with_config(
                "Blacksteel Gauntlets",
                (200.0 * epd).ln(),
                &q_2mod,
                epd,
                CompBracketConfig::default(),
                Some(now_s),
            )
            .expect("2-mod comp bracket");
        let div_2mod = ln_2mod.exp() / epd;
        assert_eq!(
            sum_2mod.n_floor, 0,
            "Bug 19A: 6-mod mirror comps MUST NOT classify as Floor for a 2-mod Rare! summary={sum_2mod:?}"
        );
        assert_eq!(
            sum_2mod.n_near, 0,
            "Bug 19A: 6-mod mirror comps MUST NOT classify as Near for a 2-mod Rare! summary={sum_2mod:?}"
        );
        assert!(
            sum_2mod.n_ceiling > 0,
            "Bug 19A: 6-mod mirror comps MUST classify as Ceil for a 2-mod Rare! summary={sum_2mod:?}"
        );
        assert!(
            div_2mod < 80.0,
            "Bug 19A: 2-mod Rare bracket price ({div_2mod:.2}d) must be pulled sharply below 89d-500d 6-mod mirror comps!"
        );

        // Matched 6-mod Rare query MUST still classify those exact 6-mod comps as Near (zero regression)!
        let q_6mod = vec![
            ("Rune Sockets: #", 0.8),
            ("+# to Level of all Melee Skills", 1.0),
            ("#% increased Attack Speed", 0.7),
            ("#% increased effect of Socketed Augment Items", 1.2),
            ("Adds # to # Physical Damage to Attacks", 0.8),
            ("Adds # to # Lightning Damage to Attacks", 0.6),
            ("Adds # to # Cold Damage to Attacks", 0.5),
        ];
        let (_, sum_6mod) = slot
            .predict_comp_bracket_with_config(
                "Blacksteel Gauntlets",
                (180.0 * epd).ln(),
                &q_6mod,
                epd,
                CompBracketConfig::default(),
                Some(now_s),
            )
            .expect("6-mod comp bracket");
        assert!(
            sum_6mod.n_near > 0 && sum_6mod.n_ceiling == 0,
            "Bug 19A: matched 6-mod Rare must still classify identical 6-mod comps as Near: {sum_6mod:?}"
        );

        // Fix 21A: A 6-mod peer query with DIFFERENT positive affixes of equal total lift
        // (`net_extra_lift ~ 0`, `q_affix_count == p_affix_count == 6`) MUST stay an unbiased
        // `Near` peer (never forced to `Ceil` with negative bias!).
        slot.comp_feature_vocab.push("Adds # to # Fire Damage to Attacks".to_string());
        slot.comp_feature_vocab.push("+#% to Chaos Resistance".to_string());
        let q_6mod_peer = vec![
            ("Rune Sockets: #", 0.8),
            ("+# to Level of all Melee Skills", 1.0),
            ("#% increased Attack Speed", 0.7),
            ("#% increased effect of Socketed Augment Items", 1.2),
            ("Adds # to # Physical Damage to Attacks", 0.8),
            ("Adds # to # Fire Damage to Attacks", 0.6),
            ("+#% to Chaos Resistance", 0.5),
        ];
        let (_, sum_peer) = slot
            .predict_comp_bracket_with_config(
                "Blacksteel Gauntlets",
                (180.0 * epd).ln(),
                &q_6mod_peer,
                epd,
                CompBracketConfig::default(),
                Some(now_s),
            )
            .expect("6-mod peer comp bracket");
        assert!(
            sum_peer.n_near > 0 && sum_peer.n_ceiling == 0,
            "Fix 21A: 6-mod peer query with equal-lift distinct affixes must stay Near, not Ceil: {sum_peer:?}"
        );

        // When real 2-mod comps (14d) exist alongside 6-mod mirror comps (220d), the extra-mod
        // distance penalty must pull the 2-mod query toward the real 2-mod comps!
        for i in 0..8u64 {
            slot.comp_prototypes.push(CompPrototype {
                base_type_id: 0,
                ln_clear_ex: (14.0 * epd).ln() as f32,
                model_ln_ex: (20.0 * epd).ln() as f32,
                total_score: 2.5,
                sample_weight: 1.0,
                observed_epoch_s: now_s - i * 60,
                val_feats: vec![(0, 0.8), (1, 1.0), (2, 0.7)],
            });
        }
        let (ln_mixed, sum_mixed) = slot
            .predict_comp_bracket_with_config(
                "Blacksteel Gauntlets",
                (20.0 * epd).ln(),
                &q_2mod,
                epd,
                CompBracketConfig::default(),
                Some(now_s),
            )
            .expect("mixed 2-mod comp bracket");
        let div_mixed = ln_mixed.exp() / epd;
        assert!(
            div_mixed < 25.0,
            "Bug 19A: with real 14d 2-mod comps present, 2-mod query must track ~14d (not 220d mirror comps): {div_mixed:.2}d ({sum_mixed:?})"
        );
    }

    #[test]
    fn bug19b_archetype_price_discounts_unpaid_extra_mods_outside_target_families() {
        let pdb = Poe2Db::load_from_str(
            r#"{
              "Gloves (STR/DEX)": {
                "prefix": [
                  {"family":"AddedPhysicalDamage","tags":["attack","physical"],"tiers":[
                    {"ilvl":65,"weight":500,"str":"Adds (10—14) to (18—22) Physical Damage to Attacks","name":"Flaring"}
                  ]},
                  {"family":"AddedLightningDamage","tags":["attack","lightning"],"tiers":[
                    {"ilvl":65,"weight":500,"str":"Adds (2—4) to (38—46) Lightning Damage to Attacks","name":"Arcing"}
                  ]},
                  {"family":"IncreasedLife","tags":["life"],"tiers":[
                    {"ilvl":65,"weight":500,"str":"+(80—95) to maximum Life","name":"Athlete's"}
                  ]}
                ],
                "suffix": [
                  {"family":"IncreaseSocketedGemLevel","tags":["attack","gem"],"tiers":[
                    {"ilvl":60,"weight":500,"str":"+2 to Level of all Melee Skills","name":"of Dueling"}
                  ]},
                  {"family":"AttackSpeed","tags":["attack","speed"],"tiers":[
                    {"ilvl":60,"weight":500,"str":"(14—16)% increased Attack Speed","name":"of Skill"}
                  ]},
                  {"family":"FireResistance","tags":["fire","resistance"],"tiers":[
                    {"ilvl":60,"weight":1000,"str":"+(36—40)% to Fire Resistance","name":"of the Magma"}
                  ]}
                ],
                "perfect_essence": [
                  {"gen":"suffix","ilvl":1,"name":"Essence of Horror","family":"SoulCore","is_alloy":false,"str":"60% increased effect of Socketed Augment Items"}
                ]
              }
            }"#,
        )
        .expect("parse Gloves (STR/DEX) pdb");

        let epd = 250.0;
        let now_s = 1_750_000_000;
        let mut examples: Vec<SlotTrainingExample> = Vec::new();

        // 24 cheap 2S Normal/Rare bases at 2d so base floor is 2d
        for _ in 0..12 {
            examples.push(SlotTrainingExample {
                base_type: "Blacksteel Gauntlets".into(),
                price_ex: 2.0 * epd,
                features: vec![
                    ("Rune Sockets: #".into(), 2.0),
                    ("Item Rarity: Normal".into(), 1.0),
                ],
                sample_weight: 1.0,
                timestamp_s: now_s,
            });
            examples.push(SlotTrainingExample {
                base_type: "Blacksteel Gauntlets".into(),
                price_ex: 2.5 * epd,
                features: vec![
                    ("Rune Sockets: #".into(), 2.0),
                    ("+#% to Fire Resistance".into(), 38.0),
                ],
                sample_weight: 1.0,
                timestamp_s: now_s,
            });
        }
        // 16 expensive 6-mod mirror gloves at 220d carrying +2 Melee + 15% AS PLUS unpaid
        // Horror + Flat Phys + Flat Light (split Horror across 8/16 so +Melee + AS is the
        // dominant 2-mod pair, with huge unpaid mods on every listing!).
        for i in 0..16usize {
            let mut feats = vec![
                ("Rune Sockets: #".into(), 2.0),
                ("+# to Level of all Melee Skills".into(), 2.0),
                ("#% increased Attack Speed".into(), 15.0),
                ("Adds # to # Physical Damage to Attacks".into(), 16.0),
                ("Adds # to # Lightning Damage to Attacks".into(), 24.0),
            ];
            if i % 2 == 0 {
                feats.push(("#% increased effect of Socketed Augment Items".into(), 60.0));
            } else {
                feats.push(("+# to maximum Life".into(), 88.0));
            }
            examples.push(SlotTrainingExample {
                base_type: "Blacksteel Gauntlets".into(),
                price_ex: 220.0 * epd,
                features: feats,
                sample_weight: 1.0,
                timestamp_s: now_s,
            });
        }

        // Build a SlotFactorModel whose learned positive `log_mult` curves attribute strong lift
        // to Horror (+1.2), Flat Phys (+0.8), Flat Light (+0.6), and Life (+0.5).
        let mk_curve = |roll: f64, lm: f64| ModFactorCurve {
            knots: vec![ModRollKnot {
                roll,
                log_mult: lm,
                weight: 20.0,
                samples: 20,
                last_seen_epoch_s: now_s,
            }],
            total_samples: 20,
            last_seen_epoch_s: now_s,
        };
        let mut slot_model = SlotFactorModel::default();
        slot_model
            .mods
            .insert("+# to Level of all Melee Skills".into(), mk_curve(2.0, 0.9));
        slot_model
            .mods
            .insert("#% increased Attack Speed".into(), mk_curve(15.0, 0.7));
        slot_model.mods.insert(
            "#% increased effect of Socketed Augment Items".into(),
            mk_curve(60.0, 1.2),
        );
        slot_model.mods.insert(
            "Adds # to # Physical Damage to Attacks".into(),
            mk_curve(16.0, 0.8),
        );
        slot_model.mods.insert(
            "Adds # to # Lightning Damage to Attacks".into(),
            mk_curve(24.0, 0.6),
        );
        slot_model
            .mods
            .insert("+# to maximum Life".into(), mk_curve(88.0, 0.5));

        let raw_archs = discover_slot_archetypes("Gloves (STR/DEX)", &examples, epd, &pdb);
        let disc_archs = discover_slot_archetypes_with_slot_model(
            "Gloves (STR/DEX)",
            &examples,
            epd,
            &pdb,
            Some(&slot_model),
        );
        assert!(
            !raw_archs.is_empty() && !disc_archs.is_empty(),
            "both raw and discounted archetype discovery must find the 2S cluster"
        );
        let raw_p = raw_archs[0].market_price_div;
        let disc_p = disc_archs[0].market_price_div;
        assert!(
            raw_p >= 200.0,
            "undiscounted baseline should reflect raw 220d mirror comps, got {raw_p:.2}d"
        );
        assert!(
            disc_p <= raw_p * 0.60,
            "Bug 19B: archetype price with unpaid extra mods ({disc_p:.2}d) must be heavily discounted below raw {raw_p:.2}d (targets={:?})",
            disc_archs[0].target_families
        );
    }

    #[test]
    fn exceptional_socket_item_with_sparse_exc_prototypes_is_confidence_gated() {
        let epd = 250.0;
        let now_s = now_epoch_secs();

        let mk_curve = |roll: f64, lm: f64, n: u64| ModFactorCurve {
            knots: vec![ModRollKnot {
                roll,
                log_mult: lm,
                weight: n as f64,
                samples: n,
                last_seen_epoch_s: now_s,
            }],
            total_samples: n,
            last_seen_epoch_s: now_s,
        };

        let mut slot = SlotFactorModel {
            eval_count: 119,
            rolling_abs_log_err: 0.22,
            ..Default::default()
        };
        slot.base_ex_by_type.insert(
            DEFAULT_BASE_TYPE_KEY.into(),
            DecayedStat {
                value: 2.0 * epd,
                weight: 119.0,
                samples: 119,
                last_seen_epoch_s: now_s,
            },
        );
        slot.base_ex_by_type.insert(
            "Falconer's Jacket".into(),
            DecayedStat {
                value: 2.5 * epd,
                weight: 40.0,
                samples: 40,
                last_seen_epoch_s: now_s,
            },
        );
        slot.mods
            .insert("Evasion Rating: #".into(), mk_curve(1200.0, 0.4, 80));
        slot.mods
            .insert("+# to maximum Life".into(), mk_curve(120.0, 0.35, 80));
        slot.mods
            .insert("+#% to Fire Resistance".into(), mk_curve(40.0, 0.25, 80));
        slot.mods
            .insert("Rune Sockets: #".into(), mk_curve(3.0, 1.8, 3));

        // Attach a minimal trained GBDT with n=119 total slot samples (>= 50).
        let mut gbdt = SlotGbdtModel::default();
        gbdt.feature_names = vec![
            "Evasion Rating: #".into(),
            "+# to maximum Life".into(),
            "Rune Sockets: #".into(),
        ];
        gbdt.base_score = (2.0 * epd).ln();
        gbdt.learning_rate = 0.1;
        gbdt.trees = vec![crate::gbdt::GbdtTree {
            nodes: vec![crate::gbdt::GbdtNode {
                feature_idx: -1,
                threshold: 0.0,
                left: 0,
                right: 0,
                value: 0.0,
            }],
        }];
        gbdt.train_samples = 119;
        slot.gbdt = Some(gbdt);

        // Populate `comp_prototypes`: 116 non-exceptional (`0S`/`2S`) comps + ONLY 3 `+1S` (`3S`)
        // exceptional comps at 80d, 90d, 280d (reproducing `Body Armour (DEX)`!).
        slot.comp_base_types = vec!["Falconer's Jacket".into()];
        slot.comp_feature_vocab = vec![
            "Rune Sockets: #".into(),
            "Evasion Rating: #".into(),
            "+# to maximum Life".into(),
        ];
        for i in 0..116u64 {
            let p_ex = (1.5 + (i % 4) as f64) * epd;
            slot.comp_prototypes.push(CompPrototype {
                base_type_id: 0,
                ln_clear_ex: p_ex.ln() as f32,
                model_ln_ex: p_ex.ln() as f32,
                total_score: 0.75,
                sample_weight: 1.0,
                observed_epoch_s: now_s - i * 60,
                val_feats: vec![(1, 0.4), (2, 0.35)],
            });
        }
        for (i, &exc_div) in [80.0_f64, 90.0, 280.0].iter().enumerate() {
            let p_ex = exc_div * epd;
            slot.comp_prototypes.push(CompPrototype {
                base_type_id: 0,
                ln_clear_ex: p_ex.ln() as f32,
                model_ln_ex: p_ex.ln() as f32,
                total_score: 2.55,
                sample_weight: 1.0,
                observed_epoch_s: now_s - (i as u64) * 60,
                val_feats: vec![(0, 1.8), (1, 0.4), (2, 0.35)],
            });
        }

        let mut model = LocalFactorModel {
            schema_version: LOCAL_MODEL_SCHEMA_VERSION,
            ..Default::default()
        };
        model.slots.insert("Body Armour (DEX)".into(), slot);
        let ov = ModelOverridesFile::default();

        let feats_0s = vec![
            ("Evasion Rating: #".into(), 1200.0),
            ("+# to maximum Life".into(), 120.0),
            ("+#% to Fire Resistance".into(), 40.0),
        ];
        let mut feats_3s = feats_0s.clone();
        feats_3s.push(("Rune Sockets: #".into(), 3.0));

        let pred_0s = model.predict_from_features(
            &ov,
            "Body Armour (DEX)",
            "Falconer's Jacket",
            "",
            &feats_0s,
            epd,
        );
        let pred_3s = model.predict_from_features(
            &ov,
            "Body Armour (DEX)",
            "Falconer's Jacket",
            "",
            &feats_3s,
            epd,
        );
        assert!(
            pred_0s.confidence >= 50,
            "Well-supported 0S Body Armour (n=116) must stay ungated (>= 50%), got {}",
            pred_0s.confidence
        );
        assert!(
            pred_3s.confidence < 50,
            "Critical #4: 3S Exceptional Body Armour with only 3 exc prototypes MUST be confidence-gated (< 50%), got {}",
            pred_3s.confidence
        );
    }
}
