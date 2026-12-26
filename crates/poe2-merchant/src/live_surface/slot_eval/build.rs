//! Surface ingestion, stratum bucketing, slope fitting, and per-listing secondary scoring
//! for [`LiveSurfaceValuator`].

#![forbid(unsafe_code)]

use super::{
    BeltPointFast, CompactPoint, LiveSurfaceValuator, MultiFeaturePoint, RingListingFast,
    RingPointFast, StratumEmpiricalModel, StratumKey, StratumStats, SurfaceSlot,
    body_base_tier_from_name, bucket_ms, bucket_spirit, bucket_sword_skill, bucket_xbow_proj,
    extract_listing_mf, jewel_base_tier_from_name, ring_base_tier_from_name,
    robust_weighted_quantiles,
};
use crate::live_surface::compute_clean_base_floors_by_base;
use crate::live_surface::parse::{
    compute_amulet_suffix_score_for_skills, compute_body_suffix_score_with_eldra,
    compute_boots_suffix_score, compute_crossbow_suffix_score, compute_focus_suffix_score_detailed,
    compute_gloves_suffix_score, compute_helmet_suffix_score, compute_shield_suffix_score,
    compute_str_gloves_suffix_score, compute_two_hand_sword_suffix_score,
};
use crate::live_surface::types::{
    LIVE_SURFACE_SCHEMA_VERSION, LiveSlotSurface, SurfaceListing, listing_age_weight,
};
use poe2_craft_solver::is_top_tier_base_name;
use poe2_craft_solver::state::{sceptre_base_tier_from_name, slot_key_to_id};
use std::collections::HashMap;

pub(super) fn listing_eff_score_for_slot(l: &SurfaceListing, slot_id: u8, slot_key: &str) -> f64 {
    let Some(slot) = SurfaceSlot::from_key(slot_key, slot_id) else {
        return l.eff_res_score;
    };
    match slot {
        SurfaceSlot::Focus => compute_focus_suffix_score_detailed(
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
        SurfaceSlot::GlovesStr | SurfaceSlot::GlovesStrDex => compute_str_gloves_suffix_score(
            l.max_life,
            l.ele_res,
            l.chaos_res,
            l.int_attr,
            l.rarity,
            l.atk_speed,
            l.crit_score,
            l.flat_atk_dmg,
            l.has_eldra_cull,
        ),
        SurfaceSlot::GlovesInt | SurfaceSlot::GlovesStrInt | SurfaceSlot::GlovesDexInt => {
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
        SurfaceSlot::HelmetInt => compute_helmet_suffix_score(
            l.ele_res,
            l.chaos_res,
            l.int_attr,
            l.rarity,
            l.es_recharge,
        ),
        SurfaceSlot::TowerShield | SurfaceSlot::CrestShield => compute_shield_suffix_score(
            l.max_life,
            l.ele_res,
            l.chaos_res,
            l.int_attr,
            l.es_recharge,
            l.armour_to_ele,
            l.shield_pdr,
            l.shield_block,
            l.has_eldra_shield,
        ),
        SurfaceSlot::BootsInt | SurfaceSlot::BootsDexInt => compute_boots_suffix_score(
            l.ele_res,
            l.chaos_res,
            l.int_attr,
            l.rarity,
            l.has_cbf,
            l.has_cb_imm,
        ),
        SurfaceSlot::BodyArmourInt => compute_body_suffix_score_with_eldra(
            l.ele_res,
            l.chaos_res,
            l.int_attr,
            l.es_recharge,
            l.has_cb_imm,
            l.has_life_as_es || l.has_cbf,
        ),
        SurfaceSlot::Amulet => {
            // `parse.rs` already zeroes `cast_speed` and `crit_score` inside
            // `compute_amulet_suffix_score_for_skills` when `minion_skills > 0 && spell_skills == 0`;
            // NEVER subtract `2.20 * cast_speed + 0.85 * crit_score` a second time!
            let recomputed = compute_amulet_suffix_score_for_skills(
                l.minion_skills,
                l.spell_skills,
                l.pct_max_es,
                l.ele_res,
                l.chaos_res,
                l.int_attr,
                l.rarity,
                l.cast_speed,
                l.crit_score,
                l.flat_es,
            ) + 0.35 * l.max_life
                + 0.15 * l.max_mana
                + 0.80 * l.minion_score
                + 4.5 * l.rithva_reseff;
            l.eff_res_score.max(recomputed)
        }
        SurfaceSlot::TwoHandSword | SurfaceSlot::Quarterstaff => {
            l.eff_res_score.max(compute_two_hand_sword_suffix_score(
                l.atk_speed,
                l.crit_score + 9.0 * l.base_crit_chance,
                l.int_attr,
                l.flat_atk_dmg,
                l.more_spell_dmg,
            ))
        }
        SurfaceSlot::Crossbow | SurfaceSlot::Bow => {
            l.eff_res_score.max(compute_crossbow_suffix_score(
                l.atk_speed,
                l.crit_score + 9.0 * l.base_crit_chance,
                l.int_attr,
                l.flat_atk_dmg,
                l.more_spell_dmg,
            ))
        }
        SurfaceSlot::Sceptre
        | SurfaceSlot::Ring
        | SurfaceSlot::Belt
        | SurfaceSlot::Wand
        | SurfaceSlot::Quiver
        | SurfaceSlot::SapphireJewel
        | SurfaceSlot::RubyJewel
        | SurfaceSlot::EmeraldJewel => l.eff_res_score,
    }
}

impl LiveSurfaceValuator {
    /// Build a fast valuator from a warmed [`LiveSlotSurface`].
    pub fn from_surface(mut surface: LiveSlotSurface) -> Self {
        let slot_id = surface.slot_id;
        let surface_slot = SurfaceSlot::from_key(&surface.slot_key, slot_id);
        if surface_slot == Some(SurfaceSlot::Ring) {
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
                // Guard against double-projecting Trade2 listings whose JSON omitted `quality`
                // despite already displaying Q20+/Q40+ values above PoE2 1.0 Q0 T1 caps:
                // T1 Crit Chance = 44% (`of Lacinating`), T1 Crit Dmg = 30% (`of Annihilation`),
                // T1 Minion Dmg = 30%, T1 Speed = 8% (`of Management`), T1 Minion Life = 30%.
                let already_catalyzed = l.minion_crit_chance > 44.0
                    || l.minion_crit_damage > 30.0
                    || l.minion_dmg > 30.0
                    || l.minion_speed > 9.0
                    || l.minion_life > 30.0;
                if !l.corrupted && l.quality == 0 && min_cnt >= 2 && !already_catalyzed {
                    let is_breach_l = l.base_type.to_ascii_lowercase().contains("breach ring");
                    let has_breach_ess = if is_breach_l {
                        l.source_query == "rg_breach_q60"
                            || l.source_query == "rg_minion_breach_q60_dualcrit"
                            || (l.has_max_quality_20 && (l.crafted || l.fractured))
                    } else {
                        l.has_max_quality_20
                    };
                    let target_q = if is_breach_l && has_breach_ess {
                        60.0
                    } else if is_breach_l || has_breach_ess {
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
        let is_hyb_gloves = surface_slot.is_some_and(SurfaceSlot::is_hybrid_gloves);
        let is_str_gloves = surface_slot.is_some_and(SurfaceSlot::is_str_gloves);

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

        // Defense-in-depth cohort hygiene for already-on-disk surfaces:
        // 1. If a `source_query` tag has `>= 5` timestamped listings AND legacy `None`-timestamp
        //    listings (left over from an interrupted partial merge), drop the legacy ghosts.
        // 2. If `surface.queries` records `fetched_count >= 5` for a tag and total non-corrupted
        //    listings for that tag exceed `fetched_count`, keep only the leading `fetched_count`
        //    listings (which `merge_surface_with_previous` places first as the freshest cohort).
        let mut tag_meta_cap: HashMap<&str, usize> = HashMap::new();
        for q in &surface.queries {
            if !q.tag.is_empty() && q.fetched_count >= 5 {
                tag_meta_cap
                    .entry(q.tag.as_str())
                    .and_modify(|c| *c = (*c).max(q.fetched_count))
                    .or_insert(q.fetched_count);
            }
        }
        let mut tag_ts_counts: HashMap<&str, usize> = HashMap::new();
        let mut tag_total_counts: HashMap<&str, usize> = HashMap::new();
        for l in &surface.listings {
            if l.corrupted || !l.price_div.is_finite() || l.price_div <= 0.0 {
                continue;
            }
            if !l.source_query.is_empty() {
                *tag_total_counts.entry(l.source_query.as_str()).or_insert(0) += 1;
                if l.effective_indexed_utc_secs().is_some() {
                    *tag_ts_counts.entry(l.source_query.as_str()).or_insert(0) += 1;
                }
            }
        }
        let mut tag_accepted: HashMap<&str, usize> = HashMap::new();

        for (idx, l) in surface.listings.iter().enumerate() {
            if l.corrupted || !l.price_div.is_finite() || l.price_div <= 0.0 {
                continue;
            }
            if !l.source_query.is_empty() {
                let tag = l.source_query.as_str();
                if tag_ts_counts.get(tag).copied().unwrap_or(0) >= 5
                    && l.effective_indexed_utc_secs().is_none()
                {
                    continue;
                }
                if let Some(&cap) = tag_meta_cap.get(tag)
                    && tag_total_counts.get(tag).copied().unwrap_or(0) > cap
                {
                    let seen = tag_accepted.entry(tag).or_insert(0);
                    if *seen >= cap {
                        continue;
                    }
                    *seen += 1;
                }
            }
            let Some(slot) = surface_slot else {
                continue;
            };
            let age_w = listing_age_weight(l.effective_indexed_utc_secs(), ref_epoch_s);
            let eff_res = listing_eff_score_for_slot(l, slot_id, &surface.slot_key);
            match slot {
                SurfaceSlot::BootsInt | SurfaceSlot::BootsDexInt => {
                    let is_hyb_boots = slot == SurfaceSlot::BootsDexInt;
                    let min_boot_es = if is_hyb_boots { 35.0 } else { 100.0 };
                    if !l.fractured
                        && !l.crafted
                        && l.ilvl >= 82
                        && l.sockets >= 2
                        && (l.source_query == "s2_i82_base_floor"
                            || l.source_query == "bdi_2s_i82_base"
                            || l.ms < 25)
                    {
                        base_prices.push((l.price_div, age_w));
                    }
                    let ms_tier = bucket_ms(l.ms);
                    if ms_tier > 0 && (l.proj_es >= min_boot_es || (is_hyb_boots && l.has_horror)) {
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
                SurfaceSlot::GlovesStr | SurfaceSlot::GlovesStrDex => {
                    if !l.fractured
                        && !l.crafted
                        && !l.has_horror
                        && l.ilvl >= 80
                        && l.sockets >= 2
                        && (l.source_query == "gstr_2s_i80_base"
                            || l.source_query == "gstrdex_2s_i80_base"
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
                SurfaceSlot::GlovesInt
                | SurfaceSlot::GlovesStrInt
                | SurfaceSlot::GlovesDexInt => {
                    let base_es_cap = if is_hyb_gloves { 65.0 } else { 115.0 };
                    let min_stratum_es = if is_hyb_gloves { 35.0 } else { 55.0 };
                    let stratify_melee =
                        matches!(slot, SurfaceSlot::GlovesDexInt | SurfaceSlot::GlovesStrInt);
                    if !l.fractured
                        && !l.crafted
                        && !l.has_horror
                        && l.ilvl >= 80
                        && l.sockets >= 2
                        && (l.source_query == "g2_i80_base_floor"
                            || l.source_query == "g2_hyb_i80_base_floor"
                            || (l.melee_skills < 2 && l.proj_es < base_es_cap))
                    {
                        base_prices.push((l.price_div, age_w));
                    }
                    if l.proj_es >= min_stratum_es
                        || (stratify_melee && (l.melee_skills >= 2 || l.has_horror))
                    {
                        let key = StratumKey {
                            sockets: l.sockets.clamp(1, 2),
                            melee_skills: if stratify_melee {
                                l.melee_skills.min(2)
                            } else {
                                0
                            },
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
                SurfaceSlot::HelmetInt => {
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
                SurfaceSlot::Focus => {
                    if l.proj_es >= 100.0 {
                        let key = StratumKey {
                            minion_skills: l.minion_skills.min(2),
                            spell_skills: l.spell_skills.min(2),
                            has_eldra: l.has_eldra_focus || l.has_eldra_totem,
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
                SurfaceSlot::TowerShield | SurfaceSlot::CrestShield => {
                    let min_def = if slot == SurfaceSlot::TowerShield {
                        300.0
                    } else {
                        250.0
                    };
                    let base_cap = if slot == SurfaceSlot::TowerShield {
                        600.0
                    } else {
                        550.0
                    };
                    if !l.fractured
                        && !l.crafted
                        && l.ilvl >= 80
                        && l.sockets >= 2
                        && (l.source_query.contains("base") || l.proj_es < base_cap)
                    {
                        base_prices.push((l.price_div, age_w));
                    }
                    if l.proj_es >= min_def || l.has_eldra_shield {
                        let key = StratumKey {
                            sockets: l.sockets.clamp(1, 2),
                            has_eldra: l.has_eldra_shield,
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
                SurfaceSlot::BodyArmourInt => {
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
                SurfaceSlot::Amulet => {
                    let has_any_skill = l.minion_skills > 0
                        || l.spell_skills > 0
                        || l.melee_skills > 0
                        || l.proj_skills > 0
                        || l.all_skills > 0;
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
                        all_skills: l.all_skills.min(4),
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
                SurfaceSlot::TwoHandSword => {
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
                SurfaceSlot::Crossbow => {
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
                            sockets: l.sockets.clamp(1, 3),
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
                SurfaceSlot::Sceptre => {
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
                SurfaceSlot::Ring => {
                    if l.source_query == "rg_breach_base" {
                        if !l.fractured && !l.crafted && l.ilvl >= 82 {
                            base_prices.push((l.price_div, age_w));
                        }
                        continue;
                    }
                    let is_min = l.has_minion_ring_mod();
                    let is_rithva = l.has_rithva_mod();
                    // Pool all non-Rithva Minion Rings (Standard / Prismatic / Gold / Amethyst /
                    // Unset / Breach) into a unified Minion stratum (`base_tier = 0`): Q40/Q60
                    // Breach Rings and Q40 Essence-of-the-Breach Standard Rings trade in the exact
                    // same Trade2 Dual-Crit market, and `RingPointFast` already distinguishes them
                    // via `l_q` (20/40/60), `ele_res`, `chaos_res`, and `rarity`.
                    let key = StratumKey {
                        base_tier: if is_min && !is_rithva {
                            0
                        } else {
                            ring_base_tier_from_name(&l.base_type)
                        },
                        minion_skills: u8::from(is_min),
                        spirit_tier: u8::from(is_rithva),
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
                SurfaceSlot::Belt => {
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
                SurfaceSlot::Wand => {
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
                SurfaceSlot::Quarterstaff => {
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
                SurfaceSlot::Bow => {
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
                            sockets: l.sockets.clamp(1, 3),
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
                SurfaceSlot::Quiver => {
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
                SurfaceSlot::SapphireJewel
                | SurfaceSlot::RubyJewel
                | SurfaceSlot::EmeraldJewel => {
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
            }
        }

        let mut stratum_es_slope: HashMap<StratumKey, f64> = HashMap::new();
        let mut stratum_res_slope: HashMap<StratumKey, f64> = HashMap::new();
        let mut stratum_min_es: HashMap<StratumKey, f64> = HashMap::new();
        let mut stratum_mf: HashMap<StratumKey, Vec<MultiFeaturePoint>> = HashMap::new();
        let mut stratum_mf_model: HashMap<StratumKey, StratumEmpiricalModel> = HashMap::new();
        let mut amulet_spirit_es_slope: HashMap<StratumKey, f64> = HashMap::new();
        let mut amulet_spirit_res_slope: HashMap<StratumKey, f64> = HashMap::new();
        let mut amulet_spirit_mf_model: HashMap<StratumKey, StratumEmpiricalModel> = HashMap::new();
        let mut amulet_nospirit_mf_model: HashMap<StratumKey, StratumEmpiricalModel> =
            HashMap::new();

        for (key, pts) in &mut strata {
            pts.sort_by(|a, b| a.proj_es.total_cmp(&b.proj_es));
            let Some(slot) = surface_slot else {
                continue;
            };
            let spec = slot.spec();
            if !pts.is_empty() {
                let lo_idx = 1usize.min(pts.len() - 1);
                stratum_min_es.insert(*key, pts[lo_idx].proj_es.max(spec.floor_anchor));
            }
            let (min_es_slope, max_es_slope, default_es_slope, min_d_es) = spec.es_slope_bounds;
            if pts.len() >= 8 {
                let third = pts.len() / 3;
                // Use median ES of lower & upper thirds (robust to single extreme ES outlier).
                let lo_es = pts[third / 2].proj_es;
                let hi_es = pts[pts.len() - third + third / 2].proj_es;
                let mut lo_pw: Vec<(f64, f64)> = pts[..third]
                    .iter()
                    .map(|p| (p.price_div, p.age_weight))
                    .collect();
                let mut hi_pw: Vec<(f64, f64)> = pts[pts.len() - third..]
                    .iter()
                    .map(|p| (p.price_div, p.age_weight))
                    .collect();
                // On thin strata (`n = 8..11`, `third < 4`), `robust_weighted_quantiles` cannot
                // drop high troll outliers via its `len >= 4` rule. Winsorize bucket prices
                // against the stratum-wide median and shrink/cap the slope toward `default_es_slope`
                // so a single troll listing can NEVER saturate `stratum_es_slope` to `max_es_slope`!
                if pts.len() < 12 {
                    let mut all_p: Vec<f64> = pts.iter().map(|p| p.price_div).collect();
                    all_p.sort_by(|a, b| a.total_cmp(b));
                    let med_all = all_p[all_p.len() / 2].max(0.05);
                    let p_lo = med_all * 0.25;
                    let p_hi = med_all * 2.5;
                    for (p, _) in &mut lo_pw {
                        *p = p.clamp(p_lo, p_hi);
                    }
                    for (p, _) in &mut hi_pw {
                        *p = p.clamp(p_lo, p_hi);
                    }
                }
                let (_, lo_p) = robust_weighted_quantiles(&lo_pw);
                let (_, hi_p) = robust_weighted_quantiles(&hi_pw);
                let d_es = (hi_es - lo_es).max(min_d_es);
                if lo_p > 0.05 && hi_p > lo_p {
                    let raw_slope = (hi_p / lo_p).ln() / d_es;
                    let slope = if pts.len() < 12 {
                        let alpha = ((pts.len() as f64) - 6.0) / 10.0;
                        let thin_max =
                            default_es_slope + 0.50 * (max_es_slope - default_es_slope);
                        let shrunk = default_es_slope + alpha * (raw_slope - default_es_slope);
                        shrunk.clamp(min_es_slope, thin_max)
                    } else {
                        raw_slope.clamp(min_es_slope, max_es_slope)
                    };
                    stratum_es_slope.insert(*key, slope);
                } else {
                    stratum_es_slope.insert(*key, default_es_slope);
                }
            } else {
                stratum_es_slope.insert(*key, default_es_slope);
            }

            if spec.res_slope_enabled {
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

            if spec.uses_multi_feature && !pts.is_empty() {
                let mut mf_pts = Vec::with_capacity(pts.len());
                for p in pts.iter() {
                    let l = &surface.listings[p.listing_idx];
                    mf_pts.push(MultiFeaturePoint {
                        feats: extract_listing_mf(l, slot, p.proj_es, p.eff_res),
                        price_div: p.price_div,
                        age_weight: p.age_weight,
                        listing_idx: p.listing_idx,
                    });
                }
                let mf_model = StratumEmpiricalModel::fit(&mf_pts);

                // Bimodal Amulet Skill+Spirit regime separation:
                // `+3/+4 Skill` Amulet strata combine 0-Spirit (`a_*3`/`a_*4`) and 35+ Spirit
                // (`a_*3_spirit`/`a_*4_spirit`) listings with a 6x-40x step discontinuity between
                // regimes. Fitting `es_slope`, `res_slope`, and `StratumEmpiricalModel` across
                // BOTH regimes jointly inflates `es_slope` onto the `0->35` cliff (crushing 35-38
                // Spirit amulets below market floor!) and leaks cross-regime sampling differences
                // into spurious orthogonal betas. When both regimes have `>= 6` listings, fit
                // clean regime-local slopes & models!
                if slot == SurfaceSlot::Amulet
                    && (key.minion_skills > 0
                        || key.spell_skills > 0
                        || key.melee_skills > 0
                        || key.proj_skills > 0
                        || key.all_skills > 0)
                {
                    let split = pts.partition_point(|p| p.proj_es < 25.0);
                    let n_lo = split;
                    let n_hi = pts.len().saturating_sub(split);
                    if n_lo >= 6 && n_hi >= 6 {
                        let hi_pts = &pts[split..];
                        // Within-Spirit slope (`35..52 Spirit`, never the `0->35` step!)
                        let third = (hi_pts.len() / 3).max(2);
                        let lo_es: f64 = hi_pts[..third].iter().map(|p| p.proj_es).sum::<f64>()
                            / (third as f64);
                        let hi_es: f64 = hi_pts[hi_pts.len() - third..]
                            .iter()
                            .map(|p| p.proj_es)
                            .sum::<f64>()
                            / (third as f64);
                        let lo_pw: Vec<(f64, f64)> = hi_pts[..third]
                            .iter()
                            .map(|p| (p.price_div, p.age_weight))
                            .collect();
                        let hi_pw: Vec<(f64, f64)> = hi_pts[hi_pts.len() - third..]
                            .iter()
                            .map(|p| (p.price_div, p.age_weight))
                            .collect();
                        let (_, lo_p) = robust_weighted_quantiles(&lo_pw);
                        let (_, hi_p) = robust_weighted_quantiles(&hi_pw);
                        let d_es = (hi_es - lo_es).max(8.0);
                        let sp_slope = if lo_p > 0.05 && hi_p > lo_p {
                            ((hi_p / lo_p).ln() / d_es).clamp(0.005, 0.032)
                        } else {
                            0.015
                        };
                        amulet_spirit_es_slope.insert(*key, sp_slope);

                        // Within-Spirit `eff_res` slope (strictly on `spirit >= 25`, never mixing 0-Spirit!)
                        let mut hi_by_r: Vec<CompactPoint> = hi_pts.to_vec();
                        hi_by_r.sort_by(|a, b| a.eff_res.total_cmp(&b.eff_res));
                        let half = (hi_by_r.len() / 2).max(3);
                        let lo_r: f64 = hi_by_r[..half].iter().map(|p| p.eff_res).sum::<f64>()
                            / (half as f64);
                        let hi_r: f64 = hi_by_r[hi_by_r.len() - half..]
                            .iter()
                            .map(|p| p.eff_res)
                            .sum::<f64>()
                            / (half as f64);
                        let lo_rpw: Vec<(f64, f64)> = hi_by_r[..half]
                            .iter()
                            .map(|p| (p.price_div, p.age_weight))
                            .collect();
                        let hi_rpw: Vec<(f64, f64)> = hi_by_r[hi_by_r.len() - half..]
                            .iter()
                            .map(|p| (p.price_div, p.age_weight))
                            .collect();
                        let (_, lo_rp) = robust_weighted_quantiles(&lo_rpw);
                        let (_, hi_rp) = robust_weighted_quantiles(&hi_rpw);
                        let d_r = (hi_r - lo_r).max(25.0);
                        let sp_r_slope = if lo_rp > 0.05 && hi_rp > lo_rp {
                            ((hi_rp / lo_rp).ln() / d_r).clamp(0.002, 0.012)
                        } else {
                            0.004
                        };
                        amulet_spirit_res_slope.insert(*key, sp_r_slope);

                        amulet_nospirit_mf_model
                            .insert(*key, StratumEmpiricalModel::fit(&mf_pts[..split]));
                        amulet_spirit_mf_model
                            .insert(*key, StratumEmpiricalModel::fit(&mf_pts[split..]));
                    }
                }

                stratum_mf.insert(*key, mf_pts);
                stratum_mf_model.insert(*key, mf_model);
            }
        }

        let clean_base_floor_div = if !base_prices.is_empty() {
            let (q22, _) = robust_weighted_quantiles(&base_prices);
            q22.max(0.05)
        } else {
            0.0
        };

        let horror_discount_ratio = match surface_slot {
            Some(SurfaceSlot::BootsInt | SurfaceSlot::BootsDexInt) => {
                let (es_lo, es_hi) = if surface_slot == Some(SurfaceSlot::BootsDexInt) {
                    (60.0, 155.0)
                } else {
                    (185.0, 260.0)
                };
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
                            .filter(|p| (es_lo..=es_hi).contains(&p.proj_es))
                            .map(|p| (p.price_div, p.age_weight))
                            .collect();
                        let nh_mid: Vec<(f64, f64)> = nh_pts
                            .iter()
                            .filter(|p| (es_lo..=es_hi).contains(&p.proj_es))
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
            Some(
                SurfaceSlot::GlovesInt | SurfaceSlot::GlovesStrInt | SurfaceSlot::GlovesDexInt,
            ) => {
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

        let one_socket_ratio = if matches!(
            surface_slot,
            Some(SurfaceSlot::GlovesInt | SurfaceSlot::GlovesStrInt | SurfaceSlot::GlovesDexInt)
        ) {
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

        let ring_fast: Vec<RingListingFast> = if surface_slot == Some(SurfaceSlot::Ring) {
            surface
                .listings
                .iter()
                .map(|l| {
                    let is_breach = l.base_type.to_ascii_lowercase().contains("breach ring");
                    // Defense-in-depth for already-on-disk surfaces where Breach Ring's native
                    // `+20% to Maximum Quality` implicit previously set `has_max_quality_20`:
                    // `Essence of the Breach` always stamps `{ Fractured, Crafted }` (or came
                    // from `rg_breach_q60`), whereas plain unfractured Breach Rings cap at Q40%.
                    let has_breach_ess = if is_breach {
                        l.source_query == "rg_breach_q60"
                            || l.source_query == "rg_minion_dualcrit_q60"
                            || l.source_query == "rg_minion_breach_q60_dualcrit"
                            || (l.has_max_quality_20 && (l.crafted || l.fractured))
                    } else {
                        l.has_max_quality_20
                    };
                    // True PoE2 1.0 Minion Crit T1 caps: base 36-44% Crit Chance / 27-34% Crit Dmg.
                    // At Q20 (x1.20): <= 52% / 40%. At Q40 (x1.40): <= 61% / 47%.
                    // Non-Breach rings physically cap at Q40 even with Essence of the Breach, so
                    // ONLY infer Q60 on real Breach Rings (and NEVER override an observed l.quality > 0!).
                    let inferred_min_q = if l.quality > 0 {
                        0.0
                    } else if is_breach
                        && (l.source_query == "rg_minion_dualcrit_q60"
                            || l.minion_crit_chance >= 62.0
                            || l.minion_crit_damage >= 48.0)
                    {
                        60.0
                    } else if l.source_query == "rg_minion_dualcrit_q40"
                        || l.minion_crit_chance >= 53.0
                        || l.minion_crit_damage >= 41.0
                    {
                        40.0
                    } else {
                        0.0
                    };
                    let cap_q = if is_breach && has_breach_ess {
                        60.0
                    } else if is_breach || has_breach_ess {
                        40.0
                    } else {
                        20.0
                    };
                    let l_q = if l.corrupted {
                        if l.quality > 0 { l.quality as f64 } else { 20.0 }
                    } else if l.quality > 0 {
                        (l.quality as f64).max(cap_q)
                    } else {
                        cap_q.max(inferred_min_q)
                    };
                    if !l.corrupted {
                        let is_q60 = l.quality >= 50
                            || (is_breach && (has_breach_ess || inferred_min_q >= 55.0));
                        let is_q40 = l.quality >= 35
                            || has_breach_ess
                            || is_breach
                            || inferred_min_q >= 35.0;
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
        let mut ring_strata: HashMap<StratumKey, Vec<RingPointFast>> =
            if surface_slot == Some(SurfaceSlot::Ring) {
                HashMap::with_capacity(strata.len())
            } else {
                HashMap::new()
            };
        let mut belt_strata: HashMap<StratumKey, Vec<BeltPointFast>> =
            if surface_slot == Some(SurfaceSlot::Belt) {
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
                match surface_slot {
                    Some(SurfaceSlot::Ring) => {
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
                    Some(SurfaceSlot::Belt) if l.chaos_res >= 12.0 => {
                        st.belt_chaos_comps += 1;
                    }
                    Some(SurfaceSlot::Focus)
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

            if surface_slot == Some(SurfaceSlot::Ring) {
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
                        is_unset: ring_base_tier_from_name(&l.base_type) == 1,
                    });
                }
                ring_strata.insert(*key, rpts);
            } else if surface_slot == Some(SurfaceSlot::Belt) {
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

        let _ = is_str_gloves;
        Self {
            slot_id,
            surface_slot,
            surface,
            strata,
            stratum_stats,
            stratum_mf,
            stratum_mf_model,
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
            amulet_spirit_es_slope,
            amulet_spirit_res_slope,
            amulet_spirit_mf_model,
            amulet_nospirit_mf_model,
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
}
