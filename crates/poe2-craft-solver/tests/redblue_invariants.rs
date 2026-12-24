//! Permanent Red/Blue Adversarial Regression Test Suite for `poe2-craft-solver` (PoE2 1.0).
//!
//! 100% self-contained (zero skips even without `%LOCALAPPDATA%` files) via deterministic
//! synthetic `Poe2Db` + `GbdtBank` (`POE2TR02`) fixtures, plus optional live-artifact checks
//! whenever `eval_trees_1_0.bin` and `poe2db_1_0.json` are present on disk.

use std::collections::HashSet;
use std::path::PathBuf;

use poe2_craft_solver::gbdt::N_FEATURES;
use poe2_craft_solver::parser::{parsed_mod_to_token, short_action_name};
use poe2_craft_solver::solver::{
    ACT_ALCHEMY, ACT_ANNUL, ACT_AUGMENT, ACT_CATALYSE_P, ACT_CATALYSE_S, ACT_CHAOS_1C,
    ACT_CHAOS_LOOP, ACT_ELDRA, ACT_ESSENCE_DESEC_CYCLE_P, ACT_ESSENCE_DESEC_CYCLE_S,
    ACT_ESSENCE_RARE, ACT_EXALT_P, ACT_EXALT_P2, ACT_EXALT_S, ACT_EXALT_S2, ACT_FRACTURE,
    ACT_G_ESSENCE, ACT_HIDE_2X_P, ACT_HIDE_35, ACT_HIDE_50, ACT_HIDE_S_35, ACT_LORD_DESEC,
    ACT_OMEN_LIGHT, ACT_REGAL, ACT_RIB_P, ACT_RIB_S, ACT_STOP, ACT_TRANSMUTE, ACT_UNVEIL_FM,
    ACT_UPGRADE_FM, action_label,
    action_label_with_pools, legal_actions, legal_actions_with_pools, transitions,
};
use poe2_craft_solver::state::*;
use poe2_craft_solver::*;

// ============================================================================
// Deterministic Synthetic Fixtures (POE2TR02 GbdtBank + Poe2Db)
// ============================================================================

/// A single decision stump: if `x[feat] <= thr` add `left_v`, else add `right_v`.
#[derive(Copy, Clone)]
struct Stump {
    feat: u8,
    thr: f64,
    left_v: f64,
    right_v: f64,
}

/// Build an in-memory `POE2TR02` binary buffer with arbitrary stumps per slot.
fn build_synthetic_poe2tr02(slots: &[(u32, f64, f64, &[Stump])]) -> Vec<u8> {
    let mut buf = Vec::new();
    buf.extend_from_slice(b"POE2TR02");
    buf.extend_from_slice(&(slots.len() as u32).to_le_bytes());
    buf.extend_from_slice(&(N_FEATURES as u32).to_le_bytes());

    for &(slot_id, b25, b50, stumps) in slots {
        buf.extend_from_slice(&slot_id.to_le_bytes());
        for baseline in [b25, b50] {
            let n_trees = stumps.len() as u32;
            let n_nodes = (stumps.len() * 3) as u32;
            buf.extend_from_slice(&baseline.to_le_bytes());
            buf.extend_from_slice(&n_trees.to_le_bytes());
            buf.extend_from_slice(&n_nodes.to_le_bytes());
            for ti in 0..stumps.len() {
                buf.extend_from_slice(&((ti * 3) as u32).to_le_bytes());
            }
            for (ti, st) in stumps.iter().enumerate() {
                let base = (ti * 3) as u32;
                // Split node
                buf.push(0);
                buf.push(st.feat);
                buf.push(0);
                buf.push(0);
                buf.extend_from_slice(&(base + 1).to_le_bytes());
                buf.extend_from_slice(&(base + 2).to_le_bytes());
                buf.extend_from_slice(&st.thr.to_le_bytes());
                // Left leaf
                buf.push(1);
                buf.push(0);
                buf.push(0);
                buf.push(0);
                buf.extend_from_slice(&0u32.to_le_bytes());
                buf.extend_from_slice(&0u32.to_le_bytes());
                buf.extend_from_slice(&st.left_v.to_le_bytes());
                // Right leaf
                buf.push(1);
                buf.push(0);
                buf.push(0);
                buf.push(0);
                buf.extend_from_slice(&0u32.to_le_bytes());
                buf.extend_from_slice(&0u32.to_le_bytes());
                buf.extend_from_slice(&st.right_v.to_le_bytes());
            }
        }
    }
    buf
}

/// Build a comprehensive synthetic `Poe2Db` with capability tables matching PoE2 1.0 truth.
fn build_redblue_poe2db() -> Poe2Db {
    let json = r#"{
      "_meta": {"version": "redblue-synthetic-1.0"},
      "Helmet (INT)": {
        "prefix": [
          {
            "family": "BaseLocalDefences",
            "tiers": [
              {"ilvl": 60, "weight": 1000, "weight_known": true, "str": "+(61—73) to maximum Energy Shield", "name": "Dazzling"},
              {"ilvl": 54, "weight": 1000, "weight_known": true, "str": "+(48—60) to maximum Energy Shield", "name": "Blazing"},
              {"ilvl": 46, "weight": 1000, "weight_known": true, "str": "+(42—47) to maximum Energy Shield", "name": "Pulsing"},
              {"ilvl": 20, "weight": 1000, "weight_known": true, "str": "+(15—22) to maximum Energy Shield", "name": "Shining"}
            ]
          },
          {
            "family": "DefencesPercent",
            "tiers": [
              {"ilvl": 65, "weight": 1000, "weight_known": true, "str": "(92—100)% increased Energy Shield", "name": "Unassailable"},
              {"ilvl": 60, "weight": 1000, "weight_known": true, "str": "(80—91)% increased Energy Shield", "name": "Indomitable"},
              {"ilvl": 35, "weight": 1000, "weight_known": true, "str": "(45—55)% increased Energy Shield", "name": "Resolute"}
            ]
          },
          {
            "family": "DefencesPercentAndStunThreshold",
            "tiers": [
              {"ilvl": 74, "weight": 800, "weight_known": true, "str": "(33—42)% increased Energy Shield + +(40—55) to Stun Threshold", "name": "Seraphim's"}
            ]
          },
          {
            "family": "ItemFoundRarityIncreasePrefix",
            "tiers": [
              {"ilvl": 47, "weight": 1000, "weight_known": true, "str": "(16—19)% increased Rarity of Items found", "name": "Hoarder's"}
            ]
          },
          {
            "family": "IncreasedMana",
            "tiers": [
              {"ilvl": 44, "weight": 1000, "weight_known": true, "str": "+(70—85) to maximum Mana", "name": "Aqua"},
              {"ilvl": 12, "weight": 1000, "weight_known": true, "str": "+(15—25) to maximum Mana", "name": "Beryl"}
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
            "family": "LightningResistance",
            "tiers": [
              {"ilvl": 60, "weight": 1000, "weight_known": true, "str": "+(31—35)% to Lightning Resistance", "name": "of the Maelstrom"}
            ]
          },
          {
            "family": "ChaosResistance",
            "tiers": [
              {"ilvl": 56, "weight": 250, "weight_known": true, "str": "+(16—19)% to Chaos Resistance", "name": "of Expulsion"}
            ]
          },
          {
            "family": "LocalAttributeRequirements",
            "tiers": [
              {"ilvl": 52, "weight": 800, "weight_known": true, "str": "30% reduced Attribute Requirements", "name": "of the Skilled"}
            ]
          },
          {
            "family": "ItemFoundRarityIncrease",
            "tiers": [
              {"ilvl": 60, "weight": 500, "weight_known": true, "str": "(18—24)% increased Rarity of Items found", "name": "of Excavation"}
            ]
          }
        ],
        "essence": [
          {"gen": "suffix", "ilvl": 40, "name": "Greater Essence of Opulence", "family": "ItemFoundRarityIncrease", "str": "(15—18)% increased Rarity of Items found"}
        ],
        "perfect_essence": [],
        "bloodmark": [
          {"gen": "suffix", "ilvl": 65, "weight": 1000, "weight_known": true, "family": "BloodmarkHelm1", "str": "12% increased Light Radius"},
          {"gen": "suffix", "ilvl": 65, "weight": 1000, "weight_known": true, "family": "BloodmarkHelm2", "str": "10% reduced Stun Duration on you"},
          {"gen": "suffix", "ilvl": 65, "weight": 1000, "weight_known": true, "family": "BloodmarkHelm3", "str": "15% increased Stun Recovery"}
        ]
      },
      "Boots (INT)": {
        "prefix": [
          {
            "family": "MovementVelocity",
            "tiers": [
              {"ilvl": 82, "weight": 1000, "weight_known": true, "str": "35% increased Movement Speed", "name": "Hellion's"},
              {"ilvl": 65, "weight": 1000, "weight_known": true, "str": "30% increased Movement Speed", "name": "Cheetah's"},
              {"ilvl": 46, "weight": 1000, "weight_known": true, "str": "25% increased Movement Speed", "name": "Gazelle's"}
            ]
          },
          {
            "family": "BaseLocalDefences",
            "tiers": [
              {"ilvl": 54, "weight": 1000, "weight_known": true, "str": "+(48—60) to maximum Energy Shield", "name": "Blazing"},
              {"ilvl": 46, "weight": 1000, "weight_known": true, "str": "+(42—47) to maximum Energy Shield", "name": "Pulsing"},
              {"ilvl": 20, "weight": 1000, "weight_known": true, "str": "+(14—20) to maximum Energy Shield", "name": "Shining"}
            ]
          },
          {
            "family": "DefencesPercent",
            "tiers": [
              {"ilvl": 65, "weight": 1000, "weight_known": true, "str": "(92—100)% increased Energy Shield", "name": "Unassailable"},
              {"ilvl": 54, "weight": 1000, "weight_known": true, "str": "(68—79)% increased Energy Shield", "name": "Dauntless"}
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
        ],
        "essence": [
          {"gen": "suffix", "ilvl": 40, "name": "Greater Essence of Opulence", "family": "ItemFoundRarityIncrease", "str": "(15—18)% increased Rarity of Items found"}
        ],
        "perfect_essence": [
          {"gen": "suffix", "ilvl": 1, "name": "Essence of Horror", "family": "EssenceOfHorror", "str": "60% increased effect of Socketed Augment Items"}
        ],
        "bloodmark": [
          {"gen": "suffix", "ilvl": 65, "weight": 1000, "weight_known": true, "family": "EldraCBF", "str": "Cannot be Frozen"},
          {"gen": "suffix", "ilvl": 65, "weight": 1000, "weight_known": true, "family": "EldraChill", "str": "Immune to Chill"},
          {"gen": "suffix", "ilvl": 65, "weight": 1000, "weight_known": true, "family": "EldraDecomp", "str": "Grants Skill: Decompose"}
        ]
      },
      "Gloves (INT)": {
        "prefix": [
          {
            "family": "BaseLocalDefences",
            "tiers": [
              {"ilvl": 54, "weight": 1000, "weight_known": true, "str": "+(48—60) to maximum Energy Shield", "name": "Blazing"}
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
              {"ilvl": 74, "weight": 1000, "weight_known": true, "str": "(35—42)% increased Energy Shield + +(40—55) to Stun Threshold", "name": "Seraphim's"}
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
            "family": "LifeRegeneration",
            "tiers": [
              {"ilvl": 28, "weight": 1000, "weight_known": true, "str": "5.0 Life Regeneration per second", "name": "of the Newt"}
            ]
          }
        ],
        "essence": [
          {"gen": "suffix", "ilvl": 40, "name": "Greater Essence of Opulence", "family": "ItemFoundRarityIncrease", "str": "(15—18)% increased Rarity of Items found"}
        ],
        "perfect_essence": [
          {"gen": "suffix", "ilvl": 1, "name": "Essence of Horror", "family": "EssenceOfHorror", "str": "60% increased effect of Socketed Augment Items"}
        ],
        "bloodmark": [
          {"gen": "suffix", "ilvl": 65, "weight": 1000, "weight_known": true, "family": "GloveBM1", "str": "10% increased Light Radius"}
        ]
      },
      "Body Armour (INT)": {
        "prefix": [
          {"family": "DefencesPercent", "tiers": [{"ilvl": 65, "weight": 1000, "weight_known": true, "str": "(92—100)% increased Energy Shield", "name": "Unassailable"}]}
        ],
        "suffix": [
          {"family": "FireResistance", "tiers": [{"ilvl": 60, "weight": 1000, "weight_known": true, "str": "+(36—40)% to Fire Resistance", "name": "of Magma"}]}
        ],
        "essence": [],
        "perfect_essence": [],
        "bloodmark": [
          {"gen": "suffix", "ilvl": 65, "weight": 1000, "weight_known": true, "family": "BodyBM1", "str": "10% increased Skill Reservation Efficiency"}
        ]
      },
      "Focus": {
        "prefix": [
          {"family": "DefencesPercent", "tiers": [{"ilvl": 65, "weight": 1000, "weight_known": true, "str": "(92—100)% increased Energy Shield", "name": "Unassailable"}]}
        ],
        "suffix": [
          {"family": "CastSpeed", "tiers": [{"ilvl": 60, "weight": 1000, "weight_known": true, "str": "(21—25)% increased Cast Speed", "name": "of Resonance"}]}
        ],
        "essence": [
          {"gen": "suffix", "ilvl": 60, "name": "Greater Essence of Alacrity", "family": "CastSpeed", "str": "(21—25)% increased Cast Speed"}
        ],
        "perfect_essence": [],
        "bloodmark": []
      },
      "Tower Shield": {
        "prefix": [
          {"family": "FlatAR", "tiers": [{"ilvl": 60, "weight": 1000, "weight_known": true, "str": "+120 to Armour", "name": "Carapaced"}]}
        ],
        "suffix": [
          {"family": "LifeRegeneration", "tiers": [{"ilvl": 20, "weight": 1000, "weight_known": true, "str": "4 Life Regeneration per second", "name": "of the Newt"}]}
        ],
        "essence": [],
        "perfect_essence": [],
        "bloodmark": []
      },
      "Ring": {
        "prefix": [
          {
            "family": "IncreasedLife",
            "tags": ["life"],
            "tiers": [
              {"ilvl": 50, "weight": 1000, "weight_known": true, "str": "+(70—89) to maximum Life", "name": "Vigorous"},
              {"ilvl": 8, "weight": 1000, "weight_known": true, "str": "+(10—19) to maximum Life", "name": "Lizard's"}
            ]
          },
          {"family": "IncreasedMana", "tags": ["mana"], "tiers": [{"ilvl": 50, "weight": 1000, "weight_known": true, "str": "+(80—99) to maximum Mana", "name": "Cobalt"}]},
          {"family": "LightRadius", "tiers": [{"ilvl": 12, "weight": 1000, "weight_known": true, "str": "+12 to Light Radius", "name": "Shining"}]},
          {"family": "Accuracy", "tiers": [{"ilvl": 10, "weight": 1000, "weight_known": true, "str": "+18 to Accuracy Rating", "name": "Sturdy"}]}
        ],
        "suffix": [
          {"family": "LifeRegeneration", "tiers": [{"ilvl": 12, "weight": 1000, "weight_known": true, "str": "2.1 Life Regeneration per second", "name": "of the Newt"}]},
          {"family": "Strength", "tags": ["attribute"], "tiers": [{"ilvl": 10, "weight": 1000, "weight_known": true, "str": "+7 to Strength", "name": "of the Brute"}]},
          {"family": "ReducedAttrReq", "tiers": [{"ilvl": 15, "weight": 1000, "weight_known": true, "str": "15% reduced Attribute Requirements", "name": "of the Worthy"}]},
          {"family": "FireResistance", "tags": ["fire", "resistance"], "tiers": [{"ilvl": 60, "weight": 500, "weight_known": true, "str": "+(36—40)% to Fire Resistance", "name": "of Magma"}]}
        ],
        "desecrated_prefix": [
          {"ilvl": 65, "weight": 1000, "weight_known": true, "family": "DesecRingLife", "str": "+(50—65) to maximum Life"},
          {"ilvl": 65, "weight": 2000, "weight_known": true, "family": "DesecRingDeadP", "str": "+15 to Light Radius"}
        ],
        "desecrated_suffix": [
          {"ilvl": 65, "weight": 1000, "weight_known": true, "family": "DesecRingRes", "str": "+(14—16)% to Fire and Chaos Resistances"},
          {"ilvl": 65, "weight": 2000, "weight_known": true, "family": "DesecRingDeadS", "str": "10% increased Stun Recovery"}
        ],
        "essence": [
          {"gen": "suffix", "ilvl": 40, "name": "Greater Essence of Opulence", "family": "ItemFoundRarityIncrease", "str": "(15—18)% increased Rarity of Items found"}
        ],
        "perfect_essence": [],
        "bloodmark": [
          {"gen": "suffix", "ilvl": 65, "weight": 1000, "weight_known": true, "family": "RithvaBM", "str": "15% increased Stun Recovery"}
        ]
      },
      "Amulet": {
        "prefix": [
          {"family": "IncreasedLife", "tags": ["life"], "tiers": [{"ilvl": 50, "weight": 1000, "weight_known": true, "str": "+(70—89) to maximum Life", "name": "Vigorous"}]},
          {"family": "IncreasedMana", "tags": ["mana"], "tiers": [{"ilvl": 50, "weight": 1000, "weight_known": true, "str": "+(80—99) to maximum Mana", "name": "Cobalt"}]}
        ],
        "suffix": [
          {"family": "FireResistance", "tags": ["fire", "resistance"], "tiers": [{"ilvl": 60, "weight": 1000, "weight_known": true, "str": "+(36—40)% to Fire Resistance", "name": "of Magma"}]}
        ],
        "essence": [
          {"gen": "suffix", "ilvl": 40, "name": "Greater Essence of Opulence", "family": "ItemFoundRarityIncrease", "str": "(15—18)% increased Rarity of Items found"}
        ],
        "perfect_essence": [],
        "bloodmark": [
          {"gen": "suffix", "ilvl": 65, "weight": 1000, "weight_known": true, "family": "AmuletBM", "str": "10% increased Skill Reservation Efficiency"}
        ]
      },
      "Belt": {
        "prefix": [
          {"family": "IncreasedLife", "tiers": [{"ilvl": 50, "weight": 1000, "weight_known": true, "str": "+(70—89) to maximum Life", "name": "Vigorous"}]}
        ],
        "suffix": [
          {"family": "LifeRegeneration", "tiers": [{"ilvl": 20, "weight": 1000, "weight_known": true, "str": "5.0 Life Regeneration per second", "name": "of the Newt"}]}
        ],
        "essence": [],
        "perfect_essence": [],
        "bloodmark": [
          {"gen": "suffix", "ilvl": 65, "weight": 1000, "weight_known": true, "family": "SeviraCharm", "str": "+1 Charm Slot"},
          {"gen": "suffix", "ilvl": 65, "weight": 1000, "weight_known": true, "family": "SeviraDead", "str": "10% increased Stun Recovery"}
        ]
      },
      "Quiver": {
        "prefix": [
          {"family": "FlatAtkDmg", "tiers": [{"ilvl": 60, "weight": 1000, "weight_known": true, "str": "Adds 15 to 25 Physical Damage to Attacks", "name": "Flaring"}]}
        ],
        "suffix": [
          {"family": "LifeRegeneration", "tiers": [{"ilvl": 20, "weight": 1000, "weight_known": true, "str": "4 Life Regeneration per second", "name": "of the Newt"}]}
        ],
        "essence": [],
        "perfect_essence": [],
        "bloodmark": []
      },
      "Wand": {
        "prefix": [
          {"family": "SpellSkills", "tiers": [{"ilvl": 72, "weight": 500, "weight_known": true, "str": "+3 to Level of all Chaos Spell Skills", "name": "Cataclysmic"}]},
          {"family": "GainExtraLight", "tiers": [{"ilvl": 75, "weight": 1000, "weight_known": true, "str": "Gain (28—30)% of Damage as Extra Lightning Damage", "name": "Stormbound"}]},
          {"family": "IncreasedMana", "tiers": [{"ilvl": 65, "weight": 1000, "weight_known": true, "str": "+(150—164) to maximum Mana", "name": "Blue"}]}
        ],
        "suffix": [
          {"family": "SpellCrit", "tiers": [{"ilvl": 60, "weight": 1000, "weight_known": true, "str": "(54—59)% increased Critical Hit Chance for Spells", "name": "of Ruin"}]}
        ],
        "essence": [
          {"gen": "suffix", "ilvl": 60, "name": "Greater Essence of Alacrity", "family": "CastSpeed", "str": "(21—25)% increased Cast Speed"}
        ],
        "perfect_essence": [
          {"gen": "prefix", "ilvl": 72, "name": "Perfect Essence of Sorcery", "family": "SpellSkills", "str": "+2 to Level of all Spell Skills"}
        ],
        "bloodmark": [
          {"gen": "suffix", "ilvl": 65, "weight": 1000, "weight_known": true, "family": "KomakiBM", "str": "10% increased Skill Reservation Efficiency"}
        ]
      },
      "Staff": {
        "prefix": [
          {"family": "SpellDmg", "tiers": [{"ilvl": 65, "weight": 1000, "weight_known": true, "str": "(90—110)% increased Spell Damage", "name": "Runic"}]}
        ],
        "suffix": [
          {"family": "CastSpeed", "tiers": [{"ilvl": 60, "weight": 1000, "weight_known": true, "str": "(32—40)% increased Cast Speed", "name": "of Resonance"}]}
        ],
        "essence": [
          {"gen": "suffix", "ilvl": 60, "name": "Greater Essence of Alacrity", "family": "CastSpeed", "str": "(32—40)% increased Cast Speed"}
        ],
        "perfect_essence": [
          {"gen": "prefix", "ilvl": 72, "name": "Perfect Essence of Sorcery", "family": "SpellSkills", "str": "+3 to Level of all Spell Skills"}
        ],
        "bloodmark": [
          {"gen": "suffix", "ilvl": 65, "weight": 1000, "weight_known": true, "family": "StaffBM", "str": "10% increased Skill Reservation Efficiency"}
        ]
      },
      "Sceptre": {
        "prefix": [
          {"family": "Good_Spirit", "tiers": [{"ilvl": 60, "weight": 1000, "weight_known": true, "str": "(40—50)% increased Spirit", "name": "Spiritual"}]}
        ],
        "suffix": [
          {"family": "LifeRegeneration", "tiers": [{"ilvl": 20, "weight": 1000, "weight_known": true, "str": "5 Life Regeneration per second", "name": "of the Newt"}]}
        ],
        "essence": [],
        "perfect_essence": [],
        "bloodmark": []
      },
      "Bow": {
        "prefix": [
          {"family": "PhysPct", "tiers": [{"ilvl": 78, "weight": 500, "weight_known": true, "str": "(200—220)% increased Physical Damage", "name": "Tyrannical"}]}
        ],
        "suffix": [
          {"family": "AttackSpeed", "tiers": [{"ilvl": 77, "weight": 1000, "weight_known": true, "str": "(20—24)% increased Attack Speed", "name": "of Celebration"}]},
          {"family": "LifeRegeneration", "tiers": [{"ilvl": 20, "weight": 1000, "weight_known": true, "str": "4 Life Regeneration per second", "name": "of the Newt"}]}
        ],
        "essence": [
          {"gen": "suffix", "ilvl": 30, "name": "Greater Essence of Haste", "family": "AttackSpeed", "str": "(14—16)% increased Attack Speed"}
        ],
        "perfect_essence": [
          {"gen": "suffix", "ilvl": 72, "name": "Perfect Essence of Battle", "family": "AttackSkills", "str": "+2 to Level of all Attack Skills"},
          {"gen": "suffix", "ilvl": 65, "name": "Sovereign Alloy", "family": "SovereignAlloy", "str": "25% increased effect of Socketed Augment Items"}
        ],
        "bloodmark": [
          {"gen": "suffix", "ilvl": 65, "weight": 1000, "weight_known": true, "family": "BowBM", "str": "10% increased Stun Recovery"}
        ]
      },
      "Talisman": {
        "prefix": [
          {"family": "PhysPct", "tiers": [{"ilvl": 78, "weight": 500, "weight_known": true, "str": "(180—200)% increased Physical Damage", "name": "Tyrannical"}]}
        ],
        "suffix": [
          {"family": "LifeRegeneration", "tiers": [{"ilvl": 20, "weight": 1000, "weight_known": true, "str": "4 Life Regeneration per second", "name": "of the Newt"}]}
        ],
        "essence": [
          {"gen": "suffix", "ilvl": 60, "name": "Greater Essence of Haste", "family": "AttackSpeed", "str": "(22—26)% increased Attack Speed"}
        ],
        "perfect_essence": [
          {"gen": "suffix", "ilvl": 72, "name": "Perfect Essence of Battle", "family": "AttackSkills", "str": "+3 to Level of all Attack Skills"},
          {"gen": "suffix", "ilvl": 65, "name": "Sovereign Alloy", "family": "SovereignAlloy", "str": "25% increased effect of Socketed Augment Items"}
        ],
        "bloodmark": [
          {"gen": "suffix", "ilvl": 65, "weight": 1000, "weight_known": true, "family": "TalismanBM", "str": "10% increased Stun Recovery"}
        ]
      },
      "Claw": {
        "prefix": [
          {"family": "PhysPct", "tiers": [{"ilvl": 78, "weight": 500, "weight_known": true, "str": "(160—180)% increased Physical Damage", "name": "Tyrannical"}]}
        ],
        "suffix": [
          {"family": "LifeRegeneration", "tiers": [{"ilvl": 20, "weight": 1000, "weight_known": true, "str": "4 Life Regeneration per second", "name": "of the Newt"}]}
        ],
        "essence": [],
        "perfect_essence": [],
        "bloodmark": []
      }
    }"#;
    Poe2Db::load_from_str(json).expect("redblue synthetic poe2db parses")
}

/// Build a realistic multi-slot synthetic `GbdtBank` covering Helmet, Boots, Gloves, Ring, Wand.
fn build_redblue_gbdt() -> GbdtBank {
    let helmet_stumps = [
        // Reward ES (feat 0) strongly so hitting ES prefix on 2S Tiara is hugely profitable
        Stump {
            feat: 0,
            thr: 180.0,
            left_v: 0.0,
            right_v: 1.15,
        },
        Stump {
            feat: 0,
            thr: 260.0,
            left_v: 0.0,
            right_v: 1.25,
        },
        // Modest reward for Rarity (feat 12) & Ele Res (feat 9)
        Stump {
            feat: 12,
            thr: 14.0,
            left_v: 0.0,
            right_v: 0.35,
        },
        Stump {
            feat: 9,
            thr: 28.0,
            left_v: 0.0,
            right_v: 0.30,
        },
    ];
    let boots_stumps = [
        Stump {
            feat: 0,
            thr: 200.0,
            left_v: 0.0,
            right_v: 1.6,
        },
        Stump {
            feat: 6,
            thr: 34.0,
            left_v: 0.0,
            right_v: 1.4,
        },
    ];
    let gloves_stumps = [
        // 3x T1 ES 2S Gloves -> es_q20 > 300 -> exp_m1(0.3 + 2.4) ≈ 13.88d (must NOT clamp to 1.0d!)
        Stump {
            feat: 0,
            thr: 280.0,
            left_v: 0.0,
            right_v: 2.4,
        },
    ];
    let ring_stumps = [
        // Dead 6-mod ring -> exp_m1(0.03) ≈ 0.03d (~0.68c < 2c!).
        // Even replacing 1 mod with 1 res or 1 life barely adds +0.06d (< Collarbone + Dextral Necro cost).
        Stump {
            feat: 3,
            thr: 65.0,
            left_v: 0.0,
            right_v: 0.04,
        },
        Stump {
            feat: 9,
            thr: 30.0,
            left_v: 0.0,
            right_v: 0.05,
        },
        Stump {
            feat: 10,
            thr: 14.0,
            left_v: 0.0,
            right_v: 0.05,
        },
    ];
    let wand_stumps = [
        Stump {
            feat: 15,
            thr: 2.5,
            left_v: 0.0,
            right_v: 0.9,
        },
        Stump {
            feat: 18,
            thr: 30.0,
            left_v: 0.0,
            right_v: 0.6,
        },
    ];

    let bytes = build_synthetic_poe2tr02(&[
        (SLOT_HELMET as u32, 0.15, 0.20, &helmet_stumps),
        (SLOT_BOOTS as u32, 0.35, 0.50, &boots_stumps),
        (SLOT_GLOVES as u32, 0.25, 0.30, &gloves_stumps),
        (SLOT_RING as u32, 0.02, 0.03, &ring_stumps),
        (SLOT_WAND as u32, 0.25, 0.35, &wand_stumps),
    ]);
    GbdtBank::load_from_bytes(&bytes).expect("synthetic POE2TR02 loads")
}

/// Locate live `%LOCALAPPDATA%` (or env override) artifacts if installed on this machine.
fn find_live_artifacts() -> Option<(PathBuf, PathBuf)> {
    if let (Ok(g), Ok(d)) = (
        std::env::var("POE2_CRAFT_GBDT_PATH"),
        std::env::var("POE2_CRAFT_POE2DB_PATH"),
    ) {
        let gp = PathBuf::from(g);
        let dp = PathBuf::from(d);
        if gp.exists() && dp.exists() {
            return Some((gp, dp));
        }
    }
    let la = std::env::var("LOCALAPPDATA").ok()?;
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
}

fn assert_no_recombinator_in_report(rep: &SolveReport) {
    assert!(
        !rep.engine.to_ascii_lowercase().contains("recombinator"),
        "engine string leaked Recombinator"
    );
    for w in &rep.warnings {
        assert!(
            !w.to_ascii_lowercase().contains("recombinator"),
            "warning leaked Recombinator: {w}"
        );
    }
    for mv in &rep.ranked_lines {
        assert!(
            !mv.action.to_ascii_lowercase().contains("recombinator")
                && !mv.short_name.to_ascii_lowercase().contains("recombinator")
                && !mv.target_mod_text.to_ascii_lowercase().contains("recombinator")
                && !mv.next_step_short.to_ascii_lowercase().contains("recombinator"),
            "ranked move leaked Recombinator: {:?}",
            mv
        );
        for o in &mv.outcomes {
            assert!(
                !o.label.to_ascii_lowercase().contains("recombinator")
                    && !o.next_best.to_ascii_lowercase().contains("recombinator"),
                "outcome leaked Recombinator: {:?}",
                o
            );
        }
    }
    if let Some(mdp) = &rep.mdp {
        for mv in &mdp.ranked_lines {
            assert!(
                !mv.action.to_ascii_lowercase().contains("recombinator"),
                "MDP ranked line leaked Recombinator: {}",
                mv.action
            );
        }
    }
}

// ============================================================================
// INVARIANT 1: Rarity Legality Matrix
// ============================================================================

#[test]
fn inv_01a_normal_white_skycrown_tiara_only_stop_transmute_alchemy() {
    let white_tiara = concat!(
        "Item Class: Helmets\n",
        "Rarity: Normal\n",
        "Exceptional Skycrown Tiara\n",
        "--------\n",
        "Quality: +26% (augmented)\n",
        "Energy Shield: 113 (augmented)\n",
        "--------\n",
        "Requirements:\n",
        "Level: 72\n",
        "Int: 145\n",
        "--------\n",
        "Sockets: S S\n",
        "--------\n",
        "Item Level: 82\n",
    );

    let pdb = build_redblue_poe2db();
    let parsed = parse_poe2_item(white_tiara, &pdb).expect("parse white Skycrown Tiara");
    assert_eq!(parsed.base_type, "Skycrown Tiara");
    assert_eq!(parsed.slot_key, "Helmet (INT)");
    assert_eq!(parsed.sockets, 2);
    assert_eq!(parsed.ilvl, 82);
    assert!(parsed.mods.is_empty());

    let (st, meta) = state_from_parsed(&parsed);
    assert!(st.is_normal());
    assert!(!st.is_magic());
    assert!(!st.is_rare());
    assert!(!meta.corrupted);
    assert_eq!(meta.base_es, 90);
    assert_eq!(meta.sockets, 2);

    let (pools, _) = pdb.build_mod_pools(&parsed.slot_key, meta.ilvl);
    let pr = SolverPrices::test_fixture();
    let mut acts = Vec::new();
    legal_actions_with_pools(&st, &meta, &pr, Some(&pools), &mut acts);

    let allowed: HashSet<u8> = [ACT_STOP, ACT_TRANSMUTE, ACT_ALCHEMY].into_iter().collect();
    let found: HashSet<u8> = acts.iter().map(|a| a.kind).collect();
    assert_eq!(
        found, allowed,
        "Normal item MUST allow ONLY {{STOP, TRANSMUTE, ALCHEMY}}, got {:?}",
        acts
    );

    // Explicitly verify forbidden action families never appear
    for forbidden in [
        ACT_RIB_P,
        ACT_RIB_S,
        ACT_EXALT_P,
        ACT_EXALT_P2,
        ACT_EXALT_S,
        ACT_EXALT_S2,
        ACT_CHAOS_LOOP,
        ACT_CHAOS_1C,
        ACT_G_ESSENCE,
        ACT_ESSENCE_RARE,
        ACT_HIDE_35,
        ACT_HIDE_50,
        ACT_HIDE_S_35,
        ACT_ELDRA,
        ACT_AUGMENT,
        ACT_REGAL,
    ] {
        assert!(
            !found.contains(&forbidden),
            "Normal item emitted forbidden action kind {forbidden}"
        );
    }

    // End-to-end Expectimax + MDP check
    let mut eng = CraftSolverEngine::from_parts(Some(build_redblue_gbdt()), pdb, pr);
    let rep = eng
        .solve_item(white_tiara, 2, true)
        .expect("solve white tiara");
    let kinds: HashSet<&str> = rep.ranked_lines.iter().map(|m| m.kind.as_str()).collect();
    assert_eq!(
        kinds,
        ["STOP", "TRANSMUTE", "ALCHEMY"].into_iter().collect(),
        "Expectimax ranked lines must ONLY contain STOP/TRANSMUTE/ALCHEMY"
    );
    let mdp_kinds: HashSet<&str> = rep
        .mdp
        .as_ref()
        .unwrap()
        .ranked_lines
        .iter()
        .map(|m| m.kind.as_str())
        .collect();
    assert!(
        mdp_kinds
            .iter()
            .all(|k| matches!(*k, "STOP" | "TRANSMUTE" | "ALCHEMY")),
        "MDP ranked lines leaked illegal Normal action: {:?}",
        mdp_kinds
    );
}

#[test]
fn inv_01b_magic_1mod_and_2mod_legality_matrix() {
    let pdb = build_redblue_poe2db();
    let pr = SolverPrices::test_fixture();
    let (pools, _) = pdb.build_mod_pools("Helmet (INT)", 82);
    let meta = ItemMeta {
        slot_id: SLOT_HELMET,
        base_es: 90,
        ilvl: 82,
        sockets: 2,
        quality: 20,
        ..ItemMeta::default()
    };

    // 1-mod Magic (0P + 1S): ONLY {STOP, AUGMENT, REGAL, G_ESSENCE, ALCHEMY, ANNUL} (plain Annul, no wasted Omen)
    let m1 = CraftState::from_slice(&[pack_mod(1, FAM_DEAD_S, 2, 52, 0, 0)])
        .with_rarity(RARITY_MAGIC);
    let mut acts = Vec::new();
    legal_actions_with_pools(&m1, &meta, &pr, Some(&pools), &mut acts);
    let kinds1: HashSet<u8> = acts.iter().map(|a| a.kind).collect();
    assert_eq!(
        kinds1,
        [
            ACT_STOP,
            ACT_AUGMENT,
            ACT_REGAL,
            ACT_G_ESSENCE,
            ACT_ALCHEMY,
            ACT_ANNUL,
        ]
        .into_iter()
        .collect(),
        "1-mod Magic must ONLY allow {{STOP, AUGMENT, REGAL, G_ESSENCE, ALCHEMY, ANNUL}}, got {:?}",
        acts
    );

    // 2-mod Magic (1P + 1S, non-Rarity): ONLY {STOP, REGAL, G_ESSENCE, ALCHEMY, ANNUL_P, ANNUL_S}
    let m2 = CraftState::from_slice(&[
        pack_mod(0, FAM_PCT_ES, 1, 65, 95, 0),
        pack_mod(1, FAM_GOOD_RES_T1, 1, 60, 38, 0),
    ])
    .with_rarity(RARITY_MAGIC);
    legal_actions_with_pools(&m2, &meta, &pr, Some(&pools), &mut acts);
    let kinds2: HashSet<u8> = acts.iter().map(|a| a.kind).collect();
    assert_eq!(
        kinds2,
        [
            ACT_STOP,
            ACT_REGAL,
            ACT_G_ESSENCE,
            ACT_ALCHEMY,
            poe2_craft_solver::solver::ACT_ANNUL_P,
            poe2_craft_solver::solver::ACT_ANNUL_S,
        ]
        .into_iter()
        .collect(),
        "2-mod Magic must ONLY allow {{STOP, REGAL, G_ESSENCE, ALCHEMY, ANNUL_P, ANNUL_S}} (no AUGMENT), got {:?}",
        acts
    );
    assert!(
        !kinds2.contains(&ACT_AUGMENT),
        "2-mod Magic (1P+1S) must NOT allow AUGMENT"
    );
}

#[test]
fn inv_01c_unique_corrupted_mirrored_unidentified_only_stop() {
    let pdb = build_redblue_poe2db();
    let pr = SolverPrices::test_fixture();
    let mut eng = CraftSolverEngine::from_parts(Some(build_redblue_gbdt()), pdb.clone(), pr.clone());

    let uncraftable_cases = [
        (
            "Unique",
            "Item Class: Helmets\nRarity: Unique\nCrown of Eyes\nSkycrown Tiara\n--------\nEnergy Shield: 90\nItem Level: 82\n",
        ),
        (
            "Corrupted",
            "Item Class: Helmets\nRarity: Rare\nDoom Crown\nSkycrown Tiara\n--------\nEnergy Shield: 90\nItem Level: 82\n--------\n{ Prefix Modifier \"Unassailable\" (Tier: 1) }\n96% increased Energy Shield\n--------\nCorrupted\n",
        ),
        (
            "Mirrored",
            "Item Class: Helmets\nRarity: Rare\nMirror Crown\nSkycrown Tiara\n--------\nEnergy Shield: 90\nItem Level: 82\n--------\n{ Prefix Modifier \"Unassailable\" (Tier: 1) }\n96% increased Energy Shield\n--------\nMirrored\n",
        ),
        (
            "Unidentified",
            "Item Class: Helmets\nRarity: Rare\nSkycrown Tiara\n--------\nEnergy Shield: 90\nItem Level: 82\n--------\nUnidentified\n",
        ),
    ];

    for (label, txt) in uncraftable_cases {
        let parsed = parse_poe2_item(txt, &pdb).expect(label);
        let (st, meta) = state_from_parsed(&parsed);
        assert!(meta.corrupted, "{label} must set corrupted=true");

        let mut acts = Vec::new();
        legal_actions(&st, &meta, &pr, &mut acts);
        assert_eq!(acts.len(), 1, "{label} must have exactly 1 legal action");
        assert_eq!(acts[0].kind, ACT_STOP, "{label} must ONLY allow STOP");

        let rep = eng.solve_item(txt, 2, true).expect(label);
        assert_eq!(
            rep.ranked_lines.len(),
            1,
            "{label} Expectimax must emit ONLY STOP"
        );
        assert_eq!(rep.ranked_lines[0].kind, "STOP");
        assert_eq!(
            rep.mdp.as_ref().unwrap().ranked_lines.len(),
            1,
            "{label} MDP must emit ONLY STOP"
        );
        assert_eq!(rep.mdp.as_ref().unwrap().ranked_lines[0].kind, "STOP");
    }
}

// ============================================================================
// INVARIANT 2: Minimum Modifier Level Family-Retention (min_ilvl = 44, 50, 70)
// ============================================================================

#[test]
fn inv_02_min_ilvl_family_retention_helmet_and_boots_i82() {
    let check_db = |pdb: &Poe2Db, tag: &str| {
        for slot_key in ["Helmet (INT)", "Boots (INT)"] {
            let (pools, _) = pdb.build_mod_pools(slot_key, 82);
            for (min_name, entries) in [
                ("p44", &pools.p44),
                ("p50", &pools.p50),
                ("p70", &pools.p70),
            ] {
                let has_pct_es = entries.iter().any(|e| mod_fam(e.mod_u64) == FAM_PCT_ES);
                let has_flat_es = entries.iter().any(|e| mod_fam(e.mod_u64) == FAM_FLAT_ES);
                assert!(
                    has_pct_es,
                    "[{tag}] {slot_key} {min_name} dropped DefencesPercent (%ES) family!"
                );
                assert!(
                    has_flat_es,
                    "[{tag}] {slot_key} {min_name} dropped BaseLocalDefences (Flat ES) family!"
                );
            }
            // In p70, retained %ES and Flat ES MUST be T1 (highest rollable tier)!
            let pct_p70: Vec<u8> = pools
                .p70
                .iter()
                .filter(|e| mod_fam(e.mod_u64) == FAM_PCT_ES)
                .map(|e| mod_tier(e.mod_u64))
                .collect();
            let flat_p70: Vec<u8> = pools
                .p70
                .iter()
                .filter(|e| mod_fam(e.mod_u64) == FAM_FLAT_ES)
                .map(|e| mod_tier(e.mod_u64))
                .collect();
            assert!(
                pct_p70.contains(&1),
                "[{tag}] {slot_key} p70 must retain T1 %ES, got tiers {:?}",
                pct_p70
            );
            assert!(
                flat_p70.contains(&1),
                "[{tag}] {slot_key} p70 must retain T1 Flat ES, got tiers {:?}",
                flat_p70
            );
        }
    };

    // Always run on synthetic PoE2Db
    let synth = build_redblue_poe2db();
    check_db(&synth, "synthetic");

    // Optionally verify on live poe2db_1_0.json when installed
    if let Some((_, dp)) = find_live_artifacts() {
        let live_db = Poe2Db::load_from_file(&dp).expect("load live poe2db");
        check_db(&live_db, "live");
    }
}

// ============================================================================
// INVARIANT 3: 1-Mod Magic Dominance & UI Highlight
// ============================================================================

#[test]
fn inv_03a_skycrown_tiara_of_the_skilled_augment_beats_regal_and_highlights_p0() {
    let tiara_txt = concat!(
        "Item Class: Helmets\n",
        "Rarity: Magic\n",
        "Skycrown Tiara of the Skilled\n",
        "--------\n",
        "Quality: +20% (augmented)\n",
        "Energy Shield: 108 (augmented)\n",
        "Sockets: S S\n",
        "Item Level: 82\n",
        "--------\n",
        "{ Suffix Modifier \"of the Skilled\" (Tier: 1) }\n",
        "30% reduced Attribute Requirements\n",
    );

    let check_engine = |eng: &mut CraftSolverEngine, tag: &str| {
        let rep = eng
            .solve_item(tiara_txt, 2, false)
            .expect("solve Skycrown Tiara of the Skilled");
        assert_eq!(rep.base_type, "Skycrown Tiara", "[{tag}]");
        assert_eq!(rep.slot_key, "Helmet (INT)", "[{tag}]");
        assert_eq!(rep.sockets, 2, "[{tag}]");

        let g_aug = rep
            .ranked_lines
            .iter()
            .find(|m| m.kind == "AUGMENT" && m.action.contains("Greater"))
            .unwrap_or_else(|| panic!("[{tag}] missing Greater Augment"));
        let g_regal = rep
            .ranked_lines
            .iter()
            .find(|m| m.kind == "REGAL" && m.action.contains("Greater"))
            .unwrap_or_else(|| panic!("[{tag}] missing Greater Regal"));

        assert!(
            g_aug.ev_d > g_regal.ev_d,
            "[{tag}] Greater Augment (i44+) EV={:.3}d MUST strictly beat Greater Regal EV={:.3}d",
            g_aug.ev_d,
            g_regal.ev_d
        );
        assert_eq!(
            g_aug.target_slot_id, "P0",
            "[{tag}] 0P+1S Magic Augment MUST highlight P0, NOT S1!"
        );
        assert_ne!(g_aug.target_slot_id, "S1");
    };

    let mut synth_eng = CraftSolverEngine::from_parts(
        Some(build_redblue_gbdt()),
        build_redblue_poe2db(),
        SolverPrices::test_fixture(),
    );
    check_engine(&mut synth_eng, "synthetic");

    if let Some((gp, dp)) = find_live_artifacts() {
        let mut live_eng = CraftSolverEngine::load(&gp, &dp).expect("load live engine");
        live_eng.set_prices(SolverPrices::test_fixture());
        check_engine(&mut live_eng, "live");
    }
}

#[test]
fn inv_03b_unfaltering_kamasan_tiara_augment_highlights_s0() {
    let kamasan_txt = concat!(
        "Item Class: Helmets\n",
        "Rarity: Magic\n",
        "Unfaltering Kamasan Tiara\n",
        "--------\n",
        "Energy Shield: 200 (augmented)\n",
        "Sockets: S\n",
        "Item Level: 82\n",
        "--------\n",
        "{ Prefix Modifier \"Unfaltering\" (Tier: 1) }\n",
        "92% increased Energy Shield\n",
    );

    let mut eng = CraftSolverEngine::from_parts(
        Some(build_redblue_gbdt()),
        build_redblue_poe2db(),
        SolverPrices::test_fixture(),
    );
    let rep = eng
        .solve_item(kamasan_txt, 2, false)
        .expect("solve Unfaltering Kamasan Tiara");
    assert_eq!(rep.base_type, "Kamasan Tiara");
    assert_eq!(rep.slot_key, "Helmet (INT)");

    let g_aug = rep
        .ranked_lines
        .iter()
        .find(|m| m.kind == "AUGMENT" && m.action.contains("Greater"))
        .expect("Greater Augment present on 1P+0S Magic");
    assert_eq!(
        g_aug.target_slot_id, "S0",
        "1P+0S Magic Augment MUST highlight S0!"
    );
}

// ============================================================================
// INVARIANT 4: 1 Crafted Mod Cap & Slot-Exact Essences
// ============================================================================

#[test]
fn inv_04a_crafted_mod_cap_blocks_subsequent_essences() {
    let pdb = build_redblue_poe2db();
    let pr = SolverPrices::test_fixture();
    let mut acts = Vec::new();
    let mut pbuf = Vec::new();
    let mut pbuf2 = Vec::new();
    let mut trans = Vec::new();

    // Case 1: Boots Magic -> Opulence sets FLG_CRAFTED -> Horror MUST be illegal on resulting Rare!
    let (boots_pools, _) = pdb.build_mod_pools("Boots (INT)", 82);
    let boots_meta = ItemMeta {
        slot_id: SLOT_BOOTS,
        base_es: 83,
        ilvl: 82,
        sockets: 2,
        quality: 20,
        ..ItemMeta::default()
    };
    let boots_magic = CraftState::from_slice(&[
        pack_mod(0, FAM_MS, 1, 82, 35, 0),
        pack_mod(1, FAM_DEAD_S, 4, 28, 0, 0),
    ])
    .with_rarity(RARITY_MAGIC);
    legal_actions_with_pools(&boots_magic, &boots_meta, &pr, Some(&boots_pools), &mut acts);
    let ge_boots = acts
        .iter()
        .find(|a| a.kind == ACT_G_ESSENCE)
        .copied()
        .expect("Opulence legal on Magic Boots");
    transitions(
        &boots_magic,
        &ge_boots,
        &boots_meta,
        &boots_pools,
        &mut pbuf,
        &mut pbuf2,
        &mut trans,
    );
    let rare_boots = trans[0].1;
    assert!(rare_boots.is_rare());
    // PoE2 1.0 verified live: Greater Essences (Magic -> Rare) DO stamp FLG_CRAFTED and consume 1/1 crafted cap!
    assert_ne!(
        rare_boots.flags_union() & FLG_CRAFTED,
        0,
        "ACT_G_ESSENCE (Magic -> Rare) MUST stamp FLG_CRAFTED (verified live PoE2 1.0)"
    );
    legal_actions_with_pools(&rare_boots, &boots_meta, &pr, Some(&boots_pools), &mut acts);
    assert!(
        !acts.iter().any(|a| a.kind == ACT_ESSENCE_RARE),
        "Rare Essences/Horror MUST be blocked after Magic->Rare Greater Essence consumes 1/1 crafted cap!"
    );
    // Clean (Regaled) Rare boots allow 1 Rare Essence (Horror), which stamps FLG_CRAFTED and blocks a 2nd!
    let clean_rare_boots = CraftState::from_slice(&[
        pack_mod(0, FAM_MS, 1, 82, 35, 0),
        pack_mod(1, FAM_DEAD_S, 4, 28, 0, 0),
        pack_mod(1, FAM_GOOD_RES, 1, 75, 42, 0),
    ]);
    legal_actions_with_pools(&clean_rare_boots, &boots_meta, &pr, Some(&boots_pools), &mut acts);
    let horror_act = acts
        .iter()
        .find(|a| a.kind == ACT_ESSENCE_RARE)
        .copied()
        .expect("Clean Rare boots must allow Rare Essences/Horror");
    transitions(
        &clean_rare_boots,
        &horror_act,
        &boots_meta,
        &boots_pools,
        &mut pbuf,
        &mut pbuf2,
        &mut trans,
    );
    let crafted_boots = trans[0].1;
    assert_ne!(
        crafted_boots.flags_union() & FLG_CRAFTED,
        0,
        "Rare Perfect/Corrupted Essence MUST set FLG_CRAFTED"
    );
    legal_actions_with_pools(&crafted_boots, &boots_meta, &pr, Some(&boots_pools), &mut acts);
    assert!(
        !acts.iter().any(|a| a.kind == ACT_ESSENCE_RARE),
        "2nd Rare Essence MUST be blocked once FLG_CRAFTED hits 1/1 crafted cap!"
    );

    // Case 2: Bow Magic -> Greater Essence of Haste sets FLG_CRAFTED -> blocks subsequent Rare Essences;
    // clean Rare Bow -> PE_Battle sets FLG_CRAFTED -> blocks 2nd Rare Essence!
    let (bow_pools, _) = pdb.build_mod_pools("Bow", 82);
    let bow_meta = ItemMeta {
        slot_id: SLOT_BOW,
        ilvl: 82,
        sockets: 2,
        ..ItemMeta::default()
    };
    let bow_magic = CraftState::from_slice(&[
        pack_mod(0, FAM_PHYS_PCT, 1, 78, 210, 0),
        pack_mod(1, FAM_DEAD_S, 4, 20, 0, 0),
    ])
    .with_rarity(RARITY_MAGIC);
    legal_actions_with_pools(&bow_magic, &bow_meta, &pr, Some(&bow_pools), &mut acts);
    let ge_bow = acts
        .iter()
        .find(|a| a.kind == ACT_G_ESSENCE)
        .copied()
        .expect("Haste legal on Magic Bow");
    transitions(
        &bow_magic,
        &ge_bow,
        &bow_meta,
        &bow_pools,
        &mut pbuf,
        &mut pbuf2,
        &mut trans,
    );
    let rare_bow = trans[0].1;
    assert_ne!(rare_bow.flags_union() & FLG_CRAFTED, 0);
    legal_actions_with_pools(&rare_bow, &bow_meta, &pr, Some(&bow_pools), &mut acts);
    assert!(
        !acts.iter().any(|a| a.kind == ACT_ESSENCE_RARE),
        "PE_Battle / SovAlloy MUST be blocked after Magic->Rare Greater Essence consumes 1/1 crafted cap!"
    );
    let clean_rare_bow = CraftState::from_slice(&[
        pack_mod(0, FAM_PHYS_PCT, 1, 78, 210, 0),
        pack_mod(1, FAM_DEAD_S, 4, 20, 0, 0),
        pack_mod(1, FAM_GOOD_RES, 1, 75, 42, 0),
    ]);
    legal_actions_with_pools(&clean_rare_bow, &bow_meta, &pr, Some(&bow_pools), &mut acts);
    let bow_ess = acts
        .iter()
        .find(|a| a.kind == ACT_ESSENCE_RARE)
        .copied()
        .expect("Clean Rare Bow must allow PE_Battle / SovAlloy");
    transitions(
        &clean_rare_bow,
        &bow_ess,
        &bow_meta,
        &bow_pools,
        &mut pbuf,
        &mut pbuf2,
        &mut trans,
    );
    let crafted_bow = trans[0].1;
    assert_ne!(crafted_bow.flags_union() & FLG_CRAFTED, 0);
    legal_actions_with_pools(&crafted_bow, &bow_meta, &pr, Some(&bow_pools), &mut acts);
    assert!(
        !acts.iter().any(|a| a.kind == ACT_ESSENCE_RARE),
        "2nd Rare Essence MUST be blocked once FLG_CRAFTED is set!"
    );

    // Case 3: Wand Magic -> Greater Essence of Alacrity sets FLG_CRAFTED -> blocks PE_Sorcery!
    let (wand_pools, _) = pdb.build_mod_pools("Wand", 82);
    let wand_meta = ItemMeta {
        slot_id: SLOT_WAND,
        ilvl: 82,
        ..ItemMeta::default()
    };
    let wand_magic = CraftState::from_slice(&[pack_mod(0, FAM_DEAD_P, 4, 40, 0, 0)])
        .with_rarity(RARITY_MAGIC);
    legal_actions_with_pools(&wand_magic, &wand_meta, &pr, Some(&wand_pools), &mut acts);
    let ge_wand = acts
        .iter()
        .find(|a| a.kind == ACT_G_ESSENCE)
        .copied()
        .expect("Alacrity legal on Magic Wand");
    transitions(
        &wand_magic,
        &ge_wand,
        &wand_meta,
        &wand_pools,
        &mut pbuf,
        &mut pbuf2,
        &mut trans,
    );
    let rare_wand = trans[0].1;
    assert_ne!(rare_wand.flags_union() & FLG_CRAFTED, 0);
    legal_actions_with_pools(&rare_wand, &wand_meta, &pr, Some(&wand_pools), &mut acts);
    assert!(
        !acts.iter().any(|a| a.kind == ACT_ESSENCE_RARE),
        "PE_Sorcery MUST be blocked after Magic->Rare Greater Essence consumes 1/1 crafted cap!"
    );
}

#[test]
fn inv_04b_slot_exact_opulence_alacrity_claw_and_duplicate_family_guard() {
    let pr = SolverPrices::test_fixture();
    let mut acts = Vec::new();
    let one_p_magic =
        CraftState::from_slice(&[pack_mod(0, FAM_GOOD_LIFE, 1, 60, 80, 0)]).with_rarity(RARITY_MAGIC);

    let mut check_db = |pdb: &Poe2Db, tag: &str| {
        // Opulence LEGAL on Helmet, Boots, Gloves, Ring, Amulet
        for sk in ["Helmet (INT)", "Boots (INT)", "Gloves (INT)", "Ring", "Amulet"] {
            let sid = slot_key_to_id(sk);
            let (pools, _) = pdb.build_mod_pools(sk, 82);
            let meta = ItemMeta {
                slot_id: sid,
                ilvl: 82,
                ..ItemMeta::default()
            };
            assert!(
                pools
                    .caps
                    .essences
                    .iter()
                    .any(|e| e.is_greater && e.name.eq_ignore_ascii_case("Greater Essence of Opulence")),
                "[{tag}] {sk} MUST have Greater Essence of Opulence"
            );
            legal_actions_with_pools(&one_p_magic, &meta, &pr, Some(&pools), &mut acts);
            assert!(
                acts.iter().any(|a| a.kind == ACT_G_ESSENCE),
                "[{tag}] Opulence MUST be legal on {sk}"
            );
        }

        // Opulence ILLEGAL on Body, Focus, Shield, Belt, Quiver
        for sk in ["Body Armour (INT)", "Focus", "Tower Shield", "Belt", "Quiver"] {
            let (pools, _) = pdb.build_mod_pools(sk, 82);
            assert!(
                !pools
                    .caps
                    .essences
                    .iter()
                    .any(|e| e.name.eq_ignore_ascii_case("Greater Essence of Opulence")),
                "[{tag}] Opulence MUST be illegal on {sk}"
            );
        }

        // Alacrity LEGAL on Wand, Staff, Focus; ILLEGAL on Sceptre, Talisman
        for sk in ["Wand", "Staff", "Focus"] {
            let sid = slot_key_to_id(sk);
            let (pools, _) = pdb.build_mod_pools(sk, 82);
            let meta = ItemMeta {
                slot_id: sid,
                ilvl: 82,
                ..ItemMeta::default()
            };
            assert!(
                pools
                    .caps
                    .essences
                    .iter()
                    .any(|e| e.is_greater && e.name.eq_ignore_ascii_case("Greater Essence of Alacrity")),
                "[{tag}] {sk} MUST have Greater Essence of Alacrity"
            );
            legal_actions_with_pools(&one_p_magic, &meta, &pr, Some(&pools), &mut acts);
            assert!(acts.iter().any(|a| a.kind == ACT_G_ESSENCE));
        }
        for sk in ["Sceptre", "Talisman"] {
            let (pools, _) = pdb.build_mod_pools(sk, 82);
            assert!(
                !pools
                    .caps
                    .essences
                    .iter()
                    .any(|e| e.name.eq_ignore_ascii_case("Greater Essence of Alacrity")),
                "[{tag}] Alacrity MUST be illegal on {sk}"
            );
        }

        // Claw has 0 essences -> G_ESSENCE / ESSENCE_RARE ALL ILLEGAL
        let (claw_pools, _) = pdb.build_mod_pools("Claw", 82);
        let claw_meta = ItemMeta {
            slot_id: slot_key_to_id("Claw"),
            ilvl: 82,
            ..ItemMeta::default()
        };
        legal_actions_with_pools(&one_p_magic, &claw_meta, &pr, Some(&claw_pools), &mut acts);
        assert!(
            !acts.iter().any(|a| a.kind == ACT_G_ESSENCE),
            "[{tag}] Claw must NOT allow G_ESSENCE"
        );
        let claw_rare = CraftState::from_slice(&[
            pack_mod(0, FAM_PHYS_PCT, 1, 78, 170, 0),
            pack_mod(1, FAM_DEAD_S, 4, 20, 0, 0),
        ]);
        legal_actions_with_pools(&claw_rare, &claw_meta, &pr, Some(&claw_pools), &mut acts);
        assert!(
            !acts
                .iter()
                .any(|a| matches!(a.kind, ACT_ESSENCE_RARE | ACT_G_ESSENCE)),
            "[{tag}] Claw must NOT allow ESSENCE_RARE / G_ESSENCE"
        );

        // Duplicate family guard: Magic item already having Rarity suffix CANNOT use Opulence
        let (helm_pools, _) = pdb.build_mod_pools("Helmet (INT)", 82);
        let helm_meta = ItemMeta {
            slot_id: SLOT_HELMET,
            ilvl: 82,
            ..ItemMeta::default()
        };
        let magic_has_rarity_s =
            CraftState::from_slice(&[pack_mod(1, FAM_GOOD_RARITY, 2, 60, 20, 0)])
                .with_rarity(RARITY_MAGIC);
        legal_actions_with_pools(
            &magic_has_rarity_s,
            &helm_meta,
            &pr,
            Some(&helm_pools),
            &mut acts,
        );
        assert!(
            !acts.iter().any(|a| a.kind == ACT_G_ESSENCE),
            "[{tag}] Magic item already having Rarity suffix MUST block Opulence"
        );
    };

    check_db(&build_redblue_poe2db(), "synthetic");
    if let Some((_, dp)) = find_live_artifacts() {
        let live_db = Poe2Db::load_from_file(&dp).expect("load live poe2db");
        check_db(&live_db, "live");
    }

    // Also verify SlotCapabilities::fallback agrees on Claw & Opulence/Alacrity slots
    assert!(SlotCapabilities::fallback(SLOT_SWORD, Some("Claw")).essences.is_empty());
    assert!(SlotCapabilities::fallback(SLOT_BODY, Some("Body Armour (INT)")).essences.is_empty());
    assert!(SlotCapabilities::fallback(SLOT_BELT, Some("Belt")).essences.is_empty());
    assert!(SlotCapabilities::fallback(SLOT_SCEPTRE, Some("Sceptre")).essences.is_empty());
}

// ============================================================================
// INVARIANT 5: Exact PoE2 1.0 Slot & Action Legality
// ============================================================================

#[test]
fn inv_05a_catalyse_ring_amulet_only_and_quiver_jawbone_and_nonfull_rib_guard() {
    let pdb = build_redblue_poe2db();
    let pr = SolverPrices::test_fixture();
    let mut acts = Vec::new();

    // Catalyse LEGAL on Ring & Amulet, ILLEGAL on Belt
    let open_rare = CraftState::from_slice(&[pack_mod(0, FAM_GOOD_LIFE, 1, 60, 80, 0)]);
    for (sk, sid, expect_cat) in [
        ("Ring", SLOT_RING, true),
        ("Amulet", SLOT_AMULET, true),
        ("Belt", SLOT_BELT, false),
    ] {
        let (pools, _) = pdb.build_mod_pools(sk, 82);
        let meta = ItemMeta {
            slot_id: sid,
            ilvl: 82,
            ..ItemMeta::default()
        };
        legal_actions_with_pools(&open_rare, &meta, &pr, Some(&pools), &mut acts);
        let has_cat_p = acts.iter().any(|a| a.kind == ACT_CATALYSE_P);
        let has_cat_s = acts.iter().any(|a| a.kind == ACT_CATALYSE_S);
        assert_eq!(has_cat_p, expect_cat, "{sk} CATALYSE_P legality mismatch");
        assert_eq!(has_cat_s, expect_cat, "{sk} CATALYSE_S legality mismatch");
    }

    // Quiver uses Preserved Jawbone (NEVER Preserved Rib); on 1P/3S (open_p > 0 && open_s == 0):
    // - ACT_RIB_S (Dextral Necromancy + Preserved Jawbone) IS legal and replaces 1 random unfractured Suffix
    // - ACT_RIB_P ([NO Omen] Preserved Jawbone) IS legal and fills an open Prefix
    let (q_pools, _) = pdb.build_mod_pools("Quiver", 82);
    let q_meta = ItemMeta {
        slot_id: SLOT_QUIVER,
        ilvl: 82,
        ..ItemMeta::default()
    };
    let four_mod_1p3s = CraftState::from_slice(&[
        pack_mod(0, FAM_FLAT_ATK, 1, 60, 20, 0),
        pack_mod(1, FAM_DEAD_S, 4, 20, 0, 0),
        pack_mod(1, FAM_GOOD_RES, 3, 50, 30, 0),
        pack_mod(1, FAM_GOOD_INT, 2, 50, 25, 0),
    ]);
    assert_eq!(four_mod_1p3s.open_ps(SLOT_QUIVER), (2, 0));
    legal_actions_with_pools(&four_mod_1p3s, &q_meta, &pr, Some(&q_pools), &mut acts);
    let rib_s_1p3s = acts
        .iter()
        .find(|a| a.kind == ACT_RIB_S)
        .expect("Dextral Necromancy + Jawbone MUST be legal when S=3/3 full even with open_p > 0");
    let rib_s_lbl = action_label_with_pools(&four_mod_1p3s, rib_s_1p3s, &q_meta, &pr, Some(&q_pools));
    assert!(
        rib_s_lbl.contains("Dextral Necromancy") && rib_s_lbl.contains("Preserved Jawbone"),
        "1P/3S RIB_S must require Dextral Necromancy + Preserved Jawbone, got: {rib_s_lbl}"
    );
    let rib_p = acts
        .iter()
        .find(|a| a.kind == ACT_RIB_P)
        .expect("RIB_P legal when open_p > 0");
    let rib_lbl = action_label_with_pools(&four_mod_1p3s, rib_p, &q_meta, &pr, Some(&q_pools));
    assert!(
        rib_lbl.contains("Preserved Jawbone"),
        "Quiver must use Preserved Jawbone, got: {rib_lbl}"
    );
    assert!(
        !rib_lbl.contains("Preserved Rib"),
        "Quiver must NEVER mention Preserved Rib, got: {rib_lbl}"
    );
    assert_eq!(short_action_name("RIB_P", &rib_lbl).0, "Preserved Jawbone");

    // If all 3 suffixes are fractured on 1P/3S, ACT_RIB_S must be blocked (no replaceable suffix)
    let all_s_frac_1p3s = CraftState::from_slice(&[
        pack_mod(0, FAM_FLAT_ATK, 1, 60, 20, 0),
        pack_mod(1, FAM_DEAD_S, 4, 20, 0, FLG_FRAC),
        pack_mod(1, FAM_GOOD_RES, 3, 50, 30, FLG_FRAC),
        pack_mod(1, FAM_GOOD_INT, 2, 50, 25, FLG_FRAC),
    ]);
    legal_actions_with_pools(&all_s_frac_1p3s, &q_meta, &pr, Some(&q_pools), &mut acts);
    assert!(
        !acts.iter().any(|a| a.kind == ACT_RIB_S),
        "RIB_S must be illegal when all 3 suffixes are fractured"
    );

    // Symmetrically: when 6/6 full (open_p == 0 && open_s == 0), RIB_S replacement IS legal
    let full_6mod = CraftState::from_slice(&[
        pack_mod(0, FAM_FLAT_ATK, 1, 60, 20, 0),
        pack_mod(0, FAM_BOW_PROJ_DMG, 1, 60, 40, 0),
        pack_mod(0, FAM_GOOD_LIFE, 1, 50, 80, 0),
        pack_mod(1, FAM_DEAD_S, 4, 20, 0, 0),
        pack_mod(1, FAM_GOOD_RES, 3, 50, 30, 0),
        pack_mod(1, FAM_GOOD_INT, 2, 50, 25, 0),
    ]);
    legal_actions_with_pools(&full_6mod, &q_meta, &pr, Some(&q_pools), &mut acts);
    assert!(
        acts.iter().any(|a| a.kind == ACT_RIB_S),
        "Full 6-mod Rare must allow RIB_S replacement"
    );
}

#[test]
fn inv_05b_bloodvial_ilvl_and_slot_gates() {
    let pdb = build_redblue_poe2db();
    let pr = SolverPrices::test_fixture();
    let mut acts = Vec::new();
    let rare_with_dead_s = CraftState::from_slice(&[
        pack_mod(0, FAM_GOOD_LIFE, 1, 50, 80, 0),
        pack_mod(1, FAM_DEAD_S, 4, 20, 0, 0),
    ]);

    // Bloodvials ILLEGAL at ilvl < 65 (e.g. Boots/Ring/Wand at ilvl 64), LEGAL at ilvl 65
    for (sk, sid) in [
        ("Boots (INT)", SLOT_BOOTS),
        ("Ring", SLOT_RING),
        ("Wand", SLOT_WAND),
    ] {
        let (pools64, _) = pdb.build_mod_pools(sk, 64);
        let meta64 = ItemMeta {
            slot_id: sid,
            ilvl: 64,
            ..ItemMeta::default()
        };
        legal_actions_with_pools(&rare_with_dead_s, &meta64, &pr, Some(&pools64), &mut acts);
        assert!(
            !acts.iter().any(|a| a.kind == ACT_ELDRA),
            "Bloodvial MUST be illegal at ilvl 64 on {sk}"
        );

        let (pools65, _) = pdb.build_mod_pools(sk, 65);
        let meta65 = ItemMeta {
            slot_id: sid,
            ilvl: 65,
            ..ItemMeta::default()
        };
        legal_actions_with_pools(&rare_with_dead_s, &meta65, &pr, Some(&pools65), &mut acts);
        assert!(
            acts.iter().any(|a| a.kind == ACT_ELDRA),
            "Bloodvial MUST be legal at ilvl 65 on {sk}"
        );
    }

    // Sevira (Belt) ILLEGAL at ilvl 64, LEGAL at ilvl 65+ (mod ilvl is 65; 75 is currency drop level)
    let (belt_pools64, _) = pdb.build_mod_pools("Belt", 64);
    let belt64 = ItemMeta {
        slot_id: SLOT_BELT,
        ilvl: 64,
        ..ItemMeta::default()
    };
    legal_actions_with_pools(
        &rare_with_dead_s,
        &belt64,
        &pr,
        Some(&belt_pools64),
        &mut acts,
    );
    assert!(
        !acts.iter().any(|a| a.kind == ACT_ELDRA),
        "Bloodvial of Sevira MUST be illegal at ilvl 64"
    );
    let (belt_pools65, _) = pdb.build_mod_pools("Belt", 65);
    let belt65 = ItemMeta {
        slot_id: SLOT_BELT,
        ilvl: 65,
        ..ItemMeta::default()
    };
    legal_actions_with_pools(
        &rare_with_dead_s,
        &belt65,
        &pr,
        Some(&belt_pools65),
        &mut acts,
    );
    assert!(
        acts.iter().any(|a| a.kind == ACT_ELDRA),
        "Bloodvial of Sevira MUST be legal at ilvl 65"
    );
    let (belt_pools70, _) = pdb.build_mod_pools("Belt", 70);
    let belt70 = ItemMeta {
        slot_id: SLOT_BELT,
        ilvl: 70,
        ..ItemMeta::default()
    };
    legal_actions_with_pools(
        &rare_with_dead_s,
        &belt70,
        &pr,
        Some(&belt_pools70),
        &mut acts,
    );
    assert!(
        acts.iter().any(|a| a.kind == ACT_ELDRA),
        "Bloodvial of Sevira MUST be legal at ilvl 70"
    );

    // Bloodvials remain ILLEGAL on Sceptre / Quiver even at ilvl 82;
    // Focus & Tower Shield have empty bloodmark: [] in the pre-sync fixture so ACT_ELDRA is safely suppressed (no phantom EV).
    for (sk, sid) in [
        ("Sceptre", SLOT_SCEPTRE),
        ("Focus", SLOT_FOCUS),
        ("Tower Shield", SLOT_SHIELD),
        ("Quiver", SLOT_QUIVER),
    ] {
        let (pools, _) = pdb.build_mod_pools(sk, 82);
        let meta = ItemMeta {
            slot_id: sid,
            ilvl: 82,
            ..ItemMeta::default()
        };
        legal_actions_with_pools(&rare_with_dead_s, &meta, &pr, Some(&pools), &mut acts);
        assert!(
            !acts.iter().any(|a| a.kind == ACT_ELDRA),
            "Bloodvials MUST NOT emit when {sk} has no synced/legal bloodmark pool"
        );
    }
}

#[test]
fn inv_05c_unrevealed_fm_veiled_is_removable_while_unveiled_frac_is_protected() {
    let pdb = build_redblue_poe2db();
    let pr = SolverPrices::test_fixture();
    let mut acts = Vec::new();
    let mut pbuf = Vec::new();
    let mut pbuf2 = Vec::new();
    let mut trans = Vec::new();

    // PoE2 1.0 verified rule: unrevealed Bloodmarks/Forgemarks (FLG_FM_VEILED) are NOT fractured yet,
    // so Annul / Horror / Perfect Essences / 6-mod Desecrate CAN delete/overwrite them.
    // Once unveiled at the Reforging Bench (FLG_FRAC), they ARE strictly immune.
    let (boots_pools, _) = pdb.build_mod_pools("Boots (INT)", 82);
    let boots_meta = ItemMeta {
        slot_id: SLOT_BOOTS,
        base_es: 83,
        ilvl: 82,
        sockets: 2,
        ..ItemMeta::default()
    };
    let fm_veil_s = pack_mod(1, FAM_ELDRA_VEIL, 0, 65, 0, FLG_FM_VEILED);
    let frac_s = pack_mod(1, FAM_ELDRA_S, 1, 65, 0, FLG_FRAC);

    // 1a. Boots with ONLY unrevealed FLG_FM_VEILED suffix -> Horror & Annul CAN target it
    let boots_only_veil = CraftState::from_slice(&[pack_mod(0, FAM_MS, 1, 82, 35, 0), fm_veil_s]);
    legal_actions_with_pools(&boots_only_veil, &boots_meta, &pr, Some(&boots_pools), &mut acts);
    assert!(acts.iter().any(|a| a.kind == ACT_ESSENCE_RARE
        && action_label_with_pools(&boots_only_veil, a, &boots_meta, &pr, Some(&boots_pools))
            .contains("Essence of Horror")));
    let annul = acts.iter().find(|a| a.kind == ACT_ANNUL).copied().expect("Annul legal");
    transitions(&boots_only_veil, &annul, &boots_meta, &boots_pools, &mut pbuf, &mut pbuf2, &mut trans);
    assert_eq!(trans.len(), 2, "Annul must risk deleting unrevealed FLG_FM_VEILED (50/50)");

    // 1b. Boots with ONLY unveiled FLG_FRAC suffix -> Horror MUST be illegal, Annul MUST preserve FLG_FRAC
    let boots_only_frac = CraftState::from_slice(&[pack_mod(0, FAM_MS, 1, 82, 35, 0), frac_s]);
    legal_actions_with_pools(&boots_only_frac, &boots_meta, &pr, Some(&boots_pools), &mut acts);
    assert!(!acts.iter().any(|a| a.kind == ACT_ESSENCE_RARE
        && action_label_with_pools(&boots_only_frac, a, &boots_meta, &pr, Some(&boots_pools))
            .contains("Essence of Horror")));
    let annul_f = acts.iter().find(|a| a.kind == ACT_ANNUL).copied().expect("Annul legal on unfrac prefix");
    transitions(&boots_only_frac, &annul_f, &boots_meta, &boots_pools, &mut pbuf, &mut pbuf2, &mut trans);
    assert_eq!(trans.len(), 1);
    assert!((0..(trans[0].1.len as usize)).any(|i| trans[0].1.mods[i] == frac_s));

    // 1c. Boots with normal suffix + unveiled FLG_FRAC suffix -> Horror ONLY replaces normal suffix
    let boots_mixed_frac = CraftState::from_slice(&[
        pack_mod(0, FAM_MS, 1, 82, 35, 0),
        pack_mod(1, FAM_DEAD_S, 4, 28, 0, 0),
        frac_s,
    ]);
    legal_actions_with_pools(&boots_mixed_frac, &boots_meta, &pr, Some(&boots_pools), &mut acts);
    let hor = acts
        .iter()
        .find(|a| {
            a.kind == ACT_ESSENCE_RARE
                && action_label_with_pools(&boots_mixed_frac, a, &boots_meta, &pr, Some(&boots_pools))
                    .contains("Essence of Horror")
        })
        .copied()
        .expect("Horror legal");
    transitions(&boots_mixed_frac, &hor, &boots_meta, &boots_pools, &mut pbuf, &mut pbuf2, &mut trans);
    assert_eq!(trans.len(), 1);
    assert!((0..(trans[0].1.len as usize)).any(|i| trans[0].1.mods[i] == frac_s));

    // 2. Bow: ONLY suffix is unveiled FLG_FRAC -> suffix Essences/Alloys MUST be illegal
    let (bow_pools, _) = pdb.build_mod_pools("Bow", 82);
    let bow_meta = ItemMeta { slot_id: SLOT_BOW, ilvl: 82, ..ItemMeta::default() };
    let bow_only_frac = CraftState::from_slice(&[pack_mod(0, FAM_PHYS_PCT, 1, 78, 210, 0), frac_s]);
    legal_actions_with_pools(&bow_only_frac, &bow_meta, &pr, Some(&bow_pools), &mut acts);
    assert!(!acts.iter().any(|a| {
        a.kind == ACT_ESSENCE_RARE
            && bow_pools
                .caps
                .essences
                .get(a.target_idx.max(0) as usize)
                .is_some_and(|e| e.side == 1)
    }));

    // 3. Wand: ONLY prefix is unveiled FLG_FRAC -> prefix Essences MUST be illegal
    let (wand_pools, _) = pdb.build_mod_pools("Wand", 82);
    let wand_meta = ItemMeta { slot_id: SLOT_WAND, ilvl: 82, ..ItemMeta::default() };
    let frac_p = pack_mod(0, FAM_SPELL_DMG, 1, 75, 110, FLG_FRAC);
    let wand_only_frac = CraftState::from_slice(&[frac_p, pack_mod(1, FAM_CRIT_CHANCE, 2, 60, 55, 0)]);
    legal_actions_with_pools(&wand_only_frac, &wand_meta, &pr, Some(&wand_pools), &mut acts);
    assert!(!acts.iter().any(|a| {
        a.kind == ACT_ESSENCE_RARE
            && wand_pools
                .caps
                .essences
                .get(a.target_idx.max(0) as usize)
                .is_some_and(|e| e.side == 0)
    }));
}

#[test]
fn inv_05d_fracture_armour_upgrade_fm_t1_guard_and_zero_recombinator_strings() {
    let pr = SolverPrices::test_fixture();
    let mut acts = Vec::new();

    // Fracture LEGAL on 4+ mod Armour (Helmet, Boots, Gloves, Body)
    let four_mod_armour = CraftState::from_slice(&[
        pack_mod(0, FAM_FLAT_ES, 1, 60, 65, 0),
        pack_mod(0, FAM_PCT_ES, 1, 65, 95, 0),
        pack_mod(1, FAM_GOOD_RES_T1, 1, 60, 40, 0),
        pack_mod(1, FAM_DEAD_S, 4, 28, 0, 0),
    ]);
    for sid in [SLOT_HELMET, SLOT_BOOTS, SLOT_GLOVES, SLOT_BODY] {
        let meta = ItemMeta {
            slot_id: sid,
            ilvl: 82,
            ..ItemMeta::default()
        };
        legal_actions(&four_mod_armour, &meta, &pr, &mut acts);
        assert!(
            acts.iter().any(|a| a.kind == ACT_FRACTURE),
            "Fracture MUST be legal on 4-mod Armour slot_id={sid}"
        );
    }

    // UPGRADE_FM NEVER targets already-T1 (tier == 1) skill mods
    let low_wand = ItemMeta {
        slot_id: SLOT_WAND,
        ilvl: 35,
        ..ItemMeta::default()
    };
    let t1_only = CraftState::from_slice(&[pack_mod(0, FAM_SPELL_LVL, 1, 30, 3, 0)]);
    legal_actions(&t1_only, &low_wand, &pr, &mut acts);
    assert!(
        !acts.iter().any(|a| a.kind == ACT_UPGRADE_FM),
        "UPGRADE_FM must NEVER target already-T1 skill mod"
    );

    // When both T1 skill mod and T2 good mod exist, UPGRADE_FM targets ONLY the T2 mod!
    let t1_skill_and_t2_res = CraftState::from_slice(&[
        pack_mod(0, FAM_SPELL_LVL, 1, 30, 3, 0),
        pack_mod(1, FAM_GOOD_RES_T1, 2, 30, 36, 0),
    ]);
    legal_actions(&t1_skill_and_t2_res, &low_wand, &pr, &mut acts);
    let upg = acts
        .iter()
        .find(|a| a.kind == ACT_UPGRADE_FM)
        .expect("UPGRADE_FM legal for T2 mod");
    let target_m = t1_skill_and_t2_res.mods[upg.target_idx as usize];
    assert_eq!(mod_tier(target_m), 2, "UPGRADE_FM must target T2 mod, not T1");
    assert_ne!(mod_fam(target_m), FAM_SPELL_LVL);

    // Zero "Recombinator" strings across ALL 35 action labels + short_action_name + solver report!
    let meta = ItemMeta {
        slot_id: SLOT_BOOTS,
        base_es: 83,
        ilvl: 82,
        sockets: 2,
        ..ItemMeta::default()
    };
    for kind in 0..=ACT_ALCHEMY {
        for perfect in [false, true] {
            let act = Action {
                kind,
                grade_perfect: perfect,
                target_idx: 0,
                cost_d: 0.1,
            };
            let lbl = action_label(&four_mod_armour, &act, &meta, &pr);
            assert!(
                !lbl.to_ascii_lowercase().contains("recombinator"),
                "action_label({kind}) leaked Recombinator: {lbl}"
            );
            let (sn, bg) = short_action_name(&format!("{kind}"), &lbl);
            assert!(!sn.to_ascii_lowercase().contains("recombinator"));
            assert!(!bg.to_ascii_lowercase().contains("recombinator"));
        }
    }
}

// ============================================================================
// INVARIANT 6: Junk < 2c Item at depth = 1, 2, 3
// ============================================================================

#[test]
fn inv_06_dead_6mod_i68_iron_ring_vendor_for_gold_depth_1_2_3() {
    let dead_ring = concat!(
        "Item Class: Rings\n",
        "Rarity: Rare\n",
        "Blight Coil\n",
        "Iron Ring\n",
        "--------\n",
        "Item Level: 68\n",
        "--------\n",
        "{ Prefix Modifier \"Shining\" (Tier: 7) }\n",
        "+12 to Light Radius\n",
        "{ Prefix Modifier \"Sturdy\" (Tier: 8) }\n",
        "+18 to Accuracy Rating\n",
        "{ Prefix Modifier \"Lizard's\" (Tier: 7) }\n",
        "+14 to maximum Life\n",
        "{ Suffix Modifier \"of the Newt\" (Tier: 7) }\n",
        "2.1 Life Regeneration per second\n",
        "{ Suffix Modifier \"of the Brute\" (Tier: 7) }\n",
        "+7 to Strength\n",
        "{ Suffix Modifier \"of the Worthy\" (Tier: 7) }\n",
        "15% reduced Attribute Requirements\n",
    );

    let check_engine = |eng: &mut CraftSolverEngine, tag: &str| {
        for depth in [1u8, 2, 3] {
            let rep = eng
                .solve_item(dead_ring, depth, false)
                .expect("solve dead i68 Iron Ring");
            let top = rep.ranked_lines.first().expect("at least STOP");
            assert_eq!(
                top.kind, "STOP",
                "[{tag} depth={depth}] Dead 6-mod i68 Iron Ring MUST return STOP, got {} (ev={:.3}d, gain={:.3}d)",
                top.action, top.ev_d, top.gain_d
            );
            assert_eq!(
                top.short_name, "Vendor for Gold",
                "[{tag} depth={depth}] expected Vendor for Gold"
            );
            assert!(rep.vendor_for_gold, "[{tag} depth={depth}] vendor_for_gold must be true");
            assert_no_recombinator_in_report(&rep);
        }
    };

    let mut synth_eng = CraftSolverEngine::from_parts(
        Some(build_redblue_gbdt()),
        build_redblue_poe2db(),
        SolverPrices::from_currency_rates(22.5, 250.0),
    );
    check_engine(&mut synth_eng, "synthetic");

    if let Some((gp, dp)) = find_live_artifacts() {
        let mut live_eng = CraftSolverEngine::load(&gp, &dp).expect("load live engine");
        live_eng.set_prices(SolverPrices::test_fixture());
        check_engine(&mut live_eng, "live");
    }
}

// ============================================================================
// INVARIANT 7: 2S Pure-ES Gloves & Boots ACT_CHAOS_LOOP
// ============================================================================

#[test]
fn inv_07a_3x_t1_es_2s_gloves_no_1d_clamp_and_no_chaos_loop() {
    let gloves_txt = concat!(
        "Item Class: Gloves\n",
        "Rarity: Rare\n",
        "Spirit Touch\n",
        "Vaal Gloves\n",
        "--------\n",
        "Quality: +20% (augmented)\n",
        "Energy Shield: 355 (augmented)\n",
        "Sockets: S S\n",
        "Item Level: 82\n",
        "--------\n",
        "{ Prefix Modifier \"Blazing\" (Tier: 1) }\n",
        "+58(48-60) to maximum Energy Shield\n",
        "{ Prefix Modifier \"Unassailable\" (Tier: 1) }\n",
        "98(92-100)% increased Energy Shield\n",
        "{ Prefix Modifier \"Seraphim's\" (Tier: 1) }\n",
        "40(35-42)% increased Energy Shield\n",
        "+50(40-55) to Stun Threshold\n",
        "{ Suffix Modifier \"of Magma\" (Tier: 1) }\n",
        "+38(36-40)% to Fire Resistance\n",
    );

    let check_engine = |eng: &mut CraftSolverEngine, tag: &str| {
        let rep = eng
            .solve_item(gloves_txt, 2, false)
            .expect("solve 3x T1 ES 2S Gloves");
        assert_eq!(rep.slot_key, "Gloves (INT)", "[{tag}]");
        assert!(
            rep.current_value_d > 1.5,
            "[{tag}] 3x T1 ES 2S Gloves MUST NOT clamp to 1.0d (got {:.2}d)",
            rep.current_value_d
        );
        assert!(
            !rep.ranked_lines.iter().any(|m| m.kind == "CHAOS_LOOP"),
            "[{tag}] Gloves MUST NEVER emit ACT_CHAOS_LOOP!"
        );
    };

    let mut synth_eng = CraftSolverEngine::from_parts(
        Some(build_redblue_gbdt()),
        build_redblue_poe2db(),
        SolverPrices::test_fixture(),
    );
    check_engine(&mut synth_eng, "synthetic");

    if let Some((gp, dp)) = find_live_artifacts() {
        let mut live_eng = CraftSolverEngine::load(&gp, &dp).expect("load live engine");
        live_eng.set_prices(SolverPrices::test_fixture());
        check_engine(&mut live_eng, "live");
    }
}

#[test]
fn inv_07b_boots_chaos_loop_eliminated_and_chaos_1c_honest() {
    let pr = SolverPrices::test_fixture();
    let one_mod = CraftState::from_slice(&[pack_mod(0, FAM_DEAD_P, 4, 40, 0, 0)]);
    let mut acts = Vec::new();

    for ilvl in [75u8, 80, 81, 82, 84] {
        let meta = ItemMeta {
            slot_id: SLOT_BOOTS,
            base_es: 83,
            ilvl,
            sockets: 2,
            quality: 20,
            ..ItemMeta::default()
        };
        legal_actions(&one_mod, &meta, &pr, &mut acts);
        assert!(
            !acts.iter().any(|a| a.kind == ACT_CHAOS_LOOP),
            "Phantom ACT_CHAOS_LOOP must NEVER be emitted on Boots at ilvl={ilvl}"
        );
        assert!(
            acts.iter().any(|a| a.kind == ACT_CHAOS_1C),
            "Honest ACT_CHAOS_1C must be legal on 1-mod Rare Boots at ilvl={ilvl}"
        );
    }

    // 1S Boots at ilvl 82 must also NEVER emit ACT_CHAOS_LOOP
    let meta_1s = ItemMeta {
        slot_id: SLOT_BOOTS,
        base_es: 83,
        ilvl: 82,
        sockets: 1,
        quality: 20,
        ..ItemMeta::default()
    };
    legal_actions(&one_mod, &meta_1s, &pr, &mut acts);
    assert!(!acts.iter().any(|a| a.kind == ACT_CHAOS_LOOP));
}

// ============================================================================
// INVARIANT 8: Parser & 28-Feature Parity Invariants
// ============================================================================

#[test]
fn inv_08a_compound_tags_rune_es_subtraction_bonded_requires_and_fm_veils() {
    let pdb = build_redblue_poe2db();

    // 1. Compound `{ Fractured Desecrated Suffix ... }` preserves BOTH fractured=true AND desecrated=true
    // 2. Socketed `18% increased Armour, Evasion and Energy Shield (rune)` on Twilight Tiara keeps base_es == 84
    let twilight_txt = concat!(
        "Item Class: Helmets\n",
        "Rarity: Rare\n",
        "Mind Crown\n",
        "Twilight Tiara\n",
        "--------\n",
        "Energy Shield: 99 (augmented)\n",
        "Sockets: S\n",
        "Item Level: 82\n",
        "--------\n",
        "18% increased Armour, Evasion and Energy Shield (rune)\n",
        "--------\n",
        "{ Fractured Desecrated Suffix Modifier \"of Amanamu\" (Tier: 1) }\n",
        "+15(13-17)% to Fire and Chaos Resistances\n",
        "{ Desecrated Fractured Prefix Modifier \"Unassailable\" (Tier: 1) }\n",
        "92% increased Energy Shield\n",
    );
    let parsed = parse_poe2_item(twilight_txt, &pdb).expect("parse Twilight Tiara");
    assert_eq!(parsed.mods.len(), 2);
    assert!(parsed.mods[0].fractured && parsed.mods[0].desecrated);
    assert!(parsed.mods[1].fractured && parsed.mods[1].desecrated);
    assert_eq!(parsed.rune_es_inc, 18);
    let (st, meta) = state_from_parsed(&parsed);
    assert_eq!(
        meta.base_es, 84,
        "Twilight Tiara with 18% rune MUST keep base_es == 84 (never inflated to 99!)"
    );
    assert_ne!(st.flags_union() & FLG_FRAC, 0);
    assert_ne!(st.flags_union() & FLG_DESEC, 0);

    // Also verify rune subtraction math on an unknown base NOT in base_es_for!
    let custom_base_txt = concat!(
        "Item Class: Helmets\n",
        "Rarity: Rare\n",
        "Mystery Hood\n",
        "Unknown Custom Hood\n",
        "--------\n",
        "Energy Shield: 118 (augmented)\n",
        "Sockets: S\n",
        "Item Level: 82\n",
        "--------\n",
        "18% increased Armour, Evasion and Energy Shield (rune)\n",
    );
    let p_unk = parse_poe2_item(custom_base_txt, &pdb).expect("parse unknown base with rune");
    let (_, m_unk) = state_from_parsed(&p_unk);
    assert_eq!(
        m_unk.base_es, 100,
        "118 ES with 18% rune must back-compute to 100 base ES, not 118"
    );

    // 3. `Bonded:` and `Requires:` lines in plain Ctrl+C NEVER become explicit prefixes
    let plain_txt = concat!(
        "Item Class: Helmets\n",
        "Rarity: Rare\n",
        "Soul Crown\n",
        "Skycrown Tiara\n",
        "--------\n",
        "Energy Shield: 90\n",
        "Item Level: 82\n",
        "--------\n",
        "Requires: Level 72, 145 Int\n",
        "--------\n",
        "Bonded: +14 to Intelligence\n",
        "--------\n",
        "+38% to Fire Resistance\n",
    );
    let p_plain = parse_poe2_item(plain_txt, &pdb).expect("parse plain Ctrl+C");
    assert_eq!(
        p_plain.mods.len(),
        1,
        "Bonded:/Requires: must NOT become explicit mods: {:?}",
        p_plain.mods
    );
    assert_eq!(p_plain.mods[0].side, "suffix");

    // 4. `Bloodmarked by Sevira` & `Undying Hide` set FLG_FM_VEILED
    let veiled_belt = concat!(
        "Item Class: Belts\n",
        "Rarity: Rare\n",
        "Gloom Cord\n",
        "Heavy Belt\n",
        "--------\n",
        "Item Level: 82\n",
        "--------\n",
        "{ Prefix Modifier \"Undying Hide\" (Tier: 0) }\n",
        "Undying Hide Forgemark\n",
        "{ Suffix Modifier \"Bloodmarked\" (Tier: 0) }\n",
        "Bloodmarked by Sevira\n",
    );
    let p_veil = parse_poe2_item(veiled_belt, &pdb).expect("parse fm-veiled belt");
    assert_eq!(p_veil.mods.len(), 2);
    let mut extra = std::collections::HashMap::new();
    let tok_hide = parsed_mod_to_token(&p_veil.mods[0], &p_veil.slot_key, &mut extra);
    let tok_sevira = parsed_mod_to_token(&p_veil.mods[1], &p_veil.slot_key, &mut extra);
    assert!(tok_hide.is_fm_veiled(), "Undying Hide MUST set FLG_FM_VEILED");
    assert_eq!(tok_hide.fam, FAM_HIDE50_VEIL);
    assert!(
        tok_sevira.is_fm_veiled(),
        "Bloodmarked by Sevira MUST set FLG_FM_VEILED"
    );
    assert_eq!(tok_sevira.fam, FAM_SEVIRA_VEIL);
}

#[test]
fn inv_08b_corrupted_q0_0s_shield_jewel_bow_sum_dual_res_and_minion_enemy_ignore() {
    let pdb = Poe2Db::empty();

    // 1. Corrupted 0-socket 0%-quality item keeps sockets == 0 && quality == 0
    let corr_txt = concat!(
        "Item Class: Foci\n",
        "Rarity: Rare\n",
        "Void Ward\n",
        "Tasalian Focus\n",
        "--------\n",
        "Energy Shield: 120\n",
        "Item Level: 82\n",
        "--------\n",
        "Corrupted\n",
    );
    let (_, m_corr) = state_from_parsed(&parse_poe2_item(corr_txt, &pdb).unwrap());
    assert!(m_corr.corrupted);
    assert_eq!(m_corr.sockets, 0, "Corrupted 0-socket must remain 0");
    assert_eq!(m_corr.quality, 0, "Corrupted Q0 must remain 0");

    // 2. Shield (PDR -> x[19], Armour->Ele -> x[18], Block -> x[21])
    let shield_txt = concat!(
        "Item Class: Shields\n",
        "Rarity: Rare\n",
        "Bastion Wall\n",
        "Tower Shield\n",
        "--------\n",
        "Armour: 420\n",
        "Item Level: 82\n",
        "--------\n",
        "{ Suffix Modifier \"of Titan\" (Tier: 1) }\n",
        "8% additional Physical Damage Reduction\n",
        "{ Suffix Modifier \"of Elements\" (Tier: 1) }\n",
        "32% of Armour also applies to Elemental Damage\n",
        "{ Prefix Modifier \"Sturdy\" (Tier: 1) }\n",
        "24% increased Block chance\n",
    );
    let (st_sh, m_sh) = state_from_parsed(&parse_poe2_item(shield_txt, &pdb).unwrap());
    let x_sh = build_feature_vec(&st_sh, &m_sh);
    assert_eq!(x_sh[19] as i32, 8, "Shield PDR -> phys_pct (x[19])");
    assert_eq!(x_sh[18] as i32, 32, "Shield Armour->Ele -> spell_dmg (x[18])");
    assert_eq!(x_sh[21] as i32, 24, "Shield Block -> bow_proj_dmg (x[21])");

    // 3. Jewel affixes (4-mod rare Sapphire Jewel testing Jewel-native feature mappings)
    let jewel_txt = concat!(
        "Item Class: Jewels\n",
        "Rarity: Rare\n",
        "Astral Eye\n",
        "Sapphire Jewel\n",
        "--------\n",
        "Item Level: 82\n",
        "--------\n",
        "{ Prefix Modifier \"Mighty\" (Tier: 1) }\n",
        "12% increased Area of Effect\n",
        "{ Prefix Modifier \"Shocking\" (Tier: 1) }\n",
        "18% increased Magnitude of Shock you inflict\n",
        "{ Suffix Modifier \"of Recovering\" (Tier: 1) }\n",
        "Recover 2% of Life on Kill\n",
        "{ Suffix Modifier \"of Curses\" (Tier: 1) }\n",
        "14% increased Curse Magnitude\n",
    );
    let (st_jw, m_jw) = state_from_parsed(&parse_poe2_item(jewel_txt, &pdb).unwrap());
    assert_eq!(m_jw.slot_id, SLOT_JEWEL);
    let x_jw = build_feature_vec(&st_jw, &m_jw);
    assert_eq!(x_jw[18] as i32, 12, "Jewel AoE -> spell_dmg (x[18])");
    assert_eq!(x_jw[5] as i32, 18, "Jewel Shock Mag -> spirit (x[5])");
    assert_eq!(x_jw[13] as i32, 2, "Jewel Recover on Kill -> charm_slots (x[13])");
    assert_eq!(x_jw[10] as i32, 14, "Jewel Curse Mag -> chaos_res (x[10])");

    // Second Jewel test: +Maximum Rage, +Max Fire Res, Faster ES Recharge (Prefix), Block (Prefix), Totem Damage (Prefix), Prefix Effect
    let jewel2_txt = concat!(
        "Item Class: Jewels\n",
        "Rarity: Rare\n",
        "Crimson Eye\n",
        "Ruby Jewel\n",
        "--------\n",
        "Item Level: 82\n",
        "--------\n",
        "{ Prefix Modifier \"Furious\" (Tier: 1) }\n",
        "+2 to Maximum Rage\n",
        "{ Prefix Modifier \"Recharging\" (Tier: 1) }\n",
        "15% faster start of Energy Shield Recharge\n",
        "{ Suffix Modifier \"of Warding\" (Tier: 1) }\n",
        "+2% to Maximum Fire Resistance\n",
        "{ Suffix Modifier \"of Precision\" (Tier: 1) }\n",
        "8% increased Effect of Prefixes\n",
    );
    let (st_jw2, m_jw2) = state_from_parsed(&parse_poe2_item(jewel2_txt, &pdb).unwrap());
    let x_jw2 = build_feature_vec(&st_jw2, &m_jw2);
    assert_eq!(x_jw2[17] as i32, 2, "Jewel Max Rage -> melee_lvl (x[17])");
    assert_eq!(x_jw2[1] as i32, 15, "Jewel Faster ES Recharge -> ev_q20 (x[1])");
    assert_eq!(x_jw2[9] as i32, 30, "Jewel +2 Max Fire Res -> ele_res (2*15=30)");
    assert_eq!(x_jw2[27] as i32, 1, "Jewel Effect of Prefixes -> Desec_CB (x[27]=1)");

    let jewel3_txt = concat!(
        "Item Class: Jewels\n",
        "Rarity: Rare\n",
        "Verdant Eye\n",
        "Emerald Jewel\n",
        "--------\n",
        "Item Level: 82\n",
        "--------\n",
        "{ Prefix Modifier \"Swift\" (Tier: 1) }\n",
        "8% increased Projectile Speed\n",
        "{ Prefix Modifier \"Guarding\" (Tier: 1) }\n",
        "6% increased Block chance\n",
    );
    let (st_jw3, m_jw3) = state_from_parsed(&parse_poe2_item(jewel3_txt, &pdb).unwrap());
    let x_jw3 = build_feature_vec(&st_jw3, &m_jw3);
    assert_eq!(x_jw3[16] as i32, 8, "Jewel Proj Speed -> proj_lvl (x[16])");
    assert_eq!(x_jw3[0] as i32, 6, "Jewel Block chance -> es_q20 (x[0])");

    // 4. Bow `+Attack Skills -> proj_lvl` AND summed (`+=`) skill levels
    let bow_sum_txt = concat!(
        "Item Class: Bows\n",
        "Rarity: Rare\n",
        "Storm Volley\n",
        "Gemini Bow\n",
        "--------\n",
        "Item Level: 82\n",
        "--------\n",
        "{ Suffix Modifier \"of Battle\" (Tier: 1) }\n",
        "+2 to Level of all Attack Skills\n",
        "{ Prefix Modifier \"of Mastery\" (Tier: 1) }\n",
        "+4 to Level of all Projectile Skills\n",
    );
    let (st_bow, m_bow) = state_from_parsed(&parse_poe2_item(bow_sum_txt, &pdb).unwrap());
    let x_bow = build_feature_vec(&st_bow, &m_bow);
    assert_eq!(
        x_bow[16] as i32, 6,
        "Bow +2 Attack + +4 Projectile MUST sum (+=) to 6 in proj_lvl (x[16])"
    );
    assert_eq!(x_bow[17] as i32, 0, "Bow +Attack must NOT go to melee_lvl");

    // 5. Dual "Fire and Chaos Resistances" adds to BOTH ele_res (x[9]) and chaos_res (x[10])
    // 6. "Minions have ... Resistance" and "Enemies in your Storms have ... Resistance" MUST be ignored!
    let res_edge_txt = concat!(
        "Item Class: Rings\n",
        "Rarity: Rare\n",
        "Dual Loop\n",
        "Sapphire Ring\n",
        "--------\n",
        "Item Level: 82\n",
        "--------\n",
        "{ Desecrated Suffix Modifier \"of Amanamu\" (Tier: 1) }\n",
        "+16(13-17)% to Fire and Chaos Resistances\n",
        "{ Suffix Modifier \"of Minions\" (Tier: 2) }\n",
        "Minions have +32% to Cold Resistance\n",
        "{ Suffix Modifier \"of Storms\" (Tier: 2) }\n",
        "Enemies in your Storms have -12% to Lightning Resistance\n",
    );
    let (st_res, m_res) = state_from_parsed(&parse_poe2_item(res_edge_txt, &pdb).unwrap());
    let x_res = build_feature_vec(&st_res, &m_res);
    assert_eq!(
        x_res[9] as i32, 16,
        "Dual Fire+Chaos Res must add 16 to ele_res and ignore Minion/Enemy res"
    );
    assert_eq!(
        x_res[10] as i32, 16,
        "Dual Fire+Chaos Res must add 16 to chaos_res"
    );
}

// ============================================================================
// INVARIANT 9: Live SolverPrices::from_lookup
// ============================================================================

#[test]
fn inv_09_solver_prices_from_lookup_updates_and_counts() {
    let prices = SolverPrices::from_iter(
        28.5,
        310.0,
        [
            ("Omen of Whittling", 111.0),
            ("Omen of Light", 299.0),
            ("Essence of Horror", 9.25),
            ("Bloodvial of Eldra", 7.75),
            ("Incurable Hide", 12.5),
            ("Undying Hide", 95.0),
            ("Fracturing Orb", 140.0),
            ("Greater Orb of Augmentation", 0.11),
            ("Perfect Orb of Augmentation", 6.25),
            ("Greater Orb of Transmutation", 0.09),
            ("Perfect Orb of Transmutation", 2.40),
            ("Sanguar Thread", 0.35),
            ("Sanguar Oil", 2.85),
            ("Sanguar Resin", 0.95),
            ("Flesh Catalyst", 0.40),
            // Adversarial non-finite / non-positive values must be rejected (graceful skip)!
            ("Orb of Annulment", 0.0),
            ("Preserved Rib", -3.0),
            ("Greater Chaos Orb", f64::NAN),
            ("Perfect Chaos Orb", f64::INFINITY),
        ],
    );

    assert_eq!(prices.cpd, 28.5);
    assert_eq!(prices.ex_per_div, 310.0);
    assert_eq!(prices.price_chaos("Omen of Whittling"), Some(111.0));
    assert_eq!(prices.price_chaos("Omen of Light"), Some(299.0));
    assert_eq!(prices.price_chaos("Essence of Horror"), Some(9.25));
    assert_eq!(prices.price_chaos("Bloodvial of Eldra"), Some(7.75));
    assert_eq!(prices.price_chaos("Incurable Hide"), Some(12.5));
    assert_eq!(prices.price_chaos("Undying Hide"), Some(95.0));
    assert_eq!(prices.price_chaos("Fracturing Orb"), Some(140.0));
    assert_eq!(prices.price_chaos("Greater Orb of Augmentation"), Some(0.11));
    assert_eq!(prices.price_chaos("Perfect Orb of Augmentation"), Some(6.25));
    assert_eq!(prices.price_chaos("Greater Orb of Transmutation"), Some(0.09));
    assert_eq!(prices.price_chaos("Perfect Orb of Transmutation"), Some(2.40));
    assert_eq!(prices.price_chaos("Sanguar Thread"), Some(0.35));
    assert_eq!(prices.price_chaos("Sanguar Oil"), Some(2.85));
    assert_eq!(prices.price_chaos("Sanguar Resin"), Some(0.95));
    assert_eq!(prices.price_chaos("Flesh Catalyst"), Some(0.40));

    // Invalid lookups must return None (zero stale hardcoded fallback)
    assert_eq!(prices.price_chaos("Orb of Annulment"), None);
    assert_eq!(prices.price_chaos("Preserved Rib"), None);
    assert_eq!(prices.price_chaos("Greater Chaos Orb"), None);
    assert_eq!(prices.price_chaos("Perfect Chaos Orb"), None);
    assert_eq!(prices.live_count(), 15);

    // Empty price map -> 0 live entries
    let empty_pr = SolverPrices::empty(22.5, 250.0);
    assert_eq!(empty_pr.live_count(), 0);
    assert_eq!(empty_pr.price_chaos("Omen of Whittling"), None);
}

// ============================================================================
// INVARIANT 10: Real Clipboard Replay (Tricky PoE2 1.0 Items)
// ============================================================================

#[test]
fn inv_10_real_clipboard_replay_tricky_items() {
    let white_skycrown = concat!(
        "Item Class: Helmets\n",
        "Rarity: Normal\n",
        "Exceptional Skycrown Tiara\n",
        "--------\n",
        "Quality: +26% (augmented)\n",
        "Energy Shield: 113 (augmented)\n",
        "Sockets: S S\n",
        "Item Level: 82\n",
    );

    let skilled_skycrown = concat!(
        "Item Class: Helmets\n",
        "Rarity: Magic\n",
        "Skycrown Tiara of the Skilled\n",
        "--------\n",
        "Quality: +20% (augmented)\n",
        "Energy Shield: 108 (augmented)\n",
        "Sockets: S S\n",
        "Item Level: 82\n",
        "--------\n",
        "{ Suffix Modifier \"of the Skilled\" (Tier: 1) }\n",
        "30% reduced Attribute Requirements\n",
    );

    let hoarder_skycrown = concat!(
        "Item Class: Helmets\n",
        "Rarity: Magic\n",
        "Hoarder's Skycrown Tiara of Expulsion\n",
        "--------\n",
        "Quality: +20% (augmented)\n",
        "Energy Shield: 108 (augmented)\n",
        "Sockets: S S\n",
        "Item Level: 82\n",
        "--------\n",
        "{ Prefix Modifier \"Hoarder's\" (Tier: 2) }\n",
        "18(16-19)% increased Rarity of Items found\n",
        "{ Suffix Modifier \"of Expulsion\" (Tier: 2) }\n",
        "+18(16-19)% to Chaos Resistance\n",
    );

    let twilight_maelstrom = concat!(
        "Item Class: Helmets\n",
        "Rarity: Magic\n",
        "Twilight Tiara of the Maelstrom\n",
        "--------\n",
        "Energy Shield: 99 (augmented)\n",
        "Sockets: S\n",
        "Item Level: 82\n",
        "--------\n",
        "18% increased Armour, Evasion and Energy Shield (rune)\n",
        "--------\n",
        "{ Suffix Modifier \"of the Maelstrom\" (Tier: 2) }\n",
        "+34(31-35)% to Lightning Resistance\n",
    );

    let eagle_road_boots = concat!(
        "Item Class: Boots\n",
        "Rarity: Rare\n",
        "Eagle Road\n",
        "Sekhema Sandals\n",
        "--------\n",
        "Energy Shield: 83\n",
        "Item Level: 81\n",
        "--------\n",
        "{ Prefix Modifier \"Aqua\" (Tier: 4) — Mana }\n",
        "+87(80-95) to maximum Mana\n",
        "{ Prefix Modifier \"Athlete's\" (Tier: 1) — Life }\n",
        "+142(140-159) to maximum Life\n",
        "{ Prefix Modifier \"Cheetah's\" (Tier: 2) — Speed }\n",
        "30% increased Movement Speed\n",
        "{ Suffix Modifier \"of the Polar Bear\" (Tier: 3) — Cold, Resistance }\n",
        "+34(31-35)% to Cold Resistance\n",
        "{ Suffix Modifier \"of the Newt\" (Tier: 6) — Life }\n",
        "5.2 Life Regeneration per second\n",
        "{ Suffix Modifier \"of Magma\" (Tier: 2) — Fire, Resistance }\n",
        "+38(36-40)% to Fire Resistance\n",
    );

    let corruption_song_wand = concat!(
        "Item Class: Wands\n",
        "Rarity: Rare\n",
        "Corruption Song\n",
        "Attuned Wand\n",
        "--------\n",
        "Item Level: 82\n",
        "--------\n",
        "{ Prefix Modifier \"Stormbound\" (Tier: 1) }\n",
        "Gain 29(28-30)% of Damage as Extra Lightning Damage\n",
        "{ Prefix Modifier \"Cataclysmic\" (Tier: 2) }\n",
        "+3 to Level of all Chaos Spell Skills\n",
        "{ Prefix Modifier \"Blue\" (Tier: 1) }\n",
        "+155(150-164) to maximum Mana\n",
        "{ Suffix Modifier \"of Ruin\" (Tier: 2) }\n",
        "58(54-59)% increased Critical Hit Chance for Spells\n",
    );

    let replay_all = |eng: &mut CraftSolverEngine, tag: &str| {
        // 1. Exceptional Skycrown Tiara (White)
        let r1 = eng.solve_item(white_skycrown, 2, false).expect("white skycrown");
        assert_eq!(r1.base_type, "Skycrown Tiara", "[{tag}]");
        assert!(
            r1.ranked_lines
                .iter()
                .all(|m| matches!(m.kind.as_str(), "STOP" | "TRANSMUTE" | "ALCHEMY")),
            "[{tag}] white skycrown illegal actions: {:?}",
            r1.ranked_lines.iter().map(|m| &m.kind).collect::<Vec<_>>()
        );
        assert_no_recombinator_in_report(&r1);

        // 2. Skycrown Tiara of the Skilled (Magic 0P+1S)
        let r2 = eng.solve_item(skilled_skycrown, 2, false).expect("skilled skycrown");
        assert_eq!(r2.base_type, "Skycrown Tiara", "[{tag}]");
        assert!(
            r2.ranked_lines.iter().all(|m| matches!(
                m.kind.as_str(),
                "STOP" | "AUGMENT" | "REGAL" | "G_ESSENCE" | "ALCHEMY" | "ANNUL"
            )),
            "[{tag}] skilled skycrown illegal actions"
        );
        let aug2 = r2
            .ranked_lines
            .iter()
            .find(|m| m.kind == "AUGMENT" && m.action.contains("Greater"))
            .unwrap();
        assert_eq!(aug2.target_slot_id, "P0", "[{tag}]");
        assert_no_recombinator_in_report(&r2);

        // 3. Hoarder's Skycrown Tiara of Expulsion (Magic 1P+1S Double-Rarity setup)
        let r3 = eng.solve_item(hoarder_skycrown, 2, false).expect("hoarder skycrown");
        assert_eq!(r3.base_type, "Skycrown Tiara", "[{tag}]");
        assert_eq!(r3.visual_slots.prefixes.iter().filter(|s| !s.empty).count(), 1);
        assert_eq!(r3.visual_slots.suffixes.iter().filter(|s| !s.empty).count(), 1);
        assert!(
            r3.ranked_lines.iter().all(|m| matches!(
                m.kind.as_str(),
                "STOP" | "REGAL" | "G_ESSENCE" | "ALCHEMY" | "ANNUL_P" | "ANNUL_S"
            )),
            "[{tag}] 2-mod Magic must ONLY allow STOP/REGAL/G_ESSENCE/ALCHEMY/ANNUL, got {:?}",
            r3.ranked_lines.iter().map(|m| &m.kind).collect::<Vec<_>>()
        );
        assert_no_recombinator_in_report(&r3);

        // 4. Twilight Tiara of the Maelstrom (Magic + 18% rune -> base_es == 84, not 99!)
        let parsed4 = eng.parse_item(twilight_maelstrom).expect("parse twilight");
        assert_eq!(parsed4.base_type, "Twilight Tiara", "[{tag}]");
        assert_eq!(parsed4.rune_es_inc, 18, "[{tag}]");
        let (_, meta4) = state_from_parsed(&parsed4);
        assert_eq!(meta4.base_es, 84, "[{tag}] Twilight Tiara base ES must stay 84");
        let r4 = eng.solve_item(twilight_maelstrom, 2, false).expect("solve twilight");
        assert!(
            r4.ranked_lines.iter().all(|m| matches!(
                m.kind.as_str(),
                "STOP" | "AUGMENT" | "REGAL" | "G_ESSENCE" | "ALCHEMY" | "ANNUL"
            )),
            "[{tag}] twilight magic illegal actions"
        );
        assert_no_recombinator_in_report(&r4);

        // 5. Eagle Road Boots (i81 Rare -> NO CHAOS_LOOP, ELDRA targets S1 Life Regen, HIDE_35 targets P0 Mana)
        let r5 = eng.solve_item(eagle_road_boots, 2, false).expect("eagle road");
        assert_eq!(r5.ilvl, 81, "[{tag}]");
        assert!(
            !r5.ranked_lines.iter().any(|m| m.kind == "CHAOS_LOOP"),
            "[{tag}] i81 Eagle Road must NEVER emit CHAOS_LOOP"
        );
        let eldra5 = r5
            .ranked_lines
            .iter()
            .find(|m| m.kind == "ELDRA")
            .expect("ELDRA present on Eagle Road");
        assert_eq!(eldra5.target_slot_id, "S1", "[{tag}]");
        let hide5 = r5
            .ranked_lines
            .iter()
            .find(|m| m.kind == "HIDE_35")
            .expect("HIDE_35 present on Eagle Road");
        assert_eq!(hide5.target_slot_id, "P0", "[{tag}]");
        assert_no_recombinator_in_report(&r5);

        // 6. Corruption Song Wand (Chaos-only anti-synergy -> sane valuation, valid Wand actions, no Horror/PE_Battle)
        let r6 = eng.solve_item(corruption_song_wand, 2, false).expect("corruption song");
        assert_eq!(r6.slot_key, "Wand", "[{tag}]");
        assert!(
            !r6.ranked_lines
                .iter()
                .any(|m| matches!(m.kind.as_str(), "HORROR" | "PE_BATTLE" | "SOV_ALLOY" | "CHAOS_LOOP")),
            "[{tag}] Wand emitted illegal martial/armour action"
        );
        assert!(r6.current_value_d.is_finite() && r6.current_value_d >= 0.0);
        if tag == "live" {
            let strong_wand = concat!(
                "Item Class: Wands\nRarity: Rare\nTempest Spire\nAttuned Wand\n--------\n",
                "Item Level: 82\n--------\n",
                "{ Prefix Modifier \"Tempest's\" (Tier: 1) }\n+5 to Level of all Lightning Spell Skills\n",
                "{ Prefix Modifier \"Runic\" (Tier: 1) }\n105(100-109)% increased Spell Damage\n",
                "{ Prefix Modifier \"Stormbound\" (Tier: 1) }\nGain 29(28-30)% of Damage as Extra Lightning Damage\n",
                "{ Suffix Modifier \"of Finesse\" (Tier: 1) }\n28(26-29)% increased Cast Speed\n",
                "{ Suffix Modifier \"of Ruin\" (Tier: 1) }\n95(90-99)% increased Critical Hit Chance for Spells\n",
            );
            let r6_strong = eng.solve_item(strong_wand, 1, false).expect("strong wand");
            assert!(
                r6.current_value_d < 8.0 && r6_strong.current_value_d > r6.current_value_d,
                "[live] Corruption Song anti-synergy wand should be < 8.0d and below synergistic +5 wand ({:.2}d), got {:.2}d",
                r6_strong.current_value_d,
                r6.current_value_d
            );
        }
        assert_no_recombinator_in_report(&r6);
    };

    let mut synth_eng = CraftSolverEngine::from_parts(
        Some(build_redblue_gbdt()),
        build_redblue_poe2db(),
        SolverPrices::test_fixture(),
    );
    replay_all(&mut synth_eng, "synthetic");

    if let Some((gp, dp)) = find_live_artifacts() {
        let mut live_eng = CraftSolverEngine::load(&gp, &dp).expect("load live engine");
        live_eng.set_prices(SolverPrices::test_fixture());
        replay_all(&mut live_eng, "live");
    }
}

// ============================================================================
// INVARIANT 11: Red-Team Audit Regression Suite (P0-1..P0-4, P1-1..P1-3, P2-4..P2-5)
// ============================================================================

#[test]
fn inv_11a_p0_1_plain_ctrl_c_2mod_magic_side_resolution() {
    let plain_ring = concat!(
        "Item Class: Rings\n",
        "Rarity: Magic\n",
        "Hoarder's Breach Ring of the Phoenix\n",
        "--------\n",
        "Item Level: 82\n",
        "--------\n",
        "24% increased Rarity of Items found\n",
        "+43% to Fire Resistance\n",
    );
    let adv_ring = concat!(
        "Item Class: Rings\n",
        "Rarity: Magic\n",
        "Hoarder's Breach Ring of the Phoenix\n",
        "--------\n",
        "Item Level: 82\n",
        "--------\n",
        "{ Prefix Modifier \"Hoarder's\" (Tier: 1) }\n",
        "24% increased Rarity of Items found\n",
        "{ Suffix Modifier \"of the Phoenix\" (Tier: 1) }\n",
        "+43% to Fire Resistance\n",
    );
    // Also test reversed line order and a 2-mod Magic where both infer prefix.
    let plain_ring_rev = concat!(
        "Item Class: Rings\n",
        "Rarity: Magic\n",
        "Hoarder's Breach Ring of the Phoenix\n",
        "--------\n",
        "Item Level: 82\n",
        "--------\n",
        "+43% to Fire Resistance\n",
        "24% increased Rarity of Items found\n",
    );
    let both_prefix_magic = concat!(
        "Item Class: Rings\n",
        "Rarity: Magic\n",
        "Virile Breach Ring of the Cloud\n",
        "--------\n",
        "Item Level: 82\n",
        "--------\n",
        "+75 to maximum Life\n",
        "+82 to maximum Mana\n",
    );

    let pdb = build_redblue_poe2db();
    let p_plain = parse_poe2_item(plain_ring, &pdb).expect("parse plain ring");
    let p_adv = parse_poe2_item(adv_ring, &pdb).expect("parse adv ring");
    assert_eq!(p_plain.prefixes().len(), 1, "Plain 2-mod Magic MUST have 1 Prefix");
    assert_eq!(p_plain.suffixes().len(), 1, "Plain 2-mod Magic MUST have 1 Suffix");
    assert!(p_plain.prefixes()[0].text.contains("Rarity"));
    assert!(p_plain.suffixes()[0].text.contains("Fire Resistance"));
    assert_eq!(p_adv.prefixes().len(), 1);
    assert_eq!(p_adv.suffixes().len(), 1);

    let p_rev = parse_poe2_item(plain_ring_rev, &pdb).expect("parse reversed plain ring");
    assert_eq!(p_rev.prefixes().len(), 1);
    assert_eq!(p_rev.suffixes().len(), 1);
    assert!(p_rev.prefixes()[0].text.contains("Rarity"));

    let p_both_p = parse_poe2_item(both_prefix_magic, &pdb).expect("parse both-prefix magic");
    assert_eq!(p_both_p.prefixes().len(), 1);
    assert_eq!(p_both_p.suffixes().len(), 1);

    let mut eng = CraftSolverEngine::from_parts(
        Some(build_redblue_gbdt()),
        pdb,
        SolverPrices::test_fixture(),
    );
    let rep_plain = eng.solve_item(plain_ring, 2, false).expect("solve plain ring");
    let rep_adv = eng.solve_item(adv_ring, 2, false).expect("solve adv ring");
    assert_eq!(rep_plain.slots, "P=1/3 (open=2) | S=1/3 (open=2)");
    assert_eq!(rep_plain.slots, rep_adv.slots);
    assert!(
        !rep_plain.ranked_lines.iter().any(|m| m.kind == "AUGMENT"),
        "Full 2-mod Magic ring MUST NEVER recommend illegal AUGMENT!"
    );
    assert!(
        rep_plain.ranked_lines.iter().any(|m| m.kind == "G_ESSENCE"),
        "2-mod Magic ring with Rarity Prefix MUST allow Greater Essence of Opulence!"
    );
}

#[test]
fn inv_11b_p0_2_plain_ctrl_c_explicit_veil_side_suffix_vs_prefix() {
    let desec_suffix_txt = concat!(
        "Item Class: Boots\n",
        "Rarity: Rare\n",
        "Miracle Stride\n",
        "Sekhema Sandals\n",
        "--------\n",
        "Energy Shield: 137\n",
        "Sockets: S S\n",
        "Item Level: 82\n",
        "--------\n",
        "35% increased Movement Speed\n",
        "+54 to maximum Energy Shield\n",
        "Desecrated Suffix\n",
    );
    let fm_suffix_txt = concat!(
        "Item Class: Boots\n",
        "Rarity: Rare\n",
        "Miracle Stride\n",
        "Sekhema Sandals\n",
        "--------\n",
        "Energy Shield: 137\n",
        "Sockets: S S\n",
        "Item Level: 82\n",
        "--------\n",
        "35% increased Movement Speed\n",
        "+54 to maximum Energy Shield\n",
        "Undying Hide Forgemarked Suffix\n",
    );
    let desec_prefix_txt = concat!(
        "Item Class: Boots\n",
        "Rarity: Rare\n",
        "Miracle Stride\n",
        "Sekhema Sandals\n",
        "--------\n",
        "Energy Shield: 137\n",
        "Sockets: S S\n",
        "Item Level: 82\n",
        "--------\n",
        "35% increased Movement Speed\n",
        "+54 to maximum Energy Shield\n",
        "Desecrated Prefix\n",
    );

    let pdb = build_redblue_poe2db();
    let p_ds = parse_poe2_item(desec_suffix_txt, &pdb).expect("parse Desecrated Suffix");
    let (st_ds, _) = state_from_parsed(&p_ds);
    assert_eq!(st_ds.count_ps(), (2, 1), "Desecrated Suffix MUST be P=2, S=1");
    assert!(
        (0..(st_ds.len as usize)).any(|i| {
            let m = st_ds.mods[i];
            mod_side(m) == 1 && mod_fam(m) == FAM_DESEC_VEIL && (mod_flags(m) & FLG_VEILED) != 0
        }),
        "Desecrated Suffix must map to suffix FAM_DESEC_VEIL"
    );

    let p_fm = parse_poe2_item(fm_suffix_txt, &pdb).expect("parse Undying Hide Forgemarked Suffix");
    let (st_fm, _) = state_from_parsed(&p_fm);
    assert_eq!(st_fm.count_ps(), (2, 1), "Undying Hide Forgemarked Suffix MUST be P=2, S=1");
    assert!(
        (0..(st_fm.len as usize)).any(|i| {
            let m = st_fm.mods[i];
            mod_side(m) == 1
                && mod_fam(m) == FAM_HIDE50_VEIL
                && (mod_flags(m) & FLG_FM_VEILED) != 0
        }),
        "Undying Hide Forgemarked Suffix must map to suffix FAM_HIDE50_VEIL"
    );

    let p_dp = parse_poe2_item(desec_prefix_txt, &pdb).expect("parse Desecrated Prefix");
    let (st_dp, _) = state_from_parsed(&p_dp);
    assert_eq!(st_dp.count_ps(), (3, 0), "Desecrated Prefix MUST be P=3, S=0");
    assert!(
        (0..(st_dp.len as usize)).any(|i| {
            let m = st_dp.mods[i];
            mod_side(m) == 0 && mod_fam(m) == FAM_DESEC_VEIL_P && (mod_flags(m) & FLG_VEILED) != 0
        }),
        "Desecrated Prefix must map to prefix FAM_DESEC_VEIL_P"
    );
}

#[test]
fn inv_11c_p0_3_no_chaos_loop_phantom_ev_normal_and_magic_2s_boots() {
    let normal_2s_boots = concat!(
        "Item Class: Boots\n",
        "Rarity: Normal\n",
        "Exceptional Sekhema Sandals\n",
        "--------\n",
        "Energy Shield: 83\n",
        "Sockets: S S\n",
        "Item Level: 82\n",
    );
    let magic_2s_boots = concat!(
        "Item Class: Boots\n",
        "Rarity: Magic\n",
        "Sekhema Sandals of the Tempest\n",
        "--------\n",
        "Energy Shield: 83\n",
        "Sockets: S S\n",
        "Item Level: 82\n",
        "--------\n",
        "{ Suffix Modifier \"of the Tempest\" (Tier: 1) }\n",
        "+42% to Lightning Resistance\n",
    );

    // Direct eval_gbdt sanity on FAM_CHAOS_CONT: pure data returns 0.0 (never 21.00 / 24.00d!)
    let chaos_cont = CraftState::from_slice(&[pack_mod(0, FAM_CHAOS_CONT, 1, 82, 1, 0)]);
    let boot_meta = ItemMeta {
        slot_id: SLOT_BOOTS,
        base_es: 83,
        ilvl: 82,
        sockets: 2,
        quality: 20,
        ..ItemMeta::default()
    };
    assert_eq!(
        eval_gbdt(&chaos_cont, &boot_meta, None),
        (0.0, 0.0),
        "FAM_CHAOS_CONT must NEVER return hardcoded phantom money!"
    );

    let check = |eng: &mut CraftSolverEngine, tag: &str| {
        let rep_n = eng
            .solve_item(normal_2s_boots, 3, true)
            .expect("solve normal 2S Sekhema");
        let rep_m = eng
            .solve_item(magic_2s_boots, 3, true)
            .expect("solve magic 2S Sekhema");
        assert!(!rep_n.ranked_lines.iter().any(|m| m.kind == "CHAOS_LOOP"), "[{tag}]");
        assert!(!rep_m.ranked_lines.iter().any(|m| m.kind == "CHAOS_LOOP"), "[{tag}]");

        let alch_ev = rep_n
            .ranked_lines
            .iter()
            .find(|m| m.kind == "ALCHEMY")
            .map_or(0.0, |m| m.ev_d);
        let mdp_n_top = rep_n.mdp.as_ref().unwrap().ranked_lines[0].ev_d;
        assert!(
            alch_ev <= mdp_n_top + 1.5,
            "[{tag}] Normal 2S Sekhema D3 Alchemy EV ({alch_ev:.2}d) must NOT hallucinate far above MDP ({mdp_n_top:.2}d)"
        );
        if tag == "live" {
            assert!(
                alch_ev < 10.0,
                "[live] Normal 2S Sekhema Alchemy EV hallucinated phantom Chaos Loop: {alch_ev:.2}d (MDP={mdp_n_top:.2}d)"
            );
        }

        let gess_ev = rep_m
            .ranked_lines
            .iter()
            .find(|m| m.kind == "G_ESSENCE")
            .map_or(0.0, |m| m.ev_d);
        let mdp_m_top = rep_m.mdp.as_ref().unwrap().ranked_lines[0].ev_d;
        assert!(
            gess_ev <= mdp_m_top + 1.5,
            "[{tag}] Magic 2S Sekhema D3 Greater Opulence EV ({gess_ev:.2}d) must NOT hallucinate far above MDP ({mdp_m_top:.2}d)"
        );
        if tag == "live" {
            assert!(
                gess_ev < 12.0,
                "[live] Magic 2S Sekhema Greater Opulence EV hallucinated phantom Chaos Loop: {gess_ev:.2}d (MDP={mdp_m_top:.2}d)"
            );
        }
    };

    let mut synth = CraftSolverEngine::from_parts(
        Some(build_redblue_gbdt()),
        build_redblue_poe2db(),
        SolverPrices::test_fixture(),
    );
    check(&mut synth, "synthetic");

    if let Some((gp, dp)) = find_live_artifacts() {
        let mut live = CraftSolverEngine::load(&gp, &dp).expect("load live engine");
        live.set_prices(SolverPrices::test_fixture());
        check(&mut live, "live");
    }
}

#[test]
fn inv_11d_p0_4_mdp_frontier_no_budget_starvation_normal_and_magic() {
    let normal_tiara = concat!(
        "Item Class: Helmets\n",
        "Rarity: Normal\n",
        "Ancestral Tiara\n",
        "--------\n",
        "Energy Shield: 109\n",
        "Sockets: S S\n",
        "Item Level: 82\n",
    );
    let magic_amulet = concat!(
        "Item Class: Amulets\n",
        "Rarity: Magic\n",
        "Solar Amulet of the Archmage\n",
        "--------\n",
        "Item Level: 82\n",
        "--------\n",
        "{ Suffix Modifier \"of the Archmage\" (Tier: 1) }\n",
        "+3 to Level of all Spell Skills\n",
    );

    // 1. Synthetic tight-budget test (max_states = 40 forces heavy frontier overflow!)
    let pdb = build_redblue_poe2db();
    let bank = build_redblue_gbdt();
    let pr = SolverPrices::test_fixture();
    let parsed_t = parse_poe2_item(normal_tiara, &pdb).unwrap();
    let (root_t, meta_t) = state_from_parsed(&parsed_t);
    let (pools_t, _) = pdb.build_mod_pools(&parsed_t.slot_key, meta_t.ilvl);
    let exp_t = run_expectimax(root_t, meta_t, &pr, &pools_t, Some(&bank), 2);
    let mdp_tight = run_mdp(root_t, meta_t, &pr, &pools_t, Some(&bank), 40, 20, 200);
    let exp_top = exp_t.ranked_lines[0].ev_d;
    let mdp_top = mdp_tight.ranked_lines[0].ev_d;
    assert!(
        mdp_top >= exp_top * 0.70,
        "Tight-budget MDP starved frontier states: MDP={mdp_top:.2}d vs D2={exp_top:.2}d"
    );

    // 2. Live artifact verification on both Ancestral Tiara & +3 Spell Solar Amulet
    if let Some((gp, dp)) = find_live_artifacts() {
        let mut live = CraftSolverEngine::load(&gp, &dp).expect("load live engine");
        live.set_prices(SolverPrices::test_fixture());

        let rep_t = live.solve_item(normal_tiara, 2, true).expect("live normal tiara");
        let d2_t = rep_t.ranked_lines[0].ev_d;
        let mdp_t_obj = rep_t.mdp.as_ref().unwrap();
        let mdp_t = mdp_t_obj.ranked_lines[0].ev_d;
        assert!(
            mdp_t > 0.0 && mdp_t >= d2_t * 0.85,
            "[live] Normal Ancestral Tiara MDP collapsed due to frontier starvation: MDP={mdp_t:.2}d vs D2={d2_t:.2}d"
        );

        let rep_a = live.solve_item(magic_amulet, 2, true).expect("live +3 spell amulet");
        let d2_a = rep_a.ranked_lines[0].ev_d;
        let mdp_a = rep_a.mdp.as_ref().unwrap().ranked_lines[0].ev_d;
        assert!(
            mdp_a >= d2_a * 0.85,
            "[live] +3 Spell Solar Amulet MDP collapsed due to frontier starvation: MDP={mdp_a:.2}d vs D2={d2_a:.2}d"
        );
        let mdp_aug = rep_a
            .mdp
            .as_ref()
            .unwrap()
            .ranked_lines
            .iter()
            .filter(|m| m.kind == "AUGMENT")
            .map(|m| m.ev_d)
            .fold(0.0f64, f64::max);
        let mdp_gess = rep_a
            .mdp
            .as_ref()
            .unwrap()
            .ranked_lines
            .iter()
            .filter(|m| m.kind == "G_ESSENCE")
            .map(|m| m.ev_d)
            .fold(0.0f64, f64::max);
        let d2_aug = rep_a
            .ranked_lines
            .iter()
            .filter(|m| m.kind == "AUGMENT")
            .map(|m| m.ev_d)
            .fold(0.0f64, f64::max);
        let d2_gess = rep_a
            .ranked_lines
            .iter()
            .filter(|m| m.kind == "G_ESSENCE")
            .map(|m| m.ev_d)
            .fold(0.0f64, f64::max);
        assert!(
            mdp_aug >= d2_aug * 0.85 && mdp_gess >= d2_gess * 0.85,
            "[live] +3 Spell Solar Amulet MDP frontier starvation: MDP AUG={mdp_aug:.2}d (D2={d2_aug:.2}d), MDP G_ESS={mdp_gess:.2}d (D2={d2_gess:.2}d)"
        );
    }
}

#[test]
fn inv_11e_p1_1_attack_weapon_dynamic_dps_projection() {
    let bow_1mod = concat!(
        "Item Class: Bows\n",
        "Rarity: Rare\n",
        "Rift Branch\n",
        "Gemini Bow\n",
        "--------\n",
        "Physical Damage: 60-100\n",
        "Attacks per Second: 1.30\n",
        "Sockets: S S\n",
        "Item Level: 82\n",
        "--------\n",
        "{ Suffix Modifier \"of the Worthy\" (Tier: 3) }\n",
        "14% reduced Attribute Requirements\n",
    );
    let pdb = Poe2Db::empty();
    let parsed = parse_poe2_item(bow_1mod, &pdb).expect("parse 1-mod Gemini Bow");
    let (st0, meta) = state_from_parsed(&parsed);
    assert!(meta.base_phys_avg_dmg > 70.0 && meta.base_aps > 1.2);

    let (tot0, phys0, ele0) = projected_defences(&st0, &meta, false);
    assert!(tot0 > 100 && phys0 == tot0 && ele0 == 0);

    // Slam T1 %Phys (+175%) -> total_dps & phys_dps MUST jump substantially!
    let st_phys = st0.with_added(pack_mod(0, FAM_PHYS_PCT, 1, 82, 175, 0));
    let (tot_p, phys_p, _) = projected_defences(&st_phys, &meta, false);
    assert!(
        tot_p > tot0 * 2,
        "Slamming +175% Phys must >2x DPS: base={tot0}, after={tot_p}"
    );
    assert_eq!(tot_p, phys_p);

    // Slam T1 Attack Speed (+22%) -> total_dps MUST increase by ~22%!
    let st_as = st_phys.with_added(pack_mod(1, FAM_ATK_SPEED, 1, 82, 22, 0));
    let (tot_as, _, _) = projected_defences(&st_as, &meta, false);
    assert!(
        tot_as > tot_p + 40,
        "Slamming +22% Attack Speed must raise DPS: before={tot_p}, after={tot_as}"
    );

    // Slam Flat Ele (+60 avg) -> ele_dps & total_dps MUST increase!
    let st_ele = st_as.with_added(pack_mod(0, FAM_FLAT_ELE, 1, 82, 60, 0));
    let (tot_e, phys_e, ele_e) = projected_defences(&st_ele, &meta, false);
    assert_eq!(phys_e, tot_as);
    assert!(ele_e > 70, "Flat Ele must raise ele_dps (got {ele_e})");
    assert!(tot_e > tot_as + 70);

    // Verify live GBDT valuation increases dynamically on slamming %Phys + Attack Speed!
    if let Some((gp, _)) = find_live_artifacts() {
        let bank = GbdtBank::load_from_file(&gp).expect("load live gbdt");
        let (_, v0) = eval_gbdt(&st0, &meta, Some(&bank));
        let (_, v_as) = eval_gbdt(&st_as, &meta, Some(&bank));
        assert!(
            v_as > v0 + 1.0,
            "[live] Dynamic weapon DPS projection must increase GBDT value: base={v0:.2}d -> phys+AS={v_as:.2}d"
        );
    }

    // Fallback to base_items::lookup_base when tooltip has no Physical Damage / APS lines
    let minimal_bow = concat!(
        "Item Class: Bows\n",
        "Rarity: Normal\n",
        "Gemini Bow\n",
        "--------\n",
        "Item Level: 82\n",
    );
    let (st_min, meta_min) = state_from_parsed(&parse_poe2_item(minimal_bow, &pdb).unwrap());
    assert!((meta_min.base_phys_avg_dmg - 55.5).abs() < 1e-6);
    assert!((meta_min.base_aps - 1.15).abs() < 1e-6);
    let (min0, _, _) = projected_defences(&st_min, &meta_min, false);
    let (min1, _, _) = projected_defences(
        &st_min.with_added(pack_mod(0, FAM_PHYS_PCT, 1, 82, 175, 0)),
        &meta_min,
        false,
    );
    assert!(min1 > min0 * 2);
}

#[test]
fn inv_11f_p1_2_corrupted_2s_boots_gloves_no_craftable_base_floor() {
    let corr_boots = concat!(
        "Item Class: Boots\n",
        "Rarity: Rare\n",
        "Bramble Tread\n",
        "Sekhema Sandals\n",
        "--------\n",
        "Energy Shield: 83\n",
        "Sockets: S S\n",
        "Item Level: 82\n",
        "--------\n",
        "{ Prefix Modifier \"Hale\" (Tier: 8) }\n",
        "+12 to maximum Life\n",
        "{ Suffix Modifier \"of the Newt\" (Tier: 8) }\n",
        "1.8 Life Regeneration per second\n",
        "--------\n",
        "Corrupted\n",
    );
    let corr_gloves = concat!(
        "Item Class: Gloves\n",
        "Rarity: Rare\n",
        "Bramble Grip\n",
        "Vaal Gloves\n",
        "--------\n",
        "Energy Shield: 51\n",
        "Sockets: S S\n",
        "Item Level: 82\n",
        "--------\n",
        "{ Prefix Modifier \"Hale\" (Tier: 8) }\n",
        "+12 to maximum Life\n",
        "{ Suffix Modifier \"of the Newt\" (Tier: 8) }\n",
        "1.8 Life Regeneration per second\n",
        "--------\n",
        "Corrupted\n",
    );

    let pdb = build_redblue_poe2db();
    let (st_b, m_b) = state_from_parsed(&parse_poe2_item(corr_boots, &pdb).unwrap());
    let (st_g, m_g) = state_from_parsed(&parse_poe2_item(corr_gloves, &pdb).unwrap());
    assert!(m_b.corrupted && m_g.corrupted);
    assert_eq!(eval_gbdt(&st_b, &m_b, None), (0.0, 0.0), "Corrupted bricked 2S boots without GBDT must be 0.0");
    assert_eq!(eval_gbdt(&st_g, &m_g, None), (0.0, 0.0), "Corrupted bricked 2S gloves without GBDT must be 0.0");

    if let Some((gp, dp)) = find_live_artifacts() {
        let mut live = CraftSolverEngine::load(&gp, &dp).expect("load live engine");
        live.set_prices(SolverPrices::test_fixture());
        let rb = live.solve_item(corr_boots, 2, false).expect("solve corrupted boots");
        let rg = live.solve_item(corr_gloves, 2, false).expect("solve corrupted gloves");
        assert!(
            rb.current_value_d < 0.5 && rb.current_floor_q30_d < 0.5,
            "[live] Corrupted 2S bricked Sekhema Sandals MUST be < 0.5d, got val={:.2}d q30={:.2}d",
            rb.current_value_d,
            rb.current_floor_q30_d
        );
        assert!(
            rg.current_value_d < 0.85 && rg.current_floor_q30_d < 0.70,
            "[live] Corrupted 2S bricked Vaal Gloves MUST NOT get 1.0d craftable base floor, got val={:.2}d q30={:.2}d",
            rg.current_value_d,
            rg.current_floor_q30_d
        );
    }
}

#[test]
fn inv_11g_p1_3_junk_1s_0ms_boots_horror_gate_vendor_for_gold() {
    let wrapped_sandals = concat!(
        "Item Class: Boots\n",
        "Rarity: Rare\n",
        "Woe Slippers\n",
        "Wrapped Sandals\n",
        "--------\n",
        "Energy Shield: 18\n",
        "Sockets: S\n",
        "Item Level: 66\n",
        "--------\n",
        "{ Prefix Modifier \"Hale\" (Tier: 8) }\n",
        "+14 to maximum Life\n",
        "{ Prefix Modifier \"Beryl\" (Tier: 7) }\n",
        "+18 to maximum Mana\n",
        "{ Prefix Modifier \"Shining\" (Tier: 7) }\n",
        "+10 to Light Radius\n",
        "{ Suffix Modifier \"of the Newt\" (Tier: 7) }\n",
        "2.1 Life Regeneration per second\n",
        "{ Suffix Modifier \"of the Brute\" (Tier: 7) }\n",
        "+7 to Strength\n",
        "{ Suffix Modifier \"of the Worthy\" (Tier: 7) }\n",
        "14% reduced Attribute Requirements\n",
    );

    let pdb = build_redblue_poe2db();
    let parsed = parse_poe2_item(wrapped_sandals, &pdb).expect("parse Wrapped Sandals");
    let (st, meta) = state_from_parsed(&parsed);
    let (pools, _) = pdb.build_mod_pools(&parsed.slot_key, meta.ilvl);
    let pr_fix = SolverPrices::test_fixture();
    let mut acts = Vec::new();
    legal_actions_with_pools(&st, &meta, &pr_fix, Some(&pools), &mut acts);
    // Data-driven: Essence of Horror is slot-legal on Boots without a hardcoded Boots gate;
    // GBDT EV clamping ensures the solver still recommends Vendor/STOP on junk bases!
    assert!(
        acts.iter().any(|a| a.kind == ACT_ESSENCE_RARE),
        "Data-driven Essence actions should be emitted from poe2db without Boots-only hardcoding"
    );

    if let Some((gp, dp)) = find_live_artifacts() {
        let mut live = CraftSolverEngine::load(&gp, &dp).expect("load live engine");
        live.set_prices(SolverPrices::test_fixture());
        let (_, v_no_h) = eval_gbdt(&st, &meta, live.gbdt_bank());
        assert!(
            v_no_h <= 0.15,
            "[live] 1S 18-ES 0%-MS junk boot baseline must be near 0d, got {v_no_h:.2}d"
        );

        let rep = live
            .solve_item(wrapped_sandals, 3, true)
            .expect("solve live Wrapped Sandals");
        assert!(
            !rep.ranked_lines.iter().any(|m| m.kind == "HORROR"),
            "[live] Wrapped Sandals must NOT emit legacy hardcoded HORROR kind"
        );
        assert!(
            rep.current_value_d <= 0.15,
            "[live] Wrapped Sandals current value must stay near 0d (got {:.3}d)",
            rep.current_value_d
        );
    }
}

#[test]
fn inv_11h_p2_4_fractured_desecrated_no_dead_omen_light() {
    let pr = SolverPrices::test_fixture();
    let meta = ItemMeta {
        slot_id: SLOT_HELMET,
        base_es: 84,
        ilvl: 82,
        sockets: 1,
        quality: 20,
        ..ItemMeta::default()
    };

    // Only Desecrated mod is Fractured -> ACT_OMEN_LIGHT MUST NOT be emitted!
    let frac_desec_only = CraftState::from_slice(&[
        pack_mod(0, FAM_PCT_ES, 1, 65, 95, 0),
        pack_mod(1, FAM_DESEC_S, 1, 65, 16, FLG_FRAC | FLG_DESEC),
    ]);
    let mut acts = Vec::new();
    legal_actions(&frac_desec_only, &meta, &pr, &mut acts);
    assert!(
        !acts.iter().any(|a| a.kind == ACT_OMEN_LIGHT),
        "Dead ACT_OMEN_LIGHT must NOT be pushed when the only Desecrated mod is Fractured!"
    );

    // Unfractured Desecrated mod -> ACT_OMEN_LIGHT MUST be emitted!
    let removable_desec = CraftState::from_slice(&[
        pack_mod(0, FAM_PCT_ES, 1, 65, 95, 0),
        pack_mod(1, FAM_DESEC_S, 1, 65, 16, FLG_DESEC),
    ]);
    legal_actions(&removable_desec, &meta, &pr, &mut acts);
    assert!(
        acts.iter().any(|a| a.kind == ACT_OMEN_LIGHT),
        "ACT_OMEN_LIGHT must be pushed when an unfractured Desecrated mod exists!"
    );
}

#[test]
fn inv_11i_p2_5_over_six_mods_emits_clear_warning() {
    let malformed_8_mod = concat!(
        "Item Class: Rings\n",
        "Rarity: Rare\n",
        "Overflow Band\n",
        "Sapphire Ring\n",
        "--------\n",
        "Item Level: 82\n",
        "--------\n",
        "{ Prefix Modifier \"Hale\" (Tier: 1) }\n",
        "+80 to maximum Life\n",
        "{ Prefix Modifier \"Beryl\" (Tier: 1) }\n",
        "+120 to maximum Mana\n",
        "{ Prefix Modifier \"Glinting\" (Tier: 1) }\n",
        "Adds 10 to 20 Physical Damage\n",
        "{ Prefix Modifier \"Extra\" (Tier: 1) }\n",
        "Adds 10 to 20 Fire Damage\n",
        "{ Suffix Modifier \"of Magma\" (Tier: 1) }\n",
        "+40% to Fire Resistance\n",
        "{ Suffix Modifier \"of the Polar Bear\" (Tier: 1) }\n",
        "+40% to Cold Resistance\n",
        "{ Suffix Modifier \"of the Tempest\" (Tier: 1) }\n",
        "+40% to Lightning Resistance\n",
        "{ Suffix Modifier \"of the Genius\" (Tier: 1) }\n",
        "+30 to Intelligence\n",
    );
    let pdb = build_redblue_poe2db();
    let parsed = parse_poe2_item(malformed_8_mod, &pdb).expect("parse 8-mod item");
    assert_eq!(parsed.mods.len(), 8);
    assert!(
        parsed
            .warnings
            .iter()
            .any(|w| w.contains("8") && w.contains("max 6")),
        "ParsedItem.warnings must warn about >6 explicit mods, got {:?}",
        parsed.warnings
    );

    let mut eng = CraftSolverEngine::from_parts(
        Some(build_redblue_gbdt()),
        pdb,
        SolverPrices::test_fixture(),
    );
    let rep = eng.solve_item(malformed_8_mod, 1, false).expect("solve 8-mod item");
    assert!(
        rep.warnings
            .iter()
            .any(|w| w.contains("8") && w.contains("max 6")),
        "SolveReport.warnings must surface >6 explicit mods warning, got {:?}",
        rep.warnings
    );
}

#[test]
fn inv_12_plain_ctrl_c_hybrid_ring_minion_and_vendor_mdp() {
    let pdb = build_redblue_poe2db();
    let bank = build_redblue_gbdt();

    // 1. Plain Ctrl+C 7-line Rare Boots with hybrid ES + Essence of Horror on line 7:
    //    MUST merge hybrid ES lines -> keep <=6 mods -> retain FAM_HORROR + FLG_CRAFTED -> NEVER recommend HORROR again!
    let horror_boots = concat!(
        "Item Class: Boots\n",
        "Rarity: Rare\n",
        "Spirit Stride\n",
        "Sandsworn Sandals\n",
        "--------\n",
        "Quality: +20% (augmented)\n",
        "Energy Shield: 221 (augmented)\n",
        "--------\n",
        "Sockets: S S\n",
        "--------\n",
        "Item Level: 82\n",
        "--------\n",
        "Cannot be Frozen\n",
        "35% increased Movement Speed\n",
        "+19 to maximum Energy Shield\n",
        "34% increased Energy Shield\n",
        "+77 to Stun Threshold\n",
        "+27 to Intelligence\n",
        "60% increased effect of Socketed Augment Items\n",
        "--------\n",
        "Fractured Item\n",
    );
    let parsed_hb = parse_poe2_item(horror_boots, &pdb).expect("parse plain horror boots");
    assert!(
        parsed_hb.mods.len() <= 6,
        "Plain hybrid ES boots must merge to <=6 mods, got {}",
        parsed_hb.mods.len()
    );
    let (st_hb, meta_hb) = state_from_parsed(&parsed_hb);
    assert!(
        (0..(st_hb.len as usize)).any(|i| mod_fam(st_hb.mods[i]) == FAM_HORROR),
        "Line-7 Essence of Horror must NOT be dropped by plain Ctrl+C hybrid line splitting!"
    );
    assert!(
        (st_hb.flags_union() & FLG_CRAFTED) != 0,
        "Plain Ctrl+C 60% Augment Effect must set FLG_CRAFTED so 1-crafted-mod cap holds!"
    );
    let mut acts_hb = Vec::new();
    legal_actions(&st_hb, &meta_hb, &SolverPrices::test_fixture(), &mut acts_hb);
    assert!(
        !acts_hb.iter().any(|a| a.kind == ACT_ESSENCE_RARE),
        "Boots that ALREADY have Essence of Horror (FLG_CRAFTED) must NEVER recommend ACT_ESSENCE_RARE again!"
    );

    // 2. Plain Ctrl+C 1-mod hybrid Magic helmet ("Heavenly Ancestral Tiara"):
    //    No "of ..." suffix -> 2 hybrid lines MUST merge into 1 Prefix so AUGMENT is legal!
    let magic_hybrid = concat!(
        "Item Class: Helmets\n",
        "Rarity: Magic\n",
        "Heavenly Ancestral Tiara\n",
        "--------\n",
        "Energy Shield: 150 (augmented)\n",
        "--------\n",
        "Item Level: 81\n",
        "--------\n",
        "38% increased Energy Shield\n",
        "+30 to maximum Mana\n",
    );
    let parsed_mh = parse_poe2_item(magic_hybrid, &pdb).expect("parse magic hybrid tiara");
    assert_eq!(
        parsed_mh.mods.len(),
        1,
        "1-mod hybrid Magic item must merge 2 lines into 1 Prefix, got {:?}",
        parsed_mh.mods
    );
    assert_eq!(parsed_mh.mods[0].side, "prefix");
    let (st_mh, meta_mh) = state_from_parsed(&parsed_mh);
    let mut acts_mh = Vec::new();
    legal_actions(&st_mh, &meta_mh, &SolverPrices::test_fixture(), &mut acts_mh);
    assert!(
        acts_mh.iter().any(|a| a.kind == ACT_AUGMENT),
        "1-mod hybrid Magic item MUST offer AUGMENT!"
    );

    // 3. Plain Ctrl+C explicit Bloodmark "Grants Skill: Withering Presence" & "Deflection Rating":
    //    MUST NOT be skipped as innate header lines!
    let blood_chest = concat!(
        "Item Class: Body Armours\n",
        "Rarity: Rare\n",
        "Rage Wrap\n",
        "Swiftstalker Coat\n",
        "--------\n",
        "Evasion Rating: 1242 (augmented)\n",
        "--------\n",
        "Sockets: S S\n",
        "--------\n",
        "Item Level: 81\n",
        "--------\n",
        "20% reduced Slowing Potency of Debuffs on You (implicit)\n",
        "--------\n",
        "Grants Skill: Withering Presence\n",
        "+180 to Evasion Rating\n",
        "28% increased Evasion Rating\n",
        "+52 to Spirit\n",
        "Gain Deflection Rating equal to 20% of Evasion Rating\n",
        "+20% to Cold Resistance\n",
    );
    let parsed_bc = parse_poe2_item(blood_chest, &pdb).expect("parse plain bloodmark chest");
    let (_, s_cnt_bc) = state_from_parsed(&parsed_bc).0.count_ps();
    assert_eq!(
        s_cnt_bc, 3,
        "Plain Ctrl+C explicit Grants Skill + Deflection Rating + Cold Res must count as 3 Suffixes, got {s_cnt_bc}"
    );

    // 4. Ring Minion Crit / Speed parity with eval_model.py (0.2x discount on Ring, NOT 0.7x/1.0x!)
    let minion_ring = concat!(
        "Item Class: Rings\n",
        "Rarity: Rare\n",
        "Test Breach\n",
        "Breach Ring\n",
        "--------\n",
        "Item Level: 76\n",
        "--------\n",
        "+20% to Maximum Quality (implicit)\n",
        "--------\n",
        "Adds 13 to 19 Cold damage to Attacks\n",
        "Adds 15 to 25 Fire damage to Attacks\n",
        "13% increased Rarity of Items found\n",
        "+30 to Intelligence\n",
        "Minions have 6% increased Attack and Cast Speed\n",
        "Minions have 44% increased Critical Hit Chance\n",
    );
    let parsed_mr = parse_poe2_item(minion_ring, &pdb).expect("parse minion breach ring");
    let (st_mr, meta_mr) = state_from_parsed(&parsed_mr);
    let x_mr = build_feature_vec(&st_mr, &meta_mr);
    // crit_chance (idx 22): 44 * 0.2 = 9 (NOT 31!); attack_speed (idx 8): 6 * 0.2 = 1 (NOT 6!)
    assert!(
        x_mr[22] <= 12.0,
        "Ring Minion Crit Chance must use 0.2x parity scaling (<=12), got {}",
        x_mr[22]
    );
    assert!(
        x_mr[8] <= 3.0,
        "Ring Minion Attack/Cast Speed must use 0.2x parity scaling (<=3), got {}",
        x_mr[8]
    );

    // 5. MDP STOP vendor-for-gold label must NOT mention Q20/Runes on <2c items (synthetic Ring + live Armour)
    let mut eng = CraftSolverEngine::from_parts(Some(bank), pdb, SolverPrices::test_fixture());
    let trash_ring = concat!(
        "Item Class: Rings\n",
        "Rarity: Rare\n",
        "Junk Loop\n",
        "Iron Ring\n",
        "--------\n",
        "Item Level: 68\n",
        "--------\n",
        "10 to 15 Physical Thorns damage\n",
        "5% increased Light Radius\n",
        "30% reduced Attribute Requirements\n",
        "+12 to Stun Threshold\n",
        "+5 Life Regeneration per second\n",
        "+8 to maximum Mana\n",
        "--------\n",
        "Corrupted\n",
    );
    let rep_tr = eng.solve_item(trash_ring, 1, true).expect("solve trash ring");
    assert!(rep_tr.vendor_for_gold);
    let mdp_stop = rep_tr
        .mdp
        .as_ref()
        .unwrap()
        .ranked_lines
        .iter()
        .find(|m| m.kind == "STOP")
        .expect("MDP STOP");
    assert!(
        mdp_stop.action.contains("Vendor for Gold") && !mdp_stop.action.contains("Q20 +"),
        "MDP STOP on <2c item must say Vendor for Gold without Q20/Runes, got: {}",
        mdp_stop.action
    );
    if let Some((gp, dp)) = find_live_artifacts() {
        let mut live = CraftSolverEngine::load(&gp, &dp).expect("load live engine");
        live.set_prices(SolverPrices::test_fixture());
        let trash_armour = concat!(
            "Item Class: Body Armours\n",
            "Rarity: Magic\n",
            "Prime Dastard Armour of Thermokryptance\n",
            "--------\n",
            "Armour: 180\n",
            "Evasion Rating: 160\n",
            "Item Level: 81\n",
            "--------\n",
            "+241 to maximum Life\n",
            "+46% of Armour also applies to Elemental Damage\n",
            "--------\n",
            "Corrupted\n",
        );
        let rep_la = live.solve_item(trash_armour, 1, true).expect("solve live trash armour");
        if rep_la.vendor_for_gold {
            let ms = rep_la
                .mdp
                .as_ref()
                .unwrap()
                .ranked_lines
                .iter()
                .find(|m| m.kind == "STOP")
                .expect("live MDP STOP");
            assert!(
                ms.action.contains("Vendor for Gold") && !ms.action.contains("Q20 +"),
                "Live MDP STOP on <2c Armour must NOT mention Q20/Runes, got: {}",
                ms.action
            );
        }
    }

    // 6. Unknown Item Class falls back to base_items_1_0.json ("Tyrant Blade" -> Two-Hand Sword)
    //    and non-Sceptre Minion utility lines ("Immobilisation buildup") do NOT leak into BowProjDmg!
    let pdb6 = build_redblue_poe2db();
    let tyrant_txt = concat!(
        "Item Class: Unknown\n",
        "Rarity: Rare\n",
        "Test Blade\n",
        "Tyrant Blade\n",
        "--------\n",
        "Item Level: 82\n",
        "--------\n",
        "Adds 77 to 112 Fire Damage\n",
    );
    let parsed_tb = parse_poe2_item(tyrant_txt, &pdb6).expect("parse tyrant blade");
    assert_eq!(parsed_tb.slot_key, "Two-Hand Sword");

    let minion_belt = concat!(
        "Item Class: Belts\n",
        "Rarity: Rare\n",
        "Test Belt\n",
        "Long Belt\n",
        "--------\n",
        "Item Level: 81\n",
        "--------\n",
        "+175 to maximum Life\n",
        "Minions have 43% increased Immobilisation buildup\n",
    );
    let parsed_mb = parse_poe2_item(minion_belt, &pdb6).expect("parse minion belt");
    let (st_mb, meta_mb) = state_from_parsed(&parsed_mb);
    let x_mb = build_feature_vec(&st_mb, &meta_mb);
    assert_eq!(
        x_mb[21], 0.0,
        "Belt 'Minions have Immobilisation buildup' must NOT leak into bow_proj_dmg, got {}",
        x_mb[21]
    );
}

#[test]
fn wave2_pure_gbdt_zero_overrides_and_dynamic_all_mods_armageddon_band() {
    use poe2_craft_solver::gbdt::{GbdtBank, MAX_SLOTS, N_BASE_FEATURES, SingleGbdt, SlotGbdt, TreeNode};

    // 1. Pure-data eval_gbdt == GbdtBank::predict with ZERO post-GBDT overrides (no 3.0d/1.0d floors or caps)
    let make_const_tree = |v: f64| SingleGbdt {
        baseline: v,
        tree_offsets: vec![0],
        nodes: vec![TreeNode {
            is_leaf: 1,
            feat: 0,
            left: 0,
            right: 0,
            val_or_thr: 0.0,
        }],
        compact_nodes: Vec::new(),
    };
    let mut slots: Vec<Option<SlotGbdt>> = (0..MAX_SLOTS).map(|_| None).collect();
    let fnames: Vec<String> = FEATURE_NAMES.iter().map(|s| s.to_string()).collect();
    // Predict exp_m1(0.10) = 0.10517d -> rounded 0.11d (well below the deleted 3.0d / 1.0d floors!)
    slots[SLOT_BOOTS as usize] = Some(SlotGbdt {
        n_features: N_BASE_FEATURES,
        feature_names: fnames.clone(),
        q25: make_const_tree(0.10),
        q50: make_const_tree(0.10),
        knn: None,
    });
    slots[SLOT_GLOVES as usize] = Some(SlotGbdt {
        n_features: N_BASE_FEATURES,
        feature_names: fnames,
        q25: make_const_tree(0.10),
        q50: make_const_tree(0.10),
        knn: None,
    });
    let bank = GbdtBank {
        slots,
        n_features: N_BASE_FEATURES,
    };

    let boots_meta = ItemMeta {
        slot_id: SLOT_BOOTS,
        base_es: 83,
        ilvl: 84,
        sockets: 2,
        quality: 20,
        ..ItemMeta::default()
    };
    let gloves_meta = ItemMeta {
        slot_id: SLOT_GLOVES,
        base_es: 62,
        ilvl: 84,
        sockets: 2,
        quality: 20,
        ..ItemMeta::default()
    };
    let empty_st = CraftState::empty();
    let (b30, b50) = eval_gbdt(&empty_st, &boots_meta, Some(&bank));
    let (g30, g50) = eval_gbdt(&empty_st, &gloves_meta, Some(&bank));
    assert_eq!((b30, b50), (0.11, 0.11), "2S Boots must NOT get deleted 3.0d floor");
    assert_eq!((g30, g50), (0.11, 0.11), "2S Gloves must NOT get deleted 1.0d floor");

    // 2. Dynamic all-mods extraction on Armageddon Band (Ruby Ring i80 with 3 T1 Minion mods)
    let ring_db_json = r#"{
        "Ring": {
            "prefix": [
                {"family": "IncreasedLife", "tags": ["life"], "tiers": [{"ilvl": 73, "weight": 1000, "str": "+(80—89) to maximum Life", "name": "Vigorous"}]}
            ],
            "suffix": [
                {"family": "ColdResistance", "tags": ["cold_resistance"], "tiers": [{"ilvl": 60, "weight": 1000, "str": "+(30—35)% to Cold Resistance", "name": "of the Yeti"}]}
            ],
            "breach": [
                {"pool": "breach_otherworldly", "gen": "prefix", "ilvl": 1, "str": "Minions have (27—30)% increased maximum Life"},
                {"pool": "breach_otherworldly", "gen": "suffix", "ilvl": 1, "str": "Minions have (21—28)% increased Critical Hit Chance"},
                {"pool": "breach_otherworldly", "gen": "suffix", "ilvl": 1, "str": "Minions have (9—10)% increased Attack and Cast Speed"}
            ]
        }
    }"#;
    let pdb = Poe2Db::load_from_str(ring_db_json).expect("load ring db");
    let armageddon_band = concat!(
        "Item Class: Rings\n",
        "Rarity: Rare\n",
        "Armageddon Band\n",
        "Ruby Ring\n",
        "--------\n",
        "Item Level: 80\n",
        "--------\n",
        "+24% to Fire Resistance (implicit)\n",
        "--------\n",
        "+83 to maximum Life\n",
        "Minions have 29% increased maximum Life\n",
        "Minions have 22% increased Critical Hit Chance\n",
        "Minions have 9% increased Attack and Cast Speed\n",
        "+30% to Cold Resistance\n",
    );
    let parsed = parse_poe2_item(armageddon_band, &pdb).expect("parse Armageddon Band");
    let (st, meta) = state_from_parsed(&parsed);
    let x = build_feature_vec_with_mode(&st, &meta, FeaturizeMode::Actual);
    let schema = pdb.slot_feature_schema(SLOT_RING).expect("ring schema");
    assert_eq!(x.len(), schema.feature_names.len());

    let find_feat = |needle: &str| -> f64 {
        let idx = schema
            .feature_names
            .iter()
            .position(|n| n.contains(needle))
            .unwrap_or_else(|| panic!("missing feature {needle} in {:?}", schema.feature_names));
        x[idx]
    };
    assert_eq!(find_feat("minions have #% increased maximum life"), 29.0);
    assert_eq!(find_feat("minions have #% increased critical hit chance"), 22.0);
    assert_eq!(find_feat("minions have #% increased attack and cast speed"), 9.0);
    assert_eq!(find_feat("mod:IncreasedLife"), 83.0);
    assert_eq!(find_feat("mod:ColdResistance"), 30.0);
}

#[test]
fn wave2_q0_focus_finishing_cost_deduction_and_legal_moves() {
    use poe2_craft_solver::gbdt::{GbdtBank, MAX_SLOTS, N_BASE_FEATURES, SingleGbdt, SlotGbdt, TreeNode};

    // 1. Q0 0-socket Focus finishing cost = 20 * Arcanist's Etcher + 1 * Greater Iron Rune + 1 * Artificer's Orb
    let mut pr = SolverPrices::test_fixture();
    pr.cpd = 20.0;
    pr.insert("Arcanist's Etcher", 1.0);     // 20 * 1.0 = 20c = 1.00d
    pr.insert("Greater Iron Rune", 2.0);     // 1 * 2.0 = 2c = 0.10d
    pr.insert("Artificer's Orb", 2.0);       // 1 * 2.0 = 2c = 0.10d

    let focus_q0 = concat!(
        "Item Class: Foci\n",
        "Rarity: Rare\n",
        "Blight Ward\n",
        "Tasalian Focus\n",
        "--------\n",
        "Energy Shield: 240 (augmented)\n",
        "--------\n",
        "Item Level: 82\n",
        "--------\n",
        "+60 to maximum Energy Shield\n",
        "80% increased Energy Shield\n",
        "+2 to Level of all Spell Skills\n",
        "+30% to Fire Resistance\n",
    );
    let pdb = build_redblue_poe2db();
    let parsed = parse_poe2_item(focus_q0, &pdb).expect("parse focus");
    let (st, meta) = state_from_parsed(&parsed);
    assert_eq!(meta.actual_quality, 0);
    let fc = compute_finishing_cost(&meta, &pr);
    // Focus must NOT deduct Arcanist's Etcher (Trade2 auto-projects Q20 ES on Focus/Armour);
    // finishing cost = 1 * Greater Iron Rune (0.10d) + 1 * Artificer's Orb (0.10d) = 0.20d.
    assert_eq!(fc.quality_currency, None);
    assert_eq!(fc.missing_quality, 0);
    assert_eq!(fc.missing_iron_runes, 1);
    assert!((fc.total_div - 0.20).abs() < 1e-6, "expected 0.20d finishing cost (no Etcher deduction), got {:?}", fc);

    // GBDT predicts exp_m1(1.0986122886681098) = 2.00d -> net Sell As-Is = 2.00 - 0.20 = 1.80d
    let mut slots: Vec<Option<SlotGbdt>> = (0..MAX_SLOTS).map(|_| None).collect();
    let fnames: Vec<String> = FEATURE_NAMES.iter().map(|s| s.to_string()).collect();
    let t2d = SingleGbdt {
        baseline: 3.0f64.ln(),
        tree_offsets: vec![0],
        nodes: vec![TreeNode {
            is_leaf: 1,
            feat: 0,
            left: 0,
            right: 0,
            val_or_thr: 0.0,
        }],
        compact_nodes: Vec::new(),
    };
    slots[SLOT_FOCUS as usize] = Some(SlotGbdt {
        n_features: N_BASE_FEATURES,
        feature_names: fnames,
        q25: t2d.clone(),
        q50: t2d,
        knn: None,
    });
    let bank = GbdtBank {
        slots,
        n_features: N_BASE_FEATURES,
    };
    let (_, net_q50) = eval_terminal_net(&st, &meta, Some(&bank), &pr);
    assert_eq!(net_q50, 1.80, "Q0 Focus net exit EV must deduct 0.20d rune+socket cost without Etcher");

    // 2. Legal-moves on Rare Focus vs 2-mod Magic item (Augment blocked!) vs Noble Circlet (%ES Essence collision blocked!)
    let mut eng = CraftSolverEngine::from_parts(Some(bank), pdb, pr.clone());
    let rep_rare = eng.list_legal_moves(focus_q0).expect("legal moves rare");
    assert!(
        rep_rare.illegal_reasons.iter().any(|r| r.category.contains("Greater Essences")),
        "Rare item must explain why Greater Essences are illegal"
    );
    assert!(
        !rep_rare.legal_moves.iter().any(|m| m.kind == "G_ESSENCE"),
        "Rare item must never list Greater Essences as legal"
    );

    let magic_2mod = concat!(
        "Item Class: Crossbows\n",
        "Rarity: Magic\n",
        "Electrocuting Flexed Crossbow of Nourishment\n",
        "--------\n",
        "Lightning Damage: 7-225 (augmented)\n",
        "Attacks per Second: 1.60\n",
        "--------\n",
        "Item Level: 82\n",
        "--------\n",
        "Adds 7 to 225 Lightning Damage\n",
        "Leech 5% of Physical Damage as Mana\n",
    );
    let parsed_xb = eng.parse_item(magic_2mod).expect("parse crossbow");
    assert!(
        parsed_xb.ele_dps > 180.0,
        "Lightning Damage header must populate ele_dps (~185.6), got {}",
        parsed_xb.ele_dps
    );
    let rep_magic = eng.list_legal_moves(magic_2mod).expect("legal moves 2-mod magic");
    assert!(
        !rep_magic.legal_moves.iter().any(|m| m.kind == "AUGMENT"),
        "2-mod Magic item MUST NOT allow Augmentation!"
    );
    assert!(
        rep_magic.illegal_reasons.iter().any(|r| r.category.contains("Augmentation")),
        "2-mod Magic item must explain why Augmentation is illegal"
    );

    // 3. Same-mod-group Essence collision: Noble Circlet with %ES must block Greater Essence of Enhancement
    let helm_db = Poe2Db::load_from_str(r#"{
        "Helmet (INT)": {
            "prefix": [
                {"family": "DefencesPercent", "tags": ["defences"], "tiers": [{"ilvl": 60, "weight": 1000, "str": "(68—79)% increased Energy Shield", "name": "Unassailable"}]}
            ],
            "suffix": [],
            "essence": [
                {"gen": "prefix", "ilvl": 54, "name": "Greater Essence of Enhancement", "family": "DefencesPercent", "tags": ["defences", "energy_shield"], "str": "(68—79)% increased Armour, Evasion and Energy Shield"}
            ]
        }
    }"#).expect("load helm db");
    let noble_circlet = concat!(
        "Item Class: Helmets\n",
        "Rarity: Magic\n",
        "Unassailable Noble Circlet\n",
        "--------\n",
        "Energy Shield: 191 (augmented)\n",
        "--------\n",
        "Item Level: 82\n",
        "--------\n",
        "74% increased Energy Shield\n",
    );
    let mut eng_h = CraftSolverEngine::from_parts(None, helm_db, pr);
    let rep_h = eng_h.list_legal_moves(noble_circlet).expect("legal moves noble circlet");
    assert!(
        !rep_h.legal_moves.iter().any(|m| m.name.contains("Essence of Enhancement")),
        "Magic Helmet with %ES prefix MUST block Greater Essence of Enhancement (same DefencesPercent group)!"
    );
    // Also verify SolveReport.quality == 0 on Q0 item and Weapon has projected_es == 0
    let sol_xb = eng.solve_item(magic_2mod, 1, false).expect("solve crossbow");
    assert_eq!(sol_xb.quality, 0, "SolveReport.quality must report actual Q0, not projected 20");
    assert_eq!(sol_xb.projected_es_greater, 0, "Weapons must never report projected ES");
}

#[test]
fn red_team_round1_fixes_collarbone_omen_merged_runes_annul_bloodvials_and_ilvl() {
    let db = build_redblue_poe2db();
    let pr = SolverPrices::test_fixture();
    let mut eng = CraftSolverEngine::from_parts(None, db, pr);

    // 1. Preserved Collarbone Omen = "NONE" when 3/3 Suffixes full (open_p > 0 && open_s == 0)
    let ring_2p3s = concat!(
        "Item Class: Rings\n",
        "Rarity: Rare\n",
        "Doom Band\n",
        "Unset Ring\n",
        "--------\n",
        "Item Level: 82\n",
        "--------\n",
        "+80 to maximum Life\n",
        "+90 to maximum Mana\n",
        "+38% to Fire Resistance\n",
        "+35% to Cold Resistance\n",
        "+32% to Lightning Resistance\n",
    );
    let rep_ring = eng.list_legal_moves(ring_2p3s).expect("ring legal moves");
    let rib_p = rep_ring
        .legal_moves
        .iter()
        .find(|m| m.kind == "RIB_P")
        .expect("RIB_P must be legal on 2P/3S Ring");
    assert_eq!(
        rib_p.omen, "NONE",
        "ACT_RIB_P with 3/3 Suffixes full must NOT require Omen of Sinistral Necromancy, got {}",
        rib_p.omen
    );

    // 2. Orb of Annulment outcome summary = "Remove 1 random unfractured modifier"
    if let Some(annul) = rep_ring.legal_moves.iter().find(|m| m.kind == "ANNUL") {
        assert_eq!(annul.outcome_summary, "Remove 1 random unfractured modifier");
    }

    // 3. Bloodvials deduped on Fractured Focus (which also has bloodmark_count == 0)
    let frac_focus = concat!(
        "Item Class: Foci\n",
        "Rarity: Rare\n",
        "Sorrow Weaver\n",
        "Tasalian Focus\n",
        "--------\n",
        "Energy Shield: 310 (augmented)\n",
        "--------\n",
        "Item Level: 81\n",
        "--------\n",
        "+82 to maximum Mana (fractured)\n",
        "85% increased Energy Shield\n",
        "+1 to Level of all Minion Skills (desecrated)\n",
        "+36% to Cold Resistance\n",
        "--------\n",
        "Fractured Item\n",
    );
    let rep_ff = eng.list_legal_moves(frac_focus).expect("fractured focus legal moves");
    let bv_count = rep_ff
        .illegal_reasons
        .iter()
        .filter(|r| r.category == "Bloodvials")
        .count();
    assert_eq!(
        bv_count, 1,
        "Bloodvials must appear only once in illegal_reasons, got {bv_count}: {:?}",
        rep_ff.illegal_reasons
    );

    // Desecrated mod gets real ilvl (65) instead of 0
    let parsed_ff = eng.parse_item(frac_focus).expect("parse fractured focus");
    let desec_mod = parsed_ff
        .mods
        .iter()
        .find(|m| m.desecrated)
        .expect("desecrated mod");
    assert!(
        desec_mod.ilvl >= 65,
        "desecrated mod must have real ilvl (>=65), got {}",
        desec_mod.ilvl
    );

    // 4. Merged 36% Iron Rune line on a 2S Quarterstaff = 2 filled rune sockets (0 missing Iron Runes)
    let dread_post = concat!(
        "Item Class: Quarterstaves\n",
        "Rarity: Rare\n",
        "Dread Post\n",
        "Gothic Quarterstaff\n",
        "--------\n",
        "Quality: +20% (augmented)\n",
        "Physical Damage: 220-410 (augmented)\n",
        "Attacks per Second: 1.50\n",
        "--------\n",
        "Sockets: S S\n",
        "--------\n",
        "Item Level: 81\n",
        "--------\n",
        "36% increased Physical Damage (rune)\n",
        "--------\n",
        "140% increased Physical Damage\n",
        "+4 to Level of all Melee Skills\n",
    );
    let parsed_dp = eng.parse_item(dread_post).expect("parse Dread Post");
    assert_eq!(parsed_dp.sockets, 2);
    assert_eq!(
        parsed_dp.filled_rune_sockets, 2,
        "Merged 36% increased Physical Damage (rune) on 2S item must count as 2 filled sockets"
    );
    let rep_dp = eng.list_legal_moves(dread_post).expect("Dread Post legal moves");
    assert_eq!(
        rep_dp.finishing_cost.missing_iron_runes, 0,
        "Dread Post with 36% merged Iron Rune on 2S must have 0 missing Iron Runes"
    );

    // 5. Ring Minion mods get real ilvl (>0) instead of 0
    let minion_ring = concat!(
        "Item Class: Rings\n",
        "Rarity: Rare\n",
        "Bone Loop\n",
        "Unset Ring\n",
        "--------\n",
        "Item Level: 82\n",
        "--------\n",
        "Minions have 42% increased maximum Life\n",
        "Minions have 14% increased Attack and Cast Speed\n",
        "Minions have +18% to all Elemental Resistances\n",
    );
    let parsed_mr = eng.parse_item(minion_ring).expect("parse minion ring");
    for m in &parsed_mr.mods {
        assert!(
            m.ilvl > 0,
            "Ring Minion mod '{}' must resolve real ilvl > 0, got 0",
            m.text
        );
    }
}

#[test]
fn inv_13_exhaustive_poe2db_mod_classification_audit() {
    let Some((_, dp)) = find_live_artifacts() else {
        return;
    };
    let raw = std::fs::read_to_string(&dp).expect("read live poe2db_1_0.json");
    let v: serde_json::Value = serde_json::from_str(&raw).expect("parse poe2db_1_0.json");
    let Some(obj) = v.as_object() else {
        panic!("poe2db_1_0.json root must be object");
    };

    const OFFENSIVE_FAMS: &[&str] = &[
        "AttackSpeed",
        "CastSpeed",
        "SpellDmg",
        "PhysPct",
        "CritChance",
        "CritMulti",
        "FlatAtkDmg",
        "FlatEleDmg",
        "BowProjDmg",
    ];
    const PLAYER_DEF_FAMS: &[&str] = &[
        "Good_Res",
        "Good_Res_T1",
        "Good_ChaosRes",
        "Good_Life",
        "Good_Mana",
        "BaseLocalDefences",
        "DefencesPercent",
    ];

    let mut violations: Vec<String> = Vec::new();
    let mut checked = 0usize;

    for (slot_key, slot_val) in obj {
        let Some(slot_obj) = slot_val.as_object() else {
            continue;
        };
        // Collect (side, raw_fam, mod_text) across ALL sections in poe2db_1_0.json
        let mut entries: Vec<(u8, &str, &str)> = Vec::new();
        for (sec, side) in [
            ("prefix", 0u8),
            ("suffix", 1u8),
            ("desecrated_prefix", 0u8),
            ("desecrated_suffix", 1u8),
        ] {
            if let Some(arr) = slot_obj.get(sec).and_then(|x| x.as_array()) {
                for fam in arr {
                    let rf = fam.get("family").and_then(|x| x.as_str()).unwrap_or("");
                    if let Some(tiers) = fam.get("tiers").and_then(|x| x.as_array()) {
                        for t in tiers {
                            if let Some(s) = t.get("str").and_then(|x| x.as_str()) {
                                entries.push((side, rf, s));
                            }
                        }
                    } else if let Some(s) = fam.get("str").and_then(|x| x.as_str()) {
                        entries.push((side, rf, s));
                    }
                }
            }
        }
        for sec in ["essence", "perfect_essence", "bloodmark", "breach"] {
            if let Some(arr) = slot_obj.get(sec).and_then(|x| x.as_array()) {
                for m in arr {
                    let side = if m.get("gen").and_then(|x| x.as_str()) == Some("prefix") {
                        0u8
                    } else {
                        1u8
                    };
                    let rf = m.get("family").and_then(|x| x.as_str()).unwrap_or("");
                    if let Some(s) = m.get("str").and_then(|x| x.as_str()) {
                        entries.push((side, rf, s));
                    }
                }
            }
        }

        for (side, rf, text) in entries {
            checked += 1;
            let low = text.to_ascii_lowercase();
            let (cfam, _) = poe2_craft_solver::parser::classify_universal_mod(
                side, &low, rf, 1, 20, slot_key,
            );
            // Rule 1: Runic Ward / "while missing" conditional mods must NEVER map to unconditional offense
            if (low.contains("runic ward") || low.contains("while missing") || low.contains("while you are missing"))
                && OFFENSIVE_FAMS.contains(&cfam)
            {
                violations.push(format!("[RunicWard] {slot_key} ({rf}) -> {cfam}: {text}"));
            }
            // Rule 2: Defensive "hits against you" / "reduced critical" / "damage taken" must NEVER map to offense
            if (low.contains("hits against you") || low.contains("reduced critical") || low.contains("damage taken"))
                && OFFENSIVE_FAMS.contains(&cfam)
            {
                violations.push(format!("[DefensiveCrit] {slot_key} ({rf}) -> {cfam}: {text}"));
            }
            // Rule 3: Totem / Companion / Ballista mods must NEVER map to player AttackSpeed/CastSpeed/MS
            if (low.contains("totem") || low.contains("companion") || low.contains("ballista"))
                && matches!(cfam, "AttackSpeed" | "CastSpeed" | "MovementVelocity")
            {
                violations.push(format!("[TotemCompanion] {slot_key} ({rf}) -> {cfam}: {text}"));
            }
            // Rule 4: Minion-only mods must NEVER leak into player resistances/life/mana/ES
            if low.contains("minion") && PLAYER_DEF_FAMS.contains(&cfam) {
                violations.push(format!("[MinionLeak] {slot_key} ({rf}) -> {cfam}: {text}"));
            }
            // Rule 5: Negative "reduced ..." mods must NEVER map to positive AttackSpeed/CastSpeed/Crit/MS/Rarity
            if low.contains("reduced ")
                && matches!(
                    cfam,
                    "AttackSpeed" | "CastSpeed" | "CritChance" | "CritMulti" | "MovementVelocity" | "Good_Rarity"
                )
            {
                violations.push(format!("[ReducedPositive] {slot_key} ({rf}) -> {cfam}: {text}"));
            }
        }
    }

    assert!(checked > 1000, "Expected to audit >1000 poe2db mods, checked {checked}");
    assert!(
        violations.is_empty(),
        "Exhaustive poe2db_1_0.json mod-classification audit found {} violation(s):\n{}",
        violations.len(),
        violations.iter().take(25).cloned().collect::<Vec<_>>().join("\n")
    );
}

#[test]
fn inv_14_bellman_monotonicity_and_forgemark_tier_dominance() {
    let Some((gp, dp)) = find_live_artifacts() else {
        return;
    };
    let mut eng = CraftSolverEngine::load(&gp, &dp).expect("load live engine");
    eng.set_prices(SolverPrices::test_fixture());

    let sorrow_nails = concat!(
        "Item Class: Gloves\nRarity: Rare\nSorrow Nails\nAdherent Cuffs\n--------\n",
        "Armour: 213 (augmented)\nEnergy Shield: 65 (augmented)\n--------\n",
        "Sockets: S S\nItem Level: 81\n--------\n",
        "{ Prefix Modifier \"Inspired\" (Tier: 1) — Armour, Energy Shield }\n97(92-100)% increased Armour and Energy Shield\n",
        "{ Prefix Modifier \"Sparking\" (Tier: 5) — Damage, Elemental, Lightning, Attack }\nAdds 1 to 32(28-32) Lightning damage to Attacks\n",
        "{ Prefix Modifier \"Blessed\" (Tier: 4) — Armour, Energy Shield }\n+10(9-16) to Armour\n+6(5-8) to maximum Energy Shield\n",
        "{ Suffix Modifier \"of Magma\" (Tier: 2) — Elemental, Fire, Resistance }\n+39(36-40)% to Fire Resistance\n",
        "{ Desecrated Suffix Modifier \"of the Yeti\" (Tier: 5) — Elemental, Cold, Resistance }\n+21(21-25)% to Cold Resistance\n",
        "{ Suffix Modifier \"of the Maelstrom\" (Tier: 3) — Elemental, Lightning, Resistance }\n+33(31-35)% to Lightning Resistance\n",
    );

    let r1 = eng.solve_item(sorrow_nails, 1, false).expect("d=1");
    let r2 = eng.solve_item(sorrow_nails, 2, false).expect("d=2");
    let r3 = eng.solve_item(sorrow_nails, 3, false).expect("d=3");

    // 1. Bellman monotonicity: increasing depth MUST NOT reduce EV for any shared root action
    for (label, lo, hi) in [("d1->d2", &r1, &r2), ("d2->d3", &r2, &r3)] {
        for a in &lo.ranked_lines {
            if let Some(b) = hi.ranked_lines.iter().find(|x| x.action == a.action) {
                assert!(
                    b.ev_d + 0.02 >= a.ev_d,
                    "Bellman monotonicity violated ({label}) on '{}': ev dropped {:.3}d -> {:.3}d",
                    a.action,
                    a.ev_d,
                    b.ev_d
                );
            }
        }
    }

    // 2. Forgemark ilvl cap & tier dominance:
    //    - On ilvl 81 Sorrow Nails, Scarlet Hide (HIDE_1 / HIDE_S_1, max_ilvl 64) MUST NOT be emitted,
    //      and Undying Hide (i50+) gross EV MUST be >= Incurable Hide (i35+) gross EV.
    for (d_lbl, rep) in [("d1", &r1), ("d2", &r2), ("d3", &r3)] {
        assert!(
            !rep.ranked_lines.iter().any(|x| matches!(x.kind.as_str(), "HIDE_1" | "HIDE_S_1")),
            "ilvl 81 item ({d_lbl}) MUST NOT emit Scarlet Hide (max_ilvl=64)"
        );
        let h35 = rep.ranked_lines.iter().find(|x| x.kind == "HIDE_35");
        let h50 = rep.ranked_lines.iter().find(|x| x.kind == "HIDE_50");
        if let (Some(s35), Some(s50)) = (h35, h50) {
            let gross35 = s35.ev_d + s35.cost_d;
            let gross50 = s50.ev_d + s50.cost_d;
            assert!(
                gross50 + 0.05 >= gross35,
                "Forgemark tier dominance violated ({d_lbl}): HIDE_50 gross={gross50:.3}d < HIDE_35 gross={gross35:.3}d"
            );
        }
    }
    //    - On an ilvl 64 clone where BOTH Scarlet Hide (i<=64) and Incurable Hide (i35+) are legal,
    //      Incurable Hide gross EV MUST be >= Scarlet Hide gross EV.
    let sorrow_nails_i64 = sorrow_nails.replace("Item Level: 81", "Item Level: 64");
    let r2_i64 = eng.solve_item(&sorrow_nails_i64, 2, false).expect("d=2 i64");
    let s1_i64 = r2_i64
        .ranked_lines
        .iter()
        .find(|x| x.kind == "HIDE_1")
        .expect("Scarlet Hide MUST be legal at ilvl 64");
    let s35_i64 = r2_i64
        .ranked_lines
        .iter()
        .find(|x| x.kind == "HIDE_35")
        .expect("Incurable Hide MUST be legal at ilvl 64");
    assert!(
        s1_i64.cost_d > 0.0,
        "Paid Scarlet Hide must never truncate to 0.00d cost, got {}",
        s1_i64.cost_d
    );
    assert!(
        (s35_i64.ev_d + s35_i64.cost_d) + 0.05 >= (s1_i64.ev_d + s1_i64.cost_d),
        "Forgemark tier dominance at i64 violated: HIDE_35 gross={:.3}d < HIDE_1 gross={:.3}d",
        s35_i64.ev_d + s35_i64.cost_d,
        s1_i64.ev_d + s1_i64.cost_d
    );

    // 3. Adaptive Alloy (Runic Ward conditional) MUST NEVER appear as a recommended move on Sorrow Nails
    assert!(
        !r3.ranked_lines.iter().any(|x| x.action.contains("Adaptive Alloy")),
        "Adaptive Alloy (while missing Runic Ward) must not be ranked as unconditional Attack Speed"
    );
}

#[test]
fn inv_15_sanctified_locked_and_aura_magnitude_protected() {
    let mut eng = CraftSolverEngine::from_parts(
        Some(build_redblue_gbdt()),
        build_redblue_poe2db(),
        SolverPrices::test_fixture(),
    );

    // 1. Sanctified item (Dread Curtain) MUST be permanently locked — zero crafting actions, STOP only!
    let sanctified_chest = concat!(
        "Item Class: Body Armours\nRarity: Rare\nDread Curtain\nVile Robe\n--------\n",
        "Quality: +29% (augmented)\nEnergy Shield: 973 (augmented)\n--------\n",
        "Sockets: S S S\nItem Level: 79\n--------\n",
        "{ Fractured Prefix Modifier \"Exarch's\" (Tier: 2) }\n38% increased Energy Shield\n+35 to maximum Life\n",
        "{ Prefix Modifier \"Unfaltering\" (Tier: 1) }\n90% increased Energy Shield\n",
        "{ Prefix Modifier \"Incandescent\" (Tier: 2) }\n+91 to maximum Energy Shield\n",
        "{ Suffix Modifier \"of the Ice\" (Tier: 2) }\n+31% to Cold Resistance\n",
        "{ Suffix Modifier \"of Dousing\" (Tier: 1) }\n61% reduced Ignite Duration on you\n",
        "{ Suffix Modifier \"of the Volcano\" (Tier: 3) }\n+33% to Fire Resistance\n",
        "--------\nSanctified\n--------\nFractured Item\n",
    );
    let rep = eng.solve_item(sanctified_chest, 2, false).expect("solve sanctified");
    assert!(rep.corrupted, "Sanctified item must set corrupted/locked flag");
    assert_eq!(rep.ranked_lines.len(), 1, "Sanctified item must only allow STOP / Sell As-Is");
    assert_eq!(rep.ranked_lines[0].kind, "STOP");

    // 2. Aura Magnitude on Sceptre/Amulet must NOT classify as Trash/Other or spoof Desec_CB
    let (fam, eff) = poe2_craft_solver::parser::classify_universal_mod(
        1,
        "aura skills have 20% increased magnitudes",
        "AuraEffect",
        1,
        20,
        "Sceptre",
    );
    assert_ne!(fam, "Trash");
    assert_ne!(fam, "Other");
    assert_ne!(fam, "Dead_S");
    assert_ne!(fam, "Desec_CB", "Aura Magnitude must NOT spoof Desec_CB");
    assert!(eff >= 10, "expected positive Aura Magnitude score >= 10, got {eff}");
}

// ============================================================================
// INVARIANT 16: PoE2 1.0 Currency Item-Level Caps & Zero-Cost Guard
// ============================================================================

#[test]
fn inv_16_currency_ilvl_caps_damnation_slicer_and_zero_cost_guard() {
    use poe2_craft_solver::solver::{
        ACT_ANCIENT_RIB_P, ACT_ANCIENT_RIB_S, ACT_GNAWED_RIB_P, ACT_GNAWED_RIB_S, ACT_HIDE_1,
        ACT_HIDE_S_1, ACT_HIDE_S_50,
    };

    // 1. Exact live regression: i82 Two-Hand Sword (`Damnation Slicer`, Ornate Longsword)
    //    MUST NEVER recommend `Crimson Iron` (max_ilvl 64), `Sanguar Resin` (max_ilvl 35),
    //    or `Gnawed Jawbone` (max_ilvl 64), and NO paid move may EVER report `cost_d <= 0.0`.
    let damnation_slicer = concat!(
        "Item Class: Two Hand Swords\n",
        "Rarity: Rare\n",
        "Damnation Slicer\n",
        "Ornate Longsword\n",
        "--------\n",
        "Quality: +20% (augmented)\n",
        "Physical Damage: 115-239 (augmented)\n",
        "Elemental Damage: 129-202 (fire), 37-58 (cold)\n",
        "Critical Hit Chance: 5.00%\n",
        "Attacks per Second: 1.25\n",
        "--------\n",
        "Requires: Level 74, 89 (augmented) Str, 63 (augmented) Dex\n",
        "--------\n",
        "Sockets: J\n",
        "--------\n",
        "Item Level: 82\n",
        "--------\n",
        "{ Implicit Modifier }\n",
        "Bejewelled\n",
        "--------\n",
        "{ Prefix Modifier \"Carbonising\" (Tier: 1) — Damage, Elemental, Fire, Attack }\n",
        "Adds 129(123-143) to 202(187-216) Fire Damage\n",
        "{ Prefix Modifier \"Champion's\" (Tier: 4) — Damage, Physical, Attack }\n",
        "50(45-54)% increased Physical Damage\n",
        "+109(98-123) to Accuracy Rating\n",
        "{ Prefix Modifier \"Frozen\" (Tier: 5) — Damage, Elemental, Cold, Attack }\n",
        "Adds 37(29-40) to 58(45-61) Cold Damage\n",
        "{ Suffix Modifier \"of Vanquishing\" (Tier: 4) — Life }\n",
        "Gain 31(29-40) Life per enemy killed\n",
        "{ Desecrated Suffix Modifier \"of Rage\" (Tier: 4) — Damage, Attack, Critical }\n",
        "+14(14-16)% to Critical Damage Bonus\n",
        "{ Crafted Suffix Modifier \"of the Essence\" (Tier: 1) — Attack }\n",
        "+3 to Level of all Attack Skills\n",
    );

    let pdb = build_redblue_poe2db();
    let pr = SolverPrices::test_fixture();
    let mut eng = CraftSolverEngine::from_parts(Some(build_redblue_gbdt()), pdb.clone(), pr.clone());

    let parsed = parse_poe2_item(damnation_slicer, &pdb).expect("parse Damnation Slicer");
    assert_eq!(parsed.slot_key, "Two-Hand Sword");
    assert_eq!(parsed.ilvl, 82);
    let (st, meta) = state_from_parsed(&parsed);
    let mut acts = Vec::new();
    legal_actions(&st, &meta, &pr, &mut acts);

    for forbidden in [
        ACT_HIDE_1,
        ACT_HIDE_S_1,
        ACT_UPGRADE_FM,
        ACT_GNAWED_RIB_P,
        ACT_GNAWED_RIB_S,
    ] {
        assert!(
            !acts.iter().any(|a| a.kind == forbidden),
            "i82 Damnation Slicer emitted forbidden max_ilvl-exceeded action kind={forbidden}"
        );
    }
    assert!(
        acts.iter().any(|a| matches!(a.kind, ACT_HIDE_35 | ACT_HIDE_S_35)),
        "i82 Damnation Slicer should still allow Greater Forgemark (Sanguine Iron)"
    );
    assert!(
        acts.iter().any(|a| matches!(a.kind, ACT_HIDE_50 | ACT_HIDE_S_50)),
        "i82 Damnation Slicer should still allow Perfect Forgemark (Sovereign Iron)"
    );

    let rep = eng
        .solve_item(damnation_slicer, 3, true)
        .expect("solve Damnation Slicer (synthetic)");
    for mv in &rep.ranked_lines {
        let low = mv.action.to_ascii_lowercase();
        assert!(
            !low.contains("crimson iron")
                && !low.contains("scarlet hide")
                && !low.contains("vermilion gold")
                && !low.contains("sanguar")
                && !low.contains("gnawed"),
            "i82 Damnation Slicer leaked illegal currency in ranked_lines: {:?}",
            mv
        );
        if !matches!(mv.kind.as_str(), "STOP" | "UNVEIL_NO_ECHO" | "UNVEIL_FM") {
            assert!(
                mv.cost_d > 0.0,
                "Paid move '{}' must have cost_d > 0.0 (never 0.00d), got {}",
                mv.action,
                mv.cost_d
            );
        }
    }
    let legal_rep = eng
        .list_legal_moves(damnation_slicer)
        .expect("list_legal_moves Damnation Slicer");
    assert!(
        legal_rep
            .illegal_reasons
            .iter()
            .any(|r| r.category.contains("Base Forgemarks") && r.reason.contains("64")),
        "list_legal_moves must explain Base Forgemarks max_ilvl=64 block on i82"
    );

    // Also run against live artifacts when installed on disk!
    if let Some((gp, dp)) = find_live_artifacts() {
        let mut live_eng = CraftSolverEngine::load(&gp, &dp).expect("load live engine");
        live_eng.set_prices(pr.clone());
        let live_rep = live_eng
            .solve_item(damnation_slicer, 3, true)
            .expect("solve Damnation Slicer (live)");
        for mv in &live_rep.ranked_lines {
            let low = mv.action.to_ascii_lowercase();
            assert!(
                !low.contains("crimson iron") && !low.contains("sanguar") && !low.contains("gnawed"),
                "Live solve of i82 Damnation Slicer leaked illegal currency: {:?}",
                mv
            );
            if !matches!(mv.kind.as_str(), "STOP" | "UNVEIL_NO_ECHO" | "UNVEIL_FM") {
                assert!(
                    mv.cost_d > 0.0,
                    "Live paid move '{}' must have cost_d > 0.0, got {}",
                    mv.action,
                    mv.cost_d
                );
            }
        }
        if let Some(mdp) = &live_rep.mdp {
            for mv in &mdp.ranked_lines {
                assert!(
                    !mv.action.to_ascii_lowercase().contains("crimson iron"),
                    "Live MDP leaked Crimson Iron on i82: {}",
                    mv.action
                );
            }
        }
    }

    // 2. Exhaustive ilvl boundary matrix across Weapons (Sword), Armour (Boots),
    //    Jewellery (Ring, Amulet, Belt), and Jewels (Sapphire Jewel):
    //    - Base Forgemarks (`Crimson Iron`, `Scarlet Hide`, `Vermilion Gold`): legal <= 64, blocked >= 65
    //    - Upgrading Forgemarks (`Sanguar Resin/Thread/Oil`): legal <= 35, blocked >= 36
    //    - Gnawed Bones (`Gnawed Jawbone/Rib/Collarbone`): legal <= 64, blocked >= 65
    //    - Ancient Bones (`Ancient Jawbone/Rib/Collarbone`): blocked <= 39, legal >= 40
    //    - Bloodvials (`Komaki`/`Eldra`/`Rithva`/`Sevira`): blocked <= 64, legal >= 65 (Belt Sevira >= 75)
    //    - Raw Bloodstone (Jewel): NO max_ilvl cap -> still legal at ilvl 82!
    let base_rare = CraftState::empty()
        .with_added(pack_mod(0, FAM_DEAD_P, 5, 20, 0, 0))
        .with_added(pack_mod(1, FAM_DEAD_S, 5, 20, 0, 0));

    for &(slot_id, slot_nm) in &[
        (SLOT_SWORD, "Two-Hand Sword"),
        (SLOT_BOOTS, "Boots (INT)"),
        (SLOT_RING, "Ring"),
        (SLOT_AMULET, "Amulet"),
        (SLOT_BELT, "Belt"),
    ] {
        // ilvl 35 vs 36: Upgrading Forgemarks (Sanguar) boundary (requires a tier>=2 good mod)
        let upg_st = CraftState::empty()
            .with_added(pack_mod(0, FAM_GOOD_LIFE, 2, 20, 50, 0))
            .with_added(pack_mod(1, FAM_DEAD_S, 5, 20, 0, 0));
        let mut m = ItemMeta { slot_id, ilvl: 35, ..ItemMeta::default() };
        let upg_pools = ModPools {
            tier_table: vec![(0, FAM_GOOD_LIFE, 1, 50, 80), (0, FAM_GOOD_LIFE, 2, 20, 50)],
            ..ModPools::default()
        };
        legal_actions_with_pools(&upg_st, &m, &pr, Some(&upg_pools), &mut acts);
        assert!(
            acts.iter().any(|a| a.kind == ACT_UPGRADE_FM),
            "{slot_nm}: Upgrading Forgemark (Sanguar) MUST be legal at ilvl 35"
        );
        m.ilvl = 36;
        legal_actions_with_pools(&upg_st, &m, &pr, Some(&upg_pools), &mut acts);
        assert!(
            !acts.iter().any(|a| a.kind == ACT_UPGRADE_FM),
            "{slot_nm}: Upgrading Forgemark (Sanguar) MUST be blocked at ilvl 36"
        );

        // ilvl 64 vs 65: Base Forgemarks (`Crimson Iron`/`Scarlet Hide`/`Vermilion Gold`),
        // Gnawed Bones, and Bloodvials boundary
        m.ilvl = 64;
        legal_actions(&base_rare, &m, &pr, &mut acts);
        assert!(
            acts.iter().any(|a| a.kind == ACT_HIDE_1) && acts.iter().any(|a| a.kind == ACT_HIDE_S_1),
            "{slot_nm}: Base Forgemark MUST be legal at ilvl 64"
        );
        assert!(
            acts.iter().any(|a| a.kind == ACT_GNAWED_RIB_P)
                && acts.iter().any(|a| a.kind == ACT_GNAWED_RIB_S),
            "{slot_nm}: Gnawed Bone MUST be legal at ilvl 64"
        );
        assert!(
            acts.iter().any(|a| a.kind == ACT_ANCIENT_RIB_P),
            "{slot_nm}: Ancient Bone MUST be legal at ilvl 64"
        );
        assert!(
            !acts.iter().any(|a| a.kind == ACT_ELDRA),
            "{slot_nm}: Bloodvial MUST be blocked at ilvl 64"
        );

        m.ilvl = 65;
        legal_actions(&base_rare, &m, &pr, &mut acts);
        assert!(
            !acts.iter().any(|a| matches!(a.kind, ACT_HIDE_1 | ACT_HIDE_S_1)),
            "{slot_nm}: Base Forgemark MUST be blocked at ilvl 65"
        );
        assert!(
            !acts.iter().any(|a| matches!(a.kind, ACT_GNAWED_RIB_P | ACT_GNAWED_RIB_S)),
            "{slot_nm}: Gnawed Bone MUST be blocked at ilvl 65"
        );
        assert!(
            acts.iter().any(|a| a.kind == ACT_HIDE_35) && acts.iter().any(|a| a.kind == ACT_HIDE_50),
            "{slot_nm}: Greater & Perfect Forgemarks MUST be legal at ilvl 65"
        );
        if slot_id == SLOT_BELT {
            assert!(
                acts.iter().any(|a| a.kind == ACT_ELDRA),
                "Belt Bloodvial of Sevira MUST be legal at ilvl 65 (mod ilvl is 65; 75 is currency drop level)"
            );
            m.ilvl = 70;
            legal_actions(&base_rare, &m, &pr, &mut acts);
            assert!(
                acts.iter().any(|a| a.kind == ACT_ELDRA),
                "Belt Bloodvial of Sevira MUST be legal at ilvl 70"
            );
        } else {
            assert!(
                acts.iter().any(|a| a.kind == ACT_ELDRA),
                "{slot_nm}: Bloodvial MUST be legal at ilvl 65"
            );
        }

        // ilvl 39 vs 40: Ancient Bone boundary
        m.ilvl = 39;
        legal_actions(&base_rare, &m, &pr, &mut acts);
        assert!(
            !acts.iter().any(|a| matches!(a.kind, ACT_ANCIENT_RIB_P | ACT_ANCIENT_RIB_S)),
            "{slot_nm}: Ancient Bone MUST be blocked at ilvl 39"
        );
        m.ilvl = 40;
        legal_actions(&base_rare, &m, &pr, &mut acts);
        assert!(
            acts.iter().any(|a| a.kind == ACT_ANCIENT_RIB_P),
            "{slot_nm}: Ancient Bone MUST be legal at ilvl 40"
        );
    }

    // Jewels: Raw Bloodstone has NO max_ilvl=64 cap -> legal even at ilvl 82!
    let jewel_meta = ItemMeta { slot_id: SLOT_JEWEL, ilvl: 82, ..ItemMeta::default() };
    legal_actions(&base_rare, &jewel_meta, &pr, &mut acts);
    assert!(
        acts.iter().any(|a| a.kind == ACT_HIDE_35),
        "Raw Bloodstone MUST remain legal on ilvl 82 Rare Jewels (no max_ilvl=64 cap)"
    );
    assert!(
        !acts.iter().any(|a| matches!(a.kind, ACT_HIDE_1 | ACT_HIDE_S_1 | ACT_UPGRADE_FM)),
        "Jewels must not emit Scarlet/Crimson/Vermilion or Sanguar Forgemarks"
    );

    // 3. Unpriced-currency zero-cost guard:
    //    Missing Forgemarks/Bloodvials/Bones from `SolverPrices` MUST be omitted (NEVER cost_d == 0.0!),
    //    while tiny priced currencies (e.g. 0.07c Scarlet Hide at ilvl 64) preserve cost_d > 0.0.
    let sparse_pr = SolverPrices::from_iter(26.13, 250.0, [("Orb of Annulment", 10.0)]);
    let sw_i64 = ItemMeta { slot_id: SLOT_SWORD, ilvl: 64, ..ItemMeta::default() };
    legal_actions(&base_rare, &sw_i64, &sparse_pr, &mut acts);
    assert!(
        !acts.iter().any(|a| matches!(a.kind, ACT_HIDE_1 | ACT_HIDE_35 | ACT_HIDE_50 | ACT_ELDRA)),
        "Unpriced Forgemarks/Bloodvials MUST be skipped rather than emitted at 0.00d!"
    );
    for a in &acts {
        if !matches!(a.kind, ACT_STOP) {
            assert!(
                a.cost_d.is_finite() && a.cost_d > 0.0,
                "Sparse-price action kind={} emitted non-positive cost_d={}",
                a.kind,
                a.cost_d
            );
        }
    }

    // Cheap 0.07c Scarlet Hide on ilvl 64 Boots: must retain positive cost_d in SolveReport (NOT 0.00d!)
    let cheap_pr = SolverPrices::from_iter(26.13, 250.0, [("Scarlet Hide", 0.07)]);
    let mut cheap_eng =
        CraftSolverEngine::from_parts(Some(build_redblue_gbdt()), pdb, cheap_pr);
    let boots_i64 = concat!(
        "Item Class: Boots\nRarity: Rare\nTest Boots\nSekhema Sandals\n--------\n",
        "Energy Shield: 80\nItem Level: 64\n--------\n",
        "{ Prefix Modifier \"Shining\" (Tier: 3) }\n+16 to maximum Energy Shield\n",
        "{ Suffix Modifier \"of the Newt\" (Tier: 1) }\n5 Life Regeneration per second\n",
    );
    let cheap_rep = cheap_eng.solve_item(boots_i64, 1, false).expect("solve i64 boots");
    let scarlet = cheap_rep
        .ranked_lines
        .iter()
        .find(|m| m.kind == "HIDE_1" || m.kind == "HIDE_S_1")
        .expect("Scarlet Hide emitted at ilvl 64");
    assert!(
        scarlet.cost_d > 0.0,
        "0.07c Scarlet Hide must preserve positive cost_d (>0), got {}",
        scarlet.cost_d
    );
}

#[test]
fn inv_17_solver_latency_under_100ms_worst_case_items() {
    // Real worst-case branching items covering Rings (3P/1S, open_s=2 + 12 Catalysts + 2x Exalt),
    // Two-Hand Swords (3P/3S Depth-4 auto-bump + 13 Essences + Lord Desecration), Wands (Depth-4),
    // and Gloves (INT) (1P/3S Fractured, open_p=2).
    const HATE_GYRE_RING: &str = "\
Item Class: Rings
Rarity: Rare
Hate Gyre
Iron Ring
--------
Requires: Level 60
--------
Item Level: 81
--------
{ Implicit Modifier — Damage, Physical, Attack }
Adds 1 to 4 Physical Damage to Attacks
--------
{ Prefix Modifier \"Malignant\" (Tier: 2) — Damage, Chaos }
32(29-34)% increased Chaos Damage
{ Prefix Modifier \"Gleaming\" (Tier: 5) — Damage, Physical, Attack }
Adds 7(5-7) to 11(9-13) Physical Damage to Attacks
{ Prefix Modifier \"Crystalline\" (Tier: 1) — Damage, Elemental, Cold }
36(35-40)% increased Cold Damage
{ Suffix Modifier \"of the Philosopher\" (Tier: 4) — Attribute }
+22(21-24) to Intelligence";

    const HONOUR_STINGER_BATTLE: &str = "\
Item Class: Two Hand Swords
Rarity: Rare
Honour Stinger
Balanced Longsword
--------
Quality: +20% (augmented)
Physical Damage: 393-549 (augmented)
Critical Hit Chance: 8.25% (augmented)
Attacks per Second: 1.45 (augmented)
--------
Requires: Level 79, 100 (augmented) Str, 71 (augmented) Dex
--------
Sockets: S S
--------
Item Level: 82
--------
36% increased Physical Damage (rune)
--------
Grants Skill: Parry
--------
{ Prefix Modifier \"Gleaming\" (Tier: 5) — Damage, Physical, Attack }
Adds 16(13-20) to 27(23-34) Physical Damage
{ Prefix Modifier \"Amazon's\" (Tier: 1) — Attack }
+535(451-550) to Accuracy Rating
{ Prefix Modifier \"Tyrannical\" (Tier: 2) — Damage, Physical, Attack }
167(155-169)% increased Physical Damage
{ Suffix Modifier \"of Fame\" (Tier: 3) — Attack, Speed }
21(20-22)% increased Attack Speed
{ Suffix Modifier \"of Unmaking\" (Tier: 1) — Attack, Critical }
65(57-66)% increased Critical Hit Chance
{ Suffix Modifier \"of Valour\" (Tier: 3) — Life }
Gain 43(41-53) Life per enemy killed";

    const HONOUR_STINGER_SANGUINE: &str = "\
Item Class: Two Hand Swords
Rarity: Rare
Honour Stinger
Balanced Longsword
--------
Quality: +20% (augmented)
Physical Damage: 393-549 (augmented)
Critical Hit Chance: 5.00%
Attacks per Second: 1.45 (augmented)
--------
Requires: Level 79, 100 (augmented) Str, 71 (augmented) Dex
--------
Sockets: S S
--------
Item Level: 82
--------
36% increased Physical Damage (rune)
--------
Grants Skill: Parry
--------
{ Prefix Modifier \"Gleaming\" (Tier: 5) — Damage, Physical, Attack }
Adds 16(13-20) to 27(23-34) Physical Damage
{ Prefix Modifier \"Amazon's\" (Tier: 1) — Attack }
+535(451-550) to Accuracy Rating
{ Prefix Modifier \"Tyrannical\" (Tier: 2) — Damage, Physical, Attack }
167(155-169)% increased Physical Damage
{ Suffix Modifier \"of Fame\" (Tier: 3) — Attack, Speed }
21(20-22)% increased Attack Speed
{ Suffix Modifier \"of Valour\" (Tier: 3) — Life }
Gain 43(41-53) Life per enemy killed
{ Crafted Suffix Modifier \"of the Essence\" (Tier: 1) — Attack }
+3 to Level of all Attack Skills";

    const DAMNATION_SLICER: &str = "\
Item Class: Two Hand Swords
Rarity: Rare
Damnation Slicer
Ornate Longsword
--------
Quality: +20% (augmented)
Physical Damage: 115-239 (augmented)
Elemental Damage: 129-202 (fire), 37-58 (cold)
Critical Hit Chance: 5.00%
Attacks per Second: 1.25
--------
Requires: Level 74, 89 (augmented) Str, 63 (augmented) Dex
--------
Sockets: J
--------
Item Level: 82
--------
{ Implicit Modifier }
Bejewelled
--------
{ Prefix Modifier \"Carbonising\" (Tier: 1) — Damage, Elemental, Fire, Attack }
Adds 129(123-143) to 202(187-216) Fire Damage
{ Prefix Modifier \"Champion's\" (Tier: 4) — Damage, Physical, Attack }
50(45-54)% increased Physical Damage
+109(98-123) to Accuracy Rating
{ Prefix Modifier \"Frozen\" (Tier: 5) — Damage, Elemental, Cold, Attack }
Adds 37(29-40) to 58(45-61) Cold Damage
{ Suffix Modifier \"of Vanquishing\" (Tier: 4) — Life }
Gain 31(29-40) Life per enemy killed
{ Desecrated Suffix Modifier \"of Rage\" (Tier: 4) — Damage, Attack, Critical }
+14(14-16)% to Critical Damage Bonus
{ Crafted Suffix Modifier \"of the Essence\" (Tier: 1) — Attack }
+3 to Level of all Attack Skills";

    const CORRUPTION_SONG_WAND: &str = "\
Item Class: Wands
Rarity: Rare
Corruption Song
Attuned Wand
--------
Requires: Level 64
--------
Item Level: 82
--------
Grants Skill: Level 18 Mana Drain
--------
{ Prefix Modifier \"Stormbound\" (Tier: 1) — Damage, Elemental, Lightning }
Gain 29(28-30)% of Damage as Extra Lightning Damage
{ Prefix Modifier \"Cataclysmic\" (Tier: 2) — Chaos, Caster, Gem }
+3 to Level of all Chaos Spell Skills
{ Prefix Modifier \"Blue\" (Tier: 1) — Mana }
+155(150-164) to maximum Mana
{ Suffix Modifier \"of Splintering\" (Tier: 2) — Caster }
13(10-15)% chance for Spell Skills to fire 2 additional Projectiles
{ Suffix Modifier \"of the Skilled\" (Tier: 2) }
30% reduced Attribute Requirements
{ Suffix Modifier \"of Ruin\" (Tier: 2) — Caster, Critical }
58(54-59)% increased Critical Hit Chance for Spells";

    const MIRACLE_GRIP_GLOVES: &str = "\
Item Class: Gloves
Rarity: Rare
Miracle Grip
Sirenscale Gloves
--------
Energy Shield: 113 (augmented)
--------
Requires: Level 80, 67 (augmented) Int
--------
Sockets: S S
--------
Item Level: 80
--------
{ Prefix Modifier \"Blazing\" (Tier: 1) — Energy Shield }
+59(48-60) to maximum Energy Shield
{ Fractured Suffix Modifier \"of the Jaguar\" (Tier: 3) — Attribute }
+29(28-30) to Dexterity
{ Suffix Modifier \"of Legend\" (Tier: 1) — Life }
Gain 71(69-84) Life per enemy killed
{ Suffix Modifier \"of the Skilled\" (Tier: 2) }
30% reduced Attribute Requirements
--------
Fractured Item";

    // 1. Always verify synthetic self-contained path (zero skips in CI)
    let mut synth_eng = CraftSolverEngine::from_parts(
        Some(build_redblue_gbdt()),
        build_redblue_poe2db(),
        SolverPrices::test_fixture(),
    );
    let synth_rep = synth_eng
        .solve_item(HATE_GYRE_RING, DEFAULT_SOLVE_DEPTH, false)
        .expect("synthetic Hate Gyre solve");
    assert!(!synth_rep.ranked_lines.is_empty());

    // 2. When live artifacts (`eval_trees_1_0.bin` + `poe2db_1_0.json`) are present in release mode,
    //    assert warm Expectimax latency stays well under 100ms across every real worst-case item!
    if !cfg!(debug_assertions)
        && let Some((gp, dp)) = find_live_artifacts()
    {
        let mut eng = CraftSolverEngine::load_optional(Some(&gp), Some(&dp));
        eng.set_prices(SolverPrices::test_fixture());

        let cases: &[(&str, &str, f64)] = &[
            ("Hate Gyre (Ring d3)", HATE_GYRE_RING, 100.0),
            ("Honour Stinger Battle (2H Sword d4)", HONOUR_STINGER_BATTLE, 95.0),
            ("Honour Stinger Sanguine (2H Sword d4)", HONOUR_STINGER_SANGUINE, 80.0),
            ("Damnation Slicer (2H Sword d3)", DAMNATION_SLICER, 50.0),
            ("Corruption Song (Wand d4)", CORRUPTION_SONG_WAND, 60.0),
            ("Miracle Grip (Gloves INT d3)", MIRACLE_GRIP_GLOVES, 60.0),
        ];

        // Warm pool_cache once (mirrors long-lived desktop HUD worker)
        for &(_, txt, _) in cases {
            let _ = eng.solve_item(txt, 1, false).expect("warmup solve");
        }

        for &(label, txt, max_ms) in cases {
            let rep = eng
                .solve_item(txt, DEFAULT_SOLVE_DEPTH, false)
                .expect("live latency solve");
            let top = rep.ranked_lines.first().expect("non-empty ranked_lines");
            eprintln!(
                "[LATENCY] {label:40} | d={} | {:6.2}ms (cap {:.0}ms) | states={:5} | top={} ({:.2}d)",
                rep.depth, rep.elapsed_ms, max_ms, rep.states_evaluated, top.short_name, top.ev_d
            );
            assert!(
                rep.elapsed_ms <= max_ms,
                "{label} took {:.2}ms (exceeded {:.0}ms HUD latency regression cap!)",
                rep.elapsed_ms,
                max_ms
            );
        }
    }
}

// ============================================================================
// INVARIANT 18: Crossbow / Weapon / Abyssal Lord Solver Fixes (PoE2 1.0)
// ============================================================================

#[test]
fn inv_18a_ctrl_alt_c_flat_added_damage_midpoint_and_zero_phantom_base_ele() {
    use poe2_craft_solver::parser::{extract_added_range_midpoint_f64, extract_midpoint_int};

    let fire_line = "adds 117(93-119) to 182(142-182) fire damage";
    let cold_line = "adds 31(29-40) to 54(45-61) cold damage";
    let tmpl_line = "adds (93—119) to (142—182) fire damage";
    let plain_line = "adds 117 to 182 fire damage";

    let fire_mid = extract_added_range_midpoint_f64(fire_line).expect("parse Ctrl+Alt+C fire");
    let cold_mid = extract_added_range_midpoint_f64(cold_line).expect("parse Ctrl+Alt+C cold");
    let tmpl_mid = extract_added_range_midpoint_f64(tmpl_line).expect("parse template fire");
    let plain_mid = extract_added_range_midpoint_f64(plain_line).expect("parse plain fire");

    assert!((fire_mid - 149.5).abs() < 1e-9, "expected 149.5, got {fire_mid}");
    assert!((cold_mid - 42.5).abs() < 1e-9, "expected 42.5, got {cold_mid}");
    assert!((tmpl_mid - 134.0).abs() < 1e-9, "expected 134.0, got {tmpl_mid}");
    assert!((plain_mid - 149.5).abs() < 1e-9, "expected 149.5, got {plain_mid}");
    assert_eq!(extract_midpoint_int("Adds 117(93-119) to 182(142-182) Fire Damage"), 150);
    assert_eq!(extract_midpoint_int("Adds 31(29-40) to 54(45-61) Cold Damage"), 43);

    // Full Ctrl+Alt+C Crossbow whose Elemental Damage header equals explicit Fire + Cold rolls:
    // base_ele_avg_dmg must back-compute to ~0 (not +44/+77.5 phantom elemental damage!).
    let xbow = "\
Item Class: Crossbows
Rarity: Rare
Test Bolt
Dyad Crossbow
--------
Physical Damage: 25-100
Elemental Damage: 117-182 (fire), 31-54 (cold)
Critical Hit Chance: 5.00%
Attacks per Second: 1.50
--------
Sockets: S S
--------
Item Level: 82
--------
{ Prefix Modifier \"Cremating\" (Tier: 2) — Damage, Elemental, Fire, Attack }
Adds 117(93-119) to 182(142-182) Fire Damage
{ Prefix Modifier \"Frozen\" (Tier: 5) — Damage, Elemental, Cold, Attack }
Adds 31(29-40) to 54(45-61) Cold Damage";

    let parsed = parse_poe2_item(xbow, &Poe2Db::empty()).expect("parse xbow");
    let (_st, meta) = state_from_parsed(&parsed);
    assert!(
        meta.base_ele_avg_dmg.abs() < 1.5,
        "Ctrl+Alt+C flat added damage must leave base_ele_avg_dmg ≈ 0, got {}",
        meta.base_ele_avg_dmg
    );
}

#[test]
fn inv_18b_removing_proj_skills_zeroes_both_base_and_dynamic_mod_feature() {
    // Minimal Crossbow Poe2Db with dynamic mod schema (`mod:IncreaseSocketedGemLevel` +
    // `mod:AddedFireDamage` + `mod:AddedColdDamage`) to test both live and synthetic paths.
    let xbow_json = r#"{
      "_meta": {"version": "inv18b-1.0"},
      "Crossbow": {
        "prefix": [
          {"family": "AddedFireDamage", "tiers": [{"ilvl": 74, "weight": 1000, "weight_known": true, "str": "Adds (93—119) to (142—182) Fire Damage", "name": "Cremating"}]},
          {"family": "AddedColdDamage", "tiers": [{"ilvl": 44, "weight": 1000, "weight_known": true, "str": "Adds (29—40) to (45—61) Cold Damage", "name": "Frozen"}]}
        ],
        "suffix": [
          {"family": "IncreaseSocketedGemLevel", "tiers": [{"ilvl": 81, "weight": 500, "weight_known": true, "str": "+5 to Level of all Projectile Skills", "name": "of the Sniper"}]},
          {"family": "Strength", "tiers": [{"ilvl": 66, "weight": 1000, "weight_known": true, "str": "+(28—30) to Strength", "name": "of the Leviathan"}]}
        ],
        "essence": [],
        "perfect_essence": [],
        "bloodmark": []
      }
    }"#;
    let pdb = Poe2Db::load_from_str(xbow_json).expect("load xbow poe2db");
    let schema = pdb
        .slot_feature_schema(SLOT_CROSSBOW)
        .expect("crossbow dynamic schema");
    let fi_gem = schema
        .feature_names
        .iter()
        .position(|s| s == "mod:IncreaseSocketedGemLevel")
        .expect("mod:IncreaseSocketedGemLevel feature idx");
    let fi_fire = schema
        .feature_names
        .iter()
        .position(|s| s == "mod:AddedFireDamage")
        .expect("mod:AddedFireDamage feature idx");
    let fi_cold = schema
        .feature_names
        .iter()
        .position(|s| s == "mod:AddedColdDamage")
        .expect("mod:AddedColdDamage feature idx");

    let item = "\
Item Class: Crossbows
Rarity: Rare
Honour Core
Infernal Crossbow
--------
Physical Damage: 25-149 (augmented)
Elemental Damage: 127-239 (fire), 31-54 (cold)
Critical Hit Chance: 5.00%
Attacks per Second: 1.50
--------
Sockets: S S
--------
Item Level: 82
--------
{ Prefix Modifier \"Cremating\" (Tier: 2) — Damage, Elemental, Fire, Attack }
Adds 117(93-119) to 182(142-182) Fire Damage
{ Prefix Modifier \"Frozen\" (Tier: 5) — Damage, Elemental, Cold, Attack }
Adds 31(29-40) to 54(45-61) Cold Damage
{ Suffix Modifier \"of the Sniper\" (Tier: 1) }
+5 to Level of all Projectile Skills
{ Suffix Modifier \"of the Leviathan\" (Tier: 2) — Attribute }
+28(28-30) to Strength";

    let parsed = parse_poe2_item(item, &pdb).expect("parse item");
    let (root, meta) = state_from_parsed(&parsed);

    let v_root = build_feature_vec(&root, &meta);
    assert!((v_root[16] - 5.0).abs() < 1e-9, "root proj_lvl must be 5.0");
    assert!(
        (v_root[fi_gem] - 5.0).abs() < 1e-9,
        "root mod:IncreaseSocketedGemLevel must be 5.0, got {}",
        v_root[fi_gem]
    );
    assert!((v_root[fi_fire] - 149.5).abs() < 1e-6);
    assert!((v_root[fi_cold] - 42.5).abs() < 1e-6);

    // 1. Delete `+5 to Level of all Projectile Skills` -> BOTH out[16] AND mod:IncreaseSocketedGemLevel MUST drop to 0!
    let proj_idx = (0..(root.len as usize))
        .find(|&i| mod_fam(root.mods[i]) == FAM_PROJ_LVL)
        .expect("proj skills token present");
    let st_no_proj = root.with_removed(proj_idx);
    let v_no_proj = build_feature_vec(&st_no_proj, &meta);
    assert_eq!(v_no_proj[16], 0.0, "removing +5 Proj Skills must zero out[16]");
    assert_eq!(
        v_no_proj[fi_gem], 0.0,
        "removing +5 Proj Skills must ALSO zero dynamic mod:IncreaseSocketedGemLevel, got {}",
        v_no_proj[fi_gem]
    );
    assert!((v_no_proj[fi_fire] - 149.5).abs() < 1e-6, "untouched Fire dynamic mod stays");

    // 2. Delete T2 Fire (while T5 Cold stays — BOTH share FAM_FLAT_ELE!) -> ONLY Fire zeroes, Cold stays!
    let fire_idx = (0..(root.len as usize))
        .find(|&i| mod_fam(root.mods[i]) == FAM_FLAT_ELE && mod_val(root.mods[i]) == 150)
        .expect("T2 Fire token present");
    let st_no_fire = root.with_removed(fire_idx);
    let v_no_fire = build_feature_vec(&st_no_fire, &meta);
    assert_eq!(
        v_no_fire[fi_fire], 0.0,
        "removing T2 Fire must zero mod:AddedFireDamage even when T5 Cold stays"
    );
    assert!(
        (v_no_fire[fi_cold] - 42.5).abs() < 1e-6,
        "keeping T5 Cold must preserve mod:AddedColdDamage"
    );

    // 3. Also verify on live poe2db_1_0.json when present on disk
    if let Some((_gp, dp)) = find_live_artifacts() {
        let live_pdb = Poe2Db::load_from_file(&dp).expect("load live poe2db");
        if let Some(live_schema) = live_pdb.slot_feature_schema(SLOT_CROSSBOW)
            && let Some(live_fi_gem) = live_schema
                .feature_names
                .iter()
                .position(|s| s == "mod:IncreaseSocketedGemLevel")
        {
            let lp = parse_poe2_item(item, &live_pdb).expect("live parse");
            let (lroot, lmeta) = state_from_parsed(&lp);
            let lv_root = build_feature_vec(&lroot, &lmeta);
            assert!((lv_root[16] - 5.0).abs() < 1e-9);
            let live_maps_proj_to_gem = live_pdb
                .lookup_mod_meta(
                    "Crossbow",
                    "suffix",
                    "of the Sniper",
                    "+5 to Level of all Projectile Skills",
                )
                .0
                == "IncreaseSocketedGemLevel";
            if live_maps_proj_to_gem {
                assert!((lv_root[live_fi_gem] - 5.0).abs() < 1e-9);
            }
            let lp_idx = (0..(lroot.len as usize))
                .find(|&i| mod_fam(lroot.mods[i]) == FAM_PROJ_LVL)
                .expect("live proj idx");
            let lv_del = build_feature_vec(&lroot.with_removed(lp_idx), &lmeta);
            assert_eq!(lv_del[16], 0.0);
            assert_eq!(lv_del[live_fi_gem], 0.0);
        }
    }
}

#[test]
fn inv_18c_abyssal_lord_omen_unveil_no_dilution_classification_and_honour_core() {
    use poe2_craft_solver::parser::{build_visual_plan, classify_universal_mod};
    use poe2_craft_solver::solver::RawRankedLine;

    // 1. All Crossbow/Weapon Abyssal Lord mods classify into real non-dead families
    for &(side, text) in &[
        (0u8, "grenade skills have +1 cooldown uses"),
        (0u8, "projectiles deal (85—109)% increased damage with hits against enemies within 2m"),
        (0u8, "hits with this weapon penetrate (15—25)% fire resistance"),
        (0u8, "+1 to ballista totem limit"),
        (1u8, "grenades have (15—25)% chance to activate a second time"),
        (1u8, "(17—25)% increased reload speed"),
        (1u8, "(15—20)% chance when you reload a crossbow to be immediate"),
        (1u8, "attacks chain 1 additional times"),
    ] {
        let (fam, val) = classify_universal_mod(side, text, "", 1, 20, "Crossbow");
        assert!(
            fam != "Dead_P" && fam != "Dead_S" && val > 0,
            "Crossbow Abyssal Lord mod `{text}` must not classify as Dead, got ({fam}, {val})"
        );
    }

    // 2. build_visual_plan splits LORD_DESEC cleanly by Prefix vs Suffix
    let honour_core_3p3s = "\
Item Class: Crossbows
Rarity: Rare
Honour Core
Infernal Crossbow
--------
Physical Damage: 25-149 (augmented)
Elemental Damage: 127-239 (fire), 31-54 (cold)
Critical Hit Chance: 5.00%
Attacks per Second: 1.50
Reload Time: 0.85
--------
Requires: Level 77, 85 (augmented) Str, 85 (augmented) Dex
--------
Sockets: S S
--------
Item Level: 82
--------
{ Implicit Modifier }
20% more Ignite duration
--------
{ Prefix Modifier \"Cremating\" (Tier: 2) — Damage, Elemental, Fire, Attack }
Adds 117(93-119) to 182(142-182) Fire Damage
{ Prefix Modifier \"Frozen\" (Tier: 5) — Damage, Elemental, Cold, Attack }
Adds 31(29-40) to 54(45-61) Cold Damage
{ Prefix Modifier \"Mercenary's\" (Tier: 5) — Damage, Physical, Attack }
41(35-44)% increased Physical Damage
+74(73-97) to Accuracy Rating
{ Suffix Modifier \"of the Sniper\" (Tier: 1) }
+5 to Level of all Projectile Skills
{ Suffix Modifier \"of the Leviathan\" (Tier: 2) — Attribute }
+28(28-30) to Strength
{ Suffix Modifier \"of Devouring\" (Tier: 2) — Mana }
Gain 35(28-35) Mana per enemy killed";

    let parsed_hc = parse_poe2_item(honour_core_3p3s, &Poe2Db::empty()).expect("parse honour core");
    let (_st_hc, meta_hc) = state_from_parsed(&parsed_hc);
    let raw_lords = vec![
        RawRankedLine {
            action: "Omen of the Liege + Preserved Jawbone (Amanamu Prefix Desecration)".into(),
            kind: "LORD_DESEC".into(),
            cost_d: 0.1,
            ev_d: 2.0,
            floor_ev_d: None,
            gain_d: 0.5,
            exp_total_spend_d: None,
            std_d: None,
            outcomes: Vec::new(),
            target_mods: Vec::new(),
            unveil_picks: Vec::new(),
            unveil_pick_hint: None,
        },
        RawRankedLine {
            action: "Omen of the Blackblooded + Preserved Jawbone (Kurgal Suffix Desecration)".into(),
            kind: "LORD_DESEC".into(),
            cost_d: 0.1,
            ev_d: 1.0,
            floor_ev_d: None,
            gain_d: -0.5,
            exp_total_spend_d: None,
            std_d: None,
            outcomes: Vec::new(),
            target_mods: Vec::new(),
            unveil_picks: Vec::new(),
            unveil_pick_hint: None,
        },
    ];
    let (_vs, moves) = build_visual_plan(&parsed_hc, &meta_hc, &raw_lords, 22.5, 2.0);
    assert_eq!(moves[0].target_slot_id, "RAND_P");
    assert!(moves[0].target_mod_text.contains("Prefix"));
    assert_eq!(moves[1].target_slot_id, "RAND_S");
    assert!(moves[1].target_mod_text.contains("Suffix"));

    // 3. Synthetic Lord Omen zero-dilution proof: a 100%-dead Kurgal Suffix pool MUST NOT
    //    inherit normal suffix rolls (`+5 Proj Skills`, `Attack Speed`) from `reg_src`!
    let lord_json = r#"{
      "_meta": {"version": "inv18c-lord-1.0"},
      "Crossbow": {
        "prefix": [
          {"family": "AddedFireDamage", "tiers": [{"ilvl": 74, "weight": 1000, "weight_known": true, "str": "Adds (93—119) to (142—182) Fire Damage", "name": "Cremating"}]},
          {"family": "AddedColdDamage", "tiers": [{"ilvl": 44, "weight": 1000, "weight_known": true, "str": "Adds (29—40) to (45—61) Cold Damage", "name": "Frozen"}]},
          {"family": "LocalIncreasedPhysicalDamagePercentAndAccuracyRating", "tiers": [{"ilvl": 35, "weight": 1000, "weight_known": true, "str": "(35—44)% increased Physical Damage + +(73—97) to Accuracy Rating", "name": "Mercenary's"}]}
        ],
        "suffix": [
          {"family": "IncreaseSocketedGemLevel", "tiers": [{"ilvl": 81, "weight": 1000, "weight_known": true, "str": "+5 to Level of all Projectile Skills", "name": "of the Sniper"}]},
          {"family": "LocalIncreasedAttackSpeed", "tiers": [{"ilvl": 77, "weight": 1000, "weight_known": true, "str": "(20—24)% increased Attack Speed", "name": "of Celebration"}]},
          {"family": "Strength", "tiers": [{"ilvl": 66, "weight": 1000, "weight_known": true, "str": "+(28—30) to Strength", "name": "of the Leviathan"}]},
          {"family": "ManaGainedOnKill", "tiers": [{"ilvl": 50, "weight": 1000, "weight_known": true, "str": "Gain (28—35) Mana per enemy killed", "name": "of Devouring"}]}
        ],
        "desecrated_prefix": [
          {"lord": "Amanamu's", "ilvl": 65, "weight": 1000, "weight_known": true, "family": "GrenadeCooldownUse", "str": "Grenade Skills have +1 Cooldown Uses"},
          {"lord": "Amanamu's", "ilvl": 65, "weight": 1000, "weight_known": true, "family": "GrenadeDamage", "str": "(101—121)% increased Grenade Damage"}
        ],
        "desecrated_suffix": [
          {"lord": "of Kurgal", "ilvl": 65, "weight": 1000, "weight_known": true, "family": "ManaCostEfficiency", "str": "(8—15)% increased Cost Efficiency of Attacks"},
          {"lord": "of Amanamu", "ilvl": 65, "weight": 1000, "weight_known": true, "family": "GrenadeAdditionalDetonationChance", "str": "Grenades have (15—25)% chance to activate a second time"},
          {"lord": "of Amanamu", "ilvl": 65, "weight": 1000, "weight_known": true, "family": "SpiritReservationEfficiency", "str": "(5—10)% increased Spirit Reservation Efficiency of Skills"}
        ],
        "essence": [],
        "perfect_essence": [],
        "bloodmark": []
      }
    }"#;
    let lord_pdb = Poe2Db::load_from_str(lord_json).expect("load lord poe2db");
    let (lord_pools, _) = lord_pdb.build_mod_pools("Crossbow", 82);
    let pr = SolverPrices::test_fixture();

    // Unveil a Kurgal Suffix veil -> MUST be 100% Dead_S (never diluted with AttackSpeed/ProjSkills from reg_src!)
    let st_kurgal_veil = CraftState::from_slice(&[
        pack_mod(0, FAM_FLAT_ELE, 2, 74, 150, 0),
        pack_mod(1, FAM_LORD_KURGAL_VEIL, 0, 65, 0, FLG_DESEC | FLG_VEILED),
    ]);
    let unveil_act = Action {
        kind: poe2_craft_solver::solver::ACT_UNVEIL_NO_ECHO,
        grade_perfect: false,
        target_idx: -1,
        cost_d: 0.0,
    };
    let mut pb1 = Vec::new();
    let mut pb2 = Vec::new();
    let mut trans = Vec::new();
    transitions(&st_kurgal_veil, &unveil_act, &meta_hc, &lord_pools, &mut pb1, &mut pb2, &mut trans);
    assert!(
        !trans.is_empty()
            && trans.iter().all(|(_, ns)| {
                (0..(ns.len as usize))
                    .filter(|&i| mod_side(ns.mods[i]) == 1)
                    .all(|i| mod_fam(ns.mods[i]) == FAM_DEAD_S)
            }),
        "100%-dead Kurgal Suffix pool MUST NOT be diluted with regular AttackSpeed/ProjSkills mods: {trans:?}"
    );

    // Unveil an Amanamu Suffix veil -> picks Grenades activate 2nd time (BowProjDmg) OVER Spirit Res Eff (Desec_CB)!
    let st_amanamu_veil = CraftState::from_slice(&[
        pack_mod(0, FAM_FLAT_ELE, 2, 74, 150, 0),
        pack_mod(1, FAM_LORD_AMANAMU_VEIL, 0, 65, 0, FLG_DESEC | FLG_VEILED),
    ]);
    transitions(&st_amanamu_veil, &unveil_act, &meta_hc, &lord_pools, &mut pb1, &mut pb2, &mut trans);
    assert!(
        !trans.is_empty()
            && trans.iter().all(|(_, ns)| {
                (0..(ns.len as usize))
                    .any(|i| mod_side(ns.mods[i]) == 1 && mod_fam(ns.mods[i]) == FAM_BOW_PROJ_DMG)
            }),
        "Amanamu Suffix on Crossbow must prefer Grenade double-detonation over Spirit Res Eff: {trans:?}"
    );

    // 4. On Honour Core (synthetic GBDT rewarding DPS + ProjSkills + BowProjDmg), Kurgal Suffix
    //    MUST NOT outrank Prefix Desecration / targeted Sanguine Iron!
    let xbow_stumps = [
        Stump { feat: 0, thr: 420.0, left_v: 0.0, right_v: 0.90 },
        Stump { feat: 16, thr: 4.5, left_v: 0.0, right_v: 1.40 },
        Stump { feat: 21, thr: 40.0, left_v: 0.0, right_v: 0.80 },
    ];
    let g_bytes = build_synthetic_poe2tr02(&[(SLOT_CROSSBOW as u32, 0.20, 0.30, &xbow_stumps)]);
    let g_bank = GbdtBank::load_from_bytes(&g_bytes).expect("synthetic crossbow gbdt");
    let mut synth_eng = CraftSolverEngine::from_parts(Some(g_bank), lord_pdb, pr.clone());
    let synth_rep = synth_eng
        .solve_item(honour_core_3p3s, 3, false)
        .expect("solve synthetic honour core");
    let synth_top = synth_rep.ranked_lines.first().expect("non-empty ranked_lines");
    assert!(
        !synth_top.action.contains("Kurgal Suffix"),
        "Kurgal Suffix must NOT win #1 on Honour Core (synthetic), got: {} (EV {:.2}d)",
        synth_top.action,
        synth_top.ev_d
    );

    // 5. On live artifacts (`eval_trees_1_0.bin` + `poe2db_1_0.json`), verify Honour Core 3P/3S:
    //    `Omen of the Blackblooded` (Kurgal Suffix) MUST NOT outrank Prefix Desecration / Sanguine Iron!
    if let Some((gp, dp)) = find_live_artifacts() {
        let mut live_eng = CraftSolverEngine::load_optional(Some(&gp), Some(&dp));
        live_eng.set_prices(pr);
        let live_rep = live_eng
            .solve_item(honour_core_3p3s, DEFAULT_SOLVE_DEPTH, false)
            .expect("solve live honour core");
        let kurgal_pos = live_rep
            .ranked_lines
            .iter()
            .position(|m| m.action.contains("Kurgal Suffix"));
        let best_prefix_or_sanguine_pos = live_rep.ranked_lines.iter().position(|m| {
            m.action.contains("Prefix Desecration")
                || m.action.contains("Desecrate Prefix")
                || m.action.contains("Sanguine Iron")
        });
        if let (Some(kp), Some(bp)) = (kurgal_pos, best_prefix_or_sanguine_pos) {
            assert!(
                bp < kp,
                "On Honour Core (live), Prefix Desecration / Sanguine Iron (rank #{}) must outrank Kurgal Suffix (rank #{}): top={:?}",
                bp + 1,
                kp + 1,
                live_rep.ranked_lines.iter().take(5).map(|m| (&m.action, m.ev_d)).collect::<Vec<_>>()
            );
        }
        assert!(
            !live_rep
                .ranked_lines
                .first()
                .is_some_and(|m| m.action.contains("Kurgal Suffix")),
            "Kurgal Suffix must NEVER be #1 on Honour Core (live): {:?}",
            live_rep.ranked_lines.first()
        );
    }
}

#[test]
fn inv_19_es_cliff_breakpoint_tip_q21_q22_perfect_iron_and_never_q29_to_q30() {
    let pdb = build_redblue_poe2db();
    let bank = build_redblue_gbdt();
    let pr = SolverPrices::test_fixture();
    let mut eng = CraftSolverEngine::from_parts(Some(bank), pdb, pr);

    // 1. Brimstone Knuckle: Sirenscale Gloves (base ES 54) + 49 flat ES = 103, +86% ES + 56% Horror 2x Greater Iron = 142%
    //    Q20: round(103 * 2.42 * 1.20) = 299 ES -> Q21: round(103 * 2.42 * 1.21) = 302 ES (crosses 300+ ES cliff!)
    let brimstone_knuckle = "\
Item Class: Gloves
Rarity: Rare
Brimstone Knuckle
Sirenscale Gloves
--------
Quality: +20% (augmented)
Energy Shield: 299 (augmented)
--------
Sockets: S S
--------
Item Level: 82
--------
{ Prefix Modifier \"Glimmering\" (Tier: 2) — Energy Shield }
+49 to maximum Energy Shield
{ Prefix Modifier \"Unassailable\" (Tier: 1) — Energy Shield }
86% increased Energy Shield
{ Suffix Modifier \"of the Tempest\" (Tier: 1) — Elemental, Lightning, Resistance }
+43% to Lightning Resistance
{ Crafted Suffix Modifier \"of the Essence\" (Tier: 1) }
60% increased effect of Socketed Augment Items";

    let rep_bk = eng
        .solve_item(brimstone_knuckle, 1, false)
        .expect("solve Brimstone Knuckle");
    assert_eq!(rep_bk.projected_es_greater, 299);
    let bk_tip = rep_bk
        .warnings
        .iter()
        .find(|w| w.starts_with("ES CLIFF TIP:"))
        .expect("Brimstone Knuckle (299 -> 302 ES) must emit ES CLIFF TIP");
    assert!(
        bk_tip.contains("300+") && bk_tip.contains("299 -> 302 ES"),
        "Brimstone Knuckle ES CLIFF TIP mismatch: {bk_tip}"
    );

    // 2. Miracle Grip: Sirenscale Gloves (base ES 54) + 75 flat ES = 129, +102% ES + 56% Horror 2x Greater Iron = 158%
    //    Q20: round(129 * 2.58 * 1.20) = 399 ES -> Q21: round(129 * 2.58 * 1.21) = 403 ES (crosses 400+ ES cliff!)
    let miracle_grip = "\
Item Class: Gloves
Rarity: Rare
Miracle Grip
Sirenscale Gloves
--------
Quality: +20% (augmented)
Energy Shield: 399 (augmented)
--------
Sockets: S S
--------
Item Level: 82
--------
{ Prefix Modifier \"Dazzling\" (Tier: 1) — Energy Shield }
+75 to maximum Energy Shield
{ Prefix Modifier \"Unassailable\" (Tier: 1) — Energy Shield }
70% increased Energy Shield
{ Prefix Modifier \"Seraphim's\" (Tier: 1) — Energy Shield }
32% increased Energy Shield
+25 to Stun Threshold
{ Suffix Modifier \"of the Tempest\" (Tier: 1) — Elemental, Lightning, Resistance }
+43% to Lightning Resistance
{ Crafted Suffix Modifier \"of the Essence\" (Tier: 1) }
60% increased effect of Socketed Augment Items";

    let rep_mg = eng
        .solve_item(miracle_grip, 1, false)
        .expect("solve Miracle Grip");
    assert_eq!(rep_mg.projected_es_greater, 399);
    let mg_tip = rep_mg
        .warnings
        .iter()
        .find(|w| w.starts_with("ES CLIFF TIP:"))
        .expect("Miracle Grip (399 -> 403 ES) must emit ES CLIFF TIP");
    assert!(
        mg_tip.contains("400+") && mg_tip.contains("399 -> 403 ES"),
        "Miracle Grip ES CLIFF TIP mismatch: {mg_tip}"
    );

    // 3. Q29% item sitting at 399 ES MUST NEVER emit an ES CLIFF TIP (pushing Q29 -> Q30 is risky!)
    let q29_gloves = "\
Item Class: Gloves
Rarity: Rare
Risky Grip
Sirenscale Gloves
--------
Quality: +29% (augmented)
Energy Shield: 399 (augmented)
--------
Sockets: S S
--------
Item Level: 82
--------
{ Prefix Modifier \"Dazzling\" (Tier: 1) — Energy Shield }
+61 to maximum Energy Shield
{ Prefix Modifier \"Unassailable\" (Tier: 1) — Energy Shield }
84% increased Energy Shield
{ Suffix Modifier \"of the Tempest\" (Tier: 1) — Elemental, Lightning, Resistance }
+43% to Lightning Resistance
{ Crafted Suffix Modifier \"of the Essence\" (Tier: 1) }
60% increased effect of Socketed Augment Items";

    let rep_q29 = eng
        .solve_item(q29_gloves, 1, false)
        .expect("solve Q29 gloves");
    assert_eq!(rep_q29.quality, 29);
    assert!(
        !rep_q29.warnings.iter().any(|w| w.starts_with("ES CLIFF TIP:")),
        "Q29% item must NEVER suggest pushing Q29 -> Q30%: {:?}",
        rep_q29.warnings
    );

    // 4. High-value (>= 25d) item where Q22% Greater Iron falls short of 400 ES, but Q22% + 2x Perfect Iron crosses 400+ ES
    let (st_hi, meta_hi) = {
        let p = parse_poe2_item(
            "\
Item Class: Gloves
Rarity: Rare
Aether Clasp
Sirenscale Gloves
--------
Quality: +20% (augmented)
Energy Shield: 390 (augmented)
--------
Sockets: S S
--------
Item Level: 82
--------
{ Prefix Modifier \"Dazzling\" (Tier: 1) — Energy Shield }
+75 to maximum Energy Shield
{ Prefix Modifier \"Unassailable\" (Tier: 1) — Energy Shield }
96% increased Energy Shield
{ Crafted Suffix Modifier \"of the Essence\" (Tier: 1) }
60% increased effect of Socketed Augment Items",
            &Poe2Db::empty(),
        )
        .unwrap();
        state_from_parsed(&p)
    };
    let es_hi_g = projected_es(&st_hi, &meta_hi, false);
    assert_eq!(es_hi_g, 390, "Q20 Greater Iron = round(129 * 2.52 * 1.20) = 390");
    // Q22 Greater Iron = round(129 * 2.52 * 1.22) = 397 (< 400); Q22 Perfect Iron = round(129 * 2.60 * 1.22) = 409 (>= 400!)
    assert!(
        poe2_craft_solver::es_cliff_breakpoint_tip("Gloves (INT)", &st_hi, &meta_hi, es_hi_g, 12.0)
            .is_none(),
        "Sub-25d item must NOT suggest expensive Perfect Iron cliff push"
    );
    let hi_tip = poe2_craft_solver::es_cliff_breakpoint_tip(
        "Gloves (INT)",
        &st_hi,
        &meta_hi,
        es_hi_g,
        30.0,
    )
    .expect(">= 25d item should emit Q22% + 2x Perfect Iron cliff tip");
    assert!(
        hi_tip.contains("Q22%") && hi_tip.contains("2x Perfect Iron") && hi_tip.contains("400+"),
        "Unexpected Perfect Iron cliff tip: {hi_tip}"
    );
}

#[test]
fn inv_20_plain_3line_hybrid_body_parity_and_no_false_merge() {
    const BODY_ALTC: &str = "\
Item Class: Body Armours
Rarity: Rare
Tri Shroud
Assassin Garb
--------
Quality: +20% (augmented)
Evasion Rating: 980 (augmented)
Energy Shield: 310 (augmented)
--------
Sockets: S S S
--------
Item Level: 82
--------
{ Prefix Modifier \"Stalker's\" (Tier: 1) — Evasion, Energy Shield }
+45(40-50) to Evasion Rating
+14(13-15) to maximum Energy Shield
40(39-42)% increased Evasion and Energy Shield
{ Suffix Modifier \"of Tzteosh\" (Tier: 1) — Elemental, Fire, Resistance }
+42(41-45)% to Fire Resistance
{ Suffix Modifier \"of Haast\" (Tier: 1) — Elemental, Cold, Resistance }
+41(41-45)% to Cold Resistance";

    const BODY_PLAIN: &str = "\
Item Class: Body Armours
Rarity: Rare
Tri Shroud
Assassin Garb
--------
Quality: +20% (augmented)
Evasion Rating: 980 (augmented)
Energy Shield: 310 (augmented)
--------
Sockets: S S S
--------
Item Level: 82
--------
+45 to Evasion Rating
+14 to maximum Energy Shield
40% increased Evasion and Energy Shield
+42% to Fire Resistance
+41% to Cold Resistance";

    // Standalone BaseLocalDefences (Banshee's T1) + DefencesPercent (Incorporeal T1) MUST stay 2P/2S!
    const BODY_SEPARATE_2P_PLAIN: &str = "\
Item Class: Body Armours
Rarity: Rare
Tri Shroud
Assassin Garb
--------
Quality: +20% (augmented)
Evasion Rating: 1200 (augmented)
Energy Shield: 410 (augmented)
--------
Sockets: S S S
--------
Item Level: 82
--------
+150 to Evasion Rating
+45 to maximum Energy Shield
105% increased Evasion and Energy Shield
+42% to Fire Resistance
+41% to Cold Resistance";

    let synth_db = Poe2Db::load_from_str(
        r#"{
          "Body Armour (DEX/INT)": {
            "prefix": [
              {"family": "BaseLocalDefences", "tiers": [
                {"ilvl": 75, "weight": 1000, "str": "+(142—161) to Evasion Rating+(43—48) to maximum Energy Shield", "name": "Banshee's"}
              ]},
              {"family": "DefencesPercent", "tiers": [
                {"ilvl": 75, "weight": 1000, "str": "(101—110)% increased Evasion and Energy Shield", "name": "Incorporeal"}
              ]},
              {"family": "BaseLocalDefencesAndDefencePercent", "tiers": [
                {"ilvl": 78, "weight": 1000, "str": "+(40—50) to Evasion Rating+(13—15) to maximum Energy Shield(39—42)% increased Evasion and Energy Shield", "name": "Stalker's"}
              ]}
            ],
            "suffix": [
              {"family": "FireResistance", "tiers": [{"ilvl": 72, "weight": 1000, "str": "+(41—45)% to Fire Resistance", "name": "of Tzteosh"}]},
              {"family": "ColdResistance", "tiers": [{"ilvl": 72, "weight": 1000, "str": "+(41—45)% to Cold Resistance", "name": "of Haast"}]}
            ]
          }
        }"#,
    )
    .expect("load synthetic Body Armour (DEX/INT) poe2db");

    let check_parity = |eng: &mut CraftSolverEngine, tag: &str| {
        let parsed_alt = eng.parse_item(BODY_ALTC).expect("parse altc");
        let parsed_pln = eng.parse_item(BODY_PLAIN).expect("parse plain");
        assert_eq!(parsed_alt.prefixes().len(), 1, "[{tag}] altc prefixes");
        assert_eq!(parsed_alt.suffixes().len(), 2, "[{tag}] altc suffixes");
        assert_eq!(
            parsed_pln.prefixes().len(),
            1,
            "[{tag}] plain 3-line hybrid MUST collapse to 1P"
        );
        assert_eq!(parsed_pln.suffixes().len(), 2, "[{tag}] plain 3-line hybrid suffixes");

        let rep_alt = eng.solve_item(BODY_ALTC, 3, false).expect("solve altc");
        let rep_pln = eng.solve_item(BODY_PLAIN, 3, false).expect("solve plain");
        assert_eq!(rep_alt.slots, rep_pln.slots, "[{tag}] slots parity");
        assert!(
            rep_pln.slots.contains("P=1/3") && rep_pln.slots.contains("S=2/3"),
            "[{tag}] plain 3-line hybrid slots expected P=1/3 S=2/3, got {}",
            rep_pln.slots
        );
        assert!(
            (rep_alt.current_value_d - rep_pln.current_value_d).abs() < 1e-6,
            "[{tag}] current_value_d mismatch: altc={} vs plain={}",
            rep_alt.current_value_d,
            rep_pln.current_value_d
        );
        let top_alt = rep_alt.ranked_lines.first().expect("altc top move");
        let top_pln = rep_pln.ranked_lines.first().expect("plain top move");
        assert!(
            (top_alt.ev_d - top_pln.ev_d).abs() < 1e-6,
            "[{tag}] ev_d mismatch: altc={} vs plain={}",
            top_alt.ev_d,
            top_pln.ev_d
        );
        assert_eq!(
            top_alt.kind, top_pln.kind,
            "[{tag}] verdict kind mismatch: altc={} vs plain={}",
            top_alt.kind, top_pln.kind
        );
        assert_eq!(
            top_alt.action, top_pln.action,
            "[{tag}] verdict action mismatch: altc={} vs plain={}",
            top_alt.action, top_pln.action
        );

        let sep = eng
            .parse_item(BODY_SEPARATE_2P_PLAIN)
            .expect("parse separate 2P");
        assert_eq!(
            sep.prefixes().len(),
            2,
            "[{tag}] standalone Banshee's + Incorporeal MUST stay 2P (never falsely merged!)"
        );
        assert_eq!(sep.suffixes().len(), 2, "[{tag}] separate 2P suffixes");
    };

    let mut synth_eng = CraftSolverEngine::from_parts(
        Some(build_redblue_gbdt()),
        synth_db,
        SolverPrices::test_fixture(),
    );
    check_parity(&mut synth_eng, "synthetic");

    // Also verify empty-db heuristic fallback does not break or false-merge
    let p_empty = parse_poe2_item(BODY_PLAIN, &Poe2Db::empty()).expect("parse plain empty db");
    assert_eq!(p_empty.prefixes().len(), 1);
    assert_eq!(p_empty.suffixes().len(), 2);
    let sep_empty =
        parse_poe2_item(BODY_SEPARATE_2P_PLAIN, &Poe2Db::empty()).expect("parse separate empty db");
    assert_eq!(sep_empty.prefixes().len(), 2);
    assert_eq!(sep_empty.suffixes().len(), 2);

    if let Some((gp, dp)) = find_live_artifacts() {
        let mut live_eng = CraftSolverEngine::load(&gp, &dp).expect("load live engine");
        live_eng.set_prices(SolverPrices::test_fixture());
        check_parity(&mut live_eng, "live");
    }
}

#[test]
fn inv_21_essence_desec_cycle_vile_robe_and_generalized_slots() {
    let synth_db = Poe2Db::load_from_str(
        r#"{
          "_meta": {"version": "inv21-essence-desec-cycle"},
          "Body Armour (INT)": {
            "prefix": [
              {"family": "BaseLocalDefences", "tiers": [
                {"ilvl": 75, "weight": 1000, "weight_known": true, "str": "+(113—130) to maximum Energy Shield", "name": "Resplendent"},
                {"ilvl": 46, "weight": 1000, "weight_known": true, "str": "+(55—68) to maximum Energy Shield", "name": "Pulsing"}
              ]},
              {"family": "DefencesPercent", "tiers": [
                {"ilvl": 75, "weight": 1000, "weight_known": true, "str": "(101—110)% increased Energy Shield", "name": "Unassailable"}
              ]},
              {"family": "BaseLocalDefencesAndDefencePercent", "tiers": [
                {"ilvl": 78, "weight": 1000, "weight_known": true, "str": "+(24—30) to maximum Energy Shield + (39—42)% increased Energy Shield", "name": "Seraphim's"}
              ]},
              {"family": "IncreasedLife", "tiers": [
                {"ilvl": 54, "weight": 4000, "weight_known": true, "str": "+(130—149) to maximum Life", "name": "Vigorous"}
              ]},
              {"family": "IncreasedMana", "tiers": [
                {"ilvl": 44, "weight": 2000, "weight_known": true, "str": "+(70—85) to maximum Mana", "name": "Aqua"}
              ]},
              {"family": "Thorns", "tiers": [
                {"ilvl": 35, "weight": 2000, "weight_known": true, "str": "20 to 30 Physical Thorns damage", "name": "Spiny"}
              ]}
            ],
            "suffix": [
              {"family": "FireResistance", "tiers": [{"ilvl": 72, "weight": 1000, "weight_known": true, "str": "+(41—45)% to Fire Resistance", "name": "of Tzteosh"}]},
              {"family": "ColdResistance", "tiers": [{"ilvl": 72, "weight": 1000, "weight_known": true, "str": "+(41—45)% to Cold Resistance", "name": "of Haast"}]},
              {"family": "Intelligence", "tiers": [{"ilvl": 72, "weight": 1000, "weight_known": true, "str": "+(31—33) to Intelligence", "name": "of the Virtuoso"}]}
            ],
            "desecrated_prefix": [
              {"ilvl": 65, "weight": 1000, "weight_known": true, "family": "DesecLife", "str": "+(30—40) to maximum Life", "lord": ""}
            ],
            "desecrated_suffix": [
              {"ilvl": 65, "weight": 1000, "weight_known": true, "family": "DesecRes", "str": "+(25—30)% to Fire Resistance", "lord": ""}
            ],
            "perfect_essence": [
              {"gen": "prefix", "ilvl": 65, "name": "Perfect Essence of the Body", "family": "MaximumLifeIncreasePercent", "str": "(8—10)% increased maximum Life"},
              {"gen": "prefix", "ilvl": 65, "name": "Perfect Essence of Ruin", "family": "PhysicalDamageTakenAsChaos", "str": "(10—15)% of Physical Damage from Hits taken as Chaos Damage"},
              {"gen": "prefix", "ilvl": 65, "name": "Essence of the Abyss", "family": "EssenceAbyss", "str": "Mark of the Abyssal Lord"},
              {"gen": "suffix", "ilvl": 65, "name": "Expansive Alloy", "family": "PresenceRadius", "str": "(35—50)% increased Presence Area of Effect", "is_alloy": true}
            ]
          },
          "Sceptre": {
            "prefix": [
              {"family": "SpiritPercent", "tiers": [{"ilvl": 75, "weight": 1000, "weight_known": true, "str": "+(50—60) to Spirit", "name": "Commanding"}]},
              {"family": "MinionDamage", "tiers": [{"ilvl": 75, "weight": 1000, "weight_known": true, "str": "(80—95)% increased Spell Damage", "name": "Runic"}]},
              {"family": "IncreasedMana", "tiers": [{"ilvl": 65, "weight": 1000, "weight_known": true, "str": "+(100—120) to maximum Mana", "name": "Zaffre"}]}
            ],
            "suffix": [
              {"family": "Intelligence", "tiers": [{"ilvl": 72, "weight": 1000, "weight_known": true, "str": "+(31—33) to Intelligence", "name": "of the Virtuoso"}]},
              {"family": "CastSpeed", "tiers": [{"ilvl": 72, "weight": 1000, "weight_known": true, "str": "(22—25)% increased Cast Speed", "name": "of Finesse"}]},
              {"family": "MinionSkills", "tiers": [{"ilvl": 78, "weight": 400, "weight_known": true, "str": "+4 to Level of all Minion Skills", "name": "of the Overlord"}]},
              {"family": "LifeRegeneration", "tiers": [{"ilvl": 28, "weight": 3000, "weight_known": true, "str": "(4.0—6.0) Life Regeneration per second", "name": "of the Newt"}]},
              {"family": "LightRadius", "tiers": [{"ilvl": 28, "weight": 3000, "weight_known": true, "str": "15% increased Light Radius", "name": "of Glow"}]}
            ],
            "desecrated_prefix": [
              {"ilvl": 65, "weight": 1000, "weight_known": true, "family": "DesecMana", "str": "+(40—50) to maximum Mana", "lord": ""}
            ],
            "desecrated_suffix": [
              {"ilvl": 65, "weight": 1000, "weight_known": true, "family": "DesecUnholy", "str": "Allies in your Presence gain Unholy Might", "lord": ""},
              {"ilvl": 65, "weight": 2000, "weight_known": true, "family": "DesecDeadS", "str": "10% reduced Attribute Requirements", "lord": ""}
            ],
            "perfect_essence": [
              {"gen": "prefix", "ilvl": 65, "name": "Adaptive Alloy", "family": "MinionGainPuppetMasterOnCommand", "str": "(30—50)% Surpassing Chance to gain a Puppet Master stack", "is_alloy": true},
              {"gen": "suffix", "ilvl": 65, "name": "Perfect Essence of Command", "family": "AuraEffect", "str": "Aura Skills have (15—20)% increased Magnitudes"},
              {"gen": "suffix", "ilvl": 65, "name": "Prismatic Alloy", "family": "MinionDamagingAilments", "str": "Minions have (40—49)% increased Magnitude of Damaging Ailments", "is_alloy": true}
            ]
          },
          "Crossbow": {
            "prefix": [
              {"family": "LocalPhysicalDamagePercent", "tiers": [{"ilvl": 78, "weight": 1000, "weight_known": true, "str": "(155—169)% increased Physical Damage", "name": "Merciless"}]},
              {"family": "LocalAddedPhysicalDamage", "tiers": [{"ilvl": 75, "weight": 1000, "weight_known": true, "str": "Adds (40—55) to (80—95) Physical Damage", "name": "Flaring"}]},
              {"family": "LocalAddedColdDamage", "tiers": [{"ilvl": 75, "weight": 1000, "weight_known": true, "str": "Adds (60—80) to (120—150) Cold Damage", "name": "Glaciated"}]}
            ],
            "suffix": [
              {"family": "CriticalStrikeChance", "tiers": [{"ilvl": 72, "weight": 1000, "weight_known": true, "str": "+(4.0—4.6)% to Critical Hit Chance", "name": "of Incision"}]},
              {"family": "AttackSpeed", "tiers": [{"ilvl": 72, "weight": 1000, "weight_known": true, "str": "(22—25)% increased Attack Speed", "name": "of Celebration"}]},
              {"family": "FireResistance", "tiers": [{"ilvl": 72, "weight": 2000, "weight_known": true, "str": "+(31—35)% to Fire Resistance", "name": "of the Furnace"}]},
              {"family": "ColdResistance", "tiers": [{"ilvl": 72, "weight": 2000, "weight_known": true, "str": "+(31—35)% to Cold Resistance", "name": "of the Yeti"}]},
              {"family": "LightningResistance", "tiers": [{"ilvl": 72, "weight": 2000, "weight_known": true, "str": "+(31—35)% to Lightning Resistance", "name": "of the Storm"}]},
              {"family": "Intelligence", "tiers": [{"ilvl": 72, "weight": 2000, "weight_known": true, "str": "+(25—30) to Intelligence", "name": "of the Genius"}]},
              {"family": "CriticalStrikeMultiplier", "tiers": [{"ilvl": 72, "weight": 2000, "weight_known": true, "str": "+(20—25)% to Critical Damage Bonus", "name": "of Destruction"}]},
              {"family": "LifeRegeneration", "tiers": [{"ilvl": 28, "weight": 4000, "weight_known": true, "str": "(4.0—6.0) Life Regeneration per second", "name": "of the Newt"}]}
            ],
            "desecrated_prefix": [
              {"ilvl": 65, "weight": 1000, "weight_known": true, "family": "DesecAcc", "str": "+(200—250) to Accuracy Rating", "lord": ""}
            ],
            "desecrated_suffix": [
              {"ilvl": 65, "weight": 1000, "weight_known": true, "family": "AmanamuOnslaught", "str": "Gain Onslaught for 4 seconds on Kill", "lord": "Amanamu"},
              {"ilvl": 65, "weight": 2000, "weight_known": true, "family": "AmanamuDead1", "str": "12% reduced Attribute Requirements", "lord": "Amanamu"},
              {"ilvl": 65, "weight": 2000, "weight_known": true, "family": "AmanamuDead2", "str": "15% increased Stun Duration on Enemies", "lord": "Amanamu"},
              {"ilvl": 65, "weight": 2000, "weight_known": true, "family": "AmanamuDead3", "str": "10% increased Light Radius", "lord": "Amanamu"},
              {"ilvl": 65, "weight": 4000, "weight_known": true, "family": "UlamanDead1", "str": "15% increased Light Radius", "lord": "Ulaman"},
              {"ilvl": 65, "weight": 4000, "weight_known": true, "family": "KurgalDead1", "str": "12% reduced Attribute Requirements", "lord": "Kurgal"}
            ],
            "perfect_essence": [
              {"gen": "prefix", "ilvl": 65, "name": "Perfect Essence of Abrasion", "family": "MartialWeaponGainedDamage", "str": "Gain (25—33)% of Damage as Extra Physical Damage"},
              {"gen": "suffix", "ilvl": 65, "name": "Perfect Essence of Haste", "family": "Onslaught", "str": "(20—25)% chance to gain Onslaught on Killing Hits"},
              {"gen": "suffix", "ilvl": 65, "name": "Prismatic Alloy", "family": "AilmentEffect", "str": "(20—30)% increased Magnitude of Ailments", "is_alloy": true}
            ]
          },
          "Claw": {
            "prefix": [{"family": "LocalPhysicalDamagePercent", "tiers": [{"ilvl": 78, "weight": 1000, "weight_known": true, "str": "(155—169)% increased Physical Damage", "name": "Merciless"}]}],
            "suffix": [{"family": "AttackSpeed", "tiers": [{"ilvl": 72, "weight": 1000, "weight_known": true, "str": "(22—25)% increased Attack Speed", "name": "of Celebration"}]}],
            "perfect_essence": []
          },
          "Sapphire Jewel": {
            "prefix": [{"family": "SpellDmg", "tiers": [{"ilvl": 1, "weight": 1000, "weight_known": true, "str": "15% increased Spell Damage", "name": "Arcane"}]}],
            "suffix": [{"family": "CastSpeed", "tiers": [{"ilvl": 1, "weight": 1000, "weight_known": true, "str": "4% increased Cast Speed", "name": "of Casting"}]}],
            "perfect_essence": []
          },
          "Amulet": {
            "prefix": [
              {"family": "Good_Spirit", "tiers": [{"ilvl": 75, "weight": 1000, "weight_known": true, "str": "+(47—50) to Spirit", "name": "Empress'"}]},
              {"family": "BaseLocalDefences", "tiers": [{"ilvl": 65, "weight": 1000, "weight_known": true, "str": "+(60—70) to maximum Energy Shield", "name": "Dazzling"}]},
              {"family": "IncreasedLife", "tiers": [{"ilvl": 54, "weight": 2000, "weight_known": true, "str": "+(100—119) to maximum Life", "name": "Vigorous"}]}
            ],
            "suffix": [
              {"family": "FireResistance", "tiers": [{"ilvl": 72, "weight": 1000, "weight_known": true, "str": "+(41—45)% to Fire Resistance", "name": "of Tzteosh"}]}
            ],
            "desecrated_prefix": [
              {"ilvl": 65, "weight": 1000, "weight_known": true, "family": "DesecResEff", "str": "Spirit Reservation Efficiency of Skills is increased by 10%", "lord": ""}
            ],
            "perfect_essence": [
              {"gen": "prefix", "ilvl": 65, "name": "Perfect Essence of Enhancement", "family": "GlobalDefences", "str": "(25—30)% increased Global Defences"}
            ]
          },
          "Helmet (INT)": {
            "prefix": [
              {"family": "BaseLocalDefences", "tiers": [{"ilvl": 60, "weight": 1000, "weight_known": true, "str": "+(61—73) to maximum Energy Shield", "name": "Dazzling"}]}
            ],
            "suffix": [
              {"family": "FireResistance", "tiers": [{"ilvl": 60, "weight": 1000, "weight_known": true, "str": "+(36—40)% to Fire Resistance", "name": "of Magma"}]}
            ],
            "perfect_essence": [
              {"gen": "prefix", "ilvl": 65, "name": "Essence of the Breach", "family": "BreachOnly", "str": "Fractures a random modifier"},
              {"gen": "prefix", "ilvl": 65, "name": "Essence of the Abyss", "family": "EssenceAbyss", "str": "Mark of the Abyssal Lord"}
            ]
          }
        }"#,
    )
    .expect("load inv21 synthetic poe2db");

    // GBDT pricing (log1p Divine space: `expm1(baseline + sum_stumps)`):
    // - Body Armour: 2x T1 ES (~1150-1320 ES) = ~8d (`ln(9)≈2.2`); 3x T1 ES (>1380 ES w/ Hybrid) = ~48d (`ln(49)≈3.9`)!
    // - Sceptre: base = ~5d (`ln(6)≈1.8`); hitting +4 Minion or Desec Unholy Might = ~44d (`ln(45)≈3.8`)!
    // - Crossbow: base = ~6d (`ln(7)≈1.95`); hitting Amanamu Onslaught (x[27]>=0.5) = ~41d (`ln(42)≈3.74`)!
    let body_stumps = [
        Stump { feat: 0, thr: 1200.0, left_v: 0.0, right_v: 1.70 },
        Stump { feat: 0, thr: 900.0, left_v: 0.0, right_v: 1.50 },
    ];
    let sceptre_stumps = [
        Stump { feat: 14, thr: 3.5, left_v: 0.0, right_v: 2.00 },
        Stump { feat: 27, thr: 0.5, left_v: 0.0, right_v: 1.95 },
    ];
    let xbow_stumps = [
        Stump { feat: 27, thr: 0.5, left_v: 0.0, right_v: 1.80 },
    ];
    let bank = GbdtBank::load_from_bytes(&build_synthetic_poe2tr02(&[
        (SLOT_BODY as u32, 0.50, 0.70, &body_stumps),
        (SLOT_SCEPTRE as u32, 1.50, 1.80, &sceptre_stumps),
        (SLOT_CROSSBOW as u32, 1.65, 1.95, &xbow_stumps),
    ]))
    .expect("load inv21 synthetic GBDT");

    let pr = SolverPrices::test_fixture();
    let mut eng = CraftSolverEngine::from_parts(Some(bank), synth_db.clone(), pr.clone());

    // 1. 3S Q26 Vile Robe: 2 Frac T1 ES + 1 Failed Desec Prefix + 3 Good Suffixes -> ESSENCE_DESEC_CYCLE_P!
    const VILE_ROBE_MID_CYCLE: &str = "\
Item Class: Body Armours
Rarity: Rare
Bramble Shroud
Vile Robe
--------
Quality: +26% (augmented)
Energy Shield: 1120 (augmented)
--------
Sockets: S S S
--------
Item Level: 82
--------
18% increased Armour, Evasion and Energy Shield (rune)
18% increased Armour, Evasion and Energy Shield (rune)
18% increased Armour, Evasion and Energy Shield (rune)
--------
{ Fractured Prefix Modifier \"Resplendent\" (Tier: 1) — Defences, Energy Shield }
+128(113-130) to maximum Energy Shield
{ Fractured Prefix Modifier \"Unassailable\" (Tier: 1) — Defences, Energy Shield }
109(101-110)% increased Energy Shield
{ Desecrated Prefix Modifier \"DesecLife\" (Tier: 3) — Life }
+35(30-40) to maximum Life
{ Suffix Modifier \"of Tzteosh\" (Tier: 1) — Elemental, Fire, Resistance }
+44(41-45)% to Fire Resistance
{ Suffix Modifier \"of Haast\" (Tier: 1) — Elemental, Cold, Resistance }
+43(41-45)% to Cold Resistance
{ Suffix Modifier \"of the Virtuoso\" (Tier: 1) — Attribute }
+32(31-33) to Intelligence
--------
Fractured Item";

    let rep_vr = eng
        .solve_item(VILE_ROBE_MID_CYCLE, DEFAULT_SOLVE_DEPTH, false)
        .expect("solve 3S Q26 Vile Robe mid-cycle");
    let top_vr = rep_vr.ranked_lines.first().expect("Vile Robe top move");
    assert_eq!(
        top_vr.kind, "ESSENCE_DESEC_CYCLE_P",
        "3S Q26 Vile Robe mid-cycle MUST recommend ESSENCE_DESEC_CYCLE_P #1, got: {:?}",
        rep_vr
            .ranked_lines
            .iter()
            .take(5)
            .map(|m| (&m.kind, &m.action, m.ev_d))
            .collect::<Vec<_>>()
    );
    assert!(
        top_vr.action.contains("Perfect Essence of the Body")
            && top_vr.action.contains("Sinistral Necromancy")
            && top_vr.action.contains("Preserved Rib"),
        "Vile Robe cycle action must name cheapest scrubber + Sinistral Necro + Preserved Rib, got: {}",
        top_vr.action
    );
    assert!(
        top_vr.short_name.contains("Perf. Body") && top_vr.short_name.contains("S.Necro"),
        "Vile Robe cycle short_name mismatch: {}",
        top_vr.short_name
    );
    assert_eq!(
        top_vr.target_slot_id, "P2",
        "Vile Robe cycle must target the lone unfractured Prefix P2, got: {}",
        top_vr.target_slot_id
    );
    assert!(
        top_vr.outcomes.iter().any(|o| o.label.starts_with("Keep:"))
            && top_vr.outcomes.iter().any(|o| o.label.starts_with("Miss")),
        "Vile Robe cycle must expose Keep-List + Miss repeat outcomes: {:?}",
        top_vr.outcomes
    );
    if let Some(ol) = rep_vr.ranked_lines.iter().find(|m| m.kind == "OMEN_LIGHT") {
        assert!(
            top_vr.ev_d > ol.ev_d + 5.0,
            "Essence Cycle EV ({:.2}d) must crush Omen of Light ({:.2}d)!",
            top_vr.ev_d,
            ol.ev_d
        );
    }
    if let Some(sa) = rep_vr.ranked_lines.iter().find(|m| m.kind == "ANNUL_P") {
        assert!(
            top_vr.ev_d > sa.ev_d + 2.0,
            "Essence Cycle EV ({:.2}d) must beat Sinistral Annul ({:.2}d)!",
            top_vr.ev_d,
            sa.ev_d
        );
    }

    // 2. Sceptre: 3 Good Prefixes + 2 Frac Suffixes + 1 Failed Desec Suffix -> ESSENCE_DESEC_CYCLE_S!
    const SCEPTRE_MID_CYCLE: &str = "\
Item Class: Sceptres
Rarity: Rare
Blight Baton
Rattling Sceptre
--------
Quality: +20% (augmented)
--------
Item Level: 82
--------
{ Prefix Modifier \"Commanding\" (Tier: 1) }
+58(50-60) to Spirit
{ Prefix Modifier \"Runic\" (Tier: 1) }
92(80-95)% increased Spell Damage
{ Prefix Modifier \"Zaffre\" (Tier: 1) }
+115(100-120) to maximum Mana
{ Fractured Suffix Modifier \"of the Virtuoso\" (Tier: 1) — Attribute }
+33(31-33) to Intelligence
{ Fractured Suffix Modifier \"of Finesse\" (Tier: 1) — Caster, Speed }
24(22-25)% increased Cast Speed
{ Desecrated Suffix Modifier \"DesecDeadS\" (Tier: 3) }
10% reduced Attribute Requirements
--------
Fractured Item";

    let rep_sc = eng
        .solve_item(SCEPTRE_MID_CYCLE, DEFAULT_SOLVE_DEPTH, false)
        .expect("solve Sceptre mid-cycle");
    let top_sc = rep_sc.ranked_lines.first().expect("Sceptre top move");
    assert_eq!(
        top_sc.kind, "ESSENCE_DESEC_CYCLE_S",
        "Sceptre mid-cycle MUST recommend ESSENCE_DESEC_CYCLE_S #1, got: {:?}",
        rep_sc
            .ranked_lines
            .iter()
            .take(5)
            .map(|m| (&m.kind, &m.action, m.ev_d))
            .collect::<Vec<_>>()
    );
    assert!(
        top_sc.action.contains("Perfect Essence of Command")
            && top_sc.action.contains("Dextral Necromancy")
            && top_sc.action.contains("Preserved Jawbone"),
        "Sceptre cycle must use Perf. Command + Dextral Necromancy + Preserved Jawbone, got: {}",
        top_sc.action
    );
    assert_eq!(
        top_sc.target_slot_id, "S2",
        "Sceptre cycle must target lone unfractured Suffix S2, got: {}",
        top_sc.target_slot_id
    );

    // 3. Crossbow: 3 Good Prefixes + 2 Frac Suffixes + 1 Failed Desec Suffix -> ESSENCE_DESEC_CYCLE_S + Omen of the Liege!
    const XBOW_MID_CYCLE: &str = "\
Item Class: Crossbows
Rarity: Rare
Dread Volley
Siege Crossbow
--------
Quality: +20% (augmented)
Physical Damage: 240-410 (augmented)
--------
Item Level: 82
--------
{ Prefix Modifier \"Merciless\" (Tier: 1) — Physical, Attack }
165(155-169)% increased Physical Damage
{ Prefix Modifier \"Flaring\" (Tier: 1) — Physical, Attack }
Adds 48(40-55) to 90(80-95) Physical Damage
{ Prefix Modifier \"Glaciated\" (Tier: 1) — Cold, Attack }
Adds 72(60-80) to 140(120-150) Cold Damage
{ Fractured Suffix Modifier \"of Incision\" (Tier: 1) — Critical }
+4.5(4.0-4.6)% to Critical Hit Chance
{ Fractured Suffix Modifier \"of Celebration\" (Tier: 1) — Attack, Speed }
24(22-25)% increased Attack Speed
{ Desecrated Suffix Modifier \"UlamanDead\" (Tier: 3) }
15% increased Light Radius
--------
Fractured Item";

    let rep_xb = eng
        .solve_item(XBOW_MID_CYCLE, DEFAULT_SOLVE_DEPTH, false)
        .expect("solve Crossbow mid-cycle");
    let top_xb = rep_xb.ranked_lines.first().expect("Crossbow top move");
    assert_eq!(
        top_xb.kind, "ESSENCE_DESEC_CYCLE_S",
        "Crossbow mid-cycle MUST recommend ESSENCE_DESEC_CYCLE_S #1, got: {:?}",
        rep_xb
            .ranked_lines
            .iter()
            .take(5)
            .map(|m| (&m.kind, &m.action, m.ev_d))
            .collect::<Vec<_>>()
    );
    assert!(
        top_xb.action.contains("Omen of the Liege")
            && top_xb.action.contains("Dextral Necromancy")
            && top_xb.action.contains("Preserved Jawbone"),
        "Crossbow cycle must discover Omen of the Liege + Dextral Necromancy + Preserved Jawbone, got: {}",
        top_xb.action
    );
    assert!(
        top_xb.short_name.contains("Liege") && top_xb.short_name.contains("D.Necro"),
        "Crossbow cycle short_name should mention D.Necro + Liege, got: {}",
        top_xb.short_name
    );

    // 4. Legality blocks & Lament Amulet 2/2 Prefix check
    let mut acts = Vec::new();
    let (body_pools, _) = synth_db.build_mod_pools("Body Armour (INT)", 82);
    let body_meta = ItemMeta {
        slot_id: SLOT_BODY,
        ilvl: 82,
        base_es: 280,
        sockets: 3,
        fractured_item: true,
        ..ItemMeta::default()
    };

    // 4a. Opposite side has Crafted mod -> BLOCKED!
    let opp_crafted = CraftState::from_slice(&[
        pack_mod(0, FAM_FLAT_ES, 1, 75, 128, FLG_FRAC),
        pack_mod(0, FAM_PCT_ES, 1, 75, 109, FLG_FRAC),
        pack_mod(0, FAM_GOOD_LIFE, 3, 65, 35, FLG_DESEC),
        pack_mod(1, FAM_GOOD_RES_T1, 1, 72, 44, FLG_CRAFTED),
        pack_mod(1, FAM_GOOD_RES_T1, 1, 72, 43, 0),
        pack_mod(1, FAM_GOOD_INT, 1, 72, 32, 0),
    ]);
    legal_actions_with_pools(&opp_crafted, &body_meta, &pr, Some(&body_pools), &mut acts);
    assert!(
        !acts.iter().any(|a| matches!(a.kind, ACT_ESSENCE_DESEC_CYCLE_P | ACT_ESSENCE_DESEC_CYCLE_S)),
        "Cycle MUST be blocked when opposite side has a Crafted mod!"
    );

    // 4b. Opposite side has Desecrated mod -> BLOCKED!
    let opp_desec = CraftState::from_slice(&[
        pack_mod(0, FAM_FLAT_ES, 1, 75, 128, FLG_FRAC),
        pack_mod(0, FAM_PCT_ES, 1, 75, 109, FLG_FRAC),
        pack_mod(0, FAM_GOOD_LIFE, 3, 54, 135, 0),
        pack_mod(1, FAM_GOOD_RES_T1, 1, 72, 44, FLG_DESEC),
        pack_mod(1, FAM_GOOD_RES_T1, 1, 72, 43, 0),
        pack_mod(1, FAM_GOOD_INT, 1, 72, 32, 0),
    ]);
    legal_actions_with_pools(&opp_desec, &body_meta, &pr, Some(&body_pools), &mut acts);
    assert!(
        !acts.iter().any(|a| matches!(a.kind, ACT_ESSENCE_DESEC_CYCLE_P | ACT_ESSENCE_DESEC_CYCLE_S)),
        "Cycle MUST be blocked when opposite side has a Desecrated mod!"
    );

    // 4c. Blocked on Claws and Jewels!
    for (sk, sid, st_case) in [
        (
            "Claw",
            SLOT_SWORD,
            CraftState::from_slice(&[
                pack_mod(0, FAM_PHYS_PCT, 1, 78, 165, FLG_FRAC),
                pack_mod(0, FAM_FLAT_ATK, 1, 75, 50, FLG_FRAC),
                pack_mod(0, FAM_DEAD_P, 3, 65, 0, FLG_DESEC),
            ]),
        ),
        (
            "Sapphire Jewel",
            SLOT_JEWEL,
            CraftState::from_slice(&[
                pack_mod(0, FAM_SPELL_DMG, 1, 1, 15, FLG_FRAC),
                pack_mod(0, FAM_DEAD_P, 3, 1, 0, FLG_DESEC),
            ]),
        ),
    ] {
        let (pools, _) = synth_db.build_mod_pools(sk, 82);
        let meta = ItemMeta {
            slot_id: sid,
            ilvl: 82,
            fractured_item: true,
            ..ItemMeta::default()
        };
        legal_actions_with_pools(&st_case, &meta, &pr, Some(&pools), &mut acts);
        assert!(
            !acts.iter().any(|a| matches!(a.kind, ACT_ESSENCE_DESEC_CYCLE_P | ACT_ESSENCE_DESEC_CYCLE_S)),
            "Cycle MUST be blocked on {sk}!"
        );
    }

    // 4d. Blocked if Essence of the Breach / Abyss are the ONLY essences on that side!
    let (helm_pools, _) = synth_db.build_mod_pools("Helmet (INT)", 82);
    assert!(
        helm_pools.caps.cycle_essences[0].is_empty(),
        "Essence of the Breach & Essence of the Abyss MUST be excluded from cycle_essences!"
    );
    let helm_meta = ItemMeta {
        slot_id: SLOT_HELMET,
        ilvl: 82,
        fractured_item: true,
        ..ItemMeta::default()
    };
    let helm_2frac = CraftState::from_slice(&[
        pack_mod(0, FAM_FLAT_ES, 1, 60, 70, FLG_FRAC),
        pack_mod(0, FAM_PCT_ES, 1, 65, 95, FLG_FRAC),
        pack_mod(0, FAM_DEAD_P, 3, 65, 0, FLG_DESEC),
    ]);
    legal_actions_with_pools(&helm_2frac, &helm_meta, &pr, Some(&helm_pools), &mut acts);
    assert!(
        !acts.iter().any(|a| a.kind == ACT_ESSENCE_DESEC_CYCLE_P),
        "Cycle MUST be blocked when Essence of the Breach/Abyss are the only essences!"
    );

    // 4e. Blocked if < max_side - 1 fractured mods (only 1 fractured on 3-Prefix Body Armour)!
    let only_1_frac = CraftState::from_slice(&[
        pack_mod(0, FAM_FLAT_ES, 1, 75, 128, FLG_FRAC),
        pack_mod(0, FAM_PCT_ES, 1, 75, 109, 0),
        pack_mod(0, FAM_GOOD_LIFE, 3, 65, 35, FLG_DESEC),
    ]);
    legal_actions_with_pools(&only_1_frac, &body_meta, &pr, Some(&body_pools), &mut acts);
    assert!(
        !acts.iter().any(|a| a.kind == ACT_ESSENCE_DESEC_CYCLE_P),
        "Cycle MUST be blocked when only 1 of 3 Prefixes is Fractured!"
    );

    // 4f. LEGAL on Lament Amulet (`max_p_override = 2`) with 2/2 Prefixes & 1/2 Fractured!
    let (am_pools, _) = synth_db.build_mod_pools("Amulet", 82);
    let lament_meta = ItemMeta {
        slot_id: SLOT_AMULET,
        ilvl: 82,
        max_p_override: 2,
        fractured_item: true,
        ..ItemMeta::default()
    };
    let lament_st = CraftState::from_slice(&[
        pack_mod(0, FAM_GOOD_SPIRIT, 1, 75, 50, FLG_FRAC),
        pack_mod(0, FAM_GOOD_LIFE, 3, 65, 90, FLG_DESEC),
        pack_mod(1, FAM_GOOD_RES_T1, 1, 72, 44, 0),
    ]);
    legal_actions_with_pools(&lament_st, &lament_meta, &pr, Some(&am_pools), &mut acts);
    assert!(
        acts.iter().any(|a| a.kind == ACT_ESSENCE_DESEC_CYCLE_P),
        "Lament Amulet (2/2 Prefixes, 1/2 Fractured) MUST allow ESSENCE_DESEC_CYCLE_P!"
    );

    // 5. Pre-setup Double-Fracture blocker tech: clean unfractured 3P/3S Vile Robe with 3 mediocre
    //    Prefixes (Life [weight 4000], Mana [weight 2000], T3 Flat ES [weight 1000]) ->
    //    ACT_HIDE_2X_P MUST be emitted AND keep highest-weight blocker (Life) un-veiled as slot #3!
    let clean_3p3s = CraftState::from_slice(&[
        pack_mod(0, FAM_GOOD_LIFE, 2, 54, 140, 0), // idx 0: highest weight blocker (4000)!
        pack_mod(0, FAM_GOOD_MANA, 2, 44, 80, 0),  // idx 1: weight 2000
        pack_mod(0, FAM_FLAT_ES, 3, 46, 62, 0),    // idx 2: T3 mediocre ES (weight 1000)
        pack_mod(1, FAM_GOOD_RES_T1, 1, 72, 44, 0),
        pack_mod(1, FAM_GOOD_RES_T1, 1, 72, 43, 0),
        pack_mod(1, FAM_GOOD_INT, 1, 72, 32, 0),
    ]);
    let clean_meta = ItemMeta {
        fractured_item: false,
        ..body_meta
    };
    legal_actions_with_pools(&clean_3p3s, &clean_meta, &pr, Some(&body_pools), &mut acts);
    let hide2x = acts
        .iter()
        .find(|a| a.kind == ACT_HIDE_2X_P)
        .expect("Clean 3P/3S Vile Robe with 3 mediocre Prefixes MUST emit ACT_HIDE_2X_P!");
    let life_idx = (0..(clean_3p3s.len as usize))
        .find(|&i| mod_fam(clean_3p3s.mods[i]) == FAM_GOOD_LIFE)
        .expect("Life mod index") as i8;
    let i1 = (hide2x.target_idx >> 3) & 7;
    let i2 = hide2x.target_idx & 7;
    assert_ne!(
        i1, life_idx,
        "ACT_HIDE_2X_P must keep highest-weight blocker Life (idx {life_idx}) un-veiled as slot #3, got ({i1}, {i2})"
    );
    assert_ne!(
        i2, life_idx,
        "ACT_HIDE_2X_P must keep highest-weight blocker Life (idx {life_idx}) un-veiled as slot #3, got ({i1}, {i2})"
    );

    // 6. Live artifact check across slots if poe2db_1_0.json is present
    if let Some((gp, dp)) = find_live_artifacts() {
        let live_db = Poe2Db::load_from_file(&dp).expect("load live poe2db");
        let (live_vr_pools, _) = live_db.build_mod_pools("Body Armour (INT)", 82);
        assert!(
            live_vr_pools
                .caps
                .cycle_essences[0]
                .iter()
                .any(|e| e.name == "Perfect Essence of the Body"),
            "Live Body Armour (INT) must retain Perfect Essence of the Body in cycle_essences[0]"
        );
        let (live_sc_pools, _) = live_db.build_mod_pools("Sceptre", 82);
        assert!(
            live_sc_pools
                .caps
                .cycle_essences[1]
                .iter()
                .any(|e| e.name == "Perfect Essence of Command"),
            "Live Sceptre must retain Perfect Essence of Command in cycle_essences[1]"
        );
        let (live_claw_pools, _) = live_db.build_mod_pools("Claw", 82);
        assert!(
            live_claw_pools.caps.cycle_essences[0].is_empty()
                && live_claw_pools.caps.cycle_essences[1].is_empty(),
            "Live Claw must have empty cycle_essences"
        );

        // Live Tempest Refuge Focus: 3 mediocre Prefixes (T3 ES, T2 Hyb ES/Mana, T2 +146 Mana)
        // must emit ACT_HIDE_2X_P targeting P0 + P1 and keeping high-weight +146 Mana as slot #3 blocker!
        const TEMPEST_REFUGE: &str = "\
Item Class: Foci
Rarity: Rare
Tempest Refuge
Tasalian Focus
--------
Quality: +20% (augmented)
Energy Shield: 211 (augmented)
--------
Sockets: S
--------
Item Level: 82
--------
{ Prefix Modifier \"Pulsing\" (Tier: 3) — Defences, Energy Shield }
+63(61-73) to maximum Energy Shield
{ Prefix Modifier \"Seraphim's\" (Tier: 2) — Defences, Energy Shield, Mana }
37(33-38)% increased Energy Shield
+32(27-32) to maximum Mana
{ Prefix Modifier \"Zaffre\" (Tier: 2) — Mana }
+146(125-149) to maximum Mana
{ Suffix Modifier \"of the Storm\" (Tier: 4) — Elemental, Lightning, Resistance }
+27(26-30)% to Lightning Resistance
{ Suffix Modifier \"of Legerdemain\" (Tier: 2) — Caster, Speed }
24(22-24)% increased Cast Speed
{ Suffix Modifier \"of Tzteosh\" (Tier: 1) — Elemental, Fire, Resistance }
+44(41-45)% to Fire Resistance";
        let mut live_eng = CraftSolverEngine::load(&gp, &dp).expect("load live engine");
        live_eng.set_prices(pr);
        let tr_rep = live_eng
            .solve_item(TEMPEST_REFUGE, DEFAULT_SOLVE_DEPTH, false)
            .expect("solve live Tempest Refuge");
        let hide2x_tr = tr_rep
            .ranked_lines
            .iter()
            .find(|m| m.kind == "HIDE_2X_P")
            .expect("Tempest Refuge must emit HIDE_2X_P double-fracture setup");
        assert_eq!(
            hide2x_tr.target_slot_id, "P0+P1",
            "Tempest Refuge HIDE_2X_P must target P0+P1 (keeping +146 Mana as blocker), got {}",
            hide2x_tr.target_slot_id
        );
    }
}

/// INVARIANT #22 (Stacked 2x Forgemark Blocker-Pair vs Keeper-Pair Expectimax + True poe2db Desecrated Weights):
/// 1. On a clean 3P/3S Focus (`Dusk Ward`: T2 Hyb ES + T4 %ES + T11 +12 Mana), `emit_forgemarks` emits
///    BOTH Pair A (Keeper Pair: keep T2 Hyb ES) AND Pair B (Cycle-Blocker Pair: keep T11 Mana), and
///    Expectimax + visual target propagation MUST pick `P0+P1` (keeping `+12 Mana` un-veiled as the
///    11,000-weight pool blocker — NEVER `P2+P1` / `+12 Mana + 62% ES`!).
/// 2. During `ForgemarkStacked2` reveal of Pair B (`P0+P1`), `FAM_GOOD_MANA` MUST be strictly in
///    `prefix_blocked_mask()` (0% probability of rolling/fracturing Mana in any outcome!).
/// 3. On `Dread Core` (`Desolate Crossbow`: T1 Cold + T5 Phys + T5 Light), `HIDE_2X_P` MUST target
///    `P1+P2` (`T5 Phys + T5 Light`) and keep `P0 (T1 Cold)` at 0% risk!
/// 4. Post-reveal bricked Foci (`Dusk Ward` `[F,T5] +42 ES / [F,T3] 78% ES` and `Doom Chant`
///    `[F,T3] +109 Mana / [F,T1] 98% ES`) MUST NOT emit bogus negative-`V_loop` / low-ROI
///    `ESSENCE_DESEC_CYCLE_P` recommendations, and any 2/3-fractured `RIB_P` MUST highlight the
///    exact lone unfractured slot `P2` (never `RAND_P`)!
#[test]
fn inv_22_stacked_forgemark_blocker_pair_vs_keeper_pair() {
    use poe2_craft_solver::solver::{
        ACT_HIDE_2X_P, DEFAULT_SOLVE_DEPTH, SolverPrices, legal_actions_with_pools, transitions,
    };
    use poe2_craft_solver::state::{
        FAM_FLAT_ELE, FAM_GOOD_MANA, FLG_FRAC, mod_fam, mod_flags, mod_side, mod_tier,
    };

    const DUSK_WARD_CLEAN: &str = "\
Item Class: Foci
Rarity: Rare
Dusk Ward
Druidic Focus
--------
Energy Shield: 122 (augmented)
--------
Sockets: S
--------
Item Level: 81
--------
{ Prefix Modifier \"Seraphim's\" (Tier: 2) — Defences, Energy Shield, Mana }
34(33-38)% increased Energy Shield
+28(27-32) to maximum Mana
{ Prefix Modifier \"Unfaltering\" (Tier: 4) — Defences, Energy Shield }
62(56-67)% increased Energy Shield
{ Prefix Modifier \"Beryl\" (Tier: 11) — Mana }
+12(10-14) to maximum Mana
{ Suffix Modifier \"of the Penguin\" (Tier: 4) — Elemental, Cold, Resistance }
+29(26-30)% to Cold Resistance
{ Suffix Modifier \"of the Furnace\" (Tier: 3) — Elemental, Fire, Resistance }
+33(31-35)% to Fire Resistance
{ Suffix Modifier \"of Finesse\" (Tier: 1) — Caster, Speed }
27(25-27)% increased Cast Speed";

    const DUSK_WARD_BRICKED: &str = "\
Item Class: Foci
Rarity: Rare
Dusk Ward
Druidic Focus
--------
Energy Shield: 220 (augmented)
--------
Sockets: S
--------
Item Level: 81
--------
{ Fractured Prefix Modifier \"Shining\" (Tier: 5) — Defences, Energy Shield }
+42(42-47) to maximum Energy Shield
{ Fractured Prefix Modifier \"Dazzling\" (Tier: 3) — Defences, Energy Shield }
78(68-79)% increased Energy Shield
{ Prefix Modifier \"Seraphim's\" (Tier: 2) — Defences, Energy Shield, Mana }
34(33-38)% increased Energy Shield
+28(27-32) to maximum Mana
{ Suffix Modifier \"of the Penguin\" (Tier: 4) — Elemental, Cold, Resistance }
+29(26-30)% to Cold Resistance
{ Suffix Modifier \"of the Furnace\" (Tier: 3) — Elemental, Fire, Resistance }
+33(31-35)% to Fire Resistance
{ Suffix Modifier \"of Finesse\" (Tier: 1) — Caster, Speed }
27(25-27)% increased Cast Speed
--------
Fractured Item";

    const DOOM_CHANT_BRICKED: &str = "\
Item Class: Foci
Rarity: Rare
Doom Chant
Sacred Focus
--------
Energy Shield: 291 (augmented)
--------
Sockets: S
--------
Item Level: 82
--------
{ Fractured Prefix Modifier \"Cobalt\" (Tier: 3) — Mana }
+109(105-124) to maximum Mana
{ Fractured Prefix Modifier \"Unassailable\" (Tier: 1) — Defences, Energy Shield }
98(92-100)% increased Energy Shield
{ Prefix Modifier \"Pulsing\" (Tier: 3) — Defences, Energy Shield }
+66(61-73) to maximum Energy Shield
{ Suffix Modifier \"of the Furnace\" (Tier: 3) — Elemental, Fire, Resistance }
+31(31-35)% to Fire Resistance
{ Suffix Modifier \"of Haast\" (Tier: 1) — Elemental, Cold, Resistance }
+42(41-45)% to Cold Resistance
{ Suffix Modifier \"of Finesse\" (Tier: 1) — Caster, Speed }
26(25-27)% increased Cast Speed
--------
Fractured Item";

    const DREAD_CORE: &str = "\
Item Class: Crossbows
Rarity: Rare
Dread Core
Desolate Crossbow
--------
Physical Damage: 120-210 (augmented)
Elemental Damage: 111-167 (cold), 5-97 (lightning)
--------
Sockets: S S
--------
Item Level: 82
--------
{ Prefix Modifier \"Entombing\" (Tier: 1) — Elemental, Cold, Attack }
Adds 111(102-114) to 167(154-173) Cold Damage
{ Prefix Modifier \"Tempered\" (Tier: 5) — Physical, Attack }
Adds 19(13-20) to 33(23-34) Physical Damage
{ Prefix Modifier \"Shocking\" (Tier: 5) — Elemental, Lightning, Attack }
Adds 5(1-6) to 97(85-112) Lightning Damage
{ Suffix Modifier \"of the Titan\" (Tier: 2) — Attribute }
+30(28-30) to Strength
{ Suffix Modifier \"of the Marksman\" (Tier: 1) — Gem }
+5 to Level of all Projectile Skills
{ Desecrated Suffix Modifier \"of Demolition\" (Tier: 1) }
Grenades have 16(15-25)% chance to activate a second time";

    // Synthetic Focus + Crossbow DB so this invariant ALWAYS runs in offline CI (zero external file dependency).
    let synth_json = r#"{
      "Focus": {
        "prefix": [
          {"family": "IncreasedMana", "tiers": [
            {"ilvl": 74, "weight": 8000, "weight_known": true, "str": "+(150—164) to maximum Mana"},
            {"ilvl": 35, "weight": 3000, "weight_known": true, "str": "+(50—65) to maximum Mana"}
          ]},
          {"family": "BaseLocalDefences", "tiers": [
            {"ilvl": 75, "weight": 2000, "weight_known": true, "str": "+(81—90) to maximum Energy Shield"},
            {"ilvl": 35, "weight": 2000, "weight_known": true, "str": "+(42—47) to maximum Energy Shield"}
          ]},
          {"family": "DefencesPercent", "tiers": [
            {"ilvl": 75, "weight": 2000, "weight_known": true, "str": "(92—100)% increased Energy Shield"},
            {"ilvl": 35, "weight": 2000, "weight_known": true, "str": "(56—67)% increased Energy Shield"}
          ]},
          {"family": "BaseLocalDefencesAndMana", "tiers": [
            {"ilvl": 72, "weight": 1500, "weight_known": true, "str": "(39—42)% increased Energy Shield+(33—39) to maximum Mana"}
          ]}
        ],
        "suffix": [
          {"family": "FireResistance", "tiers": [{"ilvl": 72, "weight": 1000, "weight_known": true, "str": "+(41—45)% to Fire Resistance"}]},
          {"family": "ColdResistance", "tiers": [{"ilvl": 72, "weight": 1000, "weight_known": true, "str": "+(41—45)% to Cold Resistance"}]},
          {"family": "IncreasedCastSpeed", "tiers": [{"ilvl": 74, "weight": 1000, "weight_known": true, "str": "(25—27)% increased Cast Speed"}]}
        ],
        "desecrated_prefix": [
          {"family": "IncreaseSocketedGemLevel", "ilvl": 65, "weight": 1000, "str": "+1 to Level of all Minion Skills"},
          {"family": "CurseEffectiveness", "ilvl": 65, "weight": 6000, "str": "15% increased Effect of your Curses"}
        ],
        "perfect_essence": [
          {"gen": "prefix", "ilvl": 65, "name": "Sovereign Alloy", "family": "SpellDamage", "str": "(18—22)% increased Spell Damage"}
        ]
      },
      "Crossbow": {
        "prefix": [
          {"family": "LocalAddedColdDamage", "tiers": [{"ilvl": 75, "weight": 1000, "weight_known": true, "str": "Adds (102—114) to (154—173) Cold Damage"}]},
          {"family": "LocalAddedPhysicalDamage", "tiers": [{"ilvl": 75, "weight": 1000, "weight_known": true, "str": "Adds (40—55) to (80—95) Physical Damage"}]},
          {"family": "LocalIncreasedPhysicalDamagePercent", "tiers": [{"ilvl": 75, "weight": 1000, "weight_known": true, "str": "(155—169)% increased Physical Damage"}]}
        ],
        "suffix": [
          {"family": "Strength", "tiers": [{"ilvl": 72, "weight": 1000, "weight_known": true, "str": "+(28—30) to Strength"}]},
          {"family": "ProjectileSkillLevel", "tiers": [{"ilvl": 81, "weight": 500, "weight_known": true, "str": "+5 to Level of all Projectile Skills"}]}
        ]
      }
    }"#;
    let synth_db = Poe2Db::load_from_str(synth_json).expect("parse synth inv_22 db");
    let pr = SolverPrices::test_fixture();

    // 1. Offline verification on Dusk Ward: BOTH Pair A and Pair B emitted; Pair B strictly blocks FAM_GOOD_MANA!
    let parsed_dw = parse_poe2_item(DUSK_WARD_CLEAN, &synth_db).expect("parse Dusk Ward");
    let (st_dw, meta_dw) = state_from_parsed(&parsed_dw);
    let (focus_pools, _) = synth_db.build_mod_pools("Focus", 81);
    let mut acts = Vec::new();
    legal_actions_with_pools(&st_dw, &meta_dw, &pr, Some(&focus_pools), &mut acts);
    let hide2x_acts: Vec<_> = acts
        .iter()
        .copied()
        .filter(|a| a.kind == ACT_HIDE_2X_P && !a.grade_perfect)
        .collect();
    let hide2x_p50_acts: Vec<_> = acts
        .iter()
        .copied()
        .filter(|a| a.kind == ACT_HIDE_2X_P && a.grade_perfect)
        .collect();
    assert_eq!(
        hide2x_acts.len(),
        3,
        "Dusk Ward (T2 Hyb ES + T4 %ES + T11 Mana) MUST emit all 3 C(3,2) Greater pairs (including Keeper Pair A and Blocker Pair B), got {}",
        hide2x_acts.len()
    );
    assert_eq!(
        hide2x_p50_acts.len(),
        3,
        "Dusk Ward at i81 must also emit all 3 C(3,2) Perfect i50+ pairs, got {}",
        hide2x_p50_acts.len()
    );
    let mana_idx = (0..(st_dw.len as usize))
        .find(|&i| mod_fam(st_dw.mods[i]) == FAM_GOOD_MANA)
        .expect("Mana index on Dusk Ward") as i8;
    let pair_b = hide2x_acts
        .iter()
        .copied()
        .find(|a| {
            let i1 = (a.target_idx >> 3) & 7;
            let i2 = a.target_idx & 7;
            i1 != mana_idx && i2 != mana_idx
        })
        .expect("Pair B (keeping Mana blocker un-veiled) MUST be emitted on Dusk Ward");

    // Verify ForgemarkStacked2 pool-blocking on Pair B: FAM_GOOD_MANA is 100% absent from newly fractured mods!
    let mut pbuf = Vec::new();
    let mut pbuf2 = Vec::new();
    let mut trans = Vec::new();
    transitions(&st_dw, &pair_b, &meta_dw, &focus_pools, &mut pbuf, &mut pbuf2, &mut trans);
    assert!(!trans.is_empty(), "Pair B transitions must be non-empty");
    for &(_, ns) in &trans {
        let mut kept_unfrac_mana = false;
        let mut frac_mana = false;
        let mut frac_prefix_cnt = 0usize;
        for i in 0..(ns.len as usize) {
            let m = ns.mods[i];
            if mod_side(m) == 0 {
                if (mod_flags(m) & FLG_FRAC) != 0 {
                    frac_prefix_cnt += 1;
                    if mod_fam(m) == FAM_GOOD_MANA {
                        frac_mana = true;
                    }
                } else if mod_fam(m) == FAM_GOOD_MANA {
                    kept_unfrac_mana = true;
                }
            }
        }
        assert!(
            kept_unfrac_mana,
            "Pair B must keep +12 Max Mana unfractured in slot #3!"
        );
        assert!(
            !frac_mana,
            "Pair B MUST strictly block FAM_GOOD_MANA during 2x Forgemark Reveal (0% fractured Mana)!"
        );
        assert_eq!(frac_prefix_cnt, 2, "Pair B must fracture exactly 2 prefixes");
    }

    // 2. Offline verification on Dread Core: HIDE_2X_P targets P1+P2 (T5 Phys + T5 Light) and NEVER targets T1 Cold!
    let parsed_dc = parse_poe2_item(DREAD_CORE, &synth_db).expect("parse Dread Core");
    let (st_dc, meta_dc) = state_from_parsed(&parsed_dc);
    let (xbow_pools, _) = synth_db.build_mod_pools("Crossbow", 82);
    legal_actions_with_pools(&st_dc, &meta_dc, &pr, Some(&xbow_pools), &mut acts);
    let dc_2x: Vec<_> = acts
        .iter()
        .copied()
        .filter(|a| a.kind == ACT_HIDE_2X_P && !a.grade_perfect)
        .collect();
    let dc_2x_p50: Vec<_> = acts
        .iter()
        .copied()
        .filter(|a| a.kind == ACT_HIDE_2X_P && a.grade_perfect)
        .collect();
    assert_eq!(
        dc_2x.len(),
        1,
        "Dread Core (Desecrated Suffix + non-blocking Flat Ele/Atk) must emit 1 Greater Keeper Pair targeting T5 Phys + T5 Light"
    );
    assert_eq!(
        dc_2x_p50.len(),
        1,
        "Dread Core at i82 must also emit 1 Perfect i50+ Keeper Pair targeting T5 Phys + T5 Light"
    );
    let cold_idx = (0..(st_dc.len as usize))
        .find(|&i| mod_fam(st_dc.mods[i]) == FAM_FLAT_ELE && mod_tier(st_dc.mods[i]) == 1)
        .expect("T1 Cold index on Dread Core") as i8;
    let dc_i1 = (dc_2x[0].target_idx >> 3) & 7;
    let dc_i2 = dc_2x[0].target_idx & 7;
    assert_ne!(dc_i1, cold_idx, "Dread Core HIDE_2X_P must NEVER target T1 Cold!");
    assert_ne!(dc_i2, cold_idx, "Dread Core HIDE_2X_P must NEVER target T1 Cold!");

    // 2b. LORD_DESEC on 3P/3S (need_side_omen == true) MUST show BOTH S.Necro/D.Necro AND Lord Omen in short_name!
    {
        use poe2_craft_solver::parser::build_visual_plan;
        use poe2_craft_solver::solver::RawRankedLine;
        let raw_lord_3p3s = vec![
            RawRankedLine {
                action: "Dextral Necromancy + Omen of the Liege + Preserved Jawbone (Amanamu Suffix Desecration)".into(),
                kind: "LORD_DESEC".into(),
                cost_d: 0.2,
                ev_d: 5.0,
                floor_ev_d: None,
                gain_d: 1.0,
                exp_total_spend_d: None,
                std_d: None,
                outcomes: Vec::new(),
                target_mods: Vec::new(),
                unveil_picks: Vec::new(),
                unveil_pick_hint: None,
            },
            RawRankedLine {
                action: "Sinistral Necromancy + Omen of the Sovereign + Preserved Jawbone (Ulaman Prefix Desecration)".into(),
                kind: "LORD_DESEC".into(),
                cost_d: 0.2,
                ev_d: 4.5,
                floor_ev_d: None,
                gain_d: 0.5,
                exp_total_spend_d: None,
                std_d: None,
                outcomes: Vec::new(),
                target_mods: Vec::new(),
                unveil_picks: Vec::new(),
                unveil_pick_hint: None,
            },
            RawRankedLine {
                action: "Omen of the Liege + Preserved Jawbone (Amanamu Suffix Desecration)".into(),
                kind: "LORD_DESEC".into(),
                cost_d: 0.02,
                ev_d: 6.0,
                floor_ev_d: None,
                gain_d: 2.0,
                exp_total_spend_d: None,
                std_d: None,
                outcomes: Vec::new(),
                target_mods: Vec::new(),
                unveil_picks: Vec::new(),
                unveil_pick_hint: None,
            },
        ];
        let (_vs, moves) = build_visual_plan(&parsed_dc, &meta_dc, &raw_lord_3p3s, 28.0, 2.0);
        assert_eq!(
            moves[0].short_name, "D.Necro + Omen of the Liege",
            "3P/3S Suffix LORD_DESEC short_name MUST include D.Necro, got {}",
            moves[0].short_name
        );
        assert_eq!(
            moves[1].short_name, "S.Necro + Omen of the Sovereign",
            "3P/3S Prefix LORD_DESEC short_name MUST include S.Necro, got {}",
            moves[1].short_name
        );
        assert_eq!(
            moves[2].short_name, "Omen of the Liege",
            "No-omen open-side LORD_DESEC short_name must stay concise without D.Necro/S.Necro, got {}",
            moves[2].short_name
        );
    }

    // 3. Live artifact verification (if eval_trees_1_0.bin + poe2db_1_0.json present)
    if let Some((gp, dp)) = find_live_artifacts() {
        let mut live_eng = CraftSolverEngine::load(&gp, &dp).expect("load live engine");
        live_eng.set_prices(pr);

        // 3a. Clean Dusk Ward: if HIDE_2X_P is emitted, it MUST target P0+P1 (keeping P2 +12 Mana as blocker), NEVER P1+P2!
        let dw_rep = live_eng
            .solve_item(DUSK_WARD_CLEAN, DEFAULT_SOLVE_DEPTH, false)
            .expect("solve clean Dusk Ward");
        if let Some(h2x) = dw_rep.ranked_lines.iter().find(|m| m.kind == "HIDE_2X_P") {
            assert_eq!(
                h2x.target_slot_id, "P0+P1",
                "Dusk Ward HIDE_2X_P MUST target P0+P1 (keeping +12 Max Mana as blocker), NEVER P1+P2! Got {} ({})",
                h2x.target_slot_id, h2x.target_mod_text
            );
            assert!(
                !h2x.target_mod_text.contains("+12 "),
                "Dusk Ward HIDE_2X_P target_mod_text must NEVER target +12 Max Mana, got: {}",
                h2x.target_mod_text
            );
        }

        // 3b. Dread Core: HIDE_2X_P MUST target P1+P2 (T5 Phys + T5 Light), NEVER P0 (T1 Cold)!
        let dc_rep = live_eng
            .solve_item(DREAD_CORE, DEFAULT_SOLVE_DEPTH, false)
            .expect("solve Dread Core");
        let dc_h2x = dc_rep
            .ranked_lines
            .iter()
            .find(|m| m.kind == "HIDE_2X_P")
            .expect("Dread Core must emit HIDE_2X_P");
        assert_eq!(
            dc_h2x.target_slot_id, "P1+P2",
            "Dread Core HIDE_2X_P must target P1+P2 (keeping T1 Cold), got {} ({})",
            dc_h2x.target_slot_id, dc_h2x.target_mod_text
        );

        // 3c. Post-reveal bricked Dusk Ward & Doom Chant under realistic Focus pricing
        //     (`+1 Minion` ~245 ES = 3.95d, `0-skill` = 0.0d, S.Necro 0.58d + Sov Alloy 0.19d):
        //     NEVER recommend ESSENCE_DESEC_CYCLE_P (no negative-V_loop 100%-keep bug, no low-ROI
        //     bait!), and 2/3-fractured RIB_P must highlight exact lone unfractured slot P2 (never RAND_P)!
        struct BrickedFocusValuator;
        impl poe2_craft_solver::state::LeafValuator for BrickedFocusValuator {
            fn eval_state(
                &self,
                st: &poe2_craft_solver::CraftState,
                _meta: &poe2_craft_solver::ItemMeta,
            ) -> (f64, f64) {
                let has_minion = (0..(st.len as usize)).any(|i| {
                    poe2_craft_solver::state::mod_fam(st.mods[i])
                        == poe2_craft_solver::state::FAM_MINION
                });
                let has_spell = (0..(st.len as usize)).any(|i| {
                    poe2_craft_solver::state::mod_fam(st.mods[i])
                        == poe2_craft_solver::state::FAM_SPELL_LVL
                });
                if has_minion {
                    (3.5, 3.95)
                } else if has_spell {
                    (0.5, 0.70)
                } else {
                    (0.0, 0.0)
                }
            }
            fn label(&self) -> &str {
                "BrickedFocusValuator"
            }
        }
        let live_pr = SolverPrices::from_currency_rates(28.0, 110.0)
            .with_price("Omen of Sinistral Necromancy", 16.0)
            .with_price("Sovereign Alloy", 5.3)
            .with_price("Preserved Rib", 0.5);
        live_eng.set_prices(live_pr);
        let bf_val = BrickedFocusValuator;
        for (name, txt) in [
            ("Dusk Ward bricked", DUSK_WARD_BRICKED),
            ("Doom Chant bricked", DOOM_CHANT_BRICKED),
        ] {
            let rep = live_eng
                .solve_item_with_valuator(txt, DEFAULT_SOLVE_DEPTH, &bf_val)
                .expect("solve bricked Focus");
            assert!(
                !rep.ranked_lines
                    .iter()
                    .any(|m| m.kind == "ESSENCE_DESEC_CYCLE_P"),
                "{name} must NOT emit negative-V_loop / low-ROI ESSENCE_DESEC_CYCLE_P (got {:?})",
                rep.ranked_lines
                    .iter()
                    .take(3)
                    .map(|m| (&m.kind, &m.action, m.ev_d))
                    .collect::<Vec<_>>()
            );
            if let Some(rib) = rep.ranked_lines.iter().find(|m| m.kind == "RIB_P") {
                assert_eq!(
                    rib.target_slot_id, "P2",
                    "{name}: 2/3-fractured RIB_P must highlight exact lone unfractured Prefix P2 (not RAND_P), got {}",
                    rib.target_slot_id
                );
            }
        }
    }
}

/// INV-23 (Wave 4A): Valuator-backed Well of Souls unveil strictly obeys the active `LeafValuator`
/// (zero hardcoded `unveil_desirability` overrides!), preserves dynamic tokens without collapsing
/// `score == 0` into `dead_tok`, and fixes Minion Focus choosing `+Res` over `0d` Cast Speed!
#[test]
fn inv_23_valuator_backed_unveil_respects_active_valuator() {
    use poe2_craft_solver::state::{
        CraftState, FAM_CAST_SPEED, FAM_DESEC_VEIL_P, FAM_FLAT_ES, FAM_GOOD_MANA, FAM_GOOD_RES_T1,
        FAM_MINION, FAM_MS, FLG_DESEC, FLG_VEILED, ItemMeta, LeafValuator, SLOT_BOOTS, SLOT_FOCUS,
        mod_fam, pack_mod,
    };
    use poe2_craft_solver::{ModPools, PoolEntry, SolverPrices, run_expectimax_with_valuator};

    // 1. Priority-Reversal Valuator: prices normally low-desirability `FAM_GOOD_MANA` at 50d and
    //    normally top-desirability `FAM_MS` (35% MS) and `FAM_FLAT_ES` at 1d!
    struct ReversedPrefixValuator;
    impl LeafValuator for ReversedPrefixValuator {
        fn eval_state(&self, st: &CraftState, _meta: &ItemMeta) -> (f64, f64) {
            let has_mana = (0..(st.len as usize)).any(|i| mod_fam(st.mods[i]) == FAM_GOOD_MANA);
            let has_ms = (0..(st.len as usize)).any(|i| mod_fam(st.mods[i]) == FAM_MS);
            if has_mana {
                (45.0, 50.0)
            } else if has_ms {
                (0.8, 1.0)
            } else {
                (0.4, 0.5)
            }
        }
        fn label(&self) -> &str {
            "ReversedPrefixValuator"
        }
    }

    let mut pools = ModPools::default();
    let tok_ms = pack_mod(0, FAM_MS, 1, 82, 35, 0);
    let tok_es = pack_mod(0, FAM_FLAT_ES, 1, 60, 55, 0);
    let tok_mana = pack_mod(0, FAM_GOOD_MANA, 1, 60, 80, 0);
    pools.p0 = vec![
        PoolEntry { weight: 1000.0, mod_u64: tok_ms, catalyst_mask: 0, group_id: 1 },
        PoolEntry { weight: 1000.0, mod_u64: tok_es, catalyst_mask: 0, group_id: 2 },
        PoolEntry { weight: 1000.0, mod_u64: tok_mana, catalyst_mask: 0, group_id: 3 },
    ];
    let meta_boots = ItemMeta {
        slot_id: SLOT_BOOTS,
        base_es: 73,
        ilvl: 82,
        sockets: 2,
        ..ItemMeta::default()
    };
    let base_empty = CraftState::empty();
    let mut outs = Vec::new();
    pools.unveil_outcomes_with_valuator(
        &base_empty,
        0,
        &meta_boots,
        false,
        0,
        None,
        &ReversedPrefixValuator,
        &mut outs,
    );
    // All 3 families are offered in a 3-choice unveil -> MUST pick 50d FAM_GOOD_MANA with P = 1.0!
    assert_eq!(outs.len(), 1, "3-of-3 unveil must deterministically select highest valuator choice: {outs:?}");
    assert!(
        (outs[0].0 - 1.0).abs() < 1e-9,
        "expected P=1.0 for 50d Mana, got {}",
        outs[0].0
    );
    assert_eq!(
        mod_fam(outs[0].1),
        FAM_GOOD_MANA,
        "valuator-backed unveil MUST pick 50d Mana over 1d 35% MS (zero hardcoded desirability override!)"
    );

    // Also verify end-to-end inside `run_expectimax_with_valuator` on a Veiled Boots state!
    let veiled_st = CraftState::empty().with_added(pack_mod(0, FAM_DESEC_VEIL_P, 1, 82, 0, FLG_VEILED));
    let pr = SolverPrices::test_fixture();
    let exp = run_expectimax_with_valuator(veiled_st, meta_boots, &pr, &pools, &ReversedPrefixValuator, 2);
    let unveil_line = exp
        .ranked_lines
        .iter()
        .find(|l| l.kind == "UNVEIL_NO_ECHO")
        .expect("veiled item must evaluate UNVEIL_NO_ECHO");
    assert!(
        unveil_line.ev_d >= 49.0,
        "Expectimax unveil EV must reflect 50d valuator pick (not 1d MS!), got {:.2}d",
        unveil_line.ev_d
    );

    // 2. Minion Focus Suffix Unveil: Cast Speed adds 0d on a Minion Focus while T1 Res adds +8d.
    //    Old hardcoded `unveil_desirability` scored Cast Speed (6600) > Res (6200) and picked Cast Speed!
    //    Valuator-backed unveil MUST strictly pick T1 Res over Cast Speed!
    struct MinionFocusValuator;
    impl LeafValuator for MinionFocusValuator {
        fn eval_state(&self, st: &CraftState, _meta: &ItemMeta) -> (f64, f64) {
            let has_minion = (0..(st.len as usize)).any(|i| mod_fam(st.mods[i]) == FAM_MINION);
            let has_res = (0..(st.len as usize)).any(|i| mod_fam(st.mods[i]) == FAM_GOOD_RES_T1);
            let base = if has_minion { 12.0 } else { 2.0 };
            let bonus = if has_res { 8.0 } else { 0.0 }; // Cast Speed adds 0d for Minion build!
            (base + bonus - 1.0, base + bonus)
        }
        fn label(&self) -> &str {
            "MinionFocusValuator"
        }
    }

    let mut fpools = ModPools::default();
    let tok_cast = pack_mod(1, FAM_CAST_SPEED, 1, 72, 22, 0);
    let tok_res = pack_mod(1, FAM_GOOD_RES_T1, 1, 72, 43, 0);
    let tok_mana_s = pack_mod(1, FAM_GOOD_MANA, 1, 60, 40, 0);
    fpools.s0 = vec![
        PoolEntry { weight: 1000.0, mod_u64: tok_cast, catalyst_mask: 0, group_id: 1 },
        PoolEntry { weight: 1000.0, mod_u64: tok_res, catalyst_mask: 0, group_id: 2 },
        PoolEntry { weight: 1000.0, mod_u64: tok_mana_s, catalyst_mask: 0, group_id: 3 },
    ];
    let meta_focus = ItemMeta {
        slot_id: SLOT_FOCUS,
        base_es: 91,
        ilvl: 82,
        sockets: 1,
        ..ItemMeta::default()
    };
    let minion_focus_base = CraftState::empty()
        .with_added(pack_mod(0, FAM_MINION, 1, 65, 1, FLG_DESEC))
        .with_added(pack_mod(0, FAM_FLAT_ES, 1, 65, 65, 0));
    fpools.unveil_outcomes_with_valuator(
        &minion_focus_base,
        1,
        &meta_focus,
        false,
        0,
        None,
        &MinionFocusValuator,
        &mut outs,
    );
    assert_eq!(outs.len(), 1);
    assert_eq!(
        mod_fam(outs[0].1),
        FAM_GOOD_RES_T1,
        "Minion Focus MUST unveil +8d T1 Res over 0d Cast Speed!"
    );
}

/// INV-24 (Wave 4A): Unified `SolverRiskConfig` scales cleanly with `cpd`, and valuator-backed
/// `finishing_tips_with_valuator` gates Perfect Iron / Masterwork tips strictly on real `ΔV > 0`
/// (zero hardcoded `"+15-20d!"` static strings!).
#[test]
fn inv_24_wave4a_risk_config_scaling_and_valuator_backed_finishing_tips() {
    use poe2_craft_solver::state::{
        CraftState, FAM_FLAT_ES, FAM_HORROR, FAM_MS, FAM_PCT_ES, FLG_CRAFTED, ItemMeta,
        LeafValuator, SLOT_BOOTS, pack_mod, projected_es,
    };
    use poe2_craft_solver::{
        SolverPrices, SolverRiskConfig, build_item_warnings, finishing_tips_with_valuator,
    };

    // 1. SolverRiskConfig scales cleanly inversely with cpd (invariant in Chaos Orbs!)
    let risk = SolverRiskConfig::default();
    let g_22 = risk.min_actionable_gain_div(22.5);
    let g_45 = risk.min_actionable_gain_div(45.0);
    assert!((g_22 - 0.05).abs() < 1e-9);
    assert!((g_45 - 0.025).abs() < 1e-9);
    assert!((risk.tie_band_div(22.5) - 0.025).abs() < 1e-9);
    assert!((risk.click_friction_div(25.0) - 0.04).abs() < 1e-9);

    // 2. Boots crossing 300 ES with Perfect Iron (296 -> 306 ES):
    //    - build_item_warnings MUST NOT emit fake static "+15-20d!" claim or fake cur_val_d=10d arbitrage!
    //    - finishing_tips_with_valuator MUST stay silent under a flat valuator (ΔV <= 0)
    //      and emit exact real-ΔV tips under a valuator that actually values 300+ ES higher!
    let st_boots = CraftState::from_slice(&[
        pack_mod(0, FAM_MS, 1, 82, 35, 0),
        pack_mod(0, FAM_FLAT_ES, 1, 60, 32, 0),
        pack_mod(0, FAM_PCT_ES, 1, 65, 92, 0),
        pack_mod(1, FAM_HORROR, 1, 1, 60, FLG_CRAFTED),
    ]);
    let meta_boots = ItemMeta {
        slot_id: SLOT_BOOTS,
        base_es: 68,
        ilvl: 82,
        sockets: 2,
        actual_sockets: 2,
        quality: 20,
        actual_quality: 20,
        ..ItemMeta::default()
    };
    let es_g = projected_es(&st_boots, &meta_boots, false);
    let es_p = projected_es(&st_boots, &meta_boots, true);
    assert!(es_g < 300 && es_p >= 300, "fixture should straddle 300 ES ({es_g} -> {es_p})");

    let pr = SolverPrices::from_iter(
        20.0,
        200.0,
        [
            ("Greater Iron Rune", 1.0),
            ("Masterwork Rune", 15.0),
            ("Perfect Iron Rune", 35.0),
            ("Armourer's Scrap", 0.2),
        ],
    );
    let static_warns = build_item_warnings("Boots (INT)", &st_boots, &meta_boots, es_g, es_p, &pr, 0);
    assert!(
        !static_warns.iter().any(|w| w.contains("+15-20d")),
        "build_item_warnings must NEVER emit fake static '+15-20d!' claim: {static_warns:?}"
    );
    assert!(
        !static_warns.iter().any(|w| w.contains("MASTERWORK RUNE ARBITRAGE")),
        "build_item_warnings without real valuation must NOT fabricate cur_val_d=10.0 arbitrage: {static_warns:?}"
    );

    // Flat 30d valuator: Perfect Iron adds 0d value -> extra rune cost makes ΔV < 0 -> ZERO Perfect Iron / Masterwork tips!
    struct FlatValuator;
    impl LeafValuator for FlatValuator {
        fn eval_state(&self, _st: &CraftState, _meta: &ItemMeta) -> (f64, f64) {
            (28.0, 30.0)
        }
        fn label(&self) -> &str {
            "FlatValuator"
        }
    }
    let flat_tips = finishing_tips_with_valuator(
        "Boots (INT)",
        &st_boots,
        &meta_boots,
        es_g,
        es_p,
        &pr,
        &FlatValuator,
    );
    assert!(
        !flat_tips.iter().any(|w| w.contains("PERFECT IRON") || w.contains("MASTERWORK RUNE ARBITRAGE")),
        "flat valuator (ΔV <= 0) must suppress Perfect Iron & Masterwork tips: {flat_tips:?}"
    );

    // Cliff-aware valuator: 300+ ES jumps from 10d -> 18d (+8d gross, ~+6.4d net after Masterwork Runes)
    struct CliffValuator;
    impl LeafValuator for CliffValuator {
        fn eval_state(&self, st: &CraftState, meta: &ItemMeta) -> (f64, f64) {
            let es = projected_es(st, meta, false);
            if es >= 300 { (16.0, 18.0) } else { (9.0, 10.0) }
        }
        fn label(&self) -> &str {
            "CliffValuator"
        }
    }
    let cliff_tips = finishing_tips_with_valuator(
        "Boots (INT)",
        &st_boots,
        &meta_boots,
        es_g,
        es_p,
        &pr,
        &CliffValuator,
    );
    assert!(
        cliff_tips.iter().any(|w| w.contains("PERFECT IRON TIP:") && w.contains("net EV")),
        "positive-ΔV valuator must emit valuator-backed PERFECT IRON TIP: {cliff_tips:?}"
    );
    assert!(
        cliff_tips.iter().any(|w| w.contains("MASTERWORK RUNE ARBITRAGE:")),
        "positive-ΔV valuator with cheaper Masterwork Rune must emit MASTERWORK RUNE ARBITRAGE: {cliff_tips:?}"
    );
}

/// INV-25: `MASTERWORK RUNE ARBITRAGE` and `PERFECT IRON TIP` must NEVER fire on sub-noise
/// (`<= 0.15d` net EV, e.g. `+0.00d net`) upgrades on an `835 ES` `3S` Vile Robe already socketed
/// with `3x Greater Iron Rune`, while firing cleanly when upgrading clears `+0.15d` net EV.
#[test]
fn inv_25_masterwork_rune_arbitrage_requires_material_positive_net_ev_on_835es_vile_robe() {
    use poe2_craft_solver::state::{
        CraftState, FAM_DESEC_CB, FAM_FLAT_ES, FAM_GOOD_LIFE, FAM_GOOD_RES, FAM_PCT_ES,
        FLG_DESEC, FLG_FRAC, ItemMeta, LeafValuator, SLOT_BODY, pack_mod, projected_es,
    };
    use poe2_craft_solver::{SolverPrices, finishing_tips_with_valuator};

    let st_vile = CraftState::from_slice(&[
        pack_mod(0, FAM_GOOD_LIFE, 1, 80, 225, FLG_FRAC),
        pack_mod(0, FAM_FLAT_ES, 1, 79, 93, 0),
        pack_mod(0, FAM_PCT_ES, 2, 65, 99, FLG_DESEC),
        pack_mod(1, FAM_DESEC_CB, 1, 65, 1, FLG_FRAC),
        pack_mod(1, FAM_GOOD_RES, 3, 60, 31, FLG_FRAC),
    ]);
    let meta_vile = ItemMeta {
        slot_id: SLOT_BODY,
        base_es: 171,
        ilvl: 80,
        sockets: 3,
        actual_sockets: 3,
        quality: 25,
        actual_quality: 25,
        actual_rune_es_inc: 54, // 3x Greater Iron Rune (18% each)
        fractured_item: true,
        ..ItemMeta::default()
    };
    let es_g = projected_es(&st_vile, &meta_vile, false);
    let es_p = projected_es(&st_vile, &meta_vile, true);
    assert!(
        (825..=845).contains(&es_g) && es_p > es_g,
        "835 ES 3S Vile Robe fixture should project ~835 -> ~855 ES, got {es_g} -> {es_p}"
    );

    // Live-like prices: Greater Iron 1c, Masterwork Rune 13c (14c/ea), Perfect Iron 32.6c/ea @ 28c/d
    // Extra Masterwork cost on 3S = 3 * 13 / 28 = 1.3929d.
    let pr = SolverPrices::from_iter(
        28.0,
        300.0,
        [
            ("Greater Iron Rune", 1.0),
            ("Masterwork Rune", 13.0),
            ("Perfect Iron Rune", 32.6),
            ("Armourer's Scrap", 0.2),
        ],
    );

    // 1. Sub-noise +0.002d net EV (used to print `(+0.00d net)!`) -> MUST suppress both tips!
    struct NearZeroNetValuator;
    impl LeafValuator for NearZeroNetValuator {
        fn eval_state(&self, st: &CraftState, meta: &ItemMeta) -> (f64, f64) {
            let es = projected_es(st, meta, false);
            if es >= 850 { (23.50, 25.495) } else { (22.00, 24.10) }
        }
        fn label(&self) -> &str {
            "NearZeroNetValuator"
        }
    }
    let zero_tips = finishing_tips_with_valuator(
        "Body Armour (INT)",
        &st_vile,
        &meta_vile,
        es_g,
        es_p,
        &pr,
        &NearZeroNetValuator,
    );
    assert!(
        !zero_tips
            .iter()
            .any(|w| w.contains("MASTERWORK RUNE ARBITRAGE") || w.contains("PERFECT IRON TIP")),
        "sub-noise (+0.002d net) 835 ES 3S Vile Robe must NOT emit Masterwork/Perfect Iron tips: {zero_tips:?}"
    );

    // 2. Negative net EV -> MUST suppress both tips!
    struct NegativeNetValuator;
    impl LeafValuator for NegativeNetValuator {
        fn eval_state(&self, st: &CraftState, meta: &ItemMeta) -> (f64, f64) {
            let es = projected_es(st, meta, false);
            if es >= 850 { (22.50, 24.50) } else { (22.00, 24.10) }
        }
        fn label(&self) -> &str {
            "NegativeNetValuator"
        }
    }
    let neg_tips = finishing_tips_with_valuator(
        "Body Armour (INT)",
        &st_vile,
        &meta_vile,
        es_g,
        es_p,
        &pr,
        &NegativeNetValuator,
    );
    assert!(
        !neg_tips
            .iter()
            .any(|w| w.contains("MASTERWORK RUNE ARBITRAGE") || w.contains("PERFECT IRON TIP")),
        "negative-net 835 ES 3S Vile Robe must NOT emit Masterwork/Perfect Iron tips: {neg_tips:?}"
    );

    // 3. Genuine +1.21d net EV -> MUST emit BOTH PERFECT IRON TIP and MASTERWORK RUNE ARBITRAGE!
    struct PositiveNetValuator;
    impl LeafValuator for PositiveNetValuator {
        fn eval_state(&self, st: &CraftState, meta: &ItemMeta) -> (f64, f64) {
            let es = projected_es(st, meta, false);
            if es >= 850 { (25.00, 26.70) } else { (22.00, 24.10) }
        }
        fn label(&self) -> &str {
            "PositiveNetValuator"
        }
    }
    let pos_tips = finishing_tips_with_valuator(
        "Body Armour (INT)",
        &st_vile,
        &meta_vile,
        es_g,
        es_p,
        &pr,
        &PositiveNetValuator,
    );
    assert!(
        pos_tips.iter().any(|w| w.contains("PERFECT IRON TIP:")),
        "positive-net (+1.21d) 3S Vile Robe must emit PERFECT IRON TIP: {pos_tips:?}"
    );
    assert!(
        pos_tips
            .iter()
            .any(|w| w.contains("MASTERWORK RUNE ARBITRAGE:") && !w.contains("+0.00d net")),
        "positive-net (+1.21d) 3S Vile Robe must emit MASTERWORK RUNE ARBITRAGE: {pos_tips:?}"
    );
}

/// INV-26: `Undying Hide` (`min_ilvl 50`, Family Retention) competes at full Depth-4 parity against
/// `Incurable Hide` (`min_ilvl 35`) and surfaces as `#1` when i50+ pool filtering wins on net EV;
/// AND multi-Forgemark / Bloodvial stacking across distinct weak mods plans every veil + target mod
/// cleanly before the single `Reveal Forgemark`.
#[test]
fn inv_26_undying_hide_depth_parity_and_multi_forgemark_bloodvial_stack_plan() {
    use poe2_craft_solver::state::{
        CraftState, FAM_DESEC_CB, FAM_FLAT_ES, FAM_HYB_LIFE, FAM_PCT_ES, ItemMeta, LeafValuator,
        mod_fam, mod_tier,
    };
    use poe2_craft_solver::{CraftSolverEngine, Poe2Db, SolverPrices};

    let synth_db = Poe2Db::load_from_str(
        r#"{
          "_meta": {"version": "inv26-undying-and-multistack"},
          "Body Armour (INT)": {
            "prefix": [
              {"family": "BaseLocalDefences", "tiers": [
                {"ilvl": 79, "weight": 1000, "weight_known": true, "str": "+(91—96) to maximum Energy Shield", "name": "Unfaltering"},
                {"ilvl": 35, "weight": 8000, "weight_known": true, "str": "+(35—42) to maximum Energy Shield", "name": "Shining"}
              ]},
              {"family": "DefencesPercent", "tiers": [
                {"ilvl": 75, "weight": 1000, "weight_known": true, "str": "(101—110)% increased Energy Shield", "name": "Unassailable"},
                {"ilvl": 35, "weight": 8000, "weight_known": true, "str": "(40—50)% increased Energy Shield", "name": "Banded"}
              ]},
              {"family": "BaseLocalDefencesAndLife", "tiers": [
                {"ilvl": 78, "weight": 1000, "weight_known": true, "str": "(39—42)% increased Energy Shield+(42—49) to maximum Life", "name": "Seraphim's"},
                {"ilvl": 64, "weight": 1000, "weight_known": true, "str": "(33—38)% increased Energy Shield+(33—41) to maximum Life", "name": "Djinn's"},
                {"ilvl": 52, "weight": 1000, "weight_known": true, "str": "(27—32)% increased Energy Shield+(26—32) to maximum Life", "name": "Naga's"},
                {"ilvl": 35, "weight": 9000, "weight_known": true, "str": "(15—20)% increased Energy Shield+(15—20) to maximum Life", "name": "Monk's"}
              ]},
              {"family": "Thorns", "tiers": [
                {"ilvl": 40, "weight": 2000, "weight_known": true, "str": "20 to 30 Physical Thorns damage", "name": "Spiny"}
              ]}
            ],
            "suffix": [
              {"family": "FireResistance", "tiers": [
                {"ilvl": 72, "weight": 1000, "weight_known": true, "str": "+(41—45)% to Fire Resistance", "name": "of Tzteosh"}
              ]},
              {"family": "ColdResistance", "tiers": [
                {"ilvl": 72, "weight": 1000, "weight_known": true, "str": "+(41—45)% to Cold Resistance", "name": "of Haast"}
              ]},
              {"family": "StunThreshold", "tiers": [
                {"ilvl": 35, "weight": 5000, "weight_known": true, "str": "+50 to Stun Threshold", "name": "of the Oyster"}
              ]}
            ],
            "bloodmark": [
              {"family": "BloodmarkCB", "ilvl": 65, "weight": 1000, "str": "Corrupted Blood cannot be inflicted on you"},
              {"family": "BloodmarkOther", "ilvl": 65, "weight": 1000, "str": "15% reduced Ignite Duration on you"}
            ]
          }
        }"#,
    )
    .expect("load inv26 synth db");

    // 1. Valuator strongly rewards T1/T2 Hybrid ES + Bloodmark Corrupted Blood immunity
    struct BodyStackValuator;
    impl LeafValuator for BodyStackValuator {
        fn eval_state(&self, st: &CraftState, _meta: &ItemMeta) -> (f64, f64) {
            let mut v = 10.0f64;
            for i in 0..(st.len as usize) {
                let m = st.mods[i];
                let f = mod_fam(m);
                let t = mod_tier(m);
                if matches!(f, FAM_FLAT_ES | FAM_PCT_ES) && t == 1 {
                    v += 8.0;
                } else if f == FAM_HYB_LIFE && t <= 2 {
                    v += 24.0;
                } else if f == FAM_DESEC_CB {
                    v += 12.0;
                }
            }
            (v * 0.9, v)
        }
        fn label(&self) -> &str {
            "BodyStackValuator"
        }
    }

    // 3P/3S unfractured [Desec] Vile Robe with T1 Flat + [D,T1] %ES + dead Thorns P + dead Stun/Ignite/Cold S
    let item_txt = "\
Item Class: Body Armours
Rarity: Rare
Test Robe
Vile Robe
--------
Quality: +25% (augmented)
Energy Shield: 650 (augmented)
--------
Sockets: S S S
--------
Item Level: 80
--------
{ Prefix Modifier \"Spiny\" (Tier: 4) }
25(20-30) Physical Thorns damage
{ Prefix Modifier \"Unfaltering\" (Tier: 1) }
+94(91-96) to maximum Energy Shield
{ Desecrated Prefix Modifier \"Unassailable\" (Tier: 1) }
105(101-110)% increased Energy Shield (desecrated)
{ Suffix Modifier \"of the Oyster\" (Tier: 8) }
+50(30-50) to Stun Threshold
{ Suffix Modifier \"of the Yeti\" (Tier: 7) }
+12(11-15)% to Cold Resistance
{ Suffix Modifier \"of the Furnace\" (Tier: 7) }
+12(11-15)% to Fire Resistance";

    // Part A: When Undying Hide (`i50+`, skips i35/i40 junk tiers!) is priced moderately above Incurable Hide,
    // Undying Hide MUST beat Incurable Hide on net EV and surface cleanly as #1 (or stacked with Bloodvial)!
    let pr_undying = SolverPrices::from_iter(
        28.0,
        300.0,
        [
            ("Incurable Hide", 12.0),
            ("Undying Hide", 56.0), // 2.0d vs 0.43d — i50+ eliminates 9000-weight i35 Hybrid junk!
            ("Bloodvial of Eldra", 12.0),
            ("Orb of Annulment", 10.0),
            ("Chaos Orb", 1.0),
            ("Armourer's Scrap", 0.2),
            ("Greater Iron Rune", 1.0),
        ],
    );
    let mut eng = CraftSolverEngine::from_parts(None, synth_db, pr_undying);
    let rep = eng
        .solve_item_with_valuator(item_txt, 3, &BodyStackValuator)
        .expect("solve inv26");

    let top = rep.ranked_lines.first().expect("top move");
    let hide50 = rep
        .ranked_lines
        .iter()
        .find(|m| m.kind == "HIDE_50")
        .expect("HIDE_50 (Undying Hide) must be evaluated");
    let hide35 = rep
        .ranked_lines
        .iter()
        .find(|m| m.kind == "HIDE_35")
        .expect("HIDE_35 (Incurable Hide) must be evaluated");
    let dbg_lines: Vec<String> = rep
        .ranked_lines
        .iter()
        .map(|m| {
            let ns = m
                .outcomes
                .first()
                .map(|o| o.next_steps.join(" -> "))
                .unwrap_or_default();
            format!("{} ({}) ev={:.2}d cost={:.2}d next=[{}]", m.kind, m.target_slot_id, m.ev_d, m.cost_d, ns)
        })
        .collect();
    assert!(
        hide50.ev_d > hide35.ev_d + 2.0,
        "Undying Hide (i50+, {:.2}d) must strictly beat Incurable Hide (i35+, {:.2}d) when i35 junk dilutes pool\nlines:\n{}",
        hide50.ev_d,
        hide35.ev_d,
        dbg_lines.join("\n")
    );
    assert!(
        matches!(top.kind.as_str(), "HIDE_50" | "ELDRA"),
        "Top move must be Undying Hide or Bloodvial of Eldra (multi-stack start), got: {} ({:.2}d)",
        top.kind,
        top.ev_d
    );

    // Part B: Verify multi-Forgemark / Bloodvial stack continuation names BOTH the stacked veil target AND Reveal!
    let next_steps = &hide50
        .outcomes
        .first()
        .expect("HIDE_50 deterministic veil outcome")
        .next_steps;
    let joined = next_steps.join(" -> ");
    assert!(
        next_steps
            .iter()
            .any(|s| s.contains("Bloodvial of Eldra") && s.contains('(')),
        "Multi-veil plan must stack Bloodvial of Eldra with explicit target mod before Reveal, got: {joined}"
    );
    assert!(
        next_steps.iter().any(|s| s.contains("Reveal Forgemark")),
        "Multi-veil plan must terminate with Reveal Forgemark, got: {joined}"
    );
}

/// INVARIANT #27 (Loath Shroud `P3/3 S2/3` Cycle-Setup Side-Fill Exalt + Exact `poe2db` Brick-Family Blocker):
/// 1. On clean unfractured `P3/3 S2/3` Body Armour (`Loath Shroud`), `Greater Exalt` into `S3` MUST NOT
///    be starved before `2x Forgemark -> 5c Suffix Cycle` and MUST beat premature single-suffix `Incurable Hide`.
/// 2. On clean unfractured `P3/3 S3/3` Body Armour with a high-weight brick suffix (`ReducedAilmentDuration`,
///    weight 6000) alongside `ES Recharge` (weight 2000) and `T4 Chaos Res` (weight 750), `emit_forgemarks`
///    emits all 3 `C(3,2)` pairs, exact `poe2db` `group_id` blocking strictly removes `ReducedAilmentDuration`
///    weight during Reveal when left unfractured, and Expectimax picks `2x Incurable Hide` targeting `S2+S3`
///    (leaving `S1 Bleed Dur` unfractured as the brick-family blocker!).
#[test]
fn inv_27_side_fill_cycle_prep_and_brick_family_blocker_choice() {
    use poe2_craft_solver::solver::{
        ACT_HIDE_2X_S, DEFAULT_SOLVE_DEPTH, SolverPrices, legal_actions_with_pools, transitions,
    };
    use poe2_craft_solver::state::{
        CraftState, FAM_DEAD_S, FAM_DESEC_S, FAM_ES_RECHARGE, FAM_GOOD_CHAOS_RES, FAM_GOOD_INT,
        FAM_GOOD_RES, FAM_GOOD_RES_T1, FLG_DESEC, ItemMeta, LeafValuator, mod_fam, mod_flags,
        mod_side, mod_tier,
    };

    struct LoathShroudValuator;
    impl LeafValuator for LoathShroudValuator {
        fn eval_state(&self, st: &CraftState, _meta: &ItemMeta) -> (f64, f64) {
            let mut v = 18.0f64;
            let mut good_s = 0u32;
            let mut has_desec_dual = false;
            for i in 0..(st.len as usize) {
                let m = st.mods[i];
                if mod_side(m) != 1 {
                    continue;
                }
                let f = mod_fam(m);
                let t = mod_tier(m);
                let flg = mod_flags(m);
                if (flg & FLG_DESEC) != 0 && f == FAM_DESEC_S {
                    has_desec_dual = true;
                    v += 8.0;
                    good_s += 1;
                } else if matches!(f, FAM_GOOD_RES_T1 | FAM_GOOD_RES | FAM_GOOD_INT) {
                    v += if t <= 2 { 6.5 } else { 3.5 };
                    good_s += 1;
                } else if f == FAM_GOOD_CHAOS_RES {
                    v += if t <= 2 { 6.0 } else { 2.0 };
                    if t <= 2 {
                        good_s += 1;
                    }
                } else if f == FAM_ES_RECHARGE {
                    v += 2.0;
                }
            }
            if good_s >= 3 {
                v += 4.0;
            }
            if has_desec_dual && good_s >= 2 {
                v += 3.0;
            }
            (v * 0.9, v)
        }
        fn label(&self) -> &'static str {
            "LoathShroudValuator"
        }
    }

    let synth_json = r#"{
      "Body Armour (INT)": {
        "prefix": [
          {"family": "Spirit", "tiers": [{"ilvl": 76, "weight": 500, "weight_known": true, "str": "+(57—61) to Spirit"}]},
          {"family": "DefencesPercent", "tiers": [{"ilvl": 60, "weight": 1000, "weight_known": true, "str": "(80—91)% increased Energy Shield"}]},
          {"family": "BaseLocalDefences", "tiers": [{"ilvl": 54, "weight": 1000, "weight_known": true, "str": "+(61—73) to maximum Energy Shield"}]}
        ],
        "suffix": [
          {"family": "ReducedAilmentDuration", "tiers": [
            {"ilvl": 50, "weight": 6000, "weight_known": true, "str": "(50—46)% reduced Duration of Bleeding on You"}
          ]},
          {"family": "LifeRegeneration", "tiers": [
            {"ilvl": 50, "weight": 5000, "weight_known": true, "str": "(29.1—33) Life Regeneration per second"}
          ]},
          {"family": "FireResistance", "tiers": [
            {"ilvl": 72, "weight": 4000, "weight_known": true, "str": "+(41—45)% to Fire Resistance"}
          ]},
          {"family": "ColdResistance", "tiers": [
            {"ilvl": 72, "weight": 4000, "weight_known": true, "str": "+(41—45)% to Cold Resistance"}
          ]},
          {"family": "Intelligence", "tiers": [
            {"ilvl": 72, "weight": 4000, "weight_known": true, "str": "+(31—33) to Intelligence"}
          ]},
          {"family": "EnergyShieldRegeneration", "tiers": [
            {"ilvl": 55, "weight": 2000, "weight_known": true, "str": "(20—23)% increased Energy Shield Recharge Rate"}
          ]},
          {"family": "ChaosResistance", "tiers": [
            {"ilvl": 44, "weight": 750, "weight_known": true, "str": "+(12—15)% to Chaos Resistance"}
          ]}
        ],
        "desecrated_suffix": [
          {"family": "DualFireChaosResistance", "ilvl": 65, "weight": 1200, "str": "+(13—17)% to Fire and Chaos Resistances"},
          {"family": "ReducedAilmentDuration", "ilvl": 65, "weight": 4000, "str": "(50—46)% reduced Duration of Bleeding on You"}
        ],
        "perfect_essence": [
          {"gen": "suffix", "ilvl": 65, "name": "Expansive Alloy", "family": "PresenceRadius", "str": "20% increased Presence Area of Effect"}
        ]
      }
    }"#;
    let synth_db = Poe2Db::load_from_str(synth_json).expect("parse inv_27 synth db");

    const LOATH_SHROUD_S2: &str = "\
Item Class: Body Armours
Rarity: Rare
Loath Shroud
Vile Robe
--------
Quality: +20% (augmented)
Energy Shield: 549 (augmented)
--------
Sockets: S S S
--------
Item Level: 80
--------
{ Prefix Modifier \"Queen's\" (Tier: 1) }
+60(57-61) to Spirit
{ Prefix Modifier \"Indomitable\" (Tier: 3) — Energy Shield }
89(80-91)% increased Energy Shield
{ Prefix Modifier \"Dazzling\" (Tier: 4) — Energy Shield }
+71(61-73) to maximum Energy Shield
{ Suffix Modifier \"of Allaying\" (Tier: 3) — Physical, Ailment }
50(50-46)% reduced Duration of Bleeding on You
{ Suffix Modifier \"of Ardour\" (Tier: 2) — Energy Shield }
23(20-23)% increased Energy Shield Recharge Rate";

    const LOATH_SHROUD_S3: &str = "\
Item Class: Body Armours
Rarity: Rare
Loath Shroud
Vile Robe
--------
Quality: +20% (augmented)
Energy Shield: 549 (augmented)
--------
Sockets: S S S
--------
Item Level: 80
--------
{ Prefix Modifier \"Queen's\" (Tier: 1) }
+60(57-61) to Spirit
{ Prefix Modifier \"Indomitable\" (Tier: 3) — Energy Shield }
89(80-91)% increased Energy Shield
{ Prefix Modifier \"Dazzling\" (Tier: 4) — Energy Shield }
+71(61-73) to maximum Energy Shield
{ Suffix Modifier \"of Allaying\" (Tier: 3) — Physical, Ailment }
50(50-46)% reduced Duration of Bleeding on You
{ Suffix Modifier \"of Ardour\" (Tier: 2) — Energy Shield }
23(20-23)% increased Energy Shield Recharge Rate
{ Suffix Modifier \"of Eviction\" (Tier: 4) — Chaos, Resistance }
+13(12-15)% to Chaos Resistance";

    let pr = SolverPrices::test_fixture();

    // 1. Offline exact brick-family blocking check on P3/3 S3/3 Loath Shroud:
    let parsed_s3 = parse_poe2_item(LOATH_SHROUD_S3, &synth_db).expect("parse Loath Shroud S3");
    let (st_s3, meta_s3) = state_from_parsed(&parsed_s3);
    let (body_pools, _) = synth_db.build_mod_pools("Body Armour (INT)", 80);
    let mut acts = Vec::new();
    legal_actions_with_pools(&st_s3, &meta_s3, &pr, Some(&body_pools), &mut acts);
    let hide2x_s: Vec<_> = acts
        .iter()
        .copied()
        .filter(|a| a.kind == ACT_HIDE_2X_S && !a.grade_perfect)
        .collect();
    let hide2x_s_p50: Vec<_> = acts
        .iter()
        .copied()
        .filter(|a| a.kind == ACT_HIDE_2X_S && a.grade_perfect)
        .collect();
    assert_eq!(
        hide2x_s.len(),
        3,
        "Clean P3/3 S3/3 Loath Shroud must emit all 3 C(3,2) Greater HIDE_2X_S pairs, got {}",
        hide2x_s.len()
    );
    assert_eq!(
        hide2x_s_p50.len(),
        3,
        "Clean P3/3 S3/3 Loath Shroud at i80 must also emit all 3 C(3,2) Perfect i50+ HIDE_2X_S pairs, got {}",
        hide2x_s_p50.len()
    );
    let bleed_idx = (0..(st_s3.len as usize))
        .find(|&i| mod_side(st_s3.mods[i]) == 1 && mod_fam(st_s3.mods[i]) == FAM_DEAD_S)
        .expect("Bleed Duration suffix index") as i8;
    let pair_keep_bleed = hide2x_s
        .iter()
        .copied()
        .find(|a| {
            let i1 = (a.target_idx >> 3) & 7;
            let i2 = a.target_idx & 7;
            i1 != bleed_idx && i2 != bleed_idx
        })
        .expect("Pair keeping S1 Bleed Dur as brick blocker must be emitted");
    let pair_veil_bleed = hide2x_s
        .iter()
        .copied()
        .find(|a| {
            let i1 = (a.target_idx >> 3) & 7;
            let i2 = a.target_idx & 7;
            i1 == bleed_idx || i2 == bleed_idx
        })
        .expect("Pair veiling S1 Bleed Dur must also be emitted for comparison");

    let mut pbuf = Vec::new();
    let mut pbuf2 = Vec::new();
    let mut t_keep = Vec::new();
    let mut t_veil = Vec::new();
    transitions(&st_s3, &pair_keep_bleed, &meta_s3, &body_pools, &mut pbuf, &mut pbuf2, &mut t_keep);
    transitions(&st_s3, &pair_veil_bleed, &meta_s3, &body_pools, &mut pbuf, &mut pbuf2, &mut t_veil);
    // Measure probability of rolling at least one fractured Dead_S mod during 2x Reveal:
    // keeping ReducedAilmentDuration (weight 6000) unfractured MUST strictly cut fractured Dead_S brick rate!
    let frac_dead_prob = |ts: &[(f64, CraftState)]| -> f64 {
        ts.iter()
            .filter(|(_, ns)| {
                (0..(ns.len as usize)).any(|i| {
                    let m = ns.mods[i];
                    mod_side(m) == 1
                        && (mod_flags(m) & poe2_craft_solver::state::FLG_FRAC) != 0
                        && mod_fam(m) == FAM_DEAD_S
                })
            })
            .map(|(p, _)| *p)
            .sum()
    };
    let p_dead_keep = frac_dead_prob(&t_keep);
    let p_dead_veil = frac_dead_prob(&t_veil);
    assert!(
        p_dead_keep + 0.15 < p_dead_veil,
        "Keeping ReducedAilmentDuration (6000w) unfractured MUST cut fractured Dead_S brick rate by >15% (keep={:.3}, veil={:.3})",
        p_dead_keep,
        p_dead_veil
    );

    // 2. Full Expectimax on P3/3 S3/3 Loath Shroud: HIDE_2X_S MUST target S1+S2 (keeping S0 Bleed Dur as blocker)!
    let mut eng = CraftSolverEngine::from_parts(None, synth_db, pr);
    let rep_s3 = eng
        .solve_item_with_valuator(LOATH_SHROUD_S3, DEFAULT_SOLVE_DEPTH, &LoathShroudValuator)
        .expect("solve Loath Shroud S3");
    let top_s3 = rep_s3.ranked_lines.first().expect("top S3 move");
    let hide2x_line = rep_s3
        .ranked_lines
        .iter()
        .find(|m| m.kind == "HIDE_2X_S")
        .expect("HIDE_2X_S ranked on S3");
    assert_eq!(
        hide2x_line.target_slot_id, "S1+S2",
        "2x Incurable Hide on Loath Shroud S3 MUST target S1+S2 (leaving S0 Bleed Dur as brick blocker), got {} (top={})",
        hide2x_line.target_slot_id, top_s3.kind
    );
    assert_eq!(
        top_s3.kind, "HIDE_2X_S",
        "2x Incurable Hide (blocking Bleed Dur -> 5c Cycle) must be #1 on Loath Shroud S3, got {}",
        top_s3.kind
    );

    // 3. Full Expectimax on P3/3 S2/3 Loath Shroud: Greater Exalt into S3 MUST beat premature single Incurable Hide!
    let rep_s2 = eng
        .solve_item_with_valuator(LOATH_SHROUD_S2, DEFAULT_SOLVE_DEPTH, &LoathShroudValuator)
        .expect("solve Loath Shroud S2");
    let exalt_s = rep_s2
        .ranked_lines
        .iter()
        .find(|m| m.kind == "EXALT_S" && !m.action.contains("Perfect"))
        .expect("Greater Exalt S3 ranked on S2");
    let hide_s1 = rep_s2
        .ranked_lines
        .iter()
        .find(|m| m.kind == "HIDE_S_35")
        .expect("Incurable Hide S ranked on S2");
    assert!(
        exalt_s.ev_d > hide_s1.ev_d,
        "Greater Exalt S3 ({:.2}d) MUST beat premature single-suffix Incurable Hide ({:.2}d) on P3/3 S2/3 Loath Shroud!",
        exalt_s.ev_d,
        hide_s1.ev_d
    );
}

/// INVARIANT #28 (Dread Caress `2S` Vaal Gloves `[FRAC/DESEC]` — Surgical 1-Sided Annul Lookahead + 1c Chaos Scrub):
/// 1. Case A (`P3/3 S1/3 [FRAC/DESEC]` with 0 removable Suffixes): `inner_rare_essence_mask` retains
///    `Essence of Horror` even when `unfrac_s == 0` at root, and `Orb of Annulment` (100% Prefix-only)
///    sees `2x Exalt S -> 0-Omen Horror -> Rib -> Unveil`, scoring strictly above `Sell As-Is`!
/// 2. Case B (`P3/3 S3/3 [FRAC/DESEC]` with 0 strong non-desecrated Prefixes): `Chaos Orb (1c)` IS
///    emitted and repeatable on fractured `[Desec]` bricks (keeping `[F] +28 Int` locked), strictly
///    beating `Orb of Annulment (10c)`.
#[test]
fn inv_28_surgical_annul_lookahead_and_fractured_desec_chaos_scrub() {
    use poe2_craft_solver::orbs::is_repeatable_chaos_base;
    use poe2_craft_solver::solver::{
        ACT_CHAOS_1C, DEFAULT_SOLVE_DEPTH, SolverPrices, legal_actions_with_pools,
    };
    use poe2_craft_solver::state::{
        CraftState, FAM_FLAT_ES, FAM_HYB_LIFE, FAM_PCT_ES, ItemMeta, LeafValuator, mod_fam,
        mod_side, mod_tier,
    };

    struct VaalGlovesHorrorValuator;
    impl LeafValuator for VaalGlovesHorrorValuator {
        fn eval_state(&self, st: &CraftState, _meta: &ItemMeta) -> (f64, f64) {
            let mut has_t1_pct = false;
            let mut has_flat_es = false;
            let mut has_hyb = false;
            for i in 0..(st.len as usize) {
                let m = st.mods[i];
                if mod_side(m) == 0 {
                    match mod_fam(m) {
                        FAM_PCT_ES if mod_tier(m) <= 2 => has_t1_pct = true,
                        FAM_FLAT_ES if mod_tier(m) <= 2 => has_flat_es = true,
                        FAM_HYB_LIFE => has_hyb = true,
                        _ => {}
                    }
                }
            }
            let horror = st.has_horror();
            let v = if has_t1_pct && has_flat_es && horror {
                34.0
            } else if has_t1_pct && has_flat_es {
                14.0
            } else if has_t1_pct && has_hyb && horror {
                6.0
            } else if has_t1_pct && has_hyb {
                4.5
            } else if has_t1_pct {
                3.2
            } else if has_flat_es && horror {
                12.0
            } else if has_flat_es {
                5.5
            } else {
                1.5
            };
            (v * 0.9, v)
        }
        fn label(&self) -> &'static str {
            "VaalGlovesHorrorValuator"
        }
    }

    let synth_json = r#"{
      "Gloves (INT)": {
        "prefix": [
          {"family": "DefencesPercent", "tiers": [{"ilvl": 75, "weight": 1500, "weight_known": true, "str": "(92—100)% increased Energy Shield"}]},
          {"family": "BaseLocalDefences", "tiers": [{"ilvl": 75, "weight": 1500, "weight_known": true, "str": "+(48—60) to maximum Energy Shield"}]},
          {"family": "BaseLocalDefencesAndLife", "tiers": [{"ilvl": 60, "weight": 1000, "weight_known": true, "str": "(33—38)% increased Energy Shield+(33—41) to maximum Life"}]},
          {"family": "IncreasedLife", "tiers": [{"ilvl": 44, "weight": 2000, "weight_known": true, "str": "+(80—99) to maximum Life"}]},
          {"family": "IncreasedMana", "tiers": [{"ilvl": 44, "weight": 2000, "weight_known": true, "str": "+(80—89) to maximum Mana"}]}
        ],
        "suffix": [
          {"family": "Intelligence", "tiers": [{"ilvl": 72, "weight": 2000, "weight_known": true, "str": "+(28—30) to Intelligence"}]},
          {"family": "FireResistance", "tiers": [{"ilvl": 72, "weight": 2000, "weight_known": true, "str": "+(36—40)% to Fire Resistance"}]},
          {"family": "ColdResistance", "tiers": [{"ilvl": 72, "weight": 2000, "weight_known": true, "str": "+(36—40)% to Cold Resistance"}]},
          {"family": "Dexterity", "tiers": [{"ilvl": 44, "weight": 2000, "weight_known": true, "str": "+(25—27) to Dexterity"}]},
          {"family": "LifeLeech", "tiers": [{"ilvl": 50, "weight": 2000, "weight_known": true, "str": "Leech (9—9.9)% of Physical Attack Damage as Life"}]}
        ],
        "desecrated_prefix": [
          {"family": "BaseLocalDefences", "ilvl": 65, "weight": 1500, "str": "+(48—60) to maximum Energy Shield"},
          {"family": "IncreasedLife", "ilvl": 65, "weight": 2000, "str": "+(80—99) to maximum Life"}
        ],
        "perfect_essence": [
          {"gen": "suffix", "ilvl": 1, "name": "Essence of Horror", "family": "SocketedAugmentEffect", "str": "60% increased effect of Socketed Augment Items"},
          {"gen": "prefix", "ilvl": 65, "name": "Prismatic Alloy", "family": "AddedEleDmg", "str": "Adds (10—15) to (20—25) Fire damage to Attacks"},
          {"gen": "prefix", "ilvl": 65, "name": "Adaptive Alloy", "family": "AddedColdDmg", "str": "Adds (10—15) to (20—25) Cold damage to Attacks"},
          {"gen": "prefix", "ilvl": 65, "name": "Runic Alloy", "family": "AddedLightDmg", "str": "Adds (1—5) to (30—35) Lightning damage to Attacks"},
          {"gen": "prefix", "ilvl": 65, "name": "Expansive Alloy", "family": "AddedPhysDmg", "str": "Adds (8—12) to (16—20) Physical damage to Attacks"},
          {"gen": "prefix", "ilvl": 65, "name": "Protective Alloy", "family": "IncreasedLife", "str": "+(70—80) to maximum Life"}
        ]
      }
    }"#;
    let synth_db = Poe2Db::load_from_str(synth_json).expect("parse inv_28 synth db");

    const DREAD_CARESS_A: &str = "\
Item Class: Gloves
Rarity: Rare
Dread Caress
Vaal Gloves
--------
Quality: +2% (augmented)
Energy Shield: 120 (augmented)
--------
Sockets: S S
--------
Item Level: 82
--------
{ Prefix Modifier \"Unassailable\" (Tier: 1) — Energy Shield }
94(92-100)% increased Energy Shield
{ Prefix Modifier \"Robust\" (Tier: 4) — Life }
+91(80-99) to maximum Life
{ Desecrated Prefix Modifier \"Exarch's\" (Tier: 2) — Life, Energy Shield }
37(33-38)% increased Energy Shield
+33(33-41) to maximum Life
{ Fractured Suffix Modifier \"of the Savant\" (Tier: 2) — Attribute }
+28(28-30) to Intelligence
--------
Fractured Item";

    const DREAD_CARESS_B: &str = "\
Item Class: Gloves
Rarity: Rare
Dread Caress
Vaal Gloves
--------
Quality: +2% (augmented)
Energy Shield: 71 (augmented)
--------
Sockets: S S
--------
Item Level: 82
--------
{ Prefix Modifier \"Robust\" (Tier: 4) — Life }
+91(80-99) to maximum Life
{ Desecrated Prefix Modifier \"Exarch's\" (Tier: 2) — Life, Energy Shield }
37(33-38)% increased Energy Shield
+33(33-41) to maximum Life
{ Prefix Modifier \"Opalescent\" (Tier: 3) — Mana }
+80(80-89) to maximum Mana
{ Fractured Suffix Modifier \"of the Savant\" (Tier: 2) — Attribute }
+28(28-30) to Intelligence
{ Suffix Modifier \"of the Leopard\" (Tier: 4) — Attribute }
+25(25-27) to Dexterity
{ Suffix Modifier \"of the Vampire\" (Tier: 1) — Life, Physical, Attack }
Leech 9.54(9-9.9)% of Physical Attack Damage as Life
--------
Fractured Item";

    let pr = SolverPrices::test_fixture();
    let mut eng = CraftSolverEngine::from_parts(None, synth_db.clone(), pr.clone());

    // Case A: 100% Prefix-only Annul on P3/3 S1/3 [FRAC/DESEC] must see Horror + Rib upside and beat Sell!
    let rep_a = eng
        .solve_item_with_valuator(DREAD_CARESS_A, DEFAULT_SOLVE_DEPTH, &VaalGlovesHorrorValuator)
        .expect("solve Dread Caress A");
    let annul_a = rep_a
        .ranked_lines
        .iter()
        .find(|m| m.kind == "ANNUL")
        .expect("ANNUL must be ranked on Dread Caress A");
    let sell_a = rep_a
        .ranked_lines
        .iter()
        .find(|m| m.kind == "STOP")
        .expect("STOP must be ranked on Dread Caress A");
    assert!(
        annul_a.ev_d > sell_a.ev_d + 1.0,
        "100% Prefix-only Orb of Annulment ({:.2}d) must see 2x Exalt -> Horror -> Rib continuation and beat Sell ({:.2}d)!",
        annul_a.ev_d,
        sell_a.ev_d
    );

    // Case B: Fractured 6-mod [Desec] brick with 0 strong non-desecrated Prefixes MUST emit repeatable Chaos Orb (1c) and beat Annul!
    let parsed_b = parse_poe2_item(DREAD_CARESS_B, &synth_db).expect("parse Dread Caress B");
    let (st_b, meta_b) = state_from_parsed(&parsed_b);
    let (gloves_pools, _) = synth_db.build_mod_pools("Gloves (INT)", 82);
    let mut acts_b = Vec::new();
    legal_actions_with_pools(&st_b, &meta_b, &pr, Some(&gloves_pools), &mut acts_b);
    assert!(
        acts_b.iter().any(|a| a.kind == ACT_CHAOS_1C && a.target_idx == -1),
        "Fractured 6-mod [Desec] brick MUST emit Regular Chaos Orb (1c)!"
    );
    assert!(
        is_repeatable_chaos_base(&st_b, &meta_b),
        "Fractured 6-mod [Desec] brick with 0 strong non-desecrated prefixes MUST be a repeatable Chaos base!"
    );
    let rep_b = eng
        .solve_item_with_valuator(DREAD_CARESS_B, DEFAULT_SOLVE_DEPTH, &VaalGlovesHorrorValuator)
        .expect("solve Dread Caress B");
    let top_b = rep_b.ranked_lines.first().expect("top move B");
    let annul_b = rep_b
        .ranked_lines
        .iter()
        .find(|m| m.kind == "ANNUL")
        .expect("ANNUL ranked on B");
    assert_eq!(
        top_b.kind, "CHAOS_1C",
        "Chaos Orb (1c) MUST be #1 on fractured [Desec] brick Dread Caress B, got {} ({:.2}d)",
        top_b.kind, top_b.ev_d
    );
    assert!(
        top_b.ev_d > annul_b.ev_d,
        "Chaos Orb (1c) ({:.2}d) MUST strictly beat Orb of Annulment ({:.2}d) on Dread Caress B!",
        top_b.ev_d,
        annul_b.ev_d
    );
}

/// INVARIANT #29 (Victory Grasp `2S` Gloves `2`-Fractured Prefixes — Post-Cycle Horror Finisher Before Premature Horror):
/// 1. On `2S` Gloves with `P1+P2` Fractured, `P3 = T6 32% ES`, `S1-S3` full unfractured, `0` Crafted mods:
///    `ESSENCE_DESEC_CYCLE_P` (`Prismatic Alloy + Sinistral Necromancy + Preserved Rib`) MUST value each
///    kept Prefix hit WITH the guaranteed `0-Omen Essence of Horror` finisher afterward and strictly crush
///    premature `Essence of Horror` (which would burn the `1/1 Crafted` cap and block the Prefix loop!).
/// 2. Once `P3` ALREADY has `T1 96% ES`, `ESSENCE_DESEC_CYCLE_P` MUST NOT recommend cycling away `T1 96% ES`;
///    `Essence of Horror` wins cleanly instead!
#[test]
fn inv_29_prefix_cycle_post_horror_finisher_before_premature_horror() {
    use poe2_craft_solver::solver::{DEFAULT_SOLVE_DEPTH, SolverPrices};
    use poe2_craft_solver::state::{
        CraftState, FAM_FLAT_ES, FAM_PCT_ES, ItemMeta, LeafValuator, mod_fam, mod_side, mod_tier,
    };

    struct VictoryGraspValuator;
    impl LeafValuator for VictoryGraspValuator {
        fn eval_state(&self, st: &CraftState, _meta: &ItemMeta) -> (f64, f64) {
            let mut has_flat = false;
            let mut has_t1_pct = false;
            for i in 0..(st.len as usize) {
                let m = st.mods[i];
                if mod_side(m) == 0 {
                    match mod_fam(m) {
                        FAM_FLAT_ES if mod_tier(m) <= 2 => has_flat = true,
                        FAM_PCT_ES if mod_tier(m) <= 2 => has_t1_pct = true,
                        _ => {}
                    }
                }
            }
            let horror = st.has_horror();
            let v = if has_flat && has_t1_pct && horror {
                32.0
            } else if has_flat && has_t1_pct {
                10.0
            } else if has_flat && horror {
                7.5
            } else if has_flat {
                5.5
            } else {
                2.0
            };
            (v * 0.9, v)
        }
        fn label(&self) -> &'static str {
            "VictoryGraspValuator"
        }
    }

    let synth_json = r#"{
      "Gloves (INT)": {
        "prefix": [
          {"family": "DefencesPercent", "tiers": [
            {"ilvl": 75, "weight": 2000, "weight_known": true, "str": "(92—100)% increased Energy Shield"},
            {"ilvl": 20, "weight": 1000, "weight_known": true, "str": "(27—42)% increased Energy Shield"}
          ]},
          {"family": "BaseLocalDefences", "tiers": [{"ilvl": 75, "weight": 1500, "weight_known": true, "str": "+(48—60) to maximum Energy Shield"}]},
          {"family": "LocalAddedPhysicalDamage", "tiers": [{"ilvl": 45, "weight": 1500, "weight_known": true, "str": "Adds (7—11) to (14—20) Physical Damage to Attacks"}]},
          {"family": "IncreasedLife", "tiers": [{"ilvl": 44, "weight": 3000, "weight_known": true, "str": "+(80—99) to maximum Life"}]},
          {"family": "IncreasedMana", "tiers": [{"ilvl": 44, "weight": 3000, "weight_known": true, "str": "+(80—89) to maximum Mana"}]},
          {"family": "LocalAddedFireDamage", "tiers": [{"ilvl": 45, "weight": 2500, "weight_known": true, "str": "Adds (10—15) to (20—25) Fire damage to Attacks"}]},
          {"family": "LocalAddedColdDamage", "tiers": [{"ilvl": 45, "weight": 2500, "weight_known": true, "str": "Adds (10—15) to (20—25) Cold damage to Attacks"}]},
          {"family": "LocalAddedLightningDamage", "tiers": [{"ilvl": 45, "weight": 2500, "weight_known": true, "str": "Adds (1—5) to (30—35) Lightning damage to Attacks"}]},
          {"family": "IncreasedAccuracy", "tiers": [{"ilvl": 45, "weight": 2500, "weight_known": true, "str": "+(200—250) to Accuracy Rating"}]}
        ],
        "suffix": [
          {"family": "FireResistance", "tiers": [{"ilvl": 72, "weight": 2000, "weight_known": true, "str": "+(41—45)% to Fire Resistance"}]},
          {"family": "ColdResistance", "tiers": [{"ilvl": 72, "weight": 2000, "weight_known": true, "str": "+(41—45)% to Cold Resistance"}]},
          {"family": "Intelligence", "tiers": [{"ilvl": 72, "weight": 2000, "weight_known": true, "str": "+(28—30) to Intelligence"}]}
        ],
        "desecrated_prefix": [
          {"family": "DefencesPercent", "ilvl": 65, "weight": 2000, "str": "(92—100)% increased Energy Shield"},
          {"family": "IncreasedLife", "ilvl": 65, "weight": 4000, "str": "+(80—99) to maximum Life"},
          {"family": "IncreasedMana", "ilvl": 65, "weight": 4000, "str": "+(80—89) to maximum Mana"},
          {"family": "IncreasedAccuracy", "ilvl": 65, "weight": 4000, "str": "+(200—250) to Accuracy Rating"}
        ],
        "perfect_essence": [
          {"gen": "suffix", "ilvl": 1, "name": "Essence of Horror", "family": "SocketedAugmentEffect", "str": "60% increased effect of Socketed Augment Items"},
          {"gen": "prefix", "ilvl": 65, "name": "Prismatic Alloy", "family": "ElementalAilmentEffect", "str": "(15—20)% increased Magnitude of Elemental Ailments you inflict"}
        ]
      }
    }"#;
    let synth_db = Poe2Db::load_from_str(synth_json).expect("parse inv_29 synth db");

    const VICTORY_GRASP_UNFINISHED: &str = "\
Item Class: Gloves
Rarity: Rare
Victory Grasp
Opulent Gloves
--------
Energy Shield: 128 (augmented)
--------
Sockets: S S
--------
Item Level: 82
--------
{ Fractured Prefix Modifier \"Razor-sharp\" (Tier: 3) — Damage, Physical, Attack }
Adds 8(7-11) to 17(14-20) Physical Damage to Attacks
{ Fractured Prefix Modifier \"Blazing\" (Tier: 1) — Energy Shield }
+49(48-60) to maximum Energy Shield
{ Prefix Modifier \"Strong-Willed\" (Tier: 6) — Energy Shield }
32(27-42)% increased Energy Shield
{ Suffix Modifier \"of Tzteosh\" (Tier: 1) — Elemental, Fire, Resistance }
+44(41-45)% to Fire Resistance
{ Suffix Modifier \"of Haast\" (Tier: 1) — Elemental, Cold, Resistance }
+43(41-45)% to Cold Resistance
{ Suffix Modifier \"of the Savant\" (Tier: 2) — Attribute }
+29(28-30) to Intelligence
--------
Fractured Item";

    const VICTORY_GRASP_FINISHED_P3: &str = "\
Item Class: Gloves
Rarity: Rare
Victory Grasp
Opulent Gloves
--------
Energy Shield: 240 (augmented)
--------
Sockets: S S
--------
Item Level: 82
--------
{ Fractured Prefix Modifier \"Razor-sharp\" (Tier: 3) — Damage, Physical, Attack }
Adds 8(7-11) to 17(14-20) Physical Damage to Attacks
{ Fractured Prefix Modifier \"Blazing\" (Tier: 1) — Energy Shield }
+49(48-60) to maximum Energy Shield
{ Prefix Modifier \"Unassailable\" (Tier: 1) — Energy Shield }
96(92-100)% increased Energy Shield
{ Suffix Modifier \"of Tzteosh\" (Tier: 1) — Elemental, Fire, Resistance }
+44(41-45)% to Fire Resistance
{ Suffix Modifier \"of Haast\" (Tier: 1) — Elemental, Cold, Resistance }
+43(41-45)% to Cold Resistance
{ Suffix Modifier \"of the Savant\" (Tier: 2) — Attribute }
+29(28-30) to Intelligence
--------
Fractured Item";

    let mut eng = CraftSolverEngine::from_parts(None, synth_db, SolverPrices::test_fixture());

    // 1. Unfinished P3 (T6 32% ES): ESSENCE_DESEC_CYCLE_P MUST be #1 and crush premature Essence of Horror!
    let rep_unfin = eng
        .solve_item_with_valuator(VICTORY_GRASP_UNFINISHED, DEFAULT_SOLVE_DEPTH, &VictoryGraspValuator)
        .expect("solve unfinished Victory Grasp");
    let top_unfin = rep_unfin.ranked_lines.first().expect("top unfinished");
    let horror_unfin = rep_unfin
        .ranked_lines
        .iter()
        .find(|m| m.action.contains("Essence of Horror"))
        .expect("Essence of Horror ranked on unfinished Victory Grasp");
    let dbg_unfin: Vec<String> = rep_unfin
        .ranked_lines
        .iter()
        .map(|m| format!("{} | {} | ev={:.2}d cost={:.2}d", m.kind, m.action, m.ev_d, m.cost_d))
        .collect();
    assert_eq!(
        top_unfin.kind,
        "ESSENCE_DESEC_CYCLE_P",
        "Prefix Essence-Desecration Cycle MUST be #1 before premature Essence of Horror, got {} ({:.2}d)\nlines:\n{}",
        top_unfin.kind,
        top_unfin.ev_d,
        dbg_unfin.join("\n")
    );
    assert!(
        top_unfin.ev_d > horror_unfin.ev_d + 8.0,
        "Prefix Cycle with post-Horror finisher ({:.2}d) must crush premature Essence of Horror ({:.2}d)!",
        top_unfin.ev_d,
        horror_unfin.ev_d
    );

    // 2. Already-finished P3 (T1 96% ES): MUST NOT cycle away T1 96% ES; Essence of Horror wins!
    let rep_fin = eng
        .solve_item_with_valuator(VICTORY_GRASP_FINISHED_P3, DEFAULT_SOLVE_DEPTH, &VictoryGraspValuator)
        .expect("solve finished P3 Victory Grasp");
    let top_fin = rep_fin.ranked_lines.first().expect("top finished");
    assert!(
        top_fin.action.contains("Essence of Horror"),
        "Once P3 already has T1 96% ES, Essence of Horror MUST be #1 (never cycling away T1 %ES), got {} ({:.2}d)",
        top_fin.action,
        top_fin.ev_d
    );
    assert!(
        !rep_fin
            .ranked_lines
            .iter()
            .any(|m| m.kind == "ESSENCE_DESEC_CYCLE_P"),
        "Already-finished T1 96% ES P3 must NOT emit a pointless ESSENCE_DESEC_CYCLE_P!"
    );
}

/// INVARIANT #30 (Mega-Investment Audit Bugs #1 & #2a):
/// 1. When 2 dead suffixes already exist alongside a rolled good suffix (+38% Ele Res),
///    `ACT_HIDE_2X_S` MUST target ONLY the 2 dead suffixes (NEVER veiling +38% Ele Res),
///    and on open-S3 `Vile Robe`, `Greater Exalt` branches hitting Ele Res MUST strictly beat
///    dead-suffix branches without collapsing all branches to identical EV.
/// 2. On `Whittling + Dextral Erasure` sniping a dead suffix (`58% reduced Duration of Bleeding on You`),
///    junk/dead rerolls MUST stay in a distinct `"Miss / Junk Suffix"` bucket (never lumped into
///    `"Ele Res / Int"`), and `next_steps` MUST NEVER recycle the removed mod's text for newly rolled
///    `FAM_DEAD_S` mods.
#[test]
fn inv_30_hide_2x_dead_target_monotonicity_and_whittle_junk_bucket_labels() {
    use poe2_craft_solver::solver::{
        ACT_HIDE_2X_S, DEFAULT_SOLVE_DEPTH, SolverPrices, legal_actions_with_pools,
    };
    use poe2_craft_solver::state::{
        CraftState, FAM_DEAD_S, FAM_DESEC_S, FAM_ES_RECHARGE, FAM_GOOD_CHAOS_RES, FAM_GOOD_INT,
        FAM_GOOD_RES, FAM_GOOD_RES_T1, FLG_DESEC, ItemMeta, LeafValuator, mod_fam, mod_flags,
        mod_side, mod_val,
    };

    struct BodyResValuator;
    impl LeafValuator for BodyResValuator {
        fn eval_state(&self, st: &CraftState, _meta: &ItemMeta) -> (f64, f64) {
            let mut score = 0.0f64;
            for i in 0..(st.len as usize) {
                let m = st.mods[i];
                if mod_side(m) != 1 {
                    continue;
                }
                let f = mod_fam(m);
                let v = mod_val(m) as f64;
                if (mod_flags(m) & FLG_DESEC) != 0 && f == FAM_DESEC_S {
                    score += 51.0;
                } else if matches!(f, FAM_GOOD_RES_T1 | FAM_GOOD_RES) {
                    score += v.max(30.0);
                } else if f == FAM_GOOD_CHAOS_RES {
                    score += 2.0 * v.max(18.0);
                } else if f == FAM_GOOD_INT {
                    score += 1.05 * v.max(25.0);
                } else if f == FAM_ES_RECHARGE {
                    score += 1.35 * v.max(18.0);
                }
            }
            let v = 20.0 + score * 0.22;
            (v * 0.9, v)
        }
        fn label(&self) -> &'static str {
            "BodyResValuator"
        }
    }

    let synth_json = r#"{
      "Body Armour (INT)": {
        "prefix": [
          {"family": "Spirit", "tiers": [{"ilvl": 50, "weight": 500, "weight_known": true, "str": "+(47—50) to Spirit"}, {"ilvl": 76, "weight": 500, "weight_known": true, "str": "+(57—61) to Spirit"}]},
          {"family": "DefencesPercent", "tiers": [{"ilvl": 60, "weight": 1000, "weight_known": true, "str": "(80—91)% increased Energy Shield"}, {"ilvl": 75, "weight": 1000, "weight_known": true, "str": "(101—110)% increased Energy Shield"}]},
          {"family": "BaseLocalDefences", "tiers": [{"ilvl": 54, "weight": 1000, "weight_known": true, "str": "+(61—73) to maximum Energy Shield"}, {"ilvl": 79, "weight": 1000, "weight_known": true, "str": "+(91—96) to maximum Energy Shield"}]}
        ],
        "suffix": [
          {"family": "AttributeRequirements", "tiers": [
            {"ilvl": 74, "weight": 2000, "weight_known": true, "str": "35% reduced Attribute Requirements"}
          ]},
          {"family": "LifeRegeneration", "tiers": [
            {"ilvl": 52, "weight": 5000, "weight_known": true, "str": "(18.1—23) Life Regeneration per second"}
          ]},
          {"family": "ReducedAilmentDuration", "tiers": [
            {"ilvl": 76, "weight": 5000, "weight_known": true, "str": "(56—60)% reduced Duration of Bleeding on You"}
          ]},
          {"family": "FireResistance", "tiers": [
            {"ilvl": 44, "weight": 2000, "weight_known": true, "str": "+(26—30)% to Fire Resistance"},
            {"ilvl": 55, "weight": 2500, "weight_known": true, "str": "+(31—35)% to Fire Resistance"},
            {"ilvl": 60, "weight": 3000, "weight_known": true, "str": "+(36—40)% to Fire Resistance"},
            {"ilvl": 82, "weight": 3000, "weight_known": true, "str": "+(41—45)% to Fire Resistance"}
          ]},
          {"family": "ColdResistance", "tiers": [
            {"ilvl": 44, "weight": 2000, "weight_known": true, "str": "+(26—30)% to Cold Resistance"},
            {"ilvl": 55, "weight": 2500, "weight_known": true, "str": "+(31—35)% to Cold Resistance"},
            {"ilvl": 60, "weight": 3000, "weight_known": true, "str": "+(36—40)% to Cold Resistance"},
            {"ilvl": 82, "weight": 3000, "weight_known": true, "str": "+(41—45)% to Cold Resistance"}
          ]},
          {"family": "LightningResistance", "tiers": [
            {"ilvl": 44, "weight": 2000, "weight_known": true, "str": "+(26—30)% to Lightning Resistance"},
            {"ilvl": 55, "weight": 2500, "weight_known": true, "str": "+(31—35)% to Lightning Resistance"},
            {"ilvl": 60, "weight": 3000, "weight_known": true, "str": "+(36—40)% to Lightning Resistance"},
            {"ilvl": 82, "weight": 3000, "weight_known": true, "str": "+(41—45)% to Lightning Resistance"}
          ]},
          {"family": "Intelligence", "tiers": [
            {"ilvl": 44, "weight": 1800, "weight_known": true, "str": "+(21—24) to Intelligence"},
            {"ilvl": 60, "weight": 2500, "weight_known": true, "str": "+(27—30) to Intelligence"}
          ]},
          {"family": "EnergyShieldRegeneration", "tiers": [
            {"ilvl": 55, "weight": 2000, "weight_known": true, "str": "(20—23)% increased Energy Shield Recharge Rate"}
          ]},
          {"family": "ChaosResistance", "tiers": [
            {"ilvl": 44, "weight": 700, "weight_known": true, "str": "+(12—15)% to Chaos Resistance"},
            {"ilvl": 68, "weight": 800, "weight_known": true, "str": "+(24—27)% to Chaos Resistance"}
          ]}
        ],
        "desecrated_suffix": [
          {"family": "DualFireChaosResistance", "ilvl": 65, "weight": 1200, "str": "+(13—17)% to Fire and Chaos Resistances"},
          {"family": "ReducedAilmentDuration", "ilvl": 65, "weight": 4000, "str": "(56—60)% reduced Duration of Bleeding on You"}
        ],
        "perfect_essence": [
          {"gen": "suffix", "ilvl": 65, "name": "Cyclonic Alloy", "family": "PresenceRadius", "str": "20% increased Presence Area of Effect"}
        ]
      }
    }"#;
    let synth_db = Poe2Db::load_from_str(synth_json).expect("parse inv_30 synth db");
    let pr = SolverPrices::test_fixture();

    // Part 1: C1 + +38% Fire Res (2 dead suffixes + 1 good suffix) -> ACT_HIDE_2X_S must ONLY target the 2 dead suffixes!
    const C1_PLUS_RES: &str = "\
Item Class: Body Armours
Rarity: Rare
Loath Shroud
Vile Robe
--------
Quality: +20% (augmented)
Energy Shield: 549 (augmented)
--------
Sockets: S S S
--------
Item Level: 80
--------
{ Prefix Modifier \"Queen's\" (Tier: 1) }
+60(57-61) to Spirit
{ Prefix Modifier \"Indomitable\" (Tier: 3) — Energy Shield }
89(80-91)% increased Energy Shield
{ Prefix Modifier \"Dazzling\" (Tier: 4) — Energy Shield }
+71(61-73) to maximum Energy Shield
{ Suffix Modifier \"of the Proficient\" (Tier: 1) }
35% reduced Attribute Requirements
{ Suffix Modifier \"of Recuperation\" (Tier: 4) — Life }
20.5(18.1-23) Life Regeneration per second
{ Suffix Modifier \"of the Furnace\" (Tier: 2) — Elemental, Fire, Resistance }
+38(36-40)% to Fire Resistance";

    let parsed_c1_res = parse_poe2_item(C1_PLUS_RES, &synth_db).expect("parse C1+Res");
    let (st_c1_res, meta_c1_res) = state_from_parsed(&parsed_c1_res);
    let (pools_80, _) = synth_db.build_mod_pools("Body Armour (INT)", 80);
    let mut acts = Vec::new();
    legal_actions_with_pools(&st_c1_res, &meta_c1_res, &pr, Some(&pools_80), &mut acts);
    let hide2x_g: Vec<_> = acts
        .iter()
        .copied()
        .filter(|a| a.kind == ACT_HIDE_2X_S && !a.grade_perfect)
        .collect();
    assert_eq!(
        hide2x_g.len(),
        1,
        "2 dead + 1 good suffix must emit exactly 1 Greater HIDE_2X_S pair targeting the 2 dead mods"
    );
    let i1 = ((hide2x_g[0].target_idx >> 3) & 7) as usize;
    let i2 = (hide2x_g[0].target_idx & 7) as usize;
    assert_eq!(mod_fam(st_c1_res.mods[i1]), FAM_DEAD_S, "1st target must be dead suffix");
    assert_eq!(mod_fam(st_c1_res.mods[i2]), FAM_DEAD_S, "2nd target must be dead suffix");

    // Part 2: Open-S3 C1 under Greater Exalt -> good Ele Res branch strictly beats Miss / Junk Suffix branch!
    const C1_OPEN_S3: &str = "\
Item Class: Body Armours
Rarity: Rare
Loath Shroud
Vile Robe
--------
Quality: +20% (augmented)
Energy Shield: 549 (augmented)
--------
Sockets: S S S
--------
Item Level: 80
--------
{ Prefix Modifier \"Queen's\" (Tier: 1) }
+60(57-61) to Spirit
{ Prefix Modifier \"Indomitable\" (Tier: 3) — Energy Shield }
89(80-91)% increased Energy Shield
{ Prefix Modifier \"Dazzling\" (Tier: 4) — Energy Shield }
+71(61-73) to maximum Energy Shield
{ Suffix Modifier \"of the Proficient\" (Tier: 1) }
35% reduced Attribute Requirements
{ Suffix Modifier \"of Recuperation\" (Tier: 4) — Life }
20.5(18.1-23) Life Regeneration per second";

    let mut eng = CraftSolverEngine::from_parts(None, synth_db, pr);
    let rep_c1 = eng
        .solve_item_with_valuator(C1_OPEN_S3, DEFAULT_SOLVE_DEPTH, &BodyResValuator)
        .expect("solve C1 open S3");
    let exalt_line = rep_c1
        .ranked_lines
        .iter()
        .find(|m| m.kind == "EXALT_S" && !m.action.contains("Perfect"))
        .expect("Greater Exalt S3 ranked on C1");
    let good_ev = exalt_line
        .outcomes
        .iter()
        .filter(|o| o.label.contains("Ele Res") || o.label.contains("Int"))
        .map(|o| o.ev_from_here_d)
        .fold(f64::NEG_INFINITY, f64::max);
    let junk_ev = exalt_line
        .outcomes
        .iter()
        .find(|o| o.label.contains("Miss / Junk Suffix"))
        .map(|o| o.ev_from_here_d)
        .expect("Greater Exalt must separate Miss / Junk Suffix bucket");
    assert!(
        good_ev > junk_ev + 0.01,
        "Greater Exalt Ele Res/Int branch ({good_ev:.2}d) must strictly beat Miss / Junk Suffix ({junk_ev:.2}d) without collapsing!"
    );
    for o in &exalt_line.outcomes {
        for step in &o.next_steps {
            assert!(
                !step.contains("2x Incurable Hide (+") && !step.contains("Ele Res + Low-tier"),
                "2x Incurable Hide must NEVER veil a newly rolled good suffix: got '{step}'"
            );
        }
    }

    // Part 3: C3 Whittling + Dextral Erasure -> distinct Miss / Junk Suffix bucket & zero removed-mod label recycling!
    const C3_WHITTLE: &str = "\
Item Class: Body Armours
Rarity: Rare
Dire Wrap
Vile Robe
--------
Quality: +20% (augmented)
Energy Shield: 750 (augmented)
--------
Sockets: S S S
--------
Item Level: 82
--------
{ Prefix Modifier \"Resplendent\" (Tier: 1) — Energy Shield }
+95(91-96) to maximum Energy Shield
{ Prefix Modifier \"Unfaltering\" (Tier: 1) — Energy Shield }
108(101-110)% increased Energy Shield
{ Desecrated Prefix Modifier \"Countess'\" (Tier: 4) }
+50(47-50) to Spirit
{ Suffix Modifier \"of Tzteosh\" (Tier: 1) — Elemental, Fire, Resistance }
+43(41-45)% to Fire Resistance
{ Suffix Modifier \"of Haast\" (Tier: 1) — Elemental, Cold, Resistance }
+42(41-45)% to Cold Resistance
{ Suffix Modifier \"of Staunching\" (Tier: 1) — Ailment }
58(56-60)% reduced Duration of Bleeding on You";

    let rep_c3 = eng
        .solve_item_with_valuator(C3_WHITTLE, DEFAULT_SOLVE_DEPTH, &BodyResValuator)
        .expect("solve C3");
    let wh_line = rep_c3
        .ranked_lines
        .iter()
        .find(|m| m.kind == "WHITTLE_ERASURE_S")
        .expect("WHITTLE_ERASURE_S ranked on C3");
    let junk_bucket = wh_line
        .outcomes
        .iter()
        .find(|o| o.label.contains("Miss / Junk Suffix"))
        .expect("Whittling + Dextral Erasure must emit distinct Miss / Junk Suffix bucket");
    assert!(
        junk_bucket.prob >= 0.25,
        "Miss / Junk Suffix bucket must carry the dead-suffix probability mass, got p={:.3}",
        junk_bucket.prob
    );
    for o in &wh_line.outcomes {
        if o.label.contains("Ele Res") {
            assert!(
                o.prob < 0.75,
                "Ele Res bucket must NOT swallow dead-suffix rerolls into p={:.3}",
                o.prob
            );
        }
        for step in &o.next_steps {
            assert!(
                !step.contains("58% reduced Duration of Bleeding on You"),
                "next_steps MUST NEVER recycle removed dead mod text for newly rolled FAM_DEAD_S: got '{step}'"
            );
        }
    }
}

#[test]
fn poe2_1_0_1_patch_rules_regression() {
    let pr = SolverPrices::test_fixture();
    let mut acts = Vec::new();
    let rare_with_dead_s = CraftState::from_slice(&[
        pack_mod(0, FAM_GOOD_LIFE, 1, 50, 80, 0),
        pack_mod(1, FAM_DEAD_S, 4, 20, 0, 0),
    ]);

    // 1. Bloodvial of Eldra unlocked on Focus, Tower Shield, Crest Shield, Targe, and Buckler (ilvl >= 65)
    let json_1_0_1 = r#"{
        "Focus": {
            "prefix": [{"family": "DefencesPercent", "tiers": [{"ilvl": 65, "weight": 1000, "weight_known": true, "str": "(92—100)% increased Energy Shield", "name": "Unassailable"}]}],
            "suffix": [{"family": "LifeRegeneration", "tiers": [{"ilvl": 20, "weight": 1000, "weight_known": true, "str": "4 Life Regeneration per second", "name": "of the Newt"}]}],
            "bloodmark": [
                {"gen": "suffix", "ilvl": 65, "weight": 1000, "weight_known": false, "family": "FocusEldra1", "str": "Corrupted Blood cannot be inflicted on you"},
                {"gen": "suffix", "ilvl": 65, "weight": 1000, "weight_known": false, "family": "FocusEldra2", "str": "10% increased Light Radius"}
            ]
        },
        "Tower Shield": {
            "prefix": [{"family": "FlatAR", "tiers": [{"ilvl": 60, "weight": 1000, "weight_known": true, "str": "+120 to Armour", "name": "Carapaced"}]}],
            "suffix": [{"family": "LifeRegeneration", "tiers": [{"ilvl": 20, "weight": 1000, "weight_known": true, "str": "4 Life Regeneration per second", "name": "of the Newt"}]}],
            "bloodmark": [
                {"gen": "suffix", "ilvl": 65, "weight": 1000, "weight_known": false, "family": "ShieldEldra1", "str": "Corrupted Blood cannot be inflicted on you"}
            ]
        },
        "Crest Shield": {
            "prefix": [{"family": "FlatAR", "tiers": [{"ilvl": 60, "weight": 1000, "weight_known": true, "str": "+120 to Armour", "name": "Carapaced"}]}],
            "suffix": [{"family": "LifeRegeneration", "tiers": [{"ilvl": 20, "weight": 1000, "weight_known": true, "str": "4 Life Regeneration per second", "name": "of the Newt"}]}],
            "bloodmark": []
        },
        "Buckler": {
            "prefix": [{"family": "FlatEV", "tiers": [{"ilvl": 60, "weight": 1000, "weight_known": true, "str": "+120 to Evasion Rating", "name": "Fleet"}]}],
            "suffix": [{"family": "LifeRegeneration", "tiers": [{"ilvl": 20, "weight": 1000, "weight_known": true, "str": "4 Life Regeneration per second", "name": "of the Newt"}]}],
            "bloodmark": [
                {"gen": "suffix", "ilvl": 65, "weight": 1000, "weight_known": false, "family": "BucklerEldra1", "str": "+(36—40)% to Fire Resistance"}
            ]
        }
    }"#;
    let db_1_0_1 = Poe2Db::load_from_str(json_1_0_1).expect("load 1.0.1 fixture");

    for (sk, sid) in [
        ("Focus", SLOT_FOCUS),
        ("Tower Shield", SLOT_SHIELD),
        ("Buckler", SLOT_SHIELD),
    ] {
        let (pools64, _) = db_1_0_1.build_mod_pools(sk, 64);
        let meta64 = ItemMeta {
            slot_id: sid,
            slot_key_idx: slot_key_to_canonical_idx(sk),
            ilvl: 64,
            ..ItemMeta::default()
        };
        legal_actions_with_pools(&rare_with_dead_s, &meta64, &pr, Some(&pools64), &mut acts);
        assert!(
            !acts.iter().any(|a| a.kind == ACT_ELDRA),
            "Bloodvial of Eldra must stay blocked at ilvl 64 on {sk}"
        );

        let (pools82, _) = db_1_0_1.build_mod_pools(sk, 82);
        let meta82 = ItemMeta {
            slot_id: sid,
            slot_key_idx: slot_key_to_canonical_idx(sk),
            ilvl: 82,
            ..ItemMeta::default()
        };
        legal_actions_with_pools(&rare_with_dead_s, &meta82, &pr, Some(&pools82), &mut acts);
        let eldra = acts
            .iter()
            .find(|a| a.kind == ACT_ELDRA)
            .unwrap_or_else(|| panic!("Bloodvial of Eldra MUST be legal at ilvl 82 on {sk}"));
        let lbl = action_label_with_pools(&rare_with_dead_s, eldra, &meta82, &pr, Some(&pools82));
        assert!(
            lbl.contains("Bloodvial of Eldra"),
            "Expected Bloodvial of Eldra label on {sk}, got: {lbl}"
        );
        // Abyssal Lord Omens must STILL be strictly blocked on Focus/Shield/Buckler!
        assert!(
            !acts.iter().any(|a| a.kind == ACT_LORD_DESEC),
            "Abyssal Lord Omens MUST stay blocked on {sk}"
        );
    }

    // Pre-sync empty bloodmark table on Crest Shield safely suppresses ACT_ELDRA and explains 1.0.1 sync
    let crest_txt = concat!(
        "Item Class: Shields\n",
        "Rarity: Rare\n",
        "Aegis Bastion\n",
        "Empyreal Crest Shield\n",
        "--------\n",
        "Armour: 120\n",
        "Energy Shield: 45\n",
        "--------\n",
        "Item Level: 82\n",
        "--------\n",
        "+80 to maximum Life\n",
        "4 Life Regeneration per second\n",
    );
    let crest_parsed = parse_poe2_item(crest_txt, &db_1_0_1).expect("parse crest shield");
    let (crest_pools, _) = db_1_0_1.build_mod_pools("Crest Shield", 82);
    let (crest_st, crest_meta) = state_from_parsed(&crest_parsed);
    let crest_rep =
        compute_legal_moves(&crest_parsed, &crest_st, &crest_meta, &pr, &crest_pools, None);
    let crest_bv_reason = crest_rep
        .illegal_reasons
        .iter()
        .find(|r| r.category == "Bloodvials")
        .expect("Crest Shield without synced bloodmark pool reports Bloodvials note");
    assert!(
        crest_bv_reason.reason.contains("Bloodvial of Eldra")
            && crest_bv_reason.reason.contains("1.0.1"),
        "Unexpected pre-sync Crest Shield reason: {}",
        crest_bv_reason.reason
    );

    // 2. Abyssal Lord Omens (Blackblooded/Sovereign/Liege) legal on Swords, Daggers, AND Traps!
    let trap_txt = concat!(
        "Item Class: Traps\n",
        "Rarity: Rare\n",
        "Viper Snare\n",
        "Arsonist's Trap\n",
        "--------\n",
        "Item Level: 82\n",
        "--------\n",
        "+80 to maximum Life\n",
        "4 Life Regeneration per second\n",
    );
    let trap_parsed = parse_poe2_item(trap_txt, &Poe2Db::empty()).expect("parse Trap");
    assert_eq!(trap_parsed.slot_key, "Trap");
    let (trap_st, trap_meta) = state_from_parsed(&trap_parsed);
    assert_eq!(slot_category(trap_meta.slot_id), CAT_WEAPON);
    for (sk, sid) in [
        ("One-Hand Sword", SLOT_SWORD),
        ("Two-Hand Sword", SLOT_SWORD),
        ("Dagger", SLOT_SWORD),
        ("Trap", trap_meta.slot_id),
    ] {
        let meta = ItemMeta {
            slot_id: sid,
            slot_key_idx: slot_key_to_canonical_idx(sk),
            ilvl: 82,
            ..ItemMeta::default()
        };
        legal_actions(&rare_with_dead_s, &meta, &pr, &mut acts);
        assert!(
            acts.iter().any(|a| a.kind == ACT_LORD_DESEC && a.target_idx == 0),
            "Omen of the Sovereign must be legal on {sk}"
        );
        assert!(
            acts.iter().any(|a| a.kind == ACT_LORD_DESEC && a.target_idx == 1),
            "Omen of the Liege must be legal on {sk}"
        );
        assert!(
            acts.iter().any(|a| a.kind == ACT_LORD_DESEC && a.target_idx == 2),
            "Omen of the Blackblooded must be legal on {sk}"
        );
    }
    let _ = trap_st;

    // 3. Sceptre with "Bloodmarked by Komaki" parses as FLG_FM_VEILED & permits Reforging Reveal
    let komaki_sceptre = concat!(
        "Item Class: Sceptres\n",
        "Rarity: Rare\n",
        "Blight Baton\n",
        "Rattling Sceptre\n",
        "--------\n",
        "Item Level: 82\n",
        "--------\n",
        "+3 to Level of all Minion Skills\n",
        "Bloodmarked by Komaki\n",
    );
    let sc_parsed = parse_poe2_item(komaki_sceptre, &Poe2Db::empty()).expect("parse Komaki sceptre");
    let (sc_st, sc_meta) = state_from_parsed(&sc_parsed);
    assert!(
        (0..(sc_st.len as usize)).any(|i| (mod_flags(sc_st.mods[i]) & FLG_FM_VEILED) != 0),
        "Sceptre with Bloodmarked by Komaki must parse as FLG_FM_VEILED"
    );
    legal_actions(&sc_st, &sc_meta, &pr, &mut acts);
    assert!(
        acts.iter().any(|a| a.kind == ACT_UNVEIL_FM),
        "Sceptre with Bloodmarked by Komaki must allow Reveal Forgemark (1.0.1 Reforging fix)"
    );

    // 4. New 1.0.1 Amulets parse cleanly as Amulet
    for amu_base in ["Enriched Crimson Amulet", "Enriched Bloodstone Amulet"] {
        let txt = format!(
            "Item Class: Amulets\nRarity: Rare\nTest Pendant\n{amu_base}\n--------\nItem Level: 82\n--------\n+80 to maximum Life\n45% increased Spell Damage\n"
        );
        let parsed = parse_poe2_item(&txt, &Poe2Db::empty()).expect("parse 1.0.1 amulet");
        assert_eq!(parsed.slot_key, "Amulet");
        assert_eq!(parsed.base_type, amu_base);
        let (_, meta) = state_from_parsed(&parsed);
        assert_eq!(meta.slot_id, SLOT_AMULET);
    }
}
