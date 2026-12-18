//! Deterministic seeded Monte Carlo profit-craft batch funnel simulator & 1D sensitivity analyzer.
//!
//! Simulates `N` independent crafts (default `10_000`) through a multi-step probabilistic PoE2 1.0
//! profit-craft recipe with base cost, per-step currency costs, optional retry loops, mid-tier
//! salvage exits, brick resale values, and terminal hit resale values. Reports expected cost,
//! expected revenue, net EV, ROI%, hit rate, p10/p50/p90 net profit per craft, batch bankroll
//! ruin risk (`prob_net_loss_batch`), and a 1D cost/resale sensitivity sweep.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::odds::OddsReport;
use crate::rng::SimRng;

/// Default number of Monte Carlo crafting trials.
pub const DEFAULT_TRIALS: usize = 10_000;
/// Default batch size (number of crafts per bankroll batch).
pub const DEFAULT_BATCH_SIZE: usize = 20;
/// Number of bootstrap batches evaluated for batch ruin risk & bankroll percentiles.
pub const DEFAULT_BATCH_SAMPLES: usize = 2_500;
/// Default deterministic PRNG seed.
pub const DEFAULT_SEED: u64 = 42;
/// Default 1D sensitivity multiplier sweep grid.
pub const DEFAULT_SENSITIVITY_MULTS: &[f64] = &[0.5, 0.75, 1.0, 1.25, 1.5, 2.0];

/// One probabilistic step / gate in a multi-step profit-craft funnel.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FunnelStep {
    pub name: String,
    /// Optional descriptive PoE2 1.0 mechanic label (e.g. `"Greater Exalt + Sinistral"`,
    /// `"Incurable Hide Forgemark"`, `"Preserved Rib + Echoes"`, `"Bloodvial of Eldra"`).
    #[serde(default)]
    pub mechanic: Option<String>,
    /// Currency cost spent per execution of this step (in Divine Orbs).
    #[serde(default)]
    pub cost_div: f64,
    /// Probability `[0.0, 1.0]` of succeeding this step.
    pub hit_prob: f64,
    /// Optional probability of retrying this step on a miss (e.g. Omen of Light + Annul loop).
    #[serde(default)]
    pub retry_prob: f64,
    /// Maximum number of retries allowed on this step (`0` = single attempt, no retries).
    #[serde(default)]
    pub max_retries: usize,
    /// Optional probability of exiting early as a sellable mid-tier salvage item.
    #[serde(default)]
    pub mid_prob: f64,
    /// Resale value (in Divines) when exiting via the mid-tier salvage branch.
    #[serde(default)]
    pub mid_resale_div: f64,
    /// Resale value (in Divines) when failing / bricking at this step.
    #[serde(default)]
    pub salvage_resale_div: f64,
    /// Optional immediate cash-out payout (in Divines) upon hitting this step.
    /// If `None`, hitting advances to the next step (or finishes with `recipe.hit_resale_div`).
    #[serde(default)]
    pub early_hit_resale_div: Option<f64>,
    #[serde(default)]
    pub hit_label: Option<String>,
    #[serde(default)]
    pub mid_label: Option<String>,
    #[serde(default)]
    pub fail_label: Option<String>,
}

impl FunnelStep {
    /// Create a simple single-attempt funnel gate (pass with `hit_prob`, brick at `salvage_resale_div`).
    pub fn gate(
        name: impl Into<String>,
        cost_div: f64,
        hit_prob: f64,
        salvage_resale_div: f64,
    ) -> Self {
        Self {
            name: name.into(),
            mechanic: None,
            cost_div,
            hit_prob,
            retry_prob: 0.0,
            max_retries: 0,
            mid_prob: 0.0,
            mid_resale_div: 0.0,
            salvage_resale_div,
            early_hit_resale_div: None,
            hit_label: None,
            mid_label: None,
            fail_label: None,
        }
    }

    /// Build a [`FunnelStep`] directly from an exact [`OddsReport`].
    pub fn from_odds(
        name: impl Into<String>,
        odds: &OddsReport,
        salvage_resale_div: f64,
    ) -> Self {
        Self {
            name: name.into(),
            mechanic: Some(format!("{:?}", odds.mechanic)),
            cost_div: odds.attempt_cost_div,
            hit_prob: odds.hit_prob,
            retry_prob: 0.0,
            max_retries: 0,
            mid_prob: 0.0,
            mid_resale_div: 0.0,
            salvage_resale_div,
            early_hit_resale_div: None,
            hit_label: None,
            mid_label: None,
            fail_label: None,
        }
    }
}

/// Multi-step probabilistic profit-craft recipe specification.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FunnelRecipe {
    pub name: String,
    /// Upfront base item purchase cost in Divine Orbs.
    #[serde(default)]
    pub base_cost_div: f64,
    /// Ordered sequence of crafting steps / gates.
    #[serde(default)]
    pub steps: Vec<FunnelStep>,
    /// Terminal hit resale payout in Divine Orbs when surviving all steps.
    #[serde(default)]
    pub hit_resale_div: f64,
    /// Default batch size for bankroll ruin-risk modeling.
    #[serde(default = "default_batch_size")]
    pub default_batch_size: usize,
    /// Default number of Monte Carlo trials.
    #[serde(default = "default_trials")]
    pub default_trials: usize,
    /// Default deterministic PRNG seed.
    #[serde(default = "default_seed")]
    pub default_seed: u64,
}

fn default_batch_size() -> usize {
    DEFAULT_BATCH_SIZE
}

fn default_trials() -> usize {
    DEFAULT_TRIALS
}

fn default_seed() -> u64 {
    DEFAULT_SEED
}

impl FunnelRecipe {
    /// Construct a recipe with standard defaults (`10_000` trials, batch `20`, seed `42`).
    pub fn new(
        name: impl Into<String>,
        base_cost_div: f64,
        hit_resale_div: f64,
        steps: Vec<FunnelStep>,
    ) -> Self {
        Self {
            name: name.into(),
            base_cost_div,
            steps,
            hit_resale_div,
            default_batch_size: DEFAULT_BATCH_SIZE,
            default_trials: DEFAULT_TRIALS,
            default_seed: DEFAULT_SEED,
        }
    }
}

/// Aggregated telemetry for one terminal exit bucket of the funnel.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FunnelOutcome {
    pub label: String,
    pub is_hit: bool,
    pub count: usize,
    pub rate: f64,
    pub mean_cost_div: f64,
    pub mean_revenue_div: f64,
    pub mean_net_profit_div: f64,
    pub revenue_share: f64,
}

/// Which economic parameter to scale in a 1D sensitivity sweep.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum SensitivityTarget {
    /// Scale all per-step currency costs together.
    #[default]
    StepCosts,
    /// Scale only the upfront base cost.
    BaseCost,
    /// Scale a single step's currency cost by 0-based step index.
    SingleStepCost { step_index: usize },
    /// Scale terminal & early hit resale values.
    HitResale,
    /// Scale brick and mid-salvage resale values.
    SalvageResale,
}

/// One evaluated point in a 1D cost/resale sensitivity sweep.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SensitivityPoint {
    pub multiplier: f64,
    pub parameter_value_div: f64,
    pub mean_cost_div: f64,
    pub mean_revenue_div: f64,
    pub net_ev_div: f64,
    pub roi_pct: f64,
    pub hit_rate: f64,
    pub prob_net_loss_batch: f64,
}

/// Complete deterministic Monte Carlo profit-craft funnel report (JSON-serializable).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FunnelReport {
    pub recipe_name: String,
    pub trials: usize,
    pub seed: u64,
    pub batch_size: usize,
    pub mean_cost_div: f64,
    pub mean_revenue_div: f64,
    pub net_ev_div: f64,
    pub roi_pct: f64,
    pub hit_rate: f64,
    pub prob_profit_single: f64,
    pub p10_profit_div: f64,
    pub p50_profit_div: f64,
    pub p90_profit_div: f64,
    pub batch_bankroll_p50_div: f64,
    pub batch_bankroll_p90_div: f64,
    pub batch_profit_p10_div: f64,
    pub batch_profit_p50_div: f64,
    pub batch_profit_p90_div: f64,
    pub prob_net_loss_batch: f64,
    pub outcomes: Vec<FunnelOutcome>,
    pub sensitivity: Vec<SensitivityPoint>,
}

/// Linearly interpolated percentile `p` in `[0.0, 100.0]` on an already-sorted slice.
pub fn percentile_sorted(sorted: &[f64], p: f64) -> f64 {
    if sorted.is_empty() {
        return 0.0;
    }
    let clamped = if p.is_finite() {
        p.clamp(0.0, 100.0)
    } else {
        0.0
    };
    let k = ((sorted.len() - 1) as f64) * clamped / 100.0;
    let lo = k.floor() as usize;
    let hi = (lo + 1).min(sorted.len() - 1);
    let frac = k - (lo as f64);
    sorted[lo] + (sorted[hi] - sorted[lo]) * frac
}

fn sanitize_non_neg(v: f64) -> f64 {
    if v.is_finite() && v > 0.0 { v } else { 0.0 }
}

fn sanitize_prob(v: f64) -> f64 {
    if v.is_finite() {
        v.clamp(0.0, 1.0)
    } else {
        0.0
    }
}

struct TrialResult {
    cost: f64,
    revenue: f64,
    is_hit: bool,
    label: String,
}

fn run_single_trial(recipe: &FunnelRecipe, rng: &mut SimRng) -> TrialResult {
    let mut cost = sanitize_non_neg(recipe.base_cost_div);

    for step in &recipe.steps {
        let step_cost = sanitize_non_neg(step.cost_div);
        let p_hit = sanitize_prob(step.hit_prob);
        let p_retry = sanitize_prob(step.retry_prob).min((1.0 - p_hit).max(0.0));
        let p_mid = sanitize_prob(step.mid_prob).min((1.0 - p_hit - p_retry).max(0.0));

        let mut passed = false;
        for attempt in 0..=step.max_retries {
            cost += step_cost;
            let u = rng.next_f64();
            if u < p_hit {
                if let Some(early_rev) = step.early_hit_resale_div {
                    let label = step
                        .hit_label
                        .clone()
                        .unwrap_or_else(|| format!("{}:hit", step.name));
                    return TrialResult {
                        cost,
                        revenue: sanitize_non_neg(early_rev),
                        is_hit: true,
                        label,
                    };
                }
                passed = true;
                break;
            }
            if u < p_hit + p_retry && attempt < step.max_retries {
                continue;
            }
            if u < p_hit + p_retry + p_mid {
                let label = step
                    .mid_label
                    .clone()
                    .unwrap_or_else(|| format!("{}:mid", step.name));
                return TrialResult {
                    cost,
                    revenue: sanitize_non_neg(step.mid_resale_div),
                    is_hit: false,
                    label,
                };
            }
            let label = step
                .fail_label
                .clone()
                .unwrap_or_else(|| format!("{}:brick", step.name));
            return TrialResult {
                cost,
                revenue: sanitize_non_neg(step.salvage_resale_div),
                is_hit: false,
                label,
            };
        }

        if !passed {
            let label = step
                .fail_label
                .clone()
                .unwrap_or_else(|| format!("{}:brick", step.name));
            return TrialResult {
                cost,
                revenue: sanitize_non_neg(step.salvage_resale_div),
                is_hit: false,
                label,
            };
        }
    }

    TrialResult {
        cost,
        revenue: sanitize_non_neg(recipe.hit_resale_div),
        is_hit: true,
        label: "hit".to_string(),
    }
}

#[derive(Default)]
struct OutcomeAcc {
    is_hit: bool,
    count: usize,
    cost_sum: f64,
    rev_sum: f64,
}

fn simulate_core(
    recipe: &FunnelRecipe,
    trials: usize,
    batch_size: usize,
    seed: u64,
) -> FunnelReport {
    let eff_batch = batch_size.max(1);
    if trials == 0 {
        return FunnelReport {
            recipe_name: recipe.name.clone(),
            trials: 0,
            seed,
            batch_size: eff_batch,
            mean_cost_div: 0.0,
            mean_revenue_div: 0.0,
            net_ev_div: 0.0,
            roi_pct: 0.0,
            hit_rate: 0.0,
            prob_profit_single: 0.0,
            p10_profit_div: 0.0,
            p50_profit_div: 0.0,
            p90_profit_div: 0.0,
            batch_bankroll_p50_div: 0.0,
            batch_bankroll_p90_div: 0.0,
            batch_profit_p10_div: 0.0,
            batch_profit_p50_div: 0.0,
            batch_profit_p90_div: 0.0,
            prob_net_loss_batch: 0.0,
            outcomes: Vec::new(),
            sensitivity: Vec::new(),
        };
    }

    let mut rng = SimRng::new(seed);
    let mut costs = Vec::with_capacity(trials);
    let mut profits = Vec::with_capacity(trials);
    let mut accs: BTreeMap<String, OutcomeAcc> = BTreeMap::new();

    let mut total_cost = 0.0_f64;
    let mut total_rev = 0.0_f64;
    let mut hit_count = 0usize;
    let mut profit_count = 0usize;

    for _ in 0..trials {
        let tr = run_single_trial(recipe, &mut rng);
        let net = tr.revenue - tr.cost;
        total_cost += tr.cost;
        total_rev += tr.revenue;
        if tr.is_hit {
            hit_count += 1;
        }
        if net > 0.0 {
            profit_count += 1;
        }
        costs.push(tr.cost);
        profits.push(net);

        let entry = accs.entry(tr.label).or_default();
        entry.is_hit = tr.is_hit;
        entry.count += 1;
        entry.cost_sum += tr.cost;
        entry.rev_sum += tr.revenue;
    }

    let n_f = trials as f64;
    let mean_cost_div = total_cost / n_f;
    let mean_revenue_div = total_rev / n_f;
    let net_ev_div = mean_revenue_div - mean_cost_div;
    let roi_pct = if mean_cost_div > 1e-12 {
        (net_ev_div / mean_cost_div) * 100.0
    } else {
        0.0
    };
    let hit_rate = (hit_count as f64) / n_f;
    let prob_profit_single = (profit_count as f64) / n_f;

    let mut sorted_profits = profits.clone();
    sorted_profits.sort_by(|a, b| a.total_cmp(b));
    let p10_profit_div = percentile_sorted(&sorted_profits, 10.0);
    let p50_profit_div = percentile_sorted(&sorted_profits, 50.0);
    let p90_profit_div = percentile_sorted(&sorted_profits, 90.0);

    // Deterministic bootstrap batch simulation for bankroll & ruin risk.
    let mut batch_costs = Vec::with_capacity(DEFAULT_BATCH_SAMPLES);
    let mut batch_profits = Vec::with_capacity(DEFAULT_BATCH_SAMPLES);
    let mut loss_batches = 0usize;
    for _ in 0..DEFAULT_BATCH_SAMPLES {
        let mut bc = 0.0_f64;
        let mut bp = 0.0_f64;
        for _ in 0..eff_batch {
            let idx = rng.next_usize(trials);
            bc += costs[idx];
            bp += profits[idx];
        }
        if bp < 0.0 {
            loss_batches += 1;
        }
        batch_costs.push(bc);
        batch_profits.push(bp);
    }
    batch_costs.sort_by(|a, b| a.total_cmp(b));
    batch_profits.sort_by(|a, b| a.total_cmp(b));

    let batch_bankroll_p50_div = percentile_sorted(&batch_costs, 50.0);
    let batch_bankroll_p90_div = percentile_sorted(&batch_costs, 90.0);
    let batch_profit_p10_div = percentile_sorted(&batch_profits, 10.0);
    let batch_profit_p50_div = percentile_sorted(&batch_profits, 50.0);
    let batch_profit_p90_div = percentile_sorted(&batch_profits, 90.0);
    let prob_net_loss_batch = (loss_batches as f64) / (DEFAULT_BATCH_SAMPLES as f64);

    let rev_denom = if total_rev > 1e-12 { total_rev } else { 1.0 };
    let mut outcomes: Vec<FunnelOutcome> = accs
        .into_iter()
        .map(|(label, a)| {
            let c_f = a.count as f64;
            let mc = a.cost_sum / c_f;
            let mr = a.rev_sum / c_f;
            FunnelOutcome {
                label,
                is_hit: a.is_hit,
                count: a.count,
                rate: c_f / n_f,
                mean_cost_div: mc,
                mean_revenue_div: mr,
                mean_net_profit_div: mr - mc,
                revenue_share: if total_rev > 1e-12 {
                    a.rev_sum / rev_denom
                } else {
                    0.0
                },
            }
        })
        .collect();
    outcomes.sort_by(|a, b| {
        b.count
            .cmp(&a.count)
            .then_with(|| a.label.cmp(&b.label))
    });

    FunnelReport {
        recipe_name: recipe.name.clone(),
        trials,
        seed,
        batch_size: eff_batch,
        mean_cost_div,
        mean_revenue_div,
        net_ev_div,
        roi_pct,
        hit_rate,
        prob_profit_single,
        p10_profit_div,
        p50_profit_div,
        p90_profit_div,
        batch_bankroll_p50_div,
        batch_bankroll_p90_div,
        batch_profit_p10_div,
        batch_profit_p50_div,
        batch_profit_p90_div,
        prob_net_loss_batch,
        outcomes,
        sensitivity: Vec::new(),
    }
}

fn scaled_recipe(
    recipe: &FunnelRecipe,
    target: SensitivityTarget,
    multiplier: f64,
) -> (FunnelRecipe, f64) {
    let mult = if multiplier.is_finite() && multiplier >= 0.0 {
        multiplier
    } else {
        0.0
    };
    let mut cloned = recipe.clone();
    let param_val = match target {
        SensitivityTarget::StepCosts => {
            let mut sum = 0.0_f64;
            for st in &mut cloned.steps {
                st.cost_div = sanitize_non_neg(st.cost_div) * mult;
                sum += st.cost_div;
            }
            sum
        }
        SensitivityTarget::BaseCost => {
            cloned.base_cost_div = sanitize_non_neg(cloned.base_cost_div) * mult;
            cloned.base_cost_div
        }
        SensitivityTarget::SingleStepCost { step_index } => {
            if let Some(st) = cloned.steps.get_mut(step_index) {
                st.cost_div = sanitize_non_neg(st.cost_div) * mult;
                st.cost_div
            } else {
                0.0
            }
        }
        SensitivityTarget::HitResale => {
            cloned.hit_resale_div = sanitize_non_neg(cloned.hit_resale_div) * mult;
            for st in &mut cloned.steps {
                if let Some(rev) = st.early_hit_resale_div {
                    st.early_hit_resale_div = Some(sanitize_non_neg(rev) * mult);
                }
            }
            cloned.hit_resale_div
        }
        SensitivityTarget::SalvageResale => {
            let mut sum = 0.0_f64;
            for st in &mut cloned.steps {
                st.salvage_resale_div = sanitize_non_neg(st.salvage_resale_div) * mult;
                st.mid_resale_div = sanitize_non_neg(st.mid_resale_div) * mult;
                sum += st.salvage_resale_div;
            }
            sum
        }
    };
    (cloned, param_val)
}

/// Run a deterministic 1D cost/resale sensitivity sweep using common random numbers (`seed`).
pub fn sensitivity_sweep(
    recipe: &FunnelRecipe,
    target: SensitivityTarget,
    multipliers: &[f64],
    trials: usize,
    batch_size: usize,
    seed: u64,
) -> Vec<SensitivityPoint> {
    multipliers
        .iter()
        .map(|&mult| {
            let (scaled, param_val) = scaled_recipe(recipe, target, mult);
            let rep = simulate_core(&scaled, trials, batch_size, seed);
            SensitivityPoint {
                multiplier: mult,
                parameter_value_div: param_val,
                mean_cost_div: rep.mean_cost_div,
                mean_revenue_div: rep.mean_revenue_div,
                net_ev_div: rep.net_ev_div,
                roi_pct: rep.roi_pct,
                hit_rate: rep.hit_rate,
                prob_net_loss_batch: rep.prob_net_loss_batch,
            }
        })
        .collect()
}

/// Simulate a profit-craft funnel with custom `trials`, `batch_size`, and `seed`,
/// populating `sensitivity` with a default 1D currency-step-cost multiplier sweep.
pub fn simulate_funnel(
    recipe: &FunnelRecipe,
    trials: usize,
    batch_size: usize,
    seed: u64,
) -> FunnelReport {
    simulate_funnel_with_sensitivity(
        recipe,
        trials,
        batch_size,
        seed,
        SensitivityTarget::StepCosts,
        DEFAULT_SENSITIVITY_MULTS,
    )
}

/// Simulate a profit-craft funnel using the recipe's configured default trials (`10_000`),
/// batch size (`20`), and seed (`42`).
pub fn simulate_funnel_default(recipe: &FunnelRecipe) -> FunnelReport {
    simulate_funnel(
        recipe,
        recipe.default_trials,
        recipe.default_batch_size,
        recipe.default_seed,
    )
}

/// Simulate a profit-craft funnel with an explicit 1D sensitivity target & multiplier grid.
pub fn simulate_funnel_with_sensitivity(
    recipe: &FunnelRecipe,
    trials: usize,
    batch_size: usize,
    seed: u64,
    target: SensitivityTarget,
    multipliers: &[f64],
) -> FunnelReport {
    let mut report = simulate_core(recipe, trials, batch_size, seed);
    if trials > 0 && !multipliers.is_empty() {
        let sweep_trials = trials.min(5_000);
        report.sensitivity =
            sensitivity_sweep(recipe, target, multipliers, sweep_trials, batch_size, seed);
    }
    report
}
