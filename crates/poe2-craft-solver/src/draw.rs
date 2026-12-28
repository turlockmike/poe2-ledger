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
                    rows.push(Row { kind, groups: m.groups.clone(), weight: 0.0, conflicts: Vec::new() });
                    rows.len() - 1
                });
                rows[row].weight += m.weight;
                Some((row, m.weight))
            })
            .collect();
        for i in 0..rows.len() {
            rows[i].conflicts =
                (0..rows.len()).filter(|&j| i == j || shares_group(&rows[i].groups, &rows[j].groups)).collect();
        }
        let mut kind_rows = [Vec::new(), Vec::new()];
        for (i, row) in rows.iter().enumerate() {
            kind_rows[row.kind].push(i);
        }
        Self {
            rows,
            kind_rows,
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
        let inv_w = 1.0 / left.weight[kind];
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
}
