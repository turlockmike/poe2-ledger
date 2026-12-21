//! Pure-Rust strictly-monotonic Histogram GBDT trainer (`POE2TR02`).
//!
//! Trains 20-slot, 28-feature Huber-IRLS bagged `q50` + Pinball-IRLS `q30` quantile ensembles
//! directly in Rust with `rayon` parallelism and exact LightGBM/scikit-learn leaf-bound
//! monotonicity enforcement (`0` monotonicity violations guaranteed by construction).

use std::cmp::Ordering;
use std::collections::BinaryHeap;
use std::time::Instant;

use rayon::prelude::*;
use serde::{Deserialize, Serialize};

use crate::gbdt::{
    GbdtBank, KNN_MAX_DIMS, KNN_MAX_SAMPLES_PER_SLOT, MAX_SLOTS, N_BASE_FEATURES, SingleGbdt,
    SlotGbdt, SlotKnnIndex, TreeNode, base_feature_name_for_slot,
};
use crate::poe2db::Poe2Db;
use crate::state::{SLOT_AMULET, SLOT_FOCUS, SLOT_HELMET, SLOT_RING, slot_id_to_short};

/// Number of canonical PoE2 1.0 GBDT slot families (`0..20`).
pub const NUM_CANONICAL_SLOTS: usize = 20;

/// Single training row for a PoE2 item slot (variable per-slot feature length `>= N_BASE_FEATURES`).
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct TrainRow {
    pub slot_id: u8,
    pub features: Vec<f64>,
    pub y: f64,
    pub w: f64,
    pub is_live: bool,
}

/// Hyperparameters for a single weighted squared-error Histogram GBDT.
#[derive(Clone, Copy, Debug)]
pub struct HistGbdtConfig {
    pub max_iter: usize,
    pub max_depth: usize,
    pub max_leaf_nodes: usize,
    pub learning_rate: f64,
    pub min_samples_leaf: usize,
    pub l2_regularization: f64,
    pub max_features: f64,
    pub max_bins: usize,
    pub min_hessian_to_split: f64,
    pub min_gain_to_split: f64,
    pub seed: u64,
}

impl HistGbdtConfig {
    /// Slot-adaptive hyperparameter schedule matching `eval_model.py`.
    pub fn for_slot(n_live: usize, max_depth: usize, seed: u64, max_features: f64) -> Self {
        Self {
            max_iter: if n_live >= 60 {
                150
            } else if n_live >= 20 {
                120
            } else {
                85
            },
            max_depth,
            max_leaf_nodes: 31,
            learning_rate: if n_live >= 20 { 0.055 } else { 0.075 },
            min_samples_leaf: if n_live >= 40 { 4 } else { 2 },
            l2_regularization: if n_live >= 20 { 0.8 } else { 0.25 },
            max_features,
            max_bins: 255,
            min_hessian_to_split: 1e-3,
            min_gain_to_split: 1e-7,
            seed,
        }
    }
}

/// Per-slot training & optional 5-fold cross-validation metrics.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SlotTrainMetrics {
    pub slot: String,
    pub slot_id: u8,
    pub n: usize,
    pub n_live: usize,
    pub n_anchor: usize,
    pub confidence: String,
    pub med_rel_err_pct: Option<f64>,
    pub within_50pct: Option<f64>,
    pub mae_div: Option<f64>,
    pub q30_trees: usize,
    pub q50_trees: usize,
}

/// Complete result of [`train_bank`].
#[derive(Clone, Debug)]
pub struct TrainReport {
    pub bank: GbdtBank,
    pub slot_metrics: Vec<SlotTrainMetrics>,
    pub mean_med_rel_err_pct: Option<f64>,
    pub mean_within_50pct: Option<f64>,
    pub mean_mae_div: Option<f64>,
    pub monotonicity_violations: usize,
    pub elapsed_ms: f64,
}

/// Per-slot monotonicity constraints (`+1` = non-decreasing, `0` = unconstrained).
/// Base features `0..28` are `+1` except `mana` `[4]` (`+1` on `ring`/`amulet`/`focus`/`helmet`,
/// `0` elsewhere); `ilvl` `[28]` is `+1`; `open_p` `[29]` & `open_s` `[30]` are `0`; all dynamic
/// `poe2db` mod-family features `31..n_features` are `+1`.
pub fn slot_monotonic_cst(slot_id: u8, n_features: usize) -> Vec<i8> {
    let mut cst = vec![1i8; n_features];
    if n_features > 4 {
        cst[4] = if matches!(slot_id, SLOT_RING | SLOT_AMULET | SLOT_FOCUS | SLOT_HELMET) {
            1
        } else {
            0
        };
    }
    if n_features > 29 {
        cst[29] = 0; // open_p
    }
    if n_features > 30 {
        cst[30] = 0; // open_s
    }
    cst
}

/// Fast deterministic SplitMix64 PRNG (zero external dependencies).
#[derive(Clone, Debug)]
struct SplitMix64(u64);

impl SplitMix64 {
    fn new(seed: u64) -> Self {
        Self(seed.wrapping_add(0x9e37_79b9_7f4a_7c15))
    }

    #[inline]
    fn next_u64(&mut self) -> u64 {
        let mut z = self.0;
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }

    #[inline]
    fn gen_range(&mut self, bound: usize) -> usize {
        if bound <= 1 {
            0
        } else {
            (self.next_u64() as usize) % bound
        }
    }
}

/// Quantile-binned feature matrix (feature-major `u8` bins up to 255/feature).
pub struct BinnedDataset {
    n_samples: usize,
    n_features: usize,
    thresholds: Vec<Vec<f64>>,
    n_bins: Vec<usize>,
    bin_offsets: Vec<usize>,
    total_bins: usize,
    binned: Vec<u8>,
}

impl BinnedDataset {
    /// Build quantile bin thresholds and feature-major `u8` bin indices for `features`.
    /// Invariant: for every feature `f`, sample `i`, and threshold index `b`:
    /// `bin(f, i) <= b` if and only if `features[i][f] <= thresholds[f][b]`.
    pub fn build(features: &[Vec<f64>], n_features: usize, max_bins: usize) -> Self {
        let n_samples = features.len();
        let max_bins = max_bins.clamp(2, 255);
        let mut thresholds: Vec<Vec<f64>> = (0..n_features).map(|_| Vec::new()).collect();
        let mut n_bins = vec![1usize; n_features];
        let mut bin_offsets = vec![0usize; n_features];
        let mut binned = vec![0u8; n_features * n_samples];

        let mut col_vals = Vec::with_capacity(n_samples);
        let mut total_bins = 0usize;

        for f in 0..n_features {
            col_vals.clear();
            for row in features {
                let v = row.get(f).copied().unwrap_or(0.0);
                col_vals.push(if v.is_finite() { v } else { 0.0 });
            }
            col_vals.sort_by(f64::total_cmp);

            let mut uniq: Vec<f64> = Vec::with_capacity(col_vals.len().min(max_bins + 1));
            for &v in &col_vals {
                if uniq.last().is_none_or(|&prev| v > prev) {
                    uniq.push(v);
                }
            }

            let mut thr = Vec::new();
            if uniq.len() <= 1 {
                // Constant feature: 1 bin, no thresholds.
            } else if uniq.len() <= max_bins {
                thr.reserve(uniq.len() - 1);
                for pair in uniq.windows(2) {
                    let mid = 0.5 * (pair[0] + pair[1]);
                    if thr.last().is_none_or(|&prev| mid > prev) {
                        thr.push(mid);
                    }
                }
            } else {
                thr.reserve(max_bins - 1);
                let last_idx = (n_samples - 1) as f64;
                for k in 1..max_bins {
                    let pos = (k as f64 / max_bins as f64) * last_idx;
                    let lo = pos.floor() as usize;
                    let hi = pos.ceil() as usize;
                    let frac = pos - (lo as f64);
                    let q = col_vals[lo] * (1.0 - frac) + col_vals[hi] * frac;
                    if q.is_finite() && thr.last().is_none_or(|&prev| q > prev) {
                        thr.push(q);
                    }
                }
            }

            let nb = thr.len() + 1;
            bin_offsets[f] = total_bins;
            n_bins[f] = nb;
            total_bins += nb;

            let col_out = &mut binned[f * n_samples..(f + 1) * n_samples];
            if !thr.is_empty() {
                for (i, row) in features.iter().enumerate() {
                    let raw_v = row.get(f).copied().unwrap_or(0.0);
                    let v = if raw_v.is_finite() { raw_v } else { 0.0 };
                    // partition_point(|&t| t < v) == smallest b where thr[b] >= v (or thr.len()).
                    // Therefore bin <= b  <=>  v <= thr[b].
                    col_out[i] = thr.partition_point(|&t| t < v) as u8;
                }
            }
            thresholds[f] = thr;
        }

        Self {
            n_samples,
            n_features,
            thresholds,
            n_bins,
            bin_offsets,
            total_bins,
            binned,
        }
    }

    #[inline]
    fn feature_col(&self, f: usize) -> &[u8] {
        let start = f * self.n_samples;
        &self.binned[start..start + self.n_samples]
    }
}

#[derive(Clone, Copy, Debug, Default)]
struct HistBin {
    g: f64,
    h: f64,
    cnt: u32,
}

impl HistBin {
    const ZERO: Self = Self {
        g: 0.0,
        h: 0.0,
        cnt: 0,
    };
}

#[derive(Clone, Debug)]
struct GrowNode {
    start: usize,
    end: usize,
    depth: usize,
    sum_g: f64,
    sum_h: f64,
    min_val: f64,
    max_val: f64,
    value: f64,
    hist_idx: Option<usize>,
    is_leaf: bool,
    feat: u16,
    thr: f64,
    left: usize,
    right: usize,
}

#[derive(Clone, Copy, Debug)]
struct CandidateSplit {
    gain: f64,
    node_idx: usize,
    feat: u16,
    bin: u8,
    v_l: f64,
    v_r: f64,
}

impl PartialEq for CandidateSplit {
    fn eq(&self, other: &Self) -> bool {
        self.gain.to_bits() == other.gain.to_bits()
            && self.node_idx == other.node_idx
            && self.feat == other.feat
            && self.bin == other.bin
    }
}

impl Eq for CandidateSplit {}

impl PartialOrd for CandidateSplit {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for CandidateSplit {
    fn cmp(&self, other: &Self) -> Ordering {
        self.gain
            .total_cmp(&other.gain)
            .then_with(|| other.node_idx.cmp(&self.node_idx))
            .then_with(|| other.feat.cmp(&self.feat))
            .then_with(|| other.bin.cmp(&self.bin))
    }
}

#[inline]
fn clamped_newton_val(sum_g: f64, sum_h: f64, l2: f64, min_val: f64, max_val: f64) -> f64 {
    let denom = sum_h + l2;
    if denom <= 0.0 {
        return 0.0f64.clamp(min_val, max_val);
    }
    (-sum_g / denom).clamp(min_val, max_val)
}

/// Negative regularized quadratic objective `-J(v) = -v * (g + 0.5 * (h + l2) * v)`.
/// Equals `0.5 * g^2 / (h + l2)` when unconstrained, and stays exact under box constraints.
#[inline]
fn neg_quad_loss(sum_g: f64, sum_h: f64, val: f64, l2: f64) -> f64 {
    -val * (sum_g + 0.5 * (sum_h + l2) * val)
}

fn build_histogram(
    data: &BinnedDataset,
    sample_indices: &[usize],
    grads: &[f64],
    weights: &[f64],
    hist: &mut [HistBin],
) {
    hist.fill(HistBin::ZERO);
    for f in 0..data.n_features {
        if data.n_bins[f] < 2 {
            continue;
        }
        let col = data.feature_col(f);
        let h_slice = &mut hist[data.bin_offsets[f]..data.bin_offsets[f] + data.n_bins[f]];
        for &idx in sample_indices {
            let b = col[idx] as usize;
            let entry = &mut h_slice[b];
            entry.g += grads[idx];
            entry.h += weights[idx];
            entry.cnt += 1;
        }
    }
}

fn subtract_histogram(parent_hist: &mut [HistBin], small_hist: &[HistBin]) {
    for (p, s) in parent_hist.iter_mut().zip(small_hist.iter()) {
        p.g -= s.g;
        p.h -= s.h;
        p.cnt = p.cnt.saturating_sub(s.cnt);
    }
}

fn find_best_split(
    node_idx: usize,
    node: &GrowNode,
    data: &BinnedDataset,
    hist: &[HistBin],
    cst: &[i8],
    cfg: &HistGbdtConfig,
    rng: &mut SplitMix64,
) -> Option<CandidateSplit> {
    let n_u = node.end - node.start;
    let nf = data.n_features;
    if node.depth >= cfg.max_depth
        || n_u < 2 * cfg.min_samples_leaf
        || node.sum_h < 2.0 * cfg.min_hessian_to_split
        || nf == 0
    {
        return None;
    }

    let mut feat_order: Vec<usize> = (0..nf).collect();
    let n_try = if cfg.max_features >= 1.0 {
        nf
    } else {
        let k = ((cfg.max_features * nf as f64).round() as usize).clamp(1, nf);
        for i in 0..k {
            let j = i + rng.gen_range(nf - i);
            feat_order.swap(i, j);
        }
        k
    };

    let l2 = cfg.l2_regularization;
    let score_p = neg_quad_loss(node.sum_g, node.sum_h, node.value, l2);

    let mut best: Option<CandidateSplit> = None;
    let mut best_gain = cfg.min_gain_to_split;

    for &f in &feat_order[..n_try] {
        let nb = data.n_bins[f];
        if nb < 2 {
            continue;
        }
        let h_slice = &hist[data.bin_offsets[f]..data.bin_offsets[f] + nb];
        let mono = cst.get(f).copied().unwrap_or(0);

        let mut g_l = 0.0;
        let mut h_l = 0.0;
        let mut c_l = 0usize;

        for (b, bin) in h_slice.iter().enumerate().take(nb - 1) {
            g_l += bin.g;
            h_l += bin.h;
            c_l += bin.cnt as usize;

            if c_l < cfg.min_samples_leaf {
                continue;
            }
            let c_r = n_u.saturating_sub(c_l);
            if c_r < cfg.min_samples_leaf {
                break;
            }
            let h_r = node.sum_h - h_l;
            if h_l < cfg.min_hessian_to_split || h_r < cfg.min_hessian_to_split {
                continue;
            }
            let g_r = node.sum_g - g_l;

            let v_l = clamped_newton_val(g_l, h_l, l2, node.min_val, node.max_val);
            let v_r = clamped_newton_val(g_r, h_r, l2, node.min_val, node.max_val);

            if (mono > 0 && v_l > v_r) || (mono < 0 && v_l < v_r) {
                continue;
            }

            let gain = neg_quad_loss(g_l, h_l, v_l, l2) + neg_quad_loss(g_r, h_r, v_r, l2) - score_p;
            if gain > best_gain {
                best_gain = gain;
                best = Some(CandidateSplit {
                    gain,
                    node_idx,
                    feat: f as u16,
                    bin: b as u8,
                    v_l,
                    v_r,
                });
            }
        }
    }

    best
}

/// In-place partition of `indices` so all entries with `col[idx] <= split_bin` come first.
/// Returns the count of left-side entries.
fn partition_indices(indices: &mut [usize], col: &[u8], split_bin: u8) -> usize {
    let mut left = 0usize;
    let mut right = indices.len();
    while left < right {
        if col[indices[left]] <= split_bin {
            left += 1;
        } else {
            right -= 1;
            indices.swap(left, right);
        }
    }
    left
}

/// Fit a single strictly-monotonic weighted squared-error Histogram GBDT.
pub fn fit_single_gbdt(
    data: &BinnedDataset,
    y_log: &[f64],
    weights: &[f64],
    cst: &[i8],
    cfg: HistGbdtConfig,
) -> SingleGbdt {
    let n = data.n_samples;
    if n == 0 {
        return SingleGbdt {
            baseline: 0.0,
            tree_offsets: Vec::new(),
            nodes: Vec::new(),
            compact_nodes: Vec::new(),
        };
    }

    let mut sum_wy = 0.0;
    let mut sum_w = 0.0;
    for i in 0..n {
        sum_wy += weights[i] * y_log[i];
        sum_w += weights[i];
    }
    let baseline = if sum_w > 0.0 { sum_wy / sum_w } else { 0.0 };

    let mut preds = vec![baseline; n];
    let mut grads = vec![0.0; n];
    let mut indices: Vec<usize> = (0..n).collect();
    let max_leaves = cfg.max_leaf_nodes.max(2);

    // Preallocate histogram pool reused across all boosting iterations.
    let mut hist_pool: Vec<Vec<HistBin>> = (0..max_leaves)
        .map(|_| vec![HistBin::ZERO; data.total_bins])
        .collect();

    let mut tree_offsets = Vec::with_capacity(cfg.max_iter);
    let mut all_nodes = Vec::with_capacity(cfg.max_iter * max_leaves.min(31));
    let mut rng = SplitMix64::new(cfg.seed);

    let mut grow_nodes: Vec<GrowNode> = Vec::with_capacity(2 * max_leaves);
    let mut heap: BinaryHeap<CandidateSplit> = BinaryHeap::with_capacity(max_leaves);

    for _iter in 0..cfg.max_iter {
        let mut root_g = 0.0;
        let mut root_h = 0.0;
        for i in 0..n {
            let g = weights[i] * (preds[i] - y_log[i]);
            grads[i] = g;
            root_g += g;
            root_h += weights[i];
            indices[i] = i;
        }

        grow_nodes.clear();
        heap.clear();
        let mut next_free_hist = 1usize;

        let root_val = clamped_newton_val(
            root_g,
            root_h,
            cfg.l2_regularization,
            f64::NEG_INFINITY,
            f64::INFINITY,
        );
        grow_nodes.push(GrowNode {
            start: 0,
            end: n,
            depth: 0,
            sum_g: root_g,
            sum_h: root_h,
            min_val: f64::NEG_INFINITY,
            max_val: f64::INFINITY,
            value: root_val,
            hist_idx: Some(0),
            is_leaf: true,
            feat: 0,
            thr: 0.0,
            left: 0,
            right: 0,
        });

        build_histogram(data, &indices, &grads, weights, &mut hist_pool[0]);
        if let Some(cand) = find_best_split(0, &grow_nodes[0], data, &hist_pool[0], cst, &cfg, &mut rng)
        {
            heap.push(cand);
        }

        let mut n_leaves = 1usize;
        while n_leaves < max_leaves {
            let Some(cand) = heap.pop() else {
                break;
            };
            let u_idx = cand.node_idx;
            let (u_start, u_end, u_depth, u_sum_g, u_sum_h, u_min, u_max, parent_hist_idx) = {
                let u = &mut grow_nodes[u_idx];
                if !u.is_leaf {
                    continue;
                }
                let Some(hi) = u.hist_idx.take() else {
                    continue;
                };
                (
                    u.start, u.end, u.depth, u.sum_g, u.sum_h, u.min_val, u.max_val, hi,
                )
            };

            let f = cand.feat as usize;
            let col = data.feature_col(f);
            let left_len = partition_indices(&mut indices[u_start..u_end], col, cand.bin);
            let mid_pos = u_start + left_len;
            let right_len = u_end - mid_pos;
            if left_len < cfg.min_samples_leaf || right_len < cfg.min_samples_leaf {
                grow_nodes[u_idx].hist_idx = Some(parent_hist_idx);
                continue;
            }

            // Compute child monotonic bounds via exact LightGBM/scikit-learn midpoint clamping.
            let (l_min, l_max, r_min, r_max) = match cst[f] {
                c if c > 0 => {
                    let mid = (0.5 * (cand.v_l + cand.v_r)).clamp(cand.v_l, cand.v_r);
                    (u_min, u_max.min(mid), u_min.max(mid), u_max)
                }
                c if c < 0 => {
                    let mid = (0.5 * (cand.v_l + cand.v_r)).clamp(cand.v_r, cand.v_l);
                    (u_min.max(mid), u_max, u_min, u_max.min(mid))
                }
                _ => (u_min, u_max, u_min, u_max),
            };

            // Compute exact child sums directly on the smaller side and subtract for the larger side.
            let (g_l, h_l, g_r, h_r) = if left_len <= right_len {
                let mut gl = 0.0;
                let mut hl = 0.0;
                for &idx in &indices[u_start..mid_pos] {
                    gl += grads[idx];
                    hl += weights[idx];
                }
                (gl, hl, u_sum_g - gl, u_sum_h - hl)
            } else {
                let mut gr = 0.0;
                let mut hr = 0.0;
                for &idx in &indices[mid_pos..u_end] {
                    gr += grads[idx];
                    hr += weights[idx];
                }
                (u_sum_g - gr, u_sum_h - hr, gr, hr)
            };

            let v_l = clamped_newton_val(g_l, h_l, cfg.l2_regularization, l_min, l_max);
            let v_r = clamped_newton_val(g_r, h_r, cfg.l2_regularization, r_min, r_max);

            let left_id = grow_nodes.len();
            let right_id = left_id + 1;

            let can_grow_more = n_leaves + 1 < max_leaves && (u_depth + 1) < cfg.max_depth;
            let (l_hist, r_hist) = if can_grow_more && next_free_hist < hist_pool.len() {
                let small_hi = next_free_hist;
                next_free_hist += 1;
                if left_len <= right_len {
                    build_histogram(
                        data,
                        &indices[u_start..mid_pos],
                        &grads,
                        weights,
                        &mut hist_pool[small_hi],
                    );
                    let (parent_slice, small_slice) =
                        two_mut_slices(&mut hist_pool, parent_hist_idx, small_hi);
                    subtract_histogram(parent_slice, small_slice);
                    (Some(small_hi), Some(parent_hist_idx))
                } else {
                    build_histogram(
                        data,
                        &indices[mid_pos..u_end],
                        &grads,
                        weights,
                        &mut hist_pool[small_hi],
                    );
                    let (parent_slice, small_slice) =
                        two_mut_slices(&mut hist_pool, parent_hist_idx, small_hi);
                    subtract_histogram(parent_slice, small_slice);
                    (Some(parent_hist_idx), Some(small_hi))
                }
            } else {
                (None, None)
            };

            grow_nodes[u_idx].is_leaf = false;
            grow_nodes[u_idx].feat = cand.feat;
            grow_nodes[u_idx].thr = data.thresholds[f][cand.bin as usize];
            grow_nodes[u_idx].left = left_id;
            grow_nodes[u_idx].right = right_id;

            grow_nodes.push(GrowNode {
                start: u_start,
                end: mid_pos,
                depth: u_depth + 1,
                sum_g: g_l,
                sum_h: h_l,
                min_val: l_min,
                max_val: l_max,
                value: v_l,
                hist_idx: l_hist,
                is_leaf: true,
                feat: 0,
                thr: 0.0,
                left: 0,
                right: 0,
            });
            grow_nodes.push(GrowNode {
                start: mid_pos,
                end: u_end,
                depth: u_depth + 1,
                sum_g: g_r,
                sum_h: h_r,
                min_val: r_min,
                max_val: r_max,
                value: v_r,
                hist_idx: r_hist,
                is_leaf: true,
                feat: 0,
                thr: 0.0,
                left: 0,
                right: 0,
            });

            n_leaves += 1;

            if can_grow_more {
                if let Some(hi) = grow_nodes[left_id].hist_idx
                    && let Some(c) = find_best_split(
                        left_id,
                        &grow_nodes[left_id],
                        data,
                        &hist_pool[hi],
                        cst,
                        &cfg,
                        &mut rng,
                    )
                {
                    heap.push(c);
                }
                if let Some(hi) = grow_nodes[right_id].hist_idx
                    && let Some(c) = find_best_split(
                        right_id,
                        &grow_nodes[right_id],
                        data,
                        &hist_pool[hi],
                        cst,
                        &cfg,
                        &mut rng,
                    )
                {
                    heap.push(c);
                }
            }
        }

        // Update sample predictions & append flat TreeNodes.
        let t_off = all_nodes.len() as u32;
        tree_offsets.push(t_off);
        for nd in &grow_nodes {
            if nd.is_leaf {
                let delta = cfg.learning_rate * nd.value;
                for &idx in &indices[nd.start..nd.end] {
                    preds[idx] += delta;
                }
                all_nodes.push(TreeNode {
                    val_or_thr: delta,
                    left: 0,
                    right: 0,
                    is_leaf: 1,
                    feat: 0,
                });
            } else {
                all_nodes.push(TreeNode {
                    val_or_thr: nd.thr,
                    left: t_off + nd.left as u32,
                    right: t_off + nd.right as u32,
                    is_leaf: 0,
                    feat: nd.feat,
                });
            }
        }
    }

    let compact_nodes = SingleGbdt::build_compact_nodes(&all_nodes);
    SingleGbdt {
        baseline,
        tree_offsets,
        nodes: all_nodes,
        compact_nodes,
    }
}

/// Safe borrow of two distinct elements of a `Vec<Vec<HistBin>>` without `unsafe`.
#[inline]
fn two_mut_slices<T>(v: &mut [Vec<T>], i: usize, j: usize) -> (&mut [T], &[T]) {
    debug_assert_ne!(i, j);
    if i < j {
        let (head, tail) = v.split_at_mut(j);
        (&mut head[i], &tail[0])
    } else {
        let (head, tail) = v.split_at_mut(i);
        (&mut tail[0], &head[j])
    }
}

/// Fit the 3-pass Huber-IRLS outlier-proof bagged `q50` ensemble (`k_models = 3`).
fn fit_huber_bagged(
    data: &BinnedDataset,
    features: &[Vec<f64>],
    y_log: &[f64],
    w: &[f64],
    cst: &[i8],
    n_live: usize,
    k_models: usize,
) -> SingleGbdt {
    let n = features.len();
    let mut cur_w = w.to_vec();
    let mut base_est = fit_single_gbdt(
        data,
        y_log,
        &cur_w,
        cst,
        HistGbdtConfig::for_slot(n_live, 5, 42, 1.0),
    );
    for _ in 0..2 {
        for i in 0..n {
            let res = (y_log[i] - base_est.predict_log(&features[i])).abs();
            cur_w[i] = w[i] / (res / 0.35).max(1.0);
        }
        base_est = fit_single_gbdt(
            data,
            y_log,
            &cur_w,
            cst,
            HistGbdtConfig::for_slot(n_live, 5, 42, 1.0),
        );
    }
    if k_models <= 1 {
        return base_est;
    }
    let configs = [(4usize, 42u64, 0.90f64), (5, 137, 0.85), (6, 2026, 0.95)];
    let k = k_models.min(configs.len());
    let ests: Vec<SingleGbdt> = configs[..k]
        .iter()
        .map(|&(depth, seed, mf)| {
            fit_single_gbdt(
                data,
                y_log,
                &cur_w,
                cst,
                HistGbdtConfig::for_slot(n_live, depth, seed, mf),
            )
        })
        .collect();
    SingleGbdt::fuse_bagged(&ests)
}

/// Fit the 2-pass Pinball-IRLS strictly-monotonic lower-quantile `q30` floor.
fn fit_pinball_q30(
    data: &BinnedDataset,
    features: &[Vec<f64>],
    y_log: &[f64],
    w: &[f64],
    m50: &SingleGbdt,
    cst: &[i8],
    n_live: usize,
) -> SingleGbdt {
    let n = features.len();
    let mut pred_tmp: Vec<f64> = features.iter().map(|x| m50.predict_log(x)).collect();
    let mut w30 = vec![0.0; n];
    let mut m30 = m50.clone();
    for _ in 0..2 {
        for i in 0..n {
            let res = y_log[i] - pred_tmp[i];
            let asym = if res < 0.0 { 0.70 } else { 0.30 };
            w30[i] = (w[i] / (res.abs() / 0.50).max(1.0)) * asym;
        }
        m30 = fit_single_gbdt(
            data,
            y_log,
            &w30,
            cst,
            HistGbdtConfig::for_slot(n_live, 4, 42, 0.95),
        );
        for i in 0..n {
            pred_tmp[i] = m30.predict_log(&features[i]);
        }
    }
    m30
}

fn median_f64(mut vals: Vec<f64>) -> f64 {
    if vals.is_empty() {
        return 0.0;
    }
    vals.sort_by(f64::total_cmp);
    let mid = vals.len() / 2;
    if vals.len() % 2 == 1 {
        vals[mid]
    } else {
        0.5 * (vals[mid - 1] + vals[mid])
    }
}

fn round1(v: f64) -> f64 {
    (v * 10.0).round() / 10.0
}

fn round2(v: f64) -> f64 {
    (v * 100.0).round() / 100.0
}

/// Evaluate 5-fold cross-validation (`MedErr%`, `within_50pct`, `MAE`) for one slot.
fn run_slot_cv(
    features: &[Vec<f64>],
    n_features: usize,
    y: &[f64],
    y_log: &[f64],
    w: &[f64],
    cst: &[i8],
    n_live: usize,
) -> (f64, f64, f64) {
    let n = y.len();
    let k_folds = 5usize.min(n);
    let mut order: Vec<usize> = (0..n).collect();
    let mut rng = SplitMix64::new(42);
    for i in (1..n).rev() {
        let j = rng.gen_range(i + 1);
        order.swap(i, j);
    }

    let fold_sizes: Vec<usize> = (0..k_folds)
        .map(|f| n / k_folds + usize::from(f < (n % k_folds)))
        .collect();
    let mut fold_ranges: Vec<(usize, usize)> = Vec::with_capacity(k_folds);
    let mut cur = 0usize;
    for sz in fold_sizes {
        fold_ranges.push((cur, cur + sz));
        cur += sz;
    }

    let fold_preds: Vec<Vec<(usize, f64)>> = (0..k_folds)
        .into_par_iter()
        .map(|fold| {
            let (va_lo, va_hi) = fold_ranges[fold];
            let va_indices = &order[va_lo..va_hi];
            let tr_len = n - va_indices.len();
            let mut tr_x = Vec::with_capacity(tr_len);
            let mut tr_yl = Vec::with_capacity(tr_len);
            let mut tr_w = Vec::with_capacity(tr_len);
            for (pos, &idx) in order.iter().enumerate() {
                if pos >= va_lo && pos < va_hi {
                    continue;
                }
                tr_x.push(features[idx].clone());
                tr_yl.push(y_log[idx]);
                tr_w.push(w[idx]);
            }
            let binned_tr = BinnedDataset::build(&tr_x, n_features, 255);
            let reg = fit_huber_bagged(&binned_tr, &tr_x, &tr_yl, &tr_w, cst, n_live, 3);
            va_indices
                .iter()
                .map(|&idx| {
                    let pred_d = reg.predict_log(&features[idx]).clamp(0.0, 7.0).exp_m1();
                    (idx, pred_d)
                })
                .collect()
        })
        .collect();

    let mut preds = vec![0.0; n];
    for fp in fold_preds {
        for (idx, pred_d) in fp {
            preds[idx] = pred_d;
        }
    }

    let mut rel_errs = Vec::with_capacity(n);
    let mut within_50 = 0usize;
    let mut abs_sum = 0.0;
    for i in 0..n {
        let abs_e = (preds[i] - y[i]).abs();
        let re = abs_e / y[i].max(0.25);
        rel_errs.push(re);
        if re <= 0.50 {
            within_50 += 1;
        }
        abs_sum += abs_e;
    }

    let med_err_pct = round1(median_f64(rel_errs) * 100.0);
    let w50_pct = round1((within_50 as f64 / n as f64) * 100.0);
    let mae_div = round2(abs_sum / n as f64);
    (med_err_pct, w50_pct, mae_div)
}

/// Build a compact standardized k-NN reference index of up to 512 real training comps for one slot.
fn build_slot_knn_index(
    features: &[Vec<f64>],
    y: &[f64],
    is_live: &[bool],
    q50: &SingleGbdt,
    slot_nf: usize,
    slot_id: u8,
) -> Option<SlotKnnIndex> {
    let live_indices: Vec<usize> = (0..features.len()).filter(|&i| is_live[i]).collect();
    let pool: Vec<usize> = if live_indices.len() >= 4 {
        live_indices
    } else {
        (0..features.len()).collect()
    };
    if pool.is_empty() {
        return None;
    }

    // Rank non-constant features by q50 split frequency (base features 0..28 prioritized;
    // exclude ilvl [28], open_p [29], open_s [30] so craft-slot state doesn't distort stat similarity).
    let mut split_counts = vec![0u32; slot_nf];
    for nd in &q50.nodes {
        if nd.is_leaf == 0 && (nd.feat as usize) < slot_nf {
            split_counts[nd.feat as usize] = split_counts[nd.feat as usize].saturating_add(1);
        }
    }

    let n_pool = pool.len() as f64;
    let mut candidates: Vec<(usize, u32, bool, f64, f64)> = Vec::new();
    for (f, &split_cnt) in split_counts.iter().enumerate().take(slot_nf) {
        if matches!(f, 28..=30) {
            continue;
        }
        let mut sum = 0.0;
        let mut min_v = f64::INFINITY;
        let mut max_v = f64::NEG_INFINITY;
        for &idx in &pool {
            let v = features[idx].get(f).copied().unwrap_or(0.0);
            let v = if v.is_finite() { v } else { 0.0 };
            sum += v;
            if v < min_v {
                min_v = v;
            }
            if v > max_v {
                max_v = v;
            }
        }
        let range = (max_v - min_v).max(0.0);
        if range <= 1e-6 {
            continue;
        }
        let mean = sum / n_pool;
        let mut var_sum = 0.0;
        for &idx in &pool {
            let v = features[idx].get(f).copied().unwrap_or(0.0);
            let v = if v.is_finite() { v } else { 0.0 };
            let d = v - mean;
            var_sum += d * d;
        }
        let raw_std = (var_sum / n_pool).sqrt();
        if raw_std <= 1e-6 {
            continue;
        }
        // Floor std at 20% of range so rare binary/skill-level features contribute ~5.0 z-units
        // (cleanly rejecting mismatched skill-level comps without blowing up on singletons).
        let eff_std = raw_std.max(0.20 * range).max(1e-3);
        candidates.push((f, split_cnt, f < 28, mean, 1.0 / eff_std));
    }

    if candidates.is_empty() {
        return None;
    }

    candidates.sort_by(|a, b| {
        b.1.cmp(&a.1)
            .then_with(|| b.2.cmp(&a.2))
            .then_with(|| a.0.cmp(&b.0))
    });
    candidates.truncate(KNN_MAX_DIMS);
    candidates.sort_by_key(|c| c.0);

    let n_dims = candidates.len();
    let feat_indices: Vec<u16> = candidates.iter().map(|c| c.0 as u16).collect();
    let feat_mean: Vec<f32> = candidates.iter().map(|c| c.3 as f32).collect();
    let feat_inv_std: Vec<f32> = candidates.iter().map(|c| c.4 as f32).collect();

    // Deterministically sample up to KNN_MAX_SAMPLES_PER_SLOT real comps.
    let mut selected = pool;
    if selected.len() > KNN_MAX_SAMPLES_PER_SLOT {
        let mut rng = SplitMix64::new(0x4b4e_4e34u64 ^ (slot_id as u64).wrapping_mul(7919));
        for i in 0..KNN_MAX_SAMPLES_PER_SLOT {
            let j = i + rng.gen_range(selected.len() - i);
            selected.swap(i, j);
        }
        selected.truncate(KNN_MAX_SAMPLES_PER_SLOT);
    }

    let n_samples = selected.len();
    let mut sample_z = Vec::with_capacity(n_samples * n_dims);
    let mut sample_price_d = Vec::with_capacity(n_samples);
    for &idx in &selected {
        for d in 0..n_dims {
            let fi = feat_indices[d] as usize;
            let val = features[idx].get(fi).copied().unwrap_or(0.0) as f32;
            sample_z.push((val - feat_mean[d]) * feat_inv_std[d]);
        }
        sample_price_d.push(y[idx] as f32);
    }

    Some(SlotKnnIndex {
        feat_indices,
        feat_mean,
        feat_inv_std,
        n_samples,
        sample_z,
        sample_price_d,
    })
}

/// Train a full 20-slot strictly-monotonic Quantile GBDT [`GbdtBank`] in parallel via `rayon`.
pub fn train_bank(rows: &[TrainRow], run_cv: bool) -> TrainReport {
    train_bank_with_db(rows, None, run_cv)
}

/// Train a full 20-slot strictly-monotonic Quantile GBDT [`GbdtBank`] with optional `Poe2Db`
/// dynamic per-slot feature names embedded directly into the `POE2TR03` binary.
pub fn train_bank_with_db(rows: &[TrainRow], poe2db: Option<&Poe2Db>, run_cv: bool) -> TrainReport {
    let t0 = Instant::now();

    let mut by_slot: Vec<Vec<&TrainRow>> = (0..NUM_CANONICAL_SLOTS).map(|_| Vec::new()).collect();
    for row in rows {
        if (row.slot_id as usize) < NUM_CANONICAL_SLOTS
            && !row.features.is_empty()
            && row.y.is_finite()
            && row.y >= 0.0
            && row.w.is_finite()
            && row.w > 0.0
        {
            by_slot[row.slot_id as usize].push(row);
        }
    }

    let active_slots: Vec<(u8, Vec<&TrainRow>)> = by_slot
        .into_iter()
        .enumerate()
        .filter(|(_, recs)| recs.len() >= 4)
        .map(|(sid, recs)| (sid as u8, recs))
        .collect();

    let trained: Vec<(u8, SlotGbdt, SlotTrainMetrics)> = active_slots
        .into_par_iter()
        .map(|(slot_id, recs)| {
            let n = recs.len();
            let schema_nf = poe2db
                .and_then(|db| db.slot_feature_schema(slot_id))
                .map(|s| s.feature_names.len())
                .unwrap_or(0);
            let max_row_nf = recs.iter().map(|r| r.features.len()).max().unwrap_or(N_BASE_FEATURES);
            let slot_nf = max_row_nf.max(schema_nf).max(N_BASE_FEATURES);

            let mut feature_names: Vec<String> = if let Some(schema) =
                poe2db.and_then(|db| db.slot_feature_schema(slot_id))
            {
                let mut names = schema.feature_names.clone();
                // Ensure weapon base feature names 0..3 are total_dps/phys_dps/ele_dps
                for (fi, nm) in names.iter_mut().enumerate().take(N_BASE_FEATURES) {
                    *nm = base_feature_name_for_slot(slot_id, fi).to_string();
                }
                while names.len() < slot_nf {
                    names.push(format!("feat_{}", names.len()));
                }
                names.truncate(slot_nf);
                names
            } else {
                (0..slot_nf)
                    .map(|fi| {
                        if fi < N_BASE_FEATURES {
                            base_feature_name_for_slot(slot_id, fi).to_string()
                        } else {
                            format!("feat_{fi}")
                        }
                    })
                    .collect()
            };
            feature_names.truncate(slot_nf);

            let mut features: Vec<Vec<f64>> = Vec::with_capacity(n);
            let mut y = Vec::with_capacity(n);
            let mut y_log = Vec::with_capacity(n);
            let mut w = Vec::with_capacity(n);
            let mut is_live_vec = Vec::with_capacity(n);
            let mut n_live = 0usize;
            for r in &recs {
                let mut v = vec![0.0f64; slot_nf];
                let copy_len = r.features.len().min(slot_nf);
                v[..copy_len].copy_from_slice(&r.features[..copy_len]);
                features.push(v);
                y.push(r.y);
                y_log.push(r.y.ln_1p());
                w.push(r.w);
                is_live_vec.push(r.is_live);
                if r.is_live {
                    n_live += 1;
                }
            }
            let n_anchor = n - n_live;
            let conf = if n_live >= 80 {
                "HIGH"
            } else if n_live >= 20 {
                "MEDIUM"
            } else {
                "PRIOR"
            };
            let cst = slot_monotonic_cst(slot_id, slot_nf);
            let binned = BinnedDataset::build(&features, slot_nf, 255);

            let q50 = fit_huber_bagged(&binned, &features, &y_log, &w, &cst, n_live, 3);
            let q25 = fit_pinball_q30(&binned, &features, &y_log, &w, &q50, &cst, n_live);
            let knn = build_slot_knn_index(&features, &y, &is_live_vec, &q50, slot_nf, slot_id);

            let (med_rel_err_pct, within_50pct, mae_div) = if run_cv && n_live >= 25 && n >= 5 {
                let (m, w50, mae) = run_slot_cv(&features, slot_nf, &y, &y_log, &w, &cst, n_live);
                (Some(m), Some(w50), Some(mae))
            } else {
                (None, None, None)
            };

            let metrics = SlotTrainMetrics {
                slot: slot_id_to_short(slot_id).to_string(),
                slot_id,
                n,
                n_live,
                n_anchor,
                confidence: conf.to_string(),
                med_rel_err_pct,
                within_50pct,
                mae_div,
                q30_trees: q25.tree_offsets.len(),
                q50_trees: q50.tree_offsets.len(),
            };
            (
                slot_id,
                SlotGbdt {
                    n_features: slot_nf,
                    feature_names,
                    q25,
                    q50,
                    knn,
                },
                metrics,
            )
        })
        .collect();

    let mut slots: Vec<Option<SlotGbdt>> = (0..MAX_SLOTS).map(|_| None).collect();
    let mut slot_metrics: Vec<SlotTrainMetrics> = Vec::with_capacity(trained.len());
    for (slot_id, slot_gbdt, metrics) in trained {
        slots[slot_id as usize] = Some(slot_gbdt);
        slot_metrics.push(metrics);
    }
    slot_metrics.sort_by_key(|m| m.slot_id);

    let bank = GbdtBank {
        slots,
        n_features: N_BASE_FEATURES,
    };

    let monotonicity_violations = verify_bank_monotonicity(&bank);

    let cv_meds: Vec<f64> = slot_metrics
        .iter()
        .filter_map(|m| m.med_rel_err_pct)
        .collect();
    let cv_w50s: Vec<f64> = slot_metrics.iter().filter_map(|m| m.within_50pct).collect();
    let cv_maes: Vec<f64> = slot_metrics.iter().filter_map(|m| m.mae_div).collect();

    let mean_med_rel_err_pct = if cv_meds.is_empty() {
        None
    } else {
        Some(round1(cv_meds.iter().sum::<f64>() / cv_meds.len() as f64))
    };
    let mean_within_50pct = if cv_w50s.is_empty() {
        None
    } else {
        Some(round1(cv_w50s.iter().sum::<f64>() / cv_w50s.len() as f64))
    };
    let mean_mae_div = if cv_maes.is_empty() {
        None
    } else {
        Some(round2(cv_maes.iter().sum::<f64>() / cv_maes.len() as f64))
    };

    TrainReport {
        bank,
        slot_metrics,
        mean_med_rel_err_pct,
        mean_within_50pct,
        mean_mae_div,
        monotonicity_violations,
        elapsed_ms: t0.elapsed().as_secs_f64() * 1000.0,
    }
}

/// Feature-specific ascending probe grids for strict monotonicity verification.
fn feature_probe_grid(feat: usize) -> &'static [f64] {
    match feat {
        0..=2 => &[0.0, 80.0, 220.0, 450.0, 850.0, 1400.0], // es/ev/ar or weapon dps
        3..=4 => &[0.0, 50.0, 120.0, 200.0, 320.0],         // life, mana
        5 => &[0.0, 30.0, 60.0, 100.0, 180.0],              // spirit
        6 => &[0.0, 20.0, 30.0, 35.0, 45.0],                // move_speed
        7..=8 => &[0.0, 10.0, 20.0, 32.0, 45.0],            // cast_speed, attack_speed
        9 => &[0.0, 35.0, 75.0, 110.0, 150.0],              // ele_res
        10 => &[0.0, 15.0, 25.0, 35.0, 50.0],               // chaos_res
        11 => &[0.0, 25.0, 50.0, 80.0, 120.0],              // all_attr
        12 => &[0.0, 15.0, 30.0, 50.0, 80.0],               // rarity
        13 => &[0.0, 1.0, 2.0, 3.0],                        // charm_slots
        14..=17 => &[0.0, 1.0, 2.0, 3.0, 5.0, 7.0],         // skill levels
        18..=21 => &[0.0, 40.0, 90.0, 150.0, 240.0],        // %/flat dmg
        22..=23 => &[0.0, 20.0, 45.0, 80.0, 120.0],         // crit chance / multi
        24 => &[0.0, 1.0, 2.0, 3.0],                        // sockets
        25..=27 => &[0.0, 0.5, 1.0],                        // binary flags 25..27
        28 => &[65.0, 75.0, 80.0, 82.0, 84.0],              // ilvl
        29..=30 => &[0.0, 1.0, 2.0, 3.0],                   // open_p, open_s
        _ => &[0.0, 10.0, 30.0, 80.0],                      // dynamic poe2db mod features
    }
}

/// Strictly verify monotonicity across all loaded slots in `bank`.
///
/// Checks paired ascending `+1` feature steps on BOTH raw `q25` (`q30`) and `q50` ensembles
/// plus `p30 <= p50` across zero, mid-tier, endgame, and randomized multi-mod probe vectors
/// as well as actual split thresholds present in the trees. Returns the total violation count
/// (MUST be `0`!).
pub fn verify_bank_monotonicity(bank: &GbdtBank) -> usize {
    let mut violations = 0usize;

    for (slot_id, entry_opt) in bank.slots.iter().enumerate() {
        let Some(entry) = entry_opt else {
            continue;
        };
        let nf = entry.n_features;
        let cst = slot_monotonic_cst(slot_id as u8, nf);

        // Collect actual tree split thresholds per feature (sampled up to 12 per feature).
        let mut tree_thrs: Vec<Vec<f64>> = (0..nf).map(|_| Vec::new()).collect();
        for gbdt in [&entry.q25, &entry.q50] {
            for nd in &gbdt.nodes {
                if nd.is_leaf == 0 && (nd.feat as usize) < nf && nd.val_or_thr.is_finite() {
                    tree_thrs[nd.feat as usize].push(nd.val_or_thr);
                }
            }
        }
        for thrs in &mut tree_thrs {
            thrs.sort_by(f64::total_cmp);
            thrs.dedup();
            if thrs.len() > 12 {
                let step = thrs.len() / 12;
                *thrs = thrs.iter().step_by(step.max(1)).copied().take(12).collect();
            }
        }

        // Build 12 deterministic probe base vectors (zero, low, mid, endgame, random mixes).
        let mut bases: Vec<Vec<f64>> = Vec::with_capacity(12);
        bases.push(vec![0.0; nf]);

        let mut mid = vec![0.0; nf];
        if nf > 24 {
            mid[0] = 250.0;
            mid[3] = 100.0;
            mid[6] = 30.0;
            mid[9] = 70.0;
            mid[10] = 20.0;
            mid[24] = 1.0;
        }
        bases.push(mid);

        let mut hi = vec![0.0; nf];
        if nf > 25 {
            hi[0] = 650.0;
            hi[1] = 500.0;
            hi[3] = 180.0;
            hi[5] = 80.0;
            hi[6] = 35.0;
            hi[9] = 120.0;
            hi[10] = 35.0;
            hi[14] = 2.0;
            hi[15] = 4.0;
            hi[18] = 120.0;
            hi[23] = 45.0;
            hi[24] = 2.0;
            hi[25] = 1.0;
        }
        bases.push(hi);

        let mut rng = SplitMix64::new(0x504f_4532u64 ^ (slot_id as u64).wrapping_mul(1009));
        for _ in 0..9 {
            let mut v = vec![0.0; nf];
            for (f, val) in v.iter_mut().enumerate() {
                let grid = feature_probe_grid(f);
                *val = grid[rng.gen_range(grid.len())];
            }
            bases.push(v);
        }

        for base in &bases {
            if let Some((p30, p50)) = bank.predict(slot_id, base)
                && p30 > p50
            {
                violations += 1;
            }

            for (f, &mono) in cst.iter().enumerate() {
                if mono <= 0 {
                    continue;
                }
                // Skip dynamic features that were never split on in any tree (strictly constant -> 0 violations)
                if f >= N_BASE_FEATURES && tree_thrs[f].is_empty() {
                    continue;
                }
                let mut steps: Vec<f64> = feature_probe_grid(f).to_vec();
                for &t in &tree_thrs[f] {
                    steps.push(t);
                    steps.push(t + 1e-4);
                }
                steps.sort_by(f64::total_cmp);
                steps.dedup();

                let mut prev: Option<(f64, f64, f64, f64)> = None;
                let mut x = base.clone();
                for val in steps {
                    x[f] = val;
                    let q25_log = entry.q25.predict_log(&x);
                    let q50_log = entry.q50.predict_log(&x);
                    let Some((p30, p50)) = bank.predict(slot_id, &x) else {
                        violations += 1;
                        continue;
                    };
                    if p30 > p50 {
                        violations += 1;
                    }
                    if let Some((pq25, pq50, pp30, pp50)) = prev
                        && (q25_log < pq25 || q50_log < pq50 || p30 < pp30 || p50 < pp50)
                    {
                        violations += 1;
                    }
                    prev = Some((q25_log, q50_log, p30, p50));
                }
            }
        }
    }

    violations
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::{SLOT_BOOTS, SLOT_RING};

    fn synthetic_rows(slot_id: u8, n: usize, seed: u64) -> Vec<TrainRow> {
        let mut rng = SplitMix64::new(seed);
        let mut out = Vec::with_capacity(n);
        for i in 0..n {
            let mut x = vec![0.0f64; N_BASE_FEATURES + 2];
            x[0] = (rng.gen_range(700) as f64) + 50.0; // es_q20
            x[3] = rng.gen_range(180) as f64; // life
            x[4] = rng.gen_range(200) as f64; // mana
            x[6] = [0.0, 20.0, 25.0, 30.0, 35.0][rng.gen_range(5)]; // move_speed
            x[9] = rng.gen_range(130) as f64; // ele_res
            x[10] = rng.gen_range(40) as f64; // chaos_res
            x[24] = rng.gen_range(3) as f64; // sockets
            x[25] = if rng.gen_range(5) == 0 { 1.0 } else { 0.0 }; // has_horror

            // Deliberately inject non-monotonic noise & a few troll outlier prices to test
            // both Huber-IRLS robustness AND strict monotonic constraint enforcement!
            let signal = 0.004 * x[0]
                + 0.03 * x[6]
                + 0.005 * x[9]
                + 0.015 * x[10]
                + 0.4 * x[24]
                + 0.8 * x[25]
                - 0.002 * x[4]; // negative mana trend on boots, tested against +1 on ring!
            let noise = ((rng.next_u64() % 1000) as f64 / 1000.0 - 0.5) * 0.4;
            let mut y = (signal + noise).clamp(0.05, 5.5).exp_m1();
            if i % 25 == 0 {
                y = 180.0; // troll ask outlier
            }
            out.push(TrainRow {
                slot_id,
                features: x,
                y,
                w: if i % 4 == 0 { 1.5 } else { 3.0 },
                is_live: i % 5 != 0,
            });
        }
        out
    }

    #[test]
    fn monotonic_constraints_zero_violations_even_with_adversarial_data() {
        let mut rows = synthetic_rows(SLOT_BOOTS, 120, 101);
        rows.extend(synthetic_rows(SLOT_RING, 120, 202));

        // Add strongly inverted samples on feature 0 (es_q20) to verify the trainer STILL
        // enforces 0 monotonicity violations everywhere.
        for k in 0..20 {
            let mut x = vec![0.0f64; N_BASE_FEATURES + 2];
            x[0] = (k as f64) * 40.0;
            rows.push(TrainRow {
                slot_id: SLOT_BOOTS,
                features: x,
                y: (20 - k) as f64,
                w: 5.0,
                is_live: true,
            });
        }

        let report = train_bank(&rows, true);
        assert_eq!(report.bank.loaded_slot_count(), 2);
        assert_eq!(
            report.monotonicity_violations, 0,
            "strict monotonicity must guarantee 0 violations"
        );
        assert!(report.mean_med_rel_err_pct.is_some());
        assert!(report.mean_within_50pct.is_some());
        assert!(report.mean_mae_div.is_some());

        // Verify q30 <= q50 and exact POE2TR02 byte roundtrip.
        let bytes = report.bank.to_bytes();
        let reloaded = GbdtBank::load_from_bytes(&bytes).expect("reload trained POE2TR02");
        assert_eq!(verify_bank_monotonicity(&reloaded), 0);
        for row in rows.iter().take(40) {
            let (p30_a, p50_a) = report.bank.predict(row.slot_id as usize, &row.features).unwrap();
            let (p30_b, p50_b) = reloaded.predict(row.slot_id as usize, &row.features).unwrap();
            assert_eq!(p30_a, p30_b);
            assert_eq!(p50_a, p50_b);
            assert!(p30_a <= p50_a);
        }
    }

    #[test]
    fn pinball_q30_tracks_below_q50_on_noisy_distribution() {
        let rows = synthetic_rows(SLOT_BOOTS, 160, 777);
        let report = train_bank(&rows, false);
        let entry = report.bank.slots[SLOT_BOOTS as usize].as_ref().unwrap();
        let mut below_or_eq = 0usize;
        let mut sum_q30 = 0.0;
        let mut sum_q50 = 0.0;
        for row in &rows {
            let q30_log = entry.q25.predict_log(&row.features);
            let q50_log = entry.q50.predict_log(&row.features);
            sum_q30 += q30_log;
            sum_q50 += q50_log;
            if q30_log <= q50_log + 1e-6 {
                below_or_eq += 1;
            }
            let (p30, p50) = report.bank.predict(SLOT_BOOTS as usize, &row.features).unwrap();
            assert!(p30 <= p50);
        }
        let mean_q30 = sum_q30 / rows.len() as f64;
        let mean_q50 = sum_q50 / rows.len() as f64;
        assert!(
            mean_q30 < mean_q50,
            "expected Pinball-IRLS q30 mean ({mean_q30:.4}) < q50 mean ({mean_q50:.4})"
        );
        assert!(
            below_or_eq >= (rows.len() * 65) / 100,
            "expected raw q30 <= q50 on majority of outlier-injected rows, got {below_or_eq}/{}",
            rows.len()
        );
    }

    #[test]
    fn binned_dataset_threshold_equivalence() {
        let rows = synthetic_rows(SLOT_BOOTS, 300, 999);
        let feats: Vec<Vec<f64>> = rows.iter().map(|r| r.features.clone()).collect();
        let nf = N_BASE_FEATURES + 2;
        let binned = BinnedDataset::build(&feats, nf, 64);
        for f in 0..nf {
            let col = binned.feature_col(f);
            for (b, &thr) in binned.thresholds[f].iter().enumerate() {
                for (i, row) in feats.iter().enumerate() {
                    let by_bin = (col[i] as usize) <= b;
                    let by_val = row[f] <= thr;
                    assert_eq!(
                        by_bin, by_val,
                        "bin/threshold mismatch feat={f} sample={i} bin={} b={b} val={} thr={thr}",
                        col[i], row[f]
                    );
                }
            }
        }
    }

    #[test]
    fn knn_local_comp_density_distinguishes_dense_cluster_from_sparse_outlier() {
        use crate::gbdt::CompConfidence;
        use crate::state::SLOT_FOCUS;

        // Build 60 typical caster Foci (ES 180..280, spell_dmg 40..90, minion_lvl = 0)
        // plus 2 rare minion Foci (ES 160, minion_lvl = 1) — NO 420 ES + +1 Minion comps!
        let mut rows = Vec::new();
        for i in 0..60 {
            let mut x = vec![0.0f64; N_BASE_FEATURES];
            x[0] = 180.0 + ((i % 10) as f64) * 10.0; // es_q20
            x[9] = 40.0 + ((i % 6) as f64) * 8.0; // ele_res
            x[18] = 50.0 + ((i % 5) as f64) * 10.0; // spell_dmg
            rows.push(TrainRow {
                slot_id: SLOT_FOCUS,
                features: x,
                y: 2.0 + ((i % 5) as f64) * 0.5,
                w: 3.0,
                is_live: true,
            });
        }
        for i in 0..2 {
            let mut x = vec![0.0f64; N_BASE_FEATURES];
            x[0] = 160.0 + (i as f64) * 15.0;
            x[14] = 1.0; // +1 Minion Skills
            rows.push(TrainRow {
                slot_id: SLOT_FOCUS,
                features: x,
                y: 6.0,
                w: 3.0,
                is_live: true,
            });
        }

        let report = train_bank(&rows, false);
        let bytes = report.bank.to_bytes();
        assert_eq!(&bytes[0..8], b"POE2TR04");
        let reloaded = GbdtBank::load_from_bytes(&bytes).expect("reload POE2TR04");

        // Dense typical Focus -> HIGH confidence with knn_median_div near ~3d
        let mut dense_q = vec![0.0f64; N_BASE_FEATURES];
        dense_q[0] = 225.0;
        dense_q[9] = 60.0;
        dense_q[18] = 70.0;
        let d_dense = reloaded.local_comp_density(SLOT_FOCUS as usize, &dense_q);
        assert_eq!(d_dense.confidence, CompConfidence::High, "{d_dense:?}");
        assert!(d_dense.local_k_comps >= 8, "{d_dense:?}");
        assert!(d_dense.knn_median_div.is_some());

        // Sparse outlier: 420 ES + +1 Minion Focus -> LOW confidence (<3 comps)
        let mut sparse_q = vec![0.0f64; N_BASE_FEATURES];
        sparse_q[0] = 420.0;
        sparse_q[14] = 1.0;
        let d_sparse = reloaded.local_comp_density(SLOT_FOCUS as usize, &sparse_q);
        assert_eq!(d_sparse.confidence, CompConfidence::Low, "{d_sparse:?}");
        assert!(d_sparse.local_k_comps < 3, "{d_sparse:?}");
    }
}
