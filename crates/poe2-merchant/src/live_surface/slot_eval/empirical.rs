//! Zero-allocation, data-driven empirical multi-feature valuation engine & Leave-One-Out
//! Cross-Validation (`LOOCV`) benchmark for [`LiveSurfaceValuator`].
//!
//! Learns per-stratum robust feature scales (`0.75 * IQR`, fallback `0.50 * std`), empirical
//! kernel weights (from live log-price residual correlation + ridge elasticity), and L2-regularized
//! monotonic log-price elasticities (`betas`) directly from fetched Trade2 listings — separating
//! orthogonal value axes (e.g. Chaos Res vs Ele Res for Void Flux, Cast+Crit vs Ele Res on Focus,
//! Rarity vs Crit on Amulet, Extra Ele vs Spell Dmg on Wand) without hand-tuned magic weights.

#![forbid(unsafe_code)]

use super::build::listing_eff_score_for_slot;
use super::spec::SurfaceSlot;
use super::{
    ExtractedStateStats, LiveSurfaceValuator, bucket_ms, bucket_spirit,
};
use crate::live_surface::types::{LiveSlotSurface, SurfaceListing};
use poe2_craft_solver::is_top_tier_base_name;
use poe2_craft_solver::state::{
    CraftState, ItemMeta, SLOT_BODY, SLOT_BOOTS, SLOT_GLOVES, SLOT_HELMET, SLOT_JEWEL, SLOT_RING,
    SLOT_SCEPTRE, sceptre_base_tier_from_name,
};

/// Number of orthogonal feature axes in the empirical multi-feature valuator.
pub(crate) const MF_DIM: usize = 16;

/// Sensible per-feature minimum robust scale floors preventing division-by-near-zero on sparse
/// or low-variance axes.
const MF_SCALE_FLOORS: [f32; MF_DIM] = [
    10.0, // [0] primary (ES / AR / DPS / Spirit / score)
    12.0, // [1] ele_res
    6.0,  // [2] chaos_res
    20.0, // [3] max_life
    20.0, // [4] max_mana / flat_es
    10.0, // [5] int_attr
    8.0,  // [6] rarity
    5.0,  // [7] cast_speed
    4.0,  // [8] atk_speed
    12.0, // [9] crit_chance / base_crit
    8.0,  // [10] crit_multi / spell_crit_dmg
    15.0, // [11] spell_dmg / more_spell_dmg
    8.0,  // [12] extra_ele_dmg
    15.0, // [13] flat_atk_dmg / bow_dmg
    10.0, // [14] es_recharge / proj_speed / ally_speed
    12.0, // [15] special_chase_score
];

/// Stack-resident, cache-friendly per-listing multi-feature vector sorted identically to
/// `strata[key]` so hot-loop `eval_in_stratum_mf` performs zero indirect lookups and zero heap
/// allocations.
#[derive(Copy, Clone, Debug)]
pub(crate) struct MultiFeaturePoint {
    pub(crate) feats: [f32; MF_DIM],
    pub(crate) price_div: f64,
    pub(crate) age_weight: f64,
    #[allow(dead_code)]
    pub(crate) listing_idx: usize,
}

/// Per-stratum empirical multi-feature kernel + ridge elasticity model fitted once in
/// `LiveSurfaceValuator::from_surface`.
#[derive(Copy, Clone, Debug)]
pub(crate) struct StratumEmpiricalModel {
    pub(crate) scales: [f32; MF_DIM],
    pub(crate) means: [f32; MF_DIM],
    pub(crate) weights: [f32; MF_DIM],
    pub(crate) betas: [f32; MF_DIM],
    pub(crate) active_mask: u16,
    pub(crate) n_samples: u32,
    pub(crate) weight_sum_orth: f32,
    pub(crate) beta_sum_orth: f32,
}

impl Default for StratumEmpiricalModel {
    fn default() -> Self {
        Self {
            scales: [1.0; MF_DIM],
            means: [0.0; MF_DIM],
            weights: [0.0; MF_DIM],
            betas: [0.0; MF_DIM],
            active_mask: 0,
            n_samples: 0,
            weight_sum_orth: 0.0,
            beta_sum_orth: 0.0,
        }
    }
}

/// Extract the 16-axis orthogonal feature vector from a live Trade2 [`SurfaceListing`].
/// Symmetric with [`extract_state_mf`].
#[inline]
pub(crate) fn extract_listing_mf(
    l: &SurfaceListing,
    slot: SurfaceSlot,
    primary: f64,
    eff_res: f64,
) -> [f32; MF_DIM] {
    let f4_mana_es = match slot {
        SurfaceSlot::Amulet | SurfaceSlot::Ring | SurfaceSlot::Belt | SurfaceSlot::Wand => {
            l.max_mana + 2.0 * l.flat_es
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
        | SurfaceSlot::TowerShield
        | SurfaceSlot::CrestShield
        | SurfaceSlot::BodyArmourInt
        | SurfaceSlot::TwoHandSword
        | SurfaceSlot::Crossbow
        | SurfaceSlot::Sceptre
        | SurfaceSlot::Quarterstaff
        | SurfaceSlot::Bow
        | SurfaceSlot::Quiver
        | SurfaceSlot::SapphireJewel
        | SurfaceSlot::RubyJewel
        | SurfaceSlot::EmeraldJewel => l.flat_es,
    };

    let f9_crit = match slot {
        SurfaceSlot::Focus => l.spell_crit_chance.max(l.crit_score),
        SurfaceSlot::TwoHandSword
        | SurfaceSlot::Crossbow
        | SurfaceSlot::Quarterstaff
        | SurfaceSlot::Bow => {
            if l.base_crit_chance > 0.0 {
                l.base_crit_chance * 10.0 + l.crit_score
            } else {
                l.crit_score
            }
        }
        SurfaceSlot::BootsInt
        | SurfaceSlot::BootsDexInt
        | SurfaceSlot::GlovesInt
        | SurfaceSlot::GlovesStr
        | SurfaceSlot::GlovesStrDex
        | SurfaceSlot::GlovesStrInt
        | SurfaceSlot::GlovesDexInt
        | SurfaceSlot::HelmetInt
        | SurfaceSlot::TowerShield
        | SurfaceSlot::CrestShield
        | SurfaceSlot::BodyArmourInt
        | SurfaceSlot::Amulet
        | SurfaceSlot::Sceptre
        | SurfaceSlot::Ring
        | SurfaceSlot::Belt
        | SurfaceSlot::Wand
        | SurfaceSlot::Quiver
        | SurfaceSlot::SapphireJewel
        | SurfaceSlot::RubyJewel
        | SurfaceSlot::EmeraldJewel => l.crit_score,
    };

    let f10_crit_multi = match slot {
        SurfaceSlot::Focus => l.spell_crit_damage,
        SurfaceSlot::BootsInt
        | SurfaceSlot::BootsDexInt
        | SurfaceSlot::GlovesInt
        | SurfaceSlot::GlovesStr
        | SurfaceSlot::GlovesStrDex
        | SurfaceSlot::GlovesStrInt
        | SurfaceSlot::GlovesDexInt
        | SurfaceSlot::HelmetInt
        | SurfaceSlot::TowerShield
        | SurfaceSlot::CrestShield
        | SurfaceSlot::BodyArmourInt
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
        | SurfaceSlot::EmeraldJewel => l.crit_multi,
    };

    let f11_spell_dmg = match slot {
        SurfaceSlot::Wand
        | SurfaceSlot::Amulet
        | SurfaceSlot::Focus
        | SurfaceSlot::SapphireJewel
        | SurfaceSlot::RubyJewel
        | SurfaceSlot::EmeraldJewel => l.spell_dmg_inc.max(l.more_spell_dmg),
        SurfaceSlot::Sceptre => l.ally_dmg.max(l.more_spell_dmg),
        SurfaceSlot::TowerShield | SurfaceSlot::CrestShield => l.armour_to_ele,
        SurfaceSlot::BootsInt
        | SurfaceSlot::BootsDexInt
        | SurfaceSlot::GlovesInt
        | SurfaceSlot::GlovesStr
        | SurfaceSlot::GlovesStrDex
        | SurfaceSlot::GlovesStrInt
        | SurfaceSlot::GlovesDexInt
        | SurfaceSlot::HelmetInt
        | SurfaceSlot::BodyArmourInt
        | SurfaceSlot::TwoHandSword
        | SurfaceSlot::Crossbow
        | SurfaceSlot::Ring
        | SurfaceSlot::Belt
        | SurfaceSlot::Quarterstaff
        | SurfaceSlot::Bow
        | SurfaceSlot::Quiver => l.more_spell_dmg,
    };

    let f14_util = match slot {
        SurfaceSlot::Quiver | SurfaceSlot::Bow => l.proj_speed,
        SurfaceSlot::Sceptre => l.ally_speed.max(l.atk_speed),
        SurfaceSlot::Ring | SurfaceSlot::Amulet | SurfaceSlot::Belt => l.minion_speed * 5.0,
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
        | SurfaceSlot::TwoHandSword
        | SurfaceSlot::Crossbow
        | SurfaceSlot::Wand
        | SurfaceSlot::Quarterstaff
        | SurfaceSlot::SapphireJewel
        | SurfaceSlot::RubyJewel
        | SurfaceSlot::EmeraldJewel => l.es_recharge,
    };

    let f15_special = match slot {
        SurfaceSlot::BodyArmourInt => {
            (if l.has_life_as_es || l.has_cbf { 45.0 } else { 0.0 })
                + (if l.has_cb_imm { 20.0 } else { 0.0 })
        }
        SurfaceSlot::BootsInt | SurfaceSlot::BootsDexInt => {
            (if l.has_cbf { 42.0 } else { 0.0 })
                + (if l.has_cb_imm { 32.0 } else { 0.0 })
                + l.cooldown_recovery * 1.5
        }
        SurfaceSlot::GlovesInt
        | SurfaceSlot::GlovesStr
        | SurfaceSlot::GlovesStrDex
        | SurfaceSlot::GlovesStrInt
        | SurfaceSlot::GlovesDexInt => {
            (if l.has_eldra_cull { 38.0 } else { 0.0 }) + (l.melee_skills as f64) * 25.0
        }
        SurfaceSlot::Focus => {
            (if l.has_eldra_focus || l.has_eldra_totem {
                35.0
            } else {
                0.0
            }) + l.cooldown_recovery
        }
        SurfaceSlot::TowerShield | SurfaceSlot::CrestShield => {
            (if l.has_eldra_shield { 55.0 } else { 0.0 }) + l.cooldown_recovery
        }
        SurfaceSlot::Amulet => {
            l.pct_max_es * 1.5
                + l.global_def * 1.2
                + (l.all_skills as f64) * 80.0
                + l.effective_minion_score() * 0.5
        }
        SurfaceSlot::Quiver => {
            if l.has_ulaman_quiver_mod() {
                50.0
            } else {
                0.0
            }
        }
        SurfaceSlot::Sceptre => l.ally_crit + l.ally_dmg * 0.5,
        SurfaceSlot::Belt => {
            (if l.has_sevira { 40.0 } else { 0.0 })
                + (l.charm_slots as f64) * 15.0
                + l.cooldown_recovery
        }
        SurfaceSlot::Ring => l.rithva_reseff * 6.0 + l.effective_minion_score() * 0.5,
        SurfaceSlot::Wand => l.ele_dmg_inc,
        SurfaceSlot::Bow => l.add_proj_chance,
        SurfaceSlot::TwoHandSword => {
            if l.has_ready_stance() {
                45.0
            } else {
                l.ele_dmg_inc
            }
        }
        SurfaceSlot::HelmetInt | SurfaceSlot::Crossbow | SurfaceSlot::Quarterstaff => l.ele_dmg_inc,
        SurfaceSlot::SapphireJewel | SurfaceSlot::RubyJewel | SurfaceSlot::EmeraldJewel => {
            l.pct_max_es * 1.5 + l.ele_dmg_inc
        }
    };

    let pure_minion_amulet = slot == SurfaceSlot::Amulet
        && l.minion_skills > 0
        && l.spell_skills == 0
        && l.all_skills == 0;
    let f7_cast = if pure_minion_amulet { 0.0 } else { l.cast_speed };
    let f9_crit_eff = if pure_minion_amulet { 0.0 } else { f9_crit };
    let f10_crit_m_eff = if pure_minion_amulet { 0.0 } else { f10_crit_multi };
    let f11_spell_eff = if pure_minion_amulet { 0.0 } else { f11_spell_dmg };
    let f12_extra_eff = if matches!(slot, SurfaceSlot::TowerShield | SurfaceSlot::CrestShield) {
        l.shield_pdr * 4.0
    } else if pure_minion_amulet {
        0.0
    } else {
        l.extra_ele_dmg
    };
    let f13_atk_or_block = if matches!(slot, SurfaceSlot::TowerShield | SurfaceSlot::CrestShield) {
        l.shield_block
    } else {
        l.flat_atk_dmg + l.bow_dmg
    };

    let _ = eff_res;
    [
        primary as f32,
        l.ele_res as f32,
        l.chaos_res as f32,
        l.max_life as f32,
        f4_mana_es as f32,
        l.int_attr as f32,
        l.rarity as f32,
        f7_cast as f32,
        l.atk_speed as f32,
        f9_crit_eff as f32,
        f10_crit_m_eff as f32,
        f11_spell_eff as f32,
        f12_extra_eff as f32,
        f13_atk_or_block as f32,
        f14_util as f32,
        f15_special as f32,
    ]
}

/// Extract the 16-axis orthogonal feature vector from a solver [`ExtractedStateStats`].
/// 100% symmetric with [`extract_listing_mf`], zero heap allocations.
#[inline]
pub(crate) fn extract_state_mf(s: &ExtractedStateStats, slot: SurfaceSlot) -> [f32; MF_DIM] {
    let f4_mana_es = match slot {
        SurfaceSlot::Amulet | SurfaceSlot::Ring | SurfaceSlot::Belt | SurfaceSlot::Wand => {
            s.max_mana + 2.0 * s.flat_es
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
        | SurfaceSlot::TowerShield
        | SurfaceSlot::CrestShield
        | SurfaceSlot::BodyArmourInt
        | SurfaceSlot::TwoHandSword
        | SurfaceSlot::Crossbow
        | SurfaceSlot::Sceptre
        | SurfaceSlot::Quarterstaff
        | SurfaceSlot::Bow
        | SurfaceSlot::Quiver
        | SurfaceSlot::SapphireJewel
        | SurfaceSlot::RubyJewel
        | SurfaceSlot::EmeraldJewel => s.flat_es,
    };

    let f9_crit = match slot {
        SurfaceSlot::Focus => s.spell_crit_chance.max(s.crit_score),
        SurfaceSlot::TwoHandSword
        | SurfaceSlot::Crossbow
        | SurfaceSlot::Quarterstaff
        | SurfaceSlot::Bow => {
            if s.base_crit_chance > 0.0 {
                s.base_crit_chance * 10.0 + s.crit_score
            } else {
                s.crit_score
            }
        }
        SurfaceSlot::BootsInt
        | SurfaceSlot::BootsDexInt
        | SurfaceSlot::GlovesInt
        | SurfaceSlot::GlovesStr
        | SurfaceSlot::GlovesStrDex
        | SurfaceSlot::GlovesStrInt
        | SurfaceSlot::GlovesDexInt
        | SurfaceSlot::HelmetInt
        | SurfaceSlot::TowerShield
        | SurfaceSlot::CrestShield
        | SurfaceSlot::BodyArmourInt
        | SurfaceSlot::Amulet
        | SurfaceSlot::Sceptre
        | SurfaceSlot::Ring
        | SurfaceSlot::Belt
        | SurfaceSlot::Wand
        | SurfaceSlot::Quiver
        | SurfaceSlot::SapphireJewel
        | SurfaceSlot::RubyJewel
        | SurfaceSlot::EmeraldJewel => s.crit_score,
    };

    let f10_crit_multi = match slot {
        SurfaceSlot::Focus => s.spell_crit_damage,
        SurfaceSlot::BootsInt
        | SurfaceSlot::BootsDexInt
        | SurfaceSlot::GlovesInt
        | SurfaceSlot::GlovesStr
        | SurfaceSlot::GlovesStrDex
        | SurfaceSlot::GlovesStrInt
        | SurfaceSlot::GlovesDexInt
        | SurfaceSlot::HelmetInt
        | SurfaceSlot::TowerShield
        | SurfaceSlot::CrestShield
        | SurfaceSlot::BodyArmourInt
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
        | SurfaceSlot::EmeraldJewel => s.crit_multi,
    };

    let f11_spell_dmg = match slot {
        SurfaceSlot::Wand
        | SurfaceSlot::Amulet
        | SurfaceSlot::Focus
        | SurfaceSlot::SapphireJewel
        | SurfaceSlot::RubyJewel
        | SurfaceSlot::EmeraldJewel => s.spell_dmg_inc.max(s.more_spell_dmg),
        SurfaceSlot::Sceptre => s.ally_dmg.max(s.more_spell_dmg),
        SurfaceSlot::TowerShield | SurfaceSlot::CrestShield => s.armour_to_ele,
        SurfaceSlot::BootsInt
        | SurfaceSlot::BootsDexInt
        | SurfaceSlot::GlovesInt
        | SurfaceSlot::GlovesStr
        | SurfaceSlot::GlovesStrDex
        | SurfaceSlot::GlovesStrInt
        | SurfaceSlot::GlovesDexInt
        | SurfaceSlot::HelmetInt
        | SurfaceSlot::BodyArmourInt
        | SurfaceSlot::TwoHandSword
        | SurfaceSlot::Crossbow
        | SurfaceSlot::Ring
        | SurfaceSlot::Belt
        | SurfaceSlot::Quarterstaff
        | SurfaceSlot::Bow
        | SurfaceSlot::Quiver => s.more_spell_dmg,
    };

    let f14_util = match slot {
        SurfaceSlot::Quiver | SurfaceSlot::Bow => s.proj_speed,
        SurfaceSlot::Sceptre => s.ally_speed.max(s.atk_speed),
        SurfaceSlot::Ring | SurfaceSlot::Amulet | SurfaceSlot::Belt => s.minion_speed * 5.0,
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
        | SurfaceSlot::TwoHandSword
        | SurfaceSlot::Crossbow
        | SurfaceSlot::Wand
        | SurfaceSlot::Quarterstaff
        | SurfaceSlot::SapphireJewel
        | SurfaceSlot::RubyJewel
        | SurfaceSlot::EmeraldJewel => s.es_recharge,
    };

    let f15_special = match slot {
        SurfaceSlot::BodyArmourInt => {
            (if s.has_life_as_es || s.has_cbf { 45.0 } else { 0.0 })
                + (if s.has_cb { 20.0 } else { 0.0 })
        }
        SurfaceSlot::BootsInt | SurfaceSlot::BootsDexInt => {
            (if s.has_cbf { 42.0 } else { 0.0 })
                + (if s.has_cb { 32.0 } else { 0.0 })
                + s.cooldown_recovery * 1.5
        }
        SurfaceSlot::GlovesInt
        | SurfaceSlot::GlovesStr
        | SurfaceSlot::GlovesStrDex
        | SurfaceSlot::GlovesStrInt
        | SurfaceSlot::GlovesDexInt => {
            (if s.has_eldra_cull { 38.0 } else { 0.0 }) + (s.melee_skills as f64) * 25.0
        }
        SurfaceSlot::Focus => {
            (if s.has_eldra_focus { 35.0 } else { 0.0 }) + s.cooldown_recovery
        }
        SurfaceSlot::TowerShield | SurfaceSlot::CrestShield => {
            (if s.has_eldra_shield { 55.0 } else { 0.0 }) + s.cooldown_recovery
        }
        SurfaceSlot::Amulet => {
            s.pct_max_es * 1.5
                + s.global_def * 1.2
                + (s.all_skills as f64) * 80.0
                + s.minion_score * 0.5
        }
        SurfaceSlot::Quiver => {
            if s.has_ulaman_proj_to_bow {
                50.0
            } else {
                0.0
            }
        }
        SurfaceSlot::Sceptre => s.ally_crit + s.ally_dmg * 0.5,
        SurfaceSlot::Belt => {
            (if s.has_sevira { 40.0 } else { 0.0 })
                + (s.charm_slots as f64) * 15.0
                + s.cooldown_recovery
        }
        SurfaceSlot::Ring => s.rithva_reseff * 6.0 + s.minion_score * 0.5,
        SurfaceSlot::Wand => s.ele_dmg_inc,
        SurfaceSlot::Bow => s.add_proj_chance,
        SurfaceSlot::TwoHandSword => {
            if s.has_ready_stance {
                45.0
            } else {
                s.ele_dmg_inc
            }
        }
        SurfaceSlot::HelmetInt | SurfaceSlot::Crossbow | SurfaceSlot::Quarterstaff => s.ele_dmg_inc,
        SurfaceSlot::SapphireJewel | SurfaceSlot::RubyJewel | SurfaceSlot::EmeraldJewel => {
            s.pct_max_es * 1.5 + s.ele_dmg_inc
        }
    };

    let pure_minion_amulet = slot == SurfaceSlot::Amulet
        && s.minion_skills > 0
        && s.spell_skills == 0
        && s.all_skills == 0;
    let f7_cast = if pure_minion_amulet { 0.0 } else { s.cast_speed };
    let f9_crit_eff = if pure_minion_amulet { 0.0 } else { f9_crit };
    let f10_crit_m_eff = if pure_minion_amulet { 0.0 } else { f10_crit_multi };
    let f11_spell_eff = if pure_minion_amulet { 0.0 } else { f11_spell_dmg };
    let f12_extra_eff = if matches!(slot, SurfaceSlot::TowerShield | SurfaceSlot::CrestShield) {
        s.shield_pdr * 4.0
    } else if pure_minion_amulet {
        0.0
    } else {
        s.extra_ele_dmg
    };
    let f13_atk_or_block = if matches!(slot, SurfaceSlot::TowerShield | SurfaceSlot::CrestShield) {
        s.shield_block
    } else {
        s.flat_atk_dmg + s.bow_dmg
    };

    [
        s.proj_es as f32,
        s.ele_res as f32,
        s.chaos_res as f32,
        s.max_life as f32,
        f4_mana_es as f32,
        s.int_attr as f32,
        s.rarity as f32,
        f7_cast as f32,
        s.atk_speed as f32,
        f9_crit_eff as f32,
        f10_crit_m_eff as f32,
        f11_spell_eff as f32,
        f12_extra_eff as f32,
        f13_atk_or_block as f32,
        f14_util as f32,
        f15_special as f32,
    ]
}

impl StratumEmpiricalModel {
    /// Fit a ridge-regularized (`L2`, `lambda = 8.0`) empirical multi-feature model directly from
    /// live stratum points. Called once per stratum during `LiveSurfaceValuator::from_surface`.
    pub(crate) fn fit(pts: &[MultiFeaturePoint]) -> Self {
        let n = pts.len();
        if n < 8 {
            return Self {
                n_samples: n as u32,
                ..Self::default()
            };
        }

        let mut model = Self {
            n_samples: n as u32,
            ..Self::default()
        };

        // 1. Collect valid age-weighted log-prices and winsorize extreme mirror/snipe outliers
        //    at `median +- 2.5` log units (~12x) during fitting.
        let mut raw_y: Vec<f64> = Vec::with_capacity(n);
        let mut weights_i: Vec<f64> = Vec::with_capacity(n);
        let mut sum_w = 0.0f64;
        for p in pts {
            let y = p.price_div.max(0.005).ln();
            let w = p.age_weight.max(0.1);
            raw_y.push(y);
            weights_i.push(w);
            sum_w += w;
        }
        if sum_w <= 0.0 {
            return model;
        }

        let mut y_sorted = raw_y.clone();
        y_sorted.sort_by(|a, b| a.total_cmp(b));
        let y_med = y_sorted[n / 2];
        let mut y_mean = 0.0f64;
        for i in 0..n {
            raw_y[i] = raw_y[i].clamp(y_med - 2.5, y_med + 2.5);
            y_mean += weights_i[i] * raw_y[i];
        }
        y_mean /= sum_w;
        for y in &mut raw_y {
            *y -= y_mean;
        }

        // 2. Compute per-feature empirical mean & robust scale (`0.75 * IQR`, fallback `0.50 * std`
        //    for sparse high-value chase mods, clamped by `MF_SCALE_FLOORS[j]`).
        let mut col_buf: Vec<f32> = Vec::with_capacity(n);
        let mut z_mat: Vec<[f64; MF_DIM]> = vec![[0.0; MF_DIM]; n];
        let mut active_mask = 0u16;

        for j in 0..MF_DIM {
            col_buf.clear();
            let mut mean_j = 0.0f64;
            let mut min_v = f32::INFINITY;
            let mut max_v = f32::NEG_INFINITY;
            for (i, p) in pts.iter().enumerate() {
                let v = p.feats[j];
                if v.is_finite() {
                    col_buf.push(v);
                    mean_j += weights_i[i] * (v as f64);
                    if v < min_v {
                        min_v = v;
                    }
                    if v > max_v {
                        max_v = v;
                    }
                } else {
                    col_buf.push(0.0);
                }
            }
            if (max_v - min_v) < 1e-3 {
                model.scales[j] = MF_SCALE_FLOORS[j];
                model.means[j] = if min_v.is_finite() { min_v } else { 0.0 };
                continue;
            }
            // Require at least 2 listings on BOTH sides of the feature range so a single
            // isolated outlier listing (e.g. 1 of 8 listings carrying Chaos Res at 350d)
            // can NEVER hijack ridge elasticity or kernel distance!
            let above_min = col_buf.iter().filter(|&&v| v > min_v + 1e-3).count();
            let below_max = col_buf.iter().filter(|&&v| v + 1e-3 < max_v).count();
            if above_min < 2 || below_max < 2 {
                model.scales[j] = MF_SCALE_FLOORS[j];
                model.means[j] = (mean_j / sum_w) as f32;
                continue;
            }
            mean_j /= sum_w;
            let mut var_j = 0.0f64;
            for (i, &v) in col_buf.iter().enumerate() {
                let d = (v as f64) - mean_j;
                var_j += weights_i[i] * d * d;
            }
            let std_j = (var_j / sum_w).sqrt() as f32;

            col_buf.sort_by(|a, b| a.total_cmp(b));
            let q25 = col_buf[n / 4];
            let q75 = col_buf[(3 * n) / 4];
            let iqr = (q75 - q25).max(0.0);
            // Robust empirical scale: `0.60 * IQR` (Gaussian-consistent & outlier-proof), capped
            // by `std` so 50/50 bimodal splits (`0` vs `T1` where `IQR == X` > `std == 0.5*X`)
            // get true 2-sigma separation; falls back to `0.50 * std` on sparse chase mods (`IQR == 0`).
            let scale_j = if iqr > 1e-4 {
                (0.60 * iqr)
                    .min(std_j.max(MF_SCALE_FLOORS[j]))
                    .max(MF_SCALE_FLOORS[j])
            } else {
                (0.50 * std_j).max(MF_SCALE_FLOORS[j])
            };

            model.means[j] = mean_j as f32;
            model.scales[j] = scale_j;
            active_mask |= 1u16 << j;

            let inv_s = 1.0 / (scale_j as f64);
            for (i, p) in pts.iter().enumerate() {
                let v = if p.feats[j].is_finite() {
                    p.feats[j] as f64
                } else {
                    mean_j
                };
                z_mat[i][j] = ((v - mean_j) * inv_s).clamp(-4.0, 4.0);
            }
        }
        model.active_mask = active_mask;

        // Require at least one active orthogonal feature (`j >= 1`) to fit multi-feature slopes.
        if (active_mask & !1u16) == 0 {
            return model;
        }

        // 3. Damped coordinate descent for L2-regularized monotonic Ridge regression (`lambda = 8.0`)
        //    jointly over `j = 0..MF_DIM` so orthogonal betas control for primary ES/DPS/Spirit!
        const LAMBDA: f64 = 8.0;
        let mut betas = [0.0f64; MF_DIM];
        let mut denom = [0.0f64; MF_DIM];
        for j in 0..MF_DIM {
            if (active_mask & (1u16 << j)) == 0 {
                continue;
            }
            let mut sxx = 0.0f64;
            for i in 0..n {
                sxx += weights_i[i] * z_mat[i][j] * z_mat[i][j];
            }
            denom[j] = sxx + LAMBDA;
        }

        let mut resid = raw_y.clone();
        for _iter in 0..24 {
            let mut max_delta = 0.0f64;
            for j in 0..MF_DIM {
                if (active_mask & (1u16 << j)) == 0 || denom[j] <= 0.0 {
                    continue;
                }
                let old_b = betas[j];
                let mut num = 0.0f64;
                for i in 0..n {
                    let zij = z_mat[i][j];
                    let r_without_j = resid[i] + old_b * zij;
                    num += weights_i[i] * zij * r_without_j;
                }
                let hi_cap = if j == 0 { 1.20 } else { 0.45 };
                let target_b = (num / denom[j]).clamp(0.0, hi_cap);
                let new_b = 0.65 * target_b + 0.35 * old_b;
                let db = new_b - old_b;
                if db.abs() > 1e-7 {
                    for i in 0..n {
                        resid[i] -= db * z_mat[i][j];
                    }
                    betas[j] = new_b;
                    if db.abs() > max_delta {
                        max_delta = db.abs();
                    }
                }
            }
            if max_delta < 1e-5 {
                break;
            }
        }

        // 4. Compute primary-controlled residual `y_after_primary = raw_y - beta_0 * z_0` and
        //    derive empirical kernel weights from ridge elasticity + residual correlation.
        let mut y_after_p: Vec<f64> = Vec::with_capacity(n);
        let mut ss_yp = 0.0f64;
        for i in 0..n {
            let yp = raw_y[i] - betas[0] * z_mat[i][0];
            y_after_p.push(yp);
            ss_yp += weights_i[i] * yp * yp;
        }

        let shrink = (n as f64) / ((n as f64) + 10.0);
        let mut raw_w = [0.0f64; MF_DIM];
        let mut w_sum = 0.0f64;
        let mut b_sum = 0.0f64;

        for j in 1..MF_DIM {
            if (active_mask & (1u16 << j)) == 0 {
                continue;
            }
            let mut sxx = 0.0f64;
            let mut sxy = 0.0f64;
            for i in 0..n {
                let z = z_mat[i][j];
                let w = weights_i[i];
                sxx += w * z * z;
                sxy += w * z * y_after_p[i];
            }
            let corr_abs = if sxx > 1e-6 && ss_yp > 1e-6 {
                (sxy / (sxx * ss_yp).sqrt()).abs().clamp(0.0, 1.0)
            } else {
                0.0
            };
            let corr_pos = if sxx > 1e-6 && ss_yp > 1e-6 {
                (sxy / (sxx * ss_yp).sqrt()).clamp(0.0, 1.0)
            } else {
                0.0
            };

            let b_shrunk = betas[j] * shrink;
            model.betas[j] = b_shrunk as f32;
            b_sum += b_shrunk;

            // Kernel weight uses BOTH positive elasticity and `abs(corr)` so that if an axis
            // strongly distinguishes cheap vs expensive archetypes (e.g. Ele Res vs Cast+Crit on
            // Focus), the kernel still separates them cleanly even when `beta_ele_res == 0`!
            let w_j = if b_shrunk > 0.012 || corr_abs > 0.14 {
                (b_shrunk * 3.2 + corr_pos * 0.55 + corr_abs * 0.35).clamp(0.08, 1.35)
            } else {
                0.0
            };
            raw_w[j] = w_j;
            w_sum += w_j;
        }
        model.betas[0] = (betas[0] * shrink) as f32;

        // Cap total orthogonal kernel weight sum at `3.6` so strong multi-mod archetypes cleanly
        // reject mismatched comps without suffering curse-of-dimensionality collapse.
        let norm_scale = if w_sum > 3.6 { 3.6 / w_sum } else { 1.0 };
        let mut final_w_sum = 0.0f32;
        for (dst, &rw) in model.weights[1..MF_DIM]
            .iter_mut()
            .zip(raw_w[1..MF_DIM].iter())
        {
            let wj = (rw * norm_scale) as f32;
            *dst = wj;
            final_w_sum += wj;
        }
        model.weight_sum_orth = final_w_sum;
        model.beta_sum_orth = b_sum as f32;

        model
    }
}

/// Summary accuracy metrics returned by [`run_loocv_on_surface`].
#[derive(Clone, Debug, Default, PartialEq)]
pub struct LoocvStats {
    pub slot_key: String,
    pub total_listings: usize,
    pub n_evaluated: usize,
    pub mdape_pct: f64,
    pub within_2x_pct: f64,
    pub catastrophic_gt3x_pct: f64,
    pub median_ratio: f64,
}

/// Build an `(ExtractedStateStats, ItemMeta)` directly from a [`SurfaceListing`] so LOOCV
/// evaluates held-out Trade2 listings through the exact same per-slot `eval_*_state_opt` +
/// empirical multi-feature pipeline used during live solving.
fn listing_to_state_stats_and_meta(
    l: &SurfaceListing,
    slot: SurfaceSlot,
    slot_key: &str,
) -> (ExtractedStateStats, ItemMeta) {
    let slot_id = slot.slot_id();
    let primary = match slot {
        SurfaceSlot::Amulet => l.spirit.max(l.proj_es),
        SurfaceSlot::Sceptre => l.proj_es.max(l.spirit),
        _ => l.proj_es,
    };
    let eff_res = listing_eff_score_for_slot(l, slot_id, slot_key);
    let low_bt = l.base_type.trim().to_ascii_lowercase();
    let is_breach_ring = low_bt.contains("breach ring");
    let is_mnemonic_ring = low_bt.contains("mnemonic ring") || low_bt.contains("unset ring");
    let cap_q = if slot_id == SLOT_RING {
        if is_breach_ring && l.has_max_quality_20 {
            60u8
        } else if is_breach_ring || l.has_max_quality_20 {
            40u8
        } else {
            20u8
        }
    } else if slot == SurfaceSlot::Amulet {
        if l.has_max_quality_20 { 40u8 } else { 20u8 }
    } else {
        l.quality.max(20)
    };
    let eff_quality = if l.corrupted {
        l.quality
    } else {
        l.quality.max(cap_q)
    };

    let (base_es, base_ar, base_ev) = match slot {
        SurfaceSlot::BodyArmourInt => {
            if is_top_tier_base_name(&l.base_type) {
                (171, 0, 0)
            } else {
                (153, 0, 0)
            }
        }
        SurfaceSlot::GlovesStr => (0, 120, 0),
        SurfaceSlot::GlovesStrDex => (0, 80, 80),
        SurfaceSlot::GlovesStrInt => (45, 80, 0),
        SurfaceSlot::GlovesDexInt => (45, 0, 80),
        SurfaceSlot::BootsDexInt => (45, 0, 110),
        SurfaceSlot::TowerShield => (0, 223, 0),
        SurfaceSlot::CrestShield => (40, 145, 0),
        SurfaceSlot::BootsInt | SurfaceSlot::GlovesInt | SurfaceSlot::HelmetInt => (75, 0, 0),
        _ => (0, 0, 0),
    };

    let slot_key_idx = match slot {
        SurfaceSlot::RubyJewel => poe2_craft_solver::state::CANONICAL_SLOT_KEYS
            .iter()
            .position(|k| *k == "Ruby Jewel")
            .map(|p| (p + 1) as u8)
            .unwrap_or(0),
        SurfaceSlot::EmeraldJewel => poe2_craft_solver::state::CANONICAL_SLOT_KEYS
            .iter()
            .position(|k| *k == "Emerald Jewel")
            .map(|p| (p + 1) as u8)
            .unwrap_or(0),
        SurfaceSlot::SapphireJewel => poe2_craft_solver::state::CANONICAL_SLOT_KEYS
            .iter()
            .position(|k| *k == "Sapphire Jewel")
            .map(|p| (p + 1) as u8)
            .unwrap_or(0),
        _ => 0,
    };

    let meta = ItemMeta {
        slot_id,
        base_es,
        base_ev,
        base_ar,
        ilvl: l.ilvl,
        sockets: l.sockets,
        quality: l.quality.max(20),
        actual_sockets: l.sockets,
        actual_quality: l.quality,
        charm_slots: l.charm_slots,
        corrupted: l.corrupted,
        is_breach_ring,
        is_mnemonic_ring,
        fractured_item: l.fractured,
        sceptre_base_tier: if slot_id == SLOT_SCEPTRE {
            sceptre_base_tier_from_name(&l.base_type)
        } else {
            0
        },
        slot_key_idx,
        ..ItemMeta::default()
    };

    let mut minion_crit_chance = l.effective_minion_crit_chance();
    let mut minion_crit_damage = l.effective_minion_crit_damage();
    let mut minion_dmg = if slot_id == SLOT_RING && l.key_stats.to_ascii_lowercase().contains("if you") {
        0.0
    } else {
        l.effective_minion_dmg()
    };
    let mut minion_speed = l.effective_minion_speed();
    let mut minion_life = l.effective_minion_life();
    let minion_mod_count = l.minion_mod_count();
    let mut minion_score = l.effective_minion_score();
    let mut primary = primary;
    let mut eff_res = eff_res;
    let already_catalyzed = minion_crit_chance > 36.0
        || minion_crit_damage > 25.0
        || minion_dmg > 30.0
        || minion_speed > 9.0
        || minion_life > 26.0;
    if slot_id == SLOT_RING
        && !l.corrupted
        && l.quality == 0
        && minion_mod_count >= 2
        && !already_catalyzed
    {
        let prev_ms = minion_score;
        let new_base = minion_crit_chance * 2.2
            + minion_crit_damage * 2.8
            + minion_dmg * 2.4
            + minion_speed * 8.5
            + minion_life * 1.6;
        let extra_ms = (minion_score - new_base).max(0.0);
        let mult = 1.0 + (eff_quality as f64) * 0.01;
        minion_dmg = (minion_dmg * mult).floor();
        minion_speed = (minion_speed * mult).floor();
        minion_crit_chance = (minion_crit_chance * mult).floor();
        minion_crit_damage = (minion_crit_damage * mult).floor();
        minion_life = (minion_life * mult).floor();
        minion_score = minion_crit_chance * 2.2
            + minion_crit_damage * 2.8
            + minion_dmg * 2.4
            + minion_speed * 8.5
            + minion_life * 1.6
            + (extra_ms * mult).floor();
        let delta_ms = (minion_score - prev_ms).max(0.0);
        if delta_ms > 0.0 {
            primary = (primary + delta_ms * 0.9).round();
            eff_res = ((eff_res + delta_ms) * 10.0).round() * 0.1;
        }
    }
    let max_affixes = if slot_id == SLOT_JEWEL { 4u8 } else { 6u8 };
    let open_affixes = if l.affix_count > 0 {
        max_affixes.saturating_sub(l.affix_count)
    } else {
        0
    };
    let stats = ExtractedStateStats {
        eff_sockets: l.sockets,
        proj_es: primary,
        ms_tier: bucket_ms(l.ms),
        has_horror: l.has_horror,
        minion_skills: l.minion_skills,
        spell_skills: l.spell_skills,
        melee_skills: l.melee_skills,
        proj_skills: l.proj_skills,
        all_skills: l.all_skills,
        spirit_tier: bucket_spirit(l.spirit),
        has_grenade: l.has_grenade_mod(),
        eff_res,
        ele_res: l.ele_res,
        rarity: l.rarity,
        chaos_res: l.chaos_res,
        int_attr: l.int_attr,
        max_life: l.max_life,
        max_mana: l.max_mana,
        flat_es: l.flat_es,
        pct_max_es: l.pct_max_es,
        global_def: l.global_def,
        es_recharge: l.es_recharge,
        cooldown_recovery: l.cooldown_recovery,
        charm_slots: l.charm_slots,
        cast_speed: l.cast_speed,
        atk_speed: l.atk_speed,
        spell_crit_chance: l.spell_crit_chance,
        spell_crit_damage: l.spell_crit_damage,
        crit_score: l.crit_score,
        crit_multi: l.crit_multi,
        base_crit_chance: l.base_crit_chance,
        more_spell_dmg: l.more_spell_dmg,
        spell_dmg_inc: l.spell_dmg_inc,
        ele_dmg_inc: l.ele_dmg_inc,
        extra_ele_dmg: l.extra_ele_dmg,
        add_proj_chance: l.add_proj_chance,
        has_ready_stance: l.has_ready_stance(),
        flat_atk_dmg: l.flat_atk_dmg,
        proj_speed: l.proj_speed,
        bow_dmg: l.bow_dmg,
        has_ulaman_proj_to_bow: l.has_ulaman_quiver_mod(),
        minion_score,
        minion_crit_chance,
        minion_crit_damage,
        minion_dmg,
        minion_speed,
        minion_life,
        minion_mod_count,
        ally_dmg: l.ally_dmg,
        ally_speed: l.ally_speed,
        ally_crit: l.ally_crit,
        has_melee_splash: l.has_melee_splash || l.has_minion_belt_mod(),
        has_max_quality_20: l.has_max_quality_20,
        eff_quality,
        rithva_reseff: l.rithva_reseff,
        has_sevira: l.has_sevira_belt_mod(),
        has_life_as_es: l.has_life_as_es,
        has_cbf: l.has_cbf,
        has_cb: l.has_cb_imm,
        has_eldra_cull: l.has_eldra_cull,
        has_eldra_focus: l.has_eldra_focus || l.has_eldra_totem,
        shield_pdr: l.shield_pdr,
        shield_block: l.shield_block,
        armour_to_ele: l.armour_to_ele,
        has_eldra_shield: l.has_eldra_shield,
        open_affixes,
        fractured: l.fractured,
        crafted: l.crafted,
        desecrated: l.desecrated,
        fm_veiled: false,
    };

    // Guard unused imports if any slot constants are only used conditionally
    let _ = (SLOT_BOOTS, SLOT_GLOVES, SLOT_HELMET, SLOT_BODY);
    (stats, meta)
}

/// Evaluate a held-out [`SurfaceListing`] directly against `valuator` (used by LOOCV).
pub(crate) fn eval_surface_listing_opt(
    valuator: &LiveSurfaceValuator,
    l: &SurfaceListing,
) -> Option<(f64, f64)> {
    let slot = valuator.surface_slot?;
    let (stats, meta) = listing_to_state_stats_and_meta(l, slot, &valuator.surface().slot_key);
    let dummy_st = CraftState::empty();
    valuator.eval_extracted_state_opt(slot, stats, &dummy_st, &meta)
}

/// Run strict Leave-One-Out Cross-Validation (`LOOCV`) on a [`LiveSlotSurface`]:
/// holds out each valid listing `i`, refits [`LiveSurfaceValuator`] on the remaining `n - 1`
/// listings, evaluates listing `i`, and computes MdAPE%, `<= 2x%`, `> 3x%`, and median ratio.
pub fn run_loocv_on_surface(surface: &LiveSlotSurface) -> LoocvStats {
    let total_listings = surface.listings.len();
    let mut apes: Vec<f64> = Vec::with_capacity(total_listings);
    let mut ratios: Vec<f64> = Vec::with_capacity(total_listings);
    let mut within_2x = 0usize;
    let mut gt_3x = 0usize;

    for hold_idx in 0..total_listings {
        let target = &surface.listings[hold_idx];
        if target.corrupted || !target.price_div.is_finite() || target.price_div <= 0.0 {
            continue;
        }
        // Build `n - 1` surface excluding `hold_idx`
        let mut sub_listings = Vec::with_capacity(total_listings.saturating_sub(1));
        sub_listings.extend_from_slice(&surface.listings[..hold_idx]);
        sub_listings.extend_from_slice(&surface.listings[hold_idx + 1..]);
        let sub_surf = LiveSlotSurface {
            listings: sub_listings,
            ..surface.clone()
        };
        let val = LiveSurfaceValuator::from_surface(sub_surf);
        let Some((_, pred_fair)) = eval_surface_listing_opt(&val, target) else {
            continue;
        };
        if !pred_fair.is_finite() || pred_fair <= 0.0 {
            continue;
        }
        let actual = target.price_div;
        let ratio = pred_fair / actual;
        let ape_pct = ((pred_fair - actual).abs() / actual) * 100.0;
        apes.push(ape_pct);
        ratios.push(ratio);
        if (0.5..=2.0).contains(&ratio) {
            within_2x += 1;
        }
        if !((1.0 / 3.0)..=3.0).contains(&ratio) {
            gt_3x += 1;
        }
    }

    let n_eval = apes.len();
    if n_eval == 0 {
        return LoocvStats {
            slot_key: surface.slot_key.clone(),
            total_listings,
            ..LoocvStats::default()
        };
    }

    apes.sort_by(|a, b| a.total_cmp(b));
    ratios.sort_by(|a, b| a.total_cmp(b));
    let median = |s: &[f64]| -> f64 {
        let m = s.len() / 2;
        if s.len().is_multiple_of(2) {
            0.5 * (s[m - 1] + s[m])
        } else {
            s[m]
        }
    };

    LoocvStats {
        slot_key: surface.slot_key.clone(),
        total_listings,
        n_evaluated: n_eval,
        mdape_pct: median(&apes),
        within_2x_pct: (within_2x as f64) * 100.0 / (n_eval as f64),
        catastrophic_gt3x_pct: (gt_3x as f64) * 100.0 / (n_eval as f64),
        median_ratio: median(&ratios),
    }
}
