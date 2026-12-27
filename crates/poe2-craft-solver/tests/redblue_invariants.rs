//! Permanent Red/Blue Adversarial Regression Test Suite for `poe2-craft-solver` (PoE2 1.0).
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
//!
//! 100% self-contained (zero skips even without `%LOCALAPPDATA%` files) via deterministic
//! synthetic `Poe2Db` fixtures, plus optional live `poe2db_1_0.json` checks when present on disk.

use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::OnceLock;

use poe2_craft_solver::parser::{parsed_mod_to_token, short_action_name};
use poe2_craft_solver::solver::{
    ACT_ALCHEMY, ACT_ANNUL, ACT_AUGMENT, ACT_CATALYSE_P, ACT_CATALYSE_S, ACT_CHAOS_1C,
    ACT_CHAOS_LOOP, ACT_ELDRA, ACT_ESSENCE_RARE, ACT_FRACTURE, ACT_G_ESSENCE, ACT_LORD_DESEC,
    ACT_OMEN_LIGHT, ACT_REGAL, ACT_RIB_P, ACT_RIB_S, ACT_STOP, ACT_UNVEIL_FM, ACT_UPGRADE_FM,
    action_label, action_label_with_pools, legal_actions, legal_actions_with_pools, transitions,
};
use poe2_craft_solver::state::*;
use poe2_craft_solver::*;

// ============================================================================
// Deterministic Synthetic Fixtures (`Poe2Db`)
// ============================================================================

/// Build a comprehensive synthetic `Poe2Db` with capability tables matching PoE2 1.0 truth.
/// Cached via `OnceLock` (`Arc`-backed `Poe2Db::clone()` is O(1)) so all 53+ tests share 1 parse.
fn build_redblue_poe2db() -> Poe2Db {
    static SYNTH_DB: OnceLock<Poe2Db> = OnceLock::new();
    SYNTH_DB
        .get_or_init(|| {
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
        })
        .clone()
}

/// Shared process-wide live `Poe2Db` fixture loaded strictly ONCE per test binary run.
fn shared_live_db() -> Option<&'static Poe2Db> {
    static LIVE: OnceLock<Option<Poe2Db>> = OnceLock::new();
    LIVE.get_or_init(|| {
        let dp = find_live_poe2db()?;
        Poe2Db::load_from_file(&dp).ok()
    })
    .as_ref()
}

/// Locate live `poe2db_1_0.json` if installed on this machine.
fn find_live_poe2db() -> Option<PathBuf> {
    if let Ok(d) = std::env::var("POE2_CRAFT_POE2DB_PATH") {
        let dp = PathBuf::from(d);
        if dp.exists() {
            return Some(dp);
        }
    }
    let la = std::env::var("LOCALAPPDATA").ok()?;
    for app in ["poe2-crafting-bench", "poe2-ledger"] {
        let dp = PathBuf::from(&la)
            .join(app)
            .join("leagues")
            .join("conquerors_of_wraeclast")
            .join("poe2db_1_0.json");
        if dp.exists() {
            return Some(dp);
        }
    }
    None
}

// ============================================================================
// INVARIANT 1: Rarity Legality Matrix
// ============================================================================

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
            ACT_ANNUL,
        ]
        .into_iter()
        .collect(),
        "1-mod Magic must ONLY allow {{STOP, AUGMENT, REGAL, G_ESSENCE, ANNUL}} (NEVER Alchemy), got {:?}",
        acts
    );
    assert!(
        !kinds1.contains(&ACT_ALCHEMY),
        "Orb of Alchemy works on Normal items ONLY — NEVER Magic items"
    );

    // 2-mod Magic (1P + 1S, non-Rarity): ONLY {STOP, REGAL, G_ESSENCE, ANNUL_P, ANNUL_S}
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
            poe2_craft_solver::solver::ACT_ANNUL_P,
            poe2_craft_solver::solver::ACT_ANNUL_S,
        ]
        .into_iter()
        .collect(),
        "2-mod Magic must ONLY allow {{STOP, REGAL, G_ESSENCE, ANNUL_P, ANNUL_S}} (no AUGMENT, no ALCHEMY), got {:?}",
        acts
    );
    assert!(
        !kinds2.contains(&ACT_ALCHEMY),
        "2-mod Magic must NOT allow Orb of Alchemy"
    );
    assert!(
        !kinds2.contains(&ACT_AUGMENT),
        "2-mod Magic (1P+1S) must NOT allow AUGMENT"
    );
}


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
    if let Some(live_db) = shared_live_db() {
        check_db(live_db, "live");
    }
}

// ============================================================================
// INVARIANT 3: 1-Mod Magic Dominance & UI Highlight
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
    if let Some(live_db) = shared_live_db() {
        check_db(live_db, "live");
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
fn inv_13_exhaustive_poe2db_mod_classification_audit() {
    let Some(dp) = find_live_poe2db() else {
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
        compute_legal_moves(&crest_parsed, &crest_st, &crest_meta, &pr, &crest_pools);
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
