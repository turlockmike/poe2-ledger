//! Exact odds for drawing new mods one at a time by weight: Exalted Orbs, Chaos Orbs, Forgemarks and the
//! Well of Souls. The craft simulator and the craft advisor both use this.
//!
//! No two drawn mods share a mod group. The Well of Souls offers [`WELL_CHOICES`] mods:
//! - With a Lord omen: that Lord's mods first, then ordinary mods ([`LORD_FILL`]).
//! - Without one: 1 Desecrated-only mod for certain, and each other choice is one 8% of the time
//!   ([`WELL_SPLIT`]). The rest are ordinary mods at their usual weight.
//! - When one kind runs out, the other kind fills the offer. Below item level 65, or where a slot has no
//!   Desecrated-only mods, every choice is therefore an ordinary mod.

use crate::estimates::{
    EXTRA_DESECRATED_ONLY_CHANCE, Estimate, HIDDEN_ORDINARY_WEIGHTS, HIDDEN_WEIGHTS, LORD_FILL, WELL_SPLIT,
};
use crate::poe2db::PooledTier;

/// Mods the Well of Souls offers.
pub const WELL_CHOICES: usize = 3;

/// Whether two mods exclude each other. `Strength|Dexterity` is one mod in two groups, and an item or an
/// offer never holds two mods that share one. A mod without a group stands alone.
pub fn shares_group(a: &str, b: &str) -> bool {
    a.split('|').any(|g| !g.is_empty() && b.split('|').any(|h| g.eq_ignore_ascii_case(h)))
}

/// One mod that can be drawn.
#[derive(Clone, Debug)]
pub struct DrawMod {
    /// Its mod groups, separated by `|`.
    pub groups: String,
    pub weight: f64,
    /// False when `weight` is a guess because the data hides it.
    pub weight_known: bool,
    /// Only the Well of Souls can add it.
    pub desecrated_only: bool,
}

impl From<&PooledTier> for DrawMod {
    fn from(t: &PooledTier) -> Self {
        Self {
            groups: t.family.clone(),
            weight: f64::from(t.weight),
            weight_known: t.weight_known,
            desecrated_only: t.desecrated_only,
        }
    }
}

const ORDINARY: usize = 0;
const DESECRATED_ONLY: usize = 1;

/// Mods of one kind in the same groups. A draw takes the whole row out.
struct Row {
    kind: usize,
    groups: String,
    weight: f64,
    /// This row and every other row that shares a group with it.
    conflicts: Vec<usize>,
    /// True when `conflicts` contains only this row itself (`[i]`).
    self_only_conflict: bool,
    /// True when `conflicts` contains at least one row of the opposite kind (`1 - kind`).
    conflicts_other_kind: bool,
}

/// What is left to draw, per kind.
#[derive(Clone, Copy, Default)]
struct Left {
    rows: [usize; 2],
    weight: [f64; 2],
    miss: [f64; 2],
}

/// Weighted draws from a fixed list of mods.
pub struct Draw {
    rows: Vec<Row>,
    /// Row indices grouped by kind (`ORDINARY = 0`, `DESECRATED_ONLY = 1`).
    kind_rows: [Vec<usize>; 2],
    /// True when any row conflicts with a row of the opposite kind.
    any_cross_kind_conflict: bool,
    /// Maximum number of same-kind rows (including itself) any row of kind `k` can eliminate.
    max_same_kind_conflicts: [usize; 2],
    /// True when every row of kind `k` only conflicts with itself.
    all_self_only: [bool; 2],
    /// The row and weight of each mod, or `None` for a mod that cannot be drawn.
    mods: Vec<Option<(usize, f64)>>,
    /// The ways the draws can go: a chance, and the kind each draw takes while it lasts.
    plans: Vec<(f64, Vec<usize>)>,
    estimates: Vec<&'static Estimate>,
    ordinary_choices: usize,
    shows_all_desecrated_only: bool,
}

impl Draw {
    /// `draws` mods from one pool, by weight.
    pub fn by_weight(mods: &[DrawMod], draws: usize) -> Self {
        let mut this = Self::new(mods, |_| ORDINARY);
        this.plans = vec![(1.0, vec![ORDINARY; draws])];
        this.ordinary_choices = draws;
        if mods.iter().any(|m| !m.weight_known) {
            this.estimates.push(&HIDDEN_ORDINARY_WEIGHTS);
        }
        this
    }

    /// What the Well of Souls offers. With `lord`, the Desecrated-only `mods` are those of one Lord.
    pub fn well(mods: &[DrawMod], lord: bool, choices: usize) -> Self {
        let mut this = Self::new(mods, |m| if m.desecrated_only { DESECRATED_ONLY } else { ORDINARY });
        let hidden = |kind| mods.iter().any(|m| m.desecrated_only == (kind == DESECRATED_ONLY) && !m.weight_known);
        let offered = this.rows.iter().filter(|r| r.kind == DESECRATED_ONLY).count();
        if offered == 0 || choices == 0 {
            this.plans = vec![(1.0, vec![ORDINARY; choices])];
            this.ordinary_choices = choices;
            if hidden(ORDINARY) {
                this.estimates.push(&HIDDEN_ORDINARY_WEIGHTS);
            }
            return this;
        }
        if !lord {
            // Each choice after the first is Desecrated-only with chance `p`, independently.
            let p = EXTRA_DESECRATED_ONLY_CHANCE;
            let extra = choices - 1;
            let mut chance = (1.0 - p).powi(extra as i32);
            for n in 0..=extra {
                let mut kinds = vec![DESECRATED_ONLY; n + 1];
                kinds.resize(choices, ORDINARY);
                this.plans.push((chance, kinds));
                chance *= p / (1.0 - p) * (extra - n) as f64 / (n + 1) as f64;
            }
            this.ordinary_choices = extra;
            this.estimates.push(&WELL_SPLIT);
            if hidden(DESECRATED_ONLY) {
                this.estimates.push(&HIDDEN_WEIGHTS);
            }
            if hidden(ORDINARY) {
                this.estimates.push(&HIDDEN_ORDINARY_WEIGHTS);
            }
            return this;
        }
        this.plans = vec![(1.0, vec![DESECRATED_ONLY; choices])];
        let drawable = mods.iter().filter(|m| m.desecrated_only && m.weight > 0.0).count();
        let shown = this.fewest_desecrated_only(&mut vec![0; this.rows.len()], choices);
        this.ordinary_choices = choices - shown;
        this.shows_all_desecrated_only = shown == drawable;
        if this.ordinary_choices > 0 {
            this.estimates.push(&LORD_FILL);
        }
        if hidden(DESECRATED_ONLY) && !this.shows_all_desecrated_only {
            this.estimates.push(&HIDDEN_WEIGHTS);
        }
        if hidden(ORDINARY) && this.ordinary_choices > 0 {
            this.estimates.push(&HIDDEN_ORDINARY_WEIGHTS);
        }
        this
    }

    fn new(mods: &[DrawMod], kind_of: impl Fn(&DrawMod) -> usize) -> Self {
        let mut rows: Vec<Row> = Vec::new();
        let mods = mods
            .iter()
            .map(|m| {
                if !m.weight.is_finite() || m.weight <= 0.0 {
                    return None;
                }
                let kind = kind_of(m);
                let same = |r: &Row| r.kind == kind && !m.groups.is_empty() && r.groups.eq_ignore_ascii_case(&m.groups);
                let row = rows.iter().position(same).unwrap_or_else(|| {
                    rows.push(Row {
                        kind,
                        groups: m.groups.clone(),
                        weight: 0.0,
                        conflicts: Vec::new(),
                        self_only_conflict: true,
                        conflicts_other_kind: false,
                    });
                    rows.len() - 1
                });
                rows[row].weight += m.weight;
                Some((row, m.weight))
            })
            .collect();
        let mut any_cross_kind_conflict = false;
        let mut max_same_kind_conflicts = [0usize; 2];
        let mut all_self_only = [true; 2];
        for i in 0..rows.len() {
            let conflicts: Vec<usize> = (0..rows.len())
                .filter(|&j| i == j || shares_group(&rows[i].groups, &rows[j].groups))
                .collect();
            let self_only = conflicts.len() == 1;
            let k_i = rows[i].kind;
            let mut same_k = 0usize;
            let mut other_k = false;
            for &j in &conflicts {
                if rows[j].kind == k_i {
                    same_k += 1;
                } else {
                    other_k = true;
                }
            }
            if other_k {
                any_cross_kind_conflict = true;
            }
            if same_k > max_same_kind_conflicts[k_i] {
                max_same_kind_conflicts[k_i] = same_k;
            }
            if !self_only {
                all_self_only[k_i] = false;
            }
            rows[i].conflicts = conflicts;
            rows[i].self_only_conflict = self_only;
            rows[i].conflicts_other_kind = other_k;
        }
        let mut kind_rows = [Vec::new(), Vec::new()];
        for (i, row) in rows.iter().enumerate() {
            kind_rows[row.kind].push(i);
        }
        Self {
            rows,
            kind_rows,
            any_cross_kind_conflict,
            max_same_kind_conflicts,
            all_self_only,
            mods,
            plans: Vec::new(),
            estimates: Vec::new(),
            ordinary_choices: 0,
            shows_all_desecrated_only: false,
        }
    }

    /// The assumptions these odds depend on.
    pub fn estimates(&self) -> &[&'static Estimate] {
        &self.estimates
    }

    /// The most choices that can be ordinary mods.
    pub fn ordinary_choices(&self) -> usize {
        self.ordinary_choices
    }

    /// Whether every Desecrated-only mod is certain to be offered.
    pub fn shows_all_desecrated_only(&self) -> bool {
        self.shows_all_desecrated_only
    }

    /// Chance that at least one drawn mod is a hit.
    pub fn hit_prob(&self, is_hit: impl Fn(usize) -> bool) -> f64 {
        let mut miss = vec![0.0; self.rows.len()];
        let mut any = false;
        for (i, &(row, weight)) in self.mods.iter().enumerate().filter_map(|(i, m)| Some((i, m.as_ref()?))) {
            if is_hit(i) {
                any = true;
            } else {
                miss[row] += weight;
            }
        }
        if !any {
            return 0.0;
        }
        let p = 1.0 - self.miss_prob(&miss);
        // Rounding in a certain miss must not look like a tiny chance.
        if p < 1e-12 { 0.0 } else { p.min(1.0) }
    }

    /// Chance of each mod being the best one drawn, when `mods` were given best first.
    pub fn best_of(&self) -> Vec<f64> {
        // O(M) zero-allocation exact fast path for single draws (Exalt, Regal, Chaos, Forgemark, Transmute).
        if self.plans.len() == 1 && self.plans[0].1.len() == 1 {
            let wanted = self.plans[0].1[0];
            let active_kind = if !self.kind_rows[wanted].is_empty() {
                wanted
            } else {
                1 - wanted
            };
            let total_w: f64 = self.kind_rows[active_kind]
                .iter()
                .map(|&i| self.rows[i].weight)
                .sum();
            if total_w <= 0.0 {
                return vec![0.0; self.mods.len()];
            }
            let inv_w = self.plans[0].0 / total_w;
            return self
                .mods
                .iter()
                .map(|m| {
                    let Some((row, weight)) = *m else { return 0.0 };
                    if self.rows[row].kind != active_kind {
                        return 0.0;
                    }
                    let p = weight * inv_w;
                    if p < 1e-12 { 0.0 } else { p.min(1.0) }
                })
                .collect();
        }

        let mut miss: Vec<f64> = self.rows.iter().map(|r| r.weight).collect();
        let mut left = Left::default();
        for row in &self.rows {
            left.rows[row.kind] += 1;
            left.weight[row.kind] += row.weight;
            left.miss[row.kind] += row.weight;
        }

        // Exact factored fast path when no row conflicts across kinds and every plan's per-kind
        // draw counts (<= 3) can never exhaust that kind and fall back to the other kind.
        // Because each step of `best_of` mutates `miss[row]` for only ONE kind `rk`, the other
        // kind's exact draw probabilities stay cached unchanged, and 2-draw pure sums update in O(1)!
        let can_factor = !self.any_cross_kind_conflict
            && !self.plans.is_empty()
            && self.plans.iter().all(|(_, kinds)| {
                let mut cnt = [0usize; 2];
                for &k in kinds {
                    cnt[k] += 1;
                }
                cnt[0] <= 3
                    && cnt[1] <= 3
                    && (cnt[0] == 0
                        || left.rows[0] > (cnt[0] - 1) * self.max_same_kind_conflicts[0])
                    && (cnt[1] == 0
                        || left.rows[1] > (cnt[1] - 1) * self.max_same_kind_conflicts[1])
            });

        if can_factor {
            let mut plan_counts: Vec<(f64, usize, usize)> = Vec::with_capacity(self.plans.len());
            let mut max_d = [0usize; 2];
            for (chance, kinds) in &self.plans {
                let mut c0 = 0usize;
                let mut c1 = 0usize;
                for &k in kinds {
                    if k == ORDINARY {
                        c0 += 1;
                    } else {
                        c1 += 1;
                    }
                }
                if c0 > max_d[0] {
                    max_d[0] = c0;
                }
                if c1 > max_d[1] {
                    max_d[1] = c1;
                }
                plan_counts.push((*chance, c0, c1));
            }

            // Precompute O(1) incremental accumulators `(A, B)` for `d == 2` when all rows of
            // kind `k` are self-only conflicting: `P_2(k) = (M_k * A_k - B_k) / W_k`.
            let mut inv_rem_w: Vec<f64> = vec![0.0; self.rows.len()];
            let mut acc_a = [0.0_f64; 2];
            let mut acc_b = [0.0_f64; 2];
            for k in 0..2 {
                if self.all_self_only[k] && max_d[k] >= 2 {
                    let w_k = left.weight[k];
                    for &i in &self.kind_rows[k] {
                        let rem = w_k - self.rows[i].weight;
                        let inv = if rem > 0.0 { 1.0 / rem } else { 0.0 };
                        inv_rem_w[i] = inv;
                        let m_i = miss[i];
                        acc_a[k] += m_i * inv;
                        acc_b[k] += m_i * m_i * inv;
                    }
                }
            }

            let mut gone = vec![0u32; self.rows.len()];
            let mut pure_p = [[1.0_f64; 4]; 2];
            for k in 0..2 {
                for d in 1..=max_d[k] {
                    pure_p[k][d] =
                        self.pure_kind_miss(k, d, &miss, left, &mut gone, (acc_a[k], acc_b[k]));
                }
            }

            let mut nothing_better = 1.0;
            return self
                .mods
                .iter()
                .map(|m| {
                    let Some((row, weight)) = *m else { return 0.0 };
                    let rk = self.rows[row].kind;
                    let prev = miss[row];
                    let next = (prev - weight).max(0.0);
                    miss[row] = next;
                    left.miss[rk] = (left.miss[rk] - (prev - next)).max(0.0);
                    if self.all_self_only[rk] && max_d[rk] >= 2 {
                        let inv = inv_rem_w[row];
                        acc_a[rk] += (next - prev) * inv;
                        acc_b[rk] += (next * next - prev * prev) * inv;
                    }
                    if nothing_better <= 1e-15 {
                        return 0.0;
                    }
                    for d in 1..=max_d[rk] {
                        pure_p[rk][d] = self.pure_kind_miss(
                            rk,
                            d,
                            &miss,
                            left,
                            &mut gone,
                            (acc_a[rk], acc_b[rk]),
                        );
                    }
                    let this_neither: f64 = plan_counts
                        .iter()
                        .map(|&(chance, c0, c1)| chance * pure_p[0][c0] * pure_p[1][c1])
                        .sum();
                    let p = nothing_better - this_neither;
                    nothing_better = this_neither;
                    if p < 1e-12 { 0.0 } else { p }
                })
                .collect();
        }

        let mut gone = vec![0u32; self.rows.len()];
        let mut nothing_better = 1.0;
        self.mods
            .iter()
            .map(|m| {
                let Some((row, weight)) = *m else { return 0.0 };
                let prev = miss[row];
                let next = (prev - weight).max(0.0);
                miss[row] = next;
                left.miss[self.rows[row].kind] =
                    (left.miss[self.rows[row].kind] - (prev - next)).max(0.0);
                if nothing_better <= 1e-15 {
                    return 0.0;
                }
                let this_neither = self.miss_prob_with_buf(&miss, left, &mut gone);
                let p = nothing_better - this_neither;
                nothing_better = this_neither;
                if p < 1e-12 { 0.0 } else { p }
            })
            .collect()
    }

    /// Exact probability that `d` (`1..=3`) draws from pure kind `k` (guaranteed not to exhaust
    /// kind `k`) all miss, with zero `gone` mutations for self-only rows and `O(1)` for `d == 2`
    /// when `all_self_only[k]`.
    fn pure_kind_miss(
        &self,
        k: usize,
        d: usize,
        miss: &[f64],
        left: Left,
        gone: &mut [u32],
        (acc_a, acc_b): (f64, f64),
    ) -> f64 {
        let m_k = left.miss[k];
        if m_k <= 0.0 {
            return 0.0;
        }
        let w_k = left.weight[k];
        if d == 1 {
            return (m_k / w_k).clamp(0.0, 1.0);
        }
        if d == 2 {
            if self.all_self_only[k] {
                return ((m_k * acc_a - acc_b) / w_k).clamp(0.0, 1.0);
            }
            return self.miss_pair_same_kind(k, miss, gone, left);
        }
        // d == 3
        if self.all_self_only[k] {
            let inv_w = 1.0 / w_k;
            let krows = &self.kind_rows[k];
            let mut total = 0.0;
            for &i in krows {
                let m_i = miss[i];
                if m_i <= 0.0 {
                    continue;
                }
                let w_1 = w_k - self.rows[i].weight;
                let m_1 = m_k - m_i;
                if m_1 <= 0.0 || w_1 <= 0.0 {
                    continue;
                }
                let inv_w1 = 1.0 / w_1;
                let mut inner = 0.0;
                for &j in krows {
                    if j == i {
                        continue;
                    }
                    let m_j = miss[j];
                    if m_j <= 0.0 {
                        continue;
                    }
                    let m_2 = m_1 - m_j;
                    if m_2 <= 0.0 {
                        continue;
                    }
                    let w_2 = w_1 - self.rows[j].weight;
                    inner += m_j * inv_w1 * (m_2 / w_2).clamp(0.0, 1.0);
                }
                total += m_i * inv_w * inner;
            }
            return total.clamp(0.0, 1.0);
        }
        let kinds = [k, k, k];
        self.miss_rest(&kinds, miss, gone, left)
    }

    /// Zero-mutation exact 2-draw same-kind miss probability (`[k, k]`) with general conflicts.
    fn miss_pair_same_kind(&self, kind: usize, miss: &[f64], gone: &[u32], left: Left) -> f64 {
        if left.miss[kind] <= 0.0 {
            return 0.0;
        }
        let inv_w = 1.0 / left.weight[kind];
        let other = 1 - kind;
        let mut sum = 0.0;
        for &i in &self.kind_rows[kind] {
            if gone[i] > 0 || miss[i] <= 0.0 {
                continue;
            }
            let row = &self.rows[i];
            let next_p = if row.self_only_conflict {
                if left.rows[kind] > 1 {
                    ((left.miss[kind] - miss[i]) / (left.weight[kind] - row.weight)).clamp(0.0, 1.0)
                } else if left.rows[other] > 0 {
                    (left.miss[other] / left.weight[other]).clamp(0.0, 1.0)
                } else {
                    1.0
                }
            } else {
                let mut rem_r_k = left.rows[kind];
                let mut rem_w_k = left.weight[kind];
                let mut rem_m_k = left.miss[kind];
                let mut rem_r_o = left.rows[other];
                let mut rem_w_o = left.weight[other];
                let mut rem_m_o = left.miss[other];
                for &j in &row.conflicts {
                    if gone[j] == 0 {
                        if self.rows[j].kind == kind {
                            rem_r_k -= 1;
                            rem_w_k -= self.rows[j].weight;
                            rem_m_k -= miss[j];
                        } else {
                            rem_r_o -= 1;
                            rem_w_o -= self.rows[j].weight;
                            rem_m_o -= miss[j];
                        }
                    }
                }
                if rem_r_k > 0 {
                    (rem_m_k / rem_w_k).clamp(0.0, 1.0)
                } else if rem_r_o > 0 {
                    (rem_m_o / rem_w_o).clamp(0.0, 1.0)
                } else {
                    1.0
                }
            };
            sum += miss[i] * inv_w * next_p;
        }
        sum
    }

    /// Zero-mutation exact 2-draw cross-kind miss probability (`[kind, wanted1]` with `kind != wanted1`).
    fn miss_pair_cross_kind(
        &self,
        kind: usize,
        wanted1: usize,
        miss: &[f64],
        gone: &[u32],
        left: Left,
    ) -> f64 {
        if left.miss[kind] <= 0.0 {
            return 0.0;
        }
        let inv_w = 1.0 / left.weight[kind];
        let base_p1 = (left.miss[wanted1] / left.weight[wanted1]).clamp(0.0, 1.0);
        let mut no_cross_miss = 0.0;
        let mut sum = 0.0;
        for &i in &self.kind_rows[kind] {
            if gone[i] > 0 || miss[i] <= 0.0 {
                continue;
            }
            let row = &self.rows[i];
            if !row.conflicts_other_kind {
                no_cross_miss += miss[i];
                continue;
            }
            let mut rem_r_1 = left.rows[wanted1];
            let mut rem_w_1 = left.weight[wanted1];
            let mut rem_m_1 = left.miss[wanted1];
            let mut rem_r_0 = left.rows[kind];
            let mut rem_w_0 = left.weight[kind];
            let mut rem_m_0 = left.miss[kind];
            for &j in &row.conflicts {
                if gone[j] == 0 {
                    if self.rows[j].kind == wanted1 {
                        rem_r_1 -= 1;
                        rem_w_1 -= self.rows[j].weight;
                        rem_m_1 -= miss[j];
                    } else {
                        rem_r_0 -= 1;
                        rem_w_0 -= self.rows[j].weight;
                        rem_m_0 -= miss[j];
                    }
                }
            }
            let next_p = if rem_r_1 > 0 {
                (rem_m_1 / rem_w_1).clamp(0.0, 1.0)
            } else if rem_r_0 > 0 {
                (rem_m_0 / rem_w_0).clamp(0.0, 1.0)
            } else {
                1.0
            };
            sum += miss[i] * inv_w * next_p;
        }
        sum + no_cross_miss * inv_w * base_p1
    }

    /// Chance that no drawn mod is a hit, given each row's weight that is not one.
    fn miss_prob(&self, miss: &[f64]) -> f64 {
        let mut left = Left::default();
        for (row, m) in self.rows.iter().zip(miss) {
            left.rows[row.kind] += 1;
            left.weight[row.kind] += row.weight;
            left.miss[row.kind] += m;
        }
        let mut gone = vec![0u32; self.rows.len()];
        self.miss_prob_with_buf(miss, left, &mut gone)
    }

    fn miss_prob_with_buf(&self, miss: &[f64], left: Left, gone: &mut [u32]) -> f64 {
        self.plans
            .iter()
            .map(|(chance, kinds)| chance * self.miss_rest(kinds, miss, gone, left))
            .sum()
    }

    fn miss_rest(&self, kinds: &[usize], miss: &[f64], gone: &mut [u32], left: Left) -> f64 {
        let Some((&wanted, rest)) = kinds.split_first() else { return 1.0 };
        let Some(kind) = [wanted, 1 - wanted].into_iter().find(|&k| left.rows[k] > 0) else {
            return 1.0;
        };
        if rest.is_empty() {
            return (left.miss[kind] / left.weight[kind]).clamp(0.0, 1.0);
        }
        if left.miss[kind] <= 0.0 {
            return 0.0;
        }
        if rest.len() == 1 {
            let wanted1 = rest[0];
            if kind == wanted1 || left.rows[wanted1] == 0 {
                return self.miss_pair_same_kind(kind, miss, gone, left);
            }
            return self.miss_pair_cross_kind(kind, wanted1, miss, gone, left);
        }
        let inv_w = 1.0 / left.weight[kind];
        // Depth-3 cross-kind factoring: when `kind` differs from both remaining draws `[k1, k2]`
        // and `k1` cannot exhaust into `kind`, every non-cross-conflicting row of `kind` shares
        // the exact same remaining `miss_rest(rest, ...)` value!
        if rest.len() == 2
            && kind != rest[0]
            && kind != rest[1]
            && left.rows[rest[0]] > self.max_same_kind_conflicts[rest[0]]
        {
            let shared_rest = self.miss_rest(rest, miss, gone, left);
            let mut no_cross_miss = 0.0;
            let mut sum = 0.0;
            for &i in &self.kind_rows[kind] {
                if gone[i] > 0 || miss[i] <= 0.0 {
                    continue;
                }
                if !self.rows[i].conflicts_other_kind {
                    no_cross_miss += miss[i];
                    continue;
                }
                let mut after = left;
                self.take(i, gone, |j| {
                    let k = self.rows[j].kind;
                    after.rows[k] -= 1;
                    after.weight[k] -= self.rows[j].weight;
                    after.miss[k] -= miss[j];
                });
                sum += miss[i] * inv_w * self.miss_rest(rest, miss, gone, after);
                self.put_back(i, gone);
            }
            return sum + no_cross_miss * inv_w * shared_rest;
        }
        let mut sum = 0.0;
        for &i in &self.kind_rows[kind] {
            if gone[i] > 0 || miss[i] <= 0.0 {
                continue;
            }
            let mut after = left;
            self.take(i, gone, |j| {
                let k = self.rows[j].kind;
                after.rows[k] -= 1;
                after.weight[k] -= self.rows[j].weight;
                after.miss[k] -= miss[j];
            });
            sum += miss[i] * inv_w * self.miss_rest(rest, miss, gone, after);
            self.put_back(i, gone);
        }
        sum
    }

    /// Take row `i` and all it excludes out of the pool; `on_gone` gets each row that was still in.
    fn take(&self, i: usize, gone: &mut [u32], mut on_gone: impl FnMut(usize)) {
        for &j in &self.rows[i].conflicts {
            if gone[j] == 0 {
                on_gone(j);
            }
            gone[j] += 1;
        }
    }

    fn put_back(&self, i: usize, gone: &mut [u32]) {
        for &j in &self.rows[i].conflicts {
            gone[j] -= 1;
        }
    }

    /// The fewest Desecrated-only mods that fill up to `choices` choices, whichever are drawn first.
    fn fewest_desecrated_only(&self, gone: &mut [u32], choices: usize) -> usize {
        if choices == 0 {
            return 0;
        }
        let mut fewest = None;
        for i in 0..self.rows.len() {
            if self.rows[i].kind != DESECRATED_ONLY || gone[i] > 0 {
                continue;
            }
            self.take(i, gone, |_| {});
            let n = 1 + self.fewest_desecrated_only(gone, choices - 1);
            self.put_back(i, gone);
            fewest = Some(fewest.map_or(n, |f: usize| f.min(n)));
        }
        fewest.unwrap_or(0)
    }
}

/// Chance of a hit in one offer or any of `rerolls` full rerolls of it (Omen of Abyssal Echoes).
pub fn with_rerolls(hit_prob: f64, rerolls: u8) -> f64 {
    1.0 - (1.0 - hit_prob).powi(1 + i32::from(rerolls))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn m(groups: &str, weight: f64, desecrated_only: bool) -> DrawMod {
        DrawMod { groups: groups.into(), weight, weight_known: !desecrated_only, desecrated_only }
    }

    fn close(got: f64, want: f64) {
        assert!((got - want).abs() < 1e-12, "got {got}, want {want}");
    }

    #[test]
    fn a_mod_in_two_groups_excludes_both() {
        assert!(shares_group("Strength|Dexterity", "Dexterity"));
        assert!(shares_group("strength", "Dexterity|Strength"));
        assert!(!shares_group("Strength|Dexterity", "Intelligence"));
        assert!(!shares_group("", ""));
        // C is drawn first (1/4), or after A|B (1/4), or in half the draws after A or B (1/2).
        let draw = Draw::by_weight(&[m("A|B", 1.0, false), m("A", 1.0, false), m("B", 1.0, false), m("C", 1.0, false)], 2);
        close(draw.hit_prob(|i| i == 3), 0.75);
    }

    #[test]
    fn plain_well_mixes_the_two_kinds_as_estimated() {
        let mut mods: Vec<DrawMod> = (0..10).map(|i| m(&format!("D{i}"), 1.0, true)).collect();
        mods.extend((0..10).map(|i| m(&format!("O{i}"), 100.0, false)));
        let well = Draw::well(&mods, false, WELL_CHOICES);
        close(well.hit_prob(|i| i < 10), 1.0);
        // One named Desecrated-only mod of 10 is offered n times in 10 when n choices are of that kind.
        close(well.hit_prob(|i| i == 0), 0.8464 * 0.1 + 0.1472 * 0.2 + 0.0064 * 0.3);
        close(well.hit_prob(|i| i == 10), 0.8464 * 0.2 + 0.1472 * 0.1);
        assert_eq!(well.estimates(), [&WELL_SPLIT, &HIDDEN_WEIGHTS]);
        close(well.best_of().iter().sum(), 1.0);
    }

    #[test]
    fn either_kind_fills_in_for_the_other() {
        let ordinary: Vec<DrawMod> = (0..4).map(|i| m(&format!("O{i}"), 1.0, false)).collect();
        let well = Draw::well(&ordinary, false, WELL_CHOICES);
        close(well.hit_prob(|i| i == 0), 0.75);
        assert!(well.estimates().is_empty());

        let exclusive: Vec<DrawMod> = (0..4).map(|i| m(&format!("D{i}"), 1.0, true)).collect();
        close(Draw::well(&exclusive, false, WELL_CHOICES).hit_prob(|i| i == 0), 0.75);
    }

    #[test]
    fn a_lord_shows_its_mods_before_ordinary_ones() {
        let mods = [m("L0", 1.0, true), m("L1", 1.0, true), m("O0", 3.0, false), m("O1", 1.0, false)];
        let two = Draw::well(&mods, true, WELL_CHOICES);
        close(two.hit_prob(|i| i == 1), 1.0);
        close(two.hit_prob(|i| i == 2), 0.75);
        assert_eq!((two.ordinary_choices(), two.shows_all_desecrated_only()), (1, true));
        assert_eq!(two.estimates(), [&LORD_FILL]);

        // Two mods in one group cannot both be offered, so only one of them is, and one more choice is ordinary.
        let mods = [m("L", 1.0, true), m("L", 1.0, true), m("O0", 3.0, false), m("O1", 1.0, false)];
        let shared = Draw::well(&mods, true, WELL_CHOICES);
        close(shared.hit_prob(|i| i == 0), 0.5);
        close(shared.hit_prob(|i| i == 3), 1.0);
        assert_eq!((shared.ordinary_choices(), shared.shows_all_desecrated_only()), (2, false));
        assert_eq!(shared.estimates(), [&LORD_FILL, &HIDDEN_WEIGHTS]);
    }

    /// Compare with every ordered draw written out, on uneven weights and shared groups.
    #[test]
    fn best_of_matches_brute_force() {
        let mods = [
            m("A", 100.0, false),
            m("B|C", 300.0, false),
            m("A", 50.0, false),
            m("C", 600.0, false),
            m("D", 1000.0, false),
            m("E", 2000.0, false),
            m("", 70.0, false),
            m("", 30.0, false),
        ];
        fn walk(mods: &[DrawMod], drawn: &mut Vec<usize>, p: f64, out: &mut [f64]) {
            let open: Vec<usize> = (0..mods.len())
                .filter(|i| !drawn.iter().any(|d| d == i || shares_group(&mods[*d].groups, &mods[*i].groups)))
                .collect();
            if drawn.len() == 3 || open.is_empty() {
                out[*drawn.iter().min().expect("drew something")] += p;
                return;
            }
            let total: f64 = open.iter().map(|&i| mods[i].weight).sum();
            for i in open {
                drawn.push(i);
                walk(mods, drawn, p * mods[i].weight / total, out);
                drawn.pop();
            }
        }
        let mut want = vec![0.0; mods.len()];
        walk(&mods, &mut Vec::new(), 1.0, &mut want);
        for (got, want) in Draw::by_weight(&mods, 3).best_of().into_iter().zip(want) {
            close(got, want);
        }
    }

    #[test]
    fn best_of_mixed_desecrated_and_ordinary_with_shared_groups_matches_brute_force() {
        // Exercises the factored `can_factor` Well of Souls fast path (both kinds disjoint in
        // conflicts) AND the general fallback path (overlapping multi-group conflicts).
        let disjoint_well = [
            m("D0", 1.0, true),
            m("D1", 1.0, true),
            m("D2", 1.0, true),
            m("D3", 1.0, true),
            m("O0", 100.0, false),
            m("O1", 250.0, false),
            m("O2", 500.0, false),
            m("O3", 1000.0, false),
            m("O4", 2000.0, false),
        ];
        let draw_plain = Draw::well(&disjoint_well, false, WELL_CHOICES);
        let got_plain = draw_plain.best_of();
        let sum_plain: f64 = got_plain.iter().sum();
        close(sum_plain, 1.0);
        // Independent exact identity check: P(best == i) == hit_prob(<=i) - hit_prob(<i)
        let mut prev_hit = 0.0;
        for (i, &p) in got_plain.iter().enumerate() {
            let cur_hit = draw_plain.hit_prob(|idx| idx <= i);
            close(p, cur_hit - prev_hit);
            prev_hit = cur_hit;
        }

        let cross_conflict_well = [
            m("A|D0", 1.0, true),
            m("D1", 1.0, true),
            m("D2", 1.0, true),
            m("A", 150.0, false),
            m("B|C", 300.0, false),
            m("C", 600.0, false),
            m("E", 1000.0, false),
        ];
        let draw_cross = Draw::well(&cross_conflict_well, false, WELL_CHOICES);
        let got_cross = draw_cross.best_of();
        close(got_cross.iter().sum(), 1.0);
        let mut prev_c = 0.0;
        for (i, &p) in got_cross.iter().enumerate() {
            let cur_c = draw_cross.hit_prob(|idx| idx <= i);
            close(p, cur_c - prev_c);
            prev_c = cur_c;
        }
    }
}
