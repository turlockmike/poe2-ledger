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

use crate::craft_advisor::moves::CandidateMove;
use crate::craft_advisor::{AdvisorMove, OutcomeDetail};
use crate::history::hash_item_text;
use crate::poe2price::{fetch_poe2price_batch, normalize_ctrl_alt_c_for_poe2price};
use crate::v3_pricer::{V3PriceSource, V3PriceVerdict};
use std::collections::HashMap;
use std::path::Path;

fn round_4dp(v: f64) -> f64 {
    if v.is_finite() {
        (v * 10_000.0).round() * 0.0001
    } else {
        0.0
    }
}

/// Compute the bounded ratio-anchor calibration factor mapping `poe2price -m` outcome estimates
/// onto the V3 Unified Live Pricer's scale (`[0.45, 2.50]`).
pub fn compute_ratio_anchor_scale(pricing: &V3PriceVerdict) -> f64 {
    let root_unified = pricing.fair_div;
    let root_ml = pricing
        .as_is_ml_div
        .max(pricing.projected_ml_div.unwrap_or(0.0));
    let has_live_anchor = pricing
        .live_comps
        .as_ref()
        .is_some_and(|lc| lc.comp_count > 0)
        && matches!(
            pricing.source,
            V3PriceSource::LiveCompsAndMl | V3PriceSource::LiveUnique
        );
    if has_live_anchor && root_ml >= 0.25 && root_unified.is_finite() && root_unified > 0.0 {
        (root_unified / root_ml).clamp(0.45, 2.50)
    } else {
        1.0
    }
}

/// Evaluate all `candidates` in ONE deduplicated parallel `fetch_poe2price_batch` call.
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
    evaluate_candidates_with_evaluator(candidates, pricing, min_craft_net_div, |texts| {
        fetch_poe2price_batch(
            texts,
            league,
            league_dir,
            ex_per_div,
            offline,
            no_cache,
            bin_override,
        )
        .into_iter()
        .map(|opt| opt.map(|e| e.price_div))
        .collect()
    })
}

/// Deterministic testable evaluator accepting a custom batch-pricing closure
/// `batch_eval(&[&str]) -> Vec<Option<f64>>` (in Divine Orbs, pre-ratio-anchor).
pub fn evaluate_candidates_with_evaluator<F>(
    candidates: &[CandidateMove],
    pricing: &V3PriceVerdict,
    min_craft_net_div: f64,
    mut batch_eval: F,
) -> Vec<AdvisorMove>
where
    F: FnMut(&[&str]) -> Vec<Option<f64>>,
{
    if pricing.source == V3PriceSource::Unavailable {
        return vec![AdvisorMove {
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
        }];
    }

    let root_unified = if pricing.fair_div.is_finite() && pricing.fair_div > 0.0 {
        pricing.fair_div
    } else {
        0.0
    };
    let scale = compute_ratio_anchor_scale(pricing);

    // 1. Collect & deduplicate all unique synthesized outcome texts across all candidates
    let mut unique_texts: Vec<String> = Vec::new();
    let mut hash_to_idx: HashMap<String, usize> = HashMap::new();
    for cand in candidates {
        for out in &cand.outcomes {
            if let Some(ref txt) = out.synthesized_text {
                let norm = normalize_ctrl_alt_c_for_poe2price(txt);
                let h = hash_item_text(&norm);
                if let std::collections::hash_map::Entry::Vacant(e) = hash_to_idx.entry(h) {
                    let idx = unique_texts.len();
                    e.insert(idx);
                    unique_texts.push(txt.clone());
                }
            }
        }
    }

    // 2. Single parallel batch call for all unique outcomes
    let batch_prices: Vec<Option<f64>> = if unique_texts.is_empty() {
        Vec::new()
    } else {
        let refs: Vec<&str> = unique_texts.iter().map(String::as_str).collect();
        batch_eval(&refs)
    };

    // 3. Evaluate each candidate move with ratio-anchored outcome prices
    let base_hurdle = if min_craft_net_div.is_finite() {
        min_craft_net_div.max(0.05)
    } else {
        0.05
    };

    struct ScoredMove {
        mv: AdvisorMove,
        is_stop: bool,
        passes_guard: bool,
    }

    let mut scored: Vec<ScoredMove> = Vec::with_capacity(candidates.len());

    for cand in candidates {
        let is_stop = cand.move_id == "stop" || cand.badge.eq_ignore_ascii_case("STOP");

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

        for out in &cand.outcomes {
            let p = if out.prob.is_finite() && out.prob > 0.0 {
                out.prob / prob_norm
            } else {
                0.0
            };
            let raw_val = if let Some(fixed) = out.fixed_value_div {
                fixed.max(0.0)
            } else if let Some(ref txt) = out.synthesized_text {
                let norm = normalize_ctrl_alt_c_for_poe2price(txt);
                let h = hash_item_text(&norm);
                let ml_opt = hash_to_idx
                    .get(&h)
                    .and_then(|&idx| batch_prices.get(idx).copied().flatten())
                    .filter(|v| v.is_finite() && *v >= 0.0);
                match ml_opt {
                    Some(ml_v) => (ml_v * scale - out.extra_cost_div).max(0.0),
                    None => (root_unified - out.extra_cost_div).max(0.0),
                }
            } else {
                root_unified
            };
            let val = round_4dp(raw_val);

            gross_ev += p * val;
            let loss = (root_unified - val).max(0.0);
            expected_downside += p * loss;

            let branch_is_hit = if is_stop {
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
                synthesized_text: out.synthesized_text.clone(),
            });
        }

        let cost_div = round_4dp(cand.cost_div.max(0.0));
        let ev_div = if is_stop {
            round_4dp(root_unified)
        } else {
            round_4dp(gross_ev - cost_div)
        };
        let net_div = if is_stop {
            0.0
        } else {
            round_4dp(ev_div - root_unified)
        };
        let expected_downside_div = if is_stop {
            0.0
        } else {
            round_4dp(expected_downside)
        };

        let required_net = if is_stop {
            0.0
        } else if cand.is_zero_risk || expected_downside_div <= 1e-6 {
            base_hurdle
        } else {
            base_hurdle.max(0.10 * expected_downside_div)
        };
        let passes_guard = is_stop || net_div >= required_net - 1e-9;

        let transparent_summary = build_transparent_summary(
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
        );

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
            },
            is_stop,
            passes_guard,
        });
    }

    // 4. Rank: passing positive crafts > STOP (or VENDOR when <0.08d & no passing craft) > rejected crafts
    let mut passing: Vec<AdvisorMove> = Vec::new();
    let mut stop_opt: Option<AdvisorMove> = None;
    let mut rejected: Vec<AdvisorMove> = Vec::new();

    for sm in scored {
        if sm.is_stop {
            stop_opt = Some(sm.mv);
        } else if sm.passes_guard && sm.mv.net_div > 0.0 {
            passing.push(sm.mv);
        } else {
            rejected.push(sm.mv);
        }
    }

    passing.sort_by(|a, b| {
        b.net_div
            .total_cmp(&a.net_div)
            .then_with(|| a.cost_div.total_cmp(&b.cost_div))
    });
    rejected.sort_by(|a, b| {
        b.net_div
            .total_cmp(&a.net_div)
            .then_with(|| a.cost_div.total_cmp(&b.cost_div))
    });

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

    // Promote STOP -> Vendor for Gold when < 0.08d and no positive craft exists
    if passing.is_empty() && root_unified < 0.08 {
        stop_mv.move_id = "vendor".to_string();
        stop_mv.short_name = "Vendor for Gold".to_string();
        stop_mv.action_label = "Vendor for Gold (<0.08d, no +EV craft)".to_string();
        stop_mv.badge = "VENDOR".to_string();
        stop_mv.transparent_summary =
            format!("Vendor for Gold ({:.2}d < 0.08d, no +EV craft)", root_unified);
    }

    let mut ordered = Vec::with_capacity(passing.len() + rejected.len() + 1);
    ordered.extend(passing);
    ordered.push(stop_mv);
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
