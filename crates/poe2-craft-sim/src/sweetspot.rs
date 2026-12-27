//! Item-level (`ilvl`) dilution-trap analyzer ("sweetspot finder") for PoE2 1.0 crafting.
//!
//! Sweeps `ilvl` across all distinct modifier-tier breakpoints (up to `max_ilvl`, default `84`)
//! on any slot in [`poe2_craft_solver::Poe2Db`], pinpointing the optimal crafting base `ilvl`
//! (highest hit probability / lowest dilution), the worst dilution cliff, avoided junk mod
//! families, and a concise human-readable recommendation.

use std::collections::{BTreeMap, BTreeSet, HashSet};

use poe2_craft_solver::poe2db::Poe2Db;
use poe2_craft_solver::state::{slot_key_to_id, slot_max_ps};
use serde::{Deserialize, Serialize};

use crate::odds::{
    AffixSide, CurrencyGrade, EvaluatedPool, SidePool, TargetMatcher, confidence_tries,
    eval_exalt_pool, fetch_side_pools, resolve_blocked_set, resolve_slot_key_with_candidates,
    suggest_target_families, validate_cost_div, validate_max_tier,
};

/// Default upper item level for PoE2 1.0 sweetspot sweeps.
pub const DEFAULT_SWEETSPOT_MAX_ILVL: u8 = 84;

/// Request parameters for an `ilvl` dilution-trap sweep.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SweetspotRequest {
    /// Canonical `poe2db_1_0.json` slot key (e.g. `"Boots (INT)"`, `"Ring"`, `"Helmet (INT)"`).
    pub slot_key: String,
    /// Target mod family / group names (case-insensitive exact match).
    #[serde(default)]
    pub target_families: Vec<String>,
    /// Optional case-insensitive substring matchers against mod text or mod name.
    #[serde(default)]
    pub target_text_contains: Vec<String>,
    /// Maximum PoE2 tier rank that counts as a hit (`1` = T1 only, `2` = T1–T2, `None`/`Some(0)` = any tier).
    #[serde(default, alias = "min_tier")]
    pub max_tier: Option<u8>,
    /// Affix side to evaluate (`Prefix`, `Suffix`, or `Both`).
    #[serde(default)]
    pub side: AffixSide,
    /// Currency grade (`Normal`, `Greater` min 35, `Perfect` min 50, etc.).
    #[serde(default)]
    pub grade: CurrencyGrade,
    /// Minimum item level to sweep (clamped to `>= 1`).
    #[serde(default = "default_min_ilvl")]
    pub min_ilvl: u8,
    /// Maximum item level to sweep (default `84`).
    #[serde(default = "default_max_ilvl")]
    pub max_ilvl: u8,
    /// Mod families assumed already blocked on the item.
    #[serde(default)]
    pub blocked_groups: Vec<String>,
    /// Optional 50/50 prefix-vs-suffix roll weighting when `side == AffixSide::Both`.
    #[serde(default)]
    pub side_split: bool,
    /// Whether to evaluate exact 2-draw `Omen of Greater Exaltation` odds at each `ilvl`.
    #[serde(default)]
    pub greater_exalt_omen: bool,
    /// Optional per-attempt cost in Divine Orbs (for computing expected cost per row).
    #[serde(default)]
    pub attempt_cost_div: Option<f64>,
}

fn default_min_ilvl() -> u8 {
    1
}

fn default_max_ilvl() -> u8 {
    DEFAULT_SWEETSPOT_MAX_ILVL
}

impl SweetspotRequest {
    /// Convenience constructor sweeping `ilvl 1..=84` for target families on `slot_key`.
    pub fn new(
        slot_key: impl Into<String>,
        side: AffixSide,
        target_families: Vec<String>,
        max_tier: Option<u8>,
    ) -> Self {
        Self {
            slot_key: slot_key.into(),
            target_families,
            target_text_contains: Vec::new(),
            max_tier,
            side,
            grade: CurrencyGrade::Normal,
            min_ilvl: 1,
            max_ilvl: DEFAULT_SWEETSPOT_MAX_ILVL,
            blocked_groups: Vec::new(),
            side_split: false,
            greater_exalt_omen: false,
            attempt_cost_div: None,
        }
    }
}

/// One distinct modifier-pool breakpoint along the `ilvl` sweep.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SweetspotRow {
    pub ilvl: u8,
    pub hit_prob: f64,
    pub expected_attempts: Option<f64>,
    pub ci_80: Option<u64>,
    pub expected_cost_div: Option<f64>,
    pub target_weight: f64,
    pub total_weight: f64,
    pub newly_unlocked_families: Vec<String>,
    pub newly_unlocked_dilution_weight: f64,
    pub prob_delta_from_prev: f64,
}

/// A non-target modifier family that dilutes the pool above `optimal_ilvl`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct DilutionTrap {
    pub family: String,
    pub side: String,
    pub unlock_ilvl: u8,
    pub avoided_weight: f64,
    pub tiers_avoided: usize,
    pub sample_text: String,
}

/// The single steepest probability drop caused by stepping into a higher `ilvl` breakpoint.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct DilutionCliff {
    pub from_ilvl: u8,
    pub to_ilvl: u8,
    pub prob_before: f64,
    pub prob_after: f64,
    pub relative_drop_pct: f64,
    pub added_weight: f64,
    pub added_families: Vec<String>,
}

/// Complete `ilvl` sweetspot & dilution-trap report (JSON-serializable for CLI & GPUI).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SweetspotReport {
    pub slot_key: String,
    pub side: AffixSide,
    pub grade: CurrencyGrade,
    pub min_ilvl: u8,
    pub max_ilvl: u8,
    pub unlock_ilvl: Option<u8>,
    pub optimal_ilvl: Option<u8>,
    pub optimal_hit_prob: f64,
    pub optimal_expected_attempts: Option<f64>,
    pub optimal_target_weight: f64,
    pub optimal_total_weight: f64,
    pub ilvl82_hit_prob: f64,
    pub ilvl84_hit_prob: f64,
    pub gain_vs_ilvl82_pct: Option<f64>,
    pub gain_vs_ilvl84_pct: Option<f64>,
    pub worst_dilution_cliff: Option<DilutionCliff>,
    pub dilution_traps: Vec<DilutionTrap>,
    pub breakpoints: Vec<SweetspotRow>,
    pub recommendation: String,
    /// Top closest / highest-weight modifier families on this slot+side when no target matched.
    #[serde(default)]
    pub suggestions: Vec<String>,
    /// What the odds assume because the game data does not say, one line each.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub estimates: Vec<String>,
}

struct LevelSnapshot {
    pool: SidePool,
    eval: EvaluatedPool,
}

fn eval_level(
    db: &Poe2Db,
    req: &SweetspotRequest,
    matcher: &TargetMatcher,
    lvl: u8,
    open_p: u8,
    open_s: u8,
) -> LevelSnapshot {
    let blocked = resolve_blocked_set(db, &req.slot_key, lvl, &req.blocked_groups);
    let pool = fetch_side_pools(
        db,
        &req.slot_key,
        req.side,
        req.grade.min_ilvl(),
        lvl,
        open_p,
        open_s,
        &blocked,
    );
    let eval = eval_exalt_pool(
        &pool,
        matcher,
        req.side,
        open_p,
        open_s,
        req.side_split,
        req.greater_exalt_omen,
    );
    LevelSnapshot { pool, eval }
}

type PoolTierKey = (String, String, u8, u8, String);
type FamKey = (String, String);
type TierSig = (u8, u8, String);
type TierEntry = (u8, u8, u32, String);

fn pool_tier_keys(pool: &SidePool) -> BTreeSet<PoolTierKey> {
    let mut keys = BTreeSet::new();
    for t in &pool.prefix {
        if t.weight > 0 {
            keys.insert((
                "prefix".to_string(),
                t.family.clone(),
                t.tier,
                t.ilvl,
                t.text.clone(),
            ));
        }
    }
    for t in &pool.suffix {
        if t.weight > 0 {
            keys.insert((
                "suffix".to_string(),
                t.family.clone(),
                t.tier,
                t.ilvl,
                t.text.clone(),
            ));
        }
    }
    keys
}

/// Validate a [`SweetspotRequest`] against `db` (plus optional extra loaded slot keys),
/// returning the canonical slot key on success or a descriptive validation error.
pub fn validate_sweetspot_request_with_slots(
    db: &Poe2Db,
    req: &SweetspotRequest,
    extra_slot_keys: &[String],
) -> Result<String, String> {
    validate_cost_div(req.attempt_cost_div)?;
    validate_max_tier(req.max_tier)?;
    if req.min_ilvl == 0 {
        return Err("Invalid --min-ilvl value (0): must be >= 1.".to_string());
    }
    if req.min_ilvl > req.max_ilvl {
        return Err(format!(
            "Invalid ilvl range: --min-ilvl ({}) cannot exceed --max-ilvl ({}).",
            req.min_ilvl, req.max_ilvl
        ));
    }
    resolve_slot_key_with_candidates(db, &req.slot_key, extra_slot_keys)
}

/// Validate a [`SweetspotRequest`] against `db`, returning the canonical slot key on success.
pub fn validate_sweetspot_request(db: &Poe2Db, req: &SweetspotRequest) -> Result<String, String> {
    validate_sweetspot_request_with_slots(db, req, &[])
}

/// Validate `req` against `db` and sweep `ilvl` across `[req.min_ilvl..=req.max_ilvl]`.
pub fn try_analyze_sweetspot(
    db: &Poe2Db,
    req: &SweetspotRequest,
) -> Result<SweetspotReport, String> {
    let canonical_slot = validate_sweetspot_request(db, req)?;
    if canonical_slot == req.slot_key {
        Ok(analyze_sweetspot(db, req))
    } else {
        let mut resolved = req.clone();
        resolved.slot_key = canonical_slot;
        Ok(analyze_sweetspot(db, &resolved))
    }
}

/// Sweep `ilvl` across `[req.min_ilvl..=req.max_ilvl]` to find the optimal crafting base `ilvl`
/// and quantify dilution traps above that sweetspot. Never panics on empty/unknown slots or
/// impossible targets.
pub fn analyze_sweetspot(db: &Poe2Db, req: &SweetspotRequest) -> SweetspotReport {
    let min_ilvl = req.min_ilvl.max(1);
    let max_ilvl = req.max_ilvl.max(min_ilvl);
    let slot_id = slot_key_to_id(&req.slot_key);
    let (open_p, open_s) = slot_max_ps(slot_id);
    let matcher = TargetMatcher::for_slot(
        db,
        &req.slot_key,
        &req.target_families,
        &req.target_text_contains,
        req.max_tier,
    );
    let cost_div = req
        .attempt_cost_div
        .filter(|c| c.is_finite() && *c >= 0.0);

    let mut snapshots: BTreeMap<u8, LevelSnapshot> = BTreeMap::new();
    let mut breakpoints: Vec<SweetspotRow> = Vec::new();
    let mut prev_keys: Option<BTreeSet<PoolTierKey>> = None;
    let mut prev_bp_prob: Option<f64> = None;
    let mut unlock_ilvl: Option<u8> = None;

    for lvl in min_ilvl..=max_ilvl {
        let snap = eval_level(db, req, &matcher, lvl, open_p, open_s);
        if snap.eval.hit_prob > 0.0 && unlock_ilvl.is_none() {
            unlock_ilvl = Some(lvl);
        }

        let cur_keys = pool_tier_keys(&snap.pool);
        if unlock_ilvl.is_some() {
            let changed = match &prev_keys {
                None => true,
                Some(pk) => pk != &cur_keys,
            };
            if changed {
                let mut added_fams: BTreeSet<String> = BTreeSet::new();
                let mut added_dil_w = 0.0_f64;

                if let Some(pk) = &prev_keys {
                    for (side_lbl, tiers) in [("prefix", &snap.pool.prefix), ("suffix", &snap.pool.suffix)] {
                        for t in tiers {
                            if t.weight == 0 {
                                continue;
                            }
                            let key = (
                                side_lbl.to_string(),
                                t.family.clone(),
                                t.tier,
                                t.ilvl,
                                t.text.clone(),
                            );
                            if !pk.contains(&key) && !matcher.matches_tier(t) {
                                added_fams.insert(t.family.clone());
                                added_dil_w += t.weight as f64;
                            }
                        }
                    }
                }

                let ci = confidence_tries(snap.eval.hit_prob);
                let prob_delta = prev_bp_prob.map_or(0.0, |pp| snap.eval.hit_prob - pp);
                prev_bp_prob = Some(snap.eval.hit_prob);

                breakpoints.push(SweetspotRow {
                    ilvl: lvl,
                    hit_prob: snap.eval.hit_prob,
                    expected_attempts: ci.expected_attempts,
                    ci_80: ci.ci_80,
                    expected_cost_div: cost_div
                        .and_then(|c| ci.expected_attempts.map(|n| n * c)),
                    target_weight: snap.eval.target_weight,
                    total_weight: snap.eval.total_weight,
                    newly_unlocked_families: added_fams.into_iter().collect(),
                    newly_unlocked_dilution_weight: added_dil_w,
                    prob_delta_from_prev: prob_delta,
                });
            }
        }

        prev_keys = Some(cur_keys);
        snapshots.insert(lvl, snap);
    }

    let ilvl82_hit_prob = snapshots
        .get(&82)
        .map(|s| s.eval.hit_prob)
        .unwrap_or_else(|| eval_level(db, req, &matcher, 82, open_p, open_s).eval.hit_prob);
    let ilvl84_hit_prob = snapshots
        .get(&84)
        .map(|s| s.eval.hit_prob)
        .unwrap_or_else(|| eval_level(db, req, &matcher, 84, open_p, open_s).eval.hit_prob);

    let Some(first_unlock) = unlock_ilvl else {
        let empty = HashSet::new();
        let sug_pool = fetch_side_pools(
            db,
            &req.slot_key,
            req.side,
            0,
            max_ilvl,
            open_p,
            open_s,
            &empty,
        );
        let mut queries =
            Vec::with_capacity(req.target_families.len() + req.target_text_contains.len());
        queries.extend(req.target_families.iter().cloned());
        queries.extend(req.target_text_contains.iter().cloned());
        let suggestions = suggest_target_families(&sug_pool, &queries, 5);
        let recommendation = format!(
            "No matching target modifiers roll on {} ({}) between ilvl {} and {}.",
            req.slot_key,
            req.side.as_str(),
            min_ilvl,
            max_ilvl,
        );
        return SweetspotReport {
            slot_key: req.slot_key.clone(),
            side: req.side,
            grade: req.grade,
            min_ilvl,
            max_ilvl,
            unlock_ilvl: None,
            optimal_ilvl: None,
            optimal_hit_prob: 0.0,
            optimal_expected_attempts: None,
            optimal_target_weight: 0.0,
            optimal_total_weight: 0.0,
            ilvl82_hit_prob,
            ilvl84_hit_prob,
            gain_vs_ilvl82_pct: None,
            gain_vs_ilvl84_pct: None,
            worst_dilution_cliff: None,
            dilution_traps: Vec::new(),
            breakpoints,
            recommendation,
            suggestions,
            estimates: Vec::new(),
        };
    };

    // Choose optimal ilvl: highest hit_prob, breaking ties (within 1e-12) in favor of lowest ilvl.
    let mut optimal_ilvl = first_unlock;
    let mut best_p = snapshots[&first_unlock].eval.hit_prob;
    for lvl in first_unlock..=max_ilvl {
        let p = snapshots[&lvl].eval.hit_prob;
        if p > best_p + 1e-12 {
            best_p = p;
            optimal_ilvl = lvl;
        }
    }

    let opt_snap = &snapshots[&optimal_ilvl];
    let opt_p = opt_snap.eval.hit_prob;
    let opt_tries = if opt_p > 0.0 { Some(1.0 / opt_p) } else { None };
    let gain_vs_ilvl82_pct = if ilvl82_hit_prob > 0.0 {
        Some((opt_p - ilvl82_hit_prob) / ilvl82_hit_prob * 100.0)
    } else {
        None
    };
    let gain_vs_ilvl84_pct = if ilvl84_hit_prob > 0.0 {
        Some((opt_p - ilvl84_hit_prob) / ilvl84_hit_prob * 100.0)
    } else {
        None
    };

    // Identify worst dilution cliff across consecutive breakpoints.
    let mut worst_dilution_cliff: Option<DilutionCliff> = None;
    for pair in breakpoints.windows(2) {
        let prev = &pair[0];
        let next = &pair[1];
        if prev.hit_prob > 0.0 && next.hit_prob + 1e-12 < prev.hit_prob {
            let rel_drop = (prev.hit_prob - next.hit_prob) / prev.hit_prob * 100.0;
            let replace = match &worst_dilution_cliff {
                None => true,
                Some(cur) => {
                    rel_drop > cur.relative_drop_pct + 1e-9
                        || ((rel_drop - cur.relative_drop_pct).abs() <= 1e-9
                            && next.newly_unlocked_dilution_weight > cur.added_weight)
                }
            };
            if replace {
                worst_dilution_cliff = Some(DilutionCliff {
                    from_ilvl: prev.ilvl,
                    to_ilvl: next.ilvl,
                    prob_before: prev.hit_prob,
                    prob_after: next.hit_prob,
                    relative_drop_pct: rel_drop,
                    added_weight: next.newly_unlocked_dilution_weight,
                    added_families: next.newly_unlocked_families.clone(),
                });
            }
        }
    }

    // Identify dilution traps: non-hit weight present at max_ilvl that is absent at optimal_ilvl.
    let mut opt_fam_w: BTreeMap<FamKey, f64> = BTreeMap::new();
    let mut opt_fam_tiers: BTreeMap<FamKey, BTreeSet<TierSig>> = BTreeMap::new();
    for (side_lbl, tiers) in [
        ("prefix", &opt_snap.pool.prefix),
        ("suffix", &opt_snap.pool.suffix),
    ] {
        for t in tiers {
            if t.weight == 0 || matcher.matches_tier(t) {
                continue;
            }
            let key = (side_lbl.to_string(), t.family.clone());
            *opt_fam_w.entry(key.clone()).or_insert(0.0) += t.weight as f64;
            opt_fam_tiers
                .entry(key)
                .or_default()
                .insert((t.tier, t.ilvl, t.text.clone()));
        }
    }

    let max_snap = &snapshots[&max_ilvl];
    let mut max_fam_w: BTreeMap<FamKey, f64> = BTreeMap::new();
    // Per `(side, family)`: list of `(tier, ilvl, weight, text)` present at `max_ilvl`.
    let mut max_fam_tiers: BTreeMap<FamKey, Vec<TierEntry>> = BTreeMap::new();
    for (side_lbl, tiers) in [
        ("prefix", &max_snap.pool.prefix),
        ("suffix", &max_snap.pool.suffix),
    ] {
        for t in tiers {
            if t.weight == 0 || matcher.matches_tier(t) {
                continue;
            }
            let key = (side_lbl.to_string(), t.family.clone());
            *max_fam_w.entry(key.clone()).or_insert(0.0) += t.weight as f64;
            max_fam_tiers
                .entry(key)
                .or_default()
                .push((t.tier, t.ilvl, t.weight, t.text.clone()));
        }
    }

    let mut dilution_traps: Vec<DilutionTrap> = Vec::new();
    for (key, w_max) in &max_fam_w {
        let w_opt = opt_fam_w.get(key).copied().unwrap_or(0.0);
        let avoided_weight = w_max - w_opt;
        if avoided_weight <= 1e-9 {
            continue;
        }
        let opt_t = opt_fam_tiers.get(key);
        let mut added_count = 0usize;
        let mut first_trap_ilvl: Option<u8> = None;
        // Pick the highest-ilvl avoided tier (tie-broken by best/lowest tier, highest weight, text)
        // so `Sample Mod` displays the actual newly unlocked top tier (e.g. `i82` T1 `+(41—45)%`),
        // never an `i1` tier that was already rollable before the dilution cliff.
        let mut best_sample: Option<(u8, u8, u32, &str)> = None;
        let mut best_any: Option<(u8, u8, u32, &str)> = None;
        let is_better = |a: (u8, u8, u32, &str), b: (u8, u8, u32, &str)| -> bool {
            a.0 > b.0
                || (a.0 == b.0 && a.1 < b.1)
                || (a.0 == b.0 && a.1 == b.1 && a.2 > b.2)
                || (a.0 == b.0 && a.1 == b.1 && a.2 == b.2 && a.3 < b.3)
        };
        if let Some(tier_list) = max_fam_tiers.get(key) {
            for (tier_rank, tier_ilvl, tier_w, tier_text) in tier_list {
                let cand = (*tier_ilvl, *tier_rank, *tier_w, tier_text.as_str());
                if best_any.is_none_or(|cur| is_better(cand, cur)) {
                    best_any = Some(cand);
                }
                let in_opt = opt_t
                    .is_some_and(|s| s.contains(&(*tier_rank, *tier_ilvl, tier_text.clone())));
                if !in_opt {
                    added_count += 1;
                    first_trap_ilvl = Some(match first_trap_ilvl {
                        Some(cur) => cur.min(*tier_ilvl),
                        None => *tier_ilvl,
                    });
                    if best_sample.is_none_or(|cur| is_better(cand, cur)) {
                        best_sample = Some(cand);
                    }
                }
            }
        }
        let sample_text = best_sample
            .or(best_any)
            .map(|(_, _, _, txt)| txt.to_string())
            .unwrap_or_default();
        dilution_traps.push(DilutionTrap {
            family: key.1.clone(),
            side: key.0.clone(),
            unlock_ilvl: first_trap_ilvl.unwrap_or(optimal_ilvl.saturating_add(1)),
            avoided_weight,
            tiers_avoided: added_count.max(1),
            sample_text,
        });
    }
    dilution_traps.sort_by(|a, b| {
        b.avoided_weight
            .total_cmp(&a.avoided_weight)
            .then_with(|| a.unlock_ilvl.cmp(&b.unlock_ilvl))
            .then_with(|| a.family.cmp(&b.family))
    });

    let max_p = max_snap.eval.hit_prob;
    let gain_vs_max = if max_p > 0.0 {
        (opt_p - max_p) / max_p * 100.0
    } else {
        0.0
    };
    let tries_display = opt_tries.unwrap_or(0.0);
    let recommendation = if optimal_ilvl < max_ilvl && gain_vs_max > 0.25 {
        if let Some(cliff) = &worst_dilution_cliff {
            let fams_str = if cliff.added_families.is_empty() {
                "higher-ilvl tiers".to_string()
            } else {
                cliff
                    .added_families
                    .iter()
                    .take(3)
                    .cloned()
                    .collect::<Vec<_>>()
                    .join(", ")
            };
            format!(
                "Craft on an ilvl {optimal_ilvl} base ({:.2}% hit, ~{tries_display:.1} tries) instead of ilvl {max_ilvl} ({:.2}%, {gain_vs_max:+.1}% better odds). Worst dilution cliff at ilvl {} (-{:.1}% relative odds from {fams_str}).",
                opt_p * 100.0,
                max_p * 100.0,
                cliff.to_ilvl,
                cliff.relative_drop_pct,
            )
        } else {
            format!(
                "Craft on an ilvl {optimal_ilvl} base ({:.2}% hit, ~{tries_display:.1} tries) instead of ilvl {max_ilvl} ({:.2}%, {gain_vs_max:+.1}% better odds).",
                opt_p * 100.0,
                max_p * 100.0,
            )
        }
    } else {
        format!(
            "No dilution penalty above ilvl {optimal_ilvl} (up to ilvl {max_ilvl}): ilvl {optimal_ilvl} achieves optimal {:.2}% hit odds (~{tries_display:.1} tries).",
            opt_p * 100.0,
        )
    };

    SweetspotReport {
        slot_key: req.slot_key.clone(),
        side: req.side,
        grade: req.grade,
        min_ilvl,
        max_ilvl,
        unlock_ilvl: Some(first_unlock),
        optimal_ilvl: Some(optimal_ilvl),
        optimal_hit_prob: opt_p,
        optimal_expected_attempts: opt_tries,
        optimal_target_weight: opt_snap.eval.target_weight,
        optimal_total_weight: opt_snap.eval.total_weight,
        ilvl82_hit_prob,
        ilvl84_hit_prob,
        gain_vs_ilvl82_pct,
        gain_vs_ilvl84_pct,
        worst_dilution_cliff,
        dilution_traps,
        breakpoints,
        recommendation,
        suggestions: Vec::new(),
        estimates: poe2_craft_solver::estimates::labels(opt_snap.eval.estimates.iter().copied()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sweetspot_test_db() -> Poe2Db {
        let json = r#"{
            "Boots (INT)": {
                "prefix": [
                    {
                        "family": "MovementVelocity",
                        "tags": ["speed"],
                        "tiers": [
                            {"ilvl": 82, "weight": 1000, "weight_known": true, "str": "35% increased Movement Speed", "name": "Hellion's"},
                            {"ilvl": 65, "weight": 1000, "weight_known": true, "str": "30% increased Movement Speed", "name": "Cheetah's"}
                        ]
                    },
                    {
                        "family": "LocalIncreasedEnergyShieldPercent",
                        "tags": ["defences"],
                        "tiers": [
                            {"ilvl": 74, "weight": 1500, "weight_known": true, "str": "(80-100)% increased Energy Shield", "name": "Unassailable"}
                        ]
                    },
                    {
                        "family": "IncreasedMana",
                        "tags": ["mana"],
                        "tiers": [
                            {"ilvl": 75, "weight": 4000, "weight_known": true, "str": "+(50-69) to maximum Mana", "name": "Sapphire"}
                        ]
                    }
                ],
                "suffix": []
            }
        }"#;
        Poe2Db::load_from_str(json).expect("load sweetspot test db")
    }

    #[test]
    fn sweetspot_supports_friendly_aliases_and_zero_weight_suggestions() {
        let db = sweetspot_test_db();

        // Friendly alias "ms" resolves to MovementVelocity
        let req_ms = SweetspotRequest::new("Boots (INT)", AffixSide::Prefix, vec!["ms".into()], None);
        let rep_ms = analyze_sweetspot(&db, &req_ms);
        assert_eq!(rep_ms.optimal_ilvl, Some(65));
        assert!(rep_ms.suggestions.is_empty());

        // Friendly alias "es%" resolves to LocalIncreasedEnergyShieldPercent
        let req_es = SweetspotRequest::new("Boots (INT)", AffixSide::Prefix, vec!["es%".into()], None);
        let rep_es = analyze_sweetspot(&db, &req_es);
        assert_eq!(rep_es.optimal_ilvl, Some(74));
        assert!(rep_es.suggestions.is_empty());

        // Zero-weight miss populates suggestions (highest weight + closest)
        let req_miss = SweetspotRequest::new(
            "Boots (INT)",
            AffixSide::Prefix,
            vec!["MovmentVelocity".into()],
            None,
        );
        let rep_miss = analyze_sweetspot(&db, &req_miss);
        assert_eq!(rep_miss.optimal_ilvl, None);
        assert!(!rep_miss.suggestions.is_empty());
        assert_eq!(rep_miss.suggestions[0], "MovementVelocity");

        // Legacy JSON without `suggestions` deserializes cleanly
        let mut val = serde_json::to_value(&rep_miss).unwrap();
        val.as_object_mut().unwrap().remove("suggestions");
        let parsed: SweetspotReport =
            serde_json::from_value(val).expect("legacy sweetspot json without suggestions");
        assert!(parsed.suggestions.is_empty());
    }

    #[test]
    fn validate_sweetspot_request_rejects_bad_ilvl_range_tier_cost_and_slot() {
        let db = sweetspot_test_db();

        // P2-2: min_ilvl > max_ilvl rejected
        let mut req_inv =
            SweetspotRequest::new("Boots (INT)", AffixSide::Prefix, vec!["ms".into()], None);
        req_inv.min_ilvl = 84;
        req_inv.max_ilvl = 10;
        let err_inv = try_analyze_sweetspot(&db, &req_inv).expect_err("min > max must fail");
        assert!(err_inv.contains("--min-ilvl"), "err: {err_inv}");
        assert!(err_inv.contains("--max-ilvl"), "err: {err_inv}");

        // P2-2: min_ilvl == 0 rejected
        let mut req_min0 =
            SweetspotRequest::new("Boots (INT)", AffixSide::Prefix, vec!["ms".into()], None);
        req_min0.min_ilvl = 0;
        let err_min0 = try_analyze_sweetspot(&db, &req_min0).expect_err("min_ilvl 0 must fail");
        assert!(err_min0.contains("--min-ilvl"), "err: {err_min0}");

        // P2-2: max_tier == Some(0) rejected
        let req_tier0 =
            SweetspotRequest::new("Boots (INT)", AffixSide::Prefix, vec!["ms".into()], Some(0));
        let err_tier0 = try_analyze_sweetspot(&db, &req_tier0).expect_err("max_tier 0 must fail");
        assert!(err_tier0.contains("--max-tier"), "err: {err_tier0}");

        // P1-4: negative / NaN / inf cost_div rejected
        for bad_cost in [-1.0, f64::NAN, f64::INFINITY] {
            let mut req_cost =
                SweetspotRequest::new("Boots (INT)", AffixSide::Prefix, vec!["ms".into()], None);
            req_cost.attempt_cost_div = Some(bad_cost);
            let err_cost =
                try_analyze_sweetspot(&db, &req_cost).expect_err("invalid cost_div must fail");
            assert!(err_cost.contains("--cost-div"), "err: {err_cost}");
        }

        // P2-1: unknown slot rejected with closest suggestion; case-insensitive slot canonicalized
        let req_bad_slot =
            SweetspotRequest::new("Boots INT", AffixSide::Prefix, vec!["ms".into()], None);
        let err_slot = try_analyze_sweetspot(&db, &req_bad_slot).expect_err("bad slot must fail");
        assert!(err_slot.contains("Unknown slot 'Boots INT'"), "err: {err_slot}");
        assert!(err_slot.contains("Boots (INT)"), "err: {err_slot}");

        let req_ci =
            SweetspotRequest::new("boots (int)", AffixSide::Prefix, vec!["ms".into()], None);
        let rep_ci = try_analyze_sweetspot(&db, &req_ci).expect("case-insensitive slot resolves");
        assert_eq!(rep_ci.slot_key, "Boots (INT)");
        assert_eq!(rep_ci.optimal_ilvl, Some(65));
    }
}
