//! Pure Data-Driven Exact Pool Evaluator (`craft_advisor::pool_eval`).
//!
//! Computes exact PoE2 1.0 crafting outcome probabilities directly from `poe2db_1_0.json`
//! (`Poe2Db`) and learned valuation curves (`LocalFactorModel` + `ModelOverridesFile`) with
//! **zero hardcoded slot/mod tables**:
//! - **1-draw pools** (Greater Exalt, Perfect Exalt, Greater Chaos / Whittle): `P(i) = w_i / W`.
//! - **3-draw pick-best pools** (Plain Well of Souls, Forgemark Reveal, 2-Frac Cycle):
//!   exact 3-choice order statistics `P(best = i) = F_le^3 - F_lt^3` (or exact `C(N, 3)` triple
//!   enumeration for small pools `N <= 12`).
//! - **Abyssal Lord Omen pools** (`Omen of the Liege` / `Amanamu`, `Omen of the Blackblooded` /
//!   `Kurgal`, `Omen of the Sovereign` / `Ulaman`):
//!   - `N >= 3`: all 3 Well options are drawn without replacement from the `N`-mod Lord pool
//!     (exact `C(N, 3)` triple sum -> `N == 3` gives `100%` guaranteed pick of best Lord mod,
//!     `N == 4` uniform gives `75% / 25%`, `N == 5` uniform gives `60% / 30% / 10%`).
//!   - `N < 3` (`N == 1` or `N == 2`): ALL `N` Lord mods are guaranteed to appear, and the
//!     remaining `3 - N` choice(s) are drawn from the normal core+desecrated pool (so you get
//!     the guaranteed Lord floor `max(Lord)` PLUS exact upgrade odds from the `3 - N` normal
//!     draws!).
//!
//! Zero I/O, zero network, `#![forbid(unsafe_code)]`.

#![forbid(unsafe_code)]

use crate::craft_advisor::moves::{CandidateOutcome, OutcomeAlgebra};
use crate::craft_advisor::synth::remove_mod_and_add;
use crate::local_model::{LocalFactorModel, ModelOverridesFile, normalize_mod_key_and_roll};
use poe2_craft_solver::{ParsedItem, Poe2Db, state_from_parsed};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};

/// One exact per-modifier probability entry exposed on moves for full transparency.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ModOddsEntry {
    pub mod_text: String,
    pub prob: f64,
    pub est_value_div: f64,
    pub is_lord: bool,
}

/// One scored candidate modifier drawn straight from `poe2db_1_0.json`.
#[derive(Clone, Debug)]
pub struct ScoredPoolMod {
    pub text: String,
    pub family: String,
    pub tier: u8,
    pub weight: f64,
    pub is_lord: bool,
    pub is_desecrated: bool,
    pub est_value_div: f64,
}

/// Complete exact distribution for a pool-based crafting step.
#[derive(Clone, Debug, Default)]
pub struct ExactPoolEval {
    /// Total eligible modifiers in the active pool (`N` for Lord pools, full tier count otherwise).
    pub pool_size: usize,
    /// Number of guaranteed Lord options shown when a Lord Omen is active (`0` for non-Lord moves).
    pub lord_pool_size: usize,
    /// Number of remaining Well options filled from the normal pool when `0 < lord_pool_size < 3`.
    pub normal_fill_slots: usize,
    /// Exact locally estimated gross EV (Divine Orbs, pre-cost) across the entire pool.
    pub local_ev_div: f64,
    /// Exact individual pick probabilities for the top outcomes (sorted by value / probability).
    pub top_mod_odds: Vec<ModOddsEntry>,
    /// Compact concrete outcomes (`1..=3` branches) ready for Stage C `poe2price -m` anchoring.
    pub outcomes: Vec<CandidateOutcome>,
    /// Full list of Lord pool option texts when a Lord Omen is active (for exact UI/plan display).
    pub lord_option_texts: Vec<String>,
}

/// Replace `poe2db` range tokens like `(15—25)` or `(13-17)` with their midpoint (`20`, `15`)
/// so synthesized mod lines match real in-game clipboard text cleanly.
pub fn render_poe2db_midroll_text(raw: &str) -> String {
    let bytes = raw.as_bytes();
    let n = bytes.len();
    let mut out = String::with_capacity(n);
    let mut i = 0usize;
    while i < n {
        if bytes[i] == b'('
            && let Some(rel_end) = raw[i + 1..].find(')')
        {
            let inner = &raw[i + 1..i + 1 + rel_end];
            let sep = inner
                .find('—')
                .map(|p| (p, '—'.len_utf8()))
                .or_else(|| inner.find('–').map(|p| (p, '–'.len_utf8())))
                .or_else(|| inner.find('-').map(|p| (p, 1)));
            if let Some((pos, sep_len)) = sep
                && let Ok(lo) = inner[..pos].trim().parse::<f64>()
                && let Ok(hi) = inner[pos + sep_len..].trim().parse::<f64>()
            {
                let mid = (lo + hi) * 0.5;
                if lo.fract().abs() < 1e-6 && hi.fract().abs() < 1e-6 {
                    out.push_str(&format!("{}", mid.floor() as i64));
                } else {
                    out.push_str(&format!("{mid:.1}"));
                }
                i += rel_end + 2;
                continue;
            }
        }
        if let Some(ch) = raw[i..].chars().next() {
            out.push(ch);
            i += ch.len_utf8();
        } else {
            break;
        }
    }
    out.replace('\n', " + ").trim().to_string()
}

fn short_snippet(text: &str) -> String {
    let first = text.split(" + ").next().unwrap_or(text).trim();
    if first.chars().count() <= 42 {
        first.to_string()
    } else {
        let head: String = first.chars().take(39).collect();
        format!("{head}...")
    }
}

fn round_4dp(v: f64) -> f64 {
    if v.is_finite() && v > 0.0 {
        (v * 10_000.0).round() * 0.0001
    } else {
        0.0
    }
}

/// Collect the exact set of modifier family names already present on `parsed.mods` (excluding
/// `replacing_idx` when replacing a mod via Forgemark/Whittle/2-Frac Cycle).
pub fn existing_families_for_side(
    parsed: &ParsedItem,
    side: &str,
    replacing_idx: Option<usize>,
    pdb: &Poe2Db,
) -> HashSet<String> {
    let mut fams: HashSet<String> = HashSet::new();
    for (idx, m) in parsed.mods.iter().enumerate() {
        if replacing_idx == Some(idx) {
            continue;
        }
        if !m.side.eq_ignore_ascii_case(side) {
            continue;
        }
        if !m.family.is_empty() {
            fams.insert(m.family.clone());
        } else if !pdb.is_empty() {
            let (f, _, _) = pdb.lookup_mod_meta_with_tier(
                &parsed.slot_key,
                side,
                &m.name,
                &m.text,
                m.desecrated,
            );
            if !f.is_empty() {
                fams.insert(f);
            }
        }
    }
    fams
}

/// Score a single candidate mod line (`midroll_text`) relative to the item's baseline value
/// (`base_div`) using ONLY learned data from `LocalFactorModel` + `ModelOverridesFile` (plus
/// PoE2 local defence header scaling when `Energy Shield: #` / `Armour: #` / `Evasion Rating: #`
/// curves exist). Zero hardcoded mod tables!
fn estimate_mod_value_div(
    parsed: &ParsedItem,
    midroll_text: &str,
    tier: u8,
    base_div: f64,
    model: &LocalFactorModel,
    overrides: &ModelOverridesFile,
) -> f64 {
    let base = base_div.max(0.01);
    let mut total_mult = 1.0_f64;
    let mut any_learned = false;

    for part in midroll_text.split(" + ") {
        let p = part.trim();
        if p.is_empty() {
            continue;
        }
        let (mod_key, roll) = normalize_mod_key_and_roll(p);
        if mod_key.is_empty() {
            continue;
        }
        if let Some(m) = model.lookup_learned_mod_mult(overrides, &parsed.slot_key, &mod_key, roll)
        {
            total_mult *= m;
            any_learned = true;
        }
    }

    // If this mod alters local Armour/ES/EV on an armour piece AND the local model has a learned
    // header curve (`Energy Shield: #` / `Armour: #` / `Evasion Rating: #`), apply the exact
    // relative defence-header multiplier from PoE2's local defence formula.
    let low = midroll_text.to_ascii_lowercase();
    let is_local_def = !low.contains("minions")
        && !low.contains("from equipped")
        && !low.contains("recharge")
        && (low.contains("energy shield")
            || low.contains("evasion rating")
            || low.contains("armour"));
    if is_local_def {
        let (_, meta) = state_from_parsed(parsed);
        let (_, roll_v) = normalize_mod_key_and_roll(midroll_text);
        if parsed.energy_shield > 0 && low.contains("energy shield") {
            let est_new_es = if low.contains("increased") {
                (parsed.energy_shield as f64) * (1.0 + roll_v * 0.0045)
            } else {
                (parsed.energy_shield as f64) + roll_v * (1.0 + (meta.base_es.max(1) as f64).min(200.0) * 0.005)
            };
            if let (Some(old_m), Some(new_m)) = (
                model.lookup_learned_mod_mult(
                    overrides,
                    &parsed.slot_key,
                    "Energy Shield: #",
                    parsed.energy_shield as f64,
                ),
                model.lookup_learned_mod_mult(
                    overrides,
                    &parsed.slot_key,
                    "Energy Shield: #",
                    est_new_es,
                ),
            ) && old_m > 1e-4
            {
                let ratio = (new_m / old_m).clamp(0.8, 12.0);
                total_mult *= ratio;
                any_learned = true;
            }
        }
    }

    // Gentle deterministic tie-break ONLY among completely unseen mods so higher tiers (T1 > T5)
    // sort cleanly ahead of lower tiers when the local model has 0 observations for either.
    let tie_break = if any_learned {
        1.0
    } else {
        1.0 + 0.0005 / (tier.max(1) as f64)
    };
    (base * total_mult.clamp(0.15, 40.0) * tie_break).max(0.001)
}

/// Build the exact eligible core (+ optional desecrated) modifier pool from `Poe2Db` and score
/// every entry using `LocalFactorModel` + `overrides`.
#[allow(clippy::too_many_arguments)]
pub fn build_scored_normal_pool(
    parsed: &ParsedItem,
    side: &str,
    min_ilvl: u8,
    include_desecrated: bool,
    extra_blocked_fams: &HashSet<String>,
    replacing_idx: Option<usize>,
    pdb: &Poe2Db,
    model: &LocalFactorModel,
    overrides: &ModelOverridesFile,
    base_div: f64,
) -> Vec<ScoredPoolMod> {
    if pdb.is_empty() {
        return Vec::new();
    }
    let mut blocked = existing_families_for_side(parsed, side, replacing_idx, pdb);
    for f in extra_blocked_fams {
        blocked.insert(f.clone());
    }

    let (core_tiers, _) = pdb.build_mod_pool(
        &parsed.slot_key,
        side,
        min_ilvl,
        parsed.ilvl.max(1),
        &blocked,
    );

    let mut out: Vec<ScoredPoolMod> = Vec::with_capacity(core_tiers.len() + 16);
    let mut core_weight_sum = 0.0_f64;

    for t in core_tiers {
        let w = (t.weight as f64).max(1.0);
        let rendered = render_poe2db_midroll_text(&t.text);
        if rendered.is_empty() {
            continue;
        }
        let val = estimate_mod_value_div(parsed, &rendered, t.tier, base_div, model, overrides);
        core_weight_sum += w;
        out.push(ScoredPoolMod {
            text: rendered,
            family: t.family,
            tier: t.tier,
            weight: w,
            is_lord: false,
            is_desecrated: false,
            est_value_div: val,
        });
    }

    if include_desecrated {
        let des_mods =
            pdb.lord_desecrated_pool(&parsed.slot_key, side, "", parsed.ilvl.max(1), &blocked);
        if !des_mods.is_empty() {
            // Honor explicit weights when known; when `weight_known == false`, assign a uniform
            // relative weight totaling ~12% of the core pool (matching poe2db.rs).
            let any_known = des_mods.iter().any(|m| m.weight_known && m.weight > 0);
            let unk_w = if core_weight_sum > 0.0 {
                (0.12 * core_weight_sum) / (des_mods.len() as f64)
            } else {
                100.0
            };
            for m in des_mods {
                let rendered = render_poe2db_midroll_text(&m.text);
                if rendered.is_empty() {
                    continue;
                }
                let w = if any_known && m.weight_known && m.weight > 0 {
                    m.weight as f64
                } else {
                    unk_w.max(1.0)
                };
                let val =
                    estimate_mod_value_div(parsed, &rendered, 1, base_div, model, overrides);
                out.push(ScoredPoolMod {
                    text: rendered,
                    family: m.family,
                    tier: 1,
                    weight: w,
                    is_lord: !m.lord.trim().is_empty(),
                    is_desecrated: true,
                    est_value_div: val,
                });
            }
        }
    }

    out
}

/// Build the exact eligible Abyssal Lord pool from `Poe2Db` and score every mod in it.
#[allow(clippy::too_many_arguments)]
pub fn build_scored_lord_pool(
    parsed: &ParsedItem,
    side: &str,
    lord_key: &str,
    replacing_idx: Option<usize>,
    pdb: &Poe2Db,
    model: &LocalFactorModel,
    overrides: &ModelOverridesFile,
    base_div: f64,
) -> Vec<ScoredPoolMod> {
    if pdb.is_empty() {
        return Vec::new();
    }
    let blocked = existing_families_for_side(parsed, side, replacing_idx, pdb);
    let raw = pdb.lord_desecrated_pool(
        &parsed.slot_key,
        side,
        lord_key,
        parsed.ilvl.max(1),
        &blocked,
    );
    let mut out: Vec<ScoredPoolMod> = Vec::with_capacity(raw.len());
    for m in raw {
        let rendered = render_poe2db_midroll_text(&m.text);
        if rendered.is_empty() {
            continue;
        }
        let w = if m.weight_known && m.weight > 0 {
            m.weight as f64
        } else {
            1.0
        };
        let val = estimate_mod_value_div(parsed, &rendered, 1, base_div, model, overrides);
        out.push(ScoredPoolMod {
            text: rendered,
            family: m.family,
            tier: 1,
            weight: w,
            is_lord: true,
            is_desecrated: true,
            est_value_div: val,
        });
    }
    out
}

/// Exact `k`-draw pick-best probability distribution over `entries` (sorted descending by
/// `est_value_div`).
/// - `k == 1`: exact `w_i / sum(w)`.
/// - `k == 2` or `k == 3`:
///   - When `entries.len() <= 12`: exact without-replacement tuple enumeration (skipping duplicate
///     families within a single Well reveal!).
///   - When `entries.len() > 12`: exact cumulative order statistic `F_le^k - F_lt^k` (grouped by
///     value order, normalized cleanly to sum `1.0`).
pub fn compute_k_draw_pick_best_probs(entries: &[ScoredPoolMod], k: usize) -> Vec<f64> {
    let n = entries.len();
    if n == 0 || k == 0 {
        return Vec::new();
    }
    let total_w: f64 = entries.iter().map(|e| e.weight.max(0.0)).sum();
    if total_w <= 0.0 {
        return vec![0.0; n];
    }
    if k == 1 || n == 1 {
        return entries.iter().map(|e| e.weight.max(0.0) / total_w).collect();
    }
    let distinct_fams: HashSet<&str> = entries
        .iter()
        .enumerate()
        .map(|(i, e)| {
            if e.family.is_empty() {
                entries[i].text.as_str()
            } else {
                e.family.as_str()
            }
        })
        .collect();
    if k >= distinct_fams.len() {
        // Drawing all distinct families guarantees the highest-value family's best tier appears!
        let mut p = vec![0.0; n];
        p[0] = 1.0;
        return p;
    }

    // Exact sequential without-replacement draw probabilities for small pools (`n <= 12`):
    // Sums `P(first = i) * P(second = j | fam != fam_i) * P(third = m | fam != fam_i, fam_j)`
    // over all valid ordered draws, crediting `min(i, j, m)` (the highest-value drawn mod!).
    // Unlike naive `wa*wb*wc`, this is 100% mathematically exact for BOTH uniform AND unequal weights!
    if n <= 12 {
        let mut win_p = vec![0.0_f64; n];
        let same_fam = |x: usize, y: usize| -> bool {
            x == y || (!entries[x].family.is_empty() && entries[x].family == entries[y].family)
        };
        if k == 2 {
            for a in 0..n {
                let pa = entries[a].weight / total_w;
                let rem_b: f64 = (0..n)
                    .filter(|&b| !same_fam(a, b))
                    .map(|b| entries[b].weight)
                    .sum();
                if rem_b <= 0.0 {
                    win_p[a] += pa;
                    continue;
                }
                for b in 0..n {
                    if same_fam(a, b) {
                        continue;
                    }
                    let pb = entries[b].weight / rem_b;
                    win_p[a.min(b)] += pa * pb;
                }
            }
        } else {
            // k == 3
            for a in 0..n {
                let pa = entries[a].weight / total_w;
                let rem_b: f64 = (0..n)
                    .filter(|&b| !same_fam(a, b))
                    .map(|b| entries[b].weight)
                    .sum();
                if rem_b <= 0.0 {
                    win_p[a] += pa;
                    continue;
                }
                for b in 0..n {
                    if same_fam(a, b) {
                        continue;
                    }
                    let pb = entries[b].weight / rem_b;
                    let rem_c: f64 = (0..n)
                        .filter(|&c| !same_fam(a, c) && !same_fam(b, c))
                        .map(|c| entries[c].weight)
                        .sum();
                    if rem_c <= 0.0 {
                        win_p[a.min(b)] += pa * pb;
                        continue;
                    }
                    for c in 0..n {
                        if same_fam(a, c) || same_fam(b, c) {
                            continue;
                        }
                        let pc = entries[c].weight / rem_c;
                        win_p[a.min(b).min(c)] += pa * pb * pc;
                    }
                }
            }
        }
        let sum_p: f64 = win_p.iter().sum();
        if sum_p > 1e-12 {
            for p in &mut win_p {
                *p /= sum_p;
            }
            return win_p;
        }
    }

    // Exact order-statistic `F_le^k - F_lt^k` for large pools (`n > 12`), iterating from worst
    // (`n - 1`) to best (`0`) so `cum_worse` tracks strictly worse weight mass cleanly.
    let mut probs = vec![0.0_f64; n];
    let mut cum_worse = 0.0_f64;
    let kf = k as i32;
    for i in (0..n).rev() {
        let f_lt = (cum_worse / total_w).clamp(0.0, 1.0);
        cum_worse += entries[i].weight.max(0.0);
        let f_le = (cum_worse / total_w).clamp(0.0, 1.0);
        probs[i] = (f_le.powi(kf) - f_lt.powi(kf)).max(0.0);
    }
    let p_sum: f64 = probs.iter().sum();
    if p_sum > 1e-12 {
        for p in &mut probs {
            *p /= p_sum;
        }
    }
    probs
}

/// Exact Abyssal Lord Omen distribution following PoE2 1.0 Well of Souls rules:
/// - `N >= 3`: all 3 choices drawn without replacement from `lord_entries` (`C(N, 3)` exact!).
/// - `0 < N < 3`: ALL `N` Lord mods appear (`100%` guaranteed floor = best Lord mod!), and the
///   remaining `3 - N` slot(s) are drawn from `normal_entries` (giving exact upgrade odds when
///   any normal mod beats the best Lord mod!).
pub fn compute_lord_omen_distribution(
    lord_entries: &[ScoredPoolMod],
    normal_entries: &[ScoredPoolMod],
) -> Vec<(ScoredPoolMod, f64)> {
    let n = lord_entries.len();
    if n == 0 {
        return Vec::new();
    }

    let mut lords = lord_entries.to_vec();
    lords.sort_by(|a, b| b.est_value_div.total_cmp(&a.est_value_div));

    if n >= 3 {
        let probs = compute_k_draw_pick_best_probs(&lords, 3);
        return lords
            .into_iter()
            .zip(probs)
            .filter(|(_, p)| *p > 1e-9)
            .collect();
    }

    // 0 < N < 3: all N Lord mods are guaranteed to appear, and `rem = 3 - N` slots come from normal_entries!
    let rem = 3 - n;
    let best_lord = lords[0].clone();
    let lord_floor_val = best_lord.est_value_div;

    if normal_entries.is_empty() {
        return vec![(best_lord, 1.0)];
    }

    let mut normals = normal_entries.to_vec();
    normals.sort_by(|a, b| b.est_value_div.total_cmp(&a.est_value_div));
    let norm_probs = compute_k_draw_pick_best_probs(&normals, rem);

    let mut dist: Vec<(ScoredPoolMod, f64)> = Vec::new();
    let mut upgrade_prob = 0.0_f64;
    for (entry, p) in normals.into_iter().zip(norm_probs) {
        if entry.est_value_div > lord_floor_val * 1.001 && p > 1e-9 {
            upgrade_prob += p;
            dist.push((entry, p));
        }
    }
    let floor_prob = (1.0 - upgrade_prob).max(0.0);
    if floor_prob > 1e-9 {
        dist.push((best_lord, floor_prob));
    }
    dist.sort_by(|a, b| compare_scored_mods_desc(&a.0, &b.0));
    dist
}

fn compare_scored_mods_desc(a: &ScoredPoolMod, b: &ScoredPoolMod) -> std::cmp::Ordering {
    b.est_value_div
        .total_cmp(&a.est_value_div)
        .then_with(|| a.tier.cmp(&b.tier))
        .then_with(|| b.weight.total_cmp(&a.weight))
        .then_with(|| a.family.cmp(&b.family))
        .then_with(|| a.text.cmp(&b.text))
}

/// Pick the most representative mod inside a probability slice: closest `est_value_div` to the
/// slice's probability-weighted mean, breaking ties by highest `poe2db` roll weight (most common
/// real roll, never an outlier rare jackpot) and deterministic text order.
fn representative_bucket_entry(slice: &[(ScoredPoolMod, f64)]) -> Option<&ScoredPoolMod> {
    if slice.is_empty() {
        return None;
    }
    let total_p: f64 = slice.iter().map(|(_, p)| *p).sum();
    if total_p <= 1e-12 {
        return slice.first().map(|(e, _)| e);
    }
    let mean_v: f64 = slice.iter().map(|(e, p)| e.est_value_div * (*p)).sum::<f64>() / total_p;
    slice
        .iter()
        .map(|(e, _)| e)
        .min_by(|a, b| {
            (a.est_value_div - mean_v)
                .abs()
                .total_cmp(&(b.est_value_div - mean_v).abs())
                .then_with(|| b.weight.total_cmp(&a.weight))
                .then_with(|| b.tier.cmp(&a.tier))
                .then_with(|| a.family.cmp(&b.family))
                .then_with(|| a.text.cmp(&b.text))
        })
}

/// Evaluate a standard (non-Lord) pool crafting move (1-draw Exalt/Whittle or 3-draw Well /
/// Forgemark / 2-Frac Cycle) using 100% real `poe2db_1_0.json` entries + `LocalFactorModel`.
#[allow(clippy::too_many_arguments)]
pub fn evaluate_normal_pool_move(
    parsed: &ParsedItem,
    item_text: &str,
    side: &str,
    min_ilvl: u8,
    draws_k: usize,
    include_desecrated: bool,
    replacing_idx: Option<usize>,
    removed_factor: f64,
    mark_fractured: bool,
    mark_desecrated: bool,
    verb_label: &str,
    pdb: &Poe2Db,
    model: &LocalFactorModel,
    overrides: &ModelOverridesFile,
    root_unified_div: f64,
) -> Option<ExactPoolEval> {
    let base_div = if replacing_idx.is_some() {
        (root_unified_div / removed_factor.clamp(0.5, 25.0)).max(0.01)
    } else {
        root_unified_div.max(0.01)
    };

    let mut entries = build_scored_normal_pool(
        parsed,
        side,
        min_ilvl,
        include_desecrated,
        &HashSet::new(),
        replacing_idx,
        pdb,
        model,
        overrides,
        base_div,
    );
    if entries.is_empty() {
        return None;
    }

    entries.sort_by(compare_scored_mods_desc);
    let probs = compute_k_draw_pick_best_probs(&entries, draws_k);
    let pool_size = entries.len();

    let dist: Vec<(ScoredPoolMod, f64)> = entries
        .into_iter()
        .zip(probs)
        .filter(|(_, p)| *p > 1e-9)
        .collect();
    if dist.is_empty() {
        return None;
    }

    let local_ev_div: f64 = dist.iter().map(|(e, p)| e.est_value_div * p).sum();

    // Top-6 exact individual mod odds (deduplicated by family for clean display, summing tier probs)
    let top_mod_odds = summarize_top_mod_odds(&dist, 6);

    // Partition exact distribution into 3 tight, probability-bounded quantiles anchored to Stage C:
    //   1. Top Hit: strictly above `ref_div * 1.15`, capped at <= 25% cumulative mass (so a single
    //      jackpot exemplar can NEVER be multiplied by 60%–100% of a broad pool!)
    //   2. Mid:     entries >= `ref_div * 0.98`, capped at <= 35% cumulative mass
    //   3. Miss:    remaining pool mass (priced algebraically via `RemoveModFactor`)
    let ref_div = root_unified_div.max(base_div);
    let hit_thresh = ref_div * 1.15;
    let mid_thresh = ref_div * 0.98;

    let max_v = dist.first().map(|(e, _)| e.est_value_div).unwrap_or(0.0);
    let min_v = dist.last().map(|(e, _)| e.est_value_div).unwrap_or(0.0);
    let unlearned_flat = max_v > 0.0 && ((max_v - min_v) / max_v) < 0.02;

    let mut top_slice: Vec<(ScoredPoolMod, f64)> = Vec::new();
    let mut mid_slice: Vec<(ScoredPoolMod, f64)> = Vec::new();
    let mut miss_slice: Vec<(ScoredPoolMod, f64)> = Vec::new();

    if unlearned_flat {
        // Cold-start slot (no learned curves yet): split by exact cumulative probability quantiles
        // so Stage C `poe2price -m` anchors real top + mid `poe2db` mods while keeping miss algebraic.
        let mut acc = 0.0_f64;
        for item in &dist {
            if acc < 0.15 {
                top_slice.push(item.clone());
            } else if acc < 0.45 {
                mid_slice.push(item.clone());
            } else {
                miss_slice.push(item.clone());
            }
            acc += item.1;
        }
        if mid_slice.is_empty() && miss_slice.len() >= 2 {
            mid_slice.push(miss_slice.remove(0));
        }
    } else {
        let mut top_mass = 0.0_f64;
        let mut mid_mass = 0.0_f64;
        for item in &dist {
            let v = item.0.est_value_div;
            if v >= hit_thresh && (top_slice.is_empty() || top_mass + item.1 <= 0.25) {
                top_mass += item.1;
                top_slice.push(item.clone());
            } else if v >= mid_thresh && (mid_slice.is_empty() || mid_mass + item.1 <= 0.35) {
                mid_mass += item.1;
                mid_slice.push(item.clone());
            } else {
                miss_slice.push(item.clone());
            }
        }
        if top_slice.is_empty() && mid_slice.len() >= 2 {
            let split_at = (mid_slice.len() / 3).max(1);
            top_slice = mid_slice.drain(..split_at).collect();
        }
    }

    let mut outcomes: Vec<CandidateOutcome> = Vec::with_capacity(3);
    if !top_slice.is_empty() {
        let p_top: f64 = top_slice.iter().map(|(_, p)| *p).sum();
        if let Some(rep) = representative_bucket_entry(&top_slice) {
            outcomes.push(CandidateOutcome {
                label: format!("{verb_label} {}", short_snippet(&rep.text)),
                prob: p_top,
                is_hit: true,
                synthesized_text: Some(remove_mod_and_add(
                    item_text,
                    parsed,
                    replacing_idx,
                    Some(&rep.text),
                    false,
                    mark_fractured,
                    mark_desecrated || rep.is_desecrated,
                )),
                extra_cost_div: 0.0,
                fixed_value_div: None,
                algebra: None,
            });
        }
    }
    if !mid_slice.is_empty() {
        let p_mid: f64 = mid_slice.iter().map(|(_, p)| *p).sum();
        if let Some(rep) = representative_bucket_entry(&mid_slice) {
            outcomes.push(CandidateOutcome {
                label: format!("Mid {}", short_snippet(&rep.text)),
                prob: p_mid,
                is_hit: true,
                synthesized_text: Some(remove_mod_and_add(
                    item_text,
                    parsed,
                    replacing_idx,
                    Some(&rep.text),
                    false,
                    mark_fractured,
                    mark_desecrated || rep.is_desecrated,
                )),
                extra_cost_div: 0.0,
                fixed_value_div: None,
                algebra: None,
            });
        }
    }
    if !miss_slice.is_empty() {
        let p_miss: f64 = miss_slice.iter().map(|(_, p)| *p).sum();
        if let Some(rep) = representative_bucket_entry(&miss_slice) {
            outcomes.push(CandidateOutcome {
                label: format!("Miss {}", short_snippet(&rep.text)),
                prob: p_miss,
                is_hit: false,
                synthesized_text: Some(remove_mod_and_add(
                    item_text,
                    parsed,
                    replacing_idx,
                    Some(&rep.text),
                    false,
                    mark_fractured,
                    mark_desecrated || rep.is_desecrated,
                )),
                extra_cost_div: 0.0,
                fixed_value_div: None,
                algebra: Some(OutcomeAlgebra::RemoveModFactor { removed_factor }),
            });
        }
    }

    Some(ExactPoolEval {
        pool_size,
        lord_pool_size: 0,
        normal_fill_slots: 0,
        local_ev_div: round_4dp(local_ev_div),
        top_mod_odds,
        outcomes,
        lord_option_texts: Vec::new(),
    })
}

/// Evaluate ANY Abyssal Lord Omen (`amanamu` / `kurgal` / `ulaman`) on ANY eligible slot & side
/// directly from `poe2db_1_0.json` + `LocalFactorModel`, implementing the exact PoE2 1.0 Well of
/// Souls rules (`N >= 3` -> `C(N, 3)` from Lord pool; `N < 3` -> all `N` Lord mods guaranteed +
/// `3 - N` options from normal pool).
#[allow(clippy::too_many_arguments)]
pub fn evaluate_lord_pool_move(
    parsed: &ParsedItem,
    item_text: &str,
    side: &str,
    lord_key: &str,
    lord_display: &str,
    replacing_idx: Option<usize>,
    removed_factor: f64,
    pdb: &Poe2Db,
    model: &LocalFactorModel,
    overrides: &ModelOverridesFile,
    root_unified_div: f64,
) -> Option<ExactPoolEval> {
    let base_div = if replacing_idx.is_some() {
        (root_unified_div / removed_factor.clamp(0.5, 25.0)).max(0.01)
    } else {
        root_unified_div.max(0.01)
    };

    let mut lord_entries = build_scored_lord_pool(
        parsed,
        side,
        lord_key,
        replacing_idx,
        pdb,
        model,
        overrides,
        base_div,
    );
    if lord_entries.is_empty() {
        return None;
    }

    lord_entries.sort_by(compare_scored_mods_desc);
    let lord_n = lord_entries.len();
    let normal_fill_slots = 3usize.saturating_sub(lord_n);
    let lord_option_texts: Vec<String> = lord_entries.iter().map(|e| e.text.clone()).collect();

    // Only build the normal fill pool when `lord_n < 3` (since 3 - N Well slots draw from normal pool).
    let normal_entries = if normal_fill_slots > 0 {
        let lord_fams: HashSet<String> = lord_entries
            .iter()
            .filter(|e| !e.family.is_empty())
            .map(|e| e.family.clone())
            .collect();
        build_scored_normal_pool(
            parsed,
            side,
            0,
            true,
            &lord_fams,
            replacing_idx,
            pdb,
            model,
            overrides,
            base_div,
        )
    } else {
        Vec::new()
    };

    let dist = compute_lord_omen_distribution(&lord_entries, &normal_entries);
    if dist.is_empty() {
        return None;
    }

    let local_ev_div: f64 = dist.iter().map(|(e, p)| e.est_value_div * p).sum();
    let top_mod_odds = summarize_top_mod_odds(&dist, 6);

    let mut outcomes: Vec<CandidateOutcome> = Vec::with_capacity(3);
    if lord_n <= 3 {
        // Case 1: N == 3 (all 3 Well choices are the 3 Lord mods) -> 100% pick best Lord mod!
        // Case 2: N < 3 (all N Lord mods guaranteed + `3 - N` normal choices):
        //   - If normal upgrades >= 5% probability, emit Upgrade branch + Guaranteed Lord floor!
        //   - Otherwise emit 1 single 100% guaranteed Lord mod outcome!
        let upgrades: Vec<(ScoredPoolMod, f64)> =
            dist.iter().filter(|(e, _)| !e.is_lord).cloned().collect();
        let p_upg: f64 = upgrades.iter().map(|(_, p)| *p).sum();
        let best_lord = &lord_entries[0];

        if p_upg >= 0.05
            && let Some(rep_upg) = representative_bucket_entry(&upgrades)
        {
            outcomes.push(CandidateOutcome {
                label: format!(
                    "Normal slot ({normal_fill_slots}/3) upgrade: {}",
                    short_snippet(&rep_upg.text)
                ),
                prob: p_upg,
                is_hit: true,
                synthesized_text: Some(remove_mod_and_add(
                    item_text,
                    parsed,
                    replacing_idx,
                    Some(&rep_upg.text),
                    false,
                    false,
                    true,
                )),
                extra_cost_div: 0.0,
                fixed_value_div: None,
                algebra: None,
            });
            outcomes.push(CandidateOutcome {
                label: format!(
                    "Guaranteed {lord_display} ({lord_n}/{lord_n}): {}",
                    short_snippet(&best_lord.text)
                ),
                prob: (1.0 - p_upg).max(0.0),
                is_hit: true,
                synthesized_text: Some(remove_mod_and_add(
                    item_text,
                    parsed,
                    replacing_idx,
                    Some(&best_lord.text),
                    false,
                    false,
                    true,
                )),
                extra_cost_div: 0.0,
                fixed_value_div: None,
                algebra: None,
            });
        } else {
            outcomes.push(CandidateOutcome {
                label: if normal_fill_slots == 0 {
                    format!(
                        "Guaranteed ({lord_n}/{lord_n} {lord_display}): {}",
                        short_snippet(&best_lord.text)
                    )
                } else {
                    format!(
                        "Guaranteed {lord_display} ({lord_n} + {normal_fill_slots} normal): {}",
                        short_snippet(&best_lord.text)
                    )
                },
                prob: 1.0,
                is_hit: true,
                synthesized_text: Some(remove_mod_and_add(
                    item_text,
                    parsed,
                    replacing_idx,
                    Some(&best_lord.text),
                    false,
                    false,
                    true,
                )),
                extra_cost_div: 0.0,
                fixed_value_div: None,
                algebra: None,
            });
        }
    } else {
        // N > 3: emit exact top-2 winning Lord mods + any tail (`3/N` exact order-stat probs!)
        let (top0, p0) = &dist[0];
        outcomes.push(CandidateOutcome {
            label: format!(
                "Unveil ({:.0}% {lord_display}): {}",
                p0 * 100.0,
                short_snippet(&top0.text)
            ),
            prob: *p0,
            is_hit: true,
            synthesized_text: Some(remove_mod_and_add(
                item_text,
                parsed,
                replacing_idx,
                Some(&top0.text),
                false,
                false,
                true,
            )),
            extra_cost_div: 0.0,
            fixed_value_div: None,
            algebra: None,
        });
        if dist.len() >= 2 {
            let (top1, p1) = &dist[1];
            outcomes.push(CandidateOutcome {
                label: format!(
                    "Alt ({:.0}% {lord_display}): {}",
                    p1 * 100.0,
                    short_snippet(&top1.text)
                ),
                prob: *p1,
                is_hit: top1.est_value_div >= root_unified_div * 0.98,
                synthesized_text: Some(remove_mod_and_add(
                    item_text,
                    parsed,
                    replacing_idx,
                    Some(&top1.text),
                    false,
                    false,
                    true,
                )),
                extra_cost_div: 0.0,
                fixed_value_div: None,
                algebra: None,
            });
        }
        let used_p: f64 = outcomes.iter().map(|o| o.prob).sum();
        let rem_p = (1.0 - used_p).max(0.0);
        if rem_p > 1e-4
            && let Some((tail_rep, _)) = dist.get(2)
        {
            outcomes.push(CandidateOutcome {
                label: format!(
                    "Fallback ({:.0}% {lord_display}): {}",
                    rem_p * 100.0,
                    short_snippet(&tail_rep.text)
                ),
                prob: rem_p,
                is_hit: false,
                synthesized_text: Some(remove_mod_and_add(
                    item_text,
                    parsed,
                    replacing_idx,
                    Some(&tail_rep.text),
                    false,
                    false,
                    true,
                )),
                extra_cost_div: 0.0,
                fixed_value_div: None,
                algebra: Some(OutcomeAlgebra::RemoveModFactor { removed_factor }),
            });
        }
    }

    Some(ExactPoolEval {
        pool_size: lord_n,
        lord_pool_size: lord_n,
        normal_fill_slots,
        local_ev_div: round_4dp(local_ev_div),
        top_mod_odds,
        outcomes,
        lord_option_texts,
    })
}

/// Collapse exact per-tier pick probabilities by family (keeping the highest-value tier's text
/// and summing all tiers of that family) and return the top `limit` entries sorted by value.
fn summarize_top_mod_odds(dist: &[(ScoredPoolMod, f64)], limit: usize) -> Vec<ModOddsEntry> {
    let mut by_key: HashMap<String, ModOddsEntry> = HashMap::new();
    for (entry, p) in dist {
        let key = if !entry.family.is_empty() {
            entry.family.to_ascii_lowercase()
        } else {
            entry.text.to_ascii_lowercase()
        };
        by_key
            .entry(key)
            .and_modify(|acc| {
                acc.prob += *p;
                if entry.est_value_div > acc.est_value_div {
                    acc.mod_text = entry.text.clone();
                    acc.est_value_div = entry.est_value_div;
                }
            })
            .or_insert_with(|| ModOddsEntry {
                mod_text: entry.text.clone(),
                prob: *p,
                est_value_div: entry.est_value_div,
                is_lord: entry.is_lord,
            });
    }
    let mut list: Vec<ModOddsEntry> = by_key.into_values().collect();
    list.sort_by(|a, b| {
        b.est_value_div
            .total_cmp(&a.est_value_div)
            .then_with(|| b.prob.total_cmp(&a.prob))
    });
    for e in &mut list {
        e.prob = round_4dp(e.prob.clamp(0.0, 1.0));
        e.est_value_div = round_4dp(e.est_value_div);
    }
    list.truncate(limit);
    list
}

#[cfg(test)]
mod pool_eval_unit_tests {
    use super::*;

    #[test]
    fn exact_sequential_without_replacement_matches_independent_enumeration_on_uneven_weights() {
        // 5 distinct families with highly uneven weights [100, 300, 600, 1000, 2000] sorted best-first
        let weights = [100.0_f64, 300.0, 600.0, 1000.0, 2000.0];
        let entries: Vec<ScoredPoolMod> = weights
            .iter()
            .enumerate()
            .map(|(i, &w)| ScoredPoolMod {
                family: format!("Fam{i}"),
                text: format!("Mod {i}"),
                tier: 1,
                weight: w,
                est_value_div: (10 - i) as f64,
                is_lord: false,
                is_desecrated: false,
            })
            .collect();

        let got = compute_k_draw_pick_best_probs(&entries, 3);
        let sum: f64 = got.iter().sum();
        assert!((sum - 1.0).abs() < 1e-12, "probabilities must sum to 1, got {sum}");

        // Independent brute-force sequential draw enumeration across all 5*4*3 = 60 ordered triples
        let total: f64 = weights.iter().sum();
        let mut expected = [0.0_f64; 5];
        for a in 0..5 {
            let pa = weights[a] / total;
            let rem_b = total - weights[a];
            for b in 0..5 {
                if b == a {
                    continue;
                }
                let pb = weights[b] / rem_b;
                let rem_c = rem_b - weights[b];
                for c in 0..5 {
                    if c == a || c == b {
                        continue;
                    }
                    let pc = weights[c] / rem_c;
                    expected[a.min(b).min(c)] += pa * pb * pc;
                }
            }
        }
        for i in 0..5 {
            assert!(
                (got[i] - expected[i]).abs() < 1e-12,
                "idx {i}: got {}, expected {}",
                got[i],
                expected[i]
            );
        }
        // Notice: with uneven weights, naive wa*wb*wc (Plackett-Luce without sequential denominator)
        // would NOT equal exact sequential draw probability for index 0!
        assert!(got[0] > 0.08 && got[0] < 0.15);
    }
}
