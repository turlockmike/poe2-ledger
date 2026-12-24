//! Comprehensive integration & parity test suite for `poe2-craft-solver`.

use std::collections::HashMap;
use std::path::PathBuf;

use poe2_craft_solver::gbdt::N_FEATURES;
use poe2_craft_solver::state::*;
use poe2_craft_solver::*;

/// Build a valid `POE2TR02` binary buffer in memory for deterministic hermetic testing.
/// Each slot entry is `(slot_id, q25_baseline, q50_baseline, split_feature, split_thr, left_delta, right_delta)`.
fn build_synthetic_poe2tr02(entries: &[(u32, f64, f64, u8, f64, f64, f64)]) -> Vec<u8> {
    let mut buf = Vec::new();
    buf.extend_from_slice(b"POE2TR02");
    buf.extend_from_slice(&(entries.len() as u32).to_le_bytes());
    buf.extend_from_slice(&(N_FEATURES as u32).to_le_bytes());

    for &(slot_id, b25, b50, feat, thr, left_v, right_v) in entries {
        buf.extend_from_slice(&slot_id.to_le_bytes());
        for baseline in [b25, b50] {
            buf.extend_from_slice(&baseline.to_le_bytes());
            buf.extend_from_slice(&1u32.to_le_bytes()); // 1 tree
            buf.extend_from_slice(&3u32.to_le_bytes()); // 3 nodes: root + 2 leaves
            buf.extend_from_slice(&0u32.to_le_bytes()); // root offset = 0

            // Node 0: split node (is_leaf=0, feat, pad, pad, left=1, right=2, thr)
            buf.push(0);
            buf.push(feat);
            buf.push(0);
            buf.push(0);
            buf.extend_from_slice(&1u32.to_le_bytes());
            buf.extend_from_slice(&2u32.to_le_bytes());
            buf.extend_from_slice(&thr.to_le_bytes());

            // Node 1: left leaf
            buf.push(1);
            buf.push(0);
            buf.push(0);
            buf.push(0);
            buf.extend_from_slice(&0u32.to_le_bytes());
            buf.extend_from_slice(&0u32.to_le_bytes());
            buf.extend_from_slice(&left_v.to_le_bytes());

            // Node 2: right leaf
            buf.push(1);
            buf.push(0);
            buf.push(0);
            buf.push(0);
            buf.extend_from_slice(&0u32.to_le_bytes());
            buf.extend_from_slice(&0u32.to_le_bytes());
            buf.extend_from_slice(&right_v.to_le_bytes());
        }
    }
    buf
}

fn build_synthetic_poe2db() -> Poe2Db {
    let json = r#"{
      "_meta": {"version": "synthetic"},
      "Boots (INT)": {
        "prefix": [
          {
            "family": "MovementVelocity",
            "tiers": [
              {"ilvl": 82, "weight": 1000, "weight_known": true, "str": "35% increased Movement Speed", "name": "Hellion's"},
              {"ilvl": 65, "weight": 1000, "weight_known": true, "str": "30% increased Movement Speed", "name": "Cheetah's"}
            ]
          },
          {
            "family": "BaseLocalDefences",
            "tiers": [
              {"ilvl": 65, "weight": 1000, "weight_known": true, "str": "+(48—60) to maximum Energy Shield", "name": "Resplendent"},
              {"ilvl": 54, "weight": 1000, "weight_known": true, "str": "+(38—47) to maximum Energy Shield", "name": "Incandescent"}
            ]
          },
          {
            "family": "DefencesPercent",
            "tiers": [
              {"ilvl": 60, "weight": 1000, "weight_known": true, "str": "(80—100)% increased Energy Shield", "name": "Unassailable"}
            ]
          },
          {
            "family": "IncreasedLife",
            "tiers": [
              {"ilvl": 65, "weight": 1000, "weight_known": true, "str": "+(140—159) to maximum Life", "name": "Athlete's"}
            ]
          },
          {
            "family": "IncreasedMana",
            "tiers": [
              {"ilvl": 44, "weight": 1000, "weight_known": true, "str": "+(80—95) to maximum Mana", "name": "Aqua"}
            ]
          }
        ],
        "suffix": [
          {
            "family": "FireResistance",
            "tiers": [
              {"ilvl": 60, "weight": 1000, "weight_known": true, "str": "+(36—40)% to Fire Resistance", "name": "of Magma"}
            ]
          },
          {
            "family": "ColdResistance",
            "tiers": [
              {"ilvl": 50, "weight": 1000, "weight_known": true, "str": "+(31—35)% to Cold Resistance", "name": "of the Polar Bear"}
            ]
          },
          {
            "family": "LifeRegeneration",
            "tiers": [
              {"ilvl": 28, "weight": 1000, "weight_known": true, "str": "(4.0—6.0) Life Regeneration per second", "name": "of the Newt"}
            ]
          }
        ]
      },
      "Ring": {
        "prefix": [
          {
            "family": "IncreasedLife",
            "tiers": [
              {"ilvl": 50, "weight": 1000, "weight_known": true, "str": "+(70—89) to maximum Life", "name": "Vigorous"},
              {"ilvl": 8, "weight": 1000, "weight_known": true, "str": "+(10—19) to maximum Life", "name": "Lizard's"}
            ]
          },
          {
            "family": "LightRadius",
            "tiers": [
              {"ilvl": 12, "weight": 1000, "weight_known": true, "str": "+12 to Light Radius", "name": "Shining"}
            ]
          },
          {
            "family": "Accuracy",
            "tiers": [
              {"ilvl": 10, "weight": 1000, "weight_known": true, "str": "+18 to Accuracy Rating", "name": "Sturdy"}
            ]
          }
        ],
        "suffix": [
          {
            "family": "LifeRegeneration",
            "tiers": [
              {"ilvl": 12, "weight": 1000, "weight_known": true, "str": "2.1 Life Regeneration per second", "name": "of the Newt"}
            ]
          },
          {
            "family": "Strength",
            "tiers": [
              {"ilvl": 10, "weight": 1000, "weight_known": true, "str": "+7 to Strength", "name": "of the Brute"}
            ]
          },
          {
            "family": "ReducedAttrReq",
            "tiers": [
              {"ilvl": 15, "weight": 1000, "weight_known": true, "str": "15% reduced Attribute Requirements", "name": "of the Worthy"}
            ]
          }
        ]
      },
      "Wand": {
        "prefix": [
          {
            "family": "SpellSkills",
            "tiers": [
              {"ilvl": 72, "weight": 500, "weight_known": true, "str": "+3 to Level of all Chaos Spell Skills", "name": "Cataclysmic"}
            ]
          },
          {
            "family": "GainExtraLight",
            "tiers": [
              {"ilvl": 75, "weight": 1000, "weight_known": true, "str": "Gain (28—30)% of Damage as Extra Lightning Damage", "name": "Stormbound"}
            ]
          },
          {
            "family": "IncreasedMana",
            "tiers": [
              {"ilvl": 65, "weight": 1000, "weight_known": true, "str": "+(150—164) to maximum Mana", "name": "Blue"}
            ]
          }
        ],
        "suffix": [
          {
            "family": "SpellCrit",
            "tiers": [
              {"ilvl": 60, "weight": 1000, "weight_known": true, "str": "(54—59)% increased Critical Hit Chance for Spells", "name": "of Ruin"}
            ]
          }
        ]
      },
      "Bow": {
        "prefix": [
          {
            "family": "PhysPct",
            "tiers": [
              {"ilvl": 78, "weight": 500, "weight_known": true, "str": "(200—220)% increased Physical Damage", "name": "Tyrannical"}
            ]
          }
        ],
        "suffix": [
          {
            "family": "ProjSkills",
            "tiers": [
              {"ilvl": 81, "weight": 250, "weight_known": true, "str": "+4 to Level of all Projectile Skills", "name": "of Mastery"}
            ]
          },
          {
            "family": "AttackSpeed",
            "tiers": [
              {"ilvl": 77, "weight": 1000, "weight_known": true, "str": "(20—24)% increased Attack Speed", "name": "of Celebration"}
            ]
          }
        ]
      }
    }"#;
    Poe2Db::load_from_str(json).expect("synthetic poe2db parses")
}

#[test]
fn test_1_eagle_road_boot_visual_slots_and_target_ids() {
    let boot_txt = concat!(
        "Item Class: Boots\nRarity: Rare\nEagle Road\nSekhema Sandals\n--------\n",
        "Energy Shield: 83\nItem Level: 81\n--------\n",
        "{ Prefix Modifier \"Aqua\" (Tier: 4) — Mana }\n+87(80-95) to maximum Mana\n",
        "{ Prefix Modifier \"Athlete's\" (Tier: 1) — Life }\n+142(140-159) to maximum Life\n",
        "{ Prefix Modifier \"Cheetah's\" (Tier: 2) — Speed }\n30% increased Movement Speed\n",
        "{ Suffix Modifier \"of the Polar Bear\" (Tier: 3) — Cold, Resistance }\n+34(31-35)% to Cold Resistance\n",
        "{ Suffix Modifier \"of the Newt\" (Tier: 6) — Life }\n5.2 Life Regeneration per second\n",
        "{ Suffix Modifier \"of Magma\" (Tier: 2) — Fire, Resistance }\n+38(36-40)% to Fire Resistance\n",
    );

    let bin = build_synthetic_poe2tr02(&[(SLOT_BOOTS as u32, 0.4, 0.7, 0, 200.0, 0.0, 1.8)]);
    let bank = GbdtBank::load_from_bytes(&bin).expect("load synthetic bank");
    let pdb = build_synthetic_poe2db();
    let mut engine = CraftSolverEngine::from_parts(Some(bank), pdb, SolverPrices::test_fixture());

    let report = engine
        .solve_item(boot_txt, 2, true)
        .expect("Eagle Road boot solves cleanly");

    assert_eq!(report.slot_key, "Boots (INT)");
    assert_eq!(report.visual_slots.prefixes.len(), 3);
    assert_eq!(report.visual_slots.suffixes.len(), 3);
    assert_eq!(report.visual_slots.max_p, 3);
    assert_eq!(report.visual_slots.max_s, 3);

    // Exact item display order preserved (NOT canonicalized!)
    assert!(report.visual_slots.prefixes[0].text.contains("Max Mana"));
    assert_eq!(report.visual_slots.prefixes[0].status, "dead");
    assert!(report.visual_slots.prefixes[2].text.contains("Move Speed"));
    assert_eq!(report.visual_slots.prefixes[2].status, "keep");
    assert!(report.visual_slots.suffixes[1].text.contains("Life Regen/s"));
    assert_eq!(report.visual_slots.suffixes[1].status, "dead");

    let by_kind: HashMap<&str, &RankedMove> = report
        .ranked_lines
        .iter()
        .map(|ln| (ln.kind.as_str(), ln))
        .collect();

    let eldra = by_kind.get("ELDRA").expect("ELDRA action present");
    assert_eq!(eldra.target_slot_id, "S1");
    assert!(eldra.target_mod_text.contains("Life Regen/s"));
    assert_eq!(eldra.short_name, "Bloodvial of Eldra");
    assert_eq!(eldra.target_mode, "remove");

    let hide = by_kind.get("HIDE_35").expect("HIDE_35 action present");
    assert_eq!(hide.target_slot_id, "P0");
    assert!(hide.target_mod_text.contains("Max Mana"));
    assert_eq!(hide.short_name, "Incurable Hide");
    assert_eq!(hide.target_mode, "remove");

    let stop = by_kind.get("STOP").expect("STOP action present");
    assert_eq!(stop.short_name, "Sell As-Is");

    // Verify MDP summary populated when include_mdp = true
    let mdp = report.mdp.as_ref().expect("MDP summary present");
    assert!(mdp.states_in_mdp >= 1);
    assert!(!mdp.ranked_lines.is_empty());
}

#[test]
fn test_2_chaos_only_wand_corruption_song_anti_synergy() {
    let wand_txt = concat!(
        "Item Class: Wands\nRarity: Rare\nCorruption Song\nAttuned Wand\n--------\n",
        "Item Level: 82\n--------\n",
        "{ Prefix Modifier \"Stormbound\" (Tier: 1) }\nGain 29(28-30)% of Damage as Extra Lightning Damage\n",
        "{ Prefix Modifier \"Cataclysmic\" (Tier: 2) }\n+3 to Level of all Chaos Spell Skills\n",
        "{ Prefix Modifier \"Blue\" (Tier: 1) }\n+155(150-164) to maximum Mana\n",
        "{ Suffix Modifier \"of Ruin\" (Tier: 2) }\n58(54-59)% increased Critical Hit Chance for Spells\n",
    );

    let pdb = build_synthetic_poe2db();
    let parsed = parse_poe2_item(wand_txt, &pdb).expect("parse Corruption Song");
    assert_eq!(parsed.slot_key, "Wand");

    let (st, meta) = state_from_parsed(&parsed);
    let x = build_feature_vec(&st, &meta);

    // +3 Chaos Spell * 0.75 -> round(2.25) = 2
    assert_eq!(x[15] as i32, 2, "Chaos-only spell_lvl scaled 0.75x");
    // Gain 29% Extra Lightning -> raw 29*1.5=44 -> scaled *0.20 = 9
    assert_eq!(x[18] as i32, 9, "Extra Lightning scaled 0.20x on Chaos wand");
    // 58% Spell Crit * 0.50 -> 29
    assert_eq!(x[22] as i32, 29, "Spell Crit scaled 0.50x on Chaos wand");
    // +155 Mana untouched
    assert_eq!(x[4] as i32, 155);

    // Contrast: +3 All Spell Skills wand must NOT apply Chaos-only anti-synergy discount!
    let all_spell_wand = wand_txt.replace("Chaos Spell Skills", "Spell Skills");
    let parsed_all = parse_poe2_item(&all_spell_wand, &pdb).expect("parse All-Spell wand");
    let (st_all, meta_all) = state_from_parsed(&parsed_all);
    let x_all = build_feature_vec(&st_all, &meta_all);
    assert_eq!(x_all[15] as i32, 3);
    assert_eq!(x_all[18] as i32, 44);
    assert_eq!(x_all[22] as i32, 58);
}

#[test]
fn test_3_high_dps_bow_723_dps_parsing_and_passthrough() {
    let bow_txt = concat!(
        "Item Class: Bows\nRarity: Rare\nGale String\nGemini Bow\n--------\n",
        "Quality: +20% (augmented)\n",
        "Physical Damage: 240-440 (augmented)\n",
        "Elemental Damage: 60-120 (augmented)\n",
        "Attacks per Second: 1.68 (augmented)\n",
        "Sockets: S S\nItem Level: 82\n--------\n",
        "{ Prefix Modifier \"Tyrannical\" (Tier: 1) }\n210% increased Physical Damage\n",
        "{ Suffix Modifier \"of Mastery\" (Tier: 1) }\n+4 to Level of all Projectile Skills\n",
        "{ Suffix Modifier \"of Celebration\" (Tier: 1) }\n22% increased Attack Speed\n",
    );

    let pdb = build_synthetic_poe2db();
    let parsed = parse_poe2_item(bow_txt, &pdb).expect("parse high-DPS bow");
    // Phys avg = 340 * 1.68 = 571.2, Ele avg = 90 * 1.68 = 151.2, Total = 722.4 (~723 DPS)
    assert!((parsed.phys_dps - 571.2).abs() < 0.2, "phys_dps={}", parsed.phys_dps);
    assert!((parsed.ele_dps - 151.2).abs() < 0.2, "ele_dps={}", parsed.ele_dps);
    assert!((parsed.total_dps - 722.4).abs() < 0.2, "total_dps={}", parsed.total_dps);

    let (st, meta) = state_from_parsed(&parsed);
    assert_eq!(meta.slot_id, SLOT_BOW);
    assert_eq!(meta.sockets, 2);
    // Actual mode passes through observed Q20 DPS verbatim (722 / 571 / 151);
    // Projected mode projects 2 Greater/Perfect Iron Runes onto the 2 empty sockets!
    let x_actual = build_feature_vec_with_mode(&st, &meta, FeaturizeMode::Actual);
    assert_eq!(x_actual[0] as i32, 722);
    assert_eq!(x_actual[1] as i32, 571);
    assert_eq!(x_actual[2] as i32, 151);
    assert_eq!(x_actual[16] as i32, 4); // +4 Proj Skills
    assert_eq!(x_actual[8] as i32, 22); // 22% Attack Speed
    assert_eq!(x_actual[19] as i32, 210); // 210% Phys Dmg
    let x_proj = build_feature_vec(&st, &meta);
    assert!(
        x_proj[0] > x_actual[0] && projected_es(&st, &meta, true) > x_proj[0] as i32,
        "Projected mode must project Iron Runes onto 2 empty Bow sockets (actual={}, proj_g={}, proj_p={})",
        x_actual[0],
        x_proj[0],
        projected_es(&st, &meta, true)
    );
}

#[test]
fn test_4_breach_ring_and_mnemonic_ring_parity() {
    let breach_txt = concat!(
        "Item Class: Rings\nRarity: Rare\nGrim Loop\nBreach Ring\n--------\n",
        "Item Level: 80\n--------\n+20% to Maximum Quality (implicit)\n--------\n",
        "38% increased Lightning Damage\n26% increased Chaos Damage\n",
    );
    let sapphire_txt = concat!(
        "Item Class: Rings\nRarity: Rare\nCold Band\nSapphire Ring\n--------\n",
        "Item Level: 80\n--------\n+24% to Cold Resistance (implicit)\n--------\n",
        "38% increased Lightning Damage\n26% increased Chaos Damage\n",
    );
    let mnemonic_txt = concat!(
        "Item Class: Rings\nRarity: Rare\nMind Loop\nMnemonic Ring\n--------\n",
        "Item Level: 82\n--------\n",
        "{ Prefix Modifier \"Zaffre\" (Tier: 1) }\n+165 to maximum Mana\n",
    );

    let pdb = build_synthetic_poe2db();
    let (st_br, meta_br) = state_from_parsed(&parse_poe2_item(breach_txt, &pdb).unwrap());
    let (st_sp, meta_sp) = state_from_parsed(&parse_poe2_item(sapphire_txt, &pdb).unwrap());
    let (st_mn, meta_mn) = state_from_parsed(&parse_poe2_item(mnemonic_txt, &pdb).unwrap());

    assert!(meta_br.is_breach_ring);
    assert!(!meta_br.is_mnemonic_ring);
    assert!(meta_br.quality >= 40);
    let x_br = build_feature_vec(&st_br, &meta_br);
    assert_eq!(x_br[25], 1.0, "Breach Ring sets has_horror=1");
    assert_eq!(x_br[27], 0.0);

    assert!(!meta_sp.is_breach_ring);
    assert_eq!(meta_sp.quality, 20);
    let x_sp = build_feature_vec(&st_sp, &meta_sp);
    assert_eq!(x_sp[25], 0.0, "Sapphire Ring must NOT set has_horror");

    assert!(meta_mn.is_mnemonic_ring);
    assert!(!meta_mn.is_breach_ring);
    let x_mn = build_feature_vec(&st_mn, &meta_mn);
    assert_eq!(x_mn[27], 1.0, "Mnemonic Ring sets has_cb=1");
    assert_eq!(x_mn[25], 0.0);
    assert_eq!(x_mn[4] as i32, 165);
}

#[test]
fn test_5_junk_under_2c_ring_vendor_for_gold() {
    let junk_ring = concat!(
        "Item Class: Rings\nRarity: Rare\nWoe Band\nIron Ring\n--------\n",
        "Item Level: 75\n--------\n",
        "{ Prefix Modifier \"Shining\" (Tier: 7) }\n+12 to Light Radius\n",
        "{ Prefix Modifier \"Sturdy\" (Tier: 8) }\n+18 to Accuracy Rating\n",
        "{ Prefix Modifier \"Lizard's\" (Tier: 7) }\n+14 to maximum Life\n",
        "{ Suffix Modifier \"of the Newt\" (Tier: 7) }\n2.1 Life Regeneration per second\n",
        "{ Suffix Modifier \"of the Brute\" (Tier: 7) }\n+7 to Strength\n",
        "{ Suffix Modifier \"of the Worthy\" (Tier: 7) }\n15% reduced Attribute Requirements\n",
    );

    // Ring GBDT predicting ~0.04d (ln(1.04) ≈ 0.0392) for junk -> 0.04 * 22.5 = 0.90c < 2.0c!
    let bin = build_synthetic_poe2tr02(&[(SLOT_RING as u32, 0.03, 0.04, 3, 100.0, 0.0, 0.05)]);
    let bank = GbdtBank::load_from_bytes(&bin).expect("load ring bank");
    let pdb = build_synthetic_poe2db();
    let prices = SolverPrices::from_currency_rates(22.5, 250.0);
    let mut engine = CraftSolverEngine::from_parts(Some(bank), pdb, prices);

    let report = engine
        .solve_item(junk_ring, 1, false)
        .expect("junk ring solves");

    assert!(
        report.current_value_d * report.chaos_per_div < 2.0,
        "expected < 2c, got {:.2}c",
        report.current_value_d * report.chaos_per_div
    );
    assert!(report.vendor_for_gold);
    let top = report.ranked_lines.first().expect("at least STOP move");
    assert_eq!(top.kind, "STOP");
    assert_eq!(top.short_name, "Vendor for Gold");
    assert_eq!(top.target_mode, "vendor");
    assert_eq!(top.badge, "< 2c");
    assert!(top.target_mod_text.contains("sell to NPC for Gold"));
}

#[test]
fn test_6_synthetic_explain_reload_and_optional_live_integration() {
    // 6a. Synthetic POE2TR02 explain_one + reload_if_changed verification
    let tmp_dir = std::env::temp_dir().join(format!(
        "poe2_craft_solver_test_{}",
        std::process::id()
    ));
    let _ = std::fs::create_dir_all(&tmp_dir);
    let bin_path = tmp_dir.join("eval_trees_test.bin");
    let db_path = tmp_dir.join("poe2db_test.json");

    // Feature 0 (es_q20) > 250 boosts log1p price by +2.5 (~11d jump!)
    let bin = build_synthetic_poe2tr02(&[(SLOT_BOOTS as u32, 0.5, 0.6, 0, 250.0, 0.0, 2.5)]);
    std::fs::write(&bin_path, &bin).expect("write synthetic bin");
    std::fs::write(&db_path, r#"{"Boots (INT)": {"prefix": [], "suffix": []}}"#)
        .expect("write synthetic db");

    let mut engine = CraftSolverEngine::load(&bin_path, &db_path).expect("load engine from disk");
    assert!(engine.has_gbdt());
    assert!(engine.has_poe2db());
    assert!(!engine.reload_if_changed(), "unchanged files do not reload");

    let mut x = [0.0f64; N_FEATURES];
    x[0] = 320.0;
    let attrs = engine
        .gbdt_bank()
        .unwrap()
        .explain_one(SLOT_BOOTS as usize, &x, 6);
    assert_eq!(attrs.len(), 1);
    assert_eq!(attrs[0].feature, "es_q20");
    assert_eq!(attrs[0].label, "Energy Shield");
    assert!(attrs[0].delta_d > 5.0);

    // Serialization round-trip check on SolveReport
    let bow_txt = concat!(
        "Item Class: Bows\nRarity: Rare\nGale String\nGemini Bow\n--------\n",
        "Physical Damage: 240-440 (augmented)\n",
        "Attacks per Second: 1.68 (augmented)\n",
        "Sockets: S S\nItem Level: 82\n",
    );
    let rep = engine.solve_item(bow_txt, 1, false).expect("solve bow");
    let rep_json = serde_json::to_string(&rep).expect("serialize SolveReport");
    let rep_back: SolveReport = serde_json::from_str(&rep_json).expect("deserialize SolveReport");
    assert_eq!(rep_back.slot_key, "Bow");

    let _ = std::fs::remove_dir_all(&tmp_dir);

    // 6b. Optional live artifact integration test if env vars or LOCALAPPDATA artifacts exist
    let live_pair: Option<(PathBuf, PathBuf)> =
        match (std::env::var("POE2_CRAFT_GBDT_PATH"), std::env::var("POE2_CRAFT_POE2DB_PATH")) {
            (Ok(g), Ok(d)) => {
                let gp = PathBuf::from(g);
                let dp = PathBuf::from(d);
                if gp.exists() && dp.exists() {
                    Some((gp, dp))
                } else {
                    None
                }
            }
            _ => std::env::var("LOCALAPPDATA").ok().and_then(|la| {
                let dir = PathBuf::from(la)
                    .join("poe2-ledger")
                    .join("leagues")
                    .join("conquerors_of_wraeclast");
                let gp = dir.join("eval_trees_1_0.bin");
                let dp = dir.join("poe2db_1_0.json");
                if gp.exists() && dp.exists() {
                    Some((gp, dp))
                } else {
                    None
                }
            }),
        };

    if let Some((gp, dp)) = live_pair {
        let mut live_eng = CraftSolverEngine::load(&gp, &dp).expect("load live artifacts");
        assert!(live_eng.gbdt_bank().unwrap().loaded_slot_count() >= 20);
        assert!(live_eng.poe2db().slot_count() >= 50);

        let boot_txt = concat!(
            "Item Class: Boots\nRarity: Rare\nEagle Road\nSekhema Sandals\n--------\n",
            "Energy Shield: 83\nItem Level: 81\n--------\n",
            "{ Prefix Modifier \"Aqua\" (Tier: 4) — Mana }\n+87(80-95) to maximum Mana\n",
            "{ Prefix Modifier \"Athlete's\" (Tier: 1) — Life }\n+142(140-159) to maximum Life\n",
            "{ Prefix Modifier \"Cheetah's\" (Tier: 2) — Speed }\n30% increased Movement Speed\n",
            "{ Suffix Modifier \"of the Polar Bear\" (Tier: 3) — Cold, Resistance }\n+34(31-35)% to Cold Resistance\n",
            "{ Suffix Modifier \"of the Newt\" (Tier: 6) — Life }\n5.2 Life Regeneration per second\n",
            "{ Suffix Modifier \"of Magma\" (Tier: 2) — Fire, Resistance }\n+38(36-40)% to Fire Resistance\n",
        );
        let live_rep = live_eng
            .solve_item(boot_txt, 2, true)
            .expect("live Eagle Road solve");
        assert!(!live_rep.ranked_lines.is_empty());
        assert!(!live_rep.eval_attribution.is_empty());
        assert!(live_rep.mdp.is_some());

        // Live parity: Corruption Song anti-synergy +3 wand must remain finite, sane,
        // and price strictly below a synergistic +5 Spell Wand (resilient to live market drift).
        let wand_txt = concat!(
            "Item Class: Wands\nRarity: Rare\nCorruption Song\nAttuned Wand\n--------\n",
            "Item Level: 82\n--------\n",
            "{ Prefix Modifier \"Stormbound\" (Tier: 1) }\nGain 29(28-30)% of Damage as Extra Lightning Damage\n",
            "{ Prefix Modifier \"Cataclysmic\" (Tier: 2) }\n+3 to Level of all Chaos Spell Skills\n",
            "{ Prefix Modifier \"Blue\" (Tier: 1) }\n+155(150-164) to maximum Mana\n",
            "{ Suffix Modifier \"of Ruin\" (Tier: 2) }\n58(54-59)% increased Critical Hit Chance for Spells\n",
        );
        let wand_rep = live_eng.solve_item(wand_txt, 1, false).expect("live wand solve");
        let strong_wand_txt = concat!(
            "Item Class: Wands\nRarity: Rare\nTempest Spire\nAttuned Wand\n--------\n",
            "Item Level: 82\n--------\n",
            "{ Prefix Modifier \"Tempest's\" (Tier: 1) }\n+5 to Level of all Lightning Spell Skills\n",
            "{ Prefix Modifier \"Runic\" (Tier: 1) }\n105(100-109)% increased Spell Damage\n",
            "{ Prefix Modifier \"Stormbound\" (Tier: 1) }\nGain 29(28-30)% of Damage as Extra Lightning Damage\n",
            "{ Suffix Modifier \"of Finesse\" (Tier: 1) }\n28(26-29)% increased Cast Speed\n",
            "{ Suffix Modifier \"of Ruin\" (Tier: 1) }\n95(90-99)% increased Critical Hit Chance for Spells\n",
        );
        let strong_wand_rep = live_eng
            .solve_item(strong_wand_txt, 1, false)
            .expect("live strong +5 wand solve");
        assert!(
            wand_rep.current_value_d.is_finite()
                && wand_rep.current_value_d >= 0.0
                && wand_rep.current_value_d < 15.0,
            "live weak wand value out of sane bounds: {:.2}d",
            wand_rep.current_value_d
        );
        assert!(
            strong_wand_rep.current_value_d.is_finite()
                && strong_wand_rep.current_value_d > wand_rep.current_value_d,
            "strong +5 wand ({:.2}d) must price strictly above weak anti-synergy +3 wand ({:.2}d)",
            strong_wand_rep.current_value_d,
            wand_rep.current_value_d
        );

        // Live parity: 723-DPS Bow > 25.0d
        let live_bow = concat!(
            "Item Class: Bows\nRarity: Rare\nGale String\nGemini Bow\n--------\n",
            "Quality: +20% (augmented)\n",
            "Physical Damage: 240-440 (augmented)\n",
            "Elemental Damage: 60-120 (augmented)\n",
            "Attacks per Second: 1.68 (augmented)\n",
            "Sockets: S S\nItem Level: 82\n--------\n",
            "{ Prefix Modifier \"Tyrannical\" (Tier: 1) }\n210% increased Physical Damage\n",
            "{ Suffix Modifier \"of Mastery\" (Tier: 1) }\n+4 to Level of all Projectile Skills\n",
            "{ Suffix Modifier \"of Celebration\" (Tier: 1) }\n22% increased Attack Speed\n",
        );
        let bow_rep = live_eng.solve_item(live_bow, 1, false).expect("live bow solve");
        assert!(bow_rep.current_value_d > 25.0, "live bow={:.2}d", bow_rep.current_value_d);

        // Live parity: Junk < 2c Ring -> Vendor for Gold
        let junk_ring = concat!(
            "Item Class: Rings\nRarity: Rare\nWoe Band\nIron Ring\n--------\n",
            "Item Level: 75\n--------\n",
            "{ Prefix Modifier \"Shining\" (Tier: 7) }\n+12 to Light Radius\n",
            "{ Prefix Modifier \"Sturdy\" (Tier: 8) }\n+18 to Accuracy Rating\n",
            "{ Prefix Modifier \"Lizard's\" (Tier: 7) }\n+14 to maximum Life\n",
            "{ Suffix Modifier \"of the Newt\" (Tier: 7) }\n2.1 Life Regeneration per second\n",
            "{ Suffix Modifier \"of the Brute\" (Tier: 7) }\n+7 to Strength\n",
            "{ Suffix Modifier \"of the Worthy\" (Tier: 7) }\n15% reduced Attribute Requirements\n",
        );
        let junk_rep = live_eng.solve_item(junk_ring, 1, false).expect("live junk ring solve");
        assert!(junk_rep.vendor_for_gold, "live junk ring value={:.3}d", junk_rep.current_value_d);
        assert_eq!(junk_rep.ranked_lines[0].short_name, "Vendor for Gold");
        assert_eq!(junk_rep.ranked_lines[0].target_mode, "vendor");
    }
}

#[test]
fn test_jewel_minion_isolation_pillar_monotonicity_and_parity() {
    let pdb = build_synthetic_poe2db();

    // 1. Minion jewel mods MUST route strictly to minion_lvl (idx 14), never player crit/AS/bow_proj_dmg.
    let minion_sapphire_txt = concat!(
        "Item Class: Jewels\nRarity: Rare\nDread Heart\nSapphire Jewel\n--------\n",
        "Item Level: 80\n--------\n",
        "{ Prefix Modifier \"Shimmering\" (Tier: 1) }\n18% increased maximum Energy Shield\n",
        "{ Prefix Modifier \"Calling\" (Tier: 1) }\nMinions deal 11% increased Damage\n",
        "{ Suffix Modifier \"of Savagery\" (Tier: 1) }\nMinions have 24% increased Critical Damage Bonus\n",
        "{ Suffix Modifier \"of Momentum\" (Tier: 1) }\nMinions have 4% increased Attack and Cast Speed\n",
    );
    let parsed_min = parse_poe2_item(minion_sapphire_txt, &pdb).expect("parse minion sapphire");
    let (st_min, meta_min) = state_from_parsed(&parsed_min);
    let x_min = build_feature_vec(&st_min, &meta_min);
    assert_eq!(meta_min.slot_id, SLOT_JEWEL);
    assert!((x_min[0] - 18.0).abs() < 1e-6, "es_q20={}", x_min[0]);
    assert!((x_min[14] - 47.0).abs() < 1e-6, "minion_lvl={}", x_min[14]); // 11 + 24 + 4*3
    assert!((x_min[8]).abs() < 1e-6, "attack_speed must stay 0, got {}", x_min[8]);
    assert!((x_min[21]).abs() < 1e-6, "bow_proj_dmg must stay 0, got {}", x_min[21]);
    assert!((x_min[22]).abs() < 1e-6, "crit_chance must stay 0, got {}", x_min[22]);
    assert!((x_min[23]).abs() < 1e-6, "crit_multi must stay 0, got {}", x_min[23]);
    assert!((x_min[15]).abs() < 1e-6, "spell_lvl must stay unpolluted 0, got {}", x_min[15]);
    assert!((x_min[20]).abs() < 1e-6, "flat_atk_dmg must stay unpolluted 0, got {}", x_min[20]);

    // 2. Mixed 3-mod caster + minion crit sapphire MUST have caster_pillars=3, crit_multi=0, minion_lvl=21.
    let mixed_txt = concat!(
        "Item Class: Jewels\nRarity: Rare\nGloom Eye\nSapphire Jewel\n--------\n",
        "Item Level: 80\n--------\n",
        "{ Prefix Modifier \"Shimmering\" (Tier: 1) }\n18% increased maximum Energy Shield\n",
        "{ Prefix Modifier \"Runic\" (Tier: 1) }\n11% increased Spell Damage\n",
        "{ Suffix Modifier \"of Enchanting\" (Tier: 1) }\n3% increased Cast Speed\n",
        "{ Suffix Modifier \"of Savagery\" (Tier: 1) }\nMinions have 21% increased Critical Damage Bonus\n",
    );
    let (st_mix, meta_mix) = state_from_parsed(&parse_poe2_item(mixed_txt, &pdb).expect("parse mixed"));
    let x_mix = build_feature_vec(&st_mix, &meta_mix);
    assert!((x_mix[14] - 21.0).abs() < 1e-6);
    assert!((x_mix[23]).abs() < 1e-6);
    assert!((x_mix[15]).abs() < 1e-6);

    // 3. 3-mod vs 4-mod BiS Sapphire pillar separation + strict feature monotonicity
    let sap_3_txt = concat!(
        "Item Class: Jewels\nRarity: Rare\nRune Shard\nSapphire Jewel\n--------\n",
        "Item Level: 80\n--------\n",
        "{ Prefix Modifier \"Shimmering\" (Tier: 1) }\n16% increased maximum Energy Shield\n",
        "{ Prefix Modifier \"Runic\" (Tier: 1) }\n11% increased Spell Damage\n",
        "{ Suffix Modifier \"of Potency\" (Tier: 1) }\n17% increased Critical Damage Bonus\n",
    );
    let sap_4_txt = concat!(
        "Item Class: Jewels\nRarity: Rare\nRune Shard\nSapphire Jewel\n--------\n",
        "Item Level: 80\n--------\n",
        "{ Prefix Modifier \"Shimmering\" (Tier: 1) }\n16% increased maximum Energy Shield\n",
        "{ Prefix Modifier \"Runic\" (Tier: 1) }\n11% increased Spell Damage\n",
        "{ Suffix Modifier \"of Potency\" (Tier: 1) }\n17% increased Critical Damage Bonus\n",
        "{ Suffix Modifier \"of Enchanting\" (Tier: 1) }\n4% increased Cast Speed\n",
    );
    let (st_3, meta_3) = state_from_parsed(&parse_poe2_item(sap_3_txt, &pdb).expect("parse 3-mod"));
    let (st_4, meta_4) = state_from_parsed(&parse_poe2_item(sap_4_txt, &pdb).expect("parse 4-mod"));
    let x_3 = build_feature_vec(&st_3, &meta_3);
    let x_4 = build_feature_vec(&st_4, &meta_4);
    assert!((x_3[15]).abs() < 1e-6);
    assert!((x_4[15]).abs() < 1e-6);
    for i in 0..28 {
        assert!(x_4[i] >= x_3[i], "monotonicity violated at feature {i}: {} < {}", x_4[i], x_3[i]);
    }

    // 4. 4-mod Attack Emerald Jewel (Bow Dmg + AS + Crit Multi + MS) -> raw unscaled features
    let em_4_txt = concat!(
        "Item Class: Jewels\nRarity: Rare\nEagle Eye\nEmerald Jewel\n--------\n",
        "Item Level: 80\n--------\n",
        "{ Prefix Modifier \"Fletching\" (Tier: 1) }\n12% increased Damage with Bows\n",
        "{ Suffix Modifier \"of Zeal\" (Tier: 1) }\n4% increased Attack Speed\n",
        "{ Suffix Modifier \"of Potency\" (Tier: 1) }\n18% increased Critical Damage Bonus\n",
        "{ Suffix Modifier \"of Speed\" (Tier: 1) }\n2% increased Movement Speed\n",
    );
    let (st_em, meta_em) = state_from_parsed(&parse_poe2_item(em_4_txt, &pdb).expect("parse emerald"));
    let x_em = build_feature_vec(&st_em, &meta_em);
    assert!((x_em[6] - 2.0).abs() < 1e-6, "emerald move_speed={}", x_em[6]);
    assert!((x_em[8] - 4.0).abs() < 1e-6, "emerald attack_speed={}", x_em[8]);
    assert!((x_em[21] - 12.0).abs() < 1e-6, "emerald bow_dmg={}", x_em[21]);
    assert!((x_em[23] - 18.0).abs() < 1e-6, "emerald crit_multi={}", x_em[23]);
}

#[test]
fn test_ring_deconflation_breach_mnemonic_mce_aoe_mana_regen() {
    let pdb = build_synthetic_poe2db();

    // 1. High-end Breach Ring (85d archetype: %MaxMana + >=18% MCE + T1 Mana + Cast Speed)
    let breach_85d_txt = concat!(
        "Item Class: Rings\nRarity: Rare\nTempest Coil\nBreach Ring\n--------\n",
        "Quality: +40%\nItem Level: 82\n--------\n",
        "+20% to Maximum Quality (implicit)\n--------\n",
        "36% increased Mana Cost Efficiency of Spells\n",
        "+247 to maximum Mana\n",
        "7% increased maximum Mana (desecrated)\n",
        "18% increased Cast Speed\n",
        "+32 to Strength\n",
        "+40% to Fire Resistance\n",
    );
    let p_br85 = parse_poe2_item(breach_85d_txt, &pdb).expect("parse 85d breach ring");
    let (st_br85, meta_br85) = state_from_parsed(&p_br85);
    let x_br85 = build_feature_vec(&st_br85, &meta_br85);
    assert_eq!(meta_br85.slot_id, SLOT_RING);
    assert!((x_br85[4] - 247.0).abs() < 1e-6, "mana={}", x_br85[4]);
    assert!((x_br85[7] - 18.0).abs() < 1e-6, "cast_speed={}", x_br85[7]);
    assert!((x_br85[9] - 40.0).abs() < 1e-6, "ele_res={}", x_br85[9]);
    assert!((x_br85[11] - 32.0).abs() < 1e-6, "all_attr={}", x_br85[11]);
    assert!((x_br85[13] - 7.0).abs() < 1e-6, "ring %MaxMana -> x[13], got {}", x_br85[13]);
    assert!((x_br85[18]).abs() < 1e-6, "MCE must NOT leak into spell_dmg, got {}", x_br85[18]);
    assert!((x_br85[19] - 36.0).abs() < 1e-6, "ring MCE -> x[19], got {}", x_br85[19]);
    assert!((x_br85[25] - 1.0).abs() < 1e-6, "Breach Ring sets has_horror=1");
    assert!((x_br85[26] - 1.0).abs() < 1e-6, "MCE >= 18 sets has_cbf_chill=1");
    assert!((x_br85[27] - 1.0).abs() < 1e-6, "%MaxMana >= 6 sets has_cb_immune=1");

    // 2. 20d Breach Ring archetype (plain Ctrl+C with Skill Speed suffix -> exact 3P / 3S layout)
    let breach_20d_txt = concat!(
        "Item Class: Rings\nRarity: Rare\nCarrion Whorl\nBreach Ring\n--------\n",
        "Item Level: 82\n--------\n",
        "+20% to Maximum Quality (implicit)\n--------\n",
        "+147 to maximum Mana\n",
        "29% increased Mana Cost Efficiency of Spells\n",
        "7% increased maximum Mana (desecrated)\n",
        "17% increased Cast Speed\n",
        "+22 to Strength\n",
        "5% increased Skill Speed\n",
    );
    let p_br20 = parse_poe2_item(breach_20d_txt, &pdb).expect("parse 20d breach ring");
    assert_eq!(p_br20.prefixes().len(), 3, "expected 3 prefixes, got {:?}", p_br20.prefixes());
    assert_eq!(p_br20.suffixes().len(), 3, "expected 3 suffixes, got {:?}", p_br20.suffixes());
    let (st_br20, meta_br20) = state_from_parsed(&p_br20);
    let x_br20 = build_feature_vec(&st_br20, &meta_br20);
    assert!((x_br20[13] - 7.0).abs() < 1e-6);
    assert!((x_br20[19] - 29.0).abs() < 1e-6);
    assert!((x_br20[26] - 1.0).abs() < 1e-6);
    assert!((x_br20[27] - 1.0).abs() < 1e-6);

    // 3. 5d Mnemonic Ring (5% implicit + 6% explicit = 11% total, plain Ctrl+C AND Ctrl+Alt+C!)
    let mn_5d_plain = concat!(
        "Item Class: Rings\nRarity: Rare\nPlague Twirl\nMnemonic Ring\n--------\n",
        "Item Level: 82\n--------\n",
        "5% increased maximum Mana (implicit)\n--------\n",
        "+88 to maximum Mana\n",
        "26% increased Mana Cost Efficiency of Spells\n",
        "6% increased maximum Mana (desecrated)\n",
        "14% increased Critical Spell Damage Bonus\n",
    );
    let mn_5d_adv_both = concat!(
        "Item Class: Rings\nRarity: Rare\nPlague Twirl\nMnemonic Ring\n--------\n",
        "Item Level: 82\n--------\n",
        "{ Implicit Modifier — Mana }\n5(4-7)% increased maximum Mana (implicit)\n--------\n",
        "{ Prefix Modifier \"Zaffre\" (Tier: 2) }\n+88 to maximum Mana\n",
        "{ Prefix Modifier \"Frugal\" (Tier: 1) }\n26% increased Mana Cost Efficiency of Spells\n",
        "{ Desecrated Prefix Modifier \"of the Mind\" (Tier: 1) }\n6(4-7)% increased maximum Mana\n",
        "{ Suffix Modifier \"of Potency\" (Tier: 3) }\n14% increased Critical Spell Damage Bonus\n",
    );
    let mn_5d_adv_notag = concat!(
        "Item Class: Rings\nRarity: Rare\nPlague Twirl\nMnemonic Ring\n--------\n",
        "Item Level: 82\n--------\n",
        "{ Implicit Modifier — Mana }\n5(4-7)% increased maximum Mana\n--------\n",
        "{ Prefix Modifier \"Zaffre\" (Tier: 2) }\n+88 to maximum Mana\n",
        "{ Prefix Modifier \"Frugal\" (Tier: 1) }\n26% increased Mana Cost Efficiency of Spells\n",
        "{ Desecrated Prefix Modifier \"of the Mind\" (Tier: 1) }\n6(4-7)% increased maximum Mana\n",
        "{ Suffix Modifier \"of Potency\" (Tier: 3) }\n14% increased Critical Spell Damage Bonus\n",
    );
    for (label, txt) in [
        ("plain", mn_5d_plain),
        ("adv_with_tag", mn_5d_adv_both),
        ("adv_no_tag", mn_5d_adv_notag),
    ] {
        let parsed = parse_poe2_item(txt, &pdb).expect(label);
        assert_eq!(parsed.mods.len(), 4, "{label}: implicit must NOT occupy explicit mod slot");
        let (st, meta) = state_from_parsed(&parsed);
        let x = build_feature_vec(&st, &meta);
        assert!(
            (x[13] - 11.0).abs() < 1e-6,
            "{label}: expected 5% implicit + 6% explicit = 11%, got {}",
            x[13]
        );
        assert!((x[19] - 26.0).abs() < 1e-6, "{label}: MCE x[19]={}", x[19]);
        assert!((x[26] - 1.0).abs() < 1e-6, "{label}: MCE>=18 x[26]={}", x[26]);
        assert!((x[27] - 1.0).abs() < 1e-6, "{label}: %MaxMana>=6 x[27]={}", x[27]);
    }

    // 4. Threshold & deconflation checks:
    //    - 5% implicit only Mnemonic Ring -> x[13]=5, x[27]=0 (strict >=6 gate!)
    //    - 15% MCE (<18%) -> x[19]=15, x[26]=0, x[18]=0 (never leaks into SpellDmg!)
    //    - Spell AoE 12% -> x[15]=12, x[18]=0 (never leaks into SpellDmg!)
    //    - Mana Regen 70% -> 0.35x = 25 into x[4] (not 70!)
    let mn_5pct_mce15_txt = concat!(
        "Item Class: Rings\nRarity: Rare\nGale Band\nMnemonic Ring\n--------\n",
        "Item Level: 82\n--------\n",
        "5% increased maximum Mana (implicit)\n--------\n",
        "15% increased Mana Cost Efficiency of Spells\n",
        "Spell Skills have 12% increased Area of Effect\n",
        "70% increased Mana Regeneration Rate\n",
    );
    let (st_sub, meta_sub) = state_from_parsed(&parse_poe2_item(mn_5pct_mce15_txt, &pdb).unwrap());
    let x_sub = build_feature_vec(&st_sub, &meta_sub);
    assert!((x_sub[13] - 5.0).abs() < 1e-6, "5% implicit -> x[13]=5, got {}", x_sub[13]);
    assert!((x_sub[27]).abs() < 1e-6, "5% < 6% must NOT set x[27]=1, got {}", x_sub[27]);
    assert!((x_sub[19] - 15.0).abs() < 1e-6, "15% MCE -> x[19]=15, got {}", x_sub[19]);
    assert!((x_sub[26]).abs() < 1e-6, "15% MCE < 18% must NOT set x[26]=1, got {}", x_sub[26]);
    assert!((x_sub[15] - 12.0).abs() < 1e-6, "Ring Spell AoE -> x[15]=12, got {}", x_sub[15]);
    assert!((x_sub[18]).abs() < 1e-6, "Ring MCE & AoE must NOT leak into x[18], got {}", x_sub[18]);
    assert!((x_sub[4] - 25.0).abs() < 1e-6, "Ring Mana Regen 70% * 0.35 = 25, got {}", x_sub[4]);

    // 5. Synthetic GBDT regression guard: Ring GBDT splitting on x[19] (MCE >= 18) and x[13] (%MaxMana >= 6)
    //    must value 85d Breach, 20d Breach, and 5d Mnemonic high (NOT Vendor / 0-2d!).
    let bin = build_synthetic_poe2tr02(&[(SLOT_RING as u32, 0.01, 0.02, 19, 20.0, 0.0, 3.0)]);
    let bank = GbdtBank::load_from_bytes(&bin).expect("load synthetic ring bank");
    let mut eng = CraftSolverEngine::from_parts(Some(bank), pdb, SolverPrices::test_fixture());
    for (label, txt) in [
        ("85d Breach", breach_85d_txt),
        ("20d Breach", breach_20d_txt),
        ("5d Mnemonic plain", mn_5d_plain),
        ("5d Mnemonic adv", mn_5d_adv_both),
    ] {
        let rep = eng.solve_item(txt, 1, false).expect(label);
        assert!(
            !rep.vendor_for_gold && rep.current_value_d >= 10.0,
            "{label} must NOT collapse to Vendor/1-2d, got {:.2}d (vendor={})",
            rep.current_value_d,
            rep.vendor_for_gold
        );
    }
}

#[test]
fn test_zero_drift_20slot_bug_fixes_1_to_15() {
    let pdb = build_synthetic_poe2db();

    // #1a: Flat+Pct ES must NEVER merge as a hybrid; 7-line Opulent Gloves merges %ES+Life hybrid instead
    let gloves_7line = concat!(
        "Item Class: Gloves\nRarity: Rare\nOnslaught Fingers\nOpulent Gloves\n--------\n",
        "Energy Shield: 275 (augmented)\nSockets: S S\n--------\nItem Level: 82\n--------\n",
        "Gain 53 Life per enemy killed (fractured)\n",
        "+55 to maximum Energy Shield\n",
        "38% increased Energy Shield\n",
        "+40 to maximum Life\n",
        "15% increased Rarity of Items found\n",
        "73% increased Energy Shield (desecrated)\n",
        "60% increased effect of Socketed Augment Items (crafted)\n",
    );
    let p_gl = parse_poe2_item(gloves_7line, &pdb).unwrap();
    assert_eq!(p_gl.mods.len(), 6, "38% ES + +40 Life merges into 6 mods");
    let (st_gl, meta_gl) = state_from_parsed(&p_gl);
    let x_gl_proj = build_feature_vec(&st_gl, &meta_gl);
    let x_gl_act = build_feature_vec_with_mode(&st_gl, &meta_gl, FeaturizeMode::Actual);
    assert!(x_gl_proj[0] >= 300.0, "flat +55 ES preserved, got {}", x_gl_proj[0]);
    assert!((x_gl_proj[3] - 40.0).abs() < 1e-6, "hybrid +40 Life preserved, got {}", x_gl_proj[3]);
    assert!((x_gl_act[0] - 330.0).abs() < 1e-6, "Actual mode Q20 ES=275*1.2=330, got {}", x_gl_act[0]);

    // #1b + #6: Corrupted 7-line Spear (AS + Companion AS hybrid) preserves observed DPS & sockets
    let spear_corr = concat!(
        "Item Class: Spears\nRarity: Rare\nMind Edge\nGrand Spear\n--------\n",
        "Quality: +27% (augmented)\nPhysical Damage: 275-449 (augmented)\n",
        "Attacks per Second: 1.60 (augmented)\nElemental Damage: 77-121 (augmented)\n",
        "Sockets: S\n--------\nItem Level: 82\n--------\n",
        "20% increased Physical Damage (rune)\n--------\n",
        "Inflicts Corrupted Blood equal to 34% of Physical Hit Damage (fractured)\n",
        "165% increased Physical Damage\n",
        "Adds 77 to 121 Fire Damage\n",
        "Leeches 9.32% of Physical Damage as Life\n",
        "14% increased Attack Speed (desecrated)\n",
        "Companions have 15% increased Attack Speed (desecrated)\n",
        "Adds 20 to 40 Physical Damage (crafted)\n--------\nCorrupted\n",
    );
    let p_sp = parse_poe2_item(spear_corr, &pdb).unwrap();
    let (st_sp, meta_sp) = state_from_parsed(&p_sp);
    let x_sp = build_feature_vec(&st_sp, &meta_sp);
    assert!((x_sp[0] - 738.0).abs() <= 1.0, "corrupted spear total DPS ~738, got {}", x_sp[0]);
    assert!((x_sp[8] - 14.0).abs() < 1e-6, "player AS=14 (not companion 15), got {}", x_sp[8]);
    assert!((x_sp[20] - 129.0).abs() <= 0.5, "flat_atk_dmg=99+30=129, got {}", x_sp[20]);

    // #2: Implicits (Solar Amulet +15 Spirit; Belt Has 2 Charm Slots + +1 Charm Slot = 3)
    let solar_am = concat!(
        "Item Class: Amulets\nRarity: Rare\nSpirit Torque\nSolar Amulet\n--------\n",
        "Item Level: 82\n--------\n+15 to Spirit (implicit)\n--------\n+45 to Spirit\n",
    );
    let (st_am, meta_am) = state_from_parsed(&parse_poe2_item(solar_am, &pdb).unwrap());
    let x_am = build_feature_vec(&st_am, &meta_am);
    assert!((x_am[5] - 60.0).abs() < 1e-6, "Solar Amulet 15 implicit + 45 explicit = 60, got {}", x_am[5]);

    let belt_3c = concat!(
        "Item Class: Belts\nRarity: Rare\nBramble Clasp\nMail Belt\n--------\n",
        "Item Level: 82\n--------\nHas 2 Charm Slots (implicit)\n--------\n",
        "+120 to maximum Life\n+1 Charm Slot\n",
    );
    let (st_bl, meta_bl) = state_from_parsed(&parse_poe2_item(belt_3c, &pdb).unwrap());
    let x_bl = build_feature_vec(&st_bl, &meta_bl);
    assert!((x_bl[13] - 3.0).abs() < 1e-6, "Belt 2 implicit + 1 explicit = 3 charms, got {}", x_bl[13]);

    // #4 & #5 & #8 & #1: 7-mod Staff with runes (+1 Spell rune = +0.5, +4 All Spell = 5.5, total 6.0,
    // 75% more Spell -> phys_pct, Can have 1 additional Crafted -> has_horror=1, 95% Mana Regen * 0.20 = 19,
    // 7th mod 44% Cast Speed via overflow extra_bonus!)
    let staff_7mod = concat!(
        "Item Class: Staves\nRarity: Rare\nBehemoth Spire\nAshen Staff\n--------\n",
        "Sockets: S S\n--------\nItem Level: 82\n--------\n",
        "Can have 1 additional Crafted Modifier (rune)\n",
        "+1 to Level of all Spell Skills (rune)\n",
        "Bonded: Archon recovery period expires 30% faster (rune)\n--------\n",
        "+24 to Intelligence (fractured)\n",
        "+4 to Level of all Spell Skills\n",
        "95% increased Mana Regeneration Rate\n",
        "Gain 60% of Damage as Extra Fire Damage (desecrated)\n",
        "Gain 13% of Elemental Damage as Extra Cold Damage (crafted)\n",
        "75% more Spell Damage (crafted)\n",
        "44% increased Cast Speed (crafted)\n--------\nCorrupted\n",
    );
    let (st_stf, meta_stf) = state_from_parsed(&parse_poe2_item(staff_7mod, &pdb).unwrap());
    let x_stf = build_feature_vec(&st_stf, &meta_stf);
    assert!((x_stf[15] - 6.0).abs() < 1e-6, "Staff spell_lvl=4+1.5+0.5=6.0, got {}", x_stf[15]);
    assert!((x_stf[19] - 75.0).abs() < 1e-6, "Staff more spell -> phys_pct=75, got {}", x_stf[19]);
    assert!((x_stf[25] - 1.0).abs() < 1e-6, "Staff additional crafted rune -> has_horror=1");
    assert!((x_stf[4] - 19.0).abs() < 1e-6, "Staff mana regen 95*0.20=19, got {}", x_stf[4]);
    assert!((x_stf[7] - 44.0).abs() < 1e-6, "7th mod cast speed preserved via extra_bonus, got {}", x_stf[7]);

    // #4 Wand `% more Spell Damage` -> 1.5x exact f64 (49 * 1.5 = 73.5)
    let wand_more = concat!(
        "Item Class: Wands\nRarity: Rare\nBrood Bite\nDueling Wand\n--------\n",
        "Item Level: 82\n--------\n49% more Spell Damage\n+4 to Level of all Spell Skills\n",
    );
    let (st_wm, meta_wm) = state_from_parsed(&parse_poe2_item(wand_more, &pdb).unwrap());
    let x_wm = build_feature_vec(&st_wm, &meta_wm);
    assert!((x_wm[18] - 73.5).abs() < 1e-6, "Wand 49% more Spell = 73.5, got {}", x_wm[18]);

    // #5 & #9: Sceptre non-Bonded runes + "deal X to Y added" midpoint + reduced MCE ignored
    let sceptre_txt = concat!(
        "Item Class: Sceptres\nRarity: Rare\nArmageddon Chant\nRattling Sceptre\n--------\n",
        "Sockets: S\n--------\nItem Level: 82\n--------\n",
        "30% reduced Mana Cost Efficiency of Command Skills (rune)\n",
        "Minions deal 60% increased Damage with Command Skills (rune)\n",
        "Allies in your Presence have +12% to all Elemental Resistances (rune)\n--------\n",
        "Allies in your Presence deal 26 to 42 added Attack Fire Damage\n",
        "Allies in your Presence deal 3 to 56 added Attack Lightning Damage\n",
    );
    let (st_sc, meta_sc) = state_from_parsed(&parse_poe2_item(sceptre_txt, &pdb).unwrap());
    let x_sc = build_feature_vec(&st_sc, &meta_sc);
    assert!((x_sc[9] - 36.0).abs() < 1e-6, "Sceptre +12 all res rune = 36, got {}", x_sc[9]);
    assert!((x_sc[21] - 60.0).abs() < 1e-6, "Sceptre minion cmd dmg rune = 60, got {}", x_sc[21]);
    assert!((x_sc[20] - 64.0).abs() <= 1.0, "Sceptre deal X to Y added = 34+30=64, got {}", x_sc[20]);
    assert!(x_sc[18].abs() < 1e-6, "reduced MCE must NOT add spell_dmg, got {}", x_sc[18]);

    // #7: Dual-defence `% increased Evasion and Energy Shield` increments BOTH buckets
    let hybrid_body = concat!(
        "Item Class: Body Armours\nRarity: Rare\nPhantom Shroud\nSleek Jacket\n--------\n",
        "Evasion Rating: 400 (augmented)\nEnergy Shield: 160 (augmented)\n--------\n",
        "Item Level: 82\n--------\n80% increased Evasion and Energy Shield\n",
    );
    let (st_hb, meta_hb) = state_from_parsed(&parse_poe2_item(hybrid_body, &pdb).unwrap());
    let (p_es, p_ev, _) = projected_defences(&st_hb, &meta_hb, false);
    assert!(p_es > meta_hb.base_es && p_ev > meta_hb.base_ev, "dual EV/ES must boost both: es={p_es} ev={p_ev}");

    // #10, #11, #12, #13, #14, #15
    let misc_focus = concat!(
        "Item Class: Foci\nRarity: Rare\nMind Ward\nTasalian Focus\n--------\n",
        "Energy Shield: 200\n--------\nItem Level: 82\n--------\n",
        "+20% to Maximum Quality (implicit)\n--------\n",
        "45% increased Spell Damage while on Full Energy Shield\n",
        "+8 to Maximum Rage\n",
        "30% increased Energy Shield Recharge Rate\n",
        "Grants Skill: Purity of Fire\n",
    );
    let (st_mf, meta_mf) = state_from_parsed(&parse_poe2_item(misc_focus, &pdb).unwrap());
    let x_mf = build_feature_vec(&st_mf, &meta_mf);
    assert!((x_mf[18] - 45.0).abs() < 1e-6, "#12 Full-ES SpellDmg -> x[18]=45, got {}", x_mf[18]);
    assert!(x_mf[17].abs() < 1e-6, "#10 Max Rage ignored off-Jewel, got {}", x_mf[17]);
    assert!(x_mf[11].abs() < 1e-6, "#11 ES Recharge not Good_Int, got {}", x_mf[11]);
    assert!((x_mf[25] - 1.0).abs() < 1e-6, "#13 +20% Max Quality -> has_horror=1");
    assert!((x_mf[26] - 1.0).abs() < 1e-6, "#14 Grants Skill: Purity of Fire -> has_cbf_chill=1");

    let jewel_eff = concat!(
        "Item Class: Jewels\nRarity: Rare\nEmber Shard\nRuby\n--------\n",
        "Item Level: 82\n--------\n",
        "24% increased Effect of Prefixes\n",
        "+3 to Maximum Rage\n",
    );
    let (st_je, meta_je) = state_from_parsed(&parse_poe2_item(jewel_eff, &pdb).unwrap());
    let x_je = build_feature_vec(&st_je, &meta_je);
    assert!((x_je[27] - 1.0).abs() < 1e-6, "#15 Jewel Effect of Prefixes -> has_cb_immune=1");
    assert!((x_je[18] - 24.0).abs() < 1e-6, "#15 Jewel Effect of Prefixes -> unscaled raw 24 spell_dmg, got {}", x_je[18]);
    assert!((x_je[17] - 3.0).abs() < 1e-6, "#10 Jewel Max Rage -> melee_lvl=3, got {}", x_je[17]);
}

#[test]
fn test_quiver_cycle22_features_and_ulaman_double_dip() {
    let pdb = build_synthetic_poe2db();

    // 1. Volant Quiver baseline (NO Ulaman): 25% Arrow Speed implicit + 35% Proj Speed explicit
    //    -> x[6] = 60.0 additive; Feather Fletching 0.5x -> x[21] = 40 (bow dmg) + 30 = 70.0
    //    + 24% Surpassing chance to Pierce -> x[19] = 24.0
    //    + Surpassing chance to fire an additional Projectile -> x[26] = 1.0
    let volant_base = concat!(
        "Item Class: Quivers\nRarity: Rare\nGale Fletch\nVolant Quiver\n--------\n",
        "Item Level: 82\n--------\n",
        "25% increased Arrow Speed (implicit)\n--------\n",
        "35% increased Projectile Speed\n",
        "40% increased Damage with Bow Skills\n",
        "+1 to Level of all Projectile Skills\n",
        "+24% Surpassing chance to Pierce a target\n",
        "Bow Attacks have +45% Surpassing chance to fire an additional Projectile\n",
    );
    let p_base = parse_poe2_item(volant_base, &pdb).unwrap();
    let (st_base, meta_base) = state_from_parsed(&p_base);
    assert_eq!(meta_base.slot_id, SLOT_QUIVER);
    let x_base = build_feature_vec(&st_base, &meta_base);
    assert!((x_base[6] - 60.0).abs() < 1e-6, "Volant implicit 25 + explicit 35 = 60, got {}", x_base[6]);
    assert!((x_base[21] - 40.0).abs() < 1e-6, "Unscaled raw bow dmg = 40, got {}", x_base[21]);
    assert!((x_base[19] - 24.0).abs() < 1e-6, "Pierce 24% -> x[19]=24, got {}", x_base[19]);
    assert!((x_base[26] - 1.0).abs() < 1e-6, "AddProj -> x[26]=1, got {}", x_base[26]);
    assert!(x_base[27].abs() < 1e-6, "No Ulaman -> x[27]=0, got {}", x_base[27]);

    // 2. Ulaman Desecrated Prefix + Ulaman two-additional-projectiles suffix:
    //    25% Arrow Speed implicit + 35% Proj Speed explicit = 60% -> x[27]=1.0, x[21]=40+60=100.0
    let volant_ulaman = concat!(
        "Item Class: Quivers\nRarity: Rare\nStorm Fletch\nVolant Quiver\n--------\n",
        "Item Level: 82\n--------\n",
        "25% increased Arrow Speed (implicit)\n--------\n",
        "35% increased Projectile Speed\n",
        "40% increased Damage with Bow Skills\n",
        "Increases and Reductions to Projectile Speed also apply to Damage with Bows (desecrated)\n",
        "Projectile Attacks have a 12% chance to fire two additional Projectiles while moving (desecrated)\n",
    );
    let (st_ul, meta_ul) = state_from_parsed(&parse_poe2_item(volant_ulaman, &pdb).unwrap());
    let x_ul = build_feature_vec(&st_ul, &meta_ul);
    assert!((x_ul[6] - 60.0).abs() < 1e-6, "Ulaman Volant x[6]=60, got {}", x_ul[6]);
    assert!((x_ul[27] - 1.0).abs() < 1e-6, "Ulaman prefix -> x[27]=1, got {}", x_ul[27]);
    assert!(
        (x_ul[21] - 100.0).abs() < 1e-6,
        "Ulaman couples Proj Speed (60) into BowProjDmg: 40 + 60 = 100, got {}",
        x_ul[21]
    );
    assert!((x_ul[26] - 1.0).abs() < 1e-6, "Ulaman two additional projectiles -> x[26]=1, got {}", x_ul[26]);

    // 3. Penetrating Quiver implicit (+100% Surpassing chance to Pierce) + "Projectiles Pierce an additional Target"
    //    + "Projectiles Pierce 2 additional Targets" + corrupted implicit "Bow Attacks fire an additional Arrow"
    let pen_quiver = concat!(
        "Item Class: Quivers\nRarity: Rare\nNeedle Case\nPenetrating Quiver\n--------\n",
        "Item Level: 82\n--------\n",
        "+100% Surpassing chance to Pierce a target (implicit)\n",
        "Bow Attacks fire an additional Arrow (implicit)\n--------\n",
        "Projectiles Pierce an additional Target\n",
        "Projectiles Pierce 2 additional Targets\n",
        "20% chance to Pierce\n",
    );
    let (st_pen, meta_pen) = state_from_parsed(&parse_poe2_item(pen_quiver, &pdb).unwrap());
    let x_pen = build_feature_vec(&st_pen, &meta_pen);
    assert!(
        (x_pen[19] - 420.0).abs() < 1e-6,
        "100 implicit + 100 an additional + 200 (2 additional) + 20% = 420, got {}",
        x_pen[19]
    );
    assert!((x_pen[26] - 1.0).abs() < 1e-6, "Corrupted implicit additional arrow -> x[26]=1");

    // 4. poe2db range templates classify properly for Quiver solver pool construction
    assert_eq!(
        poe2_craft_solver::parser::classify_universal_mod(
            0,
            "(36—40)% increased projectile speed",
            "ProjectileSpeed",
            1,
            38,
            "Quiver"
        ),
        ("MovementVelocity", 38)
    );
    assert_eq!(
        poe2_craft_solver::parser::classify_universal_mod(
            1,
            "+(24—26)% surpassing chance to pierce a target",
            "ChanceToPierce",
            1,
            25,
            "Quiver"
        ),
        ("PhysPct", 25)
    );
    assert_eq!(
        poe2_craft_solver::parser::classify_universal_mod(
            1,
            "bow attacks have +(41—60)% surpassing chance to fire an additional projectile",
            "AdditionalArrows",
            1,
            50,
            "Quiver"
        ),
        ("Eldra_S", 1)
    );
    assert_eq!(
        poe2_craft_solver::parser::classify_universal_mod(
            0,
            "increases and reductions to projectile speed also apply to damage with bows",
            "ProjectileDamage",
            1,
            0,
            "Quiver"
        ),
        ("Desec_CB", 1)
    );
}

#[test]
fn test_hybrid_armour_flat_defence_no_cross_contamination() {
    let pdb = build_synthetic_poe2db();

    // 1. Direct classify_universal_mod unit checks: primary clause governs family (never cross-contaminates)
    assert_eq!(
        poe2_craft_solver::parser::classify_universal_mod(
            0,
            "+69 to evasion rating + +23 to maximum energy shield",
            "",
            0,
            69,
            "Gloves (DEX/INT)"
        ),
        ("FlatEV", 69)
    );
    assert_eq!(
        poe2_craft_solver::parser::classify_universal_mod(
            0,
            "+149 to armour + +37 to maximum energy shield",
            "",
            0,
            149,
            "Shield"
        ),
        ("FlatAR", 149)
    );
    assert_eq!(
        poe2_craft_solver::parser::classify_universal_mod(
            0,
            "+80 to armour + +60 to evasion rating",
            "",
            0,
            80,
            "Body Armour"
        ),
        ("FlatAR", 80)
    );
    assert_eq!(
        poe2_craft_solver::parser::classify_universal_mod(
            0,
            "+23 to maximum energy shield + +69 to evasion rating",
            "",
            0,
            23,
            "Gloves (DEX/INT)"
        ),
        ("BaseLocalDefences", 23)
    );

    // 2. Real Vaal Wraps (EV/ES gloves, 8-line plain Ctrl+C -> merges +69 EV / +23 ES & 37% EV+ES / +38 Life)
    //    Before fix: ES inflated 130->270 (2.08x) and EV collapsed 412->253!
    let vaal_wraps = concat!(
        "Item Class: Gloves\nRarity: Rare\nHorror Clutches\nVaal Wraps\n--------\n",
        "Quality: +20% (augmented)\nEvasion Rating: 412 (augmented)\nEnergy Shield: 130 (augmented)\n--------\n",
        "Sockets: S\n--------\nItem Level: 82\n--------\n",
        "20% increased Magnitude of Damaging Ailments you inflict (rune)\n",
        "Bonded: 15% increased Duration of Damaging Ailments on Enemies (rune)\n--------\n",
        "37% increased Evasion and Energy Shield (fractured)\n",
        "+38 to maximum Life (fractured)\n",
        "+69 to Evasion Rating\n",
        "+23 to maximum Energy Shield\n",
        "79% increased Evasion and Energy Shield\n",
        "+42% to Cold Resistance\n",
        "+26% to Lightning Resistance\n",
        "Gain Deflection Rating equal to 20% of Evasion Rating\n--------\nFractured Item\n",
    );
    let p_vw = parse_poe2_item(vaal_wraps, &pdb).expect("parse Vaal Wraps");
    let (st_vw, meta_vw) = state_from_parsed(&p_vw);
    assert_eq!(meta_vw.extra_flat_es, 23, "Vaal Wraps secondary +23 ES captured");
    assert_eq!(meta_vw.extra_flat_ev, 0);
    let (vw_es, vw_ev, vw_ar) = projected_defences(&st_vw, &meta_vw, false);
    assert!(
        (130..=150).contains(&vw_es),
        "Vaal Wraps projected ES should be ~141 (130 * 2.34/2.16), NOT 270; got {vw_es}"
    );
    assert!(
        (420..=470).contains(&vw_ev),
        "Vaal Wraps projected EV should be ~446 (412 * 2.34/2.16), NOT 253; got {vw_ev}"
    );
    assert_eq!(vw_ar, 0);

    // 3. Real Sleek Jacket (EV/ES body, 7-line plain Ctrl+C -> merges +150 EV / +45 ES)
    //    Before fix: ES inflated 343->640 (1.87x) and EV collapsed 1127->702!
    let sleek_jacket = concat!(
        "Item Class: Body Armours\nRarity: Rare\nCarrion Salvation\nSleek Jacket\n--------\n",
        "Evasion Rating: 939 (augmented)\nEnergy Shield: 286 (augmented)\n--------\n",
        "Sockets: S S\n--------\nItem Level: 80\n--------\n",
        "36% increased Armour, Evasion and Energy Shield (rune)\n",
        "Bonded: +40 to maximum Life (rune)\n",
        "Bonded: +40 to maximum Mana (rune)\n--------\n",
        "+267 to Stun Threshold (fractured)\n",
        "+150 to Evasion Rating\n",
        "+45 to maximum Energy Shield\n",
        "+186 to maximum Life\n",
        "+36% to Cold Resistance\n",
        "100% increased Evasion and Energy Shield (desecrated)\n",
        "+35% to Lightning Resistance (crafted)\n--------\nFractured Item\n",
    );
    let p_sj = parse_poe2_item(sleek_jacket, &pdb).expect("parse Sleek Jacket");
    let (st_sj, meta_sj) = state_from_parsed(&p_sj);
    assert_eq!(meta_sj.extra_flat_es, 45, "Sleek Jacket secondary +45 ES captured");
    let (sj_es, sj_ev, sj_ar) = projected_defences(&st_sj, &meta_sj, false);
    assert!(
        (330..=360).contains(&sj_es),
        "Sleek Jacket projected ES should match Q20 ~343, NOT 640; got {sj_es}"
    );
    assert!(
        (1080..=1180).contains(&sj_ev),
        "Sleek Jacket projected EV should match Q20 ~1127, NOT 702; got {sj_ev}"
    );
    assert_eq!(sj_ar, 0);

    // 4. Real Deified Crest Shield (AR/ES shield, 7-line plain Ctrl+C -> merges +149 AR / +37 ES)
    //    Before fix: ES inflated 163->478 (2.93x) and AR collapsed 628->282!
    let crest_shield = concat!(
        "Item Class: Shields\nRarity: Rare\nRapture Sanctuary\nDeified Crest Shield\n--------\n",
        "Quality: +20% (augmented)\nBlock chance: 25%\n",
        "Armour: 628 (augmented)\nEnergy Shield: 163 (augmented)\n--------\n",
        "Sockets: S\n--------\nItem Level: 77\n--------\n",
        "+18% to Cold Resistance (rune)\n--------\n",
        "+149 to Armour\n",
        "+37 to maximum Energy Shield\n",
        "106% increased Armour and Energy Shield\n",
        "+125 to maximum Life\n",
        "+15% to all Elemental Resistances\n",
        "+32% to Fire Resistance\n",
        "+23% to Chaos Resistance\n",
    );
    let p_cs = parse_poe2_item(crest_shield, &pdb).expect("parse Deified Crest Shield");
    let (st_cs, meta_cs) = state_from_parsed(&p_cs);
    assert_eq!(meta_cs.extra_flat_es, 37, "Deified Crest Shield secondary +37 ES captured");
    let (cs_es, cs_ev, cs_ar) = projected_defences(&st_cs, &meta_cs, false);
    assert!(
        (165..=190).contains(&cs_es),
        "Deified Crest Shield projected ES should be ~177 (163 * 2.24/2.06), NOT 478; got {cs_es}"
    );
    assert_eq!(cs_ev, 0);
    assert!(
        (650..=710).contains(&cs_ar),
        "Deified Crest Shield projected AR should be ~683 (628 * 2.24/2.06), NOT 282; got {cs_ar}"
    );

    // 5. Unknown base fallback + Advanced Ctrl+Alt+C 2-line hybrid: base back-compute must NOT double-subtract!
    //    True base: ES=40, EV=120. Hybrid prefix: +60 EV / +20 ES. Inc: 100% EV/ES. Q20, 0 sockets (projects 1S=+18%).
    //    Header Q20 observed: ES = (40+20)*2.0*1.2 = 144, EV = (120+60)*2.0*1.2 = 432.
    //    Projected (+18% rune): ES = (40+20)*2.18*1.2 = 157, EV = (120+60)*2.18*1.2 = 471.
    let unknown_adv = concat!(
        "Item Class: Gloves\nRarity: Rare\nTest Clutches\nSynthetic Unknown Wraps\n--------\n",
        "Quality: +20% (augmented)\nEvasion Rating: 432 (augmented)\nEnergy Shield: 144 (augmented)\n--------\n",
        "Item Level: 82\n--------\n",
        "{ Prefix Modifier \"Mysterious\" (Tier: 1) }\n",
        "+60 to Evasion Rating\n",
        "+20 to maximum Energy Shield\n",
        "{ Prefix Modifier \"Seraphim's\" (Tier: 1) }\n",
        "100% increased Evasion and Energy Shield\n",
    );
    let p_unk = parse_poe2_item(unknown_adv, &pdb).expect("parse unknown adv hybrid");
    let (st_unk, meta_unk) = state_from_parsed(&p_unk);
    assert_eq!(meta_unk.base_es, 40, "unknown base ES back-computed without double-subtract");
    assert_eq!(meta_unk.base_ev, 120, "unknown base EV back-computed without double-subtract");
    assert_eq!(meta_unk.extra_flat_es, 20);
    let (u_es, u_ev, _) = projected_defences(&st_unk, &meta_unk, false);
    assert!((u_es - 157).abs() <= 1, "unknown base projected ES ~157, got {u_es}");
    assert!((u_ev - 471).abs() <= 1, "unknown base projected EV ~471, got {u_ev}");
}

#[test]
fn regression_jewellery_belt_no_false_horror_and_ood_anti_vendor_guard() {
    let phoenix_medallion = concat!(
        "Item Class: Amulets\nRarity: Rare\nPhoenix Medallion\nGold Amulet\n--------\n",
        "Item Level: 80\n--------\n",
        "{ Enhancement }\nAllocates Grip of Evil\n--------\n",
        "{ Implicit Modifier }\n13(12-20)% increased Rarity of Items found\n--------\n",
        "{ Prefix Modifier \"Hoarder's\" (Tier: 1) }\n18(16-19)% increased Rarity of Items found\n",
        "{ Prefix Modifier \"Girded\" (Tier: 2) — Armour }\n39(39-44)% increased Armour\n",
        "{ Prefix Modifier \"Viscountess'\" (Tier: 3) }\n+42(38-42) to Spirit\n",
        "{ Suffix Modifier \"of Magma\" (Tier: 2) — Elemental, Fire, Resistance }\n+38(36-40)% to Fire Resistance\n",
        "{ Suffix Modifier \"of Raiding\" (Tier: 2) }\n11(11-14)% increased Rarity of Items found\n",
        "{ Suffix Modifier \"of Exile\" (Tier: 2) — Chaos, Resistance }\n+20(20-23)% to Chaos Resistance\n",
    );
    let anarchy_lock = concat!(
        "Item Class: Belts\nRarity: Rare\nAnarchy Lock\nWide Belt\n--------\n",
        "Item Level: 80\n--------\n",
        "{ Implicit Modifier }\n28(20-30)% increased Flask Charges gained\n",
        "{ Implicit Modifier — Charm }\nHas 2(1-2) Charm Slots\n--------\n",
        "{ Prefix Modifier \"Renewing\" (Tier: 4) — Life }\n22(17-22)% increased Flask Life Recovery rate\n",
        "{ Prefix Modifier \"Cerulean\" (Tier: 5) — Mana }\n+63(55-64) to maximum Mana\n",
        "{ Prefix Modifier \"Bolstering\" (Tier: 1) — Life, Minion }\nMinions have 24(23-26)% increased maximum Life\n",
        "{ Suffix Modifier \"of Ceremony\" (Tier: 1) — Minion }\nOffering Skills have 40(36-45)% increased Duration\n",
        "{ Suffix Modifier \"of Storming\" (Tier: 1) — Minion }\nMinions have 19(17-20)% increased Area of Effect\n",
        "{ Crafted Suffix Modifier \"of Ravaging\" (Tier: 1) }\nMinions' Strikes have Melee Splash — Unscalable Value\n",
    );
    let miracle_gyre = concat!(
        "Item Class: Rings\nRarity: Rare\nMiracle Gyre\nPrismatic Ring\n--------\n",
        "Quality (Minion Modifiers): +20% (augmented)\n--------\n",
        "Item Level: 79\n--------\n",
        "{ Implicit Modifier — Elemental, Fire, Cold, Lightning, Resistance }\n+10(7-10)% to all Elemental Resistances\n--------\n",
        "{ Prefix Modifier \"Mazarine\" (Tier: 3) — Mana }\n+131(125-149) to maximum Mana\n",
        "{ Prefix Modifier \"Stalwart\" (Tier: 5) — Life }\n+58(40-59) to maximum Life\n",
        "{ Prefix Modifier \"Polar\" (Tier: 2) — Damage, Elemental, Cold, Attack }\nAdds 16(16-20) to 25(25-31) Cold damage to Attacks\n",
        "{ Suffix Modifier \"of Puncturing\" (Tier: 1) — Minion, Critical — 20% Increased }\nMinions have 34(29-36)% increased Critical Hit Chance\n",
        "{ Suffix Modifier \"of Devastation\" (Tier: 1) — Damage, Minion, Critical — 20% Increased }\nMinions have 21(21-25)% increased Critical Damage Bonus\n",
        "{ Desecrated Suffix Modifier \"of Kurgal\" (Tier: 1) — Elemental, Cold, Chaos, Resistance }\n+13(13-17)% to Cold and Chaos Resistances\n",
    );
    let loath_turn = concat!(
        "Item Class: Rings\nRarity: Rare\nLoath Turn\nGold Ring\n--------\n",
        "Quality (Minion Modifiers): +18% (augmented)\n--------\n",
        "Item Level: 78\n--------\n",
        "{ Implicit Modifier }\n12(6-15)% increased Rarity of Items found\n--------\n",
        "{ Prefix Modifier \"Hoarder's\" (Tier: 1) }\n18(16-19)% increased Rarity of Items found\n",
        "{ Prefix Modifier \"Tempered\" (Tier: 2) — Damage, Physical, Attack }\nAdds 15(10-15) to 19(18-26) Physical Damage to Attacks\n",
        "{ Prefix Modifier \"Chalybeous\" (Tier: 4) — Mana }\n+107(105-124) to maximum Mana\n",
        "{ Suffix Modifier \"of Adaptation\" (Tier: 1) — Elemental, Fire, Cold, Lightning, Resistance, Minion — 18% Increased }\nMinions have +25(23-25)% to all Elemental Resistances\n",
        "{ Suffix Modifier \"of Devastation\" (Tier: 1) — Damage, Minion, Critical — 18% Increased }\nMinions have 25(21-25)% increased Critical Damage Bonus\n",
        "{ Desecrated Suffix Modifier \"of Ulaman\" (Tier: 1) — Elemental, Lightning, Chaos, Resistance }\n+17(13-17)% to Lightning and Chaos Resistances\n",
    );

    let pdb = build_synthetic_poe2db();
    let prices = SolverPrices::from_currency_rates(28.0, 250.0);

    // 1. Anarchy Lock: Melee Splash MUST NOT set `has_horror()` or emit false "Essence of Horror" warning!
    let p_an = parse_poe2_item(anarchy_lock, &pdb).expect("parse Anarchy Lock");
    let (st_an, meta_an) = state_from_parsed(&p_an);
    assert!(
        !st_an.has_horror(),
        "Minions' Strikes have Melee Splash MUST NOT set has_horror()"
    );
    assert!(
        st_an.has_crafted_chase(),
        "Minions' Strikes have Melee Splash must set has_crafted_chase()"
    );
    assert!(meta_an.has_melee_splash);
    let x_an = build_feature_vec(&st_an, &meta_an);
    assert_eq!(
        x_an[25], 1.0,
        "GBDT feature x[25] parity must remain 1.0 for Melee Splash"
    );

    // 2. OOD Anti-"Vendor for Gold" backstop: even with an empty (0.00d) valuator,
    //    NONE of the 4 multi-T1/T2 items may ever recommend "Vendor for Gold"!
    let mut zero_engine = CraftSolverEngine::from_parts(None, pdb.clone(), prices);
    for (label, txt) in [
        ("Phoenix Medallion", phoenix_medallion),
        ("Anarchy Lock", anarchy_lock),
        ("Miracle Gyre", miracle_gyre),
        ("Loath Turn", loath_turn),
    ] {
        let rep = zero_engine
            .solve_item(txt, 1, false)
            .unwrap_or_else(|e| panic!("solve {label}: {e}"));
        assert!(
            !rep.vendor_for_gold,
            "{label} MUST NOT be marked vendor_for_gold when valuator returns 0.00d"
        );
        assert!(
            rep.warnings
                .iter()
                .any(|w| w.contains("Unmodeled T1/T2 mods — Check Trade2 before vendoring")),
            "{label} must emit OOD Trade2 check warning, got: {:?}",
            rep.warnings
        );
        let top = rep.ranked_lines.first().expect("STOP line");
        assert_ne!(top.short_name, "Vendor for Gold", "{label} must not say Vendor for Gold");
        assert_eq!(top.short_name, "Check Trade2", "{label} top short_name");
        if label == "Anarchy Lock" {
            assert!(
                !rep.warnings.iter().any(|w| w.contains("Essence of Horror")),
                "Anarchy Lock must NEVER emit false Essence of Horror warning: {:?}",
                rep.warnings
            );
            assert!(
                !rep.warnings.iter().any(|w| w.contains("Omen of Whittling")),
                "Anarchy Lock must not emit noisy Omen of Whittling warning: {:?}",
                rep.warnings
            );
            assert!(
                rep.warnings
                    .iter()
                    .any(|w| w.contains("Crafted/Essence mod cap active")),
                "Anarchy Lock should emit accurate 1/1 Crafted/Essence mod cap warning: {:?}",
                rep.warnings
            );
            let p_minion = rep
                .visual_slots
                .prefixes
                .iter()
                .find(|s| s.full_text.contains("Minions have 24"))
                .expect("Minion max Life prefix slot");
            assert_eq!(p_minion.status, "keep", "T1 Minion Life must be keep, not dead");
            let s_off = rep
                .visual_slots
                .suffixes
                .iter()
                .find(|s| s.full_text.contains("Offering Skills"))
                .expect("Offering Duration suffix slot");
            assert_eq!(s_off.status, "keep", "T1 Offering Duration must be keep, not dead");
            let s_aoe = rep
                .visual_slots
                .suffixes
                .iter()
                .find(|s| s.full_text.contains("Area of Effect"))
                .expect("Minion AoE suffix slot");
            assert_eq!(s_aoe.status, "keep", "T1 Minion AoE must be keep, not dead");
        }
        if label == "Loath Turn" {
            let s_mres = rep
                .visual_slots
                .suffixes
                .iter()
                .find(|s| s.full_text.contains("all Elemental Resistances"))
                .expect("Minion All Ele Res suffix slot");
            assert_eq!(s_mres.status, "keep", "T1 Minion All Ele Res must be keep, not dead");
        }
    }
}
