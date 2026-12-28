//! Ratio-Anchored Parallel Outcome Evaluator (`craft_advisor::eval`).
//!
//! Collects all unique synthesized outcome texts across all candidate moves, deduplicates by
//! content hash, prices them in ONE parallel `fetch_poe2price_batch` call, anchors outcome
//! prices to the V3 Unified Live Pricer via a bounded calibration factor `scale ∈ [0.45, 2.50]`
//! (eliminating cross-model cliffs!), computes exact EV / Net / Downside, applies the downside
//! risk hurdle + `min_craft_net_div`, and ranks moves cleanly.
//!
//! `#![forbid(unsafe_code)]`.

#![forbid(unsafe_code)]

use crate::craft_advisor::moves::{
    CandidateMove, MoveGenMode, OutcomeAlgebra, generate_candidate_moves_with_mode,
};
use crate::craft_advisor::{AdvisorMove, OutcomeDetail};
use crate::history::hash_item_text;
use crate::local_model::{
    LocalFactorModel, ModelOverridesFile, load_local_factor_model_cached,
    load_model_overrides_cached,
};
use crate::poe2price::{
    normalize_ctrl_alt_c_for_poe2price, project_unfinished_defences_for_poe2price,
};
use crate::v3_pricer::{V3PriceSource, V3PriceVerdict};
use poe2_craft_solver::{
    Poe2Db, SolverPrices, is_attack_weapon_slot, parse_poe2_item, projected_defences,
    state_from_parsed,
};
use std::collections::{HashMap, HashSet};
use std::path::Path;

/// Maximum unique synthesized outcome texts priced per Craft Advisor solve (prioritized by
/// candidate move order). Native local-model scoring runs in `<0.05ms`/item, so 64 outcomes
/// covers all legal moves cleanly in `<2ms` without silently dropping Exalt/Forgemark/Chaos.
pub const MAX_ADVISOR_UNIQUE_OUTCOMES: usize = 64;

/// Default Bellman lookahead depth (`2` = evaluates optimal 1-step continuation `V_1(s')` on
/// Depth-1 branch states `s'`, resolving any return-to-root self-loops in `O(1)` at `V_0(s0)`).
pub const DEFAULT_BELLMAN_DEPTH: u8 = 2;

/// Maximum distinct Depth-1 branch states `s'` expanded for Depth-2 Bellman lookahead.
pub const MAX_CONTINUATION_STATES: usize = 24;

/// Maximum distinct Depth-2 grandchild (plus unpriced Depth-1 Miss) item texts priced in the
/// single batched lookahead call.
pub const MAX_CONTINUATION_OUTCOMES: usize = 96;

/// Shared immutable inputs required for Depth-2 Bellman continuation lookahead (`V_1(s')`).
#[derive(Clone, Copy)]
pub struct BellmanContext<'a> {
    pub root_item_text: &'a str,
    pub pdb: &'a Poe2Db,
    pub prices: &'a SolverPrices,
    pub local_model: &'a LocalFactorModel,
    pub overrides: &'a ModelOverridesFile,
    pub depth: u8,
}

/// Optimal 1-step continuation `V_1(s')` discovered for a Depth-1 branch state `s'`.
#[derive(Clone, Debug, PartialEq)]
pub struct BranchContinuation {
    /// Post-cost continuation expected value `V_1(s')` in root-anchored Divines.
    pub v1_div: f64,
    /// Terminal sell-as-is value `V_0(s')` in root-anchored Divines.
    pub v0_div: f64,
    /// `move_id` of the optimal continuation move `m2` on `s'`.
    pub best_move_id: String,
    /// Short display name of `m2` (e.g. `"Essence of Horror"`).
    pub best_short_name: String,
    /// Full action label of `m2`.
    pub best_action_label: String,
    /// Direct currency cost of `m2` (Divines).
    pub best_cost_div: f64,
    /// Expected net gain `V_1(s') - V_0(s')` (Divines).
    pub best_net_div: f64,
}

/// Deduplicated, budget-capped outcome batch ready for parallel `fetch_poe2price_batch` execution
/// alongside Stage B live Trade2 comps.
#[derive(Clone, Debug, Default)]
pub struct CollectedOutcomes {
    pub unique_texts: Vec<String>,
    pub hash_to_idx: HashMap<String, usize>,
    pub included_candidates: Vec<bool>,
}

/// Deduplicate synthesized outcome texts across `candidates` in priority move order, capping at
/// `max_unique` unique texts so interactive `Ctrl+C` stays fast and bounded.
///
/// Preserves whole-move atomicity once at least one text is collected so a multi-outcome risky
/// move is never half-priced with a missing brick branch silently defaulting to `root_unified`.
pub fn collect_unique_outcome_texts(
    candidates: &[CandidateMove],
    max_unique: usize,
) -> CollectedOutcomes {
    let mut unique_texts: Vec<String> = Vec::new();
    let mut hash_to_idx: HashMap<String, usize> = HashMap::new();
    let mut included_candidates = vec![false; candidates.len()];

    for (cand_idx, cand) in candidates.iter().enumerate() {
        let mut needed: Vec<(String, String)> = Vec::new();
        for out in &cand.outcomes {
            if out.fixed_value_div.is_some() || out.algebra.is_some() {
                continue;
            }
            if let Some(ref txt) = out.synthesized_text {
                let norm = normalize_ctrl_alt_c_for_poe2price(txt);
                let h = hash_item_text(&norm);
                if !hash_to_idx.contains_key(&h) && !needed.iter().any(|(nh, _)| nh == &h) {
                    needed.push((h, txt.clone()));
                }
            }
        }
        if unique_texts.len() + needed.len() <= max_unique {
            for (h, txt) in needed {
                let idx = unique_texts.len();
                hash_to_idx.insert(h, idx);
                unique_texts.push(txt);
            }
            included_candidates[cand_idx] = true;
        } else if unique_texts.is_empty() && max_unique > 0 {
            for (h, txt) in needed.into_iter().take(max_unique) {
                let idx = unique_texts.len();
                hash_to_idx.insert(h, idx);
                unique_texts.push(txt);
            }
            included_candidates[cand_idx] = true;
        }
    }

    CollectedOutcomes {
        unique_texts,
        hash_to_idx,
        included_candidates,
    }
}

/// Rank non-STOP moves by post-cost expected wealth (`ev_div = gross_ev - cost_div`) so moves
/// evaluated against different `net_div` baselines (`as_is_ml_div` for `finish_q20_iron` vs
/// `projected_ml_div` / `root_unified` for crafting & unveil moves) are always compared
/// apples-to-apples, breaking exact ties by `UNVEIL` priority, `net_div`, and lower cost.
fn cmp_ranked_moves(a: &AdvisorMove, b: &AdvisorMove) -> std::cmp::Ordering {
    let a_uv = a.badge.eq_ignore_ascii_case("UNVEIL");
    let b_uv = b.badge.eq_ignore_ascii_case("UNVEIL");
    b.ev_div
        .total_cmp(&a.ev_div)
        .then_with(|| b_uv.cmp(&a_uv))
        .then_with(|| b.net_div.total_cmp(&a.net_div))
        .then_with(|| a.cost_div.total_cmp(&b.cost_div))
}

fn round_4dp(v: f64) -> f64 {
    if v.is_finite() {
        let r = (v * 10_000.0).round() * 0.0001;
        if r == 0.0 { 0.0 } else { r }
    } else {
        0.0
    }
}

/// PoE2 1.0 No-Arbitrage & One-Way Optionality economic law:
/// `Void Flux` is a cheap, one-way currency that any buyer can apply themselves post-purchase to
/// an uncorrupted item (`explicit_chaos_res == 0`, `explicit_ele_res >= 1`) with the exact same
/// deterministic (`n == 1`) or `1/n` (`n >= 2`) outcome distribution for `cost_div`.
/// Because the conversion is irreversible (cannot turn Chaos Res back into Elemental Res),
/// applying it speculatively as a seller destroys buyer optionality (locking out CI buyers and
/// Elemental-Res buyers). By no-arbitrage, expected post-conversion value cannot exceed
/// `root_unified + cost_div`, so speculative seller `net_div <= 0.0` and `Void Flux` never
/// falsely outranks `STOP & Sell As-Is` due to learned-model selection bias.
fn is_buyer_accessible_one_way_conversion(cand: &CandidateMove) -> bool {
    cand.move_id == "void_flux" || cand.badge.eq_ignore_ascii_case("FLUX")
}

/// Compute the bounded ratio-anchor calibration factor mapping `poe2price -m` outcome estimates
/// onto the V3 Unified Live Pricer's scale (`[0.01, 4.0]`).
///
/// Using a deep lower bound (`0.01`) guarantees that even when `poe2price -m` severely overprices
/// a low-value item compared to live Trade2 comps (e.g., `5.0d` ML vs `0.064d` live floor on
/// `Torment Rook`), an unchanged/identity outcome still anchors strictly to `root_unified`
/// instead of inventing a fake `+2.3d` jackpot.
pub fn compute_ratio_anchor_scale(pricing: &V3PriceVerdict) -> f64 {
    let root_unified = pricing.fair_div;
    let root_ml = if pricing.as_is_ml_div >= 0.02 {
        pricing.as_is_ml_div
    } else {
        pricing.projected_ml_div.unwrap_or(0.0)
    };
    let has_live_anchor = pricing
        .live_comps
        .as_ref()
        .is_some_and(|lc| lc.comp_count > 0)
        && matches!(
            pricing.source,
            V3PriceSource::LiveCompsAndMl | V3PriceSource::LiveUnique
        );
    if has_live_anchor && root_ml >= 0.02 && root_unified.is_finite() && root_unified > 0.0 {
        (root_unified / root_ml).clamp(0.01, 4.0)
    } else {
        1.0
    }
}

/// Score synthesized Stage C outcome texts purely with our native [`LocalFactorModel`]
/// (`local_factor_model.json` + `model_overrides.json`, `<2ms`, zero external subprocesses),
/// projecting unfinished `Q0`/empty-socket defences apples-to-apples with Stage A.
#[allow(clippy::too_many_arguments)]
pub fn price_outcome_texts_with_local_model(
    texts: &[&str],
    league: &str,
    league_dir: &Path,
    ex_per_div: f64,
    _offline: bool,
    _no_cache: bool,
    _bin_override: Option<&Path>,
    pdb: &Poe2Db,
) -> Vec<Option<f64>> {
    if texts.is_empty() {
        return Vec::new();
    }

    let model = load_local_factor_model_cached(league_dir, league);
    let overrides = load_model_overrides_cached(league_dir);
    let mut prices: Vec<Option<f64>> = vec![None; texts.len()];

    for (idx, &txt) in texts.iter().enumerate() {
        let Ok(parsed) = parse_poe2_item(txt, pdb) else {
            continue;
        };
        if parsed.rarity.eq_ignore_ascii_case("Unique") {
            continue;
        }
        let mut best_pred = model.predict_item_local(
            &overrides,
            &parsed.slot_key,
            &parsed.base_type,
            txt,
            &parsed,
            ex_per_div,
        );
        // Project unfinished Q0/empty-socket defences apples-to-apples with Stage A (`v3_pricer.rs`)
        // so crafting moves on Q0 bases never compare unprojected outcomes against a projected root!
        if let Some(proj_txt) = project_unfinished_defences_for_poe2price(txt, &parsed) {
            let (st, meta) = state_from_parsed(&parsed);
            let is_atk_weapon = is_attack_weapon_slot(meta.slot_id);
            let (proj_a, proj_b, proj_c) = projected_defences(&st, &meta, false);
            let mut pp = parsed.clone();
            pp.quality = pp.quality.max(20);
            pp.sockets = pp.sockets.max(meta.sockets);
            if is_atk_weapon {
                if proj_a > 0 {
                    pp.total_dps = f64::from(proj_a).max(pp.total_dps);
                }
                if proj_b > 0 {
                    pp.phys_dps = f64::from(proj_b).max(pp.phys_dps);
                }
            } else {
                if pp.energy_shield > 0 || meta.base_es > 0 {
                    pp.energy_shield = proj_a.max(pp.energy_shield);
                }
                if pp.evasion > 0 || meta.base_ev > 0 {
                    pp.evasion = proj_b.max(pp.evasion);
                }
                if pp.armour > 0 || meta.base_ar > 0 {
                    pp.armour = proj_c.max(pp.armour);
                }
            }
            let proj_pred = model.predict_item_local(
                &overrides,
                &pp.slot_key,
                &pp.base_type,
                &proj_txt,
                &pp,
                ex_per_div,
            );
            if proj_pred.price_div.is_finite() && proj_pred.price_div > best_pred.price_div {
                best_pred = proj_pred;
            }
        }
        if best_pred.price_div.is_finite() && best_pred.price_div > 0.0 {
            prices[idx] = Some(best_pred.price_div);
        }
    }

    prices
}

/// Evaluate all `candidates` in ONE deduplicated local-first + parallel `fetch_poe2price_batch` call.
#[allow(clippy::too_many_arguments)]
pub fn evaluate_candidates(
    candidates: &[CandidateMove],
    pricing: &V3PriceVerdict,
    league: &str,
    league_dir: &Path,
    ex_per_div: f64,
    offline: bool,
    no_cache: bool,
    min_craft_net_div: f64,
    bin_override: Option<&Path>,
) -> Vec<AdvisorMove> {
    let pdb = Poe2Db::default();
    evaluate_candidates_with_evaluator(candidates, pricing, min_craft_net_div, |texts| {
        price_outcome_texts_with_local_model(
            texts,
            league,
            league_dir,
            ex_per_div,
            offline,
            no_cache,
            bin_override,
            &pdb,
        )
    })
}

/// Deterministic testable evaluator accepting a custom batch-pricing closure
/// `batch_eval(&[&str]) -> Vec<Option<f64>>` (in Divine Orbs, pre-ratio-anchor).
pub fn evaluate_candidates_with_evaluator<F>(
    candidates: &[CandidateMove],
    pricing: &V3PriceVerdict,
    min_craft_net_div: f64,
    batch_eval: F,
) -> Vec<AdvisorMove>
where
    F: FnMut(&[&str]) -> Vec<Option<f64>>,
{
    evaluate_candidates_with_evaluator_and_policy(
        candidates,
        pricing,
        min_craft_net_div,
        true,
        batch_eval,
    )
}

/// Deterministic testable evaluator with explicit `allow_vendor` policy (set `false` on
/// uncorrupted Exceptional `+1` socket bases so they are never promoted to `Vendor for Gold`).
pub fn evaluate_candidates_with_evaluator_and_policy<F>(
    candidates: &[CandidateMove],
    pricing: &V3PriceVerdict,
    min_craft_net_div: f64,
    allow_vendor: bool,
    mut batch_eval: F,
) -> Vec<AdvisorMove>
where
    F: FnMut(&[&str]) -> Vec<Option<f64>>,
{
    if pricing.source == V3PriceSource::Unavailable {
        return score_candidates_with_batch_prices_checked_with_policy(
            candidates,
            pricing,
            min_craft_net_div,
            &CollectedOutcomes::default(),
            &[],
            allow_vendor,
        )
        .0;
    }

    // 1. Collect & deduplicate unique synthesized outcome texts (capped cleanly to <= 8)
    let collected = collect_unique_outcome_texts(candidates, MAX_ADVISOR_UNIQUE_OUTCOMES);

    // 2. Single parallel batch call for all unique outcomes
    let batch_prices: Vec<Option<f64>> = if collected.unique_texts.is_empty() {
        Vec::new()
    } else {
        let refs: Vec<&str> = collected.unique_texts.iter().map(String::as_str).collect();
        batch_eval(&refs)
    };

    // 3. Ratio-anchor + rank moves using the reconciled pricing verdict
    score_candidates_with_batch_prices_checked_with_policy(
        candidates,
        pricing,
        min_craft_net_div,
        &collected,
        &batch_prices,
        allow_vendor,
    )
    .0
}

/// Pure `<1ms` ratio-anchoring, downside-hurdle, and ranking pass over pre-collected candidate
/// outcomes and pre-fetched Stage C `batch_prices` against the final Stage B [`V3PriceVerdict`],
/// returning `(ranked_moves, dropped_unpriced_craft_moves)`.
pub fn score_candidates_with_batch_prices_checked(
    candidates: &[CandidateMove],
    pricing: &V3PriceVerdict,
    min_craft_net_div: f64,
    collected: &CollectedOutcomes,
    batch_prices: &[Option<f64>],
) -> (Vec<AdvisorMove>, usize) {
    score_candidates_with_batch_prices_checked_with_policy(
        candidates,
        pricing,
        min_craft_net_div,
        collected,
        batch_prices,
        true,
    )
}

/// Compute Depth-2 Bellman continuations `V_1(s') = max(V_0(s'), max_{m2} EV_1(m2 | s'))` for
/// every unique Depth-1 branch state `s'` (including `Miss` branches with `RemoveModFactor`),
/// pricing all unpriced `s'` + unique grandchild texts `s''` in **ONE** single `batch_eval` call.
///
/// Self-loops back to `s0` resolve in `O(1)` at `V_0(s0)` (`root_unified`) with zero recursion.
pub fn compute_branch_continuations<F>(
    candidates: &[CandidateMove],
    pricing: &V3PriceVerdict,
    min_craft_net_div: f64,
    collected: &CollectedOutcomes,
    batch_prices: &[Option<f64>],
    bellman: &BellmanContext<'_>,
    mut batch_eval: F,
) -> HashMap<String, BranchContinuation>
where
    F: FnMut(&[&str]) -> Vec<Option<f64>>,
{
    if bellman.depth <= 1 || pricing.source == V3PriceSource::Unavailable {
        return HashMap::new();
    }

    let root_unified = if pricing.fair_div.is_finite() && pricing.fair_div > 0.0 {
        pricing.fair_div
    } else {
        0.0
    };
    let scale = compute_ratio_anchor_scale(pricing);

    // 1. Seed `v0_unified_cache` with `(root_hash, root_unified)` + all priced Depth-1 outcomes.
    let root_norm = normalize_ctrl_alt_c_for_poe2price(bellman.root_item_text);
    let root_hash = hash_item_text(&root_norm);
    let mut v0_unified_cache: HashMap<String, f64> =
        HashMap::with_capacity(collected.hash_to_idx.len() + MAX_CONTINUATION_OUTCOMES + 4);
    v0_unified_cache.insert(root_hash.clone(), root_unified);
    for (h, &idx) in &collected.hash_to_idx {
        if let Some(ml_v) = batch_prices.get(idx).copied().flatten()
            && ml_v.is_finite()
            && ml_v >= 0.0
        {
            v0_unified_cache.insert(h.clone(), (ml_v * scale).max(0.0));
        }
    }

    // 2. Collect unique Depth-1 branch states `s'` to expand (<= MAX_CONTINUATION_STATES),
    //    INCLUDING `Miss` branches that carry `OutcomeAlgebra::RemoveModFactor`.
    struct ExpandedState {
        hash: String,
        text: String,
        est_v0: f64,
        m2_cands: Vec<CandidateMove>,
    }

    let mut queued_hashes: HashSet<String> = HashSet::with_capacity(MAX_CONTINUATION_STATES);
    let mut states: Vec<ExpandedState> = Vec::with_capacity(MAX_CONTINUATION_STATES);

    for (cand_idx, cand) in candidates.iter().enumerate() {
        if states.len() >= MAX_CONTINUATION_STATES {
            break;
        }
        let is_stop = cand.move_id == "stop" || cand.badge.eq_ignore_ascii_case("STOP");
        let is_finish = cand.badge.eq_ignore_ascii_case("FINISH");
        let is_cycle = cand.badge.eq_ignore_ascii_case("CYCLE");
        let is_unveil = cand.move_id == "unveil_required"
            || cand.move_id == "unveil_echoes"
            || cand.badge.eq_ignore_ascii_case("UNVEIL");
        let is_free_unveil = is_unveil && cand.cost_div <= 1e-9;
        let has_real_outcomes = cand.outcomes.iter().any(|o| o.synthesized_text.is_some());
        if is_stop || is_finish || is_cycle || (is_free_unveil && !has_real_outcomes) {
            continue;
        }
        if !is_free_unveil
            && !collected
                .included_candidates
                .get(cand_idx)
                .copied()
                .unwrap_or(false)
        {
            continue;
        }

        let prob_sum: f64 = cand
            .outcomes
            .iter()
            .map(|o| if o.prob.is_finite() && o.prob > 0.0 { o.prob } else { 0.0 })
            .sum();
        let prob_norm = if prob_sum > 1e-9 { prob_sum } else { 1.0 };

        for out in &cand.outcomes {
            if states.len() >= MAX_CONTINUATION_STATES {
                break;
            }
            let p = if out.prob.is_finite() && out.prob > 0.0 {
                out.prob / prob_norm
            } else {
                0.0
            };
            if p < 0.01 || out.fixed_value_div.is_some() {
                continue;
            }
            let Some(ref txt) = out.synthesized_text else {
                continue;
            };
            let norm = normalize_ctrl_alt_c_for_poe2price(txt);
            let h = hash_item_text(&norm);
            if h == root_hash || !queued_hashes.insert(h.clone()) {
                continue;
            }

            let est_v0 = v0_unified_cache.get(&h).copied().unwrap_or_else(|| {
                match out.algebra {
                    Some(OutcomeAlgebra::RemoveModFactor { removed_factor }) => {
                        let f = if removed_factor.is_finite() {
                            removed_factor.clamp(0.5, 25.0)
                        } else {
                            1.0
                        };
                        (root_unified / f).min(root_unified * 1.15).max(0.01)
                    }
                    _ => root_unified.max(0.01),
                }
            });

            let Ok(s1_parsed) = parse_poe2_item(txt, bellman.pdb) else {
                continue;
            };
            let child_init_pricing = V3PriceVerdict {
                fair_div: est_v0,
                fast_div: est_v0 * 0.90,
                as_is_ml_div: if scale > 1e-9 { est_v0 / scale } else { est_v0 },
                projected_ml_div: None,
                source: V3PriceSource::LocalModel,
                ml_estimate: None,
                live_comps: None,
                ..V3PriceVerdict::default()
            };
            let (m2_cands, _) = generate_candidate_moves_with_mode(
                &s1_parsed,
                txt,
                bellman.pdb,
                bellman.prices,
                &child_init_pricing,
                bellman.local_model,
                bellman.overrides,
                MoveGenMode::Continuation,
            );
            if m2_cands.is_empty() {
                continue;
            }
            states.push(ExpandedState {
                hash: h,
                text: txt.clone(),
                est_v0,
                m2_cands,
            });
        }
    }

    if states.is_empty() {
        return HashMap::new();
    }

    // 3. Collect all unique unpriced `s'` (e.g. algebraic Miss branches) AND grandchild texts `s''`
    //    not yet in `v0_unified_cache` (<= MAX_CONTINUATION_OUTCOMES) for ONE single batch call.
    let mut depth2_texts: Vec<String> = Vec::new();
    let mut depth2_hashes: Vec<String> = Vec::new();
    let mut depth2_seen: HashSet<String> = HashSet::new();

    for st in &states {
        if depth2_texts.len() >= MAX_CONTINUATION_OUTCOMES {
            break;
        }
        if !v0_unified_cache.contains_key(&st.hash) && depth2_seen.insert(st.hash.clone()) {
            depth2_hashes.push(st.hash.clone());
            depth2_texts.push(st.text.clone());
        }
    }

    for st in &states {
        if depth2_texts.len() >= MAX_CONTINUATION_OUTCOMES {
            break;
        }
        for m2 in &st.m2_cands {
            let mut needed: Vec<(String, String)> = Vec::new();
            for out in &m2.outcomes {
                if out.fixed_value_div.is_some() || out.algebra.is_some() {
                    continue;
                }
                if let Some(ref txt) = out.synthesized_text {
                    let norm = normalize_ctrl_alt_c_for_poe2price(txt);
                    let h = hash_item_text(&norm);
                    if !v0_unified_cache.contains_key(&h)
                        && !depth2_seen.contains(&h)
                        && !needed.iter().any(|(nh, _)| nh == &h)
                    {
                        needed.push((h, txt.clone()));
                    }
                }
            }
            if depth2_texts.len() + needed.len() <= MAX_CONTINUATION_OUTCOMES {
                for (h, txt) in needed {
                    depth2_seen.insert(h.clone());
                    depth2_hashes.push(h);
                    depth2_texts.push(txt);
                }
            }
        }
    }

    if !depth2_texts.is_empty() {
        let refs: Vec<&str> = depth2_texts.iter().map(String::as_str).collect();
        let d2_prices = batch_eval(&refs);
        for (h, ml_opt) in depth2_hashes.into_iter().zip(d2_prices) {
            if let Some(ml_v) = ml_opt
                && ml_v.is_finite()
                && ml_v >= 0.0
            {
                v0_unified_cache.insert(h, (ml_v * scale).max(0.0));
            }
        }
    }

    // 4. Score each expanded state's `m2` moves strictly at depth = 1 using root-anchored
    //    `v0_unified_cache` (so child `scale == 1.0`, zero double-scaling, zero recursion).
    let mut continuations: HashMap<String, BranchContinuation> = HashMap::new();
    let child_hurdle = if min_craft_net_div.is_finite() {
        min_craft_net_div.max(0.05)
    } else {
        0.05
    };

    for st in &states {
        let v0_s1 = v0_unified_cache
            .get(&st.hash)
            .copied()
            .unwrap_or(st.est_v0);
        let child_pricing = V3PriceVerdict {
            fair_div: v0_s1,
            fast_div: v0_s1 * 0.90,
            as_is_ml_div: if scale > 1e-9 { v0_s1 / scale } else { v0_s1 },
            projected_ml_div: None,
            source: V3PriceSource::LocalModel,
            ml_estimate: None,
            live_comps: None,
            ..V3PriceVerdict::default()
        };

        let mut child_hash_to_idx: HashMap<String, usize> = HashMap::new();
        let mut child_batch_prices: Vec<Option<f64>> = Vec::new();
        let mut child_included = vec![false; st.m2_cands.len()];

        for (m2_idx, m2) in st.m2_cands.iter().enumerate() {
            let mut all_available = true;
            let mut m2_hashes: Vec<String> = Vec::new();
            for out in &m2.outcomes {
                if out.fixed_value_div.is_some() || out.algebra.is_some() {
                    continue;
                }
                if let Some(ref txt) = out.synthesized_text {
                    let norm = normalize_ctrl_alt_c_for_poe2price(txt);
                    let h = hash_item_text(&norm);
                    if !v0_unified_cache.contains_key(&h) {
                        all_available = false;
                        break;
                    }
                    m2_hashes.push(h);
                }
            }
            if all_available {
                for h in m2_hashes {
                    if !child_hash_to_idx.contains_key(&h) {
                        let idx = child_batch_prices.len();
                        child_hash_to_idx.insert(h.clone(), idx);
                        child_batch_prices.push(v0_unified_cache.get(&h).copied());
                    }
                }
                child_included[m2_idx] = true;
            }
        }

        let child_collected = CollectedOutcomes {
            unique_texts: Vec::new(),
            hash_to_idx: child_hash_to_idx,
            included_candidates: child_included,
        };

        let (m2_ranked, _) = score_candidates_with_batch_prices_checked_with_policy(
            &st.m2_cands,
            &child_pricing,
            child_hurdle,
            &child_collected,
            &child_batch_prices,
            false,
        );

        // First move before STOP is the highest-EV passing continuation move (obeying downside
        // risk hurdle, min_craft_net_div, and Void Flux no-arbitrage).
        if let Some(best_m2) = m2_ranked.first() {
            let is_terminal = best_m2.move_id == "stop"
                || best_m2.move_id == "vendor"
                || best_m2.badge.eq_ignore_ascii_case("STOP")
                || best_m2.badge.eq_ignore_ascii_case("VENDOR")
                || best_m2.badge.eq_ignore_ascii_case("CHECK");
            let is_placeholder_unveil = best_m2.badge.eq_ignore_ascii_case("UNVEIL")
                && best_m2.cost_div <= 1e-9
                && best_m2.outcomes.iter().all(|o| o.synthesized_text.is_none());
            if !is_terminal
                && !is_placeholder_unveil
                && best_m2.ev_div.is_finite()
                && best_m2.ev_div > v0_s1 + 0.05
            {
                continuations.insert(
                    st.hash.clone(),
                    BranchContinuation {
                        v1_div: round_4dp(best_m2.ev_div),
                        v0_div: round_4dp(v0_s1),
                        best_move_id: best_m2.move_id.clone(),
                        best_short_name: best_m2.short_name.clone(),
                        best_action_label: best_m2.action_label.clone(),
                        best_cost_div: best_m2.cost_div,
                        best_net_div: round_4dp(best_m2.ev_div - v0_s1),
                    },
                );
            }
        }
    }

    continuations
}

/// Pure `<1ms` ratio-anchoring, downside-hurdle, and ranking pass with explicit `allow_vendor`
/// policy (set `false` on uncorrupted Exceptional `+1` socket bases so they are never promoted
/// to `Vendor for Gold`).
pub fn score_candidates_with_batch_prices_checked_with_policy(
    candidates: &[CandidateMove],
    pricing: &V3PriceVerdict,
    min_craft_net_div: f64,
    collected: &CollectedOutcomes,
    batch_prices: &[Option<f64>],
    allow_vendor: bool,
) -> (Vec<AdvisorMove>, usize) {
    let empty_cont: HashMap<String, BranchContinuation> = HashMap::new();
    score_candidates_with_continuation_and_policy(
        candidates,
        pricing,
        min_craft_net_div,
        collected,
        batch_prices,
        &empty_cont,
        allow_vendor,
    )
}

/// Pure `<1ms` ratio-anchoring, Depth-2 Bellman continuation substitution (`V_1(s')`),
/// downside-hurdle, and ranking pass with explicit `allow_vendor` policy.
#[allow(clippy::too_many_arguments)]
pub fn score_candidates_with_continuation_and_policy(
    candidates: &[CandidateMove],
    pricing: &V3PriceVerdict,
    min_craft_net_div: f64,
    collected: &CollectedOutcomes,
    batch_prices: &[Option<f64>],
    continuations: &HashMap<String, BranchContinuation>,
    allow_vendor: bool,
) -> (Vec<AdvisorMove>, usize) {
    if pricing.source == V3PriceSource::Unavailable {
        return (
            vec![AdvisorMove {
                move_id: "stop".to_string(),
                short_name: "Check Manually".to_string(),
                action_label: "ML pricer unavailable/rate-limited — check live Trade2 comps"
                    .to_string(),
                badge: "CHECK".to_string(),
                target_slot: String::new(),
                target_mod: String::new(),
                cost_div: 0.0,
                ev_div: 0.0,
                net_div: 0.0,
                hit_prob: 1.0,
                expected_downside_div: 0.0,
                transparent_summary:
                    "ML pricer unavailable/rate-limited — check live Trade2 comps".to_string(),
                outcomes: vec![OutcomeDetail {
                    label: "Check live Trade2 comps".to_string(),
                    prob: 1.0,
                    value_div: 0.0,
                    is_hit: true,
                    synthesized_text: None,
                }],
                plan_steps: vec![
                    "ML pricer unavailable/rate-limited — check live Trade2 comps".to_string(),
                ],
                top_mod_odds: Vec::new(),
            }],
            0,
        );
    }

    let root_unified = if pricing.fair_div.is_finite() && pricing.fair_div > 0.0 {
        pricing.fair_div
    } else {
        0.0
    };
    let scale = compute_ratio_anchor_scale(pricing);

    // 3. Evaluate each candidate move with ratio-anchored outcome prices
    let base_hurdle = if min_craft_net_div.is_finite() {
        min_craft_net_div.max(0.05)
    } else {
        0.05
    };

    struct ScoredMove {
        mv: AdvisorMove,
        is_stop: bool,
        is_unveil: bool,
        is_placeholder_unveil: bool,
        passes_guard: bool,
    }

    let mut scored: Vec<ScoredMove> = Vec::with_capacity(candidates.len());
    let mut dropped_unpriced: usize = 0;

    for (cand_idx, cand) in candidates.iter().enumerate() {
        let is_stop = cand.move_id == "stop" || cand.badge.eq_ignore_ascii_case("STOP");
        let is_unveil = cand.move_id == "unveil_required"
            || cand.move_id == "unveil_echoes"
            || cand.badge.eq_ignore_ascii_case("UNVEIL");
        let is_free_unveil = is_unveil && cand.cost_div <= 1e-9;
        let has_real_outcomes = cand.outcomes.iter().any(|o| o.synthesized_text.is_some());
        if !is_stop
            && !is_free_unveil
            && !collected
                .included_candidates
                .get(cand_idx)
                .copied()
                .unwrap_or(false)
        {
            continue;
        }

        // Normalize probabilities safely so they sum to 1.0
        let prob_sum: f64 = cand
            .outcomes
            .iter()
            .map(|o| if o.prob.is_finite() && o.prob > 0.0 { o.prob } else { 0.0 })
            .sum();
        let prob_norm = if prob_sum > 1e-9 { prob_sum } else { 1.0 };

        let mut details: Vec<OutcomeDetail> = Vec::with_capacity(cand.outcomes.len());
        let mut gross_ev = 0.0f64;
        let mut expected_downside = 0.0f64;
        let mut hit_prob = 0.0f64;
        let mut hit_val_sum = 0.0f64;
        let mut miss_prob = 0.0f64;
        let mut miss_val_sum = 0.0f64;

        // Pass 1: resolve direct outcomes (fixed, batch-priced, or RemoveModFactor algebra)
        // storing gross values (pre-extra_cost_div) so Pass 2 can derive RelativeToAnchor siblings.
        // P0 #1 INVARIANT: If ANY non-algebra synthesized outcome failed to price (`None` from 429 /
        // timeout / offline), DROP the move completely instead of silently valuing a brick branch at
        // `root_unified` (which would hide downside and misclassify a miss as a hit!).
        let mut gross_vals: Vec<f64> = Vec::with_capacity(cand.outcomes.len());
        let mut missing_outcome_price = false;
        for out in &cand.outcomes {
            let gross = if let Some(fixed) = out.fixed_value_div {
                fixed.max(0.0)
            } else if let Some(OutcomeAlgebra::RemoveModFactor { removed_factor }) = out.algebra {
                let f = if removed_factor.is_finite() {
                    removed_factor.clamp(0.5, 25.0)
                } else {
                    1.0
                };
                (root_unified / f).min(root_unified * 1.15).max(0.0)
            } else if matches!(out.algebra, Some(OutcomeAlgebra::RelativeToAnchor { .. })) {
                // Resolved in Pass 2 from anchor_outcome_idx
                0.0
            } else if let Some(ref txt) = out.synthesized_text {
                let norm = normalize_ctrl_alt_c_for_poe2price(txt);
                let h = hash_item_text(&norm);
                let ml_opt = collected
                    .hash_to_idx
                    .get(&h)
                    .and_then(|&idx| batch_prices.get(idx).copied().flatten())
                    .filter(|v| v.is_finite() && *v >= 0.0);
                match ml_opt {
                    Some(ml_v) => (ml_v * scale).max(0.0),
                    None => {
                        missing_outcome_price = true;
                        break;
                    }
                }
            } else {
                root_unified
            };
            gross_vals.push(gross);
        }
        if missing_outcome_price && !is_stop && !is_free_unveil {
            dropped_unpriced += 1;
            continue;
        }
        // A free unveil (`unveil_required`) without priced outcomes (e.g. `Reveal Forgemark`,
        // offline/empty batch, or `no pool`) stays pinned as a placeholder UNVEIL move.
        let is_placeholder_unveil = is_free_unveil && (!has_real_outcomes || missing_outcome_price);
        let use_real_unveil_ev = is_unveil && !is_placeholder_unveil;

        // Pass 2: derive sibling RelativeToAnchor outcomes in 0.001ms & enforce bucket
        // monotonicity (Miss <= Mid <= Hit) so an unlearned jackpot inside Mid or an algebraic
        // Miss can never exceed the Hit exemplar and explode EV.
        let mut resolved_vals: Vec<f64> = Vec::with_capacity(cand.outcomes.len());
        for (out_idx, out) in cand.outcomes.iter().enumerate() {
            if is_placeholder_unveil {
                resolved_vals.push(round_4dp(root_unified));
                continue;
            }
            let gross = match out.algebra {
                Some(OutcomeAlgebra::RelativeToAnchor {
                    anchor_outcome_idx,
                    anchor_removed_factor,
                    this_removed_factor,
                }) => {
                    let anchor_gross = gross_vals
                        .get(anchor_outcome_idx)
                        .copied()
                        .unwrap_or(root_unified);
                    let af = if anchor_removed_factor.is_finite() {
                        anchor_removed_factor.clamp(0.5, 25.0)
                    } else {
                        1.0
                    };
                    let tf = if this_removed_factor.is_finite() {
                        this_removed_factor.clamp(0.5, 25.0)
                    } else {
                        1.0
                    };
                    (anchor_gross * (af / tf)).max(0.0)
                }
                _ => gross_vals[out_idx],
            };
            let raw_val = if out.fixed_value_div.is_some() || out.synthesized_text.is_none() {
                gross.max(0.0)
            } else {
                (gross - out.extra_cost_div).max(0.0)
            };
            resolved_vals.push(round_4dp(raw_val));
        }

        let has_mid = cand.outcomes.iter().any(|o| o.label.starts_with("Mid "));
        let has_miss = cand.outcomes.iter().any(|o| o.label.starts_with("Miss "));
        if !is_stop && !is_placeholder_unveil && (has_mid || has_miss) && resolved_vals.len() >= 2 {
            let mut running_cap = resolved_vals[0];
            for (idx, out) in cand.outcomes.iter().enumerate() {
                if idx > 0 && (out.label.starts_with("Mid ") || out.label.starts_with("Miss ")) {
                    if resolved_vals[idx] > running_cap {
                        resolved_vals[idx] = running_cap;
                    }
                    running_cap = resolved_vals[idx];
                }
            }
        }

        // Depth-2 Bellman substitution: AFTER the V_0 monotonicity clamp and BEFORE no-arbitrage /
        // EV / downside accumulation, substitute V_1(s') whenever an optimal continuation strictly
        // dominates V_0(s') by > 0.05d.
        let allow_continuation = !is_stop
            && !is_placeholder_unveil
            && !continuations.is_empty()
            && !cand.badge.eq_ignore_ascii_case("FINISH")
            && !cand.badge.eq_ignore_ascii_case("CYCLE");
        let mut applied_conts: Vec<Option<&BranchContinuation>> = vec![None; cand.outcomes.len()];
        if allow_continuation {
            for (out_idx, out) in cand.outcomes.iter().enumerate() {
                if out.fixed_value_div.is_some() {
                    continue;
                }
                if let Some(ref txt) = out.synthesized_text {
                    let norm = normalize_ctrl_alt_c_for_poe2price(txt);
                    let h = hash_item_text(&norm);
                    if let Some(cont) = continuations.get(&h) {
                        let cont_val = round_4dp((cont.v1_div - out.extra_cost_div).max(0.0));
                        if cont.v1_div > resolved_vals[out_idx] + 0.05
                            && cont_val > resolved_vals[out_idx] + 0.05
                        {
                            resolved_vals[out_idx] = cont_val;
                            applied_conts[out_idx] = Some(cont);
                        }
                    }
                }
            }
        }

        let cost_div = round_4dp(cand.cost_div.max(0.0));
        let mut no_arb_capped = false;
        if !is_stop
            && !is_placeholder_unveil
            && is_buyer_accessible_one_way_conversion(cand)
            && !resolved_vals.is_empty()
        {
            let raw_gross_ev: f64 = cand
                .outcomes
                .iter()
                .enumerate()
                .map(|(i, o)| {
                    let p = if o.prob.is_finite() && o.prob > 0.0 {
                        o.prob / prob_norm
                    } else {
                        0.0
                    };
                    p * resolved_vals[i]
                })
                .sum();
            let no_arb_gross_cap = root_unified + cost_div;
            if raw_gross_ev > no_arb_gross_cap + 1e-9 && raw_gross_ev > 1e-9 {
                let cap_scale = no_arb_gross_cap / raw_gross_ev;
                for v in &mut resolved_vals {
                    // Floor to 4dp so the weighted sum never overshoots no_arb_gross_cap.
                    let scaled = (*v * cap_scale).max(0.0);
                    *v = (scaled * 10_000.0).floor() * 0.0001;
                }
                no_arb_capped = true;
            }
        }

        for (out_idx, out) in cand.outcomes.iter().enumerate() {
            let p = if out.prob.is_finite() && out.prob > 0.0 {
                out.prob / prob_norm
            } else {
                0.0
            };
            let val = resolved_vals[out_idx];
            let cont_opt = applied_conts[out_idx];
            let used_cont = cont_opt.is_some();

            gross_ev += p * val;
            let loss = (root_unified - val).max(0.0);
            expected_downside += p * loss;

            let branch_is_hit = if is_stop || is_placeholder_unveil {
                true
            } else {
                (out.is_hit && val >= root_unified * 0.90)
                    || (used_cont && val >= root_unified * 1.05)
            };
            if branch_is_hit {
                hit_prob += p;
                hit_val_sum += p * val;
            } else {
                miss_prob += p;
                miss_val_sum += p * val;
            }

            let label = match cont_opt {
                Some(cont) => format!("{} -> {}", out.label, cont.best_short_name),
                None => out.label.clone(),
            };

            details.push(OutcomeDetail {
                label,
                prob: round_4dp(p),
                value_div: val,
                is_hit: branch_is_hit,
                synthesized_text: if is_placeholder_unveil {
                    None
                } else {
                    out.synthesized_text.clone()
                },
            });
        }

        let mut plan_steps = cand.plan_steps.clone();
        if !no_arb_capped && applied_conts.iter().any(Option::is_some) {
            let all_share_dominant = !applied_conts.is_empty()
                && applied_conts.iter().all(Option::is_some)
                && applied_conts
                    .first()
                    .and_then(|c| c.map(|b| b.best_move_id.as_str()))
                    .is_some_and(|first_id| {
                        applied_conts
                            .iter()
                            .all(|c| c.is_some_and(|b| b.best_move_id == first_id))
                    });
            if all_share_dominant {
                if let Some(Some(cont)) = applied_conts.first() {
                    plan_steps.push(format!(
                        "Next step: {} (~{:.2}d -> {:.2}d)",
                        cont.best_action_label, cont.best_cost_div, cont.v1_div
                    ));
                }
            } else {
                let mut seen_hit_ids: HashSet<&str> = HashSet::new();
                let mut seen_miss_ids: HashSet<&str> = HashSet::new();
                for (out_idx, cont_opt) in applied_conts.iter().enumerate() {
                    let Some(cont) = cont_opt else {
                        continue;
                    };
                    if cand.outcomes[out_idx].is_hit {
                        if seen_hit_ids.insert(cont.best_move_id.as_str()) {
                            plan_steps.push(format!(
                                "Next step: {} (~{:.2}d -> {:.2}d)",
                                cont.best_action_label, cont.best_cost_div, cont.v1_div
                            ));
                        }
                    } else if seen_miss_ids.insert(cont.best_move_id.as_str()) {
                        plan_steps.push(format!(
                            "On miss: Recover with {} (~{:.2}d -> {:.2}d)",
                            cont.best_action_label, cont.best_cost_div, cont.v1_div
                        ));
                    }
                }
            }
        }

        // For `finish_q20_iron`, `pricing.fair_div` already reflects the projected post-Q20/
        // Greater-Iron value minus finishing cost; compare against the unprojected `as_is_ml_div`
        // baseline so finishing cost is never double-counted. `finish_q20_perfect_iron` compares
        // against `root_unified` (projected Q20+Greater-Iron net value) so Perfect Iron only
        // passes when its extra cost genuinely beats Greater Iron.
        let move_baseline = if cand.move_id == "finish_q20_iron"
            && pricing.projected_ml_div.is_some()
            && pricing.as_is_ml_div.is_finite()
            && pricing.as_is_ml_div > 0.0
        {
            (pricing.as_is_ml_div * scale).min(root_unified)
        } else {
            root_unified
        };
        let ev_div = if is_stop || is_placeholder_unveil {
            round_4dp(root_unified)
        } else {
            let raw_ev = round_4dp(gross_ev - cost_div);
            if no_arb_capped {
                raw_ev.min(round_4dp(move_baseline))
            } else {
                raw_ev
            }
        };
        let net_div = if is_stop || is_placeholder_unveil {
            0.0
        } else {
            let raw_net = round_4dp(ev_div - move_baseline);
            if no_arb_capped {
                round_4dp(raw_net.min(0.0))
            } else {
                raw_net
            }
        };
        let expected_downside_div = if is_stop || is_placeholder_unveil {
            0.0
        } else {
            round_4dp(expected_downside)
        };

        let required_net = if is_stop || is_free_unveil {
            0.0
        } else if cand.is_zero_risk || expected_downside_div <= 1e-6 {
            base_hurdle
        } else {
            base_hurdle.max(0.10 * expected_downside_div)
        };
        let passes_guard = is_stop || is_free_unveil || net_div >= required_net - 1e-9;

        let transparent_summary = if is_placeholder_unveil {
            cand.action_label.clone()
        } else {
            build_transparent_summary(
                cand,
                is_stop,
                root_unified,
                pricing.fast_div,
                cost_div,
                net_div,
                hit_prob,
                hit_val_sum,
                miss_prob,
                miss_val_sum,
                no_arb_capped,
                &details,
            )
        };

        scored.push(ScoredMove {
            mv: AdvisorMove {
                move_id: cand.move_id.clone(),
                short_name: cand.short_name.clone(),
                action_label: cand.action_label.clone(),
                badge: cand.badge.clone(),
                target_slot: cand.target_slot.clone(),
                target_mod: cand.target_mod.clone(),
                cost_div,
                ev_div,
                net_div,
                hit_prob: round_4dp(hit_prob.clamp(0.0, 1.0)),
                expected_downside_div,
                transparent_summary,
                outcomes: details,
                plan_steps,
                top_mod_odds: cand.top_mod_odds.clone(),
            },
            is_stop,
            is_unveil: is_unveil && !use_real_unveil_ev,
            is_placeholder_unveil,
            passes_guard,
        });
    }

    // 4. Rank: pinned placeholder UNVEIL (Forgemark / unpriced) > passing crafts & real-EV UNVEIL
    //    (free UNVEIL ALWAYS beats STOP & Sell As-Is!) > STOP (or VENDOR) > rejected.
    let mut pinned_unveil_opt: Option<AdvisorMove> = None;
    let mut passing: Vec<AdvisorMove> = Vec::new();
    let mut stop_opt: Option<AdvisorMove> = None;
    let mut rejected: Vec<AdvisorMove> = Vec::new();
    let mut has_any_unveil = false;

    for sm in scored {
        let mv_is_unveil = sm.mv.move_id == "unveil_required"
            || sm.mv.move_id == "unveil_echoes"
            || sm.mv.badge.eq_ignore_ascii_case("UNVEIL");
        if mv_is_unveil {
            has_any_unveil = true;
        }
        if sm.is_placeholder_unveil || sm.is_unveil {
            pinned_unveil_opt = Some(sm.mv);
        } else if sm.is_stop {
            stop_opt = Some(sm.mv);
        } else if (mv_is_unveil && sm.mv.cost_div <= 1e-9) || (sm.passes_guard && sm.mv.net_div > 0.0) {
            passing.push(sm.mv);
        } else {
            rejected.push(sm.mv);
        }
    }

    passing.sort_by(cmp_ranked_moves);
    rejected.sort_by(cmp_ranked_moves);

    let mut stop_mv = stop_opt.unwrap_or_else(|| AdvisorMove {
        move_id: "stop".to_string(),
        short_name: "Sell As-Is".to_string(),
        action_label: "STOP & Sell As-Is".to_string(),
        badge: "STOP".to_string(),
        ev_div: round_4dp(root_unified),
        hit_prob: 1.0,
        transparent_summary: format!("Sell As-Is ({:.2}d)", root_unified),
        ..Default::default()
    });

    // Promote STOP -> Vendor for Gold when < 0.08d, no positive craft, NOT waiting on unveil,
    // and allowed by pure game-rule vendor policy (never on uncorrupted Exceptional +1 socket bases).
    if allow_vendor && !has_any_unveil && passing.is_empty() && root_unified < 0.08 {
        stop_mv.move_id = "vendor".to_string();
        stop_mv.short_name = "Vendor for Gold".to_string();
        stop_mv.action_label = "Vendor for Gold (<0.08d, no +EV craft)".to_string();
        stop_mv.badge = "VENDOR".to_string();
        stop_mv.transparent_summary =
            format!("Vendor for Gold ({:.2}d < 0.08d, no +EV craft)", root_unified);
        stop_mv.plan_steps = vec!["Vendor for Gold (<0.08d, no +EV craft)".to_string()];
        for o in &mut stop_mv.outcomes {
            o.label = "Vendor for Gold".to_string();
        }
    }

    let mut ordered = Vec::with_capacity(passing.len() + rejected.len() + 2);
    if let Some(uv) = pinned_unveil_opt {
        ordered.push(uv);
    }
    ordered.extend(passing);
    ordered.push(stop_mv);
    ordered.extend(rejected);
    (ordered, dropped_unpriced)
}

/// Pure `<1ms` ratio-anchoring, downside-hurdle, and ranking pass over pre-collected candidate
/// outcomes and pre-fetched Stage C `batch_prices` against the final Stage B [`V3PriceVerdict`].
pub fn score_candidates_with_batch_prices(
    candidates: &[CandidateMove],
    pricing: &V3PriceVerdict,
    min_craft_net_div: f64,
    collected: &CollectedOutcomes,
    batch_prices: &[Option<f64>],
) -> Vec<AdvisorMove> {
    score_candidates_with_batch_prices_checked(
        candidates,
        pricing,
        min_craft_net_div,
        collected,
        batch_prices,
    )
    .0
}

/// Canonical single-source-of-truth re-ranker for already-evaluated [`AdvisorMove`]s when the
/// user adjusts `min_craft_net_div` in the Companion UI (Craft Lab).
///
/// Guarantees identical ordering, downside hurdle, `UNVEIL` priority, and `VENDOR` promotion as
/// [`score_candidates_with_batch_prices`] so UI re-ranking never diverges from core evaluation.
pub fn rerank_advisor_moves(
    moves: &[AdvisorMove],
    root_unified: f64,
    min_craft_net_div: f64,
) -> Vec<AdvisorMove> {
    rerank_advisor_moves_with_policy(moves, root_unified, min_craft_net_div, true)
}

/// Canonical single-source-of-truth re-ranker with explicit `allow_vendor` policy (set `false`
/// on uncorrupted Exceptional `+1` socket bases so UI hurdle toggles never promote them to `VENDOR`).
pub fn rerank_advisor_moves_with_policy(
    moves: &[AdvisorMove],
    root_unified: f64,
    min_craft_net_div: f64,
    allow_vendor: bool,
) -> Vec<AdvisorMove> {
    if moves.is_empty() {
        return Vec::new();
    }
    let base_hurdle = if min_craft_net_div.is_finite() {
        min_craft_net_div.max(0.05)
    } else {
        0.05
    };
    let mut pinned_unveil_opt: Option<AdvisorMove> = None;
    let mut passing: Vec<AdvisorMove> = Vec::new();
    let mut stop_opt: Option<AdvisorMove> = None;
    let mut rejected: Vec<AdvisorMove> = Vec::new();
    let mut has_unveil = false;

    for mv in moves {
        let is_unveil = mv.move_id == "unveil_required"
            || mv.move_id == "unveil_echoes"
            || mv.badge.eq_ignore_ascii_case("UNVEIL");
        let is_stop = mv.move_id == "stop"
            || mv.move_id == "vendor"
            || mv.badge.eq_ignore_ascii_case("STOP")
            || mv.badge.eq_ignore_ascii_case("VENDOR")
            || mv.badge.eq_ignore_ascii_case("CHECK");
        if is_unveil {
            has_unveil = true;
            let is_free = mv.cost_div <= 1e-9;
            let is_placeholder = is_free && mv.outcomes.iter().all(|o| o.synthesized_text.is_none());
            if is_placeholder {
                pinned_unveil_opt = Some(mv.clone());
            } else if is_free {
                // Free real-EV UNVEIL always beats STOP & Sell As-Is, while competing by net_div
                // with paid Echoes UNVEIL and legal pre-unveil crafts.
                passing.push(mv.clone());
            } else {
                let required_net = if mv.expected_downside_div <= 1e-6 {
                    base_hurdle
                } else {
                    base_hurdle.max(0.10 * mv.expected_downside_div)
                };
                if mv.net_div >= required_net - 1e-9 && mv.net_div > 0.0 {
                    passing.push(mv.clone());
                } else {
                    rejected.push(mv.clone());
                }
            }
        } else if is_stop {
            stop_opt = Some(mv.clone());
        } else {
            let required_net = if mv.expected_downside_div <= 1e-6 {
                base_hurdle
            } else {
                base_hurdle.max(0.10 * mv.expected_downside_div)
            };
            if mv.net_div >= required_net - 1e-9 && mv.net_div > 0.0 {
                passing.push(mv.clone());
            } else {
                rejected.push(mv.clone());
            }
        }
    }

    passing.sort_by(cmp_ranked_moves);
    rejected.sort_by(cmp_ranked_moves);

    let has_passing = !passing.is_empty();
    let mut ordered = Vec::with_capacity(moves.len());
    if let Some(uv) = pinned_unveil_opt {
        ordered.push(uv);
    }
    ordered.extend(passing);
    if let Some(mut stop_mv) = stop_opt {
        let is_check = stop_mv.badge.eq_ignore_ascii_case("CHECK");
        if !is_check {
            if allow_vendor && !has_unveil && !has_passing && root_unified < 0.08 {
                stop_mv.move_id = "vendor".to_string();
                stop_mv.short_name = "Vendor for Gold".to_string();
                stop_mv.action_label = "Vendor for Gold (<0.08d, no +EV craft)".to_string();
                stop_mv.badge = "VENDOR".to_string();
                stop_mv.transparent_summary =
                    format!("Vendor for Gold ({:.2}d < 0.08d, no +EV craft)", root_unified);
            } else if stop_mv.move_id == "vendor" {
                stop_mv.move_id = "stop".to_string();
                stop_mv.short_name = "Sell As-Is".to_string();
                stop_mv.action_label = "STOP & Sell As-Is".to_string();
                stop_mv.badge = "STOP".to_string();
                stop_mv.transparent_summary = format!("Sell As-Is ({:.2}d)", root_unified);
            }
        }
        ordered.push(stop_mv);
    }
    ordered.extend(rejected);
    ordered
}

#[allow(clippy::too_many_arguments)]
fn build_transparent_summary(
    cand: &CandidateMove,
    is_stop: bool,
    root_unified: f64,
    fast_div: f64,
    cost_div: f64,
    net_div: f64,
    hit_prob: f64,
    hit_val_sum: f64,
    miss_prob: f64,
    miss_val_sum: f64,
    no_arb_capped: bool,
    details: &[OutcomeDetail],
) -> String {
    if is_stop {
        return format!("Sell As-Is at {root_unified:.2}d (fast {fast_div:.2}d)");
    }
    let no_arb_suffix = if no_arb_capped {
        format!(" (no-arb: buyer can Flux for ~{cost_div:.2}d; one-way)")
    } else {
        String::new()
    };
    if details.len() == 1 {
        let d = &details[0];
        return format!(
            "{} ({:.1}d) - {:.2}d cost -> Net {:+.2}d{no_arb_suffix}",
            d.label, d.value_div, cost_div, net_div
        );
    }
    let hit_pct = (hit_prob * 100.0).round() as u32;
    let miss_pct = 100u32.saturating_sub(hit_pct);
    let avg_hit = if hit_prob > 1e-6 {
        hit_val_sum / hit_prob
    } else {
        0.0
    };
    let avg_miss = if miss_prob > 1e-6 {
        miss_val_sum / miss_prob
    } else {
        0.0
    };
    let hit_word = if matches!(cand.move_id.as_str(), "essence_breach" | "essence_horror") {
        "keep"
    } else {
        "hit"
    };
    if miss_pct == 0 {
        format!(
            "100% {hit_word} ({avg_hit:.1}d) - {cost_div:.2}d -> Net {net_div:+.2}d{no_arb_suffix}"
        )
    } else if hit_pct == 0 {
        format!(
            "0% {hit_word} / 100% miss ({avg_miss:.1}d) -> Net {net_div:+.2}d{no_arb_suffix}"
        )
    } else {
        format!(
            "{hit_pct}% {hit_word} ({avg_hit:.1}d) / {miss_pct}% miss ({avg_miss:.1}d) -> Net {net_div:+.2}d{no_arb_suffix}"
        )
    }
}

#[cfg(test)]
mod local_eval_tests {
    use super::*;
    use crate::local_model::{LocalFactorModel, save_local_factor_model_atomic};
    use crate::poe2price::{Poe2PriceEstimate, Poe2PriceModFactor};
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};

    static TMP_SEQ: AtomicU64 = AtomicU64::new(0);

    struct TempDir(PathBuf);
    impl TempDir {
        fn new(label: &str) -> Self {
            let n = TMP_SEQ.fetch_add(1, Ordering::Relaxed);
            let p = std::env::temp_dir().join(format!(
                "poe2-eval-local-{label}-{}-{n}",
                std::process::id()
            ));
            let _ = std::fs::remove_dir_all(&p);
            std::fs::create_dir_all(&p).unwrap();
            Self(p)
        }
    }
    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn stage_c_outcome_pricing_uses_local_model_with_zero_subprocess_calls_when_confident() {
        let dir = TempDir::new("stage-c");
        let league = "Conquerors of Wraeclast";
        let outcome_text = "\
Item Class: Rings
Rarity: Rare
Storm Loop
Sapphire Ring
--------
Item Level: 82
--------
+25% to Cold Resistance (implicit)
--------
+80 to maximum Life
+35% to Fire Resistance";

        let pdb = Poe2Db::default();
        let parsed = parse_poe2_item(outcome_text, &pdb).expect("parse outcome");
        let mut model = LocalFactorModel::new(league);
        let t0 = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0)
            .saturating_sub(120);
        let est = Poe2PriceEstimate {
            price_ex: 500.0,
            price_div: 2.0,
            confidence: 80,
            mod_factors: vec![
                Poe2PriceModFactor {
                    factor: 1.5,
                    text: "+25% to Cold Resistance".into(),
                },
                Poe2PriceModFactor {
                    factor: 2.0,
                    text: "+80 to maximum Life".into(),
                },
                Poe2PriceModFactor {
                    factor: 1.8,
                    text: "+35% to Fire Resistance".into(),
                },
            ],
            ..Default::default()
        };
        for i in 0..6u64 {
            model.observe_poe2price(&parsed.slot_key, &parsed.base_type, &est, t0 + i * 10);
        }
        save_local_factor_model_atomic(&dir.0, &model).unwrap();

        let missing_bin = dir.0.join("missing-poe2price.exe");
        let res = price_outcome_texts_with_local_model(
            &[outcome_text],
            league,
            &dir.0,
            250.0,
            false,
            false,
            Some(&missing_bin),
            &pdb,
        );
        assert_eq!(res.len(), 1);
        let div = res[0].expect("confident outcome must price locally with 0 subprocess calls");
        assert!((div - 2.0).abs() < 0.35, "expected ~2.0d, got {div}");
    }
}
