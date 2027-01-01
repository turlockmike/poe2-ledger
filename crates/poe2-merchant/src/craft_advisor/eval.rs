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
    CandidateMove, CandidateOutcome, MoveGenMode, OutcomeAlgebra, generate_candidate_moves_with_mode,
};
use crate::craft_advisor::policy_iter::{
    CycleSummary, MAX_POLICY_STATES, PolicyAction, PolicyNode, PolicyTarget, PolicyTransition,
    evaluate_root_action_with_cycle, extract_policy_chain, run_policy_iteration,
};
use crate::craft_advisor::{AdvisorMove, OutcomeDetail};
use crate::history::hash_item_text;
use crate::local_model::{
    LocalFactorModel, ModelOverridesFile, load_local_factor_model_cached_arc,
    load_model_overrides_cached_arc,
};
use crate::poe2price::{
    normalize_ctrl_alt_c_for_poe2price, project_unfinished_defences_for_poe2price,
    projected_defences_preserving_non_iron_runes,
};
use crate::v3_pricer::{V3PriceSource, V3PriceVerdict};
use poe2_craft_solver::{
    Poe2Db, SolverPrices, is_attack_weapon_slot, parse_poe2_item, state_from_parsed,
};
use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::Path;

struct ScopedHashCacheState {
    depth: usize,
    canon: HashMap<String, String>,
    norm: HashMap<String, String>,
}

thread_local! {
    static SCOPED_HASH_CACHE: RefCell<ScopedHashCacheState> = RefCell::new(ScopedHashCacheState {
        depth: 0,
        canon: HashMap::new(),
        norm: HashMap::new(),
    });
}

/// RAII guard enabling thread-local per-solve memoization of [`canonical_state_hash`] and
/// normalized-text hashes across `prune_dominated_candidates`, `collect_unique_outcome_texts`,
/// `compute_policy_continuations`, `build_policy_action`, and `score_candidates_with_policy_and_cycles`.
/// Clears automatically on `Drop` so memory never grows unbounded across solves.
pub(crate) struct ScopedHashCacheGuard;

pub(crate) fn enter_scoped_hash_cache() -> ScopedHashCacheGuard {
    SCOPED_HASH_CACHE.with(|cell| {
        let mut st = cell.borrow_mut();
        st.depth += 1;
    });
    ScopedHashCacheGuard
}

impl Drop for ScopedHashCacheGuard {
    fn drop(&mut self) {
        SCOPED_HASH_CACHE.with(|cell| {
            let mut st = cell.borrow_mut();
            st.depth = st.depth.saturating_sub(1);
            if st.depth == 0 {
                st.canon.clear();
                st.norm.clear();
            }
        });
    }
}

fn normalized_text_hash_cached(item_text: &str) -> String {
    let hit = SCOPED_HASH_CACHE.with(|cell| {
        let st = cell.borrow();
        if st.depth > 0 {
            st.norm.get(item_text).cloned()
        } else {
            None
        }
    });
    if let Some(h) = hit {
        return h;
    }
    let norm = normalize_ctrl_alt_c_for_poe2price(item_text);
    let h = hash_item_text(&norm);
    SCOPED_HASH_CACHE.with(|cell| {
        let mut st = cell.borrow_mut();
        if st.depth > 0 && st.norm.len() < 4096 {
            st.norm.insert(item_text.to_string(), h.clone());
        }
    });
    h
}

/// Maximum unique synthesized outcome texts priced per Craft Advisor solve (prioritized by
/// candidate move order). Native local-model scoring runs in `<0.05ms`/item, so 96 outcomes
/// covers all legal moves cleanly in `<3ms` without silently dropping Exalt/Forgemark/Chaos/Fracture.
pub const MAX_ADVISOR_UNIQUE_OUTCOMES: usize = 96;

/// Default Bellman lookahead depth (`4` = iterative multi-hop induced-graph expansion covering
/// 2-, 3-, and 4-step chains including locally-negative intermediate setup moves AND multi-node
/// cyclic loops solved analytically by Howard Policy Iteration + Tarjan SCCs).
pub const DEFAULT_BELLMAN_DEPTH: u8 = 4;

/// Maximum distinct Depth-1 branch states `s'` expanded on Hop 1.
const MAX_DEPTH1_STATES: usize = 20;

/// Maximum distinct Depth-2 outcome texts priced on Hop 1.
const MAX_DEPTH1_OUTCOMES: usize = 148;

/// Maximum distinct deeper frontier states expanded per additional hop (`hop >= 2`), keeping
/// warm solve latency strictly `< 100ms` while staying 100% bit-exact deterministic.
const MAX_DEEP_STATES_PER_HOP: usize = 8;

/// Maximum newly priced outcome texts per deeper hop (`hop >= 2`).
const MAX_DEEP_OUTCOMES_PER_HOP: usize = 72;

/// Maximum total distinct non-root branch states expanded across all hops (`<= MAX_POLICY_STATES - 1`).
pub const MAX_CONTINUATION_STATES: usize = 40;

/// Maximum total distinct continuation outcome texts priced across all lookahead hops.
pub const MAX_CONTINUATION_OUTCOMES: usize = 264;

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

/// Optimal continuation `V*(s')` discovered for a Depth-1 branch state `s'`.
#[derive(Clone, Debug, PartialEq)]
pub struct BranchContinuation {
    /// Post-cost continuation expected value `V*(s')` in root-anchored Divines.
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
    /// Expected net gain `V*(s') - V_0(s')` (Divines).
    pub best_net_div: f64,
    /// Ordered optimal follow-up action chain (`short_name`s) starting at `s'` (length `>= 2`
    /// when `s'` continues through a 3+ step chain under `pi*`).
    pub chain_steps: Vec<String>,
}

/// Exact fixed-point evaluation for one root move `m` evaluated under policy `pi_m`
/// (`pi_m(s0) = m`, `pi_m(s) = pi*(s)` for `s > 0`), including any auto-detected SCC cycle back
/// to `s0`.
#[derive(Clone, Debug)]
pub struct RootMovePolicyEval {
    /// Exact fixed-point expected wealth `V^{pi_m}(s0)` in root-anchored Divines.
    pub v_root_div: f64,
    /// Exact state values `V^{pi_m}(s)` keyed by [`canonical_state_hash`] for continuation nodes
    /// (and root `s0` when `m` has an absorbing 1-node self-loop).
    pub state_values: HashMap<String, f64>,
    /// Auto-detected cycle explanation when `s0` participates in a profitable absorbing SCC cycle.
    pub cycle: Option<CycleSummary>,
}

/// Complete output of induced-graph Howard Policy Iteration + Tarjan SCC exact cycle solving
/// ([`compute_policy_continuations`]).
#[derive(Clone, Debug, Default)]
pub struct PolicyContinuations {
    /// Optimal non-STOP continuations `V*(s')` keyed by canonical (and normalized) state hash.
    pub continuations: HashMap<String, BranchContinuation>,
    /// Per-root-move (`move_id`) exact fixed-point values and SCC cycle explanations.
    pub root_move_evals: HashMap<String, RootMovePolicyEval>,
    /// Canonical hash of the root item `s0` (used to detect direct 1-node self-loops).
    pub root_canon_hash: String,
    /// Converged optimal root value `V*(s0)` in root-anchored Divines.
    pub root_v_star: f64,
    /// Number of Howard Policy Iteration iterations executed.
    pub iterations: usize,
    /// True if Howard Policy Iteration converged to a fixed point.
    pub converged: bool,
    /// Deepest lookahead depth actually reached (`1` = root only, `2..=depth` = multi-hop graph).
    pub search_depth_reached: u8,
    /// Total induced MDP states (`1` root + expanded unique continuation states) in the policy graph.
    pub policy_states_explored: usize,
}

/// Canonical order-insensitive state hash for PoE2 item texts used for induced MDP node identity
/// and cycle detection (`s0 -> s_miss -> s0`).
///
/// Strips `Ctrl+Alt+C` headers/roll ranges, ignores `Note:` lines and trailing whitespace, and
/// sorts explicit modifier lines lexicographically so removing a modifier and re-adding it at the
/// end of the explicit block still hashes identically to the original state.
pub fn canonical_state_hash(item_text: &str) -> String {
    let hit = SCOPED_HASH_CACHE.with(|cell| {
        let st = cell.borrow();
        if st.depth > 0 {
            st.canon.get(item_text).cloned()
        } else {
            None
        }
    });
    if let Some(h) = hit {
        return h;
    }
    let norm = normalize_ctrl_alt_c_for_poe2price(item_text);
    let mut sections: Vec<Vec<&str>> = Vec::with_capacity(8);
    let mut cur: Vec<&str> = Vec::with_capacity(8);
    for raw in norm.lines() {
        let t = raw.trim();
        if t.starts_with("--------") {
            sections.push(cur);
            cur = Vec::with_capacity(8);
        } else if !t.is_empty()
            && !(t.len() >= 5 && t.as_bytes()[..5].eq_ignore_ascii_case(b"note:"))
        {
            cur.push(t);
        }
    }
    if !cur.is_empty() {
        sections.push(cur);
    }

    let ilvl_idx = sections
        .iter()
        .position(|sec| sec.iter().any(|l| l.starts_with("Item Level:")));

    let mut buf = String::with_capacity(norm.len() + 16);
    let mut first_section = true;
    for (sec_idx, mut sec) in sections.into_iter().enumerate() {
        if sec.is_empty() {
            continue;
        }
        if !first_section {
            buf.push_str("\n--------\n");
        }
        first_section = false;
        let is_post_ilvl = ilvl_idx.is_some_and(|i| sec_idx > i);
        let is_explicit_block = is_post_ilvl
            && !is_canon_rune_section(&sec)
            && !is_canon_implicit_or_enchant_section(&sec)
            && !is_canon_footer_section(&sec);
        if is_explicit_block {
            sec.sort_unstable();
            for (i, line) in sec.iter().enumerate() {
                if i > 0 {
                    buf.push('\n');
                }
                buf.push_str(line);
            }
        } else {
            for (i, line) in sec.iter().enumerate() {
                if i > 0 {
                    buf.push('\n');
                }
                buf.push_str(line.strip_suffix(" (augmented)").unwrap_or(line));
            }
        }
    }
    let h = hash_item_text(&buf);
    SCOPED_HASH_CACHE.with(|cell| {
        let mut st = cell.borrow_mut();
        if st.depth > 0 && st.canon.len() < 4096 {
            st.canon.insert(item_text.to_string(), h.clone());
        }
    });
    h
}

#[inline]
fn contains_ascii_ci(haystack: &str, needle_lower: &[u8]) -> bool {
    let hb = haystack.as_bytes();
    let nl = needle_lower.len();
    if nl == 0 || hb.len() < nl {
        return false;
    }
    hb.windows(nl).any(|w| w.eq_ignore_ascii_case(needle_lower))
}

#[inline]
fn starts_with_ascii_ci(s: &str, prefix_lower: &[u8]) -> bool {
    let sb = s.as_bytes();
    sb.len() >= prefix_lower.len() && sb[..prefix_lower.len()].eq_ignore_ascii_case(prefix_lower)
}

fn is_canon_rune_section(lines: &[&str]) -> bool {
    !lines.is_empty()
        && lines
            .iter()
            .all(|l| contains_ascii_ci(l, b"(rune)") || contains_ascii_ci(l, b"bonded:"))
}

fn is_canon_implicit_or_enchant_section(lines: &[&str]) -> bool {
    !lines.is_empty()
        && lines.iter().all(|l| {
            contains_ascii_ci(l, b"(implicit)")
                || contains_ascii_ci(l, b"(enchant)")
                || starts_with_ascii_ci(l, b"grants skill: level ")
                || l.eq_ignore_ascii_case("grants skill: raise shield")
                || l.eq_ignore_ascii_case("grants skill: parry")
        })
}

fn is_canon_footer_section(lines: &[&str]) -> bool {
    !lines.is_empty()
        && lines.iter().all(|l| {
            l.eq_ignore_ascii_case("fractured item")
                || l.eq_ignore_ascii_case("corrupted")
                || l.eq_ignore_ascii_case("mirrored")
                || l.eq_ignore_ascii_case("sanctified")
                || l.eq_ignore_ascii_case("unidentified")
                || l.eq_ignore_ascii_case("desecrated")
        })
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
enum AlgebraSig {
    None,
    RemoveModFactor(i64),
    RelativeToAnchor(usize, i64, i64),
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
struct OutcomeSigKey {
    canon_text_hash: Option<String>,
    fixed_val_4dp: Option<i64>,
    extra_cost_4dp: i64,
    algebra: AlgebraSig,
}

type OutcomeDistSig = Vec<(OutcomeSigKey, i64)>;

fn outcome_dist_signature(cand: &CandidateMove) -> Option<OutcomeDistSig> {
    if cand.outcomes.is_empty() {
        return None;
    }
    let prob_sum: f64 = cand
        .outcomes
        .iter()
        .map(|o| if o.prob.is_finite() && o.prob > 0.0 { o.prob } else { 0.0 })
        .sum();
    if prob_sum <= 1e-9 {
        return None;
    }
    let mut agg: BTreeMap<OutcomeSigKey, f64> = BTreeMap::new();
    for out in &cand.outcomes {
        let p = if out.prob.is_finite() && out.prob > 0.0 {
            out.prob / prob_sum
        } else {
            0.0
        };
        if p <= 0.0 {
            continue;
        }
        let algebra = match out.algebra {
            None => AlgebraSig::None,
            Some(OutcomeAlgebra::RemoveModFactor { removed_factor }) => {
                AlgebraSig::RemoveModFactor((removed_factor * 10_000.0).round() as i64)
            }
            Some(OutcomeAlgebra::RelativeToAnchor {
                anchor_outcome_idx,
                anchor_removed_factor,
                this_removed_factor,
            }) => AlgebraSig::RelativeToAnchor(
                anchor_outcome_idx,
                (anchor_removed_factor * 10_000.0).round() as i64,
                (this_removed_factor * 10_000.0).round() as i64,
            ),
        };
        let key = OutcomeSigKey {
            canon_text_hash: out.synthesized_text.as_deref().map(canonical_state_hash),
            fixed_val_4dp: out.fixed_value_div.map(|v| (v * 10_000.0).round() as i64),
            extra_cost_4dp: (out.extra_cost_div * 10_000.0).round() as i64,
            algebra,
        };
        *agg.entry(key).or_insert(0.0) += p;
    }
    let sig: OutcomeDistSig = agg
        .into_iter()
        .map(|(k, p)| (k, (p * 10_000.0).round() as i64))
        .filter(|(_, p4)| *p4 > 0)
        .collect();
    if sig.is_empty() { None } else { Some(sig) }
}

/// Pure, zero-hardcode Pareto action-dominance pruner run before Stage C outcome collection.
///
/// Drops any prunable move `B` (excluding `STOP`, `FINISH`, `UNVEIL`, and `Void Flux`) whenever
/// another move `A` produces the **exact same normalized outcome distribution** (identical
/// `(canonical_state_hash, fixed_value, extra_cost, algebra, rounded_prob)` multiset), has
/// strictly lower currency cost (`A.cost_div < B.cost_div - 1e-6`), and is no riskier
/// (`A.is_zero_risk >= B.is_zero_risk`). Never drops a move with distinct outcomes or lower cost.
pub fn prune_dominated_candidates(candidates: Vec<CandidateMove>) -> Vec<CandidateMove> {
    let n = candidates.len();
    if n <= 1 {
        return candidates;
    }

    let mut sigs: Vec<Option<OutcomeDistSig>> = Vec::with_capacity(n);
    for cand in &candidates {
        let exempt = cand.move_id == "stop"
            || cand.badge.eq_ignore_ascii_case("STOP")
            || cand.badge.eq_ignore_ascii_case("FINISH")
            || cand.badge.eq_ignore_ascii_case("MDP")
            || cand.move_id.starts_with("mdp_")
            || cand.move_id == "unveil_required"
            || cand.move_id == "unveil_echoes"
            || cand.badge.eq_ignore_ascii_case("UNVEIL")
            || is_buyer_accessible_one_way_conversion(cand);
        if exempt {
            sigs.push(None);
        } else {
            sigs.push(outcome_dist_signature(cand));
        }
    }

    let mut dominated = vec![false; n];
    for j in 0..n {
        let Some(ref sig_j) = sigs[j] else {
            continue;
        };
        let cost_j = candidates[j].cost_div;
        let zr_j = candidates[j].is_zero_risk;
        for i in 0..n {
            if i == j {
                continue;
            }
            let Some(ref sig_i) = sigs[i] else {
                continue;
            };
            if sig_i == sig_j
                && candidates[i].cost_div < cost_j - 1e-6
                && (!zr_j || candidates[i].is_zero_risk)
            {
                dominated[j] = true;
                break;
            }
        }
    }

    candidates
        .into_iter()
        .enumerate()
        .filter_map(|(idx, cand)| (!dominated[idx]).then_some(cand))
        .collect()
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
                let h = normalized_text_hash_cached(txt);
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
/// Regular single-element `Void Flux` (`move_id == "void_flux"`) is a cheap, one-way currency that
/// any buyer can apply themselves post-purchase; applying it speculatively pre-sale destroys
/// optionality for CI and Elemental-Res buyers, so `eval.rs` enforces `net_div <= 0.0`.
///
/// By contrast, `void_flux_hybrid` (upgrading a Desecrated hybrid `<Ele> and Chaos Resistances`
/// suffix into pure same-tier Chaos Res for Trade2 `>= 24% Chaos Res` buyer visibility) and
/// reversible elemental swaps (`blazing_flux` / `chilling_flux` / `crackling_flux`) are NOT
/// capped and are evaluated honestly by real model EV.
fn is_buyer_accessible_one_way_conversion(cand: &CandidateMove) -> bool {
    cand.move_id == "void_flux"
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

/// Score synthesized Stage C / Depth-2 outcome texts purely with an already-loaded
/// [`LocalFactorModel`] + [`ModelOverridesFile`] using fast scalar inference (`predict_item_local_scalar`,
/// skipping counterfactual LOO `mod_factors` allocations while staying bit-exact on `price_div`),
/// projecting unfinished `Q0`/empty-socket defences apples-to-apples with Stage A.
pub fn price_outcome_texts_with_loaded_model(
    texts: &[&str],
    model: &LocalFactorModel,
    overrides: &ModelOverridesFile,
    ex_per_div: f64,
    pdb: &Poe2Db,
) -> Vec<Option<f64>> {
    if texts.is_empty() {
        return Vec::new();
    }

    let score_one = |txt: &str| -> Option<f64> {
        let parsed = parse_poe2_item(txt, pdb).ok()?;
        if parsed.rarity.eq_ignore_ascii_case("Unique") {
            return None;
        }
        let mut best_div = model.predict_item_local_scalar(
            overrides,
            &parsed.slot_key,
            &parsed.base_type,
            txt,
            &parsed,
            ex_per_div,
        );
        // Project unfinished Q0/empty-socket defences apples-to-apples with Stage A (`v3_pricer.rs`)
        // so crafting moves on Q0 bases never compare unprojected outcomes against a projected root!
        if let Some(proj_txt) = project_unfinished_defences_for_poe2price(txt, &parsed) {
            let (_st, meta) = state_from_parsed(&parsed);
            let is_atk_weapon = is_attack_weapon_slot(meta.slot_id);
            let (proj_a, proj_b, proj_c, _) =
                projected_defences_preserving_non_iron_runes(&parsed, false);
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
            let proj_div = model.predict_item_local_scalar(
                overrides,
                &pp.slot_key,
                &pp.base_type,
                &proj_txt,
                &pp,
                ex_per_div,
            );
            if proj_div.is_finite() && proj_div > best_div {
                best_div = proj_div;
            }
        }
        (best_div.is_finite() && best_div > 0.0).then_some(best_div)
    };

    let n_threads = if texts.len() >= 16 {
        std::thread::available_parallelism()
            .map_or(1, |n| n.get())
            .min(4)
            .min(texts.len() / 8)
            .max(1)
    } else {
        1
    };
    if n_threads <= 1 {
        return texts.iter().map(|&txt| score_one(txt)).collect();
    }
    let chunk_size = texts.len().div_ceil(n_threads);
    let mut chunks_iter = texts.chunks(chunk_size);
    let first_chunk = chunks_iter.next().unwrap_or(&[]);
    let mut results: Vec<Option<f64>> = Vec::with_capacity(texts.len());
    std::thread::scope(|scope| {
        let handles: Vec<_> = chunks_iter
            .map(|chunk| scope.spawn(move || chunk.iter().map(|&txt| score_one(txt)).collect::<Vec<_>>()))
            .collect();
        // Run chunk 0 on the calling thread to eliminate 1 thread spawn and reuse warm caches.
        results.extend(first_chunk.iter().map(|&txt| score_one(txt)));
        for h in handles {
            if let Ok(part) = h.join() {
                results.extend(part);
            }
        }
    });
    results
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
    let model = load_local_factor_model_cached_arc(league_dir, league);
    let overrides = load_model_overrides_cached_arc(league_dir);
    price_outcome_texts_with_loaded_model(texts, &model, &overrides, ex_per_div, pdb)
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

    // 0. Prune strictly Pareto-dominated actions before Stage C outcome collection
    let pruned = prune_dominated_candidates(candidates.to_vec());

    // 1. Collect & deduplicate unique synthesized outcome texts (capped cleanly)
    let collected = collect_unique_outcome_texts(&pruned, MAX_ADVISOR_UNIQUE_OUTCOMES);

    // 2. Single parallel batch call for all unique outcomes
    let batch_prices: Vec<Option<f64>> = if collected.unique_texts.is_empty() {
        Vec::new()
    } else {
        let refs: Vec<&str> = collected.unique_texts.iter().map(String::as_str).collect();
        batch_eval(&refs)
    };

    // 3. Ratio-anchor + rank moves using the reconciled pricing verdict
    score_candidates_with_batch_prices_checked_with_policy(
        &pruned,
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

/// Enforce bucket monotonicity (`Miss <= Mid <= Hit`) for 1D ordered pool moves while
/// respecting the 2D partial order of joint two-mod moves (`Both hit`, `1 of 2 hit`, `Miss both`),
/// where a `Mid` on the high-leverage side (e.g. Hybrid ES Prefix) is NOT dominated by a `Top`
/// on the weaker side (e.g. Resistance Suffix).
fn clamp_bucket_monotonicity(outcomes: &[CandidateOutcome], resolved: &mut [f64]) {
    if resolved.len() < 2 {
        return;
    }
    let has_mid = outcomes.iter().any(|o| o.label.starts_with("Mid "));
    let has_miss = outcomes.iter().any(|o| o.label.starts_with("Miss "));
    if !has_mid && !has_miss {
        return;
    }
    let is_two_mod_joint = outcomes.iter().any(|o| {
        o.label.starts_with("Both hit")
            || o.label.starts_with("1 of 2 hit")
            || o.label.starts_with("Miss both")
    });
    if is_two_mod_joint {
        // In a 2D product, only `Miss both*` is dominated by the best non-miss outcome.
        let max_non_miss = outcomes
            .iter()
            .enumerate()
            .filter(|(_, o)| !o.label.starts_with("Miss both"))
            .map(|(i, _)| resolved[i])
            .fold(0.0_f64, f64::max);
        for (idx, out) in outcomes.iter().enumerate() {
            if out.label.starts_with("Miss both") && resolved[idx] > max_non_miss {
                resolved[idx] = max_non_miss;
            }
        }
        return;
    }
    let mut running_cap = resolved[0];
    for (idx, out) in outcomes.iter().enumerate() {
        if out.label.starts_with("Mid ") || out.label.starts_with("Miss ") {
            if idx > 0 {
                if resolved[idx] > running_cap {
                    resolved[idx] = running_cap;
                }
                running_cap = resolved[idx];
            }
        } else {
            running_cap = resolved[idx];
        }
    }
}

/// Build a [`PolicyAction`] for candidate move `cand` at state `state_v0` using root-anchored
/// `v0_by_canon_hash`, preserving the exact Pass 1 / Pass 2 / `Mid` / `Miss` `V_0` monotonicity
/// clamp and mapping every outcome whose canonical hash is in `hash_to_node` to a graph edge
/// [`PolicyTarget::Node`] (and all other leaves to absorbing [`PolicyTarget::Terminal`]).
fn build_policy_action(
    cand: &CandidateMove,
    state_v0: f64,
    hash_to_node: &HashMap<String, usize>,
    v0_by_canon_hash: &HashMap<String, f64>,
) -> Option<PolicyAction> {
    if cand.outcomes.is_empty() {
        return None;
    }
    let prob_sum: f64 = cand
        .outcomes
        .iter()
        .map(|o| if o.prob.is_finite() && o.prob > 0.0 { o.prob } else { 0.0 })
        .sum();
    if prob_sum <= 1e-9 {
        return None;
    }

    // Pass 1: resolve direct gross values (enforce P0 #1: drop move if any non-algebra synthesized
    // outcome has no price in `v0_by_canon_hash`).
    let mut gross_vals: Vec<f64> = Vec::with_capacity(cand.outcomes.len());
    let mut canon_hashes: Vec<Option<String>> = Vec::with_capacity(cand.outcomes.len());
    for out in &cand.outcomes {
        let ch_opt = out.synthesized_text.as_deref().map(canonical_state_hash);
        let gross = if let Some(fixed) = out.fixed_value_div {
            fixed.max(0.0)
        } else if let Some(OutcomeAlgebra::RemoveModFactor { removed_factor }) = out.algebra {
            let f = if removed_factor.is_finite() {
                removed_factor.clamp(0.5, 25.0)
            } else {
                1.0
            };
            (state_v0 / f).min(state_v0 * 1.15).max(0.0)
        } else if matches!(out.algebra, Some(OutcomeAlgebra::RelativeToAnchor { .. })) {
            0.0
        } else if let Some(ref ch) = ch_opt {
            match v0_by_canon_hash.get(ch).copied() {
                Some(v) if v.is_finite() && v >= 0.0 => v,
                _ => return None,
            }
        } else {
            state_v0
        };
        gross_vals.push(gross);
        canon_hashes.push(ch_opt);
    }

    // Pass 2: resolve RelativeToAnchor + deduct extra_cost_div + enforce V_0 monotonicity clamp.
    let mut resolved_v0: Vec<f64> = Vec::with_capacity(cand.outcomes.len());
    for (out_idx, out) in cand.outcomes.iter().enumerate() {
        let gross = match out.algebra {
            Some(OutcomeAlgebra::RelativeToAnchor {
                anchor_outcome_idx,
                anchor_removed_factor,
                this_removed_factor,
            }) => {
                let anchor_gross = gross_vals
                    .get(anchor_outcome_idx)
                    .copied()
                    .unwrap_or(state_v0);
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
        resolved_v0.push(round_4dp(raw_val));
    }

    clamp_bucket_monotonicity(&cand.outcomes, &mut resolved_v0);

    let mut transitions: Vec<PolicyTransition> = Vec::with_capacity(cand.outcomes.len());
    for (out_idx, out) in cand.outcomes.iter().enumerate() {
        let p = if out.prob.is_finite() && out.prob > 0.0 {
            out.prob / prob_sum
        } else {
            0.0
        };
        if p <= 0.0 {
            continue;
        }
        let target = if out.fixed_value_div.is_some() {
            PolicyTarget::Terminal(resolved_v0[out_idx])
        } else if let Some(ref ch) = canon_hashes[out_idx]
            && let Some(&node_idx) = hash_to_node.get(ch)
        {
            PolicyTarget::Node(node_idx)
        } else {
            PolicyTarget::Terminal(resolved_v0[out_idx])
        };
        let extra_cost = match target {
            PolicyTarget::Node(_) => out.extra_cost_div.max(0.0),
            PolicyTarget::Terminal(_) => 0.0,
        };
        transitions.push(PolicyTransition {
            target,
            prob: p,
            extra_cost_div: extra_cost,
        });
    }

    if transitions.is_empty() {
        return None;
    }

    Some(PolicyAction {
        move_id: cand.move_id.clone(),
        short_name: cand.short_name.clone(),
        action_label: cand.action_label.clone(),
        cost_div: round_4dp(cand.cost_div.max(0.0)),
        is_zero_risk: cand.is_zero_risk,
        is_no_arb_one_way: is_buyer_accessible_one_way_conversion(cand),
        transitions,
    })
}

/// Build the induced finite MDP graph (`N <= MAX_POLICY_STATES`) over root `s0` + reachable
/// Depth-1 branch states `s'`, batch-price all unpriced `s'` + unique grandchild states `s''` in
/// **ONE** single `batch_eval` call, and solve for exact Bellman optimal values `V*(s)` and
/// optimal deterministic policy `pi*(s)` via Howard Policy Iteration + Tarjan's SCC linear solver.
///
/// Any cycles (1-node self-loops `s0 -> s0` or multi-node SCCs such as `Behemoth Grasp`'s
/// `Dextral Necromancy <-> Essence of Horror`) are solved analytically to their exact geometric
/// fixed point and paired with an auto-detected [`CycleSummary`].
pub fn compute_policy_continuations<F>(
    candidates: &[CandidateMove],
    pricing: &V3PriceVerdict,
    min_craft_net_div: f64,
    collected: &CollectedOutcomes,
    batch_prices: &[Option<f64>],
    bellman: &BellmanContext<'_>,
    mut batch_eval: F,
) -> PolicyContinuations
where
    F: FnMut(&[&str]) -> Vec<Option<f64>>,
{
    if bellman.depth <= 1 || pricing.source == V3PriceSource::Unavailable {
        return PolicyContinuations::default();
    }
    let _pool_cache_guard = crate::craft_advisor::pool_eval::enter_scoped_pool_cache();
    let _hash_cache_guard = enter_scoped_hash_cache();

    let root_unified = if pricing.fair_div.is_finite() && pricing.fair_div > 0.0 {
        pricing.fair_div
    } else {
        0.0
    };
    let scale = compute_ratio_anchor_scale(pricing);

    // 1. Seed `v0_by_canon_hash` with `(root_canon_hash, root_unified)` + all priced Depth-1 outcomes.
    let root_canon_hash = canonical_state_hash(bellman.root_item_text);
    let mut v0_by_canon_hash: HashMap<String, f64> =
        HashMap::with_capacity(collected.unique_texts.len() + MAX_CONTINUATION_OUTCOMES + 4);
    v0_by_canon_hash.insert(root_canon_hash.clone(), root_unified);
    for (idx, txt) in collected.unique_texts.iter().enumerate() {
        if let Some(ml_v) = batch_prices.get(idx).copied().flatten()
            && ml_v.is_finite()
            && ml_v >= 0.0
        {
            let ch = canonical_state_hash(txt);
            v0_by_canon_hash.insert(ch, (ml_v * scale).max(0.0));
        }
    }

    // 2. Iteratively expand reachable states across hops `1 .. bellman.depth` (bounded by
    //    `MAX_CONTINUATION_STATES`, `MAX_POLICY_STATES - 1`, and `MAX_CONTINUATION_OUTCOMES`) so
    //    ANY multi-step chain (`2, 3, 4, 5+` steps, including locally-negative intermediate setups)
    //    AND ANY multi-node cycle (`s0 -> s1 -> s2 -> s0`) merges into one shared induced MDP graph.
    struct ExpandedState {
        canon_hash: String,
        raw_norm_hash: String,
        text: String,
        est_v0: f64,
        /// `0` = pure setup (`FRACTURE`/`ASTRID`/`ANNUL`/`ABYSS`/`exalt_open`), `1` = `forgemark_2x`, `2` = regular.
        setup_tier: u8,
        m2_cands: Vec<CandidateMove>,
    }

    struct PendingExpand {
        canon_hash: String,
        raw_norm_hash: String,
        text: String,
        est_v0: f64,
        setup_tier: u8,
        priority_prob: f64,
        is_deterministic_setup: bool,
    }

    let max_expand = MAX_CONTINUATION_STATES.min(MAX_POLICY_STATES.saturating_sub(1));
    let mut queued_hashes: HashSet<String> = HashSet::with_capacity(max_expand + 8);
    let mut states: Vec<ExpandedState> = Vec::with_capacity(max_expand);

    // Inherit root Stage A GBDT LOO `mod_factors` (only ~6 entries, zero extra GBDT passes!) so
    // Continuation moves classify retained root modifiers consistently with Depth-1.
    let inherited_ml_estimate = pricing.ml_estimate.as_ref().map(|e| {
        crate::poe2price::Poe2PriceEstimate {
            price_ex: e.price_ex,
            price_div: e.price_div,
            confidence: e.confidence,
            mod_factors: e.mod_factors.clone(),
            ..Default::default()
        }
    });

    let expand_one = |task: &PendingExpand| -> Option<ExpandedState> {
        let s1_parsed = parse_poe2_item(&task.text, bellman.pdb).ok()?;
        let child_init_pricing = V3PriceVerdict {
            fair_div: task.est_v0,
            fast_div: task.est_v0 * 0.90,
            as_is_ml_div: if scale > 1e-9 {
                task.est_v0 / scale
            } else {
                task.est_v0
            },
            projected_ml_div: None,
            source: V3PriceSource::LocalModel,
            ml_estimate: inherited_ml_estimate.clone(),
            live_comps: None,
            ..V3PriceVerdict::default()
        };
        let gen_mode = if task.is_deterministic_setup {
            MoveGenMode::DeterministicContinuation
        } else {
            MoveGenMode::Continuation
        };
        let (raw_m2, _) = generate_candidate_moves_with_mode(
            &s1_parsed,
            &task.text,
            bellman.pdb,
            bellman.prices,
            &child_init_pricing,
            bellman.local_model,
            bellman.overrides,
            gen_mode,
        );
        let m2_cands = prune_dominated_candidates(raw_m2);
        if m2_cands.is_empty() {
            return None;
        }
        Some(ExpandedState {
            canon_hash: task.canon_hash.clone(),
            raw_norm_hash: task.raw_norm_hash.clone(),
            text: task.text.clone(),
            est_v0: task.est_v0,
            setup_tier: task.setup_tier,
            m2_cands,
        })
    };

    let classify_setup_tier = |cand: &CandidateMove| -> u8 {
        let b = &cand.badge;
        let is_fm_setup = cand.move_id == "forgemark_2x"
            || cand.move_id == "forgemark_2x_p"
            || cand.move_id == "forgemark_2x_s"
            || cand.move_id == "forgemark_2x_pre_fracture_p"
            || cand.move_id == "forgemark_2x_pre_fracture_s"
            || (cand.move_id == "forgemark_1x" && cand.target_slot.contains('+'));
        let is_blood_setup =
            cand.move_id == "forgemark_plus_bloodvial" || b.eq_ignore_ascii_case("BLOOD");
        if is_fm_setup {
            1
        } else if is_blood_setup {
            2
        } else if b.eq_ignore_ascii_case("FRACTURE")
            || b.eq_ignore_ascii_case("ASTRID")
            || b.eq_ignore_ascii_case("ANNUL")
            || b.eq_ignore_ascii_case("ABYSS")
            || cand.move_id == "omen_of_light_annul"
            || cand.move_id == "void_flux_hybrid"
            || cand.move_id == "exalt_open_p"
            || cand.move_id == "exalt_open_s"
            || cand.move_id == "desecrate_open_p"
            || cand.move_id == "desecrate_open_s"
            || cand.move_id == "desecrate_open_both"
            || cand.move_id.starts_with("magic_greater_essence")
            || cand.move_id.starts_with("magic_augment")
            || cand.move_id.starts_with("magic_regal")
        {
            0
        } else if b.eq_ignore_ascii_case("DESECRATE") && cand.move_id.contains("_open_") {
            3
        } else {
            4
        }
    };

    // --- Hop 1: collect Depth-1 branch states `s'` from root `candidates` (exact priority parity) ---
    let mut pure_setup_cands: Vec<(usize, f64)> = Vec::new();
    let mut forgemark_setup_cands: Vec<(usize, f64)> = Vec::new();
    let mut blood_setup_cands: Vec<(usize, f64)> = Vec::new();
    let mut open_desecrate_cands: Vec<(usize, f64)> = Vec::new();
    let mut regular_cands: Vec<(usize, f64)> = Vec::new();
    for (cand_idx, cand) in candidates.iter().enumerate() {
        let is_stop = cand.move_id == "stop" || cand.badge.eq_ignore_ascii_case("STOP");
        let is_finish = cand.badge.eq_ignore_ascii_case("FINISH");
        let is_cycle = cand.badge.eq_ignore_ascii_case("CYCLE");
        let is_mdp = cand.badge.eq_ignore_ascii_case("MDP") || cand.move_id.starts_with("mdp_");
        let is_unveil = cand.move_id == "unveil_required"
            || cand.move_id == "unveil_echoes"
            || cand.badge.eq_ignore_ascii_case("UNVEIL");
        let is_free_unveil = is_unveil && cand.cost_div <= 1e-9;
        let has_real_outcomes = cand.outcomes.iter().any(|o| o.synthesized_text.is_some());
        if is_stop || is_finish || is_cycle || is_mdp || (is_free_unveil && !has_real_outcomes) {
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
        match classify_setup_tier(cand) {
            0 => pure_setup_cands.push((cand_idx, prob_norm)),
            1 => forgemark_setup_cands.push((cand_idx, prob_norm)),
            2 => blood_setup_cands.push((cand_idx, prob_norm)),
            3 => open_desecrate_cands.push((cand_idx, prob_norm)),
            _ => regular_cands.push((cand_idx, prob_norm)),
        }
    }

    // Reserve dedicated Hop-1 budget for Bloodvial / `Forgemark + Bloodvial` (Tier 2) and
    // open-slot Desecrate (Tier 3) on top of Tier 0 + Tier 1 (`MAX_DEPTH1_STATES`), so Bloodvial
    // CDR hits expand into `Transcendent Alloy` and Lord Desecrates expand into `Void Flux`
    // WITHOUT crowding out a single Tier 0 (`Fracture`/`Annul`/`Abyss`) or Tier 1 (`forgemark_2x`
    // / `Hide + Fracture`) state!
    let blood_reserve = if blood_setup_cands.is_empty() { 0 } else { 6 };
    let desec_reserve = if open_desecrate_cands.is_empty() { 0 } else { 6 };
    let hop1_cap = (MAX_DEPTH1_STATES + blood_reserve + desec_reserve).min(max_expand);
    let tier01_cap = MAX_DEPTH1_STATES.min(hop1_cap);
    let tier012_cap = (MAX_DEPTH1_STATES + blood_reserve).min(hop1_cap);
    let pending_cap = hop1_cap + 4;
    let mut pending_hop1: Vec<PendingExpand> = Vec::with_capacity(pending_cap);

    let mut queue_root_outcome =
        |cand_idx: usize, prob_norm: f64, out_pos: usize, setup_tier: u8, cap_limit: usize| -> bool {
            if pending_hop1.len() >= cap_limit {
                return false;
            }
            let cand = &candidates[cand_idx];
            let Some(out) = cand.outcomes.get(out_pos) else {
                return true;
            };
            let p = if out.prob.is_finite() && out.prob > 0.0 {
                out.prob / prob_norm
            } else {
                0.0
            };
            let is_det_setup = cand.outcomes.len() == 1
                && p >= 0.999
                && !is_buyer_accessible_one_way_conversion(cand);
            let min_cont_prob = if setup_tier > 0 && cand.outcomes.len() > 5 {
                0.08
            } else {
                0.002
            };
            if p < min_cont_prob || out.fixed_value_div.is_some() {
                return true;
            }
            let Some(ref txt) = out.synthesized_text else {
                return true;
            };
            let ch = canonical_state_hash(txt);
            if ch == root_canon_hash {
                return true;
            }
            if !queued_hashes.insert(ch.clone()) {
                if is_det_setup
                    && let Some(existing) = pending_hop1.iter_mut().find(|pe| pe.canon_hash == ch)
                {
                    existing.is_deterministic_setup = true;
                }
                return true;
            }
            let raw_norm_hash = normalized_text_hash_cached(txt);

            let est_v0 = v0_by_canon_hash.get(&ch).copied().unwrap_or_else(|| {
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

            pending_hop1.push(PendingExpand {
                canon_hash: ch,
                raw_norm_hash,
                text: txt.clone(),
                est_v0,
                setup_tier,
                priority_prob: p,
                is_deterministic_setup: is_det_setup,
            });
            pending_hop1.len() < cap_limit
        };

    let tier01_queue_limit = if blood_reserve > 0 || desec_reserve > 0 {
        tier01_cap
    } else {
        pending_cap
    };
    let tier012_queue_limit = if desec_reserve > 0 {
        tier012_cap
    } else {
        pending_cap
    };
    let max_pure_out_len = pure_setup_cands
        .iter()
        .map(|&(idx, _)| candidates[idx].outcomes.len())
        .max()
        .unwrap_or(0);
    'expand_pure_setup: for out_pos in 0..max_pure_out_len {
        for &(cand_idx, prob_norm) in &pure_setup_cands {
            if !queue_root_outcome(cand_idx, prob_norm, out_pos, 0, tier01_queue_limit) {
                break 'expand_pure_setup;
            }
        }
    }
    let max_fm_out_len = forgemark_setup_cands
        .iter()
        .map(|&(idx, _)| candidates[idx].outcomes.len())
        .max()
        .unwrap_or(0);
    'expand_fm_setup: for out_pos in 0..max_fm_out_len {
        for &(cand_idx, prob_norm) in &forgemark_setup_cands {
            if !queue_root_outcome(cand_idx, prob_norm, out_pos, 1, tier01_queue_limit) {
                break 'expand_fm_setup;
            }
        }
    }
    let max_blood_out_len = blood_setup_cands
        .iter()
        .map(|&(idx, _)| candidates[idx].outcomes.len())
        .max()
        .unwrap_or(0);
    'expand_blood_setup: for out_pos in 0..max_blood_out_len {
        for &(cand_idx, prob_norm) in &blood_setup_cands {
            if !queue_root_outcome(cand_idx, prob_norm, out_pos, 2, tier012_queue_limit) {
                break 'expand_blood_setup;
            }
        }
    }
    let max_desec_out_len = open_desecrate_cands
        .iter()
        .map(|&(idx, _)| candidates[idx].outcomes.len())
        .max()
        .unwrap_or(0);
    'expand_desec_setup: for out_pos in 0..max_desec_out_len {
        for &(cand_idx, prob_norm) in &open_desecrate_cands {
            if !queue_root_outcome(cand_idx, prob_norm, out_pos, 3, pending_cap) {
                break 'expand_desec_setup;
            }
        }
    }
    let max_reg_out_len = regular_cands
        .iter()
        .map(|&(idx, _)| candidates[idx].outcomes.len())
        .max()
        .unwrap_or(0);
    'expand_states: for out_pos in 0..max_reg_out_len {
        for &(cand_idx, prob_norm) in &regular_cands {
            if !queue_root_outcome(cand_idx, prob_norm, out_pos, 4, pending_cap) {
                break 'expand_states;
            }
        }
    }

    let expand_batch = |batch: &[PendingExpand], cap: usize| -> Vec<ExpandedState> {
        let mut out: Vec<ExpandedState> = Vec::with_capacity(cap.min(batch.len()));
        if batch.is_empty() || cap == 0 {
            return out;
        }
        let n_expand_threads = if batch.len() >= 4 {
            std::thread::available_parallelism()
                .map_or(1, |n| n.get())
                .min(4)
                .min(batch.len() / 2)
                .max(1)
        } else {
            1
        };
        if n_expand_threads <= 1 {
            for task in batch {
                if out.len() >= cap {
                    break;
                }
                if let Some(st) = expand_one(task) {
                    out.push(st);
                }
            }
        } else {
            let shared_pool_cache = crate::craft_advisor::pool_eval::current_scoped_pool_cache();
            let chunk_size = batch.len().div_ceil(n_expand_threads);
            let mut chunks_iter = batch.chunks(chunk_size);
            let first_chunk = chunks_iter.next().unwrap_or(&[]);
            let mut expanded_opts: Vec<Option<ExpandedState>> = Vec::with_capacity(batch.len());
            std::thread::scope(|scope| {
                let expand_ref = &expand_one;
                let handles: Vec<_> = chunks_iter
                    .map(|chunk| {
                        let cache_clone = shared_pool_cache.clone();
                        scope.spawn(move || {
                            let _guard = cache_clone
                                .map(crate::craft_advisor::pool_eval::attach_scoped_pool_cache);
                            let _hguard = enter_scoped_hash_cache();
                            chunk.iter().map(expand_ref).collect::<Vec<_>>()
                        })
                    })
                    .collect();
                expanded_opts.extend(first_chunk.iter().map(expand_ref));
                for h in handles {
                    if let Ok(part) = h.join() {
                        expanded_opts.extend(part);
                    }
                }
            });
            for st in expanded_opts.into_iter().flatten() {
                if out.len() >= cap {
                    break;
                }
                out.push(st);
            }
        }
        out
    };

    let mut total_priced_cont_outcomes = 0usize;
    let mut price_layer_outcomes = |layer_states: &[ExpandedState],
                                    layer_cap: usize,
                                    v0_map: &mut HashMap<String, f64>,
                                    total_priced: &mut usize| {
        if *total_priced >= MAX_CONTINUATION_OUTCOMES || layer_states.is_empty() || layer_cap == 0 {
            return;
        }
        let rem_budget = (MAX_CONTINUATION_OUTCOMES - *total_priced).min(layer_cap);
        let mut texts: Vec<String> = Vec::new();
        let mut hashes: Vec<String> = Vec::new();
        let mut seen: HashSet<String> = HashSet::new();

        for st in layer_states {
            if texts.len() >= rem_budget {
                break;
            }
            if !v0_map.contains_key(&st.canon_hash) && seen.insert(st.canon_hash.clone()) {
                hashes.push(st.canon_hash.clone());
                texts.push(st.text.clone());
            }
        }

        let mut collect_move = |m2: &CandidateMove| -> bool {
            if texts.len() >= rem_budget {
                return false;
            }
            let mut needed: Vec<(String, String)> = Vec::new();
            for out in &m2.outcomes {
                if out.fixed_value_div.is_some() || out.algebra.is_some() {
                    continue;
                }
                if let Some(ref txt) = out.synthesized_text {
                    let ch = canonical_state_hash(txt);
                    if !v0_map.contains_key(&ch)
                        && !seen.contains(&ch)
                        && !needed.iter().any(|(nh, _)| nh == &ch)
                    {
                        needed.push((ch, txt.clone()));
                    }
                }
            }
            if texts.len() + needed.len() <= rem_budget {
                for (ch, txt) in needed {
                    seen.insert(ch.clone());
                    hashes.push(ch);
                    texts.push(txt);
                }
            }
            texts.len() < rem_budget
        };

        // Pass 0: ensure every expanded state gets its first low-branching non-no-arb continuation
        // move (`<= 2` outcomes, e.g. 1-outcome Greater Essence or Bloodvial -> Transcendent Alloy)
        // priced before higher-branching moves consume `rem_budget`.
        for st in layer_states {
            let first_low_branch = st
                .m2_cands
                .iter()
                .find(|m| m.outcomes.len() <= 2 && !is_buyer_accessible_one_way_conversion(m));
            if let Some(m2) = first_low_branch
                && !collect_move(m2)
            {
                break;
            }
        }

        for tier in 0u8..=4u8 {
            let max_m2_len = layer_states
                .iter()
                .filter(|s| s.setup_tier == tier)
                .map(|st| st.m2_cands.len())
                .max()
                .unwrap_or(0);
            'collect_tier: for m2_pos in 0..max_m2_len {
                for st in layer_states.iter().filter(|s| s.setup_tier == tier) {
                    if let Some(m2) = st.m2_cands.get(m2_pos)
                        && !collect_move(m2)
                    {
                        break 'collect_tier;
                    }
                }
            }
        }

        if !texts.is_empty() {
            *total_priced += texts.len();
            let refs: Vec<&str> = texts.iter().map(String::as_str).collect();
            let layer_prices = batch_eval(&refs);
            for (ch, ml_opt) in hashes.into_iter().zip(layer_prices) {
                if let Some(ml_v) = ml_opt
                    && ml_v.is_finite()
                    && ml_v >= 0.0
                {
                    v0_map.insert(ch, (ml_v * scale).max(0.0));
                }
            }
        }
    };

    let hop1_states = expand_batch(&pending_hop1, hop1_cap);
    let mut prev_layer_range = 0..hop1_states.len();
    states.extend(hop1_states);
    let mut search_depth_reached: u8 = if states.is_empty() { 1 } else { 2 };

    // Check if there are direct root self-loops even when no non-root states expanded.
    let has_root_self_loop = candidates.iter().any(|c| {
        let is_stop = c.move_id == "stop" || c.badge.eq_ignore_ascii_case("STOP");
        let is_finish = c.badge.eq_ignore_ascii_case("FINISH");
        !is_stop
            && !is_finish
            && c.outcomes.iter().any(|o| {
                o.synthesized_text
                    .as_deref()
                    .is_some_and(|t| canonical_state_hash(t) == root_canon_hash)
            })
    });
    if states.is_empty() && !has_root_self_loop {
        return PolicyContinuations {
            root_canon_hash,
            root_v_star: round_4dp(root_unified),
            converged: true,
            search_depth_reached: 1,
            policy_states_explored: 1,
            ..Default::default()
        };
    }

    // 3a. Price Hop 1 unpriced states + Depth-2 child outcome texts in ONE batch call.
    let depth1_outcomes_cap = if blood_reserve > 0 {
        (MAX_DEPTH1_OUTCOMES + 40).min(MAX_CONTINUATION_OUTCOMES)
    } else {
        MAX_DEPTH1_OUTCOMES
    };
    price_layer_outcomes(
        &states[prev_layer_range.clone()],
        depth1_outcomes_cap,
        &mut v0_by_canon_hash,
        &mut total_priced_cont_outcomes,
    );

    // 3b. Deeper hops `hop = 2 .. bellman.depth`: iteratively expand the highest-priority
    //     unexpanded child states from the previous hop (including locally-negative intermediate
    //     setup states!) so 3-, 4-, 5+-step chains and multi-node cycles merge into the graph.
    for hop in 2..bellman.depth {
        let rem_states = max_expand.saturating_sub(states.len());
        if rem_states == 0
            || prev_layer_range.is_empty()
            || total_priced_cont_outcomes >= MAX_CONTINUATION_OUTCOMES
        {
            break;
        }
        let hop_cap = MAX_DEEP_STATES_PER_HOP.min(rem_states);
        let mut deep_candidates: Vec<PendingExpand> = Vec::new();
        let mut deep_seen: HashSet<String> = HashSet::new();

        for parent in &states[prev_layer_range.clone()] {
            let parent_v0 = v0_by_canon_hash
                .get(&parent.canon_hash)
                .copied()
                .unwrap_or(parent.est_v0);
            for m2 in &parent.m2_cands {
                let is_stop = m2.move_id == "stop" || m2.badge.eq_ignore_ascii_case("STOP");
                let is_finish = m2.badge.eq_ignore_ascii_case("FINISH");
                let is_cycle = m2.badge.eq_ignore_ascii_case("CYCLE");
                let is_mdp =
                    m2.badge.eq_ignore_ascii_case("MDP") || m2.move_id.starts_with("mdp_");
                if is_stop || is_finish || is_cycle || is_mdp {
                    continue;
                }
                let prob_sum: f64 = m2
                    .outcomes
                    .iter()
                    .map(|o| if o.prob.is_finite() && o.prob > 0.0 { o.prob } else { 0.0 })
                    .sum();
                let prob_norm = if prob_sum > 1e-9 { prob_sum } else { 1.0 };
                let move_tier = classify_setup_tier(m2);
                let min_prob = if m2.outcomes.len() > 5 { 0.08 } else { 0.02 };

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
                    if ch == root_canon_hash
                        || queued_hashes.contains(&ch)
                        || !deep_seen.insert(ch.clone())
                    {
                        continue;
                    }
                    let est_v0 = v0_by_canon_hash.get(&ch).copied().unwrap_or(parent_v0);
                    let raw_norm = normalize_ctrl_alt_c_for_poe2price(txt);
                    let raw_norm_hash = hash_item_text(&raw_norm);
                    let is_det_setup = m2.outcomes.len() == 1
                        && p >= 0.999
                        && !is_buyer_accessible_one_way_conversion(m2);
                    deep_candidates.push(PendingExpand {
                        canon_hash: ch,
                        raw_norm_hash,
                        text: txt.clone(),
                        est_v0,
                        setup_tier: move_tier,
                        priority_prob: p,
                        is_deterministic_setup: is_det_setup,
                    });
                }
            }
        }

        if deep_candidates.is_empty() {
            break;
        }
        // Deterministic priority order: setup/unlocking moves first (preserving locally-negative
        // intermediate states!), then higher est_v0 (preventing weaker-tier orbs from starving
        // higher-tier orbs), then higher transition probability, then hash.
        deep_candidates.sort_by(|a, b| {
            a.setup_tier
                .cmp(&b.setup_tier)
                .then_with(|| b.est_v0.total_cmp(&a.est_v0))
                .then_with(|| b.priority_prob.total_cmp(&a.priority_prob))
                .then_with(|| a.canon_hash.cmp(&b.canon_hash))
        });
        let selected: Vec<PendingExpand> = deep_candidates
            .into_iter()
            .take(hop_cap + 2)
            .filter(|t| queued_hashes.insert(t.canon_hash.clone()))
            .collect();
        let new_states = expand_batch(&selected, hop_cap);
        if new_states.is_empty() {
            break;
        }
        let start_idx = states.len();
        states.extend(new_states);
        prev_layer_range = start_idx..states.len();
        search_depth_reached = (hop + 1).max(search_depth_reached);

        price_layer_outcomes(
            &states[prev_layer_range.clone()],
            MAX_DEEP_OUTCOMES_PER_HOP,
            &mut v0_by_canon_hash,
            &mut total_priced_cont_outcomes,
        );
    }

    // 4. Construct the induced finite MDP graph: node 0 = root `s0`, nodes 1..=M = expanded `s'`.
    let n_nodes = 1 + states.len();
    let mut hash_to_node: HashMap<String, usize> = HashMap::with_capacity(n_nodes);
    let mut node_canon_hashes: Vec<String> = Vec::with_capacity(n_nodes);
    hash_to_node.insert(root_canon_hash.clone(), 0);
    node_canon_hashes.push(root_canon_hash.clone());
    for (idx, st) in states.iter().enumerate() {
        hash_to_node.insert(st.canon_hash.clone(), idx + 1);
        node_canon_hashes.push(st.canon_hash.clone());
    }

    let mut nodes: Vec<PolicyNode> = Vec::with_capacity(n_nodes);
    let mut root_actions: Vec<PolicyAction> = Vec::new();
    let mut root_move_id_to_action_idx: Vec<(String, usize)> = Vec::new();

    for (cand_idx, cand) in candidates.iter().enumerate() {
        let is_stop = cand.move_id == "stop" || cand.badge.eq_ignore_ascii_case("STOP");
        let is_finish = cand.badge.eq_ignore_ascii_case("FINISH");
        let is_cycle = cand.badge.eq_ignore_ascii_case("CYCLE");
        let is_mdp = cand.badge.eq_ignore_ascii_case("MDP") || cand.move_id.starts_with("mdp_");
        let is_unveil = cand.move_id == "unveil_required"
            || cand.move_id == "unveil_echoes"
            || cand.badge.eq_ignore_ascii_case("UNVEIL");
        let is_free_unveil = is_unveil && cand.cost_div <= 1e-9;
        let has_real_outcomes = cand.outcomes.iter().any(|o| o.synthesized_text.is_some());
        if is_stop || is_finish || is_cycle || is_mdp || (is_free_unveil && !has_real_outcomes) {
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
        if let Some(act) =
            build_policy_action(cand, root_unified, &hash_to_node, &v0_by_canon_hash)
        {
            let a_idx = root_actions.len();
            root_move_id_to_action_idx.push((cand.move_id.clone(), a_idx));
            root_actions.push(act);
        }
    }
    nodes.push(PolicyNode {
        v0_div: root_unified,
        actions: root_actions,
    });

    for st in &states {
        let v0_s1 = v0_by_canon_hash
            .get(&st.canon_hash)
            .copied()
            .unwrap_or(st.est_v0);
        let mut child_actions: Vec<PolicyAction> = Vec::with_capacity(st.m2_cands.len());
        for m2 in &st.m2_cands {
            let is_stop = m2.move_id == "stop" || m2.badge.eq_ignore_ascii_case("STOP");
            let is_placeholder_unveil = m2.badge.eq_ignore_ascii_case("UNVEIL")
                && m2.cost_div <= 1e-9
                && m2.outcomes.iter().all(|o| o.synthesized_text.is_none());
            if is_stop || is_placeholder_unveil {
                continue;
            }
            if let Some(act) = build_policy_action(m2, v0_s1, &hash_to_node, &v0_by_canon_hash) {
                child_actions.push(act);
            }
        }
        nodes.push(PolicyNode {
            v0_div: v0_s1,
            actions: child_actions,
        });
    }

    // 5. Run exact Howard Policy Iteration + Tarjan SCC linear solver!
    let pi_res = run_policy_iteration(&nodes, min_craft_net_div);

    // 6. Export converged continuations `V*(s')` for every expanded non-root node `s' > 0`.
    let mut continuations: HashMap<String, BranchContinuation> = HashMap::new();
    for (idx, st) in states.iter().enumerate() {
        let node_idx = idx + 1;
        let Some(a_idx) = pi_res.policy.get(node_idx).copied().flatten() else {
            continue;
        };
        let Some(act) = nodes[node_idx].actions.get(a_idx) else {
            continue;
        };
        let v_star = pi_res.values.get(node_idx).copied().unwrap_or(0.0);
        let v0_s1 = nodes[node_idx].v0_div;
        if v_star.is_finite() && v_star > v0_s1 + 0.05 {
            let chain_steps = extract_policy_chain(&nodes, &pi_res.policy, node_idx, 5);
            let bc = BranchContinuation {
                v1_div: round_4dp(v_star),
                v0_div: round_4dp(v0_s1),
                best_move_id: act.move_id.clone(),
                best_short_name: act.short_name.clone(),
                best_action_label: act.action_label.clone(),
                best_cost_div: act.cost_div,
                best_net_div: round_4dp(v_star - v0_s1),
                chain_steps,
            };
            continuations.insert(st.canon_hash.clone(), bc.clone());
            if st.raw_norm_hash != st.canon_hash {
                continuations.insert(st.raw_norm_hash.clone(), bc);
            }
        }
    }

    // 7. Evaluate every top-level root move `m` via `evaluate_root_action_with_cycle` (`pi_m`)
    //    so each root move gets its exact fixed-point branch values AND auto-detected SCC cycle!
    let mut root_move_evals: HashMap<String, RootMovePolicyEval> =
        HashMap::with_capacity(root_move_id_to_action_idx.len());
    for (move_id, a_idx) in root_move_id_to_action_idx {
        let (ev, cycle_opt) = evaluate_root_action_with_cycle(&nodes, &pi_res.policy, a_idx);
        let root_ok = ev.valid.first().copied().unwrap_or(false);
        let v_root = if root_ok {
            ev.values.first().copied().unwrap_or(root_unified)
        } else {
            root_unified
        };
        let profitable_loop = root_ok && v_root > root_unified + 0.05;

        let mut state_values: HashMap<String, f64> = HashMap::new();
        if profitable_loop && cycle_opt.is_some() {
            state_values.insert(root_canon_hash.clone(), round_4dp(v_root));
        }
        for (idx, st) in states.iter().enumerate() {
            let node_idx = idx + 1;
            if pi_res.policy.get(node_idx).copied().flatten().is_none() {
                continue;
            }
            // Use `pi_m`'s solved SCC value when `m` itself forms a profitable loop; otherwise
            // use converged `V*(s')` (a rational player who accidentally lands back at `s0` after
            // a suboptimal move follows `pi*(s0)`, not a losing loop!).
            let v_node = if profitable_loop && ev.valid.get(node_idx).copied().unwrap_or(false) {
                ev.values[node_idx]
            } else {
                pi_res.values[node_idx]
            };
            if v_node.is_finite() {
                state_values.insert(st.canon_hash.clone(), round_4dp(v_node));
            }
        }

        root_move_evals.insert(
            move_id,
            RootMovePolicyEval {
                v_root_div: round_4dp(v_root),
                state_values,
                cycle: if profitable_loop { cycle_opt } else { None },
            },
        );
    }

    let root_v_star = round_4dp(
        pi_res
            .values
            .first()
            .copied()
            .unwrap_or(root_unified)
            .max(root_unified),
    );

    PolicyContinuations {
        continuations,
        root_move_evals,
        root_canon_hash,
        root_v_star,
        iterations: pi_res.iterations,
        converged: pi_res.converged,
        search_depth_reached,
        policy_states_explored: nodes.len(),
    }
}

/// Compute exact Bellman optimal continuations `V*(s')` for every unique Depth-1 branch state `s'`
/// (delegating to [`compute_policy_continuations`] — Howard Policy Iteration + Tarjan SCC exact
/// cycle solver).
pub fn compute_branch_continuations<F>(
    candidates: &[CandidateMove],
    pricing: &V3PriceVerdict,
    min_craft_net_div: f64,
    collected: &CollectedOutcomes,
    batch_prices: &[Option<f64>],
    bellman: &BellmanContext<'_>,
    batch_eval: F,
) -> HashMap<String, BranchContinuation>
where
    F: FnMut(&[&str]) -> Vec<Option<f64>>,
{
    compute_policy_continuations(
        candidates,
        pricing,
        min_craft_net_div,
        collected,
        batch_prices,
        bellman,
        batch_eval,
    )
    .continuations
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
    let empty_policy = PolicyContinuations::default();
    score_candidates_with_policy_and_cycles(
        candidates,
        pricing,
        min_craft_net_div,
        collected,
        batch_prices,
        &empty_policy,
        allow_vendor,
    )
}

/// Pure `<1ms` ratio-anchoring, continuation substitution (`V*(s')`), downside-hurdle, and ranking
/// pass with explicit `allow_vendor` policy (backwards-compatible wrapper accepting a plain
/// `BranchContinuation` map).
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
    let policy_cont = PolicyContinuations {
        continuations: continuations.clone(),
        ..Default::default()
    };
    score_candidates_with_policy_and_cycles(
        candidates,
        pricing,
        min_craft_net_div,
        collected,
        batch_prices,
        &policy_cont,
        allow_vendor,
    )
}

/// Pure `<1ms` ratio-anchoring, Howard Policy Iteration / Tarjan SCC continuation substitution
/// (`V*(s')`), automatic SCC loop plan-step annotation, downside-hurdle, and ranking pass.
#[allow(clippy::too_many_arguments)]
pub fn score_candidates_with_policy_and_cycles(
    candidates: &[CandidateMove],
    pricing: &V3PriceVerdict,
    min_craft_net_div: f64,
    collected: &CollectedOutcomes,
    batch_prices: &[Option<f64>],
    policy_cont: &PolicyContinuations,
    allow_vendor: bool,
) -> (Vec<AdvisorMove>, usize) {
    let continuations = &policy_cont.continuations;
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
                let h = normalized_text_hash_cached(txt);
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
        // A free unveil (`unveil_required`) without priced outcomes (e.g. offline/empty batch or
        // `no pool` fallback) stays pinned as a placeholder UNVEIL move; real-EV Forgemark/Bloodmark
        // and Well reveals compete apples-to-apples by Bellman EV.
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

        if !is_stop && !is_placeholder_unveil {
            clamp_bucket_monotonicity(&cand.outcomes, &mut resolved_vals);
        }

        // Exact Howard Policy Iteration / Tarjan SCC continuation substitution: AFTER the V_0
        // monotonicity clamp and BEFORE no-arbitrage / EV / downside accumulation, substitute
        // exact converged `V*(s')` (or `V^{pi_m}(s')` for cyclic root moves) whenever it strictly
        // dominates `V_0(s')` by > 0.05d.
        let rm_eval_opt = policy_cont.root_move_evals.get(&cand.move_id);
        let is_mdp = cand.badge.eq_ignore_ascii_case("MDP") || cand.move_id.starts_with("mdp_");
        let allow_continuation = !is_stop
            && !is_placeholder_unveil
            && !is_mdp
            && (!continuations.is_empty() || rm_eval_opt.is_some())
            && !cand.badge.eq_ignore_ascii_case("FINISH")
            && !cand.badge.eq_ignore_ascii_case("CYCLE");
        let mut applied_conts: Vec<Option<(&BranchContinuation, f64)>> =
            vec![None; cand.outcomes.len()];
        if allow_continuation {
            for (out_idx, out) in cand.outcomes.iter().enumerate() {
                if out.fixed_value_div.is_some() {
                    continue;
                }
                if let Some(ref txt) = out.synthesized_text {
                    let ch = canonical_state_hash(txt);
                    let raw_h = normalized_text_hash_cached(txt);
                    let cont_opt = continuations.get(&ch).or_else(|| continuations.get(&raw_h));
                    let exact_v_opt = rm_eval_opt
                        .and_then(|rm| rm.state_values.get(&ch).copied())
                        .or_else(|| cont_opt.map(|c| c.v1_div));

                    if let Some(exact_v) = exact_v_opt {
                        let cont_val = round_4dp((exact_v - out.extra_cost_div).max(0.0));
                        if exact_v > resolved_vals[out_idx] + 0.05
                            && cont_val > resolved_vals[out_idx] + 0.05
                        {
                            resolved_vals[out_idx] = cont_val;
                            if let Some(cont) = cont_opt {
                                applied_conts[out_idx] = Some((cont, round_4dp(exact_v)));
                            }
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

        // Compute `move_baseline` before outcome accounting so branch loss and hit classification
        // use the exact same economic break-even (`move_baseline + cost_div`) as `net_div`.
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
        let break_even = move_baseline + cost_div;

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
            // Honest total wealth loss on a branch: includes both item value lost AND currency
            // spent (`break_even = move_baseline + cost_div`), after optimal continuation `val`.
            let loss = (break_even - val).max(0.0);
            expected_downside += p * loss;

            // A paid craft outcome that ends below `break_even` (net wealth loss after spending
            // `cost_div`) is NEVER a hit — preventing expensive gambles like 2x Sanguine Iron on
            // cheap bases from falsely claiming "100% hit" when >50% of outcomes lose >1.5d net.
            let branch_is_hit = if is_stop || is_placeholder_unveil {
                true
            } else {
                let covers_spend = val >= break_even - 1e-6;
                ((out.is_hit && val >= root_unified * 0.90) && covers_spend)
                    || (used_cont && val >= root_unified * 1.05 && covers_spend)
                    || (val > break_even + 1e-6 && val >= root_unified * 1.05)
            };
            if branch_is_hit {
                hit_prob += p;
                hit_val_sum += p * val;
            } else {
                miss_prob += p;
                miss_val_sum += p * val;
            }

            let label = match cont_opt {
                Some((cont, _)) if cont.chain_steps.len() > 1 => {
                    format!("{} -> {}", out.label, cont.chain_steps.join(" -> "))
                }
                Some((cont, _)) => format!("{} -> {}", out.label, cont.best_short_name),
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
                    .and_then(|c| c.map(|(b, _)| b.best_move_id.as_str()))
                    .is_some_and(|first_id| {
                        applied_conts
                            .iter()
                            .all(|c| c.is_some_and(|(b, _)| b.best_move_id == first_id))
                    });
            if all_share_dominant {
                if let Some(Some((cont, exact_v))) = applied_conts.first() {
                    if cont.chain_steps.len() > 1 {
                        plan_steps.push(format!(
                            "Next steps: {} (-> {:.2}d)",
                            cont.chain_steps.join(" -> "),
                            exact_v
                        ));
                    } else {
                        plan_steps.push(format!(
                            "Next step: {} (~{:.2}d -> {:.2}d)",
                            cont.best_action_label, cont.best_cost_div, exact_v
                        ));
                    }
                }
            } else {
                let mut seen_hit_ids: HashSet<&str> = HashSet::new();
                let mut seen_miss_ids: HashSet<&str> = HashSet::new();
                for (out_idx, cont_opt) in applied_conts.iter().enumerate() {
                    let Some((cont, exact_v)) = cont_opt else {
                        continue;
                    };
                    if cand.outcomes[out_idx].is_hit {
                        if seen_hit_ids.insert(cont.best_move_id.as_str()) {
                            if cont.chain_steps.len() > 1 {
                                plan_steps.push(format!(
                                    "Next steps: {} (-> {:.2}d)",
                                    cont.chain_steps.join(" -> "),
                                    exact_v
                                ));
                            } else {
                                plan_steps.push(format!(
                                    "Next step: {} (~{:.2}d -> {:.2}d)",
                                    cont.best_action_label, cont.best_cost_div, exact_v
                                ));
                            }
                        }
                    } else if seen_miss_ids.insert(cont.best_move_id.as_str()) {
                        if cont.chain_steps.len() > 1 {
                            plan_steps.push(format!(
                                "On miss: Recover with {} (-> {:.2}d)",
                                cont.chain_steps.join(" -> "),
                                exact_v
                            ));
                        } else {
                            plan_steps.push(format!(
                                "On miss: Recover with {} (~{:.2}d -> {:.2}d)",
                                cont.best_action_label, cont.best_cost_div, exact_v
                            ));
                        }
                    }
                }
            }
        }
        if !no_arb_capped
            && allow_continuation
            && let Some(cyc) = rm_eval_opt.and_then(|rm| rm.cycle.as_ref())
        {
            plan_steps.push(cyc.description.clone());
        }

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

    // 4. Rank: passing crafts & real-EV UNVEIL compete strictly on EV/net (free UNVEIL always
    //    beats STOP & Sell As-Is; when an item already holds an unrevealed mark, any legal
    //    pre-Reveal/pre-Unveil move that beats free UNVEIL by at least the base risk hurdle
    //    `max(0.05, 0.10 * downside)` ALSO enters `passing` so `min_craft_net_div` never forces a
    //    lower-EV `Reveal` above a higher-EV `Bloodvial`/`Forgemark`/`Breach` pre-Reveal stack!).
    //    Placeholder unpriced UNVEIL is pinned above STOP only if no priced pre-Reveal move beats it.
    let mut pinned_unveil_opt: Option<AdvisorMove> = None;
    let mut passing: Vec<AdvisorMove> = Vec::new();
    let mut stop_opt: Option<AdvisorMove> = None;
    let mut rejected: Vec<AdvisorMove> = Vec::new();
    let mut has_any_unveil = false;

    let best_free_unveil_ev: Option<f64> = scored
        .iter()
        .filter(|sm| {
            let mv_is_unveil = sm.mv.move_id == "unveil_required"
                || sm.mv.move_id == "unveil_echoes"
                || sm.mv.badge.eq_ignore_ascii_case("UNVEIL");
            mv_is_unveil && !sm.is_placeholder_unveil && !sm.is_unveil && sm.mv.cost_div <= 1e-9
        })
        .map(|sm| sm.mv.ev_div)
        .reduce(f64::max);

    for sm in scored {
        let mv_is_unveil = sm.mv.move_id == "unveil_required"
            || sm.mv.move_id == "unveil_echoes"
            || sm.mv.badge.eq_ignore_ascii_case("UNVEIL");
        if mv_is_unveil {
            has_any_unveil = true;
        }
        let beats_free_unveil = best_free_unveil_ev.is_some_and(|uv_ev| {
            let marginal_hurdle = 0.05_f64.max(0.10 * sm.mv.expected_downside_div);
            !sm.is_stop
                && !(mv_is_unveil && sm.mv.cost_div <= 1e-9)
                && sm.mv.net_div > 0.0
                && sm.mv.ev_div >= uv_ev + marginal_hurdle - 1e-9
        });
        if sm.is_placeholder_unveil || sm.is_unveil {
            pinned_unveil_opt = Some(sm.mv);
        } else if sm.is_stop {
            stop_opt = Some(sm.mv);
        } else if (mv_is_unveil && sm.mv.cost_div <= 1e-9)
            || (sm.passes_guard && sm.mv.net_div > 0.0)
            || beats_free_unveil
        {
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

    // Promote STOP -> Vendor for Gold ONLY when `< 0.08d`, NOT waiting on unveil, allowed by pure
    // game-rule vendor policy, AND genuinely NO craft move beats STOP by the risk-adjusted `+EV`
    // floor (`0.05.max(0.10 * downside)` and `ev_div > root_unified`). Never falsely label an item
    // `Vendor for Gold (<0.08d, no +EV craft)` when a `+EV` craft exists below `min_craft_net_div`!
    let has_positive_ev_craft = !passing.is_empty()
        || rejected.iter().any(|m| {
            let risk_floor = 0.05_f64.max(0.10 * m.expected_downside_div);
            m.net_div >= risk_floor - 1e-9 && m.ev_div > root_unified + 1e-6
        });
    if allow_vendor && !has_any_unveil && !has_positive_ev_craft && root_unified < 0.08 {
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
    ordered.extend(passing);
    if let Some(uv) = pinned_unveil_opt {
        ordered.push(uv);
    }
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

    let best_free_unveil_ev: Option<f64> = moves
        .iter()
        .filter(|mv| {
            let is_unveil = mv.move_id == "unveil_required"
                || mv.move_id == "unveil_echoes"
                || mv.badge.eq_ignore_ascii_case("UNVEIL");
            let is_free = mv.cost_div <= 1e-9;
            let is_placeholder = is_free && mv.outcomes.iter().all(|o| o.synthesized_text.is_none());
            is_unveil && is_free && !is_placeholder
        })
        .map(|mv| mv.ev_div)
        .reduce(f64::max);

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
                // Free real-EV UNVEIL always beats STOP & Sell As-Is, while competing by ev_div
                // with paid Echoes UNVEIL and legal pre-unveil crafts.
                passing.push(mv.clone());
            } else {
                let required_net = if mv.expected_downside_div <= 1e-6 {
                    base_hurdle
                } else {
                    base_hurdle.max(0.10 * mv.expected_downside_div)
                };
                let beats_free_unveil = best_free_unveil_ev.is_some_and(|uv_ev| {
                    let marginal_hurdle = 0.05_f64.max(0.10 * mv.expected_downside_div);
                    mv.net_div > 0.0 && mv.ev_div >= uv_ev + marginal_hurdle - 1e-9
                });
                if (mv.net_div >= required_net - 1e-9 && mv.net_div > 0.0) || beats_free_unveil {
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
            let beats_free_unveil = best_free_unveil_ev.is_some_and(|uv_ev| {
                let marginal_hurdle = 0.05_f64.max(0.10 * mv.expected_downside_div);
                mv.net_div > 0.0 && mv.ev_div >= uv_ev + marginal_hurdle - 1e-9
            });
            if (mv.net_div >= required_net - 1e-9 && mv.net_div > 0.0) || beats_free_unveil {
                passing.push(mv.clone());
            } else {
                rejected.push(mv.clone());
            }
        }
    }

    passing.sort_by(cmp_ranked_moves);
    rejected.sort_by(cmp_ranked_moves);

    let has_positive_ev_craft = !passing.is_empty()
        || rejected.iter().any(|m| {
            let risk_floor = 0.05_f64.max(0.10 * m.expected_downside_div);
            m.net_div >= risk_floor - 1e-9 && m.ev_div > root_unified + 1e-6
        });
    let mut ordered = Vec::with_capacity(moves.len());
    ordered.extend(passing);
    if let Some(uv) = pinned_unveil_opt {
        ordered.push(uv);
    }
    if let Some(mut stop_mv) = stop_opt {
        let is_check = stop_mv.badge.eq_ignore_ascii_case("CHECK");
        if !is_check {
            if allow_vendor && !has_unveil && !has_positive_ev_craft && root_unified < 0.08 {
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
    let hit_word = if cand.move_id.starts_with("essence_") || cand.move_id == "fracturing_orb" {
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

    #[test]
    fn k68_arbitrary_depth_search_discovers_three_step_locally_negative_chain_missed_at_depth_2() {
        use crate::craft_advisor::{CraftAdvisorRequest, advise_item_v3_with_evaluator_depth};
        use poe2_craft_solver::SolverPrices;

        // Real 3P/1S uncorrupted Rare Boots with 2 open Suffixes + 1 existing Suffix:
        // - Root s0 (3P/1S, 2 open Suffixes) is worth 8.0d as-is.
        // - Step 1 (`exalt_open_s`): adds 2nd Suffix -> s1 (3P/2S) drops immediate V0 to 4.0d!
        // - Step 2 (`exalt_open_s` again): adds 3rd Suffix -> s2 (3P/3S) drops immediate V0 to 3.5d!
        // - Step 3 (from 3P/3S, e.g. `desecrate_full_s` or `essence_*` or `forgemark`): reaches a
        //   3P/3S + Desecrated/Essence/Fractured finished state s3 worth 45.0d!
        // Depth 2 ONLY inspects s0 -> s1 (4.0d) -> s2 (3.5d), so it misses s3 (45.0d) and returns STOP!
        // Depth 4 expands s2 and discovers the exact 3-step net-positive chain s0 -> s1 -> s2 -> s3!
        let dir = TempDir::new("k68-depth3");
        let league = "Conquerors of Wraeclast";
        let mut model = LocalFactorModel::new(league);
        let t0 = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0)
            .saturating_sub(120);
        let seed_est = Poe2PriceEstimate {
            price_ex: 2000.0,
            price_div: 8.0,
            confidence: 82,
            mod_factors: vec![
                Poe2PriceModFactor { factor: 2.5, text: "35% increased Movement Speed".into() },
                Poe2PriceModFactor { factor: 2.0, text: "Energy Shield: 240".into() },
                Poe2PriceModFactor { factor: 1.5, text: "+38% to Fire Resistance".into() },
                Poe2PriceModFactor { factor: 1.6, text: "+38% to Cold Resistance".into() },
                Poe2PriceModFactor { factor: 1.7, text: "+43% to Lightning Resistance".into() },
                Poe2PriceModFactor { factor: 2.2, text: "+24% to Chaos Resistance".into() },
                Poe2PriceModFactor {
                    factor: 2.5,
                    text: "10% increased Movement Speed if you haven't been Hit Recently".into(),
                },
                Poe2PriceModFactor {
                    factor: 2.0,
                    text: "+16% to Cold and Chaos Resistances".into(),
                },
            ],
            ..Default::default()
        };
        for i in 0..6u64 {
            model.observe_poe2price("Boots (INT)", "Sekhema Sandals", &seed_est, t0 + i * 10);
        }
        save_local_factor_model_atomic(&dir.0, &model).unwrap();

        let root_item = "\
Item Class: Boots
Rarity: Rare
Storm Stride
Sekhema Sandals
--------
Quality: +20% (augmented)
Energy Shield: 240 (augmented)
--------
Sockets: S
--------
Item Level: 82
--------
35% increased Movement Speed
+65 to maximum Energy Shield
88% increased Energy Shield
+38% to Fire Resistance";

        let pdb = Poe2Db::load_from_str(
            r#"{
              "Boots (INT)": {
                "prefix": [
                  {"family":"MovementVelocity","tags":["speed"],"tiers":[
                    {"ilvl":82,"weight":500,"str":"35% increased Movement Speed","name":"Hellion's"}
                  ]},
                  {"family":"LocalEnergyShield","tags":["defences"],"tiers":[
                    {"ilvl":75,"weight":500,"str":"+(60—70) to maximum Energy Shield","name":"Dazzling"}
                  ]},
                  {"family":"LocalIncreasedEnergyShieldPercent","tags":["defences"],"tiers":[
                    {"ilvl":75,"weight":500,"str":"(80—92)% increased Energy Shield","name":"Unfaltering"}
                  ]}
                ],
                "suffix": [
                  {"family":"FireResistance","tags":["fire","resistance"],"tiers":[
                    {"ilvl":72,"weight":1000,"str":"+(36—40)% to Fire Resistance","name":"of the Magma"}
                  ]},
                  {"family":"ColdResistance","tags":["cold","resistance"],"tiers":[
                    {"ilvl":72,"weight":1000,"str":"+(36—40)% to Cold Resistance","name":"of the Polar"}
                  ]},
                  {"family":"LightningResistance","tags":["lightning","resistance"],"tiers":[
                    {"ilvl":72,"weight":1000,"str":"+(36—40)% to Lightning Resistance","name":"of the Storm"}
                  ]},
                  {"family":"ChaosResistance","tags":["chaos","resistance"],"tiers":[
                    {"ilvl":75,"weight":400,"str":"+(23—25)% to Chaos Resistance","name":"of Expulsion"}
                  ]}
                ],
                "desecrated_prefix": [],
                "desecrated_suffix": [
                  {"ilvl":65,"weight":1,"weight_known":false,"tags":["speed"],"str":"(8—12)% increased Movement Speed if you haven't been Hit Recently","family":"DesecMS"},
                  {"ilvl":65,"weight":1,"weight_known":false,"tags":["resistance"],"str":"+(14—18)% to Cold and Chaos Resistances","family":"DesecColdChaos"}
                ],
                "perfect_essence": [
                  {"gen":"suffix","ilvl":1,"name":"Perfect Essence of Electricity","family":"LightningResistance","tags":["lightning","resistance"],"str":"+(41—45)% to Lightning Resistance"}
                ]
              }
            }"#,
        )
        .expect("load test Boots (INT) poe2db");
        let mut prices = SolverPrices {
            cpd: 20.0,
            ex_per_div: 250.0,
            ..Default::default()
        };
        for (name, c) in [
            ("Exalted Orb", 0.5),
            ("Greater Exalted Orb", 1.0),
            ("Perfect Exalted Orb", 4.0),
            ("Orb of Annulment", 6.0),
            ("Chaos Orb", 1.0),
            ("Greater Chaos Orb", 2.0),
            ("Perfect Chaos Orb", 10.0),
            ("Preserved Rib", 2.0),
            ("Ancient Rib", 25.0),
            ("Omen of Dextral Necromancy", 2.0),
            ("Omen of Sinistral Necromancy", 2.0),
            ("Omen of Dextral Exaltation", 1.0),
            ("Omen of Sinistral Exaltation", 1.0),
            ("Omen of Dextral Erasure", 12.0),
            ("Omen of Sinistral Erasure", 12.0),
            ("Omen of Dextral Annulment", 12.0),
            ("Omen of Sinistral Annulment", 12.0),
            ("Omen of Abyssal Echoes", 4.0),
            ("Fracturing Orb", 20.0),
            ("Perfect Essence of Electricity", 4.0),
            ("Perfect Essence of Insulation", 4.0),
            ("Perfect Essence of Grounding", 4.0),
            ("Essence of Horror", 15.0),
            ("Incurable Hide", 6.0),
        ] {
            prices.prices_chaos.insert(name.to_ascii_lowercase(), c);
        }

        let pricing = V3PriceVerdict {
            fair_div: 8.0,
            fast_div: 7.0,
            as_is_ml_div: 8.0,
            ml_estimate: Some(Poe2PriceEstimate {
                price_div: 8.0,
                price_ex: 2000.0,
                confidence: 85,
                ..Default::default()
            }),
            source: V3PriceSource::LocalModel,
            reliability: crate::live_comps::PriceReliability::Moderate,
            ..Default::default()
        };

        let req = CraftAdvisorRequest {
            item_text: root_item,
            league: "Conquerors of Wraeclast",
            league_dir: &dir.0,
            pdb: &pdb,
            prices: &prices,
            allow_live_comps: false,
            no_cache: true,
            min_craft_net_div: 0.25,
            min_confidence: 0,
            allow_auto_resolve_queue: false,
            poesessid: None,
            bin_override: None,
        };

        // Synthetic oracle: ONLY 3P/3S items carrying a `(desecrated)` OR `(crafted)` mod (which
        // require filling both open suffixes first, OR 3 steps from 3P/1S!) pay 45.0d; every 1-step
        // and 2-step intermediate state (3P/2S, or plain 3P/3S without crafted/desecrated, or
        // fractured-only) stays locally unprofitable (<= 4.5d vs root 8.0d)!
        let oracle = |texts: &[&str]| -> Vec<Option<f64>> {
            texts
                .iter()
                .map(|t| {
                    let p = parse_poe2_item(t, &pdb).ok()?;
                    let n_p = p.mods.iter().filter(|m| m.side == "prefix").count();
                    let n_s = p.mods.iter().filter(|m| m.side == "suffix").count();
                    let has_desec = p.mods.iter().any(|m| m.desecrated);
                    let has_crafted = p.mods.iter().any(|m| m.crafted);
                    // Require ALL 3 prefixes + ALL 3 suffixes + a crafted AND desecrated mod
                    // (strictly unreachable in <= 2 steps from clean 3P/1S!).
                    if n_p == 3 && n_s == 3 && has_desec && has_crafted {
                        Some(45.0)
                    } else if n_p == 3 && n_s == 1 && !has_desec && !has_crafted {
                        Some(8.0)
                    } else {
                        Some(4.0)
                    }
                })
                .collect()
        };

        let rep_d2 = advise_item_v3_with_evaluator_depth(&req, pricing.clone(), 2, oracle)
            .expect("depth 2 advise");
        let rep_d4 = advise_item_v3_with_evaluator_depth(&req, pricing, 4, oracle)
            .expect("depth 4 advise");

        assert_eq!(
            rep_d2.verdict.badge, "STOP",
            "Depth 2 must miss the 3-step locally-negative chain (got {} net={:+.2}d)",
            rep_d2.verdict.short_name, rep_d2.verdict.net_div
        );
        assert_ne!(
            rep_d4.verdict.badge, "STOP",
            "Depth 4 must discover the 3-step locally-negative chain and beat STOP (slot={}, P={}/S={}, states={}, depth={}, alts={:?}, warnings={:?})",
            rep_d4.slot_key,
            rep_d4.prefixes,
            rep_d4.suffixes,
            rep_d4.policy_states_explored,
            rep_d4.search_depth_reached,
            rep_d4.alternatives.iter().map(|m| (&m.move_id, &m.badge, m.net_div)).collect::<Vec<_>>(),
            rep_d4.warnings,
        );
        assert!(
            rep_d4.verdict.net_div > 5.0,
            "Depth 4 multi-step net must be strongly positive, got {:+.2}d",
            rep_d4.verdict.net_div
        );
        assert!(
            rep_d4.search_depth_reached >= 3,
            "expected search_depth_reached >= 3, got {}",
            rep_d4.search_depth_reached
        );
        assert!(
            rep_d4.policy_states_explored >= 4,
            "expected policy_states_explored >= 4, got {}",
            rep_d4.policy_states_explored
        );
        assert!(
            rep_d4
                .verdict
                .plan_steps
                .iter()
                .any(|s| s.contains("->")),
            "expected multi-step chain arrow in plan_steps, got {:?}",
            rep_d4.verdict.plan_steps
        );
    }
}
