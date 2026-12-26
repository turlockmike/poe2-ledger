//! Comprehensive unit and regression tests for `poe2-craft-solver` mechanics, Expectimax, and MDP.

use super::*;
use super::expectimax::{
    chaos_spam_bellman_ev, eval_feature_hash, eval_feature_hash_and_vec,
    sort_ranked_lines_with_tie_break,
};
use crate::gbdt::MAX_SLOT_FEATURES;
use crate::state::*;

#[test]
fn test_feature_hash_no_multiplicative_collision() {
    let meta = ItemMeta {
        slot_id: SLOT_AMULET,
        ilvl: 82,
        quality: 20,
        ..ItemMeta::default()
    };
    let s_attr35 = CraftState::from_slice(&[pack_mod(1, FAM_GOOD_INT, 1, 60, 35, 0)]);
    let s_res42 = CraftState::from_slice(&[pack_mod(1, FAM_DESEC_RES_T1, 1, 65, 42, FLG_DESEC)]);
    assert_ne!(
        eval_feature_hash(&s_attr35, &meta),
        eval_feature_hash(&s_res42, &meta)
    );
}

#[test]
fn test_p0_1_rarity_normal_unique_mirrored_unidentified() {
    let pdb = crate::poe2db::Poe2Db::empty();
    let pr = SolverPrices::test_fixture();
    let mut acts = Vec::new();

    let normal_txt = "Item Class: Boots\nRarity: Normal\nSuperior Sekhema Sandals\n--------\nEnergy Shield: 83\nItem Level: 82\n";
    let parsed_n = crate::parser::parse_poe2_item(normal_txt, &pdb).unwrap();
    assert_eq!(parsed_n.base_type, "Sekhema Sandals");
    let (st_n, meta_n) = crate::parser::state_from_parsed(&parsed_n);
    assert!(st_n.is_normal());
    assert!(!st_n.is_magic());
    assert!(!meta_n.corrupted);
    legal_actions(&st_n, &meta_n, &pr, &mut acts);
    let kinds: Vec<u8> = acts.iter().map(|a| a.kind).collect();
    assert_eq!(kinds, vec![ACT_STOP, ACT_TRANSMUTE, ACT_TRANSMUTE, ACT_ALCHEMY]);

    for bad_txt in [
        "Item Class: Boots\nRarity: Unique\nWanderlust\nWrapped Sandals\n--------\nItem Level: 82\n",
        "Item Class: Boots\nRarity: Rare\nDoom Stride\nSekhema Sandals\n--------\nItem Level: 82\n--------\nMirrored\n",
        "Item Class: Boots\nRarity: Rare\nSekhema Sandals\n--------\nItem Level: 82\n--------\nUnidentified\n",
    ] {
        let p = crate::parser::parse_poe2_item(bad_txt, &pdb).unwrap();
        let (st, meta) = crate::parser::state_from_parsed(&p);
        assert!(meta.corrupted, "must be uncraftable: {bad_txt}");
        legal_actions(&st, &meta, &pr, &mut acts);
        assert_eq!(acts.len(), 1);
        assert_eq!(acts[0].kind, ACT_STOP);
    }
}

#[test]
fn test_p0_2_family_retention_p70() {
    let json = r#"{
      "Boots (INT)": {
        "prefix": [
          {
            "family": "BaseLocalDefences",
            "tiers": [
              {"ilvl": 60, "weight": 1000, "weight_known": true, "str": "+(48—60) to maximum Energy Shield", "name": "Resplendent"},
              {"ilvl": 40, "weight": 1000, "weight_known": true, "str": "+(20—30) to maximum Energy Shield", "name": "Shining"}
            ]
          },
          {
            "family": "MovementVelocity",
            "tiers": [
              {"ilvl": 82, "weight": 1000, "weight_known": true, "str": "35% increased Movement Speed", "name": "Hellion's"},
              {"ilvl": 44, "weight": 1000, "weight_known": true, "str": "25% increased Movement Speed", "name": "Sprinter's"}
            ]
          }
        ],
        "suffix": []
      }
    }"#;
    let pdb = crate::poe2db::Poe2Db::load_from_str(json).unwrap();
    let (pools, _) = pdb.build_mod_pools("Boots (INT)", 82);
    // Family retention: BaseLocalDefences max tier is i60 (< 70), MUST stay in p70!
    let mut out = Vec::new();
    pools.prefix_outcomes(70, 0, false, &mut out);
    assert!(
        out.iter().any(|&(_, m)| mod_fam(m) == FAM_FLAT_ES),
        "p70 must retain BaseLocalDefences family via PoE2 Family-Retention Rule!"
    );
    assert!(out.iter().any(|&(_, m)| mod_fam(m) == FAM_MS && mod_val(m) == 35));
}

#[test]
fn test_p0_3_greater_essence_rules_and_talisman() {
    assert_eq!(slot_key_to_short("Talisman"), "quarterstaff");
    assert!(is_attack_weapon_slot(slot_key_to_id("Talisman")));

    let pr = SolverPrices::test_fixture();
    let mut acts = Vec::new();
    let mut pbuf = Vec::new();
    let mut pbuf2 = Vec::new();
    let mut trans = Vec::new();

    // Magic Ring with 1 prefix -> Opulence legal, DOES stamp FLG_CRAFTED (verified live PoE2 1.0:
    // Greater Essence upgrades Magic -> Rare with a `{ Crafted ... }` modifier, consuming the 1/1 cap!),
    // val=17, ilvl=40, so Rare Perfect/Corrupted Essences are blocked until the crafted mod is removed!
    let ring_magic = CraftState::from_slice(&[pack_mod(0, FAM_GOOD_LIFE, 1, 60, 80, 0)])
        .with_rarity(RARITY_MAGIC);
    let ring_meta = ItemMeta {
        slot_id: SLOT_RING,
        ilvl: 82,
        ..ItemMeta::default()
    };
    let ring_pools = ModPools {
        caps: SlotCapabilities::fallback(SLOT_RING, Some("Ring")),
        ..ModPools::default()
    };
    legal_actions_with_pools(&ring_magic, &ring_meta, &pr, Some(&ring_pools), &mut acts);
    let ge_act = acts.iter().find(|a| a.kind == ACT_G_ESSENCE).copied().expect("Opulence legal on Magic Ring");
    transitions(&ring_magic, &ge_act, &ring_meta, &ring_pools, &mut pbuf, &mut pbuf2, &mut trans);
    assert_eq!(trans.len(), 1);
    let ns = trans[0].1;
    assert!(ns.is_rare());
    let added = (0..(ns.len as usize))
        .map(|i| ns.mods[i])
        .find(|&m| mod_fam(m) == FAM_GOOD_RARITY)
        .expect("Opulence added rarity");
    assert_ne!(
        mod_flags(added) & FLG_CRAFTED,
        0,
        "Greater Essence (Magic->Rare) MUST stamp FLG_CRAFTED (verified live PoE2 1.0)"
    );
    assert_eq!(mod_val(added), 17);
    assert_eq!(mod_ilvl(added), 40);
    // Crafted count is 1/1, so Rare Perfect/Corrupted Essences are blocked afterward!
    let crafted_cnt = (0..(ns.len as usize))
        .filter(|&i| (mod_flags(ns.mods[i]) & FLG_CRAFTED) != 0)
        .count();
    assert_eq!(crafted_cnt, 1);
    legal_actions_with_pools(&ns, &ring_meta, &pr, Some(&ring_pools), &mut acts);
    assert!(
        !acts.iter().any(|a| a.kind == ACT_ESSENCE_RARE),
        "Rare item after Greater Essence has 1/1 Crafted cap -> Perfect/Corrupted Essences must be BLOCKED"
    );

    // Already has Rarity -> Opulence blocked!
    let ring_has_rar = CraftState::from_slice(&[pack_mod(1, FAM_GOOD_RARITY, 2, 40, 17, 0)])
        .with_rarity(RARITY_MAGIC);
    legal_actions_with_pools(&ring_has_rar, &ring_meta, &pr, Some(&ring_pools), &mut acts);
    assert!(!acts.iter().any(|a| a.kind == ACT_G_ESSENCE));

    // Body Armour / Belt / Sceptre / Claw -> NO ACT_G_ESSENCE!
    for (sk, sid) in [
        ("Body Armour (INT)", SLOT_BODY),
        ("Belt", SLOT_BELT),
        ("Sceptre", SLOT_SCEPTRE),
        ("Claw", SLOT_SWORD),
        ("Quiver", SLOT_QUIVER),
    ] {
        let st = CraftState::from_slice(&[pack_mod(0, FAM_GOOD_LIFE, 1, 60, 80, 0)])
            .with_rarity(RARITY_MAGIC);
        let meta = ItemMeta { slot_id: sid, ilvl: 82, ..ItemMeta::default() };
        let pools = ModPools {
            caps: SlotCapabilities::fallback(sid, Some(sk)),
            ..ModPools::default()
        };
        legal_actions_with_pools(&st, &meta, &pr, Some(&pools), &mut acts);
        assert!(!acts.iter().any(|a| a.kind == ACT_G_ESSENCE), "{sk} must NOT allow G_ESSENCE");
    }
}

#[test]
fn test_p0_5_p0_6_p0_7_p0_8_p0_9_p0_10_core_mechanics() {
    let pr = SolverPrices::test_fixture();
    let mut acts = Vec::new();
    let mut pbuf = Vec::new();
    let mut pbuf2 = Vec::new();
    let mut trans = Vec::new();

    // P0-5: Quiver uses Jawbone; 4-mod Rare (1P+3S) allows Dextral Necromancy + Jawbone (replaces 1 Suffix)
    //       and [NO Omen] Preserved Jawbone (adds Desecrated Prefix into open P while S=3/3 full)
    let q_st = CraftState::from_slice(&[
        pack_mod(0, FAM_FLAT_ATK, 1, 60, 20, 0),
        pack_mod(1, FAM_DEAD_S, 4, 40, 0, 0),
        pack_mod(1, FAM_GOOD_RES, 3, 50, 30, 0),
        pack_mod(1, FAM_GOOD_INT, 2, 50, 25, 0),
    ]);
    let q_meta = ItemMeta { slot_id: SLOT_QUIVER, ilvl: 82, ..ItemMeta::default() };
    let q_pools = ModPools {
        caps: SlotCapabilities::fallback(SLOT_QUIVER, Some("Quiver")),
        ..ModPools::default()
    };
    legal_actions_with_pools(&q_st, &q_meta, &pr, Some(&q_pools), &mut acts);
    let rib_s = acts
        .iter()
        .find(|a| a.kind == ACT_RIB_S)
        .expect("3/3 S full allows Dextral Necromancy + Jawbone even with open P");
    assert!(action_label(&q_st, rib_s, &q_meta, &pr).contains("Dextral Necromancy"));
    let rib_p = acts.iter().find(|a| a.kind == ACT_RIB_P).expect("open P allows RIB_P");
    assert!(action_label(&q_st, rib_p, &q_meta, &pr).contains("Preserved Jawbone"));

    // P0-6: Belt cannot Catalyse; Ring can
    let belt_st = CraftState::from_slice(&[pack_mod(0, FAM_GOOD_LIFE, 1, 60, 90, 0)]);
    let belt_meta = ItemMeta { slot_id: SLOT_BELT, ilvl: 74, ..ItemMeta::default() };
    legal_actions(&belt_st, &belt_meta, &pr, &mut acts);
    assert!(!acts.iter().any(|a| a.kind == ACT_CATALYSE_P || a.kind == ACT_CATALYSE_S));

    // P0-7: Belt Sevira blocked at ilvl 64, legal at ilvl 65+ (mod ilvl is 65; 75 is currency drop level);
    // ACT_HIDE_S_35 always legal with dead suffix
    let belt_dead_s = CraftState::from_slice(&[
        pack_mod(0, FAM_GOOD_LIFE, 1, 60, 90, 0),
        pack_mod(1, FAM_DEAD_S, 4, 40, 0, 0),
    ]);
    let belt_meta64 = ItemMeta { slot_id: SLOT_BELT, ilvl: 64, ..ItemMeta::default() };
    legal_actions(&belt_dead_s, &belt_meta64, &pr, &mut acts);
    assert!(!acts.iter().any(|a| a.kind == ACT_ELDRA), "Sevira blocked at ilvl 64");
    assert!(acts.iter().any(|a| a.kind == ACT_HIDE_S_35), "HIDE_S_35 always allowed when dead_s exists");
    let belt_meta65 = ItemMeta { slot_id: SLOT_BELT, ilvl: 65, ..ItemMeta::default() };
    legal_actions(&belt_dead_s, &belt_meta65, &pr, &mut acts);
    assert!(acts.iter().any(|a| a.kind == ACT_ELDRA), "Sevira legal at ilvl 65");
    let belt_meta70 = ItemMeta { slot_id: SLOT_BELT, ilvl: 70, ..ItemMeta::default() };
    legal_actions(&belt_dead_s, &belt_meta70, &pr, &mut acts);
    assert!(acts.iter().any(|a| a.kind == ACT_ELDRA), "Sevira legal at ilvl 70");

    // PoE2 1.0 Invariant: unrevealed FLG_FM_VEILED is NOT fractured yet, so ACT_ANNUL & ACT_ESSENCE_RARE (Horror)
    // CAN remove/overwrite it; once unveiled (FLG_FRAC), it IS strictly immune!
    let fm_only_s = CraftState::from_slice(&[
        pack_mod(0, FAM_MS, 1, 82, 35, 0),
        pack_mod(1, FAM_ELDRA_VEIL, 0, 65, 0, FLG_FM_VEILED),
    ]);
    let boot_meta = ItemMeta { slot_id: SLOT_BOOTS, ilvl: 82, sockets: 2, base_es: 83, ..ItemMeta::default() };
    let boot_pools = ModPools { caps: SlotCapabilities::fallback(SLOT_BOOTS, Some("Boots (INT)")), ..ModPools::default() };
    legal_actions_with_pools(&fm_only_s, &boot_meta, &pr, Some(&boot_pools), &mut acts);
    assert!(
        acts.iter().any(|a| a.kind == ACT_ESSENCE_RARE
            && action_label_with_pools(&fm_only_s, a, &boot_meta, &pr, Some(&boot_pools))
                .contains("Essence of Horror")),
        "Horror CAN overwrite unrevealed FLG_FM_VEILED (not fractured yet!)"
    );
    let annul_act = Action { kind: ACT_ANNUL, grade_perfect: false, target_idx: -1, cost_d: 0.25 };
    transitions(&fm_only_s, &annul_act, &boot_meta, &boot_pools, &mut pbuf, &mut pbuf2, &mut trans);
    assert_eq!(trans.len(), 2, "Annul on 1 normal + 1 unrevealed Bloodmark must have 2 equal outcomes (50% deletes Bloodmark!)");

    let frac_only_s = CraftState::from_slice(&[
        pack_mod(0, FAM_MS, 1, 82, 35, 0),
        pack_mod(1, FAM_ELDRA_S, 1, 65, 0, FLG_FRAC),
    ]);
    legal_actions_with_pools(&frac_only_s, &boot_meta, &pr, Some(&boot_pools), &mut acts);
    assert!(
        !acts.iter().any(|a| a.kind == ACT_ESSENCE_RARE
            && action_label_with_pools(&frac_only_s, a, &boot_meta, &pr, Some(&boot_pools))
                .contains("Essence of Horror")),
        "Horror must NOT replace unveiled FLG_FRAC!"
    );
    transitions(&frac_only_s, &annul_act, &boot_meta, &boot_pools, &mut pbuf, &mut pbuf2, &mut trans);
    assert_eq!(trans.len(), 1, "Annul must NOT delete unveiled FLG_FRAC (only 1 non-fractured mod removable)");

    let wand_st = CraftState::from_slice(&[pack_mod(0, FAM_DEAD_P, 4, 40, 0, 0)]);
    let wand_meta = ItemMeta { slot_id: SLOT_WAND, ilvl: 82, ..ItemMeta::default() };
    let wand_pools = ModPools { caps: SlotCapabilities::fallback(SLOT_WAND, Some("Wand")), ..ModPools::default() };
    let sorc_idx = wand_pools
        .caps
        .essences
        .iter()
        .position(|e| e.name == "Perfect Essence of Sorcery")
        .expect("Wand has Perfect Essence of Sorcery") as i8;
    let sorc = Action { kind: ACT_ESSENCE_RARE, grade_perfect: false, target_idx: sorc_idx, cost_d: 0.1 };
    transitions(&wand_st, &sorc, &wand_meta, &wand_pools, &mut pbuf, &mut pbuf2, &mut trans);
    assert_eq!(mod_val(trans[0].1.mods[0]), 2);
    assert_eq!(mod_ilvl(trans[0].1.mods[0]), 72);

    // P0-9 / P0-3: Phantom Chaos Loop shortcut is eliminated everywhere; honest 1c Chaos Orb is emitted instead
    let g_meta = ItemMeta { slot_id: SLOT_GLOVES, ilvl: 82, sockets: 2, base_es: 57, ..ItemMeta::default() };
    let one_mod = CraftState::from_slice(&[pack_mod(0, FAM_DEAD_P, 4, 40, 0, 0)]);
    legal_actions(&one_mod, &g_meta, &pr, &mut acts);
    assert!(!acts.iter().any(|a| a.kind == ACT_CHAOS_LOOP), "Chaos Loop must NOT appear on Gloves");
    let b81 = ItemMeta { slot_id: SLOT_BOOTS, ilvl: 81, sockets: 2, base_es: 83, ..ItemMeta::default() };
    legal_actions(&one_mod, &b81, &pr, &mut acts);
    assert!(!acts.iter().any(|a| a.kind == ACT_CHAOS_LOOP), "Chaos Loop must NOT appear on ilvl 81 Boots");
    legal_actions(&one_mod, &boot_meta, &pr, &mut acts);
    assert!(!acts.iter().any(|a| a.kind == ACT_CHAOS_LOOP), "Phantom ACT_CHAOS_LOOP must be eliminated on Boots");
    assert!(acts.iter().any(|a| a.kind == ACT_CHAOS_1C), "Honest ACT_CHAOS_1C must be emitted on 1-mod Rare Boots");

    // P0-10: Fracturing Orb legal on Armour (>=4 mods), Upgrade FM rejects T1 skill mod
    let four_mod_boot = CraftState::from_slice(&[
        pack_mod(0, FAM_MS, 1, 82, 35, 0),
        pack_mod(0, FAM_FLAT_ES, 1, 60, 54, 0),
        pack_mod(1, FAM_GOOD_RES_T1, 1, 60, 40, 0),
        pack_mod(1, FAM_DEAD_S, 4, 30, 0, 0),
    ]);
    legal_actions(&four_mod_boot, &boot_meta, &pr, &mut acts);
    assert!(acts.iter().any(|a| a.kind == ACT_FRACTURE), "Fracturing Orb must be legal on 4-mod Armour!");

    let t1_skill = CraftState::from_slice(&[pack_mod(0, FAM_SPELL_LVL, 1, 30, 3, 0)]);
    let low_wand = ItemMeta { slot_id: SLOT_WAND, ilvl: 35, ..ItemMeta::default() };
    legal_actions(&t1_skill, &low_wand, &pr, &mut acts);
    assert!(!acts.iter().any(|a| a.kind == ACT_UPGRADE_FM), "Upgrade FM must NOT upgrade already-T1 skill!");
    let t2_skill = CraftState::from_slice(&[pack_mod(0, FAM_SPELL_LVL, 2, 30, 2, 0)]);
    legal_actions(&t2_skill, &low_wand, &pr, &mut acts);
    let upg = acts.iter().find(|a| a.kind == ACT_UPGRADE_FM).expect("T2 skill can upgrade");
    assert!(action_label(&t2_skill, upg, &low_wand, &pr).contains("Sanguar Resin"));
}

#[test]
fn test_p0_11_parser_hardening_and_smell_1_3() {
    let pdb = crate::poe2db::Poe2Db::empty();

    // Compound header `{ Fractured Desecrated Suffix ... }` + rune ES subtraction + Twilight Tiara
    let tiara_txt = concat!(
        "Item Class: Helmets\nRarity: Rare\nMind Crown\nTwilight Tiara\n--------\n",
        "Energy Shield: 99 (augmented)\nSockets: S\nItem Level: 82\n--------\n",
        "18% increased Armour, Evasion and Energy Shield (rune)\n--------\n",
        "{ Fractured Desecrated Suffix Modifier \"of Amanamu\" (Tier: 1) }\n",
        "+15(13-17)% to Fire and Chaos Resistances\n",
        "{ Crafted Suffix Modifier \"of the Alloy\" (Tier: 1) }\n",
        "25(20-30)% increased effect of Socketed Augment Items\n",
    );
    let parsed = crate::parser::parse_poe2_item(tiara_txt, &pdb).unwrap();
    assert_eq!(parsed.mods.len(), 2);
    assert!(parsed.mods[0].fractured && parsed.mods[0].desecrated);
    assert_eq!(parsed.rune_es_inc, 18);
    let (st, meta) = crate::parser::state_from_parsed(&parsed);
    assert_eq!(meta.base_es, 84, "Twilight Tiara base ES must be 84, not 99");
    // Sovereign Alloy 25% -> val=25, ilvl=65 (not 60 / i1!)
    let sov_tok = (0..(st.len as usize))
        .map(|i| st.mods[i])
        .find(|&m| mod_fam(m) == FAM_HORROR)
        .expect("Sovereign Alloy parsed");
    assert_eq!(mod_val(sov_tok), 25);
    assert_eq!(mod_ilvl(sov_tok), 65);

    // Corrupted Q0 0-socket item stays Q0 0-socket
    let corr_txt = concat!(
        "Item Class: Foci\nRarity: Rare\nDoom Ward\nTasalian Focus\n--------\n",
        "Energy Shield: 120\nItem Level: 82\n--------\nCorrupted\n",
    );
    let p_corr = crate::parser::parse_poe2_item(corr_txt, &pdb).unwrap();
    let (_, m_corr) = crate::parser::state_from_parsed(&p_corr);
    assert!(m_corr.corrupted);
    assert_eq!(m_corr.base_es, 91, "Tasalian Focus canonical base ES from base_items_1_0.json");
    assert_eq!(m_corr.actual_es, 120.0);
    assert_eq!(m_corr.quality, 0);
    assert_eq!(m_corr.sockets, 0);

    // Plain Ctrl+C skips bonded:/Requires: and infers Rarity/ES Recharge/Leech/Skills properly
    let plain_txt = concat!(
        "Item Class: Amulets\nRarity: Rare\nSoul Charm\nSolar Amulet\n--------\n",
        "Item Level: 82\n--------\nRequires: Level 65\n--------\n",
        "Bonded: +10 to Intelligence\n",
        "+3 to Level of all Spell Skills\n",
        "20% increased Rarity of Items found\n",
        "25% increased Energy Shield Recharge Rate\n",
        "Minions have +25% to Fire Resistance\n",
    );
    let p_plain = crate::parser::parse_poe2_item(plain_txt, &pdb).unwrap();
    assert_eq!(p_plain.mods.len(), 4);
    assert_eq!(p_plain.mods[0].side, "suffix", "Amulet +Skills is suffix");
    assert_eq!(p_plain.mods[1].side, "suffix", "Rarity is suffix");
    assert_eq!(p_plain.mods[2].side, "suffix", "ES Recharge is suffix");
    let (st_p, meta_p) = crate::parser::state_from_parsed(&p_plain);
    let x = build_feature_vec(&st_p, &meta_p);
    assert_eq!(x[9], 0.0, "minion resistance must NOT inflate player ele_res");

    // Dynamic SolverPrices lookup + graceful skip when unpriced
    let prices = SolverPrices::from_iter(
        30.0,
        300.0,
        [("Omen of Whittling", 99.5), ("Sanguar Thread", 0.5)],
    );
    assert_eq!(prices.cpd, 30.0);
    assert_eq!(prices.price_chaos("Omen of Whittling"), Some(99.5));
    assert_eq!(prices.price_chaos("omen of whittling"), Some(99.5));
    assert_eq!(prices.price_chaos("Sanguar Thread"), Some(0.5));
    assert_eq!(prices.price_chaos("Essence of Horror"), None);
    assert_eq!(prices.price_chaos("Chaos Orb"), Some(1.0));
    assert_eq!(prices.live_count(), 2);
}

#[test]
fn test_p0_4_live_dead_i68_iron_ring_depth3_returns_vendor() {
    let Some(la) = std::env::var("LOCALAPPDATA").ok() else {
        return;
    };
    let dir = std::path::PathBuf::from(la)
        .join("poe2-ledger")
        .join("leagues")
        .join("conquerors_of_wraeclast");
    let gp = dir.join("eval_trees_1_0.bin");
    let dp = dir.join("poe2db_1_0.json");
    if !gp.exists() || !dp.exists() {
        return;
    }
    let mut eng = crate::CraftSolverEngine::load(&gp, &dp).expect("load live artifacts");
    eng.set_prices(SolverPrices::test_fixture());
    let dead_ring = concat!(
        "Item Class: Rings\nRarity: Rare\nBlight Coil\nIron Ring\n--------\n",
        "Item Level: 68\n--------\n",
        "{ Prefix Modifier \"Shining\" (Tier: 7) }\n+12 to Light Radius\n",
        "{ Prefix Modifier \"Sturdy\" (Tier: 8) }\n+18 to Accuracy Rating\n",
        "{ Prefix Modifier \"Lizard's\" (Tier: 7) }\n+14 to maximum Life\n",
        "{ Suffix Modifier \"of the Newt\" (Tier: 7) }\n2.1 Life Regeneration per second\n",
        "{ Suffix Modifier \"of the Brute\" (Tier: 7) }\n+7 to Strength\n",
        "{ Suffix Modifier \"of the Worthy\" (Tier: 7) }\n15% reduced Attribute Requirements\n",
    );
    let rep = eng.solve_item(dead_ring, 3, false).expect("solve dead i68 iron ring");
    let top = rep.ranked_lines.first().expect("top move");
    assert_eq!(
        top.kind, "STOP",
        "Dead 6-mod i68 Iron Ring at depth=3 MUST return STOP, got {} (ev={:.3}d, gain={:.3}d)",
        top.action, top.ev_d, top.gain_d
    );
    assert_eq!(top.short_name, "Vendor for Gold");
}

#[test]
fn test_p1_1_to_6_and_eval_model_parity() {
    // P1-2: Raw Bloodstone (Jewels) unveils with min_i = 0
    let j_json = r#"{
      "Sapphire Jewel": {
        "prefix": [
          {
            "family": "SpellDmg",
            "tiers": [
              {"ilvl": 1, "weight": 1000, "weight_known": true, "str": "(10—14)% increased Spell Damage", "name": "Glowing"}
            ]
          }
        ],
        "suffix": []
      }
    }"#;
    let j_db = crate::poe2db::Poe2Db::load_from_str(j_json).unwrap();
    let (j_pools, _) = j_db.build_mod_pools("Sapphire Jewel", 82);
    let j_meta = ItemMeta { slot_id: SLOT_JEWEL, ilvl: 82, ..ItemMeta::default() };
    let j_veiled = CraftState::from_slice(&[pack_mod(0, FAM_HIDE35_VEIL, 0, 65, 0, FLG_FM_VEILED)]);
    let mut pbuf = Vec::new();
    let mut pbuf2 = Vec::new();
    let mut trans = Vec::new();
    let unveil_fm = Action { kind: ACT_UNVEIL_FM, grade_perfect: false, target_idx: -1, cost_d: 0.0 };
    transitions(&j_veiled, &unveil_fm, &j_meta, &j_pools, &mut pbuf, &mut pbuf2, &mut trans);
    assert_eq!(trans.len(), 1);
    assert_eq!(mod_fam(trans[0].1.mods[0]), FAM_SPELL_DMG);

    // Data-driven Catalyse boosts ONLY mods matching the selected Catalyst tag bitmask
    let cat_pools = ModPools {
        p35: vec![
            PoolEntry {
                weight: 100.0,
                mod_u64: pack_mod(0, FAM_GOOD_LIFE, 1, 50, 90, 0),
                catalyst_mask: CAT_TAG_LIFE,
                group_id: 1,
            },
            PoolEntry {
                weight: 100.0,
                mod_u64: pack_mod(0, FAM_GOOD_MANA, 1, 50, 120, 0),
                catalyst_mask: CAT_TAG_MANA,
                group_id: 2,
            },
            PoolEntry {
                weight: 100.0,
                mod_u64: pack_mod(0, FAM_DEAD_P, 4, 40, 0, 0),
                catalyst_mask: 0,
                group_id: 3,
            },
        ],
        ..ModPools::default()
    };
    cat_pools.prefix_outcomes_catalysed(35, 0, CAT_TAG_LIFE, &mut pbuf);
    let p_life = pbuf.iter().find(|&&(_, m)| mod_fam(m) == FAM_GOOD_LIFE).unwrap().0;
    let p_mana = pbuf.iter().find(|&&(_, m)| mod_fam(m) == FAM_GOOD_MANA).unwrap().0;
    let p_dead = pbuf.iter().find(|&&(_, m)| mod_fam(m) == FAM_DEAD_P).unwrap().0;
    assert!(
        (p_life / p_dead - CATALYST_20Q_WEIGHT_MULT).abs() < 1e-6,
        "tag-matched catalyst family gets CATALYST_20Q_WEIGHT_MULT"
    );
    assert!((p_mana / p_dead - 1.0).abs() < 1e-6, "non-matching family stays 1.0x");

    // P1-4: abstract_state preserves suffix whittle ilvls when a low-ilvl dead suffix exists
    let wh_st = CraftState::from_slice(&[
        pack_mod(0, FAM_MS, 1, 82, 35, 0),
        pack_mod(1, FAM_GOOD_RES_T1, 1, 70, 40, 0),
        pack_mod(1, FAM_DEAD_S, 6, 18, 0, 0),
    ]);
    let abs = abstract_state(&wh_st);
    let dead_s = (0..(abs.len as usize)).map(|i| abs.mods[i]).find(|&m| mod_fam(m) == FAM_DEAD_S).unwrap();
    let good_s = (0..(abs.len as usize)).map(|i| abs.mods[i]).find(|&m| mod_fam(m) == FAM_GOOD_RES_T1).unwrap();
    assert_eq!(mod_ilvl(dead_s), 18, "dead suffix whittle ilvl preserved");
    assert_eq!(mod_ilvl(good_s), 70, "good suffix ilvl preserved relative to dead suffix");

    // P1-5: Boots (INT) retains Chaos Res / Rarity / Max Life in ModPools
    let b_json = r#"{
      "Boots (INT)": {
        "prefix": [
          {"family": "IncreasedLife", "tiers": [{"ilvl": 65, "weight": 1000, "weight_known": true, "str": "+(140—159) to maximum Life", "name": "Athlete's"}]}
        ],
        "suffix": [
          {"family": "ChaosResistance", "tiers": [{"ilvl": 60, "weight": 1000, "weight_known": true, "str": "+(20—25)% to Chaos Resistance", "name": "of Bameth"}]},
          {"family": "ItemFoundRarityIncrease", "tiers": [{"ilvl": 60, "weight": 1000, "weight_known": true, "str": "(18—24)% increased Rarity of Items found", "name": "of Excavation"}]}
        ]
      }
    }"#;
    let b_db = crate::poe2db::Poe2Db::load_from_str(b_json).unwrap();
    let (b_pools, _) = b_db.build_mod_pools("Boots (INT)", 82);
    assert!(b_pools.p0.iter().any(|e| mod_fam(e.mod_u64) == FAM_GOOD_LIFE));
    assert!(b_pools.s0.iter().any(|e| mod_fam(e.mod_u64) == FAM_GOOD_CHAOS_RES));
    assert!(b_pools.s0.iter().any(|e| mod_fam(e.mod_u64) == FAM_GOOD_RARITY));

    // P1-6: Short labels & ACT_AUGMENT highlight P0 when p_cnt == 0 / S0 when s_cnt == 0
    assert_eq!(
        crate::parser::short_action_name("EXALT_P2", "Sinistral + Omen of Greater Exaltation + Perfect Exalt (2x i50+ P)").0,
        "2× Perfect Exalt"
    );
    assert_eq!(
        crate::parser::short_action_name("PE_BATTLE", "Perfect Essence of Battle").1,
        "+2/+3 ATTACK"
    );
    assert_eq!(
        crate::parser::short_action_name("G_ESSENCE", "Greater Essence of Alacrity").0,
        "Greater Alacrity"
    );
    assert_eq!(
        crate::parser::short_action_name("AUGMENT", "Greater Orb of Augmentation").1,
        "i44+"
    );
    let magic_s_only = concat!(
        "Item Class: Boots\nRarity: Magic\nSekhema Sandals of Magma\n--------\n",
        "Energy Shield: 83\nItem Level: 82\n--------\n",
        "{ Suffix Modifier \"of Magma\" (Tier: 1) }\n+40% to Fire Resistance\n",
    );
    let parsed_m = crate::parser::parse_poe2_item(magic_s_only, &crate::poe2db::Poe2Db::empty()).unwrap();
    let (_, meta_m) = crate::parser::state_from_parsed(&parsed_m);
    let raw_aug = vec![RawRankedLine {
        action: "Greater Orb of Augmentation (Magic -> adds i44+ 2nd mod)".into(),
        kind: "AUGMENT".into(),
        cost_d: 0.01,
        ev_d: 1.0,
        floor_ev_d: None,
        gain_d: 0.5,
        exp_total_spend_d: None,
        std_d: None,
        outcomes: vec![],
        target_mods: vec![],
        unveil_picks: vec![],
        unveil_pick_hint: None,
    }];
    let (_, moves) = crate::parser::build_visual_plan(&parsed_m, &meta_m, &raw_aug, 22.5, 2.0);
    assert_eq!(moves[0].target_slot_id, "P0", "1-suffix Magic Augment must highlight P0");

    // Smell #1: Shield PDR/Armour->Ele/Block, Bow +Attack Skills -> proj_lvl, sum skill lvls
    let shield_txt = concat!(
        "Item Class: Shields\nRarity: Rare\nIron Bulwark\nTower Shield\n--------\n",
        "Armour: 400\nItem Level: 82\n--------\n",
        "{ Suffix Modifier \"of Titan\" (Tier: 1) }\n8% additional Physical Damage Reduction\n",
        "{ Suffix Modifier \"of Elements\" (Tier: 1) }\n30% of Armour also applies to Elemental Damage\n",
        "{ Prefix Modifier \"Sturdy\" (Tier: 1) }\n22% increased Block chance\n",
    );
    let p_sh = crate::parser::parse_poe2_item(shield_txt, &crate::poe2db::Poe2Db::empty()).unwrap();
    let (st_sh, meta_sh) = crate::parser::state_from_parsed(&p_sh);
    let x_sh = build_feature_vec(&st_sh, &meta_sh);
    assert_eq!(x_sh[19] as i32, 8, "Shield PDR -> phys_pct");
    assert_eq!(x_sh[18] as i32, 30, "Shield Armour->Ele -> spell_dmg");
    assert_eq!(x_sh[21] as i32, 22, "Shield Block -> bow_proj_dmg");

    let bow_atk = concat!(
        "Item Class: Bows\nRarity: Rare\nWind Song\nGemini Bow\n--------\n",
        "Item Level: 82\n--------\n",
        "{ Suffix Modifier \"of Battle\" (Tier: 1) }\n+2 to Level of all Attack Skills\n",
        "{ Prefix Modifier \"of Arrows\" (Tier: 1) }\n+3 to Level of all Projectile Skills\n",
    );
    let p_bow = crate::parser::parse_poe2_item(bow_atk, &crate::poe2db::Poe2Db::empty()).unwrap();
    let (st_bow, meta_bow) = crate::parser::state_from_parsed(&p_bow);
    let x_bow = build_feature_vec(&st_bow, &meta_bow);
    assert_eq!(x_bow[16] as i32, 5, "Bow +2 Attack + +3 Proj must SUM to 5 in proj_lvl");
}

#[test]
fn test_wave1_dynamic_poe2db_essences_and_quarterstaff_haste_discovery() {
    let qs_json = r#"{
      "Quarterstaff": {
        "prefix": [
          {"family": "LocalPhysicalDamagePercent", "tags": ["physical", "attack"], "tiers": [
            {"ilvl": 73, "weight": 1000, "weight_known": true, "str": "(155—169)% increased Physical Damage", "name": "Merciless"}
          ]},
          {"family": "LocalAddedPhysicalDamage", "tags": ["physical", "attack"], "tiers": [
            {"ilvl": 77, "weight": 1000, "weight_known": true, "str": "Adds (33—47) to (69—84) Physical Damage", "name": "Flaring"}
          ]}
        ],
        "suffix": [
          {"family": "IncreasedAttackSpeed", "tags": ["attack", "speed"], "tiers": [
            {"ilvl": 77, "weight": 1000, "weight_known": true, "str": "(26—28)% increased Attack Speed", "name": "of Celebration"}
          ]},
          {"family": "LocalCriticalStrikeChance", "tags": ["critical", "attack"], "tiers": [
            {"ilvl": 73, "weight": 1000, "weight_known": true, "str": "(35—38)% increased Critical Hit Chance", "name": "of Incision"}
          ]}
        ],
        "essence": [
          {"gen": "prefix", "ilvl": 60, "name": "Greater Essence of Abrasion", "family": "PhysicalDamage", "str": "Adds (21—32) to (36—54) Physical Damage"},
          {"gen": "prefix", "ilvl": 60, "name": "Greater Essence of Flames", "family": "FireDamage", "str": "Adds (51—64) to (77—98) Fire Damage"},
          {"gen": "suffix", "ilvl": 60, "name": "Greater Essence of Haste", "family": "IncreasedAttackSpeed", "str": "(23—25)% increased Attack Speed"},
          {"gen": "suffix", "ilvl": 44, "name": "Greater Essence of Seeking", "family": "CriticalStrikeChanceIncrease", "str": "(37—46)% increased Critical Hit Chance"}
        ],
        "perfect_essence": [
          {"gen": "suffix", "ilvl": 72, "name": "Perfect Essence of Battle", "family": "IncreaseSocketedGemLevel", "is_alloy": false, "str": "+3 to Level of all Attack Skills"},
          {"gen": "suffix", "ilvl": 65, "name": "Sovereign Alloy", "family": "SoulCore", "is_alloy": true, "str": "(20—30)% increased effect of Socketed Augment Items"}
        ],
        "desecrated_prefix": [],
        "desecrated_suffix": [],
        "bloodmark": []
      }
    }"#;
    let pdb = crate::poe2db::Poe2Db::load_from_str(qs_json).unwrap();
    let (pools, _) = pdb.build_mod_pools("Quarterstaff", 79);
    assert!(pools.caps.from_poe2db);
    // All 6 slot-legal Greater & Perfect Essences / Alloys loaded dynamically from poe2db_1_0.json
    assert_eq!(pools.caps.essences.len(), 6);
    assert!(pools.caps.essences.iter().any(|e| e.name == "Greater Essence of Haste" && e.fam == FAM_ATK_SPEED && e.val == 24));
    assert!(pools.caps.essences.iter().any(|e| e.name == "Greater Essence of Seeking" && e.fam == FAM_CRIT_CHANCE));
    assert!(pools.caps.essences.iter().any(|e| e.name == "Greater Essence of Abrasion" && e.fam == FAM_FLAT_ATK));
    assert!(pools.caps.essences.iter().any(|e| e.name == "Sovereign Alloy" && e.is_alloy));

    let pr = SolverPrices::test_fixture();
    let qs_meta = ItemMeta {
        slot_id: SLOT_QUARTERSTAFF,
        ilvl: 79,
        quality: 20,
        sockets: 2,
        ..ItemMeta::default()
    };

    // Case A: Rare i79 Quarterstaff with 3P + +4 Melee Skills + 2 dead suffixes (3/3 S full):
    // - MUST NEVER offer Greater Essence (Magic -> Rare only in PoE2 1.0!)
    // - MUST discover slot-legal `perfect_essence` / Alloy entries (e.g. Sovereign Alloy) with NO omen needed (3/3 S full)
    let qs_3s = CraftState::from_slice(&[
        pack_mod(0, FAM_PHYS_PCT, 1, 73, 162, 0),
        pack_mod(0, FAM_FLAT_ATK, 1, 77, 58, 0),
        pack_mod(0, FAM_FLAT_ELE, 2, 68, 70, 0),
        pack_mod(1, FAM_MELEE_LVL, 1, 75, 4, 0),
        pack_mod(1, FAM_DEAD_S, 5, 30, 0, 0), // Mana on Kill
        pack_mod(1, FAM_DEAD_S, 6, 25, 0, 0), // Life on Kill
    ]);
    let mut acts = Vec::new();
    legal_actions_with_pools(&qs_3s, &qs_meta, &pr, Some(&pools), &mut acts);
    assert!(
        !acts.iter().any(|a| {
            a.kind == ACT_ESSENCE_RARE
                && action_label_with_pools(&qs_3s, a, &qs_meta, &pr, Some(&pools))
                    .contains("Greater Essence")
        }),
        "PoE2 1.0 rule: Greater Essences MUST NEVER be offered on Rare items!"
    );
    let alloy_3s = acts
        .iter()
        .find(|a| {
            a.kind == ACT_ESSENCE_RARE
                && action_label_with_pools(&qs_3s, a, &qs_meta, &pr, Some(&pools))
                    .contains("Sovereign Alloy")
        })
        .expect("3S Rare Quarterstaff must discover Sovereign Alloy from poe2db perfect_essence");
    // 3/3 S full -> no Dextral Crystallisation needed
    assert!(!alloy_3s.grade_perfect);

    // Case B: Rare i79 Quarterstaff with 3P + 1 dead suffix (open S > 0, no Melee Skills yet):
    // - MUST discover `Omen of Dextral Crystallisation + Perfect Essence of Battle` & `Sovereign Alloy`
    let qs_1s = CraftState::from_slice(&[
        pack_mod(0, FAM_PHYS_PCT, 1, 73, 162, 0),
        pack_mod(0, FAM_FLAT_ATK, 1, 77, 58, 0),
        pack_mod(0, FAM_FLAT_ELE, 2, 68, 70, 0),
        pack_mod(1, FAM_DEAD_S, 5, 30, 0, 0), // Mana on Kill
    ]);
    legal_actions_with_pools(&qs_1s, &qs_meta, &pr, Some(&pools), &mut acts);
    let battle_1s = acts
        .iter()
        .find(|a| {
            a.kind == ACT_ESSENCE_RARE
                && action_label_with_pools(&qs_1s, a, &qs_meta, &pr, Some(&pools))
                    .contains("Perfect Essence of Battle")
        })
        .expect("Open-S Rare Quarterstaff must discover Omen of Dextral Crystallisation + Perfect Essence of Battle");
    let lbl_1s = action_label_with_pools(&qs_1s, battle_1s, &qs_meta, &pr, Some(&pools));
    assert!(
        lbl_1s.contains("Omen of Dextral Crystallisation + Perfect Essence of Battle"),
        "expected Dextral Crystallisation + Perfect Essence of Battle, got: {lbl_1s}"
    );
    assert!(battle_1s.grade_perfect);

    // Case C: Magic i79 Quarterstaff -> MUST offer ALL slot-legal Greater Essences (including Haste & Seeking)
    // and MUST NEVER offer Perfect Essences / Alloys!
    let qs_magic = CraftState::from_slice(&[pack_mod(0, FAM_PHYS_PCT, 1, 73, 162, 0)])
        .with_rarity(RARITY_MAGIC);
    legal_actions_with_pools(&qs_magic, &qs_meta, &pr, Some(&pools), &mut acts);
    let magic_labels: Vec<String> = acts
        .iter()
        .filter(|a| a.kind == ACT_G_ESSENCE)
        .map(|a| action_label_with_pools(&qs_magic, a, &qs_meta, &pr, Some(&pools)))
        .collect();
    assert!(
        magic_labels.iter().any(|l| l.contains("Greater Essence of Haste")),
        "Magic Quarterstaff must discover Greater Essence of Haste from poe2db: {magic_labels:?}"
    );
    assert!(
        magic_labels.iter().any(|l| l.contains("Greater Essence of Seeking")),
        "Magic Quarterstaff must discover Greater Essence of Seeking from poe2db: {magic_labels:?}"
    );
    assert!(
        !acts.iter().any(|a| a.kind == ACT_ESSENCE_RARE),
        "Magic Quarterstaff must NEVER offer Rare-only Perfect Essences / Alloys"
    );
}

#[test]
fn test_wave1_dynamic_price_map_graceful_skip() {
    let mut acts = Vec::new();
    let st = CraftState::from_slice(&[
        pack_mod(0, FAM_PHYS_PCT, 1, 73, 162, 0),
        pack_mod(1, FAM_DEAD_S, 5, 30, 0, 0),
    ]);
    let meta = ItemMeta {
        slot_id: SLOT_QUARTERSTAFF,
        ilvl: 79,
        ..ItemMeta::default()
    };
    let pools = ModPools {
        caps: SlotCapabilities::fallback(SLOT_QUARTERSTAFF, Some("Quarterstaff")),
        ..ModPools::default()
    };

    // Empty price map -> only STOP + 1c Chaos Orb (numeraire); NO invented prices for Exalt/Annul/Essence!
    let empty_pr = SolverPrices::empty(22.5, 250.0);
    legal_actions_with_pools(&st, &meta, &empty_pr, Some(&pools), &mut acts);
    assert!(acts.iter().any(|a| a.kind == ACT_STOP));
    assert!(!acts.iter().any(|a| a.kind == ACT_EXALT_P || a.kind == ACT_ANNUL || a.kind == ACT_ESSENCE_RARE));

    // Add Perfect Essence of Battle WITHOUT Omen of Dextral Crystallisation -> skipped because open_s > 0 & unfrac_p > 0
    let pr_no_omen = SolverPrices::empty(22.5, 250.0).with_price("Perfect Essence of Battle", 10.10);
    legal_actions_with_pools(&st, &meta, &pr_no_omen, Some(&pools), &mut acts);
    assert!(!acts.iter().any(|a| a.kind == ACT_ESSENCE_RARE));

    // Add Omen of Dextral Crystallisation -> now Perfect Essence of Battle appears with exact live cost!
    let pr_with_omen = pr_no_omen.with_price("Omen of Dextral Crystallisation", 8.90);
    legal_actions_with_pools(&st, &meta, &pr_with_omen, Some(&pools), &mut acts);
    let battle = acts
        .iter()
        .find(|a| a.kind == ACT_ESSENCE_RARE)
        .expect("Perfect Essence of Battle enabled once both Essence and Dextral Crystallisation are priced");
    assert!((battle.cost_d - (10.10 + 8.90) / 22.5).abs() < 1e-9);
}

#[test]
fn test_wave1_upgrade_fm_uses_poe2db_tier_table_not_1_18_hack() {
    let json = r#"{
      "Boots (INT)": {
        "prefix": [
          {
            "family": "IncreasedLife",
            "tags": ["life"],
            "tiers": [
              {"ilvl": 65, "weight": 1000, "weight_known": true, "str": "+(140—159) to maximum Life", "name": "Athlete's"},
              {"ilvl": 30, "weight": 1000, "weight_known": true, "str": "+(90—109) to maximum Life", "name": "Vigorous"}
            ]
          }
        ],
        "suffix": []
      }
    }"#;
    let pdb = crate::poe2db::Poe2Db::load_from_str(json).unwrap();
    let (pools, _) = pdb.build_mod_pools("Boots (INT)", 35);
    let st = CraftState::from_slice(&[pack_mod(0, FAM_GOOD_LIFE, 2, 30, 100, 0)]);
    let meta = ItemMeta { slot_id: SLOT_BOOTS, ilvl: 35, ..ItemMeta::default() };
    let pr = SolverPrices::test_fixture();
    let mut acts = Vec::new();
    legal_actions_with_pools(&st, &meta, &pr, Some(&pools), &mut acts);
    let upg = acts.iter().find(|a| a.kind == ACT_UPGRADE_FM).expect("T2 life upgrades via Sanguar Thread");
    let mut pbuf = Vec::new();
    let mut pbuf2 = Vec::new();
    let mut trans = Vec::new();
    transitions(&st, upg, &meta, &pools, &mut pbuf, &mut pbuf2, &mut trans);
    assert_eq!(trans.len(), 1);
    let upgraded = trans[0].1.mods[0];
    assert_eq!(mod_tier(upgraded), 1);
    // Exact midpoint of (140-159) = 150, NOT 100 * 1.18 = 118!
    assert_eq!(mod_val(upgraded), 150);
    assert_ne!(mod_flags(upgraded) & FLG_FRAC, 0);
}

#[test]
fn test_plain_ctrl_c_fractured_footer_blocks_forgemarks_bloodvials_and_fracture() {
    let txt = "Item Class: Boots\n\
Rarity: Rare\n\
Doom Stride\n\
Sekhema Sandals\n\
--------\n\
Energy Shield: 220 (augmented)\n\
Item Level: 82\n\
--------\n\
35% increased Movement Speed\n\
80% increased Energy Shield\n\
+12 to Accuracy Rating\n\
+18% to Fire Resistance\n\
--------\n\
Fractured Item\n";
    let pdb = crate::poe2db::Poe2Db::empty();
    let parsed = crate::parser::parse_poe2_item(txt, &pdb).expect("parse plain fractured boots");
    let (st, meta) = crate::parser::state_from_parsed(&parsed);
    assert!(meta.fractured_item, "Fractured Item footer must set meta.fractured_item");
    assert_eq!(st.flags_union() & FLG_FRAC, 0, "plain Ctrl+C has no per-mod FLG_FRAC");

    let pr = SolverPrices::test_fixture();
    let mut acts = Vec::new();
    legal_actions_with_pools(&st, &meta, &pr, None, &mut acts);
    for a in &acts {
        assert!(
            !matches!(
                a.kind,
                ACT_HIDE_35
                    | ACT_HIDE_50
                    | ACT_HIDE_S_35
                    | ACT_ELDRA
                    | ACT_UPGRADE_FM
                    | ACT_FRACTURE
            ),
            "plain Ctrl+C Fractured Item must block Forgemarks/Bloodvials/Fracture, got kind={}",
            action_kind_str(a.kind)
        );
    }

    let warnings =
        crate::parser::build_item_warnings(&parsed.slot_key, &st, &meta, 220, 220, &pr, 0);
    assert!(
        warnings.iter().any(|w| w.contains("Ctrl+Alt+C")),
        "expected Ctrl+Alt+C warning for footer-only fractured item: {warnings:?}"
    );
}

#[test]
fn test_astrids_creativity_allows_two_crafted_mods_and_blocks_third() {
    let base_1_crafted = "Item Class: Boots\n\
Rarity: Rare\n\
Crafted Stride\n\
Sekhema Sandals\n\
--------\n\
Energy Shield: 220 (augmented)\n\
Sockets: S S\n\
Item Level: 82\n\
--------\n\
Can have 1 additional Crafted Modifier (rune)\n\
--------\n\
{ Prefix Modifier \"Hellion's\" (Tier: 1) }\n\
35% increased Movement Speed\n\
{ Crafted Suffix Modifier \"of Horror\" (Tier: 1) }\n\
60% increased Effect of Socketed Items\n\
{ Suffix Modifier \"of the Fox\" (Tier: 4) }\n\
+14 to Dexterity\n\
{ Suffix Modifier \"of the Newt\" (Tier: 5) }\n\
Regenerate 6 Life per second\n";
    let pdb = crate::poe2db::Poe2Db::empty();
    let p1 = crate::parser::parse_poe2_item(base_1_crafted, &pdb).expect("parse astrid 1 crafted");
    let (st1, meta1) = crate::parser::state_from_parsed(&p1);
    assert_eq!(meta1.crafted_mod_cap, 2, "Astrid's Creativity must raise crafted_mod_cap to 2");

    let mut pools = ModPools {
        caps: SlotCapabilities::fallback(SLOT_BOOTS, Some("Boots (INT)")),
        ..ModPools::default()
    };
    pools.caps.essences.push(EssenceEntry {
        name: "Perfect Essence of Electricity".into(),
        side: 1,
        fam: FAM_GOOD_RES_T1,
        tier: 1,
        ilvl: 75,
        val: 42,
        is_greater: false,
        is_perfect: true,
        is_alloy: false,
        mod_text: "+42% to Lightning Resistance".into(),
    });
    let pr = SolverPrices::test_fixture()
        .with_price("Perfect Essence of Electricity", 12.0)
        .with_price("Omen of Dextral Crystallisation", 8.0);
    let mut acts = Vec::new();
    legal_actions_with_pools(&st1, &meta1, &pr, Some(&pools), &mut acts);
    assert!(
        acts.iter().any(|a| a.kind == ACT_ESSENCE_RARE),
        "Astrid's Creativity with 1 crafted mod must allow a 2nd Perfect Essence"
    );

    // Now add a 2nd crafted mod -> 3rd crafted mod must be BLOCKED!
    let base_2_crafted = format!(
        "{base_1_crafted}{{ Crafted Prefix Modifier \"of Speed\" (Tier: 1) }}\n+40 to maximum Energy Shield\n"
    );
    let p2 = crate::parser::parse_poe2_item(&base_2_crafted, &pdb).expect("parse astrid 2 crafted");
    let (st2, meta2) = crate::parser::state_from_parsed(&p2);
    assert_eq!(meta2.crafted_mod_cap, 2);
    legal_actions_with_pools(&st2, &meta2, &pr, Some(&pools), &mut acts);
    assert!(
        !acts.iter().any(|a| a.kind == ACT_ESSENCE_RARE),
        "Astrid's Creativity with 2/2 crafted mods must block a 3rd Essence"
    );
}

#[test]
fn test_forgemark_and_bloodvial_allowed_on_revealed_desec_while_fracture_excludes_desec() {
    let pr = SolverPrices::test_fixture();
    let mut acts = Vec::new();
    let mut pbuf = Vec::new();
    let mut pbuf2 = Vec::new();
    let mut trans = Vec::new();
    let pools = ModPools::default();

    // 1) Revealed FLG_DESEC dead prefix/suffix -> Forgemarks & Bloodvials ARE legal and clear FLG_DESEC!
    let st_desec_dead = CraftState::from_slice(&[
        pack_mod(0, FAM_MS, 1, 82, 35, 0),
        pack_mod(0, FAM_DEAD_P, 5, 20, 10, FLG_DESEC),
        pack_mod(1, FAM_GOOD_RES_T1, 1, 75, 42, 0),
        pack_mod(1, FAM_DEAD_S, 5, 20, 10, FLG_DESEC),
    ]);
    let meta82 = ItemMeta {
        slot_id: SLOT_BOOTS,
        ilvl: 82,
        ..ItemMeta::default()
    };
    legal_actions_with_pools(&st_desec_dead, &meta82, &pr, None, &mut acts);
    let hide_p = acts
        .iter()
        .find(|a| a.kind == ACT_HIDE_35)
        .copied()
        .expect("Incurable Hide MUST be legal on revealed FLG_DESEC Prefix");
    assert!(
        acts.iter().any(|a| a.kind == ACT_ELDRA),
        "Bloodvial of Eldra MUST be legal on revealed FLG_DESEC Suffix"
    );
    // Fracturing Orb STILL excludes FLG_DESEC from its >= 4 fracturable mod gate (only 2 non-desec mods)!
    assert!(
        !acts.iter().any(|a| a.kind == ACT_FRACTURE),
        "Fracturing Orb must still exclude FLG_DESEC from 4-mod gate"
    );
    transitions(&st_desec_dead, &hide_p, &meta82, &pools, &mut pbuf, &mut pbuf2, &mut trans);
    assert_eq!(trans.len(), 1);
    let veiled_st = trans[0].1;
    let p_desec_left = (0..(veiled_st.len as usize)).any(|i| {
        mod_side(veiled_st.mods[i]) == 0 && (mod_flags(veiled_st.mods[i]) & FLG_DESEC) != 0
    });
    assert!(
        !p_desec_left,
        "Veiling a revealed FLG_DESEC Prefix with Incurable Hide must clear FLG_DESEC on that mod"
    );

    // 2) ilvl <= 35 Upgrading Forgemark is also legal on revealed FLG_DESEC and clears FLG_DESEC
    let st_desec_upg = CraftState::from_slice(&[pack_mod(0, FAM_GOOD_LIFE, 2, 30, 100, FLG_DESEC)]);
    let meta35 = ItemMeta {
        slot_id: SLOT_BOOTS,
        ilvl: 35,
        ..ItemMeta::default()
    };
    legal_actions_with_pools(&st_desec_upg, &meta35, &pr, None, &mut acts);
    assert!(
        acts.iter().any(|a| a.kind == ACT_UPGRADE_FM),
        "Upgrading Forgemark MUST be legal on revealed FLG_DESEC targets"
    );
}

#[test]
fn test_plain_ctrl_c_sovereign_alloy_sets_crafted_and_cb_never_spoofs_desec() {
    let txt = "Item Class: Boots\n\
Rarity: Rare\n\
Alloy Stride\n\
Sekhema Sandals\n\
--------\n\
Energy Shield: 200 (augmented)\n\
Item Level: 82\n\
--------\n\
35% increased Movement Speed\n\
25% increased Effect of Socketed Augments\n\
Corrupted Blood cannot be inflicted on you\n";
    let pdb = crate::poe2db::Poe2Db::empty();
    let parsed = crate::parser::parse_poe2_item(txt, &pdb).expect("parse plain alloy boots");
    let (st, _) = crate::parser::state_from_parsed(&parsed);
    assert_ne!(
        st.flags_union() & FLG_CRAFTED,
        0,
        "25% Sovereign Alloy (FAM_HORROR) must set FLG_CRAFTED even on plain Ctrl+C"
    );
    assert_eq!(
        st.flags_union() & FLG_DESEC,
        0,
        "FLG_DESEC must come strictly from m.desecrated || veiled, NEVER from FAM_DESEC_CB"
    );
}

#[test]
fn test_multi_forgemark_stacking_before_reveal_and_horror_respects_fractured_suffixes() {
    let boots_json = r#"{
      "Boots (INT)": {
        "prefix": [
          {"family": "MovementVelocity", "tiers": [
            {"ilvl": 82, "weight": 1000, "weight_known": true, "str": "35% increased Movement Speed", "name": "Hellion's"}
          ]},
          {"family": "BaseLocalDefences", "tiers": [
            {"ilvl": 54, "weight": 1000, "weight_known": true, "str": "+(48—60) to maximum Energy Shield", "name": "Blazing"}
          ]},
          {"family": "DefencesPercent", "tiers": [
            {"ilvl": 65, "weight": 1000, "weight_known": true, "str": "(92—100)% increased Energy Shield", "name": "Unassailable"}
          ]}
        ],
        "suffix": [
          {"family": "FireResistance", "tiers": [
            {"ilvl": 60, "weight": 1000, "weight_known": true, "str": "+(36—40)% to Fire Resistance", "name": "of Magma"}
          ]},
          {"family": "ColdResistance", "tiers": [
            {"ilvl": 60, "weight": 1000, "weight_known": true, "str": "+(36—40)% to Cold Resistance", "name": "of the Polar Bear"}
          ]},
          {"family": "ChaosResistance", "tiers": [
            {"ilvl": 60, "weight": 500, "weight_known": true, "str": "+(20—25)% to Chaos Resistance", "name": "of Bameth"}
          ]}
        ],
        "essence": [],
        "perfect_essence": [
          {"gen": "suffix", "ilvl": 1, "name": "Essence of Horror", "family": "EssenceOfHorror", "str": "60% increased effect of Socketed Augment Items"}
        ],
        "bloodmark": [
          {"gen": "suffix", "ilvl": 65, "weight": 1000, "weight_known": true, "family": "EldraCBF", "str": "Cannot be Frozen"},
          {"gen": "suffix", "ilvl": 65, "weight": 1000, "weight_known": true, "family": "EldraChill", "str": "Immune to Chill"},
          {"gen": "suffix", "ilvl": 65, "weight": 1000, "weight_known": true, "family": "EldraDecomp", "str": "Grants Skill: Decompose"}
        ]
      }
    }"#;
    let pdb = crate::poe2db::Poe2Db::load_from_str(boots_json).unwrap();
    let (pools, _) = pdb.build_mod_pools("Boots (INT)", 82);
    let pr = SolverPrices::test_fixture();
    let meta = ItemMeta {
        slot_id: SLOT_BOOTS,
        ilvl: 82,
        sockets: 2,
        base_es: 83,
        ..ItemMeta::default()
    };

    // 1) Verify legal-moves descriptions accurately state target-chosen & stackable before 1 Reveal
    let parsed_txt = concat!(
        "Item Class: Boots\nRarity: Rare\nTest Stride\nSekhema Sandals\n--------\n",
        "Energy Shield: 200 (augmented)\nSockets: S S\nItem Level: 82\n--------\n",
        "{ Prefix Modifier \"Hellion's\" (Tier: 1) }\n35% increased Movement Speed\n",
        "{ Prefix Modifier \"Shining\" (Tier: 5) }\n+12 to Light Radius\n",
        "{ Suffix Modifier \"of the Newt\" (Tier: 5) }\n4 Life Regeneration per second\n",
        "{ Suffix Modifier \"of the Worthy\" (Tier: 5) }\n15% reduced Attribute Requirements\n",
    );
    let parsed = crate::parser::parse_poe2_item(parsed_txt, &pdb).unwrap();
    let (st_init, meta_init) = crate::parser::state_from_parsed(&parsed);
    let rep = compute_legal_moves(&parsed, &st_init, &meta_init, &pr, &pools, None);
    for kind in ["HIDE_35", "HIDE_50", "HIDE_S_35", "ELDRA"] {
        let mv = rep
            .legal_moves
            .iter()
            .find(|m| m.kind == kind)
            .unwrap_or_else(|| panic!("expected {kind} in legal_moves"));
        assert!(
            mv.outcome_summary.contains("Choose target")
                && mv.outcome_summary.contains("stackable before 1 Reveal"),
            "{kind} outcome_summary must say Choose target & stackable before 1 Reveal, got: {}",
            mv.outcome_summary
        );
        assert!(
            !mv.outcome_summary.to_ascii_lowercase().contains("random"),
            "{kind} outcome_summary must NOT falsely claim random replacement: {}",
            mv.outcome_summary
        );
    }

    // Also check ACT_UPGRADE_FM & ACT_UNVEIL_FM outcome summaries directly
    let upg_act = Action { kind: ACT_UPGRADE_FM, grade_perfect: false, target_idx: 0, cost_d: 0.01 };
    let upg_sum = crate::orbs::describe_orb_move(&st_init, &upg_act, &meta_init, &pr, Some(&pools)).outcome_summary;
    assert!(upg_sum.contains("Choose target") && !upg_sum.to_ascii_lowercase().contains("random"));
    let unveil_act = Action { kind: ACT_UNVEIL_FM, grade_perfect: false, target_idx: -1, cost_d: 0.0 };
    let unveil_sum = crate::orbs::describe_orb_move(&st_init, &unveil_act, &meta_init, &pr, Some(&pools)).outcome_summary;
    assert!(unveil_sum.contains("ALL pending") && unveil_sum.contains("Fractured"));

    // 2) Chain MULTIPLE Forgemarks (2 dead suffixes + 1 dead prefix) BEFORE clicking Reveal:
    //    Step A: ACT_HIDE_S_35 on dead suffix #1 -> FLG_FM_VEILED (NOT fractured yet!)
    let st0 = CraftState::from_slice(&[
        pack_mod(0, FAM_MS, 1, 82, 35, 0),
        pack_mod(0, FAM_DEAD_P, 5, 20, 0, 0),
        pack_mod(1, FAM_DEAD_S, 5, 20, 0, 0),
        pack_mod(1, FAM_DEAD_S, 6, 15, 0, 0),
    ]);
    let mut acts = Vec::new();
    let mut pbuf = Vec::new();
    let mut pbuf2 = Vec::new();
    let mut trans = Vec::new();

    legal_actions_with_pools(&st0, &meta, &pr, Some(&pools), &mut acts);
    let hide_s1 = *acts.iter().find(|a| a.kind == ACT_HIDE_S_35).expect("1st suffix Forgemark legal");
    transitions(&st0, &hide_s1, &meta, &pools, &mut pbuf, &mut pbuf2, &mut trans);
    assert_eq!(trans.len(), 1);
    let st1 = trans[0].1;
    assert_ne!(st1.flags_union() & FLG_FM_VEILED, 0);
    assert_eq!(st1.flags_union() & FLG_FRAC, 0, "unrevealed Forgemark must NOT set FLG_FRAC yet");

    // Step B: With 1 pending veil, BOTH a 2nd suffix Forgemark/Bloodvial AND prefix Forgemark AND UNVEIL_FM are legal!
    legal_actions_with_pools(&st1, &meta, &pr, Some(&pools), &mut acts);
    assert!(acts.iter().any(|a| a.kind == ACT_UNVEIL_FM), "Reveal must be available");
    assert!(acts.iter().any(|a| a.kind == ACT_HIDE_35), "Stacking prefix Forgemark before Reveal must be legal");
    assert!(acts.iter().any(|a| a.kind == ACT_HIDE_S_35), "Stacking 2nd suffix Forgemark before Reveal must be legal");
    let eldra2 = *acts.iter().find(|a| a.kind == ACT_ELDRA).expect("Stacking Bloodvial on 2nd dead suffix before Reveal must be legal");
    transitions(&st1, &eldra2, &meta, &pools, &mut pbuf, &mut pbuf2, &mut trans);
    assert_eq!(trans.len(), 1);
    let st2 = trans[0].1;
    let pending_veils = (0..(st2.len as usize))
        .filter(|&i| (mod_flags(st2.mods[i]) & FLG_FM_VEILED) != 0)
        .count();
    assert_eq!(pending_veils, 2, "Must hold 2 stacked pending Forgemark/Bloodmark veils before Reveal");
    assert_eq!(st2.flags_union() & FLG_FRAC, 0);

    // Step C: Single ACT_UNVEIL_FM reveals & fractures ALL pending veils simultaneously, blocking any further Forgemarks!
    transitions(&st2, &unveil_act, &meta, &pools, &mut pbuf, &mut pbuf2, &mut trans);
    assert!(!trans.is_empty());
    let sum_p: f64 = trans.iter().map(|&(p, _)| p).sum();
    assert!((sum_p - 1.0).abs() < 1e-6, "Multi-veil Reveal probabilities must sum to 1.0, got {sum_p}");
    for &(_, ns) in &trans {
        assert_eq!(ns.flags_union() & FLG_FM_VEILED, 0, "Reveal must clear all FLG_FM_VEILED");
        let frac_cnt = (0..(ns.len as usize))
            .filter(|&i| (mod_flags(ns.mods[i]) & FLG_FRAC) != 0)
            .count();
        assert_eq!(frac_cnt, 2, "Single Reveal must fracture BOTH stacked veils simultaneously");
        legal_actions_with_pools(&ns, &meta, &pr, Some(&pools), &mut acts);
        assert!(
            !acts.iter().any(|a| matches!(
                a.kind,
                ACT_HIDE_35 | ACT_HIDE_50 | ACT_HIDE_S_35 | ACT_ELDRA | ACT_UPGRADE_FM | ACT_FRACTURE
            )),
            "After single Reveal locks FLG_FRAC, NO further Forgemarks/Bloodvials/Fracture may be legal"
        );
    }

    // 3) Essence of Horror respects 2 Fractured suffixes: with 2/3 suffixes Fractured + 1 unfractured (3/3 S full),
    //    Horror needs NO Omen and 100% removes ONLY the 3rd unfractured suffix!
    let st_2frac_s = CraftState::from_slice(&[
        pack_mod(0, FAM_MS, 1, 82, 35, 0),
        pack_mod(1, FAM_ELDRA_S, 1, 65, 0, FLG_FRAC),
        pack_mod(1, FAM_GOOD_RES_T1, 1, 60, 38, FLG_FRAC),
        pack_mod(1, FAM_DEAD_S, 5, 20, 0, 0),
    ]);
    legal_actions_with_pools(&st_2frac_s, &meta, &pr, Some(&pools), &mut acts);
    let horror = *acts
        .iter()
        .find(|a| {
            a.kind == ACT_ESSENCE_RARE
                && action_label_with_pools(&st_2frac_s, a, &meta, &pr, Some(&pools))
                    .contains("Essence of Horror")
        })
        .expect("Essence of Horror must be legal when 2/3 suffixes are fractured and 1/3 is unfractured");
    assert!(
        !horror.grade_perfect,
        "3/3 suffixes full -> Essence of Horror needs NO Dextral Crystallisation Omen"
    );
    transitions(&st_2frac_s, &horror, &meta, &pools, &mut pbuf, &mut pbuf2, &mut trans);
    assert_eq!(trans.len(), 1, "Horror must deterministically replace ONLY the 1 unfractured suffix");
    assert!((trans[0].0 - 1.0).abs() < 1e-9);
    let after_horror = trans[0].1;
    let has_eldra_frac = (0..(after_horror.len as usize)).any(|i| {
        mod_fam(after_horror.mods[i]) == FAM_ELDRA_S && (mod_flags(after_horror.mods[i]) & FLG_FRAC) != 0
    });
    let has_res_frac = (0..(after_horror.len as usize)).any(|i| {
        mod_fam(after_horror.mods[i]) == FAM_GOOD_RES_T1 && (mod_flags(after_horror.mods[i]) & FLG_FRAC) != 0
    });
    let has_horror = (0..(after_horror.len as usize)).any(|i| {
        mod_fam(after_horror.mods[i]) == FAM_HORROR && (mod_flags(after_horror.mods[i]) & FLG_CRAFTED) != 0
    });
    let has_dead_s = (0..(after_horror.len as usize)).any(|i| mod_fam(after_horror.mods[i]) == FAM_DEAD_S);
    assert!(has_eldra_frac && has_res_frac, "Both Fractured suffixes must survive Essence of Horror");
    assert!(has_horror && !has_dead_s, "Dead 3rd unfractured suffix must be replaced by Essence of Horror");
}

#[test]
fn test_regal_transmute_augment_min_ilvl_family_retention_and_combined_weights() {
    // Real Boots (INT) tier breakpoints matching live PoE2 1.0 proof:
    // - Djinn's (T2 Hybrid ES+Stun) is ilvl 63 -> rollable by Perfect Regal (min_ilvl 50), NOT min_ilvl 70!
    // - Athlete's (T1 Life) is ilvl 60 -> retained by Perfect Transmute/Augment (min_ilvl 70) via Family Retention!
    // - Asymmetric Prefix vs Suffix weights (Prefix=4000, Suffix=1000 at i50; Prefix=3000, Suffix=1000 at i70)
    //   verify combined Prefix+Suffix weights (poe2-craftsim side_split=False), NOT hardcoded 0.50!
    let boots_json = r#"{
      "Boots (INT)": {
        "prefix": [
          {"family": "MovementVelocity", "tiers": [
            {"ilvl": 82, "weight": 1000, "weight_known": true, "str": "35% increased Movement Speed", "name": "Hellion's"}
          ]},
          {"family": "DefencesPercentAndStunThreshold", "tiers": [
            {"ilvl": 74, "weight": 1000, "weight_known": true, "str": "(39—42)% increased Energy Shield + +(95—136) to Stun Threshold", "name": "Seraphim's"},
            {"ilvl": 63, "weight": 1000, "weight_known": true, "str": "(33—38)% increased Energy Shield + +(64—94) to Stun Threshold", "name": "Djinn's"}
          ]},
          {"family": "IncreasedLife", "tiers": [
            {"ilvl": 60, "weight": 1000, "weight_known": true, "str": "+(140—159) to maximum Life", "name": "Athlete's"},
            {"ilvl": 30, "weight": 1000, "weight_known": true, "str": "+(70—89) to maximum Life", "name": "Vigorous"}
          ]}
        ],
        "suffix": [
          {"family": "FireResistance", "tiers": [
            {"ilvl": 60, "weight": 1000, "weight_known": true, "str": "+(36—40)% to Fire Resistance", "name": "of Magma"}
          ]}
        ]
      }
    }"#;
    let pdb = crate::poe2db::Poe2Db::load_from_str(boots_json).unwrap();
    let (pools, _) = pdb.build_mod_pools("Boots (INT)", 82);
    let pr = SolverPrices::test_fixture();
    let meta = ItemMeta {
        slot_id: SLOT_BOOTS,
        ilvl: 82,
        sockets: 2,
        base_es: 83,
        ..ItemMeta::default()
    };

    // 1) Verify exact PoE2 1.0 min_ilvl labels in legal-moves outcome_summary
    let normal_txt = "Item Class: Boots\nRarity: Normal\nSekhema Sandals\n--------\nEnergy Shield: 83\nItem Level: 82\n";
    let p_norm = crate::parser::parse_poe2_item(normal_txt, &pdb).unwrap();
    let (st_norm, meta_norm) = crate::parser::state_from_parsed(&p_norm);
    let rep_norm = compute_legal_moves(&p_norm, &st_norm, &meta_norm, &pr, &pools, None);
    let gt = rep_norm.legal_moves.iter().find(|m| m.kind == "TRANSMUTE" && m.name.contains("Greater")).unwrap();
    let pt = rep_norm.legal_moves.iter().find(|m| m.kind == "TRANSMUTE" && m.name.contains("Perfect")).unwrap();
    assert!(gt.outcome_summary.contains("ilvl>=44"), "Greater Transmute must report ilvl>=44, got: {}", gt.outcome_summary);
    assert!(pt.outcome_summary.contains("ilvl>=70"), "Perfect Transmute must report ilvl>=70, got: {}", pt.outcome_summary);

    let magic_txt = concat!(
        "Item Class: Boots\nRarity: Magic\nHellion's Sekhema Sandals\n--------\n",
        "Energy Shield: 83\nItem Level: 82\n--------\n",
        "{ Prefix Modifier \"Hellion's\" (Tier: 1) }\n35% increased Movement Speed\n",
    );
    let p_mag = crate::parser::parse_poe2_item(magic_txt, &pdb).unwrap();
    let (st_mag, meta_mag) = crate::parser::state_from_parsed(&p_mag);
    let rep_mag = compute_legal_moves(&p_mag, &st_mag, &meta_mag, &pr, &pools, None);
    let ga = rep_mag.legal_moves.iter().find(|m| m.kind == "AUGMENT" && m.name.contains("Greater")).unwrap();
    let pa = rep_mag.legal_moves.iter().find(|m| m.kind == "AUGMENT" && m.name.contains("Perfect")).unwrap();
    let gr = rep_mag.legal_moves.iter().find(|m| m.kind == "REGAL" && m.name.contains("Greater")).unwrap();
    let p_reg = rep_mag.legal_moves.iter().find(|m| m.kind == "REGAL" && m.name.contains("Perfect")).unwrap();
    assert!(ga.outcome_summary.contains("ilvl>=44"), "Greater Augment must report ilvl>=44, got: {}", ga.outcome_summary);
    assert!(pa.outcome_summary.contains("ilvl>=70"), "Perfect Augment must report ilvl>=70, got: {}", pa.outcome_summary);
    assert!(gr.outcome_summary.contains("ilvl>=35"), "Greater Regal must report ilvl>=35, got: {}", gr.outcome_summary);
    assert!(p_reg.outcome_summary.contains("ilvl>=50"), "Perfect Regal must report ilvl>=50, got: {}", p_reg.outcome_summary);

    // 2) Verify Family Retention in p70: Athlete's (ilvl 60 < 70) stays in p70 while Vigorous (ilvl 30) is pruned
    let life_p70 = pools.p70.iter().find(|e| mod_fam(e.mod_u64) == FAM_GOOD_LIFE).expect("p70 must retain Athlete's via Family Retention");
    assert_eq!(mod_ilvl(life_p70.mod_u64), 60, "Retained Life tier must be T1 Athlete's (ilvl 60)");
    assert_eq!(life_p70.weight, 1000.0);

    // 3) Verify Perfect Regal (min_ilvl=50) includes Djinn's (ilvl 63) alongside Seraphim's (ilvl 74)
    //    (combined weight for FAM_HYB_STUN in p50 = 2000 vs 1000 in p70!)
    let hyb_p50 = pools.p50.iter().find(|e| mod_fam(e.mod_u64) == FAM_HYB_STUN).expect("p50 has Hybrid ES+Stun");
    let hyb_p70 = pools.p70.iter().find(|e| mod_fam(e.mod_u64) == FAM_HYB_STUN).expect("p70 has Hybrid ES+Stun");
    assert_eq!(hyb_p50.weight, 2000.0, "Perfect Regal (p50) must include BOTH Seraphim's (i74) and Djinn's (i63)");
    assert_eq!(hyb_p70.weight, 1000.0, "Perfect Transmute/Aug (p70) filters Djinn's (i63 < 70) because Seraphim's (i74 >= 70) exists");

    // 4) Verify combined Prefix+Suffix weighting on ACT_REGAL and ACT_TRANSMUTE (matching poe2-craftsim side_split=False)
    let mut pbuf = Vec::new();
    let mut pbuf2 = Vec::new();
    let mut trans = Vec::new();
    // On Hellion's Magic Boots (MovementVelocity blocked), remaining p50 weight = 2000 (Hyb) + 1000 (Life) = 3000; s50 = 1000 -> P(prefix) = 3000/4000 = 0.75!
    let act_preg = Action { kind: ACT_REGAL, grade_perfect: true, target_idx: -1, cost_d: 0.1 };
    transitions(&st_mag, &act_preg, &meta, &pools, &mut pbuf, &mut pbuf2, &mut trans);
    let p_added_prefix: f64 = trans
        .iter()
        .filter(|&&(_, ns)| ns.count_ps().0 == 2)
        .map(|&(p, _)| p)
        .sum();
    assert!(
        (p_added_prefix - 0.75).abs() < 1e-6,
        "Perfect Regal must use combined Prefix+Suffix weights (expected 0.75, not 0.50), got {p_added_prefix}"
    );

    // On Normal Boots, p70 weight = 1000 (MS) + 1000 (Seraphim's) + 1000 (Athlete's) = 3000; s70 = 1000 -> P(prefix) = 3000/4000 = 0.75!
    let act_ptrans = Action { kind: ACT_TRANSMUTE, grade_perfect: true, target_idx: -1, cost_d: 0.05 };
    transitions(&st_norm, &act_ptrans, &meta, &pools, &mut pbuf, &mut pbuf2, &mut trans);
    let p_trans_prefix: f64 = trans
        .iter()
        .filter(|&&(_, ns)| ns.count_ps().0 == 1)
        .map(|&(p, _)| p)
        .sum();
    assert!(
        (p_trans_prefix - 0.75).abs() < 1e-6,
        "Perfect Transmute must use combined Prefix+Suffix weights (expected 0.75, not 0.50), got {p_trans_prefix}"
    );
    assert!(
        trans.iter().any(|&(_, ns)| ns.len == 1 && mod_fam(ns.mods[0]) == FAM_GOOD_LIFE),
        "Perfect Transmute must be able to roll Athlete's (i60) via Family Retention"
    );
}

#[test]
fn test_horror_56pct_es_projection_and_featurize() {
    let pdb = crate::poe2db::Poe2Db::empty();
    // Pain Spur (Luxurious Slippers base 73 ES, 23%+71%=94% ES, 2S + Horror -> 73*(1+0.94+0.56)*1.20 = 219)
    let pain_spur = "Item Class: Boots\nRarity: Rare\nPain Spur\nLuxurious Slippers\n--------\nQuality: +20% (augmented)\nEnergy Shield: 219 (augmented)\n--------\nSockets: S S \n--------\nItem Level: 82\n--------\n56% increased Armour, Evasion and Energy Shield (rune)\n--------\n{ Fractured Prefix Modifier \"Boggart's\" (Tier: 4) }\n23(21-26)% increased Energy Shield\n+25(25-40) to Stun Threshold\n{ Prefix Modifier \"Dauntless\" (Tier: 3) — Energy Shield }\n71(68-79)% increased Energy Shield\n{ Prefix Modifier \"Hellion's\" (Tier: 1) — Speed }\n35% increased Movement Speed\n{ Suffix Modifier \"of Haast\" (Tier: 1) — Elemental, Cold, Resistance }\n+43(41-45)% to Cold Resistance\n{ Crafted Suffix Modifier \"of the Essence\" (Tier: 1) }\n60% increased effect of Socketed Augment Items — Unscalable Value\n--------\nFractured Item";
    let p = crate::parser::parse_poe2_item(pain_spur, &pdb).unwrap();
    let (st, meta) = crate::parser::state_from_parsed(&p);
    assert_eq!(projected_es(&st, &meta, false), 219);
    let feat = build_feature_vec(&st, &meta);
    assert_eq!(feat[0] as i32, 219, "FeaturizeMode::Projected must use +56% (2x Greater Iron w/ Horror), not +36% or +64%");

    // Foe Slippers (Studded Sandals base 58 ES, +53 flat = 111, 100% ES, 2S):
    // w/o Horror (+36%): 111 * 2.36 * 1.20 = 314; w/ Horror (+56%): 111 * 2.56 * 1.20 = 341!
    let foe = "Item Class: Boots\nRarity: Rare\nFoe Slippers\nStudded Sandals\n--------\nEnergy Shield: 222 (augmented)\n--------\nSockets: S S \n--------\nItem Level: 82\n--------\n+40 to maximum Mana (rune)\n+18% to Cold Resistance (rune)\n--------\n{ Prefix Modifier \"Unassailable\" (Tier: 1) — Energy Shield }\n100(92-100)% increased Energy Shield\n{ Prefix Modifier \"Gazelle's\" (Tier: 3) — Speed }\n25% increased Movement Speed\n{ Desecrated Prefix Modifier \"Blazing\" (Tier: 1) — Energy Shield }\n+53(48-60) to maximum Energy Shield\n{ Suffix Modifier \"of Recuperation\" (Tier: 1) — Life }\n20.8(18.1-23) Life Regeneration per second\n{ Suffix Modifier \"of the Kiln\" (Tier: 5) — Elemental, Fire, Resistance }\n+23(21-25)% to Fire Resistance\n{ Suffix Modifier \"of the Walrus\" (Tier: 4) — Elemental, Cold, Resistance }\n+26(26-30)% to Cold Resistance";
    let pf = crate::parser::parse_poe2_item(foe, &pdb).unwrap();
    let (st_f, meta_f) = crate::parser::state_from_parsed(&pf);
    assert_eq!(projected_es(&st_f, &meta_f, false), 314);
    let st_f_sidx = (0..(st_f.len as usize))
        .find(|&i| mod_side(st_f.mods[i]) == 1)
        .unwrap();
    let st_fh = st_f.with_replaced(st_f_sidx, pack_mod(1, FAM_HORROR, 1, 1, 60, FLG_CRAFTED));
    assert_eq!(projected_es(&st_fh, &meta_f, false), 341);
}

#[test]
fn test_poe2_1_0_full_ps_legality_matrix_and_spirit_stride_3p0s() {
    let pr = SolverPrices::test_fixture();
    let meta = ItemMeta {
        slot_id: SLOT_BOOTS,
        base_es: 64,
        ilvl: 82,
        sockets: 2,
        quality: 0,
        ..ItemMeta::default()
    };
    // Include both a Prefix Perfect Essence (Hysteria) and a Suffix Perfect Essence (Horror)
    let mut caps = SlotCapabilities::fallback(SLOT_BOOTS, Some("Boots (INT)"));
    caps.essences.push(EssenceEntry {
        name: "Essence of Hysteria".into(),
        side: 0,
        fam: FAM_GOOD_LIFE,
        tier: 1,
        ilvl: 65,
        val: 80,
        is_greater: false,
        is_perfect: true,
        is_alloy: false,
        mod_text: "+80 to maximum Life".into(),
    });
    let pools = ModPools {
        caps,
        ..ModPools::default()
    };
    let mut acts = Vec::new();
    let mut pbuf = Vec::new();
    let mut pbuf2 = Vec::new();
    let mut trans = Vec::new();

    // 1. 0P/0S empty Rare: no removal/essence/erasure/annul/whittle/fracture/forgemark; Exalt & Rib legal
    let st_0p0s = CraftState::from_slice(&[]);
    legal_actions_with_pools(&st_0p0s, &meta, &pr, Some(&pools), &mut acts);
    assert!(!acts.iter().any(|a| matches!(
        a.kind,
        ACT_ESSENCE_RARE
            | ACT_ERASURE_P
            | ACT_ERASURE_S
            | ACT_ANNUL
            | ACT_WHITTLE_G
            | ACT_WHITTLE_P
            | ACT_FRACTURE
            | ACT_HIDE_35
            | ACT_HIDE_50
            | ACT_HIDE_S_35
            | ACT_ELDRA
            | ACT_CHAOS_1C
    )));
    assert!(acts.iter().any(|a| a.kind == ACT_EXALT_P2));
    assert!(acts.iter().any(|a| a.kind == ACT_EXALT_S2));
    assert!(acts.iter().any(|a| a.kind == ACT_RIB_P));
    assert!(acts.iter().any(|a| a.kind == ACT_RIB_S));

    // 2. 1P/0S Rare: NO Dextral removal/Crystallisation/Erasure_S; NO Fracturing Orb (<4 mods)
    let st_1p0s = CraftState::from_slice(&[pack_mod(0, FAM_DEAD_P, 4, 20, 0, 0)]);
    legal_actions_with_pools(&st_1p0s, &meta, &pr, Some(&pools), &mut acts);
    assert!(!acts.iter().any(|a| a.kind == ACT_ERASURE_S));
    assert!(!acts.iter().any(|a| a.kind == ACT_FRACTURE));
    for a in acts.iter().filter(|a| a.kind == ACT_ESSENCE_RARE) {
        let lbl = action_label_with_pools(&st_1p0s, a, &meta, &pr, Some(&pools));
        assert!(
            !lbl.contains("Dextral Crystallisation") && !lbl.contains("Essence of Horror"),
            "1P/0S must never emit Dextral Crystallisation or Horror suffix removal: {lbl}"
        );
    }

    // 3. Spirit Stride live case: 3P/0S (P=3/3 full, S=0/3 open)
    let st_3p0s = CraftState::from_slice(&[
        pack_mod(0, FAM_FLAT_ES, 1, 65, 50, 0),
        pack_mod(0, FAM_PCT_ES, 1, 65, 92, 0),
        pack_mod(0, FAM_GOOD_MANA, 2, 60, 95, 0),
    ]);
    legal_actions_with_pools(&st_3p0s, &meta, &pr, Some(&pools), &mut acts);
    // Sinistral Necromancy + Preserved Rib MUST be legal on 3P/0S!
    let rib_p = *acts
        .iter()
        .find(|a| a.kind == ACT_RIB_P)
        .expect("Sinistral Necromancy + Preserved Rib MUST be legal on 3P/0S");
    let lbl_p = action_label_with_pools(&st_3p0s, &rib_p, &meta, &pr, Some(&pools));
    assert!(
        lbl_p.contains("Sinistral Necromancy") && lbl_p.contains("Preserved Rib"),
        "3P/0S ACT_RIB_P must require Sinistral Necromancy + Preserved Rib, got: {lbl_p}"
    );
    transitions(&st_3p0s, &rib_p, &meta, &pools, &mut pbuf, &mut pbuf2, &mut trans);
    assert_eq!(trans.len(), 3, "3P/0S Sinistral Rib replaces 1 of 3 prefixes");
    for &(prob, ns) in &trans {
        assert!((prob - 1.0 / 3.0).abs() < 1e-9);
        assert_eq!(ns.count_ps(), (3, 0));
        assert!((0..(ns.len as usize)).any(|i| mod_fam(ns.mods[i]) == FAM_DESEC_VEIL_P));
    }
    // Open Suffix Rib needs NO Omen on 3P/0S
    let rib_s_3p0s = acts.iter().find(|a| a.kind == ACT_RIB_S).expect("3P/0S allows open S Rib");
    assert!(action_label_with_pools(&st_3p0s, rib_s_3p0s, &meta, &pr, Some(&pools)).contains("[NO Omen]"));
    // Prefix Exalt blocked; Suffix Exalt & Exalt2 legal; NO Dextral Crystallisation / Erasure_S; NO Fracture (<4 mods)
    assert!(!acts.iter().any(|a| matches!(a.kind, ACT_EXALT_P | ACT_EXALT_P2 | ACT_ERASURE_S | ACT_FRACTURE)));
    assert!(acts.iter().any(|a| a.kind == ACT_EXALT_S2));
    for a in acts.iter().filter(|a| a.kind == ACT_ESSENCE_RARE) {
        let lbl = action_label_with_pools(&st_3p0s, a, &meta, &pr, Some(&pools));
        assert!(
            !lbl.contains("Dextral Crystallisation") && !lbl.contains("Essence of Horror"),
            "3P/0S (S=0) must never emit Dextral Crystallisation or Horror: {lbl}"
        );
        if lbl.contains("Essence of Hysteria") {
            assert!(lbl.contains("[NO Omen"), "3/3 P full Hysteria needs NO Omen: {lbl}");
        }
    }

    // 4. Symmetric 0P/3S (P=0/3 open, S=3/3 full)
    let st_0p3s = CraftState::from_slice(&[
        pack_mod(1, FAM_GOOD_RES_T1, 1, 65, 44, 0),
        pack_mod(1, FAM_GOOD_RES, 3, 50, 33, 0),
        pack_mod(1, FAM_DEAD_S, 4, 30, 0, 0),
    ]);
    legal_actions_with_pools(&st_0p3s, &meta, &pr, Some(&pools), &mut acts);
    let rib_s = *acts
        .iter()
        .find(|a| a.kind == ACT_RIB_S)
        .expect("Dextral Necromancy + Preserved Rib MUST be legal on 0P/3S");
    let lbl_s = action_label_with_pools(&st_0p3s, &rib_s, &meta, &pr, Some(&pools));
    assert!(lbl_s.contains("Dextral Necromancy") && lbl_s.contains("Preserved Rib"));
    transitions(&st_0p3s, &rib_s, &meta, &pools, &mut pbuf, &mut pbuf2, &mut trans);
    assert_eq!(trans.len(), 3, "0P/3S Dextral Rib replaces 1 of 3 suffixes");
    for &(prob, ns) in &trans {
        assert!((prob - 1.0 / 3.0).abs() < 1e-9);
        assert_eq!(ns.count_ps(), (0, 3));
        assert!((0..(ns.len as usize)).any(|i| mod_fam(ns.mods[i]) == FAM_DESEC_VEIL));
    }
    assert!(!acts.iter().any(|a| matches!(a.kind, ACT_EXALT_S | ACT_EXALT_S2 | ACT_ERASURE_P | ACT_FRACTURE)));
    assert!(acts.iter().any(|a| a.kind == ACT_EXALT_P2));
    for a in acts.iter().filter(|a| a.kind == ACT_ESSENCE_RARE) {
        let lbl = action_label_with_pools(&st_0p3s, a, &meta, &pr, Some(&pools));
        assert!(
            !lbl.contains("Sinistral Crystallisation") && !lbl.contains("Essence of Hysteria"),
            "0P/3S (P=0) must never emit Sinistral Crystallisation or Hysteria: {lbl}"
        );
        if lbl.contains("Essence of Horror") {
            assert!(lbl.contains("[NO Omen"), "3/3 S full Horror needs NO Omen: {lbl}");
        }
    }

    // 5. 3P/2S and 2P/3S: Greater Exaltation (2x) MUST be blocked when only 1 open slot remains; Fracture IS legal (>=4 mods)
    let st_3p2s = CraftState::from_slice(&[
        pack_mod(0, FAM_FLAT_ES, 1, 65, 50, 0),
        pack_mod(0, FAM_PCT_ES, 1, 65, 92, 0),
        pack_mod(0, FAM_GOOD_MANA, 2, 60, 95, 0),
        pack_mod(1, FAM_GOOD_RES_T1, 1, 65, 44, 0),
        pack_mod(1, FAM_DEAD_S, 4, 30, 0, 0),
    ]);
    legal_actions_with_pools(&st_3p2s, &meta, &pr, Some(&pools), &mut acts);
    assert!(!acts.iter().any(|a| matches!(a.kind, ACT_EXALT_P | ACT_EXALT_P2 | ACT_EXALT_S2)));
    assert!(acts.iter().any(|a| a.kind == ACT_EXALT_S));
    assert!(acts.iter().any(|a| a.kind == ACT_RIB_P));
    assert!(acts.iter().any(|a| a.kind == ACT_RIB_S));
    assert!(acts.iter().any(|a| a.kind == ACT_FRACTURE));

    let st_2p3s = CraftState::from_slice(&[
        pack_mod(0, FAM_FLAT_ES, 1, 65, 50, 0),
        pack_mod(0, FAM_GOOD_MANA, 2, 60, 95, 0),
        pack_mod(1, FAM_GOOD_RES_T1, 1, 65, 44, 0),
        pack_mod(1, FAM_GOOD_RES, 3, 50, 33, 0),
        pack_mod(1, FAM_DEAD_S, 4, 30, 0, 0),
    ]);
    legal_actions_with_pools(&st_2p3s, &meta, &pr, Some(&pools), &mut acts);
    assert!(!acts.iter().any(|a| matches!(a.kind, ACT_EXALT_S | ACT_EXALT_S2 | ACT_EXALT_P2)));
    assert!(acts.iter().any(|a| a.kind == ACT_EXALT_P));
    assert!(acts.iter().any(|a| a.kind == ACT_RIB_P));
    assert!(acts.iter().any(|a| a.kind == ACT_RIB_S));
    assert!(acts.iter().any(|a| a.kind == ACT_FRACTURE));

    // 6. All-fractured prefix side (3P frac / 0S): ACT_RIB_P, Prefix Essences, Forgemarks, Bloodvials, Fracture all blocked!
    let st_3pfrac_0s = CraftState::from_slice(&[
        pack_mod(0, FAM_FLAT_ES, 1, 65, 50, FLG_FRAC),
        pack_mod(0, FAM_PCT_ES, 1, 65, 92, FLG_FRAC),
        pack_mod(0, FAM_GOOD_MANA, 2, 60, 95, FLG_FRAC),
    ]);
    legal_actions_with_pools(&st_3pfrac_0s, &meta, &pr, Some(&pools), &mut acts);
    assert!(!acts.iter().any(|a| matches!(
        a.kind,
        ACT_RIB_P | ACT_ESSENCE_RARE | ACT_HIDE_35 | ACT_HIDE_50 | ACT_HIDE_S_35 | ACT_ELDRA | ACT_FRACTURE | ACT_UPGRADE_FM
    )));
    assert!(acts.iter().any(|a| a.kind == ACT_RIB_S), "open S still allows Desecrate Suffix");

    // 7. Crafted-cap-hit & Desecrated-hit on 3P/3S: blocks Essences and Desecration
    let st_cap_desec = CraftState::from_slice(&[
        pack_mod(0, FAM_FLAT_ES, 1, 65, 50, FLG_DESEC),
        pack_mod(0, FAM_PCT_ES, 1, 65, 92, 0),
        pack_mod(0, FAM_MS, 1, 82, 35, 0),
        pack_mod(1, FAM_GOOD_RES_T1, 1, 65, 44, 0),
        pack_mod(1, FAM_DEAD_S, 4, 30, 0, 0),
        pack_mod(1, FAM_HORROR, 1, 1, 60, FLG_CRAFTED),
    ]);
    legal_actions_with_pools(&st_cap_desec, &meta, &pr, Some(&pools), &mut acts);
    assert!(!acts.iter().any(|a| matches!(a.kind, ACT_ESSENCE_RARE | ACT_RIB_P | ACT_RIB_S)));
    // Forgemark must NEVER target FLG_DESEC prefix
    assert!(!acts.iter().any(|a| matches!(a.kind, ACT_HIDE_35 | ACT_HIDE_50)));

    // 8. Corrupted item: ONLY STOP legal
    let mut corr_meta = meta;
    corr_meta.corrupted = true;
    legal_actions_with_pools(&st_3p0s, &corr_meta, &pr, Some(&pools), &mut acts);
    assert_eq!(acts.len(), 1);
    assert_eq!(acts[0].kind, ACT_STOP);
}

#[test]
fn test_preserved_rib_3choice_without_replacement_boots_prefix() {
    let json = r#"{
      "Boots (INT)": {
        "prefix": [
          {"family": "IncreasedLife", "tiers": [{"ilvl": 60, "weight": 9000, "weight_known": true, "str": "+(140—159) to maximum Life", "name": "Athlete's"}]},
          {"family": "IncreasedMana", "tiers": [{"ilvl": 60, "weight": 9000, "weight_known": true, "str": "+(105—124) to maximum Mana", "name": "Cobalt"}]},
          {"family": "BaseLocalDefences", "tiers": [{"ilvl": 54, "weight": 7000, "weight_known": true, "str": "+(48—60) to maximum Energy Shield", "name": "Blazing"}]},
          {"family": "DefencesPercent", "tiers": [{"ilvl": 65, "weight": 7000, "weight_known": true, "str": "(92—100)% increased Energy Shield", "name": "Unassailable"}]},
          {"family": "DefencesPercentAndStunThreshold", "tiers": [{"ilvl": 74, "weight": 6000, "weight_known": true, "str": "(39—42)% increased Energy Shield+(95—136) to Stun Threshold", "name": "Seraphim's"}]},
          {"family": "MovementVelocity", "tiers": [{"ilvl": 82, "weight": 6000, "weight_known": true, "str": "35% increased Movement Speed", "name": "Hellion's"}]}
        ],
        "suffix": [
          {"family": "FireResistance", "tiers": [{"ilvl": 65, "weight": 1000, "weight_known": true, "str": "+(41—45)% to Fire Resistance", "name": "of Tzteosh"}]}
        ],
        "desecrated_prefix": [],
        "desecrated_suffix": []
      }
    }"#;
    let pdb = crate::poe2db::Poe2Db::load_from_str(json).unwrap();
    let (pools, _) = pdb.build_mod_pools("Boots (INT)", 82);
    let meta = ItemMeta {
        slot_id: SLOT_BOOTS,
        base_es: 58,
        ilvl: 82,
        sockets: 2,
        quality: 20,
        ..ItemMeta::default()
    };
    // Block MovementVelocity + Hybrid ES -> ONLY 4 families remain: Flat ES, %ES, Life, Mana!
    let st = CraftState::from_slice(&[
        pack_mod(0, FAM_MS, 1, 82, 35, 0),
        pack_mod(0, FAM_HYB_STUN, 1, 74, 41, 0),
    ]);
    let blk = st.prefix_blocked_mask();
    let (norm_fams, abyss_cnt) = pools.unveil_pool_counts(0, blk, 82);
    assert_eq!(norm_fams, 4);
    assert_eq!(abyss_cnt, 0);

    let mut outs = Vec::new();
    pools.unveil_outcomes(0, blk, &meta, false, &mut outs);
    let p_es: f64 = outs
        .iter()
        .filter(|&&(_, tok)| matches!(mod_fam(tok), FAM_FLAT_ES | FAM_PCT_ES))
        .map(|&(p, _)| p)
        .sum();
    assert!(
        (p_es - 1.0).abs() < 1e-6,
        "With MS + Hybrid blocked, 3 distinct choices from 4 families MUST guarantee 100% Flat ES or %ES, got {p_es}"
    );
}

#[test]
fn test_foe_slippers_dead_mod_priority_protects_25ms_and_fire_res() {
    let pdb = crate::poe2db::Poe2Db::empty();
    let pr = SolverPrices::test_fixture();
    let foe = "Item Class: Boots\nRarity: Rare\nFoe Slippers\nStudded Sandals\n--------\nEnergy Shield: 222 (augmented)\n--------\nSockets: S S \n--------\nItem Level: 82\n--------\n{ Prefix Modifier \"Unassailable\" (Tier: 1) — Energy Shield }\n100(92-100)% increased Energy Shield\n{ Prefix Modifier \"Gazelle's\" (Tier: 3) — Speed }\n25% increased Movement Speed\n{ Desecrated Prefix Modifier \"Blazing\" (Tier: 1) — Energy Shield }\n+53(48-60) to maximum Energy Shield\n{ Suffix Modifier \"of Recuperation\" (Tier: 1) — Life }\n20.8(18.1-23) Life Regeneration per second\n{ Suffix Modifier \"of the Kiln\" (Tier: 5) — Elemental, Fire, Resistance }\n+23(21-25)% to Fire Resistance\n{ Suffix Modifier \"of the Walrus\" (Tier: 4) — Elemental, Cold, Resistance }\n+26(26-30)% to Cold Resistance";
    let parsed = crate::parser::parse_poe2_item(foe, &pdb).unwrap();
    let (st, meta) = crate::parser::state_from_parsed(&parsed);

    // 1) 25% MS (T3) must be KEEP -> NO ACT_HIDE_35 / ACT_HIDE_50 offered on Prefixes!
    let mut acts = Vec::new();
    legal_actions(&st, &meta, &pr, &mut acts);
    assert!(
        !acts.iter().any(|a| matches!(a.kind, ACT_HIDE_35 | ACT_HIDE_50)),
        "25% MS + T1 100% ES + T1 Flat ES must NEVER offer prefix Incurable Hide!"
    );

    // 2) Suffix Forgemark / Eldra MUST target 20.8 Life Regen (FAM_DEAD_S), NEVER +23% Fire Res (T5)!
    let hide_s = acts
        .iter()
        .find(|a| a.kind == ACT_HIDE_S_35)
        .expect("should offer suffix Incurable Hide on Life Regen");
    let tgt_mod = st.mods[hide_s.target_idx as usize];
    assert_eq!(
        mod_fam(tgt_mod),
        FAM_DEAD_S,
        "Incurable Hide must target Life Regen (FAM_DEAD_S), never Fire Res!"
    );
}

#[test]
fn test_unified_risk_config_tie_breaker_prefers_rib_within_tie_band_without_doom_pace_hack() {
    let risk = SolverRiskConfig::default();
    let cpd = 22.5;
    let mk = |kind: &str, ev_d: f64| RawRankedLine {
        action: kind.to_string(),
        kind: kind.to_string(),
        cost_d: 0.05,
        ev_d,
        floor_ev_d: None,
        gain_d: ev_d - 6.0,
        exp_total_spend_d: None,
        std_d: None,
        outcomes: Vec::new(),
        target_mods: Vec::new(),
        unveil_picks: Vec::new(),
        unveil_pick_hint: None,
    };

    // Case 1: Exact tie (8.23d vs 8.23d) on Fractured=false, Desecrated=false -> RIB_S wins over HIDE_35.
    let mut lines = vec![mk("HIDE_35", 8.23), mk("RIB_S", 8.23), mk("ELDRA", 7.87)];
    sort_ranked_lines_with_tie_break(&mut lines, true, risk, cpd);
    assert_eq!(lines[0].kind, "RIB_S");

    // Case 2: Within unified tie_band (~0.025d at 22.5 c/d) -> RIB_S wins over HIDE_35.
    let mut lines = vec![mk("HIDE_35", 8.25), mk("RIB_S", 8.23), mk("HIDE_S_35", 8.24)];
    sort_ranked_lines_with_tie_break(&mut lines, true, risk, cpd);
    assert_eq!(lines[0].kind, "RIB_S");

    // Case 3: Gap > tie_band (0.04d > 0.025d) -> NO Doom Pace hack, higher EV HIDE_35 keeps #1!
    let mut lines = vec![mk("HIDE_35", 8.25), mk("RIB_S", 8.21)];
    sort_ranked_lines_with_tie_break(&mut lines, true, risk, cpd);
    assert_eq!(lines[0].kind, "HIDE_35");

    // Case 4: Already Fractured or Desecrated (root_unfrac_undesec = false) -> HIDE_35 beats RIB_S on exact tie.
    let mut lines = vec![mk("RIB_S", 8.23), mk("HIDE_35", 8.23)];
    sort_ranked_lines_with_tie_break(&mut lines, false, risk, cpd);
    assert_eq!(lines[0].kind, "HIDE_35");
}

fn boots_i82_meta() -> ItemMeta {
    ItemMeta {
        slot_id: SLOT_BOOTS,
        ilvl: 82,
        base_es: 62,
        sockets: 2,
        ..ItemMeta::default()
    }
}

#[test]
fn test_wave2_ilvl_hard_gates_and_bones() {
    let pr = SolverPrices::test_fixture();
    let mut acts = Vec::new();

    // 1. Normal item ilvl gates: Greater Transmute >= 44, Perfect Transmute >= 70
    let norm = CraftState::empty().with_rarity(RARITY_NORMAL);
    let mut meta = boots_i82_meta();
    meta.ilvl = 30;
    legal_actions(&norm, &meta, &pr, &mut acts);
    assert!(
        !acts.iter().any(|a| a.kind == ACT_TRANSMUTE),
        "ilvl 30 Normal must block Greater (44) and Perfect (70) Transmute"
    );
    assert!(acts.iter().any(|a| a.kind == ACT_ALCHEMY), "Alchemy legal at ilvl 30");

    meta.ilvl = 50;
    legal_actions(&norm, &meta, &pr, &mut acts);
    assert!(acts.iter().any(|a| a.kind == ACT_TRANSMUTE && !a.grade_perfect));
    assert!(!acts.iter().any(|a| a.kind == ACT_TRANSMUTE && a.grade_perfect));

    meta.ilvl = 70;
    legal_actions(&norm, &meta, &pr, &mut acts);
    assert!(acts.iter().any(|a| a.kind == ACT_TRANSMUTE && a.grade_perfect));

    // 2. Magic 1-mod item ilvl gates: Greater Augment >= 44, Perfect Augment >= 70,
    //    Greater Regal >= 35, Perfect Regal >= 50, Orb of Alchemy legal on Magic!
    let magic1 = CraftState::empty()
        .as_magic()
        .with_added(pack_mod(0, FAM_MS, 1, 82, 35, 0));
    meta.ilvl = 43;
    legal_actions(&magic1, &meta, &pr, &mut acts);
    assert!(!acts.iter().any(|a| a.kind == ACT_AUGMENT), "ilvl 43 blocks Greater Augment (44)");
    assert!(acts.iter().any(|a| a.kind == ACT_REGAL && !a.grade_perfect), "ilvl 43 allows Greater Regal (35)");
    assert!(!acts.iter().any(|a| a.kind == ACT_REGAL && a.grade_perfect), "ilvl 43 blocks Perfect Regal (50)");
    assert!(acts.iter().any(|a| a.kind == ACT_ALCHEMY), "Orb of Alchemy must be legal on Magic");

    meta.ilvl = 69;
    legal_actions(&magic1, &meta, &pr, &mut acts);
    assert!(acts.iter().any(|a| a.kind == ACT_AUGMENT && !a.grade_perfect));
    assert!(!acts.iter().any(|a| a.kind == ACT_AUGMENT && a.grade_perfect));
    assert!(acts.iter().any(|a| a.kind == ACT_REGAL && a.grade_perfect));

    // 3. Rare ilvl gates: Ancient Rib >= 40, Gnawed Rib <= 64, Scarlet Hide <= 64, Hide35 >= 35, Hide50 >= 50
    let rare = CraftState::empty()
        .with_added(pack_mod(0, FAM_DEAD_P, 4, 20, 0, 0))
        .with_added(pack_mod(1, FAM_DEAD_S, 4, 20, 0, 0));
    meta.ilvl = 30;
    legal_actions(&rare, &meta, &pr, &mut acts);
    assert!(acts.iter().any(|a| a.kind == ACT_HIDE_1), "Scarlet Hide legal at ilvl 30");
    assert!(acts.iter().any(|a| a.kind == ACT_HIDE_S_1), "Suffix Scarlet Hide legal at ilvl 30");
    assert!(!acts.iter().any(|a| matches!(a.kind, ACT_HIDE_35 | ACT_HIDE_50 | ACT_HIDE_S_35 | ACT_HIDE_S_50)));
    assert!(!acts.iter().any(|a| matches!(a.kind, ACT_ANCIENT_RIB_P | ACT_ANCIENT_RIB_S)), "Ancient Rib blocked < 40");
    assert!(acts.iter().any(|a| a.kind == ACT_GNAWED_RIB_P), "Gnawed Rib legal <= 64");
    assert!(!acts.iter().any(|a| matches!(a.kind, ACT_EXALT_P | ACT_EXALT_S)), "Greater Exalt blocked < 35");

    meta.ilvl = 64;
    legal_actions(&rare, &meta, &pr, &mut acts);
    assert!(acts.iter().any(|a| a.kind == ACT_HIDE_1), "Scarlet Hide legal at ilvl 64");
    assert!(acts.iter().any(|a| a.kind == ACT_HIDE_S_1), "Suffix Scarlet Hide legal at ilvl 64");
    assert!(acts.iter().any(|a| a.kind == ACT_ANCIENT_RIB_P), "Ancient Rib legal at ilvl 64");
    assert!(acts.iter().any(|a| a.kind == ACT_GNAWED_RIB_P), "Gnawed Rib legal at ilvl 64");
    assert!(acts.iter().any(|a| a.kind == ACT_HIDE_S_50), "Suffix Undying Hide legal at ilvl 64");

    meta.ilvl = 65;
    legal_actions(&rare, &meta, &pr, &mut acts);
    assert!(!acts.iter().any(|a| matches!(a.kind, ACT_HIDE_1 | ACT_HIDE_S_1)), "Scarlet Hide blocked >= 65");
    assert!(acts.iter().any(|a| a.kind == ACT_HIDE_35), "Incurable Hide legal at ilvl 65");
    assert!(acts.iter().any(|a| a.kind == ACT_ANCIENT_RIB_P), "Ancient Rib legal at ilvl 65");
    assert!(!acts.iter().any(|a| matches!(a.kind, ACT_GNAWED_RIB_P | ACT_GNAWED_RIB_S)), "Gnawed Rib blocked >= 65");

    // 4. Ancient Rib unveil applies min_ilvl = 40 (Family Retention)
    let pools = ModPools {
        p0: vec![
            PoolEntry { weight: 1000.0, mod_u64: pack_mod(0, FAM_MS, 5, 10, 10, 0), catalyst_mask: 0, group_id: 1 },
            PoolEntry { weight: 1000.0, mod_u64: pack_mod(0, FAM_MS, 1, 82, 35, 0), catalyst_mask: 0, group_id: 1 },
            PoolEntry { weight: 1000.0, mod_u64: pack_mod(0, FAM_FLAT_ES, 6, 12, 15, 0), catalyst_mask: 0, group_id: 2 },
            PoolEntry { weight: 1000.0, mod_u64: pack_mod(0, FAM_FLAT_ES, 1, 54, 54, 0), catalyst_mask: 0, group_id: 2 },
        ],
        p40: vec![
            PoolEntry { weight: 1000.0, mod_u64: pack_mod(0, FAM_MS, 1, 82, 35, 0), catalyst_mask: 0, group_id: 1 },
            PoolEntry { weight: 1000.0, mod_u64: pack_mod(0, FAM_FLAT_ES, 1, 54, 54, 0), catalyst_mask: 0, group_id: 2 },
        ],
        ..ModPools::default()
    };
    let mut pbuf = Vec::new();
    pools.unveil_outcomes_with_opts(0, 0, &[], &boots_i82_meta(), false, 40, None, &mut pbuf);
    assert!(
        pbuf.iter().all(|&(_, tok)| mod_ilvl(tok) >= 40),
        "Ancient Rib unveil must only roll p40 (min_ilvl=40) tiers!"
    );

    // 5. Preserved Cranium legal on Jewels
    let jmeta = ItemMeta {
        slot_id: SLOT_JEWEL,
        ilvl: 80,
        ..boots_i82_meta()
    };
    let jst = CraftState::empty()
        .with_added(pack_mod(0, FAM_DEAD_P, 1, 40, 0, 0))
        .with_added(pack_mod(1, FAM_DEAD_S, 1, 40, 0, 0));
    legal_actions(&jst, &jmeta, &pr, &mut acts);
    assert!(
        acts.iter().any(|a| a.kind == ACT_RIB_P),
        "Preserved Cranium must be legal on Jewels"
    );
}

#[test]
fn test_wave2_resistance_fluxes_and_targeted_annulment() {
    let pr = SolverPrices::test_fixture();
    let pools = ModPools::default();
    let mut acts = Vec::new();

    // 1. Void Flux legal when >= 1 explicit Ele Res and 0 explicit Chaos Res (even on Amethyst Ring!)
    let mut ring_meta = ItemMeta {
        slot_id: SLOT_RING,
        ilvl: 82,
        explicit_ele_mask: (1 << 0) | (1 << 4), // Fire Res explicit & unfractured
        ..boots_i82_meta()
    };
    let st_fire = CraftState::empty()
        .with_added(pack_mod(0, FAM_FLAT_ES, 1, 60, 50, 0))
        .with_added(pack_mod(1, FAM_GOOD_RES_T1, 1, 82, 43, 0));
    legal_actions(&st_fire, &ring_meta, &pr, &mut acts);
    assert!(acts.iter().any(|a| a.kind == ACT_VOID_FLUX), "Void Flux must be legal with explicit Fire Res and no explicit Chaos Res");
    assert!(!acts.iter().any(|a| a.kind == ACT_BLAZING_FLUX), "Blazing Flux blocked when Fire Res already present");
    assert!(acts.iter().any(|a| a.kind == ACT_CHILLING_FLUX), "Chilling Flux legal when Fire present & Cold absent");
    assert!(acts.iter().any(|a| a.kind == ACT_CRACKLING_FLUX), "Crackling Flux legal when Fire present & Light absent");

    // Verify Void Flux transition produces same-tier Chaos Res (T1 -> 25%)
    let vf = acts.iter().find(|a| a.kind == ACT_VOID_FLUX).copied().unwrap();
    let mut pbuf = Vec::new();
    let mut pbuf2 = Vec::new();
    let mut trans = Vec::new();
    transitions(&st_fire, &vf, &ring_meta, &pools, &mut pbuf, &mut pbuf2, &mut trans);
    assert_eq!(trans.len(), 1);
    let (_, ns) = trans[0];
    let chaos_mod = (0..ns.len as usize)
        .map(|i| ns.mods[i])
        .find(|&m| mod_fam(m) == FAM_GOOD_CHAOS_RES)
        .expect("Void Flux must produce Chaos Resistance");
    assert_eq!(mod_tier(chaos_mod), 1, "Void Flux must preserve exact tier T1");
    assert_eq!(mod_val(chaos_mod), 25, "T1 Chaos Res midpoint is 25%");

    // Adding explicit Chaos Res blocks Void Flux
    let st_with_chaos = st_fire.with_added(pack_mod(1, FAM_GOOD_CHAOS_RES, 2, 65, 21, 0));
    legal_actions(&st_with_chaos, &ring_meta, &pr, &mut acts);
    assert!(!acts.iter().any(|a| a.kind == ACT_VOID_FLUX), "Explicit Chaos Res must block Void Flux");

    // Crafted/Fractured Ele Res is NOT eligible for Void Flux
    ring_meta.explicit_ele_mask = 0;
    let st_crafted_res = CraftState::empty()
        .with_added(pack_mod(1, FAM_GOOD_RES_T1, 1, 82, 43, FLG_CRAFTED));
    legal_actions(&st_crafted_res, &ring_meta, &pr, &mut acts);
    assert!(!acts.iter().any(|a| a.kind == ACT_VOID_FLUX), "Crafted Ele Res must not enable Void Flux");

    // 2. Omen of Sinistral & Dextral Annulment on Rare & Magic (respecting FLG_FRAC)
    let st_ann = CraftState::empty()
        .with_added(pack_mod(0, FAM_MS, 1, 82, 35, FLG_FRAC))
        .with_added(pack_mod(0, FAM_DEAD_P, 3, 40, 0, 0))
        .with_added(pack_mod(1, FAM_DEAD_S, 3, 40, 0, 0));
    let bmeta = boots_i82_meta();
    legal_actions(&st_ann, &bmeta, &pr, &mut acts);
    let ann_p = acts.iter().find(|a| a.kind == ACT_ANNUL_P).copied().expect("Sinistral Annulment legal");
    let ann_s = acts.iter().find(|a| a.kind == ACT_ANNUL_S).copied().expect("Dextral Annulment legal");

    transitions(&st_ann, &ann_p, &bmeta, &pools, &mut pbuf, &mut pbuf2, &mut trans);
    assert_eq!(trans.len(), 1, "Only 1 unfractured prefix removable");
    assert!(trans[0].1.count_ps() == (1, 1), "Sinistral Annulment removes unfractured prefix only");
    assert!((0..trans[0].1.len as usize).any(|i| mod_fam(trans[0].1.mods[i]) == FAM_MS), "Fractured MS preserved");

    transitions(&st_ann, &ann_s, &bmeta, &pools, &mut pbuf, &mut pbuf2, &mut trans);
    assert_eq!(trans.len(), 1);
    assert!(trans[0].1.count_ps() == (2, 0), "Dextral Annulment removes suffix only");

    // Also legal on Magic
    let st_magic = CraftState::empty()
        .as_magic()
        .with_added(pack_mod(0, FAM_MS, 1, 82, 35, 0))
        .with_added(pack_mod(1, FAM_DEAD_S, 3, 40, 0, 0));
    legal_actions(&st_magic, &bmeta, &pr, &mut acts);
    assert!(acts.iter().any(|a| a.kind == ACT_ANNUL_P));
    assert!(acts.iter().any(|a| a.kind == ACT_ANNUL_S));
}

#[test]
fn test_wave2_abyssal_lord_omens_and_bloodvials_and_core_rules() {
    let pr = SolverPrices::test_fixture();
    let pools = ModPools::default();
    let mut acts = Vec::new();
    let base_rare = CraftState::empty()
        .with_added(pack_mod(0, FAM_DEAD_P, 3, 40, 0, 0))
        .with_added(pack_mod(1, FAM_DEAD_S, 3, 40, 0, 0));

    // 1. Abyssal Lord Omens (Sovereign / Liege / Blackblooded): strictly Weapons, Quivers & Jewellery ONLY!
    let dummy_parsed = crate::parser::parse_poe2_item(
        "Item Class: Boots\nRarity: Rare\nTest Boot\nStudded Sandals\n--------\nSockets: S S\n--------\nItem Level: 82\n--------\n+50 to maximum Mana\n+100 to Stun Threshold",
        &crate::poe2db::Poe2Db::empty(),
    )
    .unwrap();
    for &armour_slot in &[SLOT_BOOTS, SLOT_HELMET, SLOT_BODY, SLOT_GLOVES, SLOT_FOCUS, SLOT_SHIELD] {
        let meta = ItemMeta { slot_id: armour_slot, ilvl: 82, ..boots_i82_meta() };
        legal_actions(&base_rare, &meta, &pr, &mut acts);
        assert!(
            !acts.iter().any(|a| a.kind == ACT_LORD_DESEC),
            "Abyssal Lord Omens MUST be blocked on Armour/Focus/Shield slot_id={armour_slot}"
        );
        let rep = compute_legal_moves(&dummy_parsed, &base_rare, &meta, &pr, &pools, None);
        assert!(
            rep.illegal_reasons
                .iter()
                .any(|r| r.category.contains("Sovereign") && r.reason.contains("Weapons")),
            "compute_legal_moves must explicitly explain Abyssal Lord Omen armour exclusion for slot_id={armour_slot}"
        );
    }
    for &ok_slot in &[SLOT_RING, SLOT_AMULET, SLOT_BELT, SLOT_QUIVER, SLOT_BOW, SLOT_WAND] {
        let meta = ItemMeta { slot_id: ok_slot, ilvl: 82, ..boots_i82_meta() };
        legal_actions(&base_rare, &meta, &pr, &mut acts);
        assert!(
            acts.iter().any(|a| a.kind == ACT_LORD_DESEC),
            "Abyssal Lord Omens must be legal on Weapons/Quivers/Jewellery slot_id={ok_slot}"
        );
    }

    // 2. Bloodvial slot accuracy (PoE2 1.0.1 Mods.datc64 Domain=30):
    //    Eldra = Armour + Focus/Shield/Buckler (ilvl >= 65, NOT Belt/Ring/Amulet/Weapon/Quiver);
    //    Komaki = Weapons incl. Sceptre, Crossbow, Quarterstaff, Spear, Talisman & Trap (0 Domain=30 mods on Quiver/Axe/Claw/Flail);
    //    Amulet supports BOTH Rithva (!grade_perfect) AND Sevira (grade_perfect = true).
    for &no_bm_slot in &[SLOT_QUIVER, SLOT_JEWEL] {
        let meta = ItemMeta { slot_id: no_bm_slot, ilvl: 82, ..boots_i82_meta() };
        legal_actions(&base_rare, &meta, &pr, &mut acts);
        assert!(
            !acts.iter().any(|a| a.kind == ACT_ELDRA),
            "Bloodvials must be blocked on slot_id={no_bm_slot}"
        );
    }
    for &komaki_wep_slot in &[SLOT_SCEPTRE, SLOT_CROSSBOW, SLOT_QUARTERSTAFF, SLOT_SPEAR] {
        let meta = ItemMeta { slot_id: komaki_wep_slot, ilvl: 82, ..boots_i82_meta() };
        legal_actions(&base_rare, &meta, &pr, &mut acts);
        assert!(
            acts.iter().any(|a| a.kind == ACT_ELDRA && !a.grade_perfect),
            "PoE2 1.0.1 Mods.datc64 Domain=30 enables Bloodvial of Komaki on weapon slot_id={komaki_wep_slot} at ilvl 65+"
        );
    }
    for &offhand_eldra_slot in &[SLOT_FOCUS, SLOT_SHIELD] {
        let meta64 = ItemMeta { slot_id: offhand_eldra_slot, ilvl: 64, ..boots_i82_meta() };
        legal_actions(&base_rare, &meta64, &pr, &mut acts);
        assert!(
            !acts.iter().any(|a| a.kind == ACT_ELDRA),
            "Bloodvial of Eldra must be blocked at ilvl 64 on slot_id={offhand_eldra_slot}"
        );
        let meta65 = ItemMeta { slot_id: offhand_eldra_slot, ilvl: 65, ..boots_i82_meta() };
        legal_actions(&base_rare, &meta65, &pr, &mut acts);
        assert!(
            acts.iter().any(|a| a.kind == ACT_ELDRA && !a.grade_perfect),
            "PoE2 1.0.1 unlocked Bloodvial of Eldra at ilvl 65+ on slot_id={offhand_eldra_slot}"
        );
        assert!(
            !acts.iter().any(|a| a.kind == ACT_ELDRA && a.grade_perfect),
            "Bloodvial of Sevira must NOT be offered on Focus/Shield slot_id={offhand_eldra_slot}"
        );
    }
    let amu_meta = ItemMeta { slot_id: SLOT_AMULET, ilvl: 82, ..boots_i82_meta() };
    legal_actions(&base_rare, &amu_meta, &pr, &mut acts);
    assert!(acts.iter().any(|a| a.kind == ACT_ELDRA && !a.grade_perfect), "Amulet offers Bloodvial of Rithva");
    assert!(acts.iter().any(|a| a.kind == ACT_ELDRA && a.grade_perfect), "Amulet offers Bloodvial of Sevira");

    // Max 1 Bloodmark per item: once a Bloodmark veil is pending, no second Bloodvial allowed!
    let st_has_bm = CraftState::empty()
        .with_added(pack_mod(0, FAM_DEAD_P, 3, 40, 0, 0))
        .with_added(pack_mod(1, FAM_ELDRA_VEIL, 0, 65, 0, FLG_FM_VEILED))
        .with_added(pack_mod(1, FAM_DEAD_S, 3, 40, 0, 0));
    legal_actions(&st_has_bm, &amu_meta, &pr, &mut acts);
    assert!(!acts.iter().any(|a| a.kind == ACT_ELDRA), "Max 1 Bloodmark per item");

    // 3. Sanguar (ACT_UPGRADE_FM) IS multi-stackable with pending FM veil (only blocked when Fractured!)
    let st_veiled_t2 = CraftState::empty()
        .with_added(pack_mod(0, FAM_HIDE35_VEIL, 0, 35, 0, FLG_FM_VEILED))
        .with_added(pack_mod(0, FAM_FLAT_ES, 2, 30, 44, 0))
        .with_added(pack_mod(1, FAM_DEAD_S, 3, 25, 0, 0));
    let meta_i35 = ItemMeta { ilvl: 35, ..boots_i82_meta() };
    legal_actions(&st_veiled_t2, &meta_i35, &pr, &mut acts);
    assert!(
        acts.iter().any(|a| a.kind == ACT_UPGRADE_FM),
        "Sanguar upgrade must be multi-stackable while FLG_FM_VEILED (before Reveal)"
    );

    // 4. Fracturing Orb requires >= 4 FRACTURABLE (non-desecrated, non-veiled) mods!
    let st_3norm_1desec = CraftState::empty()
        .with_added(pack_mod(0, FAM_MS, 1, 82, 35, 0))
        .with_added(pack_mod(0, FAM_FLAT_ES, 1, 54, 52, 0))
        .with_added(pack_mod(0, FAM_PCT_ES, 1, 70, 95, FLG_DESEC))
        .with_added(pack_mod(1, FAM_GOOD_RES_T1, 1, 82, 43, 0));
    let bmeta = boots_i82_meta();
    legal_actions(&st_3norm_1desec, &bmeta, &pr, &mut acts);
    assert!(
        !acts.iter().any(|a| a.kind == ACT_FRACTURE),
        "3 normal + 1 desecrated = only 3 fracturable mods -> Fracturing Orb MUST be blocked!"
    );
    let st_4norm_1desec = st_3norm_1desec.with_added(pack_mod(1, FAM_GOOD_INT, 1, 74, 32, 0));
    legal_actions(&st_4norm_1desec, &bmeta, &pr, &mut acts);
    assert!(
        acts.iter().any(|a| a.kind == ACT_FRACTURE),
        "4 normal + 1 desecrated = 4 fracturable mods -> Fracturing Orb LEGAL!"
    );

    // 5. Orb of Alchemy on Magic WIPES non-fractured Magic mods -> 4-mod Rare
    let magic_35ms = CraftState::empty()
        .as_magic()
        .with_added(pack_mod(0, FAM_MS, 1, 82, 35, 0));
    let alch = Action { kind: ACT_ALCHEMY, grade_perfect: false, target_idx: -1, cost_d: 0.005 };
    let mut pbuf = Vec::new();
    let mut pbuf2 = Vec::new();
    let mut trans = Vec::new();
    let simple_pools = ModPools {
        p0: vec![PoolEntry { weight: 1000.0, mod_u64: pack_mod(0, FAM_DEAD_P, 4, 20, 0, 0), catalyst_mask: 0, group_id: 1 }],
        s0: vec![PoolEntry { weight: 1000.0, mod_u64: pack_mod(1, FAM_DEAD_S, 4, 20, 0, 0), catalyst_mask: 0, group_id: 2 }],
        ..ModPools::default()
    };
    transitions(&magic_35ms, &alch, &bmeta, &simple_pools, &mut pbuf, &mut pbuf2, &mut trans);
    assert!(!trans.is_empty());
    assert!(
        trans.iter().all(|&(_, ns)| ns.is_rare() && (0..ns.len as usize).all(|i| mod_fam(ns.mods[i]) != FAM_MS)),
        "Orb of Alchemy on unfractured Magic must wipe existing Magic mods and produce fresh Rare"
    );

    // 6. Sinistral Erasure replacement can roll on opposite open side
    let st_2p1s = CraftState::empty()
        .with_added(pack_mod(0, FAM_DEAD_P, 4, 20, 0, 0))
        .with_added(pack_mod(0, FAM_GOOD_MANA, 2, 50, 90, 0))
        .with_added(pack_mod(1, FAM_DEAD_S, 4, 20, 0, 0));
    let era_p = Action { kind: ACT_ERASURE_P, grade_perfect: false, target_idx: -1, cost_d: 1.0 };
    let era_pools = ModPools {
        p35: vec![PoolEntry { weight: 1000.0, mod_u64: pack_mod(0, FAM_FLAT_ES, 2, 46, 44, 0), catalyst_mask: 0, group_id: 1 }],
        s35: vec![PoolEntry { weight: 1000.0, mod_u64: pack_mod(1, FAM_GOOD_INT, 2, 60, 28, 0), catalyst_mask: 0, group_id: 2 }],
        ..ModPools::default()
    };
    transitions(&st_2p1s, &era_p, &bmeta, &era_pools, &mut pbuf, &mut pbuf2, &mut trans);
    assert!(
        trans.iter().any(|&(_, ns)| ns.count_ps() == (1, 2)),
        "Sinistral Erasure removes a Prefix and can roll replacement onto open Suffix side!"
    );

    // 7. CATALYST_20Q_WEIGHT_MULT == 5.0 and zero removed omens in labels
    assert!((CATALYST_20Q_WEIGHT_MULT - 5.0).abs() < 1e-9);
    let _ = pools;
    let removed_names = [
        "Greater Annulment",
        "Sinistral Alchemy",
        "Dextral Alchemy",
        "Coronation",
        "Homogenising",
        "Omen of Corruption",
        "Recombinator",
    ];
    legal_actions(&st_4norm_1desec, &bmeta, &pr, &mut acts);
    for a in &acts {
        let lbl = action_label(&st_4norm_1desec, a, &bmeta, &pr);
        for bad in &removed_names {
            assert!(!lbl.contains(bad), "Removed PoE2 omen/mechanic leaked into action label: {lbl}");
        }
    }
}

#[test]
fn test_wave2_d6_d10_d11b_d13_depth_parity_and_chaos_floor() {
    let pr = SolverPrices::test_fixture();
    let bmeta = boots_i82_meta();
    let mut acts = Vec::new();

    // D6: Unfractured 25% MS low-ES (<250) boots MUST allow ACT_CHAOS_1C; >=250 ES blocks it
    let low_es_25ms = CraftState::empty()
        .with_added(pack_mod(0, FAM_MS, 3, 46, 25, 0))
        .with_added(pack_mod(0, FAM_DEAD_P, 4, 20, 0, 0))
        .with_added(pack_mod(0, FAM_GOOD_MANA, 3, 40, 80, 0))
        .with_added(pack_mod(1, FAM_DEAD_S, 4, 20, 0, 0));
    assert!(projected_es(&low_es_25ms, &bmeta, false) < 250);
    legal_actions(&low_es_25ms, &bmeta, &pr, &mut acts);
    assert!(
        acts.iter().any(|a| a.kind == ACT_CHAOS_1C),
        "D6: 25% MS low-ES (<250) unfractured boots must allow 1c Chaos"
    );

    let hi_es_25ms = CraftState::empty()
        .with_added(pack_mod(0, FAM_MS, 3, 46, 25, 0))
        .with_added(pack_mod(0, FAM_FLAT_ES, 1, 54, 55, 0))
        .with_added(pack_mod(0, FAM_PCT_ES, 1, 70, 98, 0))
        .with_added(pack_mod(1, FAM_DEAD_S, 4, 20, 0, 0));
    assert!(projected_es(&hi_es_25ms, &bmeta, false) >= 250);
    legal_actions(&hi_es_25ms, &bmeta, &pr, &mut acts);
    assert!(
        !acts.iter().any(|a| a.kind == ACT_CHAOS_1C),
        "D6: 25% MS high-ES (>=250) boots must block 1c Chaos"
    );

    // D10: Repeatable exact undiscounted optimal-stopping EV beats single-step EV when rare jackpot exists on cheap Chaos spam
    let outcomes = vec![(0.05, 20.0), (0.95, 0.30)];
    let single_ev = 0.05 * 20.0 + 0.95 * 0.30 - 0.005;
    let bellman = chaos_spam_bellman_ev(&outcomes, 0.005, 1.0 / 22.5, single_ev);
    assert!(
        bellman > single_ev + 5.0,
        "D10: Bellman 1c Chaos continuation ({bellman:.2}d) must exceed 1-step EV ({single_ev:.2}d)"
    );

    // D11b/D13: Shared recommended_search_depth bumps 3 -> 4 on clean unfrac/undesec 3P/3S & 3P/2S,
    //           and stays at 3 once fractured/desecrated/veiled!
    let clean_3p3s = CraftState::empty()
        .with_added(pack_mod(0, FAM_MS, 1, 82, 35, 0))
        .with_added(pack_mod(0, FAM_PCT_ES, 5, 30, 54, 0))
        .with_added(pack_mod(0, FAM_DEAD_P, 4, 20, 0, 0))
        .with_added(pack_mod(1, FAM_GOOD_INT, 1, 74, 33, 0))
        .with_added(pack_mod(1, FAM_DEAD_S, 4, 20, 0, 0))
        .with_added(pack_mod(1, FAM_GOOD_RES, 3, 50, 32, 0));
    assert_eq!(recommended_search_depth(&clean_3p3s, &bmeta, DEFAULT_SOLVE_DEPTH), 4);

    let frac_3p3s = clean_3p3s.with_replaced(0, clean_3p3s.mods[0] | (FLG_FRAC as u64));
    assert_eq!(recommended_search_depth(&frac_3p3s, &bmeta, DEFAULT_SOLVE_DEPTH), 3);

    let desec_3p3s = clean_3p3s.with_replaced(1, clean_3p3s.mods[1] | (FLG_DESEC as u64));
    assert_eq!(recommended_search_depth(&desec_3p3s, &bmeta, DEFAULT_SOLVE_DEPTH), 3);
}

#[test]
fn test_blood_anthem_stacks_second_incurable_hide_onto_t5_lightning_res() {
    let pdb = crate::poe2db::Poe2Db::empty();
    let pr = SolverPrices::test_fixture();
    let blood_anthem = concat!(
        "Item Class: Foci\n",
        "Rarity: Rare\n",
        "Blood Anthem\n",
        "Sacred Focus\n",
        "--------\n",
        "Quality: +20% (augmented)\n",
        "Energy Shield: 392 (augmented)\n",
        "--------\n",
        "Sockets: S \n",
        "--------\n",
        "Item Level: 82\n",
        "--------\n",
        "18% increased Armour, Evasion and Energy Shield (rune)\n",
        "--------\n",
        "{ Prefix Modifier \"Indomitable\" (Tier: 2) — Energy Shield }\n",
        "90(80-91)% increased Energy Shield\n",
        "{ Prefix Modifier \"Scintillating\" (Tier: 2) — Energy Shield }\n",
        "+76(74-80) to maximum Energy Shield\n",
        "{ Desecrated Prefix Modifier \"Amanamu's\" (Tier: 1) — Minion, Gem }\n",
        "+1 to Level of all Minion Skills\n",
        "{ Suffix Modifier \"of the Thunderhead\" (Tier: 5) — Elemental, Lightning, Resistance }\n",
        "+23(21-25)% to Lightning Resistance\n",
        "{ Suffix Modifier \"of Suffusion\" (Tier: 1) — Energy Shield }\n",
        "24(24-27)% increased Energy Shield Recharge Rate\n",
        "{ Suffix Modifier \"of the Skilled\" (Tier: 2) }\n",
        "30% reduced Attribute Requirements\n",
    );
    let parsed = crate::parser::parse_poe2_item(blood_anthem, &pdb).unwrap();
    let (st, meta) = crate::parser::state_from_parsed(&parsed);
    let (pools, _) = pdb.build_mod_pools(&parsed.slot_key, meta.ilvl);

    // Step 1 (Priority 0): 1st Incurable Hide MUST target dead suffix `30% reduced Attribute Requirements`
    let mut acts = Vec::new();
    legal_actions_with_pools(&st, &meta, &pr, Some(&pools), &mut acts);
    let hide1 = *acts
        .iter()
        .find(|a| a.kind == ACT_HIDE_S_35)
        .expect("1st suffix Incurable Hide must be legal");
    assert_eq!(
        mod_fam(st.mods[hide1.target_idx as usize]),
        FAM_DEAD_S,
        "Priority 0: 1st Incurable Hide must target dead Attr Req, NEVER T5 Light Res!"
    );

    // Apply 1st Incurable Hide -> 1 pending Forgemark veil, NO dead suffix left
    let mut pb1 = Vec::new();
    let mut pb2 = Vec::new();
    let mut tr = Vec::new();
    transitions(&st, &hide1, &meta, &pools, &mut pb1, &mut pb2, &mut tr);
    assert_eq!(tr.len(), 1);
    let st1 = tr[0].1;

    // Step 2 (Priority 1 fallback): with NO dead suffix left, 2nd Incurable Hide MUST be legal
    // targeting weak T5 `+23% Lightning Res`, while T1 `24% ES Recharge` remains untouched!
    legal_actions_with_pools(&st1, &meta, &pr, Some(&pools), &mut acts);
    let hide2 = *acts
        .iter()
        .find(|a| a.kind == ACT_HIDE_S_35)
        .expect("2nd stacked suffix Incurable Hide onto T5 Light Res must be legal before Reveal");
    let tgt2 = st1.mods[hide2.target_idx as usize];
    assert_eq!(
        mod_fam(tgt2),
        FAM_GOOD_RES,
        "Priority 1 fallback: 2nd Incurable Hide must target T5 +23% Lightning Res"
    );
    assert!(mod_tier(tgt2) >= 4, "2nd Hide target must be weak T4/T5+");

    // Apply 2nd Incurable Hide -> 2 pending veils; T1 ES Recharge MUST NOT be offered for a 3rd Hide!
    transitions(&st1, &hide2, &meta, &pools, &mut pb1, &mut pb2, &mut tr);
    assert_eq!(tr.len(), 1);
    let st2 = tr[0].1;
    legal_actions_with_pools(&st2, &meta, &pr, Some(&pools), &mut acts);
    assert!(
        !acts.iter().any(|a| a.kind == ACT_HIDE_S_35),
        "T1 24% ES Recharge must NEVER be eligible for a 3rd Incurable Hide"
    );
    let unveil = *acts
        .iter()
        .find(|a| a.kind == ACT_UNVEIL_FM)
        .expect("ACT_UNVEIL_FM must be legal with 2 stacked Forgemark veils");
    transitions(&st2, &unveil, &meta, &pools, &mut pb1, &mut pb2, &mut tr);
    assert!(!tr.is_empty(), "Revealing 2 stacked Forgemark veils must produce outcomes");
    for &(_, post_st) in &tr {
        let frac_s = (0..(post_st.len as usize))
            .filter(|&i| {
                mod_side(post_st.mods[i]) == 1 && (mod_flags(post_st.mods[i]) & FLG_FRAC) != 0
            })
            .count();
        assert_eq!(
            frac_s, 2,
            "Revealing 2 stacked Forgemark veils must lock BOTH suffixes as Fractured"
        );
    }
}

#[test]
fn sorrow_jack_hybrid_es_exact_and_whittling_erasure_stack() {
    let mini_db = r#"{
      "Body Armour (INT)": {
        "prefix": [
          {"family": "BaseLocalDefences", "tiers": [
            {"name": "Resplendent", "ilvl": 79, "weight": 1000, "str": "+(91-96) to maximum Energy Shield"},
            {"name": "Incandescent", "ilvl": 70, "weight": 1000, "str": "+(77-90) to maximum Energy Shield"}
          ]},
          {"family": "DefencesPercent", "tiers": [
            {"name": "Unfaltering", "ilvl": 75, "weight": 1000, "str": "(101-110)% increased Energy Shield"},
            {"name": "Unassailable", "ilvl": 65, "weight": 1000, "str": "(92-100)% increased Energy Shield"},
            {"name": "Indomitable", "ilvl": 60, "weight": 1000, "str": "(80-91)% increased Energy Shield"},
            {"name": "Dauntless", "ilvl": 54, "weight": 1000, "str": "(68-79)% increased Energy Shield"}
          ]},
          {"family": "BaseLocalDefencesAndDefencePercent", "tiers": [
            {"name": "Divine", "ilvl": 78, "weight": 1000, "str": "+(26-30) to maximum Energy Shield + (39-42)% increased Energy Shield"},
            {"name": "Archon's", "ilvl": 60, "weight": 1000, "str": "+(21-25) to maximum Energy Shield + (33-38)% increased Energy Shield"}
          ]},
          {"family": "BaseSpirit", "tiers": [
            {"name": "Queen's", "ilvl": 78, "weight": 100, "str": "+(58-61) to Spirit"},
            {"name": "Countess'", "ilvl": 54, "weight": 500, "str": "+(47-50) to Spirit"}
          ]}
        ],
        "suffix": [
          {"family": "FireResistance", "tiers": [
            {"name": "of Magma", "ilvl": 71, "weight": 1000, "str": "+(36-40)% to Fire Resistance"}
          ]},
          {"family": "ColdResistance", "tiers": [
            {"name": "of the Polar Bear", "ilvl": 60, "weight": 1000, "str": "+(31-35)% to Cold Resistance"}
          ]},
          {"family": "LightningResistance", "tiers": [
            {"name": "of the Lightning", "ilvl": 71, "weight": 1000, "str": "+(36-40)% to Lightning Resistance"}
          ]},
          {"family": "StunThreshold", "tiers": [
            {"name": "of Obsidian Skin", "ilvl": 72, "weight": 800, "str": "+(254-304) to Stun Threshold"}
          ]},
          {"family": "ReducedAilmentDuration", "tiers": [
            {"name": "of the Panacea", "ilvl": 64, "weight": 500, "str": "(55-51)% reduced Poison Duration on you"}
          ]},
          {"family": "LifeRegeneration", "tiers": [
            {"name": "of the Troll", "ilvl": 35, "weight": 1000, "str": "(9.1-13) Life Regeneration per second"}
          ]},
          {"family": "EnergyShieldRegeneration", "tiers": [
            {"name": "of Ardour", "ilvl": 66, "weight": 1000, "str": "(20-23)% increased Energy Shield Recharge Rate"}
          ]}
        ]
      }
    }"#;
    let db = crate::poe2db::Poe2Db::load_from_str(mini_db).expect("mini poe2db parses cleanly");
    let pr = SolverPrices::test_fixture();

    // 1. Sorrow Jack START (3S Q+28% Vile Robe, 60% runes already in, Frac Archon's +22/38%,
    //    Exp P1 +94 Flat, Desec P4 Dauntless 79% ES ilvl 54, Craft S3 Cold Res ilvl 60):
    //    - Projected ES must preserve Q+28%, 60% runes, AND BOTH +22 flat & 38% ES -> EXACT 1018 ES!
    //    - Omen of Whittling MUST be legal targeting Desecrated P4 79% ES (ilvl 54)!
    //    - Masterwork Rune Arbitrage warning MUST NOT fire since 60% Perfect Iron runes are already socketed!
    let sorrow_txt = "\
Item Class: Body Armours
Rarity: Rare
Sorrow Jack
Vile Robe
--------
Quality: +28% (augmented)
Energy Shield: 1018 (augmented)
--------
Requires: Level 65, 121 Int
--------
Sockets: S S S
--------
Item Level: 80
--------
60% increased Armour, Evasion and Energy Shield (rune)
--------
{ Fractured Prefix Modifier \"Archon's\" (Tier: 2) — Energy Shield }
+22(21-25) to maximum Energy Shield
38(33-38)% increased Energy Shield
{ Prefix Modifier \"Resplendent\" (Tier: 1) — Energy Shield }
+94(91-96) to maximum Energy Shield
{ Desecrated Prefix Modifier \"Dauntless\" (Tier: 4) — Energy Shield }
79(68-79)% increased Energy Shield
{ Fractured Suffix Modifier \"of the Troll\" (Tier: 6) — Life }
12(9.1-13) Life Regeneration per second
{ Suffix Modifier \"of the Lightning\" (Tier: 2) — Elemental, Lightning, Resistance }
+36(36-40)% to Lightning Resistance
{ Crafted Suffix Modifier \"of the Polar Bear\" (Tier: 3) — Elemental, Cold, Resistance }
+32(31-35)% to Cold Resistance
--------
Fractured Item";
    let parsed = crate::parser::parse_poe2_item(sorrow_txt, &db).unwrap();
    let (st, meta) = crate::parser::state_from_parsed(&parsed);
    assert_eq!(
        projected_es(&st, &meta, false),
        1018,
        "Sorrow Jack projected ES must match observed 1018 ES (keeping Q28, 60% runes, AND Archon's 38% ES!)"
    );
    let (pools, _) = db.build_mod_pools("Body Armour (INT)", 80);
    let mut acts = Vec::new();
    legal_actions_with_pools(&st, &meta, &pr, Some(&pools), &mut acts);
    assert!(
        acts.iter().any(|a| a.kind == ACT_WHITTLE_G),
        "Omen of Whittling must be offered to upgrade Desecrated P4 79% ES (ilvl 54) on Sorrow Jack!"
    );
    let warns = crate::parser::build_item_warnings("Body Armour (INT)", &st, &meta, 1018, 1018, &pr, 0);
    assert!(
        !warns.iter().any(|w| w.contains("MASTERWORK RUNE ARBITRAGE")),
        "Masterwork warning must not fire when 3x Perfect Iron (60%) runes are already socketed!"
    );

    // 2. Apocalypse Wrap pre-Whittling+Dextral-Erasure:
    //    Prefix Countess' Spirit (i54) is LOWER ilvl than ALL 3 Suffixes (Poison i64, Fire i71, Stun i72)!
    //    Stacked `ACT_WHITTLE_ERASURE_S` (Whittling + Dextral Erasure + Perfect Chaos) MUST be legal
    //    and MUST remove ONLY Poison Duration (i64) while 100% preserving Spirit (i54) and Fire Res (i71)!
    let apoc_txt = "\
Item Class: Body Armours
Rarity: Rare
Apocalypse Wrap
Vile Robe
--------
Quality: +26% (augmented)
Energy Shield: 881 (augmented)
--------
Requires: Level 65, 121 Int
--------
Sockets: S S S
--------
Item Level: 80
--------
60% increased Armour, Evasion and Energy Shield (rune)
--------
{ Fractured Prefix Modifier \"Resplendent\" (Tier: 1) — Energy Shield }
+91(91-96) to maximum Energy Shield
{ Prefix Modifier \"Unfaltering\" (Tier: 1) — Energy Shield }
107(101-110)% increased Energy Shield
{ Desecrated Prefix Modifier \"Countess'\" (Tier: 4) }
+47(47-50) to Spirit
{ Suffix Modifier \"of Obsidian Skin\" (Tier: 1) }
+278(254-304) to Stun Threshold
{ Suffix Modifier \"of the Panacea\" (Tier: 2) — Chaos, Ailment }
53(55-51)% reduced Poison Duration on you
{ Suffix Modifier \"of Magma\" (Tier: 2) — Elemental, Fire, Resistance }
+37(36-40)% to Fire Resistance
--------
Fractured Item";
    let ap_parsed = crate::parser::parse_poe2_item(apoc_txt, &db).unwrap();
    let (ap_st, ap_meta) = crate::parser::state_from_parsed(&ap_parsed);
    assert_eq!(projected_es(&ap_st, &ap_meta, false), 881);
    legal_actions_with_pools(&ap_st, &ap_meta, &pr, Some(&pools), &mut acts);
    let we_s = *acts
        .iter()
        .find(|a| a.kind == ACT_WHITTLE_ERASURE_S && a.grade_perfect)
        .expect("Stacked Whittling + Dextral Erasure + Perfect Chaos must be legal when Spirit (i54) < Poison (i64)!");
    let mut pb1 = Vec::new();
    let mut pb2 = Vec::new();
    let mut tr = Vec::new();
    transitions(&ap_st, &we_s, &ap_meta, &pools, &mut pb1, &mut pb2, &mut tr);
    assert!(!tr.is_empty(), "Whittling + Dextral Erasure must emit suffix replacement outcomes");
    for &(_, post) in &tr {
        let has_spirit = (0..(post.len as usize)).any(|i| mod_fam(post.mods[i]) == FAM_GOOD_SPIRIT);
        let has_fire = (0..(post.len as usize))
            .any(|i| matches!(mod_fam(post.mods[i]), FAM_GOOD_RES | FAM_GOOD_RES_T1));
        assert!(has_spirit, "Whittling + Dextral Erasure must 100% preserve +47 Spirit (i54) Prefix!");
        assert!(has_fire, "Whittling + Dextral Erasure must 100% preserve +37% Fire Res (i71) Suffix!");
    }
}

#[test]
fn prune_states_top_k_preserves_rare_chase_jackpot_with_exact_probability() {
    let frac_spirit = pack_mod(0, FAM_GOOD_SPIRIT, 1, 54, 50, FLG_FRAC);
    let plus3_spell_st = CraftState::from_slice(&[
        frac_spirit,
        pack_mod(1, FAM_SPELL_LVL, 1, 75, 3, 0),
    ]);
    let t1_es_st = CraftState::from_slice(&[
        frac_spirit,
        pack_mod(0, FAM_FLAT_ES, 1, 80, 85, 0),
    ]);

    // 1 rare 0.4% +3 Spell jackpot + 1 T1 Flat ES chase (1.6%) + 18 higher-prob non-chase states (98.0%)
    let mut states: Vec<(f64, CraftState)> = Vec::with_capacity(20);
    states.push((0.004, plus3_spell_st));
    states.push((0.016, t1_es_st));
    let reg_probs = [
        0.10, 0.09, 0.08, 0.075, 0.07, 0.065, 0.06, 0.055, 0.05, 0.048,
        0.045, 0.042, 0.04, 0.038, 0.035, 0.032, 0.03, 0.025,
    ];
    let reg_sum: f64 = reg_probs.iter().sum();
    assert!((reg_sum - 0.980).abs() < 1e-12);
    for (idx, &rp) in reg_probs.iter().enumerate() {
        let dead_tok = pack_mod(1, FAM_GOOD_RES, 3, 40 + (idx as u8), 20 + (idx as u16), 0);
        states.push((rp, CraftState::from_slice(&[frac_spirit, dead_tok])));
    }
    let in_tot: f64 = states.iter().map(|&(p, _)| p).sum();
    assert!((in_tot - 1.0).abs() < 1e-12);

    prune_states_top_k(&mut states, 8);
    assert_eq!(states.len(), 8);

    let out_tot: f64 = states.iter().map(|&(p, _)| p).sum();
    assert!(
        (out_tot - 1.0).abs() < 1e-9,
        "Pruned probabilities must sum to 1.0, got {out_tot}"
    );

    let spell_p = states
        .iter()
        .find(|&&(_, s)| s == plus3_spell_st)
        .map(|&(p, _)| p)
        .expect("0.4% +3 Spell chase jackpot must survive max_k=8 pruning");
    assert!(
        (spell_p - 0.004).abs() < 1e-9,
        "+3 Spell jackpot probability must remain EXACTLY 0.004 (never inflated!), got {spell_p}"
    );

    let es_p = states
        .iter()
        .find(|&&(_, s)| s == t1_es_st)
        .map(|&(p, _)| p)
        .expect("T1 Flat ES chase state must survive max_k=8 pruning");
    assert!(
        (es_p - 0.016).abs() < 1e-9,
        "T1 Flat ES probability must remain EXACTLY 0.016, got {es_p}"
    );

    // Kept non-chase states must absorb ONLY the dropped tail mass (summing to 0.980)
    let kept_reg_tot: f64 = states
        .iter()
        .filter(|&&(_, s)| s != plus3_spell_st && s != t1_es_st)
        .map(|&(p, _)| p)
        .sum();
    assert!(
        (kept_reg_tot - 0.980).abs() < 1e-9,
        "Kept non-chase states must sum to 0.980, got {kept_reg_tot}"
    );

    // Fallback check: when ALL states are chase, standard renormalization sums to 1.0 cleanly
    let mut all_chase: Vec<(f64, CraftState)> = (0..10)
        .map(|i| {
            let tok = pack_mod(1, FAM_SPELL_LVL, 1, 70 + (i as u8), 3, 0);
            (0.10, CraftState::from_slice(&[tok]))
        })
        .collect();
    prune_states_top_k(&mut all_chase, 4);
    assert_eq!(all_chase.len(), 4);
    let all_chase_tot: f64 = all_chase.iter().map(|&(p, _)| p).sum();
    assert!((all_chase_tot - 1.0).abs() < 1e-9);
}

#[test]
fn chaos_orb_on_fractured_spirit_amulet_preserves_plus3_skill_outcomes() {
    let amulet_json = r#"{
      "Amulet": {
        "prefix": [
          {"family": "IncreasedLife", "tiers": [
            {"ilvl": 60, "weight": 3000, "weight_known": true, "str": "+(140—159) to maximum Life", "name": "Athlete's"},
            {"ilvl": 30, "weight": 6000, "weight_known": true, "str": "+(70—89) to maximum Life", "name": "Virile"}
          ]},
          {"family": "IncreasedMana", "tiers": [
            {"ilvl": 82, "weight": 4000, "weight_known": true, "str": "+(180—189) to maximum Mana", "name": "Zaffre"},
            {"ilvl": 30, "weight": 9000, "weight_known": true, "str": "+(80—99) to maximum Mana", "name": "Azure"}
          ]},
          {"family": "IncreasedEnergyShield", "tiers": [
            {"ilvl": 80, "weight": 1000, "weight_known": true, "str": "+(80—89) to maximum Energy Shield", "name": "Resplendent"},
            {"ilvl": 40, "weight": 5000, "weight_known": true, "str": "+(40—49) to maximum Energy Shield", "name": "Glittering"}
          ]},
          {"family": "EnergyShieldPercent", "tiers": [
            {"ilvl": 75, "weight": 1000, "weight_known": true, "str": "(45—50)% increased maximum Energy Shield", "name": "Unfaltering"},
            {"ilvl": 40, "weight": 5000, "weight_known": true, "str": "(25—30)% increased maximum Energy Shield", "name": "Dauntless"}
          ]},
          {"family": "IncreasedPhysicalDamageReductionRatingPercent", "tiers": [
            {"ilvl": 75, "weight": 3500, "weight_known": true, "str": "(45—50)% increased Armour", "name": "Impenetrable"},
            {"ilvl": 35, "weight": 3500, "weight_known": true, "str": "(25—30)% increased Armour", "name": "Sturdy"}
          ]},
          {"family": "EvasionRatingPercent", "tiers": [
            {"ilvl": 77, "weight": 3500, "weight_known": true, "str": "(45—50)% increased Evasion Rating", "name": "Mirage's"},
            {"ilvl": 35, "weight": 3500, "weight_known": true, "str": "(25—30)% increased Evasion Rating", "name": "Fleet"}
          ]},
          {"family": "IncreasedAccuracy", "tiers": [
            {"ilvl": 67, "weight": 3000, "weight_known": true, "str": "+(347—450) to Accuracy Rating", "name": "Falcon's"},
            {"ilvl": 30, "weight": 3000, "weight_known": true, "str": "+(120—180) to Accuracy Rating", "name": "Hawk's"}
          ]},
          {"family": "ItemFoundRarityIncreasePrefix", "tiers": [
            {"ilvl": 47, "weight": 1000, "weight_known": true, "str": "(16—19)% increased Rarity of Items found", "name": "Dragon's"},
            {"ilvl": 29, "weight": 2000, "weight_known": true, "str": "(12—15)% increased Rarity of Items found", "name": "Magpie's"}
          ]},
          {"family": "BaseSpirit", "tiers": [
            {"ilvl": 54, "weight": 400, "weight_known": true, "str": "+(47—50) to Spirit", "name": "Countess'"},
            {"ilvl": 35, "weight": 2000, "weight_known": true, "str": "+(35—39) to Spirit", "name": "Baroness'"}
          ]},
          {"family": "SpellDamage", "tiers": [
            {"ilvl": 75, "weight": 3000, "weight_known": true, "str": "(39—45)% increased Spell Damage", "name": "Runic"},
            {"ilvl": 35, "weight": 3000, "weight_known": true, "str": "(20—26)% increased Spell Damage", "name": "Glyphic"}
          ]}
        ],
        "suffix": [
          {"family": "Strength", "tiers": [
            {"ilvl": 74, "weight": 4000, "weight_known": true, "str": "+(31—33) to Strength", "name": "of the Gods"},
            {"ilvl": 30, "weight": 4000, "weight_known": true, "str": "+(15—20) to Strength", "name": "of the Brute"}
          ]},
          {"family": "Dexterity", "tiers": [
            {"ilvl": 74, "weight": 4000, "weight_known": true, "str": "+(31—33) to Dexterity", "name": "of the Wind"},
            {"ilvl": 30, "weight": 4000, "weight_known": true, "str": "+(15—20) to Dexterity", "name": "of the Lynx"}
          ]},
          {"family": "Intelligence", "tiers": [
            {"ilvl": 74, "weight": 4000, "weight_known": true, "str": "+(31—33) to Intelligence", "name": "of the Genius"},
            {"ilvl": 30, "weight": 4000, "weight_known": true, "str": "+(15—20) to Intelligence", "name": "of the Student"}
          ]},
          {"family": "AllAttributes", "tiers": [
            {"ilvl": 82, "weight": 3600, "weight_known": true, "str": "+(23—24) to all Attributes", "name": "of the Heavens"},
            {"ilvl": 35, "weight": 3600, "weight_known": true, "str": "+(10—14) to all Attributes", "name": "of the Comet"}
          ]},
          {"family": "FireResistance", "tiers": [
            {"ilvl": 82, "weight": 4000, "weight_known": true, "str": "+(41—45)% to Fire Resistance", "name": "of the Volcano"},
            {"ilvl": 35, "weight": 4000, "weight_known": true, "str": "+(20—25)% to Fire Resistance", "name": "of the Furnace"}
          ]},
          {"family": "ColdResistance", "tiers": [
            {"ilvl": 82, "weight": 4000, "weight_known": true, "str": "+(41—45)% to Cold Resistance", "name": "of the Yeti"},
            {"ilvl": 35, "weight": 4000, "weight_known": true, "str": "+(20—25)% to Cold Resistance", "name": "of the Seal"}
          ]},
          {"family": "LightningResistance", "tiers": [
            {"ilvl": 82, "weight": 4000, "weight_known": true, "str": "+(41—45)% to Lightning Resistance", "name": "of the Tempest"},
            {"ilvl": 35, "weight": 4000, "weight_known": true, "str": "+(20—25)% to Lightning Resistance", "name": "of the Storm"}
          ]},
          {"family": "ChaosResistance", "tiers": [
            {"ilvl": 81, "weight": 750, "weight_known": true, "str": "+(24—27)% to Chaos Resistance", "name": "of Bameth"},
            {"ilvl": 44, "weight": 750, "weight_known": true, "str": "+(12—15)% to Chaos Resistance", "name": "of Exile"}
          ]},
          {"family": "LifeRegeneration", "tiers": [
            {"ilvl": 75, "weight": 5000, "weight_known": true, "str": "(29.1—33) Life Regeneration per second", "name": "of the Troll"},
            {"ilvl": 30, "weight": 5000, "weight_known": true, "str": "(9.1—13) Life Regeneration per second", "name": "of the Newt"}
          ]},
          {"family": "ManaRegeneration", "tiers": [
            {"ilvl": 79, "weight": 3000, "weight_known": true, "str": "(60—69)% increased Mana Regeneration Rate", "name": "of Nirvana"},
            {"ilvl": 30, "weight": 3000, "weight_known": true, "str": "(30—39)% increased Mana Regeneration Rate", "name": "of Excitement"}
          ]},
          {"family": "ItemFoundRarityIncrease", "tiers": [
            {"ilvl": 40, "weight": 1000, "weight_known": true, "str": "(15—18)% increased Rarity of Items found", "name": "of Excavation"},
            {"ilvl": 24, "weight": 2000, "weight_known": true, "str": "(11—14)% increased Rarity of Items found", "name": "of Archaeology"}
          ]},
          {"family": "IncreasedCastSpeed", "tiers": [
            {"ilvl": 66, "weight": 2400, "weight_known": true, "str": "(21—24)% increased Cast Speed", "name": "of Finesse"},
            {"ilvl": 35, "weight": 2400, "weight_known": true, "str": "(15—16)% increased Cast Speed", "name": "of Legerdemain"}
          ]},
          {"family": "IncreaseSocketedGemLevel", "tiers": [
            {"ilvl": 75, "weight": 100, "weight_known": true, "str": "+3 to Level of all Spell Skills", "name": "of the Archmage"},
            {"ilvl": 75, "weight": 100, "weight_known": true, "str": "+3 to Level of all Minion Skills", "name": "of the Necromancer"},
            {"ilvl": 75, "weight": 100, "weight_known": true, "str": "+3 to Level of all Melee Skills", "name": "of the Champion"},
            {"ilvl": 75, "weight": 100, "weight_known": true, "str": "+3 to Level of all Projectile Skills", "name": "of the Marksman"},
            {"ilvl": 41, "weight": 250, "weight_known": true, "str": "+2 to Level of all Spell Skills", "name": "of the Mage"},
            {"ilvl": 41, "weight": 250, "weight_known": true, "str": "+2 to Level of all Minion Skills", "name": "of the Summoner"},
            {"ilvl": 41, "weight": 250, "weight_known": true, "str": "+2 to Level of all Melee Skills", "name": "of the Fighter"},
            {"ilvl": 41, "weight": 250, "weight_known": true, "str": "+2 to Level of all Projectile Skills", "name": "of the Archer"},
            {"ilvl": 10, "weight": 500, "weight_known": true, "str": "+1 to Level of all Spell Skills", "name": "of the Apprentice"},
            {"ilvl": 5, "weight": 500, "weight_known": true, "str": "+1 to Level of all Minion Skills", "name": "of the Acolyte"},
            {"ilvl": 5, "weight": 500, "weight_known": true, "str": "+1 to Level of all Melee Skills", "name": "of the Squire"},
            {"ilvl": 5, "weight": 500, "weight_known": true, "str": "+1 to Level of all Projectile Skills", "name": "of the Scout"}
          ]}
        ]
      }
    }"#;
    let pdb = crate::poe2db::Poe2Db::load_from_str(amulet_json).unwrap();
    let (pools, _) = pdb.build_mod_pools("Amulet", 82);
    let pr = SolverPrices::test_fixture();

    let am_meta = ItemMeta {
        slot_id: SLOT_AMULET,
        ilvl: 82,
        fractured_item: true,
        ..ItemMeta::default()
    };
    let am_st = CraftState::empty()
        .with_added(pack_mod(0, FAM_GOOD_SPIRIT, 1, 54, 50, FLG_FRAC))
        .with_added(pack_mod(0, FAM_DEAD_P, 5, 20, 0, 0))
        .with_added(pack_mod(1, FAM_DEAD_S, 5, 20, 0, 0));

    let mut pbuf = Vec::new();
    let mut pbuf2 = Vec::new();
    let mut trans = Vec::new();

    for &(target_idx, min_i, label) in &[
        (-1i8, 0u8, "Regular Chaos"),
        (1i8, 35u8, "Greater Chaos"),
        (2i8, 50u8, "Perfect Chaos"),
    ] {
        let act = Action {
            kind: ACT_CHAOS_1C,
            grade_perfect: target_idx == 2,
            target_idx,
            cost_d: 0.05,
        };
        transitions(&am_st, &act, &am_meta, &pools, &mut pbuf, &mut pbuf2, &mut trans);
        assert!(
            !trans.is_empty() && trans.len() <= 28,
            "{label}: expected 1..=28 outcomes, got {}",
            trans.len()
        );
        let p_sum: f64 = trans.iter().map(|&(p, _)| p).sum();
        assert!(
            (p_sum - 1.0).abs() < 1e-9,
            "{label}: probabilities must sum to 1.0, got {p_sum}"
        );

        // Compute exact analytical combined probability of rolling +3 Spell Skills on this 3-mod base
        // (FAM_GOOD_SPIRIT is fractured so it stays blocked on both removal branches).
        let p_blk = am_st.prefix_blocked_mask();
        let s_blk = am_st.suffix_blocked_mask();
        let p_w = pools.unblocked_prefix_weight(min_i, p_blk);
        let s_w = pools.unblocked_suffix_weight(min_i, s_blk);
        let exact_plus3_spell_p = 100.0 / (p_w + s_w);

        for &(fam, nm) in &[
            (FAM_SPELL_LVL, "+3 Spell"),
            (FAM_MINION, "+3 Minion"),
            (FAM_MELEE_LVL, "+3 Melee"),
            (FAM_PROJ_LVL, "+3 Projectile"),
        ] {
            let fam_p: f64 = trans
                .iter()
                .filter(|&&(_, ns)| {
                    (0..(ns.len as usize))
                        .any(|i| mod_fam(ns.mods[i]) == fam && mod_val(ns.mods[i]) == 3)
                })
                .map(|&(p, _)| p)
                .sum();
            assert!(
                fam_p > 0.0,
                "{label}: Fractured +50 Spirit Amulet MUST preserve {nm} outcome after pruning!"
            );
            assert!(
                (fam_p - exact_plus3_spell_p).abs() < 1e-9,
                "{label}: {nm} probability must stay exact ({exact_plus3_spell_p:.8}), got {fam_p:.8}"
            );
        }
    }

    // Verify Expectimax evaluates all 3 Chaos grades at root while staying fast via inner-node Chaos pruning
    let exp = run_expectimax(am_st, am_meta, &pr, &pools, None, 2);
    let root_chaos_cnt = exp
        .ranked_lines
        .iter()
        .filter(|l| l.kind == "CHAOS_1C")
        .count();
    assert_eq!(
        root_chaos_cnt, 3,
        "Root Expectimax must evaluate Regular, Greater, and Perfect Chaos grades cleanly"
    );
}

#[test]
fn wave2b_normal_and_magic_crafting_base_floors_are_positive_and_respect_corruption() {
    let pr = SolverPrices::default();
    let norm = CraftState::empty().with_rarity(RARITY_NORMAL);

    let vile_robe = ItemMeta {
        slot_id: SLOT_BODY,
        base_es: 202,
        ilvl: 82,
        sockets: 3,
        actual_sockets: 3,
        quality: 26,
        actual_quality: 26,
        ..ItemMeta::default()
    };
    let (_, v_robe) = eval_terminal_net(&norm, &vile_robe, None, &pr);
    assert!(v_robe >= 1.0, "i82 3S Q26% Vile Robe floor must be >= 1.0d, got {v_robe}");

    let slippers = ItemMeta {
        slot_id: SLOT_BOOTS,
        base_es: 73,
        ilvl: 82,
        sockets: 2,
        actual_sockets: 2,
        quality: 20,
        actual_quality: 20,
        ..ItemMeta::default()
    };
    let (_, v_boot) = eval_terminal_net(&norm, &slippers, None, &pr);
    assert!(v_boot >= 0.15, "i82 2S Luxurious Slippers floor must be >= 0.15d, got {v_boot}");

    let xbow_meta = ItemMeta {
        slot_id: SLOT_CROSSBOW,
        ilvl: 82,
        sockets: 2,
        actual_sockets: 2,
        ..ItemMeta::default()
    };
    let (_, v_xbow) = eval_terminal_net(&norm, &xbow_meta, None, &pr);
    assert!(v_xbow >= 0.10, "i82 2S Crossbow base floor must be >= 0.10d, got {v_xbow}");

    let magic_proj5 = CraftState::from_slice(&[pack_mod(1, FAM_PROJ_LVL, 1, 81, 5, 0)])
        .with_rarity(RARITY_MAGIC);
    let (_, v_m_xbow) = eval_terminal_net(&magic_proj5, &xbow_meta, None, &pr);
    assert!(
        v_m_xbow >= 0.50 && v_m_xbow > v_xbow,
        "Magic +5 Proj Crossbow ({v_m_xbow}d) must exceed white base ({v_xbow}d)"
    );

    let mut solar_meta = ItemMeta {
        slot_id: SLOT_AMULET,
        ilvl: 82,
        ..ItemMeta::default()
    };
    solar_meta.extra_bonus[5] = 15.0;
    let (_, v_solar) = eval_terminal_net(&norm, &solar_meta, None, &pr);
    assert!(v_solar >= 0.05, "i82 Solar Amulet floor must be >= 0.05d, got {v_solar}");

    // Corrupted Normal base MUST NOT receive an uncorrupted crafting-base floor!
    let corr_robe = ItemMeta {
        corrupted: true,
        ..vile_robe
    };
    let (_, v_corr) = eval_terminal_net(&norm, &corr_robe, None, &pr);
    assert_eq!(v_corr, 0.0, "corrupted white base must have 0.0 crafting base floor");
}

#[test]
fn wave4a_chaos_spam_bellman_uses_exact_undiscounted_optimal_stopping() {
    // Exact analytical check: p_hit = 0.10 -> 20d, p_miss = 0.90 -> 0.2d.
    // With cost_d = 0.05 and click_friction_d = 0.05 -> eff_cost_d = 0.10d.
    // Exact undiscounted V* = (0.10 * 20.0 - 0.10) / 0.10 = 19.00d!
    // (Old gamma=0.94 hack gave (2.0 - 0.05) / (1 - 0.94*0.90) = 12.66d!)
    let outcomes = vec![(0.10, 20.0), (0.90, 0.20)];
    let single_ev = 0.10 * 20.0 + 0.90 * 0.20 - 0.05;
    let v_star = chaos_spam_bellman_ev(&outcomes, 0.05, 0.05, single_ev);
    assert!(
        (v_star - 19.0).abs() < 1e-9,
        "undiscounted optimal stopping must equal exact 19.00d (no gamma=0.94 distortion!), got {v_star:.6}d"
    );

    // Two-tier optimal stopping: p1=0.05 -> 40d, p2=0.15 -> 18d, p3=0.80 -> 0.5d, eff_cost=0.50d
    // Keep {1}: (2.0 - 0.5) / 0.05 = 30.0d (18 < 30 -> do NOT keep tier 2!)
    // Keep {1,2}: (2.0 + 2.7 - 0.5) / 0.20 = 21.0d (< 30.0d)
    let outcomes2 = vec![(0.05, 40.0), (0.15, 18.0), (0.80, 0.50)];
    let v2 = chaos_spam_bellman_ev(&outcomes2, 0.40, 0.10, 0.0);
    assert!(
        (v2 - 30.0).abs() < 1e-9,
        "optimal stopping must stop ONLY on >V* outcomes (expected 30.0d, got {v2:.6}d)"
    );
}

#[test]
fn wave_b1_aura_magnitude_crafted_never_spoofs_desec_or_omen_of_light() {
    let txt = "Item Class: Sceptres\n\
Rarity: Rare\n\
Chronal Test\n\
Chronal Sceptre\n\
--------\n\
Item Level: 82\n\
--------\n\
{ Prefix Modifier \"Overlord's\" (Tier: 1) }\n\
+4 to Level of all Minion Skills\n\
{ Crafted Suffix Modifier \"of Command\" }\n\
Aura Skills have 18(15-20)% increased Magnitudes (crafted)\n\
{ Suffix Modifier \"of the Lizard\" (Tier: 5) }\n\
6.0 Life Regeneration per second\n";
    let pdb = crate::poe2db::Poe2Db::empty();
    let parsed = crate::parser::parse_poe2_item(txt, &pdb).expect("parse sceptre");
    let (st, meta) = crate::parser::state_from_parsed(&parsed);
    assert_eq!(st.flags_union() & FLG_DESEC, 0, "Crafted Aura Magnitude must NOT set FLG_DESEC");
    assert_ne!(st.flags_union() & FLG_CRAFTED, 0, "Crafted Aura Magnitude must set FLG_CRAFTED");
    assert!(
        (0..(st.len as usize)).all(|i| mod_fam(st.mods[i]) != FAM_DESEC_CB),
        "Aura Magnitude must NOT route to FAM_DESEC_CB"
    );

    let pr = SolverPrices::test_fixture();
    let mut acts = Vec::new();
    legal_actions_with_pools(&st, &meta, &pr, None, &mut acts);
    assert!(
        acts.iter().any(|a| matches!(a.kind, ACT_RIB_P | ACT_RIB_S)),
        "Desecration must remain LEGAL when only Crafted Aura Magnitude is present"
    );
    assert!(
        !acts.iter().any(|a| a.kind == ACT_OMEN_LIGHT),
        "Omen of Light must NOT be legal on a Crafted mod"
    );
}

#[test]
fn wave_b1_cross_side_crystallisation_preserves_both_prefixes_on_fixture_3_solar_amulet() {
    let json = r#"{
        "Amulet": {
            "prefix": [
                {"family": "BaseSpirit", "tiers": [{"ilvl": 75, "weight": 500, "weight_known": true, "str": "+(47—50) to Spirit", "name": "Empress'"}]},
                {"family": "IncreasedEnergyShield", "tiers": [{"ilvl": 75, "weight": 800, "weight_known": true, "str": "+(80—89) to maximum Energy Shield", "name": "Incandescent"}]}
            ],
            "suffix": [
                {"family": "MinionSkills", "tiers": [{"ilvl": 75, "weight": 200, "weight_known": true, "str": "+3 to Level of all Minion Skills", "name": "of the Overseer"}]},
                {"family": "LifeRegeneration", "tiers": [{"ilvl": 20, "weight": 1000, "weight_known": true, "str": "(5.1—8.0) Life Regeneration per second", "name": "of the Lizard"}]},
                {"family": "StunThreshold", "tiers": [{"ilvl": 20, "weight": 1000, "weight_known": true, "str": "+(55—84) to Stun Threshold", "name": "of the Crab"}]}
            ],
            "perfect_essence": [
                {"gen": "prefix", "ilvl": 72, "name": "Perfect Essence of Enhancement", "family": "AllDefences", "is_alloy": false, "tags": [], "str": "(20—30)% increased Global Armour, Evasion and Energy Shield"}
            ]
        }
    }"#;
    let pdb = crate::poe2db::Poe2Db::load_from_str(json).expect("load amulet db");
    let txt = "Item Class: Amulets\n\
Rarity: Rare\n\
Loath Torc\n\
Solar Amulet\n\
--------\n\
Item Level: 82\n\
--------\n\
{ Implicit Modifier }\n\
+14(10-15) to Spirit (implicit)\n\
--------\n\
{ Prefix Modifier \"Empress'\" (Tier: 1) }\n\
+49(47-50) to Spirit\n\
{ Prefix Modifier \"Incandescent\" (Tier: 1) — Defences }\n\
+85(80-89) to maximum Energy Shield\n\
{ Fractured Suffix Modifier \"of the Overseer\" (Tier: 1) — Minion }\n\
+3 to Level of all Minion Skills (fractured)\n\
{ Suffix Modifier \"of the Lizard\" (Tier: 5) — Life }\n\
6.2(5.1-8.0) Life Regeneration per second\n\
{ Suffix Modifier \"of the Crab\" (Tier: 5) }\n\
+68(55-84) to Stun Threshold\n\
--------\n\
Fractured Item\n";
    let parsed = crate::parser::parse_poe2_item(txt, &pdb).expect("parse fixture 3");
    let (st, meta) = crate::parser::state_from_parsed(&parsed);
    let (pools, _) = pdb.build_mod_pools("Amulet", 82);
    let pr = SolverPrices::test_fixture();
    let mut acts = Vec::new();
    legal_actions_with_pools(&st, &meta, &pr, Some(&pools), &mut acts);

    let cross_enh = acts
        .iter()
        .find(|a| {
            a.kind == ACT_ESSENCE_RARE_CROSS_S
                && action_label_with_pools(&st, a, &meta, &pr, Some(&pools))
                    .contains("Dextral Crystallisation")
                && action_label_with_pools(&st, a, &meta, &pr, Some(&pools))
                    .contains("Perfect Essence of Enhancement")
        })
        .copied()
        .expect("must emit Omen of Dextral Crystallisation + Perfect Essence of Enhancement");

    let mut pbuf = Vec::new();
    let mut pbuf2 = Vec::new();
    let mut trans = Vec::new();
    transitions(&st, &cross_enh, &meta, &pools, &mut pbuf, &mut pbuf2, &mut trans);
    assert!(!trans.is_empty(), "cross-side Crystallisation must emit valid transitions");
    let p_sum: f64 = trans.iter().map(|&(p, _)| p).sum();
    assert!((p_sum - 1.0).abs() < 1e-6, "transition probabilities must sum to 1.0");
    for &(_, ns) in &trans {
        let has_spirit = (0..(ns.len as usize)).any(|i| mod_fam(ns.mods[i]) == FAM_GOOD_SPIRIT);
        let has_es = (0..(ns.len as usize)).any(|i| mod_fam(ns.mods[i]) == FAM_FLAT_ES);
        let has_enh = (0..(ns.len as usize)).any(|i| mod_fam(ns.mods[i]) == FAM_PCT_AR_EV_ES);
        let has_minion = (0..(ns.len as usize)).any(|i| mod_fam(ns.mods[i]) == FAM_MINION);
        assert!(has_spirit && has_es, "100% of both Prefixes (Spirit + Flat ES) must be preserved!");
        assert!(has_enh, "Enhancement must be added into open P3!");
        assert!(has_minion, "Fractured +3 Minion must be preserved!");
        assert_eq!(ns.count_ps(), (3, 2));
    }
}

#[test]
fn wave_b1_socket_astrid_on_fixture_2_sword_unlocks_2nd_crafted_and_prices_iron_penalty() {
    let txt = "Item Class: Two Hand Swords\n\
Rarity: Rare\n\
Brood Edge\n\
Exceptional Broad Greatsword\n\
--------\n\
Quality: +20% (augmented)\n\
Physical Damage: 412-698 (augmented)\n\
Critical Hit Chance: 5.00%\n\
Attacks per Second: 1.52 (augmented)\n\
--------\n\
Sockets: S S\n\
--------\n\
Item Level: 82\n\
--------\n\
{ Prefix Modifier \"Merciless\" (Tier: 1) }\n\
175(170-179)% increased Physical Damage\n\
{ Prefix Modifier \"Flaring\" (Tier: 1) }\n\
Adds 44(34-51) to 75(58-86) Physical Damage\n\
{ Prefix Modifier \"Dictator's\" (Tier: 1) }\n\
77(75-79)% increased Physical Damage\n\
+188(175-200) to Accuracy Rating\n\
{ Crafted Suffix Modifier \"of Battle\" }\n\
+3 to Level of all Attack Skills (crafted)\n\
{ Suffix Modifier \"of Celebration\" (Tier: 1) }\n\
27(26-28)% increased Attack Speed\n\
{ Suffix Modifier \"of the Hearth\" (Tier: 5) }\n\
18(15-20)% increased Light Radius\n";
    let pdb = crate::poe2db::Poe2Db::empty();
    let parsed = crate::parser::parse_poe2_item(txt, &pdb).expect("parse fixture 2 sword");
    let (st, meta) = crate::parser::state_from_parsed(&parsed);
    let pools = ModPools {
        caps: SlotCapabilities::fallback(SLOT_SWORD, Some("Two-Hand Sword")),
        ..ModPools::default()
    };
    let pr = SolverPrices::test_fixture();
    let mut acts = Vec::new();
    legal_actions_with_pools(&st, &meta, &pr, Some(&pools), &mut acts);

    assert!(
        !acts.iter().any(|a| a.kind == ACT_ESSENCE_RARE),
        "At 1/1 crafted cap, 2nd Essence must be blocked before socketing Astrid's"
    );
    let astrid_act = acts
        .iter()
        .find(|a| a.kind == ACT_SOCKET_ASTRID)
        .copied()
        .expect("ACT_SOCKET_ASTRID must be emitted on 2S Broad Greatsword with 1/1 Crafted mod");

    let mut pbuf = Vec::new();
    let mut pbuf2 = Vec::new();
    let mut trans = Vec::new();
    transitions(&st, &astrid_act, &meta, &pools, &mut pbuf, &mut pbuf2, &mut trans);
    assert_eq!(trans.len(), 1);
    let ns = trans[0].1;
    assert!(ns.astrid_socketed);
    assert_eq!(ns.eff_crafted_mod_cap(&meta), 2);
    assert_eq!(ns.eff_astrids_rune_sockets(&meta), 1);

    // Unsocketed Q20 2S sword (`filled_rune_sockets = 0 < sockets = 2`) projects 2 -> 1 Iron Runes,
    // properly pricing in the 1-socket Iron Rune DPS penalty (`dps_unsock_after < dps_unsock_before`)!
    let (dps_unsock_before, _, _) = projected_defences(&st, &meta, false);
    let (dps_unsock_after, _, _) = projected_defences(&ns, &meta, false);
    assert!(
        dps_unsock_after < dps_unsock_before,
        "Unsocketed Q20 2S sword with Astrid socketed must incur lost Iron Rune DPS penalty ({dps_unsock_after} < {dps_unsock_before})"
    );
    // While a Q20 sword whose sockets are already filled by non-Iron runes clamps at 0% (never -18% phys!)
    let mut meta_non_iron_full = meta;
    meta_non_iron_full.filled_rune_sockets = meta.sockets;
    let (dps_non_iron_before, _, _) = projected_defences(&st, &meta_non_iron_full, false);
    let (dps_non_iron_after, _, _) = projected_defences(&ns, &meta_non_iron_full, false);
    assert_eq!(
        dps_non_iron_after, dps_non_iron_before,
        "Fully non-Iron-socketed Q20 sword must clamp rune phys inc at 0 (never -18%)"
    );
    // Socketed 2x Iron Rune sword (`weapon_rune_phys_inc == 36`) prices in the 1-socket penalty (36% -> 18%)!
    let mut meta_iron = meta;
    meta_iron.weapon_rune_phys_inc = 36;
    let (dps_before, _, _) = projected_defences(&st, &meta_iron, false);
    let (dps_after, _, _) = projected_defences(&ns, &meta_iron, false);
    assert!(
        dps_after < dps_before,
        "Socketing Astrid's must price in the 1-socket Iron Rune DPS penalty ({dps_after} < {dps_before})"
    );
    // Finishing cost must need 1 fewer Iron Rune!
    let fc_before = compute_finishing_cost_for_state(&st, &meta, &pr);
    let fc_after = compute_finishing_cost_for_state(&ns, &meta, &pr);
    assert_eq!(fc_before.missing_iron_runes, 2);
    assert_eq!(fc_after.missing_iron_runes, 1);

    // Now a 2nd Perfect Essence / Alloy is legal on `ns`!
    legal_actions_with_pools(&ns, &meta, &pr, Some(&pools), &mut acts);
    assert!(
        acts.iter().any(|a| a.kind == ACT_ESSENCE_RARE),
        "After ACT_SOCKET_ASTRID, 2nd Perfect Essence / Alloy must become legal"
    );
    assert!(
        !acts.iter().any(|a| a.kind == ACT_SOCKET_ASTRID),
        "Must not allow socketing Astrid's twice"
    );
}

#[test]
fn wave_b1_legal_moves_guards_and_feature_integrity() {
    let pr = SolverPrices::test_fixture();
    let mut acts = Vec::new();

    // 1. Regular 1c Chaos on Whittling, Erasure, and stacked Whittling+Erasure
    let st_wh = CraftState::from_slice(&[
        pack_mod(0, FAM_FLAT_ES, 1, 80, 90, 0),
        pack_mod(0, FAM_PCT_ES, 1, 80, 100, 0),
        pack_mod(0, FAM_GOOD_SPIRIT, 2, 50, 51, 0),
        pack_mod(1, FAM_GOOD_RES_T1, 1, 77, 43, 0),
        pack_mod(1, FAM_GOOD_RES_T1, 1, 77, 44, 0),
        pack_mod(1, FAM_DEAD_S, 2, 76, 48, 0),
    ]);
    let body_meta = ItemMeta { slot_id: SLOT_BODY, ilvl: 82, ..ItemMeta::default() };
    legal_actions_with_pools(&st_wh, &body_meta, &pr, None, &mut acts);
    assert!(
        acts.iter().any(|a| a.kind == ACT_WHITTLE_ERASURE_S && !a.grade_perfect && a.target_idx == 1),
        "Regular 1c Chaos must be emitted for stacked Whittling + Dextral Erasure"
    );
    assert!(
        acts.iter().any(|a| a.kind == ACT_ERASURE_S && !a.grade_perfect && a.target_idx == 1),
        "Regular 1c Chaos must be emitted for Dextral Erasure"
    );

    // 2. LowestIlvl must NOT skip FLG_FM_VEILED (unrevealed veil does not shield Whittling)
    let st_fm_low = CraftState::from_slice(&[
        pack_mod(0, FAM_FLAT_ES, 1, 80, 90, 0),
        pack_mod(1, FAM_HIDE35_VEIL, 0, 35, 0, FLG_FM_VEILED),
    ]);
    let (lo_idxs, lo_cnt, lo_i) = crate::orbs::select_remove_indices(
        &st_fm_low,
        crate::orbs::RemoveSelector::LowestIlvl(crate::orbs::SideFilter::Any),
    );
    assert_eq!(lo_cnt, 1);
    assert_eq!(lo_i, 35);
    assert_ne!(mod_flags(st_fm_low.mods[lo_idxs[0]]) & FLG_FM_VEILED, 0);

    // 3. 2x Tier-50 Forgemark emitted when ilvl >= 50 and 2 dead mods exist
    let st_2dead = CraftState::from_slice(&[
        pack_mod(0, FAM_MS, 1, 82, 35, 0),
        pack_mod(1, FAM_DEAD_S, 5, 20, 0, 0),
        pack_mod(1, FAM_DEAD_S, 5, 25, 0, 0),
    ]);
    let boot_meta = ItemMeta { slot_id: SLOT_BOOTS, ilvl: 82, ..ItemMeta::default() };
    legal_actions_with_pools(&st_2dead, &boot_meta, &pr, None, &mut acts);
    assert!(
        acts.iter().any(|a| a.kind == ACT_HIDE_2X_S && a.grade_perfect),
        "2x Tier-50 Forgemark (Undying Hide) must be emitted at ilvl >= 50"
    );

    // 4. Komaki blocked on Axe / Claw / Flail
    for sk in ["One-Hand Axe", "Two-Hand Axe", "Claw", "Flail"] {
        let meta = ItemMeta {
            slot_id: slot_key_to_id(sk),
            slot_key_idx: slot_key_to_canonical_idx(sk),
            ilvl: 82,
            ..ItemMeta::default()
        };
        let (_, _, bv, _) = crate::orbs::slot_forgemark_names_for_meta(&meta);
        assert!(bv.is_empty(), "Bloodvial of Komaki must be blocked on {sk}");
    }

    // 5. Quiver Ulaman FAM_DESEC_CB x Proj Speed couples into feature 21 (BowProjDmg)
    let q_meta = ItemMeta { slot_id: SLOT_QUIVER, ilvl: 82, ..ItemMeta::default() };
    let q_no_ulaman = CraftState::from_slice(&[pack_mod(1, FAM_MS, 1, 82, 41, 0)]);
    let q_ulaman = CraftState::from_slice(&[
        pack_mod(0, FAM_DESEC_CB, 1, 65, 1, FLG_DESEC),
        pack_mod(1, FAM_MS, 1, 82, 41, 0),
    ]);
    let fv_no = build_feature_vec(&q_no_ulaman, &q_meta);
    let fv_yes = build_feature_vec(&q_ulaman, &q_meta);
    assert!((fv_yes[21] - fv_no[21] - 41.0).abs() < 1e-6, "Quiver Ulaman must add Proj Speed (+41) into feature 21");

    // 6. Focus Q0 does NOT deduct Arcanist's Etcher, and non-Iron runes still count as missing Iron Runes
    let focus_txt = "Item Class: Foci\n\
Rarity: Rare\n\
Test Focus\n\
Tasalian Focus\n\
--------\n\
Energy Shield: 300 (augmented)\n\
Sockets: S\n\
--------\n\
Item Level: 82\n\
--------\n\
+12% to Fire Resistance (rune)\n\
--------\n\
{ Prefix Modifier \"Incandescent\" (Tier: 1) }\n\
+86 to maximum Energy Shield\n";
    let pdb = crate::poe2db::Poe2Db::empty();
    let pf = crate::parser::parse_poe2_item(focus_txt, &pdb).expect("parse focus");
    let (st_f, meta_f) = crate::parser::state_from_parsed(&pf);
    let fc_f = compute_finishing_cost_for_state(&st_f, &meta_f, &pr);
    assert_eq!(fc_f.quality_cost_div, 0.0, "Focus must NOT deduct Arcanist's Etcher");
    assert_eq!(fc_f.missing_iron_runes, 1, "Non-Iron Fire Res rune must still need 1 Iron Rune");

    // 7. is_breach_ring separated from Q40 catalyzed Amethyst Ring, and veiled Lord headers preserved
    let q40_amethyst = "Item Class: Rings\n\
Rarity: Rare\n\
Catalyzed Band\n\
Amethyst Ring\n\
--------\n\
Quality: +40% (augmented)\n\
--------\n\
Item Level: 82\n\
--------\n\
{ Desecrated Prefix Modifier \"Ulaman's\" }\n\
Veiled Prefix\n";
    let p_am = crate::parser::parse_poe2_item(q40_amethyst, &pdb).expect("parse q40 amethyst");
    let (st_am, meta_am) = crate::parser::state_from_parsed(&p_am);
    assert!(!meta_am.is_breach_ring, "Q40 Amethyst Ring must NOT set is_breach_ring");
    assert_eq!(meta_am.quality, 40, "Q40 Amethyst Ring must preserve quality=40");
    assert_eq!(
        mod_fam(st_am.mods[0]),
        FAM_LORD_ULAMAN_VEIL,
        "Veiled Ulaman's header must preserve FAM_LORD_ULAMAN_VEIL"
    );

    // 8. Pure Minion Crit Ring zeroes player FAM_ATK_SPEED in GBDT features
    let m_ring = "Item Class: Rings\n\
Rarity: Rare\n\
Minion Loop\n\
Gold Ring\n\
--------\n\
Item Level: 82\n\
--------\n\
{ Suffix Modifier \"of Command\" (Tier: 1) }\n\
Minions have 35% increased Critical Hit Chance\n\
{ Suffix Modifier \"of Skill\" (Tier: 1) }\n\
10% increased Attack Speed\n";
    let p_mr = crate::parser::parse_poe2_item(m_ring, &pdb).expect("parse minion crit ring");
    let (st_mr, meta_mr) = crate::parser::state_from_parsed(&p_mr);
    let fv_mr = build_feature_vec(&st_mr, &meta_mr);
    assert_eq!(fv_mr[8], 0.0, "Pure Minion Crit Ring without player flat dmg must zero out[8] (FAM_ATK_SPEED)");
}

#[test]
fn wave_g2_fix2_eval_feature_hash_avoids_all_three_silent_collisions() {
    let mut x1 = [0.0f64; MAX_SLOT_FEATURES];
    let mut x2 = [0.0f64; MAX_SLOT_FEATURES];

    // 1. 1-socket Armour with `FAM_HORROR` vs non-Horror crafted mod (both have out[25] == 0.0)
    let meta_1s = ItemMeta {
        slot_id: SLOT_BOOTS,
        ilvl: 82,
        sockets: 1,
        base_es: 68,
        ..ItemMeta::default()
    };
    let st_hor = CraftState::from_slice(&[
        pack_mod(0, FAM_MS, 1, 82, 35, 0),
        pack_mod(1, FAM_HORROR, 1, 1, 60, FLG_CRAFTED),
    ]);
    let st_nohor = CraftState::from_slice(&[
        pack_mod(0, FAM_MS, 1, 82, 35, 0),
        pack_mod(1, FAM_DEAD_S, 1, 1, 0, FLG_CRAFTED),
    ]);
    let (h_hor, _) = eval_feature_hash_and_vec(&st_hor, &meta_1s, true, &mut x1);
    let (h_nohor, _) = eval_feature_hash_and_vec(&st_nohor, &meta_1s, true, &mut x2);
    assert_ne!(
        h_hor, h_nohor,
        "1-socket Horror vs non-Horror crafted state must NEVER collide in eval_cache"
    );

    // 2. Jewellery (`base_es == 0`): +40 Flat ES vs +40% Max ES (both have out[0] == 40.0)
    let meta_am = ItemMeta {
        slot_id: SLOT_AMULET,
        ilvl: 82,
        base_es: 0,
        ..ItemMeta::default()
    };
    let st_flat = CraftState::from_slice(&[pack_mod(0, FAM_FLAT_ES, 1, 70, 40, 0)]);
    let st_pct = CraftState::from_slice(&[pack_mod(0, FAM_PCT_ES, 1, 70, 40, 0)]);
    let (h_flat, _) = eval_feature_hash_and_vec(&st_flat, &meta_am, true, &mut x1);
    let (h_pct, _) = eval_feature_hash_and_vec(&st_pct, &meta_am, true, &mut x2);
    assert_ne!(
        h_flat, h_pct,
        "Jewellery Flat ES vs %ES with equal out[0] must NEVER collide in eval_cache"
    );

    // 3. Ring: player FAM_ATK_SPEED (zeroed on Minion Crit Ring) vs no AS must NOT collide
    let root_crit = pack_mod(1, FAM_CRIT_CHANCE, 1, 76, 8, 0);
    let mut meta_ring = ItemMeta {
        slot_id: SLOT_RING,
        ilvl: 82,
        ..ItemMeta::default()
    };
    meta_ring.root_mod_minion_scores[0] = (root_crit, 80.0);
    let st_ply_as = CraftState::from_slice(&[
        root_crit,
        pack_mod(1, FAM_ATK_SPEED, 1, 72, 10, 0),
    ]);
    let st_dead = CraftState::from_slice(&[
        root_crit,
        pack_mod(1, FAM_DEAD_S, 1, 72, 0, 0),
    ]);
    let (h_pas, _) = eval_feature_hash_and_vec(&st_ply_as, &meta_ring, true, &mut x1);
    let (h_dead, _) = eval_feature_hash_and_vec(&st_dead, &meta_ring, true, &mut x2);
    assert_ne!(
        h_pas, h_dead,
        "Ring player FAM_ATK_SPEED vs dead suffix must NEVER collide in eval_cache"
    );

    // 4. Fractional feature quantization (`(val * 100.0).round() as i64`) distinguishes decimals
    let mut meta_br = ItemMeta {
        slot_id: SLOT_RING,
        ilvl: 82,
        is_breach_ring: true,
        actual_quality: 40,
        quality: 40,
        ..ItemMeta::default()
    };
    meta_br.extra_bonus[3] = 0.25;
    let st_min = CraftState::from_slice(&[pack_mod(0, FAM_GOOD_LIFE, 1, 70, 1, 0)]);
    let (h_dec1, _) = eval_feature_hash_and_vec(&st_min, &meta_br, false, &mut x1);
    meta_br.extra_bonus[3] = 0.75;
    let (h_dec2, _) = eval_feature_hash_and_vec(&st_min, &meta_br, false, &mut x2);
    assert_ne!(
        h_dec1, h_dec2,
        "1.25 vs 1.75 feature values must NOT collide under (val * 100.0).round() quantization"
    );
}

#[test]
fn p0_2_expectimax_charges_amulet_34x_breach_catalyst_cost() {
    struct AmuletBreachValuator;
    impl LeafValuator for AmuletBreachValuator {
        fn eval_state(&self, st: &CraftState, _meta: &ItemMeta) -> (f64, f64) {
            let has_spell3 = (0..(st.len as usize))
                .any(|i| mod_fam(st.mods[i]) == FAM_SPELL_LVL && mod_val(st.mods[i]) >= 3);
            if has_spell3 && st.has_crafted_chase() {
                (20.0, 20.0)
            } else if has_spell3 {
                (10.0, 10.0)
            } else {
                (0.0, 0.0)
            }
        }
    }

    let mut pr = SolverPrices::test_fixture();
    pr.cpd = 25.0;
    pr.prices_chaos.insert("essence of the breach".into(), 25.0); // 1.0d
    pr.prices_chaos.insert("sibilant catalyst".into(), 100.0); // 4.0d each -> 34x = 136.0d!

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
    let meta = ItemMeta {
        slot_id: SLOT_AMULET,
        ilvl: 82,
        actual_quality: 0,
        ..ItemMeta::default()
    };
    let root = CraftState::from_slice(&[
        pack_mod(0, FAM_DEAD_P, 4, 40, 0, 0),
        pack_mod(0, FAM_DEAD_P, 5, 30, 0, 0),
        pack_mod(0, FAM_DEAD_P, 6, 20, 0, 0),
        pack_mod(1, FAM_SPELL_LVL, 1, 75, 3, 0),
    ]);
    let out = run_expectimax_with_valuator(root, meta, &pr, &pools, &AmuletBreachValuator, 2);
    // Gross uplift is +10d (10d -> 20d), Breach costs 1.0d, but 34x Sibilant Catalyst costs 136.0d ->
    // net EV MUST be strictly negative (STOP wins!), proving Expectimax charges Amulet 34x Catalyst cost!
    assert_eq!(
        out.ranked_lines[0].kind, "STOP",
        "Amulet Breach with 136d Sibilant finishing cost must lose to STOP, got: {:?}",
        out.ranked_lines[0]
    );
    if let Some(breach_line) = out
        .ranked_lines
        .iter()
        .find(|l| l.action.contains("Essence of the Breach"))
    {
        assert!(
            breach_line.ev_d < 1.0,
            "Breach EV must deduct 34x Sibilant Catalyst cost (net ~ -1.0d), got {}",
            breach_line.ev_d
        );
    }
}

#[test]
fn p0_3_double_phys_weapon_double_spirit_sceptre_and_hybrid_armour_pools() {
    let json = r#"{
        "Bow": {
            "prefix": [
                {"family": "LocalPhysicalDamagePercent", "tiers": [{"ilvl": 78, "weight": 1000, "weight_known": true, "str": "(170—179)% increased Physical Damage", "name": "Merciless"}]},
                {"family": "LocalIncreasedPhysicalDamagePercentAndAccuracyRating", "tiers": [{"ilvl": 75, "weight": 1000, "weight_known": true, "str": "(75—79)% increased Physical Damage+(175—200) to Accuracy Rating", "name": "Dictator's"}]}
            ],
            "suffix": []
        },
        "Sceptre": {
            "prefix": [
                {"family": "LocalIncreasedSpiritPercent", "tiers": [{"ilvl": 75, "weight": 1000, "weight_known": true, "str": "(61—65)% increased Spirit", "name": "Spiritual"}]},
                {"family": "LocalIncreasedSpiritAndMana", "tiers": [{"ilvl": 72, "weight": 1000, "weight_known": true, "str": "(35—38)% increased Spirit+(42—45) to maximum Mana", "name": "Aetherial"}]}
            ],
            "suffix": []
        },
        "Body Armour (DEX/INT)": {
            "prefix": [
                {"family": "DefencesPercent", "tiers": [{"ilvl": 75, "weight": 1000, "weight_known": true, "str": "(101—110)% increased Evasion and Energy Shield", "name": "Incorporeal"}]},
                {"family": "BaseLocalDefencesAndLife", "tiers": [{"ilvl": 74, "weight": 1000, "weight_known": true, "str": "(39—42)% increased Evasion and Energy Shield+(42—49) to maximum Life", "name": "Acrobat's"}]},
                {"family": "BaseLocalDefencesAndDefencePercent", "tiers": [{"ilvl": 78, "weight": 1000, "weight_known": true, "str": "+(40—50) to Evasion Rating+(13—15) to maximum Energy Shield(39—42)% increased Evasion and Energy Shield", "name": "Stalker's"}]}
            ],
            "suffix": []
        }
    }"#;
    let db = crate::poe2db::Poe2Db::load_from_str(json).expect("load p0_3 db");

    // 1. Bow with Merciless (`LocalPhysicalDamagePercent`) blocks Merciless via group_id while keeping Dictator's open!
    let (bow_pools, _) = db.build_mod_pools("Bow", 82);
    let merc_tok = pack_mod(0, FAM_PHYS_PCT, 1, 78, 175, 0);
    let mut bow_meta = ItemMeta { slot_id: SLOT_BOW, ilvl: 82, ..ItemMeta::default() };
    bow_meta.root_mod_fam_hashes[0] = (merc_tok, fnv1a_lower_hash("LocalPhysicalDamagePercent"));
    let st_bow = CraftState::from_slice(&[merc_tok]);
    let (bg, bgn) = bow_pools.blocked_group_ids(&st_bow, &bow_meta, 0);
    let mut out = Vec::new();
    bow_pools.prefix_outcomes_with_groups(0, st_bow.prefix_blocked_mask_for(SLOT_BOW), &bg[..bgn], false, &mut out);
    assert_eq!(out.len(), 1, "Hybrid %Phys+Acc twin must remain rollable alongside %Phys");
    assert_eq!(mod_val(out[0].1), 77, "Remaining rollable prefix must be Dictator's (77%), not Merciless (175%)");

    // 2. Sceptre with LocalIncreasedSpiritPercent blocks pure Spirit while keeping Spirit+Mana twin open!
    let (sc_pools, _) = db.build_mod_pools("Sceptre", 82);
    let sp_tok = pack_mod(0, FAM_GOOD_SPIRIT, 1, 75, 76, 0);
    let mut sc_meta = ItemMeta { slot_id: SLOT_SCEPTRE, ilvl: 82, ..ItemMeta::default() };
    sc_meta.root_mod_fam_hashes[0] = (sp_tok, fnv1a_lower_hash("LocalIncreasedSpiritPercent"));
    let st_sc = CraftState::from_slice(&[sp_tok]);
    let (sbg, sbgn) = sc_pools.blocked_group_ids(&st_sc, &sc_meta, 0);
    sc_pools.prefix_outcomes_with_groups(0, st_sc.prefix_blocked_mask_for(SLOT_SCEPTRE), &sbg[..sbgn], false, &mut out);
    assert_eq!(out.len(), 1, "Hybrid Spirit+Mana twin must remain rollable alongside %Spirit on Sceptre");
    assert!(mod_val(out[0].1) < 55, "Remaining rollable Sceptre prefix must be Spirit+Mana hybrid (~44), got {}", mod_val(out[0].1));

    // 3. Hybrid Armour (DEX/INT): DefencesPercent (FAM_PCT_EV_ES), BaseLocalDefencesAndLife (FAM_HYB_LIFE),
    //    and BaseLocalDefencesAndDefencePercent (FAM_HYB_ES_FLAT) have 3 distinct families!
    let (hyb_pools, _) = db.build_mod_pools("Body Armour (DEX/INT)", 82);
    let fams: std::collections::HashSet<u8> = hyb_pools.p0.iter().map(|e| mod_fam(e.mod_u64)).collect();
    assert!(fams.contains(&FAM_PCT_EV_ES) && fams.contains(&FAM_HYB_LIFE) && fams.contains(&FAM_HYB_ES_FLAT));
}

#[test]
fn p1_1_unveil_echo_exact_optimal_stopping_and_blocked_group_ids() {
    let mut pools = ModPools::default();
    let t_hi = pack_mod(0, FAM_FLAT_ES, 1, 75, 70, 0);
    let t_mid = pack_mod(0, FAM_PCT_ES, 1, 75, 95, 0);
    let t_lo1 = pack_mod(0, FAM_GOOD_MANA, 3, 50, 60, 0);
    let t_lo2 = pack_mod(0, FAM_DEAD_P, 4, 40, 0, 0);
    // 4 equal-weight distinct groups (M=4 <= 10 exact without-replacement C(4,3)=4 triples):
    // Choosing best of 3 out of {hi(10), mid(6), lo1(1), lo2(0)}:
    //   {hi, mid, lo1} -> hi (p=0.25)
    //   {hi, mid, lo2} -> hi (p=0.25)
    //   {hi, lo1, lo2} -> hi (p=0.25)
    //   {mid, lo1, lo2} -> mid (p=0.25)
    // Wait: make M=5 with 3 low groups so D_3 has 3 distinct outcomes:
    //   hi(10): 3/5 = 0.60, mid(4): C(3,2)/C(5,3)=3/10 = 0.30, lo(0): C(3,3)/C(5,3)=1/10 = 0.10
    //   E[D_3] = 0.6*10 + 0.3*4 + 0.1*0 = 7.2
    //   1-reroll optimal stopping E[max(V1, E[V2])]:
    //     keep hi(10) (p=0.60), reroll mid(4) & lo(0) (p_reroll = 0.40) ->
    //     E[echo_opt] = 0.60*10 + 0.40*7.2 = 8.88
    //   (Contrast broken max(V1, V2): 0.84*10 + 0.15*4 + 0.01*0 = 9.00 > 8.88!)
    let t_lo3 = pack_mod(0, FAM_DEAD_P, 5, 30, 0, 0);
    pools.p0 = vec![
        PoolEntry { weight: 100.0, mod_u64: t_hi, catalyst_mask: 0, group_id: 1 },
        PoolEntry { weight: 100.0, mod_u64: t_mid, catalyst_mask: 0, group_id: 2 },
        PoolEntry { weight: 100.0, mod_u64: t_lo1, catalyst_mask: 0, group_id: 3 },
        PoolEntry { weight: 100.0, mod_u64: t_lo2, catalyst_mask: 0, group_id: 4 },
        PoolEntry { weight: 100.0, mod_u64: t_lo3, catalyst_mask: 0, group_id: 5 },
    ];
    let meta = boots_i82_meta();
    let scorer = |tok: u64| -> f64 {
        match mod_fam(tok) {
            FAM_FLAT_ES => 10.0,
            FAM_PCT_ES => 4.0,
            _ => 0.0,
        }
    };
    let mut d3 = Vec::new();
    pools.unveil_outcomes_with_scorer(0, 0, &[], &meta, false, 0, None, scorer, &mut d3);
    let ev_d3: f64 = d3.iter().map(|&(p, t)| p * scorer(t)).sum();
    assert!((ev_d3 - 7.2).abs() < 1e-6, "Expected E[D_3] = 7.2, got {ev_d3}");

    let mut echo_outs = Vec::new();
    pools.unveil_outcomes_with_scorer(0, 0, &[], &meta, true, 0, None, scorer, &mut echo_outs);
    let sum_p: f64 = echo_outs.iter().map(|&(p, _)| p).sum();
    let ev_echo: f64 = echo_outs.iter().map(|&(p, t)| p * scorer(t)).sum();
    assert!((sum_p - 1.0).abs() < 1e-6, "Echo probabilities must sum to 1.0, got {sum_p}");
    assert!(
        (ev_echo - 8.88).abs() < 1e-6,
        "Echo must equal exact 1-reroll optimal stopping E[max(V1, E[V2])] = 8.88 (NOT max(V1,V2)=9.00), got {ev_echo}"
    );

    // Passing `blocked_groups: &[1]` MUST exclude group_id=1 (t_hi) from unveil!
    let mut blk_outs = Vec::new();
    pools.unveil_outcomes_with_scorer(0, 0, &[1], &meta, false, 0, None, scorer, &mut blk_outs);
    assert!(
        blk_outs.iter().all(|&(_, t)| mod_fam(t) != FAM_FLAT_ES),
        "blocked_groups &[1] must exclude group_id=1 from unveil outcomes: {blk_outs:?}"
    );
}

#[test]
fn unrevealed_desecrated_prefix_never_recommends_omen_of_light_before_unveil() {
    // Regression for Gale Hold (#588): item has an UNREVEALED Desecrated Prefix (`FLG_DESEC | FLG_VEILED`).
    // Unveiling at the Well of Souls is FREE (0c) and strictly dominates paying ~14.5d for
    // `Omen of Light + Annul` before seeing the 3 unveil options!
    let json = r#"{
        "Gloves (STR/DEX)": {
            "prefix": [
                {"family": "IncreasedLife", "tiers": [
                    {"ilvl": 75, "weight": 1000, "weight_known": true, "str": "+(130—150) to maximum Life", "name": "Rapturous"},
                    {"ilvl": 24, "weight": 1000, "weight_known": true, "str": "+(40—50) to maximum Life", "name": "Hale"}
                ]},
                {"family": "LocalAddedPhysicalDamage", "tiers": [
                    {"ilvl": 60, "weight": 1000, "weight_known": true, "str": "Adds (14—18) to (24—30) Physical Damage to Attacks", "name": "Flaring"},
                    {"ilvl": 15, "weight": 1000, "weight_known": true, "str": "Adds (3—5) to (7—9) Physical Damage to Attacks", "name": "Polished"}
                ]},
                {"family": "IncreasedMana", "tiers": [
                    {"ilvl": 1, "weight": 1000, "weight_known": true, "str": "+(20—30) to maximum Mana", "name": "Beryl"}
                ]}
            ],
            "suffix": [
                {"family": "MeleeSkillGemLevel", "tiers": [
                    {"ilvl": 75, "weight": 200, "weight_known": true, "str": "+2 to Level of all Melee Skills", "name": "of Dueling"}
                ]},
                {"family": "Dexterity", "tiers": [
                    {"ilvl": 15, "weight": 1000, "weight_known": true, "str": "+(13—16) to Dexterity", "name": "of the Fox"}
                ]}
            ]
        }
    }"#;
    let db = crate::poe2db::Poe2Db::load_from_str(json).expect("load str/dex gloves test db");
    let (pools, _) = db.build_mod_pools("Gloves (STR/DEX)", 80);
    let pr = SolverPrices::test_fixture();

    let meta = ItemMeta {
        slot_id: SLOT_GLOVES,
        base_ar: 103,
        base_ev: 94,
        base_es: 0,
        ilvl: 80,
        sockets: 2,
        actual_sockets: 2,
        quality: 20,
        fractured_item: true,
        ..ItemMeta::default()
    };
    let st_veiled = CraftState::from_slice(&[
        pack_mod(0, FAM_FLAT_AR, 2, 60, 69, 0),
        pack_mod(0, FAM_DEAD_P, 5, 35, 163, 0),
        pack_mod(0, FAM_DESEC_VEIL_P, 0, 65, 0, FLG_DESEC | FLG_VEILED),
        pack_mod(1, FAM_GOOD_INT, 7, 15, 13, FLG_FRAC),
        pack_mod(1, FAM_MELEE_LVL, 1, 75, 2, 0),
        pack_mod(1, FAM_HORROR, 1, 1, 60, FLG_CRAFTED),
    ]);

    let mut acts = Vec::new();
    legal_actions_with_pools(&st_veiled, &meta, &pr, Some(&pools), &mut acts);
    assert!(
        !acts.iter().any(|a| a.kind == ACT_OMEN_LIGHT),
        "Omen of Light + Annul must NEVER be emitted on an unrevealed veiled Desecrated mod: {acts:?}"
    );
    assert!(acts.iter().any(|a| a.kind == ACT_UNVEIL_NO_ECHO));
    assert!(acts.iter().any(|a| a.kind == ACT_UNVEIL_ECHO));

    // Even with a valuator where T1 Life is worth 140d vs 25d baseline (making Ancient Rib
    // tempting if Omen of Light were allowed), solver MUST pick Unveil / Abyssal Echoes, never Omen of Light!
    struct HighLifeVal;
    impl LeafValuator for HighLifeVal {
        fn eval_state(&self, st: &CraftState, _meta: &ItemMeta) -> (f64, f64) {
            let has_t1_life = (0..(st.len as usize))
                .any(|i| mod_fam(st.mods[i]) == FAM_GOOD_LIFE && mod_val(st.mods[i]) >= 120);
            let v = if has_t1_life { 140.0 } else { 25.0 };
            (v * 0.9, v)
        }
    }
    let out = run_expectimax_with_valuator(st_veiled, meta, &pr, &pools, &HighLifeVal, 3);
    let top = out
        .ranked_lines
        .first()
        .expect("ranked lines must be non-empty");
    assert!(
        top.action.to_ascii_lowercase().contains("unveil"),
        "Solver must recommend Unveiling (with or without Echo) on unrevealed Desecrated Prefix, got kind={} action={}",
        top.kind,
        top.action
    );
    assert!(
        !out.ranked_lines
            .iter()
            .any(|l| l.action.to_ascii_lowercase().contains("omen of light")),
        "Omen of Light must not appear anywhere in ranked moves for unrevealed veiled mod"
    );

    // Once revealed (FLG_DESEC without FLG_VEILED), Omen of Light + Annul MUST remain legal!
    let st_revealed = CraftState::from_slice(&[
        pack_mod(0, FAM_FLAT_AR, 2, 60, 69, 0),
        pack_mod(0, FAM_DEAD_P, 5, 35, 163, 0),
        pack_mod(0, FAM_GOOD_MANA, 5, 1, 25, FLG_DESEC),
        pack_mod(1, FAM_GOOD_INT, 7, 15, 13, FLG_FRAC),
        pack_mod(1, FAM_MELEE_LVL, 1, 75, 2, 0),
        pack_mod(1, FAM_HORROR, 1, 1, 60, FLG_CRAFTED),
    ]);
    legal_actions_with_pools(&st_revealed, &meta, &pr, Some(&pools), &mut acts);
    assert!(
        acts.iter().any(|a| a.kind == ACT_OMEN_LIGHT),
        "Omen of Light + Annul must remain legal once the Desecrated mod is revealed"
    );
}

#[test]
fn p0_2_cycle_finisher_excludes_essence_of_the_breach_on_fractured_ring() {
    let mut pr = SolverPrices::test_fixture();
    pr.prices_chaos
        .insert("essence of the breach".into(), 20.0);
    pr.prices_chaos
        .insert("perfect essence of abrasion".into(), 2.0);
    pr.prices_chaos
        .insert("omen of sinistral necromancy".into(), 5.0);
    pr.prices_chaos.insert("preserved collarbone".into(), 2.0);

    let mut pools = ModPools {
        p0: vec![
            PoolEntry {
                weight: 1000.0,
                mod_u64: pack_mod(0, FAM_GOOD_LIFE, 1, 60, 120, 0),
                catalyst_mask: 0,
                group_id: 1,
            },
            PoolEntry {
                weight: 1000.0,
                mod_u64: pack_mod(0, FAM_FLAT_ELE, 1, 75, 40, 0),
                catalyst_mask: 0,
                group_id: 2,
            },
        ],
        caps: SlotCapabilities::fallback(SLOT_RING, Some("Ring")),
        ..ModPools::default()
    };
    pools.caps.from_poe2db = true;
    pools.caps.has_desecrated_p = true;
    pools.caps.essences = vec![EssenceEntry {
        name: "Essence of the Breach".into(),
        mod_text: "+20% to Maximum Quality".into(),
        side: 1,
        fam: FAM_CRAFTED_CHASE,
        tier: 1,
        ilvl: 1,
        val: 20,
        is_greater: false,
        is_perfect: true,
        is_alloy: false,
    }];
    pools.caps.cycle_essences[0] = vec![CycleEssenceEntry {
        name: "Perfect Essence of Abrasion".into(),
        family_str: "PhysicalDamage".into(),
        fam_id: FAM_DEAD_P,
    }];

    let meta = ItemMeta {
        slot_id: SLOT_RING,
        ilvl: 82,
        fractured_item: true,
        ..ItemMeta::default()
    };
    // 2 fractured prefixes + 1 unfractured dead prefix + 3 unfractured suffixes
    let st = CraftState::from_slice(&[
        pack_mod(0, FAM_FLAT_ATK, 1, 75, 30, FLG_FRAC),
        pack_mod(0, FAM_GOOD_MANA, 1, 60, 100, FLG_FRAC),
        pack_mod(0, FAM_DEAD_P, 4, 30, 0, 0),
        pack_mod(1, FAM_GOOD_RES_T1, 1, 75, 42, 0),
        pack_mod(1, FAM_GOOD_INT, 1, 65, 30, 0),
        pack_mod(1, FAM_DEAD_S, 4, 25, 0, 0),
    ]);

    struct BreachBonusVal;
    impl LeafValuator for BreachBonusVal {
        fn eval_state(&self, st: &CraftState, _meta: &ItemMeta) -> (f64, f64) {
            let has_breach = (0..(st.len as usize))
                .any(|i| mod_fam(st.mods[i]) == FAM_CRAFTED_CHASE);
            let has_life =
                (0..(st.len as usize)).any(|i| mod_fam(st.mods[i]) == FAM_GOOD_LIFE);
            let v = 5.0 + if has_life { 4.0 } else { 0.0 } + if has_breach { 50.0 } else { 0.0 };
            (v * 0.9, v)
        }
    }

    let rep = run_expectimax_with_valuator(st, meta, &pr, &pools, &BreachBonusVal, 2);
    for line in &rep.ranked_lines {
        assert!(
            line.ev_d < 15.0,
            "Cycle / post-cycle finisher MUST NOT illegally value Essence of the Breach on already-fractured Ring: line={} ev={}",
            line.action,
            line.ev_d
        );
    }
}

#[test]
fn p0_3_abstract_state_preserves_hybrid_defence_prefixes_and_all_ele_res() {
    let st = CraftState::from_slice(&[
        pack_mod(0, FAM_PCT_AR_ES, 1, 75, 95, 0),
        pack_mod(0, FAM_PCT_EV_ES, 1, 75, 95, 0),
        pack_mod(0, FAM_HYB_ES_FLAT, 1, 75, 45, 0),
        pack_mod(1, FAM_ALL_RES, 1, 75, 48, 0),
    ]);
    let abs = abstract_state(&st);
    let fams: Vec<u8> = (0..(abs.len as usize))
        .map(|i| mod_fam(abs.mods[i]))
        .collect();
    assert!(fams.contains(&FAM_PCT_AR_ES), "FAM_PCT_AR_ES dropped: {fams:?}");
    assert!(fams.contains(&FAM_PCT_EV_ES), "FAM_PCT_EV_ES dropped: {fams:?}");
    assert!(fams.contains(&FAM_HYB_ES_FLAT), "FAM_HYB_ES_FLAT dropped: {fams:?}");
    assert!(fams.contains(&FAM_ALL_RES), "FAM_ALL_RES dropped: {fams:?}");

    let st2 = CraftState::from_slice(&[
        pack_mod(0, FAM_PCT_AR_EV, 1, 75, 95, 0),
        pack_mod(0, FAM_PCT_AR_EV_ES, 1, 75, 95, 0),
    ]);
    let abs2 = abstract_state(&st2);
    let fams2: Vec<u8> = (0..(abs2.len as usize))
        .map(|i| mod_fam(abs2.mods[i]))
        .collect();
    assert!(fams2.contains(&FAM_PCT_AR_EV), "FAM_PCT_AR_EV dropped: {fams2:?}");
    assert!(
        fams2.contains(&FAM_PCT_AR_EV_ES),
        "FAM_PCT_AR_EV_ES dropped: {fams2:?}"
    );
}

#[test]
fn p1_14_non_chaos_fam_desec_s_does_not_block_void_flux_or_fabricate_res() {
    let pr = SolverPrices::test_fixture();
    let meta = ItemMeta {
        slot_id: SLOT_RING,
        ilvl: 82,
        explicit_ele_mask: (1 << 0) | (1 << 4),
        ..ItemMeta::default()
    };

    // Non-Chaos FAM_DESEC_S (val == 0) must NOT block Void Flux and must NOT fabricate +15 Chaos Res.
    let st_non_chaos = CraftState::from_slice(&[
        pack_mod(1, FAM_GOOD_RES_T1, 1, 75, 42, 0),
        pack_mod(1, FAM_DESEC_S, 1, 65, 0, FLG_DESEC),
    ]);
    let mut acts = Vec::new();
    legal_actions(&st_non_chaos, &meta, &pr, &mut acts);
    assert!(
        acts.iter().any(|a| a.kind == ACT_VOID_FLUX),
        "Non-Chaos FAM_DESEC_S (val == 0) must NOT block Void Flux"
    );
    let mut feats = [0.0f64; crate::gbdt::MAX_SLOT_FEATURES];
    build_feature_vec_into(&st_non_chaos, &meta, FeaturizeMode::Projected, &mut feats);
    assert_eq!(
        feats[10], 0.0,
        "Non-Chaos FAM_DESEC_S (val == 0) must NOT fabricate Chaos Res"
    );

    // Real Dual Ele+Chaos FAM_DESEC_S (val == 16) MUST still block Void Flux and contribute +16 Chaos Res.
    let st_dual_chaos = CraftState::from_slice(&[
        pack_mod(1, FAM_GOOD_RES_T1, 1, 75, 42, 0),
        pack_mod(1, FAM_DESEC_S, 1, 65, 16, FLG_DESEC),
    ]);
    legal_actions(&st_dual_chaos, &meta, &pr, &mut acts);
    assert!(
        !acts.iter().any(|a| a.kind == ACT_VOID_FLUX),
        "Dual Ele+Chaos FAM_DESEC_S (val > 0) MUST still block Void Flux"
    );
    build_feature_vec_into(&st_dual_chaos, &meta, FeaturizeMode::Projected, &mut feats);
    assert_eq!(
        feats[10], 16.0,
        "Dual Ele+Chaos FAM_DESEC_S (val == 16) must contribute +16 Chaos Res"
    );
}

#[test]
fn p2_16_essence_desec_cycle_bone_cost_and_decode_pool_parity() {
    let meta = ItemMeta {
        slot_id: SLOT_BODY,
        ilvl: 82,
        fractured_item: true,
        ..ItemMeta::default()
    };
    let st = CraftState::from_slice(&[
        pack_mod(0, FAM_FLAT_ES, 1, 75, 90, FLG_FRAC),
        pack_mod(0, FAM_PCT_ES, 1, 75, 95, FLG_FRAC),
        pack_mod(0, FAM_DEAD_P, 4, 30, 0, 0),
        pack_mod(1, FAM_GOOD_RES_T1, 1, 75, 42, 0),
    ]);

    // Case 1: Only Ancient Rib priced (Preserved Rib absent) -> grade_perfect == true & Ancient pool (min_ilvl 40)
    let mut pr_anc = SolverPrices::test_fixture();
    pr_anc.prices_chaos.remove("preserved rib");
    pr_anc.prices_chaos.insert("ancient rib".into(), 12.0);
    let mut acts = Vec::new();
    legal_actions(&st, &meta, &pr_anc, &mut acts);
    let cyc_anc = acts
        .iter()
        .find(|a| a.kind == ACT_ESSENCE_DESEC_CYCLE_P)
        .copied()
        .expect("Cycle P must be emitted when Ancient Rib is priced");
    assert!(
        cyc_anc.grade_perfect,
        "Cycle P must set grade_perfect=true when priced with Ancient Rib"
    );
    match crate::orbs::decode_orb_op(&cyc_anc, &meta) {
        crate::orbs::OrbOp::EssenceDesecCycle {
            bone_name,
            min_ilvl,
            ..
        } => {
            assert_eq!(bone_name, "Ancient Rib");
            assert_eq!(min_ilvl, 40);
        }
        other => panic!("expected EssenceDesecCycle, got {other:?}"),
    }

    // Case 2: Preserved Rib cheaper than Ancient Rib -> grade_perfect == false & Preserved pool (min_ilvl 0)
    let mut pr_pres = SolverPrices::test_fixture();
    pr_pres.prices_chaos.insert("preserved rib".into(), 2.0);
    pr_pres.prices_chaos.insert("ancient rib".into(), 12.0);
    legal_actions(&st, &meta, &pr_pres, &mut acts);
    let cyc_pres = acts
        .iter()
        .find(|a| a.kind == ACT_ESSENCE_DESEC_CYCLE_P)
        .copied()
        .expect("Cycle P must be emitted when Preserved Rib is priced");
    assert!(
        !cyc_pres.grade_perfect,
        "Cycle P must set grade_perfect=false when Preserved Rib is cheaper"
    );
    match crate::orbs::decode_orb_op(&cyc_pres, &meta) {
        crate::orbs::OrbOp::EssenceDesecCycle {
            bone_name,
            min_ilvl,
            ..
        } => {
            assert_eq!(bone_name, "Preserved Rib");
            assert_eq!(min_ilvl, 0);
        }
        other => panic!("expected EssenceDesecCycle, got {other:?}"),
    }
}

#[test]
fn p2_18_lowest_ilvl_zero_handling_and_no_paid_noop_ele_fluxes_in_search() {
    let pr = SolverPrices::test_fixture();
    let meta = ItemMeta {
        slot_id: SLOT_RING,
        ilvl: 82,
        explicit_ele_mask: (1 << 0) | (1 << 4),
        ..ItemMeta::default()
    };

    // 1a. Crafted mod with ilvl == 0 is treated as ilvl 1 Whittle-magnet (NOT silently skipped!)
    let st_crafted_zero = CraftState::from_slice(&[
        pack_mod(0, FAM_GOOD_LIFE, 2, 50, 80, 0),
        pack_mod(1, FAM_HORROR, 1, 0, 60, FLG_CRAFTED),
    ]);
    let (idxs, cnt, lo_i) = crate::orbs::select_remove_indices(
        &st_crafted_zero,
        crate::orbs::RemoveSelector::LowestIlvl(crate::orbs::SideFilter::Any),
    );
    assert_eq!(cnt, 1);
    assert_eq!(lo_i, 1);
    assert_eq!(mod_fam(st_crafted_zero.mods[idxs[0]]), FAM_HORROR);

    // 1b. Non-crafted unmapped mod with ilvl == 0 bails conservatively (cnt == 0, lo_i == 0)
    let st_unmapped_zero = CraftState::from_slice(&[
        pack_mod(0, FAM_GOOD_LIFE, 2, 50, 80, 0),
        pack_mod(1, FAM_DEAD_S, 4, 0, 0, 0),
    ]);
    let (_, cnt2, lo_i2) = crate::orbs::select_remove_indices(
        &st_unmapped_zero,
        crate::orbs::RemoveSelector::LowestIlvl(crate::orbs::SideFilter::Any),
    );
    assert_eq!(cnt2, 0);
    assert_eq!(lo_i2, 0);

    // 2. Non-Void Elemental Fluxes must NEVER appear in Expectimax ranked lines (paid no-op)
    let st_fire = CraftState::from_slice(&[
        pack_mod(0, FAM_FLAT_ES, 1, 60, 50, 0),
        pack_mod(1, FAM_GOOD_RES_T1, 1, 82, 43, 0),
    ]);
    let pools = ModPools::default();
    let rep = run_expectimax(st_fire, meta, &pr, &pools, None, 1);
    assert!(
        !rep.ranked_lines.iter().any(|l| matches!(
            l.kind.as_str(),
            "BLAZING_FLUX" | "CHILLING_FLUX" | "CRACKLING_FLUX"
        )),
        "Paid no-op elemental fluxes must not appear in Expectimax ranked lines: {:?}",
        rep.ranked_lines
            .iter()
            .map(|l| &l.kind)
            .collect::<Vec<_>>()
    );
}

#[test]
fn p2_19_frontier_fm_reveal_cycle_and_mdp_frontier_auto_reveal() {
    let mut pr = SolverPrices::test_fixture();
    pr.prices_chaos
        .insert("omen of sinistral necromancy".into(), 2.0);
    pr.prices_chaos.insert("preserved rib".into(), 1.0);
    pr.prices_chaos
        .insert("perfect essence of the body".into(), 1.0);

    let es_entries = vec![
        PoolEntry {
            weight: 1000.0,
            mod_u64: pack_mod(0, FAM_FLAT_ES, 1, 75, 95, 0),
            catalyst_mask: 0,
            group_id: 1,
        },
        PoolEntry {
            weight: 1000.0,
            mod_u64: pack_mod(0, FAM_PCT_ES, 1, 75, 100, 0),
            catalyst_mask: 0,
            group_id: 2,
        },
        PoolEntry {
            weight: 1000.0,
            mod_u64: pack_mod(0, FAM_HYB_STUN, 1, 75, 45, 0),
            catalyst_mask: 0,
            group_id: 3,
        },
    ];
    let mut pools = ModPools {
        p0: es_entries.clone(),
        p35: es_entries.clone(),
        p50: es_entries,
        caps: SlotCapabilities::fallback(SLOT_BODY, Some("Body Armour (INT)")),
        ..ModPools::default()
    };
    pools.caps.from_poe2db = true;
    pools.caps.has_desecrated_p = true;

    let meta = ItemMeta {
        slot_id: SLOT_BODY,
        base_es: 200,
        ilvl: 82,
        sockets: 2,
        actual_sockets: 2,
        quality: 20,
        actual_quality: 20,
        ..ItemMeta::default()
    };

    // Pending Forgemark veil state: at depth 0, auto-reveal MUST evaluate through `eval_leaf_with_cycle`
    // (producing higher EV when double-fracture cycle can finish the 3rd prefix!).
    let st_fm_veiled = CraftState::from_slice(&[
        pack_mod(0, FAM_HIDE35_VEIL, 0, 35, 0, FLG_FM_VEILED),
        pack_mod(0, FAM_HIDE35_VEIL, 0, 35, 0, FLG_FM_VEILED),
        pack_mod(0, FAM_DEAD_P, 5, 20, 0, 0),
        pack_mod(1, FAM_GOOD_RES_T1, 1, 75, 42, 0),
    ]);
    struct TripleEsVal;
    impl LeafValuator for TripleEsVal {
        fn eval_state(&self, st: &CraftState, _meta: &ItemMeta) -> (f64, f64) {
            let es_cnt = (0..(st.len as usize))
                .filter(|&i| {
                    matches!(
                        mod_fam(st.mods[i]),
                        FAM_FLAT_ES | FAM_PCT_ES | FAM_HYB_STUN
                    )
                })
                .count();
            let v = match es_cnt {
                3 => 30.0,
                2 => 8.0,
                1 => 2.0,
                _ => 1.0,
            };
            (v * 0.9, v)
        }
    }
    let exp = run_expectimax_with_valuator(st_fm_veiled, meta, &pr, &pools, &TripleEsVal, 1);
    let top_ev = exp.ranked_lines.first().map(|l| l.ev_d).unwrap_or(0.0);
    assert!(
        top_ev > 12.0,
        "Forgemark reveal at frontier must capture post-reveal Essence-Desecration Cycle EV (>12d), got {top_ev}"
    );

    // MdpFrontierExpectimax with tiny max_states forces veiled state onto truncated frontier;
    // frontier solve(d=0) MUST auto-reveal FLG_VEILED instead of valuing the veiled placeholder as 0!
    let st_veiled = CraftState::from_slice(&[
        pack_mod(0, FAM_DESEC_VEIL_P, 0, 65, 0, FLG_DESEC | FLG_VEILED),
        pack_mod(1, FAM_GOOD_RES_T1, 1, 75, 42, 0),
    ]);
    let mdp = run_mdp(st_veiled, meta, &pr, &pools, None, 2, 10, 0);
    assert!(
        mdp.optimal_ev_d >= mdp.current_value_d,
        "MDP frontier auto-reveal must never degrade below STOP EV"
    );
}

#[test]
fn ring_optional_catalyst_finishing_cost_never_crushes_positive_ring_to_vendor() {
    use super::expectimax::apply_finishing_cost_net;

    // Below catalyst breakeven (e.g. Skull Circle gross 0.40d vs 1.15d 40x Necrotic Catalyst):
    // must retain smooth positive un-catalyzed resale value rather than collapsing to 0.00d VENDOR!
    let net_low = apply_finishing_cost_net(0.40, 1.15, 0.0, SLOT_RING);
    assert!(
        net_low > 0.10 && net_low < 0.40,
        "Positive-value Q0 Ring below catalyst cost must not crush to 0.00d (got {net_low})"
    );
    // Monotonicity across breakeven
    let net_mid = apply_finishing_cost_net(1.50, 1.15, 0.0, SLOT_RING);
    let net_hi = apply_finishing_cost_net(4.00, 1.15, 0.0, SLOT_RING);
    assert!(net_low < net_mid && net_mid < net_hi);
    // Above breakeven (raw >= 1.54 * fin): exact full catalyst cost deduction!
    assert!(
        (net_hi - 2.85).abs() < 1e-6,
        "Above breakeven, full catalyst cost must be deducted (got {net_hi})"
    );
    // Amulet (+3->+4 Breach) still deducts full catalyst cost normally
    assert!((apply_finishing_cost_net(18.0, 0.97, 0.0, SLOT_AMULET) - 17.03).abs() < 1e-6);
}
