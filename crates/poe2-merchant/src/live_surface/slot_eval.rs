//! Fast (`< 5µs`) outlier-resistant [`LiveSurfaceValuator`] implementing
//! [`poe2_craft_solver::LeafValuator`], with survivorship-aware `fair_q`, listing age-decay
//! weighting, per-slot multi-dimensional kernels, and symmetric OOD guards.

#![forbid(unsafe_code)]

use crate::live_surface::compute_clean_base_floors_by_base;
use crate::live_surface::parse::{
    compute_amulet_suffix_score, compute_belt_suffix_score, compute_body_suffix_score_with_eldra,
    compute_boots_suffix_score, compute_crossbow_suffix_score, compute_focus_suffix_score_detailed,
    compute_gloves_suffix_score, compute_helmet_suffix_score, compute_quiver_scores,
    compute_ring_suffix_score, compute_str_gloves_suffix_score,
    compute_two_hand_sword_suffix_score,
};
use crate::live_surface::types::{
    LIVE_SURFACE_SCHEMA_VERSION, LiveSlotSurface, SLOT_TWO_HAND_SWORD, StratumSummary,
    SurfaceCompMatch, SurfaceListing, is_hybrid_gloves_slot, is_str_gloves_slot,
    listing_age_weight,
};
use poe2_craft_solver::state::{
    CraftState, FAM_ALL_RES, FAM_ATK_SPEED, FAM_BOW_PROJ_DMG, FAM_CAST_SPEED, FAM_CHARM_SLOTS,
    FAM_CRAFTED_CHASE, FAM_CRIT_CHANCE, FAM_CRIT_MULTI, FAM_DEAD_P, FAM_DEAD_S, FAM_DESEC_CB,
    FAM_DESEC_RES_T1, FAM_DESEC_S, FAM_ELDRA_S, FAM_ES_RECHARGE, FAM_FLAT_ATK, FAM_FLAT_ELE,
    FAM_FLAT_ES, FAM_GOOD_CHAOS_RES, FAM_GOOD_INT, FAM_GOOD_LIFE, FAM_GOOD_MANA, FAM_GOOD_RARITY,
    FAM_GOOD_RES, FAM_GOOD_RES_T1, FAM_GOOD_SPIRIT, FAM_MELEE_LVL, FAM_MINION, FAM_MS, FAM_PCT_ES,
    FAM_PHYS_PCT, FAM_PROJ_LVL, FAM_SPELL_DMG, FAM_SPELL_LVL, FLG_CRAFTED, FLG_DESEC,
    FLG_FM_VEILED, FLG_FRAC, FLG_VEILED, ItemMeta, LeafValuator, MINION_KIND_CRIT_CHANCE,
    MINION_KIND_CRIT_DAMAGE, MINION_KIND_DMG, MINION_KIND_LIFE, MINION_KIND_NONE,
    MINION_KIND_SPEED, SCEPTRE_TIER_META, SCEPTRE_TIER_RATTLING, SLOT_AMULET, SLOT_BELT, SLOT_BODY,
    SLOT_BOOTS, SLOT_BOW, SLOT_CROSSBOW, SLOT_FOCUS, SLOT_GLOVES, SLOT_HELMET, SLOT_JEWEL,
    SLOT_QUARTERSTAFF, SLOT_QUIVER, SLOT_RING, SLOT_SCEPTRE, SLOT_WAND, crafting_base_floor_d,
    mod_fam, mod_flags, mod_ilvl, mod_side, mod_tier, mod_val, projected_defences, projected_es,
    sceptre_base_tier_from_name, slot_key_to_id,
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
    pub(crate) spirit_tier: u8,
    pub(crate) has_grenade: bool,
    pub(crate) eff_res: f64,
    pub(crate) ele_res: f64,
    pub(crate) rarity: f64,
    pub(crate) chaos_res: f64,
    pub(crate) max_life: f64,
    pub(crate) flat_es: f64,
    pub(crate) charm_slots: u8,
    pub(crate) cast_speed: f64,
    pub(crate) atk_speed: f64,
    pub(crate) spell_crit_chance: f64,
    pub(crate) spell_crit_damage: f64,
    pub(crate) crit_score: f64,
    pub(crate) crit_multi: f64,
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
    pub(crate) has_melee_splash: bool,
    pub(crate) has_max_quality_20: bool,
    pub(crate) eff_quality: u8,
    pub(crate) rithva_reseff: f64,
    pub(crate) has_sevira: bool,
    #[allow(dead_code)]
    pub(crate) has_eldra_cull: bool,
    pub(crate) has_eldra_focus: bool,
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
    match slot_id {
        SLOT_FOCUS => 0.46,
        SLOT_AMULET => 0.42,
        SLOT_BOOTS | SLOT_CROSSBOW | SLOT_TWO_HAND_SWORD | SLOT_BOW | SLOT_QUARTERSTAFF => 0.38,
        _ => 0.42,
    }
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

/// Cap any single isolated outlier listing's weight at `2.5×` the 3rd-largest weight when `>= 4`
/// comps exist, preventing a single sparse outlier (e.g. one `10d` Life+Crit ring among 22 `1c`
/// 0-Life Crit rings) from claiming >80% weight or dropping the real market below `w_floor`.
#[inline]
fn cap_single_outlier_weights(weighted: &mut [(f64, f64)]) {
    if weighted.len() < 4 {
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
    if w3 > 0.0 && w1 > w3 * 2.5 {
        let cap = w3 * 2.5;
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

    // 1. Protect against up to 2 lowball snipe / price-fixer outliers dragging a stratum down!
    let mut start = 0usize;
    if n >= 6 && slice[1].0 < slice[2].0 * 0.55 {
        start = 2;
    } else if (n >= 4 && slice[0].0 < slice[1].0 * 0.55)
        || (n == 3 && slice[0].0 < slice[1].0 * 0.35)
    {
        start = 1;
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

fn listing_eff_score_for_slot(l: &SurfaceListing, slot_id: u8, slot_key: &str) -> f64 {
    match slot_id {
        SLOT_FOCUS => compute_focus_suffix_score_detailed(
            l.minion_skills,
            l.ele_res,
            l.chaos_res,
            l.int_attr,
            l.es_recharge,
            l.cast_speed,
            l.spell_crit_chance,
            l.spell_crit_damage,
            l.crit_score,
            l.more_spell_dmg,
        ),
        SLOT_GLOVES => {
            if is_str_gloves_slot(slot_id, slot_key) {
                compute_str_gloves_suffix_score(
                    l.max_life,
                    l.ele_res,
                    l.chaos_res,
                    l.int_attr,
                    l.rarity,
                    l.atk_speed,
                    l.crit_score,
                    l.flat_atk_dmg,
                    l.has_eldra_cull,
                )
            } else {
                compute_gloves_suffix_score(
                    l.ele_res,
                    l.chaos_res,
                    l.int_attr,
                    l.rarity,
                    l.atk_speed,
                    l.cast_speed,
                    l.crit_score,
                    l.melee_skills,
                    l.flat_atk_dmg,
                ) + if l.has_eldra_cull { 30.0 } else { 0.0 }
            }
        }
        SLOT_HELMET => compute_helmet_suffix_score(
            l.ele_res,
            l.chaos_res,
            l.int_attr,
            l.rarity,
            l.es_recharge,
        ),
        SLOT_BOOTS => compute_boots_suffix_score(
            l.ele_res,
            l.chaos_res,
            l.int_attr,
            l.rarity,
            l.has_cbf,
            l.has_cb_imm,
        ),
        SLOT_BODY => compute_body_suffix_score_with_eldra(
            l.ele_res,
            l.chaos_res,
            l.int_attr,
            l.es_recharge,
            l.has_cb_imm,
            l.has_cbf,
        ),
        SLOT_AMULET => l.eff_res_score.max(compute_amulet_suffix_score(
            0.0,
            l.ele_res,
            l.chaos_res,
            l.int_attr,
            l.rarity,
            l.cast_speed,
            l.crit_score,
            0.0,
        )),
        SLOT_TWO_HAND_SWORD => l.eff_res_score.max(compute_two_hand_sword_suffix_score(
            l.atk_speed,
            l.crit_score,
            l.int_attr,
            l.flat_atk_dmg,
            l.more_spell_dmg,
        )),
        SLOT_CROSSBOW => l.eff_res_score.max(compute_crossbow_suffix_score(
            l.atk_speed,
            l.crit_score,
            l.int_attr,
            l.flat_atk_dmg,
            l.more_spell_dmg,
        )),
        _ => l.eff_res_score,
    }
}

fn listing_to_comp_match(l: &SurfaceListing, slot_id: u8, slot_key: &str) -> SurfaceCompMatch {
    let proj_es = if slot_id == SLOT_AMULET {
        l.spirit.max(l.proj_es)
    } else {
        l.proj_es
    };
    SurfaceCompMatch {
        id: l.id.clone(),
        name: l.name.clone(),
        base_type: l.base_type.clone(),
        price_div: l.price_div,
        price_label: l.price_label.clone(),
        proj_es,
        listed_es: l.listed_es,
        ms: l.ms,
        has_horror: l.has_horror,
        sockets: l.sockets,
        minion_skills: l.minion_skills,
        spell_skills: l.spell_skills,
        eff_res_score: (listing_eff_score_for_slot(l, slot_id, slot_key) * 10.0).round() * 0.1,
        key_stats: l.key_stats.clone(),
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
    surface: LiveSlotSurface,
    strata: HashMap<StratumKey, Vec<CompactPoint>>,
    stratum_stats: HashMap<StratumKey, StratumStats>,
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
}

impl LiveSurfaceValuator {
    #[inline]
    fn is_hybrid_gloves(&self) -> bool {
        is_hybrid_gloves_slot(self.slot_id, &self.surface.slot_key)
    }

    #[inline]
    fn is_str_gloves(&self) -> bool {
        is_str_gloves_slot(self.slot_id, &self.surface.slot_key)
    }

    /// Build a fast valuator from a warmed [`LiveSlotSurface`].
    pub fn from_surface(mut surface: LiveSlotSurface) -> Self {
        let slot_id = surface.slot_id;
        if slot_id == SLOT_RING {
            for l in &mut surface.listings {
                if l.minion_crit_chance <= 0.0 {
                    l.minion_crit_chance = l.effective_minion_crit_chance();
                }
                if l.minion_crit_damage <= 0.0 {
                    l.minion_crit_damage = l.effective_minion_crit_damage();
                }
                if l.minion_dmg > 0.0
                    && l.key_stats.to_ascii_lowercase().contains("if you")
                {
                    // Cached conditional Amanamu Desecrated prefix (`Minions deal X% increased
                    // Damage if you've Hit Recently`) is NOT unrollable native Breach Minion Damage!
                    l.minion_dmg = 0.0;
                }
                if l.minion_dmg <= 0.0
                    && !l.key_stats.to_ascii_lowercase().contains("if you")
                {
                    l.minion_dmg = l.effective_minion_dmg();
                }
                if l.minion_speed <= 0.0 {
                    l.minion_speed = l.effective_minion_speed();
                }
                if l.minion_life <= 0.0 {
                    l.minion_life = l.effective_minion_life();
                }
                let min_cnt = l.minion_mod_count();
                let prev_ms = l.minion_score;
                let new_base = l.minion_crit_chance * 2.2
                    + l.minion_crit_damage * 2.8
                    + l.minion_dmg * 2.4
                    + l.minion_speed * 8.5
                    + l.minion_life * 1.6;
                let extra_ms = (l.minion_score - new_base).max(0.0);
                let recomp_ms = new_base + extra_ms;
                if recomp_ms > l.minion_score {
                    l.minion_score = recomp_ms;
                }
                // Project un-catalyzed (Q0) uncorrupted >= 2-Minion-mod Rings onto the cheap
                // Q20 (or Q40 for Breach / +20% max quality) Skeletal Catalyst scale so Q0
                // listings and Q0 evaluated items live on the exact same Q20/Q40 scale.
                if !l.corrupted && l.quality == 0 && min_cnt >= 2 {
                    let is_breach_l = l.base_type.to_ascii_lowercase().contains("breach ring");
                    let target_q = if is_breach_l && l.has_max_quality_20 {
                        60.0
                    } else if is_breach_l || l.has_max_quality_20 {
                        40.0
                    } else {
                        20.0
                    };
                    let mult = 1.0 + target_q * 0.01;
                    l.minion_dmg = (l.minion_dmg * mult).floor();
                    l.minion_speed = (l.minion_speed * mult).floor();
                    l.minion_crit_chance = (l.minion_crit_chance * mult).floor();
                    l.minion_crit_damage = (l.minion_crit_damage * mult).floor();
                    l.minion_life = (l.minion_life * mult).floor();
                    l.minion_score = l.minion_crit_chance * 2.2
                        + l.minion_crit_damage * 2.8
                        + l.minion_dmg * 2.4
                        + l.minion_speed * 8.5
                        + l.minion_life * 1.6
                        + (extra_ms * mult).floor();
                }
                let delta_ms = (l.minion_score - prev_ms).max(0.0);
                if delta_ms > 0.0 {
                    l.proj_es = (l.proj_es + delta_ms * 0.9).round();
                    l.eff_res_score = ((l.eff_res_score + delta_ms) * 10.0).round() * 0.1;
                    l.more_spell_dmg = l.more_spell_dmg.max(l.minion_score);
                }
            }
        }
        let is_hyb_gloves = is_hybrid_gloves_slot(slot_id, &surface.slot_key);
        let is_str_gloves = is_str_gloves_slot(slot_id, &surface.slot_key);

        // Reference epoch for listing age-decay weighting:
        // Prefer `surface.fetched_at_epoch_s`; otherwise use max `indexed_utc_secs` across listings
        // so deterministic offline fixtures with `fetched_at_epoch_s == 0` still apply relative age decay.
        let ref_epoch_s: i64 = if surface.fetched_at_epoch_s > 0 {
            surface.fetched_at_epoch_s as i64
        } else {
            surface
                .listings
                .iter()
                .filter_map(SurfaceListing::effective_indexed_utc_secs)
                .max()
                .unwrap_or(0)
        };

        let mut strata: HashMap<StratumKey, Vec<CompactPoint>> = HashMap::new();
        let mut base_prices: Vec<(f64, f64)> = Vec::new();

        for (idx, l) in surface.listings.iter().enumerate() {
            if l.corrupted || !l.price_div.is_finite() || l.price_div <= 0.0 {
                continue;
            }
            let age_w = listing_age_weight(l.effective_indexed_utc_secs(), ref_epoch_s);
            let eff_res = listing_eff_score_for_slot(l, slot_id, &surface.slot_key);
            match slot_id {
                SLOT_BOOTS => {
                    if !l.fractured
                        && !l.crafted
                        && l.ilvl >= 82
                        && l.sockets >= 2
                        && (l.source_query == "s2_i82_base_floor" || l.ms < 25)
                    {
                        base_prices.push((l.price_div, age_w));
                    }
                    let ms_tier = bucket_ms(l.ms);
                    if ms_tier > 0 && l.proj_es >= 100.0 {
                        let key = StratumKey {
                            sockets: l.sockets.min(2),
                            ms_tier,
                            has_horror: l.has_horror,
                            ..Default::default()
                        };
                        strata.entry(key).or_default().push(CompactPoint {
                            proj_es: l.proj_es,
                            eff_res,
                            price_div: l.price_div,
                            age_weight: age_w,
                            crafted: l.crafted,
                            fractured: l.fractured,
                            listing_idx: idx,
                        });
                    }
                }
                SLOT_GLOVES if is_str_gloves => {
                    if !l.fractured
                        && !l.crafted
                        && !l.has_horror
                        && l.ilvl >= 80
                        && l.sockets >= 2
                        && (l.source_query == "gstr_2s_i80_base"
                            || (l.melee_skills < 2 && l.proj_es < 260.0))
                    {
                        base_prices.push((l.price_div, age_w));
                    }
                    if l.proj_es >= 80.0 || l.melee_skills >= 2 || l.has_horror {
                        let key = StratumKey {
                            sockets: l.sockets.clamp(1, 2),
                            melee_skills: l.melee_skills.min(2),
                            has_horror: l.has_horror,
                            ..Default::default()
                        };
                        strata.entry(key).or_default().push(CompactPoint {
                            proj_es: l.proj_es,
                            eff_res,
                            price_div: l.price_div,
                            age_weight: age_w,
                            crafted: l.crafted,
                            fractured: l.fractured,
                            listing_idx: idx,
                        });
                    }
                }
                SLOT_GLOVES => {
                    let base_es_cap = if is_hyb_gloves { 65.0 } else { 115.0 };
                    let min_stratum_es = if is_hyb_gloves { 35.0 } else { 55.0 };
                    if !l.fractured
                        && !l.crafted
                        && !l.has_horror
                        && l.ilvl >= 80
                        && l.sockets >= 2
                        && (l.source_query == "g2_i80_base_floor"
                            || l.source_query == "g2_hyb_i80_base_floor"
                            || l.proj_es < base_es_cap)
                    {
                        base_prices.push((l.price_div, age_w));
                    }
                    if l.proj_es >= min_stratum_es {
                        let key = StratumKey {
                            sockets: l.sockets.clamp(1, 2),
                            has_horror: l.has_horror,
                            ..Default::default()
                        };
                        strata.entry(key).or_default().push(CompactPoint {
                            proj_es: l.proj_es,
                            eff_res,
                            price_div: l.price_div,
                            age_weight: age_w,
                            crafted: l.crafted,
                            fractured: l.fractured,
                            listing_idx: idx,
                        });
                    }
                }
                SLOT_HELMET => {
                    if !l.fractured
                        && !l.crafted
                        && l.ilvl >= 80
                        && l.sockets >= 2
                        && (l.source_query == "h_2s_i80_base" || l.proj_es < 220.0)
                    {
                        base_prices.push((l.price_div, age_w));
                    }
                    if l.proj_es >= 180.0 {
                        let key = StratumKey {
                            sockets: l.sockets.clamp(1, 2),
                            minion_skills: l.minion_skills.min(2),
                            ..Default::default()
                        };
                        strata.entry(key).or_default().push(CompactPoint {
                            proj_es: l.proj_es,
                            eff_res,
                            price_div: l.price_div,
                            age_weight: age_w,
                            crafted: l.crafted,
                            fractured: l.fractured,
                            listing_idx: idx,
                        });
                    }
                }
                SLOT_FOCUS if l.proj_es >= 100.0 => {
                    let key = StratumKey {
                        minion_skills: l.minion_skills.min(2),
                        spell_skills: l.spell_skills.min(2),
                        has_eldra: l.has_eldra_focus,
                        ..Default::default()
                    };
                    strata.entry(key).or_default().push(CompactPoint {
                        proj_es: l.proj_es,
                        eff_res,
                        price_div: l.price_div,
                        age_weight: age_w,
                        crafted: l.crafted,
                        fractured: l.fractured,
                        listing_idx: idx,
                    });
                }
                SLOT_BODY => {
                    if !l.fractured
                        && !l.crafted
                        && l.ilvl >= 79
                        && l.sockets >= 3
                        && l.quality >= 25
                        && is_top_tier_base_name(&l.base_type)
                        && (l.source_query == "b_3s_q25_base" || l.proj_es < 300.0)
                    {
                        base_prices.push((l.price_div, age_w));
                    }
                    if l.proj_es >= 500.0 {
                        let key = StratumKey {
                            sockets: l.sockets.clamp(2, 3),
                            spirit_tier: bucket_spirit(l.spirit),
                            base_tier: body_base_tier_from_name(&l.base_type),
                            ..Default::default()
                        };
                        strata.entry(key).or_default().push(CompactPoint {
                            proj_es: l.proj_es,
                            eff_res,
                            price_div: l.price_div,
                            age_weight: age_w,
                            crafted: l.crafted,
                            fractured: l.fractured,
                            listing_idx: idx,
                        });
                    }
                }
                SLOT_AMULET => {
                    let has_any_skill = l.minion_skills > 0
                        || l.spell_skills > 0
                        || l.melee_skills > 0
                        || l.proj_skills > 0;
                    let rarity_tier = if !has_any_skill
                        && (l.rarity >= 30.0
                            || l.source_query == "a_gold_rarity_spirit"
                            || l.source_query == "a_rarity_spirit_chaos")
                    {
                        1
                    } else {
                        0
                    };
                    let key = StratumKey {
                        minion_skills: l.minion_skills.min(4),
                        spell_skills: l.spell_skills.min(4),
                        melee_skills: l.melee_skills.min(4),
                        proj_skills: l.proj_skills.min(4),
                        base_tier: rarity_tier,
                        ..Default::default()
                    };
                    strata.entry(key).or_default().push(CompactPoint {
                        proj_es: l.spirit.max(l.proj_es),
                        eff_res,
                        price_div: l.price_div,
                        age_weight: age_w,
                        crafted: l.crafted,
                        fractured: l.fractured,
                        listing_idx: idx,
                    });
                }
                SLOT_TWO_HAND_SWORD => {
                    if !l.fractured
                        && !l.crafted
                        && l.ilvl >= 82
                        && l.sockets >= 2
                        && l.source_query == "tws_2s_pdps700_base"
                        && l.proj_es < 350.0
                    {
                        base_prices.push((l.price_div, age_w));
                    }
                    if l.proj_es >= 350.0 {
                        let key = StratumKey {
                            sockets: l.sockets.clamp(2, 3),
                            melee_skills: bucket_sword_skill(l.melee_skills),
                            ..Default::default()
                        };
                        strata.entry(key).or_default().push(CompactPoint {
                            proj_es: l.proj_es,
                            eff_res,
                            price_div: l.price_div,
                            age_weight: age_w,
                            crafted: l.crafted,
                            fractured: l.fractured,
                            listing_idx: idx,
                        });
                    }
                }
                SLOT_CROSSBOW => {
                    if !l.fractured
                        && !l.crafted
                        && l.ilvl >= 81
                        && l.sockets >= 2
                        && l.source_query == "xb_2s_i81_base"
                        && l.proj_es < 300.0
                    {
                        base_prices.push((l.price_div, age_w));
                    }
                    if l.proj_es >= 300.0 {
                        let key = StratumKey {
                            sockets: l.sockets.clamp(1, 2),
                            proj_skills: bucket_xbow_proj(l.proj_skills),
                            has_grenade: l.has_grenade_mod(),
                            ..Default::default()
                        };
                        strata.entry(key).or_default().push(CompactPoint {
                            proj_es: l.proj_es,
                            eff_res,
                            price_div: l.price_div,
                            age_weight: age_w,
                            crafted: l.crafted,
                            fractured: l.fractured,
                            listing_idx: idx,
                        });
                    }
                }
                SLOT_SCEPTRE => {
                    let bt = sceptre_base_tier_from_name(&l.base_type);
                    if !l.fractured
                        && !l.crafted
                        && l.ilvl >= 78
                        && l.minion_skills < 3
                        && l.proj_es < 140.0
                        && (l.source_query == "sc_i78_base"
                            || l.source_query == "sc_rattling_i78_base")
                    {
                        base_prices.push((l.price_div, age_w));
                    }
                    let key = StratumKey {
                        minion_skills: l.minion_skills.min(4),
                        base_tier: bt,
                        ..Default::default()
                    };
                    strata.entry(key).or_default().push(CompactPoint {
                        proj_es: l.proj_es.max(l.spirit),
                        eff_res,
                        price_div: l.price_div,
                        age_weight: age_w,
                        crafted: l.crafted,
                        fractured: l.fractured,
                        listing_idx: idx,
                    });
                }
                SLOT_RING => {
                    if l.source_query == "rg_breach_base" {
                        if !l.fractured && !l.crafted && l.ilvl >= 82 {
                            base_prices.push((l.price_div, age_w));
                        }
                        continue;
                    }
                    let key = StratumKey {
                        base_tier: ring_base_tier_from_name(&l.base_type),
                        minion_skills: u8::from(l.has_minion_ring_mod()),
                        spirit_tier: u8::from(l.has_rithva_mod()),
                        ..Default::default()
                    };
                    strata.entry(key).or_default().push(CompactPoint {
                        proj_es: l.proj_es,
                        eff_res,
                        price_div: l.price_div,
                        age_weight: age_w,
                        crafted: l.crafted,
                        fractured: l.fractured,
                        listing_idx: idx,
                    });
                }
                SLOT_BELT => {
                    if l.source_query == "bl_i82_base" {
                        if !l.fractured && !l.crafted && l.ilvl >= 82 {
                            base_prices.push((l.price_div, age_w));
                        }
                        continue;
                    }
                    let key = StratumKey {
                        minion_skills: u8::from(l.has_minion_belt_mod()),
                        spirit_tier: u8::from(l.has_sevira_belt_mod()),
                        ..Default::default()
                    };
                    strata.entry(key).or_default().push(CompactPoint {
                        proj_es: l.proj_es,
                        eff_res,
                        price_div: l.price_div,
                        age_weight: age_w,
                        crafted: l.crafted,
                        fractured: l.fractured,
                        listing_idx: idx,
                    });
                }
                SLOT_WAND => {
                    if !l.fractured && !l.crafted && l.ilvl >= 81 && l.source_query == "wd_i81_base"
                    {
                        base_prices.push((l.price_div, age_w));
                    }
                    let key = StratumKey {
                        spell_skills: l.spell_skills.min(5),
                        ..Default::default()
                    };
                    strata.entry(key).or_default().push(CompactPoint {
                        proj_es: l.proj_es,
                        eff_res,
                        price_div: l.price_div,
                        age_weight: age_w,
                        crafted: l.crafted,
                        fractured: l.fractured,
                        listing_idx: idx,
                    });
                }
                SLOT_QUARTERSTAFF => {
                    if !l.fractured
                        && !l.crafted
                        && l.ilvl >= 82
                        && l.sockets >= 2
                        && l.source_query == "qs_2s_i82_base"
                    {
                        base_prices.push((l.price_div, age_w));
                    }
                    if l.proj_es >= 300.0 {
                        let key = StratumKey {
                            sockets: l.sockets.clamp(1, 3),
                            ..Default::default()
                        };
                        strata.entry(key).or_default().push(CompactPoint {
                            proj_es: l.proj_es,
                            eff_res,
                            price_div: l.price_div,
                            age_weight: age_w,
                            crafted: l.crafted,
                            fractured: l.fractured,
                            listing_idx: idx,
                        });
                    }
                }
                SLOT_BOW => {
                    if !l.fractured
                        && !l.crafted
                        && l.ilvl >= 82
                        && l.sockets >= 2
                        && l.source_query == "bw_2s_i82_base"
                    {
                        base_prices.push((l.price_div, age_w));
                    }
                    if l.proj_es >= 250.0 {
                        let key = StratumKey {
                            sockets: l.sockets.clamp(1, 2),
                            proj_skills: if l.proj_skills >= 4 { 4 } else { 0 },
                            ..Default::default()
                        };
                        strata.entry(key).or_default().push(CompactPoint {
                            proj_es: l.proj_es,
                            eff_res,
                            price_div: l.price_div,
                            age_weight: age_w,
                            crafted: l.crafted,
                            fractured: l.fractured,
                            listing_idx: idx,
                        });
                    }
                }
                SLOT_QUIVER => {
                    if !l.fractured && !l.crafted && l.ilvl >= 82 && l.source_query == "qv_i82_base"
                    {
                        base_prices.push((l.price_div, age_w));
                    }
                    let key = StratumKey {
                        proj_skills: l.proj_skills.min(1),
                        has_grenade: l.has_ulaman_quiver_mod(),
                        ..Default::default()
                    };
                    strata.entry(key).or_default().push(CompactPoint {
                        proj_es: l.proj_es,
                        eff_res,
                        price_div: l.price_div,
                        age_weight: age_w,
                        crafted: l.crafted,
                        fractured: l.fractured,
                        listing_idx: idx,
                    });
                }
                SLOT_JEWEL => {
                    let key = StratumKey {
                        base_tier: jewel_base_tier_from_name(&l.base_type),
                        ..Default::default()
                    };
                    strata.entry(key).or_default().push(CompactPoint {
                        proj_es: l.proj_es,
                        eff_res,
                        price_div: l.price_div,
                        age_weight: age_w,
                        crafted: l.crafted,
                        fractured: l.fractured,
                        listing_idx: idx,
                    });
                }
                _ => {}
            }
        }

        let mut stratum_es_slope: HashMap<StratumKey, f64> = HashMap::new();
        let mut stratum_res_slope: HashMap<StratumKey, f64> = HashMap::new();
        let mut stratum_min_es: HashMap<StratumKey, f64> = HashMap::new();

        for (key, pts) in &mut strata {
            pts.sort_by(|a, b| a.proj_es.total_cmp(&b.proj_es));
            if !pts.is_empty() {
                let lo_idx = 1usize.min(pts.len() - 1);
                let floor_anchor = match slot_id {
                    SLOT_GLOVES => {
                        if is_str_gloves {
                            120.0
                        } else if is_hyb_gloves {
                            45.0
                        } else {
                            75.0
                        }
                    }
                    SLOT_FOCUS => 160.0,
                    SLOT_HELMET => 220.0,
                    SLOT_BODY => 600.0,
                    SLOT_AMULET
                    | SLOT_RING
                    | SLOT_BELT
                    | SLOT_WAND
                    | SLOT_QUIVER
                    | SLOT_JEWEL => 0.0,
                    SLOT_SCEPTRE => 100.0,
                    SLOT_TWO_HAND_SWORD => 450.0,
                    SLOT_QUARTERSTAFF => 400.0,
                    SLOT_CROSSBOW | SLOT_BOW => 350.0,
                    _ => 150.0,
                };
                stratum_min_es.insert(*key, pts[lo_idx].proj_es.max(floor_anchor));
            }
            let (min_es_slope, max_es_slope, default_es_slope, min_d_es) = match slot_id {
                SLOT_FOCUS => (0.002, 0.018, 0.006, 20.0),
                SLOT_HELMET => (0.002, 0.020, 0.006, 20.0),
                SLOT_BODY => (0.002, 0.024, 0.006, 20.0),
                SLOT_AMULET => (0.008, 0.065, 0.028, 12.0),
                SLOT_SCEPTRE => (0.008, 0.055, 0.022, 12.0),
                SLOT_TWO_HAND_SWORD => (0.002, 0.018, 0.007, 40.0),
                SLOT_CROSSBOW => (0.002, 0.020, 0.008, 40.0),
                _ => (0.002, 0.015, 0.006, 20.0),
            };
            if pts.len() >= 8 {
                let third = pts.len() / 3;
                let lo_es: f64 =
                    pts[..third].iter().map(|p| p.proj_es).sum::<f64>() / (third as f64);
                let hi_es: f64 = pts[pts.len() - third..]
                    .iter()
                    .map(|p| p.proj_es)
                    .sum::<f64>()
                    / (third as f64);
                let lo_pw: Vec<(f64, f64)> = pts[..third]
                    .iter()
                    .map(|p| (p.price_div, p.age_weight))
                    .collect();
                let hi_pw: Vec<(f64, f64)> = pts[pts.len() - third..]
                    .iter()
                    .map(|p| (p.price_div, p.age_weight))
                    .collect();
                let (_, lo_p) = robust_weighted_quantiles(&lo_pw);
                let (_, hi_p) = robust_weighted_quantiles(&hi_pw);
                let d_es = (hi_es - lo_es).max(min_d_es);
                if lo_p > 0.05 && hi_p > lo_p {
                    let slope = ((hi_p / lo_p).ln() / d_es).clamp(min_es_slope, max_es_slope);
                    stratum_es_slope.insert(*key, slope);
                } else {
                    stratum_es_slope.insert(*key, default_es_slope);
                }
            } else {
                stratum_es_slope.insert(*key, default_es_slope);
            }

            if matches!(
                slot_id,
                SLOT_FOCUS
                    | SLOT_BODY
                    | SLOT_HELMET
                    | SLOT_AMULET
                    | SLOT_TWO_HAND_SWORD
                    | SLOT_CROSSBOW
                    | SLOT_SCEPTRE
            ) || is_str_gloves
            {
                if pts.len() >= 10 {
                    let mut hi_slice: Vec<CompactPoint> = pts[pts.len() / 2..].to_vec();
                    hi_slice.sort_by(|a, b| a.eff_res.total_cmp(&b.eff_res));
                    let half = (hi_slice.len() / 2).max(3);
                    let lo_r: f64 =
                        hi_slice[..half].iter().map(|p| p.eff_res).sum::<f64>() / (half as f64);
                    let hi_r: f64 = hi_slice[hi_slice.len() - half..]
                        .iter()
                        .map(|p| p.eff_res)
                        .sum::<f64>()
                        / (half as f64);
                    let lo_pw: Vec<(f64, f64)> = hi_slice[..half]
                        .iter()
                        .map(|p| (p.price_div, p.age_weight))
                        .collect();
                    let hi_pw: Vec<(f64, f64)> = hi_slice[hi_slice.len() - half..]
                        .iter()
                        .map(|p| (p.price_div, p.age_weight))
                        .collect();
                    let (_, lo_p) = robust_weighted_quantiles(&lo_pw);
                    let (_, hi_p) = robust_weighted_quantiles(&hi_pw);
                    let d_r = (hi_r - lo_r).max(25.0);
                    if lo_p > 0.05 && hi_p > lo_p {
                        let r_slope = ((hi_p / lo_p).ln() / d_r).clamp(0.004, 0.015);
                        stratum_res_slope.insert(*key, r_slope);
                    } else {
                        stratum_res_slope.insert(*key, 0.009);
                    }
                } else {
                    stratum_res_slope.insert(*key, 0.009);
                }
            }
        }

        let clean_base_floor_div = if !base_prices.is_empty() {
            let (q22, _) = robust_weighted_quantiles(&base_prices);
            q22.max(0.05)
        } else {
            0.0
        };

        let horror_discount_ratio = match slot_id {
            SLOT_BOOTS => {
                let k_h = StratumKey {
                    sockets: 2,
                    ms_tier: 35,
                    has_horror: true,
                    ..Default::default()
                };
                let k_nh = StratumKey {
                    has_horror: false,
                    ..k_h
                };
                match (strata.get(&k_h), strata.get(&k_nh)) {
                    (Some(h_pts), Some(nh_pts)) if h_pts.len() >= 4 && nh_pts.len() >= 4 => {
                        let h_mid: Vec<(f64, f64)> = h_pts
                            .iter()
                            .filter(|p| (185.0..=260.0).contains(&p.proj_es))
                            .map(|p| (p.price_div, p.age_weight))
                            .collect();
                        let nh_mid: Vec<(f64, f64)> = nh_pts
                            .iter()
                            .filter(|p| (185.0..=260.0).contains(&p.proj_es))
                            .map(|p| (p.price_div, p.age_weight))
                            .collect();
                        let (_, hp) = robust_weighted_quantiles(if h_mid.len() >= 3 {
                            &h_mid
                        } else {
                            &[]
                        });
                        let (_, nhp) = robust_weighted_quantiles(if nh_mid.len() >= 3 {
                            &nh_mid
                        } else {
                            &[]
                        });
                        if hp > 0.5 && nhp > 0.1 {
                            (nhp / hp).clamp(0.30, 0.72)
                        } else {
                            0.50
                        }
                    }
                    _ => 0.50,
                }
            }
            SLOT_GLOVES if !is_str_gloves => {
                let k_h = StratumKey {
                    sockets: 2,
                    has_horror: true,
                    ..Default::default()
                };
                let k_nh = StratumKey {
                    has_horror: false,
                    ..k_h
                };
                let (h_lo, h_hi) = if is_hyb_gloves {
                    (65.0, 170.0)
                } else {
                    (140.0, 300.0)
                };
                match (strata.get(&k_h), strata.get(&k_nh)) {
                    (Some(h_pts), Some(nh_pts)) if h_pts.len() >= 4 && nh_pts.len() >= 4 => {
                        let h_mid: Vec<(f64, f64)> = h_pts
                            .iter()
                            .filter(|p| (h_lo..=h_hi).contains(&p.proj_es))
                            .map(|p| (p.price_div, p.age_weight))
                            .collect();
                        let nh_mid: Vec<(f64, f64)> = nh_pts
                            .iter()
                            .filter(|p| (h_lo..=h_hi).contains(&p.proj_es))
                            .map(|p| (p.price_div, p.age_weight))
                            .collect();
                        let (_, hp) = robust_weighted_quantiles(if h_mid.len() >= 3 {
                            &h_mid
                        } else {
                            &[]
                        });
                        let (_, nhp) = robust_weighted_quantiles(if nh_mid.len() >= 3 {
                            &nh_mid
                        } else {
                            &[]
                        });
                        if hp > 0.5 && nhp > 0.1 {
                            (nhp / hp).clamp(0.15, 0.62)
                        } else {
                            0.35
                        }
                    }
                    _ => 0.35,
                }
            }
            _ => 1.0,
        };

        let one_socket_ratio = if slot_id == SLOT_GLOVES && !is_str_gloves {
            let k2 = StratumKey {
                sockets: 2,
                ..Default::default()
            };
            let k1 = StratumKey {
                sockets: 1,
                ..Default::default()
            };
            let (s1_lo, s1_hi) = if is_hyb_gloves {
                (65.0, 150.0)
            } else {
                (120.0, 260.0)
            };
            match (strata.get(&k2), strata.get(&k1)) {
                (Some(p2), Some(p1)) if p2.len() >= 4 && p1.len() >= 4 => {
                    let s2: Vec<(f64, f64)> = p2
                        .iter()
                        .filter(|p| (s1_lo..=s1_hi).contains(&p.proj_es))
                        .map(|p| (p.price_div, p.age_weight))
                        .collect();
                    let s1: Vec<(f64, f64)> = p1
                        .iter()
                        .filter(|p| (s1_lo..=s1_hi).contains(&p.proj_es))
                        .map(|p| (p.price_div, p.age_weight))
                        .collect();
                    let (_, v2) = robust_weighted_quantiles(if s2.len() >= 3 { &s2 } else { &[] });
                    let (_, v1) = robust_weighted_quantiles(if s1.len() >= 3 { &s1 } else { &[] });
                    if v2 > 0.2 && v1 > 0.05 {
                        (v1 / v2).clamp(0.20, 0.75)
                    } else {
                        0.45
                    }
                }
                _ => 0.45,
            }
        } else {
            1.0
        };

        let mut clean_base_floor_by_base =
            compute_clean_base_floors_by_base(slot_id, &surface.slot_key, &surface.listings);
        for (bt, v) in &surface.clean_base_floor_by_base {
            if v.is_finite() && *v > 0.0 {
                clean_base_floor_by_base
                    .entry(bt.trim().to_ascii_lowercase())
                    .or_insert(*v);
            }
        }

        let mut ring_q60_comps_all = 0usize;
        let mut ring_q60_comps_minion = 0usize;
        let mut ring_q40_comps_all = 0usize;
        let mut ring_q40_comps_minion = 0usize;

        let ring_fast: Vec<RingListingFast> = if slot_id == SLOT_RING {
            surface
                .listings
                .iter()
                .map(|l| {
                    let is_breach = l.base_type.to_ascii_lowercase().contains("breach ring");
                    let cap_q = if is_breach && l.has_max_quality_20 {
                        60.0
                    } else if is_breach || l.has_max_quality_20 {
                        40.0
                    } else {
                        20.0
                    };
                    let l_q = if l.corrupted {
                        if l.quality > 0 { l.quality as f64 } else { 20.0 }
                    } else {
                        (l.quality as f64).max(cap_q)
                    };
                    if !l.corrupted {
                        let is_q60 = l.quality >= 50 || (is_breach && l.has_max_quality_20);
                        let is_q40 = l.quality >= 35 || l.has_max_quality_20 || is_breach;
                        let is_min = if is_q60 || is_q40 {
                            l.has_minion_ring_mod()
                        } else {
                            false
                        };
                        if is_q60 {
                            ring_q60_comps_all += 1;
                            if is_min {
                                ring_q60_comps_minion += 1;
                            }
                        }
                        if is_q40 {
                            ring_q40_comps_all += 1;
                            if is_min {
                                ring_q40_comps_minion += 1;
                            }
                        }
                    }
                    RingListingFast {
                        l_q,
                        eff_minion_score: l.effective_minion_score(),
                        minion_mod_count: l.minion_mod_count(),
                    }
                })
                .collect()
        } else {
            Vec::new()
        };

        let mut stratum_stats: HashMap<StratumKey, StratumStats> =
            HashMap::with_capacity(strata.len());
        let mut ring_strata: HashMap<StratumKey, Vec<RingPointFast>> = if slot_id == SLOT_RING {
            HashMap::with_capacity(strata.len())
        } else {
            HashMap::new()
        };
        let mut belt_strata: HashMap<StratumKey, Vec<BeltPointFast>> = if slot_id == SLOT_BELT {
            HashMap::with_capacity(strata.len())
        } else {
            HashMap::new()
        };

        for (key, pts) in &strata {
            let max_proj = pts.last().map(|p| p.proj_es).unwrap_or(0.0);
            let mut max_res = 0.0f64;
            let mut st = StratumStats {
                max_proj,
                ..Default::default()
            };
            for p in pts {
                if p.eff_res > max_res {
                    max_res = p.eff_res;
                }
                let l = &surface.listings[p.listing_idx];
                match slot_id {
                    SLOT_RING => {
                        let rf = ring_fast[p.listing_idx];
                        if l.minion_speed >= 6.0
                            && rf.minion_mod_count >= 3
                            && (l.minion_dmg >= 16.0
                                || l.minion_crit_chance >= 28.0
                                || l.minion_crit_damage >= 18.0)
                        {
                            st.breach_speed_comps += 1;
                        }
                        if l.minion_crit_chance >= 34.0 && l.minion_crit_damage >= 23.0 {
                            st.dual_t1_comps += 1;
                            if l.rarity >= 12.0 || l.minion_dmg >= 12.0 {
                                st.dual_t1_chase_comps += 1;
                            }
                        }
                        if l.minion_crit_chance >= 28.0
                            && l.minion_crit_damage >= 18.0
                            && (l.rarity >= 12.0 || l.minion_dmg >= 12.0)
                        {
                            st.dual_chase_comps += 1;
                        }
                        if l.rarity >= 22.0 {
                            st.hi_rarity_comps += 1;
                        }
                        if l.max_life >= 45.0
                            && (l.flat_es >= 15.0 || l.ele_res + l.chaos_res >= 60.0)
                        {
                            st.life_es_comps += 1;
                        }
                    }
                    SLOT_BELT if l.chaos_res >= 12.0 => {
                        st.belt_chaos_comps += 1;
                    }
                    SLOT_FOCUS
                        if l.cast_speed >= 12.0
                            || l.spell_crit_chance >= 35.0
                            || l.spell_crit_damage >= 18.0
                            || l.crit_score >= 40.0 =>
                    {
                        st.focus_caster_comps += 1;
                    }
                    _ => {}
                }
            }
            st.max_res = max_res;
            stratum_stats.insert(*key, st);

            if slot_id == SLOT_RING {
                let mut rpts = Vec::with_capacity(pts.len());
                for p in pts {
                    let l = &surface.listings[p.listing_idx];
                    let rf = ring_fast[p.listing_idx];
                    rpts.push(RingPointFast {
                        proj_es: p.proj_es,
                        eff_res: p.eff_res,
                        price_div: p.price_div,
                        age_weight: p.age_weight,
                        l_q: rf.l_q,
                        max_life: l.max_life,
                        flat_es: l.flat_es,
                        chaos_res: l.chaos_res,
                        ele_res: l.ele_res,
                        rarity: l.rarity,
                        eff_minion_score: rf.eff_minion_score,
                        minion_crit_chance: l.minion_crit_chance,
                        minion_crit_damage: l.minion_crit_damage,
                        minion_dmg: l.minion_dmg,
                        minion_speed: l.minion_speed,
                        minion_life: l.minion_life,
                        minion_mod_count: rf.minion_mod_count as f64,
                        rithva_reseff: l.rithva_reseff,
                    });
                }
                ring_strata.insert(*key, rpts);
            } else if slot_id == SLOT_BELT {
                let mut bpts = Vec::with_capacity(pts.len());
                for p in pts {
                    let l = &surface.listings[p.listing_idx];
                    bpts.push(BeltPointFast {
                        proj_es: p.proj_es,
                        price_div: p.price_div,
                        age_weight: p.age_weight,
                        ele_res: l.ele_res,
                        chaos_res: l.chaos_res,
                        charm_slots: l.charm_slots as f64,
                        eff_minion_score: l.effective_minion_score(),
                    });
                }
                belt_strata.insert(*key, bpts);
            }
        }

        Self {
            slot_id,
            surface,
            strata,
            stratum_stats,
            ring_strata,
            belt_strata,
            ring_q60_comps_all,
            ring_q60_comps_minion,
            ring_q40_comps_all,
            ring_q40_comps_minion,
            horror_discount_ratio,
            one_socket_ratio,
            clean_base_floor_div,
            clean_base_floor_by_base,
            stratum_es_slope,
            stratum_res_slope,
            stratum_min_es,
        }
    }

    /// Pure in-memory constructor for unit tests (zero disk/network I/O).
    pub fn from_listings(slot_key: &str, listings: Vec<SurfaceListing>) -> Self {
        let slot_id = slot_key_to_id(slot_key);
        let by_base = compute_clean_base_floors_by_base(slot_id, slot_key, &listings);
        let surface = LiveSlotSurface {
            schema_version: LIVE_SURFACE_SCHEMA_VERSION,
            league: "Test".into(),
            slot_key: slot_key.to_string(),
            slot_id,
            fetched_at_utc: String::new(),
            fetched_at_epoch_s: 0,
            chaos_per_div: 22.5,
            ex_per_div: 250.0,
            queries: Vec::new(),
            listings,
            clean_base_floor_by_base: by_base,
            complete: true,
            missing_tags_count: 0,
        };
        Self::from_surface(surface)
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
        match self.slot_id {
            SLOT_BOOTS => meta.base_ar == 0 && meta.base_ev == 0 && meta.sockets >= 1,
            SLOT_GLOVES => {
                if self.is_str_gloves() {
                    meta.base_ar > 0 && meta.base_ev == 0 && meta.base_es == 0
                } else if self.surface.slot_key.eq_ignore_ascii_case("Gloves (STR/INT)") {
                    meta.base_ar > 0 && meta.base_ev == 0 && meta.base_es > 0 && meta.sockets >= 1
                } else if self.surface.slot_key.eq_ignore_ascii_case("Gloves (DEX/INT)") {
                    meta.base_ev > 0 && meta.base_ar == 0 && meta.base_es > 0 && meta.sockets >= 1
                } else {
                    meta.base_ar == 0 && meta.base_ev == 0 && meta.sockets >= 1
                }
            }
            SLOT_HELMET => meta.base_ar == 0 && meta.base_ev == 0,
            SLOT_FOCUS => true,
            SLOT_BODY => meta.base_ar == 0 && meta.base_ev == 0,
            SLOT_AMULET
            | SLOT_TWO_HAND_SWORD
            | SLOT_CROSSBOW
            | SLOT_SCEPTRE
            | SLOT_RING
            | SLOT_BELT
            | SLOT_WAND
            | SLOT_QUARTERSTAFF
            | SLOT_BOW
            | SLOT_QUIVER
            | SLOT_JEWEL => true,
            _ => false,
        }
    }

    /// Summarize all populated strata in this surface for terminal diagnostics.
    pub fn strata_summaries(&self) -> Vec<StratumSummary> {
        let mut keys: Vec<StratumKey> = self.strata.keys().copied().collect();
        keys.sort_by_key(|k| {
            (
                std::cmp::Reverse(k.base_tier),
                std::cmp::Reverse(k.minion_skills),
                std::cmp::Reverse(k.spell_skills),
                std::cmp::Reverse(k.melee_skills),
                std::cmp::Reverse(k.proj_skills),
                std::cmp::Reverse(k.spirit_tier),
                std::cmp::Reverse(k.sockets),
                std::cmp::Reverse(k.ms_tier),
                std::cmp::Reverse(k.has_horror),
                std::cmp::Reverse(k.has_grenade),
            )
        });
        let mut out = Vec::with_capacity(keys.len());
        for k in keys {
            let pts = &self.strata[&k];
            if pts.is_empty() {
                continue;
            }
            let pw: Vec<(f64, f64)> = pts.iter().map(|p| (p.price_div, p.age_weight)).collect();
            let (q25, med) = robust_weighted_quantiles(&pw);
            let label = match self.slot_id {
                SLOT_BOOTS => {
                    let h_tag = if k.has_horror { "Horror" } else { "NO-Horror" };
                    format!("{}S · {}% MS · {}", k.sockets, k.ms_tier, h_tag)
                }
                SLOT_GLOVES if self.is_str_gloves() => {
                    let h_tag = if k.has_horror { " · Horror" } else { "" };
                    let m_tag = if k.melee_skills > 0 {
                        format!(" · +{} Melee", k.melee_skills)
                    } else {
                        String::new()
                    };
                    format!("{}S STR{m_tag}{h_tag}", k.sockets)
                }
                SLOT_GLOVES => {
                    let h_tag = if k.has_horror { "Horror" } else { "NO-Horror" };
                    format!("{}S · {}", k.sockets, h_tag)
                }
                SLOT_HELMET => match k.minion_skills {
                    m if m > 0 => format!("{}S · +{m} Minion", k.sockets),
                    _ => format!("{}S · Pure ES (0 Minion)", k.sockets),
                },
                SLOT_FOCUS => {
                    let base = match (k.minion_skills, k.spell_skills) {
                        (m, s) if m > 0 && s > 0 => format!("+{m} Minion · +{s} Spell"),
                        (m, 0) if m > 0 => format!("+{m} Minion"),
                        (0, s) if s > 0 => format!("+{s} Spell"),
                        _ => "Pure ES (0 Skill)".into(),
                    };
                    if k.has_eldra {
                        format!("{base} · Eldra")
                    } else {
                        base
                    }
                }
                SLOT_BODY => {
                    let b_tag = if k.base_tier >= 2 {
                        "Top Base"
                    } else {
                        "Mid Base"
                    };
                    let sp_tag = match k.spirit_tier {
                        2 => "55+ Spirit",
                        1 => "45-54 Spirit",
                        _ => "No Spirit",
                    };
                    format!("{}S · {b_tag} · {sp_tag}", k.sockets.max(2))
                }
                SLOT_AMULET => {
                    let mut parts: Vec<String> = Vec::new();
                    if k.minion_skills > 0 {
                        parts.push(format!("+{} Minion", k.minion_skills));
                    }
                    if k.spell_skills > 0 {
                        parts.push(format!("+{} Spell", k.spell_skills));
                    }
                    if k.melee_skills > 0 {
                        parts.push(format!("+{} Melee", k.melee_skills));
                    }
                    if k.proj_skills > 0 {
                        parts.push(format!("+{} Proj", k.proj_skills));
                    }
                    if parts.is_empty() {
                        if k.base_tier >= 1 {
                            "0 Skill (High Rarity + Spirit)".into()
                        } else {
                            "0 Skill (Spirit)".into()
                        }
                    } else {
                        parts.join(" · ")
                    }
                }
                SLOT_TWO_HAND_SWORD => match k.melee_skills {
                    4.. => format!("{}S · +4-5 Melee", k.sockets),
                    3 => format!("{}S · +3 Attack/Melee", k.sockets),
                    _ => format!("{}S · Pure pDPS", k.sockets),
                },
                SLOT_CROSSBOW => {
                    let g_tag = if k.has_grenade { " · Grenade" } else { "" };
                    match k.proj_skills {
                        5.. => format!("{}S · +5 Proj{g_tag}", k.sockets),
                        3..=4 => format!("{}S · +3-4 Proj{g_tag}", k.sockets),
                        _ => format!("{}S · Pure DPS{g_tag}", k.sockets),
                    }
                }
                SLOT_SCEPTRE => {
                    let b_tag = match k.base_tier {
                        SCEPTRE_TIER_RATTLING => "Rattling",
                        SCEPTRE_TIER_META => "Omen/Stoic/Clasped",
                        _ => "Off-Meta",
                    };
                    match k.minion_skills {
                        m if m > 0 => format!("{b_tag} · +{m} Minion · Spirit"),
                        _ => format!("{b_tag} · 0 Minion · Spirit"),
                    }
                }
                SLOT_RING => {
                    let base = match k.base_tier {
                        2 => "Breach Ring",
                        1 => "Mnemonic/Unset Ring",
                        _ => "Standard Ring",
                    };
                    match (k.minion_skills > 0, k.spirit_tier > 0) {
                        (true, true) => format!("{base} (Minion + Rithva)"),
                        (true, false) => format!("{base} (Minion)"),
                        (false, true) => format!("{base} (Rithva)"),
                        (false, false) => base.into(),
                    }
                }
                SLOT_BELT => match (k.minion_skills > 0, k.spirit_tier > 0) {
                    (true, true) => "Belt (Minion + Sevira)".into(),
                    (true, false) => "Belt (Minion)".into(),
                    (false, true) => "Belt (Sevira)".into(),
                    (false, false) => "Belt (Life + Res)".into(),
                },
                SLOT_WAND => match k.spell_skills {
                    sp if sp > 0 => format!("+{sp} Spell Wand"),
                    _ => "0 Spell Wand".into(),
                },
                SLOT_QUARTERSTAFF => format!("{}S Quarterstaff", k.sockets.max(1)),
                SLOT_BOW => match k.proj_skills {
                    4.. => format!("{}S · +4+ Proj Bow", k.sockets.max(1)),
                    _ => format!("{}S · Pure DPS Bow", k.sockets.max(1)),
                },
                SLOT_QUIVER => match (k.has_grenade, k.proj_skills) {
                    (true, p) if p > 0 => format!("Ulaman +{p} Proj Quiver"),
                    (true, _) => "Ulaman Quiver".into(),
                    (false, p) if p > 0 => format!("+{p} Proj Quiver"),
                    _ => "0 Proj Quiver".into(),
                },
                SLOT_JEWEL => match k.base_tier {
                    1 => "Ruby Jewel".into(),
                    2 => "Emerald Jewel".into(),
                    _ => "Sapphire Jewel".into(),
                },
                _ => format!("{}S", k.sockets),
            };
            out.push(StratumSummary {
                label,
                count: pts.len(),
                min_es: pts.first().map(|p| p.proj_es.round() as i32).unwrap_or(0),
                max_es: pts.last().map(|p| p.proj_es.round() as i32).unwrap_or(0),
                q25_div: (q25 * 100.0).round() * 0.01,
                median_div: (med * 100.0).round() * 0.01,
            });
        }
        out
    }

    /// Extract normalized slot-aware stats from a solver `CraftState` + `ItemMeta`.
    #[inline]
    pub(crate) fn extract_state_stats(st: &CraftState, meta: &ItemMeta) -> ExtractedStateStats {
        let has_horror = st.has_horror();
        let flg = st.flags_union();
        let fractured = meta.fractured_item || (flg & FLG_FRAC) != 0;
        let crafted = (flg & FLG_CRAFTED) != 0;
        let desecrated = (flg & (FLG_DESEC | FLG_VEILED)) != 0;
        let fm_veiled = (flg & FLG_FM_VEILED) != 0;
        let is_str_gloves =
            meta.slot_id == SLOT_GLOVES && meta.base_ar > 0 && meta.base_es == 0 && meta.base_ev == 0;

        let mut ms = 0u8;
        let mut minion_skills = 0u8;
        let mut spell_skills = 0u8;
        let mut melee_skills = 0u8;
        let mut proj_skills = 0u8;
        let mut pct_max_es = 0.0f64;
        let mut flat_es = 0.0f64;
        let mut ele_res = 0.0f64;
        let mut chaos_res = 0.0f64;
        let mut int_attr = 0.0f64;
        let mut rarity = 0.0f64;
        let mut cast_speed = 0.0f64;
        let mut atk_speed = 0.0f64;
        let mut es_recharge = 0.0f64;
        let mut spell_crit_chance = 0.0f64;
        let mut spell_crit_damage = 0.0f64;
        let mut crit_score = 0.0f64;
        let mut crit_multi = 0.0f64;
        let mut more_spell_dmg = 0.0f64;
        let mut flat_atk_dmg = 0.0f64;
        let mut bow_proj_dmg = 0.0f64;
        let mut proj_speed = 0.0f64;
        let mut weapon_extra_dmg = 0.0f64;
        let mut spirit = 0.0f64;
        let mut max_life = 0.0f64;
        let mut max_mana = 0.0f64;
        let mut charm_slots = meta.charm_slots as f64;
        let mut has_cbf = false;
        let mut has_cb = false;
        let mut has_life_as_es = false;
        let mut has_eldra_cull = false;
        let mut has_eldra_focus = false;
        let mut has_sevira = false;
        let mut has_max_quality_20 = false;
        let mut rithva_reseff = 0.0f64;
        let is_weapon_surface = matches!(
            meta.slot_id,
            SLOT_TWO_HAND_SWORD | SLOT_CROSSBOW | SLOT_BOW | SLOT_QUARTERSTAFF
        );

        // Dynamically sum unscaled Minion mod scores for root mods STILL present in `st`
        // (and record which `st.mods[i]` indices were already accounted for by root minion scores
        // so dynamically rolled Ring Minion mods during Expectimax rollouts are added cleanly
        // without double-counting!).
        let mut minion_score = 0.0f64;
        let mut minion_crit_chance = 0.0f64;
        let mut minion_crit_damage = 0.0f64;
        let mut minion_dmg = 0.0f64;
        let mut minion_speed = 0.0f64;
        let mut minion_life = 0.0f64;
        let mut minion_extra_score = 0.0f64;
        let mut minion_mod_count = 0u8;
        let mut has_melee_splash = false;
        let mut root_minion_matched = [false; 8];
        let mut root_minion_kind = [MINION_KIND_NONE; 8];
        let st_len = (st.len as usize).min(st.mods.len());
        let st_slice = &st.mods[..st_len];
        for (ri, &(root_tok, score)) in meta.root_mod_minion_scores.iter().enumerate() {
            if score <= 0.0 || root_tok == 0 {
                continue;
            }
            let r_side = mod_side(root_tok);
            let r_fam = mod_fam(root_tok);
            let r_val = mod_val(root_tok);
            let is_dead_fam = r_fam == FAM_DEAD_P || r_fam == FAM_DEAD_S;
            let found_pos = st_slice
                .iter()
                .enumerate()
                .find_map(|(idx, &m)| {
                    (idx < root_minion_matched.len() && !root_minion_matched[idx] && m == root_tok)
                        .then_some(idx)
                })
                .or_else(|| {
                    st_slice.iter().enumerate().find_map(|(idx, &m)| {
                        if idx < root_minion_matched.len()
                            && !root_minion_matched[idx]
                            && mod_side(m) == r_side
                            && mod_fam(m) == r_fam
                            && mod_val(m) == r_val
                            && (!is_dead_fam
                                || (mod_tier(m) == mod_tier(root_tok)
                                    && mod_ilvl(m) == mod_ilvl(root_tok)))
                        {
                            Some(idx)
                        } else {
                            None
                        }
                    })
                });
            if let Some(pos) = found_pos {
                root_minion_matched[pos] = true;
                minion_mod_count = minion_mod_count.saturating_add(1);
                let (kind, raw_val) = meta.root_mod_minion_stats[ri];
                root_minion_kind[pos] = kind;
                let rv = raw_val as f64;
                match kind {
                    MINION_KIND_CRIT_CHANCE if rv > 0.0 => {
                        minion_crit_chance += rv;
                        minion_score += rv * 2.2;
                    }
                    MINION_KIND_CRIT_DAMAGE if rv > 0.0 => {
                        minion_crit_damage += rv;
                        minion_score += rv * 2.8;
                    }
                    MINION_KIND_DMG if rv > 0.0 => {
                        minion_dmg += rv;
                        minion_score += rv * 2.4;
                    }
                    MINION_KIND_SPEED if rv > 0.0 => {
                        minion_speed += rv;
                        minion_score += rv * 8.5;
                    }
                    MINION_KIND_LIFE if rv > 0.0 => {
                        minion_life += rv;
                        minion_score += rv * 1.6;
                    }
                    _ => {
                        minion_score += score as f64;
                        minion_extra_score += score as f64;
                    }
                }
                if meta.has_melee_splash && r_fam == FAM_CRAFTED_CHASE {
                    has_melee_splash = true;
                }
            }
        }

        for i in 0..st_len {
            let m = st.mods[i];
            let f = mod_fam(m);
            let s = mod_side(m);
            let v = mod_val(m) as f64;
            let is_root_minion = i < root_minion_matched.len() && root_minion_matched[i];
            let rm_kind = if i < root_minion_kind.len() {
                root_minion_kind[i]
            } else {
                MINION_KIND_NONE
            };
            match f {
                FAM_MS => {
                    if meta.slot_id == SLOT_QUIVER {
                        proj_speed += v;
                    } else {
                        ms = ms.max(mod_val(m).min(60) as u8);
                    }
                }
                FAM_MINION => {
                    minion_skills = minion_skills.max((mod_val(m).min(5) as u8).max(1));
                    if meta.slot_id == SLOT_RING && !is_root_minion {
                        minion_score += v.max(1.0) * 30.0;
                    }
                }
                FAM_SPELL_LVL => spell_skills = spell_skills.max((mod_val(m).min(5) as u8).max(1)),
                FAM_MELEE_LVL => melee_skills = melee_skills.max((mod_val(m).min(5) as u8).max(1)),
                FAM_PROJ_LVL => proj_skills = proj_skills.max((mod_val(m).min(5) as u8).max(1)),
                FAM_PCT_ES => pct_max_es += v,
                FAM_FLAT_ES => flat_es += v,
                FAM_GOOD_LIFE => max_life += v,
                FAM_GOOD_MANA => max_mana += v,
                FAM_CHARM_SLOTS => charm_slots += v,
                FAM_GOOD_RES | FAM_GOOD_RES_T1 | FAM_DESEC_RES_T1 | FAM_ALL_RES => ele_res += v,
                FAM_GOOD_CHAOS_RES => chaos_res += v,
                FAM_DESEC_S => {
                    let rv = if v > 0.0 { v } else { 15.0 };
                    ele_res += rv;
                    chaos_res += rv;
                }
                FAM_GOOD_INT => int_attr += if v > 0.0 { v } else { 28.0 },
                FAM_GOOD_SPIRIT => spirit += v,
                FAM_GOOD_RARITY => rarity += v,
                FAM_CAST_SPEED => cast_speed += v,
                FAM_ATK_SPEED => {
                    if meta.slot_id == SLOT_RING
                        && (rm_kind == MINION_KIND_SPEED || (v > 0.0 && v <= 4.0))
                    {
                        // Minion Attack & Cast Speed on Ring (stored at 0.2x in CraftState)
                        if rm_kind != MINION_KIND_SPEED {
                            let real_spd = v / 0.2;
                            minion_speed += real_spd;
                            if !is_root_minion {
                                minion_score += real_spd * 8.5;
                                minion_mod_count = minion_mod_count.saturating_add(1);
                            }
                        }
                    } else {
                        atk_speed += v;
                    }
                }
                FAM_ES_RECHARGE => es_recharge += v,
                FAM_CRIT_CHANCE => {
                    if meta.slot_id == SLOT_RING {
                        if rm_kind != MINION_KIND_CRIT_CHANCE && v > 0.0 {
                            // Minion Crit Chance on Ring is stored at 0.2x in CraftState
                            let real_cc = v / 0.2;
                            minion_crit_chance += real_cc;
                            if !is_root_minion {
                                minion_score += real_cc * 2.2;
                                minion_mod_count = minion_mod_count.saturating_add(1);
                            }
                        }
                    } else {
                        if meta.slot_id == SLOT_FOCUS {
                            spell_crit_chance += v;
                        }
                        crit_score += v;
                    }
                }
                FAM_CRIT_MULTI => {
                    if meta.slot_id == SLOT_RING {
                        if rm_kind != MINION_KIND_CRIT_DAMAGE && v > 0.0 {
                            // Minion Crit Damage Bonus on Ring is stored at 0.2x in CraftState
                            let real_cd = v / 0.2;
                            minion_crit_damage += real_cd;
                            if !is_root_minion {
                                minion_score += real_cd * 2.8;
                                minion_mod_count = minion_mod_count.saturating_add(1);
                            }
                        }
                    } else {
                        if meta.slot_id == SLOT_FOCUS {
                            spell_crit_damage += v;
                        }
                        crit_multi += v;
                        crit_score += v;
                    }
                }
                FAM_SPELL_DMG if s == 0 || meta.slot_id == SLOT_JEWEL => {
                    more_spell_dmg += v;
                    if is_weapon_surface {
                        weapon_extra_dmg += v;
                    }
                }
                FAM_FLAT_ATK | FAM_FLAT_ELE => flat_atk_dmg += v,
                FAM_BOW_PROJ_DMG => {
                    bow_proj_dmg += v;
                    // On Ring, native Breach `Minions deal X% increased Damage` (unconditional,
                    // non-Desecrated) is stored in `FAM_BOW_PROJ_DMG` at `0.35x`. By contrast, the
                    // Amanamu Desecrated Prefix (`Omen of the Liege`, `FLG_DESEC`) is conditional
                    // (`if you've Hit Recently`) and MUST NOT inflate `minion_dmg` / `minion_mod_count`
                    // as if it were an unrollable native Breach Minion Damage drop!
                    if meta.slot_id == SLOT_RING && rm_kind != MINION_KIND_DMG && v > 0.0 {
                        let real_mdmg = v / 0.35;
                        let is_desec_cond = (mod_flags(m) & FLG_DESEC) != 0;
                        if is_desec_cond {
                            if !is_root_minion {
                                minion_score += real_mdmg * 1.2;
                            }
                        } else {
                            minion_dmg += real_mdmg;
                            if !is_root_minion {
                                minion_score += real_mdmg * 2.4;
                                minion_mod_count = minion_mod_count.saturating_add(1);
                            }
                        }
                    }
                }
                FAM_PHYS_PCT if matches!(meta.slot_id, SLOT_QUIVER | SLOT_JEWEL) => {
                    bow_proj_dmg += v;
                }
                FAM_CRAFTED_CHASE => {
                    if matches!(meta.slot_id, SLOT_RING | SLOT_AMULET) && mod_val(m) >= 15 {
                        // `Essence of the Breach` (`+20% to Maximum Quality`)
                        has_max_quality_20 = true;
                    } else if meta.slot_id == SLOT_BELT {
                        has_melee_splash = true;
                        if !is_root_minion {
                            minion_score += 55.0;
                        }
                    }
                }
                FAM_ELDRA_S => match meta.slot_id {
                    SLOT_RING => {
                        if mod_val(m) == 2 {
                            // `Bloodvial of Rithva` (`(5-10)% increased Reservation Efficiency of Skills`)
                            rithva_reseff = rithva_reseff.max(7.5);
                        } else if v > 2.0 {
                            // Mana Cost Efficiency on Ring
                            cast_speed += v * 0.5;
                        }
                    }
                    SLOT_BELT => {
                        // `Bloodvial of Sevira` (`RingBonuses` / `Mage's Legacy` / `Purity of ...`)
                        has_sevira = true;
                    }
                    SLOT_GLOVES => {
                        // `Bloodvial of Eldra` (`Critical Strikes have Culling Strike`)
                        has_eldra_cull = true;
                    }
                    SLOT_FOCUS => {
                        // PoE2 1.0.1 `Bloodvial of Eldra` on Focus (`20–30% CDR`,
                        // `75–100% reduced Critical Damage Bonus`, or `+1 Summoned Totems`).
                        has_eldra_focus = true;
                    }
                    SLOT_BODY => {
                        // `Bloodvial of Eldra` (`Gain (5-10)% of maximum Life as Extra maximum ES`)
                        // Note: `Withering Presence` / `Heart of Ice` / `Recoup` are `FAM_ELDRA_DECOMP`
                        // and intentionally contribute `0.0` here!
                        if mod_val(m) == 2 {
                            has_life_as_es = true;
                        }
                    }
                    SLOT_AMULET => {
                        if mod_val(m) == 2 {
                            rithva_reseff = rithva_reseff.max(7.5);
                        }
                    }
                    _ => {
                        if mod_val(m) == 1 {
                            ele_res += 12.0;
                        } else {
                            has_cbf = true;
                        }
                    }
                },
                FAM_DESEC_CB => has_cb = true,
                _ => {}
            }
        }
        if meta.has_melee_splash && st.has_crafted_chase() && meta.slot_id == SLOT_BELT {
            has_melee_splash = true;
            if minion_score < 55.0 {
                minion_score += 55.0;
            }
        }

        // Effective quality for Ring & Amulet (`Essence of the Breach` adds +20% max quality ->
        // Q40% on standard Rings/Amulets and Q60% on Breach Rings). Scale incremental Catalyst
        // benefit cleanly across ALL Catalyst-eligible stats!
        let eff_quality = if matches!(meta.slot_id, SLOT_RING | SLOT_AMULET) {
            if meta.corrupted {
                meta.actual_quality
            } else {
                let base_cap = if meta.slot_id == SLOT_RING && meta.is_breach_ring {
                    40u8
                } else {
                    20u8
                };
                let with_breach_ess = if has_max_quality_20 {
                    base_cap.saturating_add(20)
                } else {
                    base_cap
                };
                meta.actual_quality.max(with_breach_ess)
            }
        } else {
            meta.actual_quality.max(meta.quality)
        };
        // Project cheap Skeletal Catalyst scaling (`Q20` standard, `Q40` Breach / +20% max quality,
        // `Q60` Breach + +20% max quality) on un-catalyzed Minion Rings with >= 2 Minion mods so
        // Q0 rings (e.g. Onslaught Eye 24/8/36/18 -> Q20 28/9/43/21) compare apples-to-apples against
        // Q20/Q40 catalyzed Trade2 listings!
        let minion_projected = meta.slot_id == SLOT_RING
            && !meta.corrupted
            && minion_mod_count >= 2
            && eff_quality > meta.actual_quality;
        if minion_projected {
            let cur_q_mult = 1.0 + (meta.actual_quality as f64) * 0.01;
            let eff_q_mult = 1.0 + (eff_quality as f64) * 0.01;
            let m_ratio = (eff_q_mult / cur_q_mult).clamp(1.0, 1.60);
            minion_dmg = (minion_dmg * m_ratio).floor();
            minion_speed = (minion_speed * m_ratio).floor();
            minion_crit_chance = (minion_crit_chance * m_ratio).floor();
            minion_crit_damage = (minion_crit_damage * m_ratio).floor();
            minion_life = (minion_life * m_ratio).floor();
            minion_extra_score = (minion_extra_score * m_ratio).floor();
            minion_score = minion_crit_chance * 2.2
                + minion_crit_damage * 2.8
                + minion_dmg * 2.4
                + minion_speed * 8.5
                + minion_life * 1.6
                + minion_extra_score;
        }
        // On uncorrupted Amulets carrying `Essence of the Breach` (`+20% to Maximum Quality`),
        // Q34%+ Catalyst quality upgrades `+3` Skill levels to `floor(3 * 1.34) = +4`
        // (`34x Necrotic` for Minion, `34x Sibilant` for Spell, `34x Reaver` for Melee — exact
        // Catalyst cost is deducted in `compute_finishing_cost_for_state`).
        if meta.slot_id == SLOT_AMULET && !meta.corrupted && has_max_quality_20 && eff_quality >= 34
        {
            if minion_skills == 3 {
                minion_skills = 4;
            }
            if spell_skills == 3 {
                spell_skills = 4;
            }
            if melee_skills == 3 {
                melee_skills = 4;
            }
        }
        if matches!(meta.slot_id, SLOT_RING | SLOT_AMULET)
            && !meta.corrupted
            && eff_quality > meta.actual_quality.max(20)
        {
            let root_q_mult = 1.0 + (meta.actual_quality.max(20) as f64) * 0.01;
            let eff_q_mult = 1.0 + (eff_quality as f64) * 0.01;
            let ratio = (eff_q_mult / root_q_mult).clamp(1.0, 1.40);
            ele_res *= ratio;
            max_life *= ratio;
            flat_es *= ratio;
            pct_max_es *= ratio;
            if !minion_projected {
                minion_score *= ratio;
                minion_crit_chance *= ratio;
                minion_crit_damage *= ratio;
                minion_dmg *= ratio;
                minion_speed *= ratio;
                minion_life *= ratio;
            }
            flat_atk_dmg *= ratio;
            chaos_res *= ratio;
            int_attr *= ratio;
            max_mana *= ratio;
            atk_speed *= ratio;
            cast_speed *= ratio;
            crit_score *= ratio;
        }

        let flask_score = if meta.slot_id == SLOT_BELT {
            meta.flask_util_score as f64
        } else {
            0.0
        };

        // Include implicit bonuses on Jewellery / Sceptre / Quiver
        if matches!(
            meta.slot_id,
            SLOT_AMULET | SLOT_RING | SLOT_BELT | SLOT_SCEPTRE | SLOT_QUIVER
        ) {
            spirit += meta.extra_bonus[5].max(0.0);
            max_life += meta.extra_bonus[3].max(0.0);
            max_mana += meta.extra_bonus[4].max(0.0);
            ele_res += meta.extra_bonus[9].max(0.0);
            chaos_res += meta.extra_bonus[10].max(0.0);
            int_attr += meta.extra_bonus[11].max(0.0);
            rarity += meta.extra_bonus[12].max(0.0);
            cast_speed += meta.extra_bonus[7].max(0.0);
            crit_score += meta.extra_bonus[22].max(0.0) + meta.extra_bonus[23].max(0.0);
            crit_multi += meta.extra_bonus[23].max(0.0);
            pct_max_es += meta.extra_bonus[0].max(0.0);
            if meta.slot_id == SLOT_QUIVER {
                proj_speed += meta.extra_bonus[6].max(0.0);
                atk_speed += meta.extra_bonus[8].max(0.0);
                flat_atk_dmg += meta.extra_bonus[20].max(0.0);
                bow_proj_dmg += meta.extra_bonus[21].max(0.0);
            }
        }
        let has_ulaman_proj_to_bow =
            meta.slot_id == SLOT_QUIVER && (has_cb || meta.extra_bonus[27] > 0.0);

        let proj_es = match meta.slot_id {
            SLOT_AMULET => spirit,
            SLOT_SCEPTRE => {
                let q_mult = 1.0 + (meta.quality.max(20) as f64) * 0.01;
                let from_pct = 100.0 * q_mult * (1.0 + spirit.max(0.0) * 0.01);
                from_pct.max(meta.actual_es).max(100.0)
            }
            SLOT_GLOVES if is_str_gloves => {
                let (_, _, proj_ar) = projected_defences(st, meta, false);
                proj_ar as f64
            }
            SLOT_TWO_HAND_SWORD | SLOT_QUARTERSTAFF => {
                let (tot_dps, phys_dps, _) = projected_defences(st, meta, false);
                if phys_dps > 0 {
                    phys_dps as f64
                } else {
                    tot_dps as f64
                }
            }
            SLOT_CROSSBOW | SLOT_BOW => {
                let (tot_dps, _, _) = projected_defences(st, meta, false);
                tot_dps as f64
            }
            SLOT_RING => {
                max_life * 0.5
                    + flat_es * 1.4
                    + minion_score * 0.9
                    + rarity * 1.6
                    + rithva_reseff * 6.0
            }
            SLOT_BELT => max_life + flat_es * 1.4 + charm_slots * 40.0 + minion_score * 0.9,
            SLOT_WAND => more_spell_dmg + cast_speed * 2.0 + crit_score * 0.6,
            SLOT_QUIVER => {
                compute_quiver_scores(
                    flat_atk_dmg,
                    bow_proj_dmg,
                    proj_speed,
                    has_ulaman_proj_to_bow,
                    atk_speed,
                    crit_multi,
                    crit_score,
                    max_life,
                    int_attr,
                )
                .0
            }
            SLOT_JEWEL => {
                pct_max_es * 3.0
                    + more_spell_dmg * 2.0
                    + bow_proj_dmg * 2.0
                    + cast_speed * 6.0
                    + atk_speed * 6.0
                    + crit_score * 2.0
                    + (ms as f64) * 15.0
            }
            _ => projected_es(st, meta, false) as f64,
        };

        let eff_res = match meta.slot_id {
            SLOT_FOCUS => compute_focus_suffix_score_detailed(
                minion_skills,
                ele_res,
                chaos_res,
                int_attr,
                es_recharge,
                cast_speed,
                spell_crit_chance,
                spell_crit_damage,
                crit_score,
                more_spell_dmg,
            ),
            SLOT_GLOVES if is_str_gloves => compute_str_gloves_suffix_score(
                max_life,
                ele_res,
                chaos_res,
                int_attr,
                rarity,
                atk_speed,
                crit_score,
                flat_atk_dmg,
                has_eldra_cull,
            ),
            SLOT_GLOVES => {
                compute_gloves_suffix_score(
                    ele_res,
                    chaos_res,
                    int_attr,
                    rarity,
                    atk_speed,
                    cast_speed,
                    crit_score,
                    melee_skills,
                    flat_atk_dmg,
                ) + if has_eldra_cull { 30.0 } else { 0.0 }
            }
            SLOT_HELMET => {
                compute_helmet_suffix_score(ele_res, chaos_res, int_attr, rarity, es_recharge)
            }
            SLOT_BODY => compute_body_suffix_score_with_eldra(
                ele_res,
                chaos_res,
                int_attr,
                es_recharge,
                has_cb,
                has_life_as_es,
            ),
            SLOT_AMULET => {
                compute_amulet_suffix_score(
                    pct_max_es,
                    ele_res,
                    chaos_res,
                    int_attr,
                    rarity,
                    cast_speed,
                    crit_score,
                    flat_es,
                ) + 0.35 * max_life
                    + 0.15 * max_mana
                    + 0.80 * minion_score
                    + 4.5 * rithva_reseff
            }
            SLOT_TWO_HAND_SWORD | SLOT_QUARTERSTAFF => compute_two_hand_sword_suffix_score(
                atk_speed,
                crit_score,
                int_attr,
                bow_proj_dmg,
                weapon_extra_dmg,
            ),
            SLOT_CROSSBOW | SLOT_BOW => compute_crossbow_suffix_score(
                atk_speed,
                crit_score,
                int_attr,
                bow_proj_dmg,
                weapon_extra_dmg,
            ),
            SLOT_SCEPTRE => {
                more_spell_dmg
                    + cast_speed * 2.0
                    + atk_speed * 2.0
                    + crit_score * 1.1
                    + int_attr * 0.8
                    + ele_res * 0.5
            }
            SLOT_RING => {
                compute_ring_suffix_score(
                    ele_res,
                    chaos_res,
                    int_attr,
                    rarity,
                    flat_atk_dmg,
                    max_life,
                    max_mana,
                    cast_speed,
                    atk_speed,
                    crit_score,
                    minion_score,
                ) + 4.5 * rithva_reseff
            }
            SLOT_BELT => {
                compute_belt_suffix_score(
                    ele_res,
                    chaos_res,
                    int_attr,
                    max_life,
                    max_mana,
                    flask_score,
                    minion_score,
                ) + if has_sevira { 40.0 } else { 0.0 }
            }
            SLOT_WAND => {
                cast_speed * 2.2 + crit_score * 0.8 + more_spell_dmg * 0.7 + int_attr * 0.7
            }
            SLOT_QUIVER => {
                compute_quiver_scores(
                    flat_atk_dmg,
                    bow_proj_dmg,
                    proj_speed,
                    has_ulaman_proj_to_bow,
                    atk_speed,
                    crit_multi,
                    crit_score,
                    max_life,
                    int_attr,
                )
                .1
            }
            SLOT_JEWEL => {
                pct_max_es * 2.0
                    + more_spell_dmg
                    + bow_proj_dmg
                    + cast_speed * 4.0
                    + atk_speed * 4.0
                    + crit_score * 1.5
            }
            _ => compute_boots_suffix_score(ele_res, chaos_res, int_attr, rarity, has_cbf, has_cb),
        };

        let skill_cap = match meta.slot_id {
            SLOT_TWO_HAND_SWORD | SLOT_CROSSBOW | SLOT_WAND | SLOT_BOW => 5,
            SLOT_SCEPTRE | SLOT_AMULET => 4,
            _ => 2,
        };
        let has_grenade = meta.slot_id == SLOT_CROSSBOW && bow_proj_dmg >= 45.0;
        let (max_p, max_s) = meta.max_ps();
        let total_cap = max_p.saturating_add(max_s);
        let open_affixes = total_cap.saturating_sub(st.len);
        let eff_sockets = meta.sockets.saturating_sub(st.eff_astrids_rune_sockets(meta));

        ExtractedStateStats {
            eff_sockets,
            proj_es,
            ms_tier: bucket_ms(ms),
            has_horror,
            minion_skills: minion_skills.min(skill_cap),
            spell_skills: spell_skills.min(skill_cap),
            melee_skills: melee_skills.min(skill_cap),
            proj_skills: proj_skills.min(skill_cap),
            spirit_tier: bucket_spirit(spirit),
            has_grenade,
            eff_res,
            ele_res,
            rarity,
            chaos_res,
            max_life,
            flat_es,
            charm_slots: (charm_slots.round() as u8).min(6),
            cast_speed,
            atk_speed,
            spell_crit_chance,
            spell_crit_damage,
            crit_score,
            crit_multi,
            proj_speed,
            bow_dmg: bow_proj_dmg,
            has_ulaman_proj_to_bow,
            minion_score,
            minion_crit_chance,
            minion_crit_damage,
            minion_dmg,
            minion_speed,
            minion_life,
            minion_mod_count,
            has_melee_splash,
            has_max_quality_20,
            eff_quality,
            rithva_reseff,
            has_sevira,
            has_eldra_cull,
            has_eldra_focus,
            open_affixes,
            fractured,
            crafted,
            desecrated,
            fm_veiled,
        }
    }

    /// Evaluate `(fast_q25_d, fair_q_d)` within one populated stratum using local ES+Res kernel
    /// weighting, listing age decay, outlier trimming, and smooth ES-slope / Res interpolation.
    fn eval_in_stratum(&self, key: StratumKey, proj_es: f64, eff_res: f64) -> Option<(f64, f64)> {
        let pts = self.strata.get(&key)?;
        if pts.is_empty() {
            return None;
        }
        let default_anchor = match self.slot_id {
            SLOT_GLOVES => {
                if self.is_str_gloves() {
                    150.0
                } else if self.is_hybrid_gloves() {
                    55.0
                } else {
                    90.0
                }
            }
            SLOT_FOCUS => 180.0,
            SLOT_HELMET => 260.0,
            SLOT_BODY => 650.0,
            SLOT_AMULET | SLOT_RING | SLOT_BELT | SLOT_WAND | SLOT_QUIVER | SLOT_JEWEL => 0.0,
            SLOT_SCEPTRE => 100.0,
            SLOT_TWO_HAND_SWORD => 450.0,
            SLOT_QUARTERSTAFF => 400.0,
            SLOT_CROSSBOW | SLOT_BOW => 350.0,
            _ => 170.0,
        };
        let min_es_anchor = *self.stratum_min_es.get(&key).unwrap_or(&default_anchor);
        let ood_floor_ratio = if matches!(self.slot_id, SLOT_BOOTS | SLOT_GLOVES) {
            0.72
        } else {
            0.85
        };
        if default_anchor >= 100.0
            && min_es_anchor > 100.0
            && proj_es < min_es_anchor * ood_floor_ratio
        {
            return None;
        }
        let query_es = if matches!(self.slot_id, SLOT_RING | SLOT_BELT | SLOT_JEWEL) {
            proj_es
        } else {
            proj_es.max(min_es_anchor)
        };

        let pos = pts.partition_point(|p| p.proj_es < query_es);
        let (half_band, wide_band) = match self.slot_id {
            SLOT_FOCUS => ((query_es * 0.09).max(26.0), (query_es * 0.18).max(52.0)),
            SLOT_HELMET => ((query_es * 0.08).max(32.0), (query_es * 0.16).max(65.0)),
            SLOT_BODY => ((query_es * 0.06).max(50.0), (query_es * 0.14).max(120.0)),
            SLOT_AMULET => (14.0, 28.0),
            SLOT_SCEPTRE => (14.0, 26.0),
            SLOT_GLOVES if self.is_str_gloves() => {
                ((query_es * 0.15).max(55.0), (query_es * 0.30).max(110.0))
            }
            SLOT_TWO_HAND_SWORD | SLOT_CROSSBOW => {
                ((query_es * 0.10).max(55.0), (query_es * 0.22).max(120.0))
            }
            _ => ((query_es * 0.14).max(32.0), (query_es * 0.25).max(65.0)),
        };

        let mut lo = pos;
        while lo > 0 && query_es - pts[lo - 1].proj_es <= half_band {
            lo -= 1;
        }
        let mut hi = pos;
        while hi < pts.len() && pts[hi].proj_es - query_es <= half_band {
            hi += 1;
        }
        if hi - lo < 4 {
            while lo > 0 && query_es - pts[lo - 1].proj_es <= wide_band {
                lo -= 1;
            }
            while hi < pts.len() && pts[hi].proj_es - query_es <= wide_band {
                hi += 1;
            }
        }
        if hi - lo < 4 {
            lo = pos.saturating_sub(4);
            hi = (lo + 8).min(pts.len());
            if hi - lo < 8 {
                lo = hi.saturating_sub(8);
            }
        }

        let (es_bw, res_bw, res_w_scale) = match self.slot_id {
            SLOT_FOCUS => (22.0, 18.0, 1.45),
            SLOT_HELMET => (26.0, 28.0, 0.95),
            SLOT_BODY => (32.0, 32.0, 0.90),
            SLOT_GLOVES if self.is_str_gloves() => (65.0, 34.0, 1.05),
            SLOT_GLOVES => (
                if self.is_hybrid_gloves() { 22.0 } else { 34.0 },
                44.0,
                0.50,
            ),
            SLOT_AMULET => (10.0, 34.0, 0.75),
            SLOT_SCEPTRE => (12.0, 26.0, 0.85),
            SLOT_TWO_HAND_SWORD | SLOT_CROSSBOW => (55.0, 45.0, 0.55),
            _ => (28.0, 48.0, 0.45),
        };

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
        let mut weighted = [(0.0f64, 0.0f64); 64];
        let mut pts_es = [0.0f64; 64];
        let mut pts_res = [0.0f64; 64];
        let mut wn = 0usize;
        let mut max_w = 0.0f64;
        for p in slice.iter().take(64) {
            let d_es = (p.proj_es - query_es) / es_bw;
            let d_res = if self.slot_id == SLOT_FOCUS && p.eff_res > eff_res {
                (p.eff_res - eff_res) / (res_bw * 1.8)
            } else {
                (p.eff_res - eff_res) / res_bw
            };
            let kernel_w = (-0.5 * (d_es * d_es + res_w_scale * d_res * d_res))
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

        let w_floor = max_w * 0.05;
        let mut sum_w = 0.0f64;
        let mut mean_es = 0.0f64;
        let mut mean_res = 0.0f64;
        let mut active = [(0.0f64, 0.0f64); 64];
        let mut an = 0usize;
        for i in 0..wn {
            let w = weighted[i].1;
            if w >= w_floor {
                sum_w += w;
                mean_es += w * pts_es[i];
                mean_res += w * pts_res[i];
                if an < active.len() {
                    active[an] = weighted[i];
                    an += 1;
                }
            }
        }
        if sum_w > 0.0 {
            mean_es /= sum_w;
            mean_res /= sum_w;
        }

        let fair_q = slot_fair_quantile(self.slot_id);
        let (mut q_fast, mut q_fair) = if an >= 2 || (self.slot_id == SLOT_AMULET && an >= 1) {
            robust_weighted_quantiles_cfg(&active[..an], false, fair_q)
        } else {
            robust_weighted_quantiles_cfg(&weighted[..wn], true, fair_q)
        };

        let default_slope = match self.slot_id {
            SLOT_AMULET => 0.028,
            SLOT_SCEPTRE => 0.022,
            SLOT_TWO_HAND_SWORD | SLOT_QUARTERSTAFF => 0.007,
            SLOT_CROSSBOW | SLOT_BOW => 0.008,
            _ => 0.006,
        };
        let slope = *self.stratum_es_slope.get(&key).unwrap_or(&default_slope);
        let (_es_delta, es_mult) = if self.slot_id == SLOT_AMULET {
            let d = (query_es - mean_es).clamp(-45.0, 45.0);
            (d, (slope * d).exp().clamp(0.35, 2.50))
        } else if matches!(
            self.slot_id,
            SLOT_TWO_HAND_SWORD | SLOT_CROSSBOW | SLOT_BOW | SLOT_QUARTERSTAFF
        ) {
            let d = (query_es - mean_es).clamp(-180.0, 220.0);
            let inside_slice = query_es >= slice_min_es && query_es <= slice_max_es;
            let eff_slope = if inside_slice && d < 0.0 {
                slope * 0.40
            } else {
                slope
            };
            (d, (eff_slope * d).exp().clamp(0.35, 3.00))
        } else if self.slot_id == SLOT_FOCUS && query_es > slice_max_es + 30.0 {
            let d = (query_es - mean_es).clamp(-80.0, 220.0);
            (d, (slope.max(0.007) * d).exp().clamp(0.55, 4.50))
        } else {
            let d = (query_es - mean_es).clamp(-80.0, 90.0);
            let inside_slice = query_es >= slice_min_es && query_es <= slice_max_es;
            let eff_slope = if inside_slice && d < 0.0 {
                slope * 0.35
            } else {
                slope
            };
            (d, (eff_slope * d).exp().clamp(0.55, 1.85))
        };

        let res_mult = if self.slot_id == SLOT_BODY {
            let r_slope = (*self.stratum_res_slope.get(&key).unwrap_or(&0.006)).min(0.0065);
            let res_delta = (eff_res - mean_res).clamp(-65.0, 65.0);
            (r_slope * res_delta).exp().clamp(0.65, 1.38)
        } else if self.is_str_gloves() {
            let r_slope = (*self.stratum_res_slope.get(&key).unwrap_or(&0.0055)).min(0.0055);
            let res_delta = (eff_res - mean_res).clamp(-65.0, 65.0);
            (r_slope * res_delta).exp().clamp(0.70, 1.25)
        } else if matches!(
            self.slot_id,
            SLOT_FOCUS
                | SLOT_HELMET
                | SLOT_AMULET
                | SLOT_TWO_HAND_SWORD
                | SLOT_CROSSBOW
                | SLOT_SCEPTRE
        ) {
            let r_slope = *self.stratum_res_slope.get(&key).unwrap_or(&0.009);
            let res_delta = (eff_res - mean_res).clamp(-75.0, 85.0);
            (r_slope * res_delta).exp().clamp(0.45, 2.20)
        } else {
            let res_delta = (eff_res - mean_res).clamp(-55.0, 75.0);
            (1.0 + 0.0040 * res_delta).clamp(0.75, 1.35)
        };

        let low_es_mult = if matches!(self.slot_id, SLOT_RING | SLOT_BELT | SLOT_JEWEL) {
            1.0
        } else if proj_es < min_es_anchor && min_es_anchor > 1.0 {
            if self.slot_id == SLOT_AMULET {
                let has_skill = key.minion_skills > 0
                    || key.spell_skills > 0
                    || key.melee_skills > 0
                    || key.proj_skills > 0;
                if has_skill {
                    (proj_es / min_es_anchor).clamp(0.30, 1.0).powf(1.2)
                } else {
                    (proj_es / min_es_anchor).clamp(0.10, 1.0).powf(2.2)
                }
            } else if matches!(self.slot_id, SLOT_CROSSBOW | SLOT_TWO_HAND_SWORD) {
                let exp = if key.has_grenade || key.proj_skills >= 5 || key.melee_skills >= 4 {
                    1.75
                } else {
                    2.20
                };
                (proj_es / min_es_anchor).clamp(0.25, 1.0).powf(exp)
            } else {
                let exp = if self.slot_id == SLOT_GLOVES { 2.0 } else { 2.5 };
                let pow_decay = (proj_es / min_es_anchor).clamp(0.20, 1.0).powf(exp);
                let slope_decay = (slope.max(default_slope) * (proj_es - min_es_anchor))
                    .exp()
                    .clamp(0.15, 1.0);
                pow_decay.min(slope_decay)
            }
        } else {
            1.0
        };

        let mult = es_mult * res_mult * low_es_mult;
        q_fast *= mult;
        q_fair *= mult;

        Some((round_surface_div(q_fast), round_surface_div(q_fair)))
    }

    fn eval_boots_state(
        &self,
        s: ExtractedStateStats,
        st: &CraftState,
        meta: &ItemMeta,
    ) -> (f64, f64) {
        let socks = s.eff_sockets.clamp(1, 2);
        let is_clean_base = !s.fractured
            && !s.crafted
            && !s.desecrated
            && !s.fm_veiled
            && meta.ilvl >= 82
            && socks >= 2;

        if s.ms_tier == 0 {
            if socks < 2 {
                return (0.01, 0.02);
            }
            if is_clean_base && self.clean_base_floor_div > 0.0 {
                let base_v = self.clean_base_floor_div;
                return (round_surface_div(base_v * 0.85), round_surface_div(base_v));
            }
            let salvage = if s.fractured {
                self.clean_base_floor_div * 0.20
            } else {
                self.clean_base_floor_div * 0.35
            };
            return (round_surface_div(salvage * 0.80), round_surface_div(salvage));
        }

        let direct_key = StratumKey {
            sockets: socks,
            ms_tier: s.ms_tier,
            has_horror: s.has_horror,
            ..Default::default()
        };
        let (mut q_fast, mut q_fair) = if self.strata.get(&direct_key).is_some_and(|v| v.len() >= 4)
        {
            self.eval_in_stratum(direct_key, s.proj_es, s.eff_res)
                .unwrap_or((0.0, 0.0))
        } else if socks < 2 {
            let s1_key = [s.ms_tier, 30u8, 35, 25]
                .into_iter()
                .map(|mt| StratumKey {
                    sockets: 1,
                    ms_tier: mt,
                    has_horror: false,
                    ..Default::default()
                })
                .find(|k| self.strata.get(k).is_some_and(|v| v.len() >= 2));
            if let Some(fk) = s1_key {
                let (bf, bm) = self
                    .eval_in_stratum(fk, s.proj_es, s.eff_res)
                    .unwrap_or((0.0, 0.0));
                let ms_scale = match (s.ms_tier, fk.ms_tier) {
                    (a, b) if a == b => 1.0,
                    (35, 30) => 1.60,
                    (30, 35) => 0.60,
                    (25, _) => 0.45,
                    _ => 1.0,
                };
                let hor_scale = if s.has_horror { 1.05 } else { 1.0 };
                (bf * ms_scale * hor_scale, bm * ms_scale * hor_scale)
            } else {
                let k2_nh = StratumKey {
                    sockets: 2,
                    ms_tier: s.ms_tier,
                    has_horror: false,
                    ..Default::default()
                };
                let k2_h = StratumKey {
                    sockets: 2,
                    ms_tier: s.ms_tier,
                    has_horror: true,
                    ..Default::default()
                };
                let (bf, bm) = self
                    .eval_in_stratum(k2_nh, s.proj_es, s.eff_res)
                    .or_else(|| {
                        self.eval_in_stratum(k2_h, s.proj_es, s.eff_res)
                            .map(|(f, m)| {
                                (
                                    f * self.horror_discount_ratio,
                                    m * self.horror_discount_ratio,
                                )
                            })
                    })
                    .unwrap_or((0.0, 0.0));
                (bf * 0.06, bm * 0.06)
            }
        } else if !s.has_horror {
            let horror_key = StratumKey {
                has_horror: true,
                ..direct_key
            };
            let (hf, hm) = self
                .eval_in_stratum(horror_key, s.proj_es, s.eff_res)
                .unwrap_or((0.0, 0.0));
            (
                hf * self.horror_discount_ratio,
                hm * self.horror_discount_ratio,
            )
        } else {
            let fallback_key = [35u8, 30, 25]
                .into_iter()
                .map(|mt| StratumKey {
                    sockets: socks,
                    ms_tier: mt,
                    has_horror: true,
                    ..Default::default()
                })
                .find(|k| self.strata.get(k).is_some_and(|v| !v.is_empty()));
            match fallback_key {
                Some(fk) => self
                    .eval_in_stratum(fk, s.proj_es, s.eff_res)
                    .unwrap_or((0.0, 0.0)),
                None => (0.0, 0.0),
            }
        };

        if !s.has_horror && s.crafted {
            q_fast *= 0.55;
            q_fair *= 0.55;
        }

        if !s.has_horror {
            let horror_key = StratumKey {
                has_horror: true,
                ..direct_key
            };
            if let Some((_, hm)) = self.eval_in_stratum(horror_key, s.proj_es, s.eff_res) {
                let max_no_horror = hm * (self.horror_discount_ratio + 0.12).min(0.75);
                if q_fair > max_no_horror {
                    let scale = max_no_horror / q_fair.max(1e-6);
                    q_fair = max_no_horror;
                    q_fast *= scale;
                }
            }
        }

        if s.ms_tier < 35 {
            let top_key = StratumKey {
                ms_tier: 35,
                ..direct_key
            };
            let ref_35 = self
                .eval_in_stratum(top_key, s.proj_es, s.eff_res)
                .or_else(|| {
                    if !s.has_horror {
                        self.eval_in_stratum(
                            StratumKey {
                                has_horror: true,
                                ..top_key
                            },
                            s.proj_es,
                            s.eff_res,
                        )
                        .map(|(f, m)| {
                            (
                                f * self.horror_discount_ratio,
                                m * self.horror_discount_ratio,
                            )
                        })
                    } else {
                        None
                    }
                });
            if let Some((_, m35)) = ref_35 {
                let cap_frac = if s.ms_tier >= 30 { 0.62 } else { 0.40 };
                let max_lower_ms = m35 * cap_frac;
                if q_fair > max_lower_ms {
                    let scale = max_lower_ms / q_fair.max(1e-6);
                    q_fair = max_lower_ms;
                    q_fast *= scale;
                }
            }
        }

        if s.has_horror {
            if s.proj_es < 150.0 {
                let t = ((s.proj_es - 95.0) / 55.0).clamp(0.15, 1.0);
                let atten = t * t;
                q_fast *= atten;
                q_fair *= atten;
            }
            if socks < 2 {
                let nh_key = StratumKey {
                    has_horror: false,
                    ..direct_key
                };
                if let Some((_, nh_fair)) = self.eval_in_stratum(nh_key, s.proj_es, s.eff_res) {
                    let cap = nh_fair * 1.05;
                    if q_fair > cap {
                        let scale = cap / q_fair.max(1e-6);
                        q_fair = cap;
                        q_fast *= scale;
                    }
                }
            }
        }

        if is_clean_base && self.clean_base_floor_div > 0.0 {
            let _ = st.is_magic();
            q_fair = q_fair.max(self.clean_base_floor_div);
            q_fast = q_fast.max(self.clean_base_floor_div * 0.85);
        }

        (round_surface_div(q_fast), round_surface_div(q_fair))
    }

    /// STR Gloves local kernel evaluation including `atk_speed` alongside projected Armour and
    /// suffix score so keeping T1 Attack Speed (`15%`) alongside `+2 Melee` + `Horror` is
    /// strictly valued above losing Attack Speed.
    fn eval_in_str_gloves_stratum(
        &self,
        key: StratumKey,
        proj_ar: f64,
        eff_res: f64,
        atk_speed: f64,
    ) -> Option<(f64, f64)> {
        let pts = self.strata.get(&key)?;
        if pts.is_empty() {
            return None;
        }
        let min_es_anchor = *self.stratum_min_es.get(&key).unwrap_or(&150.0);
        if min_es_anchor > 100.0 && proj_ar < min_es_anchor * 0.72 {
            return None;
        }
        let query_ar = proj_ar.max(min_es_anchor);
        let pos = pts.partition_point(|p| p.proj_es < query_ar);
        let half_band = (query_ar * 0.18).max(65.0);
        let wide_band = (query_ar * 0.35).max(130.0);

        let mut lo = pos;
        while lo > 0 && query_ar - pts[lo - 1].proj_es <= half_band {
            lo -= 1;
        }
        let mut hi = pos;
        while hi < pts.len() && pts[hi].proj_es - query_ar <= half_band {
            hi += 1;
        }
        if hi - lo < 4 {
            while lo > 0 && query_ar - pts[lo - 1].proj_es <= wide_band {
                lo -= 1;
            }
            while hi < pts.len() && pts[hi].proj_es - query_ar <= wide_band {
                hi += 1;
            }
        }
        if hi - lo < 4 {
            lo = pos.saturating_sub(4);
            hi = (lo + 8).min(pts.len());
            if hi - lo < 8 {
                lo = hi.saturating_sub(8);
            }
        }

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
        let slice_min_ar = slice.first().map(|p| p.proj_es).unwrap_or(query_ar);
        let slice_max_ar = slice.last().map(|p| p.proj_es).unwrap_or(query_ar);

        let mut weighted = [(0.0f64, 0.0f64); 64];
        let mut pts_ar = [0.0f64; 64];
        let mut pts_res = [0.0f64; 64];
        let mut pts_as = [0.0f64; 64];
        let mut wn = 0usize;
        let mut max_w = 0.0f64;
        for p in slice.iter().take(64) {
            let l_as = self.surface.listings[p.listing_idx].atk_speed;
            let d_ar = (p.proj_es - query_ar) / 65.0;
            let d_res = (p.eff_res - eff_res) / 34.0;
            let d_as = (l_as - atk_speed) / 6.0;
            let kernel_w = (-0.5 * (d_ar * d_ar + 1.05 * d_res * d_res + 0.90 * d_as * d_as))
                .exp()
                .max(1e-4);
            let w = kernel_w * p.age_weight;
            weighted[wn] = (p.price_div, w);
            pts_ar[wn] = p.proj_es;
            pts_res[wn] = p.eff_res;
            pts_as[wn] = l_as;
            if w > max_w {
                max_w = w;
            }
            wn += 1;
        }

        let w_floor = max_w * 0.05;
        let mut sum_w = 0.0f64;
        let mut mean_ar = 0.0f64;
        let mut mean_res = 0.0f64;
        let mut mean_as = 0.0f64;
        let mut active = [(0.0f64, 0.0f64); 64];
        let mut an = 0usize;
        for i in 0..wn {
            let w = weighted[i].1;
            if w >= w_floor {
                sum_w += w;
                mean_ar += w * pts_ar[i];
                mean_res += w * pts_res[i];
                mean_as += w * pts_as[i];
                if an < active.len() {
                    active[an] = weighted[i];
                    an += 1;
                }
            }
        }
        if sum_w > 0.0 {
            mean_ar /= sum_w;
            mean_res /= sum_w;
            mean_as /= sum_w;
        }

        let fair_q = slot_fair_quantile(self.slot_id);
        let (mut q_fast, mut q_fair) = if an >= 2 {
            robust_weighted_quantiles_cfg(&active[..an], false, fair_q)
        } else {
            robust_weighted_quantiles_cfg(&weighted[..wn], true, fair_q)
        };

        let slope = *self.stratum_es_slope.get(&key).unwrap_or(&0.006);
        let d_ar = (query_ar - mean_ar).clamp(-80.0, 90.0);
        let inside_slice = query_ar >= slice_min_ar && query_ar <= slice_max_ar;
        let eff_slope = if inside_slice && d_ar < 0.0 {
            slope * 0.35
        } else {
            slope
        };
        let ar_mult = (eff_slope.min(0.0030) * d_ar).exp().clamp(0.80, 1.15);

        let r_slope = (*self.stratum_res_slope.get(&key).unwrap_or(&0.0045)).min(0.0045);
        let res_delta = (eff_res - mean_res).clamp(-65.0, 65.0);
        let res_mult = (r_slope * res_delta).exp().clamp(0.75, 1.18);

        // Explicit monotonic Attack Speed premium on STR Gloves so keeping T1 AS (15%) alongside
        // +2 Melee + Horror strictly beats losing AS even when the cheapest comps lack AS,
        // without double-counting AS inside `eff_res` or stacking 5.9x extrapolation.
        let as_slope = if key.melee_skills >= 2 { 0.014 } else { 0.006 };
        let as_delta = (atk_speed - mean_as).clamp(-16.0, 20.0);
        let as_mult = (as_slope * as_delta).exp().clamp(0.80, 1.25);

        let low_ar_mult = if proj_ar < min_es_anchor && min_es_anchor > 1.0 {
            let pow_decay = (proj_ar / min_es_anchor).clamp(0.20, 1.0).powf(2.0);
            let slope_decay = (slope.max(0.006) * (proj_ar - min_es_anchor))
                .exp()
                .clamp(0.15, 1.0);
            pow_decay.min(slope_decay)
        } else {
            1.0
        };

        let mult = ar_mult * res_mult * as_mult * low_ar_mult;
        q_fast *= mult;
        q_fair *= mult;

        Some((round_surface_div(q_fast), round_surface_div(q_fair)))
    }

    fn eval_str_gloves_state_opt(
        &self,
        s: ExtractedStateStats,
        meta: &ItemMeta,
    ) -> Option<(f64, f64)> {
        let socks = s.eff_sockets.clamp(1, 2);
        let m = s.melee_skills.min(2);
        let is_clean_2s_base = !s.fractured
            && !s.crafted
            && !s.desecrated
            && !s.fm_veiled
            && meta.ilvl >= 80
            && socks >= 2;
        let mk = |sk: u8, ml: u8, hor: bool| StratumKey {
            sockets: sk,
            melee_skills: ml,
            has_horror: hor,
            ..Default::default()
        };

        let direct = mk(socks, m, s.has_horror);
        let direct_pair = if self.strata.get(&direct).is_some_and(|v| v.len() >= 3) {
            if let Some(&st) = self.stratum_stats.get(&direct)
                && is_upper_ood_stats(st, s.proj_es, s.eff_res, 350.0, 90.0)
            {
                return None;
            }
            self.eval_in_str_gloves_stratum(direct, s.proj_es, s.eff_res, s.atk_speed)
        } else {
            None
        };
        let pair = if direct_pair.is_some() {
            direct_pair
        } else if s.has_horror {
            // Check 2S Horror w/o melee split, or 2S +2 Melee w/o Horror using empirical ratio
            let alt_hor = mk(socks, 0, true);
            let alt_m = mk(socks, m, false);
            if self.strata.get(&alt_hor).is_some_and(|v| v.len() >= 3) {
                let mut base =
                    self.eval_in_str_gloves_stratum(alt_hor, s.proj_es, s.eff_res, s.atk_speed)?;
                if m >= 2
                    && let Some(r) = self.empirical_stratum_ratio(mk(socks, 2, false), mk(socks, 0, false))
                {
                    base.0 *= r;
                    base.1 *= r;
                } else if m >= 2
                    && let Some(m2_val) =
                        self.eval_in_str_gloves_stratum(alt_m, s.proj_es, s.eff_res, s.atk_speed)
                {
                    base.0 = base.0.max(m2_val.0);
                    base.1 = base.1.max(m2_val.1);
                }
                if let Some(&st) = self.stratum_stats.get(&alt_hor)
                    && is_upper_ood_stats(st, s.proj_es, s.eff_res, 350.0, 90.0)
                {
                    return None;
                }
                Some(base)
            } else if let Some(r) = self.empirical_stratum_ratio(direct, alt_m) {
                self.eval_in_str_gloves_stratum(alt_m, s.proj_es, s.eff_res, s.atk_speed)
                    .map(|(f, v)| (f * r, v * r))
            } else {
                None
            }
        } else {
            let alt_sk = if socks >= 2 { 1 } else { 2 };
            let alt = mk(alt_sk, m, false);
            if let Some(r) = self
                .empirical_stratum_ratio(direct, alt)
                .or_else(|| self.empirical_stratum_ratio(mk(socks, 0, false), mk(alt_sk, 0, false)))
            {
                self.eval_in_str_gloves_stratum(alt, s.proj_es, s.eff_res, s.atk_speed)
                    .map(|(f, v)| (f * r, v * r))
            } else if m == 0 && self.strata.get(&mk(1, 0, false)).is_some_and(|v| v.len() >= 3) {
                self.eval_in_str_gloves_stratum(mk(1, 0, false), s.proj_es, s.eff_res, s.atk_speed)
            } else {
                None
            }
        };

        let (mut q_fast, mut q_fair) = match pair {
            Some(p) => p,
            None if is_clean_2s_base && self.clean_base_floor_div > 0.0 => (
                self.clean_base_floor_div * 0.85,
                self.clean_base_floor_div,
            ),
            None => return None,
        };

        // Monotonicity floor: +2 Melee never drops below +0 Melee at same sockets & AR/suffixes.
        if m >= 2
            && let Some((f0, m0)) = self.eval_in_str_gloves_stratum(
                mk(socks, 0, s.has_horror),
                s.proj_es,
                s.eff_res,
                s.atk_speed,
            )
            && q_fair < m0
        {
            q_fair = m0;
            q_fast = q_fast.max(f0);
        }

        if is_clean_2s_base && self.clean_base_floor_div > 0.0 {
            q_fair = q_fair.max(self.clean_base_floor_div);
            q_fast = q_fast.max(self.clean_base_floor_div * 0.85);
        }

        Some((round_surface_div(q_fast), round_surface_div(q_fair)))
    }

    fn eval_gloves_state_opt(&self, s: ExtractedStateStats, meta: &ItemMeta) -> Option<(f64, f64)> {
        if self.is_str_gloves() {
            return self.eval_str_gloves_state_opt(s, meta);
        }
        let socks = s.eff_sockets.clamp(1, 2);
        let is_clean_2s_base = !s.fractured
            && !s.crafted
            && !s.desecrated
            && !s.fm_veiled
            && meta.ilvl >= 80
            && socks >= 2;

        let direct_key = StratumKey {
            sockets: socks,
            has_horror: s.has_horror,
            ..Default::default()
        };
        let k1_nh = StratumKey {
            sockets: 1,
            has_horror: false,
            ..Default::default()
        };
        let k2_h = StratumKey {
            sockets: 2,
            has_horror: true,
            ..Default::default()
        };
        let k2_nh = StratumKey {
            sockets: 2,
            ..Default::default()
        };

        if socks == 1 {
            let eval_1s_nh = || -> Option<(f64, f64)> {
                if self.strata.get(&k1_nh).is_some_and(|v| v.len() >= 4) {
                    let st1 = self.stratum_stats.get(&k1_nh).copied().unwrap_or_default();
                    let ood_1s = s.proj_es > st1.max_proj + 20.0
                        || (s.proj_es >= 200.0 && s.eff_res > st1.max_res + 45.0);
                    if !ood_1s {
                        return self.eval_in_stratum(k1_nh, s.proj_es, s.eff_res);
                    }
                    if self.strata.get(&k2_nh).is_some_and(|v| v.len() >= 4) {
                        let max_es_2s = self
                            .stratum_stats
                            .get(&k2_nh)
                            .map(|st| st.max_proj)
                            .unwrap_or(0.0);
                        if s.proj_es <= max_es_2s + 25.0
                            && let Some((f2, m2)) =
                                self.eval_in_stratum(k2_nh, s.proj_es, s.eff_res)
                        {
                            return Some((f2 * self.one_socket_ratio, m2 * self.one_socket_ratio));
                        }
                    }
                    return None;
                }
                if let Some((f2, m2)) = self.eval_in_stratum(k2_nh, s.proj_es, s.eff_res) {
                    Some((f2 * self.one_socket_ratio, m2 * self.one_socket_ratio))
                } else {
                    None
                }
            };

            let (mut q_fast, mut q_fair) = if s.has_horror
                && self.strata.get(&direct_key).is_some_and(|v| v.len() >= 4)
            {
                let (mut hf, mut hm) = self.eval_in_stratum(direct_key, s.proj_es, s.eff_res)?;
                if let Some((_, nh_fair)) = eval_1s_nh() {
                    let cap = nh_fair * 1.05;
                    if hm > cap {
                        let scale = cap / hm.max(1e-6);
                        hm = cap;
                        hf *= scale;
                    }
                }
                (hf, hm)
            } else {
                eval_1s_nh()?
            };

            if s.has_horror {
                if self.is_hybrid_gloves() {
                    if s.proj_es < 100.0 {
                        let t = ((s.proj_es - 50.0) / 50.0).clamp(0.15, 1.0);
                        let atten = t * t;
                        q_fast *= atten;
                        q_fair *= atten;
                    }
                } else if s.proj_es < 220.0 {
                    let t = ((s.proj_es - 110.0) / 110.0).clamp(0.12, 1.0);
                    let atten = t * t;
                    q_fast *= atten;
                    q_fair *= atten;
                }
            }
            return Some((round_surface_div(q_fast), round_surface_div(q_fair)));
        }

        let (mut q_fast, mut q_fair) = if self.strata.get(&direct_key).is_some_and(|v| v.len() >= 4)
        {
            self.eval_in_stratum(direct_key, s.proj_es, s.eff_res)
                .unwrap_or((0.0, 0.0))
        } else if !s.has_horror {
            let (hf, hm) = self
                .eval_in_stratum(k2_h, s.proj_es, s.eff_res)
                .unwrap_or((0.0, 0.0));
            (
                hf * self.horror_discount_ratio,
                hm * self.horror_discount_ratio,
            )
        } else {
            self.eval_in_stratum(k2_nh, s.proj_es, s.eff_res)
                .unwrap_or((0.0, 0.0))
        };

        if s.has_horror {
            if self.is_hybrid_gloves() {
                if s.proj_es < 100.0 {
                    let t = ((s.proj_es - 50.0) / 50.0).clamp(0.15, 1.0);
                    let atten = t * t;
                    q_fast *= atten;
                    q_fair *= atten;
                }
            } else if s.proj_es < 220.0 {
                let t = ((s.proj_es - 110.0) / 110.0).clamp(0.12, 1.0);
                let atten = t * t;
                q_fast *= atten;
                q_fair *= atten;
            }
        }

        if !s.has_horror && s.crafted {
            q_fast *= 0.55;
            q_fair *= 0.55;
        }

        if !s.has_horror
            && let Some((_, hm)) = self.eval_in_stratum(k2_h, s.proj_es, s.eff_res)
        {
            let max_no_horror = hm * (self.horror_discount_ratio + 0.12).min(0.70);
            if q_fair > max_no_horror {
                let scale = max_no_horror / q_fair.max(1e-6);
                q_fair = max_no_horror;
                q_fast *= scale;
            }
        }

        if is_clean_2s_base && self.clean_base_floor_div > 0.0 {
            q_fair = q_fair.max(self.clean_base_floor_div);
            q_fast = q_fast.max(self.clean_base_floor_div * 0.85);
        }

        Some((round_surface_div(q_fast), round_surface_div(q_fair)))
    }

    fn eval_helmet_state_opt(&self, s: ExtractedStateStats, meta: &ItemMeta) -> Option<(f64, f64)> {
        let is_clean_2s_base = !s.fractured
            && !s.crafted
            && !s.desecrated
            && !s.fm_veiled
            && meta.ilvl >= 80
            && s.eff_sockets >= 2;
        let socks = s.eff_sockets.clamp(1, 2);
        let alt_sk = if socks >= 2 { 1 } else { 2 };
        let m = s.minion_skills.min(2);
        let mk = |sk: u8, min_lvl: u8| StratumKey {
            sockets: sk,
            minion_skills: min_lvl,
            ..Default::default()
        };
        let eval_for_m = |min_lvl: u8| -> Option<(f64, f64)> {
            let direct = mk(socks, min_lvl);
            if self.strata.get(&direct).is_some_and(|v| v.len() >= 3) {
                return self.eval_in_stratum(direct, s.proj_es, s.eff_res);
            }
            let alt = mk(alt_sk, min_lvl);
            if self.strata.get(&alt).is_some_and(|v| v.len() >= 3)
                && let Some(ratio) = self
                    .empirical_stratum_ratio(mk(socks, 0), mk(alt_sk, 0))
                    .or_else(|| self.empirical_stratum_ratio(mk(socks, 2), mk(alt_sk, 2)))
                && let Some((f, v)) = self.eval_in_stratum(alt, s.proj_es, s.eff_res)
            {
                return Some((f * ratio, v * ratio));
            }
            None
        };

        let direct_m_populated = self.strata.get(&mk(socks, m)).is_some_and(|v| v.len() >= 3);
        let pair_opt = if m == 0 {
            eval_for_m(0)
        } else if direct_m_populated {
            eval_for_m(m)
        } else {
            eval_for_m(m).or_else(|| {
                let ratio = self
                    .empirical_stratum_ratio(mk(socks, m), mk(socks, 0))
                    .or_else(|| self.empirical_stratum_ratio(mk(alt_sk, m), mk(alt_sk, 0)))?;
                eval_for_m(0).map(|(f, v)| (f * ratio, v * ratio))
            })
        };

        let (mut q_fast, mut q_fair) = match pair_opt {
            Some(pair) => pair,
            None if m == 0 && is_clean_2s_base && self.clean_base_floor_div > 0.0 => (
                self.clean_base_floor_div * 0.85,
                self.clean_base_floor_div,
            ),
            None => return None,
        };

        if is_clean_2s_base && self.clean_base_floor_div > 0.0 {
            q_fair = q_fair.max(self.clean_base_floor_div);
            q_fast = q_fast.max(self.clean_base_floor_div * 0.85);
        }

        Some((round_surface_div(q_fast), round_surface_div(q_fair)))
    }

    fn eval_focus_state_opt(&self, s: ExtractedStateStats) -> Option<(f64, f64)> {
        let mk_e = |m: u8, sp: u8, eldra: bool| StratumKey {
            minion_skills: m,
            spell_skills: sp,
            has_eldra: eldra,
            ..Default::default()
        };
        let mk = |m: u8, sp: u8| mk_e(m, sp, false);
        let direct = mk(s.minion_skills, s.spell_skills);
        let direct_eldra = mk_e(s.minion_skills, s.spell_skills, true);
        let is_caster_focus = s.minion_skills == 0
            && (s.cast_speed >= 16.0
                || s.spell_crit_chance >= 50.0
                || s.spell_crit_damage >= 25.0
                || s.crit_score >= 55.0);

        if s.has_eldra_focus {
            // Check exact Eldra stratum first (e.g. `f_eldra_es300` -> `mk_e(0, 0, true)`),
            // and floor against the non-Eldra skill stratum so `+1 Minion + Eldra` never
            // undervalues relative to `+1 Minion`!
            let eldra_k = if self.strata.get(&direct_eldra).is_some_and(|v| v.len() >= 3) {
                Some(direct_eldra)
            } else if self.strata.get(&mk_e(0, 0, true)).is_some_and(|v| v.len() >= 3) {
                Some(mk_e(0, 0, true))
            } else {
                None
            };
            if let Some(ek) = eldra_k
                && let Some((ef, em)) = self.eval_in_stratum(ek, s.proj_es, s.eff_res)
            {
                let base_opt = if s.minion_skills > 0 || s.spell_skills > 0 {
                    self.eval_in_stratum(direct, s.proj_es, s.eff_res)
                } else {
                    None
                };
                let (qf, qm) = match base_opt {
                    Some((bf, bm)) => (ef.max(bf), em.max(bm)),
                    None => (ef, em),
                };
                return Some((round_surface_div(qf), round_surface_div(qm)));
            }
        }

        if s.minion_skills == 0
            && s.spell_skills == 0
            && let Some(pts) = self.strata.get(&direct)
        {
            let max_es = pts.last().map(|p| p.proj_es).unwrap_or(0.0);
            if s.proj_es > max_es + 30.0 {
                return None;
            }
        }

        // Guard high-caster-suffix Focuses (e.g. 455 ES + T1 Cast Speed + T1 Spell Crit) from
        // collapsing onto dead-suffix 1c `f_es400_noskill` comps when the surface lacks real
        // Cast Speed / Spell Crit comps!
        if is_caster_focus
            && let Some(pts) = self.strata.get(&direct)
        {
            let st_dir = self.stratum_stats.get(&direct).copied().unwrap_or_default();
            let caster_comps = st_dir.focus_caster_comps;
            if caster_comps < 3 && s.eff_res > st_dir.max_res + 25.0 {
                return None;
            }
            if caster_comps >= 3 {
                // Evaluate strictly against caster comps (`cast_speed` / `spell_crit_*`) so
                // dead-suffix 1c `f_es400_noskill` Foci in the same `(0,0)` stratum cannot
                // dilute a T1 Cast Speed + T1 Spell Crit Focus or fill the 64-slot buffer!
                let mut weighted = [(0.0f64, 0.0f64); 64];
                let mut wn = 0usize;
                for p in pts {
                    let l = &self.surface.listings[p.listing_idx];
                    let is_caster_listing = l.cast_speed >= 12.0
                        || l.spell_crit_chance >= 35.0
                        || l.spell_crit_damage >= 18.0
                        || l.crit_score >= 40.0;
                    if !is_caster_listing {
                        continue;
                    }
                    let d_es = (p.proj_es - s.proj_es) / 34.0;
                    let d_res = (p.eff_res - s.eff_res) / 22.0;
                    let d_cast = (l.cast_speed - s.cast_speed) / 8.0;
                    let l_crit = l.spell_crit_chance.max(l.crit_score);
                    let s_crit = s.spell_crit_chance.max(s.crit_score);
                    let d_crit = (l_crit - s_crit) / 30.0;
                    let w = (-0.5
                        * (d_es * d_es
                            + 1.1 * d_res * d_res
                            + 0.9 * d_cast * d_cast
                            + 0.7 * d_crit * d_crit))
                        .exp()
                        .max(1e-4)
                        * p.age_weight;
                    if wn < weighted.len() {
                        weighted[wn] = (p.price_div, w);
                        wn += 1;
                    }
                }
                if wn >= 3 {
                    let (q_fast, q_fair) = robust_weighted_quantiles_cfg(
                        &weighted[..wn],
                        true,
                        slot_fair_quantile(SLOT_FOCUS),
                    );
                    if q_fair > 0.0 {
                        return Some((round_surface_div(q_fast), round_surface_div(q_fair)));
                    }
                }
            }
        }

        let res = if self.strata.get(&direct).is_some_and(|v| v.len() >= 4) {
            self.eval_in_stratum(direct, s.proj_es, s.eff_res)
        } else if s.minion_skills >= 2 {
            let ref_k = if self
                .strata
                .get(&mk(1, s.spell_skills))
                .is_some_and(|v| v.len() >= 3)
            {
                mk(1, s.spell_skills)
            } else {
                mk(1, 0)
            };
            let ratio = self.empirical_stratum_ratio(direct, ref_k)?;
            self.eval_in_stratum(ref_k, s.proj_es, s.eff_res)
                .map(|(f, m)| (f * ratio, m * ratio))
        } else if s.spell_skills >= 2 {
            let ref_k = if self
                .strata
                .get(&mk(s.minion_skills, 1))
                .is_some_and(|v| v.len() >= 3)
            {
                mk(s.minion_skills, 1)
            } else {
                mk(0, 1)
            };
            let ratio = self.empirical_stratum_ratio(direct, ref_k)?;
            self.eval_in_stratum(ref_k, s.proj_es, s.eff_res)
                .map(|(f, m)| (f * ratio, m * ratio))
        } else if s.minion_skills >= 1 && s.spell_skills >= 1 {
            match (
                self.eval_in_stratum(mk(1, 0), s.proj_es, s.eff_res),
                self.eval_in_stratum(mk(0, 1), s.proj_es, s.eff_res),
            ) {
                (Some(a), Some(b)) => Some((a.0.max(b.0), a.1.max(b.1))),
                (Some(a), None) => Some(a),
                (None, Some(b)) => Some(b),
                (None, None) => None,
            }
        } else if let Some(v) = self.eval_in_stratum(direct, s.proj_es, s.eff_res) {
            Some(v)
        } else {
            self.eval_in_stratum(mk(0, 0), s.proj_es, s.eff_res)
        };

        res.map(|(q_fast, q_fair)| (round_surface_div(q_fast), round_surface_div(q_fair)))
    }

    fn eval_body_state_opt(&self, s: ExtractedStateStats, meta: &ItemMeta) -> Option<(f64, f64)> {
        let socks = s.eff_sockets.clamp(2, 3);
        let b_tier = body_base_tier_from_meta(meta);
        let alt_bt = if b_tier >= 2 { 1 } else { 2 };
        let alt_sk = if socks >= 3 { 2 } else { 3 };
        let is_clean_3s_base = !s.fractured
            && !s.crafted
            && !s.desecrated
            && !s.fm_veiled
            && meta.ilvl >= 79
            && s.eff_sockets >= 3
            && meta.actual_quality >= 25
            && b_tier >= 2;
        let mk = |sk: u8, bt: u8, st_tier: u8| StratumKey {
            sockets: sk,
            spirit_tier: st_tier,
            base_tier: bt,
            ..Default::default()
        };
        let eval_for_sp = |st_tier: u8| -> Option<(f64, f64)> {
            let direct = mk(socks, b_tier, st_tier);
            if self.strata.get(&direct).is_some_and(|v| v.len() >= 3) {
                return self.eval_in_stratum(direct, s.proj_es, s.eff_res);
            }
            let alt_bt_k = mk(socks, alt_bt, st_tier);
            if self.strata.get(&alt_bt_k).is_some_and(|v| v.len() >= 3)
                && let Some(ratio) = self
                    .empirical_stratum_ratio(
                        mk(alt_sk, b_tier, st_tier),
                        mk(alt_sk, alt_bt, st_tier),
                    )
                    .or_else(|| {
                        self.empirical_stratum_ratio(mk(alt_sk, b_tier, 0), mk(alt_sk, alt_bt, 0))
                    })
                && let Some((f, m)) = self.eval_in_stratum(alt_bt_k, s.proj_es, s.eff_res)
            {
                return Some((f * ratio, m * ratio));
            }
            let alt_sk_k = mk(alt_sk, b_tier, st_tier);
            if self.strata.get(&alt_sk_k).is_some_and(|v| v.len() >= 3)
                && let Some(ratio) = self
                    .empirical_stratum_ratio(
                        mk(socks, alt_bt, st_tier),
                        mk(alt_sk, alt_bt, st_tier),
                    )
                    .or_else(|| {
                        self.empirical_stratum_ratio(mk(socks, b_tier, 0), mk(alt_sk, b_tier, 0))
                    })
                && let Some((f, m)) = self.eval_in_stratum(alt_sk_k, s.proj_es, s.eff_res)
            {
                return Some((f * ratio, m * ratio));
            }
            None
        };

        let direct_sp_populated = self
            .strata
            .get(&mk(socks, b_tier, s.spirit_tier))
            .is_some_and(|v| v.len() >= 3);
        let pair_opt = if direct_sp_populated {
            eval_for_sp(s.spirit_tier)
        } else if s.spirit_tier == 2 {
            eval_for_sp(2).or_else(|| {
                let ratio = self
                    .empirical_stratum_ratio(mk(socks, b_tier, 2), mk(socks, b_tier, 1))
                    .or_else(|| {
                        self.empirical_stratum_ratio(mk(socks, b_tier, 2), mk(socks, b_tier, 0))
                    })?;
                eval_for_sp(1)
                    .or_else(|| eval_for_sp(0))
                    .map(|(f, m)| (f * ratio, m * ratio))
            })
        } else if s.spirit_tier == 1 {
            eval_for_sp(1)
                .or_else(|| {
                    let ratio =
                        self.empirical_stratum_ratio(mk(socks, b_tier, 1), mk(socks, b_tier, 2))?;
                    eval_for_sp(2).map(|(f, m)| (f * ratio, m * ratio))
                })
                .or_else(|| eval_for_sp(0))
        } else {
            eval_for_sp(0)
        };

        let mut pair = match pair_opt {
            Some(p) => p,
            None if s.spirit_tier == 0 && is_clean_3s_base && self.clean_base_floor_div > 0.0 => (
                self.clean_base_floor_div * 0.85,
                self.clean_base_floor_div,
            ),
            None => return None,
        };

        if is_clean_3s_base && self.clean_base_floor_div > 0.0 {
            pair.1 = pair.1.max(self.clean_base_floor_div);
            pair.0 = pair.0.max(self.clean_base_floor_div * 0.85);
        }

        Some((round_surface_div(pair.0), round_surface_div(pair.1)))
    }

    fn eval_sceptre_state_opt(&self, s: ExtractedStateStats, meta: &ItemMeta) -> Option<(f64, f64)> {
        let bt = meta.sceptre_base_tier;
        let mk = |t: u8, m: u8| StratumKey {
            minion_skills: m,
            base_tier: t,
            ..Default::default()
        };
        let m = s.minion_skills.min(4);

        // Sceptre `+0 Minion` OOD Cap (`Plague Crusher`):
        // A `+0 Minion` Sceptre with high Spirit (and without genuine Ally/Aura chase `eff_res >= 65`)
        // MUST NOT escape OOD to a `6d` GBDT hallucination! Keep it grounded in `m == 0` surface comps
        // and capped `<= 1.0d`.
        if m == 0 && s.eff_res < 65.0 {
            let m0_key = [mk(bt, 0), mk(SCEPTRE_TIER_META, 0), mk(0, 0), mk(SCEPTRE_TIER_RATTLING, 0)]
                .into_iter()
                .find(|k| self.strata.get(k).is_some_and(|v| !v.is_empty()));
            if let Some(k0) = m0_key {
                let max_sp = self.strata[&k0]
                    .last()
                    .map(|p| p.proj_es)
                    .unwrap_or(s.proj_es);
                let clamped_sp = s.proj_es.min(max_sp);
                if let Some((f, v)) = self.eval_in_stratum(k0, clamped_sp, s.eff_res) {
                    let cap_fair = v.min(1.0);
                    let cap_fast = f.min(cap_fair * 0.85).min(0.85);
                    return Some((round_surface_div(cap_fast), round_surface_div(cap_fair)));
                }
            }
            // Surface is populated (e.g. only +3/+4 Minion strata fetched) — keep +0 Minion grounded!
            return Some((0.15, 0.25));
        }

        // High-Spirit OOD guard for genuine `+3/+4` Minion or Ally/Aura chase Sceptres
        if s.proj_es >= 145.0
            && let Some(pts) = self.strata.get(&mk(bt, m))
        {
            let max_sp = pts.last().map(|p| p.proj_es).unwrap_or(0.0);
            if s.proj_es > max_sp + 30.0 {
                return None;
            }
        }
        self.eval_in_stratum(mk(bt, m), s.proj_es, s.eff_res)
            .or_else(|| {
                if m >= 4 {
                    let ratio = self.empirical_stratum_ratio(mk(bt, 4), mk(bt, 3))?;
                    self.eval_in_stratum(mk(bt, 3), s.proj_es, s.eff_res)
                        .map(|(f, v)| (f * ratio, v * ratio))
                } else if m == 3 {
                    let ratio = self.empirical_stratum_ratio(mk(bt, 3), mk(bt, 4))?;
                    self.eval_in_stratum(mk(bt, 4), s.proj_es, s.eff_res)
                        .map(|(f, v)| (f * ratio, v * ratio))
                } else {
                    self.eval_in_stratum(mk(bt, 0), s.proj_es, s.eff_res)
                }
            })
            .map(|(f, v)| (round_surface_div(f), round_surface_div(v)))
    }

    /// Multi-dimensional Ring kernel accounting distinctly for `max_life`, `flat_es`, `chaos_res`,
    /// `ele_res`, `rarity`, `minion_score`, `eff_quality` (`Essence of the Breach`), `rithva_reseff`,
    /// and open-affix craftability — strictly zero heap allocation using contiguous `RingPointFast`
    /// slices and stack-resident [`TopK64`].
    fn eval_ring_stratum(&self, key: StratumKey, s: ExtractedStateStats) -> Option<(f64, f64)> {
        let pts = self.ring_strata.get(&key)?;
        if pts.is_empty() {
            return None;
        }
        let target_is_minion = s.minion_score >= 25.0;
        let target_q = s.eff_quality as f64;
        let s_mcnt = s.minion_mod_count as f64;
        let s_proj_eff = if target_is_minion {
            (s.proj_es - s.max_life * 0.5 - s.flat_es * 1.4).max(0.0)
        } else {
            s.proj_es
        };
        let s_res_eff = if target_is_minion {
            (s.eff_res - s.max_life * 0.35).max(0.0)
        } else {
            s.eff_res
        };

        let mut top = TopK64::new();
        for p in pts {
            // On Minion Rings (`target_is_minion`), `rg_minion_*` Trade2 queries filter by Minion
            // stats rather than Life/ES, so ~98% of real Minion Ring comps have `life=0, es=0`
            // while an occasional `10d` listing carries Life. Use minion-anchored `proj`/`res` and
            // gentle secondary Life/ES weights so rolling Life/ES on a cheap Q20 dual-crit ring
            // NEVER crushes 22 real `0-Life` comps below `w_floor` to hijack the quantile onto one
            // `10d` outlier!
            let p_proj_eff = if target_is_minion {
                (p.proj_es - p.max_life * 0.5 - p.flat_es * 1.4).max(0.0)
            } else {
                p.proj_es
            };
            let p_res_eff = if target_is_minion {
                (p.eff_res - p.max_life * 0.35).max(0.0)
            } else {
                p.eff_res
            };
            let d_proj = (p_proj_eff - s_proj_eff) / 36.0;
            let d_res = (p_res_eff - s_res_eff) / 42.0;
            let (d_life, w_life, d_es, w_es) = if target_is_minion {
                (
                    (p.max_life - s.max_life) / 90.0,
                    0.10,
                    (p.flat_es - s.flat_es) / 55.0,
                    0.10,
                )
            } else {
                (
                    (p.max_life - s.max_life) / 42.0,
                    0.85,
                    (p.flat_es - s.flat_es) / 26.0,
                    0.85,
                )
            };
            let d_chaos = (p.chaos_res - s.chaos_res) / 11.0;
            let d_ele = (p.ele_res - s.ele_res) / 38.0;
            let d_rar = (p.rarity - s.rarity) / 20.0;
            let d_rithva = (p.rithva_reseff - s.rithva_reseff) / 4.0;
            let d_qual = if target_q >= 35.0 || p.l_q >= 35.0 {
                (p.l_q - target_q) / 14.0
            } else {
                0.0
            };

            let mut dist2 = 0.60 * d_proj * d_proj
                + 0.75 * d_res * d_res
                + w_life * d_life * d_life
                + w_es * d_es * d_es
                + 0.80 * d_chaos * d_chaos
                + 0.55 * d_ele * d_ele
                + 0.85 * d_rar * d_rar
                + 1.25 * d_rithva * d_rithva
                + 0.90 * d_qual * d_qual;

            if target_is_minion {
                let d_min = (p.eff_minion_score - s.minion_score) / 34.0;
                let d_mcc = if s.minion_crit_chance > 0.0 || p.minion_crit_chance > 0.0 {
                    (p.minion_crit_chance - s.minion_crit_chance) / 10.0
                } else {
                    0.0
                };
                let d_mcd = if s.minion_crit_damage > 0.0 || p.minion_crit_damage > 0.0 {
                    (p.minion_crit_damage - s.minion_crit_damage) / 7.5
                } else {
                    0.0
                };
                let d_mdmg = if s.minion_dmg > 0.0 || p.minion_dmg > 0.0 {
                    (p.minion_dmg - s.minion_dmg) / 9.0
                } else {
                    0.0
                };
                let d_mspd = if s.minion_speed > 0.0 || p.minion_speed > 0.0 {
                    (p.minion_speed - s.minion_speed) / 2.5
                } else {
                    0.0
                };
                let d_mlife = if s.minion_life > 0.0 || p.minion_life > 0.0 {
                    (p.minion_life - s.minion_life) / 9.0
                } else {
                    0.0
                };
                let d_mcnt = if s_mcnt >= 2.0 || p.minion_mod_count >= 2.0 {
                    (p.minion_mod_count - s_mcnt) / 0.75
                } else {
                    0.0
                };
                dist2 += 1.15 * d_min * d_min
                    + 1.25 * d_mcc * d_mcc
                    + 1.25 * d_mcd * d_mcd
                    + 1.10 * d_mdmg * d_mdmg
                    + 1.45 * d_mspd * d_mspd
                    + 0.75 * d_mlife * d_mlife
                    + 1.30 * d_mcnt * d_mcnt;
            }
            top.push(dist2, p.price_div, p.age_weight);
        }

        let mut weighted = [(0.0f64, 0.0f64); 64];
        let wn = top.to_weighted(&mut weighted);
        if wn == 0 {
            return None;
        }
        cap_single_outlier_weights(&mut weighted[..wn]);

        let (mut q_fast, mut q_fair) =
            robust_weighted_quantiles_cfg(&weighted[..wn], true, slot_fair_quantile(SLOT_RING));

        // Craftability preservation for high-T1 open-affix Rings (e.g. 3-4 mod Amethyst Ring with
        // T1 Life + T1 ES + High Ele Res and open suffix/prefix for Desecrate/Exalt/Rithva).
        if !s.fractured && !s.crafted && s.open_affixes >= 1 && s.max_life >= 70.0 && s.flat_es >= 35.0
        {
            let craft_boost = 1.0 + 0.08 * (s.open_affixes.min(2) as f64);
            q_fast *= craft_boost;
            q_fair *= craft_boost;
        }

        Some((round_surface_div(q_fast), round_surface_div(q_fair)))
    }

    fn eval_ring_state_opt(&self, s: ExtractedStateStats, meta: &ItemMeta) -> Option<(f64, f64)> {
        let bt = ring_base_tier_from_meta(meta);
        let is_minion = u8::from(s.minion_score >= 25.0);
        let is_rithva = u8::from(s.rithva_reseff > 0.0);
        let mk = |t: u8, m: u8, r: u8| StratumKey {
            base_tier: t,
            minion_skills: m,
            spirit_tier: r,
            ..Default::default()
        };

        // High-Quality / `Essence of the Breach` Q40-Q60% Rings (O(1) precomputed surface counts!):
        // - 60%-cap Breach Rings (`eff_quality >= 50` or `is_breach_ring && has_max_quality_20`):
        //   require >= 3 Q50+ or Breach+Essence-of-the-Breach comps (else clean OOD fallback!).
        // - 40%-cap Rings (`eff_quality >= 35`): require >= 3 Q35+ / Breach-Quality comps.
        let needs_q60 = meta.actual_quality >= 50
            || s.eff_quality >= 50
            || (meta.is_breach_ring && s.has_max_quality_20);
        if needs_q60 {
            let q60_comps = if is_minion == 1 {
                self.ring_q60_comps_minion
            } else {
                self.ring_q60_comps_all
            };
            if q60_comps < 3 {
                return None;
            }
        } else {
            let needs_q40 =
                meta.actual_quality >= 35 || s.eff_quality >= 35 || s.has_max_quality_20;
            if needs_q40 {
                let q40_comps = if is_minion == 1 {
                    self.ring_q40_comps_minion
                } else {
                    self.ring_q40_comps_all
                };
                if q40_comps < 3 {
                    return None;
                }
            }
        }

        // Rithva Bloodmark Rings (`Reservation Efficiency of Skills`) require >= 3 Rithva comps!
        if is_rithva == 1 {
            let r_key = [mk(bt, is_minion, 1), mk(0, is_minion, 1), mk(0, 0, 1)]
                .into_iter()
                .find(|k| self.strata.get(k).is_some_and(|v| v.len() >= 3))?;
            return self.eval_ring_stratum(r_key, s);
        }

        // Minion Rings MUST ONLY price against populated Minion Ring strata (`n >= 3`)!
        if is_minion == 1 {
            let has_breach_speed_combo = s.minion_speed >= 6.0
                && s.minion_mod_count >= 3
                && (s.minion_dmg >= 18.0
                    || s.minion_crit_chance >= 30.0
                    || s.minion_crit_damage >= 20.0);
            let candidates = [mk(bt, 1, 0), mk(0, 1, 0), mk(2, 1, 0)];
            // Prefer exact base-tier stratum, but for rare 3-4 Minion-mod Breach Speed rings on
            // scarce bases (e.g. Unset/Breach Ring) fall back to `Standard Ring (Minion)` when the
            // base-specific stratum lacks >= 3 matching 3+ mod Breach Speed comps!
            let m_key = if has_breach_speed_combo {
                candidates.into_iter().find(|k| {
                    self.strata.get(k).is_some_and(|v| v.len() >= 3)
                        && self
                            .stratum_stats
                            .get(k)
                            .is_some_and(|st| st.breach_speed_comps >= 3)
                })?
            } else {
                candidates
                    .into_iter()
                    .find(|k| self.strata.get(k).is_some_and(|v| v.len() >= 3))?
            };
            if let Some(&st) = self.stratum_stats.get(&m_key) {
                if s.proj_es > st.max_proj + 70.0 || s.eff_res > st.max_res + 65.0 {
                    return None;
                }
                // Dual-T1 Minion Crit (`>= 35%` Crit Chance AND `>= 24%` Crit Damage Bonus)
                // or Dual Minion Crit + Rarity/Minion Dmg rings (e.g. `Storm Loop`) MUST NOT
                // collapse onto 1-mod / T3-crit `5c` rings when the surface lacks >= 3 matching
                // dual-T1 crit comps — trigger clean OOD fallback to Ring GBDT!
                let has_dual_t1_crit =
                    s.minion_crit_chance >= 35.0 && s.minion_crit_damage >= 24.0;
                let has_dual_crit_chase = s.minion_crit_chance >= 30.0
                    && s.minion_crit_damage >= 20.0
                    && (s.rarity >= 14.0 || s.minion_dmg >= 14.0);
                if has_dual_t1_crit {
                    let dual_t1_comps = if s.rarity >= 14.0 && s.minion_dmg >= 12.0 {
                        st.dual_t1_chase_comps
                    } else {
                        st.dual_t1_comps
                    };
                    if dual_t1_comps < 3 {
                        return None;
                    }
                } else if has_dual_crit_chase && st.dual_chase_comps < 3 {
                    return None;
                }
            }
            return self.eval_ring_stratum(m_key, s);
        }

        let target_key = [mk(bt, 0, 0), mk(0, 0, 0), mk(2, 0, 0)]
            .into_iter()
            .find(|k| self.strata.get(k).is_some_and(|v| !v.is_empty()))?;
        if let Some(&st) = self.stratum_stats.get(&target_key) {
            if s.proj_es > st.max_proj + 35.0 || s.eff_res > st.max_res + 25.0 {
                return None;
            }
            // High-Rarity + Chaos Res Gold/Rarity Rings cannot price off 0-rarity resist-only strata.
            if ((s.rarity >= 28.0 && s.chaos_res >= 12.0) || s.rarity >= 34.0)
                && st.hi_rarity_comps < 3
            {
                return None;
            }
            // High-T1 Amethyst / Life + ES + High Res Rings (`05_ring`) MUST NOT collapse onto
            // 4ex Gold Rings (which have high Rarity and ~0 Life/ES)! Require >= 3 Life/ES comps.
            if s.max_life >= 70.0
                && s.flat_es >= 35.0
                && s.rarity < 15.0
                && st.life_es_comps < 3
            {
                return None;
            }
        }
        self.eval_ring_stratum(target_key, s)
    }

    /// Multi-dimensional Belt evaluation separating `chaos_res` cleanly from `ele_res` (so
    /// `Void Flux` converting Ele Res -> T1 Chaos Res gets true positive EV on Belt!), plus
    /// `charm_slots`, `Sevira` Bloodmark, and `Minion` Belt coverage — strictly zero heap alloc.
    fn eval_belt_state_opt(&self, s: ExtractedStateStats) -> Option<(f64, f64)> {
        let is_minion = u8::from(s.has_melee_splash || s.minion_score >= 25.0);
        let is_sevira = u8::from(s.has_sevira);
        let key = StratumKey {
            minion_skills: is_minion,
            spirit_tier: is_sevira,
            ..Default::default()
        };
        let eff_key = if self.belt_strata.contains_key(&key) {
            key
        } else if is_sevira == 1 {
            return None;
        } else {
            StratumKey {
                minion_skills: is_minion,
                spirit_tier: 0,
                ..Default::default()
            }
        };
        let pts = self.belt_strata.get(&eff_key)?;
        let st = self.stratum_stats.get(&eff_key).copied().unwrap_or_default();

        if (is_minion == 1 || is_sevira == 1) && pts.len() < 3 {
            return None;
        }
        if s.proj_es > st.max_proj + 45.0 || s.eff_res > st.max_res + 35.0 {
            return None;
        }

        // If item has high explicit Chaos Res (`>= 15%`) and the Belt surface has `< 3` Chaos Res
        // comps (`l.chaos_res >= 12%`), signal None (GBDT fallback) rather than pricing off 0-Chaos belts!
        if is_minion == 0 && is_sevira == 0 && s.chaos_res >= 15.0 && st.belt_chaos_comps < 3 {
            return None;
        }

        let s_charm = s.charm_slots as f64;
        let mut top = TopK64::new();
        for p in pts {
            let d_proj = (p.proj_es - s.proj_es) / 45.0;
            let d_ele = (p.ele_res - s.ele_res) / 35.0;
            // Tight Chaos Res bandwidth (`6.5%`) separates `0%` Chaos Res (`bl_life_res`) from
            // `18-27%` Chaos Res (`bl_life_res_chaos`) instead of collapsing them into `eff_res`!
            let d_chaos = (p.chaos_res - s.chaos_res) / 6.5;
            let d_charm = (p.charm_slots - s_charm) / 0.8;
            let d_min = if is_minion == 1 {
                (p.eff_minion_score - s.minion_score) / 35.0
            } else {
                0.0
            };
            let dist2 = 0.70 * d_proj * d_proj
                + 0.65 * d_ele * d_ele
                + 1.40 * d_chaos * d_chaos
                + 0.45 * d_charm * d_charm
                + 1.00 * d_min * d_min;
            top.push(dist2, p.price_div, p.age_weight);
        }

        let mut weighted = [(0.0f64, 0.0f64); 64];
        let wn = top.to_weighted(&mut weighted);
        if wn == 0 {
            return None;
        }
        let (q_fast, q_fair) =
            robust_weighted_quantiles_cfg(&weighted[..wn], true, slot_fair_quantile(SLOT_BELT));
        Some((round_surface_div(q_fast), round_surface_div(q_fair)))
    }

    fn eval_wand_state_opt(&self, s: ExtractedStateStats) -> Option<(f64, f64)> {
        let sp = s.spell_skills.min(5);
        let mk = |l: u8| StratumKey {
            spell_skills: l,
            ..Default::default()
        };
        if let Some(&st) = self.stratum_stats.get(&mk(sp))
            && is_upper_ood_stats(st, s.proj_es, s.eff_res, 45.0, 40.0)
        {
            return None;
        }
        self.eval_in_stratum(mk(sp), s.proj_es, s.eff_res)
            .or_else(|| {
                if sp >= 5 {
                    let &st = self.stratum_stats.get(&mk(4))?;
                    if is_upper_ood_stats(st, s.proj_es, s.eff_res, 45.0, 40.0) {
                        return None;
                    }
                    let ratio = self.empirical_stratum_ratio(mk(5), mk(4))?;
                    self.eval_in_stratum(mk(4), s.proj_es, s.eff_res)
                        .map(|(f, v)| (f * ratio, v * ratio))
                } else if sp == 4 {
                    let &st = self.stratum_stats.get(&mk(3))?;
                    if is_upper_ood_stats(st, s.proj_es, s.eff_res, 45.0, 40.0) {
                        return None;
                    }
                    let ratio = self.empirical_stratum_ratio(mk(4), mk(3))?;
                    self.eval_in_stratum(mk(3), s.proj_es, s.eff_res)
                        .map(|(f, v)| (f * ratio, v * ratio))
                } else {
                    let &st = self.stratum_stats.get(&mk(0))?;
                    if is_upper_ood_stats(st, s.proj_es, s.eff_res, 45.0, 40.0) {
                        return None;
                    }
                    self.eval_in_stratum(mk(0), s.proj_es, s.eff_res)
                }
            })
            .map(|(f, v)| (round_surface_div(f), round_surface_div(v)))
    }

    fn eval_quarterstaff_state_opt(
        &self,
        s: ExtractedStateStats,
        _meta: &ItemMeta,
    ) -> Option<(f64, f64)> {
        let sk = s.eff_sockets.clamp(1, 3);
        let mk = |k: u8| StratumKey {
            sockets: k,
            ..Default::default()
        };
        let target_k = [mk(sk), mk(2)]
            .into_iter()
            .find(|k| self.strata.get(k).is_some_and(|v| !v.is_empty()))?;
        if let Some(&st) = self.stratum_stats.get(&target_k)
            && is_upper_ood_stats(st, s.proj_es, s.eff_res, 100.0, 50.0)
        {
            return None;
        }
        self.eval_in_stratum(target_k, s.proj_es, s.eff_res)
            .map(|(f, v)| (round_surface_div(f), round_surface_div(v)))
    }

    fn eval_bow_state_opt(&self, s: ExtractedStateStats, _meta: &ItemMeta) -> Option<(f64, f64)> {
        let sk = s.eff_sockets.clamp(1, 2);
        let pb = if s.proj_skills >= 4 { 4 } else { 0 };
        let mk = |k: u8, p: u8| StratumKey {
            sockets: k,
            proj_skills: p,
            ..Default::default()
        };
        let target_k = [mk(sk, pb), mk(2, pb), mk(2, 0)]
            .into_iter()
            .find(|k| self.strata.get(k).is_some_and(|v| !v.is_empty()))?;
        if let Some(&st) = self.stratum_stats.get(&target_k)
            && is_upper_ood_stats(st, s.proj_es, s.eff_res, 90.0, 50.0)
        {
            return None;
        }
        self.eval_in_stratum(target_k, s.proj_es, s.eff_res)
            .map(|(f, v)| (round_surface_div(f), round_surface_div(v)))
    }

    fn eval_quiver_state_opt(&self, s: ExtractedStateStats) -> Option<(f64, f64)> {
        let p = s.proj_skills.min(1);
        let mk = |pr: u8, ulaman: bool| StratumKey {
            proj_skills: pr,
            has_grenade: ulaman,
            ..Default::default()
        };
        let target_k = if s.has_ulaman_proj_to_bow {
            // Ulaman (`Projectile Speed also applies to Damage with Bows`) MUST match Ulaman
            // comps; never collapse onto non-Ulaman junk Quivers!
            [mk(p, true), mk(0, true)]
                .into_iter()
                .find(|k| self.strata.get(k).is_some_and(|v| v.len() >= 3))?
        } else {
            [mk(p, false), mk(0, false)]
                .into_iter()
                .find(|k| self.strata.get(k).is_some_and(|v| v.len() >= 3))?
        };
        let pts = self.strata.get(&target_k)?;
        let &st = self.stratum_stats.get(&target_k)?;
        if is_upper_ood_stats(st, s.proj_es, s.eff_res, 15.0, 15.0) {
            return None;
        }
        // High-DPS endgame Deadeye Quiver guard: require >= 3 closely comparable high-DPS listings
        // so a 5xT1 Quiver (e.g. T1 Phys + T1 Light + T1 Proj Speed + T1 AS + T1 Crit Multi) NEVER
        // collapses onto 1ex-5ex mid-tier Quivers — cleanly delegating to Quiver GBDT instead.
        if s.proj_es >= 165.0 {
            let local_hi = pts
                .iter()
                .filter(|pt| pt.proj_es >= s.proj_es - 25.0 && pt.eff_res >= s.eff_res - 25.0)
                .count();
            if local_hi < 3 {
                return None;
            }
        }
        self.eval_in_stratum(target_k, s.proj_es, s.eff_res)
            .map(|(f, v)| (round_surface_div(f), round_surface_div(v)))
    }

    fn eval_jewel_state_opt(&self, s: ExtractedStateStats, meta: &ItemMeta) -> Option<(f64, f64)> {
        let bt = jewel_base_tier_from_meta(meta);
        let mk = |t: u8| StratumKey {
            base_tier: t,
            ..Default::default()
        };
        let target_k = [mk(bt), mk(0)]
            .into_iter()
            .find(|k| self.strata.get(k).is_some_and(|v| !v.is_empty()))?;
        if let Some(&st) = self.stratum_stats.get(&target_k)
            && is_upper_ood_stats(st, s.proj_es, s.eff_res, 40.0, 35.0)
        {
            return None;
        }
        self.eval_in_stratum(target_k, s.proj_es, s.eff_res)
            .map(|(f, v)| (round_surface_div(f), round_surface_div(v)))
    }

    fn eval_amulet_state_opt(&self, s: ExtractedStateStats) -> Option<(f64, f64)> {
        let mk = |m: u8, sp: u8, me: u8, pr: u8| StratumKey {
            minion_skills: m,
            spell_skills: sp,
            melee_skills: me,
            proj_skills: pr,
            ..Default::default()
        };
        let mk0_rarity = StratumKey {
            base_tier: 1,
            ..Default::default()
        };
        let direct = mk(s.minion_skills, s.spell_skills, s.melee_skills, s.proj_skills);
        let max_skill = s
            .minion_skills
            .max(s.spell_skills)
            .max(s.melee_skills)
            .max(s.proj_skills);

        let eval_matching_plus3 = || -> Option<(f64, f64)> {
            let mut best: Option<(f64, f64)> = None;
            let candidates = [
                (s.minion_skills >= 3, mk(3, 0, 0, 0)),
                (s.spell_skills >= 3, mk(0, 3, 0, 0)),
                (s.melee_skills >= 3, mk(0, 0, 3, 0)),
                (s.proj_skills >= 3, mk(0, 0, 0, 3)),
            ];
            for (active, k3) in candidates {
                if active
                    && self.strata.get(&k3).is_some_and(|v| v.len() >= 3)
                    && let Some(v) = self.eval_in_stratum(k3, s.proj_es, s.eff_res)
                {
                    best = Some(match best {
                        Some((bf, bm)) if bm >= v.1 => (bf, bm),
                        _ => v,
                    });
                }
            }
            best
        };

        let (mut q_fast, mut q_fair) = if max_skill == 0 && s.rarity >= 30.0 {
            if !self.strata.get(&mk0_rarity).is_some_and(|v| v.len() >= 3) {
                return None;
            }
            let max_res = self
                .stratum_stats
                .get(&mk0_rarity)
                .map(|st| st.max_res)
                .unwrap_or(0.0);
            if s.eff_res > max_res + 40.0 {
                return None;
            }
            self.eval_in_stratum(mk0_rarity, s.proj_es, s.eff_res)?
        } else if max_skill == 0 {
            let k0 = mk(0, 0, 0, 0);
            if !self.strata.get(&k0).is_some_and(|v| v.len() >= 3) {
                return None;
            }
            let max_res = self
                .stratum_stats
                .get(&k0)
                .map(|st| st.max_res)
                .unwrap_or(0.0);
            if s.eff_res > max_res + 35.0 {
                return None;
            }
            self.eval_in_stratum(k0, s.proj_es, s.eff_res)?
        } else if self.strata.get(&direct).is_some_and(|v| v.len() >= 3) {
            self.eval_in_stratum(direct, s.proj_es, s.eff_res)?
        } else if max_skill >= 3 {
            eval_matching_plus3()?
        } else {
            let ratio = self.empirical_stratum_ratio(direct, mk(0, 0, 0, 0))?;
            self.eval_in_stratum(mk(0, 0, 0, 0), s.proj_es, s.eff_res)
                .map(|(f, m)| (f * ratio, m * ratio))?
        };

        if max_skill >= 1
            && self
                .strata
                .get(&mk(0, 0, 0, 0))
                .is_some_and(|v| v.len() >= 3)
            && let Some((f0, m0)) = self.eval_in_stratum(mk(0, 0, 0, 0), s.proj_es, s.eff_res)
            && q_fair < m0
        {
            q_fair = m0;
            q_fast = q_fast.max(f0);
        }

        Some((round_surface_div(q_fast), round_surface_div(q_fair)))
    }

    fn eval_two_hand_sword_state_opt(
        &self,
        s: ExtractedStateStats,
        meta: &ItemMeta,
    ) -> Option<(f64, f64)> {
        let socks = s.eff_sockets.clamp(1, 3);
        let sock_key = socks.clamp(2, 3);
        let skill_b = bucket_sword_skill(s.melee_skills);
        let mk = |sk: u8, sk_b: u8| StratumKey {
            sockets: sk,
            melee_skills: sk_b,
            ..Default::default()
        };
        let eval_at_sock = |sk: u8, sb: u8| -> Option<(f64, f64)> {
            let direct = mk(sk, sb);
            if self.strata.get(&direct).is_some_and(|v| v.len() >= 3) {
                return self.eval_in_stratum(direct, s.proj_es, s.eff_res);
            }
            let ref_candidates: &[u8] = if sb >= 4 {
                &[3, 0]
            } else if sb == 3 {
                &[4, 0]
            } else {
                &[3, 4]
            };
            for &ref_sb in ref_candidates {
                if let Some(ratio) = self.empirical_stratum_ratio(direct, mk(sk, ref_sb))
                    && let Some((f, m)) = self.eval_in_stratum(mk(sk, ref_sb), s.proj_es, s.eff_res)
                {
                    return Some((f * ratio, m * ratio));
                }
            }
            None
        };

        let (mut q_fast, mut q_fair) = if let Some(v) = eval_at_sock(socks, skill_b) {
            v
        } else {
            let alt_sk = if socks >= 3 { 2 } else if socks == 2 { 3 } else { 2 };
            let ratio = self
                .empirical_stratum_ratio(mk(socks, skill_b), mk(alt_sk, skill_b))
                .or_else(|| self.empirical_stratum_ratio(mk(socks, 3), mk(alt_sk, 3)))
                .or_else(|| self.empirical_stratum_ratio(mk(socks, 0), mk(alt_sk, 0)))?;
            eval_at_sock(alt_sk, skill_b).map(|(f, m)| (f * ratio, m * ratio))?
        };

        if skill_b >= 3
            && self.strata.get(&mk(sock_key, 0)).is_some_and(|v| v.len() >= 3)
            && let Some((f0, m0)) = self.eval_in_stratum(mk(sock_key, 0), s.proj_es, s.eff_res)
            && q_fair < m0
        {
            q_fair = m0;
            q_fast = q_fast.max(f0);
        }

        if !s.fractured
            && !s.crafted
            && !s.desecrated
            && !s.fm_veiled
            && meta.ilvl >= 82
            && socks >= 2
            && s.proj_es >= 680.0
            && self.clean_base_floor_div > 0.0
        {
            q_fair = q_fair.max(self.clean_base_floor_div);
            q_fast = q_fast.max(self.clean_base_floor_div * 0.85);
        }

        Some((round_surface_div(q_fast), round_surface_div(q_fair)))
    }

    fn eval_crossbow_state_opt(
        &self,
        s: ExtractedStateStats,
        _meta: &ItemMeta,
    ) -> Option<(f64, f64)> {
        let socks = s.eff_sockets.clamp(1, 2);
        let proj_b = bucket_xbow_proj(s.proj_skills);
        let mk = |sk: u8, pb: u8, gr: bool| StratumKey {
            sockets: sk,
            proj_skills: pb,
            has_grenade: gr,
            ..Default::default()
        };

        let eval_proj = |sk: u8, pb: u8, gr: bool| -> Option<(f64, f64)> {
            let direct = mk(sk, pb, gr);
            if self.strata.get(&direct).is_some_and(|v| v.len() >= 3) {
                return self.eval_in_stratum(direct, s.proj_es, s.eff_res);
            }
            if gr {
                let base_k = mk(sk, pb, false);
                if self.strata.get(&base_k).is_some_and(|v| v.len() >= 3) {
                    let ratio = self.empirical_stratum_ratio(direct, base_k).unwrap_or(1.0);
                    return self
                        .eval_in_stratum(base_k, s.proj_es, s.eff_res)
                        .map(|(f, m)| (f * ratio, m * ratio));
                }
                None
            } else {
                let gr_k = mk(sk, pb, true);
                let ratio = self.empirical_stratum_ratio(direct, gr_k)?;
                self.eval_in_stratum(gr_k, s.proj_es, s.eff_res)
                    .map(|(f, m)| (f * ratio, m * ratio))
            }
        };

        let eval_at_sock = |sk: u8| -> Option<(f64, f64)> {
            eval_proj(sk, proj_b, s.has_grenade).or_else(|| {
                let ref_pb = if proj_b >= 5 {
                    0
                } else if proj_b == 0 {
                    5
                } else {
                    0
                };
                let ratio = self.empirical_stratum_ratio(
                    mk(sk, proj_b, s.has_grenade),
                    mk(sk, ref_pb, s.has_grenade),
                )?;
                eval_proj(sk, ref_pb, s.has_grenade).map(|(f, m)| (f * ratio, m * ratio))
            })
        };

        let (mut q_fast, mut q_fair) = if let Some(v) = eval_at_sock(socks) {
            v
        } else {
            let alt_sk = if socks >= 2 { 1 } else { 2 };
            let ratio = self
                .empirical_stratum_ratio(mk(socks, proj_b, false), mk(alt_sk, proj_b, false))
                .or_else(|| {
                    self.empirical_stratum_ratio(mk(socks, 0, false), mk(alt_sk, 0, false))
                })?;
            eval_at_sock(alt_sk).map(|(f, m)| (f * ratio, m * ratio))?
        };

        if proj_b >= 5
            && self
                .strata
                .get(&mk(socks.max(2), 0, false))
                .is_some_and(|v| v.len() >= 3)
            && let Some((f0, m0)) = eval_proj(socks.max(2), 0, false)
            && q_fair < m0
        {
            q_fair = m0;
            q_fast = q_fast.max(f0);
        }

        if s.has_grenade
            && self
                .strata
                .get(&mk(socks.max(2), proj_b, false))
                .is_some_and(|v| v.len() >= 3)
            && let Some((fn_g, mn_g)) =
                self.eval_in_stratum(mk(socks.max(2), proj_b, false), s.proj_es, s.eff_res)
            && q_fair < mn_g
        {
            q_fair = mn_g;
            q_fast = q_fast.max(fn_g);
        }

        Some((round_surface_div(q_fast), round_surface_div(q_fair)))
    }

    /// Return the top `limit` closest live Trade2 listings matching `st`.
    pub fn matching_comps(
        &self,
        st: &CraftState,
        meta: &ItemMeta,
        limit: usize,
    ) -> Vec<SurfaceCompMatch> {
        if limit == 0 || !self.covers_item(meta) {
            return Vec::new();
        }
        let s = Self::extract_state_stats(st, meta);

        let key = match self.slot_id {
            SLOT_BOOTS => {
                let socks = s.eff_sockets.min(2);
                if s.ms_tier == 0 {
                    let mut bases: Vec<&SurfaceListing> = self
                        .surface
                        .listings
                        .iter()
                        .filter(|l| {
                            !l.corrupted
                                && !l.fractured
                                && l.sockets >= 2
                                && l.ilvl >= 82
                                && (l.source_query == "s2_i82_base_floor" || l.ms < 25)
                        })
                        .collect();
                    bases.sort_by(|a, b| a.price_div.total_cmp(&b.price_div));
                    return bases
                        .into_iter()
                        .take(limit)
                        .map(|l| listing_to_comp_match(l, SLOT_BOOTS, &self.surface.slot_key))
                        .collect();
                }
                let direct = StratumKey {
                    sockets: socks,
                    ms_tier: s.ms_tier,
                    has_horror: s.has_horror,
                    ..Default::default()
                };
                if self.strata.get(&direct).is_some_and(|v| v.len() >= 2) {
                    direct
                } else {
                    StratumKey {
                        has_horror: true,
                        ..direct
                    }
                }
            }
            SLOT_GLOVES if self.is_str_gloves() => {
                let socks = s.eff_sockets.clamp(1, 2);
                let m = s.melee_skills.min(2);
                let mk = |sk: u8, ml: u8, hor: bool| StratumKey {
                    sockets: sk,
                    melee_skills: ml,
                    has_horror: hor,
                    ..Default::default()
                };
                [
                    mk(socks, m, s.has_horror),
                    mk(socks, m, false),
                    mk(socks, 0, s.has_horror),
                    mk(2, m, false),
                    mk(1, m, false),
                    mk(1, 0, false),
                ]
                .into_iter()
                .find(|k| self.strata.get(k).is_some_and(|v| !v.is_empty()))
                .unwrap_or_default()
            }
            SLOT_GLOVES => {
                let socks = s.eff_sockets.clamp(1, 2);
                let direct = StratumKey {
                    sockets: socks,
                    has_horror: s.has_horror,
                    ..Default::default()
                };
                if socks == 1 {
                    let k1_nh = StratumKey {
                        sockets: 1,
                        has_horror: false,
                        ..Default::default()
                    };
                    let k2_nh = StratumKey {
                        sockets: 2,
                        has_horror: false,
                        ..Default::default()
                    };
                    [direct, k1_nh, k2_nh]
                        .into_iter()
                        .find(|k| self.strata.get(k).is_some_and(|v| v.len() >= 2))
                        .unwrap_or(k1_nh)
                } else if self.strata.get(&direct).is_some_and(|v| v.len() >= 2) {
                    direct
                } else {
                    StratumKey {
                        sockets: 2,
                        has_horror: true,
                        ..Default::default()
                    }
                }
            }
            SLOT_HELMET => {
                let socks = s.eff_sockets.clamp(1, 2);
                let alt_sk = if socks >= 2 { 1 } else { 2 };
                let mk = |sk: u8, m: u8| StratumKey {
                    sockets: sk,
                    minion_skills: m,
                    ..Default::default()
                };
                let direct = mk(socks, s.minion_skills);
                if self.strata.get(&direct).is_some_and(|v| !v.is_empty()) {
                    direct
                } else if self
                    .strata
                    .get(&mk(alt_sk, s.minion_skills))
                    .is_some_and(|v| !v.is_empty())
                {
                    mk(alt_sk, s.minion_skills)
                } else if s.minion_skills >= 2
                    && self.strata.get(&mk(socks, 2)).is_some_and(|v| !v.is_empty())
                {
                    mk(socks, 2)
                } else if self.strata.get(&mk(socks, 0)).is_some_and(|v| !v.is_empty()) {
                    mk(socks, 0)
                } else {
                    mk(alt_sk, 0)
                }
            }
            SLOT_FOCUS => {
                let mk_e = |m: u8, sp: u8, eldra: bool| StratumKey {
                    minion_skills: m,
                    spell_skills: sp,
                    has_eldra: eldra,
                    ..Default::default()
                };
                let mk = |m: u8, sp: u8| mk_e(m, sp, false);
                let direct = mk(s.minion_skills, s.spell_skills);
                let direct_eldra = mk_e(s.minion_skills, s.spell_skills, true);
                if s.has_eldra_focus && self.strata.get(&direct_eldra).is_some_and(|v| v.len() >= 2)
                {
                    direct_eldra
                } else if s.has_eldra_focus
                    && s.minion_skills == 0
                    && s.spell_skills == 0
                    && self.strata.get(&mk_e(0, 0, true)).is_some_and(|v| !v.is_empty())
                {
                    mk_e(0, 0, true)
                } else if self.strata.get(&direct).is_some_and(|v| v.len() >= 2) {
                    direct
                } else if s.minion_skills >= 1
                    && self.strata.get(&mk(1, 0)).is_some_and(|v| !v.is_empty())
                {
                    mk(1, 0)
                } else if s.spell_skills >= 1
                    && self.strata.get(&mk(0, 1)).is_some_and(|v| !v.is_empty())
                {
                    mk(0, 1)
                } else {
                    mk(0, 0)
                }
            }
            SLOT_BODY => {
                let socks = s.eff_sockets.clamp(2, 3);
                let bt = body_base_tier_from_meta(meta);
                let alt_bt = if bt >= 2 { 1 } else { 2 };
                let mk = |sk: u8, b: u8, sp: u8| StratumKey {
                    sockets: sk,
                    base_tier: b,
                    spirit_tier: sp,
                    ..Default::default()
                };
                [
                    mk(socks, bt, s.spirit_tier),
                    mk(socks, bt, 0),
                    mk(socks, alt_bt, s.spirit_tier),
                    mk(socks, alt_bt, 0),
                    mk(3, 2, 0),
                    mk(2, 2, 0),
                ]
                .into_iter()
                .find(|k| self.strata.get(k).is_some_and(|v| !v.is_empty()))
                .unwrap_or_default()
            }
            SLOT_AMULET => {
                let mk = |m: u8, sp: u8, me: u8, pr: u8, bt: u8| StratumKey {
                    minion_skills: m,
                    spell_skills: sp,
                    melee_skills: me,
                    proj_skills: pr,
                    base_tier: bt,
                    ..Default::default()
                };
                let max_sk = s
                    .minion_skills
                    .max(s.spell_skills)
                    .max(s.melee_skills)
                    .max(s.proj_skills);
                let bt0 = if max_sk == 0 && s.rarity >= 30.0 { 1 } else { 0 };
                let direct = mk(
                    s.minion_skills,
                    s.spell_skills,
                    s.melee_skills,
                    s.proj_skills,
                    bt0,
                );
                if self.strata.get(&direct).is_some_and(|v| !v.is_empty()) {
                    direct
                } else if max_sk == 0 && bt0 == 1 {
                    return Vec::new();
                } else if s.minion_skills >= 3
                    && self
                        .strata
                        .get(&mk(3, 0, 0, 0, 0))
                        .is_some_and(|v| !v.is_empty())
                {
                    mk(3, 0, 0, 0, 0)
                } else if s.spell_skills >= 3
                    && self
                        .strata
                        .get(&mk(0, 3, 0, 0, 0))
                        .is_some_and(|v| !v.is_empty())
                {
                    mk(0, 3, 0, 0, 0)
                } else if s.melee_skills >= 3
                    && self
                        .strata
                        .get(&mk(0, 0, 3, 0, 0))
                        .is_some_and(|v| !v.is_empty())
                {
                    mk(0, 0, 3, 0, 0)
                } else if s.proj_skills >= 3
                    && self
                        .strata
                        .get(&mk(0, 0, 0, 3, 0))
                        .is_some_and(|v| !v.is_empty())
                {
                    mk(0, 0, 0, 3, 0)
                } else {
                    mk(0, 0, 0, 0, 0)
                }
            }
            SLOT_TWO_HAND_SWORD => {
                let socks = s.eff_sockets.clamp(2, 3);
                let sb = bucket_sword_skill(s.melee_skills);
                let mk = |sk: u8, b: u8| StratumKey {
                    sockets: sk,
                    melee_skills: b,
                    ..Default::default()
                };
                let direct = mk(socks, sb);
                if self.strata.get(&direct).is_some_and(|v| !v.is_empty()) {
                    direct
                } else if self.strata.get(&mk(2, sb)).is_some_and(|v| !v.is_empty()) {
                    mk(2, sb)
                } else if sb >= 3 && self.strata.get(&mk(2, 3)).is_some_and(|v| !v.is_empty()) {
                    mk(2, 3)
                } else if sb >= 3 && self.strata.get(&mk(2, 4)).is_some_and(|v| !v.is_empty()) {
                    mk(2, 4)
                } else {
                    mk(2, 0)
                }
            }
            SLOT_CROSSBOW => {
                let socks = s.eff_sockets.clamp(1, 2);
                let pb = bucket_xbow_proj(s.proj_skills);
                let mk = |sk: u8, b: u8, gr: bool| StratumKey {
                    sockets: sk,
                    proj_skills: b,
                    has_grenade: gr,
                    ..Default::default()
                };
                let direct = mk(socks, pb, s.has_grenade);
                if self.strata.get(&direct).is_some_and(|v| !v.is_empty()) {
                    direct
                } else if self
                    .strata
                    .get(&mk(socks, pb, false))
                    .is_some_and(|v| !v.is_empty())
                {
                    mk(socks, pb, false)
                } else if self
                    .strata
                    .get(&mk(2, pb, false))
                    .is_some_and(|v| !v.is_empty())
                {
                    mk(2, pb, false)
                } else {
                    mk(2, 0, false)
                }
            }
            SLOT_SCEPTRE => {
                let bt = meta.sceptre_base_tier;
                let mk = |t: u8, m: u8| StratumKey {
                    minion_skills: m,
                    base_tier: t,
                    ..Default::default()
                };
                let m = s.minion_skills.min(4);
                [mk(bt, m), mk(bt, 4), mk(bt, 3), mk(bt, 0)]
                    .into_iter()
                    .find(|k| self.strata.get(k).is_some_and(|v| !v.is_empty()))
                    .unwrap_or_else(|| mk(bt, m))
            }
            SLOT_RING => {
                let bt = ring_base_tier_from_meta(meta);
                let is_m = u8::from(s.minion_score >= 25.0);
                let is_r = u8::from(s.rithva_reseff > 0.0);
                let mk = |t: u8, m: u8, r: u8| StratumKey {
                    base_tier: t,
                    minion_skills: m,
                    spirit_tier: r,
                    ..Default::default()
                };
                if is_r == 1 {
                    match [mk(bt, is_m, 1), mk(0, is_m, 1), mk(0, 0, 1)]
                        .into_iter()
                        .find(|k| self.strata.get(k).is_some_and(|v| !v.is_empty()))
                    {
                        Some(k) => k,
                        None => return Vec::new(),
                    }
                } else if is_m == 1 {
                    let has_breach_speed_combo = s.minion_speed >= 6.0
                        && s.minion_mod_count >= 3
                        && (s.minion_dmg >= 18.0
                            || s.minion_crit_chance >= 30.0
                            || s.minion_crit_damage >= 20.0);
                    let candidates = [mk(bt, 1, 0), mk(0, 1, 0), mk(2, 1, 0)];
                    let picked = if has_breach_speed_combo {
                        candidates.into_iter().find(|k| {
                            self.strata.get(k).is_some_and(|v| {
                                v.iter()
                                    .filter(|p| {
                                        let l = &self.surface.listings[p.listing_idx];
                                        l.minion_speed >= 6.0
                                            && l.minion_mod_count() >= 3
                                            && (l.minion_dmg >= 16.0
                                                || l.minion_crit_chance >= 28.0
                                                || l.minion_crit_damage >= 18.0)
                                    })
                                    .count()
                                    >= 3
                            })
                        })
                    } else {
                        candidates
                            .into_iter()
                            .find(|k| self.strata.get(k).is_some_and(|v| !v.is_empty()))
                    };
                    match picked {
                        Some(k) => k,
                        None => return Vec::new(),
                    }
                } else {
                    [mk(bt, 0, 0), mk(0, 0, 0), mk(2, 0, 0)]
                        .into_iter()
                        .find(|k| self.strata.get(k).is_some_and(|v| !v.is_empty()))
                        .unwrap_or_default()
                }
            }
            SLOT_BELT => {
                let is_m = u8::from(s.has_melee_splash || s.minion_score >= 25.0);
                let is_sev = u8::from(s.has_sevira);
                let k = StratumKey {
                    minion_skills: is_m,
                    spirit_tier: is_sev,
                    ..Default::default()
                };
                if (is_m == 1 || is_sev == 1)
                    && !self.strata.get(&k).is_some_and(|v| !v.is_empty())
                {
                    return Vec::new();
                }
                k
            }
            SLOT_WAND => {
                let mk = |sp: u8| StratumKey {
                    spell_skills: sp,
                    ..Default::default()
                };
                [mk(s.spell_skills.min(5)), mk(4), mk(3), mk(0)]
                    .into_iter()
                    .find(|k| self.strata.get(k).is_some_and(|v| !v.is_empty()))
                    .unwrap_or_default()
            }
            SLOT_QUARTERSTAFF => {
                let mk = |sk: u8| StratumKey {
                    sockets: sk,
                    ..Default::default()
                };
                [mk(s.eff_sockets.clamp(1, 3)), mk(2), mk(1)]
                    .into_iter()
                    .find(|k| self.strata.get(k).is_some_and(|v| !v.is_empty()))
                    .unwrap_or_default()
            }
            SLOT_BOW => {
                let sk = s.eff_sockets.clamp(1, 2);
                let pb = if s.proj_skills >= 4 { 4 } else { 0 };
                let mk = |k: u8, p: u8| StratumKey {
                    sockets: k,
                    proj_skills: p,
                    ..Default::default()
                };
                [mk(sk, pb), mk(2, pb), mk(2, 0)]
                    .into_iter()
                    .find(|k| self.strata.get(k).is_some_and(|v| !v.is_empty()))
                    .unwrap_or_default()
            }
            SLOT_QUIVER => {
                let p = s.proj_skills.min(1);
                let ul = s.has_ulaman_proj_to_bow;
                let mk = |pr: u8, u: bool| StratumKey {
                    proj_skills: pr,
                    has_grenade: u,
                    ..Default::default()
                };
                if ul {
                    match [mk(p, true), mk(0, true)]
                        .into_iter()
                        .find(|k| self.strata.get(k).is_some_and(|v| !v.is_empty()))
                    {
                        Some(k) => k,
                        None => return Vec::new(),
                    }
                } else {
                    [mk(p, false), mk(1, false), mk(0, false)]
                        .into_iter()
                        .find(|k| self.strata.get(k).is_some_and(|v| !v.is_empty()))
                        .unwrap_or_default()
                }
            }
            SLOT_JEWEL => {
                let bt = jewel_base_tier_from_meta(meta);
                let mk = |t: u8| StratumKey {
                    base_tier: t,
                    ..Default::default()
                };
                [mk(bt), mk(0)]
                    .into_iter()
                    .find(|k| self.strata.get(k).is_some_and(|v| !v.is_empty()))
                    .unwrap_or_default()
            }
            _ => return Vec::new(),
        };

        let Some(pts) = self.strata.get(&key) else {
            return Vec::new();
        };

        let (es_bw, res_bw, res_w) = match self.slot_id {
            SLOT_FOCUS => (26.0, 24.0, 0.90),
            SLOT_HELMET => (28.0, 30.0, 0.65),
            SLOT_AMULET => (10.0, 34.0, 0.60),
            SLOT_SCEPTRE => (12.0, 26.0, 0.80),
            SLOT_TWO_HAND_SWORD | SLOT_CROSSBOW => (55.0, 45.0, 0.50),
            _ => (25.0, 45.0, 0.35),
        };

        let is_caster_focus_q = self.slot_id == SLOT_FOCUS
            && s.minion_skills == 0
            && (s.cast_speed >= 12.0
                || s.spell_crit_chance >= 35.0
                || s.spell_crit_damage >= 18.0
                || s.crit_score >= 40.0);
        let filter_caster_focus = is_caster_focus_q
            && pts
                .iter()
                .filter(|p| {
                    let l = &self.surface.listings[p.listing_idx];
                    l.cast_speed >= 12.0
                        || l.spell_crit_chance >= 35.0
                        || l.spell_crit_damage >= 18.0
                        || l.crit_score >= 40.0
                })
                .count()
                >= 2;

        let mut scored: Vec<(f64, &SurfaceListing)> = pts
            .iter()
            .filter_map(|p| {
                let l = &self.surface.listings[p.listing_idx];
                if filter_caster_focus
                    && !(l.cast_speed >= 12.0
                        || l.spell_crit_chance >= 35.0
                        || l.spell_crit_damage >= 18.0
                        || l.crit_score >= 40.0)
                {
                    return None;
                }
                let d_es = (p.proj_es - s.proj_es) / es_bw;
                let d_res = (p.eff_res - s.eff_res) / res_bw;
                let mut dist = d_es * d_es + res_w * d_res * d_res;
                if is_caster_focus_q {
                    let d_cast = (l.cast_speed - s.cast_speed) / 8.0;
                    let l_crit = l.spell_crit_chance.max(l.crit_score);
                    let s_crit = s.spell_crit_chance.max(s.crit_score);
                    let d_crit = (l_crit - s_crit) / 28.0;
                    dist += 0.95 * d_cast * d_cast + 0.75 * d_crit * d_crit;
                } else if self.slot_id == SLOT_BELT {
                    let d_ch = (l.chaos_res - s.chaos_res) / 7.5;
                    dist += 1.2 * d_ch * d_ch;
                } else if self.slot_id == SLOT_RING {
                    let d_ch = (l.chaos_res - s.chaos_res) / 12.0;
                    let d_life = (l.max_life - s.max_life) / 45.0;
                    let d_flat_es = (l.flat_es - s.flat_es) / 28.0;
                    dist += 0.7 * (d_ch * d_ch + d_life * d_life + d_flat_es * d_flat_es);
                    if s.minion_score >= 25.0 {
                        let d_mcc = (l.minion_crit_chance - s.minion_crit_chance) / 10.0;
                        let d_mcd = (l.minion_crit_damage - s.minion_crit_damage) / 7.5;
                        let d_mdmg = (l.minion_dmg - s.minion_dmg) / 9.0;
                        let d_mspd = (l.minion_speed - s.minion_speed) / 2.5;
                        let d_mlife = (l.minion_life - s.minion_life) / 9.0;
                        let d_mcnt =
                            (l.minion_mod_count() as f64 - s.minion_mod_count as f64) / 0.75;
                        dist += 1.25 * d_mcc * d_mcc
                            + 1.25 * d_mcd * d_mcd
                            + 1.10 * d_mdmg * d_mdmg
                            + 1.45 * d_mspd * d_mspd
                            + 0.75 * d_mlife * d_mlife
                            + 1.30 * d_mcnt * d_mcnt;
                    }
                } else if self.is_str_gloves() {
                    let d_as = (l.atk_speed - s.atk_speed) / 6.0;
                    dist += 0.90 * d_as * d_as;
                } else if self.slot_id == SLOT_QUIVER {
                    let d_ps = (l.proj_speed - s.proj_speed) / 15.0;
                    let d_as = (l.atk_speed - s.atk_speed) / 5.0;
                    let d_cm = (l.crit_multi - s.crit_multi) / 12.0;
                    let d_bw = (l.bow_dmg - s.bow_dmg) / 18.0;
                    dist += 0.75 * (d_ps * d_ps + d_as * d_as + d_cm * d_cm + d_bw * d_bw);
                }
                Some((dist, l))
            })
            .collect();
        scored.sort_by(|a, b| {
            a.0.total_cmp(&b.0)
                .then_with(|| a.1.price_div.total_cmp(&b.1.price_div))
        });

        let best_dist = scored.first().map(|(d, _)| *d).unwrap_or(0.0);
        let dist_cap = best_dist + 6.0;
        let close_cnt = scored.iter().take_while(|(d, _)| *d <= dist_cap).count();
        let take_n = if close_cnt >= limit {
            close_cnt.min(limit * 2)
        } else {
            limit
        };
        let mut picked: Vec<&SurfaceListing> = scored
            .into_iter()
            .take(take_n)
            .map(|(_, l)| l)
            .collect();
        picked.sort_by(|a, b| a.price_div.total_cmp(&b.price_div));
        picked
            .into_iter()
            .take(limit)
            .map(|l| listing_to_comp_match(l, self.slot_id, &self.surface.slot_key))
            .collect()
    }
}

impl LeafValuator for LiveSurfaceValuator {
    fn eval_state_checked(&self, st: &CraftState, meta: &ItemMeta) -> Option<(f64, f64)> {
        if st.is_chaos_cont() || meta.slot_id != self.slot_id {
            return Some((0.0, 0.0));
        }
        let s = Self::extract_state_stats(st, meta);
        match self.slot_id {
            SLOT_BOOTS => Some(self.eval_boots_state(s, st, meta)),
            SLOT_GLOVES => self.eval_gloves_state_opt(s, meta),
            SLOT_HELMET => self.eval_helmet_state_opt(s, meta),
            SLOT_FOCUS => self.eval_focus_state_opt(s),
            SLOT_BODY => self.eval_body_state_opt(s, meta),
            SLOT_AMULET => self.eval_amulet_state_opt(s),
            SLOT_TWO_HAND_SWORD => self.eval_two_hand_sword_state_opt(s, meta),
            SLOT_CROSSBOW => self.eval_crossbow_state_opt(s, meta),
            SLOT_SCEPTRE => self.eval_sceptre_state_opt(s, meta),
            SLOT_RING => self.eval_ring_state_opt(s, meta),
            SLOT_BELT => self.eval_belt_state_opt(s),
            SLOT_WAND => self.eval_wand_state_opt(s),
            SLOT_QUARTERSTAFF => self.eval_quarterstaff_state_opt(s, meta),
            SLOT_BOW => self.eval_bow_state_opt(s, meta),
            SLOT_QUIVER => self.eval_quiver_state_opt(s),
            SLOT_JEWEL => self.eval_jewel_state_opt(s, meta),
            _ => None,
        }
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
        let live_floor = match meta.slot_id {
            SLOT_BODY => {
                if is_top_tier_base(meta) && socks >= 3 && q >= 25 && meta.ilvl >= 79 {
                    self.top_tier_clean_base_floor()
                } else {
                    0.0
                }
            }
            SLOT_BOOTS => {
                if socks >= 2 && meta.ilvl >= 82 {
                    self.clean_base_floor_div
                } else {
                    0.0
                }
            }
            SLOT_GLOVES | SLOT_HELMET => {
                if socks >= 2 && meta.ilvl >= 80 {
                    self.clean_base_floor_div
                } else {
                    0.0
                }
            }
            SLOT_TWO_HAND_SWORD | SLOT_CROSSBOW | SLOT_BOW | SLOT_QUARTERSTAFF => {
                if socks >= 2 && meta.ilvl >= 81 {
                    self.clean_base_floor_div
                } else {
                    0.0
                }
            }
            SLOT_RING => {
                if meta.is_breach_ring && meta.ilvl >= 82 {
                    self.clean_base_floor_div
                } else {
                    0.0
                }
            }
            SLOT_BELT | SLOT_QUIVER => {
                if meta.ilvl >= 82 {
                    self.clean_base_floor_div
                } else {
                    0.0
                }
            }
            SLOT_WAND => {
                if meta.ilvl >= 81 {
                    self.clean_base_floor_div
                } else {
                    0.0
                }
            }
            SLOT_SCEPTRE => {
                if meta.ilvl >= 78 {
                    self.sceptre_clean_base_floor(meta.sceptre_base_tier)
                } else {
                    0.0
                }
            }
            _ => self.clean_base_floor_div,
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
