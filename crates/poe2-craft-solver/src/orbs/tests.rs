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

#[test]
fn p0_1_astrid_sockets_feature_weapon_iron_penalty_and_spirit_pile_3p3s_gate() {
    use crate::solver::EssenceEntry;
    use crate::state::{
        FAM_ATK_SPEED, FAM_MELEE_LVL, FAM_PHYS_PCT, FeaturizeMode, SLOT_QUARTERSTAFF,
        build_feature_vec_with_mode, projected_defences,
    };

    let pr = SolverPrices::test_fixture();

    // 1. P0-1.1: `out[24]` deducts `eff_astrids_rune_sockets` in BOTH Projected and Actual modes
    let meta_2s = ItemMeta {
        slot_id: SLOT_QUARTERSTAFF,
        ilvl: 82,
        sockets: 2,
        actual_sockets: 2,
        actual_quality: 20,
        quality: 20,
        base_aps: 1.4,
        base_phys_avg_dmg: 180.0,
        filled_rune_sockets: 0,
        weapon_rune_phys_inc: 0,
        ..ItemMeta::default()
    };
    let st_base = CraftState::from_slice(&[pack_mod(0, FAM_PHYS_PCT, 1, 78, 170, 0)]);
    let st_astrid = st_base.with_astrid_socketed();
    assert_eq!(
        build_feature_vec_with_mode(&st_base, &meta_2s, FeaturizeMode::Projected)[24],
        2.0
    );
    assert_eq!(
        build_feature_vec_with_mode(&st_astrid, &meta_2s, FeaturizeMode::Projected)[24],
        1.0,
        "Projected mode out[24] must subtract dynamic astrid_socketed"
    );
    assert_eq!(
        build_feature_vec_with_mode(&st_astrid, &meta_2s, FeaturizeMode::Actual)[24],
        1.0,
        "Actual mode out[24] must subtract dynamic astrid_socketed"
    );

    // 2. P0-1.2: Unsocketed Q20 2S weapon projects 2 -> 1 Iron Runes, penalizing DPS when Astrid is socketed
    let (dps_before, _, _) = projected_defences(&st_base, &meta_2s, false);
    let (dps_after, _, _) = projected_defences(&st_astrid, &meta_2s, false);
    assert!(
        dps_after < dps_before,
        "Unsocketed Q20 2S weapon must incur lost Iron Rune DPS penalty on Astrid ({dps_after} < {dps_before})"
    );

    // 3. P0-1.3a: 1S item NEVER emits ACT_SOCKET_ASTRID and apply_orb_op rejects it
    let mut pools = ModPools::default();
    pools.caps.initialized = true;
    pools.caps.essences.push(EssenceEntry {
        name: "Perfect Essence of Battle".into(),
        side: 1,
        fam: FAM_MELEE_LVL,
        tier: 1,
        ilvl: 72,
        val: 3,
        is_greater: false,
        is_perfect: true,
        is_alloy: false,
        mod_text: "+3 to Level of all Attack Skills".into(),
    });
    pools.caps.essences.push(EssenceEntry {
        name: "Sovereign Alloy".into(),
        side: 1,
        fam: FAM_HORROR,
        tier: 1,
        ilvl: 65,
        val: 25,
        is_greater: false,
        is_perfect: true,
        is_alloy: true,
        mod_text: "25% increased effect of Socketed Augment Items".into(),
    });
    let st_1crafted_1unfrac = CraftState::from_slice(&[
        pack_mod(0, FAM_PHYS_PCT, 1, 78, 170, 0),
        pack_mod(1, FAM_MELEE_LVL, 1, 72, 3, FLG_CRAFTED),
        pack_mod(1, FAM_DEAD_S, 5, 20, 0, 0),
    ]);
    let meta_1s = ItemMeta { sockets: 1, actual_sockets: 1, ..meta_2s };
    let mut acts = Vec::new();
    generate_legal_actions(&st_1crafted_1unfrac, &meta_1s, &pr, Some(&pools), &mut acts);
    assert!(
        !acts.iter().any(|a| a.kind == ACT_SOCKET_ASTRID),
        "1S item must NEVER emit ACT_SOCKET_ASTRID (never consume sole rune socket)"
    );
    let mut pbuf = Vec::new();
    let mut pbuf2 = Vec::new();
    let mut trans = Vec::new();
    apply_orb_op(
        &st_1crafted_1unfrac,
        &Action { kind: ACT_SOCKET_ASTRID, grade_perfect: false, target_idx: -1, cost_d: 1.0 },
        &meta_1s,
        &pools,
        &mut pbuf,
        &mut pbuf2,
        &mut trans,
    );
    assert!(trans.is_empty(), "apply_orb_op must reject SocketAstrid on 1S item");

    // 4. P0-1.3b: Spirit Pile 3P/3S Quarterstaff — 2 Fractured suffixes + 1 Crafted suffix (`unfrac_non_crafted_s == 0`, `open_s == 0`)
    //    No 2nd suffix essence can land without deleting the existing Crafted mod -> MUST NOT emit ACT_SOCKET_ASTRID!
    let spirit_pile = CraftState::from_slice(&[
        pack_mod(0, FAM_PHYS_PCT, 1, 78, 170, 0),
        pack_mod(0, FAM_DEAD_P, 2, 60, 0, 0),
        pack_mod(0, FAM_DEAD_P, 3, 50, 0, 0),
        pack_mod(1, FAM_ATK_SPEED, 1, 77, 25, FLG_FRAC),
        pack_mod(1, FAM_DEAD_S, 4, 40, 0, FLG_FRAC),
        pack_mod(1, FAM_MELEE_LVL, 1, 72, 3, FLG_CRAFTED),
    ]);
    generate_legal_actions(&spirit_pile, &meta_2s, &pr, Some(&pools), &mut acts);
    assert!(
        !acts.iter().any(|a| a.kind == ACT_SOCKET_ASTRID),
        "3P/3S Spirit Pile with 2 Frac + 1 Crafted Suffix must NEVER emit ACT_SOCKET_ASTRID"
    );

    // Contrast: 2S with 1 Crafted suffix + 1 unfractured non-crafted suffix DOES emit ACT_SOCKET_ASTRID!
    generate_legal_actions(&st_1crafted_1unfrac, &meta_2s, &pr, Some(&pools), &mut acts);
    assert!(
        acts.iter().any(|a| a.kind == ACT_SOCKET_ASTRID),
        "2S weapon with legal non-colliding 2nd essence and unfrac non-crafted target must emit ACT_SOCKET_ASTRID"
    );
}

#[test]
fn p0_2_breach_blocked_on_fractured_or_fm_veiled_and_amulet_proj_catalyst() {
    use crate::solver::EssenceEntry;
    use crate::state::{
        FAM_CRAFTED_CHASE, FAM_PROJ_LVL, compute_finishing_cost_for_state,
    };

    let mut pr = SolverPrices::test_fixture();
    pr.cpd = 25.0;
    pr.prices_chaos.insert("sibilant catalyst".into(), 5.0);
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
    let meta_am = ItemMeta {
        slot_id: SLOT_AMULET,
        ilvl: 82,
        actual_quality: 0,
        ..ItemMeta::default()
    };

    // 1. Fractured item MUST block Essence of the Breach in BOTH legal_actions and apply_orb_op
    let st_frac = CraftState::from_slice(&[
        pack_mod(0, FAM_DEAD_P, 4, 40, 0, 0),
        pack_mod(1, FAM_PROJ_LVL, 1, 75, 3, FLG_FRAC),
    ]);
    let mut acts = Vec::new();
    generate_legal_actions(&st_frac, &meta_am, &pr, Some(&pools), &mut acts);
    assert!(
        !acts.iter().any(|a| matches!(a.kind, ACT_ESSENCE_RARE | ACT_ESSENCE_RARE_CROSS_P | ACT_ESSENCE_RARE_CROSS_S)),
        "Essence of the Breach MUST be blocked on an already-fractured item"
    );
    let breach_act = Action { kind: ACT_ESSENCE_RARE, grade_perfect: false, target_idx: 0, cost_d: 0.2 };
    let (mut pbuf, mut pbuf2, mut trans) = (Vec::new(), Vec::new(), Vec::new());
    apply_orb_op(&st_frac, &breach_act, &meta_am, &pools, &mut pbuf, &mut pbuf2, &mut trans);
    assert!(trans.is_empty(), "apply_orb_op must reject Essence of the Breach on fractured item");

    // 2. Pending Forgemark veil (FLG_FM_VEILED) MUST also block Essence of the Breach
    let st_fm = CraftState::from_slice(&[
        pack_mod(0, FAM_DEAD_P, 4, 40, 0, 0),
        pack_mod(1, FAM_HIDE35_VEIL, 0, 35, 0, FLG_FM_VEILED),
    ]);
    generate_legal_actions(&st_fm, &meta_am, &pr, Some(&pools), &mut acts);
    assert!(
        !acts.iter().any(|a| matches!(a.kind, ACT_ESSENCE_RARE | ACT_ESSENCE_RARE_CROSS_P | ACT_ESSENCE_RARE_CROSS_S)),
        "Essence of the Breach MUST be blocked while holding an unrevealed Forgemark veil"
    );
    apply_orb_op(&st_fm, &breach_act, &meta_am, &pools, &mut pbuf, &mut pbuf2, &mut trans);
    assert!(trans.is_empty(), "apply_orb_op must reject Essence of the Breach while FLG_FM_VEILED");

    // 3. Amulet +3 Spell Skills + Essence of the Breach charges 34x Sibilant Catalyst (caster tag),
    //    whereas +3 Projectile Skills has ImplicitTags=[] in 1.0.1 Mods.datc64 -> 0 Catalyst charge!
    let st_spell_breach = CraftState::from_slice(&[
        pack_mod(0, FAM_CRAFTED_CHASE, 1, 72, 20, FLG_CRAFTED | FLG_FRAC),
        pack_mod(1, crate::state::FAM_SPELL_LVL, 1, 75, 3, 0),
    ]);
    let fc_spell = compute_finishing_cost_for_state(&st_spell_breach, &meta_am, &pr);
    assert_eq!(fc_spell.quality_currency.as_deref(), Some("Sibilant Catalyst"));
    assert_eq!(fc_spell.missing_quality, 34);
    assert!((fc_spell.quality_cost_div - (34.0 * 5.0 / 25.0)).abs() < 1e-6);

    let st_proj_breach = CraftState::from_slice(&[
        pack_mod(0, FAM_CRAFTED_CHASE, 1, 72, 20, FLG_CRAFTED | FLG_FRAC),
        pack_mod(1, FAM_PROJ_LVL, 1, 75, 3, 0),
    ]);
    let fc_proj = compute_finishing_cost_for_state(&st_proj_breach, &meta_am, &pr);
    assert_eq!(fc_proj.quality_currency, None);
    assert_eq!(fc_proj.missing_quality, 0);
}

#[test]
fn p0_4_p1_3_p1_4_bloodvial_slots_trap_non_attack_and_stop_labels() {
    use crate::state::{
        FAM_DESEC_CB, FAM_ELDRA_S, compute_finishing_cost_for_state, is_attack_weapon_slot,
        quality_currency_for_slot, slot_key_to_canonical_idx, slot_key_to_id,
    };

    let pr = SolverPrices::test_fixture();
    let st = CraftState::from_slice(&[
        pack_mod(0, FAM_DEAD_P, 4, 40, 0, 0),
        pack_mod(1, FAM_DEAD_S, 4, 40, 0, 0),
    ]);

    // P0-4.1: Sceptre unlocks Bloodvial of Komaki
    let sc_meta = ItemMeta {
        slot_id: SLOT_SCEPTRE,
        slot_key_idx: slot_key_to_canonical_idx("Sceptre"),
        ilvl: 82,
        ..ItemMeta::default()
    };
    assert_eq!(slot_forgemark_names_for_meta(&sc_meta).2, "Bloodvial of Komaki");
    let mut acts = Vec::new();
    generate_legal_actions(&st, &sc_meta, &pr, None, &mut acts);
    assert!(acts.iter().any(|a| a.kind == ACT_ELDRA), "Sceptre ilvl 82 must emit Bloodvial of Komaki");

    // PoE2 1.0.1 Mods.datc64 Domain=30: Crossbow (3), Quarterstaff (6), Spear (4), Talisman (7), Trap (2)
    // all have legal Bloodvial of Komaki pools; only Axes, Claws, and Flails have 0 bloodmarks!
    for (sk, exp_cnt) in [
        ("Crossbow", 3u8),
        ("Quarterstaff", 6u8),
        ("Spear", 4u8),
        ("Talisman", 7u8),
        ("Trap", 2u8),
    ] {
        let m = ItemMeta {
            slot_id: slot_key_to_id(sk),
            slot_key_idx: slot_key_to_canonical_idx(sk),
            ilvl: 82,
            ..ItemMeta::default()
        };
        assert_eq!(slot_forgemark_names_for_meta(&m).2, "Bloodvial of Komaki", "{sk} must use Bloodvial of Komaki");
        assert_eq!(SlotCapabilities::fallback(m.slot_id, Some(sk)).bloodmark_count, exp_cnt);
        generate_legal_actions(&st, &m, &pr, None, &mut acts);
        assert!(acts.iter().any(|a| a.kind == ACT_ELDRA), "{sk} must emit Bloodvial of Komaki");
    }
    for sk in ["One-Hand Axe", "Two-Hand Axe", "Claw", "Flail"] {
        let m = ItemMeta {
            slot_id: slot_key_to_id(sk),
            slot_key_idx: slot_key_to_canonical_idx(sk),
            ilvl: 82,
            ..ItemMeta::default()
        };
        assert!(slot_forgemark_names_for_meta(&m).2.is_empty(), "{sk} must have empty bloodvial name");
        assert_eq!(SlotCapabilities::fallback(m.slot_id, Some(sk)).bloodmark_count, 0);
        generate_legal_actions(&st, &m, &pr, None, &mut acts);
        assert!(!acts.iter().any(|a| a.kind == ACT_ELDRA), "{sk} must NOT emit ACT_ELDRA");
    }

    // P0-4.4: SLOT_BODY fallback has exact 1/5 CB, 1/5 Life-as-ES, 3/5 Decomp
    let body_caps = SlotCapabilities::fallback(SLOT_BODY, Some("Body Armour (INT)"));
    assert_eq!(body_caps.bloodmark_count, 5);
    let p_cb: f64 = body_caps.bloodmark_outcomes.iter().filter(|&&(_, t)| mod_fam(t) == FAM_DESEC_CB).map(|&(p, _)| p).sum();
    let p_es: f64 = body_caps.bloodmark_outcomes.iter().filter(|&&(_, t)| mod_fam(t) == FAM_ELDRA_S).map(|&(p, _)| p).sum();
    let p_dc: f64 = body_caps.bloodmark_outcomes.iter().filter(|&&(_, t)| mod_fam(t) == FAM_ELDRA_DECOMP).map(|&(p, _)| p).sum();
    assert!((p_cb - 0.2).abs() < 1e-6 && (p_es - 0.2).abs() < 1e-6 && (p_dc - 0.6).abs() < 1e-6);

    // P1-3: Trap is NOT an attack weapon (no Whetstones, no Iron Runes), while remaining CAT_WEAPON
    let trap_id = slot_key_to_id("Trap");
    assert!(!is_attack_weapon_slot(trap_id), "Trap must NOT be an attack weapon slot");
    assert_eq!(slot_category(trap_id), CAT_WEAPON);
    assert!(quality_currency_for_slot(trap_id).is_none());
    let trap_meta = ItemMeta {
        slot_id: trap_id,
        slot_key_idx: slot_key_to_canonical_idx("Trap"),
        ilvl: 82,
        sockets: 1,
        actual_quality: 0,
        ..ItemMeta::default()
    };
    let fc_trap = compute_finishing_cost_for_state(&st, &trap_meta, &pr);
    assert_eq!(fc_trap.missing_quality, 0);
    assert_eq!(fc_trap.missing_iron_runes, 0);

    // P1-4: Wand/Staff/Sceptre STOP message excludes Iron Runes; ACT_CHAOS_LOOP says (Regular Chaos, ilvl>=0)
    for sid in [SLOT_WAND, SLOT_STAFF, SLOT_SCEPTRE] {
        let m = ItemMeta { slot_id: sid, ilvl: 82, ..ItemMeta::default() };
        let desc = describe_orb_move(&st, &Action::stop(), &m, &pr, None);
        assert!(
            desc.label.contains("no Q20/Iron Runes"),
            "Caster/Sceptre STOP label must NOT mention Greater Iron Runes: {}",
            desc.label
        );
    }
    let loop_desc = describe_orb_move(
        &st,
        &Action { kind: ACT_CHAOS_LOOP, grade_perfect: false, target_idx: -1, cost_d: 0.05 },
        &sc_meta,
        &pr,
        None,
    );
    assert!(
        loop_desc.outcome_summary.contains("Regular Chaos, ilvl>=0"),
        "ACT_CHAOS_LOOP summary mismatch: {}",
        loop_desc.outcome_summary
    );
}

#[test]
fn breach_catalyse_stop_banner_and_free_unveil_exempt_from_min_craft_net() {
    use crate::state::{
        FAM_CRAFTED_CHASE, FAM_CRIT_CHANCE, FAM_CRIT_MULTI, FAM_MELEE_LVL, FAM_MINION,
        FAM_PROJ_LVL, FAM_SPELL_LVL, jewellery_catalyst_finish_step,
    };
    let pr = SolverPrices::test_fixture();

    // 1. Post-Breach Q0 Amulets (`[FC] +20% to Maximum Quality` + Catalyst-tagged `+3` Skill)
    //    MUST emit explicit STOP & CATALYSE instruction naming exact Catalyst + quantity + `+4` breakpoint!
    //    Verified in PoE2 1.0.1 Mods.datc64: Spell=['caster','gem'], Minion=['minion','gem'], Melee=['attack'];
    //    Projectile Skills has ImplicitTags=[] and MUST NOT recommend Sibilant Catalyst!
    for &(fam, exp_cat, exp_target) in &[
        (FAM_MINION, "Necrotic Catalyst", "+4 Minion"),
        (FAM_SPELL_LVL, "Sibilant Catalyst", "+4 Spell"),
        (FAM_MELEE_LVL, "Reaver Catalyst", "+4 Melee"),
    ] {
        let st = CraftState::from_slice(&[
            pack_mod(0, FAM_CRAFTED_CHASE, 1, 1, 20, FLG_FRAC | FLG_CRAFTED),
            pack_mod(0, FAM_GOOD_SPIRIT, 4, 56, 36, 0),
            pack_mod(1, fam, 1, 75, 3, 0),
        ]);
        let meta_q0 = ItemMeta {
            slot_id: SLOT_AMULET,
            ilvl: 82,
            actual_quality: 0,
            quality: 0,
            fractured_item: true,
            ..ItemMeta::default()
        };
        let step = jewellery_catalyst_finish_step(&st, &meta_q0)
            .expect("Q0 Breach +3 Amulet must produce catalyst finish step");
        assert_eq!(step, (exp_cat, 34, exp_target));

        let desc = describe_orb_move(&st, &Action::stop(), &meta_q0, &pr, None);
        assert!(
            desc.label.starts_with("STOP & CATALYSE:")
                && desc.label.contains("34x")
                && desc.label.contains(exp_cat)
                && desc.label.contains(exp_target),
            "unexpected STOP label for {exp_target}: {}",
            desc.label
        );
        let (short_nm, badge) = crate::parser::short_action_name("STOP", &desc.label);
        assert_eq!(short_nm, "Catalyse & List");
        assert_eq!(badge, "CATALYSE");

        // Once catalyzed to Q34%+, STOP reverts cleanly to Sell As-Is (no redundant catalyst step!)
        let meta_q35 = ItemMeta {
            actual_quality: 35,
            quality: 35,
            ..meta_q0
        };
        assert!(
            jewellery_catalyst_finish_step(&st, &meta_q35).is_none(),
            "Q35% Breach Amulet must not ask to apply catalysts again"
        );
        let desc_q35 = describe_orb_move(&st, &Action::stop(), &meta_q35, &pr, None);
        assert!(
            desc_q35.label.starts_with("STOP & SELL AS-IS"),
            "Q35% STOP label should revert to Sell As-Is, got: {}",
            desc_q35.label
        );
    }

    // +3 Projectile Skills Amulet has empty ImplicitTags in PoE2 1.0.1 Mods.datc64 -> NO Catalyst finish step!
    let st_proj = CraftState::from_slice(&[
        pack_mod(0, FAM_CRAFTED_CHASE, 1, 72, 20, FLG_FRAC | FLG_CRAFTED),
        pack_mod(0, FAM_GOOD_SPIRIT, 4, 56, 36, 0),
        pack_mod(1, FAM_PROJ_LVL, 1, 75, 3, 0),
    ]);
    let meta_proj_q0 = ItemMeta {
        slot_id: SLOT_AMULET,
        ilvl: 82,
        actual_quality: 0,
        quality: 0,
        fractured_item: true,
        ..ItemMeta::default()
    };
    assert_eq!(
        jewellery_catalyst_finish_step(&st_proj, &meta_proj_q0),
        None,
        "+3 Projectile Skills Amulet has ImplicitTags=[] in 1.0.1 Mods.datc64 and cannot catalyse to +4"
    );

    // 2. Post-Breach Q0 Ring with `[FC] +20% to Maximum Quality` emits Q40% (or Q60% on Breach Ring) Catalyst banner
    let st_ring_min = CraftState::from_slice(&[
        pack_mod(0, FAM_CRAFTED_CHASE, 1, 1, 20, FLG_FRAC | FLG_CRAFTED),
        pack_mod(1, FAM_CRIT_CHANCE, 1, 75, 7, 0),
        pack_mod(1, FAM_CRIT_MULTI, 1, 75, 5, 0),
    ]);
    let meta_ring = ItemMeta {
        slot_id: SLOT_RING,
        ilvl: 82,
        actual_quality: 0,
        quality: 0,
        fractured_item: true,
        ..ItemMeta::default()
    };
    assert_eq!(
        jewellery_catalyst_finish_step(&st_ring_min, &meta_ring),
        Some(("Necrotic Catalyst", 40, "Q40% Minion"))
    );

    // 3. `SolveReport::apply_min_craft_net_threshold` MUST NEVER suppress a zero-cost positive-EV
    //    Unveil (`UNVEIL_NO_ECHO` or `UNVEIL_FM`), even when `gain_d < min_craft_net_div`!
    let mk_report = |top_kind: &str, top_short: &str, cost_d: f64, gain_d: f64| crate::SolveReport {
        engine: "Test".into(),
        item: "Viper Locket".into(),
        item_name: "Viper Locket".into(),
        base_type: "Gold Amulet".into(),
        item_class: "Amulets".into(),
        rarity: "Rare".into(),
        slot_key: "Amulet".into(),
        slot_id: SLOT_AMULET,
        ilvl: 79,
        quality: 0,
        sockets: 0,
        corrupted: false,
        lock_reason: None,
        slots: "P3/S3".into(),
        visual_slots: crate::VisualSlots {
            prefixes: Vec::new(),
            suffixes: Vec::new(),
            max_p: 3,
            max_s: 3,
        },
        chaos_per_div: 23.35,
        vendor_for_gold: false,
        projected_es_greater: 0,
        projected_es_perfect: 0,
        total_dps: 0.0,
        phys_dps: 0.0,
        ele_dps: 0.0,
        current_value_d: 1.80,
        current_floor_q30_d: 1.50,
        current_median_q50_d: 1.80,
        comp_confidence: crate::gbdt::CompConfidence::High,
        local_k_comps: 10,
        knn_median_div: Some(3.0),
        unk_poe2db_weights: 0,
        depth: 3,
        states_evaluated: 50,
        elapsed_ms: 1.0,
        warnings: Vec::new(),
        eval_attribution: Vec::new(),
        ranked_lines: vec![
            crate::RankedMove {
                action: top_short.into(),
                kind: top_kind.into(),
                short_name: top_short.into(),
                badge: "CHOOSE 1/3".into(),
                cost_d,
                ev_d: 1.80 + gain_d,
                floor_ev_d: Some(1.80),
                gain_d,
                exp_total_spend_d: None,
                std_d: None,
                target_slot_id: "P3".into(),
                target_mod_text: "Desecrated mod (pick 1 of 3)".into(),
                target_mode: "unveil".into(),
                next_step_short: String::new(),
                outcomes: Vec::new(),
                unveil_picks: Vec::new(),
                unveil_pick_hint: None,
            },
            crate::RankedMove {
                action: "STOP & SELL AS-IS".into(),
                kind: "STOP".into(),
                short_name: "Sell As-Is".into(),
                badge: "DONE".into(),
                cost_d: 0.0,
                ev_d: 1.80,
                floor_ev_d: Some(1.50),
                gain_d: 0.0,
                exp_total_spend_d: None,
                std_d: None,
                target_slot_id: String::new(),
                target_mod_text: "Ready to list as-is".into(),
                target_mode: "none".into(),
                next_step_short: String::new(),
                outcomes: Vec::new(),
                unveil_picks: Vec::new(),
                unveil_pick_hint: None,
            },
        ],
        mdp: None,
        listed_ask_div: None,
        listed_ask_label: None,
        min_net_skipped: None,
    };

    let mut rep_unveil = mk_report("UNVEIL_NO_ECHO", "Unveil (No Echo)", 0.0, 1.44);
    assert!(
        !rep_unveil.apply_min_craft_net_threshold(1.50),
        "FREE (cost=0) Unveil (No Echo) with +1.44d MUST NOT be suppressed by 1.50d min_craft_net_div!"
    );
    assert_eq!(rep_unveil.ranked_lines[0].kind, "UNVEIL_NO_ECHO");
    assert!(rep_unveil.min_net_skipped.is_none());

    let mut rep_fm = mk_report("UNVEIL_FM", "Reveal Forgemark", 0.0, 0.85);
    assert!(
        !rep_fm.apply_min_craft_net_threshold(1.50),
        "FREE (cost=0) Reveal Forgemark with +0.85d MUST NOT be suppressed by 1.50d min_craft_net_div!"
    );
    assert_eq!(rep_fm.ranked_lines[0].kind, "UNVEIL_FM");

    let mut rep_paid = mk_report("ESSENCE_RARE", "Essence of the Breach", 0.15, 1.44);
    assert!(
        rep_paid.apply_min_craft_net_threshold(1.50),
        "Paid craft with +1.44d < 1.50d threshold MUST still be demoted"
    );
    assert_eq!(rep_paid.ranked_lines[0].kind, "STOP");
    assert!(rep_paid.min_net_skipped.is_some());
}

