//! Fast (`< 5µs`) outlier-resistant [`LiveSurfaceValuator`] implementing
//! [`poe2_craft_solver::LeafValuator`], with survivorship-aware `fair_q`, listing age-decay
//! weighting, per-slot multi-dimensional kernels, and symmetric OOD guards.
//!
//! ## Submodule Map
//! - [`spec`]: Exhaustive [`SurfaceSlot`] enum and central [`SurfaceSlotSpec`] table covering all
//!   21 supported Live Trade2 Slot Surface profiles with zero wildcard fallbacks.
//! - [`empirical`]: Zero-allocation data-driven empirical multi-feature valuator
//!   (`StratumEmpiricalModel`, `MultiFeaturePoint`) and Leave-One-Out Cross-Validation (`LOOCV`).
//! - [`build`]: `from_surface` / `from_listings` stratum bucketing, slope fitting, and per-slot
//!   suffix/secondary scoring (`listing_eff_score_for_slot`).
//! - [`extract`]: `extract_state_stats` translating a solver `CraftState` + `ItemMeta` into
//!   normalized [`ExtractedStateStats`].
//! - [`armour`]: Per-slot evaluators for Boots, Gloves (INT / STR / Hybrid), Helmet, Focus, and
//!   Body Armour.
//! - [`jewellery`]: Per-slot evaluators for Ring (Minion / Breach / Rithva / Rarity), Belt
//!   (Sevira / Charm / Chaos), and Amulet (`+3` / `+4` Breach / Spirit).
//! - [`weapons`]: Per-slot evaluators for Sceptre, Wand, Quarterstaff, Bow, Quiver, Jewel,
//!   Two-Hand Sword, and Crossbow.
//! - [`debug`]: Diagnostic comp matching (`matching_comps`) and stratum summaries
//!   (`strata_summaries`).

#![forbid(unsafe_code)]

mod armour;
mod build;
mod debug;
mod empirical;
mod extract;
mod jewellery;
pub(crate) mod spec;
mod weapons;

pub use empirical::{LoocvStats, run_loocv_on_surface};
pub(crate) use empirical::{
    MF_DIM, MultiFeaturePoint, StratumEmpiricalModel, extract_listing_mf, extract_state_mf,
};
pub(crate) use spec::SurfaceSlot;

use crate::live_surface::types::LiveSlotSurface;
use poe2_craft_solver::state::{
    CraftState, ItemMeta, LeafValuator, crafting_base_floor_d, sceptre_base_tier_from_name,
};
use poe2_craft_solver::{is_top_tier_base, is_top_tier_base_name};
use std::collections::HashMap;

#[derive(Copy, Clone, Debug)]
struct CompactPoint {
    proj_es: f64,
    eff_res: f64,
    price_div: f64,
    age_weight: f64,
    #[allow(dead_code)]
    crafted: bool,
    #[allow(dead_code)]
    fractured: bool,
    listing_idx: usize,
}

#[derive(Copy, Clone, Eq, PartialEq, Hash, Debug, Default)]
pub(crate) struct StratumKey {
    pub(crate) sockets: u8,
    pub(crate) ms_tier: u8,
    pub(crate) has_horror: bool,
    pub(crate) minion_skills: u8,
    pub(crate) spell_skills: u8,
    pub(crate) melee_skills: u8,
    pub(crate) proj_skills: u8,
    pub(crate) all_skills: u8,
    pub(crate) spirit_tier: u8,
    pub(crate) has_grenade: bool,
    pub(crate) has_eldra: bool,
    pub(crate) base_tier: u8,
}

#[inline]
fn body_base_tier_from_name(base_type: &str) -> u8 {
    if is_top_tier_base_name(base_type) { 2 } else { 1 }
}

#[inline]
fn body_base_tier_from_meta(meta: &ItemMeta) -> u8 {
    if is_top_tier_base(meta) { 2 } else { 1 }
}

#[inline]
fn jewel_base_tier_from_name(base_type: &str) -> u8 {
    let low = base_type.trim().to_ascii_lowercase();
    if low.contains("ruby") {
        1
    } else if low.contains("emerald") {
        2
    } else {
        0
    }
}

#[inline]
fn jewel_base_tier_from_meta(meta: &ItemMeta) -> u8 {
    match meta.canonical_slot_key() {
        Some("Ruby Jewel") => 1,
        Some("Emerald Jewel") => 2,
        _ => 0,
    }
}

#[inline]
fn ring_base_tier_from_name(base_type: &str) -> u8 {
    let low = base_type.trim().to_ascii_lowercase();
    if low.contains("breach ring") {
        2
    } else if low.contains("mnemonic ring") || low.contains("unset ring") {
        1
    } else {
        0
    }
}

#[inline]
fn ring_base_tier_from_meta(meta: &ItemMeta) -> u8 {
    if meta.is_breach_ring {
        2
    } else if meta.is_mnemonic_ring {
        1
    } else {
        0
    }
}

#[derive(Copy, Clone, Debug)]
pub(crate) struct ExtractedStateStats {
    pub(crate) eff_sockets: u8,
    pub(crate) proj_es: f64,
    pub(crate) ms_tier: u8,
    pub(crate) has_horror: bool,
    pub(crate) minion_skills: u8,
    pub(crate) spell_skills: u8,
    pub(crate) melee_skills: u8,
    pub(crate) proj_skills: u8,
    pub(crate) all_skills: u8,
    pub(crate) spirit_tier: u8,
    pub(crate) has_grenade: bool,
    pub(crate) eff_res: f64,
    pub(crate) ele_res: f64,
    pub(crate) rarity: f64,
    pub(crate) chaos_res: f64,
    pub(crate) int_attr: f64,
    pub(crate) max_life: f64,
    pub(crate) max_mana: f64,
    pub(crate) flat_es: f64,
    pub(crate) pct_max_es: f64,
    pub(crate) global_def: f64,
    pub(crate) es_recharge: f64,
    pub(crate) cooldown_recovery: f64,
    pub(crate) charm_slots: u8,
    pub(crate) cast_speed: f64,
    pub(crate) atk_speed: f64,
    pub(crate) spell_crit_chance: f64,
    pub(crate) spell_crit_damage: f64,
    pub(crate) crit_score: f64,
    pub(crate) crit_multi: f64,
    pub(crate) base_crit_chance: f64,
    pub(crate) more_spell_dmg: f64,
    pub(crate) spell_dmg_inc: f64,
    pub(crate) ele_dmg_inc: f64,
    pub(crate) extra_ele_dmg: f64,
    pub(crate) add_proj_chance: f64,
    pub(crate) has_ready_stance: bool,
    pub(crate) flat_atk_dmg: f64,
    pub(crate) proj_speed: f64,
    pub(crate) bow_dmg: f64,
    pub(crate) has_ulaman_proj_to_bow: bool,
    pub(crate) minion_score: f64,
    pub(crate) minion_crit_chance: f64,
    pub(crate) minion_crit_damage: f64,
    pub(crate) minion_dmg: f64,
    pub(crate) minion_speed: f64,
    pub(crate) minion_life: f64,
    pub(crate) minion_mod_count: u8,
    pub(crate) ally_dmg: f64,
    pub(crate) ally_speed: f64,
    pub(crate) ally_crit: f64,
    pub(crate) has_melee_splash: bool,
    pub(crate) has_max_quality_20: bool,
    pub(crate) eff_quality: u8,
    pub(crate) rithva_reseff: f64,
    pub(crate) has_sevira: bool,
    pub(crate) has_life_as_es: bool,
    pub(crate) has_cbf: bool,
    pub(crate) has_cb: bool,
    #[allow(dead_code)]
    pub(crate) has_eldra_cull: bool,
    pub(crate) has_eldra_focus: bool,
    pub(crate) shield_pdr: f64,
    pub(crate) shield_block: f64,
    pub(crate) armour_to_ele: f64,
    pub(crate) has_eldra_shield: bool,
    pub(crate) open_affixes: u8,
    pub(crate) fractured: bool,
    pub(crate) crafted: bool,
    pub(crate) desecrated: bool,
    pub(crate) fm_veiled: bool,
}

#[inline]
fn bucket_sword_skill(melee_skills: u8) -> u8 {
    if melee_skills >= 4 {
        4
    } else if melee_skills >= 3 {
        3
    } else {
        0
    }
}

#[inline]
fn bucket_xbow_proj(proj_skills: u8) -> u8 {
    if proj_skills >= 5 {
        5
    } else if proj_skills >= 3 {
        3
    } else {
        0
    }
}

#[inline]
fn bucket_spirit(spirit: f64) -> u8 {
    if spirit >= 55.0 {
        2
    } else if spirit >= 45.0 {
        1
    } else {
        0
    }
}

#[inline]
fn bucket_ms(ms: u8) -> u8 {
    if ms >= 35 {
        35
    } else if ms >= 30 {
        30
    } else if ms >= 25 {
        25
    } else {
        0
    }
}

/// Survivorship-bias-calibrated fair quantile per slot (`0.38` on Boots / Crossbow / 2H Sword /
/// Bow / Quarterstaff so unsold stale listings do not inflate fair sell-through estimates).
#[inline]
pub(crate) fn slot_fair_quantile(slot_id: u8) -> f64 {
    SurfaceSlot::from_key("", slot_id)
        .map(|s| s.spec().fair_quantile)
        .unwrap_or(0.42)
}

/// Zero-allocation stack-resident top-64 lowest-`dist2` selector for multi-dimensional Ring/Belt
/// kernel evaluation. Rejects candidates with `dist2 >= worst_dist2` in `O(1)` once filled and
/// defers `exp()` to the `<= 64` winning points only.
struct TopK64 {
    buf: [(f64, f64, f64); 64],
    len: usize,
    worst_idx: usize,
    worst_dist2: f64,
}

impl TopK64 {
    #[inline]
    fn new() -> Self {
        Self {
            buf: [(f64::INFINITY, 0.0, 0.0); 64],
            len: 0,
            worst_idx: 0,
            worst_dist2: f64::NEG_INFINITY,
        }
    }

    #[inline]
    fn push(&mut self, dist2: f64, price_div: f64, age_weight: f64) {
        if self.len < 64 {
            let idx = self.len;
            self.buf[idx] = (dist2, price_div, age_weight);
            self.len += 1;
            if dist2 > self.worst_dist2 {
                self.worst_dist2 = dist2;
                self.worst_idx = idx;
            }
            return;
        }
        if dist2 >= self.worst_dist2 {
            return;
        }
        self.buf[self.worst_idx] = (dist2, price_div, age_weight);
        let mut wi = 0usize;
        let mut wd = self.buf[0].0;
        for i in 1..64 {
            let d = self.buf[i].0;
            if d > wd {
                wd = d;
                wi = i;
            }
        }
        self.worst_idx = wi;
        self.worst_dist2 = wd;
    }

    #[inline]
    fn to_weighted(&self, out: &mut [(f64, f64); 64]) -> usize {
        for (dst, &(dist2, price_div, age_weight)) in
            out.iter_mut().zip(self.buf.iter().take(self.len))
        {
            let w = (-0.5 * dist2).exp().max(1e-5) * age_weight;
            *dst = (price_div, w);
        }
        self.len
    }
}

/// Cap any single isolated outlier listing's weight so one lone overpriced comp in a sparse
/// stratum (`len >= 3`) can NEVER claim >80% weight or push real market comps below `w_floor`:
/// - For `len >= 4`: cap at `2.5×` the 3rd-largest weight `w3`.
/// - For `len == 3`: cap at `2.5×` the 2nd-largest weight `w2` so a single overpriced listing in a
///   3-listing Amulet/slot stratum cannot monopolize 100% weight after `w_floor` filtering!
#[inline]
fn cap_single_outlier_weights(weighted: &mut [(f64, f64)]) {
    if weighted.len() < 3 {
        return;
    }
    let mut w1 = 0.0f64;
    let mut w2 = 0.0f64;
    let mut w3 = 0.0f64;
    for &(_, w) in weighted.iter() {
        if w > w1 {
            w3 = w2;
            w2 = w1;
            w1 = w;
        } else if w > w2 {
            w3 = w2;
            w2 = w;
        } else if w > w3 {
            w3 = w;
        }
    }
    let ref_w = if weighted.len() >= 4 { w3 } else { w2 };
    if ref_w > 0.0 && w1 > ref_w * 2.5 {
        let cap = ref_w * 2.5;
        for (_, w) in weighted.iter_mut() {
            if *w > cap {
                *w = cap;
            }
        }
    }
}

/// Symmetric upper-bound OOD check using precomputed `(max_proj, max_res)`: returns `true` when
/// an item's `(proj_es, eff_res)` exceeds the stratum's top comp cluster by `(proj_margin, res_margin)`.
#[inline]
fn is_upper_ood_stats(
    stats: StratumStats,
    proj_es: f64,
    eff_res: f64,
    proj_margin: f64,
    res_margin: f64,
) -> bool {
    proj_es > stats.max_proj + proj_margin || eff_res > stats.max_res + res_margin
}

/// Zero-allocation stack-sorted robust quantile on up to 64 `(price_div, weight)` samples
/// with lowball-snipe & troll-high trimming.
pub(crate) fn robust_weighted_quantiles(pts: &[(f64, f64)]) -> (f64, f64) {
    robust_weighted_quantiles_cfg(pts, false, 0.38)
}

pub(crate) fn robust_weighted_quantiles_cfg(
    pts: &[(f64, f64)],
    filter_low_weight: bool,
    fair_q: f64,
) -> (f64, f64) {
    if pts.is_empty() {
        return (0.0, 0.0);
    }
    if pts.len() == 1 {
        let p = pts[0].0;
        return (p * 0.85, p);
    }

    let mut buf = [(0.0f64, 0.0f64); 64];
    let mut n = 0usize;
    if filter_low_weight {
        let mut max_w = 0.0f64;
        for &(p, w) in pts {
            if p.is_finite() && p > 0.0 && w.is_finite() && w > 0.0 && w > max_w {
                max_w = w;
            }
        }
        if max_w <= 0.0 {
            return (0.0, 0.0);
        }
        let w_floor = max_w * 0.05;
        for &(p, w) in pts {
            if p.is_finite() && p > 0.0 && w.is_finite() && w >= w_floor {
                if n < buf.len() {
                    buf[n] = (p, w);
                    n += 1;
                } else {
                    break;
                }
            }
        }
    }
    if n < 3 {
        n = 0;
        for &(p, w) in pts {
            if p.is_finite() && p > 0.0 && w.is_finite() && w > 0.0 {
                if n < buf.len() {
                    buf[n] = (p, w);
                    n += 1;
                } else {
                    break;
                }
            }
        }
    }
    if n == 0 {
        return (0.0, 0.0);
    }
    let slice = &mut buf[..n];
    slice.sort_by(|a, b| a.0.total_cmp(&b.0));

    // 1. Protect against up to 2 lowball snipe / price-fixer outliers dragging a stratum down,
    //    ONLY when those low-priced comps are a genuine minority of kernel weight — never delete
    //    the dominant matching neighborhood just because distant expensive comps crossed w_floor!
    let raw_tot_w: f64 = slice.iter().map(|&(_, w)| w).sum();
    let mut start = 0usize;
    if raw_tot_w > 0.0 {
        let w0_frac = slice[0].1 / raw_tot_w;
        let w01_frac = (slice[0].1 + slice[1].1) / raw_tot_w;
        if n >= 6 && slice[1].0 < slice[2].0 * 0.55 && w01_frac <= 0.40 {
            start = 2;
        } else if (n >= 4
            && slice[0].0 < slice[1].0 * 0.55
            && (w0_frac <= 0.30 || (slice[0].0 < slice[1].0 * 0.20 && w0_frac <= 0.48)))
            || (n == 3 && slice[0].0 < slice[1].0 * 0.35 && w0_frac <= 0.48)
        {
            start = 1;
        }
    }
    let mut end = n;
    // 2. Drop extreme mirror/troll high outliers (> 3.0x median)
    if end - start >= 4 {
        let med_ref = if filter_low_weight {
            let sub_tot_w: f64 = slice[start..end].iter().map(|&(_, w)| w).sum();
            let mut acc_w = 0.0f64;
            let mut w_med = slice[start + (end - start) / 2].0;
            for &(p, w) in &slice[start..end] {
                acc_w += w;
                if acc_w >= 0.5 * sub_tot_w {
                    w_med = p;
                    break;
                }
            }
            w_med
        } else {
            slice[start + (end - start) / 2].0
        };
        let cap = med_ref * 3.0;
        let mut new_end = end;
        while new_end > start + 3 && slice[new_end - 1].0 > cap {
            new_end -= 1;
        }
        end = new_end;
    }

    let cleaned = &slice[start..end];
    let tot_w: f64 = cleaned.iter().map(|&(_, w)| w).sum();
    if tot_w <= 0.0 {
        let m = cleaned[cleaned.len() / 2].0;
        return (m * 0.85, m);
    }

    let w_quantile = |q: f64| -> f64 {
        let target = q * tot_w;
        let mut acc = 0.0f64;
        for i in 0..cleaned.len() {
            let (p, w) = cleaned[i];
            let next_acc = acc + w;
            if next_acc >= target {
                if i == 0 || w <= 0.0 {
                    return p;
                }
                let prev_p = cleaned[i - 1].0;
                let frac = ((target - acc) / w).clamp(0.0, 1.0);
                return prev_p + frac * (p - prev_p);
            }
            acc = next_acc;
        }
        cleaned.last().map(|x| x.0).unwrap_or(0.0)
    };

    let q_fast = if cleaned.len() >= 4 {
        w_quantile(0.25).max(cleaned[0].0 * 0.90)
    } else {
        w_quantile(0.25)
    };
    let q_fair = w_quantile(fair_q).max(q_fast);
    (q_fast, q_fair)
}

#[inline]
pub(crate) fn round_surface_div(v: f64) -> f64 {
    let clamped = v.max(0.0);
    if clamped < 0.1 {
        (clamped * 1000.0).round() * 0.001
    } else {
        (clamped * 100.0).round() * 0.01
    }
}

#[derive(Copy, Clone, Debug, Default)]
struct RingListingFast {
    l_q: f64,
    eff_minion_score: f64,
    minion_mod_count: u8,
}

/// Cache-friendly contiguous per-listing snapshot for Ring strata (zero indirect indexing into
/// `surface.listings` and zero heap allocation during `eval_ring_stratum`).
#[derive(Copy, Clone, Debug, Default)]
struct RingPointFast {
    proj_es: f64,
    eff_res: f64,
    price_div: f64,
    age_weight: f64,
    l_q: f64,
    max_life: f64,
    flat_es: f64,
    chaos_res: f64,
    ele_res: f64,
    rarity: f64,
    eff_minion_score: f64,
    minion_crit_chance: f64,
    minion_crit_damage: f64,
    minion_dmg: f64,
    minion_speed: f64,
    minion_life: f64,
    minion_mod_count: f64,
    rithva_reseff: f64,
    is_unset: bool,
}

/// Cache-friendly contiguous per-listing snapshot for Belt strata (zero indirect indexing into
/// `surface.listings` and zero heap allocation during `eval_belt_state_opt`).
#[derive(Copy, Clone, Debug, Default)]
struct BeltPointFast {
    proj_es: f64,
    price_div: f64,
    age_weight: f64,
    ele_res: f64,
    chaos_res: f64,
    charm_slots: f64,
    eff_minion_score: f64,
}

/// Precomputed `O(1)` per-stratum bounds & archetype counts (computed once in `from_surface`).
#[derive(Copy, Clone, Debug, Default)]
struct StratumStats {
    max_proj: f64,
    max_res: f64,
    breach_speed_comps: usize,
    dual_t1_comps: usize,
    dual_t1_chase_comps: usize,
    dual_chase_comps: usize,
    hi_rarity_comps: usize,
    life_es_comps: usize,
    belt_chaos_comps: usize,
    focus_caster_comps: usize,
}

/// Fast, zero-hardcoded-price Trade2 Slot Surface valuator implementing [`LeafValuator`].
pub struct LiveSurfaceValuator {
    slot_id: u8,
    pub(crate) surface_slot: Option<SurfaceSlot>,
    surface: LiveSlotSurface,
    strata: HashMap<StratumKey, Vec<CompactPoint>>,
    stratum_stats: HashMap<StratumKey, StratumStats>,
    stratum_mf: HashMap<StratumKey, Vec<MultiFeaturePoint>>,
    stratum_mf_model: HashMap<StratumKey, StratumEmpiricalModel>,
    ring_strata: HashMap<StratumKey, Vec<RingPointFast>>,
    belt_strata: HashMap<StratumKey, Vec<BeltPointFast>>,
    ring_q60_comps_all: usize,
    ring_q60_comps_minion: usize,
    ring_q40_comps_all: usize,
    ring_q40_comps_minion: usize,
    horror_discount_ratio: f64,
    one_socket_ratio: f64,
    clean_base_floor_div: f64,
    clean_base_floor_by_base: HashMap<String, f64>,
    stratum_es_slope: HashMap<StratumKey, f64>,
    stratum_res_slope: HashMap<StratumKey, f64>,
    stratum_min_es: HashMap<StratumKey, f64>,
    amulet_spirit_es_slope: HashMap<StratumKey, f64>,
    amulet_spirit_res_slope: HashMap<StratumKey, f64>,
    amulet_spirit_mf_model: HashMap<StratumKey, StratumEmpiricalModel>,
    amulet_nospirit_mf_model: HashMap<StratumKey, StratumEmpiricalModel>,
}

impl LiveSurfaceValuator {
    #[inline]
    pub(super) fn is_hybrid_gloves(&self) -> bool {
        self.surface_slot.is_some_and(SurfaceSlot::is_hybrid_gloves)
    }

    #[inline]
    pub(super) fn is_str_gloves(&self) -> bool {
        self.surface_slot.is_some_and(SurfaceSlot::is_str_gloves)
    }


    pub fn surface(&self) -> &LiveSlotSurface {
        &self.surface
    }

    pub fn clean_base_floor_div(&self) -> f64 {
        self.clean_base_floor_div
    }

    pub fn clean_base_floor_for_base(&self, base_type: &str) -> f64 {
        self.clean_base_floor_by_base
            .get(&base_type.trim().to_ascii_lowercase())
            .copied()
            .unwrap_or(self.clean_base_floor_div)
    }

    /// Live clean base floor across any top-tier base (`is_top_tier_base_name`) recorded in
    /// `clean_base_floor_by_base`.
    pub fn top_tier_clean_base_floor(&self) -> f64 {
        let mut best: Option<f64> = None;
        for (bt, &v) in &self.clean_base_floor_by_base {
            if v.is_finite() && v > 0.0 && is_top_tier_base_name(bt) {
                best = Some(best.map_or(v, |cur| cur.min(v)));
            }
        }
        best.unwrap_or(self.clean_base_floor_div)
    }

    /// Live clean base floor for a specific Sceptre implicit-skill tier (`2` = Rattling,
    /// `1` = Omen/Stoic/Clasped, `0` = Off-Meta).
    pub fn sceptre_clean_base_floor(&self, tier: u8) -> f64 {
        let mut best: Option<f64> = None;
        for (bt, &v) in &self.clean_base_floor_by_base {
            if v.is_finite() && v > 0.0 && sceptre_base_tier_from_name(bt) == tier {
                best = Some(best.map_or(v, |cur| cur.min(v)));
            }
        }
        best.unwrap_or(0.0)
    }

    /// Compute the empirical median price ratio `P(stratum_a) / P(stratum_b)` over overlapping
    /// `proj_es` bins between two populated strata (`n >= 3` each).
    pub(crate) fn empirical_stratum_ratio(
        &self,
        stratum_a: StratumKey,
        stratum_b: StratumKey,
    ) -> Option<f64> {
        let pts_a = self.strata.get(&stratum_a)?;
        let pts_b = self.strata.get(&stratum_b)?;
        if pts_a.len() < 3 || pts_b.len() < 3 {
            return None;
        }
        let a_min = pts_a.first()?.proj_es;
        let a_max = pts_a.last()?.proj_es;
        let b_min = pts_b.first()?.proj_es;
        let b_max = pts_b.last()?.proj_es;
        let span = (a_max - a_min).max(b_max - b_min).max(1.0);
        let bw = (span * 0.20).clamp(15.0, 120.0);
        let overlap_lo = a_min.max(b_min) - bw * 0.5;
        let overlap_hi = a_max.min(b_max) + bw * 0.5;
        if overlap_lo > overlap_hi {
            return None;
        }

        let mut ratios: Vec<f64> = Vec::with_capacity(pts_a.len());
        let mut b_neigh: Vec<f64> = Vec::with_capacity(pts_b.len());
        for pa in pts_a {
            if pa.proj_es < overlap_lo || pa.proj_es > overlap_hi || pa.price_div <= 0.0 {
                continue;
            }
            b_neigh.clear();
            for pb in pts_b {
                if (pb.proj_es - pa.proj_es).abs() <= bw && pb.price_div > 0.0 {
                    b_neigh.push(pb.price_div);
                }
            }
            if b_neigh.is_empty() {
                continue;
            }
            b_neigh.sort_by(|x, y| x.total_cmp(y));
            let mid = b_neigh.len() / 2;
            let ref_med = if b_neigh.len().is_multiple_of(2) {
                0.5 * (b_neigh[mid - 1] + b_neigh[mid])
            } else {
                b_neigh[mid]
            };
            if ref_med > 1e-6 {
                ratios.push(pa.price_div / ref_med);
            }
        }
        if ratios.len() < 2 {
            return None;
        }
        ratios.sort_by(|x, y| x.total_cmp(y));
        let mid = ratios.len() / 2;
        let med_ratio = if ratios.len().is_multiple_of(2) {
            0.5 * (ratios[mid - 1] + ratios[mid])
        } else {
            ratios[mid]
        };
        if med_ratio.is_finite() && med_ratio > 0.0 {
            Some(med_ratio.clamp(0.05, 20.0))
        } else {
            None
        }
    }

    pub fn horror_discount_ratio(&self) -> f64 {
        self.horror_discount_ratio
    }

    /// True if this valuator covers `(meta.slot_id, meta.sockets)` with real live strata.
    pub fn covers_item(&self, meta: &ItemMeta) -> bool {
        if meta.slot_id != self.slot_id || self.strata.is_empty() {
            return false;
        }
        let Some(slot) = self.surface_slot else {
            return false;
        };
        match slot {
            SurfaceSlot::BootsInt => meta.base_ar == 0 && meta.base_ev == 0 && meta.sockets >= 1,
            SurfaceSlot::BootsDexInt => {
                meta.base_ev > 0 && meta.base_es > 0 && meta.base_ar == 0 && meta.sockets >= 1
            }
            SurfaceSlot::GlovesStr => meta.base_ar > 0 && meta.base_ev == 0 && meta.base_es == 0,
            SurfaceSlot::GlovesStrDex => {
                meta.base_ar > 0 && meta.base_ev > 0 && meta.base_es == 0
            }
            SurfaceSlot::GlovesStrInt => {
                meta.base_ar > 0 && meta.base_ev == 0 && meta.base_es > 0 && meta.sockets >= 1
            }
            SurfaceSlot::GlovesDexInt => {
                meta.base_ev > 0 && meta.base_ar == 0 && meta.base_es > 0 && meta.sockets >= 1
            }
            SurfaceSlot::GlovesInt => meta.base_ar == 0 && meta.base_ev == 0 && meta.sockets >= 1,
            SurfaceSlot::HelmetInt | SurfaceSlot::BodyArmourInt => {
                meta.base_ar == 0 && meta.base_ev == 0
            }
            SurfaceSlot::TowerShield => meta.base_ar > 0 && meta.base_ev == 0 && meta.base_es == 0,
            SurfaceSlot::CrestShield => meta.base_ar > 0 && meta.base_es > 0 && meta.base_ev == 0,
            SurfaceSlot::Focus
            | SurfaceSlot::Amulet
            | SurfaceSlot::TwoHandSword
            | SurfaceSlot::Crossbow
            | SurfaceSlot::Sceptre
            | SurfaceSlot::Ring
            | SurfaceSlot::Belt
            | SurfaceSlot::Wand
            | SurfaceSlot::Quarterstaff
            | SurfaceSlot::Bow
            | SurfaceSlot::Quiver
            | SurfaceSlot::SapphireJewel
            | SurfaceSlot::RubyJewel
            | SurfaceSlot::EmeraldJewel => true,
        }
    }

    /// Evaluate `(fast_q25_d, fair_q_d)` within one populated stratum using local ES+Res kernel
    /// weighting, listing age decay, outlier trimming, and smooth ES-slope / Res interpolation.
    #[allow(dead_code)]
    fn eval_in_stratum(&self, key: StratumKey, proj_es: f64, eff_res: f64) -> Option<(f64, f64)> {
        self.eval_in_stratum_mf(key, proj_es, eff_res, None)
    }

    /// Zero-allocation empirical multi-feature local kernel + ridge residual evaluator within one
    /// populated stratum (`< 8 µs/leaf`). Uses [`SurfaceSlotSpec`] parameters (zero wildcard
    /// fallbacks) and, when `query_mf` is provided alongside a fitted [`StratumEmpiricalModel`]
    /// (`n >= 8`), blends orthogonal multi-feature kernel distances and bounded log-price
    /// elasticities directly learned from live Trade2 comps.
    fn eval_in_stratum_mf(
        &self,
        key: StratumKey,
        proj_es: f64,
        eff_res: f64,
        query_mf: Option<&[f32; MF_DIM]>,
    ) -> Option<(f64, f64)> {
        let slot = self.surface_slot?;
        let spec = slot.spec();
        let pts = self.strata.get(&key)?;
        if pts.is_empty() {
            return None;
        }
        let default_anchor = spec.floor_anchor;
        let min_es_anchor = *self.stratum_min_es.get(&key).unwrap_or(&default_anchor);
        if default_anchor >= 100.0
            && min_es_anchor > 100.0
            && proj_es < min_es_anchor * spec.ood_floor_ratio
        {
            // Sub-floor ES/AR/DPS (`proj_es < min_es_anchor * ood_floor_ratio`) is strictly
            // LOWER-OOD — an item weaker than the cheapest lowest-ES listings on the Live Surface
            // is NEVER worth more than those listings and MUST stay grounded on the Live Surface
            // instead of returning `None` and escaping into uncalibrated stale GBDT!
            let low_n = pts.len().min(8);
            let mut low_prices = [0.0f64; 8];
            for (dst, p) in low_prices.iter_mut().zip(pts.iter().take(low_n)) {
                *dst = p.price_div;
            }
            low_prices[..low_n].sort_by(|a, b| a.total_cmp(b));
            let low_med = low_prices[low_n / 2];
            let low_fast = low_prices[low_n / 4].min(low_med);
            if low_med <= 0.15 {
                return Some((round_surface_div(low_fast), round_surface_div(low_med)));
            }
            // Steep monotonic power decay below the stratum floor so a bricked 450 ES Body Armour
            // or 115 ES Focus decays cleanly toward vendor/chaos value without escaping to GBDT.
            let ratio = (proj_es / min_es_anchor).clamp(0.0, 1.0);
            let decay = ratio.powf(4.5);
            let q_fair = (low_med * decay).min(low_med);
            let q_fast = (low_fast * decay).min(q_fair);
            return Some((round_surface_div(q_fast), round_surface_div(q_fair)));
        }
        let is_hybrid_melee2 = matches!(
            slot,
            SurfaceSlot::GlovesDexInt | SurfaceSlot::GlovesStrInt
        ) && key.melee_skills >= 2;
        let query_es = if is_hybrid_melee2 {
            proj_es
        } else {
            match slot {
                SurfaceSlot::Ring
                | SurfaceSlot::Belt
                | SurfaceSlot::SapphireJewel
                | SurfaceSlot::RubyJewel
                | SurfaceSlot::EmeraldJewel => proj_es,
                SurfaceSlot::BootsInt
                | SurfaceSlot::BootsDexInt
                | SurfaceSlot::GlovesInt
                | SurfaceSlot::GlovesStr
                | SurfaceSlot::GlovesStrDex
                | SurfaceSlot::GlovesStrInt
                | SurfaceSlot::GlovesDexInt
                | SurfaceSlot::HelmetInt
                | SurfaceSlot::Focus
                | SurfaceSlot::TowerShield
                | SurfaceSlot::CrestShield
                | SurfaceSlot::BodyArmourInt
                | SurfaceSlot::Amulet
                | SurfaceSlot::TwoHandSword
                | SurfaceSlot::Crossbow
                | SurfaceSlot::Sceptre
                | SurfaceSlot::Wand
                | SurfaceSlot::Quarterstaff
                | SurfaceSlot::Bow
                | SurfaceSlot::Quiver => proj_es.max(min_es_anchor),
            }
        };

        let pos = pts.partition_point(|p| p.proj_es < query_es);
        let (half_frac, half_min, wide_frac, wide_min) = spec.band_ratios;
        let half_band = (query_es * half_frac).max(half_min);
        let wide_band = (query_es * wide_frac).max(wide_min);

        let (mut lo, mut hi) = if is_hybrid_melee2 {
            (0usize, pts.len())
        } else {
            let mut l = pos;
            while l > 0 && query_es - pts[l - 1].proj_es <= half_band {
                l -= 1;
            }
            let mut h = pos;
            while h < pts.len() && pts[h].proj_es - query_es <= half_band {
                h += 1;
            }
            (l, h)
        };
        if !is_hybrid_melee2 && hi - lo < 4 {
            while lo > 0 && query_es - pts[lo - 1].proj_es <= wide_band {
                lo -= 1;
            }
            while hi < pts.len() && pts[hi].proj_es - query_es <= wide_band {
                hi += 1;
            }
        }
        if !is_hybrid_melee2 && hi - lo < 4 {
            lo = pos.saturating_sub(4);
            hi = (lo + 8).min(pts.len());
            if hi - lo < 8 {
                lo = hi.saturating_sub(8);
            }
        }

        let (es_bw, es_w_scale) = if is_hybrid_melee2 {
            (110.0_f64, 0.25_f64)
        } else {
            (spec.primary_bw, 1.0_f64)
        };
        let res_bw = spec.secondary_bw;
        let res_w_scale = spec.res_w_scale;

        let (win_lo, win_hi) = if hi - lo > 64 {
            let rel_pos = pos.clamp(lo, hi);
            let mut w_lo = rel_pos.saturating_sub(32).max(lo);
            let w_hi = (w_lo + 64).min(hi);
            if w_hi - w_lo < 64 {
                w_lo = w_hi.saturating_sub(64).max(lo);
            }
            (w_lo, w_hi)
        } else {
            (lo, hi)
        };
        let slice = &pts[win_lo..win_hi];
        let slice_min_es = slice.first().map(|p| p.proj_es).unwrap_or(query_es);
        let slice_max_es = slice.last().map(|p| p.proj_es).unwrap_or(query_es);

        // Empirical multi-feature lookup (stack-only, O(1) slice, zero heap allocs).
        let mf_model_opt = if slot == SurfaceSlot::Amulet {
            if query_es >= 25.0 {
                self.amulet_spirit_mf_model
                    .get(&key)
                    .or_else(|| self.stratum_mf_model.get(&key))
            } else {
                self.amulet_nospirit_mf_model
                    .get(&key)
                    .or_else(|| self.stratum_mf_model.get(&key))
            }
        } else {
            self.stratum_mf_model.get(&key)
        };
        let mf_ctx = if spec.uses_multi_feature {
            if let (Some(q), Some(model), Some(mf_all)) =
                (query_mf, mf_model_opt, self.stratum_mf.get(&key))
            {
                if model.n_samples >= 8
                    && (model.active_mask & !1u16) != 0
                    && mf_all.len() == pts.len()
                    && (model.weight_sum_orth > 0.12 || model.beta_sum_orth > 0.03)
                {
                    Some((q, model, &mf_all[win_lo..win_hi]))
                } else {
                    None
                }
            } else {
                None
            }
        } else {
            None
        };

        let mut weighted = [(0.0f64, 0.0f64); 64];
        let mut pts_es = [0.0f64; 64];
        let mut pts_res = [0.0f64; 64];
        let mut wn = 0usize;
        let mut max_w = 0.0f64;

        if let Some((q, model, mf_slice)) = mf_ctx {
            let orth_mask = model.active_mask & !1u16;
            let eff_res_w = if model.weight_sum_orth > 0.25 {
                res_w_scale * 0.35
            } else {
                res_w_scale
            };
            for (idx, p) in slice.iter().take(64).enumerate() {
                let d_es = (p.proj_es - query_es) / es_bw;
                let d_res = if slot == SurfaceSlot::Focus && p.eff_res > eff_res {
                    (p.eff_res - eff_res) / (res_bw * 1.8)
                } else {
                    (p.eff_res - eff_res) / res_bw
                };
                let mp = &mf_slice[idx];
                let mut mf_dist2 = 0.0f64;
                let mut m = orth_mask;
                while m != 0 {
                    let j = m.trailing_zeros() as usize;
                    m &= m - 1;
                    let wj = model.weights[j] as f64;
                    if wj > 0.0 {
                        let dz = ((mp.feats[j] - q[j]) / model.scales[j]) as f64;
                        let dz_c = dz.clamp(-3.5, 3.5);
                        mf_dist2 += wj * dz_c * dz_c;
                    }
                }
                let kernel_w = (-0.5 * (es_w_scale * d_es * d_es + eff_res_w * d_res * d_res + mf_dist2))
                    .exp()
                    .max(1e-4);
                let w = kernel_w * p.age_weight;
                weighted[wn] = (p.price_div, w);
                pts_es[wn] = p.proj_es;
                pts_res[wn] = p.eff_res;
                if w > max_w {
                    max_w = w;
                }
                wn += 1;
            }
        } else {
            for p in slice.iter().take(64) {
                let d_es = (p.proj_es - query_es) / es_bw;
                let d_res = if slot == SurfaceSlot::Focus && p.eff_res > eff_res {
                    (p.eff_res - eff_res) / (res_bw * 1.8)
                } else {
                    (p.eff_res - eff_res) / res_bw
                };
                let kernel_w = (-0.5 * (es_w_scale * d_es * d_es + res_w_scale * d_res * d_res))
                    .exp()
                    .max(1e-4);
                let w = kernel_w * p.age_weight;
                weighted[wn] = (p.price_div, w);
                pts_es[wn] = p.proj_es;
                pts_res[wn] = p.eff_res;
                if w > max_w {
                    max_w = w;
                }
                wn += 1;
            }
        }

        // Cap any single isolated outlier listing's weight at 2.5x the 3rd-largest weight
        // so one lone high-priced comp in a sparse stratum cannot push the real market below
        // `w_floor` and hijack `q_fair`!
        cap_single_outlier_weights(&mut weighted[..wn]);
        max_w = 0.0;
        for &(_, w) in &weighted[..wn] {
            if w > max_w {
                max_w = w;
            }
        }

        let w_floor = max_w * 0.05;
        let mut sum_w = 0.0f64;
        let mut mean_es = 0.0f64;
        let mut mean_res = 0.0f64;
        let mut mean_mf = [0.0f64; MF_DIM];
        let mut active = [(0.0f64, 0.0f64); 64];
        let mut an = 0usize;
        for i in 0..wn {
            let w = weighted[i].1;
            if w >= w_floor {
                sum_w += w;
                mean_es += w * pts_es[i];
                mean_res += w * pts_res[i];
                if let Some((_, model, mf_slice)) = mf_ctx {
                    let mp = &mf_slice[i];
                    let mut m = model.active_mask & !1u16;
                    while m != 0 {
                        let j = m.trailing_zeros() as usize;
                        m &= m - 1;
                        if model.betas[j] > 0.0 {
                            mean_mf[j] += w * (mp.feats[j] as f64);
                        }
                    }
                }
                if an < active.len() {
                    active[an] = weighted[i];
                    an += 1;
                }
            }
        }
        if sum_w > 0.0 {
            mean_es /= sum_w;
            mean_res /= sum_w;
            if let Some((_, model, _)) = mf_ctx {
                let mut m = model.active_mask & !1u16;
                while m != 0 {
                    let j = m.trailing_zeros() as usize;
                    m &= m - 1;
                    if model.betas[j] > 0.0 {
                        mean_mf[j] /= sum_w;
                    }
                }
            }
        }

        let fair_q = spec.fair_quantile;
        let (mut q_fast, mut q_fair) = if an >= 2 {
            robust_weighted_quantiles_cfg(&active[..an], false, fair_q)
        } else {
            robust_weighted_quantiles_cfg(&weighted[..wn], true, fair_q)
        };

        let default_slope = spec.es_slope_bounds.2;
        let slope = if slot == SurfaceSlot::Amulet && query_es >= 25.0 {
            self.amulet_spirit_es_slope
                .get(&key)
                .or_else(|| self.stratum_es_slope.get(&key))
                .copied()
                .unwrap_or(default_slope)
        } else {
            *self.stratum_es_slope.get(&key).unwrap_or(&default_slope)
        };
        let (_es_delta, es_mult) = match slot {
            SurfaceSlot::Amulet => {
                let d = (query_es - mean_es).clamp(-45.0, 45.0);
                let inside_slice = query_es >= slice_min_es && query_es <= slice_max_es;
                let eff_slope = if inside_slice && d < 0.0 {
                    slope * 0.45
                } else {
                    slope
                };
                (d, (eff_slope * d).exp().clamp(0.35, 2.50))
            }
            SurfaceSlot::TwoHandSword
            | SurfaceSlot::Crossbow
            | SurfaceSlot::Bow
            | SurfaceSlot::Quarterstaff => {
                let d = (query_es - mean_es).clamp(-180.0, 220.0);
                let inside_slice = query_es >= slice_min_es && query_es <= slice_max_es;
                let eff_slope = if inside_slice && d < 0.0 {
                    slope * 0.40
                } else {
                    slope
                };
                (d, (eff_slope * d).exp().clamp(0.35, 3.00))
            }
            SurfaceSlot::Focus if query_es > slice_max_es + 30.0 => {
                let d = (query_es - mean_es).clamp(-80.0, 220.0);
                (d, (slope.max(0.007) * d).exp().clamp(0.55, 4.50))
            }
            SurfaceSlot::TowerShield | SurfaceSlot::CrestShield => {
                let d = (query_es - mean_es).clamp(-240.0, 260.0);
                let inside_slice = query_es >= slice_min_es && query_es <= slice_max_es;
                let eff_slope = if inside_slice && d < 0.0 {
                    slope * 0.35
                } else {
                    slope
                };
                (d, (eff_slope * d).exp().clamp(0.50, 2.00))
            }
            SurfaceSlot::GlovesDexInt | SurfaceSlot::GlovesStrInt if is_hybrid_melee2 => {
                let d = (query_es - mean_es).clamp(-40.0, 90.0);
                let eff_slope = slope.clamp(0.0, 0.004);
                (d, (eff_slope * d).exp().clamp(0.97, 1.25))
            }
            SurfaceSlot::BootsInt
            | SurfaceSlot::BootsDexInt
            | SurfaceSlot::GlovesInt
            | SurfaceSlot::GlovesStr
            | SurfaceSlot::GlovesStrDex
            | SurfaceSlot::GlovesStrInt
            | SurfaceSlot::GlovesDexInt
            | SurfaceSlot::HelmetInt
            | SurfaceSlot::Focus
            | SurfaceSlot::BodyArmourInt
            | SurfaceSlot::Sceptre
            | SurfaceSlot::Ring
            | SurfaceSlot::Belt
            | SurfaceSlot::Wand
            | SurfaceSlot::Quiver
            | SurfaceSlot::SapphireJewel
            | SurfaceSlot::RubyJewel
            | SurfaceSlot::EmeraldJewel => {
                let d = (query_es - mean_es).clamp(-80.0, 90.0);
                let inside_slice = query_es >= slice_min_es && query_es <= slice_max_es;
                let eff_slope = if inside_slice && d < 0.0 {
                    slope * 0.35
                } else {
                    slope
                };
                (d, (eff_slope * d).exp().clamp(0.55, 1.85))
            }
        };

        let raw_res_mult = match slot {
            SurfaceSlot::BodyArmourInt => {
                let r_slope = (*self.stratum_res_slope.get(&key).unwrap_or(&0.006)).min(0.0065);
                let res_delta = (eff_res - mean_res).clamp(-65.0, 65.0);
                (r_slope * res_delta).exp().clamp(0.65, 1.38)
            }
            SurfaceSlot::GlovesStr | SurfaceSlot::GlovesStrDex => {
                let r_slope = (*self.stratum_res_slope.get(&key).unwrap_or(&0.0055)).min(0.0055);
                let res_delta = (eff_res - mean_res).clamp(-65.0, 65.0);
                (r_slope * res_delta).exp().clamp(0.70, 1.25)
            }
            SurfaceSlot::TowerShield | SurfaceSlot::CrestShield => {
                let r_slope = (*self.stratum_res_slope.get(&key).unwrap_or(&0.0065)).min(0.0085);
                let res_delta = (eff_res - mean_res).clamp(-75.0, 95.0);
                (r_slope * res_delta).exp().clamp(0.55, 1.95)
            }
            SurfaceSlot::Amulet => {
                let r_slope = if query_es >= 25.0 {
                    self.amulet_spirit_res_slope
                        .get(&key)
                        .or_else(|| self.stratum_res_slope.get(&key))
                        .copied()
                        .unwrap_or(0.004)
                } else {
                    *self.stratum_res_slope.get(&key).unwrap_or(&0.009)
                };
                let res_delta = (eff_res - mean_res).clamp(-75.0, 85.0);
                (r_slope * res_delta).exp().clamp(0.45, 2.20)
            }
            SurfaceSlot::Focus
            | SurfaceSlot::HelmetInt
            | SurfaceSlot::TwoHandSword
            | SurfaceSlot::Crossbow
            | SurfaceSlot::Sceptre
            | SurfaceSlot::Wand
            | SurfaceSlot::Quarterstaff
            | SurfaceSlot::Bow
            | SurfaceSlot::Quiver
            | SurfaceSlot::SapphireJewel
            | SurfaceSlot::RubyJewel
            | SurfaceSlot::EmeraldJewel => {
                let r_slope = *self.stratum_res_slope.get(&key).unwrap_or(&0.009);
                let res_delta = (eff_res - mean_res).clamp(-75.0, 85.0);
                (r_slope * res_delta).exp().clamp(0.45, 2.20)
            }
            SurfaceSlot::BootsInt
            | SurfaceSlot::BootsDexInt
            | SurfaceSlot::GlovesInt
            | SurfaceSlot::GlovesStrInt
            | SurfaceSlot::GlovesDexInt
            | SurfaceSlot::Ring
            | SurfaceSlot::Belt => {
                let res_delta = (eff_res - mean_res).clamp(-55.0, 75.0);
                (1.0 + 0.0040 * res_delta).clamp(0.75, 1.35)
            }
        };

        // Bounded empirical multi-feature log-price residual adjustment (`exp(clamp(sum beta_j * dz_j, -0.45, 0.45))`).
        // Dampen scalar `raw_res_mult` when multi-feature elasticities are active to avoid double-counting.
        let (res_mult, mf_mult) = if let Some((q, model, _)) = mf_ctx
            && sum_w > 0.0
            && model.beta_sum_orth > 0.03
        {
            let mut mf_log_delta = 0.0f64;
            let mut m = model.active_mask & !1u16;
            while m != 0 {
                let j = m.trailing_zeros() as usize;
                m &= m - 1;
                let bj = model.betas[j] as f64;
                if bj > 0.0 {
                    let z_diff =
                        ((q[j] as f64 - mean_mf[j]) / (model.scales[j] as f64)).clamp(-2.5, 2.5);
                    mf_log_delta += bj * z_diff;
                }
            }
            let mf_m = mf_log_delta.clamp(-0.45, 0.45).exp();
            let damp_res = raw_res_mult.powf(0.45);
            (damp_res, mf_m)
        } else {
            (raw_res_mult, 1.0)
        };

        let low_es_mult = match slot {
            SurfaceSlot::Ring
            | SurfaceSlot::Belt
            | SurfaceSlot::SapphireJewel
            | SurfaceSlot::RubyJewel
            | SurfaceSlot::EmeraldJewel => 1.0,
            _ if proj_es < min_es_anchor && min_es_anchor > 1.0 => match slot {
                SurfaceSlot::Amulet => {
                    let has_skill = key.minion_skills > 0
                        || key.spell_skills > 0
                        || key.melee_skills > 0
                        || key.proj_skills > 0
                        || key.all_skills > 0;
                    if has_skill {
                        (proj_es / min_es_anchor).clamp(0.30, 1.0).powf(1.2)
                    } else {
                        (proj_es / min_es_anchor).clamp(0.10, 1.0).powf(2.2)
                    }
                }
                SurfaceSlot::Crossbow
                | SurfaceSlot::TwoHandSword
                | SurfaceSlot::Quarterstaff
                | SurfaceSlot::Bow => {
                    let exp = if key.has_grenade || key.proj_skills >= 5 || key.melee_skills >= 4 {
                        1.75
                    } else {
                        2.20
                    };
                    (proj_es / min_es_anchor).clamp(0.25, 1.0).powf(exp)
                }
                SurfaceSlot::GlovesDexInt | SurfaceSlot::GlovesStrInt if key.melee_skills >= 2 => {
                    1.0
                }
                SurfaceSlot::GlovesInt
                | SurfaceSlot::GlovesStr
                | SurfaceSlot::GlovesStrDex
                | SurfaceSlot::GlovesStrInt
                | SurfaceSlot::GlovesDexInt => {
                    let pow_decay = (proj_es / min_es_anchor).clamp(0.20, 1.0).powf(2.0);
                    let slope_decay = (slope.max(default_slope) * (proj_es - min_es_anchor))
                        .exp()
                        .clamp(0.15, 1.0);
                    pow_decay.min(slope_decay)
                }
                SurfaceSlot::BootsDexInt => {
                    // Hybrid EV/ES boots carrying Evasion/Life prefixes intentionally have lower ES;
                    // use a gentle curve instead of pure-INT `powf(2.5)` crushing!
                    (proj_es / min_es_anchor).clamp(0.45, 1.0).powf(1.2)
                }
                SurfaceSlot::TowerShield | SurfaceSlot::CrestShield => {
                    // Life + Block + Max Res shields trade off raw AR/ES prefixes; keep decay gentle.
                    (proj_es / min_es_anchor).clamp(0.35, 1.0).powf(1.5)
                }
                SurfaceSlot::BootsInt
                | SurfaceSlot::HelmetInt
                | SurfaceSlot::Focus
                | SurfaceSlot::BodyArmourInt
                | SurfaceSlot::Sceptre
                | SurfaceSlot::Wand
                | SurfaceSlot::Quiver => {
                    let pow_decay = (proj_es / min_es_anchor).clamp(0.20, 1.0).powf(2.5);
                    let slope_decay = (slope.max(default_slope) * (proj_es - min_es_anchor))
                        .exp()
                        .clamp(0.15, 1.0);
                    pow_decay.min(slope_decay)
                }
                SurfaceSlot::Ring
                | SurfaceSlot::Belt
                | SurfaceSlot::SapphireJewel
                | SurfaceSlot::RubyJewel
                | SurfaceSlot::EmeraldJewel => 1.0,
            },
            _ => 1.0,
        };

        let mult = es_mult * res_mult * mf_mult * low_es_mult;
        q_fast *= mult;
        q_fair *= mult;

        Some((round_surface_div(q_fast), round_surface_div(q_fair)))
    }

    /// Exhaustive per-slot dispatch from [`ExtractedStateStats`] (shared by [`LeafValuator`] and
    /// offline [`run_loocv_on_surface`]). Zero `_ =>` wildcards!
    pub(crate) fn eval_extracted_state_opt(
        &self,
        slot: SurfaceSlot,
        s: ExtractedStateStats,
        st: &CraftState,
        meta: &ItemMeta,
    ) -> Option<(f64, f64)> {
        match slot {
            SurfaceSlot::BootsInt | SurfaceSlot::BootsDexInt => {
                self.eval_boots_state(s, st, meta)
            }
            SurfaceSlot::GlovesInt
            | SurfaceSlot::GlovesStr
            | SurfaceSlot::GlovesStrDex
            | SurfaceSlot::GlovesStrInt
            | SurfaceSlot::GlovesDexInt => self.eval_gloves_state_opt(s, meta),
            SurfaceSlot::HelmetInt => self.eval_helmet_state_opt(s, meta),
            SurfaceSlot::Focus => self.eval_focus_state_opt(s),
            SurfaceSlot::TowerShield | SurfaceSlot::CrestShield => {
                self.eval_shield_state_opt(s, meta)
            }
            SurfaceSlot::BodyArmourInt => self.eval_body_state_opt(s, meta),
            SurfaceSlot::Amulet => self.eval_amulet_state_opt(s),
            SurfaceSlot::TwoHandSword => self.eval_two_hand_sword_state_opt(s, meta),
            SurfaceSlot::Crossbow => self.eval_crossbow_state_opt(s, meta),
            SurfaceSlot::Sceptre => self.eval_sceptre_state_opt(s, meta),
            SurfaceSlot::Ring => self.eval_ring_state_opt(s, meta),
            SurfaceSlot::Belt => self.eval_belt_state_opt(s),
            SurfaceSlot::Wand => self.eval_wand_state_opt(s),
            SurfaceSlot::Quarterstaff => self.eval_quarterstaff_state_opt(s, meta),
            SurfaceSlot::Bow => self.eval_bow_state_opt(s, meta),
            SurfaceSlot::Quiver => self.eval_quiver_state_opt(s),
            SurfaceSlot::SapphireJewel
            | SurfaceSlot::RubyJewel
            | SurfaceSlot::EmeraldJewel => self.eval_jewel_state_opt(s, meta),
        }
    }
}

impl LeafValuator for LiveSurfaceValuator {
    fn eval_state_checked(&self, st: &CraftState, meta: &ItemMeta) -> Option<(f64, f64)> {
        if st.is_chaos_cont() || meta.slot_id != self.slot_id {
            return Some((0.0, 0.0));
        }
        let slot = self.surface_slot?;
        let s = Self::extract_state_stats(st, meta);
        self.eval_extracted_state_opt(slot, s, st, meta)
    }

    fn eval_state(&self, st: &CraftState, meta: &ItemMeta) -> (f64, f64) {
        self.eval_state_checked(st, meta).unwrap_or((0.0, 0.0))
    }

    fn local_comp_count(&self, st: &CraftState, meta: &ItemMeta) -> Option<u32> {
        if meta.slot_id != self.slot_id {
            return None;
        }
        self.eval_state_checked(st, meta)?;
        let n = self.matching_comps(st, meta, 20).len() as u32;
        (n > 0).then_some(n)
    }

    fn base_floor_d(&self, st: &CraftState, meta: &ItemMeta) -> f64 {
        let socks = meta
            .sockets
            .max(meta.actual_sockets)
            .saturating_sub(st.eff_astrids_rune_sockets(meta));
        let q = meta.actual_quality.max(meta.quality);
        let live_floor = match self.surface_slot {
            Some(SurfaceSlot::BodyArmourInt) => {
                if is_top_tier_base(meta) && socks >= 3 && q >= 25 && meta.ilvl >= 79 {
                    self.top_tier_clean_base_floor()
                } else {
                    0.0
                }
            }
            Some(SurfaceSlot::BootsInt | SurfaceSlot::BootsDexInt) => {
                if socks >= 2 && meta.ilvl >= 82 {
                    self.clean_base_floor_div
                } else {
                    0.0
                }
            }
            Some(
                SurfaceSlot::GlovesInt
                | SurfaceSlot::GlovesStr
                | SurfaceSlot::GlovesStrDex
                | SurfaceSlot::GlovesStrInt
                | SurfaceSlot::GlovesDexInt
                | SurfaceSlot::HelmetInt
                | SurfaceSlot::TowerShield
                | SurfaceSlot::CrestShield,
            ) => {
                if socks >= 2 && meta.ilvl >= 80 {
                    self.clean_base_floor_div
                } else {
                    0.0
                }
            }
            Some(
                SurfaceSlot::TwoHandSword
                | SurfaceSlot::Crossbow
                | SurfaceSlot::Bow
                | SurfaceSlot::Quarterstaff,
            ) => {
                if socks >= 2 && meta.ilvl >= 81 {
                    self.clean_base_floor_div
                } else {
                    0.0
                }
            }
            Some(SurfaceSlot::Ring) => {
                if meta.is_breach_ring && meta.ilvl >= 82 {
                    self.clean_base_floor_div
                } else {
                    0.0
                }
            }
            Some(SurfaceSlot::Belt | SurfaceSlot::Quiver) => {
                if meta.ilvl >= 82 {
                    self.clean_base_floor_div
                } else {
                    0.0
                }
            }
            Some(SurfaceSlot::Wand) => {
                if meta.ilvl >= 81 {
                    self.clean_base_floor_div
                } else {
                    0.0
                }
            }
            Some(SurfaceSlot::Sceptre) => {
                if meta.ilvl >= 78 {
                    self.sceptre_clean_base_floor(meta.sceptre_base_tier)
                } else {
                    0.0
                }
            }
            Some(
                SurfaceSlot::Focus
                | SurfaceSlot::Amulet
                | SurfaceSlot::SapphireJewel
                | SurfaceSlot::RubyJewel
                | SurfaceSlot::EmeraldJewel,
            ) => self.clean_base_floor_div,
            None => 0.0,
        };
        crafting_base_floor_d(st, meta, live_floor)
    }

    fn uses_flags_in_eval(&self) -> bool {
        true
    }

    fn label(&self) -> &str {
        "Live Trade2 Surface"
    }
}
