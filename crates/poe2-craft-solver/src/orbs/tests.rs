//! Unit tests for the composable PoE2 1.0 Orb × Omen rules engine.

use super::*;
use crate::parser::{parse_poe2_item, short_action_name, state_from_parsed};
use crate::poe2db::Poe2Db;
use crate::state::{
    FAM_CAST_SPEED, FAM_DEAD_P, FAM_DEAD_S, FAM_FLAT_ES, FAM_GOOD_SPIRIT, FAM_HORROR,
    FAM_ELDRA_DECOMP, FAM_HIDE35_VEIL, FAM_PCT_ES, SLOT_AMULET, SLOT_BODY, SLOT_HELMET, pack_mod,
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

    // 2. Essence of the Breach replaces a mod with a Crafted, Fractured one; every prefix it can replace.
    for i in 0..3 {
        let post = st_clean
            .with_removed(i)
            .with_added(pack_mod(0, FAM_CRAFTED_CHASE, 1, 1, 20, FLG_CRAFTED | FLG_FRAC));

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
        FAM_ATK_SPEED, FAM_MELEE_LVL, FAM_PHYS_PCT, SLOT_QUARTERSTAFF, projected_defences,
    };

    let pr = SolverPrices::test_fixture();

    // 1. P0-1.1: `eff_astrids_rune_sockets` deducts 1 Iron Rune socket in BOTH Projected and Actual modes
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
        meta_2s
            .sockets
            .saturating_sub(st_base.eff_astrids_rune_sockets(&meta_2s)),
        2
    );
    assert_eq!(
        meta_2s
            .sockets
            .saturating_sub(st_astrid.eff_astrids_rune_sockets(&meta_2s)),
        1,
        "Projected sockets must subtract dynamic astrid_socketed"
    );
    assert_eq!(
        meta_2s
            .actual_sockets
            .saturating_sub(st_astrid.eff_astrids_rune_sockets(&meta_2s)),
        1,
        "Actual sockets must subtract dynamic astrid_socketed"
    );

    // 2. P0-1.2: Unsocketed Q20 2S weapon projects 2 -> 1 Iron Runes, penalizing DPS when Astrid is socketed
    let (dps_before, _, _) = projected_defences(&st_base, &meta_2s, false);
    let (dps_after, _, _) = projected_defences(&st_astrid, &meta_2s, false);
    assert!(
        dps_after < dps_before,
        "Unsocketed Q20 2S weapon must incur lost Iron Rune DPS penalty on Astrid ({dps_after} < {dps_before})"
    );

    // 3. P0-1.3a: 1S item NEVER emits ACT_SOCKET_ASTRID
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

    // 1. Live-verified PoE2 1.0: already-fractured item MUST STRICTLY BLOCK Essence of the Breach!
    let st_frac = CraftState::from_slice(&[
        pack_mod(0, FAM_DEAD_P, 4, 40, 0, 0),
        pack_mod(1, FAM_PROJ_LVL, 1, 75, 3, FLG_FRAC),
    ]);
    let mut acts = Vec::new();
    generate_legal_actions(&st_frac, &meta_am, &pr, Some(&pools), &mut acts);
    assert!(
        !acts.iter().any(|a| matches!(a.kind, ACT_ESSENCE_RARE | ACT_ESSENCE_RARE_CROSS_P | ACT_ESSENCE_RARE_CROSS_S)),
        "Essence of the Breach MUST be strictly blocked on an already-fractured item"
    );

    // 2. Live-verified PoE2 1.0: Pending unrevealed Forgemark/Bloodmark veil (`FLG_FM_VEILED`)
    //    is NOT fractured yet — `Essence of the Breach` IS legal (Sinistral protects Suffix veil
    //    at 0% risk; Dextral / Suffix removal includes the unrevealed veil in `AnyUnfrac`!).
    let st_fm = CraftState::from_slice(&[
        pack_mod(0, FAM_DEAD_P, 4, 40, 0, 0),
        pack_mod(1, FAM_HIDE35_VEIL, 0, 35, 0, FLG_FM_VEILED),
    ]);
    generate_legal_actions(&st_fm, &meta_am, &pr, Some(&pools), &mut acts);
    assert!(
        acts.iter().any(|a| a.kind == ACT_ESSENCE_RARE && a.grade_perfect),
        "Essence of the Breach + Sinistral Crystallisation MUST be legal with pending Suffix Forgemark veil"
    );
    assert!(
        acts.iter().any(|a| a.kind == ACT_ESSENCE_RARE_CROSS_S && a.grade_perfect),
        "Cross-side Dextral Crystallisation + Breach MUST be legal (and risks erasing the unrevealed Suffix veil)"
    );
    let (_, unfrac_s_cnt, _) =
        select_remove_indices(&st_fm, RemoveSelector::AnyUnfrac(SideFilter::Suffix));
    assert_eq!(
        unfrac_s_cnt, 1,
        "Unrevealed FLG_FM_VEILED Suffix is NOT fractured yet and must sit in AnyUnfrac removal pool"
    );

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
}

#[test]
fn regression_magic_alchemy_gloves_eldra_whittle_sceptre_lords_jewel_sevira_and_stop_catalyse_cost() {
    use crate::parser::{parse_poe2_item, state_from_parsed};
    use crate::poe2db::Poe2Db;
    use crate::solver::compute_legal_moves;

    let pdb = Poe2Db::empty();
    let pr = SolverPrices::test_fixture();

    // 1. Magic Helmet (`07_Helmet_INT.txt`) MUST allow Patch 0.5/1.0 Orb of Alchemy (Normal OR Magic -> 4-mod Rare)
    let magic_helm = concat!(
        "Item Class: Helmets\nRarity: Magic\nAncestral Tiara of the Lightning\n--------\n",
        "Energy Shield: 109\n--------\nItem Level: 80\n--------\n",
        "{ Suffix Modifier \"of the Lightning\" (Tier: 2) — Elemental, Lightning, Resistance }\n",
        "+39(36-40)% to Lightning Resistance\n",
    );
    let p_mh = parse_poe2_item(magic_helm, &pdb).unwrap();
    let (st_mh, meta_mh) = state_from_parsed(&p_mh);
    let (pools_mh, _) = pdb.build_mod_pools(&p_mh.slot_key, meta_mh.ilvl);
    let rep_mh = compute_legal_moves(&p_mh, &st_mh, &meta_mh, &pr, &pools_mh);
    assert!(
        rep_mh.legal_moves.iter().any(|m| m.kind == "ALCHEMY"),
        "PoE2 1.0 Magic item MUST allow Orb of Alchemy (Normal or Magic -> 4-mod Rare): {:?}",
        rep_mh.legal_moves
    );
    assert!(
        !rep_mh.illegal_reasons.iter().any(|r| r.category == "Orb of Alchemy"),
        "PoE2 1.0 Magic item must NOT list Orb of Alchemy as illegal"
    );

    // Normal Mace MUST still allow Orb of Alchemy
    let normal_mace = concat!(
        "Item Class: One Hand Maces\nRarity: Normal\nExceptional Crown Mace\n--------\n",
        "Quality: +23% (augmented)\nItem Level: 82\n",
    );
    let p_nm = parse_poe2_item(normal_mace, &pdb).unwrap();
    let (st_nm, meta_nm) = state_from_parsed(&p_nm);
    let (pools_nm, _) = pdb.build_mod_pools(&p_nm.slot_key, meta_nm.ilvl);
    let rep_nm = compute_legal_moves(&p_nm, &st_nm, &meta_nm, &pr, &pools_nm);
    assert!(
        rep_nm.legal_moves.iter().any(|m| m.kind == "ALCHEMY"),
        "Normal item MUST still allow Orb of Alchemy"
    );

    // 2. Unfractured i79 Rare STR Gloves (`08_Gloves_STR.txt`) MUST emit Bloodvial of Eldra & Omen of Whittling
    let gloves_str = concat!(
        "Item Class: Gloves\nRarity: Rare\nVengeance Touch\nOrnate Mitts\n--------\n",
        "Quality: +20% (augmented)\nArmour: 591 (augmented)\n--------\nSockets: S J \n--------\n",
        "Item Level: 79\n--------\n",
        "Destroys all Augment Sockets on the item to create a Jewel Socket (rune)\n--------\n",
        "{ Prefix Modifier \"Crocodile's\" (Tier: 1) — Life, Armour }\n42(39-42)% increased Armour\n+44(42-49) to maximum Life\n",
        "{ Prefix Modifier \"Encased\" (Tier: 1) — Armour }\n+176(160-190) to Armour\n",
        "{ Prefix Modifier \"Shocking\" (Tier: 3) — Damage, Elemental, Lightning, Attack }\nAdds 2(1-2) to 42(41-47) Lightning damage to Attacks\n",
        "{ Suffix Modifier \"of Exile\" (Tier: 2) — Chaos, Resistance }\n+23(20-23)% to Chaos Resistance\n",
        "{ Suffix Modifier \"of the Titan\" (Tier: 1) — Attribute }\n+31(31-33) to Strength\n",
        "{ Suffix Modifier \"of Archaeology\" (Tier: 1) }\n16(15-18)% increased Rarity of Items found\n",
    );
    let p_gl = parse_poe2_item(gloves_str, &pdb).unwrap();
    let (st_gl, meta_gl) = state_from_parsed(&p_gl);
    let (pools_gl, _) = pdb.build_mod_pools(&p_gl.slot_key, meta_gl.ilvl);
    let rep_gl = compute_legal_moves(&p_gl, &st_gl, &meta_gl, &pr, &pools_gl);
    assert!(
        rep_gl.legal_moves.iter().any(|m| m.kind == "ELDRA" && m.name.contains("Bloodvial of Eldra")),
        "Unfractured i79 Gloves (STR) MUST emit Bloodvial of Eldra: {:?}",
        rep_gl.legal_moves.iter().map(|m| (&m.kind, &m.name)).collect::<Vec<_>>()
    );
    assert!(
        rep_gl.legal_moves.iter().any(|m| m.kind == "WHITTLE_G" || m.kind == "WHITTLE_P"),
        "Unfractured i79 Gloves (STR) MUST emit Omen of Whittling: {:?}",
        rep_gl.legal_moves.iter().map(|m| (&m.kind, &m.name)).collect::<Vec<_>>()
    );

    // 3. i82 Sceptre (`04_Sceptre.txt`) with real prefix/suffix pools & empty desecrated tables
    //    (exact shape of live `poe2db_1_0.json`) MUST emit all 3 Abyssal Lord Omens
    let sceptre_db = Poe2Db::load_from_str(
        r#"{
            "Sceptre": {
                "prefix": [{
                    "family": "Spirit",
                    "tags": ["spirit"],
                    "tiers": [{"ilvl": 75, "weight": 1000, "weight_known": true, "str": "40% increased Spirit", "name": "Lord's"}]
                }],
                "suffix": [{
                    "family": "MinionAttackSpeed",
                    "tags": ["minion"],
                    "tiers": [{"ilvl": 75, "weight": 1000, "weight_known": true, "str": "Allies in your Presence have 20% increased Attack Speed", "name": "of Command"}]
                }],
                "desecrated_prefix": [],
                "desecrated_suffix": [],
                "bloodmark": []
            }
        }"#,
    )
    .unwrap();
    let sceptre = concat!(
        "Item Class: Sceptres\nRarity: Rare\nHypnotic Bane\nOmen Sceptre\n--------\n",
        "Spirit: 100\n--------\nItem Level: 82\n--------\nGrants Skill: Level 18 Malice\n--------\n",
        "{ Prefix Modifier \"Crackling\" (Tier: 6) }\nAllies in your Presence deal 1 to 23(23-27) added Attack Lightning Damage\n",
        "{ Prefix Modifier \"Chilled\" (Tier: 8) }\nAllies in your Presence deal 4(3-4) to 6(5-8) added Attack Cold Damage\n",
        "{ Suffix Modifier \"of the Talented\" (Tier: 3) }\n25% reduced Attribute Requirements\n",
        "{ Suffix Modifier \"of Menace\" (Tier: 6) }\nAllies in your Presence have 11(10-14)% increased Critical Hit Chance\n",
    );
    let p_sc = parse_poe2_item(sceptre, &sceptre_db).unwrap();
    let (st_sc, meta_sc) = state_from_parsed(&p_sc);
    let (pools_sc, _) = sceptre_db.build_mod_pools(&p_sc.slot_key, meta_sc.ilvl);
    let rep_sc = compute_legal_moves(&p_sc, &st_sc, &meta_sc, &pr, &pools_sc);
    for lord in ["Omen of the Sovereign", "Omen of the Liege", "Omen of the Blackblooded"] {
        assert!(
            rep_sc.legal_moves.iter().any(|m| m.kind == "LORD_DESEC" && m.omen.contains(lord)),
            "i82 Sceptre MUST emit {lord}, got: {:?}",
            rep_sc
                .legal_moves
                .iter()
                .filter(|m| m.kind == "LORD_DESEC")
                .map(|m| (&m.omen, &m.name))
                .collect::<Vec<_>>()
        );
    }

    // 4. i80 Emerald Jewel (`05_Emerald_Jewel.txt`, all T1, empty bloodmark array) MUST emit Bloodstone of Sevira
    let jewel_db = Poe2Db::load_from_str(
        r#"{"Emerald Jewel": {"prefix": [], "suffix": [], "bloodmark": []}}"#,
    )
    .unwrap();
    let jewel = concat!(
        "Item Class: Jewels\nRarity: Rare\nRapture Glisten\nEmerald\n--------\n",
        "Item Level: 80\n--------\n",
        "{ Prefix Modifier \"Archer's\" (Tier: 1) — Damage }\n11(8-12)% increased Projectile Damage\n",
        "{ Prefix Modifier \"Venomous\" (Tier: 1) — Damage, Ailment }\n10(8-12)% increased Magnitude of Poison you inflict\n",
        "{ Suffix Modifier \"of Speed\" (Tier: 1) — Speed }\n2(1-2)% increased Movement Speed\n",
        "{ Suffix Modifier \"of Alacrity\" (Tier: 1) — Attack, Speed }\n3(2-4)% increased Attack Speed\n",
    );
    let p_jw = parse_poe2_item(jewel, &jewel_db).unwrap();
    let (st_jw, meta_jw) = state_from_parsed(&p_jw);
    let (pools_jw, _) = jewel_db.build_mod_pools(&p_jw.slot_key, meta_jw.ilvl);
    let rep_jw = compute_legal_moves(&p_jw, &st_jw, &meta_jw, &pr, &pools_jw);
    assert!(
        rep_jw
            .legal_moves
            .iter()
            .any(|m| m.kind == "ELDRA" && m.name.contains("Bloodstone of Sevira") && !m.name.contains("Bloodvial")),
        "Emerald Jewel MUST emit Bloodstone of Sevira (never gear Bloodvial): {:?}",
        rep_jw.legal_moves.iter().map(|m| (&m.kind, &m.name)).collect::<Vec<_>>()
    );

    // 5. Q40% Breach Ring (`02_Ring.txt`) `STOP & CATALYSE` MUST price `20x Necrotic Catalyst` (NOT 0.0!)
    let breach_ring = concat!(
        "Item Class: Rings\nRarity: Rare\nBramble Knot\nBreach Ring\n--------\n",
        "Quality (Minion Modifiers): +40% (augmented)\n--------\n",
        "Item Level: 82\n--------\n",
        "{ Implicit Modifier }\n+20% to Maximum Quality\n--------\n",
        "{ Fractured Crafted Prefix Modifier \"Breachlord's\" (Tier: 1) }\n+20% to Maximum Quality — Unscalable Value\n",
        "{ Prefix Modifier \"Steady\" (Tier: 3) — Attack }\n+195(168-236) to Accuracy Rating\n",
        "{ Suffix Modifier \"of Gouging\" (Tier: 1) — Minion, Critical — 40% Increased }\nMinions have 25(21-28)% increased Critical Hit Chance\n",
        "{ Suffix Modifier \"of Desensitisation\" (Tier: 1) — Elemental, Fire, Cold, Lightning, Resistance, Minion — 40% Increased }\nMinions have +16(14-16)% to all Elemental Resistances\n",
        "{ Suffix Modifier \"of Devastation\" (Tier: 1) — Damage, Minion, Critical — 40% Increased }\nMinions have 25(21-25)% increased Critical Damage Bonus\n",
        "{ Prefix Modifier \"Veiled\" }\nDesecrated Prefix\n--------\nFractured Item\n",
    );
    let p_br = parse_poe2_item(breach_ring, &pdb).unwrap();
    let (st_br, meta_br) = state_from_parsed(&p_br);
    let (pools_br, _) = pdb.build_mod_pools(&p_br.slot_key, meta_br.ilvl);
    let rep_br = compute_legal_moves(&p_br, &st_br, &meta_br, &pr, &pools_br);
    let stop_mv = rep_br
        .legal_moves
        .iter()
        .find(|m| m.kind == "STOP")
        .expect("STOP move present");
    assert!(
        stop_mv.name.contains("STOP & CATALYSE") && stop_mv.name.contains("20x Necrotic Catalyst"),
        "Breach Ring Q40% must recommend 20x Necrotic Catalyst, got: {}",
        stop_mv.name
    );
    let expected_c = 20.0 * pr.price_chaos("Necrotic Catalyst").unwrap();
    let expected_d = (expected_c / pr.effective_cpd() * 10_000.0).round() / 10_000.0;
    assert!(
        stop_mv.step_cost_d > 0.0 && (stop_mv.step_cost_d - expected_d).abs() < 1e-4,
        "STOP & CATALYSE step_cost_d must equal 20x Necrotic Catalyst ({expected_d:.4}d), got {:.4}d ({:.1}c)",
        stop_mv.step_cost_d,
        stop_mv.step_cost_c
    );
    assert!(
        (stop_mv.step_cost_c - expected_c).abs() < 0.2,
        "STOP & CATALYSE step_cost_c must equal {expected_c:.1}c, got {:.1}c",
        stop_mv.step_cost_c
    );
}

#[test]
fn mark_of_the_abyssal_lord_is_crafted_and_excluded_from_fracturing_orb_gate() {
    use crate::parser::{is_mark_of_the_abyssal_lord, parse_poe2_item, state_from_parsed};
    use crate::solver::compute_legal_moves;
    use crate::state::{FLG_ABYSSAL_MARK, FLG_CRAFTED, ModToken, is_mod_flags_fracturable, mod_flags, pack_mod};

    // 1. Bit-33 packing round-trip preserves all bits 0..=32 and flags cleanly.
    let tok_plain = pack_mod(0, 7, 1, 50, 123, FLG_CRAFTED);
    assert_eq!(mod_flags(tok_plain), FLG_CRAFTED);
    assert!(is_mod_flags_fracturable(mod_flags(tok_plain)));
    let tok_mark = pack_mod(1, 17, 1, 1, 0, FLG_CRAFTED | FLG_ABYSSAL_MARK);
    assert_eq!(mod_flags(tok_mark), FLG_CRAFTED | FLG_ABYSSAL_MARK);
    assert!(!is_mod_flags_fracturable(mod_flags(tok_mark)));
    let unpacked = ModToken::unpack(tok_mark);
    assert!(unpacked.is_crafted());
    assert!(unpacked.is_abyssal_mark());
    assert_eq!(unpacked.pack(), tok_mark);

    let pdb = Poe2Db::empty();
    let pr = SolverPrices::test_fixture();

    // 2. 3 ordinary explicit mods + 1 `Mark of the Abyssal Lord` = ONLY 3 fracturable mods ->
    //    `Fracturing Orb` MUST be illegal!
    let item_3_plus_mark = concat!(
        "Item Class: Gloves\nRarity: Rare\nTest Grips\nSirenscale Gloves\n--------\n",
        "Energy Shield: 95\n--------\nItem Level: 82\n--------\n",
        "{ Prefix Modifier \"Resplendent\" (Tier: 1) }\n+55 to maximum Energy Shield\n",
        "{ Prefix Modifier \"Lapis\" (Tier: 5) }\n+25 to maximum Mana\n",
        "{ Suffix Modifier \"of the Magma\" (Tier: 2) }\n+38% to Fire Resistance\n",
        "{ Crafted Suffix Modifier \"Abyssal\" (Tier: 1) }\nMark of the Abyssal Lord\n",
    );
    let p3 = parse_poe2_item(item_3_plus_mark, &pdb).expect("parse 3+mark");
    assert!(p3.mods.iter().any(|m| is_mark_of_the_abyssal_lord(&m.text) && m.crafted));
    let (st3, meta3) = state_from_parsed(&p3);
    assert!(
        (0..usize::from(st3.len)).any(|i| (mod_flags(st3.mods[i]) & FLG_ABYSSAL_MARK) != 0),
        "Mark of the Abyssal Lord must set FLG_ABYSSAL_MARK on CraftState token"
    );
    let mut acts3 = Vec::new();
    generate_legal_actions(&st3, &meta3, &pr, None, &mut acts3);
    assert!(
        !acts3.iter().any(|a| a.kind == ACT_FRACTURE),
        "3 ordinary + 1 Mark of the Abyssal Lord must NOT allow Fracturing Orb"
    );
    let rep3 = compute_legal_moves(&p3, &st3, &meta3, &pr, &ModPools::default());
    assert!(
        rep3.illegal_reasons.iter().any(|r| r.category == "Fracturing Orb"),
        "LegalMovesReport must explain Fracturing Orb blocked on 3 fracturable + 1 Mark: {:?}",
        rep3.illegal_reasons
    );

    // 3. 4 ordinary explicit mods + 1 `Mark of the Abyssal Lord` = 4 fracturable mods ->
    //    `Fracturing Orb` IS legal (1/4 = 25% odds instead of 1/5 = 20%)!
    let item_4_plus_mark = concat!(
        "Item Class: Gloves\nRarity: Rare\nTest Grips\nSirenscale Gloves\n--------\n",
        "Energy Shield: 95\n--------\nItem Level: 82\n--------\n",
        "{ Prefix Modifier \"Resplendent\" (Tier: 1) }\n+55 to maximum Energy Shield\n",
        "{ Prefix Modifier \"Lapis\" (Tier: 5) }\n+25 to maximum Mana\n",
        "{ Suffix Modifier \"of the Magma\" (Tier: 2) }\n+38% to Fire Resistance\n",
        "{ Suffix Modifier \"of the Polar\" (Tier: 2) }\n+38% to Cold Resistance\n",
        "{ Crafted Suffix Modifier \"Abyssal\" (Tier: 1) }\nMark of the Abyssal Lord\n",
    );
    let p4 = parse_poe2_item(item_4_plus_mark, &pdb).expect("parse 4+mark");
    let (st4, meta4) = state_from_parsed(&p4);
    let mut acts4 = Vec::new();
    generate_legal_actions(&st4, &meta4, &pr, None, &mut acts4);
    assert!(
        acts4.iter().any(|a| a.kind == ACT_FRACTURE),
        "4 ordinary + 1 Mark of the Abyssal Lord MUST allow Fracturing Orb (4 >= 4)"
    );
}

#[test]
fn k17_magic_item_forgemark_and_unveil_fm_parity() {
    use crate::parser::{parse_poe2_item, state_from_parsed};
    use crate::solver::compute_legal_moves;
    use crate::state::{FLG_FM_VEILED, FLG_FRAC, RARITY_MAGIC, SLOT_HELMET, SLOT_RING, SLOT_SCEPTRE};

    let pdb = Poe2Db::empty();
    let pr = SolverPrices::test_fixture();

    // 1. Unfractured 2-mod Magic i82 Helmet -> Greater (Incurable Hide) + Perfect (Undying Hide),
    //    NO Base Forgemark (i82 > 64), NO Bloodvial (Rare-only).
    let magic_helm_2 = concat!(
        "Item Class: Helmets\nRarity: Magic\nResplendent Ancestral Tiara of the Lightning\n--------\n",
        "Energy Shield: 165\n--------\nItem Level: 82\n--------\n",
        "{ Prefix Modifier \"Resplendent\" (Tier: 1) }\n+55 to maximum Energy Shield\n",
        "{ Suffix Modifier \"of the Lightning\" (Tier: 2) }\n+39% to Lightning Resistance\n",
    );
    let p_h = parse_poe2_item(magic_helm_2, &pdb).expect("parse magic helm");
    let (st_h, meta_h) = state_from_parsed(&p_h);
    assert!(st_h.is_magic());
    let mut acts_h = Vec::new();
    generate_legal_actions(&st_h, &meta_h, &pr, None, &mut acts_h);
    assert!(
        acts_h.iter().any(|a| a.kind == ACT_HIDE_35) && acts_h.iter().any(|a| a.kind == ACT_HIDE_S_35),
        "Unfractured 2-mod Magic i82 Helmet must emit Greater Forgemark on both P and S: {acts_h:?}"
    );
    assert!(
        acts_h.iter().any(|a| a.kind == ACT_HIDE_50) && acts_h.iter().any(|a| a.kind == ACT_HIDE_S_50),
        "Unfractured 2-mod Magic i82 Helmet must emit Perfect Forgemark on both P and S"
    );
    assert!(
        !acts_h.iter().any(|a| matches!(a.kind, ACT_HIDE_1 | ACT_HIDE_S_1 | ACT_ELDRA | ACT_HIDE_2X_P | ACT_HIDE_2X_S)),
        "Magic i82 Helmet must NOT emit Base Forgemark (i>64), 2x Forgemark, or Bloodvial"
    );

    // 2. Unfractured 1-mod Magic i55 Ring -> Base (Vermilion Gold) + Greater (Auric Gold) + Perfect (Eternal Gold)
    let mut st_ring = CraftState::empty().with_added(pack_mod(1, FAM_GOOD_RES, 2, 50, 38, 0));
    st_ring.rarity = RARITY_MAGIC;
    let meta_ring = ItemMeta { slot_id: SLOT_RING, ilvl: 55, ..Default::default() };
    let mut acts_r = Vec::new();
    generate_legal_actions(&st_ring, &meta_ring, &pr, None, &mut acts_r);
    assert!(
        acts_r.iter().any(|a| a.kind == ACT_HIDE_S_1)
            && acts_r.iter().any(|a| a.kind == ACT_HIDE_S_35)
            && acts_r.iter().any(|a| a.kind == ACT_HIDE_S_50),
        "Unfractured 1-mod Magic i55 Ring must emit Base, Greater, and Perfect Forgemarks: {acts_r:?}"
    );

    // 3. Unfractured 1-mod Magic i82 Sceptre -> Sanguine Iron + Sovereign Iron
    let mut st_scep = CraftState::empty().with_added(pack_mod(0, FAM_DEAD_P, 5, 40, 20, 0));
    st_scep.rarity = RARITY_MAGIC;
    let meta_scep = ItemMeta { slot_id: SLOT_SCEPTRE, ilvl: 82, ..Default::default() };
    let mut acts_s = Vec::new();
    generate_legal_actions(&st_scep, &meta_scep, &pr, None, &mut acts_s);
    assert!(
        acts_s.iter().any(|a| a.kind == ACT_HIDE_35) && acts_s.iter().any(|a| a.kind == ACT_HIDE_50),
        "Unfractured 1-mod Magic i82 Sceptre must emit Greater + Perfect Forgemark: {acts_s:?}"
    );

    // 4. Magic item with unrevealed Forgemark (`FLG_FM_VEILED`) MUST emit `ACT_UNVEIL_FM`!
    let mut st_veiled = CraftState::empty()
        .with_added(pack_mod(0, FAM_HIDE35_VEIL, 1, 35, 0, FLG_FM_VEILED));
    st_veiled.rarity = RARITY_MAGIC;
    let meta_h82 = ItemMeta { slot_id: SLOT_HELMET, ilvl: 82, ..Default::default() };
    let mut acts_v = Vec::new();
    generate_legal_actions(&st_veiled, &meta_h82, &pr, None, &mut acts_v);
    assert!(
        acts_v.iter().any(|a| a.kind == ACT_UNVEIL_FM),
        "Magic item with unrevealed Forgemark MUST emit ACT_UNVEIL_FM: {acts_v:?}"
    );
    assert!(
        !acts_v.iter().any(|a| matches!(a.kind, ACT_HIDE_1 | ACT_HIDE_35 | ACT_HIDE_50 | ACT_HIDE_S_1 | ACT_HIDE_S_35 | ACT_HIDE_S_50)),
        "Magic item with pending Forgemark veil must not stack a 2nd Forgemark"
    );

    // 5. Fractured Magic Helmet MUST emit ZERO Forgemarks and explain Fractured gate in illegal_reasons.
    let mut st_frac = CraftState::empty()
        .with_added(pack_mod(0, FAM_DEAD_P, 4, 40, 20, FLG_FRAC))
        .with_added(pack_mod(1, FAM_GOOD_RES, 2, 50, 38, 0));
    st_frac.rarity = RARITY_MAGIC;
    let meta_frac = ItemMeta { slot_id: SLOT_HELMET, ilvl: 82, fractured_item: true, ..Default::default() };
    let mut acts_f = Vec::new();
    generate_legal_actions(&st_frac, &meta_frac, &pr, None, &mut acts_f);
    assert!(
        !acts_f.iter().any(|a| matches!(a.kind, ACT_HIDE_1 | ACT_HIDE_35 | ACT_HIDE_50 | ACT_HIDE_S_1 | ACT_HIDE_S_35 | ACT_HIDE_S_50)),
        "Fractured Magic item must NEVER emit Forgemarks"
    );
    let rep_f = compute_legal_moves(&p_h, &st_frac, &meta_frac, &pr, &ModPools::default());
    assert!(
        rep_f.illegal_reasons.iter().any(|r| r.category == "Forgemarks"),
        "Fractured Magic item must explain Forgemarks blocked: {:?}",
        rep_f.illegal_reasons
    );
}

#[test]
fn k43_fracturing_orb_excludes_unrevealed_forgemark_and_bloodmark_mods() {
    use crate::parser::{parse_poe2_item, state_from_parsed};
    use crate::solver::compute_legal_moves;

    let pdb = Poe2Db::empty();
    let pr = SolverPrices::test_fixture();

    let header = concat!(
        "Item Class: Gloves\nRarity: Rare\nTest Grips\nSirenscale Gloves\n--------\n",
        "Energy Shield: 95\n--------\nItem Level: 82\n--------\n",
    );

    // 1. 4-mod Rare + 1 unrevealed Forgemark = 3 fracturable (< 4) -> BLOCKED!
    let item_4mod_1hide = format!(
        "{header}\
{{ Prefix Modifier \"Resplendent\" (Tier: 1) }}\n+55 to maximum Energy Shield\n\
{{ Prefix Modifier \"Lapis\" (Tier: 5) }}\n+25 to maximum Mana\n\
{{ Suffix Modifier \"of the Magma\" (Tier: 2) }}\n+38% to Fire Resistance\n\
{{ Suffix Modifier }}\nGreater Forgemark — Unscalable Value\n"
    );
    let p_4_1 = parse_poe2_item(&item_4mod_1hide, &pdb).expect("parse 4+1");
    let (st_4_1, meta_4_1) = state_from_parsed(&p_4_1);
    let mut acts_4_1 = Vec::new();
    generate_legal_actions(&st_4_1, &meta_4_1, &pr, None, &mut acts_4_1);
    assert!(
        !acts_4_1.iter().any(|a| a.kind == ACT_FRACTURE),
        "4-mod Rare + 1 unrevealed Forgemark (3 fracturable < 4) must BLOCK Fracturing Orb"
    );
    let rep_4_1 = compute_legal_moves(&p_4_1, &st_4_1, &meta_4_1, &pr, &ModPools::default());
    assert!(
        rep_4_1.illegal_reasons.iter().any(|r| r.category == "Fracturing Orb"),
        "LegalMovesReport must explain Fracturing Orb blocked on 3 fracturable + 1 Forgemark: {:?}",
        rep_4_1.illegal_reasons
    );

    // 2. 5-mod Rare + 1 unrevealed Forgemark = 4 fracturable (>= 4) -> LEGAL (1/4)!
    let item_5mod_1hide = format!(
        "{header}\
{{ Prefix Modifier \"Resplendent\" (Tier: 1) }}\n+55 to maximum Energy Shield\n\
{{ Prefix Modifier \"Lapis\" (Tier: 5) }}\n+25 to maximum Mana\n\
{{ Suffix Modifier \"of the Magma\" (Tier: 2) }}\n+38% to Fire Resistance\n\
{{ Suffix Modifier \"of the Polar\" (Tier: 2) }}\n+38% to Cold Resistance\n\
{{ Suffix Modifier }}\nGreater Forgemark — Unscalable Value\n"
    );
    let p_5_1 = parse_poe2_item(&item_5mod_1hide, &pdb).expect("parse 5+1");
    let (st_5_1, meta_5_1) = state_from_parsed(&p_5_1);
    let mut acts_5_1 = Vec::new();
    generate_legal_actions(&st_5_1, &meta_5_1, &pr, None, &mut acts_5_1);
    let frac_5_1 = acts_5_1
        .iter()
        .find(|a| a.kind == ACT_FRACTURE)
        .expect("5-mod Rare + 1 unrevealed Forgemark (4 fracturable >= 4) MUST allow Fracturing Orb");
    let desc_5_1 = describe_orb_move(&st_5_1, frac_5_1, &meta_5_1, &pr, None);
    assert!(
        desc_5_1.outcome_summary.contains("1/4"),
        "5-mod + 1 unrevealed Forgemark must report 1/4 odds (excluding Forgemark): {}",
        desc_5_1.outcome_summary
    );

    // 3. 5-mod Rare + 2 unrevealed Forgemarks = 3 fracturable (< 4) -> BLOCKED!
    let item_5mod_2hide = format!(
        "{header}\
{{ Prefix Modifier \"Resplendent\" (Tier: 1) }}\n+55 to maximum Energy Shield\n\
{{ Prefix Modifier \"Lapis\" (Tier: 5) }}\n+25 to maximum Mana\n\
{{ Suffix Modifier \"of the Magma\" (Tier: 2) }}\n+38% to Fire Resistance\n\
{{ Suffix Modifier }}\nGreater Forgemark — Unscalable Value\n\
{{ Suffix Modifier }}\nBloodmarked by Eldra\n"
    );
    let p_5_2 = parse_poe2_item(&item_5mod_2hide, &pdb).expect("parse 5+2");
    let (st_5_2, meta_5_2) = state_from_parsed(&p_5_2);
    let mut acts_5_2 = Vec::new();
    generate_legal_actions(&st_5_2, &meta_5_2, &pr, None, &mut acts_5_2);
    assert!(
        !acts_5_2.iter().any(|a| a.kind == ACT_FRACTURE),
        "5-mod Rare + 2 unrevealed Forgemarks (3 fracturable < 4) must BLOCK Fracturing Orb"
    );

    // 4. 6-mod Rare + 2 unrevealed Forgemarks = 4 fracturable (>= 4) -> LEGAL (1/4)!
    let item_6mod_2hide = format!(
        "{header}\
{{ Prefix Modifier \"Resplendent\" (Tier: 1) }}\n+55 to maximum Energy Shield\n\
{{ Prefix Modifier \"Lapis\" (Tier: 5) }}\n+25 to maximum Mana\n\
{{ Prefix Modifier \"Unfaltering\" (Tier: 1) }}\n95% increased Energy Shield\n\
{{ Suffix Modifier \"of the Magma\" (Tier: 2) }}\n+38% to Fire Resistance\n\
{{ Suffix Modifier }}\nGreater Forgemark — Unscalable Value\n\
{{ Suffix Modifier }}\nBloodmarked by Eldra\n"
    );
    let p_6_2 = parse_poe2_item(&item_6mod_2hide, &pdb).expect("parse 6+2");
    let (st_6_2, meta_6_2) = state_from_parsed(&p_6_2);
    let mut acts_6_2 = Vec::new();
    generate_legal_actions(&st_6_2, &meta_6_2, &pr, None, &mut acts_6_2);
    let frac_6_2 = acts_6_2
        .iter()
        .find(|a| a.kind == ACT_FRACTURE)
        .expect("6-mod Rare + 2 unrevealed Forgemarks (4 fracturable >= 4) MUST allow Fracturing Orb");
    let desc_6_2 = describe_orb_move(&st_6_2, frac_6_2, &meta_6_2, &pr, None);
    assert!(
        desc_6_2.outcome_summary.contains("1/4"),
        "6-mod + 2 unrevealed Forgemarks must report 1/4 odds (excluding both Forgemarks): {}",
        desc_6_2.outcome_summary
    );
}


