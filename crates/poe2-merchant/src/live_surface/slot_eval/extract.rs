//! Solver `CraftState` + `ItemMeta` feature extraction into [`ExtractedStateStats`].

#![forbid(unsafe_code)]

use super::{ExtractedStateStats, LiveSurfaceValuator, bucket_ms, bucket_spirit};
use crate::live_surface::parse::{
    compute_amulet_suffix_score_for_skills, compute_belt_suffix_score,
    compute_body_suffix_score_with_eldra, compute_boots_suffix_score,
    compute_crossbow_suffix_score, compute_focus_suffix_score_detailed,
    compute_gloves_suffix_score, compute_helmet_suffix_score, compute_quiver_scores,
    compute_ring_suffix_score, compute_shield_suffix_score, compute_str_gloves_suffix_score,
    compute_two_hand_sword_suffix_score,
};
use crate::live_surface::types::SLOT_TWO_HAND_SWORD;
use poe2_craft_solver::state::{
    CraftState, FAM_ALL_RES, FAM_ATK_SPEED, FAM_BOW_PROJ_DMG, FAM_CAST_SPEED, FAM_CHARM_SLOTS,
    FAM_CRAFTED_CHASE, FAM_CRIT_CHANCE, FAM_CRIT_MULTI, FAM_DEAD_P, FAM_DEAD_S, FAM_DESEC_CB,
    FAM_DESEC_RES_T1, FAM_DESEC_S, FAM_ELDRA_S, FAM_ES_RECHARGE, FAM_FLAT_ATK, FAM_FLAT_ELE,
    FAM_FLAT_ES, FAM_GOOD_CHAOS_RES, FAM_GOOD_INT, FAM_GOOD_LIFE, FAM_GOOD_MANA, FAM_GOOD_RARITY,
    FAM_GOOD_RES, FAM_GOOD_RES_T1, FAM_GOOD_SPIRIT, FAM_MELEE_LVL, FAM_MINION, FAM_MS,
    FAM_PCT_AR_EV_ES, FAM_PCT_ES, FAM_PHYS_PCT, FAM_PROJ_LVL, FAM_SPELL_DMG, FAM_SPELL_LVL,
    FLG_CRAFTED, FLG_DESEC,
    FLG_FM_VEILED, FLG_FRAC, FLG_VEILED, ItemMeta, MINION_KIND_CRIT_CHANCE,
    MINION_KIND_CRIT_DAMAGE, MINION_KIND_DMG, MINION_KIND_LIFE, MINION_KIND_NONE,
    MINION_KIND_SPEED, SLOT_AMULET, SLOT_BELT, SLOT_BODY, SLOT_BOOTS, SLOT_BOW, SLOT_CROSSBOW,
    SLOT_FOCUS,
    SLOT_GLOVES, SLOT_HELMET, SLOT_JEWEL, SLOT_QUARTERSTAFF, SLOT_QUIVER, SLOT_RING, SLOT_SCEPTRE,
    SLOT_SHIELD, SLOT_WAND, fnv1a_lower_hash, mod_fam, mod_flags, mod_ilvl, mod_side, mod_tier,
    mod_val, projected_defences, projected_es,
};

#[inline]
fn root_fam_hash_for_mod(m: u64, root_hashes: &[(u64, u64); 6]) -> u64 {
    for &(rt, h) in root_hashes {
        if rt == 0 || h == 0 {
            continue;
        }
        if rt == m {
            return h;
        }
    }
    let side = mod_side(m);
    let fam = mod_fam(m);
    let val = mod_val(m);
    let tier = mod_tier(m);
    for &(rt, h) in root_hashes {
        if rt == 0 || h == 0 {
            continue;
        }
        if mod_side(rt) == side
            && mod_fam(rt) == fam
            && mod_val(rt) == val
            && mod_tier(rt) == tier
        {
            return h;
        }
    }
    0
}

#[inline]
fn is_all_skills_fam_hash(h: u64) -> bool {
    h != 0
        && (h == fnv1a_lower_hash("IncreaseSocketedGemLevel")
            || h == fnv1a_lower_hash("AllSkills")
            || h == fnv1a_lower_hash("AllSkillGemLevel")
            || h == fnv1a_lower_hash("GlobalSkillGemLevel"))
}

#[inline]
fn is_ele_dmg_fam_hash(h: u64) -> bool {
    h != 0
        && (h == fnv1a_lower_hash("FireDamagePercentage")
            || h == fnv1a_lower_hash("ColdDamagePercentage")
            || h == fnv1a_lower_hash("LightningDamagePercentage")
            || h == fnv1a_lower_hash("IncreasedChaosDamage")
            || h == fnv1a_lower_hash("WeaponDamageTypePrefix")
            || h == fnv1a_lower_hash("ElementalDamagePercent")
            || h == fnv1a_lower_hash("IncreasedElementalDamage")
            || h == fnv1a_lower_hash("IncreasedFireDamage")
            || h == fnv1a_lower_hash("IncreasedColdDamage")
            || h == fnv1a_lower_hash("IncreasedLightningDamage"))
}

#[inline]
fn is_cdr_fam_hash(h: u64) -> bool {
    h != 0
        && (h == fnv1a_lower_hash("CooldownRecovery")
            || h == fnv1a_lower_hash("CooldownRecoveryRate")
            || h == fnv1a_lower_hash("SpellCooldownRecovery")
            || h == fnv1a_lower_hash("SpellCooldownRecoveryRate"))
}

#[inline]
fn is_add_proj_fam_hash(h: u64) -> bool {
    h != 0
        && (h == fnv1a_lower_hash("AdditionalArrows")
            || h == fnv1a_lower_hash("AdditionalProjectiles"))
}

#[inline]
fn is_ready_stance_fam_hash(h: u64) -> bool {
    h != 0
        && (h == fnv1a_lower_hash("ReadyStanceDamage")
            || h == fnv1a_lower_hash("DamageWhileActiveBuriedBlades")
            || h == fnv1a_lower_hash("ReadiedSkillEchoChance"))
}

impl LiveSurfaceValuator {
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
        let is_str_dex_gloves =
            meta.slot_id == SLOT_GLOVES && meta.base_ar > 0 && meta.base_ev > 0 && meta.base_es == 0;
        let is_tower_shield =
            meta.slot_id == SLOT_SHIELD && meta.base_ar > 0 && meta.base_es == 0 && meta.base_ev == 0;
        let is_crest_shield =
            meta.slot_id == SLOT_SHIELD && meta.base_ar > 0 && meta.base_es > 0 && meta.base_ev == 0;

        let mut ms = 0u8;
        let mut minion_skills = 0u8;
        let mut spell_skills = 0u8;
        let mut melee_skills = 0u8;
        let mut proj_skills = 0u8;
        let mut all_skills = 0u8;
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
        let mut base_crit_chance = 0.0f64;
        let mut more_spell_dmg = 0.0f64;
        let mut spell_dmg_inc = 0.0f64;
        let mut ele_dmg_inc = 0.0f64;
        let mut extra_ele_dmg = 0.0f64;
        let mut add_proj_chance = 0.0f64;
        let mut has_ready_stance = false;
        let mut flat_atk_dmg = 0.0f64;
        let mut bow_proj_dmg = 0.0f64;
        let mut proj_speed = 0.0f64;
        let mut weapon_extra_dmg = 0.0f64;
        let mut global_def = 0.0f64;
        let mut cooldown_recovery = 0.0f64;
        let mut spirit = 0.0f64;
        let mut max_life = 0.0f64;
        let mut max_mana = 0.0f64;
        let mut charm_slots = meta.charm_slots as f64;
        let mut has_cbf = false;
        let mut has_cb = false;
        let mut has_life_as_es = false;
        let mut has_eldra_cull = false;
        let mut has_eldra_focus = false;
        let mut shield_pdr = 0.0f64;
        let mut shield_block = 0.0f64;
        let mut armour_to_ele = 0.0f64;
        let mut has_eldra_shield = false;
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
                let (kind, raw_val) = meta.root_mod_minion_stats[ri];
                root_minion_kind[pos] = kind;
                let rv = raw_val as f64;
                match kind {
                    MINION_KIND_CRIT_CHANCE if rv > 0.0 => {
                        minion_mod_count = minion_mod_count.saturating_add(1);
                        minion_crit_chance += rv;
                        minion_score += rv * 2.2;
                    }
                    MINION_KIND_CRIT_DAMAGE if rv > 0.0 => {
                        minion_mod_count = minion_mod_count.saturating_add(1);
                        minion_crit_damage += rv;
                        minion_score += rv * 2.8;
                    }
                    MINION_KIND_DMG if rv > 0.0 => {
                        minion_mod_count = minion_mod_count.saturating_add(1);
                        minion_dmg += rv;
                        minion_score += rv * 2.4;
                    }
                    MINION_KIND_SPEED if rv > 0.0 => {
                        minion_mod_count = minion_mod_count.saturating_add(1);
                        minion_speed += rv;
                        minion_score += rv * 8.5;
                    }
                    MINION_KIND_LIFE if rv > 0.0 => {
                        minion_mod_count = minion_mod_count.saturating_add(1);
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
            let fam_hash = root_fam_hash_for_mod(m, &meta.root_mod_fam_hashes);
            let is_root_minion = i < root_minion_matched.len() && root_minion_matched[i];
            let rm_kind = if i < root_minion_kind.len() {
                root_minion_kind[i]
            } else {
                MINION_KIND_NONE
            };
            // In poe2db_1_0.json, ALL Amulet `+X to Level of all Minion/Spell/Melee/Proj Skills`
            // mods share GGG's `IncreaseSocketedGemLevel` family name. Only promote to `all_skills`
            // when the mod is NOT already a specific skill-type family (`FAM_MINION`, `FAM_SPELL_LVL`,
            // `FAM_MELEE_LVL`, `FAM_PROJ_LVL`); otherwise every `+3/+4` Minion/Spell/Melee/Proj
            // Amulet gets a phantom `all_skills = 3..4`, missing its direct stratum and inflating
            // `f15_special` by +240!
            if meta.slot_id == SLOT_AMULET
                && !matches!(f, FAM_MINION | FAM_SPELL_LVL | FAM_MELEE_LVL | FAM_PROJ_LVL)
                && is_all_skills_fam_hash(fam_hash)
            {
                all_skills = all_skills.max((mod_val(m).min(5) as u8).max(1));
            }
            if matches!(meta.slot_id, SLOT_BOOTS | SLOT_BELT | SLOT_FOCUS | SLOT_SHIELD)
                && is_cdr_fam_hash(fam_hash)
            {
                let cdr_v = if v > 2.0 {
                    v
                } else if matches!(meta.slot_id, SLOT_FOCUS | SLOT_SHIELD) {
                    25.0
                } else {
                    15.0
                };
                cooldown_recovery += cdr_v;
            }
            if meta.slot_id == SLOT_TWO_HAND_SWORD && is_ready_stance_fam_hash(fam_hash) {
                has_ready_stance = true;
            }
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
                FAM_PCT_AR_EV_ES => {
                    if meta.slot_id == SLOT_AMULET {
                        global_def += v;
                    }
                }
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
                        } else if is_weapon_surface && v <= 6.0 {
                            base_crit_chance += v;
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
                FAM_SPELL_DMG => {
                    if meta.slot_id == SLOT_SHIELD {
                        armour_to_ele += v;
                    } else {
                        more_spell_dmg += v;
                        if is_ele_dmg_fam_hash(fam_hash) {
                            ele_dmg_inc += v;
                        } else if meta.slot_id == SLOT_WAND && v <= 30.0 && s == 0 {
                            extra_ele_dmg += v;
                        } else if matches!(
                            meta.slot_id,
                            SLOT_WAND | SLOT_AMULET | SLOT_FOCUS | SLOT_JEWEL
                        ) {
                            spell_dmg_inc += v;
                            if meta.slot_id == SLOT_JEWEL && fam_hash == 0 {
                                ele_dmg_inc += v;
                            }
                        } else if matches!(meta.slot_id, SLOT_RING | SLOT_HELMET) {
                            ele_dmg_inc += v;
                        }
                        if is_weapon_surface && !is_ele_dmg_fam_hash(fam_hash) {
                            weapon_extra_dmg += v;
                            extra_ele_dmg += v;
                        }
                    }
                }
                FAM_FLAT_ATK => flat_atk_dmg += v,
                FAM_FLAT_ELE => {
                    if meta.slot_id == SLOT_WAND {
                        extra_ele_dmg += v;
                    } else {
                        flat_atk_dmg += v;
                    }
                }
                FAM_BOW_PROJ_DMG => {
                    if meta.slot_id == SLOT_SHIELD {
                        shield_block += v;
                    } else {
                        bow_proj_dmg += v;
                    }
                    if meta.slot_id == SLOT_BOW
                        && (is_add_proj_fam_hash(fam_hash) || (s == 1 && fam_hash == 0))
                    {
                        add_proj_chance += v / 3.0;
                    }
                    if meta.slot_id == SLOT_TWO_HAND_SWORD
                        && (is_ready_stance_fam_hash(fam_hash)
                            || ((mod_flags(m) & FLG_DESEC) != 0 && v >= 40.0))
                    {
                        has_ready_stance = true;
                    }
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
                                let cond_s = real_mdmg * 1.2;
                                minion_score += cond_s;
                                minion_extra_score += cond_s;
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
                FAM_PHYS_PCT if meta.slot_id == SLOT_SHIELD => {
                    shield_pdr += v;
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
                    SLOT_BOOTS => {
                        if is_cdr_fam_hash(fam_hash) {
                            // CDR already accumulated above via `is_cdr_fam_hash`.
                        } else if v > 2.0 {
                            cooldown_recovery = cooldown_recovery.max(v);
                        } else if mod_val(m) == 1 {
                            ele_res += 12.0;
                        } else {
                            has_cbf = true;
                        }
                    }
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
                        if is_cdr_fam_hash(fam_hash) {
                            // CDR already accumulated above via `is_cdr_fam_hash`.
                        } else if v > 2.0 {
                            cooldown_recovery = cooldown_recovery.max(v);
                        } else {
                            // `Bloodvial of Sevira` (`RingBonuses` / `Mage's Legacy` / `Purity of ...`)
                            has_sevira = true;
                        }
                    }
                    SLOT_GLOVES => {
                        // `Bloodvial of Eldra` (`Critical Strikes have Culling Strike`)
                        has_eldra_cull = true;
                    }
                    SLOT_FOCUS => {
                        // PoE2 1.0.1 `Bloodvial of Eldra` on Focus (`20–30% CDR`,
                        // `75–100% reduced Critical Damage Bonus`, or `+1 Summoned Totems`).
                        has_eldra_focus = true;
                        if fam_hash == 0 || is_cdr_fam_hash(fam_hash) {
                            cooldown_recovery =
                                cooldown_recovery.max(if v > 2.0 { v } else { 20.0 });
                        }
                    }
                    SLOT_SHIELD => {
                        // PoE2 1.0.1 `Bloodvial of Eldra` on Shields (`+1 Summoned Totems`,
                        // `20–30% CDR`, `+2–4% Max Block`, or `75–100% Reduced Crit Bonus`).
                        has_eldra_shield = true;
                        if fam_hash == 0 || is_cdr_fam_hash(fam_hash) {
                            cooldown_recovery =
                                cooldown_recovery.max(if v > 2.0 { v } else { 20.0 });
                        }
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
                        // Verified against poe2db_1_0.json: `(5-10)% increased Reservation Efficiency
                        // of Skills` is Ring-only (`Bloodvial of Rithva` on Amulet rolls niche
                        // `Grants Skill: Unleash / Impurity / Spellslinger / Sigil of Power` &
                        // Warcry mods). Do NOT award phantom Reservation Efficiency bonus on Amulets!
                    }
                    SLOT_HELMET
                    | SLOT_SCEPTRE
                    | SLOT_WAND
                    | SLOT_TWO_HAND_SWORD
                    | SLOT_CROSSBOW
                    | SLOT_QUARTERSTAFF
                    | SLOT_BOW
                    | SLOT_QUIVER
                    | SLOT_JEWEL => {
                        // Explicit no-op: never misclassify non-Boots Bloodmarks as `has_cbf`!
                    }
                    _ => {}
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
        // Q34%+ Catalyst quality upgrades Catalyst-tagged `+3` Skill levels to `floor(3 * 1.34) = +4`
        // (`34x Necrotic` for Minion [`minion`], `34x Sibilant` for Spell [`caster`], `34x Reaver`
        // for Melee [`attack`] — exact Catalyst cost is deducted in `compute_finishing_cost_for_state`).
        // Verified in PoE2 1.0.1 `Mods.datc64`: `+3 Projectile Skills` has empty `ImplicitTags` (`[]`)
        // and CANNOT be scaled to `+4` by any Catalyst!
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
        // Jewellery holds only ONE Catalyst type: when `minion_projected` already scaled Minion
        // mods with Necrotic Catalysts, do NOT also scale non-Minion mods (Res/Life/Mana/etc.)!
        if matches!(meta.slot_id, SLOT_RING | SLOT_AMULET)
            && !meta.corrupted
            && !minion_projected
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
        if meta.slot_id == SLOT_SHIELD {
            max_life += meta.extra_bonus[3].max(0.0);
            ele_res += meta.extra_bonus[9].max(0.0);
            chaos_res += meta.extra_bonus[10].max(0.0);
            int_attr += meta.extra_bonus[11].max(0.0);
            armour_to_ele += meta.extra_bonus[18].max(0.0);
            shield_pdr += meta.extra_bonus[19].max(0.0);
            shield_block += meta.extra_bonus[21].max(0.0);
            if meta.extra_bonus[26] > 0.0 {
                has_eldra_shield = true;
            }
        }
        let has_ulaman_proj_to_bow =
            meta.slot_id == SLOT_QUIVER && (has_cb || meta.extra_bonus[27] > 0.0);

        let proj_es = match meta.slot_id {
            SLOT_BOOTS | SLOT_HELMET | SLOT_FOCUS | SLOT_BODY => {
                projected_es(st, meta, false) as f64
            }
            SLOT_GLOVES if is_str_gloves => {
                let (_, _, proj_ar) = projected_defences(st, meta, false);
                proj_ar as f64
            }
            SLOT_GLOVES if is_str_dex_gloves => {
                let (_, proj_ev, proj_ar) = projected_defences(st, meta, false);
                (proj_ar + proj_ev) as f64
            }
            SLOT_GLOVES => projected_es(st, meta, false) as f64,
            SLOT_SHIELD if is_tower_shield => {
                let (_, _, proj_ar) = projected_defences(st, meta, false);
                proj_ar as f64
            }
            SLOT_SHIELD if is_crest_shield => {
                let (proj_es_v, _, proj_ar_v) = projected_defences(st, meta, false);
                (proj_ar_v as f64) + 3.0 * (proj_es_v as f64)
            }
            SLOT_SHIELD => {
                let (proj_es_v, proj_ev_v, proj_ar_v) = projected_defences(st, meta, false);
                (proj_ar_v + proj_ev_v) as f64 + 3.0 * (proj_es_v as f64)
            }
            SLOT_AMULET => spirit,
            SLOT_SCEPTRE => {
                let q_mult = 1.0 + (meta.quality.max(20) as f64) * 0.01;
                let from_pct = 100.0 * q_mult * (1.0 + spirit.max(0.0) * 0.01);
                from_pct.max(meta.actual_es).max(100.0)
            }
            SLOT_TWO_HAND_SWORD => {
                let (tot_dps, phys_dps, _) = projected_defences(st, meta, false);
                if phys_dps > 0 {
                    phys_dps as f64
                } else {
                    tot_dps as f64
                }
            }
            SLOT_QUARTERSTAFF => {
                let (tot_dps, phys_dps, _) = projected_defences(st, meta, false);
                if phys_dps > 0 {
                    (phys_dps as f64).max((tot_dps as f64) * 0.88)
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
            _ => 0.0,
        };

        let eff_res = match meta.slot_id {
            SLOT_BOOTS => {
                compute_boots_suffix_score(ele_res, chaos_res, int_attr, rarity, has_cbf, has_cb)
            }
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
            SLOT_GLOVES if is_str_gloves || is_str_dex_gloves => compute_str_gloves_suffix_score(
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
            SLOT_SHIELD => compute_shield_suffix_score(
                max_life,
                ele_res,
                chaos_res,
                int_attr,
                es_recharge,
                armour_to_ele,
                shield_pdr,
                shield_block,
                has_eldra_shield,
            ),
            SLOT_BODY => compute_body_suffix_score_with_eldra(
                ele_res,
                chaos_res,
                int_attr,
                es_recharge,
                has_cb,
                has_life_as_es,
            ),
            SLOT_AMULET => {
                compute_amulet_suffix_score_for_skills(
                    minion_skills,
                    spell_skills,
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
                crit_score + 9.0 * base_crit_chance,
                int_attr,
                bow_proj_dmg,
                weapon_extra_dmg,
            ),
            SLOT_CROSSBOW | SLOT_BOW => compute_crossbow_suffix_score(
                atk_speed,
                crit_score + 9.0 * base_crit_chance,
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
            _ => 0.0,
        };

        let has_grenade = meta.slot_id == SLOT_CROSSBOW && bow_proj_dmg >= 45.0;
        if meta.slot_id == SLOT_TWO_HAND_SWORD && bow_proj_dmg >= 40.0 {
            has_ready_stance = true;
        }
        let (max_p, max_s) = meta.max_ps();
        let total_cap = max_p.saturating_add(max_s);
        let open_affixes = total_cap.saturating_sub(st.len);
        let eff_sockets = meta.sockets.saturating_sub(st.eff_astrids_rune_sockets(meta));
        let (ally_dmg, ally_speed, ally_crit) = if meta.slot_id == SLOT_SCEPTRE {
            (more_spell_dmg, atk_speed.max(cast_speed), crit_score)
        } else {
            (0.0, 0.0, 0.0)
        };

        ExtractedStateStats {
            eff_sockets,
            proj_es,
            ms_tier: bucket_ms(ms),
            has_horror,
            minion_skills,
            spell_skills,
            melee_skills,
            proj_skills,
            all_skills,
            spirit_tier: bucket_spirit(spirit),
            has_grenade,
            eff_res,
            ele_res,
            rarity,
            chaos_res,
            int_attr,
            max_life,
            max_mana,
            flat_es,
            pct_max_es,
            global_def,
            es_recharge,
            cooldown_recovery,
            charm_slots: (charm_slots.round() as u8).min(6),
            cast_speed,
            atk_speed,
            spell_crit_chance,
            spell_crit_damage,
            crit_score,
            crit_multi,
            base_crit_chance,
            more_spell_dmg,
            spell_dmg_inc,
            ele_dmg_inc,
            extra_ele_dmg,
            add_proj_chance,
            has_ready_stance,
            flat_atk_dmg,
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
            ally_dmg,
            ally_speed,
            ally_crit,
            has_melee_splash,
            has_max_quality_20,
            eff_quality,
            rithva_reseff,
            has_sevira,
            has_life_as_es,
            has_cbf,
            has_cb,
            has_eldra_cull,
            has_eldra_focus,
            shield_pdr,
            shield_block,
            armour_to_ele,
            has_eldra_shield,
            open_affixes,
            fractured,
            crafted,
            desecrated,
            fm_veiled,
        }
    }
}
