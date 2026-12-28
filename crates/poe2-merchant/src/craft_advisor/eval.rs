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

use crate::craft_advisor::moves::{CandidateMove, OutcomeAlgebra};
use crate::craft_advisor::{AdvisorMove, OutcomeDetail};
use crate::history::hash_item_text;
use crate::local_model::{load_local_factor_model_cached, load_model_overrides_cached};
use crate::poe2price::{
    normalize_ctrl_alt_c_for_poe2price, project_unfinished_defences_for_poe2price,
};
use crate::v3_pricer::{V3PriceSource, V3PriceVerdict};
use poe2_craft_solver::{
    Poe2Db, is_attack_weapon_slot, parse_poe2_item, projected_defences, state_from_parsed,
};
use std::collections::HashMap;
use std::path::Path;

/// Maximum unique synthesized outcome texts priced per Craft Advisor solve (prioritized by
/// candidate move order). Native local-model scoring runs in `<0.05ms`/item, so 32 outcomes
/// covers all legal moves cleanly in `<2ms` without silently dropping Exalt/Forgemark/Chaos.
pub const MAX_ADVISOR_UNIQUE_OUTCOMES: usize = 64;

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
        (v * 10_000.0).round() * 0.0001
    } else {
        0.0
    }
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

        for (out_idx, out) in cand.outcomes.iter().enumerate() {
            let p = if out.prob.is_finite() && out.prob > 0.0 {
                out.prob / prob_norm
            } else {
                0.0
            };
            let val = resolved_vals[out_idx];

            gross_ev += p * val;
            let loss = (root_unified - val).max(0.0);
            expected_downside += p * loss;

            let branch_is_hit = if is_stop || is_placeholder_unveil {
                true
            } else {
                out.is_hit && val >= root_unified * 0.90
            };
            if branch_is_hit {
                hit_prob += p;
                hit_val_sum += p * val;
            } else {
                miss_prob += p;
                miss_val_sum += p * val;
            }

            details.push(OutcomeDetail {
                label: out.label.clone(),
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

        let cost_div = round_4dp(cand.cost_div.max(0.0));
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
            round_4dp(gross_ev - cost_div)
        };
        let net_div = if is_stop || is_placeholder_unveil {
            0.0
        } else {
            round_4dp(ev_div - move_baseline)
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
                plan_steps: cand.plan_steps.clone(),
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
    details: &[OutcomeDetail],
) -> String {
    if is_stop {
        return format!("Sell As-Is at {root_unified:.2}d (fast {fast_div:.2}d)");
    }
    if details.len() == 1 {
        let d = &details[0];
        return format!(
            "{} ({:.1}d) - {:.2}d cost -> Net {:+.2}d",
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
            "100% {hit_word} ({avg_hit:.1}d) - {cost_div:.2}d -> Net {net_div:+.2}d"
        )
    } else if hit_pct == 0 {
        format!(
            "0% {hit_word} / 100% miss ({avg_miss:.1}d) -> Net {net_div:+.2}d"
        )
    } else {
        format!(
            "{hit_pct}% {hit_word} ({avg_hit:.1}d) / {miss_pct}% miss ({avg_miss:.1}d) -> Net {net_div:+.2}d"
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
