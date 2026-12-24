//! Unit tests for the composable PoE2 1.0 Orb × Omen rules engine.

use super::*;
use crate::parser::{parse_poe2_item, short_action_name, state_from_parsed};
use crate::poe2db::Poe2Db;
use crate::state::{
    FAM_CAST_SPEED, FAM_DEAD_P, FAM_DEAD_S, FAM_FLAT_ES, FAM_GOOD_SPIRIT, FAM_HORROR,
    FAM_PCT_ES, SLOT_AMULET, SLOT_BODY, SLOT_HELMET,
};

#[test]
fn lament_amulet_minus_one_prefix_enforces_2p_cap_and_free_suffix_exalt() {
    let txt = "\
Item Class: Amulets
Rarity: Rare
Empyrean Braid
Lament Amulet
--------
Requires: Level 48
--------
Item Level: 81
--------
{ Implicit Modifier }
-1 Prefix Modifier allowed
--------
{ Prefix Modifier \"Marchioness'\" (Tier: 2) }
+43(43-46) to Spirit
{ Prefix Modifier \"Hopeful\" (Tier: 3) — Life }
3(3-4)% increased maximum Life
{ Fractured Suffix Modifier \"of Battle\" (Tier: 1) — Attack }
+3 to Level of all Melee Skills
{ Suffix Modifier \"of the Volcano\" (Tier: 3) — Elemental, Fire, Resistance }
+32(31-35)% to Fire Resistance
--------
Fractured Item";
    let pdb = Poe2Db::empty();
    let parsed = parse_poe2_item(txt, &pdb).expect("parse Lament Amulet");
    let (st, meta) = state_from_parsed(&parsed);
    assert_eq!(meta.max_ps(), (2, 3), "Lament Amulet must cap Prefixes at 2");
    assert_eq!(st.open_ps_for(&meta), (0, 1), "2P/2S Lament Amulet has 0 open P and 1 open S");

    let pr = SolverPrices::test_fixture();
    let mut acts = Vec::new();
    generate_legal_actions(&st, &meta, &pr, None, &mut acts);
    assert!(
        !acts.iter().any(|a| matches!(a.kind, ACT_EXALT_P | ACT_EXALT_P2)),
        "2P Lament Amulet must NOT allow Prefix Exalt!"
    );
    let ex_s = acts
        .iter()
        .find(|a| a.kind == ACT_EXALT_S && !a.grade_perfect)
        .expect("2P/2S Lament Amulet allows Suffix Exalt");
    let desc = describe_orb_move(&st, ex_s, &meta, &pr, None);
    assert!(
        desc.omen.starts_with("NONE"),
        "2/2 Prefixes full on Lament Amulet requires NO Dextral Exaltation Omen, got: {}",
        desc.omen
    );
}

#[test]
fn generic_repeatable_chaos_unlocks_fractured_amulet_and_body_without_slot_hacks() {
    let pr = SolverPrices::test_fixture();

    // Fractured +50 Spirit Amulet + 2 junk unfractured mods -> Chaos legal AND repeatable!
    let am_meta = ItemMeta {
        slot_id: SLOT_AMULET,
        ilvl: 82,
        fractured_item: true,
        ..ItemMeta::default()
    };
    let am_st = CraftState::empty()
        .with_added(pack_mod(0, FAM_GOOD_SPIRIT, 1, 75, 50, FLG_FRAC))
        .with_added(pack_mod(0, FAM_DEAD_P, 5, 20, 0, 0))
        .with_added(pack_mod(1, FAM_DEAD_S, 5, 20, 0, 0));
    assert!(is_repeatable_chaos_base(&am_st, &am_meta));
    let mut acts = Vec::new();
    generate_legal_actions(&am_st, &am_meta, &pr, None, &mut acts);
    assert!(
        acts.iter().any(|a| a.kind == ACT_CHAOS_1C),
        "Fractured +50 Spirit Amulet with 2 junk mods MUST emit Chaos Orb!"
    );

    // Fractured T1 Flat ES Body Armour + T1 %ES unfractured + junk -> NOT repeatable (protects T1 %ES!)
    let body_meta = ItemMeta {
        slot_id: SLOT_BODY,
        ilvl: 80,
        fractured_item: true,
        ..ItemMeta::default()
    };
    let body_st = CraftState::empty()
        .with_added(pack_mod(0, FAM_FLAT_ES, 1, 75, 91, FLG_FRAC))
        .with_added(pack_mod(0, FAM_PCT_ES, 1, 78, 107, 0))
        .with_added(pack_mod(1, FAM_DEAD_S, 5, 20, 0, 0));
    assert!(
        !is_repeatable_chaos_base(&body_st, &body_meta),
        "Must NOT treat unfractured T1 %ES + junk as a repeatable Chaos brick!"
    );
}

#[test]
fn fractured_spirit_amulet_emits_regular_greater_and_perfect_chaos_grades() {
    let pr = SolverPrices::test_fixture();
    let am_st = CraftState::empty()
        .with_added(pack_mod(0, FAM_GOOD_SPIRIT, 1, 75, 50, FLG_FRAC))
        .with_added(pack_mod(0, FAM_DEAD_P, 5, 20, 0, 0))
        .with_added(pack_mod(1, FAM_DEAD_S, 5, 20, 0, 0));

    // ilvl 82: Regular (-1), Greater (1, i35+), and Perfect (2, i50+) all emitted & decoded cleanly
    let am_i82 = ItemMeta {
        slot_id: SLOT_AMULET,
        ilvl: 82,
        fractured_item: true,
        ..ItemMeta::default()
    };
    let mut acts = Vec::new();
    generate_legal_actions(&am_st, &am_i82, &pr, None, &mut acts);
    let chaos_acts: Vec<&Action> = acts.iter().filter(|a| a.kind == ACT_CHAOS_1C).collect();
    let reg = chaos_acts
        .iter()
        .find(|a| a.target_idx == -1)
        .expect("Regular 1c Chaos emitted");
    let grt = chaos_acts
        .iter()
        .find(|a| a.target_idx == 1)
        .expect("Greater Chaos (target_idx=1) emitted on Fractured +50 Spirit Amulet");
    let prf = chaos_acts
        .iter()
        .find(|a| a.target_idx == 2)
        .expect("Perfect Chaos (target_idx=2) emitted on Fractured +50 Spirit Amulet");

    assert_eq!(
        decode_orb_op(grt, &am_i82),
        OrbOp::Chaos {
            grade: OrbGrade::Greater,
            remove: RemoveSelector::AnyUnfrac(SideFilter::Any),
        }
    );
    assert_eq!(
        decode_orb_op(prf, &am_i82),
        OrbOp::Chaos {
            grade: OrbGrade::Perfect,
            remove: RemoveSelector::AnyUnfrac(SideFilter::Any),
        }
    );
    let d_reg = describe_orb_move(&am_st, reg, &am_i82, &pr, None);
    let d_grt = describe_orb_move(&am_st, grt, &am_i82, &pr, None);
    let d_prf = describe_orb_move(&am_st, prf, &am_i82, &pr, None);
    assert_eq!(
        short_action_name("CHAOS_1C", &d_reg.label),
        ("Chaos Orb (1c)".into(), "REROLL".into())
    );
    assert_eq!(
        short_action_name("CHAOS_1C", &d_grt.label),
        ("Greater Chaos (i35+)".into(), "REROLL".into())
    );
    assert_eq!(
        short_action_name("CHAOS_1C", &d_prf.label),
        ("Perfect Chaos (i50+)".into(), "REROLL".into())
    );

    // ilvl 40 gates out Perfect (i50+) while preserving Regular + Greater (i35+)
    let am_i40 = ItemMeta { ilvl: 40, ..am_i82 };
    generate_legal_actions(&am_st, &am_i40, &pr, None, &mut acts);
    assert!(acts.iter().any(|a| a.kind == ACT_CHAOS_1C && a.target_idx == -1));
    assert!(acts.iter().any(|a| a.kind == ACT_CHAOS_1C && a.target_idx == 1));
    assert!(!acts.iter().any(|a| a.kind == ACT_CHAOS_1C && a.target_idx == 2));

    // 3 unfractured junk mods on fractured base: Regular allowed, Greater/Perfect skipped
    let am_3junk = am_st.with_added(pack_mod(1, FAM_DEAD_S, 6, 15, 0, 0));
    generate_legal_actions(&am_3junk, &am_i82, &pr, None, &mut acts);
    assert!(acts.iter().any(|a| a.kind == ACT_CHAOS_1C && a.target_idx == -1));
    assert!(!acts.iter().any(|a| a.kind == ACT_CHAOS_1C && a.target_idx >= 1));
}

#[test]
fn generic_whittling_protects_any_ilvl1_crafted_mod_not_only_horror() {
    let pr = SolverPrices::test_fixture();
    let meta = ItemMeta {
        slot_id: SLOT_HELMET,
        ilvl: 82,
        ..ItemMeta::default()
    };
    let mut acts = Vec::new();

    // 1. Non-Horror crafted/essence mod at ilvl 1 (even tied with an ilvl 1 dead mod or low-tier)
    //    MUST block plain Omen of Whittling, while still allowing stacked Sinistral Erasure + Whittling
    //    to snipe the opposite Prefix side (ilvl 20 dead Prefix).
    let crafted_non_horror_i1 = CraftState::empty()
        .with_added(pack_mod(0, FAM_FLAT_ES, 1, 60, 68, 0))
        .with_added(pack_mod(0, FAM_DEAD_P, 6, 20, 0, 0))
        .with_added(pack_mod(1, FAM_CAST_SPEED, 4, 1, 14, FLG_CRAFTED))
        .with_added(pack_mod(1, FAM_GOOD_RES_T1, 1, 60, 38, 0));
    generate_legal_actions(&crafted_non_horror_i1, &meta, &pr, None, &mut acts);
    assert!(
        !acts.iter().any(|a| matches!(a.kind, ACT_WHITTLE_G | ACT_WHITTLE_P)),
        "Plain Whittling MUST protect ANY ilvl<=1 FLG_CRAFTED mod (not just FAM_HORROR)"
    );
    assert!(
        acts.iter().any(|a| a.kind == ACT_WHITTLE_ERASURE_P),
        "Stacked Whittling + Sinistral Erasure MUST remain legal to snipe Prefix i20 past Suffix i1"
    );

    // 2. Classic ilvl 1 Essence of Horror (FAM_HORROR + FLG_CRAFTED) remains protected.
    let horror_i1 = CraftState::empty()
        .with_added(pack_mod(0, FAM_FLAT_ES, 1, 60, 68, 0))
        .with_added(pack_mod(1, FAM_HORROR, 1, 1, 60, FLG_CRAFTED))
        .with_added(pack_mod(1, FAM_DEAD_S, 6, 1, 0, 0));
    generate_legal_actions(&horror_i1, &meta, &pr, None, &mut acts);
    assert!(
        !acts.iter().any(|a| matches!(a.kind, ACT_WHITTLE_G | ACT_WHITTLE_P)),
        "ilvl 1 Essence of Horror tied with ilvl 1 dead mod MUST block plain Whittling"
    );

    // 3. A crafted mod with ilvl > 1 (e.g. ilvl 40 dead/upgradeable mod) IS eligible for Whittling.
    let crafted_i40 = CraftState::empty()
        .with_added(pack_mod(0, FAM_FLAT_ES, 1, 60, 68, 0))
        .with_added(pack_mod(1, FAM_DEAD_S, 5, 40, 0, FLG_CRAFTED))
        .with_added(pack_mod(1, FAM_GOOD_RES_T1, 1, 60, 38, 0));
    generate_legal_actions(&crafted_i40, &meta, &pr, None, &mut acts);
    assert!(
        acts.iter().any(|a| a.kind == ACT_WHITTLE_G),
        "Crafted mod with ilvl > 1 that is dead/upgradeable MUST still allow Whittling"
    );
}

#[test]
fn essence_of_the_breach_fractures_item_blocks_forgemarks_and_charges_necrotic_catalysts() {
    use crate::poe2db::tags_to_catalyst_mask;
    use crate::solver::{CAT_TAG_MINION, EssenceEntry};
    use crate::state::{
        FAM_CRAFTED_CHASE, FAM_CRIT_CHANCE, FAM_CRIT_MULTI, compute_finishing_cost_for_state,
    };

    let pr = SolverPrices::test_fixture();
    let meta = ItemMeta {
        slot_id: SLOT_RING,
        ilvl: 80,
        actual_quality: 0,
        ..ItemMeta::default()
    };
    let mut pools = ModPools::default();
    pools.caps.initialized = true;
    pools.caps.essences.push(EssenceEntry {
        name: "Essence of the Breach".into(),
        side: 0,
        fam: FAM_CRAFTED_CHASE,
        tier: 1,
        ilvl: 1,
        val: 20,
        is_greater: false,
        is_perfect: true,
        is_alloy: false,
        mod_text: "+20% to Maximum Quality".into(),
    });

    // Clean Q0 2-Minion-mod Ring (P3/S3)
    let st_clean = CraftState::empty()
        .with_added(pack_mod(0, FAM_DEAD_P, 6, 40, 0, 0))
        .with_added(pack_mod(0, FAM_DEAD_P, 5, 50, 0, 0))
        .with_added(pack_mod(0, FAM_DEAD_P, 4, 60, 0, 0))
        .with_added(pack_mod(1, FAM_CRIT_CHANCE, 1, 70, 7, 0))
        .with_added(pack_mod(1, FAM_CRIT_MULTI, 1, 70, 5, 0))
        .with_added(pack_mod(1, FAM_GOOD_RES, 4, 40, 28, 0));

    // 1. Finishing cost BEFORE Essence of the Breach: 20x Necrotic Catalyst (Q0 -> Q20)
    let fc_before = compute_finishing_cost_for_state(&st_clean, &meta, &pr);
    assert_eq!(fc_before.quality_currency.as_deref(), Some("Necrotic Catalyst"));
    assert_eq!(fc_before.missing_quality, 20);
    assert!(fc_before.quality_cost_div > 0.0);

    // 2. Apply Essence of the Breach -> MUST stamp BOTH FLG_CRAFTED | FLG_FRAC!
    let breach_act = Action {
        kind: ACT_ESSENCE_RARE,
        grade_perfect: false,
        target_idx: 0,
        cost_d: 0.2,
    };
    let mut trans = Vec::new();
    let mut pbuf = Vec::new();
    let mut pbuf2 = Vec::new();
    apply_orb_op(
        &st_clean,
        &breach_act,
        &meta,
        &pools,
        &mut pbuf,
        &mut pbuf2,
        &mut trans,
    );
    assert!(!trans.is_empty(), "Essence of the Breach must produce transitions");
    for &(_, post) in &trans {
        assert_ne!(
            post.flags_union() & FLG_FRAC,
            0,
            "Essence of the Breach MUST fracture the item (FLG_FRAC)"
        );
        assert!(
            (0..(post.len as usize)).any(|i| {
                let m = post.mods[i];
                mod_fam(m) == FAM_CRAFTED_CHASE
                    && (mod_flags(m) & (FLG_CRAFTED | FLG_FRAC)) == (FLG_CRAFTED | FLG_FRAC)
            }),
            "+20% Max Quality mod from Essence of the Breach must carry FLG_CRAFTED | FLG_FRAC"
        );

        // 3. After Essence of the Breach, NO Forgemark / Hide / Auric Gold / Bloodvial / Fracturing Orb is legal!
        let mut post_acts = Vec::new();
        generate_legal_actions(&post, &meta, &pr, Some(&pools), &mut post_acts);
        assert!(
            !post_acts.iter().any(|a| matches!(
                a.kind,
                ACT_HIDE_1
                    | ACT_HIDE_35
                    | ACT_HIDE_50
                    | ACT_HIDE_S_1
                    | ACT_HIDE_S_35
                    | ACT_HIDE_S_50
                    | ACT_HIDE_2X_P
                    | ACT_HIDE_2X_S
                    | ACT_ELDRA
                    | ACT_FRACTURE
            )),
            "Fractured post-Breach ring must NEVER emit Forgemarks, Hides, Bloodvials, or Fracturing Orb"
        );

        // 4. Finishing cost AFTER Essence of the Breach: 40x Necrotic Catalyst (Q0 -> Q40)!
        let fc_after = compute_finishing_cost_for_state(&post, &meta, &pr);
        assert_eq!(fc_after.quality_currency.as_deref(), Some("Necrotic Catalyst"));
        assert_eq!(fc_after.missing_quality, 40);
        assert!(
            (fc_after.quality_cost_div - 2.0 * fc_before.quality_cost_div).abs() < 1e-9,
            "Q0->Q40 finishing cost must be exactly 2x Q0->Q20 (40x vs 20x Necrotic Catalyst)"
        );
    }

    // 5. Necrotic Catalyst maps cleanly from `minion` tag for Catalysing Exalt on Amulets/Rings.
    assert_eq!(tags_to_catalyst_mask(&["minion".into()]), CAT_TAG_MINION);
}

#[test]
fn amulet_breach_34q_finishing_cost_and_focus_eldra_deterministic_pool() {
    use crate::state::{
        FAM_CRAFTED_CHASE, FAM_ELDRA_S, FAM_MINION, FAM_SPELL_LVL, SLOT_FOCUS,
        compute_finishing_cost_for_state,
    };

    let mut pr = SolverPrices::test_fixture();
    pr.cpd = 23.35;
    pr.prices_chaos.insert("necrotic catalyst".into(), 0.90);
    pr.prices_chaos.insert("sibilant catalyst".into(), 4.00);
    pr.prices_chaos.insert("reaver catalyst".into(), 8.10);

    let meta_am = ItemMeta {
        slot_id: SLOT_AMULET,
        ilvl: 82,
        actual_quality: 0,
        ..Default::default()
    };

    // +3 Minion + Essence of the Breach -> 34x Necrotic Catalyst (~1.31d)
    let st_minion = CraftState::empty()
        .with_added(pack_mod(0, FAM_CRAFTED_CHASE, 1, 1, 20, FLG_CRAFTED | FLG_FRAC))
        .with_added(pack_mod(1, FAM_MINION, 1, 75, 3, 0));
    let fc_m = compute_finishing_cost_for_state(&st_minion, &meta_am, &pr);
    assert_eq!(fc_m.quality_currency.as_deref(), Some("Necrotic Catalyst"));
    assert_eq!(fc_m.missing_quality, 34);
    assert!((fc_m.quality_cost_div - (34.0 * 0.90 / 23.35)).abs() < 1e-6);

    // +3 Spell + Essence of the Breach -> 34x Sibilant Catalyst (~5.82d)
    let st_spell = CraftState::empty()
        .with_added(pack_mod(0, FAM_CRAFTED_CHASE, 1, 1, 20, FLG_CRAFTED | FLG_FRAC))
        .with_added(pack_mod(1, FAM_SPELL_LVL, 1, 75, 3, 0));
    let fc_s = compute_finishing_cost_for_state(&st_spell, &meta_am, &pr);
    assert_eq!(fc_s.quality_currency.as_deref(), Some("Sibilant Catalyst"));
    assert_eq!(fc_s.missing_quality, 34);
    assert!((fc_s.quality_cost_div - (34.0 * 4.00 / 23.35)).abs() < 1e-6);

    // Already Q34 -> 0 missing quality
    let meta_am_q34 = ItemMeta {
        actual_quality: 34,
        ..meta_am
    };
    assert_eq!(
        compute_finishing_cost_for_state(&st_minion, &meta_am_q34, &pr).missing_quality,
        0
    );

    // PoE2 1.0.1 Focus Bloodvial of Eldra fallback: 3-mod pool resolves to 100% FAM_ELDRA_S
    let focus_caps = crate::solver::SlotCapabilities::fallback(SLOT_FOCUS, Some("Focus"));
    assert_eq!(focus_caps.bloodmark_count, 3);
    assert!(
        focus_caps
            .bloodmark_outcomes
            .iter()
            .all(|&(_, tok)| mod_fam(tok) == FAM_ELDRA_S),
        "Focus Bloodvial of Eldra 3-mod pool must map cleanly to FAM_ELDRA_S"
    );
}
