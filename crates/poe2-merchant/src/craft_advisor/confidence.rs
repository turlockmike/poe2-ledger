//! EV-weighted outcome confidence estimation for Normal/Magic -> Rare craft moves
//! (`craft_advisor::confidence`).
//!
//! Extracted from `craft_advisor/mod.rs` to enforce Hard Invariant #2 (Anti-Confidence-Laundering):
//! scores BOTH the top-4 probability branches AND the top-3 EV-driving (`prob * value_div`)
//! branches, taking `min(prob_weighted_conf, ev_weighted_conf)` plus a dominance clamp whenever a
//! single hit branch drives `>= 40%` of total EV so a low-confidence jackpot hit can NEVER be
//! masked by high-confidence trash misses.
//!
//! `#![forbid(unsafe_code)]`.

#![forbid(unsafe_code)]

use super::eval::canonical_state_hash;
use super::moves::CandidateMove;
use super::policy_iter::{PolicyChoice, PolicyNode, PolicyTarget, tarjan_scc};
use super::{AdvisorMove, pool_eval};
use crate::local_model::{DEFAULT_BASE_TYPE_KEY, LocalFactorModel, ModelOverridesFile};
use crate::v3_pricer::{V3PriceSource, V3PriceVerdict};
use poe2_craft_solver::{ParsedItem, Poe2Db, parse_poe2_item};
use std::collections::{HashMap, HashSet};

/// Build a concise human-readable diagnostic explaining why a craft recommendation was gated
/// below `min_confidence` (Hard Invariant #2).
pub(super) fn build_low_confidence_reason(
    parsed: &ParsedItem,
    pricing: &V3PriceVerdict,
    confidence_score: u8,
    min_confidence: u8,
    model: Option<&LocalFactorModel>,
) -> String {
    let mut causes: Vec<String> = Vec::new();
    if pricing.source == V3PriceSource::Unavailable {
        if parsed.rarity.eq_ignore_ascii_case("Unique") {
            causes.push("Unique not found in local poe.ninja price book".to_string());
        } else {
            causes.push(format!("no market price data for slot '{}'", parsed.slot_key));
        }
    }
    if let Some(m) = model {
        if let Some(age_h) = m.model_age_hours()
            && age_h > 24.0
        {
            causes.push(format!("stale local model ({age_h:.0}h old > 24h)"));
        }
        if let Some(slot) = m.slots.get(&parsed.slot_key) {
            let gbdt_n = slot
                .gbdt
                .as_ref()
                .filter(|g| g.train_samples >= crate::gbdt::GBDT_MIN_SAMPLES && !g.trees.is_empty())
                .map_or(0, |g| g.train_samples);
            let slot_n = slot
                .base_ex_by_type
                .get(DEFAULT_BASE_TYPE_KEY)
                .map_or(0, |s| s.samples as usize)
                .max(gbdt_n);
            if gbdt_n == 0 {
                causes.push(format!(
                    "sparse slot '{}' ({slot_n} samples, no GBDT)",
                    parsed.slot_key
                ));
            } else if slot.rolling_abs_log_err > 0.90 {
                causes.push(format!(
                    "high slot variance on '{}' (MAE_log {:.2})",
                    parsed.slot_key, slot.rolling_abs_log_err
                ));
            }
        } else if pricing.source != V3PriceSource::Unavailable {
            causes.push(format!(
                "unmodeled slot '{}' (peer fallback)",
                parsed.slot_key
            ));
        }
    }
    if let Some(ref ml) = pricing.ml_estimate
        && !ml.unseen_mods.is_empty()
    {
        let preview: Vec<&str> = ml.unseen_mods.iter().take(3).map(String::as_str).collect();
        let suffix = if ml.unseen_mods.len() > 3 { ", …" } else { "" };
        causes.push(format!(
            "{} unseen mod(s): {}{}",
            ml.unseen_mods.len(),
            preview.join(", "),
            suffix
        ));
    }
    if let Some(ref lc) = pricing.live_comps
        && lc.stale
    {
        causes.push("live comps stale (rate-limited)".to_string());
    }
    if causes.is_empty() {
        causes.push(format!(
            "insufficient market coverage for '{}'",
            parsed.slot_key
        ));
    }
    format!(
        "Confidence {confidence_score}% < {min_confidence}% threshold ({})",
        causes.join("; ")
    )
}

/// Collect terminal `LocalFactorModel` confidences aligned 1:1 with the transitions emitted by
/// `eval::build_policy_action` for candidate move `cand`.
pub(super) fn collect_policy_action_term_confs(
    cand: &CandidateMove,
    conf_by_canon_hash: &HashMap<String, u8>,
) -> Vec<Option<u8>> {
    let mut out_confs = Vec::with_capacity(cand.outcomes.len());
    for out in &cand.outcomes {
        if !out.prob.is_finite() || out.prob <= 0.0 {
            continue;
        }
        let conf = if out.fixed_value_div.is_some() {
            None
        } else {
            out.synthesized_text
                .as_deref()
                .and_then(|t| conf_by_canon_hash.get(&canonical_state_hash(t)).copied())
        };
        out_confs.push(conf);
    }
    out_confs
}

/// Aggregate EV-weighted and probability-weighted confidences over a set of `(prob, val_div, conf)`
/// transitions, taking `min(prob_weighted_conf, ev_weighted_conf)` plus a dominance clamp
/// (`<= top_ev_conf + 5`) whenever a single transition drives `>= 40%` of total EV.
fn aggregate_transition_confidences(
    samples: impl IntoIterator<Item = (f64, f64, Option<u8>)>,
) -> Option<u8> {
    let mut total_ev_all = 0.0_f64;
    let mut prob_w_sum = 0.0_f64;
    let mut prob_conf_sum = 0.0_f64;
    let mut ev_w_sum = 0.0_f64;
    let mut ev_conf_sum = 0.0_f64;
    let mut top_ev_contrib = -1.0_f64;
    let mut top_ev_conf: Option<u8> = None;

    for (p, v, c_opt) in samples {
        if !p.is_finite() || p <= 0.0 {
            continue;
        }
        let val = if v.is_finite() && v > 0.0 { v } else { 0.0 };
        let ev = p * val;
        total_ev_all += ev;
        if let Some(c) = c_opt {
            let clamped = c.min(95);
            let cf = f64::from(clamped);
            prob_w_sum += p;
            prob_conf_sum += p * cf;
            if ev > 0.0 {
                ev_w_sum += ev;
                ev_conf_sum += ev * cf;
                if ev > top_ev_contrib {
                    top_ev_contrib = ev;
                    top_ev_conf = Some(clamped);
                }
            }
        }
    }

    if prob_w_sum <= 1e-9 {
        return None;
    }
    let prob_weighted = prob_conf_sum / prob_w_sum;
    let mut out_conf = if ev_w_sum > 1e-12 {
        prob_weighted.min(ev_conf_sum / ev_w_sum)
    } else {
        prob_weighted
    };
    let ev_denom = total_ev_all.max(ev_w_sum);
    if let Some(top_c) = top_ev_conf
        && ev_denom > 1e-12
        && top_ev_contrib >= 0.40 * ev_denom
    {
        out_conf = out_conf.min(f64::from(top_c) + 5.0);
    }
    Some(out_conf.round().clamp(0.0, 95.0) as u8)
}

/// Propagate EV-weighted terminal `LocalFactorModel` confidences backwards along the converged
/// Bellman optimal policy `policy` over `nodes` in reverse Tarjan SCC order.
///
/// - Terminal `STOP` nodes (`policy[s] == None`) propagate `node_v0_confs[s]`.
/// - Non-terminal nodes choosing `m*` propagate `aggregate_transition_confidences` over their
///   outgoing non-self-loop transitions (`Terminal` leaves + already-evaluated downstream `Node`s).
/// - Cyclic SCCs (`k >= 2`) propagate the EV-weighted confidence of all transitions exiting the
///   SCC so internal recovery loops never launder low-confidence terminal hits.
pub fn propagate_policy_confidences(
    nodes: &[PolicyNode],
    policy: &[PolicyChoice],
    values: &[f64],
    node_v0_confs: &[Option<u8>],
    action_term_confs: &[Vec<Vec<Option<u8>>>],
) -> Vec<Option<u8>> {
    let n = nodes.len();
    let mut node_conf: Vec<Option<u8>> = vec![None; n];
    if n == 0 {
        return node_conf;
    }

    let mut adj = vec![Vec::new(); n];
    for s in 0..n {
        let Some(a_idx) = policy.get(s).copied().flatten() else {
            continue;
        };
        let Some(act) = nodes[s].actions.get(a_idx) else {
            continue;
        };
        for tr in &act.transitions {
            if tr.prob > 1e-12
                && let PolicyTarget::Node(t) = tr.target
                && t < n
                && !adj[s].contains(&t)
            {
                adj[s].push(t);
            }
        }
    }

    for scc in tarjan_scc(&adj) {
        if scc.len() == 1 {
            let s = scc[0];
            let Some(a_idx) = policy.get(s).copied().flatten() else {
                node_conf[s] = node_v0_confs.get(s).copied().flatten();
                continue;
            };
            let Some(act) = nodes[s].actions.get(a_idx) else {
                node_conf[s] = node_v0_confs.get(s).copied().flatten();
                continue;
            };
            let term_confs = action_term_confs
                .get(s)
                .and_then(|acts| acts.get(a_idx))
                .map(Vec::as_slice)
                .unwrap_or(&[]);
            let exits = act.transitions.iter().enumerate().filter_map(|(j, tr)| {
                match tr.target {
                    PolicyTarget::Node(t) if t == s => None,
                    PolicyTarget::Node(t) if t < n => {
                        let v = (values.get(t).copied().unwrap_or(0.0) - tr.extra_cost_div.max(0.0))
                            .max(0.0);
                        Some((tr.prob, v, node_conf[t]))
                    }
                    PolicyTarget::Node(_) => None,
                    PolicyTarget::Terminal(v_term) => {
                        let c = term_confs.get(j).copied().flatten();
                        Some((tr.prob, v_term.max(0.0), c))
                    }
                }
            });
            node_conf[s] = aggregate_transition_confidences(exits)
                .or_else(|| node_v0_confs.get(s).copied().flatten());
        } else {
            let scc_set: HashSet<usize> = scc.iter().copied().collect();
            let mut exits: Vec<(f64, f64, Option<u8>)> = Vec::new();
            for &u in &scc {
                let Some(a_idx) = policy.get(u).copied().flatten() else {
                    continue;
                };
                let Some(act) = nodes[u].actions.get(a_idx) else {
                    continue;
                };
                let term_confs = action_term_confs
                    .get(u)
                    .and_then(|acts| acts.get(a_idx))
                    .map(Vec::as_slice)
                    .unwrap_or(&[]);
                for (j, tr) in act.transitions.iter().enumerate() {
                    match tr.target {
                        PolicyTarget::Node(t) if scc_set.contains(&t) => {}
                        PolicyTarget::Node(t) if t < n => {
                            let v = (values.get(t).copied().unwrap_or(0.0)
                                - tr.extra_cost_div.max(0.0))
                            .max(0.0);
                            exits.push((tr.prob, v, node_conf[t]));
                        }
                        PolicyTarget::Node(_) => {}
                        PolicyTarget::Terminal(v_term) => {
                            let c = term_confs.get(j).copied().flatten();
                            exits.push((tr.prob, v_term.max(0.0), c));
                        }
                    }
                }
            }
            let scc_conf = aggregate_transition_confidences(exits);
            for &u in &scc {
                node_conf[u] = scc_conf.or_else(|| node_v0_confs.get(u).copied().flatten());
            }
        }
    }

    node_conf
}

/// Synthesize a minimal representative 4-mod Rare item on `parsed`'s exact base, ilvl, sockets,
/// and implicits strictly from authoritative `poe2db_1_0.json` core pools (top 2 prefixes + top 2
/// suffixes by roll weight at `<= ilvl`), zero hardcoding, to measure the slot's Rare
/// `LocalFactorModel` confidence when a craft move has no concrete synthesized outcome texts.
fn synthesize_representative_rare_for_slot(
    parsed: &ParsedItem,
    pdb: &Poe2Db,
) -> Option<(String, ParsedItem)> {
    let slot_db = pdb.slot_db(&parsed.slot_key)?;
    let ilvl = parsed.ilvl.max(1);
    let mut term = parsed.clone();
    term.rarity = "Rare".to_string();
    term.mods.clear();

    for (side_str, fams) in [("prefix", &slot_db.prefix), ("suffix", &slot_db.suffix)] {
        let mut best_per_fam: Vec<(u32, &str, &poe2_craft_solver::ModTier)> = Vec::new();
        for mf in fams {
            if let Some(t) = mf
                .tiers
                .iter()
                .filter(|t| t.ilvl <= ilvl)
                .max_by(|a, b| a.weight.cmp(&b.weight).then_with(|| a.ilvl.cmp(&b.ilvl)))
            {
                best_per_fam.push((t.weight, mf.family.as_str(), t));
            }
        }
        best_per_fam.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(b.1)));
        for (_, fam_name, t) in best_per_fam.into_iter().take(2) {
            let text = pool_eval::render_poe2db_midroll_text(&t.text);
            if !text.is_empty() {
                term.mods.push(poe2_craft_solver::ParsedMod {
                    side: side_str.to_string(),
                    text,
                    name: t.name.clone(),
                    family: fam_name.to_string(),
                    tier: t.tier_rank(),
                    ilvl: t.ilvl,
                    ..Default::default()
                });
            }
        }
    }

    let mut lines: Vec<String> = Vec::with_capacity(term.mods.len() + term.implicits.len() + 10);
    lines.push("Rarity: Rare".to_string());
    lines.push(term.base_type.clone());
    lines.push("--------".to_string());
    if term.quality > 0 {
        lines.push(format!("Quality: +{}% (augmented)", term.quality));
    }
    if term.energy_shield > 0 {
        lines.push(format!("Energy Shield: {}", term.energy_shield));
    }
    if term.evasion > 0 {
        lines.push(format!("Evasion Rating: {}", term.evasion));
    }
    if term.armour > 0 {
        lines.push(format!("Armour: {}", term.armour));
    }
    lines.push("--------".to_string());
    lines.push(format!("Item Level: {}", term.ilvl));
    if !term.implicits.is_empty() {
        lines.push("--------".to_string());
        for imp in &term.implicits {
            lines.push(imp.clone());
        }
    }
    if !term.mods.is_empty() {
        lines.push("--------".to_string());
        for m in &term.mods {
            lines.push(m.text.clone());
        }
    }
    Some((lines.join("\n"), term))
}

fn score_branch_confidence(
    raw_txt: &str,
    pdb: &Poe2Db,
    model: &LocalFactorModel,
    overrides: &ModelOverridesFile,
    ex_per_div: f64,
) -> Option<u32> {
    if raw_txt.contains("Rarity: Normal") {
        return None;
    }
    if raw_txt.contains("Rarity: Magic") {
        let magic_conf = parse_poe2_item(raw_txt, pdb).ok().map(|p_mag| {
            model
                .predict_item_local_fast(
                    overrides,
                    &p_mag.slot_key,
                    &p_mag.base_type,
                    raw_txt,
                    &p_mag,
                    ex_per_div,
                )
                .confidence
                .min(95)
        });
        let rare_txt = raw_txt.replacen("Rarity: Magic", "Rarity: Rare", 1);
        let rare_conf = parse_poe2_item(&rare_txt, pdb).ok().map(|p_rare| {
            model
                .predict_item_local_fast(
                    overrides,
                    &p_rare.slot_key,
                    &p_rare.base_type,
                    &rare_txt,
                    &p_rare,
                    ex_per_div,
                )
                .confidence
                .min(95)
        });
        match (magic_conf, rare_conf) {
            (Some(mc), Some(rc)) => Some(mc.min(rc)),
            (Some(mc), None) => Some(mc),
            (None, Some(rc)) => Some(rc),
            (None, None) => None,
        }
    } else {
        parse_poe2_item(raw_txt, pdb).ok().map(|p_out| {
            model
                .predict_item_local_fast(
                    overrides,
                    &p_out.slot_key,
                    &p_out.base_type,
                    raw_txt,
                    &p_out,
                    ex_per_div,
                )
                .confidence
                .min(95)
        })
    }
}

/// Measure the real calibrated Rare outcome confidence (`0..=95`) for a Normal/Magic -> Rare craft
/// move via `LocalFactorModel::predict_item_local_fast`, preventing high-confidence Normal base
/// floor lookups (`normal_base_prices.json`) or high-probability trash misses from laundering
/// sparse/unverified hit outcomes (Hard Invariant #2).
pub fn estimate_rare_outcome_confidence(
    parsed: &ParsedItem,
    verdict: &AdvisorMove,
    pdb: &Poe2Db,
    model: &LocalFactorModel,
    overrides: &ModelOverridesFile,
    ex_per_div: f64,
) -> u8 {
    // 1. Exact MDP moves already evaluated their synthesized target Rare item(s) directly.
    if let Some(conf) = verdict.outcome_confidence {
        return conf.min(95);
    }

    // 2. Collect all valid non-Normal synthesized branches with `(prob, ev_contrib, text, cont_conf)`.
    let branches: Vec<(f64, f64, &str, Option<u8>)> = verdict
        .outcomes
        .iter()
        .filter_map(|o| {
            let txt = o.synthesized_text.as_deref()?;
            if txt.contains("Rarity: Normal") || !o.prob.is_finite() || o.prob <= 0.0 {
                return None;
            }
            let val = if o.value_div.is_finite() && o.value_div > 0.0 {
                o.value_div
            } else {
                0.0
            };
            Some((o.prob, o.prob * val, txt, o.continuation_confidence))
        })
        .collect();

    if !branches.is_empty() {
        let total_move_ev: f64 = branches.iter().map(|b| b.1).sum();

        // Select BOTH top-4 by raw probability AND top-3 by EV contribution (`prob * value_div`),
        // deduplicated by item text, so low-prob high-EV hits are ALWAYS scored alongside misses.
        let mut by_prob: Vec<usize> = (0..branches.len()).collect();
        by_prob.sort_by(|&a, &b| branches[b].0.total_cmp(&branches[a].0));

        let mut by_ev: Vec<usize> = (0..branches.len()).collect();
        by_ev.sort_by(|&a, &b| {
            branches[b]
                .1
                .total_cmp(&branches[a].1)
                .then_with(|| branches[b].0.total_cmp(&branches[a].0))
        });

        let mut selected: Vec<(f64, f64, &str, Option<u8>)> = Vec::with_capacity(7);
        let mut seen_texts: HashSet<&str> = HashSet::with_capacity(7);
        for idx in by_prob.into_iter().take(4).chain(by_ev.into_iter().take(3)) {
            let (p, ev, txt, cont_conf) = branches[idx];
            if seen_texts.insert(txt) {
                selected.push((p, ev, txt, cont_conf));
            }
        }

        let mut prob_w_sum = 0.0_f64;
        let mut prob_conf_sum = 0.0_f64;
        let mut ev_w_sum = 0.0_f64;
        let mut ev_conf_sum = 0.0_f64;
        let mut top_ev_contrib = -1.0_f64;
        let mut top_ev_branch_conf: Option<u32> = None;

        for (p, ev, raw_txt, cont_conf) in selected {
            let step1_conf = score_branch_confidence(raw_txt, pdb, model, overrides, ex_per_div);
            let branch_conf = match (step1_conf, cont_conf) {
                (Some(sc), Some(cc)) => Some(sc.min(u32::from(cc.min(95)))),
                (Some(sc), None) => Some(sc),
                (None, Some(cc)) => Some(u32::from(cc.min(95))),
                (None, None) => None,
            };
            if let Some(bc) = branch_conf {
                let bc_f = f64::from(bc);
                prob_w_sum += p;
                prob_conf_sum += p * bc_f;
                if ev > 0.0 {
                    ev_w_sum += ev;
                    ev_conf_sum += ev * bc_f;
                    if ev > top_ev_contrib {
                        top_ev_contrib = ev;
                        top_ev_branch_conf = Some(bc);
                    }
                }
            }
        }

        if prob_w_sum > 1e-9 {
            let prob_weighted_conf = prob_conf_sum / prob_w_sum;
            let mut out_conf = if ev_w_sum > 1e-12 {
                prob_weighted_conf.min(ev_conf_sum / ev_w_sum)
            } else {
                prob_weighted_conf
            };
            let ev_denom = total_move_ev.max(ev_w_sum);
            if let Some(top_bc) = top_ev_branch_conf
                && ev_denom > 1e-12
                && top_ev_contrib >= 0.40 * ev_denom
            {
                out_conf = out_conf.min(f64::from(top_bc) + 5.0);
            }
            return out_conf.round().clamp(0.0, 95.0) as u8;
        }
    }

    // 3. Fallback: synthesize a representative 4-mod Rare on this exact base from `poe2db_1_0.json`
    //    and score it through `LocalFactorModel`.
    if let Some((rare_txt, rare_parsed)) = synthesize_representative_rare_for_slot(parsed, pdb) {
        let pred = model.predict_item_local_fast(
            overrides,
            &rare_parsed.slot_key,
            &rare_parsed.base_type,
            &rare_txt,
            &rare_parsed,
            ex_per_div,
        );
        return pred.confidence.min(95) as u8;
    }

    0
}
