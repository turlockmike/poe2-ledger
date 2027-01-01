//! Pure-math family-stratified `Mid` bucket splitting for [`super::summarize_pool_move`].
//!
//! When a `Mid` bucket carries substantial probability (`> 12%`) across multiple distinct
//! `mod_family`s, collapsing all families onto a single lucky representative injects severe
//! Depth-2+ Jensen's-inequality bias (e.g. crediting `+85 flat ES`'s 2.62d continuation to all
//! 43.1% of Prefix rolls on `Vile Robe`, or `35% inc Armour`'s 3.08d continuation to 39.8% of
//! Prefix rolls on `Paragon Greathelm`).
//!
//! Stratifying `Mid` by `mod_family` promotes up to the top 4 distinct families with their exact
//! game-data family probabilities and represents any residual tail families via their
//! median-to-lower-half entry (never a chase outlier), while preserving exact probability mass.

use super::{ScoredPoolMod, pool_family_key, short_snippet};
use std::collections::HashMap;

/// Shared deterministic bucket-representative selector:
/// - In a broad merged bucket (`>= 3` distinct mods carrying `>= 8%` probability mass), prefers
///   ordinary mid/low-tier filler (`tier >= 3`) within 15% of `mean_v` whenever such a mod exists
///   so a rare ~1% T1/T2 synergy jackpot never represents a ~20% generic bucket.
/// - Breaks ties near `mean_v` by worst tier rank first, then highest `poe2db` roll weight, then
///   deterministic family/text order.
pub(super) fn pick_representative_from_entries<'a>(
    entries: &[&'a ScoredPoolMod],
    total_p: f64,
    mean_v: f64,
) -> Option<&'a ScoredPoolMod> {
    if entries.is_empty() {
        return None;
    }
    if total_p <= 1e-12 {
        return entries.first().copied();
    }
    let is_broad = entries.len() >= 3 && total_p >= 0.08;
    let upper_cap = mean_v * 1.35;
    let exclude_upper_outlier =
        is_broad && mean_v > 0.0 && entries.iter().any(|m| m.est_value_div <= upper_cap);
    let tol_15 = 0.15 * mean_v.abs().max(1e-6);
    let prefer_ordinary_tier = is_broad
        && entries
            .iter()
            .any(|m| m.tier >= 3 && (m.est_value_div - mean_v).abs() <= tol_15);
    let eps = 1e-9 * mean_v.abs().max(1.0);
    entries
        .iter()
        .copied()
        .filter(|m| {
            if prefer_ordinary_tier {
                m.tier >= 3 && (m.est_value_div - mean_v).abs() <= tol_15
            } else if exclude_upper_outlier {
                m.est_value_div <= upper_cap
            } else {
                true
            }
        })
        .min_by(|a, b| {
            let da = (a.est_value_div - mean_v).abs();
            let db = (b.est_value_div - mean_v).abs();
            let dist_ord = if (da - db).abs() <= eps {
                std::cmp::Ordering::Equal
            } else {
                da.total_cmp(&db)
            };
            dist_ord
                .then_with(|| b.tier.cmp(&a.tier))
                .then_with(|| b.weight.total_cmp(&a.weight))
                .then_with(|| a.family.cmp(&b.family))
                .then_with(|| a.text.cmp(&b.text))
        })
}

/// Zero-clone representative entry over an index slice into `dist`.
pub(super) fn representative_bucket_entry_idx<'a>(
    dist: &'a [(ScoredPoolMod, f64)],
    idxs: &[usize],
) -> Option<&'a ScoredPoolMod> {
    if idxs.is_empty() {
        return None;
    }
    let total_p: f64 = idxs.iter().map(|&i| dist[i].1).sum();
    if total_p <= 1e-12 {
        return idxs.first().map(|&i| &dist[i].0);
    }
    let mean_v: f64 =
        idxs.iter().map(|&i| dist[i].0.est_value_div * dist[i].1).sum::<f64>() / total_p;
    let entries: Vec<&'a ScoredPoolMod> = idxs.iter().map(|&i| &dist[i].0).collect();
    pick_representative_from_entries(&entries, total_p, mean_v)
}

/// Zero-clone representative entry over an index slice filtered by a predicate.
pub(super) fn representative_bucket_entry_filtered<'a>(
    dist: &'a [(ScoredPoolMod, f64)],
    idxs: Option<&[usize]>,
    mut keep: impl FnMut(&ScoredPoolMod) -> bool,
) -> Option<&'a ScoredPoolMod> {
    let mut total_p = 0.0_f64;
    let mut sum_vp = 0.0_f64;
    let mut matched: Vec<&'a ScoredPoolMod> = Vec::new();
    match idxs {
        Some(slice) => {
            for &i in slice {
                let (m, p) = &dist[i];
                if keep(m) {
                    total_p += *p;
                    sum_vp += m.est_value_div * *p;
                    matched.push(m);
                }
            }
        }
        None => {
            for (m, p) in dist {
                if keep(m) {
                    total_p += *p;
                    sum_vp += m.est_value_div * *p;
                    matched.push(m);
                }
            }
        }
    }
    if matched.is_empty() {
        return None;
    }
    let mean_v = if total_p > 1e-12 { sum_vp / total_p } else { 0.0 };
    pick_representative_from_entries(&matched, total_p, mean_v)
}

/// Pick the most representative mod inside a probability slice.
pub(super) fn representative_bucket_entry(slice: &[(ScoredPoolMod, f64)]) -> Option<&ScoredPoolMod> {
    if slice.is_empty() {
        return None;
    }
    let total_p: f64 = slice.iter().map(|(_, p)| *p).sum();
    let mean_v: f64 = if total_p > 1e-12 {
        slice.iter().map(|(e, p)| e.est_value_div * (*p)).sum::<f64>() / total_p
    } else {
        0.0
    };
    let entries: Vec<&ScoredPoolMod> = slice.iter().map(|(e, _)| e).collect();
    pick_representative_from_entries(&entries, total_p, mean_v)
}

/// Minimum `Mid` bucket probability above which multi-family stratification activates.
pub const WIDE_MID_MIN_PROB: f64 = 0.12;

/// Maximum number of distinct `mod_family`s promoted out of a wide `Mid` bucket into their own
/// exact-weight outcomes (remaining families collapse into one residual `Mid (other)` bucket).
pub const WIDE_MID_MAX_PROMOTED_FAMILIES: usize = 4;

/// One stratified `Mid` outcome emitted by [`stratify_mid_bucket`].
#[derive(Clone, Debug)]
pub struct StratifiedMidEntry<'a> {
    pub label: String,
    pub prob: f64,
    pub rep: &'a ScoredPoolMod,
}

struct MidFamilyGroup {
    family_key: String,
    idxs: Vec<usize>,
    prob: f64,
    max_val: f64,
}

/// Pick a conservative median-to-lower-half representative from a residual catch-all slice of
/// tail families (cumulative probability `>= 0.60 * total_p` when sorted value-descending,
/// preferring ordinary `tier >= 3` filler on value ties) so a catch-all bucket never picks a
/// chase outlier.
pub(super) fn pick_tail_median_lower_rep<'a>(
    dist: &'a [(ScoredPoolMod, f64)],
    tail_idxs: &[usize],
) -> Option<&'a ScoredPoolMod> {
    pick_tail_median_lower_rep_filtered(dist, tail_idxs, |_| true)
}

/// Filtered variant of [`pick_tail_median_lower_rep`] selecting the conservative lower-median
/// (`>= 0.60 * total_p` from the top of the value-descending slice) among entries satisfying `keep`.
pub(super) fn pick_tail_median_lower_rep_filtered<'a>(
    dist: &'a [(ScoredPoolMod, f64)],
    idxs: &[usize],
    mut keep: impl FnMut(&ScoredPoolMod) -> bool,
) -> Option<&'a ScoredPoolMod> {
    let mut ordered: Vec<usize> = idxs.iter().copied().filter(|&i| keep(&dist[i].0)).collect();
    if ordered.is_empty() {
        return None;
    }
    ordered.sort_by(|&a, &b| {
        dist[b]
            .0
            .est_value_div
            .total_cmp(&dist[a].0.est_value_div)
            .then_with(|| dist[a].0.tier.cmp(&dist[b].0.tier))
            .then_with(|| dist[b].1.total_cmp(&dist[a].1))
            .then_with(|| dist[a].0.text.cmp(&dist[b].0.text))
    });
    let total_p: f64 = ordered.iter().map(|&i| dist[i].1.max(0.0)).sum();
    if total_p <= 1e-12 {
        return ordered.last().map(|&i| &dist[i].0);
    }
    let target_cum = total_p * 0.60;
    let mut acc = 0.0_f64;
    for &i in &ordered {
        acc += dist[i].1.max(0.0);
        if acc >= target_cum {
            return Some(&dist[i].0);
        }
    }
    ordered.last().map(|&i| &dist[i].0)
}

/// Pick a conservative two-mod `Mid` representative pair `(mod_a, mod_b)` for `Orb of Alchemy`
/// (`50–80%` bulk middle outcome): selects `mod_a` at the lower-median (`>= 60%` cum prob from top)
/// of `mid_idxs` and pairs it with a distinct-family lower-median `mod_b` (preferring `mid_idxs`
/// when `Mid+Mid` dominates `Mid+Miss`, else `miss_idxs`).
pub(super) fn pick_conservative_mid_pair_idx(
    dist: &[(ScoredPoolMod, f64)],
    mid_idxs: &[usize],
    miss_idxs: &[usize],
    mid_both_dominant: bool,
) -> Option<(String, String)> {
    let rep_a = pick_tail_median_lower_rep(dist, mid_idxs)?;
    let key_a = pool_family_key(rep_a);
    let (primary_b, secondary_b) = if mid_both_dominant {
        (mid_idxs, miss_idxs)
    } else {
        (miss_idxs, mid_idxs)
    };
    let all_idxs: Vec<usize> = (0..dist.len()).collect();
    let rep_b = pick_tail_median_lower_rep_filtered(dist, primary_b, |m| pool_family_key(m) != key_a)
        .or_else(|| {
            pick_tail_median_lower_rep_filtered(dist, secondary_b, |m| pool_family_key(m) != key_a)
        })
        .or_else(|| {
            pick_tail_median_lower_rep_filtered(dist, &all_idxs, |m| pool_family_key(m) != key_a)
        })?;
    Some((rep_a.text.clone(), rep_b.text.clone()))
}

/// Partition `mid_idxs` into exact-weight stratified `Mid` entries:
/// - If `p_mid <= WIDE_MID_MIN_PROB` or fewer than 2 distinct `mod_family`s exist, returns a
///   single standard `Mid <snippet>` entry matching the unstratified representative.
/// - Otherwise promotes up to [`WIDE_MID_MAX_PROMOTED_FAMILIES`] distinct families (sorted
///   deterministically by highest raw score desc, family weight desc, family key asc), each with
///   its exact game-data probability, and groups remaining tail families into a residual
///   `Mid (other) <snippet>` entry represented by its median-to-lower-half entry.
///
/// Total probability across all returned entries equals `p_mid` exactly.
pub fn stratify_mid_bucket<'a>(
    dist: &'a [(ScoredPoolMod, f64)],
    mid_idxs: &[usize],
) -> Vec<StratifiedMidEntry<'a>> {
    stratify_mid_bucket_scaled(dist, mid_idxs, 1.0)
}

/// Family-stratified `Mid` splitter with an outer branch weight `prob_scale` (e.g. `1/n` across
/// `n` equal-probability removal branches), so stratification activates strictly when the
/// effective outcome probability `p_mid * prob_scale > WIDE_MID_MIN_PROB`.
pub fn stratify_mid_bucket_scaled<'a>(
    dist: &'a [(ScoredPoolMod, f64)],
    mid_idxs: &[usize],
    prob_scale: f64,
) -> Vec<StratifiedMidEntry<'a>> {
    if mid_idxs.is_empty() {
        return Vec::new();
    }
    let p_mid: f64 = mid_idxs.iter().map(|&i| dist[i].1.max(0.0)).sum();
    if p_mid <= 1e-9 {
        return Vec::new();
    }
    let eff_p_mid = p_mid * prob_scale.max(0.0);

    let mut by_fam: HashMap<String, usize> = HashMap::new();
    let mut groups: Vec<MidFamilyGroup> = Vec::new();
    for &idx in mid_idxs {
        let (m, p) = &dist[idx];
        let p_pos = p.max(0.0);
        let fk = pool_family_key(m);
        if let Some(&gi) = by_fam.get(&fk) {
            let g = &mut groups[gi];
            g.idxs.push(idx);
            g.prob += p_pos;
            if m.est_value_div > g.max_val {
                g.max_val = m.est_value_div;
            }
        } else {
            let gi = groups.len();
            by_fam.insert(fk.clone(), gi);
            groups.push(MidFamilyGroup {
                family_key: fk,
                idxs: vec![idx],
                prob: p_pos,
                max_val: m.est_value_div,
            });
        }
    }

    if eff_p_mid <= WIDE_MID_MIN_PROB || groups.len() < 2 {
        return representative_bucket_entry_idx(dist, mid_idxs)
            .map(|rep| {
                vec![StratifiedMidEntry {
                    label: format!("Mid {}", short_snippet(&rep.text)),
                    prob: p_mid,
                    rep,
                }]
            })
            .unwrap_or_default();
    }

    groups.sort_by(|a, b| {
        b.max_val
            .total_cmp(&a.max_val)
            .then_with(|| b.prob.total_cmp(&a.prob))
            .then_with(|| a.family_key.cmp(&b.family_key))
    });

    let n_promoted = groups.len().min(WIDE_MID_MAX_PROMOTED_FAMILIES);
    let mut out: Vec<StratifiedMidEntry<'a>> = Vec::with_capacity(n_promoted + 1);

    for g in &groups[..n_promoted] {
        if g.prob > 1e-6
            && let Some(rep) = representative_bucket_entry_idx(dist, &g.idxs)
        {
            out.push(StratifiedMidEntry {
                label: format!("Mid {}", short_snippet(&rep.text)),
                prob: g.prob,
                rep,
            });
        }
    }

    if groups.len() > n_promoted {
        let mut tail_idxs: Vec<usize> = Vec::new();
        let mut tail_prob = 0.0_f64;
        for g in &groups[n_promoted..] {
            tail_idxs.extend_from_slice(&g.idxs);
            tail_prob += g.prob;
        }
        if tail_prob > 1e-6
            && let Some(rep) = pick_tail_median_lower_rep(dist, &tail_idxs)
        {
            out.push(StratifiedMidEntry {
                label: format!("Mid (other) {}", short_snippet(&rep.text)),
                prob: tail_prob,
                rep,
            });
        }
    }

    out
}
