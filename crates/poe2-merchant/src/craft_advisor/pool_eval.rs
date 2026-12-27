//! Odds and local value of every pool-based move, from `poe2db_1_0.json` and the learned price curves
//! (`LocalFactorModel` + `ModelOverridesFile`), with no mod tables of its own.
//!
//! The draw rules, and what they assume where the game data is silent, live in
//! [`poe2_craft_solver::draw`] and [`poe2_craft_solver::estimates`]. This module picks which mods go in,
//! scores them, and always takes the best one offered.

#![forbid(unsafe_code)]

use crate::craft_advisor::moves::{CandidateOutcome, OutcomeAlgebra};
use crate::craft_advisor::synth::remove_mod_and_add;
use crate::local_model::{LocalFactorModel, ModelOverridesFile, normalize_mod_key_and_roll};
use poe2_craft_solver::estimates::{
    BLOODMARK_WEIGHTS, CATALYST_WEIGHT, FORGEMARK_REVEAL, SIDE_BY_WEIGHT,
    catalyst_weight_multiplier,
};
use poe2_craft_solver::poe2db::PooledTier;
use poe2_craft_solver::{Draw, DrawMod, Estimate, ParsedItem, Poe2Db, WELL_CHOICES, state_from_parsed};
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
    pub ilvl: u8,
    pub weight: f64,
    /// False when `weight` is a guess because the data hides it.
    pub weight_known: bool,
    pub is_lord: bool,
    /// Only the Well of Souls can add it.
    pub is_desecrated: bool,
    /// Catalyst tag bitmask directly from `poe2db_1_0.json` (`CAT_TAG_*`).
    pub catalyst_mask: u16,
    pub est_value_div: f64,
    /// Index in `ParsedItem::mods` of the mod it takes the place of.
    pub replaces: Option<usize>,
}

/// Which Desecrated-only mods join the ordinary ones in a pool.
#[derive(Clone, Copy, Debug)]
pub enum Desecrated<'a> {
    None,
    AnyLord,
    /// Only the mods of one Lord: `"ulaman"`, `"amanamu"` or `"kurgal"`.
    Lord(&'a str),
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
    /// Whether every one of those options is certain to be offered.
    pub all_lord_options_shown: bool,
    /// Full, untruncated text & probability of the representative `Top` hit modifier.
    pub top_mod_text: Option<String>,
    pub top_prob: f64,
    /// Full, untruncated text & probability of the representative `Mid` modifier.
    pub mid_mod_text: Option<String>,
    pub mid_prob: f64,
    /// Full, untruncated text of the representative miss modifier (if a miss branch exists).
    pub miss_mod_text: Option<String>,
    /// What the odds assume because the game data does not say. Empty when nothing is guessed.
    pub estimates: Vec<&'static Estimate>,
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

/// The mod groups the item holds on either side, without the mod being replaced at `replacing_idx`.
pub fn held_groups(
    parsed: &ParsedItem,
    replacing_idx: Option<usize>,
    pdb: &Poe2Db,
) -> HashSet<String> {
    let mut fams: HashSet<String> = HashSet::new();
    for (idx, m) in parsed.mods.iter().enumerate() {
        if replacing_idx == Some(idx) {
            continue;
        }
        if !m.family.is_empty() {
            fams.insert(m.family.clone());
        } else if !pdb.is_empty() {
            let (f, _, _) = pdb.lookup_mod_meta_with_tier(
                &parsed.slot_key,
                &m.side,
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

    // If this mod alters local Armour/ES/EV on an armour piece OR local Weapon DPS on an attack
    // weapon AND the local model has a learned header curve, apply the relative header multiplier
    // derived from PoE2's local stat formula.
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
        if parsed.armour > 0 && low.contains("armour") && !low.contains("applies to") {
            let est_new_ar = if low.contains("increased") {
                (parsed.armour as f64) * (1.0 + roll_v * 0.0045)
            } else {
                (parsed.armour as f64) + roll_v * 1.5
            };
            if let (Some(old_m), Some(new_m)) = (
                model.lookup_learned_mod_mult(overrides, &parsed.slot_key, "Armour: #", parsed.armour as f64),
                model.lookup_learned_mod_mult(overrides, &parsed.slot_key, "Armour: #", est_new_ar),
            ) && old_m > 1e-4
            {
                total_mult *= (new_m / old_m).clamp(0.8, 12.0);
                any_learned = true;
            }
        }
        if parsed.evasion > 0 && low.contains("evasion") {
            let est_new_ev = if low.contains("increased") {
                (parsed.evasion as f64) * (1.0 + roll_v * 0.0045)
            } else {
                (parsed.evasion as f64) + roll_v * 1.5
            };
            if let (Some(old_m), Some(new_m)) = (
                model.lookup_learned_mod_mult(overrides, &parsed.slot_key, "Evasion Rating: #", parsed.evasion as f64),
                model.lookup_learned_mod_mult(overrides, &parsed.slot_key, "Evasion Rating: #", est_new_ev),
            ) && old_m > 1e-4
            {
                total_mult *= (new_m / old_m).clamp(0.8, 12.0);
                any_learned = true;
            }
        }
    } else if parsed.total_dps.is_finite()
        && parsed.total_dps > 0.0
        && !low.contains("to attacks")
        && !low.contains("to spells")
        && !low.contains("minions")
        && (low.contains("% increased physical damage")
            || (low.starts_with("adds ") && low.ends_with(" damage")))
    {
        let (_, roll_v) = normalize_mod_key_and_roll(midroll_text);
        let est_new_dps = if low.contains("% increased physical damage") {
            parsed.total_dps * (1.0 + roll_v * 0.0035)
        } else {
            parsed.total_dps + roll_v * 1.5
        };
        if let (Some(old_m), Some(new_m)) = (
            model.lookup_learned_mod_mult(overrides, &parsed.slot_key, "Weapon DPS: #", parsed.total_dps),
            model.lookup_learned_mod_mult(overrides, &parsed.slot_key, "Weapon DPS: #", est_new_dps),
        ) && old_m > 1e-4
        {
            total_mult *= (new_m / old_m).clamp(0.8, 12.0);
            any_learned = true;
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

/// Every mod one side can add, scored with `LocalFactorModel` + `overrides`.
#[allow(clippy::too_many_arguments)]
pub fn build_scored_pool(
    parsed: &ParsedItem,
    side: &str,
    min_ilvl: u8,
    desecrated: Desecrated,
    replacing_idx: Option<usize>,
    pdb: &Poe2Db,
    model: &LocalFactorModel,
    overrides: &ModelOverridesFile,
    base_div: f64,
) -> Vec<ScoredPoolMod> {
    let held = held_groups(parsed, replacing_idx, pdb);
    let ilvl = parsed.ilvl.max(1);
    let (mut tiers, _) = pdb.build_mod_pool(&parsed.slot_key, side, min_ilvl, ilvl, &held);
    let lord = match desecrated {
        Desecrated::Lord(lord) => Some(lord),
        Desecrated::None | Desecrated::AnyLord => None,
    };
    if !matches!(desecrated, Desecrated::None) {
        tiers.extend(pdb.desecrated_only_pool(&parsed.slot_key, side, lord, ilvl, &held));
    }
    let score = |t: PooledTier| {
        let text = render_poe2db_midroll_text(&t.text);
        (!text.is_empty()).then(|| ScoredPoolMod {
            est_value_div: estimate_mod_value_div(parsed, &text, t.tier, base_div, model, overrides),
            text,
            family: t.family,
            tier: t.tier,
            ilvl: t.ilvl,
            weight: f64::from(t.weight),
            weight_known: t.weight_known,
            is_lord: t.desecrated_only,
            is_desecrated: t.desecrated_only,
            catalyst_mask: t.catalyst_mask,
            replaces: replacing_idx,
        })
    };
    tiers.into_iter().filter_map(score).collect()
}

impl From<&ScoredPoolMod> for DrawMod {
    fn from(m: &ScoredPoolMod) -> Self {
        Self {
            groups: m.family.clone(),
            weight: m.weight,
            weight_known: m.weight_known,
            desecrated_only: m.is_desecrated,
        }
    }
}

/// Each mod of `pool` with the chance that it is taken, and the draw behind it.
pub type PickOdds = (Vec<(ScoredPoolMod, f64)>, Draw);

/// The best of `draws` mods drawn by weight. Best mods first; mods that are never taken are left out.
pub fn best_drawn(mut pool: Vec<ScoredPoolMod>, draws: usize) -> PickOdds {
    pool.sort_by(compare_scored_mods_desc);
    with_odds(pool, |mods| Draw::by_weight(mods, draws))
}

/// The best mod the Well of Souls offers. With `lord`, the Desecrated-only mods in `pool` are one Lord's,
/// and they win near-ties: an ordinary mod is only taken when it beats the best of them by 0.1%.
pub fn best_offered(mut pool: Vec<ScoredPoolMod>, lord: bool) -> PickOdds {
    pool.sort_by(compare_scored_mods_desc);
    if lord {
        let best_lord = pool.iter().find(|m| m.is_desecrated).map_or(0.0, |m| m.est_value_div);
        // The sort is stable, so each of the three groups stays best first.
        pool.sort_by_key(|m| match m.is_desecrated {
            false if m.est_value_div > best_lord * 1.001 => 0,
            true => 1,
            false => 2,
        });
    }
    with_odds(pool, |mods| Draw::well(mods, lord, WELL_CHOICES))
}

fn with_odds(pool: Vec<ScoredPoolMod>, draw: impl Fn(&[DrawMod]) -> Draw) -> PickOdds {
    let draw = draw(&pool.iter().map(DrawMod::from).collect::<Vec<_>>());
    let odds = draw.best_of();
    (pool.into_iter().zip(odds).filter(|(_, p)| *p > 1e-9).collect(), draw)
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

/// What an item is worth without the mod being replaced, or as it is when nothing is.
fn value_without(root_unified_div: f64, replacing_idx: Option<usize>, removed_factor: f64) -> f64 {
    match replacing_idx {
        Some(_) => (root_unified_div / removed_factor.clamp(0.5, 25.0)).max(0.01),
        None => root_unified_div.max(0.01),
    }
}

/// Evaluate a pool move without a Lord omen: the best of `draws_k` mods by weight, or the best mod the Well
/// of Souls offers when `include_desecrated`.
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
    let base_div = value_without(root_unified_div, replacing_idx, removed_factor);
    let desecrated = if include_desecrated { Desecrated::AnyLord } else { Desecrated::None };
    let pool = build_scored_pool(
        parsed, side, min_ilvl, desecrated, replacing_idx, pdb, model, overrides, base_div,
    );
    let pool_size = pool.len();
    let (dist, draw) =
        if include_desecrated { best_offered(pool, false) } else { best_drawn(pool, draws_k) };
    // Only a revealed Forgemark adds a Fractured mod.
    let reveal = mark_fractured.then_some(&FORGEMARK_REVEAL);
    summarize_pool_move(
        parsed,
        item_text,
        &dist,
        pool_size,
        draw.estimates().iter().copied().chain(reveal).collect(),
        |_| removed_factor,
        mark_fractured,
        mark_desecrated,
        verb_label,
        root_unified_div.max(base_div),
    )
}

/// Exact best-of-two distribution for `Omen of Abyssal Echoes`: two independent Well of Souls
/// unveils where the player keeps the better pick (`P_echo(i) = (1 - F_{i-1})^2 - (1 - F_i)^2`).
pub fn apply_abyssal_echoes_best_of_two(dist: &[(ScoredPoolMod, f64)]) -> Vec<(ScoredPoolMod, f64)> {
    let mut out = Vec::with_capacity(dist.len());
    let mut cum_better = 0.0_f64;
    for (m, p) in dist {
        let surv_before = (1.0 - cum_better).max(0.0);
        let surv_after = (1.0 - (cum_better + *p)).max(0.0);
        let p_echo = (surv_before * surv_before - surv_after * surv_after).max(0.0);
        cum_better += *p;
        if p_echo > 1e-9 {
            out.push((m.clone(), p_echo));
        }
    }
    out
}

/// Evaluate `Omen of Catalysing Exaltation` + `Greater/Perfect Exalted Orb` on an open Jewellery
/// slot, multiplying the `poe2db` roll weights of every modifier carrying `catalyst_tag_bit` by
/// `catalyst_weight_multiplier(quality)` (`CATALYST_WEIGHT`). Zero hardcoded mod tables!
#[allow(clippy::too_many_arguments)]
pub fn evaluate_catalysed_exalt_move(
    parsed: &ParsedItem,
    item_text: &str,
    side: &str,
    min_ilvl: u8,
    catalyst_tag_bit: u16,
    quality: u8,
    verb_label: &str,
    pdb: &Poe2Db,
    model: &LocalFactorModel,
    overrides: &ModelOverridesFile,
    root_unified_div: f64,
) -> Option<ExactPoolEval> {
    let base_div = root_unified_div.max(0.01);
    let mut pool = build_scored_pool(
        parsed, side, min_ilvl, Desecrated::None, None, pdb, model, overrides, base_div,
    );
    let boost = catalyst_weight_multiplier(quality);
    let mut matched = 0usize;
    for m in &mut pool {
        if (m.catalyst_mask & catalyst_tag_bit) != 0 {
            m.weight *= boost;
            matched += 1;
        }
    }
    if matched == 0 {
        return None;
    }
    let pool_size = pool.len();
    let (dist, draw) = best_drawn(pool, 1);
    let mut estimates: Vec<&'static Estimate> = draw.estimates().to_vec();
    if !estimates.contains(&&CATALYST_WEIGHT) {
        estimates.push(&CATALYST_WEIGHT);
    }
    summarize_pool_move(
        parsed,
        item_text,
        &dist,
        pool_size,
        estimates,
        |_| 1.0,
        false,
        false,
        verb_label,
        base_div,
    )
}

/// Evaluate an open-slot or replacement Well of Souls unveil with `Omen of Abyssal Echoes`
/// (2 independent 3-choice unveils, taking the better pick via [`apply_abyssal_echoes_best_of_two`]).
#[allow(clippy::too_many_arguments)]
pub fn evaluate_well_with_echoes_move(
    parsed: &ParsedItem,
    item_text: &str,
    side: &str,
    min_ilvl: u8,
    replacing_idx: Option<usize>,
    removed_factor: f64,
    verb_label: &str,
    pdb: &Poe2Db,
    model: &LocalFactorModel,
    overrides: &ModelOverridesFile,
    root_unified_div: f64,
) -> Option<ExactPoolEval> {
    let base_div = value_without(root_unified_div, replacing_idx, removed_factor);
    let pool = build_scored_pool(
        parsed, side, min_ilvl, Desecrated::AnyLord, replacing_idx, pdb, model, overrides, base_div,
    );
    let pool_size = pool.len();
    let (single_dist, draw) = best_offered(pool, false);
    let dist = apply_abyssal_echoes_best_of_two(&single_dist);
    summarize_pool_move(
        parsed,
        item_text,
        &dist,
        pool_size,
        draw.estimates().to_vec(),
        |_| removed_factor,
        false,
        true,
        verb_label,
        root_unified_div.max(base_div),
    )
}

/// Evaluate a full-side `Omen of Sinistral / Dextral Necromancy` + Bone move when a side is full
/// (`3/3`) with unfractured mod(s) (`removals`) and no Desecrated mod exists on the item yet:
/// removes 1 random unfractured mod from `side` and unveils a Desecrated mod on that same side.
#[allow(clippy::too_many_arguments)]
pub fn evaluate_full_side_desecrate_move(
    parsed: &ParsedItem,
    item_text: &str,
    side: &str,
    min_ilvl: u8,
    removals: &[(usize, f64)],
    verb_label: &str,
    pdb: &Poe2Db,
    model: &LocalFactorModel,
    overrides: &ModelOverridesFile,
    root_unified_div: f64,
) -> Option<ExactPoolEval> {
    if removals.is_empty() {
        return None;
    }
    let mut dist: Vec<(ScoredPoolMod, f64)> = Vec::new();
    let mut estimates: Vec<&'static Estimate> = Vec::new();
    for &(idx, factor) in removals {
        let base_div = value_without(root_unified_div, Some(idx), factor);
        let pool = build_scored_pool(
            parsed, side, min_ilvl, Desecrated::AnyLord, Some(idx), pdb, model, overrides, base_div,
        );
        let (odds, draw) = best_offered(pool, false);
        dist.extend(odds.into_iter().map(|(m, p)| (m, p / removals.len() as f64)));
        for &e in draw.estimates() {
            if !estimates.contains(&e) {
                estimates.push(e);
            }
        }
    }
    if dist.is_empty() {
        return None;
    }
    dist.sort_by(|a, b| compare_scored_mods_desc(&a.0, &b.0));
    let factor_of = |idx: Option<usize>| {
        removals.iter().find(|(i, _)| Some(*i) == idx).map_or(1.0, |(_, factor)| *factor)
    };
    let ref_div = removals
        .iter()
        .map(|&(idx, factor)| value_without(root_unified_div, Some(idx), factor))
        .fold(root_unified_div, f64::max);
    let pool_size =
        dist.iter().map(|(m, _)| (&m.family, &m.text, m.tier)).collect::<HashSet<_>>().len();
    summarize_pool_move(
        parsed, item_text, &dist, pool_size, estimates, factor_of, false, true, verb_label, ref_div,
    )
}

/// Evaluate a Bloodvial / Bloodstone Forgemark (`Bloodvial of Eldra` / `Rithva` / `Sevira` /
/// `Komaki` / `Bloodstone of Sevira`) directly from `poe2db_1_0.json`'s `bloodmark` table for
/// `parsed.slot_key`, filtering by `bloodmark_tag` (when non-empty), `side`, `ilvl`, and held
/// families. Zero hardcoded mod lists; labels `FORGEMARK_REVEAL` + `BLOODMARK_WEIGHTS` when weights
/// are unknown.
#[allow(clippy::too_many_arguments)]
pub fn evaluate_bloodmark_pool_move(
    parsed: &ParsedItem,
    item_text: &str,
    side: &str,
    bloodmark_tag: &str,
    replacing_idx: usize,
    removed_factor: f64,
    verb_label: &str,
    pdb: &Poe2Db,
    model: &LocalFactorModel,
    overrides: &ModelOverridesFile,
    root_unified_div: f64,
) -> Option<ExactPoolEval> {
    let slot_db = pdb.slot_db(&parsed.slot_key)?;
    if slot_db.bloodmark.is_empty() {
        return None;
    }
    let held = held_groups(parsed, Some(replacing_idx), pdb);
    let ilvl = parsed.ilvl.max(1);
    let base_div = value_without(root_unified_div, Some(replacing_idx), removed_factor);
    let mut any_unknown_weight = false;
    let pool: Vec<ScoredPoolMod> = slot_db
        .bloodmark
        .iter()
        .filter(|bm| {
            bm.side.eq_ignore_ascii_case(side)
                && bm.ilvl <= ilvl
                && (bloodmark_tag.is_empty()
                    || bm.tags.is_empty()
                    || bm.tags.iter().any(|t| t.eq_ignore_ascii_case(bloodmark_tag)))
                && (bm.family.is_empty() || !held.contains(&bm.family))
        })
        .filter_map(|bm| {
            let text = render_poe2db_midroll_text(&bm.text);
            if text.is_empty() {
                return None;
            }
            if !bm.weight_known {
                any_unknown_weight = true;
            }
            let w = if bm.weight_known && bm.weight > 0 {
                f64::from(bm.weight)
            } else {
                1.0
            };
            Some(ScoredPoolMod {
                est_value_div: estimate_mod_value_div(parsed, &text, 1, base_div, model, overrides),
                text,
                family: bm.family.clone(),
                tier: 1,
                ilvl: bm.ilvl,
                weight: w,
                weight_known: bm.weight_known,
                is_lord: false,
                is_desecrated: false,
                catalyst_mask: 0,
                replaces: Some(replacing_idx),
            })
        })
        .collect();
    let pool_size = pool.len();
    if pool_size == 0 {
        return None;
    }
    let (dist, _draw) = best_drawn(pool, 1);
    let mut estimates: Vec<&'static Estimate> = vec![&FORGEMARK_REVEAL];
    if any_unknown_weight {
        estimates.push(&BLOODMARK_WEIGHTS);
    }
    summarize_pool_move(
        parsed,
        item_text,
        &dist,
        pool_size,
        estimates,
        |_| removed_factor,
        true,
        false,
        verb_label,
        root_unified_div.max(base_div),
    )
}

/// The mod a Chaos Orb adds after removing one of `removals` at random, best first. It can land on the side
/// of the removed mod or on any other side with room. Each removal comes with the value factor of its mod.
#[allow(clippy::too_many_arguments)]
pub fn replacement_odds(
    parsed: &ParsedItem,
    removals: &[(usize, f64)],
    min_ilvl: u8,
    pdb: &Poe2Db,
    model: &LocalFactorModel,
    overrides: &ModelOverridesFile,
    root_unified_div: f64,
) -> (Vec<(ScoredPoolMod, f64)>, Vec<&'static Estimate>) {
    let (_, meta) = state_from_parsed(parsed);
    let (max_p, max_s) = meta.max_ps();
    let mut dist = Vec::new();
    let mut estimates: Vec<&'static Estimate> = Vec::new();
    for &(idx, factor) in removals {
        let base_div = value_without(root_unified_div, Some(idx), factor);
        let has_room = |side: &str, max: u8| {
            let left = parsed.mods.iter().enumerate().filter(|(i, m)| *i != idx && m.side == side).count();
            left < usize::from(max)
        };
        let sides: Vec<&str> =
            [("prefix", max_p), ("suffix", max_s)].into_iter().filter(|(s, max)| has_room(s, *max)).map(|(s, _)| s).collect();
        let pool = sides
            .iter()
            .flat_map(|side| {
                build_scored_pool(
                    parsed, side, min_ilvl, Desecrated::None, Some(idx), pdb, model, overrides, base_div,
                )
            })
            .collect();
        let (odds, draw) = best_drawn(pool, 1);
        dist.extend(odds.into_iter().map(|(m, p)| (m, p / removals.len() as f64)));
        let both_sides = (sides.len() > 1).then_some(&SIDE_BY_WEIGHT);
        for e in both_sides.into_iter().chain(draw.estimates().iter().copied()) {
            if !estimates.contains(&e) {
                estimates.push(e);
            }
        }
    }
    dist.sort_by(|a, b| compare_scored_mods_desc(&a.0, &b.0));
    (dist, estimates)
}

/// Evaluate a Chaos Orb that removes one of `removals`, see [`replacement_odds`].
#[allow(clippy::too_many_arguments)]
pub fn evaluate_replacement_move(
    parsed: &ParsedItem,
    item_text: &str,
    removals: &[(usize, f64)],
    min_ilvl: u8,
    verb_label: &str,
    pdb: &Poe2Db,
    model: &LocalFactorModel,
    overrides: &ModelOverridesFile,
    root_unified_div: f64,
) -> Option<ExactPoolEval> {
    let (dist, estimates) =
        replacement_odds(parsed, removals, min_ilvl, pdb, model, overrides, root_unified_div);
    let factor_of = |idx: Option<usize>| {
        removals.iter().find(|(i, _)| Some(*i) == idx).map_or(1.0, |(_, factor)| *factor)
    };
    let ref_div = removals
        .iter()
        .map(|&(idx, factor)| value_without(root_unified_div, Some(idx), factor))
        .fold(root_unified_div, f64::max);
    // A mod that can follow several removals is still one mod.
    let pool_size =
        dist.iter().map(|(m, _)| (&m.family, &m.text, m.tier)).collect::<HashSet<_>>().len();
    summarize_pool_move(
        parsed, item_text, &dist, pool_size, estimates, factor_of, false, false, verb_label, ref_div,
    )
}

/// Boil exact odds (best mods first) down to top mods and at most three outcomes to price.
#[allow(clippy::too_many_arguments)]
fn summarize_pool_move(
    parsed: &ParsedItem,
    item_text: &str,
    dist: &[(ScoredPoolMod, f64)],
    pool_size: usize,
    estimates: Vec<&'static Estimate>,
    removed_factor_of: impl Fn(Option<usize>) -> f64,
    mark_fractured: bool,
    mark_desecrated: bool,
    verb_label: &str,
    ref_div: f64,
) -> Option<ExactPoolEval> {
    if dist.is_empty() {
        return None;
    }
    let local_ev_div: f64 = dist.iter().map(|(e, p)| e.est_value_div * p).sum();

    // Top-6 exact individual mod odds (deduplicated by family for clean display, summing tier probs)
    let top_mod_odds = summarize_top_mod_odds(dist, 6);

    // Partition exact distribution into 3 tight, probability-bounded quantiles anchored to Stage C:
    //   1. Top Hit: strictly above `ref_div * 1.15`, capped at <= 25% cumulative mass (so a single
    //      jackpot exemplar can NEVER be multiplied by 60%–100% of a broad pool!)
    //   2. Mid:     entries >= `ref_div * 0.98`, capped at <= 35% cumulative mass
    //   3. Miss:    remaining pool mass (priced algebraically via `RemoveModFactor`)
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
        for item in dist {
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
        for item in dist {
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
    let mut top_mod_text: Option<String> = None;
    let mut top_prob = 0.0_f64;
    if !top_slice.is_empty() {
        let p_top: f64 = top_slice.iter().map(|(_, p)| *p).sum();
        if let Some(rep) = representative_bucket_entry(&top_slice) {
            top_mod_text = Some(rep.text.clone());
            top_prob = p_top;
            outcomes.push(CandidateOutcome {
                label: format!("{verb_label} {}", short_snippet(&rep.text)),
                prob: p_top,
                is_hit: true,
                synthesized_text: Some(remove_mod_and_add(
                    item_text,
                    parsed,
                    rep.replaces,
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
    let mut mid_mod_text: Option<String> = None;
    let mut mid_prob = 0.0_f64;
    if !mid_slice.is_empty() {
        let p_mid: f64 = mid_slice.iter().map(|(_, p)| *p).sum();
        if let Some(rep) = representative_bucket_entry(&mid_slice) {
            mid_mod_text = Some(rep.text.clone());
            mid_prob = p_mid;
            outcomes.push(CandidateOutcome {
                label: format!("Mid {}", short_snippet(&rep.text)),
                prob: p_mid,
                is_hit: true,
                synthesized_text: Some(remove_mod_and_add(
                    item_text,
                    parsed,
                    rep.replaces,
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
    let mut miss_mod_text: Option<String> = None;
    if !miss_slice.is_empty() {
        let p_miss: f64 = miss_slice.iter().map(|(_, p)| *p).sum();
        if let Some(rep) = representative_bucket_entry(&miss_slice) {
            miss_mod_text = Some(rep.text.clone());
            outcomes.push(CandidateOutcome {
                label: format!("Miss {}", short_snippet(&rep.text)),
                prob: p_miss,
                is_hit: false,
                synthesized_text: Some(remove_mod_and_add(
                    item_text,
                    parsed,
                    rep.replaces,
                    Some(&rep.text),
                    false,
                    mark_fractured,
                    mark_desecrated || rep.is_desecrated,
                )),
                extra_cost_div: 0.0,
                fixed_value_div: None,
                algebra: Some(OutcomeAlgebra::RemoveModFactor {
                    removed_factor: removed_factor_of(rep.replaces),
                }),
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
        all_lord_options_shown: false,
        top_mod_text,
        top_prob,
        mid_mod_text,
        mid_prob,
        miss_mod_text,
        estimates,
    })
}

/// Evaluate ANY Abyssal Lord Omen (`amanamu` / `kurgal` / `ulaman`) on ANY eligible slot & side
/// directly from `poe2db_1_0.json` + `LocalFactorModel`. The Well offers that Lord's mods first and
/// fills what is left with ordinary mods.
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
    let base_div = value_without(root_unified_div, replacing_idx, removed_factor);
    let pool = build_scored_pool(
        parsed, side, 0, Desecrated::Lord(lord_key), replacing_idx, pdb, model, overrides, base_div,
    );
    let mut lord_entries: Vec<ScoredPoolMod> = pool.iter().filter(|e| e.is_lord).cloned().collect();
    if lord_entries.is_empty() {
        return None;
    }
    lord_entries.sort_by(compare_scored_mods_desc);
    let lord_n = lord_entries.len();
    let lord_option_texts: Vec<String> = lord_entries.iter().map(|e| e.text.clone()).collect();

    let (dist, draw) = best_offered(pool, true);
    let normal_fill_slots = draw.ordinary_choices();
    let all_lord_options_shown = draw.shows_all_desecrated_only();
    if dist.is_empty() {
        return None;
    }

    let local_ev_div: f64 = dist.iter().map(|(e, p)| e.est_value_div * p).sum();
    let top_mod_odds = summarize_top_mod_odds(&dist, 6);

    let mut outcomes: Vec<CandidateOutcome> = Vec::with_capacity(3);
    if all_lord_options_shown {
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
        // Not every Lord mod fits in the offer: emit exact top-2 winning Lord mods + any tail (`3/N` exact order-stat probs!)
        let kind = |e: &ScoredPoolMod| if e.is_lord { lord_display } else { "normal" };
        let (top0, p0) = &dist[0];
        outcomes.push(CandidateOutcome {
            label: format!(
                "Unveil ({:.0}% {}): {}",
                p0 * 100.0,
                kind(top0),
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
                    "Alt ({:.0}% {}): {}",
                    p1 * 100.0,
                    kind(top1),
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
                    "Fallback ({:.0}% {}): {}",
                    rem_p * 100.0,
                    kind(tail_rep),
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
        all_lord_options_shown,
        top_mod_text: None,
        top_prob: 0.0,
        mid_mod_text: None,
        mid_prob: 0.0,
        miss_mod_text: None,
        estimates: draw.estimates().to_vec(),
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
            // The map has no order of its own, and the first entry decides what 2x Forgemark aims for.
            .then_with(|| a.mod_text.cmp(&b.mod_text))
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
    fn equal_top_mods_are_always_listed_in_the_same_order() {
        let dist: Vec<(ScoredPoolMod, f64)> = (0..8)
            .rev()
            .map(|i| {
                let entry = ScoredPoolMod {
                    family: format!("Fam{i}"),
                    text: format!("Mod {i}"),
                    tier: 1,
                    ilvl: 1,
                    weight: 100.0,
                    weight_known: true,
                    est_value_div: 1.0,
                    is_lord: false,
                    is_desecrated: false,
                    catalyst_mask: 0,
                    replaces: None,
                };
                (entry, 0.125)
            })
            .collect();
        let texts: Vec<String> =
            summarize_top_mod_odds(&dist, 6).into_iter().map(|o| o.mod_text).collect();
        assert_eq!(texts, ["Mod 0", "Mod 1", "Mod 2", "Mod 3", "Mod 4", "Mod 5"]);
    }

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
                ilvl: 65,
                weight: w,
                weight_known: true,
                est_value_div: (10 - i) as f64,
                is_lord: false,
                is_desecrated: false,
                catalyst_mask: 0,
                replaces: None,
            })
            .collect();

        let got = best_drawn(entries, 3).1.best_of();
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
