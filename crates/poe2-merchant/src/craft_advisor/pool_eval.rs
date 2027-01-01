//! Odds and local value of every pool-based move, from `poe2db_1_0.json` and the learned price curves
//! (`LocalFactorModel` + `ModelOverridesFile`), with no mod tables of its own.
//!
//! The draw rules, and what they assume where the game data is silent, live in
//! [`poe2_craft_solver::draw`] and [`poe2_craft_solver::estimates`]. This module picks which mods go in,
//! scores them, and always takes the best one offered.

#![forbid(unsafe_code)]

pub mod stratify;
use stratify::{
    representative_bucket_entry, representative_bucket_entry_filtered,
    representative_bucket_entry_idx,
};

use crate::craft_advisor::moves::{CandidateOutcome, OutcomeAlgebra};
use crate::craft_advisor::synth::{
    add_two_mods_with_sides, remove_mod_and_add_with_side,
    strip_unfractured_mods_and_add_with_sides,
};
use crate::local_model::{LocalFactorModel, ModelOverridesFile, normalize_mod_key_and_roll};
use poe2_craft_solver::estimates::{
    BLOODMARK_WEIGHTS, BONE_PREFIX_CHANCE, BONE_SIDE, CATALYST_WEIGHT, FORGEMARK_REVEAL,
    HIDDEN_WEIGHT, SIDE_BY_WEIGHT, catalyst_weight_multiplier,
};
use poe2_craft_solver::poe2db::PooledTier;
use poe2_craft_solver::{
    Draw, DrawMod, DrawModRef, Estimate, ParsedItem, Poe2Db, WELL_CHOICES, projected_defences,
    state_from_parsed,
};
use serde::{Deserialize, Serialize};
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, RwLock};

/// Pure pre-parsed metadata for one static `poe2db` tier text string, memoized per-thread to
/// eliminate 100k+ redundant `render_poe2db_midroll_text` + `normalize_mod_key_and_roll` string
/// parses across Depth-2 Bellman continuation expansions (100% deterministic, zero mutexes).
struct CachedTierParse {
    midroll_text: String,
    parts: Vec<(String, f64)>,
    is_local_def: bool,
    extra_flat_es: i32,
    extra_flat_ar: i32,
    extra_flat_ev: i32,
    extra_inc_es: i32,
    extra_inc_ar: i32,
    extra_inc_ev: i32,
    is_local_wpn_phys_pct: bool,
    is_local_wpn_adds: bool,
    primary_roll: f64,
}

const MAX_TIER_PARSE_CACHE: usize = 4096;

struct CachedPoolEntry {
    family: String,
    tier: u8,
    ilvl: u8,
    weight: u32,
    weight_known: bool,
    desecrated_only: bool,
    catalyst_mask: u16,
    tp: Arc<CachedTierParse>,
    learned_mult: f64,
    any_learned: bool,
}

struct CachedPoolFamily {
    family: String,
    tokens_low: Vec<String>,
    entries: Vec<CachedPoolEntry>,
}

struct CachedRawPool {
    families: Vec<CachedPoolFamily>,
    total_entries: usize,
    has_unknown_ord: bool,
    has_unknown_desec: bool,
    has_local_scaling_tier: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct ScopedPoolKey {
    slot_key: String,
    is_suffix: bool,
    min_ilvl: u8,
    ilvl: u8,
    desec_kind: u8,
    lord: Option<String>,
}

type SharedScopedPoolMap = Arc<RwLock<HashMap<ScopedPoolKey, Arc<CachedRawPool>>>>;

#[derive(Clone)]
pub(crate) struct ScopedPoolCacheHandle(SharedScopedPoolMap);

struct ScopedPoolCacheState {
    depth: usize,
    shared: Option<SharedScopedPoolMap>,
}

thread_local! {
    static TIER_PARSE_CACHE: RefCell<HashMap<String, Arc<CachedTierParse>>> =
        RefCell::new(HashMap::with_capacity(512));
    static SCOPED_POOL_CACHE: RefCell<ScopedPoolCacheState> = const {
        RefCell::new(ScopedPoolCacheState {
            depth: 0,
            shared: None,
        })
    };
}

/// RAII guard enabling per-call caching of unfiltered `(slot_key, side, min_ilvl, ilvl, desecrated)`
/// pools and static `LocalFactorModel` multipliers across root moves and Depth-2 continuation
/// expansions (including scoped worker threads via [`attach_scoped_pool_cache`]). Clears
/// immediately on `Drop` (even on panic) so stale model/db data can never leak across calls.
pub(crate) struct ScopedPoolCacheGuard {
    prev_shared: Option<SharedScopedPoolMap>,
    attached: bool,
}

pub(crate) fn enter_scoped_pool_cache() -> ScopedPoolCacheGuard {
    SCOPED_POOL_CACHE.with(|cell| {
        let mut st = cell.borrow_mut();
        if st.depth == 0 {
            st.shared = Some(Arc::new(RwLock::new(HashMap::with_capacity(32))));
        }
        st.depth += 1;
    });
    ScopedPoolCacheGuard {
        prev_shared: None,
        attached: false,
    }
}

pub(crate) fn current_scoped_pool_cache() -> Option<ScopedPoolCacheHandle> {
    SCOPED_POOL_CACHE.with(|cell| {
        let st = cell.borrow();
        if st.depth > 0 {
            st.shared.as_ref().map(|m| ScopedPoolCacheHandle(Arc::clone(m)))
        } else {
            None
        }
    })
}

pub(crate) fn attach_scoped_pool_cache(shared: ScopedPoolCacheHandle) -> ScopedPoolCacheGuard {
    let prev_shared = SCOPED_POOL_CACHE.with(|cell| {
        let mut st = cell.borrow_mut();
        st.depth += 1;
        st.shared.replace(shared.0)
    });
    ScopedPoolCacheGuard {
        prev_shared,
        attached: true,
    }
}

impl Drop for ScopedPoolCacheGuard {
    fn drop(&mut self) {
        SCOPED_POOL_CACHE.with(|cell| {
            let mut st = cell.borrow_mut();
            st.depth = st.depth.saturating_sub(1);
            if self.attached {
                st.shared = self.prev_shared.take();
            } else if st.depth == 0 {
                st.shared = None;
            }
        });
    }
}

fn median_u32(known: impl Iterator<Item = u32>) -> Option<u32> {
    let mut vals: Vec<u32> = known.filter(|&w| w > 0).collect();
    vals.sort_unstable();
    vals.get(vals.len() / 2).copied()
}

fn parse_tier_text_cached(raw_text: &str) -> Arc<CachedTierParse> {
    TIER_PARSE_CACHE.with(|cell| {
        if let Some(hit) = cell.borrow().get(raw_text) {
            return Arc::clone(hit);
        }
        let midroll_text = render_poe2db_midroll_text(raw_text);
        let mut parts: Vec<(String, f64)> = Vec::new();
        let mut extra_flat_es = 0i32;
        let mut extra_flat_ar = 0i32;
        let mut extra_flat_ev = 0i32;
        let mut extra_inc_es = 0i32;
        let mut extra_inc_ar = 0i32;
        let mut extra_inc_ev = 0i32;

        let low = midroll_text.to_ascii_lowercase();
        let is_local_def = !low.contains("minions")
            && !low.contains("from equipped")
            && !low.contains("recharge")
            && !low.contains("delay")
            && !low.contains("applies to")
            && (low.contains("energy shield")
                || low.contains("evasion rating")
                || low.contains("evasion")
                || low.contains("armour"));

        for part in midroll_text.split(" + ") {
            let p = part.trim();
            if p.is_empty() {
                continue;
            }
            let (mod_key, roll) = normalize_mod_key_and_roll(p);
            if !mod_key.is_empty() {
                parts.push((mod_key, roll));
            }
            if is_local_def && roll.is_finite() && roll > 0.0 {
                let p_low = p.to_ascii_lowercase();
                let r = roll.round() as i32;
                if p_low.contains("to maximum energy shield") && !p_low.contains("increased") {
                    extra_flat_es += r;
                } else if p_low.contains("to armour") && !p_low.contains("increased") {
                    extra_flat_ar += r;
                } else if p_low.contains("to evasion rating") && !p_low.contains("increased") {
                    extra_flat_ev += r;
                } else if p_low.contains("increased") {
                    if p_low.contains("energy shield")
                        && !p_low.contains("recharge")
                        && !p_low.contains("delay")
                    {
                        extra_inc_es += r;
                    }
                    if p_low.contains("armour") && !p_low.contains("break") {
                        extra_inc_ar += r;
                    }
                    if p_low.contains("evasion") {
                        extra_inc_ev += r;
                    }
                }
            }
        }

        let is_wpn_scope = !low.contains("to attacks")
            && !low.contains("to spells")
            && !low.contains("minions");
        let is_local_wpn_phys_pct = is_wpn_scope && low.contains("% increased physical damage");
        let is_local_wpn_adds =
            is_wpn_scope && low.starts_with("adds ") && low.ends_with(" damage");
        let primary_roll = if is_local_wpn_phys_pct || is_local_wpn_adds {
            normalize_mod_key_and_roll(&midroll_text).1
        } else {
            0.0
        };

        let parsed = Arc::new(CachedTierParse {
            midroll_text,
            parts,
            is_local_def,
            extra_flat_es,
            extra_flat_ar,
            extra_flat_ev,
            extra_inc_es,
            extra_inc_ar,
            extra_inc_ev,
            is_local_wpn_phys_pct,
            is_local_wpn_adds,
            primary_roll,
        });
        let mut map = cell.borrow_mut();
        if map.len() >= MAX_TIER_PARSE_CACHE {
            map.clear();
        }
        map.insert(raw_text.to_string(), Arc::clone(&parsed));
        parsed
    })
}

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
    pub side: &'static str,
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
    /// Optional distinct-family alternate miss modifier text so same-side 2x Forgemark never
    /// synthesizes two identical miss modifiers on the same side.
    pub alt_miss_mod_text: Option<String>,
    /// What the odds assume because the game data does not say. Empty when nothing is guessed.
    pub estimates: Vec<&'static Estimate>,
}

/// Replace `poe2db` range tokens like `(15—25)` or `(13-17)` with their midpoint (`20`, `15`)
/// and separate glued multi-line hybrid clauses (e.g. `"(39—42)% increased Energy Shield+(42—49)
/// to maximum Life"` -> `"40% increased Energy Shield + +45 to maximum Life"`, or
/// `"+(26—30) to maximum Energy Shield(39—42)% increased Energy Shield"` -> `"+28 to maximum Energy
/// Shield + 40% increased Energy Shield"`) so synthesized mod lines and `parse_tier_text_cached`
/// match real in-game multi-line clipboard text cleanly.
pub fn render_poe2db_midroll_text(raw: &str) -> String {
    let bytes = raw.as_bytes();
    let n = bytes.len();
    let mut out = String::with_capacity(n + 16);
    let mut i = 0usize;
    let push_sep_if_glued = |out: &mut String, next_byte: u8| {
        let Some(&prev_byte) = out.as_bytes().last() else {
            return;
        };
        if !prev_byte.is_ascii_alphabetic() {
            return;
        }
        let is_clause_start = next_byte == b'+' || next_byte.is_ascii_digit() || next_byte == b'(';
        let is_camel_clause = prev_byte.is_ascii_lowercase()
            && next_byte.is_ascii_uppercase()
            && !(out.ends_with(" on") || out == "on");
        if is_clause_start || is_camel_clause {
            out.push_str(" + ");
        }
    };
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
                push_sep_if_glued(&mut out, b'(');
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
            if ch.is_ascii() {
                push_sep_if_glued(&mut out, ch as u8);
            }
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

/// Precomputed per-item local defence / weapon DPS baseline hoisted once outside `build_scored_pool`'s
/// 200-tier scoring loop (eliminates redundant `state_from_parsed` + `projected_defences` +
/// baseline `lookup_learned_mod_mult` calls per tier while staying 100% bit-exact).
pub(crate) struct PoolModBaseline {
    has_armour_def: bool,
    st: poe2_craft_solver::state::CraftState,
    meta: poe2_craft_solver::state::ItemMeta,
    old_es: i32,
    old_ev: i32,
    old_ar: i32,
    old_es_mult: Option<f64>,
    old_ar_mult: Option<f64>,
    old_ev_mult: Option<f64>,
    old_dps_mult: Option<f64>,
}

impl PoolModBaseline {
    pub(crate) fn build(parsed: &ParsedItem, model: &LocalFactorModel, overrides: &ModelOverridesFile) -> Self {
        let has_armour_def = parsed.energy_shield > 0 || parsed.armour > 0 || parsed.evasion > 0;
        if has_armour_def {
            let (st, meta) = state_from_parsed(parsed);
            let (old_es, old_ev, old_ar) = projected_defences(&st, &meta, false);
            let old_es_mult = (old_es > 0)
                .then(|| model.lookup_learned_mod_mult(overrides, &parsed.slot_key, "Energy Shield: #", f64::from(old_es)))
                .flatten();
            let old_ar_mult = (old_ar > 0)
                .then(|| model.lookup_learned_mod_mult(overrides, &parsed.slot_key, "Armour: #", f64::from(old_ar)))
                .flatten();
            let old_ev_mult = (old_ev > 0)
                .then(|| model.lookup_learned_mod_mult(overrides, &parsed.slot_key, "Evasion Rating: #", f64::from(old_ev)))
                .flatten();
            Self {
                has_armour_def: true,
                st,
                meta,
                old_es,
                old_ev,
                old_ar,
                old_es_mult,
                old_ar_mult,
                old_ev_mult,
                old_dps_mult: None,
            }
        } else {
            let old_dps_mult = (parsed.total_dps.is_finite() && parsed.total_dps > 0.0)
                .then(|| model.lookup_learned_mod_mult(overrides, &parsed.slot_key, "Weapon DPS: #", parsed.total_dps))
                .flatten();
            Self {
                has_armour_def: false,
                st: poe2_craft_solver::state::CraftState::empty(),
                meta: poe2_craft_solver::state::ItemMeta::default(),
                old_es: 0,
                old_ev: 0,
                old_ar: 0,
                old_es_mult: None,
                old_ar_mult: None,
                old_ev_mult: None,
                old_dps_mult,
            }
        }
    }
}

pub(crate) fn estimate_mod_value_div_cached(
    parsed: &ParsedItem,
    midroll_text: &str,
    tier: u8,
    base_div: f64,
    model: &LocalFactorModel,
    overrides: &ModelOverridesFile,
    baseline: &PoolModBaseline,
) -> f64 {
    let tp = parse_tier_text_cached(midroll_text);
    score_cached_tier(parsed, &tp, tier, base_div, model, overrides, baseline)
}

fn score_cached_tier(
    parsed: &ParsedItem,
    tp: &CachedTierParse,
    tier: u8,
    base_div: f64,
    model: &LocalFactorModel,
    overrides: &ModelOverridesFile,
    baseline: &PoolModBaseline,
) -> f64 {
    let base = base_div.max(0.01);
    let mut total_mult = 1.0_f64;
    let mut any_learned = false;

    for (mod_key, roll) in &tp.parts {
        if let Some(m) = model.lookup_learned_mod_mult(overrides, &parsed.slot_key, mod_key, *roll) {
            total_mult *= m;
            any_learned = true;
        }
    }

    if tp.is_local_def && baseline.has_armour_def {
        let mut meta2 = baseline.meta;
        meta2.extra_flat_es += tp.extra_flat_es;
        meta2.extra_flat_ar += tp.extra_flat_ar;
        meta2.extra_flat_ev += tp.extra_flat_ev;
        meta2.extra_inc_es += tp.extra_inc_es;
        meta2.extra_inc_ar += tp.extra_inc_ar;
        meta2.extra_inc_ev += tp.extra_inc_ev;
        let (new_es, new_ev, new_ar) = projected_defences(&baseline.st, &meta2, false);
        let mut apply_def_ratio = |old_v: i32, new_v: i32, old_m_opt: Option<f64>, header_key: &str| {
            if old_v > 0
                && new_v > old_v
                && let Some(old_m) = old_m_opt
                && old_m > 1e-4
                && let Some(new_m) = model.lookup_learned_mod_mult(
                    overrides,
                    &parsed.slot_key,
                    header_key,
                    f64::from(new_v),
                )
            {
                total_mult *= (new_m / old_m).clamp(0.8, 16.0);
                any_learned = true;
            }
        };
        apply_def_ratio(baseline.old_es, new_es, baseline.old_es_mult, "Energy Shield: #");
        apply_def_ratio(baseline.old_ar, new_ar, baseline.old_ar_mult, "Armour: #");
        apply_def_ratio(baseline.old_ev, new_ev, baseline.old_ev_mult, "Evasion Rating: #");
    } else if parsed.total_dps.is_finite()
        && parsed.total_dps > 0.0
        && (tp.is_local_wpn_phys_pct || tp.is_local_wpn_adds)
    {
        let est_new_dps = if tp.is_local_wpn_phys_pct {
            parsed.total_dps * (1.0 + tp.primary_roll * 0.0035)
        } else {
            parsed.total_dps + tp.primary_roll * 1.5
        };
        if let Some(old_m) = baseline.old_dps_mult
            && old_m > 1e-4
            && let Some(new_m) = model.lookup_learned_mod_mult(
                overrides,
                &parsed.slot_key,
                "Weapon DPS: #",
                est_new_dps,
            )
        {
            total_mult *= (new_m / old_m).clamp(0.8, 12.0);
            any_learned = true;
        }
    }

    let tie_break = if any_learned {
        1.0
    } else {
        1.0 + 0.0005 / (tier.max(1) as f64)
    };
    (base * total_mult.clamp(0.15, 40.0) * tie_break).max(0.001)
}

#[allow(clippy::too_many_arguments)]
fn score_cached_tier_with_precomputed(
    parsed: &ParsedItem,
    tp: &CachedTierParse,
    tier: u8,
    base_div: f64,
    model: &LocalFactorModel,
    overrides: &ModelOverridesFile,
    baseline: &PoolModBaseline,
    precomp_mult: f64,
    precomp_any_learned: bool,
) -> f64 {
    let base = base_div.max(0.01);
    let mut total_mult = precomp_mult;
    let mut any_learned = precomp_any_learned;

    if tp.is_local_def && baseline.has_armour_def {
        let mut meta2 = baseline.meta;
        meta2.extra_flat_es += tp.extra_flat_es;
        meta2.extra_flat_ar += tp.extra_flat_ar;
        meta2.extra_flat_ev += tp.extra_flat_ev;
        meta2.extra_inc_es += tp.extra_inc_es;
        meta2.extra_inc_ar += tp.extra_inc_ar;
        meta2.extra_inc_ev += tp.extra_inc_ev;
        let (new_es, new_ev, new_ar) = projected_defences(&baseline.st, &meta2, false);
        let mut apply_def_ratio = |old_v: i32, new_v: i32, old_m_opt: Option<f64>, header_key: &str| {
            if old_v > 0
                && new_v > old_v
                && let Some(old_m) = old_m_opt
                && old_m > 1e-4
                && let Some(new_m) = model.lookup_learned_mod_mult(
                    overrides,
                    &parsed.slot_key,
                    header_key,
                    f64::from(new_v),
                )
            {
                total_mult *= (new_m / old_m).clamp(0.8, 16.0);
                any_learned = true;
            }
        };
        apply_def_ratio(baseline.old_es, new_es, baseline.old_es_mult, "Energy Shield: #");
        apply_def_ratio(baseline.old_ar, new_ar, baseline.old_ar_mult, "Armour: #");
        apply_def_ratio(baseline.old_ev, new_ev, baseline.old_ev_mult, "Evasion Rating: #");
    } else if parsed.total_dps.is_finite()
        && parsed.total_dps > 0.0
        && (tp.is_local_wpn_phys_pct || tp.is_local_wpn_adds)
    {
        let est_new_dps = if tp.is_local_wpn_phys_pct {
            parsed.total_dps * (1.0 + tp.primary_roll * 0.0035)
        } else {
            parsed.total_dps + tp.primary_roll * 1.5
        };
        if let Some(old_m) = baseline.old_dps_mult
            && old_m > 1e-4
            && let Some(new_m) = model.lookup_learned_mod_mult(
                overrides,
                &parsed.slot_key,
                "Weapon DPS: #",
                est_new_dps,
            )
        {
            total_mult *= (new_m / old_m).clamp(0.8, 12.0);
            any_learned = true;
        }
    }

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
    let is_suffix = side.eq_ignore_ascii_case("suffix");
    let side_static: &'static str = if is_suffix { "suffix" } else { "prefix" };

    if let Some(shared_cache) = current_scoped_pool_cache() {
        let shared_cache = shared_cache.0;
        let (desec_kind, lord_opt) = match desecrated {
            Desecrated::None => (0u8, None),
            Desecrated::AnyLord => (1u8, None),
            Desecrated::Lord(l) => (2u8, Some(l.to_string())),
        };
        let key = ScopedPoolKey {
            slot_key: parsed.slot_key.clone(),
            is_suffix,
            min_ilvl,
            ilvl,
            desec_kind,
            lord: lord_opt,
        };
        let raw_pool = {
            let hit = shared_cache
                .read()
                .ok()
                .and_then(|guard| guard.get(&key).map(Arc::clone));
            if let Some(rc) = hit {
                rc
            } else {
                let empty = HashSet::new();
                let (mut tiers, _) = pdb.build_mod_pool(&parsed.slot_key, side_static, min_ilvl, ilvl, &empty);
                let lord = match desecrated {
                    Desecrated::Lord(l) => Some(l),
                    Desecrated::None | Desecrated::AnyLord => None,
                };
                if !matches!(desecrated, Desecrated::None) {
                    tiers.extend(pdb.desecrated_only_pool(&parsed.slot_key, side_static, lord, ilvl, &empty));
                }
                let mut has_unknown_ord = false;
                let mut has_unknown_desec = false;
                let mut has_local_scaling_tier = false;
                let mut families: Vec<CachedPoolFamily> = Vec::with_capacity(48);
                let mut total_entries = 0usize;
                for t in tiers {
                    if !t.weight_known {
                        if t.desecrated_only {
                            has_unknown_desec = true;
                        } else {
                            has_unknown_ord = true;
                        }
                    }
                    let tp = parse_tier_text_cached(&t.text);
                    if tp.midroll_text.is_empty() {
                        continue;
                    }
                    if tp.is_local_def || tp.is_local_wpn_phys_pct || tp.is_local_wpn_adds {
                        has_local_scaling_tier = true;
                    }
                    let mut learned_mult = 1.0_f64;
                    let mut any_learned = false;
                    for (mod_key, roll) in &tp.parts {
                        if let Some(m) =
                            model.lookup_learned_mod_mult(overrides, &parsed.slot_key, mod_key, *roll)
                        {
                            learned_mult *= m;
                            any_learned = true;
                        }
                    }
                    let entry = CachedPoolEntry {
                        family: t.family.clone(),
                        tier: t.tier,
                        ilvl: t.ilvl,
                        weight: t.weight,
                        weight_known: t.weight_known,
                        desecrated_only: t.desecrated_only,
                        catalyst_mask: t.catalyst_mask,
                        tp,
                        learned_mult,
                        any_learned,
                    };
                    total_entries += 1;
                    if let Some(last) = families.last_mut()
                        && last.family == t.family
                    {
                        last.entries.push(entry);
                    } else {
                        let tokens_low: Vec<String> = t
                            .family
                            .split('|')
                            .filter(|tok| !tok.is_empty())
                            .map(str::to_ascii_lowercase)
                            .collect();
                        families.push(CachedPoolFamily {
                            family: t.family,
                            tokens_low,
                            entries: vec![entry],
                        });
                    }
                }
                let rc = Arc::new(CachedRawPool {
                    families,
                    total_entries,
                    has_unknown_ord,
                    has_unknown_desec,
                    has_local_scaling_tier,
                });
                if let Ok(mut guard) = shared_cache.write() {
                    guard.entry(key).or_insert_with(|| Arc::clone(&rc));
                }
                rc
            }
        };

        let baseline_opt = raw_pool
            .has_local_scaling_tier
            .then(|| PoolModBaseline::build(parsed, model, overrides));
        let mut held_tokens_low: Vec<String> = Vec::with_capacity(held.len() * 2);
        for h in &held {
            for tok in h.split('|').filter(|s| !s.is_empty()) {
                held_tokens_low.push(tok.to_ascii_lowercase());
            }
        }
        let fam_blocked: Vec<bool> = raw_pool
            .families
            .iter()
            .map(|f| {
                !f.tokens_low.is_empty()
                    && f.tokens_low
                        .iter()
                        .any(|ft| held_tokens_low.iter().any(|ht| ht == ft))
            })
            .collect();
        let ord_prior = if raw_pool.has_unknown_ord {
            median_u32(
                raw_pool
                    .families
                    .iter()
                    .zip(&fam_blocked)
                    .filter(|&(_, &blk)| !blk)
                    .flat_map(|(f, _)| f.entries.iter())
                    .filter(|e| !e.desecrated_only && e.weight_known)
                    .map(|e| e.weight),
            )
            .unwrap_or(1000)
        } else {
            0
        };
        let desec_prior = if raw_pool.has_unknown_desec {
            median_u32(
                raw_pool
                    .families
                    .iter()
                    .zip(&fam_blocked)
                    .filter(|&(_, &blk)| !blk)
                    .flat_map(|(f, _)| f.entries.iter())
                    .filter(|e| e.desecrated_only && e.weight_known)
                    .map(|e| e.weight),
            )
            .unwrap_or(HIDDEN_WEIGHT)
        } else {
            0
        };

        let mut out = Vec::with_capacity(raw_pool.total_entries);
        let base_val = base_div.max(0.01);
        for (f, &blk) in raw_pool.families.iter().zip(&fam_blocked) {
            if blk {
                continue;
            }
            for e in &f.entries {
                let weight = if e.weight_known {
                    e.weight
                } else if e.desecrated_only {
                    desec_prior
                } else {
                    ord_prior
                };
                let est_value_div = if let Some(ref baseline) = baseline_opt
                    && (e.tp.is_local_def
                        || e.tp.is_local_wpn_phys_pct
                        || e.tp.is_local_wpn_adds)
                {
                    score_cached_tier_with_precomputed(
                        parsed,
                        &e.tp,
                        e.tier,
                        base_div,
                        model,
                        overrides,
                        baseline,
                        e.learned_mult,
                        e.any_learned,
                    )
                } else {
                    let tie_break = if e.any_learned {
                        1.0
                    } else {
                        1.0 + 0.0005 / (e.tier.max(1) as f64)
                    };
                    (base_val * e.learned_mult.clamp(0.15, 40.0) * tie_break).max(0.001)
                };
                out.push(ScoredPoolMod {
                    side: side_static,
                    est_value_div,
                    text: e.tp.midroll_text.clone(),
                    family: e.family.clone(),
                    tier: e.tier,
                    ilvl: e.ilvl,
                    weight: f64::from(weight),
                    weight_known: e.weight_known,
                    is_lord: e.desecrated_only,
                    is_desecrated: e.desecrated_only,
                    catalyst_mask: e.catalyst_mask,
                    replaces: replacing_idx,
                });
            }
        }
        return out;
    }

    let (mut tiers, _) = pdb.build_mod_pool(&parsed.slot_key, side, min_ilvl, ilvl, &held);
    let lord = match desecrated {
        Desecrated::Lord(lord) => Some(lord),
        Desecrated::None | Desecrated::AnyLord => None,
    };
    if !matches!(desecrated, Desecrated::None) {
        tiers.extend(pdb.desecrated_only_pool(&parsed.slot_key, side, lord, ilvl, &held));
    }
    let baseline = PoolModBaseline::build(parsed, model, overrides);
    let score = |t: PooledTier| {
        let tp = parse_tier_text_cached(&t.text);
        (!tp.midroll_text.is_empty()).then(|| ScoredPoolMod {
            side: side_static,
            est_value_div: score_cached_tier(
                parsed, &tp, t.tier, base_div, model, overrides, &baseline,
            ),
            text: tp.midroll_text.clone(),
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
    with_odds(pool, |mods| Draw::by_weight_refs(mods, draws))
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
    with_odds(pool, |mods| Draw::well_refs(mods, lord, WELL_CHOICES))
}

fn with_odds(
    pool: Vec<ScoredPoolMod>,
    draw: impl Fn(std::iter::Map<std::slice::Iter<'_, ScoredPoolMod>, fn(&ScoredPoolMod) -> DrawModRef<'_>>) -> Draw,
) -> PickOdds {
    fn to_ref(m: &ScoredPoolMod) -> DrawModRef<'_> {
        DrawModRef {
            groups: &m.family,
            weight: m.weight,
            weight_known: m.weight_known,
            desecrated_only: m.is_desecrated,
        }
    }
    let draw = draw(pool.iter().map(to_ref as fn(&ScoredPoolMod) -> DrawModRef<'_>));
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
        base_div,
        None,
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
        base_div,
        None,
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
        base_div,
        Some(&single_dist),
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
    evaluate_full_side_desecrate_move_ex(
        parsed,
        item_text,
        side,
        min_ilvl,
        removals,
        false,
        verb_label,
        pdb,
        model,
        overrides,
        root_unified_div,
    )
}

struct RemovalBranch {
    idx: usize,
    factor: f64,
    dist: Vec<(ScoredPoolMod, f64)>,
    single_dist: Option<Vec<(ScoredPoolMod, f64)>>,
}

/// Build exact `1/n`-weighted outcomes per disjoint removal branch (`removals.len() > 1`) so
/// every unfractured modifier on a full `3/3` side retains its exact `1/n` removal probability
/// mass in `CandidateMove.outcomes` (preventing pooled-bucket collapse from erasing a `1/3`
/// brick branch such as removing `35% Movement Speed` on Boots).
fn build_per_removal_outcomes(
    parsed: &ParsedItem,
    item_text: &str,
    branches: &[RemovalBranch],
    root_unified_div: f64,
    mark_fractured: bool,
    mark_desecrated: bool,
    verb_label: &str,
) -> Vec<CandidateOutcome> {
    if branches.is_empty() {
        return Vec::new();
    }
    let inv_n = 1.0 / (branches.len() as f64);
    let mut outcomes: Vec<CandidateOutcome> = Vec::with_capacity(branches.len() * 2);

    for branch in branches {
        let b_dist = &branch.dist;
        if b_dist.is_empty() {
            continue;
        }
        let base_div = value_without(root_unified_div, Some(branch.idx), branch.factor);
        let ref_div = root_unified_div.max(base_div);
        let (top_idxs, mid_idxs, miss_idxs) =
            partition_pool_buckets_idx(b_dist, ref_div, base_div, branch.single_dist.as_deref());

        let p_top: f64 = top_idxs.iter().map(|&i| b_dist[i].1).sum();
        let p_miss: f64 = miss_idxs.iter().map(|&i| b_dist[i].1).sum();

        let synth = |rep: &ScoredPoolMod| {
            remove_mod_and_add_with_side(
                item_text,
                parsed,
                rep.replaces,
                Some(&rep.text),
                Some(rep.side),
                false,
                mark_fractured,
                mark_desecrated || rep.is_desecrated,
            )
        };

        if !top_idxs.is_empty()
            && let Some(rep) = representative_bucket_entry_idx(b_dist, &top_idxs)
        {
            outcomes.push(CandidateOutcome {
                label: format!("{verb_label} {}", short_snippet(&rep.text)),
                prob: p_top * inv_n,
                is_hit: true,
                synthesized_text: Some(synth(rep)),
                extra_cost_div: 0.0,
                fixed_value_div: None,
                algebra: None,
            });
        }
        if !mid_idxs.is_empty() {
            for entry in stratify::stratify_mid_bucket_scaled(b_dist, &mid_idxs, inv_n) {
                outcomes.push(CandidateOutcome {
                    label: entry.label,
                    prob: entry.prob * inv_n,
                    is_hit: true,
                    synthesized_text: Some(synth(entry.rep)),
                    extra_cost_div: 0.0,
                    fixed_value_div: None,
                    algebra: None,
                });
            }
        }
        if !miss_idxs.is_empty()
            && let Some(rep) = representative_bucket_entry_idx(b_dist, &miss_idxs)
        {
            outcomes.push(CandidateOutcome {
                label: format!("Miss {}", short_snippet(&rep.text)),
                prob: p_miss * inv_n,
                is_hit: false,
                synthesized_text: Some(synth(rep)),
                extra_cost_div: 0.0,
                fixed_value_div: None,
                algebra: None,
            });
        }
    }
    outcomes
}

/// True iff pooled `summarize_pool_move` outcomes completely omitted at least one unfractured
/// removal modifier in `removals` (i.e., every synthesized outcome still retains that modifier's
/// verbatim text, erasing its true `1/n` removal probability mass).
fn pooled_outcomes_omit_any_removal(
    parsed: &ParsedItem,
    removals: &[(usize, f64)],
    outcomes: &[CandidateOutcome],
) -> bool {
    if removals.len() <= 1 || outcomes.is_empty() {
        return false;
    }
    removals.iter().any(|&(idx, _)| {
        let Some(m) = parsed.mods.get(idx) else {
            return false;
        };
        let clean = crate::craft_advisor::synth::strip_inline_roll_ranges(&m.text);
        let first_line = clean.lines().next().unwrap_or(&clean).trim();
        if first_line.is_empty() {
            return false;
        }
        outcomes.iter().all(|o| {
            o.synthesized_text
                .as_deref()
                .is_some_and(|txt| txt.contains(first_line))
        })
    })
}

/// Evaluate a full-side `Omen of Sinistral / Dextral Necromancy` + Bone move with optional
/// `Omen of Abyssal Echoes` (`use_echoes = true` applies exact `2x3` order-statistic dominance
/// per removal and passes the combined `1x3` distribution as `single_dist_for_quantiles` so
/// `2x3 >= 1x3` bucket monotonicity holds identically).
#[allow(clippy::too_many_arguments)]
pub fn evaluate_full_side_desecrate_move_ex(
    parsed: &ParsedItem,
    item_text: &str,
    side: &str,
    min_ilvl: u8,
    removals: &[(usize, f64)],
    use_echoes: bool,
    verb_label: &str,
    pdb: &Poe2Db,
    model: &LocalFactorModel,
    overrides: &ModelOverridesFile,
    root_unified_div: f64,
) -> Option<ExactPoolEval> {
    if removals.is_empty() {
        return None;
    }
    let mut single_dist: Vec<(ScoredPoolMod, f64)> = Vec::new();
    let mut dist: Vec<(ScoredPoolMod, f64)> = Vec::new();
    let mut per_removal_branches: Vec<RemovalBranch> = Vec::with_capacity(removals.len());
    let mut estimates: Vec<&'static Estimate> = Vec::new();
    let inv_n = 1.0 / (removals.len() as f64);
    for &(idx, factor) in removals {
        let base_div = value_without(root_unified_div, Some(idx), factor);
        let pool = build_scored_pool(
            parsed, side, min_ilvl, Desecrated::AnyLord, Some(idx), pdb, model, overrides, base_div,
        );
        let (odds, draw) = best_offered(pool, false);
        if use_echoes {
            let echo_odds = apply_abyssal_echoes_best_of_two(&odds);
            dist.extend(echo_odds.iter().map(|(m, p)| (m.clone(), p * inv_n)));
            single_dist.extend(odds.iter().map(|(m, p)| (m.clone(), p * inv_n)));
            if removals.len() > 1 {
                per_removal_branches.push(RemovalBranch {
                    idx,
                    factor,
                    dist: echo_odds,
                    single_dist: Some(odds),
                });
            }
        } else {
            dist.extend(odds.iter().map(|(m, p)| (m.clone(), p * inv_n)));
            if removals.len() > 1 {
                per_removal_branches.push(RemovalBranch {
                    idx,
                    factor,
                    dist: odds,
                    single_dist: None,
                });
            }
        }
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
    if use_echoes {
        single_dist.sort_by(|a, b| compare_scored_mods_desc(&a.0, &b.0));
    }
    let factor_of = |idx: Option<usize>| {
        removals.iter().find(|(i, _)| Some(*i) == idx).map_or(1.0, |(_, factor)| *factor)
    };
    let ref_div = removals
        .iter()
        .map(|&(idx, factor)| value_without(root_unified_div, Some(idx), factor))
        .fold(root_unified_div, f64::max);
    let min_base_div = removals
        .iter()
        .map(|&(idx, factor)| value_without(root_unified_div, Some(idx), factor))
        .fold(ref_div, f64::min);
    let pool_size =
        dist.iter().map(|(m, _)| (&m.family, &m.text, m.tier)).collect::<HashSet<_>>().len();
    let mut ev = summarize_pool_move(
        parsed,
        item_text,
        &dist,
        pool_size,
        estimates,
        factor_of,
        false,
        true,
        verb_label,
        ref_div,
        min_base_div,
        use_echoes.then_some(single_dist.as_slice()),
    )?;
    if removals.len() > 1 && pooled_outcomes_omit_any_removal(parsed, removals, &ev.outcomes) {
        let exact_outcomes = build_per_removal_outcomes(
            parsed,
            item_text,
            &per_removal_branches,
            root_unified_div,
            false,
            true,
            verb_label,
        );
        if !exact_outcomes.is_empty() {
            ev.outcomes = exact_outcomes;
        }
    } else {
        // Price the real synthesized replacement outcome on full-side Miss branches directly
        // instead of approximating with `RemoveModFactor` (which ignores the newly unveiled mod's
        // value and breaks Bellman symmetry between `Setup -> Desecrate` and `Desecrate -> Setup`).
        for out in &mut ev.outcomes {
            if out.synthesized_text.is_some() {
                out.algebra = None;
            }
        }
    }
    Some(ev)
}

/// Evaluate a full-side `Omen of Sinistral / Dextral Necromancy` + Abyssal Lord Omen (`amanamu` /
/// `kurgal` / `ulaman`) + `Preserved Jawbone` / `Preserved Collarbone` move on a `3/3` full side
/// with unfractured mod(s) (`removals`):
/// - When `removals.len() == 1` (e.g. 2/3 Fractured), delegates directly to [`evaluate_lord_pool_move`].
/// - When `removals.len() > 1`, averages exact `best_offered(pool, true)` over each uniform removal
///   while reusing the exact `poe2db` Lord pool (`Desecrated::Lord(lord_key)`).
#[allow(clippy::too_many_arguments)]
pub fn evaluate_full_side_lord_desecrate_move(
    parsed: &ParsedItem,
    item_text: &str,
    side: &str,
    lord_key: &str,
    lord_display: &str,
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
    if removals.len() == 1 {
        let (idx, factor) = removals[0];
        return evaluate_lord_pool_move(
            parsed,
            item_text,
            side,
            lord_key,
            lord_display,
            Some(idx),
            factor,
            pdb,
            model,
            overrides,
            root_unified_div,
        );
    }
    let mut dist: Vec<(ScoredPoolMod, f64)> = Vec::new();
    let mut per_removal_branches: Vec<RemovalBranch> = Vec::with_capacity(removals.len());
    let mut estimates: Vec<&'static Estimate> = Vec::new();
    let mut lord_pool_size = 0usize;
    let mut lord_option_texts: Vec<String> = Vec::new();
    let mut all_lord_options_shown = false;
    let mut normal_fill_slots = 0usize;
    let inv_n = 1.0 / (removals.len() as f64);

    for &(idx, factor) in removals {
        let base_div = value_without(root_unified_div, Some(idx), factor);
        let pool = build_scored_pool(
            parsed,
            side,
            0,
            Desecrated::Lord(lord_key),
            Some(idx),
            pdb,
            model,
            overrides,
            base_div,
        );
        let mut lord_entries: Vec<ScoredPoolMod> =
            pool.iter().filter(|e| e.is_lord).cloned().collect();
        if lord_entries.is_empty() {
            continue;
        }
        lord_entries.sort_by(compare_scored_mods_desc);
        let (odds, draw) = best_offered(pool, true);
        if lord_entries.len() > lord_pool_size {
            lord_pool_size = lord_entries.len();
            lord_option_texts = lord_entries.iter().map(|e| e.text.clone()).collect();
            all_lord_options_shown = draw.shows_all_desecrated_only();
            normal_fill_slots = draw.ordinary_choices();
        }
        dist.extend(odds.iter().map(|(m, p)| (m.clone(), p * inv_n)));
        per_removal_branches.push(RemovalBranch {
            idx,
            factor,
            dist: odds,
            single_dist: None,
        });
        for &e in draw.estimates() {
            if !estimates.contains(&e) {
                estimates.push(e);
            }
        }
    }
    if dist.is_empty() || lord_pool_size == 0 {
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
    let min_base_div = removals
        .iter()
        .map(|&(idx, factor)| value_without(root_unified_div, Some(idx), factor))
        .fold(ref_div, f64::min);
    let pool_size =
        dist.iter().map(|(m, _)| (&m.family, &m.text, m.tier)).collect::<HashSet<_>>().len();
    let mut ev = summarize_pool_move(
        parsed,
        item_text,
        &dist,
        pool_size,
        estimates,
        factor_of,
        false,
        true,
        verb_label,
        ref_div,
        min_base_div,
        None,
    )?;
    if per_removal_branches.len() > 1
        && pooled_outcomes_omit_any_removal(parsed, removals, &ev.outcomes)
    {
        let exact_outcomes = build_per_removal_outcomes(
            parsed,
            item_text,
            &per_removal_branches,
            root_unified_div,
            false,
            true,
            verb_label,
        );
        if !exact_outcomes.is_empty() {
            ev.outcomes = exact_outcomes;
        }
    }
    ev.lord_pool_size = lord_pool_size;
    ev.lord_option_texts = lord_option_texts;
    ev.all_lord_options_shown = all_lord_options_shown;
    ev.normal_fill_slots = normal_fill_slots;
    Some(ev)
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
    let baseline = PoolModBaseline::build(parsed, model, overrides);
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
            let tp = parse_tier_text_cached(&bm.text);
            if tp.midroll_text.is_empty() {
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
            let bm_side: &'static str = if bm.side.eq_ignore_ascii_case("suffix") {
                "suffix"
            } else {
                "prefix"
            };
            Some(ScoredPoolMod {
                side: bm_side,
                est_value_div: score_cached_tier(
                    parsed, &tp, 1, base_div, model, overrides, &baseline,
                ),
                text: tp.midroll_text.clone(),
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
        base_div,
        None,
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
    let (st, meta) = state_from_parsed(parsed);
    let (max_p, max_s) = st.max_ps_for(&meta);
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
    let min_base_div = removals
        .iter()
        .map(|&(idx, factor)| value_without(root_unified_div, Some(idx), factor))
        .fold(ref_div, f64::min);
    // A mod that can follow several removals is still one mod.
    let pool_size =
        dist.iter().map(|(m, _)| (&m.family, &m.text, m.tier)).collect::<HashSet<_>>().len();
    summarize_pool_move(
        parsed,
        item_text,
        &dist,
        pool_size,
        estimates,
        factor_of,
        false,
        false,
        verb_label,
        ref_div,
        min_base_div,
        None,
    )
}

/// Zero-clone index partition of exact draw odds (best-first) into value-consistent
/// `(Top, Mid, Miss)` index lists into `dist` without cloning `ScoredPoolMod` strings.
fn partition_pool_buckets_idx(
    dist: &[(ScoredPoolMod, f64)],
    ref_div: f64,
    base_div: f64,
    single_dist_for_quantiles: Option<&[(ScoredPoolMod, f64)]>,
) -> (Vec<usize>, Vec<usize>, Vec<usize>) {
    let hit_thresh = ref_div * 1.15;
    let mid_thresh = if base_div >= ref_div * 0.999 {
        ref_div * 1.02
    } else {
        ref_div * 0.98
    };

    let ref_dist = single_dist_for_quantiles.unwrap_or(dist);
    let max_v = ref_dist.first().map(|(e, _)| e.est_value_div).unwrap_or(0.0);
    let min_v = ref_dist.last().map(|(e, _)| e.est_value_div).unwrap_or(0.0);
    let unlearned_flat = max_v > 0.0 && ((max_v - min_v) / max_v) < 0.02;

    let mut top_idxs: Vec<usize> = Vec::new();
    let mut mid_idxs: Vec<usize> = Vec::new();
    let mut miss_idxs: Vec<usize> = Vec::new();

    if unlearned_flat {
        if let Some(single) = single_dist_for_quantiles {
            let mut single_acc = 0.0_f64;
            let mut bucket_of: HashMap<(&str, u8, Option<usize>), u8> =
                HashMap::with_capacity(single.len());
            for (m, p) in single {
                let b = if single_acc < 0.15 {
                    0
                } else if single_acc < 0.45 {
                    1
                } else {
                    2
                };
                bucket_of
                    .entry((m.text.as_str(), m.tier, m.replaces))
                    .or_insert(b);
                single_acc += *p;
            }
            for (idx, item) in dist.iter().enumerate() {
                let b = bucket_of
                    .get(&(item.0.text.as_str(), item.0.tier, item.0.replaces))
                    .copied()
                    .unwrap_or(2);
                match b {
                    0 => top_idxs.push(idx),
                    1 => mid_idxs.push(idx),
                    _ => miss_idxs.push(idx),
                }
            }
        } else {
            let mut acc = 0.0_f64;
            for (idx, item) in dist.iter().enumerate() {
                if acc < 0.15 {
                    top_idxs.push(idx);
                } else if acc < 0.45 {
                    mid_idxs.push(idx);
                } else {
                    miss_idxs.push(idx);
                }
                acc += item.1;
            }
        }
        if mid_idxs.is_empty() && miss_idxs.len() >= 2 {
            mid_idxs.push(miss_idxs.remove(0));
        }
    } else {
        for (idx, item) in dist.iter().enumerate() {
            let v = item.0.est_value_div;
            if v >= hit_thresh {
                top_idxs.push(idx);
            } else if v >= mid_thresh {
                mid_idxs.push(idx);
            } else {
                miss_idxs.push(idx);
            }
        }
        // Compute top-bucket split thresholds strictly from `ref_dist` (`single_dist` when Abyssal
        // Echoes is active) so `2x3` Echoes uses the exact same value cutoffs as `1x3` and
        // preserves `2x3 >= 1x3` bucket monotonicity while isolating true upper-tail jackpots
        // (e.g. ~5% `+1 Spell Skills` at 15d) from wide lower-top mods (e.g. ~18% `+1 Minion` at 1.5d).
        let ref_mid_empty = !ref_dist
            .iter()
            .any(|(e, _)| e.est_value_div >= mid_thresh && e.est_value_div < hit_thresh);
        let mut top_max = 0.0_f64;
        let mut top_min = f64::INFINITY;
        let mut ref_top_cnt = 0usize;
        for (e, _) in ref_dist {
            if e.est_value_div >= hit_thresh {
                top_max = top_max.max(e.est_value_div);
                top_min = top_min.min(e.est_value_div);
                ref_top_cnt += 1;
            }
        }
        let wide_top = ref_top_cnt >= 2
            && ((ref_mid_empty && top_max > top_min * 1.20) || top_max > top_min * 1.60);
        if wide_top && top_idxs.len() >= 2 {
            let split_v = (top_max * top_min).sqrt();
            let mut new_top = Vec::with_capacity(top_idxs.len());
            let mut demoted_mid = Vec::new();
            for idx in top_idxs {
                if dist[idx].0.est_value_div >= split_v {
                    new_top.push(idx);
                } else {
                    demoted_mid.push(idx);
                }
            }
            if !new_top.is_empty() && !demoted_mid.is_empty() {
                top_idxs = new_top;
                demoted_mid.extend(mid_idxs);
                mid_idxs = demoted_mid;

                // One additional refinement pass when `top_idxs` STILL spans > 2.20x so a rare
                // ~10x jackpot is cleanly isolated from 1.5x-3x top mods.
                let mut top2_max = 0.0_f64;
                let mut top2_min = f64::INFINITY;
                let mut ref_top2_cnt = 0usize;
                for (e, _) in ref_dist {
                    if e.est_value_div >= split_v {
                        top2_max = top2_max.max(e.est_value_div);
                        top2_min = top2_min.min(e.est_value_div);
                        ref_top2_cnt += 1;
                    }
                }
                if ref_top2_cnt >= 2 && top2_max > top2_min * 2.20 && top_idxs.len() >= 2 {
                    let split_v2 = (top2_max * top2_min).sqrt();
                    let mut new_top2 = Vec::with_capacity(top_idxs.len());
                    let mut demoted_mid2 = Vec::new();
                    for idx in top_idxs {
                        if dist[idx].0.est_value_div >= split_v2 {
                            new_top2.push(idx);
                        } else {
                            demoted_mid2.push(idx);
                        }
                    }
                    if !new_top2.is_empty() && !demoted_mid2.is_empty() {
                        top_idxs = new_top2;
                        demoted_mid2.extend(mid_idxs);
                        mid_idxs = demoted_mid2;
                    } else {
                        top_idxs = if !new_top2.is_empty() {
                            new_top2
                        } else {
                            demoted_mid2
                        };
                    }
                }
            } else {
                top_idxs = if !new_top.is_empty() { new_top } else { demoted_mid };
            }
        } else if top_idxs.is_empty() && mid_idxs.len() >= 2 {
            let mut mid_max = 0.0_f64;
            let mut mid_min = f64::INFINITY;
            for (e, _) in ref_dist {
                if e.est_value_div >= mid_thresh && e.est_value_div < hit_thresh {
                    mid_max = mid_max.max(e.est_value_div);
                    mid_min = mid_min.min(e.est_value_div);
                }
            }
            if mid_max > mid_min * 1.02 {
                let split_v = (mid_max * mid_min).sqrt();
                let mut new_mid = Vec::with_capacity(mid_idxs.len());
                for idx in mid_idxs {
                    if dist[idx].0.est_value_div >= split_v {
                        top_idxs.push(idx);
                    } else {
                        new_mid.push(idx);
                    }
                }
                mid_idxs = new_mid;
            } else {
                let split_at = (mid_idxs.len() / 3).max(1);
                top_idxs = mid_idxs.drain(..split_at).collect();
            }
        }

        if miss_idxs.is_empty() && mid_idxs.len() >= 2 {
            let mid_max = mid_idxs
                .iter()
                .map(|&i| dist[i].0.est_value_div)
                .fold(0.0_f64, f64::max);
            let mid_min = mid_idxs
                .iter()
                .map(|&i| dist[i].0.est_value_div)
                .fold(f64::INFINITY, f64::min);
            if mid_max > mid_min * 1.25 {
                let split_v = (mid_max * mid_min).sqrt();
                let mut new_mid = Vec::with_capacity(mid_idxs.len());
                let mut demoted_miss = Vec::new();
                for idx in mid_idxs {
                    if dist[idx].0.est_value_div >= split_v {
                        new_mid.push(idx);
                    } else {
                        demoted_miss.push(idx);
                    }
                }
                if !new_mid.is_empty() && !demoted_miss.is_empty() {
                    mid_idxs = new_mid;
                    miss_idxs = demoted_miss;
                } else {
                    mid_idxs = if !new_mid.is_empty() { new_mid } else { demoted_miss };
                }
            }
        } else if miss_idxs.is_empty() && mid_idxs.len() == 1 && top_idxs.len() >= 2 {
            let top_hi = top_idxs
                .iter()
                .map(|&i| dist[i].0.est_value_div)
                .fold(0.0_f64, f64::max);
            let top_lo = top_idxs
                .iter()
                .map(|&i| dist[i].0.est_value_div)
                .fold(f64::INFINITY, f64::min);
            if top_hi > top_lo * 1.25 {
                let split_v = (top_hi * top_lo).sqrt();
                let mut new_top = Vec::with_capacity(top_idxs.len());
                let mut demoted_mid = Vec::new();
                for idx in top_idxs {
                    if dist[idx].0.est_value_div >= split_v {
                        new_top.push(idx);
                    } else {
                        demoted_mid.push(idx);
                    }
                }
                if !new_top.is_empty() && !demoted_mid.is_empty() {
                    miss_idxs = mid_idxs;
                    mid_idxs = demoted_mid;
                    top_idxs = new_top;
                } else {
                    top_idxs = if !new_top.is_empty() { new_top } else { demoted_mid };
                }
            }
        }
    }

    (top_idxs, mid_idxs, miss_idxs)
}

/// Side-targeting mode for `Omen of Greater Exaltation` (adds 2 modifiers with one Exalted Orb).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TwoModSideMode {
    /// Both modifiers land on Prefix (`p_open >= 2 && s_open == 0`, or with `Sinistral Exaltation`).
    TwoPrefix,
    /// Both modifiers land on Suffix (`s_open >= 2 && p_open == 0`, or with `Dextral Exaltation`).
    TwoSuffix,
    /// Deterministic 1 Prefix + 1 Suffix (`p_open == 1 && s_open == 1`, 0 side omen).
    OnePrefixOneSuffix,
    /// Mixed open slots without side omen (`p_open >= 1 && s_open >= 1 && p_open + s_open >= 3`).
    Mixed { p_open: u8, s_open: u8 },
}

fn pool_family_key(m: &ScoredPoolMod) -> String {
    if !m.family.is_empty() {
        m.family.to_ascii_lowercase()
    } else {
        m.text.to_ascii_lowercase()
    }
}

/// Pick two representative modifiers `(mod_a, mod_b)` from `(dist_a[idxs_a], dist_b[idxs_b])`
/// whose families are strictly distinct (falling back across `dist_b` if `idxs_b` only shares
/// `mod_a`'s family) with zero `ScoredPoolMod` clones.
fn distinct_bucket_pair_idx(
    dist_a: &[(ScoredPoolMod, f64)],
    idxs_a: &[usize],
    dist_b: &[(ScoredPoolMod, f64)],
    idxs_b: &[usize],
) -> Option<(String, String)> {
    let rep_a = representative_bucket_entry_idx(dist_a, idxs_a)?;
    let key_a = pool_family_key(rep_a);
    if let Some(rep_b) =
        representative_bucket_entry_filtered(dist_b, Some(idxs_b), |m| pool_family_key(m) != key_a)
    {
        return Some((rep_a.text.clone(), rep_b.text.clone()));
    }
    let rep_b = representative_bucket_entry_filtered(dist_b, None, |m| pool_family_key(m) != key_a)?;
    Some((rep_a.text.clone(), rep_b.text.clone()))
}

struct SameSideTwoModEval {
    pool_size: usize,
    expected_rem_w: f64,
    local_ev_div: f64,
    family_odds: Vec<(String, ModOddsEntry)>,
    both_top: (f64, Option<(String, String)>),
    top_mid: (f64, Option<(String, String)>),
    top_miss: (f64, Option<(String, String)>),
    mid_only: (f64, Option<(String, String)>),
    miss_both: (f64, Option<(String, String)>),
    estimates: Vec<&'static Estimate>,
}

fn eval_same_side_two_mod(
    pool: Vec<ScoredPoolMod>,
    base_div: f64,
) -> Option<SameSideTwoModEval> {
    let pool_size = pool.len();
    if pool_size < 2 {
        return None;
    }
    let (dist, draw) = best_drawn(pool, 1);
    if dist.is_empty() {
        return None;
    }
    let (top_idxs, mid_idxs, miss_idxs) = partition_pool_buckets_idx(&dist, base_div, base_div, None);

    struct FamAgg {
        key: String,
        w: f64,
        wb: [f64; 3],
        wm: f64,
        best_text: String,
        best_val: f64,
        is_lord: bool,
    }

    let mut fam_map: HashMap<String, usize> = HashMap::new();
    let mut fams: Vec<FamAgg> = Vec::new();
    let mut add_slice = |idxs: &[usize], bucket: usize| {
        for &di in idxs {
            let m = &dist[di].0;
            let w = m.weight.max(0.0);
            if w <= 0.0 {
                continue;
            }
            let key = pool_family_key(m);
            let mult = (m.est_value_div / base_div).clamp(0.15, 40.0);
            if let Some(&idx) = fam_map.get(&key) {
                let agg = &mut fams[idx];
                agg.w += w;
                agg.wb[bucket] += w;
                agg.wm += w * mult;
                if m.est_value_div > agg.best_val {
                    agg.best_val = m.est_value_div;
                    agg.best_text = m.text.clone();
                }
            } else {
                let idx = fams.len();
                fam_map.insert(key.clone(), idx);
                let mut wb = [0.0_f64; 3];
                wb[bucket] = w;
                fams.push(FamAgg {
                    key,
                    w,
                    wb,
                    wm: w * mult,
                    best_text: m.text.clone(),
                    best_val: m.est_value_div,
                    is_lord: m.is_lord,
                });
            }
        }
    };
    add_slice(&top_idxs, 0);
    add_slice(&mid_idxs, 1);
    add_slice(&miss_idxs, 2);

    if fams.len() < 2 {
        return None;
    }
    let total_w: f64 = fams.iter().map(|f| f.w).sum();
    if total_w <= 1e-12 {
        return None;
    }
    let mut wb_total = [0.0_f64; 3];
    let mut s_wm = 0.0_f64;
    let mut s_ratio = 0.0_f64;
    let mut expected_rem_w = 0.0_f64;
    for f in &fams {
        for b in 0..3 {
            wb_total[b] += f.wb[b];
        }
        s_wm += f.wm;
        let rem = (total_w - f.w).max(0.0);
        expected_rem_w += (f.w / total_w) * rem;
        if rem > 1e-12 {
            s_ratio += f.w / rem;
        }
    }

    let mut pb = [[0.0_f64; 3]; 3];
    let mut exp_mult_prod = 0.0_f64;
    let mut family_odds: Vec<(String, ModOddsEntry)> = Vec::with_capacity(fams.len());
    for f in &fams {
        let rem = total_w - f.w;
        if rem <= 1e-12 {
            continue;
        }
        let p1 = f.w / total_w;
        let m1 = f.wm / f.w;
        let cond_m2 = (s_wm - f.wm) / rem;
        exp_mult_prod += p1 * (m1 * cond_m2).clamp(0.15, 60.0);
        for b1 in 0..3 {
            if f.wb[b1] <= 0.0 {
                continue;
            }
            let p_b1 = f.wb[b1] / total_w;
            for b2 in 0..3 {
                let rem_b2 = (wb_total[b2] - f.wb[b2]).max(0.0);
                pb[b1][b2] += p_b1 * (rem_b2 / rem);
            }
        }
        let p_hit_two = (p1 * (1.0 + (s_ratio - f.w / rem).max(0.0))).clamp(0.0, 1.0);
        family_odds.push((
            f.key.clone(),
            ModOddsEntry {
                mod_text: f.best_text.clone(),
                prob: p_hit_two,
                est_value_div: f.best_val,
                is_lord: f.is_lord,
            },
        ));
    }

    let p_both_top = pb[0][0];
    let p_top_mid = pb[0][1] + pb[1][0];
    let p_top_miss = pb[0][2] + pb[2][0];
    let p_mid_both = pb[1][1];
    let p_mid_miss = pb[1][2] + pb[2][1];
    let p_mid_only = p_mid_both + p_mid_miss;
    let p_miss_both = pb[2][2];

    let rep_both_top = distinct_bucket_pair_idx(&dist, &top_idxs, &dist, &top_idxs);
    let rep_top_mid = distinct_bucket_pair_idx(&dist, &top_idxs, &dist, &mid_idxs);
    let rep_top_miss = distinct_bucket_pair_idx(&dist, &top_idxs, &dist, &miss_idxs);
    let rep_mid_only = if p_mid_both >= p_mid_miss {
        distinct_bucket_pair_idx(&dist, &mid_idxs, &dist, &mid_idxs)
            .or_else(|| distinct_bucket_pair_idx(&dist, &mid_idxs, &dist, &miss_idxs))
    } else {
        distinct_bucket_pair_idx(&dist, &mid_idxs, &dist, &miss_idxs)
            .or_else(|| distinct_bucket_pair_idx(&dist, &mid_idxs, &dist, &mid_idxs))
    };
    let rep_miss_both = distinct_bucket_pair_idx(&dist, &miss_idxs, &dist, &miss_idxs);

    Some(SameSideTwoModEval {
        pool_size,
        expected_rem_w,
        local_ev_div: base_div * exp_mult_prod.max(0.15),
        family_odds,
        both_top: (p_both_top, rep_both_top),
        top_mid: (p_top_mid, rep_top_mid),
        top_miss: (p_top_miss, rep_top_miss),
        mid_only: (p_mid_only, rep_mid_only),
        miss_both: (p_miss_both, rep_miss_both),
        estimates: draw.estimates().to_vec(),
    })
}

struct SingleSideSummary {
    pool_size: usize,
    total_w: f64,
    exp_mult: f64,
    p_top: f64,
    p_mid: f64,
    p_miss: f64,
    top_idxs: Vec<usize>,
    mid_idxs: Vec<usize>,
    miss_idxs: Vec<usize>,
    dist: Vec<(ScoredPoolMod, f64)>,
    family_odds: Vec<(String, ModOddsEntry)>,
    estimates: Vec<&'static Estimate>,
}

fn summarize_single_side_for_pair(
    pool: Vec<ScoredPoolMod>,
    base_div: f64,
) -> Option<SingleSideSummary> {
    let pool_size = pool.len();
    if pool_size == 0 {
        return None;
    }
    let total_w: f64 = pool.iter().map(|m| m.weight.max(0.0)).sum();
    if total_w <= 1e-12 {
        return None;
    }
    let (dist, draw) = best_drawn(pool, 1);
    if dist.is_empty() {
        return None;
    }
    let exp_mult: f64 = dist
        .iter()
        .map(|(m, p)| (m.est_value_div / base_div).clamp(0.15, 40.0) * p)
        .sum();
    let (top_idxs, mid_idxs, miss_idxs) = partition_pool_buckets_idx(&dist, base_div, base_div, None);
    let p_top: f64 = top_idxs.iter().map(|&i| dist[i].1).sum();
    let p_mid: f64 = mid_idxs.iter().map(|&i| dist[i].1).sum();
    let p_miss: f64 = miss_idxs.iter().map(|&i| dist[i].1).sum();
    let mut by_fam: HashMap<String, ModOddsEntry> = HashMap::new();
    for (m, p) in &dist {
        let key = pool_family_key(m);
        by_fam
            .entry(key)
            .and_modify(|acc| {
                acc.prob += *p;
                if m.est_value_div > acc.est_value_div {
                    acc.mod_text = m.text.clone();
                    acc.est_value_div = m.est_value_div;
                }
            })
            .or_insert_with(|| ModOddsEntry {
                mod_text: m.text.clone(),
                prob: *p,
                est_value_div: m.est_value_div,
                is_lord: m.is_lord,
            });
    }
    Some(SingleSideSummary {
        pool_size,
        total_w,
        exp_mult: exp_mult.max(0.15),
        p_top,
        p_mid,
        p_miss,
        top_idxs,
        mid_idxs,
        miss_idxs,
        dist,
        family_odds: by_fam.into_iter().collect(),
        estimates: draw.estimates().to_vec(),
    })
}

fn push_weighted_family_odds(
    acc: &mut HashMap<String, ModOddsEntry>,
    entries: &[(String, ModOddsEntry)],
    branch_w: f64,
) {
    if branch_w <= 1e-9 {
        return;
    }
    for (key, entry) in entries {
        acc.entry(key.clone())
            .and_modify(|cur| {
                cur.prob += entry.prob * branch_w;
                if entry.est_value_div > cur.est_value_div {
                    cur.mod_text = entry.mod_text.clone();
                    cur.est_value_div = entry.est_value_div;
                }
            })
            .or_insert_with(|| ModOddsEntry {
                mod_text: entry.mod_text.clone(),
                prob: entry.prob * branch_w,
                est_value_div: entry.est_value_div,
                is_lord: entry.is_lord,
            });
    }
}

fn finalize_family_odds(by_key: HashMap<String, ModOddsEntry>, limit: usize) -> Vec<ModOddsEntry> {
    let mut list: Vec<ModOddsEntry> = by_key.into_values().collect();
    list.sort_by(|a, b| {
        b.est_value_div
            .total_cmp(&a.est_value_div)
            .then_with(|| b.prob.total_cmp(&a.prob))
            .then_with(|| a.mod_text.cmp(&b.mod_text))
    });
    for e in &mut list {
        e.prob = round_4dp(e.prob.clamp(0.0, 1.0));
        e.est_value_div = round_4dp(e.est_value_div);
    }
    list.truncate(limit);
    list
}

/// Evaluate a single random draw across all open sides (`allow_prefix`, `allow_suffix`) at
/// `min_ilvl` (e.g. plain `Greater/Perfect Regal Orb` on a Magic item, or `Transmute`/`Augment`
/// on a Normal/0-mod Magic base), weighting sides by their eligible `poe2db` pool weight and
/// labeling `SIDE_BY_WEIGHT` whenever both sides are open.
///
/// When both sides are open and non-empty, summarizes Prefix and Suffix pools separately (scaled
/// by exact `w_p / (w_p + w_s)` and `w_s / (w_p + w_s)`) so Prefix hits (`(P+1, S)`) and Suffix
/// hits (`(P, S+1)`) always preserve their distinct crafting states and Policy Iteration follow-ups
/// without bucket-representative lottery flips between orb grades.
#[allow(clippy::too_many_arguments)]
pub fn evaluate_combined_single_draw(
    parsed: &ParsedItem,
    item_text: &str,
    allow_prefix: bool,
    allow_suffix: bool,
    min_ilvl: u8,
    verb_label: &str,
    pdb: &Poe2Db,
    model: &LocalFactorModel,
    overrides: &ModelOverridesFile,
    root_unified_div: f64,
) -> Option<ExactPoolEval> {
    let base_div = root_unified_div.max(0.01);
    let pool_p = if allow_prefix {
        build_scored_pool(
            parsed,
            "prefix",
            min_ilvl,
            Desecrated::None,
            None,
            pdb,
            model,
            overrides,
            base_div,
        )
    } else {
        Vec::new()
    };
    let pool_s = if allow_suffix {
        build_scored_pool(
            parsed,
            "suffix",
            min_ilvl,
            Desecrated::None,
            None,
            pdb,
            model,
            overrides,
            base_div,
        )
    } else {
        Vec::new()
    };
    if pool_p.is_empty() && pool_s.is_empty() {
        return None;
    }
    if pool_p.is_empty() || pool_s.is_empty() {
        let pool = if !pool_p.is_empty() { pool_p } else { pool_s };
        let pool_size = pool.len();
        let (dist, draw) = best_drawn(pool, 1);
        return summarize_pool_move(
            parsed,
            item_text,
            &dist,
            pool_size,
            draw.estimates().to_vec(),
            |_| 1.0,
            false,
            false,
            verb_label,
            base_div,
            base_div,
            None,
        );
    }

    let w_p: f64 = pool_p.iter().map(|m| m.weight.max(0.0)).sum();
    let w_s: f64 = pool_s.iter().map(|m| m.weight.max(0.0)).sum();
    let w_tot = w_p + w_s;
    if w_tot <= 1e-12 {
        return None;
    }
    let p_p = w_p / w_tot;
    let p_s = w_s / w_tot;

    let size_p = pool_p.len();
    let size_s = pool_s.len();
    let (dist_p, draw_p) = best_drawn(pool_p, 1);
    let (dist_s, draw_s) = best_drawn(pool_s, 1);

    let ev_p = summarize_pool_move(
        parsed,
        item_text,
        &dist_p,
        size_p,
        draw_p.estimates().to_vec(),
        |_| 1.0,
        false,
        false,
        verb_label,
        base_div,
        base_div,
        None,
    )?;
    let ev_s = summarize_pool_move(
        parsed,
        item_text,
        &dist_s,
        size_s,
        draw_s.estimates().to_vec(),
        |_| 1.0,
        false,
        false,
        verb_label,
        base_div,
        base_div,
        None,
    )?;

    let mut estimates: Vec<&'static Estimate> = Vec::new();
    for &e in ev_p
        .estimates
        .iter()
        .chain(ev_s.estimates.iter())
        .chain(std::iter::once(&&SIDE_BY_WEIGHT))
    {
        if !estimates.contains(&e) {
            estimates.push(e);
        }
    }

    let mut outcomes = Vec::with_capacity(ev_p.outcomes.len() + ev_s.outcomes.len());
    for mut o in ev_p.outcomes {
        o.prob *= p_p;
        if o.prob > 1e-6 {
            outcomes.push(o);
        }
    }
    for mut o in ev_s.outcomes {
        o.prob *= p_s;
        if o.prob > 1e-6 {
            outcomes.push(o);
        }
    }
    if outcomes.is_empty() {
        return None;
    }

    let mut combined_dist: Vec<(ScoredPoolMod, f64)> =
        Vec::with_capacity(dist_p.len() + dist_s.len());
    combined_dist.extend(dist_p.into_iter().map(|(m, p)| (m, p * p_p)));
    combined_dist.extend(dist_s.into_iter().map(|(m, p)| (m, p * p_s)));
    combined_dist.sort_by(|a, b| compare_scored_mods_desc(&a.0, &b.0));

    let local_ev_div = round_4dp(p_p * ev_p.local_ev_div + p_s * ev_s.local_ev_div);
    let top_mod_odds = summarize_top_mod_odds(&combined_dist, 6);

    Some(ExactPoolEval {
        pool_size: size_p + size_s,
        local_ev_div,
        top_mod_odds,
        outcomes,
        estimates,
        ..ExactPoolEval::default()
    })
}

/// Combine already-computed Prefix and Suffix plain Well of Souls evaluations (`ev_p`, `ev_s`)
/// into a bare 0-omen Abyssal Bone move (`Preserved Rib` / `Collarbone` / `Jawbone` / `Cranium`)
/// with exact 50/50 side split (`BONE_PREFIX_CHANCE`) and `&BONE_SIDE` estimate — zero redundant
/// pool builds or Well combinatorics (`<0.01ms`).
pub fn combine_both_sides_well_eval(
    ev_p: &ExactPoolEval,
    ev_s: &ExactPoolEval,
) -> Option<ExactPoolEval> {
    let p_p = BONE_PREFIX_CHANCE;
    let p_s = 1.0 - BONE_PREFIX_CHANCE;

    let mut estimates: Vec<&'static Estimate> = Vec::new();
    for &e in ev_p
        .estimates
        .iter()
        .chain(ev_s.estimates.iter())
        .chain(std::iter::once(&&BONE_SIDE))
    {
        if !estimates.contains(&e) {
            estimates.push(e);
        }
    }

    let mut outcomes = Vec::with_capacity(ev_p.outcomes.len() + ev_s.outcomes.len());
    for o in &ev_p.outcomes {
        let mut o2 = o.clone();
        o2.prob *= p_p;
        if o2.prob > 1e-6 {
            outcomes.push(o2);
        }
    }
    for o in &ev_s.outcomes {
        let mut o2 = o.clone();
        o2.prob *= p_s;
        if o2.prob > 1e-6 {
            outcomes.push(o2);
        }
    }
    if outcomes.is_empty() {
        return None;
    }

    let mut top_mod_odds: Vec<ModOddsEntry> =
        Vec::with_capacity(ev_p.top_mod_odds.len() + ev_s.top_mod_odds.len());
    for e in &ev_p.top_mod_odds {
        let mut e2 = e.clone();
        e2.prob = round_4dp((e2.prob * p_p).clamp(0.0, 1.0));
        if e2.prob > 0.0 {
            top_mod_odds.push(e2);
        }
    }
    for e in &ev_s.top_mod_odds {
        let mut e2 = e.clone();
        e2.prob = round_4dp((e2.prob * p_s).clamp(0.0, 1.0));
        if e2.prob > 0.0 {
            top_mod_odds.push(e2);
        }
    }
    top_mod_odds.sort_by(|a, b| {
        b.est_value_div
            .total_cmp(&a.est_value_div)
            .then_with(|| b.prob.total_cmp(&a.prob))
            .then_with(|| a.mod_text.cmp(&b.mod_text))
    });
    top_mod_odds.truncate(6);

    Some(ExactPoolEval {
        pool_size: ev_p.pool_size + ev_s.pool_size,
        local_ev_div: round_4dp(p_p * ev_p.local_ev_div + p_s * ev_s.local_ev_div),
        top_mod_odds,
        outcomes,
        estimates,
        ..ExactPoolEval::default()
    })
}

struct AlchemySideSummary {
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

fn summarize_alchemy_side(
    pool: Vec<ScoredPoolMod>,
    add_count: u8,
    base_div: f64,
) -> Option<AlchemySideSummary> {
    if add_count == 0 {
        return Some(AlchemySideSummary {
            pool_size: 0,
            exp_mult: 1.0,
            p_top: 0.0,
            p_mid: 0.0,
            p_miss: 1.0,
            rep_top: Vec::new(),
            rep_mid: Vec::new(),
            rep_miss: Vec::new(),
            family_odds: Vec::new(),
            estimates: Vec::new(),
        });
    }
    let sp = summarize_single_side_for_pair(pool.clone(), base_div)?;
    let single_summary = |sp: SingleSideSummary| -> AlchemySideSummary {
        let pick_one = |idxs: &[usize]| -> Vec<String> {
            representative_bucket_entry_idx(&sp.dist, idxs)
                .or_else(|| representative_bucket_entry(&sp.dist))
                .map(|m| vec![m.text.clone()])
                .unwrap_or_default()
        };
        let rep_mid = stratify::pick_tail_median_lower_rep(&sp.dist, &sp.mid_idxs)
            .or_else(|| representative_bucket_entry(&sp.dist))
            .map(|m| vec![m.text.clone()])
            .unwrap_or_default();
        AlchemySideSummary {
            pool_size: sp.pool_size,
            exp_mult: sp.exp_mult,
            p_top: sp.p_top,
            p_mid: sp.p_mid,
            p_miss: sp.p_miss,
            rep_top: pick_one(&sp.top_idxs),
            rep_mid,
            rep_miss: pick_one(&sp.miss_idxs),
            family_odds: sp.family_odds,
            estimates: sp.estimates,
        }
    };
    if add_count == 1 {
        return Some(single_summary(sp));
    }

    let Some(e2) = eval_same_side_two_mod(pool, base_div) else {
        return Some(single_summary(sp));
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
    let mid_pair = stratify::pick_conservative_mid_pair_idx(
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
        return Some(AlchemySideSummary {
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
        });
    }

    // 3 mods on one side (e.g. `Omen of Sinistral / Dextral Alchemy`): combine exact 2-mod draw
    // with 3rd distinct-family draw for 3 compact outcomes.
    let p3_top = (1.0 - (1.0 - p2_top) * (1.0 - sp.p_top)).clamp(0.0, 1.0);
    let p3_miss = (p2_miss * sp.p_miss).clamp(0.0, 1.0);
    let p3_mid = (1.0 - p3_top - p3_miss).max(0.0);
    let exp_mult = ((e2.local_ev_div / base_div) * sp.exp_mult).clamp(0.15, 60.0);
    Some(AlchemySideSummary {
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
    })
}

/// Evaluate Patch 0.5/1.0 `Orb of Alchemy` (and optional `Omen of Sinistral / Dextral Alchemy`)
/// on a Normal or Magic item: strips all unfractured modifiers, upgrades to `Rarity: Rare` with
/// 4 modifiers (`2P + 2S` plain, or max Prefixes/Suffixes with Alchemy Omen), and collapses to
/// 3 compact outcomes (`Top`, `Mid`, `Miss`) synthesized via [`strip_unfractured_mods_and_add`].
#[allow(clippy::too_many_arguments)]
pub fn evaluate_alchemy_move(
    parsed: &ParsedItem,
    item_text: &str,
    omen_side: Option<&str>,
    verb_label: &str,
    pdb: &Poe2Db,
    model: &LocalFactorModel,
    overrides: &ModelOverridesFile,
    root_unified_div: f64,
) -> Option<ExactPoolEval> {
    let base_div = root_unified_div.max(0.01);
    let mut stripped = parsed.clone();
    stripped.mods.retain(|m| m.fractured);
    stripped.rarity = "Rare".to_string();

    let (max_p, max_s) = stripped.max_prefix_suffix_caps();
    let frac_p = stripped.mods.iter().filter(|m| m.side == "prefix").count() as u8;
    let frac_s = stripped.mods.iter().filter(|m| m.side == "suffix").count() as u8;
    let open_p = max_p.saturating_sub(frac_p);
    let open_s = max_s.saturating_sub(frac_s);

    let (add_p, add_s) = match omen_side {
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
    };
    if add_p == 0 && add_s == 0 {
        return None;
    }

    let pool_p = if add_p > 0 {
        build_scored_pool(
            &stripped,
            "prefix",
            0,
            Desecrated::None,
            None,
            pdb,
            model,
            overrides,
            base_div,
        )
    } else {
        Vec::new()
    };
    let pool_s = if add_s > 0 {
        build_scored_pool(
            &stripped,
            "suffix",
            0,
            Desecrated::None,
            None,
            pdb,
            model,
            overrides,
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
    if omen_side.is_none() {
        push_est(&SIDE_BY_WEIGHT);
    }
    for &e in sp.estimates.iter().chain(ss.estimates.iter()) {
        push_est(e);
    }

    let p_top = (1.0 - (1.0 - sp.p_top) * (1.0 - ss.p_top)).clamp(0.0, 1.0);
    let p_miss = (sp.p_miss * ss.p_miss).clamp(0.0, 1.0);
    let p_mid = (1.0 - p_top - p_miss).max(0.0);

    let combine = |p_mods: &[String], s_mods: &[String]| -> Vec<(String, &'static str)> {
        let mut all = Vec::with_capacity(p_mods.len() + s_mods.len());
        all.extend(p_mods.iter().cloned().map(|m| (m, "prefix")));
        all.extend(s_mods.iter().cloned().map(|m| (m, "suffix")));
        all
    };
    let make_label = |prefix: &str, mods: &[(String, &'static str)]| -> String {
        let shown: Vec<String> = mods.iter().take(2).map(|(m, _)| short_snippet(m)).collect();
        if mods.len() > 2 {
            format!("{prefix} ({} +{} more)", shown.join(" + "), mods.len() - 2)
        } else if !shown.is_empty() {
            format!("{prefix} ({})", shown.join(" + "))
        } else {
            prefix.to_string()
        }
    };
    let synth_rare = |mods: &[(String, &'static str)]| -> String {
        let refs: Vec<(&str, Option<&str>)> =
            mods.iter().map(|(m, s)| (m.as_str(), Some(*s))).collect();
        strip_unfractured_mods_and_add_with_sides(item_text, parsed, &refs, "Rare")
    };

    // Representative Top combo: if prefix Top dominates, pair P_top with S_mid/miss (or S_top if both likely).
    let top_mods = if sp.p_top > 0.0 && ss.p_top > 0.0 {
        if sp.p_top * ss.p_top >= (sp.p_top * (1.0 - ss.p_top)).max((1.0 - sp.p_top) * ss.p_top) {
            combine(&sp.rep_top, &ss.rep_top)
        } else if sp.p_top >= ss.p_top {
            let s_other = if ss.p_mid >= ss.p_miss { &ss.rep_mid } else { &ss.rep_miss };
            combine(&sp.rep_top, s_other)
        } else {
            let p_other = if sp.p_mid >= sp.p_miss { &sp.rep_mid } else { &sp.rep_miss };
            combine(p_other, &ss.rep_top)
        }
    } else if sp.p_top > 0.0 {
        let s_other = if ss.p_mid >= ss.p_miss { &ss.rep_mid } else { &ss.rep_miss };
        combine(&sp.rep_top, s_other)
    } else {
        let p_other = if sp.p_mid >= sp.p_miss { &sp.rep_mid } else { &sp.rep_miss };
        combine(p_other, &ss.rep_top)
    };
    let mid_mods = if sp.p_mid * ss.p_mid >= (sp.p_mid * ss.p_miss).max(sp.p_miss * ss.p_mid) {
        combine(&sp.rep_mid, &ss.rep_mid)
    } else if sp.p_mid * ss.p_miss >= sp.p_miss * ss.p_mid {
        combine(&sp.rep_mid, &ss.rep_miss)
    } else {
        combine(&sp.rep_miss, &ss.rep_mid)
    };
    let miss_mods = combine(&sp.rep_miss, &ss.rep_miss);

    let mut outcomes: Vec<CandidateOutcome> = Vec::with_capacity(3);
    if p_top > 1e-4 && !top_mods.is_empty() {
        outcomes.push(CandidateOutcome {
            label: make_label(verb_label, &top_mods),
            prob: p_top,
            is_hit: true,
            synthesized_text: Some(synth_rare(&top_mods)),
            extra_cost_div: 0.0,
            fixed_value_div: None,
            algebra: None,
        });
    }
    if p_mid > 1e-4 && !mid_mods.is_empty() {
        outcomes.push(CandidateOutcome {
            label: make_label("Mid", &mid_mods),
            prob: p_mid,
            is_hit: false,
            synthesized_text: Some(synth_rare(&mid_mods)),
            extra_cost_div: 0.0,
            fixed_value_div: None,
            algebra: None,
        });
    }
    if p_miss > 1e-4 && !miss_mods.is_empty() {
        outcomes.push(CandidateOutcome {
            label: make_label("Miss", &miss_mods),
            prob: p_miss,
            is_hit: false,
            synthesized_text: Some(synth_rare(&miss_mods)),
            extra_cost_div: 0.0,
            fixed_value_div: None,
            algebra: None,
        });
    }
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

/// Evaluate `Omen of Greater Exaltation` + `Greater/Perfect Exalted Orb` (optionally stacked with
/// `Omen of Catalysing Exaltation`) using exact without-replacement family probabilities and
/// deterministic 5-bucket `Top/Mid/Miss` product math (zero EV inflation).
#[allow(clippy::too_many_arguments)]
pub fn evaluate_greater_exaltation_move(
    parsed: &ParsedItem,
    item_text: &str,
    side_mode: TwoModSideMode,
    min_ilvl: u8,
    catalyst: Option<(u16, u8)>,
    verb_label: &str,
    pdb: &Poe2Db,
    model: &LocalFactorModel,
    overrides: &ModelOverridesFile,
    root_unified_div: f64,
) -> Option<ExactPoolEval> {
    let base_div = root_unified_div.max(0.01);
    let build_side = |side: &str| -> (Vec<ScoredPoolMod>, usize) {
        let mut pool = build_scored_pool(
            parsed,
            side,
            min_ilvl,
            Desecrated::None,
            None,
            pdb,
            model,
            overrides,
            base_div,
        );
        let mut matched = 0usize;
        if let Some((tag_bit, quality)) = catalyst {
            let boost = catalyst_weight_multiplier(quality);
            for m in &mut pool {
                if (m.catalyst_mask & tag_bit) != 0 {
                    m.weight *= boost;
                    matched += 1;
                }
            }
        }
        (pool, matched)
    };

    let mut estimates: Vec<&'static Estimate> = Vec::new();
    let mut push_est = |e: &'static Estimate| {
        if !estimates.contains(&e) {
            estimates.push(e);
        }
    };
    if catalyst.is_some() {
        push_est(&CATALYST_WEIGHT);
    }

    let make_outcome = |label: String,
                        prob: f64,
                        is_hit: bool,
                        pair: &(String, String),
                        side_a: Option<&str>,
                        side_b: Option<&str>,
                        algebraic_miss: bool| {
        CandidateOutcome {
            label,
            prob,
            is_hit,
            synthesized_text: Some(add_two_mods_with_sides(
                item_text, parsed, &pair.0, side_a, &pair.1, side_b,
            )),
            extra_cost_div: 0.0,
            fixed_value_div: None,
            algebra: algebraic_miss.then_some(OutcomeAlgebra::RemoveModFactor {
                removed_factor: 1.0,
            }),
        }
    };

    match side_mode {
        TwoModSideMode::TwoPrefix | TwoModSideMode::TwoSuffix => {
            let side = if side_mode == TwoModSideMode::TwoPrefix { "prefix" } else { "suffix" };
            let (pool, matched) = build_side(side);
            if catalyst.is_some() && matched == 0 {
                return None;
            }
            let ev = eval_same_side_two_mod(pool, base_div)?;
            for &e in &ev.estimates {
                push_est(e);
            }
            let mut odds_map: HashMap<String, ModOddsEntry> = HashMap::new();
            push_weighted_family_odds(&mut odds_map, &ev.family_odds, 1.0);
            let top_mod_odds = finalize_family_odds(odds_map, 6);

            let mut outcomes: Vec<CandidateOutcome> = Vec::with_capacity(5);
            if ev.both_top.0 > 1e-4
                && let Some(ref pair) = ev.both_top.1
            {
                outcomes.push(make_outcome(
                    format!("Both hit ({} + {})", short_snippet(&pair.0), short_snippet(&pair.1)),
                    ev.both_top.0,
                    true,
                    pair,
                    Some(side),
                    Some(side),
                    false,
                ));
            }
            if ev.top_mid.0 > 1e-4
                && let Some(ref pair) = ev.top_mid.1
            {
                outcomes.push(make_outcome(
                    format!("{verb_label} ({} + {})", short_snippet(&pair.0), short_snippet(&pair.1)),
                    ev.top_mid.0,
                    true,
                    pair,
                    Some(side),
                    Some(side),
                    false,
                ));
            }
            if ev.top_miss.0 > 1e-4
                && let Some(ref pair) = ev.top_miss.1
            {
                outcomes.push(make_outcome(
                    format!("1 of 2 hit ({} + {})", short_snippet(&pair.0), short_snippet(&pair.1)),
                    ev.top_miss.0,
                    true,
                    pair,
                    Some(side),
                    Some(side),
                    false,
                ));
            }
            if ev.mid_only.0 > 1e-4
                && let Some(ref pair) = ev.mid_only.1
            {
                outcomes.push(make_outcome(
                    format!("Mid ({} + {})", short_snippet(&pair.0), short_snippet(&pair.1)),
                    ev.mid_only.0,
                    true,
                    pair,
                    Some(side),
                    Some(side),
                    false,
                ));
            }
            if ev.miss_both.0 > 1e-4
                && let Some(ref pair) = ev.miss_both.1
            {
                outcomes.push(make_outcome(
                    format!("Miss both ({} + {})", short_snippet(&pair.0), short_snippet(&pair.1)),
                    ev.miss_both.0,
                    false,
                    pair,
                    Some(side),
                    Some(side),
                    true,
                ));
            }
            if outcomes.is_empty() {
                return None;
            }
            Some(ExactPoolEval {
                pool_size: ev.pool_size,
                local_ev_div: round_4dp(ev.local_ev_div),
                top_mod_odds,
                outcomes,
                estimates,
                ..ExactPoolEval::default()
            })
        }
        TwoModSideMode::OnePrefixOneSuffix => {
            let (pool_p, match_p) = build_side("prefix");
            let (pool_s, match_s) = build_side("suffix");
            if catalyst.is_some() && match_p + match_s == 0 {
                return None;
            }
            let sp = summarize_single_side_for_pair(pool_p, base_div)?;
            let ss = summarize_single_side_for_pair(pool_s, base_div)?;
            for &e in sp.estimates.iter().chain(ss.estimates.iter()) {
                push_est(e);
            }
            let p_both_top = sp.p_top * ss.p_top;
            let p_top_p = sp.p_top * (ss.p_mid + ss.p_miss);
            let p_top_s = (sp.p_mid + sp.p_miss) * ss.p_top;
            let p_mid_both = sp.p_mid * ss.p_mid;
            let p_mid_p = sp.p_mid * ss.p_miss;
            let p_mid_s = sp.p_miss * ss.p_mid;
            let p_mid_only = p_mid_both + p_mid_p + p_mid_s;
            let p_miss_both = (sp.p_miss * ss.p_miss).max(0.0);

            let pair_both_top = distinct_bucket_pair_idx(&sp.dist, &sp.top_idxs, &ss.dist, &ss.top_idxs);
            let s_non_top = if ss.p_mid >= ss.p_miss { &ss.mid_idxs } else { &ss.miss_idxs };
            let pair_top_p = distinct_bucket_pair_idx(&sp.dist, &sp.top_idxs, &ss.dist, s_non_top);
            let p_non_top = if sp.p_mid >= sp.p_miss { &sp.mid_idxs } else { &sp.miss_idxs };
            let pair_top_s = distinct_bucket_pair_idx(&sp.dist, p_non_top, &ss.dist, &ss.top_idxs);
            let pair_mid = if p_mid_both >= p_mid_p && p_mid_both >= p_mid_s {
                distinct_bucket_pair_idx(&sp.dist, &sp.mid_idxs, &ss.dist, &ss.mid_idxs)
            } else if p_mid_p >= p_mid_s {
                distinct_bucket_pair_idx(&sp.dist, &sp.mid_idxs, &ss.dist, &ss.miss_idxs)
            } else {
                distinct_bucket_pair_idx(&sp.dist, &sp.miss_idxs, &ss.dist, &ss.mid_idxs)
            };
            let pair_miss = distinct_bucket_pair_idx(&sp.dist, &sp.miss_idxs, &ss.dist, &ss.miss_idxs);

            let mut outcomes: Vec<CandidateOutcome> = Vec::with_capacity(5);
            if p_both_top > 1e-4
                && let Some(ref pair) = pair_both_top
            {
                outcomes.push(make_outcome(
                    format!("Both hit ({} + {})", short_snippet(&pair.0), short_snippet(&pair.1)),
                    p_both_top,
                    true,
                    pair,
                    Some("prefix"),
                    Some("suffix"),
                    false,
                ));
            }
            if p_top_p > 1e-4
                && let Some(ref pair) = pair_top_p
            {
                outcomes.push(make_outcome(
                    format!("1 of 2 hit ({} + {})", short_snippet(&pair.0), short_snippet(&pair.1)),
                    p_top_p,
                    true,
                    pair,
                    Some("prefix"),
                    Some("suffix"),
                    false,
                ));
            }
            if p_top_s > 1e-4
                && let Some(ref pair) = pair_top_s
            {
                outcomes.push(make_outcome(
                    format!("1 of 2 hit ({} + {})", short_snippet(&pair.0), short_snippet(&pair.1)),
                    p_top_s,
                    true,
                    pair,
                    Some("prefix"),
                    Some("suffix"),
                    false,
                ));
            }
            if p_mid_only > 1e-4
                && let Some(ref pair) = pair_mid
            {
                outcomes.push(make_outcome(
                    format!("Mid ({} + {})", short_snippet(&pair.0), short_snippet(&pair.1)),
                    p_mid_only,
                    true,
                    pair,
                    Some("prefix"),
                    Some("suffix"),
                    false,
                ));
            }
            if p_miss_both > 1e-4
                && let Some(ref pair) = pair_miss
            {
                outcomes.push(make_outcome(
                    format!("Miss both ({} + {})", short_snippet(&pair.0), short_snippet(&pair.1)),
                    p_miss_both,
                    false,
                    pair,
                    Some("prefix"),
                    Some("suffix"),
                    true,
                ));
            }
            if outcomes.is_empty() {
                return None;
            }
            let mut odds_map: HashMap<String, ModOddsEntry> = HashMap::new();
            push_weighted_family_odds(&mut odds_map, &sp.family_odds, 1.0);
            push_weighted_family_odds(&mut odds_map, &ss.family_odds, 1.0);
            let local_ev_div = base_div * (sp.exp_mult * ss.exp_mult).clamp(0.15, 60.0);
            Some(ExactPoolEval {
                pool_size: sp.pool_size + ss.pool_size,
                local_ev_div: round_4dp(local_ev_div),
                top_mod_odds: finalize_family_odds(odds_map, 6),
                outcomes,
                estimates,
                ..ExactPoolEval::default()
            })
        }
        TwoModSideMode::Mixed { p_open, s_open } => {
            let (pool_p, match_p) = build_side("prefix");
            let (pool_s, match_s) = build_side("suffix");
            if catalyst.is_some() && match_p + match_s == 0 {
                return None;
            }
            let sp = summarize_single_side_for_pair(pool_p.clone(), base_div)?;
            let ss = summarize_single_side_for_pair(pool_s.clone(), base_div)?;
            let ev_2p = if p_open >= 2 { eval_same_side_two_mod(pool_p, base_div) } else { None };
            let ev_2s = if s_open >= 2 { eval_same_side_two_mod(pool_s, base_div) } else { None };

            let w_p = sp.total_w;
            let w_s = ss.total_w;
            let w_tot = w_p + w_s;
            if w_tot <= 1e-12 {
                return None;
            }
            let p_2p = if let Some(ref e2p) = ev_2p {
                let w_p_rem = e2p.expected_rem_w;
                if w_p_rem > 1e-12 {
                    (w_p / w_tot) * (w_p_rem / (w_p_rem + w_s))
                } else {
                    0.0
                }
            } else {
                0.0
            };
            let p_2s = if let Some(ref e2s) = ev_2s {
                let w_s_rem = e2s.expected_rem_w;
                if w_s_rem > 1e-12 {
                    (w_s / w_tot) * (w_s_rem / (w_p + w_s_rem))
                } else {
                    0.0
                }
            } else {
                0.0
            };
            let p_1p1s = (1.0 - p_2p - p_2s).max(0.0);
            let active_branches = usize::from(p_2p > 1e-6)
                + usize::from(p_2s > 1e-6)
                + usize::from(p_1p1s > 1e-6);
            if active_branches > 1 {
                push_est(&SIDE_BY_WEIGHT);
            }
            for &e in sp.estimates.iter().chain(ss.estimates.iter()) {
                push_est(e);
            }

            // 1P+1S sub-branch buckets
            let q11_both = sp.p_top * ss.p_top;
            let q11_top_p = sp.p_top * (ss.p_mid + ss.p_miss);
            let q11_top_s = (sp.p_mid + sp.p_miss) * ss.p_top;
            let q11_mid_both = sp.p_mid * ss.p_mid;
            let q11_mid_p = sp.p_mid * ss.p_miss;
            let q11_mid_s = sp.p_miss * ss.p_mid;
            let q11_mid = q11_mid_both + q11_mid_p + q11_mid_s;
            let q11_miss = (sp.p_miss * ss.p_miss).max(0.0);

            let pair_11_both = distinct_bucket_pair_idx(&sp.dist, &sp.top_idxs, &ss.dist, &ss.top_idxs);
            let s_non_top = if ss.p_mid >= ss.p_miss { &ss.mid_idxs } else { &ss.miss_idxs };
            let pair_11_top_p = distinct_bucket_pair_idx(&sp.dist, &sp.top_idxs, &ss.dist, s_non_top);
            let p_non_top = if sp.p_mid >= sp.p_miss { &sp.mid_idxs } else { &sp.miss_idxs };
            let pair_11_top_s = distinct_bucket_pair_idx(&sp.dist, p_non_top, &ss.dist, &ss.top_idxs);
            let pair_11_mid = if q11_mid_both >= q11_mid_p && q11_mid_both >= q11_mid_s {
                distinct_bucket_pair_idx(&sp.dist, &sp.mid_idxs, &ss.dist, &ss.mid_idxs)
            } else if q11_mid_p >= q11_mid_s {
                distinct_bucket_pair_idx(&sp.dist, &sp.mid_idxs, &ss.dist, &ss.miss_idxs)
            } else {
                distinct_bucket_pair_idx(&sp.dist, &sp.miss_idxs, &ss.dist, &ss.mid_idxs)
            };
            let pair_11_miss = distinct_bucket_pair_idx(&sp.dist, &sp.miss_idxs, &ss.dist, &ss.miss_idxs);

            type SidedPair = (String, String, &'static str, &'static str);
            type SidedPairCand = (f64, Option<(String, String)>, (&'static str, &'static str));
            let pick_dominant = |cands: [SidedPairCand; 3]| -> (f64, Option<SidedPair>) {
                let mut total = 0.0_f64;
                let mut best_w = -1.0_f64;
                let mut best_pair: Option<(String, String, &'static str, &'static str)> = None;
                for (w, pair, (sa, sb)) in cands {
                    total += w;
                    if w > best_w
                        && let Some((a, b)) = pair
                    {
                        best_w = w;
                        best_pair = Some((a, b, sa, sb));
                    }
                }
                (total, best_pair)
            };

            let e2p_one_pair = ev_2p.as_ref().and_then(|e| {
                if e.top_mid.0 >= e.top_miss.0 {
                    e.top_mid.1.clone().or_else(|| e.top_miss.1.clone())
                } else {
                    e.top_miss.1.clone().or_else(|| e.top_mid.1.clone())
                }
            });
            let e2s_one_pair = ev_2s.as_ref().and_then(|e| {
                if e.top_mid.0 >= e.top_miss.0 {
                    e.top_mid.1.clone().or_else(|| e.top_miss.1.clone())
                } else {
                    e.top_miss.1.clone().or_else(|| e.top_mid.1.clone())
                }
            });

            let b_both = pick_dominant([
                (p_1p1s * q11_both, pair_11_both, ("prefix", "suffix")),
                (
                    p_2p * ev_2p.as_ref().map_or(0.0, |e| e.both_top.0),
                    ev_2p.as_ref().and_then(|e| e.both_top.1.clone()),
                    ("prefix", "prefix"),
                ),
                (
                    p_2s * ev_2s.as_ref().map_or(0.0, |e| e.both_top.0),
                    ev_2s.as_ref().and_then(|e| e.both_top.1.clone()),
                    ("suffix", "suffix"),
                ),
            ]);
            let b_one_p = pick_dominant([
                (p_1p1s * q11_top_p, pair_11_top_p, ("prefix", "suffix")),
                (
                    p_2p * ev_2p.as_ref().map_or(0.0, |e| e.top_mid.0 + e.top_miss.0),
                    e2p_one_pair,
                    ("prefix", "prefix"),
                ),
                (0.0, None, ("prefix", "prefix")),
            ]);
            let b_one_s = pick_dominant([
                (p_1p1s * q11_top_s, pair_11_top_s, ("prefix", "suffix")),
                (
                    p_2s * ev_2s.as_ref().map_or(0.0, |e| e.top_mid.0 + e.top_miss.0),
                    e2s_one_pair,
                    ("suffix", "suffix"),
                ),
                (0.0, None, ("suffix", "suffix")),
            ]);
            let b_mid = pick_dominant([
                (p_1p1s * q11_mid, pair_11_mid, ("prefix", "suffix")),
                (
                    p_2p * ev_2p.as_ref().map_or(0.0, |e| e.mid_only.0),
                    ev_2p.as_ref().and_then(|e| e.mid_only.1.clone()),
                    ("prefix", "prefix"),
                ),
                (
                    p_2s * ev_2s.as_ref().map_or(0.0, |e| e.mid_only.0),
                    ev_2s.as_ref().and_then(|e| e.mid_only.1.clone()),
                    ("suffix", "suffix"),
                ),
            ]);
            let b_miss = pick_dominant([
                (p_1p1s * q11_miss, pair_11_miss, ("prefix", "suffix")),
                (
                    p_2p * ev_2p.as_ref().map_or(0.0, |e| e.miss_both.0),
                    ev_2p.as_ref().and_then(|e| e.miss_both.1.clone()),
                    ("prefix", "prefix"),
                ),
                (
                    p_2s * ev_2s.as_ref().map_or(0.0, |e| e.miss_both.0),
                    ev_2s.as_ref().and_then(|e| e.miss_both.1.clone()),
                    ("suffix", "suffix"),
                ),
            ]);

            let mut outcomes: Vec<CandidateOutcome> = Vec::with_capacity(5);
            if b_both.0 > 1e-4
                && let Some((ref a, ref b, sa, sb)) = b_both.1
            {
                outcomes.push(make_outcome(
                    format!("Both hit ({} + {})", short_snippet(a), short_snippet(b)),
                    b_both.0,
                    true,
                    &(a.clone(), b.clone()),
                    Some(sa),
                    Some(sb),
                    false,
                ));
            }
            if b_one_p.0 > 1e-4
                && let Some((ref a, ref b, sa, sb)) = b_one_p.1
            {
                outcomes.push(make_outcome(
                    format!("1 of 2 hit ({} + {})", short_snippet(a), short_snippet(b)),
                    b_one_p.0,
                    true,
                    &(a.clone(), b.clone()),
                    Some(sa),
                    Some(sb),
                    false,
                ));
            }
            if b_one_s.0 > 1e-4
                && let Some((ref a, ref b, sa, sb)) = b_one_s.1
            {
                outcomes.push(make_outcome(
                    format!("1 of 2 hit ({} + {})", short_snippet(a), short_snippet(b)),
                    b_one_s.0,
                    true,
                    &(a.clone(), b.clone()),
                    Some(sa),
                    Some(sb),
                    false,
                ));
            }
            if b_mid.0 > 1e-4
                && let Some((ref a, ref b, sa, sb)) = b_mid.1
            {
                outcomes.push(make_outcome(
                    format!("Mid ({} + {})", short_snippet(a), short_snippet(b)),
                    b_mid.0,
                    true,
                    &(a.clone(), b.clone()),
                    Some(sa),
                    Some(sb),
                    false,
                ));
            }
            if b_miss.0 > 1e-4
                && let Some((ref a, ref b, sa, sb)) = b_miss.1
            {
                outcomes.push(make_outcome(
                    format!("Miss both ({} + {})", short_snippet(a), short_snippet(b)),
                    b_miss.0,
                    false,
                    &(a.clone(), b.clone()),
                    Some(sa),
                    Some(sb),
                    true,
                ));
            }
            if outcomes.is_empty() {
                return None;
            }

            let mut odds_map: HashMap<String, ModOddsEntry> = HashMap::new();
            push_weighted_family_odds(&mut odds_map, &sp.family_odds, p_1p1s);
            push_weighted_family_odds(&mut odds_map, &ss.family_odds, p_1p1s);
            if let Some(ref e2p) = ev_2p {
                push_weighted_family_odds(&mut odds_map, &e2p.family_odds, p_2p);
            }
            if let Some(ref e2s) = ev_2s {
                push_weighted_family_odds(&mut odds_map, &e2s.family_odds, p_2s);
            }
            let ev_11 = base_div * (sp.exp_mult * ss.exp_mult).clamp(0.15, 60.0);
            let local_ev_div = p_1p1s * ev_11
                + p_2p * ev_2p.as_ref().map_or(ev_11, |e| e.local_ev_div)
                + p_2s * ev_2s.as_ref().map_or(ev_11, |e| e.local_ev_div);

            Some(ExactPoolEval {
                pool_size: sp.pool_size + ss.pool_size,
                local_ev_div: round_4dp(local_ev_div),
                top_mod_odds: finalize_family_odds(odds_map, 6),
                outcomes,
                estimates,
                ..ExactPoolEval::default()
            })
        }
    }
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
    base_div: f64,
    single_dist_for_quantiles: Option<&[(ScoredPoolMod, f64)]>,
) -> Option<ExactPoolEval> {
    if dist.is_empty() {
        return None;
    }
    let local_ev_div: f64 = dist.iter().map(|(e, p)| e.est_value_div * p).sum();

    // Top-6 exact individual mod odds (deduplicated by family for clean display, summing tier probs)
    let top_mod_odds = summarize_top_mod_odds(dist, 6);

    let (top_idxs, mid_idxs, miss_idxs) =
        partition_pool_buckets_idx(dist, ref_div, base_div, single_dist_for_quantiles);

    let synth_mod = |rep: &ScoredPoolMod| {
        remove_mod_and_add_with_side(
            item_text, parsed, rep.replaces, Some(&rep.text), Some(rep.side),
            false, mark_fractured, mark_desecrated || rep.is_desecrated,
        )
    };
    let mut outcomes: Vec<CandidateOutcome> = Vec::with_capacity(6);
    let mut top_mod_text: Option<String> = None;
    let mut top_prob = 0.0_f64;
    if !top_idxs.is_empty() {
        let p_top: f64 = top_idxs.iter().map(|&i| dist[i].1).sum();
        if let Some(rep) = representative_bucket_entry_idx(dist, &top_idxs) {
            top_mod_text = Some(rep.text.clone());
            top_prob = p_top;
            outcomes.push(CandidateOutcome {
                label: format!("{verb_label} {}", short_snippet(&rep.text)),
                prob: p_top,
                is_hit: true,
                synthesized_text: Some(synth_mod(rep)),
                extra_cost_div: 0.0,
                fixed_value_div: None,
                algebra: None,
            });
        }
    }
    let mut mid_mod_text: Option<String> = None;
    let mut mid_prob = 0.0_f64;
    if !mid_idxs.is_empty() {
        mid_prob = mid_idxs.iter().map(|&i| dist[i].1).sum();
        for entry in stratify::stratify_mid_bucket(dist, &mid_idxs) {
            if mid_mod_text.is_none() {
                mid_mod_text = Some(entry.rep.text.clone());
            }
            outcomes.push(CandidateOutcome {
                label: entry.label,
                prob: entry.prob,
                is_hit: true,
                synthesized_text: Some(synth_mod(entry.rep)),
                extra_cost_div: 0.0,
                fixed_value_div: None,
                algebra: None,
            });
        }
    }
    let mut miss_mod_text: Option<String> = None;
    let mut alt_miss_mod_text: Option<String> = None;
    if !miss_idxs.is_empty() {
        let p_miss: f64 = miss_idxs.iter().map(|&i| dist[i].1).sum();
        if let Some(rep) = representative_bucket_entry_idx(dist, &miss_idxs) {
            miss_mod_text = Some(rep.text.clone());
            let rep_key = pool_family_key(rep);
            alt_miss_mod_text = representative_bucket_entry_filtered(
                dist,
                Some(&miss_idxs),
                |m| pool_family_key(m) != rep_key,
            )
            .map(|m| m.text.clone());
            outcomes.push(CandidateOutcome {
                label: format!("Miss {}", short_snippet(&rep.text)),
                prob: p_miss,
                is_hit: false,
                synthesized_text: Some(synth_mod(rep)),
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
        alt_miss_mod_text,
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
    evaluate_lord_pool_move_ex(
        parsed,
        item_text,
        side,
        lord_key,
        lord_display,
        0,
        false,
        replacing_idx,
        removed_factor,
        pdb,
        model,
        overrides,
        root_unified_div,
    )
}

/// Extended Abyssal Lord Omen evaluator supporting `min_ilvl` (`0` for `Preserved`, `40` for
/// `Ancient` when `N < 3` fills remaining Well slots from the ordinary pool) and optional
/// `use_echoes` (`Omen of Abyssal Echoes`, strictly emitted ONLY when `N > 3` because `N <= 3`
/// already displays every Lord option on roll 1).
#[allow(clippy::too_many_arguments)]
pub fn evaluate_lord_pool_move_ex(
    parsed: &ParsedItem,
    item_text: &str,
    side: &str,
    lord_key: &str,
    lord_display: &str,
    min_ilvl: u8,
    use_echoes: bool,
    replacing_idx: Option<usize>,
    removed_factor: f64,
    pdb: &Poe2Db,
    model: &LocalFactorModel,
    overrides: &ModelOverridesFile,
    root_unified_div: f64,
) -> Option<ExactPoolEval> {
    // Fast pre-check before building the full scored pool or running GBDT re-scoring:
    // - `lord_n == 0`: no eligible Lord mods left for this slot/side/ilvl.
    // - `use_echoes && lord_n <= WELL_CHOICES`: roll 1 already shows every Lord mod (never waste Echoes).
    // - `min_ilvl > 0 && lord_n >= WELL_CHOICES`: all 3 Well slots are Lord mods (`normal_fill_slots == 0`),
    //   so Ancient (`min_ilvl 40`) cannot improve any ordinary fill slot and Preserved strictly dominates.
    let held_pre = held_groups(parsed, replacing_idx, pdb);
    let lord_n_pre = pdb
        .desecrated_only_pool(&parsed.slot_key, side, Some(lord_key), parsed.ilvl, &held_pre)
        .len();
    if lord_n_pre == 0
        || (use_echoes && lord_n_pre <= WELL_CHOICES)
        || (min_ilvl > 0 && lord_n_pre >= WELL_CHOICES)
    {
        return None;
    }

    let base_div = value_without(root_unified_div, replacing_idx, removed_factor);
    let mut pool = build_scored_pool(
        parsed,
        side,
        min_ilvl,
        Desecrated::Lord(lord_key),
        replacing_idx,
        pdb,
        model,
        overrides,
        base_div,
    );
    // When a trained GBDT exists for this slot, re-score the small Lord pool (`<= ~8` mods) using
    // full item-context `predict_from_features_scalar` so multi-mod synergies rank Lord options
    // accurately instead of relying solely on 1D additive curves. Extract base features once and
    // mutate the tiny feature vector in-place (zero repeated text normalization or item re-parses!)
    // so Jewellery solve latency stays well below 100ms.
    if model
        .slots
        .get(&parsed.slot_key)
        .and_then(|s| s.gbdt.as_ref())
        .is_some()
    {
        let (norm_text, root_feats) = LocalFactorModel::extract_features_for_item(item_text, parsed);
        let root_pred = model.predict_from_features_scalar(
            overrides,
            &parsed.slot_key,
            &parsed.base_type,
            &norm_text,
            &root_feats,
            250.0,
        );
        if root_pred.is_finite() && root_pred > 0.0 {
            let scale = root_unified_div.max(0.01) / root_pred;
            let base_feats: Vec<(String, f64)> = if let Some(idx) = replacing_idx
                && idx < parsed.mods.len()
            {
                let mut base_cand = parsed.clone();
                base_cand.mods.remove(idx);
                LocalFactorModel::extract_features_for_item(&norm_text, &base_cand).1
            } else {
                root_feats
            };
            let mut cand_feats = Vec::with_capacity(base_feats.len() + 3);
            for entry in pool.iter_mut().filter(|e| e.is_lord) {
                cand_feats.clear();
                cand_feats.extend_from_slice(&base_feats);
                // Match `extract_model_features_from_norm`: reuse pre-parsed `CachedTierParse.parts`
                // (already split on `" + "` and normalized!) and increment `__affix_count__`.
                let tp = parse_tier_text_cached(&entry.text);
                let mut added_any = false;
                for (key, roll) in &tp.parts {
                    if key.is_empty() || !roll.is_finite() {
                        continue;
                    }
                    added_any = true;
                    if let Some(existing) = cand_feats
                        .iter_mut()
                        .find(|(k, _)| k.eq_ignore_ascii_case(key))
                    {
                        existing.1 += *roll;
                    } else {
                        cand_feats.push((key.clone(), *roll));
                    }
                }
                if added_any {
                    if let Some(ac) = cand_feats.iter_mut().find(|(k, _)| k == "__affix_count__") {
                        ac.1 += 1.0;
                    } else {
                        cand_feats.push(("__affix_count__".to_string(), 1.0));
                    }
                }
                let cand_pred = model.predict_from_features_scalar(
                    overrides,
                    &parsed.slot_key,
                    &parsed.base_type,
                    &norm_text,
                    &cand_feats,
                    250.0,
                );
                if cand_pred.is_finite() && cand_pred > 0.0 {
                    entry.est_value_div = (cand_pred * scale).max(0.001);
                }
            }
        }
    }

    let mut lord_entries: Vec<ScoredPoolMod> = pool.iter().filter(|e| e.is_lord).cloned().collect();
    if lord_entries.is_empty() {
        return None;
    }
    lord_entries.sort_by(compare_scored_mods_desc);
    let lord_n = lord_entries.len();
    let lord_option_texts: Vec<String> = lord_entries.iter().map(|e| e.text.clone()).collect();

    let (single_dist, draw) = best_offered(pool, true);
    let normal_fill_slots = draw.ordinary_choices();
    let all_lord_options_shown = draw.shows_all_desecrated_only();
    if single_dist.is_empty() {
        return None;
    }
    // PoE2 1.0 rule: when `N <= 3` (`all_lord_options_shown`), roll 1 already guarantees all `N`
    // Lord mods appear at the Well of Souls — never waste `Omen of Abyssal Echoes`!
    if use_echoes && all_lord_options_shown {
        return None;
    }
    let dist = if use_echoes {
        apply_abyssal_echoes_best_of_two(&single_dist)
    } else {
        single_dist
    };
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
                synthesized_text: Some(remove_mod_and_add_with_side(
                    item_text,
                    parsed,
                    replacing_idx,
                    Some(&rep_upg.text),
                    Some(side),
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
                synthesized_text: Some(remove_mod_and_add_with_side(
                    item_text,
                    parsed,
                    replacing_idx,
                    Some(&best_lord.text),
                    Some(side),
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
                synthesized_text: Some(remove_mod_and_add_with_side(
                    item_text,
                    parsed,
                    replacing_idx,
                    Some(&best_lord.text),
                    Some(side),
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
            synthesized_text: Some(remove_mod_and_add_with_side(
                item_text,
                parsed,
                replacing_idx,
                Some(&top0.text),
                Some(side),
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
                synthesized_text: Some(remove_mod_and_add_with_side(
                    item_text,
                    parsed,
                    replacing_idx,
                    Some(&top1.text),
                    Some(side),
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
                synthesized_text: Some(remove_mod_and_add_with_side(
                    item_text,
                    parsed,
                    replacing_idx,
                    Some(&tail_rep.text),
                    Some(side),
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
        alt_miss_mod_text: None,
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
                    side: "prefix",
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
                side: "prefix",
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

    #[test]
    fn full_side_desecrate_preserves_exact_one_over_n_mass_for_each_removed_mod() {
        let item_text = "\
Item Class: Boots
Rarity: Rare
Rift Road
Luxurious Slippers
--------
Quality: +20% (augmented)
Energy Shield: 230 (augmented)
--------
Item Level: 82
--------
{ Prefix Modifier \"Hellion's\" (Tier: 1) — Speed }
35% increased Movement Speed
{ Prefix Modifier \"Seraphim's\" (Tier: 1) }
41% increased Energy Shield
+100 to Stun Threshold
{ Prefix Modifier \"Indomitable\" (Tier: 2) — Energy Shield }
86% increased Energy Shield
{ Suffix Modifier \"of Haast\" (Tier: 1) }
+41% to Cold Resistance
";
        let pdb = poe2_craft_solver::Poe2Db::load_from_str(
            r#"{
              "Boots (INT)": {
                "prefix": [
                  {"family": "MovementVelocity", "tiers": [{"name": "Hellion's", "ilvl": 82, "weight": 200, "str": "35% increased Movement Speed"}]},
                  {"family": "LocalIncreasedEnergyShield", "tiers": [{"name": "Indomitable", "ilvl": 60, "weight": 1000, "str": "(80-91)% increased Energy Shield"}]},
                  {"family": "BaseLocalDefences", "tiers": [{"name": "Blazing", "ilvl": 60, "weight": 1000, "str": "+(40-54) to maximum Energy Shield"}]},
                  {"family": "IncreasedMana", "tiers": [{"name": "Zaffre", "ilvl": 40, "weight": 1000, "str": "+(70-90) to maximum Mana"}]},
                  {"family": "IncreasedLife", "tiers": [{"name": "Virile", "ilvl": 40, "weight": 1000, "str": "+(60-80) to maximum Life"}]}
                ],
                "suffix": [
                  {"family": "ColdResistance", "tiers": [{"name": "of Haast", "ilvl": 60, "weight": 1000, "str": "+(41-45)% to Cold Resistance"}]}
                ],
                "desecrated_prefix": [],
                "desecrated_suffix": [],
                "essence": [],
                "perfect_essence": []
              }
            }"#,
        )
        .expect("parse fixture db");
        let parsed = poe2_craft_solver::parse_poe2_item(item_text, &pdb).expect("parse boots");
        let model = LocalFactorModel::default();
        let overrides = ModelOverridesFile::default();
        // 3 unfractured prefixes: idx 0 = 35% MS (high value factor 4.0), idx 1 & 2 = ES mods
        let removals = [(0usize, 4.0_f64), (1usize, 1.3_f64), (2usize, 1.6_f64)];
        let ev = evaluate_full_side_desecrate_move_ex(
            &parsed,
            item_text,
            "prefix",
            40,
            &removals,
            true,
            "Full-Side Echo Unveil",
            &pdb,
            &model,
            &overrides,
            10.0,
        )
        .expect("full-side desecrate eval");

        let total_p: f64 = ev.outcomes.iter().map(|o| o.prob).sum();
        assert!((total_p - 1.0).abs() < 1e-6, "outcomes must sum to 1.0, got {total_p}");
        assert!(
            !pooled_outcomes_omit_any_removal(&parsed, &removals, &ev.outcomes),
            "every unfractured prefix must be represented in synthesized outcomes"
        );

        // Every single removal (especially removing 35% Movement Speed!) must carry non-zero mass.
        let p_removed_ms: f64 = ev
            .outcomes
            .iter()
            .filter(|o| {
                o.synthesized_text
                    .as_deref()
                    .is_some_and(|t| !t.contains("35% increased Movement Speed"))
            })
            .map(|o| o.prob)
            .sum();
        assert!(
            p_removed_ms >= 0.25,
            "removing 35% MS must keep ~1/3 probability mass (never erased by pooled bucketing), got {p_removed_ms}"
        );
    }

    #[test]
    fn representative_bucket_entry_prefers_ordinary_filler_over_t1_jackpot_on_1step_ties() {
        let mk = |family: &str, text: &str, tier: u8, weight: f64, est_value_div: f64| ScoredPoolMod {
            family: family.to_string(),
            text: text.to_string(),
            tier,
            ilvl: 60,
            weight,
            weight_known: true,
            catalyst_mask: 0,
            is_lord: false,
            is_desecrated: false,
            side: "prefix",
            est_value_div,
            replaces: None,
        };

        // Case 1: Broad merged `Mid` bucket (`>= 3` mods, `total_p = 0.20 >= 0.08`) on a 1-step
        // flat weapon (`~0.015d`): rare T2 `162% increased Physical Damage` sorts alphabetically
        // first (`A_LocalIncreasedPhysicalDamagePercent`) and has equal weight, yet ordinary
        // `tier >= 3` filler MUST be chosen so Hop-2 continuation never multiplies a 1% jackpot by 20%!
        let dist: Vec<(ScoredPoolMod, f64)> = vec![
            (
                mk(
                    "A_LocalIncreasedPhysicalDamagePercent",
                    "162% increased Physical Damage",
                    2,
                    1000.0,
                    0.0150,
                ),
                0.01,
            ),
            (
                mk("M_AddedFireDamage", "Adds 8 to 16 Fire Damage", 4, 1000.0, 0.0150),
                0.095,
            ),
            (
                mk("Z_LocalAccuracyRating", "+45 to Accuracy Rating", 6, 800.0, 0.0150),
                0.095,
            ),
        ];
        let idxs = [0usize, 1, 2];

        let rep_slice = representative_bucket_entry(&dist).expect("slice rep");
        let rep_idx = representative_bucket_entry_idx(&dist, &idxs).expect("idx rep");
        let rep_filt = representative_bucket_entry_filtered(&dist, Some(&idxs), |_| true)
            .expect("filtered rep");

        assert_eq!(rep_slice.text, rep_idx.text);
        assert_eq!(rep_slice.text, rep_filt.text);
        assert!(
            rep_slice.tier >= 3 && !rep_slice.text.contains("Physical Damage"),
            "merged 20% Mid bucket must pick worst-tier ordinary filler (T6 Accuracy), NOT T2 162% Phys; got T{} {}",
            rep_slice.tier,
            rep_slice.text
        );
        assert_eq!(rep_slice.tier, 6, "tie-break must prefer worst tier rank first (T6 > T4 > T2)");

        // Case 2: Even when a rare T1/T2 jackpot sits slightly closer to `mean_v` (within 15% of
        // `mean_v`), a broad merged bucket (`>= 3` mods, `>= 8%` mass) still picks ordinary `tier >= 3`!
        let dist_near: Vec<(ScoredPoolMod, f64)> = vec![
            (
                mk(
                    "LocalIncreasedPhysicalDamagePercent",
                    "175% increased Physical Damage",
                    1,
                    500.0,
                    0.0150,
                ),
                0.01,
            ),
            (
                mk("AddedColdDamage", "Adds 6 to 12 Cold Damage", 5, 1000.0, 0.0158),
                0.095,
            ),
            (
                mk("LocalAccuracyRating", "+30 to Accuracy Rating", 6, 1000.0, 0.0142),
                0.095,
            ),
        ];
        let rep_near = representative_bucket_entry_idx(&dist_near, &idxs).expect("near rep");
        assert!(
            rep_near.tier >= 3,
            "broad merged bucket must still prefer tier >= 3 within 15% of mean_v over T1 jackpot, got T{} {}",
            rep_near.tier,
            rep_near.text
        );
    }

    #[test]
    fn bug9_wide_top_bucket_isolates_focus_spell_skills_jackpot_and_preserves_echoes_monotonicity() {
        let focus_db_json = r#"{
          "Focus": {
            "prefix": [
              {"family":"BaseLocalDefences","tags":["defences"],"tiers":[
                {"ilvl":70,"weight":1000,"str":"+(65—70) to maximum Energy Shield","name":"Incandescent"}
              ]},
              {"family":"IncreasedMana","tags":["mana"],"tiers":[
                {"ilvl":60,"weight":1000,"str":"+(80—89) to maximum Mana","name":"Opalescent"}
              ]},
              {"family":"IncreaseSocketedGemLevel","tags":["caster","gem"],"tiers":[
                {"ilvl":65,"weight":500,"str":"+1 to Level of all Spell Skills","name":"Mage's"}
              ]},
              {"family":"DefencesPercent","tags":["defences"],"tiers":[
                {"ilvl":65,"weight":2000,"str":"(80—95)% increased Energy Shield","name":"Unfaltering"}
              ]},
              {"family":"SpellDamage","tags":["caster","damage"],"tiers":[
                {"ilvl":60,"weight":3000,"str":"(55—69)% increased Spell Damage","name":"Runic"}
              ]},
              {"family":"BaseLocalDefencesAndMana","tags":["defences","mana"],"tiers":[
                {"ilvl":60,"weight":3000,"str":"(35—40)% increased Energy Shield+(35—40) to maximum Mana","name":"Seraphim's"}
              ]},
              {"family":"AddedColdDamageToSpells","tags":["caster","cold"],"tiers":[
                {"ilvl":60,"weight":3000,"str":"(35—45)% increased Cold Damage","name":"Glacial"}
              ]},
              {"family":"AddedFireDamageToSpells","tags":["caster","fire"],"tiers":[
                {"ilvl":60,"weight":3000,"str":"(35—45)% increased Fire Damage","name":"Scorching"}
              ]},
              {"family":"AddedLightningDamageToSpells","tags":["caster","lightning"],"tiers":[
                {"ilvl":60,"weight":3000,"str":"(35—45)% increased Lightning Damage","name":"Crackling"}
              ]}
            ],
            "suffix": [],
            "desecrated_prefix": [
              {"ilvl":65,"weight":1,"weight_known":false,"family":"MinionSkillLevel","tags":["minion","gem"],"str":"+1 to Level of all Minion Skills"},
              {"ilvl":65,"weight":1,"weight_known":false,"family":"DesecChaos","tags":["caster","chaos"],"str":"(35—45)% increased Chaos Damage"},
              {"ilvl":65,"weight":1,"weight_known":false,"family":"DesecPhys","tags":["caster"],"str":"(35—45)% increased Physical Damage"}
            ],
            "desecrated_suffix": []
          }
        }"#;
        let pdb = Poe2Db::load_from_str(focus_db_json).expect("load focus test db");
        let focus_txt = "\
Item Class: Foci
Rarity: Rare
Fate Ward
Tasalian Focus
--------
Energy Shield: 158 (augmented)
--------
Sockets: S
--------
Item Level: 81
--------
+67 to maximum Energy Shield
+84 to maximum Mana";
        let parsed = poe2_craft_solver::parse_poe2_item(focus_txt, &pdb).expect("parse focus");
        let model = LocalFactorModel::default();
        let mut overrides = ModelOverridesFile::default();
        let slot_ov = overrides.mod_mult_overrides.entry("Focus".into()).or_default();
        // +1 Spell Skills = 15x jackpot (~5% draw odds), +1 Minion Skills = 1.5x desecrated mod
        // (~18% draw odds), DefencesPercent = 1.05x mid mod -> both +1 Spell and +1 Minion clear
        // hit_thresh (1.15d), yet wide Top split MUST isolate +1 Spell Skills at its true <10% odds!
        slot_ov.insert("+# to Level of all Spell Skills".into(), 15.0);
        slot_ov.insert("+# to Level of all Minion Skills".into(), 1.5);
        slot_ov.insert("#% increased Energy Shield".into(), 1.05);

        let ev_1x3 = evaluate_normal_pool_move(
            &parsed,
            focus_txt,
            "prefix",
            0,
            WELL_CHOICES,
            true,
            None,
            1.0,
            false,
            true,
            "Desecrate",
            &pdb,
            &model,
            &overrides,
            1.0,
        )
        .expect("1x3 desecrate eval");

        let top_1x3 = &ev_1x3.outcomes[0];
        assert!(
            top_1x3.label.contains("Spell Skills"),
            "Top outcome must represent the +1 Spell Skills jackpot, got '{}'",
            top_1x3.label
        );
        assert!(
            top_1x3.prob < 0.10,
            "Bug 9 regression: +1 Spell Skills MUST be isolated at its true ~5-6% probability (<10%), NOT collapsed with +1 Minion into a ~23% bucket! Got prob={:.4} (outcomes={:?})",
            top_1x3.prob,
            ev_1x3.outcomes.iter().map(|o| (&o.label, o.prob)).collect::<Vec<_>>()
        );

        let ev_2x3 = evaluate_well_with_echoes_move(
            &parsed,
            focus_txt,
            "prefix",
            0,
            None,
            1.0,
            "Echo Desecrate",
            &pdb,
            &model,
            &overrides,
            1.0,
        )
        .expect("2x3 echoes desecrate eval");
        let top_2x3 = &ev_2x3.outcomes[0];
        assert!(
            top_2x3.prob > top_1x3.prob && top_2x3.prob < 0.18,
            "Echoes 2x3 must preserve 2x3 > 1x3 monotonicity on the same isolated Spell Skills threshold (1x3={:.4}, 2x3={:.4})",
            top_1x3.prob,
            top_2x3.prob
        );
        assert!(
            ev_2x3.local_ev_div >= ev_1x3.local_ev_div - 1e-6,
            "Echoes 2x3 local_ev_div ({:.4}) must be >= 1x3 ({:.4})",
            ev_2x3.local_ev_div,
            ev_1x3.local_ev_div
        );

        // Also verify pick_representative_from_entries excludes > 1.35 * mean_v upper-tail outliers
        // on broad merged buckets (`entries.len() >= 3 && total_p >= 0.08`).
        let mk = |fam: &str, txt: &str, val: f64| ScoredPoolMod {
            family: fam.into(),
            text: txt.into(),
            tier: 1,
            ilvl: 65,
            weight: 500.0,
            weight_known: true,
            catalyst_mask: 0,
            is_lord: false,
            is_desecrated: false,
            side: "prefix",
            est_value_div: val,
            replaces: None,
        };
        let broad = vec![
            (mk("Spell", "+1 to Level of all Spell Skills", 15.0), 0.04),
            (mk("Minion", "+1 to Level of all Minion Skills", 1.5), 0.18),
            (mk("Chaos", "40% increased Chaos Damage", 1.4), 0.18),
        ];
        let rep = representative_bucket_entry(&broad).expect("broad rep");
        assert!(
            !rep.text.contains("Spell Skills"),
            "broad merged bucket must NOT pick > 1.35*mean upper-tail outlier (+1 Spell Skills), got {}",
            rep.text
        );
    }
}
