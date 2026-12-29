//! Standalone, zero-UI, zero-OS PoE2 1.0 crafting math & simulation crate (`poe2-craft-sim`).
//!
//! Shares [`poe2_craft_solver::Poe2Db`] (`poe2db_1_0.json`) and [`poe2_craft_solver::SolverPrices`]
//! so PoE2 1.0 crafting rules live in one unified Rust codebase:
//! - [`odds`]: Exact single-step crafting odds, confidence-interval tries, mod blocking,
//!   exact 2-draw `Omen of Greater Exaltation`, Well-of-Souls Desecration + Abyssal Echoes,
//!   Forgemark, Bloodvial, Essence, and currency cost calculation (no Recombinator).
//! - [`sweetspot`]: `ilvl` dilution-trap analyzer across all distinct tier breakpoints (up to 84).
//! - [`markov`]: Exact absorbing Markov chain `(I - Q)` solver & stop-point counterfactuals.
//! - [`funnel`]: Deterministic seeded Monte Carlo profit-craft batch funnel simulator & 1D sensitivity sweep.
//! - [`mdp`]: Exact target-spec Bellman MDP optimizer (Howard Policy Iteration + Tarjan SCC + rollouts).
//! - [`rng`]: Zero-dependency internal SplitMix64 + Xoshiro256++ PRNG.

#![forbid(unsafe_code)]

pub mod funnel;
pub mod markov;
pub mod mdp;
pub mod odds;
pub mod rng;
pub mod sweetspot;

pub use poe2_craft_solver::{Poe2Db, SolverPrices};

pub use funnel::{
    DEFAULT_BATCH_SAMPLES, DEFAULT_BATCH_SIZE, DEFAULT_SEED, DEFAULT_SENSITIVITY_MULTS,
    DEFAULT_TRIALS, FunnelOutcome, FunnelRecipe, FunnelReport, FunnelStep, SensitivityPoint,
    SensitivityTarget, percentile_sorted, sensitivity_sweep, simulate_funnel,
    simulate_funnel_default, simulate_funnel_with_sensitivity,
};
pub use markov::{
    AbsorbingStateSpec, MarkovChain, MarkovError, MarkovSolution, MarkovStateSpec,
    MarkovTransition, StopCounterfactual, invert_matrix, solve_linear_system,
};
pub use mdp::{
    CraftVsBuySummary, CraftVsBuyVerdict, DEFAULT_MDP_ROLLOUTS, DEFAULT_MDP_SEED,
    DEFAULT_PROFIT_BATCH_SIZE, DESEC_HIT, DESEC_JUNK, DESEC_JUNK_S, DESEC_NONE, FRAC_2P_JUNK,
    FRAC_2S_JUNK, FRAC_BREACH_ONLY, FRAC_HIT, FRAC_JUNK_P, FRAC_JUNK_S, FRAC_NONE,
    MAX_MDP_TARGETS,
    MAX_POLICY_ITERS, MAX_ROLLOUT_STEPS, MdpError, MdpPolicyRow, MdpSolution, MdpSpec, MdpState,
    RecoveryConfig, StartRarity, TargetModSpec, effective_bailout_value,
    effective_restart_cost_with_3_to_1, recycle_3_to_1_salvage_value, resolve_mdp_slot_key,
    solve_mdp, solve_mdp_with_full_policy, solve_mdp_with_full_policy_and_seed,
    solve_mdp_with_slots,
};
pub use odds::{
    AffixSide, BlockImpact, ConfidenceTries, CraftMechanic, CurrencyGrade,
    FORGEMARK_BASE_MAX_ILVL, FORGEMARK_UPGRADE_MAX_ILVL, MatchedMod, OddsReport, OddsRequest,
    bloodvial_slot_legal, compute_odds, compute_odds_with_prices, confidence_tries,
    estimate_attempt_cost_div, estimate_attempt_cost_div_with_db,
    resolve_essence_currency_name, tries_for_confidence, try_estimate_attempt_cost_div_with_db,
    two_draw_hit_prob,
};
pub use rng::{SimRng, SplitMix64};
pub use sweetspot::{
    DEFAULT_SWEETSPOT_MAX_ILVL, DilutionCliff, DilutionTrap, SweetspotReport, SweetspotRequest,
    SweetspotRow, analyze_sweetspot,
};
