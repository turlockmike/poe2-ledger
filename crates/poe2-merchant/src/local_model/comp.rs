//! Offline Comp-Bracketing, Socket-Tier Equivalence (`Artificer's Orb` rule), recency-weighted
//! `+1S` Exceptional support counting, cross-base preference, and sparse-Magic/Normal floor
//! prevention for [`super::SlotFactorModel`].
//!
//! Extracted from `local_model.rs` so all Comp-Bracketing helpers stay concise (`<= 120` lines
//! per function, `<= 6` parameters, zero `#[allow(...)]`, `#![forbid(unsafe_code)]`).

use super::comp_policy::{
    CompQueryContext, exc_proto_fresh_weight, is_primary_defence_or_dps_feat, proto_recency_weight,
};
pub use super::comp_policy::is_exceptional_socket_tier;
use super::{
    COMP_EXTRA_POS_LIFT_CEIL_THRESH, CompBracketConfig, CompRecencyMode, GBDT_MIN_SAMPLES,
    LOCAL_MODEL_COMP_BRACKET_K, MIN_BASE_EX, SlotFactorModel, effective_epd,
    is_gbdt_header_or_rarity_feature, median_sorted, round_4dp, with_ascii_lower,
};
use crate::gbdt::{GBDT_AFFIX_COUNT_FEAT, GBDT_EXC_SOCKETS_FEAT};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::OnceLock;

/// Minimum number of exact same-base prototypes inside the active socket tier before cross-base
/// mismatch distance penalty strengthens from `0.08` to `0.75` (Fix 9F).
const SAME_BASE_STRONG_PREF_MIN_PROTOS: usize = 8;
const CROSS_BASE_PENALTY_FALLBACK: f32 = 0.08;
const CROSS_BASE_PENALTY_STRONG: f32 = 0.75;

/// Compact training-fold market listing prototype retained per slot in `local_factor_model.json`
/// for instant (`< 0.5ms`) offline Comp-Bracketing & Item-vs-Comp dominance adjustment (`k81`/`k83`).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct CompPrototype {
    pub base_type_id: u16,
    /// Ask-staleness-cleared price in log-Exalted (`ln(P_clear)`).
    pub ln_clear_ex: f32,
    /// Training-fold model's own base prediction `f_hat(c)` in log-Exalted.
    pub model_ln_ex: f32,
    /// Sum of learned marginal log-mults (`sum_j lm_j(c)`).
    pub total_score: f32,
    /// Time-decayed training sample weight (`ex.sample_weight`, matching GBDT recency weighting).
    #[serde(default = "default_proto_weight")]
    pub sample_weight: f32,
    /// Listing observation timestamp (`listing.indexed`, fallback `ingested_at_utc`) in UTC epoch seconds.
    #[serde(default)]
    pub observed_epoch_s: u64,
    /// Sparse `(comp_feature_vocab_idx, learned_log_mult)` pairs (`|lm| >= 0.05` plus zero-weight
    /// physical Exceptional / non-Rare structural markers), sorted by `u16` index.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub val_feats: Vec<(u16, f32)>,
}

fn default_proto_weight() -> f32 {
    1.0
}

/// Explainable offline Comp-Bracketing summary (`Floor` / `Near` / `Ceiling`) surfaced on
/// [`super::LocalModelPrediction`] and [`crate::v3_pricer::V3PriceVerdict`].
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct CompBracketSummary {
    pub bracket_div: f64,
    pub n_floor: usize,
    pub n_near: usize,
    pub n_ceiling: usize,
    /// Subset of `n_ceiling` prototypes flagged strictly stronger due to unpaid extra affixes
    /// absent from the query (`extra_pos_lift >= 0.65` or sparse `<= 2`-mod vs `4+`-mod comp),
    /// distinguishing bare-target extrapolation from same-mod higher-roll comps.
    #[serde(default)]
    pub n_unpaid_mod_ceiling: usize,
    /// Number of non-Rare (`Normal`/`Magic`) prototypes included in the `top_k` bracket.
    #[serde(default)]
    pub n_non_rare_comps: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub floor_min_div: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub floor_max_div: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub near_min_div: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub near_max_div: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ceiling_min_div: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ceiling_max_div: Option<f64>,
    pub mean_dist: f64,
}

pub(super) struct CompLookupIndex {
    pub(super) vocab_len: usize,
    pub(super) base_len: usize,
    pub(super) proto_len: usize,
    pub(super) feat_by_lower: HashMap<String, u16>,
    pub(super) base_by_lower: HashMap<String, u16>,
    pub(super) is_primary_def: Vec<bool>,
    pub(super) is_affix_feat: Vec<bool>,
    pub(super) exc_sock_fid: Option<u16>,
    pub(super) exc_marker_fid: Option<u16>,
    pub(super) affix_count_fid: Option<u16>,
    pub(super) magic_fid: Option<u16>,
    pub(super) normal_fid: Option<u16>,
    pub(super) max_proto_ts: u64,
    pub(super) exc_fresh_count_at_max_ts: f64,
}

impl CompLookupIndex {
    #[inline]
    pub(super) fn proto_is_exceptional(&self, proto: &CompPrototype) -> bool {
        self.exc_sock_fid
            .is_some_and(|fid| proto.val_feats.binary_search_by_key(&fid, |&(id, _)| id).is_ok())
            || self.exc_marker_fid
                .is_some_and(|fid| proto.val_feats.binary_search_by_key(&fid, |&(id, _)| id).is_ok())
    }

    #[inline]
    pub(super) fn proto_is_non_rare(&self, proto: &CompPrototype) -> bool {
        self.magic_fid
            .is_some_and(|fid| proto.val_feats.binary_search_by_key(&fid, |&(id, _)| id).is_ok())
            || self.normal_fid
                .is_some_and(|fid| proto.val_feats.binary_search_by_key(&fid, |&(id, _)| id).is_ok())
    }
}

#[derive(Default)]
pub(super) struct LazyCompIndex(pub(super) OnceLock<CompLookupIndex>);

impl Clone for LazyCompIndex {
    fn clone(&self) -> Self {
        Self(OnceLock::new())
    }
}

impl PartialEq for LazyCompIndex {
    fn eq(&self, _other: &Self) -> bool {
        true
    }
}

impl std::fmt::Debug for LazyCompIndex {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("LazyCompIndex(..)")
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum SocketTierFilter {
    Any,
    NonExceptionalOnly,
    ExceptionalOnly,
}

struct PreparedQuery {
    val_feats: Vec<(u16, f32)>,
    top3_ids: [u16; 3],
    top3_len: usize,
    unmatched_sq: f32,
    base_id: Option<u16>,
    is_exc_sockets: bool,
    is_non_rare: bool,
    eff_q_affix: usize,
}

fn prepare_comp_query(
    idx: &CompLookupIndex,
    base_type: &str,
    q_feats_lm: &[(&str, f64)],
    q_ctx: CompQueryContext,
) -> PreparedQuery {
    let mut val_feats: Vec<(u16, f32)> = Vec::with_capacity(q_feats_lm.len());
    let mut unmatched: Vec<(bool, f32)> = Vec::new();
    let (mut inferred_non_rare, mut inferred_exc) = (q_ctx.is_non_rare, false);
    for &(mk, lm) in q_feats_lm {
        if mk.eq_ignore_ascii_case("Item Rarity: Magic") || mk.eq_ignore_ascii_case("Item Rarity: Normal") {
            inferred_non_rare = true;
        }
        if mk.eq_ignore_ascii_case("Rune Sockets: #") || mk == GBDT_EXC_SOCKETS_FEAT {
            inferred_exc = true;
        }
        if mk == GBDT_AFFIX_COUNT_FEAT {
            continue;
        }
        if !lm.is_finite() || lm.abs() < 0.05 {
            continue;
        }
        let fid_opt = with_ascii_lower(mk, |low| idx.feat_by_lower.get(low).copied());
        if let Some(fid) = fid_opt {
            let lm_f = lm as f32;
            if let Some(slot) = val_feats.iter_mut().find(|(id, _)| *id == fid) {
                slot.1 += lm_f;
            } else {
                val_feats.push((fid, lm_f));
            }
        } else {
            unmatched.push((is_primary_defence_or_dps_feat(mk), lm as f32));
        }
    }
    val_feats.sort_unstable_by_key(|&(id, _)| id);

    let mut cands: Vec<(f32, Option<u16>, usize)> =
        Vec::with_capacity(val_feats.len() + unmatched.len());
    for &(fid, lm_f) in &val_feats {
        if !idx.is_primary_def.get(fid as usize).copied().unwrap_or(false) {
            cands.push((lm_f.abs(), Some(fid), 0));
        }
    }
    for (ui, &(is_def, lm_f)) in unmatched.iter().enumerate() {
        if !is_def {
            cands.push((lm_f.abs(), None, ui));
        }
    }
    cands.sort_by(|a, b| {
        b.0.total_cmp(&a.0)
            .then_with(|| a.1.cmp(&b.1))
            .then_with(|| a.2.cmp(&b.2))
    });

    let mut top3_ids: [u16; 3] = [u16::MAX; 3];
    let mut top3_len = 0usize;
    let mut top3_u: [usize; 3] = [usize::MAX; 3];
    let mut top3_u_len = 0usize;
    for &(_, fid_opt, ui) in cands.iter().take(3) {
        if let Some(fid) = fid_opt {
            if top3_len < 3 {
                top3_ids[top3_len] = fid;
                top3_len += 1;
            }
        } else if top3_u_len < 3 {
            top3_u[top3_u_len] = ui;
            top3_u_len += 1;
        }
    }
    let top3_u_slice = &top3_u[..top3_u_len];
    let mut unmatched_sq: f32 = 0.0;
    for (ui, &(is_def, lm_f)) in unmatched.iter().enumerate() {
        let w = if is_def {
            2.56_f32
        } else if top3_u_slice.contains(&ui) {
            1.0_f32
        } else {
            0.10_f32
        };
        unmatched_sq += w * lm_f * lm_f;
    }

    let base_id = with_ascii_lower(base_type.trim(), |low| idx.base_by_lower.get(low).copied());
    let is_exc_sockets = q_ctx.is_exc_sockets.unwrap_or_else(|| {
        inferred_exc
            || idx
                .exc_sock_fid
                .is_some_and(|fid| val_feats.binary_search_by_key(&fid, |&(id, _)| id).is_ok())
    });

    let counted_q_affix = val_feats
        .iter()
        .filter(|&&(qid, _)| idx.is_affix_feat.get(qid as usize).copied().unwrap_or(false))
        .count();
    let eff_q_affix = q_ctx.explicit_affix_count.unwrap_or(counted_q_affix);

    PreparedQuery {
        val_feats, top3_ids, top3_len, unmatched_sq, base_id, is_exc_sockets,
        is_non_rare: inferred_non_rare, eff_q_affix,
    }
}

fn resolve_socket_tier_and_base_penalty(
    idx: &CompLookupIndex,
    protos: &[CompPrototype],
    pq: &PreparedQuery,
    max_observed_ts: Option<u64>,
    n_eligible: usize,
) -> (SocketTierFilter, usize, f32) {
    let has_exc_vocab = idx.exc_sock_fid.is_some() || idx.exc_marker_fid.is_some();
    let (mut exc_cnt, mut non_exc_cnt) = (0usize, 0usize);
    let (mut exc_same_base, mut non_exc_same_base, mut any_same_base) = (0usize, 0usize, 0usize);

    for proto in protos {
        if max_observed_ts.is_some_and(|cap| proto.observed_epoch_s > cap) {
            continue;
        }
        let is_same_base = pq.base_id == Some(proto.base_type_id);
        any_same_base += usize::from(is_same_base);
        if has_exc_vocab && idx.proto_is_exceptional(proto) {
            exc_cnt += 1;
            exc_same_base += usize::from(is_same_base);
        } else {
            non_exc_cnt += 1;
            non_exc_same_base += usize::from(is_same_base);
        }
    }

    let (filter, eff_eligible, same_base_in_tier) = if !has_exc_vocab {
        (SocketTierFilter::Any, n_eligible, any_same_base)
    } else if !pq.is_exc_sockets && non_exc_cnt >= 4 {
        (SocketTierFilter::NonExceptionalOnly, non_exc_cnt, non_exc_same_base)
    } else if pq.is_exc_sockets && exc_cnt >= 4 {
        (SocketTierFilter::ExceptionalOnly, exc_cnt, exc_same_base)
    } else {
        (SocketTierFilter::Any, n_eligible, any_same_base)
    };
    let cross_base_penalty = if same_base_in_tier >= SAME_BASE_STRONG_PREF_MIN_PROTOS {
        CROSS_BASE_PENALTY_STRONG
    } else {
        CROSS_BASE_PENALTY_FALLBACK
    };
    (filter, eff_eligible, cross_base_penalty)
}

struct ScoredComp {
    dist: f32,
    p_idx: usize,
    extra_pos_lift: f32,
    net_extra_lift: f32,
    bare_unpaid_discount: f32,
    forbid_upward_floor: bool,
    proto_is_non_rare: bool,
}

fn score_proto_distance(
    idx: &CompLookupIndex,
    pq: &PreparedQuery,
    q_model_f32: f32,
    p_idx: usize,
    proto: &CompPrototype,
    cross_base_penalty: f32,
) -> ScoredComp {
    let top3_slice = &pq.top3_ids[..pq.top3_len];
    let mut sq = pq.unmatched_sq;
    if pq.base_id != Some(proto.base_type_id) {
        sq += cross_base_penalty;
    }
    let scale_diff = q_model_f32 - proto.model_ln_ex;
    sq += 0.30_f32 * scale_diff * scale_diff;

    let mut qi = 0usize;
    let mut pi = 0usize;
    let mut extra_pos_log_lift = 0.0_f32;
    let mut query_unique_pos_log_lift = 0.0_f32;
    let mut p_affix_count = 0usize;
    let mut p_recorded_affix_count = 0usize;
    let q_slice = pq.val_feats.as_slice();
    let p_slice = proto.val_feats.as_slice();
    let weight_of = |fid: u16, check_top3: bool| -> f32 {
        if idx.is_primary_def.get(fid as usize).copied().unwrap_or(false) {
            2.56_f32
        } else if check_top3 && top3_slice.contains(&fid) {
            1.0_f32
        } else {
            0.10_f32
        }
    };
    while qi < q_slice.len() && pi < p_slice.len() {
        let (qid, qlm) = q_slice[qi];
        let (pid, plm) = p_slice[pi];
        if idx.affix_count_fid == Some(pid) {
            pi += 1;
            p_recorded_affix_count = plm.round().clamp(0.0, 12.0) as usize;
            continue;
        }
        let (fid, diff) = if qid == pid {
            qi += 1;
            pi += 1;
            if idx.is_affix_feat.get(qid as usize).copied().unwrap_or(false) {
                p_affix_count += 1;
            }
            (qid, qlm - plm)
        } else if qid < pid {
            qi += 1;
            if idx.is_affix_feat.get(qid as usize).copied().unwrap_or(false) && qlm > 0.0 {
                query_unique_pos_log_lift += qlm;
            }
            (qid, qlm)
        } else {
            pi += 1;
            if idx.is_affix_feat.get(pid as usize).copied().unwrap_or(false) {
                p_affix_count += 1;
                if plm > 0.0 {
                    extra_pos_log_lift += plm;
                }
            }
            (pid, -plm)
        };
        sq += weight_of(fid, true) * diff * diff;
    }
    while qi < q_slice.len() {
        let (qid, qlm) = q_slice[qi];
        qi += 1;
        if idx.is_affix_feat.get(qid as usize).copied().unwrap_or(false) && qlm > 0.0 {
            query_unique_pos_log_lift += qlm;
        }
        sq += weight_of(qid, true) * qlm * qlm;
    }
    while pi < p_slice.len() {
        let (pid, plm) = p_slice[pi];
        pi += 1;
        if idx.affix_count_fid == Some(pid) { p_recorded_affix_count = plm.round().clamp(0.0, 12.0) as usize; continue; }
        if idx.is_affix_feat.get(pid as usize).copied().unwrap_or(false) {
            p_affix_count += 1;
            if plm > 0.0 { extra_pos_log_lift += plm; }
        }
        sq += weight_of(pid, false) * plm * plm;
    }

    let eff_q_affix = pq.eff_q_affix;
    let eff_p_affix = p_recorded_affix_count.max(p_affix_count);
    let has_unpaid_extra_affixes = eff_q_affix <= 3 && eff_p_affix >= eff_q_affix + 2;
    let forbid_upward_floor = pq.is_non_rare || has_unpaid_extra_affixes;
    let net_extra_lift = (extra_pos_log_lift - query_unique_pos_log_lift).max(0.0);
    let eff_extra_lift = if has_unpaid_extra_affixes {
        net_extra_lift.max(COMP_EXTRA_POS_LIFT_CEIL_THRESH + 0.15)
    } else if eff_q_affix <= 3 || eff_p_affix > eff_q_affix {
        net_extra_lift
    } else {
        0.0
    };
    let bare_unpaid_discount = if has_unpaid_extra_affixes {
        net_extra_lift.max(0.28 * eff_p_affix.saturating_sub(eff_q_affix) as f32)
    } else {
        net_extra_lift
    };
    if eff_extra_lift >= COMP_EXTRA_POS_LIFT_CEIL_THRESH {
        let excess = eff_extra_lift - COMP_EXTRA_POS_LIFT_CEIL_THRESH;
        sq += 0.35_f32 * (excess + 0.25_f32) * (excess + 0.25_f32);
    }
    ScoredComp {
        dist: sq.sqrt(), p_idx, extra_pos_lift: eff_extra_lift, net_extra_lift,
        bare_unpaid_discount, forbid_upward_floor, proto_is_non_rare: idx.proto_is_non_rare(proto),
    }
}

fn aggregate_top_k_bracket(
    slot: &SlotFactorModel,
    top_k: &[ScoredComp],
    q_model_ln_ex: f64,
    ex_per_div: f64,
    cfg: CompBracketConfig,
    ref_eligible_non_rare_ac: (u64, usize, bool, usize),
) -> Option<(f64, CompBracketSummary)> {
    let (ref_ts, n_eligible, q_is_non_rare, eff_q_affix) = ref_eligible_non_rare_ac;
    let epd = effective_epd(ex_per_div);
    let eff_lambda = cfg.lambda.clamp(0.0, 1.50);
    let med_dist = f64::from(top_k[top_k.len() / 2].dist).max(0.35);
    let hl_eff = match cfg.recency {
        CompRecencyMode::FixedDays(hl) => hl.max(0.5),
        CompRecencyMode::AdaptiveDrift => {
            (7.0 * (-2.0 * f64::from(slot.slot_drift_abs).max(0.0)).exp()).clamp(1.5, 7.0)
        }
        CompRecencyMode::LegacySampleWeight => 0.0,
    };

    let n_non_rare_comps = top_k.iter().filter(|sc| sc.proto_is_non_rare).count();
    let apply_bare_unpaid = !q_is_non_rare || (eff_q_affix >= 1 && n_non_rare_comps == 0);
    let mut weighted_adj: Vec<(f64, f64)> = Vec::with_capacity(top_k.len());
    let (mut floor_lns, mut ceiling_lns, mut rare_clear_lns) = (Vec::new(), Vec::new(), Vec::new());
    let (mut w_sum, mut dist_sum) = (0.0_f64, 0.0_f64);
    let (mut n_floor, mut n_near, mut n_ceiling, mut n_unpaid_mod_ceiling) = (0, 0, 0, 0);
    let (mut floor_min, mut floor_max, mut near_min, mut near_max) = (None, None, None, None);
    let (mut ceiling_min, mut ceiling_max) = (None, None);

    let update_mm = |lo: &mut Option<f64>, hi: &mut Option<f64>, v: f64| {
        *lo = Some(lo.map_or(v, |prev| prev.min(v)));
        *hi = Some(hi.map_or(v, |prev| prev.max(v)));
    };

    for sc in top_k {
        let proto = &slot.comp_prototypes[sc.p_idx];
        let d = f64::from(sc.dist);
        let recency_w = proto_recency_weight(proto, cfg, ref_ts, hl_eff);
        let w = (recency_w * (-(d / med_dist)).exp()).max(1e-4);
        let (proto_model, proto_clear) = (f64::from(proto.model_ln_ex), f64::from(proto.ln_clear_ex));
        if !sc.proto_is_non_rare {
            rare_clear_lns.push(proto_clear);
        }
        let delta = q_model_ln_ex - proto_model;
        let is_stronger = sc.extra_pos_lift >= COMP_EXTRA_POS_LIFT_CEIL_THRESH;
        let unpaid_disc = if apply_bare_unpaid { sc.bare_unpaid_discount } else { sc.net_extra_lift };
        let eff_delta = if is_stronger {
            delta.min(-0.5 * f64::from(unpaid_disc))
        } else if sc.forbid_upward_floor {
            delta.min(0.0)
        } else {
            delta
        };
        let resid = (proto_clear - proto_model).clamp(-1.8, 1.8);
        let dom_shift = if cfg.tanh_scale.is_finite() && cfg.tanh_scale > 0.0 {
            cfg.tanh_scale * (eff_delta / cfg.tanh_scale).tanh()
        } else {
            eff_delta.clamp(-2.5, 2.5)
        };
        weighted_adj.push((proto_model + resid + eff_lambda * dom_shift, w));
        w_sum += w;
        dist_sum += d;

        let comp_div = round_4dp(proto_clear.exp() / epd);
        if is_stronger || delta < -0.18 {
            n_ceiling += 1;
            n_unpaid_mod_ceiling += usize::from(is_stronger);
            ceiling_lns.push(proto_clear);
            update_mm(&mut ceiling_min, &mut ceiling_max, comp_div);
        } else if !sc.forbid_upward_floor && delta > 0.18 {
            n_floor += 1;
            floor_lns.push(proto_clear);
            update_mm(&mut floor_min, &mut floor_max, comp_div);
        } else {
            n_near += 1;
            update_mm(&mut near_min, &mut near_max, comp_div);
        }
    }

    if w_sum <= 1e-12 || weighted_adj.is_empty() {
        return None;
    }
    let mut bounded_ln: f64 = weighted_adj.iter().map(|&(val, w)| val * w).sum::<f64>() / w_sum;
    if cfg.density_clamp && n_eligible >= GBDT_MIN_SAMPLES {
        if n_floor == 0 && n_near == 0 && !ceiling_lns.is_empty() {
            ceiling_lns.sort_by(f64::total_cmp);
            let ceil_cap = if apply_bare_unpaid && n_unpaid_mod_ceiling * 2 >= ceiling_lns.len() {
                ceiling_lns[ceiling_lns.len() / 4]
            } else {
                median_sorted(&ceiling_lns)
            };
            bounded_ln = bounded_ln.min(ceil_cap);
        } else if n_ceiling == 0 && n_near == 0 && !floor_lns.is_empty() {
            floor_lns.sort_by(f64::total_cmp);
            bounded_ln = bounded_ln.max(median_sorted(&floor_lns));
        }
    }
    // Fix 9C: When a `Rarity: Magic` / `Rarity: Normal` query has ZERO matching non-Rare comps in
    // `top_k`, never extrapolate above the same-slot/same-tier Rare bracket median.
    if q_is_non_rare && n_non_rare_comps == 0 && !rare_clear_lns.is_empty() {
        rare_clear_lns.sort_by(f64::total_cmp);
        bounded_ln = bounded_ln.min(median_sorted(&rare_clear_lns));
    }
    let ln_p_comp = bounded_ln.clamp(MIN_BASE_EX.ln(), 2_000_000.0_f64.ln());
    Some((
        ln_p_comp,
        CompBracketSummary {
            bracket_div: round_4dp(ln_p_comp.exp() / epd),
            n_floor, n_near, n_ceiling, n_unpaid_mod_ceiling, n_non_rare_comps,
            floor_min_div: floor_min, floor_max_div: floor_max,
            near_min_div: near_min, near_max_div: near_max,
            ceiling_min_div: ceiling_min, ceiling_max_div: ceiling_max,
            mean_dist: round_4dp(dist_sum / (top_k.len() as f64)),
        },
    ))
}

impl SlotFactorModel {
    pub(super) fn build_comp_lookup_index(&self) -> CompLookupIndex {
        let mut feat_by_lower = HashMap::with_capacity(self.comp_feature_vocab.len());
        let mut is_primary_def = Vec::with_capacity(self.comp_feature_vocab.len());
        let mut is_affix_feat = Vec::with_capacity(self.comp_feature_vocab.len());
        for (idx, fk) in self.comp_feature_vocab.iter().enumerate() {
            if let Ok(id) = u16::try_from(idx) {
                feat_by_lower.entry(fk.to_ascii_lowercase()).or_insert(id);
                is_primary_def.push(is_primary_defence_or_dps_feat(fk));
                is_affix_feat.push(!is_gbdt_header_or_rarity_feature(fk));
            }
        }
        let mut base_by_lower = HashMap::with_capacity(self.comp_base_types.len());
        for (idx, bt) in self.comp_base_types.iter().enumerate() {
            if let Ok(id) = u16::try_from(idx) {
                base_by_lower
                    .entry(bt.trim().to_ascii_lowercase())
                    .or_insert(id);
            }
        }
        let exc_sock_fid = feat_by_lower.get("rune sockets: #").copied();
        let exc_marker_fid = feat_by_lower.get(GBDT_EXC_SOCKETS_FEAT).copied();
        let affix_count_fid = feat_by_lower.get(GBDT_AFFIX_COUNT_FEAT).copied();
        let magic_fid = feat_by_lower.get("item rarity: magic").copied();
        let normal_fid = feat_by_lower.get("item rarity: normal").copied();
        let max_proto_ts = self.comp_prototypes.iter().map(|p| p.observed_epoch_s).max().unwrap_or(0);
        let mut idx = CompLookupIndex {
            vocab_len: self.comp_feature_vocab.len(), base_len: self.comp_base_types.len(), proto_len: self.comp_prototypes.len(),
            feat_by_lower, base_by_lower, is_primary_def, is_affix_feat,
            exc_sock_fid, exc_marker_fid, affix_count_fid, magic_fid, normal_fid,
            max_proto_ts, exc_fresh_count_at_max_ts: 0.0,
        };
        idx.exc_fresh_count_at_max_ts = self
            .comp_prototypes
            .iter()
            .filter(|proto| idx.proto_is_exceptional(proto))
            .map(|proto| exc_proto_fresh_weight(proto.observed_epoch_s, max_proto_ts))
            .sum();
        idx
    }

    /// Recency-weighted effective count of training-fold `+1S` Exceptional prototypes relative to
    /// deterministic `ref_ts` (cached `O(1)` when `max_observed_ts` is `None` and
    /// `model_updated_ts <= max_proto_ts`). Includes `Astrid's Creativity` `+1S` prototypes.
    pub fn exc_socket_effective_fresh_count(
        &self,
        max_observed_ts: Option<u64>,
        model_updated_ts: u64,
    ) -> f64 {
        if self.comp_prototypes.is_empty() {
            return 0.0;
        }
        let cached = self.comp_idx.0.get_or_init(|| self.build_comp_lookup_index());
        let owned_fallback;
        let idx = if cached.vocab_len == self.comp_feature_vocab.len()
            && cached.base_len == self.comp_base_types.len()
            && cached.proto_len == self.comp_prototypes.len()
        {
            cached
        } else {
            owned_fallback = self.build_comp_lookup_index();
            &owned_fallback
        };
        if max_observed_ts.is_none() && model_updated_ts <= idx.max_proto_ts {
            return idx.exc_fresh_count_at_max_ts;
        }
        let ref_ts = max_observed_ts.unwrap_or_else(|| model_updated_ts.max(idx.max_proto_ts));
        self.comp_prototypes
            .iter()
            .filter(|proto| {
                !max_observed_ts.is_some_and(|cap| proto.observed_epoch_s > cap)
                    && idx.proto_is_exceptional(proto)
            })
            .map(|proto| exc_proto_fresh_weight(proto.observed_epoch_s, ref_ts))
            .sum()
    }

    /// Fast `< 0.5ms` offline Comp-Bracketing & Item-vs-Comp dominance prediction (`k81`/`k83`).
    pub fn predict_comp_bracket(
        &self,
        base_type: &str,
        q_model_ln_ex: f64,
        q_feats_lm: &[(&str, f64)],
        ex_per_div: f64,
        lambda: f64,
    ) -> Option<(f64, CompBracketSummary)> {
        let cfg = CompBracketConfig {
            lambda,
            ..CompBracketConfig::default()
        };
        self.predict_comp_bracket_with_config(
            base_type,
            q_model_ln_ex,
            q_feats_lm,
            ex_per_div,
            cfg,
            None,
        )
    }

    /// Upgraded future-generalizing Comp-Bracketing (`k83`) with bidirectional PoE2 1.0
    /// socket-tier isolation (`0S..=normal_max_sockets` equivalence vs `+1S` Exceptional).
    pub fn predict_comp_bracket_with_config(
        &self,
        base_type: &str,
        q_model_ln_ex: f64,
        q_feats_lm: &[(&str, f64)],
        ex_per_div: f64,
        cfg: CompBracketConfig,
        max_observed_ts: Option<u64>,
    ) -> Option<(f64, CompBracketSummary)> {
        self.predict_comp_bracket_with_context(
            base_type,
            q_model_ln_ex,
            q_feats_lm,
            ex_per_div,
            (cfg, max_observed_ts),
            CompQueryContext::default(),
        )
    }

    /// Full Comp-Bracketing entry point accepting explicit [`CompQueryContext`] so rarity
    /// (`Normal`/`Magic`), physical `+1S` Exceptional status, and explicit affix counts are
    /// preserved even when feature log-multipliers fall below `0.05`.
    pub fn predict_comp_bracket_with_context(
        &self,
        base_type: &str,
        q_model_ln_ex: f64,
        q_feats_lm: &[(&str, f64)],
        ex_per_div: f64,
        cfg_and_ts: (CompBracketConfig, Option<u64>),
        q_ctx: CompQueryContext,
    ) -> Option<(f64, CompBracketSummary)> {
        let (cfg, max_observed_ts) = cfg_and_ts;
        if self.comp_prototypes.len() < 4 || !q_model_ln_ex.is_finite() {
            return None;
        }
        let mut n_eligible = 0usize;
        let mut max_proto_ts = 0u64;
        for proto in &self.comp_prototypes {
            if max_observed_ts.is_some_and(|cap| proto.observed_epoch_s > cap) {
                continue;
            }
            n_eligible += 1;
            max_proto_ts = max_proto_ts.max(proto.observed_epoch_s);
        }
        if n_eligible < 4 {
            return None;
        }
        let ref_ts = max_observed_ts.unwrap_or(max_proto_ts);

        let cached = self.comp_idx.0.get_or_init(|| self.build_comp_lookup_index());
        let owned_fallback;
        let idx = if cached.vocab_len == self.comp_feature_vocab.len()
            && cached.base_len == self.comp_base_types.len()
            && cached.proto_len == self.comp_prototypes.len()
        {
            cached
        } else {
            owned_fallback = self.build_comp_lookup_index();
            &owned_fallback
        };

        let pq = prepare_comp_query(idx, base_type, q_feats_lm, q_ctx);
        let (sock_filter, eff_eligible, cross_base_penalty) =
            resolve_socket_tier_and_base_penalty(idx, &self.comp_prototypes, &pq, max_observed_ts, n_eligible);
        let k_max = (eff_eligible / 4)
            .clamp(4, LOCAL_MODEL_COMP_BRACKET_K)
            .min(eff_eligible);
        let q_model_f32 = q_model_ln_ex as f32;
        let mut top_k: Vec<ScoredComp> = Vec::with_capacity(k_max + 1);
        let mut worst_dist = f32::INFINITY;

        for (p_idx, proto) in self.comp_prototypes.iter().enumerate() {
            if max_observed_ts.is_some_and(|cap| proto.observed_epoch_s > cap) {
                continue;
            }
            if sock_filter != SocketTierFilter::Any {
                let proto_is_exc = idx.proto_is_exceptional(proto);
                let skip = match sock_filter {
                    SocketTierFilter::NonExceptionalOnly => proto_is_exc,
                    SocketTierFilter::ExceptionalOnly => !proto_is_exc,
                    SocketTierFilter::Any => false,
                };
                if skip {
                    continue;
                }
            }
            let sc = score_proto_distance(idx, &pq, q_model_f32, p_idx, proto, cross_base_penalty);
            if top_k.len() < k_max || sc.dist < worst_dist {
                let pos = top_k.partition_point(|existing| existing.dist <= sc.dist);
                top_k.insert(pos, sc);
                if top_k.len() > k_max {
                    top_k.pop();
                }
                if top_k.len() == k_max {
                    worst_dist = top_k[k_max - 1].dist;
                }
            }
        }
        if top_k.is_empty() {
            return None;
        }
        aggregate_top_k_bracket(
            self,
            &top_k,
            q_model_ln_ex,
            ex_per_div,
            cfg,
            (ref_ts, n_eligible, pq.is_non_rare, pq.eff_q_affix),
        )
    }
}
