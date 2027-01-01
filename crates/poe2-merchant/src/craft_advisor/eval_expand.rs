//! Deep-hop frontier expansion helpers for [`super::compute_policy_continuations`].
//!
//! Collects and deterministically prioritizes Hop-2+ states from the previous frontier layer so
//! unconverted Magic progression states (`magic_augment*` -> 2-mod Magic, whose sell-as-is
//! terminal `est_v0` is tiny until `Regal` or `Orb of Alchemy` runs at the next hop!) are never
//! starved by already-Rare `magic_regal*` states.

#![forbid(unsafe_code)]

use super::{canonical_state_hash, classify_setup_tier};
use crate::craft_advisor::moves::CandidateMove;
use crate::craft_advisor::outcome_pricing::is_buyer_accessible_one_way_conversion;
use crate::history::hash_item_text;
use crate::poe2price::normalize_ctrl_alt_c_for_poe2price;
use std::collections::{HashMap, HashSet};

pub(super) struct ExpandedState {
    pub canon_hash: String,
    pub raw_norm_hash: String,
    pub text: String,
    pub est_v0: f64,
    pub setup_tier: u8,
    pub reach_prob: f64,
    pub m2_cands: Vec<CandidateMove>,
}

pub(super) struct PendingExpand {
    pub canon_hash: String,
    pub raw_norm_hash: String,
    pub text: String,
    pub est_v0: f64,
    pub raw_ml_div: Option<f64>,
    pub setup_tier: u8,
    pub priority_prob: f64,
    pub is_deterministic_setup: bool,
    pub is_magic_augment_child: bool,
    pub magic_aug_parent_prob: f64,
}

pub(super) struct DeepHopContext<'a> {
    pub root_canon_hash: &'a str,
    pub v0_by_canon_hash: &'a HashMap<String, f64>,
    pub raw_ml_by_canon_hash: &'a HashMap<String, f64>,
}

struct DeepCandidatePool {
    items: Vec<PendingExpand>,
    idx_by_hash: HashMap<String, usize>,
    has_magic_aug: bool,
}

fn push_parent_move_candidates(
    parent: &ExpandedState,
    m2: &CandidateMove,
    ctx: &DeepHopContext<'_>,
    queued_hashes: &HashSet<String>,
    pool: &mut DeepCandidatePool,
) {
    if m2.move_id == "stop"
        || m2.move_id.starts_with("mdp_")
        || matches!(
            m2.badge.to_ascii_uppercase().as_str(),
            "STOP" | "FINISH" | "CYCLE" | "MDP"
        )
    {
        return;
    }
    let prob_sum: f64 = m2
        .outcomes
        .iter()
        .map(|o| if o.prob.is_finite() && o.prob > 0.0 { o.prob } else { 0.0 })
        .sum();
    let prob_norm = if prob_sum > 1e-9 { prob_sum } else { 1.0 };
    let move_tier = classify_setup_tier(m2);
    let is_magic_aug = m2.move_id.starts_with("magic_augment");
    let min_prob = if m2.outcomes.len() > 8 { 0.08 } else { 0.02 };
    let parent_v0 = ctx
        .v0_by_canon_hash
        .get(&parent.canon_hash)
        .copied()
        .unwrap_or(parent.est_v0);

    for out in &m2.outcomes {
        if out.fixed_value_div.is_some() {
            continue;
        }
        let p = if out.prob.is_finite() && out.prob > 0.0 {
            out.prob / prob_norm
        } else {
            0.0
        };
        if p < min_prob {
            continue;
        }
        let Some(ref txt) = out.synthesized_text else {
            continue;
        };
        let ch = canonical_state_hash(txt);
        if ch == ctx.root_canon_hash || queued_hashes.contains(&ch) {
            continue;
        }
        let reach = parent.reach_prob * p;
        if let Some(&existing_idx) = pool.idx_by_hash.get(&ch) {
            let ex = &mut pool.items[existing_idx];
            ex.priority_prob += reach;
            if is_magic_aug {
                ex.is_magic_augment_child = true;
                ex.magic_aug_parent_prob = ex.magic_aug_parent_prob.max(parent.reach_prob);
                pool.has_magic_aug = true;
            }
            continue;
        }
        let est_v0 = ctx.v0_by_canon_hash.get(&ch).copied().unwrap_or(parent_v0);
        let raw_norm = normalize_ctrl_alt_c_for_poe2price(txt);
        let raw_norm_hash = hash_item_text(&raw_norm);
        let is_det_setup = m2.outcomes.len() == 1
            && p >= 0.999
            && !is_buyer_accessible_one_way_conversion(m2);
        let raw_ml_div = ctx.raw_ml_by_canon_hash.get(&ch).copied();
        if is_magic_aug {
            pool.has_magic_aug = true;
        }
        pool.idx_by_hash.insert(ch.clone(), pool.items.len());
        pool.items.push(PendingExpand {
            canon_hash: ch,
            raw_norm_hash,
            text: txt.clone(),
            est_v0,
            raw_ml_div,
            setup_tier: move_tier,
            priority_prob: reach,
            is_deterministic_setup: is_det_setup,
            is_magic_augment_child: is_magic_aug,
            magic_aug_parent_prob: if is_magic_aug { parent.reach_prob } else { 0.0 },
        });
    }
}

/// Collect and deterministically prioritize Hop-2+ candidate states from `prev_layer`.
///
/// Returns `(selected_candidates, has_magic_augment_children)` where `queued_hashes` is updated
/// with the selected states' canonical hashes.
pub(super) fn select_deep_hop_candidates(
    prev_layer: &[ExpandedState],
    ctx: &DeepHopContext<'_>,
    queued_hashes: &mut HashSet<String>,
    default_hop_cap: usize,
    rem_states: usize,
) -> (Vec<PendingExpand>, bool) {
    let mut pool = DeepCandidatePool {
        items: Vec::new(),
        idx_by_hash: HashMap::new(),
        has_magic_aug: false,
    };

    for parent in prev_layer {
        for m2 in &parent.m2_cands {
            push_parent_move_candidates(parent, m2, ctx, queued_hashes, &mut pool);
        }
    }

    if pool.items.is_empty() {
        return (Vec::new(), false);
    }

    // Prioritize unconverted `magic_augment*` 2-mod Magic progression states first (grouped by
    // highest-`reach_prob` 1-mod parent so a parent's full Augment outcome set expands together,
    // and sorted by `est_v0 DESC` within each parent so high-value Regal hits get priced first!).
    // On Rare items (`has_magic_aug == false`), sort order is 100% identical to legacy priority.
    pool.items.sort_by(|a, b| {
        b.is_magic_augment_child
            .cmp(&a.is_magic_augment_child)
            .then_with(|| {
                if a.is_magic_augment_child {
                    b.magic_aug_parent_prob
                        .total_cmp(&a.magic_aug_parent_prob)
                        .then_with(|| b.est_v0.total_cmp(&a.est_v0))
                        .then_with(|| b.priority_prob.total_cmp(&a.priority_prob))
                } else {
                    a.setup_tier
                        .cmp(&b.setup_tier)
                        .then_with(|| b.est_v0.total_cmp(&a.est_v0))
                        .then_with(|| b.priority_prob.total_cmp(&a.priority_prob))
                }
            })
            .then_with(|| a.canon_hash.cmp(&b.canon_hash))
    });

    let hop_cap = if pool.has_magic_aug {
        20usize.min(rem_states)
    } else {
        default_hop_cap.min(rem_states)
    };
    let selected: Vec<PendingExpand> = pool
        .items
        .into_iter()
        .take(hop_cap + 2)
        .filter(|t| queued_hashes.insert(t.canon_hash.clone()))
        .collect();
    (selected, pool.has_magic_aug)
}
