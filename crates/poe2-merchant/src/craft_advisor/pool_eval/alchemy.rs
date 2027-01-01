//! Stratified Patch 0.5/1.0 `Orb of Alchemy` (and optional `Sinistral / Dextral Alchemy` Omen)
//! pool evaluator (`craft_advisor::pool_eval::alchemy`).
//!
//! Uses exact without-replacement family probabilities to stratify up to `K = 4` distinct-family
//! chase Prefixes and `K = 4` distinct-family chase Suffixes alongside an exact `Double-Top`
//! synergy outcome and exact Residual Top / Mid / Miss buckets summing strictly to `1.0000`.
//! Zero hardcoded slot/mod lists and zero EV inflation; preserves `!is_hit` on `Mid` and `Miss`
//! so `NormalBase` no-arbitrage guards continue protecting liquid white gear bases.

#![forbid(unsafe_code)]

use super::stratify::{
    pick_conservative_mid_pair_idx, pick_tail_median_lower_rep_filtered,
    representative_bucket_entry, representative_bucket_entry_filtered,
    representative_bucket_entry_idx,
};
use super::{
    Desecrated, ExactPoolEval, ModOddsEntry, ScoredPoolMod, SingleSideSummary, build_scored_pool,
    eval_same_side_two_mod, finalize_family_odds, pool_family_key, push_weighted_family_odds,
    round_4dp, short_snippet, summarize_single_side_for_pair,
};
use crate::craft_advisor::moves::CandidateOutcome;
use crate::craft_advisor::synth::strip_unfractured_mods_and_add_with_sides;
use crate::local_model::{LocalFactorModel, ModelOverridesFile};
use poe2_craft_solver::estimates::SIDE_BY_WEIGHT;
use poe2_craft_solver::{Estimate, ParsedItem, Poe2Db};
use std::collections::{HashMap, HashSet};

/// Maximum distinct-family chase entries stratified individually per side (`Prefix` / `Suffix`).
const ALCHEMY_TOP_K: usize = 4;

pub(super) struct AlchemyEvalCtx<'a> {
    pub parsed: &'a ParsedItem,
    pub item_text: &'a str,
    pub omen_side: Option<&'a str>,
    pub verb_label: &'a str,
    pub pdb: &'a Poe2Db,
    pub model: &'a LocalFactorModel,
    pub overrides: &'a ModelOverridesFile,
    pub root_unified_div: f64,
}

struct ChaseSideEntry {
    prob: f64,
    mods: Vec<String>,
    in_top: bool,
}

struct AlchemySideSummary {
    pool_size: usize,
    exp_mult: f64,
    p_top_resid: f64,
    p_mid_resid: f64,
    p_miss: f64,
    chase: Vec<ChaseSideEntry>,
    rep_top: Vec<String>,
    rep_mid: Vec<String>,
    rep_miss: Vec<String>,
    family_odds: Vec<(String, ModOddsEntry)>,
    estimates: Vec<&'static Estimate>,
}

struct RawChaseCandidate {
    fam_key: String,
    chase_weight: f64,
    rep_text: String,
    in_top: bool,
}

fn extend_with_distinct_third(
    pair: Option<(String, String)>,
    preferred_idxs: &[usize],
    fallback: &[(ScoredPoolMod, f64)],
) -> Vec<String> {
    let Some((a, b)) = pair else {
        return Vec::new();
    };
    let mut out = vec![a.clone(), b.clone()];
    let find_fam = |txt: &str| -> String {
        fallback
            .iter()
            .find(|(m, _)| m.text == txt)
            .map(|(m, _)| pool_family_key(m))
            .unwrap_or_else(|| txt.to_ascii_lowercase())
    };
    let fa = find_fam(&a);
    let fb = find_fam(&b);
    let keep = |m: &ScoredPoolMod| {
        let k = pool_family_key(m);
        k != fa && k != fb
    };
    if let Some(c) = representative_bucket_entry_filtered(fallback, Some(preferred_idxs), keep)
        .or_else(|| representative_bucket_entry_filtered(fallback, None, keep))
        .map(|m| m.text.clone())
    {
        out.push(c);
    }
    out
}

/// Select up to [`ALCHEMY_TOP_K`] distinct-family chase candidates from `sp.top_idxs` first;
/// only if `sp.top_idxs` contains fewer than `ALCHEMY_TOP_K` families, fill remaining slots from
/// the highest-value single tier per distinct family in `sp.mid_idxs`.
///
/// Because `mid_idxs` entries are only added when 100% of `top_idxs` families are already
/// selected, the disjoint sequential events `E_1..E_k` partition strictly inside `Top` (when all
/// come from `top_idxs`) or strictly inside `Top` + `Mid` with zero overlap!
fn select_chase_candidates(sp: &SingleSideSummary) -> Vec<RawChaseCandidate> {
    let mut top_by_fam: HashMap<String, (f64, Vec<usize>, f64)> = HashMap::new();
    for &idx in &sp.top_idxs {
        let m = &sp.dist[idx].0;
        let w = m.weight.max(0.0);
        if w <= 0.0 {
            continue;
        }
        let fk = pool_family_key(m);
        top_by_fam
            .entry(fk)
            .and_modify(|(cw, idxs, max_v)| {
                *cw += w;
                idxs.push(idx);
                if m.est_value_div > *max_v {
                    *max_v = m.est_value_div;
                }
            })
            .or_insert_with(|| (w, vec![idx], m.est_value_div));
    }

    let mut chosen: Vec<RawChaseCandidate> = Vec::with_capacity(ALCHEMY_TOP_K);
    let mut top_list: Vec<(String, f64, Vec<usize>, f64)> = top_by_fam
        .into_iter()
        .map(|(fk, (cw, idxs, max_v))| (fk, cw, idxs, max_v))
        .collect();
    top_list.sort_by(|a, b| {
        b.3.total_cmp(&a.3)
            .then_with(|| b.1.total_cmp(&a.1))
            .then_with(|| a.0.cmp(&b.0))
    });
    for (fk, cw, idxs, _max_v) in top_list.into_iter().take(ALCHEMY_TOP_K) {
        if let Some(rep) = representative_bucket_entry_idx(&sp.dist, &idxs) {
            chosen.push(RawChaseCandidate {
                fam_key: fk,
                chase_weight: cw,
                rep_text: rep.text.clone(),
                in_top: true,
            });
        }
    }

    if chosen.len() < ALCHEMY_TOP_K {
        let used_fams: HashSet<String> = chosen.iter().map(|c| c.fam_key.clone()).collect();
        let mut mid_best: HashMap<String, usize> = HashMap::new();
        for &idx in &sp.mid_idxs {
            let m = &sp.dist[idx].0;
            if m.weight <= 0.0 {
                continue;
            }
            let fk = pool_family_key(m);
            if used_fams.contains(&fk) {
                continue;
            }
            mid_best
                .entry(fk)
                .and_modify(|best_i| {
                    let cur = &sp.dist[*best_i].0;
                    if m.est_value_div > cur.est_value_div
                        || ((m.est_value_div - cur.est_value_div).abs() <= 1e-9
                            && m.weight > cur.weight)
                    {
                        *best_i = idx;
                    }
                })
                .or_insert(idx);
        }
        let mut mid_list: Vec<(String, usize)> = mid_best.into_iter().collect();
        mid_list.sort_by(|a, b| {
            let ma = &sp.dist[a.1].0;
            let mb = &sp.dist[b.1].0;
            mb.est_value_div
                .total_cmp(&ma.est_value_div)
                .then_with(|| mb.weight.total_cmp(&ma.weight))
                .then_with(|| a.0.cmp(&b.0))
        });
        let mid_take = mid_list
            .len()
            .saturating_sub(1)
            .min(ALCHEMY_TOP_K.saturating_sub(chosen.len()));
        for (fk, idx) in mid_list.into_iter().take(mid_take) {
            let m = &sp.dist[idx].0;
            chosen.push(RawChaseCandidate {
                fam_key: fk,
                chase_weight: m.weight.max(0.0),
                rep_text: m.text.clone(),
                in_top: false,
            });
        }
    }
    chosen
}

/// Exact disjoint sequential probabilities `P(E_i)` for `i = 0..cands.len()` across `add_count`
/// without-replacement family draws (`E_i` = "at least one draw lands in `C_i` AND no draw lands
/// in `C_0..C_{i-1}`"). Pairwise disjoint with exact total `sum P(E_i) <= 1.0`.
fn exact_disjoint_chase_probs(
    sp: &SingleSideSummary,
    cands: &[RawChaseCandidate],
    add_count: u8,
) -> Vec<f64> {
    if cands.is_empty() || add_count == 0 {
        return Vec::new();
    }
    let mut fam_weights: HashMap<String, f64> = HashMap::new();
    for (m, _) in &sp.dist {
        let w = m.weight.max(0.0);
        if w > 0.0 {
            *fam_weights.entry(pool_family_key(m)).or_insert(0.0) += w;
        }
    }
    let total_w: f64 = fam_weights.values().sum();
    if total_w <= 1e-12 {
        return vec![0.0; cands.len()];
    }
    if add_count == 1 || fam_weights.len() < 2 {
        return cands
            .iter()
            .map(|c| (c.chase_weight / total_w).clamp(0.0, 1.0))
            .collect();
    }

    let mut probs = Vec::with_capacity(cands.len());
    let fams_vec: Vec<(String, f64)> = fam_weights.iter().map(|(k, &v)| (k.clone(), v)).collect();

    for (i, ci) in cands.iter().enumerate() {
        let wi = ci.chase_weight;
        let wf_i = fam_weights.get(&ci.fam_key).copied().unwrap_or(wi);
        let rem_i = (total_w - wf_i).max(0.0);
        if wi <= 0.0 || rem_i <= 1e-12 {
            probs.push(0.0);
            continue;
        }
        let prior_chase_w: f64 = cands[..i].iter().map(|c| c.chase_weight).sum();
        let p_draw1 = (wi / total_w) * ((rem_i - prior_chase_w).max(0.0) / rem_i);

        let mut p_draw2 = 0.0_f64;
        for (gk, wg) in &fams_vec {
            if gk == &ci.fam_key {
                continue;
            }
            let rem_g = total_w - *wg;
            if rem_g <= 1e-12 {
                continue;
            }
            let prior_c = cands[..i]
                .iter()
                .find(|c| &c.fam_key == gk)
                .map_or(0.0, |c| c.chase_weight);
            let avail_g = (*wg - prior_c).max(0.0);
            if avail_g > 0.0 {
                p_draw2 += (avail_g / total_w) * (wi / rem_g);
            }
        }
        let p2 = (p_draw1 + p_draw2).clamp(0.0, 1.0);
        if add_count == 2 || fams_vec.len() < 3 {
            probs.push(p2);
            continue;
        }
        // Exact 3rd-draw incremental hit probability given draws 1 & 2 both missed `C_0..C_i`.
        let mut p_draw3 = 0.0_f64;
        for (a_idx, (ak, wa)) in fams_vec.iter().enumerate() {
            if ak == &ci.fam_key {
                continue;
            }
            let rem_a = total_w - *wa;
            if rem_a <= 1e-12 {
                continue;
            }
            let prior_a = cands[..i]
                .iter()
                .find(|c| &c.fam_key == ak)
                .map_or(0.0, |c| c.chase_weight);
            let avail_a = (*wa - prior_a).max(0.0);
            if avail_a <= 0.0 {
                continue;
            }
            for (b_idx, (bk, wb)) in fams_vec.iter().enumerate() {
                if b_idx == a_idx || bk == &ci.fam_key {
                    continue;
                }
                let rem_ab = rem_a - *wb;
                if rem_ab <= 1e-12 {
                    continue;
                }
                let prior_b = cands[..i]
                    .iter()
                    .find(|c| &c.fam_key == bk)
                    .map_or(0.0, |c| c.chase_weight);
                let avail_b = (*wb - prior_b).max(0.0);
                if avail_b > 0.0 {
                    p_draw3 += (avail_a / total_w) * (avail_b / rem_a) * (wi / rem_ab);
                }
            }
        }
        probs.push((p2 + p_draw3).clamp(0.0, 1.0));
    }
    probs
}

/// Build the concrete `add_count`-mod list for a single chase hit `cand` paired with conservative
/// lower-median distinct-family companion mod(s) from the non-chase pool.
fn build_chase_side_mods(
    sp: &SingleSideSummary,
    cand: &RawChaseCandidate,
    add_count: u8,
    p_mid: f64,
    p_miss: f64,
) -> Vec<String> {
    if add_count <= 1 {
        return vec![cand.rep_text.clone()];
    }
    let (primary, secondary) = if p_mid >= p_miss {
        (&sp.mid_idxs, &sp.miss_idxs)
    } else {
        (&sp.miss_idxs, &sp.mid_idxs)
    };
    let all_idxs: Vec<usize> = (0..sp.dist.len()).collect();
    let comp = pick_tail_median_lower_rep_filtered(&sp.dist, primary, |m| {
        pool_family_key(m) != cand.fam_key
    })
    .or_else(|| {
        pick_tail_median_lower_rep_filtered(&sp.dist, secondary, |m| {
            pool_family_key(m) != cand.fam_key
        })
    })
    .or_else(|| {
        pick_tail_median_lower_rep_filtered(&sp.dist, &all_idxs, |m| {
            pool_family_key(m) != cand.fam_key
        })
    });
    let Some(comp_m) = comp else {
        return vec![cand.rep_text.clone()];
    };
    if add_count == 2 {
        return vec![cand.rep_text.clone(), comp_m.text.clone()];
    }
    extend_with_distinct_third(
        Some((cand.rep_text.clone(), comp_m.text.clone())),
        &sp.miss_idxs,
        &sp.dist,
    )
}

struct SideBucketSummary {
    pool_size: usize,
    exp_mult: f64,
    p_top: f64,
    p_mid: f64,
    p_miss: f64,
    rep_top: Vec<String>,
    rep_mid: Vec<String>,
    rep_miss: Vec<String>,
    family_odds: Vec<(String, ModOddsEntry)>,
    estimates: Vec<&'static Estimate>,
    eff_draws: u8,
}

fn single_draw_bucket_summary(sp: &SingleSideSummary) -> SideBucketSummary {
    let pick_one = |idxs: &[usize]| -> Vec<String> {
        representative_bucket_entry_idx(&sp.dist, idxs)
            .or_else(|| representative_bucket_entry(&sp.dist))
            .map(|m| vec![m.text.clone()])
            .unwrap_or_default()
    };
    let rep_mid = super::stratify::pick_tail_median_lower_rep(&sp.dist, &sp.mid_idxs)
        .or_else(|| representative_bucket_entry(&sp.dist))
        .map(|m| vec![m.text.clone()])
        .unwrap_or_default();
    SideBucketSummary {
        pool_size: sp.pool_size,
        exp_mult: sp.exp_mult,
        p_top: sp.p_top,
        p_mid: sp.p_mid,
        p_miss: sp.p_miss,
        rep_top: pick_one(&sp.top_idxs),
        rep_mid,
        rep_miss: pick_one(&sp.miss_idxs),
        family_odds: sp.family_odds.clone(),
        estimates: sp.estimates.clone(),
        eff_draws: 1,
    }
}

fn multi_draw_bucket_summary(
    sp: &SingleSideSummary,
    pool: Vec<ScoredPoolMod>,
    add_count: u8,
    base_div: f64,
) -> SideBucketSummary {
    let Some(e2) = eval_same_side_two_mod(pool, base_div) else {
        return single_draw_bucket_summary(sp);
    };
    let pair_to_vec = |p: Option<(String, String)>| -> Vec<String> {
        p.map(|(a, b)| vec![a, b]).unwrap_or_default()
    };
    let best_top_pair = [e2.both_top.clone(), e2.top_mid.clone(), e2.top_miss.clone()]
        .into_iter()
        .filter(|(_, p)| p.is_some())
        .max_by(|a, b| a.0.total_cmp(&b.0))
        .and_then(|(_, p)| p)
        .or_else(|| e2.mid_only.1.clone())
        .or_else(|| e2.miss_both.1.clone());
    let mid_pair = pick_conservative_mid_pair_idx(
        &sp.dist,
        &sp.mid_idxs,
        &sp.miss_idxs,
        sp.p_mid >= 2.0 * sp.p_miss,
    )
    .or_else(|| e2.miss_both.1.clone());
    let miss_pair = e2.miss_both.1.clone().or_else(|| mid_pair.clone());
    let p2_top = (e2.both_top.0 + e2.top_mid.0 + e2.top_miss.0).clamp(0.0, 1.0);
    let p2_miss = e2.miss_both.0.clamp(0.0, 1.0);
    let p2_mid = (1.0 - p2_top - p2_miss).max(0.0);

    if add_count == 2 {
        return SideBucketSummary {
            pool_size: e2.pool_size,
            exp_mult: (e2.local_ev_div / base_div).clamp(0.15, 60.0),
            p_top: p2_top,
            p_mid: p2_mid,
            p_miss: p2_miss,
            rep_top: pair_to_vec(best_top_pair),
            rep_mid: pair_to_vec(mid_pair),
            rep_miss: pair_to_vec(miss_pair),
            family_odds: e2.family_odds,
            estimates: e2.estimates,
            eff_draws: 2,
        };
    }

    let p3_top = (1.0 - (1.0 - p2_top) * (1.0 - sp.p_top)).clamp(0.0, 1.0);
    let p3_miss = (p2_miss * sp.p_miss).clamp(0.0, 1.0);
    let p3_mid = (1.0 - p3_top - p3_miss).max(0.0);
    let exp_mult = ((e2.local_ev_div / base_div) * sp.exp_mult).clamp(0.15, 60.0);
    SideBucketSummary {
        pool_size: e2.pool_size,
        exp_mult,
        p_top: p3_top,
        p_mid: p3_mid,
        p_miss: p3_miss,
        rep_top: extend_with_distinct_third(best_top_pair, &sp.mid_idxs, &sp.dist),
        rep_mid: extend_with_distinct_third(mid_pair, &sp.miss_idxs, &sp.dist),
        rep_miss: extend_with_distinct_third(miss_pair, &sp.miss_idxs, &sp.dist),
        family_odds: e2.family_odds,
        estimates: e2.estimates,
        eff_draws: 3,
    }
}

fn summarize_alchemy_side(
    pool: Vec<ScoredPoolMod>,
    add_count: u8,
    base_div: f64,
) -> Option<AlchemySideSummary> {
    if add_count == 0 {
        return Some(AlchemySideSummary {
            pool_size: 0,
            exp_mult: 1.0,
            p_top_resid: 0.0,
            p_mid_resid: 0.0,
            p_miss: 1.0,
            chase: Vec::new(),
            rep_top: Vec::new(),
            rep_mid: Vec::new(),
            rep_miss: Vec::new(),
            family_odds: Vec::new(),
            estimates: Vec::new(),
        });
    }
    let sp = summarize_single_side_for_pair(pool.clone(), base_div)?;
    let b = if add_count == 1 {
        single_draw_bucket_summary(&sp)
    } else {
        multi_draw_bucket_summary(&sp, pool, add_count, base_div)
    };

    let raw_cands = select_chase_candidates(&sp);
    let raw_probs = exact_disjoint_chase_probs(&sp, &raw_cands, b.eff_draws);
    let mut chase: Vec<ChaseSideEntry> = Vec::with_capacity(raw_cands.len());
    let mut sum_top_chase = 0.0_f64;
    let mut sum_mid_chase = 0.0_f64;
    for (cand, prob) in raw_cands.into_iter().zip(raw_probs) {
        if prob <= 1e-6 {
            continue;
        }
        let mods = build_chase_side_mods(&sp, &cand, b.eff_draws, b.p_mid, b.p_miss);
        if mods.is_empty() {
            continue;
        }
        let capped_prob = if cand.in_top {
            let p = prob.min((b.p_top - sum_top_chase).max(0.0));
            sum_top_chase += p;
            p
        } else {
            let p = prob.min((b.p_mid - sum_mid_chase).max(0.0));
            sum_mid_chase += p;
            p
        };
        if capped_prob > 1e-6 {
            chase.push(ChaseSideEntry { prob: capped_prob, mods, in_top: cand.in_top });
        }
    }

    Some(AlchemySideSummary {
        pool_size: b.pool_size,
        exp_mult: b.exp_mult,
        p_top_resid: (b.p_top - sum_top_chase).max(0.0),
        p_mid_resid: (b.p_mid - sum_mid_chase).max(0.0),
        p_miss: b.p_miss,
        chase,
        rep_top: b.rep_top,
        rep_mid: b.rep_mid,
        rep_miss: b.rep_miss,
        family_odds: b.family_odds,
        estimates: b.estimates,
    })
}

fn resolve_alchemy_side_counts(stripped: &ParsedItem, omen_side: Option<&str>) -> (u8, u8) {
    let (max_p, max_s) = stripped.max_prefix_suffix_caps();
    let frac_p = stripped.mods.iter().filter(|m| m.side == "prefix").count() as u8;
    let frac_s = stripped.mods.iter().filter(|m| m.side == "suffix").count() as u8;
    let open_p = max_p.saturating_sub(frac_p);
    let open_s = max_s.saturating_sub(frac_s);

    match omen_side {
        Some(s) if s.eq_ignore_ascii_case("prefix") => {
            let ap = open_p;
            let as_ = 4u8.saturating_sub(frac_p + frac_s + ap).min(open_s);
            (ap, as_)
        }
        Some(s) if s.eq_ignore_ascii_case("suffix") => {
            let as_ = open_s;
            let ap = 4u8.saturating_sub(frac_p + frac_s + as_).min(open_p);
            (ap, as_)
        }
        _ => {
            let mut ap = 2u8.saturating_sub(frac_p).min(open_p);
            let mut as_ = 2u8.saturating_sub(frac_s).min(open_s);
            while frac_p + frac_s + ap + as_ < 4 && (ap < open_p || as_ < open_s) {
                if ap < open_p && ap <= as_ {
                    ap += 1;
                } else if as_ < open_s {
                    as_ += 1;
                } else {
                    ap += 1;
                }
            }
            (ap, as_)
        }
    }
}

fn combine_ps_mods(p_mods: &[String], s_mods: &[String]) -> Vec<(String, &'static str)> {
    let mut all = Vec::with_capacity(p_mods.len() + s_mods.len());
    all.extend(p_mods.iter().cloned().map(|m| (m, "prefix")));
    all.extend(s_mods.iter().cloned().map(|m| (m, "suffix")));
    all
}

fn combine_sp_mods(s_mods: &[String], p_mods: &[String]) -> Vec<(String, &'static str)> {
    let mut all = Vec::with_capacity(p_mods.len() + s_mods.len());
    all.extend(s_mods.iter().cloned().map(|m| (m, "suffix")));
    all.extend(p_mods.iter().cloned().map(|m| (m, "prefix")));
    all
}

fn combine_interleaved_ps_mods(
    p_mods: &[String],
    s_mods: &[String],
) -> Vec<(String, &'static str)> {
    let mut all = Vec::with_capacity(p_mods.len() + s_mods.len());
    let n = p_mods.len().max(s_mods.len());
    for i in 0..n {
        if let Some(pm) = p_mods.get(i) {
            all.push((pm.clone(), "prefix"));
        }
        if let Some(sm) = s_mods.get(i) {
            all.push((sm.clone(), "suffix"));
        }
    }
    all
}

fn make_alchemy_label(prefix: &str, mods: &[(String, &'static str)]) -> String {
    let shown: Vec<String> = mods.iter().take(2).map(|(m, _)| short_snippet(m)).collect();
    if mods.len() > 2 {
        format!("{prefix} ({} +{} more)", shown.join(" + "), mods.len() - 2)
    } else if !shown.is_empty() {
        format!("{prefix} ({})", shown.join(" + "))
    } else {
        prefix.to_string()
    }
}

fn push_alchemy_outcome(
    outcomes: &mut Vec<CandidateOutcome>,
    ctx: &AlchemyEvalCtx<'_>,
    label_prefix: &str,
    prob: f64,
    is_hit: bool,
    mods: &[(String, &'static str)],
) {
    if prob <= 1e-4 || mods.is_empty() {
        return;
    }
    let refs: Vec<(&str, Option<&str>)> = mods.iter().map(|(m, s)| (m.as_str(), Some(*s))).collect();
    let txt = strip_unfractured_mods_and_add_with_sides(ctx.item_text, ctx.parsed, &refs, "Rare");
    outcomes.push(CandidateOutcome {
        label: make_alchemy_label(label_prefix, mods),
        prob,
        is_hit,
        synthesized_text: Some(txt),
        extra_cost_div: 0.0,
        fixed_value_div: None,
        algebra: None,
    });
}

fn build_stratified_outcomes(
    ctx: &AlchemyEvalCtx<'_>,
    sp: &AlchemySideSummary,
    ss: &AlchemySideSummary,
) -> Vec<CandidateOutcome> {
    let p_chase_total: f64 = sp.chase.iter().map(|c| c.prob).sum();
    let s_chase_total: f64 = ss.chase.iter().map(|c| c.prob).sum();
    let p_other = (sp.p_mid_resid + sp.p_miss).clamp(0.0, 1.0);
    let s_other = (ss.p_mid_resid + ss.p_miss).clamp(0.0, 1.0);

    let p_typical = if sp.p_mid_resid >= sp.p_miss && !sp.rep_mid.is_empty() {
        &sp.rep_mid
    } else {
        &sp.rep_miss
    };
    let s_typical = if ss.p_mid_resid >= ss.p_miss && !ss.rep_mid.is_empty() {
        &ss.rep_mid
    } else {
        &ss.rep_miss
    };

    let mut outcomes = Vec::with_capacity(sp.chase.len() + ss.chase.len() + 4);

    // 1. Exact Double-Top synergy outcome (`P_chase * S_chase`)
    if let (Some(p_best), Some(s_best)) = (sp.chase.first(), ss.chase.first()) {
        let p_double = (p_chase_total * s_chase_total).clamp(0.0, 1.0);
        let mods = combine_interleaved_ps_mods(&p_best.mods, &s_best.mods);
        push_alchemy_outcome(&mut outcomes, ctx, "Alchemy 2xHit", p_double, true, &mods);
    }

    // 2. Top individual Prefix chase hits paired with typical non-chase Suffix
    for cp in &sp.chase {
        let p = (cp.prob * s_other).clamp(0.0, 1.0);
        let mods = combine_ps_mods(&cp.mods, s_typical);
        let lbl = if cp.in_top { ctx.verb_label } else { "Alchemy Hit" };
        push_alchemy_outcome(&mut outcomes, ctx, lbl, p, true, &mods);
    }

    // 3. Top individual Suffix chase hits paired with typical non-chase Prefix
    for cs in &ss.chase {
        let p = (p_other * cs.prob).clamp(0.0, 1.0);
        let mods = combine_sp_mods(&cs.mods, p_typical);
        let lbl = if cs.in_top { ctx.verb_label } else { "Alchemy Hit" };
        push_alchemy_outcome(&mut outcomes, ctx, lbl, p, true, &mods);
    }

    // 4. Residual Top (exact remaining mass involving `p_top_resid` or `s_top_resid`)
    let p_resid_top =
        (sp.p_top_resid + ss.p_top_resid - sp.p_top_resid * ss.p_top_resid).clamp(0.0, 1.0);
    if p_resid_top > 1e-4 {
        let resid_mods = if sp.p_top_resid >= ss.p_top_resid && !sp.rep_top.is_empty() {
            combine_ps_mods(&sp.rep_top, s_typical)
        } else if !ss.rep_top.is_empty() {
            combine_ps_mods(p_typical, &ss.rep_top)
        } else {
            combine_ps_mods(&sp.rep_top, &ss.rep_top)
        };
        push_alchemy_outcome(&mut outcomes, ctx, ctx.verb_label, p_resid_top, true, &resid_mods);
    }

    // 5. Residual Mid (`!is_hit` so NormalBase no-arb guards apply cleanly)
    let p_miss_both = (sp.p_miss * ss.p_miss).clamp(0.0, 1.0);
    let p_mid_both = (p_other * s_other - p_miss_both).max(0.0);
    let mid_mods = if sp.p_mid_resid * ss.p_mid_resid
        >= (sp.p_mid_resid * ss.p_miss).max(sp.p_miss * ss.p_mid_resid)
    {
        combine_ps_mods(&sp.rep_mid, &ss.rep_mid)
    } else if sp.p_mid_resid * ss.p_miss >= sp.p_miss * ss.p_mid_resid {
        combine_ps_mods(&sp.rep_mid, &ss.rep_miss)
    } else {
        combine_ps_mods(&sp.rep_miss, &ss.rep_mid)
    };
    push_alchemy_outcome(&mut outcomes, ctx, "Mid", p_mid_both, false, &mid_mods);

    // 6. Residual Miss (`!is_hit`)
    let miss_mods = combine_ps_mods(&sp.rep_miss, &ss.rep_miss);
    push_alchemy_outcome(&mut outcomes, ctx, "Miss", p_miss_both, false, &miss_mods);

    outcomes
}

/// Evaluate Patch 0.5/1.0 `Orb of Alchemy` (and optional `Omen of Sinistral / Dextral Alchemy`)
/// on a Normal or Magic item using stratified exact without-replacement probabilities.
pub(super) fn evaluate_alchemy_move_stratified(ctx: &AlchemyEvalCtx<'_>) -> Option<ExactPoolEval> {
    let base_div = ctx.root_unified_div.max(0.01);
    let mut stripped = ctx.parsed.clone();
    stripped.mods.retain(|m| m.fractured);
    stripped.rarity = "Rare".to_string();

    let (add_p, add_s) = resolve_alchemy_side_counts(&stripped, ctx.omen_side);
    if add_p == 0 && add_s == 0 {
        return None;
    }

    let pool_p = if add_p > 0 {
        build_scored_pool(
            &stripped, "prefix", 0, Desecrated::None, None, ctx.pdb, ctx.model, ctx.overrides,
            base_div,
        )
    } else {
        Vec::new()
    };
    let pool_s = if add_s > 0 {
        build_scored_pool(
            &stripped, "suffix", 0, Desecrated::None, None, ctx.pdb, ctx.model, ctx.overrides,
            base_div,
        )
    } else {
        Vec::new()
    };

    let sp = summarize_alchemy_side(pool_p, add_p, base_div)?;
    let ss = summarize_alchemy_side(pool_s, add_s, base_div)?;

    let mut estimates: Vec<&'static Estimate> = Vec::new();
    let mut push_est = |e: &'static Estimate| {
        if !estimates.contains(&e) {
            estimates.push(e);
        }
    };
    if ctx.omen_side.is_none() {
        push_est(&SIDE_BY_WEIGHT);
    }
    for &e in sp.estimates.iter().chain(ss.estimates.iter()) {
        push_est(e);
    }

    let outcomes = build_stratified_outcomes(ctx, &sp, &ss);
    if outcomes.is_empty() {
        return None;
    }

    let mut odds_map: HashMap<String, ModOddsEntry> = HashMap::new();
    push_weighted_family_odds(&mut odds_map, &sp.family_odds, 1.0);
    push_weighted_family_odds(&mut odds_map, &ss.family_odds, 1.0);
    let top_mod_odds = finalize_family_odds(odds_map, 6);
    let local_ev_div = round_4dp(base_div * (sp.exp_mult * ss.exp_mult).clamp(0.15, 60.0));

    Some(ExactPoolEval {
        pool_size: sp.pool_size + ss.pool_size,
        local_ev_div,
        top_mod_odds,
        outcomes,
        estimates,
        ..ExactPoolEval::default()
    })
}
