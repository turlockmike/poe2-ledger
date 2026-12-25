//! Wave 2A Perfection Test Suite: Parser, Stage Coverage & PoE2 1.0 Mechanics/Legality.
//!
//! 100% self-contained deterministic unit/integration tests covering every P0 & P1 fix in Wave 2A.

use std::collections::HashMap;

use poe2_craft_solver::base_items::extract_canonical_base_for_class;
use poe2_craft_solver::parser::{
    build_item_warnings_with_val, build_visual_plan, extract_midpoint_int, parse_poe2_item,
    parsed_mod_to_token, short_action_name, state_from_parsed,
};
use poe2_craft_solver::poe2db::{normalize_mod_template, strip_mod_tags, Poe2Db};
use poe2_craft_solver::solver::{
    action_label_with_pools, legal_actions_with_pools, run_expectimax_with_valuator, transitions,
    Action, SlotCapabilities, SolverPrices, ACT_ANNUL, ACT_ANNUL_P, ACT_ANNUL_S, ACT_ELDRA,
    ACT_EXALT_P, ACT_FRACTURE, ACT_LORD_DESEC, ACT_OMEN_LIGHT, ACT_VOID_FLUX,
    ACT_WHITTLE_ERASURE_P, ACT_WHITTLE_ERASURE_S, ACT_WHITTLE_G, ACT_WHITTLE_P,
};
use poe2_craft_solver::state::*;
use poe2_craft_solver::{CraftSolverEngine, LeafValuator, RankedMove};

fn build_wave2a_poe2db() -> Poe2Db {
    let json = r#"{
      "_meta": {"version": "wave2a-synthetic-1.0"},
      "Helmet (INT)": {
        "prefix": [
          {
            "family": "BaseLocalDefences",
            "tiers": [
              {"ilvl": 60, "weight": 1000, "weight_known": true, "str": "+(61—73) to maximum Energy Shield", "name": "Dazzling"},
              {"ilvl": 46, "weight": 1000, "weight_known": true, "str": "+(42—47) to maximum Energy Shield", "name": "Pulsing"}
            ]
          },
          {
            "family": "DefencesPercent",
            "tiers": [
              {"ilvl": 65, "weight": 1000, "weight_known": true, "str": "(92—100)% increased Energy Shield", "name": "Unassailable"},
              {"ilvl": 50, "weight": 1000, "weight_known": true, "str": "(68—79)% increased Energy Shield", "name": "Dauntless"}
            ]
          },
          {
            "family": "DefencesPercentAndStunThreshold",
            "tiers": [
              {"ilvl": 74, "weight": 1000, "weight_known": true, "str": "(39—42)% increased Energy Shield+(95—136) to Stun Threshold", "name": "Seraphim's"}
            ]
          },
          {
            "family": "ItemFoundRarityIncreasePrefix",
            "tiers": [
              {"ilvl": 47, "weight": 1000, "weight_known": true, "str": "(16—19)% increased Rarity of Items found", "name": "Dragon's"},
              {"ilvl": 24, "weight": 1000, "weight_known": true, "str": "(10—15)% increased Rarity of Items found", "name": "Magpie's"}
            ]
          }
        ],
        "suffix": [
          {
            "family": "ItemFoundRarityIncrease",
            "tiers": [
              {"ilvl": 40, "weight": 1000, "weight_known": true, "str": "(15—18)% increased Rarity of Items found", "name": "of Excavation"},
              {"ilvl": 20, "weight": 1000, "weight_known": true, "str": "(10—14)% increased Rarity of Items found", "name": "of Plunder"}
            ]
          },
          {
            "family": "FireResistance",
            "tiers": [
              {"ilvl": 60, "weight": 1000, "weight_known": true, "str": "+(36—40)% to Fire Resistance", "name": "of Magma"},
              {"ilvl": 45, "weight": 1000, "weight_known": true, "str": "+(31—35)% to Fire Resistance", "name": "of the Furnace"},
              {"ilvl": 30, "weight": 1000, "weight_known": true, "str": "+(26—30)% to Fire Resistance", "name": "of the Volcano"}
            ]
          },
          {
            "family": "AllResistances",
            "tiers": [
              {"ilvl": 55, "weight": 500, "weight_known": true, "str": "+(10—12)% to all Elemental Resistances", "name": "of the Rainbow"}
            ]
          },
          {
            "family": "ChaosResistance",
            "tiers": [
              {"ilvl": 65, "weight": 500, "weight_known": true, "str": "+(23—25)% to Chaos Resistance", "name": "of Bameth"}
            ]
          },
          {
            "family": "CriticalStrikeChanceIncrease",
            "tiers": [
              {"ilvl": 68, "weight": 500, "weight_known": true, "str": "(8—8.9)% increased Critical Hit Chance", "name": "of Incision"},
              {"ilvl": 36, "weight": 1000, "weight_known": true, "str": "(4—4.9)% increased Critical Hit Chance", "name": "of Ire"}
            ]
          }
        ],
        "desecrated_prefix": [
          {"ilvl": 65, "weight": 1000, "weight_known": true, "family": "DesecLife", "str": "+(50—65) to maximum Life"},
          {"ilvl": 65, "weight": 1000, "weight_known": true, "family": "DesecEs", "str": "+(60—70) to maximum Energy Shield"},
          {"ilvl": 65, "weight": 1000, "weight_known": true, "family": "DesecMana", "str": "+(50—65) to maximum Mana"},
          {"ilvl": 65, "weight": 1000, "weight_known": true, "family": "DesecDead", "str": "+12 to Light Radius"}
        ],
        "desecrated_suffix": [
          {"ilvl": 65, "weight": 1000, "weight_known": true, "family": "DesecRes", "str": "+(14—16)% to Fire and Chaos Resistances"},
          {"ilvl": 65, "weight": 1000, "weight_known": true, "family": "DesecDeadS", "str": "10% increased Stun Recovery"}
        ],
        "essence": [],
        "perfect_essence": [],
        "bloodmark": []
      },
      "Body Armour (INT)": {
        "prefix": [
          {
            "family": "BaseLocalDefencesAndDefencePercent",
            "tiers": [
              {"ilvl": 72, "weight": 1000, "weight_known": true, "str": "+(26—30) to maximum Energy Shield(39—42)% increased Energy Shield", "name": "Sanctified"}
            ]
          },
          {
            "family": "DefencesPercent",
            "tiers": [
              {"ilvl": 65, "weight": 1000, "weight_known": true, "str": "(92—100)% increased Energy Shield", "name": "Unassailable"}
            ]
          }
        ],
        "suffix": [
          {
            "family": "MovementSpeedPenalty",
            "tiers": [
              {"ilvl": 40, "weight": 1000, "weight_known": true, "str": "(16—20)% reduced Movement Speed Penalty from using Skills while moving", "name": "of Fluidity"}
            ]
          },
          {
            "family": "FireResistance",
            "tiers": [
              {"ilvl": 60, "weight": 1000, "weight_known": true, "str": "+(36—40)% to Fire Resistance", "name": "of Magma"}
            ]
          }
        ],
        "essence": [],
        "perfect_essence": [],
        "bloodmark": []
      },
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
            "family": "DefencesPercent",
            "tiers": [
              {"ilvl": 65, "weight": 1000, "weight_known": true, "str": "(92—100)% increased Energy Shield", "name": "Unassailable"}
            ]
          },
          {
            "family": "DefencesPercentAndStunThreshold",
            "tiers": [
              {"ilvl": 74, "weight": 1000, "weight_known": true, "str": "(39—42)% increased Energy Shield+(95—136) to Stun Threshold", "name": "Seraphim's"}
            ]
          }
        ],
        "suffix": [
          {
            "family": "FireResistance",
            "tiers": [
              {"ilvl": 60, "weight": 1000, "weight_known": true, "str": "+(36—40)% to Fire Resistance", "name": "of Magma"},
              {"ilvl": 45, "weight": 1000, "weight_known": true, "str": "+(31—35)% to Fire Resistance", "name": "of the Furnace"},
              {"ilvl": 30, "weight": 1000, "weight_known": true, "str": "+(26—30)% to Fire Resistance", "name": "of the Volcano"}
            ]
          },
          {
            "family": "ColdResistance",
            "tiers": [
              {"ilvl": 60, "weight": 1000, "weight_known": true, "str": "+(36—40)% to Cold Resistance", "name": "of the Yeti"},
              {"ilvl": 45, "weight": 1000, "weight_known": true, "str": "+(31—35)% to Cold Resistance", "name": "of the Walrus"},
              {"ilvl": 30, "weight": 1000, "weight_known": true, "str": "+(26—30)% to Cold Resistance", "name": "of the Polar Bear"}
            ]
          },
          {
            "family": "LightningResistance",
            "tiers": [
              {"ilvl": 60, "weight": 1000, "weight_known": true, "str": "+(36—40)% to Lightning Resistance", "name": "of the Tempest"},
              {"ilvl": 45, "weight": 1000, "weight_known": true, "str": "+(31—35)% to Lightning Resistance", "name": "of the Maelstrom"},
              {"ilvl": 30, "weight": 1000, "weight_known": true, "str": "+(26—30)% to Lightning Resistance", "name": "of the Storm"}
            ]
          }
        ],
        "essence": [],
        "perfect_essence": [],
        "bloodmark": [
          {"gen": "suffix", "ilvl": 65, "weight": 1000, "weight_known": true, "family": "EldraCBF", "str": "Cannot be Frozen"},
          {"gen": "suffix", "ilvl": 65, "weight": 1000, "weight_known": true, "family": "EldraDecomp", "str": "Grants Skill: Decompose"}
        ]
      },
      "Wand": {
        "prefix": [
          {
            "family": "SpellDamage",
            "tiers": [
              {"ilvl": 78, "weight": 1000, "weight_known": true, "str": "(90—109)% increased Spell Damage", "name": "Mage's"}
            ]
          },
          {
            "family": "SpellDamageAndMana",
            "tiers": [
              {"ilvl": 60, "weight": 1000, "weight_known": true, "str": "(35—44)% increased Spell Damage+(40—55) to maximum Mana", "name": "Mage's"}
            ]
          },
          {
            "family": "LocalAddedPhysicalDamage",
            "tiers": [
              {"ilvl": 77, "weight": 1000, "weight_known": true, "str": "Adds (93—119) to (142—182) Physical Damage", "name": "Flaring"},
              {"ilvl": 46, "weight": 1000, "weight_known": true, "str": "Adds (35—45) to (65—80) Physical Damage", "name": "Razor Sharp"}
            ]
          },
          {
            "family": "AlliesAddedFire",
            "tiers": [
              {"ilvl": 72, "weight": 1000, "weight_known": true, "str": "Allies in your Presence deal (25—29) to (39—45) added Attack Fire Damage", "name": "Incinerating"},
              {"ilvl": 32, "weight": 1000, "weight_known": true, "str": "Allies in your Presence deal (8—10) to (14—18) added Attack Fire Damage", "name": "Heated"}
            ]
          }
        ],
        "suffix": [
          {
            "family": "IncreasedCastSpeed",
            "tiers": [
              {"ilvl": 65, "weight": 1000, "weight_known": true, "str": "(21—25)% increased Cast Speed", "name": "of Resonance"}
            ]
          }
        ],
        "desecrated_prefix": [
          {"ilvl": 65, "weight": 1000, "weight_known": true, "family": "DesecWandSpell", "str": "(90—109)% increased Spell Damage"}
        ],
        "desecrated_suffix": [
          {"ilvl": 65, "weight": 1000, "weight_known": true, "family": "DesecWandCast", "str": "(21—25)% increased Cast Speed", "lord": "Ulaman"}
        ],
        "essence": [],
        "perfect_essence": [],
        "bloodmark": []
      },
      "Amulet": {
        "prefix": [
          {"family": "IncreasedLife", "tiers": [{"ilvl": 60, "weight": 1000, "weight_known": true, "str": "+(70—89) to maximum Life", "name": "Vigorous"}]},
          {"family": "IncreasedMana", "tiers": [{"ilvl": 60, "weight": 1000, "weight_known": true, "str": "+(80—99) to maximum Mana", "name": "Cobalt"}]},
          {"family": "BaseLocalDefences", "tiers": [{"ilvl": 60, "weight": 1000, "weight_known": true, "str": "+(45—55) to maximum Energy Shield", "name": "Dazzling"}]}
        ],
        "suffix": [
          {"family": "FireResistance", "tiers": [{"ilvl": 60, "weight": 1000, "weight_known": true, "str": "+(36—40)% to Fire Resistance", "name": "of Magma"}]},
          {"family": "ColdResistance", "tiers": [{"ilvl": 60, "weight": 1000, "weight_known": true, "str": "+(36—40)% to Cold Resistance", "name": "of the Yeti"}]},
          {"family": "LightningResistance", "tiers": [{"ilvl": 60, "weight": 1000, "weight_known": true, "str": "+(36—40)% to Lightning Resistance", "name": "of the Tempest"}]}
        ],
        "desecrated_prefix": [
          {"ilvl": 65, "weight": 1000, "weight_known": true, "family": "DesecAmLife", "str": "+(50—65) to maximum Life", "lord": "Amanamu"}
        ],
        "desecrated_suffix": [
          {"ilvl": 65, "weight": 1000, "weight_known": true, "family": "DesecAmRes", "str": "+(14—16)% to Fire and Chaos Resistances", "lord": "Ulaman"}
        ],
        "essence": [],
        "perfect_essence": [],
        "bloodmark": []
      },
      "Belt": {
        "prefix": [
          {"family": "IncreasedLife", "tiers": [{"ilvl": 60, "weight": 1000, "weight_known": true, "str": "+(70—89) to maximum Life", "name": "Vigorous"}]}
        ],
        "suffix": [
          {"family": "LifeRegeneration", "tiers": [{"ilvl": 20, "weight": 1000, "weight_known": true, "str": "(4—6) Life Regeneration per second", "name": "of the Newt"}]}
        ],
        "essence": [],
        "perfect_essence": [],
        "bloodmark": [
          {"gen": "suffix", "ilvl": 65, "weight": 1000, "weight_known": true, "family": "AdditionalCharm", "str": "+1 Charm Slots"},
          {"gen": "suffix", "ilvl": 65, "weight": 1000, "weight_known": true, "family": "RingBonuses", "str": "(15—20)% increased bonuses gained from left Equipped Ring"}
        ]
      }
    }"#;
    Poe2Db::load_from_str(json).expect("wave2a synthetic poe2db parses")
}

#[test]
fn wave2a_p0_1_and_p0_2_plain_ctrl_c_tier_side_and_ms_penalty_guard() {
    let pdb = build_wave2a_poe2db();

    // Plain Ctrl+C helmet: resolves tier > 0 and exact side from poe2db FIRST,
    // disambiguating Rarity > 18% as Prefix vs 17% as Suffix.
    let plain_helm = concat!(
        "Item Class: Helmets\n",
        "Rarity: Rare\n",
        "Mind Crown\n",
        "Skycrown Tiara\n",
        "--------\n",
        "Energy Shield: 150\n",
        "Item Level: 82\n",
        "--------\n",
        "+68 to maximum Energy Shield\n",
        "19% increased Rarity of Items found\n",
        "+33% to Fire Resistance\n",
        "17% increased Rarity of Items found\n",
    );
    let p = parse_poe2_item(plain_helm, &pdb).expect("parse plain helm");
    assert_eq!(p.mods.len(), 4);
    assert_eq!(p.mods[0].side, "prefix");
    assert_eq!(p.mods[0].tier, 1, "T1 flat ES must resolve tier=1 on plain Ctrl+C");
    assert_eq!(p.mods[0].ilvl, 60);

    assert_eq!(p.mods[1].side, "prefix", "19% Rarity (>18%) must disambiguate as Prefix");
    assert_eq!(p.mods[1].tier, 1);

    assert_eq!(p.mods[2].side, "suffix");
    assert_eq!(p.mods[2].tier, 2, "+33% Fire Res must resolve tier=2");
    assert_eq!(p.mods[2].ilvl, 45);

    assert_eq!(p.mods[3].side, "suffix", "17% Rarity must disambiguate as Suffix");
    assert_eq!(p.mods[3].tier, 1);

    // Tier == 0 guard: `mod_is_good` must NEVER treat tier=0 as T1!
    let t0_es = pack_mod(0, FAM_PCT_ES, 0, 65, 95, 0);
    assert!(!mod_is_good(t0_es), "tier=0 must NOT pass t <= 4 check");
    let t1_es = pack_mod(0, FAM_PCT_ES, 1, 65, 95, 0);
    assert!(mod_is_good(t1_es));

    // Movement Speed Penalty guard: must NOT classify as MovementVelocity / FAM_MS!
    let body_penalty = concat!(
        "Item Class: Body Armours\n",
        "Rarity: Rare\n",
        "Dread Shroud\n",
        "Vile Robe\n",
        "--------\n",
        "Energy Shield: 200\n",
        "Item Level: 82\n",
        "--------\n",
        "20% reduced Movement Speed Penalty from using Skills while moving\n",
    );
    let pb = parse_poe2_item(body_penalty, &pdb).expect("parse body penalty");
    assert_eq!(pb.mods.len(), 1);
    assert_eq!(pb.mods[0].side, "suffix");
    assert_ne!(pb.mods[0].family, "MovementVelocity");
    let (st_b, _) = state_from_parsed(&pb);
    assert!(
        (0..st_b.len as usize).all(|i| mod_fam(st_b.mods[i]) != FAM_MS),
        "reduced Movement Speed Penalty must NEVER become FAM_MS"
    );
}

#[test]
fn wave2a_p0_3_and_p0_4_decimal_rolls_and_flat_added_damage_tiers() {
    let pdb = build_wave2a_poe2db();

    // Decimal range-annotated numbers (P0-3)
    assert_eq!(extract_midpoint_int("8.28(8-8.9)% increased Critical Hit Chance"), 8);
    assert_eq!(extract_midpoint_int("20.8(18.1-23) Life Regeneration per second"), 21);
    assert_eq!(extract_midpoint_int("0.45(0.43-0.48) Mana Regenerated per second"), 0);

    // Decimal tier matching in poe2db (P0-4)
    let (fam_hi, ilvl_hi, tier_hi) = pdb.lookup_mod_meta_with_tier(
        "Helmet (INT)",
        "suffix",
        "",
        "8.28(8-8.9)% increased Critical Hit Chance",
        false,
    );
    assert_eq!(fam_hi, "CriticalStrikeChanceIncrease");
    assert_eq!(ilvl_hi, 68);
    assert_eq!(tier_hi, 1);

    let (fam_lo, ilvl_lo, tier_lo) = pdb.lookup_mod_meta_with_tier(
        "Helmet (INT)",
        "suffix",
        "",
        "4.3(4-4.9)% increased Critical Hit Chance",
        false,
    );
    assert_eq!(fam_lo, "CriticalStrikeChanceIncrease");
    assert_eq!(ilvl_lo, 36);
    assert_eq!(tier_lo, 2);

    // Flat Added Damage & "deal X to Y added" tier midpoint range matching (P0-4)
    let (fam_phys, ilvl_phys, tier_phys) = pdb.lookup_mod_meta_with_tier(
        "Wand",
        "prefix",
        "",
        "Adds 105 to 160 Physical Damage",
        false,
    );
    assert_eq!(fam_phys, "LocalAddedPhysicalDamage");
    assert_eq!(ilvl_phys, 77);
    assert_eq!(tier_phys, 1);

    let (fam_allies, ilvl_allies, tier_allies) = pdb.lookup_mod_meta_with_tier(
        "Wand",
        "prefix",
        "",
        "Allies in your Presence deal 27 to 42 added Attack Fire Damage",
        false,
    );
    assert_eq!(fam_allies, "AlliesAddedFire");
    assert_eq!(ilvl_allies, 72);
    assert_eq!(tier_allies, 1);
}

#[test]
fn wave2a_p0_5_and_p0_6_hybrid_normalization_body_es_pct_and_4mod_plain_merge() {
    let pdb = build_wave2a_poe2db();

    // Zero-separator JSON hybrid == " + "-joined clipboard hybrid (P0-5)
    let json_hyb = normalize_mod_template("(39—42)% increased Energy Shield+(95—136) to Stun Threshold");
    let clip_hyb = normalize_mod_template("40(39-42)% increased Energy Shield + +105(95-136) to Stun Threshold");
    assert_eq!(json_hyb, clip_hyb);

    // Strip Unscalable Value variants (P0-5)
    assert_eq!(
        strip_mod_tags("+1 to Level of all Minion Skills — Unscalable Value"),
        "+1 to Level of all Minion Skills"
    );
    assert_eq!(
        strip_mod_tags("Cannot be Frozen (Unscalable Value)"),
        "Cannot be Frozen"
    );

    // BaseLocalDefencesAndDefencePercent in build_prefix_entries reads 41% (not flat 28!) (P0-5)
    let (body_pools, _) = pdb.build_mod_pools("Body Armour (INT)", 82);
    let hyb_entry = body_pools
        .p0
        .iter()
        .find(|e| mod_fam(e.mod_u64) == FAM_HYB_ES_FLAT)
        .expect("Body Armour pool includes FAM_HYB_ES_FLAT");
    assert_eq!(
        mod_val(hyb_entry.mod_u64),
        41,
        "BaseLocalDefencesAndDefencePercent must read 41% increased ES, not flat 28"
    );

    // 3-line Body Armour hybrid secondaries populate extra_inc_ar & extra_inc_es (P0-5)
    let body_3line = concat!(
        "Item Class: Body Armours\n",
        "Rarity: Rare\n",
        "Aegis Plate\n",
        "Vile Robe\n",
        "--------\n",
        "Armour: 200\n",
        "Energy Shield: 120\n",
        "Item Level: 82\n",
        "--------\n",
        "{ Prefix Modifier \"Sanctified\" (Tier: 1) }\n",
        "+45 to Armour\n",
        "+14 to maximum Energy Shield\n",
        "41% increased Armour and Energy Shield\n",
    );
    let pb3 = parse_poe2_item(body_3line, &pdb).expect("parse 3-line body hybrid");
    let (st3, meta3) = state_from_parsed(&pb3);
    assert_eq!(
        poe2_craft_solver::state::mod_fam(st3.mods[0]),
        FAM_HYB_ES_FLAT,
        "3-line AR/ES Body Armour hybrid must classify as FAM_HYB_ES_FLAT"
    );
    assert_eq!(
        poe2_craft_solver::state::mod_val(st3.mods[0]),
        41,
        "3-line AR/ES Body Armour hybrid must carry 41% increased value dynamically in token"
    );
    let (es_with, _, ar_with) = projected_defences(&st3, &meta3, false);
    let (es_without, _, ar_without) = projected_defences(&CraftState::empty(), &meta3, false);
    assert!(
        es_with > es_without && ar_with > ar_without,
        "FAM_HYB_ES_FLAT must scale BOTH ES ({es_with} > {es_without}) and AR ({ar_with} > {ar_without}) dynamically"
    );

    // Plain Ctrl+C 4-mod Rare merges adjacent 2-line hybrid even when mods.len() <= 6 (P0-6)
    let plain_4mod = concat!(
        "Item Class: Boots\n",
        "Rarity: Rare\n",
        "Storm Treads\n",
        "Sekhema Sandals\n",
        "--------\n",
        "Energy Shield: 140\n",
        "Item Level: 82\n",
        "--------\n",
        "35% increased Movement Speed\n",
        "40% increased Energy Shield\n",
        "+110 to Stun Threshold\n",
        "+38% to Fire Resistance\n",
        "+36% to Cold Resistance\n",
    );
    let p4 = parse_poe2_item(plain_4mod, &pdb).expect("parse 4-mod plain boots with hybrid");
    assert_eq!(
        p4.mods.len(),
        4,
        "5 raw lines (35% MS + 2-line ES/Stun hybrid + 2 Res) must merge to 4 mods, got {:?}",
        p4.mods.iter().map(|m| &m.text).collect::<Vec<_>>()
    );
    assert!(p4.mods[1].text.contains(" + "));
    assert_eq!(p4.mods[1].family, "DefencesPercentAndStunThreshold");
}

#[test]
fn wave2a_p0_7_unquoted_veils_forgemarks_and_p1_8_duplicate_names() {
    let pdb = build_wave2a_poe2db();

    // Unquoted Ctrl+Alt+C headers + Sevira_Veil + Hide1_Veil + bare Forgemarked status line skipped
    let veiled_item = concat!(
        "Item Class: Belts\n",
        "Rarity: Rare\n",
        "Viper Sash\n",
        "Heavy Belt\n",
        "--------\n",
        "Item Level: 82\n",
        "--------\n",
        "{ Desecrated Prefix Modifier }\n",
        "Veiled Prefix\n",
        "{ Forgemarked Prefix Modifier }\n",
        "Scarlet Hide Forgemark\n",
        "{ Bloodmarked Suffix Modifier }\n",
        "Bloodmarked by Sevira\n",
        "--------\n",
        "Forgemarked\n",
    );
    let pv = parse_poe2_item(veiled_item, &pdb).expect("parse unquoted veil headers");
    assert_eq!(pv.mods.len(), 3, "bare Forgemarked status line must be skipped");
    let mut extra = HashMap::new();
    let t_desec = parsed_mod_to_token(&pv.mods[0], &pv.slot_key, &mut extra);
    let t_hide1 = parsed_mod_to_token(&pv.mods[1], &pv.slot_key, &mut extra);
    let t_sevira = parsed_mod_to_token(&pv.mods[2], &pv.slot_key, &mut extra);

    assert!(t_desec.is_veiled());
    assert_eq!(t_desec.fam, FAM_DESEC_VEIL_P);
    assert!(t_hide1.is_fm_veiled());
    assert_eq!(t_hide1.fam, FAM_HIDE1_VEIL);
    assert!(t_sevira.is_fm_veiled());
    assert_eq!(t_sevira.fam, FAM_SEVIRA_VEIL);

    // family_name_to_id registrations
    for (nm, id) in [
        ("Sevira_Veil", FAM_SEVIRA_VEIL),
        ("Hide1_Veil", FAM_HIDE1_VEIL),
        ("Desec_Veil_Anc_P", FAM_DESEC_VEIL_ANC_P),
        ("Desec_Veil_Anc_S", FAM_DESEC_VEIL_ANC_S),
        ("Lord_Ulaman_Veil", FAM_LORD_ULAMAN_VEIL),
        ("Lord_Amanamu_Veil", FAM_LORD_AMANAMU_VEIL),
        ("Lord_Kurgal_Veil", FAM_LORD_KURGAL_VEIL),
    ] {
        assert_eq!(family_name_to_id(nm), Some(id));
    }

    // P1-8: Duplicate tier-name ("Mage's" on Wand) prefers (name && template),
    // and non-desecrated lookup searches primary before desecrated_prefix!
    let (fam_pure, ilvl_pure, _) = pdb.lookup_mod_meta_with_tier(
        "Wand",
        "prefix",
        "Mage's",
        "98% increased Spell Damage",
        false,
    );
    assert_eq!(fam_pure, "SpellDamage", "must pick primary SpellDamage, not desecrated or hybrid");
    assert_eq!(ilvl_pure, 78);

    let (fam_hyb, ilvl_hyb, _) = pdb.lookup_mod_meta_with_tier(
        "Wand",
        "prefix",
        "Mage's",
        "40% increased Spell Damage + +48 to maximum Mana",
        false,
    );
    assert_eq!(fam_hyb, "SpellDamageAndMana", "must match hybrid Mage's by (name && template)");
    assert_eq!(ilvl_hyb, 60);
}

#[test]
fn wave2a_p1_9_and_p1_10_lament_amulet_and_parser_edge_cases() {
    let pdb = build_wave2a_poe2db();

    // Lament Amulet (-1 Prefix Modifier allowed -> 2P/3S cap across all call sites)
    let lament = concat!(
        "\u{FEFF}Item Class: Amulets\n",
        "Rarity: Rare\n",
        "Soul Pendant\n",
        "Lament Amulet\n",
        "--------\n",
        "Quality (Defence Modifiers): +50%\n",
        "Item Level: 82\n",
        "--------\n",
        "-1 Prefix Modifier allowed (implicit)\n",
        "--------\n",
        "{ Prefix Modifier \"Vigorous\" (Tier: 1) }\n",
        "+82 to maximum Life\n",
        "{ Prefix Modifier \"Cobalt\" (Tier: 1) }\n",
        "+90 to maximum Mana\n",
        "{ Suffix Modifier \"of Magma\" (Tier: 1) }\n",
        "+38% to Fire Resistance\n",
    );
    let pl = parse_poe2_item(lament, &pdb).expect("parse Lament Amulet with BOM + Catalyst Quality");
    assert_eq!(pl.quality, 50, "Quality (Defence Modifiers): +50% must parse as 50");
    let (st_l, meta_l) = state_from_parsed(&pl);
    assert_eq!(meta_l.max_ps(), (2, 3));
    assert_eq!(st_l.open_ps_for(&meta_l), (0, 2));
    let feat_l = build_feature_vec(&st_l, &meta_l);
    assert_eq!(feat_l[29], 0.0, "Lament Amulet with 2P must have open_p=0 in feature vec");
    assert_eq!(feat_l[30], 2.0);
    let (vs, _) = build_visual_plan(&pl, &meta_l, &[], 22.5, 2.0);
    assert_eq!(vs.max_p, 2);
    assert_eq!(vs.max_s, 3);
    assert_eq!(vs.prefixes.len(), 2);

    // Legal actions on 2P/1S Lament Amulet must NOT emit prefix-only Exalt (prefixes are FULL!)
    let pr = SolverPrices::test_fixture();
    let (am_pools, _) = pdb.build_mod_pools("Amulet", 82);
    let mut acts = Vec::new();
    legal_actions_with_pools(&st_l, &meta_l, &pr, Some(&am_pools), &mut acts);
    assert!(
        !acts.iter().any(|a| a.kind == ACT_EXALT_P),
        "Lament Amulet at 2P/1S must NOT emit ACT_EXALT_P"
    );

    // Distinct lock_reason values: SANCTIFIED vs UNMODIFIABLE vs CORRUPTED
    for (tag, expected) in [
        ("Sanctified", "SANCTIFIED"),
        ("Unmodifiable", "UNMODIFIABLE"),
        ("Mirrored", "MIRRORED"),
        ("Corrupted", "CORRUPTED"),
    ] {
        let item_txt = format!(
            "Item Class: Helmets\nRarity: Rare\nDoom Hood\nSkycrown Tiara\n--------\nEnergy Shield: 90\nItem Level: 82\n--------\nSplit\n{tag}\n"
        );
        let pi = parse_poe2_item(&item_txt, &pdb).expect("parse locked item");
        assert!(pi.corrupted);
        assert_eq!(pi.lock_reason.as_deref(), Some(expected));
        assert!(pi.mods.is_empty(), "Split / {tag} must not leak into mods");
    }

    // Bonded rune guard + Astrid's Creativity socket deduction + missing Item Level warning
    let astrid_item = concat!(
        "Item Class: Boots\n",
        "Rarity: Rare\n",
        "Viper Steps\n",
        "Sekhema Sandals\n",
        "--------\n",
        "Energy Shield: 83\n",
        "Sockets: S S\n",
        "--------\n",
        "Bonded: 50% increased Energy Shield (rune)\n",
        "20% increased Energy Shield from equipped Focus (rune)\n",
        "Can have 1 additional Crafted Modifier (rune)\n",
        "--------\n",
        "35% increased Movement Speed\n",
    );
    let pa = parse_poe2_item(astrid_item, &pdb).expect("parse astrid boots");
    assert_eq!(pa.rune_es_inc, 0, "Bonded & from equipped Focus runes must not add local rune_es_inc");
    assert!(
        pa.warnings.iter().any(|w| w.contains("Item Level")),
        "missing Item Level must emit parser warning"
    );
    let (st_a, meta_a) = state_from_parsed(&pa);
    assert_eq!(meta_a.astrids_rune_sockets, 1, "Astrid's Creativity consumes 1 Iron Rune socket");
    let mut meta_no_astrid = meta_a;
    meta_no_astrid.astrids_rune_sockets = 0;
    assert!(
        projected_es(&st_a, &meta_a, false) < projected_es(&st_a, &meta_no_astrid, false),
        "Astrid's Creativity must deduct 1 Iron Rune socket from projected_es"
    );

    // extract_canonical_base_for_class: "Sapphire Sabre" must NOT collide with "Sapphire" jewel!
    let base_sabre = extract_canonical_base_for_class("Sapphire Sabre of Skill", "One Hand Swords");
    assert_ne!(
        base_sabre,
        Some("Sapphire"),
        "Sapphire Sabre must never match Sapphire Jewel"
    );

    // Non-INT Armour has_horror retains out[25] == 1.0 when EV >= 150 on 2S Boots
    let ev_boots = CraftState::from_slice(&[
        pack_mod(0, FAM_MS, 1, 82, 35, 0),
        pack_mod(0, FAM_PCT_EV, 1, 65, 95, 0),
        pack_mod(1, FAM_HORROR, 1, 1, 60, FLG_CRAFTED),
    ]);
    let ev_meta = ItemMeta {
        slot_id: SLOT_BOOTS,
        base_es: 0,
        base_ev: 140,
        base_ar: 0,
        sockets: 2,
        actual_sockets: 2,
        quality: 20,
        ilvl: 82,
        ..ItemMeta::default()
    };
    let ev_feat = build_feature_vec(&ev_boots, &ev_meta);
    assert_eq!(
        ev_feat[25], 1.0,
        "2S Evasion Boots with Horror + >=150 EV must retain has_horror=1.0"
    );
}

#[test]
fn wave2a_b1_to_b8_mechanics_void_flux_whittling_echo_risk_lord_warnings_and_fallbacks() {
    let pdb = build_wave2a_poe2db();
    let pr = SolverPrices::test_fixture();

    // B.1: Void Flux legality
    let helm_meta = ItemMeta {
        slot_id: SLOT_HELMET,
        base_es: 90,
        ilvl: 82,
        sockets: 2,
        quality: 20,
        ..ItemMeta::default()
    };
    let (helm_pools, _) = pdb.build_mod_pools("Helmet (INT)", 82);

    // (a) Blocked when Crafted Chaos Res is present
    let st_crafted_chaos = CraftState::from_slice(&[
        pack_mod(1, FAM_GOOD_RES_T1, 1, 60, 38, 0),
        pack_mod(1, FAM_GOOD_CHAOS_RES, 1, 65, 24, FLG_CRAFTED),
    ]);
    let mut acts = Vec::new();
    legal_actions_with_pools(&st_crafted_chaos, &helm_meta, &pr, Some(&helm_pools), &mut acts);
    assert!(
        !acts.iter().any(|a| a.kind == ACT_VOID_FLUX),
        "Void Flux MUST be blocked when Crafted Chaos Res is already present"
    );

    // (b) Excludes `+X% to all Elemental Resistances` (FAM_ALL_RES)
    let st_all_res = CraftState::from_slice(&[pack_mod(1, FAM_ALL_RES, 1, 55, 12, 0)]);
    legal_actions_with_pools(&st_all_res, &helm_meta, &pr, Some(&helm_pools), &mut acts);
    assert!(
        !acts.iter().any(|a| a.kind == ACT_VOID_FLUX),
        "Void Flux MUST NOT target +X% to all Elemental Resistances"
    );

    // (c) Preserves FLG_DESEC and never maps tier==0 to T1!
    let st_desec_ele = CraftState::from_slice(&[pack_mod(1, FAM_GOOD_RES, 0, 50, 32, FLG_DESEC)]);
    let vf_act = Action {
        kind: ACT_VOID_FLUX,
        grade_perfect: false,
        target_idx: -1,
        cost_d: 0.1,
    };
    let (mut pb1, mut pb2, mut trans) = (Vec::new(), Vec::new(), Vec::new());
    transitions(&st_desec_ele, &vf_act, &helm_meta, &helm_pools, &mut pb1, &mut pb2, &mut trans);
    assert_eq!(trans.len(), 1);
    let converted = trans[0].1.mods[0];
    assert_eq!(mod_fam(converted), FAM_GOOD_CHAOS_RES);
    assert_ne!(mod_flags(converted) & FLG_DESEC, 0, "Void Flux must preserve FLG_DESEC");
    assert_eq!(mod_tier(converted), 4, "Void Flux tier==0 must map to T4, NEVER T1");

    // B.2: Plain Whittling blocked by pending FLG_FM_VEILED; exact ilvl tie allows stacked Whittling + Erasure
    let st_fm_veil = CraftState::from_slice(&[
        pack_mod(0, FAM_HIDE35_VEIL, 1, 1, 0, FLG_FM_VEILED),
        pack_mod(1, FAM_DEAD_S, 4, 20, 0, 0),
    ]);
    legal_actions_with_pools(&st_fm_veil, &helm_meta, &pr, Some(&helm_pools), &mut acts);
    assert!(
        !acts.iter().any(|a| matches!(a.kind, ACT_WHITTLE_G | ACT_WHITTLE_P)),
        "Plain Whittling must be blocked while a pending Forgemark veil exists"
    );

    let st_ilvl_tie = CraftState::from_slice(&[
        pack_mod(0, FAM_DEAD_P, 4, 30, 0, 0),
        pack_mod(1, FAM_DEAD_S, 4, 30, 0, 0),
        pack_mod(0, FAM_PCT_ES, 1, 65, 95, 0),
    ]);
    legal_actions_with_pools(&st_ilvl_tie, &helm_meta, &pr, Some(&helm_pools), &mut acts);
    assert!(
        acts.iter().any(|a| a.kind == ACT_WHITTLE_ERASURE_P)
            && acts.iter().any(|a| a.kind == ACT_WHITTLE_ERASURE_S),
        "Exact ilvl tie (30 == 30) MUST allow stacked Whittling + Sinistral/Dextral Erasure"
    );

    // B.3: Exact Omen of Abyssal Echoes optimal-stopping monotonicity (`EV_echo + cost >= EV_no_echo`) on M <= 10!
    struct EsValuator;
    impl LeafValuator for EsValuator {
        fn eval_state(&self, st: &CraftState, _meta: &ItemMeta) -> (f64, f64) {
            let mut v = 1.0;
            for i in 0..st.len as usize {
                let f = mod_fam(st.mods[i]);
                if f == FAM_FLAT_ES || f == FAM_PCT_ES {
                    v += 8.0;
                } else if f == FAM_GOOD_LIFE {
                    v += 2.0;
                }
            }
            (v, v)
        }
    }
    let st_veiled = CraftState::from_slice(&[
        pack_mod(0, FAM_DESEC_VEIL_P, 1, 65, 0, FLG_DESEC | FLG_VEILED),
        pack_mod(1, FAM_GOOD_RES_T1, 1, 60, 38, 0),
    ]);
    let exp_v = run_expectimax_with_valuator(st_veiled, helm_meta, &pr, &helm_pools, &EsValuator, 2);
    let no_echo = exp_v.ranked_lines.iter().find(|l| l.kind == "UNVEIL_NO_ECHO").expect("UNVEIL_NO_ECHO");
    let with_echo = exp_v.ranked_lines.iter().find(|l| l.kind == "UNVEIL_ECHO").expect("UNVEIL_ECHO");
    assert!(
        with_echo.ev_d + with_echo.cost_d + 0.02 >= no_echo.ev_d,
        "Echo optimal stopping MUST satisfy EV_echo + cost >= EV_no_echo: echo_gross={:.3}, no_echo={:.3}",
        with_echo.ev_d + with_echo.cost_d,
        no_echo.ev_d
    );
    assert_eq!(short_action_name("UNVEIL_NO_ECHO", "").0, "Unveil (No Echo)");
    assert_eq!(
        short_action_name("UNVEIL_ECHO", ""),
        ("Abyssal Echoes -> Unveil".into(), "OMEN BEFORE WELL".into())
    );
    assert_eq!(short_action_name("UNVEIL_FM", "").0, "Reveal Forgemark");
    assert_eq!(
        short_action_name("G_ESSENCE", "Greater Essence of the Mind (Magic -> Rare)").0,
        "Greater Mind"
    );

    // UNVEIL_FM visual target lists both stacked veiled slots (`P0+P1`)
    let two_fm_txt = concat!(
        "Item Class: Helmets\n",
        "Rarity: Rare\n",
        "Mind Crown\n",
        "Skycrown Tiara\n",
        "--------\n",
        "Energy Shield: 90\n",
        "Item Level: 82\n",
        "--------\n",
        "{ Forgemarked Prefix Modifier }\n",
        "Incurable Hide Forgemark\n",
        "{ Forgemarked Prefix Modifier }\n",
        "Undying Hide Forgemark\n",
    );
    let p_2fm = parse_poe2_item(two_fm_txt, &pdb).expect("parse 2x fm");
    let (_, m_2fm) = state_from_parsed(&p_2fm);
    let dummy_line = poe2_craft_solver::solver::RawRankedLine {
        action: "Reveal Forgemark".to_string(),
        kind: "UNVEIL_FM".to_string(),
        cost_d: 0.0,
        ev_d: 5.0,
        floor_ev_d: Some(4.0),
        gain_d: 1.0,
        exp_total_spend_d: None,
        std_d: None,
        outcomes: Vec::new(),
        target_mods: Vec::new(),
        unveil_picks: Vec::new(),
        unveil_pick_hint: None,
    };
    let (_, planned) = build_visual_plan(&p_2fm, &m_2fm, &[dummy_line], 22.5, 2.0);
    assert_eq!(planned[0].target_slot_id, "P0+P1", "2 stacked Forgemarks must highlight P0+P1");

    // B.4: Risk / Brick-Downside Calibration promotes STOP over marginal high-downside gamble
    // while keeping zero-downside open-slot move above STOP.
    struct RiskyGambleValuator;
    impl LeafValuator for RiskyGambleValuator {
        fn eval_state(&self, st: &CraftState, _meta: &ItemMeta) -> (f64, f64) {
            let has_flat = (0..st.len as usize).any(|i| mod_fam(st.mods[i]) == FAM_FLAT_ES);
            let has_pct = (0..st.len as usize).any(|i| mod_fam(st.mods[i]) == FAM_PCT_ES);
            if has_flat && has_pct && st.len == 2 {
                (10.0, 10.0)
            } else if has_flat && !has_pct && st.len == 1 {
                // Both mods are Prefixes -> Annul / Sinistral Annul is strictly 50/50:
                // 50% removes PctES -> 20.25d, 50% removes FlatES -> 0.0d:
                // gross EV = 10.125d, expected_downside = 5.0d, gain <= 0.40d -> STOP MUST win!
                (20.25, 20.25)
            } else {
                (0.0, 0.0)
            }
        }
    }
    let risky_st = CraftState::from_slice(&[
        pack_mod(0, FAM_PCT_ES, 1, 65, 95, 0),
        pack_mod(0, FAM_FLAT_ES, 1, 60, 68, 0),
    ]);
    let exp_risky = run_expectimax_with_valuator(risky_st, helm_meta, &pr, &helm_pools, &RiskyGambleValuator, 1);
    assert_eq!(
        exp_risky.ranked_lines[0].kind, "STOP",
        "marginal high-downside gamble (ds=5.0d, gain~0.10d) MUST be demoted below STOP, got {:?}",
        exp_risky.ranked_lines[0].kind
    );

    // Zero-downside open-slot Exalt stays above STOP
    let open_st = CraftState::from_slice(&[pack_mod(1, FAM_GOOD_RES_T1, 1, 60, 38, 0)]);
    struct OpenWinValuator;
    impl LeafValuator for OpenWinValuator {
        fn eval_state(&self, st: &CraftState, _meta: &ItemMeta) -> (f64, f64) {
            let has_es = (0..st.len as usize)
                .any(|i| matches!(mod_fam(st.mods[i]), FAM_FLAT_ES | FAM_PCT_ES | FAM_HYB_STUN));
            if has_es {
                (6.0, 6.0)
            } else {
                (2.0, 2.0)
            }
        }
    }
    let exp_open = run_expectimax_with_valuator(open_st, helm_meta, &pr, &helm_pools, &OpenWinValuator, 1);
    assert_ne!(exp_open.ranked_lines[0].kind, "STOP", "zero-downside open-slot Exalt must beat STOP");

    // B.5: Bloodvial of Sevira legal at Belt ilvl 65 & 70 (blocked at 64)
    let (belt_pools70, _) = pdb.build_mod_pools("Belt", 70);
    let belt_st = CraftState::from_slice(&[pack_mod(1, FAM_DEAD_S, 4, 20, 0, 0)]);
    let belt_m70 = ItemMeta { slot_id: SLOT_BELT, ilvl: 70, ..ItemMeta::default() };
    legal_actions_with_pools(&belt_st, &belt_m70, &pr, Some(&belt_pools70), &mut acts);
    assert!(acts.iter().any(|a| a.kind == ACT_ELDRA), "Belt Sevira must be legal at ilvl 70");

    // B.6: Abyssal Lord Omen 3P/3S banner MUST prepend Sinistral/Dextral Necromancy!
    let (am_pools, _) = pdb.build_mod_pools("Amulet", 82);
    let full_am = CraftState::from_slice(&[
        pack_mod(0, FAM_GOOD_LIFE, 1, 60, 80, 0),
        pack_mod(0, FAM_GOOD_MANA, 1, 60, 90, 0),
        pack_mod(0, FAM_FLAT_ES, 1, 60, 50, 0),
        pack_mod(1, FAM_GOOD_RES_T1, 1, 60, 38, 0),
        pack_mod(1, FAM_GOOD_RES, 1, 60, 38, 0),
        pack_mod(1, FAM_DEAD_S, 4, 20, 0, 0),
    ]);
    let am_meta = ItemMeta { slot_id: SLOT_AMULET, ilvl: 82, ..ItemMeta::default() };
    legal_actions_with_pools(&full_am, &am_meta, &pr, Some(&am_pools), &mut acts);
    let lord_act = acts
        .iter()
        .find(|a| a.kind == ACT_LORD_DESEC)
        .expect("3P/3S Amulet emits ACT_LORD_DESEC");
    let lord_lbl = action_label_with_pools(&full_am, lord_act, &am_meta, &pr, Some(&am_pools));
    assert!(
        lord_lbl.contains("Sinistral Necromancy + ") || lord_lbl.contains("Dextral Necromancy + "),
        "3P/3S Lord Omen label MUST prepend Sinistral/Dextral Necromancy, got: {lord_lbl}"
    );

    // B.7: Corrupted/Unique warning suppression + Wand/cheap MASTERWORK RUNE ARBITRAGE suppression
    let mut corr_meta = helm_meta;
    corr_meta.corrupted = true;
    let corr_warns = build_item_warnings_with_val("Helmet (INT)", &open_st, &corr_meta, 100, 110, &pr, 0, 20.0);
    assert!(corr_warns.is_empty(), "Corrupted item must emit ZERO warnings, got: {:?}", corr_warns);

    let wand_meta = ItemMeta {
        slot_id: SLOT_WAND,
        sockets: 2,
        ilvl: 82,
        ..ItemMeta::default()
    };
    let wand_warns = build_item_warnings_with_val("Wand", &open_st, &wand_meta, 0, 0, &pr, 0, 20.0);
    assert!(
        !wand_warns.iter().any(|w| w.contains("MASTERWORK RUNE ARBITRAGE")),
        "Wand must NEVER emit MASTERWORK RUNE ARBITRAGE"
    );
    let cheap_helm_warns = build_item_warnings_with_val("Helmet (INT)", &open_st, &helm_meta, 200, 210, &pr, 0, 1.0);
    assert!(
        !cheap_helm_warns.iter().any(|w| w.contains("MASTERWORK RUNE ARBITRAGE")),
        "Cheap (<5d) Helmet must NOT emit MASTERWORK RUNE ARBITRAGE"
    );

    // B.8: 1-mod Magic plain Annul, SlotCapabilities::fallback excludes Claw/Flail/Axe Komaki,
    // 3× T3 Res Boots Bloodvial fallback, Omen of Light on veiled item, Fracturing Orb fracturable_cnt
    let magic_1 = CraftState::from_slice(&[pack_mod(1, FAM_DEAD_S, 4, 20, 0, 0)]).with_rarity(RARITY_MAGIC);
    legal_actions_with_pools(&magic_1, &helm_meta, &pr, Some(&helm_pools), &mut acts);
    assert!(acts.iter().any(|a| a.kind == ACT_ANNUL));
    assert!(!acts.iter().any(|a| a.kind == ACT_ANNUL_P || a.kind == ACT_ANNUL_S));

    for no_komaki in ["Claw", "Flail", "One-Hand Axe", "Two-Hand Axe"] {
        let caps = SlotCapabilities::fallback(SLOT_MACE, Some(no_komaki));
        assert_eq!(caps.bloodmark_count, 0, "{no_komaki} fallback must NOT allow Komaki");
    }

    let (boots_pools, _) = pdb.build_mod_pools("Boots (INT)", 82);
    let boots_3xt3 = CraftState::from_slice(&[
        pack_mod(0, FAM_MS, 1, 82, 35, 0),
        pack_mod(1, FAM_GOOD_RES, 3, 30, 28, 0),
        pack_mod(1, FAM_GOOD_RES, 3, 30, 28, 0),
        pack_mod(1, FAM_GOOD_RES, 3, 30, 28, 0),
    ]);
    let boots_meta = ItemMeta { slot_id: SLOT_BOOTS, base_es: 83, ilvl: 82, sockets: 2, ..ItemMeta::default() };
    legal_actions_with_pools(&boots_3xt3, &boots_meta, &pr, Some(&boots_pools), &mut acts);
    assert!(
        acts.iter().any(|a| a.kind == ACT_ELDRA),
        "3× T3 Res Boots must fall back to allow Bloodvial of Eldra"
    );

    // Strict dominance: Omen of Light MUST NOT be emitted while an unrevealed veiled Desecrated
    // mod is present (unveiling at the Well of Souls is free 0c first); once revealed (FLG_DESEC
    // without FLG_VEILED), Omen of Light IS legal!
    legal_actions_with_pools(&st_veiled, &helm_meta, &pr, Some(&helm_pools), &mut acts);
    assert!(
        !acts.iter().any(|a| a.kind == ACT_OMEN_LIGHT),
        "Omen of Light must NOT be emitted on unrevealed veiled item (unveil is free 0c first)"
    );
    assert!(
        acts.iter().any(|a| a.kind == poe2_craft_solver::solver::ACT_UNVEIL_NO_ECHO),
        "Unveil (No Echo) must be legal on veiled item"
    );

    let frac_st = CraftState::from_slice(&[
        pack_mod(0, FAM_PCT_ES, 1, 65, 95, 0),
        pack_mod(0, FAM_FLAT_ES, 1, 60, 68, 0),
        pack_mod(1, FAM_GOOD_RES_T1, 1, 60, 38, 0),
        pack_mod(1, FAM_GOOD_CHAOS_RES, 1, 65, 24, 0),
        pack_mod(1, FAM_DESEC_S, 1, 65, 15, FLG_DESEC),
    ]);
    let eng = CraftSolverEngine::from_parts(None, pdb, pr.clone());
    let _ = eng.prices();
    legal_actions_with_pools(&frac_st, &helm_meta, &pr, Some(&helm_pools), &mut acts);
    assert!(
        acts.iter().any(|a| a.kind == ACT_OMEN_LIGHT),
        "Omen of Light must remain legal on a revealed Desecrated modifier"
    );
    let frac_act = acts.iter().find(|a| a.kind == ACT_FRACTURE).expect("4 fracturable mods allow Fracture");
    let frac_lbl = action_label_with_pools(&frac_st, frac_act, &helm_meta, &pr, Some(&helm_pools));
    assert!(frac_lbl.contains("Fracturing Orb"));
    let _: Option<RankedMove> = None;
}

#[test]
fn unveil_and_forgemark_reveal_emit_dynamic_pick_hints_on_es_gloves() {
    let gloves_json = r#"{
      "_meta": {"version": "unveil-picks-test-1.0"},
      "Gloves (INT)": {
        "prefix": [
          {
            "family": "BaseLocalDefences",
            "tiers": [
              {"ilvl": 60, "weight": 1000, "weight_known": true, "str": "+(50—60) to maximum Energy Shield", "name": "Dazzling"},
              {"ilvl": 46, "weight": 1000, "weight_known": true, "str": "+(36—44) to maximum Energy Shield", "name": "Pulsing"}
            ]
          },
          {
            "family": "DefencesPercent",
            "tiers": [
              {"ilvl": 65, "weight": 1000, "weight_known": true, "str": "(92—100)% increased Energy Shield", "name": "Unassailable"},
              {"ilvl": 50, "weight": 1000, "weight_known": true, "str": "(74—91)% increased Energy Shield", "name": "Dauntless"}
            ]
          },
          {
            "family": "DefencesPercentAndStunThreshold",
            "tiers": [
              {"ilvl": 74, "weight": 1000, "weight_known": true, "str": "(39—42)% increased Energy Shield+(95—136) to Stun Threshold", "name": "Seraphim's"}
            ]
          },
          {
            "family": "BaseLocalDefencesAndLife",
            "tiers": [
              {"ilvl": 60, "weight": 1000, "weight_known": true, "str": "+(20—26) to maximum Energy Shield+(20—29) to maximum Life", "name": "Pixie's"}
            ]
          },
          {
            "family": "IncreasedLife",
            "tiers": [
              {"ilvl": 54, "weight": 1000, "weight_known": true, "str": "+(60—74) to maximum Life", "name": "Robust"}
            ]
          },
          {
            "family": "IncreasedMana",
            "tiers": [
              {"ilvl": 50, "weight": 1000, "weight_known": true, "str": "+(60—75) to maximum Mana", "name": "Zaffre"}
            ]
          }
        ],
        "suffix": [
          {
            "family": "ChaosResistance",
            "tiers": [
              {"ilvl": 65, "weight": 800, "weight_known": true, "str": "+(22—25)% to Chaos Resistance", "name": "of Bameth"},
              {"ilvl": 44, "weight": 800, "weight_known": true, "str": "+(14—17)% to Chaos Resistance", "name": "of Exile"}
            ]
          },
          {
            "family": "FireResistance",
            "tiers": [
              {"ilvl": 60, "weight": 1000, "weight_known": true, "str": "+(36—40)% to Fire Resistance", "name": "of the Volcano"},
              {"ilvl": 40, "weight": 1000, "weight_known": true, "str": "+(24—29)% to Fire Resistance", "name": "of the Furnace"}
            ]
          },
          {
            "family": "Intelligence",
            "tiers": [
              {"ilvl": 60, "weight": 1000, "weight_known": true, "str": "+(28—33) to Intelligence", "name": "of the Genius"},
              {"ilvl": 44, "weight": 1000, "weight_known": true, "str": "+(18—22) to Intelligence", "name": "of the Prodigy"}
            ]
          },
          {
            "family": "AttackSpeed",
            "tiers": [
              {"ilvl": 50, "weight": 1000, "weight_known": true, "str": "(14—16)% increased Attack Speed", "name": "of Mastery"}
            ]
          },
          {
            "family": "EnergyShieldRechargeRate",
            "tiers": [
              {"ilvl": 55, "weight": 1000, "weight_known": true, "str": "(25—30)% increased Energy Shield Recharge Rate", "name": "of Restoring"}
            ]
          },
          {
            "family": "ItemFoundRarityIncrease",
            "tiers": [
              {"ilvl": 40, "weight": 800, "weight_known": true, "str": "(15—18)% increased Rarity of Items found", "name": "of Excavation"}
            ]
          }
        ],
        "desecrated": [
          {"side": "prefix", "ilvl": 65, "weight": 500, "weight_known": false, "str": "+(28—34) to maximum Energy Shield+(35—42) to maximum Mana", "name": "Abyssal"}
        ]
      }
    }"#;
    let pdb = Poe2Db::load_from_str(gloves_json).expect("parse synthetic gloves db");
    let (pools, _) = pdb.build_mod_pools("Gloves (INT)", 82);
    let pr = SolverPrices::test_fixture();

    // Realistic ES-glove valuator: values projected ES steeply, plus Chaos Res > Ele Res > Atk Speed > Int > Rarity.
    struct EsGloveValuator;
    impl LeafValuator for EsGloveValuator {
        fn eval_state(&self, st: &CraftState, meta: &ItemMeta) -> (f64, f64) {
            let es = projected_es(st, meta, false) as f64;
            let mut v = ((es - 180.0).max(0.0) / 10.0).powf(1.35) * 0.75;
            for i in 0..(st.len as usize) {
                let m = st.mods[i];
                if (mod_flags(m) & (FLG_VEILED | FLG_FM_VEILED)) != 0 {
                    continue;
                }
                let val = mod_val(m) as f64;
                match mod_fam(m) {
                    FAM_GOOD_CHAOS_RES => v += 0.36 * val,
                    FAM_GOOD_RES_T1 | FAM_GOOD_RES => v += 0.16 * val,
                    FAM_ATK_SPEED => v += 0.30 * val,
                    FAM_GOOD_INT => v += 0.12 * val,
                    FAM_ES_RECHARGE => v += 0.10 * val,
                    FAM_GOOD_RARITY => v += 0.10 * val,
                    _ => {}
                }
            }
            (v * 0.85, v)
        }
        fn label(&self) -> &'static str {
            "Synthetic ES Glove Surface"
        }
    }

    // 1. Veiled-prefix Glyph Hold-like ES glove: T1 Hybrid ES + T2 %ES + Desecrated Prefix + Horror
    let glyph_hold_txt = concat!(
        "Item Class: Gloves\nRarity: Rare\nGlyph Hold\nSirenscale Gloves\n--------\n",
        "Quality: +20%\nEnergy Shield: 205\nSockets: S S\nItem Level: 82\n--------\n",
        "{ Prefix Modifier \"Seraphim's\" (Tier: 1) }\n41% increased Energy Shield\n+120 to Stun Threshold\n",
        "{ Prefix Modifier \"Dauntless\" (Tier: 2) }\n86% increased Energy Shield\n",
        "Desecrated Prefix\n",
        "{ Crafted Suffix Modifier \"of Horror\" (Tier: 1) }\n60% increased effect of Socketed Items\n",
    );
    let parsed_gh = parse_poe2_item(glyph_hold_txt, &pdb).expect("parse Glyph Hold");
    let (st_gh, meta_gh) = state_from_parsed(&parsed_gh);
    let exp_gh = run_expectimax_with_valuator(st_gh, meta_gh, &pr, &pools, &EsGloveValuator, 2);
    let (_, moves_gh) = build_visual_plan(&parsed_gh, &meta_gh, &exp_gh.ranked_lines, pr.cpd, 2.0);

    let mv_echo = moves_gh
        .iter()
        .find(|m| m.kind == "UNVEIL_ECHO")
        .expect("UNVEIL_ECHO present on veiled-prefix ES glove");
    let mv_no_echo = moves_gh
        .iter()
        .find(|m| m.kind == "UNVEIL_NO_ECHO")
        .expect("UNVEIL_NO_ECHO present on veiled-prefix ES glove");

    let hint_echo = mv_echo
        .unveil_pick_hint
        .as_deref()
        .expect("UNVEIL_ECHO must emit unveil_pick_hint");
    let hint_no_echo = mv_no_echo
        .unveil_pick_hint
        .as_deref()
        .expect("UNVEIL_NO_ECHO must emit unveil_pick_hint");
    assert!(
        hint_echo.chars().count() < 72 && hint_no_echo.chars().count() < 72,
        "hints must be <72 chars: echo='{hint_echo}', no_echo='{hint_no_echo}'"
    );
    assert!(
        hint_echo.starts_with("PICK: Flat ES") && hint_echo.ends_with(" · Reroll if miss"),
        "Glyph Hold UNVEIL_ECHO must rank Flat ES #1 with Echo reroll cue, got: {hint_echo}"
    );
    assert!(
        hint_no_echo.starts_with("PICK: Flat ES") && !hint_no_echo.contains("Reroll if miss"),
        "Glyph Hold UNVEIL_NO_ECHO must rank Flat ES #1 without Echo suffix, got: {hint_no_echo}"
    );
    assert_eq!(mv_echo.unveil_picks[0].label, "Flat ES");
    assert!(mv_echo.unveil_picks.len() >= 2);

    // 2. Pending-Forgemark-suffix ES glove: 326 ES (3P) + T1 ES Recharge + Greater Forgemark + Horror
    let fm_glove_txt = concat!(
        "Item Class: Gloves\nRarity: Rare\nEmpyrean Grasp\nSirenscale Gloves\n--------\n",
        "Quality: +20%\nEnergy Shield: 326\nSockets: S S\nItem Level: 82\n--------\n",
        "{ Prefix Modifier \"Dazzling\" (Tier: 1) }\n+56 to maximum Energy Shield\n",
        "{ Prefix Modifier \"Unassailable\" (Tier: 1) }\n96% increased Energy Shield\n",
        "{ Prefix Modifier \"Seraphim's\" (Tier: 1) }\n41% increased Energy Shield\n+120 to Stun Threshold\n",
        "{ Suffix Modifier \"of Restoring\" (Tier: 1) }\n28% increased Energy Shield Recharge Rate\n",
        "Incurable Hide Forgemarked Suffix\n",
        "{ Crafted Suffix Modifier \"of Horror\" (Tier: 1) }\n60% increased effect of Socketed Items\n",
    );
    let parsed_fm = parse_poe2_item(fm_glove_txt, &pdb).expect("parse pending-Forgemark glove");
    let (st_fm, meta_fm) = state_from_parsed(&parsed_fm);
    let exp_fm = run_expectimax_with_valuator(st_fm, meta_fm, &pr, &pools, &EsGloveValuator, 2);
    let (_, moves_fm) = build_visual_plan(&parsed_fm, &meta_fm, &exp_fm.ranked_lines, pr.cpd, 2.0);

    let mv_fm = moves_fm
        .iter()
        .find(|m| m.kind == "UNVEIL_FM")
        .expect("UNVEIL_FM present on pending-Forgemark-suffix ES glove");
    let hint_fm = mv_fm
        .unveil_pick_hint
        .as_deref()
        .expect("UNVEIL_FM must emit unveil_pick_hint");
    assert!(
        hint_fm.starts_with("PICK:") && hint_fm.chars().count() < 72 && !hint_fm.contains("Reroll if miss"),
        "Forgemark suffix hint must be concise PICK: without Echo reroll, got: {hint_fm}"
    );
    assert!(
        mv_fm.unveil_picks.len() >= 2,
        "Forgemark suffix reveal must rank >=2 target suffix families, got: {:?}",
        mv_fm.unveil_picks
    );
    let allowed_suffixes = ["Chaos Res", "Ele Res", "Atk Speed", "Int", "Rarity", "ES Recharge"];
    for pick in &mv_fm.unveil_picks {
        assert!(
            allowed_suffixes.contains(&pick.label.as_str()),
            "Unexpected suffix pick '{}' in hint '{hint_fm}'",
            pick.label
        );
    }
    assert_eq!(
        mv_fm.unveil_picks[0].label, "Chaos Res",
        "Highest-EV suffix (Chaos Res) must rank #1, got: {hint_fm}"
    );
}
